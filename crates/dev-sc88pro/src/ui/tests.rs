//! Responsive viewport and matcher tests for [`crate::ui`].

use egui::{Pos2, Vec2};
use midi_host_core::{HostPersistedState, MidiLearnEngine, OutboundQueue};
use midi_host_ui::{render_host_toolbar, HostToolbarState, HostUiContext, SynthUi};

use crate::data::catalog;
use crate::driver::Sc88Pro;
use crate::state::Sc88ProState;

use super::{fuzzy_score, PartSynthSubTab, PerfSubTab, Sc88ProTab, Sc88ProUi, ToolsSubTab};

#[test]
fn fuzzy_matcher_ranks_exact_and_subsequence() {
    assert!(fuzzy_score("", "Piano 1").is_some());
    let s_exact = fuzzy_score("euro pf", "European Pf Piano 88Pro").unwrap();
    let s_subseq = fuzzy_score("epf", "European Pf Piano 88Pro").unwrap();
    assert!(s_exact > s_subseq);
    assert!(fuzzy_score("zzzz", "European Pf").is_none());
}

/// Runs a full headless `egui` frame (toolbar + central panel) and asserts that
/// the central panel's outer layout stays strictly within the viewport bounds.
fn assert_fits_viewport(
    label: &str,
    viewport: Vec2,
    dev_ui: &mut Sc88ProUi,
    persisted: &mut HostPersistedState<Sc88Pro>,
    show_modulators: bool,
) {
    let egui_ctx = egui::Context::default();
    midi_host_ui::apply_host_theme(&egui_ctx);
    let device = Sc88Pro::new();
    let mut learn = MidiLearnEngine::new(persisted.midi_learn.clone());
    let mut queue = OutboundQueue::new(30);
    let mut toolbar = HostToolbarState::for_device_slug("sc88pro");
    toolbar.modulators_expanded = show_modulators;
    let mut status = "Ready".to_string();

    let screen = egui::Rect::from_min_size(Pos2::ZERO, viewport);
    let mut central_min_rect = egui::Rect::NOTHING;
    let mut top_min_rect = egui::Rect::NOTHING;

    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut out = egui_ctx.run_ui(raw, |ui| {
            egui::Panel::top("test_toolbar").show(ui, |ui| {
                let tab = dev_ui.active_tab_id();
                let mut hctx = HostUiContext::new(persisted, &mut learn, tab, &mut status);
                render_host_toolbar(ui, &device, &mut hctx, &mut queue, &mut toolbar, |ui| {
                    let mut dummy_virt = false;
                    egui::ComboBox::from_id_salt("test_out")
                        .selected_text("Out: Roland SC-88Pro MIDI 1")
                        .width(180.0)
                        .show_ui(ui, |_| {});
                    egui::ComboBox::from_id_salt("test_in")
                        .selected_text("In: Launchkey Mini MK3")
                        .width(150.0)
                        .show_ui(ui, |_| {});
                    ui.checkbox(&mut dummy_virt, "Virtual \"Roland SC-88Pro In\"");
                    let _ = ui.button("Refresh");
                });
                top_min_rect = ui.min_rect();
            });

            egui::CentralPanel::default().show(ui, |ui| {
                let tab = dev_ui.active_tab_id();
                let mut hctx = HostUiContext::new(persisted, &mut learn, tab, &mut status);
                dev_ui.ui(ui, &device, &mut hctx);
                central_min_rect = ui.min_rect();
            });
        });
        out.textures_delta.clear();
    }

    assert!(
        top_min_rect.right() <= viewport.x + 2.0,
        "{label} @ {}x{}: toolbar min_rect overflowed right ({:.1} > {:.1})",
        viewport.x,
        viewport.y,
        top_min_rect.right(),
        viewport.x
    );
    assert!(
        central_min_rect.right() <= viewport.x + 2.0,
        "{label} @ {}x{}: central panel min_rect overflowed right ({:.1} > {:.1})",
        viewport.x,
        viewport.y,
        central_min_rect.right(),
        viewport.x
    );
    assert!(
        central_min_rect.bottom() <= viewport.y + 2.0,
        "{label} @ {}x{}: central panel min_rect overflowed bottom ({:.1} > {:.1})",
        viewport.x,
        viewport.y,
        central_min_rect.bottom(),
        viewport.y
    );

    if dev_ui.active_tab == Sc88ProTab::Efx {
        let key = (
            persisted.device_state.efx.type_msb,
            persisted.device_state.efx.type_lsb,
        );
        if let Some(board) = dev_ui.efx_board.layouts.get(&key) {
            for i in 0..board.positions.len() {
                let ri = egui::Rect::from_min_size(board.positions[i], board.measured_sizes[i]);
                for j in (i + 1)..board.positions.len() {
                    let rj = egui::Rect::from_min_size(board.positions[j], board.measured_sizes[j]);
                    assert!(
                        !ri.shrink(1.0).intersects(rj.shrink(1.0)),
                        "{label} @ {}x{}: EFX panels {i} ({ri:?}) and {j} ({rj:?}) overlap",
                        viewport.x,
                        viewport.y
                    );
                }
            }
        }
    }
}

