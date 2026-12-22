//! Pure `egui` UI abstractions and shared host toolbar for hardware MIDI
//! synthesizer editors.
//!
//! Zero MIDI I/O or host framework dependencies: compiles identically for both
//! standalone (`eframe`) and CLAP (`nice-plug-egui` / `egui-baseview`) targets.

use std::fs;
use std::path::{Path, PathBuf};

use midi_host_core::{export_device_sync_syx, HostPersistedState, OutboundQueue, SynthDevice};

/// Mutable context passed from a host (standalone or CLAP) into [`SynthUi::ui`].
pub struct HostUiContext<'a, D: SynthDevice> {
    /// Complete persisted host + device state.
    pub persisted: &'a mut HostPersistedState<D>,
    /// Edit commands produced by UI controls during the current frame.
    pub pending_cmds: Vec<D::EditCmd>,
    /// Transient status line displayed in the host footer/toolbar.
    pub status_text: &'a mut String,
}

impl<'a, D: SynthDevice> HostUiContext<'a, D> {
    /// Creates a new UI context for a single frame.
    pub fn new(
        persisted: &'a mut HostPersistedState<D>,
        status_text: &'a mut String,
    ) -> Self {
        Self {
            persisted,
            pending_cmds: Vec::new(),
            status_text,
        }
    }

    /// Enqueues a device edit command to be applied by the host after UI rendering.
    #[inline]
    pub fn push_cmd(&mut self, cmd: D::EditCmd) {
        self.pending_cmds.push(cmd);
    }

    /// Updates the status text shown to the user.
    #[inline]
    pub fn set_status(&mut self, msg: impl Into<String>) {
        *self.status_text = msg.into();
    }

    /// Convenience immutable reference to the underlying device state.
    #[inline]
    pub fn device_state(&self) -> &D::State {
        &self.persisted.device_state
    }

    /// Convenience mutable reference to the underlying device state.
    #[inline]
    pub fn device_state_mut(&mut self) -> &mut D::State {
        &mut self.persisted.device_state
    }
}

/// Device-specific `egui` editor trait decoupled from host MIDI I/O.
pub trait SynthUi<D: SynthDevice> {
    /// Returns the active tab identifier (used by [`SynthDevice::context_bank`]).
    fn active_tab_id(&self) -> u8;

    /// Renders the device-specific editor inside `ui`.
    fn ui(&mut self, ui: &mut egui::Ui, device: &D, ctx: &mut HostUiContext<'_, D>);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileModalMode {
    SavePatch,
    LoadPatch,
    ExportSyx,
}

/// Persistent UI state for [`render_host_toolbar`].
#[derive(Clone, Debug)]
pub struct HostToolbarState {
    modal: Option<FileModalMode>,
    patch_path: String,
    syx_path: String,
    include_reset_in_syx: bool,
    discovered_patches: Vec<PathBuf>,
}

impl Default for HostToolbarState {
    fn default() -> Self {
        Self {
            modal: None,
            patch_path: "patches/patch.json".to_string(),
            syx_path: "patches/dump.syx".to_string(),
            include_reset_in_syx: true,
            discovered_patches: Vec::new(),
        }
    }
}

impl HostToolbarState {
    /// Creates toolbar state with default filenames derived from `device_slug`.
    pub fn for_device_slug(device_slug: &str) -> Self {
        Self {
            modal: None,
            patch_path: format!("patches/{device_slug}_patch.json"),
            syx_path: format!("patches/{device_slug}_sync.syx"),
            include_reset_in_syx: true,
            discovered_patches: Vec::new(),
        }
    }

    fn refresh_discovered_patches(&mut self) {
        self.discovered_patches.clear();
        let dir = Path::new("patches");
        if let Ok(read_dir) = fs::read_dir(dir) {
            for entry in read_dir.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json") {
                    self.discovered_patches.push(p);
                }
            }
            self.discovered_patches.sort();
        }
    }
}

/// Renders the shared host toolbar:
/// - Caller-supplied `port_controls` closure slot (e.g. standalone MIDI I/O ports)
/// - `Reset` button (calls [`SynthDevice::reset_messages`])
/// - `Sync Hardware` button (calls [`SynthDevice::sync_diff`])
/// - `Save Patch (.json)` / `Load Patch (.json)` / `Export SysEx (.syx)` buttons
/// - SysEx cooldown control (`ms`)
pub fn render_host_toolbar<D: SynthDevice>(
    ui: &mut egui::Ui,
    device: &D,
    ctx: &mut HostUiContext<'_, D>,
    out: &mut OutboundQueue,
    toolbar: &mut HostToolbarState,
    port_controls: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(device.name());
        ui.separator();

        // Host-supplied MIDI port controls slot
        port_controls(ui);

        ui.separator();

        if ui
            .button("Reset")
            .on_hover_text("Send device reset SysEx (e.g. GS Reset)")
            .clicked()
        {
            let before = out.sysex_len() + out.channel_len();
            device.reset_messages(&ctx.persisted.device_state, out);
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            ctx.set_status(format!("Queued hardware reset ({added} packet(s))"));
        }

        if ui
            .button("Sync Hardware")
            .on_hover_text("Transmit all non-default parameters to hardware")
            .clicked()
        {
            let before = out.sysex_len() + out.channel_len();
            device.sync_diff(&ctx.persisted.device_state, out);
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            if added == 0 {
                ctx.set_status("Hardware already matches default state (0 diff packets)");
            } else {
                ctx.set_status(format!("Queued hardware sync ({added} packet(s))"));
            }
        }

        ui.separator();

        if ui.button("Save Patch").clicked() {
            toolbar.modal = Some(FileModalMode::SavePatch);
        }
        if ui.button("Load Patch").clicked() {
            toolbar.refresh_discovered_patches();
            toolbar.modal = Some(FileModalMode::LoadPatch);
        }
        if ui.button("Export .syx").clicked() {
            toolbar.modal = Some(FileModalMode::ExportSyx);
        }

        ui.separator();
        ui.label("SysEx Pace:");
        let mut cooldown = ctx.persisted.sysex_cooldown_ms;
        if ui
            .add(
                egui::DragValue::new(&mut cooldown)
                    .range(0..=200)
                    .suffix(" ms"),
            )
            .on_hover_text("Minimum delay between consecutive SysEx packets")
            .changed()
        {
            ctx.persisted.sysex_cooldown_ms = cooldown;
            out.set_cooldown_ms(cooldown);
            ctx.set_status(format!("SysEx cooldown set to {cooldown} ms"));
        }
    });

    render_file_modal(ui, device, ctx, out, toolbar);
}

