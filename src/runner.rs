//! Runs a plan on a background thread, streams output back to the UI and keeps live progress
//! (phase, current file, files/bytes done vs. total) for the status bar.

use crate::builtin::{
    human_bytes, parse_row, robocopy_file_line, row_bytes, synthesize, xcopy_count_line,
    xcopy_file_line, SynthEvent,
};
use crate::model::Method;
use crate::plan::{self, Plan, Step};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Msg {
    Line(String),
    Done { ok: bool, summary: String },
}

/// Live activity for the status bar. Totals are None until known (or if they can't be known).
#[derive(Clone, Debug)]
pub struct Progress {
    pub phase: String,
    pub step: usize,
    pub steps: usize,
    pub current: String,
    pub files_done: u64,
    pub bytes_done: u64,
    pub files_total: Option<u64>,
    pub bytes_total: Option<u64>,
    pub errors: u64,
    pub step_started: Instant,
}

impl Progress {
    fn new(steps: usize) -> Self {
        Self {
            phase: "Starting".into(),
            step: 0,
            steps,
            current: String::new(),
            files_done: 0,
            bytes_done: 0,
            files_total: None,
            bytes_total: None,
            errors: 0,
            step_started: Instant::now(),
        }
    }

    fn begin_step(&mut self, step: usize, phase: &str) {
        self.step = step;
        self.phase = phase.into();
        self.current.clear();
        self.files_done = 0;
        self.bytes_done = 0;
        self.files_total = None;
        self.bytes_total = None;
        self.step_started = Instant::now();
    }

    /// 0.0–1.0 when a total is known (bytes preferred, files otherwise).
    pub fn fraction(&self) -> Option<f32> {
        match (self.bytes_total, self.files_total) {
            (Some(bt), _) if bt > 0 => Some((self.bytes_done as f64 / bt as f64).min(1.0) as f32),
            (_, Some(ft)) if ft > 0 => Some((self.files_done as f64 / ft as f64).min(1.0) as f32),
            (Some(0), _) | (_, Some(0)) => Some(1.0),
            _ => None,
        }
    }

    /// Bytes per second over the current step.
    pub fn rate(&self) -> Option<f64> {
        let secs = self.step_started.elapsed().as_secs_f64();
        (secs > 1.0 && self.bytes_done > 0).then(|| self.bytes_done as f64 / secs)
    }

    /// Estimated time left in the current step.
    pub fn eta(&self) -> Option<Duration> {
        let total = self.bytes_total?;
        let rate = self.rate()?;
        Some(Duration::from_secs_f64(
            total.saturating_sub(self.bytes_done) as f64 / rate,
        ))
    }
}

pub struct Runner {
    rx: Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    progress: Arc<Mutex<Progress>>,
    pub job_id: u64,
    pub job_name: String,
    pub method: Method,
    pub dry: bool,
    pub started: String,
    pub started_at: Instant,
    pub log: Vec<String>,
    pub finished: Option<(bool, String)>,
    pub finished_after: Option<Duration>,
}

const MAX_LOG_LINES: usize = 5000;

impl Runner {
    pub fn is_running(&self) -> bool {
        self.finished.is_none()
    }

    pub fn progress(&self) -> Progress {
        self.progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or_else(|e| e.into_inner().clone())
    }

    pub fn elapsed(&self) -> Duration {
        self.finished_after
            .unwrap_or_else(|| self.started_at.elapsed())
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.child.lock() {
            if let Some(c) = slot.as_mut() {
                let _ = c.kill();
            }
        }
    }

    /// Drain pending messages. Returns Some((ok, summary)) the moment the run finishes.
    pub fn poll(&mut self) -> Option<(bool, String)> {
        let mut just_finished = None;
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Line(l) => {
                    self.log.push(l);
                    if self.log.len() > MAX_LOG_LINES {
                        let extra = self.log.len() - MAX_LOG_LINES;
                        self.log.drain(0..extra);
                    }
                }
                Msg::Done { ok, summary } => {
                    self.finished = Some((ok, summary.clone()));
                    self.finished_after = Some(self.started_at.elapsed());
                    just_finished = Some((ok, summary));
                }
            }
        }
        just_finished
    }
}

