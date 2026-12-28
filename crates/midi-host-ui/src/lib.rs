//! Pure `egui` UI abstractions, shared host toolbar, and reusable Vital-style
//! MIDI-learnable control widgets for hardware MIDI synthesizer editors.
//!
//! Zero MIDI I/O or host framework dependencies: compiles identically for both
//! standalone (`eframe`) and CLAP (`nice-plug-egui` / `egui-baseview`) targets.

mod modulator_ui;
pub mod viz;

use std::f32::consts::PI;
use std::fs;
use std::hash::Hash;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Instant;

use egui::{
    Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2,
};
use midi_host_core::{
    emit_panic, export_device_setup_smf, export_device_sync_syx, import_smf_setup,
    split_syx_frames, AbBuffer, AuditionMode, AuditionTrigger, BindingBadge, HostPersistedState,
    LiveNoteTelemetry, MidiLearnEngine, ModulatorSnapshot, OutboundQueue, SceneSlot,
    SceneTriggerConfig, SceneTriggerKind, StateHistory, SyncScope, SynthDevice, TelemetrySnapshot,
    DEFAULT_SMF_BPM, DEFAULT_SMF_PPQN, DIN_MIDI_MAX_BYTES_PER_SEC, NUM_SCENE_SLOTS,
};

/// High-level host actions emitted by [`render_host_toolbar`].
#[derive(Clone, Debug, PartialEq)]
pub enum HostUiAction {
    /// Synchronize hardware for the requested [`SyncScope`].
    SyncScope(SyncScope),
    /// Toggle automatic hardware sync when a DAW project or patch file is loaded.
    SetAutoSyncOnLoad(bool),
    /// Export a paced Standard MIDI File (`.mid`) setup bar at the given tempo and PPQN.
    ExportSetupMid { bpm: f64, ppqn: u16 },
    /// Undo the last state edit via `device.diff_states()`.
    Undo,
    /// Redo the last undone state edit via `device.diff_states()`.
    Redo,
    /// Toggle between A and B comparison slots via `device.diff_states()`.
    ToggleAb,
    /// Copy slot A state into slot B.
    CopyAToB,
    /// Capture current device state into scene slot `0..16`.
    CaptureScene(u8),
    /// Recall scene slot `0..16` via `device.diff_states()`.
    RecallScene(u8),
    /// Rename scene slot `0..16`.
    RenameScene(u8, String),
    /// Clear scene slot `0..16`.
    ClearScene(u8),
    /// Update MIDI scene trigger configuration.
    SetSceneTrigger(SceneTriggerConfig),
    /// Toggle Follow-Active-Part MIDI input channel remapping.
    SetFollowActivePart(bool),
    /// Trigger an immediate audition note/chord via the host's [`midi_host_core::AuditionScheduler`].
    TriggerAudition(AuditionTrigger),
    /// All Notes Off + All Sound Off panic was triggered (clear audition/router state).
    Panic,
    /// User requested a live hardware dump via [`SynthDevice::request_hardware_state`].
    PullFromHardware,
    /// User toggled Live Hardware Sync Mode.
    SetHardwareSyncEnabled(bool),
    /// User imported a `.syx` file into device state.
    ImportSyx,
    /// User imported a `.mid` setup bar into live device state or a scene slot.
    ImportMid,
}

/// Non-persisted per-session Undo/Redo history and A/B comparison buffers.
#[derive(Clone, Debug)]
pub struct HostSessionState<S> {
    pub history: StateHistory<S>,
    pub ab: AbBuffer<S>,
}

impl<S> Default for HostSessionState<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> HostSessionState<S> {
    /// Creates an empty session state with default 64-entry undo history and empty A/B buffer.
    pub fn new() -> Self {
        Self {
            history: StateHistory::new(),
            ab: AbBuffer::new(),
        }
    }
}

/// Applies a cohesive dark hardware-studio visual theme for `midi-host-ui`.
///
/// Safe to call once at host startup (both standalone `eframe` and CLAP).
pub fn apply_host_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(18, 20, 24);
    visuals.window_fill = Color32::from_rgb(24, 27, 33);
    visuals.extreme_bg_color = Color32::from_rgb(13, 15, 18);
    visuals.faint_bg_color = Color32::from_rgb(24, 27, 32);
    visuals.selection.bg_fill = Color32::from_rgb(38, 105, 175);
    visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(125, 195, 255));
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(33, 37, 45);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(30, 34, 41);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(56, 62, 74));
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(44, 50, 62);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(42, 48, 60);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(95, 130, 175));
    visuals.widgets.active.bg_fill = Color32::from_rgb(52, 64, 82);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, Color32::from_rgb(125, 190, 255));
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);

    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.spacing.item_spacing = Vec2::new(7.0, 5.0);
        style.spacing.button_padding = Vec2::new(7.0, 3.5);
        style.spacing.slider_width = 110.0;
    });
}

/// Mutable context passed from a host (standalone or CLAP) into [`SynthUi::ui`].
pub struct HostUiContext<'a, D: SynthDevice> {
    /// Complete persisted host + device state.
    pub persisted: &'a mut HostPersistedState<D>,
    /// Runtime MIDI Learn + soft-takeover + Context Bank engine.
    pub learn: &'a mut MidiLearnEngine<D::ParamId>,
    /// Active UI tab ID (used for Context Bank badge resolution).
    pub active_tab_id: u8,
    /// Current host/transport tempo in BPM (used for tempo-synced delay subdivisions).
    pub host_bpm: f64,
    /// Latest real-time DIN MIDI bandwidth & voice-activity telemetry snapshot.
    pub telemetry: TelemetrySnapshot,
    /// Latest timestamped live MIDI Note On/Off telemetry (updated on the GUI thread).
    pub last_note_event: Option<LiveNoteTelemetry>,
    /// Latest live phase/output/backpressure snapshot from `SoftwareModulatorEngine`.
    pub modulator_snapshot: ModulatorSnapshot,
    /// Edit commands produced by UI controls during the current frame.
    pub pending_cmds: Vec<D::EditCmd>,
    /// Host-level toolbar actions triggered during the current frame.
    pub pending_actions: Vec<HostUiAction>,
    /// Optional session history + A/B buffer wired by the host shell.
    pub session: Option<&'a mut HostSessionState<D::State>>,
    /// Set to `true` when a toolbar action directly mutated persisted state
    /// (Undo/Redo, A/B, Scene capture/recall/rename/clear, Trigger config, Load/Reset).
    pub state_replaced: bool,
    /// Set to `true` when stale queued SysEx should be cleared before transmitting
    /// new toolbar packets (Reset, Load Patch, Sync Full — NOT Panic or partial syncs).
    pub clear_queue_requested: bool,
    /// Set to `true` when pending commands represent a discrete atomic compound edit
    /// that must record its own dedicated Undo checkpoint (bypassing the 500 ms coalesce window).
    pub force_undo_checkpoint: bool,
    /// Specific parameters whose soft-takeover state was unlatched by manual UI edits.
    pub unlatched_params: Vec<D::ParamId>,
    /// Whether the 8-knob Context Bank soft-takeover state was unlatched this frame.
    pub unlatched_context_bank: bool,
    /// Whether all soft-takeover states (explicit + Context Bank) were unlatched this frame.
    pub unlatched_all: bool,
    /// Most recent parameter updated by physical hardware control (`Live HW Sync`) and its timestamp.
    pub last_hw_touched: Option<(D::ParamId, Instant)>,
    /// Timestamp of the most recent `StateChanged` event ingested from hardware.
    pub last_hw_activity: Option<Instant>,
    /// Transient status line displayed in the host footer/toolbar.
    pub status_text: &'a mut String,
}

