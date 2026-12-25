use dev_sc88pro::{
    DrumNoteField, ModDest, ModSource, PartModMatrix, RhythmMode, Sc88Pro, Sc88ProParamId,
    SystemState, TemperamentPreset, ToneMap,
};
use midi_host_core::{
    HostPersistedState, LfoWave, MidiBindingKey, ModLaneConfig, ModMode, ModRate, NoteSubdivision,
    OutboundQueue, SynthDevice,
};

const STATE_V1_JSON: &str = include_str!("fixtures/state_v1.json");
const STATE_S2_JSON: &str = include_str!("fixtures/state_s2.json");
const STATE_S3_JSON: &str = include_str!("fixtures/state_s3.json");
const STATE_S4_JSON: &str = include_str!("fixtures/state_s4.json");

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
    assert_eq!(persisted.device_state.parts[9].rhythm_mode, RhythmMode::DrumMap1);
    assert_eq!(persisted.device_state.parts[0].rhythm_mode, RhythmMode::Normal);
    for p in &persisted.device_state.parts {
        assert_eq!(p.scale_tuning, [0; 12]);
    }
    assert_eq!(persisted.device_state.system, SystemState::default());
    assert_eq!(
        persisted.modulators,
        std::array::from_fn(ModLaneConfig::default_for_lane)
    );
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
        s.parts[0].mod_matrix.get(ModSource::Cc1, ModDest::TvfCutoff),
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
        s.drum_maps[0].get(&36).and_then(|d| d.get(DrumNoteField::PitchCoarse)),
        Some(42)
    );
    assert_eq!(
        s.drum_maps[0].get(&36).and_then(|d| d.get(DrumNoteField::Level)),
        Some(118)
    );
    assert_eq!(
        s.drum_maps[0].get(&42).and_then(|d| d.get(DrumNoteField::Pan)),
        Some(0)
    );
    assert_eq!(s.drum_maps[1].len(), 2);
    assert_eq!(
        s.drum_maps[1].get(&38).and_then(|d| d.get(DrumNoteField::DelaySend)),
        Some(48)
    );
    assert_eq!(
        s.drum_maps[1].get(&38).and_then(|d| d.get(DrumNoteField::RxNoteOff)),
        Some(1)
    );
    assert_eq!(
        s.drum_maps[1].get(&39).and_then(|d| d.get(DrumNoteField::AssignGroup)),
        Some(5)
    );

    // MIDI learn binding on DrumNote preserved
    assert_eq!(
        persisted.midi_learn.find_by_param(&Sc88ProParamId::DrumNote {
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
            if p.is_sysex && p.as_slice().len() >= 8 && p.as_slice()[5] == 0x40 && p.as_slice()[7] == 0x40 {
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
    assert_eq!(
        scale_pkts,
        vec![(0x11, 22), (0x12, 22)]
    );
    assert_eq!(persisted.device_state.system, SystemState::default());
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
}
