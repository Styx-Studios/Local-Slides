//! What a close would lose. An update closes the app through the normal path, whose question covers
//! the presentations alone, so it waits while anything else would go too
//! ([`SlideApp::holds_open_work`]).

use std::time::Duration;

use craft_update::updater::{Action, Updater};

use crate::dialogs::Dialog;
use crate::windows::WindowUi;
use crate::{SlideApp, monotonic_secs, show};

/// How long background work that reports nothing new still holds an update. It should end by itself; a
/// server that never answers must not hold every update from then on.
const STUCK: Duration = Duration::from_secs(10 * 60);

/// The background work as it was last seen, and since when (`monotonic_secs`) it has said the same.
#[derive(Default)]
pub(crate) struct Progress(Option<(String, f64)>);

impl Progress {
    /// Takes what the work says at `now`; whether it is still worth waiting for.
    fn moving(&mut self, says: String, now: f64) -> bool {
        if says.is_empty() {
            self.0 = None;
            return false;
        }
        match &self.0 {
            Some((last, since)) if *last == says => now - since < STUCK.as_secs_f64(),
            _ => {
                self.0 = Some((says, now));
                true
            }
        }
    }
}

/// The dialogs that only show something: closing the app loses nothing that was typed or chosen in
/// them. Every other one holds an update, one not known yet included.
const ONLY_SHOW: [&str; 4] = ["about", "accessibility", crate::recovery_ui::UNOPENED, "zoom"];

/// What one window has open, whichever window is drawn.
struct Open<'a> {
    dialog: Option<&'a Dialog>,
    show: Option<&'a show::Show>,
}

impl<'a> Open<'a> {
    /// The window whose state is set aside.
    fn parked(window: &'a WindowUi) -> Self {
        // Every field is looked at here: a new one is either work or named as none.
        let WindowUi {
            dialog,
            show,
            // Text typed there is `typed`'s.
            backstage: _,
            // Messages, and what the next click or frame decides.
            status: _,
            toast: _,
            palette: _,
            tab: _,
            eyedropper: _,
            reuse_target: _,
            thesaurus_query: _,
            anim_preview: _,
            thumb_drag: _,
            slides_focused: _,
            align_to: _,
            canvas_rect: _,
            canvas_scale: _,
            slide_rect: _,
            canvas_region: _,
        } = window;
        Self { dialog: dialog.as_ref(), show: show.as_ref() }
    }

    fn holds(&self) -> bool {
        self.dialog.is_some_and(|dialog| !ONLY_SHOW.contains(&dialog.id.as_str()))
            // In front of an audience.
            || self.show.is_some()
    }
}

impl SlideApp {
    /// The update card for this frame (`show` is [`Updater::show_if`]).
    pub(crate) fn update_step(&mut self, ctx: &egui::Context, show: impl FnOnce(&mut Updater, &egui::Context, bool) -> Action) {
        // The restart helper is scheduled before the app closes, so no update starts over open work.
        let can_start = !self.holds_open_work(ctx, monotonic_secs());
        match show(&mut self.updates_rt.updater, ctx, can_start) {
            Action::OpenUrl(url) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            // The whole app, not the window the card is in: the close of one of several windows closes
            // only that one, and the update would wait for the others. The guarded path asks about
            // unsaved work as for any other quit.
            Action::Close => {
                self.request_quit();
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
            Action::None => {}
        }
    }

    /// Opens the question about saving: `quit` for the whole app, `close` for the presentation of this
    /// window. The offer of an update is drawn over everything, the question included, so it goes.
    pub(crate) fn ask_to_save(&mut self, question: &'static str) {
        self.updates_rt.updater.dismiss_offer();
        self.dialog = Some(Dialog::new(question));
    }

    /// Whether closing the app now would lose something the person started. Each line ends by itself in
    /// a bounded time or is on the screen for the person to end: what can stay for good out of sight is
    /// not here, or an update would never install and nobody would know why. What a close loses all the
    /// same is in `AGENTS.md`.
    pub(crate) fn holds_open_work(&mut self, ctx: &egui::Context, now: f64) -> bool {
        let says = self.ai.progress();
        let working = self.closing_progress.moving(says, now);
        let unsaved = self.session.documents().iter().any(localslides_engine::DocState::is_dirty);
        let typed = self.session.documents().iter().any(|d| !self.typed_text(d).is_empty());
        unsaved || typed || working || self.hands_on(ctx) || self.asking() || self.renaming() || self.reply_at_risk()
    }

    /// A drag in any window, a shape being drawn point by point, or text being typed in a box or a pane, which
    /// the click on the card ends.
    fn hands_on(&self, ctx: &egui::Context) -> bool {
        let down = |key| ctx.input_for(self.windows.viewport_of(key), |i| i.pointer.any_down());
        self.windows.keys_in_order().into_iter().any(down)
            || ctx.input(|i| i.pointer.any_down())
            || ctx.text_edit_focused()
            || self.session.tool.drawing_freeform()
    }

    /// Something typed, chosen or asked waits for the person in any window, or a file is being read into one.
    fn asking(&self) -> bool {
        let drawn = Open { dialog: self.dialog.as_ref(), show: self.show.as_ref() };
        drawn.holds()
            || self.windows.parked().any(|(_, window)| Open::parked(window).holds())
            || self.opening.is_some()
            || self.ai.dialog.is_some()
            || self.ai.settings_open
    }

    /// The name of a shape in the Selection Pane, or of a section in the Slide Sorter, where it can be seen.
    fn renaming(&self) -> bool {
        self.ui.pane.as_deref() == Some("selection") && self.selpane.renaming.is_some()
            || self.ui.view == crate::ViewMode::Sorter && self.sorter.renaming.is_some()
    }

    /// A reply typed and not sent, for a comment that the Comments pane shows.
    fn reply_at_risk(&self) -> bool {
        let Some(doc) = self.session.active().filter(|_| self.ui.pane.as_deref() == Some("comments")) else { return false };
        let typed = |key: &crate::panels::ReplyKey| self.replies.get(key).is_some_and(|text| !text.trim().is_empty());
        let comments = doc.doc.slides.iter().enumerate().flat_map(|(slide, s)| (0..s.comments.len()).map(move |i| (slide, i)));
        !self.replies.is_empty() && comments.filter_map(|(slide, i)| crate::panels::reply_key(doc, slide, i)).any(|key| typed(&key))
    }
}

#[cfg(test)]
#[path = "closing_tests.rs"]
pub(crate) mod tests;
