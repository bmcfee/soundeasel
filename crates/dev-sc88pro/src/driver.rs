//! [`SynthDevice`] implementation for the Roland SC-88Pro.

use midi_host_core::{OutboundQueue, SyncScope, SynthDevice};
use serde::{Deserialize, Serialize};

use crate::data::{catalog, ToneMap};
use crate::protocol::{
    encode_bank_and_program, encode_cc, encode_gs_dt1, encode_gs_reset, part_ctrl_addr_mid,
    part_ext_addr_mid, part_patch_addr_mid,
};
use crate::state::Sc88ProState;

/// Typed parameter identifiers for the Roland SC-88Pro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Sc88ProParamId {
    // Per-part parameters (part: 0..=15)
    PartRxChannel(u8),
    PartLevel(u8),
    PartPan(u8),
    PartReverbSend(u8),
    PartChorusSend(u8),
    PartDelaySend(u8),
    PartKeyShift(u8),
    PartPitchBendRange(u8),
    PartFineTune(u8),
    PartPortamentoOn(u8),
    PartPortamentoTime(u8),
    PartVibratoRate(u8),
    PartVibratoDepth(u8),
    PartCutoff(u8),
    PartResonance(u8),
    PartAttack(u8),
    PartDecay(u8),
    PartRelease(u8),
    PartVibratoDelay(u8),
    PartRhythmMap(u8),
    PartEqEnabled(u8),
    PartOutputAssign(u8),
    PartEfxEnabled(u8),

    // Global Reverb (40 01 30..37)
    ReverbMacro,
    ReverbCharacter,
    ReverbPreLpf,
    ReverbLevel,
    ReverbTime,
    ReverbDelayFeedback,
    ReverbPredelayTime,

    // Global Chorus (40 01 38..40)
    ChorusMacro,
    ChorusPreLpf,
    ChorusLevel,
    ChorusFeedback,
    ChorusDelay,
    ChorusRate,
    ChorusDepth,
    ChorusSendToReverb,
    ChorusSendToDelay,

    // Global Delay (40 01 50..5A)
    DelayMacro,
    DelayPreLpf,
    DelayTimeCenter,
    DelayTimeRatioLeft,
    DelayTimeRatioRight,
    DelayLevelCenter,
    DelayLevelLeft,
    DelayLevelRight,
    DelayLevel,
    DelayFeedback,
    DelaySendToReverb,

    // Global 2-band EQ (40 02 00..03)
    EqLowFreq,
    EqLowGain,
    EqHighFreq,
    EqHighGain,

    // Insertion Effect (40 03 03..1F)
    /// 1-indexed EFX parameter slot (`1..=20`, address `40 03 03..=16`).
    EfxParam(u8),
    EfxSendToReverb,
    EfxSendToChorus,
    EfxSendToDelay,
    EfxControlSource1,
    EfxControlDepth1,
    EfxControlSource2,
    EfxControlDepth2,
    EfxSendEqSwitch,
}

/// High-level edit commands for the Roland SC-88Pro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sc88ProCmd {
    /// Emit GS Reset (`F0 41 <dev> 42 12 40 00 7F 00 41 F7`) and reset state to defaults.
    GsReset,
    /// Select a tone on `part` (`0..=15`) using CC#0 (MSB), CC#32 (LSB), and Program Change.
    SelectTone {
        part: u8,
        map: ToneMap,
        bank_msb: u8,
        program: u8,
    },
    /// Select a drum set on `part` (`0..=15`) using CC#0=0, CC#32 (LSB), and Program Change.
    SelectDrumSet {
        part: u8,
        map: ToneMap,
        program: u8,
    },
    /// Toggle Insertion Effect routing for `part` (`40 4x 22`).
    SetPartEfxEnabled {
        part: u8,
        enabled: bool,
    },
    /// Select the active Insertion Effect type (`40 03 00 [msb, lsb]`) and
    /// initialize `state.efx.params` to that algorithm's manual defaults.
    SetEfxType {
        type_msb: u8,
        type_lsb: u8,
    },
    /// Write a single EFX parameter slot (`param_index` in `1..=20` -> `40 03 (param_index + 2)`).
    SetEfxParam {
        param_index: u8,
        value: u8,
    },
    /// Write any raw 7-bit parameter value by [`Sc88ProParamId`].
    SetParamRaw {
        id: Sc88ProParamId,
        value: u8,
    },
    /// Change the focused part (`0..=15`) for UI context encoder banks.
    SelectPart {
        part: u8,
    },
    /// Change the Roland SysEx Device ID (`0x00..=0x1F`, factory default `0x10` = "17").
    SetDeviceId {
        device_id: u8,
    },
    /// Toggle host-side Mixer Mute for `part` (adjusts hardware effective level).
    SetPartMute {
        part: u8,
        muted: bool,
    },
    /// Toggle host-side Mixer Solo for `part` (adjusts hardware effective levels).
    SetPartSolo {
        part: u8,
        soloed: bool,
    },
}

/// Roland SC-88Pro [`SynthDevice`] driver.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sc88Pro;

impl Sc88Pro {
    /// Creates a new [`Sc88Pro`] driver instance.
    #[inline]
    pub const fn new() -> Self {
        Self
    }

    /// Pre-loads the embedded SC-88Pro JSON catalog (`OnceLock`) off the audio thread.
    pub fn warm_catalog() {
        let _ = catalog();
    }

    /// Computes the effective hardware Part Level (`0` when muted or silenced by another part's solo).
    #[inline]
    pub fn effective_part_level(state: &Sc88ProState, part: u8) -> u8 {
        if part >= 16 {
            return 0;
        }
        let any_solo = state.parts.iter().any(|p| p.soloed);
        let p = &state.parts[usize::from(part)];
        if p.muted || (any_solo && !p.soloed) {
            0
        } else {
            p.level
        }
    }

