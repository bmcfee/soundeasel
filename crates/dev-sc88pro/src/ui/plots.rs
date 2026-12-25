//! Parameter-space Bode, delay impulse, and bipolar offset plots for the Roland SC-88Pro.

use egui::{Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use midi_host_core::{subdivision_ms, NoteSubdivision};
use midi_host_ui::viz::{
    color_with_alpha, draw_hollow_diamond, draw_log_freq_db_grid, freq_to_x, paint_viz_frame,
    COLOR_ALERT_VERMILION, COLOR_MUTED_SLATE, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER,
};
use midi_host_ui::HostUiContext;

use crate::data::EfxAlgorithm;
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::sc88pro_viz::{
    compute_global_delay_taps, eq_2band_gain_db, evaluate_efx_bode_db, global_eq_params_hz_db,
    DelayTap,
};
use crate::state::Sc88ProState;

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
            Stroke::new(
                1.5,
                if resp.hovered() {
                    Color32::WHITE
                } else {
                    Color32::from_gray(30)
                },
            ),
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
        let pill_rect = Rect::from_center_size(Pos2::new(lbl_x, lbl_y), galley.size() + pad * 2.0);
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
