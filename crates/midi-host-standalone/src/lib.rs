//! Generic standalone `eframe` + `midir` host runner for any [`SynthDevice`] + [`SynthUi`].
//!
//! Features:
//! - Hardware MIDI Out & Hardware MIDI In port selection with live refresh
//! - Optional Linux ALSA virtual MIDI input port (`"<Device Name> In"`) via
//!   `midir::os::unix::VirtualInput` so DAWs (REAPER, Renoise, etc.) can route
//!   note/CC streams into the host for clean note + SysEx merging onto hardware
//! - Incoming MIDI from both Hardware MIDI In and VirtualInput routed through
//!   [`MidiLearnEngine::handle_incoming_midi`] (Vital-style CC Learn, soft
//!   takeover, and 8-knob Context Bank) before forwarding `PassThrough` events
//! - Low-latency unthrottled channel MIDI forwarding combined with paced,
//!   coalescing SysEx draining honoring `sysex_cooldown_ms`

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use midi_host_core::{
    is_midi_realtime, AuditionScheduler, HostPersistedState, IngestOutcome, InputRouter,
    LiveNoteTracker, MidiAction, MidiLearnEngine, ModulatorSnapshot, OutboundPacket, OutboundQueue,
    SoftwareModulatorEngine, StemGate, SynthDevice, TelemetrySnapshot, VoiceActivityTracker,
    WireTelemetry, DEFAULT_SMF_BPM, MAX_PACKET_LEN,
};
use midi_host_ui::{
    render_host_toolbar, HostSessionState, HostToolbarState, HostUiAction, HostUiContext, SynthUi,
};
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

#[cfg(unix)]
use midir::os::unix::VirtualInput;

struct HostEngine<D: SynthDevice> {
    device: D,
    persisted: HostPersistedState<D>,
    learn: MidiLearnEngine<D::ParamId>,
    active_tab_id: u8,
    conn: Option<MidiOutputConnection>,
    conn_b: Option<MidiOutputConnection>,
    queue: OutboundQueue,
    router: InputRouter,
    stem_gate: StemGate,
    audition: AuditionScheduler,
    modulator: SoftwareModulatorEngine,
    telemetry: WireTelemetry,
    voices: VoiceActivityTracker,
    manual_bpm: f64,
    last_active_ch: Option<u8>,
    last_tick: Instant,
    tx_channel_count: u64,
    tx_sysex_count: u64,
    consumed_cc_count: u64,
    rx_hw_count: u64,
    pending_hw_undo_prev: Option<D::State>,
    last_hw_touched: Option<(D::ParamId, Instant)>,
    last_hw_activity: Option<Instant>,
    pending_pull_deadline: Option<Instant>,
    last_error: Option<String>,
    last_learn_notice: Option<String>,
    egui_ctx: Option<egui::Context>,
}

impl<D: SynthDevice> HostEngine<D> {
    fn new(device: D) -> Self {
        let persisted = HostPersistedState::for_device(&device, D::State::default());
        let cooldown = persisted.sysex_cooldown_ms;
        let learn = MidiLearnEngine::new(persisted.midi_learn.clone());
        let last_active_ch = device.active_part_channel(&persisted.device_state);
        let (muted, soloed) = device.stem_gate_masks(&persisted.device_state);
        let mut stem_gate = StemGate::new();
        stem_gate.set_masks(muted, soloed);
        let modulator = SoftwareModulatorEngine::new(persisted.modulators);
        Self {
            device,
            persisted,
            learn,
            active_tab_id: 0,
            conn: None,
            conn_b: None,
            queue: OutboundQueue::new(cooldown),
            router: InputRouter::new(),
            stem_gate,
            audition: AuditionScheduler::new(),
            modulator,
            telemetry: WireTelemetry::new(),
            voices: VoiceActivityTracker::new(),
            manual_bpm: DEFAULT_SMF_BPM,
            last_active_ch,
            last_tick: Instant::now(),
            tx_channel_count: 0,
            tx_sysex_count: 0,
            consumed_cc_count: 0,
            rx_hw_count: 0,
            pending_hw_undo_prev: None,
            last_hw_touched: None,
            last_hw_activity: None,
            pending_pull_deadline: None,
            last_error: None,
            last_learn_notice: None,
            egui_ctx: None,
        }
    }

    /// Synchronizes `stem_gate` and `active_part_channel` (releasing held sustain
    /// on the old channel if Follow-Active-Part switched parts while sustain was held).
    fn sync_routing_from_state(&mut self) {
        let (muted, soloed) = self.device.stem_gate_masks(&self.persisted.device_state);
        self.stem_gate.set_masks(muted, soloed);

        let cur_active = self
            .device
            .active_part_channel(&self.persisted.device_state);
        if cur_active != self.last_active_ch {
            self.last_active_ch = cur_active;
            let port = self.device.output_port(&self.persisted.device_state);
            let queue = &mut self.queue;
            self.router.on_active_part_changed(cur_active, |rel| {
                queue.push(OutboundPacket::channel(port, rel));
            });
        }
    }

    fn telemetry_snapshot(&self) -> TelemetrySnapshot {
        self.telemetry
            .snapshot(self.queue.sysex_len(), &self.voices)
    }

    fn modulator_snapshot(&self) -> ModulatorSnapshot {
        self.modulator.snapshot()
    }

    /// Advances pacing, audition, modulator, and telemetry timers by elapsed wall-clock time and transmits ready packets.
    /// Returns `true` if any packets were drained/transmitted.
    fn tick_and_drain(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_tick);
        let elapsed_us = elapsed.as_micros().min(u128::from(u64::MAX)) as u64;
        self.last_tick = now;
        if elapsed_us > 0 {
            self.queue.advance_us(elapsed_us);
            self.audition.step_duration(elapsed, &mut self.queue);
            self.telemetry.advance_us(elapsed_us);
            self.voices.decay_us(elapsed_us);
            if self.modulator.has_enabled_lanes() {
                let port = self.device.output_port(&self.persisted.device_state);
                let util = self.telemetry.utilization();
                self.modulator
                    .step_duration(elapsed, self.manual_bpm, port, util, &mut self.queue);
            }
        }
        if self.pending_pull_deadline.is_some_and(|d| now >= d) {
            self.pending_pull_deadline = None;
            self.device
                .request_hardware_state(&self.persisted.device_state, &mut self.queue);
        }

