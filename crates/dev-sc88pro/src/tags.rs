//! Persistent local user favorites & custom tags sidecar for SC-88Pro tones.
//!
//! Stored separately from DAW/patch state (default: `~/.config/soundeasel/sc88pro_tags.json`)
//! keyed by `(map, bank_msb, bank_lsb, program)`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::data::{ToneEntry, ToneMap};
use crate::state::PartState;

/// Canonical `(map, bank_msb, bank_lsb, program)` identifier for an SC-88Pro tone or drum kit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ToneKey {
    pub map: ToneMap,
    pub bank_msb: u8,
    pub bank_lsb: u8,
    pub program: u8,
}

impl ToneKey {
    /// Creates a [`ToneKey`] from `(map, bank_msb, bank_lsb, program)`.
    #[inline]
    pub const fn new(map: ToneMap, bank_msb: u8, bank_lsb: u8, program: u8) -> Self {
        Self {
            map,
            bank_msb: bank_msb & 0x7F,
            bank_lsb: bank_lsb & 0x7F,
            program: program & 0x7F,
        }
    }

    /// Creates a [`ToneKey`] from a catalog [`ToneEntry`].
    #[inline]
    pub const fn from_tone(entry: &ToneEntry) -> Self {
        Self::new(entry.map, entry.bank_msb, entry.bank_lsb, entry.program)
    }

    /// Creates a [`ToneKey`] from a part's current bank/program state.
    #[inline]
    pub const fn for_part(part: &PartState) -> Self {
        Self::new(part.map, part.bank_msb, part.map.bank_lsb(), part.program)
    }

    /// Encodes this key as a deterministic JSON map key (`"<map>:<bank_msb>:<bank_lsb>:<program>"`).
    pub fn storage_key(&self) -> String {
        let map_slug = match self.map {
            ToneMap::Sc88Pro => "sc88pro",
            ToneMap::Sc88 => "sc88",
            ToneMap::Sc55 => "sc55",
        };
        format!(
            "{map_slug}:{}:{}:{}",
            self.bank_msb, self.bank_lsb, self.program
        )
    }
}

/// Favorite flag and custom tags attached to a single tone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToneTagEntry {
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl ToneTagEntry {
    #[inline]
    fn is_empty(&self) -> bool {
        !self.favorite && self.tags.is_empty()
    }
}

/// User favorites and custom tags sidecar store.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToneTagStore {
    #[serde(default)]
    pub entries: BTreeMap<String, ToneTagEntry>,
}