#[test]
fn all_tabs_and_efx_topologies_fit_wide_medium_and_compact_viewports() {
    let device = Sc88Pro::new();
    let viewports = [
        Vec2::new(1280.0, 800.0),
        Vec2::new(900.0, 600.0),
        Vec2::new(640.0, 440.0),
        Vec2::new(500.0, 360.0),
    ];

    for vp in viewports {
        let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
        let mut ui = Sc88ProUi {
            active_tab: Sc88ProTab::Mixer,
            ..Default::default()
        };

        assert_fits_viewport("Mixer", vp, &mut ui, &mut persisted, false);

        ui.active_tab = Sc88ProTab::Browser;
        ui.browser_query.clear();
        persisted.device_state.selected_part = 0;
        assert_fits_viewport("Browser-Tone", vp, &mut ui, &mut persisted, false);

        ui.browser_query = "piano".to_string();
        assert_fits_viewport("Browser-Search", vp, &mut ui, &mut persisted, false);

        ui.browser_query.clear();
        persisted.device_state.selected_part = 9;
        assert_fits_viewport("Browser-Drum", vp, &mut ui, &mut persisted, false);
        persisted.device_state.selected_part = 0;

        ui.active_tab = Sc88ProTab::PartSynth;
        ui.part_synth_subtab = PartSynthSubTab::TonePitch;
        assert_fits_viewport("PartSynth", vp, &mut ui, &mut persisted, false);

        ui.part_synth_subtab = PartSynthSubTab::ModMatrix;
        assert_fits_viewport("PartSynth-ModMatrix", vp, &mut ui, &mut persisted, false);
        ui.part_synth_subtab = PartSynthSubTab::TonePitch;

        ui.active_tab = Sc88ProTab::GlobalRevCho;
        assert_fits_viewport("GlobalRevCho", vp, &mut ui, &mut persisted, false);

        ui.active_tab = Sc88ProTab::GlobalDelayEq;
        assert_fits_viewport("GlobalDelayEq", vp, &mut ui, &mut persisted, false);

        ui.active_tab = Sc88ProTab::DrumEditor;
        ui.drum_show_all_128 = false;
        assert_fits_viewport("DrumEditor", vp, &mut ui, &mut persisted, false);

        for (lbl, subtab) in [
            ("Perf-SplitsVoices", PerfSubTab::SplitsVoices),
            ("Perf-SuperPart", PerfSubTab::SuperPart),
            ("Perf-RxFilters", PerfSubTab::RxFilters),
        ] {
            ui.active_tab = Sc88ProTab::Performance;
            ui.perf_subtab = subtab;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, false);
        }

        for (lbl, subtab) in [
            ("Tools-ModeResets", ToolsSubTab::ModeResets),
            ("Tools-PresetsRandomizer", ToolsSubTab::PresetsRandomizer),
            ("Tools-UserMemory", ToolsSubTab::UserMemory),
            ("Tools-LcdDisplay", ToolsSubTab::LcdDisplay),
        ] {
            ui.active_tab = Sc88ProTab::SystemTools;
            ui.tools_subtab = subtab;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, false);
        }

        ui.active_tab = Sc88ProTab::Efx;
        for (name, msb, lsb) in [
            ("EFX-Thru", 0x00, 0x00),
            ("EFX-StereoEQ", 0x01, 0x00),
            ("EFX-Spectrum", 0x01, 0x01),
            ("EFX-Enhancer", 0x01, 0x02),
            ("EFX-Overdrive", 0x01, 0x10),
            ("EFX-AutoWah", 0x01, 0x21),
            ("EFX-Rotary", 0x01, 0x22),
            ("EFX-HexaChorus", 0x01, 0x40),
            ("EFX-TremChorus", 0x01, 0x41),
            ("EFX-ModDelay", 0x01, 0x51),
            ("EFX-4TapDelay", 0x01, 0x53),
            ("EFX-2Pitch", 0x01, 0x60),
            ("EFX-LoFi2", 0x01, 0x73),
            ("EFX-RotaryMulti", 0x02, 0x0C),
            ("EFX-GtrMulti1", 0x04, 0x00),
            ("EFX-ParallelODRotary", 0x11, 0x04),
        ] {
            persisted.device_state.efx.type_msb = msb;
            persisted.device_state.efx.type_lsb = lsb;
            ui.efx_search.clear();
            assert_fits_viewport(name, vp, &mut ui, &mut persisted, false);
        }
        ui.efx_search = "a".to_string();
        assert_fits_viewport("EFX-BroadSearch", vp, &mut ui, &mut persisted, false);
    }

    let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
    let mut ui = Sc88ProUi {
        active_tab: Sc88ProTab::Efx,
        ..Default::default()
    };
    let compact = Vec2::new(640.0, 440.0);
    for algo in &catalog().efx.algorithms {
        persisted.device_state.efx.type_msb = algo.type_msb;
        persisted.device_state.efx.type_lsb = algo.type_lsb;
        assert_fits_viewport(
            &format!("EFX-{:02}-{}", algo.index, algo.name),
            compact,
            &mut ui,
            &mut persisted,
            false,
        );
    }
}

