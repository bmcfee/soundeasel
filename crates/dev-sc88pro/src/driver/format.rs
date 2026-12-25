//! Human-readable value display formatting for [`Sc88ProParamId`].

use crate::data::catalog;
use crate::sc88pro_viz::{global_delay_center_ms, global_delay_ratio_multiplier};
use crate::state::{DrumNoteField, PartModMatrix, Sc88ProState};
use crate::ui::midi_note_name;

use super::{Sc88Pro, Sc88ProParamId};

impl Sc88Pro {
    /// Formats a human-readable value string for `id` in `state`.
    pub fn format_param_value(&self, state: &Sc88ProState, id: &Sc88ProParamId) -> Option<String> {
        let raw = Self::get_param_raw(state, id)?;
        use Sc88ProParamId::*;
        let formatted = match *id {
            MasterTune => {
                let cents = f32::from(state.system.master_tune_tenths) / 10.0;
                format!("{cents:+.1} ct")
            }
            MasterVolume => format!("{raw}"),
            MasterKeyShift => format!("{:+} st", i32::from(raw) - 64),
            MasterPan => match raw {
                1..=63 => format!("L{}", 64 - raw),
                64 => "C".to_string(),
                _ => format!("R{}", raw - 64),
            },
            PartRxChannel(_) => {
                if raw < 16 {
                    format!("Ch {}", raw + 1)
                } else {
                    "OFF".to_string()
                }
            }
            PartLevel(_)
            | PartReverbSend(_)
            | PartChorusSend(_)
            | PartDelaySend(_)
            | PartPortamentoTime(_)
            | ReverbLevel
            | ReverbTime
            | ReverbDelayFeedback
            | ChorusLevel
            | ChorusFeedback
            | ChorusDelay
            | ChorusRate
            | ChorusDepth
            | ChorusSendToReverb
            | ChorusSendToDelay
            | DelayLevelCenter
            | DelayLevelLeft
            | DelayLevelRight
            | DelayLevel
            | DelaySendToReverb
            | EfxSendToReverb
            | EfxSendToChorus
            | EfxSendToDelay => format!("{raw}"),
            PartPan(_) => match raw {
                1..=63 => format!("L{}", 64 - raw),
                64 => "C".to_string(),
                65..=127 => format!("R{}", raw - 64),
                _ => "RND".to_string(),
            },
            PartRandomPan(_) => {
                if raw != 0 {
                    "RND".to_string()
                } else {
                    "Normal".to_string()
                }
            }
            PartKeyShift(_) => format!("{:+} st", i32::from(raw) - 64),
            PartMonoPoly(_) => {
                if raw != 0 {
                    "Poly".to_string()
                } else {
                    "Mono".to_string()
                }
            }
            PartPitchBendRange(_) => format!("{} st", i32::from(raw) - 64),
            PartFineTune(_) => {
                let cents = ((f32::from(raw) - 64.0) * (100.0 / 64.0)).round() as i32;
                format!("{cents:+} ct")
            }
            PartPitchOffsetFine(p) => {
                let hz = state
                    .parts
                    .get(usize::from(p))
                    .map_or(0.0, |part| f32::from(part.pitch_offset_fine_tenths) / 10.0);
                format!("{hz:+.1} Hz")
            }
            PartVelSenseDepth(_) | PartVelSenseOffset(_) => format!("{raw}"),
            PartKeyRangeLow(_) | PartKeyRangeHigh(_) => {
                format!("{} ({raw})", midi_note_name(raw))
            }
            PartToneMap0Number(_) => match raw {
                1 => "SC-55".to_string(),
                2 => "SC-88".to_string(),
                _ => "SC-88Pro".to_string(),
            },
            PartPortamentoOn(_)
            | PartEqEnabled(_)
            | PartEfxEnabled(_)
            | PartRxSwitch { .. }
            | EfxSendEqSwitch => {
                if raw != 0 {
                    "ON".to_string()
                } else {
                    "OFF".to_string()
                }
            }
            VoiceReserve(_) => format!("{raw} v"),
            PartVibratoRate(_) | PartVibratoDepth(_) | PartCutoff(_) | PartResonance(_)
            | PartAttack(_) | PartDecay(_) | PartRelease(_) | PartVibratoDelay(_)
            | DelayFeedback => format!("{:+}", i32::from(raw) - 64),
            PartRhythmMap(_) => match raw {
                0 => "OFF".to_string(),
                1 => "Map 1".to_string(),
                _ => "Map 2".to_string(),
            },
            PartOutputAssign(_) => match raw {
                0 => "OUT-1".to_string(),
                1 => "OUT-2".to_string(),
                2 => "OUT-2L".to_string(),
                _ => "OUT-2R".to_string(),
            },
            PartCc1Controller(_) | PartCc2Controller(_) => format!("CC#{raw:02}"),
            PartModDepth { source, dest, .. } => {
                PartModMatrix::format_cell_value(source, dest, raw)
            }
            PartScaleTuning { .. } => format!("{:+} ct", i32::from(raw) - 64),
            DrumNote { field, .. } => match field {
                DrumNoteField::PitchCoarse => {
                    const NAMES: [&str; 12] = [
                        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
                    ];
                    let oct = (i32::from(raw) / 12) - 1;
                    format!("{raw} ({}{oct})", NAMES[usize::from(raw % 12)])
                }
                DrumNoteField::AssignGroup => {
                    if raw == 0 {
                        "Off".to_string()
                    } else {
                        format!("EXC{raw}")
                    }
                }
                DrumNoteField::Pan => match raw {
                    0 => "RND".to_string(),
                    1..=63 => format!("L{}", 64 - raw),
                    64 => "C".to_string(),
                    65..=127 => format!("R{}", raw - 64),
                    _ => "R63".to_string(),
                },
                DrumNoteField::RxNoteOff => {
                    if raw != 0 {
                        "Gate".to_string()
                    } else {
                        "1-Shot".to_string()
                    }
                }
                DrumNoteField::RxNoteOn => {
                    if raw != 0 {
                        "ON".to_string()
                    } else {
                        "MUTE".to_string()
                    }
                }
                DrumNoteField::Level
                | DrumNoteField::ReverbSend
                | DrumNoteField::ChorusSend
                | DrumNoteField::DelaySend => format!("{raw}"),
            },
            ReverbMacro | ReverbCharacter => match raw {
                0 => "Room 1",
                1 => "Room 2",
                2 => "Room 3",
                3 => "Hall 1",
                4 => "Hall 2",
                5 => "Plate",
                6 => "Delay",
                _ => "Panning Delay",
            }
            .to_string(),
            ReverbPreLpf | ChorusPreLpf | DelayPreLpf => format!("{raw}"),
            ReverbPredelayTime => format!("{raw} ms"),
            ChorusMacro => match raw {
                0 => "Chorus 1",
                1 => "Chorus 2",
                2 => "Chorus 3",
                3 => "Chorus 4",
                4 => "Feedback Chorus",
                5 => "Flanger",
                6 => "Short Delay",
                _ => "Short Delay (FB)",
            }
            .to_string(),
            DelayMacro => match raw {
                0 => "Delay 1",
                1 => "Delay 2",
                2 => "Delay 3",
                3 => "Delay 4",
                4 => "Pan Delay 1",
                5 => "Pan Delay 2",
                6 => "Pan Delay 3",
                7 => "Pan Delay 4",
                8 => "Delay to Reverb",
                _ => "Pan Repeat",
            }
            .to_string(),
            DelayTimeCenter => format!("{:.1} ms", global_delay_center_ms(raw)),
            DelayTimeRatioLeft | DelayTimeRatioRight => {
                format!("{:.0}%", global_delay_ratio_multiplier(raw) * 100.0)
            }
            EqLowFreq => {
                if raw == 0 {
                    "200 Hz".to_string()
                } else {
                    "400 Hz".to_string()
                }
            }
            EqHighFreq => {
                if raw == 0 {
                    "3 kHz".to_string()
                } else {
                    "6 kHz".to_string()
                }
            }
            EqLowGain | EqHighGain => format!("{:+} dB", i32::from(raw) - 64),
            EfxParam(slot) => {
                if let Some(algo) =
                    catalog().find_efx_by_type(state.efx.type_msb, state.efx.type_lsb)
                {
                    if let Some(param) = algo.parameters.iter().find(|p| p.param_index == slot) {
                        return Some(crate::ui::format_efx_value(param, raw));
                    }
                }
                format!("{raw}")
            }
            EfxControlSource1 | EfxControlSource2 => match raw {
                0 => "Off".to_string(),
                1..=95 => format!("CC#{raw:02}"),
                96 => "CAf".to_string(),
                97 => "Bend".to_string(),
                _ => format!("{raw}"),
            },
            EfxControlDepth1 | EfxControlDepth2 => {
                let pct = (((f32::from(raw) - 64.0) / 64.0) * 100.0).round() as i32;
                format!("{pct:+}%")
            }
        };
        Some(formatted)
    }
}
