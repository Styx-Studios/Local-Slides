//! One background check at start-up (and on demand from Help) for a newer release, and the modal
//! prompt that offers to update and restart. The flow itself is `craft_update::updater::Updater`.

use craft_update::updater::{Status, Updater};
use craft_update::{CheckResultDialog, CheckResultResponse};

use crate::SlideApp;

pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct Runtime {
    pub(crate) updater: Updater,
    /// The desktop host turns the check at start on; tests leave it off.
    enabled: bool,
    check_requested: bool,
    /// A manual check's result dialog is showing (checking, up to date or failed).
    result_open: bool,
}

impl Default for Runtime {
    fn default() -> Self {
        Self { updater: detached(), enabled: false, check_requested: false, result_open: false }
    }
}

/// The updater an app is made with. One with a source of its own has no network and no folders, so
/// it neither takes the person's `window.lock` nor calls off an update that waits for their window.
/// The desktop app's own comes from [`SlideApp::use_system`].
fn detached() -> Updater {
    Updater::new(&crate::UPDATE_APP, VERSION).with_source(std::sync::Arc::new(|| Err("this window has no access to the network".to_string())))
}

/// The real thing, but for its folders, which are under `root`.
#[cfg(test)]
pub(crate) fn updater_in(root: &std::path::Path) -> Updater {
    Updater::new(&crate::UPDATE_APP, VERSION).with_paths(craft_update::Paths::under(root))
}

pub(crate) fn enable(app: &mut SlideApp) {
    app.updates_rt.enabled = true;
}

/// Whether the check at start runs: the option, on by default. The decision is a function of its
/// own because really calling the check goes to the network, which tests don't.
pub(crate) fn checks_at_start(ui: &crate::UiState) -> bool {
    ui.check_updates_at_startup
}

/// Help > Check for Updates…: runs a check and reports the outcome either way.
pub(crate) fn request_check(app: &mut SlideApp) {
    if !matches!(app.updates_rt.updater.status(), Status::Checking) {
        app.updates_rt.check_requested = true;
        app.updates_rt.result_open = true;
    }
}

pub(crate) fn tick(app: &mut SlideApp, ctx: &egui::Context) {
    // The desktop host's lock (`enabled`) and the user's option both have to allow the start-up
    // check; the option is read before the runtime is borrowed.
    let at_start = checks_at_start(&app.ui);
    let rt = &mut app.updates_rt;
    if std::mem::take(&mut rt.check_requested) {
        rt.updater.check_now(ctx);
    } else if rt.enabled && at_start {
        rt.updater.check_at_start(ctx);
    }
    rt.updater.tick(ctx);
}

#[cfg(test)]
/// Offers `release` as the background check does, so a test can measure the card.
pub(crate) fn offer_for_test(app: &mut SlideApp, release: craft_update::Release) {
    app.updates_rt.updater.offer(release);
}

#[cfg(test)]
/// Whether a manual check is waiting for the next tick: what Check for Updates… leaves behind,
/// before anything reaches the network.
pub(crate) fn check_pending(app: &SlideApp) -> bool {
    app.updates_rt.check_requested
}

pub(crate) fn show(app: &mut SlideApp, ctx: &egui::Context) {
    app.update_step(ctx, Updater::show_if);
    let rt = &mut app.updates_rt;
    if rt.result_open {
        match CheckResultDialog::new(&crate::UPDATE_APP, VERSION).show(ctx, rt.updater.status()) {
            CheckResultResponse::Close => rt.result_open = false,
            CheckResultResponse::CheckAgain => rt.check_requested = true,
            CheckResultResponse::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_at_start_follows_the_option() {
        let on = crate::UiState::default();
        assert!(checks_at_start(&on), "the check at start is on by default");
        let off = crate::UiState { check_updates_at_startup: false, ..Default::default() };
        assert!(!checks_at_start(&off), "turning the option off stops the check at start");
    }

    #[test]
    fn an_offered_release_opens_the_prompt() {
        let mut app = SlideApp::new(localslides_engine::Session::new(), crate::Services::default());
        let ctx = egui::Context::default();
        assert!(!app.updates_rt.updater.prompt_open());
        app.updates_rt.updater.offer(craft_update::Release { tag: "v99.0.0".into(), ..Default::default() });
        ctx.run_ui(egui::RawInput::default(), |ui| show(&mut app, ui.ctx())).textures_delta.clear();
        assert!(app.updates_rt.updater.prompt_open());
    }
}
