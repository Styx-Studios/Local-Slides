//! The command line, read whole before anything with an effect: `--version`, `--help` and an option
//! the app does not have print and end, with no folder, no log and no window.

use std::ffi::{OsStr, OsString};
use std::num::NonZeroU16;
use std::path::PathBuf;

use localslides_mcp::control_auth::MIN_TOKEN_LEN;

/// What to open, and how.
#[derive(Default, PartialEq, Eq)]
pub struct Request {
    pub files: Vec<String>,
    /// Files whose names aren't valid Unicode.
    pub other_files: Vec<PathBuf>,
    /// Open the sample presentation.
    pub sample: bool,
    /// Start the slide show.
    pub show: bool,
    pub control_port: Option<u16>,
    pub control_token: Option<String>,
}

/// Without the token: this ends up in the message of a failed test.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { files, other_files, sample, show, control_port, control_token } = self;
        write!(f, "{files:?} {other_files:?} sample: {sample} show: {show} port: {control_port:?} token: {}", control_token.is_some())
    }
}

/// What the command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    Open(Request),
    Version,
    Help,
    /// Nothing opens: what to say on standard error, before exit code 2.
    Refused(String),
}

/// An argument and its place on the line, from 1.
type Arg = (OsString, usize);

/// Reads the arguments after the program's name.
///
/// What begins with `-` is an option, and one the app doesn't have is refused: taken for a file, it
/// would open a window. After `--` everything is a file, so `-- -draft.pptx` opens one whose name
/// begins with `-`. A `-` alone is a file name, as the app reads no presentation from standard input.
/// `--version` and `--help` win over what is wrong elsewhere on the line. A message never repeats a
/// value: one in the wrong place may be the control token.
pub fn read(args: impl IntoIterator<Item = OsString>) -> Asked {
    let mut request = Request::default();
    let mut refused: Option<String> = None;
    let mut only_files = false;
    let mut args = args.into_iter().zip(1usize..).peekable();
    while let Some((arg, n)) = args.next() {
        if only_files || !is_option(&arg) {
            match arg.into_string() {
                Ok(file) => request.files.push(file),
                Err(arg) => request.other_files.push(arg.into()),
            }
            continue;
        }
        let read = match arg.to_str() {
            Some("--") => {
                only_files = true;
                Ok(())
            }
            Some("--version" | "-V") => return Asked::Version,
            Some("--help" | "-h") => return Asked::Help,
            // The process serial number older macOS adds when Finder launches the app.
            Some(a) if a.starts_with("-psn_") => Ok(()),
            Some("--sample") => {
                request.sample = true;
                Ok(())
            }
            Some("--show") => {
                request.show = true;
                Ok(())
            }
            // An option after one of these stays an option.
            Some("--control") => port(args.next_if(|(next, _)| !is_option(next))).map(|port| request.control_port = Some(port)),
            Some("--control-token") => token(args.next_if(|(next, _)| !is_option(next))).map(|token| request.control_token = Some(token)),
            Some(a) => Err(match ["--control", "--control-token"].into_iter().find(|name| a.split('=').next() == Some(name)) {
                Some(name) => format!("{name} takes its value as the next argument (argument {n})"),
                None => unknown(&arg),
            }),
            None => Err(unknown(&arg)),
        };
        if let Err(why) = read {
            refused.get_or_insert(why);
        }
    }
    refused.map_or(Asked::Open(request), Asked::Refused)
}

/// Its name alone, never what is stuck to it (`--opton=secret`).
fn unknown(arg: &OsStr) -> String {
    format!("unknown option {} (localslides --help lists them)", craft_mcp::control_auth::option_name(&arg.to_string_lossy()))
}

/// Whether `arg` begins with `-` and says more than that.
fn is_option(arg: &OsStr) -> bool {
    arg.len() > 1 && arg.as_encoded_bytes().starts_with(b"-")
}

/// The port after `--control`. Not 0, for any free one: the clients look for the token by the port
/// they were given.
fn port(value: Option<Arg>) -> Result<u16, String> {
    let port = value.and_then(|(value, _)| value.to_str()?.parse::<NonZeroU16>().ok());
    port.map(NonZeroU16::get).ok_or_else(|| "--control needs a port number from 1 to 65535".into())
}

/// The port in `LOCALSLIDES_CONTROL_PORT`. A wrong one is refused as the argument is: whoever set it would wait for
/// a channel that never opens.
pub fn port_of_environment(value: Option<OsString>) -> Result<Option<u16>, String> {
    let Some(value) = value.filter(|value| !value.is_empty()) else { return Ok(None) };
    let port = value.to_str().and_then(|value| value.trim().parse::<NonZeroU16>().ok());
    port.map(|port| Some(port.get())).ok_or_else(|| "LOCALSLIDES_CONTROL_PORT needs a port number from 1 to 65535".into())
}

