//! Section copy, swap, initialization, and bounded musical randomizer for [`Sc88ProState`].

use crate::data::catalog;
use crate::state::{ModDest, ModSource, PartState, Sc88ProState};

/// Options controlling bounded section randomization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RandomizeOptions {
    pub randomize_tvf_tva: bool,
    pub randomize_mod_matrix: bool,
    pub randomize_efx_params: bool,
    /// When `true`, keeps part tone/map/program, rhythm mode, and MIDI Rx channel unchanged.
    pub lock_tone_and_channel: bool,
}

impl Default for RandomizeOptions {
    fn default() -> Self {
        Self {
            randomize_tvf_tva: true,
            randomize_mod_matrix: true,
            randomize_efx_params: false,
            lock_tone_and_channel: true,
        }
    }
}

/// Simple deterministic SplitMix64 PRNG so randomized variations are reproducible
/// cleanly without heap allocations or external crates.
#[derive(Clone, Copy, Debug)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range_u8(&mut self, lo: u8, hi: u8) -> u8 {
        if hi <= lo {
            return lo;
        }
        let span = u64::from(hi - lo) + 1;
        lo + ((self.next_u64() % span) as u8)
    }
}

#[inline]
fn part_slice_mut(state: &mut Sc88ProState) -> &mut [PartState; 16] {
    if state.editing_group_b {
        &mut state.parts_b
    } else {
        &mut state.parts
    }
}

/// Copies voice, synth, modulation, scale tuning, and performance settings from `src` to `dst`
/// inside the active group, preserving `dst`'s `midi_channel`, `muted`, and `soloed`.
pub fn copy_part(state: &mut Sc88ProState, src: u8, dst: u8) {
    if src >= 16 || dst >= 16 || src == dst {
        return;
    }
    let parts = part_slice_mut(state);
    let src_clone = parts[usize::from(src)].clone();
    let dst_part = &mut parts[usize::from(dst)];
    let preserved_ch = dst_part.midi_channel;
    let preserved_muted = dst_part.muted;
    let preserved_soloed = dst_part.soloed;
    *dst_part = src_clone;
    dst_part.midi_channel = preserved_ch;
    dst_part.muted = preserved_muted;
    dst_part.soloed = preserved_soloed;
}

/// Swaps settings between two parts `a` and `b` inside the active group while keeping each
/// part's `midi_channel`, `muted`, and `soloed`.
pub fn swap_parts(state: &mut Sc88ProState, a: u8, b: u8) {
    if a >= 16 || b >= 16 || a == b {
        return;
    }
    let parts = part_slice_mut(state);
    let ai = usize::from(a);
    let bi = usize::from(b);
    let a_ch = parts[ai].midi_channel;
    let a_m = parts[ai].muted;
    let a_s = parts[ai].soloed;
    let b_ch = parts[bi].midi_channel;
    let b_m = parts[bi].muted;
    let b_s = parts[bi].soloed;

    parts.swap(ai, bi);

    parts[ai].midi_channel = a_ch;
    parts[ai].muted = a_m;
    parts[ai].soloed = a_s;
    parts[bi].midi_channel = b_ch;
    parts[bi].muted = b_m;
    parts[bi].soloed = b_s;
}

/// Copies the 6×11 Modulation Matrix & CC1/CC2 numbers from `src` to `dst` in the active group.
pub fn copy_mod_matrix(state: &mut Sc88ProState, src: u8, dst: u8) {
    if src >= 16 || dst >= 16 || src == dst {
        return;
    }
    let parts = part_slice_mut(state);
    let mat = parts[usize::from(src)].mod_matrix.clone();
    parts[usize::from(dst)].pitch_bend_range = mat.get(ModSource::Bend, ModDest::Pitch);
    parts[usize::from(dst)].mod_matrix = mat;
}

/// Copies the 12-note Scale Tuning table (`40 1x 40..4B`) from `src` to `dst` in the active group.
pub fn copy_scale_tuning(state: &mut Sc88ProState, src: u8, dst: u8) {
    if src >= 16 || dst >= 16 || src == dst {
        return;
    }
    let parts = part_slice_mut(state);
    let tbl = parts[usize::from(src)].scale_tuning;
    parts[usize::from(dst)].scale_tuning = tbl;
}

/// Resets `part` in the active group to factory GS defaults while preserving `midi_channel`.
pub fn init_part(state: &mut Sc88ProState, part: u8) {
    if part >= 16 {
        return;
    }
    let parts = part_slice_mut(state);
    let preserved_ch = parts[usize::from(part)].midi_channel;
    let mut fresh = PartState::default_for_part(part);
    fresh.midi_channel = preserved_ch;
    parts[usize::from(part)] = fresh;
}

/// Applies bounded musical randomization across selected sections of `part` and/or `state.efx`.
pub fn randomize_section(
    state: &mut Sc88ProState,
    part: u8,
    seed: u64,
    opts: RandomizeOptions,
) {
    if part >= 16 {
        return;
    }
    let mut rng = SplitMix64::new(seed ^ u64::from(part));

    if !opts.lock_tone_and_channel {
        let p = &mut part_slice_mut(state)[usize::from(part)];
        if !p.effective_rhythm_mode().is_drum() {
            let tones = &catalog().tones.tones;
            if !tones.is_empty() {
                let idx = (rng.next_u64() as usize) % tones.len();
                let entry = &tones[idx];
                p.map = entry.map;
                p.bank_msb = entry.bank_msb;
                p.program = entry.program;
            }
        }
    }

    if opts.randomize_tvf_tva {
        let p = &mut part_slice_mut(state)[usize::from(part)];
        // Musical ranges around GS center (64) to keep patches playable cleanly
        p.cutoff = rng.range_u8(36, 98);
        p.resonance = rng.range_u8(40, 92);
        p.attack = rng.range_u8(32, 92);
        p.decay = rng.range_u8(38, 92);
        p.release = rng.range_u8(40, 96);
        p.vibrato_rate = rng.range_u8(48, 84);
        p.vibrato_depth = rng.range_u8(48, 84);
        p.vibrato_delay = rng.range_u8(44, 88);
    }

    if opts.randomize_mod_matrix {
        let p = &mut part_slice_mut(state)[usize::from(part)];
        // Musical subset: modulate Mod Wheel & CC1/CAf Cutoff/LFO1 without breaking Pitch Bend range
        for src in [ModSource::Mod, ModSource::CAf, ModSource::Cc1] {
            p.mod_matrix
                .set(src, ModDest::TvfCutoff, rng.range_u8(44, 88));
            p.mod_matrix
                .set(src, ModDest::Amplitude, rng.range_u8(48, 84));
            p.mod_matrix
                .set(src, ModDest::Lfo1PitchDepth, rng.range_u8(0, 28));
            p.mod_matrix
                .set(src, ModDest::Lfo1TvfDepth, rng.range_u8(0, 32));
        }
    }

    if opts.randomize_efx_params {
        if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb) {
            for param in &algo.parameters {
                if (1..=20).contains(&param.param_index) {
                    let lo = param.min.min(param.max);
                    let hi = param.max.max(param.min);
                    state.efx.params[usize::from(param.param_index - 1)] = rng.range_u8(lo, hi);
                }
            }
        }
    }
}
