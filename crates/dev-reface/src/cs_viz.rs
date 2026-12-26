//! Pure, GUI-independent visualization math for the Yamaha Reface CS.
//!
//! Provides:
//! - Typed `CsSynthSnapshot` decoding the 22-byte TG Common block
//! - Polymorphic 2-cycle pre-filter oscillator waveform generator (MultiSaw, Pulse, Sync, RingMod, Fm)
//! - Mode-aware analytical spectral / sideband predictor with pre/post filter amplitudes
//! - 18 dB/oct (3-pole) resonant low-pass filter transfer function & self-oscillation detector
//! - Coupled dual-trace `AEG` / `FEG` ADSR trajectory & point-in-time evaluator
//! - Polymorphic Effect curves (Distortion, Delay with BPM ticks, Phaser/Chorus comb) & LFO rate model

use std::f32::consts::{PI, TAU};

use midi_host_core::{subdivision_ms, NoteSubdivision};

use crate::cs::{RefaceCsState, CS_TG_LEN};
use crate::viz_common::bessel_jn;

/// Minimum Reface CS filter cutoff frequency in Hz (`cutoff == 0`).
pub const CS_CUTOFF_MIN_HZ: f32 = 25.0;
/// Maximum Reface CS filter cutoff frequency in Hz (`cutoff == 127`).
pub const CS_CUTOFF_MAX_HZ: f32 = 18_000.0;
/// Fastest ADSR segment time in seconds (`param == 0`).
pub const CS_EG_T_MIN_S: f32 = 0.003;
/// Slowest ADSR segment time in seconds (`param == 127`).
pub const CS_EG_T_MAX_S: f32 = 5.0;

/// Reface CS oscillator synthesis mode (`tg_bytes[0x06]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CsOscType {
    MultiSaw,
    Pulse,
    Sync,
    RingMod,
    Fm,
}

impl CsOscType {
    pub const fn from_raw(v: u8) -> Self {
        match v {
            0 => Self::MultiSaw,
            1 => Self::Pulse,
            2 => Self::Sync,
            3 => Self::RingMod,
            _ => Self::Fm,
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::MultiSaw => "Multi-Saw",
            Self::Pulse => "Pulse",
            Self::Sync => "Sync",
            Self::RingMod => "Ring Mod",
            Self::Fm => "FM",
        }
    }
}

/// Reface CS LFO modulation destination (`tg_bytes[0x02]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CsLfoAssign {
    Off,
    Amp,
    Filter,
    Pitch,
    Osc,
}

impl CsLfoAssign {
    pub const fn from_raw(v: u8) -> Self {
        match v {
            1 => Self::Amp,
            2 => Self::Filter,
            3 => Self::Pitch,
            4 => Self::Osc,
            _ => Self::Off,
        }
    }
}

/// Reface CS integrated effect type (`tg_bytes[0x10]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CsFxType {
    Distortion,
    ChorusFlanger,
    Phaser,
    Delay,
    Off,
}

impl CsFxType {
    pub const fn from_raw(v: u8) -> Self {
        match v {
            0 => Self::Distortion,
            1 => Self::ChorusFlanger,
            2 => Self::Phaser,
            3 => Self::Delay,
            _ => Self::Off,
        }
    }
}

/// Decoded snapshot of all 22 Tone Generator bytes for the Yamaha Reface CS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CsSynthSnapshot {
    pub volume: u8,
    pub osc_type: CsOscType,
    pub texture: u8,
    pub mod_depth: u8,
    pub lfo_assign: CsLfoAssign,
    pub lfo_depth: u8,
    pub lfo_speed: u8,
    pub cutoff: u8,
    pub resonance: u8,
    pub eg_balance: u8,
    pub attack: u8,
    pub decay: u8,
    pub sustain: u8,
    pub release: u8,
    pub portamento: u8,
    pub fx_type: CsFxType,
    pub fx_depth: u8,
    pub fx_rate: u8,
}

impl CsSynthSnapshot {
    /// Decodes a 22-byte Reface CS TG Common block (`data/reface/cs_params.json` offsets).
    pub fn from_tg_bytes(b: &[u8; CS_TG_LEN]) -> Self {
        Self {
            volume: b[0x00].min(127),
            lfo_assign: CsLfoAssign::from_raw(b[0x02]),
            lfo_depth: b[0x03].min(127),
            lfo_speed: b[0x04].min(127),
            portamento: b[0x05].min(127),
            osc_type: CsOscType::from_raw(b[0x06]),
            texture: b[0x07].min(127),
            mod_depth: b[0x08].min(127),
            cutoff: b[0x09].min(127),
            resonance: b[0x0A].min(127),
            eg_balance: b[0x0B].min(127),
            attack: b[0x0C].min(127),
            decay: b[0x0D].min(127),
            sustain: b[0x0E].min(127),
            release: b[0x0F].min(127),
            fx_type: CsFxType::from_raw(b[0x10]),
            fx_depth: b[0x11].min(127),
            fx_rate: b[0x12].min(127),
        }
    }

    /// Extracts a snapshot from [`RefaceCsState`].
    #[inline]
    pub fn from_state(state: &RefaceCsState) -> Self {
        Self::from_tg_bytes(&state.tg_bytes)
    }
}

/// Pulse mode duty cycle (`0.50` at `mod_depth == 0` down to `0.06` at `mod_depth == 127`).
#[inline]
pub fn cs_pulse_duty(mod_depth: u8) -> f32 {
    0.50 - 0.44 * (f32::from(mod_depth.min(127)) / 127.0)
}

