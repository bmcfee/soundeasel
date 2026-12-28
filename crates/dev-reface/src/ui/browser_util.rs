//! Shared fast recursive `.syx` / `.json` directory scanner, favorites/recents persistence,
//! non-blocking native OS folder/file dialogs, and in-app folder picker modal for SoundMondo
//! and custom patch archives (10,000+ files).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Color32, CornerRadius, Pos2, Rect, RichText, Sense, Shape, Stroke, Vec2};
use serde::{Deserialize, Serialize};

/// Metadata for a single discovered `.syx` or `.json` patch file.
#[derive(Clone, Debug)]
pub struct LibraryEntry {
    pub path: PathBuf,
    /// Stable string key for favorite lookups.
    pub path_key: String,
    /// Human-friendly display label (e.g. `"MotionPad (#45)"` for SoundMondo files).
    pub display_name: String,
    /// Lowercased patch name used for text search (excludes SoundMondo ID numbers and folder paths).
    pub search_key: String,
    pub is_syx: bool,
}

/// Persisted browser preferences (last folder, recent folders, starred favorites).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BrowserPrefs {
    #[serde(default)]
    pub last_dir: Option<PathBuf>,
    #[serde(default)]
    pub recent_dirs: Vec<PathBuf>,
    #[serde(default)]
    pub favorites: HashSet<String>,
}

impl BrowserPrefs {
    pub fn load(path: &Path) -> Self {
        if path.as_os_str().is_empty() {
            return Self::default();
        }
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if path.as_os_str().is_empty() {
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, format!("{json}\n"));
        }
    }

    pub fn record_dir(&mut self, dir: &Path) {
        self.last_dir = Some(dir.to_path_buf());
        self.recent_dirs.retain(|p| p != dir);
        self.recent_dirs.insert(0, dir.to_path_buf());
        self.recent_dirs.truncate(8);
    }

    pub fn toggle_favorite(&mut self, path_key: &str) -> bool {
        if self.favorites.remove(path_key) {
            false
        } else {
            self.favorites.insert(path_key.to_string());
            true
        }
    }

    #[inline]
    pub fn is_favorite(&self, path_key: &str) -> bool {
        self.favorites.contains(path_key)
    }
}

/// Returns `~/Downloads/SoundMondo/<subpath>` if it exists on disk.
pub fn detect_soundmondo_dir(subpath: &str) -> Option<PathBuf> {
    let home = home_dir()?;
    let base = home.join("Downloads").join("SoundMondo").join(subpath);
    base.is_dir().then_some(base)
}

/// Returns the user's home directory, if set.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Returns a short, human-friendly label for a library folder.
pub fn friendly_dir_label(dir: &Path, sm_subpath: &str, user_dir: &Path) -> String {
    if dir == user_dir {
        return "My Patches".to_string();
    }
    if let Some(sm) = detect_soundmondo_dir(sm_subpath) {
        if dir == sm {
            return format!("SoundMondo {sm_subpath}");
        }
        if let Ok(rel) = dir.strip_prefix(&sm) {
            let rel_s = rel.display().to_string();
            if !rel_s.is_empty() {
                return format!("SoundMondo {sm_subpath}/{rel_s}");
            }
        }
    }
    dir.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| dir.display().to_string())
}

/// Formats integers with thousands commas (e.g. `9267` -> `"9,267"`).
pub fn format_count(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        let rem = s.len() - i;
        if i > 0 && rem.is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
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
            let trimmed_rest = clean_rest.trim();
            let trimmed_num = num.trim_start_matches('0');
            let id_str = if trimmed_num.is_empty() {
                "0"
            } else {
                trimmed_num
            };
            return format!("{trimmed_rest} (#{id_str})");
        }
    }
    stem.to_string()
}

