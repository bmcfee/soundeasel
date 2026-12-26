//! Interactive `egui::Painter` graphic suite for the Yamaha Reface CS:
//! - Morphing Oscillator Signal-Flow Schematic + 2-Cycle Scope / 2D `Texture × Mod` Pad
//! - 18 dB/oct Filter Bode Plot + Coupled Harmonic Ruler with FEG excursion & 2D Cutoff×Res drag
//! - Coupled Dual-Trace `AEG / FEG` ADSR Envelope Plot with Time Scrubber & A/D/S/R handles
//! - Target-anchored LFO overlays & animated LFO sine strip
//! - Portamento Poly-8 / Mono-Glide threshold badge & Polymorphic Effect mini-plot
//! - 48×20 px Patch-Bank Micro-Glyphs

use std::f32::consts::TAU;

use egui::{
    Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use midi_host_ui::HostUiContext;

use crate::cs::{RefaceCs, RefaceCsCmd, RefaceCsParamId};
use crate::cs_viz::{
    compute_cs_spectrum, cs_eg_param_to_seconds, cs_eg_seconds_to_param, cs_filter_gain_db,
    cutoff_param_to_hz, evaluate_cs_envelopes_at, feg_cutoff_excursion_hz, hz_to_cutoff_param,
    is_lfo_audio_rate, is_near_self_oscillation, lfo_speed_to_hz, sample_cs_osc_cycles,
    sample_effect_plot, CsEffectPlot, CsEnvTrajectory, CsFxType, CsLfoAssign, CsOscType,
    CsSynthSnapshot, CS_CUTOFF_MAX_HZ, CS_CUTOFF_MIN_HZ,
};
use crate::data::cs_catalog;
use crate::ui::dx_sideband_ruler::RefPitchPreset;
use crate::viz_common::{
    color_with_alpha, draw_arrowhead, draw_dashed_polyline, draw_harmonic_grid,
    draw_scrubber_cursor, draw_spectral_stem, format_hz_short, format_time_short, freq_to_x,
    time_to_x, x_to_freq, x_to_time, COLOR_ALERT_VERMILION, COLOR_MUTED_SLATE, COLOR_PRIMARY_BLUE,
    COLOR_SECONDARY_AMBER,
};

/// Persistent configuration for the Reface CS interactive graphic workspace.
#[derive(Clone, Debug)]
pub struct CsVizConfig {
    pub ref_pitch: RefPitchPreset,
    pub show_pre_filter: bool,
    pub show_foldovers: bool,
    pub show_hz_axis: bool,
    pub env_log_time: bool,
    pub note_hold_s: f32,
    pub scrubber_time_s: f32,
    drag_t_total_lock: Option<f32>,
}

impl Default for CsVizConfig {
    fn default() -> Self {
        Self {
            ref_pitch: RefPitchPreset::A3,
            show_pre_filter: true,
            show_foldovers: true,
            show_hz_axis: true,
            env_log_time: true,
            note_hold_s: 1.5,
            scrubber_time_s: 0.25,
            drag_t_total_lock: None,
        }
    }
}

/// Interactive rects captured during rendering for layout/interaction verification tests.
#[derive(Clone, Copy, Debug)]
pub struct CsVizOutput {
    pub workspace_rect: Rect,
    pub osc_pad_rect: Rect,
    pub bode_rect: Rect,
    pub env_plot_rect: Rect,
    pub env_ruler_rect: Rect,
    pub env_handles: [Rect; 4],
}

impl Default for CsVizOutput {
    fn default() -> Self {
        Self {
            workspace_rect: Rect::NOTHING,
            osc_pad_rect: Rect::NOTHING,
            bode_rect: Rect::NOTHING,
            env_plot_rect: Rect::NOTHING,
            env_ruler_rect: Rect::NOTHING,
            env_handles: [Rect::NOTHING; 4],
        }
    }
}

/// Renders the persistent upper Reface CS graphic workspace:
/// - Left: Morphing Oscillator Schematic + 2-Cycle Scope / 2D `Texture × Mod` Pad
/// - Right: Filter Bode Plot + Coupled Harmonic Ruler (top) & Dual-Trace AEG/FEG Plot + Scrubber (bottom)
pub fn render_cs_viz_workspace(
    ui: &mut egui::Ui,
    device: &RefaceCs,
    ctx: &mut HostUiContext<'_, RefaceCs>,
    cfg: &mut CsVizConfig,
    avail_w: f32,
) -> CsVizOutput {
    let snap = CsSynthSnapshot::from_state(ctx.device_state());
    cfg.note_hold_s = cfg.note_hold_s.clamp(0.25, 4.0);
    let eval = evaluate_cs_envelopes_at(&snap, cfg.note_hold_s, cfg.scrubber_time_s);

    let mut out = CsVizOutput::default();
    let w = (avail_w - 14.0).max(260.0);

    let resp = if w >= 680.0 {
        let gap = 6.0f32;
        let left_w = ((w - gap) * 0.37).clamp(260.0, 350.0);
        let right_w = (w - gap - left_w).max(360.0);
        ui.horizontal_top(|ui| {
            out.osc_pad_rect = render_cs_osc_workspace(ui, device, ctx, &snap, left_w);
            ui.add_space(gap);
            ui.vertical(|ui| {
                out.bode_rect = render_cs_bode_and_ruler(
                    ui,
                    device,
                    ctx,
                    cfg,
                    &snap,
                    eval.effective_cutoff_hz,
                    right_w,
                );
                ui.add_space(4.0);
                let (plot_r, ruler_r, handles) =
                    render_cs_envelope_plot(ui, device, ctx, cfg, &snap, right_w);
                out.env_plot_rect = plot_r;
                out.env_ruler_rect = ruler_r;
                out.env_handles = handles;
            });
        })
        .response
    } else {
        ui.vertical(|ui| {
            out.osc_pad_rect = render_cs_osc_workspace(ui, device, ctx, &snap, w);
            ui.add_space(4.0);
            out.bode_rect =
                render_cs_bode_and_ruler(ui, device, ctx, cfg, &snap, eval.effective_cutoff_hz, w);
            ui.add_space(4.0);
            let (plot_r, ruler_r, handles) =
                render_cs_envelope_plot(ui, device, ctx, cfg, &snap, w);
            out.env_plot_rect = plot_r;
            out.env_ruler_rect = ruler_r;
            out.env_handles = handles;
        })
        .response
    };

    out.workspace_rect = resp.rect;
    out
}

/// Left card: Morphing Signal-Flow Schematic + 2-Cycle Pre-Filter Scope / 2D `Texture × Mod` Pad.
fn render_cs_osc_workspace(
    ui: &mut egui::Ui,
    device: &RefaceCs,
    ctx: &mut HostUiContext<'_, RefaceCs>,
    snap: &CsSynthSnapshot,
    card_width: f32,
) -> Rect {
    let catalog = cs_catalog();
    let osc_raw = ctx.device_state().param(RefaceCsParamId::OscType);
    let osc_meta = catalog.osc_type_labels.get(&osc_raw.to_string());
    let tex_lbl = osc_meta.map_or("Texture", |m| m.texture.as_str());
    let mod_lbl = osc_meta.map_or("Mod", |m| m.mod_text.as_str());
    let lfo_osc_active = snap.lfo_assign == CsLfoAssign::Osc && snap.lfo_depth > 0;

    let inner_w = (card_width - 18.0).max(210.0);
    let mut pad_rect_out = Rect::NOTHING;

    Frame::new()
        .fill(Color32::from_rgb(20, 24, 32))
        .stroke(Stroke::new(1.0, COLOR_PRIMARY_BLUE.gamma_multiply(0.65)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(9, 7))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("OSC — {}", snap.osc_type.short_label()))
                            .strong()
                            .size(11.0)
                            .color(COLOR_PRIMARY_BLUE),
                    );
                    if lfo_osc_active {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new("LFO→OSC")
                                    .monospace()
                                    .strong()
                                    .size(9.0)
                                    .color(COLOR_SECONDARY_AMBER),
                            );
                        });
                    }
                });
                ui.add_space(3.0);

                // ---- 1. Morphing Signal-Flow Schematic ----
                let (schem_rect, _) =
                    ui.allocate_exact_size(Vec2::new(inner_w, 54.0), Sense::hover());
                draw_osc_schematic(
                    &ui.painter_at(schem_rect),
                    schem_rect,
                    snap,
                    lfo_osc_active,
                );

                ui.add_space(4.0);

                // ---- 2. 2-Cycle Pre-Filter Scope + Interactive 2D Texture × Mod Pad ----
                let pad_h = 144.0f32;
                let (pad_rect, pad_resp) =
                    ui.allocate_exact_size(Vec2::new(inner_w, pad_h), Sense::click_and_drag());
                pad_rect_out = pad_rect;

                let pad_id = ui.scope_id().with("cs_osc_2d_pad");
                let cur_tex = snap.texture;
                let cur_mod = snap.mod_depth;

                if pad_resp.drag_started() {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(pad_id, (f32::from(cur_tex), f32::from(cur_mod))));
                }
                if pad_resp.dragged() {
                    let fine = ui.input(|i| i.modifiers.shift);
                    let (new_tex, new_mod) = if fine {
                        let (ax, ay) = ui
                            .ctx()
                            .data(|d| d.get_temp::<(f32, f32)>(pad_id))
                            .unwrap_or((f32::from(cur_tex), f32::from(cur_mod)));
                        let sx = (127.0 / pad_rect.width().max(1.0)) * 0.25;
                        let sy = (127.0 / pad_rect.height().max(1.0)) * 0.25;
                        let nx = (ax + pad_resp.drag_delta().x * sx).clamp(0.0, 127.0);
                        let ny = (ay - pad_resp.drag_delta().y * sy).clamp(0.0, 127.0);
                        ui.ctx().data_mut(|d| d.insert_temp(pad_id, (nx, ny)));
                        (nx.round() as u8, ny.round() as u8)
                    } else if let Some(ptr) = pad_resp.interact_pointer_pos() {
                        let ux = ((ptr.x - pad_rect.left()) / pad_rect.width().max(1.0))
                            .clamp(0.0, 1.0);
                        let uy = ((pad_rect.bottom() - ptr.y) / pad_rect.height().max(1.0))
                            .clamp(0.0, 1.0);
                        let nx = ux * 127.0;
                        let ny = uy * 127.0;
                        ui.ctx().data_mut(|d| d.insert_temp(pad_id, (nx, ny)));
                        (nx.round() as u8, ny.round() as u8)
                    } else {
                        (cur_tex, cur_mod)
                    };

                    if new_tex != cur_tex {
                        let p = RefaceCsParamId::OscTexture;
                        ctx.push_cmd(RefaceCsCmd::SetParam {
                            param: p,
                            value: new_tex,
                        });
                        ctx.unlatch_param(device, &p);
                    }
                    if new_mod != cur_mod {
                        let p = RefaceCsParamId::OscMod;
                        ctx.push_cmd(RefaceCsCmd::SetParam {
                            param: p,
                            value: new_mod,
                        });
                        ctx.unlatch_param(device, &p);
                    }
                } else if pad_resp.drag_stopped() {
                    ui.ctx().data_mut(|d| d.remove_temp::<(f32, f32)>(pad_id));
                }

                // Right-click MIDI Learn context menu for Texture & Mod
                let mut learn_mod = false;
                let mut clear_mod = false;
                let mut reset_mod = false;
                let has_mod_binding = ctx
                    .learn
                    .table
                    .find_by_param(&RefaceCsParamId::OscMod)
                    .is_some();
                let reset_tex = ctx.attach_learn_context_menu(
                    device,
                    &pad_resp,
                    &RefaceCsParamId::OscTexture,
                    Some("X Axis: OSC Texture"),
                    |ui| {
                        ui.separator();
                        ui.label(RichText::new("Y Axis: OSC Mod").size(10.0).weak());
                        if ui.button("Learn MIDI (OSC Mod)").clicked() {
                            learn_mod = true;
                            ui.close();
                        }
                        if ui
                            .add_enabled(has_mod_binding, egui::Button::new("Clear MIDI (OSC Mod)"))
                            .clicked()
                        {
                            clear_mod = true;
                            ui.close();
                        }
                        if ui.button("Reset OSC Mod").clicked() {
                            reset_mod = true;
                            ui.close();
                        }
                    },
                );
                if reset_tex {
                    let p = RefaceCsParamId::OscTexture;
                    ctx.push_cmd(RefaceCsCmd::SetParam {
                        param: p,
                        value: p.default_value(),
                    });
                }
                if learn_mod {
                    ctx.learn.arm_learn(RefaceCsParamId::OscMod);
                    ctx.set_status("MIDI Learn armed for OscMod — turn a MIDI knob or press Esc");
                }
                if clear_mod && ctx.learn.clear_param(&RefaceCsParamId::OscMod) {
                    ctx.persisted.midi_learn = ctx.learn.table.clone();
                }
                if reset_mod {
                    let p = RefaceCsParamId::OscMod;
                    ctx.push_cmd(RefaceCsCmd::SetParam {
                        param: p,
                        value: p.default_value(),
                    });
                    ctx.unlatch_param(device, &p);
                }

                pad_resp.clone().on_hover_text(format!(
                    "2-Cycle Pre-Filter Scope + 2D Pad\nX: {tex_lbl} ({cur_tex}) • Y: {mod_lbl} ({cur_mod})\nDrag 2D (Shift = 4× fine) • Right-click: MIDI Learn Texture/Mod"
                ));

                // Paint 2D pad background, grid, 2-cycle waveform, and crosshair
                let painter = ui.painter_at(pad_rect);
                painter.rect_filled(pad_rect, CornerRadius::same(4), Color32::from_rgb(13, 16, 21));
                painter.rect_stroke(
                    pad_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, Color32::from_rgb(48, 58, 74)),
                    egui::StrokeKind::Inside,
                );

                // Subtle 4x4 grid + center zero line
                for k in 1..4 {
                    let u = k as f32 / 4.0;
                    let gx = pad_rect.left() + u * pad_rect.width();
                    let gy = pad_rect.top() + u * pad_rect.height();
                    let a = if k == 2 { 0.24 } else { 0.11 };
                    painter.line_segment(
                        [Pos2::new(gx, pad_rect.top()), Pos2::new(gx, pad_rect.bottom())],
                        Stroke::new(0.7, color_with_alpha(COLOR_MUTED_SLATE, a)),
                    );
                    painter.line_segment(
                        [Pos2::new(pad_rect.left(), gy), Pos2::new(pad_rect.right(), gy)],
                        Stroke::new(0.7, color_with_alpha(COLOR_MUTED_SLATE, a)),
                    );
                }

                // 2-cycle pre-filter waveform
                let samples = sample_cs_osc_cycles(snap, 128);
                let wave_mid_y = pad_rect.center().y;
                let wave_amp = pad_rect.height() * 0.36;
                let wave_pts: Vec<Pos2> = samples
                    .iter()
                    .enumerate()
                    .map(|(i, &s)| {
                        let u = i as f32 / (samples.len().saturating_sub(1).max(1) as f32);
                        Pos2::new(
                            pad_rect.left() + 4.0 + u * (pad_rect.width() - 8.0),
                            wave_mid_y - s * wave_amp,
                        )
                    })
                    .collect();
                painter.add(Shape::line(
                    wave_pts,
                    Stroke::new(1.8, color_with_alpha(COLOR_PRIMARY_BLUE, 0.90)),
                ));

                // 2D Crosshair handle at (Texture, Mod)
                let hx = pad_rect.left() + (f32::from(cur_tex) / 127.0) * pad_rect.width();
                let hy = pad_rect.bottom() - (f32::from(cur_mod) / 127.0) * pad_rect.height();
                painter.line_segment(
                    [Pos2::new(hx, pad_rect.top()), Pos2::new(hx, pad_rect.bottom())],
                    Stroke::new(0.8, color_with_alpha(COLOR_SECONDARY_AMBER, 0.40)),
                );
                painter.line_segment(
                    [Pos2::new(pad_rect.left(), hy), Pos2::new(pad_rect.right(), hy)],
                    Stroke::new(0.8, color_with_alpha(COLOR_SECONDARY_AMBER, 0.40)),
                );
                painter.circle(
                    Pos2::new(hx, hy),
                    if pad_resp.dragged() { 6.5 } else { 5.2 },
                    COLOR_SECONDARY_AMBER,
                    Stroke::new(1.8, Color32::WHITE),
                );

                // Compact axis captions inside opaque dark rounded pills so dense waveforms never obscure text
                let paint_corner_pill = |anchor: Pos2, align: egui::Align2, text: String| {
                    let galley = painter.layout_no_wrap(
                        text,
                        egui::FontId::monospace(8.5),
                        Color32::from_gray(225),
                    );
                    let pad = Vec2::new(4.0, 2.0);
                    let size = galley.size() + pad * 2.0;
                    let min = match align {
                        egui::Align2::LEFT_TOP => anchor,
                        _ => Pos2::new(anchor.x - size.x, anchor.y - size.y),
                    };
                    let pill_rect = Rect::from_min_size(min, size);
                    painter.rect_filled(
                        pill_rect,
                        CornerRadius::same(3),
                        Color32::from_rgba_unmultiplied(13, 16, 21, 232),
                    );
                    painter.rect_stroke(
                        pill_rect,
                        CornerRadius::same(3),
                        Stroke::new(0.8, Color32::from_rgb(56, 68, 86)),
                        egui::StrokeKind::Inside,
                    );
                    painter.galley(pill_rect.min + pad, galley, Color32::from_gray(225));
                };
                paint_corner_pill(
                    Pos2::new(pad_rect.left() + 4.0, pad_rect.top() + 3.0),
                    egui::Align2::LEFT_TOP,
                    format!("Y: {mod_lbl} ({cur_mod})"),
                );
                paint_corner_pill(
                    Pos2::new(pad_rect.right() - 4.0, pad_rect.bottom() - 3.0),
                    egui::Align2::RIGHT_BOTTOM,
                    format!("X: {tex_lbl} ({cur_tex})"),
                );
            });
        });

    pad_rect_out
}

