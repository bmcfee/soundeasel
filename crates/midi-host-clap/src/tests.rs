use super::*;
use nice_plug::midi::{Channel, Key, VoiceID};
use nice_plug::params::InternalParamMut;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct TestState {
    vals: [u8; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum TestParam {
    P(usize),
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
enum TestCmd {
    Set(usize, u8),
}

#[derive(Default)]
struct TestDevice;

impl SynthDevice for TestDevice {
    type State = TestState;
    type ParamId = TestParam;
    type EditCmd = TestCmd;

    fn name(&self) -> &'static str {
        "Test Synth"
    }
    fn clap_id(&self) -> &'static str {
        "com.test.synth"
    }
    fn vendor(&self) -> &'static str {
        "Test"
    }

    fn apply_edit(&self, state: &mut Self::State, cmd: Self::EditCmd, out: &mut OutboundQueue) {
        let TestCmd::Set(idx, v) = cmd;
        state.vals[idx] = v;
        out.push(OutboundPacket::sysex(
            0,
            &[0xF0, 0x41, 0x10, idx as u8, v, 0xF7],
            Some([0, 0, 0, idx as u8]),
        ));
    }

    fn get_param_norm(&self, state: &Self::State, id: &Self::ParamId) -> Option<f32> {
        let TestParam::P(i) = *id;
        Some(f32::from(state.vals[i]) / 127.0)
    }

    fn set_param_norm(
        &self,
        state: &mut Self::State,
        id: &Self::ParamId,
        norm: f32,
        out: &mut OutboundQueue,
    ) {
        let TestParam::P(i) = *id;
        let v = (norm.clamp(0.0, 1.0) * 127.0).round() as u8;
        state.vals[i] = v;
        out.push(OutboundPacket::sysex(
            0,
            &[0xF0, 0x41, 0x10, i as u8, v, 0xF7],
            Some([0, 0, 0, i as u8]),
        ));
    }

    fn context_bank(&self, _state: &Self::State, _tab_id: u8) -> [Option<Self::ParamId>; 8] {
        [
            Some(TestParam::P(0)),
            Some(TestParam::P(1)),
            Some(TestParam::P(2)),
            Some(TestParam::P(3)),
            None,
            None,
            None,
            None,
        ]
    }

    fn reset_messages(&self, _state: &Self::State, out: &mut OutboundQueue) {
        out.push_sysex_with_min_cooldown(
            OutboundPacket::sysex(0, &[0xF0, 0x7E, 0x7F, 0xF7], None),
            50,
        );
    }

    fn sync_diff(&self, state: &Self::State, out: &mut OutboundQueue) {
        self.diff_states(&TestState::default(), state, out);
    }

    fn diff_states(&self, from: &Self::State, to: &Self::State, out: &mut OutboundQueue) {
        for i in 0..4 {
            if to.vals[i] != from.vals[i] {
                out.push(OutboundPacket::sysex(
                    0,
                    &[0xF0, 0x41, 0x10, i as u8, to.vals[i], 0xF7],
                    Some([0, 0, 0, i as u8]),
                ));
            }
        }
    }
}

impl ClapDeviceInfo for TestDevice {
    const PLUGIN_NAME: &'static str = "Test Synth";
    const PLUGIN_VENDOR: &'static str = "Test";
    const CLAP_ID: &'static str = "com.test.synth";
}

#[derive(Default)]
struct DummyUi;
impl SynthUi<TestDevice> for DummyUi {
    fn active_tab_id(&self) -> u8 {
        0
    }
    fn ui(
        &mut self,
        _ui: &mut egui::Ui,
        _device: &TestDevice,
        _ctx: &mut HostUiContext<'_, TestDevice>,
    ) {
    }
}

#[test]
fn clap_target_embeds_egui_default_fonts() {
    let fonts = egui::FontDefinitions::default();
    assert!(
        !fonts.font_data.is_empty(),
        "egui default_fonts feature must be enabled for CLAP builds so text does not render as empty boxes"
    );
}

#[test]
fn fixed_sysex_and_packet_conversion_roundtrip() {
    let raw_sx = [
        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7,
    ];
    let sx = FixedSysEx::from_buffer(&raw_sx).unwrap();
    let (buf, len) = sx.as_buffer();
    assert_eq!(&buf[..len], &raw_sx);
    assert!(FixedSysEx::from_buffer(&[0xB0, 0x07, 0x64]).is_none());

    let pc_pkt = OutboundPacket::channel_2(0, 0xC2, 42);
    assert_eq!(
        packet_to_note_event(12, &pc_pkt),
        Some(NoteEvent::MidiProgramChange {
            timing: 12,
            channel: 2,
            program: 42
        })
    );

    let cc_pkt = OutboundPacket::channel_3(0, 0xB1, 7, 127);
    assert_eq!(
        packet_to_note_event(5, &cc_pkt),
        Some(NoteEvent::MidiCC {
            timing: 5,
            channel: 1,
            cc: 7,
            value: 1.0
        })
    );

    let sx_pkt = OutboundPacket::sysex(0, &raw_sx, None);
    match packet_to_note_event(99, &sx_pkt) {
        Some(NoteEvent::MidiSysEx { timing, message }) => {
            assert_eq!(timing, 99);
            assert_eq!(message.as_slice(), &raw_sx);
        }
        other => panic!("expected MidiSysEx, got {other:?}"),
    }
}

struct TestEventIo {
    incoming: std::collections::VecDeque<NoteEvent<FixedSysEx>>,
    emitted: Vec<NoteEvent<FixedSysEx>>,
}

impl TestEventIo {
    fn new(incoming: Vec<NoteEvent<FixedSysEx>>) -> Self {
        Self {
            incoming: incoming.into(),
            emitted: Vec::new(),
        }
    }
}

impl EventIo for TestEventIo {
    fn next_event(&mut self) -> Option<NoteEvent<FixedSysEx>> {
        self.incoming.pop_front()
    }
    fn send_event(&mut self, ev: NoteEvent<FixedSysEx>) {
        self.emitted.push(ev);
    }
}

