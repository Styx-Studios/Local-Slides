//! The desktop app's settings files, `ui.json` ([`UiState`]) and `prefs.json`
//! ([`localslides_engine::Prefs`]), in the per-user settings folder. They are files on disk that a
//! crash, a full disk or a hand edit can leave damaged, so reading never fails and never trusts
//! them: an unreadable, oversized or malformed file gives the defaults, and the values of a
//! well-formed one are brought into range ([`UiState::sanitized`], `Prefs::sanitized`). Writing
//! goes through a temporary file and a rename, so a crash mid-write leaves the old file.
//!
//! [`Store`] writes them when a setting has changed and stayed so for a moment, and again when the app
//! closes or the session of the system ends. Several copies of the app share the files: a save writes
//! only what this one changed since it last loaded or saved them ([`merge`]), and holds a lock from the
//! read to the rename.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use localslides_engine::Prefs;
use serde_json::{Map, Value};

use crate::{RECENT_MAX, UiState};

pub const UI_FILE: &str = "ui.json";
pub const PREFS_FILE: &str = "prefs.json";
/// Larger settings files are not settings.
pub const MAX_BYTES: u64 = 4 << 20;

/// How long a save waits for another process's save to finish before going ahead anyway: a save takes
/// milliseconds, and a process stuck holding the lock mustn't stop this one from saving.
pub const LOCK_WAIT: Duration = Duration::from_secs(2);
/// The same at the end of the system's session, which gives the app a few seconds for everything.
pub const LOCK_WAIT_AT_SESSION_END: Duration = Duration::from_millis(150);

/// How often the settings are compared with the files': a changed one is saved when it is still the same
/// at the next look.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// Settings that keep changing (a pane being dragged) are saved this often all the same.
const CHANGING_FOR: Duration = Duration::from_secs(5);
/// A save that failed is tried again after this long, or when the app closes.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The JSON in `path`, when it is a regular file of a sane size that holds a `T`.
fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        log::warn!("{}: not a settings file; using the defaults", path.display());
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            log::warn!("{}: {e}; using the defaults", path.display());
            None
        }
    }
}

/// The saved UI state and preferences in `dir` (each `None` when missing or unusable).
pub fn load(dir: &Path) -> (Option<UiState>, Option<Prefs>) {
    (read::<UiState>(&dir.join(UI_FILE)).map(UiState::sanitized), read::<Prefs>(&dir.join(PREFS_FILE)).map(Prefs::sanitized))
}

/// What both files hold, as JSON objects.
#[derive(Clone, Debug, Default, PartialEq)]
struct Both {
    ui: Value,
    engine: Value,
}

impl Both {
    fn of(ui: &UiState, prefs: &Prefs) -> Result<Self, String> {
        let json = |value: Result<Value, serde_json::Error>| value.map_err(|e| format!("cannot serialize: {e}"));
        Ok(Self { ui: json(serde_json::to_value(ui))?, engine: json(serde_json::to_value(prefs))? })
    }
}

/// The settings of this process and the folder they are kept in. A run without settings has none, and
/// only the app's `main` makes one outside the tests.
pub struct Store {
    dir: PathBuf,
    /// The settings as this process last loaded or saved them.
    base: Both,
    watch: Watch,
    /// The last save failed, and that was logged.
    failed: bool,
}

impl Store {
    /// Applies what the settings folder `dir` holds to `ui` and `prefs`.
    pub fn load(dir: &Path, ui: &mut UiState, prefs: &mut Prefs) -> Self {
        let (saved_ui, saved_prefs) = load(dir);
        if let Some(saved) = saved_ui {
            *ui = saved;
        }
        if let Some(saved) = saved_prefs {
            *prefs = saved;
        }
        // As a save gives them back, so what nobody touched compares equal.
        let base = Both::of(ui, prefs).unwrap_or_default();
        Self { dir: dir.to_owned(), base, watch: Watch::default(), failed: false }
    }

