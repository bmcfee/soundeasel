//! Roland SC-88Pro `egui` editor UI implementing [`midi_host_ui::SynthUi`].
//!
//! Pure `egui` (no MIDI I/O or host dependencies) so the exact same UI compiles
//! for both standalone (`eframe`) and CLAP (`nice-plug-egui`) targets.

mod browser;
mod drum_editor;
mod efx;
mod global_fx;
mod mix_stage;
mod mixer;
mod mod_matrix;
mod performance;
mod plots;
mod scale_tuning_ui;
mod signal_flow;
mod synth;
#[cfg(test)]
mod tests;
mod tools;
mod viz_ui;

use performance::PerfSubTab;
use tools::ToolsSubTab;

use std::path::PathBuf;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Vec2};
use midi_host_ui::{default_patches_dir, HostUiContext, SynthUi};

use crate::data::{catalog, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProPullScope};
use crate::scale_tuning::TemperamentPreset;
use crate::state::{RhythmMode, Sc88ProState};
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
    Performance = 7,
    SystemTools = 8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PartSynthSubTab {
    #[default]
    TonePitch,
    ModMatrix,
    ScaleTuning,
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
    pub(crate) efx_show_signal_flow: bool,
    pub(crate) hovered_flow_part: Option<u8>,
    pub(crate) show_mix_stage: bool,
    pub(crate) mix_stage_y: viz_ui::MixStageYAxis,
    pub(crate) last_archive_slug: String,
    // Scale Tuning UI state
    pub(crate) scale_preset: TemperamentPreset,
    pub(crate) scale_root: u8,
    pub(crate) scale_scl_modal_open: bool,
    pub(crate) scale_scl_path: String,
    pub(crate) scale_scl_paste: String,
    pub(crate) scale_discovered_scl: Vec<PathBuf>,
    pub(crate) scale_loaded_label: Option<String>,
    // Global System Patch Name text draft + external sync tracker
    pub(crate) patch_name_draft: String,
    pub(crate) last_synced_patch_name: String,
    // Performance / Splits & Super-Part UI state
    pub(crate) perf_subtab: PerfSubTab,
    pub(crate) super_part_mask: u16,
    pub(crate) super_link_channel: u8,
    pub(crate) super_detune_hz_tenths: i16,
    pub(crate) super_detune_cents: u8,
    pub(crate) super_pan_width: u8,
    pub(crate) super_base_level: u8,
    pub(crate) super_level_tilt: i8,
    pub(crate) super_cutoff: u8,
    pub(crate) super_resonance: u8,
    pub(crate) super_attack: u8,
    pub(crate) super_release: u8,
    // Tools tab (Resets, 128 Presets, Randomizer, User Memory, LCD 45h)
    pub(crate) tools_subtab: ToolsSubTab,
    pub(crate) preset_search: String,
    pub(crate) sec_src_part: u8,
    pub(crate) sec_dst_part: u8,
    pub(crate) rand_seed: u64,
    pub(crate) rand_tvf_tva: bool,
    pub(crate) rand_mod_matrix: bool,
    pub(crate) rand_efx_params: bool,
    pub(crate) rand_lock_tone_ch: bool,
    pub(crate) ui_bank_65: bool,
    pub(crate) ui_program: u8,
    pub(crate) ud_slot_66: bool,
    pub(crate) ud_name_draft: String,
    pub(crate) ud_from_map: u8,
    pub(crate) uefx_slot: u8,
    pub(crate) upatch_slot: u8,
    pub(crate) upatch_name_draft: String,
    pub(crate) lcd_page: u8,
    pub(crate) lcd_text_draft: String,
    pub(crate) lcd_text_synced: String,
    pub(crate) lcd_bitmap_draft: [u16; 16],
    #[cfg(test)]
    pub(crate) last_content_width: f32,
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
            efx_show_signal_flow: false,
            hovered_flow_part: None,
            show_mix_stage: true,
            mix_stage_y: viz_ui::MixStageYAxis::Reverb,
            last_archive_slug: "all".to_string(),
            scale_preset: TemperamentPreset::Equal12Tet,
            scale_root: 0,
            scale_scl_modal_open: false,
            scale_scl_path: String::new(),
            scale_scl_paste: String::new(),
            scale_discovered_scl: Vec::new(),
            scale_loaded_label: None,
            patch_name_draft: String::new(),
            last_synced_patch_name: String::new(),
            perf_subtab: PerfSubTab::SplitsVoices,
            super_part_mask: 0b0011,
            super_link_channel: 0,
            super_detune_hz_tenths: 15,
            super_detune_cents: 8,
            super_pan_width: 36,
            super_base_level: 100,
            super_level_tilt: 0,
            super_cutoff: 64,
            super_resonance: 64,
            super_attack: 64,
            super_release: 64,
            tools_subtab: ToolsSubTab::ModeResets,
            preset_search: String::new(),
            sec_src_part: 0,
            sec_dst_part: 1,
            rand_seed: 1,
            rand_tvf_tva: true,
            rand_mod_matrix: true,
            rand_efx_params: false,
            rand_lock_tone_ch: true,
            ui_bank_65: false,
            ui_program: 0,
            ud_slot_66: false,
            ud_name_draft: "USER DRUM 1".to_string(),
            ud_from_map: 0,
            uefx_slot: 0,
            upatch_slot: 0,
            upatch_name_draft: "USER PATCH 01".to_string(),
            lcd_page: 1,
            lcd_text_draft: "SoundEasel SC-88Pro".to_string(),
            lcd_text_synced: String::new(),
            lcd_bitmap_draft: crate::protocol::LCD_ICON_NOTE,
            #[cfg(test)]
            last_content_width: 0.0,
        }
    }
}

