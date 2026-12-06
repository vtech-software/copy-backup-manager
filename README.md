# Copy/Backup Manager

A standalone Windows GUI (Rust + egui) for copying and backing up large sets of files.
It builds the right Robocopy or Xcopy command for you and runs it. A built-in engine handles synthetic fulls.

Layout: **Options B + C**. The job manager dashboard (nav rail · job list · job editor · engine & command panel · status bar) is the main window. A step-by-step wizard creates new jobs and edits existing ones.

## Build (Windows)

1. Install Rust from https://rustup.rs (choose the default MSVC toolchain).
   If it asks for the Visual Studio C++ Build Tools, install them with the "Desktop development with C++" workload.
2. Open a terminal in this folder and run:

   ```
   cargo build --release
   ```

3. The program is `target\release\copy-backup-manager.exe`. It's a single standalone .exe you can copy anywhere.

`cargo run` gives a debug build that also opens a console window, which is handy for troubleshooting.

## What's in this first version

- **Wizard** (opens on first launch, from **+ New job**, from a preset's "New job from preset…", or "Edit in wizard…"):
  1 Preset → 2 Source & target → 3 Backup method (cards showing run time, space and restore effort) → 4 Options & filters →
  5 Schedule → 6 Review & run (Save job / Save & dry run / Save & run now). A summary with a live command preview stays on the right.
  "Switch to advanced view" saves the job and opens it on the dashboard.

- **Jobs**: create, duplicate and delete jobs. They save automatically to `%APPDATA%\CopyBackupManager\jobs.json`.
- **Presets** (built in): Full, Nightly incremental, Weekly differential, Mirror, Synthetic full,
  Fast bulk copy, and Server migration with permissions. Start a job from any preset, or apply one to a job.
  If you change something, the job shows **Modified** and you can reset it to the preset.
- **Source / Target**: type a path or use **Browse…**. The source pane lists top-level folders; untick one to exclude it.
  The target pane lists existing backup sets.
- **Methods**
  | Method | How it runs |
  |---|---|
  | Full | `robocopy /E` into `<target>\<date>_full`, then clears archive bits on the source (option) |
  | Incremental | `robocopy /E /M`: copies files with the archive bit set, then clears it |
  | Differential | `robocopy /E /A`: copies files with the archive bit set and leaves it set |
  | Mirror | `robocopy /MIR` straight into the target. You must confirm first, because it deletes extra files |
  | Synthetic Full | Built-in: merges the newest `_full` set with the `_inc` sets after it into `<date>_synthfull` |
- **Engine**: Auto (recommended), Robocopy, Xcopy or Built-in. The panel shows which engine will run, why, and any warnings.
- **Command preview**: the exact command(s), with a Copy button.
- **Dry run** (`/L`): lists what would happen without changing anything.
- **Text size** (70–200%): A− / A+ at the bottom of the left menu, Ctrl + / Ctrl − / Ctrl 0, or the slider in Settings.
  Fonts, checkboxes, buttons, menus, the status bar and the wizard panels all resize with it, and it's saved.
- **Settings** page: theme (Follow Windows / Light / Dark), text size, interface size (80–160%), whether + New job opens the wizard,
  a default backup location for new jobs, the Mirror confirmation, keeping the PC awake during runs, and how many runs each job keeps in its history.
  Saved to `%APPDATA%\CopyBackupManager\settings.json`.
- **Status bar** (bottom): while a job runs it shows the phase (Counting files / Copying / Clearing archive bits /
  Merging), step x of y, a progress bar with %, files and bytes done of total, speed, elapsed time, time left,
  error count and the file being copied. The window title shows the % too. When idle it shows Done/Stopped, the
  last result and how long it took. "Count files before copying" (Settings) can be turned off for huge folders.
- **Remembers your layout**: window size, position and maximized state, panel widths, output panel height,
  scroll positions, the open page and the selected job are restored on the next start
  (saved in `%APPDATA%\CopyBackupManager\data`). Settings › Data › "Reset window layout" puts them back to default.
- **Live output**, **Stop**, recent runs per job, and a **History** page across all jobs.

## Tests

```
cargo test -- --test-threads=1
```

- `src/plan_tests.rs` (33 tests, any OS): checks the exact commands for every method, engine and option, dry runs,
  filters, safety checks, every preset, and the built-in Synthetic Full merge.
- `src/e2e_tests.rs` (9 tests, Windows): really runs Robocopy/Xcopy/attrib on scratch folders in %TEMP% and checks
  the copied files, archive bits, mirror deletions, dry runs, filters, Xcopy, nested targets and paths with spaces.

## Icon & branding

- `assets/app.ico` is embedded into the .exe by `build.rs` (via the `winresource` crate). It needs the Windows SDK's
  resource compiler, which comes with the Visual Studio Build Tools "Desktop development with C++" workload.
- `assets/app_icon.png` is the title-bar/taskbar icon; `assets/logo.png` is shown bottom-right and on Settings › About.
- To use a sharper logo later, replace those three files (keep the names) and rebuild.

## Notes

- Incremental and differential rely on the Windows archive bit. Run a Full first, with "Clear archive bits after Full" on, so the chain starts clean.
- "Backup mode" and "Copy NTFS permissions" usually need the program run as administrator.
- Robocopy exit codes 0–7 count as success. 8 or higher counts as failure.

## Next milestones (planned)

- Scheduling through Windows Task Scheduler. The wizard already saves Daily/Weekly settings with each job. Includes a command-line mode for unattended runs
- Retention: keep the last N backup sets
- Restore page (pick a set or chain, then restore to the original or another folder)
- Free space and size estimate before running
- Built-in engine for all methods, with hash verification
