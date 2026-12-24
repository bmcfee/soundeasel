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

use crate::data::DxAlgorithm;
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

/// Default reference fundamental pitch (`A3 = 220 Hz`).
pub const DEFAULT_REF_F0_HZ: f32 = 220.0;
/// Maximum calibrated modulation index `I_max` at full modulator amplitude `1.0`.
pub const MOD_INDEX_MAX: f32 = 8.0;
/// Minimum sideband amplitude retained by [`compute_sidebands`].
const SIDEBAND_AMP_THRESHOLD: f32 = 0.015;
/// Maximum sideband components retained by [`compute_sidebands`].
const SIDEBAND_MAX_COMPONENTS: usize = 96;
/// Frequency merge tolerance (Hz) for near-coincident sidebands of identical carrier/fold provenance.
const SIDEBAND_MERGE_HZ: f32 = 0.5;
/// Cents per unit of Reface DX operator detune (`-64..=+63` spans roughly `±22.4 cents`).
const DETUNE_CENTS_PER_STEP: f32 = 0.35;

/// Lightweight operator frequency/pitch parameters extracted from [`RefaceDxState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpParams {
    /// `false` = Ratio mode (`0`), `true` = Fixed Hz mode (`1`).
    pub fixed_mode: bool,
    /// Coarse frequency parameter (`0..=31`).
    pub coarse: u8,
    /// Fine frequency parameter (`0..=99`).
    pub fine: u8,
    /// Raw detune (`0..=127`, centered at `64` => signed `-64..=+63`).
    pub detune: u8,
}

impl OpParams {
    /// Extracts operator frequency parameters for 0-based `op` (`0..=3`) from `state`.
    pub fn from_state(state: &RefaceDxState, op: u8) -> Self {
        let op = op.min(3);
        Self {
            fixed_mode: state.param(RefaceDxParamId::OpFreqMode(op)) != 0,
            coarse: state.param(RefaceDxParamId::OpFreqCoarse(op)).min(31),
            fine: state.param(RefaceDxParamId::OpFreqFine(op)).min(99),
            detune: state.param(RefaceDxParamId::OpDetune(op)).min(127),
        }
    }

