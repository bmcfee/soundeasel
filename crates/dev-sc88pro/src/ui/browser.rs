//! Responsive 3-pane Tone & Drum Browser grouped by GM/GS Instrument Family ->
//! Base Program -> Variation × Sound Map matrix, plus instant cross-family search.
//!
//! Strictly fits any viewport size: uses a 3-pane horizontal split on wide
//! viewports, automatically reflows into a scrollable stacked layout on narrow
//! or short viewports, and provides horizontal scrolling inside Pane 3 if map
//! columns would otherwise squeeze below readable width.

use std::collections::BTreeMap;
use std::path::Path;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Vec2};
use midi_host_core::{AuditionMode, AuditionTrigger};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, ToneEntry, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::tags::{ToneKey, ToneTagStore};
use crate::ui::{
    fuzzy_score, map_accent_color, map_short_label, render_part_strip, Sc88ProUi,
};

/// Canonical GM/GS family display order and program range metadata.
const FAMILY_META: &[(&str, &str, &str)] = &[
    ("Piano", "Piano", "1–8"),
    ("Chromatic percussion", "Chromatic Perc", "9–16"),
    ("Organ", "Organ", "17–24"),
    ("Guitar", "Guitar", "25–32"),
    ("Bass", "Bass", "33–40"),
    ("Strings/orchestra", "Strings / Orch", "41–48"),
    ("Ensemble", "Ensemble", "49–56"),
    ("Brass", "Brass", "57–64"),
    ("Reed", "Reed", "65–72"),
    ("Pipe", "Pipe", "73–80"),
    ("Synth lead", "Synth Lead", "81–88"),
    ("Synth pad, etc", "Synth Pad", "89–96"),
    ("Synth SFX", "Synth SFX", "97–104"),
    ("Ethnic, etc", "Ethnic", "105–112"),
    ("Percussive", "Percussive", "113–120"),
    ("SFX", "Sound FX", "121–128"),
    ("CM-64", "CM-64 / MT-32", "B126/127"),
];

impl Sc88ProUi {
    pub(crate) fn render_browser_tab(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let part_idx = state.selected_part.min(15);
        let part = &state.parts[usize::from(part_idx)];
        let is_rhythm = part.rhythm_map != 0;

        let compact_viewport = ui.available_width() < 760.0 || ui.available_height() < 340.0;

        let is_filtering = !self.browser_query.trim().is_empty()
            || self.filter_favorites_only
            || self.filter_tag.is_some();

        if compact_viewport {
            // On narrow or short viewports, wrap the browser header + panes in a single
            // vertical ScrollArea so controls never clip off the bottom of the window.
            egui::ScrollArea::vertical()
                .id_salt("browser_compact_tab_scroll")
                .min_scrolled_height(0.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.render_browser_controls(ui, &state, part_idx, part.rhythm_map, ctx);
                    ui.separator();
                    if is_rhythm {
                        self.render_drum_browser_stacked(
                            ui,
                            part_idx,
                            part.map,
                            part.program,
                            ctx,
                        );
                    } else if is_filtering {
                        self.render_grouped_search_results(
                            ui,
                            part_idx,
                            part.map,
                            part.bank_msb,
                            part.program,
                            ctx,
                        );
                    } else {
                        self.render_tone_browser_stacked(
                            ui,
                            part_idx,
                            part.map,
                            part.bank_msb,
                            part.program,
                            ctx,
                        );
                    }
                });
            return;
        }

        self.render_browser_controls(ui, &state, part_idx, part.rhythm_map, ctx);
        ui.separator();

