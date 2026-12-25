use dev_sc88pro::protocol::sanitize_patch_name_bytes;
use dev_sc88pro::{
    DrumNoteField, ModDest, ModSource, PartModMatrix, RhythmMode, Sc88Pro, Sc88ProParamId,
    Sc88ProState, SystemState, TemperamentPreset, ToneMap,
};
use midi_host_core::checksum::roland_7bit;
use midi_host_core::{
    export_device_setup_smf, export_device_sync_syx, import_smf_setup, split_syx_frames,
    HostPersistedState, LfoWave, MidiBindingKey, ModLaneConfig, ModMode, ModRate, NoteSubdivision,
    OutboundQueue, SynthDevice,
};

const STATE_V1_JSON: &str = include_str!("fixtures/state_v1.json");
const STATE_S2_JSON: &str = include_str!("fixtures/state_s2.json");
const STATE_S3_JSON: &str = include_str!("fixtures/state_s3.json");
const STATE_S4_JSON: &str = include_str!("fixtures/state_s4.json");
const STATE_S5_JSON: &str = include_str!("fixtures/state_s5.json");
const STATE_S6_JSON: &str = include_str!("fixtures/state_s6.json");

fn assert_expected_hw_match(
    label: &str,
    ingested: &Sc88ProState,
    state: &Sc88ProState,
    dev: &Sc88Pro,
) {
    assert_eq!(
        ingested.double_module_mode, state.double_module_mode,
        "{label}: mode"
    );
    assert_eq!(
        ingested.system.master_tune_tenths, state.system.master_tune_tenths,
        "{label}: master_tune"
    );
    assert_eq!(
        ingested.system.master_volume, state.system.master_volume,
        "{label}: master_volume"
    );
    assert_eq!(
        ingested.system.master_key_shift, state.system.master_key_shift,
        "{label}: master_key_shift"
    );
    assert_eq!(
        ingested.system.master_pan, state.system.master_pan,
        "{label}: master_pan"
    );
    assert_eq!(
        ingested.system.voice_reserve, state.system.voice_reserve,
        "{label}: voice_reserve"
    );
    assert_eq!(
        sanitize_patch_name_bytes(&ingested.system.patch_name),
        sanitize_patch_name_bytes(&state.system.patch_name),
        "{label}: patch_name"
    );
    assert_eq!(ingested.reverb, state.reverb, "{label}: reverb");
    assert_eq!(ingested.chorus, state.chorus, "{label}: chorus");
    assert_eq!(ingested.delay, state.delay, "{label}: delay");
    if !state.double_module_mode {
        assert_eq!(ingested.eq, state.eq, "{label}: eq");
    }
    assert_eq!(ingested.efx, state.efx, "{label}: efx");
    assert_eq!(ingested.drum_maps, state.drum_maps, "{label}: drum_maps");

    let mut expected_hw = state.clone();
    expected_hw.system.sync_scene_name_to_lcd = ingested.system.sync_scene_name_to_lcd;
    expected_hw.editing_group_b = ingested.editing_group_b;
    expected_hw.lcd_sync_scene_efx = ingested.lcd_sync_scene_efx;
    expected_hw.lcd_text = ingested.lcd_text.clone();
    expected_hw.lcd_bitmap = ingested.lcd_bitmap;
    expected_hw.user_memory = ingested.user_memory.clone();
    if state.double_module_mode {
        expected_hw.eq = ingested.eq.clone();
    }

    let check_slice = |prefix: &str,
                       ing_slice: &[dev_sc88pro::PartState; 16],
                       src_slice: &[dev_sc88pro::PartState; 16],
                       exp_slice: &mut [dev_sc88pro::PartState; 16]| {
        let any_solo = src_slice.iter().any(|p| p.soloed);
        for i in 0..16usize {
            let ip = &ing_slice[i];
            let sp = &src_slice[i];
            let eff_lvl = if sp.muted || (any_solo && !sp.soloed) {
                0
            } else {
                sp.level
            };
            assert_eq!(
                ip.midi_channel,
                sp.midi_channel,
                "{label} {prefix}{}: ch",
                i + 1
            );
            assert_eq!(
                ip.effective_rhythm_mode(),
                sp.effective_rhythm_mode(),
                "{label} {prefix}{}: rhythm",
                i + 1
            );
            assert_eq!(ip.map, sp.map, "{label} {prefix}{}: map", i + 1);
            assert_eq!(ip.bank_msb, sp.bank_msb, "{label} {prefix}{}: msb", i + 1);
            assert_eq!(ip.program, sp.program, "{label} {prefix}{}: prog", i + 1);
            assert_eq!(ip.level, eff_lvl, "{label} {prefix}{}: eff_level", i + 1);
            assert_eq!(
                ip.random_pan,
                sp.random_pan,
                "{label} {prefix}{}: random_pan",
                i + 1
            );
            assert_eq!(ip.pan, sp.pan, "{label} {prefix}{}: pan", i + 1);
            if !state.double_module_mode {
                assert_eq!(
                    ip.eq_enabled,
                    sp.eq_enabled,
                    "{label} {prefix}{}: eq_enabled",
                    i + 1
                );
                assert_eq!(
                    ip.output_assign,
                    sp.output_assign,
                    "{label} {prefix}{}: output_assign",
                    i + 1
                );
            } else {
                exp_slice[i].eq_enabled = ip.eq_enabled;
                exp_slice[i].output_assign = ip.output_assign;
            }
            assert_eq!(
                ip.efx_enabled,
                sp.efx_enabled,
                "{label} {prefix}{}: efx_enabled",
                i + 1
            );
            assert_eq!(
                ip.mod_matrix,
                sp.mod_matrix,
                "{label} {prefix}{}: mod_matrix",
                i + 1
            );
            assert_eq!(
                ip.scale_tuning,
                sp.scale_tuning,
                "{label} {prefix}{}: scale_tuning",
                i + 1
            );
            assert_eq!(
                ip.poly_mode,
                sp.poly_mode,
                "{label} {prefix}{}: poly_mode",
                i + 1
            );
            assert_eq!(
                ip.pitch_offset_fine_tenths,
                sp.pitch_offset_fine_tenths,
                "{label} {prefix}{}: pitch_offset_fine",
                i + 1
            );
            assert_eq!(
                ip.vel_sense_depth,
                sp.vel_sense_depth,
                "{label} {prefix}{}: vel_sense_depth",
                i + 1
            );
            assert_eq!(
                ip.vel_sense_offset,
                sp.vel_sense_offset,
                "{label} {prefix}{}: vel_sense_offset",
                i + 1
            );
            assert_eq!(
                ip.key_range_low,
                sp.key_range_low,
                "{label} {prefix}{}: key_range_low",
                i + 1
            );
            assert_eq!(
                ip.key_range_high,
                sp.key_range_high,
                "{label} {prefix}{}: key_range_high",
                i + 1
            );
            assert_eq!(
                ip.tone_map0_number,
                sp.tone_map0_number,
                "{label} {prefix}{}: tone_map0_number",
                i + 1
            );
            assert_eq!(
                ip.rx_filters,
                sp.rx_filters,
                "{label} {prefix}{}: rx_filters",
                i + 1
            );

            exp_slice[i].level = eff_lvl;
            exp_slice[i].muted = false;
            exp_slice[i].soloed = false;
            exp_slice[i].portamento_on = ip.portamento_on;
            exp_slice[i].portamento_time = ip.portamento_time;
        }
    };

    check_slice("A-P", &ingested.parts, &state.parts, &mut expected_hw.parts);
    if state.double_module_mode {
        check_slice(
            "B-P",
            &ingested.parts_b,
            &state.parts_b,
            &mut expected_hw.parts_b,
        );
    }

    let mut q = OutboundQueue::new(0);
    dev.diff_states(ingested, &expected_hw, &mut q);
    assert!(
        q.is_empty(),
        "{label}: zero diff packets expected after round-trip"
    );
}