    /// Called every frame: saves the settings a moment after they changed. A change with no other frame
    /// after it asks `ctx` for the one that saves it.
    pub fn tick(&mut self, ui: &UiState, prefs: &Prefs, ctx: &egui::Context, now: Instant) {
        match self.watch.look(now, &self.base, || Both::of(ui, prefs).ok()) {
            Look::Rest => {}
            Look::Again(after) => ctx.request_repaint_after(after),
            Look::Save(ours) => {
                let again = match self.folder().map(|()| lock(&self.dir, Duration::ZERO)) {
                    // Another process is saving: not worth a wait in the middle of a frame.
                    Ok(Lock::Busy) => LOOK_EVERY,
                    held => {
                        let saved = held.and_then(|held| self.save_holding(ours, held));
                        if self.told(saved) {
                            return;
                        }
                        RETRY_AFTER
                    }
                };
                self.watch.put_off(now, again);
                ctx.request_repaint_after(again);
            }
        }
    }

    /// Saves the settings now, waiting up to `wait` for another process that is saving.
    pub fn save(&mut self, ui: &UiState, prefs: &Prefs, wait: Duration) {
        let saved = Both::of(ui, prefs).and_then(|ours| {
            self.folder()?;
            let held = lock(&self.dir, wait);
            self.save_holding(ours, held)
        });
        self.told(saved);
    }

    fn folder(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("cannot create {}: {e}", self.dir.display()))
    }

    /// Logs why a save failed, once until one works. Gives back whether it worked.
    fn told(&mut self, saved: Result<(), String>) -> bool {
        match saved {
            Ok(()) => self.failed = false,
            Err(e) if !self.failed => {
                self.failed = true;
                log::warn!("settings: {e}");
            }
            Err(e) => log::debug!("settings: {e}"),
        }
        !self.failed
    }

    /// Writes both files, each merged with what other processes saved there since this one loaded or
    /// saved it, and makes `ours` the new base: a setting changed here before this save and by another
    /// process after it then keeps the other's value. `held` lasts from the read to the rename.
    fn save_holding(&mut self, ours: Both, held: Lock) -> Result<(), String> {
        save_file(&self.dir.join(UI_FILE), &self.base.ui, &ours.ui, UiState::sanitized)?;
        self.base.ui = ours.ui;
        save_file(&self.dir.join(PREFS_FILE), &self.base.engine, &ours.engine, Prefs::sanitized)?;
        self.base.engine = ours.engine;
        drop(held);
        Ok(())
    }
}

/// Writes `ours` to `file`, with the settings this process left as they are in `base` taken from the
/// file.
fn save_file<T: serde::de::DeserializeOwned + serde::Serialize>(file: &Path, base: &Value, ours: &Value, sane: fn(T) -> T) -> Result<(), String> {
    let merged = match (base, ours, disk(file, sane)) {
        (Value::Object(base), Value::Object(ours), Some(disk)) => Value::Object(merge(base, ours, &disk)),
        _ => ours.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&merged).map_err(|e| format!("cannot serialize: {e}"))?;
    if std::fs::read(file).is_ok_and(|now| now == bytes) {
        return Ok(());
    }
    replace(file, &bytes).map_err(|e| format!("cannot save {}: {e}", file.display()))
}

/// The settings `file` holds now, each as this version reads it. One it doesn't have is left out: it
/// would read as the default, which nobody chose.
fn disk<T: serde::de::DeserializeOwned + serde::Serialize>(file: &Path, sane: fn(T) -> T) -> Option<Map<String, Value>> {
    if !file.exists() {
        return None;
    }
    let raw = read::<Value>(file)?;
    let Value::Object(mut settings) = serde_json::to_value(sane(T::deserialize(&raw).ok()?)).ok()? else { return None };
    settings.retain(|key, _| raw.get(key).is_some());
    Some(settings)
}

