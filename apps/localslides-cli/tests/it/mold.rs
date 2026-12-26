//! The suite's agent-native mould in Local Slides: a `--script` array, `commands --search`, and
//! `mcp --connect` taking a bare loopback port while refusing any other host.

use std::path::PathBuf;
use std::process::{Command, Output};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_localslides-cli")).args(args).output().unwrap()
}

fn stdout(o: &Output) -> String {
    assert!(o.status.success(), "exit {:?}\nstderr: {}", o.status, String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    assert!(!o.status.success(), "exit {:?}\nstdout: {}", o.status, String::from_utf8_lossy(&o.stdout));
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// A folder for one test, gone when the test ends, passing or not.
struct Folder(PathBuf);

impl std::ops::Deref for Folder {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // Windows keeps a deleted file's name while another program (an antivirus) still has it open.
        for _ in 0..20 {
            match std::fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(25)),
            }
        }
        eprintln!("left behind: {}", self.0.display());
    }
}

fn dir(name: &str) -> Folder {
    let d = std::env::temp_dir().join(format!("localslides-cli-mould-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Folder(d)
}

#[test]
fn a_script_may_be_a_json_array() {
    let d = dir("array");
    let script = d.join("steps.json");
    std::fs::write(&script, r#"["slide.next", {"command": "slide.next", "params": {}}]"#).unwrap();
    let save = d.join("out.deckcraft");
    let o = cli(&["run", "--sample", "--script", script.to_str().unwrap(), "--save", save.to_str().unwrap()]);
    stdout(&o);
    assert!(save.exists(), "the run saved the presentation");
}

#[test]
fn a_bad_array_step_names_its_index_and_command() {
    let d = dir("bad");
    let script = d.join("steps.json");
    std::fs::write(&script, r#"["slide.next", {"command": "nope.nothing"}]"#).unwrap();
    let e = stderr(&cli(&["run", "--sample", "--script", script.to_str().unwrap()]));
    assert!(e.contains("[1]") && e.contains("nope.nothing"), "{e}");
}

#[test]
fn commands_search_filters_the_catalogue() {
    let all = stdout(&cli(&["commands"]));
    let found = stdout(&cli(&["commands", "--search", "format"]));
    let (all, found) = (all.lines().count(), found.lines().count());
    assert!(found > 0 && found < all, "{found} of {all}");
    for line in stdout(&cli(&["commands", "--search", "format"])).lines() {
        assert!(line.to_lowercase().contains("format"), "{line}");
    }
}

/// The CLI with no control token of the user's and user folders that don't exist, so `--connect`
/// never reads the real token file.
fn cli_without_token(args: &[&str]) -> Output {
    let home = std::env::temp_dir().join(format!("localslides-cli-mould-no-home-{}", std::process::id()));
    Command::new(env!("CARGO_BIN_EXE_localslides-cli"))
        .args(args)
        .env_remove("LOCALSLIDES_CONTROL_TOKEN")
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &home)
        .output()
        .unwrap()
}

#[test]
fn connect_takes_a_bare_port_and_refuses_a_public_host() {
    let e = stderr(&cli_without_token(&["mcp", "--connect", "1"]));
    assert!(e.contains("127.0.0.1:1"), "{e}");
    let e = stderr(&cli_without_token(&["mcp", "--connect", "192.168.1.5:7990"]));
    assert!(e.contains("loopback only"), "{e}");
}