fn assert_syx_roundtrip(label: &str, dev: &Sc88Pro, state: &Sc88ProState) {
    let syx = export_device_sync_syx(dev, state, false);
    assert!(
        !syx.is_empty(),
        "{label}: export_device_sync_syx produced empty output"
    );

    let frames = split_syx_frames(&syx);
    assert!(
        !frames.is_empty(),
        "{label}: split_syx_frames produced zero frames"
    );

    let mut ingested = Sc88ProState {
        device_id: state.device_id,
        port: state.port,
        ..Default::default()
    };

    for (idx, frame) in frames.iter().enumerate() {
        assert_eq!(
            frame.first().copied(),
            Some(0xF0),
            "{label} frame {idx}: missing F0"
        );
        assert_eq!(
            frame.last().copied(),
            Some(0xF7),
            "{label} frame {idx}: missing F7"
        );
        for &b in &frame[1..frame.len() - 1] {
            assert!(b <= 0x7F, "{label} frame {idx}: non-7-bit byte 0x{b:02X}");
        }
        if frame.len() >= 11 && frame[1] == 0x41 && frame[3] == 0x42 && frame[4] == 0x12 {
            let expected_csum = roland_7bit(&frame[5..frame.len() - 2]);
            let got_csum = frame[frame.len() - 2];
            assert_eq!(
                got_csum, expected_csum,
                "{label} frame {idx}: checksum mismatch"
            );
        }
        assert!(
            dev.ingest_hardware_midi(&mut ingested, state.port, frame)
                .is_state_changed(),
            "{label} frame {idx}: expected SysEx DT1 frame to ingest cleanly"
        );
    }

    assert_expected_hw_match(&format!("{label}-syx"), &ingested, state, dev);
}

