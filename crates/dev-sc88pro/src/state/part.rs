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

fn default_max_127() -> u8 {
    127
}

fn default_tone_map0() -> u8 {
    3
}

/// Per-part Roland GS MIDI receive filter switch (`40 1x 03..12`, `40 1x 23..24`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum RxSwitch {
    PitchBend = 0x03,
    ChPressure = 0x04,
    ProgramChange = 0x05,
    ControlChange = 0x06,
    PolyPressure = 0x07,
    NoteMessage = 0x08,
    Rpn = 0x09,
    Nrpn = 0x0A,
    Modulation = 0x0B,
    Volume = 0x0C,
    Panpot = 0x0D,
    Expression = 0x0E,
    Hold1 = 0x0F,
    Portamento = 0x10,
    Sostenuto = 0x11,
    Soft = 0x12,
    BankSelect = 0x23,
    BankSelectLsb = 0x24,
}

impl RxSwitch {
    /// All 18 per-part Rx filter switches in hardware address order.
    pub const ALL: [Self; 18] = [
        Self::PitchBend,
        Self::ChPressure,
        Self::ProgramChange,
        Self::ControlChange,
        Self::PolyPressure,
        Self::NoteMessage,
        Self::Rpn,
        Self::Nrpn,
        Self::Modulation,
        Self::Volume,
        Self::Panpot,
        Self::Expression,
        Self::Hold1,
        Self::Portamento,
        Self::Sostenuto,
        Self::Soft,
        Self::BankSelect,
        Self::BankSelectLsb,
    ];

    /// Low address byte inside `40 1x <lsb>`.
    #[inline]
    pub const fn addr_lsb(self) -> u8 {
        self as u8
    }

    /// Inverse lookup from low address byte inside `40 1x <lsb>`.
    #[inline]
    pub const fn from_addr_lsb(lsb: u8) -> Option<Self> {
        match lsb {
            0x03 => Some(Self::PitchBend),
            0x04 => Some(Self::ChPressure),
            0x05 => Some(Self::ProgramChange),
            0x06 => Some(Self::ControlChange),
            0x07 => Some(Self::PolyPressure),
            0x08 => Some(Self::NoteMessage),
            0x09 => Some(Self::Rpn),
            0x0A => Some(Self::Nrpn),
            0x0B => Some(Self::Modulation),
            0x0C => Some(Self::Volume),
            0x0D => Some(Self::Panpot),
            0x0E => Some(Self::Expression),
            0x0F => Some(Self::Hold1),
            0x10 => Some(Self::Portamento),
            0x11 => Some(Self::Sostenuto),
            0x12 => Some(Self::Soft),
            0x23 => Some(Self::BankSelect),
            0x24 => Some(Self::BankSelectLsb),
            _ => None,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PitchBend => "Rx Pitch Bend",
            Self::ChPressure => "Rx Ch Pressure (CAf)",
            Self::ProgramChange => "Rx Program Change",
            Self::ControlChange => "Rx Control Change",
            Self::PolyPressure => "Rx Poly Pressure (PAf)",
            Self::NoteMessage => "Rx Note Message",
            Self::Rpn => "Rx RPN",
            Self::Nrpn => "Rx NRPN",
            Self::Modulation => "Rx Modulation",
            Self::Volume => "Rx Volume",
            Self::Panpot => "Rx Panpot",
            Self::Expression => "Rx Expression",
            Self::Hold1 => "Rx Hold 1",
            Self::Portamento => "Rx Portamento",
            Self::Sostenuto => "Rx Sostenuto",
            Self::Soft => "Rx Soft",
            Self::BankSelect => "Rx Bank Select MSB",
            Self::BankSelectLsb => "Rx Bank Select LSB",
        }
    }

    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::PitchBend => "PB",
            Self::ChPressure => "CAf",
            Self::ProgramChange => "PC",
            Self::ControlChange => "CC",
            Self::PolyPressure => "PAf",
            Self::NoteMessage => "Note",
            Self::Rpn => "RPN",
            Self::Nrpn => "NRPN",
            Self::Modulation => "Mod",
            Self::Volume => "Vol",
            Self::Panpot => "Pan",
            Self::Expression => "Expr",
            Self::Hold1 => "Hold",
            Self::Portamento => "Prt",
            Self::Sostenuto => "Sos",
            Self::Soft => "Soft",
            Self::BankSelect => "BnkM",
            Self::BankSelectLsb => "BnkL",
        }
    }
}

/// All 18 per-part MIDI receive switches (`40 1x 03..12`, `40 1x 23..24`), defaulting to ON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartRxFilters {
    #[serde(default = "default_true")]
    pub pitch_bend: bool,
    #[serde(default = "default_true")]
    pub ch_pressure: bool,
    #[serde(default = "default_true")]
    pub program_change: bool,
    #[serde(default = "default_true")]
    pub control_change: bool,
    #[serde(default = "default_true")]
    pub poly_pressure: bool,
    #[serde(default = "default_true")]
    pub note_message: bool,
    #[serde(default = "default_true")]
    pub rpn: bool,
    #[serde(default = "default_true")]
    pub nrpn: bool,
    #[serde(default = "default_true")]
    pub modulation: bool,
    #[serde(default = "default_true")]
    pub volume: bool,
    #[serde(default = "default_true")]
    pub panpot: bool,
    #[serde(default = "default_true")]
    pub expression: bool,
    #[serde(default = "default_true")]
    pub hold1: bool,
    #[serde(default = "default_true")]
    pub portamento: bool,
    #[serde(default = "default_true")]
    pub sostenuto: bool,
    #[serde(default = "default_true")]
    pub soft: bool,
    #[serde(default = "default_true")]
    pub bank_select: bool,
    #[serde(default = "default_true")]
    pub bank_select_lsb: bool,
}