        let mut ready = Vec::new();
        self.queue.drain_ready(|pkt| ready.push(pkt));
        let did_drain = !ready.is_empty();

        for pkt in ready {
            self.telemetry.record_tx(pkt.as_slice().len());
            self.voices.observe_midi(pkt.as_slice());
            let is_port_b = pkt.port == 1;
            let target_conn = if is_port_b {
                self.conn_b.as_mut()
            } else {
                self.conn.as_mut()
            };
            if let Some(conn) = target_conn {
                match conn.send(pkt.as_slice()) {
                    Ok(()) => {
                        if pkt.is_sysex {
                            self.tx_sysex_count += 1;
                        } else {
                            self.tx_channel_count += 1;
                        }
                    }
                    Err(err) => {
                        self.last_error = Some(format!("MIDI send error: {err}"));
                        if is_port_b {
                            self.conn_b = None;
                        } else {
                            self.conn = None;
                        }
                        break;
                    }
                }
            }
        }
        did_drain
    }

    /// Ingests MIDI/SysEx received from the connected synthesizer hardware port
    /// (front-panel edits and Dump Request replies) into device state WITHOUT
    /// echoing anything back to hardware (preventing MIDI feedback loops).
    fn handle_hardware_incoming(&mut self, msg: &[u8]) {
        if msg.is_empty() || is_midi_realtime(msg) || msg[0] >= 0xF8 {
            return;
        }
        // Always allow SysEx (e.g. manual Pull from Hardware Bulk Dumps);
        // gate live CC / Program Change mirroring on `hardware_sync_enabled`.
        if msg[0] != 0xF0 && !self.persisted.hardware_sync_enabled {
            return;
        }
        let pre_snapshot = if self.pending_hw_undo_prev.is_none() {
            Some(self.persisted.device_state.clone())
        } else {
            None
        };
        match self
            .device
            .ingest_hardware_midi(&mut self.persisted.device_state, 0, msg)
        {
            IngestOutcome::StateChanged {
                touched_param,
                request_pull,
            } => {
                if let Some(prev) = pre_snapshot {
                    self.pending_hw_undo_prev = Some(prev);
                }
                let now = Instant::now();
                self.rx_hw_count += 1;
                self.last_hw_activity = Some(now);
                self.persisted.active_scene = None;
                if let Some(param) = touched_param {
                    self.learn.unlatch_param_in_context(
                        &self.device,
                        &self.persisted.device_state,
                        self.active_tab_id,
                        &param,
                    );
                    self.last_hw_touched = Some((param, now));
                } else {
                    self.learn.unlatch_all();
                }
                if request_pull {
                    self.pending_pull_deadline = Some(now + Duration::from_millis(150));
                }
                self.sync_routing_from_state();
                self.last_learn_notice = Some("Synced state from hardware".to_string());
                if let Some(ctx) = &self.egui_ctx {
                    ctx.request_repaint();
                }
            }
            IngestOutcome::Partial | IngestOutcome::Ignored => {}
        }
    }

    /// Routes an incoming MIDI message from a hardware or virtual input port
    /// through [`MidiLearnEngine::handle_incoming_midi_with_scenes_ex`] and forwards
    /// [`MidiAction::PassThrough`] packets to the hardware output queue.
    fn handle_incoming(&mut self, msg: &[u8]) {
        if msg.is_empty() || msg.len() > MAX_PACKET_LEN {
            return;
        }
        // Ignore Active Sensing (0xFE) to avoid unnecessary traffic
        if msg[0] == 0xFE {
            return;
        }

        let was_armed = self.learn.is_armed();
        let (action, recalled_slot) = self.learn.handle_incoming_midi_with_scenes_ex(
            &self.device,
            &mut self.persisted,
            self.active_tab_id,
            msg,
            &mut self.queue,
        );

        match action {
            MidiAction::Consumed => {
                self.consumed_cc_count += 1;
                if let Some(slot) = recalled_slot {
                    self.last_learn_notice = Some(format!("MIDI recalled Scene {}", slot + 1));
                    self.sync_routing_from_state();
                } else if was_armed && !self.learn.is_armed() {
                    self.persisted.midi_learn = self.learn.table.clone();
                    if msg.len() == 3 {
                        let ch = (msg[0] & 0x0F) + 1;
                        let cc = msg[1] & 0x7F;
                        self.last_learn_notice = Some(format!("MIDI Learn bound Ch {ch} CC#{cc}"));
                    }
                }
                self.tick_and_drain();
                if let Some(ctx) = &self.egui_ctx {
                    ctx.request_repaint();
                }
            }
            MidiAction::PassThrough => {
                let port = self.device.output_port(&self.persisted.device_state);
                let is_sysex = msg[0] == 0xF0;
                if is_sysex {
                    self.queue.push(OutboundPacket::sysex(port, msg, None));
                } else {
                    let active_ch = self
                        .device
                        .active_part_channel(&self.persisted.device_state);
                    let stem_gate = self.stem_gate;
                    let queue = &mut self.queue;
                    let modulator = &mut self.modulator;
                    self.router.route_message(msg, active_ch, |routed| {
                        if stem_gate.allows_message(routed) {
                            if routed.len() >= 3
                                && (routed[0] & 0xF0) == 0x90
                                && (routed[2] & 0x7F) > 0
                            {
                                modulator.notify_note_on(routed[0] & 0x0F);
                            }
                            queue.push(OutboundPacket::channel(port, routed));
                        }
                    });
                }
                self.tick_and_drain();
                if let Some(ctx) = &self.egui_ctx {
                    ctx.request_repaint();
                }
            }
        }
    }
}

