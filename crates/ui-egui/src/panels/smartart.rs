use super::{SlideApp, Tokens, Ui, Value, json};
use crate::typed::{Place, Typed};

/// The field of line `i` of a graphic: its presentation and its shape, as two new presentations have the same ids.
pub(crate) fn line_id(viewport: egui::ViewportId, graphic: (u64, u32), i: usize) -> egui::Id {
    egui::Id::unique(("smartart_line", viewport, graphic, i))
}

/// SmartArt Text Pane: one line per node, indented by level. Enter adds a line after, Tab and
/// Shift+Tab demote and promote, Backspace in an empty line removes it.
pub(super) fn smartart(app: &mut SlideApp, ui: &mut Ui) {
    let selected = app.session.active().and_then(|d| Some((d.uid, Place::in_view(d), localslides_engine::cmd::smartart::selected(d)?)));
    let Some((uid, place, (gid, d))) = selected else {
        ui.label(tl!("Select a SmartArt graphic to edit its text."));
        return;
    };
    let graphic = (uid, gid.0);
    let mut action: Option<(&str, Value)> = None;
    let mut focus_row: Option<usize> = None;
    ui.label(egui::RichText::new(tl!("Type your text here")).color(Tokens::get(ui.ctx()).text_dim));
    ui.add_space(4.0);
    for (i, node) in d.nodes.iter().enumerate() {
        let id = line_id(ui.ctx().viewport_id(), graphic, i);
        // Only the line being typed is not the graphic's.
        let mut draft = app.text_held(ui.ctx(), id).unwrap_or_else(|| node.text.clone());
        ui.horizontal(|ui| {
            ui.add_space(16.0 * node.level as f32);
            ui.label("•");
            let te = egui::TextEdit::singleline(&mut draft).id(id).hint_text(tl!("SmartArt text")).desired_width(f32::INFINITY);
            let r = ui.add(te);
            if app.ui.smartart_focus == Some(i) {
                r.request_focus();
                app.ui.smartart_focus = None;
            }
            if r.gained_focus() || r.has_focus() {
                app.ui.smartart_row = i;
            }
            if r.has_focus() {
                let back = crate::widgets::key_pressed(ui, egui::Key::Backspace);
                if back && draft.is_empty() && node.text.is_empty() && d.nodes.len() > 1 {
                    action = Some(("smartArt.removeNode", json!({"index": i})));
                    focus_row = Some(i.saturating_sub(1));
                }
            }
            if crate::widgets::left_field(&r) {
                let (tab, shift) = ui.input(|inp| (inp.key_pressed(egui::Key::Tab), inp.modifiers.shift));
                if tab {
                    action = Some((if shift { "smartArt.promote" } else { "smartArt.demote" }, json!({"index": i})));
                    focus_row = Some(i);
                } else if ui.input(|inp| inp.key_pressed(egui::Key::Enter)) {
                    action = Some(("smartArt.addNode", json!({"index": i, "position": "after"})));
                    focus_row = Some(i + 1);
                }
            }
            // Before any structural edit, so the edit sees the new text.
            let typed = (node.text != draft).then(|| {
                let params = json!({"id": gid.0, "index": i, "text": draft});
                Typed { uid, place, command: "smartArt.setNodes", params }
            });
            app.field_holds(&r, uid, typed);
        });
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button(tl!("+ Add")).clicked() {
            action = Some(("smartArt.addNode", json!({"index": app.ui.smartart_row.min(d.nodes.len().saturating_sub(1)), "position": "after"})));
        }
        if ui.button(tl!("Remove")).clicked() && !d.nodes.is_empty() {
            action = Some(("smartArt.removeNode", json!({"index": app.ui.smartart_row.min(d.nodes.len() - 1)})));
        }
    });
    if let Some((cmd, mut p)) = action {
        if let Some(o) = p.as_object_mut() {
            o.insert("id".into(), json!(gid.0));
        }
        if let Ok(r) = app.run(cmd, p) {
            let row = r.get("index").and_then(Value::as_u64).map(|v| v as usize).or(focus_row).unwrap_or(0);
            app.ui.smartart_row = row;
            app.ui.smartart_focus = Some(row);
        }
    }
}
