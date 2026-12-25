//! Pure, GUI-independent parameter-space math and topology models for the Roland SC-88Pro.
//!
//! Intentionally free of `egui` or MIDI I/O dependencies so it can be unit-tested
//! headlessly and reused cleanly across UI and CLI crates.

use crate::data::{catalog, EfxAlgorithm};
use crate::state::Sc88ProState;

/// Type alias matching the SC-88Pro EFX algorithm definition in [`crate::data`].
pub type EfxDef = EfxAlgorithm;

/// High-level signal-routing topology for any of the 64 SC-88Pro EFX algorithms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EfxTopology {
    /// Single-stage effect processor.
    Single(&'static str),
    /// Two (or multi-stage) effects connected in series (`A -> B`).
    DualSerial(&'static str, &'static str),
    /// Two independent effects split across parallel paths (`A || B`).
    DualParallel(&'static str, &'static str),
}

/// A single stereo delay impulse tap (or feedback echo) on a millisecond timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DelayTap {
    pub time_ms: f32,
    pub left: f32,
    pub right: f32,
    pub is_feedback: bool,
}

const MIN_BODE_HZ: f32 = 10.0;
const MAX_BODE_HZ: f32 = 24_000.0;
const MAX_FEEDBACK_TAPS: usize = 16;
/// -48 dB amplitude floor (`10^(-48/20)`).
const FEEDBACK_FLOOR_AMP: f32 = 0.003_981_07;

#[inline]
fn clamp_freq(freq_hz: f32) -> f32 {
    if !freq_hz.is_finite() {
        1000.0
    } else {
        freq_hz.clamp(MIN_BODE_HZ, MAX_BODE_HZ)
    }
}

/// Continuous-frequency 2nd-order Butterworth low-shelf magnitude response in dB.
pub fn low_shelf_gain_db(freq_hz: f32, corner_hz: f32, gain_db: f32) -> f32 {
    if gain_db.abs() < 1e-4 {
        return 0.0;
    }
    let f = clamp_freq(freq_hz);
    let f0 = corner_hz.max(10.0);
    let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
    let u = f64::from(f) / f64::from(f0);
    let u2 = u * u;
    let num = (a - u2).powi(2) + 2.0 * a * u2;
    let den = (1.0 - a * u2).powi(2) + 2.0 * a * u2;
    let mag2 = (a * a * num / den.max(1e-18)).max(1e-12);
    (10.0 * mag2.log10()) as f32
}

/// Continuous-frequency 2nd-order Butterworth high-shelf magnitude response in dB.
pub fn high_shelf_gain_db(freq_hz: f32, corner_hz: f32, gain_db: f32) -> f32 {
    if gain_db.abs() < 1e-4 {
        return 0.0;
    }
    let f = clamp_freq(freq_hz);
    let f0 = corner_hz.max(10.0);
    let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
    let u = f64::from(f) / f64::from(f0);
    let u2 = u * u;
    let num = (1.0 - a * u2).powi(2) + 2.0 * a * u2;
    let den = (a - u2).powi(2) + 2.0 * a * u2;
    let mag2 = (a * a * num / den.max(1e-18)).max(1e-12);
    (10.0 * mag2.log10()) as f32
}

/// Continuous-frequency peaking EQ bell magnitude response in dB.
pub fn peaking_eq_gain_db(freq_hz: f32, center_hz: f32, q: f32, gain_db: f32) -> f32 {
    if gain_db.abs() < 1e-4 {
        return 0.0;
    }
    let f = clamp_freq(freq_hz);
    let f0 = center_hz.max(10.0);
    let q_safe = q.clamp(0.2, 20.0);
    let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
    let u = f64::from(f) / f64::from(f0);
    let diff = 1.0 - u * u;
    let bw = u / f64::from(q_safe);
    let num = diff * diff + (a * bw).powi(2);
    let den = diff * diff + (bw / a).powi(2);
    let mag2 = (num / den.max(1e-18)).max(1e-12);
    (10.0 * mag2.log10()) as f32
}

/// Continuous-frequency 2-pole resonant low-pass filter magnitude response in dB.
pub fn lpf_2pole_gain_db(freq_hz: f32, cutoff_hz: f32, q: f32) -> f32 {
    let f = clamp_freq(freq_hz);
    let fc = cutoff_hz.max(10.0);
    let q_safe = q.clamp(0.35, 16.0);
    let u = f64::from(f) / f64::from(fc);
    let diff = 1.0 - u * u;
    let damp = u / f64::from(q_safe);
    let mag2 = (1.0 / (diff * diff + damp * damp)).max(1e-12);
    (10.0 * mag2.log10()) as f32
}

/// Continuous-frequency 2-pole resonant high-pass filter magnitude response in dB.
pub fn hpf_2pole_gain_db(freq_hz: f32, cutoff_hz: f32, q: f32) -> f32 {
    let f = clamp_freq(freq_hz);
    let fc = cutoff_hz.max(10.0);
    let q_safe = q.clamp(0.35, 16.0);
    let u = f64::from(f) / f64::from(fc);
    let u2 = u * u;
    let diff = 1.0 - u2;
    let damp = u / f64::from(q_safe);
    let mag2 = ((u2 * u2) / (diff * diff + damp * damp)).max(1e-12);
    (10.0 * mag2.log10()) as f32
}

