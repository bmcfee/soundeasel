//! Roland SC-88Pro `egui` editor UI implementing [`midi_host_ui::SynthUi`].
//!
//! Pure `egui` (no MIDI I/O or host dependencies) so the exact same UI compiles
//! for both standalone (`eframe`) and CLAP (`nice-plug-egui`) targets.

use egui::{Color32, CornerRadius, Pos2, RichText, Sense, Stroke, Vec2};
use midi_host_ui::{HostUiContext, SynthUi};

use crate::data::{catalog, EfxControlKind, EfxParameter, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProParamId};
use crate::state::Sc88ProState;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sc88ProTab {
    #[default]
    Mixer = 0,
    Browser = 1,
    PartSynth = 2,
    Efx = 3,
}

/// Pure-`egui` editor UI state for the Roland SC-88Pro.
#[derive(Clone, Debug)]
pub struct Sc88ProUi {
    active_tab: Sc88ProTab,
    // Tone & Drum Browser state
    browser_query: String,
    filter_sc88pro: bool,
    filter_sc88: bool,
    filter_sc55: bool,
    selected_category: Option<String>,
    // EFX browser state
    efx_search: String,
}

impl Default for Sc88ProUi {
    fn default() -> Self {
        Self {
            active_tab: Sc88ProTab::Mixer,
            browser_query: String::new(),
            filter_sc88pro: true,
            filter_sc88: true,
            filter_sc55: true,
            selected_category: None,
            efx_search: String::new(),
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

        match self.active_tab {
            Sc88ProTab::Mixer => self.render_mixer_tab(ui, device, ctx),
            Sc88ProTab::Browser => self.render_browser_tab(ui, ctx),
            Sc88ProTab::PartSynth => self.render_part_synth_tab(ui, device, ctx),
            Sc88ProTab::Efx => self.render_efx_tab(ui, device, ctx),
        }
    }
}

impl Sc88ProUi {
    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, Sc88Pro>) {
        let state = ctx.device_state();
        let active_part = state.selected_part.min(15);
        let active_tone_label = current_part_voice_label(state, active_part);
        let current_dev_id = state.device_id;

        ui.horizontal_wrapped(|ui| {
            // 4 primary tabs
            for (tab, label) in [
                (Sc88ProTab::Mixer, "Mixer (16 Parts)"),
                (Sc88ProTab::Browser, "Tone & Drum Browser"),
                (Sc88ProTab::PartSynth, "Part Synth"),
                (Sc88ProTab::Efx, "Insertion Effect (EFX)"),
            ] {
                if ui.selectable_label(self.active_tab == tab, label).clicked()
                    && self.active_tab != tab
                {
                    self.active_tab = tab;
                    ctx.unlatch_context_bank();
                }
            }

            ui.separator();

            // Active part readout
            ui.label(
                RichText::new(format!(
                    "Active: Part {} ({active_tone_label})",
                    active_part + 1
                ))
                .strong(),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // Device ID selector (Roland displays 1..=32 for 0x00..=0x1F; factory default = 17 / 0x10)
                let mut new_dev_id: Option<u8> = None;
                egui::ComboBox::from_id_salt("sc88pro_device_id")
                    .selected_text(format!("{} (0x{:02X})", current_dev_id + 1, current_dev_id))
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for id in 0u8..=0x1Fu8 {
                            let label = format!("{} (0x{id:02X})", id + 1);
                            if ui.selectable_label(current_dev_id == id, label).clicked() {
                                new_dev_id = Some(id);
                            }
                        }
                    });
                ui.label("Device ID:");

                if let Some(id) = new_dev_id {
                    ctx.push_cmd(Sc88ProCmd::SetDeviceId { device_id: id });
                    ctx.set_status(format!("Roland Device ID set to {} (0x{id:02X})", id + 1));
                }
            });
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

