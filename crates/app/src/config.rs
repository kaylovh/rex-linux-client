//! What the app remembers between runs: settings (language, machines, terminal font) and the
//! workspace (which machine and session were shown, the sidebar, the window size), as JSON
//! files in the config directory, each written to a temporary file and renamed into place.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    En,
    Zh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineConfig {
    pub name: String,
    pub endpoint: String,
}

/// Which of a server's own Rex hosts the sidebar shows (a server with no entry: all for
/// this computer, none for a remote one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownHosts {
    /// The machine key of the server listing them.
    pub server: String,
    /// Their labels.
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSettings {
    pub family: Option<String>,
    pub size: Option<f32>,
    pub fallbacks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: Language,
    pub machines: Vec<MachineConfig>,
    pub font: FontSettings,
    pub shown_hosts: Vec<ShownHosts>,
    /// Where downloads go; None: ~/Downloads.
    pub download_dir: Option<String>,
    /// Which files a click in the file panel opens.
    #[serde(skip_serializing_if = "is_default_rules", deserialize_with = "lenient_rules")]
    pub open_files: crate::open_rules::OpenRules,
    /// The theme's name; None: the default.
    pub theme: Option<String>,
    /// A PNG or SVG for the app icon; None: rexa's.
    pub icon: Option<String>,
    /// Shortcuts that differ from the built-in ones.
    pub shortcuts: ShortcutSettings,
    /// How opaque the window's background is, in percent (60–100); None: fully.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "lenient_percent")]
    pub window_opacity: Option<u8>,
    /// Blur what shows through a see-through window (KDE, macOS).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub window_blur: bool,
    /// macOS: Option types å, ∂ and the like in a terminal, instead of being Alt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub option_types: bool,
}

fn is_default_rules(r: &crate::open_rules::OpenRules) -> bool {
    *r == Default::default()
}

/// Rules that can't be read are the default ones, so they don't make the whole file unreadable.
fn lenient_rules<'de, D: serde::Deserializer<'de>>(d: D) -> Result<crate::open_rules::OpenRules, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

/// The opacities Settings offers, in percent.
pub const OPACITY_STEPS: [u8; 7] = [100, 95, 90, 85, 80, 70, 60];

impl Settings {
    /// The window background's opacity, 0.6–1.0.
    pub fn opacity(&self) -> f32 {
        f32::from(self.window_opacity.unwrap_or(100).clamp(60, 100)) / 100.0
    }
}

/// A number, or None for anything else, so a bad value doesn't make the whole file unreadable.
fn lenient_percent<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_u64().map(|n| n.min(100) as u8))
}

/// The `shortcuts` block, kept as written so entries this version doesn't know survive a save.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutSettings {
    /// The prefix key ("ctrl-b"); None: the default.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "lenient_prefix")]
    pub prefix: Option<String>,
    /// Action id → shortcut ("" unbinds it).
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty", deserialize_with = "lenient_bindings")]
    pub bindings: std::collections::BTreeMap<String, String>,
}

/// A value that isn't text as its JSON text, so one bad entry doesn't make the whole settings
/// file unreadable; the keymap then reports it as a shortcut it can't use.
fn as_text(v: serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    }
}

fn lenient_prefix<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => None,
        v => Some(as_text(v)),
    })
}

fn lenient_bindings<'de, D: serde::Deserializer<'de>>(d: D) -> Result<std::collections::BTreeMap<String, String>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Object(m) => m.into_iter().map(|(k, v)| (k, as_text(v))).collect(),
        _ => Default::default(),
    })
}

/// A preview left open: the machine, the path, and how it was read ("local" or
/// "sftp:<address>").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPreview {
    pub machine: String,
    pub path: String,
    pub source: String,
}

/// The file panel as it was left.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesState {
    pub open: bool,
    /// Pinned to (machine key, folder); None: following the terminal.
    pub pinned: Option<(String, String)>,
    pub show_hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    pub machine: Option<String>,
    pub session: Option<String>,
    pub sidebar_open: bool,
    pub sidebar_width: Option<f32>,
    /// Machines (keys) folded in the session list.
    pub folded: std::collections::BTreeSet<String>,
    pub window_size: Option<(f32, f32)>,
    pub files: FilesState,
    pub previews: Vec<SavedPreview>,
    /// Where the panels sit; None in a state from before docks (or one this build can't read).
    #[serde(deserialize_with = "lenient_docks")]
    pub docks: Option<crate::dock::Docks>,
}

