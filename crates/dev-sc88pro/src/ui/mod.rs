//! Roland SC-88Pro `egui` editor UI implementing [`midi_host_ui::SynthUi`].
//!
//! Pure `egui` (no MIDI I/O or host dependencies) so the exact same UI compiles
//! for both standalone (`eframe`) and CLAP (`nice-plug-egui`) targets.

mod browser;
mod drum_editor;
mod efx;
mod viz_ui;

use std::path::PathBuf;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Vec2};
use midi_host_core::{subdivision_ms, NoteSubdivision};
use midi_host_ui::{default_patches_dir, HostUiContext, SynthUi};

use crate::data::{catalog, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId, Sc88ProPullScope};
use crate::sc88pro_viz::global_delay_ratio_multiplier;
use crate::state::{ModDest, ModSource, PartModMatrix, RhythmMode, Sc88ProState};
use crate::tags::ToneTagStore;

pub use crate::sc88pro_viz::{global_delay_center_ms, nearest_global_delay_center_byte};
pub use efx::format_efx_value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Sc88ProTab {
    #[default]
    Mixer = 0,
    Browser = 1,
    PartSynth = 2,
    Efx = 3,
    GlobalRevCho = 4,
    GlobalDelayEq = 5,
    DrumEditor = 6,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PartSynthSubTab {
    #[default]
    TonePitch,
    ModMatrix,
}

/// Pure-`egui` editor UI state for the Roland SC-88Pro.
#[derive(Clone, Debug)]
pub struct Sc88ProUi {
    pub(crate) active_tab: Sc88ProTab,
    pub(crate) part_synth_subtab: PartSynthSubTab,
    // Tone & Drum Browser state (3-pane family -> program -> variation browser)
    pub(crate) browser_query: String,
    pub(crate) filter_sc88pro: bool,
    pub(crate) filter_sc88: bool,
    pub(crate) filter_sc55: bool,
    pub(crate) filter_favorites_only: bool,
    pub(crate) filter_tag: Option<String>,
    pub(crate) new_tag_input: String,
    pub(crate) tags_path: PathBuf,
    pub(crate) tone_tags: ToneTagStore,
    pub(crate) selected_family: String,
    pub(crate) selected_program: u8,
    pub(crate) cm64_bank_filter: Option<u8>,
    // Drum Editor filters
    pub(crate) drum_search: String,
    pub(crate) drum_show_all_128: bool,
    pub(crate) drum_modified_only: bool,
    // EFX live search filter (family always derives from active state.efx so UI never desyncs)
    pub(crate) efx_search: String,
    // Per-algorithm draggable pedalboard panel positions & measured sizes
    pub(crate) efx_board: efx::EfxPanelBoard,
    // Visualization workspace toggles
    pub(crate) show_signal_flow: bool,
    pub(crate) hovered_flow_part: Option<u8>,
    pub(crate) show_mix_stage: bool,
    pub(crate) mix_stage_y: viz_ui::MixStageYAxis,
    pub(crate) last_archive_slug: String,
}

impl Default for Sc88ProUi {
    fn default() -> Self {
        Self::with_tags_path(ToneTagStore::default_config_path())
    }
}

impl Sc88ProUi {
    /// Creates an [`Sc88ProUi`] configured with an explicit favorites/tags sidecar path.
    pub fn with_tags_path(tags_path: PathBuf) -> Self {
        let tone_tags = ToneTagStore::load_from_path(&tags_path);
        Self {
            active_tab: Sc88ProTab::Mixer,
            part_synth_subtab: PartSynthSubTab::TonePitch,
            browser_query: String::new(),
            filter_sc88pro: true,
            filter_sc88: true,
            filter_sc55: true,
            filter_favorites_only: false,
            filter_tag: None,
            new_tag_input: String::new(),
            tags_path,
            tone_tags,
            selected_family: "Piano".to_string(),
            selected_program: 0,
            cm64_bank_filter: None,
            drum_search: String::new(),
            drum_show_all_128: false,
            drum_modified_only: false,
            efx_search: String::new(),
            efx_board: efx::EfxPanelBoard::default(),
            show_signal_flow: true,
            hovered_flow_part: None,
            show_mix_stage: true,
            mix_stage_y: viz_ui::MixStageYAxis::Reverb,
            last_archive_slug: "all".to_string(),
        }
    }
}

impl SynthUi<Sc88Pro> for Sc88ProUi {
    fn active_tab_id(&self) -> u8 {
        self.active_tab as u8
    }

    fn ui(&mut self, ui: &mut egui::Ui, device: &Sc88Pro, ctx: &mut HostUiContext<'_, Sc88Pro>) {
        self.render_header(ui, ctx);
        ctx.active_tab_id = self.active_tab as u8;
        ui.separator();

        if self.show_signal_flow && ui.available_height() >= 360.0 {
            let state_snapshot = ctx.device_state().clone();
            let mut switch_tab = None;
            viz_ui::render_signal_flow_strip(
                ui,
                &state_snapshot,
                &mut self.hovered_flow_part,
                ctx,
                &mut switch_tab,
            );
            if let Some(next_tab) = switch_tab {
                if self.active_tab != next_tab {
                    self.active_tab = next_tab;
                    ctx.active_tab_id = next_tab as u8;
                    ctx.unlatch_context_bank();
                }
            }
            ui.add_space(2.0);
        }

        match self.active_tab {
            Sc88ProTab::Mixer => self.render_mixer_tab(ui, device, ctx),
            Sc88ProTab::Browser => self.render_browser_tab(ui, ctx),
            Sc88ProTab::PartSynth => self.render_part_synth_tab(ui, device, ctx),
            Sc88ProTab::Efx => self.render_efx_tab(ui, device, ctx),
            Sc88ProTab::GlobalRevCho => self.render_global_rev_cho_tab(ui, device, ctx),
            Sc88ProTab::GlobalDelayEq => self.render_global_delay_eq_tab(ui, device, ctx),
            Sc88ProTab::DrumEditor => self.render_drum_editor_tab(ui, device, ctx),
        }
    }
}

impl Sc88ProUi {
    /// Focuses the 3-pane browser on the active part's current instrument family & program.
    pub(crate) fn focus_browser_on_part(&mut self, state: &Sc88ProState, part_idx: u8) {
        let p = &state.parts[usize::from(part_idx.min(15))];
        if !p.effective_rhythm_mode().is_drum() {
            if let Some(tone) = catalog().find_tone(p.map, p.bank_msb, p.program) {
                self.selected_family = tone.instrument_category.clone();
                self.selected_program = tone.program;
            } else {
                self.selected_program = p.program;
            }
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, Sc88Pro>) {
        let state = ctx.device_state().clone();
        let active_part = state.selected_part.min(15);
        let active_tone_label = current_part_voice_label(&state, active_part);
        let current_dev_id = state.device_id;

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(5.0, 3.0);
            for (tab, label) in [
                (Sc88ProTab::Mixer, "Mixer"),
                (Sc88ProTab::Browser, "Browser"),
                (Sc88ProTab::PartSynth, "Part Synth"),
                (Sc88ProTab::DrumEditor, "Drum Editor"),
                (Sc88ProTab::Efx, "EFX"),
                (Sc88ProTab::GlobalRevCho, "Rev & Cho"),
                (Sc88ProTab::GlobalDelayEq, "Delay & EQ"),
            ] {
                let is_active = self.active_tab == tab;
                let text = if is_active {
                    RichText::new(label).strong().color(Color32::WHITE)
                } else {
                    RichText::new(label).color(Color32::from_gray(195))
                };
                if ui.selectable_label(is_active, text).clicked() && !is_active {
                    self.active_tab = tab;
                    if tab == Sc88ProTab::Browser {
                        self.focus_browser_on_part(&state, active_part);
                    } else if tab == Sc88ProTab::DrumEditor {
                        if let Some(m) = state.parts[usize::from(active_part)]
                            .effective_rhythm_mode()
                            .drum_map_index()
                        {
                            ctx.push_cmd(Sc88ProCmd::SelectDrumNote {
                                map: m,
                                note: state.selected_drum_note & 0x7F,
                            });
                        }
                    }
                    ctx.unlatch_context_bank();
                }
            }

            ui.separator();

            Frame::new()
                .fill(Color32::from_rgb(26, 30, 38))
                .stroke(Stroke::new(1.0, Color32::from_rgb(56, 68, 86)))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "P{:02}: {active_tone_label}",
                            active_part + 1
                        ))
                        .strong()
                        .size(11.0)
                        .color(Color32::from_rgb(170, 215, 255)),
                    );
                });

            ui.separator();

            ui.label(RichText::new("Dev ID:").weak());
            let mut new_dev_id: Option<u8> = None;
            egui::ComboBox::from_id_salt("sc88pro_device_id")
                .selected_text(format!("{} (0x{:02X})", current_dev_id + 1, current_dev_id))
                .width(84.0)
                .show_ui(ui, |ui| {
                    for id in 0u8..=0x1Fu8 {
                        let label = format!("{} (0x{id:02X})", id + 1);
                        if ui.selectable_label(current_dev_id == id, label).clicked() {
                            new_dev_id = Some(id);
                        }
                    }
                });

            if let Some(id) = new_dev_id {
                if id != current_dev_id {
                    ctx.push_cmd(Sc88ProCmd::SetDeviceId { device_id: id });
                    ctx.set_status(format!("Roland Device ID set to {} (0x{id:02X})", id + 1));
                }
            }

            ui.separator();
            if ui
                .add(egui::Button::new("Flow").selected(self.show_signal_flow))
                .on_hover_text("Toggle live multitimbral signal-flow & EFX topology diagram")
                .clicked()
            {
                self.show_signal_flow = !self.show_signal_flow;
            }

            ui.separator();
            let pull_tip = "Requires SC-88Pro MIDI OUT cable and MIDI OUT/THRU set to OUT (power cycle required; disables MIDI THRU).";
            let menu_resp = ui.menu_button("Pull / Backup", |ui| {
                ui.label(RichText::new("Live State Pull (RQ1)").size(10.5).weak());
                for scope in [
                    Sc88ProPullScope::ActiveSession,
                    Sc88ProPullScope::SystemAndEfx,
                    Sc88ProPullScope::ActivePartParams,
                    Sc88ProPullScope::PartGroupA,
                ] {
                    if ui.button(scope.label()).clicked() {
                        self.last_archive_slug = scope.slug().to_string();
                        ctx.push_cmd(Sc88ProCmd::RequestBulkScope(scope));
                        ctx.set_status(format!("Requested {} from SC-88Pro...", scope.label()));
                        ui.close();
                    }
                }
                ui.separator();
                ui.label(RichText::new("Raw Bulk Dump Archive (.syx)").size(10.5).weak());
                for (label, scope) in [
                    ("Archive Active Session (GS 2, .syx)", Sc88ProPullScope::ActiveSession),
                    ("Archive User Instruments (.syx)", Sc88ProPullScope::UserInstruments),
                    ("Archive User Drum Sets (.syx)", Sc88ProPullScope::UserDrumSets),
                    ("Archive User Effects (.syx)", Sc88ProPullScope::UserEffects),
                    ("Archive User Patches (.syx)", Sc88ProPullScope::UserPatches),
                    ("Archive ALL (~25s, .syx)", Sc88ProPullScope::All),
                ] {
                    if ui.button(label).clicked() {
                        self.last_archive_slug = scope.slug().to_string();
                        ctx.push_cmd(Sc88ProCmd::StartRawSyxArchive(scope));
                        ctx.set_status(format!("Archiving {} (.syx) — awaiting DT1 frames...", scope.label()));
                        ui.close();
                    }
                }
                ui.separator();
                let mut omni = state.omni_device_rx;
                if ui
                    .checkbox(&mut omni, "Omni Device ID RX")
                    .on_hover_text("Accept incoming DT1 SysEx from any Roland Device ID")
                    .changed()
                {
                    ctx.push_cmd(Sc88ProCmd::SetOmniDeviceRx(omni));
                }
                let mut mode2 = state.double_module_mode;
                if ui
                    .checkbox(&mut mode2, "Double Module Mode (Mode 2)")
                    .on_hover_text("System Mode Set (00 00 7F): bypasses Global Delay and 2-Band EQ")
                    .changed()
                {
                    ctx.push_cmd(Sc88ProCmd::SetDoubleModuleMode(mode2));
                }
            });
            menu_resp.response.on_hover_text(pull_tip);

            let cap = state.syx_capture.snapshot();
            if cap.armed || cap.packet_count > 0 {
                let kb = (cap.byte_count as f32) / 1024.0;
                if cap.is_streaming {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                    let prog = match cap.expected_packets {
                        Some(exp) => format!("RX {}/{exp} pkts • {kb:.1} KB", cap.packet_count),
                        None => format!("RX {} pkts • {kb:.1} KB", cap.packet_count),
                    };
                    Frame::new()
                        .fill(Color32::from_rgb(56, 40, 14))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(255, 169, 14)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(prog)
                                    .monospace()
                                    .size(10.5)
                                    .color(Color32::from_rgb(255, 220, 145)),
                            );
                        });
                } else if cap.is_complete {
                    Frame::new()
                        .fill(Color32::from_rgb(20, 48, 34))
                        .stroke(Stroke::new(1.0, Color32::from_rgb(80, 210, 140)))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{} pkts • {kb:.1} KB", cap.packet_count))
                                        .monospace()
                                        .size(10.5)
                                        .color(Color32::from_rgb(160, 245, 195)),
                                );
                                if ui.small_button("Save Archive .syx").clicked() {
                                    let dir = default_patches_dir();
                                    let ts = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .map(|d| d.as_secs())
                                        .unwrap_or(0);
                                    let filename = format!(
                                        "sc88pro_{}_{ts}.syx",
                                        self.last_archive_slug
                                    );
                                    let path = dir.join(filename);
                                    let bytes = state.syx_capture.bytes();
                                    let res = std::fs::create_dir_all(&dir)
                                        .and_then(|_| std::fs::write(&path, &bytes));
                                    match res {
                                        Ok(()) => {
                                            ctx.set_status(format!(
                                                "Saved {} ({} bytes) to {}",
                                                cap.scope_label,
                                                bytes.len(),
                                                path.display()
                                            ));
                                        }
                                        Err(e) => {
                                            ctx.set_status(format!(
                                                "Failed to save archive: {e}"
                                            ));
                                        }
                                    }
                                }
                                if ui.small_button("X").on_hover_text("Dismiss capture").clicked() {
                                    state.syx_capture.clear();
                                }
                            });
                        });
                } else if cap.packet_count == 0
                    && ui
                        .small_button("RX Idle (Clear)")
                        .on_hover_text("No DT1 packets received yet — check MIDI OUT cable & OUT/THRU switch")
                        .clicked()
                {
                    state.syx_capture.clear();
                }
            }
        });
    }

    fn render_mixer_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let any_solo = state.parts.iter().any(|p| p.soloed);
        let viewport_w = (ui.available_width() - 14.0).max(240.0);

        egui::ScrollArea::both()
            .id_salt("mixer_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(egui::Button::new("2D Mix Stage").selected(self.show_mix_stage))
                        .on_hover_text("Toggle interactive Pan × Wet Send stereo mix stage")
                        .clicked()
                    {
                        self.show_mix_stage = !self.show_mix_stage;
                    }
                    if self.show_mix_stage {
                        ui.label(RichText::new("Y-Axis:").size(11.0).weak());
                        for axis in [
                            viz_ui::MixStageYAxis::Reverb,
                            viz_ui::MixStageYAxis::Chorus,
                            viz_ui::MixStageYAxis::Delay,
                            viz_ui::MixStageYAxis::MaxWet,
                        ] {
                            if ui
                                .selectable_label(self.mix_stage_y == axis, axis.label())
                                .clicked()
                            {
                                self.mix_stage_y = axis;
                            }
                        }
                    }
                });

                if self.show_mix_stage {
                    ui.add_space(4.0);
                    viz_ui::render_mix_stage(
                        ui,
                        device,
                        &state,
                        self.mix_stage_y,
                        viewport_w,
                        ctx,
                    );
                    ui.add_space(6.0);
                }

                egui::Grid::new("sc88pro_mixer_grid")
                    .striped(true)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        for h in [
                            "Part", "Ch", "Mode", "Tone / Drum Set", "Level", "Pan", "Rnd", "Rev",
                            "Cho", "Dly", "EQ", "EFX", "M", "S",
                        ] {
                            ui.label(RichText::new(h).strong().size(11.5).color(Color32::from_gray(205)));
                        }
                        ui.end_row();

                        for part_idx in 0u8..16u8 {
                            let p = &state.parts[usize::from(part_idx)];
                            let is_selected = state.selected_part == part_idx;
                            let is_silenced = p.muted || (any_solo && !p.soloed);
                            let rmode = p.effective_rhythm_mode();

                            let part_lbl = if rmode.is_drum() {
                                format!("P{:02}*", part_idx + 1)
                            } else {
                                format!("P{:02}", part_idx + 1)
                            };
                            let part_btn = if is_selected {
                                RichText::new(part_lbl).monospace().strong().color(Color32::WHITE)
                            } else {
                                RichText::new(part_lbl).monospace()
                            };
                            let led_intensity = if p.midi_channel < 16 {
                                ctx.telemetry.channel_led[usize::from(p.midi_channel)]
                            } else {
                                0.0
                            };
                            ui.horizontal(|ui| {
                                render_activity_led(ui, led_intensity, is_silenced);
                                if ui
                                    .add(
                                        egui::Button::new(part_btn)
                                            .min_size(Vec2::new(40.0, 22.0))
                                            .selected(is_selected),
                                    )
                                    .on_hover_text("Select active part")
                                    .clicked()
                                    && state.selected_part != part_idx
                                {
                                    ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                                    ctx.unlatch_context_bank();
                                }
                            });

                            let ch_text = if p.midi_channel < 16 {
                                format!("{}", p.midi_channel + 1)
                            } else {
                                "OFF".to_string()
                            };
                            egui::ComboBox::from_id_salt(("mixer_ch", part_idx))
                                .selected_text(ch_text)
                                .width(48.0)
                                .show_ui(ui, |ui| {
                                    for ch in 0u8..=16u8 {
                                        let lbl = if ch < 16 {
                                            format!("{}", ch + 1)
                                        } else {
                                            "OFF".to_string()
                                        };
                                        if ui.selectable_label(p.midi_channel == ch, lbl).clicked()
                                            && p.midi_channel != ch
                                        {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                                id: Sc88ProParamId::PartRxChannel(part_idx),
                                                value: ch,
                                            });
                                        }
                                    }
                                });

                            let mut rm_val = rmode.as_u8();
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("mixer_rhythm_mode", part_idx),
                                Sc88ProParamId::PartRhythmMap(part_idx),
                                &mut rm_val,
                                &[(0, "Normal"), (1, "Drum 1"), (2, "Drum 2")],
                                if part_idx == 9 { 1 } else { 0 },
                                68.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetPartRhythmMode {
                                    part: part_idx,
                                    mode: RhythmMode::from_u8(rm_val),
                                });
                            }

                            // Click tone button to select part and open the Family Browser directly
                            let voice_label = current_part_voice_label(&state, part_idx);
                            let mut voice_text = RichText::new(voice_label).size(11.5);
                            if is_silenced {
                                voice_text = voice_text.weak();
                            }
                            if ui
                                .add(
                                    egui::Button::new(voice_text)
                                        .min_size(Vec2::new(170.0, 22.0))
                                        .selected(is_selected),
                                )
                                .on_hover_text("Click to browse tones/drums for this part")
                                .clicked()
                            {
                                if state.selected_part != part_idx {
                                    ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                                }
                                self.focus_browser_on_part(&state, part_idx);
                                self.active_tab = Sc88ProTab::Browser;
                                ctx.unlatch_context_bank();
                            }

                            let mut level = p.level;
                            ui.scope(|ui| {
                                ui.spacing_mut().slider_width = 96.0;
                                if ctx.learnable_slider::<fn(u8) -> String>(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartLevel(part_idx),
                                    &mut level,
                                    0..=127,
                                    100,
                                    None,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::PartLevel(part_idx),
                                        value: level,
                                    });
                                }
                            });

                            let mut pan = p.pan.clamp(1, 127);
                            ui.scope(|ui| {
                                ui.spacing_mut().slider_width = 82.0;
                                if ctx.learnable_slider(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartPan(part_idx),
                                    &mut pan,
                                    1..=127,
                                    64,
                                    Some(format_pan_gs),
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::PartPan(part_idx),
                                        value: pan,
                                    });
                                }
                            });

                            let mut rnd_pan = p.random_pan;
                            if ctx.learnable_toggle_button(
                                ui,
                                device,
                                Sc88ProParamId::PartRandomPan(part_idx),
                                &mut rnd_pan,
                                "Rnd",
                                false,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetPartRandomPan {
                                    part: part_idx,
                                    enabled: rnd_pan,
                                });
                            }

                            let mut rev = p.reverb_send;
                            if ctx.learnable_drag(
                                ui,
                                device,
                                Sc88ProParamId::PartReverbSend(part_idx),
                                &mut rev,
                                0..=127,
                                40,
                                0.5,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::PartReverbSend(part_idx),
                                    value: rev,
                                });
                            }

                            let mut cho = p.chorus_send;
                            if ctx.learnable_drag(
                                ui,
                                device,
                                Sc88ProParamId::PartChorusSend(part_idx),
                                &mut cho,
                                0..=127,
                                0,
                                0.5,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::PartChorusSend(part_idx),
                                    value: cho,
                                });
                            }

                            let mut dly = p.delay_send;
                            if ctx.learnable_drag(
                                ui,
                                device,
                                Sc88ProParamId::PartDelaySend(part_idx),
                                &mut dly,
                                0..=127,
                                0,
                                0.5,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::PartDelaySend(part_idx),
                                    value: dly,
                                });
                            }

                            let mut eq_on = p.eq_enabled;
                            if ctx.learnable_toggle_button(
                                ui,
                                device,
                                Sc88ProParamId::PartEqEnabled(part_idx),
                                &mut eq_on,
                                "EQ",
                                true,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetPartEqEnabled {
                                    part: part_idx,
                                    enabled: eq_on,
                                });
                            }

                            let mut efx_on = p.efx_enabled;
                            if ctx.learnable_toggle_button(
                                ui,
                                device,
                                Sc88ProParamId::PartEfxEnabled(part_idx),
                                &mut efx_on,
                                "EFX",
                                false,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetPartEfxEnabled {
                                    part: part_idx,
                                    enabled: efx_on,
                                });
                            }

                            let mute_btn = egui::Button::new(
                                RichText::new("M").strong().color(if p.muted {
                                    Color32::WHITE
                                } else {
                                    Color32::from_gray(190)
                                }),
                            )
                            .min_size(Vec2::new(24.0, 22.0))
                            .fill(if p.muted {
                                Color32::from_rgb(170, 50, 45)
                            } else {
                                Color32::from_rgb(33, 37, 45)
                            });
                            if ui.add(mute_btn).on_hover_text("Mute part").clicked() {
                                ctx.push_cmd(Sc88ProCmd::SetPartMute {
                                    part: part_idx,
                                    muted: !p.muted,
                                });
                            }

                            let solo_btn = egui::Button::new(
                                RichText::new("S").strong().color(if p.soloed {
                                    Color32::BLACK
                                } else {
                                    Color32::from_gray(190)
                                }),
                            )
                            .min_size(Vec2::new(24.0, 22.0))
                            .fill(if p.soloed {
                                Color32::from_rgb(235, 185, 55)
                            } else {
                                Color32::from_rgb(33, 37, 45)
                            });
                            if ui.add(solo_btn).on_hover_text("Solo part").clicked() {
                                ctx.push_cmd(Sc88ProCmd::SetPartSolo {
                                    part: part_idx,
                                    soloed: !p.soloed,
                                });
                            }

                            ui.end_row();
                        }
                    });
            });
    }

    fn render_part_synth_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let part_idx = state.selected_part.min(15);
        let p = &state.parts[usize::from(part_idx)];

        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        egui::ScrollArea::both()
            .id_salt("part_synth_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                // Shared 16-Part selector strip + sub-tab switcher + Reset button inside scroll area
                // so short viewports never squeeze the modules below off-screen.
                let mut modified_mod_cells = 0usize;
                for &src in &ModSource::ALL {
                    for &dst in &ModDest::ALL {
                        let cur = if src == ModSource::Bend && dst == ModDest::Pitch {
                            p.effective_bend_pitch()
                        } else {
                            p.mod_matrix.get(src, dst)
                        };
                        if cur != PartModMatrix::default_raw(src, dst) {
                            modified_mod_cells += 1;
                        }
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    render_part_strip(ui, &state, |new_p| {
                        ctx.push_cmd(Sc88ProCmd::SelectPart { part: new_p });
                        ctx.unlatch_context_bank();
                    });
                    ui.separator();
                    let cur_rm = p.effective_rhythm_mode();
                    for mode in RhythmMode::ALL {
                        if ui.selectable_label(cur_rm == mode, mode.label()).clicked()
                            && cur_rm != mode
                        {
                            ctx.push_cmd(Sc88ProCmd::SetPartRhythmMode {
                                part: part_idx,
                                mode,
                            });
                        }
                    }
                    ui.separator();
                    if ui
                        .selectable_label(
                            self.part_synth_subtab == PartSynthSubTab::TonePitch,
                            "Tone & Pitch",
                        )
                        .clicked()
                    {
                        self.part_synth_subtab = PartSynthSubTab::TonePitch;
                    }
                    let mod_lbl = if modified_mod_cells > 0 {
                        format!("Mod Matrix ({modified_mod_cells})")
                    } else {
                        "Mod Matrix".to_string()
                    };
                    if ui
                        .selectable_label(
                            self.part_synth_subtab == PartSynthSubTab::ModMatrix,
                            mod_lbl,
                        )
                        .clicked()
                    {
                        self.part_synth_subtab = PartSynthSubTab::ModMatrix;
                    }
                    if self.part_synth_subtab == PartSynthSubTab::TonePitch {
                        ui.separator();
                        if ui.button("Reset Part Offsets").clicked() {
                            for (id, val) in [
                                (Sc88ProParamId::PartCutoff(part_idx), 64),
                                (Sc88ProParamId::PartResonance(part_idx), 64),
                                (Sc88ProParamId::PartAttack(part_idx), 64),
                                (Sc88ProParamId::PartDecay(part_idx), 64),
                                (Sc88ProParamId::PartRelease(part_idx), 64),
                                (Sc88ProParamId::PartVibratoRate(part_idx), 64),
                                (Sc88ProParamId::PartVibratoDepth(part_idx), 64),
                                (Sc88ProParamId::PartVibratoDelay(part_idx), 64),
                                (Sc88ProParamId::PartKeyShift(part_idx), 64),
                                (Sc88ProParamId::PartFineTune(part_idx), 64),
                                (Sc88ProParamId::PartPitchBendRange(part_idx), 0x42),
                                (Sc88ProParamId::PartPortamentoOn(part_idx), 0),
                                (Sc88ProParamId::PartPortamentoTime(part_idx), 0),
                            ] {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                            }
                            ctx.unlatch_context_bank();
                            ctx.set_status(format!(
                                "Reset Part {} synth parameters to neutral",
                                part_idx + 1
                            ));
                        }
                    }
                });

                ui.add_space(6.0);

                if self.part_synth_subtab == PartSynthSubTab::ModMatrix {
                    viz_ui::render_mod_matrix_heatmap(
                        ui,
                        device,
                        &state,
                        part_idx,
                        viewport_w,
                        ctx,
                    );
                    return;
                }

                let render_left_col =
                    |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                        ui.set_max_width(max_w);
                        hardware_module_frame(
                            ui,
                            "TVF — TIME VARIANT FILTER",
                            Color32::from_rgb(56, 155, 220),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let mut cut = p.cutoff;
                                    let disp = format!("{:+}", i32::from(cut) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartCutoff(part_idx),
                                        "Cutoff",
                                        &mut cut,
                                        0..=127,
                                        64,
                                        true,
                                        Color32::from_rgb(80, 195, 255),
                                        48.0,
                                        &disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartCutoff(part_idx),
                                            value: cut,
                                        });
                                    }

                                    let mut res = p.resonance;
                                    let disp = format!("{:+}", i32::from(res) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartResonance(part_idx),
                                        "Resonance",
                                        &mut res,
                                        0..=127,
                                        64,
                                        true,
                                        Color32::from_rgb(80, 195, 255),
                                        48.0,
                                        &disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartResonance(part_idx),
                                            value: res,
                                        });
                                    }
                                });
                                viz_ui::render_bipolar_delta_bars(
                                    ui,
                                    (max_w - 20.0).max(160.0),
                                    "TVF Offset (relative, not absolute Hz)",
                                    "-64",
                                    "+63",
                                    &[("Cutoff", p.cutoff), ("Reso", p.resonance)],
                                );
                            },
                        );

                        ui.add_space(6.0);

                        hardware_module_frame(
                            ui,
                            "TVA / TVF ENVELOPE",
                            Color32::from_rgb(76, 185, 110),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (lbl, cur, id) in [
                                        ("Attack", p.attack, Sc88ProParamId::PartAttack(part_idx)),
                                        ("Decay", p.decay, Sc88ProParamId::PartDecay(part_idx)),
                                        (
                                            "Release",
                                            p.release,
                                            Sc88ProParamId::PartRelease(part_idx),
                                        ),
                                    ] {
                                        let mut val = cur;
                                        let disp = format!("{:+}", i32::from(val) - 64);
                                        if ctx.learnable_knob(
                                            ui,
                                            device,
                                            id,
                                            lbl,
                                            &mut val,
                                            0..=127,
                                            64,
                                            true,
                                            Color32::from_rgb(110, 225, 140),
                                            46.0,
                                            &disp,
                                            None,
                                        ) {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                                        }
                                    }
                                });
                                viz_ui::render_bipolar_delta_bars(
                                    ui,
                                    (max_w - 20.0).max(160.0),
                                    "TVA/TVF Env Offset (relative, not absolute ms)",
                                    "Faster (-64)",
                                    "Slower (+63)",
                                    &[
                                        ("Attack", p.attack),
                                        ("Decay", p.decay),
                                        ("Release", p.release),
                                    ],
                                );
                            },
                        );
                    };

                let render_right_col =
                    |ui: &mut egui::Ui, max_w: f32, ctx: &mut HostUiContext<'_, Sc88Pro>| {
                        ui.set_max_width(max_w);
                        hardware_module_frame(
                            ui,
                            "PART SYSTEM FX SENDS",
                            Color32::from_rgb(65, 175, 175),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (lbl, cur, def, id) in [
                                        (
                                            "Reverb",
                                            p.reverb_send,
                                            40,
                                            Sc88ProParamId::PartReverbSend(part_idx),
                                        ),
                                        (
                                            "Chorus",
                                            p.chorus_send,
                                            0,
                                            Sc88ProParamId::PartChorusSend(part_idx),
                                        ),
                                        (
                                            "Delay",
                                            p.delay_send,
                                            0,
                                            Sc88ProParamId::PartDelaySend(part_idx),
                                        ),
                                    ] {
                                        let mut val = cur;
                                        let disp = format!("{val}");
                                        if ctx.learnable_knob(
                                            ui,
                                            device,
                                            id,
                                            lbl,
                                            &mut val,
                                            0..=127,
                                            def,
                                            false,
                                            Color32::from_rgb(80, 210, 210),
                                            44.0,
                                            &disp,
                                            None,
                                        ) {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                                        }
                                    }
                                });
                            },
                        );

                        ui.add_space(6.0);

                        hardware_module_frame(
                            ui,
                            "VIBRATO (LFO)",
                            Color32::from_rgb(165, 110, 220),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for (lbl, cur, id) in [
                                        (
                                            "Rate",
                                            p.vibrato_rate,
                                            Sc88ProParamId::PartVibratoRate(part_idx),
                                        ),
                                        (
                                            "Depth",
                                            p.vibrato_depth,
                                            Sc88ProParamId::PartVibratoDepth(part_idx),
                                        ),
                                        (
                                            "Delay",
                                            p.vibrato_delay,
                                            Sc88ProParamId::PartVibratoDelay(part_idx),
                                        ),
                                    ] {
                                        let mut val = cur;
                                        let disp = format!("{:+}", i32::from(val) - 64);
                                        if ctx.learnable_knob(
                                            ui,
                                            device,
                                            id,
                                            lbl,
                                            &mut val,
                                            0..=127,
                                            64,
                                            true,
                                            Color32::from_rgb(190, 135, 250),
                                            44.0,
                                            &disp,
                                            None,
                                        ) {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                                        }
                                    }
                                });
                            },
                        );

                        ui.add_space(6.0);

                        hardware_module_frame(
                            ui,
                            "PITCH, TUNING & PORTAMENTO",
                            Color32::from_rgb(225, 155, 65),
                            |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let mut pb = p.pitch_bend_range;
                                    let pb_disp = format!("{} st", i32::from(pb) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartPitchBendRange(part_idx),
                                        "Bend Rng",
                                        &mut pb,
                                        0x40..=0x58,
                                        0x42,
                                        false,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &pb_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartPitchBendRange(part_idx),
                                            value: pb,
                                        });
                                    }

                                    let mut ks = p.key_shift;
                                    let ks_disp = format!("{:+} st", i32::from(ks) - 64);
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartKeyShift(part_idx),
                                        "Coarse",
                                        &mut ks,
                                        0x28..=0x58,
                                        64,
                                        true,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &ks_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartKeyShift(part_idx),
                                            value: ks,
                                        });
                                    }

                                    let mut ft = p.fine_tune;
                                    let cents =
                                        ((f32::from(ft) - 64.0) * (100.0 / 64.0)).round() as i32;
                                    let ft_disp = format!("{cents:+} ct");
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartFineTune(part_idx),
                                        "Fine Tune",
                                        &mut ft,
                                        0..=127,
                                        64,
                                        true,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &ft_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartFineTune(part_idx),
                                            value: ft,
                                        });
                                    }

                                    let mut pt = p.portamento_time;
                                    let pt_disp = format!("{pt}");
                                    if ctx.learnable_knob(
                                        ui,
                                        device,
                                        Sc88ProParamId::PartPortamentoTime(part_idx),
                                        "Porta Tm",
                                        &mut pt,
                                        0..=127,
                                        0,
                                        false,
                                        Color32::from_rgb(245, 175, 80),
                                        44.0,
                                        &pt_disp,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                            id: Sc88ProParamId::PartPortamentoTime(part_idx),
                                            value: pt,
                                        });
                                    }
                                });

                                ui.add_space(4.0);
                                let mut porta_on = p.portamento_on;
                                if ctx.learnable_checkbox(
                                    ui,
                                    device,
                                    Sc88ProParamId::PartPortamentoOn(part_idx),
                                    &mut porta_on,
                                    "Portamento Switch (CC#65)",
                                    false,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::PartPortamentoOn(part_idx),
                                        value: u8::from(porta_on),
                                    });
                                }
                            },
                        );
                    };

                let gap = 8.0;
                if viewport_w >= 760.0 {
                    let col_w = ((viewport_w - gap) / 2.0).floor();
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            render_left_col(ui, col_w, ctx);
                        });
                        ui.vertical(|ui| {
                            ui.set_width(col_w);
                            render_right_col(ui, col_w, ctx);
                        });
                    });
                } else {
                    render_left_col(ui, viewport_w, ctx);
                    ui.add_space(6.0);
                    render_right_col(ui, viewport_w, ctx);
                }
            });
    }

    fn render_global_rev_cho_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let viewport_w = (ui.available_width() - 16.0).max(240.0);

        egui::ScrollArea::both()
            .id_salt("global_rev_cho_scroll")
            .min_scrolled_height(48.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                // 1. Global Reverb (40 01 30..37)
                hardware_module_frame(
                    ui,
                    "GLOBAL REVERB (40 01 30..37)",
                    Color32::from_rgb(135, 165, 250),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let macros: &[(u8, &str)] = &[
                                (0, "Room 1"),
                                (1, "Room 2"),
                                (2, "Room 3"),
                                (3, "Hall 1"),
                                (4, "Hall 2"),
                                (5, "Plate"),
                                (6, "Delay"),
                                (7, "Panning Delay"),
                            ];
                            ui.label("Macro:");
                            let mut mac = state.reverb.r#macro;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_rev_macro",
                                Sc88ProParamId::ReverbMacro,
                                &mut mac,
                                macros,
                                4,
                                120.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbMacro,
                                    value: mac,
                                });
                            }

                            ui.separator();
                            ui.label("Char:");
                            let mut ch = state.reverb.character;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_rev_char",
                                Sc88ProParamId::ReverbCharacter,
                                &mut ch,
                                macros,
                                4,
                                120.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbCharacter,
                                    value: ch,
                                });
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut lvl = state.reverb.level;
                            let lvl_d = format!("{lvl}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbLevel,
                                "Level",
                                &mut lvl,
                                0..=127,
                                64,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &lvl_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbLevel,
                                    value: lvl,
                                });
                            }

                            let mut tm = state.reverb.time;
                            let tm_d = format!("{tm}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbTime,
                                "Time",
                                &mut tm,
                                0..=127,
                                64,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &tm_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbTime,
                                    value: tm,
                                });
                            }

                            let mut lpf = state.reverb.pre_lpf;
                            let lpf_d = format!("{lpf}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbPreLpf,
                                "Pre-LPF",
                                &mut lpf,
                                0..=7,
                                0,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &lpf_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbPreLpf,
                                    value: lpf,
                                });
                            }

                            let mut fb = state.reverb.delay_feedback;
                            let fb_d = format!("{fb}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbDelayFeedback,
                                "Dly Fbk",
                                &mut fb,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &fb_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbDelayFeedback,
                                    value: fb,
                                });
                            }

                            let mut pre = state.reverb.predelay_time;
                            let pre_d = format!("{pre} ms");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::ReverbPredelayTime,
                                "Pre-Dly",
                                &mut pre,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(135, 165, 250),
                                42.0,
                                &pre_d,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ReverbPredelayTime,
                                    value: pre,
                                });
                            }
                        });
                    },
                );

                ui.add_space(6.0);

                // 2. Global Chorus (40 01 38..40)
                hardware_module_frame(
                    ui,
                    "GLOBAL CHORUS (40 01 38..40)",
                    Color32::from_rgb(95, 215, 225),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let macros: &[(u8, &str)] = &[
                                (0, "Chorus 1"),
                                (1, "Chorus 2"),
                                (2, "Chorus 3"),
                                (3, "Chorus 4"),
                                (4, "Feedback Chorus"),
                                (5, "Flanger"),
                                (6, "Short Delay"),
                                (7, "Short Delay FB"),
                            ];
                            ui.label("Macro:");
                            let mut mac = state.chorus.r#macro;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_cho_macro",
                                Sc88ProParamId::ChorusMacro,
                                &mut mac,
                                macros,
                                2,
                                140.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::ChorusMacro,
                                    value: mac,
                                });
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let accent = Color32::from_rgb(95, 215, 225);
                            for (id, label, mut val, max_v, def_v) in [
                                (Sc88ProParamId::ChorusLevel, "Level", state.chorus.level, 127, 64),
                                (Sc88ProParamId::ChorusRate, "Rate", state.chorus.rate, 127, 3),
                                (Sc88ProParamId::ChorusDepth, "Depth", state.chorus.depth, 127, 19),
                                (Sc88ProParamId::ChorusFeedback, "Feedback", state.chorus.feedback, 127, 8),
                                (Sc88ProParamId::ChorusDelay, "Delay", state.chorus.delay, 127, 80),
                                (Sc88ProParamId::ChorusPreLpf, "Pre-LPF", state.chorus.pre_lpf, 7, 0),
                                (Sc88ProParamId::ChorusSendToReverb, "To Rev", state.chorus.send_to_reverb, 127, 0),
                                (Sc88ProParamId::ChorusSendToDelay, "To Dly", state.chorus.send_to_delay, 127, 0),
                            ] {
                                let d = format!("{val}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    id,
                                    label,
                                    &mut val,
                                    0..=max_v,
                                    def_v,
                                    false,
                                    accent,
                                    40.0,
                                    &d,
                                    None,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                                }
                            }
                        });
                    },
                );
            });
    }

    fn render_global_delay_eq_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let host_bpm = ctx.host_bpm;
        let viewport_w = (ui.available_width() - 16.0).max(240.0);

        egui::ScrollArea::both()
            .id_salt("global_delay_eq_scroll")
            .min_scrolled_height(48.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                // 1. Global Delay module with BPM-to-ms subdivision quick-sync buttons
                hardware_module_frame(
                    ui,
                    "GLOBAL DELAY (40 01 50..5A)",
                    Color32::from_rgb(80, 185, 245),
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            let macros: &[(u8, &str)] = &[
                                (0, "Delay 1"),
                                (1, "Delay 2"),
                                (2, "Delay 3"),
                                (3, "Delay 4"),
                                (4, "Pan Delay 1"),
                                (5, "Pan Delay 2"),
                                (6, "Pan Delay 3"),
                                (7, "Pan Delay 4"),
                                (8, "Delay to Reverb"),
                                (9, "Pan Repeat"),
                            ];
                            ui.label("Macro:");
                            let mut mac = state.delay.r#macro;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_delay_macro",
                                Sc88ProParamId::DelayMacro,
                                &mut mac,
                                macros,
                                0,
                                135.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayMacro,
                                    value: mac,
                                });
                            }

                            ui.separator();
                            let mut tc = state.delay.time_center;
                            let tc_ms = global_delay_center_ms(tc);
                            ui.label(format!("Time Center ({tc_ms:.1} ms):"));
                            if ctx.learnable_slider(
                                ui,
                                device,
                                Sc88ProParamId::DelayTimeCenter,
                                &mut tc,
                                0x01..=0x73,
                                0x61,
                                Some(|b| format!("{:.1} ms", global_delay_center_ms(b))),
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayTimeCenter,
                                    value: tc,
                                });
                            }
                        });

                        // BPM-to-ms musical subdivision buttons for Global Delay Time Center
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Sync @ {host_bpm:.1} BPM:"))
                                    .size(10.5)
                                    .weak(),
                            );
                            for sub in NoteSubdivision::ALL {
                                let target_ms = subdivision_ms(host_bpm, sub);
                                let snapped_byte = nearest_global_delay_center_byte(target_ms as f32);
                                let actual_ms = global_delay_center_ms(snapped_byte);
                                let is_cur = state.delay.time_center == snapped_byte;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(sub.short_label()).monospace().size(10.0),
                                        )
                                        .small()
                                        .selected(is_cur),
                                    )
                                    .on_hover_text(format!(
                                        "{} @ {:.1} BPM = {:.1} ms -> {:.1} ms (0x{:02X})",
                                        sub.short_label(),
                                        host_bpm,
                                        target_ms,
                                        actual_ms,
                                        snapped_byte
                                    ))
                                    .clicked()
                                {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: Sc88ProParamId::DelayTimeCenter,
                                        value: snapped_byte,
                                    });
                                    ctx.set_status(format!(
                                        "Global Delay Time Center -> {} ({:.1} ms @ {:.1} BPM)",
                                        sub.short_label(),
                                        actual_ms,
                                        host_bpm
                                    ));
                                }
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut lvl = state.delay.level;
                            let lvl_disp = format!("{lvl}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevel,
                                "Level",
                                &mut lvl,
                                0..=127,
                                64,
                                false,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &lvl_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevel,
                                    value: lvl,
                                });
                            }

                            let mut fb = state.delay.feedback;
                            let fb_pct = i32::from(fb) - 64;
                            let fb_disp = format!("{fb_pct:+}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayFeedback,
                                "Feedback",
                                &mut fb,
                                0..=127,
                                80,
                                true,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &fb_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayFeedback,
                                    value: fb,
                                });
                            }

                            let mut lpf = state.delay.pre_lpf;
                            let lpf_disp = format!("{lpf}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayPreLpf,
                                "Pre-LPF",
                                &mut lpf,
                                0..=7,
                                0,
                                false,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &lpf_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayPreLpf,
                                    value: lpf,
                                });
                            }

                            let mut to_rev = state.delay.send_to_reverb;
                            let to_rev_disp = format!("{to_rev}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelaySendToReverb,
                                "To Rev",
                                &mut to_rev,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(80, 185, 245),
                                42.0,
                                &to_rev_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelaySendToReverb,
                                    value: to_rev,
                                });
                            }

                            let mut rat_l = state.delay.time_ratio_left;
                            let rat_l_disp =
                                format!("{:.0}%", global_delay_ratio_multiplier(rat_l) * 100.0);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayTimeRatioLeft,
                                "Ratio L",
                                &mut rat_l,
                                0x01..=0x78,
                                1,
                                false,
                                Color32::from_rgb(0x3F, 0x90, 0xDA),
                                42.0,
                                &rat_l_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayTimeRatioLeft,
                                    value: rat_l,
                                });
                            }

                            let mut rat_r = state.delay.time_ratio_right;
                            let rat_r_disp =
                                format!("{:.0}%", global_delay_ratio_multiplier(rat_r) * 100.0);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayTimeRatioRight,
                                "Ratio R",
                                &mut rat_r,
                                0x01..=0x78,
                                1,
                                false,
                                Color32::from_rgb(0xFF, 0xA9, 0x0E),
                                42.0,
                                &rat_r_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayTimeRatioRight,
                                    value: rat_r,
                                });
                            }

                            let mut lvl_l = state.delay.level_left;
                            let lvl_l_disp = format!("{lvl_l}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevelLeft,
                                "Lvl L",
                                &mut lvl_l,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(0x3F, 0x90, 0xDA),
                                42.0,
                                &lvl_l_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevelLeft,
                                    value: lvl_l,
                                });
                            }

                            let mut lvl_c = state.delay.level_center;
                            let lvl_c_disp = format!("{lvl_c}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevelCenter,
                                "Lvl C",
                                &mut lvl_c,
                                0..=127,
                                127,
                                false,
                                Color32::from_rgb(205, 220, 235),
                                42.0,
                                &lvl_c_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevelCenter,
                                    value: lvl_c,
                                });
                            }

                            let mut lvl_r = state.delay.level_right;
                            let lvl_r_disp = format!("{lvl_r}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::DelayLevelRight,
                                "Lvl R",
                                &mut lvl_r,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(0xFF, 0xA9, 0x0E),
                                42.0,
                                &lvl_r_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::DelayLevelRight,
                                    value: lvl_r,
                                });
                            }
                        });

                        ui.add_space(6.0);
                        viz_ui::render_global_delay_impulse_plot(
                            ui,
                            &state,
                            host_bpm,
                            (viewport_w - 24.0).min(780.0),
                            112.0,
                        );
                    },
                );

                ui.add_space(6.0);

                // 2. Global 2-Band EQ module
                hardware_module_frame(
                    ui,
                    "GLOBAL 2-BAND EQ (40 02 00..03)",
                    Color32::from_rgb(120, 215, 145),
                    |ui| {
                        viz_ui::render_global_eq_bode_plot(
                            ui,
                            device,
                            &state,
                            (viewport_w - 24.0).min(780.0),
                            126.0,
                            ctx,
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut lf = state.eq.low_freq;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_eq_lf",
                                Sc88ProParamId::EqLowFreq,
                                &mut lf,
                                &[(0, "200 Hz"), (1, "400 Hz")],
                                0,
                                80.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqLowFreq,
                                    value: lf,
                                });
                            }

                            let mut lg = state.eq.low_gain;
                            let lg_disp = format!("{:+} dB", i32::from(lg) - 64);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::EqLowGain,
                                "Low Gain",
                                &mut lg,
                                0x34..=0x4C,
                                0x40,
                                true,
                                Color32::from_rgb(120, 215, 145),
                                42.0,
                                &lg_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqLowGain,
                                    value: lg,
                                });
                            }

                            let mut hf = state.eq.high_freq;
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "global_eq_hf",
                                Sc88ProParamId::EqHighFreq,
                                &mut hf,
                                &[(0, "3 kHz"), (1, "6 kHz")],
                                0,
                                80.0,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqHighFreq,
                                    value: hf,
                                });
                            }

                            let mut hg = state.eq.high_gain;
                            let hg_disp = format!("{:+} dB", i32::from(hg) - 64);
                            if ctx.learnable_knob(
                                ui,
                                device,
                                Sc88ProParamId::EqHighGain,
                                "High Gain",
                                &mut hg,
                                0x34..=0x4C,
                                0x40,
                                true,
                                Color32::from_rgb(120, 215, 145),
                                42.0,
                                &hg_disp,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::EqHighGain,
                                    value: hg,
                                });
                            }
                        });
                    },
                );
            });
    }
}