struct StandaloneApp<D: SynthDevice, U: SynthUi<D>> {
    device_name: &'static str,
    midi_output_ports: &'static [&'static str],
    supports_hardware_pull: bool,
    device_ui: U,
    toolbar: HostToolbarState,
    session: HostSessionState<D::State>,
    live_note_tracker: LiveNoteTracker,
    status_text: String,

    engine: Arc<Mutex<HostEngine<D>>>,
    pacer_stop: Arc<AtomicBool>,
    pacer_thread: Option<JoinHandle<()>>,

    out_ports: Vec<String>,
    selected_out_port: Option<String>,
    selected_out_port_b: Option<String>,

    in_ports: Vec<String>,
    selected_synth_in_port: Option<String>,
    synth_in_conn: Option<MidiInputConnection<()>>,

    selected_in_port: Option<String>,
    hw_in_conn: Option<MidiInputConnection<()>>,

    #[cfg(unix)]
    virtual_in_enabled: bool,
    #[cfg(unix)]
    virtual_in_conn: Option<MidiInputConnection<()>>,
}

impl<D: SynthDevice, U: SynthUi<D>> Drop for StandaloneApp<D, U> {
    fn drop(&mut self) {
        self.pacer_stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.pacer_thread.take() {
            let _ = handle.join();
        }
    }
}

