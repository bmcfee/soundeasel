//! Harmonic / Inharmonic Ratio & Chowning Sideband Ruler widget for the Yamaha Reface DX.

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use midi_host_ui::HostUiContext;

use crate::data::dx_algorithms;
use crate::dx::{RefaceDx, RefaceDxCmd, RefaceDxParamId};
use crate::dx_viz::{
    classify_harmonicity, compute_sidebands, evaluate_dx_envelopes_at, fixed_hz_to_coarse_fine,
    format_midi_note, format_op_freq_compact, midi_note_to_hz, operator_freq_hz,
    operator_ratio_relative_to_f0, ratio_to_coarse_fine, HarmonicityClass, OpParams,
    SidebandComponent, SidebandMode, DEFAULT_REF_F0_HZ,
};
use crate::ui::dx_algo_graph::{
    color_with_alpha, COLOR_CARRIER, COLOR_FEEDBACK, COLOR_MODULATOR, COLOR_MUTED,
};

/// Selectable reference fundamental pitch `f0` for the Ratio & Sideband Ruler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefPitchPreset {
    C2,
    A2,
    C3,
    A3,
    C4,
    A4,
    LastNote,
}

impl RefPitchPreset {
    pub const ALL: [Self; 7] = [
        Self::C2,
        Self::A2,
        Self::C3,
        Self::A3,
        Self::C4,
        Self::A4,
        Self::LastNote,
    ];

    /// Resolves this preset to a frequency in Hz (using `last_note` when `LastNote` is active).
    pub fn resolve_hz(self, last_note: Option<u8>) -> f32 {
        match self {
            Self::C2 => midi_note_to_hz(36),
            Self::A2 => 110.0,
            Self::C3 => midi_note_to_hz(48),
            Self::A3 => DEFAULT_REF_F0_HZ,
            Self::C4 => midi_note_to_hz(60),
            Self::A4 => 440.0,
            Self::LastNote => last_note.map(midi_note_to_hz).unwrap_or(DEFAULT_REF_F0_HZ),
        }
    }

    pub fn label(self, last_note: Option<u8>) -> String {
        match self {
            Self::C2 => "C2 (65 Hz)".to_string(),
            Self::A2 => "A2 (110 Hz)".to_string(),
            Self::C3 => "C3 (131 Hz)".to_string(),
            Self::A3 => "A3 (220 Hz)".to_string(),
            Self::C4 => "C4 (262 Hz)".to_string(),
            Self::A4 => "A4 (440 Hz)".to_string(),
            Self::LastNote => match last_note {
                Some(n) => format!("Last: {} ({:.0} Hz)", format_midi_note(n), midi_note_to_hz(n)),
                None => "Last Note (A3 220 Hz)".to_string(),
            },
        }
    }
}

/// Persistent UI configuration for the Ratio & Sideband Ruler strip.
#[derive(Clone, Debug)]
pub struct DxSidebandRulerConfig {
    pub ref_pitch: RefPitchPreset,
    /// `true` = evaluate operator levels at `scrubber_time_s`, `false` = static `Output Level / 127`.
    pub use_scrubber_levels: bool,
    pub sideband_mode: SidebandMode,
    pub show_foldovers: bool,
    /// `false` = Ratio (`×f0`) axis labels, `true` = Hz axis labels.
    pub show_hz_axis: bool,
    /// Frozen `[r_min, r_max]` during operator pin dragging to keep log-x mapping steady.
    drag_axis_lock: Option<(f32, f32)>,
}

impl Default for DxSidebandRulerConfig {
    fn default() -> Self {
        Self {
            ref_pitch: RefPitchPreset::A3,
            use_scrubber_levels: true,
            sideband_mode: SidebandMode::Compound,
            show_foldovers: true,
            show_hz_axis: false,
            drag_axis_lock: None,
        }
    }
}

/// Layout and hover metadata returned from [`render_sideband_ruler`].
#[derive(Clone, Copy, Debug)]
pub struct SidebandRulerOutput {
    pub card_rect: Rect,
    pub canvas_rect: Rect,
    pub pin_rects: [Rect; 4],
    pub hovered_op: Option<u8>,
}

impl Default for SidebandRulerOutput {
    fn default() -> Self {
        Self {
            card_rect: Rect::NOTHING,
            canvas_rect: Rect::NOTHING,
            pin_rects: [Rect::NOTHING; 4],
            hovered_op: None,
        }
    }
}