/// Continuous-frequency 2-pole band-pass filter magnitude response in dB (0 dB at center).
pub fn bpf_2pole_gain_db(freq_hz: f32, center_hz: f32, q: f32) -> f32 {
    let f = clamp_freq(freq_hz);
    let fc = center_hz.max(10.0);
    let q_safe = q.clamp(0.35, 16.0);
    let u = f64::from(f) / f64::from(fc);
    let diff = 1.0 - u * u;
    let damp = u / f64::from(q_safe);
    let mag2 = ((damp * damp) / (diff * diff + damp * damp)).max(1e-12);
    (10.0 * mag2.log10()) as f32
}

/// Global 2-Band Shelving EQ Bode magnitude response in dB.
///
/// Uses continuous-frequency 2nd-order shelving curves (`low_freq_hz` = 200 or 400 Hz,
/// `high_freq_hz` = 3000 or 6000 Hz, gains in `-12..=+12 dB`).
pub fn eq_2band_gain_db(
    freq_hz: f32,
    low_freq_hz: f32,
    low_gain_db: f32,
    high_freq_hz: f32,
    high_gain_db: f32,
) -> f32 {
    low_shelf_gain_db(freq_hz, low_freq_hz, low_gain_db)
        + high_shelf_gain_db(freq_hz, high_freq_hz, high_gain_db)
}

/// Helper converting [`crate::state::EqState`] into `(low_freq_hz, low_gain_db, high_freq_hz, high_gain_db)`.
#[inline]
pub fn global_eq_params_hz_db(state: &Sc88ProState) -> (f32, f32, f32, f32) {
    let lf = if state.eq.low_freq == 0 { 200.0 } else { 400.0 };
    let lg = (f32::from(state.eq.low_gain) - 64.0).clamp(-12.0, 12.0);
    let hf = if state.eq.high_freq == 0 {
        3000.0
    } else {
        6000.0
    };
    let hg = (f32::from(state.eq.high_gain) - 64.0).clamp(-12.0, 12.0);
    (lf, lg, hf, hg)
}

/// Parses a numeric value from an SC-88Pro EFX data table (`data/sc88pro/efx.json`),
/// converting `k`-suffixed frequencies (`"1.25k"` -> `1250.0`) and returning `None`
/// for non-numeric entries such as `"Bypass"`.
pub fn parse_efx_table_value_f32(table_id: u8, raw: u8) -> Option<f32> {
    let tbl = catalog().efx.data_tables.get(&table_id.to_string())?;
    let s = tbl.values.get(&raw.to_string())?.trim();
    if s.eq_ignore_ascii_case("bypass") {
        return None;
    }
    if let Some(num) = s.strip_suffix('k').or_else(|| s.strip_suffix('K')) {
        return num.trim().parse::<f32>().ok().map(|v| v * 1000.0);
    }
    s.parse::<f32>().ok()
}

#[inline]
fn efx_slot_val(efx_def: &EfxDef, values: &[u8], param_index: u8) -> u8 {
    if let Some(&v) = values.get(usize::from(param_index.saturating_sub(1))) {
        return v;
    }
    efx_def
        .parameters
        .iter()
        .find(|p| p.param_index == param_index)
        .map_or(64, |p| p.default)
}

#[inline]
fn efx_gain_db(raw: u8) -> f32 {
    (f32::from(raw) - 64.0).clamp(-12.0, 12.0)
}

#[inline]
fn efx_q_index_to_q(idx: u8) -> f32 {
    match idx {
        0 => 0.5,
        1 => 1.0,
        2 => 2.0,
        3 => 4.0,
        _ => 9.0,
    }
}

