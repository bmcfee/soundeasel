//! System Mode, Compatibility Resets, 128 Preset Patches, Section Copy/Swap/Randomizer,
//! Onboard User Memory Authoring, and Roland `45h` Hardware LCD Display Editor (`Tools` tab).

use egui::{Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use midi_host_ui::viz::{
    color_with_alpha, segmented_toggle, COLOR_PRIMARY_BLUE, COLOR_SECONDARY_AMBER,
};
use midi_host_ui::HostUiContext;

use crate::data::{catalog, ToneMap};
use crate::driver::{Sc88Pro, Sc88ProCmd, Sc88ProPullScope};
use crate::protocol::{SystemMode, LCD_ICON_NOTE, LCD_ICON_SMILE, LCD_ICON_WAVE};
use crate::section_ops::RandomizeOptions;
use crate::state::Sc88ProState;

use super::{fuzzy_score, hardware_module_frame, map_short_label, Sc88ProUi};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ToolsSubTab {
    #[default]
    ModeResets,
    PresetsRandomizer,
    UserMemory,
    LcdDisplay,
}

impl Sc88ProUi {
    pub(super) fn render_tools_tab(
        &mut self,
        ui: &mut egui::Ui,
        _device: &Sc88Pro,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let state = ctx.device_state().clone();
        let active_part = state.selected_part.min(15);
        let viewport_w = (ui.available_width() - 14.0).max(260.0);

        let _scroll_out = egui::ScrollArea::both()
            .id_salt("tools_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(viewport_w);

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Tools:").strong().size(11.0));
                    segmented_toggle(
                        ui,
                        &mut self.tools_subtab,
                        &[
                            (ToolsSubTab::ModeResets, "Mode & Resets"),
                            (ToolsSubTab::PresetsRandomizer, "128 Presets & Section Ops"),
                            (ToolsSubTab::UserMemory, "User Memory"),
                            (ToolsSubTab::LcdDisplay, "LCD Display (45h)"),
                        ],
                    );
                });
                ui.add_space(4.0);

                match self.tools_subtab {
                    ToolsSubTab::ModeResets => {
                        self.render_mode_and_resets(ui, &state, viewport_w, ctx);
                    }
                    ToolsSubTab::PresetsRandomizer => {
                        self.render_presets_and_randomizer(
                            ui,
                            &state,
                            active_part,
                            viewport_w,
                            ctx,
                        );
                    }
                    ToolsSubTab::UserMemory => {
                        self.render_user_memory_authoring(ui, &state, active_part, viewport_w, ctx);
                    }
                    ToolsSubTab::LcdDisplay => {
                        self.render_lcd_display_editor(ui, &state, viewport_w, ctx);
                    }
                }
            });

        #[cfg(test)]
        {
            self.last_content_width = self.last_content_width.max(_scroll_out.content_size.x);
        }
    }

    fn render_mode_and_resets(
        &mut self,
        ui: &mut egui::Ui,
        state: &Sc88ProState,
        viewport_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let inner_w = (viewport_w - 28.0).max(200.0);
        hardware_module_frame(
            ui,
            "MODULE ARCHITECTURE MODE (00 00 7F — SINGLE vs DOUBLE 32-PART)",
            COLOR_PRIMARY_BLUE,
            |ui| {
                ui.set_max_width(inner_w);
                let mut cur_mode = state.system_mode();
                ui.horizontal_wrapped(|ui| {
                    if segmented_toggle(
                        ui,
                        &mut cur_mode,
                        &[
                            (SystemMode::Mode1Single, "MODE-1 Single Module"),
                            (SystemMode::Mode2Double, "MODE-2 Double Module (32-Part)"),
                        ],
                    ) {
                        ctx.push_cmd(Sc88ProCmd::SetSystemMode(cur_mode));
                    }
                });
                ui.add_space(4.0);
                if state.double_module_mode {
                    ui.label(
                        RichText::new("Double Module Mode active: Group B (Parts 17–32) enabled across Port B / 50 xx xx. Hardware disables Global 2-Band EQ, Global Delay, Part EQ Bypass, Output Assign, and Port B EFX.")
                            .size(11.0)
                            .color(COLOR_SECONDARY_AMBER),
                    );
                } else {
                    ui.label(
                        RichText::new("Single Module Mode active: Full shared Reverb + Chorus + Delay + Global 2-Band EQ + Dual Output routing.")
                            .size(11.0)
                            .weak(),
                    );
                }
            },
        );

        ui.add_space(6.0);

        hardware_module_frame(
            ui,
            "COMPATIBILITY RESETS & INITIALIZATION MAPS",
            COLOR_SECONDARY_AMBER,
            |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("GS Reset")
                        .on_hover_text("F0 41 dev 42 12 40 00 7F 00 41 F7")
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::GsReset);
                    }
                    if ui
                        .button("GM System On")
                        .on_hover_text(
                            "F0 7E 7F 09 01 F7 (resets GM level-1 & sets Rx Bank/NRPN OFF)",
                        )
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::GmSystemOn);
                    }
                    if ui
                        .button("SC-88Pro Native Map")
                        .on_hover_text("GS Reset + assign all parts to SC-88Pro Native Map (LSB=3)")
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::SetMapModeReset(ToneMap::Sc88Pro));
                    }
                    if ui
                        .button("SC-88 Map Mode")
                        .on_hover_text(
                            "GS Reset + assign all parts to SC-88 compatibility map (LSB=2)",
                        )
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::SetMapModeReset(ToneMap::Sc88));
                    }
                    if ui
                        .button("SC-55 Map Mode")
                        .on_hover_text(
                            "GS Reset + assign all parts to SC-55 compatibility map (LSB=1)",
                        )
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::SetMapModeReset(ToneMap::Sc55));
                    }
                    if ui
                        .button("CM-64 Map Init")
                        .on_hover_text(
                            "Initialize 16 parts to Roland CM-64 / MT-32 sound map (manual p. 117)",
                        )
                        .clicked()
                    {
                        ctx.push_cmd(Sc88ProCmd::InitCm64Map);
                    }
                });
            },
        );
    }

    fn render_presets_and_randomizer(
        &mut self,
        ui: &mut egui::Ui,
        state: &Sc88ProState,
        active_part: u8,
        viewport_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let inner_w = (viewport_w - 28.0).max(200.0);

        hardware_module_frame(
            ui,
            &format!(
                "SECTION COPY / SWAP / BOUNDED RANDOMIZER (ACTIVE: PART {:02})",
                active_part + 1
            ),
            COLOR_SECONDARY_AMBER,
            |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Src:");
                    egui::ComboBox::from_id_salt("sec_src_part")
                        .selected_text(format!("P{:02}", self.sec_src_part + 1))
                        .width(52.0)
                        .show_ui(ui, |ui| {
                            for p in 0u8..16u8 {
                                ui.selectable_value(
                                    &mut self.sec_src_part,
                                    p,
                                    format!("P{:02}", p + 1),
                                );
                            }
                        });
                    ui.label("Dst:");
                    egui::ComboBox::from_id_salt("sec_dst_part")
                        .selected_text(format!("P{:02}", self.sec_dst_part + 1))
                        .width(52.0)
                        .show_ui(ui, |ui| {
                            for p in 0u8..16u8 {
                                ui.selectable_value(
                                    &mut self.sec_dst_part,
                                    p,
                                    format!("P{:02}", p + 1),
                                );
                            }
                        });
                    if ui.button("Copy Part").clicked() {
                        ctx.push_cmd(Sc88ProCmd::CopyPart {
                            src: self.sec_src_part,
                            dst: self.sec_dst_part,
                        });
                    }
                    if ui.button("Swap Parts").clicked() {
                        ctx.push_cmd(Sc88ProCmd::SwapParts {
                            a: self.sec_src_part,
                            b: self.sec_dst_part,
                        });
                    }
                    if ui.button("Copy Mod Matrix").clicked() {
                        ctx.push_cmd(Sc88ProCmd::CopyModMatrix {
                            src: self.sec_src_part,
                            dst: self.sec_dst_part,
                        });
                    }
                    if ui.button("Copy Scale").clicked() {
                        ctx.push_cmd(Sc88ProCmd::CopyScaleTuning {
                            src: self.sec_src_part,
                            dst: self.sec_dst_part,
                        });
                    }
                    if ui.button("Init Part").clicked() {
                        ctx.push_cmd(Sc88ProCmd::InitPart { part: active_part });
                    }
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.rand_tvf_tva, "TVF / TVA");
                    ui.checkbox(&mut self.rand_mod_matrix, "Mod Matrix");
                    ui.checkbox(&mut self.rand_efx_params, "EFX Params");
                    ui.checkbox(&mut self.rand_lock_tone_ch, "Lock Tone & Ch");
                    if ui.button("Randomize Section").clicked() {
                        self.rand_seed = self.rand_seed.wrapping_add(1).max(1);
                        ctx.push_cmd(Sc88ProCmd::RandomizeSection {
                            part: active_part,
                            seed: self.rand_seed,
                            opts: RandomizeOptions {
                                randomize_tvf_tva: self.rand_tvf_tva,
                                randomize_mod_matrix: self.rand_mod_matrix,
                                randomize_efx_params: self.rand_efx_params,
                                lock_tone_and_channel: self.rand_lock_tone_ch,
                            },
                        });
                    }
                });
            },
        );

        ui.add_space(6.0);

        hardware_module_frame(
            ui,
            "128 FACTORY PRESET PATCHES (SC-88PRO MANUAL pp. 188–189)",
            COLOR_PRIMARY_BLUE,
            |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Search:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.preset_search)
                            .hint_text("Filter patch name / instrument / EFX...")
                            .desired_width(220.0),
                    );
                    if !self.preset_search.is_empty() && ui.small_button("Clear").clicked() {
                        self.preset_search.clear();
                    }
                    ui.label(
                        RichText::new(format!("Active Patch: {}", state.system.patch_name))
                            .monospace()
                            .size(10.5)
                            .weak(),
                    );
                });
                ui.add_space(4.0);

                let q = self.preset_search.trim().to_string();
                let cat = catalog();
                egui::ScrollArea::vertical()
                    .id_salt("preset_patches_scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        egui::Grid::new("sc88pro_preset_patches_grid")
                            .num_columns(5)
                            .spacing([8.0, 3.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for h in ["#", "Patch Name", "Voice(s)", "EFX", "Load"] {
                                    ui.label(RichText::new(h).strong().size(10.5));
                                }
                                ui.end_row();
                                for entry in &cat.preset_patches {
                                    let haystack = format!(
                                        "{:03} {} {} {}",
                                        entry.index,
                                        entry.name,
                                        entry.instrument,
                                        entry.efx_name.as_deref().unwrap_or("")
                                    );
                                    if !q.is_empty() && fuzzy_score(&q, &haystack).is_none() {
                                        continue;
                                    }
                                    ui.label(
                                        RichText::new(format!("{:03}", entry.index))
                                            .monospace()
                                            .size(10.5),
                                    );
                                    ui.label(RichText::new(&entry.name).strong().size(10.5));
                                    let v_lbl = if let Some(ref p2) = entry.part2 {
                                        format!(
                                            "{} [{}] + {}",
                                            entry.instrument,
                                            map_short_label(entry.map),
                                            p2.instrument
                                        )
                                    } else {
                                        format!(
                                            "{} [{}]",
                                            entry.instrument,
                                            map_short_label(entry.map)
                                        )
                                    };
                                    ui.label(RichText::new(v_lbl).size(10.0));
                                    ui.label(
                                        RichText::new(entry.efx_name.as_deref().unwrap_or("---"))
                                            .size(10.0)
                                            .weak(),
                                    );
                                    if ui.small_button("Load").clicked() {
                                        ctx.push_cmd(Sc88ProCmd::LoadPresetPatch {
                                            index: entry.index,
                                        });
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            },
        );
    }

    fn render_user_memory_authoring(
        &mut self,
        ui: &mut egui::Ui,
        state: &Sc88ProState,
        active_part: u8,
        viewport_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let inner_w = (viewport_w - 28.0).max(200.0);

        hardware_module_frame(
            ui,
            "USER INSTRUMENTS (256 SLOTS: BANK 64/65 × PC 0..=127, 20 bx pp)",
            COLOR_PRIMARY_BLUE,
            |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    segmented_toggle(
                        ui,
                        &mut self.ui_bank_65,
                        &[(false, "Var #64"), (true, "Var #65")],
                    );
                    ui.add(
                        egui::DragValue::new(&mut self.ui_program)
                            .range(0..=127)
                            .prefix("PC "),
                    );
                    if ui.button("Write from Active Part").clicked() {
                        ctx.push_cmd(Sc88ProCmd::WriteUserInstrument {
                            bank_65: self.ui_bank_65,
                            program: self.ui_program,
                            from_part: active_part,
                        });
                    }
                    if ui.button("Recall onto Part").clicked() {
                        ctx.push_cmd(Sc88ProCmd::RecallUserInstrument {
                            part: active_part,
                            bank_65: self.ui_bank_65,
                            program: self.ui_program,
                        });
                    }
                    if ui.small_button("Pull #64").clicked() {
                        ctx.push_cmd(Sc88ProCmd::StartRawSyxArchive(
                            Sc88ProPullScope::UserInstruments64,
                        ));
                    }
                    if ui.small_button("Pull #65").clicked() {
                        ctx.push_cmd(Sc88ProCmd::StartRawSyxArchive(
                            Sc88ProPullScope::UserInstruments65,
                        ));
                    }
                    ui.label(
                        RichText::new(format!("Stored: {}", state.user_memory.instruments.len()))
                            .monospace()
                            .size(10.0)
                            .weak(),
                    );
                });
            },
        );

        ui.add_space(4.0);
        hardware_module_frame(
            ui,
            "USER DRUM SETS (2 SLOTS: #65 / #66, 21 dx rr)",
            COLOR_SECONDARY_AMBER,
            |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    segmented_toggle(
                        ui,
                        &mut self.ud_slot_66,
                        &[(false, "Drum #65"), (true, "Drum #66")],
                    );
                    ui.label("Name (12):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ud_name_draft)
                            .char_limit(12)
                            .desired_width(105.0),
                    );
                    segmented_toggle(
                        ui,
                        &mut self.ud_from_map,
                        &[(0, "From Map 1"), (1, "From Map 2")],
                    );
                    if ui.button("Write Drum Set").clicked() {
                        ctx.push_cmd(Sc88ProCmd::WriteUserDrumSet {
                            slot_66: self.ud_slot_66,
                            name: self.ud_name_draft.clone(),
                            from_map: self.ud_from_map,
                        });
                    }
                    if ui.small_button("Pull User Drums").clicked() {
                        ctx.push_cmd(Sc88ProCmd::StartRawSyxArchive(
                            Sc88ProPullScope::UserDrumSets,
                        ));
                    }
                });
            },
        );

        ui.add_space(4.0);
        hardware_module_frame(
            ui,
            "USER EFFECTS (64 SLOTS: 40 00..3F, 22 xx pp) & USER PATCHES (16 SLOTS: U01..16, 23 pp xx)",
            Color32::from_rgb(120, 215, 145),
            |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("User EFX:").strong());
                    ui.add(
                        egui::DragValue::new(&mut self.uefx_slot)
                            .range(0..=63)
                            .prefix("U.EFX "),
                    );
                    if ui.button("Write Current EFX").clicked() {
                        ctx.push_cmd(Sc88ProCmd::WriteUserEfx {
                            slot: self.uefx_slot,
                        });
                    }
                    if ui.button("Recall U.EFX").clicked() {
                        ctx.push_cmd(Sc88ProCmd::RecallUserEfx {
                            slot: self.uefx_slot,
                        });
                    }
                    if ui.small_button("Pull U.EFX").clicked() {
                        ctx.push_cmd(Sc88ProCmd::StartRawSyxArchive(
                            Sc88ProPullScope::UserEffects,
                        ));
                    }
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("User Patch:").strong());
                    ui.add(
                        egui::DragValue::new(&mut self.upatch_slot)
                            .range(0..=15)
                            .prefix("U"),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.upatch_name_draft)
                            .char_limit(16)
                            .desired_width(135.0),
                    );
                    if ui.button("Write User Patch").clicked() {
                        ctx.push_cmd(Sc88ProCmd::WriteUserPatch {
                            slot: self.upatch_slot,
                            name: self.upatch_name_draft.clone(),
                        });
                    }
                    if ui.small_button("Pull U.Patches").clicked() {
                        ctx.push_cmd(Sc88ProCmd::StartRawSyxArchive(
                            Sc88ProPullScope::UserPatches,
                        ));
                    }
                });
            },
        );
    }

    fn render_lcd_display_editor(
        &mut self,
        ui: &mut egui::Ui,
        state: &Sc88ProState,
        viewport_w: f32,
        ctx: &mut HostUiContext<'_, Sc88Pro>,
    ) {
        let inner_w = (viewport_w - 28.0).max(200.0);
        if state.lcd_text != self.lcd_text_synced {
            self.lcd_text_draft = state.lcd_text.clone();
            self.lcd_text_synced = state.lcd_text.clone();
        }
        hardware_module_frame(
            ui,
            "SC-88PRO LCD TEXT & 16×16 FRAME DRAW (MODEL ID 45h)",
            COLOR_PRIMARY_BLUE,
            |ui| {
                ui.set_max_width(inner_w);
                ui.horizontal_wrapped(|ui| {
                    ui.label("ASCII Text (32 chars):");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.lcd_text_draft)
                            .char_limit(32)
                            .desired_width(240.0),
                    );
                    if ui.button("Send Text to LCD").clicked() {
                        ctx.push_cmd(Sc88ProCmd::SendLcdText(self.lcd_text_draft.clone()));
                    }
                    let mut auto_lcd = state.lcd_sync_scene_efx;
                    if ui
                        .checkbox(&mut auto_lcd, "Display Scene / EFX changes on LCD")
                        .changed()
                    {
                        ctx.push_cmd(Sc88ProCmd::SetLcdSyncSceneEfx(auto_lcd));
                    }
                });

                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label("Page:");
                    ui.add(egui::DragValue::new(&mut self.lcd_page).range(1..=10));
                    if ui.button("Send Bitmap to LCD").clicked() {
                        ctx.push_cmd(Sc88ProCmd::SendLcdBitmap {
                            page: self.lcd_page,
                            pixels: self.lcd_bitmap_draft,
                        });
                    }
                    if ui.button("Bar Display").clicked() {
                        ctx.push_cmd(Sc88ProCmd::SetLcdDisplayPage(0));
                    }
                    if ui.button("Clear").clicked() {
                        self.lcd_bitmap_draft = [0u16; 16];
                    }
                    if ui.button("Invert").clicked() {
                        for r in &mut self.lcd_bitmap_draft {
                            *r ^= 0xFFFF;
                        }
                    }
                    if ui.small_button("Icon: Note").clicked() {
                        self.lcd_bitmap_draft = LCD_ICON_NOTE;
                    }
                    if ui.small_button("Icon: Wave").clicked() {
                        self.lcd_bitmap_draft = LCD_ICON_WAVE;
                    }
                    if ui.small_button("Icon: Smile").clicked() {
                        self.lcd_bitmap_draft = LCD_ICON_SMILE;
                    }
                });

                ui.add_space(6.0);
                let cell = 13.0;
                let side = cell * 16.0;
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(20, 34, 24));

                let draw_val_id = ui.make_persistent_id("sc88pro_lcd_paint_val");
                if resp.drag_started() || resp.clicked() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        let col =
                            (((pos.x - rect.left()) / cell).floor() as isize).clamp(0, 15) as usize;
                        let row =
                            (((pos.y - rect.top()) / cell).floor() as isize).clamp(0, 15) as usize;
                        let cur = (self.lcd_bitmap_draft[row] & (1u16 << col)) != 0;
                        let next_on = !cur;
                        ui.ctx().data_mut(|d| d.insert_temp(draw_val_id, next_on));
                        if next_on {
                            self.lcd_bitmap_draft[row] |= 1u16 << col;
                        } else {
                            self.lcd_bitmap_draft[row] &= !(1u16 << col);
                        }
                    }
                } else if resp.dragged() {
                    if let (Some(pos), Some(paint_on)) = (
                        resp.interact_pointer_pos(),
                        ui.ctx().data(|d| d.get_temp::<bool>(draw_val_id)),
                    ) {
                        let col =
                            (((pos.x - rect.left()) / cell).floor() as isize).clamp(0, 15) as usize;
                        let row =
                            (((pos.y - rect.top()) / cell).floor() as isize).clamp(0, 15) as usize;
                        if paint_on {
                            self.lcd_bitmap_draft[row] |= 1u16 << col;
                        } else {
                            self.lcd_bitmap_draft[row] &= !(1u16 << col);
                        }
                    }
                }

                for r in 0..16usize {
                    for c in 0..16usize {
                        let lit = (self.lcd_bitmap_draft[r] & (1u16 << c)) != 0;
                        let cell_rect = Rect::from_min_size(
                            Pos2::new(
                                rect.left() + (c as f32) * cell + 1.0,
                                rect.top() + (r as f32) * cell + 1.0,
                            ),
                            Vec2::splat(cell - 2.0),
                        );
                        painter.rect_filled(
                            cell_rect,
                            CornerRadius::same(1),
                            if lit {
                                COLOR_SECONDARY_AMBER
                            } else {
                                color_with_alpha(COLOR_PRIMARY_BLUE, 0.14)
                            },
                        );
                    }
                }
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0, Color32::from_gray(75)),
                    egui::StrokeKind::Inside,
                );
            },
        );
    }
}