/// Recursively scans `root` (up to depth 4) for `.syx` and `.json` files, returning
/// entries sorted case-insensitively by patch name.
pub fn scan_patch_directory(root: &Path) -> Vec<LibraryEntry> {
    let mut out = Vec::new();
    scan_dir_rec(root, 0, &mut out);
    out.sort_by(|a, b| {
        a.search_key
            .cmp(&b.search_key)
            .then_with(|| a.display_name.cmp(&b.display_name))
            .then_with(|| a.path_key.cmp(&b.path_key))
    });
    out
}

fn scan_dir_rec(dir: &Path, depth: usize, out: &mut Vec<LibraryEntry>) {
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
            scan_dir_rec(&path, depth + 1, out);
        } else if ft.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            if matches!(ext.as_deref(), Some("syx" | "json")) {
                let is_syx = ext.as_deref() == Some("syx");
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("patch");
                let display_name = format_patch_display_name(stem);
                let (title, _) = split_patch_display_name(&display_name);
                let search_key = title.to_ascii_lowercase();
                let path_key = path.to_string_lossy().into_owned();
                out.push(LibraryEntry {
                    path,
                    path_key,
                    display_name,
                    search_key,
                    is_syx,
                });
            }
        }
    }
}

/// Returns `true` when a patch name contains at least one alphanumeric character
/// (rejecting empty strings or punctuation-only names like `"."`, `"( )"`, `"---"`).
pub fn is_meaningful_patch_name(name: &str) -> bool {
    name.trim().chars().any(|c| c.is_alphanumeric())
}

/// Splits a formatted display name like `"MotionPad (#45)"` into `("MotionPad", Some("#45"))`.
/// Non-SoundMondo names return `(display_name, None)`.
pub fn split_patch_display_name(display_name: &str) -> (&str, Option<&str>) {
    if let Some(stripped) = display_name.strip_suffix(')') {
        if let Some(idx) = stripped.rfind(" (#") {
            let id_digits = &stripped[idx + 3..];
            if !id_digits.is_empty() && id_digits.bytes().all(|b| b.is_ascii_digit()) {
                let title = stripped[..idx].trim_end();
                let id_tag = &stripped[idx + 2..];
                return (title, Some(id_tag));
            }
        }
    }
    (display_name, None)
}

/// Matches a single lowercased search token against a library entry.
///
/// - Plain tokens match strictly against `entry.search_key` (the patch name only).
/// - `#`-prefixed tokens match SoundMondo `#id` tags (leading zeros stripped, prefix match)
///   as well as literal `#...` substrings inside patch names (e.g. `"Lead #2"`).
#[inline]
fn entry_matches_token(entry: &LibraryEntry, token: &str) -> bool {
    if let Some(id_part) = token.strip_prefix('#') {
        let (_, id_tag) = split_patch_display_name(&entry.display_name);
        if id_part.is_empty() {
            return id_tag.is_some() || entry.search_key.contains('#');
        }
        let norm_digits = if id_part.bytes().all(|b| b.is_ascii_digit()) {
            let trimmed = id_part.trim_start_matches('0');
            if trimmed.is_empty() {
                "0"
            } else {
                trimmed
            }
        } else {
            id_part
        };
        let id_match = id_tag
            .and_then(|tag| tag.strip_prefix('#'))
            .is_some_and(|digits| digits.starts_with(norm_digits));
        id_match || entry.search_key.contains(token)
    } else {
        entry.search_key.contains(token)
    }
}

/// Filters `entries` using whitespace-separated case-insensitive substring tokens,
/// optionally restricting to favorited items.
#[cfg(test)]
pub fn filter_entries(
    entries: &[LibraryEntry],
    query: &str,
    favorites_only: bool,
    favorites: &HashSet<String>,
) -> Vec<usize> {
    filter_entries_with_options(entries, query, favorites_only, false, favorites)
}

