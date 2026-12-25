//! Interactive 6×11 Per-Part Modulation Matrix Heatmap (`40 2x 00..5A`) & CC1/CC2 selectors.

use egui::{Color32, CornerRadius, CursorIcon, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use midi_host_core::BindingBadge;
use midi_host_ui::viz::{color_with_alpha, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER};
use midi_host_ui::HostUiContext;

use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::{ModDest, ModSource, PartModMatrix, Sc88ProState};
use crate::ui::hardware_module_frame;

/// Interactive 6×11 Per-Part Modulation Matrix Heatmap (`40 2x 00..5A`) + CC1/CC2 selectors (`40 1x 1F..20`).
pub(crate) fn render_mod_matrix_heatmap(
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
        &format!("MODULATION MATRIX — PART {:02} (40 2x 00..5A)", part_idx + 1),
        COLOR_PRIMARY_BLUE,
        |ui| {
            ui.set_max_width((max_w - 16.0).max(200.0));

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("CC1:").strong().size(11.0));
                let mut cc1 = p.mod_matrix.cc1_num;
                if ctx.learnable_drag(
                    ui,
                    device,
                    Sc88ProParamId::PartCc1Controller(part_idx),
                    &mut cc1,
                    0..=95,
                    16,
                    0.35,
                ) {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: Sc88ProParamId::PartCc1Controller(part_idx),
                        value: cc1,
                    });
                }

                ui.separator();
                ui.label(RichText::new("CC2:").strong().size(11.0));
                let mut cc2 = p.mod_matrix.cc2_num;
                if ctx.learnable_drag(
                    ui,
                    device,
                    Sc88ProParamId::PartCc2Controller(part_idx),
                    &mut cc2,
                    0..=95,
                    17,
                    0.35,
                ) {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: Sc88ProParamId::PartCc2Controller(part_idx),
                        value: cc2,
                    });
                }

                ui.separator();
                let (pos_r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                ui.painter()
                    .rect_filled(pos_r, CornerRadius::same(2), COLOR_PRIMARY_BLUE);
                ui.label(RichText::new("+").monospace().size(10.5));
                let (neg_r, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                ui.painter()
                    .rect_filled(neg_r, CornerRadius::same(2), COLOR_SECONDARY_AMBER);
                ui.label(RichText::new("-").monospace().size(10.5));
                ui.label(
                    RichText::new("Drag=Depth (Shift=Fine) • DblClick=Default • R-Click=Learn")
                        .size(10.0)
                        .weak(),
                );

                ui.separator();
                if ui.button("Reset Matrix").clicked() {
                    ctx.push_cmd(Sc88ProCmd::ResetPartModMatrix { part: part_idx });
                    ctx.unlatch_context_bank();
                    ctx.set_status(format!(
                        "Reset Part {} Modulation Matrix to GS Reset defaults",
                        part_idx + 1
                    ));
                }
            });

            ui.add_space(4.0);

            egui::ScrollArea::horizontal()
                .id_salt(("mod_matrix_hscroll", part_idx))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let row_hdr_w = 78.0f32;
                    let col_gap = 3.0f32;
                    let group_gap = 7.0f32;
                    let avail_grid_w = (max_w - 32.0).max(200.0);
                    let cell_w = ((avail_grid_w - row_hdr_w - col_gap * 8.0 - group_gap * 2.0)
                        / 11.0)
                        .clamp(45.0, 66.0)
                        .floor();
                    let cell_h = 27.0f32;

                    let col_x_offset = |col_idx: usize| -> f32 {
                        let extra_groups = if col_idx >= 7 {
                            2
                        } else if col_idx >= 3 {
                            1
                        } else {
                            0
                        };
                        row_hdr_w
                            + (col_idx as f32) * (cell_w + col_gap)
                            + (extra_groups as f32) * (group_gap - col_gap)
                    };
                    let total_w = col_x_offset(10) + cell_w;

                    let (grp_rect, _) =
                        ui.allocate_exact_size(Vec2::new(total_w, 15.0), Sense::hover());
                    let grp_painter = ui.painter_at(grp_rect);
                    for (start_col, end_col, lbl, col) in [
                        (0usize, 2usize, "DIRECT", Color32::from_rgb(130, 195, 255)),
                        (3usize, 6usize, "LFO 1", Color32::from_rgb(175, 145, 245)),
                        (7usize, 10usize, "LFO 2", Color32::from_rgb(95, 210, 195)),
                    ] {
                        let x0 = grp_rect.left() + col_x_offset(start_col);
                        let x1 = grp_rect.left() + col_x_offset(end_col) + cell_w;
                        let r = Rect::from_min_max(
                            Pos2::new(x0, grp_rect.top()),
                            Pos2::new(x1, grp_rect.bottom()),
                        );
                        grp_painter.rect_filled(
                            r,
                            CornerRadius::same(3),
                            color_with_alpha(col, 0.14),
                        );
                        grp_painter.text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            lbl,
                            egui::FontId::monospace(8.5),
                            col,
                        );
                    }

                    let (hdr_rect, _) =
                        ui.allocate_exact_size(Vec2::new(total_w, 18.0), Sense::hover());
                    let hdr_painter = ui.painter_at(hdr_rect);
                    hdr_painter.text(
                        Pos2::new(hdr_rect.left() + 4.0, hdr_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Source",
                        egui::FontId::monospace(9.5),
                        Color32::from_gray(165),
                    );
                    for (c_idx, &dst) in ModDest::ALL.iter().enumerate() {
                        let cx = hdr_rect.left() + col_x_offset(c_idx) + cell_w * 0.5;
                        hdr_painter.text(
                            Pos2::new(cx, hdr_rect.center().y),
                            egui::Align2::CENTER_CENTER,
                            dst.short_label(),
                            egui::FontId::monospace(9.5),
                            Color32::from_gray(220),
                        );
                    }

                    ui.add_space(2.0);

                    for &src in &ModSource::ALL {
                        let (row_rect, _) = ui.allocate_exact_size(
                            Vec2::new(total_w, cell_h + 2.0),
                            Sense::hover(),
                        );

                        let row_label = match src {
                            ModSource::Cc1 => format!("CC1 [{}]", p.mod_matrix.cc1_num),
                            ModSource::Cc2 => format!("CC2 [{}]", p.mod_matrix.cc2_num),
                            _ => src.short_label().to_string(),
                        };
                        ui.painter_at(row_rect).text(
                            Pos2::new(row_rect.left() + 4.0, row_rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            row_label,
                            egui::FontId::monospace(10.5),
                            Color32::from_gray(230),
                        );

                        for (c_idx, &dst) in ModDest::ALL.iter().enumerate() {
                            let cell_rect = Rect::from_min_size(
                                Pos2::new(row_rect.left() + col_x_offset(c_idx), row_rect.top() + 1.0),
                                Vec2::new(cell_w, cell_h),
                            );
                            let param_id = Sc88ProParamId::PartModDepth {
                                part: part_idx,
                                source: src,
                                dest: dst,
                            };
                            let (min_v, max_v) = PartModMatrix::bounds(src, dst);
                            let def_v = PartModMatrix::default_raw(src, dst);
                            let raw = if src == ModSource::Bend && dst == ModDest::Pitch {
                                p.effective_bend_pitch()
                            } else {
                                p.mod_matrix.get(src, dst)
                            };
                            let span = f32::from(max_v.saturating_sub(min_v)).max(1.0);
                            let norm = (f32::from(raw.saturating_sub(min_v)) / span).clamp(0.0, 1.0);

                            let resp = ui.interact(
                                cell_rect,
                                ui.make_persistent_id((
                                    "mod_matrix_cell",
                                    part_idx,
                                    src as u8,
                                    dst as u8,
                                )),
                                Sense::click_and_drag(),
                            );

                            if resp.double_clicked() {
                                ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                                if raw != def_v {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: param_id,
                                        value: def_v,
                                    });
                                    ctx.unlatch_param(device, &param_id);
                                }
                            } else if resp.drag_started() {
                                ui.ctx().data_mut(|d| d.insert_temp(resp.id, norm));
                            } else if resp.dragged() {
                                let fine = ui.input(|i| i.modifiers.shift);
                                let sensitivity = if fine { 0.002 } else { 0.0065 };
                                let delta = -resp.drag_delta().y * sensitivity;
                                let acc = ui
                                    .ctx()
                                    .data(|d| d.get_temp::<f32>(resp.id))
                                    .unwrap_or(norm);
                                let new_norm = (acc + delta).clamp(0.0, 1.0);
                                ui.ctx().data_mut(|d| d.insert_temp(resp.id, new_norm));
                                let new_raw = min_v + (new_norm * span).round() as u8;
                                if new_raw != raw {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: param_id,
                                        value: new_raw,
                                    });
                                    ctx.unlatch_param(device, &param_id);
                                }
                            } else if resp.drag_stopped() {
                                ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                            }

                            let signed_t = if PartModMatrix::bipolar_center(src, dst).is_some() {
                                if raw >= 64 {
                                    f32::from(raw - 64) / f32::from(max_v - 64).max(1.0)
                                } else {
                                    -(f32::from(64 - raw) / f32::from(64 - min_v).max(1.0))
                                }
                            } else {
                                f32::from(raw.saturating_sub(min_v)) / span
                            };

                            let painter = ui.painter_at(cell_rect.expand(2.0));
                            let base_bg = Color32::from_rgb(27, 31, 39);
                            painter.rect_filled(cell_rect, CornerRadius::same(3), base_bg);

                            if signed_t.abs() > 1e-4 {
                                let (accent, mag) = if signed_t >= 0.0 {
                                    (COLOR_PRIMARY_BLUE, signed_t.clamp(0.0, 1.0))
                                } else {
                                    (COLOR_SECONDARY_AMBER, (-signed_t).clamp(0.0, 1.0))
                                };
                                painter.rect_filled(
                                    cell_rect,
                                    CornerRadius::same(3),
                                    color_with_alpha(accent, 0.14 + 0.46 * mag),
                                );
                                let bar_w = (cell_rect.width() * mag).max(2.0);
                                let bar_rect = if signed_t >= 0.0 {
                                    Rect::from_min_size(
                                        Pos2::new(cell_rect.left(), cell_rect.bottom() - 3.0),
                                        Vec2::new(bar_w, 3.0),
                                    )
                                } else {
                                    Rect::from_min_size(
                                        Pos2::new(
                                            cell_rect.right() - bar_w,
                                            cell_rect.bottom() - 3.0,
                                        ),
                                        Vec2::new(bar_w, 3.0),
                                    )
                                };
                                painter.rect_filled(bar_rect, CornerRadius::same(1), accent);
                            }

                            let badge = ctx.binding_badge_for(device, &param_id);
                            let hw_glow = ctx.is_recently_hw_touched(&param_id);
                            let stroke = if hw_glow > 0.01 {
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
                                        Stroke::new(1.3, Color32::from_rgb(80, 215, 135))
                                    }
                                    Some(BindingBadge::ContextBank { latched: true, .. }) => {
                                        Stroke::new(1.3, Color32::from_rgb(95, 185, 255))
                                    }
                                    Some(BindingBadge::Explicit { latched: false, .. })
                                    | Some(BindingBadge::ContextBank { latched: false, .. }) => {
                                        Stroke::new(1.3, Color32::from_rgb(230, 175, 55))
                                    }
                                    None if resp.hovered() || resp.dragged() => {
                                        Stroke::new(1.2, Color32::from_gray(165))
                                    }
                                    None => Stroke::new(0.8, Color32::from_rgb(48, 54, 66)),
                                }
                            };
                            painter.rect_stroke(
                                cell_rect,
                                CornerRadius::same(3),
                                stroke,
                                egui::StrokeKind::Inside,
                            );

                            if raw != def_v {
                                painter.circle_filled(
                                    Pos2::new(cell_rect.right() - 4.0, cell_rect.top() + 4.0),
                                    2.0,
                                    Color32::from_rgb(250, 195, 75),
                                );
                            }

                            let text_col = if signed_t.abs() > 1e-4 {
                                Color32::WHITE
                            } else {
                                Color32::from_gray(135)
                            };
                            painter.text(
                                cell_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                PartModMatrix::format_cell_compact(src, dst, raw),
                                egui::FontId::monospace(9.0),
                                text_col,
                            );

                            let lsb = PartModMatrix::addr_lsb(src, dst);
                            let mid_addr = crate::protocol::part_ctrl_addr_mid(part_idx);
                            let resp = resp
                                .on_hover_cursor(CursorIcon::ResizeVertical)
                                .on_hover_text(format!(
                                    "{} -> {}\nValue: {} (raw {} / 0x{:02X}, addr 40 {:02X} {:02X})\nDrag vertically (Shift=fine) • Double-click=default • Right-click=MIDI Learn",
                                    src.full_label(),
                                    dst.full_label(),
                                    PartModMatrix::format_cell_value(src, dst, raw),
                                    raw,
                                    raw,
                                    mid_addr,
                                    lsb
                                ));

                            if ctx.attach_learn_chrome(device, &resp, &param_id) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: param_id,
                                    value: def_v,
                                });
                            }
                        }
                    }
                });
        },
    );
}