/// `ours`, with every setting that is as in `base` taken from `disk`. A setting both changed takes this
/// process's value, but for the lists, which keep the entries of both.
fn merge(base: &Map<String, Value>, ours: &Map<String, Value>, disk: &Map<String, Value>) -> Map<String, Value> {
    let merged = |(key, ours): (&String, &Value)| {
        let value = match (key.as_str(), base.get(key), ours, disk.get(key)) {
            (_, _, ours, None) => ours.clone(),
            (_, Some(base), ours, Some(disk)) if base == ours => disk.clone(),
            ("recent", Some(Value::Array(base)), Value::Array(ours), Some(Value::Array(disk))) => merge_recent(base, ours, disk, RECENT_MAX),
            ("acEntries" | "acRemoved", Some(Value::Array(base)), Value::Array(ours), Some(Value::Array(disk))) => merge_entries(base, ours, disk),
            _ => ours.clone(),
        };
        (key.clone(), value)
    };
    ours.iter().map(merged).collect()
}

/// A list with the latest first: what this process added or used again, then the file's, without what
/// this process removed.
fn merge_recent(base: &[Value], ours: &[Value], disk: &[Value], max: usize) -> Value {
    // What wasn't used again is still in the order of `base`, at the end.
    let mut old = base.iter().rev();
    let untouched = ours.iter().rev().take_while(|entry| old.any(|other| other == *entry)).count();
    let used = ours.get(..ours.len().saturating_sub(untouched)).unwrap_or_default();
    let kept = disk.iter().filter(|entry| !used.contains(entry) && (ours.contains(entry) || !base.contains(entry)));
    Value::Array(used.iter().chain(kept).take(max).cloned().collect())
}

/// The AutoCorrect entries: the file's, without those this process removed or changed, then those it
/// added.
fn merge_entries(base: &[Value], ours: &[Value], disk: &[Value]) -> Value {
    // `["replace", "with"]`, or a text alone.
    let replaces = |entry: &Value| entry.get(0).unwrap_or(entry).clone();
    let added: Vec<_> = ours.iter().filter(|entry| !base.contains(entry)).collect();
    let kept = disk.iter().filter(|entry| ours.contains(entry) || !base.contains(entry));
    let kept = kept.filter(|entry| added.iter().all(|new| replaces(new) != replaces(entry)));
    Value::Array(kept.chain(added.iter().copied()).cloned().collect())
}

/// When the preferences are looked at, and what they were at the last look.
#[derive(Default)]
struct Watch {
    /// Not looked at before then.
    next: Option<Instant>,
    /// Changed preferences not saved yet, and when a change was first seen.
    changed: Option<(Both, Instant)>,
}

#[derive(Debug, PartialEq)]
enum Look {
    Rest,
    /// Too soon to say: look again after this long.
    Again(Duration),
    Save(Both),
}

impl Watch {
    /// Compares the preferences `now` with the `base` last loaded or saved.
    fn look(&mut self, now: Instant, base: &Both, prefs: impl FnOnce() -> Option<Both>) -> Look {
        if let Some(next) = self.next
            && now < next
        {
            // For the change of the last frame before the app rests.
            return Look::Again(next.saturating_duration_since(now));
        }
        self.next = Some(now + LOOK_EVERY);
        let Some(ours) = prefs() else { return Look::Rest };
        if ours == *base {
            self.changed = None;
            return Look::Rest;
        }
        let (settled, since) = match &self.changed {
            Some((last, since)) => (*last == ours, *since),
            None => (false, now),
        };
        if settled || now.saturating_duration_since(since) >= CHANGING_FOR {
            self.changed = None;
            return Look::Save(ours);
        }
        self.changed = Some((ours, since));
        Look::Again(LOOK_EVERY)
    }

    /// The save did not happen: nothing is looked at before `after`.
    fn put_off(&mut self, now: Instant, after: Duration) {
        self.next = Some(now + after);
    }
}

/// The turn to read, merge and replace the settings files.
enum Lock {
    /// Taken, until this is dropped.
    Held { _file: std::fs::File },
    /// Another process still has it.
    Busy,
    /// There is no lock to take: its file can't be opened or locked.
    None,
}

