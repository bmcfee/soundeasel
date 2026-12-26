//! Shared synth-agnostic visualization math, colorblind-safe palette constants,
//! and compact `egui::Painter` primitives shared across SoundEasel synth UIs.

use egui::{Color32, CornerRadius, Pos2, Rect, Shape, Stroke, Vec2};

/// Primary / Carrier / AEG / Left-channel blue (`#3F90DA`).
pub const COLOR_PRIMARY_BLUE: Color32 = Color32::from_rgb(0x3F, 0x90, 0xDA);
/// Secondary / Modulator / FEG / Right-channel amber (`#FFA90E`).
pub const COLOR_SECONDARY_AMBER: Color32 = Color32::from_rgb(0xFF, 0xA9, 0x0E);
/// Accent / Alert / Feedback / Self-Oscillation vermilion (`#BD1F01`).
pub const COLOR_ALERT_VERMILION: Color32 = Color32::from_rgb(0xBD, 0x1F, 0x01);
/// Muted / Disabled / Grid slate-gray (`#94A4A2`).
pub const COLOR_MUTED_SLATE: Color32 = Color32::from_rgb(0x94, 0xA4, 0xA2);

/// Knee constant `k` (in seconds) for logarithmic envelope time axis mapping `ln(1 + t / k)`.
pub const LOG_TIME_KNEE_S: f32 = 0.15;

/// Returns `c` with its alpha channel scaled to `alpha` (`0.0..=1.0`).
#[inline]
pub fn color_with_alpha(c: Color32, alpha: f32) -> Color32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Maps frequency `freq_hz` onto normalized logarithmic horizontal coordinate `[0.0, 1.0]`
/// across `[min_hz, max_hz]`.
#[inline]
pub fn freq_to_x(freq_hz: f32, min_hz: f32, max_hz: f32) -> f32 {
    let lo = min_hz.max(1e-3);
    let hi = max_hz.max(lo * 1.01);
    let f = freq_hz.clamp(lo, hi);
    ((f.ln() - lo.ln()) / (hi.ln() - lo.ln())).clamp(0.0, 1.0)
}

/// Exact inverse of [`freq_to_x`], converting normalized `[0.0, 1.0]` back to Hz.
#[inline]
pub fn x_to_freq(x_norm: f32, min_hz: f32, max_hz: f32) -> f32 {
    let lo = min_hz.max(1e-3);
    let hi = max_hz.max(lo * 1.01);
    let u = x_norm.clamp(0.0, 1.0);
    (lo.ln() + u * (hi.ln() - lo.ln())).exp()
}

/// Reference harmonic grid tick along a log-frequency axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HarmonicTick {
    pub ratio: f32,
    pub freq_hz: f32,
    pub is_octave: bool,
}

/// Generates reference harmonic ticks (`0.5x`, `1x..=16x`, and `32x`) relative to `ref_f0_hz`
/// that fall within `[min_hz, max_hz]`, marking power-of-two octaves for emphasis.
pub fn harmonic_grid_ticks(ref_f0_hz: f32, min_hz: f32, max_hz: f32) -> Vec<HarmonicTick> {
    let f0 = ref_f0_hz.max(1e-3);
    let lo = min_hz.max(1e-3) * 0.99;
    let hi = max_hz.max(lo) * 1.01;
    let mut ticks = Vec::with_capacity(18);

    let sub_hz = 0.5 * f0;
    if sub_hz >= lo && sub_hz <= hi {
        ticks.push(HarmonicTick {
            ratio: 0.5,
            freq_hz: sub_hz,
            is_octave: true,
        });
    }
    for k in 1u32..=16u32 {
        let hz = (k as f32) * f0;
        if hz >= lo && hz <= hi {
            ticks.push(HarmonicTick {
                ratio: k as f32,
                freq_hz: hz,
                is_octave: k.is_power_of_two(),
            });
        }
    }
    let oct32 = 32.0 * f0;
    if oct32 >= lo && oct32 <= hi {
        ticks.push(HarmonicTick {
            ratio: 32.0,
            freq_hz: oct32,
            is_octave: true,
        });
    }
    ticks
}

