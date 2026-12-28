//! Yamaha Reface DX 4-operator FM synthesizer driver (`SynthDevice` implementation).

use midi_host_core::{
    is_midi_realtime, IngestOutcome, OutboundPacket, OutboundQueue, SyncScope, SynthDevice,
};
use serde::{Deserialize, Serialize};

use crate::yamaha::{
    bulk_dump_packet, dump_request_packet, midi_control_packet, param_change_packet,
    parse_yamaha_sysex, receive_channel_packet, YamahaMessage, BULK_FOOTER_ADDR, BULK_HEADER_ADDR,
    MODEL_DX,
};

/// Voice Common parameter block size in bytes (`30 00 00 .. 30 00 25`).
pub const DX_COMMON_LEN: usize = 38;
/// Per-Operator parameter block size in bytes (`31 0p 00 .. 31 0p 1B`).
pub const DX_OP_LEN: usize = 28;
/// Voice Common base address (`30 00 00`).
pub const DX_COMMON_BASE_ADDR: [u8; 3] = [0x30, 0x00, 0x00];

/// Default "Init Voice" 38-byte Voice Common block.
pub const DX_INIT_COMMON_BYTES: [u8; DX_COMMON_LEN] = [
    b'I', b'n', b'i', b't', b' ', b'V', b'o', b'i', b'c',
    b'e', // 0x00..0x09 Voice Name (10 ASCII)
    0, 0,    // 0x0A..0x0B reserved
    0x40, // 0x0C Transpose (0 semitones)
    0,    // 0x0D Part Mode (0=Poly)
    0,    // 0x0E Portamento Time
    0x42, // 0x0F Pitch Bend Range (+2 semitones)
    0,    // 0x10 Algorithm (0 = ALGO 1)
    0,    // 0x11 LFO Wave (0 = Sine)
    35,   // 0x12 LFO Speed
    0,    // 0x13 LFO Delay
    0,    // 0x14 LFO PMD
    127, 127, 127, 127, // 0x15..0x18 Pitch EG R1..R4
    0x40, 0x40, 0x40, 0x40, // 0x19..0x1C Pitch EG L1..L4 (0 semitones)
    0, 64, 64, // 0x1D..0x1F Effect 1 Type (Thru), Param 1, Param 2
    0, 64, 64, // 0x20..0x22 Effect 2 Type (Thru), Param 1, Param 2
    0, 0, 0, // 0x23..0x25 reserved
];

/// Default 28-byte Operator block template (with Output Level = 0; Op 1 sets Output Level = 127).
pub const DX_INIT_OP_TEMPLATE: [u8; DX_OP_LEN] = [
    1,    // 0x00 OP ON/OFF (1=ON)
    127,  // 0x01 EG Rate 1
    127,  // 0x02 EG Rate 2
    127,  // 0x03 EG Rate 3
    80,   // 0x04 EG Rate 4
    127,  // 0x05 EG Level 1
    127,  // 0x06 EG Level 2
    127,  // 0x07 EG Level 3
    0,    // 0x08 EG Level 4
    0,    // 0x09 KSC-R (Rate Scaling)
    0,    // 0x0A KSC-Level Left Depth
    0,    // 0x0B KSC-Level Right Depth
    0,    // 0x0C KSC-Level Left Curve
    0,    // 0x0D KSC-Level Right Curve
    0,    // 0x0E LFO AMD Depth
    1,    // 0x0F LFO PMD ON/OFF
    1,    // 0x10 PEG ON/OFF
    0,    // 0x11 Velocity Sensitivity
    0,    // 0x12 Output Level (Op 1 initialized to 127)
    0,    // 0x13 Feedback Level
    0,    // 0x14 Feedback Type (0=Saw, 1=Square)
    0,    // 0x15 Freq Mode (0=Ratio, 1=Fixed)
    1,    // 0x16 Freq Coarse (1.00)
    0,    // 0x17 Freq Fine (.00)
    0x40, // 0x18 Detune (0; -64..+63 centered at 64)
    0, 0, 0, // 0x19..0x1B reserved
];

fn default_common_bytes() -> [u8; DX_COMMON_LEN] {
    DX_INIT_COMMON_BYTES
}

fn default_op_bytes() -> [[u8; DX_OP_LEN]; 4] {
    let mut ops = [DX_INIT_OP_TEMPLATE; 4];
    ops[0][0x12] = 127; // Op 1 active carrier in Init Voice
    ops
}

/// Transient multi-frame Voice Bulk Dump assembly buffer (never persisted).
#[derive(Clone, Debug, Default)]
pub struct DxBulkBuffer {
    pub in_bulk: bool,
    pub common: Option<[u8; DX_COMMON_LEN]>,
    pub ops: [Option<[u8; DX_OP_LEN]>; 4],
}

mod serde_common_bytes {
    use super::DX_COMMON_LEN;
    use serde::de::{Error, SeqAccess, Visitor};
    use serde::{Deserializer, Serializer};
    use std::fmt;

    pub fn serialize<S: Serializer>(bytes: &[u8; DX_COMMON_LEN], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(bytes.iter())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; DX_COMMON_LEN], D::Error> {
        struct ArrVisitor;
        impl<'de> Visitor<'de> for ArrVisitor {
            type Value = [u8; DX_COMMON_LEN];
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "an array of {DX_COMMON_LEN} bytes")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut arr = [0u8; DX_COMMON_LEN];
                for (i, slot) in arr.iter_mut().enumerate() {
                    *slot = seq
                        .next_element()?
                        .ok_or_else(|| Error::invalid_length(i, &self))?;
                }
                Ok(arr)
            }
        }
        d.deserialize_seq(ArrVisitor)
    }
}

fn default_true() -> bool {
    true
}

/// Complete serializable state of the Yamaha Reface DX.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RefaceDxState {
    /// Yamaha SysEx Device ID (`0..=15`, default `0`).
    #[serde(default)]
    pub device_id: u8,
    /// Active MIDI channel (`0..=15`, default `0` = Ch 1).
    #[serde(default)]
    pub midi_channel: u8,
    /// Accept incoming hardware CCs and Program Changes on any MIDI channel when `true` (default `true`).
    #[serde(default = "default_true")]
    pub omni_hw_rx: bool,
    /// Currently selected operator (`0..=3` for OP1..OP4) in the Operator Editor tab.
    #[serde(default)]
    pub active_op: u8,
    /// Last recalled onboard memory slot (`0..=31`, Banks 1-1 .. 4-8).
    #[serde(default)]
    pub preset_slot: Option<u8>,
    /// 38-byte Voice Common block (`30 00 00`).
    #[serde(default = "default_common_bytes", with = "serde_common_bytes")]
    pub common_bytes: [u8; DX_COMMON_LEN],
    /// Four 28-byte Operator blocks (`31 00..03 00`).
    #[serde(default = "default_op_bytes")]
    pub op_bytes: [[u8; DX_OP_LEN]; 4],
    /// Transient bulk-dump staging buffer between `0E 0F 00` and `0F 0F 00`.
    #[serde(skip)]
    pub bulk_buffer: DxBulkBuffer,
    /// Monotonic counter incremented whenever a hardware Bulk Dump commits.
    #[serde(skip)]
    pub bulk_ingest_seq: u64,
}

impl Default for RefaceDxState {
    fn default() -> Self {
        Self {
            device_id: 0,
            midi_channel: 0,
            omni_hw_rx: true,
            active_op: 0,
            preset_slot: None,
            common_bytes: default_common_bytes(),
            op_bytes: default_op_bytes(),
            bulk_buffer: DxBulkBuffer::default(),
            bulk_ingest_seq: 0,
        }
    }
}

impl PartialEq for RefaceDxState {
    fn eq(&self, other: &Self) -> bool {
        self.device_id == other.device_id
            && self.midi_channel == other.midi_channel
            && self.omni_hw_rx == other.omni_hw_rx
            && self.active_op == other.active_op
            && self.preset_slot == other.preset_slot
            && self.common_bytes == other.common_bytes
            && self.op_bytes == other.op_bytes
    }
}

impl Eq for RefaceDxState {}

impl RefaceDxState {
    /// Returns the 10-byte ASCII voice name trimmed of trailing spaces.
    pub fn voice_name(&self) -> String {
        let s: String = self.common_bytes[0..10]
            .iter()
            .map(|&b| {
                let c = b.clamp(0x20, 0x7E);
                c as char
            })
            .collect();
        s.trim_end().to_string()
    }

    /// Writes a 10-byte padded/truncated printable ASCII voice name into `common_bytes[0..10]`.
    pub fn set_voice_name_bytes(&mut self, name: &str) -> [u8; 10] {
        let mut buf = [b' '; 10];
        for (dst, ch) in buf.iter_mut().zip(name.chars()) {
            let b = if ch.is_ascii() { ch as u8 } else { b'?' };
            *dst = b.clamp(0x20, 0x7E);
        }
        self.common_bytes[0..10].copy_from_slice(&buf);
        buf
    }

    /// Current algorithm index (`0..=11`, corresponding to ALGO 1..=12).
    #[inline]
    pub fn algorithm(&self) -> u8 {
        self.common_bytes[0x10].min(11)
    }

    /// Reads a parameter's raw value from `common_bytes` or `op_bytes`.
    pub fn param(&self, id: RefaceDxParamId) -> u8 {
        let [ah, am, al] = id.address();
        if ah == 0x30 {
            self.common_bytes[usize::from(al)]
        } else {
            self.op_bytes[usize::from(am & 0x03)][usize::from(al)]
        }
    }

    /// Writes a clamped parameter value into `common_bytes` or `op_bytes`.
    pub fn set_param(&mut self, id: RefaceDxParamId, value: u8) -> u8 {
        let clamped = id.clamp(value);
        let [ah, am, al] = id.address();
        if ah == 0x30 {
            self.common_bytes[usize::from(al)] = clamped;
        } else {
            self.op_bytes[usize::from(am & 0x03)][usize::from(al)] = clamped;
        }
        clamped
    }

