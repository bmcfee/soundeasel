//! Responsive 3-pane Tone & Drum Browser grouped by GM/GS Instrument Family ->
//! Base Program -> Variation × Sound Map matrix, plus instant cross-family search.

mod drum_panes;
mod tone_panes;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Vec2};
use midi_host_core::{AuditionMode, AuditionTrigger};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, ToneEntry, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::tags::ToneKey;
use crate::ui::{map_accent_color, map_short_label, render_part_strip, Sc88ProUi};

/// Canonical GM/GS family display order and program range metadata.
pub(super) const FAMILY_META: &[(&str, &str, &str)] = &[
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
        let rmode_u8 = part.effective_rhythm_mode().as_u8();
        let is_rhythm = rmode_u8 != 0;

        let compact_viewport = ui.available_width() < 760.0 || ui.available_height() < 340.0;

        let is_filtering = !self.browser_query.trim().is_empty()
            || self.filter_favorites_only
            || self.filter_tag.is_some();

        if compact_viewport {
            egui::ScrollArea::vertical()
                .id_salt("browser_compact_tab_scroll")
                .min_scrolled_height(0.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.render_browser_controls(ui, &state, part_idx, rmode_u8, ctx);
                    ui.separator();
                    if is_rhythm {
                        self.render_drum_browser_stacked(ui, part_idx, part.map, part.program, ctx);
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

        self.render_browser_controls(ui, &state, part_idx, rmode_u8, ctx);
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
        ui.horizontal_wrapped(|ui| {
            render_part_strip(ui, state, |new_p| {
                ctx.push_cmd(Sc88ProCmd::SelectPart { part: new_p });
                self.focus_browser_on_part(state, new_p);
                ctx.unlatch_context_bank();
            });
        });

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
                        RichText::new(short_lbl)
                            .strong()
                            .color(map_accent_color(map))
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
                        .add(
                            egui::Button::new(RichText::new(format!("{tag} ×")).size(10.5)).small(),
                        )
                        .on_hover_text("Remove tag from active tone")
                        .clicked()
                        && self.tone_tags.remove_tag(&active_key, &tag)
                    {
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

        if rhythm_map == 0 {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("User Inst:").strong().size(10.5));
                if ui
                    .add(
                        egui::Button::new("Bk 64")
                            .small()
                            .selected(!self.ui_bank_65),
                    )
                    .clicked()
                {
                    self.ui_bank_65 = false;
                }
                if ui
                    .add(egui::Button::new("Bk 65").small().selected(self.ui_bank_65))
                    .clicked()
                {
                    self.ui_bank_65 = true;
                }
                ui.add(
                    egui::DragValue::new(&mut self.ui_program)
                        .range(0..=127)
                        .prefix("PC "),
                );
                if ui.small_button("Recall").clicked() {
                    ctx.push_cmd(Sc88ProCmd::RecallUserInstrument {
                        part: part_idx,
                        bank_65: self.ui_bank_65,
                        program: self.ui_program,
                    });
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
                self.render_program_pane(ui, w2, top_h, part_idx, cur_map, cur_bank, cur_prog, ctx);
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

    pub(super) fn map_enabled(&self, map: ToneMap) -> bool {
        match map {
            ToneMap::Sc88Pro => self.filter_sc88pro,
            ToneMap::Sc88 => self.filter_sc88,
            ToneMap::Sc55 => self.filter_sc55,
        }
    }

    pub(super) fn tone_matches_filters(&self, t: &ToneEntry) -> bool {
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

pub(super) fn browser_pane_frame(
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
pub(super) fn selectable_list_row(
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

pub(super) fn assign_tone(ctx: &mut HostUiContext<'_, Sc88Pro>, part_idx: u8, t: &ToneEntry) {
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
