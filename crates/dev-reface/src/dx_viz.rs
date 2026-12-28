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
pub use crate::viz_common::{
    bessel_jn, format_midi_note, format_time_short, midi_note_to_hz, LOG_TIME_KNEE_S,
};

/// Fastest full-scale (`delta = 127`) envelope segment duration at `rate = 127` (2 ms).
pub const ENV_T_MIN_S: f32 = 0.002;
/// Slowest full-scale (`delta = 127`) envelope segment duration at `rate = 0` (8.0 s).
pub const ENV_T_MAX_S: f32 = 8.0;
/// Floor on level-delta scaling so zero-delta transitions remain editable and invertible.
pub const ENV_MIN_DELTA_SCALE: f32 = 0.05;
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
pub fn sample_feedback_cycle(
    fb_type_is_square: bool,
    fb_level: u8,
    num_samples: usize,
) -> Vec<f32> {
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

/// Petroff-10 operator identity RGB triplets (`OP1` Blue, `OP2` Amber, `OP3` Cyan, `OP4` Violet).
pub const DX_OP_RGB: [[u8; 3]; 4] = [
    [0x3F, 0x90, 0xDA],
    [0xFF, 0xA9, 0x0E],
    [0x92, 0xDA, 0xDD],
    [0x83, 0x2D, 0xB6],
];

/// Fixed Yamaha Reface DX key-scaling breakpoint note (Middle C4 = MIDI 60).
pub const DX_KSC_BREAKPOINT_NOTE: u8 = 60;

/// Lower and upper frequency ratio bounds for the Pitch-Aligned Signal Tree (`0.5x..=32.0x`).
pub const SIGNAL_TREE_MIN_RATIO: f32 = 0.5;
pub const SIGNAL_TREE_MAX_RATIO: f32 = 32.0;

/// Spectrum dB floor (`-48.0 dB`).
pub const SPECTRUM_DB_FLOOR: f32 = -48.0;

/// Carrier level cap enforced on newly promoted carriers during a role-safe algorithm switch.
pub const ROLE_SAFE_CARRIER_CAP: u8 = 75;

/// Computes an operator's effective normalized gain `[0.0, 1.0]` factoring in:
/// - `OpEnabled` (`0`/`1`) and base `OpLevel` (`0..=127`)
/// - `OpVelSens` (`0..=127`) evaluated against `ref_vel` (`1..=127`)
/// - Keyboard Level Scaling (`OpKscLeftDepth/Curve`, `OpKscRightDepth/Curve`) around C4 (`60`)
pub fn effective_op_level(state: &RefaceDxState, op: u8, ref_note: u8, ref_vel: u8) -> f32 {
    let op = op.min(3);
    if state.param(RefaceDxParamId::OpEnabled(op)) == 0 {
        return 0.0;
    }
    let base_lvl = f32::from(state.param(RefaceDxParamId::OpLevel(op)).min(127));
    if base_lvl <= 0.0 {
        return 0.0;
    }

    let vel_sens = f32::from(state.param(RefaceDxParamId::OpVelSens(op)).min(127)) / 127.0;
    let vel_norm = f32::from(ref_vel.clamp(1, 127)) / 127.0;
    let vel_factor = 1.0 - (1.0 - vel_norm) * vel_sens * 0.85;
    let after_vel = (base_lvl * vel_factor).clamp(0.0, 127.0);

    let (depth, curve, dist) = if ref_note < DX_KSC_BREAKPOINT_NOTE {
        (
            state.param(RefaceDxParamId::OpKscLeftDepth(op)).min(127),
            state.param(RefaceDxParamId::OpKscLeftCurve(op)).min(3),
            f32::from(DX_KSC_BREAKPOINT_NOTE - ref_note) / 48.0,
        )
    } else if ref_note > DX_KSC_BREAKPOINT_NOTE {
        (
            state.param(RefaceDxParamId::OpKscRightDepth(op)).min(127),
            state.param(RefaceDxParamId::OpKscRightCurve(op)).min(3),
            f32::from(ref_note - DX_KSC_BREAKPOINT_NOTE) / 48.0,
        )
    } else {
        (0, 0, 0.0)
    };

    let d = dist.clamp(0.0, 1.0);
    let curve_signed = match curve {
        0 => -d,                                    // -LIN
        1 => -((2.0f32.powf(3.0 * d) - 1.0) / 7.0), // -EXP
        2 => (2.0f32.powf(3.0 * d) - 1.0) / 7.0,    // +EXP
        _ => d,                                     // +LIN
    };
    let delta = curve_signed * (f32::from(depth) / 127.0) * 64.0;
    ((after_vel + delta).clamp(0.0, 127.0)) / 127.0
}

/// Applies Keyboard Rate Scaling (`OpKscRate`, `0..=127`) at `ref_note` (`0..=127`)
/// to an operator's raw `[R1, R2, R3, R4]` envelope rates.
pub fn effective_eg_rates(state: &RefaceDxState, op: u8, ref_note: u8) -> [u8; 4] {
    let op = op.min(3);
    let raw = [
        state.param(RefaceDxParamId::OpEgRate(op, 1)).min(127),
        state.param(RefaceDxParamId::OpEgRate(op, 2)).min(127),
        state.param(RefaceDxParamId::OpEgRate(op, 3)).min(127),
        state.param(RefaceDxParamId::OpEgRate(op, 4)).min(127),
    ];
    let ksc_r = f32::from(state.param(RefaceDxParamId::OpKscRate(op)).min(127)) / 127.0;
    if ksc_r <= 0.0 {
        return raw;
    }
    let note_norm = ((f32::from(ref_note.clamp(21, 108)) - 36.0) / 60.0).clamp(0.0, 1.0);
    let boost = (note_norm * ksc_r * 32.0).round() as i16;
    raw.map(|r| ((i16::from(r) + boost).clamp(0, 127)) as u8)
}

impl OpEnvTrajectory {
    /// Builds an operator envelope trajectory scaled by velocity sensitivity and key level/rate scaling.
    pub fn from_state_scaled(
        state: &RefaceDxState,
        op: u8,
        note_hold_s: f32,
        ref_note: u8,
        ref_vel: u8,
    ) -> Self {
        let op = op.min(3);
        let rates = effective_eg_rates(state, op, ref_note);
        let l1 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 1)).min(127));
        let l2 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 2)).min(127));
        let l3 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 3)).min(127));
        let l4 = f32::from(state.param(RefaceDxParamId::OpEgLevel(op, 4)).min(127));
        let eff_lvl = (effective_op_level(state, op, ref_note, ref_vel) * 127.0)
            .round()
            .clamp(0.0, 127.0) as u8;
        let enabled = state.param(RefaceDxParamId::OpEnabled(op)) != 0;

        Self::from_params(rates, [l1, l2, l3, l4], eff_lvl, enabled, note_hold_s)
    }
}

/// Evaluates all 4 operator envelopes at time `t_s` incorporating Velocity Sensitivity,
/// Key Level Scaling, and Key Rate Scaling for `(ref_note, ref_vel)`.
pub fn evaluate_dx_envelopes_scaled(
    state: &RefaceDxState,
    note_hold_s: f32,
    t_s: f32,
    ref_note: u8,
    ref_vel: u8,
) -> [OpEnvEval; 4] {
    std::array::from_fn(|i| {
        OpEnvTrajectory::from_state_scaled(state, i as u8, note_hold_s, ref_note, ref_vel)
            .evaluate_at(t_s)
    })
}

/// Maps time `t_s` in `[0.0, t_total_s]` to normalized horizontal axis coordinate `[0.0, 1.0]`.
#[inline]
pub fn time_to_axis_x(t_s: f32, t_total_s: f32, log_scale: bool) -> f32 {
    crate::viz_common::time_to_x(t_s, t_total_s, log_scale)
}

