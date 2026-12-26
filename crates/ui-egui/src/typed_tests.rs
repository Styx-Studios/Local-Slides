#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use egui::{Event, Key, Modifiers};
use localslides_engine::Session;

use super::*;
use crate::windows::tests::{backend, frame, input};
use crate::{Services, ViewMode, panels, sorter, status};

/// The app with `titles` open, each in a window of its own, drawn. Their slides and shapes have the same ids:
/// a title, and a SmartArt graphic, which is selected.
fn windows(titles: &[&str]) -> (egui::Context, SlideApp) {
    let ctx = backend();
    let mut app = SlideApp::new(Session::new(), Services::default());
    app.session.prefs.autocorrect = false;
    for title in titles {
        app.run("file.new", json!({})).unwrap();
        let shape = app.session.active().unwrap().doc.slides[0].shapes[0].id.0;
        app.run("text.set", json!({"id": shape, "text": title})).unwrap();
        app.run("insert.smartArt", json!({"kind": "list", "nodes": [{"text": "Node"}, {"text": "Next"}]})).unwrap();
        saved(&mut app);
        frame(&ctx, &mut app);
    }
    frame(&ctx, &mut app);
    (ctx, app)
}

fn saved(app: &mut SlideApp) {
    let doc = app.session.active_mut().unwrap();
    doc.saved_doc = doc.doc.clone();
}

/// The viewport of the window of the `i`th presentation.
fn viewport(app: &SlideApp, i: usize) -> ViewportId {
    let uid = app.session.documents()[i].uid;
    let key = app.windows.keys_in_order().into_iter().find(|key| app.windows.doc_of(*key) == Some(uid)).unwrap();
    app.windows.viewport_of(key)
}

/// Types in the field that `field` names, in the window of the `i`th presentation.
fn type_in(ctx: &egui::Context, app: &mut SlideApp, i: usize, field: Field, text: &str) {
    let (viewport, doc) = (viewport(app, i), &app.session.documents()[i]);
    let id = field(viewport, doc);
    input(viewport, Some(id), Vec::new());
    frame(ctx, app);
    frame(ctx, app);
    input(viewport, None, vec![Event::Text(text.into())]);
    frame(ctx, app);
    frame(ctx, app);
}

type Field = fn(ViewportId, &DocState) -> Id;

const FIELDS: [(&str, fn(&mut SlideApp), Field); 6] = [
    ("a title in the outline", |app| app.ui.view = ViewMode::Outline, |v, d| sorter::outline_id(v, d.uid, d.doc.slides[0].id, None)),
    ("notes", |_| {}, |_, d| status::notes_id(d)),
    ("the notes page", |app| app.ui.view = ViewMode::NotesPage, |_, d| sorter::notes_page_id(d)),
    ("a line of SmartArt", |app| app.ui.pane = Some("smartart".into()), |v, d| panels::smartart_line_id(v, (d.uid, graphic(d)), 1)),
    ("alternative text", show_alt_text, |v, d| panels::alt_text_id(v, d.uid, graphic(d))),
    ("a second line of SmartArt", |app| app.ui.pane = Some("smartart".into()), |v, d| panels::smartart_line_id(v, (d.uid, graphic(d)), 0)),
];

fn graphic(d: &DocState) -> u32 {
    d.doc.slides[0].shapes.last().unwrap().id.0
}

fn show_alt_text(app: &mut SlideApp) {
    app.ui.pane = Some("format".into());
    app.ui.format_tab = "size".into();
}

fn everything(d: &DocState) -> String {
    serde_json::to_string(&*d.doc).unwrap()
}

/// Which of `words` are in the copy of each presentation that the end of the session would write.
fn copied(app: &SlideApp, words: &[&str]) -> Vec<Vec<bool>> {
    // A folder for each call: `cargo test` runs the tests of this file at the same time, in one process.
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let dir: PathBuf = std::env::temp_dir().join(format!("localslides-typed-windows-{}-{call}", std::process::id()));
    for work in app.unsaved_work() {
        localslides_engine::recovery::write(&dir, &work).unwrap();
    }
    let mut next = Session::new();
    localslides_engine::recovery::open(&mut next, &dir).unwrap();
    std::fs::remove_dir_all(&dir).ok();
    let copy = |uid| next.documents().iter().find(|d| d.uid == uid).map(everything).unwrap_or_default();
    app.session.documents().iter().map(|d| words.iter().map(|word| copy(d.uid).contains(word)).collect()).collect()
}