/// Filters `entries` with optional `"Hide unnamed"` filtering in addition to query & favorites.
pub fn filter_entries_with_options(
    entries: &[LibraryEntry],
    query: &str,
    favorites_only: bool,
    hide_unnamed: bool,
    favorites: &HashSet<String>,
) -> Vec<usize> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    if tokens.is_empty() && !favorites_only && !hide_unnamed {
        return (0..entries.len()).collect();
    }
    entries
        .iter()
        .enumerate()
        .filter_map(|(idx, e)| {
            if favorites_only && !favorites.contains(&e.path_key) {
                return None;
            }
            if hide_unnamed {
                let (title, _) = split_patch_display_name(&e.display_name);
                if !is_meaningful_patch_name(title) {
                    return None;
                }
            }
            tokens
                .iter()
                .all(|tok| entry_matches_token(e, tok.as_str()))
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

/// Non-blocking native OS path picker (never blocks egui or DAW audio threads).
#[derive(Default)]
pub struct AsyncPathPicker {
    rx: Option<Receiver<Option<PathBuf>>>,
}

impl AsyncPathPicker {
    pub fn is_open(&self) -> bool {
        self.rx.is_some()
    }

    /// Launches a native OS folder selection dialog on a background thread.
    /// Returns `false` if no supported dialog binary is available on this platform.
    pub fn open_folder(&mut self, title: &str, start_dir: &Path, ctx: egui::Context) -> bool {
        if self.rx.is_some() {
            return true;
        }
        if !native_dialog_available() {
            return false;
        }
        let title = title.to_string();
        let start = if start_dir.is_dir() {
            start_dir.to_path_buf()
        } else {
            home_dir().unwrap_or_else(|| PathBuf::from("."))
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let picked = run_native_folder_dialog(&title, &start);
            let _ = tx.send(picked);
            ctx.request_repaint();
        });
        true
    }

    /// Launches a native OS `.syx` file picker on a background thread.
    pub fn open_syx_file(&mut self, title: &str, start_dir: &Path, ctx: egui::Context) -> bool {
        if self.rx.is_some() {
            return true;
        }
        if !native_dialog_available() {
            return false;
        }
        let title = title.to_string();
        let start = if start_dir.is_dir() {
            start_dir.to_path_buf()
        } else {
            home_dir().unwrap_or_else(|| PathBuf::from("."))
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let picked = run_native_syx_file_dialog(&title, &start);
            let _ = tx.send(picked);
            ctx.request_repaint();
        });
        true
    }

    /// Polls for a completed selection without blocking.
    pub fn poll(&mut self) -> Option<PathBuf> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(res) => {
                self.rx = None;
                res
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                None
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file())
}

fn native_dialog_available() -> bool {
    #[cfg(target_os = "linux")]
    {
        command_exists("zenity") || command_exists("kdialog")
    }
    #[cfg(target_os = "macos")]
    {
        command_exists("osascript")
    }
    #[cfg(target_os = "windows")]
    {
        true
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

fn run_native_folder_dialog(title: &str, start: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        if command_exists("zenity") {
            let mut arg_dir = start.to_string_lossy().into_owned();
            if !arg_dir.ends_with('/') {
                arg_dir.push('/');
            }
            let out = Command::new("zenity")
                .args([
                    "--file-selection",
                    "--directory",
                    "--title",
                    title,
                    "--filename",
                    &arg_dir,
                ])
                .output()
                .ok()?;
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }
        if command_exists("kdialog") {
            let out = Command::new("kdialog")
                .args([
                    "--getexistingdirectory",
                    &start.to_string_lossy(),
                    "--title",
                    title,
                ])
                .output()
                .ok()?;
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose folder with prompt \"{}\" default location POSIX file \"{}\")",
            title.replace('\\', "\\\\").replace('"', "'"),
            start
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        );
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = '{}'; $d.SelectedPath = '{}'; \
             if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.SelectedPath }}",
            title.replace('\'', "''"),
            start.to_string_lossy().replace('\'', "''")
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &ps])
            .output()
            .ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (title, start);
        None
    }
}