fn draw_osc_schematic(
    painter: &egui::Painter,
    rect: Rect,
    snap: &CsSynthSnapshot,
    lfo_osc_active: bool,
) {
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 16, 21));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(46, 56, 72)),
        egui::StrokeKind::Inside,
    );

    let draw_box = |r: Rect, title: &str, sub: &str, col: Color32, lfo_hit: bool| {
        painter.rect_filled(r, CornerRadius::same(4), color_with_alpha(col, 0.20));
        painter.rect_stroke(
            r,
            CornerRadius::same(4),
            Stroke::new(if lfo_hit { 2.0 } else { 1.2 }, col),
            egui::StrokeKind::Inside,
        );
        if lfo_hit {
            painter.rect_stroke(
                r.expand(2.0),
                CornerRadius::same(5),
                Stroke::new(1.4, COLOR_SECONDARY_AMBER),
                egui::StrokeKind::Outside,
            );
        }
        painter.text(
            Pos2::new(r.center().x, r.top() + 5.0),
            egui::Align2::CENTER_TOP,
            title,
            egui::FontId::monospace(8.5),
            Color32::WHITE,
        );
        if !sub.is_empty() {
            painter.text(
                Pos2::new(r.center().x, r.bottom() - 3.0),
                egui::Align2::CENTER_BOTTOM,
                sub,
                egui::FontId::monospace(7.5),
                Color32::from_gray(185),
            );
        }
    };

    let cy = rect.center().y;
    let w = rect.width();
    let x_out = rect.right() - 28.0;
    let out_pos = Pos2::new(x_out, cy);

    match snap.osc_type {
        CsOscType::MultiSaw => {
            let b_saw = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, rect.top() + 5.0),
                Vec2::new((w * 0.42).min(96.0), 21.0),
            );
            let b_sub = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, rect.bottom() - 26.0),
                Vec2::new((w * 0.42).min(96.0), 21.0),
            );
            let sum_c = Pos2::new(b_saw.right() + 26.0, cy);
            draw_box(
                b_saw,
                "5× SAW",
                "Mod:Detune",
                COLOR_PRIMARY_BLUE,
                lfo_osc_active,
            );
            draw_box(b_sub, "SUB -1oct", "Tex:Lvl", COLOR_SECONDARY_AMBER, false);
            painter.circle(
                sum_c,
                8.0,
                Color32::from_rgb(24, 30, 38),
                Stroke::new(1.2, COLOR_PRIMARY_BLUE),
            );
            painter.text(
                sum_c,
                egui::Align2::CENTER_CENTER,
                "+",
                egui::FontId::monospace(10.0),
                Color32::WHITE,
            );
            painter.line_segment(
                [
                    Pos2::new(b_saw.right(), b_saw.center().y),
                    Pos2::new(sum_c.x - 8.0, cy - 3.0),
                ],
                Stroke::new(1.2, COLOR_PRIMARY_BLUE),
            );
            painter.line_segment(
                [
                    Pos2::new(b_sub.right(), b_sub.center().y),
                    Pos2::new(sum_c.x - 8.0, cy + 3.0),
                ],
                Stroke::new(1.2, COLOR_SECONDARY_AMBER),
            );
            painter.line_segment(
                [Pos2::new(sum_c.x + 8.0, cy), Pos2::new(x_out - 4.0, cy)],
                Stroke::new(1.4, COLOR_PRIMARY_BLUE),
            );
            draw_arrowhead(
                painter,
                Pos2::new(x_out - 2.0, cy),
                Vec2::X,
                5.0,
                COLOR_PRIMARY_BLUE,
            );
        }
        CsOscType::Pulse => {
            let b_pwm = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, rect.top() + 5.0),
                Vec2::new((w * 0.42).min(96.0), 21.0),
            );
            let b_sq2 = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, rect.bottom() - 26.0),
                Vec2::new((w * 0.42).min(96.0), 21.0),
            );
            let sum_c = Pos2::new(b_pwm.right() + 26.0, cy);
            draw_box(
                b_pwm,
                "PWM",
                "Mod:Width",
                COLOR_PRIMARY_BLUE,
                lfo_osc_active,
            );
            draw_box(b_sq2, "SQ 2", "Tex:Pitch", COLOR_SECONDARY_AMBER, false);
            painter.circle(
                sum_c,
                8.0,
                Color32::from_rgb(24, 30, 38),
                Stroke::new(1.2, COLOR_PRIMARY_BLUE),
            );
            painter.text(
                sum_c,
                egui::Align2::CENTER_CENTER,
                "+",
                egui::FontId::monospace(10.0),
                Color32::WHITE,
            );
            painter.line_segment(
                [
                    Pos2::new(b_pwm.right(), b_pwm.center().y),
                    Pos2::new(sum_c.x - 8.0, cy - 3.0),
                ],
                Stroke::new(1.2, COLOR_PRIMARY_BLUE),
            );
            painter.line_segment(
                [
                    Pos2::new(b_sq2.right(), b_sq2.center().y),
                    Pos2::new(sum_c.x - 8.0, cy + 3.0),
                ],
                Stroke::new(1.2, COLOR_SECONDARY_AMBER),
            );
            painter.line_segment(
                [Pos2::new(sum_c.x + 8.0, cy), Pos2::new(x_out - 4.0, cy)],
                Stroke::new(1.4, COLOR_PRIMARY_BLUE),
            );
            draw_arrowhead(
                painter,
                Pos2::new(x_out - 2.0, cy),
                Vec2::X,
                5.0,
                COLOR_PRIMARY_BLUE,
            );
        }
        CsOscType::Sync => {
            let bw = ((w - 72.0) * 0.46).clamp(58.0, 88.0);
            let b1 = Rect::from_center_size(
                Pos2::new(rect.left() + 8.0 + bw * 0.5, cy),
                Vec2::new(bw, 32.0),
            );
            let b2 = Rect::from_center_size(
                Pos2::new(b1.right() + 34.0 + bw * 0.5, cy),
                Vec2::new(bw, 32.0),
            );
            draw_box(b1, "OSC 1", "Master", COLOR_SECONDARY_AMBER, false);
            draw_box(b2, "OSC 2", "Tex/Mod", COLOR_PRIMARY_BLUE, lfo_osc_active);
            painter.line_segment(
                [Pos2::new(b1.right(), cy), Pos2::new(b2.left() - 3.0, cy)],
                Stroke::new(1.5, COLOR_SECONDARY_AMBER),
            );
            draw_arrowhead(
                painter,
                Pos2::new(b2.left(), cy),
                Vec2::X,
                5.0,
                COLOR_SECONDARY_AMBER,
            );
            painter.text(
                Pos2::new(0.5 * (b1.right() + b2.left()), cy - 8.0),
                egui::Align2::CENTER_CENTER,
                "sync",
                egui::FontId::monospace(7.5),
                COLOR_SECONDARY_AMBER,
            );
            painter.line_segment(
                [Pos2::new(b2.right(), cy), Pos2::new(x_out - 4.0, cy)],
                Stroke::new(1.4, COLOR_PRIMARY_BLUE),
            );
            draw_arrowhead(
                painter,
                Pos2::new(x_out - 2.0, cy),
                Vec2::X,
                5.0,
                COLOR_PRIMARY_BLUE,
            );
        }
        CsOscType::RingMod => {
            let b1 = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, rect.top() + 5.0),
                Vec2::new((w * 0.40).min(90.0), 21.0),
            );
            let b2 = Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, rect.bottom() - 26.0),
                Vec2::new((w * 0.40).min(90.0), 21.0),
            );
            let mul_c = Pos2::new(b1.right() + 26.0, cy);
            draw_box(b1, "OSC 1", "Tex:F1", COLOR_PRIMARY_BLUE, false);
            draw_box(b2, "OSC 2", "Mod:F2", COLOR_SECONDARY_AMBER, lfo_osc_active);
            painter.circle(
                mul_c,
                8.5,
                Color32::from_rgb(24, 30, 38),
                Stroke::new(1.3, COLOR_ALERT_VERMILION),
            );
            painter.text(
                mul_c,
                egui::Align2::CENTER_CENTER,
                "×",
                egui::FontId::monospace(10.5),
                Color32::WHITE,
            );
            painter.line_segment(
                [
                    Pos2::new(b1.right(), b1.center().y),
                    Pos2::new(mul_c.x - 8.5, cy - 3.0),
                ],
                Stroke::new(1.2, COLOR_PRIMARY_BLUE),
            );
            painter.line_segment(
                [
                    Pos2::new(b2.right(), b2.center().y),
                    Pos2::new(mul_c.x - 8.5, cy + 3.0),
                ],
                Stroke::new(1.2, COLOR_SECONDARY_AMBER),
            );
            painter.line_segment(
                [Pos2::new(mul_c.x + 8.5, cy), Pos2::new(x_out - 4.0, cy)],
                Stroke::new(1.4, COLOR_PRIMARY_BLUE),
            );
            draw_arrowhead(
                painter,
                Pos2::new(x_out - 2.0, cy),
                Vec2::X,
                5.0,
                COLOR_PRIMARY_BLUE,
            );
        }
        CsOscType::Fm => {
            let bw = ((w - 72.0) * 0.46).clamp(58.0, 88.0);
            let b_mod = Rect::from_center_size(
                Pos2::new(rect.left() + 8.0 + bw * 0.5, cy),
                Vec2::new(bw, 32.0),
            );
            let b_car = Rect::from_center_size(
                Pos2::new(b_mod.right() + 34.0 + bw * 0.5, cy),
                Vec2::new(bw, 32.0),
            );
            draw_box(
                b_mod,
                "OSC 2",
                "Mod:Ratio",
                COLOR_SECONDARY_AMBER,
                lfo_osc_active,
            );
            draw_box(b_car, "OSC 1", "Carrier", COLOR_PRIMARY_BLUE, false);
            painter.line_segment(
                [
                    Pos2::new(b_mod.right(), cy),
                    Pos2::new(b_car.left() - 3.0, cy),
                ],
                Stroke::new(1.5, COLOR_SECONDARY_AMBER),
            );
            draw_arrowhead(
                painter,
                Pos2::new(b_car.left(), cy),
                Vec2::X,
                5.0,
                COLOR_SECONDARY_AMBER,
            );
            painter.text(
                Pos2::new(0.5 * (b_mod.right() + b_car.left()), cy - 8.0),
                egui::Align2::CENTER_CENTER,
                "FM",
                egui::FontId::monospace(8.0),
                COLOR_SECONDARY_AMBER,
            );
            painter.line_segment(
                [Pos2::new(b_car.right(), cy), Pos2::new(x_out - 4.0, cy)],
                Stroke::new(1.4, COLOR_PRIMARY_BLUE),
            );
            draw_arrowhead(
                painter,
                Pos2::new(x_out - 2.0, cy),
                Vec2::X,
                5.0,
                COLOR_PRIMARY_BLUE,
            );
        }
    }

    painter.text(
        Pos2::new(out_pos.x + 2.0, cy),
        egui::Align2::LEFT_CENTER,
        "OUT",
        egui::FontId::monospace(8.0),
        color_with_alpha(COLOR_PRIMARY_BLUE, 0.85),
    );
}

