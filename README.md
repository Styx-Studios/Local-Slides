<p align="center">
  <img src="assets/app-icon/hicolor/256x256/apps/com.local.localslides.png" width="96" height="96" alt="Local Slides icon">
</p>

<h1 align="center">Local Slides</h1>

<p align="center">
  A presentation editor and slide show for Windows and Linux. Works offline, needs no account, written in Rust.<br>
  <a href="https://github.com/Styx-Studios/Local-Slides/releases/latest">Download</a> ·
  <a href="ROADMAP.md">Roadmap</a> ·
  <a href="#network-and-privacy">Network and privacy</a> ·
  <a href="#where-it-comes-from">Where it comes from</a> ·
  <a href="#how-it-is-made">How it is made</a>
</p>

<!-- screenshot: the editor with a deck open, thumbnails and the ribbon visible; dark and light -->

## What it does

- **Build the deck:** slide masters and the standard PowerPoint layouts, with placeholders that
  inherit position and formatting from the layout; built-in themes with their colour and font
  schemes, and further colour, font and effect schemes; sections, custom shows, speaker notes,
  comments with replies and a resolve state, headers and footers, custom slide sizes.
- **Draw:** the Office preset shapes re-derived from ECMA-376, with adjust handles; connectors that
  stay attached to the shapes they join; freeform, curve and scribble; merge shapes (union,
  combine, fragment, intersect, subtract); solid, gradient, picture and pattern fills; outlines
  with dashes and arrowheads; shadows, glow and soft edges; picture styles, artistic effects,
  background removal and compression.
- **Write:** in-place editing with character and paragraph formatting, bullets and numbering,
  columns, autofit, vertical text, fields and hyperlinks.
- **Add content:** pictures, tables, charts, SmartArt built from an outline, audio and video (the
  decoders are Rust, ported from FilmCraft).
- **Present:** transitions including Morph; entrance, emphasis, exit and motion-path animations,
  with builds by paragraph, word or letter; full-screen show; presenter view; a pen; rehearsed
  timings; media playback.
- **Keep the work:** AutoRecover copies each unsaved presentation every few minutes, and once more
  when Windows signs out or shuts down; the next start opens the copies. What you did after the last
  copy is lost in a crash or a power cut. A crash guard reports a panic instead of the window
  disappearing.
- **Automate:** every action is a command with a stable id, dispatched by the app, by
  `localslides-cli`, by a JSON control channel and by an MCP server for AI agents
  ([docs/mcp.md](docs/mcp.md)).
- **AI, optional:** deck actions and a chat panel, with your own key (see below).
- **Interface:** English, Portuguese (Brazil) and Spanish; automatic, light or dark theme.

What works well, what is weak and what is planned is in the [roadmap](ROADMAP.md).

### Keyboard only and screen readers

`Tab` and `Shift+Tab` walk every control of each screen and dialog, and `Space` or `Enter` activates the focused
one; a test walks them on every change, so a control that Tab cannot reach fails the build. Controls announce a
name and a role to screen readers through AccessKit (UI Automation on Windows, AT-SPI on Linux). We have not yet
run the app end to end with NVDA, Narrator or Orca: if something reads wrong or cannot be reached, please open an
issue.

Two places differ, on purpose. While nothing has the keyboard, the slide owns `Tab` (it indents, types a tab
character or moves to the next shape), so from the slide the ribbon is reached with the command shortcuts and
the command palette; the test takes `Tab` away from the slide to walk the ribbon, the panes and the status bar.
In the outline box of Slides from Outline, `Tab` types the tab that indents a bullet and `Esc` leaves the field;
the test does not walk the two buttons after it. The shapes and text on the slide are painted on the canvas and
are not exposed to screen readers as text yet.

## Formats

| Format | Read | Write |
|---|---|---|
| `.pptx` | yes | yes |
| `.potx` / `.ppsx` | yes | yes, from `localslides-cli` and automation only (Save As offers `.pptx` and `.deckcraft`) |
| `.deckcraft` (native; also reads `.slidecraft`) | yes | yes |
| `.thmx` (Office theme) | colours, fonts and effects | no |
| Outline `.txt` / `.md` / `.rtf` | yes (titles become slides, items become bullets) | `.txt` / `.rtf` (`.md` too, from the CLI) |
| PDF | — | slides, notes pages and handouts, with a selectable text layer |
| PNG / JPEG | — | one file per slide |
| Animated GIF | — | the deck (transitions and animations do not enter) |
| `.pptm` / `.potm` / `.ppsm`, `.ppt`, `.odp` | no | no |