/// Duration (in seconds) over which the hardware-touch highlight ring fades out.
const HW_TOUCH_HIGHLIGHT_SECS: f32 = 0.6;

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
            host_bpm: DEFAULT_SMF_BPM,
            telemetry: TelemetrySnapshot::default(),
            last_note_event: None,
            modulator_snapshot: ModulatorSnapshot::default(),
            pending_cmds: Vec::new(),
            pending_actions: Vec::new(),
            session: None,
            state_replaced: false,
            clear_queue_requested: false,
            force_undo_checkpoint: false,
            unlatched_params: Vec::new(),
            unlatched_context_bank: false,
            unlatched_all: false,
            last_hw_touched: None,
            last_hw_activity: None,
            status_text,
        }
    }

    /// Attaches hardware-sync highlight & activity LED timestamps for this frame.
    #[inline]
    pub fn with_hw_sync_feedback(
        mut self,
        last_hw_touched: Option<(D::ParamId, Instant)>,
        last_hw_activity: Option<Instant>,
    ) -> Self {
        self.last_hw_touched = last_hw_touched;
        self.last_hw_activity = last_hw_activity;
        self
    }

    /// Returns a decaying highlight intensity (`1.0 -> 0.0` over ~600 ms) if `id`
    /// was recently driven by physical hardware controls.
    pub fn is_recently_hw_touched(&self, id: &D::ParamId) -> f32 {
        match &self.last_hw_touched {
            Some((touched_id, ts)) if touched_id == id => {
                let age = ts.elapsed().as_secs_f32();
                (1.0 - age / HW_TOUCH_HIGHLIGHT_SECS).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    /// Returns a decaying activity intensity (`1.0 -> 0.0` over ~600 ms) for the
    /// toolbar Live HW Sync LED.
    pub fn hw_activity_intensity(&self) -> f32 {
        match self.last_hw_activity {
            Some(ts) => {
                (1.0 - ts.elapsed().as_secs_f32() / HW_TOUCH_HIGHLIGHT_SECS).clamp(0.0, 1.0)
            }
            None => 0.0,
        }
    }

    /// Attaches per-session Undo/Redo history and A/B buffers to this frame's context.
    #[inline]
    pub fn with_session(mut self, session: &'a mut HostSessionState<D::State>) -> Self {
        self.session = Some(session);
        self
    }

    /// Attaches live host tempo (BPM) and DIN MIDI / voice telemetry to this frame's context.
    #[inline]
    pub fn with_telemetry(mut self, host_bpm: f64, telemetry: TelemetrySnapshot) -> Self {
        self.host_bpm = if host_bpm.is_finite() && host_bpm > 0.0 {
            host_bpm
        } else {
            DEFAULT_SMF_BPM
        };
        self.telemetry = telemetry;
        self
    }

    /// Attaches live phase/output/backpressure snapshots for the reusable Modulators drawer.
    #[inline]
    pub fn with_modulator_snapshot(mut self, modulator_snapshot: ModulatorSnapshot) -> Self {
        self.modulator_snapshot = modulator_snapshot;
        self
    }

    /// Attaches timestamped live MIDI / audition note telemetry for this frame.
    #[inline]
    pub fn with_live_note_event(mut self, last_note_event: Option<LiveNoteTelemetry>) -> Self {
        self.last_note_event = last_note_event;
        self
    }

    /// Read-only access to the inactive A/B comparison slot state (without duplicating storage).
    #[inline]
    pub fn ab_other_state(&self) -> Option<&D::State> {
        self.session.as_deref().and_then(|s| s.ab.slot_b.as_ref())
    }

    /// Enqueues a device edit command to be applied by the host after UI rendering.
    #[inline]
    pub fn push_cmd(&mut self, cmd: D::EditCmd) {
        self.pending_cmds.push(cmd);
    }

    /// Enqueues an atomic compound device edit command and requests a forced Undo checkpoint.
    #[inline]
    pub fn push_cmd_forced_undo(&mut self, cmd: D::EditCmd) {
        self.pending_cmds.push(cmd);
        self.force_undo_checkpoint = true;
    }

    /// Marks the start of a continuous UI drag gesture on the session's Undo history.
    #[inline]
    pub fn begin_undo_gesture(&mut self) {
        let snapshot = self.persisted.device_state.clone();
        if let Some(session) = self.session.as_deref_mut() {
            session.history.begin_gesture(snapshot);
        }
    }

    /// Marks the end of a continuous UI drag gesture on the session's Undo history.
    #[inline]
    pub fn end_undo_gesture(&mut self) {
        if let Some(session) = self.session.as_deref_mut() {
            session.history.end_gesture();
        }
    }

    /// Records a high-level host action triggered during UI rendering.
    #[inline]
    pub fn push_action(&mut self, action: HostUiAction) {
        self.pending_actions.push(action);
    }

    /// Requests the host shell to audition `req` immediately via `AuditionScheduler`.
    #[inline]
    pub fn trigger_audition(&mut self, req: AuditionTrigger) {
        self.pending_actions
            .push(HostUiAction::TriggerAudition(req));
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
        self.unlatched_context_bank = true;
    }

    /// Unlatches all explicit and Context Bank soft-takeover slots.
    #[inline]
    pub fn unlatch_all(&mut self) {
        self.learn.unlatch_all();
        self.unlatched_all = true;
    }

    /// Unlatches soft-takeover for a specific parameter edited by a custom interactive
    /// widget (e.g. algorithm node drag or envelope handle drag).
    #[inline]
    pub fn unlatch_param(&mut self, device: &D, param_id: &D::ParamId) {
        self.learn.unlatch_param_in_context(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            param_id,
        );
        if !self.unlatched_params.contains(param_id) {
            self.unlatched_params.push(param_id.clone());
        }
    }

    /// Returns the active MIDI Learn / Context Bank badge for `param_id`, if any.
    #[inline]
    pub fn binding_badge_for(&self, device: &D, param_id: &D::ParamId) -> Option<BindingBadge> {
        self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            param_id,
        )
    }

    /// Attaches the Vital-style MIDI Learn right-click context menu (`Learn MIDI`,
    /// `Clear MIDI Mapping`, `Reset to Default`) to a custom interactive widget response.
    ///
    /// Returns `true` if `Reset to Default` was clicked so the caller can emit the
    /// corresponding `EditCmd`.
    pub fn attach_learn_chrome(
        &mut self,
        device: &D,
        resp: &egui::Response,
        param_id: &D::ParamId,
    ) -> bool {
        self.attach_learn_context_menu(device, resp, param_id, None, |_| {})
    }

    /// Attaches the Vital-style MIDI Learn right-click context menu (`Learn MIDI`,
    /// `Clear MIDI Mapping`, `Reset to Default`) plus an optional section header and
    /// custom items to a custom interactive widget response.
    ///
    /// Automatically handles `Learn MIDI`, `Clear MIDI Mapping`, and soft-takeover
    /// unlatching on reset. Returns `true` if `Reset to Default` was clicked so the
    /// caller can emit the corresponding `EditCmd`.
    pub fn attach_learn_context_menu(
        &mut self,
        device: &D,
        resp: &egui::Response,
        param_id: &D::ParamId,
        header_label: Option<&str>,
        extra_items: impl FnOnce(&mut egui::Ui),
    ) -> bool {
        let has_explicit = self.learn.table.find_by_param(param_id).is_some();
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let mut reset_clicked = false;

        egui::Popup::context_menu(resp)
            .id(resp.id.with("midi_learn_ctx_menu"))
            .show(|ui| {
                if let Some(hdr) = header_label {
                    ui.label(RichText::new(hdr).size(10.0).weak());
                }
                if ui.button("Learn MIDI").clicked() {
                    learn_clicked = true;
                    ui.close();
                }
                if ui
                    .add_enabled(has_explicit, egui::Button::new("Clear MIDI Mapping"))
                    .clicked()
                {
                    clear_clicked = true;
                    ui.close();
                }
                ui.separator();
                if ui.button("Reset to Default").clicked() {
                    reset_clicked = true;
                    ui.close();
                }
                extra_items(ui);
            });

        let mut changed = false;
        self.apply_widget_actions(
            device,
            param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || {},
        );
        reset_clicked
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
        let is_dirty = device.is_param_dirty(&self.persisted.device_state, &param_id);
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();
        let hw_glow = self.is_recently_hw_touched(&param_id);

        ui.horizontal(|ui| {
            let mut slider = egui::Slider::new(value, range).clamping(egui::SliderClamping::Always);
            if let Some(fmt) = formatter {
                slider = slider.custom_formatter(move |v, _| fmt(v.round() as u8));
            }
            let resp = ui.add(slider);
            if resp.changed() {
                changed = true;
            }
            paint_hw_touch_ring(ui, resp.rect, hw_glow, false);
            attach_learn_chrome(
                ui,
                &resp,
                badge,
                is_dirty,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
        });

        self.apply_widget_actions(
            device,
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
        let is_dirty = device.is_param_dirty(&self.persisted.device_state, &param_id);
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();
        let hw_glow = self.is_recently_hw_touched(&param_id);

        ui.horizontal(|ui| {
            let resp = ui.add(egui::DragValue::new(value).range(range).speed(speed));
            if resp.changed() {
                changed = true;
            }
            paint_hw_touch_ring(ui, resp.rect, hw_glow, false);
            attach_learn_chrome(
                ui,
                &resp,
                badge,
                is_dirty,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
        });

        self.apply_widget_actions(
            device,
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
        let is_dirty = device.is_param_dirty(&self.persisted.device_state, &param_id);
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();
        let hw_glow = self.is_recently_hw_touched(&param_id);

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
                        if ui.selectable_label(*value == opt_val, opt_lbl).clicked()
                            && *value != opt_val
                        {
                            *value = opt_val;
                            changed = true;
                        }
                    }
                });
            paint_hw_touch_ring(ui, combo_resp.response.rect, hw_glow, false);
            attach_learn_chrome(
                ui,
                &combo_resp.response,
                badge,
                is_dirty,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
        });

        self.apply_widget_actions(
            device,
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
        let is_dirty = device.is_param_dirty(&self.persisted.device_state, &param_id);
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();
        let hw_glow = self.is_recently_hw_touched(&param_id);

        ui.horizontal(|ui| {
            let resp = ui.checkbox(checked, label);
            if resp.changed() {
                changed = true;
            }
            paint_hw_touch_ring(ui, resp.rect, hw_glow, false);
            attach_learn_chrome(
                ui,
                &resp,
                badge,
                is_dirty,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
        });

        self.apply_widget_actions(
            device,
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *checked = default_checked,
        );
        changed
    }

    /// Alias for [`Self::learnable_toggle_button`] with MIDI Learn chrome and dirty marker.
    pub fn learnable_toggle(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        param_id: D::ParamId,
        active: &mut bool,
        label: &str,
        default_active: bool,
    ) -> bool {
        self.learnable_toggle_button(ui, device, param_id, active, label, default_active)
    }

    /// Renders a learnable toggle button (compact alternative to checkbox for
    /// mixer/assign strips) with right-click MIDI Learn menu, dirty marker, and badge.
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
        let is_dirty = device.is_param_dirty(&self.persisted.device_state, &param_id);
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();
        let hw_glow = self.is_recently_hw_touched(&param_id);

        ui.horizontal(|ui| {
            let resp = ui.add(egui::Button::new(label).selected(*active));
            if resp.clicked() {
                *active = !*active;
                changed = true;
            }
            if is_dirty {
                ui.painter().circle_filled(
                    Pos2::new(resp.rect.right() - 4.5, resp.rect.top() + 4.5),
                    2.2,
                    Color32::from_rgb(245, 195, 70),
                );
            }
            paint_hw_touch_ring(ui, resp.rect, hw_glow, false);
            attach_learn_chrome(
                ui,
                &resp,
                badge,
                false,
                has_explicit,
                &mut learn_clicked,
                &mut clear_clicked,
                &mut reset_clicked,
            );
        });

        self.apply_widget_actions(
            device,
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *active = default_active,
        );
        changed
    }

    /// Renders a hardware-style rotary knob for `param_id` with vertical drag,
    /// double-click reset, right-click Vital-style MIDI Learn menu, formatted
    /// value readout, and compact CC / Context Bank badge.
    #[allow(clippy::too_many_arguments)]
    pub fn learnable_knob(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        param_id: D::ParamId,
        label: &str,
        value: &mut u8,
        range: RangeInclusive<u8>,
        default_val: u8,
        bipolar: bool,
        accent: Color32,
        diameter: f32,
        display_value: &str,
        control_tag: Option<&str>,
    ) -> bool {
        let badge = self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            &param_id,
        );
        let is_dirty = device.is_param_dirty(&self.persisted.device_state, &param_id);
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();
        let hw_glow = self.is_recently_hw_touched(&param_id);
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;

        let min_v = *range.start();
        let max_v = *range.end();
        let span = f32::from(max_v.saturating_sub(min_v)).max(1.0);
        let norm =
            (f32::from((*value).clamp(min_v, max_v).saturating_sub(min_v)) / span).clamp(0.0, 1.0);

        let col_w = (diameter + 36.0).max(78.0);
        ui.allocate_ui_with_layout(
            Vec2::new(col_w, diameter + 50.0),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                // Top label + optional dirty dot + optional [C1]/[C2] tag
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(label)
                            .size(10.5)
                            .strong()
                            .color(Color32::from_gray(240)),
                    );
                    if is_dirty {
                        render_dirty_dot(ui);
                    }
                    if let Some(tag) = control_tag {
                        ui.label(
                            RichText::new(tag)
                                .monospace()
                                .size(9.5)
                                .color(Color32::from_rgb(130, 210, 255)),
                        );
                    }
                });

                // Interactive rotary dial
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::splat(diameter), Sense::click_and_drag());

                if resp.double_clicked() {
                    *value = default_val;
                    ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                    changed = true;
                } else if resp.drag_started() {
                    ui.ctx().data_mut(|d| d.insert_temp(resp.id, norm));
                } else if resp.dragged() {
                    let fine = ui.input(|i| i.modifiers.shift);
                    let sensitivity = if fine { 0.002 } else { 0.0065 };
                    let delta = -resp.drag_delta().y * sensitivity;
                    let acc = ui
                        .ctx()
                        .data(|d| d.get_temp::<f32>(resp.id))
                        .unwrap_or(norm);
                    let new_norm = (acc + delta).clamp(0.0, 1.0);
                    ui.ctx().data_mut(|d| d.insert_temp(resp.id, new_norm));
                    let new_raw = min_v + (new_norm * span).round() as u8;
                    if new_raw != *value {
                        *value = new_raw;
                        changed = true;
                    }
                } else if resp.drag_stopped() {
                    ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                } else if resp.hovered() && ui.input(|i| i.modifiers.alt) {
                    let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll_y.abs() > 0.5 {
                        let step = if scroll_y > 0.0 { 1i16 } else { -1i16 };
                        let new_raw = (i16::from(*value) + step)
                            .clamp(i16::from(min_v), i16::from(max_v))
                            as u8;
                        if new_raw != *value {
                            *value = new_raw;
                            changed = true;
                        }
                    }
                }

                // Draw rotary knob via egui::Painter
                let painter = ui.painter_at(rect.expand(4.0));
                let center = rect.center();
                let radius = diameter * 0.42;
                let arc_r = diameter * 0.48;

                // 270-degree sweep: 135 deg (bottom-left) clockwise to 405 deg (bottom-right)
                let start_ang = 0.75 * PI;
                let sweep = 1.5 * PI;
                let cur_norm = (f32::from((*value).clamp(min_v, max_v).saturating_sub(min_v))
                    / span)
                    .clamp(0.0, 1.0);
                let val_ang = start_ang + cur_norm * sweep;

                // Background track arc (dark recess so it reads cleanly on colored BOSS panels)
                painter.add(Shape::line(
                    sample_arc_points(center, arc_r, start_ang, start_ang + sweep, 28),
                    Stroke::new(3.0, Color32::from_rgba_unmultiplied(12, 14, 18, 200)),
                ));

                // Active value arc (bipolar from 12-o'clock or unipolar from start)
                let (a0, a1) = if bipolar {
                    let mid_ang = start_ang + 0.5 * sweep;
                    if val_ang >= mid_ang {
                        (mid_ang, val_ang)
                    } else {
                        (val_ang, mid_ang)
                    }
                } else {
                    (start_ang, val_ang)
                };
                if (a1 - a0).abs() > 0.02 {
                    painter.add(Shape::line(
                        sample_arc_points(center, arc_r, a0, a1, 20),
                        Stroke::new(3.2, accent),
                    ));
                }

                // Center detent tick for bipolar knobs
                if bipolar {
                    let mid_ang = start_ang + 0.5 * sweep;
                    let t0 = Pos2::new(
                        center.x + (arc_r - 2.0) * mid_ang.cos(),
                        center.y + (arc_r - 2.0) * mid_ang.sin(),
                    );
                    let t1 = Pos2::new(
                        center.x + (arc_r + 3.0) * mid_ang.cos(),
                        center.y + (arc_r + 3.0) * mid_ang.sin(),
                    );
                    painter.line_segment([t0, t1], Stroke::new(1.2, Color32::from_gray(160)));
                }

                // Classic BOSS-style dark knurled cap with crisp silver/status rim
                let body_fill = if resp.dragged() {
                    Color32::from_rgb(44, 48, 56)
                } else if resp.hovered() {
                    Color32::from_rgb(34, 38, 45)
                } else {
                    Color32::from_rgb(22, 24, 29)
                };
                let rim_color = match badge {
                    Some(BindingBadge::Learning) => Color32::from_rgb(255, 110, 70),
                    Some(BindingBadge::Explicit { latched: true, .. }) => {
                        Color32::from_rgb(80, 215, 135)
                    }
                    Some(BindingBadge::ContextBank { latched: true, .. }) => {
                        Color32::from_rgb(95, 185, 255)
                    }
                    Some(BindingBadge::Explicit { latched: false, .. })
                    | Some(BindingBadge::ContextBank { latched: false, .. }) => {
                        Color32::from_rgb(230, 175, 55)
                    }
                    None => Color32::from_gray(125),
                };
                painter.circle(center, radius, body_fill, Stroke::new(1.6, rim_color));
                paint_hw_touch_ring(ui, rect, hw_glow, true);

                // Pointer line
                let p_in = Pos2::new(
                    center.x + (radius * 0.22) * val_ang.cos(),
                    center.y + (radius * 0.22) * val_ang.sin(),
                );
                let p_out = Pos2::new(
                    center.x + (radius * 0.85) * val_ang.cos(),
                    center.y + (radius * 0.85) * val_ang.sin(),
                );
                painter.line_segment([p_in, p_out], Stroke::new(2.2, Color32::WHITE));

                let tip = format!(
                    "{label}: {display_value} (raw {} / 0x{:02X})\nDrag vertically (Shift=fine, Alt+Scroll=step) • Double-click=reset • Right-click=MIDI Learn",
                    *value, *value
                );
                let resp = resp.on_hover_text(tip);
                attach_param_context_menu(
                    &resp,
                    has_explicit,
                    &mut learn_clicked,
                    &mut clear_clicked,
                    &mut reset_clicked,
                );

                // Value readout on its own line
                ui.label(
                    RichText::new(display_value)
                        .monospace()
                        .size(10.5)
                        .color(Color32::from_gray(215)),
                );

                // Reserved badge row so all knobs align vertically even when some lack badges
                ui.allocate_ui_with_layout(
                    Vec2::new(col_w, 16.0),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        if let Some(b) = badge {
                            let b_resp = render_binding_badge(ui, b);
                            attach_param_context_menu(
                                &b_resp,
                                has_explicit,
                                &mut learn_clicked,
                                &mut clear_clicked,
                                &mut reset_clicked,
                            );
                        }
                    },
                );
            },
        );

        self.apply_widget_actions(
            device,
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *value = default_val,
        );
        changed
    }

    /// Renders a hardware-style vertical fader (e.g. for Graphic EQ / Parametric EQ bands)
    /// with double-click reset, right-click MIDI Learn menu, and pickup badge.
    #[allow(clippy::too_many_arguments)]
    pub fn learnable_vslider(
        &mut self,
        ui: &mut egui::Ui,
        device: &D,
        param_id: D::ParamId,
        label: &str,
        value: &mut u8,
        range: RangeInclusive<u8>,
        default_val: u8,
        bipolar: bool,
        accent: Color32,
        height: f32,
        display_value: &str,
    ) -> bool {
        let badge = self.learn.badge_for_param(
            device,
            &self.persisted.device_state,
            self.active_tab_id,
            &param_id,
        );
        let is_dirty = device.is_param_dirty(&self.persisted.device_state, &param_id);
        let has_explicit = self.learn.table.find_by_param(&param_id).is_some();
        let hw_glow = self.is_recently_hw_touched(&param_id);
        let mut changed = false;
        let mut reset_clicked = false;
        let mut learn_clicked = false;
        let mut clear_clicked = false;

        let min_v = *range.start();
        let max_v = *range.end();
        let span = f32::from(max_v.saturating_sub(min_v)).max(1.0);

        ui.allocate_ui_with_layout(
            Vec2::new(50.0, height + 50.0),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(label)
                            .size(10.5)
                            .strong()
                            .color(Color32::from_gray(235)),
                    );
                    if is_dirty {
                        render_dirty_dot(ui);
                    }
                });

                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(28.0, height), Sense::click_and_drag());

                let track_top = rect.top() + 8.0;
                let track_bot = rect.bottom() - 8.0;
                let track_h = (track_bot - track_top).max(1.0);

                let norm = (f32::from((*value).clamp(min_v, max_v).saturating_sub(min_v)) / span)
                    .clamp(0.0, 1.0);

                if resp.double_clicked() {
                    *value = default_val;
                    ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                    changed = true;
                } else if resp.drag_started() {
                    ui.ctx().data_mut(|d| d.insert_temp(resp.id, norm));
                } else if resp.dragged() {
                    let fine = ui.input(|i| i.modifiers.shift);
                    let new_norm = if fine {
                        let acc = ui
                            .ctx()
                            .data(|d| d.get_temp::<f32>(resp.id))
                            .unwrap_or(norm);
                        let next = (acc - resp.drag_delta().y * 0.002).clamp(0.0, 1.0);
                        ui.ctx().data_mut(|d| d.insert_temp(resp.id, next));
                        Some(next)
                    } else {
                        resp.interact_pointer_pos().map(|pos| {
                            let next = ((track_bot - pos.y) / track_h).clamp(0.0, 1.0);
                            ui.ctx().data_mut(|d| d.insert_temp(resp.id, next));
                            next
                        })
                    };
                    if let Some(new_norm) = new_norm {
                        let new_raw = min_v + (new_norm * span).round() as u8;
                        if new_raw != *value {
                            *value = new_raw;
                            changed = true;
                        }
                    }
                } else if resp.drag_stopped() {
                    ui.ctx().data_mut(|d| d.remove_temp::<f32>(resp.id));
                } else if resp.hovered() && ui.input(|i| i.modifiers.alt) {
                    let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll_y.abs() > 0.5 {
                        let step = if scroll_y > 0.0 { 1i16 } else { -1i16 };
                        let new_raw = (i16::from(*value) + step)
                            .clamp(i16::from(min_v), i16::from(max_v))
                            as u8;
                        if new_raw != *value {
                            *value = new_raw;
                            changed = true;
                        }
                    }
                }

                let cur_norm = (f32::from((*value).clamp(min_v, max_v).saturating_sub(min_v))
                    / span)
                    .clamp(0.0, 1.0);
                let thumb_y = track_bot - cur_norm * track_h;
                let cx = rect.center().x;

                let painter = ui.painter_at(rect.expand(2.0));

                // Groove
                let groove = Rect::from_min_max(
                    Pos2::new(cx - 2.5, track_top),
                    Pos2::new(cx + 2.5, track_bot),
                );
                painter.rect_filled(groove, CornerRadius::same(2), Color32::from_gray(24));

                // Center detent ticks for bipolar faders
                let mid_y = 0.5 * (track_top + track_bot);
                if bipolar {
                    painter.line_segment(
                        [Pos2::new(cx - 10.0, mid_y), Pos2::new(cx + 10.0, mid_y)],
                        Stroke::new(1.0, Color32::from_gray(110)),
                    );
                }

                // Active fill bar
                let (fy0, fy1) = if bipolar {
                    if thumb_y < mid_y {
                        (thumb_y, mid_y)
                    } else {
                        (mid_y, thumb_y)
                    }
                } else {
                    (thumb_y, track_bot)
                };
                if (fy1 - fy0).abs() > 0.5 {
                    painter.rect_filled(
                        Rect::from_min_max(Pos2::new(cx - 2.5, fy0), Pos2::new(cx + 2.5, fy1)),
                        CornerRadius::same(1),
                        accent,
                    );
                }

                // Hardware fader cap
                let cap = Rect::from_center_size(Pos2::new(cx, thumb_y), Vec2::new(22.0, 11.0));
                let cap_fill = if resp.dragged() {
                    Color32::from_gray(95)
                } else if resp.hovered() {
                    Color32::from_gray(80)
                } else {
                    Color32::from_gray(64)
                };
                painter.rect_filled(cap, CornerRadius::same(2), cap_fill);
                painter.rect_stroke(
                    cap,
                    CornerRadius::same(2),
                    Stroke::new(1.0, Color32::from_gray(150)),
                    egui::StrokeKind::Inside,
                );
                painter.line_segment(
                    [Pos2::new(cap.left() + 3.0, thumb_y), Pos2::new(cap.right() - 3.0, thumb_y)],
                    Stroke::new(1.5, Color32::WHITE),
                );
                paint_hw_touch_ring(ui, rect, hw_glow, false);

                let tip = format!(
                    "{label}: {display_value} (raw {} / 0x{:02X})\nDrag vertically (Alt+Scroll=step) • Double-click=reset • Right-click=MIDI Learn",
                    *value, *value
                );
                let resp = resp.on_hover_text(tip);
                attach_param_context_menu(
                    &resp,
                    has_explicit,
                    &mut learn_clicked,
                    &mut clear_clicked,
                    &mut reset_clicked,
                );

                ui.label(
                    RichText::new(display_value)
                        .monospace()
                        .size(10.0)
                        .color(Color32::from_gray(215)),
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(50.0, 16.0),
                    egui::Layout::top_down(egui::Align::Center),
                    |ui| {
                        if let Some(b) = badge {
                            let b_resp = render_binding_badge(ui, b);
                            attach_param_context_menu(
                                &b_resp,
                                has_explicit,
                                &mut learn_clicked,
                                &mut clear_clicked,
                                &mut reset_clicked,
                            );
                        }
                    },
                );
            },
        );

        self.apply_widget_actions(
            device,
            &param_id,
            learn_clicked,
            clear_clicked,
            reset_clicked,
            &mut changed,
            || *value = default_val,
        );
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_widget_actions(
        &mut self,
        device: &D,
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
        if clear_clicked && self.learn.clear_param(param_id) {
            self.persisted.midi_learn = self.learn.table.clone();
            self.set_status(format!("Cleared MIDI mapping for {param_id:?}"));
        }
        if reset_clicked {
            apply_default();
            *changed = true;
        }
        if *changed {
            // Manual UI edit unlatches both explicit bindings and matching Context Bank slots.
            self.learn.unlatch_param_in_context(
                device,
                &self.persisted.device_state,
                self.active_tab_id,
                param_id,
            );
            if !self.unlatched_params.contains(param_id) {
                self.unlatched_params.push(param_id.clone());
            }
        }
    }
}

