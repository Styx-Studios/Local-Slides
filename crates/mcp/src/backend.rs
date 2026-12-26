//! Where MCP tool calls end up: a control-channel method call.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::{Value, json};

// Includes the newline, matching the control server's request budget. In particular a peer
// must not be able to grow a reply indefinitely by withholding its newline.
const MAX_REPLY_BYTES: u64 = 16 * 1024 * 1024;

/// Something that answers control-channel methods (`engine.execute`, `document.inspect`,
/// `ui.pointer`, `ui.render`, …). See `localslides_ui_egui::control` for the full list.
pub trait Backend {
    /// Call one method. `Ok` carries the `result`, `Err` the error message.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
    /// True when a real UI is attached (`ui.screenshot`, `ui.click`, dialogs… work).
    fn has_ui(&self) -> bool;
    /// Short human description ("headless", "connected to 127.0.0.1:7979").
    fn describe(&self) -> String;
}

/// How long the app has to answer the token: it does so on a thread of its own, busy or not.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// A running Local Slides app, reached through its loopback control port.
pub struct Remote {
    addr: String,
    token: String,
    /// How long the app has to answer the token ([`HANDSHAKE_TIMEOUT`]; shorter in tests).
    handshake_timeout: Duration,
    /// The one handle to the socket, to write on too: on Windows every program started meanwhile inherits
    /// the second that `TcpStream::try_clone` makes, and the app then doesn't see this side close.
    conn: Option<BufReader<TcpStream>>,
    next_id: u64,
}

impl Remote {
    /// Connect to `addr` (`127.0.0.1:7979`), failing fast when nothing is listening. The app
    /// requires a token: `LOCALSLIDES_CONTROL_TOKEN`, else the file the app wrote for this port
    /// (see [`crate::control_auth`]).
    pub fn connect(addr: &str) -> std::io::Result<Self> {
        let token = crate::control_auth::client_token(addr).map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
        Self::connect_with_token(addr, token)
    }

    /// Like [`Remote::connect`] with a token the caller already has.
    pub fn connect_with_token(addr: &str, token: String) -> std::io::Result<Self> {
        Self::connect_with_handshake_timeout(addr, token, HANDSHAKE_TIMEOUT)
    }

    fn connect_with_handshake_timeout(addr: &str, token: String, handshake_timeout: Duration) -> std::io::Result<Self> {
        let mut r = Self { addr: addr.to_string(), token, handshake_timeout, conn: None, next_id: 1 };
        r.reconnect()?;
        Ok(r)
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    fn reconnect(&mut self) -> std::io::Result<()> {
        self.conn = None;
        let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("cannot resolve {}", self.addr));
        for sa in self.addr.to_socket_addrs()? {
            // The token is written to every connection, so it only goes to this machine: checked
            // on the resolved address, which also catches a `localhost` that resolves elsewhere.
            if !sa.ip().is_loopback() {
                last = std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("{}: the control channel is loopback only, not {}", self.addr, sa.ip()),
                );
                continue;
            }
            match TcpStream::connect_timeout(&sa, Duration::from_millis(800)) {
                Ok(s) => {
                    s.set_nodelay(true).ok();
                    s.set_read_timeout(Some(self.handshake_timeout))?;
                    let mut conn = BufReader::new(s);
                    authenticate(&mut conn, &self.token, self.handshake_timeout)?;
                    // The app answers within 60 s (its own timeout); leave headroom.
                    conn.get_ref().set_read_timeout(Some(Duration::from_secs(90)))?;
                    self.conn = Some(conn);
                    return Ok(());
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Write one request line. A failure here means the app never got a complete line, so retrying is safe.
    /// A connection the app has already closed (it restarted since the last call) is replaced before writing.
    fn send(&mut self, line: &str) -> std::io::Result<()> {
        if self.conn.as_ref().is_none_or(|conn| !conn.buffer().is_empty() || is_closed(conn.get_ref())) {
            self.reconnect()?;
        }
        let Some(writer) = self.conn.as_mut().map(BufReader::get_mut) else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotConnected, "not connected"));
        };
        writer.write_all(format!("{line}\n").as_bytes())?;
        writer.flush()
    }