        egui::ScrollArea::both()
            .id_salt("mixer_scroll")
            .show(ui, |ui| {
                egui::Grid::new("sc88pro_mixer_grid")
                    .striped(true)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        // Header row
                        for h in [
                            "Part", "Ch", "Tone / Drum Set", "Level", "Pan", "Rev", "Cho", "Dly",
                            "EFX", "M", "S",
                        ] {
                            ui.strong(h);
                        }
                        ui.end_row();

                        for part_idx in 0u8..16u8 {
                            let p = &state.parts[usize::from(part_idx)];
                            let is_selected = state.selected_part == part_idx;
                            let is_silenced = p.muted || (any_solo && !p.soloed);

                            // Part # button (click-to-select active part)
                            let part_btn = if is_selected {
                                RichText::new(format!("P{:02}", part_idx + 1)).strong()
                            } else {
                                RichText::new(format!("P{:02}", part_idx + 1))
                            };
                            if ui.selectable_label(is_selected, part_btn).clicked()
                                && state.selected_part != part_idx
                            {
                                ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                                ctx.unlatch_context_bank();
                            }

                            // MIDI Channel selector (0..15 = Ch 1..16, 16 = OFF)
                            let ch_text = if p.midi_channel < 16 {
                                format!("{}", p.midi_channel + 1)
                            } else {
                                "OFF".to_string()
                            };
                            egui::ComboBox::from_id_salt(("mixer_ch", part_idx))
                                .selected_text(ch_text)
                                .width(50.0)
                                .show_ui(ui, |ui| {
                                    for ch in 0u8..=16u8 {
                                        let lbl = if ch < 16 {
                                            format!("{}", ch + 1)
                                        } else {
                                            "OFF".to_string()
                                        };
                                        if ui.selectable_label(p.midi_channel == ch, lbl).clicked()
                                        {
                                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                                id: Sc88ProParamId::PartRxChannel(part_idx),
                                                value: ch,
                                            });
                                        }
                                    }
                                });

                            // Tone / Drum name (click selects part)
                            let voice_label = current_part_voice_label(&state, part_idx);
                            let mut voice_text = RichText::new(voice_label);
                            if is_silenced {
                                voice_text = voice_text.weak();
                            }
                            if ui
                                .add(egui::Button::new(voice_text).frame(is_selected))
                                .on_hover_text(
                                    "Click to select part (right-click any control for MIDI Learn)",
                                )
                                .clicked()
                                && state.selected_part != part_idx
                            {
                                ctx.push_cmd(Sc88ProCmd::SelectPart { part: part_idx });
                                ctx.unlatch_context_bank();
                            }

                            // Level (learnable slider)
                            let mut level = p.level;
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

                            // Pan (learnable slider)
                            let mut pan = p.pan;
                            if ctx.learnable_slider(
                                ui,
                                device,
                                Sc88ProParamId::PartPan(part_idx),
                                &mut pan,
                                0..=127,
                                64,
                                Some(format_pan_gs),
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::PartPan(part_idx),
                                    value: pan,
                                });
                            }

                            // Reverb / Chorus / Delay sends (learnable drags)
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

                            // EFX assign toggle (learnable toggle button)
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

                            // Mute toggle
                            let mute_btn = egui::Button::new("M").selected(p.muted);
                            if ui.add(mute_btn).on_hover_text("Mute part").clicked() {
                                ctx.push_cmd(Sc88ProCmd::SetPartMute {
                                    part: part_idx,
                                    muted: !p.muted,
                                });
                            }

                            // Solo toggle
                            let solo_btn = egui::Button::new("S").selected(p.soloed);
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

    fn render_browser_tab(&mut self, ui: &mut egui::Ui, ctx: &mut HostUiContext<'_, Sc88Pro>) {
        let state = ctx.device_state().clone();
        let part_idx = state.selected_part.min(15);
        let part = &state.parts[usize::from(part_idx)];
        let is_rhythm = part.rhythm_map != 0;
        let cat = catalog();

        // Top controls: target part selector + rhythm mode + map chips + search
        ui.horizontal_wrapped(|ui| {
            ui.label("Target Part:");
            egui::ComboBox::from_id_salt("browser_part_sel")
                .selected_text(format!(
                    "Part {} ({})",
                    part_idx + 1,
                    current_part_voice_label(&state, part_idx)
                ))
                .width(230.0)
                .show_ui(ui, |ui| {
                    for i in 0u8..16u8 {
                        let lbl = format!("Part {} ({})", i + 1, current_part_voice_label(&state, i));
                        if ui.selectable_label(part_idx == i, lbl).clicked() && part_idx != i {
                            ctx.push_cmd(Sc88ProCmd::SelectPart { part: i });
                            ctx.unlatch_context_bank();
                        }
                    }
                });

            ui.separator();
            ui.label("Mode:");
            for (rm, lbl) in [(0u8, "Tone"), (1u8, "Drum Map 1"), (2u8, "Drum Map 2")] {
                if ui.selectable_label(part.rhythm_map == rm, lbl).clicked() {
                    ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                        id: Sc88ProParamId::PartRhythmMap(part_idx),
                        value: rm,
                    });
                }
            }

            ui.separator();
            ui.label("Maps:");
            ui.toggle_value(&mut self.filter_sc88pro, "SC-88Pro");
            ui.toggle_value(&mut self.filter_sc88, "SC-88");
            ui.toggle_value(&mut self.filter_sc55, "SC-55");
        });

        ui.horizontal_wrapped(|ui| {
            ui.label("Search:");
            ui.add(
                egui::TextEdit::singleline(&mut self.browser_query)
                    .hint_text("Fuzzy search name, category, PC/Bank...")
                    .desired_width(280.0),
            );
            if !self.browser_query.is_empty() && ui.button("Clear").clicked() {
                self.browser_query.clear();
            }

            if !is_rhythm {
                ui.separator();
                ui.label("Category:");
                let mut categories: Vec<&str> = Vec::new();
                for t in &cat.tones.tones {
                    if !categories.contains(&t.instrument_category.as_str()) {
                        categories.push(t.instrument_category.as_str());
                    }
                }
                let cat_label = self.selected_category.as_deref().unwrap_or("All Categories");
                egui::ComboBox::from_id_salt("browser_category_sel")
                    .selected_text(cat_label)
                    .width(170.0)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(self.selected_category.is_none(), "All Categories")
                            .clicked()
                        {
                            self.selected_category = None;
                        }
                        for c in &categories {
                            let selected = self.selected_category.as_deref() == Some(*c);
                            if ui.selectable_label(selected, *c).clicked() {
                                self.selected_category = Some((*c).to_string());
                            }
                        }
                    });
            }
        });

        ui.separator();

        if is_rhythm {
            // Drum Set browser + default GS drum note reference side-by-side
            ui.columns(2, |cols| {
                cols[0].heading("Preset Drum Sets");
                let mut matches: Vec<_> = cat
                    .drums
                    .drum_sets
                    .iter()
                    .filter(|d| self.map_enabled(d.map))
                    .filter_map(|d| {
                        let hay = format!(
                            "{} {} pc{}",
                            d.name,
                            map_short_label(d.map),
                            d.program + 1
                        );
                        fuzzy_score(&self.browser_query, &hay).map(|score| (score, d))
                    })
                    .collect();
                if !self.browser_query.trim().is_empty() {
                    matches.sort_by(|a, b| b.0.cmp(&a.0));
                }

                cols[0].label(format!("{} drum set(s) shown — click to assign", matches.len()));
                egui::ScrollArea::vertical()
                    .id_salt("drum_set_list")
                    .show(&mut cols[0], |ui| {
                        egui::Grid::new("drum_set_grid")
                            .striped(true)
                            .spacing([8.0, 3.0])
                            .show(ui, |ui| {
                                ui.strong("Map");
                                ui.strong("PC");
                                ui.strong("Drum Set");
                                ui.end_row();
                                for (_, d) in matches {
                                    let is_cur = part.map == d.map && part.program == d.program;
                                    ui.monospace(map_short_label(d.map));
                                    ui.monospace(format!("{:03}", d.program + 1));
                                    let mut label = d.name.clone();
                                    if d.random_variation {
                                        label.push_str(" [RND]");
                                    }
                                    if ui.selectable_label(is_cur, label).clicked() {
                                        ctx.push_cmd(Sc88ProCmd::SelectDrumSet {
                                            part: part_idx,
                                            map: d.map,
                                            program: d.program,
                                        });
                                        ctx.set_status(format!(
                                            "Part {} -> {} ({} PC {})",
                                            part_idx + 1,
                                            d.name,
                                            map_short_label(d.map),
                                            d.program + 1
                                        ));
                                    }
                                    ui.end_row();
                                }
                            });
                    });

                cols[1].heading("Default GS Drum Note Map (STANDARD 1)");
                egui::ScrollArea::vertical()
                    .id_salt("drum_notes_list")
                    .show(&mut cols[1], |ui| {
                        egui::Grid::new("drum_notes_grid")
                            .striped(true)
                            .spacing([8.0, 2.0])
                            .show(ui, |ui| {
                                ui.strong("Note");
                                ui.strong("Instrument");
                                ui.strong("EXC");
                                ui.end_row();
                                for n in &cat.drums.default_gs_drum_notes {
                                    ui.monospace(format!("{:3} ({})", n.note, midi_note_name(n.note)));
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
            });
        } else {
            // Melodic Tone browser
            let mut matches: Vec<_> = cat
                .tones
                .tones
                .iter()
                .filter(|t| self.map_enabled(t.map))
                .filter(|t| {
                    self.selected_category
                        .as_deref()
                        .map_or(true, |c| t.instrument_category == c)
                })
                .filter_map(|t| {
                    let hay = format!(
                        "{} {} {} pc{} bank{}",
                        t.name,
                        t.instrument_category,
                        map_short_label(t.map),
                        t.program + 1,
                        t.bank_msb
                    );
                    fuzzy_score(&self.browser_query, &hay).map(|score| (score, t))
                })
                .collect();

            if !self.browser_query.trim().is_empty() {
                matches.sort_by(|a, b| b.0.cmp(&a.0));
            }

            ui.label(format!(
                "{} tone(s) matched (click any row to assign to Part {})",
                matches.len(),
                part_idx + 1
            ));

            egui::ScrollArea::vertical()
                .id_salt("tone_browser_list")
                .show(ui, |ui| {
                    egui::Grid::new("tone_browser_grid")
                        .striped(true)
                        .spacing([10.0, 3.0])
                        .show(ui, |ui| {
                            ui.strong("Map");
                            ui.strong("PC");
                            ui.strong("Bank");
                            ui.strong("Tone Name");
                            ui.strong("Category");
                            ui.strong("Info");
                            ui.end_row();

                            for (_, t) in matches.into_iter().take(400) {
                                let is_cur = part.map == t.map
                                    && part.bank_msb == t.bank_msb
                                    && part.program == t.program;
                                ui.monospace(map_short_label(t.map));
                                ui.monospace(format!("{:03}", t.program + 1));
                                ui.monospace(format!("{:03}", t.bank_msb));
                                if ui.selectable_label(is_cur, &t.name).clicked() {
                                    ctx.push_cmd(Sc88ProCmd::SelectTone {
                                        part: part_idx,
                                        map: t.map,
                                        bank_msb: t.bank_msb,
                                        program: t.program,
                                    });
                                    ctx.set_status(format!(
                                        "Part {} -> {} ({} PC {:03} / CC00 {:03})",
                                        part_idx + 1,
                                        t.name,
                                        map_short_label(t.map),
                                        t.program + 1,
                                        t.bank_msb
                                    ));
                                }
                                ui.label(&t.instrument_category);
                                let mut tags = format!("{}v", t.voices);
                                if t.legato {
                                    tags.push_str(" LEG");
                                }
                                if t.percussive {
                                    tags.push_str(" PERC");
                                }
                                ui.monospace(tags);
                                ui.end_row();
                            }
                        });
                });
        }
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

        // Part selector strip
        ui.horizontal_wrapped(|ui| {
            ui.label("Part:");
            for i in 0u8..16u8 {
                if ui
                    .selectable_label(part_idx == i, format!("P{:02}", i + 1))
                    .clicked()
                    && part_idx != i
                {
                    ctx.push_cmd(Sc88ProCmd::SelectPart { part: i });
                    ctx.unlatch_context_bank();
                }
            }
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
        });

        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("part_synth_scroll")
            .show(ui, |ui| {
                ui.columns(2, |cols| {
                    // Left column: TVF + TVA sliders + vector plots
                    cols[0].group(|ui| {
                        ui.heading("TVF (Time Variant Filter)");
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Cutoff Freq",
                            Sc88ProParamId::PartCutoff(part_idx),
                            p.cutoff,
                            0,
                            127,
                            64,
                            "",
                        );
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Resonance",
                            Sc88ProParamId::PartResonance(part_idx),
                            p.resonance,
                            0,
                            127,
                            64,
                            "",
                        );
                        draw_tvf_plot(ui, p.cutoff, p.resonance);
                    });

                    cols[0].add_space(6.0);

                    cols[0].group(|ui| {
                        ui.heading("TVA / TVF Envelope Offsets");
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Attack",
                            Sc88ProParamId::PartAttack(part_idx),
                            p.attack,
                            0,
                            127,
                            64,
                            "",
                        );
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Decay",
                            Sc88ProParamId::PartDecay(part_idx),
                            p.decay,
                            0,
                            127,
                            64,
                            "",
                        );
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Release",
                            Sc88ProParamId::PartRelease(part_idx),
                            p.release,
                            0,
                            127,
                            64,
                            "",
                        );
                        draw_tva_envelope_plot(ui, p.attack, p.decay, p.release);
                    });

                    // Right column: Part FX Sends (Bank B6-B8) + Vibrato + Pitch/Tuning + Portamento
                    cols[1].group(|ui| {
                        ui.heading("Part System FX Sends");
                        for (label, cur, def, id) in [
                            ("Reverb Send:", p.reverb_send, 40, Sc88ProParamId::PartReverbSend(part_idx)),
                            ("Chorus Send:", p.chorus_send, 0, Sc88ProParamId::PartChorusSend(part_idx)),
                            ("Delay Send:", p.delay_send, 0, Sc88ProParamId::PartDelaySend(part_idx)),
                        ] {
                            let mut val = cur;
                            ui.horizontal(|ui| {
                                ui.label(label);
                                if ctx.learnable_slider::<fn(u8) -> String>(
                                    ui,
                                    device,
                                    id,
                                    &mut val,
                                    0..=127,
                                    def,
                                    None,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: val });
                                }
                            });
                        }
                    });

                    cols[1].add_space(6.0);

                    cols[1].group(|ui| {
                        ui.heading("Vibrato");
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Vibrato Rate",
                            Sc88ProParamId::PartVibratoRate(part_idx),
                            p.vibrato_rate,
                            0,
                            127,
                            64,
                            "",
                        );
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Vibrato Depth",
                            Sc88ProParamId::PartVibratoDepth(part_idx),
                            p.vibrato_depth,
                            0,
                            127,
                            64,
                            "",
                        );
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Vibrato Delay",
                            Sc88ProParamId::PartVibratoDelay(part_idx),
                            p.vibrato_delay,
                            0,
                            127,
                            64,
                            "",
                        );
                    });

                    cols[1].add_space(6.0);

                    cols[1].group(|ui| {
                        ui.heading("Pitch & Tuning");

                        // Pitch Bend Range (40 2x 10: 0x40..=0x58 -> 0..=24 semitones)
                        let mut pb = p.pitch_bend_range;
                        ui.horizontal(|ui| {
                            ui.label("Pitch Bend Range:");
                            if ctx.learnable_slider(
                                ui,
                                device,
                                Sc88ProParamId::PartPitchBendRange(part_idx),
                                &mut pb,
                                0x40..=0x58,
                                0x42,
                                Some(|v: u8| format!("{} st", i32::from(v) - 64)),
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::PartPitchBendRange(part_idx),
                                    value: pb,
                                });
                            }
                        });

                        // Coarse Tune / Key Shift (40 1x 16: 0x28..=0x58 -> -24..=+24 semitones)
                        render_learnable_bipolar_slider(
                            ui,
                            device,
                            ctx,
                            "Coarse Tune",
                            Sc88ProParamId::PartKeyShift(part_idx),
                            p.key_shift,
                            0x28,
                            0x58,
                            64,
                            " st",
                        );

                        // Fine Tune (40 1x 2A: 0..=127 -> -100..=+100 cents)
                        let mut ft = p.fine_tune;
                        ui.horizontal(|ui| {
                            ui.label("Fine Tune:");
                            if ctx.learnable_slider(
                                ui,
                                device,
                                Sc88ProParamId::PartFineTune(part_idx),
                                &mut ft,
                                0..=127,
                                64,
                                Some(|v: u8| {
                                    let cents =
                                        ((f32::from(v) - 64.0) * (100.0 / 64.0)).round() as i32;
                                    format!("{cents:+} ct")
                                }),
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::PartFineTune(part_idx),
                                    value: ft,
                                });
                            }
                        });
                    });

                    cols[1].add_space(6.0);

                    cols[1].group(|ui| {
                        ui.heading("Portamento");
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
                        let mut porta_time = p.portamento_time;
                        ui.horizontal(|ui| {
                            ui.label("Portamento Time (CC#5):");
                            if ctx.learnable_slider::<fn(u8) -> String>(
                                ui,
                                device,
                                Sc88ProParamId::PartPortamentoTime(part_idx),
                                &mut porta_time,
                                0..=127,
                                0,
                                None,
                            ) {
                                ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                    id: Sc88ProParamId::PartPortamentoTime(part_idx),
                                    value: porta_time,
                                });
                            }
                        });
                    });
                });
            });
    }

    fn render_efx_tab(
        &mut self,
        ui: &mut egui::Ui,
        device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let cat = catalog();
        let active_algo = cat.find_efx_by_type(state.efx.type_msb, state.efx.type_lsb);

        // 1. Searchable 64-type EFX selector
        ui.horizontal_wrapped(|ui| {
            ui.label("EFX Type:");
            let current_label = match active_algo {
                Some(a) => format!(
                    "{:02}: {} ({:02X} {:02X})",
                    a.index, a.name, a.type_msb, a.type_lsb
                ),
                None => format!(
                    "00: Thru ({:02X} {:02X})",
                    state.efx.type_msb, state.efx.type_lsb
                ),
            };

            egui::ComboBox::from_id_salt("efx_type_combo")
                .selected_text(current_label)
                .width(260.0)
                .show_ui(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.efx_search)
                            .hint_text("Search 64 EFX algorithms..."),
                    );
                    ui.separator();

                    let is_thru = state.efx.type_msb == 0 && state.efx.type_lsb == 0;
                    if fuzzy_score(&self.efx_search, "00 Thru").is_some()
                        && ui.selectable_label(is_thru, "00: Thru (00 00)").clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::SetEfxType {
                            type_msb: 0x00,
                            type_lsb: 0x00,
                        });
                        ctx.unlatch_context_bank();
                        ctx.set_status("EFX set to 00: Thru");
                    }

                    for algo in &cat.efx.algorithms {
                        let hay = format!("{:02} {} {}", algo.index, algo.name, algo.category);
                        if fuzzy_score(&self.efx_search, &hay).is_none() {
                            continue;
                        }
                        let selected = state.efx.type_msb == algo.type_msb
                            && state.efx.type_lsb == algo.type_lsb;
                        let lbl = format!(
                            "{:02}: {} ({:02X} {:02X})",
                            algo.index, algo.name, algo.type_msb, algo.type_lsb
                        );
                        if ui.selectable_label(selected, lbl).clicked() {
                            ctx.push_cmd(Sc88ProCmd::SetEfxType {
                                type_msb: algo.type_msb,
                                type_lsb: algo.type_lsb,
                            });
                            ctx.unlatch_context_bank();
                            ctx.set_status(format!(
                                "EFX set to {:02}: {} ({:02X} {:02X})",
                                algo.index, algo.name, algo.type_msb, algo.type_lsb
                            ));
                        }
                    }
                });

            if let Some(a) = active_algo {
                ui.label(RichText::new(&a.category).italics().weak());
            }
        });

        // 2. 16-Part EFX Assign toggle strip (learnable toggle buttons)
        ui.horizontal_wrapped(|ui| {
            ui.label("Part EFX Assign:");
            for p_idx in 0u8..16u8 {
                let mut enabled = state.parts[usize::from(p_idx)].efx_enabled;
                if ctx.learnable_toggle_button(
                    ui,
                    device,
                    Sc88ProParamId::PartEfxEnabled(p_idx),
                    &mut enabled,
                    &format!("P{:02}", p_idx + 1),
                    false,
                ) {
                    ctx.push_cmd(Sc88ProCmd::SetPartEfxEnabled {
                        part: p_idx,
                        enabled,
                    });
                }
            }
        });

        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("efx_main_scroll")
            .show(ui, |ui| {
                // 3. Single table-driven parameter renderer driven strictly by data/sc88pro/efx.json
                ui.group(|ui| {
                    ui.heading("Algorithm Parameters");
                    if let Some(algo) = active_algo {
                        egui::Grid::new("efx_param_grid")
                            .striped(true)
                            .num_columns(3)
                            .spacing([12.0, 5.0])
                            .show(ui, |ui| {
                                for param in &algo.parameters {
                                    let slot = param.param_index;
                                    let param_id = Sc88ProParamId::EfxParam(slot);
                                    let cur_val = state.efx.params[usize::from(slot - 1)];

                                    // Column 1: Parameter name + [C1]/[C2] badge
                                    ui.horizontal(|ui| {
                                        ui.label(&param.name);
                                        if let Some(ctrl) = param.efx_control {
                                            ui.monospace(
                                                RichText::new(format!("[C{ctrl}]"))
                                                    .color(Color32::from_rgb(90, 180, 255)),
                                            );
                                        }
                                    });

                                    // Column 2: Learnable control widget driven strictly by control_kind
                                    let mut next_val: Option<u8> = None;
                                    match param.control_kind {
                                        EfxControlKind::Range => {
                                            let mut v = cur_val.clamp(param.min, param.max);
                                            let param_clone = param.clone();
                                            if ctx.learnable_slider(
                                                ui,
                                                device,
                                                param_id,
                                                &mut v,
                                                param.min..=param.max,
                                                param.default,
                                                Some(move |x: u8| format_efx_value(&param_clone, x)),
                                            ) {
                                                next_val = Some(v);
                                            }
                                        }
                                        EfxControlKind::Enum => {
                                            let mut v = cur_val;
                                            let mut options: Vec<(u8, &str)> = param
                                                .enum_labels
                                                .as_ref()
                                                .map(|labels| {
                                                    let mut list: Vec<(u8, &str)> = labels
                                                        .iter()
                                                        .filter_map(|(k, lbl)| {
                                                            k.parse::<u8>()
                                                                .ok()
                                                                .map(|b| (b, lbl.as_str()))
                                                        })
                                                        .collect();
                                                    list.sort_by_key(|(b, _)| *b);
                                                    list
                                                })
                                                .unwrap_or_default();
                                            if options.is_empty() {
                                                options.push((cur_val, "Value"));
                                            }
                                            if ctx.learnable_combo(
                                                ui,
                                                device,
                                                ("efx_enum", algo.index, param.param_index),
                                                param_id,
                                                &mut v,
                                                &options,
                                                param.default,
                                                150.0,
                                            ) {
                                                next_val = Some(v);
                                            }
                                        }
                                        EfxControlKind::Toggle => {
                                            let mut entries: Vec<(u8, &str)> = param
                                                .enum_labels
                                                .as_ref()
                                                .map(|labels| {
                                                    let mut v: Vec<(u8, &str)> = labels
                                                        .iter()
                                                        .filter_map(|(k, lbl)| {
                                                            k.parse::<u8>()
                                                                .ok()
                                                                .map(|b| (b, lbl.as_str()))
                                                        })
                                                        .collect();
                                                    v.sort_by_key(|(b, _)| *b);
                                                    v
                                                })
                                                .unwrap_or_else(|| vec![(0, "Off"), (1, "On")]);
                                            if entries.len() < 2 {
                                                entries = vec![(0, "Off"), (1, "On")];
                                            }
                                            let (off_byte, off_lbl) = entries[0];
                                            let (on_byte, on_lbl) = entries[1];
                                            let mut is_on = cur_val == on_byte;
                                            let def_on = param.default == on_byte;
                                            let label = if is_on { on_lbl } else { off_lbl };
                                            if ctx.learnable_checkbox(
                                                ui, device, param_id, &mut is_on, label, def_on,
                                            ) {
                                                next_val = Some(if is_on { on_byte } else { off_byte });
                                            }
                                        }
                                    }

                                    // Column 3: Roland address & default reset button
                                    ui.horizontal(|ui| {
                                        ui.monospace(
                                            RichText::new(format!(
                                                "40 03 {:02X}",
                                                param.roland_address_lsb
                                            ))
                                            .weak(),
                                        );
                                        if cur_val != param.default
                                            && ui
                                                .small_button("Def")
                                                .on_hover_text(format!(
                                                    "Reset to default ({})",
                                                    format_efx_value(param, param.default)
                                                ))
                                                .clicked()
                                        {
                                            next_val = Some(param.default);
                                        }
                                    });

                                    if let Some(val) = next_val {
                                        ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                                            param_index: slot,
                                            value: val,
                                        });
                                    }

                                    ui.end_row();
                                }
                            });
                    } else {
                        ui.label("EFX is bypassed (00: Thru). Select one of the 64 Insertion Effect algorithms above.");
                    }
                });

                ui.add_space(6.0);

                // 4. EFX Level, System Sends, and EFX Control Source/Depth 1 & 2
                ui.columns(2, |cols| {
                    cols[0].group(|ui| {
                        ui.heading("EFX Output Level & Sends");

                        // Dedicated EFX Output Level (param_index 20 / 40 03 16) when algorithm exposes it
                        if let Some(algo) = active_algo {
                            if let Some(level_param) =
                                algo.parameters.iter().find(|p| p.roland_address_lsb == 0x16)
                            {
                                let mut lvl = state.efx.params[19]
                                    .clamp(level_param.min, level_param.max);
                                ui.horizontal(|ui| {
                                    ui.label("EFX Level (40 03 16):");
                                    if ctx.learnable_slider::<fn(u8) -> String>(
                                        ui,
                                        device,
                                        Sc88ProParamId::EfxParam(20),
                                        &mut lvl,
                                        level_param.min..=level_param.max,
                                        level_param.default,
                                        None,
                                    ) {
                                        ctx.push_cmd(Sc88ProCmd::SetEfxParam {
                                            param_index: 20,
                                            value: lvl,
                                        });
                                    }
                                });
                            }
                        }

                        for (label, cur, def, id) in [
                            (
                                "Send to Reverb (40 03 17):",
                                state.efx.send_to_reverb,
                                40,
                                Sc88ProParamId::EfxSendToReverb,
                            ),
                            (
                                "Send to Chorus (40 03 18):",
                                state.efx.send_to_chorus,
                                0,
                                Sc88ProParamId::EfxSendToChorus,
                            ),
                            (
                                "Send to Delay  (40 03 19):",
                                state.efx.send_to_delay,
                                0,
                                Sc88ProParamId::EfxSendToDelay,
                            ),
                        ] {
                            let mut v = cur;
                            ui.horizontal(|ui| {
                                ui.label(label);
                                if ctx.learnable_slider::<fn(u8) -> String>(
                                    ui, device, id, &mut v, 0..=127, def, None,
                                ) {
                                    ctx.push_cmd(Sc88ProCmd::SetParamRaw { id, value: v });
                                }
                            });
                        }

                        let mut eq_sw = state.efx.send_eq_switch;
                        if ctx.learnable_checkbox(
                            ui,
                            device,
                            Sc88ProParamId::EfxSendEqSwitch,
                            &mut eq_sw,
                            "EFX Send EQ Switch (40 03 1F)",
                            true,
                        ) {
                            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                                id: Sc88ProParamId::EfxSendEqSwitch,
                                value: u8::from(eq_sw),
                            });
                        }
                    });

                    cols[1].group(|ui| {
                        ui.heading("EFX Realtime Control (40 03 1B..1E)");

                        render_efx_control_slot(
                            ui,
                            device,
                            "Control 1 [C1]",
                            state.efx.control_source_1,
                            state.efx.control_depth_1,
                            Sc88ProParamId::EfxControlSource1,
                            Sc88ProParamId::EfxControlDepth1,
                            ctx,
                        );
                        ui.separator();
                        render_efx_control_slot(
                            ui,
                            device,
                            "Control 2 [C2]",
                            state.efx.control_source_2,
                            state.efx.control_depth_2,
                            Sc88ProParamId::EfxControlSource2,
                            Sc88ProParamId::EfxControlDepth2,
                            ctx,
                        );
                    });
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
}

