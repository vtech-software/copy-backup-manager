//! Layout B + C: the job-manager dashboard (nav rail | job list | job editor | engine panel)
//! is the main window; a step-by-step wizard creates new jobs and edits existing ones.

use crate::model::{
    presets, Engine, Job, Method, Options, Preset, RunRecord, ScheduleKind, WEEKDAYS,
};
use crate::plan;
use crate::runner::{self, Runner};
use crate::settings::{self, Settings, Theme};
use eframe::egui::{self, Align2, Color32, RichText, Stroke};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const ACCENT: Color32 = Color32::from_rgb(37, 99, 235);
const DARK: Color32 = Color32::from_rgb(31, 41, 55);

/// Red used for destructive buttons (white text on it reads well in both themes).
const DANGER: Color32 = Color32::from_rgb(185, 28, 28);

// ---- Theme-aware colours: these switch between light and dark mode. ----
static DARK_UI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Current text size multiplier (f32 bits), so free functions can scale fixed sizes.
static TEXT_SCALE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000); // 1.0

fn ts() -> f32 {
    f32::from_bits(TEXT_SCALE.load(std::sync::atomic::Ordering::Relaxed))
}
/// Scale a fixed size (font size, button height, panel width) by the text size setting.
fn fs(x: f32) -> f32 {
    x * ts()
}

fn set_dark_palette(dark: bool) {
    DARK_UI.store(dark, std::sync::atomic::Ordering::Relaxed);
}
fn pick(light: (u8, u8, u8), dark: (u8, u8, u8)) -> Color32 {
    let (r, g, b) = if DARK_UI.load(std::sync::atomic::Ordering::Relaxed) {
        dark
    } else {
        light
    };
    Color32::from_rgb(r, g, b)
}
fn muted() -> Color32 {
    pick((75, 85, 99), (160, 168, 180))
}
fn ok_c() -> Color32 {
    pick((21, 128, 61), (74, 222, 128))
}
fn warn_c() -> Color32 {
    pick((180, 83, 9), (251, 191, 36))
}
fn bad_c() -> Color32 {
    pick((185, 28, 28), (248, 113, 113))
}
fn sel_bg() -> Color32 {
    pick((239, 246, 255), (30, 41, 72))
}
fn border() -> Color32 {
    pick((214, 219, 227), (70, 78, 92))
}
fn card_bg() -> Color32 {
    pick((255, 255, 255), (36, 40, 48))
}
fn seg_bg() -> Color32 {
    pick((229, 231, 235), (50, 56, 68))
}
fn body_text() -> Color32 {
    pick((55, 65, 81), (215, 220, 228))
}
fn accent_text() -> Color32 {
    pick((37, 99, 235), (125, 170, 255))
}

#[derive(PartialEq, Clone, Copy)]
enum View {
    Jobs,
    Presets,
    History,
    Settings,
}

#[derive(Serialize, Deserialize, Default)]
struct Store {
    next_id: u64,
    jobs: Vec<Job>,
}

/// Cached one-level folder listing for the source/target panes.
#[derive(Default)]
struct DirCache {
    path: String,
    entries: Vec<String>,
    error: Option<String>,
}

