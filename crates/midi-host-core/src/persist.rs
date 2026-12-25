//! Serializable host-level state wrapper shared by standalone and CLAP hosts.

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{
    MidiMappingTable, ModLaneConfig, OutboundQueue, SceneSlot, SceneTriggerConfig, SynthDevice,
    DEFAULT_SYSEX_COOLDOWN_MS, NUM_MOD_LANES, NUM_SCENE_SLOTS,
};

fn default_sysex_cooldown_ms() -> u32 {
    DEFAULT_SYSEX_COOLDOWN_MS
}

fn default_true() -> bool {
    true
}

fn default_scenes<S>() -> Vec<Option<SceneSlot<S>>> {
    (0..NUM_SCENE_SLOTS).map(|_| None).collect()
}

fn default_modulators() -> [ModLaneConfig; NUM_MOD_LANES] {
    std::array::from_fn(ModLaneConfig::default_for_lane)
}

/// Top-level persisted host state combining device state, pacing configuration,
/// MIDI Learn / Context Bank mappings, and 16 diff-recallable scene slots.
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
    #[serde(default = "default_scenes")]
    pub scenes: Vec<Option<SceneSlot<D::State>>>,
    #[serde(default)]
    pub active_scene: Option<u8>,
    #[serde(default)]
    pub scene_trigger: SceneTriggerConfig,
    /// Enables Live Hardware Sync Mode (mirrors physical synth controls into UI).
    #[serde(default)]
    pub hardware_sync_enabled: bool,
    /// Preferred USB-MIDI input port name for direct hardware monitoring.
    #[serde(default)]
    pub hardware_monitor_port_name: Option<String>,
    /// 4 reusable tempo-synced software LFO / Step-Sequencer CC modulator lanes.
    #[serde(default = "default_modulators")]
    pub modulators: [ModLaneConfig; NUM_MOD_LANES],
}

