//! Closing the app with something open in it: by an update, and by the question about saving.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::PathBuf;

use egui_kittest::kittest::Queryable as _;
use localslides_engine::Session;
use serde_json::{Value as Json, json};

use super::*;
use crate::{Services, ViewMode, updates_ui};

type Harness = egui_kittest::Harness<'static, SlideApp>;

/// An app with a presentation open, and nothing changed in it.
fn app() -> SlideApp {
    let mut session = Session::with_new();
    session.prefs.autocorrect = false;
    let mut app = SlideApp::new(session, Services::default());
    app.ctx = Some(egui::Context::default());
    app.sync_document();
    app
}

fn run(app: &mut SlideApp, command: &str, params: Json) -> Json {
    app.run(command, params).unwrap()
}

fn change(app: &mut SlideApp) {
    run(app, "slide.new", json!({"layout": "blank"}));
}

/// The presentation, as it would be after a save.
fn saved(app: &mut SlideApp) {
    let doc = app.session.active_mut().unwrap();
    doc.saved_doc = doc.doc.clone();
}

/// Another presentation in a window of its own, which is the one drawn from here on.
fn another_window(app: &mut SlideApp) {
    let before = app.windows.shown();
    run(app, "file.new", json!({}));
    app.sync_document();
    assert_ne!(app.windows.shown(), before);
}

/// One turn of the update card, with `answer` in the place of the real card's. Returns what the card was
/// told about closing the app, and what the windows were asked.
fn update_step(app: &mut SlideApp, input: egui::RawInput, answer: Action) -> (bool, Vec<egui::ViewportCommand>) {
    let ctx = app.ctx.clone().unwrap();
    let mut answer = Some(answer);
    let mut told = None;
    let mut output = ctx.run_ui(input, |ui| {
        if let Some(answer) = answer.take() {
            app.update_step(ui.ctx(), |_, _, can_start| {
                told = Some(can_start);
                answer
            });
        }
    });
    // Nothing paints here.
    output.textures_delta.clear();
    // egui itself tells the window its theme in the first frame.
    let theirs = |command: &egui::ViewportCommand| matches!(command, egui::ViewportCommand::SetTheme(_));
    (told.unwrap(), output.viewport_output.into_values().flat_map(|view| view.commands).filter(|c| !theirs(c)).collect())
}

fn can_close(app: &mut SlideApp) -> bool {
    update_step(app, egui::RawInput::default(), Action::None).0
}

// ── What an update waits for ────────────────────────────────────────────────────────────────────────────

fn with_a_comment(app: &mut SlideApp) {
    run(app, "comment.add", json!({"text": "First"}));
    saved(app);
    app.ui.pane = Some("comments".into());
}

/// Each kind of thing left open, one at a time in an app that could close. Text typed in the fields that
/// give it late is in `recovery_ui`'s tests, by the real frame.
#[test]
fn an_update_waits_for_what_a_close_would_lose() {
    type Open = fn(&mut SlideApp);
    fn dialog(app: &mut SlideApp, id: &str) {
        app.dialog = Some(Dialog::new(id));
    }
    let cases: [(&str, Open); 18] = [
        ("an unsaved presentation", change),
        ("a presentation in another window", |app| {
            change(app);
            another_window(app);
        }),
        ("text typed on a slide", |app| {
            let title = app.session.active().unwrap().doc.slides[0].shapes[0].id.0;
            run(app, "text.edit", json!({"id": title}));
            run(app, "text.insert", json!({"text": "a"}));
        }),
        ("notes", |app| {
            app.type_notes();
        }),
        ("notes in another window", |app| {
            app.type_notes();
            another_window(app);
        }),
        ("a table", |app| dialog(app, "table")),
        ("an equation", |app| dialog(app, "equation")),
        ("a comment", |app| dialog(app, "comment")),
        ("a dialog in another window", |app| {
            dialog(app, "hyperlink");
            another_window(app);
            assert!(app.dialog.is_none());
        }),
        ("a slide show", |app| app.start_show(0, false)),
        ("a slide show in another window", |app| {
            app.start_show(0, false);
            another_window(app);
            assert!(app.show.is_none());
        }),
        ("the name of a shape", |app| {
            app.ui.pane = Some("selection".into());
            app.selpane.renaming = Some((1, "Typed".into()));
        }),
        ("the name of a section", |app| {
            app.ui.view = ViewMode::Sorter;
            app.sorter.renaming = Some((app.session.active().unwrap().uid, 0, "Typed".into()));
        }),
        ("a reply to a comment", |app| {
            with_a_comment(app);
            app.replies.insert(crate::panels::reply_key(app.session.active().unwrap(), 0, 0).unwrap(), "Typed".into());
        }),
        ("a file being read", |app| app.opening = Some(crate::opening::Opening::for_test("big.pptx"))),
        ("the connections of the assistant", |app| app.ai.settings_open = true),
        ("what the assistant should write", |app| app.ai.dialog = Some(crate::ai::Dialog::Fix { all: true, error: None })),
        ("an answer of the assistant", |app| std::mem::forget(app.ai.chat_by_hand())),
    ];
    let missed: Vec<_> = cases
        .iter()
        .filter(|(what, open)| {
            let mut app = app();
            assert!(can_close(&mut app), "{what}: before");
            open(&mut app);
            can_close(&mut app)
        })
        .map(|(what, _)| what)
        .collect();
    assert!(missed.is_empty(), "closes over {missed:?}");
}