fn render_activity_led(ui: &mut egui::Ui, intensity: f32, silenced: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 18.0), Sense::hover());
    let t = intensity.clamp(0.0, 1.0);
    let base = if silenced {
        Color32::from_rgb(48, 30, 30)
    } else {
        Color32::from_rgb(24, 38, 30)
    };
    let lit = if silenced {
        Color32::from_rgb(210, 95, 75)
    } else {
        Color32::from_rgb(65, 240, 130)
    };
    let lerp = |a: u8, b: u8| -> u8 { (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8 };
    let color = Color32::from_rgb(lerp(base.r(), lit.r()), lerp(base.g(), lit.g()), lerp(base.b(), lit.b()));
    let painter = ui.painter();
    if t > 0.15 {
        painter.circle_filled(rect.center(), 4.5, color.gamma_multiply(0.35));
    }
    painter.circle_filled(rect.center(), 3.0, color);
}

/// Shared 16-part quick selector strip (`P01..P16`) used consistently across tabs.
pub(crate) fn render_part_strip(
    ui: &mut egui::Ui,
    state: &Sc88ProState,
    mut on_select: impl FnMut(u8),
) {
    let cur = state.selected_part.min(15);
    ui.label(RichText::new("Part:").strong());
    for i in 0u8..16u8 {
        let p = &state.parts[usize::from(i)];
        let is_sel = cur == i;
        let lbl = if p.effective_rhythm_mode().is_drum() {
            format!("P{:02}*", i + 1)
        } else {
            format!("P{:02}", i + 1)
        };
        let text = if is_sel {
            RichText::new(lbl).monospace().strong().color(Color32::WHITE)
        } else if p.efx_enabled {
            RichText::new(lbl)
                .monospace()
                .color(Color32::from_rgb(120, 210, 255))
        } else {
            RichText::new(lbl).monospace()
        };
        if ui
            .add(egui::Button::new(text).min_size(Vec2::new(34.0, 22.0)).selected(is_sel))
            .on_hover_text(format!(
                "Part {:02}: {}{}",
                i + 1,
                current_part_voice_label(state, i),
                if p.efx_enabled { " (EFX ON)" } else { "" }
            ))
            .clicked()
            && !is_sel
        {
            on_select(i);
        }
    }
}