fn run_native_syx_file_dialog(title: &str, start: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        if command_exists("zenity") {
            let mut arg_dir = start.to_string_lossy().into_owned();
            if !arg_dir.ends_with('/') {
                arg_dir.push('/');
            }
            let out = Command::new("zenity")
                .args([
                    "--file-selection",
                    "--title",
                    title,
                    "--filename",
                    &arg_dir,
                    "--file-filter=SysEx / Patch files (*.syx *.json) | *.syx *.SYX *.json *.JSON",
                    "--file-filter=All files | *",
                ])
                .output()
                .ok()?;
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
            return None;
        }
        if command_exists("kdialog") {
            let out = Command::new("kdialog")
                .args([
                    "--getopenfilename",
                    &start.to_string_lossy(),
                    "*.syx *.json | SysEx / Patch files",
                    "--title",
                    title,
                ])
                .output()
                .ok()?;
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(PathBuf::from(s));
                }
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!(
            "POSIX path of (choose file with prompt \"{}\" default location POSIX file \"{}\")",
            title.replace('\\', "\\\\").replace('"', "'"),
            start
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
        );
        let out = Command::new("osascript")
            .args(["-e", &script])
            .output()
            .ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let ps = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = '{}'; $d.InitialDirectory = '{}'; \
             $d.Filter = 'SysEx/Patch (*.syx;*.json)|*.syx;*.json|All files (*.*)|*.*'; \
             if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}",
            title.replace('\'', "''"),
            start.to_string_lossy().replace('\'', "''")
        );
        let out = Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", &ps])
            .output()
            .ok()?;
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = (title, start);
        None
    }
}

/// Clean in-app folder navigator modal (works everywhere without external dependencies,
/// with breadcrumbs, quick shortcuts, and subfolder previews).
#[derive(Default)]
pub struct FolderPickerModal {
    pub open: bool,
    cur_dir: PathBuf,
    path_edit: String,
    editing_path: bool,
    subdirs: Vec<(String, PathBuf)>,
    direct_patch_count: usize,
}

impl FolderPickerModal {
    pub fn open_at(&mut self, dir: &Path) {
        let start = if dir.is_dir() {
            dir.to_path_buf()
        } else {
            home_dir().unwrap_or_else(|| PathBuf::from("."))
        };
        self.open = true;
        self.editing_path = false;
        self.navigate(start);
    }

