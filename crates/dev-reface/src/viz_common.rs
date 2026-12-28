//! Shared visualization math, colorblind-safe palette constants, and `egui::Painter`
//! primitives reused across the Yamaha Reface DX and Reface CS visual workspaces.
//!
//! Generic palette, axis, and painter utilities live in [`midi_host_ui::viz`] and are
//! re-exported here so `dev-reface` and `dev-sc88pro` stay completely decoupled.

pub use midi_host_ui::viz::*;

/// Default middle-A reference pitch (`A3 = 220 Hz`).
const REF_PITCH_DEFAULT_HZ: f32 = 220.0;

/// Selectable reference fundamental pitch `f0` for harmonic rulers & FM spectra.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefPitchPreset {
    C2,
    A2,
    C3,
    A3,
    C4,
    A4,
    LastNote,
}

impl RefPitchPreset {
    pub const ALL: [Self; 7] = [
        Self::C2,
        Self::A2,
        Self::C3,
        Self::A3,
        Self::C4,
        Self::A4,
        Self::LastNote,
    ];

    /// Resolves this preset to a MIDI note number (`0..=127`).
    pub fn midi_note(self, last_note: Option<u8>) -> u8 {
        match self {
            Self::C2 => 36,
            Self::A2 => 45,
            Self::C3 => 48,
            Self::A3 => 57,
            Self::C4 => 60,
            Self::A4 => 69,
            Self::LastNote => last_note.filter(|&n| n < 128).unwrap_or(57),
        }
    }

    /// Resolves this preset to a frequency in Hz (using `last_note` when `LastNote` is active).
    pub fn resolve_hz(self, last_note: Option<u8>) -> f32 {
        match self {
            Self::C2 => midi_note_to_hz(36),
            Self::A2 => 110.0,
            Self::C3 => midi_note_to_hz(48),
            Self::A3 => REF_PITCH_DEFAULT_HZ,
            Self::C4 => midi_note_to_hz(60),
            Self::A4 => 440.0,
            Self::LastNote => last_note
                .map(midi_note_to_hz)
                .unwrap_or(REF_PITCH_DEFAULT_HZ),
        }
    }

    /// Human-readable menu label for the preset selector.
    pub fn label(self, last_note: Option<u8>) -> String {
        match self {
            Self::C2 => "C2 (65 Hz)".to_string(),
            Self::A2 => "A2 (110 Hz)".to_string(),
            Self::C3 => "C3 (131 Hz)".to_string(),
            Self::A3 => "A3 (220 Hz)".to_string(),
            Self::C4 => "C4 (262 Hz)".to_string(),
            Self::A4 => "A4 (440 Hz)".to_string(),
            Self::LastNote => match last_note {
                Some(n) => format!(
                    "Last: {} ({:.0} Hz)",
                    format_midi_note(n),
                    midi_note_to_hz(n)
                ),
                None => "Last Note (A3 220 Hz)".to_string(),
            },
        }
    }
}

/// Pure-Rust Bessel function of the first kind `J_n(x)` supporting `n in 0..=16`
/// and `x in 0.0..=16.0` (and negative `x` via parity `J_n(-x) = (-1)^n J_n(x)`).
///
/// Uses an ascending power series in `f64` for `|x| <= 2.0` and Miller's backward
/// recurrence normalized via Neumann's identity `J_0(x) + 2 * sum_{k>=1} J_{2k}(x) = 1`
/// for larger `|x|`.
pub fn bessel_jn(n: usize, x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    if x == 0.0 {
        return if n == 0 { 1.0 } else { 0.0 };
    }
    let sign = if x < 0.0 && (n % 2 == 1) {
        -1.0_f64
    } else {
        1.0_f64
    };
    let ax = f64::from(x.abs());

    let val = if ax <= 2.0 {
        let half = 0.5 * ax;
        let mut fact = 1.0_f64;
        for i in 2..=n {
            fact *= i as f64;
        }
        let mut term = half.powi(n as i32) / fact;
        let mut sum = term;
        let q = half * half;
        for k in 1usize..=64usize {
            term = -term * q / ((k as f64) * ((n + k) as f64));
            sum += term;
            if term.abs() <= 1e-15 * sum.abs().max(1e-30) {
                break;
            }
        }
        sum
    } else {
        let mut m = (n.max(ax.ceil() as usize) + 32).max(40);
        if m % 2 == 1 {
            m += 1;
        }
        let mut j_next = 0.0_f64;
        let mut j_curr = 1e-30_f64;
        let mut j_target = 0.0_f64;
        let mut norm = 0.0_f64;

        for k in (1..=m).rev() {
            let j_prev = (2.0 * (k as f64) / ax) * j_curr - j_next;
            j_next = j_curr;
            j_curr = j_prev;

            if j_curr.abs() > 1e100 {
                j_curr *= 1e-100;
                j_next *= 1e-100;
                j_target *= 1e-100;
                norm *= 1e-100;
            }

            let idx = k - 1;
            if idx == n {
                j_target = j_curr;
            }
            if idx == 0 {
                norm += j_curr;
            } else if idx % 2 == 0 {
                norm += 2.0 * j_curr;
            }
        }
        if norm.abs() <= 1e-300 {
            0.0
        } else {
            j_target / norm
        }
    };

    (sign * val) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bessel_jn_matches_reference_values() {
        assert!((bessel_jn(0, 0.0) - 1.0).abs() < 1e-6);
        assert!(bessel_jn(1, 0.0).abs() < 1e-6);
        assert!((bessel_jn(0, 1.0) - 0.765_197_7).abs() < 1e-5);
        assert!((bessel_jn(1, 1.0) - 0.440_050_6).abs() < 1e-5);
        assert!((bessel_jn(2, 5.0) - 0.046_565_1).abs() < 1e-5);
        assert!((bessel_jn(1, -1.0) + 0.440_050_6).abs() < 1e-5);
        assert_eq!(bessel_jn(0, f32::NAN), 0.0);
        assert!(bessel_jn(2, -1.0) > 0.0);
        assert!(bessel_jn(3, 12.0).is_finite());
    }

    #[test]
    fn ref_pitch_presets_midi_note_hz_and_labels_cover_all_variants() {
        let expected_notes = [36u8, 45, 48, 57, 60, 69];
        for (&preset, &exp_note) in RefPitchPreset::ALL.iter().zip(expected_notes.iter()) {
            assert_eq!(preset.midi_note(None), exp_note);
            assert_eq!(preset.midi_note(Some(60)), exp_note);
            assert!(preset.resolve_hz(None) > 50.0);
            assert!(!preset.label(None).is_empty());
        }

        assert_eq!(RefPitchPreset::LastNote.midi_note(None), 57);
        assert_eq!(RefPitchPreset::LastNote.midi_note(Some(200)), 57);
        assert_eq!(RefPitchPreset::LastNote.midi_note(Some(64)), 64);
        assert!((RefPitchPreset::LastNote.resolve_hz(None) - 220.0).abs() < 1e-4);
        assert!((RefPitchPreset::LastNote.resolve_hz(Some(69)) - 440.0).abs() < 1e-2);
        assert!(RefPitchPreset::LastNote.label(None).contains("Last Note"));
        assert!(RefPitchPreset::LastNote
            .label(Some(69))
            .contains("Last: A4"));
    }
}