/// Exact inverse of [`time_to_axis_x`], converting normalized `[0.0, 1.0]` back to seconds.
#[inline]
pub fn axis_x_to_time(x_norm: f32, t_total_s: f32, log_scale: bool) -> f32 {
    crate::viz_common::x_to_time(x_norm, t_total_s, log_scale)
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

/// Deterministic vertical lane & bounding rectangle for one operator pin on the Ratio & Sideband Ruler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RulerPinLayout {
    pub op_idx: usize,
    pub anchor_x: f32,
    pub lane: usize,
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

/// Assigns deterministic, pairwise non-overlapping vertical lanes for `(op_idx, anchor_x, pill_width)`
/// operator pins along the Ratio & Sideband Ruler horizontal range `[min_x, max_x]`.
pub fn compute_ruler_pin_lanes(
    pins: &[(usize, f32, f32)],
    base_y: f32,
    lane_height: f32,
    pill_height: f32,
    min_x: f32,
    max_x: f32,
) -> Vec<RulerPinLayout> {
    let mut placed: Vec<RulerPinLayout> = Vec::with_capacity(pins.len());
    let span_w = (max_x - min_x).max(1.0);
    const H_PAD: f32 = 2.0;

    for &(op_idx, anchor_x, raw_w) in pins {
        let pill_w = raw_w.clamp(12.0, span_w);
        let max_left = (max_x - pill_w).max(min_x);
        let pill_min_x = (anchor_x - pill_w * 0.5).clamp(min_x, max_left);
        let pill_max_x = (pill_min_x + pill_w).min(max_x);

        let mut lane = 0usize;
        loop {
            let collides = placed.iter().any(|existing| {
                existing.lane == lane
                    && !(pill_max_x + H_PAD <= existing.min_x
                        || pill_min_x >= existing.max_x + H_PAD)
            });
            if !collides {
                break;
            }
            lane += 1;
        }

        let pill_min_y = base_y + (lane as f32) * lane_height;
        placed.push(RulerPinLayout {
            op_idx,
            anchor_x,
            lane,
            min_x: pill_min_x,
            min_y: pill_min_y,
            max_x: pill_max_x,
            max_y: pill_min_y + pill_height,
        });
    }

    placed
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
    let mut merged: Vec<SidebandComponent> =
        Vec::with_capacity(raw.len().min(SIDEBAND_MAX_COMPONENTS));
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

/// Classifies overall spectral harmonicity directly from [`SignalTreeStem`] entries
/// with zero heap allocation (`<= 5c` Harmonic, `5..=30c` DetunedChorus, `> 30c` Inharmonic).
pub fn classify_signal_tree_harmonicity(stems: &[SignalTreeStem]) -> HarmonicityClass {
    let mut sum_w = 0.0f32;
    let mut sum_wc = 0.0f32;
    for s in stems {
        if s.amplitude_linear > 0.0 && s.freq_ratio.is_finite() && s.freq_ratio > 1e-4 {
            let k = s.freq_ratio.round().max(1.0);
            let cents = (1200.0 * (s.freq_ratio / k).log2()).abs();
            if cents.is_finite() {
                sum_w += s.amplitude_linear;
                sum_wc += s.amplitude_linear * cents;
            }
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

/// Maps a frequency ratio `0.5x..=32.0x` logarithmically onto `[0.0, 1.0]`.
#[inline]
pub fn ratio_to_tree_x_norm(ratio: f32) -> f32 {
    let min_l = SIGNAL_TREE_MIN_RATIO.log2(); // -1.0
    let max_l = SIGNAL_TREE_MAX_RATIO.log2(); //  5.0
    let safe = if ratio.is_finite() && ratio > 0.0 {
        ratio.clamp(SIGNAL_TREE_MIN_RATIO, SIGNAL_TREE_MAX_RATIO)
    } else {
        1.0
    };
    ((safe.log2() - min_l) / (max_l - min_l)).clamp(0.0, 1.0)
}

/// Inverse of [`ratio_to_tree_x_norm`], mapping `[0.0, 1.0]` back into `[0.5x..=32.0x]`.
#[inline]
pub fn tree_x_norm_to_ratio(x_norm: f32) -> f32 {
    let min_l = SIGNAL_TREE_MIN_RATIO.log2();
    let max_l = SIGNAL_TREE_MAX_RATIO.log2();
    let t = x_norm.clamp(0.0, 1.0);
    2.0f32.powf(min_l + t * (max_l - min_l))
}

/// Computes topological modulation DAG depth (`0..=3`) for each operator `OP1..=OP4`.
///
/// Carriers sit at depth `0`; every modulator depth equals `1 + max(depth(child))`.
pub fn compute_algo_depths(alg: &DxAlgorithm) -> [u8; 4] {
    let mut depths: [Option<u8>; 4] = [None; 4];
    for &c_1 in &alg.carriers {
        let c = usize::from(c_1.saturating_sub(1).min(3));
        depths[c] = Some(0);
    }
    for _ in 0..4 {
        let mut changed = false;
        for &[src_1, dst_1] in &alg.edges {
            let src = usize::from(src_1.saturating_sub(1).min(3));
            let dst = usize::from(dst_1.saturating_sub(1).min(3));
            if let Some(d_dst) = depths[dst] {
                let candidate = d_dst.saturating_add(1).min(3);
                if depths[src].is_none_or(|cur| candidate > cur) {
                    depths[src] = Some(candidate);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    depths.map(|d| d.unwrap_or(1))
}

/// Computes backward dead-branch reachability from active carriers (`depth == 0`,
/// `enabled[c]`, and `eff_levels[c] > 0.0`).
pub fn compute_op_reachability(
    alg: &DxAlgorithm,
    enabled: [bool; 4],
    eff_levels: [f32; 4],
) -> [bool; 4] {
    let active = |i: usize| enabled[i] && eff_levels[i].is_finite() && eff_levels[i] > 1e-4;
    let mut reachable = [false; 4];
    for &c_1 in &alg.carriers {
        let c = usize::from(c_1.saturating_sub(1).min(3));
        if active(c) {
            reachable[c] = true;
        }
    }
    for _ in 0..4 {
        let mut changed = false;
        for &[src_1, dst_1] in &alg.edges {
            let src = usize::from(src_1.saturating_sub(1).min(3));
            let dst = usize::from(dst_1.saturating_sub(1).min(3));
            if reachable[dst] && active(src) && !reachable[src] {
                reachable[src] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    reachable
}

/// Pure geometric layout of one operator node inside the Pitch-Aligned Signal Tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SignalTreeNodeLayout {
    pub op: u8,
    pub depth: u8,
    pub is_carrier: bool,
    pub reachable: bool,
    pub ratio: f32,
    /// Ideal X center coordinate aligned to the shared harmonic log-frequency axis.
    pub anchor_x: f32,
    /// `-1` if ratio `< 0.5`, `+1` if ratio `> 32.0`, else `0`.
    pub out_of_range: i8,
    /// Bounding rectangle `[min_x, min_y, max_x, max_y]`.
    pub rect: [f32; 4],
}

/// Pure geometric layout of one directed modulation edge in the Signal Tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SignalTreeEdgeLayout {
    pub src: u8,
    pub dst: u8,
    pub start: [f32; 2],
    pub end: [f32; 2],
    pub weight: f32,
    pub reachable: bool,
}

/// Complete layout for a Pitch-Aligned Signal Tree frame.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalTreeLayout {
    pub algo_id: u8,
    pub max_depth: u8,
    pub tier_ys: [f32; 4],
    pub nodes: [SignalTreeNodeLayout; 4],
    pub edges: Vec<SignalTreeEdgeLayout>,
}

fn rects_overlap(a: [f32; 4], b: [f32; 4], pad: f32) -> bool {
    a[0] < b[2] + pad && b[0] < a[2] + pad && a[1] < b[3] + pad && b[1] < a[3] + pad
}

/// Computes deterministic Pitch-Aligned Signal Tree layout inside `tree_bounds = [min_x, min_y, max_x, max_y]`
/// for node dimensions `node_size = [w, h]`.
#[allow(clippy::too_many_arguments)]
pub fn compute_signal_tree_layout(
    state: &RefaceDxState,
    algo_override: Option<u8>,
    ref_note: u8,
    ref_vel: u8,
    op_amps: [f32; 4],
    tree_bounds: [f32; 4],
    node_size: [f32; 2],
) -> SignalTreeLayout {
    let algos = crate::data::dx_algorithms();
    let algo_idx = usize::from(algo_override.unwrap_or_else(|| state.algorithm()).min(11));
    let alg = &algos.algorithms[algo_idx];
    let f0 = midi_note_to_hz(ref_note.min(127)).max(1.0);

    let depths = compute_algo_depths(alg);
    let max_depth = depths.iter().copied().max().unwrap_or(0);
    let enabled = std::array::from_fn::<bool, 4, _>(|i| {
        state.param(RefaceDxParamId::OpEnabled(i as u8)) != 0
    });
    let eff_levels =
        std::array::from_fn::<f32, 4, _>(|i| effective_op_level(state, i as u8, ref_note, ref_vel));
    let reachable_amps = std::array::from_fn::<f32, 4, _>(|i| {
        if eff_levels[i] <= 1e-4 {
            0.0
        } else {
            op_amps[i].clamp(0.0, 1.0).max(eff_levels[i])
        }
    });
    let reachable = compute_op_reachability(alg, enabled, eff_levels);

    let min_x = tree_bounds[0];
    let min_y = tree_bounds[1];
    let max_x = tree_bounds[2].max(min_x + 40.0);
    let max_y = tree_bounds[3].max(min_y + 40.0);
    let w = node_size[0].max(24.0).min((max_x - min_x) * 0.45);
    let h = node_size[1].max(16.0).min((max_y - min_y) * 0.45);

    let y_top = min_y + h * 0.5 + 4.0;
    let y_bot = (max_y - h * 0.5 - 4.0).max(y_top);
    let mut tier_ys = [y_bot; 4];
    if max_depth > 0 {
        for (d, slot) in tier_ys
            .iter_mut()
            .enumerate()
            .take(usize::from(max_depth) + 1)
        {
            let frac = (d as f32) / f32::from(max_depth);
            *slot = y_bot - frac * (y_bot - y_top);
        }
    }

    let mut nodes: [SignalTreeNodeLayout; 4] = std::array::from_fn(|i| {
        let op = i as u8;
        let op_p = OpParams::from_state(state, op);
        let ratio = operator_ratio_relative_to_f0(&op_p, f0);
        let out_of_range = if ratio < SIGNAL_TREE_MIN_RATIO - 1e-4 {
            -1
        } else if ratio > SIGNAL_TREE_MAX_RATIO + 1e-4 {
            1
        } else {
            0
        };
        let x_norm = ratio_to_tree_x_norm(ratio);
        let anchor_x = (min_x + w * 0.5) + x_norm * ((max_x - min_x) - w).max(1.0);
        let cx = anchor_x.clamp(min_x + w * 0.5, max_x - w * 0.5);
        let cy = tier_ys[usize::from(depths[i].min(3))];
        SignalTreeNodeLayout {
            op,
            depth: depths[i],
            is_carrier: alg.is_carrier(op + 1),
            reachable: reachable[i],
            ratio,
            anchor_x,
            out_of_range,
            rect: [cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5],
        }
    });

    // De-overlap operators colliding in BOTH depth AND horizontal bounding box.
    const PAD: f32 = 3.0;
    for d in 0u8..=max_depth {
        let mut same_tier: Vec<usize> = (0..4).filter(|&i| depths[i] == d).collect();
        same_tier.sort_by(|&a, &b| {
            nodes[a]
                .anchor_x
                .total_cmp(&nodes[b].anchor_x)
                .then_with(|| a.cmp(&b))
        });

        // Build horizontal collision clusters within tier `d`
        let mut idx = 0usize;
        while idx < same_tier.len() {
            let mut end = idx + 1;
            let mut cluster_max_r = nodes[same_tier[idx]].rect[2];
            while end < same_tier.len() {
                let next_i = same_tier[end];
                if nodes[next_i].rect[0] < cluster_max_r + PAD {
                    cluster_max_r = cluster_max_r.max(nodes[next_i].rect[2]);
                    end += 1;
                } else {
                    break;
                }
            }
            let k = end - idx;
            if k > 1 {
                let base_y = tier_ys[usize::from(d)];
                let v_step = h + 4.0;
                // Check if vertical sub-lanes fit without colliding with adjacent tiers;
                // otherwise mix sub-lane + horizontal fan-out so all k rects remain disjoint.
                let min_allowed_y = min_y + h * 0.5 + 2.0;
                let max_allowed_y = max_y - h * 0.5 - 2.0;
                let needed_span = (k as f32 - 1.0) * v_step;
                if needed_span <= (max_allowed_y - min_allowed_y) && max_depth == 0 {
                    for (pos, &op_idx) in same_tier[idx..end].iter().enumerate() {
                        let offset = (pos as f32 - (k as f32 - 1.0) * 0.5) * v_step;
                        let cy = (base_y + offset).clamp(min_allowed_y, max_allowed_y);
                        let cx = (nodes[op_idx].rect[0] + nodes[op_idx].rect[2]) * 0.5;
                        nodes[op_idx].rect =
                            [cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5];
                    }
                } else {
                    // Use up to 2 vertical sub-lanes and horizontal nudge if needed
                    let rows = if (k >= 3 && (max_allowed_y - min_allowed_y) >= v_step * 1.5)
                        || (k == 2
                            && (max_allowed_y - min_allowed_y) >= v_step * 2.0
                            && max_depth <= 1)
                    {
                        2
                    } else {
                        1
                    };
                    let cols = k.div_ceil(rows);
                    let h_step = (w + 6.0)
                        .min(((max_x - min_x) - w) / (cols.saturating_sub(1).max(1) as f32));
                    let center_x_sum: f32 = same_tier[idx..end]
                        .iter()
                        .map(|&op_i| nodes[op_i].anchor_x)
                        .sum();
                    let mean_x = center_x_sum / (k as f32);
                    for (pos, &op_idx) in same_tier[idx..end].iter().enumerate() {
                        let r = pos / cols;
                        let c = pos % cols;
                        let dx = (c as f32 - (cols as f32 - 1.0) * 0.5) * h_step;
                        let dy = if rows > 1 {
                            (r as f32 - (rows as f32 - 1.0) * 0.5) * (h + 3.0)
                        } else {
                            0.0
                        };
                        let cx = (mean_x + dx).clamp(min_x + w * 0.5, max_x - w * 0.5);
                        let cy = (base_y + dy).clamp(min_allowed_y, max_allowed_y);
                        nodes[op_idx].rect =
                            [cx - w * 0.5, cy - h * 0.5, cx + w * 0.5, cy + h * 0.5];
                    }
                }
            }
            idx = end;
        }
    }

    // Final safety guarantee: ensure zero residual pairwise rectangle intersections even in tight bounds.
    for pass in 0..8 {
        let mut any_overlap = false;
        for i in 0..4 {
            for j in (i + 1)..4 {
                if rects_overlap(nodes[i].rect, nodes[j].rect, 1.5) {
                    any_overlap = true;
                    let step_x = w * 0.55 + 2.0;
                    let step_y = h * 0.55 + 2.0;
                    if pass % 2 == 0 && (max_x - min_x) > w * 2.1 {
                        let ci = (nodes[i].rect[0] + nodes[i].rect[2]) * 0.5;
                        let cj = (nodes[j].rect[0] + nodes[j].rect[2]) * 0.5;
                        let (left_i, right_i) = if ci <= cj { (i, j) } else { (j, i) };
                        let l_cx = (nodes[left_i].rect[0] + nodes[left_i].rect[2]) * 0.5;
                        let r_cx = (nodes[right_i].rect[0] + nodes[right_i].rect[2]) * 0.5;
                        let nl = (l_cx - step_x).clamp(min_x + w * 0.5, max_x - w * 1.5 - 2.0);
                        let nr = (r_cx + step_x).clamp(nl + w + 2.0, max_x - w * 0.5);
                        let ly = (nodes[left_i].rect[1] + nodes[left_i].rect[3]) * 0.5;
                        let ry = (nodes[right_i].rect[1] + nodes[right_i].rect[3]) * 0.5;
                        nodes[left_i].rect =
                            [nl - w * 0.5, ly - h * 0.5, nl + w * 0.5, ly + h * 0.5];
                        nodes[right_i].rect =
                            [nr - w * 0.5, ry - h * 0.5, nr + w * 0.5, ry + h * 0.5];
                    } else {
                        let yi = (nodes[i].rect[1] + nodes[i].rect[3]) * 0.5;
                        let yj = (nodes[j].rect[1] + nodes[j].rect[3]) * 0.5;
                        let (top_i, bot_i) = if yi <= yj { (i, j) } else { (j, i) };
                        let ty = (nodes[top_i].rect[1] + nodes[top_i].rect[3]) * 0.5;
                        let by = (nodes[bot_i].rect[1] + nodes[bot_i].rect[3]) * 0.5;
                        let nt = (ty - step_y).clamp(min_y + h * 0.5, max_y - h * 1.5 - 2.0);
                        let nb = (by + step_y).clamp(nt + h + 2.0, max_y - h * 0.5);
                        let tx = (nodes[top_i].rect[0] + nodes[top_i].rect[2]) * 0.5;
                        let bx = (nodes[bot_i].rect[0] + nodes[bot_i].rect[2]) * 0.5;
                        nodes[top_i].rect =
                            [tx - w * 0.5, nt - h * 0.5, tx + w * 0.5, nt + h * 0.5];
                        nodes[bot_i].rect =
                            [bx - w * 0.5, nb - h * 0.5, bx + w * 0.5, nb + h * 0.5];
                    }
                }
            }
        }
        if !any_overlap {
            break;
        }
    }

    let edges = alg
        .edges
        .iter()
        .map(|&[src_1, dst_1]| {
            let s = usize::from(src_1.saturating_sub(1).min(3));
            let d = usize::from(dst_1.saturating_sub(1).min(3));
            let sr = nodes[s].rect;
            let dr = nodes[d].rect;
            SignalTreeEdgeLayout {
                src: s as u8,
                dst: d as u8,
                start: [(sr[0] + sr[2]) * 0.5, sr[3]],
                end: [(dr[0] + dr[2]) * 0.5, dr[1]],
                weight: 0.25 + 0.75 * reachable_amps[s].clamp(0.0, 1.0),
                reachable: reachable[s] && reachable[d],
            }
        })
        .collect();

    SignalTreeLayout {
        algo_id: alg.id,
        max_depth,
        tier_ys,
        nodes,
        edges,
    }
}

/// Classification of an analytical Chowning spectrum stem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StemKind {
    Carrier,
    DirectSideband,
    CompoundSideband,
}

/// Analytical Chowning FM spectral stem carrying causal provenance for interactive inspection and dragging.
#[derive(Clone, Debug, PartialEq)]
pub struct SignalTreeStem {
    pub freq_ratio: f32,
    pub freq_hz: f32,
    pub amplitude_linear: f32,
    pub amplitude_db: f32,
    pub kind: StemKind,
    pub is_foldover: bool,
    pub owner_op: u8,
    pub secondary_op: Option<u8>,
    pub carrier_op: u8,
    pub carrier_freq_ratio: f32,
    pub sideband_order: u8,
    pub sideband_sign: i8,
    pub causal_ops: u8,
    pub formula: String,
}

/// Converts normalized linear amplitude `(0.0..=1.0]` into dBFS clamped to `[-48.0, 0.0]`.
#[inline]
pub fn linear_to_spectrum_db(amp: f32) -> f32 {
    if !amp.is_finite() || amp <= 1e-4 {
        return SPECTRUM_DB_FLOOR;
    }
    (20.0 * amp.clamp(1e-4, 1.0).log10()).clamp(SPECTRUM_DB_FLOOR, 0.0)
}

#[allow(clippy::too_many_arguments)]
fn make_tree_stem(
    signed_freq_hz: f32,
    amplitude_linear: f32,
    kind: StemKind,
    owner_op: u8,
    secondary_op: Option<u8>,
    carrier_op: u8,
    carrier_freq_ratio: f32,
    sideband_order: u8,
    sideband_sign: i8,
    causal_ops: u8,
    formula: String,
    f0: f32,
) -> SignalTreeStem {
    let is_foldover = signed_freq_hz < 0.0;
    let freq_hz = signed_freq_hz.abs();
    let amp = amplitude_linear.clamp(0.0, 1.0);
    SignalTreeStem {
        freq_ratio: freq_hz / f0,
        freq_hz,
        amplitude_linear: amp,
        amplitude_db: linear_to_spectrum_db(amp),
        kind,
        is_foldover,
        owner_op,
        secondary_op,
        carrier_op,
        carrier_freq_ratio,
        sideband_order,
        sideband_sign,
        causal_ops,
        formula,
    }
}

/// Computes Chowning FM stems with full causal operator masks and formula provenance
/// for the interactive lower Signal Tree spectrum pane.
pub fn compute_signal_tree_stems(
    state: &RefaceDxState,
    alg: &DxAlgorithm,
    ref_note: u8,
    ref_vel: u8,
    op_amps: [f32; 4],
    mode: SidebandMode,
) -> Vec<SignalTreeStem> {
    let f0 = midi_note_to_hz(ref_note.min(127)).max(1.0);
    let enabled = std::array::from_fn::<bool, 4, _>(|i| {
        state.param(RefaceDxParamId::OpEnabled(i as u8)) != 0
    });
    let scaled_levels = std::array::from_fn::<f32, 4, _>(|i| {
        let env_a = op_amps[i].clamp(0.0, 1.0);
        let scale_a = effective_op_level(state, i as u8, ref_note, ref_vel);
        if scale_a <= 1e-4 {
            0.0
        } else {
            env_a.min(scale_a).max(0.0)
        }
    });
    let reachable = compute_op_reachability(alg, enabled, scaled_levels);

    let mut eff_amp = [0.0f32; 4];
    let mut freqs = [0.0f32; 4];
    let mut ratios = [0.0f32; 4];
    let mut mod_idx = [0.0f32; 4];
    for op in 0..4usize {
        let a = if reachable[op] {
            scaled_levels[op]
        } else {
            0.0
        };
        eff_amp[op] = a;
        let hz = operator_freq_hz(&OpParams::from_state(state, op as u8), f0);
        freqs[op] = hz;
        ratios[op] = hz / f0;
        mod_idx[op] = amp_to_mod_index(a);
    }

    let mut raw: Vec<SignalTreeStem> = Vec::with_capacity(64);

    for &c_1 in &alg.carriers {
        let c = usize::from(c_1.saturating_sub(1).min(3));
        if !reachable[c] || eff_amp[c] <= 1e-4 {
            continue;
        }
        let c_mask = 1u8 << c;

        let direct_mods: Vec<usize> = alg
            .edges
            .iter()
            .filter_map(|&[src_1, dst_1]| {
                if dst_1 == c_1 {
                    let m = usize::from(src_1.saturating_sub(1).min(3));
                    (reachable[m] && eff_amp[m] > 1e-4).then_some(m)
                } else {
                    None
                }
            })
            .collect();

        let carrier_j0: f32 = direct_mods
            .iter()
            .map(|&m| bessel_jn(0, mod_idx[m]).abs())
            .product();
        let c0_amp = eff_amp[c] * carrier_j0;
        if c0_amp >= SIDEBAND_AMP_THRESHOLD {
            raw.push(make_tree_stem(
                freqs[c],
                c0_amp,
                StemKind::Carrier,
                c as u8,
                None,
                c as u8,
                ratios[c],
                0,
                0,
                c_mask,
                format!("OP{} Carrier", c + 1),
                f0,
            ));
        }

        for &m in &direct_mods {
            let other_j0: f32 = direct_mods
                .iter()
                .filter(|&&o| o != m)
                .map(|&o| bessel_jn(0, mod_idx[o]).abs())
                .product();
            let cm_mask = c_mask | (1u8 << m);
            for n in 1usize..=12usize {
                let amp = eff_amp[c] * other_j0 * bessel_jn(n, mod_idx[m]).abs();
                if amp < SIDEBAND_AMP_THRESHOLD {
                    continue;
                }
                let nf = (n as f32) * freqs[m];
                let mul_prefix = if n == 1 {
                    String::new()
                } else {
                    format!("{n}×")
                };
                raw.push(make_tree_stem(
                    freqs[c] + nf,
                    amp,
                    StemKind::DirectSideband,
                    m as u8,
                    None,
                    c as u8,
                    ratios[c],
                    n as u8,
                    1,
                    cm_mask,
                    format!("OP{} + {mul_prefix}OP{}", c + 1, m + 1),
                    f0,
                ));
                raw.push(make_tree_stem(
                    freqs[c] - nf,
                    amp,
                    StemKind::DirectSideband,
                    m as u8,
                    None,
                    c as u8,
                    ratios[c],
                    n as u8,
                    -1,
                    cm_mask,
                    format!("OP{} - {mul_prefix}OP{}", c + 1, m + 1),
                    f0,
                ));
            }
        }

        if mode == SidebandMode::Compound {
            // Parallel modulators (m1, m2) -> c
            for i in 0..direct_mods.len() {
                for j in (i + 1)..direct_mods.len() {
                    let m1 = direct_mods[i];
                    let m2 = direct_mods[j];
                    let rest_j0: f32 = direct_mods
                        .iter()
                        .filter(|&&o| o != m1 && o != m2)
                        .map(|&o| bessel_jn(0, mod_idx[o]).abs())
                        .product();
                    let (dom, sec) = if mod_idx[m1] >= mod_idx[m2] {
                        (m1, m2)
                    } else {
                        (m2, m1)
                    };
                    let mask = c_mask | (1u8 << m1) | (1u8 << m2);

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
                            let s1 = if n1 >= 0 { '+' } else { '-' };
                            let s2 = if n2 >= 0 { '+' } else { '-' };
                            raw.push(make_tree_stem(
                                signed_f,
                                amp,
                                StemKind::CompoundSideband,
                                dom as u8,
                                Some(sec as u8),
                                c as u8,
                                ratios[c],
                                order,
                                0,
                                mask,
                                format!(
                                    "OP{} {s1}{}OP{} {s2}{}OP{}",
                                    c + 1,
                                    n1.unsigned_abs(),
                                    m1 + 1,
                                    n2.unsigned_abs(),
                                    m2 + 1
                                ),
                                f0,
                            ));
                        }
                    }
                }
            }

            // 2-hop serial stacks m2 -> m1 -> c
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
                    if !reachable[m2] || eff_amp[m2] <= 1e-4 {
                        continue;
                    }
                    let mask = c_mask | (1u8 << m1) | (1u8 << m2);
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
                            let s1 = if n1 >= 0 { '+' } else { '-' };
                            let s2 = if n2 >= 0 { '+' } else { '-' };
                            raw.push(make_tree_stem(
                                signed_f,
                                amp,
                                StemKind::CompoundSideband,
                                m2 as u8,
                                Some(m1 as u8),
                                c as u8,
                                ratios[c],
                                order,
                                0,
                                mask,
                                format!(
                                    "OP{} {s1}{}OP{} {s2}{}OP{}",
                                    c + 1,
                                    n1.unsigned_abs(),
                                    m1 + 1,
                                    n2.unsigned_abs(),
                                    m2 + 1
                                ),
                                f0,
                            ));
                        }
                    }
                }
            }
        }
    }

    raw.sort_by(|a, b| b.amplitude_linear.total_cmp(&a.amplitude_linear));
    let mut merged: Vec<SignalTreeStem> =
        Vec::with_capacity(raw.len().min(SIDEBAND_MAX_COMPONENTS));
    for stem in raw {
        if let Some(existing) = merged.iter_mut().find(|e| {
            e.carrier_op == stem.carrier_op
                && e.kind == stem.kind
                && e.owner_op == stem.owner_op
                && e.is_foldover == stem.is_foldover
                && (e.freq_hz - stem.freq_hz).abs() <= SIDEBAND_MERGE_HZ
        }) {
            if stem.amplitude_linear > existing.amplitude_linear {
                existing.amplitude_linear = stem.amplitude_linear;
                existing.amplitude_db = stem.amplitude_db;
            }
            existing.causal_ops |= stem.causal_ops;
        } else {
            merged.push(stem);
            if merged.len() >= SIDEBAND_MAX_COMPONENTS {
                break;
            }
        }
    }
    merged
}

/// Horizontal frequency snapping mode for pitch-aligned operator & sideband dragging.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnapMode {
    /// Snap to `0.50` and integers `1..=31` (`Fine = 0`).
    #[default]
    Int,
    /// Softly snap to musical harmonic ratios (`0.50, 0.75, 1.00, 1.25, 1.33, 1.50, 2.00..`).
    Harm,
    /// Continuous ratio (`0.50..=31.99` quantized to Reface DX `Coarse`/`Fine` table).
    Free,
}

impl SnapMode {
    /// Cycles `Int -> Harm -> Free -> Int`.
    pub const fn next(self) -> Self {
        match self {
            Self::Int => Self::Harm,
            Self::Harm => Self::Free,
            Self::Free => Self::Int,
        }
    }

    /// Short pill label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Int => "Int",
            Self::Harm => "Harm",
            Self::Free => "Free",
        }
    }
}

