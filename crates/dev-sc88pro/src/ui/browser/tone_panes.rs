//! Three-pane Melodic Tone Browser panes & grouped cross-family search results.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Stroke, Vec2};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, ToneEntry, ToneMap};
use crate::driver::Sc88Pro;
use crate::tags::{ToneKey, ToneTagStore};
use crate::ui::{fuzzy_score, map_accent_color, map_short_label, Sc88ProUi};

use super::{assign_tone, browser_pane_frame, selectable_list_row, FAMILY_META};

type MapToneTrio<'a> = (
    Option<&'a ToneEntry>,
    Option<&'a ToneEntry>,
    Option<&'a ToneEntry>,
);

impl Sc88ProUi {
    pub(super) fn render_three_pane_tone_browser(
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

    pub(super) fn render_family_pane(&mut self, ui: &mut egui::Ui, width: f32, height: f32) {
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
    pub(super) fn render_program_pane(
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
    pub(super) fn render_variations_pane(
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

            let mut by_bank: BTreeMap<u8, MapToneTrio<'_>> = BTreeMap::new();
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
                egui::ScrollArea::both()
                    .id_salt("browser_variations_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_header_row(ui);
                        ui.add_space(2.0);
                        render_rows(ui, ctx, tone_tags);
                    });
            } else {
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

    pub(super) fn render_grouped_search_results(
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
                    entries.sort_by_key(|b| Reverse(b.0));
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