    /// Returns the valid `(min, max)` 7-bit MIDI byte range for `id` in `state`.
    pub fn param_bounds(state: &Sc88ProState, id: &Sc88ProParamId) -> Option<(u8, u8)> {
        use Sc88ProParamId::*;
        let bounds = match *id {
            PartRxChannel(p) if p < 16 => (0, 16),
            PartLevel(p) | PartPan(p) | PartReverbSend(p) | PartChorusSend(p)
            | PartDelaySend(p) | PartFineTune(p) | PartPortamentoTime(p)
            | PartVibratoRate(p) | PartVibratoDepth(p) | PartCutoff(p) | PartResonance(p)
            | PartAttack(p) | PartDecay(p) | PartRelease(p) | PartVibratoDelay(p)
                if p < 16 =>
            {
                (0, 127)
            }
            PartKeyShift(p) if p < 16 => (0x28, 0x58),
            PartPitchBendRange(p) if p < 16 => (0x40, 0x58),
            PartPortamentoOn(p) | PartEqEnabled(p) | PartEfxEnabled(p) if p < 16 => (0, 1),
            PartRhythmMap(p) if p < 16 => (0, 2),
            PartOutputAssign(p) if p < 16 => (0, 3),

            ReverbMacro | ReverbCharacter | ReverbPreLpf => (0, 7),
            ReverbLevel | ReverbTime | ReverbDelayFeedback | ReverbPredelayTime => (0, 127),

            ChorusMacro | ChorusPreLpf => (0, 7),
            ChorusLevel | ChorusFeedback | ChorusDelay | ChorusRate | ChorusDepth
            | ChorusSendToReverb | ChorusSendToDelay => (0, 127),

            DelayMacro => (0, 9),
            DelayPreLpf => (0, 7),
            DelayTimeCenter => (0x01, 0x73),
            DelayTimeRatioLeft | DelayTimeRatioRight => (0x01, 0x78),
            DelayLevelCenter | DelayLevelLeft | DelayLevelRight | DelayLevel | DelayFeedback
            | DelaySendToReverb => (0, 127),

            EqLowFreq | EqHighFreq => (0, 1),
            EqLowGain | EqHighGain => (0x34, 0x4C),

            EfxParam(slot) if (1..=20).contains(&slot) => {
                let algo = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)?;
                let param = algo.parameters.iter().find(|p| p.param_index == slot)?;
                return Some((param.min, param.max));
            }
            EfxSendToReverb | EfxSendToChorus | EfxSendToDelay | EfxControlDepth1
            | EfxControlDepth2 => (0, 127),
            EfxControlSource1 | EfxControlSource2 => (0, 97),
            EfxSendEqSwitch => (0, 1),

            _ => return None,
        };
        Some(bounds)
    }

    /// Reads the raw 7-bit MIDI byte value of `id` from `state`.
    pub fn get_param_raw(state: &Sc88ProState, id: &Sc88ProParamId) -> Option<u8> {
        use Sc88ProParamId::*;
        let val = match *id {
            PartRxChannel(p) => state.parts.get(usize::from(p))?.midi_channel,
            PartLevel(p) => state.parts.get(usize::from(p))?.level,
            PartPan(p) => state.parts.get(usize::from(p))?.pan,
            PartReverbSend(p) => state.parts.get(usize::from(p))?.reverb_send,
            PartChorusSend(p) => state.parts.get(usize::from(p))?.chorus_send,
            PartDelaySend(p) => state.parts.get(usize::from(p))?.delay_send,
            PartKeyShift(p) => state.parts.get(usize::from(p))?.key_shift,
            PartPitchBendRange(p) => state.parts.get(usize::from(p))?.pitch_bend_range,
            PartFineTune(p) => state.parts.get(usize::from(p))?.fine_tune,
            PartPortamentoOn(p) => u8::from(state.parts.get(usize::from(p))?.portamento_on),
            PartPortamentoTime(p) => state.parts.get(usize::from(p))?.portamento_time,
            PartVibratoRate(p) => state.parts.get(usize::from(p))?.vibrato_rate,
            PartVibratoDepth(p) => state.parts.get(usize::from(p))?.vibrato_depth,
            PartCutoff(p) => state.parts.get(usize::from(p))?.cutoff,
            PartResonance(p) => state.parts.get(usize::from(p))?.resonance,
            PartAttack(p) => state.parts.get(usize::from(p))?.attack,
            PartDecay(p) => state.parts.get(usize::from(p))?.decay,
            PartRelease(p) => state.parts.get(usize::from(p))?.release,
            PartVibratoDelay(p) => state.parts.get(usize::from(p))?.vibrato_delay,
            PartRhythmMap(p) => state.parts.get(usize::from(p))?.rhythm_map,
            PartEqEnabled(p) => u8::from(state.parts.get(usize::from(p))?.eq_enabled),
            PartOutputAssign(p) => state.parts.get(usize::from(p))?.output_assign,
            PartEfxEnabled(p) => u8::from(state.parts.get(usize::from(p))?.efx_enabled),

            ReverbMacro => state.reverb.r#macro,
            ReverbCharacter => state.reverb.character,
            ReverbPreLpf => state.reverb.pre_lpf,
            ReverbLevel => state.reverb.level,
            ReverbTime => state.reverb.time,
            ReverbDelayFeedback => state.reverb.delay_feedback,
            ReverbPredelayTime => state.reverb.predelay_time,

            ChorusMacro => state.chorus.r#macro,
            ChorusPreLpf => state.chorus.pre_lpf,
            ChorusLevel => state.chorus.level,
            ChorusFeedback => state.chorus.feedback,
            ChorusDelay => state.chorus.delay,
            ChorusRate => state.chorus.rate,
            ChorusDepth => state.chorus.depth,
            ChorusSendToReverb => state.chorus.send_to_reverb,
            ChorusSendToDelay => state.chorus.send_to_delay,

            DelayMacro => state.delay.r#macro,
            DelayPreLpf => state.delay.pre_lpf,
            DelayTimeCenter => state.delay.time_center,
            DelayTimeRatioLeft => state.delay.time_ratio_left,
            DelayTimeRatioRight => state.delay.time_ratio_right,
            DelayLevelCenter => state.delay.level_center,
            DelayLevelLeft => state.delay.level_left,
            DelayLevelRight => state.delay.level_right,
            DelayLevel => state.delay.level,
            DelayFeedback => state.delay.feedback,
            DelaySendToReverb => state.delay.send_to_reverb,

            EqLowFreq => state.eq.low_freq,
            EqLowGain => state.eq.low_gain,
            EqHighFreq => state.eq.high_freq,
            EqHighGain => state.eq.high_gain,

            EfxParam(slot) if (1..=20).contains(&slot) => state.efx.params[usize::from(slot - 1)],
            EfxParam(_) => return None,
            EfxSendToReverb => state.efx.send_to_reverb,
            EfxSendToChorus => state.efx.send_to_chorus,
            EfxSendToDelay => state.efx.send_to_delay,
            EfxControlSource1 => state.efx.control_source_1,
            EfxControlDepth1 => state.efx.control_depth_1,
            EfxControlSource2 => state.efx.control_source_2,
            EfxControlDepth2 => state.efx.control_depth_2,
            EfxSendEqSwitch => u8::from(state.efx.send_eq_switch),
        };
        Some(val)
    }

    /// Maps a [`Sc88ProParamId`] to its 3-byte Roland GS SysEx parameter address.
    pub fn param_gs_address(id: &Sc88ProParamId) -> Option<[u8; 3]> {
        use Sc88ProParamId::*;
        let addr = match *id {
            PartRxChannel(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x02],
            PartLevel(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x19],
            PartPan(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x1C],
            PartReverbSend(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x22],
            PartChorusSend(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x21],
            PartDelaySend(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x2C],
            PartKeyShift(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x16],
            PartPitchBendRange(p) if p < 16 => [0x40, part_ctrl_addr_mid(p), 0x10],
            PartFineTune(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x2A],
            PartVibratoRate(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x30],
            PartVibratoDepth(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x31],
            PartCutoff(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x32],
            PartResonance(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x33],
            PartAttack(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x34],
            PartDecay(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x35],
            PartRelease(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x36],
            PartVibratoDelay(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x37],
            PartRhythmMap(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x15],
            PartEqEnabled(p) if p < 16 => [0x40, part_ext_addr_mid(p), 0x20],
            PartOutputAssign(p) if p < 16 => [0x40, part_ext_addr_mid(p), 0x21],
            PartEfxEnabled(p) if p < 16 => [0x40, part_ext_addr_mid(p), 0x22],

            ReverbMacro => [0x40, 0x01, 0x30],
            ReverbCharacter => [0x40, 0x01, 0x31],
            ReverbPreLpf => [0x40, 0x01, 0x32],
            ReverbLevel => [0x40, 0x01, 0x33],
            ReverbTime => [0x40, 0x01, 0x34],
            ReverbDelayFeedback => [0x40, 0x01, 0x35],
            ReverbPredelayTime => [0x40, 0x01, 0x37],

            ChorusMacro => [0x40, 0x01, 0x38],
            ChorusPreLpf => [0x40, 0x01, 0x39],
            ChorusLevel => [0x40, 0x01, 0x3A],
            ChorusFeedback => [0x40, 0x01, 0x3B],
            ChorusDelay => [0x40, 0x01, 0x3C],
            ChorusRate => [0x40, 0x01, 0x3D],
            ChorusDepth => [0x40, 0x01, 0x3E],
            ChorusSendToReverb => [0x40, 0x01, 0x3F],
            ChorusSendToDelay => [0x40, 0x01, 0x40],

            DelayMacro => [0x40, 0x01, 0x50],
            DelayPreLpf => [0x40, 0x01, 0x51],
            DelayTimeCenter => [0x40, 0x01, 0x52],
            DelayTimeRatioLeft => [0x40, 0x01, 0x53],
            DelayTimeRatioRight => [0x40, 0x01, 0x54],
            DelayLevelCenter => [0x40, 0x01, 0x55],
            DelayLevelLeft => [0x40, 0x01, 0x56],
            DelayLevelRight => [0x40, 0x01, 0x57],
            DelayLevel => [0x40, 0x01, 0x58],
            DelayFeedback => [0x40, 0x01, 0x59],
            DelaySendToReverb => [0x40, 0x01, 0x5A],

            EqLowFreq => [0x40, 0x02, 0x00],
            EqLowGain => [0x40, 0x02, 0x01],
            EqHighFreq => [0x40, 0x02, 0x02],
            EqHighGain => [0x40, 0x02, 0x03],

            EfxParam(slot) if (1..=20).contains(&slot) => [0x40, 0x03, slot + 2],
            EfxSendToReverb => [0x40, 0x03, 0x17],
            EfxSendToChorus => [0x40, 0x03, 0x18],
            EfxSendToDelay => [0x40, 0x03, 0x19],
            EfxControlSource1 => [0x40, 0x03, 0x1B],
            EfxControlDepth1 => [0x40, 0x03, 0x1C],
            EfxControlSource2 => [0x40, 0x03, 0x1D],
            EfxControlDepth2 => [0x40, 0x03, 0x1E],
            EfxSendEqSwitch => [0x40, 0x03, 0x1F],

            _ => return None,
        };
        Some(addr)
    }

    fn set_param_raw_internal(
        state: &mut Sc88ProState,
        id: Sc88ProParamId,
        raw: u8,
        out: &mut OutboundQueue,
    ) {
        let Some((min_v, max_v)) = Self::param_bounds(state, &id) else {
            return;
        };
        let clamped = raw.clamp(min_v, max_v);

        use Sc88ProParamId::*;
        match id {
            PartRxChannel(p) => state.parts[usize::from(p)].midi_channel = clamped,
            PartLevel(p) => {
                let prev_eff = Self::effective_part_level(state, p);
                state.parts[usize::from(p)].level = clamped;
                let eff = Self::effective_part_level(state, p);
                if eff != prev_eff {
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        [0x40, part_patch_addr_mid(p), 0x19],
                        &[eff],
                        true,
                    ));
                }
                return;
            }
            PartPan(p) => state.parts[usize::from(p)].pan = clamped,
            PartReverbSend(p) => state.parts[usize::from(p)].reverb_send = clamped,
            PartChorusSend(p) => state.parts[usize::from(p)].chorus_send = clamped,
            PartDelaySend(p) => state.parts[usize::from(p)].delay_send = clamped,
            PartKeyShift(p) => state.parts[usize::from(p)].key_shift = clamped,
            PartPitchBendRange(p) => state.parts[usize::from(p)].pitch_bend_range = clamped,
            PartFineTune(p) => {
                state.parts[usize::from(p)].fine_tune = clamped;
                out.push(encode_gs_dt1(
                    state.port,
                    state.device_id,
                    [0x40, part_patch_addr_mid(p), 0x2A],
                    &[clamped, 0x00],
                    true,
                ));
                return;
            }
            PartPortamentoOn(p) => {
                let on = clamped != 0;
                state.parts[usize::from(p)].portamento_on = on;
                let ch = state.parts[usize::from(p)].midi_channel;
                if ch < 16 {
                    out.push(encode_cc(state.port, ch, 65, if on { 127 } else { 0 }));
                }
                return;
            }
            PartPortamentoTime(p) => {
                state.parts[usize::from(p)].portamento_time = clamped;
                let ch = state.parts[usize::from(p)].midi_channel;
                if ch < 16 {
                    out.push(encode_cc(state.port, ch, 5, clamped));
                }
                return;
            }
            PartVibratoRate(p) => state.parts[usize::from(p)].vibrato_rate = clamped,
            PartVibratoDepth(p) => state.parts[usize::from(p)].vibrato_depth = clamped,
            PartCutoff(p) => state.parts[usize::from(p)].cutoff = clamped,
            PartResonance(p) => state.parts[usize::from(p)].resonance = clamped,
            PartAttack(p) => state.parts[usize::from(p)].attack = clamped,
            PartDecay(p) => state.parts[usize::from(p)].decay = clamped,
            PartRelease(p) => state.parts[usize::from(p)].release = clamped,
            PartVibratoDelay(p) => state.parts[usize::from(p)].vibrato_delay = clamped,
            PartRhythmMap(p) => state.parts[usize::from(p)].rhythm_map = clamped,
            PartEqEnabled(p) => state.parts[usize::from(p)].eq_enabled = clamped != 0,
            PartOutputAssign(p) => state.parts[usize::from(p)].output_assign = clamped,
            PartEfxEnabled(p) => state.parts[usize::from(p)].efx_enabled = clamped != 0,

            ReverbMacro => state.reverb.r#macro = clamped,
            ReverbCharacter => state.reverb.character = clamped,
            ReverbPreLpf => state.reverb.pre_lpf = clamped,
            ReverbLevel => state.reverb.level = clamped,
            ReverbTime => state.reverb.time = clamped,
            ReverbDelayFeedback => state.reverb.delay_feedback = clamped,
            ReverbPredelayTime => state.reverb.predelay_time = clamped,

            ChorusMacro => state.chorus.r#macro = clamped,
            ChorusPreLpf => state.chorus.pre_lpf = clamped,
            ChorusLevel => state.chorus.level = clamped,
            ChorusFeedback => state.chorus.feedback = clamped,
            ChorusDelay => state.chorus.delay = clamped,
            ChorusRate => state.chorus.rate = clamped,
            ChorusDepth => state.chorus.depth = clamped,
            ChorusSendToReverb => state.chorus.send_to_reverb = clamped,
            ChorusSendToDelay => state.chorus.send_to_delay = clamped,

            DelayMacro => state.delay.r#macro = clamped,
            DelayPreLpf => state.delay.pre_lpf = clamped,
            DelayTimeCenter => state.delay.time_center = clamped,
            DelayTimeRatioLeft => state.delay.time_ratio_left = clamped,
            DelayTimeRatioRight => state.delay.time_ratio_right = clamped,
            DelayLevelCenter => state.delay.level_center = clamped,
            DelayLevelLeft => state.delay.level_left = clamped,
            DelayLevelRight => state.delay.level_right = clamped,
            DelayLevel => state.delay.level = clamped,
            DelayFeedback => state.delay.feedback = clamped,
            DelaySendToReverb => state.delay.send_to_reverb = clamped,

            EqLowFreq => state.eq.low_freq = clamped,
            EqLowGain => state.eq.low_gain = clamped,
            EqHighFreq => state.eq.high_freq = clamped,
            EqHighGain => state.eq.high_gain = clamped,

            EfxParam(slot) => state.efx.params[usize::from(slot - 1)] = clamped,
            EfxSendToReverb => state.efx.send_to_reverb = clamped,
            EfxSendToChorus => state.efx.send_to_chorus = clamped,
            EfxSendToDelay => state.efx.send_to_delay = clamped,
            EfxControlSource1 => state.efx.control_source_1 = clamped,
            EfxControlDepth1 => state.efx.control_depth_1 = clamped,
            EfxControlSource2 => state.efx.control_source_2 = clamped,
            EfxControlDepth2 => state.efx.control_depth_2 = clamped,
            EfxSendEqSwitch => state.efx.send_eq_switch = clamped != 0,
        }

        if let Some(addr) = Self::param_gs_address(&id) {
            // Mode/macro switches act as ordering barriers so subsequent parameter writes
            // never coalesce ahead of them.
            let is_barrier = matches!(
                id,
                PartRhythmMap(_) | ReverbMacro | ChorusMacro | DelayMacro
            );
            out.push(encode_gs_dt1(
                state.port,
                state.device_id,
                addr,
                &[clamped],
                !is_barrier,
            ));
        }
    }

    fn emit_dt1_if_diff(
        state: &Sc88ProState,
        addr: [u8; 3],
        val: u8,
        default_val: u8,
        out: &mut OutboundQueue,
    ) {
        if val != default_val {
            out.push(encode_gs_dt1(state.port, state.device_id, addr, &[val], true));
        }
    }

    fn emit_dt1_always(
        state: &Sc88ProState,
        addr: [u8; 3],
        val: u8,
        coalesce: bool,
        out: &mut OutboundQueue,
    ) {
        out.push(encode_gs_dt1(
            state.port,
            state.device_id,
            addr,
            &[val],
            coalesce,
        ));
    }
    fn emit_part_diff(
        from: &Sc88ProState,
        to: &Sc88ProState,
        part_idx: u8,
        force_tone: bool,
        force_efx_toggle: bool,
        out: &mut OutboundQueue,
    ) {
        let p = &to.parts[usize::from(part_idx)];
        let fp = &from.parts[usize::from(part_idx)];
        let mid = part_patch_addr_mid(part_idx);
        let ctrl = part_ctrl_addr_mid(part_idx);
        let ext = part_ext_addr_mid(part_idx);

        Self::emit_dt1_if_diff(to, [0x40, mid, 0x02], p.midi_channel, fp.midi_channel, out);
        let rhythm_changed = p.rhythm_map != fp.rhythm_map;
        if rhythm_changed {
            Self::emit_dt1_always(to, [0x40, mid, 0x15], p.rhythm_map, false, out);
        }

        // Use GS DT1 Tone Map (40 4x 00) + 2-byte Tone Number (40 1x 00) so tone selection:
        // - stays strictly ordered after GS Reset, Rx Channel, and Rhythm Map SysEx
        // - works for OFF / co-channel layered parts without clobbering other parts
        // - is preserved inside exported .syx and .mid dumps
        if force_tone
            || rhythm_changed
            || p.map != fp.map
            || p.bank_msb != fp.bank_msb
            || p.program != fp.program
        {
            if force_tone || p.map != fp.map {
                Self::emit_dt1_always(to, [0x40, ext, 0x00], p.map.bank_lsb(), true, out);
            }
            out.push(encode_gs_dt1(
                to.port,
                to.device_id,
                [0x40, mid, 0x00],
                &[p.bank_msb, p.program],
                true,
            ));
        }

        Self::emit_dt1_if_diff(to, [0x40, mid, 0x16], p.key_shift, fp.key_shift, out);
        Self::emit_dt1_if_diff(
            to,
            [0x40, ctrl, 0x10],
            p.pitch_bend_range,
            fp.pitch_bend_range,
            out,
        );
        if p.fine_tune != fp.fine_tune {
            out.push(encode_gs_dt1(
                to.port,
                to.device_id,
                [0x40, mid, 0x2A],
                &[p.fine_tune, 0x00],
                true,
            ));
        }
        if p.midi_channel < 16 {
            let ch_changed = p.midi_channel != fp.midi_channel;
            if p.portamento_on != fp.portamento_on || (ch_changed && p.portamento_on) {
                out.push_ordered(encode_cc(
                    to.port,
                    p.midi_channel,
                    65,
                    if p.portamento_on { 127 } else { 0 },
                ));
            }
            if p.portamento_time != fp.portamento_time || (ch_changed && p.portamento_time > 0) {
                out.push_ordered(encode_cc(to.port, p.midi_channel, 5, p.portamento_time));
            }
        }
        let to_eff_level = Self::effective_part_level(to, part_idx);
        let from_eff_level = Self::effective_part_level(from, part_idx);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x19], to_eff_level, from_eff_level, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x1C], p.pan, fp.pan, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x21], p.chorus_send, fp.chorus_send, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x22], p.reverb_send, fp.reverb_send, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x2C], p.delay_send, fp.delay_send, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x30], p.vibrato_rate, fp.vibrato_rate, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x31], p.vibrato_depth, fp.vibrato_depth, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x32], p.cutoff, fp.cutoff, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x33], p.resonance, fp.resonance, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x34], p.attack, fp.attack, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x35], p.decay, fp.decay, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x36], p.release, fp.release, out);
        Self::emit_dt1_if_diff(to, [0x40, mid, 0x37], p.vibrato_delay, fp.vibrato_delay, out);
        Self::emit_dt1_if_diff(
            to,
            [0x40, ext, 0x20],
            u8::from(p.eq_enabled),
            u8::from(fp.eq_enabled),
            out,
        );
        Self::emit_dt1_if_diff(to, [0x40, ext, 0x21], p.output_assign, fp.output_assign, out);
        if force_efx_toggle || p.efx_enabled != fp.efx_enabled {
            Self::emit_dt1_always(to, [0x40, ext, 0x22], u8::from(p.efx_enabled), true, out);
        }
    }
}