// ---------------------------------------------------------------------------
// Formatting, fuzzy search, and vector plot helpers
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_efx_control_slot(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    title: &str,
    src_val: u8,
    depth_val: u8,
    src_id: Sc88ProParamId,
    depth_id: Sc88ProParamId,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
) {
    ui.strong(title);
    ui.horizontal(|ui| {
        ui.label("Source:");
        let labels: Vec<(u8, String)> = (0u8..=97u8)
            .map(|c| (c, format_efx_control_source(c)))
            .collect();
        let options: Vec<(u8, &str)> = labels.iter().map(|(c, s)| (*c, s.as_str())).collect();
        let mut src = src_val;
        if ctx.learnable_combo(
            ui,
            device,
            ("efx_ctrl_src", title),
            src_id,
            &mut src,
            &options,
            0,
            165.0,
        ) {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: src_id,
                value: src,
            });
        }
    });

    let mut depth = depth_val;
    ui.horizontal(|ui| {
        ui.label("Depth:");
        if ctx.learnable_slider(
            ui,
            device,
            depth_id,
            &mut depth,
            0..=127,
            64,
            Some(|v: u8| {
                let pct = ((f32::from(v) - 64.0) * (100.0 / 63.0))
                    .round()
                    .clamp(-100.0, 100.0) as i32;
                format!("{pct:+}%")
            }),
        ) {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: depth_id,
                value: depth,
            });
        }
    });
}