impl ToneTagStore {
    /// Returns the default user config path (`$XDG_CONFIG_HOME/soundeasel/sc88pro_tags.json`
    /// or `~/.config/soundeasel/sc88pro_tags.json` on Unix, `%APPDATA%\soundeasel\sc88pro_tags.json` on Windows).
    pub fn default_config_path() -> PathBuf {
        #[cfg(windows)]
        if let Ok(appdata) = std::env::var("APPDATA") {
            if !appdata.trim().is_empty() {
                return PathBuf::from(appdata)
                    .join("soundeasel")
                    .join("sc88pro_tags.json");
            }
        }
        #[cfg(not(windows))]
        {
            if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
                if !xdg.trim().is_empty() {
                    return PathBuf::from(xdg)
                        .join("soundeasel")
                        .join("sc88pro_tags.json");
                }
            }
            if let Ok(home) = std::env::var("HOME") {
                if !home.trim().is_empty() {
                    return PathBuf::from(home)
                        .join(".config")
                        .join("soundeasel")
                        .join("sc88pro_tags.json");
                }
            }
        }
        PathBuf::from("sc88pro_tags.json")
    }

    /// Loads the sidecar store from `path`, returning an empty default store if missing or invalid.
    pub fn load_from_path(path: &Path) -> Self {
        if path.as_os_str().is_empty() {
            return Self::default();
        }
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    /// Atomically-friendly save of non-empty entries to `path`, creating parent directories if needed.
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        if path.as_os_str().is_empty() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut pruned = Self::default();
        for (k, v) in &self.entries {
            if !v.is_empty() {
                pruned.entries.insert(k.clone(), v.clone());
            }
        }
        let json = serde_json::to_string_pretty(&pruned)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(path, format!("{json}\n"))
    }

    /// Returns `true` if `key` is starred as a favorite.
    pub fn is_favorite(&self, key: &ToneKey) -> bool {
        self.entries
            .get(&key.storage_key())
            .is_some_and(|e| e.favorite)
    }

    /// Toggles the favorite flag for `key` and returns the new state.
    pub fn toggle_favorite(&mut self, key: &ToneKey) -> bool {
        let sk = key.storage_key();
        let entry = self.entries.entry(sk.clone()).or_default();
        entry.favorite = !entry.favorite;
        let next = entry.favorite;
        if entry.is_empty() {
            self.entries.remove(&sk);
        }
        next
    }

    /// Returns the custom tags attached to `key`.
    pub fn tags_for(&self, key: &ToneKey) -> &[String] {
        self.entries
            .get(&key.storage_key())
            .map(|e| e.tags.as_slice())
            .unwrap_or(&[])
    }

    /// Adds a trimmed tag to `key` (case-insensitive deduplication). Returns `true` if added.
    pub fn add_tag(&mut self, key: &ToneKey, tag: &str) -> bool {
        let clean = tag.trim();
        if clean.is_empty() {
            return false;
        }
        let entry = self.entries.entry(key.storage_key()).or_default();
        if entry
            .tags
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(clean))
        {
            return false;
        }
        entry.tags.push(clean.to_string());
        true
    }

    /// Removes `tag` (case-insensitive) from `key`. Returns `true` if removed.
    pub fn remove_tag(&mut self, key: &ToneKey, tag: &str) -> bool {
        let sk = key.storage_key();
        let Some(entry) = self.entries.get_mut(&sk) else {
            return false;
        };
        let before = entry.tags.len();
        entry.tags.retain(|t| !t.eq_ignore_ascii_case(tag));
        let removed = entry.tags.len() != before;
        if entry.is_empty() {
            self.entries.remove(&sk);
        }
        removed
    }

    /// Returns `true` if `key` has `tag` (case-insensitive).
    pub fn has_tag(&self, key: &ToneKey, tag: &str) -> bool {
        self.tags_for(key)
            .iter()
            .any(|t| t.eq_ignore_ascii_case(tag))
    }

    /// Returns all unique custom tags across the store in sorted order.
    pub fn all_tags(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for entry in self.entries.values() {
            for tag in &entry.tags {
                set.insert(tag.clone());
            }
        }
        set.into_iter().collect()
    }

    /// Total number of favorited tones.
    pub fn favorite_count(&self) -> usize {
        self.entries.values().filter(|e| e.favorite).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_persistence_favorites_and_tags_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "soundeasel_tags_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("nested").join("sc88pro_tags.json");

        // Missing file loads clean default
        let mut store = ToneTagStore::load_from_path(&path);
        assert_eq!(store.favorite_count(), 0);
        assert!(store.all_tags().is_empty());

        let euro_pf = ToneKey::new(ToneMap::Sc88Pro, 16, 3, 0);
        let sc55_p1 = ToneKey::new(ToneMap::Sc55, 0, 1, 0);

        assert!(store.toggle_favorite(&euro_pf));
        assert!(store.is_favorite(&euro_pf));
        assert!(store.add_tag(&euro_pf, "Warm"));
        assert!(!store.add_tag(&euro_pf, "warm")); // case-insensitive dedup
        assert!(!store.add_tag(&euro_pf, "   "));
        assert!(store.add_tag(&sc55_p1, "Retro"));
        assert!(store.has_tag(&euro_pf, "WARM"));
        assert_eq!(
            store.all_tags(),
            vec!["Retro".to_string(), "Warm".to_string()]
        );
        assert_eq!(store.favorite_count(), 1);

        store.save_to_path(&path).unwrap();
        let loaded = ToneTagStore::load_from_path(&path);
        assert_eq!(loaded, store);
        assert!(loaded.is_favorite(&euro_pf));
        assert_eq!(loaded.tags_for(&euro_pf), &["Warm".to_string()]);
        assert_eq!(loaded.tags_for(&sc55_p1), &["Retro".to_string()]);

        // Remove tag + untoggle favorite prunes empty entry cleanly
        let mut mutated = loaded;
        assert!(mutated.remove_tag(&sc55_p1, "retro"));
        assert!(!mutated.entries.contains_key(&sc55_p1.storage_key()));
        assert!(!mutated.toggle_favorite(&euro_pf));
        assert!(mutated.remove_tag(&euro_pf, "Warm"));
        assert!(mutated.entries.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