    /// Read the reply to a request that was already sent.
    fn receive(&mut self, id: u64) -> std::io::Result<Result<Value, String>> {
        let Some(reader) = self.conn.as_mut() else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotConnected, "not connected"));
        };
        let mut reply = Vec::new();
        reader.take(MAX_REPLY_BYTES + 1).read_until(b'\n', &mut reply)?;
        if reply.len() as u64 > MAX_REPLY_BYTES {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "control reply exceeds 16 MiB"));
        }
        if reply.last() != Some(&b'\n') {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "control reply has no terminating newline"));
        }
        let invalid = |message| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
        let v: Value = serde_json::from_slice(&reply).map_err(|e| invalid(format!("bad reply from app: {e}")))?;
        if v.get("id").and_then(Value::as_u64) != Some(id) {
            return Err(invalid("control reply has an unexpected request id".to_string()));
        }
        match v.get("ok").and_then(Value::as_bool) {
            Some(true) if v.get("error").is_none() => {
                v.get("result").cloned().map(Ok).ok_or_else(|| invalid("successful control reply has no result".to_string()))
            }
            Some(false) if v.get("result").is_none() => v
                .get("error")
                .and_then(Value::as_str)
                .map(|error| Err(error.to_string()))
                .ok_or_else(|| invalid("failed control reply has no error string".to_string())),
            _ => Err(invalid("control reply has an invalid envelope".to_string())),
        }
    }
}

/// The handshake every connection starts with: the app closes one that doesn't send the token first. No
/// answer within `timeout` is its own error, so it doesn't read as nothing listening.
fn authenticate(reader: &mut BufReader<TcpStream>, token: &str, timeout: Duration) -> std::io::Result<()> {
    let writer = reader.get_mut();
    writer.write_all(format!("{}\n", crate::control_auth::auth_line(0, token)).as_bytes())?;
    writer.flush()?;
    let mut reply = Vec::new();
    // The reply to the handshake is short; a peer that isn't the app can't make it long.
    let n = reader.take(64 * 1024).read_until(b'\n', &mut reply).map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => std::io::Error::other(format!(
            "the port took the connection but did not answer the token within {timeout:?} (is it a Local Slides control port?)"
        )),
        _ => e,
    })?;
    if n == 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the app closed the connection before answering the token"));
    }
    let answer = serde_json::from_slice::<Value>(&reply).ok();
    if answer.as_ref().and_then(|v| v.get("ok")).and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    match answer.as_ref().and_then(|v| v.get("error")).and_then(Value::as_str) {
        Some("authentication required") => Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "the app refused the control token (is LOCALSLIDES_CONTROL_TOKEN or the app's token file for this port out of date?)",
        )),
        // Every connection is taken: try again later.
        Some(e) if e.starts_with("busy") => Err(std::io::Error::new(std::io::ErrorKind::ResourceBusy, format!("the app answered: {e}"))),
        Some(e) => Err(std::io::Error::other(format!("the app did not accept the connection: {e}"))),
        None => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the app's answer to the token is not a control reply")),
    }
}

/// True when the peer has closed or reset `stream`, or sent bytes nobody asked for. Between calls nothing
/// should be waiting, so only "would block" means the connection is still good.
fn is_closed(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return true;
    }
    let mut byte = [0u8; 1];
    let open = matches!(stream.peek(&mut byte), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock);
    stream.set_nonblocking(false).is_err() || !open
}