impl SynthUi<Sc88Pro> for Sc88ProUi {
    fn active_tab_id(&self) -> u8 {
        self.active_tab as u8
    }

    fn ui(&mut self, ui: &mut egui::Ui, device: &Sc88Pro, ctx: &mut HostUiContext<'_, Sc88Pro>) {
        #[cfg(test)]
        {
            self.last_content_width = 0.0;
        }
        self.render_header(ui, ctx);
        ctx.active_tab_id = self.active_tab as u8;
        ui.separator();

        let flow_visible = if self.active_tab == Sc88ProTab::Efx {
            self.efx_show_signal_flow
        } else {
            self.show_signal_flow
        };
        if flow_visible && ui.available_height() >= 360.0 {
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
            Sc88ProTab::Browser => {
                self.render_browser_tab(ui, ctx);
                #[cfg(test)]
                {
                    self.last_content_width = self.last_content_width.max(ui.min_rect().width());
                }
            }
            Sc88ProTab::PartSynth => self.render_part_synth_tab(ui, device, ctx),
            Sc88ProTab::Efx => self.render_efx_tab(ui, device, ctx),
            Sc88ProTab::GlobalRevCho => self.render_global_rev_cho_tab(ui, device, ctx),
            Sc88ProTab::GlobalDelayEq => self.render_global_delay_eq_tab(ui, device, ctx),
            Sc88ProTab::DrumEditor => self.render_drum_editor_tab(ui, device, ctx),
            Sc88ProTab::Performance => self.render_performance_tab(ui, device, ctx),
            Sc88ProTab::SystemTools => self.render_tools_tab(ui, device, ctx),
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

    fn render_header_tabs(
        &mut self,
        ui: &mut egui::Ui,
        state: &Sc88ProState,
        active_part: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        for (tab, label) in [
            (Sc88ProTab::Mixer, "Mixer"),
            (Sc88ProTab::Browser, "Browser"),
            (Sc88ProTab::PartSynth, "Part Synth"),
            (Sc88ProTab::DrumEditor, "Drum Editor"),
            (Sc88ProTab::Performance, "Perf"),
            (Sc88ProTab::SystemTools, "Tools"),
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
                    self.focus_browser_on_part(state, active_part);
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
    }

    fn render_header_controls(
        &mut self,
        ui: &mut egui::Ui,
        state: &Sc88ProState,
        active_part: u8,
        active_tone_label: &str,
        current_dev_id: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        Frame::new()
            .fill(Color32::from_rgb(26, 30, 38))
            .stroke(Stroke::new(1.0, Color32::from_rgb(56, 68, 86)))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::symmetric(6, 2))
            .show(ui, |ui| {
                let badge_max = ui.available_width().clamp(60.0, 175.0);
                ui.set_max_width(badge_max);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("P{:02}: {active_tone_label}", active_part + 1))
                            .strong()
                            .size(11.0)
                            .color(Color32::from_rgb(170, 215, 255)),
                    )
                    .truncate(),
                );
            });

