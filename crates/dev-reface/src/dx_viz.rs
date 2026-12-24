//! Pure, GUI-independent visualization math for the Yamaha Reface DX.
//!
//! Provides:
//! - 1-cycle feedback waveform generation (pure sine, Tomisawa 2-sample-averaged
//!   sawtooth self-PM, and odd-harmonic tanh square shaping)
//! - Monotonic, invertible rate-to-time envelope segment mapping
//! - Shared 4-operator rate/level trajectory and point-in-time evaluator
//!   (reusable by both the `egui` envelope plot and a future shadow FM simulator)
//! - Logarithmic/linear time-axis transforms and compact label formatters

use std::f32::consts::TAU;

use crate::dx::{RefaceDxParamId, RefaceDxState};

/// Fastest full-scale (`delta = 127`) envelope segment duration at `rate = 127` (2 ms).
pub const ENV_T_MIN_S: f32 = 0.002;
/// Slowest full-scale (`delta = 127`) envelope segment duration at `rate = 0` (8.0 s).
pub const ENV_T_MAX_S: f32 = 8.0;
/// Floor on level-delta scaling so zero-delta transitions remain editable and invertible.
pub const ENV_MIN_DELTA_SCALE: f32 = 0.05;
/// Knee constant `k` (in seconds) for logarithmic time axis mapping `ln(1 + t / k)`.
pub const LOG_TIME_KNEE_S: f32 = 0.15;
/// Maximum Tomisawa self-PM feedback modulation index (kept strictly below chaotic hunting).
const TOMISAWA_MAX_BETA: f32 = 1.35;

/// Generates one waveform cycle (`num_samples` points) representing an operator's
/// self-feedback harmonic shape.
///
/// - `fb_level == 0`: exact pure sine `sin(2 * pi * i / N)`.
/// - Sawtooth (`!fb_type_is_square`): runs 2 warmup cycles + 1 output cycle of
///   2-sample-averaged Tomisawa self-PM (`y[n] = sin(phase + beta * 0.5 * (y[n-1] + y[n-2]))`)
///   with `beta` mapped smoothly across `0.0..=1.35`.
/// - Square (`fb_type_is_square`): half-wave-symmetric odd-harmonic shaping
///   `tanh((1 + 7 * depth) * sin(theta)) / tanh(1 + 7 * depth)` normalized to `[-1.0, 1.0]`.
pub fn sample_feedback_cycle(fb_type_is_square: bool, fb_level: u8, num_samples: usize) -> Vec<f32> {
    if num_samples == 0 {
        return Vec::new();
    }

    let level = fb_level.min(127);
    let n_f = num_samples as f32;

    if level == 0 {
        return (0..num_samples)
            .map(|i| (TAU * (i as f32) / n_f).sin())
            .collect();
    }

    let depth = f32::from(level) / 127.0;

    if fb_type_is_square {
        let gain = 1.0 + 7.0 * depth;
        let inv_norm = 1.0 / gain.tanh();
        (0..num_samples)
            .map(|i| {
                let theta = TAU * (i as f32) / n_f;
                (gain * theta.sin()).tanh() * inv_norm
            })
            .collect()
    } else {
        let beta = TOMISAWA_MAX_BETA * depth;
        let mut y_prev1 = 0.0f32;
        let mut y_prev2 = 0.0f32;
        let warmup = num_samples * 2;
        let total = num_samples * 3;
        let mut out = Vec::with_capacity(num_samples);

        for n in 0..total {
            let phase = TAU * ((n % num_samples) as f32) / n_f;
            let fb = 0.5 * (y_prev1 + y_prev2);
            let y = (phase + beta * fb).sin();
            y_prev2 = y_prev1;
            y_prev1 = y;
            if n >= warmup {
                out.push(y);
            }
        }
        out
    }
}

/// Maps a Yamaha DX envelope rate (`0` = slowest .. `127` = fastest) and level delta
/// (`-127.0..=127.0`) to a segment duration in seconds.
///
/// Strictly decreasing with `rate`, and floored at `5%` of full-scale duration when
/// `delta_level == 0` so flat segments remain editable and invertible.
pub fn rate_to_segment_seconds(rate: u8, delta_level: f32) -> f32 {
    let r = f32::from(rate.min(127)) / 127.0;
    let t_full = ENV_T_MAX_S * (ENV_T_MIN_S / ENV_T_MAX_S).powf(r);
    let scale = (delta_level.abs() / 127.0).max(ENV_MIN_DELTA_SCALE);
    t_full * scale
}