impl<D: SynthDevice, U: SynthUi<D> + Default> StandaloneApp<D, U> {
    fn new(device: D) -> Self {
        let device_name = device.name();
        let midi_output_ports = device.descriptor().midi_output_ports;
        let supports_hardware_pull = device.supports_hardware_pull();
        let slug = device_name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>();

        let engine = Arc::new(Mutex::new(HostEngine::new(device)));
        let pacer_stop = Arc::new(AtomicBool::new(false));

        // Background pacer keeps SysEx & audition Note Offs draining even when unfocused
        let thread_engine = Arc::clone(&engine);
        let thread_stop = Arc::clone(&pacer_stop);
        let pacer_thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                let sleep_ms = {
                    if let Ok(mut guard) = thread_engine.lock() {
                        if guard.tick_and_drain() {
                            if let Some(ctx) = &guard.egui_ctx {
                                ctx.request_repaint();
                            }
                        }
                        let pull_ms = guard.pending_pull_deadline.map(|d| {
                            d.saturating_duration_since(Instant::now())
                                .as_millis()
                                .min(u128::from(u32::MAX)) as u32
                        });
                        let mod_ms = guard.modulator.has_enabled_lanes().then_some(5);
                        let next = [
                            guard.queue.next_ready_in_ms(),
                            guard.audition.next_due_in_ms(),
                            pull_ms,
                            mod_ms,
                        ]
                        .into_iter()
                        .flatten()
                        .min();
                        next.map_or(10, |ms| ms.clamp(1, 10))
                    } else {
                        10
                    }
                };
                thread::sleep(Duration::from_millis(u64::from(sleep_ms)));
            }
        });

        let mut app = Self {
            device_name,
            midi_output_ports,
            supports_hardware_pull,
            device_ui: U::default(),
            toolbar: HostToolbarState::for_device_slug(&slug),
            session: HostSessionState::new(),
            live_note_tracker: LiveNoteTracker::new(),
            status_text: "Ready (select a hardware MIDI Out port to begin)".to_string(),
            engine,
            pacer_stop,
            pacer_thread: Some(pacer_thread),
            out_ports: Vec::new(),
            selected_out_port: None,
            selected_out_port_b: None,
            in_ports: Vec::new(),
            selected_synth_in_port: None,
            synth_in_conn: None,
            selected_in_port: None,
            hw_in_conn: None,
            #[cfg(unix)]
            virtual_in_enabled: false,
            #[cfg(unix)]
            virtual_in_conn: None,
        };
        app.refresh_ports();
        app
    }

    fn refresh_ports(&mut self) {
        self.out_ports.clear();
        if let Ok(midi_out) = MidiOutput::new("midi-host-enum-out") {
            for p in midi_out.ports() {
                if let Ok(name) = midi_out.port_name(&p) {
                    self.out_ports.push(name);
                }
            }
        }

        self.in_ports.clear();
        if let Ok(midi_in) = MidiInput::new("midi-host-enum-in") {
            for p in midi_in.ports() {
                if let Ok(name) = midi_in.port_name(&p) {
                    self.in_ports.push(name);
                }
            }
        }
    }

    fn connect_out_port(&mut self, target_name: Option<String>) {
        // Always close the existing output connection first (avoids exclusive-driver failures
        // and prevents a failed reconnect from leaving the old port open while UI shows "(None)").
        if let Ok(mut guard) = self.engine.lock() {
            guard.conn = None;
        }
        self.selected_out_port = target_name.clone();
        let Some(name) = target_name else {
            self.status_text = "MIDI Out disconnected".to_string();
            return;
        };

        let result = (|| -> Result<MidiOutputConnection, String> {
            let midi_out = MidiOutput::new(self.device_name).map_err(|e| e.to_string())?;
            let port = midi_out
                .ports()
                .into_iter()
                .find(|p| midi_out.port_name(p).ok().as_deref() == Some(name.as_str()))
                .ok_or_else(|| format!("Port not found: {name}"))?;
            midi_out.connect(&port, "hw-out").map_err(|e| e.to_string())
        })();

        match result {
            Ok(conn) => {
                if let Ok(mut guard) = self.engine.lock() {
                    guard.conn = Some(conn);
                    guard.last_error = None;
                    if guard.persisted.hardware_sync_enabled {
                        let HostEngine {
                            device,
                            persisted,
                            queue,
                            ..
                        } = &mut *guard;
                        device.set_hardware_sync_mode(&persisted.device_state, true, queue);
                        device.request_hardware_state(&persisted.device_state, queue);
                    }
                }
                self.status_text = format!("Connected MIDI Out: {name}");
            }
            Err(err) => {
                self.selected_out_port = None;
                self.status_text = format!("Failed to open MIDI Out: {err}");
            }
        }
    }

    fn connect_out_port_b(&mut self, target_name: Option<String>) {
        if let Ok(mut guard) = self.engine.lock() {
            guard.conn_b = None;
        }
        self.selected_out_port_b = target_name.clone();
        let Some(name) = target_name else {
            self.status_text = "MIDI Out B disconnected".to_string();
            return;
        };

        let result = (|| -> Result<MidiOutputConnection, String> {
            let midi_out = MidiOutput::new(self.device_name).map_err(|e| e.to_string())?;
            let port = midi_out
                .ports()
                .into_iter()
                .find(|p| midi_out.port_name(p).ok().as_deref() == Some(name.as_str()))
                .ok_or_else(|| format!("Port B not found: {name}"))?;
            midi_out
                .connect(&port, "hw-out-b")
                .map_err(|e| e.to_string())
        })();

        match result {
            Ok(conn) => {
                if let Ok(mut guard) = self.engine.lock() {
                    guard.conn_b = Some(conn);
                    guard.last_error = None;
                }
                self.status_text = format!("Connected MIDI Out B: {name}");
            }
            Err(err) => {
                self.selected_out_port_b = None;
                self.status_text = format!("Failed to open MIDI Out B: {err}");
            }
        }
    }

    fn connect_synth_in_port(&mut self, target_name: Option<String>) {
        self.synth_in_conn = None;
        self.selected_synth_in_port = target_name.clone();
        if let Ok(mut guard) = self.engine.lock() {
            guard.persisted.hardware_monitor_port_name = target_name.clone();
        }
        let Some(name) = target_name else {
            self.status_text = "Synth Hardware In disconnected".to_string();
            return;
        };

        let engine = Arc::clone(&self.engine);
        let result = (|| -> Result<MidiInputConnection<()>, String> {
            let midi_in = MidiInput::new(self.device_name).map_err(|e| e.to_string())?;
            let port = midi_in
                .ports()
                .into_iter()
                .find(|p| midi_in.port_name(p).ok().as_deref() == Some(name.as_str()))
                .ok_or_else(|| format!("Synth input port not found: {name}"))?;
            midi_in
                .connect(
                    &port,
                    "synth-hw-in",
                    move |_ts, msg, _| {
                        if msg.is_empty() || is_midi_realtime(msg) {
                            return;
                        }
                        if let Ok(mut guard) = engine.lock() {
                            guard.handle_hardware_incoming(msg);
                        }
                    },
                    (),
                )
                .map_err(|e| e.to_string())
        })();

        match result {
            Ok(conn) => {
                self.synth_in_conn = Some(conn);
                if let Ok(mut guard) = self.engine.lock() {
                    if guard.persisted.hardware_sync_enabled {
                        let HostEngine {
                            device,
                            persisted,
                            queue,
                            ..
                        } = &mut *guard;
                        device.set_hardware_sync_mode(&persisted.device_state, true, queue);
                        device.request_hardware_state(&persisted.device_state, queue);
                    }
                }
                self.status_text = format!("Connected Synth Hardware In: {name}");
            }
            Err(err) => {
                self.selected_synth_in_port = None;
                self.status_text = format!("Failed to open Synth Hardware In: {err}");
            }
        }
    }

    fn connect_in_port(&mut self, target_name: Option<String>) {
        self.hw_in_conn = None;
        self.selected_in_port = target_name.clone();
        let Some(name) = target_name else {
            self.status_text = "Hardware MIDI In disconnected".to_string();
            return;
        };

        let engine = Arc::clone(&self.engine);
        let result = (|| -> Result<MidiInputConnection<()>, String> {
            let midi_in = MidiInput::new(self.device_name).map_err(|e| e.to_string())?;
            let port = midi_in
                .ports()
                .into_iter()
                .find(|p| midi_in.port_name(p).ok().as_deref() == Some(name.as_str()))
                .ok_or_else(|| format!("Input port not found: {name}"))?;
            midi_in
                .connect(
                    &port,
                    "hw-in",
                    move |_ts, msg, _| {
                        if let Ok(mut guard) = engine.lock() {
                            guard.handle_incoming(msg);
                        }
                    },
                    (),
                )
                .map_err(|e| e.to_string())
        })();

        match result {
            Ok(conn) => {
                self.hw_in_conn = Some(conn);
                self.status_text = format!("Connected Hardware MIDI In: {name}");
            }
            Err(err) => {
                self.selected_in_port = None;
                self.status_text = format!("Failed to open MIDI In: {err}");
            }
        }
    }

    #[cfg(unix)]
    fn set_virtual_in_enabled(&mut self, enable: bool) {
        if !enable {
            self.virtual_in_conn = None;
            self.virtual_in_enabled = false;
            self.status_text = "Virtual MIDI In disabled".to_string();
            return;
        }

        let backend_name = if cfg!(target_os = "macos") {
            "CoreMIDI"
        } else {
            "ALSA"
        };
        let port_name = format!("{} In", self.device_name);
        let engine = Arc::clone(&self.engine);
        let result = (|| -> Result<MidiInputConnection<()>, String> {
            let midi_in = MidiInput::new(self.device_name).map_err(|e| e.to_string())?;
            midi_in
                .create_virtual(
                    &port_name,
                    move |_ts, msg, _| {
                        if let Ok(mut guard) = engine.lock() {
                            guard.handle_incoming(msg);
                        }
                    },
                    (),
                )
                .map_err(|e| e.to_string())
        })();

        match result {
            Ok(conn) => {
                self.virtual_in_conn = Some(conn);
                self.virtual_in_enabled = true;
                self.status_text =
                    format!("Created {backend_name} virtual MIDI In: \"{port_name}\"");
            }
            Err(err) => {
                self.virtual_in_conn = None;
                self.virtual_in_enabled = false;
                self.status_text = format!("Virtual MIDI In failed: {err}");
            }
        }
    }
}

