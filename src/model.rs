//! Data model: jobs, backup methods, copy engines, options and the built-in presets.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Method {
    Full,
    Incremental,
    Differential,
    Mirror,
    SyntheticFull,
}

impl Method {
    pub const ALL: [Method; 5] = [
        Method::Full,
        Method::Incremental,
        Method::Differential,
        Method::Mirror,
        Method::SyntheticFull,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Method::Full => "Full",
            Method::Incremental => "Incremental",
            Method::Differential => "Differential",
            Method::Mirror => "Mirror",
            Method::SyntheticFull => "Synthetic Full",
        }
    }

    /// Suffix used for dated backup-set folders on the target.
    pub fn tag(self) -> &'static str {
        match self {
            Method::Full => "full",
            Method::Incremental => "inc",
            Method::Differential => "diff",
            Method::Mirror => "mirror",
            Method::SyntheticFull => "synthfull",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Method::Full => "Copies every selected file each run. Slowest and largest, but restore needs only this one set.",
            Method::Incremental => "Copies only files changed since the last backup of any kind (archive bit is cleared). Fast and small; restore needs the full plus every incremental in order.",
            Method::Differential => "Copies all files changed since the last full (archive bit is left set). Grows over time; restore needs the full plus the latest differential.",
            Method::Mirror => "Makes the target an exact replica of the source. Files deleted from the source are DELETED from the target too.",
            Method::SyntheticFull => "Builds a new full set on the target by merging the last full with the incrementals after it. The source is not read.",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Engine {
    Auto,
    Robocopy,
    Xcopy,
    BuiltIn,
}

impl Engine {
    pub const ALL: [Engine; 4] = [
        Engine::Auto,
        Engine::Robocopy,
        Engine::Xcopy,
        Engine::BuiltIn,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Engine::Auto => "Auto (recommended)",
            Engine::Robocopy => "Robocopy",
            Engine::Xcopy => "Xcopy",
            Engine::BuiltIn => "Built-in (Rust)",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Options {
    pub include_empty_dirs: bool,
    pub copy_attrs_timestamps: bool,
    pub copy_permissions: bool,
    pub copy_dir_timestamps: bool,
    pub restartable: bool,
    pub backup_mode: bool,
    pub skip_junctions: bool,
    pub unbuffered: bool,
    pub threads: u32,
    pub retries: u32,
    pub wait_secs: u32,
    /// Space-separated file patterns to include, e.g. "*.docx *.xlsx". Empty = all files.
    pub include_patterns: String,
    /// Space-separated file patterns to skip, e.g. "*.tmp ~$*".
    pub exclude_files: String,
    /// Top-level source folder names to skip (unticked in the source tree).
    pub exclude_dirs: Vec<String>,
    /// Put Full/Incremental/Differential runs in their own dated folder on the target.
    pub dated_subfolders: bool,
    /// After a successful Full, clear the archive bit on the source so the
    /// next Incremental/Differential only picks up new changes.
    pub reset_archive_after_full: bool,
    pub write_log: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            include_empty_dirs: true,
            copy_attrs_timestamps: true,
            copy_permissions: false,
            copy_dir_timestamps: true,
            restartable: true,
            backup_mode: false,
            skip_junctions: true,
            unbuffered: false,
            threads: 16,
            retries: 2,
            wait_secs: 5,
            include_patterns: String::new(),
            exclude_files: String::new(),
            exclude_dirs: Vec::new(),
            dated_subfolders: true,
            reset_archive_after_full: true,
            write_log: true,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct RunRecord {
    pub when: String,
    pub method: Method,
    pub dry_run: bool,
    pub ok: bool,
    pub summary: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub source: String,
    pub target: String,
    pub method: Method,
    pub engine: Engine,
    /// Id of the preset this job was started from, if any.
    pub preset: Option<String>,
    pub opts: Options,
    #[serde(default)]
    pub runs: Vec<RunRecord>,
    #[serde(default)]
    pub schedule: Schedule,
}

impl Job {
    pub fn from_preset(id: u64, p: &Preset) -> Self {
        Self {
            id,
            name: p.name.to_string(),
            source: String::new(),
            target: String::new(),
            method: p.method,
            engine: p.engine,
            preset: Some(p.id.to_string()),
            opts: p.opts.clone(),
            runs: Vec::new(),
            schedule: Schedule::default(),
        }
    }

    /// True when the job's method/engine/options differ from its preset.
    pub fn differs_from(&self, p: &Preset) -> bool {
        self.method != p.method || self.engine != p.engine || self.opts != p.opts
    }

    pub fn apply_preset(&mut self, p: &Preset) {
        self.method = p.method;
        self.engine = p.engine;
        self.opts = p.opts.clone();
        self.preset = Some(p.id.to_string());
    }
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub method: Method,
    pub engine: Engine,
    pub opts: Options,
}

/// The hard-coded presets. Users can start from any of these and change any part.
pub fn presets() -> Vec<Preset> {
    let base = Options::default();
    vec![
        Preset {
            id: "full",
            name: "Full backup",
            description: "Everything, every run, into a dated folder. Clears archive bits so later incrementals start clean.",
            method: Method::Full,
            engine: Engine::Auto,
            opts: base.clone(),
        },
        Preset {
            id: "nightly-inc",
            name: "Nightly incremental",
            description: "Only what changed since the last backup. Typical for daily runs after a weekly full.",
            method: Method::Incremental,
            engine: Engine::Auto,
            opts: Options {
                exclude_files: "*.tmp ~$* Thumbs.db".into(),
                ..base.clone()
            },
        },
        Preset {
            id: "weekly-diff",
            name: "Weekly differential",
            description: "Everything changed since the last full. Restore needs just the full plus the newest differential.",
            method: Method::Differential,
            engine: Engine::Auto,
            opts: Options {
                exclude_files: "*.tmp ~$* Thumbs.db".into(),
                ..base.clone()
            },
        },
        Preset {
            id: "mirror",
            name: "Mirror (exact replica)",
            description: "Target becomes an exact copy of the source. Deletions on the source are mirrored.",
            method: Method::Mirror,
            engine: Engine::Auto,
            opts: Options {
                dated_subfolders: false,
                reset_archive_after_full: false,
                ..base.clone()
            },
        },
        Preset {
            id: "synthetic",
            name: "Synthetic full (consolidate)",
            description: "Merge the last full and its incrementals into a fresh full set on the target, without reading the source.",
            method: Method::SyntheticFull,
            engine: Engine::BuiltIn,
            opts: base.clone(),
        },
        Preset {
            id: "bulk-move",
            name: "Fast bulk copy (large files)",
            description: "One-off copy of a big tree: 32 threads, unbuffered I/O for large files, no dated folder.",
            method: Method::Full,
            engine: Engine::Robocopy,
            opts: Options {
                threads: 32,
                unbuffered: true,
                dated_subfolders: false,
                reset_archive_after_full: false,
                ..base.clone()
            },
        },
        Preset {
            id: "migration",
            name: "Server migration (with permissions)",
            description: "Copies NTFS permissions and uses backup mode for locked or protected files. Run as administrator.",
            method: Method::Mirror,
            engine: Engine::Robocopy,
            opts: Options {
                copy_permissions: true,
                backup_mode: true,
                dated_subfolders: false,
                reset_archive_after_full: false,
                retries: 5,
                wait_secs: 10,
                ..base
            },
        },
    ]
}

pub const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ScheduleKind {
    #[default]
    Manual,
    Daily,
    Weekly,
}

impl ScheduleKind {
    pub const ALL: [ScheduleKind; 3] = [
        ScheduleKind::Manual,
        ScheduleKind::Daily,
        ScheduleKind::Weekly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ScheduleKind::Manual => "Manual (run when I click Run now)",
            ScheduleKind::Daily => "Daily",
            ScheduleKind::Weekly => "Weekly",
        }
    }
}

/// When a job should run. Saved with the job; Task Scheduler registration comes in a later version.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Schedule {
    pub kind: ScheduleKind,
    /// 24-hour "HH:MM".
    pub time: String,
    /// Index into WEEKDAYS (0 = Monday).
    pub weekday: usize,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            kind: ScheduleKind::Manual,
            time: "02:00".into(),
            weekday: 5,
        }
    }
}

impl Schedule {
    pub fn describe(&self) -> String {
        match self.kind {
            ScheduleKind::Manual => "Manual".into(),
            ScheduleKind::Daily => format!("Daily {}", self.time),
            ScheduleKind::Weekly => {
                format!("Weekly {} {}", WEEKDAYS[self.weekday.min(6)], self.time)
            }
        }
    }
}
