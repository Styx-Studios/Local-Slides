//! The program itself, run with command lines that end before any window, built as one test binary.
mod command_line;
#[cfg(windows)]
mod opengl_probe_copy;
mod run;