/// Evaluates the frequency-response Bode magnitude (in dB) at `freq_hz` for EFX
/// algorithms that define explicit absolute frequency/gain/filter parameters.
///
/// Returns `None` for algorithms without an absolute frequency response (e.g. delays,
/// reverbs, drives, tremolo, pitch shifters).
pub fn evaluate_efx_bode_db(efx_def: &EfxDef, values: &[u8], freq_hz: f32) -> Option<f32> {
    let f = clamp_freq(freq_hz);
    match (efx_def.type_msb, efx_def.type_lsb) {
        // 01: Stereo-EQ (Low shelf + Mid 1 + Mid 2 + High shelf)
        (0x01, 0x00) => {
            let lf = if efx_slot_val(efx_def, values, 1) == 0 {
                200.0
            } else {
                400.0
            };
            let lg = efx_gain_db(efx_slot_val(efx_def, values, 2));
            let hf = if efx_slot_val(efx_def, values, 3) == 0 {
                4000.0
            } else {
                8000.0
            };
            let hg = efx_gain_db(efx_slot_val(efx_def, values, 4));
            let m1_f = parse_efx_table_value_f32(10, efx_slot_val(efx_def, values, 5))
                .unwrap_or(1000.0);
            let m1_q = efx_q_index_to_q(efx_slot_val(efx_def, values, 6));
            let m1_g = efx_gain_db(efx_slot_val(efx_def, values, 7));
            let m2_f = parse_efx_table_value_f32(10, efx_slot_val(efx_def, values, 8))
                .unwrap_or(2000.0);
            let m2_q = efx_q_index_to_q(efx_slot_val(efx_def, values, 9));
            let m2_g = efx_gain_db(efx_slot_val(efx_def, values, 10));

            Some(
                eq_2band_gain_db(f, lf, lg, hf, hg)
                    + peaking_eq_gain_db(f, m1_f, m1_q, m1_g)
                    + peaking_eq_gain_db(f, m2_f, m2_q, m2_g),
            )
        }
        // 02: Spectrum (8-band graphic EQ at fixed SC-88Pro center frequencies)
        (0x01, 0x01) => {
            const BAND_FREQS: [f32; 8] =
                [250.0, 500.0, 1000.0, 1250.0, 2000.0, 3150.0, 4000.0, 8000.0];
            let q = efx_q_index_to_q(efx_slot_val(efx_def, values, 9));
            let mut db = 0.0f32;
            for (i, &cf) in BAND_FREQS.iter().enumerate() {
                let gain = efx_gain_db(efx_slot_val(efx_def, values, (i + 1) as u8));
                db += peaking_eq_gain_db(f, cf, q, gain);
            }
            Some(db)
        }
        // 03: Enhancer (harmonic brilliance presence shelf + post 2-band EQ)
        (0x01, 0x02) => {
            let sens = f32::from(efx_slot_val(efx_def, values, 1)) / 127.0;
            let mix = f32::from(efx_slot_val(efx_def, values, 2)) / 127.0;
            let lg = efx_gain_db(efx_slot_val(efx_def, values, 17));
            let hg = efx_gain_db(efx_slot_val(efx_def, values, 18));
            let presence_db = 9.0 * sens * mix;
            Some(
                high_shelf_gain_db(f, 4500.0, presence_db)
                    + eq_2band_gain_db(f, 200.0, lg, 4000.0, hg),
            )
        }
        // 07: Phaser (4-stage notch/comb response anchored at Manual Hz + post 2-band EQ)
        (0x01, 0x20) => {
            let manual_hz = parse_efx_table_value_f32(12, efx_slot_val(efx_def, values, 1))
                .unwrap_or(620.0);
            let reso = f32::from(efx_slot_val(efx_def, values, 4)) / 127.0;
            let mix = f32::from(efx_slot_val(efx_def, values, 5)) / 127.0;
            let lg = efx_gain_db(efx_slot_val(efx_def, values, 17));
            let hg = efx_gain_db(efx_slot_val(efx_def, values, 18));
            let notch_depth = -12.0 * mix;
            let peak_boost = 4.5 * reso * mix;
            let mut phaser_db = 0.0f32;
            for mult in [0.5_f32, 1.0, 2.0, 4.0] {
                let cf = (manual_hz * mult).clamp(40.0, 18_000.0);
                phaser_db += peaking_eq_gain_db(f, cf, 3.2 + reso * 3.0, notch_depth);
                phaser_db += peaking_eq_gain_db(f, (cf * 1.41).min(19_000.0), 2.5, peak_boost);
            }
            Some(phaser_db + eq_2band_gain_db(f, 200.0, lg, 4000.0, hg))
        }
        // 08: Auto Wah (LPF / BPF around Manual + Peak + post 2-band EQ)
        (0x01, 0x21) => {
            let fil_type = efx_slot_val(efx_def, values, 1);
            let manual = f32::from(efx_slot_val(efx_def, values, 3)) / 127.0;
            let peak = f32::from(efx_slot_val(efx_def, values, 4)) / 127.0;
            let center_hz = 160.0 * (4500.0_f32 / 160.0).powf(manual);
            let q = 0.7 + peak * 7.5;
            let lg = efx_gain_db(efx_slot_val(efx_def, values, 17));
            let hg = efx_gain_db(efx_slot_val(efx_def, values, 18));
            let filt = if fil_type == 0 {
                lpf_2pole_gain_db(f, center_hz, q)
            } else {
                bpf_2pole_gain_db(f, center_hz, q)
            };
            Some((filt + eq_2band_gain_db(f, 200.0, lg, 4000.0, hg)).clamp(-36.0, 24.0))
        }
        // 34: Lo-Fi 2 (pre LPF/HPF filter + post 2-band EQ)
        (0x01, 0x73) => {
            let fil_type = efx_slot_val(efx_def, values, 2);
            let cutoff_hz =
                parse_efx_table_value_f32(9, efx_slot_val(efx_def, values, 3)).unwrap_or(1000.0);
            let lg = efx_gain_db(efx_slot_val(efx_def, values, 17));
            let hg = efx_gain_db(efx_slot_val(efx_def, values, 18));
            let filt = match fil_type {
                1 => lpf_2pole_gain_db(f, cutoff_hz, 0.707),
                2 => hpf_2pole_gain_db(f, cutoff_hz, 0.707),
                _ => 0.0,
            };
            Some((filt + eq_2band_gain_db(f, 200.0, lg, 4000.0, hg)).clamp(-36.0, 24.0))
        }
        // Multi-FX algorithms with a built-in 3-band EQ stage:
        // 47: Rotary Multi (3..7), 55: Keyboard Multi (3..7)
        (0x02, 0x0C) | (0x05, 0x00) => {
            Some(eval_multi_3band_eq(efx_def, values, f, 3, 4, 5, 6, 7))
        }
        // 49: GTR Multi 2 (10..14), 53: Bass Multi (10..14)
        (0x04, 0x01) | (0x04, 0x05) => {
            Some(eval_multi_3band_eq(efx_def, values, f, 10, 11, 12, 13, 14))
        }
        // 51: Clean Gt Multi1 (5..9)
        (0x04, 0x03) => Some(eval_multi_3band_eq(efx_def, values, f, 5, 6, 7, 8, 9)),
        // 52: Clean Gt Multi2 (7..11)
        (0x04, 0x04) => Some(eval_multi_3band_eq(efx_def, values, f, 7, 8, 9, 10, 11)),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_multi_3band_eq(
    efx_def: &EfxDef,
    values: &[u8],
    freq_hz: f32,
    low_g_slot: u8,
    mid_f_slot: u8,
    mid_q_slot: u8,
    mid_g_slot: u8,
    high_g_slot: u8,
) -> f32 {
    let lg = efx_gain_db(efx_slot_val(efx_def, values, low_g_slot));
    let mf = parse_efx_table_value_f32(10, efx_slot_val(efx_def, values, mid_f_slot))
        .unwrap_or(1000.0);
    let mq = efx_q_index_to_q(efx_slot_val(efx_def, values, mid_q_slot));
    let mg = efx_gain_db(efx_slot_val(efx_def, values, mid_g_slot));
    let hg = efx_gain_db(efx_slot_val(efx_def, values, high_g_slot));
    eq_2band_gain_db(freq_hz, 200.0, lg, 4000.0, hg) + peaking_eq_gain_db(freq_hz, mf, mq, mg)
}

/// Evaluates the SC-88Pro Global Delay Time Center (`0x01..=0x73`) piecewise table in ms.
pub fn global_delay_center_ms(byte: u8) -> f32 {
    let clamped = byte.clamp(0x01, 0x73);
    for seg in &catalog().gs_params.delay_time_center_table {
        if clamped >= seg.min_byte && clamped <= seg.max_byte {
            let steps = f32::from(clamped - seg.min_byte);
            return (seg.min_ms + steps * seg.resolution_ms).min(seg.max_ms);
        }
    }
    f32::from(clamped)
}

/// Maps `target_ms` (clamped to hardware range) to the nearest valid Global Delay Time Center byte (`0x01..=0x73`).
pub fn nearest_global_delay_center_byte(target_ms: f32) -> u8 {
    let min_ms = global_delay_center_ms(0x01);
    let max_ms = global_delay_center_ms(0x73);
    let clamped = target_ms.clamp(min_ms, max_ms);
    let mut best_byte = 0x01u8;
    let mut best_err = f32::INFINITY;
    for b in 0x01u8..=0x73u8 {
        let err = (global_delay_center_ms(b) - clamped).abs();
        if err < best_err {
            best_err = err;
            best_byte = b;
        }
    }
    best_byte
}

/// Converts SC-88Pro `DELAY TIME RATIO LEFT/RIGHT` (`0x01..=0x78`) using the manual's
/// `100 / 24 %` (`1/24` multiplier) resolution (`~0.0417x .. 5.0x`).
#[inline]
pub fn global_delay_ratio_multiplier(byte: u8) -> f32 {
    f32::from(byte.clamp(0x01, 0x78)) / 24.0
}

/// Computes the 3-tap stereo primary impulses (`Center`, `Left`, `Right`) plus decaying
/// feedback echoes for the SC-88Pro Global Delay (`40 01 50..5A`).
pub fn compute_global_delay_taps(state: &Sc88ProState) -> Vec<DelayTap> {
    let center_ms = global_delay_center_ms(state.delay.time_center).max(0.1);
    let left_ms = (center_ms * global_delay_ratio_multiplier(state.delay.time_ratio_left)).max(0.1);
    let right_ms =
        (center_ms * global_delay_ratio_multiplier(state.delay.time_ratio_right)).max(0.1);

    let master = (f32::from(state.delay.level) / 127.0).clamp(0.0, 1.0);
    let amp_c = master * (f32::from(state.delay.level_center) / 127.0);
    let amp_l = master * (f32::from(state.delay.level_left) / 127.0);
    let amp_r = master * (f32::from(state.delay.level_right) / 127.0);

    let mut taps = vec![
        DelayTap {
            time_ms: center_ms,
            left: amp_c,
            right: amp_c,
            is_feedback: false,
        },
        DelayTap {
            time_ms: left_ms,
            left: amp_l,
            right: 0.0,
            is_feedback: false,
        },
        DelayTap {
            time_ms: right_ms,
            left: 0.0,
            right: amp_r,
            is_feedback: false,
        },
    ];

    let fb_raw = i32::from(state.delay.feedback) - 64;
    if fb_raw != 0 {
        let fb = (fb_raw as f32 / 64.0).clamp(-0.96, 0.96);
        let base_l = amp_c.max(amp_l);
        let base_r = amp_c.max(amp_r);
        if base_l > FEEDBACK_FLOOR_AMP || base_r > FEEDBACK_FLOOR_AMP {
            let mut gain = fb;
            for step in 1usize..=MAX_FEEDBACK_TAPS {
                let echo_l = base_l * gain;
                let echo_r = base_r * gain;
                if echo_l.abs() < FEEDBACK_FLOOR_AMP && echo_r.abs() < FEEDBACK_FLOOR_AMP {
                    break;
                }
                taps.push(DelayTap {
                    time_ms: center_ms * ((step + 1) as f32),
                    left: echo_l,
                    right: echo_r,
                    is_feedback: true,
                });
                gain *= fb;
            }
        }
    }

    taps.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    taps
}

/// Computes stereo delay taps and feedback echoes for EFX delay algorithms in
/// `data/sc88pro/efx.json`. Returns `None` for non-delay EFX algorithms.
pub fn compute_efx_delay_taps(efx_def: &EfxDef, values: &[u8]) -> Option<Vec<DelayTap>> {
    let mut taps = Vec::new();
    match (efx_def.type_msb, efx_def.type_lsb) {
        // 21: Stereo Delay, 22: Mod Delay
        (0x01, 0x50 | 0x51) => {
            let tm_l = parse_efx_table_value_f32(4, efx_slot_val(efx_def, values, 1))
                .unwrap_or(200.0)
                .max(0.1);
            let tm_r = parse_efx_table_value_f32(4, efx_slot_val(efx_def, values, 2))
                .unwrap_or(250.0)
                .max(0.1);
            let fb_pct = (f32::from(efx_slot_val(efx_def, values, 3)) - 64.0) * 2.0 / 100.0;
            let fb = fb_pct.clamp(-0.96, 0.96);
            let cross = efx_slot_val(efx_def, values, 4) != 0;
            let (pol_l, pol_r) = if efx_def.type_lsb == 0x50 {
                let pl = if efx_slot_val(efx_def, values, 5) != 0 {
                    -1.0
                } else {
                    1.0
                };
                let pr = if efx_slot_val(efx_def, values, 6) != 0 {
                    -1.0
                } else {
                    1.0
                };
                (pl, pr)
            } else {
                (1.0, 1.0)
            };

            taps.push(DelayTap {
                time_ms: tm_l,
                left: pol_l,
                right: 0.0,
                is_feedback: false,
            });
            taps.push(DelayTap {
                time_ms: tm_r,
                left: 0.0,
                right: pol_r,
                is_feedback: false,
            });

            if fb.abs() >= 1e-4 {
                let mut cur_t_l = tm_l;
                let mut cur_t_r = tm_r;
                let mut g = fb;
                for _ in 0..(MAX_FEEDBACK_TAPS / 2) {
                    if g.abs() < FEEDBACK_FLOOR_AMP {
                        break;
                    }
                    if cross {
                        cur_t_l += tm_r;
                        cur_t_r += tm_l;
                    } else {
                        cur_t_l += tm_l;
                        cur_t_r += tm_r;
                    }
                    taps.push(DelayTap {
                        time_ms: cur_t_l,
                        left: pol_l * g,
                        right: 0.0,
                        is_feedback: true,
                    });
                    taps.push(DelayTap {
                        time_ms: cur_t_r,
                        left: 0.0,
                        right: pol_r * g,
                        is_feedback: true,
                    });
                    g *= fb;
                }
            }
        }
        // 23: 3 Tap Delay (Table 2) & 28: 3D Delay (Table 4)
        (0x01, 0x52 | 0x57) => {
            let tbl = if efx_def.type_lsb == 0x52 { 2 } else { 4 };
            let tm_c = parse_efx_table_value_f32(tbl, efx_slot_val(efx_def, values, 1))
                .unwrap_or(300.0)
                .max(0.1);
            let tm_l = parse_efx_table_value_f32(tbl, efx_slot_val(efx_def, values, 2))
                .unwrap_or(200.0)
                .max(0.1);
            let tm_r = parse_efx_table_value_f32(tbl, efx_slot_val(efx_def, values, 3))
                .unwrap_or(235.0)
                .max(0.1);
            let fb = ((f32::from(efx_slot_val(efx_def, values, 4)) - 64.0) * 2.0 / 100.0)
                .clamp(-0.96, 0.96);
            let amp_c = f32::from(efx_slot_val(efx_def, values, 5)) / 127.0;
            let amp_l = f32::from(efx_slot_val(efx_def, values, 6)) / 127.0;
            let amp_r = f32::from(efx_slot_val(efx_def, values, 7)) / 127.0;

            taps.push(DelayTap {
                time_ms: tm_c,
                left: amp_c,
                right: amp_c,
                is_feedback: false,
            });
            taps.push(DelayTap {
                time_ms: tm_l,
                left: amp_l,
                right: 0.0,
                is_feedback: false,
            });
            taps.push(DelayTap {
                time_ms: tm_r,
                left: 0.0,
                right: amp_r,
                is_feedback: false,
            });
            append_feedback_train(
                &mut taps,
                tm_c,
                amp_c.max(amp_l),
                amp_c.max(amp_r),
                fb,
            );
        }
        // 24: 4 Tap Delay (Table 2)
        (0x01, 0x53) => {
            const PAN_WEIGHTS: [(f32, f32); 4] =
                [(1.0, 0.15), (0.75, 0.55), (0.55, 0.75), (0.15, 1.0)];
            let tm_1 = parse_efx_table_value_f32(2, efx_slot_val(efx_def, values, 1))
                .unwrap_or(500.0)
                .max(0.1);
            let mut max_l = 0.0f32;
            let mut max_r = 0.0f32;
            for i in 0..4u8 {
                let tm = parse_efx_table_value_f32(2, efx_slot_val(efx_def, values, i + 1))
                    .unwrap_or(200.0)
                    .max(0.1);
                let amp = f32::from(efx_slot_val(efx_def, values, i + 5)) / 127.0;
                let (wl, wr) = PAN_WEIGHTS[usize::from(i)];
                max_l = max_l.max(amp * wl);
                max_r = max_r.max(amp * wr);
                taps.push(DelayTap {
                    time_ms: tm,
                    left: amp * wl,
                    right: amp * wr,
                    is_feedback: false,
                });
            }
            let fb = ((f32::from(efx_slot_val(efx_def, values, 9)) - 64.0) * 2.0 / 100.0)
                .clamp(-0.96, 0.96);
            append_feedback_train(&mut taps, tm_1, max_l, max_r, fb);
        }
        // 25: Tm Ctrl Delay (Table 3)
        (0x01, 0x54) => {
            let tm = parse_efx_table_value_f32(3, efx_slot_val(efx_def, values, 1))
                .unwrap_or(500.0)
                .max(0.1);
            let fb = ((f32::from(efx_slot_val(efx_def, values, 3)) - 64.0) * 2.0 / 100.0)
                .clamp(-0.96, 0.96);
            let pan = f32::from(efx_slot_val(efx_def, values, 5)) / 127.0;
            let wl = (1.0 - pan).clamp(0.0, 1.0).sqrt();
            let wr = pan.clamp(0.0, 1.0).sqrt();
            taps.push(DelayTap {
                time_ms: tm,
                left: wl,
                right: wr,
                is_feedback: false,
            });
            append_feedback_train(&mut taps, tm, wl, wr, fb);
        }
        // Series / Parallel algorithms with Table 4 Delay stage (Dly Time at slot 6, Dly Fb at slot 7)
        (0x02, 0x02 | 0x05 | 0x08 | 0x09 | 0x0A) | (0x11, 0x00 | 0x01) => {
            let tm = parse_efx_table_value_f32(4, efx_slot_val(efx_def, values, 6))
                .unwrap_or(320.0)
                .max(0.1);
            let fb = ((f32::from(efx_slot_val(efx_def, values, 7)) - 64.0) * 2.0 / 100.0)
                .clamp(-0.96, 0.96);
            taps.push(DelayTap {
                time_ms: tm,
                left: 1.0,
                right: 1.0,
                is_feedback: false,
            });
            append_feedback_train(&mut taps, tm, 1.0, 1.0, fb);
        }
        // Multi-FX with Table 5 Delay stage
        (0x04, 0x00 | 0x02 | 0x04) | (0x05, 0x00) => {
            let tm = parse_efx_table_value_f32(5, efx_slot_val(efx_def, values, 17))
                .unwrap_or(200.0)
                .max(0.1);
            let fb = (f32::from(efx_slot_val(efx_def, values, 18)) / 127.0).clamp(0.0, 0.95);
            let mix = f32::from(efx_slot_val(efx_def, values, 19)) / 127.0;
            taps.push(DelayTap {
                time_ms: tm,
                left: mix,
                right: mix,
                is_feedback: false,
            });
            append_feedback_train(&mut taps, tm, mix, mix, fb);
        }
        (0x04, 0x03) => {
            let tm = parse_efx_table_value_f32(5, efx_slot_val(efx_def, values, 15))
                .unwrap_or(200.0)
                .max(0.1);
            let fb = (f32::from(efx_slot_val(efx_def, values, 16)) / 127.0).clamp(0.0, 0.95);
            let mix = f32::from(efx_slot_val(efx_def, values, 18)) / 127.0;
            taps.push(DelayTap {
                time_ms: tm,
                left: mix,
                right: mix,
                is_feedback: false,
            });
            append_feedback_train(&mut taps, tm, mix, mix, fb);
        }
        _ => return None,
    }

    taps.sort_by(|a, b| a.time_ms.total_cmp(&b.time_ms));
    Some(taps)
}

fn append_feedback_train(
    taps: &mut Vec<DelayTap>,
    period_ms: f32,
    base_l: f32,
    base_r: f32,
    fb: f32,
) {
    if fb.abs() < 1e-4 || (base_l.abs() < FEEDBACK_FLOOR_AMP && base_r.abs() < FEEDBACK_FLOOR_AMP)
    {
        return;
    }
    let mut gain = fb;
    for step in 1usize..=MAX_FEEDBACK_TAPS {
        let l = base_l * gain;
        let r = base_r * gain;
        if l.abs() < FEEDBACK_FLOOR_AMP && r.abs() < FEEDBACK_FLOOR_AMP {
            break;
        }
        taps.push(DelayTap {
            time_ms: period_ms * ((step + 1) as f32),
            left: l,
            right: r,
            is_feedback: true,
        });
        gain *= fb;
    }
}

/// Classifies all 64 SC-88Pro EFX algorithms into Single, Dual Serial, or Dual Parallel topologies.
pub fn classify_efx_topology(efx_def: &EfxDef) -> EfxTopology {
    match (efx_def.type_msb, efx_def.type_lsb) {
        (0x01, 0x00) => EfxTopology::Single("Stereo-EQ"),
        (0x01, 0x01) => EfxTopology::Single("Spectrum"),
        (0x01, 0x02) => EfxTopology::Single("Enhancer"),
        (0x01, 0x03) => EfxTopology::Single("Humanizer"),
        (0x01, 0x10) => EfxTopology::Single("Overdrive"),
        (0x01, 0x11) => EfxTopology::Single("Distortion"),
        (0x01, 0x20) => EfxTopology::Single("Phaser"),
        (0x01, 0x21) => EfxTopology::Single("Auto Wah"),
        (0x01, 0x22) => EfxTopology::Single("Rotary"),
        (0x01, 0x23) => EfxTopology::Single("Stereo Flanger"),
        (0x01, 0x24) => EfxTopology::Single("Step Flanger"),
        (0x01, 0x25) => EfxTopology::Single("Tremolo"),
        (0x01, 0x26) => EfxTopology::Single("Auto Pan"),
        (0x01, 0x30) => EfxTopology::Single("Compressor"),
        (0x01, 0x31) => EfxTopology::Single("Limiter"),
        (0x01, 0x40) => EfxTopology::Single("Hexa Chorus"),
        (0x01, 0x41) => EfxTopology::Single("Tremolo Chorus"),
        (0x01, 0x42) => EfxTopology::Single("Stereo Chorus"),
        (0x01, 0x43) => EfxTopology::Single("Space D"),
        (0x01, 0x44) => EfxTopology::Single("3D Chorus"),
        (0x01, 0x50) => EfxTopology::Single("Stereo Delay"),
        (0x01, 0x51) => EfxTopology::Single("Mod Delay"),
        (0x01, 0x52) => EfxTopology::Single("3 Tap Delay"),
        (0x01, 0x53) => EfxTopology::Single("4 Tap Delay"),
        (0x01, 0x54) => EfxTopology::Single("Tm Ctrl Delay"),
        (0x01, 0x55) => EfxTopology::Single("Reverb"),
        (0x01, 0x56) => EfxTopology::Single("Gate Reverb"),
        (0x01, 0x57) => EfxTopology::Single("3D Delay"),
        (0x01, 0x60) => EfxTopology::Single("2 Pitch Shifter"),
        (0x01, 0x61) => EfxTopology::Single("Fb P.Shifter"),
        (0x01, 0x70) => EfxTopology::Single("3D Auto"),
        (0x01, 0x71) => EfxTopology::Single("3D Manual"),
        (0x01, 0x72) => EfxTopology::Single("Lo-Fi 1"),
        (0x01, 0x73) => EfxTopology::Single("Lo-Fi 2"),

        // Dual Serial (02 00..0B)
        (0x02, 0x00) => EfxTopology::DualSerial("Overdrive", "Chorus"),
        (0x02, 0x01) => EfxTopology::DualSerial("Overdrive", "Flanger"),
        (0x02, 0x02) => EfxTopology::DualSerial("Overdrive", "Delay"),
        (0x02, 0x03) => EfxTopology::DualSerial("Distortion", "Chorus"),
        (0x02, 0x04) => EfxTopology::DualSerial("Distortion", "Flanger"),
        (0x02, 0x05) => EfxTopology::DualSerial("Distortion", "Delay"),
        (0x02, 0x06) => EfxTopology::DualSerial("Enhancer", "Chorus"),
        (0x02, 0x07) => EfxTopology::DualSerial("Enhancer", "Flanger"),
        (0x02, 0x08) => EfxTopology::DualSerial("Enhancer", "Delay"),
        (0x02, 0x09) => EfxTopology::DualSerial("Chorus", "Delay"),
        (0x02, 0x0A) => EfxTopology::DualSerial("Flanger", "Delay"),
        (0x02, 0x0B) => EfxTopology::DualSerial("Chorus", "Flanger"),

        // Multi-stage serial chains (02 0C, 04 00..06, 05 00)
        (0x02, 0x0C) => EfxTopology::DualSerial("OD + EQ", "Rotary"),
        (0x04, 0x00) => EfxTopology::DualSerial("Comp + OD", "Cho/Flg + Delay"),
        (0x04, 0x01) => EfxTopology::DualSerial("Comp + OD", "EQ + Cho/Flg"),
        (0x04, 0x02) => EfxTopology::DualSerial("Wah + OD", "Cho/Flg + Delay"),
        (0x04, 0x03) => EfxTopology::DualSerial("Comp + EQ", "Cho/Flg + Delay"),
        (0x04, 0x04) => EfxTopology::DualSerial("AutoWah + EQ", "Cho/Flg + Delay"),
        (0x04, 0x05) => EfxTopology::DualSerial("Comp + OD", "EQ + Cho/Flg"),
        (0x04, 0x06) => EfxTopology::DualSerial("Enhancer + Phaser", "Cho/Flg + Trem/Pan"),
        (0x05, 0x00) => EfxTopology::DualSerial("RingMod + EQ + Pitch", "Phaser + Delay"),

        // Dual Parallel (11 00..08)
        (0x11, 0x00) => EfxTopology::DualParallel("Chorus", "Delay"),
        (0x11, 0x01) => EfxTopology::DualParallel("Flanger", "Delay"),
        (0x11, 0x02) => EfxTopology::DualParallel("Chorus", "Flanger"),
        (0x11, 0x03) => EfxTopology::DualParallel("OD / DS 1", "OD / DS 2"),
        (0x11, 0x04) => EfxTopology::DualParallel("OD / DS", "Rotary"),
        (0x11, 0x05) => EfxTopology::DualParallel("OD / DS", "Phaser"),
        (0x11, 0x06) => EfxTopology::DualParallel("OD / DS", "Auto Wah"),
        (0x11, 0x07) => EfxTopology::DualParallel("Phaser", "Rotary"),
        (0x11, 0x08) => EfxTopology::DualParallel("Phaser", "Auto Wah"),

        _ => EfxTopology::Single("Custom"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_2band_bode_flat_and_shelving_asymptotes() {
        for &f in &[20.0f32, 60.0, 200.0, 400.0, 1000.0, 3000.0, 6000.0, 20_000.0] {
            let g = eq_2band_gain_db(f, 200.0, 0.0, 3000.0, 0.0);
            assert!(g.abs() < 1e-4, "expected 0 dB at {f} Hz, got {g}");
        }

        let low_20 = eq_2band_gain_db(20.0, 200.0, 9.0, 6000.0, 0.0);
        assert!(
            (low_20 - 9.0).abs() < 0.25,
            "20 Hz low shelf expected ~+9 dB, got {low_20}"
        );

        let low_neg = eq_2band_gain_db(20.0, 400.0, -12.0, 6000.0, 0.0);
        assert!(
            (low_neg + 12.0).abs() < 0.25,
            "20 Hz low shelf expected ~-12 dB, got {low_neg}"
        );

        let hi_20k = eq_2band_gain_db(20_000.0, 200.0, 0.0, 3000.0, -8.0);
        assert!(
            (hi_20k + 8.0).abs() < 0.25,
            "20 kHz high shelf expected ~-8 dB, got {hi_20k}"
        );

        let hi_boost = eq_2band_gain_db(20_000.0, 200.0, 0.0, 6000.0, 12.0);
        assert!(
            (hi_boost - 12.0).abs() < 0.35,
            "20 kHz 6k high shelf expected ~+12 dB, got {hi_boost}"
        );
    }

    #[test]
    fn global_delay_taps_honor_ratios_zero_feedback_and_negative_polarity() {
        let mut state = Sc88ProState::default();
        state.delay.time_center = 0x5A; // 200 ms
        state.delay.time_ratio_left = 12; // 50% -> 100 ms
        state.delay.time_ratio_right = 36; // 150% -> 300 ms
        state.delay.level = 127;
        state.delay.level_center = 127;
        state.delay.level_left = 100;
        state.delay.level_right = 80;
        state.delay.feedback = 64; // center = zero feedback

        let taps = compute_global_delay_taps(&state);
        assert_eq!(taps.len(), 3);
        assert!(taps.iter().all(|t| t.time_ms.is_finite() && t.time_ms > 0.0));
        assert!(taps.iter().all(|t| !t.is_feedback));
        assert!((taps[0].time_ms - 100.0).abs() < 0.1);
        assert!((taps[1].time_ms - 200.0).abs() < 0.1);
        assert!((taps[2].time_ms - 300.0).abs() < 0.1);

        // Negative polarity feedback (< 64)
        state.delay.feedback = 32; // -0.5
        let neg_taps = compute_global_delay_taps(&state);
        let fb_taps: Vec<&DelayTap> = neg_taps.iter().filter(|t| t.is_feedback).collect();
        assert!(!fb_taps.is_empty());
        assert!(fb_taps.len() <= MAX_FEEDBACK_TAPS);
        assert!(fb_taps[0].left < 0.0 && fb_taps[0].right < 0.0);
        // Alternating polarity on odd/even feedback bounces
        assert!(fb_taps[1].left > 0.0 && fb_taps[1].right > 0.0);
    }

    #[test]
    fn efx_bode_and_delay_evaluators_and_all_64_topologies() {
        let cat = catalog();
        assert_eq!(cat.efx.algorithms.len(), 64);

        for algo in &cat.efx.algorithms {
            let topo = classify_efx_topology(algo);
            match topo {
                EfxTopology::Single(s) => assert!(!s.is_empty()),
                EfxTopology::DualSerial(a, b) | EfxTopology::DualParallel(a, b) => {
                    assert!(!a.is_empty() && !b.is_empty());
                }
            }
        }

        let stereo_eq = cat.find_efx_by_type(0x01, 0x00).unwrap();
        let defaults: Vec<u8> = {
            let mut v = [0u8; 20];
            for p in &stereo_eq.parameters {
                v[usize::from(p.param_index - 1)] = p.default;
            }
            v.to_vec()
        };
        assert!(evaluate_efx_bode_db(stereo_eq, &defaults, 1000.0).is_some());
        assert!(compute_efx_delay_taps(stereo_eq, &defaults).is_none());

        let three_tap = cat.find_efx_by_type(0x01, 0x52).unwrap();
        let mut tt_vals = [0u8; 20];
        for p in &three_tap.parameters {
            tt_vals[usize::from(p.param_index - 1)] = p.default;
        }
        assert!(evaluate_efx_bode_db(three_tap, &tt_vals, 1000.0).is_none());
        let tt_taps = compute_efx_delay_taps(three_tap, &tt_vals).unwrap();
        assert!(tt_taps.len() >= 3);
    }
}