impl SynthDevice for Sc88Pro {
    type State = Sc88ProState;
    type ParamId = Sc88ProParamId;
    type EditCmd = Sc88ProCmd;

    fn name(&self) -> &'static str {
        "Roland SC-88Pro"
    }

    fn clap_id(&self) -> &'static str {
        "com.soundeasel.sc88pro"
    }

    fn vendor(&self) -> &'static str {
        "SoundEasel"
    }

    fn default_sysex_cooldown_ms(&self) -> u32 {
        30
    }

    fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue) {
        match cmd {
            Sc88ProCmd::GsReset => {
                self.reset_state(state);
                self.reset_messages(state, out);
            }
            Sc88ProCmd::SelectTone {
                part,
                map,
                bank_msb,
                program,
            } => {
                if part >= 16 {
                    return;
                }
                let (ch, b_msb, b_lsb, prog) = {
                    let p = &mut state.parts[usize::from(part)];
                    p.map = map;
                    p.bank_msb = bank_msb & 0x7F;
                    p.program = program & 0x7F;
                    (p.midi_channel, p.bank_msb, p.map.bank_lsb(), p.program)
                };
                if ch < 16 {
                    encode_bank_and_program(state.port, ch, b_msb, b_lsb, prog, out);
                } else {
                    // Part Rx Channel is OFF (16): address the part via GS DT1 SysEx instead
                    // of masking channel 16 -> 0 (which would hijack MIDI Channel 1).
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        [0x40, part_ext_addr_mid(part), 0x00],
                        &[b_lsb],
                        true,
                    ));
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        [0x40, part_patch_addr_mid(part), 0x00],
                        &[b_msb, prog],
                        true,
                    ));
                }
            }
            Sc88ProCmd::SelectDrumSet { part, map, program } => {
                if part >= 16 {
                    return;
                }
                let (ch, b_lsb, prog) = {
                    let p = &mut state.parts[usize::from(part)];
                    p.map = map;
                    p.bank_msb = 0;
                    p.program = program & 0x7F;
                    (p.midi_channel, p.map.bank_lsb(), p.program)
                };
                if ch < 16 {
                    encode_bank_and_program(state.port, ch, 0, b_lsb, prog, out);
                } else {
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        [0x40, part_ext_addr_mid(part), 0x00],
                        &[b_lsb],
                        true,
                    ));
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        [0x40, part_patch_addr_mid(part), 0x00],
                        &[0, prog],
                        true,
                    ));
                }
            }
            Sc88ProCmd::SetPartEfxEnabled { part, enabled } => {
                Self::set_param_raw_internal(
                    state,
                    Sc88ProParamId::PartEfxEnabled(part),
                    u8::from(enabled),
                    out,
                );
            }
            Sc88ProCmd::SetEfxType { type_msb, type_lsb } => {
                let msb = type_msb & 0x7F;
                let lsb = type_lsb & 0x7F;
                state.efx.type_msb = msb;
                state.efx.type_lsb = lsb;
                state.efx.params = [0u8; 20];
                if let Some(algo) = catalog().find_efx_by_type(msb, lsb) {
                    for param in &algo.parameters {
                        if (1..=20).contains(&param.param_index) {
                            state.efx.params[usize::from(param.param_index - 1)] = param.default;
                        }
                    }
                }
                // Non-coalescing barrier so stale parameter writes from a previous algorithm
                // never execute after the new EFX type initializes hardware defaults.
                out.push(encode_gs_dt1(
                    state.port,
                    state.device_id,
                    [0x40, 0x03, 0x00],
                    &[msb, lsb],
                    false,
                ));
            }
            Sc88ProCmd::SetEfxParam { param_index, value } => {
                Self::set_param_raw_internal(state, Sc88ProParamId::EfxParam(param_index), value, out);
            }
            Sc88ProCmd::SetParamRaw { id, value } => {
                Self::set_param_raw_internal(state, id, value, out);
            }
            Sc88ProCmd::SelectPart { part } => {
                if part < 16 {
                    state.selected_part = part;
                }
            }
            Sc88ProCmd::SetDeviceId { device_id } => {
                state.device_id = device_id.min(0x1F);
            }
            Sc88ProCmd::SetPartMute { part, muted } => {
                if part >= 16 {
                    return;
                }
                let prev = Self::effective_part_level(state, part);
                state.parts[usize::from(part)].muted = muted;
                let next = Self::effective_part_level(state, part);
                if next != prev {
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        [0x40, part_patch_addr_mid(part), 0x19],
                        &[next],
                        true,
                    ));
                }
            }
            Sc88ProCmd::SetPartSolo { part, soloed } => {
                if part >= 16 {
                    return;
                }
                let prev_levels: [u8; 16] =
                    std::array::from_fn(|i| Self::effective_part_level(state, i as u8));
                state.parts[usize::from(part)].soloed = soloed;
                for i in 0u8..16u8 {
                    let next = Self::effective_part_level(state, i);
                    if next != prev_levels[usize::from(i)] {
                        out.push(encode_gs_dt1(
                            state.port,
                            state.device_id,
                            [0x40, part_patch_addr_mid(i), 0x19],
                            &[next],
                            true,
                        ));
                    }
                }
            }
        }
    }

    fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32> {
        let (min_v, max_v) = Self::param_bounds(state, id)?;
        let raw = Self::get_param_raw(state, id)?;
        if max_v <= min_v {
            return Some(0.0);
        }
        let span = f32::from(max_v - min_v);
        Some((f32::from(raw.saturating_sub(min_v)) / span).clamp(0.0, 1.0))
    }

    fn default_param_norm(&self, id: &Self::ParamId) -> Option<f32> {
        static DEFAULT_STATE: std::sync::OnceLock<Sc88ProState> = std::sync::OnceLock::new();
        let def = DEFAULT_STATE.get_or_init(Sc88ProState::default);
        self.get_param_norm(def, id)
    }

    fn is_param_dirty(&self, state: &Self::State, id: &Self::ParamId) -> bool {
        if let Sc88ProParamId::EfxParam(slot) = *id {
            if let Some(algo) =
                catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
            {
                if let Some(param) = algo.parameters.iter().find(|p| p.param_index == slot) {
                    return state.efx.params[usize::from(slot - 1)] != param.default;
                }
            }
            return false;
        }
        match (self.get_param_norm(state, id), self.default_param_norm(id)) {
            (Some(cur), Some(def)) => (cur - def).abs() > 1e-4,
            _ => false,
        }
    }

    fn set_param_norm(
        &self,
        state: &mut Self::State,
        id: &Self::ParamId,
        norm: f32,
        out: &mut OutboundQueue,
    ) {
        if !norm.is_finite() {
            return;
        }
        let Some((min_v, max_v)) = Self::param_bounds(state, id) else {
            return;
        };
        let clamped_norm = norm.clamp(0.0, 1.0);
        let mut raw = min_v + (clamped_norm * f32::from(max_v - min_v)).round() as u8;

        // Snap sparse discrete EFX toggles/enums (e.g. Rotary Speed 0x00 / 0x7F)
        // to valid manual byte values using a fixed stack buffer (zero RT heap allocation).
        if let Sc88ProParamId::EfxParam(slot) = *id {
            if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb) {
                if let Some(param) = algo.parameters.iter().find(|p| p.param_index == slot) {
                    if let Some(labels) = &param.enum_labels {
                        let mut valid = [0u8; 128];
                        let mut count = 0usize;
                        for k in labels.keys() {
                            if let Ok(v) = k.parse::<u8>() {
                                if count < valid.len() {
                                    valid[count] = v;
                                    count += 1;
                                }
                            }
                        }
                        if count > 0 && count < usize::from(max_v - min_v) + 1 {
                            valid[..count].sort_unstable();
                            let idx = ((clamped_norm * (count - 1) as f32).round() as usize)
                                .min(count - 1);
                            raw = valid[idx];
                        }
                    }
                }
            }
        }

        Self::set_param_raw_internal(state, *id, raw, out);
    }

    fn context_bank(&self, state: &Self::State, tab_id: u8) -> [Option<Self::ParamId>; 8] {
        use Sc88ProParamId::*;
        let p = state.selected_part.min(15);
        match tab_id {
            // Tab 0: Mixer (16 Parts) — active part mix & routing
            0 => [
                Some(PartLevel(p)),
                Some(PartPan(p)),
                Some(PartReverbSend(p)),
                Some(PartChorusSend(p)),
                Some(PartDelaySend(p)),
                Some(PartKeyShift(p)),
                Some(PartEqEnabled(p)),
                Some(PartEfxEnabled(p)),
            ],
            // Tab 1: Tone & Drum Browser — active part quick tone + mix controls
            1 => [
                Some(PartLevel(p)),
                Some(PartPan(p)),
                Some(PartCutoff(p)),
                Some(PartResonance(p)),
                Some(PartAttack(p)),
                Some(PartRelease(p)),
                Some(PartReverbSend(p)),
                Some(PartChorusSend(p)),
            ],
            // Tab 2: Part Synth — cutoff, resonance, attack, decay, release, reverb/chorus/delay sends
            2 => [
                Some(PartCutoff(p)),
                Some(PartResonance(p)),
                Some(PartAttack(p)),
                Some(PartDecay(p)),
                Some(PartRelease(p)),
                Some(PartReverbSend(p)),
                Some(PartChorusSend(p)),
                Some(PartDelaySend(p)),
            ],
            // Tab 3: Insertion Effect (EFX) — active algorithm's first 8 parameters
            3 => {
                let mut slots = [None; 8];
                if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
                {
                    for (slot, param) in slots.iter_mut().zip(algo.parameters.iter()) {
                        *slot = Some(EfxParam(param.param_index));
                    }
                }
                slots
            }
            // Tab 4: Global Reverb & Chorus
            4 => [
                Some(ReverbLevel),
                Some(ReverbTime),
                Some(ReverbPreLpf),
                Some(ReverbPredelayTime),
                Some(ChorusLevel),
                Some(ChorusRate),
                Some(ChorusDepth),
                Some(ChorusFeedback),
            ],
            // Tab 5: Global Delay & 2-band EQ
            5 => [
                Some(DelayLevel),
                Some(DelayTimeCenter),
                Some(DelayFeedback),
                Some(DelaySendToReverb),
                Some(EqLowFreq),
                Some(EqLowGain),
                Some(EqHighFreq),
                Some(EqHighGain),
            ],
            _ => [None; 8],
        }
    }

    fn reset_messages(&self, state: &Self::State, out: &mut OutboundQueue) {
        // Roland GS spec recommends >= 50 ms recovery after GS Reset before subsequent SysEx
        out.push_sysex_with_min_cooldown(encode_gs_reset(state.port, state.device_id), 50);
    }

    fn active_part_channel(&self, state: &Self::State) -> Option<u8> {
        let ch = state.parts[usize::from(state.selected_part.min(15))].midi_channel;
        (ch < 16).then_some(ch)
    }

    fn output_port(&self, state: &Self::State) -> u8 {
        state.port
    }

    fn stem_gate_masks(&self, state: &Self::State) -> ([bool; 16], [bool; 16]) {
        let mut has_part = [false; 16];
        let mut any_unmuted = [false; 16];
        let mut soloed = [false; 16];
        for p in &state.parts {
            if p.midi_channel < 16 {
                let ch = usize::from(p.midi_channel);
                has_part[ch] = true;
                if !p.muted {
                    any_unmuted[ch] = true;
                }
                if p.soloed {
                    soloed[ch] = true;
                }
            }
        }
        let muted = std::array::from_fn(|ch| has_part[ch] && !any_unmuted[ch]);
        (muted, soloed)
    }

    fn reset_state(&self, state: &mut Self::State) {
        let device_id = state.device_id;
        let port = state.port;
        *state = Sc88ProState {
            device_id,
            port,
            ..Sc88ProState::default()
        };
    }

    fn sanitize_state(&self, state: &mut Self::State) {
        state.device_id = state.device_id.min(0x1F);
        state.port = state.port.min(1);
        state.selected_part = state.selected_part.min(15);

        for p in &mut state.parts {
            p.midi_channel = p.midi_channel.min(16);
            p.bank_msb &= 0x7F;
            p.program &= 0x7F;
            p.level &= 0x7F;
            p.pan &= 0x7F;
            p.reverb_send &= 0x7F;
            p.chorus_send &= 0x7F;
            p.delay_send &= 0x7F;
            p.key_shift = p.key_shift.clamp(0x28, 0x58);
            p.vibrato_rate &= 0x7F;
            p.vibrato_depth &= 0x7F;
            p.cutoff &= 0x7F;
            p.resonance &= 0x7F;
            p.attack &= 0x7F;
            p.decay &= 0x7F;
            p.release &= 0x7F;
            p.vibrato_delay &= 0x7F;
            p.rhythm_map = p.rhythm_map.min(2);
            p.output_assign = p.output_assign.min(3);
            p.pitch_bend_range = p.pitch_bend_range.clamp(0x40, 0x58);
            p.fine_tune &= 0x7F;
            p.portamento_time &= 0x7F;
        }

        state.reverb.r#macro = state.reverb.r#macro.min(7);
        state.reverb.character = state.reverb.character.min(7);
        state.reverb.pre_lpf = state.reverb.pre_lpf.min(7);
        state.reverb.level &= 0x7F;
        state.reverb.time &= 0x7F;
        state.reverb.delay_feedback &= 0x7F;
        state.reverb.predelay_time &= 0x7F;

        state.chorus.r#macro = state.chorus.r#macro.min(7);
        state.chorus.pre_lpf = state.chorus.pre_lpf.min(7);
        state.chorus.level &= 0x7F;
        state.chorus.feedback &= 0x7F;
        state.chorus.delay &= 0x7F;
        state.chorus.rate &= 0x7F;
        state.chorus.depth &= 0x7F;
        state.chorus.send_to_reverb &= 0x7F;
        state.chorus.send_to_delay &= 0x7F;

        state.delay.r#macro = state.delay.r#macro.min(9);
        state.delay.pre_lpf = state.delay.pre_lpf.min(7);
        state.delay.time_center = state.delay.time_center.clamp(0x01, 0x73);
        state.delay.time_ratio_left = state.delay.time_ratio_left.clamp(0x01, 0x78);
        state.delay.time_ratio_right = state.delay.time_ratio_right.clamp(0x01, 0x78);
        state.delay.level_center &= 0x7F;
        state.delay.level_left &= 0x7F;
        state.delay.level_right &= 0x7F;
        state.delay.level &= 0x7F;
        state.delay.feedback &= 0x7F;
        state.delay.send_to_reverb &= 0x7F;

        state.eq.low_freq = state.eq.low_freq.min(1);
        state.eq.low_gain = state.eq.low_gain.clamp(0x34, 0x4C);
        state.eq.high_freq = state.eq.high_freq.min(1);
        state.eq.high_gain = state.eq.high_gain.clamp(0x34, 0x4C);

        state.efx.type_msb &= 0x7F;
        state.efx.type_lsb &= 0x7F;
        for v in &mut state.efx.params {
            *v &= 0x7F;
        }
        if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb) {
            for param in &algo.parameters {
                if (1..=20).contains(&param.param_index) {
                    let slot = &mut state.efx.params[usize::from(param.param_index - 1)];
                    *slot = (*slot).clamp(param.min, param.max);
                }
            }
        }
        state.efx.send_to_reverb &= 0x7F;
        state.efx.send_to_chorus &= 0x7F;
        state.efx.send_to_delay &= 0x7F;
        state.efx.control_source_1 = state.efx.control_source_1.min(97);
        state.efx.control_depth_1 &= 0x7F;
        state.efx.control_source_2 = state.efx.control_source_2.min(97);
        state.efx.control_depth_2 &= 0x7F;
    }

    fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue) {
        self.diff_states(&Sc88ProState::default(), state, out);
    }

    fn diff_states(&self, from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
        // 1. Global Reverb (if macro changed, emit all sub-params after barrier so macro defaults don't linger)
        let rev_macro_changed = to.reverb.r#macro != from.reverb.r#macro;
        if rev_macro_changed {
            Self::emit_dt1_always(to, [0x40, 0x01, 0x30], to.reverb.r#macro, false, out);
        }
        for (addr, val, fval) in [
            ([0x40, 0x01, 0x31], to.reverb.character, from.reverb.character),
            ([0x40, 0x01, 0x32], to.reverb.pre_lpf, from.reverb.pre_lpf),
            ([0x40, 0x01, 0x33], to.reverb.level, from.reverb.level),
            ([0x40, 0x01, 0x34], to.reverb.time, from.reverb.time),
            ([0x40, 0x01, 0x35], to.reverb.delay_feedback, from.reverb.delay_feedback),
            ([0x40, 0x01, 0x37], to.reverb.predelay_time, from.reverb.predelay_time),
        ] {
            if rev_macro_changed || val != fval {
                Self::emit_dt1_always(to, addr, val, true, out);
            }
        }

        // 2. Global Chorus (if macro changed, emit all sub-params after barrier)
        let cho_macro_changed = to.chorus.r#macro != from.chorus.r#macro;
        if cho_macro_changed {
            Self::emit_dt1_always(to, [0x40, 0x01, 0x38], to.chorus.r#macro, false, out);
        }
        for (addr, val, fval) in [
            ([0x40, 0x01, 0x39], to.chorus.pre_lpf, from.chorus.pre_lpf),
            ([0x40, 0x01, 0x3A], to.chorus.level, from.chorus.level),
            ([0x40, 0x01, 0x3B], to.chorus.feedback, from.chorus.feedback),
            ([0x40, 0x01, 0x3C], to.chorus.delay, from.chorus.delay),
            ([0x40, 0x01, 0x3D], to.chorus.rate, from.chorus.rate),
            ([0x40, 0x01, 0x3E], to.chorus.depth, from.chorus.depth),
            ([0x40, 0x01, 0x3F], to.chorus.send_to_reverb, from.chorus.send_to_reverb),
            ([0x40, 0x01, 0x40], to.chorus.send_to_delay, from.chorus.send_to_delay),
        ] {
            if cho_macro_changed || val != fval {
                Self::emit_dt1_always(to, addr, val, true, out);
            }
        }

        // 3. Global Delay (if macro changed, emit all sub-params after barrier)
        let dly_macro_changed = to.delay.r#macro != from.delay.r#macro;
        if dly_macro_changed {
            Self::emit_dt1_always(to, [0x40, 0x01, 0x50], to.delay.r#macro, false, out);
        }
        for (addr, val, fval) in [
            ([0x40, 0x01, 0x51], to.delay.pre_lpf, from.delay.pre_lpf),
            ([0x40, 0x01, 0x52], to.delay.time_center, from.delay.time_center),
            ([0x40, 0x01, 0x53], to.delay.time_ratio_left, from.delay.time_ratio_left),
            ([0x40, 0x01, 0x54], to.delay.time_ratio_right, from.delay.time_ratio_right),
            ([0x40, 0x01, 0x55], to.delay.level_center, from.delay.level_center),
            ([0x40, 0x01, 0x56], to.delay.level_left, from.delay.level_left),
            ([0x40, 0x01, 0x57], to.delay.level_right, from.delay.level_right),
            ([0x40, 0x01, 0x58], to.delay.level, from.delay.level),
            ([0x40, 0x01, 0x59], to.delay.feedback, from.delay.feedback),
            ([0x40, 0x01, 0x5A], to.delay.send_to_reverb, from.delay.send_to_reverb),
        ] {
            if dly_macro_changed || val != fval {
                Self::emit_dt1_always(to, addr, val, true, out);
            }
        }

        // 4. Global 2-band EQ
        Self::emit_dt1_if_diff(to, [0x40, 0x02, 0x00], to.eq.low_freq, from.eq.low_freq, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x02, 0x01], to.eq.low_gain, from.eq.low_gain, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x02, 0x02], to.eq.high_freq, from.eq.high_freq, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x02, 0x03], to.eq.high_gain, from.eq.high_gain, out);

        // 5. Insertion Effect (EFX Type barrier first because hardware initializes params on type change)
        let efx_type_changed =
            to.efx.type_msb != from.efx.type_msb || to.efx.type_lsb != from.efx.type_lsb;
        if efx_type_changed {
            out.push(encode_gs_dt1(
                to.port,
                to.device_id,
                [0x40, 0x03, 0x00],
                &[to.efx.type_msb, to.efx.type_lsb],
                false,
            ));
            if let Some(algo) = catalog().find_efx_by_type(to.efx.type_msb, to.efx.type_lsb) {
                for param in &algo.parameters {
                    if (1..=20).contains(&param.param_index) {
                        let val = to.efx.params[usize::from(param.param_index - 1)];
                        if val != param.default {
                            out.push(encode_gs_dt1(
                                to.port,
                                to.device_id,
                                [0x40, 0x03, param.roland_address_lsb],
                                &[val],
                                true,
                            ));
                        }
                    }
                }
            }
        } else if let Some(algo) = catalog().find_efx_by_type(to.efx.type_msb, to.efx.type_lsb) {
            for param in &algo.parameters {
                if (1..=20).contains(&param.param_index) {
                    let idx = usize::from(param.param_index - 1);
                    let val = to.efx.params[idx];
                    if val != from.efx.params[idx] {
                        out.push(encode_gs_dt1(
                            to.port,
                            to.device_id,
                            [0x40, 0x03, param.roland_address_lsb],
                            &[val],
                            true,
                        ));
                    }
                }
            }
        }
        Self::emit_dt1_if_diff(to, [0x40, 0x03, 0x17], to.efx.send_to_reverb, from.efx.send_to_reverb, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x03, 0x18], to.efx.send_to_chorus, from.efx.send_to_chorus, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x03, 0x19], to.efx.send_to_delay, from.efx.send_to_delay, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x03, 0x1B], to.efx.control_source_1, from.efx.control_source_1, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x03, 0x1C], to.efx.control_depth_1, from.efx.control_depth_1, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x03, 0x1D], to.efx.control_source_2, from.efx.control_source_2, out);
        Self::emit_dt1_if_diff(to, [0x40, 0x03, 0x1E], to.efx.control_depth_2, from.efx.control_depth_2, out);
        Self::emit_dt1_if_diff(
            to,
            [0x40, 0x03, 0x1F],
            u8::from(to.efx.send_eq_switch),
            u8::from(from.efx.send_eq_switch),
            out,
        );

        // 6. Per-part diffs across all 16 parts
        for part_idx in 0u8..16u8 {
            Self::emit_part_diff(from, to, part_idx, false, false, out);
        }
    }

    fn sync_scope(&self, state: &Self::State, scope: SyncScope, out: &mut OutboundQueue) {
        match scope {
            SyncScope::Full => self.sync_hardware(state, out),
            SyncScope::ActivePart => {
                let def = Sc88ProState::default();
                let part_idx = state.selected_part.min(15);
                Self::emit_part_diff(&def, state, part_idx, true, true, out);
            }
            SyncScope::EfxOnly => {
                // Active EFX Type barrier first so hardware initializes algorithm params cleanly
                out.push(encode_gs_dt1(
                    state.port,
                    state.device_id,
                    [0x40, 0x03, 0x00],
                    &[state.efx.type_msb, state.efx.type_lsb],
                    false,
                ));
                if let Some(algo) =
                    catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
                {
                    for param in &algo.parameters {
                        if (1..=20).contains(&param.param_index) {
                            let val = state.efx.params[usize::from(param.param_index - 1)];
                            if val != param.default {
                                out.push(encode_gs_dt1(
                                    state.port,
                                    state.device_id,
                                    [0x40, 0x03, param.roland_address_lsb],
                                    &[val],
                                    true,
                                ));
                            }
                        }
                    }
                }
                // EFX Sends, Control Source/Depth 1-2, and Send EQ Switch
                Self::emit_dt1_always(state, [0x40, 0x03, 0x17], state.efx.send_to_reverb, true, out);
                Self::emit_dt1_always(state, [0x40, 0x03, 0x18], state.efx.send_to_chorus, true, out);
                Self::emit_dt1_always(state, [0x40, 0x03, 0x19], state.efx.send_to_delay, true, out);
                Self::emit_dt1_always(state, [0x40, 0x03, 0x1B], state.efx.control_source_1, true, out);
                Self::emit_dt1_always(state, [0x40, 0x03, 0x1C], state.efx.control_depth_1, true, out);
                Self::emit_dt1_always(state, [0x40, 0x03, 0x1D], state.efx.control_source_2, true, out);
                Self::emit_dt1_always(state, [0x40, 0x03, 0x1E], state.efx.control_depth_2, true, out);
                Self::emit_dt1_always(
                    state,
                    [0x40, 0x03, 0x1F],
                    u8::from(state.efx.send_eq_switch),
                    true,
                    out,
                );
                // Per-part EFX routing toggles across all 16 parts
                for part_idx in 0u8..16u8 {
                    let ext = part_ext_addr_mid(part_idx);
                    Self::emit_dt1_always(
                        state,
                        [0x40, ext, 0x22],
                        u8::from(state.parts[usize::from(part_idx)].efx_enabled),
                        true,
                        out,
                    );
                }
            }
            SyncScope::DeviceSpecific(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use midi_host_core::drain_syx_bytes;

    fn drain_all_packets(q: &mut OutboundQueue) -> Vec<midi_host_core::OutboundPacket> {
        let mut out = Vec::new();
        while !q.is_empty() {
            q.drain_ready(|p| out.push(p));
            if !q.is_empty() {
                q.advance_ms(q.cooldown_ms().max(1));
            }
        }
        out
    }

    #[test]
    fn golden_gs_reset_bytes_and_no_coalesce_key() {
        let dev = Sc88Pro;
        let state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        dev.reset_messages(&state, &mut q);
        let pkt = q.pop_ready().unwrap();
        assert!(pkt.is_sysex);
        assert_eq!(pkt.coalesce_key, None);
        assert_eq!(
            pkt.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7]
        );
    }

    #[test]
    fn golden_all_16_part_address_mappings() {
        // Part 1..9 (indices 0..8) -> 0x11..0x19
        // Part 10   (index 9)      -> 0x10
        // Part 11..16 (indices 10..15) -> 0x1A..0x1F
        let expected_mid: [u8; 16] = [
            0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x10, 0x1A, 0x1B, 0x1C, 0x1D,
            0x1E, 0x1F,
        ];
        let dev = Sc88Pro;
        let mut state = Sc88ProState::default();

        for (part_idx, &exp_mid) in expected_mid.iter().enumerate() {
            let p = part_idx as u8;
            assert_eq!(part_patch_addr_mid(p), exp_mid);

            let mut q = OutboundQueue::default();
            dev.apply_edit(
                &mut state,
                Sc88ProCmd::SetParamRaw {
                    id: Sc88ProParamId::PartLevel(p),
                    value: 0x50,
                },
                &mut q,
            );
            let pkt = q.pop_ready().unwrap();
            let sum = (0x40u32 + u32::from(exp_mid) + 0x19 + 0x50) % 128;
            let csum = ((128 - sum) % 128) as u8;
            assert_eq!(
                pkt.as_slice(),
                &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x19, 0x50, csum, 0xF7]
            );
            assert_eq!(pkt.coalesce_key, Some([0, 0x40, exp_mid, 0x19]));
        }
    }

    #[test]
    fn golden_bank_and_program_across_all_three_maps() {
        let dev = Sc88Pro;
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        // SC-88Pro map (CC#32 = 3): European Pf (CC#0 = 16, PC = 0) on Part 1 (ch 0)
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SelectTone {
                part: 0,
                map: ToneMap::Sc88Pro,
                bank_msb: 16,
                program: 0,
            },
            &mut q,
        );
        // SC-88 map (CC#32 = 2): Piano 1d (CC#0 = 16, PC = 0) on Part 1 (ch 0)
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SelectTone {
                part: 0,
                map: ToneMap::Sc88,
                bank_msb: 16,
                program: 0,
            },
            &mut q,
        );
        // SC-55 map (CC#32 = 1): Piano 1 (CC#0 = 0, PC = 0) on Part 1 (ch 0)
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SelectTone {
                part: 0,
                map: ToneMap::Sc55,
                bank_msb: 0,
                program: 0,
            },
            &mut q,
        );

        let pkts = drain_all_packets(&mut q);
        let slices: Vec<&[u8]> = pkts.iter().map(|p| p.as_slice()).collect();
        assert_eq!(
            slices,
            vec![
                // SC-88Pro
                &[0xB0, 0x00, 16][..],
                &[0xB0, 0x20, 3][..],
                &[0xC0, 0][..],
                // SC-88
                &[0xB0, 0x00, 16][..],
                &[0xB0, 0x20, 2][..],
                &[0xC0, 0][..],
                // SC-55
                &[0xB0, 0x00, 0][..],
                &[0xB0, 0x20, 1][..],
                &[0xC0, 0][..],
            ]
        );
    }

    #[test]
    fn golden_efx_control_source_and_depth_40_03_1b_to_1e() {
        // Matches SC-88Pro manual p.93-94 examples:
        //   40 03 1B = 10H (CC16)  -> F0 41 10 42 12 40 03 1B 10 12 F7
        //   40 03 1C = 7FH (+100%) -> F0 41 10 42 12 40 03 1C 7F 22 F7
        //   40 03 1D = 11H (CC17)  -> F0 41 10 42 12 40 03 1D 11 0F F7
        //   40 03 1E = 00H (-100%) -> F0 41 10 42 12 40 03 1E 00 1F F7
        let dev = Sc88Pro;
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlSource1,
                value: 0x10,
            },
            &mut q,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlDepth1,
                value: 0x7F,
            },
            &mut q,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlSource2,
                value: 0x11,
            },
            &mut q,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlDepth2,
                value: 0x00,
            },
            &mut q,
        );

        let pkts = drain_all_packets(&mut q);
        assert_eq!(pkts.len(), 4);
        assert_eq!(
            pkts[0].as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1B, 0x10, 0x12, 0xF7]
        );
        assert_eq!(
            pkts[1].as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1C, 0x7F, 0x22, 0xF7]
        );
        assert_eq!(
            pkts[2].as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1D, 0x11, 0x0F, 0xF7]
        );
        assert_eq!(
            pkts[3].as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1E, 0x00, 0x1F, 0xF7]
        );
    }

    #[test]
    fn golden_sync_diff_emits_only_changes_in_hardware_safe_order() {
        let dev = Sc88Pro;
        let mut state = Sc88ProState::default();
        let mut scratch = OutboundQueue::default();

        // Default state produces zero diff packets
        dev.sync_diff(&state, &mut scratch);
        assert!(scratch.is_empty());

        // Modify: EFX type = 6: Distortion (01 11), override Drive (param 1) = 0x00,
        // enable EFX on Part 1 (40 41 22 = 01), set EFX Ctrl Src 1 = CC16 (10H), Depth 1 = +100% (7FH),
        // select European Pf on Part 1.
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetEfxType {
                type_msb: 0x01,
                type_lsb: 0x11,
            },
            &mut scratch,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetEfxParam {
                param_index: 1,
                value: 0x00,
            },
            &mut scratch,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetPartEfxEnabled {
                part: 0,
                enabled: true,
            },
            &mut scratch,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlSource1,
                value: 0x10,
            },
            &mut scratch,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlDepth1,
                value: 0x7F,
            },
            &mut scratch,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SelectTone {
                part: 0,
                map: ToneMap::Sc88Pro,
                bank_msb: 16,
                program: 0,
            },
            &mut scratch,
        );

        let mut sync_q = OutboundQueue::default();
        dev.sync_diff(&state, &mut sync_q);

        // Tone selection is emitted as GS DT1 SysEx (40 1x 00 [bank_msb, program]) so it
        // stays strictly ordered after GS Reset / Rhythm Map and is included in .syx exports.
        assert_eq!(sync_q.channel_len(), 0);
        // SysEx queue has exactly 6 DT1 messages in order:
        //   1. EFX Type 01 11 (matches manual p.93: F0 41 10 42 12 40 03 00 01 11 2B F7)
        //   2. EFX Param 1 Drive = 00 (matches manual p.93: F0 41 10 42 12 40 03 03 00 3A F7)
        //   3. EFX Ctrl Src 1 = 10 (F0 41 10 42 12 40 03 1B 10 12 F7)
        //   4. EFX Ctrl Depth 1 = 7F (F0 41 10 42 12 40 03 1C 7F 22 F7)
        //   5. Part 1 Tone Number (40 11 00 10 00 1F -> checksum (128-(0x40+0x11+0+0x10+0)%128)%128 = 0x1F)
        //   6. Part 1 EFX Assign = 01 (matches manual p.93: F0 41 10 42 12 40 41 22 01 5C F7)
        let syx_bytes = drain_syx_bytes(&mut sync_q);
        let mut expected = Vec::new();
        expected.extend_from_slice(&[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x00, 0x01, 0x11, 0x2B, 0xF7]);
        expected.extend_from_slice(&[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x03, 0x00, 0x3A, 0xF7]);
        expected.extend_from_slice(&[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1B, 0x10, 0x12, 0xF7]);
        expected.extend_from_slice(&[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x03, 0x1C, 0x7F, 0x22, 0xF7]);
        expected.extend_from_slice(&[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x00, 0x10, 0x00, 0x1F, 0xF7]);
        expected.extend_from_slice(&[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x41, 0x22, 0x01, 0x5C, 0xF7]);
        assert_eq!(syx_bytes, expected);
    }

    #[test]
    fn off_channel_select_tone_and_sparse_efx_toggles_are_safe() {
        let dev = Sc88Pro;
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        // Set Part 2 Rx Channel to OFF (16) and select a tone -> must NOT emit Channel 1 MIDI!
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartRxChannel(1),
                value: 16,
            },
            &mut q,
        );
        q.clear();
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SelectTone {
                part: 1,
                map: ToneMap::Sc88,
                bank_msb: 8,
                program: 5,
            },
            &mut q,
        );
        assert_eq!(q.channel_len(), 0);
        assert_eq!(q.sysex_len(), 2);

        // Rotary Speed (param 11) is a 0/127 discrete toggle -> norm 0.6 must snap to 127, not 76!
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetEfxType {
                type_msb: 0x01,
                type_lsb: 0x22,
            },
            &mut q,
        );
        q.clear();
        dev.set_param_norm(&mut state, &Sc88ProParamId::EfxParam(11), 0.6, &mut q);
        assert_eq!(state.efx.params[10], 127);
        dev.set_param_norm(&mut state, &Sc88ProParamId::EfxParam(11), 0.4, &mut q);
        assert_eq!(state.efx.params[10], 0);

        // EfxControlSource1 clamps to 97 (valid SC-88Pro range)
        dev.set_param_norm(&mut state, &Sc88ProParamId::EfxControlSource1, 1.0, &mut q);
        assert_eq!(state.efx.control_source_1, 97);

        // Unmapped EFX slot returns None bounds (ignored safely)
        assert_eq!(Sc88Pro::param_bounds(&state, &Sc88ProParamId::EfxParam(10)), None);
    }

    #[test]
    fn norm_roundtrip_and_context_bank() {
        let dev = Sc88Pro;
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        // EqLowGain is bipolar 0x34..=0x4C (52..=76, center 64 -> 0.5)
        assert!((dev.get_param_norm(&state, &Sc88ProParamId::EqLowGain).unwrap() - 0.5).abs() < 1e-6);
        dev.set_param_norm(&mut state, &Sc88ProParamId::EqLowGain, 1.0, &mut q);
        assert_eq!(state.eq.low_gain, 0x4C);
        assert!((dev.get_param_norm(&state, &Sc88ProParamId::EqLowGain).unwrap() - 1.0).abs() < 1e-6);

        // Verify Tab 2 (Part Synth) context bank: cutoff, resonance, attack, decay, release, rev/cho/dly sends
        let synth_bank = dev.context_bank(&state, 2);
        assert_eq!(
            synth_bank,
            [
                Some(Sc88ProParamId::PartCutoff(0)),
                Some(Sc88ProParamId::PartResonance(0)),
                Some(Sc88ProParamId::PartAttack(0)),
                Some(Sc88ProParamId::PartDecay(0)),
                Some(Sc88ProParamId::PartRelease(0)),
                Some(Sc88ProParamId::PartReverbSend(0)),
                Some(Sc88ProParamId::PartChorusSend(0)),
                Some(Sc88ProParamId::PartDelaySend(0)),
            ]
        );

        // Select Phaser (01 20) and verify Tab 3 (EFX) context bank exposes all 8 Phaser parameters
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetEfxType {
                type_msb: 0x01,
                type_lsb: 0x20,
            },
            &mut q,
        );
        let bank = dev.context_bank(&state, 3);
        assert_eq!(bank[0], Some(Sc88ProParamId::EfxParam(1))); // Manual (0x03)
        assert_eq!(bank[7], Some(Sc88ProParamId::EfxParam(20))); // Level (0x16)
    }

    #[test]
    fn mute_solo_and_part_synth_params_emit_expected_messages() {
        let dev = Sc88Pro::new();
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        // Mute Part 1 -> sends level 0 while preserving stored level 100
        dev.apply_edit(&mut state, Sc88ProCmd::SetPartMute { part: 0, muted: true }, &mut q);
        assert_eq!(state.parts[0].level, 100);
        let pkt = q.pop_ready().unwrap();
        assert_eq!(pkt.as_slice()[5..9], [0x40, 0x11, 0x19, 0x00]);

        // Unmute Part 1 -> restores level 100 (0x64)
        q.advance_ms(30);
        dev.apply_edit(&mut state, Sc88ProCmd::SetPartMute { part: 0, muted: false }, &mut q);
        let pkt = q.pop_ready().unwrap();
        assert_eq!(pkt.as_slice()[5..9], [0x40, 0x11, 0x19, 0x64]);

        // Pitch Bend Range on Part 1 (40 21 10 = 0x4C -> 12 semitones)
        q.advance_ms(30);
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartPitchBendRange(0),
                value: 0x4C,
            },
            &mut q,
        );
        let pkt = q.pop_ready().unwrap();
        assert_eq!(pkt.as_slice()[5..9], [0x40, 0x21, 0x10, 0x4C]);

        // Fine Tune on Part 1 (40 11 2A = 48 00)
        q.advance_ms(30);
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartFineTune(0),
                value: 0x48,
            },
            &mut q,
        );
        let pkt = q.pop_ready().unwrap();
        assert_eq!(pkt.as_slice()[5..10], [0x40, 0x11, 0x2A, 0x48, 0x00]);

        // Portamento On (CC#65 = 127) and Time (CC#5 = 42) on channel 0
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartPortamentoOn(0),
                value: 1,
            },
            &mut q,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartPortamentoTime(0),
                value: 42,
            },
            &mut q,
        );
        let p_on = q.pop_ready().unwrap();
        let p_tm = q.pop_ready().unwrap();
        assert_eq!(p_on.as_slice(), &[0xB0, 65, 127]);
        assert_eq!(p_tm.as_slice(), &[0xB0, 5, 42]);
    }

    #[test]
    fn diff_states_emits_only_changed_global_efx_and_part_messages() {
        let dev = Sc88Pro::new();
        let mut from = Sc88ProState::default();
        let mut discard = OutboundQueue::default();

        // Establish a non-default baseline (`from`) with Distortion EFX + Part 0 & Part 1 tweaks
        dev.apply_edit(
            &mut from,
            Sc88ProCmd::SetEfxType {
                type_msb: 0x01,
                type_lsb: 0x11,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut from,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartCutoff(0),
                value: 80,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut from,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::ReverbLevel,
                value: 90,
            },
            &mut discard,
        );

        // Identical states must emit zero packets
        let mut q = OutboundQueue::default();
        dev.diff_states(&from, &from, &mut q);
        assert!(q.is_empty());

        // Mutate only 3 things in `to`: ReverbTime, EFX param 1 (same algo), and Part 1 Pan
        let mut to = from.clone();
        to.reverb.time = 100;
        to.efx.params[0] = to.efx.params[0].wrapping_add(5) & 0x7F;
        to.parts[1].pan = 0x20;

        dev.diff_states(&from, &to, &mut q);
        let pkts = drain_all_packets(&mut q);
        let addrs: Vec<[u8; 3]> = pkts
            .iter()
            .filter(|p| p.is_sysex)
            .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
            .collect();
        assert_eq!(
            addrs,
            vec![
                [0x40, 0x01, 0x34], // ReverbTime
                [0x40, 0x03, 0x03], // EFX Param 1 (no EFX Type resend!)
                [0x40, 0x12, 0x1C], // Part 2 (idx 1) Pan
            ]
        );
    }

    #[test]
    fn sync_scope_active_part_and_efx_only_are_strictly_scoped() {
        let dev = Sc88Pro::new();
        let mut state = Sc88ProState::default();
        let mut discard = OutboundQueue::default();

        // Modify Global Reverb, EFX (Distortion + control source/depth), Part 0, and Part 2
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::ReverbLevel,
                value: 110,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetEfxType {
                type_msb: 0x01,
                type_lsb: 0x11,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlSource1,
                value: 1,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::EfxControlDepth1,
                value: 100,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartCutoff(0),
                value: 95,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::PartCutoff(2),
                value: 40,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetPartEfxEnabled {
                part: 2,
                enabled: true,
            },
            &mut discard,
        );
        state.selected_part = 2;

        // 1. ActivePart scope: ONLY Part 2 (mid 0x13, ext 0x43) — no Global, no EFX Type, no Part 0!
        let mut q_part = OutboundQueue::default();
        dev.sync_scope(&state, SyncScope::ActivePart, &mut q_part);
        let part_pkts = drain_all_packets(&mut q_part);
        let part_addrs: Vec<[u8; 3]> = part_pkts
            .iter()
            .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
            .collect();
        assert!(part_addrs.contains(&[0x40, 0x43, 0x00])); // Part 2 Tone Map
        assert!(part_addrs.contains(&[0x40, 0x13, 0x00])); // Part 2 Bank/PC
        assert!(part_addrs.contains(&[0x40, 0x13, 0x32])); // Part 2 Cutoff
        assert!(part_addrs.contains(&[0x40, 0x43, 0x22])); // Part 2 EFX toggle
        assert!(part_addrs.iter().all(|a| a[1] == 0x13 || a[1] == 0x23 || a[1] == 0x43));

        // 2. EfxOnly scope: ONLY EFX (40 03 xx) + per-part EFX toggles (40 4x 22)
        let mut q_efx = OutboundQueue::default();
        dev.sync_scope(&state, SyncScope::EfxOnly, &mut q_efx);
        let efx_pkts = drain_all_packets(&mut q_efx);
        let efx_addrs: Vec<[u8; 3]> = efx_pkts
            .iter()
            .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
            .collect();
        assert_eq!(efx_addrs[0], [0x40, 0x03, 0x00]); // EFX Type barrier first
        assert!(efx_addrs.contains(&[0x40, 0x03, 0x1B])); // EFX Control Source 1
        assert!(efx_addrs.contains(&[0x40, 0x03, 0x1C])); // EFX Control Depth 1
        assert!(efx_addrs.contains(&[0x40, 0x03, 0x1D])); // EFX Control Source 2
        assert!(efx_addrs.contains(&[0x40, 0x03, 0x1E])); // EFX Control Depth 2
        assert!(efx_addrs.contains(&[0x40, 0x43, 0x22])); // Part 2 EFX routing toggle
        assert!(efx_addrs
            .iter()
            .all(|a| a[1] == 0x03 || ((0x40..=0x4F).contains(&a[1]) && a[2] == 0x22)));
    }
}
