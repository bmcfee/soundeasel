//! Reusable CLAP-only plugin shell built on `nice-plug` (`nih-plug` successor),
//! `nice-plug-egui`, and `rtrb` for any [`SynthDevice`] + [`SynthUi`].
//!
//! Real-time architecture:
//! - Non-generic [`HostClapParams`] (`#[derive(Params)]`) exposes `macro_1..macro_8`
//!   to DAW automation lanes and persists serialized `HostPersistedState<D>` JSON
//!   in `#[persist = "state"] state_json` (saved inside REAPER `.rpp`).
//! - Lock-free `rtrb` SPSC ring buffers shuttle stack-allocated [`OutboundPacket`]s,
//!   parameter sync notifications, and MIDI Learn / soft-takeover events between the
//!   egui thread and `Plugin::process()` with zero heap allocations, zero heap drops,
//!   and zero mutex locks on the audio thread.
//! - Audio I/O is stereo passthrough (2 in / 2 out); MIDI I/O is `MidiConfig::MidiCCs`
//!   with strictly monotonic sample timestamps and allocation-free [`FixedSysEx`].

use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use egui::RichText;
use midi_host_core::{
    is_midi_realtime, AuditionScheduler, AuditionTrigger, HostPersistedState, IngestOutcome,
    InputRouter, MidiAction, MidiBindingKey, MidiLearnEngine, MidiMappingTable, ModLaneConfig,
    ModLaneSnapshot, ModulatorSnapshot, OutboundPacket, OutboundQueue, SceneSlot,
    SceneTriggerConfig, SoftwareModulatorEngine, StemGate, SynthDevice, TelemetrySnapshot,
    VoiceActivityTracker, WireTelemetry, DIN_MIDI_MAX_BYTES_PER_SEC, MAX_PACKET_LEN,
    NUM_MOD_LANES, NUM_SCENE_SLOTS,
};
use midi_host_ui::{
    render_host_toolbar, HostSessionState, HostToolbarState, HostUiAction, HostUiContext, SynthUi,
};
use nice_plug::context::gui::GuiContext;
use nice_plug::editor::dpi::LogicalSize;
use nice_plug::params::persist::PersistentField;
use nice_plug::prelude::*;
use nice_plug_egui::{
    create_egui_editor, EguiEditor, EguiEditorState, EguiNiceSettings, NiceEguiApp, RepaintNotifier,
};

/// Re-exported `nice_plug_egui::EguiEditorState` under the familiar `EguiState` alias.
pub type EguiState = EguiEditorState;

/// Re-exported `EguiEditor` so thin concrete CLAP crates do not need a direct
/// `nice-plug-egui` dependency.
pub type HostEguiEditor<D, U> = EguiEditor<MidiHostEditor<D, U>>;

/// Standard stereo passthrough I/O layout for hardware MIDI controller CLAP plugins.
pub const STEREO_PASSTHROUGH_LAYOUTS: &[AudioIOLayout] = &[AudioIOLayout {
    main_input_channels: NonZeroU32::new(2),
    main_output_channels: NonZeroU32::new(2),
    ..AudioIOLayout::const_default()
}];

/// Standard CLAP feature set for hardware synth controller plugins.
pub const DEFAULT_CLAP_FEATURES: &[ClapFeature] = &[
    ClapFeature::NoteEffect,
    ClapFeature::Utility,
    ClapFeature::AudioEffect,
    ClapFeature::Stereo,
];

/// Default logical editor window dimensions (`1180x740`, resizable down to `640x440`).
const INITIAL_EDITOR_SIZE: LogicalSize<f32> = LogicalSize::new(1180.0, 740.0);
const MIN_EDITOR_SIZE: LogicalSize<f32> = LogicalSize::new(640.0, 440.0);
const INITIAL_ZOOM_FACTOR: f32 = 1.0;

/// SPSC ring capacities between UI and RT audio threads.
const UI_TO_AUDIO_CAPACITY: usize = 2048;
const AUDIO_TO_UI_CAPACITY: usize = 512;

/// Pre-allocated audio-thread outbound MIDI queue capacities (>= UI_TO_AUDIO_CAPACITY).
const AUDIO_CHANNEL_QUEUE_CAP: usize = 2048;
const AUDIO_SYSEX_QUEUE_CAP: usize = 2048;

/// Pre-allocated MIDI Learn binding capacity on the audio thread.
const AUDIO_LEARN_PREALLOC_CAP: usize = 128;

// ---------------------------------------------------------------------------
// Allocation-free SysEx message type for CLAP
// ---------------------------------------------------------------------------

/// Stack-allocated SysEx message matching [`OutboundPacket`] (`[u8; 256]` + `len`)
/// with zero heap allocation on the audio thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedSysEx {
    pub bytes: [u8; MAX_PACKET_LEN],
    pub len: u16,
}

impl FixedSysEx {
    /// Copies raw SysEx bytes (`0xF0 .. 0xF7`) into a stack-allocated [`FixedSysEx`].
    pub fn from_slice(slice: &[u8]) -> Option<Self> {
        if slice.len() < 2
            || slice.len() > MAX_PACKET_LEN
            || slice[0] != 0xF0
            || *slice.last()? != 0xF7
        {
            return None;
        }
        let mut bytes = [0u8; MAX_PACKET_LEN];
        bytes[..slice.len()].copy_from_slice(slice);
        Some(Self {
            bytes,
            len: slice.len() as u16,
        })
    }

    /// Converts a SysEx [`OutboundPacket`] into a [`FixedSysEx`] without heap allocation.
    pub fn from_packet(pkt: &OutboundPacket) -> Option<Self> {
        if !pkt.is_sysex {
            return None;
        }
        Self::from_slice(pkt.as_slice())
    }

    /// Returns the valid slice of SysEx bytes.
    #[inline]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

impl SysExMessage for FixedSysEx {
    type Buffer = [u8; MAX_PACKET_LEN];

    fn from_buffer(buffer: &[u8]) -> Option<Self> {
        Self::from_slice(buffer)
    }

    fn as_buffer(&self) -> (Self::Buffer, usize) {
        (self.bytes, usize::from(self.len))
    }
}

/// Converts a core [`OutboundPacket`] (channel MIDI or SysEx) into a `nice-plug`
/// [`NoteEvent<FixedSysEx>`] without heap allocation.
pub fn packet_to_note_event(timing: u32, pkt: &OutboundPacket) -> Option<NoteEvent<FixedSysEx>> {
    let data = pkt.as_slice();
    if data.is_empty() {
        return None;
    }

    if pkt.is_sysex || data[0] == 0xF0 {
        return FixedSysEx::from_slice(data).map(|message| NoteEvent::MidiSysEx { timing, message });
    }

    let status = data[0];
    let kind = status & 0xF0;
    let channel = status & 0x0F;

    match kind {
        0xB0 if data.len() >= 3 => Some(NoteEvent::MidiCC {
            timing,
            channel,
            cc: data[1] & 0x7F,
            value: f32::from(data[2] & 0x7F) / 127.0,
        }),
        0xC0 if data.len() >= 2 => Some(NoteEvent::MidiProgramChange {
            timing,
            channel,
            program: data[1] & 0x7F,
        }),
        0xD0 if data.len() >= 2 => Some(NoteEvent::MidiChannelPressure {
            timing,
            channel,
            pressure: f32::from(data[1] & 0x7F) / 127.0,
        }),
        0xE0 if data.len() >= 3 => {
            let lsb = u16::from(data[1] & 0x7F);
            let msb = u16::from(data[2] & 0x7F);
            let raw14 = lsb | (msb << 7);
            Some(NoteEvent::MidiPitchBend {
                timing,
                channel,
                value: f32::from(raw14) / 16383.0,
            })
        }
        _ => NoteEvent::from_midi(timing, data).ok(),
    }
}

/// Converts a short channel [`NoteEvent`] into raw MIDI bytes without heap allocation.
fn note_event_to_short_midi(event: &NoteEvent<FixedSysEx>) -> Option<([u8; 3], usize)> {
    use nice_plug::midi::{Channel, Key};
    match *event {
        NoteEvent::NoteOn {
            channel: Channel::Number(ch),
            key: Key::Number(k),
            velocity,
            ..
        } => {
            let v = if velocity.is_finite() {
                (velocity.clamp(0.0, 1.0) * 127.0).round() as u8
            } else {
                0
            };
            let vel = if velocity > 0.0 && v == 0 { 1 } else { v };
            Some(([0x90 | (ch & 0x0F), k & 0x7F, vel], 3))
        }
        NoteEvent::NoteOff {
            channel: Channel::Number(ch),
            key: Key::Number(k),
            velocity,
            ..
        } => {
            let v = if velocity.is_finite() {
                (velocity.clamp(0.0, 1.0) * 127.0).round() as u8
            } else {
                0
            };
            Some(([0x80 | (ch & 0x0F), k & 0x7F, v], 3))
        }
        NoteEvent::PolyPressure {
            channel: Channel::Number(ch),
            key: Key::Number(k),
            pressure,
            ..
        } => {
            let p = if pressure.is_finite() {
                (pressure.clamp(0.0, 1.0) * 127.0).round() as u8
            } else {
                0
            };
            Some(([0xA0 | (ch & 0x0F), k & 0x7F, p], 3))
        }
        NoteEvent::MidiCC {
            channel, cc, value, ..
        } => {
            let v = if value.is_finite() {
                (value.clamp(0.0, 1.0) * 127.0).round() as u8
            } else {
                0
            };
            Some(([0xB0 | (channel & 0x0F), cc & 0x7F, v], 3))
        }
        NoteEvent::MidiChannelPressure {
            channel, pressure, ..
        } => {
            let p = if pressure.is_finite() {
                (pressure.clamp(0.0, 1.0) * 127.0).round() as u8
            } else {
                0
            };
            Some(([0xD0 | (channel & 0x0F), p, 0], 2))
        }
        NoteEvent::MidiPitchBend { channel, value, .. } => {
            let v14 = if value.is_finite() {
                (value.clamp(0.0, 1.0) * 16383.0).round() as u16
            } else {
                8192
            };
            Some((
                [
                    0xE0 | (channel & 0x0F),
                    (v14 & 0x7F) as u8,
                    ((v14 >> 7) & 0x7F) as u8,
                ],
                3,
            ))
        }
        _ => None,
    }
}

/// Converts a routed short MIDI slice back into a [`NoteEvent<FixedSysEx>`].
fn short_midi_to_note_event(timing: u32, data: &[u8]) -> Option<NoteEvent<FixedSysEx>> {
    packet_to_note_event(timing, &OutboundPacket::channel(0, data))
}

// ---------------------------------------------------------------------------
// Host-restore-aware persistent JSON field (detects live preset recall!)
// ---------------------------------------------------------------------------

/// `PersistentField<String>` wrapper that bumps an atomic generation counter
/// whenever the CLAP host calls `state.load()` (project open, preset switch,
/// or undo/redo while active).
pub struct TrackedStateJson {
    json: Mutex<String>,
    host_load_gen: AtomicU64,
}

impl Default for TrackedStateJson {
    fn default() -> Self {
        Self {
            json: Mutex::new(String::new()),
            host_load_gen: AtomicU64::new(0),
        }
    }
}

impl TrackedStateJson {
    /// Updates the stored JSON from the plugin UI (does NOT bump `host_load_gen`).
    pub fn write_from_ui(&self, value: String) {
        if let Ok(mut guard) = self.json.lock() {
            *guard = value;
        }
    }

    /// Reads the currently stored JSON string (non-RT only).
    pub fn read_clone(&self) -> String {
        self.json
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Returns the monotonic generation bumped by host `state.load()` calls (RT-safe).
    #[inline]
    pub fn host_load_gen(&self) -> u64 {
        self.host_load_gen.load(Ordering::Acquire)
    }
}

impl<'a> PersistentField<'a, String> for TrackedStateJson {
    fn set(&self, new_value: String) {
        if let Ok(mut guard) = self.json.lock() {
            *guard = new_value;
        }
        self.host_load_gen.fetch_add(1, Ordering::Release);
    }

    fn map<F, R>(&self, f: F) -> R
    where
        F: Fn(&String) -> R,
    {
        let guard = self.json.lock().unwrap_or_else(|e| e.into_inner());
        f(&guard)
    }
}

// ---------------------------------------------------------------------------
// Compile-time CLAP metadata trait for concrete SynthDevice targets
// ---------------------------------------------------------------------------

/// Compile-time plugin metadata required by `nice_plug::Plugin` / `ClapPlugin`
/// for a concrete [`SynthDevice`].
pub trait ClapDeviceInfo: SynthDevice + Default {
    const PLUGIN_NAME: &'static str;
    const PLUGIN_VENDOR: &'static str;
    const PLUGIN_URL: &'static str = "https://github.com/soundeasel";
    const PLUGIN_EMAIL: &'static str = "";
    const CLAP_ID: &'static str;
    const CLAP_DESCRIPTION: Option<&'static str> = None;
}

// ---------------------------------------------------------------------------
// Non-generic HostClapParams (#[derive(Params)])
// ---------------------------------------------------------------------------

/// Non-generic CLAP parameter block shared by all hardware synth plugins.
///
/// - `macro_1..macro_8` (`0.0..=1.0`) are exposed to REAPER automation lanes and
///   routed dynamically to [`SynthDevice::context_bank`] for the active UI tab.
/// - `state_json` persists serialized [`HostPersistedState`] inside DAW projects
///   (`.rpp`) without generic `#[derive(Params)]` limitations.
#[derive(Params)]
pub struct HostClapParams {
    /// Shared editor window state (`Arc<EguiState>`).
    pub editor_state: Arc<EguiState>,

    #[id = "macro_1"]
    pub macro_1: FloatParam,
    #[id = "macro_2"]
    pub macro_2: FloatParam,
    #[id = "macro_3"]
    pub macro_3: FloatParam,
    #[id = "macro_4"]
    pub macro_4: FloatParam,
    #[id = "macro_5"]
    pub macro_5: FloatParam,
    #[id = "macro_6"]
    pub macro_6: FloatParam,
    #[id = "macro_7"]
    pub macro_7: FloatParam,
    #[id = "macro_8"]
    pub macro_8: FloatParam,

    /// DAW-automatable scene slot selector (`0 = "Live"`, `1..=16 = Scene 1..16`).
    #[id = "scene_select"]
    pub scene_select: IntParam,

    /// Persisted JSON blob storing [`HostPersistedState<D>`] inside DAW projects.
    #[persist = "state"]
    pub state_json: TrackedStateJson,
}

impl Default for HostClapParams {
    fn default() -> Self {
        let make_macro = |name: &str| {
            FloatParam::new(name, 0.5, FloatRange::Linear { min: 0.0, max: 1.0 })
                .with_value_to_string(formatters::v2s_f32_percentage(1))
                .with_string_to_value(formatters::s2v_f32_percentage())
        };

        Self {
            editor_state: EguiState::from_size(INITIAL_EDITOR_SIZE, INITIAL_ZOOM_FACTOR),
            macro_1: make_macro("Macro 1"),
            macro_2: make_macro("Macro 2"),
            macro_3: make_macro("Macro 3"),
            macro_4: make_macro("Macro 4"),
            macro_5: make_macro("Macro 5"),
            macro_6: make_macro("Macro 6"),
            macro_7: make_macro("Macro 7"),
            macro_8: make_macro("Macro 8"),
            scene_select: IntParam::new("Scene Select", 0, IntRange::Linear { min: 0, max: 16 })
                .with_value_to_string(Arc::new(|v| {
                    if v <= 0 {
                        "Live".to_string()
                    } else {
                        format!("Scene {v}")
                    }
                }))
                .with_string_to_value(Arc::new(|s| {
                    let trimmed = s.trim();
                    if trimmed.eq_ignore_ascii_case("live") || trimmed == "0" {
                        return Some(0);
                    }
                    let num_str = trimmed
                        .strip_prefix("Scene ")
                        .or_else(|| trimmed.strip_prefix("scene "))
                        .unwrap_or(trimmed);
                    num_str.parse::<i32>().ok().filter(|&n| (0..=16).contains(&n))
                })),
            state_json: TrackedStateJson::default(),
        }
    }
}

impl HostClapParams {
    /// Reads all 8 macro normalized values lock-free from atomic parameter storage.
    #[inline]
    pub fn macro_values(&self) -> [f32; 8] {
        [
            self.macro_1.value(),
            self.macro_2.value(),
            self.macro_3.value(),
            self.macro_4.value(),
            self.macro_5.value(),
            self.macro_6.value(),
            self.macro_7.value(),
            self.macro_8.value(),
        ]
    }
}

// ---------------------------------------------------------------------------
// Lock-free SPSC ring messages between UI thread and RT audio thread
// ---------------------------------------------------------------------------

type HwIngestSnapshot<S, P> = (S, Vec<Option<SceneSlot<S>>>, Option<P>);

#[allow(clippy::large_enum_variant)]
enum UiToAudio<D: SynthDevice> {
    /// Raw outbound channel MIDI or SysEx packet produced by UI edits / Reset / Sync.
    Outbound {
        packet: OutboundPacket,
        ordered: bool,
        min_post_cooldown_ms: u32,
    },
    /// Clears stale queued packets before a Reset or Load Patch sync.
    ClearQueue,
    /// Updated SysEx pacing cooldown in milliseconds.
    SetCooldownMs(u32),
    /// Active UI tab changed (updates Context Bank & unlatches bank slots).
    SetActiveTab(u8),
    /// Unlatch all soft-takeover states (e.g. hardware reset or patch load).
    UnlatchAll,
    /// Unlatch the 8-knob Context Bank soft-takeover slots (e.g. part or EFX switch).
    UnlatchContextBank,
    /// Unlatch soft-takeover for a single manually edited parameter (explicit + matching bank slot).
    UnlatchParam(D::ParamId),
    /// Arm MIDI Learn for `param` on the audio thread.
    ArmLearn(D::ParamId),
    /// Cancel MIDI Learn on the audio thread.
    CancelLearn,
    /// Enable/disable the 8-knob Context Bank.
    SetContextBankEnabled(bool),
    /// Remove an explicit learned CC binding on the audio thread.
    ClearParamBinding(D::ParamId),
    /// Replace the audio thread's device state snapshot (old box returned via `DropOldState`).
    SyncState(Box<D::State>),
    /// Replace the audio thread's MIDI Learn table (old box returned via `DropOldTable`).
    SyncLearnTable(Box<MidiMappingTable<D::ParamId>>),
    /// Update stack-allocated MIDI scene trigger config + slot occupancy bitmask (zero RT alloc).
    SyncSceneMeta {
        trigger: SceneTriggerConfig,
        populated: [bool; NUM_SCENE_SLOTS],
    },
    /// Trigger an audition note/chord directly in `process()` (zero RT alloc).
    Audition(AuditionTrigger),
    /// Clear active audition notes & Follow-Active-Part tracking after Panic (zero RT alloc).
    ResetRoutingAndAudition,
    /// Update stack-allocated software modulator lane configs on the audio thread (zero RT alloc).
    SyncModulators([ModLaneConfig; NUM_MOD_LANES]),
}

#[derive(Clone, Copy, Debug)]
struct TransportInfo {
    bpm: f64,
    playing: bool,
    pos_beats: Option<f64>,
}

impl Default for TransportInfo {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            playing: false,
            pos_beats: None,
        }
    }
}

