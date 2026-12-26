//! What goes into the copies of unsaved presentations, and what the person is told of them. The copies themselves are `localslides_engine::recovery`'s.

use std::path::PathBuf;

use localslides_engine::recovery::Unsaved;
use serde_json::{Value, json};

use crate::SlideApp;
use crate::dialogs::Dialog;

/// The dialog about the copies that were not opened.
pub(crate) const UNOPENED: &str = "unopenedCopies";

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
        docs.into_iter().filter_map(|d| Unsaved::of(d, self.typed_text(d))).collect()
    }
}

#[cfg(test)]
#[path = "recovery_ui_tests.rs"]
mod tests;
