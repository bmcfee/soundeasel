//! Serializable Roland SC-88Pro synthesizer state model.

pub mod drum;
pub mod global;
pub mod mod_matrix;
pub mod part;
pub mod syx_capture;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::protocol::DEFAULT_DEVICE_ID;

pub use drum::{DrumNoteField, DrumNoteParams, RhythmMode};
pub use global::{ChorusState, DelayState, EfxState, EqState, ReverbState, SystemState};
pub use mod_matrix::{ModDest, ModSource, PartModMatrix};
pub use part::PartState;
pub use syx_capture::{SyxCaptureHandle, SyxCaptureSnapshot};

use part::default_true;

/// Complete Roland SC-88Pro state snapshot (16 parts on Port A, ready for future Port B).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sc88ProState {
    /// Roland SysEx Device ID (`0x10` default, range `0x00..=0x1F`).
    pub device_id: u8,
    /// Logical MIDI output port (`0` = Port A, `1` = Port B for future 32-part mode).
    pub port: u8,
    /// Currently focused 0-indexed part (`0..=15`) for context encoder banks.
    pub selected_part: u8,
    /// 16 multi-timbral parts.
    pub parts: [PartState; 16],
    /// Global System & Patch Name state (`40 00 00..06`, `40 01 00`).
    #[serde(default)]
    pub system: SystemState,
    /// Global Reverb state.
    #[serde(default)]
    pub reverb: ReverbState,
    /// Global Chorus state.
    #[serde(default)]
    pub chorus: ChorusState,
    /// Global Delay state.
    #[serde(default)]
    pub delay: DelayState,
    /// Global 2-band Equalizer state.
    #[serde(default)]
    pub eq: EqState,
    /// Insertion Effect (EFX) state.
    #[serde(default)]
    pub efx: EfxState,
    /// System Mode Set (`00 00 7F`: `false` = MODE-1 Single Module, `true` = MODE-2 Double Module).
    /// When active, Global 2-Band EQ and Global Delay are bypassed by SC-88Pro hardware.
    #[serde(default)]
    pub double_module_mode: bool,
    /// Accept incoming Roland GS `DT1` SysEx regardless of Device ID (`true` for `.syx` imports & plug-and-play RX).
    #[serde(default = "default_true")]
    pub omni_device_rx: bool,
    /// Sparse per-note Drum Setup overrides (`41 m1 rr .. 41 m9 rr`) for Map 1 (`[0]`) and Map 2 (`[1]`).
    #[serde(default)]
    pub drum_maps: [BTreeMap<u8, DrumNoteParams>; 2],
    /// Focused Drum Map index (`0` = Map 1, `1` = Map 2) for Drum Editor & context encoder bank.
    #[serde(default)]
    pub selected_drum_map: u8,
    /// Focused MIDI drum note (`0..=127`, default `36` = Kick) for Drum Editor & context encoder bank.
    #[serde(default = "default_selected_drum_note")]
    pub selected_drum_note: u8,
    /// Verbatim `.syx` raw capture handle for bulk dump archiving.
    #[serde(skip)]
    pub syx_capture: SyxCaptureHandle,
}

fn default_selected_drum_note() -> u8 {
    36
}

impl Default for Sc88ProState {
    fn default() -> Self {
        Self {
            device_id: DEFAULT_DEVICE_ID,
            port: 0,
            selected_part: 0,
            parts: std::array::from_fn(|i| PartState::default_for_part(i as u8)),
            system: SystemState::default(),
            reverb: ReverbState::default(),
            chorus: ChorusState::default(),
            delay: DelayState::default(),
            eq: EqState::default(),
            efx: EfxState::default(),
            double_module_mode: false,
            omni_device_rx: true,
            drum_maps: [BTreeMap::new(), BTreeMap::new()],
            selected_drum_map: 0,
            selected_drum_note: 36,
            syx_capture: SyxCaptureHandle::default(),
        }
    }
}