/// Exact inverse of [`rate_to_segment_seconds`], converting a segment duration in seconds
/// and level delta back into a Yamaha DX rate clamped to `0..=127`.
pub fn segment_seconds_to_rate(seconds: f32, delta_level: f32) -> u8 {
    if !seconds.is_finite() {
        return if seconds.is_sign_positive() { 0 } else { 127 };
    }
    if seconds <= 0.0 {
        return 127;
    }
    let scale = (delta_level.abs() / 127.0).max(ENV_MIN_DELTA_SCALE);
    let t_full = (seconds / scale).clamp(ENV_T_MIN_S, ENV_T_MAX_S);
    let r = (t_full / ENV_T_MAX_S).ln() / (ENV_T_MIN_S / ENV_T_MAX_S).ln();
    (r * 127.0).round().clamp(0.0, 127.0) as u8
}

/// Active stage of a 4-stage Yamaha DX operator envelope at a given time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpEnvStage {
    Attack,
    Decay1,
    Decay2,
    Sustain,
    Release,
}

impl OpEnvStage {
    /// Short display label for readouts and tooltips.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Attack => "ATK",
            Self::Decay1 => "DCY1",
            Self::Decay2 => "DCY2",
            Self::Sustain => "SUS",
            Self::Release => "REL",
        }
    }
}

/// Instantaneous evaluation of one operator's envelope at time `t_s`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpEnvEval {
    /// Raw envelope level (`0.0..=127.0`).
    pub raw_level: f32,
    /// Normalized envelope level (`0.0..=1.0`).
    pub norm_level: f32,
    /// Level-weighted amplitude (`norm_level * (output_level / 127.0)` when enabled, else `0.0`).
    pub weighted_amp: f32,
    /// Active stage of the envelope.
    pub stage: OpEnvStage,
}

/// Time-level trajectory for one Yamaha Reface DX operator given a note-hold duration.
///
/// Breakpoints:
/// `(0.0, l4_init) -> (t1, l1) -> (t2, l2) -> (t3, l3) -> (t_release_start, l3) -> (t_release_end, l4)`
/// where `t_release_start = note_hold_s.max(t3)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpEnvTrajectory {
    pub l4_init: f32,
    pub t1: f32,
    pub l1: f32,
    pub t2: f32,
    pub l2: f32,
    pub t3: f32,
    pub l3: f32,
    pub t_release_start: f32,
    pub t_release_end: f32,
    pub l4: f32,
    pub output_level: u8,
    pub enabled: bool,
}

