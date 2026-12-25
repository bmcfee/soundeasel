//! Per-part Roland SC-88Pro Scale Tuning (`40 1x 40..4B`), built-in temperaments,
//! root-key transposition, and pure-Rust Scala `.scl` parser.

use std::fmt;

use midi_host_core::OutboundPacket;

use crate::protocol::{encode_gs_dt1, part_patch_addr_mid};

/// Chromatic pitch-class labels (`C` through `B`).
pub const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// Converts a signed cent deviation (`-64..=+63`) to a Roland GS `40 1x 40..4B` byte (`0x00..=0x7F`).
#[inline]
pub const fn scale_cent_to_wire(cent: i8) -> u8 {
    let clamped = if cent < -64 {
        -64
    } else if cent > 63 {
        63
    } else {
        cent
    };
    (clamped as i16 + 64) as u8
}

/// Converts a 7-bit Roland GS `40 1x 40..4B` byte (`0x00..=0x7F`) back into a signed cent deviation (`-64..=+63`).
#[inline]
pub const fn wire_to_scale_cent(byte: u8) -> i8 {
    ((byte & 0x7F) as i16 - 64) as i8
}

/// Encodes all 12 pitch classes (`C`..`B`) for `part` as a single 12-byte Roland GS `DT1`
/// packet at `40 1x 40` with `coalesce_key = Some([port, 0x40, 0x10 | block, 0x40])`.
pub fn encode_part_scale_tuning(
    port: u8,
    device_id: u8,
    part: u8,
    offsets: &[i8; 12],
) -> OutboundPacket {
    let data: [u8; 12] = std::array::from_fn(|i| scale_cent_to_wire(offsets[i]));
    encode_gs_dt1(
        port,
        device_id,
        [0x40, part_patch_addr_mid(part), 0x40],
        &data,
        true,
    )
}

/// Transposes a C-rooted 12-note cent-offset table so interval `0` sits on `root` (`0 = C .. 11 = B`).
#[inline]
pub fn transpose_scale_tuning(offsets_c_root: [i8; 12], root: u8) -> [i8; 12] {
    let r = usize::from(root % 12);
    std::array::from_fn(|pc| offsets_c_root[(pc + 12 - r) % 12])
}

/// Built-in SC-88Pro microtonal temperament presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TemperamentPreset {
    #[default]
    Equal12Tet,
    JustMajor,
    JustMinor,
    Pythagorean,
    QuarterCommaMeantone,
    WerckmeisterIII,
    KirnbergerIII,
}

impl TemperamentPreset {
    /// Canonical UI selector order.
    pub const ALL: [Self; 7] = [
        Self::Equal12Tet,
        Self::JustMajor,
        Self::JustMinor,
        Self::Pythagorean,
        Self::QuarterCommaMeantone,
        Self::WerckmeisterIII,
        Self::KirnbergerIII,
    ];

    /// Human-readable preset label.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Equal12Tet => "12-TET",
            Self::JustMajor => "Just Major (5-limit)",
            Self::JustMinor => "Just Minor",
            Self::Pythagorean => "Pythagorean",
            Self::QuarterCommaMeantone => "Quarter-Comma Meantone",
            Self::WerckmeisterIII => "Werckmeister III",
            Self::KirnbergerIII => "Kirnberger III",
        }
    }

    /// Cent deviations (`-64..=+63`) relative to 12-TET with root on C (`offsets[0] == 0`).
    #[inline]
    pub const fn offsets_c_root(self) -> [i8; 12] {
        match self {
            Self::Equal12Tet => [0; 12],
            Self::JustMajor => [0, 12, 4, 16, -14, -2, -10, 2, 14, -16, -4, -12],
            Self::JustMinor => [0, 12, -18, 16, -14, -2, 10, 2, 14, -16, 18, -12],
            Self::Pythagorean => [0, 14, 4, -6, 8, -2, 12, 2, -8, 6, -4, 10],
            Self::QuarterCommaMeantone => [0, -24, -7, 10, -14, 3, -21, -3, -27, -10, 7, -17],
            Self::WerckmeisterIII => [0, -10, -8, -6, -10, -2, -12, -4, -8, -12, -4, -8],
            Self::KirnbergerIII => [0, -10, -7, -6, -14, -2, -10, -3, -8, -10, -4, -12],
        }
    }

    /// Cent deviations (`-64..=+63`) transposed so degree `0` aligns with `root` (`0 = C .. 11 = B`).
    #[inline]
    pub fn offsets_for_root(self, root: u8) -> [i8; 12] {
        transpose_scale_tuning(self.offsets_c_root(), root)
    }
}

