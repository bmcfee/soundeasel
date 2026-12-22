//! Pure `egui` UI abstractions, shared host toolbar, and reusable Vital-style
//! MIDI-learnable control widgets for hardware MIDI synthesizer editors.
//!
//! Zero MIDI I/O or host framework dependencies: compiles identically for both
//! standalone (`eframe`) and CLAP (`nice-plug-egui` / `egui-baseview`) targets.

use std::fs;
use std::hash::Hash;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use midi_host_core::{
    export_device_sync_syx, BindingBadge, HostPersistedState, MidiLearnEngine, OutboundQueue,
    SynthDevice,
};

/// Mutable context passed from a host (standalone or CLAP) into [`SynthUi::ui`].
pub struct HostUiContext<'a, D: SynthDevice> {
    /// Complete persisted host + device state.
    pub persisted: &'a mut HostPersistedState<D>,
    /// Runtime MIDI Learn + soft-takeover + Context Bank engine.
    pub learn: &'a mut MidiLearnEngine<D::ParamId>,
    /// Active UI tab ID (used for Context Bank badge resolution).
    pub active_tab_id: u8,
    /// Edit commands produced by UI controls during the current frame.
    pub pending_cmds: Vec<D::EditCmd>,
    /// Transient status line displayed in the host footer/toolbar.
    pub status_text: &'a mut String,
}

impl<'a, D: SynthDevice> HostUiContext<'a, D> {
    /// Creates a new UI context for a single frame.
    pub fn new(
        persisted: &'a mut HostPersistedState<D>,
        learn: &'a mut MidiLearnEngine<D::ParamId>,
        active_tab_id: u8,
        status_text: &'a mut String,
    ) -> Self {
        Self {
            persisted,
            learn,
            active_tab_id,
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

    /// Unlatches all 8 Context Bank soft-takeover slots (call when switching active
    /// part, EFX algorithm, or UI tab).
    #[inline]
    pub fn unlatch_context_bank(&mut self) {
        self.learn.unlatch_context_bank();
    }

    /// Unlatches all explicit and Context Bank soft-takeover slots.
    #[inline]
    pub fn unlatch_all(&mut self) {
        self.learn.unlatch_all();
    }

    /// Renders a learnable `egui::Slider` for `param_id` with a Vital-style
    /// right-click context menu (`Learn MIDI`, `Clear MIDI Mapping`, `Reset to Default`)
    /// and a compact CC / Context Bank pickup badge.
    ///
    /// Returns `true` if `value` was modified (by dragging or `Reset to Default`).
    #[allow(clippy::too_many_arguments)]
    pub fn learnable_slider<F>(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        param_id: D::ParamId,
        value: &mut u8,
        range: RangeInclusive<u8>,
        default_val: u8,
        formatter: Option<F>,
    ) -> bool
    where
        F: Fn(u8) -> String + 'static,
    {
        let badge = self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            &param_id,
        );
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();

        ui.horizontal(|ui| {
            let mut slider = egui::Slider::new(value, range).clamping(egui::SliderClamping::Always);
            if let Some(fmt) = formatter {
                slider = slider.custom_formatter(move |v, _| fmt(v.round() as u8));
            }
            let resp = ui.add(slider);
            if resp.changed() {
                changed = true;
            }
            attach_param_context_menu(
                &resp,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );

            if let Some(b) = badge {
                let badge_resp = render_binding_badge(ui, b);
                attach_param_context_menu(
                    &badge_resp,
                    has_explicit,
                    &mut learn_clicked,
                    &mut clear_clicked,
                    &mut reset_clicked,
                );
            }
        });

        self.apply_widget_actions(
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *value = default_val,
        );
        changed
    }

    /// Renders a learnable `egui::DragValue` for `param_id` with right-click
    /// MIDI Learn menu and compact CC / Context Bank badge.
    #[allow(clippy::too_many_arguments)]
    pub fn learnable_drag(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        param_id: D::ParamId,
        value: &mut u8,
        range: RangeInclusive<u8>,
        default_val: u8,
        speed: f64,
    ) -> bool {
        let badge = self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            &param_id,
        );
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();

        ui.horizontal(|ui| {
            let resp = ui.add(egui::DragValue::new(value).range(range).speed(speed));
            if resp.changed() {
                changed = true;
            }
            attach_param_context_menu(
                &resp,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
            if let Some(b) = badge {
                let badge_resp = render_binding_badge(ui, b);
                attach_param_context_menu(
                    &badge_resp,
                    has_explicit,
                    &mut learn_clicked,
                    &mut clear_clicked,
                    &mut reset_clicked,
                );
            }
        });

        self.apply_widget_actions(
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *value = default_val,
        );
        changed
    }

    /// Renders a learnable `egui::ComboBox` for `param_id` with right-click
    /// MIDI Learn menu and compact CC / Context Bank badge.
    #[allow(clippy::too_many_arguments)]
    pub fn learnable_combo(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        id_salt: impl Hash + std::fmt::Debug,
        param_id: D::ParamId,
        value: &mut u8,
        options: &[(u8, &str)],
        default_val: u8,
        width: f32,
    ) -> bool {
        let badge = self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            &param_id,
        );
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();

        let selected_text = options
            .iter()
            .find(|(v, _)| *v == *value)
            .map(|(_, lbl)| (*lbl).to_string())
            .unwrap_or_else(|| format!("{value}"));

        ui.horizontal(|ui| {
            let combo_resp = egui::ComboBox::from_id_salt(id_salt)
                .selected_text(selected_text)
                .width(width)
                .show_ui(ui, |ui| {
                    for &(opt_val, opt_lbl) in options {
                        if ui.selectable_label(*value == opt_val, opt_lbl).clicked() {
                            if *value != opt_val {
                                *value = opt_val;
                                changed = true;
                            }
                        }
                    }
                });
            attach_param_context_menu(
                &combo_resp.response,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );

            if let Some(b) = badge {
                let badge_resp = render_binding_badge(ui, b);
                attach_param_context_menu(
                    &badge_resp,
                    has_explicit,
                    &mut learn_clicked,
                    &mut clear_clicked,
                    &mut reset_clicked,
                );
            }
        });

        self.apply_widget_actions(
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *value = default_val,
        );
        changed
    }

