//! Workspace tooling: `cargo xtask <command>`.
//!
//! Pure Rust (std + serde_json). External tools (`cargo`, `curl`, `tar`) are
//! invoked through `std::process::Command`.

mod assets;
mod bench;
mod ico;
mod layers;
mod pdf_deps;
mod stats;
mod version;
mod wix_check;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  wix             the Windows installer sources still build with WiX (local-libs wix-check;
                  Windows only; also first in `ci`)
  fmt             fmt --check for the workspace's own packages (never the vendored trees in libs/)
  assets          check that every icon/image/font/asset is attributed in ATTRIBUTION.md
  pdf-deps        verify pinned writer sources and the production feature boundary
  layers          enforce the crate dependency layering (plan/architecture.md §3)
  test            workspace tests (cargo nextest when installed, else cargo test), then doctests
  ci              fmt --check, pdf-deps, clippy -D warnings, test, doctest, assets, layers, cargo-deny,
                  local-libs mirrors
                  (stops at first failure)
  stats [--exact] count tests and lines per crate (--exact: ask the test harness via `-- --list`)
  bench [--save] [DECK...]
                  time open, render, save and export of the sample (and DECKs) in release, and
                  compare with docs/benchmarks/baseline.json (--save writes it)
  ico <out.ico> <in.png>...
                  pack square PNGs (<= 256 px) into a Windows .ico (see packaging/icons.sh)
";

/// The bash that runs this repository's scripts. On Windows, the one Git for Windows installs: a bare
/// `bash` resolves to `System32\bash.exe` first, the WSL launcher, and once WSL has a distribution the
/// script runs inside Linux (no git there, other paths) instead of failing to start. Looked for beside
/// the `git.exe` on the `PATH` (`<Git>\cmd\git.exe`, wherever Git is installed), then in the two
/// default install folders.
fn bash() -> std::path::PathBuf {
    if cfg!(windows) {
        let under = |var: &str, rest: &str| std::env::var_os(var).map(|dir| std::path::PathBuf::from(dir).join(rest));
        let beside_git = std::env::var_os("PATH")
            .and_then(|path| std::env::split_paths(&path).find(|dir| dir.join("git.exe").is_file()))
            .and_then(|cmd| Some(cmd.parent()?.join("bin").join("bash.exe")));
        let found = [beside_git, under("ProgramFiles", "Git/bin/bash.exe"), under("LocalAppData", "Programs/Git/bin/bash.exe")]
            .into_iter()
            .flatten()
            .find(|p| p.is_file());
        if let Some(path) = found {
            return path;
        }
    }
    "bash".into()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let result = match args.first().map(String::as_str) {
        Some("assets") => assets::run(&root()),
        Some("layers") => cmd_layers(),
        Some("fmt") => cmd_fmt(),
        Some("pdf-deps") => pdf_deps::run(&root()),
        Some("test") => cmd_test().and_then(|()| cmd_doctest()),
        Some("ci") => wix_check::around(cmd_ci),
        Some("wix") => wix_check::run(),
        Some("stats") => stats::run(&root(), rest.contains(&"--exact")),
        Some("bench") => bench::run(&root(), &rest),
        Some("ico") => ico::run(&rest),
        Some("version") => version::run(&root(), &rest),
        Some("-h" | "--help" | "help") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Workspace root (parent of the xtask crate).
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("xtask has a parent dir").to_path_buf()
}

pub fn cargo() -> Command {
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.current_dir(root());
    c
}

fn run(mut cmd: Command, what: &str) -> Result<(), String> {
    eprintln!("$ {what}");
    let status = cmd.status().map_err(|e| format!("{what}: failed to spawn: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{what}: exited with {status}")) }
}

pub fn metadata() -> Result<serde_json::Value, String> {
    let out = cargo().args(["metadata", "--format-version", "1", "--no-deps"]).output().map_err(|e| format!("cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: bad JSON: {e}"))
}

fn cmd_layers() -> Result<(), String> {
    let crates = layers::from_metadata(&metadata()?)?;
    println!("Dependency layering (plan/architecture.md §3)\n");
    println!("{:<28} {:<14} workspace deps", "crate", "layer");
    for c in &crates {
        let ws: Vec<String> = c
            .deps
            .iter()
            .filter(|d| d.workspace)
            .map(|d| {
                let k = match d.kind {
                    layers::DepKind::Normal => "",
                    layers::DepKind::Dev => " (dev)",
                    layers::DepKind::Build => " (build)",
                };
                format!("{}{k}", layers::short_name(&d.name))
            })
            .collect();
        println!("{:<28} {:<14} {}", c.name, layers::describe(layers::classify(&c.name)), ws.join(", "));
    }
    let violations = layers::check(&crates);
    println!();
    if violations.is_empty() {
        println!("OK: {} crates, no layering violations.", crates.len());
        Ok(())
    } else {
        println!("{} violation(s):", violations.len());
        for v in &violations {
            println!("  - {v}");
        }
        Err(format!("{} layering violation(s)", violations.len()))
    }
}