#[test]
fn rt_process_emits_strictly_monotonic_timestamps_and_routes_learn() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;
    plugin.audio_queue.set_cooldown_ms(30);

    let mut io = TestEventIo::new(vec![
        NoteEvent::NoteOn {
            timing: 4,
            voice_id: VoiceID::Wildcard,
            channel: Channel::Number(0),
            key: Key::Number(60),
            velocity: 0.8,
        },
        NoteEvent::MidiCC {
            timing: 8,
            channel: 0,
            cc: 64,
            value: 1.0,
        },
        NoteEvent::MidiCC {
            timing: 12,
            channel: 0,
            cc: 21,
            value: 2.0 / 127.0,
        },
        NoteEvent::MidiCC {
            timing: 16,
            channel: 0,
            cc: 21,
            value: 100.0 / 127.0,
        },
    ]);

    plugin.process_rt_step(512, &mut io);
    let emitted = io.emitted;

    // Strictly monotonic timestamps!
    for w in emitted.windows(2) {
        assert!(
            w[0].timing() <= w[1].timing(),
            "non-monotonic output timestamps: {} > {}",
            w[0].timing(),
            w[1].timing()
        );
    }

    // NoteOn (t=4) + CC#64 (t=8) + SysEx from CC#21 latch (t=12); CC#21 @ t=16 stays coalesced during cooldown
    assert!(matches!(emitted[0], NoteEvent::NoteOn { timing: 4, .. }));
    assert!(matches!(
        emitted[1],
        NoteEvent::MidiCC {
            timing: 8,
            cc: 64,
            ..
        }
    ));
    assert!(matches!(
        emitted[2],
        NoteEvent::MidiSysEx { timing: 12, .. }
    ));
    assert_eq!(plugin.audio_state.vals[0], 100);
}

#[test]
fn state_json_restore_enqueues_reset_and_paced_sync_diff() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;

    let mut persisted = HostPersistedState::for_device(
        &TestDevice,
        TestState {
            vals: [10, 20, 0, 0],
        },
    );
    persisted.sysex_cooldown_ms = 30;
    let json = serde_json::to_string(&persisted).unwrap();
    // Simulate CLAP host calling state.load() via PersistentField::set
    plugin.params.state_json.set(json);

    assert!(plugin.restore_state_from_params_if_needed());
    assert_eq!(plugin.audio_state.vals, [10, 20, 0, 0]);
    // 1 reset + 2 diff packets = 3 SysEx packets
    assert_eq!(plugin.audio_queue.sysex_len(), 3);

    // Block 1 (512 samples): emits Reset only (arms 50 ms post-reset cooldown)
    let mut io1 = TestEventIo::new(Vec::new());
    let status1 = plugin.process_rt_step(512, &mut io1);
    assert_eq!(io1.emitted.len(), 1);
    assert_eq!(status1, ProcessStatus::KeepAlive);

    // Block 2 (2400 samples = 50 ms at 48 kHz): emits diff packet 1
    let mut io2 = TestEventIo::new(Vec::new());
    let status2 = plugin.process_rt_step(2400, &mut io2);
    assert_eq!(io2.emitted.len(), 1);
    assert_eq!(status2, ProcessStatus::KeepAlive);

    // Block 3 (1440 samples = 30 ms at 48 kHz): emits diff packet 2, returns Normal
    let mut io3 = TestEventIo::new(Vec::new());
    let status3 = plugin.process_rt_step(1440, &mut io3);
    assert_eq!(io3.emitted.len(), 1);
    assert_eq!(status3, ProcessStatus::Normal);
}

#[test]
fn state_json_restore_respects_auto_sync_on_load_false() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;

    let mut persisted = HostPersistedState::for_device(
        &TestDevice,
        TestState {
            vals: [10, 20, 0, 0],
        },
    );
    persisted.auto_sync_on_load = false;
    let json = serde_json::to_string(&persisted).unwrap();
    plugin.params.state_json.set(json);

    assert!(plugin.restore_state_from_params_if_needed());
    assert_eq!(plugin.audio_state.vals, [10, 20, 0, 0]);
    assert!(
        plugin.audio_queue.is_empty(),
        "auto_sync_on_load=false must not enqueue hardware sync packets on project load"
    );

    let mut io = TestEventIo::new(Vec::new());
    let status = plugin.process_rt_step(512, &mut io);
    assert!(io.emitted.is_empty());
    assert_eq!(status, ProcessStatus::Normal);
}

#[test]
fn macro_automation_and_midi_learn_work_lock_free_in_process() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;

    unsafe {
        plugin.params.macro_1._internal_set_normalized_value(1.0);
    }

    let mut io = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io);
    assert_eq!(plugin.audio_state.vals[0], 127);
    assert_eq!(io.emitted.len(), 1);
    match io.emitted[0] {
        NoteEvent::MidiSysEx { message, .. } => {
            assert_eq!(message.as_slice(), &[0xF0, 0x41, 0x10, 0, 127, 0xF7]);
        }
        ref other => panic!("expected SysEx from Macro 1, got {other:?}"),
    }

    let mut editor = plugin.initial_editor.take().unwrap();
    assert!(matches!(
        editor.from_audio_rx.pop(),
        Ok(AudioToUi::ParamNormChanged {
            param: TestParam::P(0),
            norm,
        }) if (norm - 1.0).abs() < 1e-5
    ));

    editor
        .to_audio_tx
        .push(UiToAudio::ArmLearn(TestParam::P(2)))
        .unwrap();

    let mut io_learn = TestEventIo::new(vec![NoteEvent::MidiCC {
        timing: 10,
        channel: 2,
        cc: 74,
        value: 0.5,
    }]);
    plugin.process_rt_step(256, &mut io_learn);

    assert!(io_learn.emitted.is_empty());
    assert!(matches!(
        editor.from_audio_rx.pop(),
        Ok(AudioToUi::LearnBound {
            key,
            param: TestParam::P(2),
        }) if key == MidiBindingKey::channel_cc(2, 74)
    ));
}