enum AudioToUi<D: SynthDevice> {
    /// A parameter was updated on the audio thread via Macro automation or MIDI Learn/Bank CC.
    ParamNormChanged { param: D::ParamId, norm: f32 },
    /// Armed MIDI Learn captured an incoming CC on the audio thread.
    LearnBound {
        key: MidiBindingKey,
        param: D::ParamId,
    },
    /// Mirrors Context Bank soft-takeover latch state to GUI badges.
    BankTakeoverSnapshot([bool; 8]),
    /// Mirrors an explicit binding's soft-takeover latch state to GUI badges.
    ExplicitLatched { param: D::ParamId, latched: bool },
    /// Heap-allocated device state swapped out of audio thread for safe GUI-thread drop.
    DropOldState(Box<D::State>),
    /// Heap-allocated mapping table swapped out of audio thread for safe GUI-thread drop.
    DropOldTable(Box<MidiMappingTable<D::ParamId>>),
}

/// Non-RT scene snapshot store shared between `activate()`, the lazy scene worker,
/// and `MidiHostEditor`. Never accessed from the RT audio thread (`process()`).
struct SharedScenes<S, P> {
    scenes: Vec<Option<SceneSlot<S>>>,
    live_state: S,
    active_scene: Option<u8>,
    last_recalled_name: String,
    last_diff_count: usize,
    last_hw_touched: Option<(P, Instant)>,
    last_hw_activity: Option<Instant>,
}

impl<S: Default, P> SharedScenes<S, P> {
    fn new(scenes: Vec<Option<SceneSlot<S>>>, live_state: S) -> Self {
        Self {
            scenes,
            live_state,
            active_scene: None,
            last_recalled_name: String::new(),
            last_diff_count: 0,
            last_hw_touched: None,
            last_hw_activity: None,
        }
    }
}

/// Non-RT configuration for the direct `midir` hardware monitor port on the control worker.
#[derive(Clone, Debug, Default)]
struct HwSyncPortConfig {
    enabled: bool,
    port_name: Option<String>,
    gen: u64,
    last_error: Option<String>,
}

/// Stack-allocated incoming hardware MIDI/SysEx packet forwarded lock-free from
/// `process()` to the non-RT control worker for [`SynthDevice::ingest_hardware_midi`].
#[derive(Clone, Copy, Debug)]
struct HwIngestPacket {
    bytes: [u8; MAX_PACKET_LEN],
    len: u16,
}

impl HwIngestPacket {
    fn from_slice(data: &[u8]) -> Option<Self> {
        if data.is_empty() || data.len() > MAX_PACKET_LEN {
            return None;
        }
        let mut bytes = [0u8; MAX_PACKET_LEN];
        bytes[..data.len()].copy_from_slice(data);
        Some(Self {
            bytes,
            len: data.len() as u16,
        })
    }