/// The token after `--control-token`, without the spaces around it.
fn token(value: Option<Arg>) -> Result<String, String> {
    let token = value.and_then(|(value, _)| Some(value.to_str()?.trim().to_owned()));
    token.filter(|token| token.len() >= MIN_TOKEN_LEN).ok_or_else(|| format!("--control-token needs a token of at least {MIN_TOKEN_LEN} characters"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef";

    #[test]
    fn a_wrong_port_in_the_environment_is_refused() {
        let read = |value: &str| port_of_environment(Some(value.into()));
        assert_eq!((port_of_environment(None), read(""), read(" 7979 ")), (Ok(None), Ok(None), Ok(Some(7979))));
        for wrong in ["0", "65536", "-1", "port", " "] {
            assert!(read(wrong).unwrap_err().contains("LOCALSLIDES_CONTROL_PORT"), "{wrong:?}");
        }
    }

    fn asked(args: &[&str]) -> Asked {
        read(args.iter().map(OsString::from))
    }

    fn opened(args: &[&str]) -> Request {
        match asked(args) {
            Asked::Open(request) => request,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    fn refused(args: &[&str]) -> String {
        match asked(args) {
            Asked::Refused(why) => why,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    #[test]
    fn files_and_the_known_options_open_the_window() {
        assert_eq!(asked(&[]), Asked::Open(Request::default()));
        let request = opened(&["a.pptx", "--sample", "talk.pptx", "--show", "--control", "7979", "--control-token", TOKEN, "b c.ppsx"]);
        assert_eq!(request.files, ["a.pptx", "talk.pptx", "b c.ppsx"]);
        assert_eq!((request.sample, request.show, request.control_port, request.control_token.as_deref()), (true, true, Some(7979), Some(TOKEN)));
        let request = opened(&["--sample", "--control", "7979"]);
        assert_eq!((request.sample, request.show, request.control_port), (true, false, Some(7979)));
        // A flag has no value.
        assert_eq!(refused(&["--show=2"]), "unknown option --show (localslides --help lists them)");
    }

    #[test]
    fn finder_process_serial_number_is_not_a_file() {
        assert_eq!(opened(&["-psn_0_1234567", "talk.pptx"]).files, ["talk.pptx"]);
    }

    #[test]
    fn an_unknown_option_is_refused_by_its_name_alone() {
        for (args, name) in [
            (&["--smaple"][..], "--smaple"),
            (&["--smaple=C:\\private\\plans.pptx"], "--smaple"),
            (&["-x"], "-x"),
            (&["plans.pptx", "--read-only"], "--read-only"),
            (&["--probe-opengl-driver"], "--probe-opengl-driver"),
            (&["--version=1"], "--version"),
        ] {
            assert_eq!(refused(args), format!("unknown option {name} (localslides --help lists them)"), "{args:?}");
        }
    }

    #[test]
    fn a_name_that_begins_with_a_dash_opens_after_two_dashes() {
        assert_eq!(opened(&["--", "-draft.pptx", "--sample"]).files, ["-draft.pptx", "--sample"]);
        assert_eq!(opened(&["./-draft.pptx", "-"]).files, ["./-draft.pptx", "-"]);
        assert_eq!(refused(&["-draft.pptx"]), "unknown option -draft (localslides --help lists them)");
    }

    /// A wrong or missing value is an error, and never the next option: `--control-token --sample`
    /// took `--sample` for the token.
    #[test]
    fn a_wrong_value_is_told_without_repeating_it() {
        const PORT: &str = "--control needs a port number from 1 to 65535";
        const SECRET: &str = "--control-token needs a token of at least 16 characters";
        for args in [
            &["--control"][..],
            &["--control", "--sample"],
            &["--control", "-5"],
            &["--control", "0"],
            &["--control", "79791"],
            &["--control", TOKEN],
        ] {
            assert_eq!(refused(args), PORT, "{args:?}");
        }
        for args in [&["--control-token"][..], &["--control-token", "--sample"], &["--control-token", "short"], &["--control-token", ""]] {
            assert_eq!(refused(args), SECRET, "{args:?}");
        }
        assert_eq!(refused(&["--control=7979"]), "--control takes its value as the next argument (argument 1)");
        assert_eq!(refused(&["a.pptx", &format!("--control-token={TOKEN}")]), "--control-token takes its value as the next argument (argument 2)");
        // The first thing wrong is the one told.
        assert_eq!(refused(&["--control", "abc", "--control", "7979", "--nope"]), PORT);
    }

    #[test]
    fn version_and_help_win_over_what_is_wrong() {
        assert_eq!(asked(&["--control", "--version"]), Asked::Version);
        assert_eq!(asked(&["-V"]), Asked::Version);
        assert_eq!(asked(&["--nope", "a.pptx", "-h"]), Asked::Help);
        assert_eq!(asked(&["--help"]), Asked::Help);
    }

    #[test]
    fn a_request_shown_does_not_show_the_token() {
        assert!(!format!("{:?}", asked(&["--control-token", TOKEN])).contains(TOKEN));
    }

    /// Text that isn't Unicode panicked the app: a file opens by its real path, and anything else is
    /// refused.
    #[test]
    fn arguments_that_are_not_unicode() {
        #[cfg(unix)]
        let odd = |text: &[u8]| -> OsString { std::os::unix::ffi::OsStringExt::from_vec(text.to_vec()) };
        // A lone surrogate, in the place of the one byte that isn't UTF-8.
        #[cfg(windows)]
        let odd = |text: &[u8]| -> OsString {
            let wide: Vec<u16> = text.iter().map(|&b| if b < 0x80 { u16::from(b) } else { 0xD800 }).collect();
            std::os::windows::ffi::OsStringExt::from_wide(&wide)
        };
        let file = odd(b"caf\xe9.pptx");
        let Asked::Open(request) = read([file.clone()]) else { panic!("a file opens") };
        assert_eq!((request.files.len(), request.other_files), (0, vec![PathBuf::from(file)]));
        for (option, value) in [("--control", &b"79\xe979"[..]), ("--control-token", b"0123456789abcdef\xe9")] {
            assert!(matches!(read([option.into(), odd(value)]), Asked::Refused(why) if why.contains(option)), "{option}");
        }
        assert_eq!(read([odd(b"--opt\xe9secret")]), Asked::Refused("unknown option --opt (localslides --help lists them)".into()));
    }
}