/// Pulse mode 2nd square oscillator frequency ratio (`1.0..=4.0` from `texture`).
#[inline]
pub fn cs_pulse_osc2_ratio(texture: u8) -> f32 {
    1.0 + 3.0 * (f32::from(texture.min(127)) / 127.0)
}

/// Oscillator Sync slave-to-master pitch ratio (`1.0..=8.0` from `texture` + sweep offset from `mod_depth`).
#[inline]
pub fn cs_sync_slave_ratio(texture: u8, mod_depth: u8) -> f32 {
    1.0 + 7.0 * (f32::from(texture.min(127)) / 127.0)
        + 4.0 * (f32::from(mod_depth.min(127)) / 127.0)
}

/// Ring Modulation `(r1, r2)` ratios derived from `texture` (`1.0..=4.0`) and `mod_depth` (`0.5..=8.0`).
#[inline]
pub fn cs_ring_ratios(texture: u8, mod_depth: u8) -> (f32, f32) {
    let r1 = 1.0 + 3.0 * (f32::from(texture.min(127)) / 127.0);
    let r2 = 0.5 + 7.5 * (f32::from(mod_depth.min(127)) / 127.0);
    (r1, r2)
}

/// 2-Op FM `(mod_index, mod_ratio)` derived from `texture` (`0.0..=6.5`) and `mod_depth` (`0.5..=8.0`).
#[inline]
pub fn cs_fm_params(texture: u8, mod_depth: u8) -> (f32, f32) {
    let idx = 6.5 * (f32::from(texture.min(127)) / 127.0);
    let ratio = 0.5 + 7.5 * (f32::from(mod_depth.min(127)) / 127.0);
    (idx, ratio)
}

/// Generates 2 full master periods (`num_samples` points, normalized to `[-1.0, 1.0]`)
/// of the Reface CS pre-filter oscillator output for the active `osc_type`.
pub fn sample_cs_osc_cycles(snap: &CsSynthSnapshot, num_samples: usize) -> Vec<f32> {
    if num_samples == 0 {
        return Vec::new();
    }
    let tex = f32::from(snap.texture.min(127)) / 127.0;
    let mod_n = f32::from(snap.mod_depth.min(127)) / 127.0;
    let denom = num_samples.max(1) as f32;

    let mut buf = Vec::with_capacity(num_samples);
    let mut peak = 0.0f32;

    for i in 0..num_samples {
        let p1 = 2.0 * (i as f32) / denom; // 2 full master periods
        let v = match snap.osc_type {
            CsOscType::MultiSaw => {
                // 5 detuned sawtooth oscillators + -1 oct sub-oscillator scaled by texture
                const DETUNE_OFFSETS: [f32; 5] = [-1.0, -0.48, 0.0, 0.48, 1.0];
                const PHASE_SEEDS: [f32; 5] = [0.13, 0.37, 0.0, 0.61, 0.83];
                let spread = 0.065 * mod_n;
                let mut saw_sum = 0.0f32;
                for k in 0..5 {
                    let ph = (p1 * (1.0 + spread * DETUNE_OFFSETS[k]) + PHASE_SEEDS[k] * mod_n)
                        .rem_euclid(1.0);
                    saw_sum += 1.0 - 2.0 * ph;
                }
                let sub_ph = (p1 * 0.5).rem_euclid(1.0);
                let sub = if sub_ph < 0.5 { 1.0 } else { -1.0 };
                (saw_sum / 5.0) + 0.72 * tex * sub
            }
            CsOscType::Pulse => {
                let duty = cs_pulse_duty(snap.mod_depth);
                let ph1 = p1.rem_euclid(1.0);
                let pwm = if ph1 < duty { 1.0 } else { -1.0 } - (2.0 * duty - 1.0);
                if snap.texture == 0 {
                    pwm
                } else {
                    let r2 = cs_pulse_osc2_ratio(snap.texture);
                    let ph2 = (p1 * r2).rem_euclid(1.0);
                    let sq2 = if ph2 < 0.5 { 1.0 } else { -1.0 };
                    pwm + 0.50 * (0.25 + 0.75 * tex) * sq2
                }
            }
            CsOscType::Sync => {
                let r_slave = cs_sync_slave_ratio(snap.texture, snap.mod_depth);
                let master_frac = p1.rem_euclid(1.0);
                let slave_frac = (master_frac * r_slave).rem_euclid(1.0);
                1.0 - 2.0 * slave_frac
            }
            CsOscType::RingMod => {
                let (r1, r2) = cs_ring_ratios(snap.texture, snap.mod_depth);
                (TAU * r1 * p1).sin() * (TAU * r2 * p1).sin()
            }
            CsOscType::Fm => {
                let (idx, r_m) = cs_fm_params(snap.texture, snap.mod_depth);
                (TAU * p1 + idx * (TAU * r_m * p1).sin()).sin()
            }
        };
        let safe = if v.is_finite() { v } else { 0.0 };
        peak = peak.max(safe.abs());
        buf.push(safe);
    }

    if peak > 1e-5 {
        let inv = 1.0 / peak;
        for s in &mut buf {
            *s = (*s * inv).clamp(-1.0, 1.0);
        }
    }
    buf
}