/// Upper-right card: 18 dB/oct Filter Bode Plot + Coupled Harmonic Ruler (`25 Hz .. 18 kHz`).
fn render_cs_bode_and_ruler(
    ui: &mut egui::Ui,
    device: &RefaceCs,
    ctx: &mut HostUiContext<'_, RefaceCs>,
    cfg: &mut CsVizConfig,
    snap: &CsSynthSnapshot,
    effective_cutoff_hz: f32,
    card_width: f32,
) -> Rect {
    let last_note = ctx.telemetry.last_note;
    let ref_f0_hz = cfg.ref_pitch.resolve_hz(last_note);
    let inner_w = (card_width - 18.0).max(260.0);
    let mut bode_rect_out = Rect::NOTHING;

    Frame::new()
        .fill(Color32::from_rgb(20, 25, 29))
        .stroke(Stroke::new(1.0, Color32::from_rgb(75, 160, 155).gamma_multiply(0.75)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                // Controls strip
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(
                        RichText::new("FILTER BODE (18dB/oct) & SPECTRUM")
                            .strong()
                            .size(10.5)
                            .color(Color32::from_rgb(130, 225, 200)),
                    );

                    egui::ComboBox::from_id_salt("cs_bode_ref_pitch")
                        .selected_text(RichText::new(cfg.ref_pitch.label(last_note)).size(9.5))
                        .width(96.0)
                        .show_ui(ui, |ui| {
                            for preset in RefPitchPreset::ALL {
                                ui.selectable_value(
                                    &mut cfg.ref_pitch,
                                    preset,
                                    preset.label(last_note),
                                );
                            }
                        });

                    ui.checkbox(&mut cfg.show_pre_filter, RichText::new("Pre/Post").size(9.5));
                    ui.checkbox(&mut cfg.show_foldovers, RichText::new("Fold").size(9.5));

                    if ui
                        .selectable_label(!cfg.show_hz_axis, RichText::new("Ratio (×f0)").size(9.5))
                        .clicked()
                    {
                        cfg.show_hz_axis = false;
                    }
                    if ui
                        .selectable_label(cfg.show_hz_axis, RichText::new("Hz").size(9.5))
                        .clicked()
                    {
                        cfg.show_hz_axis = true;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if is_near_self_oscillation(snap.resonance) {
                            Frame::new()
                                .fill(color_with_alpha(COLOR_ALERT_VERMILION, 0.28))
                                .stroke(Stroke::new(1.0, COLOR_ALERT_VERMILION))
                                .corner_radius(CornerRadius::same(3))
                                .inner_margin(Margin::symmetric(4, 1))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("SELF-OSC")
                                            .monospace()
                                            .strong()
                                            .size(8.5)
                                            .color(Color32::WHITE),
                                    );
                                });
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} | Res: {}",
                                format_hz_short(effective_cutoff_hz),
                                snap.resonance
                            ))
                            .monospace()
                            .size(9.5)
                            .color(Color32::from_gray(205)),
                        );
                    });
                });

                ui.add_space(3.0);

                let canvas_h = 112.0f32;
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(inner_w, canvas_h), Sense::click_and_drag());
                bode_rect_out = rect;

                let plot = Rect::from_min_max(
                    Pos2::new(rect.left() + 26.0, rect.top() + 8.0),
                    Pos2::new(rect.right() - 8.0, rect.bottom() - 16.0),
                );
                let axis_y = rect.bottom() - 7.5;

                // Direct 2D drag on Bode canvas: X = Cutoff, Y = Resonance (Shift = 4x fine)
                let bode_id = ui.scope_id().with("cs_bode_2d_drag");
                let cur_cut = snap.cutoff;
                let cur_res = snap.resonance;

                if resp.drag_started() {
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(bode_id, (f32::from(cur_cut), f32::from(cur_res))));
                }
                if resp.dragged() {
                    let fine = ui.input(|i| i.modifiers.shift);
                    let (new_cut, new_res) = if fine {
                        let (ax, ay) = ui
                            .ctx()
                            .data(|d| d.get_temp::<(f32, f32)>(bode_id))
                            .unwrap_or((f32::from(cur_cut), f32::from(cur_res)));
                        let sx = (127.0 / plot.width().max(1.0)) * 0.25;
                        let sy = (127.0 / plot.height().max(1.0)) * 0.25;
                        let nx = (ax + resp.drag_delta().x * sx).clamp(0.0, 127.0);
                        let ny = (ay - resp.drag_delta().y * sy).clamp(0.0, 127.0);
                        ui.ctx().data_mut(|d| d.insert_temp(bode_id, (nx, ny)));
                        (nx.round() as u8, ny.round() as u8)
                    } else if let Some(ptr) = resp.interact_pointer_pos() {
                        let ux = ((ptr.x - plot.left()) / plot.width().max(1.0)).clamp(0.0, 1.0);
                        let uy = ((plot.bottom() - ptr.y) / plot.height().max(1.0)).clamp(0.0, 1.0);
                        let hz = x_to_freq(ux, CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ);
                        let c = hz_to_cutoff_param(hz);
                        let r = (uy * 127.0).round().clamp(0.0, 127.0) as u8;
                        ui.ctx().data_mut(|d| d.insert_temp(bode_id, (f32::from(c), f32::from(r))));
                        (c, r)
                    } else {
                        (cur_cut, cur_res)
                    };

                    if new_cut != cur_cut {
                        let p = RefaceCsParamId::Cutoff;
                        ctx.push_cmd(RefaceCsCmd::SetParam {
                            param: p,
                            value: new_cut,
                        });
                        ctx.unlatch_param(device, &p);
                    }
                    if new_res != cur_res {
                        let p = RefaceCsParamId::Resonance;
                        ctx.push_cmd(RefaceCsCmd::SetParam {
                            param: p,
                            value: new_res,
                        });
                        ctx.unlatch_param(device, &p);
                    }
                } else if resp.drag_stopped() {
                    ui.ctx().data_mut(|d| d.remove_temp::<(f32, f32)>(bode_id));
                }

                // Right-click MIDI Learn for Cutoff & Resonance
                let mut learn_res = false;
                let mut clear_res = false;
                let mut reset_res = false;
                let has_res_bind = ctx
                    .learn
                    .table
                    .find_by_param(&RefaceCsParamId::Resonance)
                    .is_some();
                let reset_cut = ctx.attach_learn_context_menu(
                    device,
                    &resp,
                    &RefaceCsParamId::Cutoff,
                    Some("X Axis: Filter Cutoff"),
                    |ui| {
                        ui.separator();
                        ui.label(RichText::new("Y Axis: Resonance").size(10.0).weak());
                        if ui.button("Learn MIDI (Resonance)").clicked() {
                            learn_res = true;
                            ui.close();
                        }
                        if ui
                            .add_enabled(has_res_bind, egui::Button::new("Clear MIDI (Resonance)"))
                            .clicked()
                        {
                            clear_res = true;
                            ui.close();
                        }
                        if ui.button("Reset Resonance").clicked() {
                            reset_res = true;
                            ui.close();
                        }
                    },
                );
                if reset_cut {
                    let p = RefaceCsParamId::Cutoff;
                    ctx.push_cmd(RefaceCsCmd::SetParam {
                        param: p,
                        value: p.default_value(),
                    });
                }
                if learn_res {
                    ctx.learn.arm_learn(RefaceCsParamId::Resonance);
                    ctx.set_status("MIDI Learn armed for Resonance — turn a MIDI knob or press Esc");
                }
                if clear_res && ctx.learn.clear_param(&RefaceCsParamId::Resonance) {
                    ctx.persisted.midi_learn = ctx.learn.table.clone();
                }
                if reset_res {
                    let p = RefaceCsParamId::Resonance;
                    ctx.push_cmd(RefaceCsCmd::SetParam {
                        param: p,
                        value: p.default_value(),
                    });
                    ctx.unlatch_param(device, &p);
                }

                resp.clone().on_hover_text(
                    "Drag horizontally: Cutoff • Drag vertically: Resonance (Shift = 4× fine)\nRight-click: MIDI Learn Cutoff / Resonance",
                );

                // ---- Paint Bode + Coupled Harmonic Ruler ----
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 16, 21));
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, Color32::from_rgb(46, 58, 70)),
                    egui::StrokeKind::Inside,
                );

                let hz_to_px = |hz: f32| -> f32 {
                    plot.left() + freq_to_x(hz, CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ) * plot.width()
                };
                // Bode vertical scale: -36 dB .. +24 dB
                let db_min = -36.0f32;
                let db_max = 24.0f32;
                let db_to_py = |db: f32| -> f32 {
                    let u = ((db - db_min) / (db_max - db_min)).clamp(0.0, 1.0);
                    plot.bottom() - u * plot.height()
                };

                // Shaded amber FEG excursion band [min_hz, max_hz]
                let (feg_lo, feg_hi) = feg_cutoff_excursion_hz(snap);
                if (feg_hi - feg_lo).abs() > 1.0 {
                    let bx0 = hz_to_px(feg_lo);
                    let bx1 = hz_to_px(feg_hi);
                    painter.rect_filled(
                        Rect::from_min_max(Pos2::new(bx0, plot.top()), Pos2::new(bx1, plot.bottom())),
                        CornerRadius::ZERO,
                        color_with_alpha(COLOR_SECONDARY_AMBER, 0.11),
                    );
                }

                // Horizontal dB reference lines (0 dB, -18 dB, +12 dB)
                for (db, lbl) in [(12.0, "+12"), (0.0, "0dB"), (-18.0, "-18")] {
                    let y = db_to_py(db);
                    painter.line_segment(
                        [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                        Stroke::new(
                            if db == 0.0 { 0.85 } else { 0.55 },
                            color_with_alpha(COLOR_MUTED_SLATE, if db == 0.0 { 0.30 } else { 0.14 }),
                        ),
                    );
                    painter.text(
                        Pos2::new(plot.left() - 3.0, y),
                        egui::Align2::RIGHT_CENTER,
                        lbl,
                        egui::FontId::monospace(7.5),
                        Color32::from_gray(125),
                    );
                }

                // Shared frequency/harmonic axis grid relative to ref_f0_hz
                draw_harmonic_grid(
                    &painter,
                    plot,
                    axis_y,
                    ref_f0_hz,
                    CS_CUTOFF_MIN_HZ,
                    CS_CUTOFF_MAX_HZ,
                    cfg.show_hz_axis,
                );
                if !cfg.show_hz_axis {
                    // Secondary Hz ticks along top axis border when Ratio mode is active
                    for (hz, lbl) in [
                        (100.0f32, "100"),
                        (500.0, "500"),
                        (1000.0, "1k"),
                        (5000.0, "5k"),
                        (10_000.0, "10k"),
                    ] {
                        let hx = hz_to_px(hz);
                        painter.line_segment(
                            [Pos2::new(hx, plot.top()), Pos2::new(hx, plot.top() + 3.5)],
                            Stroke::new(0.8, color_with_alpha(COLOR_MUTED_SLATE, 0.55)),
                        );
                        painter.text(
                            Pos2::new(hx, plot.top() + 4.0),
                            egui::Align2::CENTER_TOP,
                            lbl,
                            egui::FontId::monospace(7.5),
                            Color32::from_gray(135),
                        );
                    }
                }

                // Target-anchored LFO -> Pitch spread markers on fundamental/octaves
                if snap.lfo_assign == CsLfoAssign::Pitch && snap.lfo_depth > 0 {
                    let spread_oct = (f32::from(snap.lfo_depth) / 127.0) * 0.5;
                    let f_lo = (ref_f0_hz * 2.0f32.powf(-spread_oct))
                        .clamp(CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ);
                    let f_hi = (ref_f0_hz * 2.0f32.powf(spread_oct))
                        .clamp(CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ);
                    let x0 = hz_to_px(f_lo);
                    let x1 = hz_to_px(f_hi);
                    let by = plot.top() + 6.0;
                    painter.line_segment(
                        [Pos2::new(x0, by), Pos2::new(x1, by)],
                        Stroke::new(2.0, COLOR_SECONDARY_AMBER),
                    );
                    painter.line_segment(
                        [Pos2::new(x0, by - 3.0), Pos2::new(x0, by + 3.0)],
                        Stroke::new(1.5, COLOR_SECONDARY_AMBER),
                    );
                    painter.line_segment(
                        [Pos2::new(x1, by - 3.0), Pos2::new(x1, by + 3.0)],
                        Stroke::new(1.5, COLOR_SECONDARY_AMBER),
                    );
                    painter.text(
                        Pos2::new(0.5 * (x0 + x1), by + 8.0),
                        egui::Align2::CENTER_TOP,
                        "LFO ±Pitch",
                        egui::FontId::monospace(7.5),
                        COLOR_SECONDARY_AMBER,
                    );
                }

                // Mode-aware pre-filter & post-filter spectral stems
                let stems = compute_cs_spectrum(snap, ref_f0_hz, effective_cutoff_hz);
                let stem_h = (plot.height() * 0.72).max(16.0);
                for s in &stems {
                    if !cfg.show_foldovers && s.folded {
                        continue;
                    }
                    if s.freq_hz < CS_CUTOFF_MIN_HZ * 0.9 || s.freq_hz > CS_CUTOFF_MAX_HZ * 1.05 {
                        continue;
                    }
                    let sx = hz_to_px(s.freq_hz);
                    let base_col = if s.is_inharmonic {
                        if s.folded {
                            COLOR_ALERT_VERMILION
                        } else {
                            COLOR_SECONDARY_AMBER
                        }
                    } else {
                        COLOR_PRIMARY_BLUE
                    };

                    if cfg.show_pre_filter && s.pre_filter_amp > 0.01 {
                        let h_pre = s.pre_filter_amp.clamp(0.0, 1.0).sqrt() * stem_h;
                        painter.line_segment(
                            [Pos2::new(sx, plot.bottom()), Pos2::new(sx, plot.bottom() - h_pre)],
                            Stroke::new(1.1, color_with_alpha(base_col, 0.25)),
                        );
                    }
                    let post_norm = (s.post_filter_amp / 1.5).clamp(0.0, 1.25);
                    if post_norm > 0.01 {
                        let h_post = (post_norm.sqrt() * stem_h).min(plot.height() - 4.0);
                        draw_spectral_stem(
                            &painter,
                            sx,
                            plot.bottom(),
                            plot.bottom() - h_post,
                            1.5,
                            color_with_alpha(base_col, 0.90),
                            s.folded,
                            2.1,
                        );
                    }
                }

                // Faint static Cutoff Bode curve when FEG shifts effective cutoff
                let static_fc = cutoff_param_to_hz(snap.cutoff);
                let sample_bode = |fc: f32| -> Vec<Pos2> {
                    (0..96)
                        .map(|i| {
                            let u = i as f32 / 95.0;
                            let f = x_to_freq(u, CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ);
                            let db = cs_filter_gain_db(f, fc, snap.resonance);
                            Pos2::new(plot.left() + u * plot.width(), db_to_py(db))
                        })
                        .collect()
                };
                if (static_fc - effective_cutoff_hz).abs() > 2.0 {
                    draw_dashed_polyline(
                        &painter,
                        &sample_bode(static_fc),
                        Stroke::new(1.1, color_with_alpha(COLOR_MUTED_SLATE, 0.45)),
                        4.0,
                        3.0,
                    );
                }

                // Live 18 dB/oct Bode curve evaluated at scrubber_time_s
                let live_pts = sample_bode(effective_cutoff_hz);
                let near_self_osc = is_near_self_oscillation(snap.resonance);
                let curve_col = if near_self_osc {
                    COLOR_ALERT_VERMILION
                } else {
                    Color32::from_rgb(130, 225, 200)
                };
                painter.add(Shape::line(live_pts, Stroke::new(2.0, curve_col)));

                // Draggable corner handle at (effective_cutoff_hz, peak_db)
                let peak_db = cs_filter_gain_db(effective_cutoff_hz, effective_cutoff_hz, snap.resonance);
                let handle_pos = Pos2::new(hz_to_px(effective_cutoff_hz), db_to_py(peak_db));

                // Target-anchored LFO -> Filter horizontal sweep bracket around cutoff handle
                if snap.lfo_assign == CsLfoAssign::Filter && snap.lfo_depth > 0 {
                    let oct = (f32::from(snap.lfo_depth) / 127.0) * 2.5;
                    let lx0 = hz_to_px(
                        (effective_cutoff_hz * 2.0f32.powf(-oct))
                            .clamp(CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ),
                    );
                    let lx1 = hz_to_px(
                        (effective_cutoff_hz * 2.0f32.powf(oct))
                            .clamp(CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ),
                    );
                    let ly = handle_pos.y;
                    painter.line_segment(
                        [Pos2::new(lx0, ly), Pos2::new(lx1, ly)],
                        Stroke::new(1.8, COLOR_SECONDARY_AMBER),
                    );
                    painter.line_segment(
                        [Pos2::new(lx0, ly - 4.0), Pos2::new(lx0, ly + 4.0)],
                        Stroke::new(1.5, COLOR_SECONDARY_AMBER),
                    );
                    painter.line_segment(
                        [Pos2::new(lx1, ly - 4.0), Pos2::new(lx1, ly + 4.0)],
                        Stroke::new(1.5, COLOR_SECONDARY_AMBER),
                    );
                }

                painter.circle(
                    handle_pos,
                    if resp.dragged() { 6.2 } else { 4.8 },
                    if near_self_osc {
                        COLOR_ALERT_VERMILION
                    } else {
                        COLOR_PRIMARY_BLUE
                    },
                    Stroke::new(1.7, Color32::WHITE),
                );
            });
        });

    bode_rect_out
}

