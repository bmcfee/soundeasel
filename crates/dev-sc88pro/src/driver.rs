//! [`SynthDevice`] implementation for the Roland SC-88Pro.

use std::collections::BTreeSet;

use midi_host_core::{
    export_device_sync_syx, is_midi_realtime, IngestOutcome, OutboundQueue, SyncScope, SynthDevice,
};
use serde::{Deserialize, Serialize};

use crate::data::{catalog, ToneMap};
use crate::protocol::{
    advance_gs_address, drum_setup_addr, encode_bank_and_program, encode_cc, encode_gs_dt1,
    encode_gs_reset, encode_gs_rq1_on_port, gs_block_to_part, parse_gs_dt1, part_ctrl_addr_mid,
    part_ext_addr_mid, part_patch_addr_mid,
};
use crate::sc88pro_viz::{global_delay_center_ms, global_delay_ratio_multiplier};
use crate::state::{
    DrumNoteField, ModDest, ModSource, PartModMatrix, RhythmMode, Sc88ProState,
};

/// Typed parameter identifiers for the Roland SC-88Pro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Sc88ProParamId {
    // Per-part parameters (part: 0..=15)
    PartRxChannel(u8),
    PartLevel(u8),
    PartPan(u8),
    PartRandomPan(u8),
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
    PartCc1Controller(u8),
    PartCc2Controller(u8),
    PartModDepth {
        part: u8,
        source: ModSource,
        dest: ModDest,
    },
    /// Per-note Drum Setup parameter (`41 mX rr`, `map: 0..=1`, `note: 0..=127`).
    DrumNote {
        map: u8,
        note: u8,
        field: DrumNoteField,
    },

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

/// Scoped hardware pull / bulk-dump backup targets for the Roland SC-88Pro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Sc88ProPullScope {
    /// Live `40 xx xx` `RQ1` queries for Global Reverb, Chorus, Delay, 2-Band EQ, and EFX.
    SystemAndEfx,
    /// Live `40 xx xx` `RQ1` queries for the currently focused part (`selected_part`).
    ActivePartParams,
    /// Fast active-session pull (`SystemAndEfx` + all 16 Part Group A `40 xx xx` queries;
    /// bulk size `00 00 11` `16-part GS 2` when archiving).
    ActiveSession,
    /// 16-part GS 1 (`0C 00 00` / `00 00 10`, 72 packets incl. Drum Setup A).
    PartGroupA,
    /// ALL 2 (`0C 00 00` / `00 00 02`, 79 packets).
    All2,
    /// ALL 1 (`0C 00 00` / `00 00 01`, 143 packets).
    All1,
    /// ALL (`0C 00 00` / `00 00 00`, 301 packets, ~25s).
    All,
    /// User Tone Bank ALL (`0C 00 00` / `00 01 00`, 22 packets: #64 + #65).
    UserInstruments,
    /// User Tone Bank #64 (`0C 00 00` / `00 01 40`, 11 packets).
    UserInstruments64,
    /// User Tone Bank #65 (`0C 00 00` / `00 01 41`, 11 packets).
    UserInstruments65,
    /// User Drum Sets ALL (`0C 00 00` / `00 02 00`, 24 packets: #65 + #66).
    UserDrumSets,
    /// User Drum Set #65 (`0C 00 00` / `00 02 40`, 12 packets).
    UserDrumSet65,
    /// User Drum Set #66 (`0C 00 00` / `00 02 41`, 12 packets).
    UserDrumSet66,
    /// User Effects (`0C 00 00` / `00 03 00`, 16 packets).
    UserEffects,
    /// User Patches (`0C 00 00` / `00 04 00`, 96 packets).
    UserPatches,
}

impl Sc88ProPullScope {
    /// Returns the exact SC-88Pro manual `0C 00 00` Bulk Dump Request size bytes,
    /// or `None` for live individual-parameter `40 xx xx` scopes.
    #[inline]
    pub const fn bulk_size_bytes(self) -> Option<[u8; 3]> {
        match self {
            Self::All => Some([0x00, 0x00, 0x00]),
            Self::All1 => Some([0x00, 0x00, 0x01]),
            Self::All2 => Some([0x00, 0x00, 0x02]),
            Self::PartGroupA => Some([0x00, 0x00, 0x10]),
            Self::ActiveSession => Some([0x00, 0x00, 0x11]),
            Self::UserInstruments => Some([0x00, 0x01, 0x00]),
            Self::UserInstruments64 => Some([0x00, 0x01, 0x40]),
            Self::UserInstruments65 => Some([0x00, 0x01, 0x41]),
            Self::UserDrumSets => Some([0x00, 0x02, 0x00]),
            Self::UserDrumSet65 => Some([0x00, 0x02, 0x40]),
            Self::UserDrumSet66 => Some([0x00, 0x02, 0x41]),
            Self::UserEffects => Some([0x00, 0x03, 0x00]),
            Self::UserPatches => Some([0x00, 0x04, 0x00]),
            Self::SystemAndEfx | Self::ActivePartParams => None,
        }
    }

    /// Expected `DT1` packet count from the SC-88Pro manual Bulk Dump table (p.205).
    #[inline]
    pub const fn expected_packets(self) -> Option<usize> {
        match self {
            Self::All => Some(301),
            Self::All1 => Some(143),
            Self::All2 => Some(79),
            Self::PartGroupA => Some(72),
            Self::ActiveSession => Some(40),
            Self::UserInstruments => Some(22),
            Self::UserInstruments64 | Self::UserInstruments65 => Some(11),
            Self::UserDrumSets => Some(24),
            Self::UserDrumSet65 | Self::UserDrumSet66 => Some(12),
            Self::UserEffects => Some(16),
            Self::UserPatches => Some(96),
            Self::SystemAndEfx | Self::ActivePartParams => None,
        }
    }

    /// Human-readable scope label for UI menus and status pills.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SystemAndEfx => "Global FX + EFX",
            Self::ActivePartParams => "Active Part",
            Self::ActiveSession => "Active Session (Part A + FX)",
            Self::PartGroupA => "16-part GS 1 (Part A + Drums)",
            Self::All2 => "ALL 2 (System + A/B)",
            Self::All1 => "ALL 1 (System + A/B + Drums)",
            Self::All => "ALL (Full Backup)",
            Self::UserInstruments => "User Instruments (256)",
            Self::UserInstruments64 => "User Instruments #64",
            Self::UserInstruments65 => "User Instruments #65",
            Self::UserDrumSets => "User Drum Sets (2)",
            Self::UserDrumSet65 => "User Drum Set #65",
            Self::UserDrumSet66 => "User Drum Set #66",
            Self::UserEffects => "User Effects (64)",
            Self::UserPatches => "User Patches (16)",
        }
    }

    /// Filesystem-safe slug used in `.syx` archive filenames.
    #[inline]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::SystemAndEfx => "system_efx",
            Self::ActivePartParams => "active_part",
            Self::ActiveSession => "active_session",
            Self::PartGroupA => "part_group_a",
            Self::All2 => "all2",
            Self::All1 => "all1",
            Self::All => "all",
            Self::UserInstruments => "user_instruments",
            Self::UserInstruments64 => "user_instruments_64",
            Self::UserInstruments65 => "user_instruments_65",
            Self::UserDrumSets => "user_drum_sets",
            Self::UserDrumSet65 => "user_drum_set_65",
            Self::UserDrumSet66 => "user_drum_set_66",
            Self::UserEffects => "user_efx",
            Self::UserPatches => "user_patches",
        }
    }
}

