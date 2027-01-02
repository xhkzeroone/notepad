//! User preferences (font, language, …), shared by all windows. Word wrap, line numbers,
//! status bar and zoom are what a new tab starts with: each tab keeps its own.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Font family name (fontconfig); empty = system monospace.
    pub font_family: String,
    pub font_size: f32,
    /// Zoom in percent.
    pub zoom: u32,
    pub word_wrap: bool,
    pub status_bar: bool,
    /// Language code; empty = from the environment.
    pub language: String,
    /// Seconds between two backups of unsaved tabs (Notepad++ "periodic backup", default 7).
    pub backup_interval: u64,
    pub line_numbers: bool,
    /// Background and text of the editor (sRGB); `None` = the theme's.
    pub bg: Option<[u8; 3]>,
    pub fg: Option<[u8; 3]>,
    /// What the next comparison ignores, and whether it shows only the differences.
    pub compare: crate::textdiff::Options,
    pub compare_fold: bool,
    /// Smart highlight: the other places of the selected word are tinted.
    pub smart_highlight: bool,
    /// The minimap beside the scroll bar.
    pub minimap: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            font_family: String::new(),
            font_size: 14.0,
            zoom: 100,
            word_wrap: true,
            status_bar: true,
            language: String::new(),
            backup_interval: 7,
            line_numbers: false,
            bg: None,
            fg: None,
            compare: Default::default(),
            compare_fold: false,
            smart_highlight: true,
            minimap: false,
        }
    }
}

fn path() -> PathBuf {
    w11ui::xdg::config_home()
        .join("w11notepad")
        .join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read(path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = crate::doc::write_atomic(&p, s.as_bytes());
        }
    }

    pub fn backup_every(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.backup_interval.clamp(1, 3600))
    }

    /// Text size at `zoom` percent (the zoom of a tab).
    pub fn font_px(&self, zoom: u32) -> f32 {
        (self.font_size * zoom as f32 / 100.0).clamp(4.0, 400.0)
    }
}

pub const ZOOM_STEPS: [u32; 17] = [
    10, 25, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500,
];

pub fn zoom_step(z: u32, up: bool) -> u32 {
    if up {
        ZOOM_STEPS.iter().copied().find(|&s| s > z).unwrap_or(500)
    } else {
        ZOOM_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&s| s < z)
            .unwrap_or(10)
    }
}

pub fn init_language(s: &Settings) {
    let codes: Vec<&str> = w11ui::i18n::LANGUAGES.iter().map(|(c, _)| *c).collect();
    let lang = if codes.contains(&s.language.as_str()) {
        s.language.clone()
    } else {
        w11ui::i18n::detect(&codes)
    };
    w11ui::i18n::set(&lang);
}

/// Font families known to fontconfig, sorted, without duplicates.
pub fn font_families() -> Vec<String> {
    let out = std::process::Command::new("fc-list")
        .args([":", "family"])
        .output();
    let mut v: Vec<String> = match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| l.split(',').next())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Err(_) => vec![],
    };
    v.sort_by_key(|s| s.to_lowercase());
    v.dedup();
    v
}

/// The font file fontconfig picks for a family, with its face index.
pub fn font_file(family: &str) -> Option<(PathBuf, u32)> {
    let o = std::process::Command::new("fc-match")
        .args(["-f", "%{file}\n%{index}", family])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&o.stdout).into_owned();
    let mut it = s.lines();
    let file = PathBuf::from(it.next()?);
    let index = it.next().and_then(|i| i.trim().parse().ok()).unwrap_or(0);
    file.exists().then_some((file, index))
}
