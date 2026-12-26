//! The keys of the app while a field, a button or a modal has the keyboard, by the real frame.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use egui::{Event, Id, Key, Modifiers};
use egui_kittest::kittest::Queryable as _;
use localslides_engine::Session;
use serde_json::json;

use crate::{Services, SlideApp, ViewMode, panels, sorter, status};

type Harness = egui_kittest::Harness<'static, SlideApp>;

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
const NONE: Modifiers = Modifiers::NONE;

/// How many times the app asked for a file to open, and for a place to save.
#[derive(Clone, Default)]
struct Asked(Rc<Cell<(usize, usize)>>);

impl Asked {
    fn both(&self) -> (usize, usize) {
        self.0.get()
    }
}

/// A presentation with a title, a picked SmartArt graphic and nothing to save, whose pickers count and give up.
fn harness(over: impl Fn(&mut egui::Ui) + 'static) -> (Harness, Asked) {
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.session.prefs.autocorrect = false;
    app.run("insert.smartArt", json!({"kind": "list", "nodes": [{"text": "Node"}, {"text": "Next"}]})).unwrap();
    let doc = app.session.active_mut().unwrap();
    doc.saved_doc = doc.doc.clone();
    let asked = Asked::default();
    let (open, save) = (asked.clone(), asked.clone());
    app.services.pick_open = Some(Box::new(move |_| {
        open.0.set((open.0.get().0 + 1, open.0.get().1));
        None
    }));
    app.services.pick_save = Some(Box::new(move |_| {
        save.0.set((save.0.get().0, save.0.get().1 + 1));
        None
    }));
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 900.0)).build_ui_state(
        move |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            over(ui);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    (h, asked)
}

fn plain() -> (Harness, Asked) {
    harness(|_| {})
}

/// Down and up again, both in one frame, as a quick hand does.
fn press(h: &mut Harness, modifiers: Modifiers, key: Key) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
    }
    h.run_steps(3);
}

fn typed(h: &mut Harness, text: &str) {
    h.input_mut().events.push(Event::Text(text.into()));
    h.run_steps(2);
}