/// The dialogs that hold an update. A new one goes here or into `ONLY_SHOW`.
const ASK: [&str; 40] = [
    "action",
    "altText",
    "autocorrect",
    "bullets",
    "chartData",
    "close",
    "columns",
    "comment",
    "customShow",
    "dateTime",
    "equation",
    "export",
    "find",
    "font",
    "gridOptions",
    "headerFooter",
    "hyperlink",
    "language",
    "outline",
    "paragraph",
    "pasteSpecial",
    "photoAlbum",
    "preferences",
    "quit",
    "renameLayout",
    "renameSection",
    "renameShape",
    "replaceFonts",
    "reuseSlides",
    "setupShow",
    "sizePosition",
    "slideSize",
    "smartart",
    "spelling",
    "symbol",
    "table",
    "tabs",
    "themeColors",
    "themeFonts",
    "trim",
];

/// Every dialog the app can open is on one side or the other, and holds or not as it says.
#[test]
fn every_dialog_is_one_that_shows_or_one_that_holds() {
    let text = crate::system_tests::source("crates/ui-egui/src/dialogs/body.rs");
    let from = text.find("match d.id.as_str() {").unwrap();
    let body = &text[from..];
    let body = &body[..body.find("        _ => {").unwrap()];
    let mut opened = BTreeSet::from([crate::recovery_ui::UNOPENED.to_string()]);
    for (names, _) in body.lines().filter_map(|line| line.split_once(" =>")) {
        opened.extend(names.split('|').map(str::trim).filter(|name| name.starts_with('"')).map(|name| name.trim_matches('"').to_string()));
    }
    let known: BTreeSet<_> = ASK.iter().chain(&ONLY_SHOW).map(|name| (*name).to_string()).collect();
    assert_eq!(opened, known);
    let mut app = app();
    for (names, waits) in [(&ASK[..], true), (&ONLY_SHOW[..], false), (&["not known yet"][..], true)] {
        for name in names {
            app.dialog = Some(Dialog::new(name));
            assert_eq!(!can_close(&mut app), waits, "{name}");
        }
    }
}

/// A server that never answers does not hold updates for good; an answer that still arrives does, however
/// long.
#[test]
fn work_that_stopped_moving_holds_an_update_for_a_while_only() {
    let mut app = app();
    let ctx = egui::Context::default();
    let minutes = |n: u32| f64::from(n) * 60.0;
    let answer = app.ai.chat_by_hand();
    assert!(app.holds_open_work(&ctx, 0.0) && app.holds_open_work(&ctx, minutes(9)));
    answer(Some("One more sentence."));
    app.ai.tick(&mut app.session);
    assert!(app.holds_open_work(&ctx, minutes(12)) && app.holds_open_work(&ctx, minutes(21)), "it moved at 12");
    assert!(!app.holds_open_work(&ctx, minutes(23)), "nothing new in 11 minutes");
    answer(None);
    app.ai.tick(&mut app.session);
    assert!(!app.holds_open_work(&ctx, minutes(24)));
    // The next piece of work starts anew.
    let action = app.ai.action_by_hand();
    assert!(app.holds_open_work(&ctx, minutes(25)) && !app.holds_open_work(&ctx, minutes(36)));
    action("{");
    app.ai.tick(&mut app.session);
    assert!(app.holds_open_work(&ctx, minutes(37)));
}

#[test]
fn an_update_waits_for_a_drag_only_while_the_button_is_down() {
    let mut app = app();
    let pos = egui::pos2(10.0, 10.0);
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let input = |events| egui::RawInput { events, ..Default::default() };
    assert!(!update_step(&mut app, input(vec![egui::Event::PointerMoved(pos), button(true)]), Action::None).0);
    assert!(update_step(&mut app, input(vec![egui::Event::PointerMoved(pos), button(false)]), Action::None).0);
}

