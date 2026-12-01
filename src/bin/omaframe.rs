//! Headless export CLI for scripts and agents.
//!
//! ```text
//! omaframe --open FILE.oframe --export {txt|md|ansi} [--to OUT]
//!          [--selection x,y,w,h] [--copy]
//!          [--theme {default|live|PATH}] [--no-theme]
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
//! ANSI export is hermetic by default: theme variables concretize against
//! the built-in [`omaframe::theme::defaults`], never the live system theme.
//! `--theme live` opts into the live theme, `--theme PATH` reads an explicit
//! `colors.toml`.
//!
//! [`run`] is the testable core: it performs load/export/`--to`/`--copy`
//! without spawning a subprocess.

use omaframe::clipboard;
use omaframe::model::{self, Rect};
use omaframe::theme;

/// CLI usage text. `--help` returns this on the `Ok` path (exit 0); argument
/// errors stay `Err` (exit 1).
fn usage() -> String {
    [
        "usage: omaframe --open FILE.oframe --export {txt|md|ansi} [--to OUT]",
        "       [--selection x,y,w,h] [--copy] [--theme {default|live|PATH}] [--no-theme]",
        "       omaframe --open FILE.oframe --flatten|--convert [--to OUT]",
        "",
        "  --open FILE    .oframe file to load (other extensions are rejected,",
        "                 same gate as model::load_file).",
        "  --export FMT   txt (plain), md (fenced), ansi (SGR colors).",
        "  --flatten      bake every widget into its layer and write the",
        "                 resulting .oframe JSON (no text export).",
        "  --convert      load and rewrite the canonically formatted .oframe",
        "                 JSON (upgrades v1/v2/v3 to v4; no text export).",
        "  --to OUT       write output to OUT instead of stdout.",
        "  --selection x,y,w,h  export only a rect (unbounded canvas).",
        "  --copy         also pipe output through the clipboard backend.",
        "  --theme default|live|PATH  ansi theme: built-in defaults (hermetic,",
        "                 used when neither --theme nor --no-theme is given),",
        "                 the live system theme, or an explicit colors.toml PATH.",
        "  --no-theme     alias for --theme default (wins over --theme).",
        "  --help, -h     print this help to stdout (exit 0).",
    ]
    .join("\n")
}

/// Outcome of [`run`]. `wrote_to` records whether `--to` was given, tracked
/// from the parsed flags so a file literally named `--to` passed as
/// `--open`'s value does not count.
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
                    return Err("missing value for --export (want txt|md|ansi)".to_string());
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
    if !flatten && !convert && export_fmt != "txt" && export_fmt != "md" && export_fmt != "ansi" {
        return Err(format!("bad --export {export_fmt:?} (want txt|md|ansi)"));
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
        let (x, y, w, h) = model::export_frame(&doc, 0);
        Rect::new(x, y, w, h)
    });
    model::ensure_export_area(&rect).map_err(|e| e.to_string())?;

    let output = match (export_fmt.as_str(), selection_rect) {
        ("txt", _) => model::export_selection(&doc, 0, &rect),
        ("md", None) => model::export_md(&doc, 0),
        ("md", Some(_)) => format!(
            "# {}\n```text\n{}```\n",
            doc.name,
            model::export_selection(&doc, 0, &rect)
        ),
        ("ansi", _) => model::export_ansi_in_rect(&doc, 0, &rect, &theme),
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
    }
}