/// Renders a dark hardware rack/stompbox module frame with a colored header bar.
pub(crate) fn hardware_module_frame(
    ui: &mut egui::Ui,
    title: &str,
    accent: Color32,
    body: impl FnOnce(&mut egui::Ui),
) {
    Frame::new()
        .fill(Color32::from_rgb(24, 27, 33))
        .stroke(Stroke::new(1.1, accent.gamma_multiply(0.65)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width().min(140.0));
            ui.horizontal_wrapped(|ui| {
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(5.0, 14.0), Sense::hover());
                ui.painter()
                    .rect_filled(dot_rect, CornerRadius::same(2), accent);
                ui.label(RichText::new(title).strong().size(11.5).color(accent));
            });
            ui.add_space(4.0);
            body(ui);
        });
}

pub(crate) fn format_pan_gs(raw: u8) -> String {
    match raw {
        0 => "RND".to_string(),
        1..=63 => format!("L{}", 64 - raw),
        64 => "C".to_string(),
        65..=127 => format!("R{}", raw - 64),
        _ => "R63".to_string(),
    }
}

pub(crate) fn map_short_label(map: ToneMap) -> &'static str {
    match map {
        ToneMap::Sc88Pro => "88Pro",
        ToneMap::Sc88 => "SC-88",
        ToneMap::Sc55 => "SC-55",
    }
}

