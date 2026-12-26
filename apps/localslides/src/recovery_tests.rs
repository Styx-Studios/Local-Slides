use localslides_engine::Session;
use localslides_ui_egui::Services;
use serde_json::json;

use super::*;
use crate::test_temp::Folder;

/// Long enough for a small presentation on a busy machine.
const TIME: Duration = Duration::from_secs(20);

fn folder(dir: &Folder) -> PathBuf {
    dir.path().join("Recovery")
}

/// An app that starts with the copies in `dir`.
fn started(dir: &Folder) -> (SlideApp, Recovery) {
    let mut app = SlideApp::new(Session::new(), Services::default());
    let mut recovery = Recovery::new(folder(dir), &mut app);
    recovery.reopen(&mut app);
    (app, recovery)
}

/// A changed presentation called `title`, in the app.
fn change(app: &mut SlideApp, title: &str) {
    app.run("file.new", json!({})).unwrap();
    app.session.active_mut().unwrap().title = title.into();
    app.run("slide.new", json!({"layout": "blank"})).unwrap();
}

/// The session ends: how many presentations have no copy.
fn end(app: &SlideApp, recovery: &mut Recovery, time: Duration) -> usize {
    let copies = recovery.session_ending(app);
    Recovery::wait(copies, Instant::now() + time)
}

/// Leaves the copy of a presentation called `title`, as the end of the session does.
fn leave_a_copy(dir: &Folder, title: &str) {
    let mut app = SlideApp::new(Session::new(), Services::default());
    let mut recovery = Recovery::new(folder(dir), &mut app);
    change(&mut app, title);
    assert_eq!(end(&app, &mut recovery, TIME), 0);
}

fn copies_in(dir: &Folder) -> Vec<(u64, String)> {
    copies::list(&folder(dir)).into_iter().map(|(uid, meta)| (uid, meta["title"].as_str().unwrap_or_default().to_owned())).collect()
}

fn marked(dir: &Folder) -> Vec<String> {
    let none = Session::new();
    copies::waiting(&none, &folder(dir)).into_iter().filter(|copy| copy.tries > 0).map(|copy| copy.title.replace(" (Recovered)", "")).collect()
}

/// The titles open, sorted, without the note that they were recovered.
fn reopened(app: &SlideApp) -> Vec<String> {
    let title = |d: &localslides_engine::DocState| d.title().replace(" (Recovered)", "");
    let mut titles: Vec<_> = app.session.documents().iter().map(title).collect();
    titles.sort();
    titles
}

/// The copies the person was told of, by title, sorted.
fn told(app: &mut SlideApp) -> Vec<String> {
    let Some(dialog) = app.dialog.take() else { return Vec::new() };
    let mut titles: Vec<_> = dialog.params.as_array().unwrap().iter().map(|copy| copy["title"].as_str().unwrap().to_owned()).collect();
    titles.sort();
    titles
}

/// The whole way: the session ends with work in two presentations and one with nothing to save, and the
/// next start has the two, unsaved, until the person saves or closes them.
#[test]
fn the_end_of_the_session_keeps_every_unsaved_presentation() {
    let dir = Folder::new("recovery-round");
    let kept = dir.path().join("Kept.deckcraft");
    {
        let (mut app, mut recovery) = started(&dir);
        assert!(!folder(&dir).exists(), "a start makes nothing");
        change(&mut app, "One");
        app.run("file.new", json!({})).unwrap();
        change(&mut app, "Two");
        assert_eq!(end(&app, &mut recovery, TIME), 0);
        assert_eq!(end(&app, &mut recovery, TIME), 0, "the second phase finds them there");
        assert_eq!(copies_in(&dir).len(), 2);
        // The process ends here: `on_exit` does not run.
    }
    let (mut app, mut recovery) = started(&dir);
    assert_eq!(reopened(&app), ["One", "Two"]);
    assert!(app.session.documents().iter().all(|d| d.is_dirty() && d.path.is_none() && d.doc.slides.len() == 2));
    assert_eq!(app.status.as_ref().map(|s| s.0.as_str()), Some("Recovered 2 unsaved presentations from the last session"));
    while recovery.tick(&mut app) {}
    assert_eq!(copies_in(&dir).len(), 2, "kept while they are unsaved");
    app.run("file.saveAs", json!({"path": kept})).unwrap();
    assert_eq!(copies_in(&dir).len(), 1);
    app.session.set_active(app.session.documents().iter().position(|d| d.is_dirty()).unwrap());
    app.run("file.close", json!({"discard": true})).unwrap();
    recovery.close(&app);
    assert!(copies_in(&dir).is_empty());
}