#[allow(clippy::too_many_arguments)]
pub fn start(
    plan: Plan,
    job_id: u64,
    job_name: String,
    method: Method,
    dry: bool,
    keep_awake: bool,
    precount: bool,
    ctx: eframe::egui::Context,
) -> Runner {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let progress = Arc::new(Mutex::new(Progress::new(plan.steps.len())));
    let (c2, ch2, p2) = (cancel.clone(), child.clone(), progress.clone());
    std::thread::spawn(move || {
        if keep_awake {
            crate::settings::keep_awake(true);
        }
        let ctx_ref = &ctx;
        let env = Env {
            tx: &tx,
            cancel: &c2,
            child_slot: &ch2,
            progress: &p2,
            repaint: &|| ctx_ref.request_repaint(),
        };
        let (ok, summary) = run_plan(plan, dry, precount, &env);
        if keep_awake {
            crate::settings::keep_awake(false);
        }
        if let Ok(mut p) = p2.lock() {
            p.phase = if ok {
                "Finished".into()
            } else {
                "Stopped".into()
            };
            p.current.clear();
        }
        let _ = tx.send(Msg::Done { ok, summary });
        ctx.request_repaint();
    });
    Runner {
        rx,
        cancel,
        child,
        progress,
        job_id,
        job_name,
        method,
        dry,
        started: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        started_at: Instant::now(),
        log: Vec::new(),
        finished: None,
        finished_after: None,
    }
}

/// Everything the worker thread shares with the UI.
struct Env<'a> {
    tx: &'a Sender<Msg>,
    cancel: &'a AtomicBool,
    child_slot: &'a Mutex<Option<Child>>,
    progress: &'a Mutex<Progress>,
    repaint: &'a dyn Fn(),
}

impl Env<'_> {
    fn send(&self, s: String) {
        let _ = self.tx.send(Msg::Line(s));
        (self.repaint)();
    }
    fn update(&self, f: impl FnOnce(&mut Progress)) {
        if let Ok(mut p) = self.progress.lock() {
            f(&mut p);
        }
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }
}

/// Spawn a program, feed each stdout line to `on_line`, and return its exit code
/// (None if it couldn't start or was cancelled). stderr is collected on a side thread.
fn exec(
    env: &Env,
    program: &str,
    args: &[String],
    on_line: &mut dyn FnMut(String),
) -> Result<i32, String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not start {program}: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if let Ok(mut slot) = env.child_slot.lock() {
        *slot = Some(child);
    }
    // Read stderr in parallel so a chatty stderr can never block stdout.
    let err_thread = stderr.map(|mut e| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = e.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    if let Some(out) = stdout {
        for raw in BufReader::new(out).split(b'\n').map_while(Result::ok) {
            on_line(
                String::from_utf8_lossy(&raw)
                    .trim_end_matches('\r')
                    .to_string(),
            );
        }
    }
    if let Some(t) = err_thread {
        if let Ok(text) = t.join() {
            for l in text.lines().filter(|l| !l.trim().is_empty()) {
                env.send(format!("[stderr] {l}"));
            }
        }
    }
    let status = env
        .child_slot
        .lock()
        .ok()
        .and_then(|mut s| s.take())
        .map(|mut c| c.wait());
    if env.cancelled() {
        return Err("Cancelled".into());
    }
    match status {
        Some(Ok(st)) => Ok(st.code().unwrap_or(-1)),
        _ => Err(format!("{program} ended unexpectedly")),
    }
}

/// Copy of a command's args for a quick "what would be copied" listing pass.
fn listing_args(program: &str, args: &[String]) -> Vec<String> {
    let mut a: Vec<String> = args
        .iter()
        .filter(|x| !x.to_uppercase().starts_with("/LOG") && x.to_uppercase() != "/TEE")
        .cloned()
        .collect();
    a.push("/L".into());
    if program == "robocopy" {
        a.extend(["/NFL", "/NDL", "/NJH"].map(String::from));
    }
    a
}

