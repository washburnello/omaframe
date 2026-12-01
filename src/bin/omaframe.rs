//! Headless export CLI for scripts and agents.
//!
//! ```text
//! omaframe --open FILE.oframe --export {txt|md|ansi} [--frame N] [--to OUT]
//!          [--selection x,y,w,h] [--copy]
//!          [--theme {default|live|PATH}] [--no-theme]
//! omaframe --open FILE.oframe --export {txt|ansi} --frames DIR [--force]
//! omaframe --open FILE.oframe --export cast [--to OUT.cast]
//! omaframe --open FILE.oframe --export ansi-play [--to OUT.sh]
//! omaframe --open FILE.oframe --flatten [--to OUT]
//! ```
//!
//! Prints to stdout, or writes `OUT` when `--to` is given; `--copy` also
//! pipes the output through [`omaframe::clipboard::copy_text`]. Errors go
//! to stderr with a nonzero exit. Arguments are parsed by hand: no clap.
//!
//! Loading goes through [`model::load_file`], so the CLI enforces the same
//! `.oframe` extension gate as the app.
//!
//! ANSI, cast and ansi-play output is hermetic by default: theme variables
//! concretize against the built-in [`omaframe::theme::defaults`], never the
//! live system theme. `--theme live` opts into the live theme, `--theme PATH`
//! reads an explicit `colors.toml`.
//!
//! [`run`] is the testable core: it performs load/export/`--to`/`--copy`
//! without spawning a subprocess.

use std::path::Path;

use omaframe::clipboard;
use omaframe::model::{self, Document, Rect};
use omaframe::theme;

/// CLI usage text. `--help` returns this on the `Ok` path (exit 0); argument
/// errors stay `Err` (exit 1).
fn usage() -> String {
    [
        "usage: omaframe --open FILE.oframe --export {txt|md|ansi} [--frame N] [--to OUT]",
        "       [--selection x,y,w,h] [--copy] [--theme {default|live|PATH}] [--no-theme]",
        "       omaframe --open FILE.oframe --export {txt|ansi} --frames DIR [--force]",
        "       omaframe --open FILE.oframe --export cast [--to OUT.cast]",
        "       omaframe --open FILE.oframe --export ansi-play [--to OUT.sh]",
        "       omaframe --open FILE.oframe --flatten|--convert [--to OUT]",
        "",
        "  --open FILE    .oframe file to load (other extensions are rejected,",
        "                 same gate as model::load_file).",
        "  --export FMT   txt (plain), md (fenced), ansi (SGR colors),",
        "                 cast (asciinema v2), ansi-play (self-playing sh script).",
        "  --frame N      export one frame, 0-based like the file format",
        "                 (default 0); N must be below the frame count.",
        "  --frames DIR   write one file per frame (f000.txt/f000.ansi on, 3+",
        "                 digit pad) instead of a single text export.",
        "  --force        let --frames write into a non-empty DIR.",
        "  --flatten      bake every widget into its layer and write the",
        "                 resulting .oframe JSON (no text export).",
        "  --convert      load and rewrite the canonically formatted .oframe",
        "                 JSON (upgrades v1/v2/v3 to v4; no text export).",
        "  --to OUT       write output to OUT instead of stdout (cast/ansi-play",
        "                 included; ansi-play gets the executable bit).",
        "  --selection x,y,w,h  export only a rect (unbounded canvas).",
        "  --copy         also pipe output through the clipboard backend",
        "                 (single-frame txt/md/ansi only).",
        "  --theme default|live|PATH  ansi/cast theme: built-in defaults (hermetic,",
        "                 used when neither --theme nor --no-theme is given),",
        "                 the live system theme, or an explicit colors.toml PATH.",
        "  --no-theme     alias for --theme default (wins over --theme).",
        "  --help, -h     print this help to stdout (exit 0).",
    ]
    .join("\n")
}

/// Outcome of [`run`]. `wrote_to` records whether output reached a file or
/// clipboard already, tracked from the parsed flags so a file literally
/// named `--to` passed as `--open`'s value does not count.
#[derive(Debug, PartialEq, Eq)]
pub enum RunResult {
    Help(String),
    Export { output: String, wrote_to: bool },
}