/// Maps time `t_s` in `[0.0, t_total_s]` to normalized horizontal coordinate `[0.0, 1.0]`.
#[inline]
pub fn time_to_x(t_s: f32, t_total_s: f32, log_scale: bool) -> f32 {
    let total = t_total_s.max(1e-4);
    let t = t_s.clamp(0.0, total);
    if log_scale {
        let denom = (1.0 + total / LOG_TIME_KNEE_S).ln();
        if denom <= 1e-6 {
            0.0
        } else {
            ((1.0 + t / LOG_TIME_KNEE_S).ln() / denom).clamp(0.0, 1.0)
        }
    } else {
        (t / total).clamp(0.0, 1.0)
    }
}

/// Exact inverse of [`time_to_x`], converting normalized `[0.0, 1.0]` back to seconds.
#[inline]
pub fn x_to_time(x_norm: f32, t_total_s: f32, log_scale: bool) -> f32 {
    let total = t_total_s.max(1e-4);
    let x = x_norm.clamp(0.0, 1.0);
    if log_scale {
        let base = 1.0 + total / LOG_TIME_KNEE_S;
        (LOG_TIME_KNEE_S * (base.powf(x) - 1.0)).clamp(0.0, total)
    } else {
        x * total
    }
}

/// Converts a MIDI note number (`0..=127`) to frequency in Hz (`A4 = 69 = 440 Hz`).
#[inline]
pub fn midi_note_to_hz(note: u8) -> f32 {
    440.0 * 2.0f32.powf((f32::from(note.min(127)) - 69.0) / 12.0)
}

/// Formats a MIDI note number (`0..=127`) as scientific pitch notation (e.g. `57 -> "A3"`).
pub fn format_midi_note(note: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let n = note.min(127);
    let name = NAMES[usize::from(n % 12)];
    let octave = (i16::from(n) / 12) - 1;
    format!("{name}{octave}")
}

/// Formats a time duration compactly (`"2 ms"`, `"18 ms"`, `"0.42 s"`, `"2.5 s"`).
pub fn format_time_short(seconds: f32) -> String {
    let s = seconds.max(0.0);
    if s < 0.001 {
        format!("{:.1} ms", s * 1000.0)
    } else if s < 0.1 {
        format!("{:.0} ms", s * 1000.0)
    } else if s < 10.0 {
        format!("{s:.2} s")
    } else {
        format!("{s:.1} s")
    }
}

/// Formats a frequency compactly (`"8.5 Hz"`, `"440 Hz"`, `"2.5 kHz"`).
pub fn format_hz_short(hz: f32) -> String {
    if hz < 10.0 {
        format!("{hz:.1} Hz")
    } else if hz < 1000.0 {
        format!("{hz:.0} Hz")
    } else {
        format!("{:.1} kHz", hz / 1000.0)
    }
}

/// Draws a standard dark visualization canvas frame with subtle 1px border.
pub fn paint_viz_frame(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 16, 21));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(52, 60, 74)),
        egui::StrokeKind::Inside,
    );
}

