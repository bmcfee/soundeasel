//! Per-note GS Drum Setup editor (`41 m1 rr .. 41 m9 rr`) for Drum Map 1 and Drum Map 2.

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Vec2};
use midi_host_core::AuditionTrigger;
use midi_host_ui::HostUiContext;

use crate::data::catalog;
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::DrumNoteField;
use crate::ui::{format_pan_gs, fuzzy_score, midi_note_name, Sc88ProUi};

const MUTUAL_EXCLUSION_TIP: &str =
    "SC-88Pro manual (p. 199/201): Chorus Send and Delay Send cannot be used simultaneously for a single drum instrument.";

impl Sc88ProUi {
    pub(crate) fn render_drum_editor_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let compact_viewport = ui.available_width() < 760.0 || ui.available_height() < 340.0;
        if compact_viewport {
            egui::ScrollArea::vertical()
                .id_salt("drum_editor_compact_scroll")
                .min_scrolled_height(0.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.render_drum_editor_body(ui, device, ctx);
                });
        } else {
            self.render_drum_editor_body(ui, device, ctx);
        }
    }

    fn render_drum_editor_body(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let active_map = state.selected_drum_map.min(1);
        let selected_note = state.selected_drum_note & 0x7F;
        let cat = catalog();
        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        // Determine parts driving Map 1 (0) and Map 2 (1) and the audition channel for active_map.
        let mut map_parts: [Vec<String>; 2] = [Vec::new(), Vec::new()];
        let mut map_part_indices: [Vec<u8>; 2] = [Vec::new(), Vec::new()];
        let mut audition_ch: Option<u8> = None;
        for (idx, part) in state.parts.iter().enumerate() {
            if let Some(m) = part.effective_rhythm_mode().drum_map_index() {
                let kit = cat
                    .find_drum_set(part.map, part.program)
                    .map(|d| d.name.as_str())
                    .unwrap_or("Drum Kit");
                map_parts[usize::from(m)].push(format!("P{:02}: {kit}", idx + 1));
                map_part_indices[usize::from(m)].push(idx as u8);
                if m == active_map
                    && part.midi_channel < 16
                    && (audition_ch.is_none() || usize::from(state.selected_part) == idx)
                {
                    audition_ch = Some(part.midi_channel);
                }
            }
        }

        // Row 1: Map switcher, range toggle, Modified-Only filter, Search, Reset Map
        ui.horizontal_wrapped(|ui| {
            ui.set_max_width(viewport_w);
            ui.label(RichText::new("Drum Map:").strong());
            for m in 0u8..2u8 {
                let n_ovr = state.drum_maps[usize::from(m)].len();
                let lbl = if n_ovr > 0 {
                    format!("Map {} ({n_ovr})", m + 1)
                } else {
                    format!("Map {}", m + 1)
                };
                let tip = if map_parts[usize::from(m)].is_empty() {
                    format!("Drum Map {} (no part currently assigned)", m + 1)
                } else {
                    format!(
                        "Drum Map {} — driven by {}",
                        m + 1,
                        map_parts[usize::from(m)].join(", ")
                    )
                };
                if ui
                    .selectable_label(active_map == m, lbl)
                    .on_hover_text(tip)
                    .clicked()
                    && active_map != m
                {
                    ctx.push_cmd(Sc88ProCmd::SelectDrumNote {
                        map: m,
                        note: selected_note,
                    });
                    ctx.unlatch_context_bank();
                }
            }

            ui.separator();
            ui.toggle_value(&mut self.drum_show_all_128, "Full 0..127")
                .on_hover_text("Toggle between Standard GS range (27..87) and all 128 MIDI notes");
            ui.toggle_value(&mut self.drum_modified_only, "Modified Only")
                .on_hover_text("Show only drum notes with sparse overrides");

            ui.separator();
            ui.label(RichText::new("Search:").strong());
            ui.add(
                egui::TextEdit::singleline(&mut self.drum_search)
                    .hint_text("Kick, Snare, 36, C2...")
                    .desired_width(150.0),
            );
            if !self.drum_search.is_empty() && ui.button("X").clicked() {
                self.drum_search.clear();
            }

            ui.separator();
            let has_any = !state.drum_maps[usize::from(active_map)].is_empty();
            if ui
                .add_enabled(has_any, egui::Button::new("Reset Map"))
                .on_hover_text("Clear all per-note overrides on the active Drum Map")
                .clicked()
            {
                ctx.push_cmd(Sc88ProCmd::ResetDrumMap(active_map));
                ctx.unlatch_context_bank();
                ctx.set_status(format!("Reset Drum Map {} overrides", active_map + 1));
            }
        });

        // Row 2: Selected drum note & Context Bank readout strip
        let sel_name = cat
            .find_drum_note(selected_note)
            .map(|n| n.name.as_str())
            .unwrap_or("User / Unmapped Note");
        let drivers_txt = if map_parts[usize::from(active_map)].is_empty() {
            "No part assigned to this map (assign via Mixer or Part Synth)".to_string()
        } else {
            map_parts[usize::from(active_map)].join(" • ")
        };
        Frame::new()
            .fill(Color32::from_rgb(23, 27, 34))
            .stroke(Stroke::new(1.0, Color32::from_rgb(52, 60, 74)))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Selected: #{selected_note:03} ({}) {sel_name}",
                            midi_note_name(selected_note)
                        ))
                        .strong()
                        .size(11.0)
                        .color(Color32::from_rgb(155, 210, 255)),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new("Bank: Pitch | Level | Pan | Rev | Cho | Del | Excl | Gate")
                            .monospace()
                            .size(10.0)
                            .weak(),
                    );
                    ui.separator();
                    ui.label(RichText::new(drivers_txt).size(10.5).weak());
                    for &drv_part in &map_part_indices[usize::from(active_map)] {
                        ui.separator();
                        ui.label(RichText::new(format!("P{:02} Out:", drv_part + 1)).size(10.5))
                            .on_hover_text("SC-88Pro Output Assign is per-part (40 4x 21, manual pp. 29 & 199); Drum Setup ends at 41 m9 rr");
                        let mut out_val = state.parts[usize::from(drv_part)].output_assign;
                        if ctx.learnable_combo(
                            ui,
                            device,
                            ("drum_part_out_assign", active_map, drv_part),
                            Sc88ProParamId::PartOutputAssign(drv_part),
                            &mut out_val,
                            &[(0, "1"), (1, "2"), (2, "2L"), (3, "2R")],
                            0,
                            46.0,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                id: Sc88ProParamId::PartOutputAssign(drv_part),
                                value: out_val,
                            });
                        }
                    }
                });
            });

        ui.add_space(4.0);

        let note_range = if self.drum_show_all_128 {
            0u8..=127u8
        } else {
            27u8..=87u8
        };

        egui::ScrollArea::both()
            .id_salt(("drum_editor_table", active_map))
            .min_scrolled_height(0.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let grid_resp = egui::Grid::new(("drum_editor_grid", active_map))
                    .striped(true)
                    .spacing([5.0, 3.0])
                    .show(ui, |ui| {
                        for h in [
                            "Note", "", "Instrument", "On", "Gate", "Pitch", "Level", "Pan", "Rnd",
                            "Rev", "Cho", "Del", "Excl", "Reset",
                        ] {
                            ui.label(
                                RichText::new(h)
                                    .strong()
                                    .size(11.0)
                                    .color(Color32::from_gray(205)),
                            );
                        }
                        ui.end_row();

                        let mut row_count = 0usize;
                        for note in note_range {
                            let ovr = state.drum_maps[usize::from(active_map)].get(&note);
                            let is_modified = ovr.is_some_and(|d| !d.is_empty());
                            if self.drum_modified_only && !is_modified {
                                continue;
                            }

                            let info = cat.find_drum_note(note);
                            let inst_name = info.map(|n| n.name.as_str()).unwrap_or("—");
                            if !self.drum_search.trim().is_empty() {
                                let hay = format!(
                                    "{note} {} {inst_name}",
                                    midi_note_name(note)
                                );
                                if fuzzy_score(&self.drum_search, &hay).is_none() {
                                    continue;
                                }
                            }
                            row_count += 1;

                            let is_sel = selected_note == note;
                            let note_lbl = format!("{note:03} {}", midi_note_name(note));
                            let note_text = if is_sel {
                                RichText::new(note_lbl)
                                    .monospace()
                                    .strong()
                                    .color(Color32::WHITE)
                            } else {
                                RichText::new(note_lbl).monospace().size(11.0)
                            };
                            if ui
                                .add(
                                    egui::Button::new(note_text)
                                        .min_size(Vec2::new(60.0, 21.0))
                                        .selected(is_sel),
                                )
                                .on_hover_text("Focus this drum note for the 8-knob Context Bank")
                                .clicked()
                                && !is_sel
                            {
                                ctx.push_cmd(Sc88ProCmd::SelectDrumNote {
                                    map: active_map,
                                    note,
                                });
                                ctx.unlatch_context_bank();
                            }

                            let aud_btn = ui
                                .add_enabled(
                                    audition_ch.is_some(),
                                    egui::Button::new("▶").small(),
                                )
                                .on_hover_text(match audition_ch {
                                    Some(ch) => format!(
                                        "Audition note {note} ({inst_name}) on MIDI Ch {}",
                                        ch + 1
                                    ),
                                    None => format!(
                                        "Assign a part with an active MIDI channel to Drum Map {} to audition",
                                        active_map + 1
                                    ),
                                });
                            if aud_btn.clicked() {
                                if !is_sel {
                                    ctx.push_cmd(Sc88ProCmd::SelectDrumNote {
                                        map: active_map,
                                        note,
                                    });
                                    ctx.unlatch_context_bank();
                                }
                                if let Some(ch) = audition_ch {
                                    ctx.trigger_audition(AuditionTrigger::single_note(
                                        state.port, ch, note, 112, 220,
                                    ));
                                }
                            }

                            let inst_resp = ui.add_sized(
                                Vec2::new(128.0, 21.0),
                                egui::Button::new(
                                    RichText::new(inst_name).size(11.5).color(if is_sel {
                                        Color32::WHITE
                                    } else if is_modified {
                                        Color32::from_rgb(250, 215, 130)
                                    } else {
                                        Color32::from_gray(220)
                                    }),
                                )
                                .selected(is_sel)
                                .truncate(),
                            );
                            if inst_resp.clicked() && !is_sel {
                                ctx.push_cmd(Sc88ProCmd::SelectDrumNote {
                                    map: active_map,
                                    note,
                                });
                                ctx.unlatch_context_bank();
                            }

                            let read_field = |field: DrumNoteField| -> u8 {
                                ovr.and_then(|d| d.get(field))
                                    .unwrap_or_else(|| field.default_raw(note))
                            };

                            // On (41 m8 rr)
                            let mut rx_on = read_field(DrumNoteField::RxNoteOn) != 0;
                            let on_lbl = if rx_on { "On" } else { "Mute" };
                            let id_on = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::RxNoteOn,
                            };
                            if ctx.learnable_toggle_button(
                                ui,
                                device,
                                id_on,
                                &mut rx_on,
                                on_lbl,
                                true,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_on,
                                    value: u8::from(rx_on),
                                });
                            }

                            // Gate / RxNoteOff (41 m7 rr)
                            let mut rx_off = read_field(DrumNoteField::RxNoteOff) != 0;
                            let gate_lbl = if rx_off { "Gate" } else { "1Sh" };
                            let id_gate = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::RxNoteOff,
                            };
                            if ctx.learnable_toggle_button(
                                ui,
                                device,
                                id_gate,
                                &mut rx_off,
                                gate_lbl,
                                false,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_gate,
                                    value: u8::from(rx_off),
                                });
                            }

                            // Pitch Coarse (41 m1 rr)
                            let mut pitch = read_field(DrumNoteField::PitchCoarse);
                            let id_pitch = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::PitchCoarse,
                            };
                            if ctx.learnable_drag(
                                ui,
                                device,
                                id_pitch,
                                &mut pitch,
                                0..=127,
                                DrumNoteField::PitchCoarse.default_raw(note),
                                0.35,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_pitch,
                                    value: pitch,
                                });
                            }

                            // Level (41 m2 rr)
                            let mut level = read_field(DrumNoteField::Level);
                            let id_lvl = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::Level,
                            };
                            if ctx.learnable_drag(ui, device, id_lvl, &mut level, 0..=127, 127, 0.5)
                            {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_lvl,
                                    value: level,
                                });
                            }

                            // Pan (41 m4 rr): clamped 1..=127 in drag + explicit Rnd toggle for 0x00
                            let raw_pan = read_field(DrumNoteField::Pan);
                            let is_rnd_pan = raw_pan == 0;
                            let mut pan_clamped = if is_rnd_pan { 64 } else { raw_pan.clamp(1, 127) };
                            let id_pan = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::Pan,
                            };
                            if ctx.learnable_drag(
                                ui,
                                device,
                                id_pan,
                                &mut pan_clamped,
                                1..=127,
                                64,
                                0.5,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_pan,
                                    value: pan_clamped,
                                });
                            }
                            if ui
                                .add(egui::Button::new("Rnd").small().selected(is_rnd_pan))
                                .on_hover_text(format!(
                                    "Toggle Random Pan (current: {})",
                                    format_pan_gs(raw_pan)
                                ))
                                .clicked()
                            {
                                let next_pan = if is_rnd_pan { 64 } else { 0 };
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_pan,
                                    value: next_pan,
                                });
                                ctx.unlatch_param(device, &id_pan);
                            }

                            // Reverb Send (41 m5 rr)
                            let mut rev = read_field(DrumNoteField::ReverbSend);
                            let id_rev = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::ReverbSend,
                            };
                            if ctx.learnable_drag(ui, device, id_rev, &mut rev, 0..=127, 64, 0.5) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_rev,
                                    value: rev,
                                });
                            }

                            // Chorus Send (41 m6 rr)
                            let mut cho = read_field(DrumNoteField::ChorusSend);
                            let id_cho = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::ChorusSend,
                            };
                            ui.scope(|ui| {
                                let changed = ctx.learnable_drag(
                                    ui,
                                    device,
                                    id_cho,
                                    &mut cho,
                                    0..=127,
                                    0,
                                    0.5,
                                );
                                if changed {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: id_cho,
                                        value: cho,
                                    });
                                }
                            })
                            .response
                            .on_hover_text(MUTUAL_EXCLUSION_TIP);

                            // Delay Send (41 m9 rr)
                            let mut del = read_field(DrumNoteField::DelaySend);
                            let id_del = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::DelaySend,
                            };
                            let both_cho_del = cho > 0 && del > 0;
                            ui.horizontal(|ui| {
                                if ctx.learnable_drag(
                                    ui,
                                    device,
                                    id_del,
                                    &mut del,
                                    0..=127,
                                    0,
                                    0.5,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                        id: id_del,
                                        value: del,
                                    });
                                }
                                if both_cho_del {
                                    ui.label(
                                        RichText::new("!")
                                            .strong()
                                            .color(Color32::from_rgb(0xFF, 0xA9, 0x0E)),
                                    )
                                    .on_hover_text(MUTUAL_EXCLUSION_TIP);
                                }
                            })
                            .response
                            .on_hover_text(MUTUAL_EXCLUSION_TIP);

                            // Exclusive / Assign Group (41 m3 rr)
                            let mut exc = read_field(DrumNoteField::AssignGroup);
                            let id_exc = Sc88ProParamId::DrumNote {
                                map: active_map,
                                note,
                                field: DrumNoteField::AssignGroup,
                            };
                            if ctx.learnable_drag(
                                ui,
                                device,
                                id_exc,
                                &mut exc,
                                0..=127,
                                DrumNoteField::AssignGroup.default_raw(note),
                                0.35,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: id_exc,
                                    value: exc,
                                });
                            }

                            // Per-row reset button
                            if ui
                                .add_enabled(is_modified, egui::Button::new("Reset").small())
                                .on_hover_text("Clear overrides for this note")
                                .clicked()
                            {
                                ctx.push_cmd(Sc88ProCmd::ResetDrumNote {
                                    map: active_map,
                                    note,
                                });
                                ctx.unlatch_context_bank();
                            }

                            ui.end_row();
                        }

                        if row_count == 0 {
                            ui.label(RichText::new("No matching drum notes").weak());
                            ui.end_row();
                        }
                    });
                #[cfg(test)]
                {
                    self.last_content_width = self.last_content_width.max(grid_resp.response.rect.width());
                }
                let _ = grid_resp;
            });
    }
}