impl DirCache {
    fn ensure(&mut self, p: &str) {
        if self.path != p {
            self.load(p);
        }
    }
    fn load(&mut self, p: &str) {
        self.path = p.to_string();
        self.entries.clear();
        self.error = None;
        let n = plan::norm(p);
        if n.is_empty() {
            return;
        }
        match fs::read_dir(&n) {
            Ok(rd) => {
                self.entries = rd
                    .filter_map(Result::ok)
                    .filter(|e| e.path().is_dir())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                self.entries.sort_by_key(|s| s.to_lowercase());
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
}

enum EditorAction {
    None,
    Run { dry: bool },
    Stop,
    EditInWizard,
}

const STEPS: [&str; 6] = [
    "Start from a preset",
    "Source & target",
    "Backup method",
    "Options & filters",
    "Schedule",
    "Review & run",
];

struct Wizard {
    step: usize,
    draft: Job,
    /// true = editing an existing job (same id), false = creating a new one.
    editing: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum WizardEnd {
    Cancel,
    Save,
    SaveRun { dry: bool },
    Advanced,
}

pub struct App {
    jobs: Vec<Job>,
    next_id: u64,
    selected: usize,
    view: View,
    presets: Vec<Preset>,
    runner: Option<Runner>,
    wizard: Option<Wizard>,
    src_cache: DirCache,
    dst_cache: DirCache,
    confirm_mirror: Option<bool>,
    confirm_delete: bool,
    status: String,
    store_path: PathBuf,
    last_saved: String,
    settings: Settings,
    settings_saved: Settings,
    settings_path: PathBuf,
    /// Windows' own dark-mode setting, read at start-up and when "Follow Windows" is picked.
    system_dark: bool,
    /// (dark, zoom, text size) currently applied to egui.
    applied: Option<(bool, f32, f32)>,
    /// Slider value while dragging, so the window doesn't rescale under the mouse.
    scale_draft: f32,
    /// Text size slider value while dragging.
    text_draft: f32,
    /// V-tech Software logo, shown bottom-right and on the Settings page.
    logo: Option<egui::TextureHandle>,
    /// Last window title sent, so the title is only updated when it changes.
    title: String,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut style = (*cc.egui_ctx.style()).clone();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        {
            use egui::{FontId, TextStyle};
            style.text_styles = [
                (TextStyle::Small, FontId::proportional(12.5)),
                (TextStyle::Body, FontId::proportional(14.5)),
                (TextStyle::Button, FontId::proportional(14.5)),
                (TextStyle::Heading, FontId::proportional(21.0)),
                (TextStyle::Monospace, FontId::monospace(13.0)),
            ]
            .into();
        }
        cc.egui_ctx.set_style(style);
        // Ctrl +/-/0 change the saved text size instead of egui's temporary zoom.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let store_path = settings::data_dir().join("jobs.json");
        let settings_path = settings::data_dir().join("settings.json");
        let loaded_settings = Settings::load(&settings_path);
        let store: Store = fs::read_to_string(&store_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let presets = presets();
        let first_run = store.jobs.is_empty();
        let last_saved = serde_json::to_string_pretty(&store).unwrap_or_default();
        let mut app = Self {
            jobs: store.jobs,
            next_id: store.next_id.max(1),
            selected: 0,
            view: View::Jobs,
            presets,
            runner: None,
            wizard: None,
            src_cache: DirCache::default(),
            dst_cache: DirCache::default(),
            confirm_mirror: None,
            confirm_delete: false,
            status: "Ready".into(),
            store_path,
            last_saved,
            settings_saved: loaded_settings.clone(),
            scale_draft: loaded_settings.ui_scale,
            text_draft: loaded_settings.text_scale,
            settings: loaded_settings,
            settings_path,
            system_dark: settings::windows_prefers_dark(),
            applied: None,
            logo: load_logo(&cc.egui_ctx),
            title: String::new(),
        };
        app.apply_settings(&cc.egui_ctx);
        // Come back to the page and job that were open last time.
        app.view = match app.settings.last_view.as_str() {
            "presets" => View::Presets,
            "history" => View::History,
            "settings" => View::Settings,
            _ => View::Jobs,
        };
        if let Some(id) = app.settings.last_job_id {
            if let Some(i) = app.jobs.iter().position(|j| j.id == id) {
                app.selected = i;
            }
        }
        if first_run {
            // No jobs yet: greet the user with the wizard.
            app.open_wizard(1, 0);
        }
        app
    }

    fn is_running(&self) -> bool {
        self.runner.as_ref().is_some_and(|r| r.is_running())
    }

    fn autosave(&mut self) {
        let store = Store {
            next_id: self.next_id,
            jobs: self.jobs.clone(),
        };
        let s = serde_json::to_string_pretty(&store).unwrap_or_default();
        if s != self.last_saved {
            if let Some(dir) = self.store_path.parent() {
                let _ = fs::create_dir_all(dir);
            }
            match fs::write(&self.store_path, &s) {
                Ok(_) => self.last_saved = s,
                Err(e) => self.status = format!("Could not save jobs: {e}"),
            }
        }
    }

    /// Start the wizard for a new job based on a preset, at the given step.
    fn open_wizard(&mut self, preset_idx: usize, step: usize) {
        let mut j = Job::from_preset(self.next_id, &self.presets[preset_idx]);
        j.name = format!("New job {}", self.next_id);
        if !self.settings.default_target.trim().is_empty() {
            j.target = self.settings.default_target.clone();
        }
        self.next_id += 1;
        self.wizard = Some(Wizard {
            step,
            draft: j,
            editing: false,
        });
    }

    fn edit_in_wizard(&mut self) {
        if let Some(j) = self.jobs.get(self.selected) {
            self.wizard = Some(Wizard {
                step: 1,
                draft: j.clone(),
                editing: true,
            });
        }
    }

    fn finish_wizard(&mut self, ctx: &egui::Context, end: WizardEnd) {
        let Some(w) = self.wizard.take() else { return };
        if end == WizardEnd::Cancel {
            if self.jobs.is_empty() {
                // Keep at least one job so the dashboard has something to show.
                self.jobs.push(w.draft);
            }
            self.status = "Wizard closed without saving".into();
            return;
        }
        if w.editing {
            if let Some(i) = self.jobs.iter().position(|j| j.id == w.draft.id) {
                self.jobs[i] = w.draft;
                self.selected = i;
            }
        } else {
            self.jobs.push(w.draft);
            self.selected = self.jobs.len() - 1;
        }
        self.view = View::Jobs;
        self.status = format!("Saved job \"{}\"", self.jobs[self.selected].name);
        if let WizardEnd::SaveRun { dry } = end {
            self.request_run(ctx, dry);
        }
    }

    /// Run the selected job, asking first if it's a real mirror run.
    fn request_run(&mut self, ctx: &egui::Context, dry: bool) {
        if self.settings.confirm_mirror && self.jobs[self.selected].method == Method::Mirror && !dry
        {
            self.confirm_mirror = Some(dry);
        } else {
            self.start_run(ctx, dry);
        }
    }

    fn start_run(&mut self, ctx: &egui::Context, dry: bool) {
        if self.is_running() {
            return;
        }
        let job = &self.jobs[self.selected];
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M").to_string();
        match plan::build_plan(job, dry, &stamp) {
            Ok(p) => {
                self.status = format!(
                    "Running {}{}",
                    job.name,
                    if dry { " (dry run)" } else { "" }
                );
                self.runner = Some(runner::start(
                    p,
                    job.id,
                    job.name.clone(),
                    job.method,
                    dry,
                    self.settings.keep_awake,
                    self.settings.precount,
                    ctx.clone(),
                ));
            }
            Err(e) => self.status = e,
        }
    }

    fn poll_runner(&mut self) {
        let Some(r) = self.runner.as_mut() else {
            return;
        };
        if let Some((ok, summary)) = r.poll() {
            let rec = RunRecord {
                when: r.started.clone(),
                method: r.method,
                dry_run: r.dry,
                ok,
                summary: summary.clone(),
            };
            self.status = format!("{}: {}", r.job_name, summary);
            if let Some(job) = self.jobs.iter_mut().find(|j| j.id == r.job_id) {
                job.runs.insert(0, rec);
                job.runs.truncate(self.settings.history_limit.max(1));
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let (bigger, smaller, reset) = ctx.input(|i| {
            let c = i.modifiers.command;
            (
                c && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                c && i.key_pressed(egui::Key::Minus),
                c && i.key_pressed(egui::Key::Num0),
            )
        });
        if bigger {
            self.bump_text(0.1);
        } else if smaller {
            self.bump_text(-0.1);
        } else if reset {
            self.set_text(1.0);
        }
        self.apply_settings(ctx);
        if self.is_running() {
            // Keep the elapsed time and speed ticking even when no new output arrives.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        self.update_title(ctx);
        self.poll_runner();
        if self.selected >= self.jobs.len() {
            self.selected = self.jobs.len().saturating_sub(1);
        }

        status_bar(ctx, self);
        if self.wizard.is_some() {
            self.wizard_view(ctx);
        } else {
            if let Some(delta) = nav_rail(ctx, &mut self.view) {
                self.bump_text(delta);
            }
            match self.view {
                View::Jobs => self.jobs_view(ctx),
                View::Presets => self.presets_view(ctx),
                View::History => self.history_view(ctx),
                View::Settings => self.settings_view(ctx),
            }
        }

        self.modals(ctx);
        self.autosave();
        // Remember the open page and selected job for next time.
        let view_key = match self.view {
            View::Jobs => "jobs",
            View::Presets => "presets",
            View::History => "history",
            View::Settings => "settings",
        };
        if self.settings.last_view != view_key {
            self.settings.last_view = view_key.into();
        }
        let job_id = self.jobs.get(self.selected).map(|j| j.id);
        if self.settings.last_job_id != job_id {
            self.settings.last_job_id = job_id;
        }
        if self.settings != self.settings_saved {
            match self.settings.save(&self.settings_path) {
                Ok(()) => self.settings_saved = self.settings.clone(),
                Err(e) => self.status = format!("Could not save settings: {e}"),
            }
        }
    }
}

// ---------------------------------------------------------------- shared chrome

fn status_bar(ctx: &egui::Context, app: &App) {
    use crate::builtin::{fmt_duration, human_bytes};
    let live = app.runner.as_ref().filter(|r| r.is_running());
    let light = Color32::from_rgb(209, 213, 219);
    let dim = Color32::from_rgb(156, 163, 175);
    egui::TopBottomPanel::bottom("status")
        .exact_height(if live.is_some() { fs(60.0) } else { fs(38.0) })
        .frame(
            egui::Frame::none()
                .fill(DARK)
                .inner_margin(egui::Margin::symmetric(14.0, 6.0)),
        )
        .show(ctx, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(logo) = &app.logo {
                    ui.add(
                        egui::Image::new(logo).fit_to_exact_size(egui::vec2(fs(26.0), fs(26.0))),
                    )
                    .on_hover_text("V-tech Software LLC");
                }
                ui.add_space(6.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if let Some(r) = live {
                        // ---- Running: two lines of live activity ----
                        let p = r.progress();
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let phase = if p.phase.is_empty() {
                                    "Working"
                                } else {
                                    p.phase.as_str()
                                };
                                ui.label(
                                    RichText::new(phase)
                                        .strong()
                                        .color(Color32::from_rgb(147, 197, 253)),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{}{}",
                                        r.job_name,
                                        if r.dry { " (dry run)" } else { "" }
                                    ))
                                    .color(Color32::WHITE),
                                );
                                if p.steps > 1 {
                                    ui.label(
                                        RichText::new(format!(
                                            "· step {} of {}",
                                            p.step.max(1),
                                            p.steps
                                        ))
                                        .color(dim),
                                    );
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "· elapsed {}",
                                        fmt_duration(r.elapsed())
                                    ))
                                    .color(dim),
                                );
                                if let Some(eta) = p.eta() {
                                    ui.label(
                                        RichText::new(format!(
                                            "· about {} left",
                                            fmt_duration(eta)
                                        ))
                                        .color(dim),
                                    );
                                }
                                if p.errors > 0 {
                                    let s = if p.errors == 1 { "" } else { "s" };
                                    ui.label(
                                        RichText::new(format!("· {} error{s}", p.errors))
                                            .strong()
                                            .color(Color32::from_rgb(251, 191, 36)),
                                    );
                                }
                            });
                            ui.horizontal(|ui| {
                                let bar = match p.fraction() {
                                    Some(f) => {
                                        egui::ProgressBar::new(f).text(format!("{:.0}%", f * 100.0))
                                    }
                                    None => {
                                        egui::ProgressBar::new(0.0).animate(true).text("working…")
                                    }
                                };
                                ui.add(bar.desired_width(fs(240.0)));
                                let files = match p.files_total {
                                    Some(t) => format!("{} of {} files", p.files_done, t),
                                    None => format!("{} files", p.files_done),
                                };
                                let bytes = match (p.bytes_total, p.bytes_done) {
                                    (Some(t), d) => {
                                        format!(" · {} of {}", human_bytes(d), human_bytes(t))
                                    }
                                    (None, d) if d > 0 => format!(" · {}", human_bytes(d)),
                                    _ => String::new(),
                                };
                                let rate = p
                                    .rate()
                                    .map(|r| format!(" · {}/s", human_bytes(r as u64)))
                                    .unwrap_or_default();
                                ui.label(
                                    RichText::new(format!("{files}{bytes}{rate}")).color(light),
                                );
                                if !p.current.is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&p.current).monospace().color(dim),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&p.current);
                                }
                            });
                        });
                    } else {
                        // ---- Idle: result of the last run, or the latest message ----
                        let (state, col) =
                            match app.runner.as_ref().and_then(|r| r.finished.as_ref()) {
                                Some((true, _)) => ("Done", Color32::from_rgb(134, 239, 172)),
                                Some((false, _)) => ("Stopped", Color32::from_rgb(252, 165, 165)),
                                None => ("Ready", light),
                            };
                        ui.label(RichText::new(state).strong().color(col));
                        let mut msg = app.status.clone();
                        if let Some(r) = app.runner.as_ref().filter(|r| r.finished.is_some()) {
                            msg = format!("{msg} · took {}", fmt_duration(r.elapsed()));
                        }
                        ui.add(egui::Label::new(RichText::new(msg).color(light)).truncate());
                    }
                });
            });
        });
}

