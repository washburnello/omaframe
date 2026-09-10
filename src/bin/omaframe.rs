//! omaframe headless export CLI (plan §5, for scripts/agents).
//!
//! ```text
//! omaframe --open FILE.oframe --export {txt|md|ansi} [--to OUT]
//!          [--selection x,y,w,h] [--copy]
//!          [--theme {default|live|PATH}] [--no-theme]
//! ```
//!
//! Prints to stdout, or to `OUT` when `--to` is given. `--copy` additionally
//! pipes the output through [`omaframe::clipboard::copy_text`]
//! (`wl-copy`, else OSC52). Exits nonzero with stderr on errors (bad args,
//! unreadable file, bad geometry, IO/clipboard failures). Manual argv
//! parsing — no clap, no new dependencies.
//!
//! Loading goes through [`omaframe::model::load_file`], so the CLI enforces
//! the same hard `.oframe` extension gate as the model (any other extension
//! is rejected before reading) rather than accepting any extension.
//!
//! ANSI export is hermetic by default: it concretizes theme variables
//! against the built-in [`omaframe::theme::defaults`], never the live
//! system theme, so bytes are machine-independent. Pass `--theme live` to
//! opt back into the live theme, or `--theme PATH` for an explicit
//! `colors.toml` file.
//!
//! The testable core is [`run`]: it performs load/export/`--to` write/
//! `--copy` and returns a [`RunResult`], so `cargo test` can assert the
//! golden `testdata/demo.oframe --export txt == testdata/demo.txt`
//! without spawning a subprocess.

use omaframe::clipboard;
use omaframe::model::{self, Rect};

/// CLI usage (returned as [`RunResult::Help`] for `--help`, printed to
/// stdout with exit 0; arg errors stay `Err`, printed to stderr, exit 1).
fn usage() -> String {
    [
        "usage: omaframe --open FILE.oframe --export {txt|md|ansi} [--to OUT]",
        "       [--selection x,y,w,h] [--copy] [--theme {default|live|PATH}] [--no-theme]",
        "",
        "  --open FILE    .oframe file to load (other extensions are rejected,",
        "                 same gate as model::load_file).",
        "  --export FMT   txt (plain), md (fenced), ansi (SGR colors).",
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

/// Outcome of [`run`].
///
/// `Help` is on the `Ok` path so `--help` exits 0, while every failure
/// stays `Err` (exit 1). `Export.wrote_to` records whether `--to` was
/// given — tracked parse-aware from the parsed flags, so a file literally
/// named `--to` passed as `--open`'s value never sets it (a naive
/// `args.contains("--to")` scan would false-positive there).
#[derive(Debug, PartialEq, Eq)]
pub enum RunResult {
    Help(String),
    Export { output: String, wrote_to: bool },
}

/// Parse `x,y,w,h` into a [`Rect`]. `x`/`y` may be negative (clipped at
/// export); `w`/`h` must be positive. Any malformed input is a loud
/// error (CLI exits nonzero) — never a silent clamp.
fn parse_selection(s: &str) -> Result<Rect, String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!(
            "bad --selection {s:?} (want x,y,w,h, e.g. 6,0,8,1)"
        ));
    }
    let x: i32 = parts[0]
        .trim()
        .parse()
        .map_err(|_| format!("bad --selection {s:?} (x is not an integer)"))?;
    let y: i32 = parts[1]
        .trim()
        .parse()
        .map_err(|_| format!("bad --selection {s:?} (y is not an integer)"))?;
    let w: i64 = parts[2]
        .trim()
        .parse()
        .map_err(|_| format!("bad --selection {s:?} (w is not an integer)"))?;
    let h: i64 = parts[3]
        .trim()
        .parse()
        .map_err(|_| format!("bad --selection {s:?} (h is not an integer)"))?;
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

/// ANSI export clipped to `rect` (thin wrapper over the model-owned
/// [`model::export_ansi_in_rect`], same row rules: trailing-space trim
/// before any escape is emitted, `\x1b[0m` resets, empty rect → empty).
/// Unbounded like the infinite canvas (no grid clip); theme variables
/// concretize against `theme`.
fn export_ansi_selection(
    doc: &model::Document,
    rect: &Rect,
    theme: &omaframe::theme::Theme,
) -> String {
    model::export_ansi_in_rect(doc, rect, theme)
}