/// Lower-right card: Coupled Dual-Trace `AEG / FEG` ADSR Plot + Time Scrubber + Draggable Handles.
fn render_cs_envelope_plot(
    ui: &mut egui::Ui,
    device: &RefaceCs,
    ctx: &mut HostUiContext<'_, RefaceCs>,
    cfg: &mut CsVizConfig,
    snap: &CsSynthSnapshot,
    card_width: f32,
) -> (Rect, Rect, [Rect; 4]) {
    let inner_w = (card_width - 18.0).max(260.0);
    let traj = CsEnvTrajectory::from_snapshot(snap, cfg.note_hold_s);
    let natural_total = traj.t_release_end.max(cfg.note_hold_s + 0.4).max(0.5);
    let t_total = cfg.drag_t_total_lock.unwrap_or(natural_total).max(0.5);
    cfg.scrubber_time_s = cfg.scrubber_time_s.clamp(0.0, t_total);

    let eval_now = evaluate_cs_envelopes_at(snap, cfg.note_hold_s, cfg.scrubber_time_s);

    let mut plot_rect_out = Rect::NOTHING;
    let mut ruler_rect_out = Rect::NOTHING;
    let mut handle_rects_out = [Rect::NOTHING; 4];

    Frame::new()
        .fill(Color32::from_rgb(20, 24, 30))
        .stroke(Stroke::new(1.0, COLOR_PRIMARY_BLUE.gamma_multiply(0.60)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(9, 6))
        .show(ui, |ui| {
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                // Controls + Live Scrubber Readout
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(
                        RichText::new("AEG")
                            .strong()
                            .size(10.0)
                            .color(COLOR_PRIMARY_BLUE),
                    );
                    ui.label(RichText::new("/").size(9.5).color(Color32::from_gray(120)));
                    ui.label(
                        RichText::new("FEG")
                            .strong()
                            .size(10.0)
                            .color(COLOR_SECONDARY_AMBER),
                    );

                    ui.separator();

                    if ui
                        .selectable_label(cfg.env_log_time, RichText::new("Log").size(9.5))
                        .clicked()
                    {
                        cfg.env_log_time = true;
                    }
                    if ui
                        .selectable_label(!cfg.env_log_time, RichText::new("Lin").size(9.5))
                        .clicked()
                    {
                        cfg.env_log_time = false;
                    }

                    ui.label(
                        RichText::new("Hold:")
                            .size(9.5)
                            .color(Color32::from_gray(185)),
                    );
                    ui.add(
                        egui::DragValue::new(&mut cfg.note_hold_s)
                            .range(0.25..=4.0)
                            .speed(0.02)
                            .fixed_decimals(2)
                            .suffix("s"),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "t={} | AEG {:3.0}% | Fc {}",
                                format_time_short(cfg.scrubber_time_s),
                                eval_now.aeg * 100.0,
                                format_hz_short(eval_now.effective_cutoff_hz),
                            ))
                            .monospace()
                            .size(9.5)
                            .color(Color32::from_gray(215)),
                        );
                    });
                });

                ui.add_space(3.0);

                let ruler_h = 16.0f32;
                let plot_h = 58.0f32;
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
                    Pos2::new(plot_outer.left() + 8.0, plot_outer.top() + 8.0),
                    Pos2::new(plot_outer.right() - 8.0, plot_outer.bottom() - 5.0),
                );
                ruler_rect_out = ruler_rect;
                plot_rect_out = plot;

                let t_to_px = |t: f32| -> f32 {
                    plot.left() + time_to_x(t, t_total, cfg.env_log_time) * plot.width()
                };
                let px_to_t = |px: f32| -> f32 {
                    let u = ((px - plot.left()) / plot.width().max(1.0)).clamp(0.0, 1.0);
                    x_to_time(u, t_total, cfg.env_log_time)
                };
                let y_to_px = |v: f32| -> f32 { plot.bottom() - v.clamp(0.0, 1.0) * plot.height() };

                // Register scrubber background FIRST so A/D/S/R handles sit on top in hit-testing
                let ruler_resp = ui.interact(
                    ruler_rect,
                    ui.scope_id().with("cs_env_ruler"),
                    Sense::click_and_drag(),
                );
                let bg_resp = ui.interact(
                    plot_outer,
                    ui.scope_id().with("cs_env_bg"),
                    Sense::click_and_drag(),
                );

                // 4 Draggable ADSR Handles: Attack, Decay, Sustain, Release
                let handle_pts = [
                    Pos2::new(t_to_px(traj.t_attack), y_to_px(1.0)),
                    Pos2::new(t_to_px(traj.t_decay_end), y_to_px(traj.sustain)),
                    Pos2::new(
                        t_to_px(0.5 * (traj.t_decay_end + traj.t_release_start)),
                        y_to_px(traj.sustain),
                    ),
                    Pos2::new(t_to_px(traj.t_release_end), y_to_px(0.0)),
                ];
                let mut any_drag = false;
                let mut h_states = [(Pos2::ZERO, false, false); 4];

                for (idx, &pt) in handle_pts.iter().enumerate() {
                    let h_rect = Rect::from_center_size(pt, Vec2::splat(14.0));
                    handle_rects_out[idx] = h_rect;
                    let h_id = ui.scope_id().with(("cs_env_handle", idx));
                    let h_resp = ui.interact(h_rect, h_id, Sense::click_and_drag());
                    if h_resp.drag_started() {
                        cfg.drag_t_total_lock = Some(t_total);
                    }
                    if h_resp.dragged() {
                        any_drag = true;
                        if let Some(ptr) = h_resp.interact_pointer_pos() {
                            let target_t = px_to_t(ptr.x);
                            let target_y =
                                ((plot.bottom() - ptr.y) / plot.height().max(1.0)).clamp(0.0, 1.0);
                            match idx {
                                0 => {
                                    let p = RefaceCsParamId::EgAttack;
                                    let v = cs_eg_seconds_to_param(target_t);
                                    if v != snap.attack {
                                        ctx.push_cmd(RefaceCsCmd::SetParam { param: p, value: v });
                                        ctx.unlatch_param(device, &p);
                                    }
                                }
                                1 => {
                                    let pd = RefaceCsParamId::EgDecay;
                                    let vd = cs_eg_seconds_to_param(
                                        (target_t - traj.t_attack).max(0.001),
                                    );
                                    if vd != snap.decay {
                                        ctx.push_cmd(RefaceCsCmd::SetParam {
                                            param: pd,
                                            value: vd,
                                        });
                                        ctx.unlatch_param(device, &pd);
                                    }
                                    let ps = RefaceCsParamId::EgSustain;
                                    let vs = (target_y * 127.0).round().clamp(0.0, 127.0) as u8;
                                    if vs != snap.sustain {
                                        ctx.push_cmd(RefaceCsCmd::SetParam {
                                            param: ps,
                                            value: vs,
                                        });
                                        ctx.unlatch_param(device, &ps);
                                    }
                                }
                                2 => {
                                    let ps = RefaceCsParamId::EgSustain;
                                    let vs = (target_y * 127.0).round().clamp(0.0, 127.0) as u8;
                                    if vs != snap.sustain {
                                        ctx.push_cmd(RefaceCsCmd::SetParam {
                                            param: ps,
                                            value: vs,
                                        });
                                        ctx.unlatch_param(device, &ps);
                                    }
                                }
                                _ => {
                                    let pr = RefaceCsParamId::EgRelease;
                                    let vr = cs_eg_seconds_to_param(
                                        (target_t - traj.t_release_start).max(0.001),
                                    );
                                    if vr != snap.release {
                                        ctx.push_cmd(RefaceCsCmd::SetParam {
                                            param: pr,
                                            value: vr,
                                        });
                                        ctx.unlatch_param(device, &pr);
                                    }
                                }
                            }
                        }
                    }

                    let tip = match idx {
                        0 => format!(
                            "Attack: {} ({})",
                            snap.attack,
                            format_time_short(cs_eg_param_to_seconds(snap.attack))
                        ),
                        1 => format!(
                            "Decay: {} ({}), Sustain: {}",
                            snap.decay,
                            format_time_short(cs_eg_param_to_seconds(snap.decay)),
                            snap.sustain
                        ),
                        2 => format!("Sustain: {} ({:.0}%)", snap.sustain, traj.sustain * 100.0),
                        _ => format!(
                            "Release: {} ({})",
                            snap.release,
                            format_time_short(cs_eg_param_to_seconds(snap.release))
                        ),
                    };
                    h_resp.clone().on_hover_text(tip);
                    h_states[idx] = (pt, h_resp.hovered(), h_resp.dragged());
                }

                if !any_drag {
                    cfg.drag_t_total_lock = None;
                }

                if (ruler_resp.dragged() || ruler_resp.clicked())
                    || (!any_drag && (bg_resp.dragged() || bg_resp.clicked()))
                {
                    if let Some(pos) = ruler_resp
                        .interact_pointer_pos()
                        .or_else(|| bg_resp.interact_pointer_pos())
                    {
                        cfg.scrubber_time_s = px_to_t(pos.x);
                    }
                }

                // ---- Paint Envelope Canvas ----
                let painter = ui.painter_at(full_rect);
                painter.rect_filled(
                    full_rect,
                    CornerRadius::same(4),
                    Color32::from_rgb(13, 16, 21),
                );
                painter.rect_filled(
                    ruler_rect,
                    CornerRadius {
                        nw: 4,
                        ne: 4,
                        sw: 0,
                        se: 0,
                    },
                    Color32::from_rgb(19, 23, 30),
                );
                painter.rect_stroke(
                    full_rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, Color32::from_rgb(46, 56, 70)),
                    egui::StrokeKind::Inside,
                );

                // Time ticks in ruler
                let mut last_tx = f32::NEG_INFINITY;
                for &tick_s in &[0.0f32, 0.05, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0] {
                    if tick_s > t_total + 1e-4 {
                        break;
                    }
                    let tx = t_to_px(tick_s);
                    if tx - last_tx < 40.0 || tx > ruler_rect.right() - 28.0 {
                        continue;
                    }
                    last_tx = tx;
                    painter.line_segment(
                        [Pos2::new(tx, plot.top()), Pos2::new(tx, plot.bottom())],
                        Stroke::new(0.55, color_with_alpha(COLOR_MUTED_SLATE, 0.14)),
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
                        egui::FontId::monospace(8.0),
                        Color32::from_gray(150),
                    );
                }

                // Note Off dashed marker + left-offset label (flips right near left edge)
                let hold_x = t_to_px(cfg.note_hold_s);
                draw_dashed_polyline(
                    &painter,
                    &[
                        Pos2::new(hold_x, plot.top()),
                        Pos2::new(hold_x, plot.bottom()),
                    ],
                    Stroke::new(1.0, color_with_alpha(COLOR_SECONDARY_AMBER, 0.55)),
                    3.5,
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
                    Pos2::new(note_off_x, plot.top() + 1.0),
                    note_off_align,
                    "Note Off",
                    egui::FontId::monospace(8.0),
                    color_with_alpha(COLOR_SECONDARY_AMBER, 0.85),
                );

                // Build AEG & FEG polylines from key breakpoints
                let key_ts = [
                    0.0,
                    traj.t_attack,
                    traj.t_decay_end,
                    traj.t_release_start,
                    traj.t_release_end,
                ];
                let aeg_pts: Vec<Pos2> = key_ts
                    .iter()
                    .map(|&t| {
                        let e = evaluate_cs_envelopes_at(snap, cfg.note_hold_s, t);
                        Pos2::new(t_to_px(t), y_to_px(e.aeg))
                    })
                    .collect();
                let feg_pts: Vec<Pos2> = key_ts
                    .iter()
                    .map(|&t| {
                        let e = evaluate_cs_envelopes_at(snap, cfg.note_hold_s, t);
                        Pos2::new(t_to_px(t), y_to_px(e.feg_norm))
                    })
                    .collect();

                // Target-anchored LFO -> Amp vertical modulation band over AEG sustain segment
                if snap.lfo_assign == CsLfoAssign::Amp && snap.lfo_depth > 0 {
                    let sus_eval =
                        evaluate_cs_envelopes_at(snap, cfg.note_hold_s, traj.t_decay_end);
                    let amp_mod = (f32::from(snap.lfo_depth) / 127.0) * 0.45 * sus_eval.aeg;
                    let y_top = y_to_px((sus_eval.aeg + amp_mod).min(1.0));
                    let y_bot = y_to_px((sus_eval.aeg - amp_mod).max(0.0));
                    let bx0 = t_to_px(traj.t_decay_end);
                    let bx1 = t_to_px(traj.t_release_start);
                    if bx1 - bx0 > 2.0 {
                        painter.rect_filled(
                            Rect::from_min_max(Pos2::new(bx0, y_top), Pos2::new(bx1, y_bot)),
                            CornerRadius::same(2),
                            color_with_alpha(COLOR_SECONDARY_AMBER, 0.22),
                        );
                    }
                }

                // Subtle under-fill beneath AEG
                let aeg_fill = color_with_alpha(COLOR_PRIMARY_BLUE, 0.14);
                for win in aeg_pts.windows(2) {
                    if (win[1].x - win[0].x).abs() > 0.25 {
                        painter.add(Shape::convex_polygon(
                            vec![
                                win[0],
                                win[1],
                                Pos2::new(win[1].x, plot.bottom()),
                                Pos2::new(win[0].x, plot.bottom()),
                            ],
                            aeg_fill,
                            Stroke::NONE,
                        ));
                    }
                }

                // Solid AEG blue + dashed FEG amber
                painter.add(Shape::line(aeg_pts, Stroke::new(2.0, COLOR_PRIMARY_BLUE)));
                if snap.eg_balance > 0 {
                    draw_dashed_polyline(
                        &painter,
                        &feg_pts,
                        Stroke::new(1.8, COLOR_SECONDARY_AMBER),
                        5.5,
                        3.0,
                    );
                }

                // A / D / S / R handles
                for &(pt, hov, drg) in &h_states {
                    let r = if drg {
                        5.8
                    } else if hov {
                        5.0
                    } else {
                        4.0
                    };
                    painter.circle(pt, r, COLOR_PRIMARY_BLUE, Stroke::new(1.4, Color32::WHITE));
                }

                // Scrubber cursor + intersection dots
                let scrub_x = t_to_px(cfg.scrubber_time_s);
                draw_scrubber_cursor(&painter, scrub_x, ruler_rect.bottom(), plot.bottom());
                painter.circle(
                    Pos2::new(scrub_x, y_to_px(eval_now.aeg)),
                    3.5,
                    COLOR_PRIMARY_BLUE,
                    Stroke::new(1.0, Color32::from_rgb(13, 16, 21)),
                );
                if snap.eg_balance > 0 {
                    painter.circle(
                        Pos2::new(scrub_x, y_to_px(eval_now.feg_norm)),
                        3.2,
                        COLOR_SECONDARY_AMBER,
                        Stroke::new(1.0, Color32::from_rgb(13, 16, 21)),
                    );
                }
            });
        });

    (plot_rect_out, ruler_rect_out, handle_rects_out)
}