The native `.deckcraft` file is a zip with a `mimetype` entry, `presentation.json`, the media and
the chart parts, kept byte for byte from the upstream, including its MIME string
`application/vnd.storyteller.deckcraft+zip`. On PPTX, whatever the app does not model is kept as it
came and written back on save, so opening and saving a deck does not throw those parts away.

## AI (optional)

The AI tab does nothing until you add a connection and your own key: any OpenAI-compatible endpoint,
including a local server through the Custom (OpenAI-compatible) entry. The key lives in the OS
keychain. It offers deck actions (generate a presentation from a topic, rewrite one slide, correct
the text of one or several slides) and a chat panel that sends the deck's outline as context.
Answers are applied through the app's own commands inside one undo group, so a failed apply rolls
back, and the AI never writes the file itself.

## Network and privacy

- Your presentations stay on your computer; the app has no server of its own.
- The app asks GitHub for a newer version when it starts; "Check for updates at startup" in
  File › Settings turns that off. The download is checked against the release's SHA-256 before anything is installed.
- The [AI tab](#ai-optional) talks only to the endpoint you configure, and only when you use it.
- Automation is local. `localslides-cli` and the MCP server run on your machine, and the app's JSON
  control channel exists only if you start the app with `--control <port>` (or set
  `LOCALSLIDES_CONTROL_PORT`; a value that is not a port stops the start, with exit code 2); it
  listens on `127.0.0.1` only and requires a token. The app makes a
  random one at start and writes it to a file in your own profile (`%USERPROFILE%\.localslides\control-<port>.token`
  on Windows, with the permissions of your user folder; `$XDG_RUNTIME_DIR/localslides/` or
  `~/.cache/localslides/` elsewhere, where only you can read it), or uses the one
  you choose with `LOCALSLIDES_CONTROL_TOKEN` or `--control-token`. `localslides-cli` reads it from
  the same places. A script that talks to the port directly must send
  `{"id":0,"method":"auth","params":{"token":"…"}}` as its first line; a connection that doesn't is
  closed without running anything (see [docs/control-protocol.md](docs/control-protocol.md)).
- No account, analytics or crash reporting.

## Download

Windows 10 version 1709 or later, 64-bit: an `.msi` for all users (into `Program Files\Local Slides`, needs administrator
rights), a `-user` `.msi` for the current account only (into `%LOCALAPPDATA%\Programs`, no UAC
prompt; pick one of the two), or a portable `.zip`. The installer makes Local Slides the default
app for `.deckcraft` and an "Open with" choice for `.pptx`, `.potx` and `.ppsx`; it never takes
those file types over from PowerPoint. Without a graphics card that DirectX 12 or OpenGL can use,
the processor draws the window, more slowly; if nothing can draw it, the app says so and does not open.

Linux x86_64: `.AppImage`, `.deb`, `.rpm`, Arch `.pkg.tar.zst` or `.tar.gz`, plus a
`localslides-cli` tarball for a machine without a desktop. All in
[Releases](https://github.com/Styx-Studios/Local-Slides/releases). macOS and FreeBSD are not
published; their packagers stay in `packaging/`. The packaging scripts also take a Windows
`x86`/`arm64` build and a Linux `aarch64` cross-build, but no such artifact is published yet.

Each release has a `SHA256SUMS.txt` with the SHA-256 of every file. To check a download, compare
its hash with the file's line there (`sha256sum <file>` on Linux, `Get-FileHash <file>` in
PowerShell). The in-app updater makes the same check and refuses a file that doesn't match.

## Where it comes from

Local Slides is a fork of [DeckCraft](https://github.com/storytold/deckcraft) by
[ArtCraft](https://getartcraft.com), licensed MIT or Apache-2.0. The base is `v0.15.1` (upstream
commit `9bac60ff`), copied without history. The editor, the renderer, the PPTX reader and writer,
the shape geometry, the sample deck and the media decoders are their work.

**Why a fork.** We wanted a set of desktop apps that look and behave the same, update and sign the
same way, and follow our own priorities: Windows and Linux first, files that stay local, AI only
with your own key, and agents able to drive every app. A fork lets us decide that without asking
the upstream to change direction.

We also wanted "written in Rust" to hold for everything the app runs. The updater and every other
network path use rustls with a RustCrypto provider, and `deny.toml` bans `ring` (partly C and
assembly) and `aws-lc` from the build.

**What changed here:**

- Name, icon, app identifiers and packaging; own CI, and a release built from a tag instead of the
  upstream's `release` branch.
- The window layer: one native window per presentation, and View ▸ New Window for a second one on
  the same deck (the upstream switches presentations inside a single window).
- Our own updater (`craft-update`) and its app card.
- `libs/` (the egui, winit and craft-libs forks, vendored at a pinned commit) and the fonts, so a
  release builds from this repository and crates.io only.
- Live automation of the open app goes through `craft-mcp`, shared by every Local app.
- No browser build: the interfaces are the desktop app and `localslides-cli`.

**What we still take from upstream:** bug fixes that matter to us (crashes, data loss, security,
file compatibility), reviewed one by one and adapted. New features and UI changes are not merged
automatically. Each sync is recorded in [docs/UPSTREAM-SYNC.md](docs/UPSTREAM-SYNC.md).

## How the app is built

The workspace is split into layers: a crate depends only on lower ones, and `cargo xtask layers`
checks it. The details are in [docs/architecture.md](docs/architecture.md).

| Part | What it holds |
|---|---|
| `crates/model`, `geom`, `color`, `fonts` | the presentation model, shape geometry, colour and font handling |
| `crates/text`, `render`, `anim` | text layout, drawing slides to pixels, animation and transition timing |
| `crates/pptx`, `format`, `pdf`, `metafile` | PPTX, `.deckcraft` and outline text, PDF export, WMF/EMF reading |
| `crates/media` and the codec crates | audio and video decoding, written in Rust |
| `crates/engine` | sessions, undo, selection and the command registry every frontend dispatches through |
| `crates/ui-egui` | the egui interface |
| `crates/mcp`, `crates/ai` | the MCP server; the AI prompts and deck actions |
| `apps/localslides`, `apps/localslides-cli` | the desktop app and the command-line tool |
| `libs/` | the vendored egui, winit, craft-libs and rustls-rustcrypto forks |

## Build from source

Rust 1.95 or newer.

```sh
git clone https://github.com/Styx-Studios/Local-Slides
cd Local-Slides
cargo run --release -p localslides                  # the app
cargo run --release -p localslides -- --sample      # the app with the sample deck
cargo xtask ci                                      # all local checks
```

On Linux the build also needs the ALSA headers for slide-show sound (`libasound2-dev` on Debian and
Ubuntu, `alsa-lib-devel` on Fedora, `alsa-lib` on Arch). Fonts are vendored in `assets/craft-fonts/`
and embedded by the build.

## How it is made

Local Slides follows the same rules as every Local app: local files and no account, Rust only
(including the UI and the cryptography), one self-contained repository per app, forks with selective
sync, governed dependencies, releases built from a tag, optional AI with your own provider,
and MCP so agents can use the app. Most of the code is written by AI coding agents from written plans, reviewed by the maintainer and held to the same checks and CI. The
reasons for each decision:
[How we make the Local apps](https://github.com/Styx-Studios/.github/blob/main/profile/README.md#how-we-make-the-local-apps).

## License

MIT or Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE));
third-party notices in [NOTICE](NOTICE). "DeckCraft" and "ArtCraft" are the names of the upstream
project and its team; this repository and its packages use only the Local Slides name. Every bundled
font, icon and image, with its author, source and licence, is in [ATTRIBUTION.md](ATTRIBUTION.md);
release builds embed the fonts of
[craft-fonts](https://github.com/storytold/craft-fonts/blob/main/ATTRIBUTION.md) (SIL Open Font
License 1.1).

Other Local apps: [the full list](https://github.com/Styx-Studios).