/// Left menu. Returns a text-size change if A− / A+ was clicked.
fn nav_rail(ctx: &egui::Context, view: &mut View) -> Option<f32> {
    let mut delta = None;
    egui::SidePanel::left("nav")
        .resizable(false)
        .exact_width(fs(92.0))
        .frame(
            egui::Frame::none()
                .fill(Color32::from_rgb(17, 24, 39))
                .inner_margin(8.0),
        )
        .show(ctx, |ui| {
            ui.add_space(6.0);
            for (v, name) in [
                (View::Jobs, "Jobs"),
                (View::Presets, "Presets"),
                (View::History, "History"),
                (View::Settings, "Settings"),
            ] {
                let sel = *view == v;
                let text = RichText::new(name).color(if sel {
                    Color32::WHITE
                } else {
                    Color32::from_rgb(156, 163, 175)
                });
                let btn = egui::Button::new(text)
                    .fill(if sel { ACCENT } else { Color32::TRANSPARENT })
                    .min_size(egui::vec2(fs(76.0), fs(40.0)));
                if ui.add(btn).clicked() {
                    *view = v;
                }
            }
            // Quick text size buttons at the bottom of the menu.
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let grey = Color32::from_rgb(209, 213, 219);
                    let small = egui::Button::new(RichText::new("A−").size(fs(12.0)).color(grey))
                        .fill(Color32::from_rgb(31, 41, 55))
                        .min_size(egui::vec2(fs(34.0), fs(30.0)));
                    if ui
                        .add(small)
                        .on_hover_text("Smaller text (Ctrl −)")
                        .clicked()
                    {
                        delta = Some(-0.1);
                    }
                    let big =
                        egui::Button::new(RichText::new("A+").size(fs(16.0)).strong().color(grey))
                            .fill(Color32::from_rgb(31, 41, 55))
                            .min_size(egui::vec2(fs(34.0), fs(30.0)));
                    if ui
                        .add(big)
                        .on_hover_text("Larger text (Ctrl +). Ctrl 0 resets.")
                        .clicked()
                    {
                        delta = Some(0.1);
                    }
                });
                ui.label(
                    RichText::new("Text size")
                        .small()
                        .color(Color32::from_rgb(156, 163, 175)),
                );
            });
        });
    delta
}

fn primary_button(ui: &mut egui::Ui, enabled: bool, text: &str) -> bool {
    let b = egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
        .fill(ACCENT)
        .min_size(egui::vec2(fs(120.0), fs(34.0)));
    ui.add_enabled(enabled, b).clicked()
}

/// A clickable card with a highlight when selected.
fn card(ui: &mut egui::Ui, selected: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let frame = egui::Frame::none()
        .fill(if selected { sel_bg() } else { card_bg() })
        .stroke(Stroke::new(
            if selected { 2.0_f32 } else { 1.0_f32 },
            if selected { ACCENT } else { border() },
        ))
        .rounding(8.0)
        .inner_margin(12.0);
    let r = frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        })
        .response;
    ui.add_space(6.0);
    r.interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn browse(path: &mut String) {
    let mut dlg = rfd::FileDialog::new();
    let cur = plan::norm(path);
    if !cur.is_empty() && Path::new(&cur).exists() {
        dlg = dlg.set_directory(&cur);
    }
    if let Some(p) = dlg.pick_folder() {
        *path = p.to_string_lossy().into_owned();
    }
}

/// Path box + Browse button that always fits the width it's given.
fn path_row(ui: &mut egui::Ui, value: &mut String, hint: &str) {
    let h = ui.spacing().interact_size.y + 6.0;
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), h),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if ui.button("Browse…").clicked() {
                browse(value);
            }
            ui.add(
                egui::TextEdit::singleline(value)
                    .hint_text(hint)
                    .desired_width(ui.available_width()),
            );
        },
    );
}

fn or_dash(s: &str) -> String {
    let n = plan::norm(s);
    if n.is_empty() {
        "—".into()
    } else {
        n
    }
}

fn ratings(m: Method) -> &'static str {
    match m {
        Method::Full => "Run time: longest · Space: most · Restore: one set",
        Method::Incremental => {
            "Run time: shortest · Space: least · Restore: full + every incremental"
        }
        Method::Differential => {
            "Run time: grows · Space: grows · Restore: full + latest differential"
        }
        Method::Mirror => {
            "Run time: short after the first · Space: one copy · Deletes extras on target"
        }
        Method::SyntheticFull => {
            "Run time: no source read · Space: one new full · Restore: one set"
        }
    }
}

// ---------------------------------------------------------------- reusable panes

fn source_pane(ui: &mut egui::Ui, job: &mut Job, cache: &mut DirCache, enabled: bool) {
    cache.ensure(&job.source);
    egui::Frame::group(ui.style())
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Source").strong());
            ui.add_enabled_ui(enabled, |ui| {
                path_row(ui, &mut job.source, "Drive or folder, e.g. D:\\Projects");
            });
            ui.label(
                RichText::new("Untick top-level folders to skip them")
                    .color(muted())
                    .small(),
            );
            egui::ScrollArea::vertical()
                .id_salt("srctree")
                .max_height(fs(170.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(e) = &cache.error {
                        ui.label(RichText::new(e).color(bad_c()).small());
                    }
                    for name in cache.entries.clone() {
                        let mut inc = !job.opts.exclude_dirs.contains(&name);
                        if ui
                            .add_enabled(enabled, egui::Checkbox::new(&mut inc, &name))
                            .changed()
                        {
                            if inc {
                                job.opts.exclude_dirs.retain(|d| d != &name);
                            } else {
                                job.opts.exclude_dirs.push(name.clone());
                            }
                        }
                    }
                });
        });
}

fn target_pane(ui: &mut egui::Ui, job: &mut Job, cache: &mut DirCache, enabled: bool) {
    cache.ensure(&job.target);
    egui::Frame::group(ui.style())
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Target").strong());
            ui.add_enabled_ui(enabled, |ui| {
                path_row(ui, &mut job.target, "Drive or folder, e.g. E:\\Backups");
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Existing folders / backup sets")
                        .color(muted())
                        .small(),
                );
                if ui.small_button("Refresh").clicked() {
                    let p = job.target.clone();
                    cache.load(&p);
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("dsttree")
                .max_height(fs(170.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(e) = &cache.error {
                        ui.label(RichText::new(e).color(bad_c()).small());
                    }
                    for name in &cache.entries {
                        ui.label(RichText::new(name).monospace().size(fs(12.0)));
                    }
                });
        });
}

