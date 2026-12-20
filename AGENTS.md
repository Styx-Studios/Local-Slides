# AGENTS.md — Local Slides

Independent fork of deckcraft (DeckCraft, ArtCraft), rebranded for João's Local suite.
Pure Rust + egui. No account, no telemetry, no dependency on third-party servers.

## How work reaches `main` (common to every Local app)

This repository is one of the Local apps. The suite-wide rules live in the maintainer's private
`dev-notes` repository (`AGENTS.md`, `MEMORY.md`, `docs/git-protocol.md`, `docs/planos/padrao-craft.md`).
**If you are an agent and that repository is not on this machine, stop and ask the maintainer before
changing anything:** the rules below are the summary, not the whole.

- **Never in the main checkout.** Work in a worktree `<root>/worktree-claude/<repo>-<topic>` on a
  branch `claude/<topic>`, created from an up-to-date `origin/main`; push the branch. The main
  checkout stays clean on `main`. Nothing is committed directly to `main`.
- **Commits:** in Portuguese, one intent per commit, no `Co-Authored-By`. Everything published in the
  repository (README, ROADMAP, docs, code comments, this file) is in English.
- **Local gate before every push:** `cargo xtask ci` (format, clippy with `-D warnings`, build, unit
  and kittest tests, the app's own checks, `cargo deny`, the `local-libs` mirror check). Never
  `cargo fmt --all`: it reformats the vendored code in `libs/`. Changed `packaging/`? The gate still
  runs: tests read the `.wxs`, `.desktop` and metainfo files.
- **Release only through `release.sh`** (`Styx-Studios-Crates/scripts/release.sh <app> <branch> <X.Y.Z>`
  in `dev-notes`): it merges the green branch, bumps the version, waits for CI on `main` and pushes
  the tag; GitHub Actions builds and publishes. Never create a tag or a release by hand. Changes that
  do not alter the binary (docs, this file, README, workflows, `deny.toml`) need no release: open a
  pull request from the `claude/<topic>` branch, wait for green CI and merge it; no version bump, no tag.
- **Delivery standard** for code and UI:
  - a clean-context review of each unit before the next one;
  - a test that fails without the change for every bug, and a test for every new function;
    `cargo test` never reads or writes the user's real settings, files or AI connections;
  - UI: a visual pass in light and dark, at the window's minimum width and at about 1100 px, using
    mouse **and** keyboard;
  - accessibility: every new or touched control has a name, the right role and works from the
    keyboard (visible focus, Tab order, Enter/Space, Esc), with an automatic kittest check on the
    AccessKit tree;
  - docs that the change made false (README, ROADMAP, this file) fixed in the same change.
- **Dependencies:** every added, removed or updated dependency needs the committed `Cargo.lock` and a
  line in the suite's dependency inventory (kept in a private repository of the organization). No git dependencies.
- **Shared code** (`craft-update`, `craft-mcp`, `craft-ai-ui`, `craft-icons`, `craft-palette` under
  `libs/craft-libs/crates/`, the fonts under `assets/craft-fonts/`, and `libs/local-ai/` where the app
  has it): these are mirrors of `Styx-Studios/local-libs` and `Styx-Studios/local-ai`. Change them at
  the source and sync; `scripts/check-mirror.sh` fails otherwise.
- **Secrets:** never read, copy or print keys, keystores, passphrases or `.env` files.

## Rules
- **No git sources:** no dependency may point to `git+` (CI checks this).
  Everything comes from crates.io (pinned by the lock) or from `libs/`/`vendor/` (vendored at the
  exact revs the upstream pins).
- **Disk:** on the maintainer's workstation the `target/` policy of `dev-notes` (`MEMORY.md` §4) applies; elsewhere, `cargo clean` when done.
- **Lints:** a new workspace crate gets `[lints] workspace = true` in its `Cargo.toml`; the root of the production crate declares the required lint attributes before the modules (`//!` docs may come first).

## Structure
- `crates/` — engine and modules (`localslides-*`), in layers L0–L7 (`cargo xtask layers`)
- `apps/localslides` — desktop app + control channel; `apps/localslides-cli` — CLI/MCP
- `libs/` — vendored forks: `craft-libs` (c5a1cbf, with `vendor/krilla`), `egui` (079906a),
  `winit` (3fd7ae6)
- `packaging/` — Windows (WiX/MSI per-machine and per-user), Linux (AppImage/deb/rpm/FHS tar with `install.sh`), Arch (PKGBUILD),
  macOS, FreeBSD
- `scripts/check-mirror.sh` — checks the crates and assets (`craft-fonts`) mirrored from `local-libs` against the source (CI and `xtask ci`)
- `xtask/` — build/CI tasks (`cargo xtask ci`, `fmt`, `layers`, `bench`, `assets`)

## Agent-native (MCP)
`crates/mcp` (stdio server + headless/`Remote` backends of the control channel; the channel's token,
handshake and token file are in `crates/mcp/src/control_auth.rs`, used by the app's
`apps/localslides/src/control_server.rs` and by `Remote`) and
`localslides-cli mcp` (headless or `--connect PORT|HOST:PORT`, loopback only). The suite's shared crate
is **`craft-mcp`** (source `local-libs`, mirror in `libs/craft-libs/crates/mcp`), used here
for `--connect`; `run --script` (alias of `--cmd-file`) accepts JSON Lines or an array of steps;
`commands --search TEXT` filters the catalog. The `--automation-read-root/write-root` flags are
repeatable (multi-root, as in deckcraft). Docs: `docs/mcp.md`.

## Build
```
cargo build --locked          # debug
cargo test --locked           # tests (on Windows: -- --test-threads=1, UI tests); the vendored fonts are always included (.cargo/config.toml), same as CI
cargo xtask ci                # the local gate: fmt, pdf-deps, clippy, tests, assets, layers, cargo-deny, local-libs mirrors
packaging/windows/package.ps1 # MSI + portable (Windows)
packaging/linux/package.sh    # AppImage/deb/rpm/tar (Linux)
```

Technical rules for the code (never-crash, layers, everything is a command, assets policy):
`docs/architecture.md`; syncing with the upstream (what comes in and what stays out):
`docs/UPSTREAM-SYNC.md`. State and queue: `ROADMAP.md`.


## Upstream and the `C:\Dev\storytold` folder

Mentions of `storytold/*` in code, comments, docs and attributions (NOTICE/ATTRIBUTION) are historical reference and a license obligation. **Nothing** is read from `C:\Dev\storytold` at build, test or release: everything comes from the repo itself (crates.io pinned by the lock + vendored `libs/`/`vendor/` + vendored `assets/craft-fonts`). That folder exists only as a local reference for the `sync-upstream` skill.
