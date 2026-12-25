//! Dedicated `egui` 4-operator FM editor, `.syx` Library Browser, and 4x8 Bank Stager
//! for the Yamaha Reface DX.

use std::fs;
use std::path::{Path, PathBuf};

use egui::{Color32, CornerRadius, Frame, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use midi_host_core::{
    export_device_sync_syx, subdivision_ms, HostPersistedState, NoteSubdivision,
};
use midi_host_ui::{default_patches_dir, HostUiContext, SynthUi};
use serde::{Deserialize, Serialize};

use crate::data::{dx_algorithms, dx_catalog};
use crate::dx::{
    export_dx_bank_syx, parse_dx_syx_voices, DxVoicePatch, RefaceDx, RefaceDxCmd, RefaceDxParamId,
    RefaceDxState,
};
use crate::dx_viz::{format_op_freq_compact, format_time_short, rate_to_segment_seconds};
use crate::ui::browser_util::{
    detect_soundmondo_dir, filter_entries, format_count, friendly_dir_label, next_random_index,
    paint_list_row_bg, sanitize_filename, scan_patch_directory, star_toggle_button,
    AsyncPathPicker, BrowserPrefs, FolderPickerModal, LibraryEntry,
};
use crate::ui::dx_algo_graph::{render_annotated_algorithm_graph, COLOR_CARRIER, COLOR_MODULATOR};
use crate::ui::dx_env_plot::{render_overlaid_envelope_plot, DxEnvPlotConfig};
use crate::ui::dx_sideband_ruler::{render_sideband_ruler, DxSidebandRulerConfig};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DxStagedBankFile {
    slots: Vec<Option<DxVoicePatch>>,
}

/// Yamaha Reface DX `egui` editor with:
/// - Bounded left sidebar with clean `Library` browser (native OS folder picker + in-app folder modal,
///   favorites, live search, keyboard Up/Down stepping, virtualized 10k+ list, pinned 4x2 Quick Bank pads)
///   and full `Banks (4x8)` manager (audition, Store, HW Program Change A/B, Import/Export `.syx`)
/// - Header strip (10-char Voice Name, Device ID, MIDI Ch, Set Receive Ch, Onboard Memory 1-32)
/// - Tab 0: Interactive 12-algorithm vector diagrams, 4-Op compact strip, Voice Common (Pitch EG, LFO, Mode, FX1 & FX2)
/// - Tab 1: Full Operator Editor (Op 1..4 tabs, Copy Op -> Op, Freq/Detune/Feedback, Output/Vel/KSC/AMS, 4-stage Rate/Level EG + vector plot)
pub struct RefaceDxUi {
    active_tab: u8,
    receive_ch_choice: u8,
    copy_dst_op: u8,
    name_draft: String,
    last_synced_name: String,

    // Sidebar toggle, view tab (0 = Library, 1 = Banks), & Library Browser state
    show_library_sidebar: bool,
    sidebar_tab: u8,
    lib_dir: PathBuf,
    lib_entries: Vec<LibraryEntry>,
    lib_filtered: Vec<usize>,
    lib_search: String,
    favorites_only: bool,
    lib_selected_path: Option<PathBuf>,
    scroll_to_filtered_pos: Option<usize>,
    lib_initialized: bool,
    rng_state: u64,
    pending_pull_save_seq: Option<u64>,

    // Preferences, native OS pickers, and in-app folder modal
    prefs_path: PathBuf,
    prefs: BrowserPrefs,
    folder_picker: AsyncPathPicker,
    import_syx_picker: AsyncPathPicker,
    folder_modal: FolderPickerModal,

    // 4x8 Bank Stager state
    staged_banks: [Option<DxVoicePatch>; 32],
    active_stager_bank: u8,
    active_stager_slot: Option<usize>,
    stager_bank_path: PathBuf,
    stager_initialized: bool,

    // Persistent parameter-space visualizations state
    /// Draggable time cursor position (in seconds) for the overlaid 4-Op envelope plot.
    pub scrubber_time_s: f32,
    env_plot_cfg: DxEnvPlotConfig,
    sideband_ruler_cfg: DxSidebandRulerConfig,
    last_hovered_op: Option<u8>,

    #[cfg(test)]
    last_layout_rects: DxLayoutRects,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
struct DxLayoutRects {
    sidebar: Option<Rect>,
    main_area: Rect,
    first_lib_row: Rect,
    quick_pad_0: Rect,
    stager_put_slot0: Rect,
    stager_load_slot0: Rect,
    stager_hw_slot0: Rect,
    algo_card: Rect,
    algo_btn_8: Rect,
    algo_nodes: [Rect; 4],
    env_card: Rect,
    env_plot: Rect,
    env_ruler: Rect,
    env_handles: [Rect; 4],
    ruler_card: Rect,
    ruler_canvas: Rect,
    ruler_pins: [Rect; 4],
    op_strip: Rect,
    mode_lfo: Rect,
    pitch_eg: Rect,
    effects: Rect,
    op_freq_card: Rect,
    op_out_card: Rect,
    op_eg_card: Rect,
}

#[cfg(test)]
impl Default for DxLayoutRects {
    fn default() -> Self {
        Self {
            sidebar: None,
            main_area: Rect::NOTHING,
            first_lib_row: Rect::NOTHING,
            quick_pad_0: Rect::NOTHING,
            stager_put_slot0: Rect::NOTHING,
            stager_load_slot0: Rect::NOTHING,
            stager_hw_slot0: Rect::NOTHING,
            algo_card: Rect::NOTHING,
            algo_btn_8: Rect::NOTHING,
            algo_nodes: [Rect::NOTHING; 4],
            env_card: Rect::NOTHING,
            env_plot: Rect::NOTHING,
            env_ruler: Rect::NOTHING,
            env_handles: [Rect::NOTHING; 4],
            ruler_card: Rect::NOTHING,
            ruler_canvas: Rect::NOTHING,
            ruler_pins: [Rect::NOTHING; 4],
            op_strip: Rect::NOTHING,
            mode_lfo: Rect::NOTHING,
            pitch_eg: Rect::NOTHING,
            effects: Rect::NOTHING,
            op_freq_card: Rect::NOTHING,
            op_out_card: Rect::NOTHING,
            op_eg_card: Rect::NOTHING,
        }
    }
}

impl Default for RefaceDxUi {
    fn default() -> Self {
        let user_dir = default_patches_dir().join("reface_dx");
        let prefs_path = default_patches_dir().join("reface_dx_browser.json");
        let lib_dir = detect_soundmondo_dir("DX").unwrap_or(user_dir);
        let stager_bank_path = default_patches_dir().join("reface_dx_staged_banks.json");
        Self {
            active_tab: 0,
            receive_ch_choice: 0,
            copy_dst_op: 1,
            name_draft: "Init Voice".to_string(),
            last_synced_name: "Init Voice".to_string(),
            show_library_sidebar: true,
            sidebar_tab: 0,
            lib_dir,
            lib_entries: Vec::new(),
            lib_filtered: Vec::new(),
            lib_search: String::new(),
            favorites_only: false,
            lib_selected_path: None,
            scroll_to_filtered_pos: None,
            lib_initialized: false,
            rng_state: 0x5EED_D400_1234_5678,
            pending_pull_save_seq: None,
            prefs_path,
            prefs: BrowserPrefs::default(),
            folder_picker: AsyncPathPicker::default(),
            import_syx_picker: AsyncPathPicker::default(),
            folder_modal: FolderPickerModal::default(),
            staged_banks: std::array::from_fn(|_| None),
            active_stager_bank: 0,
            active_stager_slot: None,
            stager_bank_path,
            stager_initialized: false,
            scrubber_time_s: 0.25,
            env_plot_cfg: DxEnvPlotConfig::default(),
            sideband_ruler_cfg: DxSidebandRulerConfig::default(),
            last_hovered_op: None,
            #[cfg(test)]
            last_layout_rects: DxLayoutRects::default(),
        }
    }
}

impl RefaceDxUi {
    fn user_patches_dir() -> PathBuf {
        default_patches_dir().join("reface_dx")
    }

    fn is_inside_soundmondo(path: &Path) -> bool {
        detect_soundmondo_dir("DX")
            .map(|sm| path.starts_with(&sm))
            .unwrap_or(false)
    }

    fn safe_save_dir(&self) -> PathBuf {
        if Self::is_inside_soundmondo(&self.lib_dir) {
            Self::user_patches_dir()
        } else {
            self.lib_dir.clone()
        }
    }

    fn set_library_dir(&mut self, dir: PathBuf) {
        self.lib_dir = dir;
        self.prefs.record_dir(&self.lib_dir);
        self.prefs.save(&self.prefs_path);
        self.refresh_library();
    }

    fn refresh_library(&mut self) {
        self.lib_entries = scan_patch_directory(&self.lib_dir);
        self.rebuild_filter();
        self.lib_initialized = true;
    }

    fn rebuild_filter(&mut self) {
        self.lib_filtered = filter_entries(
            &self.lib_entries,
            &self.lib_search,
            self.favorites_only,
            &self.prefs.favorites,
        );
    }

    fn load_stager_bank_from_disk(&mut self) -> Result<usize, String> {
        if self.stager_bank_path.as_os_str().is_empty() {
            return Ok(0);
        }
        let txt = fs::read_to_string(&self.stager_bank_path).map_err(|e| e.to_string())?;
        let parsed: DxStagedBankFile = serde_json::from_str(&txt).map_err(|e| e.to_string())?;
        let mut count = 0usize;
        for (i, slot) in self.staged_banks.iter_mut().enumerate() {
            *slot = parsed.slots.get(i).cloned().flatten().map(|mut p| {
                p.sanitize();
                count += 1;
                p
            });
        }
        Ok(count)
    }

    fn save_stager_bank_to_disk(&self) -> Result<PathBuf, String> {
        if self.stager_bank_path.as_os_str().is_empty() {
            return Ok(PathBuf::new());
        }
        if let Some(parent) = self.stager_bank_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let payload = DxStagedBankFile {
            slots: self.staged_banks.to_vec(),
        };
        let json = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        fs::write(&self.stager_bank_path, format!("{json}\n")).map_err(|e| e.to_string())?;
        Ok(self.stager_bank_path.clone())
    }

    fn persist_stager_silently(&self) {
        if !self.stager_bank_path.as_os_str().is_empty() {
            let _ = self.save_stager_bank_to_disk();
        }
    }

    fn save_current_voice_syx(
        &mut self,
        device: &RefaceDx,
        state: &RefaceDxState,
    ) -> Result<PathBuf, String> {
        let target_dir = self.safe_save_dir();
        fs::create_dir_all(&target_dir).map_err(|e| e.to_string())?;
        let base = sanitize_filename(&state.voice_name(), "reface_dx_voice");
        let path = target_dir.join(format!("{base}.syx"));
        let bytes = export_device_sync_syx(device, state, false);
        fs::write(&path, bytes).map_err(|e| e.to_string())?;
        if target_dir == self.lib_dir {
            self.refresh_library();
        }
        Ok(path)
    }

    fn load_library_entry_voices(entry: &LibraryEntry) -> Result<Vec<DxVoicePatch>, String> {
        if entry.is_syx {
            let raw = fs::read(&entry.path).map_err(|e| e.to_string())?;
            let voices = parse_dx_syx_voices(&raw);
            if voices.is_empty() {
                return Err("No valid Reface DX SysEx voice found in file".to_string());
            }
            Ok(voices)
        } else {
            let txt = fs::read_to_string(&entry.path).map_err(|e| e.to_string())?;
            if let Ok(bank) = serde_json::from_str::<DxStagedBankFile>(&txt) {
                let voices: Vec<DxVoicePatch> = bank
                    .slots
                    .into_iter()
                    .flatten()
                    .map(|mut p| {
                        p.sanitize();
                        p
                    })
                    .collect();
                if !voices.is_empty() {
                    return Ok(voices);
                }
            }
            if let Ok(host_state) = serde_json::from_str::<HostPersistedState<RefaceDx>>(&txt) {
                let mut patch = DxVoicePatch::from_state(&host_state.device_state);
                patch.sanitize();
                return Ok(vec![patch]);
            }
            if let Ok(dev_state) = serde_json::from_str::<RefaceDxState>(&txt) {
                let mut patch = DxVoicePatch::from_state(&dev_state);
                patch.sanitize();
                return Ok(vec![patch]);
            }
            Err("Unrecognized Reface DX JSON patch format".to_string())
        }
    }

    fn apply_voice_to_edit_buffer(
        patch: &DxVoicePatch,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        ctx.push_cmd(RefaceDxCmd::LoadVoice {
            common_bytes: patch.common_bytes,
            op_bytes: patch.op_bytes,
        });
        ctx.unlatch_all();
    }

    fn load_filtered_at(
        &mut self,
        filtered_pos: usize,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        let Some(&entry_idx) = self.lib_filtered.get(filtered_pos) else {
            return;
        };
        let Some(entry) = self.lib_entries.get(entry_idx).cloned() else {
            return;
        };
        match Self::load_library_entry_voices(&entry) {
            Ok(voices) => {
                let first = &voices[0];
                Self::apply_voice_to_edit_buffer(first, ctx);
                self.lib_selected_path = Some(entry.path.clone());
                self.active_stager_slot = None;
                if voices.len() > 1 {
                    ctx.set_status(format!(
                        "Loaded \"{}\" (voice 1/{}, Algo {}) from {} - right-click to fill Banks",
                        first.name,
                        voices.len(),
                        first.algorithm_1based(),
                        entry.display_name
                    ));
                } else {
                    ctx.set_status(format!(
                        "Loaded \"{}\" (Algo {}) from {}",
                        first.name,
                        first.algorithm_1based(),
                        entry.display_name
                    ));
                }
            }
            Err(e) => ctx.set_status(format!("Load failed: {e}")),
        }
    }

    fn current_filtered_pos(&self) -> Option<usize> {
        let sel = self.lib_selected_path.as_ref()?;
        self.lib_filtered
            .iter()
            .position(|&idx| self.lib_entries.get(idx).is_some_and(|e| &e.path == sel))
    }

    fn target_stage_slot_in_active_bank(&self) -> usize {
        let base = usize::from(self.active_stager_bank.min(3)) * 8;
        for offset in 0..8 {
            if self.staged_banks[base + offset].is_none() {
                return base + offset;
            }
        }
        if let Some(sel) = self.active_stager_slot {
            if sel >= base && sel < base + 8 {
                return sel;
            }
        }
        base
    }

    fn stage_patch_at(&mut self, global_slot: usize, mut patch: DxVoicePatch) {
        if global_slot < 32 {
            patch.sanitize();
            self.staged_banks[global_slot] = Some(patch);
            self.active_stager_slot = Some(global_slot);
            self.persist_stager_silently();
        }
    }

    fn import_syx_file_into_banks(
        &mut self,
        path: &Path,
        force_all_banks: Option<bool>,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        let entry = LibraryEntry {
            path: path.to_path_buf(),
            path_key: path.to_string_lossy().into_owned(),
            display_name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_string(),
            search_key: String::new(),
            is_syx: path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("syx")),
        };
        match Self::load_library_entry_voices(&entry) {
            Ok(voices) => {
                let all_banks = force_all_banks.unwrap_or(voices.len() > 8);
                let start = if all_banks {
                    0
                } else {
                    usize::from(self.active_stager_bank.min(3)) * 8
                };
                let limit = if all_banks { 32 } else { 8 };
                let mut loaded = 0usize;
                for (i, v) in voices.into_iter().take(limit).enumerate() {
                    self.staged_banks[start + i] = Some(v);
                    loaded += 1;
                }
                self.persist_stager_silently();
                ctx.set_status(format!(
                    "Imported {loaded} voice(s) from {} into Bank Stager",
                    entry.display_name
                ));
            }
            Err(e) => ctx.set_status(format!("Import failed: {e}")),
        }
    }

    fn render_library_and_stager_sidebar(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceDx,
        ctx: &mut HostUiContext<'_, RefaceDx>,
        max_width: f32,
        body_height: f32,
    ) {
        if !self.lib_initialized {
            self.prefs = BrowserPrefs::load(&self.prefs_path);
            if let Some(last) = self.prefs.last_dir.clone() {
                if last.is_dir() {
                    self.lib_dir = last;
                }
            }
            self.refresh_library();
        }
        if !self.stager_initialized {
            self.stager_initialized = true;
            if self.stager_bank_path.is_file() {
                let _ = self.load_stager_bank_from_disk();
            }
        }

        // Poll non-blocking native OS folder & file pickers
        if let Some(picked_dir) = self.folder_picker.poll() {
            if picked_dir.is_dir() {
                self.set_library_dir(picked_dir.clone());
                ctx.set_status(format!("Opened folder: {}", picked_dir.display()));
            }
        }
        if let Some(picked_file) = self.import_syx_picker.poll() {
            self.import_syx_file_into_banks(&picked_file, None, ctx);
        }

        // Complete pending Pull+Save only when an actual hardware Bulk Dump commits.
        if let Some(armed_seq) = self.pending_pull_save_seq {
            if ctx.device_state().bulk_ingest_seq > armed_seq {
                self.pending_pull_save_seq = None;
                let st_snap = ctx.device_state().clone();
                match self.save_current_voice_syx(device, &st_snap) {
                    Ok(p) => ctx.set_status(format!(
                        "Pulled DX voice \"{}\" & saved to {}",
                        st_snap.voice_name(),
                        p.display()
                    )),
                    Err(e) => ctx.set_status(format!("Pull+Save failed: {e}")),
                }
            }
        }

        // Keyboard Up/Down patch stepping while browsing Library (when not typing in a text box)
        if self.sidebar_tab == 0
            && !self.folder_modal.open
            && !self.lib_filtered.is_empty()
            && !ui.ctx().egui_wants_keyboard_input()
        {
            let step: Option<isize> = ui.input(|i| {
                if i.key_pressed(egui::Key::ArrowDown) {
                    Some(1)
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    Some(-1)
                } else {
                    None
                }
            });
            if let Some(delta) = step {
                let count = self.lib_filtered.len();
                let next = match self.current_filtered_pos() {
                    Some(pos) if delta > 0 => (pos + 1) % count,
                    Some(pos) => (pos + count - 1) % count,
                    None if delta > 0 => 0,
                    None => count - 1,
                };
                self.load_filtered_at(next, ctx);
                self.scroll_to_filtered_pos = Some(next);
            }
        }

        let inner_w = (max_width - 22.0).max(190.0);
        let staged_total = self.staged_banks.iter().flatten().count();
        let frame_resp = section_frame(Color32::from_rgb(20, 23, 29), Color32::from_rgb(56, 68, 86))
            .show(ui, |ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);

                // ---- TOP SEGMENTED TAB BAR: Library | Banks (4x8) ----
                let tab_w = ((inner_w - 6.0) * 0.5).max(80.0);
                ui.horizontal(|ui| {
                    let lib_lbl = if self.lib_entries.is_empty() {
                        "Library".to_string()
                    } else {
                        format!("Library ({})", format_count(self.lib_entries.len()))
                    };
                    if ui
                        .add_sized(
                            Vec2::new(tab_w, 24.0),
                            egui::Button::selectable(self.sidebar_tab == 0, RichText::new(lib_lbl).strong()),
                        )
                        .clicked()
                    {
                        self.sidebar_tab = 0;
                    }
                    let banks_lbl = format!("Banks ({staged_total}/32)");
                    if ui
                        .add_sized(
                            Vec2::new(tab_w, 24.0),
                            egui::Button::selectable(self.sidebar_tab == 1, RichText::new(banks_lbl).strong()),
                        )
                        .clicked()
                    {
                        self.sidebar_tab = 1;
                    }
                });

                if self.sidebar_tab == 0 {
                    self.render_sidebar_library_tab(ui, ctx, inner_w, body_height);
                } else {
                    self.render_sidebar_banks_tab(ui, device, ctx, inner_w);
                }
            });

        #[cfg(test)]
        {
            self.last_layout_rects.sidebar = Some(frame_resp.response.rect);
        }
        let _ = frame_resp;
    }

    fn render_sidebar_library_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut HostUiContext<'_, RefaceDx>,
        inner_w: f32,
        body_height: f32,
    ) {
        let user_dir = Self::user_patches_dir();
        let folder_label = friendly_dir_label(&self.lib_dir, "DX", &user_dir);

        // ---- FOLDER SOURCE PICKER (Clean Dropdown + Native OS "Open...") ----
        let mut switch_dir: Option<PathBuf> = None;
        let mut open_in_app_modal = false;
        let mut do_rescan = false;

        ui.horizontal(|ui| {
            let combo_w = (inner_w - 66.0).max(115.0);
            ui.allocate_ui_with_layout(
                Vec2::new(combo_w, 20.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_max_width(combo_w);
                    egui::ComboBox::from_id_salt("dx_lib_folder_combo")
                        .selected_text(RichText::new(&folder_label).strong())
                        .width(combo_w)
                        .truncate()
                        .show_ui(ui, |ui| {
                            if let Some(sm) = detect_soundmondo_dir("DX") {
                                if ui
                                    .selectable_label(self.lib_dir == sm, "SoundMondo DX")
                                    .on_hover_text(sm.display().to_string())
                                    .clicked()
                                {
                                    switch_dir = Some(sm);
                                }
                            }
                            if ui
                                .selectable_label(self.lib_dir == user_dir, "My Patches")
                                .on_hover_text(user_dir.display().to_string())
                                .clicked()
                            {
                                let _ = fs::create_dir_all(&user_dir);
                                switch_dir = Some(user_dir.clone());
                            }

                            // Recent custom folders
                            let sm_opt = detect_soundmondo_dir("DX");
                            let recents: Vec<PathBuf> = self
                                .prefs
                                .recent_dirs
                                .iter()
                                .filter(|p| {
                                    p.is_dir()
                                        && **p != user_dir
                                        && sm_opt.as_ref().is_none_or(|sm| **p != *sm)
                                })
                                .cloned()
                                .collect();
                            if !recents.is_empty() {
                                ui.separator();
                                ui.label(RichText::new("Recent Folders").size(10.0).weak());
                                for recent in recents {
                                    let lbl = friendly_dir_label(&recent, "DX", &user_dir);
                                    if ui
                                        .selectable_label(self.lib_dir == recent, lbl)
                                        .on_hover_text(recent.display().to_string())
                                        .clicked()
                                    {
                                        switch_dir = Some(recent);
                                    }
                                }
                            }

                            ui.separator();
                            if ui.button("Browse Folders (In-App)...").clicked() {
                                open_in_app_modal = true;
                            }
                            if ui.button("Rescan Current Folder").clicked() {
                                do_rescan = true;
                            }
                        })
                        .response
                        .on_hover_text(self.lib_dir.display().to_string());
                },
            );

            let open_btn = ui
                .add_enabled(
                    !self.folder_picker.is_open(),
                    egui::Button::new("Open...").min_size(Vec2::new(58.0, 20.0)),
                )
                .on_hover_text("Choose any folder containing .syx or .json patches");
            if open_btn.clicked()
                && !self.folder_picker.open_folder(
                    "Choose Reface DX Patch Folder",
                    &self.lib_dir,
                    ui.ctx().clone(),
                )
            {
                open_in_app_modal = true;
            }
        });

        if let Some(dir) = switch_dir {
            self.set_library_dir(dir);
        }
        if open_in_app_modal {
            self.folder_modal.open_at(&self.lib_dir);
        }
        if do_rescan {
            self.refresh_library();
        }

        // ---- SEARCH BAR + FAVORITES FILTER ----
        ui.horizontal(|ui| {
            let clear_w = if self.lib_search.is_empty() { 0.0 } else { 22.0 };
            let search_w = (inner_w - 28.0 - clear_w).max(110.0);
            let search_resp = ui.add(
                egui::TextEdit::singleline(&mut self.lib_search)
                    .desired_width(search_w)
                    .hint_text("Search patches (e.g. rhodes, bass)..."),
            );
            if search_resp.changed() {
                self.rebuild_filter();
            }
            if !self.lib_search.is_empty()
                && ui
                    .small_button("x")
                    .on_hover_text("Clear search")
                    .clicked()
            {
                self.lib_search.clear();
                self.rebuild_filter();
            }
            let star_resp = star_toggle_button(ui, self.favorites_only, 20.0).on_hover_text(
                if self.favorites_only {
                    "Showing Favorites only (click to show all)"
                } else {
                    "Filter to starred Favorites only"
                },
            );
            if star_resp.clicked() {
                self.favorites_only = !self.favorites_only;
                self.rebuild_filter();
            }
        });

        // ---- TRANSPORT BAR (Prev / Next / Random + Readable Count) ----
        ui.horizontal(|ui| {
            let count = self.lib_filtered.len();
            if ui
                .add_enabled(count > 0, egui::Button::new("Prev").small())
                .on_hover_text("Previous patch (Up Arrow)")
                .clicked()
            {
                let next = match self.current_filtered_pos() {
                    Some(pos) => (pos + count - 1) % count,
                    None => count - 1,
                };
                self.load_filtered_at(next, ctx);
                self.scroll_to_filtered_pos = Some(next);
            }
            if ui
                .add_enabled(count > 0, egui::Button::new("Next").small())
                .on_hover_text("Next patch (Down Arrow)")
                .clicked()
            {
                let next = match self.current_filtered_pos() {
                    Some(pos) => (pos + 1) % count,
                    None => 0,
                };
                self.load_filtered_at(next, ctx);
                self.scroll_to_filtered_pos = Some(next);
            }
            if ui
                .add_enabled(count > 0, egui::Button::new("Random").small())
                .on_hover_text("Audition a random patch from the current list")
                .clicked()
            {
                if let Some(pos) = next_random_index(&mut self.rng_state, count) {
                    self.load_filtered_at(pos, ctx);
                    self.scroll_to_filtered_pos = Some(pos);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count_txt = if self.lib_filtered.len() == self.lib_entries.len() {
                    format!("{} patches", format_count(self.lib_entries.len()))
                } else {
                    format!(
                        "{} of {}",
                        format_count(self.lib_filtered.len()),
                        format_count(self.lib_entries.len())
                    )
                };
                ui.label(
                    RichText::new(count_txt)
                        .size(10.0)
                        .color(Color32::from_gray(165)),
                );
            });
        });

        // ---- VIRTUALIZED SPACIOUS PATCH LIST (24px rows) ----
        let row_h = 24.0f32;
        let list_h = (body_height - 258.0).clamp(145.0, 440.0);
        let mut clicked_filtered: Option<usize> = None;
        let mut toggle_fav_key: Option<String> = None;
        let mut stage_single_entry: Option<LibraryEntry> = None;
        let mut fill_bank_entry: Option<(LibraryEntry, bool)> = None;

        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("dx_syx_lib_scroll")
            .max_height(list_h)
            .auto_shrink([false, false]);
        if let Some(target_pos) = self.scroll_to_filtered_pos.take() {
            let offset = (target_pos as f32 * (row_h + 2.0) - list_h * 0.35).max(0.0);
            scroll = scroll.vertical_scroll_offset(offset);
        }

        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            scroll.show_rows(ui, row_h, self.lib_filtered.len(), |ui, row_range| {
                ui.set_min_width(inner_w - 14.0);
                ui.set_max_width(inner_w - 14.0);

                if self.lib_filtered.is_empty() {
                    ui.add_space(12.0);
                    let msg = if self.favorites_only {
                        "No starred favorites match.\nClick a star next to any patch to favorite it."
                    } else if !self.lib_search.is_empty() {
                        "No patches match your search."
                    } else {
                        "No .syx or .json patches found here.\nClick Open... to choose a folder."
                    };
                    ui.label(RichText::new(msg).size(11.0).weak());
                    return;
                }

                let row_w = (inner_w - 16.0).max(150.0);
                let name_w = (row_w - 50.0).max(90.0);

                for filtered_pos in row_range {
                    let entry = &self.lib_entries[self.lib_filtered[filtered_pos]];
                    let selected = self
                        .lib_selected_path
                        .as_ref()
                        .is_some_and(|p| p == &entry.path);
                    let is_fav = self.prefs.is_favorite(&entry.path_key);

                    let row_resp = ui.allocate_ui_with_layout(
                        Vec2::new(row_w, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            let full_rect = ui.max_rect();
                            let hovered = ui.rect_contains_pointer(full_rect);
                            paint_list_row_bg(
                                ui,
                                full_rect,
                                selected,
                                hovered,
                                filtered_pos % 2 == 1,
                            );

                            ui.spacing_mut().item_spacing.x = 3.0;
                            let star_r = star_toggle_button(ui, is_fav, 18.0)
                                .on_hover_text(if is_fav {
                                    "Remove Favorite"
                                } else {
                                    "Add Favorite"
                                });
                            if star_r.clicked() {
                                toggle_fav_key = Some(entry.path_key.clone());
                            }

                            let label_text = if entry.is_syx {
                                entry.display_name.clone()
                            } else {
                                format!("{} [json]", entry.display_name)
                            };
                            let name_color = if selected {
                                Color32::WHITE
                            } else {
                                Color32::from_gray(225)
                            };
                            let name_btn = ui
                                .add_sized(
                                    Vec2::new(name_w, row_h - 2.0),
                                    egui::Button::new(
                                        RichText::new(label_text).size(12.0).color(name_color),
                                    )
                                    .frame(false)
                                    .truncate(),
                                )
                                .on_hover_text(format!(
                                    "{}\nClick to audition | Right-click for bank options",
                                    entry.path.display()
                                ));
                            #[cfg(test)]
                            if filtered_pos == 0 {
                                self.last_layout_rects.first_lib_row = name_btn.rect;
                            }
                            if name_btn.clicked() {
                                clicked_filtered = Some(filtered_pos);
                            }

                            let bank_num = self.active_stager_bank + 1;
                            let stage_btn = ui
                                .add_sized(
                                    Vec2::new(20.0, 18.0),
                                    egui::Button::new(
                                        RichText::new("+")
                                            .strong()
                                            .size(11.0)
                                            .color(Color32::from_rgb(120, 225, 175)),
                                    )
                                    .fill(Color32::from_rgb(28, 42, 38)),
                                )
                                .on_hover_text(format!("Stage into Bank {bank_num} (next open slot)"));
                            if stage_btn.clicked() {
                                stage_single_entry = Some(entry.clone());
                            }

                            name_btn.context_menu(|ui| {
                                if ui.button("Audition in Edit Buffer").clicked() {
                                    clicked_filtered = Some(filtered_pos);
                                    ui.close();
                                }
                                if ui
                                    .button(if is_fav {
                                        "Remove from Favorites"
                                    } else {
                                        "Add to Favorites"
                                    })
                                    .clicked()
                                {
                                    toggle_fav_key = Some(entry.path_key.clone());
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .button(format!("Stage -> Bank {bank_num} (next open slot)"))
                                    .clicked()
                                {
                                    stage_single_entry = Some(entry.clone());
                                    ui.close();
                                }
                                if ui
                                    .button(format!("Fill Bank {bank_num} (multi-voice .syx)"))
                                    .clicked()
                                {
                                    fill_bank_entry = Some((entry.clone(), false));
                                    ui.close();
                                }
                                if ui
                                    .button("Fill All 4 Banks (up to 32 voices)")
                                    .clicked()
                                {
                                    fill_bank_entry = Some((entry.clone(), true));
                                    ui.close();
                                }
                            });
                        },
                    );
                    let _ = row_resp;
                }
            });
        });

        if let Some(key) = toggle_fav_key {
            self.prefs.toggle_favorite(&key);
            self.prefs.save(&self.prefs_path);
            if self.favorites_only {
                self.rebuild_filter();
            }
        }
        if let Some(pos) = clicked_filtered {
            self.load_filtered_at(pos, ctx);
        }
        if let Some(entry) = stage_single_entry {
            match Self::load_library_entry_voices(&entry) {
                Ok(voices) => {
                    let slot = self.target_stage_slot_in_active_bank();
                    let name = voices[0].name.clone();
                    self.stage_patch_at(slot, voices[0].clone());
                    ctx.set_status(format!(
                        "Staged \"{name}\" into Bank {}-{}",
                        (slot / 8) + 1,
                        (slot % 8) + 1
                    ));
                }
                Err(e) => ctx.set_status(format!("Stage failed: {e}")),
            }
        }
        if let Some((entry, all_banks)) = fill_bank_entry {
            self.import_syx_file_into_banks(&entry.path, Some(all_banks), ctx);
        }

        // ---- PINNED QUICK BANK PAD STRIP (4x2 pads for active bank) ----
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Bank:")
                    .strong()
                    .size(10.5)
                    .color(Color32::from_rgb(115, 225, 175)),
            );
            for b in 0u8..4u8 {
                let lbl = format!("{}", b + 1);
                if ui
                    .selectable_label(self.active_stager_bank == b, lbl)
                    .on_hover_text(format!("Switch quick pads to Bank {}", b + 1))
                    .clicked()
                {
                    self.active_stager_bank = b;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("Manage ->")
                    .on_hover_text("Open full 4x8 Bank Manager (HW A/B, Import/Export)")
                    .clicked()
                {
                    self.sidebar_tab = 1;
                }
                if ui
                    .small_button("+Cur")
                    .on_hover_text("Stage current Edit Buffer into next open slot")
                    .clicked()
                {
                    let slot = self.target_stage_slot_in_active_bank();
                    let patch = DxVoicePatch::from_state(ctx.device_state());
                    let name = patch.name.clone();
                    self.stage_patch_at(slot, patch);
                    ctx.set_status(format!(
                        "Staged \"{name}\" -> Bank {}-{}",
                        (slot / 8) + 1,
                        (slot % 8) + 1
                    ));
                }
            });
        });

        let bank_idx = usize::from(self.active_stager_bank.min(3));
        let pad_w = ((inner_w - 12.0) * 0.25).max(52.0);
        let pad_h = 24.0f32;
        for row in 0..2usize {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for col in 0..4usize {
                    let slot_in_bank = row * 4 + col;
                    let global_idx = bank_idx * 8 + slot_in_bank;
                    let bank_num = bank_idx + 1;
                    let slot_num = slot_in_bank + 1;
                    let staged = self.staged_banks[global_idx].clone();
                    let is_active = self.active_stager_slot == Some(global_idx);

                    let (pad_text, fill, stroke_col) = match &staged {
                        Some(p) => (
                            format!("{slot_num} {}", p.name),
                            if is_active {
                                Color32::from_rgb(38, 86, 70)
                            } else {
                                Color32::from_rgb(28, 42, 46)
                            },
                            if is_active {
                                Color32::from_rgb(110, 235, 185)
                            } else {
                                Color32::from_rgb(72, 145, 125)
                            },
                        ),
                        None => (
                            format!("{slot_num} -"),
                            Color32::from_rgb(22, 25, 31),
                            Color32::from_rgb(48, 55, 68),
                        ),
                    };

                    let pad_resp = ui
                        .add_sized(
                            Vec2::new(pad_w, pad_h),
                            egui::Button::new(RichText::new(pad_text).size(10.0))
                                .fill(fill)
                                .stroke(Stroke::new(1.0, stroke_col))
                                .truncate(),
                        )
                        .on_hover_text(match &staged {
                            Some(p) => format!(
                                "Bank {bank_num}-{slot_num}: {} (Algo {})\nClick to audition | Right-click for Store / HW / Clear",
                                p.name,
                                p.algorithm_1based()
                            ),
                            None => format!(
                                "Bank {bank_num}-{slot_num} (Empty)\nClick to stage current voice here"
                            ),
                        });
                    #[cfg(test)]
                    if slot_in_bank == 0 {
                        self.last_layout_rects.quick_pad_0 = pad_resp.rect;
                    }
                    if pad_resp.clicked() {
                        if let Some(patch) = &staged {
                            Self::apply_voice_to_edit_buffer(patch, ctx);
                            self.active_stager_slot = Some(global_idx);
                            ctx.set_status(format!(
                                "Auditioning Bank {bank_num}-{slot_num}: \"{}\" ([STORE] on DX saves)",
                                patch.name
                            ));
                        } else {
                            let patch = DxVoicePatch::from_state(ctx.device_state());
                            let name = patch.name.clone();
                            self.stage_patch_at(global_idx, patch);
                            ctx.set_status(format!(
                                "Staged \"{name}\" -> Bank {bank_num}-{slot_num}"
                            ));
                        }
                    }
                    pad_resp.context_menu(|ui| {
                        if let Some(patch) = &staged {
                            if ui.button("Audition in Edit Buffer").clicked() {
                                Self::apply_voice_to_edit_buffer(patch, ctx);
                                self.active_stager_slot = Some(global_idx);
                                ui.close();
                            }
                        }
                        if ui.button("Store Current Voice Here").clicked() {
                            let patch = DxVoicePatch::from_state(ctx.device_state());
                            let name = patch.name.clone();
                            self.stage_patch_at(global_idx, patch);
                            ctx.set_status(format!(
                                "Staged \"{name}\" -> Bank {bank_num}-{slot_num}"
                            ));
                            ui.close();
                        }
                        if ui
                            .button(format!("A/B Hardware Bank {bank_num}-{slot_num} (PC)"))
                            .clicked()
                        {
                            ctx.push_cmd(RefaceDxCmd::LoadPresetSlot(global_idx as u8));
                            ctx.set_status(format!(
                                "Recalled hardware Bank {bank_num}-{slot_num} (PC #{})",
                                global_idx + 1
                            ));
                            ui.close();
                        }
                        if staged.is_some() && ui.button("Clear Slot").clicked() {
                            self.staged_banks[global_idx] = None;
                            if self.active_stager_slot == Some(global_idx) {
                                self.active_stager_slot = None;
                            }
                            self.persist_stager_silently();
                            ui.close();
                        }
                    });
                }
            });
        }
    }

    fn render_sidebar_banks_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceDx,
        ctx: &mut HostUiContext<'_, RefaceDx>,
        inner_w: f32,
    ) {
        // Bank 1..4 selector row
        ui.horizontal(|ui| {
            let b_w = ((inner_w - 15.0) * 0.25).max(50.0);
            for b in 0u8..4u8 {
                let base = usize::from(b) * 8;
                let filled = self.staged_banks[base..base + 8]
                    .iter()
                    .filter(|s| s.is_some())
                    .count();
                let lbl = format!("B{} ({filled})", b + 1);
                if ui
                    .add_sized(
                        Vec2::new(b_w, 22.0),
                        egui::Button::selectable(self.active_stager_bank == b, lbl),
                    )
                    .clicked()
                {
                    self.active_stager_bank = b;
                }
            }
        });

        ui.horizontal(|ui| {
            if ui
                .button("+ Stage Current Voice")
                .on_hover_text("Put current Edit Buffer into next open slot of active bank")
                .clicked()
            {
                let slot = self.target_stage_slot_in_active_bank();
                let patch = DxVoicePatch::from_state(ctx.device_state());
                let name = patch.name.clone();
                self.stage_patch_at(slot, patch);
                ctx.set_status(format!(
                    "Staged \"{name}\" -> Bank {}-{}",
                    (slot / 8) + 1,
                    (slot % 8) + 1
                ));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let bank_idx = usize::from(self.active_stager_bank.min(3));
                let has_any = self.staged_banks[bank_idx * 8..bank_idx * 8 + 8]
                    .iter()
                    .any(|s| s.is_some());
                if ui
                    .add_enabled(has_any, egui::Button::new("Clear Bank").small())
                    .clicked()
                {
                    for s in &mut self.staged_banks[bank_idx * 8..bank_idx * 8 + 8] {
                        *s = None;
                    }
                    self.active_stager_slot = None;
                    self.persist_stager_silently();
                    ctx.set_status(format!("Cleared Bank {}", bank_idx + 1));
                }
            });
        });

        ui.separator();

        // 8 spacious slots for active bank
        let bank_idx = usize::from(self.active_stager_bank.min(3));
        let slot_btn_w = (inner_w - 114.0).max(100.0);
        for slot_in_bank in 0..8usize {
            let global_idx = bank_idx * 8 + slot_in_bank;
            let bank_num = bank_idx + 1;
            let slot_num = slot_in_bank + 1;
            let staged = self.staged_banks[global_idx].clone();
            let is_active = self.active_stager_slot == Some(global_idx);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let slot_lbl = match &staged {
                    Some(p) => format!("{bank_num}-{slot_num}  {} [A{}]", p.name, p.algorithm_1based()),
                    None => format!("{bank_num}-{slot_num}  (empty)"),
                };
                let slot_resp = ui
                    .add_sized(
                        Vec2::new(slot_btn_w, 26.0),
                        egui::Button::selectable(is_active, slot_lbl).truncate(),
                    )
                    .on_hover_text(match &staged {
                        Some(p) => format!(
                            "Click to audition \"{}\" (Algo {}) in Edit Buffer",
                            p.name,
                            p.algorithm_1based()
                        ),
                        None => "Empty slot - click or press Store to stage current voice"
                            .to_string(),
                    });
                #[cfg(test)]
                if slot_in_bank == 0 {
                    self.last_layout_rects.stager_load_slot0 = slot_resp.rect;
                }
                if slot_resp.clicked() {
                    if let Some(patch) = &staged {
                        Self::apply_voice_to_edit_buffer(patch, ctx);
                        self.active_stager_slot = Some(global_idx);
                        ctx.set_status(format!(
                            "Auditioning Bank {bank_num}-{slot_num}: \"{}\" (press [STORE] on DX to save)",
                            patch.name
                        ));
                    } else {
                        let patch = DxVoicePatch::from_state(ctx.device_state());
                        let name = patch.name.clone();
                        self.stage_patch_at(global_idx, patch);
                        ctx.set_status(format!(
                            "Staged \"{name}\" -> Bank {bank_num}-{slot_num}"
                        ));
                    }
                }

                let put_resp = ui
                    .add_sized(Vec2::new(42.0, 24.0), egui::Button::new("Store").small())
                    .on_hover_text(format!(
                        "Store current Edit Buffer voice into staged Bank {bank_num}-{slot_num}"
                    ));
                #[cfg(test)]
                if slot_in_bank == 0 {
                    self.last_layout_rects.stager_put_slot0 = put_resp.rect;
                }
                if put_resp.clicked() {
                    let patch = DxVoicePatch::from_state(ctx.device_state());
                    let name = patch.name.clone();
                    self.stage_patch_at(global_idx, patch);
                    ctx.set_status(format!(
                        "Staged \"{name}\" -> Bank {bank_num}-{slot_num}"
                    ));
                }

                let hw_resp = ui
                    .add_sized(Vec2::new(34.0, 24.0), egui::Button::new("HW").small())
                    .on_hover_text(format!(
                        "Send Program Change #{} to audition onboard DX hardware Bank {bank_num}-{slot_num}",
                        global_idx + 1
                    ));
                #[cfg(test)]
                if slot_in_bank == 0 {
                    self.last_layout_rects.stager_hw_slot0 = hw_resp.rect;
                }
                if hw_resp.clicked() {
                    ctx.push_cmd(RefaceDxCmd::LoadPresetSlot(global_idx as u8));
                    ctx.set_status(format!(
                        "Recalled hardware Bank {bank_num}-{slot_num} (PC #{})",
                        global_idx + 1
                    ));
                }

                if ui
                    .add_enabled(
                        staged.is_some(),
                        egui::Button::new("x").small().min_size(Vec2::new(22.0, 24.0)),
                    )
                    .on_hover_text("Clear staged slot")
                    .clicked()
                {
                    self.staged_banks[global_idx] = None;
                    if self.active_stager_slot == Some(global_idx) {
                        self.active_stager_slot = None;
                    }
                    self.persist_stager_silently();
                }
            });
        }

        ui.add_space(4.0);
        ui.separator();

        // Voice & Bank File Actions
        let half_w = ((inner_w - 6.0) * 0.5).max(80.0);
        ui.horizontal(|ui| {
            if ui
                .add_sized(Vec2::new(half_w, 24.0), egui::Button::new("Save Voice .syx"))
                .on_hover_text("Save current DX Edit Buffer as .syx in My Patches")
                .clicked()
            {
                let st_snap = ctx.device_state().clone();
                match self.save_current_voice_syx(device, &st_snap) {
                    Ok(p) => ctx.set_status(format!("Saved DX .syx: {}", p.display())),
                    Err(e) => ctx.set_status(format!("Save failed: {e}")),
                }
            }
            if ui
                .add_sized(Vec2::new(half_w, 24.0), egui::Button::new("Pull DX & Save"))
                .on_hover_text("Request live DX voice from hardware and save as .syx")
                .clicked()
            {
                self.pending_pull_save_seq = Some(ctx.device_state().bulk_ingest_seq);
                ctx.push_cmd(RefaceDxCmd::RequestHardwareState);
                ctx.set_status("Requested live DX voice - will auto-save on arrival...");
            }
        });

        if self.pending_pull_save_seq.is_some() {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Waiting for DX bulk dump...")
                        .size(10.5)
                        .color(Color32::from_rgb(245, 195, 75)),
                );
                if ui.small_button("Cancel").clicked() {
                    self.pending_pull_save_seq = None;
                }
            });
        }

        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !self.import_syx_picker.is_open(),
                    egui::Button::new("Import .syx...").min_size(Vec2::new(half_w, 24.0)),
                )
                .on_hover_text("Pick a single or multi-voice .syx file to load into banks")
                .clicked()
                && !self.import_syx_picker.open_syx_file(
                    "Import Reface DX .syx into Bank",
                    &self.lib_dir,
                    ui.ctx().clone(),
                )
            {
                ctx.set_status("Use Library tab -> right-click a .syx file to fill banks");
            }
            if ui
                .add_sized(Vec2::new(half_w, 24.0), egui::Button::new("Export Bank .syx"))
                .on_hover_text("Export all staged voices across Banks 1-4 as a multi-voice .syx")
                .clicked()
            {
                let bytes = export_dx_bank_syx(ctx.device_state().device_id, &self.staged_banks);
                if bytes.is_empty() {
                    ctx.set_status("Bank Stager is empty - nothing to export");
                } else {
                    let out_dir = Self::user_patches_dir();
                    let out_path = out_dir.join("reface_dx_staged_bank.syx");
                    match fs::create_dir_all(&out_dir).and_then(|()| fs::write(&out_path, &bytes)) {
                        Ok(()) => {
                            let n = self.staged_banks.iter().flatten().count();
                            ctx.set_status(format!(
                                "Exported {n} staged voices ({} B) to {}",
                                bytes.len(),
                                out_path.display()
                            ));
                        }
                        Err(e) => ctx.set_status(format!("Export failed: {e}")),
                    }
                }
            }
        });

        ui.add_space(4.0);
        ui.label(
            RichText::new("Click a slot to audition in Edit Buffer. Press [STORE] on the DX to save into hardware.")
                .size(10.0)
                .color(Color32::from_gray(150)),
        );
    }

    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, RefaceDx>) {
        let cur_name = ctx.device_state().voice_name();
        if cur_name != self.last_synced_name {
            self.name_draft = cur_name.clone();
            self.last_synced_name = cur_name;
        }
        let mut device_id = ctx.device_state().device_id;
        let mut midi_ch = ctx.device_state().midi_channel + 1;
        let preset_slot = ctx.device_state().preset_slot;

        section_frame(Color32::from_rgb(24, 27, 36), Color32::from_rgb(68, 84, 112)).show(
            ui,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Voice:").strong().color(Color32::from_gray(230)));
                    let name_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.name_draft)
                            .desired_width(115.0)
                            .char_limit(10)
                            .font(egui::TextStyle::Monospace),
                    );
                    if name_resp.changed() {
                        self.name_draft = self
                            .name_draft
                            .chars()
                            .filter(|c| c.is_ascii() && (*c as u8) >= 0x20 && (*c as u8) <= 0x7E)
                            .take(10)
                            .collect();
                        self.last_synced_name = self.name_draft.trim_end().to_string();
                        ctx.push_cmd(RefaceDxCmd::SetVoiceName(self.name_draft.clone()));
                    }

                    ui.separator();
                    ui.label("Memory:");
                    let slot_lbl = match preset_slot {
                        Some(p) => format!("Bank {}-{} (#{})", (p / 8) + 1, (p % 8) + 1, p + 1),
                        None => "Edit Buffer".to_string(),
                    };
                    egui::ComboBox::from_id_salt("dx_onboard_memory")
                        .selected_text(slot_lbl)
                        .width(126.0)
                        .show_ui(ui, |ui| {
                            for slot in 0u8..32u8 {
                                let bank = (slot / 8) + 1;
                                let num = (slot % 8) + 1;
                                let lbl = format!("Bank {bank}-{num} (PC #{})", slot + 1);
                                if ui.selectable_label(preset_slot == Some(slot), lbl).clicked() {
                                    ctx.push_cmd(RefaceDxCmd::LoadPresetSlot(slot));
                                    ctx.set_status(format!(
                                        "Sent Program Change #{} (Bank {bank}-{num})",
                                        slot + 1
                                    ));
                                }
                            }
                        });

                    ui.separator();
                    ui.label("Dev ID:");
                    if ui
                        .add(egui::DragValue::new(&mut device_id).range(0..=15))
                        .on_hover_text("Yamaha SysEx Device ID (0..15)")
                        .changed()
                    {
                        ctx.push_cmd(RefaceDxCmd::SetDeviceId(device_id));
                    }

                    ui.label("Ch:");
                    if ui
                        .add(egui::DragValue::new(&mut midi_ch).range(1..=16))
                        .changed()
                    {
                        let ch0 = midi_ch.saturating_sub(1);
                        self.receive_ch_choice = ch0;
                        ctx.push_cmd(RefaceDxCmd::SetMidiChannel(ch0));
                    }

                    let rx_lbl = if self.receive_ch_choice >= 16 {
                        "All".to_string()
                    } else {
                        format!("Ch {}", self.receive_ch_choice + 1)
                    };
                    egui::ComboBox::from_id_salt("dx_rx_ch_combo")
                        .selected_text(&rx_lbl)
                        .width(62.0)
                        .show_ui(ui, |ui| {
                            for ch in 0u8..16u8 {
                                ui.selectable_value(
                                    &mut self.receive_ch_choice,
                                    ch,
                                    format!("Ch {}", ch + 1),
                                );
                            }
                            ui.selectable_value(&mut self.receive_ch_choice, 16, "All");
                        });
                    if ui
                        .button("Set Rx Ch")
                        .on_hover_text("Send System Parameter Change (00 00 01) to Reface DX")
                        .clicked()
                    {
                        ctx.push_cmd(RefaceDxCmd::SetReceiveChannel(self.receive_ch_choice));
                        ctx.set_status(format!("Sent Reface DX Receive Channel = {rx_lbl}"));
                    }

                    ui.separator();
                    let t0 = ui.selectable_label(self.active_tab == 0, "Overview & Common");
                    let t1 = ui.selectable_label(self.active_tab == 1, "Operator Editor");
                    if t0.clicked() && self.active_tab != 0 {
                        self.active_tab = 0;
                        ctx.unlatch_context_bank();
                    }
                    if t1.clicked() && self.active_tab != 1 {
                        self.active_tab = 1;
                        ctx.unlatch_context_bank();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.toggle_value(&mut self.show_library_sidebar, "Library / Banks");
                    });
                });
            },
        );
    }

    fn render_persistent_viz_workspace(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceDx,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        let avail_w = (ui.available_width() - 12.0).max(260.0);
        let prev_hover = self.last_hovered_op;

        let (algo_out, env_out) = if avail_w >= 680.0 {
            let gap = 6.0f32;
            let left_w = ((avail_w - gap) * 0.45).clamp(300.0, 460.0);
            let right_w = (avail_w - gap - left_w).max(320.0);
            let mut a_out = Default::default();
            let mut e_out = Default::default();
            ui.horizontal_top(|ui| {
                a_out = render_annotated_algorithm_graph(ui, device, ctx, prev_hover, left_w);
                ui.add_space(gap);
                e_out = render_overlaid_envelope_plot(
                    ui,
                    device,
                    ctx,
                    &mut self.env_plot_cfg,
                    &mut self.scrubber_time_s,
                    a_out.hovered_op.or(prev_hover),
                    right_w,
                );
            });
            (a_out, e_out)
        } else {
            let a_out = render_annotated_algorithm_graph(ui, device, ctx, prev_hover, avail_w);
            ui.add_space(6.0);
            let e_out = render_overlaid_envelope_plot(
                ui,
                device,
                ctx,
                &mut self.env_plot_cfg,
                &mut self.scrubber_time_s,
                a_out.hovered_op.or(prev_hover),
                avail_w,
            );
            (a_out, e_out)
        };

        ui.add_space(6.0);
        let ruler_hover = algo_out
            .hovered_op
            .or(env_out.hovered_op)
            .or(prev_hover);
        let ruler_out = render_sideband_ruler(
            ui,
            device,
            ctx,
            &mut self.sideband_ruler_cfg,
            self.env_plot_cfg.note_hold_s,
            self.scrubber_time_s,
            ruler_hover,
            avail_w,
        );

        self.last_hovered_op = algo_out
            .hovered_op
            .or(env_out.hovered_op)
            .or(ruler_out.hovered_op);

        // Subtle animated highlight on whichever DX viz card corresponds to the touched HW control
        if let Some((touched, _)) = &ctx.last_hw_touched {
            let glow = ctx.is_recently_hw_touched(touched);
            if glow > 0.01 {
                let target_rect = match touched {
                    RefaceDxParamId::Algorithm | RefaceDxParamId::OpFeedbackLevel(_) | RefaceDxParamId::OpFeedbackType(_) => {
                        Some(algo_out.card_rect)
                    }
                    RefaceDxParamId::OpLevel(_)
                    | RefaceDxParamId::OpEgRate(_, _)
                    | RefaceDxParamId::OpEgLevel(_, _) => Some(env_out.card_rect),
                    RefaceDxParamId::OpFreqMode(_)
                    | RefaceDxParamId::OpFreqCoarse(_)
                    | RefaceDxParamId::OpFreqFine(_)
                    | RefaceDxParamId::OpDetune(_) => Some(ruler_out.card_rect),
                    _ => None,
                };
                if let Some(rect) = target_rect.filter(|r| r.is_positive()) {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(16));
                    let alpha = (glow.clamp(0.0, 1.0) * 180.0).round() as u8;
                    ui.painter().rect_stroke(
                        rect.expand(1.5),
                        CornerRadius::same(6),
                        Stroke::new(2.0, Color32::from_rgba_unmultiplied(80, 235, 175, alpha)),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        }

        #[cfg(test)]
        {
            self.last_layout_rects.algo_card = algo_out.card_rect;
            self.last_layout_rects.algo_btn_8 = algo_out.algo_thumb_rects[7];
            self.last_layout_rects.algo_nodes = algo_out.node_rects;
            self.last_layout_rects.env_card = env_out.card_rect;
            self.last_layout_rects.env_plot = env_out.plot_rect;
            self.last_layout_rects.env_ruler = env_out.ruler_rect;
            self.last_layout_rects.env_handles = env_out.handle_rects;
            self.last_layout_rects.ruler_card = ruler_out.card_rect;
            self.last_layout_rects.ruler_canvas = ruler_out.canvas_rect;
            self.last_layout_rects.ruler_pins = ruler_out.pin_rects;
        }
    }

    fn render_tab_overview(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceDx,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        let st = ctx.device_state().clone();
        let algos = dx_algorithms();
        let active_algo_idx = usize::from(st.algorithm().min(11));
        let active_algo = &algos.algorithms[active_algo_idx];
        let cat = dx_catalog();

        let fb_types = [
            st.param(RefaceDxParamId::OpFeedbackType(0)),
            st.param(RefaceDxParamId::OpFeedbackType(1)),
            st.param(RefaceDxParamId::OpFeedbackType(2)),
            st.param(RefaceDxParamId::OpFeedbackType(3)),
        ];
        let op_on = [
            st.param(RefaceDxParamId::OpEnabled(0)) != 0,
            st.param(RefaceDxParamId::OpEnabled(1)) != 0,
            st.param(RefaceDxParamId::OpEnabled(2)) != 0,
            st.param(RefaceDxParamId::OpEnabled(3)) != 0,
        ];

        // Row 1: 4-Operator Compact Strip
        let op_strip_resp = section_frame(Color32::from_rgb(23, 27, 32), Color32::from_rgb(80, 165, 130))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("4-OPERATOR MIX & QUICK ACCESS")
                            .strong()
                            .size(11.5)
                            .color(Color32::from_rgb(115, 225, 175)),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for op in 0u8..4u8 {
                            let is_carrier = active_algo.is_carrier(op + 1);
                            let enabled = op_on[usize::from(op)];
                            let border = if is_carrier {
                                COLOR_CARRIER
                            } else {
                                COLOR_MODULATOR
                            };

                            Frame::new()
                                .fill(if enabled {
                                    Color32::from_rgb(28, 33, 41)
                                } else {
                                    Color32::from_rgb(22, 22, 26)
                                })
                                .stroke(Stroke::new(1.0, border.gamma_multiply(0.75)))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            let role = if is_carrier { "CAR" } else { "MOD" };
                                            ui.label(
                                                RichText::new(format!("OP {} [{role}]", op + 1))
                                                    .strong()
                                                    .size(11.0)
                                                    .color(border),
                                            );
                                            if ui
                                                .add(
                                                    egui::Button::new(if enabled { "ON" } else { "MUTE" })
                                                        .small()
                                                        .selected(!enabled),
                                                )
                                                .on_hover_text("Toggle operator ON/OFF (audition mute)")
                                                .clicked()
                                            {
                                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                                    param: RefaceDxParamId::OpEnabled(op),
                                                    value: u8::from(!enabled),
                                                });
                                            }
                                            let is_solo = op_on
                                                .iter()
                                                .enumerate()
                                                .all(|(i, &on)| on == (i == usize::from(op)));
                                            if ui
                                                .add(
                                                    egui::Button::new("S")
                                                        .small()
                                                        .selected(is_solo),
                                                )
                                                .on_hover_text("Solo this operator (or un-solo all)")
                                                .clicked()
                                            {
                                                for other in 0u8..4u8 {
                                                    let target = if is_solo {
                                                        1u8
                                                    } else {
                                                        u8::from(other == op)
                                                    };
                                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                                        param: RefaceDxParamId::OpEnabled(other),
                                                        value: target,
                                                    });
                                                }
                                            }
                                        });

                                        let freq_str = format_op_freq_compact(
                                            st.param(RefaceDxParamId::OpFreqMode(op)),
                                            st.param(RefaceDxParamId::OpFreqCoarse(op)),
                                            st.param(RefaceDxParamId::OpFreqFine(op)),
                                        );
                                        let fb_type_str = if fb_types[usize::from(op)] == 0 {
                                            "Saw"
                                        } else {
                                            "Sq"
                                        };
                                        ui.label(
                                            RichText::new(format!("{freq_str} | FB:{fb_type_str}"))
                                                .monospace()
                                                .size(10.0)
                                                .color(Color32::from_gray(195)),
                                        );

                                        ui.horizontal(|ui| {
                                            let mut lvl = st.param(RefaceDxParamId::OpLevel(op));
                                            let lvl_txt = format!("{lvl}");
                                            if ctx.learnable_knob(
                                                ui,
                                                device,
                                                RefaceDxParamId::OpLevel(op),
                                                "Level",
                                                &mut lvl,
                                                0..=127,
                                                RefaceDxParamId::OpLevel(op).default_value(),
                                                false,
                                                border,
                                                40.0,
                                                &lvl_txt,
                                                None,
                                            ) {
                                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                                    param: RefaceDxParamId::OpLevel(op),
                                                    value: lvl,
                                                });
                                            }

                                            let mut fb = st.param(RefaceDxParamId::OpFeedbackLevel(op));
                                            let fb_txt = format!("{fb}");
                                            if ctx.learnable_knob(
                                                ui,
                                                device,
                                                RefaceDxParamId::OpFeedbackLevel(op),
                                                "FB",
                                                &mut fb,
                                                0..=127,
                                                0,
                                                false,
                                                Color32::from_rgb(245, 165, 75),
                                                40.0,
                                                &fb_txt,
                                                None,
                                            ) {
                                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                                    param: RefaceDxParamId::OpFeedbackLevel(op),
                                                    value: fb,
                                                });
                                            }
                                        });

                                        if ui.small_button(format!("Edit OP {} ->", op + 1)).clicked()
                                        {
                                            ctx.push_cmd(RefaceDxCmd::SelectActiveOp(op));
                                            self.active_tab = 1;
                                            ctx.unlatch_context_bank();
                                        }
                                    });
                                });
                        }
                    });
                });
            });
        #[cfg(test)]
        {
            self.last_layout_rects.op_strip = op_strip_resp.response.rect;
        }
        let _ = op_strip_resp;

        ui.add_space(6.0);

        // Row 3: Voice Common (Play Mode + LFO + Pitch EG + Effect 1 + Effect 2)
        let mut mode_lfo_rect = Rect::NOTHING;
        let mut pitch_eg_rect = Rect::NOTHING;
        let mut effects_rect = Rect::NOTHING;
        let wide_common = ui.available_width() >= 860.0;
        let draw_common_row = |ui: &mut egui::Ui,
                               ctx: &mut HostUiContext<'_, RefaceDx>,
                               mode_lfo_rect: &mut Rect,
                               pitch_eg_rect: &mut Rect,
                               effects_rect: &mut Rect| {
            // Play Mode & LFO
            let r_mode = section_frame(Color32::from_rgb(25, 25, 34), Color32::from_rgb(155, 115, 220))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("VOICE MODE & LFO")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(190, 160, 255)),
                        );
                        ui.add_space(4.0);

                        let mut mode = st.param(RefaceDxParamId::PartMode);
                        ui.horizontal(|ui| {
                            ui.label("Mode:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "dx_part_mode",
                                RefaceDxParamId::PartMode,
                                &mut mode,
                                &[(0, "Poly"), (1, "Mono-Full"), (2, "Mono-Legato")],
                                0,
                                110.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::PartMode,
                                    value: mode,
                                });
                            }
                        });

                        let mut wave = st.param(RefaceDxParamId::LfoWave);
                        ui.horizontal(|ui| {
                            ui.label("LFO Wave:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                "dx_lfo_wave",
                                RefaceDxParamId::LfoWave,
                                &mut wave,
                                &[
                                    (0, "Sine"),
                                    (1, "Triangle"),
                                    (2, "Saw Up"),
                                    (3, "Saw Down"),
                                    (4, "Square"),
                                    (5, "S&H 8"),
                                    (6, "S&H"),
                                ],
                                0,
                                105.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::LfoWave,
                                    value: wave,
                                });
                            }
                        });

                        ui.horizontal(|ui| {
                            let mut porta = st.param(RefaceDxParamId::PortamentoTime);
                            let p_txt = format!("{porta}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::PortamentoTime,
                                "Porta",
                                &mut porta,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(145, 195, 255),
                                40.0,
                                &p_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::PortamentoTime,
                                    value: porta,
                                });
                            }

                            let mut pb = st.param(RefaceDxParamId::PitchBendRange);
                            let pb_signed = i16::from(pb) - 64;
                            let pb_txt = format!("{pb_signed:+} st");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::PitchBendRange,
                                "PB Range",
                                &mut pb,
                                0x28..=0x58,
                                0x42,
                                true,
                                Color32::from_rgb(145, 195, 255),
                                40.0,
                                &pb_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::PitchBendRange,
                                    value: pb,
                                });
                            }

                            let mut tp = st.param(RefaceDxParamId::Transpose);
                            let tp_signed = i16::from(tp) - 64;
                            let tp_txt = format!("{tp_signed:+} st");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::Transpose,
                                "Transp",
                                &mut tp,
                                0x28..=0x58,
                                0x40,
                                true,
                                Color32::from_rgb(145, 195, 255),
                                40.0,
                                &tp_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::Transpose,
                                    value: tp,
                                });
                            }
                        });

                        ui.horizontal(|ui| {
                            for (param, lbl) in [
                                (RefaceDxParamId::LfoSpeed, "Speed"),
                                (RefaceDxParamId::LfoDelay, "Delay"),
                                (RefaceDxParamId::LfoPmd, "PMD"),
                            ] {
                                let mut v = st.param(param);
                                let txt = format!("{v}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    param,
                                    lbl,
                                    &mut v,
                                    0..=127,
                                    param.default_value(),
                                    false,
                                    Color32::from_rgb(185, 145, 255),
                                    40.0,
                                    &txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam { param, value: v });
                                }
                            }
                        });
                    });
                });
            *mode_lfo_rect = r_mode.response.rect;

            // Pitch EG section + live vector plot
            let r_peg = section_frame(Color32::from_rgb(24, 30, 30), Color32::from_rgb(80, 185, 185))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("PITCH EG")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(115, 225, 225)),
                        );
                        let rates = [
                            st.param(RefaceDxParamId::PitchEgRate(1)),
                            st.param(RefaceDxParamId::PitchEgRate(2)),
                            st.param(RefaceDxParamId::PitchEgRate(3)),
                            st.param(RefaceDxParamId::PitchEgRate(4)),
                        ];
                        let levels = [
                            st.param(RefaceDxParamId::PitchEgLevel(1)),
                            st.param(RefaceDxParamId::PitchEgLevel(2)),
                            st.param(RefaceDxParamId::PitchEgLevel(3)),
                            st.param(RefaceDxParamId::PitchEgLevel(4)),
                        ];
                        draw_rate_level_eg_plot(ui, rates, levels, true, Vec2::new(260.0, 74.0));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            for s in 1u8..=4u8 {
                                let p = RefaceDxParamId::PitchEgRate(s);
                                let mut v = st.param(p);
                                let txt = format!("{v}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p,
                                    &format!("R{s}"),
                                    &mut v,
                                    0..=127,
                                    127,
                                    false,
                                    Color32::from_rgb(95, 210, 210),
                                    36.0,
                                    &txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            for s in 1u8..=4u8 {
                                let p = RefaceDxParamId::PitchEgLevel(s);
                                let mut v = st.param(p);
                                let signed = i16::from(v) - 64;
                                let txt = format!("{signed:+}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p,
                                    &format!("L{s}"),
                                    &mut v,
                                    0x10..=0x70,
                                    0x40,
                                    true,
                                    Color32::from_rgb(240, 195, 85),
                                    36.0,
                                    &txt,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                                }
                            }
                        });
                    });
                });
            *pitch_eg_rect = r_peg.response.rect;

            // Effect 1 & Effect 2 section (bounded width so FX divider never expands horizontally)
            let r_fx = section_frame(Color32::from_rgb(32, 26, 24), Color32::from_rgb(225, 130, 75))
                .show(ui, |ui| {
                    ui.set_max_width(225.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("EFFECT 1 & EFFECT 2")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(255, 175, 115)),
                        );
                        let fx_opts: &[(u8, &str)] = &[
                            (0, "Thru (Off)"),
                            (1, "Distortion"),
                            (2, "Touch Wah"),
                            (3, "Chorus"),
                            (4, "Flanger"),
                            (5, "Phaser"),
                            (6, "Delay"),
                            (7, "Reverb"),
                        ];
                        for (slot, (t_param, p1_param, p2_param)) in [
                            (
                                RefaceDxParamId::Effect1Type,
                                RefaceDxParamId::Effect1Param1,
                                RefaceDxParamId::Effect1Param2,
                            ),
                            (
                                RefaceDxParamId::Effect2Type,
                                RefaceDxParamId::Effect2Param1,
                                RefaceDxParamId::Effect2Param2,
                            ),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let fx_t = st.param(t_param);
                            let meta = cat.effect_types.get(&fx_t.to_string());
                            let p1_lbl = meta.map_or("Param 1", |m| m.param1.as_str());
                            let p2_lbl = meta.map_or("Param 2", |m| m.param2.as_str());

                            if slot > 0 {
                                ui.add_space(4.0);
                            }
                            let mut t_val = fx_t;
                            ui.horizontal(|ui| {
                                ui.label(format!("FX {}:", slot + 1));
                                if ctx.learnable_combo(
                                    ui,
                                    device,
                                    ("dx_fx_type", slot),
                                    t_param,
                                    &mut t_val,
                                    fx_opts,
                                    0,
                                    115.0,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                        param: t_param,
                                        value: t_val,
                                    });
                                }
                            });

                            ui.horizontal(|ui| {
                                let mut v1 = st.param(p1_param);
                                let s1 = format!("{v1}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p1_param,
                                    p1_lbl,
                                    &mut v1,
                                    0..=127,
                                    64,
                                    false,
                                    Color32::from_rgb(245, 155, 90),
                                    40.0,
                                    &s1,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                        param: p1_param,
                                        value: v1,
                                    });
                                }
                                let mut v2 = st.param(p2_param);
                                let s2 = format!("{v2}");
                                if ctx.learnable_knob(
                                    ui,
                                    device,
                                    p2_param,
                                    p2_lbl,
                                    &mut v2,
                                    0..=127,
                                    64,
                                    false,
                                    Color32::from_rgb(245, 155, 90),
                                    40.0,
                                    &s2,
                                    None,
                                ) {
                                    ctx.push_cmd(RefaceDxCmd::SetParam {
                                        param: p2_param,
                                        value: v2,
                                    });
                                }
                            });

                            if fx_t == 6 {
                                let q = subdivision_ms(ctx.host_bpm, NoteSubdivision::Quarter);
                                let e = subdivision_ms(ctx.host_bpm, NoteSubdivision::Eighth);
                                ui.label(
                                    RichText::new(format!(
                                        "@{:.0} BPM: 1/4={:.0}ms  1/8={:.0}ms",
                                        ctx.host_bpm, q, e
                                    ))
                                    .monospace()
                                    .size(9.5)
                                    .color(Color32::from_rgb(245, 200, 150)),
                                );
                            }
                        }
                    });
                });
            *effects_rect = r_fx.response.rect;
        };

        if wide_common {
            ui.horizontal_top(|ui| {
                draw_common_row(
                    ui,
                    ctx,
                    &mut mode_lfo_rect,
                    &mut pitch_eg_rect,
                    &mut effects_rect,
                )
            });
        } else {
            ui.vertical(|ui| {
                draw_common_row(
                    ui,
                    ctx,
                    &mut mode_lfo_rect,
                    &mut pitch_eg_rect,
                    &mut effects_rect,
                )
            });
        }
        #[cfg(test)]
        {
            self.last_layout_rects.mode_lfo = mode_lfo_rect;
            self.last_layout_rects.pitch_eg = pitch_eg_rect;
            self.last_layout_rects.effects = effects_rect;
        }
        let _ = (mode_lfo_rect, pitch_eg_rect, effects_rect);
    }

    fn render_tab_operator(
        &mut self,
        ui: &mut egui::Ui,
        device: &RefaceDx,
        ctx: &mut HostUiContext<'_, RefaceDx>,
    ) {
        let st = ctx.device_state().clone();
        let op = st.active_op.min(3);
        let algos = dx_algorithms();
        let active_algo = &algos.algorithms[usize::from(st.algorithm().min(11))];

        // Operator selector bar + Copy Op -> Op
        section_frame(Color32::from_rgb(24, 28, 36), Color32::from_rgb(76, 136, 205)).show(
            ui,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Select Operator:").strong());
                    for idx in 0u8..4u8 {
                        let is_car = active_algo.is_carrier(idx + 1);
                        let on = st.param(RefaceDxParamId::OpEnabled(idx)) != 0;
                        let tag = if is_car { "CAR" } else { "MOD" };
                        let state_sym = if on { "ON" } else { "OFF" };
                        let lbl = format!("OP {} [{tag}|{state_sym}]", idx + 1);
                        if ui.selectable_label(op == idx, lbl).clicked() && op != idx {
                            ctx.push_cmd(RefaceDxCmd::SelectActiveOp(idx));
                            ctx.unlatch_context_bank();
                        }
                    }

                    ui.separator();
                    ui.label("Copy OP");
                    ui.label(RichText::new(format!("{}", op + 1)).strong());
                    ui.label("->");
                    if self.copy_dst_op == op {
                        self.copy_dst_op = (op + 1) % 4;
                    }
                    egui::ComboBox::from_id_salt("dx_copy_op_dst")
                        .selected_text(format!("OP {}", self.copy_dst_op + 1))
                        .width(68.0)
                        .show_ui(ui, |ui| {
                            for dst in 0u8..4u8 {
                                if dst != op {
                                    ui.selectable_value(
                                        &mut self.copy_dst_op,
                                        dst,
                                        format!("OP {}", dst + 1),
                                    );
                                }
                            }
                        });
                    if ui.button("Copy").clicked() && self.copy_dst_op != op {
                        ctx.push_cmd(RefaceDxCmd::CopyOperator {
                            src: op,
                            dst: self.copy_dst_op,
                        });
                        ctx.set_status(format!(
                            "Copied OP {} -> OP {}",
                            op + 1,
                            self.copy_dst_op + 1
                        ));
                    }
                });
            },
        );

        ui.add_space(6.0);

        // Row 1: Pitch / Frequency / Feedback + Output / Velocity / Modulation / Key Scaling
        let mut op_freq_rect = Rect::NOTHING;
        let mut op_out_rect = Rect::NOTHING;
        let wide_op = ui.available_width() >= 820.0;
        let draw_op_row = |ui: &mut egui::Ui,
                           ctx: &mut HostUiContext<'_, RefaceDx>,
                           op_freq_rect: &mut Rect,
                           op_out_rect: &mut Rect| {
            // Oscillator, Frequency & Feedback
            let r_freq = section_frame(Color32::from_rgb(24, 30, 38), Color32::from_rgb(90, 160, 235))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        let role = if active_algo.is_carrier(op + 1) {
                            "CARRIER"
                        } else {
                            "MODULATOR"
                        };
                        ui.label(
                            RichText::new(format!("OP {} ({role}) - FREQUENCY & FEEDBACK", op + 1))
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(135, 200, 255)),
                        );
                        ui.add_space(4.0);

                        let mut op_on = st.param(RefaceDxParamId::OpEnabled(op)) != 0;
                        let mut freq_mode = st.param(RefaceDxParamId::OpFreqMode(op));
                        let mut fb_type = st.param(RefaceDxParamId::OpFeedbackType(op));

                        ui.horizontal_wrapped(|ui| {
                            if ctx.learnable_checkbox(
                                ui,
                                device,
                                RefaceDxParamId::OpEnabled(op),
                                &mut op_on,
                                "OP Enabled",
                                true,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpEnabled(op),
                                    value: u8::from(op_on),
                                });
                            }

                            ui.label("Freq Mode:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_op_freq_mode", op),
                                RefaceDxParamId::OpFreqMode(op),
                                &mut freq_mode,
                                &[(0, "Ratio"), (1, "Fixed (Hz)")],
                                0,
                                92.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFreqMode(op),
                                    value: freq_mode,
                                });
                            }

                            ui.label("FB Wave:");
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_op_fb_type", op),
                                RefaceDxParamId::OpFeedbackType(op),
                                &mut fb_type,
                                &[(0, "Sawtooth"), (1, "Square")],
                                0,
                                88.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFeedbackType(op),
                                    value: fb_type,
                                });
                            }
                        });

                        let coarse = st.param(RefaceDxParamId::OpFreqCoarse(op));
                        let fine = st.param(RefaceDxParamId::OpFreqFine(op));
                        ui.label(
                            RichText::new(format!(
                                "Effective Frequency: {}",
                                format_op_freq_compact(freq_mode, coarse, fine)
                            ))
                            .monospace()
                            .size(11.0)
                            .color(Color32::from_rgb(175, 225, 255)),
                        );

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let mut c_val = coarse;
                            let c_txt = if freq_mode == 0 && c_val == 0 {
                                "0.5x".to_string()
                            } else {
                                format!("{c_val}")
                            };
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpFreqCoarse(op),
                                "Coarse",
                                &mut c_val,
                                0..=31,
                                1,
                                false,
                                Color32::from_rgb(95, 185, 255),
                                46.0,
                                &c_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFreqCoarse(op),
                                    value: c_val,
                                });
                            }

                            let mut f_val = fine;
                            let f_txt = format!(".{f_val:02}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpFreqFine(op),
                                "Fine",
                                &mut f_val,
                                0..=99,
                                0,
                                false,
                                Color32::from_rgb(95, 185, 255),
                                46.0,
                                &f_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFreqFine(op),
                                    value: f_val,
                                });
                            }

                            let mut dt = st.param(RefaceDxParamId::OpDetune(op));
                            let dt_signed = i16::from(dt) - 64;
                            let dt_txt = format!("{dt_signed:+}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpDetune(op),
                                "Detune",
                                &mut dt,
                                0..=127,
                                0x40,
                                true,
                                Color32::from_rgb(140, 210, 255),
                                46.0,
                                &dt_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpDetune(op),
                                    value: dt,
                                });
                            }

                            let mut fb = st.param(RefaceDxParamId::OpFeedbackLevel(op));
                            let fb_txt = format!("{fb}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpFeedbackLevel(op),
                                "Feedback",
                                &mut fb,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(245, 165, 75),
                                46.0,
                                &fb_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpFeedbackLevel(op),
                                    value: fb,
                                });
                            }
                        });
                    });
                });
            *op_freq_rect = r_freq.response.rect;

            // Output, Velocity, AMS, Key Scaling
            let r_out = section_frame(Color32::from_rgb(24, 30, 28), Color32::from_rgb(80, 185, 145))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("OUTPUT, VELOCITY, MODULATION & KEY SCALING")
                                .strong()
                                .size(11.5)
                                .color(Color32::from_rgb(115, 225, 175)),
                        );
                        ui.add_space(4.0);

                        ui.horizontal(|ui| {
                            let mut lvl = st.param(RefaceDxParamId::OpLevel(op));
                            let lvl_txt = format!("{lvl}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpLevel(op),
                                "Level",
                                &mut lvl,
                                0..=127,
                                RefaceDxParamId::OpLevel(op).default_value(),
                                false,
                                Color32::from_rgb(90, 220, 165),
                                46.0,
                                &lvl_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpLevel(op),
                                    value: lvl,
                                });
                            }

                            let mut vel = st.param(RefaceDxParamId::OpVelSens(op));
                            let vel_txt = format!("{vel}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpVelSens(op),
                                "Vel Sens",
                                &mut vel,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(120, 210, 180),
                                46.0,
                                &vel_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpVelSens(op),
                                    value: vel,
                                });
                            }

                            let mut amd = st.param(RefaceDxParamId::OpLfoAmd(op));
                            let amd_txt = format!("{amd}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpLfoAmd(op),
                                "AMS (AMD)",
                                &mut amd,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(185, 145, 255),
                                46.0,
                                &amd_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpLfoAmd(op),
                                    value: amd,
                                });
                            }

                            let mut kscr = st.param(RefaceDxParamId::OpKscRate(op));
                            let kscr_txt = format!("{kscr}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                RefaceDxParamId::OpKscRate(op),
                                "KSC-R",
                                &mut kscr,
                                0..=127,
                                0,
                                false,
                                Color32::from_rgb(130, 195, 235),
                                46.0,
                                &kscr_txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscRate(op),
                                    value: kscr,
                                });
                            }
                        });

                        ui.horizontal_wrapped(|ui| {
                            let mut pmd_on = st.param(RefaceDxParamId::OpLfoPmdOn(op)) != 0;
                            if ctx.learnable_checkbox(
                                ui,
                                device,
                                RefaceDxParamId::OpLfoPmdOn(op),
                                &mut pmd_on,
                                "LFO PMD On",
                                true,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpLfoPmdOn(op),
                                    value: u8::from(pmd_on),
                                });
                            }
                            let mut peg_on = st.param(RefaceDxParamId::OpPegOn(op)) != 0;
                            if ctx.learnable_checkbox(
                                ui,
                                device,
                                RefaceDxParamId::OpPegOn(op),
                                &mut peg_on,
                                "Pitch EG On",
                                true,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpPegOn(op),
                                    value: u8::from(peg_on),
                                });
                            }
                        });

                        let curve_opts: &[(u8, &str)] =
                            &[(0, "-LIN"), (1, "-EXP"), (2, "+EXP"), (3, "+LIN")];
                        ui.horizontal_wrapped(|ui| {
                            ui.label("KSC L:");
                            let mut ld = st.param(RefaceDxParamId::OpKscLeftDepth(op));
                            if ctx.learnable_drag(
                                ui,
                                device,
                                RefaceDxParamId::OpKscLeftDepth(op),
                                &mut ld,
                                0..=127,
                                0,
                                0.5,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscLeftDepth(op),
                                    value: ld,
                                });
                            }
                            let mut lc = st.param(RefaceDxParamId::OpKscLeftCurve(op));
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_ksc_lc", op),
                                RefaceDxParamId::OpKscLeftCurve(op),
                                &mut lc,
                                curve_opts,
                                0,
                                68.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscLeftCurve(op),
                                    value: lc,
                                });
                            }

                            ui.label("R:");
                            let mut rd = st.param(RefaceDxParamId::OpKscRightDepth(op));
                            if ctx.learnable_drag(
                                ui,
                                device,
                                RefaceDxParamId::OpKscRightDepth(op),
                                &mut rd,
                                0..=127,
                                0,
                                0.5,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscRightDepth(op),
                                    value: rd,
                                });
                            }
                            let mut rc = st.param(RefaceDxParamId::OpKscRightCurve(op));
                            if ctx.learnable_combo(
                                ui,
                                device,
                                ("dx_ksc_rc", op),
                                RefaceDxParamId::OpKscRightCurve(op),
                                &mut rc,
                                curve_opts,
                                0,
                                68.0,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam {
                                    param: RefaceDxParamId::OpKscRightCurve(op),
                                    value: rc,
                                });
                            }
                        });
                    });
                });
            *op_out_rect = r_out.response.rect;
        };

        if wide_op {
            ui.horizontal_top(|ui| draw_op_row(ui, ctx, &mut op_freq_rect, &mut op_out_rect));
        } else {
            ui.vertical(|ui| draw_op_row(ui, ctx, &mut op_freq_rect, &mut op_out_rect));
        }

        ui.add_space(6.0);

        // Row 2: 4-Stage Rate/Level Operator EG knobs (plotted interactively in the persistent upper workspace)
        let eg_resp = section_frame(Color32::from_rgb(24, 28, 34), Color32::from_rgb(80, 195, 165))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(format!("OP {} - 4-STAGE RATE / LEVEL ENVELOPE GENERATOR", op + 1))
                            .strong()
                            .size(11.5)
                            .color(Color32::from_rgb(115, 230, 195)),
                    );
                    ui.add_space(4.0);

                    let levels = [
                        f32::from(st.param(RefaceDxParamId::OpEgLevel(op, 1))),
                        f32::from(st.param(RefaceDxParamId::OpEgLevel(op, 2))),
                        f32::from(st.param(RefaceDxParamId::OpEgLevel(op, 3))),
                        f32::from(st.param(RefaceDxParamId::OpEgLevel(op, 4))),
                    ];
                    let deltas = [
                        levels[0] - levels[3],
                        levels[1] - levels[0],
                        levels[2] - levels[1],
                        levels[3] - levels[2],
                    ];

                    ui.horizontal_wrapped(|ui| {
                        for s in 1u8..=4u8 {
                            let p = RefaceDxParamId::OpEgRate(op, s);
                            let mut v = st.param(p);
                            let seg_s = rate_to_segment_seconds(v, deltas[usize::from(s - 1)]);
                            let txt = format!("{v} ({})", format_time_short(seg_s));
                            if ctx.learnable_knob(
                                ui,
                                device,
                                p,
                                &format!("Rate {s}"),
                                &mut v,
                                0..=127,
                                p.default_value(),
                                false,
                                Color32::from_rgb(90, 220, 175),
                                42.0,
                                &txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                            }
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        for s in 1u8..=4u8 {
                            let p = RefaceDxParamId::OpEgLevel(op, s);
                            let mut v = st.param(p);
                            let txt = format!("{v}");
                            if ctx.learnable_knob(
                                ui,
                                device,
                                p,
                                &format!("Level {s}"),
                                &mut v,
                                0..=127,
                                p.default_value(),
                                false,
                                Color32::from_rgb(245, 195, 85),
                                42.0,
                                &txt,
                                None,
                            ) {
                                ctx.push_cmd(RefaceDxCmd::SetParam { param: p, value: v });
                            }
                        }
                    });
                });
            });
        #[cfg(test)]
        {
            self.last_layout_rects.op_freq_card = op_freq_rect;
            self.last_layout_rects.op_out_card = op_out_rect;
            self.last_layout_rects.op_eg_card = eg_resp.response.rect;
        }
        let _ = (op_freq_rect, op_out_rect, eg_resp);
    }
}