fn assert_smf_roundtrip(label: &str, dev: &Sc88Pro, state: &Sc88ProState) {
    let smf_bytes = export_device_setup_smf(dev, state, false, 120.0, 480, 30);
    assert!(
        !smf_bytes.is_empty(),
        "{label}: export_device_setup_smf produced empty bytes"
    );

    let mut ingested = Sc88ProState {
        device_id: state.device_id,
        port: state.port,
        ..Default::default()
    };
    let rep = import_smf_setup(&smf_bytes, dev, &mut ingested, true)
        .unwrap_or_else(|e| panic!("{label}: setup SMF import failed: {e}"));
    assert!(rep.events_processed > 0, "{label}: SMF imported 0 events");

    assert_expected_hw_match(&format!("{label}-smf"), &ingested, state, dev);
}

#[test]
fn loads_v1_fixture_preserving_all_fields_and_defaulting_new_ones() {
    let mut persisted: HostPersistedState<Sc88Pro> =
        serde_json::from_str(STATE_V1_JSON).expect("state_v1.json must deserialize cleanly");

    assert_eq!(persisted.device_state.device_id, 0x11);
    assert_eq!(persisted.device_state.selected_part, 2);
    assert_eq!(persisted.sysex_cooldown_ms, 35);
    assert!(persisted.hardware_sync_enabled);
    assert_eq!(persisted.active_scene, Some(0));
    assert_eq!(
        persisted.scenes[0].as_ref().map(|s| s.name.as_str()),
        Some("Verse")
    );

    // Part 1 fields preserved
    let p0 = &persisted.device_state.parts[0];
    assert_eq!(p0.map, ToneMap::Sc88);
    assert_eq!(p0.bank_msb, 16);
    assert_eq!(p0.program, 0);
    assert_eq!(p0.level, 112);
    assert_eq!(p0.pan, 36);
    assert!(!p0.random_pan);
    assert!(!p0.eq_enabled);
    assert_eq!(p0.output_assign, 1);
    assert!(p0.efx_enabled);
    assert_eq!(p0.pitch_bend_range, 0x4C);
    assert_eq!(p0.fine_tune, 70);
    assert!(p0.portamento_on);
    assert_eq!(p0.portamento_time, 32);
    assert!(p0.soloed);
    assert_eq!(p0.mod_matrix.cc1_num, 16);
    assert_eq!(p0.mod_matrix.cc2_num, 17);
    assert_eq!(
        p0.mod_matrix.get(ModSource::Mod, ModDest::Lfo1PitchDepth),
        10
    );

    // Part 2 had legacy pan: 0 before sanitize_for_device
    assert_eq!(persisted.device_state.parts[1].pan, 0);
    assert!(!persisted.device_state.parts[1].random_pan);
    assert!(persisted.device_state.parts[1].muted);

    // Part 10 & Part 16
    assert_eq!(persisted.device_state.parts[9].map, ToneMap::Sc55);
    assert_eq!(persisted.device_state.parts[9].program, 16);
    assert_eq!(persisted.device_state.parts[9].rhythm_map, 1);
    assert_eq!(persisted.device_state.parts[15].midi_channel, 14);
    assert!(persisted.device_state.parts[15].eq_enabled);

    // Global & EFX
    assert_eq!(persisted.device_state.reverb.level, 80);
    assert_eq!(persisted.device_state.chorus.depth, 32);
    assert_eq!(persisted.device_state.delay.feedback, 90);
    assert_eq!(persisted.device_state.eq.low_gain, 0x48);
    assert_eq!(persisted.device_state.efx.type_msb, 0x01);
    assert_eq!(persisted.device_state.efx.type_lsb, 0x11);
    assert_eq!(persisted.device_state.efx.params[0], 0x30);

    // MIDI learn bindings preserved
    assert_eq!(
        persisted
            .midi_learn
            .find_by_param(&Sc88ProParamId::PartCutoff(0)),
        Some(MidiBindingKey::channel_cc(0, 74))
    );
    assert_eq!(
        persisted
            .midi_learn
            .find_by_param(&Sc88ProParamId::PartPitchBendRange(0)),
        Some(MidiBindingKey::channel_cc(0, 71))
    );

    // Sanitize migrates legacy v1 pan == 0 -> random_pan = true, pan = 64
    // and syncs pitch_bend_range -> mod_matrix(Bend, Pitch).
    let dev = Sc88Pro::new();
    persisted.sanitize_for_device(&dev);

    assert!(persisted.device_state.parts[1].random_pan);
    assert_eq!(persisted.device_state.parts[1].pan, 64);
    assert_eq!(persisted.device_state.parts[1].effective_pan_byte(), 0x00);

    assert_eq!(
        persisted.device_state.parts[0]
            .mod_matrix
            .get(ModSource::Bend, ModDest::Pitch),
        0x4C
    );
    assert_eq!(
        dev.get_param_norm(
            &persisted.device_state,
            &Sc88ProParamId::PartModDepth {
                part: 0,
                source: ModSource::Bend,
                dest: ModDest::Pitch,
            }
        ),
        Some(0.5)
    );
    assert_eq!(
        persisted.device_state.parts[0].mod_matrix,
        PartModMatrix {
            cc1_num: 16,
            cc2_num: 17,
            ..{
                let mut m = PartModMatrix::default();
                m.set(ModSource::Bend, ModDest::Pitch, 0x4C);
                m
            }
        }
    );

    // Scene 0 also sanitized cleanly
    let scene0 = &persisted.scenes[0].as_ref().unwrap().state;
    assert!(scene0.parts[1].random_pan);
    assert_eq!(scene0.parts[1].pan, 64);
    assert_eq!(
        scene0.parts[0]
            .mod_matrix
            .get(ModSource::Bend, ModDest::Pitch),
        0x4C
    );

    // v1 defaults drum_maps to empty and migrates Part 10 legacy rhythm_map=1 -> RhythmMode::DrumMap1
    assert!(persisted.device_state.drum_maps[0].is_empty());
    assert!(persisted.device_state.drum_maps[1].is_empty());
    assert_eq!(
        persisted.device_state.parts[9].rhythm_mode,
        RhythmMode::DrumMap1
    );
    assert_eq!(
        persisted.device_state.parts[0].rhythm_mode,
        RhythmMode::Normal
    );
    for p in &persisted.device_state.parts {
        assert_eq!(p.scale_tuning, [0; 12]);
    }
    assert_eq!(persisted.device_state.system, SystemState::default());
    assert_eq!(
        persisted.modulators,
        std::array::from_fn(ModLaneConfig::default_for_lane)
    );
    assert_syx_roundtrip("state_v1", &dev, &persisted.device_state);
    assert_smf_roundtrip("state_v1", &dev, &persisted.device_state);
}