    /// Clamps all fields to hardware-valid ranges.
    pub fn sanitize(&mut self) {
        self.device_id &= 0x0F;
        self.midi_channel &= 0x0F;
        self.active_op = self.active_op.min(3);
        if let Some(slot) = &mut self.preset_slot {
            *slot = (*slot).min(31);
        }
        sanitize_dx_common(&mut self.common_bytes);
        for op in &mut self.op_bytes {
            sanitize_dx_op(op);
        }
    }
}

fn sanitize_dx_common(b: &mut [u8; DX_COMMON_LEN]) {
    for c in &mut b[0x00..0x0A] {
        *c = (*c).clamp(0x20, 0x7E);
    }
    b[0x0A] = 0;
    b[0x0B] = 0;
    b[0x0C] = b[0x0C].clamp(0x28, 0x58);
    b[0x0D] = b[0x0D].min(0x02);
    b[0x0E] = b[0x0E].min(0x7F);
    b[0x0F] = b[0x0F].clamp(0x28, 0x58);
    b[0x10] = b[0x10].min(0x0B);
    b[0x11] = b[0x11].min(0x06);
    b[0x12] = b[0x12].min(0x7F);
    b[0x13] = b[0x13].min(0x7F);
    b[0x14] = b[0x14].min(0x7F);
    for r in &mut b[0x15..=0x18] {
        *r = (*r).min(0x7F);
    }
    for l in &mut b[0x19..=0x1C] {
        *l = (*l).clamp(0x10, 0x70);
    }
    b[0x1D] = b[0x1D].min(0x07);
    b[0x1E] = b[0x1E].min(0x7F);
    b[0x1F] = b[0x1F].min(0x7F);
    b[0x20] = b[0x20].min(0x07);
    b[0x21] = b[0x21].min(0x7F);
    b[0x22] = b[0x22].min(0x7F);
    b[0x23] = 0;
    b[0x24] = 0;
    b[0x25] = 0;
}

fn sanitize_dx_op(b: &mut [u8; DX_OP_LEN]) {
    b[0x00] = b[0x00].min(0x01);
    for x in &mut b[0x01..=0x0B] {
        *x = (*x).min(0x7F);
    }
    b[0x0C] = b[0x0C].min(0x03);
    b[0x0D] = b[0x0D].min(0x03);
    b[0x0E] = b[0x0E].min(0x7F);
    b[0x0F] = b[0x0F].min(0x01);
    b[0x10] = b[0x10].min(0x01);
    b[0x11] = b[0x11].min(0x7F);
    b[0x12] = b[0x12].min(0x7F);
    b[0x13] = b[0x13].min(0x7F);
    b[0x14] = b[0x14].min(0x01);
    b[0x15] = b[0x15].min(0x01);
    b[0x16] = b[0x16].min(0x1F);
    b[0x17] = b[0x17].min(0x63);
    b[0x18] = b[0x18].min(0x7F);
    b[0x19] = 0;
    b[0x1A] = 0;
    b[0x1B] = 0;
}

/// Automatable / MIDI-learnable parameter identifiers for the Yamaha Reface DX.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RefaceDxParamId {
    // Voice Common (`30 00 xx`)
    Transpose,
    PartMode,
    PortamentoTime,
    PitchBendRange,
    Algorithm,
    LfoWave,
    LfoSpeed,
    LfoDelay,
    LfoPmd,
    /// Pitch EG Rate stage (`1..=4`).
    PitchEgRate(u8),
    /// Pitch EG Level stage (`1..=4`).
    PitchEgLevel(u8),
    Effect1Type,
    Effect1Param1,
    Effect1Param2,
    Effect2Type,
    Effect2Param1,
    Effect2Param2,

    // Per-Operator (`31 <op: 0..=3> xx`)
    OpEnabled(u8),
    /// Operator EG Rate `(op: 0..=3, stage: 1..=4)`.
    OpEgRate(u8, u8),
    /// Operator EG Level `(op: 0..=3, stage: 1..=4)`.
    OpEgLevel(u8, u8),
    OpKscRate(u8),
    OpKscLeftDepth(u8),
    OpKscRightDepth(u8),
    OpKscLeftCurve(u8),
    OpKscRightCurve(u8),
    OpLfoAmd(u8),
    OpLfoPmdOn(u8),
    OpPegOn(u8),
    OpVelSens(u8),
    OpLevel(u8),
    OpFeedbackLevel(u8),
    OpFeedbackType(u8),
    OpFreqMode(u8),
    OpFreqCoarse(u8),
    OpFreqFine(u8),
    OpDetune(u8),
}

impl RefaceDxParamId {
    /// 3-byte Yamaha parameter address `[ah, am, al]`.
    pub const fn address(self) -> [u8; 3] {
        match self {
            Self::Transpose => [0x30, 0x00, 0x0C],
            Self::PartMode => [0x30, 0x00, 0x0D],
            Self::PortamentoTime => [0x30, 0x00, 0x0E],
            Self::PitchBendRange => [0x30, 0x00, 0x0F],
            Self::Algorithm => [0x30, 0x00, 0x10],
            Self::LfoWave => [0x30, 0x00, 0x11],
            Self::LfoSpeed => [0x30, 0x00, 0x12],
            Self::LfoDelay => [0x30, 0x00, 0x13],
            Self::LfoPmd => [0x30, 0x00, 0x14],
            Self::PitchEgRate(s) => {
                let idx = if s <= 1 {
                    0
                } else if s >= 4 {
                    3
                } else {
                    s - 1
                };
                [0x30, 0x00, 0x15 + idx]
            }
            Self::PitchEgLevel(s) => {
                let idx = if s <= 1 {
                    0
                } else if s >= 4 {
                    3
                } else {
                    s - 1
                };
                [0x30, 0x00, 0x19 + idx]
            }
            Self::Effect1Type => [0x30, 0x00, 0x1D],
            Self::Effect1Param1 => [0x30, 0x00, 0x1E],
            Self::Effect1Param2 => [0x30, 0x00, 0x1F],
            Self::Effect2Type => [0x30, 0x00, 0x20],
            Self::Effect2Param1 => [0x30, 0x00, 0x21],
            Self::Effect2Param2 => [0x30, 0x00, 0x22],

            Self::OpEnabled(op) => [0x31, op & 0x03, 0x00],
            Self::OpEgRate(op, s) => {
                let idx = if s <= 1 {
                    0
                } else if s >= 4 {
                    3
                } else {
                    s - 1
                };
                [0x31, op & 0x03, 0x01 + idx]
            }
            Self::OpEgLevel(op, s) => {
                let idx = if s <= 1 {
                    0
                } else if s >= 4 {
                    3
                } else {
                    s - 1
                };
                [0x31, op & 0x03, 0x05 + idx]
            }
            Self::OpKscRate(op) => [0x31, op & 0x03, 0x09],
            Self::OpKscLeftDepth(op) => [0x31, op & 0x03, 0x0A],
            Self::OpKscRightDepth(op) => [0x31, op & 0x03, 0x0B],
            Self::OpKscLeftCurve(op) => [0x31, op & 0x03, 0x0C],
            Self::OpKscRightCurve(op) => [0x31, op & 0x03, 0x0D],
            Self::OpLfoAmd(op) => [0x31, op & 0x03, 0x0E],
            Self::OpLfoPmdOn(op) => [0x31, op & 0x03, 0x0F],
            Self::OpPegOn(op) => [0x31, op & 0x03, 0x10],
            Self::OpVelSens(op) => [0x31, op & 0x03, 0x11],
            Self::OpLevel(op) => [0x31, op & 0x03, 0x12],
            Self::OpFeedbackLevel(op) => [0x31, op & 0x03, 0x13],
            Self::OpFeedbackType(op) => [0x31, op & 0x03, 0x14],
            Self::OpFreqMode(op) => [0x31, op & 0x03, 0x15],
            Self::OpFreqCoarse(op) => [0x31, op & 0x03, 0x16],
            Self::OpFreqFine(op) => [0x31, op & 0x03, 0x17],
            Self::OpDetune(op) => [0x31, op & 0x03, 0x18],
        }
    }

