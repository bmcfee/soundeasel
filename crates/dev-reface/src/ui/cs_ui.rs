//! Dedicated `egui` editor and Local Patch Bank librarian for the Yamaha Reface CS.

use std::fs;
use std::path::{Path, PathBuf};

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use midi_host_core::{
    export_device_sync_syx, split_syx_frames, subdivision_ms, HostPersistedState, IngestResult,
    NoteSubdivision, SynthDevice,
};
use midi_host_ui::{default_patches_dir, HostUiContext, SynthUi};

use crate::cs::{RefaceCs, RefaceCsCmd, RefaceCsParamId, RefaceCsState, CS_TG_LEN};
use crate::data::cs_catalog;
use crate::ui::browser_util::{
    detect_soundmondo_dir, filter_entries, next_random_index, sanitize_filename,
    scan_patch_directory, LibraryEntry,
};

/// Yamaha Reface CS `egui` editor with signal-path layout and directory-backed Local Patch Bank
/// (virtualized for fast browsing across 10k+ SoundMondo `.syx` archives).
pub struct RefaceCsUi {
    bank_dir: PathBuf,
    bank_dir_draft: String,
    bank_entries: Vec<LibraryEntry>,
    bank_filtered: Vec<usize>,
    bank_search: String,
    bank_selected_path: Option<PathBuf>,
    bank_initialized: bool,
    rng_state: u64,
    save_as_syx: bool,
    receive_ch_choice: u8,
    pending_pull_save_seq: Option<u64>,
    show_bank_sidebar: bool,
    #[cfg(test)]
    last_layout_rects: CsLayoutRects,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
struct CsLayoutRects {
    sidebar: Option<Rect>,
    signal_path: Rect,
    osc: Rect,
    lfo: Rect,
    filter_eg: Rect,
    effect: Rect,
    cutoff_knob: Rect,
}

#[cfg(test)]
impl Default for CsLayoutRects {
    fn default() -> Self {
        Self {
            sidebar: None,
            signal_path: Rect::NOTHING,
            osc: Rect::NOTHING,
            lfo: Rect::NOTHING,
            filter_eg: Rect::NOTHING,
            effect: Rect::NOTHING,
            cutoff_knob: Rect::NOTHING,
        }
    }
}

impl Default for RefaceCsUi {
    fn default() -> Self {
        let user_dir = default_patches_dir().join("reface_cs");
        let dir = if !user_dir.is_dir() {
            detect_soundmondo_dir("CS").unwrap_or(user_dir)
        } else {
            user_dir
        };
        let draft = dir.display().to_string();
        Self {
            bank_dir: dir,
            bank_dir_draft: draft,
            bank_entries: Vec::new(),
            bank_filtered: Vec::new(),
            bank_search: String::new(),
            bank_selected_path: None,
            bank_initialized: false,
            rng_state: 0x5EED_C500_8765_4321,
            save_as_syx: false,
            receive_ch_choice: 0,
            pending_pull_save_seq: None,
            show_bank_sidebar: true,
            #[cfg(test)]
            last_layout_rects: CsLayoutRects::default(),
        }
    }
}

impl RefaceCsUi {
    fn user_patches_dir() -> PathBuf {
        default_patches_dir().join("reface_cs")
    }

    fn is_inside_soundmondo(path: &Path) -> bool {
        detect_soundmondo_dir("CS")
            .map(|sm| path.starts_with(&sm))
            .unwrap_or(false)
    }

    fn safe_save_dir(&self) -> PathBuf {
        if Self::is_inside_soundmondo(&self.bank_dir) {
            Self::user_patches_dir()
        } else {
            self.bank_dir.clone()
        }
    }

    fn refresh_bank(&mut self) {
        self.bank_entries = scan_patch_directory(&self.bank_dir);
        self.bank_filtered = filter_entries(&self.bank_entries, &self.bank_search);
        self.bank_initialized = true;
    }

    fn rebuild_filter(&mut self) {
        self.bank_filtered = filter_entries(&self.bank_entries, &self.bank_search);
    }

    fn current_filtered_pos(&self) -> Option<usize> {
        let sel = self.bank_selected_path.as_ref()?;
        self.bank_filtered
            .iter()
            .position(|&idx| self.bank_entries.get(idx).is_some_and(|e| &e.path == sel))
    }

    fn save_current_to_bank(
        &mut self,
        device: &RefaceCs,
        persisted: &HostPersistedState<RefaceCs>,
        as_syx: bool,
    ) -> Result<PathBuf, String> {
        let target_dir = self.safe_save_dir();
        fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
        let base = sanitize_filename(&persisted.device_state.patch_name, "reface_cs_patch");
        let ext = if as_syx { "syx" } else { "json" };
        let path = target_dir.join(format!("{base}.{ext}"));
        if as_syx {
            let bytes = export_device_sync_syx(device, &persisted.device_state, false);
            fs::write(&path, bytes).map_err(|e| e.to_string())?;
        } else {
            let json = serde_json::to_string_pretty(persisted).map_err(|e| e.to_string())?;
            fs::write(&path, format!("{json}\n")).map_err(|e| e.to_string())?;
        }
        if target_dir == self.bank_dir {
            self.refresh_bank();
        }
        Ok(path)
    }