/// Errors produced when parsing a Scala `.scl` tuning file for the SC-88Pro 12-note scale engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SclParseError {
    EmptyFile,
    MissingNoteCount,
    InvalidNoteCount(String),
    UnsupportedNoteCount { count: usize },
    TruncatedPitches { expected: usize, found: usize },
    InvalidPitchLine { line: usize, raw: String },
    NonOctaveScale { octave_cents: i32 },
}

impl fmt::Display for SclParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyFile => write!(f, "Scala .scl file contains no tuning data"),
            Self::MissingNoteCount => write!(f, "Scala .scl file is missing the note-count line"),
            Self::InvalidNoteCount(raw) => {
                write!(f, "Invalid note count in Scala .scl file: '{raw}'")
            }
            Self::UnsupportedNoteCount { count } => write!(
                f,
                "SC-88Pro requires a 12-note .scl scale (got {count} notes)"
            ),
            Self::TruncatedPitches { expected, found } => write!(
                f,
                "Expected {expected} pitch entries in Scala .scl file, found only {found}"
            ),
            Self::InvalidPitchLine { line, raw } => {
                write!(f, "Invalid pitch value on line {line}: '{raw}'")
            }
            Self::NonOctaveScale { octave_cents } => write!(
                f,
                "SC-88Pro requires an octave-repeating scale (12th degree was {octave_cents} cents, expected ~1200 cents / 2/1)"
            ),
        }
    }
}

impl std::error::Error for SclParseError {}

/// Successfully parsed 12-tone octave-repeating Scala `.scl` scale mapped to SC-88Pro cent offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedSclScale {
    pub description: String,
    /// Signed cent deviations (`-64..=+63`) relative to 12-TET rooted on C.
    pub offsets_cents: [i8; 12],
    /// `true` if one or more degrees exceeded SC-88Pro's `-64..=+63` cent hardware range and had to be clamped.
    pub clamped: bool,
}

fn parse_scl_pitch_token(token: &str) -> Option<f64> {
    if token.contains('.') {
        let cents = token.parse::<f64>().ok()?;
        return cents.is_finite().then_some(cents);
    }
    if let Some((num_s, den_s)) = token.split_once('/') {
        let num = num_s.parse::<u64>().ok()?;
        let den = den_s.parse::<u64>().ok()?;
        if num == 0 || den == 0 {
            return None;
        }
        return Some(1200.0 * ((num as f64) / (den as f64)).log2());
    }
    let num = token.parse::<u64>().ok()?;
    if num == 0 {
        return None;
    }
    Some(1200.0 * (num as f64).log2())
}

