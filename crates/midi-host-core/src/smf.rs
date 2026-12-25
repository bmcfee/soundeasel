//! Paced Standard MIDI File (`.mid`) setup-bar exporter using `midly`.

use midly::num::{u14, u15, u24, u28, u4, u7};
use midly::{
    Format, Header, MetaMessage, MidiMessage, PitchBend, Smf, Timing, TrackEvent, TrackEventKind,
};

use crate::{OutboundPacket, OutboundQueue, SynthDevice};

/// Default tempo (BPM) used for paced setup-bar `.mid` export.
pub const DEFAULT_SMF_BPM: f64 = 120.0;

/// Default ticks-per-quarter-note (PPQN) resolution used for paced setup-bar `.mid` export.
pub const DEFAULT_SMF_PPQN: u16 = 480;

/// Computes `ceil(delay_us * ppqn / us_per_quarter)` in exact integer arithmetic,
/// clamped to SMF's 28-bit VLQ delta range.
#[inline]
fn delay_us_to_delta_ticks(delay_us: u64, ppqn: u16, us_per_quarter: u32) -> u32 {
    if delay_us == 0 {
        return 0;
    }
    let ticks = (u128::from(delay_us) * u128::from(ppqn)).div_ceil(u128::from(us_per_quarter));
    ticks.min(0x0FFF_FFFF) as u32
}

/// Decodes a raw channel MIDI packet slice into a `midly::TrackEventKind::Midi`.
fn decode_channel_midi(raw: &[u8]) -> Option<TrackEventKind<'static>> {
    let status = *raw.first()?;
    if !(0x80..0xF0).contains(&status) {
        return None;
    }
    let channel = u4::new(status & 0x0F);
    let message = match status & 0xF0 {
        0x80 if raw.len() >= 3 => MidiMessage::NoteOff {
            key: u7::new(raw[1] & 0x7F),
            vel: u7::new(raw[2] & 0x7F),
        },
        0x90 if raw.len() >= 3 => MidiMessage::NoteOn {
            key: u7::new(raw[1] & 0x7F),
            vel: u7::new(raw[2] & 0x7F),
        },
        0xA0 if raw.len() >= 3 => MidiMessage::Aftertouch {
            key: u7::new(raw[1] & 0x7F),
            vel: u7::new(raw[2] & 0x7F),
        },
        0xB0 if raw.len() >= 3 => MidiMessage::Controller {
            controller: u7::new(raw[1] & 0x7F),
            value: u7::new(raw[2] & 0x7F),
        },
        0xC0 if raw.len() >= 2 => MidiMessage::ProgramChange {
            program: u7::new(raw[1] & 0x7F),
        },
        0xD0 if raw.len() >= 2 => MidiMessage::ChannelAftertouch {
            vel: u7::new(raw[1] & 0x7F),
        },
        0xE0 if raw.len() >= 3 => {
            let lsb = u16::from(raw[1] & 0x7F);
            let msb = u16::from(raw[2] & 0x7F);
            MidiMessage::PitchBend {
                bend: PitchBend(u14::new(lsb | (msb << 7))),
            }
        }
        _ => return None,
    };
    Some(TrackEventKind::Midi { channel, message })
}