/// Compact animated LFO sine preview strip with `lfo_speed_to_hz` and `Audio-Rate` badge.
pub fn render_cs_lfo_preview(ui: &mut egui::Ui, snap: &CsSynthSnapshot, width: f32) {
    let hz = lfo_speed_to_hz(snap.lfo_speed);
    let audio_rate = is_lfo_audio_rate(snap.lfo_speed);
    let active = snap.lfo_assign != CsLfoAssign::Off && snap.lfo_depth > 0;
    if active {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }

    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width.max(110.0), 30.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 17, 23));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(
            1.0,
            if audio_rate {
                COLOR_ALERT_VERMILION
            } else {
                Color32::from_rgb(56, 52, 82)
            },
        ),
        egui::StrokeKind::Inside,
    );

    let time_s = ui.input(|i| i.time) as f32;
    let cycles = (1.0 + hz.ln().max(0.0) * 0.9).clamp(1.0, 5.0);
    let phase_shift = if active {
        (time_s * hz.min(12.0)) * TAU
    } else {
        0.0
    };
    let amp = (0.25 + 0.75 * (f32::from(snap.lfo_depth) / 127.0)) * (rect.height() * 0.36);
    let pts: Vec<Pos2> = (0..48)
        .map(|i| {
            let u = i as f32 / 47.0;
            let x = rect.left() + 4.0 + u * (rect.width() - 8.0);
            let y = rect.center().y - (TAU * cycles * u - phase_shift).sin() * amp;
            Pos2::new(x, y)
        })
        .collect();
    let wave_col = if !active {
        color_with_alpha(COLOR_MUTED_SLATE, 0.45)
    } else if audio_rate {
        COLOR_ALERT_VERMILION
    } else {
        COLOR_SECONDARY_AMBER
    };
    painter.add(Shape::line(pts, Stroke::new(1.5, wave_col)));

    painter.text(
        Pos2::new(rect.left() + 4.0, rect.top() + 2.0),
        egui::Align2::LEFT_TOP,
        format!("{hz:.1} Hz"),
        egui::FontId::monospace(8.0),
        Color32::from_gray(205),
    );
    if audio_rate {
        painter.text(
            Pos2::new(rect.right() - 4.0, rect.top() + 2.0),
            egui::Align2::RIGHT_TOP,
            "AUDIO-RATE",
            egui::FontId::monospace(7.5),
            COLOR_ALERT_VERMILION,
        );
    }
    resp.on_hover_text(format!(
        "LFO rate ≈ {hz:.2} Hz{}",
        if audio_rate {
            " (Audio-Rate FM/AM range)"
        } else {
            ""
        }
    ));
}