#[test]
fn loads_s2_fixture_preserving_mod_matrix_and_sparse_drum_maps() {
    let mut persisted: HostPersistedState<Sc88Pro> =
        serde_json::from_str(STATE_S2_JSON).expect("state_s2.json must deserialize cleanly");
    let dev = Sc88Pro::new();
    persisted.sanitize_for_device(&dev);

    let s = &persisted.device_state;
    assert_eq!(s.selected_part, 9);
    assert_eq!(s.selected_drum_map, 1);
    assert_eq!(s.selected_drum_note, 38);

    // Part 1: mod matrix, CC1/CC2, random_pan, eq_enabled = false
    assert_eq!(s.parts[0].mod_matrix.cc1_num, 74);
    assert_eq!(s.parts[0].mod_matrix.cc2_num, 71);
    assert_eq!(
        s.parts[0]
            .mod_matrix
            .get(ModSource::Cc1, ModDest::TvfCutoff),
        92
    );
    assert!(s.parts[0].random_pan);
    assert!(!s.parts[0].eq_enabled);

    // Multi-kit rhythm: Part 10 = DrumMap1, Part 11 = DrumMap2 (TR-808)
    assert_eq!(s.parts[9].effective_rhythm_mode(), RhythmMode::DrumMap1);
    assert_eq!(s.parts[10].effective_rhythm_mode(), RhythmMode::DrumMap2);
    assert_eq!(s.parts[10].program, 25);

    // Sparse drum overrides preserved
    assert_eq!(s.drum_maps[0].len(), 2);
    assert_eq!(
        s.drum_maps[0]
            .get(&36)
            .and_then(|d| d.get(DrumNoteField::PitchCoarse)),
        Some(42)
    );
    assert_eq!(
        s.drum_maps[0]
            .get(&36)
            .and_then(|d| d.get(DrumNoteField::Level)),
        Some(118)
    );
    assert_eq!(
        s.drum_maps[0]
            .get(&42)
            .and_then(|d| d.get(DrumNoteField::Pan)),
        Some(0)
    );
    assert_eq!(s.drum_maps[1].len(), 2);
    assert_eq!(
        s.drum_maps[1]
            .get(&38)
            .and_then(|d| d.get(DrumNoteField::DelaySend)),
        Some(48)
    );
    assert_eq!(
        s.drum_maps[1]
            .get(&38)
            .and_then(|d| d.get(DrumNoteField::RxNoteOff)),
        Some(1)
    );
    assert_eq!(
        s.drum_maps[1]
            .get(&39)
            .and_then(|d| d.get(DrumNoteField::AssignGroup)),
        Some(5)
    );

    // MIDI learn binding on DrumNote preserved
    assert_eq!(
        persisted
            .midi_learn
            .find_by_param(&Sc88ProParamId::DrumNote {
                map: 1,
                note: 38,
                field: DrumNoteField::PitchCoarse,
            }),
        Some(MidiBindingKey::channel_cc(9, 21))
    );

    // Full hardware sync emits only the 6 sparse 0x41 overrides
    let mut q = OutboundQueue::default();
    dev.sync_hardware(s, &mut q);
    let mut drum_addrs = Vec::new();
    while !q.is_empty() {
        q.drain_ready(|p| {
            if p.is_sysex && p.as_slice()[5] == 0x41 {
                drum_addrs.push([p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]]);
            }
        });
        if !q.is_empty() {
            q.advance_ms(30);
        }
    }
    assert_eq!(
        drum_addrs,
        vec![
            [0x41, 0x01, 36],
            [0x41, 0x02, 36],
            [0x41, 0x04, 42],
            [0x41, 0x17, 38],
            [0x41, 0x19, 38],
            [0x41, 0x13, 39],
        ]
    );
    for p in &persisted.device_state.parts {
        assert_eq!(p.scale_tuning, [0; 12]);
    }
    assert_eq!(persisted.device_state.system, SystemState::default());
    assert_eq!(
        persisted.modulators,
        std::array::from_fn(ModLaneConfig::default_for_lane)
    );
    assert_syx_roundtrip("state_s2", &dev, s);
    assert_smf_roundtrip("state_s2", &dev, s);
}