fn sample_arc_points(
    center: Pos2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    steps: usize,
) -> Vec<Pos2> {
    let n = steps.max(2);
    (0..=n)
        .map(|i| {
            let t = (i as f32) / (n as f32);
            let a = start_angle + t * (end_angle - start_angle);
            Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect()
}

/// Draws a decaying emerald/cyan highlight ring around a control driven by physical hardware.
fn paint_hw_touch_ring(ui: &egui::Ui, rect: Rect, intensity: f32, circular: bool) {
    if intensity <= 0.01 {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(16));
    let alpha = (intensity.clamp(0.0, 1.0) * 230.0).round() as u8;
    let color = Color32::from_rgba_unmultiplied(80, 235, 175, alpha);
    let painter = ui.painter_at(rect.expand(6.0));
    if circular {
        painter.circle_stroke(
            rect.center(),
            rect.width().min(rect.height()) * 0.5 + 2.0,
            Stroke::new(2.2, color),
        );
    } else {
        painter.rect_stroke(
            rect.expand(2.5),
            CornerRadius::same(5),
            Stroke::new(2.0, color),
            egui::StrokeKind::Outside,
        );
    }
}

/// Renders a subtle amber dot indicating a parameter differs from its factory default.
pub fn render_dirty_dot(ui: &mut egui::Ui) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(8.0, 12.0), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), 2.6, Color32::from_rgb(250, 195, 75));
    resp.on_hover_text("Modified from factory default (double-click or right-click to reset)")
}

