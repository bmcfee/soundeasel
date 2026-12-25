//! Serializable Roland SC-88Pro synthesizer state model.

pub mod drum;
pub mod global;
pub mod mod_matrix;
pub mod part;
pub mod syx_capture;
pub mod user_memory;

use serde::{Deserialize, Serialize};

use crate::protocol::{SystemMode, DEFAULT_DEVICE_ID};

pub use drum::{DrumMap, DrumNoteField, DrumNoteParams, RhythmMode};
pub use global::{ChorusState, DelayState, EfxState, EqState, ReverbState, SystemState};
pub use mod_matrix::{ModDest, ModSource, PartModMatrix};
pub use part::{PartRxFilters, PartState, RxSwitch};
pub use syx_capture::{SyxCaptureHandle, SyxCaptureSnapshot};
pub use user_memory::{
    source_byte_to_tone_map, tone_map_to_source_byte, user_instrument_key, UserDrumSetSlot,
    UserEfxSlot, UserInstrumentSlot, UserMemoryState, UserPatchSlot,
};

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
    /// 16 multi-timbral parts in Group A (Parts A01–A16, default Port A).
    pub parts: [PartState; 16],
    /// 16 multi-timbral parts in Group B (Parts B01–B16, SC-88Pro 32-part engine / Port B).
    #[serde(default = "default_parts_b")]
    pub parts_b: [PartState; 16],
    /// Active UI group toggle (`false` = Parts 1–16 Group A, `true` = Parts 17–32 Group B).
    #[serde(default)]
    pub editing_group_b: bool,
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
    pub drum_maps: [DrumMap; 2],
    /// Focused Drum Map index (`0` = Map 1, `1` = Map 2) for Drum Editor & context encoder bank.
    #[serde(default)]
    pub selected_drum_map: u8,
    /// Focused MIDI drum note (`0..=127`, default `36` = Kick) for Drum Editor & context encoder bank.
    #[serde(default = "default_selected_drum_note")]
    pub selected_drum_note: u8,
    /// Onboard User Memory banks (256 User Instruments, 2 User Drum Sets, 64 User EFX, 16 User Patches).
    #[serde(default)]
    pub user_memory: UserMemoryState,
    /// Draft / last sent 32-char ASCII display message (`Model ID 0x45`, `10 00 00`).
    #[serde(default)]
    pub lcd_text: String,
    /// 16x16 Frame Draw LCD pixel bitmap (`Model ID 0x45`, `10 01 00`, row-major LSB=col 0).
    #[serde(default)]
    pub lcd_bitmap: [u16; 16],
    /// When enabled, automatically transmits recalled Scene / selected EFX names to hardware LCD (`0x45`).
    #[serde(default)]
    pub lcd_sync_scene_efx: bool,
    /// Verbatim `.syx` raw capture handle for bulk dump archiving.
    #[serde(skip)]
    pub syx_capture: SyxCaptureHandle,
}

fn default_selected_drum_note() -> u8 {
    36
}

fn default_parts_b() -> [PartState; 16] {
    std::array::from_fn(|i| PartState::default_for_part(i as u8))
}

impl Sc88ProState {
    /// Returns the active [`SystemMode`] (`Mode1Single` vs `Mode2Double`).
    #[inline]
    pub const fn system_mode(&self) -> SystemMode {
        if self.double_module_mode {
            SystemMode::Mode2Double
        } else {
            SystemMode::Mode1Single
        }
    }

    /// Sets [`SystemMode`] (`00 00 7F`).
    #[inline]
    pub fn set_system_mode(&mut self, mode: SystemMode) {
        self.double_module_mode = matches!(mode, SystemMode::Mode2Double);
    }
}

impl Default for Sc88ProState {
    fn default() -> Self {
        Self {
            device_id: DEFAULT_DEVICE_ID,
            port: 0,
            selected_part: 0,
            parts: std::array::from_fn(|i| PartState::default_for_part(i as u8)),
            parts_b: default_parts_b(),
            editing_group_b: false,
            system: SystemState::default(),
            reverb: ReverbState::default(),
            chorus: ChorusState::default(),
            delay: DelayState::default(),
            eq: EqState::default(),
            efx: EfxState::default(),
            double_module_mode: false,
            omni_device_rx: true,
            drum_maps: [DrumMap::new(), DrumMap::new()],
            selected_drum_map: 0,
            selected_drum_note: 36,
            user_memory: UserMemoryState::default(),
            lcd_text: String::new(),
            lcd_bitmap: [0u16; 16],
            lcd_sync_scene_efx: false,
            syx_capture: SyxCaptureHandle::default(),
        }
    }
}