impl<D: SynthDevice> Clone for HostPersistedState<D> {
    fn clone(&self) -> Self {
        Self {
            device_state: self.device_state.clone(),
            sysex_cooldown_ms: self.sysex_cooldown_ms,
            midi_learn: self.midi_learn.clone(),
            auto_sync_on_load: self.auto_sync_on_load,
            scenes: self.scenes.clone(),
            active_scene: self.active_scene,
            scene_trigger: self.scene_trigger,
            hardware_sync_enabled: self.hardware_sync_enabled,
            hardware_monitor_port_name: self.hardware_monitor_port_name.clone(),
            modulators: self.modulators,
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
            .field("scenes", &self.scenes)
            .field("active_scene", &self.active_scene)
            .field("scene_trigger", &self.scene_trigger)
            .field("hardware_sync_enabled", &self.hardware_sync_enabled)
            .field(
                "hardware_monitor_port_name",
                &self.hardware_monitor_port_name,
            )
            .field("modulators", &self.modulators)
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
            && self.scenes == other.scenes
            && self.active_scene == other.active_scene
            && self.scene_trigger == other.scene_trigger
            && self.hardware_sync_enabled == other.hardware_sync_enabled
            && self.hardware_monitor_port_name == other.hardware_monitor_port_name
            && self.modulators == other.modulators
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
            scenes: default_scenes(),
            active_scene: None,
            scene_trigger: SceneTriggerConfig::default(),
            hardware_sync_enabled: false,
            hardware_monitor_port_name: None,
            modulators: default_modulators(),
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
        self.scenes.resize(NUM_SCENE_SLOTS, None);
        self.scene_trigger.sanitize();
        if let Some(idx) = self.active_scene {
            let valid =
                usize::from(idx) < NUM_SCENE_SLOTS && self.scenes[usize::from(idx)].is_some();
            if !valid {
                self.active_scene = None;
            }
        }
        for lane in &mut self.modulators {
            lane.sanitize();
        }
    }

    /// Sanitizes both host parameters and device state (live state plus every
    /// populated scene snapshot) using [`SynthDevice::sanitize_state`].
    pub fn sanitize_for_device(&mut self, device: &D) {
        self.sanitize();
        device.sanitize_state(&mut self.device_state);
        for slot in &mut self.scenes {
            if let Some(scene) = slot.as_mut() {
                device.sanitize_state(&mut scene.state);
            }
        }
    }

    /// Returns a 16-element occupancy bitmask indicating which scene slots are populated.
    pub fn scene_populated_flags(&self) -> [bool; NUM_SCENE_SLOTS] {
        std::array::from_fn(|i| self.scenes.get(i).is_some_and(Option::is_some))
    }

    /// Captures the current `device_state` into scene `slot` (`0..16`).
    pub fn capture_scene(&mut self, slot: u8, name: Option<String>) {
        let idx = usize::from(slot);
        if idx >= NUM_SCENE_SLOTS {
            return;
        }
        if self.scenes.len() < NUM_SCENE_SLOTS {
            self.scenes.resize(NUM_SCENE_SLOTS, None);
        }
        let resolved_name = name.unwrap_or_else(|| {
            self.scenes[idx]
                .as_ref()
                .map(|s| s.name.clone())
                .unwrap_or_else(|| format!("Scene {}", idx + 1))
        });
        self.scenes[idx] = Some(SceneSlot {
            name: resolved_name,
            state: self.device_state.clone(),
        });
        self.active_scene = Some(slot);
    }

    /// Renames a populated scene `slot` (`0..16`).
    pub fn rename_scene(&mut self, slot: u8, name: String) -> bool {
        let idx = usize::from(slot);
        if let Some(Some(scene)) = self.scenes.get_mut(idx) {
            let trimmed = name.trim();
            scene.name = if trimmed.is_empty() {
                format!("Scene {}", idx + 1)
            } else {
                trimmed.to_string()
            };
            true
        } else {
            false
        }
    }

    /// Clears scene `slot` (`0..16`).
    pub fn clear_scene(&mut self, slot: u8) -> bool {
        let idx = usize::from(slot);
        if let Some(entry) = self.scenes.get_mut(idx) {
            if entry.is_some() {
                *entry = None;
                if self.active_scene == Some(slot) {
                    self.active_scene = None;
                }
                return true;
            }
        }
        false
    }

    /// Recalls scene `slot` (`0..16`) using [`SynthDevice::diff_states`], updating
    /// `device_state` and `active_scene`.
    ///
    /// Returns `Some(previous_state)` if `slot` was populated, or `None` if empty.
    pub fn recall_scene(
        &mut self,
        device: &D,
        slot: u8,
        out: &mut OutboundQueue,
    ) -> Option<D::State> {
        let idx = usize::from(slot);
        let slot_entry = self.scenes.get(idx)?.as_ref()?;
        let next_state = slot_entry.state.clone();
        let scene_name = slot_entry.name.clone();
        let prev_state = std::mem::replace(&mut self.device_state, next_state);
        device.diff_states(&prev_state, &self.device_state, out);
        device.on_scene_recalled(&prev_state, &mut self.device_state, &scene_name, out);
        self.active_scene = Some(slot);
        Some(prev_state)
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
        let mut state =
            HostPersistedState::<DummyDevice>::for_device(&DummyDevice, DummyState { level: 96 });
        state
            .midi_learn
            .bind(MidiBindingKey::channel_cc(0, 74), DummyParam::Level);
        state.hardware_sync_enabled = true;
        state.hardware_monitor_port_name = Some("reface CS MIDI 1".to_string());
        let json = serde_json::to_string(&state).unwrap();
        let decoded: HostPersistedState<DummyDevice> = serde_json::from_str(&json).unwrap();
        assert_eq!(state, decoded);
        assert_eq!(decoded.sysex_cooldown_ms, 30);
        assert!(decoded.auto_sync_on_load);
        assert!(decoded.hardware_sync_enabled);
        assert_eq!(
            decoded.hardware_monitor_port_name.as_deref(),
            Some("reface CS MIDI 1")
        );
        assert_eq!(
            decoded.midi_learn.find_by_param(&DummyParam::Level),
            Some(MidiBindingKey::channel_cc(0, 74))
        );

        // Legacy JSON missing `auto_sync_on_load` and hardware sync fields defaults safely
        let legacy_json = r#"{"device_state":{"level":42},"sysex_cooldown_ms":25}"#;
        let legacy: HostPersistedState<DummyDevice> = serde_json::from_str(legacy_json).unwrap();
        assert!(legacy.auto_sync_on_load);
        assert!(!legacy.hardware_sync_enabled);
        assert_eq!(legacy.hardware_monitor_port_name, None);
        assert_eq!(legacy.sysex_cooldown_ms, 25);
        assert_eq!(legacy.device_state.level, 42);
    }
}
