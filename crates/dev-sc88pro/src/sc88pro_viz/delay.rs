//! Stereo delay tap models for Global Delay (`40 01 50..5A`) and EFX delays.

use crate::data::catalog;
use crate::state::Sc88ProState;

use super::{efx_slot_val, parse_efx_table_value_f32, EfxDef};

/// A single stereo delay impulse tap (or feedback echo) on a millisecond timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DelayTap {
    pub time_ms: f32,
    pub left: f32,
    pub right: f32,
    pub is_feedback: bool,
}

pub(super) const MAX_FEEDBACK_TAPS: usize = 16;
/// -48 dB amplitude floor (`10^(-48/20)`).
const FEEDBACK_FLOOR_AMP: f32 = 0.003_981_07;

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
