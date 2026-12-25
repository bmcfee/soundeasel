//! Multi-kit Rhythm Mode and sparse per-note GS Drum Setup state (`41 m1..m9 rr`).

use std::collections::BTreeMap;

use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::data::catalog;

/// Per-part GS Rhythm Part mode (`40 1x 15` `USE FOR RHYTHM PART`).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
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

/// Fixed-size, zero-allocation per-map storage for GS Drum Setup note overrides (`0..=127`).
///
/// Serializes sparsely as a `{ "36": { ... } }` map identical to `BTreeMap<u8, DrumNoteParams>`
/// for strict backward compatibility with `state_v1..s4.json`, while guaranteeing zero heap
/// allocations on real-time audio parameter updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrumMap {
    notes: [DrumNoteParams; 128],
}

impl Default for DrumMap {
    fn default() -> Self {
        Self {
            notes: std::array::from_fn(|_| DrumNoteParams::default()),
        }
    }
}

impl DrumMap {
    /// Creates an empty drum override map with zero overrides.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads sparse overrides for `note`, returning `None` if unmodified or out of range.
    #[inline]
    pub fn get(&self, note: &u8) -> Option<&DrumNoteParams> {
        let idx = usize::from(*note);
        self.notes.get(idx).filter(|p| !p.is_empty())
    }

    /// Returns a mutable reference to `note`'s slot (`note & 0x7F`) with zero heap allocation.
    #[inline]
    pub fn get_mut_or_default(&mut self, note: u8) -> &mut DrumNoteParams {
        &mut self.notes[usize::from(note & 0x7F)]
    }

    /// Returns `true` if `note` has at least one overridden Drum Setup parameter.
    #[inline]
    pub fn contains_key(&self, note: &u8) -> bool {
        self.get(note).is_some()
    }

    /// Clears overrides for `note`, returning the previous overrides if non-empty.
    pub fn remove(&mut self, note: &u8) -> Option<DrumNoteParams> {
        let idx = usize::from(*note);
        if idx >= 128 {
            return None;
        }
        let prev = std::mem::take(&mut self.notes[idx]);
        if prev.is_empty() {
            None
        } else {
            Some(prev)
        }
    }

    /// Clears all per-note overrides in this map.
    pub fn clear(&mut self) {
        for slot in &mut self.notes {
            *slot = DrumNoteParams::default();
        }
    }

    /// Returns `true` if no notes in this map have overrides.
    pub fn is_empty(&self) -> bool {
        self.notes.iter().all(DrumNoteParams::is_empty)
    }

    /// Number of drum notes with at least one overridden parameter.
    pub fn len(&self) -> usize {
        self.notes.iter().filter(|p| !p.is_empty()).count()
    }

    /// Iterates over all overridden `(note, params)` pairs in ascending MIDI note order.
    pub fn iter(&self) -> impl Iterator<Item = (u8, &DrumNoteParams)> {
        self.notes
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.is_empty())
            .map(|(idx, p)| (idx as u8, p))
    }

    /// Sanitizes every note's overrides to valid 7-bit hardware bounds.
    pub fn sanitize(&mut self) {
        for params in &mut self.notes {
            if !params.is_empty() {
                params.sanitize();
            }
        }
    }
}

impl Serialize for DrumMap {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (note, params) in self.iter() {
            map.serialize_entry(&note, params)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for DrumMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let sparse = BTreeMap::<u8, DrumNoteParams>::deserialize(deserializer)?;
        let mut out = Self::default();
        for (note, mut params) in sparse {
            if note < 128 {
                params.sanitize();
                if !params.is_empty() {
                    out.notes[usize::from(note)] = params;
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drum_map_sparse_ops_sanitize_and_serde_roundtrip() {
        let mut dm = DrumMap::new();
        assert!(dm.is_empty());
        assert_eq!(dm.len(), 0);
        assert!(dm.get(&36).is_none());
        assert!(!dm.contains_key(&36));

        dm.get_mut_or_default(36)
            .set(DrumNoteField::PitchCoarse, 200); // clamped to 127
        dm.get_mut_or_default(36).set(DrumNoteField::Pan, 0);
        assert_eq!(dm.len(), 1);
        assert!(dm.contains_key(&36));
        assert_eq!(dm.get(&36).unwrap().override_count(), 2);
        assert_eq!(
            dm.get(&36).unwrap().get(DrumNoteField::PitchCoarse),
            Some(127)
        );

        let json = serde_json::to_string(&dm).unwrap();
        assert!(
            json.starts_with("{\"36\":"),
            "expected transparent sparse map, got {json}"
        );
        let back: DrumMap = serde_json::from_str(&json).unwrap();
        assert_eq!(back, dm);

        dm.get_mut_or_default(36).clear(DrumNoteField::PitchCoarse);
        assert_eq!(dm.get(&36).unwrap().override_count(), 1);
        assert!(dm.remove(&36).is_some());
        assert!(dm.remove(&36).is_none());
        assert!(dm.is_empty());

        dm.get_mut_or_default(42).set(DrumNoteField::Level, 100);
        dm.clear();
        assert!(dm.is_empty());
    }
}