#[test]
fn loads_s3_fixture_preserving_scale_tuning_and_modulators() {
    let mut persisted: HostPersistedState<Sc88Pro> =
        serde_json::from_str(STATE_S3_JSON).expect("state_s3.json must deserialize cleanly");
    let dev = Sc88Pro::new();
    persisted.sanitize_for_device(&dev);

    let s = &persisted.device_state;
    assert_eq!(
        s.parts[0].scale_tuning,
        TemperamentPreset::JustMajor.offsets_for_root(2)
    );
    assert_eq!(
        s.parts[1].scale_tuning,
        [-6, 45, -2, -12, -51, -8, 43, -4, 47, 0, -10, -49]
    );
    for p in &s.parts[2..] {
        assert_eq!(p.scale_tuning, [0; 12]);
    }

    assert!(persisted.modulators[0].enabled);
    assert_eq!(persisted.modulators[0].channel, 0);
    assert_eq!(persisted.modulators[0].cc, 74);
    assert_eq!(persisted.modulators[0].mode, ModMode::Lfo(LfoWave::Sine));
    assert_eq!(
        persisted.modulators[0].sync_rate,
        ModRate::Synced(NoteSubdivision::Whole)
    );

    assert!(persisted.modulators[1].enabled);
    assert_eq!(persisted.modulators[1].channel, 0);
    assert_eq!(persisted.modulators[1].cc, 16);
    assert!(matches!(
        persisted.modulators[1].mode,
        ModMode::StepSeq { length: 8, .. }
    ));
    assert_eq!(
        persisted.modulators[1].sync_rate,
        ModRate::Synced(NoteSubdivision::Sixteenth)
    );
    assert!(!persisted.modulators[2].enabled);
    assert!(!persisted.modulators[3].enabled);

    // Verify full hardware sync emits single 22-byte 40 1x 40 packet for Part 1 & Part 2
    let mut q = OutboundQueue::default();
    dev.sync_hardware(s, &mut q);
    let mut scale_pkts = Vec::new();
    while !q.is_empty() {
        q.drain_ready(|p| {
            if p.is_sysex
                && p.as_slice().len() >= 8
                && p.as_slice()[5] == 0x40
                && p.as_slice()[7] == 0x40
            {
                let mid = p.as_slice()[6];
                if (0x10..=0x1F).contains(&mid) {
                    scale_pkts.push((mid, p.as_slice().len()));
                }
            }
        });
        if !q.is_empty() {
            q.advance_ms(30);
        }
    }
    assert_eq!(scale_pkts, vec![(0x11, 22), (0x12, 22)]);
    assert_eq!(persisted.device_state.system, SystemState::default());
    assert_syx_roundtrip("state_s3", &dev, s);
    assert_smf_roundtrip("state_s3", &dev, s);
}