/// Parse one `--selection` field: `T` keeps `x`/`y` in i32 range and
/// `w`/`h` wide enough to range-check before the u32 cast.
fn selection_field<T: std::str::FromStr>(raw: &str, field: &str, input: &str) -> Result<T, String> {
    raw.trim()
        .parse()
        .map_err(|_| format!("bad --selection {input:?} ({field} is not an integer)"))
}

/// Parse `x,y,w,h` into a [`Rect`]. `x`/`y` may be negative (clipped at
/// export); `w`/`h` must be positive. Malformed input is a loud error, never
/// a silent clamp.
fn parse_selection(s: &str) -> Result<Rect, String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!(
            "bad --selection {s:?} (want x,y,w,h, e.g. 6,0,8,1)"
        ));
    }
    let x: i32 = selection_field(parts[0], "x", s)?;
    let y: i32 = selection_field(parts[1], "y", s)?;
    let w: i64 = selection_field(parts[2], "w", s)?;
    let h: i64 = selection_field(parts[3], "h", s)?;
    if w <= 0 || h <= 0 {
        return Err(format!(
            "bad --selection {s:?} (w and h must be >= 1)"
        ));
    }
    // Rect stores u32 sizes; i64 range check keeps the cast safe.
    if w > u32::MAX as i64 || h > u32::MAX as i64 {
        return Err(format!("bad --selection {s:?} (w/h too large)"));
    }
    Ok(Rect::new(x, y, w as u32, h as u32))
}

/// Resolve the ansi theme: built-in defaults (hermetic,
/// machine-independent bytes), the live system theme, or an explicit
/// `colors.toml` path. `--no-theme` wins over `--theme`.
fn resolve_theme(no_theme: bool, theme_opt: Option<&str>) -> Result<theme::Theme, String> {
    if no_theme {
        return Ok(theme::defaults());
    }
    match theme_opt {
        None | Some("default") => Ok(theme::defaults()),
        Some("live") => Ok(theme::load()),
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read theme {path}: {e}"))?;
            Ok(theme::from_toml_str(&text))
        }
    }
}

/// Parse `--frame N`: 0-based, no negatives, no sign noise.
fn parse_frame(raw: &str) -> Result<usize, String> {
    let n: usize = raw
        .trim()
        .parse()
        .map_err(|_| format!("bad --frame {raw:?} (want a 0-based frame index)"))?;
    Ok(n)
}

/// Unix seconds for the cast header.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write one file per frame into `dir`. Refuses a non-empty directory unless
/// `force`, and creates the directory when missing.
fn write_frames(
    dir: &str,
    doc: &Document,
    format: &str,
    selection: Option<Rect>,
    theme: &theme::Theme,
    force: bool,
) -> Result<(), String> {
    let path = Path::new(dir);
    if path.exists() {
        if !path.is_dir() {
            return Err(format!("--frames {dir}: not a directory"));
        }
        let non_empty = std::fs::read_dir(path)
            .map_err(|e| format!("cannot read --frames {dir}: {e}"))?
            .next()
            .is_some();
        if non_empty && !force {
            return Err(format!(
                "--frames {dir}: directory is not empty (pass --force to write anyway)"
            ));
        }
    }
    std::fs::create_dir_all(path).map_err(|e| format!("cannot create --frames {dir}: {e}"))?;
    let count = doc.frames.len();
    let pad = (count.saturating_sub(1)).to_string().len().max(3);
    let ext = if format == "ansi" { "ansi" } else { "txt" };
    for idx in 0..count {
        let rect = selection.unwrap_or_else(|| {
            let (x, y, w, h) = model::export_frame(doc, idx as u32);
            Rect::new(x, y, w, h)
        });
        model::ensure_export_area(&rect).map_err(|e| e.to_string())?;
        let body = if format == "ansi" {
            model::export_ansi_in_rect(doc, idx as u32, &rect, theme)
        } else {
            model::export_selection(doc, idx as u32, &rect)
        };
        let out = path.join(format!("f{idx:0pad$}.{ext}"));
        std::fs::write(&out, body).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    }
    Ok(())
}

