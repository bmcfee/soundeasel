//! Core [`SynthDevice`] trait implemented by every hardware synthesizer driver.

use std::fmt::Debug;
use std::hash::Hash;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::{OutboundQueue, DEFAULT_SYSEX_COOLDOWN_MS};

/// Hardware synthesizer driver contract decoupled from GUI and MIDI I/O.
pub trait SynthDevice: Send + Sync + 'static {
    /// Complete serializable snapshot of the hardware synthesizer state.
    type State: Default + Clone + Serialize + DeserializeOwned + Send + 'static;

    /// Typed identifier for an automatable / MIDI-learnable parameter.
    type ParamId: Clone + Eq + Hash + Debug + Serialize + DeserializeOwned + Send + Sync + 'static;

    /// High-level state-editing command emitted by UI controls or automation.
    type EditCmd: Clone + Debug + Send + 'static;

    /// Human-readable device name (e.g. `"Roland SC-88Pro"`).
    fn name(&self) -> &'static str;

    /// Reverse-DNS CLAP plugin identifier (e.g. `"com.hw-synth-ctrl.sc88pro"`).
    fn clap_id(&self) -> &'static str;

    /// Vendor string reported to plugin hosts and UI metadata.
    fn vendor(&self) -> &'static str;

    /// Default SysEx pacing cooldown in milliseconds for this device.
    fn default_sysex_cooldown_ms(&self) -> u32 {
        DEFAULT_SYSEX_COOLDOWN_MS
    }

    /// Applies an edit command to `state` and enqueues the corresponding MIDI
    /// messages into `out`.
    fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue);

    /// Reads the normalized `[0.0, 1.0]` value of `id` from `state`.
    fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32>;

    /// Updates `id` in `state` from a normalized `[0.0, 1.0]` value and
    /// enqueues the corresponding MIDI message(s) into `out`.
    fn set_param_norm(
        &self,
        state: &mut Self::State,
        id: &Self::ParamId,
        norm: f32,
        out: &mut OutboundQueue,
    );

    /// Returns the 8-slot context-sensitive encoder bank for the active UI tab.
    fn context_bank(&self, state: &Self::State, tab_id: u8) -> [Option<Self::ParamId>; 8];

    /// Enqueues hardware reset message(s) (e.g. GS Reset) without coalescing.
    fn reset_messages(&self, state: &Self::State, out: &mut OutboundQueue);

    /// Resets `state` to hardware power-on / post-reset defaults while preserving
    /// host-addressing settings (such as Roland Device ID or MIDI port).
    fn reset_state(&self, state: &mut Self::State) {
        *state = Self::State::default();
    }

    /// Enqueues all MIDI messages needed to synchronize hardware to `state`
    /// starting from the device's power-on / reset defaults.
    fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue);
}
