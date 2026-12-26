//! Yamaha Reface CS synthesizer driver (`SynthDevice` implementation).

use midi_host_core::{is_midi_realtime, IngestOutcome, OutboundQueue, SyncScope, SynthDevice};
use serde::{Deserialize, Serialize};

use crate::yamaha::{
    bulk_dump_packet, dump_request_packet, midi_control_packet, param_change_packet,
    parse_yamaha_sysex, receive_channel_packet, YamahaMessage, BULK_FOOTER_ADDR, BULK_HEADER_ADDR,
    MODEL_CS,
};

/// Tone Generator Common parameter block size in bytes (`30 00 00 .. 30 00 15`).
pub const CS_TG_LEN: usize = 22;

/// Tone Generator base address (`30 00 00`).
pub const CS_TG_BASE_ADDR: [u8; 3] = [0x30, 0x00, 0x00];

/// Clean Multi-saw init patch for the 22-byte Reface CS TG Common block.
pub const CS_INIT_TG_BYTES: [u8; CS_TG_LEN] = [
    127, // 0x00 Volume (0..127)
    0,   // 0x01 reserved
    0,   // 0x02 LFO Assign (0=Off)
    0,   // 0x03 LFO Depth
    64,  // 0x04 LFO Speed
    0,   // 0x05 Portamento (0=Poly)
    0,   // 0x06 OSC Type (0=Multi-saw)
    0,   // 0x07 OSC Texture
    0,   // 0x08 OSC Mod
    127, // 0x09 Filter Cutoff
    0,   // 0x0A Filter Resonance
    0,   // 0x0B EG Balance (0=AEG max)
    0,   // 0x0C EG A (attack)
    64,  // 0x0D EG D (decay)
    127, // 0x0E EG S (sustain)
    20,  // 0x0F EG R (release)
    4,   // 0x10 Effect Type (4=Off/Thru)
    0,   // 0x11 Effect Depth
    64,  // 0x12 Effect Rate
    0,   // 0x13 reserved
    0,   // 0x14 reserved
    0,   // 0x15 reserved
];

/// Transient multi-frame Bulk Dump assembly buffer (never persisted to JSON).
#[derive(Clone, Debug, Default)]
pub struct CsBulkBuffer {
    pub in_bulk: bool,
    pub tg: Option<[u8; CS_TG_LEN]>,
}

fn default_patch_name() -> String {
    "Init Saw".to_string()
}

fn default_tg_bytes() -> [u8; CS_TG_LEN] {
    CS_INIT_TG_BYTES
}

fn default_true() -> bool {
    true
}

/// Complete serializable state of the Yamaha Reface CS.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RefaceCsState {
    /// Yamaha SysEx Device ID (`0..=15`, default `0`).
    #[serde(default)]
    pub device_id: u8,
    /// Active MIDI channel (`0..=15`, default `0` = Ch 1).
    #[serde(default)]
    pub midi_channel: u8,
    /// Accept incoming hardware CCs on any MIDI channel when `true` (default `true`).
    #[serde(default = "default_true")]
    pub omni_hw_rx: bool,
    /// Software patch name metadata (Reface CS has no onboard voice memory).
    #[serde(default = "default_patch_name")]
    pub patch_name: String,
    /// 22-byte Tone Generator Common block (`30 00 00`).
    #[serde(default = "default_tg_bytes")]
    pub tg_bytes: [u8; CS_TG_LEN],
    /// Transient bulk-dump staging buffer between `0E 0F 00` and `0F 0F 00`.
    #[serde(skip)]
    pub bulk_buffer: CsBulkBuffer,
    /// Monotonic counter incremented whenever a hardware Bulk Dump commits into `tg_bytes`.
    #[serde(skip)]
    pub bulk_ingest_seq: u64,
}

impl Default for RefaceCsState {
    fn default() -> Self {
        Self {
            device_id: 0,
            midi_channel: 0,
            omni_hw_rx: true,
            patch_name: default_patch_name(),
            tg_bytes: CS_INIT_TG_BYTES,
            bulk_buffer: CsBulkBuffer::default(),
            bulk_ingest_seq: 0,
        }
    }
}

impl PartialEq for RefaceCsState {
    fn eq(&self, other: &Self) -> bool {
        self.device_id == other.device_id
            && self.midi_channel == other.midi_channel
            && self.omni_hw_rx == other.omni_hw_rx
            && self.patch_name == other.patch_name
            && self.tg_bytes == other.tg_bytes
    }
}

impl Eq for RefaceCsState {}

impl RefaceCsState {
    /// Reads a parameter's raw value from `tg_bytes`.
    #[inline]
    pub fn param(&self, id: RefaceCsParamId) -> u8 {
        self.tg_bytes[id.offset()]
    }

    /// Writes a clamped parameter value into `tg_bytes`.
    #[inline]
    pub fn set_param(&mut self, id: RefaceCsParamId, value: u8) -> u8 {
        let clamped = id.clamp(value);
        self.tg_bytes[id.offset()] = clamped;
        clamped
    }

    /// Clamps all editable fields and clears reserved bytes to zero.
    pub fn sanitize(&mut self) {
        self.device_id &= 0x0F;
        self.midi_channel &= 0x0F;
        sanitize_cs_tg_bytes(&mut self.tg_bytes);
    }
}

