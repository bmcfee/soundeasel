//! Sparse onboard SC-88Pro User Memory model:
//! - 256 User Instruments (Bank 64/65 × PC 0..=127, GS block `20 bX pp`)
//! - 2 User Drum Sets (Drum #65/#66, GS block `21 dX rr`)
//! - 64 User Effects (EFX type `40 00..3F`, GS block `22 xx pp`)
//! - 16 User Patches (`U01..=U16`, GS block `23..27 pp`)

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::data::ToneMap;

use super::{ChorusState, DelayState, DrumMap, EfxState, EqState, ReverbState, SystemState};

/// Computes the canonical `0..=255` key for User Instrument `(bank_idx: 0..=1, program: 0..=127)`.
#[inline]
pub const fn user_instrument_key(bank_idx: u8, program: u8) -> u16 {
    (((bank_idx & 0x01) as u16) << 7) | ((program & 0x7F) as u16)
}

/// Converts a [`ToneMap`] to the SC-88Pro User Memory source map byte (`1..=3`).
#[inline]
pub const fn tone_map_to_source_byte(map: ToneMap) -> u8 {
    map.bank_lsb()
}

/// Decodes a User Memory source map byte (`1..=3`) into a [`ToneMap`].
#[inline]
pub const fn source_byte_to_tone_map(byte: u8) -> ToneMap {
    match byte {
        1 => ToneMap::Sc55,
        2 => ToneMap::Sc88,
        _ => ToneMap::Sc88Pro,
    }
}

/// One authored User Instrument (`20 b0..bA pp`, Variation `64` or `65`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInstrumentSlot {
    #[serde(default)]
    pub source_map: ToneMap,
    #[serde(default)]
    pub source_bank_msb: u8,
    #[serde(default)]
    pub source_program: u8,
    #[serde(default = "default_64")]
    pub vib_rate: u8,
    #[serde(default = "default_64")]
    pub vib_depth: u8,
    #[serde(default = "default_64")]
    pub cutoff: u8,
    #[serde(default = "default_64")]
    pub resonance: u8,
    #[serde(default = "default_64")]
    pub attack: u8,
    #[serde(default = "default_64")]
    pub decay: u8,
    #[serde(default = "default_64")]
    pub release: u8,
    #[serde(default = "default_64")]
    pub vib_delay: u8,
}

fn default_64() -> u8 {
    64
}

impl Default for UserInstrumentSlot {
    fn default() -> Self {
        Self {
            source_map: ToneMap::Sc88Pro,
            source_bank_msb: 0,
            source_program: 0,
            vib_rate: 64,
            vib_depth: 64,
            cutoff: 64,
            resonance: 64,
            attack: 64,
            decay: 64,
            release: 64,
            vib_delay: 64,
        }
    }
}

impl UserInstrumentSlot {
    pub fn sanitize(&mut self) {
        self.source_bank_msb &= 0x7F;
        self.source_program &= 0x7F;
        self.vib_rate &= 0x7F;
        self.vib_depth &= 0x7F;
        self.cutoff &= 0x7F;
        self.resonance &= 0x7F;
        self.attack &= 0x7F;
        self.decay &= 0x7F;
        self.release &= 0x7F;
        self.vib_delay &= 0x7F;
    }
}

/// One authored User Drum Set (`21 dX rr`, Program #65 = slot `0`, #66 = slot `1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserDrumSetSlot {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub notes: DrumMap,
    #[serde(default)]
    pub source_map: ToneMap,
    #[serde(default)]
    pub source_program: u8,
}

impl Default for UserDrumSetSlot {
    fn default() -> Self {
        Self {
            name: "USER DRUM".to_string(),
            notes: DrumMap::new(),
            source_map: ToneMap::Sc88Pro,
            source_program: 0,
        }
    }
}

impl UserDrumSetSlot {
    pub fn sanitize(&mut self) {
        self.name = sanitize_ascii_len(&self.name, 12);
        self.notes.sanitize();
        self.source_program &= 0x7F;
    }
}

/// One authored User Effect (`22 xx pp`, `pp = 0..=63` -> EFX `40 pp`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserEfxSlot {
    #[serde(default)]
    pub source_type_msb: u8,
    #[serde(default)]
    pub source_type_lsb: u8,
    #[serde(default)]
    pub params: [u8; 20],
}

