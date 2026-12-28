//! Unified Pitch-Aligned FM Signal Tree & Interactive Chowning Spectrum widget
//! for the Yamaha Reface DX.

use egui::{
    Color32, CornerRadius, CursorIcon, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke,
    Vec2,
};
use midi_host_ui::HostUiContext;

use crate::data::{dx_algorithms, DxAlgorithm};
use crate::dx::{RefaceDx, RefaceDxCmd, RefaceDxParamId, RefaceDxState};
use crate::dx_viz::{
    amp_to_mod_index, apply_bipolar_feedback_delta, classify_signal_tree_harmonicity,
    compute_role_safe_algo_switch, compute_signal_tree_layout, compute_signal_tree_stems,
    decompose_ratio_to_coarse_fine, effective_op_level, evaluate_dx_envelopes_scaled,
    fixed_hz_to_coarse_fine, format_op_freq_compact, midi_note_to_hz,
    operator_ratio_relative_to_f0, ratio_to_tree_x_norm, sample_feedback_cycle, snap_ratio,
    solve_modulator_ratio_for_sideband, tree_x_norm_to_ratio, upstream_subtree_ops,
    HarmonicityClass, OpParams, SidebandMode, SignalTreeStem, SnapMode, StemKind, DX_OP_RGB,
    ROLE_SAFE_CARRIER_CAP, SIGNAL_TREE_MAX_RATIO, SIGNAL_TREE_MIN_RATIO, SPECTRUM_DB_FLOOR,
};
pub use crate::viz_common::color_with_alpha;
use crate::viz_common::{
    draw_arrowhead, draw_dashed_polyline, draw_hollow_diamond, format_hz_short, RefPitchPreset,
    COLOR_MUTED_SLATE,
};

/// Petroff-10 per-operator colors (`OP1` Blue, `OP2` Amber, `OP3` Cyan, `OP4` Violet).
pub const OP_COLORS: [Color32; 4] = [
    Color32::from_rgb(DX_OP_RGB[0][0], DX_OP_RGB[0][1], DX_OP_RGB[0][2]),
    Color32::from_rgb(DX_OP_RGB[1][0], DX_OP_RGB[1][1], DX_OP_RGB[1][2]),
    Color32::from_rgb(DX_OP_RGB[2][0], DX_OP_RGB[2][1], DX_OP_RGB[2][2]),
    Color32::from_rgb(DX_OP_RGB[3][0], DX_OP_RGB[3][1], DX_OP_RGB[3][2]),
];

/// Feedback positive sawtooth badge fill (warm vermilion `#BD1F01`).
pub const COLOR_FB_SAW: Color32 = Color32::from_rgb(0xBD, 0x1F, 0x01);
/// Feedback negative square badge fill (violet-magenta `#832DB6`).
pub const COLOR_FB_SQUARE: Color32 = Color32::from_rgb(0x83, 0x2D, 0xB6);
/// Muted gray slate for inactive/disabled paths.
pub const COLOR_MUTED: Color32 = COLOR_MUTED_SLATE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragAxis {
    Horiz,
    Vert,
}

#[derive(Clone, Debug)]
struct NodeDragState {
    op: u8,
    start_pos: Pos2,
    axis_lock: Option<DragAxis>,
    start_ratios: [f32; 4],
    start_level: u8,
    start_detune: u8,
    hairline_x: Option<f32>,
    readout: Option<String>,
}

#[derive(Clone, Debug)]
struct StemDragState {
    kind: StemKind,
    carrier_op: u8,
    owner_op: u8,
    sideband_order: u8,
    sideband_sign: i8,
    is_foldover: bool,
    carrier_freq_ratio: f32,
    start_pos: Pos2,
    start_owner_level: u8,
    hairline_x: Option<f32>,
    readout: Option<String>,
}

/// Persistent configuration & interaction state for the Pitch-Aligned Signal Tree + Spectrum widget.
#[derive(Clone, Debug)]
pub struct DxSignalTreeConfig {
    pub ref_pitch: RefPitchPreset,
    /// Optional explicit note number overridden by `Follow MIDI` when notes arrive.
    pub custom_ref_note: Option<u8>,
    /// Reference velocity (`1..=127`) used for velocity-sensitivity & spectrum coupling.
    pub ref_vel: u8,
    /// Automatically follow incoming MIDI / Audition note pitches & velocities when `true`.
    pub follow_midi: bool,
    pub snap_mode: SnapMode,
    /// `true` = evaluate operator gains at `scrubber_time_s`, `false` = static `effective_op_level`.
    pub use_scrubber_levels: bool,
    pub sideband_mode: SidebandMode,
    pub show_foldovers: bool,
    pub show_hz_axis: bool,
    pub db_scale: bool,
    /// Persistent A/B diff ghost toggle (also momentarily activated while holding `D`).
    pub show_ab_diff: bool,
    /// Locked operator isolation (`None` = All).
    pub isolated_op: Option<u8>,
    /// Hovered algorithm index (`0..=11`) previewed as ghost overlay from selector grid.
    pub preview_algo: Option<u8>,
    node_drag: Option<NodeDragState>,
    stem_drag: Option<StemDragState>,
    pill_drag_src: Option<u8>,
}

impl Default for DxSignalTreeConfig {
    fn default() -> Self {
        Self {
            ref_pitch: RefPitchPreset::A3,
            custom_ref_note: None,
            ref_vel: 100,
            follow_midi: true,
            snap_mode: SnapMode::Int,
            use_scrubber_levels: true,
            sideband_mode: SidebandMode::Compound,
            show_foldovers: true,
            show_hz_axis: false,
            db_scale: false,
            show_ab_diff: false,
            isolated_op: None,
            preview_algo: None,
            node_drag: None,
            stem_drag: None,
            pill_drag_src: None,
        }
    }
}

impl DxSignalTreeConfig {
    /// Resolves the active reference MIDI note (`0..=127`) factoring in `custom_ref_note`
    /// and `last_note` when `RefPitchPreset::LastNote` is selected.
    pub fn resolved_ref_note(&self, last_note: Option<u8>) -> u8 {
        match self.ref_pitch {
            RefPitchPreset::LastNote => self
                .custom_ref_note
                .or(last_note)
                .filter(|&n| n < 128)
                .unwrap_or(57),
            other => {
                if self.follow_midi {
                    self.custom_ref_note
                        .unwrap_or_else(|| other.midi_note(last_note))
                } else {
                    other.midi_note(last_note)
                }
            }
        }
    }
}

/// Interactive geometry and hover results returned from [`render_pitch_aligned_signal_tree`].
#[derive(Clone, Debug)]
pub struct SignalTreeOutput {
    pub card_rect: Rect,
    pub tree_rect: Rect,
    pub spectrum_rect: Rect,
    pub footer_rect: Rect,
    pub node_rects: [Rect; 4],
    pub stem_points: Vec<(Pos2, SignalTreeStem)>,
    pub hovered_op: Option<u8>,
    #[cfg(test)]
    pub algo_btn: Rect,
    #[cfg(test)]
    pub algo_tiles: [Rect; 12],
    #[cfg(test)]
    pub all_btn: Rect,
    #[cfg(test)]
    pub op_pills: [Rect; 4],
    #[cfg(test)]
    pub row_b_btns: [Rect; 8],
    #[cfg(test)]
    pub ctx_menu_items: [Rect; 4],
}

impl Default for SignalTreeOutput {
    fn default() -> Self {
        Self {
            card_rect: Rect::NOTHING,
            tree_rect: Rect::NOTHING,
            spectrum_rect: Rect::NOTHING,
            footer_rect: Rect::NOTHING,
            node_rects: [Rect::NOTHING; 4],
            stem_points: Vec::new(),
            hovered_op: None,
            #[cfg(test)]
            algo_btn: Rect::NOTHING,
            #[cfg(test)]
            algo_tiles: [Rect::NOTHING; 12],
            #[cfg(test)]
            all_btn: Rect::NOTHING,
            #[cfg(test)]
            op_pills: [Rect::NOTHING; 4],
            #[cfg(test)]
            row_b_btns: [Rect::NOTHING; 8],
            #[cfg(test)]
            ctx_menu_items: [Rect::NOTHING; 4],
        }
    }
}

/// Computes `Compute`-level `(coarse, fine)` for a frequency ratio / fixed-mode setting on `op`.
fn encode_op_freq_cmds(
    state: &RefaceDxState,
    op: u8,
    target_ratio: f32,
    f0: f32,
) -> [(RefaceDxParamId, u8); 2] {
    let fixed_mode = state.param(RefaceDxParamId::OpFreqMode(op)) != 0;
    let (coarse, fine) = if fixed_mode {
        fixed_hz_to_coarse_fine(target_ratio * f0)
    } else {
        decompose_ratio_to_coarse_fine(target_ratio)
    };
    [
        (RefaceDxParamId::OpFreqCoarse(op), coarse),
        (RefaceDxParamId::OpFreqFine(op), fine),
    ]
}

pub(crate) fn draw_op_shape_icon(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    is_carrier: bool,
    col: Color32,
) {
    if is_carrier {
        let r = Rect::from_center_size(center, Vec2::splat(size));
        painter.rect_filled(r, CornerRadius::same(1), col);
    } else {
        painter.circle_filled(center, size * 0.52, col);
    }
}

/// Draws a miniature algorithm diagram thumbnail inside the Algorithm Selector popover.
fn draw_algo_thumbnail(
    ui: &mut egui::Ui,
    algo: &DxAlgorithm,
    size: Vec2,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);

    let bg = if selected {
        color_with_alpha(OP_COLORS[0], 0.26)
    } else if resp.hovered() {
        Color32::from_rgb(30, 36, 48)
    } else {
        Color32::from_rgb(15, 18, 24)
    };
    let border = if selected {
        Color32::WHITE
    } else if resp.hovered() {
        color_with_alpha(OP_COLORS[0], 0.85)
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

    painter.text(
        Pos2::new(rect.left() + 3.0, rect.top() + 1.5),
        egui::Align2::LEFT_TOP,
        format!("{}", algo.id),
        egui::FontId::monospace(8.5),
        if selected {
            Color32::WHITE
        } else {
            Color32::from_gray(175)
        },
    );

    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + 12.0, rect.top() + 5.0),
        Pos2::new(rect.right() - 6.0, rect.bottom() - 6.0),
    );
    let node_r = 3.0f32;
    let op_pos = |op_1: u8| -> Pos2 {
        let [nx, ny] = algo.pos(op_1);
        Pos2::new(
            plot.left() + nx * plot.width(),
            plot.top() + ny * plot.height(),
        )
    };

    let bus_y = rect.bottom() - 3.0;
    if algo.carriers.len() > 1 {
        let mut xs: Vec<f32> = algo.carriers.iter().map(|&c| op_pos(c).x).collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        if let (Some(&first_x), Some(&last_x)) = (xs.first(), xs.last()) {
            painter.line_segment(
                [Pos2::new(first_x, bus_y), Pos2::new(last_x, bus_y)],
                Stroke::new(0.9, color_with_alpha(COLOR_MUTED, 0.7)),
            );
        }
    }
    for &c in &algo.carriers {
        let p = op_pos(c);
        painter.line_segment(
            [Pos2::new(p.x, p.y + node_r), Pos2::new(p.x, bus_y)],
            Stroke::new(0.9, color_with_alpha(COLOR_MUTED, 0.7)),
        );
    }

    for &[s, d] in &algo.edges {
        let s_idx = usize::from(s.saturating_sub(1).min(3));
        painter.line_segment(
            [op_pos(s), op_pos(d)],
            Stroke::new(0.9, color_with_alpha(OP_COLORS[s_idx], 0.85)),
        );
    }

    for op_1 in 1u8..=4u8 {
        let c = op_pos(op_1);
        let idx = usize::from(op_1 - 1);
        draw_op_shape_icon(
            &painter,
            c,
            node_r * 2.0,
            algo.is_carrier(op_1),
            OP_COLORS[idx],
        );
    }

    resp.on_hover_text(format!(
        "{}: {}\nClick: switch | Shift+Click: role-safe switch",
        algo.name, algo.description
    ))
}

