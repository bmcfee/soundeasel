//! Core [`SynthDevice`] trait implemented by every hardware synthesizer driver.

use std::fmt::Debug;
use std::hash::Hash;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{ModQuickBind, OutboundQueue, DEFAULT_SYSEX_COOLDOWN_MS};

/// Granular scope for on-demand hardware synchronization.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SyncScope {
    /// Full hardware synchronization (all global, EFX, and per-part settings).
    Full,
    /// Only the active/focused part's tone, parameters, and EFX routing toggle.
    ActivePart,
    /// Only Insertion Effect (EFX) algorithm, parameters, sends, routing toggles, and modulation.
    EfxOnly,
    /// Device-specific sync scope identifier for future synth drivers.
    DeviceSpecific(u8),
}

/// Returns `true` if `raw` is a single-byte MIDI System Realtime message
/// (`0xF8..=0xFF`, including `0xF8` Timing Clock and `0xFE` Active Sensing).
#[inline]
pub fn is_midi_realtime(raw: &[u8]) -> bool {
    raw.len() == 1 && raw[0] >= 0xF8
}

/// Origin of a parameter or state edit in host control loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MidiEditOrigin {
    Ui,
    DawAutomation,
    ControllerLearn,
    HardwareSync,
}

/// Outcome of ingesting an incoming hardware MIDI message into device state.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IngestOutcome<P> {
    /// Message was unrelated to this device (or realtime noise such as `0xFE` Active Sensing).
    Ignored,
    /// Message was accepted as part of a multi-frame transfer (e.g. Bulk Header or intermediate block).
    Partial,
    /// Device state was updated and UI/host mirrors should refresh without echoing back to hardware.
    StateChanged {
        touched_param: Option<P>,
        request_pull: bool,
    },
}

impl<P> IngestOutcome<P> {
    /// Returns `true` when this outcome represents a committed state change.
    #[inline]
    pub fn is_state_changed(&self) -> bool {
        matches!(self, Self::StateChanged { .. })
    }
}

/// Static capabilities and MIDI port layout descriptor for a [`SynthDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceDescriptor {
    /// Human-readable labels for each logical MIDI output port (`port = 0, 1, ...`).
    pub midi_output_ports: &'static [&'static str],
    /// True for multitimbral workstations/sound modules (exposes `Follow Part` and `Sync Part`).
    pub is_multitimbral: bool,
    /// True when the device has an independent insertion EFX sync action (`Sync EFX`).
    pub has_independent_efx_sync: bool,
}