/// Compact Portamento threshold badge: 8 parallel voice dots for `POLY 8` (`portamento == 0`)
/// vs. a sloped monophonic glide ramp for `MONO` (`portamento >= 1`).
pub fn render_cs_portamento_badge(ui: &mut egui::Ui, portamento: u8) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(58.0, 26.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let is_poly = portamento == 0;

    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 17, 23));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(
            1.0,
            if is_poly {
                color_with_alpha(COLOR_PRIMARY_BLUE, 0.75)
            } else {
                color_with_alpha(COLOR_SECONDARY_AMBER, 0.85)
            },
        ),
        egui::StrokeKind::Inside,
    );

    if is_poly {
        // 8 parallel voice dots (4x2 grid)
        for row in 0..2 {
            for col in 0..4 {
                let x = rect.left() + 9.0 + (col as f32) * 13.0;
                let y = rect.top() + 6.0 + (row as f32) * 6.0;
                painter.circle_filled(Pos2::new(x, y), 2.1, COLOR_PRIMARY_BLUE);
            }
        }
        painter.text(
            Pos2::new(rect.center().x, rect.bottom() - 2.0),
            egui::Align2::CENTER_BOTTOM,
            "POLY 8",
            egui::FontId::monospace(7.5),
            COLOR_PRIMARY_BLUE,
        );
    } else {
        // Sloped monophonic glide ramp whose slope flattens with portamento time
        let norm = f32::from(portamento.min(127)) / 127.0;
        let x0 = rect.left() + 6.0;
        let x_start = x0 + 6.0;
        let x_end = x_start + 8.0 + norm * (rect.width() - 28.0);
        let x1 = rect.right() - 6.0;
        let y_lo = rect.bottom() - 10.0;
        let y_hi = rect.top() + 5.0;
        painter.add(Shape::line(
            vec![
                Pos2::new(x0, y_lo),
                Pos2::new(x_start, y_lo),
                Pos2::new(x_end, y_hi),
                Pos2::new(x1, y_hi),
            ],
            Stroke::new(1.6, COLOR_SECONDARY_AMBER),
        ));
        painter.text(
            Pos2::new(rect.center().x, rect.bottom() - 1.5),
            egui::Align2::CENTER_BOTTOM,
            "MONO",
            egui::FontId::monospace(7.5),
            COLOR_SECONDARY_AMBER,
        );
    }

    resp.on_hover_text(if is_poly {
        "Portamento = 0: 8-voice Polyphonic mode (POLY 8)"
    } else {
        "Portamento >= 1: Monophonic glide mode (higher value = slower glide slope)"
    });
}