#[test]
fn all_tabs_fit_1100x720_without_horizontal_scroll() {
    let device = Sc88Pro::new();
    let vp = Vec2::new(1100.0, 720.0);
    let max_inner_w = vp.x - 16.0;

    for show_modulators in [false, true] {
        let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
        let mut ui = Sc88ProUi::default();

        for stage_on in [true, false] {
            ui.active_tab = Sc88ProTab::Mixer;
            ui.show_mix_stage = stage_on;
            assert_fits_viewport(
                &format!("Mixer-stage={stage_on}-mod={show_modulators}"),
                vp,
                &mut ui,
                &mut persisted,
                show_modulators,
            );
            assert!(
                ui.last_content_width <= max_inner_w,
                "Mixer (stage={stage_on}, mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }

        for (lbl, is_drum) in [("Browser-Tone", false), ("Browser-Drum", true)] {
            ui.active_tab = Sc88ProTab::Browser;
            persisted.device_state.selected_part = if is_drum { 9 } else { 0 };
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, show_modulators);
            assert!(
                ui.last_content_width <= max_inner_w,
                "{lbl} (mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }
        persisted.device_state.selected_part = 0;

        for (lbl, subtab) in [
            ("PartSynth-Tone", PartSynthSubTab::TonePitch),
            ("PartSynth-ModMatrix", PartSynthSubTab::ModMatrix),
            ("PartSynth-ScaleTuning", PartSynthSubTab::ScaleTuning),
        ] {
            ui.active_tab = Sc88ProTab::PartSynth;
            ui.part_synth_subtab = subtab;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, show_modulators);
            assert!(
                ui.last_content_width <= max_inner_w,
                "{lbl} (mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }

        for (lbl, all_128) in [("DrumEditor-GS", false), ("DrumEditor-128", true)] {
            ui.active_tab = Sc88ProTab::DrumEditor;
            ui.drum_show_all_128 = all_128;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, show_modulators);
            assert!(
                ui.last_content_width <= max_inner_w,
                "{lbl} (mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }

        for (lbl, msb, lsb) in [
            ("EFX-GtrMulti1", 0x04u8, 0x00u8),
            ("EFX-ParallelODRotary", 0x11, 0x04),
        ] {
            ui.active_tab = Sc88ProTab::Efx;
            persisted.device_state.efx.type_msb = msb;
            persisted.device_state.efx.type_lsb = lsb;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, show_modulators);
            assert!(
                ui.last_content_width <= max_inner_w,
                "{lbl} (mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }

        for (lbl, tab) in [
            ("GlobalRevCho", Sc88ProTab::GlobalRevCho),
            ("GlobalDelayEq", Sc88ProTab::GlobalDelayEq),
        ] {
            ui.active_tab = tab;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, show_modulators);
            assert!(
                ui.last_content_width <= max_inner_w,
                "{lbl} (mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }

        for (lbl, subtab) in [
            ("Perf-SplitsVoices", PerfSubTab::SplitsVoices),
            ("Perf-SuperPart", PerfSubTab::SuperPart),
            ("Perf-RxFilters", PerfSubTab::RxFilters),
        ] {
            ui.active_tab = Sc88ProTab::Performance;
            ui.perf_subtab = subtab;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, show_modulators);
            assert!(
                ui.last_content_width <= max_inner_w,
                "{lbl} (mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }

        for (lbl, subtab) in [
            ("Tools-ModeResets", ToolsSubTab::ModeResets),
            ("Tools-PresetsRandomizer", ToolsSubTab::PresetsRandomizer),
            ("Tools-UserMemory", ToolsSubTab::UserMemory),
            ("Tools-LcdDisplay", ToolsSubTab::LcdDisplay),
        ] {
            ui.active_tab = Sc88ProTab::SystemTools;
            ui.tools_subtab = subtab;
            assert_fits_viewport(lbl, vp, &mut ui, &mut persisted, show_modulators);
            assert!(
                ui.last_content_width <= max_inner_w,
                "{lbl} (mod={show_modulators}) inner width {:.1} > {max_inner_w:.1}",
                ui.last_content_width
            );
        }
    }
}

#[test]
fn mode2_group_b_mixer_drum_overrides_and_browser_filters_render_cleanly() {
    use crate::state::DrumNoteField;

    let device = Sc88Pro::new();
    let vp = Vec2::new(1100.0, 720.0);
    let mut persisted = HostPersistedState::for_device(&device, Sc88ProState::default());
    persisted.device_state.double_module_mode = true;
    persisted.device_state.editing_group_b = true;
    persisted.device_state.drum_maps[0]
        .get_mut_or_default(36)
        .set(DrumNoteField::Level, 118);
    persisted.device_state.drum_maps[0]
        .get_mut_or_default(36)
        .set(DrumNoteField::Pan, 0);

    let mut ui = Sc88ProUi {
        active_tab: Sc88ProTab::Mixer,
        ..Default::default()
    };
    assert_fits_viewport("Mixer-Mode2-GroupB", vp, &mut ui, &mut persisted, false);
    assert!(ui.last_content_width <= vp.x - 16.0);

    ui.active_tab = Sc88ProTab::GlobalDelayEq;
    assert_fits_viewport("GlobalDelayEq-Mode2", vp, &mut ui, &mut persisted, false);

    ui.active_tab = Sc88ProTab::DrumEditor;
    ui.drum_modified_only = true;
    ui.drum_search = "Kick".to_string();
    assert_fits_viewport("DrumEditor-Filtered", vp, &mut ui, &mut persisted, false);

    ui.active_tab = Sc88ProTab::Browser;
    ui.filter_favorites_only = true;
    ui.filter_tag = Some("Bright".to_string());
    assert_fits_viewport("Browser-FavoritesTag", vp, &mut ui, &mut persisted, false);

    ui.active_tab = Sc88ProTab::PartSynth;
    ui.part_synth_subtab = PartSynthSubTab::ScaleTuning;
    ui.scale_scl_modal_open = true;
    assert_fits_viewport("ScaleTuning-Modal", vp, &mut ui, &mut persisted, false);

    ui.active_tab = Sc88ProTab::SystemTools;
    ui.tools_subtab = ToolsSubTab::ModeResets;
    assert_fits_viewport("Tools-Mode2", vp, &mut ui, &mut persisted, false);
}