        if is_rhythm {
            self.render_drum_browser(ui, part_idx, part.map, part.program, ctx);
        } else if is_filtering {
            self.render_grouped_search_results(
                ui,
                part_idx,
                part.map,
                part.bank_msb,
                part.program,
                ctx,
            );
        } else {
            self.render_three_pane_tone_browser(
                ui,
                part_idx,
                part.map,
                part.bank_msb,
                part.program,
                ctx,
            );
        }
    }

    fn render_browser_controls(
        &mut self,
        ui: &mut egui::Ui,
        state: &crate::state::Sc88ProState,
        part_idx: u8,
        rhythm_map: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        // Row 1: Shared 16-Part selector strip
        ui.horizontal_wrapped(|ui| {
            render_part_strip(ui, state, |new_p| {
                ctx.push_cmd(Sc88ProCmd::SelectPart { part: new_p });
                self.focus_browser_on_part(state, new_p);
                ctx.unlatch_context_bank();
            });
        });

        // Row 2: Mode + Sound Map filter chips + Search bar
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Mode:").strong());
            for (rm, lbl) in [
                (0u8, "Melodic Tone"),
                (1u8, "Drum Map 1"),
                (2u8, "Drum Map 2"),
            ] {
                if ui.selectable_label(rhythm_map == rm, lbl).clicked() && rhythm_map != rm {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: Sc88ProParamId::PartRhythmMap(part_idx),
                        value: rm,
                    });
                    if rm == 0 {
                        self.focus_browser_on_part(state, part_idx);
                    }
                }
            }

            ui.separator();
            ui.label(RichText::new("Maps:").strong());
            map_chip(ui, &mut self.filter_sc88pro, "SC-88Pro", ToneMap::Sc88Pro);
            map_chip(ui, &mut self.filter_sc88, "SC-88", ToneMap::Sc88);
            map_chip(ui, &mut self.filter_sc55, "SC-55", ToneMap::Sc55);
            if !self.filter_sc88pro && !self.filter_sc88 && !self.filter_sc55 {
                self.filter_sc88pro = true;
            }
            let fav_on = self.filter_favorites_only;
            let fav_count = self.tone_tags.favorite_count();
            let fav_lbl = if fav_count > 0 {
                format!("★ Favs ({fav_count})")
            } else {
                "★ Favs".to_string()
            };
            ui.toggle_value(
                &mut self.filter_favorites_only,
                RichText::new(fav_lbl).color(if fav_on {
                    Color32::from_rgb(250, 200, 65)
                } else {
                    Color32::from_gray(185)
                }),
            );

            ui.separator();
            let preview_ch = state.parts[usize::from(part_idx)].midi_channel;
            let preview_enabled = preview_ch < 16;
            if ui
                .add_enabled(
                    preview_enabled,
                    egui::Button::new(RichText::new("Play").strong()),
                )
                .on_hover_text(if rhythm_map != 0 {
                    "Preview active drum kit (Kick hit)"
                } else {
                    "Preview active tone (C4)"
                })
                .clicked()
            {
                let mode = if rhythm_map != 0 {
                    AuditionMode::DrumHit
                } else {
                    AuditionMode::Note
                };
                ctx.trigger_audition(AuditionTrigger::for_mode(state.port, preview_ch, mode));
            }

            ui.separator();
            ui.label(RichText::new("Search:").strong());
            let search_w = (ui.available_width() - 36.0).clamp(120.0, 260.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.browser_query)
                    .hint_text("Search all families (e.g. rhodes, 303, brass)...")
                    .desired_width(search_w),
            );
            if !self.browser_query.is_empty() && ui.button("X").clicked() {
                self.browser_query.clear();
            }
        });

        // Row 3 (melodic parts): 55 | 88 | Pro cross-map A/B/C audition strip + active tone favorite & tags
        if rhythm_map == 0 {
            let part = &state.parts[usize::from(part_idx)];
            let cross = catalog().find_tone_across_maps(part.bank_msb, part.program);
            let active_key = ToneKey::for_part(part);

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("A/B/C:").strong().size(11.0));
                for (slot_idx, (map, short_lbl)) in [
                    (ToneMap::Sc55, "55"),
                    (ToneMap::Sc88, "88"),
                    (ToneMap::Sc88Pro, "Pro"),
                ]
                .into_iter()
                .enumerate()
                {
                    let entry = cross[slot_idx];
                    let is_cur = part.map == map;
                    let text = if is_cur {
                        RichText::new(short_lbl).strong().color(Color32::WHITE)
                    } else if entry.is_some() {
                        RichText::new(short_lbl).strong().color(map_accent_color(map))
                    } else {
                        RichText::new(short_lbl).weak()
                    };
                    let tip = match entry {
                        Some(t) => format!(
                            "{} (CC#32 = {}): {} [PC {:03} / CC00 {:03}]",
                            map_short_label(map),
                            map.bank_lsb(),
                            t.name,
                            t.program + 1,
                            t.bank_msb
                        ),
                        None => format!(
                            "No tone in {} at PC {:03} / CC00 {:03}",
                            map_short_label(map),
                            part.program + 1,
                            part.bank_msb
                        ),
                    };
                    if ui
                        .add_enabled(
                            entry.is_some(),
                            egui::Button::new(text)
                                .min_size(Vec2::new(32.0, 20.0))
                                .selected(is_cur),
                        )
                        .on_hover_text(tip)
                        .clicked()
                    {
                        if let Some(t) = entry {
                            assign_tone(ctx, part_idx, t);
                        }
                    }
                }

                ui.separator();
                let is_fav = self.tone_tags.is_favorite(&active_key);
                let star_lbl = if is_fav { "★" } else { "☆" };
                if ui
                    .add(
                        egui::Button::new(RichText::new(star_lbl).size(13.0).color(if is_fav {
                            Color32::from_rgb(250, 200, 65)
                        } else {
                            Color32::from_gray(165)
                        }))
                        .small(),
                    )
                    .on_hover_text("Toggle favorite for active tone")
                    .clicked()
                {
                    self.tone_tags.toggle_favorite(&active_key);
                    let _ = self.tone_tags.save_to_path(&self.tags_path);
                }

                let existing_tags = self.tone_tags.tags_for(&active_key).to_vec();
                for tag in existing_tags {
                    if ui
                        .add(egui::Button::new(RichText::new(format!("{tag} ×")).size(10.5)).small())
                        .on_hover_text("Remove tag from active tone")
                        .clicked()
                    {
                        if self.tone_tags.remove_tag(&active_key, &tag) {
                            if self
                                .filter_tag
                                .as_deref()
                                .is_some_and(|ft| !self.tone_tags.all_tags().iter().any(|t| t == ft))
                            {
                                self.filter_tag = None;
                            }
                            let _ = self.tone_tags.save_to_path(&self.tags_path);
                        }
                    }
                }

                let tag_edit = ui.add(
                    egui::TextEdit::singleline(&mut self.new_tag_input)
                        .hint_text("+ tag")
                        .desired_width(68.0),
                );
                let enter_add =
                    tag_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.small_button("+").clicked() || enter_add)
                    && !self.new_tag_input.trim().is_empty()
                {
                    if self.tone_tags.add_tag(&active_key, &self.new_tag_input) {
                        let _ = self.tone_tags.save_to_path(&self.tags_path);
                    }
                    self.new_tag_input.clear();
                }
            });
        }

        // Row 4: Tag filter chips when any custom tags exist
        let all_tags = self.tone_tags.all_tags();
        if !all_tags.is_empty() || self.filter_tag.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Tags:").size(10.5).weak());
                if ui
                    .selectable_label(self.filter_tag.is_none(), "All")
                    .clicked()
                {
                    self.filter_tag = None;
                }
                for tag in all_tags {
                    let selected = self
                        .filter_tag
                        .as_deref()
                        .is_some_and(|ft| ft.eq_ignore_ascii_case(&tag));
                    if ui.selectable_label(selected, &tag).clicked() {
                        self.filter_tag = if selected { None } else { Some(tag) };
                    }
                }
            });
        }
    }

    fn render_tone_browser_stacked(
        &mut self,
        ui: &mut egui::Ui,
        part_idx: u8,
        cur_map: ToneMap,
        cur_bank: u8,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let gap = 8.0;
        let inner_w = (ui.available_width() - 4.0).max(200.0);
        let top_h = 190.0;
        if inner_w >= 430.0 {
            let w1 = ((inner_w - gap) * 0.46).floor();
            let w2 = (inner_w - gap - w1).floor();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                self.render_family_pane(ui, w1, top_h);
                self.render_program_pane(
                    ui, w2, top_h, part_idx, cur_map, cur_bank, cur_prog, ctx,
                );
            });
        } else {
            self.render_family_pane(ui, inner_w, 165.0);
            ui.add_space(6.0);
            self.render_program_pane(
                ui, inner_w, 175.0, part_idx, cur_map, cur_bank, cur_prog, ctx,
            );
        }
        ui.add_space(6.0);
        self.render_variations_pane(
            ui, inner_w, 240.0, part_idx, cur_map, cur_bank, cur_prog, ctx,
        );
    }

    fn render_drum_browser_stacked(
        &mut self,
        ui: &mut egui::Ui,
        part_idx: u8,
        cur_map: ToneMap,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let inner_w = (ui.available_width() - 4.0).max(200.0);
        self.render_drum_kits_pane(ui, inner_w, 230.0, part_idx, cur_map, cur_prog, ctx);
        ui.add_space(6.0);
        self.render_drum_notes_pane(ui, inner_w, 250.0, part_idx, ctx);
    }

    fn render_three_pane_tone_browser(
        &mut self,
        ui: &mut egui::Ui,
        part_idx: u8,
        cur_map: ToneMap,
        cur_bank: u8,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let gap = 8.0;

        if avail_w >= 760.0 && avail_h >= 260.0 {
            // Wide desktop layout: 3 panes strictly summing to <= avail_w and fitting avail_h
            let usable_w = (avail_w - 2.0).max(758.0);
            let pane_h = (avail_h - 4.0).max(160.0);
            let w1 = (usable_w * 0.21).clamp(155.0, 210.0).floor();
            let w2 = (usable_w * 0.24).clamp(175.0, 240.0).floor();
            let w3 = (usable_w - w1 - w2 - gap * 2.0).max(200.0).floor();

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                self.render_family_pane(ui, w1, pane_h);
                self.render_program_pane(ui, w2, pane_h, part_idx, cur_map, cur_bank, cur_prog, ctx);
                self.render_variations_pane(
                    ui, w3, pane_h, part_idx, cur_map, cur_bank, cur_prog, ctx,
                );
            });
        } else {
            // Compact / short viewport layout: outer vertical scroll so every pane is reachable
            egui::ScrollArea::vertical()
                .id_salt("browser_compact_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let inner_w = (ui.available_width() - 4.0).max(220.0);
                    let top_h = 200.0;
                    if inner_w >= 430.0 {
                        let w1 = ((inner_w - gap) * 0.46).floor();
                        let w2 = (inner_w - gap - w1).floor();
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            self.render_family_pane(ui, w1, top_h);
                            self.render_program_pane(
                                ui, w2, top_h, part_idx, cur_map, cur_bank, cur_prog, ctx,
                            );
                        });
                    } else {
                        self.render_family_pane(ui, inner_w, 175.0);
                        ui.add_space(6.0);
                        self.render_program_pane(
                            ui, inner_w, 185.0, part_idx, cur_map, cur_bank, cur_prog, ctx,
                        );
                    }
                    ui.add_space(6.0);
                    let bottom_h = (avail_h - top_h - 14.0).clamp(220.0, 380.0);
                    self.render_variations_pane(
                        ui, inner_w, bottom_h, part_idx, cur_map, cur_bank, cur_prog, ctx,
                    );
                });
        }
    }

    fn render_family_pane(&mut self, ui: &mut egui::Ui, width: f32, height: f32) {
        let cat = catalog();
        browser_pane_frame(ui, width, height, |ui| {
            ui.label(
                RichText::new("1. FAMILY")
                    .strong()
                    .size(11.0)
                    .color(Color32::from_rgb(130, 195, 255)),
            );
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("browser_families_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let row_w = (ui.available_width() - 4.0).max(90.0);
                    for &(raw_cat, display_name, range_lbl) in FAMILY_META {
                        let selected = self.selected_family == raw_cat;
                        let resp = selectable_list_row(
                            ui,
                            row_w,
                            selected,
                            false,
                            display_name,
                            range_lbl,
                        );
                        if resp.clicked() && !selected {
                            self.selected_family = raw_cat.to_string();
                            if let Some(first) = cat
                                .tones
                                .tones
                                .iter()
                                .find(|t| t.instrument_category == raw_cat)
                            {
                                self.selected_program = first.program;
                            }
                        }
                    }
                });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_program_pane(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        height: f32,
        part_idx: u8,
        cur_map: ToneMap,
        cur_bank: u8,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let cat = catalog();
        let is_cm64 = self.selected_family == "CM-64";

        browser_pane_frame(ui, width, height, |ui| {
            if is_cm64 {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("2. CM-64")
                            .strong()
                            .size(11.0)
                            .color(Color32::from_rgb(130, 195, 255)),
                    );
                    ui.selectable_value(&mut self.cm64_bank_filter, None, "All");
                    ui.selectable_value(&mut self.cm64_bank_filter, Some(127), "127");
                    ui.selectable_value(&mut self.cm64_bank_filter, Some(126), "126");
                });
            } else {
                ui.label(
                    RichText::new("2. INSTRUMENT (PC)")
                        .strong()
                        .size(11.0)
                        .color(Color32::from_rgb(130, 195, 255)),
                );
            }
            ui.separator();

            let mut by_prog: BTreeMap<u8, Vec<&ToneEntry>> = BTreeMap::new();
            for t in &cat.tones.tones {
                if t.instrument_category == self.selected_family && self.map_enabled(t.map) {
                    if is_cm64 {
                        if let Some(bf) = self.cm64_bank_filter {
                            if t.bank_msb != bf {
                                continue;
                            }
                        }
                    }
                    by_prog.entry(t.program).or_default().push(t);
                }
            }

            if !by_prog.contains_key(&self.selected_program) {
                if let Some(&first_prog) = by_prog.keys().next() {
                    self.selected_program = first_prog;
                }
            }

            egui::ScrollArea::vertical()
                .id_salt("browser_programs_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let row_w = (ui.available_width() - 4.0).max(90.0);
                    for (prog, list) in &by_prog {
                        let headline = list
                            .iter()
                            .find(|t| t.map == ToneMap::Sc88Pro && t.bank_msb == 0)
                            .or_else(|| list.iter().find(|t| t.bank_msb == 127))
                            .or_else(|| list.first())
                            .map(|t| t.name.as_str())
                            .unwrap_or("Tone");

                        let mut banks: Vec<u8> = list.iter().map(|t| t.bank_msb).collect();
                        banks.sort_unstable();
                        banks.dedup();

                        let selected = self.selected_program == *prog;
                        let is_assigned = cur_prog == *prog
                            && list.iter().any(|t| t.map == cur_map && t.bank_msb == cur_bank);

                        let left_lbl = format!("{:03}  {headline}", prog + 1);
                        let right_lbl = format!("{}v", banks.len());
                        let resp = selectable_list_row(
                            ui,
                            row_w,
                            selected,
                            is_assigned,
                            &left_lbl,
                            &right_lbl,
                        )
                        .on_hover_text(
                            "Click to show variations; double-click to assign capital tone",
                        );
                        if resp.clicked() {
                            self.selected_program = *prog;
                        }
                        if resp.double_clicked() {
                            if let Some(cap) = list
                                .iter()
                                .find(|t| t.map == cur_map && t.bank_msb == 0)
                                .or_else(|| list.iter().find(|t| t.map == cur_map && t.bank_msb == 127))
                                .or_else(|| {
                                    list.iter()
                                        .find(|t| t.map == ToneMap::Sc88Pro && t.bank_msb == 0)
                                })
                                .or_else(|| list.iter().find(|t| t.bank_msb == 127))
                                .or_else(|| list.first())
                            {
                                assign_tone(ctx, part_idx, cap);
                            }
                        }
                    }
                });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_variations_pane(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        height: f32,
        part_idx: u8,
        cur_map: ToneMap,
        cur_bank: u8,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let cat = catalog();
        let is_cm64 = self.selected_family == "CM-64";

        browser_pane_frame(ui, width, height, |ui| {
            let matching_prog_tones: Vec<&ToneEntry> = cat
                .tones
                .tones
                .iter()
                .filter(|t| {
                    t.instrument_category == self.selected_family
                        && t.program == self.selected_program
                        && self.map_enabled(t.map)
                        && (!is_cm64
                            || self
                                .cm64_bank_filter
                                .is_none_or(|bf| t.bank_msb == bf))
                })
                .collect();

            let prog_title = matching_prog_tones
                .iter()
                .find(|t| t.map == ToneMap::Sc88Pro && t.bank_msb == 0)
                .or_else(|| matching_prog_tones.iter().find(|t| t.bank_msb == 0))
                .or_else(|| matching_prog_tones.iter().find(|t| t.bank_msb == 127))
                .or_else(|| matching_prog_tones.first())
                .map(|t| t.name.as_str())
                .unwrap_or("Instrument");

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "3. VARIATIONS — PC {:03} {prog_title}",
                        self.selected_program + 1
                    ))
                    .strong()
                    .size(11.0)
                    .color(Color32::from_rgb(130, 195, 255)),
                );
                ui.label(
                    RichText::new(format!("(Click to assign -> Part {:02})", part_idx + 1))
                        .size(10.5)
                        .weak(),
                );
            });
            ui.separator();

            let mut by_bank: BTreeMap<
                u8,
                (Option<&ToneEntry>, Option<&ToneEntry>, Option<&ToneEntry>),
            > = BTreeMap::new();
            for t in &cat.tones.tones {
                if t.instrument_category == self.selected_family
                    && t.program == self.selected_program
                    && self.map_enabled(t.map)
                {
                    if is_cm64 {
                        if let Some(bf) = self.cm64_bank_filter {
                            if t.bank_msb != bf {
                                continue;
                            }
                        }
                    }
                    let slot = by_bank.entry(t.bank_msb).or_insert((None, None, None));
                    match t.map {
                        ToneMap::Sc88Pro => slot.0 = Some(t),
                        ToneMap::Sc88 => slot.1 = Some(t),
                        ToneMap::Sc55 => slot.2 = Some(t),
                    }
                }
            }

            let active_maps: Vec<ToneMap> = [
                (self.filter_sc88pro, ToneMap::Sc88Pro),
                (self.filter_sc88, ToneMap::Sc88),
                (self.filter_sc55, ToneMap::Sc55),
            ]
            .into_iter()
            .filter_map(|(on, m)| on.then_some(m))
            .collect();

            let inner_w = (ui.available_width() - 16.0).max(120.0);
            let bank_col_w = 50.0;
            let col_gap = 6.0;
            let n_maps = active_maps.len().max(1) as f32;
            let natural_col_w = (inner_w - bank_col_w - col_gap * n_maps) / n_maps;
            let needs_hscroll = natural_col_w < 105.0;
            let map_col_w = if needs_hscroll {
                118.0
            } else {
                natural_col_w.floor()
            };

            let render_header_row = |ui: &mut egui::Ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = col_gap;
                    ui.add_sized(
                        Vec2::new(bank_col_w, 18.0),
                        egui::Label::new(RichText::new("CC00").strong().size(11.0).weak()),
                    );
                    for &m in &active_maps {
                        let hdr = match m {
                            ToneMap::Sc88Pro => "SC-88Pro (LSB 3)",
                            ToneMap::Sc88 => "SC-88 (LSB 2)",
                            ToneMap::Sc55 => "SC-55 (LSB 1)",
                        };
                        ui.add_sized(
                            Vec2::new(map_col_w, 18.0),
                            egui::Label::new(
                                RichText::new(hdr)
                                    .strong()
                                    .size(11.0)
                                    .color(map_accent_color(m)),
                            )
                            .truncate(),
                        );
                    }
                });
            };

            let tone_tags = &mut self.tone_tags;
            let tags_path = &self.tags_path;
            let render_rows =
                |ui: &mut egui::Ui,
                 ctx: &mut HostUiContext<'_, Sc88Pro>,
                 tone_tags: &mut ToneTagStore| {
                    for (row_idx, (bank_msb, (t_pro, t_88, t_55))) in
                        by_bank.iter().enumerate()
                    {
                        let row_bg = if row_idx % 2 == 0 {
                            Color32::from_rgb(28, 31, 38)
                        } else {
                            Color32::TRANSPARENT
                        };
                        Frame::new()
                            .fill(row_bg)
                            .corner_radius(CornerRadius::same(3))
                            .inner_margin(Margin::symmetric(2, 2))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = col_gap;
                                    let bank_tag = if *bank_msb == 0 {
                                        "000 *".to_string()
                                    } else {
                                        format!("{bank_msb:03}")
                                    };
                                    ui.add_sized(
                                        Vec2::new(bank_col_w, 24.0),
                                        egui::Label::new(
                                            RichText::new(bank_tag)
                                                .monospace()
                                                .size(11.0)
                                                .color(if *bank_msb == 0 {
                                                    Color32::from_rgb(245, 200, 90)
                                                } else {
                                                    Color32::from_gray(165)
                                                }),
                                        ),
                                    );

                                    for &m in &active_maps {
                                        let tone = match m {
                                            ToneMap::Sc88Pro => *t_pro,
                                            ToneMap::Sc88 => *t_88,
                                            ToneMap::Sc55 => *t_55,
                                        };
                                        render_tone_cell(
                                            ui, tone, map_col_w, part_idx, cur_map, cur_bank,
                                            cur_prog, tone_tags, tags_path, ctx,
                                        );
                                    }
                                });
                            });
                    }
                };

            if needs_hscroll {
                // Keep header and cells synchronized inside a single both-axis ScrollArea
                egui::ScrollArea::both()
                    .id_salt("browser_variations_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_header_row(ui);
                        ui.add_space(2.0);
                        render_rows(ui, ctx, tone_tags);
                    });
            } else {
                // Pin header above vertical scroll area when columns fit comfortably
                render_header_row(ui);
                ui.add_space(2.0);
                egui::ScrollArea::vertical()
                    .id_salt("browser_variations_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_rows(ui, ctx, tone_tags);
                    });
            }
        });
    }

    fn render_grouped_search_results(
        &mut self,
        ui: &mut egui::Ui,
        part_idx: u8,
        cur_map: ToneMap,
        cur_bank: u8,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let cat = catalog();
        let mut grouped: BTreeMap<&str, Vec<(i32, &ToneEntry)>> = BTreeMap::new();
        let mut total = 0usize;

        for t in &cat.tones.tones {
            if !self.tone_matches_filters(t) {
                continue;
            }
            let hay = format!(
                "{} {} {} pc{} bank{}",
                t.name,
                t.instrument_category,
                map_short_label(t.map),
                t.program + 1,
                t.bank_msb
            );
            if let Some(score) = fuzzy_score(&self.browser_query, &hay) {
                grouped
                    .entry(t.instrument_category.as_str())
                    .or_default()
                    .push((score, t));
                total += 1;
            }
        }

        ui.label(
            RichText::new(format!(
                "{total} matching tone(s) across {} family(ies) — click any row to assign to Part {:02}",
                grouped.len(),
                part_idx + 1
            ))
            .weak(),
        );

        egui::ScrollArea::both()
            .id_salt("browser_search_grouped")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for &(raw_cat, display_name, range_lbl) in FAMILY_META {
                    let Some(mut entries) = grouped.remove(raw_cat) else {
                        continue;
                    };
                    entries.sort_by(|a, b| b.0.cmp(&a.0));
                    let header =
                        format!("{display_name} ({range_lbl}) — {} match(es)", entries.len());
                    egui::CollapsingHeader::new(
                        RichText::new(header)
                            .strong()
                            .color(Color32::from_rgb(130, 195, 255)),
                    )
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::Grid::new(("search_grid", raw_cat))
                            .striped(true)
                            .spacing([10.0, 3.0])
                            .show(ui, |ui| {
                                for (_, t) in entries.into_iter().take(40) {
                                    let is_cur = cur_map == t.map
                                        && cur_bank == t.bank_msb
                                        && cur_prog == t.program;
                                    let key = ToneKey::from_tone(t);
                                    let is_fav = self.tone_tags.is_favorite(&key);
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(if is_fav { "★" } else { "☆" })
                                                    .color(if is_fav {
                                                        Color32::from_rgb(250, 200, 65)
                                                    } else {
                                                        Color32::from_gray(140)
                                                    }),
                                            )
                                            .small(),
                                        )
                                        .clicked()
                                    {
                                        self.tone_tags.toggle_favorite(&key);
                                        let _ = self.tone_tags.save_to_path(&self.tags_path);
                                    }
                                    ui.label(
                                        RichText::new(map_short_label(t.map))
                                            .monospace()
                                            .size(11.0)
                                            .color(map_accent_color(t.map)),
                                    );
                                    ui.monospace(format!(
                                        "PC {:03} / {:03}",
                                        t.program + 1,
                                        t.bank_msb
                                    ));
                                    let btn = egui::Button::new(
                                        RichText::new(&t.name).strong().size(12.0),
                                    )
                                    .min_size(Vec2::new(150.0, 22.0))
                                    .selected(is_cur);
                                    if ui.add(btn).clicked() {
                                        assign_tone(ctx, part_idx, t);
                                    }
                                    let mut info = format!("{}v", t.voices);
                                    if t.legato {
                                        info.push_str(" LEG");
                                    }
                                    if t.percussive {
                                        info.push_str(" PERC");
                                    }
                                    let tags = self.tone_tags.tags_for(&key);
                                    if !tags.is_empty() {
                                        info.push_str(&format!(" [{}]", tags.join(", ")));
                                    }
                                    ui.monospace(RichText::new(info).weak());
                                    ui.end_row();
                                }
                            });
                    });
                }
            });
    }

    fn render_drum_browser(
        &mut self,
        ui: &mut egui::Ui,
        part_idx: u8,
        cur_map: ToneMap,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let avail_w = ui.available_width();
        let avail_h = ui.available_height();
        let gap = 8.0;

        if avail_w >= 720.0 && avail_h >= 260.0 {
            let usable_w = (avail_w - 2.0).max(718.0);
            let pane_h = (avail_h - 4.0).max(160.0);
            let left_w = ((usable_w - gap) * 0.52).floor();
            let right_w = (usable_w - gap - left_w).floor();

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                self.render_drum_kits_pane(ui, left_w, pane_h, part_idx, cur_map, cur_prog, ctx);
                self.render_drum_notes_pane(ui, right_w, pane_h, part_idx, ctx);
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("drum_compact_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let inner_w = (ui.available_width() - 4.0).max(220.0);
                    self.render_drum_kits_pane(
                        ui, inner_w, 240.0, part_idx, cur_map, cur_prog, ctx,
                    );
                    ui.add_space(6.0);
                    self.render_drum_notes_pane(ui, inner_w, 260.0, part_idx, ctx);
                });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_drum_kits_pane(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        height: f32,
        part_idx: u8,
        cur_map: ToneMap,
        cur_prog: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let cat = catalog();
        browser_pane_frame(ui, width, height, |ui| {
            ui.label(
                RichText::new("PRESET DRUM SETS (GROUPED BY MAP)")
                    .strong()
                    .size(11.0)
                    .color(Color32::from_rgb(130, 195, 255)),
            );
            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("drum_sets_grouped")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (map, title) in [
                        (ToneMap::Sc88Pro, "SC-88Pro Native Map (LSB 3)"),
                        (ToneMap::Sc88, "SC-88 Map (LSB 2)"),
                        (ToneMap::Sc55, "SC-55 / CM-64 Map (LSB 1)"),
                    ] {
                        if !self.map_enabled(map) {
                            continue;
                        }
                        let kits: Vec<_> = cat
                            .drums
                            .drum_sets
                            .iter()
                            .filter(|d| d.map == map)
                            .filter(|d| {
                                let hay = format!("{} pc{}", d.name, d.program + 1);
                                fuzzy_score(&self.browser_query, &hay).is_some()
                            })
                            .collect();
                        if kits.is_empty() {
                            continue;
                        }
                        egui::CollapsingHeader::new(
                            RichText::new(format!("{title} — {} kit(s)", kits.len()))
                                .strong()
                                .color(map_accent_color(map)),
                        )
                        .default_open(true)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                for d in kits {
                                    let is_cur = cur_map == d.map && cur_prog == d.program;
                                    let mut lbl = format!("{:03} {}", d.program + 1, d.name);
                                    if d.random_variation {
                                        lbl.push_str(" [RND]");
                                    }
                                    if ui
                                        .add(
                                            egui::Button::new(lbl)
                                                .min_size(Vec2::new(132.0, 24.0))
                                                .selected(is_cur),
                                        )
                                        .clicked()
                                    {
                                        ctx.push_cmd(Sc88ProCmd::SelectDrumSet {
                                            part: part_idx,
                                            map: d.map,
                                            program: d.program,
                                        });
                                        ctx.set_status(format!(
                                            "Part {:02} -> {} ({} PC {:03})",
                                            part_idx + 1,
                                            d.name,
                                            map_short_label(d.map),
                                            d.program + 1
                                        ));
                                    }
                                }
                            });
                        });
                    }
                });
        });
    }

    fn render_drum_notes_pane(
        &self,
        ui: &mut egui::Ui,
        width: f32,
        height: f32,
        part_idx: u8,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let cat = catalog();
        let port = ctx.device_state().port;
        let part_ch = ctx.device_state().parts[usize::from(part_idx)].midi_channel;
        let can_preview = part_ch < 16;

        browser_pane_frame(ui, width, height, |ui| {
            ui.label(
                RichText::new("DEFAULT GS DRUM NOTE MAP (STANDARD 1)")
                    .strong()
                    .size(11.0)
                    .color(Color32::from_rgb(130, 195, 255)),
            );
            ui.separator();

            egui::ScrollArea::both()
                .id_salt("drum_notes_grouped")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (scope, title, open) in [
                        ("gs_standard", "Standard GS Range (Notes 22–88)", true),
                        (
                            "sc88pro_extended",
                            "SC-88Pro Extended Kicks/Snares (0–19, 97–127)",
                            false,
                        ),
                    ] {
                        egui::CollapsingHeader::new(RichText::new(title).strong())
                            .default_open(open)
                            .show(ui, |ui| {
                                egui::Grid::new(("drum_notes_grid", scope))
                                    .striped(true)
                                    .spacing([8.0, 2.0])
                                    .show(ui, |ui| {
                                        ui.strong("");
                                        ui.strong("Note");
                                        ui.strong("Instrument");
                                        ui.strong("EXC");
                                        ui.end_row();
                                        for n in cat
                                            .drums
                                            .default_gs_drum_notes
                                            .iter()
                                            .filter(|n| n.scope == scope)
                                        {
                                            if ui
                                                .add_enabled(
                                                    can_preview,
                                                    egui::Button::new(">").small(),
                                                )
                                                .on_hover_text(format!(
                                                    "Preview {} (note {})",
                                                    n.name, n.note
                                                ))
                                                .clicked()
                                            {
                                                ctx.trigger_audition(
                                                    AuditionTrigger::single_note(
                                                        port, part_ch, n.note, 112, 220,
                                                    ),
                                                );
                                            }
                                            ui.monospace(format!(
                                                "{:3} ({})",
                                                n.note,
                                                midi_note_name(n.note)
                                            ));
                                            ui.label(&n.name);
                                            if let Some(exc) = n.exc_group {
                                                ui.monospace(format!("EXC{exc}"));
                                            } else {
                                                ui.label("");
                                            }
                                            ui.end_row();
                                        }
                                    });
                            });
                    }
                });
        });
    }

    fn map_enabled(&self, map: ToneMap) -> bool {
        match map {
            ToneMap::Sc88Pro => self.filter_sc88pro,
            ToneMap::Sc88 => self.filter_sc88,
            ToneMap::Sc55 => self.filter_sc55,
        }
    }

    fn tone_matches_filters(&self, t: &ToneEntry) -> bool {
        if !self.map_enabled(t.map) {
            return false;
        }
        let key = ToneKey::from_tone(t);
        if self.filter_favorites_only && !self.tone_tags.is_favorite(&key) {
            return false;
        }
        if let Some(tag) = &self.filter_tag {
            if !self.tone_tags.has_tag(&key, tag) {
                return false;
            }
        }
        true
    }
}

