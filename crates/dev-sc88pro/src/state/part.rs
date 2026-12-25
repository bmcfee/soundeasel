//! Per-part Roland SC-88Pro state.

use serde::{Deserialize, Serialize};

use crate::data::ToneMap;

use super::drum::RhythmMode;
use super::mod_matrix::{ModDest, ModSource, PartModMatrix};

pub(super) fn default_true() -> bool {
    true
}

fn default_pitch_bend_range() -> u8 {
    0x42
}

fn default_center_64() -> u8 {
    64
}

/// Per-part SC-88Pro state (16 parts per port).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartState {
    /// Assigned MIDI receive channel (`0..=15` for channels 1..=16).
    pub midi_channel: u8,
    /// Active sound map (`sc88pro` / `sc88` / `sc55`, CC#32 = 3 / 2 / 1).
    pub map: ToneMap,
    /// Variation bank MSB (`CC#0`, `0..=127`).
    pub bank_msb: u8,
    /// 0-indexed Program Change number (`0..=127`).
    pub program: u8,
    /// Part Level (`40 1x 19`, default `100` / `0x64`).
    pub level: u8,
    /// Part Panpot (`40 1x 1C`, `1..=127` = L63..R63, default `64`; `random_pan` emits `0`).
    pub pan: u8,
    /// Explicit Random Pan mode (`40 1x 1C = 0x00`, default `false`).
    #[serde(default)]
    pub random_pan: bool,
    /// Reverb Send Level (`40 1x 22`, default `40` / `0x28`).
    pub reverb_send: u8,
    /// Chorus Send Level (`40 1x 21`, default `0`).
    pub chorus_send: u8,
    /// Delay Send Level (`40 1x 2C`, default `0`).
    pub delay_send: u8,
    /// Pitch Key Shift (`40 1x 16`, `0x28..=0x58` -> `-24..=+24`, default `64`).
    pub key_shift: u8,
    /// Tone Modify 1: Vibrato Rate (`40 1x 30`, default `64`).
    pub vibrato_rate: u8,
    /// Tone Modify 2: Vibrato Depth (`40 1x 31`, default `64`).
    pub vibrato_depth: u8,
    /// Tone Modify 3: TVF Cutoff Freq (`40 1x 32`, default `64`).
    pub cutoff: u8,
    /// Tone Modify 4: TVF Resonance (`40 1x 33`, default `64`).
    pub resonance: u8,
    /// Tone Modify 5: TVF & TVA Env Attack (`40 1x 34`, default `64`).
    pub attack: u8,
    /// Tone Modify 6: TVF & TVA Env Decay (`40 1x 35`, default `64`).
    pub decay: u8,
    /// Tone Modify 7: TVF & TVA Env Release (`40 1x 36`, default `64`).
    pub release: u8,
    /// Tone Modify 8: Vibrato Delay (`40 1x 37`, default `64`).
    pub vibrato_delay: u8,
    /// Use For Rhythm Part (`40 1x 15`: `0` = Off, `1` = Map1, `2` = Map2).
    #[serde(default)]
    pub rhythm_map: u8,
    /// Typed Rhythm Part mode (`40 1x 15`: Normal, Drum Map 1, Drum Map 2).
    #[serde(default)]
    pub rhythm_mode: RhythmMode,
    /// Part EQ On/Off (`40 4x 20`, default `true`).
    #[serde(default = "default_true")]
    pub eq_enabled: bool,
    /// Output Assign (`40 4x 21`: `0`..=`3`, default `0` = OUTPUT-1).
    pub output_assign: u8,
    /// Part EFX Assign (`40 4x 22`: `false` = BYPASS, `true` = EFX).
    pub efx_enabled: bool,
    /// Pitch Bend Range (`40 2x 10`: `0x40..=0x58` -> `0..=24` semitones, default `0x42` = 2).
    #[serde(default = "default_pitch_bend_range")]
    pub pitch_bend_range: u8,
    /// Pitch Fine Tune MSB (`40 1x 2A`: `0..=127`, center `64` -> `-100..=+100` cents).
    #[serde(default = "default_center_64")]
    pub fine_tune: u8,
    /// Portamento Switch (`CC#65`: `false` = 0, `true` = 127).
    #[serde(default)]
    pub portamento_on: bool,
    /// Portamento Time (`CC#5`: `0..=127`).
    #[serde(default)]
    pub portamento_time: u8,
    /// Host-side Mixer Mute toggle (preserves `level` while silencing hardware part).
    #[serde(default)]
    pub muted: bool,
    /// Host-side Mixer Solo toggle.
    #[serde(default)]
    pub soloed: bool,
    /// Per-part GS Modulation Matrix (`40 2x 00..5A`) and CC1/CC2 controller numbers (`40 1x 1F..20`).
    #[serde(default)]
    pub mod_matrix: PartModMatrix,
    /// Per-part 12-note Scale Tuning offsets in cents (`40 1x 40..4B`, `-64..=+63`, `0` = 12-TET).
    #[serde(default)]
    pub scale_tuning: [i8; 12],
}

