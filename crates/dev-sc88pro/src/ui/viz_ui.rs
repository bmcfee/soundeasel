//! Parameter-space `egui::Painter` visualizations for the Roland SC-88Pro.

use egui::{
    Color32, CornerRadius, CursorIcon, Frame, Margin, Pos2, Rect, Sense, Shape, Stroke, Vec2,
};
use midi_host_core::{subdivision_ms, NoteSubdivision};
use midi_host_ui::viz::{
    color_with_alpha, draw_arrowhead, draw_hollow_diamond, draw_log_freq_db_grid, freq_to_x,
    paint_viz_frame, COLOR_ALERT_VERMILION, COLOR_MUTED_SLATE, COLOR_PRIMARY_BLUE,
    COLOR_SECONDARY_AMBER,
};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, EfxAlgorithm};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::sc88pro_viz::{
    classify_efx_topology, compute_global_delay_taps, eq_2band_gain_db, evaluate_efx_bode_db,
    global_eq_params_hz_db, DelayTap, EfxTopology,
};
use crate::state::Sc88ProState;
use crate::ui::{current_part_voice_label, format_pan_gs, Sc88ProTab};

/// Selectable Y-axis wet send for the 2D Stereo Mix Stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MixStageYAxis {
    #[default]
    Reverb,
    Chorus,
    Delay,
    MaxWet,
}

impl MixStageYAxis {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Reverb => "Reverb",
            Self::Chorus => "Chorus",
            Self::Delay => "Delay",
            Self::MaxWet => "Max Wet",
        }
    }

    fn part_value(self, state: &Sc88ProState, part: u8) -> u8 {
        let p = &state.parts[usize::from(part.min(15))];
        match self {
            Self::Reverb => p.reverb_send,
            Self::Chorus => p.chorus_send,
            Self::Delay => p.delay_send,
            Self::MaxWet => p.reverb_send.max(p.chorus_send).max(p.delay_send),
        }
    }

    fn target_param(self, state: &Sc88ProState, part: u8) -> Sc88ProParamId {
        let p = &state.parts[usize::from(part.min(15))];
        match self {
            Self::Reverb => Sc88ProParamId::PartReverbSend(part),
            Self::Chorus => Sc88ProParamId::PartChorusSend(part),
            Self::Delay => Sc88ProParamId::PartDelaySend(part),
            Self::MaxWet => {
                if p.delay_send > p.reverb_send && p.delay_send >= p.chorus_send {
                    Sc88ProParamId::PartDelaySend(part)
                } else if p.chorus_send > p.reverb_send {
                    Sc88ProParamId::PartChorusSend(part)
                } else {
                    Sc88ProParamId::PartReverbSend(part)
                }
            }
        }
    }
}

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
        let has_out2 = state
            .parts
            .iter()
            .any(|p| p.midi_channel < 16 && p.output_assign != 0);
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

        // Classify parts into Direct vs Routed to EFX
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

        // Draw part group boxes (Direct top, To EFX bottom)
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
                if resp.clicked() && state.selected_part != pi {
                    ctx.push_cmd(Sc88ProCmd::SelectPart { part: pi });
                    ctx.unlatch_context_bank();
                }
                let voice_lbl = current_part_voice_label(state, pi);
                let resp = resp.on_hover_text(format!(
                    "Part {:02}: {voice_lbl}\nRev:{} Cho:{} Dly:{} {}",
                    pi + 1,
                    p.reverb_send,
                    p.chorus_send,
                    p.delay_send,
                    if is_efx_group { "[EFX]" } else { "[Direct]" }
                ));
                let _ = resp;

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

        // Shared EFX block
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

        // Global FX blocks (Reverb, Chorus, Delay)
        let draw_fx_box = |r: Rect, label: &str, lvl: u8, active: bool, accent: Color32| {
            painter.rect_filled(r, CornerRadius::same(3), Color32::from_rgb(23, 28, 36));
            painter.rect_stroke(
                r,
                CornerRadius::same(3),
                Stroke::new(if active { 1.3 } else { 0.9 }, color_with_alpha(accent, if active { 0.95 } else { 0.45 })),
                egui::StrokeKind::Inside,
            );
            painter.text(
                Pos2::new(r.left() + 5.0, r.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::monospace(8.8),
                if active { Color32::WHITE } else { Color32::from_gray(150) },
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

        draw_fx_box(
            rev_rect,
            "REV",
            state.reverb.level,
            focus_p.reverb_send > 0 || state.efx.send_to_reverb > 0,
            Color32::from_rgb(135, 165, 250),
        );
        let cho_lbl = if state.chorus.send_to_reverb > 0 || state.chorus.send_to_delay > 0 {
            "CHO ->"
        } else {
            "CHO"
        };
        draw_fx_box(
            cho_rect,
            cho_lbl,
            state.chorus.level,
            focus_p.chorus_send > 0 || state.efx.send_to_chorus > 0,
            Color32::from_rgb(95, 215, 225),
        );
        let dly_lbl = if state.double_module_mode {
            "DLY BYP"
        } else if state.delay.send_to_reverb > 0 {
            "DLY ->R"
        } else {
            "DLY"
        };
        draw_fx_box(
            dly_rect,
            dly_lbl,
            state.delay.level,
            !state.double_module_mode && (focus_p.delay_send > 0 || state.efx.send_to_delay > 0),
            if state.double_module_mode {
                COLOR_MUTED_SLATE
            } else {
                COLOR_PRIMARY_BLUE
            },
        );

        // Global 2-Band EQ block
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

        // Output blocks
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
            painter.rect_filled(out2_rect, CornerRadius::same(3), Color32::from_rgb(30, 30, 36));
            painter.rect_stroke(
                out2_rect,
                CornerRadius::same(3),
                Stroke::new(0.9, COLOR_MUTED_SLATE),
                egui::StrokeKind::Inside,
            );
            painter.text(
                out2_rect.center(),
                egui::Align2::CENTER_CENTER,
                "OUT2",
                egui::FontId::monospace(8.0),
                Color32::from_gray(195),
            );
        }

        // Signal-flow wires & arrows
        let wire = |a: Pos2, b: Pos2, col: Color32, w: f32| {
            painter.line_segment([a, b], Stroke::new(w, col));
            draw_arrowhead(&painter, b, b - a, 5.0, col);
        };

        // Direct -> REV routed along the top rail above EFX (never crosses EFX box/text)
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

        // EFX -> Rev/Cho/Delay active sends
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

        // Cross-sends between Chorus/Delay -> Reverb routed cleanly outside the FX labels
        if state.chorus.send_to_reverb > 0 {
            let c0 = Pos2::new(cho_rect.center().x, cho_rect.top());
            let c1 = Pos2::new(rev_rect.center().x, rev_rect.bottom());
            painter.line_segment([c0, c1], Stroke::new(1.1, Color32::from_rgb(95, 215, 225)));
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

        // FX -> EQ -> OUT1 (+ EFX EQ bypass / OUT2 lanes when active)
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
            // EFX Send EQ Switch OFF: direct dry EFX path around 2B EQ to OUT1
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
            let out2_start = Pos2::new(left_rect.right(), rect.bottom() - 2.5);
            let out2_elbow = Pos2::new(eq_rect.right() + 2.0, rect.bottom() - 2.5);
            let out2_mid = Pos2::new(eq_rect.right() + 2.0, out2_rect.center().y);
            let out2_end = Pos2::new(out2_rect.left(), out2_rect.center().y);
            painter.add(Shape::line(
                vec![out2_start, out2_elbow, out2_mid, out2_end],
                Stroke::new(1.1, COLOR_MUTED_SLATE),
            ));
            draw_arrowhead(&painter, out2_end, out2_end - out2_mid, 5.0, COLOR_MUTED_SLATE);
        }
    });
}