    /// Renders a learnable `egui::Checkbox` for `param_id` with right-click
    /// MIDI Learn menu and compact CC / Context Bank badge.
    pub fn learnable_checkbox(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        param_id: D::ParamId,
        checked: &mut bool,
        label: &str,
        default_checked: bool,
    ) -> bool {
        let badge = self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            &param_id,
        );
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();

        ui.horizontal(|ui| {
            let resp = ui.checkbox(checked, label);
            if resp.changed() {
                changed = true;
            }
            attach_param_context_menu(
                &resp,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
            if let Some(b) = badge {
                let badge_resp = render_binding_badge(ui, b);
                attach_param_context_menu(
                    &badge_resp,
                    has_explicit,
                    &mut learn_clicked,
                    &mut clear_clicked,
                    &mut reset_clicked,
                );
            }
        });

        self.apply_widget_actions(
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *checked = default_checked,
        );
        changed
    }

    /// Renders a learnable toggle button (compact alternative to checkbox for
    /// mixer/assign strips) with right-click MIDI Learn menu and badge.
    pub fn learnable_toggle_button(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        param_id: D::ParamId,
        active: &mut bool,
        label: &str,
        default_active: bool,
    ) -> bool {
        let badge = self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            &param_id,
        );
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();

        ui.horizontal(|ui| {
            let resp = ui.add(egui::Button::new(label).selected(*active));
            if resp.clicked() {
                *active = !*active;
                changed = true;
            }
            attach_param_context_menu(
                &resp,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
            if let Some(b) = badge {
                let badge_resp = render_binding_badge(ui, b);
                attach_param_context_menu(
                    &badge_resp,
                    has_explicit,
                    &mut learn_clicked,
                    &mut clear_clicked,
                    &mut reset_clicked,
                );
            }
        });

        self.apply_widget_actions(
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *active = default_active,
        );
        changed
    }

    fn apply_widget_actions(
        &mut self,
        param_id: &D::ParamId,
        learn_clicked: bool,
        clear_clicked: bool,
        reset_clicked: bool,
        changed: &mut bool,
        apply_default: impl FnOnce(),
    ) {
        if learn_clicked {
            self.learn.arm_learn(param_id.clone());
            self.set_status(format!(
                "MIDI Learn armed for {param_id:?} — turn a MIDI knob or press Esc to cancel"
            ));
        }
        if clear_clicked {
            if self.learn.clear_param(param_id) {
                self.persisted.midi_learn = self.learn.table.clone();
                self.set_status(format!("Cleared MIDI mapping for {param_id:?}"));
            }
        }
        if reset_clicked {
            apply_default();
            *changed = true;
        }
        if *changed {
            // Manual UI edit unlatches any explicit binding so the physical pot won't jump.
            self.learn.unlatch_param(param_id);
        }
    }
}