/// Attaches the standard MIDI Learn right-click context menu, optional dirty
/// parameter indicator dot, and CC / Context Bank binding badge to a control.
#[allow(clippy::too_many_arguments)]
pub fn attach_learn_chrome(
    ui: &mut egui::Ui,
    resp: &egui::Response,
    badge: Option<BindingBadge>,
    is_dirty: bool,
    has_explicit_mapping: bool,
    learn_clicked: &mut bool,
    clear_clicked: &mut bool,
    reset_clicked: &mut bool,
) {
    attach_param_context_menu(
        resp,
        has_explicit_mapping,
        learn_clicked,
        clear_clicked,
        reset_clicked,
    );
    if is_dirty {
        render_dirty_dot(ui);
    }
    if let Some(b) = badge {
        let badge_resp = render_binding_badge(ui, b);
        attach_param_context_menu(
            &badge_resp,
            has_explicit_mapping,
            learn_clicked,
            clear_clicked,
            reset_clicked,
        );
    }
}

fn attach_param_context_menu(
    resp: &egui::Response,
    has_explicit_mapping: bool,
    learn_clicked: &mut bool,
    clear_clicked: &mut bool,
    reset_clicked: &mut bool,
) {
    // Use an explicit popup ID distinct from `resp.id.with("popup")` (which `egui::ComboBox`
    // uses for its own dropdown menu). Without a distinct ID, left-clicking a ComboBox
    // immediately closes the dropdown via `Popup::context_menu`'s left-click close command.
    egui::Popup::context_menu(resp)
        .id(resp.id.with("midi_learn_ctx_menu"))
        .show(|ui| {
            if ui.button("Learn MIDI").clicked() {
                *learn_clicked = true;
                ui.close();
            }
            if ui
                .add_enabled(
                    has_explicit_mapping,
                    egui::Button::new("Clear MIDI Mapping"),
                )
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

    let inner = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke_color))
        .corner_radius(CornerRadius::same(3))
        .inner_margin(Margin::symmetric(4, 1))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).monospace().size(10.0).color(text_color))
                    .sense(Sense::click()),
            )
        });
    inner.inner.on_hover_text(tooltip)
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
    ImportSyx,
    ExportSyx,
    ImportMid,
    ExportMid,
}

/// Returns a user-writable default patches directory so Save/Load/Export work
/// reliably both standalone and inside DAWs whose working directory may be read-only.
pub fn default_patches_dir() -> PathBuf {
    #[cfg(windows)]
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata).join("soundeasel").join("patches");
        }
    }
    #[cfg(not(windows))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join("soundeasel").join("patches");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("soundeasel")
                    .join("patches");
            }
        }
    }
    PathBuf::from("patches")
}

/// Persistent UI state for [`render_host_toolbar`].
#[derive(Clone, Debug)]
pub struct HostToolbarState {
    modal: Option<FileModalMode>,
    patches_dir: PathBuf,
    patch_path: String,
    syx_path: String,
    import_syx_path: String,
    import_mid_path: String,
    mid_path: String,
    include_reset_in_syx: bool,
    send_imported_syx_to_hw: bool,
    send_imported_mid_to_hw: bool,
    stop_mid_at_first_note_on: bool,
    import_mid_scene_target: Option<u8>,
    include_reset_in_mid: bool,
    smf_bpm: f64,
    smf_ppqn: u16,
    scenes_expanded: bool,
    pub modulators_expanded: bool,
    selected_mod_lane: usize,
    renaming_scene: Option<(u8, String)>,
    show_trigger_popover: bool,
    pub follow_active_part: bool,
    pub audition_mode: AuditionMode,
    discovered_patches: Vec<PathBuf>,
    discovered_syx: Vec<PathBuf>,
    discovered_mid: Vec<PathBuf>,
}

impl Default for HostToolbarState {
    fn default() -> Self {
        Self::for_device_slug("synth")
    }
}

impl HostToolbarState {
    /// Creates toolbar state with default filenames derived from `device_slug`.
    pub fn for_device_slug(device_slug: &str) -> Self {
        let dir = default_patches_dir();
        Self {
            modal: None,
            patch_path: dir
                .join(format!("{device_slug}_patch.json"))
                .display()
                .to_string(),
            syx_path: dir
                .join(format!("{device_slug}_sync.syx"))
                .display()
                .to_string(),
            import_syx_path: dir
                .join(format!("{device_slug}_sync.syx"))
                .display()
                .to_string(),
            import_mid_path: dir
                .join(format!("{device_slug}_setup.mid"))
                .display()
                .to_string(),
            mid_path: dir
                .join(format!("{device_slug}_setup.mid"))
                .display()
                .to_string(),
            patches_dir: dir,
            include_reset_in_syx: true,
            send_imported_syx_to_hw: true,
            send_imported_mid_to_hw: true,
            stop_mid_at_first_note_on: true,
            import_mid_scene_target: None,
            include_reset_in_mid: true,
            smf_bpm: DEFAULT_SMF_BPM,
            smf_ppqn: DEFAULT_SMF_PPQN,
            scenes_expanded: false,
            modulators_expanded: false,
            selected_mod_lane: 0,
            renaming_scene: None,
            show_trigger_popover: false,
            follow_active_part: false,
            audition_mode: AuditionMode::Note,
            discovered_patches: Vec::new(),
            discovered_syx: Vec::new(),
            discovered_mid: Vec::new(),
        }
    }

    fn refresh_discovered_patches(&mut self) {
        self.discovered_patches.clear();
        self.discovered_syx.clear();
        self.discovered_mid.clear();
        for dir in [self.patches_dir.as_path(), Path::new("patches")] {
            if let Ok(read_dir) = fs::read_dir(dir) {
                for entry in read_dir.flatten() {
                    let p = entry.path();
                    match p.extension().and_then(|e| e.to_str()) {
                        Some("json") if !self.discovered_patches.contains(&p) => {
                            self.discovered_patches.push(p);
                        }
                        Some("syx") if !self.discovered_syx.contains(&p) => {
                            self.discovered_syx.push(p);
                        }
                        Some(ext)
                            if (ext.eq_ignore_ascii_case("mid")
                                || ext.eq_ignore_ascii_case("midi"))
                                && !self.discovered_mid.contains(&p) =>
                        {
                            self.discovered_mid.push(p);
                        }
                        _ => {}
                    }
                }
            }
        }
        self.discovered_patches.sort();
        self.discovered_syx.sort();
        self.discovered_mid.sort();
    }
}