/// Interactive 2D Stereo Mix Stage (`Pan × Wet Send`, radius = `Level`) in the Mixer tab.
pub(crate) fn render_mix_stage(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    y_axis: MixStageYAxis,
    max_w: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let plot_w = max_w.clamp(240.0, 920.0);
    let desired = Vec2::new(plot_w, 172.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter_at(rect);
    paint_viz_frame(&painter, rect);

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 28.0, rect.top() + 24.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 18.0),
    );
    let rnd_x = inner.left() + inner.width() * 0.04;
    let pan_left = inner.left() + inner.width() * 0.09;
    let pan_right = inner.right() - 4.0;
    let pan_w = (pan_right - pan_left).max(40.0);
    let pan_center_x = pan_left + (63.0 / 126.0) * pan_w;

    // Grid lines: Horizontal 0/64/127, Vertical L63 / C / R63
    for &(yn, lbl) in &[(0.0f32, "0"), (0.5, "64"), (1.0, "127")] {
        let y = inner.bottom() - yn * inner.height();
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(pan_right, y)],
            Stroke::new(0.8, color_with_alpha(COLOR_MUTED_SLATE, 0.22)),
        );
        painter.text(
            Pos2::new(inner.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            lbl,
            egui::FontId::monospace(8.5),
            Color32::from_gray(145),
        );
    }
    painter.line_segment(
        [
            Pos2::new(pan_center_x, inner.top()),
            Pos2::new(pan_center_x, inner.bottom()),
        ],
        Stroke::new(1.0, color_with_alpha(COLOR_MUTED_SLATE, 0.35)),
    );
    painter.line_segment(
        [Pos2::new(rnd_x, inner.top()), Pos2::new(rnd_x, inner.bottom())],
        Stroke::new(0.8, color_with_alpha(COLOR_MUTED_SLATE, 0.2)),
    );

    // Axis labels
    for (x, lbl) in [
        (rnd_x, "RND"),
        (pan_left, "L63"),
        (pan_center_x, "C"),
        (pan_right, "R63"),
    ] {
        painter.text(
            Pos2::new(x, rect.bottom() - 4.0),
            egui::Align2::CENTER_BOTTOM,
            lbl,
            egui::FontId::monospace(8.5),
            Color32::from_gray(160),
        );
    }
    painter.text(
        Pos2::new(rect.left() + 6.0, rect.top() + 4.0),
        egui::Align2::LEFT_TOP,
        format!("2D Mix Stage: Pan × {} (Size=Level • Drag=Pan/Send • Alt+Drag/Wheel=Level)", y_axis.label()),
        egui::FontId::monospace(9.0),
        Color32::from_gray(180),
    );

    let any_solo = state.parts.iter().any(|p| p.soloed);
    let selected_part = state.selected_part.min(15);

    // Draw unselected parts first, selected part last so it stays on top
    let mut order: Vec<u8> = (0..16).filter(|&i| i != selected_part).collect();
    order.push(selected_part);

    for part_idx in order {
        let p = &state.parts[usize::from(part_idx)];
        let is_sel = part_idx == selected_part;
        let silenced = p.muted || (any_solo && !p.soloed) || p.midi_channel >= 16;

        let cx = if p.pan == 0 {
            rnd_x
        } else {
            pan_left + (f32::from(p.pan.saturating_sub(1)) / 126.0) * pan_w
        };
        let send_val = y_axis.part_value(state, part_idx);
        let cy = inner.bottom() - (f32::from(send_val) / 127.0) * inner.height();
        let radius = 6.5 + (f32::from(p.level) / 127.0) * 10.5;
        let center = Pos2::new(cx, cy);

        let hit_rect = Rect::from_center_size(center, Vec2::splat((radius + 4.0) * 2.0));
        let resp = ui.interact(
            hit_rect,
            ui.make_persistent_id(("mix_stage_bubble", part_idx)),
            Sense::click_and_drag(),
        );

        if (resp.clicked() || resp.drag_started()) && state.selected_part != part_idx {
            ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
            ctx.unlatch_context_bank();
        }

        let send_param_id = y_axis.target_param(state, part_idx);
        let pan_id = Sc88ProParamId::PartPan(part_idx);
        let level_id = Sc88ProParamId::PartLevel(part_idx);

        if resp.drag_started() {
            ui.ctx()
                .data_mut(|d| d.insert_temp(resp.id, (f32::from(p.pan), f32::from(send_val), f32::from(p.level))));
        } else if resp.dragged() {
            let fine = ui.input(|i| i.modifiers.shift);
            let alt = ui.input(|i| i.modifiers.alt);
            let scale = if fine { 0.25 } else { 1.0 };
            let delta = resp.drag_delta();
            let (mut f_pan, mut f_send, mut f_lvl) = ui
                .ctx()
                .data(|d| d.get_temp::<(f32, f32, f32)>(resp.id))
                .unwrap_or((f32::from(p.pan), f32::from(send_val), f32::from(p.level)));

            if alt {
                f_lvl = (f_lvl - delta.y * 0.75 * scale).clamp(0.0, 127.0);
                ui.ctx().data_mut(|d| d.insert_temp(resp.id, (f_pan, f_send, f_lvl)));
                let new_lvl = f_lvl.round() as u8;
                if new_lvl != p.level {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: level_id,
                        value: new_lvl,
                    });
                    ctx.unlatch_param(device, &level_id);
                }
            } else {
                let update_pan = p.pan != 0 || delta.x.abs() > 0.0;
                if update_pan {
                    f_pan = (f_pan + (delta.x / pan_w) * 126.0 * scale).clamp(1.0, 127.0);
                }
                f_send = (f_send - (delta.y / inner.height()) * 127.0 * scale).clamp(0.0, 127.0);
                ui.ctx().data_mut(|d| d.insert_temp(resp.id, (f_pan, f_send, f_lvl)));
                let new_pan = f_pan.round() as u8;
                let new_send = f_send.round() as u8;
                if update_pan && new_pan != p.pan {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: pan_id,
                        value: new_pan,
                    });
                    ctx.unlatch_param(device, &pan_id);
                }
                if new_send != send_val {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: send_param_id,
                        value: new_send,
                    });
                    ctx.unlatch_param(device, &send_param_id);
                }
            }
        } else if resp.drag_stopped() {
            ui.ctx()
                .data_mut(|d| d.remove_temp::<(f32, f32, f32)>(resp.id));
        } else if resp.hovered() {
            let wheel_y = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel_y.abs() > 0.5 {
                let step = if wheel_y > 0.0 { 2i16 } else { -2i16 };
                let new_lvl = (i16::from(p.level) + step).clamp(0, 127) as u8;
                if new_lvl != p.level {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: level_id,
                        value: new_lvl,
                    });
                    ctx.unlatch_param(device, &level_id);
                }
            }
        }

        let voice_lbl = current_part_voice_label(state, part_idx);
        let resp = resp.on_hover_text(format!(
            "Part {:02}: {voice_lbl}\nPan: {} | {}: {} | Level: {}{}",
            part_idx + 1,
            format_pan_gs(p.pan),
            y_axis.label(),
            send_val,
            p.level,
            if p.efx_enabled { " | EFX ON" } else { "" }
        ));

        let send_def = if matches!(send_param_id, Sc88ProParamId::PartReverbSend(_)) {
            40
        } else {
            0
        };
        let mut extra_learn_param: Option<Sc88ProParamId> = None;
        let mut reset_send_clicked = false;
        if ctx.attach_learn_context_menu(
            device,
            &resp,
            &pan_id,
            Some(&format!("Part {:02} Pan", part_idx + 1)),
            |ui| {
                ui.separator();
                if ui.button(format!("Learn {} Send MIDI", y_axis.label())).clicked() {
                    extra_learn_param = Some(send_param_id);
                    ui.close();
                }
                if ui.button("Learn Level MIDI").clicked() {
                    extra_learn_param = Some(level_id);
                    ui.close();
                }
                if ui.button(format!("Reset {} Send", y_axis.label())).clicked() {
                    reset_send_clicked = true;
                    ui.close();
                }
            },
        ) {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: pan_id,
                value: 64,
            });
        }
        if let Some(p_id) = extra_learn_param {
            ctx.learn.arm_learn(p_id);
        }
        if reset_send_clicked {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: send_param_id,
                value: send_def,
            });
        }

        let fill = if silenced {
            Color32::from_rgb(56, 63, 72)
        } else if is_sel {
            COLOR_PRIMARY_BLUE
        } else {
            Color32::from_rgb(38, 86, 138)
        };
        let border = if is_sel {
            Stroke::new(2.0, Color32::WHITE)
        } else if p.efx_enabled {
            Stroke::new(2.0, COLOR_SECONDARY_AMBER)
        } else {
            Stroke::new(1.0, Color32::from_gray(195))
        };

        if p.rhythm_map != 0 {
            let pts = vec![
                Pos2::new(center.x, center.y - radius),
                Pos2::new(center.x + radius, center.y),
                Pos2::new(center.x, center.y + radius),
                Pos2::new(center.x - radius, center.y),
            ];
            painter.add(Shape::convex_polygon(pts, fill, border));
            if is_sel && p.efx_enabled {
                let outer = radius + 2.5;
                let opts = vec![
                    Pos2::new(center.x, center.y - outer),
                    Pos2::new(center.x + outer, center.y),
                    Pos2::new(center.x, center.y + outer),
                    Pos2::new(center.x - outer, center.y),
                ];
                painter.add(Shape::closed_line(opts, Stroke::new(1.3, COLOR_SECONDARY_AMBER)));
            }
        } else {
            painter.circle(center, radius, fill, border);
            if is_sel && p.efx_enabled {
                painter.circle_stroke(center, radius + 2.5, Stroke::new(1.3, COLOR_SECONDARY_AMBER));
            }
        }

        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            format!("{}", part_idx + 1),
            egui::FontId::monospace(8.5),
            Color32::WHITE,
        );
    }
}