    /// Looks up a `RefaceDxParamId` from a 3-byte Yamaha parameter address `[ah, am, al]`.
    pub const fn from_address(addr: [u8; 3]) -> Option<Self> {
        match addr {
            [0x30, 0x00, 0x0C] => Some(Self::Transpose),
            [0x30, 0x00, 0x0D] => Some(Self::PartMode),
            [0x30, 0x00, 0x0E] => Some(Self::PortamentoTime),
            [0x30, 0x00, 0x0F] => Some(Self::PitchBendRange),
            [0x30, 0x00, 0x10] => Some(Self::Algorithm),
            [0x30, 0x00, 0x11] => Some(Self::LfoWave),
            [0x30, 0x00, 0x12] => Some(Self::LfoSpeed),
            [0x30, 0x00, 0x13] => Some(Self::LfoDelay),
            [0x30, 0x00, 0x14] => Some(Self::LfoPmd),
            [0x30, 0x00, al @ 0x15..=0x18] => Some(Self::PitchEgRate(al - 0x15 + 1)),
            [0x30, 0x00, al @ 0x19..=0x1C] => Some(Self::PitchEgLevel(al - 0x19 + 1)),
            [0x30, 0x00, 0x1D] => Some(Self::Effect1Type),
            [0x30, 0x00, 0x1E] => Some(Self::Effect1Param1),
            [0x30, 0x00, 0x1F] => Some(Self::Effect1Param2),
            [0x30, 0x00, 0x20] => Some(Self::Effect2Type),
            [0x30, 0x00, 0x21] => Some(Self::Effect2Param1),
            [0x30, 0x00, 0x22] => Some(Self::Effect2Param2),
            [0x31, op @ 0..=3, 0x00] => Some(Self::OpEnabled(op)),
            [0x31, op @ 0..=3, al @ 0x01..=0x04] => Some(Self::OpEgRate(op, al - 0x01 + 1)),
            [0x31, op @ 0..=3, al @ 0x05..=0x08] => Some(Self::OpEgLevel(op, al - 0x05 + 1)),
            [0x31, op @ 0..=3, 0x09] => Some(Self::OpKscRate(op)),
            [0x31, op @ 0..=3, 0x0A] => Some(Self::OpKscLeftDepth(op)),
            [0x31, op @ 0..=3, 0x0B] => Some(Self::OpKscRightDepth(op)),
            [0x31, op @ 0..=3, 0x0C] => Some(Self::OpKscLeftCurve(op)),
            [0x31, op @ 0..=3, 0x0D] => Some(Self::OpKscRightCurve(op)),
            [0x31, op @ 0..=3, 0x0E] => Some(Self::OpLfoAmd(op)),
            [0x31, op @ 0..=3, 0x0F] => Some(Self::OpLfoPmdOn(op)),
            [0x31, op @ 0..=3, 0x10] => Some(Self::OpPegOn(op)),
            [0x31, op @ 0..=3, 0x11] => Some(Self::OpVelSens(op)),
            [0x31, op @ 0..=3, 0x12] => Some(Self::OpLevel(op)),
            [0x31, op @ 0..=3, 0x13] => Some(Self::OpFeedbackLevel(op)),
            [0x31, op @ 0..=3, 0x14] => Some(Self::OpFeedbackType(op)),
            [0x31, op @ 0..=3, 0x15] => Some(Self::OpFreqMode(op)),
            [0x31, op @ 0..=3, 0x16] => Some(Self::OpFreqCoarse(op)),
            [0x31, op @ 0..=3, 0x17] => Some(Self::OpFreqFine(op)),
            [0x31, op @ 0..=3, 0x18] => Some(Self::OpDetune(op)),
            _ => None,
        }
    }

    /// Inclusive valid raw byte range `(min, max)`.
    pub const fn range(self) -> (u8, u8) {
        match self {
            Self::Transpose | Self::PitchBendRange => (0x28, 0x58),
            Self::PartMode => (0, 2),
            Self::Algorithm => (0, 11),
            Self::LfoWave => (0, 6),
            Self::PitchEgLevel(_) => (0x10, 0x70),
            Self::Effect1Type | Self::Effect2Type => (0, 7),
            Self::OpEnabled(_)
            | Self::OpLfoPmdOn(_)
            | Self::OpPegOn(_)
            | Self::OpFeedbackType(_)
            | Self::OpFreqMode(_) => (0, 1),
            Self::OpKscLeftCurve(_) | Self::OpKscRightCurve(_) => (0, 3),
            Self::OpFreqCoarse(_) => (0, 31),
            Self::OpFreqFine(_) => (0, 99),
            _ => (0, 127),
        }
    }

    /// Clamps `raw` to this parameter's valid hardware range.
    #[inline]
    pub fn clamp(self, raw: u8) -> u8 {
        let (lo, hi) = self.range();
        raw.clamp(lo, hi)
    }

    /// Default init-voice value for this parameter.
    pub const fn default_value(self) -> u8 {
        match self {
            Self::OpLevel(0) => 127,
            _ => {
                let [ah, _am, al] = self.address();
                if ah == 0x30 {
                    DX_INIT_COMMON_BYTES[al as usize]
                } else {
                    DX_INIT_OP_TEMPLATE[al as usize]
                }
            }
        }
    }
}

/// High-level edit commands emitted by the Reface DX UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefaceDxCmd {
    /// Update any Voice Common or Operator parameter via coalesced Parameter Change.
    SetParam { param: RefaceDxParamId, value: u8 },
    /// Atomically update multiple Voice Common or Operator parameters via coalesced Parameter Changes.
    SetParams(Vec<(RefaceDxParamId, u8)>),
    /// Select FM Algorithm (`0..=11` for ALGO 1..=12).
    SetAlgorithm(u8),
    /// Role-safe Algorithm switch applying an operator permutation and capping newly promoted carriers.
    RoleSafeSwitchAlgorithm {
        target_algo: u8,
        perm: [u8; 4],
        promoted_carriers: Vec<u8>,
        carrier_cap: u8,
    },
    /// Set 10-byte padded/truncated ASCII voice name (`30 00 00`).
    SetVoiceName(String),
    /// Change active operator tab selection (`0..=3`, UI focus only).
    SelectActiveOp(u8),
    /// Copy all 28 operator parameters from `src` (`0..=3`) to `dst` (`0..=3`).
    CopyOperator { src: u8, dst: u8 },
    /// Swap all 28 operator parameters between `a` (`0..=3`) and `b` (`0..=3`).
    SwapOperators { a: u8, b: u8 },
    /// Copy the 4-stage Rate/Level EG (`R1..R4`, `L1..L4`) from `src` (`0..=3`) to each target in `targets`.
    CopyEg { src: u8, targets: Vec<u8> },
    /// Recall one of the 32 onboard voices via Program Change (`0..=31`).
    LoadPresetSlot(u8),
    /// Load a complete voice (38-byte Common + 4x28-byte Operators) into the edit buffer
    /// and transmit it to hardware via a 7-frame (241-byte) Bulk Dump.
    LoadVoice {
        common_bytes: [u8; DX_COMMON_LEN],
        op_bytes: [[u8; DX_OP_LEN]; 4],
    },
    /// Transmit System Parameter Change (`00 00 01`) to set MIDI Receive Channel (`0..=15`, `16`=All).
    SetReceiveChannel(u8),
    /// Update Yamaha SysEx Device ID (`0..=15`).
    SetDeviceId(u8),
    /// Update active MIDI channel (`0..=15`).
    SetMidiChannel(u8),
    /// Send a Dump Request (`0E 0F 00`) to pull the live voice from hardware.
    RequestHardwareState,
}

/// Standalone serializable Reface DX voice snapshot used by the `.syx` library
/// browser and 4x8 Bank Stager.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DxVoicePatch {
    pub name: String,
    #[serde(with = "serde_common_bytes")]
    pub common_bytes: [u8; DX_COMMON_LEN],
    pub op_bytes: [[u8; DX_OP_LEN]; 4],
}

impl DxVoicePatch {
    /// Captures the current voice blocks from `state`.
    pub fn from_state(state: &RefaceDxState) -> Self {
        let name = state.voice_name();
        Self {
            name: if name.is_empty() {
                "Untitled".to_string()
            } else {
                name
            },
            common_bytes: state.common_bytes,
            op_bytes: state.op_bytes,
        }
    }

    /// Algorithm number (`1..=12`).
    #[inline]
    pub fn algorithm_1based(&self) -> u8 {
        self.common_bytes[0x10].min(11) + 1
    }

    /// Clamps all voice bytes to hardware-valid ranges.
    pub fn sanitize(&mut self) {
        sanitize_dx_common(&mut self.common_bytes);
        for op in &mut self.op_bytes {
            sanitize_dx_op(op);
        }
        let decoded: String = self.common_bytes[0..10]
            .iter()
            .map(|&b| b.clamp(0x20, 0x7E) as char)
            .collect();
        let trimmed = decoded.trim_end();
        if !trimmed.is_empty() {
            self.name = trimmed.to_string();
        }
    }
}

/// Parses one or more Reface DX voices from raw `.syx` bytes (supports standard 241-byte
/// single voices, partial bulk dumps, unframed block sequences, and concatenated multi-voice
/// bank `.syx` files).
pub fn parse_dx_syx_voices(raw: &[u8]) -> Vec<DxVoicePatch> {
    let dev = RefaceDx::new();
    let frames = midi_host_core::split_syx_frames(raw);
    let has_framed_bulk = frames.iter().any(|f| {
        matches!(
            parse_yamaha_sysex(f, MODEL_DX),
            Some(YamahaMessage::BulkDump { addr, .. }) if addr == BULK_HEADER_ADDR || addr == BULK_FOOTER_ADDR
        )
    });

    let mut voices = Vec::new();
    let mut tmp = RefaceDxState::default();

    if has_framed_bulk {
        for frame in frames {
            if dev
                .ingest_hardware_midi(&mut tmp, 0, frame)
                .is_state_changed()
            {
                let mut patch = DxVoicePatch::from_state(&tmp);
                patch.sanitize();
                voices.push(patch);
                tmp = RefaceDxState::default();
            }
        }
    } else {
        // Fallback for third-party headerless `.syx` dumps: group Voice Common + Operator blocks.
        let mut dirty = false;
        let mut seen_common = false;
        for frame in frames {
            let is_common = matches!(
                parse_yamaha_sysex(frame, MODEL_DX),
                Some(YamahaMessage::BulkDump { addr, data, .. })
                    if addr == DX_COMMON_BASE_ADDR && data.len() == DX_COMMON_LEN
            );
            if is_common && seen_common && dirty {
                let mut patch = DxVoicePatch::from_state(&tmp);
                patch.sanitize();
                voices.push(patch);
                tmp = RefaceDxState::default();
                dirty = false;
            }
            if dev
                .ingest_hardware_midi(&mut tmp, 0, frame)
                .is_state_changed()
            {
                dirty = true;
                if is_common {
                    seen_common = true;
                }
            }
        }
        if dirty {
            let mut patch = DxVoicePatch::from_state(&tmp);
            patch.sanitize();
            voices.push(patch);
        }
    }
    voices
}