/// Headless export core: parse `args`, load, export, handle `--to`/`--copy`.
///
/// `args` is the full argv **including** the program name at `args[0]`
/// (as from `std::env::args()`); a slice without a program name (first
/// element starts with `-`) is also accepted for tests.
///
/// Returns `Ok(RunResult::Help(_))` for `--help`/`-h` (caller exits 0),
/// `Ok(RunResult::Export { output, wrote_to })` on success (`output`
/// already written to the `--to` path and/or clipboard when those flags
/// are present; `wrote_to` tells the caller whether stdout is needed).
/// Returns `Err(message)` for any failure; `main` prints it to stderr and
/// exits nonzero.
///
/// Loading routes through [`model::load_file`], enforcing its hard
/// `.oframe` extension gate (CLI decision: same gate as the app, not
/// any-extension). ANSI theme resolution is hermetic by default
/// ([`omaframe::theme::defaults`]); `--theme live` opts into the live
/// system theme, `--theme PATH` reads an explicit `colors.toml`, and
/// `--no-theme` forces the defaults (wins over `--theme`).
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
    let export_fmt = export.ok_or_else(usage)?;
    if export_fmt != "txt" && export_fmt != "md" && export_fmt != "ansi" {
        return Err(format!(
            "bad --export {export_fmt:?} (want txt|md|ansi)"
        ));
    }

    // Same gate as the app: non-.oframe extensions rejected before reading.
    let doc =
        model::load_file(&open_path).map_err(|e| format!("cannot load {open_path}: {e}"))?;
    // Hermetic default: built-in defaults, never the live system theme, so
    // `--export ansi` bytes are machine-independent.
    let theme = if no_theme {
        omaframe::theme::defaults()
    } else {
        match theme_opt.as_deref() {
            None | Some("default") => omaframe::theme::defaults(),
            Some("live") => omaframe::theme::load(),
            Some(path) => {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read theme {path}: {e}"))?;
                omaframe::theme::from_toml_str(&text)
            }
        }
    };

    let output = if let Some(sel_str) = selection {
        let rect = parse_selection(&sel_str)?;
        match export_fmt.as_str() {
            "txt" => model::export_selection(&doc, &rect),
            "md" => format!(
                "# {}\n```text\n{}```\n",
                doc.name,
                model::export_selection(&doc, &rect)
            ),
            "ansi" => export_ansi_selection(&doc, &rect, &theme),
            _ => return Err(format!("bad --export {export_fmt:?} (want txt|md|ansi)")),
        }
    } else {
        match export_fmt.as_str() {
            "txt" => model::export_txt(&doc),
            "md" => model::export_md(&doc),
            "ansi" => model::export_ansi(&doc, &theme),
            _ => return Err(format!("bad --export {export_fmt:?} (want txt|md|ansi)")),
        }
    };

    let wrote_to = to.is_some();
    if let Some(out_path) = to {
        std::fs::write(&out_path, &output)
            .map_err(|e| format!("cannot write {out_path}: {e}"))?;
    }
    if copy {
        clipboard::copy_text(&output).map_err(|e| format!("copy failed: {e}"))?;
    }
    Ok(RunResult::Export {
        output,
        wrote_to,
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match run(&args) {
        Ok(RunResult::Help(msg)) => {
            println!("{msg}");
        }
        Ok(RunResult::Export { output, wrote_to }) => {
            // `run` already wrote `--to` files (`wrote_to` is parse-aware,
            // unlike an `args.contains("--to")` scan); print to stdout only
            // for the stdout path (spec: "prints to stdout or OUT file").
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

    /// Unwrap a [`RunResult::Export`] payload; panics on `Help` (tests
    /// never pass `--help` here) so golden assertions stay one-liners.
    fn run_export(args: &[String]) -> String {
        match run(args).expect("run") {
            RunResult::Export { output, .. } => output,
            RunResult::Help(h) => panic!("expected export, got help: {h}"),
        }
    }

    fn txt_args(open: &str, extra: &[&str]) -> Vec<String> {
        let mut args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            open.to_string(),
            "--export".to_string(),
            "txt".to_string(),
        ];
        args.extend(extra.iter().map(|s| (*s).to_string()));
        args
    }

    #[test]
    fn golden_demo_txt_is_byte_identical() {
        let expected =
            std::fs::read_to_string(manifest_dir().join("testdata/demo.txt")).expect("read demo.txt");
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "txt".to_string(),
        ];
        let out = run_export(&args);
        assert_eq!(out, expected);
    }

    #[test]
    fn golden_wide_txt_matches_expected() {
        let expected = std::fs::read_to_string(manifest_dir().join("testdata/expected/wide.txt"))
            .expect("read expected/wide.txt");
        let out = run_export(&txt_args(&fixture("wide.oframe"), &[]));
        assert_eq!(out, expected);
        // Not purely tautological: the fixture must exercise wide chars.
        assert!(out.contains('漢'), "wide fixture must contain CJK: {out:?}");
        assert!(out.contains('字'), "wide fixture must contain CJK: {out:?}");
    }

    #[test]
    fn golden_junction_txt_matches_expected() {
        let expected =
            std::fs::read_to_string(manifest_dir().join("testdata/expected/junction.txt"))
                .expect("read expected/junction.txt");
        let out = run_export(&txt_args(&fixture("junction.oframe"), &[]));
        assert_eq!(out, expected);
        // Junction/snap glyphs actually present (cross + tee + divider).
        for ch in ['┼', '├', '┤', '┌', '┘'] {
            assert!(out.contains(ch), "junction fixture must contain {ch}: {out:?}");
        }
    }

    #[test]
    fn golden_widgets_txt_matches_expected() {
        let expected =
            std::fs::read_to_string(manifest_dir().join("testdata/expected/widgets.txt"))
                .expect("read expected/widgets.txt");
        let out = run_export(&txt_args(&fixture("widgets.oframe"), &[]));
        assert_eq!(out, expected);
        // Baked widget glyphs actually present.
        assert!(out.contains("[x]"), "baked checkbox missing: {out:?}");
        assert!(out.contains('█'), "baked progress missing: {out:?}");
    }

    #[test]
    fn help_is_ok_not_err() {
        for flag in ["--help", "-h"] {
            let args = vec!["omaframe".to_string(), flag.to_string()];
            match run(&args).expect("help must be Ok") {
                RunResult::Help(msg) => assert!(
                    msg.contains("usage: omaframe"),
                    "help text must start with usage: {msg:?}"
                ),
                RunResult::Export { .. } => panic!("{flag} must yield Help, not Export"),
            }
        }
    }

    #[test]
    fn non_oframe_extension_rejected_by_load_gate() {
        // Valid .oframe JSON under a .txt name: the load_file gate must
        // reject it before reading (CLI-any-extension was retired).
        let dir = std::env::temp_dir();
        let src = std::fs::read_to_string(manifest_dir().join("testdata/demo.oframe"))
            .expect("read demo.oframe");
        let bad = dir.join(format!("omaframe-gate-{}.txt", std::process::id()));
        std::fs::write(&bad, src).expect("write gate probe");
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            bad.to_string_lossy().to_string(),
            "--export".to_string(),
            "txt".to_string(),
        ];
        let err = run(&args).expect_err("non-.oframe must fail");
        assert!(
            err.contains(".oframe") || err.contains("oframe"),
            "gate error must name the extension: {err:?}"
        );
        let _ = std::fs::remove_file(&bad);
    }

    #[test]
    fn ansi_theme_default_is_hermetic() {
        let base = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "ansi".to_string(),
        ];
        let plain = run_export(&base);
        let mut with_default = base.clone();
        with_default.push("--theme".to_string());
        with_default.push("default".to_string());
        let mut with_no_theme = base.clone();
        with_no_theme.push("--no-theme".to_string());
        assert_eq!(run_export(&with_default), plain);
        assert_eq!(run_export(&with_no_theme), plain);
        assert!(plain.contains("\x1b["), "expected SGR codes");
    }

    #[test]
    fn ansi_theme_path_loads_toml() {
        let dir = std::env::temp_dir();
        let toml = dir.join(format!("omaframe-theme-{}.toml", std::process::id()));
        std::fs::write(&toml, "background = \"#112233\"\nforeground = \"#aabbcc\"\n")
            .expect("write theme probe");
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "ansi".to_string(),
            "--theme".to_string(),
            toml.to_string_lossy().to_string(),
        ];
        let out = run_export(&args);
        assert!(out.contains("\x1b["), "expected SGR codes");
        let _ = std::fs::remove_file(&toml);
        // Missing theme file is loud, not silent-default.
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "ansi".to_string(),
            "--theme".to_string(),
            "/nonexistent/omaframe-theme-missing.toml".to_string(),
        ];
        assert!(run(&args).is_err());
    }

    #[test]
    fn export_md_wraps_txt() {
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "md".to_string(),
        ];
        let out = run_export(&args);
        assert!(out.starts_with("# settings-panel\n```text\n"));
        assert!(out.ends_with("```\n"));
        assert!(out.contains("Settings"));
    }

    #[test]
    fn export_ansi_contains_sgr_and_strips_to_txt() {
        let txt_args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "txt".to_string(),
        ];
        let txt = run_export(&txt_args);
        let ansi_args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "ansi".to_string(),
        ];
        let ansi = run_export(&ansi_args);
        assert!(ansi.contains("\x1b["), "expected SGR codes");
        // Strip SGR; remainder must equal plain txt.
        let mut stripped = String::new();
        let mut chars = ansi.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                assert_eq!(chars.next(), Some('['));
                for c2 in chars.by_ref() {
                    if c2 == 'm' {
                        break;
                    }
                }
            } else {
                stripped.push(c);
            }
        }
        assert_eq!(stripped, txt);
    }

    #[test]
    fn selection_exports_title_span() {
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "txt".to_string(),
            "--selection".to_string(),
            "6,0,8,1".to_string(),
        ];
        assert_eq!(run_export(&args), "Settings\n");
    }

    #[test]
    fn selection_ansi_strips_to_selection_txt() {
        let sel = ["--selection".to_string(), "2,0,36,7".to_string()];
        let sel_args: Vec<String> = {
            let mut a = vec![
                "omaframe".to_string(),
                "--open".to_string(),
                demo_oframe(),
                "--export".to_string(),
                "txt".to_string(),
            ];
            a.extend(sel.iter().cloned());
            a
        };
        let txt = run_export(&sel_args);
        let mut ansi_sel_args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "ansi".to_string(),
        ];
        ansi_sel_args.extend(sel.iter().cloned());
        let ansi = run_export(&ansi_sel_args);
        let mut stripped = String::new();
        let mut chars = ansi.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                assert_eq!(chars.next(), Some('['));
                for c2 in chars.by_ref() {
                    if c2 == 'm' {
                        break;
                    }
                }
            } else {
                stripped.push(c);
            }
        }
        assert_eq!(stripped, txt);
    }

    #[test]
    fn to_flag_writes_file() {
        let out_path = std::env::temp_dir().join(format!("omaframe-test-{}.txt", std::process::id()));
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "txt".to_string(),
            "--to".to_string(),
            out_path.to_string_lossy().to_string(),
        ];
        match run(&args).expect("run --to") {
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
    fn open_value_named_to_is_not_a_to_flag() {
        // Parse-aware `--to` tracking: `--open --to` passes the literal
        // string "--to" as the open path (which then fails to load); it
        // must NOT be mistaken for the `--to OUT` flag. A naive
        // `args.contains("--to")` scan false-positives here.
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            "--to".to_string(),
            "--export".to_string(),
            "txt".to_string(),
        ];
        let err = run(&args).expect_err("--open --to must fail to load");
        assert!(
            err.contains("cannot load --to"),
            "must treat --to as the open value: {err:?}"
        );
    }

    #[test]
    fn bad_args_fail_loudly() {
        // Missing --open.
        let args = vec!["omaframe".to_string(), "--export".to_string(), "txt".to_string()];
        assert!(run(&args).is_err());
        // Bad export kind.
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "pdf".to_string(),
        ];
        assert!(run(&args).is_err());
        // Malformed selection.
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "txt".to_string(),
            "--selection".to_string(),
            "1,2,0,5".to_string(),
        ];
        assert!(run(&args).is_err());
        // Missing file (uses .oframe so it reaches IO, not the gate).
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            "/nonexistent/omaframe-missing.oframe".to_string(),
            "--export".to_string(),
            "txt".to_string(),
        ];
        assert!(run(&args).is_err());
        // Unknown flag.
        let args = vec!["omaframe".to_string(), "--frobnicate".to_string()];
        assert!(run(&args).is_err());
        // Missing --theme value.
        let args = vec![
            "omaframe".to_string(),
            "--open".to_string(),
            demo_oframe(),
            "--export".to_string(),
            "ansi".to_string(),
            "--theme".to_string(),
        ];
        assert!(run(&args).is_err());
    }
}