/// Interactive Global 2-Band EQ Bode Plot (`20 Hz .. 20 kHz`, `-15..+15 dB`) with draggable handles.
pub(crate) fn render_global_eq_bode_plot(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    state: &Sc88ProState,
    max_w: f32,
    height: f32,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let plot_w = ui.available_width().min(max_w).max(160.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(plot_w, height), Sense::hover());
    let painter = ui.painter_at(rect);
    paint_viz_frame(&painter, rect);

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 30.0, rect.top() + 16.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 16.0),
    );
    const MIN_HZ: f32 = 20.0;
    const MAX_HZ: f32 = 20_000.0;
    const MIN_DB: f32 = -15.0;
    const MAX_DB: f32 = 15.0;

    draw_log_freq_db_grid(
        &painter,
        inner,
        MIN_HZ,
        MAX_HZ,
        MIN_DB,
        MAX_DB,
        &[20.0, 50.0, 100.0, 200.0, 400.0, 1000.0, 3000.0, 6000.0, 10_000.0, 20_000.0],
        &[-12.0, -6.0, 0.0, 6.0, 12.0],
    );

    let (lf_hz, lg_db, hf_hz, hg_db) = global_eq_params_hz_db(state);
    let steps = 96;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let xn = (i as f32) / (steps as f32);
        let f = midi_host_ui::viz::x_to_freq(xn, MIN_HZ, MAX_HZ);
        let db = eq_2band_gain_db(f, lf_hz, lg_db, hf_hz, hg_db).clamp(MIN_DB, MAX_DB);
        let yn = (db - MIN_DB) / (MAX_DB - MIN_DB);
        pts.push(Pos2::new(
            inner.left() + xn * inner.width(),
            inner.bottom() - yn * inner.height(),
        ));
    }

    let curve_col = if state.double_module_mode {
        color_with_alpha(COLOR_MUTED_SLATE, 0.55)
    } else {
        Color32::from_rgb(120, 225, 165)
    };
    painter.add(Shape::line(pts, Stroke::new(2.0, curve_col)));

    // Draggable Low & High shelf handles
    for (is_low, freq_hz, gain_db, gain_raw, freq_raw, gain_id, freq_id, col, lbl) in [
        (
            true,
            lf_hz,
            lg_db,
            state.eq.low_gain,
            state.eq.low_freq,
            Sc88ProParamId::EqLowGain,
            Sc88ProParamId::EqLowFreq,
            COLOR_PRIMARY_BLUE,
            if state.eq.low_freq == 0 {
                "200 Hz"
            } else {
                "400 Hz"
            },
        ),
        (
            false,
            hf_hz,
            hg_db,
            state.eq.high_gain,
            state.eq.high_freq,
            Sc88ProParamId::EqHighGain,
            Sc88ProParamId::EqHighFreq,
            COLOR_SECONDARY_AMBER,
            if state.eq.high_freq == 0 {
                "3 kHz"
            } else {
                "6 kHz"
            },
        ),
    ] {
        let hx = inner.left() + freq_to_x(freq_hz, MIN_HZ, MAX_HZ) * inner.width();
        let hy = inner.bottom() - ((gain_db - MIN_DB) / (MAX_DB - MIN_DB)) * inner.height();
        let handle_pos = Pos2::new(hx, hy);
        let handle_rect = Rect::from_center_size(handle_pos, Vec2::splat(16.0));
        let resp = ui.interact(
            handle_rect,
            ui.make_persistent_id(("global_eq_handle", is_low)),
            Sense::click_and_drag(),
        );

        if resp.drag_started() {
            ui.ctx().data_mut(|d| d.insert_temp(resp.id, f32::from(gain_raw)));
        } else if resp.dragged() {
            let fine = ui.input(|i| i.modifiers.shift);
            let scale = if fine { 0.25 } else { 1.0 };
            let cur = ui
                .ctx()
                .data(|d| d.get_temp::<f32>(resp.id))
                .unwrap_or(f32::from(gain_raw));
            let next = (cur - (resp.drag_delta().y / inner.height()) * (MAX_DB - MIN_DB) * scale)
                .clamp(0x34 as f32, 0x4C as f32);
            ui.ctx().data_mut(|d| d.insert_temp(resp.id, next));
            let next_u8 = next.round() as u8;
            if next_u8 != gain_raw {
                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                    id: gain_id,
                    value: next_u8,
                });
                ctx.unlatch_param(device, &gain_id);
            }
        } else if resp.drag_stopped() {
            ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
        } else if resp.clicked() {
            let next_f = if freq_raw == 0 { 1 } else { 0 };
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: freq_id,
                value: next_f,
            });
            ctx.unlatch_param(device, &freq_id);
        }

        let resp = resp
            .on_hover_cursor(CursorIcon::ResizeVertical)
            .on_hover_text(format!(
                "{} Shelf ({lbl}): {:+} dB\nDrag vertically for Gain • Click to toggle Freq",
                if is_low { "Low" } else { "High" },
                i32::from(gain_raw) - 64
            ));
        let mut toggle_freq_clicked = false;
        if ctx.attach_learn_context_menu(
            device,
            &resp,
            &gain_id,
            Some(if is_low {
                "EQ Low Gain"
            } else {
                "EQ High Gain"
            }),
            |ui| {
                ui.separator();
                let toggle_lbl = if is_low {
                    "Toggle Freq (200 / 400 Hz)"
                } else {
                    "Toggle Freq (3 / 6 kHz)"
                };
                if ui.button(toggle_lbl).clicked() {
                    toggle_freq_clicked = true;
                    ui.close();
                }
            },
        ) {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: gain_id,
                value: 64,
            });
        }
        if toggle_freq_clicked {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: freq_id,
                value: if freq_raw == 0 { 1 } else { 0 },
            });
        }

        let draw_col = if state.double_module_mode {
            COLOR_MUTED_SLATE
        } else {
            col
        };
        painter.circle(
            handle_pos,
            5.0,
            draw_col,
            Stroke::new(1.5, if resp.hovered() { Color32::WHITE } else { Color32::from_gray(30) }),
        );
        let lbl_text = format!("{lbl} {:+}dB", i32::from(gain_raw) - 64);
        let galley = painter.layout_no_wrap(lbl_text, egui::FontId::monospace(8.5), draw_col);
        let pad = Vec2::new(4.0, 1.5);
        let place_below = gain_db < -1.5;
        let lbl_x = handle_pos.x.clamp(
            inner.left() + galley.size().x * 0.5 + pad.x,
            inner.right() - galley.size().x * 0.5 - pad.x,
        );
        let lbl_y = if place_below {
            (handle_pos.y + 8.0 + galley.size().y * 0.5)
                .min(inner.bottom() - galley.size().y * 0.5 - pad.y)
        } else {
            (handle_pos.y - 8.0 - galley.size().y * 0.5)
                .max(inner.top() + galley.size().y * 0.5 + pad.y)
        };
        let pill_rect =
            Rect::from_center_size(Pos2::new(lbl_x, lbl_y), galley.size() + pad * 2.0);
        painter.rect_filled(
            pill_rect,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(13, 16, 21, 220),
        );
        painter.galley(pill_rect.min + pad, galley, draw_col);
    }

    if state.double_module_mode {
        paint_bypass_overlay(&painter, rect, "Bypassed in Double Module Mode");
    }
}

