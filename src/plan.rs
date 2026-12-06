//! Turns a Job into a concrete plan: which engine runs, why, and the exact commands.

use crate::model::{Engine, Job, Method};
use std::path::{Path, PathBuf};

pub enum Step {
    /// Run an external program (robocopy, xcopy, attrib).
    Exec {
        program: String,
        args: Vec<String>,
        /// Highest exit code that still means success (robocopy: 0-7 are OK).
        ok_max: i32,
    },
    /// Built-in engine: merge the last full + following incrementals into `out_dir`.
    Synthesize {
        target_root: PathBuf,
        out_dir: PathBuf,
    },
}

pub struct Plan {
    pub warnings: Vec<String>,
    pub steps: Vec<Step>,
    /// Folders to create before running (e.g. the log folder).
    pub prep_dirs: Vec<PathBuf>,
}

/// Decide which engine actually runs, with a plain-language reason and any warnings.
pub fn resolve_engine(job: &Job) -> (Engine, String, Vec<String>) {
    let mut warn = Vec::new();
    if job.method == Method::SyntheticFull {
        if matches!(job.engine, Engine::Robocopy | Engine::Xcopy) {
            warn.push(
                "Robocopy and Xcopy can't build a synthetic full; the built-in engine is used."
                    .into(),
            );
        }
        return (
            Engine::BuiltIn,
            "Synthetic Full is assembled on the target from existing backup sets, so the built-in engine does it without touching the source.".into(),
            warn,
        );
    }
    match job.engine {
        Engine::Xcopy if job.method == Method::Mirror => {
            warn.push("Xcopy can't mirror (it never deletes extra files); Robocopy is used instead.".into());
            (Engine::Robocopy, "Mirror needs Robocopy's /MIR.".into(), warn)
        }
        Engine::Xcopy => {
            if job.opts.threads > 1 {
                warn.push("Xcopy is single-threaded; the Threads setting is ignored.".into());
            }
            if !job.opts.exclude_dirs.is_empty() || !job.opts.exclude_files.trim().is_empty() {
                warn.push("Xcopy exclusions aren't supported here; excluded items will be copied.".into());
            }
            (
                Engine::Xcopy,
                "Chosen manually. Xcopy is the legacy tool: no multithreading, retries or mirroring.".into(),
                warn,
            )
        }
        Engine::BuiltIn => {
            warn.push("The built-in engine currently handles Synthetic Full only; Robocopy is used for this method.".into());
            (Engine::Robocopy, "Fallback to Robocopy.".into(), warn)
        }
        Engine::Robocopy => (Engine::Robocopy, "Chosen manually.".into(), warn),
        Engine::Auto => (
            Engine::Robocopy,
            "Robocopy ships with Windows and supports restartable, multithreaded copies, retries, exclusions and mirroring. Xcopy has none of those.".into(),
            warn,
        ),
    }
}

/// Clean a user-typed path: trim spaces and trailing slashes, but keep drive roots ("D:\").
pub fn norm(p: &str) -> String {
    let t = p.trim().trim_end_matches(['\\', '/']);
    if t.ends_with(':') {
        format!("{t}\\")
    } else {
        t.to_string()
    }
}

/// Where this run writes on the target.
pub fn run_destination(job: &Job, stamp: &str) -> String {
    let target = norm(&job.target);
    let dated = job.opts.dated_subfolders
        && matches!(
            job.method,
            Method::Full | Method::Incremental | Method::Differential
        );
    if dated {
        Path::new(&target)
            .join(format!("{stamp}_{}", job.method.tag()))
            .to_string_lossy()
            .into_owned()
    } else {
        target
    }
}

