//! Authentication of the control channel.
//!
//! Anything on the machine, and a web page that POSTs `text/plain` to `127.0.0.1:<port>`, can
//! reach a loopback port. So the first line of every connection must be
//! `{"id":…,"method":"auth","params":{"token":"…"}}`, with the secret the app made at start. The
//! app keeps it in memory and writes it to a file in the user's own folder, readable by the user
//! alone on Unix; Windows gives it the permissions of that folder (or the user chooses the token
//! with `LOCALSLIDES_CONTROL_TOKEN` or `--control-token`). [`Remote`](crate::Remote) reads it from the
//! same places.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Environment variable holding a token chosen by the user. The app uses it instead of making
/// one (and writes no file); clients use it instead of reading the file.
pub const TOKEN_ENV: &str = "LOCALSLIDES_CONTROL_TOKEN";
/// The method of the handshake line.
pub const AUTH_METHOD: &str = "auth";
/// Shortest token the app accepts from the user (a made one has 256 bits).
pub const MIN_TOKEN_LEN: usize = 16;
/// Longest first line the app reads from a peer that hasn't authenticated yet. The handshake
/// line is well under 200 bytes; nothing longer is buffered for a stranger.
pub const MAX_AUTH_LINE: usize = 4096;

/// Compare two secrets without stopping at the first difference. Unequal lengths are unequal
/// at once (the length of a token isn't secret).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    // Keep the optimiser from turning the loop into an early exit.
    std::hint::black_box(diff) == 0
}

/// A made token as lowercase hex (two characters per byte).
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len().saturating_mul(2));
    for b in bytes {
        s.push(char::from(DIGITS[usize::from(b >> 4)]));
        s.push(char::from(DIGITS[usize::from(b & 15)]));
    }
    s
}

/// The handshake line a client sends first.
pub fn auth_line(id: u64, token: &str) -> String {
    json!({"id": id, "method": AUTH_METHOD, "params": {"token": token}}).to_string()
}

/// Check a connection's first line. `Ok` is the reply to send before serving further requests;
/// `Err` is the reply for a refused connection, which the caller sends and then closes. The
/// refusal is the same whatever was wrong, so it tells a stranger nothing.
pub fn check_first_line(line: &str, token: &str) -> Result<Value, Value> {
    let refused = || json!({"ok": false, "error": "authentication required"});
    let msg: Value = serde_json::from_str(line.trim()).map_err(|_| refused())?;
    if msg.get("method").and_then(Value::as_str) != Some(AUTH_METHOD) {
        return Err(refused());
    }
    let given = msg.get("params").and_then(|p| p.get("token")).and_then(Value::as_str).unwrap_or("");
    // Always compare, so a missing token costs the same as a wrong one.
    if constant_time_eq(given.as_bytes(), token.as_bytes()) && !token.is_empty() {
        Ok(json!({"id": msg.get("id").cloned().unwrap_or(Value::Null), "ok": true, "result": {"authenticated": true}}))
    } else {
        Err(refused())
    }
}

/// Where the app writes the token it made for `port`, and where clients look for it: file
/// `control-<port>.token` in a folder of the user's (`$XDG_RUNTIME_DIR/localslides`, else
/// `~/.cache/localslides`, which only the user can open; on Windows `%USERPROFILE%\.localslides`,
/// with the permissions the profile gives it). `None` when no such folder is known.
pub fn token_path(port: u16) -> Option<PathBuf> {
    token_path_in(port, cfg!(windows), |name: &str| std::env::var_os(name))
}

/// [`token_path`] with the environment read through `var`, on Windows when `windows`.
fn token_path_in(port: u16, windows: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if windows {
        set("USERPROFILE")?.join(".localslides")
    } else if let Some(run) = set("XDG_RUNTIME_DIR") {
        run.join("localslides")
    } else {
        set("HOME")?.join(".cache").join("localslides")
    };
    Some(dir.join(format!("control-{port}.token")))
}

/// The port of a control address (`127.0.0.1:7979` → 7979).
fn port_of(addr: &str) -> Option<u16> {
    addr.rsplit(':').next()?.parse().ok()
}