/// Maps Reface CS `Cutoff` byte (`0..=127`) logarithmically to `25.0 Hz ..= 18_000.0 Hz`.
#[inline]
pub fn cutoff_param_to_hz(cutoff: u8) -> f32 {
    let norm = f32::from(cutoff.min(127)) / 127.0;
    CS_CUTOFF_MIN_HZ * (CS_CUTOFF_MAX_HZ / CS_CUTOFF_MIN_HZ).powf(norm)
}

/// Exact inverse of [`cutoff_param_to_hz`], clamped to `0..=127`.
#[inline]
pub fn hz_to_cutoff_param(hz: f32) -> u8 {
    if !hz.is_finite() {
        return 127;
    }
    let f = hz.clamp(CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ);
    let norm = (f / CS_CUTOFF_MIN_HZ).ln() / (CS_CUTOFF_MAX_HZ / CS_CUTOFF_MIN_HZ).ln();
    (norm * 127.0).round().clamp(0.0, 127.0) as u8
}

/// Linear magnitude response of the Reface CS 18 dB/oct (3-pole) resonant low-pass filter
/// modeled as a 2-pole resonant biquad cascaded with a 1-pole low-pass at `x = freq_hz / cutoff_hz`.
///
/// Guarantees `0 dB` (`1.0`) DC gain, `-18 dB/oct` asymptotic rolloff, and a resonant peak
/// centered near `cutoff_hz` with `Q` mapped smoothly from `0.65` (`res = 0`) to `16.0` (`res = 127`).
#[inline]
pub fn cs_filter_gain_linear(freq_hz: f32, cutoff_hz: f32, resonance: u8) -> f32 {
    let fc = cutoff_hz.max(1.0);
    let x = freq_hz.max(0.0) / fc;
    let res_n = f32::from(resonance.min(127)) / 127.0;
    let q = 0.65 * (16.0f32 / 0.65).powf(res_n);
    let x2 = x * x;
    let denom_sq = ((1.0 - x2).powi(2) + (x / q).powi(2)) * (1.0 + x2);
    if denom_sq <= 1e-12 || !denom_sq.is_finite() {
        1.0
    } else {
        1.0 / denom_sq.sqrt()
    }
}

/// Decibel magnitude response (`20 * log10(|H(j*x)|)`) of the 18 dB/oct resonant low-pass filter.
#[inline]
pub fn cs_filter_gain_db(freq_hz: f32, cutoff_hz: f32, resonance: u8) -> f32 {
    20.0 * cs_filter_gain_linear(freq_hz, cutoff_hz, resonance)
        .max(1e-6)
        .log10()
}

/// Returns `true` when filter resonance is in the near-self-oscillation region (`>= 108`).
#[inline]
pub const fn is_near_self_oscillation(resonance: u8) -> bool {
    resonance >= 108
}

/// Predicted spectral component for the Reface CS harmonic / sideband ruler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CsSpectralStem {
    pub freq_hz: f32,
    pub ratio_to_f0: f32,
    pub pre_filter_amp: f32,
    pub post_filter_amp: f32,
    pub folded: bool,
    pub is_inharmonic: bool,
}

fn is_ratio_inharmonic(ratio: f32) -> bool {
    if ratio <= 1e-4 {
        return false;
    }
    // 0.5x subharmonic is harmonically consonant
    if (ratio - 0.5).abs() < 0.002 {
        return false;
    }
    let nearest = ratio.round().max(1.0);
    let cents = 1200.0 * (ratio / nearest).log2();
    cents.abs() > 5.0
}

fn make_cs_stem(
    signed_freq_hz: f32,
    pre_amp: f32,
    ref_f0_hz: f32,
    effective_cutoff_hz: f32,
    resonance: u8,
) -> CsSpectralStem {
    let folded = signed_freq_hz < 0.0;
    let freq_hz = signed_freq_hz.abs();
    let ratio_to_f0 = freq_hz / ref_f0_hz;
    let pre_filter_amp = pre_amp.clamp(0.0, 1.0);
    let gain = cs_filter_gain_linear(freq_hz, effective_cutoff_hz, resonance);
    let post_filter_amp = (pre_filter_amp * gain).min(4.0);
    CsSpectralStem {
        freq_hz,
        ratio_to_f0,
        pre_filter_amp,
        post_filter_amp,
        folded,
        is_inharmonic: is_ratio_inharmonic(ratio_to_f0),
    }
}