/// High-level edit commands for the Roland SC-88Pro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sc88ProCmd {
    /// Emit GS Reset (`F0 41 <dev> 42 12 40 00 7F 00 41 F7`) and reset state to defaults.
    GsReset,
    /// Request a live hardware pull for `scope` (`40 xx xx` live query or `0C 00 00` bulk request).
    RequestBulkScope(Sc88ProPullScope),
    /// Arm raw `.syx` capture and send the `0C 00 00` Bulk Dump Request for `scope`.
    StartRawSyxArchive(Sc88ProPullScope),
    /// Toggle System Mode (`00 00 7F`: `false` = MODE-1 Single Module, `true` = MODE-2 Double Module).
    SetDoubleModuleMode(bool),
    /// Toggle whether incoming `DT1` SysEx accepts any Roland Device ID (`true`) or only `state.device_id`.
    SetOmniDeviceRx(bool),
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
    /// Toggle per-part EQ On/Off for `part` (`40 4x 20`).
    SetPartEqEnabled {
        part: u8,
        enabled: bool,
    },
    /// Toggle explicit Random Pan for `part` (`40 1x 1C = 0x00` vs stored `pan`).
    SetPartRandomPan {
        part: u8,
        enabled: bool,
    },
    /// Reset a part's 6x11 Modulation Matrix and CC1/CC2 controller numbers to GS Reset defaults.
    ResetPartModMatrix {
        part: u8,
    },
    /// Set per-part Rhythm Mode (`40 1x 15`: Normal, Drum Map 1, Drum Map 2).
    SetPartRhythmMode {
        part: u8,
        mode: RhythmMode,
    },
    /// Select the focused `(map, note)` in the Drum Editor and context encoder bank.
    SelectDrumNote {
        map: u8,
        note: u8,
    },
    /// Clear sparse overrides for a single drum note (`note`) in `map` (`0..=1`) and restore defaults on hardware.
    ResetDrumNote {
        map: u8,
        note: u8,
    },
    /// Clear all sparse drum note overrides in `map` (`0..=1`) and restore defaults on hardware.
    ResetDrumMap(u8),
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

    /// Exports `state` as a standard binary `.syx` SysEx buffer (optionally prefixed with GS Reset).
    pub fn export_syx(state: &Sc88ProState, include_reset: bool) -> Vec<u8> {
        export_device_sync_syx(&Self, state, include_reset)
    }

    fn enqueue_rq1(
        state: &Sc88ProState,
        addr: [u8; 3],
        size: [u8; 3],
        post_delay_ms: u32,
        out: &mut OutboundQueue,
    ) {
        let pkt = encode_gs_rq1_on_port(state.port, state.device_id, addr, size)
            .with_post_delay_ms(post_delay_ms);
        out.push(pkt);
    }

    fn enqueue_system_and_efx_rq1(state: &Sc88ProState, out: &mut OutboundQueue) {
        Self::enqueue_rq1(state, [0x40, 0x01, 0x30], [0x00, 0x00, 0x06], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x37], [0x00, 0x00, 0x01], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x38], [0x00, 0x00, 0x09], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x01, 0x50], [0x00, 0x00, 0x0B], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x02, 0x00], [0x00, 0x00, 0x04], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x03, 0x00], [0x00, 0x00, 0x02], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x03, 0x03], [0x00, 0x00, 0x17], 15, out);
        Self::enqueue_rq1(state, [0x40, 0x03, 0x1B], [0x00, 0x00, 0x05], 15, out);
    }

    fn enqueue_part_rq1(state: &Sc88ProState, part: u8, out: &mut OutboundQueue) {
        if part >= 16 {
            return;
        }
        let mid = part_patch_addr_mid(part);
        let ctrl = part_ctrl_addr_mid(part);
        let ext = part_ext_addr_mid(part);
        Self::enqueue_rq1(state, [0x40, mid, 0x00], [0x00, 0x00, 0x03], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x15], [0x00, 0x00, 0x02], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x19], [0x00, 0x00, 0x01], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x1C], [0x00, 0x00, 0x01], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x1F], [0x00, 0x00, 0x02], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x21], [0x00, 0x00, 0x02], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x2A], [0x00, 0x00, 0x03], 15, out);
        Self::enqueue_rq1(state, [0x40, mid, 0x30], [0x00, 0x00, 0x08], 15, out);
        for &src in &ModSource::ALL {
            Self::enqueue_rq1(
                state,
                [0x40, ctrl, src.addr_base()],
                [0x00, 0x00, 0x0B],
                15,
                out,
            );
        }
        Self::enqueue_rq1(state, [0x40, ext, 0x00], [0x00, 0x00, 0x01], 15, out);
        Self::enqueue_rq1(state, [0x40, ext, 0x20], [0x00, 0x00, 0x03], 15, out);
    }

    /// Enqueues `RQ1` (`11H`) messages for the requested [`Sc88ProPullScope`].
    pub fn request_scope(
        state: &Sc88ProState,
        scope: Sc88ProPullScope,
        archive_capture: bool,
        out: &mut OutboundQueue,
    ) {
        if archive_capture {
            let size = scope.bulk_size_bytes().unwrap_or([0x00, 0x00, 0x11]);
            state
                .syx_capture
                .arm(scope.label(), scope.expected_packets());
            out.push(encode_gs_rq1_on_port(
                state.port,
                state.device_id,
                [0x0C, 0x00, 0x00],
                size,
            ));
            return;
        }

        match scope {
            Sc88ProPullScope::SystemAndEfx => {
                Self::enqueue_system_and_efx_rq1(state, out);
            }
            Sc88ProPullScope::ActivePartParams => {
                Self::enqueue_part_rq1(state, state.selected_part.min(15), out);
            }
            Sc88ProPullScope::ActiveSession => {
                Self::enqueue_system_and_efx_rq1(state, out);
                for p in 0u8..16u8 {
                    Self::enqueue_part_rq1(state, p, out);
                }
            }
            other => {
                if let Some(size) = other.bulk_size_bytes() {
                    state
                        .syx_capture
                        .arm(other.label(), other.expected_packets());
                    out.push(encode_gs_rq1_on_port(
                        state.port,
                        state.device_id,
                        [0x0C, 0x00, 0x00],
                        size,
                    ));
                }
            }
        }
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
            PartPan(p) if p < 16 => (1, 127),
            PartLevel(p) | PartReverbSend(p) | PartChorusSend(p)
            | PartDelaySend(p) | PartFineTune(p) | PartPortamentoTime(p)
            | PartVibratoRate(p) | PartVibratoDepth(p) | PartCutoff(p) | PartResonance(p)
            | PartAttack(p) | PartDecay(p) | PartRelease(p) | PartVibratoDelay(p)
                if p < 16 =>
            {
                (0, 127)
            }
            PartKeyShift(p) if p < 16 => (0x28, 0x58),
            PartPitchBendRange(p) if p < 16 => (0x40, 0x58),
            PartRandomPan(p) | PartPortamentoOn(p) | PartEqEnabled(p) | PartEfxEnabled(p)
                if p < 16 =>
            {
                (0, 1)
            }
            PartRhythmMap(p) if p < 16 => (0, 2),
            PartOutputAssign(p) if p < 16 => (0, 3),
            PartCc1Controller(p) | PartCc2Controller(p) if p < 16 => (0, 95),
            PartModDepth { part, source, dest } if part < 16 => {
                PartModMatrix::bounds(source, dest)
            }
            DrumNote { map, note, field } if map < 2 && note < 128 => field.bounds(),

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
            PartPan(p) => state.parts.get(usize::from(p))?.pan.clamp(1, 127),
            PartRandomPan(p) => u8::from(state.parts.get(usize::from(p))?.random_pan),
            PartReverbSend(p) => state.parts.get(usize::from(p))?.reverb_send,
            PartChorusSend(p) => state.parts.get(usize::from(p))?.chorus_send,
            PartDelaySend(p) => state.parts.get(usize::from(p))?.delay_send,
            PartKeyShift(p) => state.parts.get(usize::from(p))?.key_shift,
            PartPitchBendRange(p) => state.parts.get(usize::from(p))?.effective_bend_pitch(),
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
            PartRhythmMap(p) => state.parts.get(usize::from(p))?.effective_rhythm_mode().as_u8(),
            PartEqEnabled(p) => u8::from(state.parts.get(usize::from(p))?.eq_enabled),
            PartOutputAssign(p) => state.parts.get(usize::from(p))?.output_assign,
            PartEfxEnabled(p) => u8::from(state.parts.get(usize::from(p))?.efx_enabled),
            PartCc1Controller(p) => state.parts.get(usize::from(p))?.mod_matrix.cc1_num,
            PartCc2Controller(p) => state.parts.get(usize::from(p))?.mod_matrix.cc2_num,
            PartModDepth { part, source, dest } => {
                let p = state.parts.get(usize::from(part))?;
                if source == ModSource::Bend && dest == ModDest::Pitch {
                    p.effective_bend_pitch()
                } else {
                    p.mod_matrix.get(source, dest)
                }
            }
            DrumNote { map, note, field } if map < 2 && note < 128 => state
                .drum_maps
                .get(usize::from(map))?
                .get(&note)
                .and_then(|d| d.get(field))
                .unwrap_or_else(|| field.default_raw(note)),
            DrumNote { .. } => return None,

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
            PartPan(p) | PartRandomPan(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x1C],
            PartCc1Controller(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x1F],
            PartCc2Controller(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x20],
            PartReverbSend(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x22],
            PartChorusSend(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x21],
            PartDelaySend(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x2C],
            PartKeyShift(p) if p < 16 => [0x40, part_patch_addr_mid(p), 0x16],
            PartPitchBendRange(p) if p < 16 => [0x40, part_ctrl_addr_mid(p), 0x10],
            PartModDepth { part, source, dest } if part < 16 => [
                0x40,
                part_ctrl_addr_mid(part),
                PartModMatrix::addr_lsb(source, dest),
            ],
            DrumNote { map, note, field } if map < 2 && note < 128 => {
                drum_setup_addr(map, field.addr_nibble(), note)
            }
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
            PartPan(p) => {
                let part = &mut state.parts[usize::from(p)];
                part.pan = clamped;
                part.random_pan = false;
            }
            PartRandomPan(p) => {
                let part = &mut state.parts[usize::from(p)];
                part.random_pan = clamped != 0;
                part.pan = part.pan.clamp(1, 127);
                let eff = part.effective_pan_byte();
                out.push(encode_gs_dt1(
                    state.port,
                    state.device_id,
                    [0x40, part_patch_addr_mid(p), 0x1C],
                    &[eff],
                    true,
                ));
                return;
            }
            PartReverbSend(p) => state.parts[usize::from(p)].reverb_send = clamped,
            PartChorusSend(p) => state.parts[usize::from(p)].chorus_send = clamped,
            PartDelaySend(p) => state.parts[usize::from(p)].delay_send = clamped,
            PartKeyShift(p) => state.parts[usize::from(p)].key_shift = clamped,
            PartPitchBendRange(p) => {
                let part = &mut state.parts[usize::from(p)];
                part.pitch_bend_range = clamped;
                part.mod_matrix.set(ModSource::Bend, ModDest::Pitch, clamped);
            }
            PartCc1Controller(p) => state.parts[usize::from(p)].mod_matrix.cc1_num = clamped,
            PartCc2Controller(p) => state.parts[usize::from(p)].mod_matrix.cc2_num = clamped,
            PartModDepth { part, source, dest } => {
                let p_state = &mut state.parts[usize::from(part)];
                p_state.mod_matrix.set(source, dest, clamped);
                if source == ModSource::Bend && dest == ModDest::Pitch {
                    p_state.pitch_bend_range = clamped;
                }
            }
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
            PartRhythmMap(p) => state.parts[usize::from(p)].set_rhythm_mode(RhythmMode::from_u8(clamped)),
            PartEqEnabled(p) => state.parts[usize::from(p)].eq_enabled = clamped != 0,
            PartOutputAssign(p) => state.parts[usize::from(p)].output_assign = clamped,
            PartEfxEnabled(p) => state.parts[usize::from(p)].efx_enabled = clamped != 0,
            DrumNote { map, note, field } => {
                state.drum_maps[usize::from(map)]
                    .entry(note)
                    .or_default()
                    .set(field, clamped);
            }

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
        let rhythm_changed = p.effective_rhythm_mode() != fp.effective_rhythm_mode();
        if rhythm_changed {
            Self::emit_dt1_always(
                to,
                [0x40, mid, 0x15],
                p.effective_rhythm_mode().as_u8(),
                false,
                out,
            );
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
        Self::emit_dt1_if_diff(
            to,
            [0x40, mid, 0x1C],
            p.effective_pan_byte(),
            fp.effective_pan_byte(),
            out,
        );
        Self::emit_dt1_if_diff(
            to,
            [0x40, mid, 0x1F],
            p.mod_matrix.cc1_num,
            fp.mod_matrix.cc1_num,
            out,
        );
        Self::emit_dt1_if_diff(
            to,
            [0x40, mid, 0x20],
            p.mod_matrix.cc2_num,
            fp.mod_matrix.cc2_num,
            out,
        );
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
        for src in ModSource::ALL {
            for dst in ModDest::ALL {
                let to_v = if src == ModSource::Bend && dst == ModDest::Pitch {
                    p.effective_bend_pitch()
                } else {
                    p.mod_matrix.get(src, dst)
                };
                let from_v = if src == ModSource::Bend && dst == ModDest::Pitch {
                    fp.effective_bend_pitch()
                } else {
                    fp.mod_matrix.get(src, dst)
                };
                Self::emit_dt1_if_diff(
                    to,
                    [0x40, ctrl, PartModMatrix::addr_lsb(src, dst)],
                    to_v,
                    from_v,
                    out,
                );
            }
        }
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

    /// Formats a human-readable value string for `id` in `state`.
    pub fn format_param_value(&self, state: &Sc88ProState, id: &Sc88ProParamId) -> Option<String> {
        let raw = Self::get_param_raw(state, id)?;
        use Sc88ProParamId::*;
        let formatted = match *id {
            PartRxChannel(_) => {
                if raw < 16 {
                    format!("Ch {}", raw + 1)
                } else {
                    "OFF".to_string()
                }
            }
            PartLevel(_) | PartReverbSend(_) | PartChorusSend(_) | PartDelaySend(_)
            | PartPortamentoTime(_) | ReverbLevel | ReverbTime | ReverbDelayFeedback
            | ChorusLevel | ChorusFeedback | ChorusDelay | ChorusRate | ChorusDepth
            | ChorusSendToReverb | ChorusSendToDelay | DelayLevelCenter | DelayLevelLeft
            | DelayLevelRight | DelayLevel | DelaySendToReverb | EfxSendToReverb
            | EfxSendToChorus | EfxSendToDelay => format!("{raw}"),
            PartPan(_) => match raw {
                1..=63 => format!("L{}", 64 - raw),
                64 => "C".to_string(),
                65..=127 => format!("R{}", raw - 64),
                _ => "RND".to_string(),
            },
            PartRandomPan(_) => {
                if raw != 0 {
                    "RND".to_string()
                } else {
                    "Normal".to_string()
                }
            }
            PartKeyShift(_) => format!("{:+} st", i32::from(raw) - 64),
            PartPitchBendRange(_) => format!("{} st", i32::from(raw) - 64),
            PartFineTune(_) => {
                let cents = ((f32::from(raw) - 64.0) * (100.0 / 64.0)).round() as i32;
                format!("{cents:+} ct")
            }
            PartPortamentoOn(_) | PartEqEnabled(_) | PartEfxEnabled(_) | EfxSendEqSwitch => {
                if raw != 0 {
                    "ON".to_string()
                } else {
                    "OFF".to_string()
                }
            }
            PartVibratoRate(_)
            | PartVibratoDepth(_)
            | PartCutoff(_)
            | PartResonance(_)
            | PartAttack(_)
            | PartDecay(_)
            | PartRelease(_)
            | PartVibratoDelay(_)
            | DelayFeedback => format!("{:+}", i32::from(raw) - 64),
            PartRhythmMap(_) => match raw {
                0 => "OFF".to_string(),
                1 => "Map 1".to_string(),
                _ => "Map 2".to_string(),
            },
            PartOutputAssign(_) => match raw {
                0 => "OUT-1".to_string(),
                1 => "OUT-2".to_string(),
                2 => "OUT-2L".to_string(),
                _ => "OUT-2R".to_string(),
            },
            PartCc1Controller(_) | PartCc2Controller(_) => format!("CC#{raw:02}"),
            PartModDepth { source, dest, .. } => {
                PartModMatrix::format_cell_value(source, dest, raw)
            }
            DrumNote { field, .. } => match field {
                DrumNoteField::PitchCoarse => {
                    const NAMES: [&str; 12] = [
                        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
                    ];
                    let oct = (i32::from(raw) / 12) - 1;
                    format!("{raw} ({}{oct})", NAMES[usize::from(raw % 12)])
                }
                DrumNoteField::AssignGroup => {
                    if raw == 0 {
                        "Off".to_string()
                    } else {
                        format!("EXC{raw}")
                    }
                }
                DrumNoteField::Pan => match raw {
                    0 => "RND".to_string(),
                    1..=63 => format!("L{}", 64 - raw),
                    64 => "C".to_string(),
                    65..=127 => format!("R{}", raw - 64),
                    _ => "R63".to_string(),
                },
                DrumNoteField::RxNoteOff => {
                    if raw != 0 {
                        "Gate".to_string()
                    } else {
                        "1-Shot".to_string()
                    }
                }
                DrumNoteField::RxNoteOn => {
                    if raw != 0 {
                        "ON".to_string()
                    } else {
                        "MUTE".to_string()
                    }
                }
                DrumNoteField::Level
                | DrumNoteField::ReverbSend
                | DrumNoteField::ChorusSend
                | DrumNoteField::DelaySend => format!("{raw}"),
            },
            ReverbMacro | ReverbCharacter => match raw {
                0 => "Room 1",
                1 => "Room 2",
                2 => "Room 3",
                3 => "Hall 1",
                4 => "Hall 2",
                5 => "Plate",
                6 => "Delay",
                _ => "Panning Delay",
            }
            .to_string(),
            ReverbPreLpf | ChorusPreLpf | DelayPreLpf => format!("{raw}"),
            ReverbPredelayTime => format!("{raw} ms"),
            ChorusMacro => match raw {
                0 => "Chorus 1",
                1 => "Chorus 2",
                2 => "Chorus 3",
                3 => "Chorus 4",
                4 => "Feedback Chorus",
                5 => "Flanger",
                6 => "Short Delay",
                _ => "Short Delay (FB)",
            }
            .to_string(),
            DelayMacro => match raw {
                0 => "Delay 1",
                1 => "Delay 2",
                2 => "Delay 3",
                3 => "Delay 4",
                4 => "Pan Delay 1",
                5 => "Pan Delay 2",
                6 => "Pan Delay 3",
                7 => "Pan Delay 4",
                8 => "Delay to Reverb",
                _ => "Pan Repeat",
            }
            .to_string(),
            DelayTimeCenter => format!("{:.1} ms", global_delay_center_ms(raw)),
            DelayTimeRatioLeft | DelayTimeRatioRight => {
                format!("{:.0}%", global_delay_ratio_multiplier(raw) * 100.0)
            }
            EqLowFreq => {
                if raw == 0 {
                    "200 Hz".to_string()
                } else {
                    "400 Hz".to_string()
                }
            }
            EqHighFreq => {
                if raw == 0 {
                    "3 kHz".to_string()
                } else {
                    "6 kHz".to_string()
                }
            }
            EqLowGain | EqHighGain => format!("{:+} dB", i32::from(raw) - 64),
            EfxParam(slot) => {
                if let Some(algo) =
                    catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
                {
                    if let Some(param) = algo.parameters.iter().find(|p| p.param_index == slot) {
                        return Some(crate::ui::format_efx_value(param, raw));
                    }
                }
                format!("{raw}")
            }
            EfxControlSource1 | EfxControlSource2 => match raw {
                0 => "Off".to_string(),
                1..=95 => format!("CC#{raw:02}"),
                96 => "CAf".to_string(),
                97 => "Bend".to_string(),
                _ => format!("{raw}"),
            },
            EfxControlDepth1 | EfxControlDepth2 => {
                let pct = (((f32::from(raw) - 64.0) / 64.0) * 100.0).round() as i32;
                format!("{pct:+}%")
            }
        };
        Some(formatted)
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

    fn supports_hardware_pull(&self) -> bool {
        true
    }

    fn request_hardware_state(&self, state: &Self::State, out: &mut OutboundQueue) {
        Self::request_scope(state, Sc88ProPullScope::ActiveSession, false, out);
    }

    fn ingest_hardware_midi(
        &self,
        state: &mut Self::State,
        _port: u8,
        raw_msg: &[u8],
    ) -> IngestOutcome<Self::ParamId> {
        if raw_msg.is_empty() || is_midi_realtime(raw_msg) || raw_msg[0] >= 0xF8 {
            return IngestOutcome::Ignored;
        }

        // 1. Roland GS DT1 SysEx ingestion (strict zero-echo)
        if raw_msg[0] == 0xF0 {
            let Some(dt1) = parse_gs_dt1(raw_msg) else {
                return IngestOutcome::Ignored;
            };
            if !state.omni_device_rx && dt1.device_id != state.device_id {
                return IngestOutcome::Ignored;
            }
            let is_bulk_addr = matches!(
                dt1.addr[0],
                0x08 | 0x28 | 0x29 | 0x2A | 0x2B | 0x48 | 0x49 | 0x58 | 0x59
            );
            state.syx_capture.record_dt1_frame(raw_msg, is_bulk_addr);
            if is_bulk_addr {
                return IngestOutcome::Partial;
            }

            let mut mutated = false;
            let mut single_touched: Option<Sc88ProParamId> = None;
            let mut multi_param = dt1.data.len() > 1;

            for (offset, &raw_val) in dt1.data.iter().take(128).enumerate() {
                let Some(addr) = advance_gs_address(dt1.addr, offset) else {
                    break;
                };
                let val = raw_val & 0x7F;
                match addr {
                    // System Mode Set (00 00 7F): 0 = MODE-1, 1 = MODE-2 Double Module
                    [0x00, 0x00, 0x7F] => {
                        state.double_module_mode = val != 0;
                        mutated = true;
                        multi_param = true;
                    }
                    // GS Reset (40 00 7F = 00)
                    [0x40, 0x00, 0x7F] if val == 0 => {
                        self.reset_state(state);
                        mutated = true;
                        multi_param = true;
                    }
                    // Global Reverb (40 01 30..37)
                    [0x40, 0x01, cc @ 0x30..=0x37] => {
                        let pid = match cc {
                            0x30 => {
                                state.reverb.r#macro = val;
                                Some(Sc88ProParamId::ReverbMacro)
                            }
                            0x31 => {
                                state.reverb.character = val;
                                Some(Sc88ProParamId::ReverbCharacter)
                            }
                            0x32 => {
                                state.reverb.pre_lpf = val;
                                Some(Sc88ProParamId::ReverbPreLpf)
                            }
                            0x33 => {
                                state.reverb.level = val;
                                Some(Sc88ProParamId::ReverbLevel)
                            }
                            0x34 => {
                                state.reverb.time = val;
                                Some(Sc88ProParamId::ReverbTime)
                            }
                            0x35 => {
                                state.reverb.delay_feedback = val;
                                Some(Sc88ProParamId::ReverbDelayFeedback)
                            }
                            0x37 => {
                                state.reverb.predelay_time = val;
                                Some(Sc88ProParamId::ReverbPredelayTime)
                            }
                            _ => None,
                        };
                        if let Some(id) = pid {
                            single_touched = Some(id);
                            mutated = true;
                        }
                    }
                    // Global Chorus (40 01 38..40)
                    [0x40, 0x01, cc @ 0x38..=0x40] => {
                        let id = match cc {
                            0x38 => {
                                state.chorus.r#macro = val;
                                Sc88ProParamId::ChorusMacro
                            }
                            0x39 => {
                                state.chorus.pre_lpf = val;
                                Sc88ProParamId::ChorusPreLpf
                            }
                            0x3A => {
                                state.chorus.level = val;
                                Sc88ProParamId::ChorusLevel
                            }
                            0x3B => {
                                state.chorus.feedback = val;
                                Sc88ProParamId::ChorusFeedback
                            }
                            0x3C => {
                                state.chorus.delay = val;
                                Sc88ProParamId::ChorusDelay
                            }
                            0x3D => {
                                state.chorus.rate = val;
                                Sc88ProParamId::ChorusRate
                            }
                            0x3E => {
                                state.chorus.depth = val;
                                Sc88ProParamId::ChorusDepth
                            }
                            0x3F => {
                                state.chorus.send_to_reverb = val;
                                Sc88ProParamId::ChorusSendToReverb
                            }
                            _ => {
                                state.chorus.send_to_delay = val;
                                Sc88ProParamId::ChorusSendToDelay
                            }
                        };
                        single_touched = Some(id);
                        mutated = true;
                    }
                    // Global Delay (40 01 50..5A)
                    [0x40, 0x01, cc @ 0x50..=0x5A] => {
                        let id = match cc {
                            0x50 => {
                                state.delay.r#macro = val;
                                Sc88ProParamId::DelayMacro
                            }
                            0x51 => {
                                state.delay.pre_lpf = val;
                                Sc88ProParamId::DelayPreLpf
                            }
                            0x52 => {
                                state.delay.time_center = val;
                                Sc88ProParamId::DelayTimeCenter
                            }
                            0x53 => {
                                state.delay.time_ratio_left = val;
                                Sc88ProParamId::DelayTimeRatioLeft
                            }
                            0x54 => {
                                state.delay.time_ratio_right = val;
                                Sc88ProParamId::DelayTimeRatioRight
                            }
                            0x55 => {
                                state.delay.level_center = val;
                                Sc88ProParamId::DelayLevelCenter
                            }
                            0x56 => {
                                state.delay.level_left = val;
                                Sc88ProParamId::DelayLevelLeft
                            }
                            0x57 => {
                                state.delay.level_right = val;
                                Sc88ProParamId::DelayLevelRight
                            }
                            0x58 => {
                                state.delay.level = val;
                                Sc88ProParamId::DelayLevel
                            }
                            0x59 => {
                                state.delay.feedback = val;
                                Sc88ProParamId::DelayFeedback
                            }
                            _ => {
                                state.delay.send_to_reverb = val;
                                Sc88ProParamId::DelaySendToReverb
                            }
                        };
                        single_touched = Some(id);
                        mutated = true;
                    }
                    // Global 2-Band EQ (40 02 00..03)
                    [0x40, 0x02, cc @ 0x00..=0x03] => {
                        let id = match cc {
                            0x00 => {
                                state.eq.low_freq = val;
                                Sc88ProParamId::EqLowFreq
                            }
                            0x01 => {
                                state.eq.low_gain = val;
                                Sc88ProParamId::EqLowGain
                            }
                            0x02 => {
                                state.eq.high_freq = val;
                                Sc88ProParamId::EqHighFreq
                            }
                            _ => {
                                state.eq.high_gain = val;
                                Sc88ProParamId::EqHighGain
                            }
                        };
                        single_touched = Some(id);
                        mutated = true;
                    }
                    // Insertion Effect (40 03 00..1F)
                    [0x40, 0x03, cc] => match cc {
                        0x00 => {
                            state.efx.type_msb = val;
                            mutated = true;
                            multi_param = true;
                        }
                        0x01 => {
                            state.efx.type_lsb = val;
                            state.efx.params = [0u8; 20];
                            if let Some(algo) =
                                catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
                            {
                                for param in &algo.parameters {
                                    if (1..=20).contains(&param.param_index) {
                                        state.efx.params[usize::from(param.param_index - 1)] =
                                            param.default;
                                    }
                                }
                            }
                            mutated = true;
                            multi_param = true;
                        }
                        0x03..=0x16 => {
                            let slot = cc - 2;
                            state.efx.params[usize::from(slot - 1)] = val;
                            single_touched = Some(Sc88ProParamId::EfxParam(slot));
                            mutated = true;
                        }
                        0x17 => {
                            state.efx.send_to_reverb = val;
                            single_touched = Some(Sc88ProParamId::EfxSendToReverb);
                            mutated = true;
                        }
                        0x18 => {
                            state.efx.send_to_chorus = val;
                            single_touched = Some(Sc88ProParamId::EfxSendToChorus);
                            mutated = true;
                        }
                        0x19 => {
                            state.efx.send_to_delay = val;
                            single_touched = Some(Sc88ProParamId::EfxSendToDelay);
                            mutated = true;
                        }
                        0x1B => {
                            state.efx.control_source_1 = val;
                            single_touched = Some(Sc88ProParamId::EfxControlSource1);
                            mutated = true;
                        }
                        0x1C => {
                            state.efx.control_depth_1 = val;
                            single_touched = Some(Sc88ProParamId::EfxControlDepth1);
                            mutated = true;
                        }
                        0x1D => {
                            state.efx.control_source_2 = val;
                            single_touched = Some(Sc88ProParamId::EfxControlSource2);
                            mutated = true;
                        }
                        0x1E => {
                            state.efx.control_depth_2 = val;
                            single_touched = Some(Sc88ProParamId::EfxControlDepth2);
                            mutated = true;
                        }
                        0x1F => {
                            state.efx.send_eq_switch = val != 0;
                            single_touched = Some(Sc88ProParamId::EfxSendEqSwitch);
                            mutated = true;
                        }
                        _ => {}
                    },
                    // Patch Part Group A (40 1x xx)
                    [0x40, bb @ 0x10..=0x1F, cc] => {
                        if let Some(part_idx) = gs_block_to_part(bb & 0x0F) {
                            let p = &mut state.parts[usize::from(part_idx)];
                            let pid = match cc {
                                0x00 => {
                                    p.bank_msb = val;
                                    multi_param = true;
                                    None
                                }
                                0x01 => {
                                    p.program = val;
                                    multi_param = true;
                                    None
                                }
                                0x02 => {
                                    p.midi_channel = val.min(16);
                                    Some(Sc88ProParamId::PartRxChannel(part_idx))
                                }
                                0x15 => {
                                    p.set_rhythm_mode(RhythmMode::from_u8(val.min(2)));
                                    Some(Sc88ProParamId::PartRhythmMap(part_idx))
                                }
                                0x16 => {
                                    p.key_shift = val;
                                    Some(Sc88ProParamId::PartKeyShift(part_idx))
                                }
                                0x19 => {
                                    p.level = val;
                                    Some(Sc88ProParamId::PartLevel(part_idx))
                                }
                                0x1C => {
                                    if val == 0 {
                                        p.random_pan = true;
                                        Some(Sc88ProParamId::PartRandomPan(part_idx))
                                    } else {
                                        p.random_pan = false;
                                        p.pan = val;
                                        Some(Sc88ProParamId::PartPan(part_idx))
                                    }
                                }
                                0x1F => {
                                    p.mod_matrix.cc1_num = val.min(95);
                                    Some(Sc88ProParamId::PartCc1Controller(part_idx))
                                }
                                0x20 => {
                                    p.mod_matrix.cc2_num = val.min(95);
                                    Some(Sc88ProParamId::PartCc2Controller(part_idx))
                                }
                                0x21 => {
                                    p.chorus_send = val;
                                    Some(Sc88ProParamId::PartChorusSend(part_idx))
                                }
                                0x22 => {
                                    p.reverb_send = val;
                                    Some(Sc88ProParamId::PartReverbSend(part_idx))
                                }
                                0x2A => {
                                    p.fine_tune = val;
                                    Some(Sc88ProParamId::PartFineTune(part_idx))
                                }
                                0x2C => {
                                    p.delay_send = val;
                                    Some(Sc88ProParamId::PartDelaySend(part_idx))
                                }
                                0x30 => {
                                    p.vibrato_rate = val;
                                    Some(Sc88ProParamId::PartVibratoRate(part_idx))
                                }
                                0x31 => {
                                    p.vibrato_depth = val;
                                    Some(Sc88ProParamId::PartVibratoDepth(part_idx))
                                }
                                0x32 => {
                                    p.cutoff = val;
                                    Some(Sc88ProParamId::PartCutoff(part_idx))
                                }
                                0x33 => {
                                    p.resonance = val;
                                    Some(Sc88ProParamId::PartResonance(part_idx))
                                }
                                0x34 => {
                                    p.attack = val;
                                    Some(Sc88ProParamId::PartAttack(part_idx))
                                }
                                0x35 => {
                                    p.decay = val;
                                    Some(Sc88ProParamId::PartDecay(part_idx))
                                }
                                0x36 => {
                                    p.release = val;
                                    Some(Sc88ProParamId::PartRelease(part_idx))
                                }
                                0x37 => {
                                    p.vibrato_delay = val;
                                    Some(Sc88ProParamId::PartVibratoDelay(part_idx))
                                }
                                _ => None,
                            };
                            if cc == 0x00 || cc == 0x01 {
                                mutated = true;
                            } else if let Some(id) = pid {
                                single_touched = Some(id);
                                mutated = true;
                            }
                        }
                    }
                    // Patch Part Controllers / Modulation Matrix (40 2x 00..5A)
                    [0x40, bb @ 0x20..=0x2F, cc] => {
                        if let (Some(part_idx), Some((source, dest))) = (
                            gs_block_to_part(bb & 0x0F),
                            PartModMatrix::decode_addr_lsb(cc),
                        ) {
                            let (min_v, max_v) = PartModMatrix::bounds(source, dest);
                            let clamped = val.clamp(min_v, max_v);
                            let p = &mut state.parts[usize::from(part_idx)];
                            p.mod_matrix.set(source, dest, clamped);
                            if source == ModSource::Bend && dest == ModDest::Pitch {
                                p.pitch_bend_range = clamped;
                            }
                            single_touched = Some(Sc88ProParamId::PartModDepth {
                                part: part_idx,
                                source,
                                dest,
                            });
                            mutated = true;
                        }
                    }
                    // Patch Part Extensions (40 4x xx)
                    [0x40, bb @ 0x40..=0x4F, cc] => {
                        if let Some(part_idx) = gs_block_to_part(bb & 0x0F) {
                            let p = &mut state.parts[usize::from(part_idx)];
                            match cc {
                                0x00 => {
                                    if let Some(m) = ToneMap::from_bank_lsb(val) {
                                        p.map = m;
                                        mutated = true;
                                        multi_param = true;
                                    }
                                }
                                0x20 => {
                                    p.eq_enabled = val != 0;
                                    single_touched = Some(Sc88ProParamId::PartEqEnabled(part_idx));
                                    mutated = true;
                                }
                                0x21 => {
                                    p.output_assign = val.min(3);
                                    single_touched =
                                        Some(Sc88ProParamId::PartOutputAssign(part_idx));
                                    mutated = true;
                                }
                                0x22 => {
                                    p.efx_enabled = val != 0;
                                    single_touched =
                                        Some(Sc88ProParamId::PartEfxEnabled(part_idx));
                                    mutated = true;
                                }
                                _ => {}
                            }
                        }
                    }
                    // Drum Setup parameters (41 mX rr): m = 0..=1, X = 0 (Name) or 1..=9 (Fields), rr = note 0..=127
                    [0x41, bb @ 0x00..=0x1F, rr] => {
                        let map = (bb >> 4) & 0x01;
                        let field_nibble = bb & 0x0F;
                        if let Some(field) = DrumNoteField::from_addr_nibble(field_nibble) {
                            let (min_v, max_v) = field.bounds();
                            let clamped = val.clamp(min_v, max_v);
                            state.drum_maps[usize::from(map)]
                                .entry(rr)
                                .or_default()
                                .set(field, clamped);
                            single_touched = Some(Sc88ProParamId::DrumNote {
                                map,
                                note: rr,
                                field,
                            });
                            mutated = true;
                        } else if field_nibble == 0 {
                            mutated = true;
                            multi_param = true;
                        }
                    }
                    _ => {}
                }
            }

            if mutated {
                self.sanitize_state(state);
                return IngestOutcome::StateChanged {
                    touched_param: if multi_param { None } else { single_touched },
                    request_pull: false,
                };
            }
            return IngestOutcome::Ignored;
        }

        // 2. Incoming Channel MIDI (CCs & Program Change on matching part Rx channels)
        let status = raw_msg[0] & 0xF0;
        let ch = raw_msg[0] & 0x0F;
        match status {
            0xB0 if raw_msg.len() >= 3 => {
                let cc = raw_msg[1] & 0x7F;
                let val = raw_msg[2] & 0x7F;
                let mut mutated = false;
                let mut touched = None;
                for part_idx in 0u8..16u8 {
                    let p = &mut state.parts[usize::from(part_idx)];
                    if p.midi_channel != ch {
                        continue;
                    }
                    match cc {
                        0 => {
                            p.bank_msb = val;
                            mutated = true;
                        }
                        32 => {
                            if let Some(m) = ToneMap::from_bank_lsb(val) {
                                p.map = m;
                                mutated = true;
                            }
                        }
                        5 => {
                            p.portamento_time = val;
                            touched = Some(Sc88ProParamId::PartPortamentoTime(part_idx));
                            mutated = true;
                        }
                        7 => {
                            p.level = val;
                            touched = Some(Sc88ProParamId::PartLevel(part_idx));
                            mutated = true;
                        }
                        10 => {
                            // Channel CC#10 Pan does not trigger GS Random Pan (00H is GS SysEx only).
                            p.random_pan = false;
                            p.pan = val.clamp(1, 127);
                            touched = Some(Sc88ProParamId::PartPan(part_idx));
                            mutated = true;
                        }
                        65 => {
                            p.portamento_on = val >= 64;
                            touched = Some(Sc88ProParamId::PartPortamentoOn(part_idx));
                            mutated = true;
                        }
                        91 => {
                            p.reverb_send = val;
                            touched = Some(Sc88ProParamId::PartReverbSend(part_idx));
                            mutated = true;
                        }
                        93 => {
                            p.chorus_send = val;
                            touched = Some(Sc88ProParamId::PartChorusSend(part_idx));
                            mutated = true;
                        }
                        94 => {
                            p.delay_send = val;
                            touched = Some(Sc88ProParamId::PartDelaySend(part_idx));
                            mutated = true;
                        }
                        _ => {}
                    }
                }
                if mutated {
                    return IngestOutcome::StateChanged {
                        touched_param: touched,
                        request_pull: false,
                    };
                }
            }
            0xC0 if raw_msg.len() >= 2 => {
                let prog = raw_msg[1] & 0x7F;
                let mut mutated = false;
                for p in &mut state.parts {
                    if p.midi_channel == ch {
                        p.program = prog;
                        mutated = true;
                    }
                }
                if mutated {
                    return IngestOutcome::StateChanged {
                        touched_param: None,
                        request_pull: false,
                    };
                }
            }
            _ => {}
        }

        IngestOutcome::Ignored
    }

    fn recognizes_hardware_cc(&self, state: &Self::State, channel: u8, cc: u8) -> bool {
        matches!(cc, 0 | 5 | 7 | 10 | 32 | 65 | 91 | 93 | 94)
            && state.parts.iter().any(|p| p.midi_channel == channel)
    }

    fn recognizes_hardware_pc(&self, state: &Self::State, channel: u8, _program: u8) -> bool {
        state.parts.iter().any(|p| p.midi_channel == channel)
    }

    fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue) {
        match cmd {
            Sc88ProCmd::GsReset => {
                self.reset_state(state);
                self.reset_messages(state, out);
            }
            Sc88ProCmd::RequestBulkScope(scope) => {
                Self::request_scope(state, scope, false, out);
            }
            Sc88ProCmd::StartRawSyxArchive(scope) => {
                Self::request_scope(state, scope, true, out);
            }
            Sc88ProCmd::SetDoubleModuleMode(enabled) => {
                state.double_module_mode = enabled;
                out.push_sysex_with_min_cooldown(
                    encode_gs_dt1(
                        state.port,
                        state.device_id,
                        [0x00, 0x00, 0x7F],
                        &[u8::from(enabled)],
                        false,
                    ),
                    50,
                );
            }
            Sc88ProCmd::SetOmniDeviceRx(omni) => {
                state.omni_device_rx = omni;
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
            Sc88ProCmd::SetPartEqEnabled { part, enabled } => {
                Self::set_param_raw_internal(
                    state,
                    Sc88ProParamId::PartEqEnabled(part),
                    u8::from(enabled),
                    out,
                );
            }
            Sc88ProCmd::SetPartRandomPan { part, enabled } => {
                Self::set_param_raw_internal(
                    state,
                    Sc88ProParamId::PartRandomPan(part),
                    u8::from(enabled),
                    out,
                );
            }
            Sc88ProCmd::ResetPartModMatrix { part } => {
                if part >= 16 {
                    return;
                }
                if state.parts[usize::from(part)].mod_matrix.cc1_num != 16 {
                    Self::set_param_raw_internal(
                        state,
                        Sc88ProParamId::PartCc1Controller(part),
                        16,
                        out,
                    );
                }
                if state.parts[usize::from(part)].mod_matrix.cc2_num != 17 {
                    Self::set_param_raw_internal(
                        state,
                        Sc88ProParamId::PartCc2Controller(part),
                        17,
                        out,
                    );
                }
                for src in ModSource::ALL {
                    for dst in ModDest::ALL {
                        let def = PartModMatrix::default_raw(src, dst);
                        let cur = state.parts[usize::from(part)].mod_matrix.get(src, dst);
                        if cur != def {
                            Self::set_param_raw_internal(
                                state,
                                Sc88ProParamId::PartModDepth {
                                    part,
                                    source: src,
                                    dest: dst,
                                },
                                def,
                                out,
                            );
                        }
                    }
                }
            }
            Sc88ProCmd::SetPartRhythmMode { part, mode } => {
                Self::set_param_raw_internal(
                    state,
                    Sc88ProParamId::PartRhythmMap(part),
                    mode.as_u8(),
                    out,
                );
            }
            Sc88ProCmd::SelectDrumNote { map, note } => {
                state.selected_drum_map = map.min(1);
                state.selected_drum_note = note & 0x7F;
            }
            Sc88ProCmd::ResetDrumNote { map, note } => {
                let m = map.min(1);
                let n = note & 0x7F;
                if let Some(removed) = state.drum_maps[usize::from(m)].remove(&n) {
                    for &field in &DrumNoteField::ALL {
                        if removed.get(field).is_some() {
                            Self::emit_dt1_always(
                                state,
                                drum_setup_addr(m, field.addr_nibble(), n),
                                field.default_raw(n),
                                true,
                                out,
                            );
                        }
                    }
                }
            }
            Sc88ProCmd::ResetDrumMap(map) => {
                let m = map.min(1);
                let prev = std::mem::take(&mut state.drum_maps[usize::from(m)]);
                for (n, params) in prev {
                    for &field in &DrumNoteField::ALL {
                        if params.get(field).is_some() {
                            Self::emit_dt1_always(
                                state,
                                drum_setup_addr(m, field.addr_nibble(), n),
                                field.default_raw(n),
                                true,
                                out,
                            );
                        }
                    }
                }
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
        if let Sc88ProParamId::DrumNote { map, note, field } = *id {
            return state
                .drum_maps
                .get(usize::from(map))
                .and_then(|m| m.get(&note))
                .and_then(|d| d.get(field))
                .is_some();
        }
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
            // Tab 6: Drum Editor — focused drum note's Pitch, Level, Pan, Rev, Cho, Del, Assign Group, Gate
            6 => {
                let m = state.selected_drum_map.min(1);
                let n = state.selected_drum_note & 0x7F;
                [
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::PitchCoarse,
                    }),
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::Level,
                    }),
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::Pan,
                    }),
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::ReverbSend,
                    }),
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::ChorusSend,
                    }),
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::DelaySend,
                    }),
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::AssignGroup,
                    }),
                    Some(DrumNote {
                        map: m,
                        note: n,
                        field: DrumNoteField::RxNoteOff,
                    }),
                ]
            }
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
        let omni_device_rx = state.omni_device_rx;
        let syx_capture = state.syx_capture.clone();
        *state = Sc88ProState {
            device_id,
            port,
            omni_device_rx,
            syx_capture,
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
            if p.pan == 0 {
                p.random_pan = true;
                p.pan = 64;
            } else {
                p.pan = p.pan.clamp(1, 127);
            }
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
            let eff_rhythm = p.effective_rhythm_mode();
            p.set_rhythm_mode(eff_rhythm);
            p.output_assign = p.output_assign.min(3);
            p.mod_matrix.sanitize();
            let bend_pitch = p.effective_bend_pitch().clamp(0x40, 0x58);
            p.pitch_bend_range = bend_pitch;
            p.mod_matrix.set(ModSource::Bend, ModDest::Pitch, bend_pitch);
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

        state.selected_drum_map = state.selected_drum_map.min(1);
        state.selected_drum_note &= 0x7F;
        for dm in &mut state.drum_maps {
            dm.retain(|&note, _| note < 128);
            for params in dm.values_mut() {
                params.sanitize();
            }
            dm.retain(|_, params| !params.is_empty());
        }
    }

    fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue) {
        self.diff_states(&Sc88ProState::default(), state, out);
    }

    fn diff_states(&self, from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
        // 0. System Mode Set (00 00 7F) if changed (barrier before Global Delay / EQ)
        if to.double_module_mode != from.double_module_mode {
            out.push_sysex_with_min_cooldown(
                encode_gs_dt1(
                    to.port,
                    to.device_id,
                    [0x00, 0x00, 0x7F],
                    &[u8::from(to.double_module_mode)],
                    false,
                ),
                50,
            );
        }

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

        // 7. Sparse Drum Setup overrides (41 m1..m9 rr) emitted AFTER part rhythm/kit selection
        //    so hardware Drum Set changes never wipe out subsequent per-note overrides.
        for map in 0u8..2u8 {
            let map_idx = usize::from(map);
            let kit_reinitialized = (0..16usize).any(|i| {
                let tp = &to.parts[i];
                let fp = &from.parts[i];
                tp.effective_rhythm_mode().drum_map_index() == Some(map)
                    && (tp.effective_rhythm_mode() != fp.effective_rhythm_mode()
                        || tp.map != fp.map
                        || tp.program != fp.program)
            });

            if kit_reinitialized {
                for (&note, params) in &to.drum_maps[map_idx] {
                    for &field in &DrumNoteField::ALL {
                        if let Some(val) = params.get(field) {
                            Self::emit_dt1_always(
                                to,
                                drum_setup_addr(map, field.addr_nibble(), note),
                                val,
                                true,
                                out,
                            );
                        }
                    }
                }
            } else {
                let mut notes = BTreeSet::new();
                notes.extend(from.drum_maps[map_idx].keys().copied());
                notes.extend(to.drum_maps[map_idx].keys().copied());
                for note in notes {
                    let from_p = from.drum_maps[map_idx].get(&note);
                    let to_p = to.drum_maps[map_idx].get(&note);
                    for &field in &DrumNoteField::ALL {
                        let fv = from_p.and_then(|d| d.get(field));
                        let tv = to_p.and_then(|d| d.get(field));
                        match (fv, tv) {
                            (_, Some(v)) if fv != Some(v) => {
                                Self::emit_dt1_always(
                                    to,
                                    drum_setup_addr(map, field.addr_nibble(), note),
                                    v,
                                    true,
                                    out,
                                );
                            }
                            (Some(_), None) => {
                                Self::emit_dt1_always(
                                    to,
                                    drum_setup_addr(map, field.addr_nibble(), note),
                                    field.default_raw(note),
                                    true,
                                    out,
                                );
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    fn sync_scope(&self, state: &Self::State, scope: SyncScope, out: &mut OutboundQueue) {
        match scope {
            SyncScope::Full => self.sync_hardware(state, out),
            SyncScope::ActivePart => {
                let def = Sc88ProState::default();
                let part_idx = state.selected_part.min(15);
                Self::emit_part_diff(&def, state, part_idx, true, true, out);
                if let Some(map) = state.parts[usize::from(part_idx)]
                    .effective_rhythm_mode()
                    .drum_map_index()
                {
                    for (&note, params) in &state.drum_maps[usize::from(map)] {
                        for &field in &DrumNoteField::ALL {
                            if let Some(val) = params.get(field) {
                                Self::emit_dt1_always(
                                    state,
                                    drum_setup_addr(map, field.addr_nibble(), note),
                                    val,
                                    true,
                                    out,
                                );
                            }
                        }
                    }
                }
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

    #[test]
    fn golden_rq1_all_and_bulk_scopes() {
        use crate::protocol::encode_gs_rq1;

        let all_pkt = encode_gs_rq1(0x10, [0x0C, 0x00, 0x00], [0x00, 0x00, 0x00]);
        assert_eq!(all_pkt.coalesce_key, None);
        assert_eq!(
            all_pkt.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x11, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x74, 0xF7]
        );

        let expected_scopes: &[(Sc88ProPullScope, [u8; 3], u8)] = &[
            (Sc88ProPullScope::All, [0x00, 0x00, 0x00], 0x74),
            (Sc88ProPullScope::All1, [0x00, 0x00, 0x01], 0x73),
            (Sc88ProPullScope::All2, [0x00, 0x00, 0x02], 0x72),
            (Sc88ProPullScope::PartGroupA, [0x00, 0x00, 0x10], 0x64),
            (Sc88ProPullScope::ActiveSession, [0x00, 0x00, 0x11], 0x63),
            (Sc88ProPullScope::UserInstruments, [0x00, 0x01, 0x00], 0x73),
            (Sc88ProPullScope::UserInstruments64, [0x00, 0x01, 0x40], 0x33),
            (Sc88ProPullScope::UserInstruments65, [0x00, 0x01, 0x41], 0x32),
            (Sc88ProPullScope::UserDrumSets, [0x00, 0x02, 0x00], 0x72),
            (Sc88ProPullScope::UserDrumSet65, [0x00, 0x02, 0x40], 0x32),
            (Sc88ProPullScope::UserDrumSet66, [0x00, 0x02, 0x41], 0x31),
            (Sc88ProPullScope::UserEffects, [0x00, 0x03, 0x00], 0x71),
            (Sc88ProPullScope::UserPatches, [0x00, 0x04, 0x00], 0x70),
        ];

        for &(scope, size, csum) in expected_scopes {
            assert_eq!(scope.bulk_size_bytes(), Some(size));
            let pkt = encode_gs_rq1(0x10, [0x0C, 0x00, 0x00], size);
            assert_eq!(
                pkt.as_slice(),
                &[
                    0xF0, 0x41, 0x10, 0x42, 0x11, 0x0C, 0x00, 0x00, size[0], size[1], size[2],
                    csum, 0xF7
                ]
            );
        }

        // Default request_hardware_state uses fast ActiveSession scope, NOT 25s ALL dump
        let dev = Sc88Pro::new();
        let state = Sc88ProState::default();
        let mut q = OutboundQueue::default();
        dev.request_hardware_state(&state, &mut q);
        let pkts = drain_all_packets(&mut q);
        assert!(!pkts.is_empty());
        assert!(!pkts.iter().any(|p| p.as_slice() == all_pkt.as_slice()));
    }

    #[test]
    fn multibyte_dt1_ingestion_part_remapping_and_checksum_validation() {
        let dev = Sc88Pro::new();
        let mut state = Sc88ProState::default();

        // 1. Realtime messages are ignored cleanly
        for rt in 0xF8u8..=0xFFu8 {
            assert_eq!(dev.ingest_hardware_midi(&mut state, 0, &[rt]), IngestOutcome::Ignored);
        }

        // 2. Corrupted checksum returns Ignored without mutating state
        let mut bad_eq = encode_gs_dt1(0, 0x10, [0x40, 0x02, 0x00], &[1, 0x4A, 1, 0x3A], false);
        let len = bad_eq.as_slice().len();
        bad_eq.bytes[len - 2] ^= 0x01;
        let before = state.clone();
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, bad_eq.as_slice()),
            IngestOutcome::Ignored
        );
        assert_eq!(state, before);

        // 3. Valid 4-byte DT1 at 40 02 00 updates all 4 Global 2-Band EQ fields simultaneously
        let eq_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x02, 0x00], &[1, 0x4A, 1, 0x3A], false);
        let out = dev.ingest_hardware_midi(&mut state, 0, eq_pkt.as_slice());
        assert!(out.is_state_changed());
        assert_eq!(state.eq.low_freq, 1);
        assert_eq!(state.eq.low_gain, 0x4A);
        assert_eq!(state.eq.high_freq, 1);
        assert_eq!(state.eq.high_gain, 0x3A);

        // 4. GS part remapping: 40 10 -> Part 10 (idx 9), 40 11 -> Part 1 (idx 0), 40 1F -> Part 16 (idx 15)
        for (mid, expected_idx, level_val) in [(0x10u8, 9usize, 77u8), (0x11, 0, 88), (0x1F, 15, 99)]
        {
            let pkt = encode_gs_dt1(0, 0x10, [0x40, mid, 0x19], &[level_val], false);
            let res = dev.ingest_hardware_midi(&mut state, 0, pkt.as_slice());
            assert_eq!(
                res,
                IngestOutcome::StateChanged {
                    touched_param: Some(Sc88ProParamId::PartLevel(expected_idx as u8)),
                    request_pull: false,
                }
            );
            assert_eq!(state.parts[expected_idx].level, level_val);
        }
    }

    #[test]
    fn full_syx_export_and_ingest_roundtrip_and_raw_archive_capture() {
        use midi_host_core::split_syx_frames;

        let dev = Sc88Pro::new();
        let mut src = Sc88ProState::default();
        let mut discard = OutboundQueue::default();

        src.double_module_mode = true;
        src.reverb.r#macro = 5;
        src.reverb.level = 82;
        src.reverb.predelay_time = 24;
        src.chorus.r#macro = 4;
        src.chorus.send_to_reverb = 35;
        src.chorus.send_to_delay = 18;
        src.delay.r#macro = 6;
        src.delay.time_center = 0x5A;
        src.delay.time_ratio_left = 18;
        src.delay.time_ratio_right = 30;
        src.delay.level_left = 90;
        src.delay.level_right = 75;
        src.delay.feedback = 44;
        src.delay.send_to_reverb = 22;
        src.eq.low_freq = 1;
        src.eq.low_gain = 0x48;
        src.eq.high_freq = 1;
        src.eq.high_gain = 0x3A;

        dev.apply_edit(
            &mut src,
            Sc88ProCmd::SetEfxType {
                type_msb: 0x01,
                type_lsb: 0x00,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut src,
            Sc88ProCmd::SetEfxParam {
                param_index: 5,
                value: 84,
            },
            &mut discard,
        );
        src.efx.send_to_reverb = 55;
        src.efx.send_to_chorus = 25;
        src.efx.send_to_delay = 15;
        src.efx.control_source_1 = 16;
        src.efx.control_depth_1 = 110;
        src.efx.send_eq_switch = false;

        // Modify Part 1 (idx 0), Part 10 (idx 9), and Part 16 (idx 15)
        src.parts[0].map = ToneMap::Sc88;
        src.parts[0].bank_msb = 8;
        src.parts[0].program = 24;
        src.parts[0].level = 112;
        src.parts[0].pan = 32;
        src.parts[0].cutoff = 82;
        src.parts[0].resonance = 76;
        src.parts[0].attack = 54;
        src.parts[0].decay = 70;
        src.parts[0].release = 78;
        src.parts[0].fine_tune = 72;
        src.parts[0].pitch_bend_range = 0x4C;
        src.parts[0].efx_enabled = true;
        src.parts[0].eq_enabled = false;
        src.parts[0].output_assign = 2;

        src.parts[9].map = ToneMap::Sc55;
        src.parts[9].program = 16;
        src.parts[9].delay_send = 45;

        src.parts[15].midi_channel = 12;
        src.parts[15].set_rhythm_mode(RhythmMode::DrumMap2);
        src.parts[15].reverb_send = 95;
        src.parts[15].chorus_send = 50;

        let syx = Sc88Pro::export_syx(&src, false);
        assert!(!syx.is_empty());

        let mut dst = Sc88ProState::default();
        for frame in split_syx_frames(&syx) {
            let outcome = dev.ingest_hardware_midi(&mut dst, 0, frame);
            assert!(outcome.is_state_changed());
        }

        assert_eq!(dst.double_module_mode, src.double_module_mode);
        assert_eq!(dst.reverb, src.reverb);
        assert_eq!(dst.chorus, src.chorus);
        assert_eq!(dst.delay, src.delay);
        assert_eq!(dst.eq, src.eq);
        assert_eq!(dst.efx, src.efx);
        assert_eq!(dst.parts[0].map, src.parts[0].map);
        assert_eq!(dst.parts[0].bank_msb, src.parts[0].bank_msb);
        assert_eq!(dst.parts[0].program, src.parts[0].program);
        assert_eq!(dst.parts[0].level, src.parts[0].level);
        assert_eq!(dst.parts[0].pan, src.parts[0].pan);
        assert_eq!(dst.parts[0].cutoff, src.parts[0].cutoff);
        assert_eq!(dst.parts[0].resonance, src.parts[0].resonance);
        assert_eq!(dst.parts[0].attack, src.parts[0].attack);
        assert_eq!(dst.parts[0].decay, src.parts[0].decay);
        assert_eq!(dst.parts[0].release, src.parts[0].release);
        assert_eq!(dst.parts[0].fine_tune, src.parts[0].fine_tune);
        assert_eq!(dst.parts[0].pitch_bend_range, src.parts[0].pitch_bend_range);
        assert_eq!(dst.parts[0].efx_enabled, src.parts[0].efx_enabled);
        assert_eq!(dst.parts[0].eq_enabled, src.parts[0].eq_enabled);
        assert_eq!(dst.parts[0].output_assign, src.parts[0].output_assign);
        assert_eq!(dst.parts[9], src.parts[9]);
        assert_eq!(dst.parts[15], src.parts[15]);

        // Raw archive capture on bulk dump frames (08 / 2A / 48)
        let mut archive_state = Sc88ProState::default();
        let mut req_q = OutboundQueue::default();
        dev.apply_edit(
            &mut archive_state,
            Sc88ProCmd::StartRawSyxArchive(Sc88ProPullScope::All),
            &mut req_q,
        );
        let bulk1 = encode_gs_dt1(0, 0x10, [0x08, 0x00, 0x00], &[1, 2, 3, 4], false);
        let bulk2 = encode_gs_dt1(0, 0x10, [0x2A, 0x00, 0x00], &[5, 6, 7, 8], false);
        assert_eq!(
            dev.ingest_hardware_midi(&mut archive_state, 0, bulk1.as_slice()),
            IngestOutcome::Partial
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut archive_state, 0, bulk2.as_slice()),
            IngestOutcome::Partial
        );
        let snap = archive_state.syx_capture.snapshot();
        assert_eq!(snap.packet_count, 2);
        let mut expected_archive = Vec::new();
        expected_archive.extend_from_slice(bulk1.as_slice());
        expected_archive.extend_from_slice(bulk2.as_slice());
        assert_eq!(archive_state.syx_capture.bytes(), expected_archive);
    }

    #[test]
    fn golden_mod_matrix_cc1_cc2_eq_and_random_pan_across_parts_1_10_16() {
        let dev = Sc88Pro::new();
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        // 1. 40 2x mod matrix across Part 1 (mid=0x21), Part 10 (mid=0x20), Part 16 (mid=0x2F)
        for (part, exp_mid, src, dst, val) in [
            (0u8, 0x21u8, ModSource::Mod, ModDest::TvfCutoff, 0x60u8),
            (9u8, 0x20u8, ModSource::Cc1, ModDest::Lfo1TvaDepth, 0x55u8),
            (15u8, 0x2Fu8, ModSource::Cc2, ModDest::Pitch, 0x4Cu8),
        ] {
            q.clear();
            let lsb = PartModMatrix::addr_lsb(src, dst);
            dev.apply_edit(
                &mut state,
                Sc88ProCmd::SetParamRaw {
                    id: Sc88ProParamId::PartModDepth {
                        part,
                        source: src,
                        dest: dst,
                    },
                    value: val,
                },
                &mut q,
            );
            let pkt = q.pop_ready().unwrap();
            let sum = (0x40u32 + u32::from(exp_mid) + u32::from(lsb) + u32::from(val)) % 128;
            let csum = ((128 - sum) % 128) as u8;
            assert_eq!(
                pkt.as_slice(),
                &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, lsb, val, csum, 0xF7]
            );
        }

        // 2. 40 1x 1F (CC1) & 40 1x 20 (CC2) across Part 1 (0x11), Part 10 (0x10), Part 16 (0x1F)
        for (part, exp_mid) in [(0u8, 0x11u8), (9u8, 0x10u8), (15u8, 0x1Fu8)] {
            q.clear();
            dev.apply_edit(
                &mut state,
                Sc88ProCmd::SetParamRaw {
                    id: Sc88ProParamId::PartCc1Controller(part),
                    value: 74,
                },
                &mut q,
            );
            let p1 = q.pop_ready().unwrap();
            let sum1 = (0x40u32 + u32::from(exp_mid) + 0x1F + 74) % 128;
            let cs1 = ((128 - sum1) % 128) as u8;
            assert_eq!(
                p1.as_slice(),
                &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x1F, 74, cs1, 0xF7]
            );

            q.advance_ms(30);
            dev.apply_edit(
                &mut state,
                Sc88ProCmd::SetParamRaw {
                    id: Sc88ProParamId::PartCc2Controller(part),
                    value: 71,
                },
                &mut q,
            );
            let p2 = q.pop_ready().unwrap();
            let sum2 = (0x40u32 + u32::from(exp_mid) + 0x20 + 71) % 128;
            let cs2 = ((128 - sum2) % 128) as u8;
            assert_eq!(
                p2.as_slice(),
                &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x20, 71, cs2, 0xF7]
            );
        }

        // 3. 40 4x 20 (EQ On/Off: 00 = OFF, 01 = ON) across Part 1 (0x41), Part 10 (0x40), Part 16 (0x4F)
        for (part, exp_mid) in [(0u8, 0x41u8), (9u8, 0x40u8), (15u8, 0x4Fu8)] {
            q.clear();
            dev.apply_edit(
                &mut state,
                Sc88ProCmd::SetPartEqEnabled {
                    part,
                    enabled: false,
                },
                &mut q,
            );
            let pkt = q.pop_ready().unwrap();
            let sum = (0x40u32 + u32::from(exp_mid) + 0x20 + 0x00) % 128;
            let cs = ((128 - sum) % 128) as u8;
            assert_eq!(
                pkt.as_slice(),
                &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x20, 0x00, cs, 0xF7]
            );
        }

        // 4. Random Pan (00) vs Hard-Left (01) and normalized PartPan clamping
        q.clear();
        dev.set_param_norm(&mut state, &Sc88ProParamId::PartPan(0), 0.0, &mut q);
        assert_eq!(state.parts[0].pan, 1);
        assert!(!state.parts[0].random_pan);
        let p_left = q.pop_ready().unwrap();
        assert_eq!(
            p_left.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x1C, 0x01, 0x12, 0xF7]
        );

        q.advance_ms(30);
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetPartRandomPan {
                part: 0,
                enabled: true,
            },
            &mut q,
        );
        assert!(state.parts[0].random_pan);
        assert_eq!(state.parts[0].pan, 1); // preserved while Random Pan is active
        let p_rnd = q.pop_ready().unwrap();
        assert_eq!(
            p_rnd.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x1C, 0x00, 0x13, 0xF7]
        );

        q.advance_ms(30);
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetPartRandomPan {
                part: 0,
                enabled: false,
            },
            &mut q,
        );
        assert!(!state.parts[0].random_pan);
        let p_restored = q.pop_ready().unwrap();
        assert_eq!(
            p_restored.as_slice(),
            &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x1C, 0x01, 0x12, 0xF7]
        );
    }

    #[test]
    fn multibyte_dt1_roundtrip_all_mod_matrix_slots_cc1_cc2_eq_and_random_pan() {
        let dev = Sc88Pro::new();

        // Test Part 1 (idx 0 -> 0x21), Part 10 (idx 9 -> 0x20), Part 16 (idx 15 -> 0x2F)
        for part_idx in [0u8, 9u8, 15u8] {
            let mut src = Sc88ProState::default();
            let p = &mut src.parts[usize::from(part_idx)];
            p.mod_matrix.cc1_num = 74;
            p.mod_matrix.cc2_num = 71;
            p.eq_enabled = false;
            p.pan = 1;
            p.random_pan = true;

            // Populate every single one of the 66 modulation matrix cells with distinct in-bounds values
            for (r, &src_kind) in ModSource::ALL.iter().enumerate() {
                for (c, &dst_kind) in ModDest::ALL.iter().enumerate() {
                    let (min_v, max_v) = PartModMatrix::bounds(src_kind, dst_kind);
                    let mut val = min_v + (((r * 13 + c * 7 + 5) as u8) % (max_v - min_v + 1));
                    if val == PartModMatrix::default_raw(src_kind, dst_kind) {
                        val = if val < max_v { val + 1 } else { val - 1 };
                    }
                    p.mod_matrix.set(src_kind, dst_kind, val);
                    if src_kind == ModSource::Bend && dst_kind == ModDest::Pitch {
                        p.pitch_bend_range = val;
                    }
                }
            }

            // Encode via sync_hardware -> ingest into fresh state via split_syx_frames
            let mut q = OutboundQueue::default();
            dev.sync_hardware(&src, &mut q);
            let syx = midi_host_core::drain_syx_bytes(&mut q);
            let mut dst = Sc88ProState::default();
            for frame in midi_host_core::split_syx_frames(&syx) {
                let out = dev.ingest_hardware_midi(&mut dst, 0, frame);
                assert!(out.is_state_changed());
            }

            let dp = &dst.parts[usize::from(part_idx)];
            assert_eq!(dp.mod_matrix, src.parts[usize::from(part_idx)].mod_matrix);
            assert_eq!(
                dp.pitch_bend_range,
                src.parts[usize::from(part_idx)].pitch_bend_range
            );
            assert_eq!(dp.mod_matrix.cc1_num, 74);
            assert_eq!(dp.mod_matrix.cc2_num, 71);
            assert!(!dp.eq_enabled);
            assert!(dp.random_pan);

            // Also verify a single contiguous 91-byte multi-byte DT1 at 40 2x 00..=5A
            // (spanning unused gap bytes 0B..0F, 1B..1F, 2B..2F, 3B..3F, 4B..4F)
            let mut block_bytes = [0u8; 0x5B];
            for src_kind in ModSource::ALL {
                for dst_kind in ModDest::ALL {
                    let lsb = PartModMatrix::addr_lsb(src_kind, dst_kind);
                    block_bytes[usize::from(lsb)] =
                        src.parts[usize::from(part_idx)].mod_matrix.get(src_kind, dst_kind);
                }
            }
            let bulk_mod = encode_gs_dt1(
                0,
                0x10,
                [0x40, part_ctrl_addr_mid(part_idx), 0x00],
                &block_bytes,
                false,
            );
            let mut dst_bulk = Sc88ProState::default();
            let out_bulk = dev.ingest_hardware_midi(&mut dst_bulk, 0, bulk_mod.as_slice());
            assert!(out_bulk.is_state_changed());
            assert_eq!(
                dst_bulk.parts[usize::from(part_idx)].mod_matrix.cells,
                src.parts[usize::from(part_idx)].mod_matrix.cells
            );
            assert_eq!(
                dst_bulk.parts[usize::from(part_idx)].pitch_bend_range,
                src.parts[usize::from(part_idx)].pitch_bend_range
            );
        }

        // Verify multi-byte DT1 for 40 1x 1F..20 and 40 4x 20..22 and 40 1x 1C == 00 vs 01
        let mut s = Sc88ProState::default();
        let cc_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x11, 0x1F], &[80, 81], false);
        assert!(dev.ingest_hardware_midi(&mut s, 0, cc_pkt.as_slice()).is_state_changed());
        assert_eq!(s.parts[0].mod_matrix.cc1_num, 80);
        assert_eq!(s.parts[0].mod_matrix.cc2_num, 81);

        let ext_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x41, 0x20], &[0x00, 0x02, 0x01], false);
        assert!(dev.ingest_hardware_midi(&mut s, 0, ext_pkt.as_slice()).is_state_changed());
        assert!(!s.parts[0].eq_enabled);
        assert_eq!(s.parts[0].output_assign, 2);
        assert!(s.parts[0].efx_enabled);

        let rnd_pkt = encode_gs_dt1(0, 0x10, [0x40, 0x11, 0x1C], &[0x00], false);
        assert_eq!(
            dev.ingest_hardware_midi(&mut s, 0, rnd_pkt.as_slice()),
            IngestOutcome::StateChanged {
                touched_param: Some(Sc88ProParamId::PartRandomPan(0)),
                request_pull: false,
            }
        );
        assert!(s.parts[0].random_pan);
        assert_eq!(s.parts[0].pan, 64);

        // Channel CC#10 = 0 must clamp to 1 and NOT enable Random Pan
        assert!(dev.ingest_hardware_midi(&mut s, 0, &[0xB0, 10, 0]).is_state_changed());
        assert!(!s.parts[0].random_pan);
        assert_eq!(s.parts[0].pan, 1);
    }

    #[test]
    fn gs_params_schema_parity_and_param_formatters() {
        use crate::data::GsDefaultValue;

        let cat = catalog();
        let dev = Sc88Pro::new();
        let state = Sc88ProState::default();

        // Every entry in gs_params.json patch_part_controllers matches PartModMatrix
        assert_eq!(cat.gs_params.sections.patch_part_controllers.len(), 66);
        for entry in &cat.gs_params.sections.patch_part_controllers {
            let lsb = entry.address_bytes[2];
            let (src, dst) = PartModMatrix::decode_addr_lsb(lsb)
                .expect("every gs_params controller entry must map to (ModSource, ModDest)");
            assert_eq!(
                PartModMatrix::bounds(src, dst),
                (entry.min, entry.max),
                "bounds mismatch for {}",
                entry.address_hex
            );
            let Some(GsDefaultValue::Single(exp_def)) = entry.default else {
                panic!("expected single default for {}", entry.address_hex);
            };
            assert_eq!(
                PartModMatrix::default_raw(src, dst),
                exp_def,
                "default mismatch for {}",
                entry.address_hex
            );
            assert_eq!(
                PartModMatrix::bipolar_center(src, dst),
                entry.bipolar_center,
                "bipolar_center mismatch for {}",
                entry.address_hex
            );
        }

        // Verify defaults & formatters for ModMatrix, CC1/CC2, EQ, Pan/RandomPan
        assert_eq!(
            dev.default_param_norm(&Sc88ProParamId::PartModDepth {
                part: 0,
                source: ModSource::Mod,
                dest: ModDest::Lfo1PitchDepth,
            })
            .map(|n| (n * 127.0).round() as u8),
            Some(10)
        );
        assert_eq!(
            dev.format_param_value(
                &state,
                &Sc88ProParamId::PartModDepth {
                    part: 0,
                    source: ModSource::Bend,
                    dest: ModDest::Pitch,
                }
            ),
            Some("2 st".to_string())
        );
        assert_eq!(
            dev.format_param_value(&state, &Sc88ProParamId::PartCc1Controller(0)),
            Some("CC#16".to_string())
        );
        assert_eq!(
            dev.format_param_value(&state, &Sc88ProParamId::PartCc2Controller(0)),
            Some("CC#17".to_string())
        );
        assert_eq!(
            dev.format_param_value(&state, &Sc88ProParamId::PartEqEnabled(0)),
            Some("ON".to_string())
        );
        assert_eq!(
            dev.format_param_value(&state, &Sc88ProParamId::PartPan(0)),
            Some("C".to_string())
        );
        assert_eq!(
            dev.format_param_value(&state, &Sc88ProParamId::PartRandomPan(0)),
            Some("Normal".to_string())
        );
    }

    #[test]
    fn golden_rhythm_mode_and_all_drum_setup_41_m1_to_m9_bytes() {
        let dev = Sc88Pro::new();
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        // 1. 40 1x 15 across Part 1 (0x11), Part 10 (0x10), Part 16 (0x1F) for all 3 modes
        for (part, exp_mid, mode) in [
            (0u8, 0x11u8, RhythmMode::DrumMap2),
            (9u8, 0x10u8, RhythmMode::Normal),
            (15u8, 0x1Fu8, RhythmMode::DrumMap1),
        ] {
            q.clear();
            dev.apply_edit(&mut state, Sc88ProCmd::SetPartRhythmMode { part, mode }, &mut q);
            let pkt = q.pop_ready().unwrap();
            let val = mode.as_u8();
            let sum = (0x40u32 + u32::from(exp_mid) + 0x15 + u32::from(val)) % 128;
            let csum = ((128 - sum) % 128) as u8;
            assert_eq!(
                pkt.as_slice(),
                &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, exp_mid, 0x15, val, csum, 0xF7]
            );
            assert_eq!(pkt.coalesce_key, None); // ordering barrier before kit selection
        }

        // 2. All 9 fields 41 m1..m9 rr on Map 1 (m=0 -> 0x01..0x09) and Map 2 (m=1 -> 0x11..0x19)
        let test_vals: [(DrumNoteField, u8, u8); 9] = [
            (DrumNoteField::PitchCoarse, 1, 48),
            (DrumNoteField::Level, 2, 110),
            (DrumNoteField::AssignGroup, 3, 7),
            (DrumNoteField::Pan, 4, 0x00), // Random Pan
            (DrumNoteField::ReverbSend, 5, 80),
            (DrumNoteField::ChorusSend, 6, 32),
            (DrumNoteField::RxNoteOff, 7, 1),
            (DrumNoteField::RxNoteOn, 8, 0),
            (DrumNoteField::DelaySend, 9, 45),
        ];
        let note = 36u8;
        for map in [0u8, 1u8] {
            for (field, nibble, val) in test_vals {
                q.clear();
                dev.apply_edit(
                    &mut state,
                    Sc88ProCmd::SetParamRaw {
                        id: Sc88ProParamId::DrumNote { map, note, field },
                        value: val,
                    },
                    &mut q,
                );
                let pkt = q.pop_ready().unwrap();
                let mid = (map << 4) | nibble;
                let sum = (0x41u32 + u32::from(mid) + u32::from(note) + u32::from(val)) % 128;
                let csum = ((128 - sum) % 128) as u8;
                assert_eq!(
                    pkt.as_slice(),
                    &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x41, mid, note, val, csum, 0xF7]
                );
            }
        }
    }

    #[test]
    fn sparse_drum_diff_reset_sync_scope_and_context_bank() {
        let dev = Sc88Pro::new();
        let mut state = Sc88ProState::default();
        let mut q = OutboundQueue::default();

        // Default state emits zero 0x41 packets
        dev.sync_hardware(&state, &mut q);
        let pkts = drain_all_packets(&mut q);
        assert!(!pkts.iter().any(|p| p.is_sysex && p.as_slice()[5] == 0x41));

        // Modify 2 parameters on note 36 in Map 1 -> sync_hardware emits exactly 2 0x41 DT1 packets
        let mut discard = OutboundQueue::default();
        let id_pitch = Sc88ProParamId::DrumNote {
            map: 0,
            note: 36,
            field: DrumNoteField::PitchCoarse,
        };
        let id_level = Sc88ProParamId::DrumNote {
            map: 0,
            note: 36,
            field: DrumNoteField::Level,
        };
        let id_rev = Sc88ProParamId::DrumNote {
            map: 0,
            note: 36,
            field: DrumNoteField::ReverbSend,
        };
        assert!(!dev.is_param_dirty(&state, &id_pitch));

        dev.apply_edit(&mut state, Sc88ProCmd::SetParamRaw { id: id_pitch, value: 40 }, &mut discard);
        dev.apply_edit(&mut state, Sc88ProCmd::SetParamRaw { id: id_level, value: 105 }, &mut discard);
        assert!(dev.is_param_dirty(&state, &id_pitch));
        assert!(dev.is_param_dirty(&state, &id_level));
        assert!(!dev.is_param_dirty(&state, &id_rev));

        q.clear();
        dev.sync_hardware(&state, &mut q);
        let drum_addrs: Vec<[u8; 3]> = drain_all_packets(&mut q)
            .into_iter()
            .filter(|p| p.is_sysex && p.as_slice()[5] == 0x41)
            .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
            .collect();
        assert_eq!(drum_addrs, vec![[0x41, 0x01, 36], [0x41, 0x02, 36]]);

        // SyncScope::ActivePart on Part 10 (rhythm_mode == DrumMap1) includes Map 1 overrides
        state.selected_part = 9;
        q.clear();
        dev.sync_scope(&state, SyncScope::ActivePart, &mut q);
        let scope_addrs: Vec<[u8; 3]> = drain_all_packets(&mut q)
            .into_iter()
            .filter(|p| p.is_sysex)
            .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
            .collect();
        assert!(scope_addrs.contains(&[0x41, 0x01, 36]));
        assert!(scope_addrs.contains(&[0x41, 0x02, 36]));

        // ResetDrumNote clears map entry and emits defaults, subsequent sync_hardware emits 0 41 packets
        q.clear();
        dev.apply_edit(&mut state, Sc88ProCmd::ResetDrumNote { map: 0, note: 36 }, &mut q);
        assert!(!state.drum_maps[0].contains_key(&36));
        assert!(!dev.is_param_dirty(&state, &id_pitch));
        let reset_addrs: Vec<[u8; 3]> = drain_all_packets(&mut q)
            .into_iter()
            .map(|p| [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]])
            .collect();
        assert_eq!(reset_addrs, vec![[0x41, 0x01, 36], [0x41, 0x02, 36]]);

        q.clear();
        dev.sync_hardware(&state, &mut q);
        assert!(!drain_all_packets(&mut q)
            .iter()
            .any(|p| p.is_sysex && p.as_slice()[5] == 0x41));

        // ResetDrumMap clears multiple notes
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::DrumNote {
                    map: 1,
                    note: 38,
                    field: DrumNoteField::Pan,
                },
                value: 20,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SetParamRaw {
                id: Sc88ProParamId::DrumNote {
                    map: 1,
                    note: 42,
                    field: DrumNoteField::DelaySend,
                },
                value: 55,
            },
            &mut discard,
        );
        assert_eq!(state.drum_maps[1].len(), 2);
        q.clear();
        dev.apply_edit(&mut state, Sc88ProCmd::ResetDrumMap(1), &mut q);
        assert!(state.drum_maps[1].is_empty());
        assert_eq!(drain_all_packets(&mut q).len(), 2);

        // Context bank tab 6 follows SelectDrumNote
        dev.apply_edit(
            &mut state,
            Sc88ProCmd::SelectDrumNote { map: 1, note: 42 },
            &mut discard,
        );
        let bank = dev.context_bank(&state, 6);
        assert_eq!(
            bank,
            [
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::PitchCoarse }),
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::Level }),
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::Pan }),
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::ReverbSend }),
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::ChorusSend }),
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::DelaySend }),
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::AssignGroup }),
                Some(Sc88ProParamId::DrumNote { map: 1, note: 42, field: DrumNoteField::RxNoteOff }),
            ]
        );
    }

    #[test]
    fn multibyte_drum_dt1_ingest_syx_roundtrip_and_gs_params_parity() {
        let dev = Sc88Pro::new();
        let mut src = Sc88ProState::default();
        let mut discard = OutboundQueue::default();

        // Assign Part 11 (idx 10) to Drum Map 2 with TR-808 kit (prog 25), Part 10 stays Map 1
        dev.apply_edit(
            &mut src,
            Sc88ProCmd::SetPartRhythmMode {
                part: 10,
                mode: RhythmMode::DrumMap2,
            },
            &mut discard,
        );
        dev.apply_edit(
            &mut src,
            Sc88ProCmd::SelectDrumSet {
                part: 10,
                map: ToneMap::Sc88Pro,
                program: 25,
            },
            &mut discard,
        );

        // Multi-byte DT1 across consecutive notes rr = 35..=38 on Map 1 (Level 41 02 23) and Map 2 (Delay 41 19 24)
        let multi1 = encode_gs_dt1(0, 0x10, [0x41, 0x02, 35], &[90, 120, 85, 115], false);
        let multi2 = encode_gs_dt1(0, 0x10, [0x41, 0x19, 36], &[40, 0, 55], false);
        let mut ing = Sc88ProState::default();
        assert!(dev.ingest_hardware_midi(&mut ing, 0, multi1.as_slice()).is_state_changed());
        assert!(dev.ingest_hardware_midi(&mut ing, 0, multi2.as_slice()).is_state_changed());
        assert_eq!(ing.drum_maps[0].get(&35).and_then(|d| d.level), Some(90));
        assert_eq!(ing.drum_maps[0].get(&36).and_then(|d| d.level), Some(120));
        assert_eq!(ing.drum_maps[0].get(&37).and_then(|d| d.level), Some(85));
        assert_eq!(ing.drum_maps[0].get(&38).and_then(|d| d.level), Some(115));
        assert_eq!(ing.drum_maps[1].get(&36).and_then(|d| d.delay_send), Some(40));
        assert_eq!(ing.drum_maps[1].get(&37).and_then(|d| d.delay_send), Some(0));
        assert_eq!(ing.drum_maps[1].get(&38).and_then(|d| d.delay_send), Some(55));

        // Full .syx export -> ingest round-trip with Map 1 + Map 2 overrides and multi-kit parts
        for (map, note, field, val) in [
            (0u8, 36u8, DrumNoteField::PitchCoarse, 42u8),
            (0, 36, DrumNoteField::Pan, 0),
            (0, 38, DrumNoteField::RxNoteOff, 1),
            (0, 42, DrumNoteField::AssignGroup, 9),
            (1, 36, DrumNoteField::Level, 118),
            (1, 39, DrumNoteField::DelaySend, 64),
            (1, 40, DrumNoteField::RxNoteOn, 0),
        ] {
            dev.apply_edit(
                &mut src,
                Sc88ProCmd::SetParamRaw {
                    id: Sc88ProParamId::DrumNote { map, note, field },
                    value: val,
                },
                &mut discard,
            );
        }

        let syx = Sc88Pro::export_syx(&src, false);
        let mut dst = Sc88ProState::default();
        for frame in midi_host_core::split_syx_frames(&syx) {
            assert!(dev.ingest_hardware_midi(&mut dst, 0, frame).is_state_changed());
        }
        assert_eq!(dst.parts[9].effective_rhythm_mode(), RhythmMode::DrumMap1);
        assert_eq!(dst.parts[10].effective_rhythm_mode(), RhythmMode::DrumMap2);
        assert_eq!(dst.parts[10].program, 25);
        assert_eq!(dst.drum_maps, src.drum_maps);

        // Verify gs_params.json drum_part entries 41 m1..m9 rr match DrumNoteField
        let cat = catalog();
        for entry in &cat.gs_params.sections.drum_part {
            let nibble = entry.address_bytes[1] & 0x0F;
            if nibble == 0 {
                continue; // 41 m0 00 DRUM MAP NAME
            }
            let field = DrumNoteField::from_addr_nibble(nibble)
                .expect("every 41 m1..m9 entry must decode to DrumNoteField");
            assert_eq!(
                field.bounds(),
                (entry.min, entry.max),
                "drum_part bounds mismatch for {}",
                entry.address_hex
            );
        }
    }
}