    fn navigate(&mut self, dir: PathBuf) {
        self.cur_dir = dir;
        self.path_edit = self.cur_dir.display().to_string();
        self.subdirs.clear();
        self.direct_patch_count = 0;

        if let Ok(rd) = fs::read_dir(&self.cur_dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_dir() {
                    self.subdirs.push((name.to_string(), p));
                } else if ft.is_file() {
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|s| s.to_ascii_lowercase());
                    if matches!(ext.as_deref(), Some("syx" | "json")) {
                        self.direct_patch_count += 1;
                    }
                }
            }
        }
        self.subdirs.sort_by_key(|a| a.0.to_ascii_lowercase());
    }

    /// Renders the modal when `self.open` is true. Returns `Some(selected_dir)` on confirmation.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        id_salt: &str,
        title: &str,
        sm_subpath: &str,
        user_dir: &Path,
    ) -> Option<PathBuf> {
        if !self.open {
            return None;
        }
        let mut chosen: Option<PathBuf> = None;
        let mut keep_open = self.open;
        let mut cancelled = false;

        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .default_size(Vec2::new(500.0, 380.0))
            .open(&mut keep_open)
            .show(ctx, |ui| {
                // Quick-access places strip
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Places:").strong().size(11.0));
                    if let Some(sm) = detect_soundmondo_dir(sm_subpath) {
                        if ui.button(format!("SoundMondo {sm_subpath}")).clicked() {
                            self.navigate(sm);
                        }
                    }
                    if ui.button("My Patches").clicked() {
                        let _ = fs::create_dir_all(user_dir);
                        self.navigate(user_dir.to_path_buf());
                    }
                    if let Some(home) = home_dir() {
                        let dl = home.join("Downloads");
                        if dl.is_dir() && ui.button("Downloads").clicked() {
                            self.navigate(dl);
                        }
                        if ui.button("Home").clicked() {
                            self.navigate(home);
                        }
                    }
                });

                ui.separator();

                // Clickable breadcrumbs or raw path edit
                if self.editing_path {
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.path_edit)
                                .desired_width((ui.available_width() - 95.0).max(160.0))
                                .font(egui::TextStyle::Monospace),
                        );
                        let enter =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if enter || ui.button("Go").clicked() {
                            let target = PathBuf::from(self.path_edit.trim());
                            if target.is_dir() {
                                self.navigate(target);
                                self.editing_path = false;
                            }
                        }
                        if ui.button("Cancel").clicked() {
                            self.editing_path = false;
                        }
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        let mut acc = PathBuf::new();
                        let mut nav_target: Option<PathBuf> = None;
                        let comps: Vec<_> = self.cur_dir.components().collect();
                        for (i, comp) in comps.iter().enumerate() {
                            acc.push(comp.as_os_str());
                            let lbl = comp.as_os_str().to_string_lossy().to_string();
                            let display = if lbl == "/" { "/".to_string() } else { lbl };
                            if ui.small_button(display).clicked() {
                                nav_target = Some(acc.clone());
                            }
                            if i + 1 < comps.len() && acc != Path::new("/") {
                                ui.label(RichText::new("/").weak());
                            }
                        }
                        if let Some(t) = nav_target {
                            self.navigate(t);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Type path...").clicked() {
                                self.editing_path = true;
                            }
                        });
                    });
                }

                ui.add_space(4.0);

                // Subfolder list
                let mut next_dir: Option<PathBuf> = None;
                egui::ScrollArea::vertical()
                    .id_salt((id_salt, "subdirs"))
                    .max_height((ui.available_height() - 48.0).max(140.0))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(parent) = self.cur_dir.parent() {
                            if ui
                                .add_sized(
                                    Vec2::new(ui.available_width(), 22.0),
                                    egui::Button::selectable(false, "..  (Parent Folder)"),
                                )
                                .clicked()
                            {
                                next_dir = Some(parent.to_path_buf());
                            }
                        }
                        if self.subdirs.is_empty() {
                            ui.add_space(6.0);
                            ui.label(RichText::new("No subfolders here.").size(11.0).weak());
                        }
                        for (name, path) in &self.subdirs {
                            if ui
                                .add_sized(
                                    Vec2::new(ui.available_width(), 22.0),
                                    egui::Button::selectable(false, format!("[DIR]  {name}"))
                                        .truncate(),
                                )
                                .clicked()
                            {
                                next_dir = Some(path.clone());
                            }
                        }
                    });
                if let Some(nd) = next_dir {
                    self.navigate(nd);
                }

                ui.separator();
                ui.horizontal(|ui| {
                    let info = if self.direct_patch_count > 0 {
                        format!(
                            "{} patch file(s) directly here (scans subfolders too)",
                            format_count(self.direct_patch_count)
                        )
                    } else {
                        "Scans this folder & subfolders for .syx / .json".to_string()
                    };
                    ui.label(RichText::new(info).size(10.5).weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Select This Folder")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(46, 118, 196)),
                            )
                            .clicked()
                        {
                            chosen = Some(self.cur_dir.clone());
                        }
                        if ui.button("Cancel").clicked() {
                            cancelled = true;
                        }
                    });
                });
            });

        if chosen.is_some() || cancelled {
            self.open = false;
        } else {
            self.open = keep_open;
        }
        chosen
    }
}

