//! Drum Set & Default GS Drum Note browser panes.

use egui::{Color32, RichText, Vec2};
use midi_host_core::AuditionTrigger;
use midi_host_ui::HostUiContext;

use crate::data::{catalog, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd};
use crate::ui::{fuzzy_score, map_accent_color, map_short_label, midi_note_name, Sc88ProUi};

use super::browser_pane_frame;

impl Sc88ProUi {
    pub(super) fn render_drum_browser(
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
    pub(super) fn render_drum_kits_pane(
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

    pub(super) fn render_drum_notes_pane(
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
}