impl Backend for Remote {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let line = json!({"id": id, "method": method, "params": params}).to_string();
        // One retry with a fresh connection (the app may have restarted), but only while the request
        // was not sent. Once it is out, a lost reply leaves the outcome unknown and a resend could
        // run an insert/delete/undo twice, so report that instead.
        if self.send(&line).is_err() {
            self.conn = None;
            self.send(&line).map_err(|e| {
                self.conn = None;
                format!("Local Slides app at {} is not reachable: {e}", self.addr)
            })?;
        }
        self.receive(id).map_err(|e| {
            self.conn = None;
            format!(
                "lost the reply from the Local Slides app at {} ({e}); the command may or may not have run, check the document before retrying",
                self.addr
            )
        })?
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("connected to the Local Slides app at {}", self.addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TOKEN: &str = "test-token-0123456789abcdef";

    /// Answer the handshake a connection starts with, as the app does. False when the client
    /// went away or did not send [`TOKEN`] first.
    fn handshake(mut stream: &TcpStream) -> bool {
        let mut line = String::new();
        if BufReader::new(stream).read_line(&mut line).unwrap_or(0) == 0 {
            return false;
        }
        let Ok(reply) = crate::control_auth::check_first_line(&line, TOKEN) else { return false };
        stream.write_all(format!("{reply}\n").as_bytes()).is_ok()
    }

    fn connect(addr: &str) -> Remote {
        Remote::connect_with_token(addr, TOKEN.into()).expect("connect")
    }

    fn reply_once(reply: Vec<u8>) -> (Remote, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
            stream.set_write_timeout(Some(Duration::from_secs(5))).expect("write timeout");
            assert!(handshake(&stream), "the client sends the token first");
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).expect("request");
            assert_eq!(serde_json::from_str::<Value>(&line).expect("JSON")["id"], 1);
            // An oversized reply may be rejected before the peer finishes writing it.
            let _ = stream.write_all(&reply);
        });
        (connect(&addr), peer)
    }

    #[test]
    fn wrong_reply_id_is_not_command_success() {
        let (mut remote, peer) = reply_once(b"{\"id\":999,\"ok\":true,\"result\":\"unrelated\"}\n".to_vec());
        let result = remote.call("engine.execute", json!({"command":"slide.new"}));
        peer.join().expect("peer");
        let error = result.expect_err("an unrelated reply cannot confirm a mutation");
        assert!(error.contains("may or may not have run"), "{error}");
        assert!(remote.conn.is_none(), "discard the invalid connection without replaying");
    }

    #[test]
    fn matching_success_and_error_replies_keep_their_meaning() {
        for (reply, expected) in [
            ("{\"id\":1,\"ok\":true,\"result\":null}\r\n", Ok(Value::Null)),
            ("{\"id\":1,\"ok\":true,\"result\":{\"slides\":2}}\n", Ok(json!({"slides":2}))),
            ("{\"id\":1,\"ok\":false,\"error\":\"disabled\"}\n", Err("disabled".into())),
        ] {
            let (mut remote, peer) = reply_once(reply.as_bytes().to_vec());
            assert_eq!(remote.call("engine.execute", json!({})), expected);
            assert!(remote.conn.is_some(), "valid responses do not invalidate the connection");
            peer.join().expect("peer");
        }
    }

    #[test]
    fn malformed_reply_envelopes_leave_the_outcome_unknown() {
        for reply in [
            "not JSON\n",
            "[]\n",
            "{\"ok\":true,\"result\":null}\n",
            "{\"id\":\"1\",\"ok\":true,\"result\":null}\n",
            "{\"id\":1,\"ok\":1,\"result\":null}\n",
            "{\"id\":1,\"ok\":true}\n",
            "{\"id\":1,\"ok\":false}\n",
            "{\"id\":1,\"ok\":false,\"error\":42}\n",
            "{\"id\":1,\"ok\":true,\"result\":null,\"error\":\"failed\"}\n",
            "{\"id\":1,\"ok\":false,\"result\":null,\"error\":\"failed\"}\n",
        ] {
            let (mut remote, peer) = reply_once(reply.as_bytes().to_vec());
            let result = remote.call("engine.execute", json!({}));
            peer.join().expect("peer");
            let error = result.expect_err(reply);
            assert!(error.contains("may or may not have run"), "{reply}: {error}");
            assert!(remote.conn.is_none(), "{reply}: discard the invalid connection");
        }
    }

    #[test]
    fn eof_without_a_newline_is_not_a_complete_reply() {
        let (mut remote, peer) = reply_once(b"{\"id\":1,\"ok\":true,\"result\":null}".to_vec());
        let result = remote.call("engine.execute", json!({}));
        peer.join().expect("peer");
        assert!(result.is_err(), "a truncated frame cannot confirm a mutation");
        assert!(remote.conn.is_none());
    }

    #[test]
    fn oversized_reply_is_rejected() {
        let reply = format!("{{\"id\":1,\"ok\":true,\"result\":\"{}\"}}\n", "x".repeat(16 * 1024 * 1024));
        let (mut remote, peer) = reply_once(reply.into_bytes());
        let result = remote.call("engine.execute", json!({}));
        let invalidated = remote.conn.is_none();
        // Close the socket before joining: the bounded reader need not drain the peer's reply.
        remote.conn = None;
        peer.join().expect("peer");
        assert!(result.is_err(), "a reply is limited to 16 MiB");
        let error = result.expect_err("checked above");
        assert!(error.contains("may or may not have run"), "{error}");
        assert!(invalidated, "discard the oversized reply's connection");
    }

    #[test]
    fn reply_at_the_size_limit_is_accepted() {
        let prefix = "{\"id\":1,\"ok\":true,\"result\":\"";
        let suffix = "\"}\n";
        let payload_len = 16 * 1024 * 1024 - prefix.len() - suffix.len();
        let reply = format!("{prefix}{}{suffix}", "x".repeat(payload_len));
        let (mut remote, peer) = reply_once(reply.into_bytes());
        let result = remote.call("document.inspect", json!({})).expect("reply at the limit");
        assert_eq!(result.as_str().map(str::len), Some(payload_len));
        peer.join().expect("peer");
    }

    #[test]
    fn buffered_unsolicited_reply_is_discarded_before_sending() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let (mut first, _) = listener.accept().expect("first connection");
            first.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
            assert!(handshake(&first));
            let mut line = String::new();
            BufReader::new(&first).read_line(&mut line).expect("initial request");
            // Even a stale frame whose ID happens to match must not answer a new request.
            first
                .write_all(b"{\"id\":1,\"ok\":true,\"result\":\"first\"}\n{\"id\":2,\"ok\":true,\"result\":\"stale\"}\n")
                .expect("two replies together");
            line.clear();
            let sent_on_stale = BufReader::new(&first).read_line(&mut line).expect("first request") != 0;
            if !sent_on_stale {
                let (mut fresh, _) = listener.accept().expect("fresh connection");
                fresh.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
                assert!(handshake(&fresh), "the fresh connection sends the token first");
                BufReader::new(&fresh).read_line(&mut line).expect("fresh request");
                fresh.write_all(b"{\"id\":2,\"ok\":false,\"error\":\"rejected\"}\n").expect("actual reply");
            }
            sent_on_stale
        });
        let mut remote = connect(&addr);
        assert_eq!(remote.call("document.inspect", json!({})), Ok(json!("first")));
        // Force the stale frame into BufReader, where a socket-only peek cannot see it.
        assert!(!remote.conn.as_mut().expect("connection").fill_buf().expect("buffer").is_empty());
        let result = remote.call("engine.execute", json!({"command":"slide.new"}));
        let sent_on_stale = peer.join().expect("peer");
        assert_eq!(result, Err("rejected".into()), "only the fresh peer's response counts");
        assert!(!sent_on_stale, "replace a connection with buffered unsolicited bytes before sending");
    }

    #[test]
    fn lost_reply_is_not_resent() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let executed = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&executed);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if !handshake(&stream) {
                    continue;
                }
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let n = count.fetch_add(1, Ordering::SeqCst) + 1;
                if n > 1 {
                    let mut w = &stream;
                    let _ = w.write_all(b"{\"id\":2,\"ok\":true,\"result\":null}\n");
                }
                // The first request is executed, then the connection drops without a reply.
            }
        });
        let mut remote = connect(&addr);
        let err = remote.call("engine.execute", json!({})).expect_err("lost reply must be an error");
        assert!(err.contains("may or may not have run"), "{err}");
        assert_eq!(executed.load(Ordering::SeqCst), 1, "the command must not be replayed");
        // The next call opens a fresh connection and works.
        assert!(remote.call("document.inspect", json!({})).is_ok());
        assert_eq!(executed.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn connection_closed_before_the_call_is_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();
        let executed = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&executed);
        std::thread::spawn(move || {
            let mut first = true;
            for stream in listener.incoming().flatten() {
                if first {
                    // The app restarts: the first connection closes before any request arrives.
                    first = false;
                    assert!(handshake(&stream));
                    drop(stream);
                    let _ = closed_tx.send(());
                    continue;
                }
                if !handshake(&stream) {
                    continue;
                }
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                count.fetch_add(1, Ordering::SeqCst);
                let mut w = &stream;
                let _ = w.write_all(b"{\"id\":1,\"ok\":true,\"result\":null}\n");
            }
        });
        let mut remote = connect(&addr);
        closed_rx.recv().expect("server closed the first connection");
        std::thread::sleep(Duration::from_millis(200));
        assert!(remote.call("engine.execute", json!({})).is_ok(), "a request that never left must be sent on a fresh connection");
        assert_eq!(executed.load(Ordering::SeqCst), 1);
    }

    /// Every connection opens with the token, and one the app refuses fails to connect, so no
    /// request is ever written to it.
    #[test]
    fn a_refused_token_fails_the_connection_before_any_request() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).expect("first line");
            let refused = crate::control_auth::check_first_line(&line, "another-token-0123456789").expect_err("a wrong token");
            stream.write_all(format!("{refused}\n").as_bytes()).expect("refusal");
            // Nothing else arrives: the client gave up after the refusal.
            line.clear();
            BufReader::new(&stream).read_line(&mut line).unwrap_or(0)
        });
        let err = Remote::connect_with_token(&addr, TOKEN.into()).err().expect("a refused token fails");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        assert!(err.to_string().contains("LOCALSLIDES_CONTROL_TOKEN"), "{err}");
        assert_eq!(peer.join().expect("peer"), 0, "a request was sent after the refusal");
    }

    /// The token only ever goes to this machine: an address that isn't loopback is refused
    /// before anything connects, whoever the caller is (192.0.2.0/24 is for documentation).
    #[test]
    fn an_address_off_this_machine_gets_no_connection() {
        for addr in ["192.0.2.5:7990", "[2001:db8::1]:7990"] {
            let err = Remote::connect_with_token(addr, TOKEN.into()).err().expect("refused");
            let text = err.to_string();
            assert!(text.contains("loopback only") && !text.contains(TOKEN), "{addr}: {text}");
        }
    }

    /// An app that takes the connection and never answers the token is not reported as absent (the CLI reads
    /// `TimedOut` as nothing listening).
    #[test]
    fn a_silent_app_is_not_reported_as_absent() {
        use std::io::ErrorKind::{AddrNotAvailable, ConnectionRefused, ConnectionReset, NotFound, TimedOut, WouldBlock};
        // Nobody accepts: the system takes the connection by itself.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let err = Remote::connect_with_handshake_timeout(&addr, TOKEN.into(), Duration::from_millis(300)).err().expect("no answer");
        let absent = matches!(err.kind(), ConnectionRefused | TimedOut | WouldBlock | NotFound | AddrNotAvailable | ConnectionReset);
        assert!(!absent, "{:?}: {err}", err.kind());
        assert!(err.to_string().contains("did not answer the token within 300ms"), "{err}");
    }

    /// A program that a test starts and that lives until its standard input closes: this test, run by
    /// itself again.
    #[test]
    fn a_program_that_waits() {
        if std::env::var_os(WAITS).is_some() {
            println!("waiting");
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }

    const WAITS: &str = "LOCALSLIDES_TEST_PROGRAM_WAITS";

    struct Program(std::process::Child);

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The app sees an authenticated client leave, whatever program started while it was connected.
    #[test]
    fn a_program_started_meanwhile_does_not_keep_the_connection_open() {
        let app = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = app.local_addr().expect("addr").to_string();
        let client = std::thread::spawn(move || connect(&addr));
        let (seen, _) = app.accept().expect("accept");
        seen.set_read_timeout(Some(Duration::from_secs(5))).expect("timeout");
        assert!(handshake(&seen));
        let client = client.join().expect("client");
        let mut program = Program(
            std::process::Command::new(std::env::current_exe().expect("this program"))
                .args(["--exact", "backend::tests::a_program_that_waits", "--nocapture"])
                .env(WAITS, "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .expect("start"),
        );
        let mut said = BufReader::new(program.0.stdout.take().expect("output")).lines();
        assert!(said.any(|line| line.is_ok_and(|line| line.contains("waiting"))), "the program did not start");
        drop(client);
        assert_eq!((&seen).read(&mut [0; 8]).expect("the program holds the connection"), 0);
        assert!(program.0.try_wait().expect("status").is_none(), "the program ended before the connection was looked at");
    }

    /// The handshake's answer, as a stand-in app sends it, turned into the client's error.
    fn handshake_error(answer: &'static str) -> std::io::Error {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).expect("first line");
            stream.write_all(answer.as_bytes()).expect("answer");
        });
        let err = Remote::connect_with_token(&addr, TOKEN.into()).err().expect("not accepted");
        peer.join().expect("peer");
        err
    }

    /// Only a refusal of the token reads as one: an app with every connection taken says so,
    /// and any other answer is reported as it came.
    #[test]
    fn a_busy_or_other_answer_is_not_a_refused_token() {
        let busy = handshake_error("{\"ok\":false,\"error\":\"busy: too many control connections\"}\n");
        assert_ne!(busy.kind(), std::io::ErrorKind::PermissionDenied, "{busy}");
        assert!(busy.to_string().contains("busy: too many control connections") && !busy.to_string().contains("token"), "{busy}");
        let other = handshake_error("{\"ok\":false,\"error\":\"something else\"}\n");
        assert_ne!(other.kind(), std::io::ErrorKind::PermissionDenied, "{other}");
        assert!(other.to_string().contains("something else"), "{other}");
        let refused = handshake_error("{\"ok\":false,\"error\":\"authentication required\"}\n");
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied, "{refused}");
    }
}
