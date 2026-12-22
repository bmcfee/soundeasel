//! Generic standalone `eframe` + `midir` host runner for any [`SynthDevice`] + [`SynthUi`].
//!
//! Features:
//! - Hardware MIDI Out & Hardware MIDI In port selection with live refresh
//! - Optional Linux ALSA virtual MIDI input port (`"<Device Name> In"`) via
//!   `midir::os::unix::VirtualInput` so DAWs (REAPER, Renoise, etc.) can route
//!   note/CC streams into the host for clean note + SysEx merging onto hardware
//! - Low-latency unthrottled channel MIDI forwarding combined with paced,
//!   coalescing SysEx draining honoring `sysex_cooldown_ms`

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use midi_host_core::{HostPersistedState, OutboundPacket, OutboundQueue, SynthDevice, MAX_PACKET_LEN};
use midi_host_ui::{render_host_toolbar, HostToolbarState, HostUiContext, SynthUi};
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

#[cfg(unix)]
use midir::os::unix::VirtualInput;

struct MidiOutShared {
    conn: Option<MidiOutputConnection>,
    queue: OutboundQueue,
    last_tick: Instant,
    tx_channel_count: u64,
    tx_sysex_count: u64,
    last_error: Option<String>,
}

impl MidiOutShared {
    fn new(cooldown_ms: u32) -> Self {
        Self {
            conn: None,
            queue: OutboundQueue::new(cooldown_ms),
            last_tick: Instant::now(),
            tx_channel_count: 0,
            tx_sysex_count: 0,
            last_error: None,
        }
    }

    /// Advances pacing by elapsed wall-clock time and transmits all ready packets.
    fn tick_and_drain(&mut self) {
        let now = Instant::now();
        let elapsed_us = now.saturating_duration_since(self.last_tick).as_micros() as u64;
        self.last_tick = now;
        if elapsed_us > 0 {
            self.queue.advance_us(elapsed_us);
        }

        let mut ready = Vec::new();
        self.queue.drain_ready(|pkt| ready.push(pkt));

        for pkt in ready {
            if pkt.is_sysex {
                self.tx_sysex_count += 1;
            } else {
                self.tx_channel_count += 1;
            }
            if let Some(conn) = self.conn.as_mut() {
                if let Err(err) = conn.send(pkt.as_slice()) {
                    self.last_error = Some(format!("MIDI send error: {err}"));
                }
            }
        }
    }

    /// Enqueues an incoming MIDI message from a hardware or virtual input port
    /// and immediately forwards channel MIDI without waiting for the next frame.
    fn forward_incoming(&mut self, msg: &[u8]) {
        if msg.is_empty() || msg.len() > MAX_PACKET_LEN {
            return;
        }
        // Ignore Active Sensing (0xFE) to avoid unnecessary traffic
        if msg[0] == 0xFE {
            return;
        }
        let is_sysex = msg[0] == 0xF0;
        let pkt = if is_sysex {
            OutboundPacket::sysex(0, msg, None)
        } else {
            OutboundPacket::channel(0, msg)
        };
        self.queue.push(pkt);
        self.tick_and_drain();
    }
}

struct StandaloneApp<D: SynthDevice, U: SynthUi<D>> {
    device: D,
    device_ui: U,
    persisted: HostPersistedState<D>,
    toolbar: HostToolbarState,
    status_text: String,

    midi_out_shared: Arc<Mutex<MidiOutShared>>,
    pacer_stop: Arc<AtomicBool>,
    pacer_thread: Option<JoinHandle<()>>,

    out_ports: Vec<String>,
    selected_out_port: Option<String>,

    in_ports: Vec<String>,
    selected_in_port: Option<String>,
    hw_in_conn: Option<MidiInputConnection<()>>,

    virtual_in_enabled: bool,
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
        let persisted = HostPersistedState::for_device(&device, D::State::default());
        let cooldown = persisted.sysex_cooldown_ms;
        let slug = device
            .name()
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect::<String>();

        let midi_out_shared = Arc::new(Mutex::new(MidiOutShared::new(cooldown)));
        let pacer_stop = Arc::new(AtomicBool::new(false));