fn format_efx_control_source(code: u8) -> String {
    match code {
        0 => "Off (00H)".to_string(),
        1..=95 => format!("CC#{code:02} ({code:02X}H)"),
        96 => "CAf / Aftertouch (60H)".to_string(),
        97 => "Pitch Bend (61H)".to_string(),
        other => format!("Raw {other} ({other:02X}H)"),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_learnable_bipolar_slider(
    ui: &mut egui::Ui,
    device: &Sc88Pro,
    ctx: &mut HostUiContext<'_, Sc88Pro>,
    label: &str,
    param_id: Sc88ProParamId,
    current: u8,
    min_val: u8,
    max_val: u8,
    center: u8,
    unit_suffix: &str,
) {
    let mut val = current.clamp(min_val, max_val);
    let suffix = unit_suffix.to_string();
    ui.horizontal(|ui| {
        ui.label(format!("{label}:"));
        if ctx.learnable_slider(
            ui,
            device,
            param_id,
            &mut val,
            min_val..=max_val,
            center,
            Some(move |v: u8| {
                let signed = i32::from(v) - i32::from(center);
                format!("{signed:+}{suffix}")
            }),
        ) {
            ctx.push_cmd(Sc88ProCmd::SetParamRaw {
                id: param_id,
                value: val,
            });
        }
    });
}

/// Draws a TVF low-pass frequency response offset curve using `egui::Painter`.
fn draw_tvf_plot(ui: &mut egui::Ui, cutoff: u8, resonance: u8) {
    let desired = Vec2::new(ui.available_width().max(200.0), 92.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_gray(24));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_gray(64)),
        egui::StrokeKind::Inside,
    );

    let pad = 10.0;
    let inner = rect.shrink(pad);

    let sample_curve = |cut: u8, res: u8, steps: usize| -> Vec<Pos2> {
        let fc = 0.15 + (f32::from(cut) / 127.0) * 0.72;
        let q_boost = ((f32::from(res) - 64.0) / 63.0).clamp(-1.0, 1.0);
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let x_norm = (i as f32) / (steps as f32);
            let ratio = x_norm / fc.max(0.05);
            let rolloff = 1.0 / (1.0 + ratio.powi(4)).sqrt();
            let peak_dist = (x_norm - fc) / 0.085;
            let peak = (q_boost * 0.42) * (-peak_dist * peak_dist).exp();
            let y_norm = (rolloff * 0.62 + peak).clamp(0.02, 0.96);
            let px = inner.left() + x_norm * inner.width();
            let py = inner.bottom() - y_norm * inner.height();
            pts.push(Pos2::new(px, py));
        }
        pts
    };

    painter.add(egui::Shape::line(
        sample_curve(64, 64, 64),
        Stroke::new(1.2, Color32::from_gray(90)),
    ));
    painter.add(egui::Shape::line(
        sample_curve(cutoff, resonance, 64),
        Stroke::new(2.0, Color32::from_rgb(80, 195, 255)),
    ));

    painter.text(
        Pos2::new(inner.left(), inner.top()),
        egui::Align2::LEFT_TOP,
        format!(
            "TVF Cutoff {:+} / Reso {:+}",
            i32::from(cutoff) - 64,
            i32::from(resonance) - 64
        ),
        egui::FontId::monospace(10.0),
        Color32::from_gray(190),
    );
}