pub(crate) fn map_accent_color(map: ToneMap) -> Color32 {
    match map {
        ToneMap::Sc88Pro => Color32::from_rgb(80, 175, 250),
        ToneMap::Sc88 => Color32::from_rgb(75, 205, 165),
        ToneMap::Sc55 => Color32::from_rgb(240, 170, 75),
    }
}

pub(crate) fn midi_note_name(note: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let octave = (i32::from(note) / 12) - 1;
    format!("{}{octave}", NAMES[usize::from(note % 12)])
}

pub(crate) fn current_part_voice_label(state: &Sc88ProState, part_idx: u8) -> String {
    let p = &state.parts[usize::from(part_idx)];
    let cat = catalog();
    match p.effective_rhythm_mode() {
        RhythmMode::DrumMap1 | RhythmMode::DrumMap2 => {
            let kit = cat
                .find_drum_set(p.map, p.program)
                .map(|d| d.name.as_str())
                .unwrap_or("Drum Set");
            format!("[DRM{}] {kit}", p.effective_rhythm_mode().as_u8())
        }
        RhythmMode::Normal => {
            let tone = cat
                .find_tone(p.map, p.bank_msb, p.program)
                .map(|t| t.name.as_str())
                .unwrap_or("Custom");
            format!("{} [{}]", tone, map_short_label(p.map))
        }
    }
}