fn sanitize_cs_tg_bytes(bytes: &mut [u8; CS_TG_LEN]) {
    bytes[0x00] = bytes[0x00].min(127);
    bytes[0x01] = 0; // reserved
    bytes[0x02] = bytes[0x02].min(4);
    bytes[0x03] = bytes[0x03].min(127);
    bytes[0x04] = bytes[0x04].min(127);
    bytes[0x05] = bytes[0x05].min(127);
    bytes[0x06] = bytes[0x06].min(4);
    bytes[0x07] = bytes[0x07].min(127);
    bytes[0x08] = bytes[0x08].min(127);
    bytes[0x09] = bytes[0x09].min(127);
    bytes[0x0A] = bytes[0x0A].min(127);
    bytes[0x0B] = bytes[0x0B].min(127);
    bytes[0x0C] = bytes[0x0C].min(127);
    bytes[0x0D] = bytes[0x0D].min(127);
    bytes[0x0E] = bytes[0x0E].min(127);
    bytes[0x0F] = bytes[0x0F].min(127);
    bytes[0x10] = bytes[0x10].min(4);
    bytes[0x11] = bytes[0x11].min(127);
    bytes[0x12] = bytes[0x12].min(127);
    bytes[0x13] = 0;
    bytes[0x14] = 0;
    bytes[0x15] = 0;
}

/// Automatable / MIDI-learnable parameter identifiers for the Yamaha Reface CS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RefaceCsParamId {
    Volume,
    LfoAssign,
    LfoDepth,
    LfoSpeed,
    Portamento,
    OscType,
    OscTexture,
    OscMod,
    Cutoff,
    Resonance,
    EgBalance,
    EgAttack,
    EgDecay,
    EgSustain,
    EgRelease,
    EffectType,
    EffectDepth,
    EffectRate,
}

impl RefaceCsParamId {
    /// Byte offset inside the 22-byte TG Common block (`30 00 <offset>`).
    pub const fn offset(self) -> usize {
        match self {
            Self::Volume => 0x00,
            Self::LfoAssign => 0x02,
            Self::LfoDepth => 0x03,
            Self::LfoSpeed => 0x04,
            Self::Portamento => 0x05,
            Self::OscType => 0x06,
            Self::OscTexture => 0x07,
            Self::OscMod => 0x08,
            Self::Cutoff => 0x09,
            Self::Resonance => 0x0A,
            Self::EgBalance => 0x0B,
            Self::EgAttack => 0x0C,
            Self::EgDecay => 0x0D,
            Self::EgSustain => 0x0E,
            Self::EgRelease => 0x0F,
            Self::EffectType => 0x10,
            Self::EffectDepth => 0x11,
            Self::EffectRate => 0x12,
        }
    }

    /// Inclusive valid raw range `(min, max)` for this parameter.
    pub const fn range(self) -> (u8, u8) {
        match self {
            Self::LfoAssign | Self::OscType | Self::EffectType => (0, 4),
            _ => (0, 127),
        }
    }

    /// Clamps `raw` to this parameter's valid range.
    #[inline]
    pub fn clamp(self, raw: u8) -> u8 {
        let (lo, hi) = self.range();
        raw.clamp(lo, hi)
    }

    /// Default init-patch value for this parameter.
    #[inline]
    pub const fn default_value(self) -> u8 {
        CS_INIT_TG_BYTES[self.offset()]
    }

    /// Looks up a parameter by TG block offset, returning `None` for reserved bytes.
    pub const fn from_offset(offset: usize) -> Option<Self> {
        match offset {
            0x00 => Some(Self::Volume),
            0x02 => Some(Self::LfoAssign),
            0x03 => Some(Self::LfoDepth),
            0x04 => Some(Self::LfoSpeed),
            0x05 => Some(Self::Portamento),
            0x06 => Some(Self::OscType),
            0x07 => Some(Self::OscTexture),
            0x08 => Some(Self::OscMod),
            0x09 => Some(Self::Cutoff),
            0x0A => Some(Self::Resonance),
            0x0B => Some(Self::EgBalance),
            0x0C => Some(Self::EgAttack),
            0x0D => Some(Self::EgDecay),
            0x0E => Some(Self::EgSustain),
            0x0F => Some(Self::EgRelease),
            0x10 => Some(Self::EffectType),
            0x11 => Some(Self::EffectDepth),
            0x12 => Some(Self::EffectRate),
            _ => None,
        }
    }
}

/// High-level edit commands emitted by the Reface CS UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefaceCsCmd {
    /// Update a TG parameter and emit a coalesced Parameter Change SysEx.
    SetParam { param: RefaceCsParamId, value: u8 },
    /// Update software patch name metadata (no MIDI emitted).
    SetPatchName(String),
    /// Update Yamaha SysEx Device ID (`0..=15`).
    SetDeviceId(u8),
    /// Update active MIDI channel (`0..=15`).
    SetMidiChannel(u8),
    /// Transmit System Parameter Change (`00 00 01`) to set the hardware's MIDI Receive Channel
    /// (`0..=15` = Ch 1..16, `16` = All).
    SetReceiveChannel(u8),
    /// Load a complete 22-byte TG patch (e.g. from local patch bank) and sync via Bulk Dump.
    LoadPatch {
        patch_name: Option<String>,
        tg_bytes: [u8; CS_TG_LEN],
    },
    /// Send a Dump Request (`0E 0F 00`) to pull the live edit buffer from hardware.
    RequestHardwareState,
}