    #[inline]
    fn as_slice(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

/// Non-RT worker components that service `scene_select` automation, MIDI scene
/// triggers, and bidirectional hardware MIDI ingestion even when the CLAP editor is closed.
struct SceneWorkerParts<D: SynthDevice> {
    device: D,
    params: Arc<HostClapParams>,
    shared_scenes: Arc<Mutex<SharedScenes<D::State, D::ParamId>>>,
    persist_sync: Arc<SharedPersistSync>,
    hw_sync_config: Arc<Mutex<HwSyncPortConfig>>,
    applied_hw_port_gen: u64,
    midir_conn: Option<midir::MidiInputConnection<()>>,
    midir_ingest_rx: Option<rtrb::Consumer<HwIngestPacket>>,
    pending_pull_deadline: Option<Instant>,
    self_thread: Arc<Mutex<Option<Thread>>>,
    repaint_notifier: RepaintNotifier,
    stop: Arc<AtomicBool>,
    scene_req_rx: rtrb::Consumer<u8>,
    hw_ingest_rx: rtrb::Consumer<HwIngestPacket>,
    worker_param_rx: rtrb::Consumer<(D::ParamId, f32)>,
    worker_drop_rx: rtrb::Consumer<Box<D::State>>,
    worker_to_audio_tx: rtrb::Producer<UiToAudio<D>>,
    /// Dedicated staging state for multi-frame hardware Bulk Dumps so concurrent
    /// GUI `sync_shared_scenes()` calls can never clobber an in-flight `bulk_buffer`.
    hw_ingest_state: D::State,
    in_hw_bulk: bool,
    bulk_started_at: Option<Instant>,
}

impl<D: SynthDevice> SceneWorkerParts<D> {
    fn sync_midir_connection(&mut self) {
        let cfg = {
            let Ok(guard) = self.hw_sync_config.lock() else {
                return;
            };
            if guard.gen == self.applied_hw_port_gen {
                return;
            }
            guard.clone()
        };
        self.applied_hw_port_gen = cfg.gen;
        self.midir_conn = None;
        self.midir_ingest_rx = None;

        let Some(port_name) = cfg.port_name else {
            return;
        };

        let (tx, rx) = rtrb::RingBuffer::new(512);
        let mut tx = tx;
        let thread_ref = Arc::clone(&self.self_thread);
        let res = (|| -> Result<midir::MidiInputConnection<()>, String> {
            let midi_in = midir::MidiInput::new(self.device.name()).map_err(|e| e.to_string())?;
            let port = midi_in
                .ports()
                .into_iter()
                .find(|p| midi_in.port_name(p).ok().as_deref() == Some(port_name.as_str()))
                .ok_or_else(|| format!("HW Sync port not found: {port_name}"))?;
            midi_in
                .connect(
                    &port,
                    "clap-hw-sync-in",
                    move |_ts, msg, _| {
                        if msg.is_empty() || is_midi_realtime(msg) || msg[0] >= 0xF8 {
                            return;
                        }
                        if let Some(pkt) = HwIngestPacket::from_slice(msg) {
                            if tx.push(pkt).is_ok() {
                                if let Ok(guard) = thread_ref.lock() {
                                    if let Some(t) = guard.as_ref() {
                                        t.unpark();
                                    }
                                }
                            }
                        }
                    },
                    (),
                )
                .map_err(|e| e.to_string())
        })();

        match res {
            Ok(conn) => {
                self.midir_conn = Some(conn);
                self.midir_ingest_rx = Some(rx);
                if let Ok(mut guard) = self.hw_sync_config.lock() {
                    guard.last_error = None;
                }
            }
            Err(err) => {
                if let Ok(mut guard) = self.hw_sync_config.lock() {
                    guard.last_error = Some(err);
                }
            }
        }
    }

    fn process_hw_packet(
        &mut self,
        pkt: HwIngestPacket,
        hw_sync_enabled: bool,
        hw_ingested_state: &mut Option<HwIngestSnapshot<D::State, D::ParamId>>,
    ) {
        const HW_BULK_TIMEOUT: Duration = Duration::from_secs(2);
        let raw = pkt.as_slice();
        if raw.is_empty() || is_midi_realtime(raw) || raw[0] >= 0xF8 {
            return;
        }
        // Always allow SysEx (e.g. manual Pull from Hardware Bulk Dumps);
        // gate live CC / Program Change mirroring on `hw_sync_enabled`.
        if raw[0] != 0xF0 && !hw_sync_enabled {
            return;
        }
        if self.in_hw_bulk
            && self
                .bulk_started_at
                .is_some_and(|t| t.elapsed() > HW_BULK_TIMEOUT)
        {
            self.in_hw_bulk = false;
            self.bulk_started_at = None;
        }
        if !self.in_hw_bulk {
            if let Ok(guard) = self.shared_scenes.lock() {
                self.hw_ingest_state = guard.live_state.clone();
            }
        }
        match self
            .device
            .ingest_hardware_midi(&mut self.hw_ingest_state, 0, raw)
        {
            IngestOutcome::Partial => {
                if !self.in_hw_bulk {
                    self.bulk_started_at = Some(Instant::now());
                }
                self.in_hw_bulk = true;
            }
            IngestOutcome::StateChanged {
                touched_param,
                request_pull,
            } => {
                self.in_hw_bulk = false;
                self.bulk_started_at = None;
                let now = Instant::now();
                if request_pull {
                    self.pending_pull_deadline = Some(now + Duration::from_millis(150));
                }
                if let Ok(mut guard) = self.shared_scenes.lock() {
                    guard.live_state = self.hw_ingest_state.clone();
                    guard.active_scene = None;
                    guard.last_hw_activity = Some(now);
                    if let Some(ref p) = touched_param {
                        guard.last_hw_touched = Some((p.clone(), now));
                    }
                    *hw_ingested_state =
                        Some((guard.live_state.clone(), guard.scenes.clone(), touched_param));
                }
            }
            IngestOutcome::Ignored => {}
        }
    }
    fn drain_returned_boxes(&mut self) -> bool {
        let mut dropped = false;
        while let Ok(old_state) = self.worker_drop_rx.pop() {
            drop(old_state);
            dropped = true;
        }
        dropped
    }

    fn push_to_audio(&mut self, msg: UiToAudio<D>) -> bool {
        let mut pending = msg;
        loop {
            self.drain_returned_boxes();
            match self.worker_to_audio_tx.push(pending) {
                Ok(()) => return true,
                Err(rtrb::PushError::Full(returned)) => {
                    if self.stop.load(Ordering::Acquire) {
                        return false;
                    }
                    pending = returned;
                    thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    fn drain_once(&mut self) -> bool {
        let mut handled_any = self.drain_returned_boxes();

        // Apply any RT Macro automation / MIDI Learn parameter updates onto
        // `shared_scenes.live_state` BEFORE diffing any pending scene recalls.
        let mut discard_q = OutboundQueue::new(0);
        let mut param_updates: Vec<(D::ParamId, f32)> = Vec::new();
        while let Ok(upd) = self.worker_param_rx.pop() {
            param_updates.push(upd);
        }
        if !param_updates.is_empty() {
            if let Ok(mut guard) = self.shared_scenes.lock() {
                for (param, norm) in param_updates {
                    self.device
                        .set_param_norm(&mut guard.live_state, &param, norm, &mut discard_q);
                    discard_q.clear();
                }
                guard.active_scene = None;
            }
            handled_any = true;
        }

        self.sync_midir_connection();

        // Process incoming hardware SysEx / front-panel CCs on the control worker
        // WITHOUT echoing any Parameter Change / Bulk Dump back to hardware.
        let hw_sync_enabled = self.persist_sync.hw_sync_enabled.load(Ordering::Acquire);
        let mut hw_ingested_state: Option<HwIngestSnapshot<D::State, D::ParamId>> = None;
        while let Ok(pkt) = self.hw_ingest_rx.pop() {
            handled_any = true;
            self.process_hw_packet(pkt, hw_sync_enabled, &mut hw_ingested_state);
        }
        while let Some(pkt) = self
            .midir_ingest_rx
            .as_mut()
            .and_then(|rx| rx.pop().ok())
        {
            handled_any = true;
            self.process_hw_packet(pkt, hw_sync_enabled, &mut hw_ingested_state);
        }
        if let Some((next_state, scenes_snapshot, touched_param)) = hw_ingested_state {
            let active_ch = self.device.active_part_channel(&next_state);
            let (muted, soloed) = self.device.stem_gate_masks(&next_state);
            let mut gate = StemGate::new();
            gate.set_masks(muted, soloed);
            self.persist_sync.store_active_part_channel(active_ch);
            self.persist_sync.store_stem_gate(gate);

            // Sync state snapshot to audio thread WITHOUT enqueuing any outbound MIDI!
            let pushed = self.push_to_audio(UiToAudio::SyncState(Box::new(next_state.clone())));
            if let Some(p) = touched_param {
                let _ = self.push_to_audio(UiToAudio::UnlatchParam(p));
            } else {
                let _ = self.push_to_audio(UiToAudio::UnlatchAll);
            }

            let existing_json = self.params.state_json.read_clone();
            let mut persisted = serde_json::from_str::<HostPersistedState<D>>(&existing_json)
                .unwrap_or_else(|_| {
                    HostPersistedState::for_device(&self.device, next_state.clone())
                });
            persisted.device_state = next_state;
            persisted.active_scene = None;
            persisted.scenes = scenes_snapshot;
            if let Ok(json) = serde_json::to_string(&persisted) {
                self.params.state_json.write_from_ui(json);
            }

            if pushed {
                self.persist_sync
                    .hw_ingest_gen
                    .fetch_add(1, Ordering::Release);
                self.repaint_notifier.request_repaint();
            }
        }

        // Fire debounced Dump Request if Program Change triggered `request_pull == true`
        if self
            .pending_pull_deadline
            .is_some_and(|d| Instant::now() >= d)
        {
            self.pending_pull_deadline = None;
            let live_state = self
                .shared_scenes
                .lock()
                .map(|g| g.live_state.clone())
                .ok();
            if let Some(st) = live_state {
                let mut pull_q = OutboundQueue::new(0);
                self.device.request_hardware_state(&st, &mut pull_q);
                for pkt in pull_q.drain_all_ordered() {
                    let min_post = pkt.post_delay_us.div_ceil(1_000);
                    let _ = self.push_to_audio(UiToAudio::Outbound {
                        packet: pkt,
                        ordered: !pkt.is_sysex,
                        min_post_cooldown_ms: min_post,
                    });
                }
            }
            handled_any = true;
        }

        while let Ok(slot) = self.scene_req_rx.pop() {
            let recalled = {
                let Ok(mut guard) = self.shared_scenes.lock() else {
                    continue;
                };
                let idx = usize::from(slot);
                let Some(Some(scene)) = guard.scenes.get(idx) else {
                    continue;
                };
                let next_state = scene.state.clone();
                let scene_name = scene.name.clone();
                let scenes_snapshot = guard.scenes.clone();
                let old_state = std::mem::replace(&mut guard.live_state, next_state.clone());
                guard.active_scene = Some(slot);
                guard.last_recalled_name = scene_name.clone();
                Some((old_state, next_state, scene_name, scenes_snapshot))
            };

            if let Some((old_state, mut next_state, scene_name, scenes_snapshot)) = recalled {
                let mut diff_q = OutboundQueue::new(0);
                self.device.diff_states(&old_state, &next_state, &mut diff_q);
                self.device
                    .on_scene_recalled(&old_state, &mut next_state, &scene_name, &mut diff_q);
                if let Ok(mut guard) = self.shared_scenes.lock() {
                    guard.live_state = next_state.clone();
                }
                let ordered_pkts = diff_q.drain_all_ordered();
                let pkt_count = ordered_pkts.len();
                if let Ok(mut guard) = self.shared_scenes.lock() {
                    guard.last_diff_count = pkt_count;
                }

                // Update lock-free routing atomics (active part channel & StemGate)
                let active_ch = self.device.active_part_channel(&next_state);
                let (muted, soloed) = self.device.stem_gate_masks(&next_state);
                let mut gate = StemGate::new();
                gate.set_masks(muted, soloed);
                self.persist_sync.store_active_part_channel(active_ch);
                self.persist_sync.store_stem_gate(gate);

                let mut sent_all = true;
                for pkt in ordered_pkts {
                    let min_post = pkt.post_delay_us.div_ceil(1_000);
                    if !self.push_to_audio(UiToAudio::Outbound {
                        packet: pkt,
                        ordered: !pkt.is_sysex,
                        min_post_cooldown_ms: min_post,
                    }) {
                        sent_all = false;
                        break;
                    }
                }
                if sent_all {
                    let pushed_state =
                        self.push_to_audio(UiToAudio::SyncState(Box::new(next_state.clone())));
                    let _ = self.push_to_audio(UiToAudio::UnlatchAll);

                    // Mirror recalled state into `params.state_json` so DAW project saves
                    // while the editor is closed preserve one-shot MIDI PC/CC scene recalls.
                    let existing_json = self.params.state_json.read_clone();
                    let mut persisted = serde_json::from_str::<HostPersistedState<D>>(&existing_json)
                        .unwrap_or_else(|_| {
                            HostPersistedState::for_device(&self.device, next_state.clone())
                        });
                    persisted.device_state = next_state;
                    persisted.active_scene = Some(slot);
                    persisted.scenes = scenes_snapshot;
                    if let Ok(json) = serde_json::to_string(&persisted) {
                        self.params.state_json.write_from_ui(json);
                    }

                    if pushed_state {
                        self.persist_sync
                            .worker_recall_gen
                            .fetch_add(1, Ordering::Release);
                        self.repaint_notifier.request_repaint();
                    }
                }
                handled_any = true;
            }
        }
        handled_any
    }
}

/// Lock-free atomic state shared between GUI / `activate()` and RT `process()`.
struct SharedPersistSync {
    /// Incremented whenever `activate()` applies a host-loaded state so GUI reloads it.
    applied_host_gen: AtomicU64,
    /// Incremented whenever the background scene worker recalls a scene so GUI mirrors it.
    worker_recall_gen: AtomicU64,
    /// Incremented whenever the control worker ingests hardware MIDI/SysEx into `live_state`.
    hw_ingest_gen: AtomicU64,
    /// Active part's 0-indexed MIDI channel (`0..=15`, or `0xFF` when OFF).
    active_part_channel: AtomicU8,
    /// Packed 16 mute + 16 solo channel bits (`StemGate::to_atomic_bits`).
    stem_gate_bits: AtomicU32,
    /// Packed Follow-Active-Part config (`InputRouter::config_to_atomic_bits`).
    follow_config_bits: AtomicU16,
    /// Host transport tempo (`f64::to_bits`, fallback `120.0`).
    host_bpm_bits: AtomicU64,
    /// Whether Live Hardware Sync Mode is enabled.
    hw_sync_enabled: AtomicBool,
    /// Whether Host Track MIDI Input should consume recognized hardware CCs/PCs.
    hw_sync_use_host_track_in: AtomicBool,
    /// Lock-free wire telemetry snapshot published from `process()`.
    telem_bps: AtomicU32,
    telem_peak_bps: AtomicU32,
    telem_pending_sysex: AtomicU32,
    telem_held_voices: AtomicU32,
    telem_channel_led: [AtomicU8; 16],
    telem_last_note: AtomicU8,
    /// Packed lock-free snapshots for the 4 software modulator lanes.
    mod_lane_packed: [AtomicU64; NUM_MOD_LANES],
}

impl SharedPersistSync {
    fn new(active_part_ch: Option<u8>, stem_gate: StemGate) -> Self {
        Self {
            applied_host_gen: AtomicU64::new(0),
            worker_recall_gen: AtomicU64::new(0),
            hw_ingest_gen: AtomicU64::new(0),
            active_part_channel: AtomicU8::new(active_part_ch.unwrap_or(0xFF)),
            stem_gate_bits: AtomicU32::new(stem_gate.to_atomic_bits()),
            follow_config_bits: AtomicU16::new(InputRouter::new().config_to_atomic_bits()),
            host_bpm_bits: AtomicU64::new(120.0f64.to_bits()),
            hw_sync_enabled: AtomicBool::new(false),
            hw_sync_use_host_track_in: AtomicBool::new(false),
            telem_bps: AtomicU32::new(0),
            telem_peak_bps: AtomicU32::new(0),
            telem_pending_sysex: AtomicU32::new(0),
            telem_held_voices: AtomicU32::new(0),
            telem_channel_led: std::array::from_fn(|_| AtomicU8::new(0)),
            telem_last_note: AtomicU8::new(0xFF),
            mod_lane_packed: std::array::from_fn(|_| AtomicU64::new(0)),
        }
    }

    #[inline]
    fn publish_modulator_snapshot(&self, snap: &ModulatorSnapshot) {
        for (dst, &lane) in self.mod_lane_packed.iter().zip(snap.lanes.iter()) {
            dst.store(lane.pack_u64(), Ordering::Relaxed);
        }
    }

    #[inline]
    fn load_modulator_snapshot(&self) -> ModulatorSnapshot {
        ModulatorSnapshot {
            lanes: std::array::from_fn(|i| {
                ModLaneSnapshot::unpack_u64(self.mod_lane_packed[i].load(Ordering::Relaxed))
            }),
        }
    }

    #[inline]
    fn store_host_bpm(&self, bpm: f64) {
        let safe = if bpm.is_finite() && bpm > 0.0 {
            bpm
        } else {
            120.0
        };
        self.host_bpm_bits.store(safe.to_bits(), Ordering::Relaxed);
    }

    #[inline]
    fn load_host_bpm(&self) -> f64 {
        let bpm = f64::from_bits(self.host_bpm_bits.load(Ordering::Relaxed));
        if bpm.is_finite() && bpm > 0.0 {
            bpm
        } else {
            120.0
        }
    }

    #[inline]
    fn publish_telemetry(&self, snap: &TelemetrySnapshot) {
        self.telem_bps.store(snap.bytes_per_sec, Ordering::Relaxed);
        self.telem_peak_bps
            .store(snap.peak_bytes_per_sec, Ordering::Relaxed);
        self.telem_pending_sysex
            .store(u32::from(snap.pending_sysex), Ordering::Relaxed);
        self.telem_held_voices
            .store(u32::from(snap.total_held_voices), Ordering::Relaxed);
        for (dst, &led) in self.telem_channel_led.iter().zip(snap.channel_led.iter()) {
            let q = (led.clamp(0.0, 1.0) * 255.0).round() as u8;
            dst.store(q, Ordering::Relaxed);
        }
        self.telem_last_note.store(
            snap.last_note.filter(|&n| n < 128).unwrap_or(0xFF),
            Ordering::Relaxed,
        );
    }

    #[inline]
    fn load_telemetry(&self) -> TelemetrySnapshot {
        let bytes_per_sec = self.telem_bps.load(Ordering::Relaxed);
        let peak_bytes_per_sec = self.telem_peak_bps.load(Ordering::Relaxed);
        let pending_sysex = self
            .telem_pending_sysex
            .load(Ordering::Relaxed)
            .min(u32::from(u16::MAX)) as u16;
        let total_held_voices = self
            .telem_held_voices
            .load(Ordering::Relaxed)
            .min(u32::from(u16::MAX)) as u16;
        let channel_led = std::array::from_fn(|i| {
            f32::from(self.telem_channel_led[i].load(Ordering::Relaxed)) / 255.0
        });
        let last_note_raw = self.telem_last_note.load(Ordering::Relaxed);
        let last_note = if last_note_raw < 128 {
            Some(last_note_raw)
        } else {
            None
        };
        TelemetrySnapshot {
            bytes_per_sec,
            peak_bytes_per_sec,
            utilization: (bytes_per_sec as f32) / (DIN_MIDI_MAX_BYTES_PER_SEC as f32),
            pending_sysex,
            total_held_voices,
            channel_led,
            last_note,
        }
    }

    #[inline]
    fn store_active_part_channel(&self, ch: Option<u8>) {
        self.active_part_channel
            .store(ch.filter(|&c| c < 16).unwrap_or(0xFF), Ordering::Release);
    }

    #[inline]
    fn load_active_part_channel(&self) -> Option<u8> {
        let v = self.active_part_channel.load(Ordering::Acquire);
        (v < 16).then_some(v)
    }

    #[inline]
    fn store_stem_gate(&self, gate: StemGate) {
        self.stem_gate_bits
            .store(gate.to_atomic_bits(), Ordering::Release);
    }

    #[inline]
    fn load_stem_gate(&self) -> StemGate {
        StemGate::from_atomic_bits(self.stem_gate_bits.load(Ordering::Acquire))
    }

    #[inline]
    fn store_follow_enabled(&self, enabled: bool) {
        let prev = self.follow_config_bits.load(Ordering::Acquire);
        let next = if enabled {
            prev | 0x0100
        } else {
            prev & !0x0100
        };
        self.follow_config_bits.store(next, Ordering::Release);
    }
}

// ---------------------------------------------------------------------------
// Generic CLAP Plugin Shell
// ---------------------------------------------------------------------------

/// Reusable CLAP-only hardware MIDI synthesizer controller plugin.
pub struct MidiHostClap<D, U>
where
    D: SynthDevice + 'static,
    U: SynthUi<D> + Default + Send + 'static,
{
    device: D,
    params: Arc<HostClapParams>,
    repaint_notifier: RepaintNotifier,
    persist_sync: Arc<SharedPersistSync>,

    // Audio-thread-only realtime state (zero mutexes, pre-allocated)
    audio_state: D::State,
    audio_learn: MidiLearnEngine<D::ParamId>,
    audio_queue: OutboundQueue,
    audio_active_tab: u8,
    sample_rate_hz: f64,
    last_macros: [f32; 8],
    last_scene_select: i32,
    audio_scene_trigger: SceneTriggerConfig,
    audio_scene_populated: [bool; NUM_SCENE_SLOTS],
    audio_router: InputRouter,
    audio_audition: AuditionScheduler,
    audio_modulator: SoftwareModulatorEngine,
    audio_telemetry: WireTelemetry,
    audio_voices: VoiceActivityTracker,
    audio_last_active_ch: Option<u8>,
    audio_applied_host_gen: u64,
    from_gui_rx: rtrb::Consumer<UiToAudio<D>>,
    from_worker_rx: rtrb::Consumer<UiToAudio<D>>,
    to_gui_tx: rtrb::Producer<AudioToUi<D>>,
    scene_req_tx: rtrb::Producer<u8>,
    hw_ingest_tx: rtrb::Producer<HwIngestPacket>,
    worker_param_tx: rtrb::Producer<(D::ParamId, f32)>,
    worker_drop_tx: rtrb::Producer<Box<D::State>>,

    // Non-RT background scene worker (lazily spawned in activate_host(), joined in Drop)
    shared_scenes: Arc<Mutex<SharedScenes<D::State, D::ParamId>>>,
    hw_sync_config: Arc<Mutex<HwSyncPortConfig>>,
    worker_self_thread: Arc<Mutex<Option<Thread>>>,
    worker_parts: Option<SceneWorkerParts<D>>,
    worker_stop: Arc<AtomicBool>,
    worker_thread: Option<Thread>,
    worker_handle: Option<JoinHandle<()>>,

    // Transferred once into `create_egui_editor`
    initial_editor: Option<MidiHostEditor<D, U>>,
    _ui_marker: PhantomData<U>,
}

impl<D, U> Drop for MidiHostClap<D, U>
where
    D: SynthDevice + 'static,
    U: SynthUi<D> + Default + Send + 'static,
{
    fn drop(&mut self) {
        self.worker_stop.store(true, Ordering::Release);
        if let Some(t) = self.worker_thread.take() {
            t.unpark();
        }
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }
}

impl<D, U> Default for MidiHostClap<D, U>
where
    D: ClapDeviceInfo,
    U: SynthUi<D> + Default + Send + 'static,
{
    fn default() -> Self {
        Self::new(D::default())
    }
}

impl<D, U> MidiHostClap<D, U>
where
    D: SynthDevice + Default + 'static,
    U: SynthUi<D> + Default + Send + 'static,
{
    /// Constructs a new CLAP plugin shell around `device`.
    pub fn new(device: D) -> Self {
        let params = Arc::new(HostClapParams::default());
        let repaint_notifier = RepaintNotifier::new();

        let (to_audio_tx, from_gui_rx) = rtrb::RingBuffer::new(UI_TO_AUDIO_CAPACITY);
        let (worker_to_audio_tx, from_worker_rx) = rtrb::RingBuffer::new(UI_TO_AUDIO_CAPACITY);
        let (to_gui_tx, from_audio_rx) = rtrb::RingBuffer::new(AUDIO_TO_UI_CAPACITY);
        let (scene_req_tx, scene_req_rx) = rtrb::RingBuffer::new(64);
        let (hw_ingest_tx, hw_ingest_rx) = rtrb::RingBuffer::new(256);
        let (worker_param_tx, worker_param_rx) = rtrb::RingBuffer::new(256);
        let (worker_drop_tx, worker_drop_rx) = rtrb::RingBuffer::new(64);
        let worker_stop = Arc::new(AtomicBool::new(false));

        let default_persisted = HostPersistedState::for_device(&device, D::State::default());
        let cooldown = default_persisted.sysex_cooldown_ms;
        let default_auto_sync = default_persisted.auto_sync_on_load;
        let default_scene_trigger = default_persisted.scene_trigger;
        let default_scene_populated = default_persisted.scene_populated_flags();
        let default_modulators = default_persisted.modulators;
        let default_active_ch = device.active_part_channel(&default_persisted.device_state);
        let (def_muted, def_soloed) = device.stem_gate_masks(&default_persisted.device_state);
        let mut default_gate = StemGate::new();
        default_gate.set_masks(def_muted, def_soloed);
        let persist_sync = Arc::new(SharedPersistSync::new(default_active_ch, default_gate));
        let shared_scenes = Arc::new(Mutex::new(SharedScenes::new(
            default_persisted.scenes.clone(),
            default_persisted.device_state.clone(),
        )));
        let hw_sync_config = Arc::new(Mutex::new(HwSyncPortConfig::default()));
        let worker_self_thread = Arc::new(Mutex::new(None));
        let worker_parts = SceneWorkerParts {
            device: D::default(),
            params: Arc::clone(&params),
            shared_scenes: Arc::clone(&shared_scenes),
            persist_sync: Arc::clone(&persist_sync),
            hw_sync_config: Arc::clone(&hw_sync_config),
            applied_hw_port_gen: 0,
            midir_conn: None,
            midir_ingest_rx: None,
            pending_pull_deadline: None,
            self_thread: Arc::clone(&worker_self_thread),
            repaint_notifier: repaint_notifier.clone(),
            stop: Arc::clone(&worker_stop),
            scene_req_rx,
            hw_ingest_rx,
            worker_param_rx,
            worker_drop_rx,
            worker_to_audio_tx,
            hw_ingest_state: default_persisted.device_state.clone(),
            in_hw_bulk: false,
            bulk_started_at: None,
        };

        let mut audio_learn = MidiLearnEngine::new(default_persisted.midi_learn.clone());
        audio_learn.enable_rt_fixed_capacity(AUDIO_LEARN_PREALLOC_CAP);

        let audio_queue = OutboundQueue::with_fixed_capacity(
            cooldown,
            AUDIO_CHANNEL_QUEUE_CAP,
            AUDIO_SYSEX_QUEUE_CAP,
        );

        let slug: String = device
            .name()
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();

        let editor_app = MidiHostEditor {
            device: D::default(),
            device_ui: U::default(),
            params: Arc::clone(&params),
            persist_sync: Arc::clone(&persist_sync),
            shared_scenes: Arc::clone(&shared_scenes),
            hw_sync_config: Arc::clone(&hw_sync_config),
            seen_host_gen: 0,
            seen_worker_recall_gen: 0,
            seen_hw_ingest_gen: 0,
            persisted: default_persisted.clone(),
            learn: MidiLearnEngine::new(default_persisted.midi_learn),
            toolbar: HostToolbarState::for_device_slug(&slug),
            session: HostSessionState::new(),
            status_text: "CLAP Ready — route track MIDI output to hardware synth".to_string(),
            last_tab_id: 0,
            last_armed: None,
            last_cooldown_ms: cooldown,
            last_bank_enabled: true,
            last_auto_sync_on_load: default_auto_sync,
            last_scene_trigger: default_scene_trigger,
            last_scene_populated: default_scene_populated,
            last_modulators: default_modulators,
            hw_in_ports: Vec::new(),
            hw_ports_scanned: false,
            to_audio_tx,
            from_audio_rx,
            open_gui_ctx: None,
        };

        let last_macros = params.macro_values();
        let last_scene_select = params.scene_select.value();

        Self {
            device,
            params,
            repaint_notifier,
            persist_sync,
            audio_state: D::State::default(),
            audio_learn,
            audio_queue,
            audio_active_tab: 0,
            sample_rate_hz: 44_100.0,
            last_macros,
            last_scene_select,
            audio_scene_trigger: SceneTriggerConfig::default(),
            audio_scene_populated: [false; NUM_SCENE_SLOTS],
            audio_router: InputRouter::new(),
            audio_audition: AuditionScheduler::new(),
            audio_modulator: SoftwareModulatorEngine::new(default_modulators),
            audio_telemetry: WireTelemetry::new(),
            audio_voices: VoiceActivityTracker::new(),
            audio_last_active_ch: default_active_ch,
            audio_applied_host_gen: 0,
            from_gui_rx,
            from_worker_rx,
            to_gui_tx,
            scene_req_tx,
            hw_ingest_tx,
            worker_param_tx,
            worker_drop_tx,
            shared_scenes,
            hw_sync_config,
            worker_self_thread,
            worker_parts: Some(worker_parts),
            worker_stop,
            worker_thread: None,
            worker_handle: None,
            initial_editor: Some(editor_app),
            _ui_marker: PhantomData,
        }
    }

    /// Spawns the non-RT scene worker thread lazily (called from `activate_host()`).
    fn ensure_scene_worker_started(&mut self) {
        if self.worker_handle.is_some() {
            return;
        }
        let Some(mut parts) = self.worker_parts.take() else {
            return;
        };
        let stop = Arc::clone(&self.worker_stop);
        let thread_slot = Arc::clone(&self.worker_self_thread);
        let handle = thread::Builder::new()
            .name("soundeasel-scene-worker".to_string())
            .spawn(move || {
                if let Ok(mut guard) = thread_slot.lock() {
                    *guard = Some(thread::current());
                }
                while !stop.load(Ordering::Acquire) {
                    if !parts.drain_once() {
                        thread::park_timeout(Duration::from_millis(5));
                    }
                }
            });
        if let Ok(h) = handle {
            self.worker_thread = Some(h.thread().clone());
            self.worker_handle = Some(h);
        }
    }

    /// Synchronous test helper to process pending scene-worker recalls when `activate_host()`
    /// was not called to spawn the background thread.
    #[cfg(test)]
    fn drain_scene_worker_once(&mut self) -> bool {
        if let Some(parts) = self.worker_parts.as_mut() {
            parts.drain_once()
        } else {
            false
        }
    }

    /// Restores `HostPersistedState<D>` from `params.state_json` if the host
    /// loaded state via `PersistentField::set()`, then queues a hardware reset +
    /// paced `sync_diff()` dump. Called only from non-RT `activate()`.
    fn restore_state_from_params_if_needed(&mut self) -> bool {
        let host_gen = self.params.state_json.host_load_gen();
        if host_gen == self.audio_applied_host_gen {
            return false;
        }
        let json = self.params.state_json.read_clone();
        self.audio_applied_host_gen = host_gen;
        self.persist_sync
            .applied_host_gen
            .store(host_gen, Ordering::Release);

        if json.trim().is_empty() {
            return false;
        }
        let Ok(mut loaded) = serde_json::from_str::<HostPersistedState<D>>(&json) else {
            return false;
        };
        loaded.sanitize_for_device(&self.device);

        self.audio_scene_trigger = loaded.scene_trigger;
        self.audio_scene_populated = loaded.scene_populated_flags();
        self.audio_modulator.set_configs(loaded.modulators);
        let hw_sync_enabled = loaded.hardware_sync_enabled;
        let hw_port_name = loaded.hardware_monitor_port_name.clone();
        self.persist_sync
            .hw_sync_enabled
            .store(hw_sync_enabled, Ordering::Release);
        self.persist_sync.hw_sync_use_host_track_in.store(
            hw_sync_enabled && hw_port_name.is_none(),
            Ordering::Release,
        );
        if let Ok(mut cfg) = self.hw_sync_config.lock() {
            cfg.enabled = hw_sync_enabled;
            cfg.port_name = hw_port_name;
            cfg.gen = cfg.gen.wrapping_add(1);
        }
        if let Ok(mut guard) = self.shared_scenes.lock() {
            guard.scenes = loaded.scenes.clone();
            guard.live_state = loaded.device_state.clone();
            guard.active_scene = loaded.active_scene;
        }
        self.audio_state = loaded.device_state;
        let active_ch = self.device.active_part_channel(&self.audio_state);
        let (muted, soloed) = self.device.stem_gate_masks(&self.audio_state);
        let mut gate = StemGate::new();
        gate.set_masks(muted, soloed);
        self.persist_sync.store_active_part_channel(active_ch);
        self.persist_sync.store_stem_gate(gate);
        self.audio_last_active_ch = active_ch;
        self.audio_learn.replace_table(loaded.midi_learn);
        self.audio_learn
            .enable_rt_fixed_capacity(AUDIO_LEARN_PREALLOC_CAP);
        self.audio_queue.set_cooldown_ms(loaded.sysex_cooldown_ms);
        self.audio_queue.clear();
        if loaded.auto_sync_on_load {
            // Reset hardware before diff sync so factory-default fields clear stale hardware values
            self.device
                .reset_messages(&self.audio_state, &mut self.audio_queue);
            self.device
                .sync_hardware(&self.audio_state, &mut self.audio_queue);
        }
        if hw_sync_enabled {
            self.device
                .set_hardware_sync_mode(&self.audio_state, true, &mut self.audio_queue);
        }
        self.last_macros = self.params.macro_values();
        self.last_scene_select = self.params.scene_select.value();
        self.repaint_notifier.request_repaint();
        true
    }

    /// Realtime-safe core event + macro + paced-SysEx step used by `process()`
    /// and directly exercised by unit tests.
    ///
    /// Guarantees:
    /// - Zero heap allocations and zero heap deallocations (`Box` returns wait
    ///   when `to_gui_tx` is full instead of dropping on the audio thread).
    /// - Strictly monotonic sample timestamps across all emitted `NoteEvent`s.
    #[cfg(test)]
    fn process_rt_step<Io: EventIo>(
        &mut self,
        num_samples: u32,
        inner_io: &mut Io,
    ) -> ProcessStatus {
        self.process_rt_step_with_transport(num_samples, TransportInfo::default(), inner_io)
    }

    fn process_rt_step_with_transport<Io: EventIo>(
        &mut self,
        num_samples: u32,
        transport: TransportInfo,
        inner_io: &mut Io,
    ) -> ProcessStatus {
        let mut need_repaint = false;

        let block_us = if num_samples > 0
            && self.sample_rate_hz.is_finite()
            && self.sample_rate_hz > 0.0
        {
            ((f64::from(num_samples) * 1_000_000.0) / self.sample_rate_hz).round() as u64
        } else {
            0
        };
        if block_us > 0 {
            self.audio_telemetry.advance_us(block_us);
            self.audio_voices.decay_us(block_us);
        }

        let mut io = TelemetryEventIo {
            inner: inner_io,
            telemetry: &mut self.audio_telemetry,
            voices: &mut self.audio_voices,
            sent_any: false,
        };

        // If host called `state.load()` while active, wake GUI once to reload & resync
        let host_gen = self.params.state_json.host_load_gen();
        if host_gen != self.audio_applied_host_gen
            && host_gen != self.persist_sync.applied_host_gen.load(Ordering::Acquire)
        {
            need_repaint = true;
        }

        // 1. Drain lock-free UI -> Audio AND Scene-Worker -> Audio SPSC ring buffers.
        //    Never pop a heap-carrying swap message unless the corresponding non-RT return
        //    ring has room to drop the old Box off the audio thread (zero RT `free()`).
        //    `from_worker_rx` returns old Boxes to `worker_drop_tx` so closed-GUI scene
        //    recalls never stall when `to_gui_tx` fills up.
        for ring_idx in 0..2 {
            loop {
                let rx = if ring_idx == 0 {
                    &mut self.from_gui_rx
                } else {
                    &mut self.from_worker_rx
                };
                let Ok(peeked) = rx.peek() else {
                    break;
                };
                let return_full = match peeked {
                    UiToAudio::SyncState(_) => {
                        if ring_idx == 0 {
                            self.to_gui_tx.is_full()
                        } else {
                            self.worker_drop_tx.is_full()
                        }
                    }
                    UiToAudio::SyncLearnTable(_) => self.to_gui_tx.is_full(),
                    _ => false,
                };
                if return_full {
                    break;
                }
                let Ok(msg) = rx.pop() else {
                    break;
                };
                match msg {
                    UiToAudio::Outbound {
                        packet,
                        ordered,
                        min_post_cooldown_ms,
                    } => {
                        if min_post_cooldown_ms > 0 {
                            self.audio_queue
                                .push_sysex_with_min_cooldown(packet, min_post_cooldown_ms);
                        } else if ordered {
                            self.audio_queue.push_ordered(packet);
                        } else {
                            self.audio_queue.push(packet);
                        }
                    }
                    UiToAudio::ClearQueue => {
                        self.audio_queue.clear();
                    }
                    UiToAudio::SetCooldownMs(ms) => {
                        self.audio_queue.set_cooldown_ms(ms);
                    }
                    UiToAudio::SetActiveTab(tab) => {
                        self.audio_active_tab = tab;
                        self.audio_learn.unlatch_context_bank();
                        self.last_macros = self.params.macro_values();
                    }
                    UiToAudio::UnlatchAll => {
                        self.audio_learn.unlatch_all();
                    }
                    UiToAudio::UnlatchContextBank => {
                        self.audio_learn.unlatch_context_bank();
                    }
                    UiToAudio::UnlatchParam(param) => {
                        self.audio_learn.unlatch_param_in_context(
                            &self.device,
                            &self.audio_state,
                            self.audio_active_tab,
                            &param,
                        );
                    }
                    UiToAudio::ArmLearn(param) => {
                        self.audio_learn.arm_learn(param);
                    }
                    UiToAudio::CancelLearn => {
                        self.audio_learn.cancel_learn();
                    }
                    UiToAudio::SetContextBankEnabled(enabled) => {
                        self.audio_learn.table.context_bank_enabled = enabled;
                        self.audio_learn.unlatch_context_bank();
                    }
                    UiToAudio::ClearParamBinding(param) => {
                        self.audio_learn.clear_param(&param);
                    }
                    UiToAudio::SyncState(mut boxed_state) => {
                        std::mem::swap(&mut self.audio_state, &mut *boxed_state);
                        if ring_idx == 0 {
                            // Guaranteed slot available from check above -> old Box dropped on GUI thread
                            let _ = self.to_gui_tx.push(AudioToUi::DropOldState(boxed_state));
                            self.audio_applied_host_gen = self.params.state_json.host_load_gen();
                        } else {
                            // Guaranteed slot available from check above -> old Box dropped on worker thread
                            let _ = self.worker_drop_tx.push(boxed_state);
                            if let Some(t) = &self.worker_thread {
                                t.unpark();
                            }
                        }
                    }
                    UiToAudio::SyncLearnTable(mut boxed_table) => {
                        std::mem::swap(&mut self.audio_learn.table, &mut *boxed_table);
                        self.audio_learn.unlatch_all();
                        let _ = self.to_gui_tx.push(AudioToUi::DropOldTable(boxed_table));
                    }
                    UiToAudio::SyncSceneMeta { trigger, populated } => {
                        self.audio_scene_trigger = trigger;
                        self.audio_scene_populated = populated;
                    }
                    UiToAudio::Audition(req) => {
                        self.audio_audition.trigger_request(req, &mut self.audio_queue);
                    }
                    UiToAudio::ResetRoutingAndAudition => {
                        self.audio_audition.clear();
                        self.audio_router.reset_active_tracking();
                    }
                    UiToAudio::SyncModulators(cfgs) => {
                        self.audio_modulator.set_configs(cfgs);
                    }
                }
            }
        }

        // 1a. Lock-free atomic refresh of Follow-Active-Part, active part channel, and StemGate
        let port_for_sustain = self.device.output_port(&self.audio_state);
        {
            let queue = &mut self.audio_queue;
            self.audio_router.apply_config_atomic_bits_releasing(
                self.persist_sync.follow_config_bits.load(Ordering::Acquire),
                |rel| {
                    queue.push(OutboundPacket::channel(port_for_sustain, rel));
                },
            );
        }
        let active_part_ch = self.persist_sync.load_active_part_channel();
        let stem_gate = self.persist_sync.load_stem_gate();
        if active_part_ch != self.audio_last_active_ch {
            self.audio_last_active_ch = active_part_ch;
            let queue = &mut self.audio_queue;
            self.audio_router
                .on_active_part_changed(active_part_ch, |rel| {
                    queue.push(OutboundPacket::channel(port_for_sustain, rel));
                });
        }

        // 1b. Forward CLAP `scene_select` automation changes (1..=16) to the non-RT scene worker
        //     via lock-free `rtrb` (works even when the CLAP editor window is closed!).
        let cur_scene_select = self.params.scene_select.value();
        if cur_scene_select != self.last_scene_select {
            self.last_scene_select = cur_scene_select;
            if (1..=16).contains(&cur_scene_select) {
                let slot = (cur_scene_select - 1) as u8;
                if self.scene_req_tx.push(slot).is_ok() {
                    if let Some(t) = &self.worker_thread {
                        t.unpark();
                    }
                }
            }
        }

        // 2. Detect DAW automation changes on macro_1..macro_8 -> dynamic Context Bank targets
        let cur_macros = self.params.macro_values();
        let mut macro_changed_any = false;
        for (&cur, &last) in cur_macros.iter().zip(self.last_macros.iter()) {
            if (cur - last).abs() > 1e-5 {
                macro_changed_any = true;
                break;
            }
        }
        if macro_changed_any {
            let bank = self
                .device
                .context_bank(&self.audio_state, self.audio_active_tab);
            for i in 0..8 {
                let raw = cur_macros[i];
                if !raw.is_finite() {
                    continue;
                }
                let norm = raw.clamp(0.0, 1.0);
                if (norm - self.last_macros[i]).abs() > 1e-5 {
                    self.last_macros[i] = norm;
                    if let Some(param_id) = bank[i].clone() {
                        self.device.set_param_norm(
                            &mut self.audio_state,
                            &param_id,
                            norm,
                            &mut self.audio_queue,
                        );
                        self.audio_learn.unlatch_param_in_context(
                            &self.device,
                            &self.audio_state,
                            self.audio_active_tab,
                            &param_id,
                        );
                        if !self.worker_param_tx.is_full()
                            && self.worker_param_tx.push((param_id.clone(), norm)).is_ok()
                        {
                            if let Some(t) = &self.worker_thread {
                                t.unpark();
                            }
                        }
                        if !self.to_gui_tx.is_full() {
                            let _ = self.to_gui_tx.push(AudioToUi::ParamNormChanged {
                                param: param_id,
                                norm,
                            });
                        }
                        need_repaint = true;
                    }
                }
            }
        }

        // 3. Interleave incoming NoteEvents with sample-counted outbound pacing so all
        //    emitted events have strictly monotonic timestamps within [0, num_samples).
        let max_timing = num_samples.saturating_sub(1);
        let mut cursor_sample: u32 = 0;

        // Emit any packets already ready at sample 0 before processing events at timing >= 0
        if num_samples > 0 {
            while let Some(pkt) = self.audio_queue.pop_ready() {
                if let Some(ev) = packet_to_note_event(0, &pkt) {
                    io.send_event(ev);
                }
            }
        }

        while let Some(event) = io.next_event() {
            let ev_timing = event.timing().clamp(cursor_sample, max_timing);

            // Advance paced SysEx across [cursor_sample, ev_timing) before handling this event
            if num_samples > 0 && ev_timing > cursor_sample {
                let delta = ev_timing - cursor_sample;
                let base = cursor_sample;
                self.audio_queue.step_audio_block(
                    delta,
                    self.sample_rate_hz,
                    |rel_off, pkt| {
                        let t = (base + rel_off).min(ev_timing);
                        if let Some(ev) = packet_to_note_event(t, &pkt) {
                            io.send_event(ev);
                        }
                    },
                );
                cursor_sample = ev_timing;
            }

            match event {
                NoteEvent::MidiSysEx { message, .. } => {
                    if self.device.supports_hardware_pull() {
                        if let Some(pkt) = HwIngestPacket::from_slice(message.as_slice()) {
                            if self.hw_ingest_tx.push(pkt).is_ok() {
                                if let Some(t) = &self.worker_thread {
                                    t.unpark();
                                }
                            }
                        }
                        // Never echo incoming hardware SysEx back onto MIDI out!
                    } else {
                        io.send_event(event);
                    }
                }
                NoteEvent::MidiProgramChange {
                    channel, program, ..
                } => {
                    let raw_msg = [0xC0 | (channel & 0x0F), program & 0x7F];
                    if let Some(slot) = self.audio_scene_trigger.match_incoming_midi(&raw_msg) {
                        if self.audio_scene_populated[slot] {
                            if self.scene_req_tx.push(slot as u8).is_ok() {
                                if let Some(t) = &self.worker_thread {
                                    t.unpark();
                                }
                            }
                            continue;
                        }
                    }
                    if self.device.supports_hardware_pull()
                        && self
                            .persist_sync
                            .hw_sync_use_host_track_in
                            .load(Ordering::Acquire)
                        && self
                            .device
                            .recognizes_hardware_pc(&self.audio_state, channel, program)
                    {
                        if let Some(pkt) = HwIngestPacket::from_slice(&raw_msg) {
                            if self.hw_ingest_tx.push(pkt).is_ok() {
                                if let Some(t) = &self.worker_thread {
                                    t.unpark();
                                }
                            }
                        }
                        // Consume recognized hardware Program Change so it never loops back out
                        continue;
                    }
                    io.send_event(event);
                }
                NoteEvent::MidiCC {
                    channel,
                    cc,
                    value,
                    ..
                } => {
                    let norm_in = if value.is_finite() {
                        value.clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let raw_val = (norm_in * 127.0).round() as u8;
                    let raw_msg = [0xB0 | (channel & 0x0F), cc & 0x7F, raw_val];
                    if !self.audio_learn.is_armed() {
                        if let Some(slot) = self.audio_scene_trigger.match_incoming_midi(&raw_msg) {
                            if self.audio_scene_populated[slot] {
                                if self.scene_req_tx.push(slot as u8).is_ok() {
                                    if let Some(t) = &self.worker_thread {
                                        t.unpark();
                                    }
                                }
                                continue;
                            }
                        }
                    }
                    let armed_before = self.audio_learn.armed_param().cloned();
                    let target_before = if armed_before.is_none() {
                        self.audio_learn.resolve_cc_target(
                            &self.device,
                            &self.audio_state,
                            self.audio_active_tab,
                            channel,
                            cc,
                        )
                    } else {
                        None
                    };
                    let norm_before = target_before
                        .as_ref()
                        .and_then(|p| self.device.get_param_norm(&self.audio_state, p));
                    let bank_flags_before = self.audio_learn.bank_latched_flags();

                    let action = self.audio_learn.handle_incoming_midi(
                        &self.device,
                        &mut self.audio_state,
                        self.audio_active_tab,
                        &raw_msg,
                        &mut self.audio_queue,
                    );

                    match action {
                        MidiAction::Consumed => {
                            if let Some(bound_param) = armed_before {
                                if !self.audio_learn.is_armed() {
                                    if !self.to_gui_tx.is_full() {
                                        let _ = self.to_gui_tx.push(AudioToUi::LearnBound {
                                            key: MidiBindingKey::channel_cc(channel, cc),
                                            param: bound_param,
                                        });
                                    }
                                    need_repaint = true;
                                }
                            } else if let Some(target_param) = target_before {
                                let bank_flags_after = self.audio_learn.bank_latched_flags();
                                if bank_flags_after != bank_flags_before && !self.to_gui_tx.is_full()
                                {
                                    let _ = self
                                        .to_gui_tx
                                        .push(AudioToUi::BankTakeoverSnapshot(bank_flags_after));
                                    need_repaint = true;
                                }
                                if let Some(key) = self.audio_learn.table.find_by_param(&target_param)
                                {
                                    let latched =
                                        self.audio_learn.explicit_takeover_state(&key).latched;
                                    if !self.to_gui_tx.is_full() {
                                        let _ = self.to_gui_tx.push(AudioToUi::ExplicitLatched {
                                            param: target_param.clone(),
                                            latched,
                                        });
                                    }
                                }
                                let norm_after = self
                                    .device
                                    .get_param_norm(&self.audio_state, &target_param);
                                if norm_after != norm_before {
                                    if let Some(norm) = norm_after {
                                    if !self.worker_param_tx.is_full()
                                        && self
                                            .worker_param_tx
                                            .push((target_param.clone(), norm))
                                            .is_ok()
                                    {
                                        if let Some(t) = &self.worker_thread {
                                            t.unpark();
                                        }
                                    }
                                        if !self.to_gui_tx.is_full() {
                                            let _ =
                                                self.to_gui_tx.push(AudioToUi::ParamNormChanged {
                                                    param: target_param,
                                                    norm,
                                                });
                                        }
                                    }
                                    need_repaint = true;
                                }
                            }

                            // Immediately flush any ready packets generated by this CC at `ev_timing`
                            if num_samples > 0 {
                                while let Some(pkt) = self.audio_queue.pop_ready() {
                                    if let Some(ev) = packet_to_note_event(ev_timing, &pkt) {
                                        io.send_event(ev);
                                    }
                                }
                            }
                        }
                        MidiAction::PassThrough => {
                            if self.device.supports_hardware_pull()
                                && self
                                    .persist_sync
                                    .hw_sync_use_host_track_in
                                    .load(Ordering::Acquire)
                                && self
                                    .device
                                    .recognizes_hardware_cc(&self.audio_state, channel, cc)
                            {
                                if let Some(pkt) = HwIngestPacket::from_slice(&raw_msg) {
                                    if self.hw_ingest_tx.push(pkt).is_ok() {
                                        if let Some(t) = &self.worker_thread {
                                            t.unpark();
                                        }
                                    }
                                }
                                // Consume recognized hardware CC so it never echoes back out
                                continue;
                            }
                            let mut emitted_same = false;
                            let router = &mut self.audio_router;
                            router.route_message(&raw_msg, active_part_ch, |routed| {
                                if stem_gate.allows_message(routed) {
                                    if !emitted_same && routed == raw_msg {
                                        emitted_same = true;
                                        io.send_event(event);
                                    } else if let Some(ev) =
                                        short_midi_to_note_event(ev_timing, routed)
                                    {
                                        io.send_event(ev);
                                    }
                                }
                            });
                        }
                    }
                }
                other => {
                    if let Some((raw, len)) = note_event_to_short_midi(&other) {
                        let raw_slice = &raw[..len];
                        let mut emitted_same = false;
                        let modulator = &mut self.audio_modulator;
                        self.audio_router
                            .route_message(raw_slice, active_part_ch, |routed| {
                                if stem_gate.allows_message(routed) {
                                    if routed.len() >= 3
                                        && (routed[0] & 0xF0) == 0x90
                                        && (routed[2] & 0x7F) > 0
                                    {
                                        modulator.notify_note_on(routed[0] & 0x0F);
                                    }
                                    if !emitted_same && routed == raw_slice {
                                        emitted_same = true;
                                        io.send_event(other);
                                    } else if let Some(ev) =
                                        short_midi_to_note_event(ev_timing, routed)
                                    {
                                        io.send_event(ev);
                                    }
                                }
                            });
                    } else {
                        io.send_event(other);
                    }
                }
            }
        }

        // 4. Advance paced SysEx, AuditionScheduler, and SoftwareModulatorEngine across block
        if num_samples > cursor_sample {
            let remaining = num_samples - cursor_sample;
            let base = cursor_sample;
            self.audio_queue
                .step_audio_block(remaining, self.sample_rate_hz, |rel_off, pkt| {
                    let t = (base + rel_off).min(max_timing);
                    if let Some(ev) = packet_to_note_event(t, &pkt) {
                        io.send_event(ev);
                    }
                });
        }
        if num_samples > 0 && self.audio_audition.has_active() {
            self.audio_audition
                .step_samples(num_samples, self.sample_rate_hz, &mut self.audio_queue);
            while let Some(pkt) = self.audio_queue.pop_ready_channel() {
                if let Some(ev) = packet_to_note_event(max_timing, &pkt) {
                    io.send_event(ev);
                }
            }
        }
        let mod_active = self.audio_modulator.has_enabled_lanes();
        if num_samples > 0 && mod_active {
            let port = self.device.output_port(&self.audio_state);
            let wire_util = io.telemetry.utilization();
            self.audio_modulator.step_audio_block(
                num_samples,
                self.sample_rate_hz,
                transport.bpm,
                transport.playing,
                transport.pos_beats,
                port,
                wire_util,
                &mut self.audio_queue,
            );
            while let Some(pkt) = self.audio_queue.pop_ready_channel() {
                if let Some(ev) = packet_to_note_event(max_timing, &pkt) {
                    io.send_event(ev);
                }
            }
        }

        let sent_any_midi = io.sent_any;
        let snap = self
            .audio_telemetry
            .snapshot(self.audio_queue.sysex_len(), &self.audio_voices);
        self.persist_sync.publish_telemetry(&snap);
        let mod_snap = self.audio_modulator.snapshot();
        self.persist_sync.publish_modulator_snapshot(&mod_snap);

        if need_repaint || sent_any_midi {
            self.repaint_notifier.request_repaint();
        }

        if self.audio_queue.is_empty() && !self.audio_audition.has_active() && !mod_active {
            ProcessStatus::Normal
        } else {
            ProcessStatus::KeepAlive
        }
    }

    /// Returns the shared non-generic [`HostClapParams`] as `Arc<dyn Params>`.
    pub fn params_arc(&self) -> Arc<dyn Params> {
        Arc::clone(&self.params) as Arc<dyn Params>
    }

    /// Builds the `nice-plug-egui` editor wrapping `midi_host_ui::render_host_toolbar` + `U::ui()`.
    pub fn create_editor(&mut self) -> Option<HostEguiEditor<D, U>> {
        let app = self.initial_editor.take()?;
        let resize_hint = ResizeHint::resizable().with_min_logical_size(MIN_EDITOR_SIZE);
        create_egui_editor(
            Arc::clone(&self.params.editor_state),
            self.repaint_notifier.clone(),
            EguiNiceSettings::new().with_resize_hint(resize_hint),
            app,
        )
    }

    /// Non-RT activation hook: records sample rate, refreshes macros, restores persisted state,
    /// and lazily starts the non-RT scene recall worker thread.
    pub fn activate_host(&mut self, buffer_config: &BufferConfig) -> bool {
        self.sample_rate_hz = f64::from(buffer_config.sample_rate).max(1.0);
        self.last_macros = self.params.macro_values();
        self.last_scene_select = self.params.scene_select.value();
        self.restore_state_from_params_if_needed();
        self.ensure_scene_worker_started();
        true
    }

    /// Host reset hook: unlatches soft takeover while preserving queued hardware sync packets.
    pub fn reset_host(&mut self) {
        self.audio_learn.unlatch_all();
        self.last_macros = self.params.macro_values();
    }

    /// Realtime-safe audio block processor for thin concrete wrapper plugins.
    pub fn process_host<P>(
        &mut self,
        buffer: &mut Buffer,
        context: &mut impl ProcessContext<P>,
    ) -> ProcessStatus
    where
        P: Plugin<SysExMessage = FixedSysEx>,
    {
        let tr = context.transport();
        let tempo = tr.tempo.unwrap_or(120.0);
        let transport = TransportInfo {
            bpm: tempo,
            playing: tr.playing,
            pos_beats: tr.pos_beats,
        };
        self.persist_sync.store_host_bpm(tempo);

        let num_samples = buffer.samples() as u32;
        let mut io = ProcessContextIo {
            context,
            _marker: PhantomData,
        };
        self.process_rt_step_with_transport(num_samples, transport, &mut io)
    }
}

struct TelemetryEventIo<'a, Io: EventIo> {
    inner: &'a mut Io,
    telemetry: &'a mut WireTelemetry,
    voices: &'a mut VoiceActivityTracker,
    sent_any: bool,
}

impl<Io: EventIo> EventIo for TelemetryEventIo<'_, Io> {
    #[inline]
    fn next_event(&mut self) -> Option<NoteEvent<FixedSysEx>> {
        self.inner.next_event()
    }

    #[inline]
    fn send_event(&mut self, ev: NoteEvent<FixedSysEx>) {
        match &ev {
            NoteEvent::MidiSysEx { message, .. } => {
                self.telemetry.record_tx(message.as_slice().len());
            }
            NoteEvent::MidiProgramChange { .. } => {
                self.telemetry.record_tx(2);
            }
            _ => {
                if let Some((raw, len)) = note_event_to_short_midi(&ev) {
                    self.telemetry.record_tx(len);
                    self.voices.observe_midi(&raw[..len]);
                }
            }
        }
        self.sent_any = true;
        self.inner.send_event(ev);
    }
}

trait EventIo {
    fn next_event(&mut self) -> Option<NoteEvent<FixedSysEx>>;
    fn send_event(&mut self, ev: NoteEvent<FixedSysEx>);
}

struct ProcessContextIo<'a, P, C> {
    context: &'a mut C,
    _marker: PhantomData<P>,
}

impl<P, C> EventIo for ProcessContextIo<'_, P, C>
where
    P: Plugin<SysExMessage = FixedSysEx>,
    C: ProcessContext<P>,
{
    #[inline]
    fn next_event(&mut self) -> Option<NoteEvent<FixedSysEx>> {
        self.context.next_event()
    }

    #[inline]
    fn send_event(&mut self, ev: NoteEvent<FixedSysEx>) {
        let _ = self.context.try_send_event(ev);
    }
}

impl<D, U> Plugin for MidiHostClap<D, U>
where
    D: ClapDeviceInfo,
    U: SynthUi<D> + Default + Send + 'static,
{
    const NAME: &'static str = D::PLUGIN_NAME;
    const VENDOR: &'static str = D::PLUGIN_VENDOR;
    const URL: &'static str = D::PLUGIN_URL;
    const EMAIL: &'static str = D::PLUGIN_EMAIL;
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = STEREO_PASSTHROUGH_LAYOUTS;
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;
    const MIDI_OUTPUT: MidiConfig = MidiConfig::MidiCCs;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type Editor = HostEguiEditor<D, U>;
    type SysExMessage = FixedSysEx;
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params_arc()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        self.create_editor()
    }

    fn activate(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        _context: &mut impl ActivateContext<Self>,
    ) -> bool {
        self.activate_host(buffer_config)
    }

    fn reset(&mut self) {
        self.reset_host();
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        self.process_host(buffer, context)
    }
}

impl<D, U> ClapPlugin for MidiHostClap<D, U>
where
    D: ClapDeviceInfo,
    U: SynthUi<D> + Default + Send + 'static,
{
    const CLAP_ID: &'static str = D::CLAP_ID;
    const CLAP_DESCRIPTION: Option<&'static str> = D::CLAP_DESCRIPTION;
    const CLAP_MANUAL_URL: Option<&'static str> = Some(Self::URL);
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = DEFAULT_CLAP_FEATURES;
}

// ---------------------------------------------------------------------------
// NiceEguiApp editor reusing midi_host_ui::render_host_toolbar + SynthUi::ui
// ---------------------------------------------------------------------------

/// `nice-plug-egui` application shell rendered inside the CLAP plugin window.
pub struct MidiHostEditor<D, U>
where
    D: SynthDevice + 'static,
    U: SynthUi<D> + Default + Send + 'static,
{
    device: D,
    device_ui: U,
    params: Arc<HostClapParams>,
    persist_sync: Arc<SharedPersistSync>,
    shared_scenes: Arc<Mutex<SharedScenes<D::State, D::ParamId>>>,
    hw_sync_config: Arc<Mutex<HwSyncPortConfig>>,
    seen_host_gen: u64,
    seen_worker_recall_gen: u64,
    seen_hw_ingest_gen: u64,
    persisted: HostPersistedState<D>,
    learn: MidiLearnEngine<D::ParamId>,
    toolbar: HostToolbarState,
    session: HostSessionState<D::State>,
    status_text: String,
    last_tab_id: u8,
    last_armed: Option<D::ParamId>,
    last_cooldown_ms: u32,
    last_bank_enabled: bool,
    last_auto_sync_on_load: bool,
    last_scene_trigger: SceneTriggerConfig,
    last_scene_populated: [bool; NUM_SCENE_SLOTS],
    last_modulators: [ModLaneConfig; NUM_MOD_LANES],
    hw_in_ports: Vec<String>,
    hw_ports_scanned: bool,
    to_audio_tx: rtrb::Producer<UiToAudio<D>>,
    from_audio_rx: rtrb::Consumer<AudioToUi<D>>,
    open_gui_ctx: Option<GuiContext>,
}

impl<D, U> MidiHostEditor<D, U>
where
    D: SynthDevice + 'static,
    U: SynthUi<D> + Default + Send + 'static,
{
    fn refresh_hw_in_ports(&mut self) {
        self.hw_in_ports.clear();
        if let Ok(midi_in) = midir::MidiInput::new("soundeasel-clap-enum") {
            for p in midi_in.ports() {
                if let Ok(name) = midi_in.port_name(&p) {
                    self.hw_in_ports.push(name);
                }
            }
        }
        self.hw_ports_scanned = true;
    }

    fn apply_hw_sync_config(&self) {
        let enabled = self.persisted.hardware_sync_enabled;
        let port_name = self.persisted.hardware_monitor_port_name.clone();
        self.persist_sync
            .hw_sync_enabled
            .store(enabled, Ordering::Release);
        self.persist_sync
            .hw_sync_use_host_track_in
            .store(enabled && port_name.is_none(), Ordering::Release);
        if let Ok(mut cfg) = self.hw_sync_config.lock() {
            cfg.enabled = enabled;
            cfg.port_name = port_name;
            cfg.gen = cfg.gen.wrapping_add(1);
        }
    }

    fn sync_routing_atomics(&self) {
        let active_ch = self
            .device
            .active_part_channel(&self.persisted.device_state);
        let (muted, soloed) = self.device.stem_gate_masks(&self.persisted.device_state);
        let mut gate = StemGate::new();
        gate.set_masks(muted, soloed);
        self.persist_sync.store_active_part_channel(active_ch);
        self.persist_sync.store_stem_gate(gate);
    }

    fn sync_shared_scenes(&self) {
        if let Ok(mut guard) = self.shared_scenes.lock() {
            guard.scenes = self.persisted.scenes.clone();
            guard.live_state = self.persisted.device_state.clone();
            guard.active_scene = self.persisted.active_scene;
        }
    }

    /// Adopts any scene recall performed by the background scene worker while GUI was open or closed.
    fn sync_from_scene_worker(&mut self) -> bool {
        let gen_now = self.persist_sync.worker_recall_gen.load(Ordering::Acquire);
        if gen_now == self.seen_worker_recall_gen {
            return false;
        }
        self.seen_worker_recall_gen = gen_now;
        if let Ok(guard) = self.shared_scenes.lock() {
            let old = std::mem::replace(
                &mut self.persisted.device_state,
                guard.live_state.clone(),
            );
            self.session.history.push_undo_checkpoint_forced(old);
            self.persisted.active_scene = guard.active_scene;
            self.learn.unlatch_all();
            if let Some(slot) = guard.active_scene {
                self.status_text = format!(
                    "Recalled Scene {} ({}) via automation/MIDI ({} diff packet(s))",
                    slot + 1,
                    guard.last_recalled_name,
                    guard.last_diff_count
                );
            }
            return true;
        }
        false
    }

    /// Adopts any hardware MIDI/SysEx state update ingested by the control worker
    /// without re-echoing any MIDI/SysEx back to hardware.
    fn sync_from_hw_ingest(&mut self) -> bool {
        let gen_now = self.persist_sync.hw_ingest_gen.load(Ordering::Acquire);
        if gen_now == self.seen_hw_ingest_gen {
            return false;
        }
        self.seen_hw_ingest_gen = gen_now;
        if let Ok(guard) = self.shared_scenes.lock() {
            let old = std::mem::replace(
                &mut self.persisted.device_state,
                guard.live_state.clone(),
            );
            self.session.history.push_undo_checkpoint_forced(old);
            self.persisted.active_scene = guard.active_scene;
            self.learn.unlatch_all();
            self.status_text = "Synced state from hardware".to_string();
            return true;
        }
        false
    }

    fn persist_state_to_params(&mut self) {
        self.persisted.midi_learn = self.learn.table.clone();
        if let Ok(json) = serde_json::to_string(&self.persisted) {
            self.params.state_json.write_from_ui(json);
        }
    }

    /// Detects host `state.load()` calls — both via `activate()` AND live preset
    /// switches while the plugin is already active — and synchronizes UI + audio + hardware.
    fn reload_if_host_restored(&mut self) {
        let host_gen = self.params.state_json.host_load_gen();
        if host_gen == self.seen_host_gen {
            return;
        }
        let already_applied_in_activate =
            self.persist_sync.applied_host_gen.load(Ordering::Acquire) == host_gen;
        self.seen_host_gen = host_gen;

        let json = self.params.state_json.read_clone();
        if json.trim().is_empty() {
            self.persist_sync
                .applied_host_gen
                .store(host_gen, Ordering::Release);
            return;
        }
        let Ok(mut loaded) = serde_json::from_str::<HostPersistedState<D>>(&json) else {
            self.persist_sync
                .applied_host_gen
                .store(host_gen, Ordering::Release);
            return;
        };
        loaded.sanitize_for_device(&self.device);

        let auto_sync = loaded.auto_sync_on_load;
        self.last_cooldown_ms = loaded.sysex_cooldown_ms;
        self.last_bank_enabled = loaded.midi_learn.context_bank_enabled;
        self.last_auto_sync_on_load = auto_sync;
        self.last_scene_trigger = loaded.scene_trigger;
        self.last_scene_populated = loaded.scene_populated_flags();
        self.last_modulators = loaded.modulators;
        self.learn.replace_table(loaded.midi_learn.clone());
        self.persisted = loaded;
        self.session.history.clear();
        self.session.ab.clear();
        if already_applied_in_activate {
            // Preserve any closed-GUI Macro/MIDI Learn edits or scene recalls that
            // updated `shared_scenes` between `activate()` and first editor open.
            if let Ok(guard) = self.shared_scenes.lock() {
                self.persisted.device_state = guard.live_state.clone();
                self.persisted.active_scene = guard.active_scene;
            }
        } else {
            self.sync_shared_scenes();
        }
        self.sync_routing_atomics();
        self.apply_hw_sync_config();
        self.seen_worker_recall_gen = self
            .persist_sync
            .worker_recall_gen
            .load(Ordering::Acquire);
        self.seen_hw_ingest_gen = self.persist_sync.hw_ingest_gen.load(Ordering::Acquire);
        self.status_text = if auto_sync {
            "Restored project patch & queued hardware sync".to_string()
        } else {
            "Restored project patch (Auto-Sync on Load disabled)".to_string()
        };

        // If host called state.load() while active (without calling activate()), push
        // state, learn table, scene metadata, and (when auto_sync_on_load is true) paced reset+sync_hardware.
        if !already_applied_in_activate {
            self.persist_sync
                .applied_host_gen
                .store(host_gen, Ordering::Release);
            let _ = self.to_audio_tx.push(UiToAudio::ClearQueue);
            let _ = self
                .to_audio_tx
                .push(UiToAudio::SetCooldownMs(self.persisted.sysex_cooldown_ms));
            let _ = self.to_audio_tx.push(UiToAudio::SyncState(Box::new(
                self.persisted.device_state.clone(),
            )));
            let _ = self.to_audio_tx.push(UiToAudio::SyncSceneMeta {
                trigger: self.last_scene_trigger,
                populated: self.last_scene_populated,
            });
            let _ = self
                .to_audio_tx
                .push(UiToAudio::SyncModulators(self.last_modulators));
            let mut tbl = self.learn.table.clone();
            if tbl.bindings.capacity() < AUDIO_LEARN_PREALLOC_CAP {
                tbl.bindings
                    .reserve(AUDIO_LEARN_PREALLOC_CAP - tbl.bindings.len());
            }
            let _ = self
                .to_audio_tx
                .push(UiToAudio::SyncLearnTable(Box::new(tbl)));

            if auto_sync {
                let mut sync_q = OutboundQueue::new(0);
                self.device
                    .reset_messages(&self.persisted.device_state, &mut sync_q);
                self.device
                    .sync_hardware(&self.persisted.device_state, &mut sync_q);
                self.forward_queue_to_audio(&mut sync_q, true);
            }
        }
    }

    fn forward_queue_to_audio(&mut self, q: &mut OutboundQueue, ordered_channel: bool) {
        for pkt in q.drain_all_ordered() {
            let min_post = pkt.post_delay_us.div_ceil(1_000);
            let _ = self.to_audio_tx.push(UiToAudio::Outbound {
                packet: pkt,
                ordered: ordered_channel && !pkt.is_sysex,
                min_post_cooldown_ms: min_post,
            });
        }
    }

    fn drain_audio_notifications(&mut self) -> bool {
        let mut dirty = false;
        let mut param_changed = false;
        let mut discard_queue = OutboundQueue::new(0);

        while let Ok(msg) = self.from_audio_rx.pop() {
            match msg {
                AudioToUi::ParamNormChanged { param, norm } => {
                    self.device.set_param_norm(
                        &mut self.persisted.device_state,
                        &param,
                        norm,
                        &mut discard_queue,
                    );
                    discard_queue.clear();
                    self.persisted.active_scene = None;
                    param_changed = true;
                    dirty = true;
                }
                AudioToUi::LearnBound { key, param } => {
                    self.learn.table.bind(key, param);
                    self.learn.cancel_learn();
                    self.last_armed = None;
                    self.persisted.midi_learn = self.learn.table.clone();
                    if let Some(ch) = key.channel {
                        self.status_text =
                            format!("MIDI Learn bound Ch {} CC#{}", ch + 1, key.cc);
                    } else {
                        self.status_text = format!("MIDI Learn bound CC#{}", key.cc);
                    }
                    dirty = true;
                }
                AudioToUi::BankTakeoverSnapshot(flags) => {
                    self.learn.set_bank_latched_flags(flags);
                }
                AudioToUi::ExplicitLatched { param, latched } => {
                    self.learn.set_explicit_latched(&param, latched);
                }
                AudioToUi::DropOldState(old) => {
                    drop(old);
                }
                AudioToUi::DropOldTable(old) => {
                    drop(old);
                }
            }
        }

        if param_changed {
            self.sync_routing_atomics();
            self.sync_shared_scenes();
        }

        dirty
    }
}

impl<D, U> NiceEguiApp for MidiHostEditor<D, U>
where
    D: SynthDevice + 'static,
    U: SynthUi<D> + Default + Send + 'static,
{
    fn build(
        &mut self,
        egui_ctx: egui::Context,
        nice_gui_ctx: GuiContext,
        _frame: &mut nice_plug_egui::Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        midi_host_ui::apply_host_theme(&egui_ctx);
        self.open_gui_ctx = Some(nice_gui_ctx);
        Ok(())
    }

    fn editor_closed(&mut self) {
        self.open_gui_ctx = None;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut nice_plug_egui::Frame) {
        if self.device.supports_hardware_pull() && !self.hw_ports_scanned {
            self.refresh_hw_in_ports();
        }
        self.reload_if_host_restored();
        let mut state_dirty = self.sync_from_scene_worker();
        state_dirty |= self.sync_from_hw_ingest();
        state_dirty |= self.drain_audio_notifications();

        if let Ok(mut cfg) = self.hw_sync_config.lock() {
            if let Some(err) = cfg.last_error.take() {
                self.status_text = format!("HW Sync Port error: {err}");
            }
        }

        let (last_hw_touched, last_hw_activity) = self
            .shared_scenes
            .lock()
            .map(|g| (g.last_hw_touched.clone(), g.last_hw_activity))
            .unwrap_or((None, None));
        let mut hw_port_refresh_clicked = false;
        let mut hw_port_changed = false;

        let tab_before = self.device_ui.active_tab_id();
        let table_before = self.learn.table.clone();
        let mut toolbar_out_queue = OutboundQueue::new(0);
        let mut cmd_out_queue = OutboundQueue::new(0);
        let mut pending_cmds = Vec::new();
        let mut pending_actions = Vec::new();
        let mut unlatched_params = Vec::new();
        let mut unlatched_context_bank = false;
        let mut unlatched_all = false;
        let mut toolbar_state_replaced = false;
        let mut clear_queue_requested = false;

        let host_bpm = self.persist_sync.load_host_bpm();
        let telemetry = self.persist_sync.load_telemetry();
        let mod_snap = self.persist_sync.load_modulator_snapshot();
        if telemetry.bytes_per_sec > 0
            || telemetry.channel_led.iter().any(|&v| v > 0.01)
            || self.persisted.modulators.iter().any(|m| m.enabled)
        {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }

        let mut hw_port_selection = self.persisted.hardware_monitor_port_name.clone();

        // Top toolbar reusing midi_host_ui::render_host_toolbar
        egui::Panel::top("clap_host_toolbar").show(ui, |ui| {
            let supports_pull = self.device.supports_hardware_pull();
            let hw_ports = &self.hw_in_ports;
            let mut host_ctx = HostUiContext::new(
                &mut self.persisted,
                &mut self.learn,
                tab_before,
                &mut self.status_text,
            )
            .with_session(&mut self.session)
            .with_telemetry(host_bpm, telemetry)
            .with_modulator_snapshot(mod_snap)
            .with_hw_sync_feedback(last_hw_touched.clone(), last_hw_activity);
            render_host_toolbar(
                ui,
                &self.device,
                &mut host_ctx,
                &mut toolbar_out_queue,
                &mut self.toolbar,
                |ui| {
                    ui.label(
                        RichText::new("CLAP MIDI Out -> Track Hardware Output")
                            .size(11.0)
                            .weak(),
                    );
                    if supports_pull {
                        ui.separator();
                        let selected_lbl = hw_port_selection
                            .as_deref()
                            .unwrap_or("Host Track In");
                        egui::ComboBox::from_id_salt("clap_hw_sync_port")
                            .selected_text(format!("HW Sync Port: {selected_lbl}"))
                            .width(195.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        hw_port_selection.is_none(),
                                        "Host Track In (fallback)",
                                    )
                                    .clicked()
                                    && hw_port_selection.is_some()
                                {
                                    hw_port_selection = None;
                                    hw_port_changed = true;
                                }
                                for name in hw_ports {
                                    let is_sel =
                                        hw_port_selection.as_deref() == Some(name.as_str());
                                    if ui.selectable_label(is_sel, name).clicked() && !is_sel {
                                        hw_port_selection = Some(name.clone());
                                        hw_port_changed = true;
                                    }
                                }
                            })
                            .response
                            .on_hover_text(
                                "Direct read-only USB-MIDI monitor port (avoids REAPER feedback loops) or Host Track In fallback",
                            );
                        if ui
                            .small_button("↻")
                            .on_hover_text("Refresh MIDI input ports")
                            .clicked()
                        {
                            hw_port_refresh_clicked = true;
                        }
                    }
                },
            );
            pending_cmds.extend(host_ctx.pending_cmds);
            pending_actions.extend(host_ctx.pending_actions);
            unlatched_params.extend(host_ctx.unlatched_params);
            unlatched_context_bank |= host_ctx.unlatched_context_bank;
            unlatched_all |= host_ctx.unlatched_all;
            toolbar_state_replaced |= host_ctx.state_replaced;
            clear_queue_requested |= host_ctx.clear_queue_requested;
        });

        // Bottom status bar
        egui::Panel::bottom("clap_host_status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let avail_w = ui.available_width();
                ui.add_sized(
                    egui::Vec2::new((avail_w - 130.0).max(80.0), 18.0),
                    egui::Label::new(&self.status_text).truncate(),
                )
                .on_hover_text(&self.status_text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.monospace(format!(
                        "CLAP | Tab {} | {} ms",
                        self.device_ui.active_tab_id(),
                        self.persisted.sysex_cooldown_ms
                    ));
                });
            });
        });

        // Main device UI
        egui::CentralPanel::default().show(ui, |ui| {
            let mut host_ctx = HostUiContext::new(
                &mut self.persisted,
                &mut self.learn,
                tab_before,
                &mut self.status_text,
            )
            .with_telemetry(host_bpm, telemetry)
            .with_hw_sync_feedback(last_hw_touched, last_hw_activity);
            self.device_ui.ui(ui, &self.device, &mut host_ctx);
            pending_cmds.extend(host_ctx.pending_cmds);
            pending_actions.extend(host_ctx.pending_actions);
            unlatched_params.extend(host_ctx.unlatched_params);
            unlatched_context_bank |= host_ctx.unlatched_context_bank;
            unlatched_all |= host_ctx.unlatched_all;
        });

        if hw_port_refresh_clicked {
            self.refresh_hw_in_ports();
        }
        if hw_port_changed {
            self.persisted.hardware_monitor_port_name = hw_port_selection.clone();
            if hw_port_selection.is_some() {
                self.persisted.hardware_sync_enabled = true;
            }
            self.apply_hw_sync_config();
            state_dirty = true;
            if self.persisted.hardware_sync_enabled {
                let mut pull_q = OutboundQueue::new(0);
                self.device
                    .set_hardware_sync_mode(&self.persisted.device_state, true, &mut pull_q);
                self.device
                    .request_hardware_state(&self.persisted.device_state, &mut pull_q);
                self.forward_queue_to_audio(&mut pull_q, true);
            }
        }

        // Handle toolbar & browser routing / audition / panic actions lock-free
        let mut had_panic = false;
        for action in pending_actions {
            match action {
                HostUiAction::SetFollowActivePart(enabled) => {
                    self.persist_sync.store_follow_enabled(enabled);
                }
                HostUiAction::TriggerAudition(req) => {
                    let _ = self.to_audio_tx.push(UiToAudio::Audition(req));
                }
                HostUiAction::Panic => {
                    had_panic = true;
                    let _ = self.to_audio_tx.push(UiToAudio::ResetRoutingAndAudition);
                }
                HostUiAction::SetHardwareSyncEnabled(enabled) => {
                    self.apply_hw_sync_config();
                    state_dirty = true;
                    if enabled {
                        let mut pull_q = OutboundQueue::new(0);
                        self.device.set_hardware_sync_mode(
                            &self.persisted.device_state,
                            true,
                            &mut pull_q,
                        );
                        self.device
                            .request_hardware_state(&self.persisted.device_state, &mut pull_q);
                        self.forward_queue_to_audio(&mut pull_q, true);
                    }
                }
                _ => {}
            }
        }

        // Forward toolbar actions:
        // - Only clear stale SysEx queue on Reset / Load Patch / Sync Full (NEVER on Panic or partial syncs).
        // - Forward Panic CCs via immediate unthrottled fast-path (`ordered_channel = false`).
        let had_toolbar_out = !toolbar_out_queue.is_empty();
        if clear_queue_requested {
            let _ = self.to_audio_tx.push(UiToAudio::ClearQueue);
        }
        if had_toolbar_out {
            self.forward_queue_to_audio(&mut toolbar_out_queue, !had_panic);
        }

        // Apply UI edit commands locally and emit outbound MIDI packets over SPSC
        // (ordered_channel = true ensures UI CCs wait for preceding UI SysEx mode changes)
        let had_cmds = !pending_cmds.is_empty();
        if had_cmds {
            self.session
                .history
                .push_undo_checkpoint(self.persisted.device_state.clone());
            self.persisted.active_scene = None;
        }
        for cmd in pending_cmds {
            self.device
                .apply_edit(&mut self.persisted.device_state, cmd, &mut cmd_out_queue);
        }
        if !cmd_out_queue.is_empty() {
            self.forward_queue_to_audio(&mut cmd_out_queue, true);
        }

        // Sync tab changes
        let tab_after = self.device_ui.active_tab_id();
        if tab_after != self.last_tab_id
            && self
                .to_audio_tx
                .push(UiToAudio::SetActiveTab(tab_after))
                .is_ok()
        {
            self.last_tab_id = tab_after;
            self.learn.unlatch_context_bank();
        }

        // Sync cooldown changes
        if self.persisted.sysex_cooldown_ms != self.last_cooldown_ms
            && self
                .to_audio_tx
                .push(UiToAudio::SetCooldownMs(self.persisted.sysex_cooldown_ms))
                .is_ok()
        {
            self.last_cooldown_ms = self.persisted.sysex_cooldown_ms;
            state_dirty = true;
        }

        // Sync Context Bank enable toggle
        if self.learn.table.context_bank_enabled != self.last_bank_enabled
            && self
                .to_audio_tx
                .push(UiToAudio::SetContextBankEnabled(
                    self.learn.table.context_bank_enabled,
                ))
                .is_ok()
        {
            self.last_bank_enabled = self.learn.table.context_bank_enabled;
            state_dirty = true;
        }

        // Sync MIDI Learn arm / cancel state
        let armed_now = self.learn.armed_param().cloned();
        if armed_now != self.last_armed {
            let pushed = match &armed_now {
                Some(p) => self.to_audio_tx.push(UiToAudio::ArmLearn(p.clone())).is_ok(),
                None => self.to_audio_tx.push(UiToAudio::CancelLearn).is_ok(),
            };
            if pushed {
                self.last_armed = armed_now;
            }
        }

        // Sync full MidiMappingTable diff (bindings + context_bank_ccs + context_bank_channel)
        if self.learn.table != table_before {
            let only_single_binding_removed = self.learn.table.context_bank_ccs
                == table_before.context_bank_ccs
                && self.learn.table.context_bank_channel == table_before.context_bank_channel
                && self.learn.table.context_bank_enabled == table_before.context_bank_enabled
                && self.learn.table.bindings.len() + 1 == table_before.bindings.len()
                && self
                    .learn
                    .table
                    .bindings
                    .iter()
                    .all(|b| table_before.bindings.contains(b));

            if only_single_binding_removed {
                if let Some(removed) = table_before
                    .bindings
                    .iter()
                    .find(|old| !self.learn.table.bindings.contains(old))
                {
                    let _ = self
                        .to_audio_tx
                        .push(UiToAudio::ClearParamBinding(removed.param.clone()));
                }
            } else {
                let mut table_copy = self.learn.table.clone();
                if table_copy.bindings.capacity() < AUDIO_LEARN_PREALLOC_CAP {
                    table_copy
                        .bindings
                        .reserve(AUDIO_LEARN_PREALLOC_CAP - table_copy.bindings.len());
                }
                let _ = self
                    .to_audio_tx
                    .push(UiToAudio::SyncLearnTable(Box::new(table_copy)));
            }
            state_dirty = true;
        }

        // Sync Auto-Sync on Load preference so project state persists it immediately
        if self.persisted.auto_sync_on_load != self.last_auto_sync_on_load {
            self.last_auto_sync_on_load = self.persisted.auto_sync_on_load;
            state_dirty = true;
        }

        // Sync scene trigger config + occupancy mask to audio thread (zero RT alloc)
        let scene_populated_now = self.persisted.scene_populated_flags();
        if (self.persisted.scene_trigger != self.last_scene_trigger
            || scene_populated_now != self.last_scene_populated)
            && self
                .to_audio_tx
                .push(UiToAudio::SyncSceneMeta {
                    trigger: self.persisted.scene_trigger,
                    populated: scene_populated_now,
                })
                .is_ok()
        {
            self.last_scene_trigger = self.persisted.scene_trigger;
            self.last_scene_populated = scene_populated_now;
            state_dirty = true;
        }

        // Sync Software Modulator lanes lock-free to audio thread (zero RT alloc)
        if self.persisted.modulators != self.last_modulators
            && self
                .to_audio_tx
                .push(UiToAudio::SyncModulators(self.persisted.modulators))
                .is_ok()
        {
            self.last_modulators = self.persisted.modulators;
            state_dirty = true;
        }

        // Sync full state snapshot & mirror exact soft-takeover unlatches + routing atomics to audio & scene worker
        if had_cmds || toolbar_state_replaced {
            self.sync_routing_atomics();
            self.sync_shared_scenes();
            let _ = self.to_audio_tx.push(UiToAudio::SyncState(Box::new(
                self.persisted.device_state.clone(),
            )));
            state_dirty = true;
        }
        if unlatched_all {
            let _ = self.to_audio_tx.push(UiToAudio::UnlatchAll);
        } else {
            if unlatched_context_bank {
                let _ = self.to_audio_tx.push(UiToAudio::UnlatchContextBank);
            }
            for param in unlatched_params {
                let _ = self.to_audio_tx.push(UiToAudio::UnlatchParam(param));
            }
        }

        if state_dirty {
            self.persist_state_to_params();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nice_plug::midi::{Channel, Key, VoiceID};
    use nice_plug::params::InternalParamMut;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
    struct TestState {
        vals: [u8; 4],
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    enum TestParam {
        P(usize),
    }

    #[derive(Clone, Debug)]
    #[allow(dead_code)]
    enum TestCmd {
        Set(usize, u8),
    }

    #[derive(Default)]
    struct TestDevice;

    impl SynthDevice for TestDevice {
        type State = TestState;
        type ParamId = TestParam;
        type EditCmd = TestCmd;

        fn name(&self) -> &'static str {
            "Test Synth"
        }
        fn clap_id(&self) -> &'static str {
            "com.test.synth"
        }
        fn vendor(&self) -> &'static str {
            "Test"
        }

        fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue) {
            let TestCmd::Set(idx, v) = cmd;
            state.vals[idx] = v;
            out.push(OutboundPacket::sysex(
                0,
                &[0xF0, 0x41, 0x10, idx as u8, v, 0xF7],
                Some([0, 0, 0, idx as u8]),
            ));
        }

        fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32> {
            let TestParam::P(i) = *id;
            Some(f32::from(state.vals[i]) / 127.0)
        }

        fn set_param_norm(
            &self,
            state: &mut Self::State,
            id: &Self::ParamId,
            norm: f32,
            out: &mut OutboundQueue,
        ) {
            let TestParam::P(i) = *id;
            let v = (norm.clamp(0.0, 1.0) * 127.0).round() as u8;
            state.vals[i] = v;
            out.push(OutboundPacket::sysex(
                0,
                &[0xF0, 0x41, 0x10, i as u8, v, 0xF7],
                Some([0, 0, 0, i as u8]),
            ));
        }

        fn context_bank(&self, _state: &Self::State, _tab_id: u8) -> [Option<Self::ParamId>; 8] {
            [
                Some(TestParam::P(0)),
                Some(TestParam::P(1)),
                Some(TestParam::P(2)),
                Some(TestParam::P(3)),
                None,
                None,
                None,
                None,
            ]
        }

        fn reset_messages(&self, _state: &Self::State, out: &mut OutboundQueue) {
            out.push_sysex_with_min_cooldown(
                OutboundPacket::sysex(0, &[0xF0, 0x7E, 0x7F, 0xF7], None),
                50,
            );
        }

        fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue) {
            self.diff_states(&TestState::default(), state, out);
        }

        fn diff_states(&self, from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
            for i in 0..4 {
                if to.vals[i] != from.vals[i] {
                    out.push(OutboundPacket::sysex(
                        0,
                        &[0xF0, 0x41, 0x10, i as u8, to.vals[i], 0xF7],
                        Some([0, 0, 0, i as u8]),
                    ));
                }
            }
        }
    }

    impl ClapDeviceInfo for TestDevice {
        const PLUGIN_NAME: &'static str = "Test Synth";
        const PLUGIN_VENDOR: &'static str = "Test";
        const CLAP_ID: &'static str = "com.test.synth";
    }

    #[derive(Default)]
    struct DummyUi;
    impl SynthUi<TestDevice> for DummyUi {
        fn active_tab_id(&self) -> u8 {
            0
        }
        fn ui(
            &mut self,
            _ui: &mut egui::Ui,
            _device: &TestDevice,
            _ctx: &mut HostUiContext<'_, TestDevice>,
        ) {
        }
    }

    #[test]
    fn clap_target_embeds_egui_default_fonts() {
        let fonts = egui::FontDefinitions::default();
        assert!(
            !fonts.font_data.is_empty(),
            "egui default_fonts feature must be enabled for CLAP builds so text does not render as empty boxes"
        );
    }

    #[test]
    fn fixed_sysex_and_packet_conversion_roundtrip() {
        let raw_sx = [0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7];
        let sx = FixedSysEx::from_buffer(&raw_sx).unwrap();
        let (buf, len) = sx.as_buffer();
        assert_eq!(&buf[..len], &raw_sx);
        assert!(FixedSysEx::from_buffer(&[0xB0, 0x07, 0x64]).is_none());

        let pc_pkt = OutboundPacket::channel_2(0, 0xC2, 42);
        assert_eq!(
            packet_to_note_event(12, &pc_pkt),
            Some(NoteEvent::MidiProgramChange {
                timing: 12,
                channel: 2,
                program: 42
            })
        );

        let cc_pkt = OutboundPacket::channel_3(0, 0xB1, 7, 127);
        assert_eq!(
            packet_to_note_event(5, &cc_pkt),
            Some(NoteEvent::MidiCC {
                timing: 5,
                channel: 1,
                cc: 7,
                value: 1.0
            })
        );

        let sx_pkt = OutboundPacket::sysex(0, &raw_sx, None);
        match packet_to_note_event(99, &sx_pkt) {
            Some(NoteEvent::MidiSysEx { timing, message }) => {
                assert_eq!(timing, 99);
                assert_eq!(message.as_slice(), &raw_sx);
            }
            other => panic!("expected MidiSysEx, got {other:?}"),
        }
    }

    struct TestEventIo {
        incoming: std::collections::VecDeque<NoteEvent<FixedSysEx>>,
        emitted: Vec<NoteEvent<FixedSysEx>>,
    }

    impl TestEventIo {
        fn new(incoming: Vec<NoteEvent<FixedSysEx>>) -> Self {
            Self {
                incoming: incoming.into(),
                emitted: Vec::new(),
            }
        }
    }

    impl EventIo for TestEventIo {
        fn next_event(&mut self) -> Option<NoteEvent<FixedSysEx>> {
            self.incoming.pop_front()
        }
        fn send_event(&mut self, ev: NoteEvent<FixedSysEx>) {
            self.emitted.push(ev);
        }
    }

    #[test]
    fn rt_process_emits_strictly_monotonic_timestamps_and_routes_learn() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;
        plugin.audio_queue.set_cooldown_ms(30);

        let mut io = TestEventIo::new(vec![
            NoteEvent::NoteOn {
                timing: 4,
                voice_id: VoiceID::Wildcard,
                channel: Channel::Number(0),
                key: Key::Number(60),
                velocity: 0.8,
            },
            NoteEvent::MidiCC {
                timing: 8,
                channel: 0,
                cc: 64,
                value: 1.0,
            },
            NoteEvent::MidiCC {
                timing: 12,
                channel: 0,
                cc: 21,
                value: 2.0 / 127.0,
            },
            NoteEvent::MidiCC {
                timing: 16,
                channel: 0,
                cc: 21,
                value: 100.0 / 127.0,
            },
        ]);

        plugin.process_rt_step(512, &mut io);
        let emitted = io.emitted;

        // Strictly monotonic timestamps!
        for w in emitted.windows(2) {
            assert!(
                w[0].timing() <= w[1].timing(),
                "non-monotonic output timestamps: {} > {}",
                w[0].timing(),
                w[1].timing()
            );
        }

        // NoteOn (t=4) + CC#64 (t=8) + SysEx from CC#21 latch (t=12); CC#21 @ t=16 stays coalesced during cooldown
        assert!(matches!(emitted[0], NoteEvent::NoteOn { timing: 4, .. }));
        assert!(matches!(
            emitted[1],
            NoteEvent::MidiCC {
                timing: 8,
                cc: 64,
                ..
            }
        ));
        assert!(matches!(emitted[2], NoteEvent::MidiSysEx { timing: 12, .. }));
        assert_eq!(plugin.audio_state.vals[0], 100);
    }

    #[test]
    fn state_json_restore_enqueues_reset_and_paced_sync_diff() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;

        let mut persisted =
            HostPersistedState::for_device(&TestDevice, TestState { vals: [10, 20, 0, 0] });
        persisted.sysex_cooldown_ms = 30;
        let json = serde_json::to_string(&persisted).unwrap();
        // Simulate CLAP host calling state.load() via PersistentField::set
        plugin.params.state_json.set(json);

        assert!(plugin.restore_state_from_params_if_needed());
        assert_eq!(plugin.audio_state.vals, [10, 20, 0, 0]);
        // 1 reset + 2 diff packets = 3 SysEx packets
        assert_eq!(plugin.audio_queue.sysex_len(), 3);

        // Block 1 (512 samples): emits Reset only (arms 50 ms post-reset cooldown)
        let mut io1 = TestEventIo::new(Vec::new());
        let status1 = plugin.process_rt_step(512, &mut io1);
        assert_eq!(io1.emitted.len(), 1);
        assert_eq!(status1, ProcessStatus::KeepAlive);

        // Block 2 (2400 samples = 50 ms at 48 kHz): emits diff packet 1
        let mut io2 = TestEventIo::new(Vec::new());
        let status2 = plugin.process_rt_step(2400, &mut io2);
        assert_eq!(io2.emitted.len(), 1);
        assert_eq!(status2, ProcessStatus::KeepAlive);

        // Block 3 (1440 samples = 30 ms at 48 kHz): emits diff packet 2, returns Normal
        let mut io3 = TestEventIo::new(Vec::new());
        let status3 = plugin.process_rt_step(1440, &mut io3);
        assert_eq!(io3.emitted.len(), 1);
        assert_eq!(status3, ProcessStatus::Normal);
    }

    #[test]
    fn state_json_restore_respects_auto_sync_on_load_false() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;

        let mut persisted =
            HostPersistedState::for_device(&TestDevice, TestState { vals: [10, 20, 0, 0] });
        persisted.auto_sync_on_load = false;
        let json = serde_json::to_string(&persisted).unwrap();
        plugin.params.state_json.set(json);

        assert!(plugin.restore_state_from_params_if_needed());
        assert_eq!(plugin.audio_state.vals, [10, 20, 0, 0]);
        assert!(
            plugin.audio_queue.is_empty(),
            "auto_sync_on_load=false must not enqueue hardware sync packets on project load"
        );

        let mut io = TestEventIo::new(Vec::new());
        let status = plugin.process_rt_step(512, &mut io);
        assert!(io.emitted.is_empty());
        assert_eq!(status, ProcessStatus::Normal);
    }

    #[test]
    fn macro_automation_and_midi_learn_work_lock_free_in_process() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;

        unsafe {
            plugin.params.macro_1._internal_set_normalized_value(1.0);
        }

        let mut io = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io);
        assert_eq!(plugin.audio_state.vals[0], 127);
        assert_eq!(io.emitted.len(), 1);
        match io.emitted[0] {
            NoteEvent::MidiSysEx { message, .. } => {
                assert_eq!(message.as_slice(), &[0xF0, 0x41, 0x10, 0, 127, 0xF7]);
            }
            ref other => panic!("expected SysEx from Macro 1, got {other:?}"),
        }

        let mut editor = plugin.initial_editor.take().unwrap();
        assert!(matches!(
            editor.from_audio_rx.pop(),
            Ok(AudioToUi::ParamNormChanged {
                param: TestParam::P(0),
                norm,
            }) if (norm - 1.0).abs() < 1e-5
        ));

        editor
            .to_audio_tx
            .push(UiToAudio::ArmLearn(TestParam::P(2)))
            .unwrap();

        let mut io_learn = TestEventIo::new(vec![NoteEvent::MidiCC {
            timing: 10,
            channel: 2,
            cc: 74,
            value: 0.5,
        }]);
        plugin.process_rt_step(256, &mut io_learn);

        assert!(io_learn.emitted.is_empty());
        assert!(matches!(
            editor.from_audio_rx.pop(),
            Ok(AudioToUi::LearnBound {
                key,
                param: TestParam::P(2),
            }) if key == MidiBindingKey::channel_cc(2, 74)
        ));
    }

    #[test]
    fn scene_select_automation_forwards_over_rtrb_and_diffs_state() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;

        let mut editor = plugin.initial_editor.take().unwrap();
        // Start with [10, 20, 30, 40], capture Scene 1 (slot 0)
        editor.persisted.device_state.vals = [10, 20, 30, 40];
        editor
            .persisted
            .capture_scene(0, Some("Intro".to_string()));
        // Change only param 2 -> 99, capture Scene 2 (slot 1)
        editor.persisted.device_state.vals[2] = 99;
        editor
            .persisted
            .capture_scene(1, Some("Chorus".to_string()));
        editor.persisted.scene_trigger = SceneTriggerConfig {
            enabled: true,
            channel: Some(0),
            trigger_kind: midi_host_core::SceneTriggerKind::ProgramChange,
        };
        editor.sync_shared_scenes();
        editor
            .to_audio_tx
            .push(UiToAudio::SyncState(Box::new(
                editor.persisted.device_state.clone(),
            )))
            .unwrap();
        editor
            .to_audio_tx
            .push(UiToAudio::SyncSceneMeta {
                trigger: editor.persisted.scene_trigger,
                populated: editor.persisted.scene_populated_flags(),
            })
            .unwrap();

        // Sync initial state onto audio thread
        let mut io0 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io0);
        assert!(io0.emitted.is_empty());

        // Automate `scene_select` to 1 (Scene 1 -> slot 0): works EVEN WITH GUI CLOSED!
        unsafe {
            plugin
                .params
                .scene_select
                ._internal_set_normalized_value(1.0 / 16.0);
        }
        assert_eq!(plugin.params.scene_select.value(), 1);
        assert_eq!(plugin.params.scene_select.to_string(), "Scene 1");

        // Audio thread forwards slot 0 over rtrb to the scene worker with zero allocations
        let mut io1 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io1);

        // Non-RT scene worker runs diff_states WITHOUT needing the GUI open!
        assert!(plugin.drain_scene_worker_once());

        // Next audio block emits the single diff SysEx packet and adopts new audio_state
        let mut io2 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io2);
        assert_eq!(io2.emitted.len(), 1);
        match io2.emitted[0] {
            NoteEvent::MidiSysEx { message, .. } => {
                assert_eq!(message.as_slice(), &[0xF0, 0x41, 0x10, 2, 30, 0xF7]);
            }
            ref other => panic!("expected diff SysEx for param 2, got {other:?}"),
        }
        assert_eq!(plugin.audio_state.vals, [10, 20, 30, 40]);

        // When GUI eventually refreshes, it mirrors the worker-recalled scene cleanly
        assert!(editor.sync_from_scene_worker());
        assert_eq!(editor.persisted.device_state.vals, [10, 20, 30, 40]);
        assert_eq!(editor.persisted.active_scene, Some(0));

        // Also test incoming MIDI Program Change 1 on Ch 0 triggering Scene 2 (slot 1) with GUI closed
        let mut io3 = TestEventIo::new(vec![NoteEvent::MidiProgramChange {
            timing: 4,
            channel: 0,
            program: 1,
        }]);
        plugin.process_rt_step(256, &mut io3);
        // Consumed (not passed through raw)
        assert!(io3.emitted.is_empty());
        assert!(plugin.drain_scene_worker_once());
        let mut io4 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io4);
        assert_eq!(plugin.audio_state.vals, [10, 20, 99, 40]);
        assert!(editor.sync_from_scene_worker());
        assert_eq!(editor.persisted.device_state.vals, [10, 20, 99, 40]);
        assert_eq!(editor.persisted.active_scene, Some(1));
    }

    #[test]
    fn atomic_follow_part_stem_gate_and_audition_work_in_rt_process() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;

        // Enable Follow-Active-Part -> Ch 3 atomically
        plugin.persist_sync.store_follow_enabled(true);
        plugin.persist_sync.store_active_part_channel(Some(3));

        // Send Note On C4 on Ch 0 -> remapped to Ch 3
        let mut io1 = TestEventIo::new(vec![NoteEvent::NoteOn {
            timing: 0,
            voice_id: VoiceID::Wildcard,
            channel: Channel::Number(0),
            key: Key::Number(60),
            velocity: 0.8,
        }]);
        plugin.process_rt_step(256, &mut io1);
        assert_eq!(io1.emitted.len(), 1);
        assert!(matches!(
            io1.emitted[0],
            NoteEvent::NoteOn {
                channel: Channel::Number(3),
                key: Key::Number(60),
                ..
            }
        ));

        // Switch active part to Ch 5 AND mute Ch 3 via atomic StemGate!
        plugin.persist_sync.store_active_part_channel(Some(5));
        let mut gate = StemGate::new();
        gate.muted[3] = true;
        plugin.persist_sync.store_stem_gate(gate);

        // Release C4 on Ch 0 -> MUST still emit Note Off on original Ch 3 despite mute & part switch!
        let mut io2 = TestEventIo::new(vec![NoteEvent::NoteOff {
            timing: 2,
            voice_id: VoiceID::Wildcard,
            channel: Channel::Number(0),
            key: Key::Number(60),
            velocity: 0.0,
        }]);
        plugin.process_rt_step(256, &mut io2);
        assert_eq!(io2.emitted.len(), 1);
        assert!(matches!(
            io2.emitted[0],
            NoteEvent::NoteOff {
                channel: Channel::Number(3),
                key: Key::Number(60),
                ..
            }
        ));

        // Mute Ch 5: Note On on Ch 0 (remapped to Ch 5) is blocked by StemGate
        gate.muted[5] = true;
        plugin.persist_sync.store_stem_gate(gate);
        let mut io3 = TestEventIo::new(vec![NoteEvent::NoteOn {
            timing: 0,
            voice_id: VoiceID::Wildcard,
            channel: Channel::Number(0),
            key: Key::Number(64),
            velocity: 0.8,
        }]);
        plugin.process_rt_step(256, &mut io3);
        assert!(io3.emitted.is_empty());

        // Trigger 100 ms Audition C4 on Ch 2 over rtrb -> Note On now, Note Off after 4800 samples @ 48 kHz
        let mut editor = plugin.initial_editor.take().unwrap();
        editor
            .to_audio_tx
            .push(UiToAudio::Audition(AuditionTrigger::single_note(
                0, 2, 60, 100, 100,
            )))
            .unwrap();
        let mut io4 = TestEventIo::new(Vec::new());
        let st4 = plugin.process_rt_step(2400, &mut io4); // 50 ms
        assert_eq!(st4, ProcessStatus::KeepAlive);
        assert_eq!(io4.emitted.len(), 1);
        assert!(matches!(
            io4.emitted[0],
            NoteEvent::NoteOn {
                channel: Channel::Number(2),
                key: Key::Number(60),
                ..
            }
        ));

        let mut io5 = TestEventIo::new(Vec::new());
        let st5 = plugin.process_rt_step(2400, &mut io5); // +50 ms = 100 ms total
        assert_eq!(st5, ProcessStatus::Normal);
        assert_eq!(io5.emitted.len(), 1);
        assert!(matches!(
            io5.emitted[0],
            NoteEvent::NoteOff {
                channel: Channel::Number(2),
                key: Key::Number(60),
                ..
            }
        ));
    }

    #[test]
    fn closed_gui_scene_recall_survives_full_gui_ring_macro_edits_and_persists_state() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;

        let mut editor = plugin.initial_editor.take().unwrap();
        editor.persisted.device_state.vals = [10, 20, 30, 40];
        editor.persisted.capture_scene(0, Some("Verse".to_string()));
        editor.persisted.device_state.vals = [10, 20, 99, 40];
        editor
            .persisted
            .capture_scene(1, Some("Chorus".to_string()));
        editor.sync_shared_scenes();
        editor.persist_state_to_params();
        editor
            .to_audio_tx
            .push(UiToAudio::SyncState(Box::new(
                editor.persisted.device_state.clone(),
            )))
            .unwrap();

        let mut io0 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io0);
        // Drain DropOldState from initial sync, then deliberately fill `to_gui_tx` to capacity
        // to simulate a closed CLAP editor window that never drains `from_audio_rx`.
        let _ = editor.drain_audio_notifications();
        while !plugin.to_gui_tx.is_full() {
            plugin
                .to_gui_tx
                .push(AudioToUi::BankTakeoverSnapshot([false; 8]))
                .unwrap();
        }
        assert!(plugin.to_gui_tx.is_full());

        // 1. With GUI closed & `to_gui_tx` FULL, automate Macro 1 -> 1.0 (param 0 = 127)
        unsafe {
            plugin.params.macro_1._internal_set_normalized_value(1.0);
        }
        let mut io1 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io1);
        assert_eq!(plugin.audio_state.vals[0], 127);

        // 2. Automate `scene_select` -> Scene 1 (slot 0: [10, 20, 30, 40]) while `to_gui_tx` is STILL FULL!
        unsafe {
            plugin
                .params
                .scene_select
                ._internal_set_normalized_value(1.0 / 16.0);
        }
        let mut io2 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io2);
        assert!(plugin.drain_scene_worker_once());

        // Next RT blocks (100 ms total @ 48 kHz to clear 30 ms SysEx pacing after Macro 1)
        // MUST apply worker SyncState (returning old Box to `worker_drop_tx`, NOT `to_gui_tx`)
        // and emit diffs for BOTH param 0 (127 -> 10) AND param 2 (99 -> 30)!
        let mut io3 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(4800, &mut io3);
        assert_eq!(plugin.audio_state.vals, [10, 20, 30, 40]);
        let sysex_payloads: Vec<Vec<u8>> = io3
            .emitted
            .iter()
            .filter_map(|ev| match ev {
                NoteEvent::MidiSysEx { message, .. } => Some(message.as_slice().to_vec()),
                _ => None,
            })
            .collect();
        assert!(
            sysex_payloads.contains(&vec![0xF0, 0x41, 0x10, 0, 10, 0xF7]),
            "worker must diff against macro-updated live_state and restore param 0 -> 10: {sysex_payloads:?}"
        );
        assert!(
            sysex_payloads.contains(&vec![0xF0, 0x41, 0x10, 2, 30, 0xF7]),
            "worker must restore param 2 -> 30: {sysex_payloads:?}"
        );

        // Worker drains its returned Box cleanly
        assert!(plugin.drain_scene_worker_once());

        // 3. `params.state_json` was updated for DAW project saves without bumping `host_load_gen`
        assert_eq!(plugin.params.state_json.host_load_gen(), 0);
        let saved: HostPersistedState<TestDevice> =
            serde_json::from_str(&plugin.params.state_json.read_clone()).unwrap();
        assert_eq!(saved.device_state.vals, [10, 20, 30, 40]);
        assert_eq!(saved.active_scene, Some(0));

        // 4. If host now calls `state.load()` (preset switch), GUI reload must NOT be
        //    clobbered by the earlier `worker_recall_gen` when `sync_from_scene_worker()` runs.
        let mut host_preset = HostPersistedState::for_device(
            &TestDevice,
            TestState {
                vals: [77, 88, 0, 0],
            },
        );
        host_preset.auto_sync_on_load = false;
        plugin
            .params
            .state_json
            .set(serde_json::to_string(&host_preset).unwrap());

        editor.reload_if_host_restored();
        assert!(!editor.sync_from_scene_worker());
        assert_eq!(editor.persisted.device_state.vals, [77, 88, 0, 0]);
    }

    #[test]
    fn hardware_sysex_ingestion_updates_state_without_echoing_feedback() {
        #[derive(Default)]
        struct PullDevice;

        impl SynthDevice for PullDevice {
            type State = TestState;
            type ParamId = TestParam;
            type EditCmd = TestCmd;
            fn name(&self) -> &'static str {
                "Pull Synth"
            }
            fn clap_id(&self) -> &'static str {
                "com.test.pull"
            }
            fn vendor(&self) -> &'static str {
                "Test"
            }
            fn supports_hardware_pull(&self) -> bool {
                true
            }
            fn ingest_hardware_midi(
                &self,
                state: &mut Self::State,
                _port: u8,
                raw_msg: &[u8],
            ) -> IngestOutcome<Self::ParamId> {
                if raw_msg.len() == 6 && raw_msg[0] == 0xF0 && raw_msg[5] == 0xF7 {
                    let idx = usize::from(raw_msg[3]).min(3);
                    state.vals[idx] = raw_msg[4];
                    return IngestOutcome::StateChanged {
                        touched_param: Some(TestParam::P(idx)),
                        request_pull: false,
                    };
                }
                if raw_msg.len() == 3 && (raw_msg[0] & 0xF0) == 0xB0 && raw_msg[1] == 74 {
                    state.vals[0] = raw_msg[2];
                    return IngestOutcome::StateChanged {
                        touched_param: Some(TestParam::P(0)),
                        request_pull: false,
                    };
                }
                if raw_msg.len() == 2 && (raw_msg[0] & 0xF0) == 0xC0 {
                    return IngestOutcome::StateChanged {
                        touched_param: None,
                        request_pull: true,
                    };
                }
                IngestOutcome::Ignored
            }
            fn recognizes_hardware_cc(&self, _state: &Self::State, _channel: u8, cc: u8) -> bool {
                cc == 74
            }
            fn recognizes_hardware_pc(&self, _state: &Self::State, _channel: u8, _program: u8) -> bool {
                true
            }
            fn request_hardware_state(&self, _state: &Self::State, out: &mut OutboundQueue) {
                out.push(OutboundPacket::sysex(
                    0,
                    &[0xF0, 0x43, 0x20, 0x7F, 0x1C, 0x05, 0x0E, 0x0F, 0x00, 0xF7],
                    None,
                ));
            }
            fn apply_edit(&self, s: &mut Self::State, c: Self::EditCmd, q: &mut OutboundQueue) {
                TestDevice.apply_edit(s, c, q);
            }
            fn get_param_norm(&self, s: &Self::State, id: &Self::ParamId) -> Option<f32> {
                TestDevice.get_param_norm(s, id)
            }
            fn set_param_norm(
                &self,
                s: &mut Self::State,
                id: &Self::ParamId,
                n: f32,
                q: &mut OutboundQueue,
            ) {
                TestDevice.set_param_norm(s, id, n, q);
            }
            fn context_bank(&self, s: &Self::State, t: u8) -> [Option<Self::ParamId>; 8] {
                TestDevice.context_bank(s, t)
            }
            fn reset_messages(&self, _s: &Self::State, _q: &mut OutboundQueue) {}
            fn sync_diff(&self, s: &Self::State, q: &mut OutboundQueue) {
                TestDevice.sync_diff(s, q);
            }
        }

        #[derive(Default)]
        struct PullUi;
        impl SynthUi<PullDevice> for PullUi {
            fn active_tab_id(&self) -> u8 {
                0
            }
            fn ui(&mut self, _: &mut egui::Ui, _: &PullDevice, _: &mut HostUiContext<'_, PullDevice>) {}
        }

        let mut plugin = MidiHostClap::<PullDevice, PullUi>::new(PullDevice);
        plugin.sample_rate_hz = 48_000.0;
        let mut editor = plugin.initial_editor.take().unwrap();

        let incoming_sx = FixedSysEx::from_slice(&[0xF0, 0x43, 0x10, 2, 111, 0xF7]).unwrap();
        let mut io1 = TestEventIo::new(vec![NoteEvent::MidiSysEx {
            timing: 5,
            message: incoming_sx,
        }]);
        plugin.process_rt_step(256, &mut io1);
        // Incoming hardware SysEx MUST NOT be echoed back out
        assert!(io1.emitted.is_empty(), "incoming hardware SysEx must not echo");

        // Control worker runs ingest_hardware_midi() off the RT thread
        assert!(plugin.drain_scene_worker_once());

        // Next RT block adopts updated audio_state with ZERO outbound SysEx
        let mut io2 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io2);
        assert!(io2.emitted.is_empty(), "hardware ingestion must not emit Parameter Change/Bulk Dump");
        assert_eq!(plugin.audio_state.vals[2], 111);

        // Editor mirrors ingested state cleanly
        assert!(editor.sync_from_hw_ingest());
        assert_eq!(editor.persisted.device_state.vals[2], 111);

        // Host Track In fallback: recognized CC (74) is consumed & ingested with ZERO echo,
        // while unrecognized CC (1 = Mod Wheel) passes through to hardware.
        // Also test Macro zero-echo guard: P(0) is Macro 1's target, so syncing P(0) must NOT
        // trigger Macro 1 echo on subsequent process_rt_step().
        plugin.persist_sync.hw_sync_enabled.store(true, Ordering::Release);
        plugin.persist_sync.hw_sync_use_host_track_in.store(true, Ordering::Release);
        let mut io3 = TestEventIo::new(vec![
            NoteEvent::MidiCC {
                timing: 1,
                channel: 0,
                cc: 74,
                value: 90.0 / 127.0,
            },
            NoteEvent::MidiCC {
                timing: 2,
                channel: 0,
                cc: 1,
                value: 0.5,
            },
        ]);
        plugin.process_rt_step(256, &mut io3);
        assert_eq!(io3.emitted.len(), 1, "only unrecognized CC 1 should pass through");
        assert!(matches!(io3.emitted[0], NoteEvent::MidiCC { cc: 1, .. }));

        assert!(plugin.drain_scene_worker_once());
        let mut io4 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io4);
        assert!(io4.emitted.is_empty(), "zero-echo Macro guard must not echo P(0) back out");
        assert_eq!(plugin.audio_state.vals[0], 90);

        // Program Change triggers debounced Dump Request after 150 ms
        let mut io5 = TestEventIo::new(vec![NoteEvent::MidiProgramChange {
            timing: 0,
            channel: 0,
            program: 5,
        }]);
        plugin.process_rt_step(256, &mut io5);
        assert!(io5.emitted.is_empty(), "recognized PC must be consumed in Host Track In mode");
        assert!(plugin.drain_scene_worker_once());
        std::thread::sleep(Duration::from_millis(160));
        assert!(plugin.drain_scene_worker_once());
        let mut io6 = TestEventIo::new(Vec::new());
        plugin.process_rt_step(256, &mut io6);
        assert_eq!(io6.emitted.len(), 1, "debounced Dump Request must be emitted");
        assert!(matches!(io6.emitted[0], NoteEvent::MidiSysEx { .. }));
    }

    #[test]
    fn rt_process_sync_modulator_emits_beat_locked_ccs_with_monotonic_timing() {
        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;
        let mut editor = plugin.initial_editor.take().unwrap();

        let mut cfg = ModLaneConfig::default_for_lane(0);
        cfg.enabled = true;
        cfg.channel = 2;
        cfg.cc = 74;
        cfg.depth = 1.0;
        cfg.offset = 0.5;
        cfg.mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::SawUp);
        cfg.sync_rate = midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Quarter);

        let mut lanes = [ModLaneConfig::default_for_lane(0); NUM_MOD_LANES];
        lanes[0] = cfg;
        editor.to_audio_tx.push(UiToAudio::SyncModulators(lanes)).unwrap();

        let mut io1 = TestEventIo::new(vec![NoteEvent::NoteOn {
            timing: 3,
            voice_id: VoiceID::Wildcard,
            channel: Channel::Number(0),
            key: Key::Number(60),
            velocity: 0.75,
        }]);
        let status = plugin.process_rt_step_with_transport(
            2400,
            TransportInfo {
                bpm: 120.0,
                playing: true,
                pos_beats: Some(0.5),
            },
            &mut io1,
        );
        assert_eq!(status, ProcessStatus::KeepAlive);
        assert_eq!(io1.emitted.len(), 2);
        assert!(io1.emitted[0].timing() <= io1.emitted[1].timing());
        assert!(matches!(
            io1.emitted[1],
            NoteEvent::MidiCC {
                channel: 2,
                cc: 74,
                value,
                ..
            } if (value - (64.0 / 127.0)).abs() < 0.02
        ));
    }

    #[test]
    fn rt_stress_10000_callbacks_zero_dropped_note_offs_and_bounded_wire_util() {
        use std::collections::BTreeMap;

        let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
        plugin.sample_rate_hz = 48_000.0;
        assert!(plugin.audio_queue.is_fixed_capacity());

        let mut editor = plugin.initial_editor.take().unwrap();

        let mut lanes = [ModLaneConfig::default_for_lane(0); NUM_MOD_LANES];
        lanes[0].enabled = true;
        lanes[0].channel = 0;
        lanes[0].cc = 74;
        lanes[0].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::Sine);
        lanes[0].sync_rate = midi_host_core::ModRate::FreeHz(3.5);
        lanes[0].max_tx_hz = 45.0;

        lanes[1].enabled = true;
        lanes[1].channel = 1;
        lanes[1].cc = 16;
        lanes[1].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::Triangle);
        lanes[1].sync_rate = midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Eighth);
        lanes[1].max_tx_hz = 45.0;

        lanes[2].enabled = true;
        lanes[2].channel = 2;
        lanes[2].cc = 17;
        lanes[2].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::SawUp);
        lanes[2].sync_rate =
            midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Sixteenth);
        lanes[2].max_tx_hz = 45.0;

        lanes[3].enabled = true;
        lanes[3].channel = 3;
        lanes[3].cc = 71;
        lanes[3].mode = ModLaneConfig::default_step_seq();
        lanes[3].sync_rate =
            midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Sixteenth);
        lanes[3].max_tx_hz = 45.0;

        editor
            .to_audio_tx
            .push(UiToAudio::SyncModulators(lanes))
            .unwrap();

        const BLOCK_SAMPLES: u32 = 128;
        const BPM: f64 = 132.0;

        let mut active_notes: BTreeMap<(u8, u8), i32> = BTreeMap::new();
        let mut total_note_on: usize = 0;
        let mut total_note_off: usize = 0;
        let mut total_mod_cc: usize = 0;
        let mut total_sysex: usize = 0;
        let mut max_wire_util: f32 = 0.0;
        let mut tail_max_util: f32 = 0.0;

        for block in 0..10_000u32 {
            // Drain GUI notifications regularly so ring buffers remain open
            if block % 32 == 0 {
                let _ = editor.drain_audio_notifications();
            }

            // Every 250 blocks (< 9500), inject a 12-packet SysEx burst (11-byte DT1 packets)
            if block % 250 == 0 && block < 9_500 {
                for slot in 0u8..12u8 {
                    let v = ((block / 250 + u32::from(slot)) % 128) as u8;
                    let pkt = OutboundPacket::sysex(
                        0,
                        &[0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, slot, v, 0x00, 0xF7],
                        None,
                    );
                    editor
                        .to_audio_tx
                        .push(UiToAudio::Outbound {
                            packet: pkt,
                            ordered: false,
                            min_post_cooldown_ms: 0,
                        })
                        .unwrap();
                }
            }

            // Every 500 blocks (< 9200), trigger an Audition triad on ch 4
            if block % 500 == 125 && block < 9_200 {
                editor
                    .to_audio_tx
                    .push(UiToAudio::Audition(AuditionTrigger::for_mode(
                        0,
                        4,
                        midi_host_core::AuditionMode::Triad,
                    )))
                    .unwrap();
            }

            // Inject chord Note Ons and Note Offs
            let mut incoming = Vec::new();
            if block % 50 == 0 && block < 9_800 {
                let ch = ((block / 50) % 4) as u8;
                for (idx, key) in [60u8, 64, 67, 71].into_iter().enumerate() {
                    incoming.push(NoteEvent::NoteOn {
                        timing: (idx as u32) * 8,
                        voice_id: VoiceID::Wildcard,
                        channel: Channel::Number(ch),
                        key: Key::Number(key),
                        velocity: 0.85,
                    });
                }
            }
            if block >= 20 && (block - 20) % 50 == 0 && (block - 20) < 9_800 {
                let ch = (((block - 20) / 50) % 4) as u8;
                for (idx, key) in [60u8, 64, 67, 71].into_iter().enumerate() {
                    incoming.push(NoteEvent::NoteOff {
                        timing: (idx as u32) * 8 + 4,
                        voice_id: VoiceID::Wildcard,
                        channel: Channel::Number(ch),
                        key: Key::Number(key),
                        velocity: 0.0,
                    });
                }
            }

            let pos_beats = (f64::from(block) * f64::from(BLOCK_SAMPLES) / 48_000.0) * (BPM / 60.0);
            let mut io = TestEventIo::new(incoming);
            plugin.process_rt_step_with_transport(
                BLOCK_SAMPLES,
                TransportInfo {
                    bpm: BPM,
                    playing: true,
                    pos_beats: Some(pos_beats),
                },
                &mut io,
            );

            // Strictly monotonic timestamps within [0, BLOCK_SAMPLES)
            let mut prev_t = 0u32;
            for ev in &io.emitted {
                let t = ev.timing();
                assert!(t < BLOCK_SAMPLES, "timing {t} >= {BLOCK_SAMPLES}");
                assert!(t >= prev_t, "non-monotonic timing {t} < {prev_t}");
                prev_t = t;

                match *ev {
                    NoteEvent::NoteOn {
                        channel: Channel::Number(ch),
                        key: Key::Number(k),
                        velocity,
                        ..
                    } => {
                        if velocity > 0.0 {
                            total_note_on += 1;
                            *active_notes.entry((ch, k)).or_insert(0) += 1;
                        } else {
                            total_note_off += 1;
                            *active_notes.entry((ch, k)).or_insert(0) -= 1;
                        }
                    }
                    NoteEvent::NoteOff {
                        channel: Channel::Number(ch),
                        key: Key::Number(k),
                        ..
                    } => {
                        total_note_off += 1;
                        *active_notes.entry((ch, k)).or_insert(0) -= 1;
                    }
                    NoteEvent::MidiCC {
                        cc: 74 | 16 | 17 | 71,
                        ..
                    } => {
                        total_mod_cc += 1;
                    }
                    NoteEvent::MidiSysEx { .. } => {
                        total_sysex += 1;
                    }
                    _ => {}
                }
            }

            let util = plugin.audio_telemetry.utilization();
            if util > max_wire_util {
                max_wire_util = util;
            }
            if block >= 9_900 && util > tail_max_util {
                tail_max_util = util;
            }
        }

        assert!(total_note_on > 700, "expected >= 700 note ons, got {total_note_on}");
        assert_eq!(
            total_note_off, total_note_on,
            "zero Note Offs may be dropped ({total_note_off} vs {total_note_on})"
        );
        assert!(
            active_notes.values().all(|&cnt| cnt == 0),
            "stuck notes remaining: {active_notes:?}"
        );
        assert_eq!(plugin.audio_voices.total_held_voices, 0);
        assert_eq!(plugin.audio_queue.dropped_count(), 0);
        assert!(total_mod_cc > 500, "expected active 4-lane modulator CCs, got {total_mod_cc}");
        assert!(total_sysex > 300, "expected SysEx bursts drained, got {total_sysex}");
        assert!(
            max_wire_util < 1.25,
            "wire utilization exceeded safe bound: {max_wire_util}"
        );
        assert!(
            tail_max_util <= 0.85,
            "tail wire utilization stayed too high: {tail_max_util}"
        );
    }
}
