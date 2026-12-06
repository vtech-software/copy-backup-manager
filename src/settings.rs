//! App-wide settings, saved to %APPDATA%\CopyBackupManager\settings.json.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];
    pub fn label(self) -> &'static str {
        match self {
            Theme::System => "Follow Windows",
            Theme::Light => "Light",
            Theme::Dark => "Dark",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// Interface zoom, 1.0 = 100 %.
    pub ui_scale: f32,
    /// Text size multiplier, 1.0 = 100 %. Fonts, checkboxes, buttons and panels follow it.
    pub text_scale: f32,
    /// Page that was open when the app closed ("jobs", "presets", "history", "settings").
    pub last_view: String,
    /// Job that was selected when the app closed.
    pub last_job_id: Option<u64>,
    /// Used as the target for new jobs when not empty.
    pub default_target: String,
    /// "+ New job" opens the step-by-step wizard (otherwise it adds a job straight to the dashboard).
    pub open_wizard_for_new: bool,
    /// Ask before running a Mirror job for real.
    pub confirm_mirror: bool,
    /// Stop Windows from sleeping while a job runs.
    pub keep_awake: bool,
    /// Do a quick listing pass first so the progress bar can show a percentage.
    pub precount: bool,
    /// How many runs to keep in each job's history.
    pub history_limit: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            ui_scale: 1.0,
            text_scale: 1.0,
            last_view: "jobs".into(),
            last_job_id: None,
            default_target: String::new(),
            open_wizard_for_new: true,
            confirm_mirror: true,
            keep_awake: true,
            precount: true,
            history_limit: 25,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, s).map_err(|e| e.to_string())
    }
}

/// %APPDATA%\CopyBackupManager (or the current folder if APPDATA isn't set).
pub fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("CopyBackupManager")
}

/// True when Windows is set to dark mode for apps.
pub fn windows_prefers_dark() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
                "/v",
                "AppsUseLightTheme",
            ])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output();
        if let Ok(out) = out {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(line) = text.lines().find(|l| l.contains("AppsUseLightTheme")) {
                return line.split_whitespace().last() == Some("0x0");
            }
        }
    }
    false
}

/// Keep the PC awake while the calling thread runs a job (Windows only).
pub fn keep_awake(on: bool) {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn SetThreadExecutionState(flags: u32) -> u32;
        }
        const ES_CONTINUOUS: u32 = 0x8000_0000;
        const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
        let flags = if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        // SAFETY: plain Win32 call with constant flags; no pointers involved.
        unsafe {
            SetThreadExecutionState(flags);
        }
    }
    #[cfg(not(windows))]
    let _ = on;
}
