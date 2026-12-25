//! Single authoritative parameter descriptor & GS address map for [`Sc88Pro`].
//!
//! Every GS address (`40 01`, `40 02`, `40 03`, `40 1x`, `40 2x`, `40 4x`, `41 mx`),
//! range, barrier behavior, label, raw getter/setter, and value formatter resolves
//! through the tables defined here.

use midi_host_core::OutboundQueue;

use crate::data::catalog;
use crate::protocol::{
    drum_setup_addr, encode_cc, encode_gs_dt1, encode_master_tune, encode_pitch_offset_fine,
    encode_voice_reserve, gs_block_to_part, part_ctrl_addr_mid, part_ext_addr_mid,
    part_patch_addr_mid, part_to_gs_block, set_voice_reserve_clamped,
};
use crate::scale_tuning::{scale_cent_to_wire, wire_to_scale_cent, NOTE_NAMES};
use crate::state::{
    DrumNoteField, ModDest, ModSource, PartModMatrix, PartState, RhythmMode, RxSwitch, Sc88ProState,
};

use super::{Sc88Pro, Sc88ProParamId};

/// Descriptor for a global single-byte GS system parameter (`40 01/02/03 xx`).
#[derive(Clone, Copy)]
pub(super) struct GlobalParamSpec {
    pub(super) id: Sc88ProParamId,
    pub(super) addr: [u8; 3],
    pub(super) min: u8,
    pub(super) max: u8,
    pub(super) label: &'static str,
    pub(super) is_barrier: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PartGsSection {
    /// `40 1x <lsb>` (`part_patch_addr_mid`).
    Patch,
    /// `40 4x <lsb>` (`part_ext_addr_mid`).
    Ext,
}

/// Descriptor for a single-byte per-part GS parameter (`40 1x xx` or `40 4x xx`).
#[derive(Clone, Copy)]
pub(super) struct PartParamSpec {
    pub(super) make_id: fn(u8) -> Sc88ProParamId,
    pub(super) section: PartGsSection,
    pub(super) lsb: u8,
    pub(super) min: u8,
    pub(super) max: u8,
    pub(super) label: &'static str,
    pub(super) is_barrier: bool,
}

pub(super) const SYSTEM_SPECS: &[GlobalParamSpec] = &[
    GlobalParamSpec {
        id: Sc88ProParamId::MasterVolume,
        addr: [0x40, 0x00, 0x04],
        min: 0,
        max: 127,
        label: "Master Volume",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::MasterKeyShift,
        addr: [0x40, 0x00, 0x05],
        min: 0x28,
        max: 0x58,
        label: "Master Key-Shift",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::MasterPan,
        addr: [0x40, 0x00, 0x06],
        min: 1,
        max: 127,
        label: "Master Pan",
        is_barrier: false,
    },
];

pub(super) const REVERB_SPECS: &[GlobalParamSpec] = &[
    GlobalParamSpec {
        id: Sc88ProParamId::ReverbMacro,
        addr: [0x40, 0x01, 0x30],
        min: 0,
        max: 7,
        label: "Reverb Macro",
        is_barrier: true,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ReverbCharacter,
        addr: [0x40, 0x01, 0x31],
        min: 0,
        max: 7,
        label: "Reverb Character",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ReverbPreLpf,
        addr: [0x40, 0x01, 0x32],
        min: 0,
        max: 7,
        label: "Reverb Pre-LPF",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ReverbLevel,
        addr: [0x40, 0x01, 0x33],
        min: 0,
        max: 127,
        label: "Reverb Level",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ReverbTime,
        addr: [0x40, 0x01, 0x34],
        min: 0,
        max: 127,
        label: "Reverb Time",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ReverbDelayFeedback,
        addr: [0x40, 0x01, 0x35],
        min: 0,
        max: 127,
        label: "Reverb Delay Feedback",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ReverbPredelayTime,
        addr: [0x40, 0x01, 0x37],
        min: 0,
        max: 127,
        label: "Reverb Pre-Delay Time",
        is_barrier: false,
    },
];

pub(super) const CHORUS_SPECS: &[GlobalParamSpec] = &[
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusMacro,
        addr: [0x40, 0x01, 0x38],
        min: 0,
        max: 7,
        label: "Chorus Macro",
        is_barrier: true,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusPreLpf,
        addr: [0x40, 0x01, 0x39],
        min: 0,
        max: 7,
        label: "Chorus Pre-LPF",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusLevel,
        addr: [0x40, 0x01, 0x3A],
        min: 0,
        max: 127,
        label: "Chorus Level",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusFeedback,
        addr: [0x40, 0x01, 0x3B],
        min: 0,
        max: 127,
        label: "Chorus Feedback",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusDelay,
        addr: [0x40, 0x01, 0x3C],
        min: 0,
        max: 127,
        label: "Chorus Delay",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusRate,
        addr: [0x40, 0x01, 0x3D],
        min: 0,
        max: 127,
        label: "Chorus Rate",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusDepth,
        addr: [0x40, 0x01, 0x3E],
        min: 0,
        max: 127,
        label: "Chorus Depth",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusSendToReverb,
        addr: [0x40, 0x01, 0x3F],
        min: 0,
        max: 127,
        label: "Chorus Send To Reverb",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::ChorusSendToDelay,
        addr: [0x40, 0x01, 0x40],
        min: 0,
        max: 127,
        label: "Chorus Send To Delay",
        is_barrier: false,
    },
];