/// Computes mode-aware pre-filter and post-filter spectral stems for `snap` at `ref_f0_hz`
/// and `effective_cutoff_hz`.
pub fn compute_cs_spectrum(
    snap: &CsSynthSnapshot,
    ref_f0_hz: f32,
    effective_cutoff_hz: f32,
) -> Vec<CsSpectralStem> {
    let f0 = ref_f0_hz.max(1.0);
    let tex = f32::from(snap.texture.min(127)) / 127.0;
    let mod_n = f32::from(snap.mod_depth.min(127)) / 127.0;
    let mut stems = Vec::with_capacity(64);

    match snap.osc_type {
        CsOscType::MultiSaw => {
            if tex > 0.01 {
                stems.push(make_cs_stem(
                    0.5 * f0,
                    0.75 * tex,
                    f0,
                    effective_cutoff_hz,
                    snap.resonance,
                ));
            }
            for k in 1u32..=24u32 {
                let amp = 1.0 / (k as f32);
                let fk = (k as f32) * f0;
                stems.push(make_cs_stem(
                    fk,
                    amp,
                    f0,
                    effective_cutoff_hz,
                    snap.resonance,
                ));
                if mod_n > 0.04 && k <= 12 {
                    let spread = 0.018 * mod_n;
                    let side_amp = 0.36 * mod_n * amp;
                    stems.push(make_cs_stem(
                        fk * (1.0 - spread),
                        side_amp,
                        f0,
                        effective_cutoff_hz,
                        snap.resonance,
                    ));
                    stems.push(make_cs_stem(
                        fk * (1.0 + spread),
                        side_amp,
                        f0,
                        effective_cutoff_hz,
                        snap.resonance,
                    ));
                }
            }
        }
        CsOscType::Pulse => {
            let duty = cs_pulse_duty(snap.mod_depth);
            for k in 1u32..=24u32 {
                let kf = k as f32;
                let amp = (PI * kf * duty).sin().abs() / kf;
                if amp >= 0.012 {
                    stems.push(make_cs_stem(
                        kf * f0,
                        amp,
                        f0,
                        effective_cutoff_hz,
                        snap.resonance,
                    ));
                }
            }
            if snap.texture > 0 {
                let r2 = cs_pulse_osc2_ratio(snap.texture);
                for m in 0u32..=6u32 {
                    let odd = (2 * m + 1) as f32;
                    let amp = 0.45 * (0.25 + 0.75 * tex) / odd;
                    if amp >= 0.015 {
                        stems.push(make_cs_stem(
                            r2 * odd * f0,
                            amp,
                            f0,
                            effective_cutoff_hz,
                            snap.resonance,
                        ));
                    }
                }
            }
        }
        CsOscType::Sync => {
            let r_slave = cs_sync_slave_ratio(snap.texture, snap.mod_depth);
            let mut raw = Vec::with_capacity(24);
            let mut max_a = 0.0f32;
            for k in 1u32..=24u32 {
                let kf = k as f32;
                let d = kf - r_slave;
                let arg = PI * d * 0.65;
                let sinc = if arg.abs() < 1e-4 {
                    1.0
                } else {
                    (arg.sin() / arg).abs()
                };
                let amp = (0.22 / kf.sqrt()) + 0.85 * sinc / (1.0 + 0.14 * d.abs());
                max_a = max_a.max(amp);
                raw.push((kf, amp));
            }
            let inv = if max_a > 1e-5 { 1.0 / max_a } else { 1.0 };
            for (kf, amp) in raw {
                stems.push(make_cs_stem(
                    kf * f0,
                    amp * inv,
                    f0,
                    effective_cutoff_hz,
                    snap.resonance,
                ));
            }
        }
        CsOscType::RingMod => {
            let (r1, r2) = cs_ring_ratios(snap.texture, snap.mod_depth);
            let f1 = r1 * f0;
            let f2 = r2 * f0;
            for m in 1u32..=3u32 {
                for n in 1u32..=3u32 {
                    let amp = 1.0 / ((m as f32) * (n as f32));
                    if amp < 0.05 {
                        continue;
                    }
                    let mf1 = (m as f32) * f1;
                    let nf2 = (n as f32) * f2;
                    stems.push(make_cs_stem(
                        mf1 + nf2,
                        amp,
                        f0,
                        effective_cutoff_hz,
                        snap.resonance,
                    ));
                    stems.push(make_cs_stem(
                        mf1 - nf2,
                        amp,
                        f0,
                        effective_cutoff_hz,
                        snap.resonance,
                    ));
                }
            }
        }
        CsOscType::Fm => {
            let (idx, r_m) = cs_fm_params(snap.texture, snap.mod_depth);
            let fm = r_m * f0;
            let j0 = bessel_jn(0, idx).abs();
            if j0 >= 0.015 {
                stems.push(make_cs_stem(
                    f0,
                    j0,
                    f0,
                    effective_cutoff_hz,
                    snap.resonance,
                ));
            }
            for n in 1usize..=12usize {
                let amp = bessel_jn(n, idx).abs();
                if amp < 0.015 {
                    continue;
                }
                let nfm = (n as f32) * fm;
                stems.push(make_cs_stem(
                    f0 + nfm,
                    amp,
                    f0,
                    effective_cutoff_hz,
                    snap.resonance,
                ));
                stems.push(make_cs_stem(
                    f0 - nfm,
                    amp,
                    f0,
                    effective_cutoff_hz,
                    snap.resonance,
                ));
            }
        }
    }

    stems
}

/// Maps Reface CS ADSR time parameter (`0..=127`) monotonically to seconds (`0.003..=5.0 s`).
#[inline]
pub fn cs_eg_param_to_seconds(val: u8) -> f32 {
    let norm = f32::from(val.min(127)) / 127.0;
    CS_EG_T_MIN_S * (CS_EG_T_MAX_S / CS_EG_T_MIN_S).powf(norm)
}

/// Exact inverse of [`cs_eg_param_to_seconds`], clamped to `0..=127`.
#[inline]
pub fn cs_eg_seconds_to_param(seconds: f32) -> u8 {
    if !seconds.is_finite() {
        return 127;
    }
    let s = seconds.clamp(CS_EG_T_MIN_S, CS_EG_T_MAX_S);
    let norm = (s / CS_EG_T_MIN_S).ln() / (CS_EG_T_MAX_S / CS_EG_T_MIN_S).ln();
    (norm * 127.0).round().clamp(0.0, 127.0) as u8
}

/// Active stage of the Reface CS ADSR envelope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvStage {
    Attack,
    Decay,
    Sustain,
    Release,
}