/// Draws a logarithmic frequency × dB Bode grid inside `plot_rect` with left/bottom gutter labels.
#[allow(clippy::too_many_arguments)]
pub fn draw_log_freq_db_grid(
    painter: &egui::Painter,
    plot_rect: Rect,
    min_hz: f32,
    max_hz: f32,
    min_db: f32,
    max_db: f32,
    freq_ticks: &[f32],
    db_ticks: &[f32],
) {
    let span_db = (max_db - min_db).max(1e-3);
    let mut placed_db_y: Vec<f32> = Vec::with_capacity(db_ticks.len());

    // Draw all horizontal grid lines first and prioritize placing the 0 dB label.
    for &db in db_ticks {
        let yn = ((db - min_db) / span_db).clamp(0.0, 1.0);
        let y = plot_rect.bottom() - yn * plot_rect.height();
        let is_zero = db.abs() < 0.05;
        let stroke = if is_zero {
            Stroke::new(1.0, color_with_alpha(COLOR_MUTED_SLATE, 0.42))
        } else {
            Stroke::new(0.7, color_with_alpha(COLOR_MUTED_SLATE, 0.16))
        };
        painter.line_segment(
            [
                Pos2::new(plot_rect.left(), y),
                Pos2::new(plot_rect.right(), y),
            ],
            stroke,
        );
        if is_zero {
            placed_db_y.push(y);
            painter.text(
                Pos2::new(plot_rect.left() - 4.0, y),
                egui::Align2::RIGHT_CENTER,
                "0",
                egui::FontId::monospace(8.5),
                Color32::from_gray(155),
            );
        }
    }

    for &db in db_ticks {
        if db.abs() < 0.05 {
            continue;
        }
        let yn = ((db - min_db) / span_db).clamp(0.0, 1.0);
        let y = plot_rect.bottom() - yn * plot_rect.height();
        if placed_db_y.iter().any(|&py| (py - y).abs() < 13.0) {
            continue;
        }
        placed_db_y.push(y);
        painter.text(
            Pos2::new(plot_rect.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{db:+.0}"),
            egui::FontId::monospace(8.5),
            Color32::from_gray(145),
        );
    }

    let mut last_lbl_x = f32::NEG_INFINITY;
    for &hz in freq_ticks {
        if hz < min_hz || hz > max_hz {
            continue;
        }
        let xn = freq_to_x(hz, min_hz, max_hz);
        let x = plot_rect.left() + xn * plot_rect.width();
        painter.line_segment(
            [
                Pos2::new(x, plot_rect.top()),
                Pos2::new(x, plot_rect.bottom()),
            ],
            Stroke::new(0.7, color_with_alpha(COLOR_MUTED_SLATE, 0.18)),
        );
        if x - last_lbl_x >= 36.0 && (x <= plot_rect.right() - 18.0 || x >= plot_rect.right() - 2.0)
        {
            last_lbl_x = x;
            let lbl = if hz >= 1000.0 {
                format!("{}k", (hz / 1000.0).round() as i32)
            } else {
                format!("{}", hz.round() as i32)
            };
            let align = if x <= plot_rect.left() + 10.0 {
                egui::Align2::LEFT_TOP
            } else if x >= plot_rect.right() - 10.0 {
                egui::Align2::RIGHT_TOP
            } else {
                egui::Align2::CENTER_TOP
            };
            painter.text(
                Pos2::new(x, plot_rect.bottom() + 2.0),
                align,
                lbl,
                egui::FontId::monospace(8.5),
                Color32::from_gray(145),
            );
        }
    }
}

/// Draws a dashed or dotted polyline with uniform segment spacing along `pts`.
pub fn draw_dashed_polyline(
    painter: &egui::Painter,
    pts: &[Pos2],
    stroke: Stroke,
    dash_len: f32,
    gap_len: f32,
) {
    if pts.len() < 2 || dash_len <= 0.1 {
        return;
    }
    let period = dash_len + gap_len.max(0.1);
    let mut dist = 0.0f32;
    for win in pts.windows(2) {
        let a = win[0];
        let b = win[1];
        let seg = b - a;
        let seg_len = seg.length();
        if seg_len < 1e-4 {
            continue;
        }
        let dir = seg / seg_len;
        let mut cursor = 0.0f32;
        while cursor < seg_len {
            let phase = (dist + cursor) % period;
            if phase < dash_len {
                let run = (dash_len - phase).min(seg_len - cursor);
                let p0 = a + dir * cursor;
                let p1 = a + dir * (cursor + run);
                painter.line_segment([p0, p1], stroke);
                cursor += run;
            } else {
                let skip = (period - phase).min(seg_len - cursor);
                cursor += skip;
            }
        }
        dist += seg_len;
    }
}

/// Draws a filled triangular arrowhead pointing to `tip` along unit vector `dir`.
pub fn draw_arrowhead(painter: &egui::Painter, tip: Pos2, dir: Vec2, size: f32, color: Color32) {
    let d = dir.normalized();
    let perp = Vec2::new(-d.y, d.x);
    let base = tip - d * size;
    let left = base + perp * (size * 0.52);
    let right = base - perp * (size * 0.52);
    painter.add(Shape::convex_polygon(
        vec![tip, left, right],
        color,
        Stroke::NONE,
    ));
}

/// Draws a hollow diamond marker (used to distinguish phase-inverted negative-frequency foldovers
/// or inverted-polarity delay echoes).
pub fn draw_hollow_diamond(painter: &egui::Painter, center: Pos2, radius: f32, stroke: Stroke) {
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

/// Draws a vertical spectral stem with either a solid dot tip or hollow diamond foldover tip.
#[allow(clippy::too_many_arguments)]
pub fn draw_spectral_stem(
    painter: &egui::Painter,
    x: f32,
    base_y: f32,
    tip_y: f32,
    width: f32,
    color: Color32,
    folded: bool,
    tip_radius: f32,
) {
    let tip = Pos2::new(x, tip_y);
    painter.line_segment([Pos2::new(x, base_y), tip], Stroke::new(width, color));
    if folded {
        draw_hollow_diamond(painter, tip, tip_radius + 0.9, Stroke::new(1.25, color));
    } else {
        painter.circle_filled(tip, tip_radius, color);
    }
}

/// Draws reference harmonic vertical grid ticks (`0.5x, 1x..16x, 32x`) and octave axis labels
/// across `rect` over `[min_hz, max_hz]`.
#[allow(clippy::too_many_arguments)]
pub fn draw_harmonic_grid(
    painter: &egui::Painter,
    rect: Rect,
    axis_y: f32,
    ref_f0_hz: f32,
    min_hz: f32,
    max_hz: f32,
    show_hz_labels: bool,
) {
    let ticks = harmonic_grid_ticks(ref_f0_hz, min_hz, max_hz);
    let mut last_lbl_x = f32::NEG_INFINITY;
    for tick in ticks {
        let u = freq_to_x(tick.freq_hz, min_hz, max_hz);
        let tx = rect.left() + u * rect.width();
        let stroke = if tick.is_octave {
            Stroke::new(0.9, color_with_alpha(COLOR_MUTED_SLATE, 0.30))
        } else {
            Stroke::new(0.6, color_with_alpha(COLOR_MUTED_SLATE, 0.13))
        };
        painter.line_segment(
            [Pos2::new(tx, rect.top()), Pos2::new(tx, rect.bottom())],
            stroke,
        );
        if tick.is_octave && (tx - last_lbl_x >= 32.0) {
            last_lbl_x = tx;
            let lbl = if show_hz_labels {
                format_hz_short(tick.freq_hz)
            } else if tick.ratio < 1.0 {
                "0.5×".to_string()
            } else {
                format!("{}×", tick.ratio.round() as u32)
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
}

/// Draws a crisp vertical time scrubber cursor line with a downward triangular thumb
/// anchored below `ruler_bottom` (never extending into the top tick-label strip).
pub fn draw_scrubber_cursor(painter: &egui::Painter, x: f32, ruler_bottom: f32, plot_bottom: f32) {
    painter.line_segment(
        [Pos2::new(x, ruler_bottom), Pos2::new(x, plot_bottom)],
        Stroke::new(1.5, Color32::from_rgba_unmultiplied(245, 250, 255, 210)),
    );
    let thumb = vec![
        Pos2::new(x - 5.0, ruler_bottom),
        Pos2::new(x + 5.0, ruler_bottom),
        Pos2::new(x, ruler_bottom + 7.5),
    ];
    painter.add(Shape::convex_polygon(
        thumb,
        Color32::from_rgb(235, 245, 255),
        Stroke::new(1.0, Color32::from_rgb(35, 45, 60)),
    ));
}

/// Paints a neutral track and a signed bipolar bar (`signed_norm` in `-1.0..=1.0`),
/// either horizontally (centered horizontally, growing right/left) or vertically
/// (centered vertically, growing up/down).
#[allow(clippy::too_many_arguments)]
pub fn paint_bipolar_bar(
    painter: &egui::Painter,
    rect: Rect,
    signed_norm: f32,
    vertical: bool,
    pos_color: Color32,
    neg_color: Color32,
    fill_alpha: f32,
    draw_stroke: bool,
) {
    painter.rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(24, 28, 35));
    let clamped = if signed_norm.is_finite() {
        signed_norm.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if clamped.abs() <= 1e-4 {
        return;
    }

    let accent = if clamped >= 0.0 { pos_color } else { neg_color };
    let mag = clamped.abs();
    let bar_rect = if vertical {
        let mid_y = rect.center().y;
        let half_h = (rect.height() * 0.5).max(1.0);
        let h = mag * half_h;
        if clamped >= 0.0 {
            Rect::from_min_max(
                Pos2::new(rect.left() + 2.0, (mid_y - h).max(rect.top())),
                Pos2::new(rect.right() - 2.0, mid_y),
            )
        } else {
            Rect::from_min_max(
                Pos2::new(rect.left() + 2.0, mid_y),
                Pos2::new(rect.right() - 2.0, (mid_y + h).min(rect.bottom())),
            )
        }
    } else {
        let mid_x = rect.center().x;
        let half_w = (rect.width() * 0.5).max(1.0);
        let w = mag * half_w;
        if clamped >= 0.0 {
            Rect::from_min_max(
                Pos2::new(mid_x, rect.top() + 1.0),
                Pos2::new((mid_x + w).min(rect.right()), rect.bottom() - 1.0),
            )
        } else {
            Rect::from_min_max(
                Pos2::new((mid_x - w).max(rect.left()), rect.top() + 1.0),
                Pos2::new(mid_x, rect.bottom() - 1.0),
            )
        }
    };

    painter.rect_filled(
        bar_rect,
        CornerRadius::same(2),
        color_with_alpha(accent, fill_alpha),
    );
    if draw_stroke {
        painter.rect_stroke(
            bar_rect,
            CornerRadius::same(2),
            Stroke::new(1.0, accent),
            egui::StrokeKind::Inside,
        );
    }
}

/// Paints a signed diverging heatmap cell (`signed_norm` in `-1.0..=1.0`) with
/// proportional fill tint, bottom indicator bar, border, optional dirty dot, and text.
#[allow(clippy::too_many_arguments)]
pub fn paint_diverging_heatmap_cell(
    painter: &egui::Painter,
    rect: Rect,
    signed_norm: f32,
    pos_color: Color32,
    neg_color: Color32,
    label: &str,
    modified_dot: bool,
    border: Stroke,
) {
    let base_bg = Color32::from_rgb(27, 31, 39);
    painter.rect_filled(rect, CornerRadius::same(3), base_bg);

    let signed_t = if signed_norm.is_finite() {
        signed_norm.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if signed_t.abs() > 1e-4 {
        let (accent, mag) = if signed_t >= 0.0 {
            (pos_color, signed_t)
        } else {
            (neg_color, -signed_t)
        };
        painter.rect_filled(
            rect,
            CornerRadius::same(3),
            color_with_alpha(accent, 0.14 + 0.46 * mag),
        );
        let bar_w = (rect.width() * mag).max(2.0);
        let bar_rect = if signed_t >= 0.0 {
            Rect::from_min_size(
                Pos2::new(rect.left(), rect.bottom() - 3.0),
                Vec2::new(bar_w, 3.0),
            )
        } else {
            Rect::from_min_size(
                Pos2::new(rect.right() - bar_w, rect.bottom() - 3.0),
                Vec2::new(bar_w, 3.0),
            )
        };
        painter.rect_filled(bar_rect, CornerRadius::same(1), accent);
    }

    painter.rect_stroke(
        rect,
        CornerRadius::same(3),
        border,
        egui::StrokeKind::Inside,
    );

    if modified_dot {
        painter.circle_filled(
            Pos2::new(rect.right() - 4.0, rect.top() + 4.0),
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
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::monospace(9.0),
        text_col,
    );
}

/// Renders a compact horizontal segmented toggle strip for small option sets,
/// returning `true` if `current` changed.
pub fn segmented_toggle<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> bool {
    let mut changed = false;
    for &(val, label) in options {
        if ui.selectable_label(*current == val, label).clicked() && *current != val {
            *current = val;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freq_and_time_axis_helpers_round_trip() {
        for &f in &[25.0f32, 110.0, 220.0, 1000.0, 4400.0, 18_000.0] {
            let x = freq_to_x(f, 25.0, 18_000.0);
            let f2 = x_to_freq(x, 25.0, 18_000.0);
            assert!(
                (f - f2).abs() / f < 1e-4,
                "freq round-trip failed: {f} -> {f2}"
            );
        }

        let ticks = harmonic_grid_ticks(220.0, 55.0, 7040.0);
        assert!(ticks
            .iter()
            .any(|t| (t.ratio - 0.5).abs() < 1e-4 && t.is_octave));
        assert!(ticks
            .iter()
            .any(|t| (t.ratio - 1.0).abs() < 1e-4 && t.is_octave));
        assert!(ticks
            .iter()
            .any(|t| (t.ratio - 3.0).abs() < 1e-4 && !t.is_octave));
        assert!(ticks
            .iter()
            .any(|t| (t.ratio - 16.0).abs() < 1e-4 && t.is_octave));

        for log_scale in [false, true] {
            for i in 0..=10 {
                let t = 4.0 * (i as f32) / 10.0;
                let x = time_to_x(t, 4.0, log_scale);
                let t2 = x_to_time(x, 4.0, log_scale);
                assert!((t - t2).abs() < 1e-4);
            }
        }
    }
}