pub(super) const DELAY_SPECS: &[GlobalParamSpec] = &[
    GlobalParamSpec {
        id: Sc88ProParamId::DelayMacro,
        addr: [0x40, 0x01, 0x50],
        min: 0,
        max: 9,
        label: "Delay Macro",
        is_barrier: true,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayPreLpf,
        addr: [0x40, 0x01, 0x51],
        min: 0,
        max: 7,
        label: "Delay Pre-LPF",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayTimeCenter,
        addr: [0x40, 0x01, 0x52],
        min: 0x01,
        max: 0x73,
        label: "Delay Time Center",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayTimeRatioLeft,
        addr: [0x40, 0x01, 0x53],
        min: 0x01,
        max: 0x78,
        label: "Delay Time Ratio Left",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayTimeRatioRight,
        addr: [0x40, 0x01, 0x54],
        min: 0x01,
        max: 0x78,
        label: "Delay Time Ratio Right",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayLevelCenter,
        addr: [0x40, 0x01, 0x55],
        min: 0,
        max: 127,
        label: "Delay Level Center",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayLevelLeft,
        addr: [0x40, 0x01, 0x56],
        min: 0,
        max: 127,
        label: "Delay Level Left",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayLevelRight,
        addr: [0x40, 0x01, 0x57],
        min: 0,
        max: 127,
        label: "Delay Level Right",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayLevel,
        addr: [0x40, 0x01, 0x58],
        min: 0,
        max: 127,
        label: "Delay Level",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelayFeedback,
        addr: [0x40, 0x01, 0x59],
        min: 0,
        max: 127,
        label: "Delay Feedback",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::DelaySendToReverb,
        addr: [0x40, 0x01, 0x5A],
        min: 0,
        max: 127,
        label: "Delay Send To Reverb",
        is_barrier: false,
    },
];

pub(super) const EQ_SPECS: &[GlobalParamSpec] = &[
    GlobalParamSpec {
        id: Sc88ProParamId::EqLowFreq,
        addr: [0x40, 0x02, 0x00],
        min: 0,
        max: 1,
        label: "EQ Low Freq",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EqLowGain,
        addr: [0x40, 0x02, 0x01],
        min: 0x34,
        max: 0x4C,
        label: "EQ Low Gain",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EqHighFreq,
        addr: [0x40, 0x02, 0x02],
        min: 0,
        max: 1,
        label: "EQ High Freq",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EqHighGain,
        addr: [0x40, 0x02, 0x03],
        min: 0x34,
        max: 0x4C,
        label: "EQ High Gain",
        is_barrier: false,
    },
];

pub(super) const EFX_FIXED_SPECS: &[GlobalParamSpec] = &[
    GlobalParamSpec {
        id: Sc88ProParamId::EfxSendToReverb,
        addr: [0x40, 0x03, 0x17],
        min: 0,
        max: 127,
        label: "EFX Send To Reverb",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EfxSendToChorus,
        addr: [0x40, 0x03, 0x18],
        min: 0,
        max: 127,
        label: "EFX Send To Chorus",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EfxSendToDelay,
        addr: [0x40, 0x03, 0x19],
        min: 0,
        max: 127,
        label: "EFX Send To Delay",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EfxControlSource1,
        addr: [0x40, 0x03, 0x1B],
        min: 0,
        max: 97,
        label: "EFX Control Source 1",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EfxControlDepth1,
        addr: [0x40, 0x03, 0x1C],
        min: 0,
        max: 127,
        label: "EFX Control Depth 1",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EfxControlSource2,
        addr: [0x40, 0x03, 0x1D],
        min: 0,
        max: 97,
        label: "EFX Control Source 2",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EfxControlDepth2,
        addr: [0x40, 0x03, 0x1E],
        min: 0,
        max: 127,
        label: "EFX Control Depth 2",
        is_barrier: false,
    },
    GlobalParamSpec {
        id: Sc88ProParamId::EfxSendEqSwitch,
        addr: [0x40, 0x03, 0x1F],
        min: 0,
        max: 1,
        label: "EFX Send EQ Switch",
        is_barrier: false,
    },
];

const GLOBAL_SPEC_GROUPS: &[&[GlobalParamSpec]] = &[
    SYSTEM_SPECS,
    REVERB_SPECS,
    CHORUS_SPECS,
    DELAY_SPECS,
    EQ_SPECS,
    EFX_FIXED_SPECS,
];