impl EnvStage {
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Attack => "ATK",
            Self::Decay => "DCY",
            Self::Sustain => "SUS",
            Self::Release => "REL",
        }
    }
}

/// Time breakpoints of the Reface CS ADSR envelope given `note_hold_s`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CsEnvTrajectory {
    pub t_attack: f32,
    pub t_decay_end: f32,
    pub t_release_start: f32,
    pub t_release_end: f32,
    pub sustain: f32,
}

impl CsEnvTrajectory {
    pub fn from_snapshot(snap: &CsSynthSnapshot, note_hold_s: f32) -> Self {
        let t_attack = cs_eg_param_to_seconds(snap.attack);
        let t_decay_end = t_attack + cs_eg_param_to_seconds(snap.decay);
        let t_release_start = note_hold_s.max(0.0).max(t_decay_end);
        let t_release_end = t_release_start + cs_eg_param_to_seconds(snap.release);
        let sustain = f32::from(snap.sustain.min(127)) / 127.0;
        Self {
            t_attack,
            t_decay_end,
            t_release_start,
            t_release_end,
            sustain,
        }
    }
}

/// Coupled evaluation of the Reface CS `AEG` and `FEG` envelopes at time `t_s`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CsEnvEval {
    /// Amplitude envelope value (`0.0..=1.0`).
    pub aeg: f32,
    /// Filter envelope depth-scaled value (`0.0..=1.0`).
    pub feg_norm: f32,
    /// Effective modulated filter cutoff frequency in Hz.
    pub effective_cutoff_hz: f32,
    /// Active ADSR stage.
    pub stage: EnvStage,
}

#[inline]
fn modulated_cutoff_hz(base_cutoff_hz: f32, bal: f32, feg_norm: f32) -> f32 {
    if bal <= 1e-5 {
        return base_cutoff_hz.clamp(CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ);
    }
    // As EG Balance rises toward FEG, baseline dips slightly (-1.5 * bal oct) while
    // the envelope sweeps upward up to +4.5 * feg_norm octaves (net peak +3.0 * bal oct).
    let oct_shift = -1.5 * bal + 4.5 * feg_norm;
    (base_cutoff_hz * 2.0f32.powf(oct_shift)).clamp(CS_CUTOFF_MIN_HZ, CS_CUTOFF_MAX_HZ)
}

/// Evaluates the coupled `AEG` and `FEG` envelopes and instantaneous filter cutoff at `t_s`.
pub fn evaluate_cs_envelopes_at(snap: &CsSynthSnapshot, note_hold_s: f32, t_s: f32) -> CsEnvEval {
    let traj = CsEnvTrajectory::from_snapshot(snap, note_hold_s);
    let bal = f32::from(snap.eg_balance.min(127)) / 127.0;
    let base_fc = cutoff_param_to_hz(snap.cutoff);

    let (adsr, gate, stage) = if !t_s.is_finite() || t_s <= 0.0 {
        (0.0, 0.0, EnvStage::Attack)
    } else if t_s <= traj.t_attack {
        let u = (t_s / traj.t_attack.max(1e-5)).clamp(0.0, 1.0);
        (u, u, EnvStage::Attack)
    } else if t_s <= traj.t_decay_end {
        let dt = (traj.t_decay_end - traj.t_attack).max(1e-5);
        let u = ((t_s - traj.t_attack) / dt).clamp(0.0, 1.0);
        (1.0 + (traj.sustain - 1.0) * u, 1.0, EnvStage::Decay)
    } else if t_s <= traj.t_release_start {
        (traj.sustain, 1.0, EnvStage::Sustain)
    } else if t_s < traj.t_release_end {
        let dt = (traj.t_release_end - traj.t_release_start).max(1e-5);
        let u = ((t_s - traj.t_release_start) / dt).clamp(0.0, 1.0);
        (traj.sustain * (1.0 - u), 1.0 - u, EnvStage::Release)
    } else {
        (0.0, 0.0, EnvStage::Release)
    };

    let aeg = (adsr * (1.0 - bal) + gate * bal).clamp(0.0, 1.0);
    let feg_norm = (adsr * bal).clamp(0.0, 1.0);
    let effective_cutoff_hz = modulated_cutoff_hz(base_fc, bal, feg_norm);

    CsEnvEval {
        aeg,
        feg_norm,
        effective_cutoff_hz,
        stage,
    }
}

/// Returns `(min_hz, max_hz)` filter cutoff excursion across a full note trajectory for `snap`.
pub fn feg_cutoff_excursion_hz(snap: &CsSynthSnapshot) -> (f32, f32) {
    let base_fc = cutoff_param_to_hz(snap.cutoff);
    if snap.eg_balance == 0 {
        return (base_fc, base_fc);
    }
    let bal = f32::from(snap.eg_balance.min(127)) / 127.0;
    let lo = modulated_cutoff_hz(base_fc, bal, 0.0);
    let hi = modulated_cutoff_hz(base_fc, bal, bal);
    (lo.min(hi), lo.max(hi))
}

/// Maps Reface CS LFO speed (`0..=127`) exponentially from `0.15 Hz` up into audio-rate `~60 Hz`.
#[inline]
pub fn lfo_speed_to_hz(speed: u8) -> f32 {
    let norm = f32::from(speed.min(127)) / 127.0;
    0.15 * (60.0f32 / 0.15).powf(norm)
}