/// A reply whose comment is gone, or whose pane is closed, is nowhere for the person to send, and so is a
/// name that no pane shows: they do not hold an update out of sight.
#[test]
fn what_cannot_be_seen_does_not_hold_an_update() {
    let mut app = app();
    with_a_comment(&mut app);
    let uid = app.session.active().unwrap().uid;
    let there = crate::panels::reply_key(app.session.active().unwrap(), 0, 0).unwrap();
    app.replies.insert((uid, there.1, there.2.clone(), 7), "Typed".into());
    app.selpane.renaming = Some((1, "Typed".into()));
    app.sorter.renaming = Some((uid, 0, "Typed".into()));
    assert!(can_close(&mut app));
    app.replies.insert(there, "Typed".into());
    assert!(!can_close(&mut app));
    app.ui.pane = None;
    assert!(can_close(&mut app));
}

// ── The close itself ────────────────────────────────────────────────────────────────────────────────────

/// The card closed the window it was drawn in: with another one open, the app stayed, and the update waited
/// for it for good.
#[test]
fn the_close_of_an_update_ends_the_app_with_every_window() {
    let mut app = app();
    another_window(&mut app);
    let link = "https://example.invalid/";
    assert_eq!(update_step(&mut app, egui::RawInput::default(), Action::OpenUrl(link.into())), (true, vec![]));
    assert!(!app.quit_confirmed);
    let (told, asked) = update_step(&mut app, egui::RawInput::default(), Action::Close);
    assert!(told && app.quit_confirmed, "every window goes");
    assert_eq!(asked, [egui::ViewportCommand::Close], "the first window alone, which ends the app");
}

/// The presentation changed between the card's answer and the close: the question of every close comes up,
/// nothing is lost.
#[test]
fn the_close_of_an_update_still_asks_about_an_unsaved_presentation() {
    let mut app = app();
    change(&mut app);
    assert_eq!(update_step(&mut app, egui::RawInput::default(), Action::Close), (false, vec![]));
    assert!(!app.quit_confirmed && app.dialog.as_ref().is_some_and(|d| d.id == "quit"));
}

pub(crate) fn a_release() -> craft_update::Release {
    // No file of it is for any system: not even an app that forgets to refuse gets to the network or to a
    // file.
    let nothing = craft_update::Asset { name: "nothing.txt".into(), size: 0, url: String::new(), sha256: None };
    craft_update::Release {
        tag: "v99.0.0".into(),
        version: None,
        name: "Local Slides v99.0.0".into(),
        published_at: None,
        html_url: "https://example.invalid/v99.0.0".into(),
        notes: String::new(),
        prerelease: false,
        assets: vec![nothing],
    }
}

fn harness(app: SlideApp) -> Harness {
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    h
}

fn press(h: &mut Harness, event: egui::Event) {
    h.input_mut().events.push(event);
    h.run_steps(2);
}

fn text(text: &str) -> egui::Event {
    egui::Event::Text(text.into())
}

fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
}

fn offer(h: &mut Harness) {
    h.state_mut().updates_rt.updater.offer_without_a_pause(a_release());
    h.run_steps(3);
    assert!(h.state().updates_rt.updater.prompt_open() && h.ctx.memory(|m| m.top_modal_layer()).is_some(), "no card");
}