/// Yamaha Reface CS hardware driver.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefaceCs;

impl RefaceCs {
    pub const fn new() -> Self {
        Self
    }

    /// Emits the complete 3-frame Bulk Dump (61 bytes total) in strict FIFO order.
    pub fn emit_bulk_dump(&self, state: &RefaceCsState, out: &mut OutboundQueue) {
        let dev = state.device_id & 0x0F;
        out.push(bulk_dump_packet(0, dev, MODEL_CS, BULK_HEADER_ADDR, &[]));
        out.push(bulk_dump_packet(
            0,
            dev,
            MODEL_CS,
            CS_TG_BASE_ADDR,
            &state.tg_bytes,
        ));
        out.push(bulk_dump_packet(0, dev, MODEL_CS, BULK_FOOTER_ADDR, &[]));
    }
}

fn decode_cs_5way_cc(cc_val: u8) -> u8 {
    match cc_val & 0x7F {
        0..=25 => 0,
        26..=51 => 1,
        52..=76 => 2,
        77..=102 => 3,
        _ => 4,
    }
}

fn decode_cs_cc(cc: u8, val: u8) -> Option<(RefaceCsParamId, u8)> {
    let v = val & 0x7F;
    match cc {
        78 => Some((RefaceCsParamId::LfoAssign, decode_cs_5way_cc(v))),
        77 => Some((RefaceCsParamId::LfoDepth, v)),
        76 => Some((RefaceCsParamId::LfoSpeed, v)),
        20 => Some((RefaceCsParamId::Portamento, v)),
        80 => Some((RefaceCsParamId::OscType, decode_cs_5way_cc(v))),
        81 => Some((RefaceCsParamId::OscTexture, v)),
        82 => Some((RefaceCsParamId::OscMod, v)),
        74 => Some((RefaceCsParamId::Cutoff, v)),
        71 => Some((RefaceCsParamId::Resonance, v)),
        83 => Some((RefaceCsParamId::EgBalance, v)),
        73 => Some((RefaceCsParamId::EgAttack, v)),
        75 => Some((RefaceCsParamId::EgDecay, v)),
        79 => Some((RefaceCsParamId::EgSustain, v)),
        72 => Some((RefaceCsParamId::EgRelease, v)),
        17 => Some((RefaceCsParamId::EffectType, decode_cs_5way_cc(v))),
        18 => Some((RefaceCsParamId::EffectDepth, v)),
        19 => Some((RefaceCsParamId::EffectRate, v)),
        _ => None,
    }
}

impl SynthDevice for RefaceCs {
    type State = RefaceCsState;
    type ParamId = RefaceCsParamId;
    type EditCmd = RefaceCsCmd;