fn attach_param_context_menu(
    resp: &egui::Response,
    has_explicit_mapping: bool,
    learn_clicked: &mut bool,
    clear_clicked: &mut bool,
    reset_clicked: &mut bool,
) {
    resp.context_menu(|ui| {
        if ui.button("Learn MIDI").clicked() {
            *learn_clicked = true;
            ui.close();
        }
        if ui
            .add_enabled(has_explicit_mapping, egui::Button::new("Clear MIDI Mapping"))
            .clicked()
        {
            *clear_clicked = true;
            ui.close();
        }
        ui.separator();
        if ui.button("Reset to Default").clicked() {
            *reset_clicked = true;
            ui.close();
        }
    });
}

fn render_binding_badge(ui: &mut egui::Ui, badge: BindingBadge) -> egui::Response {
    let (text, fill, stroke_color, text_color, tooltip) = match badge {
        BindingBadge::Learning => (
            "LEARN".to_string(),
            Color32::from_rgb(185, 65, 35),
            Color32::from_rgb(255, 160, 120),
            Color32::WHITE,
            "Waiting for incoming MIDI CC (press Esc to cancel)".to_string(),
        ),
        BindingBadge::Explicit { cc, latched: true } => (
            format!("CC{cc}"),
            Color32::from_rgb(28, 115, 72),
            Color32::from_rgb(80, 215, 135),
            Color32::WHITE,
            format!("Explicit MIDI CC#{cc} (latched)"),
        ),
        BindingBadge::Explicit { cc, latched: false } => (
            format!("CC{cc}◦"),
            Color32::from_rgb(65, 52, 20),
            Color32::from_rgb(230, 175, 55),
            Color32::from_rgb(250, 210, 110),
            format!("Explicit MIDI CC#{cc} (unlatched — turn knob past current value for pickup)"),
        ),
        BindingBadge::ContextBank {
            slot,
            cc,
            latched: true,
        } => (
            format!("B{slot}"),
            Color32::from_rgb(28, 86, 135),
            Color32::from_rgb(95, 185, 255),
            Color32::WHITE,
            format!("Context Bank Knob {slot} (CC#{cc}, latched)"),
        ),
        BindingBadge::ContextBank {
            slot,
            cc,
            latched: false,
        } => (
            format!("B{slot}◦"),
            Color32::from_rgb(38, 45, 58),
            Color32::from_rgb(215, 165, 60),
            Color32::from_rgb(235, 200, 120),
            format!(
                "Context Bank Knob {slot} (CC#{cc}, unlatched — turn knob past current value for pickup)"
            ),
        ),
    };

    let resp = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke_color))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(4, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).monospace().size(10.0).color(text_color))
        })
        .response;
    resp.on_hover_text(tooltip)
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
/// - `Save Patch (.json)` / `Load Patch (.json)` / `Export .syx` buttons
/// - Context Bank toggle (`"Launchkey CC 21-28 Bank"`)
/// - SysEx cooldown control (`ms`)
/// - Active MIDI Learn banner (`"MIDI Learn: turn a knob or press Esc to cancel"`) when armed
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
            ctx.learn.unlatch_all();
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

        let mut bank_enabled = ctx.learn.table.context_bank_enabled;
        if ui
            .checkbox(&mut bank_enabled, "Launchkey CC 21-28 Bank")
            .on_hover_text("Dynamically map CCs 21..=28 to the active tab's 8-knob Context Bank")
            .changed()
        {
            ctx.learn.table.context_bank_enabled = bank_enabled;
            ctx.persisted.midi_learn.context_bank_enabled = bank_enabled;
            ctx.learn.unlatch_context_bank();
            ctx.set_status(if bank_enabled {
                "Enabled Launchkey CC 21-28 Context Bank"
            } else {
                "Disabled Launchkey CC 21-28 Context Bank"
            });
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

    // Active MIDI Learn banner + Esc cancel handling
    if ctx.learn.is_armed() {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ctx.learn.cancel_learn();
            ctx.set_status("MIDI Learn canceled");
        } else {
            ui.add_space(3.0);
            Frame::new()
                .fill(Color32::from_rgb(155, 52, 28))
                .stroke(Stroke::new(1.0, Color32::from_rgb(255, 165, 120)))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("MIDI Learn: turn a knob or press Esc to cancel")
                                .strong()
                                .color(Color32::WHITE),
                        );
                        if let Some(target) = ctx.learn.armed_param() {
                            ui.monospace(
                                RichText::new(format!("({target:?})"))
                                    .color(Color32::from_rgb(255, 225, 200)),
                            );
                        }
                        if ui.button("Cancel").clicked() {
                            ctx.learn.cancel_learn();
                            ctx.set_status("MIDI Learn canceled");
                        }
                    });
                });
        }
    }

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
                        // Persist latest MIDI Learn bindings before writing JSON
                        ctx.persisted.midi_learn = ctx.learn.table.clone();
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
                                ctx.learn.replace_table(ctx.persisted.midi_learn.clone());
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