#[test]
fn loads_s4_fixture_preserving_system_patch_name_fx_and_output_routing() {
    let mut persisted: HostPersistedState<Sc88Pro> =
        serde_json::from_str(STATE_S4_JSON).expect("state_s4.json must deserialize cleanly");
    let dev = Sc88Pro::new();
    persisted.sanitize_for_device(&dev);

    let s = &persisted.device_state;
    assert_eq!(s.system.master_tune_tenths, 196);
    assert_eq!(s.system.master_volume, 108);
    assert_eq!(s.system.master_key_shift, 66);
    assert_eq!(s.system.master_pan, 72);
    assert_eq!(s.system.patch_name, "Live Brass S4");
    assert!(s.system.sync_scene_name_to_lcd);

    assert_eq!(s.reverb.predelay_time, 36);
    assert_eq!(s.chorus.send_to_reverb, 44);
    assert_eq!(s.chorus.send_to_delay, 28);
    assert_eq!(s.parts[9].output_assign, 2);
    assert_eq!(s.parts[15].output_assign, 3);

    let mut q = OutboundQueue::default();
    dev.sync_hardware(s, &mut q);
    let mut addrs = Vec::new();
    while !q.is_empty() {
        q.drain_ready(|p| {
            if p.is_sysex && p.as_slice().len() >= 10 {
                addrs.push((
                    [p.as_slice()[5], p.as_slice()[6], p.as_slice()[7]],
                    p.as_slice().len(),
                ));
            }
        });
        if !q.is_empty() {
            q.advance_ms(30);
        }
    }
    assert!(addrs.contains(&([0x40, 0x00, 0x00], 14)));
    assert!(addrs.contains(&([0x40, 0x00, 0x04], 11)));
    assert!(addrs.contains(&([0x40, 0x00, 0x05], 11)));
    assert!(addrs.contains(&([0x40, 0x00, 0x06], 11)));
    assert!(addrs.contains(&([0x40, 0x01, 0x00], 26)));
    assert!(addrs.contains(&([0x40, 0x01, 0x37], 11)));
    assert!(addrs.contains(&([0x40, 0x01, 0x3F], 11)));
    assert!(addrs.contains(&([0x40, 0x01, 0x40], 11)));
    assert!(addrs.contains(&([0x40, 0x40, 0x21], 11)));
    assert!(addrs.contains(&([0x40, 0x4F, 0x21], 11)));
    assert_syx_roundtrip("state_s4", &dev, s);
    assert_smf_roundtrip("state_s4", &dev, s);
}