impl Default for PartRxFilters {
    fn default() -> Self {
        Self::all_on()
    }
}

impl PartRxFilters {
    /// Factory GS Reset state: all 18 Rx switches enabled.
    pub const fn all_on() -> Self {
        Self {
            pitch_bend: true,
            ch_pressure: true,
            program_change: true,
            control_change: true,
            poly_pressure: true,
            note_message: true,
            rpn: true,
            nrpn: true,
            modulation: true,
            volume: true,
            panpot: true,
            expression: true,
            hold1: true,
            portamento: true,
            sostenuto: true,
            soft: true,
            bank_select: true,
            bank_select_lsb: true,
        }
    }

    /// Re-voicing preset for legacy MIDI files: blocks Program Change, Bank Select
    /// MSB/LSB, Volume, and Panpot while keeping expressive MIDI performance active.
    pub const fn lock_mixer_and_tones() -> Self {
        let mut s = Self::all_on();
        s.program_change = false;
        s.bank_select = false;
        s.bank_select_lsb = false;
        s.volume = false;
        s.panpot = false;
        s
    }

    #[inline]
    pub const fn get(&self, sw: RxSwitch) -> bool {
        match sw {
            RxSwitch::PitchBend => self.pitch_bend,
            RxSwitch::ChPressure => self.ch_pressure,
            RxSwitch::ProgramChange => self.program_change,
            RxSwitch::ControlChange => self.control_change,
            RxSwitch::PolyPressure => self.poly_pressure,
            RxSwitch::NoteMessage => self.note_message,
            RxSwitch::Rpn => self.rpn,
            RxSwitch::Nrpn => self.nrpn,
            RxSwitch::Modulation => self.modulation,
            RxSwitch::Volume => self.volume,
            RxSwitch::Panpot => self.panpot,
            RxSwitch::Expression => self.expression,
            RxSwitch::Hold1 => self.hold1,
            RxSwitch::Portamento => self.portamento,
            RxSwitch::Sostenuto => self.sostenuto,
            RxSwitch::Soft => self.soft,
            RxSwitch::BankSelect => self.bank_select,
            RxSwitch::BankSelectLsb => self.bank_select_lsb,
        }
    }

    #[inline]
    pub fn set(&mut self, sw: RxSwitch, on: bool) {
        match sw {
            RxSwitch::PitchBend => self.pitch_bend = on,
            RxSwitch::ChPressure => self.ch_pressure = on,
            RxSwitch::ProgramChange => self.program_change = on,
            RxSwitch::ControlChange => self.control_change = on,
            RxSwitch::PolyPressure => self.poly_pressure = on,
            RxSwitch::NoteMessage => self.note_message = on,
            RxSwitch::Rpn => self.rpn = on,
            RxSwitch::Nrpn => self.nrpn = on,
            RxSwitch::Modulation => self.modulation = on,
            RxSwitch::Volume => self.volume = on,
            RxSwitch::Panpot => self.panpot = on,
            RxSwitch::Expression => self.expression = on,
            RxSwitch::Hold1 => self.hold1 = on,
            RxSwitch::Portamento => self.portamento = on,
            RxSwitch::Sostenuto => self.sostenuto = on,
            RxSwitch::Soft => self.soft = on,
            RxSwitch::BankSelect => self.bank_select = on,
            RxSwitch::BankSelectLsb => self.bank_select_lsb = on,
        }
    }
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
    /// Poly/Mono receive mode (`40 1x 13`: `false` = Mono, `true` = Poly, default `true`).
    #[serde(default = "default_true")]
    pub poly_mode: bool,
    /// Pitch Offset Fine (`40 1x 17..18`, `-120..=+120` tenths of Hz -> `-12.0..=+12.0 Hz`, default `0`).
    #[serde(default)]
    pub pitch_offset_fine_tenths: i16,
    /// Velocity Sense Depth (`40 1x 1A`, `0..=127`, default `64`).
    #[serde(default = "default_center_64")]
    pub vel_sense_depth: u8,
    /// Velocity Sense Offset (`40 1x 1B`, `0..=127`, default `64`).
    #[serde(default = "default_center_64")]
    pub vel_sense_offset: u8,
    /// Keyboard Range Low (`40 1x 1D`, `0..=127` C-1..G9, default `0`).
    #[serde(default)]
    pub key_range_low: u8,
    /// Keyboard Range High (`40 1x 1E`, `0..=127` C-1..G9, default `127`).
    #[serde(default = "default_max_127")]
    pub key_range_high: u8,
    /// Tone Map-0 Number (`40 4x 01`: `1` = SC-55, `2` = SC-88, `3` = SC-88Pro Native, default `3`).
    #[serde(default = "default_tone_map0")]
    pub tone_map0_number: u8,
    /// Per-part MIDI Receive Switches (`40 1x 03..12`, `40 1x 23..24`).
    #[serde(default)]
    pub rx_filters: PartRxFilters,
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
            poly_mode: true,
            pitch_offset_fine_tenths: 0,
            vel_sense_depth: 64,
            vel_sense_offset: 64,
            key_range_low: 0,
            key_range_high: 127,
            tone_map0_number: 3,
            rx_filters: PartRxFilters::all_on(),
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
