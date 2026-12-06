//! End-to-end tests that really run Robocopy / Xcopy / attrib on scratch folders (Windows only).
//! Run with:  cargo test -- --test-threads=1
//! Every test works in its own folder under %TEMP% and deletes it afterwards.

use crate::model::{Engine, Job, Method, Options, Schedule};
use crate::plan::build_plan;
use crate::runner;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("cbm_e2e_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        Self { root }
    }
    fn src(&self) -> PathBuf {
        self.root.join("src")
    }
    fn dst(&self) -> PathBuf {
        self.root.join("dst")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn read(root: &Path, rel: &str) -> Option<String> {
    fs::read_to_string(root.join(rel)).ok()
}

/// All files under `dir`, as forward-slash relative paths, sorted.
fn files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>) {
        if let Ok(rd) = fs::read_dir(d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else {
                    out.push(
                        p.strip_prefix(base)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
    }
    let mut v = Vec::new();
    walk(dir, dir, &mut v);
    v.sort();
    v
}

fn archive_bit(p: &Path) -> bool {
    fs::metadata(p).unwrap().file_attributes() & FILE_ATTRIBUTE_ARCHIVE != 0
}

fn job(s: &Scratch, method: Method, engine: Engine) -> Job {
    Job {
        id: 1,
        name: "e2e".into(),
        source: s.src().to_string_lossy().into_owned(),
        target: s.dst().to_string_lossy().into_owned(),
        method,
        engine,
        preset: None,
        opts: Options {
            threads: 4,
            retries: 0,
            wait_secs: 0,
            ..Options::default()
        },
        runs: Vec::new(),
        schedule: Schedule::default(),
    }
}

/// Build the plan and run it exactly as the app does; returns (ok, summary).
fn run(j: &Job, dry: bool, stamp: &str) -> (bool, String) {
    let plan = build_plan(j, dry, stamp).expect("plan builds");
    let mut r = runner::start(
        plan,
        j.id,
        j.name.clone(),
        j.method,
        dry,
        true,
        true,
        eframe::egui::Context::default(),
    );
    let t0 = Instant::now();
    loop {
        if let Some(res) = r.poll() {
            if !res.0 {
                eprintln!("---- output ----\n{}", r.log.join("\n"));
            }
            return res;
        }
        assert!(t0.elapsed() < Duration::from_secs(180), "run timed out");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn modify(root: &Path, rel: &str, text: &str) {
    // Make sure the new write time differs from the copy's.
    std::thread::sleep(Duration::from_millis(1100));
    put(root, rel, text);
}

#[test]
fn full_then_incremental_then_synthetic_full() {
    let s = Scratch::new("chain");
    put(&s.src(), "a.txt", "a1");
    put(&s.src(), "sub/b.txt", "b1");
    fs::create_dir_all(s.src().join("empty")).unwrap();

    // Full: everything copied, empty folder kept, archive bits cleared on the source.
    let (ok, summary) = run(
        &job(&s, Method::Full, Engine::Auto),
        false,
        "2026-01-01_0100",
    );
    assert!(ok, "{summary}");
    let full = s.dst().join("2026-01-01_0100_full");
    assert_eq!(files(&full), vec!["a.txt", "sub/b.txt"]);
    assert!(full.join("empty").is_dir(), "empty folder copied (/E)");
    assert!(
        !archive_bit(&s.src().join("a.txt")),
        "archive bit cleared after full"
    );
    assert!(summary.starts_with("Copied 2 of 2 files"), "{summary}");

    // Incremental: only the changed and the new file.
    modify(&s.src(), "a.txt", "a2");
    put(&s.src(), "c.txt", "c1");
    let (ok, summary) = run(
        &job(&s, Method::Incremental, Engine::Auto),
        false,
        "2026-01-02_0100",
    );
    assert!(ok, "{summary}");
    assert_eq!(
        files(&s.dst().join("2026-01-02_0100_inc")),
        vec!["a.txt", "c.txt"]
    );
    assert!(
        !archive_bit(&s.src().join("c.txt")),
        "incremental clears archive bits (/M)"
    );

    // Nothing changed: next incremental copies no files.
    let (ok, _) = run(
        &job(&s, Method::Incremental, Engine::Auto),
        false,
        "2026-01-03_0100",
    );
    assert!(ok);
    assert!(files(&s.dst().join("2026-01-03_0100_inc")).is_empty());

    // Synthetic full: newest version of everything, built from the target alone.
    let (ok, summary) = run(
        &job(&s, Method::SyntheticFull, Engine::Auto),
        false,
        "2026-01-04_0100",
    );
    assert!(ok, "{summary}");
    let synth = s.dst().join("2026-01-04_0100_synthfull");
    assert_eq!(files(&synth), vec!["a.txt", "c.txt", "sub/b.txt"]);
    assert_eq!(read(&synth, "a.txt").as_deref(), Some("a2"));
}

#[test]
fn differential_accumulates_changes_since_full() {
    let s = Scratch::new("diff");
    put(&s.src(), "a.txt", "a1");
    put(&s.src(), "b.txt", "b1");
    assert!(
        run(
            &job(&s, Method::Full, Engine::Auto),
            false,
            "2026-01-01_0100"
        )
        .0
    );

    modify(&s.src(), "a.txt", "a2");
    assert!(
        run(
            &job(&s, Method::Differential, Engine::Auto),
            false,
            "2026-01-02_0100"
        )
        .0
    );
    assert_eq!(files(&s.dst().join("2026-01-02_0100_diff")), vec!["a.txt"]);
    assert!(
        archive_bit(&s.src().join("a.txt")),
        "differential leaves archive bit set (/A)"
    );

    modify(&s.src(), "b.txt", "b2");
    assert!(
        run(
            &job(&s, Method::Differential, Engine::Auto),
            false,
            "2026-01-03_0100"
        )
        .0
    );
    assert_eq!(
        files(&s.dst().join("2026-01-03_0100_diff")),
        vec!["a.txt", "b.txt"],
        "second diff has both changes"
    );
}

#[test]
fn mirror_matches_source_and_deletes_extras() {
    let s = Scratch::new("mirror");
    put(&s.src(), "keep.txt", "k");
    put(&s.src(), "gone-later.txt", "g");
    put(&s.dst(), "extra.txt", "x");
    let mut j = job(&s, Method::Mirror, Engine::Auto);
    j.name = "e2e mirror".into();

    assert!(run(&j, false, "2026-01-01_0100").0);
    assert_eq!(
        files(&s.dst()),
        vec!["gone-later.txt", "keep.txt"],
        "extra file purged, no log folder in target"
    );

    fs::remove_file(s.src().join("gone-later.txt")).unwrap();
    assert!(run(&j, false, "2026-01-02_0100").0);
    assert_eq!(files(&s.dst()), vec!["keep.txt"], "deletion mirrored");
}

#[test]
fn dry_run_changes_nothing() {
    let s = Scratch::new("dry");
    put(&s.src(), "a.txt", "a");
    let (ok, summary) = run(
        &job(&s, Method::Full, Engine::Auto),
        true,
        "2026-01-01_0100",
    );
    assert!(ok);
    assert!(summary.starts_with("Would copy 1 of 1 files"), "{summary}");
    assert!(files(&s.dst()).is_empty(), "nothing written to target");
    assert!(archive_bit(&s.src().join("a.txt")), "source untouched");

    put(&s.dst(), "extra.txt", "x");
    assert!(
        run(
            &job(&s, Method::Mirror, Engine::Auto),
            true,
            "2026-01-01_0100"
        )
        .0
    );
    assert!(
        s.dst().join("extra.txt").exists(),
        "dry-run mirror deletes nothing"
    );
}

#[test]
fn filters_and_folder_exclusions() {
    let s = Scratch::new("filters");
    put(&s.src(), "doc.txt", "d");
    put(&s.src(), "pic.jpg", "p");
    put(&s.src(), "scratch.tmp", "t");
    put(&s.src(), "skipme/inside.txt", "i");
    put(&s.src(), "keep/inside.txt", "i");
    let mut j = job(&s, Method::Full, Engine::Auto);
    j.opts.dated_subfolders = false;
    j.opts.write_log = false;
    j.opts.include_patterns = "*.txt *.tmp".into();
    j.opts.exclude_files = "*.tmp".into();
    j.opts.exclude_dirs = vec!["skipme".into()];
    assert!(run(&j, false, "x").0);
    assert_eq!(files(&s.dst()), vec!["doc.txt", "keep/inside.txt"]);
}

#[test]
fn empty_folders_switch() {
    let s = Scratch::new("empty");
    put(&s.src(), "a.txt", "a");
    fs::create_dir_all(s.src().join("hollow")).unwrap();
    let mut j = job(&s, Method::Full, Engine::Auto);
    j.opts.dated_subfolders = false;
    j.opts.write_log = false;
    j.opts.include_empty_dirs = false;
    assert!(run(&j, false, "x").0);
    assert!(!s.dst().join("hollow").exists(), "/S skips empty folders");
}

#[test]
fn xcopy_full_and_incremental() {
    let s = Scratch::new("xcopy");
    put(&s.src(), "a.txt", "a1");
    put(&s.src(), "sub/b.txt", "b1");
    assert!(
        run(
            &job(&s, Method::Full, Engine::Xcopy),
            false,
            "2026-01-01_0100"
        )
        .0
    );
    assert_eq!(
        files(&s.dst().join("2026-01-01_0100_full")),
        vec!["a.txt", "sub/b.txt"]
    );
    assert!(!archive_bit(&s.src().join("a.txt")));

    modify(&s.src(), "a.txt", "a2");
    assert!(
        run(
            &job(&s, Method::Incremental, Engine::Xcopy),
            false,
            "2026-01-02_0100"
        )
        .0
    );
    assert_eq!(files(&s.dst().join("2026-01-02_0100_inc")), vec!["a.txt"]);
}

#[test]
fn target_inside_source_does_not_copy_itself() {
    let s = Scratch::new("nested");
    put(&s.src(), "a.txt", "a");
    let mut j = job(&s, Method::Full, Engine::Auto);
    j.target = s.src().join("backups").to_string_lossy().into_owned();
    assert!(run(&j, false, "2026-01-01_0100").0);
    let set = s.src().join("backups").join("2026-01-01_0100_full");
    assert_eq!(files(&set), vec!["a.txt"], "no backups-inside-backups");
}

#[test]
fn paths_with_spaces() {
    let s = Scratch::new("spaces");
    let src = s.root.join("My Source");
    let dst = s.root.join("My Target");
    put(&src, "a file.txt", "a");
    let mut j = job(&s, Method::Full, Engine::Auto);
    j.source = src.to_string_lossy().into_owned();
    j.target = dst.to_string_lossy().into_owned();
    j.name = "Job with spaces".into();
    assert!(run(&j, false, "2026-01-01_0100").0);
    assert_eq!(files(&dst.join("2026-01-01_0100_full")), vec!["a file.txt"]);
    assert!(
        dst.join("_logs").join("Job_with_spaces.log").exists(),
        "log written"
    );
}
