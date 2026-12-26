//! Overlaid 4-Operator Rate-to-Time Envelope Plot with draggable breakpoint handles
//! and interactive Time Scrubber for the Yamaha Reface DX.

use egui::{
    Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use midi_host_ui::HostUiContext;

use crate::data::dx_algorithms;
use crate::dx::{RefaceDx, RefaceDxCmd, RefaceDxParamId};
use crate::dx_viz::{
    axis_x_to_time, evaluate_dx_envelopes_at, format_time_short, rate_to_segment_seconds,
    segment_seconds_to_rate, time_to_axis_x, OpEnvTrajectory,
};
use crate::ui::dx_algo_graph::{color_with_alpha, COLOR_CARRIER, COLOR_MODULATOR, COLOR_MUTED};
use crate::viz_common::{draw_dashed_polyline, draw_scrubber_cursor};

/// Persistent UI configuration for the Overlaid 4-Op Envelope Plot.
#[derive(Clone, Debug)]
pub struct DxEnvPlotConfig {
    /// `true` = logarithmic time axis (`ln(1 + t/k)`), `false` = linear time axis.
    pub log_time: bool,
    /// `true` = curves weighted by operator `Output Level / 127`, `false` = normalized `0..127`.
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
}

impl Default for EnvPlotOutput {
    fn default() -> Self {
        Self {
            card_rect: Rect::NOTHING,
            plot_rect: Rect::NOTHING,
            ruler_rect: Rect::NOTHING,
            handle_rects: [Rect::NOTHING; 4],
            hovered_op: None,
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
    external_hovered_op: Option<u8>,
    card_width: f32,
) -> EnvPlotOutput {
    let st = ctx.device_state().clone();
    let algos = dx_algorithms();
    let active_algo = &algos.algorithms[usize::from(st.algorithm().min(11))];
    let active_op = st.active_op.min(3);
    cfg.note_hold_s = cfg.note_hold_s.clamp(0.25, 4.0);

    let trajectories = std::array::from_fn::<OpEnvTrajectory, 4, _>(|i| {
        OpEnvTrajectory::from_state(&st, i as u8, cfg.note_hold_s)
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
    let inner_w = (card_width - 20.0).max(260.0);

    let frame_resp = Frame::new()
        .fill(Color32::from_rgb(20, 24, 30))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgb(80, 170, 160).gamma_multiply(0.75),
        ))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                // ---- Row 1: Title & Axis / Scaling / Hold Controls ----
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(
                        RichText::new("4-OP ENVELOPES")
                            .strong()
                            .size(11.5)
                            .color(Color32::from_rgb(130, 225, 205)),
                    );

                    ui.separator();

                    if ui
                        .selectable_label(cfg.log_time, RichText::new("Log").size(10.0))
                        .on_hover_text("Logarithmic time axis (expands fast attacks & decays)")
                        .clicked()
                    {
                        cfg.log_time = true;
                    }
                    if ui
                        .selectable_label(!cfg.log_time, RichText::new("Linear").size(10.0))
                        .on_hover_text("Linear time axis in seconds")
                        .clicked()
                    {
                        cfg.log_time = false;
                    }

                    ui.separator();

                    if ui
                        .selectable_label(cfg.weighted_scale, RichText::new("Weighted").size(10.0))
                        .on_hover_text("Scale each operator envelope by Output Level / 127")
                        .clicked()
                    {
                        cfg.weighted_scale = true;
                    }
                    if ui
                        .selectable_label(!cfg.weighted_scale, RichText::new("Norm").size(10.0))
                        .on_hover_text("Normalize all operator envelopes to full 0..127 height")
                        .clicked()
                    {
                        cfg.weighted_scale = false;
                    }

                    ui.separator();

                    ui.label(
                        RichText::new("Hold:")
                            .size(10.0)
                            .color(Color32::from_gray(195)),
                    );
                    ui.add(
                        egui::DragValue::new(&mut cfg.note_hold_s)
                            .range(0.25..=4.0)
                            .speed(0.02)
                            .fixed_decimals(2)
                            .suffix(" s"),
                    )
                    .on_hover_text(
                        "Simulated Note Hold duration before Key-Off release (0.25..4.0 s)",
                    );
                });

                ui.add_space(3.0);

                // ---- Row 2: 4 Clickable Operator Legend Chips ----
                let mut legend_hovered_op: Option<u8> = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for op in 0u8..4u8 {
                        let i = usize::from(op);
                        let tr = trajectories[i];
                        let is_car = active_algo.is_carrier(op + 1);
                        let is_active = op == active_op;
                        let is_dim = !tr.enabled || tr.output_level == 0;
                        let role_col = if is_car {
                            COLOR_CARRIER
                        } else {
                            COLOR_MODULATOR
                        };
                        let chip_col = if is_dim { COLOR_MUTED } else { role_col };
                        let role_tag = if is_car { "C" } else { "M" };
                        let suffix = if !tr.enabled {
                            " OFF"
                        } else if tr.output_level == 0 {
                            " 0"
                        } else {
                            ""
                        };
                        let lbl = format!("OP {} [{role_tag}]{suffix}", op + 1);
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
                                color_with_alpha(chip_col, if is_dim { 0.35 } else { 0.70 }),
                            )
                        };
                        let txt_col = if is_dim {
                            color_with_alpha(COLOR_MUTED, 0.75)
                        } else {
                            Color32::from_gray(238)
                        };

                        let resp = ui
                            .add(
                                egui::Button::new(RichText::new(lbl).size(10.0).color(txt_col))
                                    .fill(fill)
                                    .stroke(stroke)
                                    .min_size(Vec2::new(64.0, 19.0)),
                            )
                            .on_hover_text(format!(
                                "Click to select OP {} for envelope handle editing (Lv {}, {})",
                                op + 1,
                                tr.output_level,
                                if tr.enabled { "ON" } else { "OFF" }
                            ));
                        if resp.hovered() {
                            legend_hovered_op = Some(op);
                        }
                        if resp.clicked() && !is_active {
                            ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                            ctx.unlatch_context_bank();
                        }
                    }
                });

                out.hovered_op = legend_hovered_op;
                let focus_hover = legend_hovered_op.or(external_hovered_op);

                ui.add_space(4.0);

                // ---- Top Ruler Bar + Multi-Op Plot Canvas ----
                let ruler_h = 16.0f32;
                let plot_h = 218.0f32;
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
                    Pos2::new(plot_outer.left() + 28.0, plot_outer.top() + 8.0),
                    Pos2::new(plot_outer.right() - 10.0, plot_outer.bottom() - 10.0),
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

                            if new_rate != st.param(rate_param) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: rate_param,
                                    value: new_rate,
                                });
                                ctx.unlatch_param(device, &rate_param);
                            }
                            if new_level != st.param(level_param) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: level_param,
                                    value: new_level,
                                });
                                ctx.unlatch_param(device, &level_param);
                            }
                        }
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

                if !any_handle_dragged {
                    cfg.drag_t_total_lock = None;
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

                // Helpful inline cue when Weighted mode hides a zero-level active operator on baseline
                if cfg.weighted_scale && active_op_lvl == 0 {
                    painter.text(
                        Pos2::new(plot.left() + 6.0, plot.top() + 3.0),
                        egui::Align2::LEFT_TOP,
                        format!("OP {} Lv=0 — raise Level or switch to Norm", active_op + 1),
                        egui::FontId::monospace(8.5),
                        color_with_alpha(COLOR_MUTED, 0.85),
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
                    // Extend final L4 level horizontally to right edge of plot
                    if let Some(&last) = screen_pts.last() {
                        if last.x < plot.right() {
                            screen_pts.push(Pos2::new(plot.right(), last.y));
                        }
                    }

                    if !tr.enabled {
                        // Disabled operator: faint dotted muted gray curve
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

                    let role_col = if is_car {
                        COLOR_CARRIER
                    } else {
                        COLOR_MODULATOR
                    };
                    let base_col = if tr.output_level == 0 {
                        COLOR_MUTED
                    } else {
                        role_col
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
                        // Subtle low-alpha fill underneath the active carrier
                        if is_active && tr.output_level > 0 {
                            let fill_col = color_with_alpha(COLOR_CARRIER, 0.14);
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
                        // Modulators: dashed stroke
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
                let active_is_car = active_algo.is_carrier(active_op + 1);
                let active_col = if !active_traj.enabled {
                    COLOR_MUTED
                } else if active_is_car {
                    COLOR_CARRIER
                } else {
                    COLOR_MODULATOR
                };

                for (idx, &(pt, hovered, dragged)) in active_handle_states.iter().enumerate() {
                    let r = if dragged {
                        6.8
                    } else if hovered {
                        6.0
                    } else {
                        4.8
                    };
                    painter.circle(
                        pt,
                        r,
                        active_col,
                        Stroke::new(if dragged || hovered { 2.0 } else { 1.5 }, Color32::WHITE),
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

                // ---- Paint Vertical Time Scrubber + 4 Intersection Dots ----
                let scrub_t = *scrubber_time_s;
                let scrub_x = time_to_x(scrub_t);
                let evals = evaluate_dx_envelopes_at(&st, cfg.note_hold_s, scrub_t);

                // Vertical cursor line + thumb triangle in top ruler
                draw_scrubber_cursor(&painter, scrub_x, ruler_rect.bottom(), plot.bottom());

                // Intersection dots for all 4 operators
                for (op_idx, ev) in evals.iter().enumerate() {
                    let tr = trajectories[op_idx];
                    let is_car = active_algo.is_carrier((op_idx + 1) as u8);
                    let dot_y = level_to_y(ev.raw_level, tr.output_level);
                    let dot_col = if !tr.enabled || tr.output_level == 0 {
                        COLOR_MUTED
                    } else if is_car {
                        COLOR_CARRIER
                    } else {
                        COLOR_MODULATOR
                    };
                    let r = if op_idx == usize::from(active_op) {
                        4.2
                    } else {
                        3.2
                    };
                    painter.circle(
                        Pos2::new(scrub_x, dot_y),
                        r,
                        dot_col,
                        Stroke::new(1.2, Color32::from_rgb(13, 16, 21)),
                    );
                }

                ui.add_space(5.0);

                // ---- Compact Scrubber Readout Strip ----
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(
                        RichText::new(format!("t = {}", format_time_short(scrub_t)))
                            .monospace()
                            .strong()
                            .size(10.5)
                            .color(Color32::from_gray(235)),
                    );
                    for (op_idx, ev) in evals.iter().enumerate() {
                        ui.label(
                            RichText::new("|")
                                .monospace()
                                .size(10.0)
                                .color(Color32::from_gray(80)),
                        );
                        let tr = trajectories[op_idx];
                        let is_car = active_algo.is_carrier((op_idx + 1) as u8);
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
                        } else if is_car {
                            COLOR_CARRIER
                        } else {
                            COLOR_MODULATOR
                        };
                        let txt = format!("OP{}: {val_disp}", op_idx + 1);
                        let mut rt = RichText::new(txt).monospace().size(10.5).color(col);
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
