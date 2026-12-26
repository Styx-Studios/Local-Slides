//! What the command line prints, and what it refuses, with no window and nothing left behind.

use crate::run::{Profile, app, run};

const TOKEN: &str = "0123456789abcdef-a-token";

#[test]
fn help_and_h_print_the_options_and_exit() {
    for flag in ["--help", "-h"] {
        let out = app(&Profile::new(), &[flag]);
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success(), "{flag}: status {:?}, stderr: {stderr}", out.status);
        assert!(stdout.starts_with("Usage: localslides "), "{flag}: stdout: {stdout}");
        let options = ["--sample", "--show", "--control PORT", "--control-token TOKEN", "--version, -V", "--help, -h"];
        for option in options {
            assert!(stdout.contains(option), "{flag}: {option} missing from: {stdout}");
        }
        assert!(stderr.is_empty(), "{flag}: stderr: {stderr}");
    }
}

/// Exit code 2 and one line on standard error. An unknown option was taken for a file and opened a
/// window; a wrong port opened one with no control channel. No value is repeated: one in the wrong
/// place may be the token.
#[test]
fn a_command_line_with_something_wrong_is_refused() {
    let port = "--control needs a port number from 1 to 65535";
    let cases: [(&[&str], &str); 7] = [
        (&["--smaple"], "unknown option --smaple (localslides --help lists them)"),
        (&["plans.pptx", "--smaple=C:\\private\\plans.pptx"], "unknown option --smaple (localslides --help lists them)"),
        (&["--control", "79791"], port),
        (&["--control", TOKEN, "--control", "7979"], port),
        (&["--control", "--sample"], port),
        (&["--control-token", "--sample"], "--control-token needs a token of at least 16 characters"),
        (&["--control-token=0123456789abcdef-a-token"], "--control-token takes its value as the next argument (argument 1)"),
    ];
    for (args, why) in cases {
        let out = run(&Profile::new(), args, |program| {
            program.env("LOCALSLIDES_CONTROL_PORT", "7979");
        });
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stderr), format!("localslides: {why}\n"), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

/// What only prints makes no settings folder and keeps no log.
#[test]
fn a_command_line_that_opens_nothing_leaves_nothing_behind() {
    for args in [&["--version"][..], &["-V"], &["--control", "--version"], &["--help"], &["--smaple"], &["--control", "abc"]] {
        let profile = Profile::new();
        let out = app(&profile, args);
        assert_eq!(profile.entries(), Vec::<String>::new(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        if args.contains(&"--version") {
            assert!(out.status.success() && out.stdout.starts_with(b"localslides "), "{args:?}");
        }
    }
}

/// An argument that isn't valid Unicode panicked the app before it read any.
#[cfg(unix)]
#[test]
fn an_argument_that_isnt_unicode_is_told_without_a_panic() {
    use std::os::unix::ffi::OsStringExt;
    let out = app(&Profile::new(), &["--control".into(), std::ffi::OsString::from_vec(b"79\xe979".to_vec())]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "localslides: --control needs a port number from 1 to 65535\n");
}
