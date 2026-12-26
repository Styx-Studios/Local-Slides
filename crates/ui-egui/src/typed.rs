//! Text that a field holds and no command has put in its presentation yet.
//!
//! Text on a slide is in the presentation from the first key. The fields of the panes (the outline, the notes,
//! the lines of a SmartArt graphic, alternative text) give theirs when the person leaves them. Until then each
//! of them says what it holds every time it is drawn ([`SlideApp::field_holds`]), whichever window and
//! presentation it is in: AutoRecover's copies take it, and a close, a save or an update finds it. A field that
//! is no longer drawn gives its text at once ([`SlideApp::settle_fields_that_are_gone`]).

use egui::{Id, Response, ViewportId};
use localslides_engine::{DocState, Selection, Target};
use localslides_model::SlideId;
use serde_json::{Value, json};

use crate::SlideApp;

/// Where in a presentation a command runs: many work on the slide in view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    target: Target,
    slide: Option<SlideId>,
}

impl Place {
    pub(crate) fn slide(slide: SlideId) -> Self {
        Self { target: Target::Slides, slide: Some(slide) }
    }

    /// What `d` has in view.
    pub(crate) fn in_view(d: &DocState) -> Self {
        Self { target: d.selection.target, slide: d.current_slide().map(|slide| slide.id) }
    }

    /// The selection that has this place in view; `None` when `d` no longer has the slide.
    fn selection(&self, d: &DocState) -> Option<Selection> {
        let slide = self.slide.map_or(Some(0), |id| d.doc.slide_index(id))?;
        Some(Selection { slide, slides: self.slide.into_iter().collect(), target: self.target, ..Default::default() })
    }

    /// The command that brings it into view.
    fn go(&self) -> Option<(String, Value)> {
        match self.target {
            Target::Slides => self.slide.map(|id| ("slide.go".to_string(), json!({"id": id.0}))),
            Target::Master { master } => Some(("view.slideMaster".to_string(), json!({"master": master}))),
            Target::Layout { master, layout } => Some(("view.slideMaster".to_string(), json!({"master": master, "layout": layout}))),
            Target::Handout => Some(("view.handoutMaster".to_string(), json!({}))),
            Target::NotesMaster => Some(("view.notesMaster".to_string(), json!({}))),
        }
    }
}

/// The command that puts the text of a field in the presentation `uid`.
#[derive(Clone, Debug)]
pub(crate) struct Typed {
    pub(crate) uid: u64,
    pub(crate) place: Place,
    pub(crate) command: &'static str,
    pub(crate) params: Value,
}

/// A field that holds text, and the pass of its window that drew it last.
pub(crate) struct Held {
    viewport: ViewportId,
    field: Id,
    pass: u64,
    typed: Typed,
}

impl SlideApp {
    /// Every text field that gives its text late calls this when it is drawn, with the presentation `uid` it is
    /// for, and `typed` while its text is not what the presentation has. Puts it there once the person is no
    /// longer typing in the field, and says whether it did.
    pub(crate) fn field_holds(&mut self, field: &Response, uid: u64, typed: Option<Typed>) -> bool {
        let (ctx, viewport) = (&field.ctx, field.ctx.viewport_id());
        self.held.retain(|held| (held.viewport, held.field, held.typed.uid) != (viewport, field.id, uid));
        let Some(typed) = typed else { return false };
        if crate::widgets::typing_in(ctx, field.id) {
            self.held.push(Held { viewport, field: field.id, pass: ctx.cumulative_pass_nr(), typed });
            return false;
        }
        self.put(&typed);
        true
    }

    /// The text that the field `field` of the window being drawn holds.
    pub(crate) fn text_held(&self, ctx: &egui::Context, field: Id) -> Option<String> {
        let held = self.held.iter().find(|held| held.viewport == ctx.viewport_id() && held.field == field)?;
        held.typed.params.get("text").and_then(Value::as_str).map(str::to_string)
    }