fn has(app: &SlideApp, words: &[&str]) -> Vec<Vec<bool>> {
    app.session.documents().iter().map(|d| words.iter().map(|word| everything(d).contains(word)).collect()).collect()
}

/// Two windows, each with its presentation and text typed in the same field of both: each text is found, and
/// goes where it was typed alone, whichever window the app is in when it closes or the session ends.
#[test]
fn text_typed_in_two_windows_goes_to_the_presentation_of_each() {
    let words = ["Zyx", "Wvu"];
    let (none, own) = (vec![vec![false, false]; 2], vec![vec![true, false], vec![false, true]]);
    let mut wrong = Vec::new();
    for (what, show, field) in FIELDS {
        let (ctx, mut app) = windows(&["One", "Two"]);
        show(&mut app);
        for (i, word) in words.iter().enumerate() {
            type_in(&ctx, &mut app, i, field, word);
        }
        let (typed, copies) = (has(&app, &words), copied(&app, &words));
        let holds = app.holds_open_work(&ctx, 0.0);
        app.request_quit();
        let closed = has(&app, &words);
        if typed != none || copies != own || closed != own || !holds {
            wrong.push(format!("{what}: typed {typed:?}, copied {copies:?}, closed {closed:?}, holds {holds}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// One window that shows every presentation in turn: the field of the one that comes has the place of the other's.
#[test]
fn a_presentation_shown_in_the_place_of_another_takes_no_text_from_it() {
    for (what, show, field) in FIELDS {
        let (ctx, mut app) = windows(&["One"]);
        app.windows.single();
        app.run("file.new", json!({})).unwrap();
        app.run("insert.smartArt", json!({"kind": "list", "nodes": [{"text": "Node"}, {"text": "Next"}]})).unwrap();
        saved(&mut app);
        app.session.set_active(0);
        show(&mut app);
        frame(&ctx, &mut app);
        type_in(&ctx, &mut app, 0, field, "Zyx");
        assert_eq!(copied(&app, &["Zyx"]), [[true], [false]], "{what}");
        app.session.set_active(1);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        app.settle_typed_text();
        assert_eq!(has(&app, &["Zyx"]), [[true], [false]], "{what}");
    }
}

/// The second window of a presentation shows the same fields, and nobody types in them.
#[test]
fn another_window_of_the_presentation_leaves_the_typing_alone() {
    for (what, show, field) in FIELDS {
        let (ctx, mut app) = windows(&["One"]);
        show(&mut app);
        type_in(&ctx, &mut app, 0, field, "Zyx");
        app.run("view.newWindow", json!({})).unwrap();
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        assert_eq!(app.window_count(), 2);
        assert_eq!(copied(&app, &["Zyx"]), [[true]], "{what}");
        assert_eq!(has(&app, &["Zyx"]), [[false]], "{what}");
    }
}

/// The field goes away with the text in it: the pane is closed, another view or shape is chosen, a show begins.
/// The text goes in the presentation, and nothing out of sight holds an update.
#[test]
fn text_in_a_field_that_goes_away_goes_in_the_presentation() {
    type Leave = (&'static str, fn(&mut SlideApp));
    let ways: [Leave; 5] = [
        ("the panes closed", |app| {
            app.ui.pane = None;
            app.ui.notes = false;
            app.ui.view = ViewMode::Normal;
        }),
        ("the sorter", |app| app.ui.view = ViewMode::Sorter),
        ("a slide show", |app| app.start_show(0, false)),
        ("the File tab", |app| app.open_backstage(crate::backstage::Page::Info)),
        ("another slide", |app| {
            app.run("slide.new", json!({"layout": "blank"})).unwrap();
            saved(app);
            app.ui.view = ViewMode::Normal;
        }),
    ];
    let mut wrong = Vec::new();
    for (what, show, field) in FIELDS {
        for (way, leave) in ways {
            let (ctx, mut app) = windows(&["One"]);
            show(&mut app);
            type_in(&ctx, &mut app, 0, field, "Zyx");
            leave(&mut app);
            let place = |app: &SlideApp| app.session.active().map(|d| (d.selection.slide, d.selection.shapes.clone()));
            let before = place(&app);
            frame(&ctx, &mut app);
            frame(&ctx, &mut app);
            let there = everything(&app.session.documents()[0]).contains("Zyx");
            let first = serde_json::to_string(&*app.session.documents()[0].doc.slides[0]).unwrap().contains("Zyx");
            saved(&mut app);
            app.show = None;
            if !there || !first || place(&app) != before || !app.typed_text(app.session.active().unwrap()).is_empty() {
                wrong.push(format!("{what}, {way}: there {there}, on its slide {first}, in view {before:?} and then {:?}", place(&app)));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A command (the assistant's, another program's) changes one line while the person types in another.
#[test]
fn a_line_changed_by_a_command_stays_while_another_is_typed() {
    let (ctx, mut app) = windows(&["One"]);
    app.ui.pane = Some("smartart".into());
    type_in(&ctx, &mut app, 0, |v, d| panels::smartart_line_id(v, (d.uid, graphic(d)), 1), "Zyx");
    app.run("smartArt.setNodes", json!({"index": 0, "text": "Changed"})).unwrap();
    for _ in 0..3 {
        frame(&ctx, &mut app);
    }
    app.settle_typed_text();
    let nodes = localslides_engine::cmd::smartart::selected(app.session.active().unwrap()).unwrap().1.nodes;
    assert_eq!(nodes[0].text, "Changed");
    assert!(nodes[1].text.contains("Zyx") && nodes[1].text.contains("Next"), "{}", nodes[1].text);
}

/// Alternative text typed for a shape, and then another shape chosen.
#[test]
fn alternative_text_goes_to_the_shape_it_was_typed_for() {
    let (ctx, mut app) = windows(&["One"]);
    show_alt_text(&mut app);
    type_in(&ctx, &mut app, 0, |v, d| panels::alt_text_id(v, d.uid, graphic(d)), "Zyx");
    let title = app.session.active().unwrap().doc.slides[0].shapes[0].id;
    app.run("selection.select", json!({"id": title.0})).unwrap();
    frame(&ctx, &mut app);
    let d = app.session.active().unwrap();
    assert_eq!((d.shape(title).unwrap().descr.as_str(), d.doc.slides[0].shapes.last().unwrap().descr.as_str()), ("", "Zyx"));
    assert_eq!(d.selection.shapes, [title]);
}

/// A click in the title of another slide brings that slide into view before the field that was left knows.
#[test]
fn a_title_goes_to_the_slide_it_was_typed_on() {
    let (ctx, mut app) = windows(&["One"]);
    app.run("slide.new", json!({"layout": "title"})).unwrap();
    app.run("slide.go", json!({"index": 0})).unwrap();
    app.ui.view = ViewMode::Outline;
    type_in(&ctx, &mut app, 0, |v, d| sorter::outline_id(v, d.uid, d.doc.slides[0].id, None), "Zyx");
    type_in(&ctx, &mut app, 0, |v, d| sorter::outline_id(v, d.uid, d.doc.slides[1].id, None), "Wvu");
    let d = app.session.active().unwrap();
    assert!(d.doc.slides[0].title().contains("Zyx"), "{}", d.doc.slides[0].title());
    assert_eq!((d.selection.slide, d.doc.slides[1].title()), (1, String::new()));
    app.settle_typed_text();
    assert_eq!(app.session.active().unwrap().doc.slides[1].title(), "Wvu");
}

/// A command deletes the slide while its notes are being typed: they are no other slide's.
#[test]
fn text_of_a_slide_that_is_gone_goes_nowhere_else() {
    let (ctx, mut app) = windows(&["One"]);
    app.run("slide.new", json!({"layout": "blank"})).unwrap();
    app.run("slide.go", json!({"index": 0})).unwrap();
    type_in(&ctx, &mut app, 0, |_, d| status::notes_id(d), "Zyx");
    app.run("slide.delete", json!({"index": 0})).unwrap();
    assert_eq!(copied(&app, &["Zyx"]), [[false]]);
    frame(&ctx, &mut app);
    frame(&ctx, &mut app);
    app.settle_typed_text();
    assert_eq!(has(&app, &["Zyx"]), [[false]]);
}

fn undo(ctx: &egui::Context, app: &mut SlideApp) {
    app.run("edit.undo", json!({})).unwrap();
    for _ in 0..3 {
        frame(ctx, app);
    }
}

fn redo(ctx: &egui::Context, app: &mut SlideApp) {
    app.run("edit.redo", json!({})).unwrap();
    for _ in 0..3 {
        frame(ctx, app);
    }
}

/// Typed, saved, and typed on in the same field: the first undo takes what came after the save alone, and the
/// redos bring back both. An undo with nothing being typed is one step.
#[test]
fn an_undo_takes_what_is_being_typed_and_a_redo_brings_it_back() {
    let mut wrong = Vec::new();
    for (what, show, field) in FIELDS {
        let (ctx, mut app) = windows(&["One"]);
        show(&mut app);
        type_in(&ctx, &mut app, 0, field, "Zyx");
        app.settle_typed_text();
        saved(&mut app);
        frame(&ctx, &mut app);
        type_in(&ctx, &mut app, 0, field, "Wvu");
        let mut seen = Vec::new();
        for step in [undo, undo, redo, redo] {
            assert!(crate::ribbon::enabled(&app, if seen.len() < 2 { "edit.undo" } else { "edit.redo" }), "{what}");
            step(&ctx, &mut app);
            seen.push(has(&app, &["Zyx", "Wvu"])[0].clone());
        }
        if seen != [[true, false], [false, false], [true, false], [true, true]] {
            wrong.push(format!("{what}: {seen:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Text typed after an undo is an edit like any other: it stays, and there is nothing more to redo.
#[test]
fn a_redo_takes_no_text_being_typed() {
    for (what, show, field) in FIELDS {
        let (ctx, mut app) = windows(&["One"]);
        show(&mut app);
        type_in(&ctx, &mut app, 0, field, "Zyx");
        undo(&ctx, &mut app);
        type_in(&ctx, &mut app, 0, field, "Wvu");
        app.run("edit.redo", json!({})).unwrap_err();
        frame(&ctx, &mut app);
        assert_eq!(has(&app, &["Zyx", "Wvu"]), [[false, true]], "{what}");
    }
}

/// Undo is there for text that is only in its field, with nothing before it.
#[test]
fn an_undo_is_offered_for_text_being_typed() {
    let (ctx, mut app) = windows(&["One"]);
    app.session.active_mut().unwrap().history.undo.clear();
    assert!(!crate::ribbon::enabled(&app, "edit.undo"));
    type_in(&ctx, &mut app, 0, FIELDS[1].2, "Zyx");
    assert!(crate::ribbon::enabled(&app, "edit.undo"));
    undo(&ctx, &mut app);
    assert_eq!(has(&app, &["Zyx"]), [[false]]);
}

/// A title that a file gives no text body at all takes text as an empty one does.
#[test]
fn a_title_without_a_text_body_takes_text() {
    let (ctx, mut app) = windows(&["One"]);
    let d = app.session.active_mut().unwrap();
    let slide = &mut std::sync::Arc::make_mut(&mut d.doc).slides[0];
    std::sync::Arc::make_mut(slide).shapes[0].text = None;
    app.ui.view = ViewMode::Outline;
    for text in ["Z", "y", "x"] {
        type_in(&ctx, &mut app, 0, FIELDS[0].2, text);
    }
    assert_eq!(app.held_text().as_deref(), Some("Zyx"));
    app.settle_typed_text();
    assert_eq!(app.session.active().unwrap().doc.slides[0].title(), "Zyx");
}

/// The field goes away, the text goes in the presentation, and an undo takes it out: the field that comes back
/// doesn't have it, nor puts it there again.
#[test]
fn text_undone_does_not_come_back_with_its_field() {
    type Way = (&'static str, fn(&mut SlideApp), fn(&mut SlideApp));
    fn first_slide(app: &mut SlideApp) {
        app.run("slide.go", json!({"index": 0})).unwrap();
        let shape = graphic(app.session.active().unwrap());
        app.run("selection.select", json!({"id": shape})).unwrap();
    }
    let ways: [Way; 3] = [
        (
            "the panes closed",
            |app| {
                app.ui.pane = None;
                app.ui.notes = false;
                app.ui.view = ViewMode::Normal;
            },
            |app| {
                app.ui.notes = true;
                first_slide(app);
            },
        ),
        ("another slide", |app| drop(app.run("slide.go", json!({"index": 1})).unwrap()), first_slide),
        (
            "another shape",
            |app| {
                let title = app.session.active().unwrap().doc.slides[0].shapes[0].id.0;
                app.run("selection.select", json!({"id": title})).unwrap();
            },
            first_slide,
        ),
    ];
    let mut wrong = Vec::new();
    for (what, show, field) in FIELDS {
        for (way, leave, back) in ways {
            let (ctx, mut app) = windows(&["One"]);
            app.run("slide.new", json!({"layout": "blank"})).unwrap();
            first_slide(&mut app);
            show(&mut app);
            type_in(&ctx, &mut app, 0, field, "Zyx");
            leave(&mut app);
            // Only the notes page keeps its field with another shape selected, and the outline with another slide.
            ctx.memory_mut(|m| m.surrender_focus(field(viewport(&app, 0), app.session.active().unwrap())));
            frame(&ctx, &mut app);
            frame(&ctx, &mut app);
            app.settle_typed_text();
            let there = has(&app, &["Zyx"]);
            undo(&ctx, &mut app);
            let undone = has(&app, &["Zyx"]);
            show(&mut app);
            back(&mut app);
            for _ in 0..3 {
                frame(&ctx, &mut app);
            }
            app.settle_typed_text();
            let back = has(&app, &["Zyx"]);
            if (&there, &undone, &back) != (&vec![vec![true]], &vec![vec![false]], &vec![vec![false]]) {
                wrong.push(format!("{what}, {way}: there {there:?}, undone {undone:?}, back {back:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An undo takes away what the text is being typed in (the slide, the line, the shape), and what has its place now
/// keeps its own. The person's undo takes the text first, and what it was typed in the next time; one that the app
/// did not see coming takes both, as the text has nowhere to go.
#[test]
fn text_typed_in_something_undone_goes_to_nothing_else() {
    fn slide(app: &mut SlideApp) {
        for i in 1..3 {
            app.run("slide.new", json!({"layout": "title", "title": format!("Title {i}")})).unwrap();
            app.run("slide.notes", json!({"text": format!("Notes {i}")})).unwrap();
        }
        app.run("slide.go", json!({"index": 0})).unwrap();
        app.run("slide.new", json!({"layout": "title"})).unwrap();
    }
    fn line(app: &mut SlideApp) {
        app.run("smartArt.addNode", json!({"index": 0, "position": "after"})).unwrap();
    }
    fn shape(app: &mut SlideApp) {
        app.run("shape.insert", json!({"preset": "rect", "rect": [80, 120, 400, 100]})).unwrap();
    }
    type Made = (&'static str, fn(&mut SlideApp), fn(&mut SlideApp), Field);
    let made: [Made; 5] = [
        ("a title", slide, FIELDS[0].1, |v, d| sorter::outline_id(v, d.uid, d.doc.slides[1].id, None)),
        ("notes", slide, FIELDS[1].1, FIELDS[1].2),
        ("the notes page", slide, FIELDS[2].1, |_, d| sorter::notes_page_id(d)),
        ("a line", line, FIELDS[3].1, FIELDS[3].2),
        ("alternative text", shape, FIELDS[4].1, FIELDS[4].2),
    ];
    let mut wrong = Vec::new();
    for ((what, make, show, field), seen) in made.into_iter().flat_map(|made| [(made, true), (made, false)]) {
        let (ctx, mut app) = windows(&["One"]);
        let kept = {
            // What there is without the last thing made.
            make(&mut app);
            app.run("edit.undo", json!({})).unwrap();
            let kept = everything(app.session.active().unwrap());
            app.run("edit.redo", json!({})).unwrap();
            kept
        };
        if what == "a line" || what == "alternative text" {
            let shape = graphic(app.session.active().unwrap());
            app.run("selection.select", json!({"id": shape})).unwrap();
        } else {
            app.run("slide.go", json!({"index": 1})).unwrap();
        }
        let made = everything(app.session.active().unwrap());
        show(&mut app);
        type_in(&ctx, &mut app, 0, field, "Zyx");
        assert_eq!(copied(&app, &["Zyx"]), [[true]], "{what}: the test types nowhere");
        let now = |app: &mut SlideApp| {
            app.settle_typed_text();
            everything(app.session.active().unwrap())
        };
        if seen {
            undo(&ctx, &mut app);
            if now(&mut app) != made {
                wrong.push(format!("{what}: the first undo takes more than the text, or leaves it"));
            }
            undo(&ctx, &mut app);
        } else {
            app.session.execute("edit.undo", &json!({})).unwrap();
            for _ in 0..3 {
                frame(&ctx, &mut app);
            }
        }
        let left = now(&mut app);
        if left != kept {
            wrong.push(format!("{what}, seen {seen}: typed text there: {}", left.contains("Zyx")));
        }
        if seen {
            redo(&ctx, &mut app);
            let again = now(&mut app);
            redo(&ctx, &mut app);
            if again != made || !now(&mut app).contains("Zyx") {
                wrong.push(format!("{what}: not redone"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A command puts a line before the one being typed: what is typed is not the text of the line that has its number.
#[test]
fn a_line_typed_does_not_go_over_the_one_that_takes_its_number() {
    // Its text tells the line from that one, or, when they have the same, the number of lines.
    for (first, second) in [("Node", "Next"), ("Same", "Same")] {
        let (ctx, mut app) = windows(&["One"]);
        for (index, text) in [first, second].into_iter().enumerate() {
            app.run("smartArt.setNodes", json!({"index": index, "text": text})).unwrap();
        }
        app.ui.pane = Some("smartart".into());
        type_in(&ctx, &mut app, 0, FIELDS[3].2, "Zyx");
        app.run("smartArt.addNode", json!({"index": 0, "position": "before"})).unwrap();
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        app.settle_typed_text();
        let nodes = localslides_engine::cmd::smartart::selected(app.session.active().unwrap()).unwrap().1.nodes;
        assert_eq!(nodes.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["", first, second]);
    }
}

/// Shift+click adds a shape to the selection while the text of the first is still in its field.
#[test]
fn alternative_text_goes_to_no_shape_added_to_the_selection() {
    let (ctx, mut app) = windows(&["One"]);
    show_alt_text(&mut app);
    type_in(&ctx, &mut app, 0, FIELDS[4].2, "Zyx");
    let title = app.session.active().unwrap().doc.slides[0].shapes[0].id;
    app.run("selection.select", json!({"id": title.0, "add": true})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.shapes.len(), 2);
    frame(&ctx, &mut app);
    app.settle_typed_text();
    let d = app.session.active().unwrap();
    assert_eq!((d.shape(title).unwrap().descr.as_str(), d.doc.slides[0].shapes.last().unwrap().descr.as_str()), ("", "Zyx"));
}

/// The text is typed over something: when an undo or another program changes that, what is typed goes, as it
/// would undo the change.
#[test]
fn text_typed_over_something_that_changes_is_dropped() {
    let changes: [(usize, &str, Value); 5] = [
        (0, "text.set", json!({"text": "Changed"})),
        (1, "slide.notes", json!({"text": "Changed"})),
        (2, "slide.notes", json!({"text": "Changed"})),
        (3, "smartArt.setNodes", json!({"index": 1, "text": "Changed"})),
        (4, "shape.altText", json!({"text": "Changed"})),
    ];
    let mut wrong = Vec::new();
    for (at, command, mut params) in changes {
        let (what, show, field) = FIELDS[at];
        let (ctx, mut app) = windows(&["One"]);
        show(&mut app);
        type_in(&ctx, &mut app, 0, field, "Zyx");
        // Nothing changes: the field keeps it.
        frame(&ctx, &mut app);
        assert!(app.held_text().is_some_and(|text| text.contains("Zyx")), "{what}");
        if at == 0 {
            params["id"] = json!(app.session.active().unwrap().doc.slides[0].shapes[0].id.0);
        }
        app.run(command, params).unwrap();
        let copy = copied(&app, &["Zyx"]);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        app.settle_typed_text();
        if copy != [[false]] || has(&app, &["Zyx", "Changed"]) != [[false, true]] {
            wrong.push(what);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What leaves the app as a file has the text still in a field, whoever asks: a menu, the print page, a program.
#[test]
fn an_export_and_a_print_take_the_text_being_typed() {
    let file = std::env::temp_dir().join(format!("localslides-typed-export-{}.deckcraft", std::process::id()));
    /// Whether the text is in what left the app, for those whose result can be read back.
    type Leave = fn(&mut SlideApp, &std::path::Path) -> Option<bool>;
    fn read(command: &str, params: Value) -> Option<bool> {
        let mut read = Session::new();
        read.execute(command, &params).unwrap();
        Some(everything(read.active().unwrap()).contains("Zyx"))
    }
    let ways: [(&str, Leave); 5] = [
        ("export", |app, file| {
            app.run("file.export", json!({"path": file, "format": "deckcraft"})).unwrap();
            read("file.open", json!({"path": file}))
        }),
        ("template", |app, file| {
            app.run("file.saveTemplate", json!({"path": file})).unwrap();
            read("file.open", json!({"path": file}))
        }),
        ("bytes", |app, _| {
            let data = app.run("file.saveBytes", json!({"format": "pptx"})).unwrap()["data"].clone();
            read("file.openBytes", json!({"name": "bytes.pptx", "data": data}))
        }),
        // Neither has where to go in a test: they stop after taking the text.
        ("print", |app, _| (!app.print_pdf(json!({}))).then_some(true)),
        ("export as", |app, _| (!app.export_as("pptx", json!({}))).then_some(true)),
    ];
    let mut wrong = Vec::new();
    for (what, show, field) in FIELDS {
        for (way, leave) in ways {
            let (ctx, mut app) = windows(&["One"]);
            show(&mut app);
            type_in(&ctx, &mut app, 0, field, "Zyx");
            let there = leave(&mut app, &file);
            if there != Some(true) || !everything(app.session.active().unwrap()).contains("Zyx") {
                wrong.push(format!("{what}, {way}: {there:?}"));
            }
        }
    }
    std::fs::remove_file(&file).unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Ctrl+S in the middle of the typing saves what is typed.
#[test]
fn a_save_takes_the_text_being_typed() {
    let file = std::env::temp_dir().join(format!("localslides-typed-save-{}.deckcraft", std::process::id()));
    for (what, show, field) in FIELDS {
        for command in [false, true] {
            let (ctx, mut app) = windows(&["One"]);
            app.run("file.saveAs", json!({"path": file})).unwrap();
            show(&mut app);
            type_in(&ctx, &mut app, 0, field, "Zyx");
            if command {
                app.run("file.save", json!({})).unwrap();
            } else {
                app.save();
            }
            let mut on_disk = Session::new();
            on_disk.execute("file.open", &json!({"path": file})).unwrap();
            assert!(everything(on_disk.active().unwrap()).contains("Zyx"), "{what}, by command: {command}");
            let d = app.session.active().unwrap();
            assert!(!d.is_dirty() && app.typed_text(d).is_empty(), "{what}");
        }
    }
    std::fs::remove_file(&file).unwrap();
}

/// The Notes Page turns the pages with these keys, but for a modal over it.
#[test]
fn the_notes_page_takes_no_key_under_a_modal() {
    for (modal, slide) in [(false, 1), (true, 0)] {
        let (ctx, mut app) = windows(&["One"]);
        app.run("slide.new", json!({"layout": "blank"})).unwrap();
        app.run("slide.go", json!({"index": 0})).unwrap();
        app.ui.view = ViewMode::NotesPage;
        frame(&ctx, &mut app);
        let key = Event::Key { key: Key::PageDown, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        for events in [Vec::new(), Vec::new(), vec![key]] {
            let raw = egui::RawInput { events, ..Default::default() };
            let out = ctx.run_ui(raw, |ui| {
                if modal {
                    egui::Modal::new(Id::unique("a modal")).show(ui.ctx(), |ui| ui.button("Only this").request_focus());
                }
                app.logic(ui.ctx());
                app.ui(ui);
            });
            out.drop_without_applying_deltas();
        }
        assert_eq!(app.session.active().unwrap().selection.slide, slide, "modal: {modal}");
    }
}