/// The real card, as each frame shows it: over an unsaved presentation, UPDATE AND RESTART is refused and
/// nothing is installed.
///
/// A program run by cargo is offered only the download, unless a variable says otherwise, and a debug build
/// alone reads it: the test runs itself again with that variable.
#[cfg(debug_assertions)]
#[test]
fn the_update_card_of_the_frame_refuses_over_an_unsaved_presentation() {
    const NAME: &str = "closing::tests::the_update_card_of_the_frame_refuses_over_an_unsaved_presentation";
    if std::env::var_os(craft_update::self_update::DEV_VAR).is_none() {
        let mut again = std::process::Command::new(std::env::current_exe().unwrap());
        again.args(["--exact", NAME, "--nocapture"]).env(craft_update::self_update::DEV_VAR, "1").env_remove("CRAFT_UPDATE_TEST_DIR");
        let again = again.output().unwrap();
        let said = String::from_utf8_lossy(&again.stdout);
        assert!(again.status.success() && said.contains("1 passed"), "{said}\n{}", String::from_utf8_lossy(&again.stderr));
        return;
    }
    let folder: PathBuf = std::env::temp_dir().join(format!("localslides-closing-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let mut app = app();
    change(&mut app);
    app.updates_rt.updater = updates_ui::updater_in(&folder);
    let mut h = harness(app);
    offer(&mut h);
    h.get_by_label("UPDATE AND RESTART").click();
    h.run_steps(3);
    h.get_by_label_contains("Save or close your open work first");
    assert!(h.state().session.active().unwrap().is_dirty() && !h.state().quit_confirmed);
    drop(h);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// What is typed while the card is open goes to nothing behind it.
#[test]
fn the_slide_takes_no_key_under_the_update_card() {
    let mut app = app();
    let title = app.session.active().unwrap().doc.slides[0].shapes[0].id.0;
    run(&mut app, "selection.select", json!({"id": title}));
    let mut h = harness(app);
    offer(&mut h);
    for event in [text("x"), key(egui::Key::Delete), key(egui::Key::ArrowDown), key(egui::Key::F5)] {
        press(&mut h, event);
    }
    let app = h.state();
    assert!(!app.session.active().unwrap().is_dirty() && app.show.is_none() && app.updates_rt.updater.prompt_open());
    assert!(app.session.active().unwrap().selection.text.is_none());
}

/// Everything being typed waits behind the card as it was, and goes on where it was when the card leaves.
#[test]
fn what_is_being_typed_waits_behind_the_update_card() {
    type Case = (&'static str, fn(&mut Harness), fn(&SlideApp) -> Option<String>);
    fn field(h: &mut Harness, id: egui::Id) {
        h.ctx.memory_mut(|m| m.request_focus(id));
    }
    fn comments(app: &SlideApp) -> Option<String> {
        app.replies.values().next().cloned()
    }
    let cases: [Case; 5] = [
        (
            "text on a slide",
            |h| {
                let title = h.state().session.active().unwrap().doc.slides[0].shapes[0].id.0;
                run(h.state_mut(), "text.edit", json!({"id": title}));
            },
            |app| app.session.active().unwrap().doc.slides[0].shapes[0].text.as_ref().map(|t| t.text()),
        ),
        ("notes", |h| field(h, crate::status::notes_id(h.state().session.active().unwrap())), |app| app.held_text()),
        (
            "the name of a shape",
            |h| {
                let title = h.state().session.active().unwrap().doc.slides[0].shapes[0].id.0;
                h.state_mut().ui.pane = Some("selection".into());
                // The pane forgets the names typed for another presentation when it is first drawn.
                h.run_steps(2);
                h.state_mut().selpane.renaming = Some((title, "One".into()));
            },
            |app| app.selpane.renaming.as_ref().map(|(_, name)| name.clone()),
        ),
        (
            "the name of a section",
            |h| {
                run(h.state_mut(), "section.add", json!({"at": 0}));
                saved(h.state_mut());
                let uid = h.state().session.active().unwrap().uid;
                h.state_mut().ui.view = ViewMode::Sorter;
                h.state_mut().sorter.renaming = Some((uid, 0, "One".into()));
            },
            |app| app.sorter.renaming.as_ref().map(|(_, _, name)| name.clone()),
        ),
        (
            "a reply",
            |h| {
                with_a_comment(h.state_mut());
                h.run_steps(3);
                let reply = h.get_by(|node| node.placeholder().is_some_and(|hint| hint.contains("Reply")));
                reply.focus();
            },
            comments,
        ),
    ];
    let mut wrong = Vec::new();
    for (what, open, typed) in cases {
        let mut h = harness(app());
        open(&mut h);
        h.run_steps(4);
        press(&mut h, text("a"));
        let before = typed(h.state()).unwrap_or_else(|| panic!("{what}: nothing is open"));
        assert!(before.contains('a'), "{what}: {before}");
        let doc = h.state().session.active().unwrap().doc.clone();
        offer(&mut h);
        // Tab last: it walks the card, whose buttons Enter would press.
        for event in [text("b"), key(egui::Key::Enter), key(egui::Key::Tab)] {
            press(&mut h, event);
        }
        assert!(h.state().updates_rt.updater.prompt_open(), "{what}: the card is gone");
        let behind = typed(h.state());
        let untouched = std::sync::Arc::ptr_eq(&doc, &h.state().session.active().unwrap().doc);
        press(&mut h, key(egui::Key::Escape));
        h.run_steps(2);
        let left = !h.state().updates_rt.updater.prompt_open();
        press(&mut h, text("c"));
        let after = typed(h.state());
        let goes_on = after.as_ref().is_some_and(|after| after.contains('c') && after.replacen('c', "", 1) == before);
        if !left || behind.as_ref() != Some(&before) || !goes_on || !untouched {
            wrong.push(format!("{what}: {before:?}, {behind:?} behind the card (untouched: {untouched}), {after:?} after it (gone: {left})"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The comment before it is deleted while a reply is typed: it stays in the card of its own comment.
#[test]
fn a_reply_stays_with_its_comment() {
    let mut app = app();
    with_a_comment(&mut app);
    for comment in ["Second", "Third"] {
        run(&mut app, "comment.add", json!({"text": comment}));
    }
    let mut h = harness(app);
    h.run_steps(3);
    h.get_all_by(|node| node.placeholder().is_some_and(|hint| hint.contains("Reply"))).nth(1).unwrap().focus();
    h.run_steps(2);
    press(&mut h, text("Typed"));
    run(h.state_mut(), "comment.delete", json!({"index": 0}));
    h.run_steps(3);
    press(&mut h, key(egui::Key::Enter));
    let doc = h.state().session.active().unwrap().doc.clone();
    let replies: Vec<_> =
        doc.slides[0].comments.iter().map(|c| (c.text.as_str(), c.replies.iter().map(|r| r.text.as_str()).collect::<Vec<_>>())).collect();
    assert_eq!(replies, [("Second", vec!["Typed"]), ("Third", vec![])]);
}

/// Enter on a modal is the modal's: the dialog behind is not confirmed with it. The card keeps the keys to
/// itself; another modal (the assistant's) shows them to whoever asks.
#[test]
fn a_dialog_is_not_confirmed_by_enter_on_a_modal() {
    let mut wrong = Vec::new();
    for name in ["table", "find", "quit", "close", "about"] {
        for modal in [false, true] {
            let mut app = app();
            let title = app.session.active().unwrap().doc.slides[0].shapes[0].id.0;
            run(&mut app, "text.set", json!({"id": title, "text": "word"}));
            app.services.write = Some(Box::new(|_, _| Ok(())));
            app.services.pick_save = Some(Box::new(|_| None));
            let mut dialog = Dialog::new(name);
            dialog.fields.insert("text".into(), "word".into());
            app.dialog = Some(dialog);
            let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 900.0)).build_ui_state(
                move |ui, app: &mut SlideApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                    if modal {
                        egui::Modal::new(egui::Id::unique("a modal")).show(ui.ctx(), |ui| ui.button("Only this").request_focus());
                    }
                },
                app,
            );
            h.run_steps(4);
            let state = |app: &SlideApp| {
                let doc = app.session.active();
                (app.dialog.as_ref().map(|d| (d.id.clone(), d.fields.clone())), doc.map(|doc| (doc.uid, doc.revision)))
            };
            let before = state(h.state());
            for event in [key(egui::Key::Enter), key(egui::Key::Escape)] {
                press(&mut h, event);
            }
            // Without the modal the keys do something, or this shows nothing.
            if (state(h.state()) == before) != modal {
                wrong.push(format!("{name}, modal {modal}: {:?}", state(h.state())));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The offer is drawn over everything: it goes before the app asks whether to save, whichever way it is
/// closed.
#[test]
fn the_offer_of_an_update_leaves_before_the_question_about_saving() {
    type Way = (&'static str, &'static str, fn(&mut SlideApp));
    let ways: [Way; 4] = [
        ("Close", "close", SlideApp::close_presentation),
        ("the close button of one of two windows", "close", |app| {
            let first = app.windows.shown();
            another_window(app);
            app.close_window(first);
        }),
        ("Exit", "quit", SlideApp::request_quit),
        ("Exit, with the presentation in another window", "quit", |app| {
            another_window(app);
            app.request_quit();
        }),
    ];
    for (way, question, close) in ways {
        let mut app = app();
        change(&mut app);
        app.updates_rt.updater.offer_without_a_pause(a_release());
        assert!(app.updates_rt.updater.prompt_open());
        close(&mut app);
        assert_eq!(app.dialog.as_ref().map(|d| d.id.as_str()), Some(question), "{way}");
        assert!(!app.updates_rt.updater.prompt_open(), "{way}: the offer covers the question");
    }
}

/// Every question about saving is asked through the one way that puts the offer away.
#[test]
fn nothing_else_opens_the_question_about_saving() {
    for name in crate::system_tests::sources().iter().filter(|name| name.starts_with("crates/ui-egui/src/")) {
        let source = crate::system_tests::source(name);
        let code = source.strip_suffix(crate::system_tests::tests_of(name, &source)).unwrap();
        for question in ["Dialog::new(\"quit\")", "Dialog::new(\"close\")"] {
            assert!(!code.contains(question), "{name}: not by `ask_to_save`");
        }
    }
}