fn options_section(ui: &mut egui::Ui, o: &mut Options, enabled: bool) {
    ui.add_enabled_ui(enabled, |ui| {
        egui::Frame::group(ui.style())
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Options").strong());
                egui::Grid::new("opts")
                    .num_columns(3)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        ui.checkbox(&mut o.include_empty_dirs, "Include empty subfolders");
                        ui.checkbox(&mut o.copy_attrs_timestamps, "Copy attributes & timestamps");
                        ui.checkbox(&mut o.copy_permissions, "Copy NTFS permissions");
                        ui.end_row();
                        ui.checkbox(&mut o.restartable, "Restartable (resume on failure)");
                        ui.checkbox(&mut o.backup_mode, "Backup mode (needs admin)");
                        ui.checkbox(&mut o.skip_junctions, "Skip junctions / links");
                        ui.end_row();
                        ui.checkbox(&mut o.copy_dir_timestamps, "Keep folder timestamps");
                        ui.checkbox(&mut o.unbuffered, "Unbuffered I/O (large files)");
                        ui.checkbox(&mut o.write_log, "Write log file to target\\_logs");
                        ui.end_row();
                        ui.checkbox(&mut o.dated_subfolders, "Dated folder per run");
                        ui.checkbox(
                            &mut o.reset_archive_after_full,
                            "Clear archive bits after Full",
                        );
                        ui.label("");
                        ui.end_row();
                    });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Threads");
                    ui.add(egui::DragValue::new(&mut o.threads).range(1..=128));
                    ui.add_space(12.0);
                    ui.label("Retries");
                    ui.add(egui::DragValue::new(&mut o.retries).range(0..=1000));
                    ui.add_space(12.0);
                    ui.label("Wait between retries (s)");
                    ui.add(egui::DragValue::new(&mut o.wait_secs).range(0..=3600));
                });
                ui.horizontal(|ui| {
                    ui.label("Only these files");
                    ui.add(
                        egui::TextEdit::singleline(&mut o.include_patterns)
                            .hint_text("all files (e.g. *.docx *.pdf)")
                            .desired_width(fs(220.0)),
                    );
                    ui.label("Skip files");
                    ui.add(
                        egui::TextEdit::singleline(&mut o.exclude_files)
                            .hint_text("e.g. *.tmp ~$*")
                            .desired_width(fs(220.0)),
                    );
                });
            });
    });
}

fn engine_picker(ui: &mut egui::Ui, job: &mut Job, enabled: bool) -> Vec<String> {
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt("engine")
            .selected_text(job.engine.label())
            .width(ui.available_width().min(320.0))
            .show_ui(ui, |ui| {
                for e in Engine::ALL {
                    ui.selectable_value(&mut job.engine, e, e.label());
                }
            });
    });
    let (eng, reason, warns) = plan::resolve_engine(job);
    ui.label(RichText::new(format!("Runs with: {}", eng.label())).color(accent_text()));
    ui.label(RichText::new(reason).color(muted()).small());
    for w in &warns {
        ui.label(
            RichText::new(format!("Warning: {w}"))
                .color(warn_c())
                .small(),
        );
    }
    warns
}

/// Shows the exact command(s) for the job, plus any warnings not already listed in `skip`.
fn command_box(ui: &mut egui::Ui, job: &Job, skip: &[String]) {
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M").to_string();
    let planned = plan::build_plan(job, false, &stamp);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Command").strong());
        if let Ok(p) = &planned {
            if ui.small_button("Copy").clicked() {
                let text = p
                    .steps
                    .iter()
                    .map(plan::display)
                    .collect::<Vec<_>>()
                    .join("\r\n");
                ui.output_mut(|o| o.copied_text = text);
            }
        }
    });
    egui::Frame::none()
        .fill(Color32::from_rgb(17, 24, 39))
        .rounding(6.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match &planned {
                Ok(p) => {
                    for w in p.warnings.iter().filter(|w| !skip.contains(*w)) {
                        ui.label(
                            RichText::new(format!("Warning: {w}"))
                                .color(Color32::from_rgb(251, 191, 36))
                                .small(),
                        );
                    }
                    for s in &p.steps {
                        ui.label(
                            RichText::new(plan::display(s))
                                .monospace()
                                .size(fs(12.5))
                                .color(Color32::from_rgb(209, 250, 229)),
                        );
                    }
                }
                Err(e) => {
                    ui.label(RichText::new(e).color(Color32::from_rgb(251, 191, 36)));
                }
            }
        });
}

// ---------------------------------------------------------------- dashboard (layout C)