/// Encodes all populated slots in `slots` into a concatenated Reface DX `.syx` byte vector
/// (`241 * populated_count` bytes).
pub fn export_dx_bank_syx(device_id: u8, slots: &[Option<DxVoicePatch>]) -> Vec<u8> {
    let dev = RefaceDx::new();
    let mut out = Vec::new();
    for patch in slots.iter().flatten() {
        let mut st = RefaceDxState {
            device_id: device_id & 0x0F,
            common_bytes: patch.common_bytes,
            op_bytes: patch.op_bytes,
            ..Default::default()
        };
        st.sanitize();
        let mut q = OutboundQueue::new(0);
        dev.emit_bulk_dump(&st, &mut q);
        out.extend_from_slice(&midi_host_core::drain_syx_bytes(&mut q));
    }
    out
}

/// Yamaha Reface DX hardware driver.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefaceDx;

impl RefaceDx {
    pub const fn new() -> Self {
        Self
    }

    /// Emits a 3-frame partial Operator Bulk Dump (`Header` -> `Operator 31 0p 00` [28 B] -> `Footer`),
    /// which Reface DX accepts per Data List p. 8 without requiring multi-byte Parameter Changes on Size=1 addresses.
    pub fn emit_operator_bulk_dump(&self, state: &RefaceDxState, op: u8, out: &mut OutboundQueue) {
        let dev = state.device_id & 0x0F;
        let op_idx = op.min(3);
        out.push(bulk_dump_packet(0, dev, MODEL_DX, BULK_HEADER_ADDR, &[]));
        out.push(bulk_dump_packet(
            0,
            dev,
            MODEL_DX,
            [0x31, op_idx, 0x00],
            &state.op_bytes[usize::from(op_idx)],
        ));
        out.push(bulk_dump_packet(0, dev, MODEL_DX, BULK_FOOTER_ADDR, &[]));
    }

    /// Emits the complete 7-frame Voice Bulk Dump (241 bytes total) in strict FIFO order:
    /// Header (`0E 0F 00`) -> Voice Common (`30 00 00`) -> Ops 1..4 (`31 00..03 00`) -> Footer (`0F 0F 00`).
    pub fn emit_bulk_dump(&self, state: &RefaceDxState, out: &mut OutboundQueue) {
        let dev = state.device_id & 0x0F;
        out.push(bulk_dump_packet(0, dev, MODEL_DX, BULK_HEADER_ADDR, &[]));
        out.push(bulk_dump_packet(
            0,
            dev,
            MODEL_DX,
            DX_COMMON_BASE_ADDR,
            &state.common_bytes,
        ));
        for op in 0u8..4u8 {
            out.push(bulk_dump_packet(
                0,
                dev,
                MODEL_DX,
                [0x31, op, 0x00],
                &state.op_bytes[usize::from(op)],
            ));
        }
        out.push(bulk_dump_packet(0, dev, MODEL_DX, BULK_FOOTER_ADDR, &[]));
    }
}

fn decode_dx_algo_cc(val: u8) -> u8 {
    match val & 0x7F {
        0..=11 => 0,
        12..=21 => 1,
        22..=32 => 2,
        33..=42 => 3,
        43..=53 => 4,
        54..=64 => 5,
        65..=74 => 6,
        75..=85 => 7,
        86..=95 => 8,
        96..=106 => 9,
        107..=116 => 10,
        _ => 11,
    }
}

fn decode_dx_cc(cc: u8, val: u8) -> Option<(RefaceDxParamId, u8)> {
    let v = val & 0x7F;
    if cc == 80 {
        return Some((RefaceDxParamId::Algorithm, decode_dx_algo_cc(v)));
    }
    let (op, field) = match cc {
        85..=90 => (0u8, cc - 85),
        102..=107 => (1u8, cc - 102),
        108..=113 => (2u8, cc - 108),
        114..=119 => (3u8, cc - 114),
        _ => return None,
    };
    match field {
        0 => Some((RefaceDxParamId::OpLevel(op), v)),
        1 => Some((RefaceDxParamId::OpFeedbackLevel(op), v)),
        2 => Some((RefaceDxParamId::OpFeedbackType(op), u8::from(v >= 64))),
        3 => Some((RefaceDxParamId::OpFreqMode(op), u8::from(v >= 64))),
        4 => Some((RefaceDxParamId::OpFreqCoarse(op), v.min(31))),
        5 => Some((RefaceDxParamId::OpFreqFine(op), v.min(99))),
        _ => None,
    }
}

fn is_valid_common_offset(off: usize) -> bool {
    matches!(off, 0x00..=0x09 | 0x0C..=0x22)
}

fn is_valid_op_offset(off: usize) -> bool {
    off <= 0x18
}

impl SynthDevice for RefaceDx {
    type State = RefaceDxState;
    type ParamId = RefaceDxParamId;
    type EditCmd = RefaceDxCmd;