/// Takes the advisory lock of the settings folder (`.prefs.lock`), waiting up to `wait` for it, so
/// that two processes saving at once (logging out closes every window together) take turns.
fn lock(dir: &Path, wait: Duration) -> Lock {
    let lock = dir.join(".prefs.lock");
    let file = match std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&lock) {
        Ok(file) => file,
        Err(e) => {
            log::debug!("settings: cannot open {}, saving without it: {e}", lock.display());
            return Lock::None;
        }
    };
    let start = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Lock::Held { _file: file },
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < wait => std::thread::sleep(Duration::from_millis(10)),
            Err(std::fs::TryLockError::WouldBlock) => return Lock::Busy,
            Err(e) => {
                log::debug!("settings: cannot lock {}, saving without it: {e}", lock.display());
                return Lock::None;
            }
        }
    }
}

/// Writes `bytes` to a file beside `path` and renames it over `path`, so a failed or interrupted
/// write leaves what was there. A `path` that is a symbolic link (settings kept with other dotfiles)
/// stays one: what it points at is replaced.
fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target = if cfg!(unix) { std::fs::canonicalize(path).ok() } else { None };
    let path = target.as_deref().unwrap_or(path);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let write = || {
        let mut file = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        // On the disk before the name is: a power cut must not leave an empty file in the place of the old one.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    };
    let written = write();
    if written.is_err()
        && let Err(e) = std::fs::remove_file(&tmp)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::debug!("{} stays behind: {e}", tmp.display());
    }
    written
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod store_tests;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn save(dir: &Path, ui: &UiState, prefs: &Prefs) {
        Store { dir: dir.to_owned(), base: Both::default(), watch: Watch::default(), failed: false }.save(ui, prefs, LOCK_WAIT);
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("localslides-settings-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn damaged_settings_files_give_the_defaults() {
        let d = dir("damaged");
        let cases: [&[u8]; 6] = [b"", b"{", b"\xFF\xFE garbage", b"[1, 2, 3]", b"{\"zoom\": \"big\"}", b"null"];
        for bytes in cases {
            std::fs::write(d.join(UI_FILE), bytes).unwrap();
            std::fs::write(d.join(PREFS_FILE), bytes).unwrap();
            let (ui, prefs) = load(&d);
            // Prefs has no `zoom`, so that case is a valid (default) Prefs.
            assert!(ui.is_none(), "{:?}", String::from_utf8_lossy(bytes));
            assert!(prefs.is_none() || bytes.starts_with(b"{\"zoom"), "{:?}", String::from_utf8_lossy(bytes));
        }
        // A folder where a file should be, and an oversized file.
        std::fs::remove_file(d.join(UI_FILE)).unwrap();
        std::fs::create_dir(d.join(UI_FILE)).unwrap();
        std::fs::write(d.join(PREFS_FILE), vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(matches!(load(&d), (None, None)));
        // Nothing there at all.
        assert!(matches!(load(&d.join("missing")), (None, None)));
    }

    #[test]
    fn out_of_range_values_are_brought_into_range() {
        let d = dir("ranges");
        let recent: Vec<String> = (0..5000).map(|i| format!("/tmp/deck{i}.pptx")).collect();
        let ui = serde_json::json!({
            "zoom": 1.0e30, "sorterZoom": -4.0, "uiScale": 1.0e9, "notesHeight": 1.0e30,
            "thumbsWidth": -1.0e30, "paneWidth": 3.4e38, "tab": "x".repeat(10_000), "pane": "y".repeat(500),
            "recent": recent,
        });
        let prefs = serde_json::json!({"gridSpacing": 0.0, "duplicateOffset": 1.0e300, "undoLimit": u64::MAX, "recoveryMinutes": -5.0, "author": "a".repeat(100_000)});
        std::fs::write(d.join(UI_FILE), ui.to_string()).unwrap();
        std::fs::write(d.join(PREFS_FILE), prefs.to_string()).unwrap();
        let (ui, prefs) = load(&d);
        let (ui, prefs) = (ui.unwrap(), prefs.unwrap());
        assert_eq!(ui.zoom, Some(*crate::ZOOM_RANGE.end()));
        assert_eq!((ui.sorter_zoom, ui.ui_scale), (0.5, 3.0));
        assert!(ui.notes_height <= 2000.0 && ui.thumbs_width >= 60.0 && ui.pane_width <= 520.0);
        assert_eq!((ui.tab.as_str(), ui.pane.as_deref()), ("Home", None));
        assert_eq!(ui.recent.len(), crate::RECENT_MAX);
        assert_eq!(prefs.grid_spacing, Prefs::default().grid_spacing);
        assert_eq!(prefs.duplicate_offset, 1000.0);
        assert_eq!(prefs.undo_limit, localslides_engine::MAX_UNDO_LIMIT);
        assert_eq!(prefs.recovery_minutes, 0.1);
        assert_eq!(prefs.author.chars().count(), 256);
        // A zero or negative zoom means "fit".
        std::fs::write(d.join(UI_FILE), r#"{"zoom": 0}"#).unwrap();
        assert_eq!(load(&d).0.unwrap().zoom, None);
    }

    #[test]
    fn saving_round_trips_and_leaves_no_temporary_file() {
        let d = dir("save");
        let ui = UiState { zoom: Some(1.5), recent: vec!["/a.pptx".into()], ..Default::default() };
        let prefs = Prefs { author: "Ann".into(), units: localslides_geom::Unit::Centimeters, ..Default::default() };
        save(&d.join("nested"), &ui, &prefs);
        let (u, p) = load(&d.join("nested"));
        assert_eq!(u.unwrap().zoom, Some(1.5));
        let p = p.unwrap();
        assert_eq!((p.author.as_str(), p.units), ("Ann", localslides_geom::Unit::Centimeters));
        let names: Vec<String> =
            std::fs::read_dir(d.join("nested")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        // A settings folder that is a file: nothing saved, no panic.
        std::fs::write(d.join("blocked"), "file").unwrap();
        save(&d.join("blocked"), &ui, &prefs);
    }

    #[test]
    fn the_check_at_startup_is_on_for_an_older_file_and_survives_being_off() {
        // A `ui.json` written before the option existed: the missing field takes its default, on.
        let d = dir("update-check");
        std::fs::write(d.join(UI_FILE), r#"{"zoom": 1.5}"#).unwrap();
        let ui = load(&d).0.expect("an older file still loads");
        assert!(ui.check_updates_at_startup, "an older settings file opens with the check at start on");

        let off = UiState { check_updates_at_startup: false, ..Default::default() };
        save(&d, &off, &Prefs::default());
        let ui = load(&d).0.expect("the file it saved loads");
        assert!(!ui.check_updates_at_startup, "the option off is what comes back");
    }

    /// The window opens with the worst `ui.json` values once they are sanitized; a zoom of
    /// 10,000 % used to panic in egui and 1e30 exhausted memory at start-up.
    #[test]
    fn the_window_opens_with_hostile_saved_state() {
        let hostile = UiState {
            zoom: Some(1.0e30),
            notes_height: 1.0e30,
            thumbs_width: -1.0e30,
            pane: Some("format".into()),
            pane_width: 1.0e30,
            ..Default::default()
        };
        for ui in [hostile.clone().sanitized(), UiState { zoom: Some(1.0e4), ..Default::default() }] {
            let mut app = crate::SlideApp::new(localslides_engine::Session::with_new(), crate::Services::default());
            // The second case is not sanitized: the canvas keeps a stray zoom in range itself.
            app.ui = ui;
            let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
                |ui, app: &mut crate::SlideApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                app,
            );
            h.run_steps(4);
            assert!(h.state().canvas_scale <= *crate::ZOOM_RANGE.end() + 1e-3, "{}", h.state().canvas_scale);
        }
    }
}
