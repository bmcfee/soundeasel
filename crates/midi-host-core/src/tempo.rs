//! BPM-to-millisecond musical subdivision helpers for tempo-synced delay times.

/// Musical note subdivisions supported by delay-time quick-sync buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoteSubdivision {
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
    /// Canonical toolbar/button display order.
    pub const ALL: [Self; 5] = [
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
    }
}