impl<D: SynthDevice + 'static, U: SynthUi<D> + Default + 'static> eframe::App
    for StandaloneApp<D, U>
{
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Ok(mut guard) = self.engine.lock() {
            if guard.egui_ctx.is_none() {
                guard.egui_ctx = Some(ctx.clone());
            }
            let tab = self.device_ui.active_tab_id();
            if guard.active_tab_id != tab {
                guard.active_tab_id = tab;
                guard.learn.unlatch_context_bank();
            }
            let cooldown = guard.persisted.sysex_cooldown_ms;
            guard.queue.set_cooldown_ms(cooldown);
            guard.tick_and_drain();
            if let Some(prev_hw_state) = guard.pending_hw_undo_prev.take() {
                self.session
                    .history
                    .push_undo_checkpoint_forced(prev_hw_state);
            }
            if let Some(notice) = guard.last_learn_notice.take() {
                self.status_text = notice;
            }
            if let Some(err) = guard.last_error.take() {
                self.status_text = err;
            }
            let pull_ms = guard.pending_pull_deadline.map(|d| {
                d.saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(u128::from(u32::MAX)) as u32
            });
            let next_ms = [
                guard.queue.next_ready_in_ms(),
                guard.audition.next_due_in_ms(),
                pull_ms,
            ]
            .into_iter()
            .flatten()
            .min();
            if let Some(wait_ms) = next_ms {
                ctx.request_repaint_after(Duration::from_millis(u64::from(wait_ms.max(4))));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render_app_ui(ui);
    }
}

impl<D: SynthDevice + 'static, U: SynthUi<D> + Default + 'static> StandaloneApp<D, U> {
    /// Renders a single standalone UI frame into `ui` (shared by `eframe::App::ui` and headless tests).
    fn render_app_ui(&mut self, ui: &mut egui::Ui) {
        let mut pending_cmds = Vec::new();
        let mut pending_actions = Vec::new();
        let mut port_actions_out: Option<Option<String>> = None;
        let mut port_actions_out_b: Option<Option<String>> = None;
        let mut port_actions_synth_in: Option<Option<String>> = None;
        let mut port_actions_in: Option<Option<String>> = None;
        #[cfg(unix)]
        let mut toggle_virt: Option<bool> = None;
        let mut do_refresh = false;

        let (host_bpm, telemetry, mod_snap) = self
            .engine
            .lock()
            .map(|g| (g.manual_bpm, g.telemetry_snapshot(), g.modulator_snapshot()))
            .unwrap_or((
                DEFAULT_SMF_BPM,
                TelemetrySnapshot::default(),
                ModulatorSnapshot::default(),
            ));

        // Top host toolbar
        egui::Panel::top("host_toolbar").show(ui, |ui| {
            let out_ports = &self.out_ports;
            let in_ports = &self.in_ports;
            let midi_output_ports = self.midi_output_ports;
            let supports_pull = self.supports_hardware_pull;
            let selected_out = self.selected_out_port.as_deref();
            let selected_out_b = self.selected_out_port_b.as_deref();
            let selected_synth_in = self.selected_synth_in_port.as_deref();
            let selected_in = self.selected_in_port.as_deref();
            #[cfg(unix)]
            let mut virt = self.virtual_in_enabled;
            #[cfg(unix)]
            let dev_name = self.device_name;
            let active_tab = self.device_ui.active_tab_id();

            if let Ok(mut guard) = self.engine.lock() {
                let secondary_port_active = guard
                    .device
                    .secondary_output_port_active(&guard.persisted.device_state);
                let HostEngine {
                    device,
                    persisted,
                    learn,
                    queue,
                    manual_bpm,
                    last_hw_touched,
                    last_hw_activity,
                    ..
                } = &mut *guard;
                let mut host_ctx =
                    HostUiContext::new(persisted, learn, active_tab, &mut self.status_text)
                        .with_session(&mut self.session)
                        .with_telemetry(*manual_bpm, telemetry)
                        .with_modulator_snapshot(mod_snap)
                        .with_hw_sync_feedback(last_hw_touched.clone(), *last_hw_activity);
                render_host_toolbar(ui, device, &mut host_ctx, queue, &mut self.toolbar, |ui| {
                    ui.add(
                        egui::DragValue::new(manual_bpm)
                            .range(30.0..=300.0)
                            .speed(0.5)
                            .max_decimals(1)
                            .suffix(" BPM"),
                    )
                    .on_hover_text("Manual tempo (BPM) for tempo-synced delay subdivisions");
                    ui.separator();
                    let out_prefix = if midi_output_ports.len() > 1 {
                        midi_output_ports[0]
                    } else if supports_pull {
                        "Synth Out"
                    } else {
                        "Out"
                    };
                    egui::ComboBox::from_id_salt("standalone_midi_out")
                        .selected_text(format!(
                            "{out_prefix}: {}",
                            selected_out.unwrap_or("(None)")
                        ))
                        .width(175.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(selected_out.is_none(), "(None)")
                                .clicked()
                            {
                                port_actions_out = Some(None);
                            }
                            for name in out_ports {
                                if ui
                                    .selectable_label(selected_out == Some(name.as_str()), name)
                                    .clicked()
                                {
                                    port_actions_out = Some(Some(name.clone()));
                                }
                            }
                        });

                    if midi_output_ports.len() > 1 && secondary_port_active {
                        let out_b_prefix = midi_output_ports[1];
                        egui::ComboBox::from_id_salt("standalone_midi_out_b")
                            .selected_text(format!(
                                "{out_b_prefix}: {}",
                                selected_out_b.unwrap_or("(None)")
                            ))
                            .width(175.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(selected_out_b.is_none(), "(None)")
                                    .clicked()
                                {
                                    port_actions_out_b = Some(None);
                                }
                                for name in out_ports {
                                    if ui
                                        .selectable_label(
                                            selected_out_b == Some(name.as_str()),
                                            name,
                                        )
                                        .clicked()
                                    {
                                        port_actions_out_b = Some(Some(name.clone()));
                                    }
                                }
                            });
                    }

                    if supports_pull {
                        egui::ComboBox::from_id_salt("standalone_synth_hw_in")
                            .selected_text(format!(
                                "Synth In: {}",
                                selected_synth_in.unwrap_or("(None)")
                            ))
                            .width(165.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(selected_synth_in.is_none(), "(None)")
                                    .clicked()
                                {
                                    port_actions_synth_in = Some(None);
                                }
                                for name in in_ports {
                                    if ui
                                        .selectable_label(
                                            selected_synth_in == Some(name.as_str()),
                                            name,
                                        )
                                        .clicked()
                                    {
                                        port_actions_synth_in = Some(Some(name.clone()));
                                    }
                                }
                            });
                    }

                    let in_prefix = if supports_pull { "Ctrl In" } else { "In" };
                    egui::ComboBox::from_id_salt("standalone_midi_in")
                        .selected_text(format!("{in_prefix}: {}", selected_in.unwrap_or("(None)")))
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(selected_in.is_none(), "(None)")
                                .clicked()
                            {
                                port_actions_in = Some(None);
                            }
                            for name in in_ports {
                                if ui
                                    .selectable_label(selected_in == Some(name.as_str()), name)
                                    .clicked()
                                {
                                    port_actions_in = Some(Some(name.clone()));
                                }
                            }
                        });

                    #[cfg(unix)]
                    {
                        let backend_hint = if cfg!(target_os = "macos") {
                            "Expose CoreMIDI virtual MIDI input for DAW note routing"
                        } else {
                            "Expose ALSA virtual MIDI input for REAPER / Renoise note routing"
                        };
                        if ui
                            .checkbox(&mut virt, format!("Virtual \"{dev_name} In\""))
                            .on_hover_text(backend_hint)
                            .changed()
                        {
                            toggle_virt = Some(virt);
                        }
                    }

                    if ui.button("Refresh").clicked() {
                        do_refresh = true;
                    }
                });
                pending_cmds.extend(host_ctx.pending_cmds);
                pending_actions.extend(host_ctx.pending_actions);
            }
        });

        if do_refresh {
            self.refresh_ports();
            self.status_text = format!(
                "Refreshed MIDI ports: {} Out, {} In",
                self.out_ports.len(),
                self.in_ports.len()
            );
        }
        if let Some(target) = port_actions_out {
            self.connect_out_port(target);
        }
        if let Some(target) = port_actions_out_b {
            self.connect_out_port_b(target);
        }
        if let Some(target) = port_actions_synth_in {
            self.connect_synth_in_port(target);
        }
        if let Some(target) = port_actions_in {
            self.connect_in_port(target);
        }
        #[cfg(unix)]
        if let Some(enable) = toggle_virt {
            self.set_virtual_in_enabled(enable);
        }

        // Bottom status bar (right-aligned counters first so status text truncates cleanly)
        egui::Panel::bottom("host_status").show(ui, |ui| {
            let (queued_sysex, tx_ch, tx_sx, cc_consumed, rx_hw) = self
                .engine
                .lock()
                .map(|g| {
                    (
                        g.queue.sysex_len(),
                        g.tx_channel_count,
                        g.tx_sysex_count,
                        g.consumed_cc_count,
                        g.rx_hw_count,
                    )
                })
                .unwrap_or((0, 0, 0, 0, 0));
            ui.horizontal(|ui| {
                let stats = if self.supports_hardware_pull {
                    format!(
                        "Tab {} | HwRx:{} | CC:{} | Ch:{} | Sx:{} | Q:{}",
                        self.device_ui.active_tab_id(),
                        rx_hw,
                        cc_consumed,
                        tx_ch,
                        tx_sx,
                        queued_sysex
                    )
                } else {
                    format!(
                        "Tab {} | CC:{} | Ch:{} | Sx:{} | Q:{}",
                        self.device_ui.active_tab_id(),
                        cc_consumed,
                        tx_ch,
                        tx_sx,
                        queued_sysex
                    )
                };
                let avail_w = ui.available_width();
                let stats_w = (stats.len() as f32 * 7.0 + 12.0).min(avail_w * 0.55);
                let status_w = (avail_w - stats_w - 8.0).max(60.0);
                ui.add_sized(
                    egui::Vec2::new(status_w, 18.0),
                    egui::Label::new(&self.status_text).truncate(),
                )
                .on_hover_text(&self.status_text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(stats).monospace().size(11.0))
                            .truncate(),
                    );
                });
            });
        });

        // Main device UI
        let tab_before = self.device_ui.active_tab_id();
        let mut live_note_gate_open = false;
        let mut force_undo_checkpoint = false;
        egui::CentralPanel::default().show(ui, |ui| {
            if let Ok(mut guard) = self.engine.lock() {
                let HostEngine {
                    device,
                    persisted,
                    learn,
                    last_hw_touched,
                    last_hw_activity,
                    ..
                } = &mut *guard;
                let active_ch = device.active_part_channel(&persisted.device_state);
                let live_note = self.live_note_tracker.update(&telemetry, active_ch);
                live_note_gate_open = live_note.is_some_and(|n| n.gate_open);
                let mut host_ctx =
                    HostUiContext::new(persisted, learn, tab_before, &mut self.status_text)
                        .with_session(&mut self.session)
                        .with_telemetry(host_bpm, telemetry)
                        .with_live_note_event(live_note)
                        .with_hw_sync_feedback(last_hw_touched.clone(), *last_hw_activity);
                self.device_ui.ui(ui, device, &mut host_ctx);
                pending_cmds.extend(host_ctx.pending_cmds);
                pending_actions.extend(host_ctx.pending_actions);
                force_undo_checkpoint |= host_ctx.force_undo_checkpoint;
            }
        });

        let tab_after = self.device_ui.active_tab_id();

        // Apply all edit commands & host routing/audition actions produced this frame
        if let Ok(mut guard) = self.engine.lock() {
            if tab_after != tab_before {
                guard.active_tab_id = tab_after;
                guard.learn.unlatch_context_bank();
            }
            let HostEngine {
                device,
                persisted,
                queue,
                router,
                audition,
                modulator,
                ..
            } = &mut *guard;
            modulator.set_configs(persisted.modulators);
            queue.set_cooldown_ms(persisted.sysex_cooldown_ms);
            if !pending_cmds.is_empty() {
                if force_undo_checkpoint {
                    self.session
                        .history
                        .push_undo_checkpoint_forced(persisted.device_state.clone());
                } else {
                    self.session
                        .history
                        .push_undo_checkpoint(persisted.device_state.clone());
                }
                persisted.active_scene = None;
            }
            for cmd in pending_cmds {
                device.apply_edit(&mut persisted.device_state, cmd, queue);
            }
            let port = device.output_port(&persisted.device_state);
            for action in pending_actions {
                match action {
                    HostUiAction::SetFollowActivePart(enabled) => {
                        router.set_enabled(enabled, |rel| {
                            queue.push(OutboundPacket::channel(port, rel));
                        });
                    }
                    HostUiAction::TriggerAudition(req) => {
                        audition.trigger_request(req, queue);
                    }
                    HostUiAction::Panic => {
                        audition.clear();
                        router.reset_active_tracking();
                    }
                    HostUiAction::SetHardwareSyncEnabled(true) => {
                        device.set_hardware_sync_mode(&persisted.device_state, true, queue);
                        device.request_hardware_state(&persisted.device_state, queue);
                    }
                    _ => {}
                }
            }
            guard.sync_routing_from_state();
            guard.tick_and_drain();
            let next_ms = match (
                guard.queue.next_ready_in_ms(),
                guard.audition.next_due_in_ms(),
            ) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let anim_ms = if guard.telemetry.bytes_per_sec() > 0
                || guard.voices.any_led_active()
                || live_note_gate_open
            {
                Some(33)
            } else {
                None
            };
            let mod_ui_ms = guard.modulator.has_enabled_lanes().then_some(33);
            let wake_ms = [next_ms, anim_ms, mod_ui_ms].into_iter().flatten().min();
            if let Some(wait_ms) = wake_ms {
                ui.ctx()
                    .request_repaint_after(Duration::from_millis(u64::from(wait_ms.max(4))));
            }
        }
    }
}