impl OpEnvTrajectory {
    /// Builds an operator envelope trajectory from `state` for 0-based operator `op` (`0..=3`).
    pub fn from_state(state: &RefaceDxState, op: u8, note_hold_s: f32) -> Self {
        let op = op.min(3);
        let r1 = state.param(RefaceDxParamId::OpEgRate(op, 1));
        let r2 = state.param(RefaceDxParamId::OpEgRate(op, 2));
        let r3 = state.param(RefaceDxParamId::OpEgRate(op, 3));
        let r4 = state.param(RefaceDxParamId::OpEgRate(op, 4));
        let l1 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 1)).min(127));
        let l2 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 2)).min(127));
        let l3 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 3)).min(127));
        let l4 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 4)).min(127));
        let output_level = state.param(RefaceDxParamId::OpLevel(op)).min(127);
        let enabled = state.param(RefaceDxParamId::OpEnabled(op)) != 0;

        Self::from_params(
            [r1, r2, r3, r4],
            [l1, l2, l3, l4],
            output_level,
            enabled,
            note_hold_s,
        )
    }

    /// Builds a trajectory directly from raw rates, levels, output level, enable flag, and hold time.
    pub fn from_params(
        rates: [u8; 4],
        levels: [f32; 4],
        output_level: u8,
        enabled: bool,
        note_hold_s: f32,
    ) -> Self {
        let l1 = levels[0].clamp(0.0, 127.0);
        let l2 = levels[1].clamp(0.0, 127.0);
        let l3 = levels[2].clamp(0.0, 127.0);
        let l4 = levels[3].clamp(0.0, 127.0);
        let l4_init = l4;

        let t1 = rate_to_segment_seconds(rates[0], l1 - l4_init);
        let t2 = t1 + rate_to_segment_seconds(rates[1], l2 - l1);
        let t3 = t2 + rate_to_segment_seconds(rates[2], l3 - l2);
        let hold = note_hold_s.max(0.0);
        let t_release_start = hold.max(t3);
        let t_release_end = t_release_start + rate_to_segment_seconds(rates[3], l4 - l3);

        Self {
            l4_init,
            t1,
            l1,
            t2,
            l2,
            t3,
            l3,
            t_release_start,
            t_release_end,
            l4,
            output_level: output_level.min(127),
            enabled,
        }
    }

    /// Returns the 6 `(time_s, raw_level)` vertices defining the piecewise-linear trajectory.
    #[inline]
    pub fn points(&self) -> [(f32, f32); 6] {
        [
            (0.0, self.l4_init),
            (self.t1, self.l1),
            (self.t2, self.l2),
            (self.t3, self.l3),
            (self.t_release_start, self.l3),
            (self.t_release_end, self.l4),
        ]
    }

    /// Evaluates this operator's envelope at time `t_s` (in seconds).
    pub fn evaluate_at(&self, t_s: f32) -> OpEnvEval {
        let (raw_level, stage) = if !t_s.is_finite() || t_s <= 0.0 {
            (self.l4_init, OpEnvStage::Attack)
        } else if t_s <= self.t1 {
            let frac = if self.t1 > 0.0 {
                (t_s / self.t1).clamp(0.0, 1.0)
            } else {
                1.0
            };
            (
                self.l4_init + (self.l1 - self.l4_init) * frac,
                OpEnvStage::Attack,
            )
        } else if t_s <= self.t2 {
            let dt = self.t2 - self.t1;
            let frac = if dt > 0.0 {
                ((t_s - self.t1) / dt).clamp(0.0, 1.0)
            } else {
                1.0
            };
            (self.l1 + (self.l2 - self.l1) * frac, OpEnvStage::Decay1)
        } else if t_s <= self.t3 {
            let dt = self.t3 - self.t2;
            let frac = if dt > 0.0 {
                ((t_s - self.t2) / dt).clamp(0.0, 1.0)
            } else {
                1.0
            };
            (self.l2 + (self.l3 - self.l2) * frac, OpEnvStage::Decay2)
        } else if t_s <= self.t_release_start {
            (self.l3, OpEnvStage::Sustain)
        } else if t_s < self.t_release_end {
            let dt = self.t_release_end - self.t_release_start;
            let frac = if dt > 0.0 {
                ((t_s - self.t_release_start) / dt).clamp(0.0, 1.0)
            } else {
                1.0
            };
            (self.l3 + (self.l4 - self.l3) * frac, OpEnvStage::Release)
        } else {
            (self.l4, OpEnvStage::Release)
        };

        let raw_clamped = raw_level.clamp(0.0, 127.0);
        let norm_level = raw_clamped / 127.0;
        let weighted_amp = if self.enabled {
            norm_level * (f32::from(self.output_level) / 127.0)
        } else {
            0.0
        };

        OpEnvEval {
            raw_level: raw_clamped,
            norm_level,
            weighted_amp,
            stage,
        }
    }
}

/// Evaluates all 4 operator envelopes in `state` at time `t_s` for the given `note_hold_s`.
///
/// Pure and GUI-independent so both the interactive UI scrubber and a future shadow FM
/// synthesizer can consume identical envelope trajectories.
pub fn evaluate_dx_envelopes_at(
    state: &RefaceDxState,
    note_hold_s: f32,
    t_s: f32,
) -> [OpEnvEval; 4] {
    std::array::from_fn(|i| {
        OpEnvTrajectory::from_state(state, i as u8, note_hold_s).evaluate_at(t_s)
    })
}