impl PartState {
    /// Creates factory GS Reset defaults for a 0-indexed part (`0..=15`).
    pub fn default_for_part(part: u8) -> Self {
        Self {
            midi_channel: part & 0x0F,
            map: ToneMap::Sc88Pro,
            bank_msb: 0,
            program: 0,
            level: 100,
            pan: 64,
            random_pan: false,
            reverb_send: 40,
            chorus_send: 0,
            delay_send: 0,
            key_shift: 64,
            vibrato_rate: 64,
            vibrato_depth: 64,
            cutoff: 64,
            resonance: 64,
            attack: 64,
            decay: 64,
            release: 64,
            vibrato_delay: 64,
            rhythm_map: if part == 9 { 1 } else { 0 },
            rhythm_mode: if part == 9 {
                RhythmMode::DrumMap1
            } else {
                RhythmMode::Normal
            },
            eq_enabled: true,
            output_assign: 0,
            efx_enabled: false,
            pitch_bend_range: 0x42, // 2 semitones
            fine_tune: 64,          // 0 cents
            portamento_on: false,
            portamento_time: 0,
            muted: false,
            soloed: false,
            mod_matrix: PartModMatrix::default(),
            scale_tuning: [0; 12],
        }
    }

    /// Returns the effective GS `40 1x 1C` byte (`0x00` if `random_pan`, else clamped `1..=127`).
    #[inline]
    pub fn effective_pan_byte(&self) -> u8 {
        if self.random_pan {
            0x00
        } else {
            self.pan.clamp(1, 127)
        }
    }

    /// Returns the effective Pitch Bend Range (`40 2x 10`), preferring non-default
    /// `mod_matrix(Bend, Pitch)` while keeping direct `pitch_bend_range` writes valid.
    #[inline]
    pub fn effective_bend_pitch(&self) -> u8 {
        let matrix_val = self.mod_matrix.get(ModSource::Bend, ModDest::Pitch);
        if matrix_val != 0x42 {
            matrix_val
        } else {
            self.pitch_bend_range
        }
    }

    /// Returns the effective [`RhythmMode`] (`40 1x 15`), falling back to legacy `rhythm_map`
    /// when deserializing v1 fixtures where `rhythm_mode` defaulted to `Normal`.
    #[inline]
    pub const fn effective_rhythm_mode(&self) -> RhythmMode {
        if !matches!(self.rhythm_mode, RhythmMode::Normal) {
            self.rhythm_mode
        } else {
            RhythmMode::from_u8(self.rhythm_map)
        }
    }

    /// Sets both `rhythm_mode` and legacy `rhythm_map` (`40 1x 15`) in lockstep.
    #[inline]
    pub fn set_rhythm_mode(&mut self, mode: RhythmMode) {
        self.rhythm_mode = mode;
        self.rhythm_map = mode.as_u8();
    }
}