        // Background pacer keeps SysEx draining on schedule even when the window is unfocused
        let thread_shared = Arc::clone(&midi_out_shared);
        let thread_stop = Arc::clone(&pacer_stop);
        let pacer_thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                let sleep_ms = {
                    if let Ok(mut guard) = thread_shared.lock() {
                        guard.tick_and_drain();
                        guard.queue.next_ready_in_ms().map_or(10, |ms| ms.clamp(1, 10))
                    } else {
                        10
                    }
                };
                thread::sleep(Duration::from_millis(u64::from(sleep_ms)));
            }
        });

        let mut app = Self {
            device,
            device_ui: U::default(),
            persisted,
            toolbar: HostToolbarState::for_device_slug(&slug),
            status_text: "Ready (select a hardware MIDI Out port to begin)".to_string(),
            midi_out_shared,
            pacer_stop,
            pacer_thread: Some(pacer_thread),
            out_ports: Vec::new(),
            selected_out_port: None,
            in_ports: Vec::new(),
            selected_in_port: None,
            hw_in_conn: None,
            virtual_in_enabled: false,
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
        self.selected_out_port = target_name.clone();
        let Some(name) = target_name else {
            if let Ok(mut guard) = self.midi_out_shared.lock() {
                guard.conn = None;
            }
            self.status_text = "MIDI Out disconnected".to_string();
            return;
        };

        let result = (|| -> Result<MidiOutputConnection, String> {
            let midi_out = MidiOutput::new(self.device.name()).map_err(|e| e.to_string())?;
            let port = midi_out
                .ports()
                .into_iter()
                .find(|p| midi_out.port_name(p).ok().as_deref() == Some(name.as_str()))
                .ok_or_else(|| format!("Port not found: {name}"))?;
            midi_out
                .connect(&port, "hw-out")
                .map_err(|e| e.to_string())
        })();

        match result {
            Ok(conn) => {
                if let Ok(mut guard) = self.midi_out_shared.lock() {
                    guard.conn = Some(conn);
                    guard.last_error = None;
                }
                self.status_text = format!("Connected MIDI Out: {name}");
            }
            Err(err) => {
                self.selected_out_port = None;
                self.status_text = format!("Failed to open MIDI Out: {err}");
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

        let shared = Arc::clone(&self.midi_out_shared);
        let result = (|| -> Result<MidiInputConnection<()>, String> {
            let midi_in = MidiInput::new(self.device.name()).map_err(|e| e.to_string())?;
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
                        if let Ok(mut guard) = shared.lock() {
                            guard.forward_incoming(msg);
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

    fn set_virtual_in_enabled(&mut self, enable: bool) {
        if !enable {
            self.virtual_in_conn = None;
            self.virtual_in_enabled = false;
            self.status_text = "Virtual MIDI In disabled".to_string();
            return;
        }

        #[cfg(unix)]
        {
            let port_name = format!("{} In", self.device.name());
            let shared = Arc::clone(&self.midi_out_shared);
            let result = (|| -> Result<MidiInputConnection<()>, String> {
                let midi_in =
                    MidiInput::new(self.device.name()).map_err(|e| e.to_string())?;
                midi_in
                    .create_virtual(
                        &port_name,
                        move |_ts, msg, _| {
                            if let Ok(mut guard) = shared.lock() {
                                guard.forward_incoming(msg);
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
                    self.status_text = format!("Created ALSA virtual MIDI In: \"{port_name}\"");
                }
                Err(err) => {
                    self.virtual_in_conn = None;
                    self.virtual_in_enabled = false;
                    self.status_text = format!("Virtual MIDI In failed: {err}");
                }
            }
        }

        #[cfg(not(unix))]
        {
            self.virtual_in_enabled = false;
            self.status_text = "Virtual MIDI input ports are only supported on Unix/ALSA".to_string();
        }
    }
}

impl<D: SynthDevice + 'static, U: SynthUi<D> + Default + 'static> eframe::App
    for StandaloneApp<D, U>
{
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Ok(mut guard) = self.midi_out_shared.lock() {
            guard.queue.set_cooldown_ms(self.persisted.sysex_cooldown_ms);
            guard.tick_and_drain();
            if let Some(err) = guard.last_error.take() {
                self.status_text = err;
            }
            if let Some(wait_ms) = guard.queue.next_ready_in_ms() {
                ctx.request_repaint_after(Duration::from_millis(u64::from(wait_ms.max(4))));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut pending_cmds = Vec::new();
        let mut port_actions_out: Option<Option<String>> = None;
        let mut port_actions_in: Option<Option<String>> = None;
        let mut toggle_virt: Option<bool> = None;
        let mut do_refresh = false;

        // Top host toolbar
        egui::Panel::top("host_toolbar").show(ui, |ui| {
            let out_ports = &self.out_ports;
            let in_ports = &self.in_ports;
            let selected_out = self.selected_out_port.as_deref();
            let selected_in = self.selected_in_port.as_deref();
            let mut virt = self.virtual_in_enabled;
            let dev_name = self.device.name();

            if let Ok(mut guard) = self.midi_out_shared.lock() {
                let mut host_ctx = HostUiContext::new(&mut self.persisted, &mut self.status_text);
                render_host_toolbar(
                    ui,
                    &self.device,
                    &mut host_ctx,
                    &mut guard.queue,
                    &mut self.toolbar,
                    |ui| {
                        egui::ComboBox::from_id_salt("standalone_midi_out")
                            .selected_text(format!("Out: {}", selected_out.unwrap_or("(None)")))
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(selected_out.is_none(), "(None)").clicked() {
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

                        egui::ComboBox::from_id_salt("standalone_midi_in")
                            .selected_text(format!("In: {}", selected_in.unwrap_or("(None)")))
                            .width(150.0)
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(selected_in.is_none(), "(None)").clicked() {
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

                        if ui
                            .checkbox(&mut virt, format!("Virtual \"{dev_name} In\""))
                            .on_hover_text(
                                "Expose ALSA virtual MIDI input for REAPER / Renoise note routing",
                            )
                            .changed()
                        {
                            toggle_virt = Some(virt);
                        }

                        if ui.button("Refresh").clicked() {
                            do_refresh = true;
                        }
                    },
                );
                pending_cmds.extend(host_ctx.pending_cmds);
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
        if let Some(target) = port_actions_in {
            self.connect_in_port(target);
        }
        if let Some(enable) = toggle_virt {
            self.set_virtual_in_enabled(enable);
        }

        // Bottom status bar
        egui::Panel::bottom("host_status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let (queued_sysex, tx_ch, tx_sx) = self
                    .midi_out_shared
                    .lock()
                    .map(|g| (g.queue.sysex_len(), g.tx_channel_count, g.tx_sysex_count))
                    .unwrap_or((0, 0, 0));
                ui.label(&self.status_text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.monospace(format!(
                        "Tab {} | TX Chan: {} | TX SysEx: {} | Queued SysEx: {}",
                        self.device_ui.active_tab_id(),
                        tx_ch,
                        tx_sx,
                        queued_sysex
                    ));
                });
            });
        });

        // Main device UI
        egui::CentralPanel::default().show(ui, |ui| {
            let mut host_ctx = HostUiContext::new(&mut self.persisted, &mut self.status_text);
            self.device_ui.ui(ui, &self.device, &mut host_ctx);
            pending_cmds.extend(host_ctx.pending_cmds);
        });

        // Apply all edit commands produced this frame and drain ready packets
        if let Ok(mut guard) = self.midi_out_shared.lock() {
            guard.queue.set_cooldown_ms(self.persisted.sysex_cooldown_ms);
            for cmd in pending_cmds {
                self.device
                    .apply_edit(&mut self.persisted.device_state, cmd, &mut guard.queue);
            }
            guard.tick_and_drain();
            if let Some(wait_ms) = guard.queue.next_ready_in_ms() {
                ui.ctx()
                    .request_repaint_after(Duration::from_millis(u64::from(wait_ms.max(4))));
            }
        }
    }
}

/// Launches a standalone `eframe` desktop editor for `device` with UI `U`.
pub fn run_standalone<D, U>(device: D) -> eframe::Result<()>
where
    D: SynthDevice + 'static,
    U: SynthUi<D> + Default + 'static,
{
    let title = format!("{} Controller", device.name());
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([900.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        &title,
        native_options,
        Box::new(move |_cc| Ok(Box::new(StandaloneApp::<D, U>::new(device)))),
    )
}