/// Read-only EFX EQ / Filter Bode magnitude plot when `evaluate_efx_bode_db` returns `Some`.
pub(crate) fn render_efx_bode_plot(
    ui: &mut egui::Ui,
    algo: &EfxAlgorithm,
    params: &[u8],
    max_w: f32,
    height: f32,
) {
    if evaluate_efx_bode_db(algo, params, 1000.0).is_none() {
        return;
    }

    let plot_w = ui.available_width().min(max_w).max(160.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(plot_w, height), Sense::hover());
    let painter = ui.painter_at(rect);
    paint_viz_frame(&painter, rect);

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 30.0, rect.top() + 16.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 16.0),
    );
    const MIN_HZ: f32 = 20.0;
    const MAX_HZ: f32 = 20_000.0;
    const MIN_DB: f32 = -24.0;
    const MAX_DB: f32 = 18.0;

    draw_log_freq_db_grid(
        &painter,
        inner,
        MIN_HZ,
        MAX_HZ,
        MIN_DB,
        MAX_DB,
        &[20.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 20_000.0],
        &[-18.0, -12.0, -6.0, 0.0, 6.0, 12.0],
    );

    let steps = 110;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let xn = (i as f32) / (steps as f32);
        let f = midi_host_ui::viz::x_to_freq(xn, MIN_HZ, MAX_HZ);
        let db = evaluate_efx_bode_db(algo, params, f)
            .unwrap_or(0.0)
            .clamp(MIN_DB, MAX_DB);
        let yn = (db - MIN_DB) / (MAX_DB - MIN_DB);
        pts.push(Pos2::new(
            inner.left() + xn * inner.width(),
            inner.bottom() - yn * inner.height(),
        ));
    }

    painter.add(Shape::line(pts, Stroke::new(2.0, COLOR_PRIMARY_BLUE)));
    painter.text(
        Pos2::new(rect.right() - 8.0, rect.top() + 3.0),
        egui::Align2::RIGHT_TOP,
        format!("{} Bode (20 Hz..20 kHz)", algo.name),
        egui::FontId::monospace(8.5),
        Color32::from_gray(180),
    );
}