impl Default for FontSettings {
    fn default() -> Self {
        let fallbacks: &[&str] = if cfg!(target_os = "macos") {
            &["Apple Color Emoji", "Symbols Nerd Font Mono", "PingFang SC"]
        } else {
            &["Noto Color Emoji", "Symbols Nerd Font Mono", "Noto Sans Mono CJK SC"]
        };
        Self { family: None, size: None, fallbacks: fallbacks.iter().map(|s| s.to_string()).collect() }
    }
}

/// A `docks` value that can't be read is dropped, not the whole state.
fn lenient_docks<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<crate::dock::Docks>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self { machine: None, session: None, sidebar_open: true, sidebar_width: None, folded: Default::default(), window_size: None, files: FilesState::default(), previews: Vec::new(), docks: None }
    }
}

const SETTINGS: &str = "settings.json";
const STATE: &str = "state.json";

/// Where the files live: $XDG_CONFIG_HOME/rexa-desktop, else the platform's config folder
/// under $HOME.
pub fn config_dir(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let nonempty = |k: &str| get(k).filter(|v| !v.is_empty());
    if let Some(x) = nonempty("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(x).join("rexa-desktop"));
    }
    let home = PathBuf::from(nonempty("HOME")?);
    Some(if cfg!(target_os = "macos") {
        home.join("Library/Application Support/rexa-desktop")
    } else {
        home.join(".config/rexa-desktop")
    })
}

/// Where downloads go: the setting, else ~/Downloads.
pub fn download_dir(s: &Settings, get: impl Fn(&str) -> Option<String>) -> Option<String> {
    match s.download_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => Some(d.to_string()),
        None => get("HOME").filter(|h| !h.is_empty()).map(|h| format!("{h}/Downloads")),
    }
}

/// Where in-place saves keep the old contents: the user's cache folder, rexa-desktop/backups.
pub fn backup_dir(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    cache_dir(get).map(|d| d.join("backups"))
}

/// Where other machines' files go to be opened in this computer's apps.
pub fn open_dir(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    cache_dir(get).map(|d| d.join("open"))
}

fn cache_dir(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let nonempty = |k: &str| get(k).filter(|v| !v.is_empty());
    let cache = match nonempty("XDG_CACHE_HOME") {
        Some(c) => PathBuf::from(c),
        None => {
            let home = PathBuf::from(nonempty("HOME")?);
            if cfg!(target_os = "macos") { home.join("Library/Caches") } else { home.join(".cache") }
        }
    };
    Some(cache.join("rexa-desktop"))
}

/// The settings, or the defaults with the reason when the file can't be used. A missing file
/// is not a problem.
pub fn load_settings(dir: &Path) -> (Settings, Option<String>) {
    match fs::read(dir.join(SETTINGS)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Settings::default(), None),
        Err(e) => (Settings::default(), Some(e.to_string())),
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(s) => (s, None),
            Err(e) => (Settings::default(), Some(e.to_string())),
        },
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Saves the settings. An existing file that isn't valid settings is the user's: it is only
/// replaced with \`replace_broken\`, and then kept as settings.json.bak.
pub fn save_settings(dir: &Path, s: &Settings, replace_broken: bool) -> io::Result<()> {
    let path = dir.join(SETTINGS);
    if let Ok(old) = fs::read(&path)
        && serde_json::from_slice::<Settings>(&old).is_err()
    {
        if !replace_broken {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "settings.json is not valid; not replacing it"));
        }
        fs::rename(&path, dir.join("settings.json.bak"))?;
    }
    let mut bytes = serde_json::to_vec_pretty(s).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write_atomic(&path, &bytes)
}

