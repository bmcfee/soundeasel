//! BPM-to-millisecond musical subdivision helpers for tempo-synced delay times and modulators.

use serde::{Deserialize, Serialize};

/// Musical note subdivisions supported by delay-time quick-sync buttons and software modulators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NoteSubdivision {
    /// Four bars (`4/1` = 16.0 beats).
    Bar4,
    /// Two bars (`2/1` = 8.0 beats).
    Bar2,
    /// Whole note (`1/1` = 4.0 beats).
    Whole,
    /// Half note (`1/2` = 2.0 beats).
    Half,
    /// Quarter note (`1/4` = 1.0 beat).
    Quarter,
    /// Dotted eighth note (`1/8D` = 0.75 beat).
    DottedEighth,
    /// Eighth note (`1/8` = 0.5 beat).
    Eighth,
    /// Sixteenth note (`1/16` = 0.25 beat).
    Sixteenth,
    /// Sixteenth-note triplet (`1/16T` = 1/6 beat).
    SixteenthTriplet,
}

impl NoteSubdivision {
    /// Canonical toolbar/button display order for delay quick-sync buttons.
    pub const ALL: [Self; 5] = [
        Self::Quarter,
        Self::DottedEighth,
        Self::Eighth,
        Self::Sixteenth,
        Self::SixteenthTriplet,
    ];

    /// Extended subdivision list for software modulators (`4 Bars` down to `1/16T`).
    pub const ALL_MOD: [Self; 9] = [
        Self::Bar4,
        Self::Bar2,
        Self::Whole,
        Self::Half,
        Self::Quarter,
        Self::DottedEighth,
        Self::Eighth,
        Self::Sixteenth,
        Self::SixteenthTriplet,
    ];

    /// Compact UI button label.
    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Bar4 => "4 Bars",
            Self::Bar2 => "2 Bars",
            Self::Whole => "1/1",
            Self::Half => "1/2",
            Self::Quarter => "1/4",
            Self::DottedEighth => "1/8D",
            Self::Eighth => "1/8",
            Self::Sixteenth => "1/16",
            Self::SixteenthTriplet => "1/16T",
        }
    }

    /// Length of this subdivision in quarter-note beats.
    #[inline]
    pub const fn quarter_multiplier(self) -> f64 {
        match self {
            Self::Bar4 => 16.0,
            Self::Bar2 => 8.0,
            Self::Whole => 4.0,
            Self::Half => 2.0,
            Self::Quarter => 1.0,
            Self::DottedEighth => 0.75,
            Self::Eighth => 0.5,
            Self::Sixteenth => 0.25,
            Self::SixteenthTriplet => 1.0 / 6.0,
        }
    }
}

/// Converts a tempo in BPM and [`NoteSubdivision`] into milliseconds.
///
/// Falls back to `120.0` BPM if `bpm` is non-finite or `<= 0.0`.
#[inline]
pub fn subdivision_ms(bpm: f64, sub: NoteSubdivision) -> f64 {
    let safe_bpm = if bpm.is_finite() && bpm > 0.0 {
        bpm
    } else {
        120.0
    };
    (60_000.0 / safe_bpm) * sub.quarter_multiplier()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subdivision_ms_is_exact_at_120_bpm() {
        assert!((subdivision_ms(120.0, NoteSubdivision::Quarter) - 500.0).abs() < 1e-9);
        assert!((subdivision_ms(120.0, NoteSubdivision::DottedEighth) - 375.0).abs() < 1e-9);
        assert!((subdivision_ms(120.0, NoteSubdivision::Eighth) - 250.0).abs() < 1e-9);
        assert!((subdivision_ms(120.0, NoteSubdivision::Sixteenth) - 125.0).abs() < 1e-9);
        assert!(
            (subdivision_ms(120.0, NoteSubdivision::SixteenthTriplet) - (500.0 / 6.0)).abs() < 1e-9
        );
        // Non-finite fallback -> 120 BPM
        assert!((subdivision_ms(f64::NAN, NoteSubdivision::Quarter) - 500.0).abs() < 1e-9);
        assert!((subdivision_ms(0.0, NoteSubdivision::Quarter) - 500.0).abs() < 1e-9);
        assert!((subdivision_ms(-90.0, NoteSubdivision::Quarter) - 500.0).abs() < 1e-9);
        assert!((subdivision_ms(f64::INFINITY, NoteSubdivision::Quarter) - 500.0).abs() < 1e-9);

        // Cover every ALL / ALL_MOD subdivision label and multiplier cleanly
        assert_eq!(NoteSubdivision::ALL.len(), 5);
        assert_eq!(NoteSubdivision::ALL_MOD.len(), 9);
        let expected_beats = [16.0, 8.0, 4.0, 2.0, 1.0, 0.75, 0.5, 0.25, 1.0 / 6.0];
        for (sub, exp_b) in NoteSubdivision::ALL_MOD.iter().zip(expected_beats) {
            assert!(!sub.short_label().is_empty());
            assert!((sub.quarter_multiplier() - exp_b).abs() < 1e-9);
        }
    }
}