type Field = (&'static str, fn(&mut SlideApp) -> Id);

fn graphic(app: &SlideApp) -> (u64, u32) {
    let d = app.session.active().unwrap();
    (d.uid, d.doc.slides[0].shapes.last().unwrap().id.0)
}

const FIELDS: [Field; 5] = [
    ("the notes", |app| status::notes_id(app.session.active().unwrap())),
    ("the notes page", |app| {
        app.ui.view = ViewMode::NotesPage;
        sorter::notes_page_id(app.session.active().unwrap())
    }),
    ("a title in the outline", |app| {
        app.ui.view = ViewMode::Outline;
        let d = app.session.active().unwrap();
        sorter::outline_id(egui::ViewportId::ROOT, d.uid, d.doc.slides[0].id, None)
    }),
    ("a line of SmartArt", |app| {
        app.ui.pane = Some("smartart".into());
        panels::smartart_line_id(egui::ViewportId::ROOT, graphic(app), 1)
    }),
    ("alternative text", |app| {
        app.ui.pane = Some("format".into());
        app.ui.format_tab = "size".into();
        let (uid, shape) = graphic(app);
        panels::alt_text_id(egui::ViewportId::ROOT, uid, shape)
    }),
];

/// Puts the keyboard in the field and types `Zyx`.
fn type_in(h: &mut Harness, (what, show): Field) -> Id {
    let id = show(h.state_mut());
    h.run_steps(3);
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.run_steps(2);
    press(h, NONE, Key::End);
    typed(h, "Zyx");
    assert!(h.ctx.memory(|m| m.has_focus(id)) && h.state().held_text().is_some_and(|text| text.ends_with("Zyx")), "{what}");
    id
}

fn everything(app: &SlideApp) -> String {
    serde_json::to_string(&*app.session.active().unwrap().doc).unwrap()
}

/// Ctrl+S with the cursor in a field: the file has the text, also the letter of the same frame, and the typing
/// goes on where it was.
#[test]
fn ctrl_s_in_a_field_saves_and_leaves_the_cursor_there() {
    let file: PathBuf = std::env::temp_dir().join(format!("localslides-keys-{}.deckcraft", std::process::id()));
    let mut wrong = Vec::new();
    for field in FIELDS {
        let (mut h, _) = plain();
        h.state_mut().run("file.saveAs", json!({"path": file})).unwrap();
        let id = type_in(&mut h, field);
        press(&mut h, NONE, Key::ArrowLeft);
        h.input_mut().events.push(Event::Text("W".into()));
        press(&mut h, CTRL, Key::S);
        let mut on_disk = Session::new();
        on_disk.execute("file.open", &json!({"path": file})).unwrap();
        let there = serde_json::to_string(&*on_disk.active().unwrap().doc).unwrap().contains("ZyWx");
        let clean = !h.state().session.active().unwrap().is_dirty();
        let focus = h.ctx.memory(|m| m.has_focus(id));
        typed(&mut h, "V");
        let after = h.state().held_text().is_some_and(|text| text.contains("ZyWVx"));
        if !(there && clean && focus && after) {
            wrong.push(format!("{}: in the file {there}, saved {clean}, focus {focus}, goes on {after}", field.0));
        }
    }
    std::fs::remove_file(&file).unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The commands on files and the show work from a field, and take its text with them.
#[test]
fn the_keys_of_the_presentation_work_in_a_field() {
    type Done = fn(&SlideApp, (usize, usize)) -> bool;
    let keys: [(&str, Modifiers, Key, Done); 7] = [
        ("save, with no file yet", CTRL, Key::S, |_, asked| asked == (0, 1)),
        ("save as", CTRL.plus(Modifiers::SHIFT), Key::S, |_, asked| asked == (0, 1)),
        ("open", CTRL, Key::O, |_, asked| asked == (1, 0)),
        ("new", CTRL, Key::N, |app, _| app.session.documents().len() == 2),
        ("print", CTRL, Key::P, |app, _| app.backstage.as_ref().is_some_and(|b| b.page == crate::backstage::Page::Print)),
        ("the show", NONE, Key::F5, |app, _| app.show.is_some()),
        ("the show from here", Modifiers::SHIFT, Key::F5, |app, _| app.show.is_some()),
    ];
    let mut wrong = Vec::new();
    for field in FIELDS {
        for (what, modifiers, key, done) in keys {
            let (mut h, asked) = plain();
            type_in(&mut h, field);
            press(&mut h, modifiers, key);
            let (done, text) = (done(h.state(), asked.both()), {
                let first = &h.state().session.documents()[0].doc;
                serde_json::to_string(&**first).unwrap().contains("Zyx")
            });
            if !done || !text {
                wrong.push(format!("{}, {what}: done {done}, with the text {text}", field.0));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What the field uses stays in it, a command on the slide doesn't pass, and AltGr is no Ctrl.
#[test]
fn the_keys_of_a_field_stay_in_it() {
    let altgr = CTRL.plus(Modifiers::ALT);
    let keys = [
        (CTRL, Key::W),
        (CTRL, Key::Z),
        (CTRL, Key::Y),
        (CTRL, Key::A),
        (CTRL, Key::B),
        (CTRL, Key::I),
        (CTRL, Key::D),
        (CTRL, Key::K),
        (CTRL, Key::M),
        (CTRL, Key::Enter),
        (NONE, Key::ArrowUp),
        (NONE, Key::Delete),
        (NONE, Key::S),
        (altgr, Key::S),
        (altgr, Key::O),
        (altgr, Key::P),
        (altgr, Key::N),
        (altgr.plus(Modifiers::SHIFT), Key::S),
    ];
    for (modifiers, key) in keys {
        let (mut h, asked) = plain();
        let id = type_in(&mut h, FIELDS[0]);
        let before = everything(h.state());
        press(&mut h, modifiers, key);
        let app = h.state();
        assert_eq!(asked.both(), (0, 0), "{modifiers:?} {key:?}");
        assert_eq!(app.session.documents().len(), 1, "{modifiers:?} {key:?}");
        assert!(app.show.is_none() && app.dialog.is_none() && app.backstage.is_none(), "{modifiers:?} {key:?}");
        assert_eq!(everything(app), before, "{modifiers:?} {key:?}");
        assert!(h.ctx.memory(|m| m.has_focus(id)), "{modifiers:?} {key:?}");
    }
}

/// The key held down does it once, in a field and on the slide.
#[test]
fn a_key_held_down_saves_once() {
    for field in [true, false] {
        let (mut h, asked) = plain();
        if field {
            type_in(&mut h, FIELDS[0]);
        }
        for _ in 0..4 {
            h.input_mut().events.push(Event::Key { key: Key::S, physical_key: None, pressed: true, repeat: false, modifiers: CTRL });
            h.run_steps(1);
        }
        assert_eq!(asked.both(), (0, 1), "in a field: {field}");
        // Released and pressed again, it is another save.
        h.input_mut().events.push(Event::Key { key: Key::S, physical_key: None, pressed: false, repeat: false, modifiers: CTRL });
        h.run_steps(1);
        press(&mut h, CTRL, Key::S);
        assert_eq!(asked.both(), (0, 2), "in a field: {field}");
    }
}

/// Tab walks to a button, which has no use for these keys, and none for the one that closes.
#[test]
fn the_keys_of_the_presentation_work_on_a_button() {
    let on_a_button = || {
        let (mut h, asked) = plain();
        h.get_all_by_label("Slide Show").next().unwrap().focus();
        h.run_steps(2);
        assert!(h.ctx.memory(|m| m.focused()).is_some() && !h.ctx.text_edit_focused());
        (h, asked)
    };
    let (mut h, asked) = on_a_button();
    press(&mut h, CTRL, Key::S);
    press(&mut h, CTRL, Key::O);
    assert_eq!(asked.both(), (1, 1));
    let (mut h, _) = on_a_button();
    press(&mut h, CTRL, Key::W);
    assert!(h.state().session.active().is_none());
}

/// Behind the update's card, a dialog, the palette, a window of the assistant or an open menu, nothing happens.
#[test]
fn no_key_of_the_presentation_passes_what_is_open_over_it() {
    type Open = fn(&mut Harness);
    let over: [(&str, Open); 5] = [
        ("the update card", |h| h.state_mut().updates_rt.updater.offer_without_a_pause(crate::closing::tests::a_release())),
        ("a dialog", |h| h.state_mut().dialog = Some(crate::dialogs::Dialog::new("table"))),
        ("the palette", |h| h.state_mut().palette = Some(Default::default())),
        ("the assistant's connections", |h| h.state_mut().ai.settings_open = true),
        ("a menu", |h| h.ctx.data_mut(|d| _ = d.insert_temp(Id::unique("menu"), true))),
    ];
    for (what, open) in over {
        for (modifiers, key) in [(CTRL, Key::S), (CTRL, Key::O), (CTRL, Key::N), (CTRL, Key::P), (NONE, Key::F5)] {
            let (mut h, asked) = harness(|ui| {
                if ui.data(|d| d.get_temp::<bool>(Id::unique("menu"))).is_some() {
                    let anchor = egui::Rect::from_min_size(egui::pos2(300.0, 300.0), egui::vec2(10.0, 10.0));
                    egui::Popup::new(Id::unique("a menu"), ui.ctx().clone(), anchor, ui.layer_id()).open(true).show(|ui| ui.label("Menu"));
                }
            });
            let id = type_in(&mut h, FIELDS[0]);
            open(&mut h);
            h.run_steps(3);
            // Whatever the keyboard went to, also back to the field.
            for back in [false, true] {
                if back {
                    h.ctx.memory_mut(|m| m.request_focus(id));
                }
                press(&mut h, modifiers, key);
                let app = h.state();
                let shut = app.show.is_none() && app.backstage.is_none() && app.session.documents().len() == 1;
                assert!(asked.both() == (0, 0) && shut, "{what}, {key:?}, back in the field: {back}");
            }
        }
    }
}