#[test]
fn scene_select_automation_forwards_over_rtrb_and_diffs_state() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;

    let mut editor = plugin.initial_editor.take().unwrap();
    // Start with [10, 20, 30, 40], capture Scene 1 (slot 0)
    editor.persisted.device_state.vals = [10, 20, 30, 40];
    editor.persisted.capture_scene(0, Some("Intro".to_string()));
    // Change only param 2 -> 99, capture Scene 2 (slot 1)
    editor.persisted.device_state.vals[2] = 99;
    editor
        .persisted
        .capture_scene(1, Some("Chorus".to_string()));
    editor.persisted.scene_trigger = SceneTriggerConfig {
        enabled: true,
        channel: Some(0),
        trigger_kind: midi_host_core::SceneTriggerKind::ProgramChange,
    };
    editor.sync_shared_scenes();
    editor
        .to_audio_tx
        .push(UiToAudio::SyncState(Box::new(
            editor.persisted.device_state.clone(),
        )))
        .unwrap();
    editor
        .to_audio_tx
        .push(UiToAudio::SyncSceneMeta {
            trigger: editor.persisted.scene_trigger,
            populated: editor.persisted.scene_populated_flags(),
        })
        .unwrap();

    // Sync initial state onto audio thread
    let mut io0 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io0);
    assert!(io0.emitted.is_empty());

    // Automate `scene_select` to 1 (Scene 1 -> slot 0): works EVEN WITH GUI CLOSED!
    unsafe {
        plugin
            .params
            .scene_select
            ._internal_set_normalized_value(1.0 / 16.0);
    }
    assert_eq!(plugin.params.scene_select.value(), 1);
    assert_eq!(plugin.params.scene_select.to_string(), "Scene 1");

    // Audio thread forwards slot 0 over rtrb to the scene worker with zero allocations
    let mut io1 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io1);

    // Non-RT scene worker runs diff_states WITHOUT needing the GUI open!
    assert!(plugin.drain_scene_worker_once());

    // Next audio block emits the single diff SysEx packet and adopts new audio_state
    let mut io2 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io2);
    assert_eq!(io2.emitted.len(), 1);
    match io2.emitted[0] {
        NoteEvent::MidiSysEx { message, .. } => {
            assert_eq!(message.as_slice(), &[0xF0, 0x41, 0x10, 2, 30, 0xF7]);
        }
        ref other => panic!("expected diff SysEx for param 2, got {other:?}"),
    }
    assert_eq!(plugin.audio_state.vals, [10, 20, 30, 40]);

    // When GUI eventually refreshes, it mirrors the worker-recalled scene cleanly
    assert!(editor.sync_from_scene_worker());
    assert_eq!(editor.persisted.device_state.vals, [10, 20, 30, 40]);
    assert_eq!(editor.persisted.active_scene, Some(0));

    // Also test incoming MIDI Program Change 1 on Ch 0 triggering Scene 2 (slot 1) with GUI closed
    let mut io3 = TestEventIo::new(vec![NoteEvent::MidiProgramChange {
        timing: 4,
        channel: 0,
        program: 1,
    }]);
    plugin.process_rt_step(256, &mut io3);
    // Consumed (not passed through raw)
    assert!(io3.emitted.is_empty());
    assert!(plugin.drain_scene_worker_once());
    let mut io4 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io4);
    assert_eq!(plugin.audio_state.vals, [10, 20, 99, 40]);
    assert!(editor.sync_from_scene_worker());
    assert_eq!(editor.persisted.device_state.vals, [10, 20, 99, 40]);
    assert_eq!(editor.persisted.active_scene, Some(1));
}

#[test]
fn atomic_follow_part_stem_gate_and_audition_work_in_rt_process() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;

    // Enable Follow-Active-Part -> Ch 3 atomically
    plugin.persist_sync.store_follow_enabled(true);
    plugin.persist_sync.store_active_part_channel(Some(3));

    // Send Note On C4 on Ch 0 -> remapped to Ch 3
    let mut io1 = TestEventIo::new(vec![NoteEvent::NoteOn {
        timing: 0,
        voice_id: VoiceID::Wildcard,
        channel: Channel::Number(0),
        key: Key::Number(60),
        velocity: 0.8,
    }]);
    plugin.process_rt_step(256, &mut io1);
    assert_eq!(io1.emitted.len(), 1);
    assert!(matches!(
        io1.emitted[0],
        NoteEvent::NoteOn {
            channel: Channel::Number(3),
            key: Key::Number(60),
            ..
        }
    ));

    // Switch active part to Ch 5 AND mute Ch 3 via atomic StemGate!
    plugin.persist_sync.store_active_part_channel(Some(5));
    let mut gate = StemGate::new();
    gate.muted[3] = true;
    plugin.persist_sync.store_stem_gate(gate);

    // Release C4 on Ch 0 -> MUST still emit Note Off on original Ch 3 despite mute & part switch!
    let mut io2 = TestEventIo::new(vec![NoteEvent::NoteOff {
        timing: 2,
        voice_id: VoiceID::Wildcard,
        channel: Channel::Number(0),
        key: Key::Number(60),
        velocity: 0.0,
    }]);
    plugin.process_rt_step(256, &mut io2);
    assert_eq!(io2.emitted.len(), 1);
    assert!(matches!(
        io2.emitted[0],
        NoteEvent::NoteOff {
            channel: Channel::Number(3),
            key: Key::Number(60),
            ..
        }
    ));

    // Mute Ch 5: Note On on Ch 0 (remapped to Ch 5) is blocked by StemGate
    gate.muted[5] = true;
    plugin.persist_sync.store_stem_gate(gate);
    let mut io3 = TestEventIo::new(vec![NoteEvent::NoteOn {
        timing: 0,
        voice_id: VoiceID::Wildcard,
        channel: Channel::Number(0),
        key: Key::Number(64),
        velocity: 0.8,
    }]);
    plugin.process_rt_step(256, &mut io3);
    assert!(io3.emitted.is_empty());

    // Trigger 100 ms Audition C4 on Ch 2 over rtrb -> Note On now, Note Off after 4800 samples @ 48 kHz
    let mut editor = plugin.initial_editor.take().unwrap();
    editor
        .to_audio_tx
        .push(UiToAudio::Audition(AuditionTrigger::single_note(
            0, 2, 60, 100, 100,
        )))
        .unwrap();
    let mut io4 = TestEventIo::new(Vec::new());
    let st4 = plugin.process_rt_step(2400, &mut io4); // 50 ms
    assert_eq!(st4, ProcessStatus::KeepAlive);
    assert_eq!(io4.emitted.len(), 1);
    assert!(matches!(
        io4.emitted[0],
        NoteEvent::NoteOn {
            channel: Channel::Number(2),
            key: Key::Number(60),
            ..
        }
    ));

    let mut io5 = TestEventIo::new(Vec::new());
    let st5 = plugin.process_rt_step(2400, &mut io5); // +50 ms = 100 ms total
    assert_eq!(st5, ProcessStatus::Normal);
    assert_eq!(io5.emitted.len(), 1);
    assert!(matches!(
        io5.emitted[0],
        NoteEvent::NoteOff {
            channel: Channel::Number(2),
            key: Key::Number(60),
            ..
        }
    ));
}