impl SynthUi<RefaceDx> for RefaceDxUi {
    fn active_tab_id(&self) -> u8 {
        self.active_tab
    }

    fn ui(&mut self, ui: &mut egui::Ui, device: &RefaceDx, ctx: &mut HostUiContext<'_, RefaceDx>) {
        #[cfg(test)]
        {
            self.last_layout_rects = DxLayoutRects::default();
        }
        self.render_header(ui, ctx);
        ctx.active_tab_id = self.active_tab;
        ui.add_space(6.0);

        let avail = ui.available_size();
        if self.show_library_sidebar && avail.x >= 860.0 {
            let sidebar_w = 290.0f32;
            let main_w = (avail.x - sidebar_w - 8.0).max(200.0);
            let body_h = avail.y.max(260.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(sidebar_w, body_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.set_min_width(sidebar_w);
                        ui.set_max_width(sidebar_w);
                        self.render_library_and_stager_sidebar(ui, device, ctx, sidebar_w, body_h);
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
                            .id_salt(("dx_tab_scroll", self.active_tab))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                self.render_persistent_viz_workspace(ui, device, ctx);
                                ui.add_space(6.0);
                                match self.active_tab {
                                    0 => self.render_tab_overview(ui, device, ctx),
                                    _ => self.render_tab_operator(ui, device, ctx),
                                }
                            });
                    },
                );
                #[cfg(test)]
                {
                    self.last_layout_rects.main_area = main_resp.response.rect;
                }
                let _ = main_resp;
            });
        } else {
            let full_w = avail.x.max(200.0);
            let main_resp = egui::ScrollArea::both()
                .id_salt(("dx_tab_scroll_compact", self.active_tab))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.render_persistent_viz_workspace(ui, device, ctx);
                    ui.add_space(6.0);
                    match self.active_tab {
                        0 => self.render_tab_overview(ui, device, ctx),
                        _ => self.render_tab_operator(ui, device, ctx),
                    }
                    if self.show_library_sidebar {
                        ui.add_space(8.0);
                        self.render_library_and_stager_sidebar(ui, device, ctx, full_w, 480.0);
                    }
                });
            #[cfg(test)]
            {
                self.last_layout_rects.main_area = main_resp.inner_rect;
            }
            let _ = main_resp;
        }

        // In-app Folder Picker modal (when opened from dropdown or fallback)
        if let Some(chosen) = self.folder_modal.show(
            ui.ctx(),
            "dx_folder_picker_modal",
            "Choose Reface DX Patch Folder",
            "DX",
            &Self::user_patches_dir(),
        ) {
            self.set_library_dir(chosen.clone());
            ctx.set_status(format!("Opened folder: {}", chosen.display()));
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

fn draw_rate_level_eg_plot(
    ui: &mut egui::Ui,
    rates: [u8; 4],
    levels: [u8; 4],
    bipolar_pitch: bool,
    size: Vec2,
) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(13, 16, 20));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_rgb(56, 76, 82)),
        egui::StrokeKind::Inside,
    );

    let pad_x = 12.0;
    let pad_y = 14.0;
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + pad_x, rect.top() + pad_y),
        Pos2::new(rect.right() - pad_x, rect.bottom() - pad_y),
    );
    let w = inner.width();
    let h = inner.height();

    if bipolar_pitch {
        let mid_y = inner.center().y;
        painter.line_segment(
            [Pos2::new(inner.left(), mid_y), Pos2::new(inner.right(), mid_y)],
            Stroke::new(0.8, Color32::from_gray(65)),
        );
    } else {
        for i in 1..4 {
            let y = inner.top() + h * (i as f32 / 4.0);
            painter.line_segment(
                [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
                Stroke::new(0.6, Color32::from_gray(35)),
            );
        }
    }

    let lvl_to_y = |raw: u8| -> f32 {
        let norm = if bipolar_pitch {
            (f32::from(raw.clamp(0x10, 0x70) - 0x10) / 96.0).clamp(0.0, 1.0)
        } else {
            (f32::from(raw.min(127)) / 127.0).clamp(0.0, 1.0)
        };
        inner.bottom() - norm * h
    };

    // Higher Yamaha DX rate = faster transition (shorter segment width)
    let seg_w = |rate: u8| -> f32 {
        let slowness = 1.0 - (f32::from(rate.min(127)) / 127.0);
        (0.04 + slowness * 0.19) * w
    };

    let y0 = lvl_to_y(levels[3]); // Yamaha DX EG starts from L4!
    let x0 = inner.left();
    let x1 = x0 + seg_w(rates[0]);
    let x2 = x1 + seg_w(rates[1]);
    let x3 = x2 + seg_w(rates[2]);
    let x_hold = (x3 + 0.14 * w).min(inner.right() - 0.08 * w);
    let x4 = (x_hold + seg_w(rates[3])).min(inner.right());

    let pts = vec![
        Pos2::new(x0, y0),
        Pos2::new(x1, lvl_to_y(levels[0])),
        Pos2::new(x2, lvl_to_y(levels[1])),
        Pos2::new(x3, lvl_to_y(levels[2])),
        Pos2::new(x_hold, lvl_to_y(levels[2])),
        Pos2::new(x4, lvl_to_y(levels[3])),
    ];

    let line_col = if bipolar_pitch {
        Color32::from_rgb(100, 215, 225)
    } else {
        Color32::from_rgb(90, 225, 175)
    };
    painter.add(Shape::line(pts.clone(), Stroke::new(2.0, line_col)));

    // Key-off dashed marker at x_hold
    painter.line_segment(
        [Pos2::new(x_hold, inner.top()), Pos2::new(x_hold, inner.bottom())],
        Stroke::new(0.8, Color32::from_rgba_unmultiplied(245, 195, 85, 130)),
    );

    // Stage vertex dots
    for &p in &pts[1..=3] {
        painter.circle_filled(p, 2.8, Color32::from_rgb(245, 200, 90));
    }
    painter.circle_filled(pts[5], 2.8, Color32::from_rgb(245, 200, 90));

    resp.on_hover_text("4-Stage Yamaha DX Rate/Level EG (starts at L4 -> R1/L1 -> R2/L2 -> R3/L3 hold -> Key-Off R4/L4)");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dx::RefaceDxState;
    use midi_host_core::{HostPersistedState, MidiLearnEngine, OutboundQueue};
    use midi_host_ui::{render_host_toolbar, HostToolbarState};

    #[allow(clippy::too_many_arguments)]
    fn click_point(
        egui_ctx: &egui::Context,
        vp: Vec2,
        pos: Pos2,
        ui_state: &mut RefaceDxUi,
        dev: &RefaceDx,
        persisted: &mut HostPersistedState<RefaceDx>,
        learn: &mut MidiLearnEngine<RefaceDxParamId>,
        status: &mut String,
        tab: u8,
    ) -> Vec<RefaceDxCmd> {
        let mut emitted = Vec::new();
        for (t, events) in [
            (
                0.10,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (
                0.15,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(persisted, learn, tab, status);
                    ui_state.ui(ui, dev, &mut hctx);
                    emitted.extend(hctx.pending_cmds);
                });
            });
            out.textures_delta.clear();
        }
        emitted
    }

    #[test]
    fn reface_dx_ui_controls_visible_non_overlapping_and_interactive() {
        let dev = RefaceDx::new();
        let mut ui_state = RefaceDxUi {
            lib_initialized: true,
            stager_initialized: true,
            stager_bank_path: PathBuf::new(),
            prefs_path: PathBuf::new(),
            ..Default::default()
        };

        // Populate a temporary .syx voice file to exercise the Library Browser + Bank Stager.
        let tmp_dir = std::env::temp_dir().join(format!(
            "soundeasel_dx_ui_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).unwrap();
        let mut sample_st = RefaceDxState::default();
        sample_st.common_bytes[0..10].copy_from_slice(b"GlassEP   ");
        sample_st.common_bytes[0x10] = 4; // ALGO 5
        sample_st.op_bytes[1][0x12] = 96;
        let sample_syx = export_device_sync_syx(&dev, &sample_st, false);
        assert_eq!(sample_syx.len(), 241);
        fs::write(tmp_dir.join("DX-00000042-Glass_EP.syx"), &sample_syx).unwrap();
        ui_state.lib_dir = tmp_dir.clone();
        ui_state.refresh_library();
        assert_eq!(ui_state.lib_entries.len(), 1);
        assert_eq!(ui_state.lib_entries[0].display_name, "Glass EP (#42)");

        let mut persisted = HostPersistedState::for_device(&dev, RefaceDxState::default());
        let mut learn = MidiLearnEngine::default();
        let mut toolbar = HostToolbarState::for_device_slug("reface_dx");
        let mut queue = OutboundQueue::new(20);
        let mut status = String::new();
        let egui_ctx = egui::Context::default();
        let vp = Vec2::new(1220.0, 780.0);

        // 1. Full standalone layout (Top toolbar + Bottom status + Sidebar + Tab 0)
        ui_state.active_tab = 0;
        ui_state.sidebar_tab = 0;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::Panel::top("test_dx_toolbar").show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    render_host_toolbar(ui, &dev, &mut hctx, &mut queue, &mut toolbar, |ui| {
                        ui.label("Synth Out: reface DX");
                        ui.label("Synth In: reface DX");
                    });
                });
                egui::Panel::bottom("test_dx_status").show(ui, |ui| {
                    ui.label("Ready");
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
        }

        let r0 = ui_state.last_layout_rects;
        let sb = r0.sidebar.expect("DX sidebar must render at 1220x780");
        assert!(
            sb.width() >= 265.0 && sb.width() <= 305.0 && sb.bottom() <= vp.y + 1.0,
            "DX sidebar must stay bounded around 290px and within viewport height, got {sb:?}"
        );
        assert!(
            r0.main_area.width() >= 800.0 && r0.main_area.left() >= sb.right(),
            "DX main area must sit to the right of sidebar: sb={sb:?} main={:?}",
            r0.main_area
        );
        for (name, rect) in [
            ("ALGO_CARD", r0.algo_card),
            ("OP_STRIP", r0.op_strip),
            ("MODE_LFO", r0.mode_lfo),
            ("PITCH_EG", r0.pitch_eg),
            ("EFFECTS", r0.effects),
        ] {
            assert!(
                rect.width() >= 180.0 && rect.height() >= 120.0,
                "{name} collapsed: {rect:?}"
            );
            assert!(
                rect.left() >= sb.right() && rect.right() <= vp.x + 1.0,
                "{name} overlapped sidebar or overflowed 1220px viewport: {rect:?} (sb={sb:?})"
            );
        }
        assert!(!r0.mode_lfo.shrink(1.0).intersects(r0.pitch_eg.shrink(1.0)));
        assert!(!r0.pitch_eg.shrink(1.0).intersects(r0.effects.shrink(1.0)));

        // Re-render plain CentralPanel on Library tab to get exact click coordinates
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
        }
        let r_click = ui_state.last_layout_rects;

        // 2. Click Algorithm 8 diagram card -> must emit SetAlgorithm(7)
        let emitted_algo = click_point(
            &egui_ctx,
            vp,
            r_click.algo_btn_8.center(),
            &mut ui_state,
            &dev,
            &mut persisted,
            &mut learn,
            &mut status,
            0,
        );
        assert!(
            emitted_algo.contains(&RefaceDxCmd::SetAlgorithm(7)),
            "clicking ALGO 8 diagram must emit SetAlgorithm(7), got {emitted_algo:?}"
        );

        // 3. Click Library .syx entry -> must emit LoadVoice matching GlassEP
        let emitted_lib = click_point(
            &egui_ctx,
            vp,
            r_click.first_lib_row.center(),
            &mut ui_state,
            &dev,
            &mut persisted,
            &mut learn,
            &mut status,
            0,
        );
        assert!(
            emitted_lib.iter().any(|c| matches!(
                c,
                RefaceDxCmd::LoadVoice { common_bytes, op_bytes }
                    if common_bytes == &sample_st.common_bytes && op_bytes == &sample_st.op_bytes
            )),
            "clicking .syx library row must emit LoadVoice, got {emitted_lib:?}"
        );
        // Apply that voice into state so Bank Stager captures GlassEP
        persisted.device_state.common_bytes = sample_st.common_bytes;
        persisted.device_state.op_bytes = sample_st.op_bytes;

        // 4. Click empty Quick Bank Pad 1 in Library view -> stages GlassEP into slot 0
        let _ = click_point(
            &egui_ctx,
            vp,
            r_click.quick_pad_0.center(),
            &mut ui_state,
            &dev,
            &mut persisted,
            &mut learn,
            &mut status,
            0,
        );
        assert_eq!(
            ui_state.staged_banks[0].as_ref().map(|p| p.name.as_str()),
            Some("GlassEP")
        );

        // 5. Switch to Banks (4x8) tab and verify bounded layout + Store / Audition / HW
        ui_state.sidebar_tab = 1;
        ui_state.staged_banks[0] = None;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
        }
        let r_banks = ui_state.last_layout_rects;
        let sb_banks = r_banks.sidebar.expect("DX Banks tab sidebar must render");
        assert!(
            sb_banks.width() >= 265.0 && sb_banks.width() <= 305.0 && sb_banks.bottom() <= vp.y + 1.0,
            "DX Banks tab sidebar must stay bounded, got {sb_banks:?}"
        );

        let _ = click_point(
            &egui_ctx,
            vp,
            r_banks.stager_put_slot0.center(),
            &mut ui_state,
            &dev,
            &mut persisted,
            &mut learn,
            &mut status,
            0,
        );
        assert_eq!(
            ui_state.staged_banks[0].as_ref().map(|p| p.name.as_str()),
            Some("GlassEP")
        );

        let emitted_stage_load = click_point(
            &egui_ctx,
            vp,
            r_banks.stager_load_slot0.center(),
            &mut ui_state,
            &dev,
            &mut persisted,
            &mut learn,
            &mut status,
            0,
        );
        assert!(
            emitted_stage_load.iter().any(|c| matches!(
                c,
                RefaceDxCmd::LoadVoice { common_bytes, .. } if common_bytes == &sample_st.common_bytes
            )),
            "clicking staged bank slot must emit LoadVoice, got {emitted_stage_load:?}"
        );

        let emitted_hw = click_point(
            &egui_ctx,
            vp,
            r_banks.stager_hw_slot0.center(),
            &mut ui_state,
            &dev,
            &mut persisted,
            &mut learn,
            &mut status,
            0,
        );
        assert!(
            emitted_hw.contains(&RefaceDxCmd::LoadPresetSlot(0)),
            "clicking HW button on slot 1-1 must emit LoadPresetSlot(0), got {emitted_hw:?}"
        );

        // 7. Tab 1 layout verification across viewports (including persistent upper visualizations)
        ui_state.active_tab = 1;
        for (w, h) in [(1220.0, 780.0), (880.0, 620.0), (640.0, 480.0)] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 1, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
            let r1 = ui_state.last_layout_rects;
            assert!(
                r1.algo_card.width() >= 250.0 && r1.algo_card.height() >= 250.0,
                "Algorithm Graph must stay persistently visible on Tab 1 at {w}x{h}: {:?}",
                r1.algo_card
            );
            assert!(
                r1.env_card.width() >= 250.0 && r1.env_card.height() >= 250.0,
                "4-Op Envelope Plot must stay persistently visible on Tab 1 at {w}x{h}: {:?}",
                r1.env_card
            );
            assert!(
                r1.ruler_card.width() >= 250.0 && r1.ruler_card.height() >= 130.0,
                "Ratio & Sideband Ruler must stay persistently visible on Tab 1 at {w}x{h}: {:?}",
                r1.ruler_card
            );
            assert!(!r1.algo_card.shrink(1.0).intersects(r1.env_card.shrink(1.0)));
            assert!(!r1.algo_card.shrink(1.0).intersects(r1.ruler_card.shrink(1.0)));
            assert!(!r1.env_card.shrink(1.0).intersects(r1.ruler_card.shrink(1.0)));
            assert!(r1.op_freq_card.width() >= 250.0);
            assert!(r1.op_out_card.width() >= 250.0);
            assert!(r1.op_eg_card.width() >= 300.0);
            assert!(!r1.op_freq_card.shrink(1.0).intersects(r1.op_out_card.shrink(1.0)));
        }

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn reface_dx_viz_workspace_handles_node_click_drag_envelope_handles_and_scrubber() {
        let dev = RefaceDx::new();
        let mut ui_state = RefaceDxUi {
            show_library_sidebar: false,
            lib_initialized: true,
            stager_initialized: true,
            stager_bank_path: PathBuf::new(),
            prefs_path: PathBuf::new(),
            ..Default::default()
        };

        let mut st = RefaceDxState::default();
        // Set OP 1 with distinct attack/decay/sustain/release so handles are well-separated
        st.set_param(RefaceDxParamId::OpLevel(0), 100);
        st.set_param(RefaceDxParamId::OpLevel(1), 64);
        st.set_param(RefaceDxParamId::OpEgRate(0, 1), 64);
        st.set_param(RefaceDxParamId::OpEgRate(0, 2), 48);
        st.set_param(RefaceDxParamId::OpEgRate(0, 3), 40);
        st.set_param(RefaceDxParamId::OpEgRate(0, 4), 56);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 1), 120);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 2), 90);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 3), 65);
        st.set_param(RefaceDxParamId::OpEgLevel(0, 4), 0);

        let mut persisted = HostPersistedState::for_device(&dev, st);
        let mut learn = MidiLearnEngine::default();
        let mut status = String::new();
        let egui_ctx = egui::Context::default();
        let vp = Vec2::new(1120.0, 760.0);

        // Prime layout rects
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
        }
        let rects = ui_state.last_layout_rects;
        assert!(!rects.algo_card.shrink(1.0).intersects(rects.env_card.shrink(1.0)));

        // 1. Click OP 2 node -> emits SelectActiveOp(1) & unlatches context bank
        let op2_center = rects.algo_nodes[1].center();
        let mut unlatched_bank = false;
        let mut emitted = Vec::new();
        for (t, events) in [
            (
                0.10,
                vec![
                    egui::Event::PointerMoved(op2_center),
                    egui::Event::PointerButton {
                        pos: op2_center,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (
                0.15,
                vec![egui::Event::PointerButton {
                    pos: op2_center,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    emitted.extend(hctx.pending_cmds);
                    unlatched_bank |= hctx.unlatched_context_bank;
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            emitted.contains(&RefaceDxCmd::SelectActiveOp(1)),
            "clicking OP 2 node must emit SelectActiveOp(1), got {emitted:?}"
        );
        assert!(
            unlatched_bank,
            "clicking OP 2 node must unlatch context bank"
        );

        // 2. Vertically drag OP 2 node upward -> increases OpLevel(1) and unlatches OpLevel(1)
        let mut drag_cmds = Vec::new();
        let mut drag_unlatched = Vec::new();
        for (t, events) in [
            (
                0.20,
                vec![
                    egui::Event::PointerMoved(op2_center),
                    egui::Event::PointerButton {
                        pos: op2_center,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (
                0.25,
                vec![egui::Event::PointerMoved(Pos2::new(
                    op2_center.x,
                    op2_center.y - 40.0,
                ))],
            ),
            (
                0.30,
                vec![egui::Event::PointerButton {
                    pos: Pos2::new(op2_center.x, op2_center.y - 40.0),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    drag_cmds.extend(hctx.pending_cmds);
                    drag_unlatched.extend(hctx.unlatched_params);
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            drag_cmds.iter().any(|c| matches!(
                c,
                RefaceDxCmd::SetParam {
                    param: RefaceDxParamId::OpLevel(1),
                    value
                } if *value > 64
            )),
            "dragging OP 2 node upward must increase OpLevel(1), got {drag_cmds:?}"
        );
        assert!(drag_unlatched.contains(&RefaceDxParamId::OpLevel(1)));

        // 3. Drag OP 1 EG handle 1 diagonally -> emits OpEgRate(0, 1) and OpEgLevel(0, 1)
        let h1 = rects.env_handles[0].center();
        let h1_dst = Pos2::new(h1.x + 35.0, h1.y + 45.0);
        let mut env_cmds = Vec::new();
        for (t, events) in [
            (
                0.40,
                vec![
                    egui::Event::PointerMoved(h1),
                    egui::Event::PointerButton {
                        pos: h1,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (0.45, vec![egui::Event::PointerMoved(h1_dst)]),
            (
                0.50,
                vec![egui::Event::PointerButton {
                    pos: h1_dst,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    env_cmds.extend(hctx.pending_cmds);
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            env_cmds.iter().any(|c| matches!(
                c,
                RefaceDxCmd::SetParam {
                    param: RefaceDxParamId::OpEgRate(0, 1),
                    ..
                }
            )),
            "dragging handle 1 horizontally must emit OpEgRate(0, 1), got {env_cmds:?}"
        );
        assert!(
            env_cmds.iter().any(|c| matches!(
                c,
                RefaceDxCmd::SetParam {
                    param: RefaceDxParamId::OpEgLevel(0, 1),
                    ..
                }
            )),
            "dragging handle 1 vertically must emit OpEgLevel(0, 1), got {env_cmds:?}"
        );

        // 4. Click/drag top ruler bar -> moves scrubber_time_s
        let initial_scrub = ui_state.scrubber_time_s;
        let ruler_target = Pos2::new(
            rects.env_plot.left() + rects.env_plot.width() * 0.78,
            rects.env_ruler.center().y,
        );
        let _ = click_point(
            &egui_ctx,
            vp,
            ruler_target,
            &mut ui_state,
            &dev,
            &mut persisted,
            &mut learn,
            &mut status,
            0,
        );
        assert!(
            (ui_state.scrubber_time_s - initial_scrub).abs() > 0.1,
            "clicking top ruler bar must move scrubber_time_s (was {initial_scrub}, now {})",
            ui_state.scrubber_time_s
        );

        // 5. Ratio & Sideband Ruler pin interactions: click select, integer drag, Shift continuous drag, Alt detune drag
        assert!(!rects.ruler_card.shrink(1.0).intersects(rects.algo_card.shrink(1.0)));
        assert!(!rects.ruler_card.shrink(1.0).intersects(rects.env_card.shrink(1.0)));

        // 5a. Click OP 3 pin -> emits SelectActiveOp(2) & unlatches context bank
        persisted.device_state.set_param(RefaceDxParamId::OpFreqCoarse(2), 4);
        persisted.device_state.set_param(RefaceDxParamId::OpFreqFine(2), 0);
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                });
            });
            out.textures_delta.clear();
        }
        let r_pins = ui_state.last_layout_rects;
        let pin3 = r_pins.ruler_pins[2].center();

        let mut pin_click_cmds = Vec::new();
        let mut pin_click_unlatch = false;
        for (t, events) in [
            (
                0.60,
                vec![
                    egui::Event::PointerMoved(pin3),
                    egui::Event::PointerButton {
                        pos: pin3,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (
                0.65,
                vec![egui::Event::PointerButton {
                    pos: pin3,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    pin_click_cmds.extend(hctx.pending_cmds);
                    pin_click_unlatch |= hctx.unlatched_context_bank;
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            pin_click_cmds.contains(&RefaceDxCmd::SelectActiveOp(2)),
            "clicking OP 3 ruler pin must emit SelectActiveOp(2), got {pin_click_cmds:?}"
        );
        assert!(pin_click_unlatch, "clicking ruler pin must unlatch context bank");

        // 5b. Horizontal drag on OP 3 pin (default integer snap) -> changes OpFreqCoarse(2)
        let mut pin_drag_cmds = Vec::new();
        let pin3_dst = Pos2::new(pin3.x + 120.0, pin3.y);
        for (t, events) in [
            (
                0.70,
                vec![
                    egui::Event::PointerMoved(pin3),
                    egui::Event::PointerButton {
                        pos: pin3,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            ),
            (0.75, vec![egui::Event::PointerMoved(pin3_dst)]),
            (
                0.80,
                vec![egui::Event::PointerButton {
                    pos: pin3_dst,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    pin_drag_cmds.extend(hctx.pending_cmds);
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            pin_drag_cmds.iter().any(|c| matches!(
                c,
                RefaceDxCmd::SetParam {
                    param: RefaceDxParamId::OpFreqCoarse(2),
                    value
                } if *value > 4
            )),
            "dragging OP 3 pin right must increase OpFreqCoarse(2), got {pin_drag_cmds:?}"
        );

        // 5c. Alt + drag on OP 3 pin -> adjusts OpDetune(2)
        let mut detune_cmds = Vec::new();
        let alt_mod = egui::Modifiers {
            alt: true,
            ..Default::default()
        };
        let pin3_alt_dst = Pos2::new(pin3.x + 40.0, pin3.y);
        for (t, events) in [
            (
                0.90,
                vec![
                    egui::Event::ModifiersChanged(alt_mod),
                    egui::Event::PointerMoved(pin3),
                    egui::Event::PointerButton {
                        pos: pin3,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: alt_mod,
                    },
                ],
            ),
            (0.95, vec![egui::Event::PointerMoved(pin3_alt_dst)]),
            (
                1.00,
                vec![
                    egui::Event::PointerButton {
                        pos: pin3_alt_dst,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: alt_mod,
                    },
                    egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                ],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    detune_cmds.extend(hctx.pending_cmds);
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            detune_cmds.iter().any(|c| matches!(
                c,
                RefaceDxCmd::SetParam {
                    param: RefaceDxParamId::OpDetune(2),
                    value
                } if *value > 64
            )),
            "Alt+dragging OP 3 pin right must increase OpDetune(2), got {detune_cmds:?}"
        );

        // 5d. Shift + drag on OP 3 pin -> continuous Ratio (updates OpFreqFine(2) as well)
        let mut shift_cmds = Vec::new();
        let shift_mod = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        let pin3_shift_dst = Pos2::new(pin3.x + 27.0, pin3.y);
        for (t, events) in [
            (
                1.10,
                vec![
                    egui::Event::ModifiersChanged(shift_mod),
                    egui::Event::PointerMoved(pin3),
                    egui::Event::PointerButton {
                        pos: pin3,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: shift_mod,
                    },
                ],
            ),
            (1.15, vec![egui::Event::PointerMoved(pin3_shift_dst)]),
            (
                1.20,
                vec![
                    egui::Event::PointerButton {
                        pos: pin3_shift_dst,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: shift_mod,
                    },
                    egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                ],
            ),
        ] {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vp)),
                events,
                time: Some(t),
                ..Default::default()
            };
            let mut out = egui_ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut hctx = HostUiContext::new(&mut persisted, &mut learn, 0, &mut status);
                    ui_state.ui(ui, &dev, &mut hctx);
                    shift_cmds.extend(hctx.pending_cmds);
                });
            });
            out.textures_delta.clear();
        }
        assert!(
            shift_cmds.iter().any(|c| matches!(
                c,
                RefaceDxCmd::SetParam {
                    param: RefaceDxParamId::OpFreqFine(2),
                    value
                } if *value > 0
            )),
            "Shift+dragging OP 3 pin must continuously adjust OpFreqFine(2), got {shift_cmds:?}"
        );
    }
}