fn format_binding_badge(b: midi_host_core::BindingBadge) -> String {
    match b {
        midi_host_core::BindingBadge::Learning => "LRN".to_string(),
        midi_host_core::BindingBadge::Explicit { cc, .. } => format!("CC{cc}°"),
        midi_host_core::BindingBadge::ContextBank { slot, .. } => format!("B{slot}°"),
    }
}

fn format_stem_footer(stem: &SignalTreeStem) -> String {
    let fold_tag = if stem.is_foldover { " [Foldover]" } else { "" };
    format!(
        "{}{fold_tag}  |  ×{:.2} ({})  |  amp {:.2} ({:+.1} dB)",
        stem.formula,
        stem.freq_ratio,
        format_hz_short(stem.freq_hz),
        stem.amplitude_linear,
        stem.amplitude_db,
    )
}

/// Evaluates whether a stem overlaps visually with a cursor position for picking/hovering.
fn pick_closest_stem(
    items: &[(Pos2, SignalTreeStem, f32)],
    pos: Pos2,
    spec_plot: Rect,
) -> Option<&SignalTreeStem> {
    if !spec_plot.expand(6.0).contains(pos) {
        return None;
    }
    let mut best: Option<(f32, &SignalTreeStem)> = None;
    for (tip, stem, base_y) in items {
        let dx = (pos.x - tip.x).abs();
        if dx > 9.0 {
            continue;
        }
        let within_seg = pos.y >= tip.y - 10.0 && pos.y <= *base_y + 6.0;
        let head_dist = (pos - *tip).length();
        if !within_seg && head_dist > 11.0 {
            continue;
        }
        // Slightly prefer DirectSideband/Carrier stems near the head over tiny stems
        let role_bias = match stem.kind {
            StemKind::DirectSideband | StemKind::Carrier => 0.0,
            StemKind::CompoundSideband => 2.5,
        };
        let score = dx + (head_dist * 0.25) + role_bias;
        if best.is_none_or(|(b_score, _)| score < b_score) {
            best = Some((score, stem));
        }
    }
    best.map(|(_, s)| s)
}

