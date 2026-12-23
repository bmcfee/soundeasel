//! Serializable host-level state wrapper shared by standalone and CLAP hosts.

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{MidiMappingTable, SynthDevice, DEFAULT_SYSEX_COOLDOWN_MS};

fn default_sysex_cooldown_ms() -> u32 {
    DEFAULT_SYSEX_COOLDOWN_MS
}

fn default_true() -> bool {
    true
}

/// Top-level persisted host state combining device state, pacing configuration,
/// and MIDI Learn / Context Bank mappings.
#[derive(Serialize, Deserialize)]
#[serde(bound(
    serialize = "D::State: Serialize, D::ParamId: Serialize",
    deserialize = "D::State: DeserializeOwned, D::ParamId: DeserializeOwned"
))]
pub struct HostPersistedState<D: SynthDevice> {
    pub device_state: D::State,
    #[serde(default = "default_sysex_cooldown_ms")]
    pub sysex_cooldown_ms: u32,
    #[serde(default)]
    pub midi_learn: MidiMappingTable<D::ParamId>,
    #[serde(default = "default_true")]
    pub auto_sync_on_load: bool,
}

impl<D: SynthDevice> Clone for HostPersistedState<D> {
    fn clone(&self) -> Self {
        Self {
            device_state: self.device_state.clone(),
            sysex_cooldown_ms: self.sysex_cooldown_ms,
            midi_learn: self.midi_learn.clone(),
            auto_sync_on_load: self.auto_sync_on_load,
        }
    }
}

impl<D: SynthDevice> fmt::Debug for HostPersistedState<D>
where
    D::State: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostPersistedState")
            .field("device_state", &self.device_state)
            .field("sysex_cooldown_ms", &self.sysex_cooldown_ms)
            .field("midi_learn", &self.midi_learn)
            .field("auto_sync_on_load", &self.auto_sync_on_load)
            .finish()
    }
}

impl<D: SynthDevice> PartialEq for HostPersistedState<D>
where
    D::State: PartialEq,
{
    fn eq(&self, other: &Self) -> bool {
        self.device_state == other.device_state
            && self.sysex_cooldown_ms == other.sysex_cooldown_ms
            && self.midi_learn == other.midi_learn
            && self.auto_sync_on_load == other.auto_sync_on_load
    }
}

impl<D: SynthDevice> HostPersistedState<D> {
    /// Constructs persisted state initialized with `device`'s default cooldown.
    pub fn for_device(device: &D, device_state: D::State) -> Self {
        Self {
            device_state,
            sysex_cooldown_ms: device.default_sysex_cooldown_ms(),
            midi_learn: MidiMappingTable::default(),
            auto_sync_on_load: true,
        }
    }

    /// Clamps deserialized host parameters to safe runtime ranges.
    pub fn sanitize(&mut self) {
        self.sysex_cooldown_ms = self.sysex_cooldown_ms.min(500);
        for cc in &mut self.midi_learn.context_bank_ccs {
            *cc &= 0x7F;
        }
        if let Some(ch) = &mut self.midi_learn.context_bank_channel {
            *ch &= 0x0F;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MidiBindingKey, OutboundQueue};

    struct DummyDevice;

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    struct DummyState {
        level: u8,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    enum DummyParam {
        Level,
    }

    #[derive(Clone, Debug)]
    enum DummyCmd {}

    impl SynthDevice for DummyDevice {
        type State = DummyState;
        type ParamId = DummyParam;
        type EditCmd = DummyCmd;

        fn name(&self) -> &'static str {
            "Dummy"
        }
        fn clap_id(&self) -> &'static str {
            "com.example.dummy"
        }
        fn vendor(&self) -> &'static str {
            "Example"
        }
        fn apply_edit(&self, _: &mut Self::State, _: Self::EditCmd, _: &mut OutboundQueue) {}
        fn get_param_norm(&self, state: &Self::State, _: &Self::ParamId) -> Option<f32> {
            Some(f32::from(state.level) / 127.0)
        }
        fn set_param_norm(
            &self,
            state: &mut Self::State,
            _: &Self::ParamId,
            norm: f32,
            _: &mut OutboundQueue,
        ) {
            state.level = (norm.clamp(0.0, 1.0) * 127.0).round() as u8;
        }
        fn context_bank(&self, _: &Self::State, _: u8) -> [Option<Self::ParamId>; 8] {
            [const { None }; 8]
        }
        fn reset_messages(&self, _: &Self::State, _: &mut OutboundQueue) {}
        fn sync_diff(&self, _: &Self::State, _: &mut OutboundQueue) {}
    }

    #[test]
    fn persisted_state_serde_roundtrip() {
        let mut state = HostPersistedState::<DummyDevice>::for_device(
            &DummyDevice,
            DummyState { level: 96 },
        );
        state
            .midi_learn
            .bind(MidiBindingKey::channel_cc(0, 74), DummyParam::Level);
        let json = serde_json::to_string(&state).unwrap();
        let decoded: HostPersistedState<DummyDevice> = serde_json::from_str(&json).unwrap();
        assert_eq!(state, decoded);
        assert_eq!(decoded.sysex_cooldown_ms, 30);
        assert!(decoded.auto_sync_on_load);
        assert_eq!(
            decoded.midi_learn.find_by_param(&DummyParam::Level),
            Some(MidiBindingKey::channel_cc(0, 74))
        );

        // Legacy JSON missing `auto_sync_on_load` defaults to `true`
        let legacy_json = r#"{"device_state":{"level":42},"sysex_cooldown_ms":25}"#;
        let legacy: HostPersistedState<DummyDevice> = serde_json::from_str(legacy_json).unwrap();
        assert!(legacy.auto_sync_on_load);
        assert_eq!(legacy.sysex_cooldown_ms, 25);
        assert_eq!(legacy.device_state.level, 42);
    }
}
