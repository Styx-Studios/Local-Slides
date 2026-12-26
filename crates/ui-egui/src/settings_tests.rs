//! Saving the settings while the app runs, and with other copies of it open.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("localslides-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("left behind: {} ({e})", self.0.display());
        }
    }
}

/// A copy of the program that starts now.
struct Running {
    ui: UiState,
    prefs: Prefs,
    store: Store,
}

impl Running {
    fn start(dir: &Folder) -> Self {
        let (mut ui, mut prefs) = (UiState::default(), Prefs::default());
        let store = Store::load(&dir.0, &mut ui, &mut prefs);
        Self { ui, prefs, store }
    }

    fn save(&mut self) {
        self.store.save(&self.ui, &self.prefs, LOCK_WAIT);
    }
}

fn saved(dir: &Folder, file: &str) -> Value {
    serde_json::from_slice(&std::fs::read(dir.0.join(file)).unwrap()).unwrap()
}

fn entry(from: &str, to: &str) -> (String, String) {
    (from.into(), to.into())
}

/// Two copies open: the last to close wrote back what it had loaded, and the other's choices and recent
/// files were lost.
#[test]
fn a_copy_that_closes_keeps_what_another_one_saved() {
    let dir = Folder::new("settings-two");
    {
        let mut first = Running::start(&dir);
        first.ui.recent = vec!["old.pptx".into(), "older.pptx".into()];
        first.prefs.ac_entries = vec![entry("zug", "Zug"), entry("zog", "Zog")];
        first.save();
    }
    let (mut a, mut b) = (Running::start(&dir), Running::start(&dir));
    b.ui.ruler = true;
    b.ui.recent.insert(0, "b.pptx".into());
    b.prefs.ac_entries = vec![entry("zug", "Zug"), entry("bee", "Bee"), entry("both", "b")];
    b.save();
    a.ui.gridlines = true;
    // Used again: it goes to the front.
    a.ui.recent = vec!["older.pptx".into(), "old.pptx".into()];
    a.prefs.ac_entries.extend([entry("ant", "Ant"), entry("both", "a")]);
    a.save();
    let (ui, engine) = (saved(&dir, UI_FILE), saved(&dir, PREFS_FILE));
    assert_eq!((&ui["ruler"], &ui["gridlines"]), (&json!(true), &json!(true)));
    assert_eq!(ui["recent"], json!(["older.pptx", "b.pptx", "old.pptx"]));
    assert_eq!(engine["acEntries"], json!([["zug", "Zug"], ["bee", "Bee"], ["ant", "Ant"], ["both", "a"]]), "{engine}");
    // And b, closing with nothing new, writes back none of what it had.
    b.save();
    assert_eq!((saved(&dir, UI_FILE), saved(&dir, PREFS_FILE)), (ui, engine));
}

/// The app with no close: a choice is in the file a moment later, and frames with nothing changed write
/// nothing.
#[test]
fn a_changed_setting_is_saved_while_the_app_is_open() {
    let dir = Folder::new("settings-open");
    let ctx = egui::Context::default();
    let mut app = Running::start(&dir);
    let start = Instant::now();
    let at = |app: &mut Running, seconds: f32| app.store.tick(&app.ui, &app.prefs, &ctx, start + Duration::from_secs_f32(seconds));
    for second in 0..8u8 {
        at(&mut app, f32::from(second));
    }
    let file = dir.0.join(UI_FILE);
    assert!(!file.exists(), "nothing changed, nothing written");
    app.ui.ruler = true;
    // Where the person is in a presentation is no setting.
    app.ui.comment_focus = Some((1, 2));
    app.ui.smartart_drafts = (3, vec!["typed".into()]);
    at(&mut app, 8.0);
    at(&mut app, 8.5);
    assert!(!file.exists(), "neither at the first look nor at every frame");
    at(&mut app, 9.1);
    let ui = saved(&dir, UI_FILE);
    assert_eq!(ui["ruler"], json!(true));
    assert!(ui.get("commentFocus").is_none() && !ui.to_string().contains("typed"), "{ui}");
}

#[test]
fn settings_that_keep_changing_are_saved_every_few_seconds() {
    let (mut watch, start, base) = (Watch::default(), Instant::now(), Both::default());
    let mut saves = Vec::new();
    for second in 1..=13u64 {
        let now = Both { ui: json!(second), engine: json!(0) };
        if let Look::Save(both) = watch.look(start + Duration::from_secs(second), &base, || Some(now)) {
            saves.push(both.ui);
        }
    }
    assert_eq!(saves, [json!(6), json!(12)]);
}

/// A save that fails is told once, leaves the file as it was, and works when tried again.
#[test]
fn a_failed_save_keeps_the_old_file_and_is_tried_again() {
    let dir = Folder::new("settings-failed");
    let mut app = Running::start(&dir);
    app.save();
    // A folder with the temporary file's name.
    let squatter = dir.0.join(format!(".{UI_FILE}.{}.tmp", std::process::id()));
    std::fs::create_dir(&squatter).unwrap();
    app.ui.ruler = true;
    app.save();
    assert!(app.store.failed);
    assert_eq!(saved(&dir, UI_FILE)["ruler"], json!(false));
    std::fs::remove_dir(&squatter).unwrap();
    app.save();
    assert!(!app.store.failed);
    assert_eq!(saved(&dir, UI_FILE)["ruler"], json!(true));
}

#[test]
fn a_save_waits_for_another_process_saving_at_the_same_moment() {
    let dir = Folder::new("settings-lock");
    let held = lock(&dir.0, Duration::ZERO);
    assert!(matches!(held, Lock::Held { .. }), "the lock is free");
    assert!(matches!(lock(&dir.0, Duration::ZERO), Lock::Busy));
    let path = dir.0.clone();
    let waiting = std::thread::spawn(move || matches!(lock(&path, LOCK_WAIT), Lock::Held { .. }));
    std::thread::sleep(Duration::from_millis(100));
    drop(held);
    assert!(waiting.join().unwrap(), "it went ahead without the lock");
}

#[cfg(unix)]
#[test]
fn a_link_stays_a_link() {
    let dir = Folder::new("settings-link");
    let (link, file) = (dir.0.join("ui.json"), dir.0.join("kept.json"));
    std::fs::write(&file, "old").unwrap();
    std::os::unix::fs::symlink(&file, &link).unwrap();
    replace(&link, b"new").unwrap();
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(std::fs::read(&file).unwrap(), b"new");
}