/// Renders the shared host toolbar (at most 2 compact rows at desktop width):
/// - Row 1: Device title, host `port_controls` (including single BPM), and DIN MIDI telemetry
/// - Row 2: `File` menu, `Settings` menu, Undo/Redo/A-B/Scenes/Modulators,
///   Audition/Follow Part (multitimbral only)/Panic, Hardware Pull/Live Sync, and capability-gated Sync buttons
pub fn render_host_toolbar<D: SynthDevice>(
    ui: &mut egui::Ui,
    device: &D,
    ctx: &mut HostUiContext<'_, D>,
    out: &mut OutboundQueue,
    toolbar: &mut HostToolbarState,
    port_controls: impl FnOnce(&mut egui::Ui),
) {
    let desc = device.descriptor();

    // Keyboard shortcuts for Undo / Redo when no text input owns keyboard focus
    let mut shortcut_undo = false;
    let mut shortcut_redo = false;
    if !ui.ctx().egui_wants_keyboard_input() {
        ui.input(|i| {
            let cmd = i.modifiers.command || i.modifiers.ctrl;
            if cmd && i.key_pressed(egui::Key::Z) {
                if i.modifiers.shift {
                    shortcut_redo = true;
                } else {
                    shortcut_undo = true;
                }
            } else if cmd && i.key_pressed(egui::Key::Y) {
                shortcut_redo = true;
            }
        });
    }

    // Row 1: Device brand + Host MIDI I/O routing + Single BPM + Compact DIN MIDI Telemetry Strip
    ui.spacing_mut().item_spacing = Vec2::new(5.0, 3.0);
    ui.spacing_mut().button_padding = Vec2::new(5.0, 2.5);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(device.name())
                .strong()
                .size(13.5)
                .color(Color32::from_rgb(130, 195, 255)),
        );
        ui.separator();
        port_controls(ui);
        ui.separator();
        render_telemetry_strip(ui, &ctx.telemetry, device.max_polyphony());
    });

    ui.add_space(1.0);

    let (can_undo, can_redo, ab_is_b) = match ctx.session.as_deref() {
        Some(s) => (s.history.can_undo(), s.history.can_redo(), s.ab.active_is_b),
        None => (true, true, false),
    };
    let mut do_undo = shortcut_undo;
    let mut do_redo = shortcut_redo;
    let mut do_toggle_ab = false;
    let mut do_copy_a_to_b = false;
    let mut trigger_export_mid = false;

    // Row 2: File, Settings, Edit/Session, Live Performance/Panic, Hardware Sync
    ui.horizontal_wrapped(|ui| {
        ui.menu_button("File", |ui| {
            if ui.button("Save Patch...").clicked() {
                toolbar.modal = Some(FileModalMode::SavePatch);
                ui.close();
            }
            if ui.button("Load Patch...").clicked() {
                toolbar.refresh_discovered_patches();
                toolbar.modal = Some(FileModalMode::LoadPatch);
                ui.close();
            }
            ui.separator();
            if device.supports_hardware_pull()
                && ui
                    .button("Import .syx...")
                    .on_hover_text("Import a raw .syx bulk dump file into the editor")
                    .clicked()
            {
                toolbar.refresh_discovered_patches();
                toolbar.modal = Some(FileModalMode::ImportSyx);
                ui.close();
            }
            if ui.button("Export .syx...").clicked() {
                toolbar.modal = Some(FileModalMode::ExportSyx);
                ui.close();
            }
            ui.separator();
            if ui
                .button("Import .mid Setup...")
                .on_hover_text(
                    "Import setup SysEx/CC/PC header events from a .mid file into live state or a scene slot",
                )
                .clicked()
            {
                toolbar.refresh_discovered_patches();
                toolbar.modal = Some(FileModalMode::ImportMid);
                ui.close();
            }
            if ui
                .button("Export Setup .mid")
                .on_hover_text(format!(
                    "One-click export paced Standard MIDI File setup bar ({:.1} BPM, {} PPQN) to {}",
                    active_export_bpm(ctx, toolbar),
                    toolbar.smf_ppqn,
                    toolbar.mid_path
                ))
                .clicked()
            {
                trigger_export_mid = true;
                ui.close();
            }
            if ui.button("Export Setup .mid As...").clicked() {
                toolbar.modal = Some(FileModalMode::ExportMid);
                ui.close();
            }
        });

        ui.menu_button("Settings", |ui| {
            let mut auto_sync = ctx.persisted.auto_sync_on_load;
            if ui
                .checkbox(&mut auto_sync, "Auto-Sync on Load")
                .on_hover_text(
                    "Automatically send hardware sync when loading a DAW project or patch",
                )
                .changed()
            {
                ctx.persisted.auto_sync_on_load = auto_sync;
                ctx.push_action(HostUiAction::SetAutoSyncOnLoad(auto_sync));
                ctx.set_status(if auto_sync {
                    "Enabled Auto-Sync on Load"
                } else {
                    "Disabled Auto-Sync on Load"
                });
            }

            let mut bank_enabled = ctx.learn.table.context_bank_enabled;
            if ui
                .checkbox(&mut bank_enabled, "CC 21-28 Bank")
                .on_hover_text(
                    "Dynamically map Launchkey CCs 21..=28 to the active tab's 8-knob Context Bank",
                )
                .changed()
            {
                ctx.learn.table.context_bank_enabled = bank_enabled;
                ctx.persisted.midi_learn.context_bank_enabled = bank_enabled;
                ctx.unlatch_context_bank();
                ctx.set_status(if bank_enabled {
                    "Enabled Launchkey CC 21-28 Context Bank"
                } else {
                    "Disabled Launchkey CC 21-28 Context Bank"
                });
            }

            ui.separator();
            ui.horizontal(|ui| {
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
            ui.horizontal(|ui| {
                ui.label(".mid Export PPQN:");
                ui.add(
                    egui::DragValue::new(&mut toolbar.smf_ppqn)
                        .range(24..=1920)
                        .speed(1.0)
                        .suffix(" PPQN"),
                )
                .on_hover_text("Ticks per quarter note (PPQN) for Export Setup .mid");
            });
            ui.checkbox(
                &mut toolbar.include_reset_in_mid,
                "Prepend reset SysEx in .mid",
            );
        });

        ui.separator();

        if ui
            .button("Reset")
            .on_hover_text("Send device reset SysEx (e.g. GS Reset) and reset editor state to defaults")
            .clicked()
        {
            if let Some(session) = ctx.session.as_deref_mut() {
                session
                    .history
                    .push_undo_checkpoint_forced(ctx.persisted.device_state.clone());
            }
            out.clear();
            device.reset_state(&mut ctx.persisted.device_state);
            device.reset_messages(&ctx.persisted.device_state, out);
            if out.is_empty() {
                device.sync_hardware(&ctx.persisted.device_state, out);
            }
            ctx.persisted.active_scene = None;
            ctx.state_replaced = true;
            ctx.clear_queue_requested = true;
            ctx.unlatch_all();
            let added = out.sysex_len() + out.channel_len();
            ctx.set_status(format!("Reset state and queued hardware reset ({added} packet(s))"));
        }

        if ui
            .add_enabled(can_undo, egui::Button::new("Undo"))
            .on_hover_text("Undo last change via diff (Ctrl+Z)")
            .clicked()
        {
            do_undo = true;
        }
        if ui
            .add_enabled(can_redo, egui::Button::new("Redo"))
            .on_hover_text("Redo last undone change via diff (Ctrl+Shift+Z)")
            .clicked()
        {
            do_redo = true;
        }

        let ab_label = if ab_is_b { "A/B [B]" } else { "A/B [A]" };
        if ui
            .add(egui::Button::new(ab_label).selected(ab_is_b))
            .on_hover_text("Toggle A/B comparison state via diff")
            .clicked()
        {
            do_toggle_ab = true;
        }
        if ui
            .button("A->B")
            .on_hover_text("Copy slot A state into slot B")
            .clicked()
        {
            do_copy_a_to_b = true;
        }

        let scenes_label = match ctx.persisted.active_scene {
            Some(idx) => format!("Scenes [{}]", idx + 1),
            None => "Scenes".to_string(),
        };
        if ui
            .add(egui::Button::new(scenes_label).selected(toolbar.scenes_expanded))
            .on_hover_text("Toggle 16-slot diff-based Scene/Snapshot strip")
            .clicked()
        {
            toolbar.scenes_expanded = !toolbar.scenes_expanded;
        }

        let active_mods = ctx.persisted.modulators.iter().filter(|m| m.enabled).count();
        let mods_label = if active_mods > 0 {
            format!("Modulators [{active_mods}]")
        } else {
            "Modulators".to_string()
        };
        if ui
            .add(egui::Button::new(mods_label).selected(toolbar.modulators_expanded))
            .on_hover_text("Toggle 4-lane tempo-synced CC LFO / Step Sequencer drawer")
            .clicked()
        {
            toolbar.modulators_expanded = !toolbar.modulators_expanded;
        }

        ui.separator();

        if desc.is_multitimbral
            && ui
                .add(egui::Button::new("Follow Part").selected(toolbar.follow_active_part))
                .on_hover_text(
                    "Route incoming controller notes & performance CCs to the active part's MIDI channel (stuck-note safe)",
                )
                .clicked()
            {
                toolbar.follow_active_part = !toolbar.follow_active_part;
                ctx.push_action(HostUiAction::SetFollowActivePart(
                    toolbar.follow_active_part,
                ));
                ctx.set_status(if toolbar.follow_active_part {
                    "Follow Active Part enabled"
                } else {
                    "Follow Active Part disabled"
                });
            }

        let aud_label = match toolbar.audition_mode {
            AuditionMode::Note => "Audition",
            AuditionMode::Triad => "Audition (Triad)",
            AuditionMode::DrumHit => "Audition (Drum)",
        };
        let aud_resp = ui
            .button(aud_label)
            .on_hover_text(
                "Trigger preview note/chord on active part (right-click to choose Note / Triad / Drum Hit)",
            );
        if aud_resp.clicked() {
            if let Some(ch) = device.active_part_channel(&ctx.persisted.device_state) {
                let port = device.output_port(&ctx.persisted.device_state);
                ctx.trigger_audition(AuditionTrigger::for_mode(port, ch, toolbar.audition_mode));
                ctx.set_status(format!(
                    "Audition {:?} on Ch {}",
                    toolbar.audition_mode,
                    ch + 1
                ));
            } else {
                ctx.set_status("Cannot audition: active part MIDI channel is OFF");
            }
        }
        egui::Popup::context_menu(&aud_resp)
            .id(aud_resp.id.with("audition_mode_ctx_menu"))
            .show(|ui| {
                for (mode, lbl) in [
                    (AuditionMode::Note, "Note (C4)"),
                    (AuditionMode::Triad, "Triad (C-E-G)"),
                    (AuditionMode::DrumHit, "Drum Hit (Kick)"),
                ] {
                    if ui
                        .selectable_label(toolbar.audition_mode == mode, lbl)
                        .clicked()
                    {
                        toolbar.audition_mode = mode;
                        ui.close();
                    }
                }
            });

        if ui
            .add(
                egui::Button::new(RichText::new("Panic").strong().color(Color32::WHITE))
                    .fill(Color32::from_rgb(165, 38, 34)),
            )
            .on_hover_text("Send immediate All Notes Off (CC 123) + All Sound Off (CC 120) on all 16 channels")
            .clicked()
        {
            emit_panic(device.output_port(&ctx.persisted.device_state), out);
            ctx.push_action(HostUiAction::Panic);
            ctx.set_status("PANIC: Sent All Notes Off + All Sound Off on Ch 1–16");
        }

        ui.separator();

        if device.supports_hardware_pull() {
            if ui
                .button("Pull from Hardware")
                .on_hover_text("Request the current voice/patch from connected hardware via Dump Request SysEx")
                .clicked()
            {
                device.request_hardware_state(&ctx.persisted.device_state, out);
                ctx.push_action(HostUiAction::PullFromHardware);
                ctx.set_status("Sent hardware Dump Request — awaiting bulk reply...");
            }

            let sync_on = ctx.persisted.hardware_sync_enabled;
            let mut sync_tip = if device.clap_id().contains("sc88pro") {
                "Mirrors incoming Roland GS DT1 SysEx & mixer CCs into UI (requires SC-88Pro MIDI OUT cable and MIDI OUT/THRU set to OUT; power cycle required)"
                    .to_string()
            } else {
                "Mirrors physical synth controls into UI (requires MIDI Control = ON on hardware)"
                    .to_string()
            };
            if device.clap_id().contains("reface-dx") {
                sync_tip.push_str(
                    "\nNote: Menu params (EG / LFO / Effects) sync on Preset Change or manual Pull.",
                );
            }
            let sync_btn = if sync_on {
                egui::Button::new(RichText::new("Live HW Sync").strong().color(Color32::WHITE))
                    .fill(Color32::from_rgb(28, 122, 92))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(80, 225, 165)))
            } else {
                egui::Button::new("Live HW Sync")
            };
            if ui.add(sync_btn).on_hover_text(sync_tip).clicked() {
                let next = !sync_on;
                ctx.persisted.hardware_sync_enabled = next;
                ctx.state_replaced = true;
                ctx.push_action(HostUiAction::SetHardwareSyncEnabled(next));
                ctx.set_status(if next {
                    "Live Hardware Sync enabled"
                } else {
                    "Live Hardware Sync disabled"
                });
            }

            // Activity LED pulsing briefly whenever StateChanged arrives from hardware
            let activity = ctx.hw_activity_intensity();
            if activity > 0.01 {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(16));
            }
            let (led_rect, led_resp) = ui.allocate_exact_size(Vec2::new(12.0, 14.0), Sense::hover());
            let led_color = if activity > 0.01 {
                let g = (150.0 + 105.0 * activity).round() as u8;
                Color32::from_rgb(55, g, 145)
            } else if sync_on {
                Color32::from_rgb(38, 95, 72)
            } else {
                Color32::from_rgb(48, 52, 60)
            };
            ui.painter()
                .circle_filled(led_rect.center(), 4.2, led_color);
            ui.painter().circle_stroke(
                led_rect.center(),
                4.2,
                Stroke::new(1.0, Color32::from_gray(95)),
            );
            led_resp.on_hover_text("Hardware Sync activity LED");
        }

        let show_sync_part = desc.is_multitimbral;
        let show_sync_efx = desc.has_independent_efx_sync;
        let sync_full_label = if show_sync_part || show_sync_efx {
            "Sync Full"
        } else {
            "Sync"
        };

        if ui
            .button(sync_full_label)
            .on_hover_text("Transmit all non-default device parameters to hardware")
            .clicked()
        {
            out.clear();
            device.sync_scope(&ctx.persisted.device_state, SyncScope::Full, out);
            ctx.clear_queue_requested = true;
            ctx.push_action(HostUiAction::SyncScope(SyncScope::Full));
            let added = out.sysex_len() + out.channel_len();
            if added == 0 {
                ctx.set_status("Hardware already matches default state (0 diff packets)");
            } else {
                ctx.set_status(format!("Queued full hardware sync ({added} packet(s))"));
            }
        }

        if show_sync_part
            && ui
                .button("Sync Part")
                .on_hover_text("Transmit only the active part's tone, non-default parameters, and EFX toggle")
                .clicked()
        {
            let before = out.sysex_len() + out.channel_len();
            device.sync_scope(&ctx.persisted.device_state, SyncScope::ActivePart, out);
            ctx.push_action(HostUiAction::SyncScope(SyncScope::ActivePart));
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            ctx.set_status(format!("Queued active part sync ({added} packet(s))"));
        }

        if show_sync_efx
            && ui
                .button("Sync EFX")
                .on_hover_text("Transmit active Insertion Effect type, parameters, routing toggles, and modulation")
                .clicked()
        {
            let before = out.sysex_len() + out.channel_len();
            device.sync_scope(&ctx.persisted.device_state, SyncScope::EfxOnly, out);
            ctx.push_action(HostUiAction::SyncScope(SyncScope::EfxOnly));
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            ctx.set_status(format!("Queued EFX sync ({added} packet(s))"));
        }
    });

    if trigger_export_mid {
        export_setup_mid_now(device, ctx, toolbar);
    }

    if do_undo {
        ctx.push_action(HostUiAction::Undo);
        let pair = ctx
            .session
            .as_deref_mut()
            .and_then(|s| s.history.undo(&ctx.persisted.device_state));
        if let Some((old_state, new_state)) = pair {
            let before = out.sysex_len() + out.channel_len();
            device.diff_states(&old_state, &new_state, out);
            ctx.persisted.device_state = new_state;
            ctx.persisted.active_scene = None;
            ctx.state_replaced = true;
            ctx.unlatch_all();
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            ctx.set_status(format!("Undo ({added} diff packet(s))"));
        }
    }

    if do_redo {
        ctx.push_action(HostUiAction::Redo);
        let pair = ctx
            .session
            .as_deref_mut()
            .and_then(|s| s.history.redo(&ctx.persisted.device_state));
        if let Some((old_state, new_state)) = pair {
            let before = out.sysex_len() + out.channel_len();
            device.diff_states(&old_state, &new_state, out);
            ctx.persisted.device_state = new_state;
            ctx.persisted.active_scene = None;
            ctx.state_replaced = true;
            ctx.unlatch_all();
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            ctx.set_status(format!("Redo ({added} diff packet(s))"));
        }
    }

    if do_toggle_ab {
        ctx.push_action(HostUiAction::ToggleAb);
        let toggled = ctx.session.as_deref_mut().map(|s| {
            let pair = s.ab.toggle_ab(&ctx.persisted.device_state);
            (pair, s.ab.active_is_b)
        });
        if let Some(((old_state, new_state), now_b)) = toggled {
            let before = out.sysex_len() + out.channel_len();
            device.diff_states(&old_state, &new_state, out);
            ctx.persisted.device_state = new_state;
            ctx.persisted.active_scene = None;
            ctx.state_replaced = true;
            ctx.unlatch_all();
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            let slot_lbl = if now_b { "B" } else { "A" };
            ctx.set_status(format!(
                "Switched to A/B slot {slot_lbl} ({added} diff packet(s))"
            ));
        }
    }

    if do_copy_a_to_b {
        ctx.push_action(HostUiAction::CopyAToB);
        let copied = ctx
            .session
            .as_deref_mut()
            .and_then(|s| s.ab.copy_a_to_b(&ctx.persisted.device_state));
        if let Some((old_state, new_state)) = copied {
            let before = out.sysex_len() + out.channel_len();
            device.diff_states(&old_state, &new_state, out);
            ctx.persisted.device_state = new_state;
            ctx.state_replaced = true;
            ctx.unlatch_all();
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            ctx.set_status(format!("Copied A -> B ({added} diff packet(s))"));
        } else {
            ctx.set_status("Copied slot A into slot B");
        }
    }

    if toolbar.scenes_expanded {
        render_scene_strip(ui, device, ctx, out, toolbar);
    }

    if toolbar.modulators_expanded {
        modulator_ui::render_modulator_drawer(ui, device, ctx, toolbar);
    }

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
                    ui.horizontal_wrapped(|ui| {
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
    render_scene_modals(ui, ctx, toolbar);
}

fn render_telemetry_strip(ui: &mut egui::Ui, telemetry: &TelemetrySnapshot, max_polyphony: u16) {
    let util = telemetry.utilization.clamp(0.0, 1.0);
    let bar_color = if telemetry.utilization > 0.85 {
        Color32::from_rgb(235, 75, 65)
    } else if telemetry.utilization > 0.65 {
        Color32::from_rgb(245, 185, 65)
    } else {
        Color32::from_rgb(70, 195, 130)
    };

    let (bar_rect, bar_resp) = ui.allocate_exact_size(Vec2::new(112.0, 15.0), Sense::hover());
    let painter = ui.painter_at(bar_rect);
    painter.rect_filled(
        bar_rect,
        CornerRadius::same(3),
        Color32::from_rgb(20, 23, 29),
    );
    if util > 0.001 {
        let fill_w = (bar_rect.width() * util).max(2.0);
        let fill_rect = Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_rect.height()));
        painter.rect_filled(
            fill_rect,
            CornerRadius::same(3),
            bar_color.gamma_multiply(0.55),
        );
    }
    painter.rect_stroke(
        bar_rect,
        CornerRadius::same(3),
        Stroke::new(1.0, bar_color.gamma_multiply(0.8)),
        egui::StrokeKind::Inside,
    );
    painter.text(
        bar_rect.center(),
        egui::Align2::CENTER_CENTER,
        format!(
            "{} / {} B/s",
            telemetry.bytes_per_sec, DIN_MIDI_MAX_BYTES_PER_SEC
        ),
        egui::FontId::monospace(9.5),
        Color32::WHITE,
    );
    bar_resp.on_hover_text(format!(
        "DIN MIDI wire bandwidth: {} / {} B/s ({:.1}%, peak {} B/s)",
        telemetry.bytes_per_sec,
        DIN_MIDI_MAX_BYTES_PER_SEC,
        telemetry.utilization * 100.0,
        telemetry.peak_bytes_per_sec
    ));

    let q_color = if telemetry.pending_sysex > 0 {
        Color32::from_rgb(245, 185, 65)
    } else {
        Color32::from_gray(165)
    };
    ui.label(
        RichText::new(format!("Q:{}", telemetry.pending_sysex))
            .monospace()
            .size(10.0)
            .color(q_color),
    )
    .on_hover_text("Pending paced SysEx packets in OutboundQueue");

    let warn_voices = ((u32::from(max_polyphony) * 7) / 8).max(1) as u16;
    let v_color = if telemetry.total_held_voices >= warn_voices {
        Color32::from_rgb(235, 95, 75)
    } else if telemetry.total_held_voices > 0 {
        Color32::from_rgb(130, 215, 170)
    } else {
        Color32::from_gray(165)
    };
    ui.label(
        RichText::new(format!(
            "V:{}/{}",
            telemetry.total_held_voices, max_polyphony
        ))
        .monospace()
        .size(10.0)
        .color(v_color),
    )
    .on_hover_text(format!(
        "Active held MIDI voices ({max_polyphony}-voice polyphony reference)"
    ));
}