/// Draws a TVA ADSR envelope offset curve using `egui::Painter`.
fn draw_tva_envelope_plot(ui: &mut egui::Ui, attack: u8, decay: u8, release: u8) {
    let desired = Vec2::new(ui.available_width().max(200.0), 92.0);
    let (rect, _) = ui.allocate_exact_size(desired, Sense::hover());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_gray(24));
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, Color32::from_gray(64)),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(10.0);

    let env_points = |atk: u8, dec: u8, rel: u8| -> Vec<Pos2> {
        let a_w = 0.04 + (f32::from(atk) / 127.0) * 0.24;
        let d_w = 0.06 + (f32::from(dec) / 127.0) * 0.26;
        let r_w = 0.06 + (f32::from(rel) / 127.0) * 0.28;
        let s_end = (1.0 - r_w).max(a_w + d_w + 0.08).min(0.94);

        let pt = |xn: f32, yn: f32| {
            Pos2::new(
                inner.left() + xn.clamp(0.0, 1.0) * inner.width(),
                inner.bottom() - yn.clamp(0.0, 1.0) * inner.height(),
            )
        };
        vec![
            pt(0.0, 0.0),
            pt(a_w, 0.92),
            pt((a_w + d_w).min(s_end), 0.56),
            pt(s_end, 0.56),
            pt((s_end + r_w).min(1.0), 0.0),
        ]
    };

    painter.add(egui::Shape::line(
        env_points(64, 64, 64),
        Stroke::new(1.2, Color32::from_gray(90)),
    ));
    painter.add(egui::Shape::line(
        env_points(attack, decay, release),
        Stroke::new(2.0, Color32::from_rgb(120, 230, 145)),
    ));

    painter.text(
        Pos2::new(inner.left(), inner.top()),
        egui::Align2::LEFT_TOP,
        format!(
            "ENV A:{:+} D:{:+} R:{:+}",
            i32::from(attack) - 64,
            i32::from(decay) - 64,
            i32::from(release) - 64
        ),
        egui::FontId::monospace(10.0),
        Color32::from_gray(190),
    );
}

