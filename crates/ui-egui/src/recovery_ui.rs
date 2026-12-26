//! What the person is told of the copies of unsaved presentations, and the text being typed that goes
//! into them. The copies themselves are `localslides_engine::recovery`'s.

use std::path::PathBuf;

use localslides_engine::Target;
use localslides_engine::recovery::Unsaved;
use serde_json::{Value, json};

use crate::dialogs::Dialog;
use crate::{SlideApp, ViewMode, notes};

/// The dialog about the copies that were not opened.
pub(crate) const UNOPENED: &str = "unopenedCopies";

/// Commands that put typed text in a presentation, in order.
type Typed = Vec<(String, Value)>;

fn command(id: &str, params: Value) -> (String, Value) {
    (id.to_string(), params)
}

impl SlideApp {
    /// Says how many presentations came back from the last session.
    pub fn tell_recovered(&mut self, count: usize) {
        match count {
            0 => {}
            1 => self.set_status(tl!("Recovered 1 unsaved presentation from the last session")),
            n => self.set_status(crate::i18n::tr_fmt("Recovered {n} unsaved presentations from the last session", &[("n", &n.to_string())])),
        }
    }

    /// Tells the person which copies of unsaved presentations were not opened, each by its title and file.
    /// `false` when something else is on the screen: ask again later.
    pub fn tell_unopened_copies(&mut self, copies: &[(String, PathBuf)]) -> bool {
        if self.dialog.is_some() || self.show.is_some() {
            return false;
        }
        let mut dialog = Dialog::new(UNOPENED);
        let copies = copies.iter().map(|(title, file)| json!({"title": title, "file": file.to_string_lossy()}));
        dialog.params = Value::Array(copies.collect());
        self.dialog = Some(dialog);
        true
    }

    /// Every presentation with something to lose, the active one first, with the text being typed that is in
    /// no command yet. Cheap: the presentations are shared, not copied.
    pub fn unsaved_work(&self) -> Vec<Unsaved> {
        let active = self.session.active().map(|d| d.uid);
        let mut docs: Vec<_> = self.session.documents().iter().collect();
        docs.sort_by_key(|d| Some(d.uid) != active);
        let typed = |d| self.ctx.as_ref().map(|ctx| self.typed_text(ctx, d)).unwrap_or_default();
        docs.into_iter().filter_map(|d| Unsaved::of(d, typed(d))).collect()
    }

    /// Puts the text being typed in its presentations, before the app looks for unsaved work: the fields do it
    /// when they lose the keyboard, and a close comes first.
    pub(crate) fn settle_typed_text(&mut self, ctx: &egui::Context) {
        let typed: Vec<_> = self.session.documents().iter().map(|d| self.typed_text(ctx, d)).collect();
        let active = self.session.active_index();
        for (i, commands) in typed.into_iter().enumerate().filter(|(_, commands)| !commands.is_empty()) {
            self.session.set_active(i);
            for (id, params) in commands {
                if let Err(e) = self.session.execute(&id, &params) {
                    log::warn!("text being typed is not in the presentation ({id}: {e})");
                }
            }
        }
        if let Some(i) = active {
            self.session.set_active(i);
        }
        self.notes_buf.2.edited = false;
        self.windows.parked_mut().for_each(|window| window.notes_buf.2.edited = false);
    }

    /// [`Self::settle_typed_text`] for a close that a command asked for.
    pub(crate) fn settle_before_a_close(&mut self) {
        if let Some(ctx) = self.ctx.clone() {
            self.settle_typed_text(&ctx);
        }
    }

    /// The text being typed for the presentation `d` that no command has put in it yet. Text on a slide is in
    /// the presentation from the first key; these fields give theirs when they lose the keyboard.
    pub(crate) fn typed_text(&self, ctx: &egui::Context, d: &localslides_engine::DocState) -> Typed {
        let mut typed = Typed::new();
        let panes = std::iter::once(&self.notes_buf).chain(self.windows.parked().map(|(_, window)| &window.notes_buf));
        for (uid, slide, draft) in panes {
            if *uid == d.uid && draft.edited {
                typed.push(command("slide.notes", json!({"body": draft.body, "index": slide})));
            }
        }
        for (i, slide) in d.doc.slides.iter().enumerate() {
            let draft: Option<(localslides_model::text::TextBody, notes::Draft)> =
                ctx.data(|data| data.get_temp(crate::sorter::notes_draft_id(d.uid, i)));
            if let Some((base, draft)) = draft
                && draft.edited
                && base == slide.notes
            {
                typed.push(command("slide.notes", json!({"body": draft.body, "index": i})));
            }
        }
        let stages = std::iter::once((self.shown_document, self.backstage.as_ref()))
            .chain(self.windows.parked().map(|(doc, window)| (doc, window.backstage.as_ref())));
        for (doc, backstage) in stages {
            if doc == Some(d.uid)
                && let Some(properties) = backstage.and_then(|backstage| backstage.typed_properties(d))
            {
                typed.push(command("file.properties", properties));
            }
        }
        if self.session.active().is_some_and(|active| active.uid == d.uid) && d.selection.target == Target::Slides {
            let slide = d.selection.slide;
            let mut on_slide = if self.ui.view == ViewMode::Outline { crate::sorter::outline_drafts(ctx, d) } else { Typed::new() };
            on_slide.extend(self.smartart_line(ctx, d));
            if !on_slide.is_empty() {
                // The copy opens on its first slide.
                typed.push(command("slide.go", json!({"index": slide})));
                typed.append(&mut on_slide);
            }
        }
        typed
    }

    /// The line being typed in the SmartArt Text Pane: the others are the graphic's already.
    fn smartart_line(&self, ctx: &egui::Context, d: &localslides_engine::DocState) -> Option<(String, Value)> {
        let (graphic, lines) = &self.ui.smartart_drafts;
        let (id, art) = localslides_engine::cmd::smartart::selected(d).filter(|(id, art)| id.0 == *graphic && art.nodes.len() == lines.len())?;
        let mut rows = art.nodes.iter().zip(lines).enumerate();
        let (i, (_, line)) =
            rows.find(|(i, (node, line))| node.text != **line && crate::widgets::typing_in(ctx, crate::panels::smartart_line_id(id.0, *i)))?;
        Some(command("smartArt.setNodes", json!({"id": id.0, "index": i, "text": line})))
    }
}

#[cfg(test)]
#[path = "recovery_ui_tests.rs"]
mod tests;
