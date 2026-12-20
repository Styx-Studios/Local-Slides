//! `localslides-cli app` and `mcp --connect` open every connection to the app with its control
//! token, read from `LOCALSLIDES_CONTROL_TOKEN` or from the app's token file for the port. A
//! stand-in app here checks the handshake the real one requires.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

const TOKEN: &str = "cli-test-token-0123456789abcdef";

/// The CLI with no token of the user's and its user folders under `home`, so a test never reads
/// the real token file.
fn bin(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_localslides-cli"));
    c.env_remove("LOCALSLIDES_CONTROL_TOKEN").env("USERPROFILE", home).env("HOME", home).env("XDG_RUNTIME_DIR", home);
    c
}

fn tmpdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("localslides-cli-token-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A stand-in app on a loopback port: it answers the first connection's handshake like the
/// real app (refusing anything but `token` first) and then each request with its method name.
/// Returns the port and a handle yielding the lines it was sent.
fn app(token: &'static str) -> (u16, std::thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut out: &TcpStream = &stream;
        let mut seen = Vec::new();
        for (i, line) in BufReader::new(&stream).lines().map_while(Result::ok).enumerate() {
            let msg: Value = serde_json::from_str(&line).unwrap();
            seen.push(msg.clone());
            let reply = if i == 0 {
                if msg["method"] != "auth" || msg["params"]["token"] != token {
                    writeln!(out, "{}", json!({"ok": false, "error": "authentication required"})).unwrap();
                    break;
                }
                json!({"id": msg["id"], "ok": true, "result": {"authenticated": true}})
            } else {
                json!({"id": msg["id"], "ok": true, "result": msg["method"]})
            };
            writeln!(out, "{reply}").unwrap();
        }
        seen
    });
    (port, handle)
}

fn run_app(cmd: &mut Command, port: u16) -> Output {
    cmd.args(["app", "--port", &port.to_string(), "--method", "ui.inspect"]).stdin(Stdio::null()).output().unwrap()
}

#[test]
fn app_sends_the_token_from_the_environment() {
    let home = tmpdir("env");
    let (port, fake) = app(TOKEN);
    let out = run_app(bin(&home).env("LOCALSLIDES_CONTROL_TOKEN", TOKEN), port);
    let seen = fake.join().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(seen.first().map(|m| m["method"].clone()), Some(json!("auth")), "{seen:?}");
    assert_eq!(seen.get(1).map(|m| m["method"].clone()), Some(json!("ui.inspect")), "{seen:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("ui.inspect"));
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn app_reads_the_token_file_of_the_port() {
    let home = tmpdir("file");
    let (port, fake) = app(TOKEN);
    // Where the app writes it: `.localslides` in the profile on Windows, `$XDG_RUNTIME_DIR/localslides` elsewhere.
    let dir = if cfg!(windows) { home.join(".localslides") } else { home.join("localslides") };
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("control-{port}.token")), format!("{TOKEN}\n")).unwrap();
    let out = run_app(&mut bin(&home), port);
    let seen = fake.join().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(seen.len(), 2, "{seen:?}");
    std::fs::remove_dir_all(&home).unwrap();
}

/// A wrong token: the app refuses it, nothing else is sent, and the error says where the token
/// comes from without printing it.
#[test]
fn a_refused_token_is_reported_without_the_token() {
    let home = tmpdir("wrong");
    let (port, fake) = app(TOKEN);
    let wrong = "not-the-token-0123456789abcdef";
    let out = run_app(bin(&home).env("LOCALSLIDES_CONTROL_TOKEN", wrong), port);
    let seen = fake.join().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert_eq!(seen.len(), 1, "a request was sent after the refusal: {seen:?}");
    assert!(err.contains("LOCALSLIDES_CONTROL_TOKEN") && !err.contains(wrong), "{err}");
    std::fs::remove_dir_all(&home).unwrap();
}

/// No token anywhere: `app` says how to get one instead of connecting.
#[test]
fn without_a_token_app_says_where_it_comes_from() {
    let home = tmpdir("none");
    let out = run_app(&mut bin(&home), 1);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("LOCALSLIDES_CONTROL_TOKEN"), "{err}");
    std::fs::remove_dir_all(&home).unwrap();
}

/// `mcp --connect` authenticates when it starts, before reading anything from the agent.
#[test]
fn mcp_connect_sends_the_token() {
    let home = tmpdir("mcp");
    let (port, fake) = app(TOKEN);
    let out = bin(&home).env("LOCALSLIDES_CONTROL_TOKEN", TOKEN).args(["mcp", "--connect", &port.to_string()]).stdin(Stdio::null()).output().unwrap();
    let seen = fake.join().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(seen.first().map(|m| m["params"]["token"].clone()), Some(json!(TOKEN)), "{seen:?}");
    std::fs::remove_dir_all(&home).unwrap();
}

/// `app --port HOST:PORT` refuses a host off this machine before connecting, as `mcp --connect`
/// does, so the token never leaves it (192.0.2.0/24 is for documentation).
#[test]
fn app_refuses_a_host_that_is_not_loopback() {
    let home = tmpdir("host");
    let out = bin(&home)
        .env("LOCALSLIDES_CONTROL_TOKEN", TOKEN)
        .args(["app", "--port", "192.0.2.5:7990", "--method", "ui.inspect"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("loopback only") && !err.contains(TOKEN), "{err}");
    std::fs::remove_dir_all(&home).unwrap();
}

/// An app on the port that answers the token with `busy` is there: the CLI says it is busy, not
/// that there is no app to start.
#[test]
fn a_busy_app_is_not_reported_as_absent() {
    let home = tmpdir("busy");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let fake = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let mut out: &TcpStream = &stream;
        writeln!(out, "{}", json!({"ok": false, "error": "busy: too many control connections"})).unwrap();
    });
    let out = run_app(bin(&home).env("LOCALSLIDES_CONTROL_TOKEN", TOKEN), port);
    fake.join().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("busy") && !err.contains("busy: busy"), "{err}");
    assert!(!err.contains("start it with") && !err.contains("no Local Slides app"), "{err}");
    std::fs::remove_dir_all(&home).unwrap();
}

/// Nothing on the port: the hint names the port alone, also for `localhost:PORT`.
#[test]
fn an_absent_app_is_told_by_its_port() {
    let home = tmpdir("absent");
    let out = bin(&home)
        .env("LOCALSLIDES_CONTROL_TOKEN", TOKEN)
        .args(["app", "--port", "localhost:1", "--method", "ui.inspect"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("no Local Slides app") && err.contains("start it with `localslides --control 1`"), "{err}");
    std::fs::remove_dir_all(&home).unwrap();
}
