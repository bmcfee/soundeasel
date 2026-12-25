//! Global Roland SC-88Pro system & effect states (Master Tune/Vol/Key/Pan, Patch Name, Reverb, Chorus, Delay, 2-Band EQ, EFX).

use serde::{Deserialize, Serialize};

fn default_master_volume() -> u8 {
    127
}

fn default_center_64() -> u8 {
    64
}

/// Global GS Patch Common parameters (`40 00 00..06`) & LCD Patch Name (`40 01 00`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemState {
    /// Master Tune in 0.1-cent tenths (`-1000..=+1000`, default `0` = `440.0 Hz`, `40 00 00..03`).
    #[serde(default)]
    pub master_tune_tenths: i16,
    /// Master Volume (`40 00 04`, `0..=127`, default `127`).
    #[serde(default = "default_master_volume")]
    pub master_volume: u8,
    /// Master Key-Shift (`40 00 05`, `0x28..=0x58` -> `-24..=+24` st, default `64`).
    #[serde(default = "default_center_64")]
    pub master_key_shift: u8,
    /// Master Pan (`40 00 06`, `1..=127`, center `64`).
    #[serde(default = "default_center_64")]
    pub master_pan: u8,
    /// GS Patch Name (`40 01 00..0F`, up to 16 printable ASCII chars).
    #[serde(default)]
    pub patch_name: String,
    /// Opt-in preference: automatically write recalled Scene name to `40 01 00`.
    #[serde(default)]
    pub sync_scene_name_to_lcd: bool,
    /// Per-part Voice Reserve (`40 01 10..1F`, Parts 1..=16, sum invariant `<= 64`).
    #[serde(default)]
    pub voice_reserve: [u8; 16],
}

impl Default for SystemState {
    fn default() -> Self {
        Self {
            master_tune_tenths: 0,
            master_volume: 127,
            master_key_shift: 64,
            master_pan: 64,
            patch_name: String::new(),
            sync_scene_name_to_lcd: false,
            voice_reserve: [0; 16],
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