fn render_scene_strip<D: SynthDevice>(
    ui: &mut egui::Ui,
    device: &D,
    ctx: &mut HostUiContext<'_, D>,
    out: &mut OutboundQueue,
    toolbar: &mut HostToolbarState,
) {
    ui.add_space(2.0);
    let mut capture_slot: Option<u8> = None;
    let mut recall_slot: Option<u8> = None;
    let mut clear_slot: Option<u8> = None;
    let mut start_rename: Option<(u8, String)> = None;

    Frame::new()
        .fill(Color32::from_rgb(24, 27, 34))
        .stroke(Stroke::new(1.0, Color32::from_rgb(52, 58, 72)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Scenes:")
                        .size(11.0)
                        .strong()
                        .color(Color32::from_gray(200)),
                );
                let shift_held = ui.input(|i| i.modifiers.shift);
                for idx in 0..NUM_SCENE_SLOTS {
                    let slot_u8 = idx as u8;
                    let slot_meta = ctx
                        .persisted
                        .scenes
                        .get(idx)
                        .and_then(|s| s.as_ref())
                        .map(|s| s.name.clone());
                    let is_populated = slot_meta.is_some();
                    let is_active = ctx.persisted.active_scene == Some(slot_u8);

                    let btn_text = match &slot_meta {
                        Some(name) => {
                            let short: String = name.chars().take(8).collect();
                            format!("{}:{short}", idx + 1)
                        }
                        None => format!("{}", idx + 1),
                    };

                    let mut btn = egui::Button::new(
                        RichText::new(btn_text)
                            .size(10.5)
                            .color(if is_active {
                                Color32::WHITE
                            } else if is_populated {
                                Color32::from_rgb(190, 220, 255)
                            } else {
                                Color32::from_gray(120)
                            }),
                    )
                    .selected(is_active);
                    if is_populated && !is_active {
                        btn = btn.fill(Color32::from_rgb(34, 42, 56));
                    }

                    let tip = match &slot_meta {
                        Some(name) => format!(
                            "Scene {} ({name})\nClick=Recall via diff • Shift+Click=Overwrite • Right-click=Menu",
                            idx + 1
                        ),
                        None => format!(
                            "Scene {} (Empty)\nShift+Click or Right-click to capture current state",
                            idx + 1
                        ),
                    };
                    let resp = ui.add(btn).on_hover_text(tip);
                    if resp.clicked() {
                        if shift_held {
                            capture_slot = Some(slot_u8);
                        } else if is_populated {
                            recall_slot = Some(slot_u8);
                        } else {
                            ctx.set_status(format!(
                                "Scene {} is empty (Shift-click or right-click to capture)",
                                idx + 1
                            ));
                        }
                    }
                    egui::Popup::context_menu(&resp)
                        .id(resp.id.with("scene_slot_ctx_menu"))
                        .show(|ui| {
                            if ui.button("Capture Current").clicked() {
                                capture_slot = Some(slot_u8);
                                ui.close();
                            }
                            if ui
                                .add_enabled(is_populated, egui::Button::new("Recall (Diff)"))
                                .clicked()
                            {
                                recall_slot = Some(slot_u8);
                                ui.close();
                            }
                            if ui
                                .add_enabled(is_populated, egui::Button::new("Rename..."))
                                .clicked()
                            {
                                let current_name = slot_meta
                                    .clone()
                                    .unwrap_or_else(|| format!("Scene {}", idx + 1));
                                start_rename = Some((slot_u8, current_name));
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .add_enabled(is_populated, egui::Button::new("Clear Slot"))
                                .clicked()
                            {
                                clear_slot = Some(slot_u8);
                                ui.close();
                            }
                        });
                }

                ui.separator();
                let trig_lbl = if ctx.persisted.scene_trigger.enabled {
                    match ctx.persisted.scene_trigger.trigger_kind {
                        SceneTriggerKind::ProgramChange => "MIDI Trig: PC".to_string(),
                        SceneTriggerKind::ControlChange(cc) => format!("MIDI Trig: CC{cc}"),
                    }
                } else {
                    "MIDI Trig: Off".to_string()
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(trig_lbl).size(10.5))
                            .selected(ctx.persisted.scene_trigger.enabled),
                    )
                    .on_hover_text("Configure incoming MIDI Program Change / CC scene triggering")
                    .clicked()
                {
                    toolbar.show_trigger_popover = !toolbar.show_trigger_popover;
                }
            });
        });

    if let Some(slot) = capture_slot {
        ctx.persisted.capture_scene(slot, None);
        ctx.state_replaced = true;
        ctx.push_action(HostUiAction::CaptureScene(slot));
        ctx.set_status(format!("Captured Scene {}", slot + 1));
    }
    if let Some(slot) = recall_slot {
        let before = out.sysex_len() + out.channel_len();
        if let Some(old_state) = ctx.persisted.recall_scene(device, slot, out) {
            if let Some(session) = ctx.session.as_deref_mut() {
                session.history.push_undo_checkpoint_forced(old_state);
            }
            ctx.state_replaced = true;
            ctx.unlatch_all();
            ctx.push_action(HostUiAction::RecallScene(slot));
            let added = (out.sysex_len() + out.channel_len()).saturating_sub(before);
            ctx.set_status(format!(
                "Recalled Scene {} ({added} diff packet(s))",
                slot + 1
            ));
        }
    }
    if let Some(slot) = clear_slot {
        if ctx.persisted.clear_scene(slot) {
            ctx.state_replaced = true;
            ctx.push_action(HostUiAction::ClearScene(slot));
            ctx.set_status(format!("Cleared Scene {}", slot + 1));
        }
    }
    if let Some(rename_req) = start_rename {
        toolbar.renaming_scene = Some(rename_req);
    }
}

