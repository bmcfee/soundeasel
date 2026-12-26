//! Annotated interactive FM Algorithm Graph and compact 12-algorithm thumbnail strip
//! for the Yamaha Reface DX.

use egui::{
    Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use midi_host_core::BindingBadge;
use midi_host_ui::HostUiContext;

use crate::data::{dx_algorithms, DxAlgorithm};
use crate::dx::{RefaceDx, RefaceDxCmd, RefaceDxParamId};
use crate::dx_viz::{format_op_freq_compact, sample_feedback_cycle};
use crate::viz_common::draw_arrowhead;
pub use crate::viz_common::{
    color_with_alpha, COLOR_ALERT_VERMILION as COLOR_FEEDBACK, COLOR_MUTED_SLATE as COLOR_MUTED,
    COLOR_PRIMARY_BLUE as COLOR_CARRIER, COLOR_SECONDARY_AMBER as COLOR_MODULATOR,
};

/// Layout & hover results returned from [`render_annotated_algorithm_graph`].
#[derive(Clone, Copy, Debug)]
pub struct AlgoGraphOutput {
    pub card_rect: Rect,
    pub node_rects: [Rect; 4],
    pub algo_thumb_rects: [Rect; 12],
    pub hovered_op: Option<u8>,
}

impl Default for AlgoGraphOutput {
    fn default() -> Self {
        Self {
            card_rect: Rect::NOTHING,
            node_rects: [Rect::NOTHING; 4],
            algo_thumb_rects: [Rect::NOTHING; 12],
            hovered_op: None,
        }
    }
}

/// Computes the point on `rect`'s perimeter intersected by a ray from `rect.center()`
/// in direction `dir`.
fn rect_edge_point(rect: Rect, dir: Vec2) -> Pos2 {
    let c = rect.center();
    let hw = rect.width() * 0.5;
    let hh = rect.height() * 0.5;
    let tx = if dir.x.abs() > 1e-5 {
        hw / dir.x.abs()
    } else {
        f32::INFINITY
    };
    let ty = if dir.y.abs() > 1e-5 {
        hh / dir.y.abs()
    } else {
        f32::INFINITY
    };
    let t = tx.min(ty);
    c + dir * t
}

/// Renders the Annotated Interactive Algorithm Graph card with its compact 12-algorithm
/// thumbnail selector strip directly beneath the graph.
pub fn render_annotated_algorithm_graph(
    ui: &mut egui::Ui,
    device: &RefaceDx,
    ctx: &mut HostUiContext<'_, RefaceDx>,
    external_hovered_op: Option<u8>,
    card_width: f32,
) -> AlgoGraphOutput {
    let st = ctx.device_state().clone();
    let algos = dx_algorithms();
    let active_algo_idx = usize::from(st.algorithm().min(11));
    let active_algo = &algos.algorithms[active_algo_idx];
    let active_op = st.active_op.min(3);

    let op_on =
        std::array::from_fn::<bool, 4, _>(|i| st.param(RefaceDxParamId::OpEnabled(i as u8)) != 0);
    let op_levels =
        std::array::from_fn::<u8, 4, _>(|i| st.param(RefaceDxParamId::OpLevel(i as u8)));
    let fb_levels =
        std::array::from_fn::<u8, 4, _>(|i| st.param(RefaceDxParamId::OpFeedbackLevel(i as u8)));
    let fb_types =
        std::array::from_fn::<u8, 4, _>(|i| st.param(RefaceDxParamId::OpFeedbackType(i as u8)));
    let freq_modes =
        std::array::from_fn::<u8, 4, _>(|i| st.param(RefaceDxParamId::OpFreqMode(i as u8)));
    let freq_coarse =
        std::array::from_fn::<u8, 4, _>(|i| st.param(RefaceDxParamId::OpFreqCoarse(i as u8)));
    let freq_fine =
        std::array::from_fn::<u8, 4, _>(|i| st.param(RefaceDxParamId::OpFreqFine(i as u8)));

    let mut out = AlgoGraphOutput::default();
    let inner_w = (card_width - 20.0).max(240.0);

    let frame_resp = Frame::new()
        .fill(Color32::from_rgb(20, 24, 32))
        .stroke(Stroke::new(1.0, COLOR_CARRIER.gamma_multiply(0.65)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                // ---- Header Row ----
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("FM ALGORITHM — {}", active_algo.name))
                            .strong()
                            .size(11.5)
                            .color(COLOR_CARRIER),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut algo_val = active_algo_idx as u8;
                        let algo_opts: &[(u8, &str)] = &[
                            (0, "ALGO 1"),
                            (1, "ALGO 2"),
                            (2, "ALGO 3"),
                            (3, "ALGO 4"),
                            (4, "ALGO 5"),
                            (5, "ALGO 6"),
                            (6, "ALGO 7"),
                            (7, "ALGO 8"),
                            (8, "ALGO 9"),
                            (9, "ALGO 10"),
                            (10, "ALGO 11"),
                            (11, "ALGO 12"),
                        ];
                        if ctx.learnable_combo(
                            ui,
                            device,
                            "dx_algo_learn_combo",
                            RefaceDxParamId::Algorithm,
                            &mut algo_val,
                            algo_opts,
                            0,
                            82.0,
                        ) {
                            ctx.push_cmd(RefaceDxCmd::SetAlgorithm(algo_val));
                            ctx.unlatch_context_bank();
                        }
                    });
                });
                ui.label(
                    RichText::new(&active_algo.description)
                        .size(10.0)
                        .color(Color32::from_gray(165)),
                );
                ui.add_space(4.0);

                // ---- Main Interactive Graph Canvas ----
                let canvas_h = 206.0f32;
                let (canvas_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, canvas_h), Sense::hover());

                let bus_y = canvas_rect.bottom() - 13.0;
                let plot = Rect::from_min_max(
                    Pos2::new(canvas_rect.left() + 12.0, canvas_rect.top() + 8.0),
                    Pos2::new(canvas_rect.right() - 18.0, bus_y - 8.0),
                );

                // Compute raw node centers from dx_algorithms.json layout
                let raw_centers = std::array::from_fn::<Pos2, 4, _>(|i| {
                    let [nx, ny] = active_algo.pos((i + 1) as u8);
                    Pos2::new(
                        plot.left() + nx * plot.width(),
                        plot.top() + ny * plot.height(),
                    )
                });

                // Compute collision-free adaptive node width & height
                let mut min_dx = f32::INFINITY;
                for i in 0..4 {
                    for j in (i + 1)..4 {
                        if (raw_centers[i].y - raw_centers[j].y).abs() < 46.0 {
                            min_dx = min_dx.min((raw_centers[i].x - raw_centers[j].x).abs());
                        }
                    }
                }
                let node_w = if min_dx.is_finite() {
                    (min_dx - 10.0).clamp(62.0, 96.0)
                } else {
                    94.0
                };

                let mut min_dy = f32::INFINITY;
                for i in 0..4 {
                    for j in (i + 1)..4 {
                        if (raw_centers[i].x - raw_centers[j].x).abs() < node_w + 12.0 {
                            min_dy = min_dy.min((raw_centers[i].y - raw_centers[j].y).abs());
                        }
                    }
                }
                let node_h = if min_dy.is_finite() {
                    (min_dy - 10.0).clamp(42.0, 50.0)
                } else {
                    48.0
                };

                let min_cx = canvas_rect.left() + node_w * 0.5 + 6.0;
                let max_cx = (canvas_rect.right() - node_w * 0.5 - 15.0).max(min_cx);
                let min_cy = canvas_rect.top() + node_h * 0.5 + 8.0;
                let max_cy = (bus_y - node_h * 0.5 - 8.0).max(min_cy);

                let node_rects = std::array::from_fn::<Rect, 4, _>(|i| {
                    let cx = raw_centers[i].x.clamp(min_cx, max_cx);
                    let cy = raw_centers[i].y.clamp(min_cy, max_cy);
                    Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(node_w, node_h))
                });
                out.node_rects = node_rects;

                // ---- Per-Node Interactions (Click, Vertical Drag, Right-Click MIDI Learn) ----
                let mut local_hovered_op: Option<u8> = None;
                let mut dragging_op: Option<u8> = None;

                for op in 0u8..4u8 {
                    let i = usize::from(op);
                    let rect = node_rects[i];
                    let node_id = ui.scope_id().with(("dx_algo_node_interact", op));
                    let resp = ui.interact(rect, node_id, Sense::click_and_drag());

                    if resp.hovered() || resp.dragged() {
                        local_hovered_op = Some(op);
                    }
                    if resp.clicked() {
                        ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                        ctx.unlatch_context_bank();
                    }

                    let cur_lvl = op_levels[i];
                    if resp.drag_started() {
                        ui.ctx().data_mut(|d| d.insert_temp(node_id, f32::from(cur_lvl)));
                    }
                    if resp.dragged() {
                        dragging_op = Some(op);
                        let fine = ui.input(|inp| inp.modifiers.shift);
                        // 4x fine precision when Shift is held
                        let base_sens = 127.0 / 160.0;
                        let sens = if fine { base_sens * 0.25 } else { base_sens };
                        let acc = ui
                            .ctx()
                            .data(|d| d.get_temp::<f32>(node_id))
                            .unwrap_or(f32::from(cur_lvl));
                        let next = (acc - resp.drag_delta().y * sens).clamp(0.0, 127.0);
                        ui.ctx().data_mut(|d| d.insert_temp(node_id, next));
                        let new_raw = next.round() as u8;
                        if new_raw != cur_lvl {
                            let param = RefaceDxParamId::OpLevel(op);
                            ctx.push_cmd(RefaceDxCmd::SetParam {
                                param,
                                value: new_raw,
                            });
                            ctx.unlatch_param(device, &param);
                            ctx.set_status(format!("OP {} Output Level: {new_raw}", op + 1));
                        }
                    } else if resp.drag_stopped() {
                        ui.ctx().data_mut(|d| d.remove_temp::<f32>(node_id));
                    }

                    // Right-click MIDI Learn chrome + Toggle Operator On/Off
                    let lvl_param = RefaceDxParamId::OpLevel(op);
                    let enabled = op_on[i];
                    let mut toggle_enabled = false;
                    let menu_title = format!("OP {} Output Level", op + 1);
                    let reset_lvl = ctx.attach_learn_context_menu(
                        device,
                        &resp,
                        &lvl_param,
                        Some(&menu_title),
                        |ui| {
                            ui.separator();
                            let lbl = if enabled {
                                format!("Toggle Operator Off (OP {})", op + 1)
                            } else {
                                format!("Toggle Operator On (OP {})", op + 1)
                            };
                            if ui.button(lbl).clicked() {
                                toggle_enabled = true;
                                ui.close();
                            }
                        });
                    if reset_lvl {
                        ctx.push_cmd(RefaceDxCmd::SetParam {
                            param: lvl_param,
                            value: lvl_param.default_value(),
                        });
                    }
                    if toggle_enabled {
                        let en_param = RefaceDxParamId::OpEnabled(op);
                        ctx.push_cmd(RefaceDxCmd::SetParam {
                            param: en_param,
                            value: u8::from(!enabled),
                        });
                        ctx.unlatch_param(device, &en_param);
                    }

                    let role_word = if active_algo.is_carrier(op + 1) {
                        "Carrier"
                    } else {
                        "Modulator"
                    };
                    let freq_str = format_op_freq_compact(
                        freq_modes[i],
                        freq_coarse[i],
                        freq_fine[i],
                    );
                    let fb_desc = if fb_levels[i] == 0 {
                        "0 (Sine)".to_string()
                    } else if fb_types[i] != 0 {
                        format!("-{} (Square)", fb_levels[i])
                    } else {
                        format!("+{} (Saw)", fb_levels[i])
                    };
                    let tip = format!(
                        "OP {} ({role_word}, {}) | {freq_str} | Lv {} | FB {fb_desc}\nClick: Select • Vertical drag: Output Level (Shift = 4× fine) • Right-click: MIDI Learn / Toggle On-Off",
                        op + 1,
                        if enabled { "ON" } else { "OFF" },
                        cur_lvl
                    );
                    resp.on_hover_text(tip);
                }

                out.hovered_op = local_hovered_op;
                let focus_hover = local_hovered_op.or(external_hovered_op);

                // ---- Paint Background & Signal Flow ----
                let painter = ui.painter_at(canvas_rect);
                painter.rect_filled(canvas_rect, CornerRadius::same(5), Color32::from_rgb(13, 16, 21));
                painter.rect_stroke(
                    canvas_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0, Color32::from_rgb(48, 58, 74)),
                    egui::StrokeKind::Inside,
                );

                // Output bus lines from carriers
                let mut bus_min_x = f32::INFINITY;
                let mut bus_max_x = f32::NEG_INFINITY;
                let mut bus_max_alpha = 0.20f32;
                for &c_1 in &active_algo.carriers {
                    let c_idx = usize::from(c_1.saturating_sub(1).min(3));
                    let c_rect = node_rects[c_idx];
                    let cx = c_rect.center().x;
                    bus_min_x = bus_min_x.min(cx);
                    bus_max_x = bus_max_x.max(cx);

                    let (mut width, mut alpha) = edge_style(op_on[c_idx], op_levels[c_idx]);
                    if let Some(h) = focus_hover {
                        if usize::from(h) == c_idx {
                            width += 0.6;
                            alpha = alpha.max(0.95);
                        } else {
                            alpha *= 0.35;
                        }
                    }
                    bus_max_alpha = bus_max_alpha.max(alpha);
                    let base_col = if op_on[c_idx] {
                        COLOR_CARRIER
                    } else {
                        COLOR_MUTED
                    };
                    let col = color_with_alpha(base_col, alpha);
                    painter.line_segment(
                        [Pos2::new(cx, c_rect.bottom()), Pos2::new(cx, bus_y)],
                        Stroke::new(width, col),
                    );
                }

                if bus_min_x.is_finite() && bus_max_x.is_finite() {
                    let x0 = (bus_min_x - 16.0).max(canvas_rect.left() + 8.0);
                    let x1 = (bus_max_x + 16.0).min(canvas_rect.right() - 28.0);
                    let bus_col = color_with_alpha(COLOR_CARRIER, bus_max_alpha.max(0.35));
                    painter.line_segment(
                        [Pos2::new(x0, bus_y), Pos2::new(x1, bus_y)],
                        Stroke::new(1.8, bus_col),
                    );
                    painter.text(
                        Pos2::new(canvas_rect.right() - 6.0, bus_y),
                        egui::Align2::RIGHT_CENTER,
                        "OUT",
                        egui::FontId::monospace(8.5),
                        color_with_alpha(COLOR_CARRIER, 0.75),
                    );
                }

                // Directed modulator -> target edges
                for &[src_1, dst_1] in &active_algo.edges {
                    let src_idx = usize::from(src_1.saturating_sub(1).min(3));
                    let dst_idx = usize::from(dst_1.saturating_sub(1).min(3));
                    let r_src = node_rects[src_idx];
                    let r_dst = node_rects[dst_idx];

                    let delta = r_dst.center() - r_src.center();
                    let len = delta.length();
                    if len < 1.0 {
                        continue;
                    }
                    let dir = delta / len;
                    let start = rect_edge_point(r_src, dir);
                    let end = rect_edge_point(r_dst, -dir);

                    let (mut width, mut alpha) = edge_style(op_on[src_idx], op_levels[src_idx]);
                    let mut is_related = false;
                    if let Some(h) = focus_hover {
                        let hu = usize::from(h);
                        if src_idx == hu || dst_idx == hu {
                            is_related = true;
                            width += 0.65;
                            alpha = alpha.max(0.95);
                        } else {
                            alpha *= 0.35;
                        }
                    }

                    let base_col = if !op_on[src_idx] {
                        COLOR_MUTED
                    } else if is_related {
                        Color32::from_rgb(0xFF, 0xCA, 0x58)
                    } else {
                        COLOR_MODULATOR
                    };
                    let col = color_with_alpha(base_col, alpha);

                    let arrow_len = 5.5 + width * 0.55;
                    let line_end = end - dir * (arrow_len * 0.65);
                    painter.line_segment([start, line_end], Stroke::new(width, col));
                    draw_arrowhead(&painter, end, dir, arrow_len, col);
                }

                // ---- Paint Annotated Operator Nodes ----
                for op in 0u8..4u8 {
                    let i = usize::from(op);
                    let rect = node_rects[i];
                    let is_carrier = active_algo.is_carrier(op + 1);
                    let enabled = op_on[i];
                    let lvl = op_levels[i];
                    let fb_lvl = fb_levels[i];
                    let fb_sq = fb_types[i] != 0;
                    let is_dimmed = !enabled || lvl == 0;
                    let is_active = op == active_op;
                    let is_hovered = focus_hover == Some(op);
                    let is_connected_to_hover = focus_hover.is_some_and(|h| {
                        let h1 = h + 1;
                        let op1 = op + 1;
                        active_algo
                            .edges
                            .iter()
                            .any(|&[s, d]| (s == op1 && d == h1) || (d == op1 && s == h1))
                    });

                    let role_col = if is_carrier {
                        COLOR_CARRIER
                    } else {
                        COLOR_MODULATOR
                    };
                    // Redundant shape encoding: rounded square for carriers, pill for modulators
                    let corner = if is_carrier {
                        CornerRadius::same(6)
                    } else {
                        CornerRadius::same((rect.height() * 0.40).round().clamp(12.0, 22.0) as u8)
                    };

                    // Feedback self-loop on right edge when fb_level > 0
                    if fb_lvl > 0 {
                        let fb_alpha = if enabled { 0.95 } else { 0.35 };
                        let fb_col = color_with_alpha(COLOR_FEEDBACK, fb_alpha);
                        let fb_w = 1.4 + 1.2 * (f32::from(fb_lvl) / 127.0);
                        let lx0 = rect.right();
                        let lx1 = (rect.right() + 9.0).min(canvas_rect.right() - 2.0);
                        let ly_bot = rect.center().y + 6.0;
                        let ly_top = rect.center().y - 6.0;
                        let pts = vec![
                            Pos2::new(lx0, ly_bot),
                            Pos2::new(lx1, ly_bot),
                            Pos2::new(lx1, ly_top),
                            Pos2::new(lx0 + 2.0, ly_top),
                        ];
                        painter.add(Shape::line(pts, Stroke::new(fb_w, fb_col)));
                        draw_arrowhead(
                            &painter,
                            Pos2::new(lx0, ly_top),
                            Vec2::new(-1.0, 0.0),
                            4.5,
                            fb_col,
                        );
                    }

                    // Node body fill & border
                    let (fill, border_col, border_w) = if is_dimmed {
                        (
                            color_with_alpha(COLOR_MUTED, if is_hovered { 0.24 } else { 0.14 }),
                            color_with_alpha(COLOR_MUTED, if is_hovered { 0.55 } else { 0.35 }),
                            1.2,
                        )
                    } else {
                        let fill_a = if dragging_op == Some(op) {
                            0.36
                        } else if is_hovered {
                            0.30
                        } else if is_connected_to_hover {
                            0.27
                        } else {
                            0.20
                        };
                        (
                            color_with_alpha(role_col, fill_a),
                            if is_hovered || is_connected_to_hover {
                                role_col
                            } else {
                                color_with_alpha(role_col, 0.85)
                            },
                            if is_hovered || is_connected_to_hover {
                                1.9
                            } else {
                                1.4
                            },
                        )
                    };

                    // Dark opaque backing so edges never bleed through translucent fill
                    painter.rect_filled(rect, corner, Color32::from_rgb(18, 22, 29));
                    painter.rect_filled(rect, corner, fill);
                    painter.rect_stroke(
                        rect,
                        corner,
                        Stroke::new(border_w, border_col),
                        egui::StrokeKind::Inside,
                    );

                    // Crisp 2.5px high-contrast selection ring on active_op
                    if is_active {
                        painter.rect_stroke(
                            rect.expand(1.5),
                            corner,
                            Stroke::new(2.5, Color32::WHITE),
                            egui::StrokeKind::Outside,
                        );
                    }

                    // Optional MIDI Learn badge indicator for OpLevel(op)
                    let badge = ctx.binding_badge_for(device, &RefaceDxParamId::OpLevel(op));
                    if let Some(b) = badge {
                        let (b_txt, b_col) = match b {
                            BindingBadge::Learning => ("LRN".to_string(), COLOR_FEEDBACK),
                            BindingBadge::Explicit { cc, latched: true } => {
                                (format!("CC{cc}"), Color32::from_rgb(35, 130, 82))
                            }
                            BindingBadge::Explicit { cc, latched: false } => {
                                (format!("CC{cc}"), Color32::from_rgb(175, 130, 35))
                            }
                            BindingBadge::ContextBank { slot, latched: true, .. } => {
                                (format!("B{slot}"), Color32::from_rgb(35, 95, 150))
                            }
                            BindingBadge::ContextBank { slot, latched: false, .. } => {
                                (format!("B{slot}"), Color32::from_rgb(145, 110, 40))
                            }
                        };
                        let pill = Rect::from_center_size(
                            Pos2::new(rect.center().x, rect.top()),
                            Vec2::new(28.0, 11.0),
                        );
                        painter.rect_filled(pill, CornerRadius::same(3), b_col);
                        painter.text(
                            pill.center(),
                            egui::Align2::CENTER_CENTER,
                            b_txt,
                            egui::FontId::monospace(7.5),
                            Color32::WHITE,
                        );
                    }

                    let pad_x = if is_carrier { 5.0 } else { 8.0 };
                    let text_primary = if is_dimmed {
                        color_with_alpha(COLOR_MUTED, 0.72)
                    } else {
                        Color32::from_gray(242)
                    };
                    let text_secondary = if is_dimmed {
                        color_with_alpha(COLOR_MUTED, 0.58)
                    } else {
                        Color32::from_gray(212)
                    };

                    // Top row: OP n (left) + Role badge C/M (right)
                    let top_y = rect.top() + 3.0;
                    painter.text(
                        Pos2::new(rect.left() + pad_x, top_y),
                        egui::Align2::LEFT_TOP,
                        format!("OP {}", op + 1),
                        egui::FontId::proportional(9.5),
                        text_primary,
                    );
                    let role_badge = if is_carrier { "C" } else { "M" };
                    let badge_bg = if is_dimmed {
                        color_with_alpha(COLOR_MUTED, 0.30)
                    } else {
                        color_with_alpha(role_col, 0.85)
                    };
                    let badge_rect = Rect::from_min_size(
                        Pos2::new(rect.right() - pad_x - 12.0, top_y),
                        Vec2::new(12.0, 11.0),
                    );
                    painter.rect_filled(badge_rect, CornerRadius::same(2), badge_bg);
                    painter.text(
                        badge_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        role_badge,
                        egui::FontId::monospace(8.5),
                        if is_dimmed {
                            color_with_alpha(Color32::WHITE, 0.65)
                        } else {
                            Color32::from_rgb(14, 18, 24)
                        },
                    );

                    // Middle row: inline 1-cycle micro-waveform glyph + signed feedback label
                    let mid_y = rect.center().y + 0.5;
                    let wave_h = (rect.height() * 0.28).clamp(9.0, 13.0);
                    let wave_left = rect.left() + pad_x;
                    let fb_info = if fb_lvl > 0 {
                        let (sign_txt, pill_col) = if fb_sq {
                            (format!("-{fb_lvl} SQ"), Color32::from_rgb(131, 45, 182))
                        } else {
                            (format!("+{fb_lvl} SAW"), Color32::from_rgb(189, 31, 1))
                        };
                        let fb_galley = painter.layout_no_wrap(
                            sign_txt,
                            egui::FontId::monospace(7.5),
                            Color32::WHITE,
                        );
                        let fb_w = (fb_galley.size().x + 5.0).max(24.0);
                        Some((pill_col, fb_galley, fb_w))
                    } else {
                        None
                    };
                    let fb_reserve = fb_info.as_ref().map_or(0.0, |(_, _, w)| *w + 3.0);
                    let wave_right = (rect.right() - pad_x - fb_reserve).max(wave_left + 12.0);
                    let samples = sample_feedback_cycle(fb_sq, fb_lvl, 32);
                    let wave_pts: Vec<Pos2> = samples
                        .iter()
                        .enumerate()
                        .map(|(k, &s)| {
                            let u = k as f32 / (samples.len().saturating_sub(1).max(1) as f32);
                            let x = wave_left + u * (wave_right - wave_left);
                            let y = mid_y - s * (wave_h * 0.5);
                            Pos2::new(x, y)
                        })
                        .collect();
                    let wave_col = if is_dimmed {
                        color_with_alpha(COLOR_MUTED, 0.50)
                    } else if fb_lvl > 0 {
                        if fb_sq {
                            Color32::from_rgb(0xB5, 0x67, 0xE6)
                        } else {
                            Color32::from_rgb(0xFF, 0x7A, 0x59)
                        }
                    } else {
                        role_col
                    };
                    painter.add(Shape::line(wave_pts, Stroke::new(1.3, wave_col)));

                    if let Some((pill_col, fb_galley, fb_w)) = fb_info {
                        let fb_pill = Rect::from_min_max(
                            Pos2::new(rect.right() - pad_x - fb_w, mid_y - 6.0),
                            Pos2::new(rect.right() - pad_x + 1.0, mid_y + 6.0),
                        );
                        painter.rect_filled(
                            fb_pill,
                            CornerRadius::same(2),
                            color_with_alpha(pill_col, if enabled { 0.94 } else { 0.35 }),
                        );
                        painter.galley(
                            Pos2::new(
                                fb_pill.center().x - fb_galley.size().x * 0.5,
                                fb_pill.center().y - fb_galley.size().y * 0.5,
                            ),
                            fb_galley,
                            Color32::WHITE,
                        );
                    }

                    // Bottom row: formatted frequency (left) + Lv NN (right)
                    let bot_y = rect.bottom() - 2.5;
                    let freq_str = format_op_freq_compact(
                        freq_modes[i],
                        freq_coarse[i],
                        freq_fine[i],
                    );
                    painter.text(
                        Pos2::new(rect.left() + pad_x, bot_y),
                        egui::Align2::LEFT_BOTTOM,
                        freq_str,
                        egui::FontId::monospace(8.5),
                        text_secondary,
                    );
                    let lvl_str = if rect.width() >= 84.0 {
                        format!("Lv {lvl}")
                    } else {
                        format!("Lv{lvl}")
                    };
                    painter.text(
                        Pos2::new(rect.right() - pad_x, bot_y),
                        egui::Align2::RIGHT_BOTTOM,
                        lvl_str,
                        egui::FontId::monospace(8.5),
                        text_primary,
                    );
                }

                ui.add_space(6.0);

                // ---- Compact 12-Algorithm Thumbnail Selector Strip (6x2) ----
                let gap = 4.0f32;
                let thumb_w = ((inner_w - gap * 5.0) / 6.0).clamp(40.0, 74.0);
                let thumb_h = 38.0f32;
                egui::Grid::new("dx_algo_thumb_strip")
                    .spacing(Vec2::new(gap, gap))
                    .show(ui, |ui| {
                        for (idx, algo) in algos.algorithms.iter().enumerate() {
                            let selected = idx == active_algo_idx;
                            let resp = draw_algo_thumbnail(
                                ui,
                                algo,
                                Vec2::new(thumb_w, thumb_h),
                                selected,
                            );
                            out.algo_thumb_rects[idx] = resp.rect;
                            if resp.clicked() && !selected {
                                ctx.push_cmd(RefaceDxCmd::SetAlgorithm(idx as u8));
                                ctx.unlatch_context_bank();
                            }
                            if idx == 5 {
                                ui.end_row();
                            }
                        }
                    });
            });
        });

    out.card_rect = frame_resp.response.rect;
    out
}