/// Serializes a sequence of [`OutboundPacket`]s into a Format 0 (single-track)
/// Standard MIDI File (`.mid`) with exact delta-tick pacing between SysEx messages.
///
/// - Emits `MetaMessage::Tempo` at tick 0 for `bpm`.
/// - Strips ONLY the leading `0xF0` from SysEx packets (preserving the trailing `0xF7`)
///   so `midly` writes compliant `F0 <len> ... F7` SMF SysEx events with zero double-`0xF0`.
/// - Spaces each subsequent event by `ceil(delay_us * ppqn / us_per_quarter)` ticks,
///   where `delay_us` comes from the previous packet's `post_delay_us` (falling back to
///   `default_sysex_cooldown_ms * 1000` for SysEx or `0` for channel MIDI).
/// - Appends `MetaMessage::EndOfTrack` after a trailing cooldown gap so the exported
///   setup clip finishes cleanly after the final SysEx settles.
pub fn export_paced_smf(
    packets: &[OutboundPacket],
    bpm: f64,
    ppqn: u16,
    default_sysex_cooldown_ms: u32,
) -> Vec<u8> {
    let safe_bpm = if bpm.is_finite() && bpm > 0.0 {
        bpm.clamp(1.0, 999.0)
    } else {
        DEFAULT_SMF_BPM
    };
    let safe_ppqn = ppqn.clamp(1, 0x7FFF);
    let us_per_quarter = ((60_000_000.0 / safe_bpm).round() as u32).clamp(1, 0x00FF_FFFF);
    let default_sysex_us = u64::from(default_sysex_cooldown_ms) * 1_000;

    let mut track: Vec<TrackEvent<'_>> = Vec::with_capacity(packets.len() + 2);
    track.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(us_per_quarter))),
    });

    let mut pending_delay_us: u64 = 0;
    let mut emitted_any = false;

    for pkt in packets {
        let raw = pkt.as_slice();
        if raw.is_empty() {
            continue;
        }

        let (kind, next_delay_us) = if pkt.is_sysex || raw[0] == 0xF0 {
            if raw.len() < 2 || raw[0] != 0xF0 || raw.last() != Some(&0xF7) {
                continue;
            }
            // Strip ONLY the leading 0xF0 byte; midly expects the trailing 0xF7 in the slice.
            let payload = &raw[1..];
            let post_us = if pkt.post_delay_us > 0 {
                u64::from(pkt.post_delay_us)
            } else {
                default_sysex_us
            };
            (TrackEventKind::SysEx(payload), post_us)
        } else {
            let Some(kind) = decode_channel_midi(raw) else {
                continue;
            };
            let post_us = u64::from(pkt.post_delay_us);
            (kind, post_us)
        };

        let delta = delay_us_to_delta_ticks(pending_delay_us, safe_ppqn, us_per_quarter);
        track.push(TrackEvent {
            delta: u28::new(delta),
            kind,
        });
        pending_delay_us = next_delay_us;
        emitted_any = true;
    }

    let trailing_delay_us = if emitted_any {
        pending_delay_us.max(default_sysex_us)
    } else {
        0
    };
    let eot_delta = delay_us_to_delta_ticks(trailing_delay_us, safe_ppqn, us_per_quarter);
    track.push(TrackEvent {
        delta: u28::new(eot_delta),
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    });

    let smf = Smf {
        header: Header {
            format: Format::SingleTrack,
            timing: Timing::Metrical(u15::new(safe_ppqn)),
        },
        tracks: vec![track],
    };

    let mut out = Vec::new();
    if smf.write_std(&mut out).is_err() {
        return Vec::new();
    }
    out
}

/// Drains `device.reset_messages()` (optional) and `device.sync_hardware()` in
/// barrier-safe transmission order and encodes a paced Format 0 `.mid` setup bar.
pub fn export_device_setup_smf<D: SynthDevice>(
    device: &D,
    state: &D::State,
    include_reset: bool,
    bpm: f64,
    ppqn: u16,
    sysex_cooldown_ms: u32,
) -> Vec<u8> {
    let mut queue = OutboundQueue::new(sysex_cooldown_ms);
    if include_reset {
        device.reset_messages(state, &mut queue);
    }
    device.sync_hardware(state, &mut queue);
    let packets = queue.drain_all_ordered();
    export_paced_smf(&packets, bpm, ppqn, sysex_cooldown_ms)
}

/// Errors returned by [`import_smf_setup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmfImportError {
    /// The input bytes could not be parsed as a valid Standard MIDI File.
    InvalidSmf(String),
    /// The parsed MIDI file contained no tracks or MIDI/SysEx setup events.
    NoEvents,
}

impl std::fmt::Display for SmfImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSmf(msg) => write!(f, "Invalid Standard MIDI File: {msg}"),
            Self::NoEvents => f.write_str("SMF contains no MIDI or SysEx events"),
        }
    }
}

