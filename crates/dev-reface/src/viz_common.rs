//! Shared visualization math, colorblind-safe palette constants, and `egui::Painter`
//! primitives reused across the Yamaha Reface DX and Reface CS visual workspaces.

use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2};

/// Primary / Carrier / AEG blue (`#3F90DA`).
pub const COLOR_PRIMARY_BLUE: Color32 = Color32::from_rgb(0x3F, 0x90, 0xDA);
/// Secondary / Modulator / FEG amber (`#FFA90E`).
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

/// Pure-Rust Bessel function of the first kind `J_n(x)` supporting `n in 0..=16`
/// and `x in 0.0..=16.0` (and negative `x` via parity `J_n(-x) = (-1)^n J_n(x)`).
///
/// Uses an ascending power series in `f64` for `|x| <= 2.0` and Miller's backward
/// recurrence normalized via Neumann's identity `J_0(x) + 2 * sum_{k>=1} J_{2k}(x) = 1`
/// for larger `|x|`.
pub fn bessel_jn(n: usize, x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    if x == 0.0 {
        return if n == 0 { 1.0 } else { 0.0 };
    }
    let sign = if x < 0.0 && (n % 2 == 1) {
        -1.0_f64
    } else {
        1.0_f64
    };
    let ax = f64::from(x.abs());

    let val = if ax <= 2.0 {
        let half = 0.5 * ax;
        let mut fact = 1.0_f64;
        for i in 2..=n {
            fact *= i as f64;
        }
        let mut term = half.powi(n as i32) / fact;
        let mut sum = term;
        let q = half * half;
        for k in 1usize..=64usize {
            term = -term * q / ((k as f64) * ((n + k) as f64));
            sum += term;
            if term.abs() <= 1e-15 * sum.abs().max(1e-30) {
                break;
            }
        }
        sum
    } else {
        let mut m = (n.max(ax.ceil() as usize) + 32).max(40);
        if m % 2 == 1 {
            m += 1;
        }
        let mut j_next = 0.0_f64;
        let mut j_curr = 1e-30_f64;
        let mut j_target = 0.0_f64;
        let mut norm = 0.0_f64;

        for k in (1..=m).rev() {
            let j_prev = (2.0 * (k as f64) / ax) * j_curr - j_next;
            j_next = j_curr;
            j_curr = j_prev;

            if j_curr.abs() > 1e100 {
                j_curr *= 1e-100;
                j_next *= 1e-100;
                j_target *= 1e-100;
                norm *= 1e-100;
            }

            let idx = k - 1;
            if idx == n {
                j_target = j_curr;
            }
            if idx == 0 {
                norm += j_curr;
            } else if idx % 2 == 0 {
                norm += 2.0 * j_curr;
            }
        }
        if norm.abs() <= 1e-300 {
            0.0
        } else {
            j_target / norm
        }
    };

    (sign * val) as f32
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
pub fn draw_arrowhead(
    painter: &egui::Painter,
    tip: Pos2,
    dir: Vec2,
    size: f32,
    color: Color32,
) {
    let perp = Vec2::new(-dir.y, dir.x);
    let base = tip - dir * size;
    let left = base + perp * (size * 0.52);
    let right = base - perp * (size * 0.52);
    painter.add(Shape::convex_polygon(
        vec![tip, left, right],
        color,
        Stroke::NONE,
    ));
}

/// Draws a hollow diamond marker (used to distinguish phase-inverted negative-frequency foldovers).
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
        painter.line_segment([Pos2::new(tx, rect.top()), Pos2::new(tx, rect.bottom())], stroke);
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

/// Draws a crisp vertical time scrubber cursor line with a top triangular thumb.
pub fn draw_scrubber_cursor(
    painter: &egui::Painter,
    x: f32,
    ruler_bottom: f32,
    plot_bottom: f32,
) {
    painter.line_segment(
        [Pos2::new(x, ruler_bottom), Pos2::new(x, plot_bottom)],
        Stroke::new(1.5, Color32::from_rgba_unmultiplied(245, 250, 255, 210)),
    );
    let thumb = vec![
        Pos2::new(x, ruler_bottom),
        Pos2::new(x - 5.0, ruler_bottom - 8.0),
        Pos2::new(x + 5.0, ruler_bottom - 8.0),
    ];
    painter.add(Shape::convex_polygon(
        thumb,
        Color32::from_rgb(235, 245, 255),
        Stroke::new(1.0, Color32::from_rgb(35, 45, 60)),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freq_and_time_axis_helpers_round_trip() {
        for &f in &[25.0f32, 110.0, 220.0, 1000.0, 4400.0, 18_000.0] {
            let x = freq_to_x(f, 25.0, 18_000.0);
            let f2 = x_to_freq(x, 25.0, 18_000.0);
            assert!((f - f2).abs() / f < 1e-4, "freq round-trip failed: {f} -> {f2}");
        }

        let ticks = harmonic_grid_ticks(220.0, 55.0, 7040.0);
        assert!(ticks.iter().any(|t| (t.ratio - 0.5).abs() < 1e-4 && t.is_octave));
        assert!(ticks.iter().any(|t| (t.ratio - 1.0).abs() < 1e-4 && t.is_octave));
        assert!(ticks.iter().any(|t| (t.ratio - 3.0).abs() < 1e-4 && !t.is_octave));
        assert!(ticks.iter().any(|t| (t.ratio - 16.0).abs() < 1e-4 && t.is_octave));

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