/// Scales edge stroke width (`1.0..=3.5 px`) and alpha (`0.25..=1.0`, or `0.15` when OFF)
/// proportionally to source operator's `Output Level`.
#[inline]
fn edge_style(enabled: bool, output_level: u8) -> (f32, f32) {
    if !enabled {
        (1.0, 0.15)
    } else {
        let norm = f32::from(output_level.min(127)) / 127.0;
        (1.0 + 2.5 * norm, 0.25 + 0.75 * norm)
    }
}

/// Draws a miniature role-colored algorithm thumbnail (`#3F90DA` carriers, `#FFA90E` modulators).
fn draw_algo_thumbnail(
    ui: &mut egui::Ui,
    algo: &DxAlgorithm,
    size: Vec2,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);

    let bg = if selected {
        color_with_alpha(COLOR_CARRIER, 0.24)
    } else if resp.hovered() {
        Color32::from_rgb(28, 34, 45)
    } else {
        Color32::from_rgb(15, 18, 24)
    };
    let border = if selected {
        Color32::WHITE
    } else if resp.hovered() {
        color_with_alpha(COLOR_CARRIER, 0.75)
    } else {
        Color32::from_rgb(52, 60, 74)
    };

    painter.rect_filled(rect, CornerRadius::same(4), bg);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(if selected { 1.6 } else { 1.0 }, border),
        egui::StrokeKind::Inside,
    );

    // Compact algorithm number in top-left
    painter.text(
        Pos2::new(rect.left() + 3.0, rect.top() + 1.5),
        egui::Align2::LEFT_TOP,
        format!("{}", algo.id),
        egui::FontId::monospace(8.5),
        if selected {
            Color32::WHITE
        } else {
            Color32::from_gray(170)
        },
    );

    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top() + 6.0),
        Pos2::new(rect.right() - 6.0, rect.bottom() - 6.0),
    );
    let node_r = 3.2f32;
    let op_pos = |op_1: u8| -> Pos2 {
        let [nx, ny] = algo.pos(op_1);
        Pos2::new(
            plot.left() + nx * plot.width(),
            plot.top() + ny * plot.height(),
        )
    };

    // Output bus
    let bus_y = rect.bottom() - 3.0;
    if algo.carriers.len() > 1 {
        let mut xs: Vec<f32> = algo.carriers.iter().map(|&c| op_pos(c).x).collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        if let (Some(&first_x), Some(&last_x)) = (xs.first(), xs.last()) {
            painter.line_segment(
                [Pos2::new(first_x, bus_y), Pos2::new(last_x, bus_y)],
                Stroke::new(0.9, color_with_alpha(COLOR_CARRIER, 0.85)),
            );
        }
    }
    for &c in &algo.carriers {
        let p = op_pos(c);
        painter.line_segment(
            [Pos2::new(p.x, p.y + node_r), Pos2::new(p.x, bus_y)],
            Stroke::new(0.9, color_with_alpha(COLOR_CARRIER, 0.85)),
        );
    }

    // Edges
    for &[s, d] in &algo.edges {
        let p0 = op_pos(s);
        let p1 = op_pos(d);
        painter.line_segment(
            [p0, p1],
            Stroke::new(0.9, color_with_alpha(COLOR_MODULATOR, 0.8)),
        );
    }

    // Mini role-colored nodes (square for carrier, circle for modulator)
    for op_1 in 1u8..=4u8 {
        let c = op_pos(op_1);
        if algo.is_carrier(op_1) {
            let sq = Rect::from_center_size(c, Vec2::splat(node_r * 1.9));
            painter.rect_filled(sq, CornerRadius::same(1), COLOR_CARRIER);
        } else {
            painter.circle_filled(c, node_r, COLOR_MODULATOR);
        }
    }

    resp.on_hover_text(format!("{}: {}", algo.name, algo.description))
}