/// Parses a Scala `.scl` text file into a 12-note SC-88Pro cent-offset array (`C..B`).
pub fn parse_scl(input: &str) -> Result<ParsedSclScale, SclParseError> {
    let mut non_comment_lines = input
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim_start().starts_with('!'));

    let (_, desc_line) = non_comment_lines.next().ok_or(SclParseError::EmptyFile)?;
    let description = desc_line.trim().to_string();

    let count_tok = non_comment_lines
        .find_map(|(_, line)| line.split_whitespace().next().map(str::to_string))
        .ok_or(SclParseError::MissingNoteCount)?;
    let count = count_tok
        .parse::<usize>()
        .map_err(|_| SclParseError::InvalidNoteCount(count_tok))?;
    if count != 12 {
        return Err(SclParseError::UnsupportedNoteCount { count });
    }

    let mut pitches = [0.0f64; 12];
    let mut found = 0usize;
    for (zero_based_line, line) in non_comment_lines {
        let Some(tok) = line.split_whitespace().next() else {
            continue;
        };
        let cents = parse_scl_pitch_token(tok).ok_or_else(|| SclParseError::InvalidPitchLine {
            line: zero_based_line + 1,
            raw: line.trim().to_string(),
        })?;
        pitches[found] = cents;
        found += 1;
        if found == 12 {
            break;
        }
    }
    if found < 12 {
        return Err(SclParseError::TruncatedPitches {
            expected: 12,
            found,
        });
    }

    if (pitches[11] - 1200.0).abs() > 1.0 {
        return Err(SclParseError::NonOctaveScale {
            octave_cents: pitches[11].round() as i32,
        });
    }

    let mut offsets_cents = [0i8; 12];
    let mut clamped = false;
    for k in 1..12usize {
        let deviation = (pitches[k - 1] - (k as f64 * 100.0)).round() as i32;
        if !(-64..=63).contains(&deviation) {
            clamped = true;
        }
        offsets_cents[k] = deviation.clamp(-64, 63) as i8;
    }

    Ok(ParsedSclScale {
        description,
        offsets_cents,
        clamped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::parse_gs_dt1;

    #[test]
    fn parses_valid_12_tone_scl_with_comments_ratios_and_cents() {
        let scl = "\
! Test 12-tone mixed ratio + cent scale
12-Tone Kirnberger Test
 12
! Pitch values follow:
 90.225
 9/8 ! major whole tone
 315.641
 5/4 ! pure major third
 4/3
 590.225
 3/2
 128/81
 905.865
 16/9
 15/8
 2/1
";
        let parsed = parse_scl(scl).expect("valid 12-tone scale must parse");
        assert_eq!(parsed.description, "12-Tone Kirnberger Test");
        assert!(!parsed.clamped);
        assert_eq!(parsed.offsets_cents[0], 0);
        // C# = 90.225 -> -10c, D = 9/8 (203.91c) -> +4c, E = 5/4 (386.31c) -> -14c, G = 3/2 (701.96c) -> +2c
        assert_eq!(parsed.offsets_cents[1], -10);
        assert_eq!(parsed.offsets_cents[2], 4);
        assert_eq!(parsed.offsets_cents[4], -14);
        assert_eq!(parsed.offsets_cents[7], 2);
    }

    #[test]
    fn reports_clamping_when_deviation_exceeds_sc88pro_bounds() {
        let mut lines = vec![
            "Extreme quarter-tone stretch".to_string(),
            "12".to_string(),
            "25.0".to_string(), // C# = -75c -> clamps to -64c
        ];
        for k in 2..12 {
            lines.push(format!("{:.1}", k as f64 * 100.0));
        }
        lines.push("1200.0".to_string());
        let parsed = parse_scl(&lines.join("\n")).expect("should parse with clamping warning");
        assert!(parsed.clamped);
        assert_eq!(parsed.offsets_cents[1], -64);

        // Positive > +63c (C# = 180.0 -> +80c -> clamps to +63c)
        let mut lines_pos = vec![
            "Extreme positive".to_string(),
            "12".to_string(),
            "180.0".to_string(),
        ];
        for k in 2..12 {
            lines_pos.push(format!("{:.1}", k as f64 * 100.0));
        }
        lines_pos.push("2/1".to_string());
        let parsed_pos = parse_scl(&lines_pos.join("\n")).unwrap();
        assert!(parsed_pos.clamped);
        assert_eq!(parsed_pos.offsets_cents[1], 63);
    }

    #[test]
    fn rejects_non_12_tone_and_non_octave_scl_files() {
        let seven_tone = "7-note\n7\n9/8\n5/4\n4/3\n3/2\n5/3\n15/8\n2/1\n";
        assert_eq!(
            parse_scl(seven_tone),
            Err(SclParseError::UnsupportedNoteCount { count: 7 })
        );

        let mut nineteen = vec!["19-EDO".to_string(), "19".to_string()];
        for i in 1..=19 {
            nineteen.push(format!("{:.3}", (i as f64) * 1200.0 / 19.0));
        }
        assert_eq!(
            parse_scl(&nineteen.join("\n")),
            Err(SclParseError::UnsupportedNoteCount { count: 19 })
        );

        let mut bohlen = vec!["12-note non-octave".to_string(), "12".to_string()];
        for k in 1..12 {
            bohlen.push(format!("{:.1}", k as f64 * 100.0));
        }
        bohlen.push("3/2".to_string()); // 702c != 1200c
        assert_eq!(
            parse_scl(&bohlen.join("\n")),
            Err(SclParseError::NonOctaveScale { octave_cents: 702 })
        );
    }

    #[test]
    fn root_transposition_rotates_scale_offsets_preserving_intervals() {
        let just_c = TemperamentPreset::JustMajor.offsets_c_root();
        let just_d = TemperamentPreset::JustMajor.offsets_for_root(2);
        // Root on D (index 2): pitch class D gets C's offset (0), F# gets E's offset (-14), A gets G's offset (+2)
        assert_eq!(just_d[2], just_c[0]);
        assert_eq!(just_d[6], just_c[4]);
        assert_eq!(just_d[9], just_c[7]);
        assert_eq!(just_d[0], just_c[10]);

        let pkt = encode_part_scale_tuning(0, 0x10, 0, &just_c);
        assert!(pkt.is_sysex);
        assert_eq!(pkt.coalesce_key, Some([0, 0x40, 0x11, 0x40]));
        let parsed = parse_gs_dt1(pkt.as_slice()).unwrap();
        assert_eq!(parsed.addr, [0x40, 0x11, 0x40]);
        assert_eq!(parsed.data.len(), 12);
    }

    #[test]
    fn malformed_and_edge_case_scl_inputs_return_err_never_panic() {
        let bad_inputs = [
            "",
            "! comment only\n! another comment",
            "Missing count line\n",
            "Bad count\nabc\n",
            "Negative count\n-12\n",
            "Huge count\n999999999999999999999999\n",
            "Truncated pitches\n12\n100.0\n200.0\n",
            "Zero denominator\n12\n1/0\n200.0\n300.0\n400.0\n500.0\n600.0\n700.0\n800.0\n900.0\n1000.0\n1100.0\n2/1\n",
            "Zero over zero\n12\n0/0\n200.0\n300.0\n400.0\n500.0\n600.0\n700.0\n800.0\n900.0\n1000.0\n1100.0\n2/1\n",
            "Zero numerator\n12\n0/1\n200.0\n300.0\n400.0\n500.0\n600.0\n700.0\n800.0\n900.0\n1000.0\n1100.0\n2/1\n",
            "Zero integer\n12\n0\n200.0\n300.0\n400.0\n500.0\n600.0\n700.0\n800.0\n900.0\n1000.0\n1100.0\n2/1\n",
            "NaN float\n12\nNaN.\n200.0\n300.0\n400.0\n500.0\n600.0\n700.0\n800.0\n900.0\n1000.0\n1100.0\n2/1\n",
            "Inf float\n12\ninf.\n200.0\n300.0\n400.0\n500.0\n600.0\n700.0\n800.0\n900.0\n1000.0\n1100.0\n2/1\n",
            "Triple slash\n12\n1/2/3\n200.0\n300.0\n400.0\n500.0\n600.0\n700.0\n800.0\n900.0\n1000.0\n1100.0\n2/1\n",
            "Garbage line\n12\nnot_a_number\n",
        ];
        for (idx, bad) in bad_inputs.iter().enumerate() {
            assert!(
                parse_scl(bad).is_err(),
                "bad .scl case #{idx} should fail cleanly"
            );
        }
    }
}