    /// Signed detune value in `-64..=+63`.
    #[inline]
    pub fn signed_detune(&self) -> i8 {
        (i16::from(self.detune.min(127)) - 64) as i8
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

/// Computes the effective oscillator frequency in Hz for `op` at reference pitch `ref_f0_hz`.
///
/// - Ratio mode (`!fixed_mode`): `coarse == 0` maps `0.500 + fine * 0.005`, `coarse >= 1` maps
///   `coarse + fine * 0.01`, multiplied by `ref_f0_hz`.
/// - Fixed mode (`fixed_mode`): `10^((coarse % 4) + fine / 100.0)` spanning `1.000..=9772.37 Hz`.
/// - Detune (`0..=127`, signed `-64..=+63`): applies a monotonic cent offset (`0.35 cents/step`).
pub fn operator_freq_hz(op: &OpParams, ref_f0_hz: f32) -> f32 {
    let f0 = ref_f0_hz.max(1e-3);
    let fine = op.fine.min(99);
    let base_hz = if op.fixed_mode {
        10.0f32.powf(f32::from(op.coarse % 4) + f32::from(fine) / 100.0)
    } else {
        let ratio = if op.coarse == 0 {
            0.5 + f32::from(fine) * 0.005
        } else {
            f32::from(op.coarse.min(31)) + f32::from(fine) * 0.01
        };
        ratio * f0
    };

    let signed_dt = i32::from(op.detune.min(127)) - 64;
    if signed_dt == 0 {
        base_hz
    } else {
        let cents = (signed_dt as f32) * DETUNE_CENTS_PER_STEP;
        base_hz * 2.0f32.powf(cents / 1200.0)
    }
}

/// Computes an operator's effective frequency ratio relative to `ref_f0_hz`.
#[inline]
pub fn operator_ratio_relative_to_f0(op: &OpParams, ref_f0_hz: f32) -> f32 {
    let f0 = ref_f0_hz.max(1e-3);
    operator_freq_hz(op, f0) / f0
}

/// Converts a target Ratio (`0.50..=31.99`) back into Yamaha Reface DX `(coarse, fine)` bytes.
///
/// When `snap_integer` is `true`, ratios below `0.75` snap to `0.50` (`(0, 0)`) and ratios
/// `>= 0.75` snap to the nearest integer `1..=31` (`(c, 0)`).
pub fn ratio_to_coarse_fine(target_ratio: f32, snap_integer: bool) -> (u8, u8) {
    let r = if target_ratio.is_finite() {
        target_ratio.clamp(0.5, 31.99)
    } else {
        1.0
    };
    if snap_integer {
        if r < 0.75 {
            (0, 0)
        } else {
            (r.round().clamp(1.0, 31.0) as u8, 0)
        }
    } else if r < 1.0 {
        let fine = ((r - 0.5) / 0.005).round().clamp(0.0, 99.0) as u8;
        (0, fine)
    } else {
        let c = r.floor().clamp(1.0, 31.0) as u8;
        let fine_f = ((r - f32::from(c)) * 100.0).round();
        if fine_f >= 100.0 {
            if c < 31 {
                (c + 1, 0)
            } else {
                (31, 99)
            }
        } else {
            (c, fine_f.clamp(0.0, 99.0) as u8)
        }
    }
}

/// Converts a target Fixed-mode frequency in Hz (`1.0..=9772.37`) back into `(coarse, fine)` bytes.
pub fn fixed_hz_to_coarse_fine(target_hz: f32) -> (u8, u8) {
    let hz = if target_hz.is_finite() {
        target_hz.clamp(1.0, 9772.372)
    } else {
        440.0
    };
    let log_hz = hz.log10().clamp(0.0, 3.99);
    let c = log_hz.floor().clamp(0.0, 3.0) as u8;
    let fine_f = ((log_hz - f32::from(c)) * 100.0).round();
    if fine_f >= 100.0 {
        if c < 3 {
            (c + 1, 0)
        } else {
            (3, 99)
        }
    } else {
        (c, fine_f.clamp(0.0, 99.0) as u8)
    }
}

/// Pure-Rust Bessel function of the first kind `J_n(x)` supporting `n in 0..=16`
/// and `x in 0.0..=16.0` (and negative `x` via parity `J_n(-x) = (-1)^n J_n(x)`).
///
/// Uses an ascending power series in `f64` for small `|x| <= 2.0` and Miller's backward
/// recurrence normalized via Neumann's identity `J_0(x) + 2 * sum_{k>=1} J_{2k}(x) = 1`
/// for larger `|x|`.
pub fn bessel_jn(n: usize, x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    if x == 0.0 {
        return if n == 0 { 1.0 } else { 0.0 };
    }
    let sign = if x < 0.0 && (n % 2 == 1) { -1.0_f64 } else { 1.0_f64 };
    let ax = f64::from(x.abs());

    let val = if ax <= 2.0 {
        // Ascending power series: J_n(x) = (x/2)^n * sum_{k>=0} (-1)^k (x^2/4)^k / (k! (n+k)!)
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
        // Backward Miller recurrence normalized by J_0(x) + 2 * sum_{k>=1} J_{2k}(x) = 1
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

            // Rescale periodically to prevent overflow for large starting orders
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

/// Maps an operator's effective normalized amplitude (`0.0..=1.0`) to a calibrated
/// FM modulation index `I` using an exponential Yamaha-style level-to-index curve.
#[inline]
pub fn amp_to_mod_index(amp: f32) -> f32 {
    if !amp.is_finite() || amp <= 1e-4 {
        0.0
    } else {
        let a = amp.clamp(0.0, 1.0);
        MOD_INDEX_MAX * 2.0f32.powf((a - 1.0) * 6.0)
    }
}

/// Predicted Chowning FM spectral component on the positive frequency axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SidebandComponent {
    /// Positive frequency in Hz (negative-frequency sidebands reflected via `.abs()`).
    pub freq_hz: f32,
    /// Frequency ratio relative to `ref_f0_hz`.
    pub ratio_to_f0: f32,
    /// Amplitude weighted by carrier amplitude and `|J_n(I)|` (`0.0..=1.0`).
    pub amplitude: f32,
    /// `true` when the underlying `(f_c - n * f_m)` was `< 0.0` (phase-inverted foldover).
    pub folded: bool,
    /// 0-based carrier operator index (`0..=3`).
    pub carrier_op: u8,
    /// 0-based driving modulator operator (`None` for the carrier `n = 0` fundamental).
    pub source_mod_op: Option<u8>,
    /// Sideband order `|n|` (or `|n1| + |n2|` for compound combination tones).
    pub order: u8,
    /// Nearest positive integer harmonic `k >= 1` relative to `ref_f0_hz`.
    pub nearest_harmonic: u32,
    /// Signed deviation in cents from `nearest_harmonic * ref_f0_hz`.
    pub cents_from_harmonic: f32,
}

/// Depth of Chowning sideband expansion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebandMode {
    /// Direct carrier fundamental plus 1st-order `f_c ± n * f_m` sidebands (`n = 1..=12`).
    FirstOrder,
    /// Includes bounded parallel (`m1, m2 -> c`) and 2-hop serial (`m2 -> m1 -> c`) combination tones.
    Compound,
}

/// Spectral harmonicity classification derived from sideband cent deviations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HarmonicityClass {
    /// Amplitude-weighted deviation `<= 5 cents` from integer harmonics.
    Harmonic,
    /// Amplitude-weighted deviation in `(5, 30]` cents (chorus / beating regime).
    DetunedChorus,
    /// Amplitude-weighted deviation `> 30 cents` (inharmonic / metallic / bell regime).
    Inharmonic,
}

fn make_sideband(
    signed_freq_hz: f32,
    amplitude: f32,
    carrier_op: u8,
    source_mod_op: Option<u8>,
    order: u8,
    ref_f0_hz: f32,
) -> SidebandComponent {
    let folded = signed_freq_hz < 0.0;
    let freq_hz = signed_freq_hz.abs();
    let ratio_to_f0 = freq_hz / ref_f0_hz;
    let nearest_harmonic = ratio_to_f0.round().max(1.0) as u32;
    let target_hz = (nearest_harmonic as f32) * ref_f0_hz;
    let cents_from_harmonic = if freq_hz > 1e-4 && target_hz > 1e-4 {
        1200.0 * (freq_hz / target_hz).log2()
    } else {
        0.0
    };
    SidebandComponent {
        freq_hz,
        ratio_to_f0,
        amplitude: amplitude.clamp(0.0, 1.0),
        folded,
        carrier_op,
        source_mod_op,
        order,
        nearest_harmonic,
        cents_from_harmonic,
    }
}

/// Computes algorithm-aware Chowning FM sidebands for `state` and `alg` at `ref_f0_hz`
/// using per-operator effective amplitudes `op_amps` (`0.0..=1.0`).
pub fn compute_sidebands(
    state: &RefaceDxState,
    alg: &DxAlgorithm,
    ref_f0_hz: f32,
    op_amps: [f32; 4],
    mode: SidebandMode,
) -> Vec<SidebandComponent> {
    let f0 = ref_f0_hz.max(1e-3);

    let mut eff_amp = [0.0f32; 4];
    let mut freqs = [0.0f32; 4];
    let mut mod_idx = [0.0f32; 4];

    for op in 0..4usize {
        let enabled = state.param(RefaceDxParamId::OpEnabled(op as u8)) != 0;
        let a = if enabled && op_amps[op].is_finite() && op_amps[op] > 1e-4 {
            op_amps[op].clamp(0.0, 1.0)
        } else {
            0.0
        };
        eff_amp[op] = a;
        freqs[op] = operator_freq_hz(&OpParams::from_state(state, op as u8), f0);
        mod_idx[op] = amp_to_mod_index(a);
    }

    let mut raw: Vec<SidebandComponent> = Vec::with_capacity(64);

    for &c_1 in &alg.carriers {
        let c = usize::from(c_1.saturating_sub(1).min(3));
        if eff_amp[c] <= 1e-4 {
            continue;
        }

        // Direct active modulators feeding carrier `c`
        let direct_mods: Vec<usize> = alg
            .edges
            .iter()
            .filter_map(|&[src_1, dst_1]| {
                if dst_1 == c_1 {
                    let m = usize::from(src_1.saturating_sub(1).min(3));
                    (eff_amp[m] > 1e-4).then_some(m)
                } else {
                    None
                }
            })
            .collect();

        // Carrier fundamental (n = 0)
        let carrier_j0: f32 = direct_mods
            .iter()
            .map(|&m| bessel_jn(0, mod_idx[m]).abs())
            .product();
        let c0_amp = eff_amp[c] * carrier_j0;
        if c0_amp >= SIDEBAND_AMP_THRESHOLD {
            raw.push(make_sideband(freqs[c], c0_amp, c as u8, None, 0, f0));
        }

        // Direct 1st-order sidebands: f_c ± n * f_m (n = 1..=12)
        for &m in &direct_mods {
            let other_j0: f32 = direct_mods
                .iter()
                .filter(|&&o| o != m)
                .map(|&o| bessel_jn(0, mod_idx[o]).abs())
                .product();
            for n in 1usize..=12usize {
                let amp = eff_amp[c] * other_j0 * bessel_jn(n, mod_idx[m]).abs();
                if amp < SIDEBAND_AMP_THRESHOLD {
                    continue;
                }
                let nf = (n as f32) * freqs[m];
                raw.push(make_sideband(
                    freqs[c] + nf,
                    amp,
                    c as u8,
                    Some(m as u8),
                    n as u8,
                    f0,
                ));
                raw.push(make_sideband(
                    freqs[c] - nf,
                    amp,
                    c as u8,
                    Some(m as u8),
                    n as u8,
                    f0,
                ));
            }
        }

        if mode == SidebandMode::Compound {
            // 1. Parallel modulators into carrier: (m1, m2) -> c
            for i in 0..direct_mods.len() {
                for j in (i + 1)..direct_mods.len() {
                    let m1 = direct_mods[i];
                    let m2 = direct_mods[j];
                    let rest_j0: f32 = direct_mods
                        .iter()
                        .filter(|&&o| o != m1 && o != m2)
                        .map(|&o| bessel_jn(0, mod_idx[o]).abs())
                        .product();
                    let dom_mod = if mod_idx[m1] >= mod_idx[m2] { m1 } else { m2 };

                    for n1 in -6i32..=6i32 {
                        if n1 == 0 {
                            continue;
                        }
                        let j1 = bessel_jn(n1.unsigned_abs() as usize, mod_idx[m1]).abs();
                        if eff_amp[c] * rest_j0 * j1 < SIDEBAND_AMP_THRESHOLD {
                            continue;
                        }
                        for n2 in -4i32..=4i32 {
                            if n2 == 0 {
                                continue;
                            }
                            let j2 = bessel_jn(n2.unsigned_abs() as usize, mod_idx[m2]).abs();
                            let amp = eff_amp[c] * rest_j0 * j1 * j2;
                            if amp < SIDEBAND_AMP_THRESHOLD {
                                continue;
                            }
                            let signed_f =
                                freqs[c] + (n1 as f32) * freqs[m1] + (n2 as f32) * freqs[m2];
                            let order = (n1.unsigned_abs() + n2.unsigned_abs()) as u8;
                            raw.push(make_sideband(
                                signed_f,
                                amp,
                                c as u8,
                                Some(dom_mod as u8),
                                order,
                                f0,
                            ));
                        }
                    }
                }
            }

            // 2. 2-hop serial stacks: m2 -> m1 -> c
            for &m1 in &direct_mods {
                let m1_1 = (m1 + 1) as u8;
                let other_j0: f32 = direct_mods
                    .iter()
                    .filter(|&&o| o != m1)
                    .map(|&o| bessel_jn(0, mod_idx[o]).abs())
                    .product();
                for &[src_1, dst_1] in &alg.edges {
                    if dst_1 != m1_1 {
                        continue;
                    }
                    let m2 = usize::from(src_1.saturating_sub(1).min(3));
                    if eff_amp[m2] <= 1e-4 {
                        continue;
                    }
                    for n1 in -6i32..=6i32 {
                        if n1 == 0 {
                            continue;
                        }
                        let j1 = bessel_jn(n1.unsigned_abs() as usize, mod_idx[m1]).abs();
                        if eff_amp[c] * other_j0 * j1 < SIDEBAND_AMP_THRESHOLD {
                            continue;
                        }
                        for n2 in -4i32..=4i32 {
                            if n2 == 0 {
                                continue;
                            }
                            let j2 = bessel_jn(n2.unsigned_abs() as usize, mod_idx[m2]).abs();
                            let amp = eff_amp[c] * other_j0 * j1 * j2;
                            if amp < SIDEBAND_AMP_THRESHOLD {
                                continue;
                            }
                            let signed_f =
                                freqs[c] + (n1 as f32) * freqs[m1] + (n2 as f32) * freqs[m2];
                            let order = (n1.unsigned_abs() + n2.unsigned_abs()) as u8;
                            raw.push(make_sideband(
                                signed_f,
                                amp,
                                c as u8,
                                Some(m2 as u8),
                                order,
                                f0,
                            ));
                        }
                    }
                }
            }
        }
    }

    // Sort strongest first, merge near-identical frequencies with matching provenance, and cap to 96
    raw.sort_by(|a, b| b.amplitude.total_cmp(&a.amplitude));
    let mut merged: Vec<SidebandComponent> = Vec::with_capacity(raw.len().min(SIDEBAND_MAX_COMPONENTS));
    for comp in raw {
        if let Some(existing) = merged.iter_mut().find(|e| {
            e.carrier_op == comp.carrier_op
                && e.folded == comp.folded
                && (e.freq_hz - comp.freq_hz).abs() <= SIDEBAND_MERGE_HZ
        }) {
            existing.amplitude = existing.amplitude.max(comp.amplitude);
        } else {
            merged.push(comp);
            if merged.len() >= SIDEBAND_MAX_COMPONENTS {
                break;
            }
        }
    }
    merged
}

/// Classifies overall spectral harmonicity from amplitude-weighted cent deviation
/// to integer harmonics (`<= 5c` Harmonic, `5..=30c` DetunedChorus, `> 30c` Inharmonic).
pub fn classify_harmonicity(sidebands: &[SidebandComponent]) -> HarmonicityClass {
    let mut sum_w = 0.0f32;
    let mut sum_wc = 0.0f32;
    for s in sidebands {
        if s.amplitude > 0.0 && s.cents_from_harmonic.is_finite() {
            sum_w += s.amplitude;
            sum_wc += s.amplitude * s.cents_from_harmonic.abs();
        }
    }
    if sum_w <= 1e-6 {
        return HarmonicityClass::Harmonic;
    }
    let avg_cents = sum_wc / sum_w;
    if avg_cents <= 5.0 {
        HarmonicityClass::Harmonic
    } else if avg_cents <= 30.0 {
        HarmonicityClass::DetunedChorus
    } else {
        HarmonicityClass::Inharmonic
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

    #[test]
    fn bessel_jn_matches_reference_values_and_parseval_identity() {
        assert!((bessel_jn(0, 0.0) - 1.0).abs() < 1e-6);
        assert!(bessel_jn(1, 0.0).abs() < 1e-6);
        assert!(bessel_jn(5, 0.0).abs() < 1e-6);

        // First zero of J_0 at x ≈ 2.4048256
        assert!(
            bessel_jn(0, 2.4048256).abs() < 1e-4,
            "J_0(2.4048) = {}",
            bessel_jn(0, 2.4048256)
        );
        // Peak of J_1 at x ≈ 1.8411838 (~0.581865)
        assert!(
            (bessel_jn(1, 1.8411838) - 0.5819).abs() < 1e-3,
            "J_1(1.8412) = {}",
            bessel_jn(1, 1.8411838)
        );

        // Parseval energy identity: J_0(x)^2 + 2 * sum_{n>=1} J_n(x)^2 == 1.0
        for &x in &[1.0f32, 4.0, 8.0] {
            let j0 = bessel_jn(0, x);
            let mut energy = j0 * j0;
            for n in 1usize..=24usize {
                let jn = bessel_jn(n, x);
                energy += 2.0 * jn * jn;
            }
            assert!(
                (energy - 1.0).abs() < 1e-3,
                "Parseval identity failed at x={x}: energy={energy}"
            );
        }
    }

    #[test]
    fn operator_freq_hz_and_ratio_roundtrip_match_reface_dx_schema() {
        let f0 = 220.0f32; // A3
        let op_half = OpParams {
            fixed_mode: false,
            coarse: 0,
            fine: 0,
            detune: 64,
        };
        assert!((operator_freq_hz(&op_half, f0) - 110.0).abs() < 1e-3);
        assert!((operator_ratio_relative_to_f0(&op_half, f0) - 0.5).abs() < 1e-4);

        let op_one = OpParams {
            fixed_mode: false,
            coarse: 1,
            fine: 0,
            detune: 64,
        };
        assert!((operator_freq_hz(&op_one, f0) - 220.0).abs() < 1e-3);
        assert!((operator_ratio_relative_to_f0(&op_one, f0) - 1.0).abs() < 1e-4);

        // Detune is strictly monotonic around center 64
        let op_flat = OpParams {
            detune: 32,
            ..op_one
        };
        let op_sharp = OpParams {
            detune: 96,
            ..op_one
        };
        assert!(operator_freq_hz(&op_flat, f0) < operator_freq_hz(&op_one, f0));
        assert!(operator_freq_hz(&op_one, f0) < operator_freq_hz(&op_sharp, f0));

        // Fixed mode max: (coarse=3, fine=99) => 10^3.99 ≈ 9772.37 Hz
        let op_fixed_max = OpParams {
            fixed_mode: true,
            coarse: 3,
            fine: 99,
            detune: 64,
        };
        assert!(
            (operator_freq_hz(&op_fixed_max, f0) - 9772.372).abs() < 0.2,
            "got {}",
            operator_freq_hz(&op_fixed_max, f0)
        );

        // ratio_to_coarse_fine round-trips cleanly for 0.50 and integer ratios 1..=31
        assert_eq!(ratio_to_coarse_fine(0.50, true), (0, 0));
        assert_eq!(ratio_to_coarse_fine(0.50, false), (0, 0));
        for c in 1u8..=31u8 {
            assert_eq!(ratio_to_coarse_fine(f32::from(c), true), (c, 0));
            assert_eq!(ratio_to_coarse_fine(f32::from(c), false), (c, 0));
        }

        // Fixed Hz inverse round-trip
        let (fc, ff) = fixed_hz_to_coarse_fine(440.0);
        let recovered = operator_freq_hz(
            &OpParams {
                fixed_mode: true,
                coarse: fc,
                fine: ff,
                detune: 64,
            },
            f0,
        );
        assert!((recovered - 440.0).abs() < 10.0, "recovered {recovered} Hz");
    }

    #[test]
    fn compute_sidebands_classifies_harmonic_foldover_detuned_and_inharmonic() {
        let algos = crate::data::dx_algorithms();
        let algo1 = &algos.algorithms[0]; // 4->3->2->1 (OP1 carrier, OP2 direct mod)
        let f0 = 220.0f32;

        // 1. Integer ratio pair (fc = 1.0, fm = 2.0): strictly harmonic + foldover at fc - 1*fm = -1.0
        let mut st = RefaceDxState::default();
        st.set_param(RefaceDxParamId::OpFreqCoarse(0), 1);
        st.set_param(RefaceDxParamId::OpFreqFine(0), 0);
        st.set_param(RefaceDxParamId::OpFreqCoarse(1), 2);
        st.set_param(RefaceDxParamId::OpFreqFine(1), 0);
        let sbs_harm = compute_sidebands(&st, algo1, f0, [1.0, 0.85, 0.0, 0.0], SidebandMode::FirstOrder);
        assert!(!sbs_harm.is_empty());
        assert_eq!(classify_harmonicity(&sbs_harm), HarmonicityClass::Harmonic);
        for s in &sbs_harm {
            assert!(
                s.cents_from_harmonic.abs() < 1e-2,
                "expected ~0 cents deviation for integer ratios, got {s:?}"
            );
        }
        assert!(
            sbs_harm
                .iter()
                .any(|s| s.folded && (s.ratio_to_f0 - 1.0).abs() < 1e-3 && s.source_mod_op == Some(1)),
            "fc=1.0, fm=2.0 must emit a folded sideband at ratio 1.0 (from 1 - 2 = -1), got {sbs_harm:?}"
        );

        // 2. Non-integer ratio pair (fc = 1.0, fm = 1.41): Inharmonic
        st.set_param(RefaceDxParamId::OpFreqCoarse(1), 1);
        st.set_param(RefaceDxParamId::OpFreqFine(1), 41);
        let sbs_inharm =
            compute_sidebands(&st, algo1, f0, [1.0, 0.85, 0.0, 0.0], SidebandMode::Compound);
        assert_eq!(
            classify_harmonicity(&sbs_inharm),
            HarmonicityClass::Inharmonic
        );

        // 3. Slightly detuned integer pair -> DetunedChorus
        st.set_param(RefaceDxParamId::OpFreqCoarse(1), 2);
        st.set_param(RefaceDxParamId::OpFreqFine(1), 0);
        st.set_param(RefaceDxParamId::OpDetune(1), 98); // +34 steps ≈ +11.9 cents
        let sbs_detuned =
            compute_sidebands(&st, algo1, f0, [1.0, 0.85, 0.0, 0.0], SidebandMode::FirstOrder);
        assert_eq!(
            classify_harmonicity(&sbs_detuned),
            HarmonicityClass::DetunedChorus
        );

        // 4. Compound mode on 3-parallel-mod ALGO 5 caps cleanly at <= 96
        let algo5 = &algos.algorithms[4]; // (2+3+4)->1
        st.set_param(RefaceDxParamId::OpFreqCoarse(1), 2);
        st.set_param(RefaceDxParamId::OpFreqCoarse(2), 3);
        st.set_param(RefaceDxParamId::OpFreqCoarse(3), 5);
        st.set_param(RefaceDxParamId::OpFreqFine(2), 17);
        let sbs_comp =
            compute_sidebands(&st, algo5, f0, [1.0, 0.9, 0.85, 0.8], SidebandMode::Compound);
        assert!(!sbs_comp.is_empty());
        assert!(sbs_comp.len() <= 96);
    }
}
