//! Overlaid 4-Operator Rate-to-Time Envelope Plot with draggable breakpoint handles,
//! L4 baseline indicator, A/B diff ghosting, EG Archetypes, Copy EG, and interactive/live
//! Time Scrubber for the Yamaha Reface DX.

use egui::{
    Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use midi_host_ui::HostUiContext;

use crate::data::dx_algorithms;
use crate::dx::{RefaceDx, RefaceDxCmd, RefaceDxParamId, RefaceDxState};
use crate::dx_viz::{
    axis_x_to_time, eg_archetype_params, evaluate_dx_envelopes_scaled, format_time_short,
    rate_to_segment_seconds, segment_seconds_to_rate, time_to_axis_x, EgArchetype, OpEnvTrajectory,
};
use crate::ui::dx_signal_tree::{color_with_alpha, draw_op_shape_icon, COLOR_MUTED, OP_COLORS};
use crate::viz_common::{draw_dashed_polyline, draw_scrubber_cursor};

/// Persistent UI configuration for the Overlaid 4-Op Envelope Plot.
#[derive(Clone, Debug)]
pub struct DxEnvPlotConfig {
    /// `true` = logarithmic time axis (`ln(1 + t/k)`), `false` = linear time axis.
    pub log_time: bool,
    /// `true` = curves weighted by effective operator gain, `false` = normalized `0..127`.
    pub weighted_scale: bool,
    /// Simulated note hold duration in seconds (`0.25..=4.0`, default `1.5`).
    pub note_hold_s: f32,
    /// Frozen `t_total` during horizontal breakpoint dragging to prevent axis scale jitter.
    drag_t_total_lock: Option<f32>,
}

impl Default for DxEnvPlotConfig {
    fn default() -> Self {
        Self {
            log_time: true,
            weighted_scale: true,
            note_hold_s: 1.5,
            drag_t_total_lock: None,
        }
    }
}

/// Layout & interaction metadata returned from [`render_overlaid_envelope_plot`].
#[derive(Clone, Copy, Debug)]
pub struct EnvPlotOutput {
    pub card_rect: Rect,
    pub plot_rect: Rect,
    pub ruler_rect: Rect,
    pub handle_rects: [Rect; 4],
    pub hovered_op: Option<u8>,
    #[cfg(test)]
    pub row1_toggles: [Rect; 4],
    #[cfg(test)]
    pub op_chips: [Rect; 4],
    #[cfg(test)]
    pub archetype_btn: Rect,
    #[cfg(test)]
    pub archetype_first_item: Rect,
    #[cfg(test)]
    pub copy_eg_btn: Rect,
    #[cfg(test)]
    pub copy_eg_items: [Rect; 3],
}

impl Default for EnvPlotOutput {
    fn default() -> Self {
        Self {
            card_rect: Rect::NOTHING,
            plot_rect: Rect::NOTHING,
            ruler_rect: Rect::NOTHING,
            handle_rects: [Rect::NOTHING; 4],
            hovered_op: None,
            #[cfg(test)]
            row1_toggles: [Rect::NOTHING; 4],
            #[cfg(test)]
            op_chips: [Rect::NOTHING; 4],
            #[cfg(test)]
            archetype_btn: Rect::NOTHING,
            #[cfg(test)]
            archetype_first_item: Rect::NOTHING,
            #[cfg(test)]
            copy_eg_btn: Rect::NOTHING,
            #[cfg(test)]
            copy_eg_items: [Rect::NOTHING; 3],
        }
    }
}

/// Renders the Overlaid 4-Operator Rate-to-Time Envelope Plot + Time Scrubber card.
#[allow(clippy::too_many_arguments)]
pub fn render_overlaid_envelope_plot(
    ui: &mut egui::Ui,
    device: &RefaceDx,
    ctx: &mut HostUiContext<'_, RefaceDx>,
    cfg: &mut DxEnvPlotConfig,
    scrubber_time_s: &mut f32,
    live_scrub_time_s: Option<f32>,
    ref_note: u8,
    ref_vel: u8,
    external_hovered_op: Option<u8>,
    diff_other: Option<&RefaceDxState>,
    card_width: f32,
    plot_height: f32,
) -> EnvPlotOutput {
    let st = ctx.device_state().clone();
    let algos = dx_algorithms();
    let active_algo = &algos.algorithms[usize::from(st.algorithm().min(11))];
    let active_op = st.active_op.min(3);
    cfg.note_hold_s = cfg.note_hold_s.clamp(0.25, 4.0);

    let trajectories = std::array::from_fn::<OpEnvTrajectory, 4, _>(|i| {
        OpEnvTrajectory::from_state_scaled(&st, i as u8, cfg.note_hold_s, ref_note, ref_vel)
    });
    let natural_t_total = trajectories
        .iter()
        .map(|tr| tr.t_release_end)
        .fold(0.0f32, f32::max)
        .max(cfg.note_hold_s + 0.5)
        .max(0.5);
    let t_total = cfg.drag_t_total_lock.unwrap_or(natural_t_total).max(0.5);
    *scrubber_time_s = scrubber_time_s.clamp(0.0, t_total);

    let mut out = EnvPlotOutput::default();
    let inner_w = (card_width - 18.0).max(240.0);

    let frame_resp = Frame::new()
        .fill(Color32::from_rgb(20, 24, 30))
        .stroke(Stroke::new(
            1.0,
            OP_COLORS[usize::from(active_op)].gamma_multiply(0.70),
        ))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                // ---- Row 1: Title, Axis, Scaling, Hold ----
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new("4-OP ENVELOPES")
                            .strong()
                            .size(11.0)
                            .color(Color32::from_rgb(130, 225, 205)),
                    );

                    let r_log = ui
                        .selectable_label(cfg.log_time, RichText::new("Log").size(9.5))
                        .on_hover_text("Logarithmic time axis (expands fast attacks & decays)");
                    if r_log.clicked() {
                        cfg.log_time = true;
                    }
                    let r_lin = ui
                        .selectable_label(!cfg.log_time, RichText::new("Lin").size(9.5))
                        .on_hover_text("Linear time axis in seconds");
                    if r_lin.clicked() {
                        cfg.log_time = false;
                    }

                    let r_wtd = ui
                        .selectable_label(cfg.weighted_scale, RichText::new("Wtd").size(9.5))
                        .on_hover_text("Weight each envelope by effective Output Level & Scaling");
                    if r_wtd.clicked() {
                        cfg.weighted_scale = true;
                    }
                    let r_norm = ui
                        .selectable_label(!cfg.weighted_scale, RichText::new("Norm").size(9.5))
                        .on_hover_text("Normalize all operator envelopes to full 0..127 height");
                    if r_norm.clicked() {
                        cfg.weighted_scale = false;
                    }
                    #[cfg(test)]
                    {
                        out.row1_toggles = [r_log.rect, r_lin.rect, r_wtd.rect, r_norm.rect];
                    }

                    ui.label(
                        RichText::new("Hold")
                            .size(9.5)
                            .color(Color32::from_gray(190)),
                    );
                    ui.add(
                        egui::DragValue::new(&mut cfg.note_hold_s)
                            .range(0.25..=4.0)
                            .speed(0.02)
                            .fixed_decimals(2)
                            .suffix("s"),
                    );
                });

                ui.add_space(2.0);

                // ---- Row 2: 4 Clickable Operator Legend Chips + Archetype + Copy EG ----
                let mut legend_hovered_op: Option<u8> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for op in 0u8..4u8 {
                        let i = usize::from(op);
                        let tr = trajectories[i];
                        let is_car = active_algo.is_carrier(op + 1);
                        let is_active = op == active_op;
                        let is_dim = !tr.enabled || tr.output_level == 0;
                        let op_col = OP_COLORS[i];
                        let chip_col = if is_dim { COLOR_MUTED } else { op_col };
                        let suffix = if !tr.enabled {
                            " OFF"
                        } else if tr.output_level == 0 {
                            " 0"
                        } else {
                            ""
                        };
                        let lbl = format!("   OP{}{suffix}", op + 1);
                        let fill = if is_active {
                            color_with_alpha(chip_col, 0.30)
                        } else {
                            color_with_alpha(chip_col, if is_dim { 0.08 } else { 0.14 })
                        };
                        let stroke = if is_active {
                            Stroke::new(1.5, Color32::WHITE)
                        } else {
                            Stroke::new(
                                1.0,
                                color_with_alpha(chip_col, if is_dim { 0.35 } else { 0.72 }),
                            )
                        };
                        let txt_col = if is_dim {
                            color_with_alpha(COLOR_MUTED, 0.75)
                        } else {
                            Color32::from_gray(238)
                        };

                        let resp = ui
                            .add(
                                egui::Button::new(RichText::new(lbl).size(9.5).color(txt_col))
                                    .fill(fill)
                                    .stroke(stroke)
                                    .min_size(Vec2::new(48.0, 18.0)),
                            )
                            .on_hover_text(format!(
                                "Click to select OP {} [{}] for envelope editing (Eff Lv {}, {})",
                                op + 1,
                                if is_car { "Carrier" } else { "Modulator" },
                                tr.output_level,
                                if tr.enabled { "ON" } else { "OFF" }
                            ));
                        draw_op_shape_icon(
                            ui.painter(),
                            Pos2::new(resp.rect.left() + 8.5, resp.rect.center().y),
                            6.0,
                            is_car,
                            chip_col,
                        );
                        if resp.hovered() {
                            legend_hovered_op = Some(op);
                        }
                        if resp.clicked() && !is_active {
                            ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                            ctx.unlatch_context_bank();
                        }
                        #[cfg(test)]
                        {
                            out.op_chips[i] = resp.rect;
                        }
                    }

                    // Archetype quick-preset dropdown
                    let arch_combo = egui::ComboBox::from_id_salt("dx_eg_archetype_combo")
                        .selected_text(RichText::new("Archetype").size(9.5))
                        .width(70.0)
                        .show_ui(ui, |ui| {
                            for (arch_idx, &arch) in EgArchetype::ALL.iter().enumerate() {
                                let b = ui.button(arch.label());
                                #[cfg(test)]
                                if arch_idx == 0 {
                                    out.archetype_first_item = b.rect;
                                }
                                let _ = arch_idx;
                                if b.clicked() {
                                    let (rates, levels) = eg_archetype_params(arch);
                                    let mut batch = Vec::with_capacity(8);
                                    for s in 1u8..=4u8 {
                                        let i = usize::from(s - 1);
                                        batch.push((
                                            RefaceDxParamId::OpEgRate(active_op, s),
                                            rates[i],
                                        ));
                                        batch.push((
                                            RefaceDxParamId::OpEgLevel(active_op, s),
                                            levels[i],
                                        ));
                                        ctx.unlatch_param(
                                            device,
                                            &RefaceDxParamId::OpEgRate(active_op, s),
                                        );
                                    }
                                    ctx.push_cmd_forced_undo(RefaceDxCmd::SetParams(batch));
                                    ctx.set_status(format!(
                                        "Applied {} EG archetype to OP {}",
                                        arch.label(),
                                        active_op + 1
                                    ));
                                    ui.close();
                                }
                            }
                        });
                    #[cfg(test)]
                    {
                        out.archetype_btn = arch_combo.response.rect;
                    }
                    let _ = arch_combo;

                    // Copy EG -> target operators dropdown
                    let copy_combo = egui::ComboBox::from_id_salt("dx_copy_eg_combo")
                        .selected_text(RichText::new("Copy EG ->").size(9.5))
                        .width(72.0)
                        .show_ui(ui, |ui| {
                            for dst in 0u8..4u8 {
                                if dst != active_op {
                                    let b = ui.button(format!("OP {}", dst + 1));
                                    #[cfg(test)]
                                    if out.copy_eg_items[0] == Rect::NOTHING {
                                        out.copy_eg_items[0] = b.rect;
                                    }
                                    if b.clicked() {
                                        ctx.push_cmd_forced_undo(RefaceDxCmd::CopyEg {
                                            src: active_op,
                                            targets: vec![dst],
                                        });
                                        ctx.set_status(format!(
                                            "Copied OP {} EG -> OP {}",
                                            active_op + 1,
                                            dst + 1
                                        ));
                                        ui.close();
                                    }
                                }
                            }
                            ui.separator();
                            let b_mods = ui.button("All Modulators");
                            #[cfg(test)]
                            {
                                out.copy_eg_items[1] = b_mods.rect;
                            }
                            if b_mods.clicked() {
                                let targets: Vec<u8> = (0u8..4u8)
                                    .filter(|&o| o != active_op && !active_algo.is_carrier(o + 1))
                                    .collect();
                                if !targets.is_empty() {
                                    ctx.push_cmd_forced_undo(RefaceDxCmd::CopyEg {
                                        src: active_op,
                                        targets,
                                    });
                                    ctx.set_status(format!(
                                        "Copied OP {} EG -> All Modulators",
                                        active_op + 1
                                    ));
                                }
                                ui.close();
                            }
                            let b_cars = ui.button("All Carriers");
                            #[cfg(test)]
                            {
                                out.copy_eg_items[2] = b_cars.rect;
                            }
                            if b_cars.clicked() {
                                let targets: Vec<u8> = (0u8..4u8)
                                    .filter(|&o| o != active_op && active_algo.is_carrier(o + 1))
                                    .collect();
                                if !targets.is_empty() {
                                    ctx.push_cmd_forced_undo(RefaceDxCmd::CopyEg {
                                        src: active_op,
                                        targets,
                                    });
                                    ctx.set_status(format!(
                                        "Copied OP {} EG -> All Carriers",
                                        active_op + 1
                                    ));
                                }
                                ui.close();
                            }
                        });
                    #[cfg(test)]
                    {
                        out.copy_eg_btn = copy_combo.response.rect;
                    }
                    let _ = copy_combo;
                });

                out.hovered_op = legend_hovered_op;
                let focus_hover = legend_hovered_op.or(external_hovered_op);

                ui.add_space(3.0);

                // ---- Top Ruler Bar + Multi-Op Plot Canvas ----
                let ruler_h = 15.0f32;
                let plot_h = plot_height.clamp(120.0, 290.0);
                let (full_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, ruler_h + plot_h), Sense::hover());

                let ruler_rect = Rect::from_min_max(
                    full_rect.min,
                    Pos2::new(full_rect.right(), full_rect.top() + ruler_h),
                );
                let plot_outer = Rect::from_min_max(
                    Pos2::new(full_rect.left(), ruler_rect.bottom()),
                    full_rect.max,
                );
                let plot = Rect::from_min_max(
                    Pos2::new(plot_outer.left() + 26.0, plot_outer.top() + 8.0),
                    Pos2::new(plot_outer.right() - 10.0, plot_outer.bottom() - 8.0),
                );
                out.ruler_rect = ruler_rect;
                out.plot_rect = plot;

                let time_to_x = |t: f32| -> f32 {
                    let xn = time_to_axis_x(t, t_total, cfg.log_time);
                    plot.left() + xn * plot.width()
                };
                let x_to_time = |px: f32| -> f32 {
                    let xn = ((px - plot.left()) / plot.width().max(1.0)).clamp(0.0, 1.0);
                    axis_x_to_time(xn, t_total, cfg.log_time)
                };
                let level_to_y = |raw_lvl: f32, op_output_lvl: u8| -> f32 {
                    let norm = (raw_lvl / 127.0).clamp(0.0, 1.0);
                    let scaled = if cfg.weighted_scale {
                        norm * (f32::from(op_output_lvl.min(127)) / 127.0)
                    } else {
                        norm
                    };
                    plot.bottom() - scaled * plot.height()
                };

                // Register background interactions FIRST so breakpoint handles take priority on top
                let ruler_resp = ui.interact(
                    ruler_rect,
                    ui.scope_id().with("dx_env_ruler_scrub"),
                    Sense::click_and_drag(),
                );
                let bg_resp = ui.interact(
                    plot_outer,
                    ui.scope_id().with("dx_env_canvas_scrub"),
                    Sense::click_and_drag(),
                );

                // ---- Draggable Breakpoint Handles for active_op ----
                let active_traj = trajectories[usize::from(active_op)];
                let active_op_lvl = active_traj.output_level;
                let handle_stages: [(u8, f32, f32, f32, f32); 4] = [
                    (1, active_traj.t1, active_traj.l1, 0.0, active_traj.l4_init),
                    (
                        2,
                        active_traj.t2,
                        active_traj.l2,
                        active_traj.t1,
                        active_traj.l1,
                    ),
                    (
                        3,
                        active_traj.t3,
                        active_traj.l3,
                        active_traj.t2,
                        active_traj.l2,
                    ),
                    (
                        4,
                        active_traj.t_release_end,
                        active_traj.l4,
                        active_traj.t_release_start,
                        active_traj.l3,
                    ),
                ];

                let mut any_handle_dragged = false;
                let mut active_handle_states: [(Pos2, bool, bool); 4] =
                    [(Pos2::ZERO, false, false); 4];

                for (idx, &(stage, t_pt, l_pt, t_prev, prev_level)) in
                    handle_stages.iter().enumerate()
                {
                    let pt = Pos2::new(time_to_x(t_pt), level_to_y(l_pt, active_op_lvl));
                    let h_rect = Rect::from_center_size(pt, Vec2::splat(16.0));
                    out.handle_rects[idx] = h_rect;

                    let h_id = ui.scope_id().with(("dx_env_handle", active_op, stage));
                    let h_resp = ui.interact(h_rect, h_id, Sense::click_and_drag());

                    if h_resp.drag_started() {
                        cfg.drag_t_total_lock = Some(t_total);
                        ctx.begin_undo_gesture();
                    }
                    if h_resp.dragged() {
                        any_handle_dragged = true;
                        if let Some(pointer) = h_resp.interact_pointer_pos() {
                            let target_t = x_to_time(pointer.x);
                            let new_dt = (target_t - t_prev).max(0.0001);

                            let y_norm = ((plot.bottom() - pointer.y) / plot.height().max(1.0))
                                .clamp(0.0, 1.0);
                            let level_norm = if cfg.weighted_scale {
                                let op_scale = f32::from(active_op_lvl.min(127)) / 127.0;
                                if op_scale > 1e-3 {
                                    (y_norm / op_scale).clamp(0.0, 1.0)
                                } else {
                                    y_norm
                                }
                            } else {
                                y_norm
                            };
                            let new_level = (level_norm * 127.0).round().clamp(0.0, 127.0) as u8;
                            let new_rate =
                                segment_seconds_to_rate(new_dt, f32::from(new_level) - prev_level);

                            let rate_param = RefaceDxParamId::OpEgRate(active_op, stage);
                            let level_param = RefaceDxParamId::OpEgLevel(active_op, stage);

                            let mut batch = Vec::new();
                            if new_rate != st.param(rate_param) {
                                batch.push((rate_param, new_rate));
                                ctx.unlatch_param(device, &rate_param);
                            }
                            if new_level != st.param(level_param) {
                                batch.push((level_param, new_level));
                                ctx.unlatch_param(device, &level_param);
                            }
                            if !batch.is_empty() {
                                ctx.push_cmd(RefaceDxCmd::SetParams(batch));
                            }
                        }
                    }
                    if h_resp.drag_stopped() {
                        ctx.end_undo_gesture();
                    }

                    let cur_r = st.param(RefaceDxParamId::OpEgRate(active_op, stage));
                    let cur_l = st.param(RefaceDxParamId::OpEgLevel(active_op, stage));
                    let seg_s = rate_to_segment_seconds(cur_r, f32::from(cur_l) - prev_level);
                    let tip = format!(
                        "R{stage}: {cur_r} ({}), L{stage}: {cur_l}",
                        format_time_short(seg_s)
                    );
                    h_resp.clone().on_hover_text(tip);

                    active_handle_states[idx] = (pt, h_resp.hovered(), h_resp.dragged());
                }

                if cfg.drag_t_total_lock.is_some() && !any_handle_dragged {
                    cfg.drag_t_total_lock = None;
                    ctx.end_undo_gesture();
                }

                // Update Time Scrubber when dragging/clicking top ruler or empty canvas space
                let scrub_active = (ruler_resp.dragged() || ruler_resp.clicked())
                    || (!any_handle_dragged && (bg_resp.dragged() || bg_resp.clicked()));
                if scrub_active {
                    let pointer = ruler_resp
                        .interact_pointer_pos()
                        .or_else(|| bg_resp.interact_pointer_pos());
                    if let Some(pos) = pointer {
                        *scrubber_time_s = x_to_time(pos.x);
                    }
                }

                // ---- Paint Background, Ruler & Grid ----
                let painter = ui.painter_at(full_rect);
                painter.rect_filled(
                    full_rect,
                    CornerRadius::same(5),
                    Color32::from_rgb(13, 16, 21),
                );
                painter.rect_filled(
                    ruler_rect,
                    CornerRadius {
                        nw: 5,
                        ne: 5,
                        sw: 0,
                        se: 0,
                    },
                    Color32::from_rgb(19, 23, 30),
                );
                painter.line_segment(
                    [
                        Pos2::new(full_rect.left(), ruler_rect.bottom()),
                        Pos2::new(full_rect.right(), ruler_rect.bottom()),
                    ],
                    Stroke::new(1.0, Color32::from_rgb(48, 58, 72)),
                );
                painter.rect_stroke(
                    full_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0, Color32::from_rgb(48, 58, 72)),
                    egui::StrokeKind::Inside,
                );

                // Horizontal amplitude grid lines + Y-axis labels
                for frac in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
                    let y = plot.bottom() - frac * plot.height();
                    painter.line_segment(
                        [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                        Stroke::new(
                            if frac == 0.0 { 1.0 } else { 0.6 },
                            Color32::from_rgba_unmultiplied(
                                120,
                                140,
                                165,
                                if frac == 0.0 { 65 } else { 32 },
                            ),
                        ),
                    );
                    let lbl = format!("{}", (frac * 127.0).round() as u8);
                    painter.text(
                        Pos2::new(plot.left() - 4.0, y),
                        egui::Align2::RIGHT_CENTER,
                        lbl,
                        egui::FontId::monospace(8.5),
                        Color32::from_gray(125),
                    );
                }

                // Vertical time ticks in ms/s
                let candidate_ticks: &[f32] = &[
                    0.0, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0,
                ];
                let mut last_tick_x = f32::NEG_INFINITY;
                for &tick_s in candidate_ticks {
                    if tick_s > t_total + 1e-4 {
                        break;
                    }
                    let tx = time_to_x(tick_s);
                    if tx - last_tick_x < 38.0 || tx > ruler_rect.right() - 28.0 {
                        continue;
                    }
                    last_tick_x = tx;
                    painter.line_segment(
                        [Pos2::new(tx, plot.top()), Pos2::new(tx, plot.bottom())],
                        Stroke::new(0.6, Color32::from_rgba_unmultiplied(120, 140, 165, 30)),
                    );
                    painter.line_segment(
                        [
                            Pos2::new(tx, ruler_rect.bottom() - 4.0),
                            Pos2::new(tx, ruler_rect.bottom()),
                        ],
                        Stroke::new(1.0, Color32::from_gray(110)),
                    );
                    let lbl = if tick_s == 0.0 {
                        "0".to_string()
                    } else {
                        format_time_short(tick_s)
                    };
                    painter.text(
                        Pos2::new(tx + 2.0, ruler_rect.top() + 2.0),
                        egui::Align2::LEFT_TOP,
                        lbl,
                        egui::FontId::monospace(8.5),
                        Color32::from_gray(155),
                    );
                }

                // Vertical dashed "Note Off" line at note_hold_s
                let hold_x = time_to_x(cfg.note_hold_s);
                draw_dashed_polyline(
                    &painter,
                    &[
                        Pos2::new(hold_x, plot.top()),
                        Pos2::new(hold_x, plot.bottom()),
                    ],
                    Stroke::new(1.1, Color32::from_rgba_unmultiplied(245, 200, 95, 150)),
                    4.0,
                    3.0,
                );
                let (note_off_x, note_off_align) = if hold_x - plot.left() < 55.0 {
                    (
                        (hold_x + 5.0).min(plot.right() - 4.0),
                        egui::Align2::LEFT_TOP,
                    )
                } else {
                    (hold_x - 5.0, egui::Align2::RIGHT_TOP)
                };
                painter.text(
                    Pos2::new(note_off_x, plot.top() + 2.0),
                    note_off_align,
                    "Note Off",
                    egui::FontId::monospace(8.5),
                    Color32::from_rgba_unmultiplied(245, 205, 110, 195),
                );

                // Non-zero L4 Baseline rest indicator for active_op
                if active_traj.l4 >= 1.0 {
                    let l4_y = level_to_y(active_traj.l4, active_op_lvl);
                    let l4_col = color_with_alpha(OP_COLORS[usize::from(active_op)], 0.55);
                    draw_dashed_polyline(
                        &painter,
                        &[Pos2::new(plot.left(), l4_y), Pos2::new(plot.right(), l4_y)],
                        Stroke::new(1.0, l4_col),
                        3.0,
                        4.0,
                    );
                    painter.text(
                        Pos2::new(plot.right() - 4.0, (l4_y - 2.0).max(plot.top() + 10.0)),
                        egui::Align2::RIGHT_BOTTOM,
                        format!("L4: {}", active_traj.l4.round() as u8),
                        egui::FontId::monospace(8.5),
                        color_with_alpha(OP_COLORS[usize::from(active_op)], 0.90),
                    );
                }

                // Helpful inline cue when Weighted mode hides a zero-level active operator on baseline
                if cfg.weighted_scale && active_op_lvl == 0 {
                    painter.text(
                        Pos2::new(plot.left() + 6.0, plot.top() + 3.0),
                        egui::Align2::LEFT_TOP,
                        format!(
                            "OP {} Eff Lv=0 — raise Level or switch to Norm",
                            active_op + 1
                        ),
                        egui::FontId::monospace(8.5),
                        color_with_alpha(COLOR_MUTED, 0.85),
                    );
                }

                // Optional A/B Diff Ghost curve for active_op
                if let Some(other_st) = diff_other {
                    let other_tr = OpEnvTrajectory::from_state_scaled(
                        other_st,
                        active_op,
                        cfg.note_hold_s,
                        ref_note,
                        ref_vel,
                    );
                    let mut g_pts: Vec<Pos2> = other_tr
                        .points()
                        .iter()
                        .map(|&(t, l)| {
                            Pos2::new(time_to_x(t), level_to_y(l, other_tr.output_level))
                        })
                        .collect();
                    if let Some(&last) = g_pts.last() {
                        if last.x < plot.right() {
                            g_pts.push(Pos2::new(plot.right(), last.y));
                        }
                    }
                    draw_dashed_polyline(
                        &painter,
                        &g_pts,
                        Stroke::new(
                            1.3,
                            color_with_alpha(OP_COLORS[usize::from(active_op)], 0.45),
                        ),
                        2.5,
                        3.5,
                    );
                }

                // ---- Plot All 4 Operator Curves (non-active first, active on top) ----
                let mut draw_order: Vec<u8> = (0u8..4u8).filter(|&op| op != active_op).collect();
                draw_order.push(active_op);

                for op in draw_order {
                    let i = usize::from(op);
                    let tr = trajectories[i];
                    let is_car = active_algo.is_carrier(op + 1);
                    let is_active = op == active_op;
                    let is_hovered = focus_hover == Some(op);

                    let raw_pts = tr.points();
                    let mut screen_pts: Vec<Pos2> = raw_pts
                        .iter()
                        .map(|&(t, l)| Pos2::new(time_to_x(t), level_to_y(l, tr.output_level)))
                        .collect();
                    if let Some(&last) = screen_pts.last() {
                        if last.x < plot.right() {
                            screen_pts.push(Pos2::new(plot.right(), last.y));
                        }
                    }

                    if !tr.enabled {
                        let alpha = if is_active || is_hovered { 0.55 } else { 0.30 };
                        draw_dashed_polyline(
                            &painter,
                            &screen_pts,
                            Stroke::new(1.2, color_with_alpha(COLOR_MUTED, alpha)),
                            2.0,
                            4.0,
                        );
                        continue;
                    }

                    let op_col = OP_COLORS[i];
                    let base_col = if tr.output_level == 0 {
                        COLOR_MUTED
                    } else {
                        op_col
                    };
                    let alpha = if is_active {
                        1.0
                    } else if is_hovered {
                        0.90
                    } else {
                        0.45
                    };
                    let col = color_with_alpha(base_col, alpha);

                    if is_car {
                        if is_active && tr.output_level > 0 {
                            let fill_col = color_with_alpha(op_col, 0.14);
                            for win in screen_pts.windows(2) {
                                let p0 = win[0];
                                let p1 = win[1];
                                if (p1.x - p0.x).abs() > 0.25 {
                                    painter.add(Shape::convex_polygon(
                                        vec![
                                            p0,
                                            p1,
                                            Pos2::new(p1.x, plot.bottom()),
                                            Pos2::new(p0.x, plot.bottom()),
                                        ],
                                        fill_col,
                                        Stroke::NONE,
                                    ));
                                }
                            }
                        }
                        let width = if is_active { 2.2 } else { 1.5 };
                        painter.add(Shape::line(screen_pts, Stroke::new(width, col)));
                    } else {
                        let width = if is_active { 2.0 } else { 1.3 };
                        draw_dashed_polyline(
                            &painter,
                            &screen_pts,
                            Stroke::new(width, col),
                            6.0,
                            3.5,
                        );
                    }
                }

                // ---- Paint Draggable Handles for active_op ----
                let active_col = if !active_traj.enabled {
                    COLOR_MUTED
                } else {
                    OP_COLORS[usize::from(active_op)]
                };

                for (idx, &(pt, hovered, dragged)) in active_handle_states.iter().enumerate() {
                    let r = if dragged {
                        6.5
                    } else if hovered {
                        5.8
                    } else {
                        4.5
                    };
                    painter.circle(
                        pt,
                        r,
                        active_col,
                        Stroke::new(if dragged || hovered { 2.0 } else { 1.4 }, Color32::WHITE),
                    );
                    if hovered || dragged {
                        let stage = (idx + 1) as u8;
                        let cur_r = st.param(RefaceDxParamId::OpEgRate(active_op, stage));
                        let cur_l = st.param(RefaceDxParamId::OpEgLevel(active_op, stage));
                        let prev_l = handle_stages[idx].4;
                        let seg_s = rate_to_segment_seconds(cur_r, f32::from(cur_l) - prev_l);
                        let badge = format!(
                            "R{stage}:{cur_r} ({}) L{stage}:{cur_l}",
                            format_time_short(seg_s)
                        );
                        let label_pos = Pos2::new(
                            pt.x.clamp(plot.left() + 68.0, plot.right() - 68.0),
                            (pt.y - 14.0).max(plot.top() + 8.0),
                        );
                        let galley = painter.layout_no_wrap(
                            badge,
                            egui::FontId::monospace(9.0),
                            Color32::WHITE,
                        );
                        let bg_rect =
                            Rect::from_center_size(label_pos, galley.size() + Vec2::new(8.0, 4.0));
                        painter.rect_filled(
                            bg_rect,
                            CornerRadius::same(3),
                            Color32::from_rgba_unmultiplied(18, 22, 30, 235),
                        );
                        painter.rect_stroke(
                            bg_rect,
                            CornerRadius::same(3),
                            Stroke::new(1.0, active_col),
                            egui::StrokeKind::Inside,
                        );
                        painter.galley(bg_rect.min + Vec2::new(4.0, 2.0), galley, Color32::WHITE);
                    }
                }

                // ---- Paint Parked Time Scrubber + Optional Live Auto-Scrub Cursor ----
                let scrub_t = *scrubber_time_s;
                let scrub_x = time_to_x(scrub_t);
                draw_scrubber_cursor(&painter, scrub_x, ruler_rect.bottom(), plot.bottom());

                let eval_t = live_scrub_time_s.unwrap_or(scrub_t);
                if let Some(live_t) = live_scrub_time_s {
                    let lx = time_to_x(live_t.clamp(0.0, t_total));
                    painter.line_segment(
                        [
                            Pos2::new(lx, ruler_rect.bottom()),
                            Pos2::new(lx, plot.bottom()),
                        ],
                        Stroke::new(1.6, Color32::from_rgb(95, 240, 195)),
                    );
                }

                let evals =
                    evaluate_dx_envelopes_scaled(&st, cfg.note_hold_s, eval_t, ref_note, ref_vel);
                let dot_x = time_to_x(eval_t.clamp(0.0, t_total));

                for (op_idx, ev) in evals.iter().enumerate() {
                    let tr = trajectories[op_idx];
                    let dot_y = level_to_y(ev.raw_level, tr.output_level);
                    let dot_col = if !tr.enabled || tr.output_level == 0 {
                        COLOR_MUTED
                    } else {
                        OP_COLORS[op_idx]
                    };
                    let r = if op_idx == usize::from(active_op) {
                        4.0
                    } else {
                        3.0
                    };
                    painter.circle(
                        Pos2::new(dot_x, dot_y),
                        r,
                        dot_col,
                        Stroke::new(1.2, Color32::from_rgb(13, 16, 21)),
                    );
                }

                ui.add_space(4.0);

                // ---- Compact Scrubber Readout Strip ----
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let t_label = if live_scrub_time_s.is_some() {
                        format!("LIVE {}", format_time_short(eval_t))
                    } else {
                        format!("t = {}", format_time_short(eval_t))
                    };
                    ui.label(
                        RichText::new(t_label)
                            .monospace()
                            .strong()
                            .size(10.0)
                            .color(if live_scrub_time_s.is_some() {
                                Color32::from_rgb(95, 240, 195)
                            } else {
                                Color32::from_gray(235)
                            }),
                    );
                    for (op_idx, ev) in evals.iter().enumerate() {
                        ui.label(
                            RichText::new("|")
                                .monospace()
                                .size(9.5)
                                .color(Color32::from_gray(80)),
                        );
                        let tr = trajectories[op_idx];
                        let is_active = op_idx == usize::from(active_op);
                        let val_disp = if cfg.weighted_scale {
                            (ev.weighted_amp * 127.0).round() as u8
                        } else if tr.enabled {
                            ev.raw_level.round() as u8
                        } else {
                            0
                        };
                        let col = if !tr.enabled || tr.output_level == 0 {
                            COLOR_MUTED
                        } else {
                            OP_COLORS[op_idx]
                        };
                        let txt = format!("OP{}: {val_disp}", op_idx + 1);
                        let mut rt = RichText::new(txt).monospace().size(10.0).color(col);
                        if is_active {
                            rt = rt.strong();
                        }
                        ui.label(rt).on_hover_text(format!(
                            "OP {} stage: {} | raw EG: {:.0} | weighted: {:.0}%",
                            op_idx + 1,
                            ev.stage.short_label(),
                            ev.raw_level,
                            ev.weighted_amp * 100.0
                        ));
                    }
                });
            });
        });

    out.card_rect = frame_resp.response.rect;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use midi_host_core::{HostPersistedState, MidiLearnEngine};

    #[allow(clippy::too_many_arguments)]
    fn run_env_frame(
        egui_ctx: &egui::Context,
        dev: &RefaceDx,
        persisted: &mut HostPersistedState<RefaceDx>,
        learn: &mut MidiLearnEngine<RefaceDxParamId>,
        cfg: &mut DxEnvPlotConfig,
        scrubber: &mut f32,
        live_scrub: Option<f32>,
        diff_other: Option<&RefaceDxState>,
        external_hovered: Option<u8>,
        events: Vec<egui::Event>,
        time: f64,
    ) -> (EnvPlotOutput, Vec<RefaceDxCmd>) {
        let mut status = String::new();
        let mut out_res = EnvPlotOutput::default();
        let mut cmds = Vec::new();
        let vp = Vec2::new(520.0, 420.0);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut out = egui_ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let mut hctx = HostUiContext::new(persisted, learn, 0, &mut status);
                out_res = render_overlaid_envelope_plot(
                    ui,
                    dev,
                    &mut hctx,
                    cfg,
                    scrubber,
                    live_scrub,
                    57,
                    100,
                    external_hovered,
                    diff_other,
                    480.0,
                    200.0,
                );
                cmds = hctx.pending_cmds;
            });
        });
        out.textures_delta.clear();
        (out_res, cmds)
    }

    fn click_events(pos: Pos2) -> [Vec<egui::Event>; 2] {
        [
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
    }

    #[test]
    fn env_plot_covers_l4_zero_cue_diff_live_scrub_handles_and_header_actions() {
        let dev = RefaceDx::new();
        let mut st = RefaceDxState::default();
        st.set_param(RefaceDxParamId::Algorithm, 3); // OP1 carrier, OP2..4 mods
        st.set_param(RefaceDxParamId::OpEgLevel(0, 4), 32); // Non-zero L4 baseline
        st.set_param(RefaceDxParamId::OpEnabled(1), 0); // Disabled modulator
        st.set_param(RefaceDxParamId::OpLevel(2), 0); // Zero-level modulator
        st.set_param(RefaceDxParamId::OpLevel(3), 90);

        let mut other = RefaceDxState::default();
        other.set_param(RefaceDxParamId::OpEgRate(0, 1), 60);
        other.set_param(RefaceDxParamId::OpEgLevel(0, 4), 10);

        let mut persisted = HostPersistedState::for_device(&dev, st);
        let mut learn = MidiLearnEngine::default();
        let mut cfg = DxEnvPlotConfig {
            note_hold_s: 0.25, // Near left edge Note Off branch
            ..Default::default()
        };
        let mut scrub = 0.30f32;
        let egui_ctx = egui::Context::default();

        // 1. Paint with non-zero L4, disabled OP2, live scrub, diff ghost, external hover, left-edge Note Off
        let (out1, _) = run_env_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut cfg,
            &mut scrub,
            Some(0.20),
            Some(&other),
            Some(2),
            vec![],
            0.0,
        );
        assert!(out1.card_rect.is_positive());

        // 2. Active OP weighted_scale=true with OpLevel(0)=0 inline cue + disabled active op
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpLevel(0), 0);
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpEnabled(0), 0);
        let _ = run_env_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut cfg,
            &mut scrub,
            None,
            None,
            None,
            vec![],
            0.05,
        );

        // 3. Re-enable OP1, switch to Lin + Norm, hover handle 0, then drag handle 0 unweighted
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpEnabled(0), 1);
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpLevel(0), 115);
        cfg.log_time = false;
        cfg.weighted_scale = false;
        cfg.note_hold_s = 1.5;

        let (out_lin, _) = run_env_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut cfg,
            &mut scrub,
            None,
            None,
            None,
            vec![egui::Event::PointerMoved(out1.handle_rects[0].center())],
            0.10,
        );
        let h0 = out_lin.handle_rects[0].center();
        let h0_dst = Pos2::new(h0.x + 28.0, h0.y + 30.0);
        let mut all_cmds = Vec::new();
        for (i, evs) in [
            vec![
                egui::Event::PointerMoved(h0),
                egui::Event::PointerButton {
                    pos: h0,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerMoved(h0_dst)],
            vec![egui::Event::PointerButton {
                pos: h0_dst,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, c) = run_env_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut cfg,
                &mut scrub,
                None,
                None,
                None,
                evs,
                0.15 + i as f64 * 0.03,
            );
            all_cmds.extend(c);
        }
        assert!(all_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::SetParams(_))));

        // 4. Click plot background to move scrubber
        let bg_click = Pos2::new(
            out_lin.plot_rect.right() - 25.0,
            out_lin.plot_rect.center().y,
        );
        let before_bg = scrub;
        for (i, evs) in click_events(bg_click).into_iter().enumerate() {
            let _ = run_env_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut cfg,
                &mut scrub,
                None,
                None,
                None,
                evs,
                0.30 + i as f64 * 0.02,
            );
        }
        assert!((scrub - before_bg).abs() > 0.05);

        // 5. Click OP2 legend chip directly via recorded rect
        let op2_chip = out_lin.op_chips[1].center();
        let mut chip_cmds = Vec::new();
        for (i, evs) in click_events(op2_chip).into_iter().enumerate() {
            let (_, c) = run_env_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut cfg,
                &mut scrub,
                None,
                None,
                None,
                evs,
                0.40 + i as f64 * 0.02,
            );
            chip_cmds.extend(c);
        }
        assert!(chip_cmds.contains(&RefaceDxCmd::SelectActiveOp(1)));

        // 6. Click Row 1 toggle buttons (Log / Lin / Wtd / Norm) via recorded rects
        for (idx, pos) in [
            out_lin.row1_toggles[0].center(),
            out_lin.row1_toggles[1].center(),
            out_lin.row1_toggles[2].center(),
            out_lin.row1_toggles[3].center(),
        ]
        .into_iter()
        .enumerate()
        {
            for (k, evs) in click_events(pos).into_iter().enumerate() {
                let _ = run_env_frame(
                    &egui_ctx,
                    &dev,
                    &mut persisted,
                    &mut learn,
                    &mut cfg,
                    &mut scrub,
                    None,
                    None,
                    None,
                    evs,
                    0.46 + (idx * 2 + k) as f64 * 0.015,
                );
            }
        }
        assert!(!cfg.log_time);
        assert!(!cfg.weighted_scale);

        // 7. Open Archetype dropdown & click Pluck, then test Copy EG -> OP, All Modulators, All Carriers (Algo 8)
        let arch_pos = out_lin.archetype_btn.center();
        let mut open_arch = out_lin;
        for (i, evs) in click_events(arch_pos)
            .into_iter()
            .chain(std::iter::once(vec![]))
            .enumerate()
        {
            (open_arch, _) = run_env_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut cfg,
                &mut scrub,
                None,
                None,
                None,
                evs,
                0.60 + i as f64 * 0.02,
            );
        }
        let arch_item = open_arch.archetype_first_item.center();
        let mut arch_cmds = Vec::new();
        for (i, evs) in click_events(arch_item).into_iter().enumerate() {
            let (_, c) = run_env_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut cfg,
                &mut scrub,
                None,
                None,
                None,
                evs,
                0.68 + i as f64 * 0.02,
            );
            arch_cmds.extend(c);
        }
        assert!(arch_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::SetParams(v) if v.len() == 8)));

        // Copy EG -> (1) specific OP, (2) All Modulators, (3) All Carriers on multi-carrier Algo 8
        persisted
            .device_state
            .set_param(RefaceDxParamId::Algorithm, 7);
        for (item_idx, expected_targets) in [(0usize, 1usize), (1, 2), (2, 1)] {
            let mut opened = out_lin;
            for (i, evs) in click_events(out_lin.copy_eg_btn.center())
                .into_iter()
                .chain(std::iter::once(vec![]))
                .enumerate()
            {
                (opened, _) = run_env_frame(
                    &egui_ctx,
                    &dev,
                    &mut persisted,
                    &mut learn,
                    &mut cfg,
                    &mut scrub,
                    None,
                    None,
                    None,
                    evs,
                    0.75 + item_idx as f64 * 0.08 + i as f64 * 0.015,
                );
            }
            let item_pos = opened.copy_eg_items[item_idx].center();
            let mut copy_cmds = Vec::new();
            for (i, evs) in click_events(item_pos).into_iter().enumerate() {
                let (_, c) = run_env_frame(
                    &egui_ctx,
                    &dev,
                    &mut persisted,
                    &mut learn,
                    &mut cfg,
                    &mut scrub,
                    None,
                    None,
                    None,
                    evs,
                    0.79 + item_idx as f64 * 0.08 + i as f64 * 0.015,
                );
                copy_cmds.extend(c);
            }
            assert!(
                copy_cmds.iter().any(|c| matches!(
                    c,
                    RefaceDxCmd::CopyEg { targets, .. } if targets.len() == expected_targets
                )),
                "expected CopyEg item {item_idx} with {expected_targets} target(s), got {copy_cmds:?}"
            );
        }
    }
}