#[test]
fn closed_gui_scene_recall_survives_full_gui_ring_macro_edits_and_persists_state() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;

    let mut editor = plugin.initial_editor.take().unwrap();
    editor.persisted.device_state.vals = [10, 20, 30, 40];
    editor.persisted.capture_scene(0, Some("Verse".to_string()));
    editor.persisted.device_state.vals = [10, 20, 99, 40];
    editor
        .persisted
        .capture_scene(1, Some("Chorus".to_string()));
    editor.sync_shared_scenes();
    editor.persist_state_to_params();
    editor
        .to_audio_tx
        .push(UiToAudio::SyncState(Box::new(
            editor.persisted.device_state.clone(),
        )))
        .unwrap();

    let mut io0 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io0);
    // Drain DropOldState from initial sync, then deliberately fill `to_gui_tx` to capacity
    // to simulate a closed CLAP editor window that never drains `from_audio_rx`.
    let _ = editor.drain_audio_notifications();
    while !plugin.to_gui_tx.is_full() {
        plugin
            .to_gui_tx
            .push(AudioToUi::BankTakeoverSnapshot([false; 8]))
            .unwrap();
    }
    assert!(plugin.to_gui_tx.is_full());

    // 1. With GUI closed & `to_gui_tx` FULL, automate Macro 1 -> 1.0 (param 0 = 127)
    unsafe {
        plugin.params.macro_1._internal_set_normalized_value(1.0);
    }
    let mut io1 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io1);
    assert_eq!(plugin.audio_state.vals[0], 127);

    // 2. Automate `scene_select` -> Scene 1 (slot 0: [10, 20, 30, 40]) while `to_gui_tx` is STILL FULL!
    unsafe {
        plugin
            .params
            .scene_select
            ._internal_set_normalized_value(1.0 / 16.0);
    }
    let mut io2 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io2);
    assert!(plugin.drain_scene_worker_once());

    // Next RT blocks (100 ms total @ 48 kHz to clear 30 ms SysEx pacing after Macro 1)
    // MUST apply worker SyncState (returning old Box to `worker_drop_tx`, NOT `to_gui_tx`)
    // and emit diffs for BOTH param 0 (127 -> 10) AND param 2 (99 -> 30)!
    let mut io3 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(4800, &mut io3);
    assert_eq!(plugin.audio_state.vals, [10, 20, 30, 40]);
    let sysex_payloads: Vec<Vec<u8>> = io3
        .emitted
        .iter()
        .filter_map(|ev| match ev {
            NoteEvent::MidiSysEx { message, .. } => Some(message.as_slice().to_vec()),
            _ => None,
        })
        .collect();
    assert!(
        sysex_payloads.contains(&vec![0xF0, 0x41, 0x10, 0, 10, 0xF7]),
        "worker must diff against macro-updated live_state and restore param 0 -> 10: {sysex_payloads:?}"
    );
    assert!(
        sysex_payloads.contains(&vec![0xF0, 0x41, 0x10, 2, 30, 0xF7]),
        "worker must restore param 2 -> 30: {sysex_payloads:?}"
    );

    // Worker drains its returned Box cleanly
    assert!(plugin.drain_scene_worker_once());

    // 3. `params.state_json` was updated for DAW project saves without bumping `host_load_gen`
    assert_eq!(plugin.params.state_json.host_load_gen(), 0);
    let saved: HostPersistedState<TestDevice> =
        serde_json::from_str(&plugin.params.state_json.read_clone()).unwrap();
    assert_eq!(saved.device_state.vals, [10, 20, 30, 40]);
    assert_eq!(saved.active_scene, Some(0));

    // 4. If host now calls `state.load()` (preset switch), GUI reload must NOT be
    //    clobbered by the earlier `worker_recall_gen` when `sync_from_scene_worker()` runs.
    let mut host_preset = HostPersistedState::for_device(
        &TestDevice,
        TestState {
            vals: [77, 88, 0, 0],
        },
    );
    host_preset.auto_sync_on_load = false;
    plugin
        .params
        .state_json
        .set(serde_json::to_string(&host_preset).unwrap());

    editor.reload_if_host_restored();
    assert!(!editor.sync_from_scene_worker());
    assert_eq!(editor.persisted.device_state.vals, [77, 88, 0, 0]);
}