fn render_scene_modals<D: SynthDevice>(
    ui: &mut egui::Ui,
    ctx: &mut HostUiContext<'_, D>,
    toolbar: &mut HostToolbarState,
) {
    if let Some((slot, mut draft)) = toolbar.renaming_scene.take() {
        let mut open = true;
        let mut committed: Option<String> = None;
        let mut canceled = false;

        egui::Window::new(format!("Rename Scene {}", slot + 1))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                ui.label("Scene name:");
                let resp = ui.text_edit_singleline(&mut draft);
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    committed = Some(draft.clone());
                }
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        committed = Some(draft.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        canceled = true;
                    }
                });
            });

        if let Some(new_name) = committed {
            if ctx.persisted.rename_scene(slot, new_name.clone()) {
                ctx.state_replaced = true;
                ctx.push_action(HostUiAction::RenameScene(slot, new_name.clone()));
                ctx.set_status(format!("Renamed Scene {} to \"{new_name}\"", slot + 1));
            }
        } else if open && !canceled {
            toolbar.renaming_scene = Some((slot, draft));
        }
    }

    if toolbar.show_trigger_popover {
        let mut open = true;
        let mut cfg = ctx.persisted.scene_trigger;
        let mut changed = false;

        egui::Window::new("MIDI Scene Trigger")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                if ui
                    .checkbox(&mut cfg.enabled, "Enable MIDI Scene Trigger (Slots 1-16)")
                    .changed()
                {
                    changed = true;
                }

                ui.horizontal(|ui| {
                    ui.label("Channel:");
                    let ch_label = match cfg.channel {
                        None => "Omni".to_string(),
                        Some(ch) => format!("Ch {}", ch + 1),
                    };
                    egui::ComboBox::from_id_salt("scene_trigger_channel")
                        .selected_text(ch_label)
                        .width(90.0)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(cfg.channel.is_none(), "Omni").clicked()
                                && cfg.channel.is_some()
                            {
                                cfg.channel = None;
                                changed = true;
                            }
                            for ch in 0u8..16u8 {
                                if ui
                                    .selectable_label(
                                        cfg.channel == Some(ch),
                                        format!("Ch {}", ch + 1),
                                    )
                                    .clicked()
                                    && cfg.channel != Some(ch)
                                {
                                    cfg.channel = Some(ch);
                                    changed = true;
                                }
                            }
                        });
                });

                ui.horizontal(|ui| {
                    ui.label("Message:");
                    let is_cc = matches!(cfg.trigger_kind, SceneTriggerKind::ControlChange(_));
                    let kind_lbl = if is_cc {
                        "Control Change (val 0-15)"
                    } else {
                        "Program Change (0-15)"
                    };
                    egui::ComboBox::from_id_salt("scene_trigger_kind")
                        .selected_text(kind_lbl)
                        .width(175.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(!is_cc, "Program Change (0-15)")
                                .clicked()
                                && is_cc
                            {
                                cfg.trigger_kind = SceneTriggerKind::ProgramChange;
                                changed = true;
                            }
                            if ui
                                .selectable_label(is_cc, "Control Change (val 0-15)")
                                .clicked()
                                && !is_cc
                            {
                                cfg.trigger_kind = SceneTriggerKind::ControlChange(102);
                                changed = true;
                            }
                        });
                });

                if let SceneTriggerKind::ControlChange(ref mut cc) = cfg.trigger_kind {
                    ui.horizontal(|ui| {
                        ui.label("CC Number:");
                        if ui
                            .add(egui::DragValue::new(cc).range(0..=119).prefix("CC "))
                            .changed()
                        {
                            changed = true;
                        }
                    });
                }
            });

        if changed {
            cfg.sanitize();
            ctx.persisted.scene_trigger = cfg;
            ctx.state_replaced = true;
            ctx.push_action(HostUiAction::SetSceneTrigger(cfg));
            ctx.set_status(if cfg.enabled {
                "Updated MIDI Scene Trigger configuration"
            } else {
                "Disabled MIDI Scene Trigger"
            });
        }
        toolbar.show_trigger_popover = open;
    }
}

fn active_export_bpm<D: SynthDevice>(
    ctx: &HostUiContext<'_, D>,
    toolbar: &HostToolbarState,
) -> f64 {
    if ctx.host_bpm.is_finite() && ctx.host_bpm > 0.0 {
        ctx.host_bpm
    } else {
        toolbar.smf_bpm
    }
}