        ui.separator();

        ui.label(RichText::new("Dev ID:").weak());
        let mut new_dev_id: Option<u8> = None;
        egui::ComboBox::from_id_salt("sc88pro_device_id")
            .selected_text(format!("{} (0x{:02X})", current_dev_id + 1, current_dev_id))
            .width(74.0)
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
        let flow_visible = if self.active_tab == Sc88ProTab::Efx {
            &mut self.efx_show_signal_flow
        } else {
            &mut self.show_signal_flow
        };
        if ui
            .add(egui::Button::new("Flow").selected(*flow_visible))
            .on_hover_text("Toggle live multitimbral signal-flow & EFX topology diagram")
            .clicked()
        {
            *flow_visible = !*flow_visible;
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
            ui.label(
                RichText::new("Raw Bulk Dump Archive (.syx)")
                    .size(10.5)
                    .weak(),
            );
            for (label, scope) in [
                (
                    "Archive Active Session (GS 2, .syx)",
                    Sc88ProPullScope::ActiveSession,
                ),
                (
                    "Archive User Instruments (.syx)",
                    Sc88ProPullScope::UserInstruments,
                ),
                (
                    "Archive User Drum Sets (.syx)",
                    Sc88ProPullScope::UserDrumSets,
                ),
                ("Archive User Effects (.syx)", Sc88ProPullScope::UserEffects),
                ("Archive User Patches (.syx)", Sc88ProPullScope::UserPatches),
                ("Archive ALL (~25s, .syx)", Sc88ProPullScope::All),
            ] {
                if ui.button(label).clicked() {
                    self.last_archive_slug = scope.slug().to_string();
                    ctx.push_cmd(Sc88ProCmd::StartRawSyxArchive(scope));
                    ctx.set_status(format!(
                        "Archiving {} (.syx) — awaiting DT1 frames...",
                        scope.label()
                    ));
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
                                let filename =
                                    format!("sc88pro_{}_{ts}.syx", self.last_archive_slug);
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
                                        ctx.set_status(format!("Failed to save archive: {e}"));
                                    }
                                }
                            }
                            if ui
                                .small_button("X")
                                .on_hover_text("Dismiss capture")
                                .clicked()
                            {
                                state.syx_capture.clear();
                            }
                        });
                    });
            } else if cap.packet_count == 0
                && ui
                    .small_button("RX Idle (Clear)")
                    .on_hover_text(
                        "No DT1 packets received yet — check MIDI OUT cable & OUT/THRU switch",
                    )
                    .clicked()
            {
                state.syx_capture.clear();
            }
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, Sc88Pro>) {
        let state = ctx.device_state().clone();
        let active_part = state.selected_part.min(15);
        let active_tone_label = current_part_voice_label(&state, active_part);
        let current_dev_id = state.device_id;

        if ui.available_width() < 860.0 {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 3.0);
                self.render_header_tabs(ui, &state, active_part, ctx);
            });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 3.0);
                self.render_header_controls(
                    ui,
                    &state,
                    active_part,
                    &active_tone_label,
                    current_dev_id,
                    ctx,
                );
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 3.0);
                self.render_header_tabs(ui, &state, active_part, ctx);
                ui.separator();
                self.render_header_controls(
                    ui,
                    &state,
                    active_part,
                    &active_tone_label,
                    current_dev_id,
                    ctx,
                );
            });
        }
    }
}

pub(crate) fn render_activity_led(ui: &mut egui::Ui, intensity: f32, silenced: bool) {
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
    let lerp =
        |a: u8, b: u8| -> u8 { (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8 };
    let color = Color32::from_rgb(
        lerp(base.r(), lit.r()),
        lerp(base.g(), lit.g()),
        lerp(base.b(), lit.b()),
    );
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
            RichText::new(lbl)
                .monospace()
                .strong()
                .color(Color32::WHITE)
        } else if p.efx_enabled {
            RichText::new(lbl)
                .monospace()
                .color(Color32::from_rgb(120, 210, 255))
        } else {
            RichText::new(lbl).monospace()
        };
        if ui
            .add(
                egui::Button::new(text)
                    .min_size(Vec2::new(34.0, 22.0))
                    .selected(is_sel),
            )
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
