//! Pure-std helpers with no GUI dependencies: the built-in Synthetic Full engine, Robocopy/Xcopy
//! output parsing and number formatting. Kept separate so they can be unit-tested on their own.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Progress events from the built-in engine.
pub enum SynthEvent<'a> {
    /// How much will be copied in total (counted before copying starts).
    Total { files: u64, bytes: u64 },
    /// One file has just been copied.
    File { path: &'a Path, bytes: u64 },
}

/// Built-in engine: merge the newest full (or synthetic full) with every incremental after it.
pub fn synthesize(
    root: &Path,
    out: &Path,
    dry: bool,
    cancel: &AtomicBool,
    send: &dyn Fn(String),
    on_event: &mut dyn FnMut(SynthEvent),
) -> Result<String, String> {
    let mut sets: Vec<String> = fs::read_dir(root)
        .map_err(|e| format!("Can't read target {}: {e}", root.display()))?
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with("_full") || n.ends_with("_inc") || n.ends_with("_synthfull"))
        .collect();
    sets.sort();
    let base = sets
        .iter()
        .rposition(|s| s.ends_with("_full") || s.ends_with("_synthfull"))
        .ok_or("No full backup set (folder ending in _full) found on the target.")?;
    let chain: Vec<&String> = sets[base..]
        .iter()
        .enumerate()
        .filter(|(i, s)| *i == 0 || s.ends_with("_inc"))
        .map(|(_, s)| s)
        .collect();
    for s in &chain {
        send(format!("  include set: {s}"));
    }
    if chain.len() == 1 {
        send("  No incrementals after the last full; the result will equal that full.".into());
    }
    let (mut files, mut bytes) = (0u64, 0u64);
    for s in &chain {
        count_tree(&root.join(s.as_str()), &mut files, &mut bytes);
    }
    on_event(SynthEvent::Total { files, bytes });
    if dry {
        return Ok(format!(
            "Would merge {} sets into {} ({files} files, {})",
            chain.len(),
            out.display(),
            human_bytes(bytes)
        ));
    }
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let mut count = 0u64;
    for s in &chain {
        send(format!("  merging {s} ..."));
        copy_tree(&root.join(s.as_str()), out, &mut count, cancel, on_event)
            .map_err(|e| e.to_string())?;
        if cancel.load(Ordering::SeqCst) {
            return Err("Cancelled".into());
        }
    }
    Ok(format!(
        "Synthetic full built: {count} files from {} sets",
        chain.len()
    ))
}

fn count_tree(dir: &Path, files: &mut u64, bytes: &mut u64) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => count_tree(&e.path(), files, bytes),
                Ok(_) => {
                    *files += 1;
                    *bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
                }
                Err(_) => {}
            }
        }
    }
}

fn copy_tree(
    src: &Path,
    dst: &Path,
    count: &mut u64,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(SynthEvent),
) -> std::io::Result<()> {
    for entry in fs::read_dir(src)? {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            fs::create_dir_all(&to)?;
            copy_tree(&entry.path(), &to, count, cancel, on_event)?;
        } else {
            let n = fs::copy(entry.path(), &to)?;
            *count += 1;
            on_event(SynthEvent::File {
                path: &entry.path(),
                bytes: n,
            });
        }
    }
    Ok(())
}

/// Parse a Robocopy summary row ("16  16  0  0  0  0" or "83.14 m  83.14 m  0 ...").
/// Sizes with a unit letter become one value ("83.14 MB"). Returns empty if the row isn't numeric.
pub fn parse_row(rest: &str) -> Vec<String> {
    let toks: Vec<&str> = rest.split_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        if toks[i].parse::<f64>().is_err() {
            return Vec::new();
        }
        match toks.get(i + 1) {
            Some(u) if matches!(*u, "k" | "m" | "g" | "t") => {
                out.push(format!("{} {}B", toks[i], u.to_uppercase()));
                i += 2;
            }
            _ => {
                out.push(toks[i].to_string());
                i += 1;
            }
        }
    }
    out
}

/// A Robocopy per-file line, e.g. "\t    New File  \t\t   401238\tC:\src\a.png".
/// Returns (path, size) for files being copied; None for folders, deletions, headers and summaries.
pub fn robocopy_file_line(line: &str) -> Option<(String, u64)> {
    let fields: Vec<&str> = line
        .split('\t')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .collect();
    if fields.len() < 2 {
        return None;
    }
    let path = *fields.last()?;
    if !is_abs_path(path) || path.ends_with('\\') {
        return None; // folder lines end with a backslash
    }
    let class = fields[0];
    if class.contains("EXTRA") || class.contains("Dir") {
        return None; // purge lines (*EXTRA File) and folder counts
    }
    let size = fields[fields.len() - 2].parse::<u64>().unwrap_or(0);
    Some((path.to_string(), size))
}

/// An Xcopy per-file line is just the source path ("C:\src\a.txt").
pub fn xcopy_file_line(line: &str) -> Option<String> {
    let t = line.trim();
    if is_abs_path(t) && !t.ends_with('\\') {
        Some(t.to_string())
    } else {
        None
    }
}

/// Xcopy's closing line: "12 File(s) copied" (or "12 File(s)" with /L).
pub fn xcopy_count_line(line: &str) -> Option<u64> {
    let t = line.trim();
    let (n, rest) = t.split_once(' ')?;
    if rest.starts_with("File(s)") {
        n.parse().ok()
    } else {
        None
    }
}

fn is_abs_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\')
        || s.starts_with("\\\\")
}

/// "83.1 MB", "512 bytes", "1.25 GB".
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1024 {
        return format!("{n} bytes");
    }
    let mut v = n as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// "0:07", "12:30", "1:02:03".
pub fn fmt_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// A summary-row value as bytes: plain numbers (from /BYTES) or "83.14 MB" style.
pub fn row_bytes(v: &str) -> Option<u64> {
    if let Ok(n) = v.parse::<u64>() {
        return Some(n);
    }
    let (num, unit) = v.split_once(' ')?;
    let n: f64 = num.parse().ok()?;
    let mult = match unit {
        "KB" => 1024f64,
        "MB" => 1024f64.powi(2),
        "GB" => 1024f64.powi(3),
        "TB" => 1024f64.powi(4),
        _ => return None,
    };
    Some((n * mult) as u64)
}