fn export_setup_mid_now<D: SynthDevice>(
    device: &D,
    ctx: &mut HostUiContext<'_, D>,
    toolbar: &HostToolbarState,
) -> bool {
    let bpm = active_export_bpm(ctx, toolbar);
    let bytes = export_device_setup_smf(
        device,
        &ctx.persisted.device_state,
        toolbar.include_reset_in_mid,
        bpm,
        toolbar.smf_ppqn,
        ctx.persisted.sysex_cooldown_ms,
    );
    ctx.push_action(HostUiAction::ExportSetupMid {
        bpm,
        ppqn: toolbar.smf_ppqn,
    });
    match write_bytes_creating_parents(Path::new(&toolbar.mid_path), &bytes) {
        Ok(()) => {
            ctx.set_status(format!(
                "Exported setup .mid ({} bytes, {:.1} BPM / {} PPQN) to {}",
                bytes.len(),
                bpm,
                toolbar.smf_ppqn,
                toolbar.mid_path
            ));
            true
        }
        Err(e) => {
            ctx.set_status(format!("Export .mid failed: {e}"));
            false
        }
    }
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
        FileModalMode::ImportSyx => "Import SysEx (.syx)",
        FileModalMode::ExportSyx => "Export SysEx (.syx)",
        FileModalMode::ImportMid => "Import Setup MIDI (.mid)",
        FileModalMode::ExportMid => "Export Setup MIDI (.mid)",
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
                    ui.label(format!("Saved patches ({}):", toolbar.patches_dir.display()));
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
                    if ui.button("Load Patch").clicked() {
                        match load_patch_json::<D>(Path::new(&toolbar.patch_path)) {
                            Ok(mut loaded) => {
                                loaded.sanitize_for_device(device);
                                let auto_sync = loaded.auto_sync_on_load;
                                if let Some(session) = ctx.session.as_deref_mut() {
                                    session
                                        .history
                                        .push_undo_checkpoint_forced(ctx.persisted.device_state.clone());
                                }
                                *ctx.persisted = loaded;
                                ctx.learn.replace_table(ctx.persisted.midi_learn.clone());
                                ctx.state_replaced = true;
                                ctx.clear_queue_requested = true;
                                ctx.unlatch_all();
                                out.clear();
                                out.set_cooldown_ms(ctx.persisted.sysex_cooldown_ms);
                                if auto_sync {
                                    device.reset_messages(&ctx.persisted.device_state, out);
                                    device.sync_hardware(&ctx.persisted.device_state, out);
                                    ctx.set_status(format!(
                                        "Loaded {} and queued hardware sync",
                                        toolbar.patch_path
                                    ));
                                } else {
                                    ctx.set_status(format!(
                                        "Loaded {} (Auto-Sync on Load disabled)",
                                        toolbar.patch_path
                                    ));
                                }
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
            FileModalMode::ImportSyx => {
                ui.label("SysEx (.syx) file path:");
                ui.text_edit_singleline(&mut toolbar.import_syx_path);
                ui.checkbox(
                    &mut toolbar.send_imported_syx_to_hw,
                    "Sync imported patch to hardware",
                );
                if !toolbar.discovered_syx.is_empty() {
                    ui.separator();
                    ui.label(format!("Discovered .syx files ({}):", toolbar.patches_dir.display()));
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            for p in &toolbar.discovered_syx {
                                let label = p.display().to_string();
                                if ui
                                    .selectable_label(toolbar.import_syx_path == label, &label)
                                    .clicked()
                                {
                                    toolbar.import_syx_path = label;
                                }
                            }
                        });
                }
                ui.horizontal(|ui| {
                    if ui.button("Import").clicked() {
                        match fs::read(&toolbar.import_syx_path) {
                            Ok(raw) => {
                                let frames = split_syx_frames(&raw);
                                let mut candidate = ctx.persisted.device_state.clone();
                                let mut any_changed = false;
                                for frame in &frames {
                                    if device
                                        .ingest_hardware_midi(&mut candidate, 0, frame)
                                        .is_state_changed()
                                    {
                                        any_changed = true;
                                    }
                                }
                                if any_changed {
                                    device.sanitize_state(&mut candidate);
                                    if let Some(session) = ctx.session.as_deref_mut() {
                                        session.history.push_undo_checkpoint_forced(
                                            ctx.persisted.device_state.clone(),
                                        );
                                    }
                                    ctx.persisted.device_state = candidate;
                                    ctx.persisted.active_scene = None;
                                    ctx.state_replaced = true;
                                    ctx.unlatch_all();
                                    ctx.push_action(HostUiAction::ImportSyx);
                                    if toolbar.send_imported_syx_to_hw {
                                        device.sync_hardware(&ctx.persisted.device_state, out);
                                    }
                                    ctx.set_status(format!(
                                        "Imported {} SysEx frame(s) from {}",
                                        frames.len(),
                                        toolbar.import_syx_path
                                    ));
                                    close_now = true;
                                } else {
                                    ctx.set_status(format!(
                                        "No recognized {} SysEx patch found in {} ({} frame(s))",
                                        device.name(),
                                        toolbar.import_syx_path,
                                        frames.len()
                                    ));
                                }
                            }
                            Err(e) => ctx.set_status(format!("Import .syx failed: {e}")),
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
            FileModalMode::ImportMid => {
                ui.label("Standard MIDI File (.mid) path:");
                ui.text_edit_singleline(&mut toolbar.import_mid_path);
                ui.checkbox(
                    &mut toolbar.stop_mid_at_first_note_on,
                    "Stop at first Note On (header setup only)",
                );
                let target_label = match toolbar.import_mid_scene_target {
                    None => "Live Device State".to_string(),
                    Some(s) => format!("Scene {}", s + 1),
                };
                ui.horizontal(|ui| {
                    ui.label("Target:");
                    egui::ComboBox::from_id_salt("import_mid_target")
                        .selected_text(target_label)
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut toolbar.import_mid_scene_target,
                                None,
                                "Live Device State",
                            );
                            for s in 0u8..(NUM_SCENE_SLOTS as u8) {
                                ui.selectable_value(
                                    &mut toolbar.import_mid_scene_target,
                                    Some(s),
                                    format!("Scene {}", s + 1),
                                );
                            }
                        });
                });
                if toolbar.import_mid_scene_target.is_none() {
                    ui.checkbox(
                        &mut toolbar.send_imported_mid_to_hw,
                        "Sync imported setup to hardware",
                    );
                }
                if !toolbar.discovered_mid.is_empty() {
                    ui.separator();
                    ui.label(format!(
                        "Discovered .mid files ({}):",
                        toolbar.patches_dir.display()
                    ));
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .show(ui, |ui| {
                            for p in &toolbar.discovered_mid {
                                let label = p.display().to_string();
                                if ui
                                    .selectable_label(toolbar.import_mid_path == label, &label)
                                    .clicked()
                                {
                                    toolbar.import_mid_path = label;
                                }
                            }
                        });
                }
                ui.horizontal(|ui| {
                    if ui.button("Import").clicked() {
                        match fs::read(&toolbar.import_mid_path) {
                            Ok(raw) => {
                                let mut candidate = ctx.persisted.device_state.clone();
                                match import_smf_setup(
                                    &raw,
                                    device,
                                    &mut candidate,
                                    toolbar.stop_mid_at_first_note_on,
                                ) {
                                    Ok(report) => {
                                        if report.sysex_applied == 0
                                            && report.channel_events_applied == 0
                                        {
                                            ctx.set_status(format!(
                                                "Scanned {} event(s) up to tick {}; no {} setup changes found",
                                                report.events_processed,
                                                report.stopped_at_tick,
                                                device.name()
                                            ));
                                        } else if let Some(slot) = toolbar.import_mid_scene_target
                                        {
                                            if ctx.persisted.scenes.len() < NUM_SCENE_SLOTS {
                                                ctx.persisted
                                                    .scenes
                                                    .resize_with(NUM_SCENE_SLOTS, || None);
                                            }
                                            let scene_name = Path::new(&toolbar.import_mid_path)
                                                .file_stem()
                                                .and_then(|s| s.to_str())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or("MID Setup")
                                                .to_string();
                                            ctx.persisted.scenes[usize::from(slot)] =
                                                Some(SceneSlot {
                                                    name: scene_name,
                                                    state: candidate,
                                                });
                                            ctx.push_action(HostUiAction::ImportMid);
                                            ctx.set_status(format!(
                                                "Imported .mid into Scene {}: {} SysEx, {} CC/PC (stop tick {})",
                                                slot + 1,
                                                report.sysex_applied,
                                                report.channel_events_applied,
                                                report.stopped_at_tick
                                            ));
                                            close_now = true;
                                        } else {
                                            if let Some(session) = ctx.session.as_deref_mut() {
                                                session.history.push_undo_checkpoint_forced(
                                                    ctx.persisted.device_state.clone(),
                                                );
                                            }
                                            ctx.persisted.device_state = candidate;
                                            ctx.persisted.active_scene = None;
                                            ctx.state_replaced = true;
                                            ctx.unlatch_all();
                                            ctx.push_action(HostUiAction::ImportMid);
                                            if toolbar.send_imported_mid_to_hw {
                                                device.sync_hardware(
                                                    &ctx.persisted.device_state,
                                                    out,
                                                );
                                            }
                                            ctx.set_status(format!(
                                                "Imported .mid setup: {} events ({} SysEx, {} CC/PC, stop tick {})",
                                                report.events_processed,
                                                report.sysex_applied,
                                                report.channel_events_applied,
                                                report.stopped_at_tick
                                            ));
                                            close_now = true;
                                        }
                                    }
                                    Err(e) => {
                                        ctx.set_status(format!("Import .mid failed: {e}"));
                                    }
                                }
                            }
                            Err(e) => ctx.set_status(format!("Import .mid failed: {e}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        close_now = true;
                    }
                });
            }
            FileModalMode::ExportMid => {
                ui.label("Standard MIDI File (.mid) output path:");
                ui.text_edit_singleline(&mut toolbar.mid_path);
                let active_bpm = active_export_bpm(ctx, toolbar);
                ui.horizontal(|ui| {
                    ui.label(format!("Tempo: {active_bpm:.1} BPM"));
                    ui.separator();
                    ui.label("PPQN:");
                    ui.add(
                        egui::DragValue::new(&mut toolbar.smf_ppqn)
                            .range(24..=1920)
                            .speed(1.0),
                    );
                });
                ui.checkbox(
                    &mut toolbar.include_reset_in_mid,
                    "Prepend hardware reset SysEx",
                );
                ui.horizontal(|ui| {
                    if ui.button("Export").clicked() && export_setup_mid_now(device, ctx, toolbar) {
                        close_now = true;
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct DummyState;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    enum DummyParam {
        AmpType,
    }

    struct DummyDevice;

    impl SynthDevice for DummyDevice {
        type State = DummyState;
        type ParamId = DummyParam;
        type EditCmd = ();

        fn name(&self) -> &'static str {
            "Dummy"
        }
        fn clap_id(&self) -> &'static str {
            "com.soundeasel.dummy"
        }
        fn vendor(&self) -> &'static str {
            "SoundEasel"
        }
        fn apply_edit(
            &self,
            _state: &mut Self::State,
            _cmd: Self::EditCmd,
            _out: &mut OutboundQueue,
        ) {
        }
        fn get_param_norm(&self, _state: &Self::State, _id: &Self::ParamId) -> Option<f32> {
            Some(0.0)
        }
        fn set_param_norm(
            &self,
            _state: &mut Self::State,
            _id: &Self::ParamId,
            _norm: f32,
            _out: &mut OutboundQueue,
        ) {
        }
        fn context_bank(&self, _state: &Self::State, _tab_id: u8) -> [Option<Self::ParamId>; 8] {
            [None; 8]
        }
        fn reset_messages(&self, _state: &Self::State, _out: &mut OutboundQueue) {}
        fn sync_diff(&self, _state: &Self::State, _out: &mut OutboundQueue) {}
    }

    #[test]
    fn learnable_combo_left_click_opens_dropdown_and_right_click_opens_context_menu() {
        let device = DummyDevice;
        let mut persisted = HostPersistedState::for_device(&device, DummyState);
        let mut learn = MidiLearnEngine::default();
        let mut status = String::new();
        let mut value = 0u8;
        let options: &[(u8, &str)] = &[
            (0, "Small"),
            (1, "Built-In"),
            (2, "2-Stack"),
            (3, "3-Stack"),
        ];

        let egui_ctx = egui::Context::default();
        let vp = Vec2::new(400.0, 300.0);
        let mut combo_rect = Rect::NOTHING;

        let run_step = |events: Vec<egui::Event>,
                        time: f64,
                        value: &mut u8,
                        persisted: &mut HostPersistedState<DummyDevice>,
                        learn: &mut MidiLearnEngine<DummyParam>,
                        status: &mut String,
                        combo_rect: &mut Rect| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(time),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(persisted, learn, 0, status);
                    let r = ui
                        .scope(|ui| {
                            hctx.learnable_combo(
                                ui,
                                &device,
                                "test_amp_type",
                                DummyParam::AmpType,
                                value,
                                options,
                                0,
                                100.0,
                            );
                        })
                        .response
                        .rect;
                    *combo_rect = r;
                });
            });
            out.textures_delta.clear();
        };

        // Initial layout pass
        run_step(
            vec![],
            0.0,
            &mut value,
            &mut persisted,
            &mut learn,
            &mut status,
            &mut combo_rect,
        );
        assert!(!egui::Popup::is_any_open(&egui_ctx));

        let click_pos = combo_rect.center();
        // Left-click the ComboBox -> dropdown must open and stay open!
        run_step(
            vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.05,
            &mut value,
            &mut persisted,
            &mut learn,
            &mut status,
            &mut combo_rect,
        );
        run_step(
            vec![egui::Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.08,
            &mut value,
            &mut persisted,
            &mut learn,
            &mut status,
            &mut combo_rect,
        );
        assert!(
            egui::Popup::is_any_open(&egui_ctx),
            "left-clicking learnable_combo must open its dropdown popup"
        );

        // Right-click the ComboBox -> MIDI Learn context menu should open independently
        run_step(
            vec![
                egui::Event::PointerMoved(click_pos),
                egui::Event::PointerButton {
                    pos: click_pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            0.15,
            &mut value,
            &mut persisted,
            &mut learn,
            &mut status,
            &mut combo_rect,
        );
        run_step(
            vec![egui::Event::PointerButton {
                pos: click_pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            0.18,
            &mut value,
            &mut persisted,
            &mut learn,
            &mut status,
            &mut combo_rect,
        );
        assert!(
            egui::Popup::is_any_open(&egui_ctx),
            "right-clicking learnable_combo should open MIDI Learn context menu"
        );
    }

    #[test]
    fn toolbar_defaults_and_one_click_setup_mid_export() {
        let device = DummyDevice;
        let mut persisted = HostPersistedState::for_device(&device, DummyState);
        let mut learn = MidiLearnEngine::default();
        let mut status = String::new();
        let mut toolbar = HostToolbarState::for_device_slug("sc88pro_test");
        assert!((toolbar.smf_bpm - 120.0).abs() < f64::EPSILON);
        assert_eq!(toolbar.smf_ppqn, 480);
        assert!(toolbar.mid_path.ends_with("sc88pro_test_setup.mid"));

        let tmp_path = std::env::temp_dir().join("soundeasel_test_setup_export.mid");
        let _ = fs::remove_file(&tmp_path);
        toolbar.mid_path = tmp_path.display().to_string();

        let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
        assert!(export_setup_mid_now(&device, &mut hctx, &toolbar));
        assert_eq!(
            hctx.pending_actions,
            vec![HostUiAction::ExportSetupMid {
                bpm: 120.0,
                ppqn: 480,
            }]
        );
        let written = fs::read(&tmp_path).expect("setup .mid file must exist");
        assert!(
            written.starts_with(b"MThd"),
            "exported file must be a valid SMF"
        );
        let _ = fs::remove_file(&tmp_path);

        // Verify toolbar + expanded Scene strip + MIDI Trigger popover + session state render cleanly
        let egui_ctx = egui::Context::default();
        let mut queue = OutboundQueue::default();
        let mut session = HostSessionState::new();
        persisted.capture_scene(0, Some("Lead".to_string()));
        toolbar.scenes_expanded = true;
        toolbar.show_trigger_popover = true;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 400.0))),
            ..Default::default()
        };
        let mut out = egui_ctx.run_ui(input, |ui| {
            egui::Panel::top("test_toolbar").show(ui, |ui| {
                let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status)
                    .with_session(&mut session);
                render_host_toolbar(ui, &device, &mut hctx, &mut queue, &mut toolbar, |_| {});
            });
            egui::CentralPanel::default().show(ui, |ui| {
                let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status)
                    .with_session(&mut session);
                let mut v = 64u8;
                hctx.learnable_slider::<fn(u8) -> String>(
                    ui,
                    &device,
                    DummyParam::AmpType,
                    &mut v,
                    0..=127,
                    0,
                    None,
                );
                let mut on = true;
                hctx.learnable_toggle(ui, &device, DummyParam::AmpType, &mut on, "EFX", false);
            });
        });
        out.textures_delta.clear();
    }

    #[test]
    fn learnable_widgets_modulator_drawer_and_viz_helpers_render_cleanly() {
        let device = DummyDevice;
        let mut persisted = HostPersistedState::for_device(&device, DummyState);
        persisted.modulators[0].enabled = true;
        persisted.modulators[1].enabled = true;
        persisted.modulators[1].mode = midi_host_core::ModLaneConfig::default_step_seq();
        let mut learn = MidiLearnEngine::default();
        let mut status = String::new();
        let mut toolbar = HostToolbarState::for_device_slug("viz_test");
        toolbar.modulators_expanded = true;

        let egui_ctx = egui::Context::default();
        let mut queue = OutboundQueue::default();

        for (lane_idx, lane_mode) in [
            (
                0usize,
                midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::Sine),
            ),
            (1usize, midi_host_core::ModLaneConfig::default_step_seq()),
        ] {
            toolbar.selected_mod_lane = lane_idx;
            persisted.modulators[lane_idx].mode = lane_mode;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 620.0))),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::Panel::top("mod_toolbar").show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    render_host_toolbar(ui, &device, &mut hctx, &mut queue, &mut toolbar, |_| {});
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    let mut v = 42u8;
                    hctx.learnable_knob(
                        ui,
                        &device,
                        DummyParam::AmpType,
                        "Cutoff",
                        &mut v,
                        0..=127,
                        64,
                        false,
                        viz::COLOR_PRIMARY_BLUE,
                        40.0,
                        "42",
                        None,
                    );
                    hctx.learnable_vslider(
                        ui,
                        &device,
                        DummyParam::AmpType,
                        "Level",
                        &mut v,
                        0..=127,
                        64,
                        false,
                        viz::COLOR_PRIMARY_BLUE,
                        80.0,
                        "42",
                    );
                    hctx.learnable_drag(ui, &device, DummyParam::AmpType, &mut v, 0..=127, 64, 0.5);
                    let mut tog = true;
                    hctx.learnable_toggle_button(
                        ui,
                        &device,
                        DummyParam::AmpType,
                        &mut tog,
                        "EQ",
                        false,
                    );

                    let mut seg = 0u8;
                    let _ = viz::segmented_toggle(ui, &mut seg, &[(0, "A"), (1, "B")]);
                    let (_, painter) =
                        ui.allocate_painter(Vec2::new(120.0, 32.0), egui::Sense::hover());
                    let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(60.0, 20.0));
                    viz::paint_bipolar_bar(
                        &painter,
                        r,
                        0.5,
                        false,
                        viz::COLOR_PRIMARY_BLUE,
                        viz::COLOR_SECONDARY_AMBER,
                        0.7,
                        true,
                    );
                    viz::paint_diverging_heatmap_cell(
                        &painter,
                        r.translate(Vec2::new(62.0, 0.0)),
                        -0.4,
                        viz::COLOR_PRIMARY_BLUE,
                        viz::COLOR_SECONDARY_AMBER,
                        "-25",
                        true,
                        egui::Stroke::new(1.0, Color32::GRAY),
                    );
                });
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn host_ui_context_ab_live_note_forced_undo_and_gestures() {
        let device = DummyDevice;
        let mut persisted = HostPersistedState::for_device(&device, DummyState);
        let mut learn = MidiLearnEngine::default();
        let mut session: HostSessionState<DummyState> = HostSessionState::new();
        let mut status = String::new();

        session.ab.slot_b = Some(DummyState);
        let live = LiveNoteTelemetry {
            note: 60,
            velocity: 100,
            channel: 0,
            gate_open: true,
            note_on_seq: 1,
            note_on_instant: std::time::Instant::now(),
            note_off_instant: None,
        };

        let mut ctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status)
            .with_session(&mut session)
            .with_live_note_event(Some(live));
        assert!(ctx.ab_other_state().is_some());
        assert_eq!(ctx.last_note_event.unwrap().note, 60);

        ctx.begin_undo_gesture();
        ctx.push_cmd_forced_undo(());
        assert!(ctx.force_undo_checkpoint);
        assert_eq!(ctx.pending_cmds.len(), 1);
        ctx.end_undo_gesture();
        assert!(session.history.can_undo());
    }
}
