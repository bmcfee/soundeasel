//! Shared fast recursive `.syx` / `.json` directory scanner and search helpers
//! for large SoundMondo patch archives (10,000+ files).

use std::fs;
use std::path::{Path, PathBuf};

/// Metadata for a single discovered `.syx` or `.json` patch file.
#[derive(Clone, Debug)]
pub struct LibraryEntry {
    pub path: PathBuf,
    /// Human-friendly display label (e.g. `"MotionPad (#45)"` for SoundMondo files).
    pub display_name: String,
    /// Lowercased search haystack combining display name, filename stem, and relative subfolder.
    pub search_key: String,
    pub is_syx: bool,
}

/// Returns `~/Downloads/SoundMondo/<subpath>` if it exists on disk.
pub fn detect_soundmondo_dir(subpath: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let base = PathBuf::from(home).join("Downloads").join("SoundMondo").join(subpath);
    base.is_dir().then_some(base)
}

/// Formats SoundMondo filenames like `DX-00000045-MotionPad` or `CS-00000051-Wired_B_Bass`
/// into readable names while leaving normal filenames untouched.
pub fn format_patch_display_name(stem: &str) -> String {
    let mut parts = stem.splitn(3, '-');
    if let (Some(prefix), Some(num), Some(rest)) = (parts.next(), parts.next(), parts.next()) {
        if matches!(prefix, "DX" | "CS" | "CP" | "YC")
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && !rest.is_empty()
        {
            let clean_rest = rest.replace('_', " ");
            let trimmed_num = num.trim_start_matches('0');
            let id_str = if trimmed_num.is_empty() { "0" } else { trimmed_num };
            return format!("{clean_rest} (#{id_str})");
        }
    }
    stem.to_string()
}

/// Recursively scans `root` (up to depth 4) for `.syx` and `.json` files, returning
/// entries sorted case-insensitively by `display_name`.
pub fn scan_patch_directory(root: &Path) -> Vec<LibraryEntry> {
    let mut out = Vec::new();
    scan_dir_rec(root, root, 0, &mut out);
    out.sort_by(|a, b| a.search_key.cmp(&b.search_key));
    out
}

fn scan_dir_rec(root: &Path, dir: &Path, depth: usize, out: &mut Vec<LibraryEntry>) {
    if depth > 4 {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if fname.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            scan_dir_rec(root, &path, depth + 1, out);
        } else if ft.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            if matches!(ext.as_deref(), Some("syx" | "json")) {
                let is_syx = ext.as_deref() == Some("syx");
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("patch");
                let display_name = format_patch_display_name(stem);
                let rel_parent = path
                    .parent()
                    .and_then(|p| p.strip_prefix(root).ok())
                    .and_then(|p| p.to_str())
                    .unwrap_or("");
                let search_key = format!(
                    "{} {} {}",
                    display_name.to_ascii_lowercase(),
                    stem.to_ascii_lowercase(),
                    rel_parent.to_ascii_lowercase()
                );
                out.push(LibraryEntry {
                    path,
                    display_name,
                    search_key,
                    is_syx,
                });
            }
        }
    }
}

/// Filters `entries` using whitespace-separated case-insensitive substring tokens.
pub fn filter_entries(entries: &[LibraryEntry], query: &str) -> Vec<usize> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    if tokens.is_empty() {
        return (0..entries.len()).collect();
    }
    entries
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| {
            tokens
                .iter()
                .all(|tok| e.search_key.contains(tok.as_str()))
                .then_some(idx)
        })
        .collect()
}

/// Tiny deterministic xorshift64 step for the "Random Patch" button.
#[inline]
pub fn next_random_index(rng_state: &mut u64, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let mut x = if *rng_state == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        *rng_state
    };
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *rng_state = x;
    Some((x as usize) % len)
}

