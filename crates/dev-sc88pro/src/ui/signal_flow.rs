//! Multitimbral Signal-Flow & EFX Topology strip.

use egui::{
    Color32, CornerRadius, CursorIcon, Frame, Margin, Pos2, Rect, Sense, Shape, Stroke, Vec2,
};
use midi_host_ui::viz::{
    color_with_alpha, draw_arrowhead, COLOR_MUTED_SLATE, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER,
};
use midi_host_ui::HostUiContext;

use crate::data::catalog;
use crate::driver::{Sc88Pro, Sc88ProCmd};
use crate::sc88pro_viz::{classify_efx_topology, EfxTopology};
use crate::state::Sc88ProState;
use crate::ui::{current_part_voice_label, Sc88ProTab};

/// Interactive collapsible Multitimbral Signal-Flow & EFX Topology Graph.
pub(crate) fn render_signal_flow_strip(
    ui: &mut egui::Ui,
    state: &Sc88ProState,
    hovered_part: &mut Option<u8>,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
    on_switch_tab: &mut Option<Sc88ProTab>,
) {
    let w = ui.available_width().max(240.0);
    let desired_h = 84.0;
    let frame = Frame::new()
        .fill(Color32::from_rgb(17, 20, 26))
        .stroke(Stroke::new(1.0, Color32::from_rgb(46, 54, 68)))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(8, 5));

    frame.show(ui, |ui| {
        let inner_w = (w - 18.0).max(220.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(inner_w, desired_h), Sense::hover());
        let painter = ui.painter_at(rect);

        let left_w = (inner_w * 0.37).clamp(130.0, 340.0);
        let mid_w = (inner_w * 0.25).clamp(95.0, 240.0);
        let right_w = (inner_w - left_w - mid_w - 30.0).max(116.0);

        let left_rect = Rect::from_min_size(rect.min, Vec2::new(left_w, rect.height()));
        let efx_rect = Rect::from_min_size(
            Pos2::new(left_rect.right() + 14.0, rect.top() + 11.0),
            Vec2::new(mid_w, rect.height() - 19.0),
        );
        let fx_x0 = efx_rect.right() + 14.0;
        let fx_col_w = (right_w * 0.42).clamp(62.0, 145.0);
        let eq_col_w = (right_w * 0.27).clamp(44.0, 96.0);
        let out_col_w = (right_w - fx_col_w - eq_col_w - 24.0).max(36.0);

        let rev_rect = Rect::from_min_size(
            Pos2::new(fx_x0, rect.top() + 7.0),
            Vec2::new(fx_col_w, 22.0),
        );
        let cho_rect = Rect::from_min_size(
            Pos2::new(fx_x0, rect.top() + 31.0),
            Vec2::new(fx_col_w, 22.0),
        );
        let dly_rect = Rect::from_min_size(
            Pos2::new(fx_x0, rect.top() + 55.0),
            Vec2::new(fx_col_w, 22.0),
        );

        let eq_rect = Rect::from_min_size(
            Pos2::new(rev_rect.right() + 16.0, rect.top() + 19.0),
            Vec2::new(eq_col_w, 46.0),
        );
        let out2_parts: Vec<u8> = state
            .parts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| (p.midi_channel < 16 && p.output_assign != 0).then_some(i as u8))
            .collect();
        let has_out2 = !out2_parts.is_empty();
        let out1_rect = Rect::from_min_size(
            Pos2::new(
                eq_rect.right() + 8.0,
                if has_out2 {
                    rect.top() + 11.0
                } else {
                    rect.top() + 21.0
                },
            ),
            Vec2::new(out_col_w, if has_out2 { 28.0 } else { 38.0 }),
        );
        let out2_rect = Rect::from_min_size(
            Pos2::new(eq_rect.right() + 8.0, rect.top() + 47.0),
            Vec2::new(out_col_w, 26.0),
        );

        let mut direct_parts = Vec::new();
        let mut efx_parts = Vec::new();
        for i in 0u8..16u8 {
            if state.parts[usize::from(i)].efx_enabled {
                efx_parts.push(i);
            } else {
                direct_parts.push(i);
            }
        }

        let selected_part = state.selected_part.min(15);
        let focus_part = hovered_part.unwrap_or(selected_part);
        let focus_p = &state.parts[usize::from(focus_part)];

        let direct_box = Rect::from_min_size(
            Pos2::new(left_rect.left(), left_rect.top() + 6.0),
            Vec2::new(left_rect.width(), 34.0),
        );
        let efx_box = Rect::from_min_size(
            Pos2::new(left_rect.left(), left_rect.top() + 44.0),
            Vec2::new(left_rect.width(), 34.0),
        );

        for (box_rect, lbl, accent) in [
            (direct_box, "DIRECT", COLOR_PRIMARY_BLUE),
            (efx_box, "TO EFX", COLOR_SECONDARY_AMBER),
        ] {
            painter.rect_filled(
                box_rect,
                CornerRadius::same(4),
                Color32::from_rgb(22, 26, 34),
            );
            painter.rect_stroke(
                box_rect,
                CornerRadius::same(4),
                Stroke::new(1.0, color_with_alpha(accent, 0.45)),
                egui::StrokeKind::Inside,
            );
            painter.text(
                Pos2::new(box_rect.left() + 5.0, box_rect.top() + 3.0),
                egui::Align2::LEFT_TOP,
                lbl,
                egui::FontId::monospace(8.5),
                accent,
            );
        }

        let mut next_hovered: Option<u8> = None;
        let mut draw_part_chips = |parts: &[u8], box_rect: Rect, is_efx_group: bool| {
            let start_x = box_rect.left() + 48.0;
            let avail_chip_w = (box_rect.right() - start_x - 4.0).max(20.0);
            if parts.is_empty() {
                painter.text(
                    Pos2::new(start_x + 4.0, box_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "(none)",
                    egui::FontId::monospace(9.0),
                    COLOR_MUTED_SLATE,
                );
                return;
            }
            let two_rows = parts.len() > 8 && avail_chip_w < (parts.len() as f32) * 16.5;
            let cols = if two_rows { parts.len().div_ceil(2) } else { parts.len() };
            let chip_w = (avail_chip_w / (cols.max(1) as f32) - 2.0).clamp(13.0, 24.0);
            let chip_h = if two_rows {
                ((box_rect.height() - 10.0) * 0.5).max(11.0)
            } else {
                box_rect.height() - 12.0
            };
            for (idx_in_group, &pi) in parts.iter().enumerate() {
                let (row, col) = if two_rows {
                    (idx_in_group / cols, idx_in_group % cols)
                } else {
                    (0, idx_in_group)
                };
                let x = start_x + (col as f32) * (chip_w + 2.0);
                let y = box_rect.top()
                    + if two_rows {
                        4.0 + (row as f32) * (chip_h + 2.0)
                    } else {
                        6.0
                    };
                if x + chip_w > box_rect.right() - 1.0 {
                    continue;
                }
                let p = &state.parts[usize::from(pi)];
                let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(chip_w, chip_h));
                let resp = ui.interact(
                    r,
                    ui.make_persistent_id(("sf_part_chip", pi)),
                    Sense::click(),
                );
                if resp.hovered() {
                    next_hovered = Some(pi);
                }
                if resp.clicked() {
                    ctx.push_cmd(Sc88ProCmd::SetPartEfxEnabled {
                        part: pi,
                        enabled: !p.efx_enabled,
                    });
                    ctx.unlatch_context_bank();
                }
                let voice_lbl = current_part_voice_label(state, pi);
                let _ = resp.on_hover_text(format!(
                    "Part {:02}: {voice_lbl}\nRev:{} Cho:{} Dly:{} {}\nClick to toggle Part EFX Assign",
                    pi + 1,
                    p.reverb_send,
                    p.chorus_send,
                    p.delay_send,
                    if is_efx_group { "[EFX]" } else { "[Direct]" }
                ));

                let is_sel = selected_part == pi;
                let is_hov = *hovered_part == Some(pi);
                let silenced = p.muted || p.midi_channel >= 16;
                let fill = if silenced {
                    Color32::from_rgb(38, 42, 48)
                } else if is_efx_group {
                    color_with_alpha(COLOR_SECONDARY_AMBER, if is_sel { 0.88 } else { 0.48 })
                } else {
                    color_with_alpha(COLOR_PRIMARY_BLUE, if is_sel { 0.88 } else { 0.48 })
                };
                painter.rect_filled(r, CornerRadius::same(3), fill);
                if p.output_assign != 0 {
                    painter.circle_filled(
                        Pos2::new(r.right() - 2.5, r.top() + 2.5),
                        2.0,
                        Color32::from_rgb(80, 215, 195),
                    );
                }
                if is_sel || is_hov {
                    painter.rect_stroke(
                        r,
                        CornerRadius::same(3),
                        Stroke::new(1.3, Color32::WHITE),
                        egui::StrokeKind::Inside,
                    );
                }
                painter.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{}", pi + 1),
                    egui::FontId::monospace(8.5),
                    if silenced {
                        Color32::from_gray(145)
                    } else if is_sel && is_efx_group {
                        Color32::BLACK
                    } else {
                        Color32::WHITE
                    },
                );
            }
        };

        draw_part_chips(&direct_parts, direct_box, false);
        draw_part_chips(&efx_parts, efx_box, true);
        *hovered_part = next_hovered;

        let cat = catalog();
        let active_algo = cat.find_efx_by_type(state.efx.type_msb, state.efx.type_lsb);
        let (topo_badge, algo_name, efx_active) = if let Some(algo) = active_algo {
            let badge = match classify_efx_topology(algo) {
                EfxTopology::Single(_) => "SINGLE".to_string(),
                EfxTopology::DualSerial(a, b) => format!("{a} -> {b}"),
                EfxTopology::DualParallel(a, b) => format!("{a} || {b}"),
            };
            (badge, algo.name.clone(), !efx_parts.is_empty())
        } else {
            ("THRU".to_string(), "Bypassed".to_string(), false)
        };

        let efx_resp = ui
            .interact(
                efx_rect,
                ui.make_persistent_id("sf_efx_block"),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Click to open EFX Pedalboard tab");
        if efx_resp.clicked() {
            *on_switch_tab = Some(Sc88ProTab::Efx);
        }
        let efx_accent = if efx_active {
            COLOR_SECONDARY_AMBER
        } else {
            COLOR_MUTED_SLATE
        };
        painter.rect_filled(
            efx_rect,
            CornerRadius::same(4),
            if efx_active {
                Color32::from_rgb(36, 30, 18)
            } else {
                Color32::from_rgb(24, 27, 34)
            },
        );
        painter.rect_stroke(
            efx_rect,
            CornerRadius::same(4),
            Stroke::new(
                if efx_resp.hovered() || focus_p.efx_enabled {
                    1.5
                } else {
                    1.0
                },
                efx_accent,
            ),
            egui::StrokeKind::Inside,
        );
        let efx_painter = ui.painter_at(efx_rect.shrink2(Vec2::new(4.0, 2.0)));
        efx_painter.text(
            Pos2::new(efx_rect.center().x, efx_rect.top() + 13.0),
            egui::Align2::CENTER_CENTER,
            format!("EFX: {algo_name}"),
            egui::FontId::proportional(10.5),
            Color32::WHITE,
        );
        efx_painter.text(
            Pos2::new(efx_rect.center().x, efx_rect.top() + 31.0),
            egui::Align2::CENTER_CENTER,
            topo_badge,
            egui::FontId::monospace(8.5),
            efx_accent,
        );
        efx_painter.text(
            Pos2::new(efx_rect.center().x, efx_rect.bottom() - 9.0),
            egui::Align2::CENTER_CENTER,
            format!(
                "R:{} C:{} D:{}",
                state.efx.send_to_reverb, state.efx.send_to_chorus, state.efx.send_to_delay
            ),
            egui::FontId::monospace(8.0),
            Color32::from_gray(175),
        );

        let draw_fx_box = |r: Rect, label: &str, lvl: u8, active: bool, accent: Color32| {
            painter.rect_filled(r, CornerRadius::same(3), Color32::from_rgb(23, 28, 36));
            painter.rect_stroke(
                r,
                CornerRadius::same(3),
                Stroke::new(
                    if active { 1.3 } else { 0.9 },
                    color_with_alpha(accent, if active { 0.95 } else { 0.45 }),
                ),
                egui::StrokeKind::Inside,
            );
            painter.text(
                Pos2::new(r.left() + 5.0, r.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::monospace(8.8),
                if active {
                    Color32::WHITE
                } else {
                    Color32::from_gray(150)
                },
            );
            painter.text(
                Pos2::new(r.right() - 4.0, r.center().y),
                egui::Align2::RIGHT_CENTER,
                format!("{lvl}"),
                egui::FontId::monospace(8.5),
                accent,
            );
        };

        let rev_resp = ui
            .interact(rev_rect, ui.make_persistent_id("sf_rev_box"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Click to open Global Reverb & Chorus tab");
        let cho_resp = ui
            .interact(cho_rect, ui.make_persistent_id("sf_cho_box"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Click to open Global Reverb & Chorus tab");
        let dly_resp = ui
            .interact(dly_rect, ui.make_persistent_id("sf_dly_box"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Click to open Global Delay & EQ tab");
        if rev_resp.clicked() || cho_resp.clicked() {
            *on_switch_tab = Some(Sc88ProTab::GlobalRevCho);
        }
        if dly_resp.clicked() {
            *on_switch_tab = Some(Sc88ProTab::GlobalDelayEq);
        }

        let cho_to_rev = state.chorus.send_to_reverb > 0;
        let cho_to_dly = state.chorus.send_to_delay > 0 && !state.double_module_mode;
        let cho_resp = cho_resp.on_hover_text(format!(
            "Click to open Global Reverb & Chorus tab\nChorus Level: {} • To Rev (40 01 3F): {} • To Delay (40 01 40): {}",
            state.chorus.level,
            state.chorus.send_to_reverb,
            if state.double_module_mode {
                "BYP (Mode-2)".to_string()
            } else {
                state.chorus.send_to_delay.to_string()
            }
        ));
        let _ = (rev_resp, cho_resp, dly_resp);

        draw_fx_box(
            rev_rect,
            "REV",
            state.reverb.level,
            focus_p.reverb_send > 0 || state.efx.send_to_reverb > 0 || cho_to_rev,
            Color32::from_rgb(135, 165, 250),
        );
        let cho_lbl = crate::sc88pro_viz::format_send_routing_label(
            "CHO",
            u8::from(cho_to_rev),
            u8::from(cho_to_dly),
        );
        draw_fx_box(
            cho_rect,
            &cho_lbl,
            state.chorus.level,
            focus_p.chorus_send > 0 || state.efx.send_to_chorus > 0 || cho_to_rev || cho_to_dly,
            Color32::from_rgb(95, 215, 225),
        );
        let dly_lbl = if state.double_module_mode {
            "DLY BYP".to_string()
        } else {
            crate::sc88pro_viz::format_send_routing_label("DLY", state.delay.send_to_reverb, 0)
        };
        draw_fx_box(
            dly_rect,
            &dly_lbl,
            state.delay.level,
            !state.double_module_mode && (focus_p.delay_send > 0 || state.efx.send_to_delay > 0),
            if state.double_module_mode {
                COLOR_MUTED_SLATE
            } else {
                COLOR_PRIMARY_BLUE
            },
        );

        let eq_resp = ui
            .interact(eq_rect, ui.make_persistent_id("sf_eq_box"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Click to open Global Delay & EQ tab");
        if eq_resp.clicked() {
            *on_switch_tab = Some(Sc88ProTab::GlobalDelayEq);
        }
        let eq_col = if state.double_module_mode {
            COLOR_MUTED_SLATE
        } else {
            Color32::from_rgb(120, 215, 145)
        };
        painter.rect_filled(eq_rect, CornerRadius::same(4), Color32::from_rgb(22, 27, 32));
        painter.rect_stroke(
            eq_rect,
            CornerRadius::same(4),
            Stroke::new(1.0, color_with_alpha(eq_col, 0.7)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            Pos2::new(eq_rect.center().x, eq_rect.center().y - 7.0),
            egui::Align2::CENTER_CENTER,
            "2B EQ",
            egui::FontId::monospace(9.0),
            eq_col,
        );
        painter.text(
            Pos2::new(eq_rect.center().x, eq_rect.center().y + 7.0),
            egui::Align2::CENTER_CENTER,
            if state.double_module_mode {
                "BYP"
            } else {
                "ACTIVE"
            },
            egui::FontId::monospace(7.8),
            Color32::from_gray(170),
        );

        painter.rect_filled(out1_rect, CornerRadius::same(3), Color32::from_rgb(26, 36, 32));
        painter.rect_stroke(
            out1_rect,
            CornerRadius::same(3),
            Stroke::new(1.0, Color32::from_rgb(95, 200, 145)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            out1_rect.center(),
            egui::Align2::CENTER_CENTER,
            "OUT1",
            egui::FontId::monospace(8.5),
            Color32::WHITE,
        );
        if has_out2 {
            let out2_accent = Color32::from_rgb(80, 215, 195);
            painter.rect_filled(out2_rect, CornerRadius::same(3), Color32::from_rgb(20, 36, 38));
            painter.rect_stroke(
                out2_rect,
                CornerRadius::same(3),
                Stroke::new(1.1, out2_accent),
                egui::StrokeKind::Inside,
            );
            painter.text(
                out2_rect.center(),
                egui::Align2::CENTER_CENTER,
                "OUT2 DRY",
                egui::FontId::monospace(7.8),
                out2_accent,
            );
            let routed_desc: Vec<String> = out2_parts
                .iter()
                .map(|&pi| {
                    let lbl = match state.parts[usize::from(pi)].output_assign {
                        1 => "OUT-2",
                        2 => "OUT-2L",
                        3 => "OUT-2R",
                        _ => "OUT-1",
                    };
                    format!("P{:02} ({lbl})", pi + 1)
                })
                .collect();
            let _ = ui
                .interact(
                    out2_rect,
                    ui.make_persistent_id("sf_out2_box"),
                    Sense::hover(),
                )
                .on_hover_text(format!(
                    "Direct dry OUTPUT-2 bypass (no Reverb/Chorus/Delay/EQ):\n{}",
                    routed_desc.join(", ")
                ));
        }

        let wire = |a: Pos2, b: Pos2, col: Color32, w: f32| {
            painter.line_segment([a, b], Stroke::new(w, col));
            draw_arrowhead(&painter, b, b - a, 5.0, col);
        };

        let direct_col = if !focus_p.efx_enabled {
            COLOR_PRIMARY_BLUE
        } else {
            color_with_alpha(COLOR_PRIMARY_BLUE, 0.35)
        };
        let efx_col = if focus_p.efx_enabled && active_algo.is_some() {
            COLOR_SECONDARY_AMBER
        } else {
            color_with_alpha(COLOR_SECONDARY_AMBER, 0.3)
        };
        let rail_y = rect.top() + 3.5;
        let d0 = Pos2::new(direct_box.right(), direct_box.top() + 9.0);
        let d1 = Pos2::new(direct_box.right() + 5.0, rail_y);
        let d2 = Pos2::new(rev_rect.left() - 6.0, rail_y);
        let d3 = Pos2::new(rev_rect.left() - 6.0, rev_rect.center().y - 3.0);
        let d4 = Pos2::new(rev_rect.left(), rev_rect.center().y - 3.0);
        painter.add(Shape::line(
            vec![d0, d1, d2, d3, d4],
            Stroke::new(if !focus_p.efx_enabled { 1.6 } else { 1.0 }, direct_col),
        ));
        draw_arrowhead(&painter, d4, d4 - d3, 5.0, direct_col);

        wire(
            Pos2::new(efx_box.right(), efx_box.center().y),
            Pos2::new(efx_rect.left(), efx_rect.center().y),
            efx_col,
            if focus_p.efx_enabled { 1.7 } else { 1.0 },
        );

        if state.efx.send_to_reverb > 0 {
            wire(
                Pos2::new(efx_rect.right(), efx_rect.top() + 8.0),
                Pos2::new(rev_rect.left(), rev_rect.center().y + 3.0),
                color_with_alpha(COLOR_SECONDARY_AMBER, 0.75),
                1.2,
            );
        }
        if state.efx.send_to_chorus > 0 {
            wire(
                Pos2::new(efx_rect.right(), efx_rect.center().y),
                Pos2::new(cho_rect.left(), cho_rect.center().y),
                color_with_alpha(COLOR_SECONDARY_AMBER, 0.75),
                1.2,
            );
        }
        if state.efx.send_to_delay > 0 && !state.double_module_mode {
            wire(
                Pos2::new(efx_rect.right(), efx_rect.bottom() - 8.0),
                Pos2::new(dly_rect.left(), dly_rect.center().y),
                color_with_alpha(COLOR_SECONDARY_AMBER, 0.75),
                1.2,
            );
        }

        if cho_to_rev {
            let c0 = Pos2::new(cho_rect.center().x, cho_rect.top());
            let c1 = Pos2::new(rev_rect.center().x, rev_rect.bottom());
            wire(c0, c1, Color32::from_rgb(95, 215, 225), 1.2);
        }
        if cho_to_dly {
            let d0 = Pos2::new(cho_rect.center().x, cho_rect.bottom());
            let d1 = Pos2::new(dly_rect.center().x, dly_rect.top());
            wire(d0, d1, Color32::from_rgb(95, 215, 225), 1.2);
        }
        if state.delay.send_to_reverb > 0 && !state.double_module_mode {
            let bus_x = rev_rect.right() + 5.0;
            let p0 = Pos2::new(dly_rect.right(), dly_rect.top() + 5.0);
            let p1 = Pos2::new(bus_x, dly_rect.top() + 5.0);
            let p2 = Pos2::new(bus_x, rev_rect.bottom() - 4.0);
            let p3 = Pos2::new(rev_rect.right(), rev_rect.bottom() - 4.0);
            painter.add(Shape::line(
                vec![p0, p1, p2, p3],
                Stroke::new(1.1, COLOR_PRIMARY_BLUE),
            ));
            draw_arrowhead(&painter, p3, p3 - p2, 4.0, COLOR_PRIMARY_BLUE);
        }

        for fx_r in [rev_rect, cho_rect, dly_rect] {
            painter.line_segment(
                [
                    Pos2::new(fx_r.right(), fx_r.center().y + 2.0),
                    Pos2::new(eq_rect.left(), eq_rect.center().y),
                ],
                Stroke::new(1.1, color_with_alpha(COLOR_MUTED_SLATE, 0.55)),
            );
        }
        if !efx_parts.is_empty() && !state.efx.send_eq_switch && !state.double_module_mode {
            let bypass_mid = Pos2::new(eq_rect.center().x, eq_rect.bottom() + 6.0);
            painter.add(Shape::line(
                vec![
                    Pos2::new(efx_rect.right(), efx_rect.bottom() - 4.0),
                    Pos2::new(eq_rect.left() - 4.0, bypass_mid.y),
                    bypass_mid,
                    Pos2::new(out1_rect.left(), out1_rect.center().y),
                ],
                Stroke::new(1.1, color_with_alpha(COLOR_SECONDARY_AMBER, 0.65)),
            ));
        }
        wire(
            Pos2::new(eq_rect.right(), eq_rect.center().y),
            Pos2::new(out1_rect.left(), out1_rect.center().y),
            Color32::from_rgb(120, 215, 145),
            1.5,
        );
        if has_out2 {
            let out2_accent = Color32::from_rgb(80, 215, 195);
            let out2_start = Pos2::new(left_rect.right(), rect.bottom() - 2.5);
            let out2_elbow = Pos2::new(eq_rect.right() + 2.0, rect.bottom() - 2.5);
            let out2_mid = Pos2::new(eq_rect.right() + 2.0, out2_rect.center().y);
            let out2_end = Pos2::new(out2_rect.left(), out2_rect.center().y);
            painter.add(Shape::line(
                vec![out2_start, out2_elbow, out2_mid, out2_end],
                Stroke::new(1.3, out2_accent),
            ));
            draw_arrowhead(&painter, out2_end, out2_end - out2_mid, 5.0, out2_accent);
        }
    });
}
