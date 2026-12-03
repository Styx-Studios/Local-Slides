use super::{Icon, SlideApp, Ui, big_button, enabled, group, json, run, tip};

/// Help: the same two commands the File tab's About page offers, as large buttons.
pub(super) fn help(app: &mut SlideApp, ui: &mut Ui) {
    group(ui, |ui| {
        let en = enabled(app, "app.checkUpdates");
        if big_button(ui, Icon::CheckForUpdates, "Check for Updates…", en).on_hover_text(tip("app.checkUpdates", "Check for Updates…")).clicked()
        {
            run(app, "app.checkUpdates", json!({}));
        }
        let en = enabled(app, "app.about");
        if big_button(ui, Icon::Info, "About Local Slides", en).on_hover_text(tip("app.about", "About Local Slides")).clicked() {
            run(app, "app.about", json!({}));
        }
    });
}