#[test]
fn hardware_sysex_ingestion_updates_state_without_echoing_feedback() {
    #[derive(Default)]
    struct PullDevice;

    impl SynthDevice for PullDevice {
        type State = TestState;
        type ParamId = TestParam;
        type EditCmd = TestCmd;
        fn name(&self) -> &'static str {
            "Pull Synth"
        }
        fn clap_id(&self) -> &'static str {
            "com.test.pull"
        }
        fn vendor(&self) -> &'static str {
            "Test"
        }
        fn supports_hardware_pull(&self) -> bool {
            true
        }
        fn ingest_hardware_midi(
            &self,
            state: &mut Self::State,
            _port: u8,
            raw_msg: &[u8],
        ) -> IngestOutcome<Self::ParamId> {
            if raw_msg.len() == 6 && raw_msg[0] == 0xF0 && raw_msg[5] == 0xF7 {
                let idx = usize::from(raw_msg[3]).min(3);
                state.vals[idx] = raw_msg[4];
                return IngestOutcome::StateChanged {
                    touched_param: Some(TestParam::P(idx)),
                    request_pull: false,
                };
            }
            if raw_msg.len() == 3 && (raw_msg[0] & 0xF0) == 0xB0 && raw_msg[1] == 74 {
                state.vals[0] = raw_msg[2];
                return IngestOutcome::StateChanged {
                    touched_param: Some(TestParam::P(0)),
                    request_pull: false,
                };
            }
            if raw_msg.len() == 2 && (raw_msg[0] & 0xF0) == 0xC0 {
                return IngestOutcome::StateChanged {
                    touched_param: None,
                    request_pull: true,
                };
            }
            IngestOutcome::Ignored
        }
        fn recognizes_hardware_cc(&self, _state: &Self::State, _channel: u8, cc: u8) -> bool {
            cc == 74
        }
        fn recognizes_hardware_pc(&self, _state: &Self::State, _channel: u8, _program: u8) -> bool {
            true
        }
        fn request_hardware_state(&self, _state: &Self::State, out: &mut OutboundQueue) {
            out.push(OutboundPacket::sysex(
                0,
                &[0xF0, 0x43, 0x20, 0x7F, 0x1C, 0x05, 0x0E, 0x0F, 0x00, 0xF7],
                None,
            ));
        }
        fn apply_edit(&self, s: &mut Self::State, c: Self::EditCmd, q: &mut OutboundQueue) {
            TestDevice.apply_edit(s, c, q);
        }
        fn get_param_norm(&self, s: &Self::State, id: &Self::ParamId) -> Option<f32> {
            TestDevice.get_param_norm(s, id)
        }
        fn set_param_norm(
            &self,
            s: &mut Self::State,
            id: &Self::ParamId,
            n: f32,
            q: &mut OutboundQueue,
        ) {
            TestDevice.set_param_norm(s, id, n, q);
        }
        fn context_bank(&self, s: &Self::State, t: u8) -> [Option<Self::ParamId>; 8] {
            TestDevice.context_bank(s, t)
        }
        fn reset_messages(&self, _s: &Self::State, _q: &mut OutboundQueue) {}
        fn sync_diff(&self, s: &Self::State, q: &mut OutboundQueue) {
            TestDevice.sync_diff(s, q);
        }
    }

    #[derive(Default)]
    struct PullUi;
    impl SynthUi<PullDevice> for PullUi {
        fn active_tab_id(&self) -> u8 {
            0
        }
        fn ui(&mut self, _: &mut egui::Ui, _: &PullDevice, _: &mut HostUiContext<'_, PullDevice>) {}
    }

    let mut plugin = MidiHostClap::<PullDevice, PullUi>::new(PullDevice);
    plugin.sample_rate_hz = 48_000.0;
    let mut editor = plugin.initial_editor.take().unwrap();

    let incoming_sx = FixedSysEx::from_slice(&[0xF0, 0x43, 0x10, 2, 111, 0xF7]).unwrap();
    let mut io1 = TestEventIo::new(vec![NoteEvent::MidiSysEx {
        timing: 5,
        message: incoming_sx,
    }]);
    plugin.process_rt_step(256, &mut io1);
    // Incoming hardware SysEx MUST NOT be echoed back out
    assert!(
        io1.emitted.is_empty(),
        "incoming hardware SysEx must not echo"
    );

    // Control worker runs ingest_hardware_midi() off the RT thread
    assert!(plugin.drain_scene_worker_once());

    // Next RT block adopts updated audio_state with ZERO outbound SysEx
    let mut io2 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io2);
    assert!(
        io2.emitted.is_empty(),
        "hardware ingestion must not emit Parameter Change/Bulk Dump"
    );
    assert_eq!(plugin.audio_state.vals[2], 111);

    // Editor mirrors ingested state cleanly
    assert!(editor.sync_from_hw_ingest());
    assert_eq!(editor.persisted.device_state.vals[2], 111);

    // Host Track In fallback: recognized CC (74) is consumed & ingested with ZERO echo,
    // while unrecognized CC (1 = Mod Wheel) passes through to hardware.
    // Also test Macro zero-echo guard: P(0) is Macro 1's target, so syncing P(0) must NOT
    // trigger Macro 1 echo on subsequent process_rt_step().
    plugin
        .persist_sync
        .hw_sync_enabled
        .store(true, Ordering::Release);
    plugin
        .persist_sync
        .hw_sync_use_host_track_in
        .store(true, Ordering::Release);
    let mut io3 = TestEventIo::new(vec![
        NoteEvent::MidiCC {
            timing: 1,
            channel: 0,
            cc: 74,
            value: 90.0 / 127.0,
        },
        NoteEvent::MidiCC {
            timing: 2,
            channel: 0,
            cc: 1,
            value: 0.5,
        },
    ]);
    plugin.process_rt_step(256, &mut io3);
    assert_eq!(
        io3.emitted.len(),
        1,
        "only unrecognized CC 1 should pass through"
    );
    assert!(matches!(io3.emitted[0], NoteEvent::MidiCC { cc: 1, .. }));

    assert!(plugin.drain_scene_worker_once());
    let mut io4 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io4);
    assert!(
        io4.emitted.is_empty(),
        "zero-echo Macro guard must not echo P(0) back out"
    );
    assert_eq!(plugin.audio_state.vals[0], 90);

    // Program Change triggers debounced Dump Request after 150 ms
    let mut io5 = TestEventIo::new(vec![NoteEvent::MidiProgramChange {
        timing: 0,
        channel: 0,
        program: 5,
    }]);
    plugin.process_rt_step(256, &mut io5);
    assert!(
        io5.emitted.is_empty(),
        "recognized PC must be consumed in Host Track In mode"
    );
    assert!(plugin.drain_scene_worker_once());
    std::thread::sleep(Duration::from_millis(160));
    assert!(plugin.drain_scene_worker_once());
    let mut io6 = TestEventIo::new(Vec::new());
    plugin.process_rt_step(256, &mut io6);
    assert_eq!(
        io6.emitted.len(),
        1,
        "debounced Dump Request must be emitted"
    );
    assert!(matches!(io6.emitted[0], NoteEvent::MidiSysEx { .. }));
}

