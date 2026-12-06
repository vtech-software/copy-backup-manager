//! Scenario tests for every backup method, engine and option switch.
//! Run with `cargo test`. These check the exact commands the app builds and the
//! built-in Synthetic Full engine; `e2e_tests.rs` (Windows only) runs them for real.

use crate::builtin::{
    fmt_duration, human_bytes, parse_row, robocopy_file_line, row_bytes, synthesize,
    xcopy_count_line, xcopy_file_line, SynthEvent,
};
use crate::model::{presets, Engine, Job, Method, Options, Schedule, ScheduleKind};
use crate::plan::{build_plan, display, norm, resolve_engine, Plan, Step};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const STAMP: &str = "2026-12-02_0100";

fn job(method: Method, engine: Engine) -> Job {
    Job {
        id: 1,
        name: "Test Job".into(),
        source: r"C:\Data\Projects".into(),
        target: r"E:\Backups".into(),
        method,
        engine,
        preset: None,
        opts: Options::default(),
        runs: Vec::new(),
        schedule: Schedule::default(),
    }
}

fn join(a: &str, b: &str) -> String {
    Path::new(a).join(b).to_string_lossy().into_owned()
}

/// (program, args) of step `i`.
fn exec(p: &Plan, i: usize) -> (&str, &Vec<String>) {
    match &p.steps[i] {
        Step::Exec { program, args, .. } => (program.as_str(), args),
        Step::Synthesize { .. } => panic!("step {i} is Synthesize, expected Exec"),
    }
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn plan(j: &Job) -> Plan {
    build_plan(j, false, STAMP).expect("plan should build")
}

// ---------------------------------------------------------------- methods (Robocopy)

#[test]
fn full_backup_default_options() {
    let p = plan(&job(Method::Full, Engine::Auto));
    assert_eq!(p.steps.len(), 2, "robocopy + attrib");
    let (prog, a) = exec(&p, 0);
    assert_eq!(prog, "robocopy");
    assert_eq!(a[0], r"C:\Data\Projects");
    assert_eq!(a[1], join(r"E:\Backups", &format!("{STAMP}_full")));
    for f in [
        "/E",
        "/COPY:DAT",
        "/DCOPY:T",
        "/Z",
        "/XJ",
        "/MT:16",
        "/R:2",
        "/W:5",
        "/TEE",
        "/NP",
        "/BYTES",
    ] {
        assert!(has(a, f), "missing {f}: {a:?}");
    }
    for f in ["/M", "/A", "/MIR", "/L", "/S", "/B", "/ZB", "/J"] {
        assert!(!has(a, f), "unexpected {f}");
    }
    assert!(a
        .iter()
        .any(|x| x.starts_with("/LOG+:") && x.ends_with("Test_Job.log")));
    let (prog, a) = exec(&p, 1);
    assert_eq!(prog, "attrib");
    assert_eq!(
        a,
        &vec![
            "-A".to_string(),
            r"C:\Data\Projects\*".into(),
            "/S".into(),
            "/D".into()
        ]
    );
}

#[test]
fn full_backup_without_clearing_archive_bits() {
    let mut j = job(Method::Full, Engine::Auto);
    j.opts.reset_archive_after_full = false;
    let p = plan(&j);
    assert_eq!(p.steps.len(), 1);
}

#[test]
fn incremental_uses_archive_bit_and_clears_it() {
    let p = plan(&job(Method::Incremental, Engine::Auto));
    assert_eq!(p.steps.len(), 1, "no attrib step for incremental");
    let (_, a) = exec(&p, 0);
    assert!(has(a, "/M") && !has(a, "/A"));
    assert!(a[1].ends_with(&format!("{STAMP}_inc")));
}

#[test]
fn differential_uses_archive_bit_and_keeps_it() {
    let p = plan(&job(Method::Differential, Engine::Auto));
    assert_eq!(p.steps.len(), 1);
    let (_, a) = exec(&p, 0);
    assert!(has(a, "/A") && !has(a, "/M"));
    assert!(a[1].ends_with(&format!("{STAMP}_diff")));
}

#[test]
fn mirror_copies_to_target_root_and_logs_outside_it() {
    let p = plan(&job(Method::Mirror, Engine::Auto));
    assert_eq!(p.steps.len(), 1, "no attrib step for mirror");
    let (_, a) = exec(&p, 0);
    assert!(has(a, "/MIR") && !has(a, "/E") && !has(a, "/S"));
    assert_eq!(a[1], r"E:\Backups", "mirror ignores dated folders");
    let log = a.iter().find(|x| x.starts_with("/LOG+:")).unwrap();
    assert!(
        !log.contains(r"E:\Backups"),
        "mirror log must not live inside the mirrored target: {log}"
    );
    assert!(log.contains("CopyBackupManager"));
}

#[test]
fn synthetic_full_needs_only_the_target() {
    let mut j = job(Method::SyntheticFull, Engine::Auto);
    j.source.clear();
    let p = plan(&j);
    assert_eq!(p.steps.len(), 1);
    match &p.steps[0] {
        Step::Synthesize {
            target_root,
            out_dir,
        } => {
            assert_eq!(target_root, &PathBuf::from(r"E:\Backups"));
            assert_eq!(
                out_dir,
                &Path::new(r"E:\Backups").join(format!("{STAMP}_synthfull"))
            );
        }
        _ => panic!("expected Synthesize"),
    }
}

#[test]
fn synthetic_full_ignores_forced_external_engine() {
    for e in [Engine::Robocopy, Engine::Xcopy] {
        let p = plan(&job(Method::SyntheticFull, e));
        assert!(matches!(p.steps[0], Step::Synthesize { .. }));
        assert!(p.warnings.iter().any(|w| w.contains("built-in engine")));
    }
}

// ---------------------------------------------------------------- dry run

#[test]
fn dry_run_lists_only_and_writes_nothing() {
    for m in [
        Method::Full,
        Method::Incremental,
        Method::Differential,
        Method::Mirror,
    ] {
        let p = build_plan(&job(m, Engine::Auto), true, STAMP).unwrap();
        assert_eq!(p.steps.len(), 1, "{m:?}: no attrib on dry run");
        let (_, a) = exec(&p, 0);
        assert!(has(a, "/L"), "{m:?}: /L missing");
        assert!(
            !a.iter().any(|x| x.starts_with("/LOG")),
            "{m:?}: dry run must not write a log"
        );
        assert!(
            p.prep_dirs.is_empty(),
            "{m:?}: dry run must not create folders"
        );
    }
    let p = build_plan(&job(Method::Full, Engine::Xcopy), true, STAMP).unwrap();
    assert!(has(exec(&p, 0).1, "/L"));
}

// ---------------------------------------------------------------- every option switch (Robocopy)

#[test]
fn option_switches_map_to_robocopy_flags() {
    let base = job(Method::Full, Engine::Robocopy);
    let args = |f: &dyn Fn(&mut Options)| {
        let mut j = base.clone();
        f(&mut j.opts);
        exec(&plan(&j), 0).1.clone()
    };
    let a = args(&|o| o.include_empty_dirs = false);
    assert!(has(&a, "/S") && !has(&a, "/E"));
    assert!(has(&args(&|o| o.copy_attrs_timestamps = false), "/COPY:D"));
    assert!(has(&args(&|o| o.copy_permissions = true), "/COPY:DATS"));
    assert!(has(
        &args(&|o| {
            o.copy_attrs_timestamps = false;
            o.copy_permissions = true
        }),
        "/COPY:DS"
    ));
    assert!(!has(&args(&|o| o.copy_dir_timestamps = false), "/DCOPY:T"));
    let a = args(&|o| o.backup_mode = true);
    assert!(has(&a, "/ZB") && !has(&a, "/Z") && !has(&a, "/B"));
    let a = args(&|o| {
        o.restartable = false;
        o.backup_mode = true
    });
    assert!(has(&a, "/B") && !has(&a, "/ZB"));
    let a = args(&|o| o.restartable = false);
    assert!(!has(&a, "/Z") && !has(&a, "/B") && !has(&a, "/ZB"));
    assert!(!has(&args(&|o| o.skip_junctions = false), "/XJ"));
    assert!(has(&args(&|o| o.unbuffered = true), "/J"));
    assert!(!args(&|o| o.threads = 1)
        .iter()
        .any(|x| x.starts_with("/MT")));
    assert!(
        has(&args(&|o| o.threads = 500), "/MT:128"),
        "threads clamp at 128"
    );
    let a = args(&|o| {
        o.retries = 0;
        o.wait_secs = 0
    });
    assert!(has(&a, "/R:0") && has(&a, "/W:0"));
    assert!(!args(&|o| o.write_log = false)
        .iter()
        .any(|x| x.starts_with("/LOG") || x == "/TEE"));
}

#[test]
fn dated_folder_switch() {
    let mut j = job(Method::Full, Engine::Auto);
    j.opts.dated_subfolders = false;
    assert_eq!(exec(&plan(&j), 0).1[1], r"E:\Backups");
}

#[test]
fn file_and_folder_filters() {
    let mut j = job(Method::Incremental, Engine::Auto);
    j.opts.include_patterns = "*.docx  *.pdf".into();
    j.opts.exclude_files = "*.tmp ~$*".into();
    j.opts.exclude_dirs = vec!["node_modules".into(), "Old Stuff".into()];
    let p = plan(&j);
    let (_, a) = exec(&p, 0);
    assert_eq!(
        &a[2..4],
        &["*.docx".to_string(), "*.pdf".into()],
        "include patterns follow source/target"
    );
    let xf = a.iter().position(|x| x == "/XF").unwrap();
    assert_eq!(&a[xf + 1..xf + 3], &["*.tmp".to_string(), "~$*".into()]);
    let xd = a.iter().position(|x| x == "/XD").unwrap();
    assert_eq!(a[xd + 1], join(r"C:\Data\Projects", "node_modules"));
    assert_eq!(a[xd + 2], join(r"C:\Data\Projects", "Old Stuff"));
    // A path with a space is quoted in the preview.
    assert!(display(&p.steps[0]).contains("\"") || !cfg!(windows));
}

// ---------------------------------------------------------------- engines

#[test]
fn auto_engine_picks_robocopy() {
    for m in [
        Method::Full,
        Method::Incremental,
        Method::Differential,
        Method::Mirror,
    ] {
        let (e, _, w) = resolve_engine(&job(m, Engine::Auto));
        assert_eq!(e, Engine::Robocopy, "{m:?}");
        assert!(w.is_empty());
    }
}

#[test]
fn builtin_engine_falls_back_to_robocopy_for_non_synthetic() {
    let p = plan(&job(Method::Full, Engine::BuiltIn));
    assert_eq!(exec(&p, 0).0, "robocopy");
    assert!(p.warnings.iter().any(|w| w.contains("Synthetic Full only")));
}

#[test]
fn xcopy_methods_and_switches() {
    let p = plan(&job(Method::Full, Engine::Xcopy));
    let (prog, a) = exec(&p, 0);
    assert_eq!(prog, "xcopy");
    assert_eq!(
        a[1],
        format!("{}\\", join(r"E:\Backups", &format!("{STAMP}_full")))
    );
    for f in ["/E", "/I", "/Y", "/C", "/H", "/K", "/Z"] {
        assert!(has(a, f), "xcopy missing {f}");
    }
    assert!(
        matches!(p.steps[0], Step::Exec { ok_max: 1, .. }),
        "xcopy exit 1 (no files) is OK"
    );
    assert_eq!(
        exec(&p, 1).0,
        "attrib",
        "full via xcopy still clears archive bits"
    );

    assert!(has(
        exec(&plan(&job(Method::Incremental, Engine::Xcopy)), 0).1,
        "/M"
    ));
    assert!(has(
        exec(&plan(&job(Method::Differential, Engine::Xcopy)), 0).1,
        "/A"
    ));

    let mut j = job(Method::Full, Engine::Xcopy);
    j.opts.copy_permissions = true;
    j.opts.unbuffered = true;
    j.opts.include_empty_dirs = false;
    j.opts.copy_attrs_timestamps = false;
    j.opts.restartable = false;
    let pl = plan(&j);
    let (_, a) = exec(&pl, 0);
    assert!(has(a, "/O") && has(a, "/X") && has(a, "/J") && has(a, "/S"));
    assert!(!has(a, "/E") && !has(a, "/H") && !has(a, "/K") && !has(a, "/Z"));
}

#[test]
fn xcopy_warns_about_unsupported_options() {
    let mut j = job(Method::Full, Engine::Xcopy);
    j.opts.include_patterns = "*.pdf".into();
    j.opts.exclude_dirs = vec!["x".into()];
    let w = plan(&j).warnings;
    assert!(w.iter().any(|w| w.contains("single-threaded")));
    assert!(w.iter().any(|w| w.contains("exclusions")));
    assert!(w.iter().any(|w| w.contains("Only these files")));
    assert!(w.iter().any(|w| w.contains("log file")));
}

#[test]
fn xcopy_cannot_mirror_so_robocopy_is_used() {
    let p = plan(&job(Method::Mirror, Engine::Xcopy));
    let (prog, a) = exec(&p, 0);
    assert_eq!(prog, "robocopy");
    assert!(has(a, "/MIR"));
    assert!(p.warnings.iter().any(|w| w.contains("can't mirror")));
}

#[test]
fn xcopy_to_drive_root_has_single_backslash() {
    let mut j = job(Method::Full, Engine::Xcopy);
    j.target = r"E:\".into();
    j.opts.dated_subfolders = false;
    assert_eq!(exec(&plan(&j), 0).1[1], r"E:\");
}

// ---------------------------------------------------------------- safety checks

#[test]
fn missing_paths_are_errors() {
    let mut j = job(Method::Full, Engine::Auto);
    j.target = "  ".into();
    assert!(build_plan(&j, false, STAMP).is_err());
    let mut j = job(Method::Full, Engine::Auto);
    j.source.clear();
    assert!(build_plan(&j, false, STAMP).is_err());
}

#[test]
fn same_source_and_target_is_an_error() {
    let mut j = job(Method::Full, Engine::Auto);
    j.target = r"c:\data\projects\".into();
    assert!(build_plan(&j, false, STAMP).is_err());
}

#[test]
fn target_inside_source_is_skipped_automatically() {
    let mut j = job(Method::Full, Engine::Auto);
    j.target = r"C:\Data\Projects\Backups".into();
    let p = plan(&j);
    let (_, a) = exec(&p, 0);
    let xd = a.iter().position(|x| x == "/XD").expect("/XD added");
    assert!(a[xd + 1..].iter().any(|x| x == r"C:\Data\Projects\Backups"));
    assert!(p
        .warnings
        .iter()
        .any(|w| w.contains("skipped automatically")));
}

#[test]
fn mirror_into_parent_of_source_is_blocked() {
    let mut j = job(Method::Mirror, Engine::Auto);
    j.source = r"E:\Backups\Docs".into();
    let err = build_plan(&j, false, STAMP).err().expect("must be blocked");
    assert!(err.contains("delete the source"));
    // A normal (non-purging) copy into the parent is allowed.
    j.method = Method::Full;
    assert!(build_plan(&j, false, STAMP).is_ok());
}

#[test]
fn path_normalising() {
    assert_eq!(norm(r"D:\"), r"D:\");
    assert_eq!(norm("D:"), r"D:\");
    assert_eq!(norm(r"  C:\x\  "), r"C:\x");
    assert_eq!(norm(r"\\server\share\"), r"\\server\share");
    let mut j = job(Method::Full, Engine::Auto);
    j.source = r"D:\".into();
    let p = plan(&j);
    assert_eq!(exec(&p, 1).1[1], r"D:\*", "attrib on a drive root");
}

#[test]
fn log_file_name_is_sanitised() {
    let mut j = job(Method::Full, Engine::Auto);
    j.name = "Nightly: C/D drives?".into();
    let a = exec(&plan(&j), 0).1.clone();
    let log = a.iter().find(|x| x.starts_with("/LOG+:")).unwrap();
    assert!(log.ends_with("Nightly__C_D_drives_.log"), "{log}");
}

// ---------------------------------------------------------------- presets and schedule

#[test]
fn every_preset_builds_a_valid_plan() {
    for p in presets() {
        let mut j = Job::from_preset(1, &p);
        j.source = r"C:\Data".into();
        j.target = r"E:\Backups".into();
        let pl = build_plan(&j, false, STAMP).unwrap_or_else(|e| panic!("{}: {e}", p.name));
        assert!(!pl.steps.is_empty(), "{}", p.name);
        assert!(
            !j.differs_from(&p),
            "{}: fresh job matches its preset",
            p.name
        );
        j.opts.threads += 1;
        assert!(j.differs_from(&p), "{}: edit shows as Modified", p.name);
    }
}

#[test]
fn schedule_descriptions() {
    let mut s = Schedule::default();
    assert_eq!(s.describe(), "Manual");
    s.kind = ScheduleKind::Daily;
    assert_eq!(s.describe(), "Daily 02:00");
    s.kind = ScheduleKind::Weekly;
    s.weekday = 6;
    assert_eq!(s.describe(), "Weekly Sunday 02:00");
}

// ---------------------------------------------------------------- Robocopy summary parsing

#[test]
fn robocopy_summary_rows() {
    assert_eq!(
        parse_row("        16        16         0         0         0         0"),
        vec!["16", "16", "0", "0", "0", "0"]
    );
    assert_eq!(
        parse_row("   83.14 m   83.14 m         0         0         0         0"),
        vec!["83.14 MB", "83.14 MB", "0", "0", "0", "0"]
    );
    assert!(
        parse_row(" *.*").is_empty(),
        "header 'Files : *.*' is not a summary row"
    );
}

// ---------------------------------------------------------------- built-in Synthetic Full engine

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cbm_test_{}_{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn read(root: &Path, rel: &str) -> Option<String> {
    fs::read_to_string(root.join(rel)).ok()
}

#[test]
fn synthetic_full_merges_full_and_following_incrementals() {
    let t = scratch("synth");
    put(&t, "2026-01-01_0100_full/a.txt", "a1");
    put(&t, "2026-01-01_0100_full/sub/b.txt", "b1");
    put(&t, "2026-01-02_0100_inc/a.txt", "a2");
    put(&t, "2026-01-02_1200_diff/a.txt", "from-diff"); // differentials are not part of the chain
    put(&t, "2026-01-03_0100_inc/sub/c.txt", "c3");
    put(&t, "_logs/x.log", "log");
    let out = t.join("2026-01-04_0100_synthfull");
    let cancel = AtomicBool::new(false);
    let msg = synthesize(&t, &out, false, &cancel, &|_| {}, &mut |_| {}).unwrap();
    assert!(msg.contains("3 sets"), "{msg}");
    assert_eq!(
        read(&out, "a.txt").as_deref(),
        Some("a2"),
        "newest incremental wins"
    );
    assert_eq!(
        read(&out, "sub/b.txt").as_deref(),
        Some("b1"),
        "unchanged file from full"
    );
    assert_eq!(
        read(&out, "sub/c.txt").as_deref(),
        Some("c3"),
        "new file from later incremental"
    );
    assert!(read(&out, "x.log").is_none());
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn synthetic_full_starts_from_newest_full() {
    let t = scratch("synth2");
    put(&t, "2026-01-01_0100_full/old.txt", "old");
    put(&t, "2026-01-02_0100_inc/old-inc.txt", "x");
    put(&t, "2026-01-08_0100_full/new.txt", "new");
    put(&t, "2026-01-09_0100_inc/new-inc.txt", "y");
    let out = t.join("2026-01-10_0100_synthfull");
    synthesize(
        &t,
        &out,
        false,
        &AtomicBool::new(false),
        &|_| {},
        &mut |_| {},
    )
    .unwrap();
    assert!(read(&out, "new.txt").is_some() && read(&out, "new-inc.txt").is_some());
    assert!(read(&out, "old.txt").is_none() && read(&out, "old-inc.txt").is_none());

    // The synthetic full then becomes the base for the next one.
    put(&t, "2026-01-11_0100_inc/later.txt", "z");
    let out2 = t.join("2026-01-12_0100_synthfull");
    let msg = synthesize(
        &t,
        &out2,
        false,
        &AtomicBool::new(false),
        &|_| {},
        &mut |_| {},
    )
    .unwrap();
    assert!(msg.contains("2 sets"), "{msg}");
    assert!(read(&out2, "new.txt").is_some() && read(&out2, "later.txt").is_some());
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn synthetic_full_dry_run_and_errors() {
    let t = scratch("synth3");
    put(&t, "2026-01-01_0100_full/a.txt", "a");
    let out = t.join("2026-01-02_0100_synthfull");
    let msg = synthesize(
        &t,
        &out,
        true,
        &AtomicBool::new(false),
        &|_| {},
        &mut |_| {},
    )
    .unwrap();
    assert!(msg.starts_with("Would merge 1 sets"));
    assert!(!out.exists(), "dry run creates nothing");

    let empty = scratch("synth4");
    put(&empty, "2026-01-02_0100_inc/a.txt", "a");
    assert!(
        synthesize(
            &empty,
            &out,
            false,
            &AtomicBool::new(false),
            &|_| {},
            &mut |_| {}
        )
        .is_err(),
        "no full set -> error"
    );
    assert!(synthesize(
        &t.join("missing"),
        &out,
        false,
        &AtomicBool::new(false),
        &|_| {},
        &mut |_| {}
    )
    .is_err());
    let _ = fs::remove_dir_all(&t);
    let _ = fs::remove_dir_all(&empty);
}

// ---------------------------------------------------------------- live progress parsing

#[test]
fn robocopy_file_lines_feed_the_progress_bar() {
    assert_eq!(
        robocopy_file_line("\t    New File  \t\t   401238\tC:\\temp1\\_Ebay\\page 1.png"),
        Some((r"C:\temp1\_Ebay\page 1.png".to_string(), 401238))
    );
    assert_eq!(
        robocopy_file_line("\t    Newer     \t\t       12\tD:\\a.txt"),
        Some((r"D:\a.txt".to_string(), 12))
    );
    assert_eq!(
        robocopy_file_line("\t  100%  \t\t       12\t\\\\nas\\share\\a.txt").map(|x| x.1),
        Some(12)
    );
    assert!(
        robocopy_file_line("\t  New Dir          3\tC:\\temp1\\sub\\").is_none(),
        "folder line"
    );
    assert!(
        robocopy_file_line("\t\tNew Dir  \t\t 3\tC:\\temp1\\sub\\").is_none(),
        "folder line"
    );
    assert!(
        robocopy_file_line("\t    *EXTRA File \t\t  5\tE:\\old.txt").is_none(),
        "mirror deletion"
    );
    assert!(
        robocopy_file_line("   Source : C:\\temp1\\").is_none(),
        "header"
    );
    assert!(
        robocopy_file_line("    Files :        16        16").is_none(),
        "summary"
    );
}

#[test]
fn xcopy_lines() {
    assert_eq!(
        xcopy_file_line(r"C:\src\a.txt").as_deref(),
        Some(r"C:\src\a.txt")
    );
    assert!(xcopy_file_line("2 File(s) copied").is_none());
    assert_eq!(xcopy_count_line("2 File(s) copied"), Some(2));
    assert_eq!(xcopy_count_line("15 File(s)"), Some(15));
    assert_eq!(xcopy_count_line("Does E:\\x specify a file name"), None);
}

#[test]
fn number_formatting() {
    assert_eq!(human_bytes(512), "512 bytes");
    assert_eq!(human_bytes(87_178_283), "83.1 MB");
    assert_eq!(human_bytes(5 * 1024 * 1024 * 1024), "5.0 GB");
    assert_eq!(human_bytes(300 * 1024 * 1024), "300 MB");
    assert_eq!(fmt_duration(std::time::Duration::from_secs(7)), "0:07");
    assert_eq!(fmt_duration(std::time::Duration::from_secs(750)), "12:30");
    assert_eq!(
        fmt_duration(std::time::Duration::from_secs(3723)),
        "1:02:03"
    );
    assert_eq!(row_bytes("87178283"), Some(87_178_283));
    assert_eq!(row_bytes("1.5 MB"), Some(1_572_864));
    assert_eq!(row_bytes("x"), None);
}

#[test]
fn synthetic_full_reports_progress() {
    let t = scratch("synthprog");
    put(&t, "2026-01-01_0100_full/a.txt", "aaaa");
    put(&t, "2026-01-02_0100_inc/b.txt", "bb");
    let (mut total, mut done, mut bytes) = (None, 0, 0);
    synthesize(
        &t,
        &t.join("2026-01-03_0100_synthfull"),
        false,
        &AtomicBool::new(false),
        &|_| {},
        &mut |ev| match ev {
            SynthEvent::Total { files, bytes } => total = Some((files, bytes)),
            SynthEvent::File { bytes: b, .. } => {
                done += 1;
                bytes += b;
            }
        },
    )
    .unwrap();
    assert_eq!(total, Some((2, 6)));
    assert_eq!((done, bytes), (2, 6));
    let _ = fs::remove_dir_all(&t);
}