impl App {
    fn jobs_view(&mut self, ctx: &egui::Context) {
        let running = self.is_running();
        let mut open_new = false;

        // ---- Job list ----
        egui::SidePanel::left("jobs")
            .resizable(true)
            .default_width(270.0)
            .min_width(220.0)
            .show(ctx, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.heading("Backup jobs");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let b = egui::Button::new(RichText::new("+ New job").color(Color32::WHITE))
                            .fill(ACCENT);
                        if ui
                            .add_enabled(!running, b)
                            .on_hover_text("Opens the step-by-step wizard")
                            .clicked()
                        {
                            open_new = true;
                        }
                    });
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("joblist")
                    .auto_shrink([false, false])
                    .max_height(ui.available_height() - 40.0)
                    .show(ui, |ui| {
                        for i in 0..self.jobs.len() {
                            let j = &self.jobs[i];
                            let sel = i == self.selected;
                            let frame = egui::Frame::none()
                                .fill(if sel { sel_bg() } else { Color32::TRANSPARENT })
                                .inner_margin(egui::Margin::symmetric(8.0, 6.0))
                                .rounding(6.0);
                            let resp = frame
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(RichText::new(&j.name).strong());
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {}",
                                            j.method.label(),
                                            j.schedule.describe()
                                        ))
                                        .color(muted())
                                        .small(),
                                    );
                                    match j.runs.first() {
                                        Some(r) if r.ok => ui.label(
                                            RichText::new(format!("Last run OK · {}", r.when))
                                                .color(ok_c())
                                                .small(),
                                        ),
                                        Some(r) => ui.label(
                                            RichText::new(format!("Last run failed · {}", r.when))
                                                .color(bad_c())
                                                .small(),
                                        ),
                                        None => ui.label(
                                            RichText::new("Not run yet").color(muted()).small(),
                                        ),
                                    };
                                })
                                .response
                                .interact(egui::Sense::click());
                            if resp.clicked() && !running {
                                self.selected = i;
                            }
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!running, egui::Button::new("Duplicate"))
                        .clicked()
                    {
                        let mut c = self.jobs[self.selected].clone();
                        c.id = self.next_id;
                        self.next_id += 1;
                        c.name = format!("{} (copy)", c.name);
                        c.runs.clear();
                        self.jobs.push(c);
                        self.selected = self.jobs.len() - 1;
                    }
                    if ui
                        .add_enabled(!running && self.jobs.len() > 1, egui::Button::new("Delete"))
                        .clicked()
                    {
                        self.confirm_delete = true;
                    }
                });
            });
        if open_new {
            self.new_job_from_button();
            return;
        }

        // ---- Right panel: engine, command, runs, live log ----
        let mut stop = false;
        egui::SidePanel::right("engine")
            .resizable(true)
            .default_width(360.0)
            .min_width(260.0)
            .show(ctx, |ui| {
                let job = &mut self.jobs[self.selected];
                ui.add_space(8.0);
                ui.label(RichText::new("Copy engine").strong());
                let warns = engine_picker(ui, job, !running);
                ui.add_space(8.0);
                command_box(ui, job, &warns);

                ui.add_space(8.0);
                ui.label(RichText::new("Recent runs").strong());
                if job.runs.is_empty() {
                    ui.label(RichText::new("No runs yet").color(muted()).small());
                }
                for r in job.runs.iter().take(5) {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} · {}{}",
                                r.when,
                                r.method.tag(),
                                if r.dry_run { " (dry)" } else { "" }
                            ))
                            .small(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(if r.ok { "OK" } else { "Failed" })
                                    .color(if r.ok { ok_c() } else { bad_c() })
                                    .small(),
                            )
                            .on_hover_text(&r.summary);
                        });
                    });
                }
            });

        // ---- Output panel (wide, under the editor) ----
        if let Some(r) = &self.runner {
            egui::TopBottomPanel::bottom("output")
                .resizable(true)
                .default_height(240.0)
                .min_height(110.0)
                .show(ctx, |ui| {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Output — {}", r.job_name)).strong());
                        if let Some((ok, s)) = &r.finished {
                            ui.label(RichText::new(s).strong().color(if *ok {
                                ok_c()
                            } else {
                                bad_c()
                            }));
                        } else {
                            ui.add(egui::Spinner::new());
                            ui.label("Running…");
                            if ui.button("Stop").clicked() {
                                stop = true;
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Copy output").clicked() {
                                let text = r.log.join("\r\n");
                                ui.output_mut(|o| o.copied_text = text);
                            }
                        });
                    });
                    ui.separator();
                    egui::ScrollArea::both()
                        .id_salt("log")
                        .stick_to_bottom(true)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for l in &r.log {
                                ui.add(
                                    egui::Label::new(RichText::new(l).monospace())
                                        .wrap_mode(egui::TextWrapMode::Extend),
                                );
                            }
                        });
                });
        }
        if stop {
            if let Some(r) = &self.runner {
                r.stop();
            }
        }

        // ---- Central job editor ----
        let mut action = EditorAction::None;
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("editor")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    action = job_editor(
                        ui,
                        &mut self.jobs[self.selected],
                        &self.presets,
                        &mut self.src_cache,
                        &mut self.dst_cache,
                        running,
                    );
                });
        });
        match action {
            EditorAction::Run { dry } => self.request_run(ctx, dry),
            EditorAction::Stop => {
                if let Some(r) = &self.runner {
                    r.stop();
                }
            }
            EditorAction::EditInWizard => self.edit_in_wizard(),
            EditorAction::None => {}
        }
    }

    fn presets_view(&mut self, ctx: &egui::Context) {
        let mut create: Option<usize> = None;
        let mut apply: Option<usize> = None;
        let running = self.is_running();
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Presets");
            ui.label(
                RichText::new("Start a new job from a preset, or apply one to the selected job. You can change any setting afterwards.")
                    .color(muted()),
            );
            ui.add_space(8.0);
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (i, p) in self.presets.iter().enumerate() {
                    egui::Frame::group(ui.style()).inner_margin(12.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(p.name).strong().size(fs(15.0)));
                            ui.label(RichText::new(format!("{} · {}", p.method.label(), p.engine.label())).color(muted()));
                        });
                        ui.label(p.description);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!running, egui::Button::new("New job from preset…")).clicked() {
                                create = Some(i);
                            }
                            if let Some(job) = self.jobs.get(self.selected) {
                                let label = format!("Apply to \"{}\"", job.name);
                                if ui.add_enabled(!running, egui::Button::new(label)).clicked() {
                                    apply = Some(i);
                                }
                            }
                        });
                    });
                    ui.add_space(6.0);
                }
            });
        });
        if let Some(i) = create {
            // Preset already chosen, so the wizard starts at "Source & target".
            self.open_wizard(i, 1);
        }
        if let Some(i) = apply {
            let p = &self.presets[i];
            let job = &mut self.jobs[self.selected];
            let keep = std::mem::take(&mut job.opts.exclude_dirs);
            job.apply_preset(p);
            job.opts.exclude_dirs = keep;
            self.status = format!("Applied preset \"{}\" to {}", p.name, job.name);
            self.view = View::Jobs;
        }
    }

    fn history_view(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("History");
            ui.add_space(6.0);
            let mut rows: Vec<(&str, &RunRecord)> = self
                .jobs
                .iter()
                .flat_map(|j| j.runs.iter().map(move |r| (j.name.as_str(), r)))
                .collect();
            rows.sort_by(|a, b| b.1.when.cmp(&a.1.when));
            if rows.is_empty() {
                ui.label(RichText::new("No runs yet.").color(muted()));
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("hist")
                        .striped(true)
                        .num_columns(5)
                        .spacing([18.0, 6.0])
                        .show(ui, |ui| {
                            for h in ["When", "Job", "Method", "Result", "Summary"] {
                                ui.label(RichText::new(h).strong());
                            }
                            ui.end_row();
                            for (name, r) in rows {
                                ui.label(&r.when);
                                ui.label(name);
                                ui.label(format!(
                                    "{}{}",
                                    r.method.label(),
                                    if r.dry_run { " (dry run)" } else { "" }
                                ));
                                ui.label(
                                    RichText::new(if r.ok { "OK" } else { "Failed" })
                                        .color(if r.ok { ok_c() } else { bad_c() }),
                                );
                                ui.label(&r.summary);
                                ui.end_row();
                            }
                        });
                });
        });
    }

    fn modals(&mut self, ctx: &egui::Context) {
        if let Some(dry) = self.confirm_mirror {
            let mut go = false;
            let mut cancel = false;
            let job = &self.jobs[self.selected];
            egui::Window::new("Confirm mirror")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Mirror makes\n{}\nan exact copy of\n{}",
                        plan::norm(&job.target),
                        plan::norm(&job.source)
                    ));
                    ui.label(
                        RichText::new("Files in the target that aren't in the source will be permanently deleted.")
                            .color(bad_c()),
                    );
                    ui.label(
                        RichText::new("Tip: run a dry run first to see what would be removed.")
                            .color(muted())
                            .small(),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                        if ui
                            .add(egui::Button::new(RichText::new("Run mirror").color(Color32::WHITE)).fill(DANGER))
                            .clicked()
                        {
                            go = true;
                        }
                    });
                });
            if go {
                self.confirm_mirror = None;
                self.start_run(ctx, dry);
            } else if cancel {
                self.confirm_mirror = None;
            }
        }
        if self.confirm_delete {
            let name = self.jobs[self.selected].name.clone();
            let mut del = false;
            egui::Window::new("Delete job")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Delete the job \"{name}\"? Backup files already on the target are not touched."
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            self.confirm_delete = false;
                        }
                        if ui
                            .add(egui::Button::new(RichText::new("Delete").color(Color32::WHITE)).fill(DANGER))
                            .clicked()
                        {
                            del = true;
                        }
                    });
                });
            if del {
                self.jobs.remove(self.selected);
                self.selected = self.selected.saturating_sub(1);
                self.confirm_delete = false;
            }
        }
    }
}

fn job_editor(
    ui: &mut egui::Ui,
    job: &mut Job,
    presets: &[Preset],
    src_cache: &mut DirCache,
    dst_cache: &mut DirCache,
    running: bool,
) -> EditorAction {
    let mut action = EditorAction::None;
    ui.add_space(6.0);

    // Name + preset row
    ui.add_enabled_ui(!running, |ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut job.name)
                    .font(egui::TextStyle::Heading)
                    .desired_width(fs(320.0)),
            );
            ui.label(RichText::new("based on").color(muted()));
            let current = job
                .preset
                .as_deref()
                .and_then(|id| presets.iter().find(|p| p.id == id));
            let label = current.map_or("Custom", |p| p.name);
            let mut chosen: Option<usize> = None;
            egui::ComboBox::from_id_salt("preset")
                .selected_text(label)
                .width(240.0)
                .show_ui(ui, |ui| {
                    for (i, p) in presets.iter().enumerate() {
                        if ui
                            .selectable_label(current.is_some_and(|c| c.id == p.id), p.name)
                            .on_hover_text(p.description)
                            .clicked()
                        {
                            chosen = Some(i);
                        }
                    }
                });
            if let Some(i) = chosen {
                let keep = std::mem::take(&mut job.opts.exclude_dirs);
                job.apply_preset(&presets[i]);
                job.opts.exclude_dirs = keep;
            }
            if let Some(p) = current {
                if job.differs_from(p) {
                    ui.label(
                        RichText::new(" Modified ")
                            .background_color(Color32::from_rgb(254, 243, 199))
                            .color(Color32::from_rgb(146, 64, 14)),
                    );
                    if ui.small_button("Reset to preset").clicked() {
                        let keep = std::mem::take(&mut job.opts.exclude_dirs);
                        job.apply_preset(p);
                        job.opts.exclude_dirs = keep;
                    }
                }
            }
        });
    });
    ui.add_space(8.0);

    // Method segmented control
    ui.add_enabled_ui(!running, |ui| {
        egui::Frame::none()
            .fill(seg_bg())
            .rounding(8.0)
            .inner_margin(3.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let gap = ui.spacing().item_spacing.x;
                    let w = ((ui.available_width() - 4.0 * gap) / 5.0).floor() - 1.0;
                    for m in Method::ALL {
                        let sel = job.method == m;
                        let text = RichText::new(m.label()).color(if sel {
                            accent_text()
                        } else {
                            body_text()
                        });
                        let text = if sel { text.strong() } else { text };
                        let b = egui::Button::new(text)
                            .fill(if sel { card_bg() } else { Color32::TRANSPARENT })
                            .stroke(Stroke::NONE)
                            .min_size(egui::vec2(w, fs(30.0)));
                        if ui.add(b).clicked() {
                            job.method = m;
                        }
                    }
                });
            });
    });
    let blurb_color = if job.method == Method::Mirror {
        warn_c()
    } else {
        muted()
    };
    ui.label(RichText::new(job.method.blurb()).color(blurb_color));
    ui.add_space(8.0);

    // Source / target panes
    ui.columns(2, |cols| {
        source_pane(&mut cols[0], job, src_cache, !running);
        target_pane(&mut cols[1], job, dst_cache, !running);
    });
    ui.add_space(8.0);

    options_section(ui, &mut job.opts, !running);
    ui.add_space(4.0);
    ui.label(RichText::new(format!("Schedule: {}", job.schedule.describe())).color(muted()));
    ui.add_space(10.0);

    // Action row
    ui.horizontal(|ui| {
        if running {
            ui.add(egui::Spinner::new());
            if ui.button("Stop").clicked() {
                action = EditorAction::Stop;
            }
        } else {
            if primary_button(ui, true, "Run now") {
                action = EditorAction::Run { dry: false };
            }
            if ui
                .button("Dry run (preview only)")
                .on_hover_text("Lists what would be copied or deleted without changing anything")
                .clicked()
            {
                action = EditorAction::Run { dry: true };
            }
            if ui
                .button("Edit in wizard…")
                .on_hover_text("Walk through this job's settings step by step")
                .clicked()
            {
                action = EditorAction::EditInWizard;
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new("Changes save automatically")
                    .color(muted())
                    .small(),
            );
        }
    });
    action
}