/// Sanitizes a patch name into a safe filename stem.
pub fn sanitize_filename(name: &str, fallback: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.replace(' ', "_")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soundmondo_display_name_and_filter_work() {
        assert_eq!(
            format_patch_display_name("DX-00000045-MotionPad"),
            "MotionPad (#45)"
        );
        assert_eq!(
            format_patch_display_name("CS-00000051-Wired_B_Bass"),
            "Wired B Bass (#51)"
        );
        assert_eq!(format_patch_display_name("MyCustomPatch"), "MyCustomPatch");

        let entries = vec![
            LibraryEntry {
                path: PathBuf::from("/tmp/SYX/DX-00000045-MotionPad.syx"),
                display_name: "MotionPad (#45)".to_string(),
                search_key: "motionpad (#45) dx-00000045-motionpad syx".to_string(),
                is_syx: true,
            },
            LibraryEntry {
                path: PathBuf::from("/tmp/SYX/DX-00000099-FunkBass.syx"),
                display_name: "FunkBass (#99)".to_string(),
                search_key: "funkbass (#99) dx-00000099-funkbass syx".to_string(),
                is_syx: true,
            },
        ];
        assert_eq!(filter_entries(&entries, ""), vec![0, 1]);
        assert_eq!(filter_entries(&entries, "motion 45"), vec![0]);
        assert_eq!(filter_entries(&entries, "bass"), vec![1]);
        assert!(filter_entries(&entries, "piano").is_empty());

        let mut rng = 0u64;
        for _ in 0..16 {
            let idx = next_random_index(&mut rng, 10).unwrap();
            assert!(idx < 10);
        }
        assert_eq!(next_random_index(&mut rng, 0), None);
    }

    #[test]
    fn optional_verify_local_soundmondo_archives() {
        if std::env::var_os("SOUNDEASEL_TEST_SOUNDMONDO").is_none() {
            return;
        }
        use crate::cs::{RefaceCs, RefaceCsState};
        use crate::dx::parse_dx_syx_voices;
        use midi_host_core::{split_syx_frames, IngestResult, SynthDevice};
        use std::time::Instant;

        if let Some(dx_dir) = detect_soundmondo_dir("DX") {
            let t0 = Instant::now();
            let entries = scan_patch_directory(&dx_dir);
            let scan_ms = t0.elapsed().as_millis();
            let filtered = filter_entries(&entries, "piano");
            let syx_entries: Vec<_> = entries.iter().filter(|e| e.is_syx).collect();
            let mut parsed_ok = 0usize;
            for e in &syx_entries {
                let raw = fs::read(&e.path).unwrap();
                let voices = parse_dx_syx_voices(&raw);
                assert!(
                    !voices.is_empty(),
                    "failed to parse DX SoundMondo syx: {}",
                    e.path.display()
                );
                parsed_ok += voices.len();
            }
            eprintln!(
                "SoundMondo DX: scanned {} files in {} ms, filter('piano')={}, parsed {} voices from {} .syx files",
                entries.len(),
                scan_ms,
                filtered.len(),
                parsed_ok,
                syx_entries.len()
            );
            assert!(syx_entries.len() > 1000);
        }

        if let Some(cs_dir) = detect_soundmondo_dir("CS") {
            let t0 = Instant::now();
            let entries = scan_patch_directory(&cs_dir);
            let scan_ms = t0.elapsed().as_millis();
            let dev = RefaceCs::new();
            let syx_entries: Vec<_> = entries.iter().filter(|e| e.is_syx).collect();
            let mut parsed_ok = 0usize;
            for e in &syx_entries {
                let raw = fs::read(&e.path).unwrap();
                let mut st = RefaceCsState::default();
                let mut changed = false;
                for f in split_syx_frames(&raw) {
                    if dev.ingest_hardware_midi(&mut st, 0, f) == IngestResult::StateChanged {
                        changed = true;
                    }
                }
                assert!(
                    changed,
                    "failed to parse CS SoundMondo syx: {}",
                    e.path.display()
                );
                parsed_ok += 1;
            }
            eprintln!(
                "SoundMondo CS: scanned {} files in {} ms, parsed {} voices from {} .syx files",
                entries.len(),
                scan_ms,
                parsed_ok,
                syx_entries.len()
            );
            assert!(syx_entries.len() > 1000);
        }
    }
}