fn run_plan(plan: Plan, dry: bool, precount: bool, env: &Env) -> (bool, String) {
    for d in &plan.prep_dirs {
        if let Err(e) = fs::create_dir_all(d) {
            env.send(format!("Could not create {}: {e}", d.display()));
        }
    }
    let mut summary = String::from("Completed");
    for (i, step) in plan.steps.iter().enumerate() {
        if env.cancelled() {
            return (false, "Cancelled".into());
        }
        env.send(format!("> {}", plan::display(step)));
        match step {
            Step::Exec {
                program,
                args,
                ok_max,
            } => {
                let is_robo = program == "robocopy";
                let is_xcopy = program == "xcopy";

                // 1) Optional quick listing pass so the progress bar knows the totals.
                if precount && !dry && (is_robo || is_xcopy) {
                    env.update(|p| p.begin_step(i + 1, "Counting files"));
                    (env.repaint)();
                    let (mut files, mut bytes) = (None, None);
                    let res = exec(env, program, &listing_args(program, args), &mut |line| {
                        let t = line.trim_start();
                        if let Some(rest) = t.strip_prefix("Files :") {
                            let v = parse_row(rest);
                            if v.len() >= 2 {
                                files = v[1].parse().ok();
                            }
                        } else if let Some(rest) = t.strip_prefix("Bytes :") {
                            let v = parse_row(rest);
                            if v.len() >= 2 {
                                bytes = row_bytes(&v[1]);
                            }
                        } else if let Some(n) = xcopy_count_line(t) {
                            files = Some(n);
                        }
                    });
                    if let Err(e) = res {
                        if env.cancelled() {
                            return (false, "Cancelled".into());
                        }
                        env.send(format!("(couldn't count files first: {e})"));
                    }
                    if let Some(f) = files {
                        env.send(format!(
                            "To copy: {f} files{}",
                            bytes
                                .map(|b| format!(", {}", human_bytes(b)))
                                .unwrap_or_default()
                        ));
                    }
                    env.update(|p| {
                        p.files_total = files;
                        p.bytes_total = bytes;
                    });
                } else {
                    env.update(|p| p.begin_step(i + 1, ""));
                }

                // 2) The real run.
                let phase = match (program.as_str(), dry) {
                    ("attrib", _) => "Clearing archive bits",
                    (_, true) => "Listing (dry run)",
                    _ => "Copying",
                };
                env.update(|p| {
                    p.phase = phase.into();
                    p.step_started = Instant::now();
                });
                let mut files_row: Option<Vec<String>> = None;
                let mut bytes_row: Option<Vec<String>> = None;
                let res = exec(env, program, args, &mut |line| {
                    let t = line.trim_start();
                    if let Some(rest) = t.strip_prefix("Files :") {
                        let v = parse_row(rest);
                        if v.len() >= 5 {
                            files_row = Some(v);
                        }
                    } else if let Some(rest) = t.strip_prefix("Bytes :") {
                        let v = parse_row(rest);
                        if v.len() >= 2 {
                            bytes_row = Some(v);
                        }
                    } else if is_robo {
                        if let Some((path, size)) = robocopy_file_line(&line) {
                            env.update(|p| {
                                p.files_done += 1;
                                p.bytes_done += size;
                                p.current = path;
                            });
                        }
                    } else if is_xcopy {
                        if let Some(path) = xcopy_file_line(&line) {
                            env.update(|p| {
                                p.files_done += 1;
                                p.current = path;
                            });
                        }
                    }
                    if line.contains("ERROR ") {
                        env.update(|p| p.errors += 1);
                    }
                    if !line.trim().is_empty() {
                        env.send(line);
                    }
                });
                let code = match res {
                    Ok(c) => c,
                    Err(e) => return (false, e),
                };
                if code > *ok_max || code < 0 {
                    return (false, format!("{program} failed (exit code {code})"));
                }
                env.send(format!("{program} finished (exit code {code})"));
                if let Some(f) = files_row {
                    let size = bytes_row
                        .and_then(|b| row_bytes(&b[1]))
                        .map(|n| format!(" ({})", human_bytes(n)))
                        .unwrap_or_default();
                    let verb = if dry { "Would copy" } else { "Copied" };
                    summary = format!(
                        "{verb} {} of {} files{size}; {} skipped, {} failed",
                        f[1], f[0], f[2], f[4]
                    );
                }
            }
            Step::Synthesize {
                target_root,
                out_dir,
            } => {
                env.update(|p| {
                    p.begin_step(
                        i + 1,
                        if dry {
                            "Checking backup sets"
                        } else {
                            "Merging backup sets"
                        },
                    )
                });
                let send = |s: String| env.send(s);
                let res =
                    synthesize(
                        target_root,
                        out_dir,
                        dry,
                        env.cancel,
                        &send,
                        &mut |ev| match ev {
                            SynthEvent::Total { files, bytes } => env.update(|p| {
                                p.files_total = Some(files);
                                p.bytes_total = Some(bytes);
                            }),
                            SynthEvent::File { path, bytes } => {
                                env.update(|p| {
                                    p.files_done += 1;
                                    p.bytes_done += bytes;
                                    p.current = path.display().to_string();
                                });
                                (env.repaint)();
                            }
                        },
                    );
                match res {
                    Ok(s) => summary = s,
                    Err(e) => return (false, e),
                }
            }
        }
    }
    if dry && !summary.starts_with("Would") {
        summary = format!("Dry run: {summary}");
    }
    (true, summary)
}
