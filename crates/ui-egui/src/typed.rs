//! Text that a field holds and no command has put in its presentation yet.
//!
//! Text on a slide is in the presentation from the first key. The fields of the panes (the outline, the notes,
//! the lines of a SmartArt graphic, alternative text) give theirs when the person leaves them. Until then each
//! of them says what it holds every time it is drawn ([`SlideApp::field_holds`]), whichever window and
//! presentation it is in: AutoRecover's copies take it, and a close, a save or an update finds it. A field that
//! is no longer drawn gives its text at once ([`SlideApp::settle_fields_that_are_gone`]).
//!
//! This is the only copy of the text: the field shows what is held here, or what the presentation has. And it is
//! typed over something: when an undo or another command changes that, or takes it away, the text is dropped.
//! Kept, it would undo the undo, or go in the line or the slide that has the place of the one it was typed in.

use egui::{Id, Response, ViewportId};
use localslides_engine::{DocState, Selection, Target};
use localslides_model::{ShapeId, SlideId};
use serde_json::{Value, json};

use crate::{SlideApp, notes};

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
    /// Notes have formatting, which their field shows.
    notes: Option<notes::Draft>,
}

impl Typed {
    pub(crate) fn new(uid: u64, place: Place, command: &'static str, params: Value) -> Self {
        Self { uid, place, command, params, notes: None }
    }

    /// The notes of a slide.
    pub(crate) fn notes(uid: u64, slide: SlideId, draft: &notes::Draft) -> Self {
        Self { notes: Some(draft.clone()), ..Self::new(uid, Place::slide(slide), "slide.notes", json!({"body": draft.body})) }
    }

    /// What `d` has where the text goes: null for a shape that never had text, and `None` when it no longer has
    /// the slide, the shape or the line. A line
    /// has no id: it is the same one while the graphic has as many and its text is the same.
    fn over(&self, d: &DocState) -> Option<Value> {
        let there = self.place.selection(d)?;
        let shape = |id: &str| {
            let id = ShapeId(u32::try_from(self.params.get(id)?.as_u64()?).ok()?);
            localslides_model::find_shape(localslides_engine::cmd::current_shapes(&d.doc, &there)?, id)
        };
        match self.command {
            "slide.notes" => serde_json::to_value(&d.doc.slides.get(there.slide)?.notes).ok(),
            "text.set" => shape("id").map(|shape| json!(shape.text.as_ref().map(|text| text.text()))),
            "shape.altText" => shape("id").map(|shape| json!(shape.descr)),
            "smartArt.setNodes" => {
                let nodes = &shape("id")?.diagram.as_ref()?.nodes;
                let line = usize::try_from(self.params.get("index")?.as_u64()?).ok()?;
                Some(json!([nodes.len(), nodes.get(line)?.text]))
            }
            _ => None,
        }
    }
}

/// A field that holds text, what the presentation had there, and the pass of its window that drew it last.
pub(crate) struct Held {
    viewport: ViewportId,
    field: Id,
    pass: u64,
    over: Value,
    typed: Typed,
}

impl Held {
    /// Whether `d` is the presentation it was typed for, and still has what it was typed over.
    fn stands(&self, d: &DocState) -> bool {
        self.typed.uid == d.uid && self.typed.over(d).as_ref() == Some(&self.over)
    }
}

impl SlideApp {
    /// Every text field that gives its text late calls this when it is drawn, with the presentation `uid` it is
    /// for, and `typed` while its text is not what the presentation has. Puts it there once the person is no
    /// longer typing in the field, and says whether it did.
    pub(crate) fn field_holds(&mut self, field: &Response, uid: u64, typed: Option<Typed>) -> bool {
        let (ctx, viewport) = (&field.ctx, field.ctx.viewport_id());
        self.held.retain(|held| (held.viewport, held.field, held.typed.uid) != (viewport, field.id, uid));
        let Some(typed) = typed else { return false };
        if !crate::widgets::typing_in(ctx, field.id) {
            self.put(&typed);
            return true;
        }
        if let Some(over) = self.document(uid).and_then(|d| typed.over(d)) {
            self.held.push(Held { viewport, field: field.id, pass: ctx.cumulative_pass_nr(), over, typed });
        }
        false
    }

    fn document(&self, uid: u64) -> Option<&DocState> {
        self.session.documents().iter().find(|d| d.uid == uid)
    }