/// Test targets for the test build. Examples are left out so they aren't
/// linked; clippy `--all-targets` still compiles them.
const TEST_TARGETS: [&str; 4] = ["--workspace", "--lib", "--bins", "--tests"];

fn nextest_available() -> bool {
    cargo().args(["nextest", "--version"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn cmd_test() -> Result<(), String> {
    let mut c = cargo();
    let tool = if nextest_available() {
        c.args(["nextest", "run"]);
        "nextest run"
    } else {
        eprintln!("note: cargo-nextest is not installed, running cargo test (cargo install cargo-nextest --locked)");
        c.arg("test");
        "test"
    };
    c.args(TEST_TARGETS);
    run(c, &format!("cargo {tool} {}", TEST_TARGETS.join(" ")))
}

/// nextest does not run doctests.
fn cmd_doctest() -> Result<(), String> {
    let mut c = cargo();
    c.args(["test", "--workspace", "--doc"]);
    run(c, "cargo test --workspace --doc")
}

fn cmd_ci() -> Result<(), String> {
    type Step = (&'static str, Box<dyn Fn() -> Result<(), String>>);
    let steps: Vec<Step> = vec![
        (
            "fmt",
            // `cargo fmt --all` would also reformat the path dependencies under `libs/`, which keep
            // their origin style: format the workspace's own packages only (`cargo xtask fmt`).
            Box::new(cmd_fmt),
        ),
        ("pdf-deps", Box::new(|| pdf_deps::run(&root()))),
        (
            "clippy",
            Box::new(|| {
                let mut c = cargo();
                c.args(["clippy", "--workspace", "--all-targets", "--keep-going", "--", "-D", "warnings"]);
                run(c, "cargo clippy --workspace --all-targets --keep-going -- -D warnings")
            }),
        ),
        ("test", Box::new(cmd_test)),
        ("doctest", Box::new(cmd_doctest)),
        ("assets", Box::new(|| assets::run(&root()))),
        ("layers", Box::new(cmd_layers)),
        ("deny", Box::new(cmd_deny)),
        ("mirror", Box::new(cmd_mirror)),
    ];
    let mut done = Vec::new();
    for (name, f) in &steps {
        eprintln!("\n=== ci: {name} ===");
        if let Err(e) = f() {
            println!("\nCI summary:");
            for d in &done {
                println!("  ok    {d}");
            }
            println!("  FAIL  {name}: {e}");
            for (n, _) in steps.iter().skip(done.len() + 1) {
                println!("  skip  {n}");
            }
            return Err(format!("ci failed at `{name}`"));
        }
        done.push(*name);
    }
    println!("\nCI summary: all {} steps passed ({})", done.len(), done.join(", "));
    Ok(())
}

/// The workspace's own package names, for the `fmt` gate: the vendored trees under `libs/` and
/// `assets/craft-fonts/` keep their origin formatting style, so they are never formatted here.
fn workspace_packages() -> Result<Vec<String>, String> {
    let value = metadata()?;
    let packages = value["packages"].as_array().ok_or("cargo metadata: no packages list")?;
    let mut names: Vec<String> = Vec::with_capacity(packages.len());
    for p in packages {
        let name = p["name"].as_str().ok_or("cargo metadata: a package has no name")?;
        names.push(name.to_owned());
    }
    if names.is_empty() {
        return Err("cargo metadata: the workspace lists no packages".into());
    }
    Ok(names)
}

/// `cargo xtask fmt`: formats (and only checks) the workspace's own packages. `cargo fmt --all`
/// would also reformat the vendored trees under `libs/` in this repository's style, which is not
/// ours to change; the CI runs this same command, so the gate and the local check cover the same
/// files.
fn cmd_fmt() -> Result<(), String> {
    let members = workspace_packages()?;
    let mut c = cargo();
    c.arg("fmt");
    for name in &members {
        c.args(["-p", name]);
    }
    c.args(["--", "--check"]);
    run(c, "cargo fmt -p <workspace members> -- --check")
}

/// cargo-deny (licenses, bans, sources, advisories) as the CI runs it; skipped with a note when the
/// tool is not installed (`cargo install cargo-deny --locked`).
fn cmd_deny() -> Result<(), String> {
    let mut c = cargo();
    c.args(["deny", "--version"]);
    if c.output().is_ok_and(|o| o.status.success()) {
        let mut c = cargo();
        c.args(["deny", "--log-level", "error", "check", "bans", "licenses", "sources", "advisories"]);
        run(c, "cargo deny check")
    } else {
        eprintln!("note: cargo-deny not installed (cargo install cargo-deny --locked): skipped, the CI runs it");
        Ok(())
    }
}

/// The crates and assets mirrored from the local-libs against their source (`scripts/check-mirror.sh`);
/// skipped with a note when bash is unavailable.
fn cmd_mirror() -> Result<(), String> {
    let mut c = Command::new(bash());
    c.current_dir(root()).arg("scripts/check-mirror.sh");
    match c.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("scripts/check-mirror.sh: exited with {status}")),
        Err(e) => {
            eprintln!("note: bash unavailable ({e}): mirror check skipped, the CI runs it");
            Ok(())
        }
    }
}