impl Default for DeviceDescriptor {
    fn default() -> Self {
        Self {
            midi_output_ports: &["MIDI Out"],
            is_multitimbral: false,
            has_independent_efx_sync: false,
        }
    }
}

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

    /// Reverse-DNS CLAP plugin identifier (e.g. `"com.soundeasel.sc88pro"`).
    fn clap_id(&self) -> &'static str;

    /// Vendor string reported to plugin hosts and UI metadata.
    fn vendor(&self) -> &'static str;

    /// Returns static device capabilities and logical MIDI output port labels.
    fn descriptor(&self) -> DeviceDescriptor {
        DeviceDescriptor::default()
    }

    /// Returns `true` when secondary MIDI output port (`port == 1`) should be exposed in host UI.
    fn secondary_output_port_active(&self, _state: &Self::State) -> bool {
        false
    }

    /// Default SysEx pacing cooldown in milliseconds for this device.
    fn default_sysex_cooldown_ms(&self) -> u32 {
        DEFAULT_SYSEX_COOLDOWN_MS
    }

    /// Reference polyphony count for the host telemetry voice meter (e.g. `64` for SC-88Pro,
    /// `8` for Yamaha Reface CS/DX).
    fn max_polyphony(&self) -> u16 {
        64
    }

    /// Whether this device supports bidirectional hardware state pull and
    /// incoming SysEx/CC hardware ingestion.
    fn supports_hardware_pull(&self) -> bool {
        false
    }

    /// Enqueues SysEx dump request message(s) asking connected hardware to send
    /// its current patch/edit buffer. Default is a no-op.
    fn request_hardware_state(&self, _state: &Self::State, _out: &mut OutboundQueue) {}

    /// Enqueues any hardware setup messages needed when Live Hardware Sync Mode
    /// is enabled/disabled (e.g. Yamaha Reface System Parameter `00 00 0E = 01`
    /// to turn MIDI Control ON so physical controls transmit CCs).
    fn set_hardware_sync_mode(
        &self,
        _state: &Self::State,
        _enabled: bool,
        _out: &mut OutboundQueue,
    ) {
    }

    /// Parses an incoming MIDI/SysEx message received from hardware and updates
    /// `state` in place without emitting any outbound MIDI (preventing feedback loops).
    fn ingest_hardware_midi(
        &self,
        _state: &mut Self::State,
        _port: u8,
        _raw_msg: &[u8],
    ) -> IngestOutcome<Self::ParamId> {
        IngestOutcome::Ignored
    }

    /// Returns `true` if `(channel, cc)` is a recognized live hardware CC for this device
    /// (used by CLAP `Host Track In` mode to consume and ingest without echoing).
    fn recognizes_hardware_cc(&self, _state: &Self::State, _channel: u8, _cc: u8) -> bool {
        false
    }

    /// Returns `true` if `(channel, program)` is a recognized hardware Program Change for this
    /// device (used by CLAP `Host Track In` mode to consume and ingest without echoing).
    fn recognizes_hardware_pc(&self, _state: &Self::State, _channel: u8, _program: u8) -> bool {
        false
    }

    /// Applies an edit command to `state` and enqueues the corresponding MIDI
    /// messages into `out`.
    fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue);

    /// Reads the normalized `[0.0, 1.0]` value of `id` from `state`.
    fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32>;

    /// Reads the normalized `[0.0, 1.0]` factory default value of `id`.
    ///
    /// Defaults to reading `id` from `Self::State::default()`.
    fn default_param_norm(&self, id: &Self::ParamId) -> Option<f32> {
        self.get_param_norm(&Self::State::default(), id)
    }

    /// Returns `true` when `id` in `state` differs from its factory default by
    /// more than `1e-4`.
    fn is_param_dirty(&self, state: &Self::State, id: &Self::ParamId) -> bool {
        match (self.get_param_norm(state, id), self.default_param_norm(id)) {
            (Some(cur), Some(def)) => (cur - def).abs() > 1e-4,
            _ => false,
        }
    }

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

    /// Returns the 0-indexed MIDI channel (`0..=15`) of the currently focused/active part,
    /// or `None` if the active part's Rx channel is OFF.
    fn active_part_channel(&self, _state: &Self::State) -> Option<u8> {
        Some(0)
    }

    /// Returns the logical MIDI output port index (`0` = Port A, `1` = Port B).
    fn output_port(&self, _state: &Self::State) -> u8 {
        0
    }

    /// Returns per-MIDI-channel `(muted, soloed)` masks derived from `state`
    /// to drive [`crate::StemGate`] for clean stem bouncing.
    fn stem_gate_masks(&self, _state: &Self::State) -> ([bool; 16], [bool; 16]) {
        ([false; 16], [false; 16])
    }

    /// Optional device-specific CC quick-bind presets surfaced in the host's
    /// Software Modulator drawer (e.g., active part CC1/CC2 or EFX control CCs).
    fn modulator_quick_binds(&self, _state: &Self::State) -> Vec<ModQuickBind> {
        Vec::new()
    }

    /// Enqueues hardware reset message(s) (e.g. GS Reset) without coalescing.
    fn reset_messages(&self, state: &Self::State, out: &mut OutboundQueue);

    /// Resets `state` to hardware power-on / post-reset defaults while preserving
    /// host-addressing settings (such as Roland Device ID or MIDI port).
    fn reset_state(&self, state: &mut Self::State) {
        *state = Self::State::default();
    }

    /// Clamps deserialized device state fields to valid hardware ranges
    /// (called when loading patches or DAW project state).
    fn sanitize_state(&self, _state: &mut Self::State) {}

    /// Enqueues all MIDI messages needed to synchronize hardware to `state`
    /// starting from the device's power-on / reset defaults.
    fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue);

    /// Enqueues a full hardware synchronization dump for `state`.
    ///
    /// Defaults to [`Self::sync_diff`].
    fn sync_hardware(&self, state: &Self::State, out: &mut OutboundQueue) {
        self.sync_diff(state, out);
    }

    /// Enqueues only the MIDI messages needed to transition hardware from
    /// `from` to `to`.
    ///
    /// Defaults to [`Self::sync_hardware`].
    fn diff_states(&self, _from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
        self.sync_hardware(to, out);
    }

    /// Enqueues MIDI messages to synchronize only the requested [`SyncScope`].
    ///
    /// Defaults to calling [`Self::sync_hardware`] for [`SyncScope::Full`] and
    /// no-oping for narrower scopes.
    fn sync_scope(&self, state: &Self::State, scope: SyncScope, out: &mut OutboundQueue) {
        if scope == SyncScope::Full {
            self.sync_hardware(state, out);
        }
    }

    /// Hook invoked right after recalling a host Scene slot via `diff_states`.
    ///
    /// Devices can override this to perform opt-in scene post-actions (e.g. writing
    /// the recalled scene name to the SC-88Pro hardware LCD via `40 01 00`).
    fn on_scene_recalled(
        &self,
        _prev: &Self::State,
        _state: &mut Self::State,
        _scene_name: &str,
        _out: &mut OutboundQueue,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::is_midi_realtime;

    #[test]
    fn midi_realtime_helper_filters_f8_through_ff_only() {
        for b in 0xF8u8..=0xFFu8 {
            assert!(is_midi_realtime(&[b]), "0x{b:02X} must be realtime");
        }
        assert!(!is_midi_realtime(&[]));
        assert!(!is_midi_realtime(&[0xF7]));
        assert!(!is_midi_realtime(&[0xF0, 0x7E, 0xF7]));
        assert!(!is_midi_realtime(&[0xFE, 0x00]));
        assert!(!is_midi_realtime(&[0xB0, 74, 64]));
    }

    #[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
    struct MinimalState(u8);

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
    enum MinimalParam {
        A,
    }

    struct MinimalDev;

    impl super::SynthDevice for MinimalDev {
        type State = MinimalState;
        type ParamId = MinimalParam;
        type EditCmd = ();

        fn name(&self) -> &'static str {
            "Minimal"
        }
        fn clap_id(&self) -> &'static str {
            "com.soundeasel.minimal"
        }
        fn vendor(&self) -> &'static str {
            "SoundEasel"
        }
        fn apply_edit(
            &self,
            _state: &mut Self::State,
            _cmd: Self::EditCmd,
            _out: &mut crate::OutboundQueue,
        ) {
        }
        fn get_param_norm(&self, state: &Self::State, _id: &Self::ParamId) -> Option<f32> {
            Some(f32::from(state.0) / 127.0)
        }
        fn set_param_norm(
            &self,
            state: &mut Self::State,
            _id: &Self::ParamId,
            norm: f32,
            _out: &mut crate::OutboundQueue,
        ) {
            state.0 = (norm.clamp(0.0, 1.0) * 127.0).round() as u8;
        }
        fn context_bank(&self, _state: &Self::State, _tab_id: u8) -> [Option<Self::ParamId>; 8] {
            [None; 8]
        }
        fn reset_messages(&self, _state: &Self::State, _out: &mut crate::OutboundQueue) {}
        fn sync_diff(&self, _state: &Self::State, _out: &mut crate::OutboundQueue) {}
    }

    #[test]
    fn synth_device_default_helpers_and_descriptor_behave_cleanly() {
        use super::SynthDevice;
        let dev = MinimalDev;
        let mut st = MinimalState::default();
        assert_eq!(dev.descriptor().midi_output_ports, &["MIDI Out"]);
        assert!(!dev.secondary_output_port_active(&st));
        assert_eq!(dev.default_param_norm(&MinimalParam::A), Some(0.0));
        assert!(!dev.is_param_dirty(&st, &MinimalParam::A));
        st.0 = 64;
        assert!(dev.is_param_dirty(&st, &MinimalParam::A));
        assert_eq!(dev.stem_gate_masks(&st), ([false; 16], [false; 16]));
        assert!(dev.modulator_quick_binds(&st).is_empty());
        assert_eq!(
            dev.ingest_hardware_midi(&mut st, 0, &[0xB0, 1, 2]),
            super::IngestOutcome::Ignored
        );
    }
}