/// The first frames that draw it end the app: twice in a row, and the next start goes without it.
#[test]
fn a_copy_that_ends_the_app_is_not_opened_at_every_start() {
    let dir = Folder::new("recovery-crash");
    leave_a_copy(&dir, "Bad");
    for start in 1..=2 {
        let (mut app, mut recovery) = started(&dir);
        assert_eq!(reopened(&app), ["Bad"], "start {start}");
        assert!(recovery.tick(&mut app), "the frames come by themselves");
        assert!(app.dialog.is_none());
        // The process ends here.
    }
    for _ in 0..2 {
        let (mut app, mut recovery) = started(&dir);
        assert!(reopened(&app).is_empty());
        assert!(!recovery.tick(&mut app));
        let file = app.dialog.as_ref().unwrap().params[0]["file"].as_str().unwrap().to_owned();
        assert!(Path::new(&file).exists(), "{file}");
        assert_eq!(told(&mut app), ["Bad"]);
        recovery.tick(&mut app);
        assert!(app.dialog.is_none(), "once in each start");
    }
}

/// A start whose frames are drawn until nothing more of the copies comes, or until one of `bad` is drawn,
/// which ends the process: `None`.
fn drawn(dir: &Folder, bad: &[&str]) -> Option<(SlideApp, Recovery)> {
    let (mut app, mut recovery) = started(dir);
    for _ in 0..500 {
        let more = recovery.tick(&mut app);
        if reopened(&app).iter().any(|title| bad.contains(&title.as_str())) {
            return None;
        }
        if !more {
            return Some((app, recovery));
        }
    }
    panic!("the frames never end");
}

/// The bad copies are found one by one, and the good ones are never left behind with them.
#[test]
fn a_copy_that_ends_the_app_when_drawn_does_not_take_the_good_ones() {
    for (all, bad) in [(&["A", "Bad", "C"][..], &["Bad"][..]), (&["B", "Bad", "D", "Worse"], &["Bad", "Worse"])] {
        let dir = Folder::new("recovery-crash-many");
        for title in all {
            leave_a_copy(&dir, title);
        }
        for crash in 0..=bad.len() {
            assert!(drawn(&dir, bad).is_none(), "{all:?}, start {crash}");
        }
        for _ in 0..2 {
            let (mut app, _recovery) = drawn(&dir, bad).expect("a start without the bad ones");
            let good: Vec<_> = all.iter().filter(|title| !bad.contains(title)).collect();
            assert_eq!(reopened(&app).iter().collect::<Vec<_>>(), good);
            assert_eq!(told(&mut app), bad);
            assert_eq!(copies_in(&dir).len(), all.len());
        }
    }
}

/// A computer turned off in the first frames counts once, and a start that goes well forgets it. One that
/// finds no graphics draws no frame, and says nothing about the copies.
#[test]
fn a_good_copy_survives_starts_that_did_not_end_well() {
    let dir = Folder::new("recovery-interrupted");
    leave_a_copy(&dir, "Good");
    for _ in 0..3 {
        assert_eq!(reopened(&started(&dir).0), ["Good"], "no frame");
    }
    type Way = fn(&mut SlideApp, &mut Recovery);
    let ways: [Way; 3] = [
        |app, recovery| {
            let frames = (0..100).take_while(|_| recovery.tick(app)).count();
            assert!((3..100).contains(&frames), "{frames}");
        },
        |app, recovery| {
            recovery.tick(app);
            end(app, recovery, TIME);
        },
        |app, recovery| {
            recovery.tick(app);
            recovery.close(app);
        },
    ];
    for (i, goes_well) in ways.into_iter().enumerate() {
        let (mut app, mut recovery) = started(&dir);
        recovery.tick(&mut app);
        assert_eq!(marked(&dir), ["Good"]);
        drop((app, recovery));
        let (mut app, mut recovery) = started(&dir);
        assert_eq!(reopened(&app), ["Good"], "after one interrupted start, {i}");
        goes_well(&mut app, &mut recovery);
        assert!(marked(&dir).is_empty() && copies_in(&dir).len() == 1, "{i}");
    }
}