/// Paints a crisp 5-point vector star button (font-independent, zero missing-glyph boxes).
pub fn star_toggle_button(ui: &mut egui::Ui, filled: bool, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let center = rect.center();
        let r_outer = size * 0.42;
        let r_inner = r_outer * 0.44;
        let mut pts = Vec::with_capacity(10);
        for i in 0..10 {
            let angle = -std::f32::consts::FRAC_PI_2 + (i as f32) * std::f32::consts::PI / 5.0;
            let r = if i % 2 == 0 { r_outer } else { r_inner };
            pts.push(Pos2::new(
                center.x + r * angle.cos(),
                center.y + r * angle.sin(),
            ));
        }
        if filled {
            let fill_col = Color32::from_rgb(245, 195, 65);
            let stroke_col = Color32::from_rgb(255, 220, 110);
            for i in 0..10 {
                let p1 = pts[i];
                let p2 = pts[(i + 1) % 10];
                painter.add(Shape::convex_polygon(
                    vec![center, p1, p2],
                    fill_col,
                    Stroke::NONE,
                ));
            }
            pts.push(pts[0]);
            painter.add(Shape::line(pts, Stroke::new(1.0, stroke_col)));
        } else {
            let col = if resp.hovered() {
                Color32::from_rgb(225, 195, 110)
            } else {
                Color32::from_gray(95)
            };
            pts.push(pts[0]);
            painter.add(Shape::line(pts, Stroke::new(1.1, col)));
        }
    }
    resp
}

/// Renders a left-aligned patch title (truncated cleanly on overflow) with a right-aligned
/// muted SoundMondo ID column (`#107413`) and full-name hover tooltip.
pub fn render_patch_library_row(
    ui: &mut egui::Ui,
    entry: &LibraryEntry,
    selected: bool,
    avail_w: f32,
    row_h: f32,
    hover_text: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(avail_w.max(60.0), (row_h - 2.0).max(16.0)),
        Sense::click(),
    );
    if ui.is_rect_visible(rect) {
        let (raw_title, id_tag) = split_patch_display_name(&entry.display_name);
        let title_text = if entry.is_syx {
            if raw_title.is_empty() {
                "(unnamed)"
            } else {
                raw_title
            }
            .to_string()
        } else if raw_title.is_empty() {
            "(unnamed) [json]".to_string()
        } else {
            format!("{raw_title} [json]")
        };

        let painter = ui.painter_at(rect);
        let title_color = if selected {
            Color32::WHITE
        } else if resp.hovered() {
            Color32::from_gray(245)
        } else {
            Color32::from_gray(225)
        };
        let mut id_reserved = 0.0f32;
        if let Some(id_str) = id_tag {
            let id_font = egui::FontId::monospace(10.0);
            let id_col = if selected {
                Color32::from_gray(195)
            } else {
                Color32::from_gray(135)
            };
            let id_galley = painter.layout_no_wrap(id_str.to_string(), id_font, id_col);
            id_reserved = id_galley.size().x + 6.0;
            let id_pos = Pos2::new(
                rect.right() - 2.0 - id_galley.size().x,
                rect.center().y - id_galley.size().y * 0.5,
            );
            painter.galley(id_pos, id_galley, id_col);
        }

        let title_max_w = (rect.width() - id_reserved - 4.0).max(20.0);
        let mut job = egui::text::LayoutJob::single_section(
            title_text,
            egui::TextFormat {
                font_id: egui::FontId::proportional(11.5),
                color: title_color,
                ..Default::default()
            },
        );
        job.wrap = egui::text::TextWrapping {
            max_width: title_max_w,
            max_rows: 1,
            break_anywhere: false,
            overflow_character: Some('…'),
        };
        let title_galley = painter.layout_job(job);
        let title_pos = Pos2::new(
            rect.left() + 2.0,
            rect.center().y - title_galley.size().y * 0.5,
        );
        painter.galley(title_pos, title_galley, title_color);
    }
    resp.on_hover_text(hover_text)
}