impl UserEfxSlot {
    pub fn from_efx_state(efx: &EfxState) -> Self {
        Self {
            source_type_msb: efx.type_msb & 0x7F,
            source_type_lsb: efx.type_lsb & 0x7F,
            params: efx.params.map(|v| v & 0x7F),
        }
    }

    pub fn sanitize(&mut self) {
        self.source_type_msb &= 0x7F;
        self.source_type_lsb &= 0x7F;
        for v in &mut self.params {
            *v &= 0x7F;
        }
    }
}

/// One authored User Patch (`23..27 pp`, `U01..=U16`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPatchSlot {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub system: SystemState,
    #[serde(default)]
    pub reverb: ReverbState,
    #[serde(default)]
    pub chorus: ChorusState,
    #[serde(default)]
    pub delay: DelayState,
    #[serde(default)]
    pub eq: EqState,
    #[serde(default)]
    pub efx: EfxState,
}

impl UserPatchSlot {
    pub fn sanitize(&mut self) {
        self.name = sanitize_ascii_len(&self.name, 16);
    }
}

/// Sanitizes an ASCII string to `0x20..=0x7F` truncated to at most `max_len` bytes.
pub(crate) fn sanitize_ascii_len(s: &str, max_len: usize) -> String {
    let mut out = String::new();
    for ch in s.chars().take(max_len) {
        if ch.is_ascii() && (0x20..=0x7F).contains(&(ch as u8)) {
            out.push(ch);
        } else {
            out.push(' ');
        }
    }
    out
}

/// Complete sparse SC-88Pro onboard User Memory bank (`20/21/22/23 xx xx`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserMemoryState {
    #[serde(default)]
    pub instruments: BTreeMap<u16, UserInstrumentSlot>,
    #[serde(default)]
    pub drum_sets: [Option<UserDrumSetSlot>; 2],
    #[serde(default)]
    pub efx: BTreeMap<u8, UserEfxSlot>,
    #[serde(default)]
    pub patches: BTreeMap<u8, UserPatchSlot>,
}

impl UserMemoryState {
    pub fn sanitize(&mut self) {
        for slot in self.instruments.values_mut() {
            slot.sanitize();
        }
        for drum in self.drum_sets.iter_mut().flatten() {
            drum.sanitize();
        }
        for efx in self.efx.values_mut() {
            efx.sanitize();
        }
        for patch in self.patches.values_mut() {
            patch.sanitize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_memory_sanitize_and_map_helpers() {
        assert_eq!(user_instrument_key(0, 5), 5);
        assert_eq!(user_instrument_key(1, 5), 133);
        for (b, m) in [
            (1, ToneMap::Sc55),
            (2, ToneMap::Sc88),
            (3, ToneMap::Sc88Pro),
        ] {
            assert_eq!(source_byte_to_tone_map(b), m);
            assert_eq!(tone_map_to_source_byte(m), b);
        }

        let mut um = UserMemoryState::default();
        um.instruments.insert(
            0,
            UserInstrumentSlot {
                source_bank_msb: 0xFF,
                cutoff: 0x85,
                ..Default::default()
            },
        );
        um.drum_sets[0] = Some(UserDrumSetSlot {
            name: "éTooLongDrumName!".to_string(),
            source_program: 0x99,
            ..Default::default()
        });
        um.efx.insert(
            0,
            UserEfxSlot {
                source_type_msb: 0x81,
                source_type_lsb: 0x82,
                params: [0xFF; 20],
            },
        );
        um.patches.insert(
            0,
            UserPatchSlot {
                name: "12345678901234567890".to_string(),
                ..Default::default()
            },
        );

        um.sanitize();
        assert_eq!(um.instruments[&0].source_bank_msb, 0x7F);
        assert_eq!(um.instruments[&0].cutoff, 0x05);
        let ds = um.drum_sets[0].as_ref().unwrap();
        assert_eq!(ds.name.len(), 12);
        assert!(ds.name.starts_with(' '));
        assert_eq!(ds.source_program, 0x19);
        assert_eq!(um.efx[&0].source_type_msb, 0x01);
        assert!(um.efx[&0].params.iter().all(|&p| p <= 0x7F));
        assert_eq!(um.patches[&0].name.len(), 16);
    }
}