    fn name(&self) -> &'static str {
        "Yamaha Reface CS"
    }

    fn clap_id(&self) -> &'static str {
        "com.soundeasel.reface-cs"
    }

    fn vendor(&self) -> &'static str {
        "SoundEasel"
    }

    fn descriptor(&self) -> midi_host_core::DeviceDescriptor {
        midi_host_core::DeviceDescriptor::default()
    }

    fn default_sysex_cooldown_ms(&self) -> u32 {
        20
    }

    fn max_polyphony(&self) -> u16 {
        8
    }

    fn supports_hardware_pull(&self) -> bool {
        true
    }

    fn request_hardware_state(&self, state: &Self::State, out: &mut OutboundQueue) {
        out.push(dump_request_packet(
            0,
            state.device_id & 0x0F,
            MODEL_CS,
            BULK_HEADER_ADDR,
        ));
    }

    fn set_hardware_sync_mode(&self, state: &Self::State, enabled: bool, out: &mut OutboundQueue) {
        if enabled {
            out.push(midi_control_packet(0, state.device_id, MODEL_CS, true));
        }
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

        // Handle Yamaha Reface CS SysEx
        if raw_msg[0] == 0xF0 {
            let Some(msg) = parse_yamaha_sysex(raw_msg, MODEL_CS) else {
                return IngestOutcome::Ignored;
            };
            match msg {
                YamahaMessage::BulkDump { addr, data, .. } => {
                    if addr == BULK_HEADER_ADDR {
                        state.bulk_buffer.in_bulk = true;
                        state.bulk_buffer.tg = None;
                        return IngestOutcome::Partial;
                    }
                    if addr == CS_TG_BASE_ADDR && data.len() == CS_TG_LEN {
                        let mut tg = [0u8; CS_TG_LEN];
                        tg.copy_from_slice(data);
                        sanitize_cs_tg_bytes(&mut tg);
                        if state.bulk_buffer.in_bulk {
                            state.bulk_buffer.tg = Some(tg);
                            return IngestOutcome::Partial;
                        }
                        state.tg_bytes = tg;
                        state.bulk_ingest_seq = state.bulk_ingest_seq.wrapping_add(1);
                        return IngestOutcome::StateChanged {
                            touched_param: None,
                            request_pull: false,
                        };
                    }
                    if addr == BULK_FOOTER_ADDR {
                        state.bulk_buffer.in_bulk = false;
                        if let Some(tg) = state.bulk_buffer.tg.take() {
                            state.tg_bytes = tg;
                            state.bulk_ingest_seq = state.bulk_ingest_seq.wrapping_add(1);
                            return IngestOutcome::StateChanged {
                                touched_param: None,
                                request_pull: false,
                            };
                        }
                        return IngestOutcome::Ignored;
                    }
                    return IngestOutcome::Ignored;
                }
                YamahaMessage::ParamChange { addr, data, .. } => {
                    if addr[0] == 0x30 && addr[1] == 0x00 {
                        let start = usize::from(addr[2]);
                        let mut changed_count = 0usize;
                        let mut last_touched = None;
                        for (i, &val) in data.iter().enumerate() {
                            let off = start + i;
                            if let Some(param) = RefaceCsParamId::from_offset(off) {
                                let clamped = param.clamp(val);
                                if state.tg_bytes[off] != clamped {
                                    state.tg_bytes[off] = clamped;
                                    changed_count += 1;
                                    last_touched = Some(param);
                                }
                            }
                        }
                        return if changed_count > 0 {
                            IngestOutcome::StateChanged {
                                touched_param: if changed_count == 1 {
                                    last_touched
                                } else {
                                    None
                                },
                                request_pull: false,
                            }
                        } else {
                            IngestOutcome::Ignored
                        };
                    }
                    return IngestOutcome::Ignored;
                }
            }
        }

        // Handle front-panel Control Change when MIDI Control is ON
        if (raw_msg[0] & 0xF0) == 0xB0 && raw_msg.len() >= 3 {
            let ch = raw_msg[0] & 0x0F;
            if !state.omni_hw_rx && ch != (state.midi_channel & 0x0F) {
                return IngestOutcome::Ignored;
            }
            let cc = raw_msg[1] & 0x7F;
            let val = raw_msg[2] & 0x7F;
            if let Some((param, decoded)) = decode_cs_cc(cc, val) {
                let clamped = param.clamp(decoded);
                if state.tg_bytes[param.offset()] != clamped {
                    state.tg_bytes[param.offset()] = clamped;
                    return IngestOutcome::StateChanged {
                        touched_param: Some(param),
                        request_pull: false,
                    };
                }
            }
        }

        IngestOutcome::Ignored
    }

    fn recognizes_hardware_cc(&self, state: &Self::State, channel: u8, cc: u8) -> bool {
        (state.omni_hw_rx || (channel & 0x0F) == (state.midi_channel & 0x0F))
            && decode_cs_cc(cc, 0).is_some()
    }

    fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue) {
        match cmd {
            RefaceCsCmd::SetParam { param, value } => {
                let v = state.set_param(param, value);
                let off = param.offset() as u8;
                out.push(param_change_packet(
                    0,
                    state.device_id & 0x0F,
                    MODEL_CS,
                    [0x30, 0x00, off],
                    &[v],
                ));
            }
            RefaceCsCmd::SetPatchName(name) => {
                state.patch_name = name;
            }
            RefaceCsCmd::SetDeviceId(id) => {
                state.device_id = id & 0x0F;
            }
            RefaceCsCmd::SetMidiChannel(ch) => {
                state.midi_channel = ch & 0x0F;
            }
            RefaceCsCmd::SetReceiveChannel(rx_ch) => {
                out.push(receive_channel_packet(0, state.device_id, MODEL_CS, rx_ch));
            }
            RefaceCsCmd::LoadPatch {
                patch_name,
                mut tg_bytes,
            } => {
                sanitize_cs_tg_bytes(&mut tg_bytes);
                state.tg_bytes = tg_bytes;
                if let Some(name) = patch_name {
                    state.patch_name = name;
                }
                self.emit_bulk_dump(state, out);
            }
            RefaceCsCmd::RequestHardwareState => {
                self.request_hardware_state(state, out);
            }
        }
    }

    fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32> {
        let (lo, hi) = id.range();
        let span = f32::from(hi.saturating_sub(lo)).max(1.0);
        let raw = state.param(*id).clamp(lo, hi);
        Some(f32::from(raw.saturating_sub(lo)) / span)
    }

    fn set_param_norm(
        &self,
        state: &mut Self::State,
        id: &Self::ParamId,
        norm: f32,
        out: &mut OutboundQueue,
    ) {
        let (lo, hi) = id.range();
        let span = f32::from(hi.saturating_sub(lo));
        let raw = lo + (norm.clamp(0.0, 1.0) * span).round() as u8;
        self.apply_edit(
            state,
            RefaceCsCmd::SetParam {
                param: *id,
                value: raw,
            },
            out,
        );
    }

    fn context_bank(&self, _state: &Self::State, _tab_id: u8) -> [Option<Self::ParamId>; 8] {
        // Launchkey CC 21..=28 (strictly left-to-right across UI):
        // Osc Texture, Osc Mod, LFO Depth, Cutoff, Resonance, EG Attack, EG Release, FX Depth
        [
            Some(RefaceCsParamId::OscTexture),
            Some(RefaceCsParamId::OscMod),
            Some(RefaceCsParamId::LfoDepth),
            Some(RefaceCsParamId::Cutoff),
            Some(RefaceCsParamId::Resonance),
            Some(RefaceCsParamId::EgAttack),
            Some(RefaceCsParamId::EgRelease),
            Some(RefaceCsParamId::EffectDepth),
        ]
    }

    fn active_part_channel(&self, state: &Self::State) -> Option<u8> {
        Some(state.midi_channel & 0x0F)
    }

    fn reset_messages(&self, _state: &Self::State, _out: &mut OutboundQueue) {
        // Reface CS has no separate MIDI Reset SysEx; Bulk Dump overwrites the edit buffer atomically.
    }

    fn reset_state(&self, state: &mut Self::State) {
        let dev_id = state.device_id;
        let ch = state.midi_channel;
        let omni = state.omni_hw_rx;
        *state = RefaceCsState::default();
        state.device_id = dev_id;
        state.midi_channel = ch;
        state.omni_hw_rx = omni;
    }

    fn sanitize_state(&self, state: &mut Self::State) {
        state.sanitize();
    }

    fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue) {
        self.emit_bulk_dump(state, out);
    }

    fn sync_hardware(&self, state: &Self::State, out: &mut OutboundQueue) {
        self.emit_bulk_dump(state, out);
    }

    fn diff_states(&self, from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
        let mut changed_offsets = Vec::new();
        for off in 0..CS_TG_LEN {
            if RefaceCsParamId::from_offset(off).is_some() && from.tg_bytes[off] != to.tg_bytes[off]
            {
                changed_offsets.push(off);
            }
        }
        if changed_offsets.is_empty() {
            return;
        }
        // When many bytes differ, a 3-frame Bulk Dump (61 B) is faster and atomic.
        if changed_offsets.len() > 8 {
            self.emit_bulk_dump(to, out);
            return;
        }
        let dev = to.device_id & 0x0F;
        for off in changed_offsets {
            out.push(param_change_packet(
                0,
                dev,
                MODEL_CS,
                [0x30, 0x00, off as u8],
                &[to.tg_bytes[off]],
            ));
        }
    }

    fn sync_scope(&self, state: &Self::State, scope: SyncScope, out: &mut OutboundQueue) {
        match scope {
            SyncScope::Full | SyncScope::ActivePart => self.sync_hardware(state, out),
            SyncScope::EfxOnly => {
                let dev = state.device_id & 0x0F;
                for param in [
                    RefaceCsParamId::EffectType,
                    RefaceCsParamId::EffectDepth,
                    RefaceCsParamId::EffectRate,
                ] {
                    out.push(param_change_packet(
                        0,
                        dev,
                        MODEL_CS,
                        [0x30, 0x00, param.offset() as u8],
                        &[state.param(param)],
                    ));
                }
            }
            SyncScope::DeviceSpecific(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use midi_host_core::{export_device_sync_syx, split_syx_frames};

    #[test]
    fn cs_syx_export_is_exact_61_bytes_and_roundtrips() {
        let dev = RefaceCs::new();
        let mut src = RefaceCsState::default();
        src.set_param(RefaceCsParamId::OscType, 2); // Oscillator Sync
        src.set_param(RefaceCsParamId::Cutoff, 64);
        src.set_param(RefaceCsParamId::Resonance, 90);
        src.set_param(RefaceCsParamId::EffectType, 3); // Delay
        src.set_param(RefaceCsParamId::EffectDepth, 55);
        src.set_param(RefaceCsParamId::EffectRate, 77);

        let syx = export_device_sync_syx(&dev, &src, false);
        assert_eq!(
            syx.len(),
            61,
            "CS 3-frame bulk dump must be exactly 61 bytes"
        );

        let frames = split_syx_frames(&syx);
        assert_eq!(frames.len(), 3);
        assert_eq!(
            frames[0],
            &[0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x03, 0x0E, 0x0F, 0x00, 0x60, 0xF7]
        );
        assert_eq!(
            frames[2],
            &[0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x03, 0x0F, 0x0F, 0x00, 0x5F, 0xF7]
        );

        let mut dst = RefaceCsState::default();
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[0]),
            IngestOutcome::Partial
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[1]),
            IngestOutcome::Partial
        );
        // Not committed until Footer arrives
        assert_ne!(dst.tg_bytes, src.tg_bytes);
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[2]),
            IngestOutcome::StateChanged {
                touched_param: None,
                request_pull: false,
            }
        );
        assert_eq!(dst.tg_bytes, src.tg_bytes);
    }

    #[test]
    fn cs_param_change_coalescing_cc_ingest_and_active_sensing() {
        let dev = RefaceCs::new();
        let mut state = RefaceCsState::default();
        let mut q = OutboundQueue::new(20);

        // Active Sensing 0xFE and Clock 0xF8 are cleanly ignored
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xFE]),
            IngestOutcome::Ignored
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xF8]),
            IngestOutcome::Ignored
        );

        // Cutoff Parameter Change has no byte count and no checksum, and coalesces
        dev.set_param_norm(&mut state, &RefaceCsParamId::Cutoff, 0.25, &mut q);
        dev.set_param_norm(&mut state, &RefaceCsParamId::Cutoff, 0.5, &mut q);
        assert_eq!(q.sysex_len(), 1);
        let pkts: Vec<_> = q.drain_all_sysex().collect();
        assert_eq!(
            pkts[0].as_slice(),
            &[0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x03, 0x30, 0x00, 0x09, 64, 0xF7]
        );
        assert_eq!(pkts[0].coalesce_key, Some([0, 0x30, 0x00, 0x09]));

        // Front-panel CC ingestion (CC 80 = OSC Type -> 64 => Oscillator Sync [2])
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xB0, 80, 64]),
            IngestOutcome::StateChanged {
                touched_param: Some(RefaceCsParamId::OscType),
                request_pull: false,
            }
        );
        assert_eq!(state.param(RefaceCsParamId::OscType), 2);
        // Repeated unchanged value returns Ignored
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xB0, 80, 64]),
            IngestOutcome::Ignored
        );
    }

    #[test]
    fn cs_all_17_ccs_bucket_boundaries_channel_filter_and_roundtrip() {
        let dev = RefaceCs::new();
        let mut state = RefaceCsState::default();

        // Exact 5-bucket boundaries for CC 17 (EffectType), CC 78 (LfoAssign), CC 80 (OscType)
        let bucket_cases = [
            (0u8, 0u8),
            (25, 0),
            (26, 1),
            (51, 1),
            (52, 2),
            (76, 2),
            (77, 3),
            (102, 3),
            (103, 4),
            (127, 4),
        ];
        for (cc, param) in [
            (17u8, RefaceCsParamId::EffectType),
            (78u8, RefaceCsParamId::LfoAssign),
            (80u8, RefaceCsParamId::OscType),
        ] {
            // Reset to a value different from 0 so first 0 triggers StateChanged
            state.set_param(param, 4);
            for &(cc_val, expected_bucket) in &bucket_cases {
                let prev = state.param(param);
                let out = dev.ingest_hardware_midi(&mut state, 0, &[0xB0, cc, cc_val]);
                if prev == expected_bucket {
                    assert_eq!(out, IngestOutcome::Ignored);
                } else {
                    assert_eq!(
                        out,
                        IngestOutcome::StateChanged {
                            touched_param: Some(param),
                            request_pull: false,
                        }
                    );
                }
                assert_eq!(state.param(param), expected_bucket);
            }
        }

        // All 14 continuous CCs + 3 stepped CCs roundtrip against Bulk Dump tg_bytes
        let mut cc_state = RefaceCsState::default();
        let cc_targets: &[(u8, u8, RefaceCsParamId, u8)] = &[
            (78, 95, RefaceCsParamId::LfoAssign, 3),
            (77, 41, RefaceCsParamId::LfoDepth, 41),
            (76, 88, RefaceCsParamId::LfoSpeed, 88),
            (20, 37, RefaceCsParamId::Portamento, 37),
            (80, 32, RefaceCsParamId::OscType, 1),
            (81, 53, RefaceCsParamId::OscTexture, 53),
            (82, 91, RefaceCsParamId::OscMod, 91),
            (74, 72, RefaceCsParamId::Cutoff, 72),
            (71, 65, RefaceCsParamId::Resonance, 65),
            (83, 100, RefaceCsParamId::EgBalance, 100),
            (73, 15, RefaceCsParamId::EgAttack, 15),
            (75, 48, RefaceCsParamId::EgDecay, 48),
            (79, 110, RefaceCsParamId::EgSustain, 110),
            (72, 33, RefaceCsParamId::EgRelease, 33),
            (17, 64, RefaceCsParamId::EffectType, 2),
            (18, 79, RefaceCsParamId::EffectDepth, 79),
            (19, 12, RefaceCsParamId::EffectRate, 12),
        ];
        for &(cc, cc_val, param, expected) in cc_targets {
            let outcome = dev.ingest_hardware_midi(&mut cc_state, 0, &[0xB0, cc, cc_val]);
            assert_eq!(
                outcome,
                IngestOutcome::StateChanged {
                    touched_param: Some(param),
                    request_pull: false,
                }
            );
            assert_eq!(cc_state.param(param), expected);
        }

        // Build equivalent state via Bulk Dump and verify identical tg_bytes
        let mut expected_state = RefaceCsState::default();
        for &(_, _, param, expected) in cc_targets {
            expected_state.set_param(param, expected);
        }
        let syx = export_device_sync_syx(&dev, &expected_state, false);
        let frames = split_syx_frames(&syx);
        let mut bulk_state = RefaceCsState::default();
        for f in frames {
            dev.ingest_hardware_midi(&mut bulk_state, 0, f);
        }
        assert_eq!(cc_state.tg_bytes, bulk_state.tg_bytes);

        // Channel filter when omni_hw_rx == false
        cc_state.omni_hw_rx = false;
        cc_state.midi_channel = 2; // Ch 3
        assert_eq!(
            dev.ingest_hardware_midi(&mut cc_state, 0, &[0xB0, 74, 10]),
            IngestOutcome::Ignored
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut cc_state, 0, &[0xB2, 74, 10]),
            IngestOutcome::StateChanged {
                touched_param: Some(RefaceCsParamId::Cutoff),
                request_pull: false,
            }
        );
        assert_eq!(cc_state.param(RefaceCsParamId::Cutoff), 10);

        // Enabling Live HW Sync emits System Parameter Change 00 00 0E = 01 (MIDI Control ON)
        let mut sync_q = OutboundQueue::new(20);
        dev.set_hardware_sync_mode(&cc_state, false, &mut sync_q);
        assert!(sync_q.is_empty());
        dev.set_hardware_sync_mode(&cc_state, true, &mut sync_q);
        let pkts: Vec<_> = sync_q.drain_all_sysex().collect();
        assert_eq!(pkts.len(), 1);
        assert_eq!(
            pkts[0].as_slice(),
            &[0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x03, 0x00, 0x00, 0x0E, 0x01, 0xF7]
        );
    }

    fn assert_cs_variant_covered(id: RefaceCsParamId) -> &'static str {
        match id {
            RefaceCsParamId::Volume => "Volume",
            RefaceCsParamId::LfoAssign => "LfoAssign",
            RefaceCsParamId::LfoDepth => "LfoDepth",
            RefaceCsParamId::LfoSpeed => "LfoSpeed",
            RefaceCsParamId::Portamento => "Portamento",
            RefaceCsParamId::OscType => "OscType",
            RefaceCsParamId::OscTexture => "OscTexture",
            RefaceCsParamId::OscMod => "OscMod",
            RefaceCsParamId::Cutoff => "Cutoff",
            RefaceCsParamId::Resonance => "Resonance",
            RefaceCsParamId::EgBalance => "EgBalance",
            RefaceCsParamId::EgAttack => "EgAttack",
            RefaceCsParamId::EgDecay => "EgDecay",
            RefaceCsParamId::EgSustain => "EgSustain",
            RefaceCsParamId::EgRelease => "EgRelease",
            RefaceCsParamId::EffectType => "EffectType",
            RefaceCsParamId::EffectDepth => "EffectDepth",
            RefaceCsParamId::EffectRate => "EffectRate",
        }
    }

    #[test]
    fn exhaustive_reface_cs_param_matrix_metadata_bounds_sysex_and_roundtrip() {
        let dev = RefaceCs::new();
        let all_ids = [
            RefaceCsParamId::Volume,
            RefaceCsParamId::LfoAssign,
            RefaceCsParamId::LfoDepth,
            RefaceCsParamId::LfoSpeed,
            RefaceCsParamId::Portamento,
            RefaceCsParamId::OscType,
            RefaceCsParamId::OscTexture,
            RefaceCsParamId::OscMod,
            RefaceCsParamId::Cutoff,
            RefaceCsParamId::Resonance,
            RefaceCsParamId::EgBalance,
            RefaceCsParamId::EgAttack,
            RefaceCsParamId::EgDecay,
            RefaceCsParamId::EgSustain,
            RefaceCsParamId::EgRelease,
            RefaceCsParamId::EffectType,
            RefaceCsParamId::EffectDepth,
            RefaceCsParamId::EffectRate,
        ];

        for id in all_ids {
            let tag = assert_cs_variant_covered(id);
            assert_eq!(
                RefaceCsParamId::from_offset(id.offset()),
                Some(id),
                "{tag} offset bijection"
            );
            let def_norm = dev
                .default_param_norm(&id)
                .unwrap_or_else(|| panic!("{tag} default_param_norm None"));
            assert!(
                (0.0..=1.0).contains(&def_norm),
                "{tag} default_param_norm out of range: {def_norm}"
            );

            let (lo, hi) = id.range();
            let mut observed = [0.0f32; 3];
            for (idx, &target_norm) in [0.0f32, 0.5, 1.0].iter().enumerate() {
                let mut src = RefaceCsState::default();
                let mut fresh = RefaceCsState::default();
                // Ensure `fresh` starts away from the target value so ingest always records StateChanged.
                let opp = if idx == 0 { hi } else { lo };
                fresh.set_param(id, opp);

                let mut q = OutboundQueue::new(0);
                dev.set_param_norm(&mut src, &id, target_norm, &mut q);
                let pkts: Vec<_> = q.drain_all_sysex().collect();
                assert_eq!(pkts.len(), 1, "{tag} expected 1 SysEx packet");
                let bytes = pkts[0].as_slice();
                assert_eq!(bytes.first().copied(), Some(0xF0));
                assert_eq!(bytes.last().copied(), Some(0xF7));
                for &b in &bytes[1..bytes.len() - 1] {
                    assert!(b <= 0x7F, "{tag} non-7-bit SysEx byte 0x{b:02X}");
                }
                assert!(
                    matches!(
                        parse_yamaha_sysex(bytes, MODEL_CS),
                        Some(YamahaMessage::ParamChange { .. })
                    ),
                    "{tag} emitted invalid Yamaha ParamChange: {bytes:02X?}"
                );

                let outcome = dev.ingest_hardware_midi(&mut fresh, 0, bytes);
                assert_eq!(
                    outcome,
                    IngestOutcome::StateChanged {
                        touched_param: Some(id),
                        request_pull: false,
                    },
                    "{tag} ingest failed at norm={target_norm}"
                );
                assert_eq!(
                    fresh.param(id),
                    src.param(id),
                    "{tag} raw drift after ingest"
                );
                let src_norm = dev.get_param_norm(&src, &id).unwrap();
                let fresh_norm = dev.get_param_norm(&fresh, &id).unwrap();
                assert!((src_norm - fresh_norm).abs() < 1e-6, "{tag} norm drift");
                observed[idx] = src_norm;
            }
            assert!(
                observed[0] <= observed[1] + 1e-5 && observed[1] <= observed[2] + 1e-5,
                "{tag} non-monotonic norms: {observed:?}"
            );
            assert!(
                observed[0] <= 1e-4,
                "{tag} min norm mismatch: {}",
                observed[0]
            );
            assert!(
                (observed[2] - 1.0).abs() <= 1e-4,
                "{tag} max norm mismatch: {}",
                observed[2]
            );
        }
    }

    #[test]
    fn cs_diff_states_sync_scope_reset_and_commands() {
        let dev = RefaceCs::new();
        let a = RefaceCsState::default();
        let mut b = a.clone();
        let mut q = OutboundQueue::new(0);

        // No-op diff emits nothing
        dev.diff_states(&a, &b, &mut q);
        assert!(q.is_empty());

        // Small diff (<= 8 bytes) emits individual ParamChange frames
        b.set_param(RefaceCsParamId::Cutoff, 77);
        b.set_param(RefaceCsParamId::Resonance, 44);
        dev.diff_states(&a, &b, &mut q);
        let small: Vec<_> = q.drain_all_sysex().collect();
        assert_eq!(small.len(), 2);
        assert!(small.iter().all(|p| p.as_slice().len() == 11));

        // Large diff (> 8 bytes) collapses into atomic 3-frame Bulk Dump (61 bytes total)
        let mut big = a.clone();
        for param in [
            RefaceCsParamId::Volume,
            RefaceCsParamId::LfoDepth,
            RefaceCsParamId::LfoSpeed,
            RefaceCsParamId::Portamento,
            RefaceCsParamId::OscTexture,
            RefaceCsParamId::OscMod,
            RefaceCsParamId::Cutoff,
            RefaceCsParamId::Resonance,
            RefaceCsParamId::EgAttack,
        ] {
            big.set_param(param, 55);
        }
        dev.diff_states(&a, &big, &mut q);
        let large: Vec<_> = q.drain_all_sysex().collect();
        assert_eq!(large.len(), 3);

        // sync_scope(EfxOnly) emits 3 FX Parameter Changes; Full emits 3-frame Bulk Dump
        dev.sync_scope(&big, SyncScope::EfxOnly, &mut q);
        assert_eq!(q.sysex_len(), 3);
        q.clear();
        dev.sync_scope(&big, SyncScope::Full, &mut q);
        assert_eq!(q.sysex_len(), 3);
        q.clear();

        // Addressing & LoadPatch commands + reset_state preserving host addressing
        dev.apply_edit(&mut big, RefaceCsCmd::SetDeviceId(5), &mut q);
        dev.apply_edit(&mut big, RefaceCsCmd::SetMidiChannel(4), &mut q);
        dev.apply_edit(&mut big, RefaceCsCmd::SetPatchName("Bell".into()), &mut q);
        dev.apply_edit(&mut big, RefaceCsCmd::SetReceiveChannel(4), &mut q);
        dev.apply_edit(&mut big, RefaceCsCmd::RequestHardwareState, &mut q);
        assert_eq!(q.sysex_len(), 2);
        q.clear();

        let mut loaded_tg = CS_INIT_TG_BYTES;
        loaded_tg[0x09] = 66;
        dev.apply_edit(
            &mut big,
            RefaceCsCmd::LoadPatch {
                patch_name: Some("Loaded".into()),
                tg_bytes: loaded_tg,
            },
            &mut q,
        );
        assert_eq!(big.patch_name, "Loaded");
        assert_eq!(big.param(RefaceCsParamId::Cutoff), 66);
        assert_eq!(q.sysex_len(), 3);

        dev.reset_state(&mut big);
        assert_eq!(big.device_id, 5);
        assert_eq!(big.midi_channel, 4);
        assert_eq!(big.tg_bytes, CS_INIT_TG_BYTES);

        let desc = dev.descriptor();
        assert!(!desc.is_multitimbral);
        assert!(!desc.has_independent_efx_sync);
        assert_eq!(
            dev.context_bank(&big, 0),
            [
                Some(RefaceCsParamId::OscTexture),
                Some(RefaceCsParamId::OscMod),
                Some(RefaceCsParamId::LfoDepth),
                Some(RefaceCsParamId::Cutoff),
                Some(RefaceCsParamId::Resonance),
                Some(RefaceCsParamId::EgAttack),
                Some(RefaceCsParamId::EgRelease),
                Some(RefaceCsParamId::EffectDepth),
            ]
        );
    }
}