/// The saved workspace; anything unreadable is the default.
pub fn load_state(dir: &Path) -> WorkspaceState {
    fs::read(dir.join(STATE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save_state(dir: &Path, s: &WorkspaceState) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(s).map_err(io::Error::other)?;
    write_atomic(&dir.join(STATE), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_opacity_is_clamped_and_lenient() {
        let s = |j: &str| serde_json::from_str::<Settings>(j).unwrap();
        assert_eq!(s("{}").opacity(), 1.0);
        assert!(!s("{}").window_blur);
        assert_eq!(s(r#"{"window_opacity": 85}"#).opacity(), 0.85);
        assert_eq!(s(r#"{"window_opacity": 30}"#).opacity(), 0.6);
        assert_eq!(s(r#"{"window_opacity": 150}"#).opacity(), 1.0);
        assert_eq!(s(r#"{"window_opacity": 85.5}"#).opacity(), 1.0);
        let bad = s(r#"{"window_opacity": "x", "theme": "Nord"}"#);
        assert_eq!((bad.opacity(), bad.theme.as_deref()), (1.0, Some("Nord")));
        assert!(s(r#"{"window_blur": true}"#).window_blur);
        // Defaults aren't written.
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("window_"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rexa-desktop-cfg-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_bad_shortcut_value_keeps_the_rest() {
        let s: Settings = serde_json::from_str(r#"{"language": "zh", "shortcuts": {"bindings": {"zoom": null, "new_tab": "ctrl-alt-t", "split_right": 5}}}"#).unwrap();
        assert_eq!(s.language, Language::Zh);
        assert_eq!(s.shortcuts.bindings.get("new_tab").map(String::as_str), Some("ctrl-alt-t"));
        assert_eq!(s.shortcuts.bindings.get("zoom").map(String::as_str), Some("null"));
        assert_eq!(s.shortcuts.bindings.get("split_right").map(String::as_str), Some("5"));
        let s: Settings = serde_json::from_str(r#"{"language": "zh", "shortcuts": {"prefix": 7}}"#).unwrap();
        assert_eq!(s.language, Language::Zh);
        assert_eq!(s.shortcuts.prefix.as_deref(), Some("7"));
    }

    #[test]
    fn settings_round_trip() {
        let d = tmp("round");
        let s = Settings {
            language: Language::Zh,
            machines: vec![MachineConfig { name: "dev".into(), endpoint: "ssh://dev".into() }],
            font: FontSettings { family: Some("Iosevka".into()), size: Some(15.0), fallbacks: vec!["Noto Color Emoji".into()] },
            shown_hosts: vec![ShownHosts { server: "local".into(), hosts: vec!["studio".into()] }],
            download_dir: Some("/data/in".into()),
            shortcuts: ShortcutSettings { prefix: Some("ctrl-a".into()), bindings: [("zoom".to_string(), String::new())].into() },
            open_files: crate::open_rules::OpenRules { text: true, images: true, also: vec!["pdf".into()], never: vec!["log".into()] },
            window_opacity: Some(90),
            window_blur: true,
            option_types: true,
            theme: Some("Nord".into()),
            icon: Some("/home/me/icon.png".into()),
        };
        save_settings(&d, &s, false).unwrap();
        assert_eq!(load_settings(&d), (s, None));
    }

    #[test]
    fn bad_open_rules_keep_the_rest() {
        let s: Settings = serde_json::from_str(r#"{"theme": "Nord", "open_files": {"text": "no"}}"#).unwrap();
        assert_eq!((s.theme.as_deref(), s.open_files), (Some("Nord"), Default::default()));
        let s: Settings = serde_json::from_str(r#"{"open_files": {"images": true}}"#).unwrap();
        assert!(s.open_files.text && s.open_files.images);
        assert!(!serde_json::to_string(&Settings::default()).unwrap().contains("open_files"));
    }

    #[test]
    fn folded_machines_round_trip() {
        let d = tmp("folded");
        let s = WorkspaceState { folded: ["mac".to_string()].into(), ..Default::default() };
        save_state(&d, &s).unwrap();
        assert_eq!(load_state(&d).folded, s.folded);
        // A state from before folding.
        assert!(serde_json::from_str::<WorkspaceState>("{}").unwrap().folded.is_empty());
    }

    #[test]
    fn missing_file_is_defaults() {
        let d = tmp("missing");
        assert_eq!(load_settings(&d), (Settings::default(), None));
        assert!(load_state(&d).sidebar_open);
        assert!(!Settings::default().font.fallbacks.is_empty());
    }

    #[test]
    fn broken_file_is_kept() {
        let d = tmp("broken");
        let bad = br#"{"language": 5"#;
        fs::write(d.join("settings.json"), bad).unwrap();
        let (s, why) = load_settings(&d);
        assert_eq!(s, Settings::default());
        assert!(why.is_some());
        assert!(save_settings(&d, &s, false).is_err());
        assert_eq!(fs::read(d.join("settings.json")).unwrap(), bad);
        save_settings(&d, &s, true).unwrap();
        assert_eq!(fs::read(d.join("settings.json.bak")).unwrap(), bad);
        assert_eq!(load_settings(&d), (s, None));
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let d = tmp("unknown");
        fs::write(d.join("settings.json"), r#"{"language":"zh","extra":1}"#).unwrap();
        let (s, why) = load_settings(&d);
        assert_eq!(s.language, Language::Zh);
        assert_eq!(why, None);
    }

    #[test]
    fn no_tmp_left_behind() {
        let d = tmp("tmpfiles");
        save_settings(&d, &Settings::default(), false).unwrap();
        save_state(&d, &WorkspaceState { machine: Some("local".into()), session: Some("s1".into()), ..Default::default() }).unwrap();
        let names: Vec<String> = fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        assert_eq!(load_state(&d).session.as_deref(), Some("s1"));
    }

    #[test]
    fn files_state_round_trip() {
        let d = tmp("filesstate");
        let s = WorkspaceState {
            files: FilesState { open: true, pinned: Some(("m:dev".into(), "/srv/app".into())), show_hidden: true },
            previews: vec![SavedPreview { machine: "local".into(), path: "/etc/hosts".into(), source: "local".into() }],
            docks: Some(crate::dock::Docks::default()),
            ..Default::default()
        };
        save_state(&d, &s).unwrap();
        assert_eq!(load_state(&d), s);
        // An old state file without them loads with the panel closed.
        fs::write(d.join("state.json"), r#"{"machine":"local"}"#).unwrap();
        assert_eq!(load_state(&d).files, FilesState::default());
    }

    #[test]
    fn state_with_bad_file_is_default() {
        let d = tmp("badstate");
        fs::write(d.join("state.json"), "nonsense").unwrap();
        assert_eq!(load_state(&d), WorkspaceState::default());
    }

    #[test]
    fn a_bad_docks_entry_keeps_the_rest_of_the_state() {
        let json = r#"{"machine": "m:dev", "session": "s1", "docks": {"panels": [{"panel": "minimap", "side": "up"}]}, "files": {"open": true}}"#;
        let s: WorkspaceState = serde_json::from_str(json).unwrap();
        assert_eq!(s.machine.as_deref(), Some("m:dev"));
        assert!(s.files.open);
        let s: WorkspaceState = serde_json::from_str(r#"{"machine": "m", "docks": 42}"#).unwrap();
        assert_eq!((s.machine.as_deref(), s.docks), (Some("m"), None));
    }

    #[test]
    fn download_dir_default_and_setting() {
        let env = |k: &str| (k == "HOME").then(|| "/h".to_string());
        assert_eq!(download_dir(&Settings::default(), env), Some("/h/Downloads".into()));
        let s = Settings { download_dir: Some("/data/in".into()), ..Default::default() };
        assert_eq!(download_dir(&s, env), Some("/data/in".into()));
        let blank = Settings { download_dir: Some("  ".into()), ..Default::default() };
        assert_eq!(download_dir(&blank, env), Some("/h/Downloads".into()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn backup_dir_in_the_cache() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert_eq!(backup_dir(env(&[("XDG_CACHE_HOME", "/c"), ("HOME", "/h")])), Some(PathBuf::from("/c/rexa-desktop/backups")));
        assert_eq!(backup_dir(env(&[("HOME", "/h")])), Some(PathBuf::from("/h/.cache/rexa-desktop/backups")));
        assert_eq!(backup_dir(env(&[])), None);
        assert_eq!(open_dir(env(&[("HOME", "/h")])), Some(PathBuf::from("/h/.cache/rexa-desktop/open")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn config_dir_prefers_xdg() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert_eq!(config_dir(env(&[("XDG_CONFIG_HOME", "/x"), ("HOME", "/h")])), Some(PathBuf::from("/x/rexa-desktop")));
        assert_eq!(config_dir(env(&[("HOME", "/h")])), Some(PathBuf::from("/h/.config/rexa-desktop")));
        assert_eq!(config_dir(env(&[("XDG_CONFIG_HOME", ""), ("HOME", "/h")])), Some(PathBuf::from("/h/.config/rexa-desktop")));
        assert_eq!(config_dir(env(&[])), None);
    }
}