/// Canonical musical harmonic ratios used by [`SnapMode::Harm`].
pub const HARM_SNAP_RATIOS: &[f32] = &[
    0.50, 0.75, 1.00, 1.25, 1.33, 1.50, 2.00, 2.50, 3.00, 3.50, 4.00, 5.00, 6.00, 7.00, 8.00,
    10.00, 12.00, 16.00,
];

/// Snaps `ratio` according to `mode`.
pub fn snap_ratio(ratio: f32, mode: SnapMode) -> f32 {
    let r = if ratio.is_finite() {
        ratio.clamp(0.50, 31.99)
    } else {
        1.0
    };
    match mode {
        SnapMode::Int => {
            if r < 0.75 {
                0.50
            } else {
                r.round().clamp(1.0, 31.0)
            }
        }
        SnapMode::Harm => {
            let mut best = r;
            let mut best_oct = f32::INFINITY;
            let log_r = r.log2();
            for &cand in HARM_SNAP_RATIOS {
                let d_oct = (log_r - cand.log2()).abs();
                if d_oct < 0.07 && d_oct < best_oct {
                    best = cand;
                    best_oct = d_oct;
                }
            }
            best
        }
        SnapMode::Free => r,
    }
}

/// Inverse of Reface DX Ratio table: converts a ratio in `[0.50, 31.99]` to `(coarse, fine)`.
#[inline]
pub fn decompose_ratio_to_coarse_fine(ratio: f32) -> (u8, u8) {
    ratio_to_coarse_fine(ratio, false)
}

