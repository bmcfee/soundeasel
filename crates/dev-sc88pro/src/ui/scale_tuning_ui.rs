//! Interactive 12-bar Per-Part Scale Tuning (`40 1x 40..4B`), temperament presets,
//! root transposition, and Scala `.scl` loader UI.

use std::fs;
use std::path::Path;

use egui::{Color32, CornerRadius, CursorIcon, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use midi_host_core::BindingBadge;
use midi_host_ui::viz::{color_with_alpha, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER};
use midi_host_ui::{default_patches_dir, HostUiContext};

use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::scale_tuning::{
    parse_scl, scale_cent_to_wire, TemperamentPreset, NOTE_NAMES,
};
use crate::state::Sc88ProState;

use super::{hardware_module_frame, Sc88ProUi};

impl Sc88ProUi {
    pub(super) fn render_scale_tuning_panel(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        state: &Sc88ProState,
        part_idx: u8,
        max_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let p = &state.parts[usize::from(part_idx)];

        hardware_module_frame(
            ui,
            &format!("SCALE TUNING — PART {:02} (40 1x 40..4B)", part_idx + 1),
            COLOR_PRIMARY_BLUE,
            |ui| {
                ui.set_max_width((max_w - 16.0).max(220.0));

                // Controls toolbar: Temperament, Root Key, Reset 12-TET, Load .scl, Copy to All Parts
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Temperament:").strong().size(11.0));
                    let mut chosen_preset = self.scale_preset;
                    egui::ComboBox::from_id_salt(("scale_preset_combo", part_idx))
                        .selected_text(chosen_preset.label())
                        .width(175.0)
                        .show_ui(ui, |ui| {
                            for preset in TemperamentPreset::ALL {
                                if ui
                                    .selectable_label(chosen_preset == preset, preset.label())
                                    .clicked()
                                {
                                    chosen_preset = preset;
                                }
                            }
                        });
                    if chosen_preset != self.scale_preset {
                        self.scale_preset = chosen_preset;
                        self.scale_loaded_label = None;
                        let offsets = chosen_preset.offsets_for_root(self.scale_root);
                        ctx.push_cmd(Sc88ProCmd::SetPartScaleTuning {
                            part: part_idx,
                            offsets,
                        });
                        ctx.unlatch_context_bank();
                        ctx.set_status(format!(
                            "Part {}: Applied {} (Root {})",
                            part_idx + 1,
                            chosen_preset.label(),
                            NOTE_NAMES[usize::from(self.scale_root % 12)]
                        ));
                    }

                    ui.label(RichText::new("Root:").strong().size(11.0));
                    let mut chosen_root = self.scale_root % 12;
                    egui::ComboBox::from_id_salt(("scale_root_combo", part_idx))
                        .selected_text(NOTE_NAMES[usize::from(chosen_root)])
                        .width(56.0)
                        .show_ui(ui, |ui| {
                            for (idx, name) in NOTE_NAMES.iter().enumerate() {
                                let r = idx as u8;
                                if ui.selectable_label(chosen_root == r, *name).clicked() {
                                    chosen_root = r;
                                }
                            }
                        });
                    if chosen_root != self.scale_root % 12 {
                        self.scale_root = chosen_root;
                        self.scale_loaded_label = None;
                        let offsets = self.scale_preset.offsets_for_root(chosen_root);
                        ctx.push_cmd(Sc88ProCmd::SetPartScaleTuning {
                            part: part_idx,
                            offsets,
                        });
                        ctx.unlatch_context_bank();
                        ctx.set_status(format!(
                            "Part {}: Transposed {} to root {}",
                            part_idx + 1,
                            self.scale_preset.label(),
                            NOTE_NAMES[usize::from(chosen_root)]
                        ));
                    }

                    ui.separator();

                    if ui.button("Reset 12-TET").clicked() {
                        self.scale_preset = TemperamentPreset::Equal12Tet;
                        self.scale_loaded_label = None;
                        ctx.push_cmd(Sc88ProCmd::SetPartScaleTuning {
                            part: part_idx,
                            offsets: [0; 12],
                        });
                        ctx.unlatch_context_bank();
                        ctx.set_status(format!("Part {}: Reset Scale Tuning to 12-TET", part_idx + 1));
                    }

                    if ui.button("Load .scl...").clicked() {
                        self.refresh_discovered_scl_files();
                        self.scale_scl_modal_open = true;
                    }

                    if ui
                        .button("Copy to All Parts")
                        .on_hover_text("Apply this 12-note scale tuning to all 16 parts (40 1x 40)")
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::ApplyScaleTuningToAllParts {
                            offsets: p.scale_tuning,
                        });
                        ctx.unlatch_all();
                        ctx.set_status("Applied active scale tuning to all 16 parts");
                    }
                });

                if let Some(ref loaded) = self.scale_loaded_label {
                    ui.label(
                        RichText::new(format!("Active .scl: {loaded}"))
                            .size(10.5)
                            .color(Color32::from_rgb(130, 210, 255)),
                    );
                }

                ui.add_space(6.0);

                // 12-bar bipolar Painter chart (`C`..`B`, `-64..+63c`)
                let chart_w = (max_w - 32.0).clamp(240.0, 760.0);
                let chart_h = 200.0f32;
                let left_axis_w = 34.0f32;
                let bar_gap = 6.0f32;
                let col_w = ((chart_w - left_axis_w - bar_gap * 11.0) / 12.0).max(16.0);
                let top_pad = 14.0f32;
                let bottom_lbl_h = 34.0f32;
                let plot_h = (chart_h - top_pad - bottom_lbl_h).max(80.0);
                let mid_y_rel = top_pad + plot_h * 0.5;

                let (bg_rect, _) = ui.allocate_exact_size(
                    Vec2::new(left_axis_w + 12.0 * col_w + 11.0 * bar_gap, chart_h),
                    Sense::hover(),
                );
                let bg_painter = ui.painter_at(bg_rect);
                bg_painter.rect_filled(bg_rect, CornerRadius::same(4), Color32::from_rgb(16, 19, 24));
                bg_painter.rect_stroke(
                    bg_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, Color32::from_rgb(46, 52, 64)),
                    egui::StrokeKind::Inside,
                );

                // Reference lines: +63c, +32c, 0c, -32c, -64c
                let plot_top = bg_rect.top() + top_pad;
                let plot_bot = plot_top + plot_h;
                let mid_y = bg_rect.top() + mid_y_rel;
                let axis_x = bg_rect.left() + left_axis_w;
                for (cents, label, dashed_alpha) in [
                    (63.0f32, "+63c", 0.25f32),
                    (32.0, "+32c", 0.14),
                    (0.0, "0c", 0.55),
                    (-32.0, "-32c", 0.14),
                    (-64.0, "-64c", 0.25),
                ] {
                    let y = if cents >= 0.0 {
                        mid_y - (cents / 63.0) * (plot_h * 0.5)
                    } else {
                        mid_y + ((-cents) / 64.0) * (plot_h * 0.5)
                    };
                    bg_painter.line_segment(
                        [Pos2::new(axis_x, y), Pos2::new(bg_rect.right() - 6.0, y)],
                        Stroke::new(
                            if cents == 0.0 { 1.2 } else { 0.8 },
                            color_with_alpha(Color32::from_gray(195), dashed_alpha),
                        ),
                    );
                    bg_painter.text(
                        Pos2::new(axis_x - 4.0, y),
                        egui::Align2::RIGHT_CENTER,
                        label,
                        egui::FontId::monospace(8.5),
                        Color32::from_gray(150),
                    );
                }

                for (note_idx, note_name) in NOTE_NAMES.iter().enumerate() {
                    let note_u8 = note_idx as u8;
                    let x0 = axis_x + (note_idx as f32) * (col_w + bar_gap);
                    let col_rect =
                        Rect::from_min_max(Pos2::new(x0, plot_top), Pos2::new(x0 + col_w, plot_bot));
                    let param_id = Sc88ProParamId::PartScaleTuning {
                        part: part_idx,
                        note: note_u8,
                    };
                    let cents = p.scale_tuning[note_idx].clamp(-64, 63);
                    let raw = scale_cent_to_wire(cents);
                    let norm = f32::from(raw) / 127.0;

                    let resp = ui.interact(
                        col_rect,
                        ui.make_persistent_id(("scale_tuning_bar", part_idx, note_u8)),
                        Sense::click_and_drag(),
                    );

                    if resp.double_clicked() {
                        ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                        if cents != 0 {
                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                id: param_id,
                                value: 64,
                            });
                            ctx.unlatch_param(device, &param_id);
                        }
                    } else if resp.drag_started() {
                        ui.ctx().data_mut(|d| d.insert_temp(resp.id, norm));
                    } else if resp.dragged() {
                        let fine = ui.input(|i| i.modifiers.shift);
                        let sens = if fine { 0.0015 } else { 0.0055 };
                        let delta = -resp.drag_delta().y * sens;
                        let acc = ui
                            .ctx()
                            .data(|d| d.get_temp::<f32>(resp.id))
                            .unwrap_or(norm);
                        let next_norm = (acc + delta).clamp(0.0, 1.0);
                        ui.ctx().data_mut(|d| d.insert_temp(resp.id, next_norm));
                        let next_raw = (next_norm * 127.0).round() as u8;
                        if next_raw != raw {
                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                id: param_id,
                                value: next_raw,
                            });
                            ctx.unlatch_param(device, &param_id);
                        }
                    } else if resp.drag_stopped() {
                        ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                    }

                    let col_painter = ui.painter_at(col_rect.expand(3.0));
                    col_painter.rect_filled(col_rect, CornerRadius::same(2), Color32::from_rgb(24, 28, 35));

                    if cents != 0 {
                        let half_h = plot_h * 0.5;
                        let (bar_top, bar_bot, accent) = if cents > 0 {
                            let h = (f32::from(cents) / 63.0) * half_h;
                            ((mid_y - h).max(plot_top), mid_y, COLOR_PRIMARY_BLUE)
                        } else {
                            let h = (f32::from(-cents) / 64.0) * half_h;
                            (mid_y, (mid_y + h).min(plot_bot), COLOR_SECONDARY_AMBER)
                        };
                        let bar_rect = Rect::from_min_max(
                            Pos2::new(col_rect.left() + 2.0, bar_top),
                            Pos2::new(col_rect.right() - 2.0, bar_bot),
                        );
                        col_painter.rect_filled(
                            bar_rect,
                            CornerRadius::same(2),
                            color_with_alpha(accent, 0.72),
                        );
                        col_painter.rect_stroke(
                            bar_rect,
                            CornerRadius::same(2),
                            Stroke::new(1.0, accent),
                            egui::StrokeKind::Inside,
                        );
                    }

                    let badge = ctx.binding_badge_for(device, &param_id);
                    let hw_glow = ctx.is_recently_hw_touched(&param_id);
                    let outline = if hw_glow > 0.01 {
                        Stroke::new(
                            1.8,
                            Color32::from_rgba_unmultiplied(
                                80,
                                235,
                                175,
                                (hw_glow * 230.0).round() as u8,
                            ),
                        )
                    } else {
                        match badge {
                            Some(BindingBadge::Learning) => {
                                Stroke::new(1.5, Color32::from_rgb(255, 110, 70))
                            }
                            Some(BindingBadge::Explicit { latched: true, .. }) => {
                                Stroke::new(1.2, Color32::from_rgb(80, 215, 135))
                            }
                            Some(BindingBadge::ContextBank { latched: true, .. }) => {
                                Stroke::new(1.2, Color32::from_rgb(95, 185, 255))
                            }
                            Some(_) => Stroke::new(1.2, Color32::from_rgb(230, 175, 55)),
                            None if resp.hovered() || resp.dragged() => {
                                Stroke::new(1.2, Color32::from_gray(165))
                            }
                            None => Stroke::new(0.8, Color32::from_rgb(44, 50, 62)),
                        }
                    };
                    col_painter.rect_stroke(
                        col_rect,
                        CornerRadius::same(2),
                        outline,
                        egui::StrokeKind::Inside,
                    );

                    // Formatted cent readout and note label below the bar
                    let val_color = if cents > 0 {
                        Color32::from_rgb(130, 200, 255)
                    } else if cents < 0 {
                        Color32::from_rgb(255, 195, 95)
                    } else {
                        Color32::from_gray(145)
                    };
                    bg_painter.text(
                        Pos2::new(col_rect.center().x, plot_bot + 10.0),
                        egui::Align2::CENTER_CENTER,
                        format!("{cents:+}"),
                        egui::FontId::monospace(9.5),
                        val_color,
                    );
                    let is_black_key = note_name.contains('#');
                    bg_painter.text(
                        Pos2::new(col_rect.center().x, plot_bot + 24.0),
                        egui::Align2::CENTER_CENTER,
                        *note_name,
                        egui::FontId::monospace(10.5),
                        if is_black_key {
                            Color32::from_gray(160)
                        } else {
                            Color32::WHITE
                        },
                    );

                    let resp = resp
                        .on_hover_cursor(CursorIcon::ResizeVertical)
                        .on_hover_text(format!(
                            "Part {} {note_name}: {cents:+} cents (raw 0x{raw:02X}, addr 40 {:02X} {:02X})\nDrag vertically (Shift=fine) • Double-click=0c • Right-click=MIDI Learn",
                            part_idx + 1,
                            crate::protocol::part_patch_addr_mid(part_idx),
                            0x40 + note_u8
                        ));
                    if ctx.attach_learn_chrome(device, &resp, &param_id) {
                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                            id: param_id,
                            value: 64,
                        });
                    }
                }
            },
        );

        self.render_scl_loader_modal(ui, part_idx, ctx);
    }

    fn refresh_discovered_scl_files(&mut self) {
        self.scale_discovered_scl.clear();
        let patches = default_patches_dir();
        for dir in [patches.as_path(), Path::new("."), Path::new("data")] {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|e| e.to_str()) == Some("scl")
                        && !self.scale_discovered_scl.contains(&p)
                    {
                        self.scale_discovered_scl.push(p);
                    }
                }
            }
        }
        self.scale_discovered_scl.sort();
    }

    fn render_scl_loader_modal(
        &mut self,
        ui: &mut egui::Ui,
        part_idx: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        if !self.scale_scl_modal_open {
            return;
        }
        let mut open = true;
        let mut close_now = false;

        egui::Window::new("Load Scala (.scl) Scale")
            .collapsible(false)
            .resizable(true)
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                ui.label("Scala .scl file path (requires 12-note octave scale):");
                ui.text_edit_singleline(&mut self.scale_scl_path);
                if !self.scale_discovered_scl.is_empty() {
                    ui.separator();
                    ui.label("Discovered .scl files:");
                    egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                        for p in &self.scale_discovered_scl {
                            let s = p.display().to_string();
                            if ui.selectable_label(self.scale_scl_path == s, &s).clicked() {
                                self.scale_scl_path = s;
                            }
                        }
                    });
                }

                ui.separator();
                ui.label("Or paste .scl content directly:");
                egui::ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.scale_scl_paste)
                            .desired_rows(5)
                            .desired_width(f32::INFINITY)
                            .code_editor(),
                    );
                });

                ui.horizontal(|ui| {
                    if ui.button("Apply File").clicked() {
                        match fs::read_to_string(&self.scale_scl_path) {
                            Ok(text) => match parse_scl(&text) {
                                Ok(parsed) => {
                                    let offsets = crate::scale_tuning::transpose_scale_tuning(
                                        parsed.offsets_cents,
                                        self.scale_root,
                                    );
                                    ctx.push_cmd(Sc88ProCmd::SetPartScaleTuning {
                                        part: part_idx,
                                        offsets,
                                    });
                                    ctx.unlatch_context_bank();
                                    self.scale_loaded_label = Some(parsed.description.clone());
                                    if parsed.clamped {
                                        ctx.set_status(format!(
                                            "Loaded '{}' (clamped to -64..+63c SC-88Pro range)",
                                            parsed.description
                                        ));
                                    } else {
                                        ctx.set_status(format!(
                                            "Loaded .scl scale '{}' onto Part {}",
                                            parsed.description,
                                            part_idx + 1
                                        ));
                                    }
                                    close_now = true;
                                }
                                Err(err) => ctx.set_status(format!("Scala parse error: {err}")),
                            },
                            Err(err) => ctx.set_status(format!("Failed to read .scl file: {err}")),
                        }
                    }

                    if ui
                        .add_enabled(!self.scale_scl_paste.trim().is_empty(), egui::Button::new("Apply Pasted .scl"))
                        .clicked()
                    {
                        match parse_scl(&self.scale_scl_paste) {
                            Ok(parsed) => {
                                let offsets = crate::scale_tuning::transpose_scale_tuning(
                                    parsed.offsets_cents,
                                    self.scale_root,
                                );
                                ctx.push_cmd(Sc88ProCmd::SetPartScaleTuning {
                                    part: part_idx,
                                    offsets,
                                });
                                ctx.unlatch_context_bank();
                                self.scale_loaded_label = Some(parsed.description.clone());
                                if parsed.clamped {
                                    ctx.set_status(format!(
                                        "Loaded '{}' (clamped to -64..+63c SC-88Pro range)",
                                        parsed.description
                                    ));
                                } else {
                                    ctx.set_status(format!(
                                        "Loaded pasted .scl '{}' onto Part {}",
                                        parsed.description,
                                        part_idx + 1
                                    ));
                                }
                                close_now = true;
                            }
                            Err(err) => ctx.set_status(format!("Scala parse error: {err}")),
                        }
                    }

                    if ui.button("Cancel").clicked() {
                        close_now = true;
                    }
                });
            });

        if close_now || !open {
            self.scale_scl_modal_open = false;
        }
    }
}