/// Paints a subtle rounded row background for alternating/selected patch list items.
pub fn paint_list_row_bg(ui: &egui::Ui, rect: Rect, selected: bool, hovered: bool, zebra: bool) {
    let bg = if selected {
        Color32::from_rgb(38, 72, 114)
    } else if hovered {
        Color32::from_rgb(33, 40, 52)
    } else if zebra {
        Color32::from_rgb(24, 28, 35)
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        ui.painter().rect_filled(rect, CornerRadius::same(3), bg);
    }
    if selected {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(3),
            Stroke::new(1.0, Color32::from_rgb(95, 165, 240)),
            egui::StrokeKind::Inside,
        );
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
        assert_eq!(
            format_patch_display_name("DX-00083496-___-_808_SKOPE"),
            "- 808 SKOPE (#83496)"
        );
        assert_eq!(format_patch_display_name("DX-00000000-___"), " (#0)");
        assert_eq!(format_patch_display_name("MyCustomPatch"), "MyCustomPatch");
        assert_eq!(format_count(9267), "9,267");
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(1_000_000), "1,000,000");

        let entries = vec![
            LibraryEntry {
                path: PathBuf::from("/tmp/SYX/DX-00000045-MotionPad.syx"),
                path_key: "/tmp/SYX/DX-00000045-MotionPad.syx".to_string(),
                display_name: "MotionPad (#45)".to_string(),
                search_key: "motionpad".to_string(),
                is_syx: true,
            },
            LibraryEntry {
                path: PathBuf::from("/tmp/SYX/DX-00000099-FunkBass.syx"),
                path_key: "/tmp/SYX/DX-00000099-FunkBass.syx".to_string(),
                display_name: "FunkBass (#99)".to_string(),
                search_key: "funkbass".to_string(),
                is_syx: true,
            },
        ];
        let mut favs = HashSet::new();
        favs.insert(entries[1].path_key.clone());

        assert_eq!(filter_entries(&entries, "", false, &favs), vec![0, 1]);
        assert!(filter_entries(&entries, "45", false, &favs).is_empty());
        assert!(filter_entries(&entries, "motion 45", false, &favs).is_empty());
        assert_eq!(filter_entries(&entries, "#45", false, &favs), vec![0]);
        assert_eq!(filter_entries(&entries, "#0045", false, &favs), vec![0]);
        assert_eq!(
            filter_entries(&entries, "motion #45", false, &favs),
            vec![0]
        );
        assert_eq!(filter_entries(&entries, "bass", false, &favs), vec![1]);
        assert_eq!(filter_entries(&entries, "", true, &favs), vec![1]);
        assert!(filter_entries(&entries, "piano", false, &favs).is_empty());

        let mut rng = 0u64;
        for _ in 0..16 {
            let idx = next_random_index(&mut rng, 10).unwrap();
            assert!(idx < 10);
        }
        assert_eq!(next_random_index(&mut rng, 0), None);
    }

    #[test]
    fn name_only_search_and_hash_id_prefix_scan_work() {
        let dir = std::env::temp_dir().join(format!(
            "soundeasel_name_search_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let sub = dir.join("subdir");
        fs::create_dir_all(&sub).unwrap();

        for name in [
            "DX-00000045-MotionPad.syx",
            "DX-00108087-Piano.syx",
            "DX-00108088-Piano.syx",
            "DX-00083496-___-_808_SKOPE.syx",
            "DX-00001045-Warm_Strings.syx",
            "DX-00000000-___.syx",
            "Lead #2.syx",
            "F# Minor.syx",
            "Pad Classic.syx",
        ] {
            fs::write(sub.join(name), [0xF0, 0xF7]).unwrap();
        }

        let entries = scan_patch_directory(&dir);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 9);
        let favs = HashSet::new();
        let names_for = |q: &str| -> Vec<&str> {
            filter_entries(&entries, q, false, &favs)
                .into_iter()
                .map(|i| entries[i].display_name.as_str())
                .collect()
        };

        // Bare digits must NOT match SoundMondo IDs or filename stems/folders
        assert!(names_for("45").is_empty());
        assert!(names_for("83496").is_empty());
        assert!(names_for("dx").is_empty());
        assert!(names_for("subdir").is_empty());
        // Numbers inside the actual patch name still match; SoundMondo IDs with the same digits do not
        assert_eq!(names_for("808"), vec!["- 808 SKOPE (#83496)"]);

        // '#' prefix searches SoundMondo IDs (with leading-zero tolerance & prefix match) and named '#...'
        assert_eq!(names_for("#45"), vec!["MotionPad (#45)"]);
        assert_eq!(names_for("#00000045"), vec!["MotionPad (#45)"]);
        assert_eq!(names_for("#0"), vec![" (#0)"]);
        assert_eq!(
            names_for("#1080"),
            vec!["Piano (#108087)", "Piano (#108088)"]
        );
        assert_eq!(names_for("motion #45"), vec!["MotionPad (#45)"]);
        assert_eq!(names_for("#2"), vec!["Lead #2"]);
        assert_eq!(names_for("f#"), vec!["F# Minor"]);
        assert!(names_for("#minor").is_empty());
        assert_eq!(names_for("f# minor"), vec!["F# Minor"]);
        assert_eq!(names_for("#").len(), 8);
        assert_eq!(
            filter_entries_with_options(&entries, "", false, true, &favs).len(),
            8,
            "hide_unnamed must filter out DX-00000000-___ (#0)"
        );
    }

    #[test]
    fn meaningful_patch_name_and_hide_unnamed_filter_work() {
        for rejected in ["", "   ", ".", "( )", "---"] {
            assert!(
                !is_meaningful_patch_name(rejected),
                "expected {rejected:?} to be rejected"
            );
        }
        for accepted in ["Bass", "e-Piano", "808 SKOPE"] {
            assert!(
                is_meaningful_patch_name(accepted),
                "expected {accepted:?} to be accepted"
            );
        }

        assert_eq!(
            split_patch_display_name("MotionPad (#45)"),
            ("MotionPad", Some("#45"))
        );
        assert_eq!(split_patch_display_name("--- (#12)"), ("---", Some("#12")));
        assert_eq!(
            split_patch_display_name("My Custom (v2)"),
            ("My Custom (v2)", None)
        );

        let entries = vec![
            LibraryEntry {
                path: PathBuf::from("/tmp/a.syx"),
                path_key: "a".to_string(),
                display_name: "--- (#12)".to_string(),
                search_key: "---".to_string(),
                is_syx: true,
            },
            LibraryEntry {
                path: PathBuf::from("/tmp/b.syx"),
                path_key: "b".to_string(),
                display_name: "808 SKOPE (#99)".to_string(),
                search_key: "808 skope".to_string(),
                is_syx: true,
            },
        ];
        let favs = HashSet::new();
        assert_eq!(
            filter_entries_with_options(&entries, "", false, true, &favs),
            vec![1]
        );
        assert_eq!(
            filter_entries_with_options(&entries, "", false, false, &favs),
            vec![0, 1]
        );
    }

    #[test]
    fn optional_verify_local_soundmondo_archives() {
        if std::env::var_os("SOUNDEASEL_TEST_SOUNDMONDO").is_none() {
            return;
        }
        use crate::cs::{RefaceCs, RefaceCsState};
        use crate::dx::parse_dx_syx_voices;
        use midi_host_core::{split_syx_frames, SynthDevice};
        use std::time::Instant;

        let empty_favs = HashSet::new();
        if let Some(dx_dir) = detect_soundmondo_dir("DX") {
            let t0 = Instant::now();
            let entries = scan_patch_directory(&dx_dir);
            let scan_ms = t0.elapsed().as_millis();
            let filtered = filter_entries(&entries, "piano", false, &empty_favs);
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
                    if dev.ingest_hardware_midi(&mut st, 0, f).is_state_changed() {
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