/// Mark a written script executable so `./OUT.sh` runs as-is.
#[cfg(unix)]
fn make_executable(path: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot stat {path}: {e}"))?;
    let mut perms = meta.permissions();
    perms.set_mode(perms.mode() | 0o111);
    std::fs::set_permissions(path, perms).map_err(|e| format!("cannot chmod {path}: {e}"))
}

#[cfg(not(unix))]
fn make_executable(_path: &str) -> Result<(), String> {
    Ok(())
}

/// Reject flag combinations that would silently ignore part of the request.
fn require(cond: bool, message: &str) -> Result<(), String> {
    if cond { Ok(()) } else { Err(message.to_string()) }
}

/// Parse `args`, load, export, handle `--to`/`--copy`.
///
/// `args` is the full argv including the program name at `args[0]`; a slice
/// without one (first element starts with `-`) is also accepted for tests.
///
/// `Ok(RunResult::Help(_))` means the caller should print and exit 0.
/// `Ok(RunResult::Export { output, wrote_to })` means `output` has already
/// been written to `--to` and/or the clipboard; `wrote_to` tells the caller
/// whether stdout is still needed. Any failure is `Err(message)`.
pub fn run(args: &[String]) -> Result<RunResult, String> {
    let argv: &[String] = if args.is_empty() {
        return Err(usage());
    } else if args[0].starts_with('-') {
        args
    } else {
        &args[1..]
    };

    let mut open: Option<String> = None;
    let mut export: Option<String> = None;
    let mut to: Option<String> = None;
    let mut selection: Option<String> = None;
    let mut copy = false;
    let mut theme_opt: Option<String> = None;
    let mut no_theme = false;
    let mut flatten = false;
    let mut convert = false;
    let mut frame: Option<usize> = None;
    let mut frames_dir: Option<String> = None;
    let mut force = false;

    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--open" => {
                i += 1;
                if i >= argv.len() {
                    return Err("missing value for --open".to_string());
                }
                open = Some(argv[i].clone());
            }
            "--export" => {
                i += 1;
                if i >= argv.len() {
                    return Err(
                        "missing value for --export (want txt|md|ansi|cast|ansi-play)"
                            .to_string(),
                    );
                }
                export = Some(argv[i].clone());
            }
            "--to" => {
                i += 1;
                if i >= argv.len() {
                    return Err("missing value for --to".to_string());
                }
                to = Some(argv[i].clone());
            }
            "--frame" => {
                i += 1;
                if i >= argv.len() {
                    return Err("missing value for --frame (want N)".to_string());
                }
                frame = Some(parse_frame(&argv[i])?);
            }
            "--frames" => {
                i += 1;
                if i >= argv.len() {
                    return Err("missing value for --frames (want DIR)".to_string());
                }
                frames_dir = Some(argv[i].clone());
            }
            "--force" => {
                force = true;
            }
            "--selection" => {
                i += 1;
                if i >= argv.len() {
                    return Err("missing value for --selection (want x,y,w,h)".to_string());
                }
                selection = Some(argv[i].clone());
            }
            "--theme" => {
                i += 1;
                if i >= argv.len() {
                    return Err(
                        "missing value for --theme (want default|live|PATH)".to_string()
                    );
                }
                theme_opt = Some(argv[i].clone());
            }
            "--no-theme" => {
                no_theme = true;
            }
            "--copy" => {
                copy = true;
            }
            "--flatten" => {
                flatten = true;
            }
            "--convert" => {
                convert = true;
            }
            "--help" | "-h" => {
                return Ok(RunResult::Help(usage()));
            }
            other => {
                return Err(format!("unknown argument {other:?}\n{}", usage()));
            }
        }
        i += 1;
    }

    let open_path = open.ok_or_else(usage)?;
    let export_fmt = match export {
        Some(fmt) => fmt,
        None if flatten || convert => String::new(),
        None => return Err(usage()),
    };
    let known = ["txt", "md", "ansi", "cast", "ansi-play"];
    if !flatten && !convert && !known.contains(&export_fmt.as_str()) {
        return Err(format!(
            "bad --export {export_fmt:?} (want txt|md|ansi|cast|ansi-play)"
        ));
    }
    if (flatten || convert) && (frame.is_some() || frames_dir.is_some()) {
        return Err("--frame/--frames do not apply to --flatten or --convert".to_string());
    }

    let (mut doc, warnings) = model::load_file_with_warnings(&open_path)
        .map_err(|e| format!("cannot load {open_path}: {e}"))?;
    for warning in &warnings {
        eprintln!("omaframe: {open_path}: {warning}");
    }
    if flatten || convert {
        if flatten {
            omaframe::widgets::flatten_doc(&mut doc);
        }
        let output = model::save_json(&doc).map_err(|e| e.to_string())?;
        let wrote_to = to.is_some();
        if let Some(out_path) = to {
            std::fs::write(&out_path, &output)
                .map_err(|e| format!("cannot write {out_path}: {e}"))?;
        }
        if copy {
            clipboard::copy_text(&output).map_err(|e| format!("copy failed: {e}"))?;
        }
        return Ok(RunResult::Export { output, wrote_to });
    }

    let selection_rect = match selection.as_deref() {
        Some(s) => Some(parse_selection(s)?),
        None => None,
    };

    if let Some(dir) = frames_dir {
        require(
            export_fmt == "txt" || export_fmt == "ansi",
            "--frames needs --export txt or ansi",
        )?;
        require(frame.is_none(), "--frame and --frames are exclusive")?;
        require(to.is_none(), "--frames writes a directory; drop --to")?;
        require(!copy, "--copy is single-payload only; drop it with --frames")?;
        // txt ignores the theme; only ansi reads it, as with a single export.
        let theme = if export_fmt == "ansi" {
            resolve_theme(no_theme, theme_opt.as_deref())?
        } else {
            theme::defaults()
        };
        write_frames(&dir, &doc, &export_fmt, selection_rect, &theme, force)?;
        return Ok(RunResult::Export {
            output: String::new(),
            wrote_to: true,
        });
    }

    let timeline = export_fmt == "cast" || export_fmt == "ansi-play";
    if timeline {
        require(frame.is_none(), "--frame does not apply to cast or ansi-play")?;
        require(!copy, "--copy is single-payload only; drop it here")?;
        let theme = resolve_theme(no_theme, theme_opt.as_deref())?;
        let rect = model::union_rect(&doc, selection_rect);
        model::ensure_export_area(&rect).map_err(|e| e.to_string())?;
        let output = if export_fmt == "cast" {
            model::cast(&doc, rect, &theme, unix_now())
        } else {
            model::ansi_play(&doc, rect, &theme)
        };
        let wrote_to = to.is_some();
        if let Some(out_path) = to {
            std::fs::write(&out_path, &output)
                .map_err(|e| format!("cannot write {out_path}: {e}"))?;
            if export_fmt == "ansi-play" {
                make_executable(&out_path)?;
            }
        }
        return Ok(RunResult::Export { output, wrote_to });
    }

    let frame_idx = frame.unwrap_or(0);
    let frame_count = doc.frames.len();
    if frame_idx >= frame_count {
        return Err(format!(
            "--frame {frame_idx}: document has {frame_count} frame(s) (0-based, \
             so {frame_idx} is past the end)"
        ));
    }
    let frame_no = frame_idx as u32;
    // The theme only feeds the ansi exporter, so txt/md must not fail on an
    // unreadable `--theme PATH`.
    let theme = if export_fmt == "ansi" {
        resolve_theme(no_theme, theme_opt.as_deref())?
    } else {
        theme::defaults()
    };
    // Loud area check on whichever rect this export walks; the in-app
    // exporters clamp instead, since their callers only see a `String`.
    let rect = selection_rect.unwrap_or_else(|| {
        let (x, y, w, h) = model::export_frame(&doc, frame_no);
        Rect::new(x, y, w, h)
    });
    model::ensure_export_area(&rect).map_err(|e| e.to_string())?;

    let output = match (export_fmt.as_str(), selection_rect) {
        ("txt", _) => model::export_selection(&doc, frame_no, &rect),
        ("md", None) => model::export_md(&doc, frame_no),
        ("md", Some(_)) => format!(
            "# {}\n```text\n{}```\n",
            doc.name,
            model::export_selection(&doc, frame_no, &rect)
        ),
        ("ansi", _) => model::export_ansi_in_rect(&doc, frame_no, &rect, &theme),
        _ => unreachable!("--export validated above"),
    };

    let wrote_to = to.is_some();
    if let Some(out_path) = to {
        std::fs::write(&out_path, &output)
            .map_err(|e| format!("cannot write {out_path}: {e}"))?;
    }
    if copy {
        clipboard::copy_text(&output).map_err(|e| format!("copy failed: {e}"))?;
    }
    Ok(RunResult::Export { output, wrote_to })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match run(&args) {
        Ok(RunResult::Help(msg)) => println!("{msg}"),
        Ok(RunResult::Export { output, wrote_to }) => {
            if !wrote_to {
                print!("{output}");
            }
        }
        Err(e) => {
            eprintln!("omaframe: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RunResult, run};
    use std::path::PathBuf;

    fn manifest_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn demo_oframe() -> String {
        manifest_dir()
            .join("testdata/demo.oframe")
            .to_string_lossy()
            .to_string()
    }

    fn fixture(name: &str) -> String {
        manifest_dir()
            .join("testdata")
            .join(name)
            .to_string_lossy()
            .to_string()
    }

    fn expected(name: &str) -> String {
        std::fs::read_to_string(manifest_dir().join("testdata/expected").join(name))
            .expect("read expected file")
    }

    /// Run and unwrap an export payload; panics on `Help`.
    fn run_export(args: &[String]) -> String {
        match run(args).expect("run") {
            RunResult::Export { output, .. } => output,
            RunResult::Help(h) => panic!("expected export, got help: {h}"),
        }
    }

    fn args(open: &str, format: &str, extra: &[&str]) -> Vec<String> {
        let mut args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            open.to_string(),
            "--export".to_string(),
            format.to_string(),
        ];
        args.extend(extra.iter().map(|s| (*s).to_string()));
        args
    }

    fn strip_sgr(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                assert_eq!(chars.next(), Some('['), "escape must be SGR: {s:?}");
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn golden_demo_txt_is_byte_identical() {
        let out = run_export(&args(&demo_oframe(), "txt", &[]));
        let want = std::fs::read_to_string(manifest_dir().join("testdata/demo.txt"))
            .expect("read demo.txt");
        assert_eq!(out, want);
    }

    #[test]
    fn golden_wide_txt_matches_expected() {
        let out = run_export(&args(&fixture("wide.oframe"), "txt", &[]));
        assert_eq!(out, expected("wide.txt"));
        assert!(out.contains('漢'), "wide fixture must contain CJK: {out:?}");
    }

    #[test]
    fn golden_junction_txt_matches_expected() {
        let out = run_export(&args(&fixture("junction.oframe"), "txt", &[]));
        assert_eq!(out, expected("junction.txt"));
        for ch in ['┼', '├', '┤', '┌', '┘'] {
            assert!(out.contains(ch), "junction fixture must contain {ch}: {out:?}");
        }
    }

    #[test]
    fn golden_widgets_txt_matches_expected() {
        let out = run_export(&args(&fixture("widgets.oframe"), "txt", &[]));
        assert_eq!(out, expected("widgets.txt"));
        assert!(out.contains("[x]"), "baked checkbox missing: {out:?}");
        assert!(out.contains('█'), "baked progress missing: {out:?}");
    }

    #[test]
    fn help_is_ok_not_err() {
        for flag in ["--help", "-h"] {
            let args = vec!["omaframe".to_string(), flag.to_string()];
            match run(&args).expect("help must be Ok") {
                RunResult::Help(msg) => {
                    assert!(msg.contains("usage: omaframe"), "help text: {msg:?}")
                }
                RunResult::Export { .. } => panic!("{flag} must yield Help"),
            }
        }
    }

    #[test]
    fn export_md_wraps_txt() {
        let out = run_export(&args(&demo_oframe(), "md", &[]));
        assert!(out.starts_with("# settings-panel\n```text\n"));
        assert!(out.ends_with("```\n"));
        assert!(out.contains("Settings"));
    }

    #[test]
    fn export_ansi_contains_sgr_and_strips_to_txt() {
        let txt = run_export(&args(&demo_oframe(), "txt", &[]));
        let ansi = run_export(&args(&demo_oframe(), "ansi", &[]));
        assert!(ansi.contains("\x1b["), "expected SGR codes");
        assert_eq!(strip_sgr(&ansi), txt);
    }

    #[test]
    fn selection_exports_title_span() {
        let out = run_export(&args(&demo_oframe(), "txt", &["--selection", "6,0,8,1"]));
        assert_eq!(out, "Settings\n");
        let ansi = run_export(&args(&demo_oframe(), "ansi", &["--selection", "2,0,36,7"]));
        let txt = run_export(&args(&demo_oframe(), "txt", &["--selection", "2,0,36,7"]));
        assert_eq!(strip_sgr(&ansi), txt);
    }

    #[test]
    fn to_flag_writes_file() {
        let out_path =
            std::env::temp_dir().join(format!("omaframe-test-{}.txt", std::process::id()));
        let out_arg = out_path.to_string_lossy().to_string();
        match run(&args(&demo_oframe(), "txt", &["--to", &out_arg])).expect("run --to") {
            RunResult::Export { output, wrote_to } => {
                assert!(wrote_to, "--to must set wrote_to");
                let back = std::fs::read_to_string(&out_path).expect("read back --to");
                assert_eq!(output, back);
            }
            RunResult::Help(h) => panic!("expected export, got help: {h}"),
        }
        let _ = std::fs::remove_file(&out_path);
    }

    #[test]
    fn ansi_theme_flags_select_a_theme() {
        let plain = run_export(&args(&demo_oframe(), "ansi", &[]));
        assert_eq!(plain, run_export(&args(&demo_oframe(), "ansi", &["--theme", "default"])));
        assert_eq!(plain, run_export(&args(&demo_oframe(), "ansi", &["--no-theme"])));

        let toml = std::env::temp_dir().join(format!("omaframe-theme-{}.toml", std::process::id()));
        std::fs::write(&toml, "background = \"#112233\"\nforeground = \"#aabbcc\"\n")
            .expect("write theme probe");
        let path = toml.to_string_lossy().to_string();
        assert!(run_export(&args(&demo_oframe(), "ansi", &["--theme", &path])).contains("\x1b["));
        let _ = std::fs::remove_file(&toml);

        // A missing theme file is loud, not silently ignored.
        let missing = "/nonexistent/omaframe-theme-missing.toml";
        assert!(run(&args(&demo_oframe(), "ansi", &["--theme", missing])).is_err());
    }

    #[test]
    fn bad_args_fail_loudly() {
        // Missing --open.
        assert!(run(&["omaframe".to_string(), "--export".to_string()]).is_err());
        // Bad export kind.
        assert!(run(&args(&demo_oframe(), "pdf", &[])).is_err());
        // Malformed selection.
        assert!(run(&args(&demo_oframe(), "txt", &["--selection", "1,2,0,5"])).is_err());
        // Missing file (with a .oframe name, so it reaches IO not the gate).
        assert!(
            run(&args("/nonexistent/omaframe-missing.oframe", "txt", &[])).is_err()
        );
        // Unknown flag and missing flag value.
        assert!(run(&["omaframe".to_string(), "--frobnicate".to_string()]).is_err());
        assert!(run(&args(&demo_oframe(), "ansi", &["--theme"])).is_err());
        // A frame past the end and a non-numeric frame are loud.
        assert!(run(&args(&demo_oframe(), "txt", &["--frame", "1"])).is_err());
        assert!(run(&args(&demo_oframe(), "txt", &["--frame", "-1"])).is_err());
    }
}