pub(super) const PART_PARAM_SPECS: &[PartParamSpec] = &[
    PartParamSpec {
        make_id: Sc88ProParamId::PartRxChannel,
        section: PartGsSection::Patch,
        lsb: 0x02,
        min: 0,
        max: 16,
        label: "Rx Channel",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartMonoPoly,
        section: PartGsSection::Patch,
        lsb: 0x13,
        min: 0,
        max: 1,
        label: "Mono/Poly",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartRhythmMap,
        section: PartGsSection::Patch,
        lsb: 0x15,
        min: 0,
        max: 2,
        label: "Rhythm Mode",
        is_barrier: true,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartKeyShift,
        section: PartGsSection::Patch,
        lsb: 0x16,
        min: 0x28,
        max: 0x58,
        label: "Key Shift",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartLevel,
        section: PartGsSection::Patch,
        lsb: 0x19,
        min: 0,
        max: 127,
        label: "Level",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartVelSenseDepth,
        section: PartGsSection::Patch,
        lsb: 0x1A,
        min: 0,
        max: 127,
        label: "Vel Sense Depth",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartVelSenseOffset,
        section: PartGsSection::Patch,
        lsb: 0x1B,
        min: 0,
        max: 127,
        label: "Vel Sense Offset",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartKeyRangeLow,
        section: PartGsSection::Patch,
        lsb: 0x1D,
        min: 0,
        max: 127,
        label: "Key Range Low",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartKeyRangeHigh,
        section: PartGsSection::Patch,
        lsb: 0x1E,
        min: 0,
        max: 127,
        label: "Key Range High",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartCc1Controller,
        section: PartGsSection::Patch,
        lsb: 0x1F,
        min: 0,
        max: 95,
        label: "CC1 Controller",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartCc2Controller,
        section: PartGsSection::Patch,
        lsb: 0x20,
        min: 0,
        max: 95,
        label: "CC2 Controller",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartChorusSend,
        section: PartGsSection::Patch,
        lsb: 0x21,
        min: 0,
        max: 127,
        label: "Chorus Send",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartReverbSend,
        section: PartGsSection::Patch,
        lsb: 0x22,
        min: 0,
        max: 127,
        label: "Reverb Send",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartDelaySend,
        section: PartGsSection::Patch,
        lsb: 0x2C,
        min: 0,
        max: 127,
        label: "Delay Send",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartVibratoRate,
        section: PartGsSection::Patch,
        lsb: 0x30,
        min: 0,
        max: 127,
        label: "Vibrato Rate",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartVibratoDepth,
        section: PartGsSection::Patch,
        lsb: 0x31,
        min: 0,
        max: 127,
        label: "Vibrato Depth",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartCutoff,
        section: PartGsSection::Patch,
        lsb: 0x32,
        min: 0,
        max: 127,
        label: "TVF Cutoff",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartResonance,
        section: PartGsSection::Patch,
        lsb: 0x33,
        min: 0,
        max: 127,
        label: "TVF Resonance",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartAttack,
        section: PartGsSection::Patch,
        lsb: 0x34,
        min: 0,
        max: 127,
        label: "Env Attack",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartDecay,
        section: PartGsSection::Patch,
        lsb: 0x35,
        min: 0,
        max: 127,
        label: "Env Decay",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartRelease,
        section: PartGsSection::Patch,
        lsb: 0x36,
        min: 0,
        max: 127,
        label: "Env Release",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartVibratoDelay,
        section: PartGsSection::Patch,
        lsb: 0x37,
        min: 0,
        max: 127,
        label: "Vibrato Delay",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartToneMap0Number,
        section: PartGsSection::Ext,
        lsb: 0x01,
        min: 1,
        max: 3,
        label: "Tone Map-0 Number",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartEqEnabled,
        section: PartGsSection::Ext,
        lsb: 0x20,
        min: 0,
        max: 1,
        label: "EQ On/Off",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartOutputAssign,
        section: PartGsSection::Ext,
        lsb: 0x21,
        min: 0,
        max: 3,
        label: "Output Assign",
        is_barrier: false,
    },
    PartParamSpec {
        make_id: Sc88ProParamId::PartEfxEnabled,
        section: PartGsSection::Ext,
        lsb: 0x22,
        min: 0,
        max: 1,
        label: "EFX Assign",
        is_barrier: false,
    },
];

pub(super) fn global_spec_by_id(id: &Sc88ProParamId) -> Option<&'static GlobalParamSpec> {
    for group in GLOBAL_SPEC_GROUPS {
        if let Some(spec) = group.iter().find(|s| s.id == *id) {
            return Some(spec);
        }
    }
    None
}

pub(super) fn global_spec_by_addr(addr: [u8; 3]) -> Option<&'static GlobalParamSpec> {
    for group in GLOBAL_SPEC_GROUPS {
        if let Some(spec) = group.iter().find(|s| s.addr == addr) {
            return Some(spec);
        }
    }
    None
}

pub(super) fn part_spec_by_id(id: &Sc88ProParamId) -> Option<(u8, &'static PartParamSpec)> {
    let part = id_part_index(id)?;
    if part >= 16 {
        return None;
    }
    let spec = PART_PARAM_SPECS.iter().find(|s| (s.make_id)(part) == *id)?;
    Some((part, spec))
}

