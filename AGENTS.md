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

## Opening the window (`apps/localslides/src/main.rs`)
- **The first statement of `main` answers the OpenGL probe**, and nothing may come before it: the copy of the app
  that tries the driver runs `main` down to there. A test checks the source, and `tests/it/opengl_probe_copy.rs`
  runs the copy. Then the command line (`args.rs`): what only prints or is refused (an unknown option, exit
  code 2) ends before any folder, log or window; `tests/it/command_line.rs` holds it to that in a profile of its own.
- **`craft_platform::graphics::Launch`** opens the window: on Windows it chooses the backends (`WGPU_BACKEND` decides
  alone) and starts a second time when the first finds no graphics. When nothing opens it says so in the language of
  the settings, the exit code is not 0, and `logs/graphics.log` in the settings folder has the record.
- **Settings** (`crates/ui-egui/src/settings.rs`) are merged into the file a moment after they change, when the
  system's session ends and at exit, under a lock and through a temporary file: what another copy of the app saved is kept.
- **No test reaches the system of whoever runs it**: an app is made without the updater's folders and the AI's
  connections, and only `main` calls `SlideApp::use_system` (`crates/ui-egui/src/system.rs`). `system_tests.rs` reads
  the sources and lists the files that may name each way to the system.

## Closing the app (`crates/ui-egui/src/closing.rs`)
- **An update** closes every window through the normal quit, whose question covers presentations alone, so it waits
  while `holds_open_work` says so: an unsaved presentation; text typed in a field that has not reached the
  presentation; in any window, a slide show or a dialog that takes something (`ONLY_SHOW` lists those that don't; a
  new dialog holds until it is placed there); a file being read; the name of a shape or section; a reply in the Comments
  pane; a freeform being drawn; the button of the mouse down or a text field with the keyboard; the AI's dialogs,
  connections and answers. An answer that says nothing new for 10 minutes stops counting. Not held, and lost: a
  question typed to the assistant whose field no longer has the keyboard, and the chat itself.
- **Under a modal** (the update's card, a dialog) the keyboard is the modal's: what reads keys outside a field asks
  `widgets::key_pressed`, `enter_pressed` or `modal_open`, and `widgets::left_field` tells a field that lost the
  keyboard to a modal from one the person left. New fields, dialogs and shortcuts use them.
- **With a field or a button focused** the keys are its own, but for those of the presentation as a whole: Save, Save As,
  Open, New, Print and the show (`presentation_key` in `crates/ui-egui/src/app/keys.rs`, the whole list; Ctrl+W on a
  button only, as a field deletes a word with it). They run as the frame ends, with the text of the field, once per
  press, and not under a modal, a dialog, the palette or an open menu.
- **A text field that gives its text late** (when the person leaves it) says what it holds every time it is drawn, by
  `SlideApp::field_holds` (`crates/ui-egui/src/typed.rs`): the notes, the outline, SmartArt and alternative text do.
  The text then goes in its own presentation, slide and shape whichever window is drawn, when the field is left, when
  it is no longer drawn, and before a save, an export, a print, an undo, a redo or a close; and AutoRecover's copy of
  the end of the session has it. That is the only copy of the text (`text_held`, `notes_held`): the field keeps no
  draft. What it is typed over (`Typed::over`) is compared before it is used, and text over something that an undo or
  another command changed or took away is dropped. A number field (`widgets::spinner`) has `widgets::subject` in its
  id. An id kept in egui for a slide or a shape has the presentation's `uid` in it: two new presentations have the
  same slide ids. No typed text is kept by the number of a slide, line, section or comment alone.
- **The question about saving** is opened by `ask_to_save` alone, which puts the update's offer away: it is drawn over all.
- **The end of the Windows session** asks nothing and writes no file of the person's: `apps/localslides/src/recovery.rs`
  writes an AutoRecover copy of every unsaved presentation of every window, on a thread, and waits 1.5 seconds at most
  in each of the two phases, the light presentations first. Text still in a field (notes, outline, SmartArt,
  alternative text, properties) goes into the copy alone. The next start opens the copies as unsaved presentations. One
  that ended the app twice stays closed, and a message says where it is; File > Open > Recover Unsaved Presentations
  (`file.recovery.open`) tries those again, one at a time, and still counts the tries. A lock tells the copies of a
  running app from those of one that ended, and nobody deletes another's.
  Not in a copy: what is typed in a dialog, a name or a reply to a comment, a number typed in a field with steppers
  (`widgets::spinner`: size, position, spacing) before Enter or a click elsewhere, a colour code before Enter, and the
  undo history.
  A quit loses such a number too, and Ctrl+S saves without it. The copies that AutoRecover writes by the clock don't have
  the text still in a field: only the one of the end of the session does.
  `LOCALSLIDES_NO_RECOVERY` turns all of it off.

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