// ---------------------------------------------------------------- wizard (layout B)

/// Why the user can't move past the current step yet, if anything.
fn step_blocker(w: &Wizard) -> Option<String> {
    let d = &w.draft;
    let paths = || -> Option<String> {
        if plan::norm(&d.target).is_empty() {
            Some("Choose a target folder.".into())
        } else if plan::norm(&d.source).is_empty() && d.method != Method::SyntheticFull {
            Some("Choose a source folder.".into())
        } else {
            None
        }
    };
    match w.step {
        0 if d.name.trim().is_empty() => Some("Give the job a name.".into()),
        1 | 5 => paths(),
        4 if d.schedule.kind != ScheduleKind::Manual && !valid_time(&d.schedule.time) => {
            Some("Enter the time as HH:MM (24-hour), e.g. 02:00.".into())
        }
        _ => None,
    }
}

fn valid_time(t: &str) -> bool {
    let Some((h, m)) = t.trim().split_once(':') else {
        return false;
    };
    m.len() == 2
        && matches!((h.parse::<u32>(), m.parse::<u32>()), (Ok(h), Ok(m)) if h < 24 && m < 60)
}

impl App {
    fn wizard_view(&mut self, ctx: &egui::Context) {
        let mut end: Option<WizardEnd> = None;
        let Self {
            wizard,
            presets,
            src_cache,
            dst_cache,
            ..
        } = self;
        let presets: &[Preset] = presets;
        let Some(wiz) = wizard.as_mut() else { return };
        let last = STEPS.len() - 1;
        let blocker = step_blocker(wiz);

        // ---- Steps rail ----
        egui::SidePanel::left("wiz_steps")
            .resizable(false)
            .exact_width(fs(250.0))
            .frame(
                egui::Frame::none()
                    .fill(DARK)
                    .inner_margin(egui::Margin::symmetric(16.0, 20.0)),
            )
            .show(ctx, |ui| {
                let title = if wiz.editing {
                    "Edit job"
                } else {
                    "New backup job"
                };
                ui.label(
                    RichText::new(title)
                        .strong()
                        .size(fs(16.0))
                        .color(Color32::WHITE),
                );
                ui.add_space(14.0);
                for (i, name) in STEPS.iter().enumerate() {
                    let done = i < wiz.step;
                    let cur = i == wiz.step;
                    let color = if cur {
                        Color32::WHITE
                    } else if done {
                        Color32::from_rgb(134, 239, 172)
                    } else {
                        Color32::from_rgb(156, 163, 175)
                    };
                    let mut text = RichText::new(format!("{}   {}", i + 1, name)).color(color);
                    if cur {
                        text = text.strong();
                    }
                    let btn = egui::Button::new(text)
                        .fill(if cur {
                            Color32::from_rgb(55, 65, 81)
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE)
                        .min_size(egui::vec2(ui.available_width(), fs(36.0)));
                    // Earlier steps are always reachable; when editing, every step is.
                    let reachable = done || cur || (wiz.editing && blocker.is_none());
                    if ui.add_enabled(reachable, btn).clicked() {
                        wiz.step = i;
                    }
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if ui
                        .link(
                            RichText::new("Switch to advanced view")
                                .color(Color32::from_rgb(147, 197, 253)),
                        )
                        .on_hover_text("Save this job and edit it on the dashboard")
                        .clicked()
                    {
                        end = Some(WizardEnd::Advanced);
                    }
                    if ui.button("Cancel").clicked() {
                        end = Some(WizardEnd::Cancel);
                    }
                });
            });

        // ---- Summary ----
        egui::SidePanel::right("wiz_summary")
            .resizable(false)
            .exact_width(fs(310.0))
            .show(ctx, |ui| {
                let d = &wiz.draft;
                ui.add_space(12.0);
                ui.heading("Summary");
                ui.add_space(6.0);
                let (eng, _, _) = plan::resolve_engine(d);
                for (k, v) in [
                    ("Job", d.name.clone()),
                    ("Source", or_dash(&d.source)),
                    ("Target", or_dash(&d.target)),
                    ("Method", d.method.label().to_string()),
                    ("Engine", eng.label().to_string()),
                    ("Schedule", d.schedule.describe()),
                ] {
                    ui.label(RichText::new(k).color(muted()).small());
                    ui.label(RichText::new(v).strong());
                    ui.add_space(4.0);
                }
                ui.separator();
                command_box(ui, d, &[]);
            });

        // ---- Back / Next bar ----
        egui::TopBottomPanel::bottom("wiz_nav")
            .frame(
                egui::Frame::none()
                    .fill(card_bg())
                    .stroke(Stroke::new(1.0_f32, border()))
                    .inner_margin(egui::Margin::symmetric(24.0, 12.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Step {} of {}", wiz.step + 1, STEPS.len()))
                            .color(muted()),
                    );
                    if let Some(b) = &blocker {
                        ui.label(RichText::new(b).color(warn_c()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if wiz.step == last {
                            let ok = blocker.is_none();
                            if primary_button(ui, ok, "Save & run now") {
                                end = Some(WizardEnd::SaveRun { dry: false });
                            }
                            if ui
                                .add_enabled(ok, egui::Button::new("Save & dry run"))
                                .clicked()
                            {
                                end = Some(WizardEnd::SaveRun { dry: true });
                            }
                            if ui.add_enabled(ok, egui::Button::new("Save job")).clicked() {
                                end = Some(WizardEnd::Save);
                            }
                        } else if primary_button(
                            ui,
                            blocker.is_none(),
                            &format!("Next: {}", STEPS[wiz.step + 1]),
                        ) {
                            wiz.step += 1;
                            return;
                        }
                        if wiz.step > 0 && ui.button("Back").clicked() {
                            wiz.step -= 1;
                        }
                    });
                });
            });

        // ---- Step content ----
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("wiz")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    let step = wiz.step;
                    ui.label(
                        RichText::new(format!("STEP {} OF {}", step + 1, STEPS.len()))
                            .color(muted())
                            .small()
                            .strong(),
                    );
                    let d = &mut wiz.draft;
                    match step {
                        0 => step_preset(ui, d, presets),
                        1 => step_paths(ui, d, src_cache, dst_cache),
                        2 => step_method(ui, d),
                        3 => step_options(ui, d),
                        4 => step_schedule(ui, d),
                        _ => step_review(ui, d),
                    }
                });
        });

        if let Some(e) = end {
            // "Switch to advanced view" saves the job and shows it on the dashboard.
            let e = if e == WizardEnd::Advanced {
                WizardEnd::Save
            } else {
                e
            };
            self.finish_wizard(ctx, e);
        }
    }
}