/// Formats an EFX parameter raw MIDI byte into its human-readable manual display string.
pub fn format_efx_value(param: &EfxParameter, raw: u8) -> String {
    if let Some(labels) = &param.enum_labels {
        if let Some(lbl) = labels.get(&raw.to_string()) {
            return match &param.unit {
                Some(u) => format!("{lbl} {u}"),
                None => lbl.clone(),
            };
        }
    }

    if let Some(tid) = param.data_table_id {
        if let Some(tbl) = catalog().efx.data_tables.get(&tid.to_string()) {
            if let Some(val_str) = tbl.values.get(&raw.to_string()) {
                if val_str == "Bypass" {
                    return "Bypass".to_string();
                }
                return match &tbl.unit {
                    Some(u) => format!("{val_str} {u}"),
                    None => val_str.clone(),
                };
            }
        }
    }

    let unit_suffix = param
        .unit
        .as_deref()
        .map(|u| format!(" {u}"))
        .unwrap_or_default();

    match param.display_formula.as_deref() {
        Some("value - 64") => format!("{:+}{unit_suffix}", i32::from(raw) - 64),
        Some("(value - 64) * 2") => format!("{:+}{unit_suffix}", (i32::from(raw) - 64) * 2),
        Some("value * 2") => format!("{}{unit_suffix}", i32::from(raw) * 2),
        Some("(value + 1) * 5") => format!("{}{unit_suffix}", (i32::from(raw) + 1) * 5),
        Some("value + 1") => format!("{}{unit_suffix}", i32::from(raw) + 1),
        Some("pan_l63_r63") => format_pan_efx(raw),
        Some("balance_d_e") => format_balance(raw, 'D', 'E'),
        Some("balance_a_b") => format_balance(raw, 'A', 'B'),
        _ => format!("{raw}{unit_suffix}"),
    }
}

