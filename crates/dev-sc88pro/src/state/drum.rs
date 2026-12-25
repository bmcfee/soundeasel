//! Multi-kit Rhythm Mode and sparse per-note GS Drum Setup state (`41 m1..m9 rr`).

use serde::{Deserialize, Serialize};

use crate::data::catalog;

/// Per-part GS Rhythm Part mode (`40 1x 15` `USE FOR RHYTHM PART`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum RhythmMode {
    #[default]
    Normal = 0,
    DrumMap1 = 1,
    DrumMap2 = 2,
}

impl RhythmMode {
    pub const ALL: [Self; 3] = [Self::Normal, Self::DrumMap1, Self::DrumMap2];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::DrumMap1,
            2 => Self::DrumMap2,
            _ => Self::Normal,
        }
    }

    /// Returns `Some(0)` for `DrumMap1`, `Some(1)` for `DrumMap2`, or `None` for `Normal`.
    #[inline]
    pub const fn drum_map_index(self) -> Option<u8> {
        match self {
            Self::Normal => None,
            Self::DrumMap1 => Some(0),
            Self::DrumMap2 => Some(1),
        }
    }

    #[inline]
    pub const fn is_drum(self) -> bool {
        !matches!(self, Self::Normal)
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::DrumMap1 => "Drum 1",
            Self::DrumMap2 => "Drum 2",
        }
    }
}

/// Per-note GS Drum Setup parameter field (`41 m1 rr .. 41 m9 rr`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum DrumNoteField {
    PitchCoarse = 1,
    Level = 2,
    AssignGroup = 3,
    Pan = 4,
    ReverbSend = 5,
    ChorusSend = 6,
    RxNoteOff = 7,
    RxNoteOn = 8,
    DelaySend = 9,
}

impl DrumNoteField {
    /// All 9 Drum Setup fields in hardware address order (`41 m1 rr .. 41 m9 rr`).
    pub const ALL: [Self; 9] = [
        Self::PitchCoarse,
        Self::Level,
        Self::AssignGroup,
        Self::Pan,
        Self::ReverbSend,
        Self::ChorusSend,
        Self::RxNoteOff,
        Self::RxNoteOn,
        Self::DelaySend,
    ];

    /// Low address nibble `1..=9` in `41 m<nibble> rr`.
    #[inline]
    pub const fn addr_nibble(self) -> u8 {
        self as u8
    }

    /// Decodes low address nibble `1..=9` of `41 m<nibble> rr`.
    #[inline]
    pub const fn from_addr_nibble(nibble: u8) -> Option<Self> {
        match nibble {
            1 => Some(Self::PitchCoarse),
            2 => Some(Self::Level),
            3 => Some(Self::AssignGroup),
            4 => Some(Self::Pan),
            5 => Some(Self::ReverbSend),
            6 => Some(Self::ChorusSend),
            7 => Some(Self::RxNoteOff),
            8 => Some(Self::RxNoteOn),
            9 => Some(Self::DelaySend),
            _ => None,
        }
    }

    /// Valid `(min, max)` 7-bit hardware range for this Drum Setup field.
    #[inline]
    pub const fn bounds(self) -> (u8, u8) {
        match self {
            Self::RxNoteOff | Self::RxNoteOn => (0, 1),
            _ => (0, 127),
        }
    }

    /// Baseline GS Standard 1 default for note `note` (`0..=127`) when no override is stored.
    pub fn default_raw(self, note: u8) -> u8 {
        let n = note & 0x7F;
        match self {
            Self::PitchCoarse => n,
            Self::Level => 127,
            Self::AssignGroup => catalog()
                .find_drum_note(n)
                .and_then(|e| e.exc_group)
                .unwrap_or(0),
            Self::Pan => 64,
            Self::ReverbSend => 64,
            Self::ChorusSend => 0,
            Self::RxNoteOff => 0,
            Self::RxNoteOn => 1,
            Self::DelaySend => 0,
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::PitchCoarse => "Pitch",
            Self::Level => "Level",
            Self::AssignGroup => "Excl Grp",
            Self::Pan => "Pan",
            Self::ReverbSend => "Rev",
            Self::ChorusSend => "Cho",
            Self::RxNoteOff => "Gate",
            Self::RxNoteOn => "On",
            Self::DelaySend => "Del",
        }
    }
}