#[test]
fn rt_process_sync_modulator_emits_beat_locked_ccs_with_monotonic_timing() {
    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;
    let mut editor = plugin.initial_editor.take().unwrap();

    let mut cfg = ModLaneConfig::default_for_lane(0);
    cfg.enabled = true;
    cfg.channel = 2;
    cfg.cc = 74;
    cfg.depth = 1.0;
    cfg.offset = 0.5;
    cfg.mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::SawUp);
    cfg.sync_rate = midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Quarter);

    let mut lanes = [ModLaneConfig::default_for_lane(0); NUM_MOD_LANES];
    lanes[0] = cfg;
    editor
        .to_audio_tx
        .push(UiToAudio::SyncModulators(lanes))
        .unwrap();

    let mut io1 = TestEventIo::new(vec![NoteEvent::NoteOn {
        timing: 3,
        voice_id: VoiceID::Wildcard,
        channel: Channel::Number(0),
        key: Key::Number(60),
        velocity: 0.75,
    }]);
    let status = plugin.process_rt_step_with_transport(
        2400,
        TransportInfo {
            bpm: 120.0,
            playing: true,
            pos_beats: Some(0.5),
        },
        &mut io1,
    );
    assert_eq!(status, ProcessStatus::KeepAlive);
    assert_eq!(io1.emitted.len(), 2);
    assert!(io1.emitted[0].timing() <= io1.emitted[1].timing());
    assert!(matches!(
        io1.emitted[1],
        NoteEvent::MidiCC {
            channel: 2,
            cc: 74,
            value,
            ..
        } if (value - (64.0 / 127.0)).abs() < 0.02
    ));
}

#[test]
fn rt_stress_10000_callbacks_zero_dropped_note_offs_and_bounded_wire_util() {
    use std::collections::BTreeMap;

    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;
    assert!(plugin.audio_queue.is_fixed_capacity());

    let mut editor = plugin.initial_editor.take().unwrap();

    let mut lanes = [ModLaneConfig::default_for_lane(0); NUM_MOD_LANES];
    lanes[0].enabled = true;
    lanes[0].channel = 0;
    lanes[0].cc = 74;
    lanes[0].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::Sine);
    lanes[0].sync_rate = midi_host_core::ModRate::FreeHz(3.5);
    lanes[0].max_tx_hz = 45.0;

    lanes[1].enabled = true;
    lanes[1].channel = 1;
    lanes[1].cc = 16;
    lanes[1].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::Triangle);
    lanes[1].sync_rate = midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Eighth);
    lanes[1].max_tx_hz = 45.0;

    lanes[2].enabled = true;
    lanes[2].channel = 2;
    lanes[2].cc = 17;
    lanes[2].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::SawUp);
    lanes[2].sync_rate =
        midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Sixteenth);
    lanes[2].max_tx_hz = 45.0;

    lanes[3].enabled = true;
    lanes[3].channel = 3;
    lanes[3].cc = 71;
    lanes[3].mode = ModLaneConfig::default_step_seq();
    lanes[3].sync_rate =
        midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Sixteenth);
    lanes[3].max_tx_hz = 45.0;

    editor
        .to_audio_tx
        .push(UiToAudio::SyncModulators(lanes))
        .unwrap();

    const BLOCK_SAMPLES: u32 = 128;
    const BPM: f64 = 132.0;

    let mut active_notes: BTreeMap<(u8, u8), i32> = BTreeMap::new();
    let mut total_note_on: usize = 0;
    let mut total_note_off: usize = 0;
    let mut total_mod_cc: usize = 0;
    let mut total_sysex: usize = 0;
    let mut max_wire_util: f32 = 0.0;
    let mut tail_max_util: f32 = 0.0;

    for block in 0..10_000u32 {
        // Drain GUI notifications regularly so ring buffers remain open
        if block % 32 == 0 {
            let _ = editor.drain_audio_notifications();
        }

        // Every 250 blocks (< 9500), inject a 12-packet SysEx burst (11-byte DT1 packets)
        if block % 250 == 0 && block < 9_500 {
            for slot in 0u8..12u8 {
                let v = ((block / 250 + u32::from(slot)) % 128) as u8;
                let pkt = OutboundPacket::sysex(
                    0,
                    &[
                        0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, slot, v, 0x00, 0xF7,
                    ],
                    None,
                );
                editor
                    .to_audio_tx
                    .push(UiToAudio::Outbound {
                        packet: pkt,
                        ordered: false,
                        min_post_cooldown_ms: 0,
                    })
                    .unwrap();
            }
        }

        // Every 500 blocks (< 9200), trigger an Audition triad on ch 4
        if block % 500 == 125 && block < 9_200 {
            editor
                .to_audio_tx
                .push(UiToAudio::Audition(AuditionTrigger::for_mode(
                    0,
                    4,
                    midi_host_core::AuditionMode::Triad,
                )))
                .unwrap();
        }

        // Inject chord Note Ons and Note Offs
        let mut incoming = Vec::new();
        if block % 50 == 0 && block < 9_800 {
            let ch = ((block / 50) % 4) as u8;
            for (idx, key) in [60u8, 64, 67, 71].into_iter().enumerate() {
                incoming.push(NoteEvent::NoteOn {
                    timing: (idx as u32) * 8,
                    voice_id: VoiceID::Wildcard,
                    channel: Channel::Number(ch),
                    key: Key::Number(key),
                    velocity: 0.85,
                });
            }
        }
        if block >= 20 && (block - 20) % 50 == 0 && (block - 20) < 9_800 {
            let ch = (((block - 20) / 50) % 4) as u8;
            for (idx, key) in [60u8, 64, 67, 71].into_iter().enumerate() {
                incoming.push(NoteEvent::NoteOff {
                    timing: (idx as u32) * 8 + 4,
                    voice_id: VoiceID::Wildcard,
                    channel: Channel::Number(ch),
                    key: Key::Number(key),
                    velocity: 0.0,
                });
            }
        }

        let pos_beats = (f64::from(block) * f64::from(BLOCK_SAMPLES) / 48_000.0) * (BPM / 60.0);
        let mut io = TestEventIo::new(incoming);
        plugin.process_rt_step_with_transport(
            BLOCK_SAMPLES,
            TransportInfo {
                bpm: BPM,
                playing: true,
                pos_beats: Some(pos_beats),
            },
            &mut io,
        );

        // Strictly monotonic timestamps within [0, BLOCK_SAMPLES)
        let mut prev_t = 0u32;
        for ev in &io.emitted {
            let t = ev.timing();
            assert!(t < BLOCK_SAMPLES, "timing {t} >= {BLOCK_SAMPLES}");
            assert!(t >= prev_t, "non-monotonic timing {t} < {prev_t}");
            prev_t = t;

            match *ev {
                NoteEvent::NoteOn {
                    channel: Channel::Number(ch),
                    key: Key::Number(k),
                    velocity,
                    ..
                } => {
                    if velocity > 0.0 {
                        total_note_on += 1;
                        *active_notes.entry((ch, k)).or_insert(0) += 1;
                    } else {
                        total_note_off += 1;
                        *active_notes.entry((ch, k)).or_insert(0) -= 1;
                    }
                }
                NoteEvent::NoteOff {
                    channel: Channel::Number(ch),
                    key: Key::Number(k),
                    ..
                } => {
                    total_note_off += 1;
                    *active_notes.entry((ch, k)).or_insert(0) -= 1;
                }
                NoteEvent::MidiCC {
                    cc: 74 | 16 | 17 | 71,
                    ..
                } => {
                    total_mod_cc += 1;
                }
                NoteEvent::MidiSysEx { .. } => {
                    total_sysex += 1;
                }
                _ => {}
            }
        }

        let util = plugin.audio_telemetry.utilization();
        if util > max_wire_util {
            max_wire_util = util;
        }
        if block >= 9_900 && util > tail_max_util {
            tail_max_util = util;
        }
    }

    assert!(
        total_note_on > 700,
        "expected >= 700 note ons, got {total_note_on}"
    );
    assert_eq!(
        total_note_off, total_note_on,
        "zero Note Offs may be dropped ({total_note_off} vs {total_note_on})"
    );
    assert!(
        active_notes.values().all(|&cnt| cnt == 0),
        "stuck notes remaining: {active_notes:?}"
    );
    assert_eq!(plugin.audio_voices.total_held_voices, 0);
    assert_eq!(plugin.audio_queue.dropped_count(), 0);
    assert!(
        total_mod_cc > 500,
        "expected active 4-lane modulator CCs, got {total_mod_cc}"
    );
    assert!(
        total_sysex > 300,
        "expected SysEx bursts drained, got {total_sysex}"
    );
    assert!(
        max_wire_util < 1.25,
        "wire utilization exceeded safe bound: {max_wire_util}"
    );
    assert!(
        tail_max_util <= 0.85,
        "tail wire utilization stayed too high: {tail_max_util}"
    );
}