/// Solves for the modulator frequency ratio `f_m` producing `target_ratio` via
/// `target_ratio = |f_c + sign * order * f_m|`.
pub fn solve_modulator_ratio_for_sideband(
    target_ratio: f32,
    carrier_ratio: f32,
    order: u8,
    sign: i8,
    is_foldover: bool,
) -> Option<f32> {
    if !target_ratio.is_finite() || !carrier_ratio.is_finite() || order == 0 || sign == 0 {
        return None;
    }
    let signed_target = if is_foldover {
        -target_ratio.abs()
    } else {
        target_ratio.abs()
    };
    let denom = f32::from(sign) * f32::from(order);
    let fm = (signed_target - carrier_ratio) / denom;
    if !fm.is_finite() || fm <= 0.0 {
        None
    } else {
        Some(fm.clamp(0.50, 31.99))
    }
}

/// Returns the 4-bit operator mask (`1 << op`) containing `root_op` and all ancestor
/// modulators feeding `root_op` in `algo` (`0..=11`).
pub fn upstream_subtree_ops(algo: u8, root_op: u8) -> u8 {
    let algos = crate::data::dx_algorithms();
    let alg = &algos.algorithms[usize::from(algo.min(11))];
    let root = root_op.min(3);
    let mut mask = 1u8 << root;
    for _ in 0..4 {
        let mut changed = false;
        for &[src_1, dst_1] in &alg.edges {
            let src = src_1.saturating_sub(1).min(3);
            let dst = dst_1.saturating_sub(1).min(3);
            if (mask & (1u8 << dst)) != 0 && (mask & (1u8 << src)) == 0 {
                mask |= 1u8 << src;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    mask
}

/// Computes a role-preserving operator permutation `perm[dst] = src` and list of
/// newly promoted carrier `dst` slots when switching from `state.algorithm()` to `target_algo`.
pub fn compute_role_safe_algo_switch(state: &RefaceDxState, target_algo: u8) -> ([u8; 4], Vec<u8>) {
    let algos = crate::data::dx_algorithms();
    let src_alg = &algos.algorithms[usize::from(state.algorithm().min(11))];
    let dst_alg = &algos.algorithms[usize::from(target_algo.min(11))];

    let src_car: Vec<u8> = (0u8..4u8)
        .filter(|&op| src_alg.is_carrier(op + 1))
        .collect();
    let src_mod: Vec<u8> = (0u8..4u8)
        .filter(|&op| !src_alg.is_carrier(op + 1))
        .collect();
    let dst_car: Vec<u8> = (0u8..4u8)
        .filter(|&op| dst_alg.is_carrier(op + 1))
        .collect();
    let dst_mod: Vec<u8> = (0u8..4u8)
        .filter(|&op| !dst_alg.is_carrier(op + 1))
        .collect();

    let mut perm = [0xFFu8; 4];
    let mut used_src = [false; 4];
    let mut promoted_carriers = Vec::new();

    // Pass 1: preserve identity positions where role matches
    for &d in &dst_car {
        if src_car.contains(&d) {
            perm[usize::from(d)] = d;
            used_src[usize::from(d)] = true;
        }
    }
    for &d in &dst_mod {
        if src_mod.contains(&d) {
            perm[usize::from(d)] = d;
            used_src[usize::from(d)] = true;
        }
    }

    // Pass 2: pair remaining carriers with remaining src carriers first, then modulators (promoted)
    let rem_src_car: Vec<u8> = src_car
        .iter()
        .copied()
        .filter(|&s| !used_src[usize::from(s)])
        .collect();
    let rem_src_mod: Vec<u8> = src_mod
        .iter()
        .copied()
        .filter(|&s| !used_src[usize::from(s)])
        .collect();

    let mut c_pool = rem_src_car.into_iter();
    let mut m_pool = rem_src_mod.into_iter();

    for &d in &dst_car {
        if perm[usize::from(d)] != 0xFF {
            continue;
        }
        if let Some(s) = c_pool.next() {
            perm[usize::from(d)] = s;
            used_src[usize::from(s)] = true;
        } else if let Some(s) = m_pool.next() {
            perm[usize::from(d)] = s;
            used_src[usize::from(s)] = true;
            promoted_carriers.push(d);
        }
    }

    // Pass 3: fill remaining target modulators with remaining unused slots
    for &d in &dst_mod {
        if perm[usize::from(d)] != 0xFF {
            continue;
        }
        if let Some(s) = (0u8..4u8).find(|&s| !used_src[usize::from(s)]) {
            perm[usize::from(d)] = s;
            used_src[usize::from(s)] = true;
        }
    }

    (perm, promoted_carriers)
}

/// Steps bipolar FM self-feedback smoothly across `[-127 (Square, type=1) .. 0 .. +127 (Saw, type=0)]`.
pub fn apply_bipolar_feedback_delta(fb_type: u8, fb_level: u8, delta: i16) -> (u8, u8) {
    let signed_cur = if fb_level == 0 {
        0i16
    } else if fb_type == 1 {
        -i16::from(fb_level.min(127))
    } else {
        i16::from(fb_level.min(127))
    };
    let next = (signed_cur + delta).clamp(-127, 127);
    if next < 0 {
        (1, (-next) as u8)
    } else if next > 0 {
        (0, next as u8)
    } else {
        (0, 0)
    }
}

/// Musical 4-stage DX operator envelope archetypes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgArchetype {
    Pluck,
    Organ,
    Pad,
    Brass,
    Click,
}

impl EgArchetype {
    pub const ALL: [Self; 5] = [
        Self::Pluck,
        Self::Organ,
        Self::Pad,
        Self::Brass,
        Self::Click,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pluck => "Pluck",
            Self::Organ => "Organ",
            Self::Pad => "Pad",
            Self::Brass => "Brass",
            Self::Click => "Click",
        }
    }
}

/// Returns concrete Reface DX `([R1, R2, R3, R4], [L1, L2, L3, L4])` tuples for `arch`.
pub const fn eg_archetype_params(arch: EgArchetype) -> ([u8; 4], [u8; 4]) {
    match arch {
        EgArchetype::Pluck => ([127, 68, 42, 72], [127, 45, 0, 0]),
        EgArchetype::Organ => ([127, 127, 127, 108], [127, 127, 127, 0]),
        EgArchetype::Pad => ([34, 52, 48, 38], [118, 105, 98, 0]),
        EgArchetype::Brass => ([64, 72, 60, 76], [127, 108, 96, 0]),
        EgArchetype::Click => ([127, 105, 96, 110], [127, 18, 0, 0]),
    }
}

/// Proportionally scales only modulator `Output Level` values (`0..=127`) by `factor` for `algo`,
/// leaving carriers completely untouched.
pub fn scale_modulator_levels(base_levels: [u8; 4], algo: u8, factor: f32) -> [u8; 4] {
    let algos = crate::data::dx_algorithms();
    let alg = &algos.algorithms[usize::from(algo.min(11))];
    let safe_f = if factor.is_finite() && factor >= 0.0 {
        factor
    } else {
        1.0
    };
    std::array::from_fn(|i| {
        if alg.is_carrier((i + 1) as u8) {
            base_levels[i].min(127)
        } else {
            ((f32::from(base_levels[i].min(127)) * safe_f).round()).clamp(0.0, 127.0) as u8
        }
    })
}

/// Proportionally scales all 4 operator EG segment durations by `factor` (e.g. `0.25x..=4.0x`).
pub fn scale_eg_rates(base_rates: [u8; 4], factor: f32) -> [u8; 4] {
    let safe_f = if factor.is_finite() && factor > 0.0 {
        factor.clamp(0.1, 10.0)
    } else {
        1.0
    };
    base_rates.map(|r| {
        let secs = rate_to_segment_seconds(r, 127.0);
        segment_seconds_to_rate(secs * safe_f, 127.0)
    })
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
        assert!(
            mean.abs() < 1e-5,
            "square waveform must have ~0 DC offset, got {mean}"
        );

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
        let sbs_harm = compute_sidebands(
            &st,
            algo1,
            f0,
            [1.0, 0.85, 0.0, 0.0],
            SidebandMode::FirstOrder,
        );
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
        let sbs_inharm = compute_sidebands(
            &st,
            algo1,
            f0,
            [1.0, 0.85, 0.0, 0.0],
            SidebandMode::Compound,
        );
        assert_eq!(
            classify_harmonicity(&sbs_inharm),
            HarmonicityClass::Inharmonic
        );

        // 3. Slightly detuned integer pair -> DetunedChorus
        st.set_param(RefaceDxParamId::OpFreqCoarse(1), 2);
        st.set_param(RefaceDxParamId::OpFreqFine(1), 0);
        st.set_param(RefaceDxParamId::OpDetune(1), 98); // +34 steps ≈ +11.9 cents
        let sbs_detuned = compute_sidebands(
            &st,
            algo1,
            f0,
            [1.0, 0.85, 0.0, 0.0],
            SidebandMode::FirstOrder,
        );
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
        let sbs_comp = compute_sidebands(
            &st,
            algo5,
            f0,
            [1.0, 0.9, 0.85, 0.8],
            SidebandMode::Compound,
        );
        assert!(!sbs_comp.is_empty());
        assert!(sbs_comp.len() <= 96);
    }

    #[test]
    fn compute_ruler_pin_lanes_stacks_coincident_ops_without_overlap() {
        let pins = [
            (0usize, 150.0, 56.0),
            (1, 150.0, 56.0),
            (2, 150.0, 56.0),
            (3, 150.0, 56.0),
        ];
        let layouts = compute_ruler_pin_lanes(&pins, 10.0, 13.5, 12.5, 20.0, 400.0);
        assert_eq!(layouts.len(), 4);
        for (i, l) in layouts.iter().enumerate() {
            assert_eq!(l.op_idx, i);
            assert_eq!(l.lane, i);
            assert!((l.anchor_x - 150.0).abs() < 1e-4);
        }
        for i in 0..4 {
            for j in (i + 1)..4 {
                let overlap_x =
                    layouts[i].min_x < layouts[j].max_x && layouts[j].min_x < layouts[i].max_x;
                let overlap_y =
                    layouts[i].min_y < layouts[j].max_y && layouts[j].min_y < layouts[i].max_y;
                assert!(
                    !(overlap_x && overlap_y),
                    "pins {i} and {j} overlapped: {:?} vs {:?}",
                    layouts[i],
                    layouts[j]
                );
            }
        }
    }

    #[test]
    fn dag_depths_and_collision_separation_hold_across_all_12_algorithms() {
        let algos = crate::data::dx_algorithms();
        let mut st = RefaceDxState::default();
        for op in 0..4u8 {
            st.set_param(RefaceDxParamId::OpFreqMode(op), 0);
            st.set_param(RefaceDxParamId::OpFreqCoarse(op), 1);
            st.set_param(RefaceDxParamId::OpFreqFine(op), 0);
            st.set_param(RefaceDxParamId::OpLevel(op), 100);
        }

        for alg in &algos.algorithms {
            let depths = compute_algo_depths(alg);
            for &c_1 in &alg.carriers {
                assert_eq!(
                    depths[usize::from(c_1 - 1)],
                    0,
                    "carrier {c_1} in ALGO {}",
                    alg.id
                );
            }
            for &[src_1, dst_1] in &alg.edges {
                let ds = depths[usize::from(src_1 - 1)];
                let dd = depths[usize::from(dst_1 - 1)];
                assert!(
                    ds > dd,
                    "ALGO {} edge {src_1}->{dst_1}: ds={ds} dd={dd}",
                    alg.id
                );
            }

            let layout = compute_signal_tree_layout(
                &st,
                Some(alg.id - 1),
                57,
                100,
                [0.8; 4],
                [20.0, 20.0, 520.0, 260.0],
                [72.0, 32.0],
            );
            for i in 0..4 {
                for j in (i + 1)..4 {
                    assert!(
                        !rects_overlap(layout.nodes[i].rect, layout.nodes[j].rect, 0.5),
                        "ALGO {} coincident 1.00x nodes {i} and {j} overlapped: {:?} vs {:?}",
                        alg.id,
                        layout.nodes[i].rect,
                        layout.nodes[j].rect
                    );
                }
            }
        }

        // Specifically verify Algo 4 (4->(2,3)->1) separates OP1 (depth 0) and OP4 (depth 2) strictly by tier Y at 1.00x
        let l4 = compute_signal_tree_layout(
            &st,
            Some(3),
            57,
            100,
            [0.8; 4],
            [20.0, 20.0, 520.0, 260.0],
            [72.0, 32.0],
        );
        assert_eq!(l4.nodes[0].depth, 0);
        assert_eq!(l4.nodes[3].depth, 2);
        assert!((l4.nodes[0].anchor_x - l4.nodes[3].anchor_x).abs() < 1e-3);
        assert!(l4.nodes[3].rect[3] < l4.nodes[0].rect[1]);
    }

    #[test]
    fn dead_branch_reachability_and_vel_ksc_scaling_physics() {
        let algos = crate::data::dx_algorithms();
        let algo4 = &algos.algorithms[3]; // Diamond 4->(2,3)->1

        // Muting OP1 carrier blocks everything
        assert_eq!(
            compute_op_reachability(algo4, [false, true, true, true], [1.0; 4]),
            [false; 4]
        );
        // Zeroing OP1 carrier level blocks everything
        assert_eq!(
            compute_op_reachability(algo4, [true; 4], [0.0, 1.0, 1.0, 1.0]),
            [false; 4]
        );
        // One branch muted keeps diamond apex OP4 reachable
        assert_eq!(
            compute_op_reachability(algo4, [true, false, true, true], [1.0; 4]),
            [true, false, true, true]
        );
        // Both branches muted blocks OP4
        assert_eq!(
            compute_op_reachability(algo4, [true, false, false, true], [1.0; 4]),
            [true, false, false, false]
        );

        // Velocity Sensitivity reduces effective_op_level monotonically as velocity drops
        let mut st = RefaceDxState::default();
        st.set_param(RefaceDxParamId::OpLevel(1), 100);
        st.set_param(RefaceDxParamId::OpVelSens(1), 127);
        let l_hi = effective_op_level(&st, 1, 60, 127);
        let l_mid = effective_op_level(&st, 1, 60, 64);
        let l_lo = effective_op_level(&st, 1, 60, 10);
        assert!(l_hi > l_mid && l_mid > l_lo);

        // Key Rate Scaling boosts effective_eg_rates at higher notes
        st.set_param(RefaceDxParamId::OpEgRate(1, 1), 60);
        st.set_param(RefaceDxParamId::OpKscRate(1), 100);
        let r_low = effective_eg_rates(&st, 1, 36);
        let r_high = effective_eg_rates(&st, 1, 96);
        assert!(r_high[0] > r_low[0]);
    }

    #[test]
    fn signal_tree_stems_track_provenance_foldover_and_db_floor() {
        let algos = crate::data::dx_algorithms();
        let algo4 = &algos.algorithms[3]; // 4 -> (2,3) -> 1
        let mut st = RefaceDxState::default();
        st.set_param(RefaceDxParamId::Algorithm, 3);
        st.set_param(RefaceDxParamId::OpLevel(0), 127);
        st.set_param(RefaceDxParamId::OpLevel(1), 100);
        st.set_param(RefaceDxParamId::OpLevel(2), 95);
        st.set_param(RefaceDxParamId::OpLevel(3), 90);
        st.set_param(RefaceDxParamId::OpFreqCoarse(0), 1);
        st.set_param(RefaceDxParamId::OpFreqCoarse(1), 2);
        st.set_param(RefaceDxParamId::OpFreqCoarse(2), 3);
        st.set_param(RefaceDxParamId::OpFreqCoarse(3), 5);

        let stems = compute_signal_tree_stems(
            &st,
            algo4,
            57,
            127,
            [1.0, 0.85, 0.80, 0.75],
            SidebandMode::Compound,
        );
        assert!(!stems.is_empty());
        assert!(stems
            .iter()
            .any(|s| s.kind == StemKind::Carrier && s.causal_ops == 0b0001));
        assert!(stems.iter().any(|s| s.kind == StemKind::DirectSideband
            && s.owner_op == 1
            && s.causal_ops == 0b0011
            && s.is_foldover));
        assert!(stems
            .iter()
            .any(|s| s.kind == StemKind::CompoundSideband && (s.causal_ops & 0b0001) != 0));
        for s in &stems {
            assert!(s.amplitude_db >= SPECTRUM_DB_FLOOR - 1e-4 && s.amplitude_db <= 0.01);
        }
        assert_eq!(linear_to_spectrum_db(0.0), SPECTRUM_DB_FLOOR);
    }

    #[test]
    fn inverse_solvers_subtree_role_switch_feedback_archetypes_and_macros() {
        // decompose_ratio_to_coarse_fine round-trips
        for &r in &[0.50f32, 1.00, 1.41, 1.50, 2.00, 3.50, 12.00, 31.00] {
            let (c, f) = decompose_ratio_to_coarse_fine(r);
            let recovered = operator_ratio_relative_to_f0(
                &OpParams {
                    fixed_mode: false,
                    coarse: c,
                    fine: f,
                    detune: 64,
                },
                220.0,
            );
            assert!(
                (recovered - r).abs() < 0.02,
                "r={r}, c={c}, f={f}, rec={recovered}"
            );
        }

        // solve_modulator_ratio_for_sideband recovers upper, lower, and folded targets
        assert!(
            (solve_modulator_ratio_for_sideband(3.0, 1.0, 1, 1, false).unwrap() - 2.0).abs() < 1e-4
        );
        assert!(
            (solve_modulator_ratio_for_sideband(2.0, 5.0, 1, -1, false).unwrap() - 3.0).abs()
                < 1e-4
        );
        assert!(
            (solve_modulator_ratio_for_sideband(1.0, 1.0, 1, -1, true).unwrap() - 2.0).abs() < 1e-4
        );
        assert!(solve_modulator_ratio_for_sideband(0.5, 2.0, 1, 1, false).is_none());

        // upstream_subtree_ops for Algo 4 diamond (indices 0-based)
        assert_eq!(upstream_subtree_ops(3, 0), 0b1111); // OP1 includes 1,2,3,4
        assert_eq!(upstream_subtree_ops(3, 1), 0b1010); // OP2 includes OP2, OP4
        assert_eq!(upstream_subtree_ops(3, 2), 0b1100); // OP3 includes OP3, OP4
        assert_eq!(upstream_subtree_ops(3, 3), 0b1000); // OP4 alone

        // Role-safe switch from Algo 1 (OP1 carrier) -> Algo 12 (all 4 carriers) promotes 2..=4
        let mut st = RefaceDxState::default();
        st.set_param(RefaceDxParamId::Algorithm, 0);
        let (perm, promoted) = compute_role_safe_algo_switch(&st, 11);
        let mut sorted = perm;
        sorted.sort();
        assert_eq!(sorted, [0, 1, 2, 3]);
        assert_eq!(promoted.len(), 3);

        // Bipolar feedback stepping across -127 (Square) .. 0 (Sine) .. +127 (Saw)
        let (t1, l1) = apply_bipolar_feedback_delta(0, 4, -10);
        assert_eq!((t1, l1), (1, 6));
        let (t2, l2) = apply_bipolar_feedback_delta(t1, l1, 10);
        assert_eq!((t2, l2), (0, 4));
        let (t3, l3) = apply_bipolar_feedback_delta(0, 0, 0);
        assert_eq!((t3, l3), (0, 0));

        // EG archetypes + Macro scalers keep valid bounds
        for arch in EgArchetype::ALL {
            let (rates, levels) = eg_archetype_params(arch);
            assert!(rates.iter().all(|&x| x <= 127));
            assert!(levels.iter().all(|&x| x <= 127));
        }

        // Modulator scale leaves carriers in Algo 4 (OP1 = idx 0) completely untouched
        let scaled = scale_modulator_levels([120, 80, 60, 40], 3, 1.5);
        assert_eq!(scaled[0], 120);
        assert_eq!(scaled[1], 120);
        assert_eq!(scaled[2], 90);
        assert_eq!(scaled[3], 60);

        // EG time scale doubles duration => strictly reduces or preserves rate values
        let faster = scale_eg_rates([80, 60, 50, 70], 0.5);
        let slower = scale_eg_rates([80, 60, 50, 70], 2.0);
        for i in 0..4 {
            assert!(faster[i] >= 80.min(slower[i]) && slower[i] <= faster[i]);
        }
    }

    #[test]
    fn fixed_hz_snap_ksc_curves_all_role_switches_and_tree_harmonicity_work() {
        // fixed_hz_to_coarse_fine round-trips and clamps safely
        for hz in [1.0f32, 440.0, 2510.0, 9772.0] {
            let (c, f) = fixed_hz_to_coarse_fine(hz);
            let rec = operator_freq_hz(
                &OpParams {
                    fixed_mode: true,
                    coarse: c,
                    fine: f,
                    detune: 64,
                },
                220.0,
            );
            assert!((rec - hz).abs() / hz < 0.03, "hz={hz}, rec={rec}");
        }
        assert_eq!(fixed_hz_to_coarse_fine(f32::NAN), (2, 64));
        assert_eq!(fixed_hz_to_coarse_fine(0.05), (0, 0));

        // SnapMode cycling, labels, and snapping rules
        assert_eq!(SnapMode::Int.label(), "Int");
        assert_eq!(SnapMode::Int.next().label(), "Harm");
        assert_eq!(SnapMode::Harm.next().label(), "Free");
        assert_eq!(SnapMode::Free.next(), SnapMode::Int);
        assert_eq!(snap_ratio(0.62, SnapMode::Int), 0.50);
        assert_eq!(snap_ratio(2.49, SnapMode::Int), 2.0);
        assert_eq!(snap_ratio(1.49, SnapMode::Harm), 1.50);
        assert!((snap_ratio(4.71, SnapMode::Free) - 4.71).abs() < 1e-4);
        assert_eq!(snap_ratio(f32::NAN, SnapMode::Free), 1.0);

        // Key Level Scaling curves (-LIN, -EXP, +EXP, +LIN) below/above C4 + disabled op
        let mut st = RefaceDxState::default();
        st.set_param(RefaceDxParamId::OpLevel(0), 64);
        st.set_param(RefaceDxParamId::OpKscLeftDepth(0), 100);
        st.set_param(RefaceDxParamId::OpKscRightDepth(0), 100);
        for curve in 0u8..=3u8 {
            st.set_param(RefaceDxParamId::OpKscLeftCurve(0), curve);
            st.set_param(RefaceDxParamId::OpKscRightCurve(0), curve);
            let low = effective_op_level(&st, 0, 36, 127);
            let mid = effective_op_level(&st, 0, 60, 127);
            let high = effective_op_level(&st, 0, 84, 127);
            if curve <= 1 {
                assert!(low < mid && high < mid, "curve={curve}");
            } else {
                assert!(low > mid && high > mid, "curve={curve}");
            }
        }
        st.set_param(RefaceDxParamId::OpEnabled(0), 0);
        assert_eq!(effective_op_level(&st, 0, 60, 127), 0.0);

        // evaluate_dx_envelopes_scaled couples velocity to weighted output
        st.set_param(RefaceDxParamId::OpEnabled(0), 1);
        st.set_param(RefaceDxParamId::OpVelSens(0), 127);
        let ev_hi = evaluate_dx_envelopes_scaled(&st, 1.5, 0.2, 60, 127);
        let ev_lo = evaluate_dx_envelopes_scaled(&st, 1.5, 0.2, 60, 20);
        assert!(ev_hi[0].weighted_amp > ev_lo[0].weighted_amp);

        // All 12x12 compute_role_safe_algo_switch transitions produce valid permutations
        let algos = crate::data::dx_algorithms();
        for src_a in 0u8..12u8 {
            st.set_param(RefaceDxParamId::Algorithm, src_a);
            let src_cars = algos.algorithms[usize::from(src_a)].carriers.len();
            for dst_a in 0u8..12u8 {
                let (perm, promoted) = compute_role_safe_algo_switch(&st, dst_a);
                let mut sorted = perm;
                sorted.sort();
                assert_eq!(sorted, [0, 1, 2, 3]);
                let dst_cars = algos.algorithms[usize::from(dst_a)].carriers.len();
                assert_eq!(promoted.len(), dst_cars.saturating_sub(src_cars));
            }
        }

        // Tree X axis log transform round-trips and clamps safely
        for r in [0.50f32, 1.0, 2.0, 4.0, 16.0, 32.0] {
            let xn = ratio_to_tree_x_norm(r);
            assert!((tree_x_norm_to_ratio(xn) - r).abs() < 1e-3);
        }
        assert!((ratio_to_tree_x_norm(f32::NAN) - ratio_to_tree_x_norm(1.0)).abs() < 1e-6);

        // classify_signal_tree_harmonicity matches expected harmonic regimes
        let make_stem = |ratio: f32| SignalTreeStem {
            freq_ratio: ratio,
            freq_hz: ratio * 220.0,
            amplitude_linear: 0.8,
            amplitude_db: -2.0,
            kind: StemKind::DirectSideband,
            is_foldover: false,
            owner_op: 1,
            secondary_op: None,
            carrier_op: 0,
            carrier_freq_ratio: 1.0,
            sideband_order: 1,
            sideband_sign: 1,
            causal_ops: 0b0011,
            formula: String::new(),
        };
        assert_eq!(
            classify_signal_tree_harmonicity(&[]),
            HarmonicityClass::Harmonic
        );
        assert_eq!(
            classify_signal_tree_harmonicity(&[make_stem(2.0)]),
            HarmonicityClass::Harmonic
        );
        assert_eq!(
            classify_signal_tree_harmonicity(&[make_stem(1.01)]),
            HarmonicityClass::DetunedChorus
        );
        assert_eq!(
            classify_signal_tree_harmonicity(&[make_stem(1.41)]),
            HarmonicityClass::Inharmonic
        );
        assert_eq!(
            classify_signal_tree_harmonicity(&[SignalTreeStem {
                freq_ratio: f32::NAN,
                amplitude_linear: 0.0,
                ..make_stem(1.0)
            }]),
            HarmonicityClass::Harmonic
        );

        // Edge cases for out-of-range Fixed Hz nodes, tight layout de-overlap, 2-hop serial Algo 1 stems, and guards
        let mut fixed_st = RefaceDxState::default();
        fixed_st.set_param(RefaceDxParamId::Algorithm, 0); // ALGO 1 (serial stack 4->3->2->1)
        for op in 0..4u8 {
            fixed_st.set_param(RefaceDxParamId::OpLevel(op), 100);
        }
        fixed_st.set_param(RefaceDxParamId::OpFreqMode(0), 1);
        fixed_st.set_param(RefaceDxParamId::OpFreqCoarse(0), 0); // 1 Hz (< 0.5x of 220 Hz)
        fixed_st.set_param(RefaceDxParamId::OpFreqFine(0), 0);
        fixed_st.set_param(RefaceDxParamId::OpFreqMode(3), 1);
        fixed_st.set_param(RefaceDxParamId::OpFreqCoarse(3), 3); // > 32x of 220 Hz
        fixed_st.set_param(RefaceDxParamId::OpFreqFine(3), 95);
        let l_fixed = compute_signal_tree_layout(
            &fixed_st,
            None,
            57,
            100,
            [0.8; 4],
            [0.0, 0.0, 140.0, 90.0],
            [60.0, 26.0],
        );
        assert_eq!(l_fixed.nodes[0].out_of_range, -1);
        assert_eq!(l_fixed.nodes[3].out_of_range, 1);

        // Tight coincident layout on Algo 11 / Algo 10 forcing multi-pass de-overlap
        let mut tight_st = RefaceDxState::default();
        tight_st.set_param(RefaceDxParamId::Algorithm, 10);
        for op in 0..4u8 {
            tight_st.set_param(RefaceDxParamId::OpLevel(op), 100);
        }
        let l_tight = compute_signal_tree_layout(
            &tight_st,
            None,
            57,
            100,
            [0.8; 4],
            [0.0, 0.0, 180.0, 110.0],
            [60.0, 26.0],
        );
        assert_eq!(l_tight.nodes.len(), 4);

        // Algo 1 (serial) + Algo 8 (2 carriers) Compound vs FirstOrder stems + inactive op skipping
        let algo1 = &algos.algorithms[0];
        let s_algo1 = compute_signal_tree_stems(
            &RefaceDxState::default(),
            algo1,
            57,
            127,
            [1.0, 0.8, 0.7, 0.6],
            SidebandMode::Compound,
        );
        assert!(!s_algo1.is_empty());
        let mut serial_active = RefaceDxState::default();
        serial_active.set_param(RefaceDxParamId::Algorithm, 0);
        for op in 0..4u8 {
            serial_active.set_param(RefaceDxParamId::OpLevel(op), 110);
        }
        let s_serial_comp = compute_signal_tree_stems(
            &serial_active,
            algo1,
            57,
            127,
            [1.0, 0.9, 0.8, 0.7],
            SidebandMode::Compound,
        );
        assert!(s_serial_comp
            .iter()
            .any(|s| s.kind == StemKind::CompoundSideband));

        assert_eq!(fixed_hz_to_coarse_fine(50_000.0), (3, 99));
        assert!(solve_modulator_ratio_for_sideband(f32::NAN, 1.0, 1, 1, false).is_none());
        assert!(solve_modulator_ratio_for_sideband(2.0, 1.0, 0, 1, false).is_none());
        assert!(solve_modulator_ratio_for_sideband(2.0, 1.0, 1, 0, false).is_none());
        assert_eq!(apply_bipolar_feedback_delta(0, 127, 20), (0, 127));
        assert_eq!(apply_bipolar_feedback_delta(1, 127, -20), (1, 127));
        assert_eq!(scale_modulator_levels([100, 80, 60, 40], 3, -1.0)[1], 80);
        assert_eq!(scale_eg_rates([80, 60, 50, 70], f32::NAN), [80, 60, 50, 70]);
        let mut zero_lvl = RefaceDxState::default();
        zero_lvl.set_param(RefaceDxParamId::OpLevel(0), 0);
        assert_eq!(effective_op_level(&zero_lvl, 0, 60, 127), 0.0);
    }
}