/// Renders the unified Pitch-Aligned FM Signal Tree & Interactive Chowning Spectrum widget.
#[allow(clippy::too_many_arguments)]
pub fn render_pitch_aligned_signal_tree(
    ui: &mut egui::Ui,
    device: &RefaceDx,
    ctx: &mut HostUiContext<'_, RefaceDx>,
    cfg: &mut DxSignalTreeConfig,
    note_hold_s: f32,
    scrubber_time_s: f32,
    external_hovered_op: Option<u8>,
    momentary_ab_diff: bool,
    card_width: f32,
    canvas_height: f32,
) -> SignalTreeOutput {
    let st = ctx.device_state().clone();
    let algos = dx_algorithms();
    let cur_algo_idx = usize::from(st.algorithm().min(11));
    let active_algo = &algos.algorithms[cur_algo_idx];
    let active_op = st.active_op.min(3);
    cfg.ref_vel = cfg.ref_vel.clamp(1, 127);

    let ref_note = cfg.resolved_ref_note(ctx.telemetry.last_note);
    let f0 = midi_note_to_hz(ref_note).max(1.0);
    let ref_vel = cfg.ref_vel;

    let env_evals =
        evaluate_dx_envelopes_scaled(&st, note_hold_s, scrubber_time_s, ref_note, ref_vel);
    let eff_levels =
        std::array::from_fn::<f32, 4, _>(|i| effective_op_level(&st, i as u8, ref_note, ref_vel));
    let op_amps = std::array::from_fn::<f32, 4, _>(|i| {
        if cfg.use_scrubber_levels {
            env_evals[i].weighted_amp
        } else {
            eff_levels[i]
        }
    });

    let mut out = SignalTreeOutput::default();
    let inner_w = (card_width - 18.0).max(260.0);
    let diff_active = cfg.show_ab_diff || momentary_ab_diff;

    let frame_resp = Frame::new()
        .fill(Color32::from_rgb(19, 23, 30))
        .stroke(Stroke::new(1.0, OP_COLORS[0].gamma_multiply(0.65)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                // =========================================================================
                // Row A: Algorithm Selector (Hover-Preview + Shift Role-Safe) & Op Pills
                // =========================================================================
                let mut pill_hover_op: Option<u8> = None;
                let mut pill_drop_target: Option<u8> = None;
                let pointer_pos = ui.input(|i| i.pointer.latest_pos());
                let alt_held = ui.input(|i| i.modifiers.alt);
                let shift_held = ui.input(|i| i.modifiers.shift);
                let ctrl_held = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().item_spacing.y = 3.0;

                    // Algorithm dropdown button with hover-preview popover
                    let algo_badge = ctx.binding_badge_for(device, &RefaceDxParamId::Algorithm);
                    let algo_lbl = if let Some(b) = algo_badge {
                        format!("{} ({}) v", active_algo.name, format_binding_badge(b))
                    } else {
                        format!("{} v", active_algo.name)
                    };
                    let algo_btn = ui
                        .add(
                            egui::Button::new(RichText::new(algo_lbl).strong().size(11.0).color(OP_COLORS[0]))
                                .fill(Color32::from_rgb(26, 32, 42))
                                .stroke(Stroke::new(1.0, color_with_alpha(OP_COLORS[0], 0.7))),
                        )
                        .on_hover_text(format!(
                            "{}: {} (open selector & hover tiles to preview; Shift+Click for role-safe switch)",
                            active_algo.name, active_algo.description
                        ));
                    #[cfg(test)]
                    {
                        out.algo_btn = algo_btn.rect;
                    }
                    if ctx.attach_learn_chrome(device, &algo_btn, &RefaceDxParamId::Algorithm) {
                        ctx.push_cmd(RefaceDxCmd::SetAlgorithm(0));
                        ctx.unlatch_context_bank();
                    }

                    let mut hovered_in_popup: Option<u8> = None;
                    let popup_resp = egui::Popup::from_toggle_button_response(&algo_btn)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            ui.label(
                                RichText::new("Hover to preview | Click: switch | Shift+Click: role-safe")
                                    .size(9.5)
                                    .color(Color32::from_gray(170)),
                            );
                            ui.add_space(3.0);
                            egui::Grid::new("dx_signal_tree_algo_grid")
                                .spacing(Vec2::splat(4.0))
                                .show(ui, |ui| {
                                    for idx in 0usize..12usize {
                                        let a = &algos.algorithms[idx];
                                        let r = draw_algo_thumbnail(
                                            ui,
                                            a,
                                            Vec2::new(56.0, 42.0),
                                            idx == cur_algo_idx,
                                        );
                                        #[cfg(test)]
                                        {
                                            out.algo_tiles[idx] = r.rect;
                                        }
                                        if r.hovered() {
                                            hovered_in_popup = Some(idx as u8);
                                        }
                                        if r.clicked() {
                                            let target = idx as u8;
                                            if shift_held && target != st.algorithm() {
                                                let (perm, promoted) =
                                                    compute_role_safe_algo_switch(&st, target);
                                                ctx.push_cmd_forced_undo(
                                                    RefaceDxCmd::RoleSafeSwitchAlgorithm {
                                                        target_algo: target,
                                                        perm,
                                                        promoted_carriers: promoted,
                                                        carrier_cap: ROLE_SAFE_CARRIER_CAP,
                                                    },
                                                );
                                            } else {
                                                ctx.push_cmd_forced_undo(RefaceDxCmd::SetAlgorithm(
                                                    target,
                                                ));
                                            }
                                            ctx.unlatch_context_bank();
                                            cfg.preview_algo = None;
                                            ui.close();
                                        }
                                        if idx % 4 == 3 {
                                            ui.end_row();
                                        }
                                    }
                                });
                        });
                    cfg.preview_algo = if popup_resp.is_some() {
                        hovered_in_popup
                    } else {
                        None
                    };

                    ui.separator();

                    // Operator Isolation & Drag-to-Swap/Copy Pills: All | ■ 1 | ● 2 | ● 3 | ● 4
                    let all_btn = ui
                        .add(egui::Button::selectable(
                            cfg.isolated_op.is_none(),
                            RichText::new("All").size(10.0),
                        ))
                        .on_hover_text("Show all operators equally (Shortcut: 0 / Esc)");
                    #[cfg(test)]
                    {
                        out.all_btn = all_btn.rect;
                    }
                    if all_btn.clicked() {
                        cfg.isolated_op = None;
                    }

                    for op in 0u8..4u8 {
                        let is_car = active_algo.is_carrier(op + 1);
                        let is_iso = cfg.isolated_op == Some(op);
                        let is_sel = active_op == op;
                        let col = OP_COLORS[usize::from(op)];
                        let fill = if is_iso {
                            color_with_alpha(col, 0.34)
                        } else if is_sel {
                            color_with_alpha(col, 0.18)
                        } else {
                            Color32::from_rgb(26, 30, 38)
                        };
                        let stroke = if is_iso {
                            Stroke::new(1.5, Color32::WHITE)
                        } else {
                            Stroke::new(1.0, color_with_alpha(col, if is_sel { 0.9 } else { 0.55 }))
                        };

                        let resp = ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("   {}", op + 1))
                                        .strong()
                                        .size(10.0)
                                        .color(col),
                                )
                                .fill(fill)
                                .stroke(stroke)
                                .sense(Sense::click_and_drag()),
                            )
                            .on_hover_text(format!(
                                "OP {}: click to isolate | drag onto another OP to Swap (Alt+drag to Copy)",
                                op + 1
                            ));
                        #[cfg(test)]
                        {
                            out.op_pills[usize::from(op)] = resp.rect;
                        }
                        draw_op_shape_icon(
                            ui.painter(),
                            Pos2::new(resp.rect.left() + 8.5, resp.rect.center().y),
                            6.5,
                            is_car,
                            col,
                        );

                        if resp.hovered() {
                            pill_hover_op = Some(op);
                        }
                        if resp.clicked() {
                            cfg.isolated_op = if is_iso { None } else { Some(op) };
                            if op != active_op {
                                ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                                ctx.unlatch_context_bank();
                            }
                        }
                        if resp.drag_started() {
                            cfg.pill_drag_src = Some(op);
                        }
                        if let Some(src) = cfg.pill_drag_src {
                            if src != op {
                                if let Some(ptr) = pointer_pos {
                                    if resp.rect.contains(ptr) {
                                        pill_drop_target = Some(op);
                                        ui.painter().rect_stroke(
                                            resp.rect.expand(2.0),
                                            CornerRadius::same(4),
                                            Stroke::new(
                                                1.8,
                                                if alt_held { OP_COLORS[1] } else { Color32::WHITE },
                                            ),
                                            egui::StrokeKind::Outside,
                                        );
                                    }
                                }
                            }
                        }
                    }

                    if let Some(src) = cfg.pill_drag_src {
                        if ui.input(|i| i.pointer.any_released()) {
                            if let Some(dst) = pill_drop_target {
                                if dst != src {
                                    if alt_held {
                                        ctx.push_cmd_forced_undo(RefaceDxCmd::CopyOperator {
                                            src,
                                            dst,
                                        });
                                        ctx.set_status(format!(
                                            "Copied OP {} -> OP {}",
                                            src + 1,
                                            dst + 1
                                        ));
                                    } else {
                                        ctx.push_cmd_forced_undo(RefaceDxCmd::SwapOperators {
                                            a: src,
                                            b: dst,
                                        });
                                        ctx.set_status(format!(
                                            "Swapped OP {} <-> OP {}",
                                            src + 1,
                                            dst + 1
                                        ));
                                    }
                                    ctx.unlatch_context_bank();
                                }
                            }
                            cfg.pill_drag_src = None;
                        }
                    }
                });

                ui.add_space(2.0);

                // =========================================================================
                // Row B: Ref Pitch, Vel, Follow, Snap, Scrubber/Static, Comp, Fold, Lin/dB, Diff
                // =========================================================================
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().item_spacing.y = 2.0;

                    let cur_note_lbl = format!(
                        "{} ({:.0}Hz)",
                        crate::dx_viz::format_midi_note(ref_note),
                        f0
                    );
                    egui::ComboBox::from_id_salt("dx_tree_ref_note")
                        .selected_text(RichText::new(cur_note_lbl).size(10.0))
                        .width(96.0)
                        .show_ui(ui, |ui| {
                            for preset in RefPitchPreset::ALL {
                                let p_lbl = preset.label(ctx.telemetry.last_note);
                                if ui.selectable_label(cfg.ref_pitch == preset, p_lbl).clicked() {
                                    cfg.ref_pitch = preset;
                                    cfg.custom_ref_note = None;
                                }
                            }
                        });

                    ui.label(RichText::new("Vel").size(9.5).color(Color32::from_gray(180)));
                    ui.add(
                        egui::DragValue::new(&mut cfg.ref_vel)
                            .range(1..=127)
                            .speed(0.5),
                    )
                    .on_hover_text("Reference note velocity (coupled to OP Vel Sens)");

                    let r_follow = ui
                        .toggle_value(&mut cfg.follow_midi, RichText::new("Follow").size(9.5))
                        .on_hover_text("Follow incoming MIDI / Audition note & velocity");

                    let r_snap = ui
                        .add(egui::Button::new(
                            RichText::new(format!("Snap: {}", cfg.snap_mode.label())).size(9.5),
                        ))
                        .on_hover_text("Cycle pitch snap: Int | Harm | Free (Shift overrides to Free)");
                    if r_snap.clicked() {
                        cfg.snap_mode = cfg.snap_mode.next();
                    }

                    let r_scrub = ui
                        .selectable_label(cfg.use_scrubber_levels, RichText::new("Scrub").size(9.5))
                        .on_hover_text("Couple tree & spectrum to envelope scrubber instant");
                    if r_scrub.clicked() {
                        cfg.use_scrubber_levels = !cfg.use_scrubber_levels;
                    }

                    let is_comp = cfg.sideband_mode == SidebandMode::Compound;
                    let r_comp = ui
                        .selectable_label(is_comp, RichText::new(if is_comp { "Comp" } else { "1st" }).size(9.5))
                        .on_hover_text("Toggle 1st-Order vs Compound Chowning sidebands");
                    if r_comp.clicked() {
                        cfg.sideband_mode = if is_comp {
                            SidebandMode::FirstOrder
                        } else {
                            SidebandMode::Compound
                        };
                    }

                    let r_fold = ui
                        .toggle_value(&mut cfg.show_foldovers, RichText::new("Fold").size(9.5))
                        .on_hover_text("Show negative-frequency foldover sidebands (hollow diamond)");

                    let r_hz = ui.selectable_label(
                        cfg.show_hz_axis,
                        RichText::new(if cfg.show_hz_axis { "Hz" } else { "Ratio" }).size(9.5),
                    );
                    if r_hz.clicked() {
                        cfg.show_hz_axis = !cfg.show_hz_axis;
                    }

                    let r_db = ui.selectable_label(
                        cfg.db_scale,
                        RichText::new(if cfg.db_scale { "dB" } else { "Lin" }).size(9.5),
                    );
                    if r_db.clicked() {
                        cfg.db_scale = !cfg.db_scale;
                    }

                    let has_ab = ctx.ab_other_state().is_some();
                    let r_diff = ui
                        .add_enabled(
                            has_ab,
                            egui::Button::selectable(diff_active, RichText::new("Diff").size(9.5)),
                        )
                        .on_hover_text("Overlay A/B comparison ghosts (hold D key for momentary peek)");
                    if r_diff.clicked() {
                        cfg.show_ab_diff = !cfg.show_ab_diff;
                    }
                    let _ = (&r_follow, &r_fold);
                    #[cfg(test)]
                    {
                        out.row_b_btns = [
                            r_follow.rect,
                            r_snap.rect,
                            r_scrub.rect,
                            r_comp.rect,
                            r_fold.rect,
                            r_hz.rect,
                            r_db.rect,
                            r_diff.rect,
                        ];
                    }
                });

                ui.add_space(4.0);

                // =========================================================================
                // Unified Dual-Pane Canvas (Tree ~55% top + Axis Divider + Spectrum ~45%)
                // =========================================================================
                let total_h = canvas_height.clamp(240.0, 520.0);
                let (canvas_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, total_h), Sense::hover());

                let divider_h = 16.0f32;
                let tree_h = ((total_h - divider_h) * 0.55).round();
                let tree_rect = Rect::from_min_max(
                    canvas_rect.min,
                    Pos2::new(canvas_rect.right(), canvas_rect.top() + tree_h),
                );
                let divider_rect = Rect::from_min_max(
                    Pos2::new(canvas_rect.left(), tree_rect.bottom()),
                    Pos2::new(canvas_rect.right(), tree_rect.bottom() + divider_h),
                );
                let spec_rect = Rect::from_min_max(
                    Pos2::new(canvas_rect.left(), divider_rect.bottom()),
                    canvas_rect.max,
                );

                out.tree_rect = tree_rect;
                out.spectrum_rect = spec_rect;

                let node_w = if inner_w >= 470.0 { 82.0 } else { 68.0 };
                let node_h = if tree_h >= 190.0 { 32.0 } else { 27.0 };
                let left_gutter = 24.0f32;
                let right_gutter = 10.0f32;
                let tree_plot = Rect::from_min_max(
                    Pos2::new(tree_rect.left() + left_gutter, tree_rect.top() + 18.0),
                    Pos2::new(tree_rect.right() - right_gutter, tree_rect.bottom() - 4.0),
                );
                let x_plot_left = tree_plot.left() + node_w * 0.5;
                let x_plot_right = (tree_plot.right() - node_w * 0.5).max(x_plot_left + 1.0);
                let x_span = (x_plot_right - x_plot_left).max(1.0);
                let spec_plot = Rect::from_min_max(
                    Pos2::new(x_plot_left, spec_rect.top() + 8.0),
                    Pos2::new(x_plot_right, spec_rect.bottom() - 6.0),
                );

                let ratio_to_px = |ratio: f32| -> f32 {
                    x_plot_left + ratio_to_tree_x_norm(ratio) * x_span
                };
                let px_to_ratio = |px: f32| -> f32 {
                    let norm = ((px - x_plot_left) / x_span).clamp(0.0, 1.0);
                    tree_x_norm_to_ratio(norm)
                };

                let layout = compute_signal_tree_layout(
                    &st,
                    None,
                    ref_note,
                    ref_vel,
                    op_amps,
                    [
                        tree_plot.left(),
                        tree_plot.top(),
                        tree_plot.right(),
                        tree_plot.bottom(),
                    ],
                    [node_w, node_h],
                );
                for (i, n) in layout.nodes.iter().enumerate() {
                    out.node_rects[i] =
                        Rect::from_min_max(Pos2::new(n.rect[0], n.rect[1]), Pos2::new(n.rect[2], n.rect[3]));
                }

                // Compute analytical stems
                let raw_stems = compute_signal_tree_stems(
                    &st,
                    active_algo,
                    ref_note,
                    ref_vel,
                    op_amps,
                    cfg.sideband_mode,
                );
                let visible_stems: Vec<SignalTreeStem> = raw_stems
                    .into_iter()
                    .filter(|s| cfg.show_foldovers || !s.is_foldover)
                    .filter(|s| {
                        s.freq_ratio >= SIGNAL_TREE_MIN_RATIO * 0.85
                            && s.freq_ratio <= SIGNAL_TREE_MAX_RATIO * 1.15
                    })
                    .collect();

                let amp_to_y = |stem: &SignalTreeStem| -> f32 {
                    let frac = if cfg.db_scale {
                        ((stem.amplitude_db - SPECTRUM_DB_FLOOR) / -SPECTRUM_DB_FLOOR)
                            .clamp(0.0, 1.0)
                    } else {
                        stem.amplitude_linear.clamp(0.0, 1.0)
                    };
                    spec_plot.bottom() - frac * spec_plot.height()
                };

                let stem_draw_list: Vec<(Pos2, SignalTreeStem, f32)> = visible_stems
                    .iter()
                    .map(|s| {
                        let sx = ratio_to_px(s.freq_ratio);
                        let tip_y = amp_to_y(s);
                        (Pos2::new(sx, tip_y), s.clone(), spec_plot.bottom())
                    })
                    .collect();
                out.stem_points = stem_draw_list
                    .iter()
                    .map(|(p, s, _)| (*p, s.clone()))
                    .collect();

                // ---- Interactions on Spectrum Area First / Concurrent ----
                let spec_resp = ui.interact(
                    spec_rect,
                    ui.scope_id().with("dx_signal_tree_spec"),
                    Sense::click_and_drag(),
                );
                let hovered_stem_now = if cfg.stem_drag.is_some() {
                    None
                } else {
                    spec_resp
                        .hover_pos()
                        .and_then(|p| pick_closest_stem(&stem_draw_list, p, spec_plot))
                        .cloned()
                };

                if let Some(ref hs) = hovered_stem_now {
                    ui.ctx().set_cursor_icon(match hs.kind {
                        StemKind::Carrier => CursorIcon::ResizeVertical,
                        StemKind::DirectSideband => CursorIcon::Move,
                        StemKind::CompoundSideband => CursorIcon::PointingHand,
                    });
                }

                if spec_resp.drag_started() {
                    if let Some(start_p) = ui
                        .input(|i| i.pointer.press_origin())
                        .or_else(|| spec_resp.interact_pointer_pos())
                    {
                        if let Some(picked) = pick_closest_stem(&stem_draw_list, start_p, spec_plot) {
                            ctx.begin_undo_gesture();
                            cfg.stem_drag = Some(StemDragState {
                                kind: picked.kind,
                                carrier_op: picked.carrier_op,
                                owner_op: picked.owner_op,
                                sideband_order: picked.sideband_order,
                                sideband_sign: picked.sideband_sign,
                                is_foldover: picked.is_foldover,
                                carrier_freq_ratio: picked.carrier_freq_ratio,
                                start_pos: start_p,
                                start_owner_level: st.param(RefaceDxParamId::OpLevel(picked.owner_op)),
                                hairline_x: None,
                                readout: None,
                            });
                            if picked.owner_op != active_op {
                                ctx.push_cmd(RefaceDxCmd::SelectActiveOp(picked.owner_op));
                                ctx.unlatch_context_bank();
                            }
                        }
                    }
                }

                if spec_resp.dragged() {
                    if let Some(sd) = cfg.stem_drag.as_mut() {
                        if let Some(ptr) = spec_resp.interact_pointer_pos() {
                            ui.ctx().set_cursor_icon(match sd.kind {
                                StemKind::Carrier => CursorIcon::ResizeVertical,
                                StemKind::DirectSideband => CursorIcon::Move,
                                StemKind::CompoundSideband => CursorIcon::PointingHand,
                            });
                            let mut batch: Vec<(RefaceDxParamId, u8)> = Vec::new();
                            let dy = ptr.y - sd.start_pos.y;
                            let new_lvl = (f32::from(sd.start_owner_level) - dy * 0.65)
                                .round()
                                .clamp(0.0, 127.0) as u8;
                            if new_lvl != st.param(RefaceDxParamId::OpLevel(sd.owner_op)) {
                                batch.push((RefaceDxParamId::OpLevel(sd.owner_op), new_lvl));
                                ctx.unlatch_param(device, &RefaceDxParamId::OpLevel(sd.owner_op));
                            }

                            let mut readout_parts = format!("OP{} Lv:{new_lvl}", sd.owner_op + 1);
                            if sd.kind == StemKind::DirectSideband && sd.sideband_order > 0 {
                                let target_ratio = px_to_ratio(ptr.x);
                                if let Some(solved) = solve_modulator_ratio_for_sideband(
                                    target_ratio,
                                    sd.carrier_freq_ratio,
                                    sd.sideband_order,
                                    sd.sideband_sign,
                                    sd.is_foldover,
                                ) {
                                    let effective_snap = if shift_held {
                                        SnapMode::Free
                                    } else {
                                        cfg.snap_mode
                                    };
                                    let snapped = snap_ratio(solved, effective_snap);
                                    let cmds = encode_op_freq_cmds(&st, sd.owner_op, snapped, f0);
                                    for (pid, val) in cmds {
                                        if val != st.param(pid) {
                                            batch.push((pid, val));
                                            ctx.unlatch_param(device, &pid);
                                        }
                                    }
                                    sd.hairline_x = Some(ptr.x.clamp(x_plot_left, x_plot_right));
                                    readout_parts = format!(
                                        "Pull OP{} sideband -> OP{} ×{:.2} (Lv:{new_lvl})",
                                        sd.owner_op + 1,
                                        sd.owner_op + 1,
                                        snapped
                                    );
                                }
                            }
                            sd.readout = Some(readout_parts);
                            if !batch.is_empty() {
                                ctx.push_cmd(RefaceDxCmd::SetParams(batch));
                            }
                        }
                    }
                }

                if spec_resp.drag_stopped() && cfg.stem_drag.is_some() {
                    cfg.stem_drag = None;
                    ctx.end_undo_gesture();
                }

                // ---- Interactions on Tree Operator Nodes ----
                let mut node_hovered_op: Option<u8> = None;
                let mut node_states: [bool; 4] = [false; 4]; // hovered

                for op in 0u8..4u8 {
                    let i = usize::from(op);
                    let n_rect = out.node_rects[i];
                    let n_id = ui.scope_id().with(("dx_signal_node", op));
                    let n_resp = ui.interact(n_rect, n_id, Sense::click_and_drag());
                    if n_resp.hovered() {
                        node_hovered_op = Some(op);
                        node_states[i] = true;
                        ui.ctx().set_cursor_icon(CursorIcon::Grab);

                        // Mouse wheel -> Bipolar Feedback
                        let scroll_y = ui.input(|inp| inp.smooth_scroll_delta.y);
                        if scroll_y.abs() > 0.5 {
                            let step_mag = if shift_held { 2i16 } else { 6i16 };
                            let delta = if scroll_y > 0.0 { step_mag } else { -step_mag };
                            let cur_type = st.param(RefaceDxParamId::OpFeedbackType(op));
                            let cur_lvl = st.param(RefaceDxParamId::OpFeedbackLevel(op));
                            let (nt, nl) = apply_bipolar_feedback_delta(cur_type, cur_lvl, delta);
                            if nt != cur_type || nl != cur_lvl {
                                ctx.push_cmd(RefaceDxCmd::SetParams(vec![
                                    (RefaceDxParamId::OpFeedbackType(op), nt),
                                    (RefaceDxParamId::OpFeedbackLevel(op), nl),
                                ]));
                                ctx.unlatch_param(device, &RefaceDxParamId::OpFeedbackLevel(op));
                            }
                        }
                    }

                    if n_resp.clicked() && op != active_op {
                        ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                        ctx.unlatch_context_bank();
                    }

                    if n_resp.double_clicked() {
                        let cur_on = st.param(RefaceDxParamId::OpEnabled(op)) != 0;
                        ctx.push_cmd_forced_undo(RefaceDxCmd::SetParam {
                            param: RefaceDxParamId::OpEnabled(op),
                            value: u8::from(!cur_on),
                        });
                        ctx.unlatch_param(device, &RefaceDxParamId::OpEnabled(op));
                    }

                    // Right-click context menu: Ratio Quick-Pick + MIDI Learn Chrome
                    let mut quick_pick: Option<Result<f32, ()>> = None; // Ok(ratio) or Err(()) = Fixed Hz toggle
                    let mut arm_extra: Option<RefaceDxParamId> = None;
                    let learn_reset = ctx.attach_learn_context_menu(
                        device,
                        &n_resp,
                        &RefaceDxParamId::OpLevel(op),
                        Some(&format!("OP {} Ratio Quick-Pick & MIDI Learn", op + 1)),
                        |ui| {
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                for &(lbl, r) in &[
                                    ("0.5× Sub", 0.50f32),
                                    ("1× Unison", 1.00),
                                    ("1.5× 5th", 1.50),
                                    ("2× Oct", 2.00),
                                    ("3× Oct+5", 3.00),
                                    ("1.41× Bell", 1.41),
                                ] {
                                    let b = ui.small_button(lbl);
                                    #[cfg(test)]
                                    if op == 0 && (r - 0.50).abs() < 1e-3 {
                                        out.ctx_menu_items[0] = b.rect;
                                    }
                                    if b.clicked() {
                                        quick_pick = Some(Ok(r));
                                        ui.close();
                                    }
                                }
                                let is_fixed = st.param(RefaceDxParamId::OpFreqMode(op)) != 0;
                                let b_fix = ui.selectable_label(is_fixed, "Fixed Hz");
                                #[cfg(test)]
                                if op == 0 {
                                    out.ctx_menu_items[1] = b_fix.rect;
                                }
                                if b_fix.clicked() {
                                    quick_pick = Some(Err(()));
                                    ui.close();
                                }
                            });
                            ui.separator();
                            let b_lc = ui.button("Learn Frequency Coarse");
                            #[cfg(test)]
                            if op == 0 {
                                out.ctx_menu_items[2] = b_lc.rect;
                            }
                            if b_lc.clicked() {
                                arm_extra = Some(RefaceDxParamId::OpFreqCoarse(op));
                                ui.close();
                            }
                            let b_lf = ui.button("Learn Feedback Level");
                            #[cfg(test)]
                            if op == 0 {
                                out.ctx_menu_items[3] = b_lf.rect;
                            }
                            if b_lf.clicked() {
                                arm_extra = Some(RefaceDxParamId::OpFeedbackLevel(op));
                                ui.close();
                            }
                        },
                    );
                    if let Some(pid) = arm_extra {
                        ctx.learn.arm_learn(pid);
                    }
                    if learn_reset {
                        let def_lvl = RefaceDxParamId::OpLevel(op).default_value();
                        ctx.push_cmd(RefaceDxCmd::SetParam {
                            param: RefaceDxParamId::OpLevel(op),
                            value: def_lvl,
                        });
                    }
                    if let Some(pick) = quick_pick {
                        match pick {
                            Ok(r) => {
                                let (c, f) = decompose_ratio_to_coarse_fine(r);
                                ctx.push_cmd_forced_undo(RefaceDxCmd::SetParams(vec![
                                    (RefaceDxParamId::OpFreqMode(op), 0),
                                    (RefaceDxParamId::OpFreqCoarse(op), c),
                                    (RefaceDxParamId::OpFreqFine(op), f),
                                ]));
                            }
                            Err(()) => {
                                let cur_fixed = st.param(RefaceDxParamId::OpFreqMode(op)) != 0;
                                ctx.push_cmd_forced_undo(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFreqMode(op),
                                    value: u8::from(!cur_fixed),
                                });
                            }
                        }
                        ctx.unlatch_param(device, &RefaceDxParamId::OpFreqCoarse(op));
                    }

                    if n_resp.drag_started() {
                        if let Some(start_pos) = ui
                            .input(|inp| inp.pointer.press_origin())
                            .or_else(|| n_resp.interact_pointer_pos())
                        {
                            ctx.begin_undo_gesture();
                            let start_ratios = std::array::from_fn(|k| {
                                operator_ratio_relative_to_f0(
                                    &OpParams::from_state(&st, k as u8),
                                    f0,
                                )
                            });
                            cfg.node_drag = Some(NodeDragState {
                                op,
                                start_pos,
                                axis_lock: None,
                                start_ratios,
                                start_level: st.param(RefaceDxParamId::OpLevel(op)),
                                start_detune: st.param(RefaceDxParamId::OpDetune(op)),
                                hairline_x: None,
                                readout: None,
                            });
                            if op != active_op {
                                ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                                ctx.unlatch_context_bank();
                            }
                        }
                    }

                    if n_resp.dragged() {
                        if let Some(nd) = cfg.node_drag.as_mut().filter(|d| d.op == op) {
                            if let Some(ptr) = n_resp.interact_pointer_pos() {
                                let dx = ptr.x - nd.start_pos.x;
                                let dy = ptr.y - nd.start_pos.y;
                                if nd.axis_lock.is_none() && (dx * dx + dy * dy).sqrt() >= 3.0 {
                                    nd.axis_lock = Some(if dx.abs() >= dy.abs() {
                                        DragAxis::Horiz
                                    } else {
                                        DragAxis::Vert
                                    });
                                }

                                match nd.axis_lock {
                                    Some(DragAxis::Vert) => {
                                        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                                        let new_lvl = (f32::from(nd.start_level) - dy * 0.8)
                                            .round()
                                            .clamp(0.0, 127.0)
                                            as u8;
                                        if new_lvl != st.param(RefaceDxParamId::OpLevel(op)) {
                                            ctx.push_cmd(RefaceDxCmd::SetParam {
                                                param: RefaceDxParamId::OpLevel(op),
                                                value: new_lvl,
                                            });
                                            ctx.unlatch_param(device, &RefaceDxParamId::OpLevel(op));
                                        }
                                        nd.hairline_x = None;
                                        nd.readout = Some(format!("OP{} Level: {new_lvl}", op + 1));
                                    }
                                    Some(DragAxis::Horiz) => {
                                        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                                        if alt_held {
                                            let dt = (f32::from(nd.start_detune) + dx * 0.35)
                                                .round()
                                                .clamp(0.0, 127.0)
                                                as u8;
                                            if dt != st.param(RefaceDxParamId::OpDetune(op)) {
                                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                                    param: RefaceDxParamId::OpDetune(op),
                                                    value: dt,
                                                });
                                                ctx.unlatch_param(
                                                    device,
                                                    &RefaceDxParamId::OpDetune(op),
                                                );
                                            }
                                            nd.hairline_x =
                                                Some(ratio_to_px(nd.start_ratios[i]));
                                            nd.readout = Some(format!(
                                                "OP{} Detune: {:+}",
                                                op + 1,
                                                i16::from(dt) - 64
                                            ));
                                        } else {
                                            let span_oct =
                                                (SIGNAL_TREE_MAX_RATIO / SIGNAL_TREE_MIN_RATIO)
                                                    .log2();
                                            let delta_oct = (dx / x_span) * span_oct;
                                            let base_r = nd.start_ratios[i].max(0.25);
                                            let raw_r = (base_r * 2.0f32.powf(delta_oct))
                                                .clamp(SIGNAL_TREE_MIN_RATIO, SIGNAL_TREE_MAX_RATIO);
                                            let mode = if shift_held {
                                                SnapMode::Free
                                            } else {
                                                cfg.snap_mode
                                            };
                                            let snapped = snap_ratio(raw_r, mode);
                                            let mult = (snapped / base_r).max(1e-3);

                                            if ctrl_held {
                                                let mask =
                                                    upstream_subtree_ops(st.algorithm(), op);
                                                let mut batch = Vec::new();
                                                let mut names = Vec::new();
                                                for k in 0u8..4u8 {
                                                    if (mask & (1u8 << k)) != 0 {
                                                        names.push(format!("OP{}", k + 1));
                                                        let target_k = (nd.start_ratios
                                                            [usize::from(k)]
                                                            * mult)
                                                            .clamp(0.50, 31.99);
                                                        let cmds = encode_op_freq_cmds(
                                                            &st, k, target_k, f0,
                                                        );
                                                        for (pid, val) in cmds {
                                                            if val != st.param(pid) {
                                                                batch.push((pid, val));
                                                                ctx.unlatch_param(device, &pid);
                                                            }
                                                        }
                                                    }
                                                }
                                                if !batch.is_empty() {
                                                    ctx.push_cmd(RefaceDxCmd::SetParams(batch));
                                                }
                                                nd.hairline_x = Some(ratio_to_px(snapped));
                                                nd.readout = Some(format!(
                                                    "Subtree C:M [{}] -> OP{} ×{:.2}",
                                                    names.join(","),
                                                    op + 1,
                                                    snapped
                                                ));
                                            } else {
                                                let cmds =
                                                    encode_op_freq_cmds(&st, op, snapped, f0);
                                                let mut batch = Vec::new();
                                                for (pid, val) in cmds {
                                                    if val != st.param(pid) {
                                                        batch.push((pid, val));
                                                        ctx.unlatch_param(device, &pid);
                                                    }
                                                }
                                                if !batch.is_empty() {
                                                    ctx.push_cmd(RefaceDxCmd::SetParams(batch));
                                                }
                                                nd.hairline_x = Some(ratio_to_px(snapped));
                                                nd.readout = Some(format!(
                                                    "OP{} Ratio: ×{:.2}",
                                                    op + 1,
                                                    snapped
                                                ));
                                            }
                                        }
                                    }
                                    None => {}
                                }
                            }
                        }
                    }

                    if n_resp.drag_stopped() && cfg.node_drag.as_ref().is_some_and(|d| d.op == op) {
                        cfg.node_drag = None;
                        ctx.end_undo_gesture();
                    }
                }

                // Clear any focus-interrupted node or stem drag cleanly
                if (cfg.node_drag.is_some() || cfg.stem_drag.is_some())
                    && !ui.input(|i| i.pointer.primary_down())
                {
                    cfg.node_drag = None;
                    cfg.stem_drag = None;
                    ctx.end_undo_gesture();
                }

                // Determine active focus operator & causal highlight mask
                let focus_op = pill_hover_op
                    .or(node_hovered_op)
                    .or(cfg.isolated_op)
                    .or(external_hovered_op);
                let causal_mask_from_stem = hovered_stem_now
                    .as_ref()
                    .map(|s| s.causal_ops)
                    .or_else(|| cfg.stem_drag.as_ref().map(|sd| (1 << sd.carrier_op) | (1 << sd.owner_op)));

                // =========================================================================
                // Paint Dual-Pane Background, Shared Harmonic Grid, Axis Divider
                // =========================================================================
                let painter = ui.painter_at(canvas_rect);
                painter.rect_filled(
                    canvas_rect,
                    CornerRadius::same(5),
                    Color32::from_rgb(12, 15, 20),
                );
                painter.rect_filled(
                    divider_rect,
                    CornerRadius::ZERO,
                    Color32::from_rgb(20, 24, 32),
                );
                painter.rect_stroke(
                    canvas_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0, Color32::from_rgb(50, 60, 74)),
                    egui::StrokeKind::Inside,
                );

                // Tier labels on left margin of upper tree
                let tier_labels = ["C", "M1", "M2", "M3"];
                for d in 0u8..=layout.max_depth {
                    let ty = layout.tier_ys[usize::from(d)];
                    painter.line_segment(
                        [Pos2::new(tree_plot.left(), ty), Pos2::new(tree_plot.right(), ty)],
                        Stroke::new(0.6, Color32::from_rgba_unmultiplied(110, 125, 145, 28)),
                    );
                    painter.text(
                        Pos2::new(tree_rect.left() + 6.0, ty),
                        egui::Align2::LEFT_CENTER,
                        tier_labels[usize::from(d)],
                        egui::FontId::monospace(8.5),
                        Color32::from_gray(125),
                    );
                }

                // Shared vertical harmonic gridlines across BOTH panes
                let grid_ratios: &[(f32, bool)] = &[
                    (0.5, true),
                    (1.0, true),
                    (2.0, true),
                    (3.0, false),
                    (4.0, true),
                    (6.0, false),
                    (8.0, true),
                    (16.0, true),
                    (32.0, true),
                ];
                let mut last_lbl_x = f32::NEG_INFINITY;
                for &(r, major) in grid_ratios {
                    let gx = ratio_to_px(r);
                    let stroke = Stroke::new(
                        if major { 0.85 } else { 0.55 },
                        color_with_alpha(COLOR_MUTED, if major { 0.25 } else { 0.12 }),
                    );
                    painter.line_segment(
                        [Pos2::new(gx, tree_rect.top()), Pos2::new(gx, spec_rect.bottom())],
                        stroke,
                    );
                    if (major || (gx - last_lbl_x >= 38.0)) && (gx - last_lbl_x >= 28.0) {
                        last_lbl_x = gx;
                        let txt = if cfg.show_hz_axis {
                            format_hz_short(r * f0)
                        } else if r < 1.0 {
                            "0.5×".to_string()
                        } else {
                            format!("{}×", r.round() as u32)
                        };
                        painter.text(
                            Pos2::new(gx, divider_rect.center().y),
                            egui::Align2::CENTER_CENTER,
                            txt,
                            egui::FontId::monospace(8.5),
                            if (r - 1.0).abs() < 0.01 {
                                Color32::from_rgb(175, 215, 250)
                            } else {
                                Color32::from_gray(155)
                            },
                        );
                    }
                }

                // Subtle harmonicity pill on top-right of tree pane
                let h_class = classify_signal_tree_harmonicity(&visible_stems);
                let (h_lbl, h_col) = match h_class {
                    HarmonicityClass::Harmonic => ("Harmonic", Color32::from_rgb(95, 205, 165)),
                    HarmonicityClass::DetunedChorus => ("Detuned", Color32::from_rgb(245, 195, 85)),
                    HarmonicityClass::Inharmonic => ("Inharmonic", Color32::from_rgb(235, 130, 120)),
                };
                painter.text(
                    Pos2::new(tree_rect.right() - 6.0, tree_rect.top() + 3.0),
                    egui::Align2::RIGHT_TOP,
                    h_lbl,
                    egui::FontId::monospace(8.5),
                    color_with_alpha(h_col, 0.88),
                );

                // =========================================================================
                // Optional Algorithm Hover-Preview Ghost & A/B Diff Ghost Overlays
                // =========================================================================
                if let Some(preview_idx) = cfg.preview_algo.filter(|&a| a != st.algorithm()) {
                    let preview_layout = compute_signal_tree_layout(
                        &st,
                        Some(preview_idx),
                        ref_note,
                        ref_vel,
                        op_amps,
                        [
                            tree_plot.left(),
                            tree_plot.top(),
                            tree_plot.right(),
                            tree_plot.bottom(),
                        ],
                        [node_w, node_h],
                    );
                    for edge in &preview_layout.edges {
                        let s = Pos2::new(edge.start[0], edge.start[1]);
                        let e = Pos2::new(edge.end[0], edge.end[1]);
                        draw_dashed_polyline(
                            &painter,
                            &[s, e],
                            Stroke::new(1.3, color_with_alpha(OP_COLORS[usize::from(edge.src)], 0.50)),
                            4.0,
                            3.0,
                        );
                    }
                    for n in &preview_layout.nodes {
                        let r = Rect::from_min_max(
                            Pos2::new(n.rect[0], n.rect[1]),
                            Pos2::new(n.rect[2], n.rect[3]),
                        );
                        painter.rect_stroke(
                            r,
                            CornerRadius::same(if n.is_carrier { 2 } else { 10 }),
                            Stroke::new(1.2, color_with_alpha(OP_COLORS[usize::from(n.op)], 0.55)),
                            egui::StrokeKind::Inside,
                        );
                    }
                }

                if diff_active {
                    if let Some(other_st) = ctx.ab_other_state() {
                        let other_amps = std::array::from_fn::<f32, 4, _>(|i| {
                            effective_op_level(other_st, i as u8, ref_note, ref_vel)
                        });
                        let diff_layout = compute_signal_tree_layout(
                            other_st,
                            None,
                            ref_note,
                            ref_vel,
                            other_amps,
                            [
                                tree_plot.left(),
                                tree_plot.top(),
                                tree_plot.right(),
                                tree_plot.bottom(),
                            ],
                            [node_w, node_h],
                        );
                        for i in 0..4 {
                            let cur_r = out.node_rects[i];
                            let gr = Rect::from_min_max(
                                Pos2::new(diff_layout.nodes[i].rect[0], diff_layout.nodes[i].rect[1]),
                                Pos2::new(diff_layout.nodes[i].rect[2], diff_layout.nodes[i].rect[3]),
                            );
                            if (gr.center() - cur_r.center()).length() > 1.5
                                || (eff_levels[i] - other_amps[i]).abs() > 0.02
                            {
                                let g_col = color_with_alpha(OP_COLORS[i], 0.45);
                                draw_dashed_polyline(
                                    &painter,
                                    &[gr.center(), cur_r.center()],
                                    Stroke::new(1.0, g_col),
                                    3.0,
                                    3.0,
                                );
                                painter.rect_stroke(
                                    gr,
                                    CornerRadius::same(if diff_layout.nodes[i].is_carrier { 2 } else { 10 }),
                                    Stroke::new(1.1, g_col),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                    }
                }

                // =========================================================================
                // Paint Tree Modulation Edges & Operator Nodes
                // =========================================================================
                for edge in &layout.edges {
                    let col = OP_COLORS[usize::from(edge.src)];
                    let highlighted = match (focus_op, causal_mask_from_stem) {
                        (_, Some(mask)) => {
                            (mask & (1 << edge.src)) != 0 && (mask & (1 << edge.dst)) != 0
                        }
                        (Some(fop), None) => edge.src == fop || edge.dst == fop,
                        (None, None) => true,
                    };
                    let base_alpha = if !edge.reachable {
                        0.20
                    } else if highlighted {
                        0.30 + 0.65 * edge.weight
                    } else {
                        0.12
                    };
                    let stroke_w = if !edge.reachable {
                        1.1
                    } else {
                        1.1 + 2.1 * edge.weight
                    };
                    let p0 = Pos2::new(edge.start[0], edge.start[1]);
                    let p3 = Pos2::new(edge.end[0], edge.end[1]);
                    let mid_y = (p0.y + p3.y) * 0.5;
                    let bez = egui::epaint::CubicBezierShape::from_points_stroke(
                        [p0, Pos2::new(p0.x, mid_y), Pos2::new(p3.x, mid_y), p3],
                        false,
                        Color32::TRANSPARENT,
                        Stroke::new(stroke_w, color_with_alpha(col, base_alpha)),
                    );
                    if !edge.reachable {
                        let pts = bez.flatten(Some(0.5));
                        draw_dashed_polyline(
                            &painter,
                            &pts,
                            Stroke::new(stroke_w, color_with_alpha(col, base_alpha)),
                            4.0,
                            3.0,
                        );
                    } else {
                        painter.add(bez);
                    }
                    let dir = Vec2::new(p3.x - p0.x, p3.y - mid_y);
                    draw_arrowhead(
                        &painter,
                        p3,
                        if dir.length_sq() > 1e-3 { dir } else { Vec2::Y },
                        5.0,
                        color_with_alpha(col, base_alpha.max(0.35)),
                    );
                }

                // Vertical stem anchor tick down to axis if a node was nudged away from its ideal pitch X
                for (i, (&n, &op_col)) in layout.nodes.iter().zip(OP_COLORS.iter()).enumerate() {
                    let nr = out.node_rects[i];
                    if (nr.center().x - n.anchor_x).abs() > 2.5 {
                        painter.line_segment(
                            [
                                Pos2::new(nr.center().x, nr.bottom()),
                                Pos2::new(n.anchor_x, divider_rect.top()),
                            ],
                            Stroke::new(0.8, color_with_alpha(op_col, 0.40)),
                        );
                    }
                }

                // Operator Nodes
                for i in 0..4 {
                    let op = i as u8;
                    let n = &layout.nodes[i];
                    let nr = out.node_rects[i];
                    let col = OP_COLORS[i];
                    let enabled = st.param(RefaceDxParamId::OpEnabled(op)) != 0;
                    let fb_lvl = st.param(RefaceDxParamId::OpFeedbackLevel(op));
                    let fb_type = st.param(RefaceDxParamId::OpFeedbackType(op));
                    let is_sel = op == active_op;
                    let is_hov = node_states[i];

                    let highlighted = match (focus_op, causal_mask_from_stem) {
                        (_, Some(mask)) => (mask & (1 << op)) != 0,
                        (Some(fop), None) => fop == op,
                        (None, None) => true,
                    };
                    let dim_mul = if !enabled || !n.reachable {
                        0.42
                    } else if highlighted {
                        1.0
                    } else {
                        0.28
                    };

                    let radius = if n.is_carrier {
                        CornerRadius::same(2)
                    } else {
                        CornerRadius::same((nr.height() * 0.46).round() as u8)
                    };

                    painter.rect_filled(nr, radius, Color32::from_rgb(20, 25, 33));

                    // Internal fill bar scaled by op_amps[i]
                    let fill_frac = op_amps[i].clamp(0.0, 1.0);
                    if fill_frac > 0.01 {
                        let fill_w = (nr.width() - 2.0) * fill_frac;
                        let fill_rect = Rect::from_min_max(
                            Pos2::new(nr.left() + 1.0, nr.top() + 1.0),
                            Pos2::new(nr.left() + 1.0 + fill_w, nr.bottom() - 1.0),
                        );
                        painter.rect_filled(
                            fill_rect,
                            radius,
                            color_with_alpha(col, 0.24 * dim_mul),
                        );
                    }

                    let hw_glow = ctx.is_recently_hw_touched(&RefaceDxParamId::OpLevel(op))
                        .max(ctx.is_recently_hw_touched(&RefaceDxParamId::OpFreqCoarse(op)))
                        .max(ctx.is_recently_hw_touched(&RefaceDxParamId::OpFeedbackLevel(op)));
                    let border_col = if is_sel || is_hov {
                        Color32::WHITE
                    } else if hw_glow > 0.05 {
                        Color32::from_rgb(80, 235, 175)
                    } else {
                        color_with_alpha(col, 0.85 * dim_mul)
                    };
                    painter.rect_stroke(
                        nr,
                        radius,
                        Stroke::new(if is_sel || is_hov { 1.8 } else { 1.2 }, border_col),
                        egui::StrokeKind::Inside,
                    );

                    // Compact 1-cycle feedback scope in top-right of node
                    let scope_w = 18.0f32;
                    let scope_r = Rect::from_min_max(
                        Pos2::new(nr.right() - scope_w - 4.0, nr.top() + 4.0),
                        Pos2::new(nr.right() - 4.0, nr.top() + 14.0),
                    );
                    let cyc = sample_feedback_cycle(fb_type != 0, fb_lvl, 16);
                    let pts: Vec<Pos2> = cyc
                        .iter()
                        .enumerate()
                        .map(|(k, &v)| {
                            let fx = k as f32 / (cyc.len().saturating_sub(1).max(1) as f32);
                            let px = scope_r.left() + fx * scope_r.width();
                            let py = scope_r.center().y - v * (scope_r.height() * 0.42);
                            Pos2::new(px, py)
                        })
                        .collect();
                    painter.add(Shape::line(
                        pts,
                        Stroke::new(
                            1.0,
                            color_with_alpha(
                                if fb_lvl > 0 {
                                    if fb_type != 0 { COLOR_FB_SQUARE } else { COLOR_FB_SAW }
                                } else {
                                    col
                                },
                                0.9 * dim_mul,
                            ),
                        ),
                    ));

                    // Operator header & frequency text + optional Context Bank / MIDI Learn badge
                    let txt_col = if enabled {
                        color_with_alpha(Color32::WHITE, (0.45 + 0.55 * dim_mul).min(1.0))
                    } else {
                        Color32::from_gray(120)
                    };
                    let op_icon_col = color_with_alpha(col, (0.5 + 0.5 * dim_mul).min(1.0));
                    draw_op_shape_icon(
                        &painter,
                        Pos2::new(nr.left() + 8.5, nr.top() + 8.5),
                        6.0,
                        n.is_carrier,
                        op_icon_col,
                    );
                    painter.text(
                        Pos2::new(nr.left() + 14.5, nr.top() + 3.0),
                        egui::Align2::LEFT_TOP,
                        format!("{}", op + 1),
                        egui::FontId::monospace(9.5),
                        op_icon_col,
                    );
                    if let Some(badge) = ctx.binding_badge_for(device, &RefaceDxParamId::OpLevel(op)) {
                        painter.text(
                            Pos2::new(nr.right() - 4.0, nr.bottom() - 3.0),
                            egui::Align2::RIGHT_BOTTOM,
                            format_binding_badge(badge),
                            egui::FontId::monospace(7.5),
                            Color32::from_rgb(245, 200, 95),
                        );
                    }

                    let freq_str = format_op_freq_compact(
                        st.param(RefaceDxParamId::OpFreqMode(op)),
                        st.param(RefaceDxParamId::OpFreqCoarse(op)),
                        st.param(RefaceDxParamId::OpFreqFine(op)),
                    );
                    let range_chevron = if n.out_of_range < 0 {
                        "<"
                    } else if n.out_of_range > 0 {
                        ">"
                    } else {
                        ""
                    };
                    painter.text(
                        Pos2::new(nr.left() + 5.0, nr.bottom() - 3.5),
                        egui::Align2::LEFT_BOTTOM,
                        format!("{range_chevron}{freq_str}"),
                        egui::FontId::monospace(9.0),
                        txt_col,
                    );

                    // Saw (+) vs Square (-) Feedback Pill above node when fb_level > 0
                    if fb_lvl > 0 {
                        let is_sq = fb_type != 0;
                        let pill_col = if is_sq { COLOR_FB_SQUARE } else { COLOR_FB_SAW };
                        let pill_txt = if is_sq {
                            format!("-{fb_lvl} SQ")
                        } else {
                            format!("+{fb_lvl} SAW")
                        };
                        let pill_center = Pos2::new(nr.center().x, nr.top() - 6.0);
                        let p_rect = Rect::from_center_size(pill_center, Vec2::new(46.0, 11.5));
                        painter.rect_filled(p_rect, CornerRadius::same(3), pill_col);
                        painter.text(
                            pill_center,
                            egui::Align2::CENTER_CENTER,
                            pill_txt,
                            egui::FontId::monospace(7.8),
                            Color32::WHITE,
                        );
                    }
                }

                // =========================================================================
                // Paint Lower Pane: Upward-Growing Analytical Chowning Spectrum
                // =========================================================================
                // Faint horizontal Y reference lines (Lin: 0.5, 1.0 | dB: -24, 0dB at top)
                let y_refs: &[(f32, &str)] = if cfg.db_scale {
                    &[(0.5, "-24"), (1.0, "0dB")]
                } else {
                    &[(0.5, ".5"), (1.0, "1.0")]
                };
                for &(frac, lbl) in y_refs {
                    let y = spec_plot.bottom() - frac * spec_plot.height();
                    painter.line_segment(
                        [Pos2::new(spec_rect.left(), y), Pos2::new(spec_rect.right(), y)],
                        Stroke::new(0.55, Color32::from_rgba_unmultiplied(120, 140, 165, 24)),
                    );
                    if !lbl.is_empty() {
                        painter.text(
                            Pos2::new(spec_rect.left() + 3.0, y),
                            egui::Align2::LEFT_CENTER,
                            lbl,
                            egui::FontId::monospace(8.0),
                            Color32::from_gray(110),
                        );
                    }
                }

                // Baseline
                painter.line_segment(
                    [
                        Pos2::new(spec_rect.left(), spec_plot.bottom()),
                        Pos2::new(spec_rect.right(), spec_plot.bottom()),
                    ],
                    Stroke::new(1.0, Color32::from_rgb(65, 76, 92)),
                );

                // Progressive disclosure mask for stems:
                // Default calm view = all full brightness, ZERO labels & ZERO arc brackets.
                // Isolated / hovered op = dims unrelated stems to 12% and shows minimal causal arc brackets.
                let arc_highlight_op = focus_op;
                for &(tip, ref stem, base_y) in &stem_draw_list {
                    let is_hovered_exact = hovered_stem_now.as_ref().is_some_and(|hs| {
                        (hs.freq_hz - stem.freq_hz).abs() < 0.1
                            && hs.owner_op == stem.owner_op
                            && hs.carrier_op == stem.carrier_op
                    });
                    let stem_focused = match (focus_op, causal_mask_from_stem) {
                        (_, Some(mask)) => {
                            is_hovered_exact || (stem.causal_ops & mask) == stem.causal_ops
                        }
                        (Some(fop), None) => (stem.causal_ops & (1u8 << fop)) != 0,
                        (None, None) => true,
                    };
                    let alpha = if is_hovered_exact {
                        1.0
                    } else if stem_focused {
                        0.88
                    } else {
                        0.12
                    };

                    let col = match stem.kind {
                        StemKind::Carrier => OP_COLORS[usize::from(stem.carrier_op)],
                        StemKind::DirectSideband | StemKind::CompoundSideband => {
                            OP_COLORS[usize::from(stem.owner_op)]
                        }
                    };
                    let draw_col = color_with_alpha(col, alpha);
                    let width = if is_hovered_exact {
                        2.5
                    } else if stem.kind == StemKind::Carrier {
                        2.1
                    } else {
                        1.5
                    };

                    if stem.is_foldover {
                        draw_dashed_polyline(
                            &painter,
                            &[Pos2::new(tip.x, base_y), tip],
                            Stroke::new(width, draw_col),
                            3.5,
                            2.5,
                        );
                        draw_hollow_diamond(&painter, tip, 4.0, Stroke::new(1.3, draw_col));
                    } else {
                        painter.line_segment(
                            [Pos2::new(tip.x, base_y), tip],
                            Stroke::new(width, draw_col),
                        );
                        match stem.kind {
                            StemKind::Carrier => {
                                let sq = Rect::from_center_size(tip, Vec2::splat(7.0));
                                painter.rect_filled(sq, CornerRadius::same(1), draw_col);
                            }
                            StemKind::DirectSideband => {
                                painter.circle_filled(tip, 3.2, draw_col);
                            }
                            StemKind::CompoundSideband => {
                                let sec_col = stem
                                    .secondary_op
                                    .map(|s| color_with_alpha(OP_COLORS[usize::from(s)], alpha))
                                    .unwrap_or(draw_col);
                                painter.circle(tip, 4.0, Color32::from_rgb(12, 15, 20), Stroke::new(1.4, sec_col));
                                painter.circle_filled(tip, 2.0, draw_col);
                            }
                        }
                    }

                    // Minimal causal arc bracket from carrier ratio to sideband ONLY when hovered/isolated
                    if (arc_highlight_op.is_some() && stem_focused || is_hovered_exact)
                        && stem.kind != StemKind::Carrier
                        && stem.amplitude_linear >= 0.05
                    {
                        let cx = ratio_to_px(stem.carrier_freq_ratio);
                        if (tip.x - cx).abs() > 6.0 {
                            let arc_y = spec_plot.top() + 3.0;
                            let steps = 10usize;
                            let mut pts = Vec::with_capacity(steps + 1);
                            let mid = 0.5 * (cx + tip.x);
                            let lift = ((tip.x - cx).abs() * 0.08).clamp(3.0, 9.0);
                            for k in 0..=steps {
                                let t = k as f32 / steps as f32;
                                let u = 1.0 - t;
                                let px = u * u * cx + 2.0 * u * t * mid + t * t * tip.x;
                                let py = u * u * tip.y + 2.0 * u * t * (arc_y - lift) + t * t * tip.y;
                                pts.push(Pos2::new(px, py.max(spec_rect.top() + 2.0)));
                            }
                            painter.add(Shape::line(
                                pts,
                                Stroke::new(0.85, color_with_alpha(col, 0.38)),
                            ));
                        }
                    }
                }

                // Full-height vertical alignment hairline during horizontal node or sideband drag
                let active_hairline = cfg
                    .node_drag
                    .as_ref()
                    .and_then(|d| d.hairline_x)
                    .or_else(|| cfg.stem_drag.as_ref().and_then(|d| d.hairline_x));
                if let Some(hx) = active_hairline {
                    painter.line_segment(
                        [Pos2::new(hx, tree_rect.top()), Pos2::new(hx, spec_rect.bottom())],
                        Stroke::new(1.2, Color32::from_rgba_unmultiplied(245, 250, 255, 195)),
                    );
                }

                ui.add_space(3.0);

                // =========================================================================
                // Fixed 1-Line Footer Bar (Zero Layout Shift)
                // =========================================================================
                let (footer_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, 18.0), Sense::hover());
                out.footer_rect = footer_rect;

                let footer_text = if let Some(ref nd) = cfg.node_drag {
                    nd.readout.clone().unwrap_or_else(|| {
                        format!(
                            "OP{} | Drag X Ratio (Ctrl Subtree, Shift Fine, Alt Detune) | Y Level",
                            nd.op + 1
                        )
                    })
                } else if let Some(ref sd) = cfg.stem_drag {
                    sd.readout
                        .clone()
                        .unwrap_or_else(|| format!("Pull OP{} stem", sd.owner_op + 1))
                } else if let Some(ref hs) = hovered_stem_now {
                    format_stem_footer(hs)
                } else if let Some(op) = focus_op {
                    let role = if active_algo.is_carrier(op + 1) {
                        "Carrier"
                    } else {
                        "Modulator"
                    };
                    let idx_i = amp_to_mod_index(op_amps[usize::from(op)]);
                    format!(
                        "OP {} [{role}]  |  eff {:.0}%  I={idx_i:.2}  |  X:Ratio  Y:Level  Wheel:FB  Dbl:Mute  Right-click:Quick",
                        op + 1,
                        eff_levels[usize::from(op)] * 100.0
                    )
                } else {
                    "Drag: X Ratio (Ctrl C:M, Shift Fine, Alt Det) | Y Lvl | Wheel FB | Pull stem | Dbl Mute"
                        .to_string()
                };

                let footer_col = if cfg.node_drag.is_some()
                    || cfg.stem_drag.is_some()
                    || hovered_stem_now.is_some()
                {
                    Color32::from_rgb(225, 240, 255)
                } else {
                    Color32::from_gray(155)
                };

                let f_painter = ui.painter_at(footer_rect);
                f_painter.rect_filled(
                    footer_rect,
                    CornerRadius::same(3),
                    Color32::from_rgb(15, 18, 24),
                );
                let galley = f_painter.layout_no_wrap(
                    footer_text,
                    egui::FontId::monospace(9.5),
                    footer_col,
                );
                f_painter.galley(
                    Pos2::new(footer_rect.left() + 6.0, footer_rect.top() + 2.5),
                    galley,
                    footer_col,
                );

                out.hovered_op = pill_hover_op.or(node_hovered_op);
            });
        });

    out.card_rect = frame_resp.response.rect;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use midi_host_core::{BindingBadge, HostPersistedState, MidiLearnEngine};
    use midi_host_ui::HostSessionState;

    #[allow(clippy::too_many_arguments)]
    fn run_tree_frame(
        egui_ctx: &egui::Context,
        dev: &RefaceDx,
        persisted: &mut HostPersistedState<RefaceDx>,
        learn: &mut MidiLearnEngine<RefaceDxParamId>,
        session: &mut HostSessionState<RefaceDxState>,
        cfg: &mut DxSignalTreeConfig,
        scrubber: f32,
        external_hovered: Option<u8>,
        momentary_diff: bool,
        events: Vec<egui::Event>,
        time: f64,
    ) -> (SignalTreeOutput, Vec<RefaceDxCmd>) {
        let mut status = String::new();
        let mut res = SignalTreeOutput::default();
        let mut cmds = Vec::new();
        let vp = Vec2::new(620.0, 560.0);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut out = egui_ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let mut hctx = HostUiContext::new(persisted, learn, 0, &mut status)
                    .with_session(session)
                    .with_hw_sync_feedback(
                        Some((RefaceDxParamId::OpLevel(0), std::time::Instant::now())),
                        Some(std::time::Instant::now()),
                    );
                res = render_pitch_aligned_signal_tree(
                    ui,
                    dev,
                    &mut hctx,
                    cfg,
                    1.5,
                    scrubber,
                    external_hovered,
                    momentary_diff,
                    580.0,
                    440.0,
                );
                cmds = hctx.pending_cmds;
            });
        });
        out.textures_delta.clear();
        (res, cmds)
    }

    #[test]
    fn helpers_and_config_resolution_cover_all_variants() {
        assert_eq!(format_binding_badge(BindingBadge::Learning), "LRN");
        assert_eq!(
            format_binding_badge(BindingBadge::Explicit {
                cc: 74,
                latched: true
            }),
            "CC74°"
        );
        assert_eq!(
            format_binding_badge(BindingBadge::ContextBank {
                slot: 3,
                cc: 23,
                latched: false,
            }),
            "B3°"
        );

        let mut stem = SignalTreeStem {
            freq_ratio: 2.5,
            freq_hz: 550.0,
            amplitude_linear: 0.42,
            amplitude_db: -7.5,
            kind: StemKind::DirectSideband,
            is_foldover: true,
            owner_op: 1,
            secondary_op: None,
            carrier_op: 0,
            carrier_freq_ratio: 1.0,
            sideband_order: 1,
            sideband_sign: -1,
            causal_ops: 0b0011,
            formula: "OP1 - OP2".to_string(),
        };
        assert!(format_stem_footer(&stem).contains("[Foldover]"));
        stem.is_foldover = false;
        assert!(!format_stem_footer(&stem).contains("[Foldover]"));

        let mut cfg = DxSignalTreeConfig {
            ref_pitch: RefPitchPreset::LastNote,
            ..Default::default()
        };
        assert_eq!(cfg.resolved_ref_note(Some(64)), 64);
        cfg.custom_ref_note = Some(48);
        assert_eq!(cfg.resolved_ref_note(Some(64)), 48);
        cfg.ref_pitch = RefPitchPreset::A3;
        cfg.follow_midi = false;
        assert_eq!(cfg.resolved_ref_note(None), 57);
    }

    #[test]
    fn signal_tree_covers_modes_ghosts_node_drags_wheel_dblclick_context_and_stems() {
        let dev = RefaceDx::new();
        let mut st = RefaceDxState::default();
        st.set_param(RefaceDxParamId::Algorithm, 3); // ALGO 4
        st.set_param(RefaceDxParamId::OpLevel(0), 120);
        st.set_param(RefaceDxParamId::OpLevel(1), 96);
        st.set_param(RefaceDxParamId::OpFeedbackLevel(1), 48);
        st.set_param(RefaceDxParamId::OpFeedbackType(1), 0); // Saw
        st.set_param(RefaceDxParamId::OpLevel(2), 88);
        st.set_param(RefaceDxParamId::OpFreqMode(2), 1);
        st.set_param(RefaceDxParamId::OpFreqCoarse(2), 0); // low Fixed Hz (< 0.5x chevron)
        st.set_param(RefaceDxParamId::OpFeedbackLevel(2), 64);
        st.set_param(RefaceDxParamId::OpFeedbackType(2), 1); // Square
        st.set_param(RefaceDxParamId::OpLevel(3), 80);
        st.set_param(RefaceDxParamId::OpFreqMode(3), 1);
        st.set_param(RefaceDxParamId::OpFreqCoarse(3), 3); // high Fixed Hz (> 32x chevron)
        st.set_param(RefaceDxParamId::OpFreqFine(3), 95);
        st.set_param(RefaceDxParamId::OpEnabled(3), 0); // disabled dashed dead branch

        let mut other = st.clone();
        other.set_param(RefaceDxParamId::OpFreqCoarse(1), 5);
        other.set_param(RefaceDxParamId::OpLevel(1), 40);

        let mut persisted = HostPersistedState::for_device(&dev, st);
        let mut learn = MidiLearnEngine::default();
        let mut session = HostSessionState::new();
        session.ab.slot_b = Some(other);

        // 1. Matrix render with dB, Hz axis, FirstOrder, foldovers hidden, preview_algo, diff ghosts, isolated op
        let mut cfg = DxSignalTreeConfig {
            db_scale: true,
            show_hz_axis: true,
            sideband_mode: SidebandMode::FirstOrder,
            show_foldovers: false,
            use_scrubber_levels: false,
            preview_algo: Some(5),
            show_ab_diff: true,
            isolated_op: Some(1),
            ..Default::default()
        };
        let egui_ctx = egui::Context::default();
        let (out1, _) = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            Some(0),
            true,
            vec![],
            0.0,
        );
        assert!(out1.card_rect.is_positive());

        // 2. Compound mode with Lin + Ratio + All active + node interactions
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpEnabled(3), 1);
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpFreqMode(3), 0);
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpFreqCoarse(3), 2);
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpFreqMode(2), 0);
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpFreqCoarse(2), 3);
        cfg = DxSignalTreeConfig::default();

        let (out2, _) = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            None,
            false,
            vec![],
            0.05,
        );

        // Hover node 1 + mouse wheel feedback step
        let op2_pt = out2.node_rects[1].center();
        let (_, wheel_cmds) = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            None,
            false,
            vec![
                egui::Event::PointerMoved(op2_pt),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, 12.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.10,
        );
        assert!(wheel_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::SetParams(_))));

        // Vertical drag on node 0 -> OpLevel(0)
        let op1_pt = out2.node_rects[0].center();
        let op1_up = Pos2::new(op1_pt.x, op1_pt.y - 30.0);
        let mut vert_cmds = Vec::new();
        for (k, evs) in [
            vec![
                egui::Event::PointerMoved(op1_pt),
                egui::Event::PointerButton {
                    pos: op1_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerMoved(op1_up)],
            vec![egui::Event::PointerButton {
                pos: op1_up,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, c) = run_tree_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut session,
                &mut cfg,
                0.25,
                None,
                false,
                evs,
                0.15 + k as f64 * 0.03,
            );
            vert_cmds.extend(c);
        }
        assert!(vert_cmds.iter().any(|c| matches!(
            c,
            RefaceDxCmd::SetParam {
                param: RefaceDxParamId::OpLevel(0),
                ..
            }
        )));

        // Double-click node 2 -> toggles OpEnabled(2)
        let op3_pt = out2.node_rects[2].center();
        let mut dbl_cmds = Vec::new();
        for (k, evs) in [
            vec![
                egui::Event::PointerMoved(op3_pt),
                egui::Event::PointerButton {
                    pos: op3_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerButton {
                pos: op3_pt,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos: op3_pt,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerButton {
                pos: op3_pt,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, c) = run_tree_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut session,
                &mut cfg,
                0.25,
                None,
                false,
                evs,
                0.30 + k as f64 * 0.02,
            );
            dbl_cmds.extend(c);
        }
        assert!(dbl_cmds.iter().any(|c| matches!(
            c,
            RefaceDxCmd::SetParam {
                param: RefaceDxParamId::OpEnabled(2),
                value: 0
            }
        )));

        // Hover Carrier stem & drag vertically -> OpLevel(0), plus hover Direct/Compound stems
        let carrier_tip = out2
            .stem_points
            .iter()
            .find(|(_, s)| s.kind == StemKind::Carrier)
            .map(|(p, _)| *p)
            .expect("carrier stem present");
        let _ = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            None,
            false,
            vec![egui::Event::PointerMoved(carrier_tip)],
            0.42,
        );
        let carrier_dn = Pos2::new(carrier_tip.x, carrier_tip.y + 35.0);
        let mut car_drag_cmds = Vec::new();
        for (k, evs) in [
            vec![egui::Event::PointerButton {
                pos: carrier_tip,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerMoved(carrier_dn)],
            vec![egui::Event::PointerButton {
                pos: carrier_dn,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, c) = run_tree_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut session,
                &mut cfg,
                0.25,
                None,
                false,
                evs,
                0.45 + k as f64 * 0.03,
            );
            car_drag_cmds.extend(c);
        }
        assert!(car_drag_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::SetParams(_))));

        #[allow(clippy::too_many_arguments)]
        fn click_at(
            egui_ctx: &egui::Context,
            dev: &RefaceDx,
            persisted: &mut HostPersistedState<RefaceDx>,
            learn: &mut MidiLearnEngine<RefaceDxParamId>,
            session: &mut HostSessionState<RefaceDxState>,
            cfg: &mut DxSignalTreeConfig,
            t_base: f64,
            pos: Pos2,
            mods: egui::Modifiers,
        ) -> (SignalTreeOutput, Vec<RefaceDxCmd>) {
            let mut last = SignalTreeOutput::default();
            let mut cmds = Vec::new();
            for (k, evs) in [
                vec![
                    egui::Event::ModifiersChanged(mods),
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: mods,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: mods,
                }],
                vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
            ]
            .into_iter()
            .enumerate()
            {
                let (o, c) = run_tree_frame(
                    egui_ctx,
                    dev,
                    persisted,
                    learn,
                    session,
                    cfg,
                    0.25,
                    None,
                    false,
                    evs,
                    t_base + k as f64 * 0.015,
                );
                last = o;
                cmds.extend(c);
            }
            (last, cmds)
        }

        #[allow(clippy::too_many_arguments)]
        fn open_ctx_menu(
            egui_ctx: &egui::Context,
            dev: &RefaceDx,
            persisted: &mut HostPersistedState<RefaceDx>,
            learn: &mut MidiLearnEngine<RefaceDxParamId>,
            session: &mut HostSessionState<RefaceDxState>,
            cfg: &mut DxSignalTreeConfig,
            op1_pt: Pos2,
            t_base: f64,
        ) -> SignalTreeOutput {
            let mut last = SignalTreeOutput::default();
            for (k, evs) in [
                vec![
                    egui::Event::PointerMoved(op1_pt),
                    egui::Event::PointerButton {
                        pos: op1_pt,
                        button: egui::PointerButton::Secondary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                vec![egui::Event::PointerButton {
                    pos: op1_pt,
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                vec![],
            ]
            .into_iter()
            .enumerate()
            {
                let (o, _) = run_tree_frame(
                    egui_ctx,
                    dev,
                    persisted,
                    learn,
                    session,
                    cfg,
                    0.25,
                    None,
                    false,
                    evs,
                    t_base + k as f64 * 0.015,
                );
                last = o;
            }
            last
        }

        // Quick-pick "0.5x Sub", "Fixed Hz", and Learn triggers
        let menu1 = open_ctx_menu(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            op1_pt,
            0.60,
        );
        let (_, qp_cmds) = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.64,
            menu1.ctx_menu_items[0].center(),
            egui::Modifiers::NONE,
        );
        assert!(qp_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::SetParams(_))));

        let menu2 = open_ctx_menu(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            op1_pt,
            0.70,
        );
        let (_, fix_cmds) = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.74,
            menu2.ctx_menu_items[1].center(),
            egui::Modifiers::NONE,
        );
        assert!(fix_cmds.iter().any(|c| matches!(
            c,
            RefaceDxCmd::SetParam {
                param: RefaceDxParamId::OpFreqMode(0),
                value: 1
            }
        )));

        let menu3 = open_ctx_menu(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            op1_pt,
            0.80,
        );
        let _ = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.84,
            menu3.ctx_menu_items[2].center(),
            egui::Modifiers::NONE,
        );
        assert_eq!(learn.armed_param(), Some(&RefaceDxParamId::OpFreqCoarse(0)));
        learn.cancel_learn();

        let menu4 = open_ctx_menu(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            op1_pt,
            0.90,
        );
        let _ = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.94,
            menu4.ctx_menu_items[3].center(),
            egui::Modifiers::NONE,
        );
        assert_eq!(
            learn.armed_param(),
            Some(&RefaceDxParamId::OpFeedbackLevel(0))
        );
        learn.cancel_learn();

        // Click Row A isolation pill + All button, and drag pill 0 -> pill 1 (Swap + Alt Copy)
        let (_, _) = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            1.00,
            out2.op_pills[0].center(),
            egui::Modifiers::NONE,
        );
        assert_eq!(cfg.isolated_op, Some(0));
        let (_, _) = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            1.05,
            out2.all_btn.center(),
            egui::Modifiers::NONE,
        );
        assert_eq!(cfg.isolated_op, None);

        let p0 = out2.op_pills[0].center();
        let p1 = out2.op_pills[1].center();
        let mut swap_cmds = Vec::new();
        for (k, evs) in [
            vec![
                egui::Event::PointerMoved(p0),
                egui::Event::PointerButton {
                    pos: p0,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerMoved(p1)],
            vec![egui::Event::PointerButton {
                pos: p1,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, c) = run_tree_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut session,
                &mut cfg,
                0.25,
                None,
                false,
                evs,
                1.10 + k as f64 * 0.02,
            );
            swap_cmds.extend(c);
        }
        assert!(swap_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::SwapOperators { a: 0, b: 1 })));

        let alt_mod = egui::Modifiers {
            alt: true,
            ..Default::default()
        };
        let mut copy_cmds = Vec::new();
        for (k, evs) in [
            vec![
                egui::Event::ModifiersChanged(alt_mod),
                egui::Event::PointerMoved(p0),
                egui::Event::PointerButton {
                    pos: p0,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: alt_mod,
                },
            ],
            vec![egui::Event::PointerMoved(p1)],
            vec![egui::Event::PointerButton {
                pos: p1,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: alt_mod,
            }],
            vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, c) = run_tree_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut session,
                &mut cfg,
                0.25,
                None,
                false,
                evs,
                1.20 + k as f64 * 0.02,
            );
            copy_cmds.extend(c);
        }
        assert!(copy_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::CopyOperator { src: 0, dst: 1 })));

        // Click all 8 Row B toggles
        for (idx, rect) in out2.row_b_btns.iter().enumerate() {
            let _ = click_at(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut session,
                &mut cfg,
                1.30 + idx as f64 * 0.04,
                rect.center(),
                egui::Modifiers::NONE,
            );
        }

        // Open ALGO selector popup, settle 1 frame, hover tile 11 (preview_algo), click tile 0, reopen & Shift+Click tile 11
        let _ = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            1.70,
            out2.algo_btn.center(),
            egui::Modifiers::NONE,
        );
        let (opened_algo, _) = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            None,
            false,
            vec![],
            1.73,
        );
        let tile11 = opened_algo.algo_tiles[11].center();
        let tile0 = opened_algo.algo_tiles[0].center();
        let _ = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            None,
            false,
            vec![egui::Event::PointerMoved(tile11)],
            1.74,
        );
        assert_eq!(cfg.preview_algo, Some(11));

        let (_, algo0_cmds) = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            1.78,
            tile0,
            egui::Modifiers::NONE,
        );
        assert!(algo0_cmds.contains(&RefaceDxCmd::SetAlgorithm(0)));

        let _ = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            1.90,
            out2.algo_btn.center(),
            egui::Modifiers::NONE,
        );
        let (opened_algo2, _) = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            None,
            false,
            vec![],
            1.96,
        );
        let shift_mod = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        let (_, role_cmds) = click_at(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            2.00,
            opened_algo2.algo_tiles[11].center(),
            shift_mod,
        );
        assert!(role_cmds.iter().any(|c| matches!(
            c,
            RefaceDxCmd::RoleSafeSwitchAlgorithm {
                target_algo: 11,
                ..
            }
        )));

        // Horizontal drag in Fixed Hz mode exercises fixed_hz_to_coarse_fine path in encode_op_freq_cmds
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpFreqMode(0), 1);
        persisted
            .device_state
            .set_param(RefaceDxParamId::OpFreqCoarse(0), 2);
        let (fixed_out, _) = run_tree_frame(
            &egui_ctx,
            &dev,
            &mut persisted,
            &mut learn,
            &mut session,
            &mut cfg,
            0.25,
            None,
            false,
            vec![],
            2.10,
        );
        let f0_pt = fixed_out.node_rects[0].center();
        let f0_right = Pos2::new(f0_pt.x + 50.0, f0_pt.y);
        let mut fixed_cmds = Vec::new();
        for (k, evs) in [
            vec![
                egui::Event::PointerMoved(f0_pt),
                egui::Event::PointerButton {
                    pos: f0_pt,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            vec![egui::Event::PointerMoved(f0_right)],
            vec![egui::Event::PointerButton {
                pos: f0_right,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
        ]
        .into_iter()
        .enumerate()
        {
            let (_, c) = run_tree_frame(
                &egui_ctx,
                &dev,
                &mut persisted,
                &mut learn,
                &mut session,
                &mut cfg,
                0.25,
                None,
                false,
                evs,
                2.15 + k as f64 * 0.02,
            );
            fixed_cmds.extend(c);
        }
        assert!(fixed_cmds
            .iter()
            .any(|c| matches!(c, RefaceDxCmd::SetParams(_))));
    }
}