#[test]
fn rt_stress_32_part_sync_modulators_launchkey_sweeps_and_chords() {
    use std::collections::BTreeMap;

    let mut plugin = MidiHostClap::<TestDevice, DummyUi>::default();
    plugin.sample_rate_hz = 48_000.0;
    assert!(plugin.audio_queue.is_fixed_capacity());

    let mut editor = plugin.initial_editor.take().unwrap();

    // Seed initial state and enable Launchkey Context Bank (CC 21..=24 -> P(0)..P(3))
    editor
        .to_audio_tx
        .push(UiToAudio::SyncState(Box::new(TestState {
            vals: [64, 64, 64, 64],
        })))
        .unwrap();
    editor
        .to_audio_tx
        .push(UiToAudio::SetContextBankEnabled(true))
        .unwrap();

    // Add explicit MIDI Learn binding on Ch 1 CC 74 -> P(0) (precedence over Context Bank)
    let mut table = MidiMappingTable::default();
    table.bind(MidiBindingKey::channel_cc(0, 74), TestParam::P(0));
    editor
        .to_audio_tx
        .push(UiToAudio::SyncLearnTable(Box::new(table)))
        .unwrap();

    // Configure all 4 software modulator lanes
    let mut lanes = [ModLaneConfig::default_for_lane(0); NUM_MOD_LANES];
    lanes[0].enabled = true;
    lanes[0].channel = 0;
    lanes[0].cc = 74;
    lanes[0].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::Sine);
    lanes[0].sync_rate = midi_host_core::ModRate::FreeHz(2.5);
    lanes[0].max_tx_hz = 40.0;

    lanes[1].enabled = true;
    lanes[1].channel = 1;
    lanes[1].cc = 16;
    lanes[1].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::Triangle);
    lanes[1].sync_rate = midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Eighth);
    lanes[1].max_tx_hz = 40.0;

    lanes[2].enabled = true;
    lanes[2].channel = 2;
    lanes[2].cc = 17;
    lanes[2].mode = midi_host_core::ModMode::Lfo(midi_host_core::LfoWave::SawDown);
    lanes[2].sync_rate = midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Quarter);
    lanes[2].max_tx_hz = 40.0;

    lanes[3].enabled = true;
    lanes[3].channel = 3;
    lanes[3].cc = 71;
    lanes[3].mode = ModLaneConfig::default_step_seq();
    lanes[3].sync_rate =
        midi_host_core::ModRate::Synced(midi_host_core::NoteSubdivision::Sixteenth);
    lanes[3].max_tx_hz = 40.0;

    editor
        .to_audio_tx
        .push(UiToAudio::SyncModulators(lanes))
        .unwrap();

    const BLOCK_SAMPLES: u32 = 128;
    const BPM: f64 = 128.0;

    let mut active_notes: BTreeMap<(u8, u8), i32> = BTreeMap::new();
    let mut total_note_on = 0usize;
    let mut total_note_off = 0usize;
    let mut total_mod_cc = 0usize;
    let mut total_sysex = 0usize;
    let mut max_wire_util: f32 = 0.0;

    for block in 0..10_000u32 {
        if block % 32 == 0 {
            let _ = editor.drain_audio_notifications();
        }

        // Every 600 blocks (< 9000), enqueue a full 32-part sync burst (16 Port A + 16 Port B DT1 packets)
        if block % 600 == 0 && block < 9_000 {
            for part_idx in 0u8..32u8 {
                let port = u8::from(part_idx >= 16);
                let msb = if port == 0 { 0x40 } else { 0x50 };
                let mid = 0x10 | (part_idx & 0x0F);
                let val = ((block / 600 + u32::from(part_idx)) % 128) as u8;
                let pkt = OutboundPacket::sysex(
                    port,
                    &[
                        0xF0, 0x41, 0x10, 0x42, 0x12, msb, mid, 0x19, val, 0x00, 0xF7,
                    ],
                    Some([port, msb, mid, 0x19]),
                );
                editor
                    .to_audio_tx
                    .push(UiToAudio::Outbound {
                        packet: pkt,
                        ordered: false,
                        min_post_cooldown_ms: 0,
                    })
                    .unwrap();
            }
        }

        let mut incoming = Vec::new();

        // Live Launchkey CC 21..=28 sweep (crossing center 64 to satisfy soft takeover, then sweeping 0..=127)
        if block % 40 == 5 && block < 9_500 {
            let step = ((block / 40) % 128) as u8;
            let cc = 21 + (((block / 40) % 4) as u8);
            incoming.push(NoteEvent::MidiCC {
                timing: 2,
                channel: 0,
                cc,
                value: f32::from(step) / 127.0,
            });
            // Also inject learned CC 74 on Ch 0 (must be consumed cleanly, emitting param SysEx)
            incoming.push(NoteEvent::MidiCC {
                timing: 6,
                channel: 0,
                cc: 74,
                value: f32::from((step + 32) & 0x7F) / 127.0,
            });
        }

        // Dense chord Note On / Note Off pairs across channels 0..=3
        if block % 25 == 0 && block < 9_800 {
            let ch = ((block / 25) % 4) as u8;
            for (idx, key) in [48u8, 60, 64, 67, 72].into_iter().enumerate() {
                incoming.push(NoteEvent::NoteOn {
                    timing: 10 + (idx as u32) * 6,
                    voice_id: VoiceID::Wildcard,
                    channel: Channel::Number(ch),
                    key: Key::Number(key),
                    velocity: 0.8,
                });
            }
        }
        if block >= 12 && (block - 12) % 25 == 0 && (block - 12) < 9_800 {
            let ch = (((block - 12) / 25) % 4) as u8;
            for (idx, key) in [48u8, 60, 64, 67, 72].into_iter().enumerate() {
                incoming.push(NoteEvent::NoteOff {
                    timing: 10 + (idx as u32) * 6,
                    voice_id: VoiceID::Wildcard,
                    channel: Channel::Number(ch),
                    key: Key::Number(key),
                    velocity: 0.0,
                });
            }
        }

        let pos_beats = (f64::from(block) * f64::from(BLOCK_SAMPLES) / 48_000.0) * (BPM / 60.0);
        let mut io = TestEventIo::new(incoming);
        plugin.process_rt_step_with_transport(
            BLOCK_SAMPLES,
            TransportInfo {
                bpm: BPM,
                playing: true,
                pos_beats: Some(pos_beats),
            },
            &mut io,
        );

        let mut prev_t = 0u32;
        for ev in &io.emitted {
            let t = ev.timing();
            assert!(t < BLOCK_SAMPLES, "timing {t} >= {BLOCK_SAMPLES}");
            assert!(t >= prev_t, "non-monotonic timing {t} < {prev_t}");
            prev_t = t;

            match *ev {
                NoteEvent::NoteOn {
                    channel: Channel::Number(ch),
                    key: Key::Number(k),
                    velocity,
                    ..
                } => {
                    if velocity > 0.0 {
                        total_note_on += 1;
                        *active_notes.entry((ch, k)).or_insert(0) += 1;
                    } else {
                        total_note_off += 1;
                        *active_notes.entry((ch, k)).or_insert(0) -= 1;
                    }
                }
                NoteEvent::NoteOff {
                    channel: Channel::Number(ch),
                    key: Key::Number(k),
                    ..
                } => {
                    total_note_off += 1;
                    *active_notes.entry((ch, k)).or_insert(0) -= 1;
                }
                NoteEvent::MidiCC {
                    cc: 74 | 16 | 17 | 71,
                    ..
                } => {
                    total_mod_cc += 1;
                }
                NoteEvent::MidiSysEx { .. } => {
                    total_sysex += 1;
                }
                _ => {}
            }
        }

        max_wire_util = max_wire_util.max(plugin.audio_telemetry.utilization());
    }

    assert!(
        total_note_on > 1_800,
        "expected >= 1800 note ons, got {total_note_on}"
    );
    assert_eq!(total_note_off, total_note_on, "Note Offs dropped");
    assert!(
        active_notes.values().all(|&c| c == 0),
        "stuck voices: {active_notes:?}"
    );
    assert_eq!(plugin.audio_voices.total_held_voices, 0);
    assert_eq!(plugin.audio_queue.dropped_count(), 0);
    assert!(
        total_mod_cc > 400,
        "expected modulator CCs, got {total_mod_cc}"
    );
    assert!(
        total_sysex > 400,
        "expected 32-part + learned SysEx output, got {total_sysex}"
    );
    assert!(
        max_wire_util < 1.25,
        "wire utilization exceeded bound: {max_wire_util}"
    );
}