/// Compact polymorphic Effect mini-plot driven by [`sample_effect_plot`].
pub fn render_cs_effect_mini_plot(
    ui: &mut egui::Ui,
    snap: &CsSynthSnapshot,
    host_bpm: f64,
    width: f32,
) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width.max(105.0), 46.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 17, 23));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(76, 56, 46)),
        egui::StrokeKind::Inside,
    );

    let plot = rect.shrink2(Vec2::new(6.0, 5.0));
    let effect_plot = sample_effect_plot(snap, host_bpm, 48);

    match effect_plot {
        CsEffectPlot::Off => {
            draw_dashed_polyline(
                &painter,
                &[
                    Pos2::new(plot.left(), plot.center().y),
                    Pos2::new(plot.right(), plot.center().y),
                ],
                Stroke::new(1.0, color_with_alpha(COLOR_MUTED_SLATE, 0.5)),
                4.0,
                3.0,
            );
            painter.text(
                plot.center(),
                egui::Align2::CENTER_CENTER,
                "BYPASS (THRU)",
                egui::FontId::monospace(8.5),
                COLOR_MUTED_SLATE,
            );
        }
        CsEffectPlot::Distortion { points } => {
            // Unity diagonal reference
            draw_dashed_polyline(
                &painter,
                &[
                    Pos2::new(plot.left(), plot.bottom()),
                    Pos2::new(plot.right(), plot.top()),
                ],
                Stroke::new(0.8, color_with_alpha(COLOR_MUTED_SLATE, 0.35)),
                3.0,
                3.0,
            );
            let pts: Vec<Pos2> = points
                .iter()
                .map(|&(x, y)| {
                    let u = 0.5 * (x + 1.0);
                    let v = 0.5 * (y + 1.0);
                    Pos2::new(
                        plot.left() + u * plot.width(),
                        plot.bottom() - v * plot.height(),
                    )
                })
                .collect();
            painter.add(Shape::line(pts, Stroke::new(1.7, COLOR_ALERT_VERMILION)));
            painter.text(
                Pos2::new(plot.left() + 2.0, plot.top()),
                egui::Align2::LEFT_TOP,
                "DIST",
                egui::FontId::monospace(7.5),
                COLOR_SECONDARY_AMBER,
            );
        }
        CsEffectPlot::Delay {
            delay_ms,
            max_time_ms,
            taps,
            bpm_ticks_ms,
        } => {
            for (lbl, t_ms) in &bpm_ticks_ms {
                let x = plot.left() + (*t_ms / max_time_ms.max(1.0)).clamp(0.0, 1.0) * plot.width();
                painter.line_segment(
                    [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                    Stroke::new(0.7, color_with_alpha(COLOR_PRIMARY_BLUE, 0.35)),
                );
                painter.text(
                    Pos2::new(x + 1.5, plot.top()),
                    egui::Align2::LEFT_TOP,
                    *lbl,
                    egui::FontId::monospace(7.0),
                    color_with_alpha(COLOR_PRIMARY_BLUE, 0.8),
                );
            }
            for &(t_ms, amp) in &taps {
                let x = plot.left() + (t_ms / max_time_ms.max(1.0)).clamp(0.0, 1.0) * plot.width();
                let y = plot.bottom() - amp.clamp(0.0, 1.0) * (plot.height() - 6.0);
                draw_spectral_stem(
                    &painter,
                    x,
                    plot.bottom(),
                    y,
                    1.6,
                    COLOR_SECONDARY_AMBER,
                    false,
                    1.8,
                );
            }
            let delay_lbl = format!("{delay_ms:.0}ms");
            let galley = painter.layout_no_wrap(
                delay_lbl,
                egui::FontId::monospace(7.5),
                Color32::from_gray(220),
            );
            let badge = Rect::from_min_size(
                Pos2::new(plot.right() - galley.size().x - 4.0, plot.top()),
                galley.size() + Vec2::new(4.0, 2.0),
            );
            painter.rect_filled(
                badge,
                CornerRadius::same(2),
                Color32::from_rgba_unmultiplied(14, 17, 23, 215),
            );
            painter.galley(
                badge.min + Vec2::new(2.0, 1.0),
                galley,
                Color32::from_gray(220),
            );
        }
        CsEffectPlot::ModFilter { points, is_phaser } => {
            let pts: Vec<Pos2> = points
                .iter()
                .map(|&(u, mag)| {
                    Pos2::new(
                        plot.left() + u * plot.width(),
                        plot.bottom() - mag.clamp(0.0, 1.0) * plot.height(),
                    )
                })
                .collect();
            let col = if is_phaser {
                COLOR_SECONDARY_AMBER
            } else {
                COLOR_PRIMARY_BLUE
            };
            painter.add(Shape::line(pts, Stroke::new(1.6, col)));
            painter.text(
                Pos2::new(plot.left() + 2.0, plot.top()),
                egui::Align2::LEFT_TOP,
                if is_phaser { "PHASER" } else { "CHO/FLA" },
                egui::FontId::monospace(7.5),
                col,
            );
        }
    }

    resp.on_hover_text("Polymorphic Reface CS Effect curve preview");
}

