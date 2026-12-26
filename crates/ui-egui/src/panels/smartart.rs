use super::{SlideApp, Tokens, Ui, Value, json, run};
use crate::typed::{Place, Typed};

/// The Text Pane's lines as they are being typed, and the graphic they were read from: its presentation and
/// its shape, as two new presentations have the same ids. Each window has its own.
type Lines = ((u64, u32), Vec<String>);

/// The field of line `i` of a graphic: its presentation and its shape.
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
    let texts: Vec<String> = d.nodes.iter().map(|n| n.text.clone()).collect();
    let focused_any = ui.ctx().memory(|m| m.focused().is_some()) || app.ui.smartart_focus.is_some();
    let lines_id = egui::Id::unique(("smartart_lines", ui.ctx().viewport_id()));
    let graphic = (uid, gid.0);
    let lines = ui.data(|data| data.get_temp::<Lines>(lines_id));
    let lines = lines.filter(|(of, lines)| *of == graphic && lines.len() == texts.len() && focused_any);
    let mut drafts = lines.map_or_else(|| texts.clone(), |(_, lines)| lines);
    let mut action: Option<(&str, Value)> = None;
    let mut commit: Option<usize> = None;
    let mut focus_row: Option<usize> = None;
    ui.label(egui::RichText::new(tl!("Type your text here")).color(Tokens::get(ui.ctx()).text_dim));
    ui.add_space(4.0);
    for (i, node) in d.nodes.iter().enumerate() {
        let Some(draft) = drafts.get_mut(i) else { break };
        let id = line_id(ui.ctx().viewport_id(), graphic, i);
        ui.horizontal(|ui| {
            ui.add_space(16.0 * node.level as f32);
            ui.label("•");
            let te = egui::TextEdit::singleline(draft).id(id).hint_text(tl!("SmartArt text")).desired_width(f32::INFINITY);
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
                if back && draft.is_empty() && texts.get(i).is_some_and(String::is_empty) && d.nodes.len() > 1 {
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
                commit = Some(i);
            }
            // Before any structural edit, so the edit sees the new text.
            let typed = (texts.get(i) != Some(draft)).then(|| {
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
    if action.is_some() {
        for (i, t) in drafts.iter().enumerate() {
            if Some(i) != commit && texts.get(i) != Some(t) {
                run(app, "smartArt.setNodes", json!({"id": gid.0, "index": i, "text": t}));
            }
        }
    }
    ui.data_mut(|data| data.insert_temp::<Lines>(lines_id, (graphic, drafts)));
    if let Some((cmd, mut p)) = action {
        if let Some(o) = p.as_object_mut() {
            o.insert("id".into(), json!(gid.0));
        }
        if let Ok(r) = app.run(cmd, p) {
            let row = r.get("index").and_then(Value::as_u64).map(|v| v as usize).or(focus_row).unwrap_or(0);
            app.ui.smartart_row = row;
            ui.data_mut(|data| data.remove::<Lines>(lines_id));
            app.ui.smartart_focus = Some(row);
        }
    }
}