fn browser_pane_frame(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    body: impl FnOnce(&mut egui::Ui),
) {
    let inner_w = (width - 18.0).max(80.0);
    let inner_h = (height - 18.0).max(100.0);
    Frame::new()
        .fill(Color32::from_rgb(22, 25, 30))
        .stroke(Stroke::new(1.0, Color32::from_rgb(52, 58, 70)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_height(inner_h);
            ui.set_max_height(inner_h);
            ui.vertical(body);
        });
}

/// Full-width, left-aligned interactive row with right-aligned metadata tag.
fn selectable_list_row(
    ui: &mut egui::Ui,
    width: f32,
    selected: bool,
    assigned_dot: bool,
    left_text: &str,
    right_text: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 23.0), Sense::click());
    let painter = ui.painter_at(rect);

    let bg = if selected {
        Color32::from_rgb(38, 92, 152)
    } else if resp.hovered() {
        Color32::from_rgb(38, 43, 54)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(4), bg);
    }
    if selected {
        let bar = egui::Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height()));
        painter.rect_filled(bar, CornerRadius::same(2), Color32::from_rgb(120, 200, 255));
    }

    let mut text_x = rect.left() + 8.0;
    if assigned_dot {
        painter.circle_filled(
            egui::Pos2::new(text_x + 3.0, rect.center().y),
            3.2,
            Color32::from_rgb(100, 230, 145),
        );
        text_x += 11.0;
    }

    let fg = if selected {
        Color32::WHITE
    } else {
        Color32::from_gray(220)
    };
    let right_reserved = (right_text.len() as f32 * 6.8 + 14.0).min(rect.width() * 0.45);
    let left_clip = egui::Rect::from_min_max(
        egui::Pos2::new(rect.left(), rect.top()),
        egui::Pos2::new((rect.right() - right_reserved).max(text_x), rect.bottom()),
    );
    ui.painter_at(left_clip).text(
        egui::Pos2::new(text_x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        left_text,
        egui::FontId::proportional(12.0),
        fg,
    );

    let right_col = if selected {
        Color32::from_rgb(200, 230, 255)
    } else {
        Color32::from_gray(135)
    };
    painter.text(
        egui::Pos2::new(rect.right() - 6.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        right_text,
        egui::FontId::monospace(10.5),
        right_col,
    );

    resp
}

fn map_chip(ui: &mut egui::Ui, flag: &mut bool, label: &str, map: ToneMap) {
    let color = map_accent_color(map);
    let text = if *flag {
        RichText::new(label).strong().color(color)
    } else {
        RichText::new(label).weak()
    };
    ui.toggle_value(flag, text);
}

#[allow(clippy::too_many_arguments)]
fn render_tone_cell(
    ui: &mut egui::Ui,
    tone: Option<&ToneEntry>,
    width: f32,
    part_idx: u8,
    cur_map: ToneMap,
    cur_bank: u8,
    cur_prog: u8,
    tone_tags: &mut ToneTagStore,
    tags_path: &Path,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    let Some(t) = tone else {
        ui.add_sized(
            Vec2::new(width, 24.0),
            egui::Label::new(RichText::new("—").weak()),
        );
        return;
    };
    let is_cur = cur_map == t.map && cur_bank == t.bank_msb && cur_prog == t.program;
    let accent = map_accent_color(t.map);
    let mut lbl = if is_cur {
        format!("* {}", t.name)
    } else {
        t.name.clone()
    };
    if t.legato {
        lbl.push_str(" [L]");
    }
    if t.percussive {
        lbl.push_str(" [P]");
    }

    let key = ToneKey::from_tone(t);
    let is_fav = tone_tags.is_favorite(&key);
    let star_w = 18.0f32;
    let inner_gap = 2.0f32;
    let btn_w = (width - star_w - inner_gap).max(40.0);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = inner_gap;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(btn_w, 24.0), Sense::click());
        let painter = ui.painter_at(rect);

        let fill = if is_cur {
            accent.gamma_multiply(0.32)
        } else if resp.hovered() {
            Color32::from_rgb(42, 48, 60)
        } else {
            Color32::from_rgb(31, 35, 43)
        };
        let stroke = if is_cur {
            Stroke::new(1.3, accent)
        } else if resp.hovered() {
            Stroke::new(1.0, accent.gamma_multiply(0.65))
        } else {
            Stroke::new(1.0, Color32::from_rgb(50, 56, 68))
        };
        painter.rect_filled(rect, CornerRadius::same(4), fill);
        painter.rect_stroke(rect, CornerRadius::same(4), stroke, egui::StrokeKind::Inside);

        painter.text(
            egui::Pos2::new(rect.left() + 6.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            lbl,
            egui::FontId::proportional(11.5),
            if is_cur {
                Color32::WHITE
            } else {
                Color32::from_gray(225)
            },
        );

        let tags = tone_tags.tags_for(&key);
        let tags_line = if tags.is_empty() {
            String::new()
        } else {
            format!("\nTags: {}", tags.join(", "))
        };
        let resp = resp.on_hover_text(format!(
            "{} ({})\nPC {:03} / CC#0 {:03} / CC#32 {} • {} voice(s){}{}{}",
            t.name,
            map_short_label(t.map),
            t.program + 1,
            t.bank_msb,
            t.bank_lsb,
            t.voices,
            if t.legato { " • Legato" } else { "" },
            if t.percussive { " • Percussive" } else { "" },
            tags_line,
        ));

        if resp.clicked() {
            assign_tone(ctx, part_idx, t);
        }

        let (star_rect, star_resp) =
            ui.allocate_exact_size(Vec2::new(star_w, 24.0), Sense::click());
        ui.painter_at(star_rect).text(
            star_rect.center(),
            egui::Align2::CENTER_CENTER,
            if is_fav { "★" } else { "☆" },
            egui::FontId::proportional(12.0),
            if is_fav {
                Color32::from_rgb(250, 200, 65)
            } else if star_resp.hovered() {
                Color32::from_gray(215)
            } else {
                Color32::from_gray(115)
            },
        );
        if star_resp.on_hover_text("Toggle favorite").clicked() {
            tone_tags.toggle_favorite(&key);
            let _ = tone_tags.save_to_path(tags_path);
        }
    });
}

fn assign_tone(ctx: &mut HostUiContext<'_, Sc88Pro>, part_idx: u8, t: &ToneEntry) {
    ctx.push_cmd(Sc88ProCmd::SelectTone {
        part: part_idx,
        map: t.map,
        bank_msb: t.bank_msb,
        program: t.program,
    });
    ctx.set_status(format!(
        "Part {:02} -> {} ({} PC {:03} / CC00 {:03})",
        part_idx + 1,
        t.name,
        map_short_label(t.map),
        t.program + 1,
        t.bank_msb
    ));
}

fn midi_note_name(note: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let octave = (i32::from(note) / 12) - 1;
    format!("{}{octave}", NAMES[usize::from(note % 12)])
}