pub(super) fn part_spec_by_addr(section: PartGsSection, lsb: u8) -> Option<&'static PartParamSpec> {
    PART_PARAM_SPECS
        .iter()
        .find(|s| s.section == section && s.lsb == lsb)
}

fn id_part_index(id: &Sc88ProParamId) -> Option<u8> {
    use Sc88ProParamId::*;
    match *id {
        PartRxChannel(p)
        | PartLevel(p)
        | PartPan(p)
        | PartRandomPan(p)
        | PartReverbSend(p)
        | PartChorusSend(p)
        | PartDelaySend(p)
        | PartKeyShift(p)
        | PartPitchBendRange(p)
        | PartFineTune(p)
        | PartPortamentoOn(p)
        | PartPortamentoTime(p)
        | PartVibratoRate(p)
        | PartVibratoDepth(p)
        | PartCutoff(p)
        | PartResonance(p)
        | PartAttack(p)
        | PartDecay(p)
        | PartRelease(p)
        | PartVibratoDelay(p)
        | PartRhythmMap(p)
        | PartEqEnabled(p)
        | PartOutputAssign(p)
        | PartEfxEnabled(p)
        | PartCc1Controller(p)
        | PartCc2Controller(p)
        | PartMonoPoly(p)
        | PartPitchOffsetFine(p)
        | PartVelSenseDepth(p)
        | PartVelSenseOffset(p)
        | PartKeyRangeLow(p)
        | PartKeyRangeHigh(p)
        | PartToneMap0Number(p)
        | PartRxSwitch { part: p, .. }
        | PartModDepth { part: p, .. }
        | PartScaleTuning { part: p, .. } => Some(p),
        _ => None,
    }
}