/// Returns `true` when LFO speed enters the audio-rate FM/AM range (`>= 20.0 Hz`).
#[inline]
pub fn is_lfo_audio_rate(speed: u8) -> bool {
    lfo_speed_to_hz(speed) >= 20.0
}

/// Maps Reface CS Delay `Rate` parameter (`0..=127`) to delay time in milliseconds (`15..=800 ms`).
#[inline]
pub fn cs_delay_time_ms(rate: u8) -> f32 {
    let norm = f32::from(rate.min(127)) / 127.0;
    15.0 * (800.0f32 / 15.0).powf(norm)
}

/// Inverse of [`cs_delay_time_ms`], mapping delay time in milliseconds (`15..=800 ms`)
/// back to the closest Reface CS `EffectRate` byte (`0..=127`).
#[inline]
pub fn cs_delay_ms_to_rate(ms: f32) -> u8 {
    if !ms.is_finite() {
        return 64;
    }
    let clamped = ms.clamp(15.0, 800.0);
    let norm = (clamped / 15.0).ln() / (800.0f32 / 15.0).ln();
    (norm * 127.0).round().clamp(0.0, 127.0) as u8
}

/// Formats Reface CS `AEG/FEG` balance (`0..=127`) as an unambiguous percentage balance.
pub fn format_eg_balance(val: u8) -> String {
    match val {
        0 => "100% AEG".to_string(),
        127 => "100% FEG".to_string(),
        v => {
            let feg_pct = ((f32::from(v) / 127.0) * 100.0).round().clamp(0.0, 100.0) as u8;
            let aeg_pct = 100u8.saturating_sub(feg_pct);
            format!("{aeg_pct}A / {feg_pct}F")
        }
    }
}