#[test]
fn loads_s5_fixture_preserving_performance_splits_voice_reserve_rx_and_smf_roundtrip() {
    let mut persisted: HostPersistedState<Sc88Pro> =
        serde_json::from_str(STATE_S5_JSON).expect("state_s5.json must deserialize cleanly");
    let dev = Sc88Pro::new();
    persisted.sanitize_for_device(&dev);

    let s = &persisted.device_state;
    assert_eq!(
        s.system.voice_reserve,
        [10, 6, 4, 0, 0, 0, 0, 0, 0, 14, 0, 0, 0, 0, 0, 8]
    );
    assert!(!s.parts[0].poly_mode);
    assert_eq!(s.parts[0].pitch_offset_fine_tenths, -25);
    assert_eq!(s.parts[0].vel_sense_depth, 84);
    assert_eq!(s.parts[0].vel_sense_offset, 52);
    assert_eq!(s.parts[0].key_range_low, 36);
    assert_eq!(s.parts[0].key_range_high, 84);
    assert_eq!(s.parts[0].tone_map0_number, 2);
    assert!(!s.parts[1].rx_filters.program_change);
    assert!(!s.parts[1].rx_filters.bank_select);
    assert!(!s.parts[1].rx_filters.bank_select_lsb);
    assert!(!s.parts[1].rx_filters.volume);
    assert!(!s.parts[1].rx_filters.panpot);
    assert!(s.parts[1].rx_filters.note_message);

    assert_syx_roundtrip("state_s5", &dev, s);

    // End-to-end SMF setup export -> import round-trip
    let smf_bytes = export_device_setup_smf(&dev, s, false, 120.0, 480, 30);
    let mut smf_ingested = Sc88ProState {
        device_id: s.device_id,
        port: s.port,
        ..Default::default()
    };
    let rep = import_smf_setup(&smf_bytes, &dev, &mut smf_ingested, true)
        .expect("exported state_s5 setup SMF must import cleanly");
    assert!(rep.events_processed > 0);

    let mut expected_hw = s.clone();
    expected_hw.system.sync_scene_name_to_lcd = smf_ingested.system.sync_scene_name_to_lcd;
    for i in 0..16usize {
        expected_hw.parts[i].muted = false;
        expected_hw.parts[i].soloed = false;
    }
    let any_solo = s.parts.iter().any(|p| p.soloed);
    for i in 0..16usize {
        if s.parts[i].muted || (any_solo && !s.parts[i].soloed) {
            expected_hw.parts[i].level = 0;
        }
    }
    let mut q = OutboundQueue::default();
    dev.diff_states(&smf_ingested, &expected_hw, &mut q);
    assert!(
        q.is_empty(),
        "state_s5: expected zero diff after SMF export -> import roundtrip"
    );
}