fn format_hz_short(hz: f32) -> String {
    if hz < 10.0 {
        format!("{hz:.1} Hz")
    } else if hz < 1000.0 {
        format!("{hz:.0} Hz")
    } else {
        format!("{:.1} kHz", hz / 1000.0)
    }
}

fn draw_hollow_diamond(painter: &egui::Painter, center: Pos2, radius: f32, stroke: Stroke) {
    let pts = vec![
        Pos2::new(center.x, center.y - radius),
        Pos2::new(center.x + radius, center.y),
        Pos2::new(center.x, center.y + radius),
        Pos2::new(center.x - radius, center.y),
    ];
    painter.add(Shape::convex_polygon(
        pts,
        Color32::from_rgb(13, 16, 21),
        stroke,
    ));
}

/// Renders the full-width **Harmonic / Inharmonic Ratio & Chowning Sideband Ruler** strip.
#[allow(clippy::too_many_arguments)]
pub fn render_sideband_ruler(
    ui: &mut egui::Ui,
    device: &RefaceDx,
    ctx: &mut HostUiContext<'_, RefaceDx>,
    cfg: &mut DxSidebandRulerConfig,
    note_hold_s: f32,
    scrubber_time_s: f32,
    external_hovered_op: Option<u8>,
    card_width: f32,
) -> SidebandRulerOutput {
    let st = ctx.device_state().clone();
    let algos = dx_algorithms();
    let active_algo = &algos.algorithms[usize::from(st.algorithm().min(11))];
    let active_op = st.active_op.min(3);
    let last_note = ctx.telemetry.last_note;
    let ref_f0_hz = cfg.ref_pitch.resolve_hz(last_note);

    let op_params = std::array::from_fn::<OpParams, 4, _>(|i| OpParams::from_state(&st, i as u8));
    let op_on = std::array::from_fn::<bool, 4, _>(|i| {
        st.param(RefaceDxParamId::OpEnabled(i as u8)) != 0
    });
    let op_levels = std::array::from_fn::<u8, 4, _>(|i| {
        st.param(RefaceDxParamId::OpLevel(i as u8))
    });
    let fb_levels = std::array::from_fn::<u8, 4, _>(|i| {
        st.param(RefaceDxParamId::OpFeedbackLevel(i as u8))
    });

    // Determine effective operator amplitudes (either live at scrubber or static Output Level)
    let op_amps: [f32; 4] = if cfg.use_scrubber_levels {
        let evals = evaluate_dx_envelopes_at(&st, note_hold_s, scrubber_time_s);
        std::array::from_fn(|i| evals[i].weighted_amp)
    } else {
        std::array::from_fn(|i| {
            if op_on[i] {
                f32::from(op_levels[i].min(127)) / 127.0
            } else {
                0.0
            }
        })
    };

    let sidebands = compute_sidebands(&st, active_algo, ref_f0_hz, op_amps, cfg.sideband_mode);
    let harmonicity = classify_harmonicity(&sidebands);

    // Subtle advisory warnings: sub-audible Fixed carrier (< 20 Hz) or active modulator feedback
    let mut sub_audible_fixed_carrier = false;
    let mut active_mod_feedback = false;
    for op in 0..4usize {
        if !op_on[op] || op_amps[op] <= 1e-4 {
            continue;
        }
        let is_car = active_algo.is_carrier((op + 1) as u8);
        if is_car && op_params[op].fixed_mode && operator_freq_hz(&op_params[op], ref_f0_hz) < 20.0
        {
            sub_audible_fixed_carrier = true;
        }
        if !is_car && fb_levels[op] > 0 {
            active_mod_feedback = true;
        }
    }

    // Compute dynamic log-ratio axis bounds (default 0.25x..32x, auto-expanding for Fixed ops within 20 Hz..20 kHz)
    let audible_min_r = (20.0 / ref_f0_hz).min(0.25);
    let audible_max_r = (20_000.0 / ref_f0_hz).max(32.0);
    let mut natural_min_r = 0.25f32;
    let mut natural_max_r = 32.0f32;
    for op in 0..4usize {
        if op_on[op] && op_params[op].fixed_mode {
            let r = operator_ratio_relative_to_f0(&op_params[op], ref_f0_hz);
            if r < natural_min_r {
                natural_min_r = (r * 0.85).clamp(audible_min_r, 0.25);
            }
            if r > natural_max_r {
                natural_max_r = (r * 1.15).clamp(32.0, audible_max_r);
            }
        }
    }
    let (r_min, r_max) = cfg.drag_axis_lock.unwrap_or((natural_min_r, natural_max_r));
    let ln_min = r_min.max(1e-4).ln();
    let ln_max = r_max.max(r_min + 1e-3).ln();
    let ln_span = (ln_max - ln_min).max(1e-4);

    let mut out = SidebandRulerOutput::default();
    let inner_w = (card_width - 20.0).max(260.0);

    let frame_resp = Frame::new()
        .fill(Color32::from_rgb(20, 23, 30))
        .stroke(Stroke::new(1.0, Color32::from_rgb(76, 118, 168).gamma_multiply(0.75)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                // ---- Controls & Status Strip ----
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(
                        RichText::new("RATIO & SIDEBAND RULER")
                            .strong()
                            .size(11.0)
                            .color(Color32::from_rgb(155, 205, 250)),
                    );

                    ui.separator();

                    egui::ComboBox::from_id_salt("dx_ruler_ref_pitch")
                        .selected_text(RichText::new(cfg.ref_pitch.label(last_note)).size(10.0))
                        .width(106.0)
                        .show_ui(ui, |ui| {
                            for preset in RefPitchPreset::ALL {
                                ui.selectable_value(
                                    &mut cfg.ref_pitch,
                                    preset,
                                    preset.label(last_note),
                                );
                            }
                        });

                    ui.separator();

                    if ui
                        .selectable_label(
                            cfg.use_scrubber_levels,
                            RichText::new("At Scrubber").size(10.0),
                        )
                        .on_hover_text(
                            "Drive modulation index and carrier gain from the Envelope Time Scrubber",
                        )
                        .clicked()
                    {
                        cfg.use_scrubber_levels = true;
                    }
                    if ui
                        .selectable_label(
                            !cfg.use_scrubber_levels,
                            RichText::new("Static Level").size(10.0),
                        )
                        .on_hover_text("Drive modulation index from static operator Output Levels")
                        .clicked()
                    {
                        cfg.use_scrubber_levels = false;
                    }

                    ui.separator();

                    if ui
                        .selectable_label(
                            cfg.sideband_mode == SidebandMode::FirstOrder,
                            RichText::new("1st-Order").size(10.0),
                        )
                        .on_hover_text("Show direct carrier ± n·modulator sidebands")
                        .clicked()
                    {
                        cfg.sideband_mode = SidebandMode::FirstOrder;
                    }
                    if ui
                        .selectable_label(
                            cfg.sideband_mode == SidebandMode::Compound,
                            RichText::new("Compound").size(10.0),
                        )
                        .on_hover_text("Include parallel & 2-hop serial combination tones")
                        .clicked()
                    {
                        cfg.sideband_mode = SidebandMode::Compound;
                    }

                    ui.checkbox(&mut cfg.show_foldovers, RichText::new("Foldovers").size(10.0))
                        .on_hover_text(
                            "Show phase-inverted negative-frequency reflections (hollow diamond tips)",
                        );

                    ui.separator();

                    if ui
                        .selectable_label(!cfg.show_hz_axis, RichText::new("Ratio (×f0)").size(10.0))
                        .clicked()
                    {
                        cfg.show_hz_axis = false;
                    }
                    if ui
                        .selectable_label(cfg.show_hz_axis, RichText::new("Hz").size(10.0))
                        .clicked()
                    {
                        cfg.show_hz_axis = true;
                    }

                    // Right-aligned harmonicity badge & advisory warnings
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (h_txt, h_col, h_tip) = match harmonicity {
                            HarmonicityClass::Harmonic => (
                                "Harmonic",
                                COLOR_CARRIER,
                                "Amplitude-weighted sidebands align within ±5 cents of integer harmonics",
                            ),
                            HarmonicityClass::DetunedChorus => (
                                "Chorus / Detuned",
                                COLOR_MODULATOR,
                                "Amplitude-weighted sidebands sit 5–30 cents off harmonics (chorus / beating)",
                            ),
                            HarmonicityClass::Inharmonic => (
                                "Inharmonic / Bell",
                                COLOR_FEEDBACK,
                                "Amplitude-weighted sidebands exceed 30 cents off harmonics (metallic / bell)",
                            ),
                        };
                        Frame::new()
                            .fill(color_with_alpha(h_col, 0.24))
                            .stroke(Stroke::new(1.0, h_col))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(6, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(h_txt)
                                        .strong()
                                        .size(10.0)
                                        .color(Color32::from_gray(242)),
                                );
                            })
                            .response
                            .on_hover_text(h_tip);

                        if sub_audible_fixed_carrier || active_mod_feedback {
                            let mut notes = Vec::new();
                            if sub_audible_fixed_carrier {
                                notes.push(
                                    "Active carrier in Fixed mode below 20 Hz (sub-audible / LFO rate).",
                                );
                            }
                            if active_mod_feedback {
                                notes.push(
                                    "Feedback is active on a modulator — self-PM adds harmonic overtones beyond pure sinusoidal Chowning sidebands.",
                                );
                            }
                            let warn_col = if sub_audible_fixed_carrier {
                                COLOR_FEEDBACK
                            } else {
                                COLOR_MODULATOR
                            };
                            Frame::new()
                                .fill(color_with_alpha(warn_col, 0.22))
                                .stroke(Stroke::new(1.0, warn_col))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(5, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("!").strong().monospace().size(10.0).color(warn_col),
                                    );
                                })
                                .response
                                .on_hover_text(notes.join("\n"));
                        }
                    });
                });

                ui.add_space(4.0);

                // ---- Ruler Canvas ----
                let canvas_h = 128.0f32;
                let (canvas_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, canvas_h), Sense::hover());
                out.canvas_rect = canvas_rect;

                let plot_left = canvas_rect.left() + 14.0;
                let plot_right = canvas_rect.right() - 14.0;
                let plot_w = (plot_right - plot_left).max(40.0);

                // Upper ~35% for operator frequency pins, lower ~65% for sideband stems + axis ticks
                let pin_band = Rect::from_min_max(
                    Pos2::new(plot_left, canvas_rect.top() + 3.0),
                    Pos2::new(plot_right, canvas_rect.top() + 45.0),
                );
                let stem_band = Rect::from_min_max(
                    Pos2::new(plot_left, pin_band.bottom() + 2.0),
                    Pos2::new(plot_right, canvas_rect.bottom() - 17.0),
                );
                let axis_y = canvas_rect.bottom() - 8.5;

                let ratio_to_x = |ratio: f32| -> f32 {
                    let r = ratio.clamp(r_min, r_max);
                    let u = ((r.ln() - ln_min) / ln_span).clamp(0.0, 1.0);
                    plot_left + u * plot_w
                };
                let x_to_ratio = |px: f32| -> f32 {
                    let u = ((px - plot_left) / plot_w).clamp(0.0, 1.0);
                    (ln_min + u * ln_span).exp()
                };

                // Compute true operator pin positions and collision-avoided label X positions
                let op_ratios = std::array::from_fn::<f32, 4, _>(|i| {
                    operator_ratio_relative_to_f0(&op_params[i], ref_f0_hz)
                });
                let pin_xs = std::array::from_fn::<f32, 4, _>(|i| ratio_to_x(op_ratios[i]));
                let pin_marker_y = pin_band.bottom() - 9.0;
                let label_y = pin_band.top() + 10.0;

                // Horizontal collision avoidance for the 4 pin labels
                let mut order: [usize; 4] = [0, 1, 2, 3];
                order.sort_by(|&a, &b| pin_xs[a].total_cmp(&pin_xs[b]));
                let min_label_sep = (plot_w * 0.14).clamp(58.0, 82.0);
                let mut label_xs = pin_xs;
                let half_lbl = min_label_sep * 0.48;
                for pass in 0..3 {
                    let _ = pass;
                    for k in 0..3 {
                        let a = order[k];
                        let b = order[k + 1];
                        let overlap = min_label_sep - (label_xs[b] - label_xs[a]);
                        if overlap > 0.0 {
                            label_xs[a] -= overlap * 0.5;
                            label_xs[b] += overlap * 0.5;
                        }
                    }
                    for &idx in &order {
                        label_xs[idx] = label_xs[idx].clamp(plot_left + half_lbl, plot_right - half_lbl);
                    }
                }

                // ---- Per-Pin Direct Manipulation ----
                let mut local_hovered_op: Option<u8> = None;
                let mut any_pin_dragged = false;

                for op in 0u8..4u8 {
                    let i = usize::from(op);
                    let marker_rect = Rect::from_center_size(
                        Pos2::new(pin_xs[i], pin_marker_y),
                        Vec2::new(18.0, 18.0),
                    );
                    let label_rect = Rect::from_center_size(
                        Pos2::new(label_xs[i], label_y),
                        Vec2::new(min_label_sep.min(76.0), 16.0),
                    );
                    let hit_rect = marker_rect.union(label_rect);
                    out.pin_rects[i] = marker_rect;

                    let pin_id = ui.scope_id().with(("dx_ruler_pin", op));
                    let resp = ui.interact(hit_rect, pin_id, Sense::click_and_drag());

                    if resp.hovered() || resp.dragged() {
                        local_hovered_op = Some(op);
                    }
                    if resp.clicked() {
                        ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                        ctx.unlatch_context_bank();
                    }

                    let op_p = op_params[i];
                    if resp.drag_started() {
                        cfg.drag_axis_lock = Some((r_min, r_max));
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(pin_id, f32::from(op_p.detune)));
                    }
                    if resp.dragged() {
                        any_pin_dragged = true;
                        let mods = ui.input(|inp| inp.modifiers);
                        if mods.alt {
                            // Alt + drag adjusts OP Freq. Detune (-64..+63)
                            let acc = ui
                                .ctx()
                                .data(|d| d.get_temp::<f32>(pin_id))
                                .unwrap_or(f32::from(op_p.detune));
                            let next = (acc + resp.drag_delta().x * 0.5).clamp(0.0, 127.0);
                            ui.ctx().data_mut(|d| d.insert_temp(pin_id, next));
                            let new_dt = next.round() as u8;
                            if new_dt != op_p.detune {
                                let p = RefaceDxParamId::OpDetune(op);
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: p,
                                    value: new_dt,
                                });
                                ctx.unlatch_param(device, &p);
                                ctx.set_status(format!(
                                    "OP {} Detune: {:+}",
                                    op + 1,
                                    i16::from(new_dt) - 64
                                ));
                            }
                        } else if let Some(ptr) = resp.interact_pointer_pos() {
                            let target_ratio = x_to_ratio(ptr.x);
                            let (new_c, new_f) = if op_p.fixed_mode {
                                fixed_hz_to_coarse_fine(target_ratio * ref_f0_hz)
                            } else {
                                // Default drag snaps to integer ratios (0.5, 1..31); Shift = continuous
                                ratio_to_coarse_fine(target_ratio, !mods.shift)
                            };
                            if new_c != op_p.coarse {
                                let p = RefaceDxParamId::OpFreqCoarse(op);
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: p,
                                    value: new_c,
                                });
                                ctx.unlatch_param(device, &p);
                            }
                            if new_f != op_p.fine {
                                let p = RefaceDxParamId::OpFreqFine(op);
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: p,
                                    value: new_f,
                                });
                                ctx.unlatch_param(device, &p);
                            }
                        }
                    } else if resp.drag_stopped() {
                        ui.ctx().data_mut(|d| d.remove_temp::<f32>(pin_id));
                    }

                    // Right-click MIDI Learn chrome for OpFreqCoarse + quick Ratio/Fixed toggle
                    let coarse_param = RefaceDxParamId::OpFreqCoarse(op);
                    let mut toggle_mode = false;
                    let reset_coarse =
                        ctx.attach_learn_context_menu(device, &resp, &coarse_param, |ui| {
                            ui.separator();
                            let lbl = if op_p.fixed_mode {
                                format!("Switch OP {} to Ratio Mode", op + 1)
                            } else {
                                format!("Switch OP {} to Fixed (Hz) Mode", op + 1)
                            };
                            if ui.button(lbl).clicked() {
                                toggle_mode = true;
                                ui.close();
                            }
                        });
                    if reset_coarse {
                        ctx.push_cmd(RefaceDxCmd::SetParam {
                            param: coarse_param,
                            value: coarse_param.default_value(),
                        });
                    }
                    if toggle_mode {
                        let mp = RefaceDxParamId::OpFreqMode(op);
                        ctx.push_cmd(RefaceDxCmd::SetParam {
                            param: mp,
                            value: u8::from(!op_p.fixed_mode),
                        });
                        ctx.unlatch_param(device, &mp);
                    }

                    let hz = operator_freq_hz(&op_p, ref_f0_hz);
                    let freq_str = format_op_freq_compact(
                        u8::from(op_p.fixed_mode),
                        op_p.coarse,
                        op_p.fine,
                    );
                    let dt = op_p.signed_detune();
                    let mode_tip = if op_p.fixed_mode {
                        "Drag: Fixed Hz • Alt+Drag: Detune"
                    } else {
                        "Drag: Snap Ratio (0.5, 1..31) • Shift+Drag: Continuous Ratio • Alt+Drag: Detune"
                    };
                    resp.on_hover_text(format!(
                        "OP {} ({}) | {freq_str} ({}) | Detune {dt:+}\nClick: Select • {mode_tip} • Right-click: MIDI Learn / Ratio↔Fixed",
                        op + 1,
                        if active_algo.is_carrier(op + 1) {
                            "Carrier"
                        } else {
                            "Modulator"
                        },
                        format_hz_short(hz)
                    ));
                }

                if !any_pin_dragged {
                    cfg.drag_axis_lock = None;
                }

                out.hovered_op = local_hovered_op;
                let focus_hover = local_hovered_op.or(external_hovered_op);

                // ---- Paint Background & Reference Harmonic Grid ----
                let painter = ui.painter_at(canvas_rect);
                painter.rect_filled(canvas_rect, CornerRadius::same(5), Color32::from_rgb(13, 16, 21));
                painter.rect_filled(
                    Rect::from_min_max(
                        canvas_rect.min,
                        Pos2::new(canvas_rect.right(), pin_band.bottom() + 1.0),
                    ),
                    CornerRadius {
                        nw: 5,
                        ne: 5,
                        sw: 0,
                        se: 0,
                    },
                    Color32::from_rgb(17, 21, 28),
                );
                painter.line_segment(
                    [
                        Pos2::new(canvas_rect.left(), pin_band.bottom() + 1.0),
                        Pos2::new(canvas_rect.right(), pin_band.bottom() + 1.0),
                    ],
                    Stroke::new(1.0, Color32::from_rgb(42, 52, 66)),
                );
                painter.rect_stroke(
                    canvas_rect,
                    CornerRadius::same(5),
                    Stroke::new(1.0, Color32::from_rgb(48, 58, 72)),
                    egui::StrokeKind::Inside,
                );

                // Integer harmonic ticks 1..=16 + subharmonic 0.5 + octaves up to 32
                let mut ticks: Vec<(f32, bool)> = vec![(0.5, true)];
                for k in 1u32..=16u32 {
                    let is_oct = k.is_power_of_two();
                    ticks.push((k as f32, is_oct));
                }
                ticks.push((32.0, true));

                let mut last_lbl_x = f32::NEG_INFINITY;
                for (r, is_oct) in ticks {
                    if r < r_min * 0.99 || r > r_max * 1.01 {
                        continue;
                    }
                    let tx = ratio_to_x(r);
                    let stroke = if is_oct {
                        Stroke::new(0.9, Color32::from_rgba_unmultiplied(140, 165, 195, 58))
                    } else {
                        Stroke::new(0.6, Color32::from_rgba_unmultiplied(110, 130, 155, 24))
                    };
                    painter.line_segment(
                        [Pos2::new(tx, stem_band.top()), Pos2::new(tx, stem_band.bottom())],
                        stroke,
                    );
                    if is_oct && (tx - last_lbl_x >= 32.0) {
                        last_lbl_x = tx;
                        let lbl = if cfg.show_hz_axis {
                            format_hz_short(r * ref_f0_hz)
                        } else if r < 1.0 {
                            "0.5×".to_string()
                        } else {
                            format!("{}×", r.round() as u32)
                        };
                        painter.text(
                            Pos2::new(tx, axis_y),
                            egui::Align2::CENTER_CENTER,
                            lbl,
                            egui::FontId::monospace(8.5),
                            Color32::from_gray(155),
                        );
                    }
                }
                // Baseline at bottom of stem band
                painter.line_segment(
                    [
                        Pos2::new(plot_left, stem_band.bottom()),
                        Pos2::new(plot_right, stem_band.bottom()),
                    ],
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 145, 175, 70)),
                );

                // ---- Paint Chowning Sideband Stems & Hover Tooltip ----
                let visible_stems: Vec<&SidebandComponent> = sidebands
                    .iter()
                    .filter(|s| (cfg.show_foldovers || !s.folded) && s.ratio_to_f0 >= r_min * 0.95 && s.ratio_to_f0 <= r_max * 1.05)
                    .collect();

                let pointer_in_stems = ui
                    .input(|i| i.pointer.hover_pos())
                    .filter(|p| stem_band.expand(4.0).contains(*p));
                let mut hovered_stem: Option<(usize, Pos2)> = None;
                if let Some(ptr) = pointer_in_stems {
                    let mut best_dist = 9.0f32;
                    for (idx, s) in visible_stems.iter().enumerate() {
                        let sx = ratio_to_x(s.ratio_to_f0);
                        let dx = (ptr.x - sx).abs();
                        if dx < best_dist {
                            best_dist = dx;
                            let h = s.amplitude.clamp(0.0, 1.0).sqrt() * (stem_band.height() - 6.0);
                            hovered_stem = Some((idx, Pos2::new(sx, stem_band.bottom() - h)));
                        }
                    }
                }

                let stem_max_h = (stem_band.height() - 6.0).max(8.0);
                for (idx, s) in visible_stems.iter().enumerate() {
                    let sx = ratio_to_x(s.ratio_to_f0);
                    let h = s.amplitude.clamp(0.0, 1.0).sqrt() * stem_max_h;
                    let tip = Pos2::new(sx, stem_band.bottom() - h);

                    let abs_cents = s.cents_from_harmonic.abs();
                    let base_col = if abs_cents <= 5.0 {
                        Color32::from_rgb(108, 176, 232)
                    } else if abs_cents <= 30.0 {
                        COLOR_MODULATOR
                    } else {
                        Color32::from_rgb(0xE8, 0x52, 0x32)
                    };

                    let is_stem_hovered = hovered_stem.is_some_and(|(hi, _)| hi == idx);
                    let alpha = if is_stem_hovered {
                        1.0
                    } else if let Some(h_op) = focus_hover {
                        if s.carrier_op == h_op || s.source_mod_op == Some(h_op) {
                            1.0
                        } else {
                            0.25
                        }
                    } else {
                        0.85
                    };
                    let width = if is_stem_hovered {
                        2.4
                    } else if focus_hover.is_some_and(|h_op| s.carrier_op == h_op || s.source_mod_op == Some(h_op)) {
                        1.9
                    } else if s.source_mod_op.is_none() {
                        2.0
                    } else {
                        1.35
                    };
                    let col = if is_stem_hovered {
                        Color32::WHITE
                    } else {
                        color_with_alpha(base_col, alpha)
                    };

                    painter.line_segment([Pos2::new(sx, stem_band.bottom()), tip], Stroke::new(width, col));
                    if s.folded {
                        draw_hollow_diamond(&painter, tip, if is_stem_hovered { 4.2 } else { 3.3 }, Stroke::new(1.3, col));
                    } else {
                        painter.circle_filled(tip, if is_stem_hovered { 3.2 } else { 2.3 }, col);
                    }
                }

                // Render concise stem tooltip overlay when hovering near a sideband stem
                if let Some((idx, tip)) = hovered_stem {
                    let s = visible_stems[idx];
                    let src_desc = match s.source_mod_op {
                        Some(m) => format!("OP{} ± {}×OP{}", s.carrier_op + 1, s.order, m + 1),
                        None => format!("OP{} (carrier)", s.carrier_op + 1),
                    };
                    let fold_str = if s.folded { "Yes" } else { "No" };
                    let text = format!(
                        "{src_desc} → {:.2}× ({}) | Nearest: {}× ({:+.0}c) | Folded: {fold_str}",
                        s.ratio_to_f0,
                        format_hz_short(s.freq_hz),
                        s.nearest_harmonic,
                        s.cents_from_harmonic
                    );
                    let galley = painter.layout_no_wrap(
                        text,
                        egui::FontId::monospace(9.0),
                        Color32::WHITE,
                    );
                    let box_w = galley.size().x + 10.0;
                    let box_h = galley.size().y + 5.0;
                    let cx = tip.x.clamp(
                        canvas_rect.left() + box_w * 0.5 + 4.0,
                        canvas_rect.right() - box_w * 0.5 - 4.0,
                    );
                    let cy = (stem_band.top() + box_h * 0.5 + 2.0).min(tip.y - 10.0).max(stem_band.top() + box_h * 0.5 + 1.0);
                    let bg = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(box_w, box_h));
                    painter.rect_filled(
                        bg,
                        CornerRadius::same(3),
                        Color32::from_rgba_unmultiplied(16, 20, 28, 240),
                    );
                    painter.rect_stroke(
                        bg,
                        CornerRadius::same(3),
                        Stroke::new(1.0, Color32::from_rgb(120, 175, 230)),
                        egui::StrokeKind::Inside,
                    );
                    painter.galley(bg.min + Vec2::new(5.0, 2.5), galley, Color32::WHITE);
                }

                // ---- Paint Operator Frequency Pins (non-active first, active on top) ----
                let mut pin_draw_order: Vec<usize> =
                    (0..4usize).filter(|&i| i != usize::from(active_op)).collect();
                pin_draw_order.push(usize::from(active_op));

                for i in pin_draw_order {
                    let op = i as u8;
                    let is_car = active_algo.is_carrier(op + 1);
                    let enabled = op_on[i];
                    let lvl = op_levels[i];
                    let is_dim = !enabled || lvl == 0;
                    let is_active = op == active_op;
                    let is_hovered = focus_hover == Some(op);
                    let op_p = op_params[i];

                    let role_col = if is_car {
                        COLOR_CARRIER
                    } else {
                        COLOR_MODULATOR
                    };
                    let base_col = if is_dim { COLOR_MUTED } else { role_col };
                    let px = pin_xs[i];
                    let lx = label_xs[i];

                    // Vertical guideline down from pin into stem band
                    let guide_alpha = if is_active || is_hovered {
                        0.55
                    } else if is_dim {
                        0.15
                    } else {
                        0.28
                    };
                    painter.line_segment(
                        [Pos2::new(px, pin_marker_y + 5.0), Pos2::new(px, stem_band.bottom())],
                        Stroke::new(if is_active { 1.1 } else { 0.8 }, color_with_alpha(base_col, guide_alpha)),
                    );

                    // Leader line connecting label to true pin X when collision-shifted
                    if (lx - px).abs() > 2.0 {
                        painter.line_segment(
                            [Pos2::new(lx, label_y + 7.0), Pos2::new(px, pin_marker_y - 5.0)],
                            Stroke::new(0.8, color_with_alpha(base_col, 0.55)),
                        );
                    }

                    // Pin label pill
                    let dt = op_p.signed_detune();
                    let dt_mark = if dt != 0 {
                        format!("~{dt:+}")
                    } else {
                        String::new()
                    };
                    let lbl_txt = if op_p.fixed_mode {
                        format!(
                            "OP{} {}[F]{dt_mark}",
                            op + 1,
                            format_hz_short(operator_freq_hz(&op_p, ref_f0_hz)).replace(' ', "")
                        )
                    } else {
                        format!(
                            "OP{} {}{dt_mark}",
                            op + 1,
                            format_op_freq_compact(0, op_p.coarse, op_p.fine)
                        )
                    };
                    let txt_col = if is_dim {
                        color_with_alpha(COLOR_MUTED, 0.78)
                    } else if is_active || is_hovered {
                        Color32::WHITE
                    } else {
                        Color32::from_gray(220)
                    };
                    let galley =
                        painter.layout_no_wrap(lbl_txt, egui::FontId::monospace(8.5), txt_col);
                    let pill = Rect::from_center_size(
                        Pos2::new(lx, label_y),
                        galley.size() + Vec2::new(6.0, 3.0),
                    );
                    painter.rect_filled(
                        pill,
                        CornerRadius::same(3),
                        Color32::from_rgb(18, 22, 30),
                    );
                    painter.rect_filled(
                        pill,
                        CornerRadius::same(3),
                        color_with_alpha(base_col, if is_active { 0.28 } else { 0.14 }),
                    );
                    painter.rect_stroke(
                        pill,
                        CornerRadius::same(3),
                        Stroke::new(
                            if is_active { 1.3 } else { 0.8 },
                            if is_active {
                                Color32::WHITE
                            } else {
                                color_with_alpha(base_col, if is_dim { 0.40 } else { 0.75 })
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    painter.galley(pill.min + Vec2::new(3.0, 1.5), galley, txt_col);

                    // Pin marker shape: rounded square for carrier, pill/circle for modulator
                    let pin_center = Pos2::new(px, pin_marker_y);
                    let fill_col = color_with_alpha(base_col, if is_dim { 0.40 } else { 0.92 });
                    let ring_stroke = if is_active {
                        Stroke::new(2.0, Color32::WHITE)
                    } else if is_hovered {
                        Stroke::new(1.5, Color32::from_gray(230))
                    } else {
                        Stroke::new(1.0, Color32::from_rgb(13, 16, 21))
                    };
                    if is_car {
                        let sq = Rect::from_center_size(pin_center, Vec2::splat(10.5));
                        painter.rect_filled(sq, CornerRadius::same(2), fill_col);
                        painter.rect_stroke(
                            sq,
                            CornerRadius::same(2),
                            ring_stroke,
                            egui::StrokeKind::Outside,
                        );
                    } else {
                        painter.circle(pin_center, 5.5, fill_col, ring_stroke);
                    }
                }
            });
        });

    out.card_rect = frame_resp.response.rect;
    out
}