/// Polymorphic plot payload produced by [`sample_effect_plot`].
#[derive(Clone, Debug, PartialEq)]
pub enum CsEffectPlot {
    Off,
    /// Transfer curve `(x in [-1, 1], y in [-1, 1])`.
    Distortion {
        points: Vec<(f32, f32)>,
    },
    /// Delay impulse taps `(time_ms, amp in 0..=1)` plus optional host BPM subdivision reference ticks.
    Delay {
        delay_ms: f32,
        max_time_ms: f32,
        taps: Vec<(f32, f32)>,
        bpm_ticks_ms: Vec<(&'static str, f32)>,
    },
    /// Swept notch/comb magnitude response `(u in [0, 1] log-freq, mag in [0, 1])`.
    ModFilter {
        points: Vec<(f32, f32)>,
        is_phaser: bool,
    },
}

/// Samples a compact visualization payload for the active Reface CS effect.
pub fn sample_effect_plot(
    snap: &CsSynthSnapshot,
    host_bpm: f64,
    num_points: usize,
) -> CsEffectPlot {
    let n = num_points.max(16);
    let depth = f32::from(snap.fx_depth.min(127)) / 127.0;
    let rate = f32::from(snap.fx_rate.min(127)) / 127.0;

    match snap.fx_type {
        CsFxType::Off => CsEffectPlot::Off,
        CsFxType::Distortion => {
            let gain = 1.0 + 11.0 * depth;
            let norm = gain.tanh().max(1e-4);
            let tone_trim = 0.72 + 0.28 * rate;
            let points = (0..n)
                .map(|i| {
                    let x = -1.0 + 2.0 * (i as f32) / ((n - 1) as f32);
                    let y = ((gain * x).tanh() / norm) * tone_trim;
                    (x, y)
                })
                .collect();
            CsEffectPlot::Distortion { points }
        }
        CsFxType::Delay => {
            let delay_ms = cs_delay_time_ms(snap.fx_rate);
            let feedback = 0.12 + 0.78 * depth;
            let max_time_ms = (delay_ms * 5.2).clamp(320.0, 2400.0);
            let mut taps = vec![(0.0f32, 1.0f32)];
            let mut amp = 0.85 * (0.2 + 0.8 * depth);
            for k in 1u32..=12u32 {
                let t = (k as f32) * delay_ms;
                if t > max_time_ms || amp < 0.04 {
                    break;
                }
                taps.push((t, amp));
                amp *= feedback;
            }
            let mut bpm_ticks_ms = Vec::new();
            if host_bpm.is_finite() && host_bpm > 0.0 {
                for (lbl, sub) in [
                    ("1/16", NoteSubdivision::Sixteenth),
                    ("1/8", NoteSubdivision::Eighth),
                    ("1/8D", NoteSubdivision::DottedEighth),
                    ("1/4", NoteSubdivision::Quarter),
                ] {
                    let ms = subdivision_ms(host_bpm, sub) as f32;
                    if ms >= 10.0 && ms <= max_time_ms {
                        bpm_ticks_ms.push((lbl, ms));
                    }
                }
            }
            CsEffectPlot::Delay {
                delay_ms,
                max_time_ms,
                taps,
                bpm_ticks_ms,
            }
        }
        CsFxType::Phaser | CsFxType::ChorusFlanger => {
            let is_phaser = snap.fx_type == CsFxType::Phaser;
            let sweep = 0.18 + 0.64 * rate;
            let points = (0..n)
                .map(|i| {
                    let u = (i as f32) / ((n - 1) as f32);
                    let mag = if is_phaser {
                        // 4-stage all-pass phaser notches swept by rate, depth controls notch depth
                        let n1 = (u - sweep).abs();
                        let n2 = (u - (sweep + 0.24).min(0.95)).abs();
                        let notch1 = 1.0 - depth * (-((n1 / 0.065).powi(2))).exp();
                        let notch2 = 1.0 - depth * (-((n2 / 0.075).powi(2))).exp();
                        (notch1 * notch2).clamp(0.05, 1.0)
                    } else {
                        // Chorus / Flanger periodic comb filter notches
                        let comb_cycles = 2.0 + 6.0 * rate;
                        let comb = 0.5 * (1.0 + (TAU * comb_cycles * u).cos());
                        (1.0 - depth * 0.85 * (1.0 - comb)).clamp(0.08, 1.0)
                    };
                    (u, mag)
                })
                .collect();
            CsEffectPlot::ModFilter { points, is_phaser }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cs::CS_INIT_TG_BYTES;

    #[test]
    fn sample_cs_osc_cycles_is_finite_and_bounded_across_all_modes_and_corners() {
        for osc_raw in 0u8..=4u8 {
            for tex in [0u8, 64, 127] {
                for m in [0u8, 64, 127] {
                    let mut tg = CS_INIT_TG_BYTES;
                    tg[0x06] = osc_raw;
                    tg[0x07] = tex;
                    tg[0x08] = m;
                    let snap = CsSynthSnapshot::from_tg_bytes(&tg);
                    let samples = sample_cs_osc_cycles(&snap, 96);
                    assert_eq!(samples.len(), 96);
                    for &s in &samples {
                        assert!(
                            s.is_finite() && (-1.05..=1.05).contains(&s),
                            "out-of-bounds sample for osc={osc_raw} tex={tex} mod={m}: {s}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cs_filter_model_matches_dc_18db_slope_resonance_monotonicity_and_cutoff_roundtrip() {
        let fc = 1000.0f32;
        // DC gain == 0 dB
        assert!(cs_filter_gain_db(0.0, fc, 0).abs() < 1e-4);
        assert!(cs_filter_gain_db(0.0, fc, 127).abs() < 1e-4);

        // Asymptotic slope between 8*fc and 16*fc is -18 dB/oct within [-18.5, -17.5]
        for res in [0u8, 64, 120] {
            let g8 = cs_filter_gain_db(8.0 * fc, fc, res);
            let g16 = cs_filter_gain_db(16.0 * fc, fc, res);
            let slope = g16 - g8;
            assert!(
                (-18.5..=-17.5).contains(&slope),
                "expected -18 dB/oct slope for res={res}, got {slope:.3} dB/oct"
            );
        }

        // Peak gain at x = 1 increases strictly monotonically with resonance
        let mut prev = cs_filter_gain_db(fc, fc, 0);
        for res in 1u8..=127u8 {
            let cur = cs_filter_gain_db(fc, fc, res);
            assert!(
                cur > prev,
                "filter gain at cutoff must increase with resonance at res={res}: {prev} -> {cur}"
            );
            prev = cur;
        }

        // Cutoff round-trip within +/- 1 across 0..=127
        for c in 0u8..=127u8 {
            let hz = cutoff_param_to_hz(c);
            let recovered = hz_to_cutoff_param(hz);
            assert!(
                (i16::from(recovered) - i16::from(c)).abs() <= 1,
                "cutoff round-trip failed for c={c}: hz={hz}, recovered={recovered}"
            );
        }
        assert!(!is_near_self_oscillation(107));
        assert!(is_near_self_oscillation(108));
    }

    #[test]
    fn evaluate_cs_envelopes_at_respects_eg_balance_and_excursion() {
        let mut tg = CS_INIT_TG_BYTES;
        tg[0x09] = 64; // mid cutoff
        tg[0x0C] = 30; // attack
        tg[0x0D] = 45; // decay
        tg[0x0E] = 64; // sustain ~50%
        tg[0x0F] = 40; // release

        // Case 1: eg_balance == 0 (pure AEG)
        tg[0x0B] = 0;
        let snap_aeg = CsSynthSnapshot::from_tg_bytes(&tg);
        let fc = cutoff_param_to_hz(64);
        assert_eq!(feg_cutoff_excursion_hz(&snap_aeg), (fc, fc));
        let traj = CsEnvTrajectory::from_snapshot(&snap_aeg, 1.5);
        let at_peak = evaluate_cs_envelopes_at(&snap_aeg, 1.5, traj.t_attack);
        let at_sus = evaluate_cs_envelopes_at(&snap_aeg, 1.5, traj.t_release_start);
        assert!((at_peak.aeg - 1.0).abs() < 1e-4);
        assert!((at_sus.aeg - (64.0 / 127.0)).abs() < 1e-3);
        assert!(at_peak.feg_norm.abs() < 1e-5);
        assert!((at_peak.effective_cutoff_hz - fc).abs() < 1e-3);

        // Case 2: eg_balance == 127 (full FEG, flat AEG plateau during sustain)
        tg[0x0B] = 127;
        let snap_feg = CsSynthSnapshot::from_tg_bytes(&tg);
        let (lo_fc, hi_fc) = feg_cutoff_excursion_hz(&snap_feg);
        assert!(
            hi_fc > lo_fc * 4.0,
            "expected wide FEG excursion, got ({lo_fc}, {hi_fc})"
        );
        let peak_feg = evaluate_cs_envelopes_at(&snap_feg, 1.5, traj.t_attack);
        let sus_feg = evaluate_cs_envelopes_at(&snap_feg, 1.5, traj.t_release_start);
        assert!((peak_feg.feg_norm - 1.0).abs() < 1e-4);
        assert!((sus_feg.feg_norm - (64.0 / 127.0)).abs() < 1e-3);
        assert!(
            (sus_feg.aeg - 1.0).abs() < 1e-4,
            "AEG must hold flat at 1.0 during sustain when eg_balance == 127, got {}",
            sus_feg.aeg
        );

        // ADSR time mapping round-trip
        for p in 0u8..=127u8 {
            let s = cs_eg_param_to_seconds(p);
            let back = cs_eg_seconds_to_param(s);
            assert!((i16::from(back) - i16::from(p)).abs() <= 1);
        }
    }

    #[test]
    fn compute_cs_spectrum_matches_pulse_nulls_fm_bessel_and_ringmod_foldover() {
        let f0 = 220.0f32;
        let open_fc = 18_000.0f32;

        // 1. Pulse at duty = 0.5 (mod = 0, texture = 0) suppresses even harmonics 2x, 4x
        let mut tg = CS_INIT_TG_BYTES;
        tg[0x06] = 1; // Pulse
        tg[0x07] = 0;
        tg[0x08] = 0;
        let pulse_stems = compute_cs_spectrum(&CsSynthSnapshot::from_tg_bytes(&tg), f0, open_fc);
        assert!(pulse_stems
            .iter()
            .any(|s| (s.ratio_to_f0 - 1.0).abs() < 1e-3));
        assert!(pulse_stems
            .iter()
            .any(|s| (s.ratio_to_f0 - 3.0).abs() < 1e-3));
        assert!(
            !pulse_stems
                .iter()
                .any(|s| (s.ratio_to_f0 - 2.0).abs() < 1e-2 || (s.ratio_to_f0 - 4.0).abs() < 1e-2),
            "50% square wave must suppress 2x and 4x harmonics: {pulse_stems:?}"
        );

        // 2. FM mode matches viz_common::bessel_jn weights
        tg[0x06] = 4; // FM
        tg[0x07] = 64; // mid index
        tg[0x08] = 40; // modulator ratio
        let snap_fm = CsSynthSnapshot::from_tg_bytes(&tg);
        let (idx, r_m) = cs_fm_params(snap_fm.texture, snap_fm.mod_depth);
        let fm_stems = compute_cs_spectrum(&snap_fm, f0, open_fc);
        let expected_j1 = bessel_jn(1, idx).abs();
        let upper1 = fm_stems
            .iter()
            .find(|s| (s.ratio_to_f0 - (1.0 + r_m)).abs() < 1e-3)
            .expect("FM upper 1st-order sideband missing");
        assert!(
            (upper1.pre_filter_amp - expected_j1).abs() < 1e-4,
            "FM stem amp {} != |J_1({idx})| = {expected_j1}",
            upper1.pre_filter_amp
        );

        // 3. Ring Mod flags negative-frequency foldovers when r2 > r1
        tg[0x06] = 3; // RingMod
        tg[0x07] = 0; // r1 = 1.0
        tg[0x08] = 80; // r2 > 5.0 -> f1 - f2 < 0
        let ring_stems = compute_cs_spectrum(&CsSynthSnapshot::from_tg_bytes(&tg), f0, open_fc);
        assert!(
            ring_stems.iter().any(|s| s.folded),
            "Ring Mod with r2 > r1 must flag negative-frequency foldovers"
        );
    }

    #[test]
    fn sample_effect_plot_and_lfo_speed_work_for_all_modes() {
        assert!(!is_lfo_audio_rate(0));
        assert!(is_lfo_audio_rate(127));
        assert!(lfo_speed_to_hz(127) > 50.0);

        for fx_raw in 0u8..=4u8 {
            let mut tg = CS_INIT_TG_BYTES;
            tg[0x10] = fx_raw;
            tg[0x11] = 80;
            tg[0x12] = 64;
            let plot = sample_effect_plot(&CsSynthSnapshot::from_tg_bytes(&tg), 120.0, 48);
            match (fx_raw, plot) {
                (0, CsEffectPlot::Distortion { points }) => assert_eq!(points.len(), 48),
                (1, CsEffectPlot::ModFilter { points, is_phaser }) => {
                    assert_eq!(points.len(), 48);
                    assert!(!is_phaser);
                }
                (2, CsEffectPlot::ModFilter { points, is_phaser }) => {
                    assert_eq!(points.len(), 48);
                    assert!(is_phaser);
                }
                (
                    3,
                    CsEffectPlot::Delay {
                        taps, bpm_ticks_ms, ..
                    },
                ) => {
                    assert!(taps.len() >= 2);
                    assert!(!bpm_ticks_ms.is_empty());
                }
                (4, CsEffectPlot::Off) => {}
                other => panic!("unexpected plot variant: {other:?}"),
            }
        }

        assert_eq!(format_eg_balance(0), "100% AEG");
        assert_eq!(format_eg_balance(64), "50A / 50F");
        assert_eq!(format_eg_balance(88), "31A / 69F");
        assert_eq!(format_eg_balance(127), "100% FEG");

        for rate in 0u8..=127u8 {
            let ms = cs_delay_time_ms(rate);
            let back = cs_delay_ms_to_rate(ms);
            assert!(
                (i16::from(back) - i16::from(rate)).abs() <= 1,
                "delay rate round-trip failed for {rate}: ms={ms}, back={back}"
            );
        }
    }
}