pub fn build_plan(job: &Job, dry: bool, stamp: &str) -> Result<Plan, String> {
    let src = norm(&job.source);
    let target = norm(&job.target);
    if target.is_empty() {
        return Err("Choose a target folder first.".into());
    }
    let (engine, _reason, mut warnings) = resolve_engine(job);
    let mut steps = Vec::new();
    let mut prep_dirs = Vec::new();

    if job.method == Method::SyntheticFull {
        steps.push(Step::Synthesize {
            target_root: PathBuf::from(&target),
            out_dir: Path::new(&target).join(format!("{stamp}_synthfull")),
        });
        return Ok(Plan {
            warnings,
            steps,
            prep_dirs,
        });
    }

    if src.is_empty() {
        return Err("Choose a source folder first.".into());
    }
    if !Path::new(&src).exists() {
        warnings.push(format!("Source folder not found: {src}"));
    }
    let s_low = src.to_lowercase();
    let t_low = target.to_lowercase();
    let target_inside_source =
        t_low == s_low || t_low.starts_with(&format!("{}\\", s_low.trim_end_matches('\\')));
    if t_low == s_low {
        return Err("Source and target are the same folder.".into());
    }
    let source_inside_target = s_low.starts_with(&format!("{}\\", t_low.trim_end_matches('\\')));
    if source_inside_target && job.method == Method::Mirror {
        return Err("The source is inside the target. A mirror would delete the source folder itself; choose another target.".into());
    }

    let dest = run_destination(job, stamp);
    let o = &job.opts;

    match engine {
        Engine::Xcopy => {
            if target_inside_source {
                warnings.push("Target is inside the source and Xcopy can't skip it; the backup would copy itself. Use Robocopy or pick another target.".into());
            }
            if !o.include_patterns.trim().is_empty() {
                warnings.push("Xcopy ignores \"Only these files\"; all files are copied.".into());
            }
            if o.write_log && !dry {
                warnings.push(
                    "Xcopy can't write a log file; its output still shows in the app.".into(),
                );
            }
            // Trailing backslash tells Xcopy the destination is a folder (don't double it on "E:\\").
            let dest_dir = if dest.ends_with('\\') {
                dest.clone()
            } else {
                format!("{dest}\\")
            };
            let mut a = vec![src.clone(), dest_dir];
            a.push(if o.include_empty_dirs { "/E" } else { "/S" }.into());
            a.extend(["/I", "/Y", "/C"].map(String::from));
            if o.copy_attrs_timestamps {
                a.extend(["/H", "/K"].map(String::from));
            }
            if o.copy_permissions {
                a.extend(["/O", "/X"].map(String::from));
            }
            match job.method {
                Method::Incremental => a.push("/M".into()),
                Method::Differential => a.push("/A".into()),
                _ => {}
            }
            if o.restartable {
                a.push("/Z".into());
            }
            if o.unbuffered {
                a.push("/J".into());
            }
            if dry {
                a.push("/L".into());
            }
            steps.push(Step::Exec {
                program: "xcopy".into(),
                args: a,
                ok_max: 1,
            });
        }
        _ => {
            let mut a = vec![src.clone(), dest.clone()];
            a.extend(o.include_patterns.split_whitespace().map(String::from));
            if job.method == Method::Mirror {
                a.push("/MIR".into());
            } else {
                a.push(if o.include_empty_dirs { "/E" } else { "/S" }.into());
            }
            match job.method {
                Method::Incremental => a.push("/M".into()),
                Method::Differential => a.push("/A".into()),
                _ => {}
            }
            let mut flags = String::from("D");
            if o.copy_attrs_timestamps {
                flags.push_str("AT");
            }
            if o.copy_permissions {
                flags.push('S');
            }
            a.push(format!("/COPY:{flags}"));
            if o.copy_dir_timestamps {
                a.push("/DCOPY:T".into());
            }
            match (o.restartable, o.backup_mode) {
                (true, true) => a.push("/ZB".into()),
                (true, false) => a.push("/Z".into()),
                (false, true) => a.push("/B".into()),
                _ => {}
            }
            if o.skip_junctions {
                a.push("/XJ".into());
            }
            if o.unbuffered {
                a.push("/J".into());
            }
            if o.threads > 1 {
                a.push(format!("/MT:{}", o.threads.min(128)));
            }
            a.push(format!("/R:{}", o.retries));
            a.push(format!("/W:{}", o.wait_secs));
            let xf: Vec<String> = o
                .exclude_files
                .split_whitespace()
                .map(String::from)
                .collect();
            if !xf.is_empty() {
                a.push("/XF".into());
                a.extend(xf);
            }
            let mut xd: Vec<String> = o
                .exclude_dirs
                .iter()
                .map(|d| Path::new(&src).join(d).to_string_lossy().into_owned())
                .collect();
            if target_inside_source {
                // Skip the backup folder itself so the copy doesn't recurse into its own output.
                xd.push(target.clone());
                warnings.push("Target is inside the source; it is skipped automatically.".into());
            }
            if !xd.is_empty() {
                a.push("/XD".into());
                a.extend(xd);
            }
            // Dry runs change nothing, so they don't write a log file either.
            if o.write_log && !dry {
                let safe: String = job
                    .name
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() || c == '-' || c == '_' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                // A mirror would purge a log folder kept inside its target, so mirror logs live
                // in the app's data folder instead.
                let log_dir = if job.method == Method::Mirror {
                    crate::settings::data_dir().join("logs")
                } else {
                    Path::new(&target).join("_logs")
                };
                let log = log_dir.join(format!("{safe}.log"));
                prep_dirs.push(log_dir);
                a.push(format!("/LOG+:{}", log.to_string_lossy()));
                a.push("/TEE".into());
            }
            a.push("/NP".into());
            a.push("/BYTES".into()); // sizes as plain numbers for the progress bar
            if dry {
                a.push("/L".into());
            }
            steps.push(Step::Exec {
                program: "robocopy".into(),
                args: a,
                ok_max: 7,
            });
        }
    }

    if job.method == Method::Full && o.reset_archive_after_full && !dry {
        steps.push(Step::Exec {
            program: "attrib".into(),
            args: vec![
                "-A".into(),
                format!("{}\\*", src.trim_end_matches('\\')),
                "/S".into(),
                "/D".into(),
            ],
            ok_max: 0,
        });
    }

    Ok(Plan {
        warnings,
        steps,
        prep_dirs,
    })
}

fn quote(s: &str) -> String {
    if s.contains(' ') || s.contains('\t') {
        format!("\"{s}\"")
    } else {
        s.to_string()
    }
}

pub fn display(step: &Step) -> String {
    match step {
        Step::Exec { program, args, .. } => {
            let mut s = program.clone();
            for a in args {
                s.push(' ');
                s.push_str(&quote(a));
            }
            s
        }
        Step::Synthesize {
            target_root,
            out_dir,
        } => format!(
            "[built-in] merge last full + incrementals in {} -> {}",
            target_root.display(),
            out_dir.display()
        ),
    }
}