/// Case-insensitive multi-token subsequence fuzzy match returning a relevance score.
pub(crate) fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(0);
    }
    let hay = candidate.to_lowercase();
    let mut total_score = 0i32;

    for token in q.split_whitespace() {
        if let Some(pos) = hay.find(token) {
            total_score += 100 - (pos.min(80) as i32);
            continue;
        }
        let mut hay_chars = hay.char_indices();
        let mut last_idx: Option<usize> = None;
        let mut gaps = 0i32;
        for tc in token.chars() {
            let found = hay_chars.find(|&(_, hc)| hc == tc)?;
            if let Some(prev) = last_idx {
                gaps += (found.0.saturating_sub(prev + 1)) as i32;
            }
            last_idx = Some(found.0);
        }
        total_score += (40 - gaps).max(1);
    }

    Some(total_score)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Pos2;
    use midi_host_core::{HostPersistedState, MidiLearnEngine, OutboundQueue};
    use midi_host_ui::{render_host_toolbar, HostToolbarState};

    #[test]
    fn fuzzy_matcher_ranks_exact_and_subsequence() {
        assert!(fuzzy_score("", "Piano 1").is_some());
        let s_exact = fuzzy_score("euro pf", "European Pf Piano 88Pro").unwrap();
        let s_subseq = fuzzy_score("epf", "European Pf Piano 88Pro").unwrap();
        assert!(s_exact > s_subseq);
        assert!(fuzzy_score("zzzz", "European Pf").is_none());
    }

    /// Runs a full headless `egui` frame (toolbar + central panel) and asserts that
    /// the central panel's outer layout stays strictly within the viewport bounds
    /// (every large child must either wrap or sit inside a `ScrollArea`).
    fn assert_fits_viewport(
        label: &str,
        viewport: Vec2,
        dev_ui: &mut Sc88ProUi,
        persisted: &mut HostPersistedState<Sc88Pro>,
    ) {
        let egui_ctx = egui::Context::default();
        midi_host_ui::apply_host_theme(&egui_ctx);
        let device = Sc88Pro::new();
        let mut learn = MidiLearnEngine::new(persisted.midi_learn.clone());
        let mut queue = OutboundQueue::new(30);
        let mut toolbar = HostToolbarState::for_device_slug("sc88pro");
        let mut status = "Ready".to_string();

        let screen = egui::Rect::from_min_size(Pos2::ZERO, viewport);
        let mut central_min_rect = egui::Rect::NOTHING;
        let mut top_min_rect = egui::Rect::NOTHING;

        // Run three frames so ScrollAreas, wrapped rows, and measured-size board panels settle
        for _ in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(raw, |ui| {
                egui::Panel::top("test_toolbar").show(ui, |ui| {
                    let tab = dev_ui.active_tab_id();
                    let mut hctx = HostUiContext::new(persisted, &mut learn, tab, &mut status);
                    render_host_toolbar(ui, &device, &mut hctx, &mut queue, &mut toolbar, |ui| {
                        let mut dummy_virt = false;
                        egui::ComboBox::from_id_salt("test_out")
                            .selected_text("Out: Roland SC-88Pro MIDI 1")
                            .width(180.0)
                            .show_ui(ui, |_| {});
                        egui::ComboBox::from_id_salt("test_in")
                            .selected_text("In: Launchkey Mini MK3")
                            .width(150.0)
                            .show_ui(ui, |_| {});
                        ui.checkbox(&mut dummy_virt, "Virtual \"Roland SC-88Pro In\"");
                        let _ = ui.button("Refresh");
                    });
                    top_min_rect = ui.min_rect();
                });

                egui::CentralPanel::default().show(ui, |ui| {
                    let tab = dev_ui.active_tab_id();
                    let mut hctx = HostUiContext::new(persisted, &mut learn, tab, &mut status);
                    dev_ui.ui(ui, &device, &mut hctx);
                    central_min_rect = ui.min_rect();
                });
            });
            out.textures_delta.clear();
        }

        assert!(
            top_min_rect.right() <= viewport.x + 2.0,
            "{label} @ {}x{}: toolbar min_rect overflowed right ({:.1} > {:.1})",
            viewport.x,
            viewport.y,
            top_min_rect.right(),
            viewport.x
        );
        assert!(
            central_min_rect.right() <= viewport.x + 2.0,
            "{label} @ {}x{}: central panel min_rect overflowed right ({:.1} > {:.1})",
            viewport.x,
            viewport.y,
            central_min_rect.right(),
            viewport.x
        );
        assert!(
            central_min_rect.bottom() <= viewport.y + 2.0,
            "{label} @ {}x{}: central panel min_rect overflowed bottom ({:.1} > {:.1})",
            viewport.x,
            viewport.y,
            central_min_rect.bottom(),
            viewport.y
        );

        // Verify measured EFX board panels never overlap each other once settled
        if dev_ui.active_tab == Sc88ProTab::Efx {
            let key = (
                persisted.device_state.efx.type_msb,
                persisted.device_state.efx.type_lsb,
            );
            if let Some(board) = dev_ui.efx_board.layouts.get(&key) {
                for i in 0..board.positions.len() {
                    let ri = egui::Rect::from_min_size(board.positions[i], board.measured_sizes[i]);
                    for j in (i + 1)..board.positions.len() {
                        let rj = egui::Rect::from_min_size(
                            board.positions[j],
                            board.measured_sizes[j],
                        );
                        assert!(
                            !ri.shrink(1.0).intersects(rj.shrink(1.0)),
                            "{label} @ {}x{}: EFX panels {i} ({ri:?}) and {j} ({rj:?}) overlap",
                            viewport.x,
                            viewport.y
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn all_tabs_and_efx_topologies_fit_wide_medium_and_compact_viewports() {
        let device = Sc88Pro::new();
        let viewports = [
            Vec2::new(1280.0, 800.0),
            Vec2::new(900.0, 600.0),
            Vec2::new(640.0, 440.0),
            Vec2::new(500.0, 360.0),
        ];

        for vp in viewports {
            let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
            let mut ui = Sc88ProUi::default();

            // 1. Mixer
            ui.active_tab = Sc88ProTab::Mixer;
            assert_fits_viewport("Mixer", vp, &mut ui, &mut persisted);

            // 2. Tone Browser (3-pane, Search, and Drum modes)
            ui.active_tab = Sc88ProTab::Browser;
            ui.browser_query.clear();
            persisted.device_state.selected_part = 0;
            assert_fits_viewport("Browser-Tone", vp, &mut ui, &mut persisted);

            ui.browser_query = "piano".to_string();
            assert_fits_viewport("Browser-Search", vp, &mut ui, &mut persisted);

            ui.browser_query.clear();
            persisted.device_state.selected_part = 9; // Part 10 Rhythm
            assert_fits_viewport("Browser-Drum", vp, &mut ui, &mut persisted);
            persisted.device_state.selected_part = 0;

            // 3. Part Synth (Tone & Pitch + Mod Matrix)
            ui.active_tab = Sc88ProTab::PartSynth;
            ui.part_synth_subtab = PartSynthSubTab::TonePitch;
            assert_fits_viewport("PartSynth", vp, &mut ui, &mut persisted);

            ui.part_synth_subtab = PartSynthSubTab::ModMatrix;
            assert_fits_viewport("PartSynth-ModMatrix", vp, &mut ui, &mut persisted);
            ui.part_synth_subtab = PartSynthSubTab::TonePitch;

            // 3b. Global Reverb & Chorus
            ui.active_tab = Sc88ProTab::GlobalRevCho;
            assert_fits_viewport("GlobalRevCho", vp, &mut ui, &mut persisted);

            // 3c. Global Delay & 2-band EQ
            ui.active_tab = Sc88ProTab::GlobalDelayEq;
            assert_fits_viewport("GlobalDelayEq", vp, &mut ui, &mut persisted);

            // 3d. Drum Editor (standard & full 128)
            ui.active_tab = Sc88ProTab::DrumEditor;
            ui.drum_show_all_128 = false;
            assert_fits_viewport("DrumEditor", vp, &mut ui, &mut persisted);

            // 4. EFX across representative topologies + Thru + search mode
            ui.active_tab = Sc88ProTab::Efx;
            for (name, msb, lsb) in [
                ("EFX-Thru", 0x00, 0x00),
                ("EFX-StereoEQ", 0x01, 0x00),
                ("EFX-Spectrum", 0x01, 0x01),
                ("EFX-Enhancer", 0x01, 0x02),
                ("EFX-Overdrive", 0x01, 0x10),
                ("EFX-AutoWah", 0x01, 0x21),
                ("EFX-Rotary", 0x01, 0x22),
                ("EFX-HexaChorus", 0x01, 0x40),
                ("EFX-TremChorus", 0x01, 0x41),
                ("EFX-ModDelay", 0x01, 0x51),
                ("EFX-4TapDelay", 0x01, 0x53),
                ("EFX-2Pitch", 0x01, 0x60),
                ("EFX-LoFi2", 0x01, 0x73),
                ("EFX-RotaryMulti", 0x02, 0x0C),
                ("EFX-GtrMulti1", 0x04, 0x00),
                ("EFX-ParallelODRotary", 0x11, 0x04),
            ] {
                persisted.device_state.efx.type_msb = msb;
                persisted.device_state.efx.type_lsb = lsb;
                ui.efx_search.clear();
                assert_fits_viewport(name, vp, &mut ui, &mut persisted);
            }
            ui.efx_search = "a".to_string(); // broad search matching dozens of algos
            assert_fits_viewport("EFX-BroadSearch", vp, &mut ui, &mut persisted);
        }

        // Also sweep ALL 64 EFX algorithms at compact 640x440 viewport to ensure zero overflow
        let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
        let mut ui = Sc88ProUi {
            active_tab: Sc88ProTab::Efx,
            ..Default::default()
        };
        let compact = Vec2::new(640.0, 440.0);
        for algo in &catalog().efx.algorithms {
            persisted.device_state.efx.type_msb = algo.type_msb;
            persisted.device_state.efx.type_lsb = algo.type_lsb;
            assert_fits_viewport(
                &format!("EFX-{:02}-{}", algo.index, algo.name),
                compact,
                &mut ui,
                &mut persisted,
            );
        }
    }
}