/// Renders a compact `48×20 px` visual micro-glyph from a cached [`CsSynthSnapshot`]
/// inside the Patch Bank sidebar without sending anything to hardware.
pub fn render_cs_patch_micro_glyph_snapshot(ui: &mut egui::Ui, snap: &CsSynthSnapshot) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(48.0, 20.0), Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(13, 16, 21));
    painter.rect_stroke(
        rect,
        CornerRadius::same(3),
        Stroke::new(0.8, Color32::from_rgb(46, 54, 68)),
        egui::StrokeKind::Inside,
    );

    // 1. OSC Type color pip (left)
    let osc_col = match snap.osc_type {
        CsOscType::MultiSaw => COLOR_PRIMARY_BLUE,
        CsOscType::Pulse => Color32::from_rgb(100, 215, 195),
        CsOscType::Sync => COLOR_SECONDARY_AMBER,
        CsOscType::RingMod => Color32::from_rgb(205, 125, 245),
        CsOscType::Fm => COLOR_ALERT_VERMILION,
    };
    painter.circle_filled(Pos2::new(rect.left() + 5.0, rect.center().y), 2.8, osc_col);

    // 2. Miniature 18 dB/oct Cutoff + Resonance silhouette (x: 10..26)
    let f_x0 = rect.left() + 10.0;
    let f_w = 15.0f32;
    let y_bot = rect.bottom() - 3.0;
    let y_top = rect.top() + 3.0;
    let cut_u = f32::from(snap.cutoff) / 127.0;
    let res_u = f32::from(snap.resonance) / 127.0;
    let knee_x = f_x0 + (0.15 + 0.72 * cut_u) * f_w;
    let y_pass = y_bot - 6.0;
    let y_peak = (y_pass - res_u * 7.5).max(y_top);
    let flt_pts = vec![
        Pos2::new(f_x0, y_pass),
        Pos2::new((knee_x - 2.0).max(f_x0), y_pass),
        Pos2::new(knee_x, y_peak),
        Pos2::new((knee_x + 3.5).min(f_x0 + f_w), y_bot),
    ];
    let flt_col = if is_near_self_oscillation(snap.resonance) {
        COLOR_ALERT_VERMILION
    } else {
        COLOR_PRIMARY_BLUE
    };
    painter.add(Shape::line(flt_pts, Stroke::new(1.2, flt_col)));

    // 3. Miniature ADSR silhouette (x: 27..41)
    let e_x0 = rect.left() + 27.0;
    let e_w = 14.0f32;
    let a_u = 0.08 + 0.25 * (f32::from(snap.attack) / 127.0);
    let d_u = 0.10 + 0.25 * (f32::from(snap.decay) / 127.0);
    let r_u = 0.10 + 0.22 * (f32::from(snap.release) / 127.0);
    let s_y = y_bot - (f32::from(snap.sustain) / 127.0) * (y_bot - y_top);
    let ex1 = e_x0 + a_u * e_w;
    let ex2 = (ex1 + d_u * e_w).min(e_x0 + e_w * 0.72);
    let ex3 = (ex2 + 2.0).min(e_x0 + e_w * 0.80);
    let ex4 = (ex3 + r_u * e_w).min(e_x0 + e_w);
    let env_col = if snap.eg_balance > 64 {
        COLOR_SECONDARY_AMBER
    } else {
        Color32::from_rgb(115, 220, 185)
    };
    painter.add(Shape::line(
        vec![
            Pos2::new(e_x0, y_bot),
            Pos2::new(ex1, y_top + 1.0),
            Pos2::new(ex2, s_y),
            Pos2::new(ex3, s_y),
            Pos2::new(ex4, y_bot),
        ],
        Stroke::new(1.1, env_col),
    ));

    // 4. Tiny active LFO / FX indicator pips (right edge)
    let lfo_on = snap.lfo_assign != CsLfoAssign::Off && snap.lfo_depth > 0;
    let fx_on = snap.fx_type != CsFxType::Off && snap.fx_depth > 0;
    painter.circle_filled(
        Pos2::new(rect.right() - 3.5, rect.top() + 5.5),
        1.6,
        if lfo_on {
            COLOR_SECONDARY_AMBER
        } else {
            color_with_alpha(COLOR_MUTED_SLATE, 0.25)
        },
    );
    painter.circle_filled(
        Pos2::new(rect.right() - 3.5, rect.bottom() - 5.5),
        1.6,
        if fx_on {
            COLOR_PRIMARY_BLUE
        } else {
            color_with_alpha(COLOR_MUTED_SLATE, 0.25)
        },
    );

    resp.on_hover_text(format!(
        "{} | Cut:{} Res:{} | ADSR {}/{}/{}/{}",
        snap.osc_type.short_label(),
        snap.cutoff,
        snap.resonance,
        snap.attack,
        snap.decay,
        snap.sustain,
        snap.release
    ));
}