/// Reusable 3-Tap Stereo Delay & EFX Delay Impulse Plot with BPM subdivision ruler.
pub(crate) fn render_delay_impulse_plot(
    ui: &mut egui::Ui,
    taps: &[DelayTap],
    host_bpm: f64,
    max_w: f32,
    height: f32,
    title: &str,
    bypassed_mode2: bool,
) {
    let plot_w = ui.available_width().min(max_w).max(160.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(plot_w, height), Sense::hover());
    let painter = ui.painter_at(rect);
    paint_viz_frame(&painter, rect);

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 8.0, rect.top() + 16.0),
        Pos2::new(rect.right() - 8.0, rect.bottom() - 16.0),
    );
    let timeline_left = inner.left() + 14.0;
    let timeline_w = (inner.right() - timeline_left).max(40.0);
    let center_y = inner.center().y;
    let half_h = (inner.height() * 0.44).max(10.0);

    let max_tap_ms = taps
        .iter()
        .map(|t| t.time_ms)
        .fold(120.0f32, f32::max);
    let max_ms = (max_tap_ms * 1.12).max(120.0);

    // BPM subdivision grid ticks (1/16, 1/8, 1/8D, 1/4, 1/2)
    let mut last_bpm_lbl_x = f32::NEG_INFINITY;
    for (sub_ms, lbl) in [
        (subdivision_ms(host_bpm, NoteSubdivision::Sixteenth) as f32, NoteSubdivision::Sixteenth.short_label()),
        (subdivision_ms(host_bpm, NoteSubdivision::Eighth) as f32, NoteSubdivision::Eighth.short_label()),
        (subdivision_ms(host_bpm, NoteSubdivision::DottedEighth) as f32, NoteSubdivision::DottedEighth.short_label()),
        (subdivision_ms(host_bpm, NoteSubdivision::Quarter) as f32, NoteSubdivision::Quarter.short_label()),
        (subdivision_ms(host_bpm, NoteSubdivision::Quarter) as f32 * 2.0, "1/2"),
    ] {
        if sub_ms > 1.0 && sub_ms <= max_ms {
            let x = timeline_left + (sub_ms / max_ms) * timeline_w;
            painter.line_segment(
                [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
                Stroke::new(0.8, color_with_alpha(COLOR_MUTED_SLATE, 0.25)),
            );
            if x - last_bpm_lbl_x >= 30.0 && x < inner.right() - 22.0 {
                last_bpm_lbl_x = x;
                painter.text(
                    Pos2::new(x, rect.top() + 3.0),
                    egui::Align2::LEFT_TOP,
                    lbl,
                    egui::FontId::monospace(8.0),
                    Color32::from_gray(150),
                );
            }
        }
    }

    // Horizontal centerline & left-gutter L/R legend
    painter.line_segment(
        [Pos2::new(timeline_left, center_y), Pos2::new(inner.right(), center_y)],
        Stroke::new(1.0, color_with_alpha(COLOR_MUTED_SLATE, 0.42)),
    );
    painter.text(
        Pos2::new(inner.left() + 2.0, inner.top()),
        egui::Align2::LEFT_TOP,
        "L",
        egui::FontId::monospace(8.5),
        COLOR_PRIMARY_BLUE,
    );
    painter.text(
        Pos2::new(inner.left() + 2.0, inner.bottom()),
        egui::Align2::LEFT_BOTTOM,
        "R",
        egui::FontId::monospace(8.5),
        COLOR_SECONDARY_AMBER,
    );

    let dim_alpha = if bypassed_mode2 { 0.35 } else { 1.0 };
    for tap in taps {
        let x = timeline_left + (tap.time_ms / max_ms).clamp(0.0, 1.0) * timeline_w;
        let stroke_w = if tap.is_feedback { 1.4 } else { 2.4 };
        let alpha = (if tap.is_feedback { 0.68 } else { 1.0 }) * dim_alpha;

        let is_center = (tap.left.abs() - tap.right.abs()).abs() < 0.02 && tap.left.abs() > 0.01;
        if is_center {
            let amp = tap.left.abs().clamp(0.0, 1.0);
            let dy = amp * half_h;
            let col = color_with_alpha(Color32::from_rgb(220, 232, 246), alpha);
            painter.line_segment(
                [Pos2::new(x, center_y - dy), Pos2::new(x, center_y + dy)],
                Stroke::new(stroke_w, col),
            );
            if tap.left < 0.0 {
                draw_hollow_diamond(&painter, Pos2::new(x, center_y - dy), 3.4, Stroke::new(1.2, col));
            } else if !tap.is_feedback {
                painter.circle_filled(Pos2::new(x, center_y - dy), 2.8, col);
                painter.circle_filled(Pos2::new(x, center_y + dy), 2.8, col);
            }
        } else {
            if tap.left.abs() > 0.01 {
                let dy = tap.left.abs().clamp(0.0, 1.0) * half_h;
                let tip = Pos2::new(x, center_y - dy);
                let col = color_with_alpha(COLOR_PRIMARY_BLUE, alpha);
                painter.line_segment([Pos2::new(x, center_y), tip], Stroke::new(stroke_w, col));
                if tap.left < 0.0 {
                    draw_hollow_diamond(&painter, tip, 3.2, Stroke::new(1.2, col));
                } else {
                    painter.circle_filled(tip, if tap.is_feedback { 2.0 } else { 3.0 }, col);
                }
            }
            if tap.right.abs() > 0.01 {
                let dy = tap.right.abs().clamp(0.0, 1.0) * half_h;
                let tip = Pos2::new(x, center_y + dy);
                let col = color_with_alpha(COLOR_SECONDARY_AMBER, alpha);
                painter.line_segment([Pos2::new(x, center_y), tip], Stroke::new(stroke_w, col));
                if tap.right < 0.0 {
                    draw_hollow_diamond(&painter, tip, 3.2, Stroke::new(1.2, col));
                } else {
                    painter.circle_filled(tip, if tap.is_feedback { 2.0 } else { 3.0 }, col);
                }
            }
        }
    }

    painter.text(
        Pos2::new(inner.right(), rect.bottom() - 3.0),
        egui::Align2::RIGHT_BOTTOM,
        format!("{title} • 0..{max_ms:.0} ms @ {host_bpm:.0} BPM"),
        egui::FontId::monospace(8.5),
        Color32::from_gray(175),
    );

    if bypassed_mode2 {
        paint_bypass_overlay(&painter, rect, "Bypassed in Double Module Mode");
    }
}