impl Sc88Pro {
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
        if let Some((_, spec)) = part_spec_by_id(id) {
            return Some((spec.min, spec.max));
        }
        if let Some(spec) = global_spec_by_id(id) {
            return Some((spec.min, spec.max));
        }
        use Sc88ProParamId::*;
        match *id {
            MasterTune => Some((0, 127)),
            VoiceReserve(p) if p < 16 => Some((0, 64)),
            PartPan(p) if p < 16 => Some((1, 127)),
            PartRandomPan(p) | PartPortamentoOn(p) | PartRxSwitch { part: p, .. } if p < 16 => {
                Some((0, 1))
            }
            PartFineTune(p) | PartPortamentoTime(p) | PartPitchOffsetFine(p) if p < 16 => {
                Some((0, 127))
            }
            PartPitchBendRange(p) if p < 16 => Some((0x40, 0x58)),
            PartModDepth { part, source, dest } if part < 16 => {
                Some(PartModMatrix::bounds(source, dest))
            }
            PartScaleTuning { part, note } if part < 16 && note < 12 => Some((0, 127)),
            DrumNote { map, note, field } if map < 2 && note < 128 => Some(field.bounds()),
            EfxParam(slot) if (1..=20).contains(&slot) => {
                let algo = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)?;
                let param = algo.parameters.iter().find(|p| p.param_index == slot)?;
                Some((param.min, param.max))
            }
            _ => None,
        }
    }

    /// Maps a [`Sc88ProParamId`] to its 3-byte Roland GS SysEx parameter address.
    pub fn param_gs_address(id: &Sc88ProParamId) -> Option<[u8; 3]> {
        if let Some((part, spec)) = part_spec_by_id(id) {
            let mid = match spec.section {
                PartGsSection::Patch => part_patch_addr_mid(part),
                PartGsSection::Ext => part_ext_addr_mid(part),
            };
            return Some([0x40, mid, spec.lsb]);
        }
        if let Some(spec) = global_spec_by_id(id) {
            return Some(spec.addr);
        }
        use Sc88ProParamId::*;
        match *id {
            MasterTune => Some([0x40, 0x00, 0x00]),
            VoiceReserve(p) if p < 16 => Some([0x40, 0x01, 0x10 + part_to_gs_block(p)]),
            PartPan(p) | PartRandomPan(p) if p < 16 => Some([0x40, part_patch_addr_mid(p), 0x1C]),
            PartPitchOffsetFine(p) if p < 16 => Some([0x40, part_patch_addr_mid(p), 0x17]),
            PartFineTune(p) if p < 16 => Some([0x40, part_patch_addr_mid(p), 0x2A]),
            PartRxSwitch { part, switch } if part < 16 => {
                Some([0x40, part_patch_addr_mid(part), switch.addr_lsb()])
            }
            PartPitchBendRange(p) if p < 16 => Some([0x40, part_ctrl_addr_mid(p), 0x10]),
            PartModDepth { part, source, dest } if part < 16 => Some([
                0x40,
                part_ctrl_addr_mid(part),
                PartModMatrix::addr_lsb(source, dest),
            ]),
            PartScaleTuning { part, note } if part < 16 && note < 12 => {
                Some([0x40, part_patch_addr_mid(part), 0x40 + note])
            }
            DrumNote { map, note, field } if map < 2 && note < 128 => {
                Some(drum_setup_addr(map, field.addr_nibble(), note))
            }
            EfxParam(slot) if (1..=20).contains(&slot) => Some([0x40, 0x03, slot + 2]),
            _ => None,
        }
    }

    /// Inverse of [`Self::param_gs_address`]: maps a 3-byte GS address + wire byte to [`Sc88ProParamId`].
    pub fn param_from_gs_address(addr: [u8; 3], wire_val: u8) -> Option<Sc88ProParamId> {
        if addr == [0x40, 0x00, 0x00] {
            return Some(Sc88ProParamId::MasterTune);
        }
        if let [0x40, 0x01, sub @ 0x10..=0x1F] = addr {
            return gs_block_to_part(sub - 0x10).map(Sc88ProParamId::VoiceReserve);
        }
        if let Some(spec) = global_spec_by_addr(addr) {
            return Some(spec.id);
        }
        match addr {
            [0x40, 0x03, cc @ 0x03..=0x16] => Some(Sc88ProParamId::EfxParam(cc - 2)),
            [0x40, bb @ 0x10..=0x1F, cc] => {
                let part = gs_block_to_part(bb & 0x0F)?;
                match cc {
                    0x17 => Some(Sc88ProParamId::PartPitchOffsetFine(part)),
                    0x1C => Some(if wire_val == 0 {
                        Sc88ProParamId::PartRandomPan(part)
                    } else {
                        Sc88ProParamId::PartPan(part)
                    }),
                    0x2A => Some(Sc88ProParamId::PartFineTune(part)),
                    0x40..=0x4B => Some(Sc88ProParamId::PartScaleTuning {
                        part,
                        note: cc - 0x40,
                    }),
                    _ => RxSwitch::from_addr_lsb(cc)
                        .map(|switch| Sc88ProParamId::PartRxSwitch { part, switch })
                        .or_else(|| {
                            part_spec_by_addr(PartGsSection::Patch, cc).map(|s| (s.make_id)(part))
                        }),
                }
            }
            [0x40, bb @ 0x20..=0x2F, cc] => {
                let part = gs_block_to_part(bb & 0x0F)?;
                let (source, dest) = PartModMatrix::decode_addr_lsb(cc)?;
                Some(Sc88ProParamId::PartModDepth { part, source, dest })
            }
            [0x40, bb @ 0x40..=0x4F, cc] => {
                let part = gs_block_to_part(bb & 0x0F)?;
                part_spec_by_addr(PartGsSection::Ext, cc).map(|s| (s.make_id)(part))
            }
            [0x41, bb @ 0x00..=0x1F, rr] if rr < 128 => {
                let field = DrumNoteField::from_addr_nibble(bb & 0x0F)?;
                Some(Sc88ProParamId::DrumNote {
                    map: (bb >> 4) & 0x01,
                    note: rr,
                    field,
                })
            }
            _ => None,
        }
    }

    /// Returns a non-empty human-readable label for every valid [`Sc88ProParamId`] in `state`.
    pub fn param_label(&self, state: &Sc88ProState, id: &Sc88ProParamId) -> Option<String> {
        if let Some((part, spec)) = part_spec_by_id(id) {
            return Some(format!("Part {} {}", part + 1, spec.label));
        }
        if let Some(spec) = global_spec_by_id(id) {
            return Some(spec.label.to_string());
        }
        use Sc88ProParamId::*;
        match *id {
            MasterTune => Some("Master Tune".to_string()),
            VoiceReserve(p) if p < 16 => Some(format!("Part {} Voice Reserve", p + 1)),
            PartPan(p) if p < 16 => Some(format!("Part {} Pan", p + 1)),
            PartRandomPan(p) if p < 16 => Some(format!("Part {} Random Pan", p + 1)),
            PartPitchBendRange(p) if p < 16 => Some(format!("Part {} Pitch Bend Range", p + 1)),
            PartFineTune(p) if p < 16 => Some(format!("Part {} Fine Tune", p + 1)),
            PartPitchOffsetFine(p) if p < 16 => Some(format!("Part {} Pitch Offset Fine", p + 1)),
            PartRxSwitch { part, switch } if part < 16 => {
                Some(format!("Part {} {}", part + 1, switch.label()))
            }
            PartPortamentoOn(p) if p < 16 => Some(format!("Part {} Portamento Switch", p + 1)),
            PartPortamentoTime(p) if p < 16 => Some(format!("Part {} Portamento Time", p + 1)),
            PartModDepth { part, source, dest } if part < 16 => Some(format!(
                "Part {} {} -> {}",
                part + 1,
                source.short_label(),
                dest.full_label()
            )),
            PartScaleTuning { part, note } if part < 16 && note < 12 => Some(format!(
                "Part {} Scale Tuning {}",
                part + 1,
                NOTE_NAMES[usize::from(note)]
            )),
            DrumNote { map, note, field } if map < 2 && note < 128 => {
                let inst = catalog()
                    .find_drum_note(note)
                    .map(|e| e.name.as_str())
                    .unwrap_or("Drum");
                Some(format!(
                    "Drum Map {} Note {} ({}) {}",
                    map + 1,
                    note,
                    inst,
                    field.label()
                ))
            }
            EfxParam(slot) if (1..=20).contains(&slot) => {
                let algo = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)?;
                let param = algo.parameters.iter().find(|p| p.param_index == slot)?;
                Some(format!("EFX {} ({})", param.param_index, param.name))
            }
            _ => None,
        }
    }

    /// Reads the raw 7-bit MIDI byte value of a per-part `Sc88ProParamId` from a single `PartState`.
    pub(super) fn get_part_param_raw(p: &PartState, id: &Sc88ProParamId) -> Option<u8> {
        use Sc88ProParamId::*;
        let val = match *id {
            PartRxChannel(_) => p.midi_channel,
            PartLevel(_) => p.level,
            PartPan(_) => p.pan.clamp(1, 127),
            PartRandomPan(_) => u8::from(p.random_pan),
            PartReverbSend(_) => p.reverb_send,
            PartChorusSend(_) => p.chorus_send,
            PartDelaySend(_) => p.delay_send,
            PartKeyShift(_) => p.key_shift,
            PartMonoPoly(_) => u8::from(p.poly_mode),
            PartPitchBendRange(_) => p.effective_bend_pitch(),
            PartFineTune(_) => p.fine_tune,
            PartPitchOffsetFine(_) => {
                let tenths = p.pitch_offset_fine_tenths.clamp(-120, 120);
                let norm = (f32::from(tenths + 120) / 240.0).clamp(0.0, 1.0);
                (norm * 127.0).round() as u8
            }
            PartVelSenseDepth(_) => p.vel_sense_depth,
            PartVelSenseOffset(_) => p.vel_sense_offset,
            PartKeyRangeLow(_) => p.key_range_low,
            PartKeyRangeHigh(_) => p.key_range_high,
            PartToneMap0Number(_) => p.tone_map0_number,
            PartRxSwitch { switch, .. } => u8::from(p.rx_filters.get(switch)),
            PartPortamentoOn(_) => u8::from(p.portamento_on),
            PartPortamentoTime(_) => p.portamento_time,
            PartVibratoRate(_) => p.vibrato_rate,
            PartVibratoDepth(_) => p.vibrato_depth,
            PartCutoff(_) => p.cutoff,
            PartResonance(_) => p.resonance,
            PartAttack(_) => p.attack,
            PartDecay(_) => p.decay,
            PartRelease(_) => p.release,
            PartVibratoDelay(_) => p.vibrato_delay,
            PartRhythmMap(_) => p.effective_rhythm_mode().as_u8(),
            PartEqEnabled(_) => u8::from(p.eq_enabled),
            PartOutputAssign(_) => p.output_assign,
            PartEfxEnabled(_) => u8::from(p.efx_enabled),
            PartCc1Controller(_) => p.mod_matrix.cc1_num,
            PartCc2Controller(_) => p.mod_matrix.cc2_num,
            PartModDepth { source, dest, .. } => {
                if source == ModSource::Bend && dest == ModDest::Pitch {
                    p.effective_bend_pitch()
                } else {
                    p.mod_matrix.get(source, dest)
                }
            }
            PartScaleTuning { note, .. } if note < 12 => {
                scale_cent_to_wire(p.scale_tuning[usize::from(note)])
            }
            _ => return None,
        };
        Some(val)
    }

    /// Reads the raw 7-bit MIDI byte value of `id` from `state`.
    pub fn get_param_raw(state: &Sc88ProState, id: &Sc88ProParamId) -> Option<u8> {
        if let Some(part) = id_part_index(id) {
            let p = state.parts.get(usize::from(part))?;
            return Self::get_part_param_raw(p, id);
        }
        use Sc88ProParamId::*;
        let val = match *id {
            VoiceReserve(p) => *state.system.voice_reserve.get(usize::from(p))?,
            DrumNote { map, note, field } if map < 2 && note < 128 => state
                .drum_maps
                .get(usize::from(map))?
                .get(&note)
                .and_then(|d| d.get(field))
                .unwrap_or_else(|| field.default_raw(note)),
            DrumNote { .. } => return None,

            MasterTune => {
                let norm = (f32::from(state.system.master_tune_tenths.clamp(-1000, 1000) + 1000)
                    / 2000.0)
                    .clamp(0.0, 1.0);
                (norm * 127.0).round() as u8
            }
            MasterVolume => state.system.master_volume,
            MasterKeyShift => state.system.master_key_shift,
            MasterPan => state.system.master_pan,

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

            PartRxChannel(_)
            | PartLevel(_)
            | PartPan(_)
            | PartRandomPan(_)
            | PartReverbSend(_)
            | PartChorusSend(_)
            | PartDelaySend(_)
            | PartKeyShift(_)
            | PartPitchBendRange(_)
            | PartFineTune(_)
            | PartPortamentoOn(_)
            | PartPortamentoTime(_)
            | PartVibratoRate(_)
            | PartVibratoDepth(_)
            | PartCutoff(_)
            | PartResonance(_)
            | PartAttack(_)
            | PartDecay(_)
            | PartRelease(_)
            | PartVibratoDelay(_)
            | PartRhythmMap(_)
            | PartEqEnabled(_)
            | PartOutputAssign(_)
            | PartEfxEnabled(_)
            | PartCc1Controller(_)
            | PartCc2Controller(_)
            | PartMonoPoly(_)
            | PartPitchOffsetFine(_)
            | PartVelSenseDepth(_)
            | PartVelSenseOffset(_)
            | PartKeyRangeLow(_)
            | PartKeyRangeHigh(_)
            | PartToneMap0Number(_)
            | PartRxSwitch { .. }
            | PartModDepth { .. }
            | PartScaleTuning { .. } => return None,
        };
        Some(val)
    }

    /// Mutates `state` for `id` with `clamped` raw value (no outbound MIDI emitted).
    pub(super) fn write_param_state(state: &mut Sc88ProState, id: Sc88ProParamId, clamped: u8) {
        if let Some(p) = id_part_index(&id) {
            if Self::write_part_param_on_slice(&mut state.parts, p, id, clamped) {
                return;
            }
        }
        use Sc88ProParamId::*;
        match id {
            DrumNote { map, note, field } => {
                state.drum_maps[usize::from(map)]
                    .get_mut_or_default(note)
                    .set(field, clamped);
            }

            MasterTune => {
                let norm = f32::from(clamped) / 127.0;
                state.system.master_tune_tenths =
                    ((norm * 2000.0).round() as i16 - 1000).clamp(-1000, 1000);
            }
            MasterVolume => state.system.master_volume = clamped,
            MasterKeyShift => state.system.master_key_shift = clamped,
            MasterPan => state.system.master_pan = clamped,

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
            VoiceReserve(p) => {
                set_voice_reserve_clamped(&mut state.system.voice_reserve, p, clamped);
            }
            _ => {}
        }
    }

    /// Writes a per-part [`Sc88ProParamId`] value onto either Group A or Group B part slice.
    pub(super) fn write_part_param_on_slice(
        parts: &mut [PartState; 16],
        part_idx: u8,
        id: Sc88ProParamId,
        clamped: u8,
    ) -> bool {
        if part_idx >= 16 {
            return false;
        }
        let idx = usize::from(part_idx);
        use Sc88ProParamId::*;
        match id {
            PartRxChannel(_) => parts[idx].midi_channel = clamped,
            PartLevel(_) => parts[idx].level = clamped,
            PartPan(_) => {
                parts[idx].pan = clamped;
                parts[idx].random_pan = false;
            }
            PartRandomPan(_) => {
                parts[idx].random_pan = clamped != 0;
                parts[idx].pan = parts[idx].pan.clamp(1, 127);
            }
            PartReverbSend(_) => parts[idx].reverb_send = clamped,
            PartChorusSend(_) => parts[idx].chorus_send = clamped,
            PartDelaySend(_) => parts[idx].delay_send = clamped,
            PartKeyShift(_) => parts[idx].key_shift = clamped,
            PartPitchBendRange(_) => {
                parts[idx].pitch_bend_range = clamped;
                parts[idx]
                    .mod_matrix
                    .set(ModSource::Bend, ModDest::Pitch, clamped);
            }
            PartCc1Controller(_) => parts[idx].mod_matrix.cc1_num = clamped,
            PartCc2Controller(_) => parts[idx].mod_matrix.cc2_num = clamped,
            PartModDepth { source, dest, .. } => {
                parts[idx].mod_matrix.set(source, dest, clamped);
                if source == ModSource::Bend && dest == ModDest::Pitch {
                    parts[idx].pitch_bend_range = clamped;
                }
            }
            PartScaleTuning { note, .. } => {
                parts[idx].scale_tuning[usize::from(note)] = wire_to_scale_cent(clamped);
            }
            PartFineTune(_) => parts[idx].fine_tune = clamped,
            PartMonoPoly(_) => parts[idx].poly_mode = clamped != 0,
            PartPitchOffsetFine(_) => {
                let norm = f32::from(clamped) / 127.0;
                parts[idx].pitch_offset_fine_tenths =
                    ((norm * 240.0).round() as i16 - 120).clamp(-120, 120);
            }
            PartVelSenseDepth(_) => parts[idx].vel_sense_depth = clamped,
            PartVelSenseOffset(_) => parts[idx].vel_sense_offset = clamped,
            PartKeyRangeLow(_) => parts[idx].key_range_low = clamped,
            PartKeyRangeHigh(_) => parts[idx].key_range_high = clamped,
            PartToneMap0Number(_) => parts[idx].tone_map0_number = clamped,
            PartRxSwitch { switch, .. } => parts[idx].rx_filters.set(switch, clamped != 0),
            PartPortamentoOn(_) => parts[idx].portamento_on = clamped != 0,
            PartPortamentoTime(_) => parts[idx].portamento_time = clamped,
            PartVibratoRate(_) => parts[idx].vibrato_rate = clamped,
            PartVibratoDepth(_) => parts[idx].vibrato_depth = clamped,
            PartCutoff(_) => parts[idx].cutoff = clamped,
            PartResonance(_) => parts[idx].resonance = clamped,
            PartAttack(_) => parts[idx].attack = clamped,
            PartDecay(_) => parts[idx].decay = clamped,
            PartRelease(_) => parts[idx].release = clamped,
            PartVibratoDelay(_) => parts[idx].vibrato_delay = clamped,
            PartRhythmMap(_) => parts[idx].set_rhythm_mode(RhythmMode::from_u8(clamped)),
            PartEqEnabled(_) => parts[idx].eq_enabled = clamped != 0,
            PartOutputAssign(_) => parts[idx].output_assign = clamped,
            PartEfxEnabled(_) => parts[idx].efx_enabled = clamped != 0,
            _ => return false,
        }
        true
    }

    pub(super) fn set_param_raw_internal(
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
            MasterTune => {
                Self::write_param_state(state, id, clamped);
                out.push(encode_master_tune(
                    state.port,
                    state.device_id,
                    state.system.master_tune_tenths,
                ));
                return;
            }
            VoiceReserve(_) => {
                Self::write_param_state(state, id, clamped);
                out.push(encode_voice_reserve(
                    state.port,
                    state.device_id,
                    &state.system.voice_reserve,
                ));
                return;
            }
            PartPitchOffsetFine(p) => {
                Self::write_param_state(state, id, clamped);
                out.push(encode_pitch_offset_fine(
                    state.port,
                    state.device_id,
                    p,
                    state.parts[usize::from(p)].pitch_offset_fine_tenths,
                ));
                return;
            }
            PartLevel(p) => {
                let prev_eff = Self::effective_part_level(state, p);
                Self::write_param_state(state, id, clamped);
                let eff = Self::effective_part_level(state, p);
                if eff != prev_eff {
                    if state.double_module_mode
                        && matches!(
                            id,
                            EqLowFreq
                                | EqLowGain
                                | EqHighFreq
                                | EqHighGain
                                | PartEqEnabled(_)
                                | PartOutputAssign(_)
                        )
                    {
                        Self::write_param_state(state, id, clamped);
                        return;
                    }

                    if let Some(addr) = Self::param_gs_address(&id) {
                        out.push(encode_gs_dt1(
                            state.port,
                            state.device_id,
                            addr,
                            &[eff],
                            true,
                        ));
                    }
                }
                return;
            }
            PartRandomPan(p) => {
                Self::write_param_state(state, id, clamped);
                let eff = state.parts[usize::from(p)].effective_pan_byte();
                if state.double_module_mode
                    && matches!(
                        id,
                        EqLowFreq
                            | EqLowGain
                            | EqHighFreq
                            | EqHighGain
                            | PartEqEnabled(_)
                            | PartOutputAssign(_)
                    )
                {
                    Self::write_param_state(state, id, clamped);
                    return;
                }

                if let Some(addr) = Self::param_gs_address(&id) {
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        addr,
                        &[eff],
                        true,
                    ));
                }
                return;
            }
            PartFineTune(_) => {
                Self::write_param_state(state, id, clamped);
                if state.double_module_mode
                    && matches!(
                        id,
                        EqLowFreq
                            | EqLowGain
                            | EqHighFreq
                            | EqHighGain
                            | PartEqEnabled(_)
                            | PartOutputAssign(_)
                    )
                {
                    Self::write_param_state(state, id, clamped);
                    return;
                }

                if let Some(addr) = Self::param_gs_address(&id) {
                    out.push(encode_gs_dt1(
                        state.port,
                        state.device_id,
                        addr,
                        &[clamped, 0x00],
                        true,
                    ));
                }
                return;
            }
            PartPortamentoOn(p) => {
                Self::write_param_state(state, id, clamped);
                let ch = state.parts[usize::from(p)].midi_channel;
                if ch < 16 {
                    out.push(encode_cc(
                        state.port,
                        ch,
                        65,
                        if clamped != 0 { 127 } else { 0 },
                    ));
                }
                return;
            }
            PartPortamentoTime(p) => {
                Self::write_param_state(state, id, clamped);
                let ch = state.parts[usize::from(p)].midi_channel;
                if ch < 16 {
                    out.push(encode_cc(state.port, ch, 5, clamped));
                }
                return;
            }
            _ => Self::write_param_state(state, id, clamped),
        }

        if state.double_module_mode
            && matches!(
                id,
                EqLowFreq
                    | EqLowGain
                    | EqHighFreq
                    | EqHighGain
                    | PartEqEnabled(_)
                    | PartOutputAssign(_)
            )
        {
            Self::write_param_state(state, id, clamped);
            return;
        }

        if let Some(addr) = Self::param_gs_address(&id) {
            let is_barrier = global_spec_by_id(&id).is_some_and(|s| s.is_barrier)
                || part_spec_by_id(&id).is_some_and(|(_, s)| s.is_barrier);
            out.push(encode_gs_dt1(
                state.port,
                state.device_id,
                addr,
                &[clamped],
                !is_barrier,
            ));
        }
    }
}