    fn load_bank_entry(
        &self,
        device: &RefaceCs,
        entry: &LibraryEntry,
    ) -> Result<(Option<String>, [u8; CS_TG_LEN]), String> {
        if entry.is_syx {
            let raw = fs::read(&entry.path).map_err(|e| e.to_string())?;
            let frames = split_syx_frames(&raw);
            let mut tmp = RefaceCsState::default();
            let mut changed = false;
            for f in &frames {
                if device.ingest_hardware_midi(&mut tmp, 0, f) == IngestResult::StateChanged {
                    changed = true;
                }
            }
            if !changed {
                return Err("No valid Reface CS SysEx voice found in file".to_string());
            }
            Ok((Some(entry.display_name.clone()), tmp.tg_bytes))
        } else {
            let txt = fs::read_to_string(&entry.path).map_err(|e| e.to_string())?;
            if let Ok(host_state) = serde_json::from_str::<HostPersistedState<RefaceCs>>(&txt) {
                Ok((
                    Some(host_state.device_state.patch_name),
                    host_state.device_state.tg_bytes,
                ))
            } else if let Ok(dev_state) = serde_json::from_str::<RefaceCsState>(&txt) {
                Ok((Some(dev_state.patch_name), dev_state.tg_bytes))
            } else {
                Err("Unrecognized Reface CS JSON patch format".to_string())
            }
        }
    }

    fn load_filtered_at(
        &mut self,
        filtered_pos: usize,
        device: &RefaceCs,
        ctx: &mut HostUiContext<'_, RefaceCs>,
    ) {
        let Some(&entry_idx) = self.bank_filtered.get(filtered_pos) else {
            return;
        };
        let Some(entry) = self.bank_entries.get(entry_idx).cloned() else {
            return;
        };
        match self.load_bank_entry(device, &entry) {
            Ok((name, tg_bytes)) => {
                self.bank_selected_path = Some(entry.path.clone());
                ctx.push_cmd(RefaceCsCmd::LoadPatch {
                    patch_name: name.clone(),
                    tg_bytes,
                });
                ctx.unlatch_all();
                ctx.set_status(format!(
                    "Loaded \"{}\" from patch bank",
                    name.unwrap_or_else(|| entry.display_name)
                ));
            }
            Err(e) => ctx.set_status(format!("Load failed: {e}")),
        }
    }