fn step_preset(ui: &mut egui::Ui, d: &mut Job, presets: &[Preset]) {
    ui.heading("Start from a preset");
    ui.label(
        RichText::new("Pick the closest match. You can change every setting in the next steps.")
            .color(muted()),
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label("Job name");
        ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(fs(320.0)));
    });
    ui.add_space(6.0);
    for p in presets {
        let sel = d.preset.as_deref() == Some(p.id);
        let resp = card(ui, sel, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(p.name).strong().size(fs(15.0)));
                ui.label(
                    RichText::new(format!("{} · {}", p.method.label(), p.engine.label()))
                        .color(muted()),
                );
            });
            ui.label(p.description);
        });
        if resp.clicked() {
            let keep = std::mem::take(&mut d.opts.exclude_dirs);
            d.apply_preset(p);
            d.opts.exclude_dirs = keep;
        }
    }
}

fn step_paths(ui: &mut egui::Ui, d: &mut Job, src: &mut DirCache, dst: &mut DirCache) {
    ui.heading("What should be copied, and where to?");
    ui.label(
        RichText::new("Pick a drive or folder for each. Use Browse… or type a path.")
            .color(muted()),
    );
    ui.add_space(8.0);
    ui.columns(2, |cols| {
        source_pane(&mut cols[0], d, src, true);
        target_pane(&mut cols[1], d, dst, true);
    });
    if d.method == Method::SyntheticFull {
        ui.label(
            RichText::new("Synthetic Full only needs the target: it builds the new full from backup sets already there.")
                .color(muted()),
        );
    }
}

fn step_method(ui: &mut egui::Ui, d: &mut Job) {
    ui.heading("How should files be backed up?");
    ui.label(
        RichText::new(
            "Each method trades run time and storage against how much work a restore takes.",
        )
        .color(muted()),
    );
    ui.add_space(8.0);
    ui.columns(2, |cols| {
        for (i, m) in Method::ALL.into_iter().enumerate() {
            let col = &mut cols[i % 2];
            let sel = d.method == m;
            let resp = card(col, sel, |ui| {
                ui.label(RichText::new(m.label()).strong().size(fs(15.0)));
                ui.label(m.blurb());
                let c = if m == Method::Mirror {
                    warn_c()
                } else {
                    body_text()
                };
                ui.label(RichText::new(ratings(m)).color(c).small());
            });
            if resp.clicked() {
                d.method = m;
            }
        }
    });
    ui.add_space(8.0);
    egui::Frame::group(ui.style())
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Copy engine").strong());
            engine_picker(ui, d, true);
        });
}

fn step_options(ui: &mut egui::Ui, d: &mut Job) {
    ui.heading("Options & filters");
    ui.label(
        RichText::new("The preset's settings are already filled in. Change only what you need.")
            .color(muted()),
    );
    ui.add_space(8.0);
    options_section(ui, &mut d.opts, true);
    if !d.opts.exclude_dirs.is_empty() {
        ui.label(
            RichText::new(format!(
                "Skipped folders: {}",
                d.opts.exclude_dirs.join(", ")
            ))
            .color(muted())
            .small(),
        );
    }
}

fn step_schedule(ui: &mut egui::Ui, d: &mut Job) {
    ui.heading("When should it run?");
    ui.add_space(8.0);
    for k in ScheduleKind::ALL {
        ui.radio_value(&mut d.schedule.kind, k, k.label());
    }
    if d.schedule.kind != ScheduleKind::Manual {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if d.schedule.kind == ScheduleKind::Weekly {
                ui.label("Day");
                egui::ComboBox::from_id_salt("weekday")
                    .selected_text(WEEKDAYS[d.schedule.weekday.min(6)])
                    .show_ui(ui, |ui| {
                        for (i, day) in WEEKDAYS.iter().enumerate() {
                            ui.selectable_value(&mut d.schedule.weekday, i, *day);
                        }
                    });
            }
            ui.label("Time (24-hour)");
            ui.add(egui::TextEdit::singleline(&mut d.schedule.time).desired_width(fs(60.0)));
        });
    }
    ui.add_space(10.0);
    ui.label(
        RichText::new(
            "Automatic runs through Windows Task Scheduler come in the next version. \
             Your schedule is saved with the job; until then, start runs with Run now.",
        )
        .color(muted()),
    );
}

fn step_review(ui: &mut egui::Ui, d: &Job) {
    ui.heading("Review & run");
    ui.label(
        RichText::new("Check the details, then save the job or run it straight away.")
            .color(muted()),
    );
    ui.add_space(8.0);
    let (eng, _, _) = plan::resolve_engine(d);
    egui::Grid::new("review")
        .num_columns(2)
        .spacing([24.0, 8.0])
        .show(ui, |ui| {
            for (k, v) in [
                ("Job name", d.name.clone()),
                ("Source", or_dash(&d.source)),
                ("Target", or_dash(&d.target)),
                ("Method", d.method.label().to_string()),
                ("Engine", eng.label().to_string()),
                (
                    "Threads / retries",
                    format!(
                        "{} / {} (wait {} s)",
                        d.opts.threads, d.opts.retries, d.opts.wait_secs
                    ),
                ),
                (
                    "Skipped folders",
                    if d.opts.exclude_dirs.is_empty() {
                        "none".to_string()
                    } else {
                        d.opts.exclude_dirs.join(", ")
                    },
                ),
                ("Schedule", d.schedule.describe()),
            ] {
                ui.label(RichText::new(k).color(muted()));
                ui.label(RichText::new(v).strong());
                ui.end_row();
            }
        });
    ui.add_space(8.0);
    if d.method == Method::Mirror {
        ui.label(
            RichText::new("Mirror deletes files on the target that aren't in the source. Try \"Save & dry run\" first.")
                .color(bad_c()),
        );
    }
    command_box(ui, d, &[]);
}

// ---------------------------------------------------------------- settings

const MIN_TEXT: f32 = 0.7;
const MAX_TEXT: f32 = 2.0;

/// Resize every font and the controls that depend on text height (checkboxes, radio
/// buttons, sliders, button padding, spacing), so layouts grow and shrink with the text.
fn apply_text_scale(ctx: &egui::Context, t: f32) {
    use egui::{FontId, TextStyle};
    TEXT_SCALE.store(t.to_bits(), std::sync::atomic::Ordering::Relaxed);
    ctx.style_mut(|st| {
        st.text_styles = [
            (TextStyle::Small, FontId::proportional(12.5 * t)),
            (TextStyle::Body, FontId::proportional(14.5 * t)),
            (TextStyle::Button, FontId::proportional(14.5 * t)),
            (TextStyle::Heading, FontId::proportional(21.0 * t)),
            (TextStyle::Monospace, FontId::monospace(13.0 * t)),
        ]
        .into();
        let sp = &mut st.spacing;
        sp.item_spacing = egui::vec2(8.0 * t, 6.0 * t);
        sp.button_padding = egui::vec2(10.0 * t, 5.0 * t);
        sp.interact_size = egui::vec2(40.0 * t, 18.0 * t);
        sp.icon_width = 14.0 * t;
        sp.icon_width_inner = 8.0 * t;
        sp.icon_spacing = 4.0 * t;
        sp.slider_width = 100.0 * t;
        sp.combo_height = 200.0 * t;
    });
}