#[test]
fn loads_s6_fixture_preserving_mode2_group_b_user_memory_and_lcd() {
    let mut persisted: HostPersistedState<Sc88Pro> =
        serde_json::from_str(STATE_S6_JSON).expect("state_s6.json must deserialize cleanly");
    let dev = Sc88Pro::new();
    persisted.sanitize_for_device(&dev);

    let s = &persisted.device_state;
    assert!(s.double_module_mode);
    assert!(s.editing_group_b);
    assert_eq!(s.parts_b[0].level, 96);
    assert_eq!(s.parts_b[0].pan, 30);
    assert_eq!(s.parts_b[15].bank_msb, 8);
    assert_eq!(s.parts_b[15].program, 48);
    assert!(s.lcd_sync_scene_efx);
    assert_eq!(s.lcd_text, "DoubleMode Stage");
    assert_eq!(s.lcd_bitmap[0], 0x8001);
    assert_eq!(
        s.user_memory.drum_sets[0].as_ref().map(|d| d.name.as_str()),
        Some("Live Kit 65")
    );
    assert!(s
        .user_memory
        .instruments
        .contains_key(&dev_sc88pro::user_instrument_key(0, 7)));

    // MODE-2 constraint: sync_hardware() must emit ZERO 40 02 xx, EQ (40/50 4x 20), or Out (40/50 4x 21),
    // and Group B edits emit [0x50, ...] DT1 that round-trips cleanly back into parts_b.
    let mut q = OutboundQueue::new(0);
    dev.sync_hardware(s, &mut q);
    let mut ing = Sc88ProState::default();
    while !q.is_empty() {
        q.drain_ready(|pkt| {
            let b = pkt.as_slice();
            if pkt.is_sysex && b.len() >= 9 && b[3] == 0x42 && b[4] == 0x12 {
                assert!(
                    b[5] != 0x40 || b[6] != 0x02,
                    "MODE-2 must not emit Global EQ"
                );
                if matches!(b[5], 0x40 | 0x50) && (0x40..=0x4F).contains(&b[6]) {
                    assert!(
                        !matches!(b[7], 0x20 | 0x21),
                        "MODE-2 must not emit Part EQ or Output Assign"
                    );
                }
                let _ = dev.ingest_hardware_midi(&mut ing, 0, b);
            }
        });
        if !q.is_empty() {
            q.advance_ms(50);
        }
    }
    assert!(ing.double_module_mode);
    assert_eq!(ing.parts_b[0].level, s.parts_b[0].level);
    assert_eq!(ing.parts_b[0].pan, s.parts_b[0].pan);
    assert_eq!(ing.parts_b[15].bank_msb, s.parts_b[15].bank_msb);
    assert_eq!(ing.parts_b[15].program, s.parts_b[15].program);

    assert_syx_roundtrip("state_s6", &dev, s);
    assert_smf_roundtrip("state_s6", &dev, s);
}