#[derive(Default)]
struct EditorTestUi {
    frame: u8,
}

impl SynthUi<TestDevice> for EditorTestUi {
    fn active_tab_id(&self) -> u8 {
        0
    }

    fn ui(
        &mut self,
        _ui: &mut egui::Ui,
        _device: &TestDevice,
        ctx: &mut HostUiContext<'_, TestDevice>,
    ) {
        self.frame = self.frame.saturating_add(1);
        if self.frame == 1 {
            ctx.push_cmd(TestCmd::Set(0, 55));
        } else if self.frame == 2 {
            assert!(ctx
                .last_note_event
                .is_some_and(|n| n.gate_open && n.note == 64));
            ctx.push_cmd_forced_undo(TestCmd::Set(1, 99));
        }
    }
}

#[test]
fn editor_render_ui_tracks_live_note_telemetry_and_forced_undo() {
    let mut plugin = MidiHostClap::<TestDevice, EditorTestUi>::default();
    plugin.audio_voices.observe_midi(&[0x90, 64, 110]);
    let snap = plugin.audio_telemetry.snapshot(0, &plugin.audio_voices);
    plugin.persist_sync.publish_telemetry(&snap);

    let mut editor = plugin
        .initial_editor
        .take()
        .expect("initial_editor must exist");
    let egui_ctx = egui::Context::default();
    let vp = egui::Vec2::new(1100.0, 720.0);

    for step in 0..2 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vp)),
            time: Some(step as f64 * 0.05),
            ..Default::default()
        };
        let mut out = egui_ctx.run_ui(input, |ui| {
            editor.render_ui(ui);
        });
        out.textures_delta.clear();
    }

    assert_eq!(editor.persisted.device_state.vals[0], 55);
    assert_eq!(editor.persisted.device_state.vals[1], 99);
    assert!(editor.session.history.can_undo());
    // Forced undo checkpoint preserves frame 1 intermediate state before Undo
    let (_old, prev) = editor
        .session
        .history
        .undo(&editor.persisted.device_state)
        .unwrap();
    assert_eq!(prev.vals[0], 55);
    assert_eq!(prev.vals[1], 0);
}
