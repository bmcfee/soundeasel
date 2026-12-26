//! [`SynthDevice`] implementation for the Roland SC-88Pro.

pub mod format;
pub mod ingest;
pub mod params;
pub mod sync;
#[cfg(test)]
mod tests;

pub use ingest::Sc88ProPullScope;

use midi_host_core::{
    export_device_sync_syx, DeviceDescriptor, IngestOutcome, ModQuickBind, OutboundQueue,
    SyncScope, SynthDevice,
};
use serde::{Deserialize, Serialize};

use crate::data::{catalog, ToneMap};
use crate::protocol::{
    encode_bank_and_program, encode_gm_system_on, encode_gs_dt1, encode_gs_reset,
    encode_lcd_bitmap_page, encode_lcd_display_page, encode_lcd_text, encode_master_tune,
    encode_patch_name, encode_pitch_offset_fine, encode_system_mode_set, encode_user_drum_name,
    encode_user_drum_param, encode_user_efx, encode_user_instrument, encode_user_patch_name,
    encode_voice_reserve, part_ext_addr_mid, part_patch_addr_mid, sanitize_patch_name,
    set_voice_reserve_clamped, SystemMode,
};
use crate::scale_tuning::encode_part_scale_tuning;
use crate::section_ops::{
    copy_mod_matrix, copy_part, copy_scale_tuning, init_part, randomize_section, swap_parts,
    RandomizeOptions,
};
use crate::state::user_memory::sanitize_ascii_len;
use crate::state::{
    tone_map_to_source_byte, user_instrument_key, DrumNoteField, ModDest, ModSource, PartModMatrix,
    PartRxFilters, PartState, RhythmMode, RxSwitch, Sc88ProState, UserDrumSetSlot, UserEfxSlot,
    UserInstrumentSlot, UserPatchSlot,
};
use crate::super_part::{
    super_part_fine_tune, super_part_hz_tenths, super_part_levels, super_part_pans,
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
    /// Per-part Poly/Mono mode (`40 1x 13`: `0` = Mono, `1` = Poly).
    PartMonoPoly(u8),
    /// Per-part linear Pitch Offset Fine (`40 1x 17..18`: `-12.0..=+12.0 Hz`).
    PartPitchOffsetFine(u8),
    /// Per-part Velocity Sense Depth (`40 1x 1A`, `0..=127`, default `64`).
    PartVelSenseDepth(u8),
    /// Per-part Velocity Sense Offset (`40 1x 1B`, `0..=127`, default `64`).
    PartVelSenseOffset(u8),
    /// Per-part Keyboard Range Low (`40 1x 1D`, `0..=127`, default `0`).
    PartKeyRangeLow(u8),
    /// Per-part Keyboard Range High (`40 1x 1E`, `0..=127`, default `127`).
    PartKeyRangeHigh(u8),
    /// Per-part Tone Map-0 Number (`40 4x 01`: `1`=SC-55, `2`=SC-88, `3`=SC-88Pro Native).
    PartToneMap0Number(u8),
    /// Per-part MIDI Receive Switch (`40 1x 03..12` & `40 1x 23..24`).
    PartRxSwitch {
        part: u8,
        switch: RxSwitch,
    },
    /// Global System 64-voice allocation reserve for `part` (`40 01 10..1F` GS order).
    VoiceReserve(u8),
    PartModDepth {
        part: u8,
        source: ModSource,
        dest: ModDest,
    },
    /// Per-note 12-TET cent deviation (`40 1x 40..4B`, `note: 0..=11`, `-64..=+63` cents).
    PartScaleTuning {
        part: u8,
        note: u8,
    },
    /// Per-note Drum Setup parameter (`41 mX rr`, `map: 0..=1`, `note: 0..=127`).
    DrumNote {
        map: u8,
        note: u8,
        field: DrumNoteField,
    },

    // Global System Patch Common (40 00 00..06)
    MasterTune,
    MasterVolume,
    MasterKeyShift,
    MasterPan,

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
    SelectDrumSet { part: u8, map: ToneMap, program: u8 },
    /// Toggle Insertion Effect routing for `part` (`40 4x 22`).
    SetPartEfxEnabled { part: u8, enabled: bool },
    /// Toggle per-part EQ On/Off for `part` (`40 4x 20`).
    SetPartEqEnabled { part: u8, enabled: bool },
    /// Toggle explicit Random Pan for `part` (`40 1x 1C = 0x00` vs stored `pan`).
    SetPartRandomPan { part: u8, enabled: bool },
    /// Reset a part's 6x11 Modulation Matrix and CC1/CC2 controller numbers to GS Reset defaults.
    ResetPartModMatrix { part: u8 },
    /// Set all 12 Scale Tuning pitch-class offsets (`C`..`B`, `-64..=+63` cents) on `part` as a single 12-byte DT1.
    SetPartScaleTuning { part: u8, offsets: [i8; 12] },
    /// Apply a 12-note Scale Tuning table to all 16 parts (`40 1x 40`).
    ApplyScaleTuningToAllParts { offsets: [i8; 12] },
    /// Set per-part Rhythm Mode (`40 1x 15`: Normal, Drum Map 1, Drum Map 2).
    SetPartRhythmMode { part: u8, mode: RhythmMode },
    /// Set per-part linear Pitch Offset Fine (`40 1x 17..18`) in tenths of a Hz (`-120..=+120`).
    SetPartPitchOffsetFineTenths { part: u8, tenths: i16 },
    /// Set per-part Voice Reserve (`40 01 10..1F`), clamped so the 16-part total stays `<= 64`.
    SetVoiceReserve { part: u8, voices: u8 },
    /// Zero out all 16 per-part Voice Reserve allocations (`40 01 10..1F`).
    ResetVoiceReserves,
    /// Apply a preset to `Rx.` switches on `Some(part)` or all 16 parts (`None`).
    SetPartRxPreset {
        part: Option<u8>,
        lock_mixer_and_tones: bool,
    },
    /// Link 2–4 Super-Part layers onto a shared `Rx. Channel` (`0..=15`).
    ApplySuperPartLink { parts: Vec<u8>, channel: u8 },
    /// Spread linear Hz detune (`40 1x 17..18`) symmetrically across Super-Part layers.
    ApplySuperPartDetuneHzTenths { parts: Vec<u8>, max_tenths: i16 },
    /// Spread Pitch Fine Tune (`40 1x 2A`) symmetrically across Super-Part layers.
    ApplySuperPartDetuneCents { parts: Vec<u8>, max_raw_offset: i16 },
    /// Spread stereo pan (`40 1x 1C`, clamped `1..=127`) symmetrically across Super-Part layers.
    ApplySuperPartPanWidth { parts: Vec<u8>, width: u8 },
    /// Distribute layer volumes (`40 1x 19`) across Super-Part layers with `-64..=+64` tilt.
    ApplySuperPartLevelBalance {
        parts: Vec<u8>,
        base_level: u8,
        tilt: i8,
    },
    /// Apply shared TVF/TVA offsets across all Super-Part layers.
    ApplySuperPartTvfTva {
        parts: Vec<u8>,
        cutoff: u8,
        resonance: u8,
        attack: u8,
        release: u8,
    },
    /// Select the focused `(map, note)` in the Drum Editor and context encoder bank.
    SelectDrumNote { map: u8, note: u8 },
    /// Clear sparse overrides for a single drum note (`note`) in `map` (`0..=1`) and restore defaults on hardware.
    ResetDrumNote { map: u8, note: u8 },
    /// Clear all sparse drum note overrides in `map` (`0..=1`) and restore defaults on hardware.
    ResetDrumMap(u8),
    /// Select the active Insertion Effect type (`40 03 00 [msb, lsb]`) and
    /// initialize `state.efx.params` to that algorithm's manual defaults.
    SetEfxType { type_msb: u8, type_lsb: u8 },
    /// Write a single EFX parameter slot (`param_index` in `1..=20` -> `40 03 (param_index + 2)`).
    SetEfxParam { param_index: u8, value: u8 },
    /// Write any raw 7-bit parameter value by [`Sc88ProParamId`].
    SetParamRaw { id: Sc88ProParamId, value: u8 },
    /// Set Master Tune (`40 00 00..03`) in 0.1-cent tenths (`-1000..=+1000`, `0` = `440.0 Hz`).
    SetMasterTuneTenths(i16),
    /// Set GS Patch Name (`40 01 00..0F`, Model ID `0x42`, 16 sanitized ASCII bytes).
    SetPatchName(String),
    /// Toggle whether recalling a Scene automatically writes its name to `40 01 00`.
    SetSyncSceneNameToLcd(bool),
    /// Change the focused part (`0..=15`) for UI context encoder banks.
    SelectPart { part: u8 },
    /// Change the Roland SysEx Device ID (`0x00..=0x1F`, factory default `0x10` = "17").
    SetDeviceId { device_id: u8 },
    /// Toggle host-side Mixer Mute for `part` (adjusts hardware effective level).
    SetPartMute { part: u8, muted: bool },
    /// Toggle host-side Mixer Solo for `part` (adjusts hardware effective levels).
    SetPartSolo { part: u8, soloed: bool },
    /// Switch between Single Module Mode (`Mode1Single`) and Double Module Mode (`Mode2Double`) via `00 00 7F`.
    SetSystemMode(SystemMode),
    /// Switch active UI editing view between Part Group A (1–16) and Group B (17–32).
    SetEditingGroupB(bool),
    /// Replace and diff a single part in Group B (`parts_b[part]`) emitting `[0x50, ...]` DT1 messages.
    UpdatePartB { part: u8, updated: Box<PartState> },
    /// Send Universal General MIDI System On (`F0 7E 7F 09 01 F7`) and initialize GM defaults.
    GmSystemOn,
    /// GS Reset + map all 16 parts to `SC-55`, `SC-88`, or `SC-88Pro` compatibility mode.
    SetMapModeReset(ToneMap),
    /// Initialize parts to the SC-88Pro's built-in CM-64 Sound Map (`docs/SC-88PRO_OM.pdf` p. 117).
    InitCm64Map,
    /// Load one of the 128 built-in Preset Patches (`index: 1..=128`).
    LoadPresetPatch { index: u8 },
    /// Copy a part's sound/modulation/performance settings to another part (preserving Rx channel).
    CopyPart { src: u8, dst: u8 },
    /// Swap two parts' sound/modulation/performance settings (preserving Rx channels).
    SwapParts { a: u8, b: u8 },
    /// Copy a part's 6×11 Modulation Matrix & CC1/CC2 numbers to another part.
    CopyModMatrix { src: u8, dst: u8 },
    /// Copy a part's 12-note Scale Tuning table to another part.
    CopyScaleTuning { src: u8, dst: u8 },
    /// Initialize `part` back to factory GS defaults (preserving its Rx channel).
    InitPart { part: u8 },
    /// Apply bounded musical randomization to `part` / EFX sections cleanly.
    RandomizeSection {
        part: u8,
        seed: u64,
        opts: RandomizeOptions,
    },
    /// Capture Active Part's voice + vibrato/filter/envelope offsets into User Instrument (`20 bX pp`).
    WriteUserInstrument {
        bank_65: bool,
        program: u8,
        from_part: u8,
    },
    /// Recall a User Instrument slot (`CC 0 = 64|65`, `PC = program`) onto `part`.
    RecallUserInstrument {
        part: u8,
        bank_65: bool,
        program: u8,
    },
    /// Store Drum Map 1 or 2 into User Drum Set `#65` (`slot_66 = false`) or `#66` (`slot_66 = true`).
    WriteUserDrumSet {
        slot_66: bool,
        name: String,
        from_map: u8,
    },
    /// Write the current EFX type & parameters into User EFX slot (`0..=63`, type `40 00..3F`).
    WriteUserEfx { slot: u8 },
    /// Recall User Effect slot (`0..=63`) as active EFX (`40 03 00 [0x40, slot]`).
    RecallUserEfx { slot: u8 },
    /// Save current global/FX/EFX state as User Patch `slot` (`0..=15` for `U01..=U16`).
    WriteUserPatch { slot: u8, name: String },
    /// Send 1..=32 sanitized ASCII characters to SC-88Pro LCD via Model ID `45h` (`10 00 00`).
    SendLcdText(String),
    /// Send a 16×16 dot-matrix bitmap frame to LCD page `1..=10` via Model ID `45h` (`10 0p 00/40`).
    SendLcdBitmap { page: u8, pixels: [u16; 16] },
    /// Switch LCD Frame Draw display page (`0` = Bar Display, `1..=10` = Page 1..10) at `10 20 00`.
    SetLcdDisplayPage(u8),
    /// Toggle automatic Model ID `45h` LCD text display on Scene recall / EFX change.
    SetLcdSyncSceneEfx(bool),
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

    fn descriptor(&self) -> DeviceDescriptor {
        DeviceDescriptor {
            midi_output_ports: &["Port A (Parts 1-16)", "Port B (Parts 17-32)"],
            is_multitimbral: true,
            has_independent_efx_sync: true,
        }
    }

    fn secondary_output_port_active(&self, state: &Self::State) -> bool {
        state.double_module_mode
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
        port: u8,
        raw_msg: &[u8],
    ) -> IngestOutcome<Self::ParamId> {
        ingest::ingest_hardware_midi_impl(self, state, port, raw_msg)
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
                select_voice_on_part(state, part, map, bank_msb, program, out);
            }
            Sc88ProCmd::SelectDrumSet { part, map, program } => {
                select_voice_on_part(state, part, map, 0, program, out);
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
            Sc88ProCmd::SetPartScaleTuning { part, offsets } => {
                if part >= 16 {
                    return;
                }
                let clamped: [i8; 12] = std::array::from_fn(|i| offsets[i].clamp(-64, 63));
                state.parts[usize::from(part)].scale_tuning = clamped;
                out.push(encode_part_scale_tuning(
                    state.port,
                    state.device_id,
                    part,
                    &clamped,
                ));
            }
            Sc88ProCmd::ApplyScaleTuningToAllParts { offsets } => {
                let clamped: [i8; 12] = std::array::from_fn(|i| offsets[i].clamp(-64, 63));
                for p in 0u8..16u8 {
                    state.parts[usize::from(p)].scale_tuning = clamped;
                    out.push(encode_part_scale_tuning(
                        state.port,
                        state.device_id,
                        p,
                        &clamped,
                    ));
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
            Sc88ProCmd::SetPartPitchOffsetFineTenths { part, tenths } => {
                if part >= 16 {
                    return;
                }
                let clamped = tenths.clamp(-120, 120);
                state.parts[usize::from(part)].pitch_offset_fine_tenths = clamped;
                out.push(encode_pitch_offset_fine(
                    state.port,
                    state.device_id,
                    part,
                    clamped,
                ));
            }
            Sc88ProCmd::SetVoiceReserve { part, voices } => {
                if part >= 16 {
                    return;
                }
                set_voice_reserve_clamped(&mut state.system.voice_reserve, part, voices);
                out.push(encode_voice_reserve(
                    state.port,
                    state.device_id,
                    &state.system.voice_reserve,
                ));
            }
            Sc88ProCmd::ResetVoiceReserves => {
                state.system.voice_reserve = [0u8; 16];
                out.push(encode_voice_reserve(
                    state.port,
                    state.device_id,
                    &state.system.voice_reserve,
                ));
            }
            Sc88ProCmd::SetPartRxPreset {
                part,
                lock_mixer_and_tones,
            } => {
                let target = if lock_mixer_and_tones {
                    PartRxFilters::lock_mixer_and_tones()
                } else {
                    PartRxFilters::all_on()
                };
                let (start, end) = match part {
                    Some(p) if p < 16 => (p, p + 1),
                    Some(_) => return,
                    None => (0, 16),
                };
                for p in start..end {
                    for &sw in &RxSwitch::ALL {
                        let next = target.get(sw);
                        if state.parts[usize::from(p)].rx_filters.get(sw) != next {
                            Self::set_param_raw_internal(
                                state,
                                Sc88ProParamId::PartRxSwitch {
                                    part: p,
                                    switch: sw,
                                },
                                u8::from(next),
                                out,
                            );
                        }
                    }
                }
            }
            Sc88ProCmd::ApplySuperPartLink { parts, channel } => {
                let ch = channel.min(15);
                for p in parts.into_iter().filter(|&p| p < 16) {
                    Self::set_param_raw_internal(state, Sc88ProParamId::PartRxChannel(p), ch, out);
                }
            }
            Sc88ProCmd::ApplySuperPartDetuneHzTenths { parts, max_tenths } => {
                let valid: Vec<u8> = parts.into_iter().filter(|&p| p < 16).collect();
                let spread_hz = f32::from(max_tenths.clamp(0, 120)) / 10.0;
                for (p, tenths) in valid
                    .iter()
                    .copied()
                    .zip(super_part_hz_tenths(valid.len(), spread_hz))
                {
                    state.parts[usize::from(p)].pitch_offset_fine_tenths = tenths;
                    out.push(encode_pitch_offset_fine(
                        state.port,
                        state.device_id,
                        p,
                        tenths,
                    ));
                }
            }
            Sc88ProCmd::ApplySuperPartDetuneCents {
                parts,
                max_raw_offset,
            } => {
                let valid: Vec<u8> = parts.into_iter().filter(|&p| p < 16).collect();
                let spread_cents = f32::from(max_raw_offset.clamp(0, 63)) * (100.0 / 64.0);
                for (p, fine) in valid
                    .iter()
                    .copied()
                    .zip(super_part_fine_tune(valid.len(), spread_cents))
                {
                    Self::set_param_raw_internal(state, Sc88ProParamId::PartFineTune(p), fine, out);
                }
            }
            Sc88ProCmd::ApplySuperPartPanWidth { parts, width } => {
                let valid: Vec<u8> = parts.into_iter().filter(|&p| p < 16).collect();
                for (p, pan) in valid
                    .iter()
                    .copied()
                    .zip(super_part_pans(valid.len(), width))
                {
                    Self::set_param_raw_internal(state, Sc88ProParamId::PartPan(p), pan, out);
                }
            }
            Sc88ProCmd::ApplySuperPartLevelBalance {
                parts,
                base_level,
                tilt,
            } => {
                let valid: Vec<u8> = parts.into_iter().filter(|&p| p < 16).collect();
                let balance = f32::from(tilt.clamp(-64, 64)) / 64.0;
                for (p, lvl) in
                    valid
                        .iter()
                        .copied()
                        .zip(super_part_levels(valid.len(), base_level, balance))
                {
                    Self::set_param_raw_internal(state, Sc88ProParamId::PartLevel(p), lvl, out);
                }
            }
            Sc88ProCmd::ApplySuperPartTvfTva {
                parts,
                cutoff,
                resonance,
                attack,
                release,
            } => {
                for p in parts.into_iter().filter(|&p| p < 16) {
                    Self::set_param_raw_internal(state, Sc88ProParamId::PartCutoff(p), cutoff, out);
                    Self::set_param_raw_internal(
                        state,
                        Sc88ProParamId::PartResonance(p),
                        resonance,
                        out,
                    );
                    Self::set_param_raw_internal(state, Sc88ProParamId::PartAttack(p), attack, out);
                    Self::set_param_raw_internal(
                        state,
                        Sc88ProParamId::PartRelease(p),
                        release,
                        out,
                    );
                }
            }
            Sc88ProCmd::SelectDrumNote { map, note } => {
                state.selected_drum_map = map.min(1);
                state.selected_drum_note = note & 0x7F;
            }
            Sc88ProCmd::ResetDrumNote { map, note } => {
                let m = map.min(1);
                let n = note & 0x7F;
                if let Some(removed) = state.drum_maps[usize::from(m)].remove(&n) {
                    sync::emit_reset_drum_note(state, m, n, &removed, out);
                }
            }
            Sc88ProCmd::ResetDrumMap(map) => {
                let m = map.min(1);
                let prev = std::mem::take(&mut state.drum_maps[usize::from(m)]);
                for (n, params) in prev.iter() {
                    sync::emit_reset_drum_note(state, m, n, params, out);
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
                    if state.lcd_sync_scene_efx {
                        out.push(encode_lcd_text(
                            state.port,
                            state.device_id,
                            &format!("EFX: {}", algo.name),
                        ));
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
                Self::set_param_raw_internal(
                    state,
                    Sc88ProParamId::EfxParam(param_index),
                    value,
                    out,
                );
            }
            Sc88ProCmd::SetParamRaw { id, value } => {
                Self::set_param_raw_internal(state, id, value, out);
            }
            Sc88ProCmd::SetMasterTuneTenths(tenths) => {
                let clamped = tenths.clamp(-1000, 1000);
                state.system.master_tune_tenths = clamped;
                out.push(encode_master_tune(state.port, state.device_id, clamped));
            }
            Sc88ProCmd::SetPatchName(name) => {
                let sanitized = sanitize_patch_name(&name);
                state.system.patch_name = sanitized.clone();
                out.push(encode_patch_name(state.port, state.device_id, &sanitized));
            }
            Sc88ProCmd::SetSyncSceneNameToLcd(enabled) => {
                state.system.sync_scene_name_to_lcd = enabled;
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
            Sc88ProCmd::SetSystemMode(mode) => {
                state.set_system_mode(mode);
                out.push_sysex_with_min_cooldown(
                    encode_system_mode_set(state.port, state.device_id, mode),
                    50,
                );
            }
            Sc88ProCmd::SetEditingGroupB(group_b) => {
                state.editing_group_b = group_b;
            }
            Sc88ProCmd::UpdatePartB { part, updated } => {
                if part >= 16 {
                    return;
                }
                let prev_slice = state.parts_b.clone();
                state.parts_b[usize::from(part)] = *updated;
                sync::sanitize_state_impl(state);
                sync::emit_part_diff_for_slice(&prev_slice, state, part, true, false, false, out);
            }
            Sc88ProCmd::GmSystemOn => {
                self.reset_state(state);
                for p in state.parts.iter_mut().chain(state.parts_b.iter_mut()) {
                    p.rx_filters.bank_select = false;
                    p.rx_filters.nrpn = false;
                }
                out.push_sysex_with_min_cooldown(encode_gm_system_on(state.port), 50);
            }
            Sc88ProCmd::SetMapModeReset(map) => {
                self.reset_state(state);
                let map0 = map.bank_lsb();
                for p in state.parts.iter_mut().chain(state.parts_b.iter_mut()) {
                    p.map = map;
                    p.tone_map0_number = map0;
                }
                self.reset_messages(state, out);
                let baseline = Sc88ProState::default();
                sync::diff_states_impl(&baseline, state, out);
            }
            Sc88ProCmd::InitCm64Map => {
                self.reset_state(state);
                apply_cm64_map(state);
                self.reset_messages(state, out);
                sync::diff_states_impl(&Sc88ProState::default(), state, out);
            }
            Sc88ProCmd::LoadPresetPatch { index } => {
                if let Some(patch) = catalog().find_preset_patch(index).cloned() {
                    let prev = state.clone();
                    state.system.patch_name = sanitize_patch_name(&patch.name);
                    apply_preset_layer(
                        &mut state.parts[0],
                        &patch.map,
                        patch.bank_msb,
                        patch.program,
                        patch.is_rhythm,
                    );
                    if let Some(ref p2) = patch.part2 {
                        apply_preset_layer(
                            &mut state.parts[1],
                            &p2.map,
                            p2.bank_msb,
                            p2.program,
                            p2.is_rhythm,
                        );
                    }
                    if let Some(efx_idx) = patch.efx_index {
                        if let Some(algo) = catalog().find_efx_by_index(efx_idx) {
                            state.efx.type_msb = algo.type_msb;
                            state.efx.type_lsb = algo.type_lsb;
                            state.efx.params = [0u8; 20];
                            for param in &algo.parameters {
                                if (1..=20).contains(&param.param_index) {
                                    state.efx.params[usize::from(param.param_index - 1)] =
                                        param.default;
                                }
                            }
                            state.parts[0].efx_enabled = true;
                        }
                    } else {
                        state.efx.type_msb = 0;
                        state.efx.type_lsb = 0;
                        state.parts[0].efx_enabled = false;
                    }
                    sync::diff_states_impl(&prev, state, out);
                }
            }
            Sc88ProCmd::CopyPart { src, dst } => {
                let prev = state.clone();
                copy_part(state, src, dst);
                sync::diff_states_impl(&prev, state, out);
            }
            Sc88ProCmd::SwapParts { a, b } => {
                let prev = state.clone();
                swap_parts(state, a, b);
                sync::diff_states_impl(&prev, state, out);
            }
            Sc88ProCmd::CopyModMatrix { src, dst } => {
                let prev = state.clone();
                copy_mod_matrix(state, src, dst);
                sync::diff_states_impl(&prev, state, out);
            }
            Sc88ProCmd::CopyScaleTuning { src, dst } => {
                let prev = state.clone();
                copy_scale_tuning(state, src, dst);
                sync::diff_states_impl(&prev, state, out);
            }
            Sc88ProCmd::InitPart { part } => {
                let prev = state.clone();
                init_part(state, part);
                sync::diff_states_impl(&prev, state, out);
            }
            Sc88ProCmd::RandomizeSection { part, seed, opts } => {
                let prev = state.clone();
                randomize_section(state, part, seed, opts);
                sync::diff_states_impl(&prev, state, out);
            }
            Sc88ProCmd::WriteUserInstrument {
                bank_65,
                program,
                from_part,
            } => {
                if from_part >= 16 {
                    return;
                }
                let bank_idx = u8::from(bank_65);
                let pp = program & 0x7F;
                let src = &state.parts[usize::from(from_part)];
                let slot = UserInstrumentSlot {
                    source_map: src.map,
                    source_bank_msb: src.bank_msb,
                    source_program: src.program,
                    vib_rate: src.vibrato_rate,
                    vib_depth: src.vibrato_depth,
                    cutoff: src.cutoff,
                    resonance: src.resonance,
                    attack: src.attack,
                    decay: src.decay,
                    release: src.release,
                    vib_delay: src.vibrato_delay,
                };
                let wire: [u8; 11] = [
                    tone_map_to_source_byte(slot.source_map),
                    slot.source_bank_msb,
                    slot.source_program,
                    slot.vib_rate,
                    slot.vib_depth,
                    slot.cutoff,
                    slot.resonance,
                    slot.attack,
                    slot.decay,
                    slot.release,
                    slot.vib_delay,
                ];
                state
                    .user_memory
                    .instruments
                    .insert(user_instrument_key(bank_idx, pp), slot);
                for pkt in encode_user_instrument(state.port, state.device_id, bank_idx, pp, wire) {
                    out.push(pkt);
                }
            }
            Sc88ProCmd::RecallUserInstrument {
                part,
                bank_65,
                program,
            } => {
                let msb = if bank_65 { 65 } else { 64 };
                select_voice_on_part(state, part, ToneMap::Sc88Pro, msb, program & 0x7F, out);
            }
            Sc88ProCmd::WriteUserDrumSet {
                slot_66,
                name,
                from_map,
            } => {
                let idx = usize::from(slot_66);
                let clean_name = sanitize_ascii_len(&name, 12);
                let notes = state.drum_maps[usize::from(from_map.min(1))].clone();
                let mut pkts = vec![encode_user_drum_name(
                    state.port,
                    state.device_id,
                    idx as u8,
                    &clean_name,
                )];
                for (note, params) in notes.iter() {
                    for &field in &DrumNoteField::ALL {
                        if let Some(val) = params.get(field) {
                            pkts.push(encode_user_drum_param(
                                state.port,
                                state.device_id,
                                idx as u8,
                                field.addr_nibble(),
                                note,
                                val,
                            ));
                        }
                    }
                }
                state.user_memory.drum_sets[idx] = Some(UserDrumSetSlot {
                    name: clean_name,
                    notes,
                    source_map: ToneMap::Sc88Pro,
                    source_program: 0,
                });
                for pkt in pkts {
                    out.push(pkt);
                }
            }
            Sc88ProCmd::WriteUserEfx { slot } => {
                let pp = slot.min(63);
                let entry = UserEfxSlot::from_efx_state(&state.efx);
                for pkt in encode_user_efx(
                    state.port,
                    state.device_id,
                    pp,
                    entry.source_type_msb,
                    entry.source_type_lsb,
                    &entry.params,
                ) {
                    out.push(pkt);
                }
                state.user_memory.efx.insert(pp, entry);
            }
            Sc88ProCmd::RecallUserEfx { slot } => {
                let pp = slot.min(63);
                state.efx.type_msb = 0x40;
                state.efx.type_lsb = pp;
                out.push(encode_gs_dt1(
                    state.port,
                    state.device_id,
                    [0x40, 0x03, 0x00],
                    &[0x40, pp],
                    false,
                ));
            }
            Sc88ProCmd::WriteUserPatch { slot, name } => {
                let pp = slot.min(15);
                let clean_name = sanitize_patch_name(&name);
                out.push(encode_user_patch_name(
                    state.port,
                    state.device_id,
                    pp,
                    &clean_name,
                ));
                state.user_memory.patches.insert(
                    pp,
                    UserPatchSlot {
                        name: clean_name,
                        system: state.system.clone(),
                        reverb: state.reverb.clone(),
                        chorus: state.chorus.clone(),
                        delay: state.delay.clone(),
                        eq: state.eq.clone(),
                        efx: state.efx.clone(),
                    },
                );
            }
            Sc88ProCmd::SendLcdText(text) => {
                state.lcd_text = sanitize_ascii_len(&text, 32);
                out.push(encode_lcd_text(
                    state.port,
                    state.device_id,
                    &state.lcd_text,
                ));
            }
            Sc88ProCmd::SendLcdBitmap { page, pixels } => {
                state.lcd_bitmap = pixels;
                let p = page.clamp(1, 10);
                out.push(encode_lcd_bitmap_page(
                    state.port,
                    state.device_id,
                    p,
                    &state.lcd_bitmap,
                ));
            }
            Sc88ProCmd::SetLcdDisplayPage(page) => {
                out.push(encode_lcd_display_page(
                    state.port,
                    state.device_id,
                    page.min(10),
                ));
            }
            Sc88ProCmd::SetLcdSyncSceneEfx(enabled) => {
                state.lcd_sync_scene_efx = enabled;
            }
        }
    }

    fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32> {
        if *id == Sc88ProParamId::MasterTune {
            let clamped = state.system.master_tune_tenths.clamp(-1000, 1000);
            return Some(((f32::from(clamped) + 1000.0) / 2000.0).clamp(0.0, 1.0));
        }
        if let Sc88ProParamId::PartPitchOffsetFine(p) = *id {
            let part = state.parts.get(usize::from(p))?;
            let clamped = part.pitch_offset_fine_tenths.clamp(-120, 120);
            return Some(((f32::from(clamped) + 120.0) / 240.0).clamp(0.0, 1.0));
        }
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
            if let Some(algo) = catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb) {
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
        let clamped_norm = norm.clamp(0.0, 1.0);
        if *id == Sc88ProParamId::MasterTune {
            let tenths = ((clamped_norm * 2000.0).round() as i16 - 1000).clamp(-1000, 1000);
            state.system.master_tune_tenths = tenths;
            out.push(encode_master_tune(state.port, state.device_id, tenths));
            return;
        }
        if let Sc88ProParamId::PartPitchOffsetFine(p) = *id {
            if p < 16 {
                let tenths = ((clamped_norm * 240.0).round() as i16 - 120).clamp(-120, 120);
                state.parts[usize::from(p)].pitch_offset_fine_tenths = tenths;
                out.push(encode_pitch_offset_fine(
                    state.port,
                    state.device_id,
                    p,
                    tenths,
                ));
            }
            return;
        }
        let Some((min_v, max_v)) = Self::param_bounds(state, id) else {
            return;
        };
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
            3 => {
                let mut slots = [None; 8];
                if let Some(algo) =
                    catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
                {
                    let ordered = crate::sc88pro_viz::visual_efx_param_order(algo);
                    for (slot, param_idx) in slots.iter_mut().zip(ordered) {
                        *slot = Some(EfxParam(param_idx));
                    }
                }
                slots
            }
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
            7 => [
                Some(PartRxChannel(p)),
                Some(PartMonoPoly(p)),
                Some(PartKeyRangeLow(p)),
                Some(PartKeyRangeHigh(p)),
                Some(PartVelSenseDepth(p)),
                Some(PartVelSenseOffset(p)),
                Some(PartPitchOffsetFine(p)),
                Some(VoiceReserve(p)),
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

    fn modulator_quick_binds(&self, state: &Self::State) -> Vec<ModQuickBind> {
        let part_idx = state.selected_part.min(15);
        let p = &state.parts[usize::from(part_idx)];
        let ch = if p.midi_channel < 16 {
            p.midi_channel
        } else {
            part_idx
        };
        let mut binds = vec![
            ModQuickBind {
                label: format!("Active Part CC1 (CC#{})", p.mod_matrix.cc1_num),
                channel: ch,
                cc: p.mod_matrix.cc1_num,
            },
            ModQuickBind {
                label: format!("Active Part CC2 (CC#{})", p.mod_matrix.cc2_num),
                channel: ch,
                cc: p.mod_matrix.cc2_num,
            },
        ];
        let (lbl1, cc1) = match state.efx.control_source_1 {
            1..=95 => (
                format!("EFX Ctrl Src 1 (CC#{})", state.efx.control_source_1),
                state.efx.control_source_1,
            ),
            _ => ("EFX Ctrl Src 1 (CC#16)".to_string(), 16),
        };
        binds.push(ModQuickBind {
            label: lbl1,
            channel: ch,
            cc: cc1,
        });
        let (lbl2, cc2) = match state.efx.control_source_2 {
            1..=95 => (
                format!("EFX Ctrl Src 2 (CC#{})", state.efx.control_source_2),
                state.efx.control_source_2,
            ),
            _ => ("EFX Ctrl Src 2 (CC#17)".to_string(), 17),
        };
        binds.push(ModQuickBind {
            label: lbl2,
            channel: ch,
            cc: cc2,
        });
        binds
    }

    fn reset_state(&self, state: &mut Self::State) {
        let device_id = state.device_id;
        let port = state.port;
        let omni_device_rx = state.omni_device_rx;
        let sync_scene_lcd = state.system.sync_scene_name_to_lcd;
        let user_memory = state.user_memory.clone();
        let lcd_text = state.lcd_text.clone();
        let lcd_bitmap = state.lcd_bitmap;
        let lcd_sync_scene_efx = state.lcd_sync_scene_efx;
        let syx_capture = state.syx_capture.clone();
        *state = Sc88ProState {
            device_id,
            port,
            omni_device_rx,
            user_memory,
            lcd_text,
            lcd_bitmap,
            lcd_sync_scene_efx,
            syx_capture,
            ..Sc88ProState::default()
        };
        state.system.sync_scene_name_to_lcd = sync_scene_lcd;
    }

    fn sanitize_state(&self, state: &mut Self::State) {
        sync::sanitize_state_impl(state);
    }

    fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue) {
        self.diff_states(&Sc88ProState::default(), state, out);
    }

    fn diff_states(&self, from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
        sync::diff_states_impl(from, to, out);
    }

    fn sync_scope(&self, state: &Self::State, scope: SyncScope, out: &mut OutboundQueue) {
        sync::sync_scope_impl(self, state, scope, out);
    }

    fn on_scene_recalled(
        &self,
        prev: &Self::State,
        state: &mut Self::State,
        scene_name: &str,
        out: &mut OutboundQueue,
    ) {
        state.system.sync_scene_name_to_lcd = prev.system.sync_scene_name_to_lcd;
        state.lcd_sync_scene_efx = prev.lcd_sync_scene_efx;
        if state.system.sync_scene_name_to_lcd {
            let sanitized = sanitize_patch_name(scene_name);
            state.system.patch_name = sanitized.clone();
            out.push(encode_patch_name(state.port, state.device_id, &sanitized));
        }
        if state.lcd_sync_scene_efx {
            let txt = sanitize_ascii_len(scene_name, 32);
            state.lcd_text = txt.clone();
            out.push(encode_lcd_text(state.port, state.device_id, &txt));
        }
    }
}

fn apply_preset_layer(
    part: &mut PartState,
    map: &ToneMap,
    bank_msb: u8,
    program: u8,
    is_rhythm: bool,
) {
    part.map = *map;
    part.bank_msb = bank_msb & 0x7F;
    part.program = program & 0x7F;
    part.set_rhythm_mode(if is_rhythm {
        RhythmMode::DrumMap1
    } else {
        RhythmMode::Normal
    });
}

fn apply_cm64_map(state: &mut Sc88ProState) {
    // Roland SC-88Pro Owner's Manual p. 117: CM-64 sound map table
    const CM64_VOICES: [(u8, u8, u8); 16] = [
        (127, 0, 64),    // P01 Acou Piano 1 (127/001), Pan 0
        (127, 68, 54),   // P02 Slap Bass 1 (127/069), L10
        (127, 48, 54),   // P03 Str Sect 1 (127/049), L10
        (127, 95, 54),   // P04 Brs Sect 1 (127/096), L10
        (127, 78, 54),   // P05 Sax 1 (127/079), L10
        (127, 41, 18),   // P06 Ice Rain (127/042), L46
        (127, 3, 91),    // P07 Elec Piano 1 (127/004), R27
        (127, 110, 1),   // P08 Bottleblow (127/111), L63
        (127, 122, 127), // P09 Orche Hit (127/123), R63
        (0, 127, 64),    // P10 CM-64/32L Drum Set (128), Pan 0
        (126, 27, 64),   // P11 FRETLESS 1 (126/028), Pan 0
        (126, 29, 81),   // P12 CHOIR 1 (126/030), R17
        (126, 0, 64),    // P13 A.PIANO 1 (126/001), Pan 0
        (126, 37, 99),   // P14 E.ORGAN 2 (126/038), R35
        (126, 13, 27),   // P15 E.GUITAR 1 (126/014), L37
        (126, 46, 45),   // P16 SOFT TP 1 (126/047), L19
    ];
    state.system.master_volume = 127;
    state.reverb.level = 64;
    state.chorus.level = 64;
    for (i, &(msb, prog, pan)) in CM64_VOICES.iter().enumerate() {
        let p = &mut state.parts[i];
        p.map = ToneMap::Sc55;
        p.tone_map0_number = 1;
        p.bank_msb = msb;
        p.program = prog;
        p.level = 100;
        p.pan = pan;
        p.random_pan = false;
        p.reverb_send = 64;
        p.chorus_send = 0;
        p.pitch_bend_range = 0x40 + 12;
        p.mod_matrix.set(ModSource::Bend, ModDest::Pitch, 0x40 + 12);
        p.mod_matrix.set(ModSource::Mod, ModDest::Lfo1PitchDepth, 4);
        p.set_rhythm_mode(if i == 9 {
            RhythmMode::DrumMap1
        } else {
            RhythmMode::Normal
        });
    }
}

fn select_voice_on_part(
    state: &mut Sc88ProState,
    part: u8,
    map: ToneMap,
    bank_msb: u8,
    program: u8,
    out: &mut OutboundQueue,
) {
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
