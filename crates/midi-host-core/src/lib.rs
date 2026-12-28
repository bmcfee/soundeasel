//! Pure-Rust core primitives for hardware MIDI synthesizer hosts.
//!
//! Zero GUI or MIDI I/O dependencies: suitable for both standalone wall-clock
//! hosts and real-time CLAP audio plugin `process()` callbacks.

pub mod checksum;
pub mod device;
pub mod learn;
pub mod modulator;
pub mod packet;
pub mod persist;
pub mod queue;
pub mod routing;
pub mod scene;
pub mod smf;
pub mod syx;
pub mod telemetry;
pub mod tempo;

pub use device::{
    is_midi_realtime, DeviceDescriptor, IngestOutcome, MidiEditOrigin, SyncScope, SynthDevice,
};
pub use learn::{
    BindingBadge, MidiAction, MidiBindingEntry, MidiBindingKey, MidiLearnEngine, MidiMappingTable,
    TakeoverState, DEFAULT_CONTEXT_BANK_CCS, SOFT_TAKEOVER_TOLERANCE_STEPS,
};
pub use modulator::{
    evaluate_lane_value, LfoWave, ModBackpressure, ModLaneConfig, ModLaneSnapshot, ModMode,
    ModQuickBind, ModRate, ModulatorSnapshot, SoftwareModulatorEngine, DEFAULT_MOD_MAX_TX_HZ,
    MAX_MOD_MAX_TX_HZ, MAX_STEP_SEQ_LEN, MIN_MOD_MAX_TX_HZ, NUM_MOD_LANES,
    WIRE_BACKPRESSURE_HALF_THRESHOLD, WIRE_BACKPRESSURE_PAUSE_THRESHOLD,
};
pub use packet::{OutboundPacket, MAX_PACKET_LEN};
pub use persist::HostPersistedState;
pub use queue::{OutboundQueue, QueueLane, DEFAULT_SYSEX_COOLDOWN_MS};
pub use routing::{
    emit_panic, AuditionMode, AuditionScheduler, AuditionTrigger, InputRouter, StemGate,
    MAX_AUDITION_VOICES,
};
pub use scene::{
    AbBuffer, SceneSlot, SceneTriggerConfig, SceneTriggerKind, StateHistory,
    DEFAULT_UNDO_COALESCE_MS, MAX_UNDO_HISTORY, NUM_SCENE_SLOTS,
};
pub use smf::{
    export_device_setup_smf, export_paced_smf, import_smf_setup, SmfImportError, SmfImportReport,
    DEFAULT_SMF_BPM, DEFAULT_SMF_PPQN,
};
pub use syx::{drain_syx_bytes, export_device_sync_syx, split_syx_frames};
pub use telemetry::{
    pack_note_telemetry_u64, unpack_note_telemetry_u64, LiveNoteTelemetry, LiveNoteTracker,
    TelemetrySnapshot, VoiceActivityTracker, WireTelemetry, DIN_MIDI_MAX_BYTES_PER_SEC,
};
pub use tempo::{subdivision_ms, NoteSubdivision};