    fn render_header(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut HostUiContext<'_, RefaceCs>,
    ) {
        let mut patch_name = ctx.device_state().patch_name.clone();
        let mut device_id = ctx.device_state().device_id;
        let mut midi_ch = ctx.device_state().midi_channel + 1;

        section_frame(Color32::from_rgb(24, 28, 36), Color32::from_rgb(56, 70, 92)).show(
            ui,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Patch:").strong().color(Color32::from_gray(225)));
                    let name_resp = ui.add(
                        egui::TextEdit::singleline(&mut patch_name)
                            .desired_width(170.0)
                            .hint_text("Patch name..."),
                    );
                    if name_resp.changed() {
                        ctx.push_cmd(RefaceCsCmd::SetPatchName(patch_name));
                    }

                    ui.separator();
                    ui.label("Dev ID:");
                    if ui
                        .add(egui::DragValue::new(&mut device_id).range(0..=15))
                        .on_hover_text("Yamaha SysEx Device ID (0..15)")
                        .changed()
                    {
                        ctx.push_cmd(RefaceCsCmd::SetDeviceId(device_id));
                    }

                    ui.label("MIDI Ch:");
                    if ui
                        .add(egui::DragValue::new(&mut midi_ch).range(1..=16))
                        .on_hover_text("Active MIDI channel for audition and Follow Part")
                        .changed()
                    {
                        let ch0 = midi_ch.saturating_sub(1);
                        self.receive_ch_choice = ch0;
                        ctx.push_cmd(RefaceCsCmd::SetMidiChannel(ch0));
                    }

                    ui.separator();
                    let rx_lbl = if self.receive_ch_choice >= 16 {
                        "All".to_string()
                    } else {
                        format!("Ch {}", self.receive_ch_choice + 1)
                    };
                    egui::ComboBox::from_id_salt("cs_rx_ch_combo")
                        .selected_text(&rx_lbl)
                        .width(66.0)
                        .show_ui(ui, |ui| {
                            for ch in 0u8..16u8 {
                                ui.selectable_value(
                                    &mut self.receive_ch_choice,
                                    ch,
                                    format!("Ch {}", ch + 1),
                                );
                            }
                            ui.selectable_value(&mut self.receive_ch_choice, 16, "All (Omni)");
                        });
                    if ui
                        .button("Set Receive Ch")
                        .on_hover_text("Send System Parameter Change (00 00 01) to set Reface CS Receive Channel")
                        .clicked()
                    {
                        ctx.push_cmd(RefaceCsCmd::SetReceiveChannel(self.receive_ch_choice));
                        ctx.set_status(format!("Sent Reface CS Receive Channel = {rx_lbl}"));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.toggle_value(&mut self.show_bank_sidebar, "Patch Bank");
                    });
                });
            },
        );
    }

    fn render_bank_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceCs,
        ctx: &mut HostUiContext<'_, RefaceCs>,
        max_width: f32,
    ) {
        if !self.bank_initialized {
            self.refresh_bank();
        }

        // Complete pending Pull+Save only when an actual hardware Bulk Dump commits
        // (immune to identical-patch stalls and local UI knob tweaks).
        if let Some(armed_seq) = self.pending_pull_save_seq {
            if ctx.device_state().bulk_ingest_seq > armed_seq {
                self.pending_pull_save_seq = None;
                let snap = ctx.persisted.clone();
                match self.save_current_to_bank(device, &snap, self.save_as_syx) {
                    Ok(p) => ctx.set_status(format!("Pulled from hardware & saved to {}", p.display())),
                    Err(e) => ctx.set_status(format!("Pull+Save failed: {e}")),
                }
            }
        }

        let inner_w = (max_width - 22.0).max(160.0);
        let frame_resp = section_frame(Color32::from_rgb(20, 23, 29), Color32::from_rgb(52, 60, 74))
            .show(ui, |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("PATCH BANK")
                            .strong()
                            .size(11.0)
                            .color(Color32::from_rgb(135, 200, 255)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Ref").on_hover_text("Rescan folder").clicked() {
                            self.refresh_bank();
                        }
                        if ui
                            .small_button("User")
                            .on_hover_text("Jump to SoundEasel user Reface CS patches folder")
                            .clicked()
                        {
                            self.bank_dir = Self::user_patches_dir();
                            self.bank_dir_draft = self.bank_dir.display().to_string();
                            self.refresh_bank();
                        }
                        if let Some(sm_dir) = detect_soundmondo_dir("CS") {
                            if ui
                                .small_button("SM")
                                .on_hover_text(format!("Jump to {}", sm_dir.display()))
                                .clicked()
                            {
                                self.bank_dir = sm_dir;
                                self.bank_dir_draft = self.bank_dir.display().to_string();
                                self.refresh_bank();
                            }
                        }
                    });
                });

                ui.horizontal(|ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.bank_dir_draft)
                            .desired_width((inner_w - 36.0).max(100.0))
                            .font(egui::TextStyle::Monospace),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.bank_dir = PathBuf::from(&self.bank_dir_draft);
                        self.refresh_bank();
                    }
                    if ui.small_button("Go").clicked() {
                        self.bank_dir = PathBuf::from(&self.bank_dir_draft);
                        self.refresh_bank();
                    }
                });

                ui.horizontal(|ui| {
                    let search_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.bank_search)
                            .desired_width((inner_w - 82.0).max(76.0))
                            .hint_text("Filter patches..."),
                    );
                    if search_resp.changed() {
                        self.rebuild_filter();
                    }
                    if !self.bank_search.is_empty() && ui.small_button("x").clicked() {
                        self.bank_search.clear();
                        self.rebuild_filter();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{}/{}",
                                self.bank_filtered.len(),
                                self.bank_entries.len()
                            ))
                            .monospace()
                            .size(9.5)
                            .color(Color32::from_gray(170)),
                        );
                    });
                });

                ui.horizontal(|ui| {
                    let count = self.bank_filtered.len();
                    if ui
                        .add_enabled(count > 0, egui::Button::new("<").small())
                        .on_hover_text("Previous filtered patch")
                        .clicked()
                    {
                        let next = match self.current_filtered_pos() {
                            Some(pos) => (pos + count - 1) % count,
                            None => count - 1,
                        };
                        self.load_filtered_at(next, device, ctx);
                    }
                    if ui
                        .add_enabled(count > 0, egui::Button::new(">").small())
                        .on_hover_text("Next filtered patch")
                        .clicked()
                    {
                        let next = match self.current_filtered_pos() {
                            Some(pos) => (pos + 1) % count,
                            None => 0,
                        };
                        self.load_filtered_at(next, device, ctx);
                    }
                    if ui
                        .add_enabled(count > 0, egui::Button::new("Rnd").small())
                        .on_hover_text("Load a random patch from the current filter")
                        .clicked()
                    {
                        if let Some(pos) = next_random_index(&mut self.rng_state, count) {
                            self.load_filtered_at(pos, device, ctx);
                        }
                    }
                    ui.checkbox(&mut self.save_as_syx, ".syx");
                });

                ui.horizontal(|ui| {
                    if ui
                        .small_button("Save As")
                        .on_hover_text("Save current patch into user patch bank folder")
                        .clicked()
                    {
                        let snap = ctx.persisted.clone();
                        match self.save_current_to_bank(device, &snap, self.save_as_syx) {
                            Ok(p) => ctx.set_status(format!("Saved bank patch: {}", p.display())),
                            Err(e) => ctx.set_status(format!("Bank save failed: {e}")),
                        }
                    }
                    if ui
                        .small_button("Pull + Save")
                        .on_hover_text("Send Dump Request to Reface CS and save received voice to bank")
                        .clicked()
                    {
                        self.pending_pull_save_seq = Some(ctx.device_state().bulk_ingest_seq);
                        ctx.push_cmd(RefaceCsCmd::RequestHardwareState);
                        ctx.set_status("Requested live CS patch - will auto-save on arrival...");
                    }
                });

                if self.pending_pull_save_seq.is_some() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Waiting for bulk dump...")
                                .size(10.5)
                                .color(Color32::from_rgb(245, 195, 75)),
                        );
                        if ui.small_button("Cancel").clicked() {
                            self.pending_pull_save_seq = None;
                        }
                    });
                }

                ui.separator();

                let mut clicked_filtered: Option<usize> = None;
                let avail_h = (ui.available_height() - 6.0).max(160.0);
                egui::ScrollArea::vertical()
                    .id_salt("cs_patch_bank_scroll")
                    .max_height(avail_h)
                    .auto_shrink([false, false])
                    .show_rows(ui, 19.0, self.bank_filtered.len(), |ui, row_range| {
                        ui.set_min_width(inner_w - 14.0);
                        ui.set_max_width(inner_w - 14.0);
                        if self.bank_filtered.is_empty() {
                            ui.label(
                                RichText::new("No .json / .syx patches match.")
                                    .size(10.5)
                                    .weak(),
                            );
                            return;
                        }
                        for filtered_pos in row_range {
                            let entry = &self.bank_entries[self.bank_filtered[filtered_pos]];
                            let tag = if entry.is_syx { "SYX" } else { "JSN" };
                            let selected = self
                                .bank_selected_path
                                .as_ref()
                                .is_some_and(|p| p == &entry.path);
                            let lbl = format!("[{tag}] {}", entry.display_name);
                            if ui
                                .add_sized(
                                    Vec2::new((inner_w - 16.0).max(120.0), 18.0),
                                    egui::Button::selectable(selected, lbl).truncate(),
                                )
                                .on_hover_text(entry.path.display().to_string())
                                .clicked()
                            {
                                clicked_filtered = Some(filtered_pos);
                            }
                        }
                    });

                if let Some(pos) = clicked_filtered {
                    self.load_filtered_at(pos, device, ctx);
                }
            });
        #[cfg(test)]
        {
            self.last_layout_rects.sidebar = Some(frame_resp.response.rect);
        }
        let _ = frame_resp;
    }

    fn render_signal_path(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceCs,
        ctx: &mut HostUiContext<'_, RefaceCs>,
    ) {
        let catalog = cs_catalog();
        let st = ctx.device_state().clone();

        let osc_type = st.param(RefaceCsParamId::OscType);
        let osc_meta = catalog.osc_type_labels.get(&osc_type.to_string());
        let tex_label = osc_meta.map_or("Texture", |m| m.texture.as_str());
        let mod_label = osc_meta.map_or("Mod", |m| m.mod_text.as_str());
        let lfo_osc_hint = osc_meta.map_or("Oscillator", |m| m.lfo_osc.as_str());

        let fx_type = st.param(RefaceCsParamId::EffectType);
        let fx_meta = catalog.effect_type_labels.get(&fx_type.to_string());
        let fx_depth_label = fx_meta.map_or("Depth", |m| m.depth.as_str());
        let fx_rate_label = fx_meta.map_or("Rate", |m| m.rate.as_str());

        let mut osc_rect = Rect::NOTHING;
        let mut lfo_rect = Rect::NOTHING;
        let mut filter_eg_rect = Rect::NOTHING;
        let mut effect_rect = Rect::NOTHING;
        let mut cutoff_knob_rect = Rect::NOTHING;

        let wide_rows = ui.available_width() >= 680.0;

        // Row 1: OSCILLATOR + LFO
        let draw_row1 = |ui: &mut egui::Ui,
                         ctx: &mut HostUiContext<'_, RefaceCs>,
                         osc_rect: &mut Rect,
                         lfo_rect: &mut Rect| {
            // 1. OSCILLATOR section
            let r_osc = section_frame(Color32::from_rgb(24, 30, 38), Color32::from_rgb(72, 132, 195))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("OSCILLATOR")
                                .strong()
                                .size(12.0)
                                .color(Color32::from_rgb(125, 195, 255)),
                        );
                        ui.add_space(4.0);

                        let mut osc_val = osc_type;
                        let osc_opts: &[(u8, &str)] = &[
                            (0, "Multi-saw"),
                            (1, "Pulse"),
                            (2, "Oscillator Sync"),
                            (3, "Ring Modulation"),
                            (4, "Frequency Modulation"),
                        ];
                        ui.horizontal(|ui| {
                            ui.label("Type:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "cs_osc_type",
                                RefaceCsParamId::OscType,
                                &mut osc_val,
                                osc_opts,
                                RefaceCsParamId::OscType.default_value(),
                                155.0,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::OscType,
                                    value: osc_val,
                                });
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let mut tex = st.param(RefaceCsParamId::OscTexture);
                            let tex_txt = format!("{tex}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::OscTexture,
                                tex_label,
                                &mut tex,
                                0..=127,
                                RefaceCsParamId::OscTexture.default_value(),
                                false,
                                Color32::from_rgb(95, 185, 255),
                                46.0,
                                &tex_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::OscTexture,
                                    value: tex,
                                });
                            }

                            let mut m = st.param(RefaceCsParamId::OscMod);
                            let m_txt = format!("{m}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::OscMod,
                                mod_label,
                                &mut m,
                                0..=127,
                                RefaceCsParamId::OscMod.default_value(),
                                false,
                                Color32::from_rgb(95, 185, 255),
                                46.0,
                                &m_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::OscMod,
                                    value: m,
                                });
                            }

                            let mut porta = st.param(RefaceCsParamId::Portamento);
                            let porta_txt = if porta == 0 {
                                "Poly".to_string()
                            } else {
                                format!("Mono {porta}")
                            };
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::Portamento,
                                "Portamento",
                                &mut porta,
                                0..=127,
                                RefaceCsParamId::Portamento.default_value(),
                                false,
                                Color32::from_rgb(130, 210, 175),
                                46.0,
                                &porta_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::Portamento,
                                    value: porta,
                                });
                            }

                            let mut vol = st.param(RefaceCsParamId::Volume);
                            let vol_txt = format!("{vol}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::Volume,
                                "Volume",
                                &mut vol,
                                0..=127,
                                RefaceCsParamId::Volume.default_value(),
                                false,
                                Color32::from_rgb(180, 195, 215),
                                46.0,
                                &vol_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::Volume,
                                    value: vol,
                                });
                            }
                        });
                    });
                });
            *osc_rect = r_osc.response.rect;

            // 2. LFO section
            let r_lfo = section_frame(Color32::from_rgb(26, 26, 36), Color32::from_rgb(145, 110, 215))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("LFO")
                                .strong()
                                .size(12.0)
                                .color(Color32::from_rgb(185, 155, 255)),
                        );
                        ui.add_space(4.0);

                        let mut assign = st.param(RefaceCsParamId::LfoAssign);
                        let assign_opts: &[(u8, &str)] = &[
                            (0, "Off"),
                            (1, "Amp"),
                            (2, "Filter"),
                            (3, "Pitch"),
                            (4, "Oscillator"),
                        ];
                        ui.horizontal(|ui| {
                            ui.label("Assign:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "cs_lfo_assign",
                                RefaceCsParamId::LfoAssign,
                                &mut assign,
                                assign_opts,
                                RefaceCsParamId::LfoAssign.default_value(),
                                115.0,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::LfoAssign,
                                    value: assign,
                                });
                            }
                        });
                        if assign == 4 {
                            ui.label(
                                RichText::new(format!("OSC target: {lfo_osc_hint}"))
                                    .size(10.0)
                                    .color(Color32::from_rgb(185, 165, 240)),
                            );
                        } else {
                            ui.add_space(4.0);
                        }

                        ui.horizontal(|ui| {
                            let mut speed = st.param(RefaceCsParamId::LfoSpeed);
                            let spd_txt = format!("{speed}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::LfoSpeed,
                                "Speed",
                                &mut speed,
                                0..=127,
                                RefaceCsParamId::LfoSpeed.default_value(),
                                false,
                                Color32::from_rgb(175, 135, 255),
                                46.0,
                                &spd_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::LfoSpeed,
                                    value: speed,
                                });
                            }

                            let mut depth = st.param(RefaceCsParamId::LfoDepth);
                            let dep_txt = format!("{depth}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::LfoDepth,
                                "Depth",
                                &mut depth,
                                0..=127,
                                RefaceCsParamId::LfoDepth.default_value(),
                                false,
                                Color32::from_rgb(175, 135, 255),
                                46.0,
                                &dep_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::LfoDepth,
                                    value: depth,
                                });
                            }
                        });
                    });
                });
            *lfo_rect = r_lfo.response.rect;
        };

        if wide_rows {
            ui.horizontal_top(|ui| draw_row1(ui, ctx, &mut osc_rect, &mut lfo_rect));
        } else {
            ui.vertical(|ui| draw_row1(ui, ctx, &mut osc_rect, &mut lfo_rect));
        }

        ui.add_space(6.0);

        // Row 2: FILTER + ENVELOPE GENERATOR (with live ADSR/Balance vector plot) + EFFECT
        let draw_row2 = |ui: &mut egui::Ui,
                         ctx: &mut HostUiContext<'_, RefaceCs>,
                         filter_eg_rect: &mut Rect,
                         effect_rect: &mut Rect,
                         cutoff_knob_rect: &mut Rect| {
            // 3. FILTER & EG section
            let r_flt = section_frame(Color32::from_rgb(24, 30, 28), Color32::from_rgb(75, 180, 140))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("FILTER (24dB LPF) & ENVELOPE GENERATOR")
                                .strong()
                                .size(12.0)
                                .color(Color32::from_rgb(105, 225, 175)),
                        );
                        ui.add_space(4.0);

                        ui.horizontal(|ui| {
                            let mut cutoff = st.param(RefaceCsParamId::Cutoff);
                            let cut_txt = format!("{cutoff}");
                            let cut_scope = ui.scope(|ui| {
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    RefaceCsParamId::Cutoff,
                                    "Cutoff",
                                    &mut cutoff,
                                    0..=127,
                                    RefaceCsParamId::Cutoff.default_value(),
                                    false,
                                    Color32::from_rgb(80, 220, 160),
                                    48.0,
                                    &cut_txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceCsCmd::SetParam {
                                        param: RefaceCsParamId::Cutoff,
                                        value: cutoff,
                                    });
                                }
                            });
                            *cutoff_knob_rect = cut_scope.response.rect;

                            let mut res = st.param(RefaceCsParamId::Resonance);
                            let res_txt = format!("{res}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::Resonance,
                                "Resonance",
                                &mut res,
                                0..=127,
                                RefaceCsParamId::Resonance.default_value(),
                                false,
                                Color32::from_rgb(245, 165, 75),
                                48.0,
                                &res_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::Resonance,
                                    value: res,
                                });
                            }

                            let mut bal = st.param(RefaceCsParamId::EgBalance);
                            let bal_txt = if bal < 20 {
                                format!("AEG ({bal})")
                            } else if bal > 107 {
                                format!("FEG ({bal})")
                            } else {
                                format!("Mix ({bal})")
                            };
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::EgBalance,
                                "AEG / FEG",
                                &mut bal,
                                0..=127,
                                RefaceCsParamId::EgBalance.default_value(),
                                true,
                                Color32::from_rgb(120, 200, 255),
                                48.0,
                                &bal_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::EgBalance,
                                    value: bal,
                                });
                            }

                            // Live vector ADSR + AEG/FEG balance plot
                            draw_cs_adsr_plot(
                                ui,
                                st.param(RefaceCsParamId::EgAttack),
                                st.param(RefaceCsParamId::EgDecay),
                                st.param(RefaceCsParamId::EgSustain),
                                st.param(RefaceCsParamId::EgRelease),
                                st.param(RefaceCsParamId::EgBalance),
                            );
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            for (param, lbl) in [
                                (RefaceCsParamId::EgAttack, "Attack"),
                                (RefaceCsParamId::EgDecay, "Decay"),
                                (RefaceCsParamId::EgSustain, "Sustain"),
                                (RefaceCsParamId::EgRelease, "Release"),
                            ] {
                                let mut v = st.param(param);
                                let v_txt = format!("{v}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    param,
                                    lbl,
                                    &mut v,
                                    0..=127,
                                    param.default_value(),
                                    false,
                                    Color32::from_rgb(90, 210, 160),
                                    44.0,
                                    &v_txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceCsCmd::SetParam { param, value: v });
                                }
                            }
                        });
                    });
                });
            *filter_eg_rect = r_flt.response.rect;

            // 4. EFFECT section
            let r_fx = section_frame(Color32::from_rgb(32, 26, 24), Color32::from_rgb(225, 130, 75))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("EFFECT")
                                .strong()
                                .size(12.0)
                                .color(Color32::from_rgb(255, 175, 115)),
                        );
                        ui.add_space(4.0);

                        let mut fx_val = fx_type;
                        let fx_opts: &[(u8, &str)] = &[
                            (0, "Distortion"),
                            (1, "Chorus / Flanger"),
                            (2, "Phaser"),
                            (3, "Delay"),
                            (4, "Off (Thru)"),
                        ];
                        ui.horizontal(|ui| {
                            ui.label("Type:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "cs_fx_type",
                                RefaceCsParamId::EffectType,
                                &mut fx_val,
                                fx_opts,
                                RefaceCsParamId::EffectType.default_value(),
                                130.0,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::EffectType,
                                    value: fx_val,
                                });
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let mut dep = st.param(RefaceCsParamId::EffectDepth);
                            let dep_txt = format!("{dep}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::EffectDepth,
                                fx_depth_label,
                                &mut dep,
                                0..=127,
                                RefaceCsParamId::EffectDepth.default_value(),
                                false,
                                Color32::from_rgb(245, 155, 90),
                                46.0,
                                &dep_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::EffectDepth,
                                    value: dep,
                                });
                            }

                            let mut rate = st.param(RefaceCsParamId::EffectRate);
                            let rate_txt = format!("{rate}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceCsParamId::EffectRate,
                                fx_rate_label,
                                &mut rate,
                                0..=127,
                                RefaceCsParamId::EffectRate.default_value(),
                                false,
                                Color32::from_rgb(245, 155, 90),
                                46.0,
                                &rate_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceCsCmd::SetParam {
                                    param: RefaceCsParamId::EffectRate,
                                    value: rate,
                                });
                            }
                        });

                        // Tempo reference when Delay is selected
                        if fx_type == 3 {
                            ui.add_space(4.0);
                            let q_ms = subdivision_ms(ctx.host_bpm, NoteSubdivision::Quarter);
                            let e_ms = subdivision_ms(ctx.host_bpm, NoteSubdivision::Eighth);
                            let ed_ms = subdivision_ms(ctx.host_bpm, NoteSubdivision::DottedEighth);
                            ui.label(
                                RichText::new(format!(
                                    "@{:.0} BPM: 1/4={:.0}ms  1/8D={:.0}ms  1/8={:.0}ms",
                                    ctx.host_bpm, q_ms, ed_ms, e_ms
                                ))
                                .monospace()
                                .size(9.5)
                                .color(Color32::from_rgb(245, 200, 150)),
                            );
                        }
                    });
                });
            *effect_rect = r_fx.response.rect;
        };

        if wide_rows {
            ui.horizontal_top(|ui| {
                draw_row2(
                    ui,
                    ctx,
                    &mut filter_eg_rect,
                    &mut effect_rect,
                    &mut cutoff_knob_rect,
                )
            });
        } else {
            ui.vertical(|ui| {
                draw_row2(
                    ui,
                    ctx,
                    &mut filter_eg_rect,
                    &mut effect_rect,
                    &mut cutoff_knob_rect,
                )
            });
        }

        #[cfg(test)]
        {
            self.last_layout_rects.osc = osc_rect;
            self.last_layout_rects.lfo = lfo_rect;
            self.last_layout_rects.filter_eg = filter_eg_rect;
            self.last_layout_rects.effect = effect_rect;
            self.last_layout_rects.cutoff_knob = cutoff_knob_rect;
        }
        let _ = (osc_rect, lfo_rect, filter_eg_rect, effect_rect, cutoff_knob_rect);
    }
}