impl std::error::Error for SmfImportError {}

/// Summary of events ingested by [`import_smf_setup`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SmfImportReport {
    /// Total MIDI + SysEx events processed prior to stop point.
    pub events_processed: usize,
    /// Number of SysEx messages that mutated device state.
    pub sysex_applied: usize,
    /// Number of channel MIDI messages (CC/PC/etc.) that mutated device state.
    pub channel_events_applied: usize,
    /// Absolute MIDI tick where setup ingestion stopped (first Note On tick or last processed tick).
    pub stopped_at_tick: u32,
}

/// Extracts and applies setup SysEx (`F0..F7`) and channel MIDI configuration events
/// from raw Standard MIDI File (`.mid`) bytes onto `state` via [`SynthDevice::ingest_hardware_midi`].
///
/// Merges all SMF tracks stably by `(abs_tick, track_index, event_index)`. When
/// `stop_at_first_note_on` is `true`, iteration halts cleanly immediately before the first
/// `NoteOn` with `vel > 0` so only song-header setup bars/initialization are imported.
pub fn import_smf_setup<D: SynthDevice>(
    smf_bytes: &[u8],
    device: &D,
    state: &mut D::State,
    stop_at_first_note_on: bool,
) -> Result<SmfImportReport, SmfImportError> {
    let smf = Smf::parse(smf_bytes).map_err(|e| SmfImportError::InvalidSmf(e.to_string()))?;
    if smf.tracks.is_empty() {
        return Err(SmfImportError::NoEvents);
    }

    let mut merged: Vec<(u64, usize, usize, &TrackEventKind<'_>)> = Vec::new();
    for (track_idx, track) in smf.tracks.iter().enumerate() {
        let mut abs_tick: u64 = 0;
        for (event_idx, ev) in track.iter().enumerate() {
            abs_tick = abs_tick.saturating_add(u64::from(ev.delta.as_int()));
            merged.push((abs_tick, track_idx, event_idx, &ev.kind));
        }
    }
    if merged.is_empty() {
        return Err(SmfImportError::NoEvents);
    }

    merged.sort_by_key(|&(tick, track_idx, event_idx, _)| (tick, track_idx, event_idx));

    let port = device.output_port(state);
    let mut report = SmfImportReport::default();
    let mut sysex_buf: Vec<u8> = Vec::new();

    for (abs_tick, _, _, kind) in merged {
        match *kind {
            TrackEventKind::Midi { channel, message } => {
                if stop_at_first_note_on
                    && matches!(message, MidiMessage::NoteOn { vel, .. } if vel.as_int() > 0)
                {
                    report.stopped_at_tick = abs_tick.min(u64::from(u32::MAX)) as u32;
                    break;
                }
                let ch = channel.as_int() & 0x0F;
                let encoded: Option<[u8; 3]> = match message {
                    MidiMessage::Controller { controller, value } => {
                        Some([0xB0 | ch, controller.as_int() & 0x7F, value.as_int() & 0x7F])
                    }
                    MidiMessage::ProgramChange { program } => {
                        Some([0xC0 | ch, program.as_int() & 0x7F, 0])
                    }
                    MidiMessage::ChannelAftertouch { vel } => {
                        Some([0xD0 | ch, vel.as_int() & 0x7F, 0])
                    }
                    MidiMessage::PitchBend { bend } => {
                        let raw14 = bend.0.as_int();
                        Some([0xE0 | ch, (raw14 & 0x7F) as u8, ((raw14 >> 7) & 0x7F) as u8])
                    }
                    MidiMessage::Aftertouch { key, vel } => {
                        Some([0xA0 | ch, key.as_int() & 0x7F, vel.as_int() & 0x7F])
                    }
                    MidiMessage::NoteOff { .. } | MidiMessage::NoteOn { .. } => None,
                };
                if let Some(bytes) = encoded {
                    let slice = if matches!(
                        message,
                        MidiMessage::ProgramChange { .. } | MidiMessage::ChannelAftertouch { .. }
                    ) {
                        &bytes[..2]
                    } else {
                        &bytes[..3]
                    };
                    report.events_processed += 1;
                    report.stopped_at_tick = abs_tick.min(u64::from(u32::MAX)) as u32;
                    if device
                        .ingest_hardware_midi(state, port, slice)
                        .is_state_changed()
                    {
                        report.channel_events_applied += 1;
                    }
                }
            }
            TrackEventKind::SysEx(data) => {
                sysex_buf.clear();
                sysex_buf.reserve(data.len() + 2);
                if data.first().copied() != Some(0xF0) {
                    sysex_buf.push(0xF0);
                }
                sysex_buf.extend_from_slice(data);
                if sysex_buf.last().copied() != Some(0xF7) {
                    sysex_buf.push(0xF7);
                }
                report.events_processed += 1;
                report.stopped_at_tick = abs_tick.min(u64::from(u32::MAX)) as u32;
                if device
                    .ingest_hardware_midi(state, port, &sysex_buf)
                    .is_state_changed()
                {
                    report.sysex_applied += 1;
                }
            }
            TrackEventKind::Escape(_) | TrackEventKind::Meta(_) => {}
        }
    }

    device.sanitize_state(state);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_paced_smf_roundtrip_sysex_framing_and_delta_ticks() {
        // 120 BPM => 500_000 us/quarter; 480 PPQN:
        // - 50 ms (GS Reset) => ceil(50_000 * 480 / 500_000) = 48 ticks
        // - 0 ms (Channel CC/PC) => 0 ticks
        // - 30 ms (default SysEx cooldown) => ceil(30_000 * 480 / 500_000) = 29 ticks
        let gs_reset = OutboundPacket::sysex(
            0,
            &[
                0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x00, 0x7F, 0x00, 0x41, 0xF7,
            ],
            None,
        )
        .with_post_delay_ms(50);
        let cc_bank_msb = OutboundPacket::channel_3(0, 0xB0, 0x00, 0x08);
        let cc_bank_lsb = OutboundPacket::channel_3(0, 0xB0, 0x20, 0x03);
        let pc = OutboundPacket::channel_2(0, 0xC0, 0x04);
        let dt1 = OutboundPacket::sysex(
            0,
            &[
                0xF0, 0x41, 0x10, 0x42, 0x12, 0x40, 0x11, 0x19, 0x64, 0x16, 0xF7,
            ],
            Some([0, 0x40, 0x11, 0x19]),
        );

        let bytes = export_paced_smf(
            &[gs_reset, cc_bank_msb, cc_bank_lsb, pc, dt1],
            120.0,
            480,
            30,
        );

        // Parse back with midly::Smf::parse()
        let parsed = Smf::parse(&bytes).expect("exported SMF must parse cleanly");
        assert_eq!(parsed.header.format, Format::SingleTrack);
        assert_eq!(parsed.header.timing, Timing::Metrical(u15::new(480)));
        assert_eq!(parsed.tracks.len(), 1);

        let track = &parsed.tracks[0];
        // Tempo + 5 packets + EndOfTrack = 7 events
        assert_eq!(track.len(), 7);

        // Event 0: Tempo 500_000 us/quarter at delta 0
        assert_eq!(track[0].delta.as_int(), 0);
        assert_eq!(
            track[0].kind,
            TrackEventKind::Meta(MetaMessage::Tempo(u24::new(500_000)))
        );

        // Event 1: GS Reset at delta 0 (no leading 0xF0, ends with 0xF7)
        assert_eq!(track[1].delta.as_int(), 0);
        match track[1].kind {
            TrackEventKind::SysEx(data) => {
                assert_ne!(data[0], 0xF0, "SysEx must not have double-0xF0 prefix");
                assert_eq!(data[0], 0x41);
                assert_eq!(*data.last().unwrap(), 0xF7);
                assert_eq!(data, &gs_reset.as_slice()[1..]);
            }
            other => panic!("expected SysEx, got {other:?}"),
        }

        // Event 2: Bank MSB CC#0 at delta 48 ticks (50 ms post-delay after GS Reset)
        assert_eq!(track[2].delta.as_int(), 48);
        assert_eq!(
            track[2].kind,
            TrackEventKind::Midi {
                channel: u4::new(0),
                message: MidiMessage::Controller {
                    controller: u7::new(0),
                    value: u7::new(8),
                },
            }
        );

        // Event 3: Bank LSB CC#32 at delta 0
        assert_eq!(track[3].delta.as_int(), 0);
        assert_eq!(
            track[3].kind,
            TrackEventKind::Midi {
                channel: u4::new(0),
                message: MidiMessage::Controller {
                    controller: u7::new(32),
                    value: u7::new(3),
                },
            }
        );

        // Event 4: Program Change at delta 0
        assert_eq!(track[4].delta.as_int(), 0);
        assert_eq!(
            track[4].kind,
            TrackEventKind::Midi {
                channel: u4::new(0),
                message: MidiMessage::ProgramChange {
                    program: u7::new(4),
                },
            }
        );

        // Event 5: DT1 SysEx at delta 0 (immediately after channel PC)
        assert_eq!(track[5].delta.as_int(), 0);
        match track[5].kind {
            TrackEventKind::SysEx(data) => {
                assert_ne!(data[0], 0xF0, "SysEx must not have double-0xF0 prefix");
                assert_eq!(data[0], 0x41);
                assert_eq!(*data.last().unwrap(), 0xF7);
                assert_eq!(data, &dt1.as_slice()[1..]);
            }
            other => panic!("expected SysEx, got {other:?}"),
        }

        // Event 6: EndOfTrack after 30 ms cooldown gap => 29 ticks
        assert_eq!(track[6].delta.as_int(), 29);
        assert_eq!(track[6].kind, TrackEventKind::Meta(MetaMessage::EndOfTrack));

        // Verify raw wire bytes never contain double 0xF0 SysEx framing
        assert!(
            !bytes.windows(2).any(|w| w == [0xF0, 0xF0]),
            "raw SMF bytes must never contain double-0xF0"
        );
    }

    #[test]
    fn export_paced_smf_respects_custom_bpm_ppqn_and_cooldown() {
        // 90 BPM => us_per_quarter = 666_667; PPQN = 960; cooldown = 40 ms:
        // ceil(40_000 * 960 / 666_667) = ceil(57.59997...) = 58 ticks
        let s1 = OutboundPacket::sysex(0, &[0xF0, 0x41, 0x10, 0xF7], None);
        let s2 = OutboundPacket::sysex(0, &[0xF0, 0x41, 0x11, 0xF7], None);
        let bytes = export_paced_smf(&[s1, s2], 90.0, 960, 40);

        let parsed = Smf::parse(&bytes).unwrap();
        assert_eq!(parsed.header.timing, Timing::Metrical(u15::new(960)));
        let track = &parsed.tracks[0];
        assert_eq!(track.len(), 4);
        assert_eq!(
            track[0].kind,
            TrackEventKind::Meta(MetaMessage::Tempo(u24::new(666_667)))
        );
        assert_eq!(track[1].delta.as_int(), 0);
        assert_eq!(track[2].delta.as_int(), 58);
        assert_eq!(track[3].delta.as_int(), 58);
        assert_eq!(track[3].kind, TrackEventKind::Meta(MetaMessage::EndOfTrack));
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    struct TestImportState {
        log: Vec<Vec<u8>>,
        cc7: u8,
        prog: u8,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
    enum TestParam {
        Cc7,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum TestCmd {}

    struct RecordingDevice;

    impl SynthDevice for RecordingDevice {
        type State = TestImportState;
        type ParamId = TestParam;
        type EditCmd = TestCmd;

        fn name(&self) -> &'static str {
            "RecordingDevice"
        }
        fn clap_id(&self) -> &'static str {
            "com.soundeasel.test.recording"
        }
        fn vendor(&self) -> &'static str {
            "SoundEasel"
        }
        fn default_sysex_cooldown_ms(&self) -> u32 {
            20
        }
        fn ingest_hardware_midi(
            &self,
            state: &mut Self::State,
            _port: u8,
            raw_msg: &[u8],
        ) -> crate::IngestOutcome<Self::ParamId> {
            state.log.push(raw_msg.to_vec());
            match raw_msg {
                [0xB0, 7, v] => {
                    state.cc7 = *v;
                    crate::IngestOutcome::StateChanged {
                        touched_param: Some(TestParam::Cc7),
                        request_pull: false,
                    }
                }
                [0xC0, p] => {
                    state.prog = *p;
                    crate::IngestOutcome::StateChanged {
                        touched_param: None,
                        request_pull: false,
                    }
                }
                [0xF0, .., 0xF7] => crate::IngestOutcome::StateChanged {
                    touched_param: None,
                    request_pull: false,
                },
                _ => crate::IngestOutcome::Ignored,
            }
        }
        fn apply_edit(
            &self,
            _state: &mut Self::State,
            _cmd: Self::EditCmd,
            _out: &mut OutboundQueue,
        ) {
        }
        fn get_param_norm(&self, state: &Self::State, _id: &Self::ParamId) -> Option<f32> {
            Some(f32::from(state.cc7) / 127.0)
        }
        fn default_param_norm(&self, _id: &Self::ParamId) -> Option<f32> {
            Some(0.0)
        }
        fn set_param_norm(
            &self,
            state: &mut Self::State,
            _id: &Self::ParamId,
            norm: f32,
            _out: &mut OutboundQueue,
        ) {
            state.cc7 = (norm.clamp(0.0, 1.0) * 127.0).round() as u8;
        }
        fn context_bank(&self, _state: &Self::State, _tab_id: u8) -> [Option<Self::ParamId>; 8] {
            [None; 8]
        }
        fn reset_messages(&self, _state: &Self::State, _out: &mut OutboundQueue) {}
        fn sync_hardware(&self, _state: &Self::State, _out: &mut OutboundQueue) {}
        fn sync_diff(&self, _state: &Self::State, _out: &mut OutboundQueue) {}
        fn diff_states(&self, _from: &Self::State, _to: &Self::State, _out: &mut OutboundQueue) {}
        fn reset_state(&self, state: &mut Self::State) {
            *state = TestImportState::default();
        }
    }

    #[test]
    fn import_smf_setup_handles_invalid_sysex_framing_multitrack_and_note_on_cutoff() {
        let dev = RecordingDevice;
        let mut st = TestImportState::default();

        assert!(matches!(
            import_smf_setup(b"not-a-midi-file", &dev, &mut st, true),
            Err(SmfImportError::InvalidSmf(_))
        ));

        // Build Format 1 SMF with 2 tracks:
        // Track 0: tick 0 SysEx [0x41, 0x10, 0x42, 0x12, 0x00, 0xF7], tick 200 NoteOn vel=90, tick 240 CC7=11
        // Track 1: tick 100 ProgramChange(19), tick 100 CC7=99, tick 300 SysEx [0x41, 0x10, 0x01] (missing F7)
        let track0 = vec![
            TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::SysEx(&[0x41, 0x10, 0x42, 0x12, 0x00, 0xF7]),
            },
            TrackEvent {
                delta: u28::new(200),
                kind: TrackEventKind::Midi {
                    channel: u4::new(0),
                    message: MidiMessage::NoteOn {
                        key: u7::new(60),
                        vel: u7::new(90),
                    },
                },
            },
            TrackEvent {
                delta: u28::new(40),
                kind: TrackEventKind::Midi {
                    channel: u4::new(0),
                    message: MidiMessage::Controller {
                        controller: u7::new(7),
                        value: u7::new(11),
                    },
                },
            },
            TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
            },
        ];

        let track1 = vec![
            TrackEvent {
                delta: u28::new(100),
                kind: TrackEventKind::Midi {
                    channel: u4::new(0),
                    message: MidiMessage::ProgramChange {
                        program: u7::new(19),
                    },
                },
            },
            TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Midi {
                    channel: u4::new(0),
                    message: MidiMessage::Controller {
                        controller: u7::new(7),
                        value: u7::new(99),
                    },
                },
            },
            TrackEvent {
                delta: u28::new(200),
                kind: TrackEventKind::SysEx(&[0x41, 0x10, 0x01]),
            },
            TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
            },
        ];

        let smf = Smf {
            header: Header::new(Format::Parallel, Timing::Metrical(u15::new(480))),
            tracks: vec![track0, track1],
        };
        let mut raw_mid = Vec::new();
        smf.write_std(&mut raw_mid).unwrap();

        // stop_at_first_note_on = true: processes tick 0 SysEx + tick 100 PC & CC7, stops at tick 200 NoteOn
        let mut s_hdr = TestImportState::default();
        let rep_hdr = import_smf_setup(&raw_mid, &dev, &mut s_hdr, true).unwrap();
        assert_eq!(rep_hdr.events_processed, 3);
        assert_eq!(rep_hdr.sysex_applied, 1);
        assert_eq!(rep_hdr.channel_events_applied, 2);
        assert_eq!(rep_hdr.stopped_at_tick, 200);
        assert_eq!(s_hdr.prog, 19);
        assert_eq!(s_hdr.cc7, 99);
        assert_eq!(
            s_hdr.log,
            vec![
                vec![0xF0, 0x41, 0x10, 0x42, 0x12, 0x00, 0xF7],
                vec![0xC0, 19],
                vec![0xB0, 7, 99],
            ]
        );

        // stop_at_first_note_on = false: processes post-NoteOn CC7=11 and reconstructs missing trailing F7 on tick 300
        let mut s_full = TestImportState::default();
        let rep_full = import_smf_setup(&raw_mid, &dev, &mut s_full, false).unwrap();
        assert_eq!(rep_full.events_processed, 5);
        assert_eq!(rep_full.sysex_applied, 2);
        assert_eq!(rep_full.channel_events_applied, 3);
        assert_eq!(rep_full.stopped_at_tick, 300);
        assert_eq!(s_full.cc7, 11);
        assert_eq!(
            s_full.log.last().unwrap(),
            &vec![0xF0, 0x41, 0x10, 0x01, 0xF7]
        );
    }

    #[test]
    fn malformed_and_truncated_smf_inputs_return_err_never_panic() {
        let dev = RecordingDevice;
        let mut s = TestImportState::default();

        assert!(matches!(
            import_smf_setup(&[], &dev, &mut s, true),
            Err(SmfImportError::InvalidSmf(_))
        ));
        assert!(matches!(
            import_smf_setup(b"MThd\x00\x00\x00\x06\x00\x00\x00\x01", &dev, &mut s, true),
            Err(SmfImportError::InvalidSmf(_))
        ));

        // Valid 0-track SMF header
        let zero_track_smf = b"MThd\x00\x00\x00\x06\x00\x01\x00\x00\x01\xe0";
        assert!(matches!(
            import_smf_setup(zero_track_smf, &dev, &mut s, true),
            Err(SmfImportError::NoEvents)
        ));

        // 1-track SMF containing only Meta EndOfTrack (events ok, 0 applied)
        let mut meta_only = Vec::from(&b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x01\xe0"[..]);
        meta_only.extend_from_slice(b"MTrk\x00\x00\x00\x04\x00\xff\x2f\x00");
        let rep = import_smf_setup(&meta_only, &dev, &mut s, true).unwrap();
        assert_eq!(rep.events_processed, 0);

        // Deterministic PRNG byte fuzzing never panics
        let mut rng: u64 = 0x1234_5678_9ABC_DEF0;
        let mut buf = Vec::new();
        for case in 0..256u32 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let len = (rng as usize % 96) + 1;
            buf.clear();
            for i in 0..len {
                rng = rng
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(case as u64 + i as u64);
                buf.push((rng >> 24) as u8);
            }
            let _ = import_smf_setup(&buf, &dev, &mut s, case % 2 == 0);
        }
    }
}
