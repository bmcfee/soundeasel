use dev_sc88pro::{
    ModDest, ModSource, PartModMatrix, Sc88Pro, Sc88ProParamId, ToneMap,
};
use midi_host_core::{HostPersistedState, MidiBindingKey, SynthDevice};

const STATE_V1_JSON: &str = include_str!("fixtures/state_v1.json");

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
}