impl SynthUi<RefaceCs> for RefaceCsUi {
    fn active_tab_id(&self) -> u8 {
        0
    }

    fn ui(&mut self, ui: &mut egui::Ui, device: &RefaceCs, ctx: &mut HostUiContext<'_, RefaceCs>) {
        #[cfg(test)]
        {
            self.last_layout_rects = CsLayoutRects::default();
        }
        self.render_header(ui, ctx);
        ui.add_space(6.0);

        let avail = ui.available_size();
        if self.show_bank_sidebar && avail.x >= 760.0 {
            let sidebar_w = 240.0f32;
            let main_w = (avail.x - sidebar_w - 8.0).max(200.0);
            let body_h = avail.y.max(200.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(sidebar_w, body_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.set_min_width(sidebar_w);
                        ui.set_max_width(sidebar_w);
                        self.render_bank_sidebar(ui, device, ctx, sidebar_w);
                    },
                );
                ui.add_space(6.0);
                let main_resp = ui.allocate_ui_with_layout(
                    Vec2::new(main_w, body_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.set_min_width(main_w);
                        ui.set_max_width(main_w);
                        egui::ScrollArea::both()
                            .id_salt("cs_main_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.render_signal_path(ui, device, ctx);
                            });
                    },
                );
                #[cfg(test)]
                {
                    self.last_layout_rects.signal_path = main_resp.response.rect;
                }
                let _ = main_resp;
            });
        } else {
            let full_w = avail.x.max(200.0);
            let main_resp = egui::ScrollArea::both()
                .id_salt("cs_main_scroll_compact")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.render_signal_path(ui, device, ctx);
                    if self.show_bank_sidebar {
                        ui.add_space(8.0);
                        self.render_bank_sidebar(ui, device, ctx, full_w);
                    }
                });
            #[cfg(test)]
            {
                self.last_layout_rects.signal_path = main_resp.inner_rect;
            }
            let _ = main_resp;
        }
    }
}