    fn held_in(&self, ctx: &egui::Context, field: Id) -> Option<&Typed> {
        let held = self.held.iter().find(|held| held.viewport == ctx.viewport_id() && held.field == field)?;
        self.document(held.typed.uid).is_some_and(|d| held.stands(d)).then_some(&held.typed)
    }

    /// Whether a field of any window holds text for the presentation in use.
    pub(crate) fn holds_text(&self) -> bool {
        self.session.active().is_some_and(|d| self.held.iter().any(|held| held.stands(d)))
    }

    /// The text that the field `field` of the window being drawn holds.
    pub(crate) fn text_held(&self, ctx: &egui::Context, field: Id) -> Option<String> {
        self.held_in(ctx, field)?.params.get("text").and_then(Value::as_str).map(str::to_string)
    }

    /// The same for a field of notes.
    pub(crate) fn notes_held(&self, ctx: &egui::Context, field: Id) -> Option<notes::Draft> {
        self.held_in(ctx, field)?.notes.clone()
    }

    /// The properties typed in the File tab of any window for the presentation `d`.
    fn typed_properties(&self, d: &DocState) -> Vec<Typed> {
        let stages = std::iter::once((self.shown_document, self.backstage.as_ref()))
            .chain(self.windows.parked().map(|(doc, window)| (doc, window.backstage.as_ref())));
        let properties = stages.filter(|(doc, _)| *doc == Some(d.uid)).filter_map(|(_, backstage)| backstage?.typed_properties(d));
        properties.map(|params| Typed::new(d.uid, Place::in_view(d), "file.properties", params)).collect()
    }

    /// The text typed for `d` that is not in it yet, as commands for a copy of it, which opens on its first
    /// slide.
    pub(crate) fn typed_text(&self, d: &DocState) -> Vec<(String, Value)> {
        let held = self.held.iter().filter(|held| held.stands(d)).map(|held| held.typed.clone());
        let there = self.typed_properties(d).into_iter().chain(held);
        there.filter_map(|typed| Some([typed.place.go()?, (typed.command.to_string(), typed.params)])).flatten().collect()
    }

    /// Puts all the text being typed in its presentations: before a save, before the app looks for unsaved work,
    /// as a close comes before the fields know that they were left, and before an undo, which then takes it out as
    /// the step that it is. Before a redo too: it is an edit made after the undo, and there is no more to redo.
    pub(crate) fn settle_typed_text(&mut self) {
        let properties: Vec<_> = self.session.documents().iter().flat_map(|d| self.typed_properties(d)).collect();
        properties.iter().for_each(|typed| self.put(typed));
        std::mem::take(&mut self.held).iter().for_each(|held| self.put_held(held));
    }

    fn put_held(&mut self, held: &Held) {
        if self.document(held.typed.uid).is_some_and(|d| held.stands(d)) {
            self.put(&held.typed);
        }
    }

    /// Called as the pass that drew a window ends. A field that it did not draw is gone (its pane was closed,
    /// another view or shape was chosen, a slide show began), and nobody would tell it that it was left.
    pub(crate) fn settle_fields_that_are_gone(&mut self, ctx: &egui::Context) {
        let (viewport, pass) = (ctx.viewport_id(), ctx.cumulative_pass_nr());
        let (gone, held) = std::mem::take(&mut self.held).into_iter().partition(|held| held.viewport == viewport && held.pass != pass);
        self.held = held;
        let gone: Vec<Held> = gone;
        if !gone.is_empty() {
            gone.iter().for_each(|held| self.put_held(held));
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
    }
}

#[cfg(test)]
impl SlideApp {
    /// The text of the only field that holds some.
    pub(crate) fn held_text(&self) -> Option<String> {
        let typed = &self.held.first()?.typed;
        typed.notes.as_ref().map(|draft| draft.text.clone()).or_else(|| Some(typed.params.get("text")?.as_str()?.to_string()))
    }

    /// Notes typed on the first slide, for tests that draw nothing.
    pub(crate) fn type_notes(&mut self) {
        let d = self.session.active().expect("a presentation");
        let typed = Typed::new(d.uid, Place::in_view(d), "slide.notes", json!({"text": "Typed"}));
        let over = typed.over(d).expect("a slide");
        self.held.push(Held { viewport: ViewportId::ROOT, field: Id::NULL, pass: 0, over, typed });
    }
}

#[cfg(test)]
#[path = "typed_tests.rs"]
mod tests;