/// Maps time `t_s` in `[0.0, t_total_s]` to normalized horizontal axis coordinate `[0.0, 1.0]`.
pub fn time_to_axis_x(t_s: f32, t_total_s: f32, log_scale: bool) -> f32 {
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

/// Exact inverse of [`time_to_axis_x`], converting normalized `[0.0, 1.0]` back to seconds.
pub fn axis_x_to_time(x_norm: f32, t_total_s: f32, log_scale: bool) -> f32 {
    let total = t_total_s.max(1e-4);
    let x = x_norm.clamp(0.0, 1.0);
    if log_scale {
        let base = 1.0 + total / LOG_TIME_KNEE_S;
        (LOG_TIME_KNEE_S * (base.powf(x) - 1.0)).clamp(0.0, total)
    } else {
        x * total
    }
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

/// Formats an operator's frequency compactly for algorithm graph nodes and operator headers:
/// - Ratio mode (`mode == 0`): `×1.00`, `×0.50`, `×14.25`
/// - Fixed mode (`mode == 1`): Yamaha DX decade + log-fine Hz (`10^(coarse & 3) * 10^(fine / 100)`),
///   e.g. `440 Hz`, `2.51 kHz`.
pub fn format_op_freq_compact(mode: u8, coarse: u8, fine: u8) -> String {
    let fine = fine.min(99);
    if mode == 0 {
        if coarse == 0 {
            let ratio = 0.5 + f32::from(fine) * 0.005;
            format!("×{ratio:.2}")
        } else {
            format!("×{coarse}.{fine:02}")
        }
    } else {
        let decade = 10.0f32.powi(i32::from(coarse & 0x03));
        let hz = decade * 10.0f32.powf(f32::from(fine) / 100.0);
        if hz < 10.0 {
            format!("{hz:.1} Hz")
        } else if hz < 1000.0 {
            format!("{hz:.0} Hz")
        } else {
            format!("{:.2} kHz", hz / 1000.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_feedback_cycle_is_finite_bounded_and_pure_sine_at_zero() {
        let n = 64;
        let expected_sine: Vec<f32> = (0..n)
            .map(|i| (TAU * (i as f32) / (n as f32)).sin())
            .collect();

        for is_square in [false, true] {
            let zero = sample_feedback_cycle(is_square, 0, n);
            assert_eq!(zero.len(), n);
            for (a, b) in zero.iter().zip(expected_sine.iter()) {
                assert!(
                    (a - b).abs() < 1e-6,
                    "fb_level == 0 must match pure sine (is_square={is_square}): got {a}, expected {b}"
                );
            }

            for fb_level in 0u8..=127u8 {
                let cyc = sample_feedback_cycle(is_square, fb_level, n);
                assert_eq!(cyc.len(), n);
                for &v in &cyc {
                    assert!(
                        v.is_finite() && (-1.05..=1.05).contains(&v),
                        "sample out of bounds for is_square={is_square}, fb_level={fb_level}: {v}"
                    );
                }
            }
        }

        // Square mode maintains zero DC offset (half-wave odd symmetry)
        let sq_max = sample_feedback_cycle(true, 127, 64);
        let mean: f32 = sq_max.iter().sum::<f32>() / (sq_max.len() as f32);
        assert!(mean.abs() < 1e-5, "square waveform must have ~0 DC offset, got {mean}");

        // Edge case: 0 samples returns empty vec
        assert!(sample_feedback_cycle(false, 64, 0).is_empty());
    }

    #[test]
    fn rate_to_segment_seconds_is_strictly_decreasing_and_invertible() {
        // Strictly decreasing across rate 0 > rate 64 > rate 127 (and every adjacent pair)
        for delta in [0.0f32, 32.0, 64.0, 127.0] {
            let t0 = rate_to_segment_seconds(0, delta);
            let t64 = rate_to_segment_seconds(64, delta);
            let t127 = rate_to_segment_seconds(127, delta);
            assert!(
                t0 > t64 && t64 > t127 && t127 > 0.0,
                "expected t0 > t64 > t127 > 0 for delta={delta}, got ({t0}, {t64}, {t127})"
            );

            for r in 0u8..=126u8 {
                assert!(
                    rate_to_segment_seconds(r, delta) > rate_to_segment_seconds(r + 1, delta),
                    "rate_to_segment_seconds must be strictly decreasing at r={r}, delta={delta}"
                );
            }

            // Round-trip within +/- 1 for all r in 0..=127
            for r in 0u8..=127u8 {
                let secs = rate_to_segment_seconds(r, delta);
                let recovered = segment_seconds_to_rate(secs, delta);
                let err = (i16::from(recovered) - i16::from(r)).abs();
                assert!(
                    err <= 1,
                    "round-trip error > 1 for r={r}, delta={delta}: secs={secs}, recovered={recovered}"
                );
            }
        }
    }

    #[test]
    fn evaluate_dx_envelopes_at_matches_exact_breakpoints_and_enable_weighting() {
        let mut st = RefaceDxState::default();
        // Configure OP 1 (enabled, carrier, level 100) with distinct R1..R4 and L1..L4
        st.set_param(RefaceDxParamId::OpEnabled(0), 1);
        st.set_param(RefaceDxParamId::OpLevel(0), 100);
        st.set_param(RefaceDxParamId::OpEgRate(0, 1), 96);
        st.set_param(RefaceDxParamId::OpEgRate(0, 2), 64);
        st.set_param(RefaceDxParamId::OpEgRate(0, 3), 48);
        st.set_param(RefaceDxParamId::OpEgRate(0, 4), 72);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 1), 120);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 2), 90);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 3), 60);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 4), 10);

        // Configure OP 2 disabled with non-zero level -> weighted_amp must be 0.0
        st.set_param(RefaceDxParamId::OpEnabled(1), 0);
        st.set_param(RefaceDxParamId::OpLevel(1), 127);
        st.set_param(RefaceDxParamId::OpEgLevel(1, 1), 127);

        let hold_s = 1.5f32;
        let traj0 = OpEnvTrajectory::from_state(&st, 0, hold_s);

        let at_0 = evaluate_dx_envelopes_at(&st, hold_s, 0.0);
        assert!((at_0[0].raw_level - 10.0).abs() < 1e-4);
        assert_eq!(at_0[0].stage, OpEnvStage::Attack);
        assert_eq!(at_0[1].weighted_amp, 0.0);

        let at_t1 = evaluate_dx_envelopes_at(&st, hold_s, traj0.t1);
        assert!((at_t1[0].raw_level - 120.0).abs() < 1e-4);
        assert!((at_t1[0].norm_level - (120.0 / 127.0)).abs() < 1e-5);
        assert!((at_t1[0].weighted_amp - (120.0 / 127.0) * (100.0 / 127.0)).abs() < 1e-5);
        assert_eq!(at_t1[0].stage, OpEnvStage::Attack);
        assert_eq!(at_t1[1].weighted_amp, 0.0);

        let at_t2 = evaluate_dx_envelopes_at(&st, hold_s, traj0.t2);
        assert!((at_t2[0].raw_level - 90.0).abs() < 1e-4);
        assert_eq!(at_t2[0].stage, OpEnvStage::Decay1);

        let at_rel_start = evaluate_dx_envelopes_at(&st, hold_s, traj0.t_release_start);
        assert!((at_rel_start[0].raw_level - 60.0).abs() < 1e-4);

        let at_rel_end = evaluate_dx_envelopes_at(&st, hold_s, traj0.t_release_end);
        assert!((at_rel_end[0].raw_level - 10.0).abs() < 1e-4);
        assert_eq!(at_rel_end[0].stage, OpEnvStage::Release);

        let after_end = evaluate_dx_envelopes_at(&st, hold_s, traj0.t_release_end + 5.0);
        assert!((after_end[0].raw_level - 10.0).abs() < 1e-4);
        assert_eq!(after_end[0].stage, OpEnvStage::Release);
    }

    #[test]
    fn time_axis_log_and_linear_round_trip() {
        let total = 4.0f32;
        for log_scale in [false, true] {
            for i in 0..=20 {
                let t = total * (i as f32) / 20.0;
                let x = time_to_axis_x(t, total, log_scale);
                let t2 = axis_x_to_time(x, total, log_scale);
                assert!(
                    (t - t2).abs() < 1e-4,
                    "time axis round-trip failed (log={log_scale}): t={t}, x={x}, t2={t2}"
                );
            }
        }
    }

    #[test]
    fn format_op_freq_compact_handles_ratio_and_fixed() {
        assert_eq!(format_op_freq_compact(0, 1, 0), "×1.00");
        assert_eq!(format_op_freq_compact(0, 0, 0), "×0.50");
        assert_eq!(format_op_freq_compact(0, 2, 50), "×2.50");
        assert_eq!(format_op_freq_compact(1, 2, 64), "437 Hz");
        assert_eq!(format_op_freq_compact(1, 3, 0), "1.00 kHz");
    }
}