impl App {
    /// Show progress in the window title (and so on the taskbar button).
    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match self.runner.as_ref().filter(|r| r.is_running()) {
            Some(r) => match r.progress().fraction() {
                Some(f) => format!("{:.0}% · {} – Copy/Backup Manager", f * 100.0, r.job_name),
                None => format!("Working · {} – Copy/Backup Manager", r.job_name),
            },
            None => "Copy/Backup Manager".to_string(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Apply theme and zoom when they change.
    fn apply_settings(&mut self, ctx: &egui::Context) {
        let dark = match self.settings.theme {
            Theme::System => self.system_dark,
            Theme::Light => false,
            Theme::Dark => true,
        };
        let scale = self.settings.ui_scale.clamp(0.75, 2.0);
        let text = self.settings.text_scale.clamp(MIN_TEXT, MAX_TEXT);
        if self.applied != Some((dark, scale, text)) {
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            set_dark_palette(dark);
            ctx.set_zoom_factor(scale);
            apply_text_scale(ctx, text);
            self.applied = Some((dark, scale, text));
        }
    }

    /// Change the text size by `delta` (e.g. +0.1) and save it.
    fn bump_text(&mut self, delta: f32) {
        let t = ((self.settings.text_scale + delta) * 20.0).round() / 20.0;
        self.settings.text_scale = t.clamp(MIN_TEXT, MAX_TEXT);
        self.text_draft = self.settings.text_scale;
        self.status = format!("Text size {:.0}%", self.settings.text_scale * 100.0);
    }

    fn set_text(&mut self, t: f32) {
        self.settings.text_scale = t;
        self.text_draft = t;
        self.status = format!("Text size {:.0}%", t * 100.0);
    }

    /// "+ New job": wizard, or a job straight on the dashboard, depending on settings.
    fn new_job_from_button(&mut self) {
        if self.settings.open_wizard_for_new {
            self.open_wizard(1, 0);
            return;
        }
        let mut j = Job::from_preset(self.next_id, &self.presets[1]);
        j.name = format!("New job {}", self.next_id);
        if !self.settings.default_target.trim().is_empty() {
            j.target = self.settings.default_target.clone();
        }
        self.next_id += 1;
        self.jobs.push(j);
        self.selected = self.jobs.len() - 1;
    }

    fn settings_view(&mut self, ctx: &egui::Context) {
        let mut reset = false;
        let mut reset_layout = false;
        let mut recheck_windows = false;
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.heading("Settings");
                ui.label(RichText::new("Changes apply and save immediately.").color(muted()));
                ui.add_space(10.0);
                let s = &mut self.settings;

                section(ui, "Appearance", |ui| {
                    ui.label("Theme");
                    ui.horizontal(|ui| {
                        for t in Theme::ALL {
                            if ui.radio_value(&mut s.theme, t, t.label()).clicked() && t == Theme::System {
                                recheck_windows = true;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("Interface size");
                        let resp = ui.add(
                            egui::Slider::new(&mut self.scale_draft, 0.8..=1.6)
                                .step_by(0.05)
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                        );
                        // Apply when the mouse is released, so the slider doesn't move under the cursor.
                        if !resp.dragged() && (self.scale_draft - s.ui_scale).abs() > f32::EPSILON {
                            s.ui_scale = self.scale_draft;
                        }
                        if ui.button("Reset to 100%").clicked() {
                            self.scale_draft = 1.0;
                            s.ui_scale = 1.0;
                        }
                    });
                    ui.label(RichText::new("Scales the whole window: text, buttons, spacing and panels.").color(muted()).small());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label("Text size");
                        let resp = ui.add(
                            egui::Slider::new(&mut self.text_draft, MIN_TEXT..=MAX_TEXT)
                                .step_by(0.05)
                                .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                        );
                        if !resp.dragged() && (self.text_draft - s.text_scale).abs() > f32::EPSILON {
                            s.text_scale = self.text_draft;
                        }
                        if ui.button("A−").on_hover_text("Smaller (Ctrl −)").clicked() {
                            s.text_scale = (((s.text_scale - 0.1) * 20.0).round() / 20.0).clamp(MIN_TEXT, MAX_TEXT);
                            self.text_draft = s.text_scale;
                        }
                        if ui.button("A+").on_hover_text("Larger (Ctrl +)").clicked() {
                            s.text_scale = (((s.text_scale + 0.1) * 20.0).round() / 20.0).clamp(MIN_TEXT, MAX_TEXT);
                            self.text_draft = s.text_scale;
                        }
                        if ui.button("Reset to 100%").clicked() {
                            s.text_scale = 1.0;
                            self.text_draft = 1.0;
                        }
                    });
                    ui.label(
                        RichText::new("Changes only the text and the controls sized to it (checkboxes, buttons, menus). Shortcuts: Ctrl +, Ctrl −, Ctrl 0.")
                            .color(muted())
                            .small(),
                    );
                    egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
                        ui.label(RichText::new("Preview").color(muted()).small());
                        ui.label(RichText::new("Nightly Projects").heading());
                        ui.label("Copied 1,204 of 1,204 files (3.4 GB); 0 skipped, 0 failed");
                        let mut demo = true;
                        ui.checkbox(&mut demo, "Restartable (resume on failure)");
                        ui.label(RichText::new("robocopy \"D:\\Projects\" \"E:\\Backups\" /E /MT:16").monospace());
                    });
                });

                section(ui, "New jobs", |ui| {
                    ui.checkbox(&mut s.open_wizard_for_new, "\"+ New job\" opens the step-by-step wizard");
                    ui.add_space(4.0);
                    ui.label("Default backup location (used as the target for new jobs)");
                    path_row(ui, &mut s.default_target, "Leave empty to choose each time");
                });

                section(ui, "Running jobs", |ui| {
                    ui.checkbox(&mut s.confirm_mirror, "Ask before running a Mirror job");
                    if !s.confirm_mirror {
                        ui.label(
                            RichText::new("Mirror deletes files on the target that aren't in the source. Without this check it starts immediately.")
                                .color(warn_c())
                                .small(),
                        );
                    }
                    ui.checkbox(&mut s.keep_awake, "Keep the PC awake while a job is running");
                    ui.checkbox(&mut s.precount, "Count files before copying (shows % done and time left)")
                        .on_hover_text("Runs a quick listing first. On very large folders this adds a short scan before copying starts.");
                    ui.horizontal(|ui| {
                        ui.label("Runs kept in each job's history");
                        ui.add(egui::DragValue::new(&mut s.history_limit).range(5..=500));
                    });
                });

                section(ui, "Data", |ui| {
                    ui.label(RichText::new("Jobs and settings are stored in:").color(muted()));
                    let dir = settings::data_dir();
                    ui.label(RichText::new(dir.display().to_string()).monospace());
                    ui.horizontal(|ui| {
                        if ui.button("Open data folder").clicked() {
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = std::process::Command::new("explorer").arg(&dir).spawn();
                        }
                        if ui.button("Reset settings to defaults").clicked() {
                            reset = true;
                        }
                        if ui
                            .button("Reset window layout")
                            .on_hover_text("Window size, panel widths and the output panel height go back to the defaults")
                            .clicked()
                        {
                            reset_layout = true;
                        }
                    });
                    ui.label(RichText::new("Resetting settings doesn't touch your jobs.").color(muted()).small());
                    ui.label(
                        RichText::new("The window size and position, panel widths, output panel height, text size, theme, open page and selected job are remembered between runs.")
                            .color(muted())
                            .small(),
                    );
                });

                section(ui, "About", |ui| {
                    ui.horizontal(|ui| {
                        if let Some(logo) = &self.logo {
                            ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(fs(64.0), fs(64.0))));
                            ui.add_space(8.0);
                        }
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(format!("Copy/Backup Manager version {}", env!("CARGO_PKG_VERSION")))
                                    .strong(),
                            );
                            ui.label(RichText::new("© 2026 V-tech Software LLC. Licensed under the MIT License.").color(muted()));
                            ui.label(
                                RichText::new("Copying, redistributing or modifying this program without permission is prohibited.")
                                    .color(muted()),
                            );
                        });
                    });
                });
            });
        });
        if recheck_windows {
            self.system_dark = settings::windows_prefers_dark();
            self.applied = None;
        }
        if reset_layout {
            // Panel widths/heights live in egui's memory; clearing it restores the defaults.
            ctx.memory_mut(|m| m.data.clear());
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(1280.0, 800.0)));
            self.status = "Window layout reset".into();
        }
        if reset {
            self.settings = Settings::default();
            self.scale_draft = self.settings.ui_scale;
            self.text_draft = self.settings.text_scale;
            self.status = "Settings reset to defaults".into();
        }
    }
}

/// A titled group box used on the Settings page.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style())
        .inner_margin(14.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(760.0));
            ui.label(RichText::new(title).strong().size(fs(16.0)));
            ui.add_space(4.0);
            add(ui);
        });
    ui.add_space(10.0);
}

/// Decode the embedded logo PNG into a texture (None if it can't be decoded).
fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/logo.png")).ok()?;
    let img = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    Some(ctx.load_texture("vtech-logo", img, egui::TextureOptions::LINEAR))
}