fn section_frame(fill: Color32, border: Color32) -> Frame {
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border.gamma_multiply(0.75)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
}

fn draw_cs_adsr_plot(
    ui: &mut egui::Ui,
    attack: u8,
    decay: u8,
    sustain: u8,
    release: u8,
    balance: u8,
) {
    let size = Vec2::new(190.0, 96.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 16, 20));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(52, 74, 68)),
        egui::StrokeKind::Inside,
    );

    let pad_x = 10.0;
    let pad_top = 16.0;
    let pad_bot = 16.0;
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + pad_x, rect.top() + pad_top),
        Pos2::new(rect.right() - pad_x, rect.bottom() - pad_bot),
    );
    let w = inner.width();
    let h = inner.height();

    // Subtle grid
    for i in 1..4 {
        let y = inner.top() + h * (i as f32 / 4.0);
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            Stroke::new(0.6, Color32::from_gray(35)),
        );
    }

    let a_w = (0.04 + (f32::from(attack) / 127.0) * 0.24) * w;
    let d_w = (0.05 + (f32::from(decay) / 127.0) * 0.24) * w;
    let s_w = 0.20 * w;
    let r_w = (0.05 + (f32::from(release) / 127.0) * 0.23) * w;
    let s_lvl = f32::from(sustain) / 127.0;

    // AEG depth vs FEG depth from EG Balance (0=AEG max, 64=both equal, 127=FEG max)
    let bal_norm = f32::from(balance) / 127.0;
    let aeg_depth = (1.0 - (bal_norm - 0.5).max(0.0) * 2.0).clamp(0.12, 1.0);
    let feg_depth = (bal_norm * 2.0).clamp(0.0, 1.0);

    let build_pts = |scale: f32| -> Vec<Pos2> {
        let x0 = inner.left();
        let x1 = x0 + a_w;
        let x2 = x1 + d_w;
        let x3 = x2 + s_w;
        let x4 = (x3 + r_w).min(inner.right());
        let y_base = inner.bottom();
        let y_peak = y_base - h * scale;
        let y_sus = y_base - h * s_lvl * scale;
        vec![
            Pos2::new(x0, y_base),
            Pos2::new(x1, y_peak),
            Pos2::new(x2, y_sus),
            Pos2::new(x3, y_sus),
            Pos2::new(x4, y_base),
        ]
    };

    // Draw AEG envelope (emerald)
    let aeg_pts = build_pts(aeg_depth);
    painter.add(Shape::line(
        aeg_pts,
        Stroke::new(2.0, Color32::from_rgb(85, 220, 165)),
    ));

    // Draw FEG envelope (amber-cyan) when FEG > 0
    if feg_depth > 0.02 {
        let feg_pts = build_pts(feg_depth);
        painter.add(Shape::line(
            feg_pts,
            Stroke::new(1.8, Color32::from_rgb(245, 190, 80)),
        ));
    }

    painter.text(
        Pos2::new(rect.left() + 6.0, rect.top() + 3.0),
        egui::Align2::LEFT_TOP,
        format!("AEG {:3.0}%", aeg_depth * 100.0),
        egui::FontId::monospace(9.0),
        Color32::from_rgb(85, 220, 165),
    );
    painter.text(
        Pos2::new(rect.right() - 6.0, rect.top() + 3.0),
        egui::Align2::RIGHT_TOP,
        format!("FEG {:3.0}%", feg_depth * 100.0),
        egui::FontId::monospace(9.0),
        Color32::from_rgb(245, 190, 80),
    );
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - 2.0),
        egui::Align2::CENTER_BOTTOM,
        format!("A:{attack} D:{decay} S:{sustain} R:{release}"),
        egui::FontId::monospace(9.0),
        Color32::from_gray(180),
    );

    resp.on_hover_text(
        "Live Reface CS ADSR envelope showing AEG (green) and FEG (amber) depth balance",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use midi_host_core::{HostPersistedState, MidiLearnEngine};

    #[test]
    fn reface_cs_ui_controls_visible_non_overlapping_and_interactive() {
        use midi_host_core::OutboundQueue;
        use midi_host_ui::{render_host_toolbar, HostToolbarState};

        let dev = RefaceCs::new();
        let mut ui_state = RefaceCsUi::default();
        ui_state.bank_initialized = true;
        let mut persisted = HostPersistedState::for_device(&dev, RefaceCsState::default());
        let mut learn = MidiLearnEngine::default();
        let mut toolbar = HostToolbarState::for_device_slug("reface_cs");
        let mut queue = OutboundQueue::new(20);
        let mut status = String::new();
        let egui_ctx = egui::Context::default();

        // 1. Exact standalone layout (Top host toolbar + Bottom status bar + CentralPanel)
        //    at 1220x780: sidebar + ALL 4 synth sections must be visible, non-overlapping,
        //    and inside the viewport!
        let vp = Vec2::new(1220.0, 780.0);
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::Panel::top("test_cs_toolbar").show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    render_host_toolbar(ui, &dev, &mut hctx, &mut queue, &mut toolbar, |ui| {
                        ui.label("Synth Out: reface CS");
                        ui.label("Synth In: reface CS");
                        ui.label("Ctrl In: Launchkey");
                    });
                });
                egui::Panel::bottom("test_cs_status").show(ui, |ui| {
                    ui.label("Ready");
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
        }

        let r = ui_state.last_layout_rects;
        let sb = r.sidebar.expect("sidebar must render at 1220x780");
        assert!(
            sb.width() >= 200.0 && sb.width() <= 250.0,
            "sidebar must stay bounded around 240px, got {:?}",
            sb
        );
        assert!(
            r.signal_path.width() >= 700.0 && r.signal_path.left() >= sb.right(),
            "signal path must occupy main area to the right of sidebar: sb={sb:?} main={:?}",
            r.signal_path
        );
        for (name, rect) in [
            ("OSCILLATOR", r.osc),
            ("LFO", r.lfo),
            ("FILTER_EG", r.filter_eg),
            ("EFFECT", r.effect),
        ] {
            assert!(
                rect.width() >= 160.0 && rect.height() >= 120.0,
                "{name} card collapsed: {rect:?}"
            );
            assert!(
                rect.left() >= sb.right() && rect.right() <= vp.x + 1.0 && rect.bottom() <= vp.y + 1.0,
                "{name} card clipped or overlapped sidebar at 1220x780: {rect:?} (sb={sb:?})"
            );
        }
        assert!(!r.osc.shrink(1.0).intersects(r.lfo.shrink(1.0)));
        assert!(!r.filter_eg.shrink(1.0).intersects(r.effect.shrink(1.0)));
        assert!(!r.osc.shrink(1.0).intersects(r.filter_eg.shrink(1.0)));

        // 2. Interactive drag test on Cutoff knob -> must emit SetParam(Cutoff, <127)!
        let knob_center = Pos2::new(r.cutoff_knob.center().x, r.cutoff_knob.top() + 42.0);
        let mut emitted = Vec::new();
        let drag_steps = [
            (
                0.10,
                vec![
                    egui::Event::PointerMoved(knob_center),
                    egui::Event::PointerButton {
                        pos: knob_center,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (
                0.13,
                vec![egui::Event::PointerMoved(Pos2::new(
                    knob_center.x,
                    knob_center.y + 12.0,
                ))],
            ),
            (
                0.16,
                vec![egui::Event::PointerMoved(Pos2::new(
                    knob_center.x,
                    knob_center.y + 60.0,
                ))],
            ),
            (
                0.20,
                vec![egui::Event::PointerButton {
                    pos: Pos2::new(knob_center.x, knob_center.y + 60.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ];
        for (t, events) in drag_steps {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::Panel::top("test_cs_toolbar").show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    render_host_toolbar(ui, &dev, &mut hctx, &mut queue, &mut toolbar, |ui| {
                        ui.label("Synth Out: reface CS");
                        ui.label("Synth In: reface CS");
                        ui.label("Ctrl In: Launchkey");
                    });
                });
                egui::Panel::bottom("test_cs_status").show(ui, |ui| {
                    ui.label("Ready");
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    emitted.extend(hctx.pending_cmds);
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            emitted.iter().any(|c| matches!(
                c,
                RefaceCsCmd::SetParam {
                    param: RefaceCsParamId::Cutoff,
                    value
                } if *value < 127
            )),
            "dragging Cutoff knob must emit SetParam(Cutoff, <127), got {emitted:?}"
        );

        // 3. Compact viewports render cleanly without collapsing signal path
        for (w, h) in [(880.0, 620.0), (640.0, 480.0)] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
            assert!(ui_state.last_layout_rects.osc.width() >= 160.0);
            assert!(ui_state.last_layout_rects.filter_eg.width() >= 160.0);
        }
    }
}