fn desktop_app_id(clap_id: &str) -> String {
    let slug = clap_id
        .strip_prefix("com.soundeasel.")
        .unwrap_or(clap_id)
        .replace('.', "-");
    format!("soundeasel-{slug}")
}

/// Generates a crisp 64x64 RGBA synth-themed window icon matching the Linux `.desktop` SVG icons.
fn build_app_icon(app_id: &str) -> Arc<egui::IconData> {
    const SIZE: usize = 64;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    let (bg_top, bg_bot, accent, accent2) = if app_id.contains("reface-dx") {
        // Yamaha Reface DX: dark charcoal + cyan/emerald FM accent
        (
            [24u8, 28, 36],
            [14u8, 17, 23],
            [80u8, 220, 175],
            [105u8, 185, 255],
        )
    } else if app_id.contains("reface-cs") {
        // Yamaha Reface CS: bright silver-slate + sky-cyan analog accent
        (
            [34u8, 42, 54],
            [20u8, 25, 34],
            [95u8, 195, 255],
            [245u8, 165, 80],
        )
    } else {
        // Roland SC-88Pro: classic GS slate + warm amber LCD accent
        (
            [28u8, 30, 36],
            [16u8, 18, 22],
            [245u8, 175, 65],
            [95u8, 200, 145],
        )
    };

    let set_px = |buf: &mut [u8], x: usize, y: usize, c: [u8; 4]| {
        if x < SIZE && y < SIZE {
            let i = (y * SIZE + x) * 4;
            buf[i..i + 4].copy_from_slice(&c);
        }
    };

    // Rounded badge background (radius 12)
    let r = 12.0f32;
    for y in 0..SIZE {
        let t = y as f32 / (SIZE - 1) as f32;
        let br = (bg_top[0] as f32 * (1.0 - t) + bg_bot[0] as f32 * t) as u8;
        let bg = (bg_top[1] as f32 * (1.0 - t) + bg_bot[1] as f32 * t) as u8;
        let bb = (bg_top[2] as f32 * (1.0 - t) + bg_bot[2] as f32 * t) as u8;
        for x in 0..SIZE {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let dx = (r - fx).max(0.0).max(fx - (SIZE as f32 - r));
            let dy = (r - fy).max(0.0).max(fy - (SIZE as f32 - r));
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= r {
                let border = dist >= r - 2.0;
                let col = if border {
                    [accent[0], accent[1], accent[2], 255]
                } else {
                    [br, bg, bb, 255]
                };
                set_px(&mut rgba, x, y, col);
            }
        }
    }

    // Mini keyboard strip at bottom (y = 44..56)
    for y in 44..56 {
        for x in 9..55 {
            let key_slot = (x - 9) % 6;
            let is_gap = key_slot == 5;
            let is_black = y < 51 && matches!((x - 9) / 6, 0 | 1 | 3 | 4 | 5) && key_slot >= 3;
            let c = if is_gap {
                [26, 30, 38, 255]
            } else if is_black {
                [22, 24, 30, 255]
            } else {
                [235, 240, 246, 255]
            };
            set_px(&mut rgba, x, y, c);
        }
    }

    // Top display / fader bars (y = 13..37)
    for bar in 0..4usize {
        let bx = 11 + bar * 11;
        let level = match bar {
            0 => 18,
            1 => 26,
            2 => 22,
            _ => 30,
        };
        let col = if bar % 2 == 0 { accent } else { accent2 };
        for y in 13..37 {
            for x in bx..bx + 7 {
                let filled = (37 - y) <= level - 6;
                let c = if filled {
                    [col[0], col[1], col[2], 255]
                } else {
                    [38, 44, 56, 255]
                };
                set_px(&mut rgba, x, y, c);
            }
        }
    }

    Arc::new(egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    })
}