fn render_file_modal<D: SynthDevice>(
    ui: &mut egui::Ui,
    device: &D,
    ctx: &mut HostUiContext<'_, D>,
    out: &mut OutboundQueue,
    toolbar: &mut HostToolbarState,
) {
    let Some(mode) = toolbar.modal else {
        return;
    };

    let title = match mode {
        FileModalMode::SavePatch => "Save Patch (.json)",
        FileModalMode::LoadPatch => "Load Patch (.json)",
        FileModalMode::ExportSyx => "Export SysEx (.syx)",
    };

    let mut open = true;
    let mut close_now = false;

    egui::Window::new(title)
        .collapsible(false)
        .resizable(true)
        .open(&mut open)
        .show(ui.ctx(), |ui| match mode {
            FileModalMode::SavePatch => {
                ui.label("Patch JSON file path:");
                ui.text_edit_singleline(&mut toolbar.patch_path);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        match save_patch_json(Path::new(&toolbar.patch_path), ctx.persisted) {
                            Ok(()) => {
                                ctx.set_status(format!("Saved patch to {}", toolbar.patch_path));
                                close_now = true;
                            }
                            Err(e) => ctx.set_status(format!("Save failed: {e}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close_now = true;
                    }
                });
            }
            FileModalMode::LoadPatch => {
                ui.label("Patch JSON file path:");
                ui.text_edit_singleline(&mut toolbar.patch_path);
                if !toolbar.discovered_patches.is_empty() {
                    ui.separator();
                    ui.label("Patches in ./patches/:");
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            for p in &toolbar.discovered_patches {
                                let label = p.display().to_string();
                                if ui.selectable_label(toolbar.patch_path == label, &label).clicked()
                                {
                                    toolbar.patch_path = label;
                                }
                            }
                        });
                }
                ui.horizontal(|ui| {
                    if ui.button("Load & Sync").clicked() {
                        match load_patch_json::<D>(Path::new(&toolbar.patch_path)) {
                            Ok(loaded) => {
                                *ctx.persisted = loaded;
                                out.set_cooldown_ms(ctx.persisted.sysex_cooldown_ms);
                                device.reset_messages(&ctx.persisted.device_state, out);
                                device.sync_diff(&ctx.persisted.device_state, out);
                                ctx.set_status(format!(
                                    "Loaded {} and queued hardware sync",
                                    toolbar.patch_path
                                ));
                                close_now = true;
                            }
                            Err(e) => ctx.set_status(format!("Load failed: {e}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close_now = true;
                    }
                });
            }
            FileModalMode::ExportSyx => {
                ui.label("SysEx (.syx) output path:");
                ui.text_edit_singleline(&mut toolbar.syx_path);
                ui.checkbox(
                    &mut toolbar.include_reset_in_syx,
                    "Prepend hardware reset SysEx",
                );
                ui.horizontal(|ui| {
                    if ui.button("Export").clicked() {
                        let bytes = export_device_sync_syx(
                            device,
                            &ctx.persisted.device_state,
                            toolbar.include_reset_in_syx,
                        );
                        match write_bytes_creating_parents(Path::new(&toolbar.syx_path), &bytes) {
                            Ok(()) => {
                                ctx.set_status(format!(
                                    "Exported {} bytes to {}",
                                    bytes.len(),
                                    toolbar.syx_path
                                ));
                                close_now = true;
                            }
                            Err(e) => ctx.set_status(format!("Export failed: {e}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close_now = true;
                    }
                });
            }
        });

    if !open || close_now {
        toolbar.modal = None;
    }
}

/// Serializes `state` to pretty JSON, creating parent directories if needed.
pub fn save_patch_json<D: SynthDevice>(
    path: &Path,
    state: &HostPersistedState<D>,
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    write_bytes_creating_parents(path, format!("{json}\n").as_bytes())
}

/// Loads and deserializes [`HostPersistedState`] from a JSON file.
pub fn load_patch_json<D: SynthDevice>(path: &Path) -> Result<HostPersistedState<D>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

fn write_bytes_creating_parents(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    fs::write(path, bytes).map_err(|e| e.to_string())
}