/// A panic while one is read: the others open, and this one stays and is told. What ends the process there
/// has been written down before, against that copy alone. One that can't be read is told too, and one that
/// another instance took meanwhile is not, and keeps the mark it has from there.
#[test]
fn a_copy_that_cannot_be_opened_does_not_take_the_start_with_it() {
    let dir = Folder::new("recovery-panic");
    for title in ["First", "Bad", "Taken", "Broken", "Last"] {
        leave_a_copy(&dir, title);
    }
    let mut app = SlideApp::new(Session::new(), Services::default());
    let mut recovery = Recovery::new(folder(&dir), &mut app);
    let taken = copies_in(&dir).into_iter().find(|(_, title)| title == "Taken").unwrap().0;
    let file = |name: String| folder(&dir).join(name);
    let (other, theirs) = (copies::instance_id() ^ (1 << 40), file(format!("{taken}.opening")));
    let lock = std::fs::File::create(file(format!("owner-{other}.lock"))).unwrap();
    recovery.reopen_with(&mut app, &|app, root, copy| {
        assert_eq!(marked(&dir), std::slice::from_ref(&copy.title), "this one alone");
        match copy.title.as_str() {
            // The last one written comes first.
            "Last" => {
                lock.try_lock().unwrap();
                std::fs::write(file(format!("{taken}.json")), json!({"title": "Taken", "owner": other}).to_string()).unwrap();
                copies::mark(root, taken, 1);
            }
            "Taken" => panic!("it is open elsewhere"),
            "Bad" => panic!("a panic of the test"),
            "Broken" => std::fs::write(&copy.file, "not a presentation").unwrap(),
            _ => {}
        }
        open_copy(app, root, copy)
    });
    assert_eq!(reopened(&app), ["First", "Last"]);
    assert!(marked(&dir).is_empty(), "the start went on");
    recovery.tick(&mut app);
    assert_eq!(told(&mut app), ["Bad", "Broken"]);
    assert_eq!(copies_in(&dir).len(), 5);
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "1");
    lock.unlock().unwrap();
}

/// The frames after a start, or after the person asks for the copies, until nothing more comes: `false` when
/// one of them draws `bad`, which ends the process.
fn frames(app: &mut SlideApp, recovery: &mut Recovery, bad: &str) -> bool {
    for _ in 0..500 {
        let more = recovery.tick(app);
        if reopened(app).iter().any(|title| title == bad) {
            return false;
        }
        if !more {
            return true;
        }
    }
    panic!("the frames never end");
}

/// The computer lost power twice in the first frames, and good copies are blocked with the bad one. The person
/// asks for them: the good ones come back for good, and the bad one is still counted.
#[test]
fn the_person_can_try_the_blocked_copies_again() {
    let dir = Folder::new("recovery-asked");
    for title in ["A", "Bad", "C"] {
        leave_a_copy(&dir, title);
    }
    for (uid, _) in copies_in(&dir) {
        copies::mark(&folder(&dir), uid, TRIES);
    }
    for (asks, told_before) in [(1, vec!["A", "Bad", "C"]), (2, vec!["A", "Bad"]), (3, vec!["Bad"])] {
        let (mut app, mut recovery) = started(&dir);
        assert!(frames(&mut app, &mut recovery, "Bad"), "the bad one is not opened by itself, {asks}");
        assert!(marked(&dir).iter().all(|title| told_before.contains(&title.as_str())));
        let blocked = told(&mut app);
        assert!(blocked.contains(&"Bad".to_string()) && blocked.iter().all(|title| told_before.contains(&title.as_str())), "{asks}: {blocked:?}");
        app.run("file.recovery.open", json!({})).unwrap();
        assert!(!frames(&mut app, &mut recovery, "Bad"), "ask {asks}: they all come, until the bad one");
    }
    let (mut app, mut recovery) = started(&dir);
    assert!(frames(&mut app, &mut recovery, "Bad"));
    assert_eq!((reopened(&app), told(&mut app)), (vec!["A".to_string(), "C".to_string()], vec!["Bad".to_string()]));
    let bad = copies::waiting(&app.session, &folder(&dir)).pop().unwrap();
    assert_eq!((bad.title.as_str(), bad.tries), ("Bad", TRIES + 3));
}

/// The message about the blocked copies does not name one that has opened.
#[test]
fn a_blocked_copy_that_opens_is_told_no_more() {
    let dir = Folder::new("recovery-asked-good");
    leave_a_copy(&dir, "Good");
    copies::mark(&folder(&dir), copies_in(&dir)[0].0, TRIES);
    let (mut app, mut recovery) = started(&dir);
    // Before the message had its turn.
    app.run("file.recovery.open", json!({})).unwrap();
    assert!(frames(&mut app, &mut recovery, ""));
    assert_eq!((reopened(&app), app.dialog.is_none()), (vec!["Good".to_string()], true));
    assert!(marked(&dir).is_empty());
    drop((app, recovery));
    assert_eq!(reopened(&started(&dir).0), ["Good"], "as any other from here on");
}

