//! The Help ribbon tab: Check for Updates… and About Local Slides, the same commands the File
//! tab's About page runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use localslides_engine::Session;

use super::TABS;
use crate::dialogs::updates_ui;
use crate::{Services, SlideApp};

fn harness(tab: &str) -> Harness<'static, SlideApp> {
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.ui.tab = tab.into();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

/// The tabs painted in the tab row (the band above the ribbon card), left to right.
fn tabs_in_the_row(h: &Harness<'_, SlideApp>) -> Vec<String> {
    let mut row: Vec<(String, f32)> = h
        .query_all_by_role(Role::Button)
        .filter_map(|n| {
            let r = n.rect();
            let label = n.accesskit_node().label()?;
            (r.min.y >= 44.0 && r.max.y <= 76.0 && TABS.contains(&label.as_str())).then_some((label, r.max.x))
        })
        .collect();
    row.sort_by(|a, b| a.1.total_cmp(&b.1));
    row.into_iter().map(|(label, _)| label).collect()
}

fn click_button(h: &mut Harness<'_, SlideApp>, label: &str) {
    h.query_all_by_role_and_label(Role::Button, label).next().unwrap_or_else(|| panic!("no “{label}” button")).click();
}

#[test]
fn help_is_the_last_tab_with_check_for_updates_and_about() {
    assert_eq!(TABS.last(), Some(&"Help"), "Help closes the tab row");
    let mut h = harness("Home");
    let row = tabs_in_the_row(&h);
    assert_eq!(row.last().map(String::as_str), Some("Help"), "the row paints Help last: {row:?}");

    // It is a tab like the others: clicking it selects it.
    h.get_by_label("Help").click();
    h.run_steps(3);
    assert_eq!(h.state().ui.tab, "Help");
    assert!(h.query_all_by_role_and_label(Role::Button, "Check for Updates…").next().is_some());
    assert!(h.query_all_by_role_and_label(Role::Button, "About Local Slides").next().is_some());
}

#[test]
fn check_for_updates_asks_for_a_check() {
    let mut h = harness("Help");
    assert!(!updates_ui::check_pending(h.state()));
    click_button(&mut h, "Check for Updates…");
    // One step delivers the click; the next frame's tick would reach the network.
    h.run_steps(1);
    assert!(updates_ui::check_pending(h.state()), "the button asks for a check, as the About page's card does");
}

#[test]
fn about_opens_the_credits_dialog() {
    let mut h = harness("Help");
    click_button(&mut h, "About Local Slides");
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.id.as_str()), Some("about"));
}

/// The tab's two buttons fit the app's minimum window (900 pt wide, `apps/localslides/src/main.rs`).
#[test]
fn the_help_tab_fits_the_narrow_window() {
    const MIN_WIDTH: f32 = 900.0;
    let mut app = SlideApp::new(Session::with_new(), Services::default());
    app.ui.tab = "Help".into();
    let mut h = Harness::builder().with_size(egui::vec2(MIN_WIDTH, 560.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    for label in ["Check for Updates…", "About Local Slides"] {
        let r = h.get_by_label(label).rect();
        assert!(r.min.x >= 0.0 && r.max.x <= MIN_WIDTH, "{label} runs past the {MIN_WIDTH} pt window: {r:?}");
    }
}

/// Visual QA (ignored in CI): the Help tab in both themes, to PNGs for review. Run with
/// `cargo test -p localslides-ui-egui --lib ribbon::help_tests::renders_the_help_tab_for_visual_qa -- --ignored --nocapture`.
#[test]
#[ignore = "visual QA: renders the Help tab to PNGs for review"]
fn renders_the_help_tab_for_visual_qa() {
    for (name, brightness) in [("light", crate::theme::Brightness::Light), ("dark", crate::theme::Brightness::Dark)] {
        // The theme is read when the window starts: set it before the first frame.
        let mut app = SlideApp::new(Session::with_new(), Services::default());
        app.ui.tab = "Help".into();
        app.ui.brightness = brightness;
        let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_ui_state(
            |ui, app: &mut SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
        h.run_steps(3);
        let image = h.render().expect("render");
        let path = std::env::temp_dir().join(format!("localslides-help-tab-{name}.png"));
        image.save(&path).expect("save");
        println!("{}", path.display());
    }
}