/// Sparse per-note GS Drum Setup overrides (`41 m1 rr .. 41 m9 rr`).
///
/// Untouched fields remain `None` so `sync_hardware` and `diff_states` emit zero
/// SysEx packets for unmodified drum instruments.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrumNoteParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch_coarse: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assign_group: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverb_send: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chorus_send: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_note_off: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_note_on: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_send: Option<u8>,
}

impl DrumNoteParams {
    /// Reads the stored override for `field`, or `None` if unmodified.
    pub const fn get(&self, field: DrumNoteField) -> Option<u8> {
        match field {
            DrumNoteField::PitchCoarse => self.pitch_coarse,
            DrumNoteField::Level => self.level,
            DrumNoteField::AssignGroup => self.assign_group,
            DrumNoteField::Pan => self.pan,
            DrumNoteField::ReverbSend => self.reverb_send,
            DrumNoteField::ChorusSend => self.chorus_send,
            DrumNoteField::RxNoteOff => self.rx_note_off,
            DrumNoteField::RxNoteOn => self.rx_note_on,
            DrumNoteField::DelaySend => self.delay_send,
        }
    }

    /// Sets a clamped override for `field`.
    pub fn set(&mut self, field: DrumNoteField, value: u8) {
        let (min_v, max_v) = field.bounds();
        let clamped = value.clamp(min_v, max_v);
        match field {
            DrumNoteField::PitchCoarse => self.pitch_coarse = Some(clamped),
            DrumNoteField::Level => self.level = Some(clamped),
            DrumNoteField::AssignGroup => self.assign_group = Some(clamped),
            DrumNoteField::Pan => self.pan = Some(clamped),
            DrumNoteField::ReverbSend => self.reverb_send = Some(clamped),
            DrumNoteField::ChorusSend => self.chorus_send = Some(clamped),
            DrumNoteField::RxNoteOff => self.rx_note_off = Some(clamped),
            DrumNoteField::RxNoteOn => self.rx_note_on = Some(clamped),
            DrumNoteField::DelaySend => self.delay_send = Some(clamped),
        }
    }

    /// Clears the override for `field`.
    pub fn clear(&mut self, field: DrumNoteField) {
        match field {
            DrumNoteField::PitchCoarse => self.pitch_coarse = None,
            DrumNoteField::Level => self.level = None,
            DrumNoteField::AssignGroup => self.assign_group = None,
            DrumNoteField::Pan => self.pan = None,
            DrumNoteField::ReverbSend => self.reverb_send = None,
            DrumNoteField::ChorusSend => self.chorus_send = None,
            DrumNoteField::RxNoteOff => self.rx_note_off = None,
            DrumNoteField::RxNoteOn => self.rx_note_on = None,
            DrumNoteField::DelaySend => self.delay_send = None,
        }
    }

    /// Returns `true` when no fields are overridden.
    pub fn is_empty(&self) -> bool {
        DrumNoteField::ALL.iter().all(|&f| self.get(f).is_none())
    }

    /// Number of overridden fields in this note entry.
    pub fn override_count(&self) -> usize {
        DrumNoteField::ALL
            .iter()
            .filter(|&&f| self.get(f).is_some())
            .count()
    }

    /// Clamps any present overrides to valid 7-bit hardware bounds.
    pub fn sanitize(&mut self) {
        for &field in &DrumNoteField::ALL {
            if let Some(v) = self.get(field) {
                self.set(field, v);
            }
        }
    }
}