    fn name(&self) -> &'static str {
        "Yamaha Reface DX"
    }

    fn clap_id(&self) -> &'static str {
        "com.soundeasel.reface-dx"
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
            MODEL_DX,
            BULK_HEADER_ADDR,
        ));
    }

    fn set_hardware_sync_mode(&self, state: &Self::State, enabled: bool, out: &mut OutboundQueue) {
        if enabled {
            out.push(midi_control_packet(0, state.device_id, MODEL_DX, true));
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

        // Handle Yamaha Reface DX SysEx
        if raw_msg[0] == 0xF0 {
            let Some(msg) = parse_yamaha_sysex(raw_msg, MODEL_DX) else {
                return IngestOutcome::Ignored;
            };
            match msg {
                YamahaMessage::BulkDump { addr, data, .. } => {
                    if addr == BULK_HEADER_ADDR {
                        state.bulk_buffer = DxBulkBuffer {
                            in_bulk: true,
                            common: None,
                            ops: [None; 4],
                        };
                        return IngestOutcome::Partial;
                    }
                    if addr == DX_COMMON_BASE_ADDR && data.len() == DX_COMMON_LEN {
                        let mut buf = [0u8; DX_COMMON_LEN];
                        buf.copy_from_slice(data);
                        sanitize_dx_common(&mut buf);
                        if state.bulk_buffer.in_bulk {
                            state.bulk_buffer.common = Some(buf);
                            return IngestOutcome::Partial;
                        }
                        state.common_bytes = buf;
                        state.bulk_ingest_seq = state.bulk_ingest_seq.wrapping_add(1);
                        return IngestOutcome::StateChanged {
                            touched_param: None,
                            request_pull: false,
                        };
                    }
                    if addr[0] == 0x31
                        && addr[1] <= 0x03
                        && addr[2] == 0x00
                        && data.len() == DX_OP_LEN
                    {
                        let op_idx = usize::from(addr[1]);
                        let mut buf = [0u8; DX_OP_LEN];
                        buf.copy_from_slice(data);
                        sanitize_dx_op(&mut buf);
                        if state.bulk_buffer.in_bulk {
                            state.bulk_buffer.ops[op_idx] = Some(buf);
                            return IngestOutcome::Partial;
                        }
                        state.op_bytes[op_idx] = buf;
                        state.bulk_ingest_seq = state.bulk_ingest_seq.wrapping_add(1);
                        return IngestOutcome::StateChanged {
                            touched_param: None,
                            request_pull: false,
                        };
                    }
                    if addr == BULK_FOOTER_ADDR {
                        state.bulk_buffer.in_bulk = false;
                        let mut committed = false;
                        if let Some(common) = state.bulk_buffer.common.take() {
                            state.common_bytes = common;
                            committed = true;
                        }
                        for op_idx in 0..4 {
                            if let Some(op) = state.bulk_buffer.ops[op_idx].take() {
                                state.op_bytes[op_idx] = op;
                                committed = true;
                            }
                        }
                        return if committed {
                            state.bulk_ingest_seq = state.bulk_ingest_seq.wrapping_add(1);
                            IngestOutcome::StateChanged {
                                touched_param: None,
                                request_pull: false,
                            }
                        } else {
                            IngestOutcome::Ignored
                        };
                    }
                    return IngestOutcome::Ignored;
                }
                YamahaMessage::ParamChange { addr, data, .. } => {
                    if addr[0] == 0x30 && addr[1] == 0x00 {
                        let start = usize::from(addr[2]);
                        let mut candidate = state.common_bytes;
                        let mut touched = None;
                        let mut touched_count = 0usize;
                        for (i, &val) in data.iter().enumerate() {
                            let off = start + i;
                            if off < DX_COMMON_LEN && is_valid_common_offset(off) {
                                candidate[off] = val & 0x7F;
                            }
                        }
                        sanitize_dx_common(&mut candidate);
                        for (off, (&cand, &cur)) in candidate
                            .iter()
                            .zip(state.common_bytes.iter())
                            .enumerate()
                            .take(DX_COMMON_LEN)
                        {
                            if cand != cur {
                                touched_count += 1;
                                touched = RefaceDxParamId::from_address([0x30, 0x00, off as u8]);
                            }
                        }
                        if touched_count > 0 {
                            state.common_bytes = candidate;
                            return IngestOutcome::StateChanged {
                                touched_param: if touched_count == 1 { touched } else { None },
                                request_pull: false,
                            };
                        }
                    } else if addr[0] == 0x31 && addr[1] <= 0x03 {
                        let op_idx = usize::from(addr[1]);
                        let start = usize::from(addr[2]);
                        let mut candidate = state.op_bytes[op_idx];
                        let mut touched = None;
                        let mut touched_count = 0usize;
                        for (i, &val) in data.iter().enumerate() {
                            let off = start + i;
                            if off < DX_OP_LEN && is_valid_op_offset(off) {
                                candidate[off] = val & 0x7F;
                            }
                        }
                        sanitize_dx_op(&mut candidate);
                        for (off, (&cand, &cur)) in candidate
                            .iter()
                            .zip(state.op_bytes[op_idx].iter())
                            .enumerate()
                            .take(DX_OP_LEN)
                        {
                            if cand != cur {
                                touched_count += 1;
                                touched = RefaceDxParamId::from_address([0x31, addr[1], off as u8]);
                            }
                        }
                        if touched_count > 0 {
                            state.op_bytes[op_idx] = candidate;
                            return IngestOutcome::StateChanged {
                                touched_param: if touched_count == 1 { touched } else { None },
                                request_pull: false,
                            };
                        }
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
            if let Some((param, decoded)) = decode_dx_cc(cc, val) {
                let prev = state.param(param);
                let next = state.set_param(param, decoded);
                if next != prev {
                    return IngestOutcome::StateChanged {
                        touched_param: Some(param),
                        request_pull: false,
                    };
                }
            }
        }

        // Handle Program Change (0..=31) mirrored from hardware voice selection:
        // always request a debounced full Bulk Dump so EG/LFO/FX parameters align.
        if (raw_msg[0] & 0xF0) == 0xC0 && raw_msg.len() >= 2 {
            let ch = raw_msg[0] & 0x0F;
            if !state.omni_hw_rx && ch != (state.midi_channel & 0x0F) {
                return IngestOutcome::Ignored;
            }
            let prog = raw_msg[1] & 0x7F;
            if prog < 32 {
                state.preset_slot = Some(prog);
                return IngestOutcome::StateChanged {
                    touched_param: None,
                    request_pull: true,
                };
            }
        }

        IngestOutcome::Ignored
    }

    fn recognizes_hardware_cc(&self, state: &Self::State, channel: u8, cc: u8) -> bool {
        (state.omni_hw_rx || (channel & 0x0F) == (state.midi_channel & 0x0F))
            && decode_dx_cc(cc, 0).is_some()
    }

    fn recognizes_hardware_pc(&self, state: &Self::State, channel: u8, program: u8) -> bool {
        (state.omni_hw_rx || (channel & 0x0F) == (state.midi_channel & 0x0F))
            && (program & 0x7F) < 32
    }

    fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue) {
        let dev = state.device_id & 0x0F;
        match cmd {
            RefaceDxCmd::SetParam { param, value } => {
                let v = state.set_param(param, value);
                out.push(param_change_packet(0, dev, MODEL_DX, param.address(), &[v]));
            }
            RefaceDxCmd::SetParams(pairs) => {
                for (param, value) in pairs {
                    let prev = state.param(param);
                    let v = state.set_param(param, value);
                    if v != prev {
                        out.push(param_change_packet(0, dev, MODEL_DX, param.address(), &[v]));
                    }
                }
            }
            RefaceDxCmd::SetAlgorithm(algo) => {
                let v = algo.min(11);
                state.common_bytes[0x10] = v;
                out.push(param_change_packet(
                    0,
                    dev,
                    MODEL_DX,
                    [0x30, 0x00, 0x10],
                    &[v],
                ));
            }
            RefaceDxCmd::RoleSafeSwitchAlgorithm {
                target_algo,
                perm,
                promoted_carriers,
                carrier_cap,
            } => {
                let old_ops = state.op_bytes;
                for (dst, &src) in perm.iter().enumerate() {
                    let s = usize::from(src.min(3));
                    state.op_bytes[dst] = old_ops[s];
                }
                let cap = carrier_cap.min(127);
                for dst in promoted_carriers {
                    let d = usize::from(dst.min(3));
                    state.op_bytes[d][0x12] = state.op_bytes[d][0x12].min(cap);
                }
                state.common_bytes[0x10] = target_algo.min(11);
                self.emit_bulk_dump(state, out);
            }
            RefaceDxCmd::SetVoiceName(name) => {
                // Voice Name1..Name10 are individual Size=1 parameters (`30 00 00`..`30 00 09`).
                let mut prev = [0u8; 10];
                prev.copy_from_slice(&state.common_bytes[0..10]);
                let bytes = state.set_voice_name_bytes(&name);
                for (i, (&old_b, &new_b)) in prev.iter().zip(bytes.iter()).enumerate() {
                    if old_b != new_b {
                        out.push(param_change_packet(
                            0,
                            dev,
                            MODEL_DX,
                            [0x30, 0x00, i as u8],
                            &[new_b],
                        ));
                    }
                }
            }
            RefaceDxCmd::SelectActiveOp(op) => {
                state.active_op = op.min(3);
            }
            RefaceDxCmd::CopyOperator { src, dst } => {
                let s = usize::from(src.min(3));
                let d = usize::from(dst.min(3));
                if s != d {
                    state.op_bytes[d] = state.op_bytes[s];
                    // Emit a 3-frame partial Operator Bulk Dump (Header + Op + Footer)
                    self.emit_operator_bulk_dump(state, d as u8, out);
                }
            }
            RefaceDxCmd::SwapOperators { a, b } => {
                let ia = usize::from(a.min(3));
                let ib = usize::from(b.min(3));
                if ia != ib {
                    state.op_bytes.swap(ia, ib);
                    self.emit_operator_bulk_dump(state, ia as u8, out);
                    self.emit_operator_bulk_dump(state, ib as u8, out);
                }
            }
            RefaceDxCmd::CopyEg { src, targets } => {
                let s = usize::from(src.min(3));
                let src_eg = state.op_bytes[s];
                for dst in targets {
                    let d = usize::from(dst.min(3));
                    if d == s {
                        continue;
                    }
                    for off in 0x01u8..=0x08u8 {
                        let v = src_eg[usize::from(off)];
                        if state.op_bytes[d][usize::from(off)] != v {
                            state.op_bytes[d][usize::from(off)] = v;
                            out.push(param_change_packet(
                                0,
                                dev,
                                MODEL_DX,
                                [0x31, d as u8, off],
                                &[v],
                            ));
                        }
                    }
                }
            }
            RefaceDxCmd::LoadPresetSlot(slot) => {
                let prog = slot.min(31);
                state.preset_slot = Some(prog);
                let ch = state.midi_channel & 0x0F;
                out.push(OutboundPacket::channel_2(0, 0xC0 | ch, prog));
            }
            RefaceDxCmd::LoadVoice {
                mut common_bytes,
                mut op_bytes,
            } => {
                sanitize_dx_common(&mut common_bytes);
                for op in &mut op_bytes {
                    sanitize_dx_op(op);
                }
                state.common_bytes = common_bytes;
                state.op_bytes = op_bytes;
                state.preset_slot = None;
                self.emit_bulk_dump(state, out);
            }
            RefaceDxCmd::SetReceiveChannel(rx_ch) => {
                out.push(receive_channel_packet(0, dev, MODEL_DX, rx_ch));
            }
            RefaceDxCmd::SetDeviceId(id) => {
                state.device_id = id & 0x0F;
            }
            RefaceDxCmd::SetMidiChannel(ch) => {
                state.midi_channel = ch & 0x0F;
            }
            RefaceDxCmd::RequestHardwareState => {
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
            RefaceDxCmd::SetParam {
                param: *id,
                value: raw,
            },
            out,
        );
    }

    fn context_bank(&self, state: &Self::State, tab_id: u8) -> [Option<Self::ParamId>; 8] {
        match tab_id {
            // Tab 0 (Voice / Global Overview): Algorithm, Op 1..4 Levels, Op 1 Feedback, FX1 P1, FX2 P1
            0 => [
                Some(RefaceDxParamId::Algorithm),
                Some(RefaceDxParamId::OpLevel(0)),
                Some(RefaceDxParamId::OpLevel(1)),
                Some(RefaceDxParamId::OpLevel(2)),
                Some(RefaceDxParamId::OpLevel(3)),
                Some(RefaceDxParamId::OpFeedbackLevel(0)),
                Some(RefaceDxParamId::Effect1Param1),
                Some(RefaceDxParamId::Effect2Param1),
            ],
            // Tab 1 (Operator Editor): Active Op Level, FB, Coarse, Fine, EG R1..R4
            _ => {
                let op = state.active_op.min(3);
                [
                    Some(RefaceDxParamId::OpLevel(op)),
                    Some(RefaceDxParamId::OpFeedbackLevel(op)),
                    Some(RefaceDxParamId::OpFreqCoarse(op)),
                    Some(RefaceDxParamId::OpFreqFine(op)),
                    Some(RefaceDxParamId::OpEgRate(op, 1)),
                    Some(RefaceDxParamId::OpEgRate(op, 2)),
                    Some(RefaceDxParamId::OpEgRate(op, 3)),
                    Some(RefaceDxParamId::OpEgRate(op, 4)),
                ]
            }
        }
    }

    fn active_part_channel(&self, state: &Self::State) -> Option<u8> {
        Some(state.midi_channel & 0x0F)
    }

    fn reset_messages(&self, _state: &Self::State, _out: &mut OutboundQueue) {
        // Reface DX has no separate MIDI Reset SysEx; Bulk Dump overwrites the edit buffer atomically.
    }

    fn reset_state(&self, state: &mut Self::State) {
        let dev_id = state.device_id;
        let ch = state.midi_channel;
        let omni = state.omni_hw_rx;
        *state = RefaceDxState::default();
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
        let mut diffs: Vec<([u8; 3], u8)> = Vec::new();
        for off in 0..DX_COMMON_LEN {
            if is_valid_common_offset(off) && from.common_bytes[off] != to.common_bytes[off] {
                diffs.push(([0x30, 0x00, off as u8], to.common_bytes[off]));
            }
        }
        for op in 0..4usize {
            for off in 0..DX_OP_LEN {
                if is_valid_op_offset(off) && from.op_bytes[op][off] != to.op_bytes[op][off] {
                    diffs.push(([0x31, op as u8, off as u8], to.op_bytes[op][off]));
                }
            }
        }

        if diffs.is_empty() {
            return;
        }
        // Fall back to full 6-frame Bulk Dump (241 B) when many parameters differ
        if diffs.len() > 24 {
            self.emit_bulk_dump(to, out);
            return;
        }
        let dev = to.device_id & 0x0F;
        for (addr, val) in diffs {
            out.push(param_change_packet(0, dev, MODEL_DX, addr, &[val]));
        }
    }

    fn sync_scope(&self, state: &Self::State, scope: SyncScope, out: &mut OutboundQueue) {
        let dev = state.device_id & 0x0F;
        match scope {
            SyncScope::Full => self.sync_hardware(state, out),
            SyncScope::ActivePart => {
                self.emit_operator_bulk_dump(state, state.active_op.min(3), out);
            }
            SyncScope::EfxOnly => {
                // Effect 1 & 2 params (`30 00 1D..22`) are individual Size=1 parameters.
                for al in 0x1Du8..=0x22u8 {
                    out.push(param_change_packet(
                        0,
                        dev,
                        MODEL_DX,
                        [0x30, 0x00, al],
                        &[state.common_bytes[usize::from(al)]],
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
    fn dx_syx_export_is_exact_241_bytes_and_roundtrips_out_of_order() {
        let dev = RefaceDx::new();
        let mut src = RefaceDxState::default();
        src.set_voice_name_bytes("FM Rhodes");
        src.set_param(RefaceDxParamId::Algorithm, 7); // ALGO 8
        src.set_param(RefaceDxParamId::OpLevel(1), 102);
        src.set_param(RefaceDxParamId::OpFeedbackLevel(3), 75);
        src.set_param(RefaceDxParamId::OpFeedbackType(3), 1);
        src.set_param(RefaceDxParamId::Effect1Type, 3); // Chorus
        src.set_param(RefaceDxParamId::Effect2Type, 7); // Reverb

        let syx = export_device_sync_syx(&dev, &src, false);
        assert_eq!(
            syx.len(),
            241,
            "DX 6-frame bulk dump must be exactly 241 bytes"
        );

        let frames = split_syx_frames(&syx);
        // Header (1) + Voice Common (1) + Ops 1..4 (4) + Footer (1) = 7 frames, 241 bytes total
        assert_eq!(frames.len(), 7);
        assert_eq!(
            frames[0],
            &[0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x05, 0x0E, 0x0F, 0x00, 0x5E, 0xF7]
        );
        assert_eq!(
            frames[6],
            &[0xF0, 0x43, 0x00, 0x7F, 0x1C, 0x00, 0x04, 0x05, 0x0F, 0x0F, 0x00, 0x5D, 0xF7]
        );

        // Feed Header, then Op 4, Op 2, Voice Common, Op 1, Op 3 (out of order!), then Footer
        let mut dst = RefaceDxState::default();
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[0]),
            IngestOutcome::Partial
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[5]),
            IngestOutcome::Partial
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[3]),
            IngestOutcome::Partial
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[1]),
            IngestOutcome::Partial
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[2]),
            IngestOutcome::Partial
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[4]),
            IngestOutcome::Partial
        );
        // Must not commit until Footer arrives
        assert_eq!(dst.voice_name(), "Init Voice");
        assert_eq!(
            dev.ingest_hardware_midi(&mut dst, 0, frames[6]),
            IngestOutcome::StateChanged {
                touched_param: None,
                request_pull: false,
            }
        );
        assert_eq!(dst.common_bytes, src.common_bytes);
        assert_eq!(dst.op_bytes, src.op_bytes);
        assert_eq!(dst.voice_name(), "FM Rhodes");
    }

    #[test]
    fn dx_param_change_cc_ingest_active_sensing_and_context_bank() {
        let dev = RefaceDx::new();
        let mut state = RefaceDxState::default();
        let mut q = OutboundQueue::new(20);

        // Active Sensing 0xFE and Clock 0xF8 ignored cleanly
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xFE]),
            IngestOutcome::Ignored
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xF8]),
            IngestOutcome::Ignored
        );

        // Op 2 Output Level Parameter Change (31 01 12 = 100) — no byte count, no checksum
        dev.apply_edit(
            &mut state,
            RefaceDxCmd::SetParam {
                param: RefaceDxParamId::OpLevel(1),
                value: 100,
            },
            &mut q,
        );
        let pkts: Vec<_> = q.drain_all_sysex().collect();
        assert_eq!(pkts.len(), 1);
        assert_eq!(
            pkts[0].as_slice(),
            &[0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x05, 0x31, 0x01, 0x12, 100, 0xF7]
        );
        assert_eq!(pkts[0].coalesce_key, Some([0, 0x31, 0x01, 0x12]));

        // Front-panel CC ingestion: CC 80 = 81 => ALGO 8 (index 7), CC 102 = 77 => Op2 Level = 77
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xB0, 80, 81]),
            IngestOutcome::StateChanged {
                touched_param: Some(RefaceDxParamId::Algorithm),
                request_pull: false,
            }
        );
        assert_eq!(state.algorithm(), 7);
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xB0, 102, 77]),
            IngestOutcome::StateChanged {
                touched_param: Some(RefaceDxParamId::OpLevel(1)),
                request_pull: false,
            }
        );
        assert_eq!(state.param(RefaceDxParamId::OpLevel(1)), 77);
        // Repeated unchanged CC returns Ignored
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xB0, 102, 77]),
            IngestOutcome::Ignored
        );

        // Context banks for Tab 0 and Tab 1
        let bank0 = dev.context_bank(&state, 0);
        assert_eq!(bank0[0], Some(RefaceDxParamId::Algorithm));
        assert_eq!(bank0[1], Some(RefaceDxParamId::OpLevel(0)));
        assert_eq!(bank0[7], Some(RefaceDxParamId::Effect2Param1));

        state.active_op = 2;
        let bank1 = dev.context_bank(&state, 1);
        assert_eq!(bank1[0], Some(RefaceDxParamId::OpLevel(2)));
        assert_eq!(bank1[4], Some(RefaceDxParamId::OpEgRate(2, 1)));
        assert_eq!(bank1[7], Some(RefaceDxParamId::OpEgRate(2, 4)));
    }

    #[test]
    fn dx_algo_buckets_operator_ccs_and_program_change_pull() {
        let dev = RefaceDx::new();
        let mut state = RefaceDxState::default();

        // Exact 12-bucket boundaries for CC 80 (Algorithm)
        let algo_bounds = [
            (0u8, 0u8),
            (11, 0),
            (12, 1),
            (21, 1),
            (22, 2),
            (32, 2),
            (33, 3),
            (42, 3),
            (43, 4),
            (53, 4),
            (54, 5),
            (64, 5),
            (65, 6),
            (74, 6),
            (75, 7),
            (85, 7),
            (86, 8),
            (95, 8),
            (96, 9),
            (106, 9),
            (107, 10),
            (116, 10),
            (117, 11),
            (127, 11),
        ];
        state.set_param(RefaceDxParamId::Algorithm, 11);
        for &(cc_val, expected_algo) in &algo_bounds {
            let prev = state.algorithm();
            let out = dev.ingest_hardware_midi(&mut state, 0, &[0xB0, 80, cc_val]);
            if prev == expected_algo {
                assert_eq!(out, IngestOutcome::Ignored);
            } else {
                assert_eq!(
                    out,
                    IngestOutcome::StateChanged {
                        touched_param: Some(RefaceDxParamId::Algorithm),
                        request_pull: false,
                    }
                );
            }
            assert_eq!(state.algorithm(), expected_algo);
        }

        // All 4 operators: Level, FB Level, FB Type (63->0, 64->1), Freq Mode (63->0, 64->1),
        // Coarse (0..=31 clamped), Fine (0..=99 clamped)
        let op_bases: [(u8, u8); 4] = [(0, 85), (1, 102), (2, 108), (3, 114)];
        for &(op, base) in &op_bases {
            // Output Level
            let target_lvl = 50 + op * 10;
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base, target_lvl]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpLevel(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpLevel(op)), target_lvl);

            // Feedback Level
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base + 1, 44]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpFeedbackLevel(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpFeedbackLevel(op)), 44);

            // Feedback Type: 64 -> 1 (Square), 63 -> 0 (Saw)
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base + 2, 64]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpFeedbackType(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpFeedbackType(op)), 1);
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base + 2, 63]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpFeedbackType(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpFeedbackType(op)), 0);

            // Freq Mode: 64 -> 1 (Fixed), 63 -> 0 (Ratio)
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base + 3, 64]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpFreqMode(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpFreqMode(op)), 1);
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base + 3, 63]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpFreqMode(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpFreqMode(op)), 0);

            // Freq Coarse (clamped to 31)
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base + 4, 127]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpFreqCoarse(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpFreqCoarse(op)), 31);

            // Freq Fine (clamped to 99)
            assert_eq!(
                dev.ingest_hardware_midi(&mut state, 0, &[0xB0, base + 5, 127]),
                IngestOutcome::StateChanged {
                    touched_param: Some(RefaceDxParamId::OpFreqFine(op)),
                    request_pull: false,
                }
            );
            assert_eq!(state.param(RefaceDxParamId::OpFreqFine(op)), 99);
        }

        // Program Change triggers request_pull == true (even if repeated on same slot)
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xC0, 12]),
            IngestOutcome::StateChanged {
                touched_param: None,
                request_pull: true,
            }
        );
        assert_eq!(state.preset_slot, Some(12));
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xC0, 12]),
            IngestOutcome::StateChanged {
                touched_param: None,
                request_pull: true,
            }
        );
        assert_eq!(
            dev.ingest_hardware_midi(&mut state, 0, &[0xC0, 32]),
            IngestOutcome::Ignored
        );

        // Enabling Live HW Sync emits System Parameter Change 00 00 0E = 01 (MIDI Control ON)
        let mut sync_q = OutboundQueue::new(20);
        dev.set_hardware_sync_mode(&state, false, &mut sync_q);
        assert!(sync_q.is_empty());
        dev.set_hardware_sync_mode(&state, true, &mut sync_q);
        let pkts: Vec<_> = sync_q.drain_all_sysex().collect();
        assert_eq!(pkts.len(), 1);
        assert_eq!(
            pkts[0].as_slice(),
            &[0xF0, 0x43, 0x10, 0x7F, 0x1C, 0x05, 0x00, 0x00, 0x0E, 0x01, 0xF7]
        );
    }

    #[test]
    fn dx_commands_copy_operator_preset_slot_and_voice_name() {
        let dev = RefaceDx::new();
        let mut state = RefaceDxState::default();
        let mut q = OutboundQueue::new(20);

        dev.apply_edit(
            &mut state,
            RefaceDxCmd::SetVoiceName("E.Piano 1".into()),
            &mut q,
        );
        assert_eq!(state.voice_name(), "E.Piano 1");
        // Individual 1-byte Parameter Changes (11 bytes each) for changed ASCII slots
        let name_pkts: Vec<_> = q.drain_all_sysex().collect();
        assert!(!name_pkts.is_empty());
        assert!(name_pkts.iter().all(|p| p.as_slice().len() == 11));

        state.set_param(RefaceDxParamId::OpLevel(0), 115);
        state.set_param(RefaceDxParamId::OpFreqCoarse(0), 7);
        dev.apply_edit(
            &mut state,
            RefaceDxCmd::CopyOperator { src: 0, dst: 2 },
            &mut q,
        );
        assert_eq!(state.op_bytes[2], state.op_bytes[0]);
        // 3-frame partial Operator Bulk Dump (Header + Op 3 + Footer)
        let copy_pkts: Vec<_> = q.drain_all_sysex().collect();
        assert_eq!(copy_pkts.len(), 3);
        assert!(copy_pkts.iter().all(|p| p.coalesce_key.is_none()));

        dev.sync_scope(&state, SyncScope::EfxOnly, &mut q);
        let efx_pkts: Vec<_> = q.drain_all_sysex().collect();
        assert_eq!(efx_pkts.len(), 6);
        assert!(efx_pkts.iter().all(|p| p.as_slice().len() == 11));

        dev.apply_edit(&mut state, RefaceDxCmd::LoadPresetSlot(15), &mut q);
        assert_eq!(state.preset_slot, Some(15));
        assert_eq!(q.channel_len(), 1);
        let pkt = q.pop_ready_channel().unwrap();
        assert_eq!(pkt.as_slice(), &[0xC0, 15]);

        // LoadVoice + multi-voice .syx bank export/parse roundtrip
        let mut p1 = DxVoicePatch::from_state(&state);
        p1.common_bytes[0..10].copy_from_slice(b"BankOne   ");
        p1.common_bytes[0x10] = 7; // ALGO 8
        let mut p2 = DxVoicePatch::from_state(&state);
        p2.common_bytes[0..10].copy_from_slice(b"BankTwo   ");
        p2.common_bytes[0x10] = 11; // ALGO 12

        let bank_syx = export_dx_bank_syx(0, &[Some(p1.clone()), None, Some(p2.clone())]);
        assert_eq!(bank_syx.len(), 241 * 2);
        let parsed = parse_dx_syx_voices(&bank_syx);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "BankOne");
        assert_eq!(parsed[0].algorithm_1based(), 8);
        assert_eq!(parsed[1].name, "BankTwo");
        assert_eq!(parsed[1].algorithm_1based(), 12);

        dev.apply_edit(
            &mut state,
            RefaceDxCmd::LoadVoice {
                common_bytes: parsed[1].common_bytes,
                op_bytes: parsed[1].op_bytes,
            },
            &mut q,
        );
        assert_eq!(state.voice_name(), "BankTwo");
        assert_eq!(state.algorithm(), 11);
        assert_eq!(state.preset_slot, None);
        assert_eq!(q.sysex_len(), 7);
    }

    fn assert_dx_variant_covered(id: RefaceDxParamId) -> &'static str {
        match id {
            RefaceDxParamId::Transpose => "Transpose",
            RefaceDxParamId::PartMode => "PartMode",
            RefaceDxParamId::PortamentoTime => "PortamentoTime",
            RefaceDxParamId::PitchBendRange => "PitchBendRange",
            RefaceDxParamId::Algorithm => "Algorithm",
            RefaceDxParamId::LfoWave => "LfoWave",
            RefaceDxParamId::LfoSpeed => "LfoSpeed",
            RefaceDxParamId::LfoDelay => "LfoDelay",
            RefaceDxParamId::LfoPmd => "LfoPmd",
            RefaceDxParamId::PitchEgRate(_) => "PitchEgRate",
            RefaceDxParamId::PitchEgLevel(_) => "PitchEgLevel",
            RefaceDxParamId::Effect1Type => "Effect1Type",
            RefaceDxParamId::Effect1Param1 => "Effect1Param1",
            RefaceDxParamId::Effect1Param2 => "Effect1Param2",
            RefaceDxParamId::Effect2Type => "Effect2Type",
            RefaceDxParamId::Effect2Param1 => "Effect2Param1",
            RefaceDxParamId::Effect2Param2 => "Effect2Param2",
            RefaceDxParamId::OpEnabled(_) => "OpEnabled",
            RefaceDxParamId::OpEgRate(_, _) => "OpEgRate",
            RefaceDxParamId::OpEgLevel(_, _) => "OpEgLevel",
            RefaceDxParamId::OpKscRate(_) => "OpKscRate",
            RefaceDxParamId::OpKscLeftDepth(_) => "OpKscLeftDepth",
            RefaceDxParamId::OpKscRightDepth(_) => "OpKscRightDepth",
            RefaceDxParamId::OpKscLeftCurve(_) => "OpKscLeftCurve",
            RefaceDxParamId::OpKscRightCurve(_) => "OpKscRightCurve",
            RefaceDxParamId::OpLfoAmd(_) => "OpLfoAmd",
            RefaceDxParamId::OpLfoPmdOn(_) => "OpLfoPmdOn",
            RefaceDxParamId::OpPegOn(_) => "OpPegOn",
            RefaceDxParamId::OpVelSens(_) => "OpVelSens",
            RefaceDxParamId::OpLevel(_) => "OpLevel",
            RefaceDxParamId::OpFeedbackLevel(_) => "OpFeedbackLevel",
            RefaceDxParamId::OpFeedbackType(_) => "OpFeedbackType",
            RefaceDxParamId::OpFreqMode(_) => "OpFreqMode",
            RefaceDxParamId::OpFreqCoarse(_) => "OpFreqCoarse",
            RefaceDxParamId::OpFreqFine(_) => "OpFreqFine",
            RefaceDxParamId::OpDetune(_) => "OpDetune",
        }
    }

    #[test]
    fn exhaustive_reface_dx_param_matrix_metadata_bounds_sysex_and_roundtrip() {
        let dev = RefaceDx::new();
        let mut ids = vec![
            RefaceDxParamId::Transpose,
            RefaceDxParamId::PartMode,
            RefaceDxParamId::PortamentoTime,
            RefaceDxParamId::PitchBendRange,
            RefaceDxParamId::Algorithm,
            RefaceDxParamId::LfoWave,
            RefaceDxParamId::LfoSpeed,
            RefaceDxParamId::LfoDelay,
            RefaceDxParamId::LfoPmd,
            RefaceDxParamId::Effect1Type,
            RefaceDxParamId::Effect1Param1,
            RefaceDxParamId::Effect1Param2,
            RefaceDxParamId::Effect2Type,
            RefaceDxParamId::Effect2Param1,
            RefaceDxParamId::Effect2Param2,
        ];
        for stage in 1u8..=4u8 {
            ids.push(RefaceDxParamId::PitchEgRate(stage));
            ids.push(RefaceDxParamId::PitchEgLevel(stage));
        }
        for op in 0u8..4u8 {
            ids.extend([
                RefaceDxParamId::OpEnabled(op),
                RefaceDxParamId::OpKscRate(op),
                RefaceDxParamId::OpKscLeftDepth(op),
                RefaceDxParamId::OpKscRightDepth(op),
                RefaceDxParamId::OpKscLeftCurve(op),
                RefaceDxParamId::OpKscRightCurve(op),
                RefaceDxParamId::OpLfoAmd(op),
                RefaceDxParamId::OpLfoPmdOn(op),
                RefaceDxParamId::OpPegOn(op),
                RefaceDxParamId::OpVelSens(op),
                RefaceDxParamId::OpLevel(op),
                RefaceDxParamId::OpFeedbackLevel(op),
                RefaceDxParamId::OpFeedbackType(op),
                RefaceDxParamId::OpFreqMode(op),
                RefaceDxParamId::OpFreqCoarse(op),
                RefaceDxParamId::OpFreqFine(op),
                RefaceDxParamId::OpDetune(op),
            ]);
            for stage in 1u8..=4u8 {
                ids.push(RefaceDxParamId::OpEgRate(op, stage));
                ids.push(RefaceDxParamId::OpEgLevel(op, stage));
            }
        }

        for id in ids {
            let tag = assert_dx_variant_covered(id);
            assert_eq!(
                RefaceDxParamId::from_address(id.address()),
                Some(id),
                "{tag} ({id:?}) address bijection failed"
            );
            let def_norm = dev
                .default_param_norm(&id)
                .unwrap_or_else(|| panic!("{tag} ({id:?}) default_param_norm None"));
            assert!(
                (0.0..=1.0).contains(&def_norm),
                "{tag} ({id:?}) default_param_norm out of range: {def_norm}"
            );

            let (lo, hi) = id.range();
            let mut observed = [0.0f32; 3];
            for (idx, &target_norm) in [0.0f32, 0.5, 1.0].iter().enumerate() {
                let mut src = RefaceDxState::default();
                let mut fresh = RefaceDxState::default();
                let opp = if idx == 0 { hi } else { lo };
                fresh.set_param(id, opp);

                let mut q = OutboundQueue::new(0);
                dev.set_param_norm(&mut src, &id, target_norm, &mut q);
                let pkts: Vec<_> = q.drain_all_sysex().collect();
                assert_eq!(pkts.len(), 1, "{tag} ({id:?}) expected 1 SysEx packet");
                let bytes = pkts[0].as_slice();
                assert_eq!(bytes.first().copied(), Some(0xF0));
                assert_eq!(bytes.last().copied(), Some(0xF7));
                for &b in &bytes[1..bytes.len() - 1] {
                    assert!(b <= 0x7F, "{tag} non-7-bit SysEx byte 0x{b:02X}");
                }
                assert!(
                    matches!(
                        parse_yamaha_sysex(bytes, MODEL_DX),
                        Some(YamahaMessage::ParamChange { .. })
                    ),
                    "{tag} ({id:?}) invalid Yamaha ParamChange: {bytes:02X?}"
                );

                let outcome = dev.ingest_hardware_midi(&mut fresh, 0, bytes);
                assert_eq!(
                    outcome,
                    IngestOutcome::StateChanged {
                        touched_param: Some(id),
                        request_pull: false,
                    },
                    "{tag} ({id:?}) ingest failed at norm={target_norm}"
                );
                assert_eq!(fresh.param(id), src.param(id), "{tag} ({id:?}) raw drift");
                let src_norm = dev.get_param_norm(&src, &id).unwrap();
                let fresh_norm = dev.get_param_norm(&fresh, &id).unwrap();
                assert!(
                    (src_norm - fresh_norm).abs() < 1e-6,
                    "{tag} ({id:?}) norm drift"
                );
                observed[idx] = src_norm;
            }
            assert!(
                observed[0] <= observed[1] + 1e-5 && observed[1] <= observed[2] + 1e-5,
                "{tag} ({id:?}) non-monotonic norms: {observed:?}"
            );
            assert!(
                observed[0] <= 1e-4,
                "{tag} ({id:?}) min norm mismatch: {}",
                observed[0]
            );
            assert!(
                (observed[2] - 1.0).abs() <= 1e-4,
                "{tag} ({id:?}) max norm mismatch: {}",
                observed[2]
            );
        }
    }

    #[test]
    fn dx_diff_states_sync_scope_reset_and_headerless_syx_fallback() {
        let dev = RefaceDx::new();
        let a = RefaceDxState::default();
        let mut b = a.clone();
        let mut q = OutboundQueue::new(0);

        dev.diff_states(&a, &b, &mut q);
        assert!(q.is_empty());

        // Small diff (<= 24) emits individual ParamChanges
        b.set_param(RefaceDxParamId::Algorithm, 5);
        b.set_param(RefaceDxParamId::OpLevel(1), 88);
        dev.diff_states(&a, &b, &mut q);
        let small: Vec<_> = q.drain_all_sysex().collect();
        assert_eq!(small.len(), 2);
        assert!(small.iter().all(|p| p.as_slice().len() == 11));

        // Large diff (> 24) falls back to 7-frame Bulk Dump (241 B)
        let mut big = a.clone();
        for op in 0..4u8 {
            big.set_param(RefaceDxParamId::OpLevel(op), 70);
            big.set_param(RefaceDxParamId::OpFreqCoarse(op), 4);
            big.set_param(RefaceDxParamId::OpFreqFine(op), 15);
            big.set_param(RefaceDxParamId::OpDetune(op), 72);
            big.set_param(RefaceDxParamId::OpFeedbackLevel(op), 32);
            big.set_param(RefaceDxParamId::OpEgRate(op, 1), 90);
            big.set_param(RefaceDxParamId::OpEgRate(op, 4), 45);
        }
        dev.diff_states(&a, &big, &mut q);
        assert_eq!(q.sysex_len(), 7);
        q.clear();

        // ActivePart emits 3-frame Op Bulk Dump; Full emits 7-frame Bulk Dump
        dev.sync_scope(&big, SyncScope::ActivePart, &mut q);
        assert_eq!(q.sysex_len(), 3);
        q.clear();
        dev.sync_scope(&big, SyncScope::Full, &mut q);
        assert_eq!(q.sysex_len(), 7);
        q.clear();

        // Addressing & System Parameter commands + reset_state preserving addressing
        dev.apply_edit(&mut big, RefaceDxCmd::SetAlgorithm(9), &mut q);
        assert_eq!(big.algorithm(), 9);
        dev.apply_edit(&mut big, RefaceDxCmd::SetDeviceId(3), &mut q);
        dev.apply_edit(&mut big, RefaceDxCmd::SetMidiChannel(6), &mut q);
        dev.apply_edit(&mut big, RefaceDxCmd::SetReceiveChannel(16), &mut q);
        dev.apply_edit(&mut big, RefaceDxCmd::RequestHardwareState, &mut q);
        assert_eq!(q.sysex_len(), 3);
        q.clear();

        dev.reset_state(&mut big);
        assert_eq!(big.device_id, 3);
        assert_eq!(big.midi_channel, 6);
        assert_eq!(big.algorithm(), 0);

        // Headerless multi-voice fallback in parse_dx_syx_voices (Common + Ops without Header/Footer)
        let mut s1 = RefaceDxState::default();
        s1.set_voice_name_bytes("Headerless1");
        s1.set_param(RefaceDxParamId::Algorithm, 3);
        let mut s2 = RefaceDxState::default();
        s2.set_voice_name_bytes("Headerless2");
        s2.set_param(RefaceDxParamId::Algorithm, 8);
        let mut raw_headerless = Vec::new();
        for st in [&s1, &s2] {
            raw_headerless.extend_from_slice(&crate::yamaha::encode_bulk_dump(
                0,
                MODEL_DX,
                DX_COMMON_BASE_ADDR,
                &st.common_bytes,
            ));
            for op in 0..4u8 {
                raw_headerless.extend_from_slice(&crate::yamaha::encode_bulk_dump(
                    0,
                    MODEL_DX,
                    [0x31, op, 0x00],
                    &st.op_bytes[usize::from(op)],
                ));
            }
        }
        let voices = parse_dx_syx_voices(&raw_headerless);
        assert_eq!(voices.len(), 2);
        assert_eq!(voices[0].name, "Headerless");
        assert_eq!(voices[1].algorithm_1based(), 9);

        let desc = dev.descriptor();
        assert!(!desc.is_multitimbral);
        assert!(!desc.has_independent_efx_sync);

        // Atomic SwapOperators, RoleSafeSwitchAlgorithm, CopyEg, and SetParams + single Undo step
        let mut hist = midi_host_core::StateHistory::new();
        let mut compound = RefaceDxState::default();
        compound.set_param(RefaceDxParamId::OpLevel(0), 115);
        compound.set_param(RefaceDxParamId::OpLevel(1), 110);
        compound.set_param(RefaceDxParamId::OpEgRate(0, 1), 99);
        compound.set_param(RefaceDxParamId::OpEgLevel(0, 2), 42);

        let before_swap = compound.clone();
        hist.push_undo_checkpoint_forced(before_swap.clone());
        dev.apply_edit(
            &mut compound,
            RefaceDxCmd::SwapOperators { a: 0, b: 1 },
            &mut q,
        );
        assert_eq!(compound.param(RefaceDxParamId::OpLevel(0)), 110);
        assert_eq!(compound.param(RefaceDxParamId::OpLevel(1)), 115);
        assert_eq!(q.sysex_len(), 6); // 2x 3-frame Op Bulk Dumps
        q.clear();

        // Single undo restores pre-swap state
        let (_old, restored) = hist.undo(&compound).unwrap();
        assert_eq!(restored.param(RefaceDxParamId::OpLevel(0)), 115);
        assert_eq!(restored.param(RefaceDxParamId::OpLevel(1)), 110);
        compound = restored;

        // RoleSafeSwitchAlgorithm caps newly promoted carriers at 75 and emits bulk dump
        dev.apply_edit(
            &mut compound,
            RefaceDxCmd::RoleSafeSwitchAlgorithm {
                target_algo: 11,
                perm: [0, 1, 2, 3],
                promoted_carriers: vec![1, 2],
                carrier_cap: 75,
            },
            &mut q,
        );
        assert_eq!(compound.algorithm(), 11);
        assert_eq!(compound.param(RefaceDxParamId::OpLevel(1)), 75);
        assert_eq!(compound.param(RefaceDxParamId::OpLevel(0)), 115);
        assert_eq!(q.sysex_len(), 7);
        q.clear();

        // CopyEg copies R1..R4/L1..L4 cleanly
        dev.apply_edit(
            &mut compound,
            RefaceDxCmd::CopyEg {
                src: 0,
                targets: vec![2, 3],
            },
            &mut q,
        );
        assert_eq!(compound.param(RefaceDxParamId::OpEgRate(2, 1)), 99);
        assert_eq!(compound.param(RefaceDxParamId::OpEgLevel(3, 2)), 42);
        q.clear();

        // Atomic SetParams emits one Parameter Change per changed field and skips unchanged ones
        dev.apply_edit(
            &mut compound,
            RefaceDxCmd::SetParams(vec![
                (RefaceDxParamId::OpFreqCoarse(1), 5),
                (RefaceDxParamId::OpFreqFine(1), 25),
                (RefaceDxParamId::OpFreqCoarse(1), 5),
            ]),
            &mut q,
        );
        assert_eq!(q.sysex_len(), 2);
        assert_eq!(compound.param(RefaceDxParamId::OpFreqCoarse(1)), 5);
        assert_eq!(compound.param(RefaceDxParamId::OpFreqFine(1)), 25);
        q.clear();

        // Same-operator SwapOperators and CopyEg with self/duplicate target emit nothing extra
        dev.apply_edit(
            &mut compound,
            RefaceDxCmd::SwapOperators { a: 1, b: 1 },
            &mut q,
        );
        dev.apply_edit(
            &mut compound,
            RefaceDxCmd::CopyEg {
                src: 0,
                targets: vec![0, 2],
            },
            &mut q,
        );
        assert_eq!(q.sysex_len(), 0);
    }
}
