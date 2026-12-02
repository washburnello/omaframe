//! omaframe — native terminal TUI wireframing app.
//!
//! `omaframe [FILE]` opens the file or starts an 80×24 document bound to that
//! path. Routing precedence is strict: modal file dialog / unsaved choice,
//! then the focused text field, then nothing (the app is mouse-only).
//! Terminal state is restored on exit and on panic.

mod app;
mod event;
mod options;
mod pointer;
mod startup;
mod ui;

use std::io::{self, Write};
use std::path::PathBuf;

use crossterm::{
    cursor::{Hide, Show},
    event::{
        poll, read, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste,
        EnableMouseCapture,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use omaframe::theme;
use ratatui::{backend::CrosstermBackend, layout::Rect, Terminal};

use app::App;

fn restore_terminal() {
    // Hand the shell its own pointer back before leaving the alternate screen.
    pointer::reset();
    let _ = terminal::disable_raw_mode();
    let mut out = io::stdout();
    // Release the Shift-modifier mouse request before leaving the screen.
    let _ = out.write_all(shift_mouse_seq(false).as_bytes());
    let _ = execute!(
        out,
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste,
        Show
    );
    let _ = out.flush();
}

/// XTSHIFTESCAPE: ask the terminal to pass Shift-modified mouse reports
/// through instead of using them for text selection (Ghostty, foot and kitty
/// swallow Shift+drag by default, which freezes Box/Line shift gestures).
/// Terminals that ignore it behave as before; the sticky square/h-first locks
/// cover those. Requested on startup, released on exit.
fn shift_mouse_seq(enable: bool) -> &'static str {
    if enable {
        "\x1b[>1s"
    } else {
        "\x1b[>0s"
    }
}

fn request_shift_mouse(out: &mut impl Write) {
    let _ = out.write_all(shift_mouse_seq(true).as_bytes());
    let _ = out.flush();
}

/// Panic while the alternate screen is up must still restore the terminal
/// before the default hook prints the backtrace.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        prev(info);
    }));
}

/// Terminal rect for mouse mapping (refreshed on resize).
fn term_area(w: u16, h: u16) -> Rect {
    Rect::new(0, 0, w, h)
}

fn real_main() -> Result<(), Box<dyn std::error::Error>> {
    use std::io::IsTerminal as _;
    if !io::stdout().is_terminal() {
        return Err("needs a terminal to run (try `omaframe-export` for headless export)".into());
    }
    let arg_path = std::env::args().nth(1).map(PathBuf::from);
    let (doc, file_path) = startup::open_or_create(arg_path);
    let mut app = App::new(doc, file_path);
    // Watcher first: it seeds the disk state, so a change between the seed
    // and the load below is still caught on the next check.
    let mut watch = theme::ThemeWatch::new();
    let mut theme = theme::load();

    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    // Ratatui draws its own cursor cell: hide the terminal cursor so it never
    // double-renders over the canvas cursor.
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture, Hide)?;
    request_shift_mouse(&mut stdout);
    // Bracketed paste delivers terminal pastes as one `Event::Paste`.
    execute!(stdout, EnableBracketedPaste)?;
    // OSC 22 support is probed once, before the event loop starts reading
    // stdin, so a terminal reply is consumed here instead of arriving as keys.
    pointer::detect();
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let (mut tw, mut th) = terminal::size().unwrap_or((80, 24));
    // Follow the rail only when the active tool changes, and re-clamp the
    // viewport only when the cursor moves: wheel/pan scrolling must keep its
    // position instead of snapping back to a stationary cursor.
    let mut followed_tool = app.tool;
    let mut tracked_cursor = app.cursor;

    loop {
        // Playback owns the frame while it runs: advance the playhead before
        // drawing so the wake-up shows the new frame, never the old one.
        app.tick_playback(std::time::Instant::now());
        // The live frame's own area drives the cursor clamp, before render,
        // so the same frame already shows the correct window.
        let mut cur = (tw, th);
        // Hover previews follow the cursor; memoized, so a stationary pointer
        // costs a generation check per frame.
        app.refresh_hover();
        app.sync_inspector();
        terminal.draw(|f| {
            let area = f.area();
            cur = (area.width, area.height);
            let areas = ui::compute_layout_sized(
                area,
                app.doc.layers.len(),
                app.palette_tab,
                app.builder_active(),
                &app.options.panel_sizes(),
                app.timeline_visible(),
            );
            if app.tool != followed_tool {
                followed_tool = app.tool;
                ui::follow_active_tool(&mut app, areas.tools.height as usize);
            }
            app.timeline_visible_frames = ui::timeline_visible_frames(&areas, &app);
            if app.cursor != tracked_cursor {
                tracked_cursor = app.cursor;
                app.ensure_cursor_visible(
                    areas.canvas.width as i32,
                    areas.canvas.height as i32,
                );
            } else {
                app.visible = (areas.canvas.width as i32, areas.canvas.height as i32);
            }
            ui::render(f, &app, &theme);
        })?;
        (tw, th) = cur;
        app.term = (tw, th);
        if app.should_quit {
            break;
        }
        // Timed states (delete arm, copy flash, status message) expire
        // without input; the next loop iteration redraws the cleared row.
        app.expire_delete_arm();
        app.expire_frame_delete();
        app.expire_copy_flash();
        app.expire_status();
        // Poll (don't block) so the theme watcher gets a timeslice; while the
        // canvas animates or the timeline plays, poll at that cadence instead
        // of 250 ms.
        let poll_ms = match (app.animation_poll_ms(), app.playback_poll_ms()) {
            (Some(a), Some(p)) => a.min(p),
            (Some(ms), None) | (None, Some(ms)) => ms,
            (None, None) => 250,
        };
        if poll(std::time::Duration::from_millis(poll_ms))? {
            let ev = read()?;
            if let Some((w, h)) = event::dispatch(&mut app, term_area(tw, th), ev) {
                tw = w;
                th = h;
            }
        }
        // Live theme reload: re-tints chrome, ANSI slots and panel swatches;
        // frozen RGB cells are untouched by design.
        if let Some(path) = watch.check() {
            theme = theme::load();
            app.set_status(format!("theme: {}", theme::theme_name(&path)));
        }
    }

    restore_terminal();
    Ok(())
}

fn main() {
    install_panic_hook();
    if let Err(e) = real_main() {
        restore_terminal();
        eprintln!("omaframe: {e}");
        std::process::exit(1);
    }
}