/// Convenience wrapper rendering the Global 3-Tap Stereo Delay impulse plot.
pub(crate) fn render_global_delay_impulse_plot(
    ui: &mut egui::Ui,
    state: &Sc88ProState,
    host_bpm: f64,
    max_w: f32,
    height: f32,
) {
    let taps = compute_global_delay_taps(state);
    render_delay_impulse_plot(
        ui,
        &taps,
        host_bpm,
        max_w,
        height,
        "Global 3-Tap Delay",
        state.double_module_mode,
    );
}

/// Centered bipolar delta bars (`-64 .. 0 [ROM Default] .. +63`) for Part Synth relative GS offsets.
pub(crate) fn render_bipolar_delta_bars(
    ui: &mut egui::Ui,
    max_w: f32,
    subtitle: &str,
    left_caption: &str,
    right_caption: &str,
    rows: &[(&str, u8)],
) {
    let plot_w = ui.available_width().min(max_w).max(160.0);
    let row_h = 20.0f32;
    let total_h = 26.0 + (rows.len() as f32) * row_h + 14.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(plot_w, total_h), Sense::hover());
    let painter = ui.painter_at(rect);
    paint_viz_frame(&painter, rect);

    let inner = rect.shrink2(Vec2::new(8.0, 6.0));
    painter.text(
        Pos2::new(inner.left(), inner.top()),
        egui::Align2::LEFT_TOP,
        subtitle,
        egui::FontId::monospace(8.8),
        Color32::from_gray(180),
    );

    let label_w = 56.0f32;
    let val_w = 34.0f32;
    let bar_left = inner.left() + label_w;
    let bar_right = (inner.right() - val_w).max(bar_left + 40.0);
    let bar_mid = 0.5 * (bar_left + bar_right);
    let half_w = 0.5 * (bar_right - bar_left);

    let bars_top = inner.top() + 18.0;
    let bars_bottom = bars_top + (rows.len() as f32) * row_h;

    // Zero / ROM Default centerline
    painter.line_segment(
        [Pos2::new(bar_mid, bars_top), Pos2::new(bar_mid, bars_bottom)],
        Stroke::new(1.2, COLOR_MUTED_SLATE),
    );

    for (i, &(name, raw)) in rows.iter().enumerate() {
        let y_mid = bars_top + (i as f32 + 0.5) * row_h;
        let track_r = Rect::from_min_max(
            Pos2::new(bar_left, y_mid - 5.5),
            Pos2::new(bar_right, y_mid + 5.5),
        );
        painter.rect_filled(track_r, CornerRadius::same(2), Color32::from_rgb(24, 28, 36));

        let delta = i32::from(raw) - 64;
        if delta != 0 {
            let norm = if delta > 0 {
                (delta as f32 / 63.0).clamp(0.0, 1.0)
            } else {
                (delta as f32 / 64.0).clamp(-1.0, 0.0)
            };
            let fill_r = if norm >= 0.0 {
                Rect::from_min_max(
                    Pos2::new(bar_mid, y_mid - 4.5),
                    Pos2::new(bar_mid + norm * half_w, y_mid + 4.5),
                )
            } else {
                Rect::from_min_max(
                    Pos2::new(bar_mid + norm * half_w, y_mid - 4.5),
                    Pos2::new(bar_mid, y_mid + 4.5),
                )
            };
            let col = if norm >= 0.0 {
                COLOR_PRIMARY_BLUE
            } else {
                COLOR_SECONDARY_AMBER
            };
            painter.rect_filled(fill_r, CornerRadius::same(2), col);
        }

        painter.text(
            Pos2::new(inner.left(), y_mid),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::monospace(9.0),
            Color32::from_gray(210),
        );
        painter.text(
            Pos2::new(inner.right(), y_mid),
            egui::Align2::RIGHT_CENTER,
            if delta == 0 {
                "0".to_string()
            } else {
                format!("{delta:+}")
            },
            egui::FontId::monospace(9.0),
            if delta > 0 {
                COLOR_PRIMARY_BLUE
            } else if delta < 0 {
                COLOR_SECONDARY_AMBER
            } else {
                COLOR_MUTED_SLATE
            },
        );
    }

    // Bottom axis scale (collision-guarded for narrow viewports)
    let foot_y = rect.bottom() - 4.0;
    let bar_span = bar_right - bar_left;
    let (left_lbl, center_lbl, right_lbl) = if bar_span < 150.0 {
        ("", "0", "")
    } else if bar_span < 220.0 {
        ("-64", "0 (ROM)", "+63")
    } else {
        (left_caption, "0 [ROM Default]", right_caption)
    };
    if !left_lbl.is_empty() {
        painter.text(
            Pos2::new(bar_left, foot_y),
            egui::Align2::LEFT_BOTTOM,
            left_lbl,
            egui::FontId::monospace(8.0),
            COLOR_SECONDARY_AMBER,
        );
    }
    painter.text(
        Pos2::new(bar_mid, foot_y),
        egui::Align2::CENTER_BOTTOM,
        center_lbl,
        egui::FontId::monospace(8.0),
        COLOR_MUTED_SLATE,
    );
    if !right_lbl.is_empty() {
        painter.text(
            Pos2::new(bar_right, foot_y),
            egui::Align2::RIGHT_BOTTOM,
            right_lbl,
            egui::FontId::monospace(8.0),
            COLOR_PRIMARY_BLUE,
        );
    }
}

fn paint_bypass_overlay(painter: &egui::Painter, rect: Rect, text: &str) {
    painter.rect_filled(
        rect,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(14, 16, 22, 165),
    );
    let badge_w = (rect.width() - 20.0).min(240.0);
    let badge = Rect::from_center_size(rect.center(), Vec2::new(badge_w, 24.0));
    painter.rect_filled(badge, CornerRadius::same(4), Color32::from_rgb(38, 30, 22));
    painter.rect_stroke(
        badge,
        CornerRadius::same(4),
        Stroke::new(1.0, COLOR_ALERT_VERMILION),
        egui::StrokeKind::Inside,
    );
    painter.text(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::monospace(9.5),
        Color32::from_rgb(255, 200, 170),
    );
}