/// `len` bytes of sound that no compression makes smaller.
fn noise(len: u32) -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + len).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    // PCM, mono, 8 kHz, 16 bits.
    for field in [16, 1 | 1 << 16, 8000, 16000, 2 | 16 << 16] {
        wav.extend(u32::to_le_bytes(field));
    }
    wav.extend(b"data");
    wav.extend(len.to_le_bytes());
    let mut last = 1u32;
    wav.extend((0..len).map(|_| {
        last ^= last << 13;
        last ^= last >> 17;
        last ^= last << 5;
        last.to_be_bytes()[0]
    }));
    wav
}

/// Writing takes as long as the media is big, and the time is short: the small ones are on the disk first.
#[test]
fn the_end_of_the_session_writes_the_small_presentations_first() {
    let dir = Folder::new("recovery-order");
    let mut app = SlideApp::new(Session::new(), Services::default());
    let mut recovery = Recovery::new(folder(&dir), &mut app);
    let mut order = Vec::new();
    for (title, media) in [("Small", 0), ("Heavy", 3 << 20), ("Medium", 1 << 20)] {
        change(&mut app, title);
        if media > 0 {
            let wav = localslides_engine::cmd::base64_encode(&noise(media));
            app.run("insert.audio", json!({"name": "clip.wav", "data": wav})).unwrap();
        }
        order.push((media, app.session.active().unwrap().uid));
    }
    order.sort_unstable();
    // Nobody waits: each is looked for as it comes to the disk.
    let (count, done) = recovery.session_ending(&app);
    for at in 0..count {
        assert!(done.recv_timeout(TIME).unwrap());
        let there = |uid: u64| folder(&dir).join(format!("{uid}.json")).exists();
        assert!(order[..=at].iter().all(|(_, uid)| there(*uid)), "{at}");
    }
    let written = |uid: u64| std::fs::metadata(folder(&dir).join(format!("{uid}.json"))).unwrap().modified().unwrap();
    assert!(order.windows(2).all(|two| written(two[0].1) <= written(two[1].1)));
}

/// What was not opened waits for the dialog that is on the screen.
#[test]
fn what_was_not_opened_is_told_after_the_dialog_on_the_screen() {
    let dir = Folder::new("recovery-told-later");
    std::fs::create_dir_all(folder(&dir)).unwrap();
    std::fs::write(folder(&dir).join("7.deckcraft"), "not a presentation").unwrap();
    let (mut app, mut recovery) = started(&dir);
    app.run("app.about", json!({})).unwrap();
    recovery.tick(&mut app);
    assert_eq!(app.dialog.take().unwrap().id, "about");
    recovery.tick(&mut app);
    assert_eq!(told(&mut app), [""]);
}

/// The interface does not pay for the size of the presentation. `LOCALSLIDES_RECOVERY_SLIDES=2000` with
/// `--release` and `--nocapture` measures a big one.
#[test]
fn a_big_presentation_is_written_off_the_thread_of_the_interface() {
    let slides = std::env::var("LOCALSLIDES_RECOVERY_SLIDES").ok().and_then(|n| n.parse().ok()).unwrap_or(600);
    let dir = Folder::new("recovery-big");
    let mut sample = Session::new();
    localslides_engine::sample::open_sample(&mut sample).unwrap();
    let mut deck = (*sample.active().unwrap().doc).clone();
    let some = deck.slides.clone();
    while deck.slides.len() < slides {
        for slide in &some {
            let id = u32::try_from(deck.slides.len()).unwrap() + 10_000;
            deck.slides.push(slide.clone());
            std::sync::Arc::make_mut(deck.slides.last_mut().unwrap()).id.0 = id;
        }
    }
    let shapes: usize = deck.slides.iter().map(|s| s.shapes.len()).sum();
    let mut session = Session::new();
    session.add_document(localslides_engine::DocState::new(deck, None, "Big".into()));
    let mut app = SlideApp::new(session, Services::default());
    app.run("slide.new", json!({"layout": "blank"})).unwrap();
    app.logic(&egui::Context::default());
    let mut recovery = Recovery::new(folder(&dir), &mut app);
    let start = Instant::now();
    let copies = recovery.session_ending(&app);
    let asked = start.elapsed();
    // Written here, every answer would be there by now.
    assert_eq!((copies.0, copies.1.try_recv()), (1, Err(std::sync::mpsc::TryRecvError::Empty)), "{asked:?}");
    assert_eq!(Recovery::wait(copies, Instant::now() + TIME * 6), 0);
    let count = app.session.documents()[0].doc.slides.len();
    println!("{count} slides, {shapes} shapes: on the interface's thread {asked:?}; on disk {:?}", start.elapsed());
    let start = Instant::now();
    assert!(started(&dir).0.session.active().unwrap().is_dirty());
    println!("opened again in {:?}", start.elapsed());
}