/// The token a client uses for `addr`: [`TOKEN_ENV`] if set, else the file the app wrote.
pub fn client_token(addr: &str) -> Result<String, String> {
    if let Ok(t) = std::env::var(TOKEN_ENV)
        && !t.trim().is_empty()
    {
        return Ok(t.trim().to_string());
    }
    let path = port_of(addr).and_then(token_path).ok_or_else(|| format!("no control token: set {TOKEN_ENV}"))?;
    match std::fs::read_to_string(&path) {
        Ok(t) if !t.trim().is_empty() => Ok(t.trim().to_string()),
        _ => Err(format!("no control token: set {TOKEN_ENV}, or start the app on this machine and user (it writes {})", path.display())),
    }
}

/// Write `token` to [`token_path`] for the app. Returns the path.
pub fn write_token_file(port: u16, token: &str) -> std::io::Result<PathBuf> {
    let path = token_path(port).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no user folder for the control token"))?;
    write_token_file_at(&path, token)?;
    Ok(path)
}

/// Write `token` to the file `path`, replacing an older one. On Unix its folder is made private
/// (mode 0700) and the file is created readable by the user only (mode 0600); on Windows both have
/// the permissions they inherit.
fn write_token_file_at(path: &Path, token: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or_else(|| std::io::Error::other("token path has no folder"))?;
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Only our own folder: leave a shared one (`$XDG_RUNTIME_DIR` itself) as it is.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    // Replace rather than open: a leftover file may have looser permissions, or be a link.
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(token.as_bytes())?;
    f.write_all(b"\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_and_compare() {
        let token = "0123456789abcdef0123456789abcdef";
        let ok = check_first_line(&auth_line(7, token), token).expect("the right token");
        assert_eq!((ok["id"].clone(), ok["ok"].clone()), (json!(7), json!(true)));
        // Wrong or missing token, another method, and non-JSON are all refused the same way.
        let wrong = check_first_line(&auth_line(1, "0123456789abcdef0123456789abcdee"), token).expect_err("a wrong token");
        for bad in [
            auth_line(1, ""),
            r#"{"id":1,"method":"auth","params":{}}"#.into(),
            r#"{"id":1,"method":"file.save","params":{"path":"/tmp/x","token":"0123456789abcdef0123456789abcdef"}}"#.into(),
            "POST / HTTP/1.1".into(),
            String::new(),
        ] {
            assert_eq!(check_first_line(&bad, token).expect_err("refused"), wrong, "{bad}");
        }
        // An empty configured token never matches an empty given one.
        assert!(check_first_line(&auth_line(1, ""), "").is_err());
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert_eq!(hex(&[0x00, 0xab, 0xff]), "00abff");
        assert_eq!(port_of("127.0.0.1:7979"), Some(7979));
    }

    #[test]
    fn the_token_file_lives_in_a_folder_of_the_user() {
        let env =
            |pairs: &'static [(&'static str, &'static str)]| move |name: &str| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| OsString::from(v));
        let win = token_path_in(7979, true, env(&[("USERPROFILE", "C:/Users/u"), ("XDG_RUNTIME_DIR", "/run/user/1")]));
        assert_eq!(win, Some(PathBuf::from("C:/Users/u").join(".localslides").join("control-7979.token")));
        let run = token_path_in(1, false, env(&[("XDG_RUNTIME_DIR", "/run/user/1"), ("HOME", "/home/u")]));
        assert_eq!(run, Some(PathBuf::from("/run/user/1").join("localslides").join("control-1.token")));
        let home = token_path_in(1, false, env(&[("XDG_RUNTIME_DIR", ""), ("HOME", "/home/u")]));
        assert_eq!(home, Some(PathBuf::from("/home/u").join(".cache").join("localslides").join("control-1.token")));
        assert_eq!(token_path_in(1, true, env(&[])), None);
    }

    /// The file is written in a test folder, never the user's own.
    #[test]
    fn the_token_file_is_replaced_and_private() {
        let dir = std::env::temp_dir().join(format!("localslides-token-test-{}", std::process::id()));
        let path = dir.join("sub").join("control-1.token");
        write_token_file_at(&path, "tok-0123456789abcdef").expect("first write");
        write_token_file_at(&path, "tok-1123456789abcdef").expect("replaced");
        assert_eq!(std::fs::read_to_string(&path).expect("read").trim(), "tok-1123456789abcdef");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).expect("metadata").permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().expect("folder")), 0o700);
            // A looser leftover is replaced, not reused.
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666)).expect("loosen");
            write_token_file_at(&path, "tok-2123456789abcdef").expect("replaced again");
            assert_eq!(mode(&path), 0o600);
        }
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}
