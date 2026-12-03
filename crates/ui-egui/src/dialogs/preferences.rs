use super::{Dialog, SlideApp, Value, json, theme};

/// What the Preferences dialog can change, as it was when the dialog opened.
pub(super) fn preferences_snapshot(app: &SlideApp) -> Value {
    json!({
        "dark": app.ui.brightness == theme::Brightness::Dark,
        "system": app.ui.system_theme,
        "language": app.ui.language,
        "uiScale": app.ui.ui_scale,
        "updateChecks": app.ui.check_updates_at_startup,
        "prefs": serde_json::to_value(&app.session.prefs).unwrap_or(Value::Null),
    })
}

/// Puts back the settings the Preferences dialog opened with (Cancel, Esc, the close button).
pub(super) fn restore_preferences(app: &mut SlideApp, d: &Dialog) {
    let Some(before) = d.params.get("before") else { return };
    if let Some(dark) = before.get("dark").and_then(Value::as_bool)
        && (app.ui.system_theme || dark != (app.ui.brightness == theme::Brightness::Dark))
    {
        let _ = app.run("view.dark", json!({ "on": dark }));
    }
    if before.get("system").and_then(Value::as_bool) == Some(true) {
        let _ = app.run("view.theme", json!({ "mode": "system" }));
    }
    if let Some(language) = before.get("language").and_then(Value::as_str)
        && language != app.ui.language
    {
        let _ = app.run("view.language", json!({ "language": language }));
    }
    if let Some(scale) = before.get("uiScale").and_then(Value::as_f64) {
        app.ui.ui_scale = scale as f32;
    }
    if let Some(on) = before.get("updateChecks").and_then(Value::as_bool) {
        app.ui.check_updates_at_startup = on;
    }
    if let Some(prefs) = before.get("prefs").and_then(|p| serde_json::from_value(p.clone()).ok()) {
        app.session.prefs = prefs;
    }
}