fn format_pan_gs(raw: u8) -> String {
    match raw {
        0 => "RND".to_string(),
        1..=63 => format!("L{}", 64 - raw),
        64 => "C".to_string(),
        65..=127 => format!("R{}", raw - 64),
        _ => "R63".to_string(),
    }
}

fn format_pan_efx(raw: u8) -> String {
    match raw {
        0..=63 => format!("L{}", (64 - raw).min(63)),
        64 => "0 (C)".to_string(),
        _ => format!("R{}", (raw - 64).min(63)),
    }
}

fn format_balance(raw: u8, left: char, right: char) -> String {
    if raw == 64 {
        format!("{left}={right}")
    } else if raw < 64 {
        let pct = ((f32::from(raw) * 100.0) / 63.5).round() as u32;
        format!("{left}>{pct}{right}")
    } else {
        let pct = ((f32::from(127u8.saturating_sub(raw)) * 100.0) / 63.5).round() as u32;
        format!("{left}{pct}<{right}")
    }
}

fn map_short_label(map: ToneMap) -> &'static str {
    match map {
        ToneMap::Sc88Pro => "88Pro",
        ToneMap::Sc88 => "SC-88",
        ToneMap::Sc55 => "SC-55",
    }
}

fn current_part_voice_label(state: &Sc88ProState, part_idx: u8) -> String {
    let p = &state.parts[usize::from(part_idx)];
    let cat = catalog();
    if p.rhythm_map != 0 {
        let kit = cat
            .find_drum_set(p.map, p.program)
            .map(|d| d.name.as_str())
            .unwrap_or("Drum Set");
        format!("[DRM] {kit}")
    } else {
        let tone = cat
            .find_tone(p.map, p.bank_msb, p.program)
            .map(|t| t.name.as_str())
            .unwrap_or("Custom");
        format!("{} [{}]", tone, map_short_label(p.map))
    }
}

fn midi_note_name(note: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let octave = (i32::from(note) / 12) - 1;
    format!("{}{octave}", NAMES[usize::from(note % 12)])
}

/// Case-insensitive multi-token subsequence fuzzy match returning a relevance score.
fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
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

    #[test]
    fn fuzzy_matcher_ranks_exact_and_subsequence() {
        assert!(fuzzy_score("", "Piano 1").is_some());
        let s_exact = fuzzy_score("euro pf", "European Pf Piano 88Pro").unwrap();
        let s_subseq = fuzzy_score("epf", "European Pf Piano 88Pro").unwrap();
        assert!(s_exact > s_subseq);
        assert!(fuzzy_score("zzzz", "European Pf").is_none());
    }

    #[test]
    fn efx_value_formatter_uses_tables_and_formulas() {
        let cat = catalog();
        let phaser = cat.find_efx_by_type(0x01, 0x20).unwrap();
        let manual = &phaser.parameters[0];
        assert_eq!(format_efx_value(manual, manual.default), "620 Hz");

        let eq = cat.find_efx_by_type(0x01, 0x00).unwrap();
        let low_gain = &eq.parameters[1];
        assert_eq!(format_efx_value(low_gain, low_gain.default), "+5 dB");
    }
}
