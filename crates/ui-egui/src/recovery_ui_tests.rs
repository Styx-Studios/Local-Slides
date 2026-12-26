//! Text that a field holds and no command has put in the presentation yet, by the real frame.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use localslides_engine::{DocState, Session};
use serde_json::json;

use super::*;
use crate::{Services, ViewMode, backstage};

type Harness = egui_kittest::Harness<'static, SlideApp>;

fn harness() -> Harness {
    let mut session = Session::with_new();
    session.prefs.autocorrect = false;
    let title = session.active().unwrap().doc.slides[0].shapes[0].id.0;
    let mut run = |id: &str, params: Value| session.execute(id, &params).unwrap();
    run("text.set", json!({"id": title, "text": "Title"}));
    run("slide.notes", json!({"index": 0, "text": "Notes"}));
    run("insert.smartArt", json!({"kind": "list", "nodes": [{"text": "Node"}, {"text": "Other"}]}));
    let doc = session.active_mut().unwrap();
    doc.saved_doc = doc.doc.clone();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        SlideApp::new(session, Services::default()),
    );
    h.run_steps(4);
    h
}

fn everything(doc: &DocState) -> String {
    serde_json::to_string(&*doc.doc).unwrap()
}

/// Typed in each of the fields and the app not told anything more: the update waits, the copy that the end
/// of the session writes has it and the presentation does not, and closing the app asks about it.
#[test]
fn text_still_in_a_field_is_not_lost() {
    type Field = (&'static str, fn(&mut SlideApp) -> Option<egui::Id>);
    let fields: [Field; 6] = [
        ("the notes pane", |app| Some(crate::status::notes_id(app.session.active().unwrap().uid))),
        ("the notes page", |app| {
            app.ui.view = ViewMode::NotesPage;
            Some(crate::sorter::notes_page_id(app.session.active().unwrap().uid, 0))
        }),
        ("a title in the outline", |app| {
            app.ui.view = ViewMode::Outline;
            None
        }),
        ("the SmartArt text pane", |app| {
            app.ui.pane = Some("smartart".into());
            app.ui.smartart_focus = Some(0);
            None
        }),
        ("the notes pane of another window", |app| Some(crate::status::notes_id(app.session.active().unwrap().uid))),
        ("the properties", |app| {
            app.open_backstage(backstage::Page::Info);
            None
        }),
    ];
    let dir = std::env::temp_dir().join(format!("localslides-typed-{}", std::process::id()));
    let mut wrong = Vec::new();
    for (what, open) in fields {
        let mut h = harness();
        let id = open(h.state_mut());
        h.run_steps(4);
        if let Some(id) = id {
            h.ctx.memory_mut(|m| m.request_focus(id));
        } else if h.state().ui.pane.as_deref() != Some("smartart") {
            // The first field that holds the text of the presentation, or the empty title of its properties.
            let title = if h.state().backstage.is_some() { "" } else { "Title" };
            use egui_kittest::kittest::{NodeT as _, Queryable as _};
            let fields: Vec<_> = h.get_all_by_role(egui::accesskit::Role::TextInput).collect();
            let field = fields.iter().find(|node| node.accesskit_node().value().unwrap_or_default() == title);
            field.unwrap_or_else(|| panic!("{what}: no field")).focus();
        }
        h.run_steps(2);
        h.event(egui::Event::Text("Zyx".into()));
        h.run_steps(1);
        if what.contains("another window") {
            h.state_mut().run("file.new", json!({})).unwrap();
            h.state_mut().sync_document();
        }
        let ctx = h.ctx.clone();
        let holds = h.state_mut().holds_open_work(&ctx, 0.0);
        let before = everything(&h.state().session.documents()[0]).contains("Zyx");
        let work = h.state().unsaved_work();
        std::fs::remove_dir_all(&dir).ok();
        for work in &work {
            localslides_engine::recovery::write(&dir, work).unwrap();
        }
        let mut next = Session::new();
        localslides_engine::recovery::open(&mut next, &dir).unwrap();
        let copied = next.documents().iter().any(|d| everything(d).contains("Zyx"));
        let still = everything(&h.state().session.documents()[0]).contains("Zyx");
        h.state_mut().request_quit();
        let kept = everything(&h.state().session.documents()[0]).contains("Zyx");
        let asked = h.state().dialog.as_ref().is_some_and(|d| d.id == "quit") && !h.state().quit_confirmed;
        if !holds || before || work.len() != 1 || !copied || still || !kept || !asked {
            wrong.push(format!(
                "{what}: holds {holds}, before {before}, {} copies, copied {copied}, changed by it {still}, kept {kept}, asked {asked}",
                work.len()
            ));
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The page of the properties is about to be drawn: its fields are empty, and that is no edit.
#[test]
fn fields_not_drawn_yet_hold_nothing() {
    let mut h = harness();
    h.state_mut().run("file.properties", json!({"title": "Kept"})).unwrap();
    let doc = h.state_mut().session.active_mut().unwrap();
    doc.saved_doc = doc.doc.clone();
    h.state_mut().open_backstage(backstage::Page::Info);
    assert!(h.state().unsaved_work().is_empty());
    h.state_mut().request_quit();
    assert!(h.state().quit_confirmed && h.state().session.active().unwrap().doc.props.title == "Kept");
}

/// What the person is told goes through the catalogs.
#[test]
fn the_messages_about_the_copies_are_translated() {
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    let mut said = Vec::new();
    for language in crate::i18n::LANGUAGES {
        crate::i18n::set_language(language);
        for count in [1, 3] {
            app.tell_recovered(count);
            said.push(app.status.take().unwrap().0);
        }
        said.push(tl!(crate::dialogs::UNOPENED_TEXT).to_string());
    }
    crate::i18n::set_language("en");
    assert!(said[1].contains("Recovered 3 unsaved presentations") && said[4].contains('3') && said[7].contains('3'), "{said:?}");
    let different: std::collections::BTreeSet<_> = said.iter().collect();
    assert_eq!(different.len(), said.len(), "{said:?}");
    app.tell_recovered(0);
    assert!(app.status.is_none());
}

/// Two new presentations have the same ids for their slides and shapes: the title typed in one was put in the
/// other, by the copy and by the close.
#[test]
fn a_title_typed_in_the_outline_stays_in_its_presentation() {
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    let mut h = harness();
    h.state_mut().ui.view = ViewMode::Outline;
    h.run_steps(4);
    let fields: Vec<_> = h.get_all_by_role(egui::accesskit::Role::TextInput).collect();
    fields.iter().find(|node| node.accesskit_node().value().unwrap_or_default() == "Title").unwrap().focus();
    h.run_steps(2);
    h.event(egui::Event::Text("Zyx".into()));
    h.run_steps(1);
    h.state_mut().run("file.new", json!({})).unwrap();
    let title = h.state().session.active().unwrap().doc.slides[0].shapes[0].id.0;
    h.state_mut().run("text.set", json!({"id": title, "text": "Other"})).unwrap();
    let doc = h.state_mut().session.active_mut().unwrap();
    doc.saved_doc = doc.doc.clone();
    h.state_mut().sync_document();
    let first = h.state().session.documents()[0].uid;
    assert_eq!(h.state().unsaved_work().iter().map(|work| work.uid).collect::<Vec<_>>(), [first]);
    h.state_mut().request_quit();
    let has = |i: usize| everything(&h.state().session.documents()[i]).contains("Zyx");
    assert_eq!([has(0), has(1)], [true, false]);
    assert!(!h.state().session.documents()[1].is_dirty());
}