/// Launches a standalone `eframe` desktop editor for `device` with UI `U`.
pub fn run_standalone<D, U>(device: D) -> eframe::Result<()>
where
    D: SynthDevice + 'static,
    U: SynthUi<D> + Default + 'static,
{
    let title = format!("SoundEasel — {}", device.name());
    let app_id = desktop_app_id(device.clap_id());
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id(&app_id)
            .with_icon(build_app_icon(&app_id))
            .with_inner_size([1220.0, 780.0])
            .with_min_inner_size([640.0, 440.0]),
        ..Default::default()
    };

    eframe::run_native(
        &title,
        native_options,
        Box::new(move |cc| {
            midi_host_ui::apply_host_theme(&cc.egui_ctx);
            Ok(Box::new(StandaloneApp::<D, U>::new(device)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_app_ids_and_icons_match_launchers() {
        assert_eq!(
            desktop_app_id("com.soundeasel.sc88pro"),
            "soundeasel-sc88pro"
        );
        assert_eq!(
            desktop_app_id("com.soundeasel.reface-cs"),
            "soundeasel-reface-cs"
        );
        assert_eq!(
            desktop_app_id("com.soundeasel.reface-dx"),
            "soundeasel-reface-dx"
        );

        for id in [
            "soundeasel-sc88pro",
            "soundeasel-reface-cs",
            "soundeasel-reface-dx",
        ] {
            let icon = build_app_icon(id);
            assert_eq!(icon.width, 64);
            assert_eq!(icon.height, 64);
            assert_eq!(icon.rgba.len(), 64 * 64 * 4);
            assert!(icon.rgba.iter().skip(3).step_by(4).any(|&a| a == 255));
        }
    }

    struct TestDev;

    impl SynthDevice for TestDev {
        type State = [u8; 2];
        type ParamId = u8;
        type EditCmd = (usize, u8);

        fn name(&self) -> &'static str {
            "Standalone Test"
        }
        fn clap_id(&self) -> &'static str {
            "com.soundeasel.test"
        }
        fn vendor(&self) -> &'static str {
            "SoundEasel"
        }
        fn apply_edit(&self, s: &mut Self::State, cmd: Self::EditCmd, _out: &mut OutboundQueue) {
            s[cmd.0] = cmd.1;
        }
        fn get_param_norm(&self, _s: &Self::State, _id: &Self::ParamId) -> Option<f32> {
            Some(0.0)
        }
        fn set_param_norm(
            &self,
            _s: &mut Self::State,
            _id: &Self::ParamId,
            _norm: f32,
            _out: &mut OutboundQueue,
        ) {
        }
        fn context_bank(&self, _s: &Self::State, _tab_id: u8) -> [Option<Self::ParamId>; 8] {
            [None; 8]
        }
        fn reset_messages(&self, _s: &Self::State, _out: &mut OutboundQueue) {}
        fn sync_diff(&self, _s: &Self::State, _out: &mut OutboundQueue) {}
    }

    #[derive(Default)]
    struct TestStandaloneUi {
        frame: u8,
    }

    impl SynthUi<TestDev> for TestStandaloneUi {
        fn active_tab_id(&self) -> u8 {
            0
        }
        fn ui(&mut self, _ui: &mut egui::Ui, _dev: &TestDev, ctx: &mut HostUiContext<'_, TestDev>) {
            self.frame = self.frame.saturating_add(1);
            if self.frame == 1 {
                ctx.push_cmd((0, 42));
            } else if self.frame == 2 {
                assert!(ctx
                    .last_note_event
                    .is_some_and(|n| n.gate_open && n.note == 60));
                ctx.push_cmd_forced_undo((1, 84));
            }
        }
    }

    #[test]
    fn standalone_app_render_tracks_live_note_and_forced_undo() {
        let mut q = OutboundQueue::new(0);
        let mut s = [0u8; 2];
        assert_eq!(TestDev.vendor(), "SoundEasel");
        assert_eq!(TestDev.get_param_norm(&s, &0), Some(0.0));
        TestDev.set_param_norm(&mut s, &0, 0.5, &mut q);
        TestDev.reset_messages(&s, &mut q);
        TestDev.sync_diff(&s, &mut q);

        let mut app = StandaloneApp::<TestDev, TestStandaloneUi>::new(TestDev);
        if let Ok(mut guard) = app.engine.lock() {
            guard.voices.observe_midi(&[0x90, 60, 100]);
        }

        let egui_ctx = egui::Context::default();
        let vp = egui::Vec2::new(1100.0, 720.0);
        for step in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vp)),
                time: Some(step as f64 * 0.05),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                app.render_app_ui(ui);
            });
            out.textures_delta.clear();
        }

        let cur = app.engine.lock().unwrap().persisted.device_state;
        assert_eq!(cur, [42, 84]);
        let (_old, prev) = app.session.history.undo(&cur).unwrap();
        assert_eq!(prev, [42, 0]);
    }
}