    /// The text typed for the presentation `d` that no command has put in it yet.
    fn typed(&self, d: &DocState) -> Vec<Typed> {
        let stages = std::iter::once((self.shown_document, self.backstage.as_ref()))
            .chain(self.windows.parked().map(|(doc, window)| (doc, window.backstage.as_ref())));
        let properties = stages.filter(|(doc, _)| *doc == Some(d.uid)).filter_map(|(_, backstage)| backstage?.typed_properties(d));
        let properties = properties.map(|params| Typed { uid: d.uid, place: Place::in_view(d), command: "file.properties", params });
        properties.chain(self.held.iter().map(|held| &held.typed).filter(|typed| typed.uid == d.uid).cloned()).collect()
    }

    /// The text typed for `d` that is not in it yet, as commands for a copy of it, which opens on its first
    /// slide.
    pub(crate) fn typed_text(&self, d: &DocState) -> Vec<(String, Value)> {
        let there = self.typed(d).into_iter().filter(|typed| typed.place.selection(d).is_some());
        there.filter_map(|typed| Some([typed.place.go()?, (typed.command.to_string(), typed.params)])).flatten().collect()
    }

    /// Puts all the text being typed in its presentations: before a save, and before the app looks for unsaved
    /// work, as a close comes before the fields know that they were left.
    pub(crate) fn settle_typed_text(&mut self) {
        let typed: Vec<_> = self.session.documents().iter().flat_map(|d| self.typed(d)).collect();
        self.held.clear();
        typed.iter().for_each(|typed| self.put(typed));
    }

    /// Called as the pass that drew a window ends. A field that it did not draw is gone (its pane was closed,
    /// another view or shape was chosen, a slide show began), and nobody would tell it that it was left.
    pub(crate) fn settle_fields_that_are_gone(&mut self, ctx: &egui::Context) {
        let (viewport, pass) = (ctx.viewport_id(), ctx.cumulative_pass_nr());
        let (gone, held) = std::mem::take(&mut self.held).into_iter().partition(|held| held.viewport == viewport && held.pass != pass);
        self.held = held;
        let gone: Vec<Held> = gone;
        if !gone.is_empty() {
            gone.iter().for_each(|held| self.put(&held.typed));
            ctx.request_repaint();
        }
    }

    /// Runs the command where the text was typed, whatever is in view by now, and leaves in view what was.
    fn put(&mut self, typed: &Typed) {
        let Some(at) = self.session.documents().iter().position(|d| d.uid == typed.uid) else { return };
        let active = self.session.active_index().filter(|active| *active != at);
        if active.is_some() {
            self.session.set_active(at);
        }
        let mut before = None;
        if let Some(d) = self.session.active_mut()
            && Place::in_view(d) != typed.place
        {
            // A slide deleted meanwhile took its text with it.
            if let Some(there) = typed.place.selection(d) {
                before = Some(std::mem::replace(&mut d.selection, there));
            }
        }
        let there = self.session.active().is_some_and(|d| Place::in_view(d) == typed.place);
        if there && let Err(e) = self.session.execute(typed.command, &typed.params) {
            log::warn!("typed text is not in the presentation ({}: {e})", typed.command);
            self.set_status(e.to_string());
        }
        if let Some(before) = before
            && let Some(d) = self.session.active_mut()
        {
            d.selection = before;
        }
        if let Some(active) = active {
            self.session.set_active(active);
        }
        if typed.command == "slide.notes" {
            // The pane that holds them, if it is not drawn, would save them again later.
            let body = typed.params.get("body");
            let panes = std::iter::once(&mut self.notes_buf).chain(self.windows.parked_mut().map(|window| &mut window.notes_buf));
            for (uid, _, draft) in panes {
                if *uid == typed.uid && draft.edited && serde_json::to_value(&draft.body).ok().as_ref() == body {
                    draft.edited = false;
                }
            }
        }
    }
}

#[cfg(test)]
impl SlideApp {
    /// Notes typed on the first slide, for tests that draw nothing.
    pub(crate) fn type_notes(&mut self) {
        let d = self.session.active().expect("a presentation");
        let typed = Typed { uid: d.uid, place: Place::in_view(d), command: "slide.notes", params: json!({"text": "Typed"}) };
        self.held.push(Held { viewport: ViewportId::ROOT, field: Id::NULL, pass: 0, typed });
    }
}

#[cfg(test)]
#[path = "typed_tests.rs"]
mod tests;
