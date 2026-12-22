//! Serializable Roland SC-88Pro synthesizer state model.

use serde::{Deserialize, Serialize};

use crate::data::ToneMap;
use crate::protocol::DEFAULT_DEVICE_ID;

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
    /// Part Panpot (`40 1x 1C`, `0` = random, `1..=127` = L63..R63, default `64`).
    pub pan: u8,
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
    pub rhythm_map: u8,
    /// Part EQ On/Off (`40 4x 20`, default `true`).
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
}

fn default_pitch_bend_range() -> u8 {
    0x42
}

fn default_center_64() -> u8 {
    64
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
            eq_enabled: true,
            output_assign: 0,
            efx_enabled: false,
            pitch_bend_range: 0x42, // 2 semitones
            fine_tune: 64,          // 0 cents
            portamento_on: false,
            portamento_time: 0,
            muted: false,
            soloed: false,
        }
    }
}

/// Global GS Reverb parameters (`40 01 30..37`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReverbState {
    pub r#macro: u8,
    pub character: u8,
    pub pre_lpf: u8,
    pub level: u8,
    pub time: u8,
    pub delay_feedback: u8,
    pub predelay_time: u8,
}

impl Default for ReverbState {
    fn default() -> Self {
        Self {
            r#macro: 4, // Hall 2
            character: 4,
            pre_lpf: 0,
            level: 64,
            time: 64,
            delay_feedback: 0,
            predelay_time: 0,
        }
    }
}

/// Global GS Chorus parameters (`40 01 38..40`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChorusState {
    pub r#macro: u8,
    pub pre_lpf: u8,
    pub level: u8,
    pub feedback: u8,
    pub delay: u8,
    pub rate: u8,
    pub depth: u8,
    pub send_to_reverb: u8,
    pub send_to_delay: u8,
}

impl Default for ChorusState {
    fn default() -> Self {
        Self {
            r#macro: 2, // Chorus 3
            pre_lpf: 0,
            level: 64,
            feedback: 8,
            delay: 80,
            rate: 3,
            depth: 19,
            send_to_reverb: 0,
            send_to_delay: 0,
        }
    }
}

/// Global SC-88/Pro Delay parameters (`40 01 50..5A`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelayState {
    pub r#macro: u8,
    pub pre_lpf: u8,
    pub time_center: u8,
    pub time_ratio_left: u8,
    pub time_ratio_right: u8,
    pub level_center: u8,
    pub level_left: u8,
    pub level_right: u8,
    pub level: u8,
    pub feedback: u8,
    pub send_to_reverb: u8,
}

impl Default for DelayState {
    fn default() -> Self {
        Self {
            r#macro: 0, // Delay 1
            pre_lpf: 0,
            time_center: 0x61, // 340 ms
            time_ratio_left: 1,
            time_ratio_right: 1,
            level_center: 127,
            level_left: 0,
            level_right: 0,
            level: 64,
            feedback: 0x50, // +16 (center 64)
            send_to_reverb: 0,
        }
    }
}

/// Global SC-88/Pro 2-band Equalizer parameters (`40 02 00..03`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EqState {
    /// `0` = 200 Hz, `1` = 400 Hz.
    pub low_freq: u8,
    /// `0x34..=0x4C` (`-12..=+12 dB`, center `64`).
    pub low_gain: u8,
    /// `0` = 3 kHz, `1` = 6 kHz.
    pub high_freq: u8,
    /// `0x34..=0x4C` (`-12..=+12 dB`, center `64`).
    pub high_gain: u8,
}

impl Default for EqState {
    fn default() -> Self {
        Self {
            low_freq: 0,
            low_gain: 64,
            high_freq: 0,
            high_gain: 64,
        }
    }
}

/// Active Insertion Effect (EFX) state (`40 03 00..1F`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfxState {
    /// EFX Type MSB (`40 03 00` byte 0, `0x00` = Thru).
    pub type_msb: u8,
    /// EFX Type LSB (`40 03 00` byte 1, `0x00` = Thru).
    pub type_lsb: u8,
    /// 20 EFX parameter slots (`params[0]` = Param 1 at `40 03 03` .. `params[19]` = Param 20 at `40 03 16`).
    pub params: [u8; 20],
    /// EFX Send Level to Reverb (`40 03 17`, default `40` / `0x28`).
    pub send_to_reverb: u8,
    /// EFX Send Level to Chorus (`40 03 18`, default `0`).
    pub send_to_chorus: u8,
    /// EFX Send Level to Delay (`40 03 19`, default `0`).
    pub send_to_delay: u8,
    /// EFX Control Source 1 (`40 03 1B`, default `0` = Off).
    pub control_source_1: u8,
    /// EFX Control Depth 1 (`40 03 1C`, `-100..=+100%`, center `64`).
    pub control_depth_1: u8,
    /// EFX Control Source 2 (`40 03 1D`, default `0` = Off).
    pub control_source_2: u8,
    /// EFX Control Depth 2 (`40 03 1E`, `-100..=+100%`, center `64`).
    pub control_depth_2: u8,
    /// EFX Send EQ Switch (`40 03 1F`, default `true` = ON).
    pub send_eq_switch: bool,
}

impl Default for EfxState {
    fn default() -> Self {
        Self {
            type_msb: 0x00,
            type_lsb: 0x00,
            params: [0u8; 20],
            send_to_reverb: 40,
            send_to_chorus: 0,
            send_to_delay: 0,
            control_source_1: 0,
            control_depth_1: 64,
            control_source_2: 0,
            control_depth_2: 64,
            send_eq_switch: true,
        }
    }
}

/// Complete Roland SC-88Pro state snapshot (16 parts on Port A, ready for future Port B).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sc88ProState {
    /// Roland SysEx Device ID (`0x10` default, range `0x00..=0x1F`).
    pub device_id: u8,
    /// Logical MIDI output port (`0` = Port A, `1` = Port B for future 32-part mode).
    pub port: u8,
    /// Currently focused 0-indexed part (`0..=15`) for context encoder banks.
    pub selected_part: u8,
    /// 16 multi-timbral parts.
    pub parts: [PartState; 16],
    /// Global Reverb state.
    pub reverb: ReverbState,
    /// Global Chorus state.
    pub chorus: ChorusState,
    /// Global Delay state.
    pub delay: DelayState,
    /// Global 2-band Equalizer state.
    pub eq: EqState,
    /// Insertion Effect (EFX) state.
    pub efx: EfxState,
}

impl Default for Sc88ProState {
    fn default() -> Self {
        Self {
            device_id: DEFAULT_DEVICE_ID,
            port: 0,
            selected_part: 0,
            parts: std::array::from_fn(|i| PartState::default_for_part(i as u8)),
            reverb: ReverbState::default(),
            chorus: ChorusState::default(),
            delay: DelayState::default(),
            eq: EqState::default(),
            efx: EfxState::default(),
        }
    }
}
