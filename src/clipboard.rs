//! Clipboard: `wl-copy` with an OSC52 fallback.
//!
//! [`copy_text`] prefers the native `wl-copy` binary (Wayland/Omarchy) and
//! falls back to an OSC52 escape, which capable terminals also understand
//! over SSH or inside tmux.
//!
//! OSC52 is written to stderr, never stdout: mid-TUI Ratatui owns stdout,
//! and interleaving a raw escape there corrupts the current frame.

/// Maximum byte length of the emitted OSC52 escape, wrapper included.
///
/// Terminals cap OSC sequences (often 100KB or less); beyond that the paste
/// is truncated or dropped. Base64 inflates the payload to 4/3, so the cap
/// is checked on the sequence as written. Oversize input yields `Err` naming
/// the cap instead of a silently truncated paste.
pub const OSC52_MAX_BYTES: usize = 100 * 1024;

/// Bytes the OSC52 wrapper adds around the base64 payload
/// (`ESC ] 52 ; c ;` + `BEL`).
const OSC52_WRAPPER_BYTES: usize = 8;

/// Copy `s` to the clipboard, preferring `wl-copy` and falling back to
/// OSC52 on stderr. Returns the method used, or an error naming both
/// failures.
pub fn copy_text(s: &str) -> Result<String, String> {
    match try_wl_copy(s) {
        Ok(()) => Ok("wl-copy".to_string()),
        Err(wl_err) => match try_osc52(s) {
            Ok(()) => Ok("osc52".to_string()),
            Err(osc_err) => Err(format!(
                "clipboard failed: wl-copy ({wl_err}) and OSC52 ({osc_err}) both failed"
            )),
        },
    }
}

/// Read text from `wl-paste`. `Err` when the binary is missing, exits
/// non-zero (nothing selected) or IO fails; callers fall back to the
/// in-session copy buffer.
pub fn paste_text() -> Result<String, String> {
    use std::process::{Command, Stdio};

    let out = Command::new("wl-paste")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("wl-paste unavailable ({e})"))?;
    if !out.status.success() {
        return Err("wl-paste found no clipboard content".to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Pipe `s` through `wl-copy` via stdin.
fn try_wl_copy(s: &str) -> Result<(), String> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;

    if let Some(stdin) = child.stdin.as_mut() {
        if let Err(e) = stdin.write_all(s.as_bytes()) {
            // Reap the child: returning early would leave a zombie.
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.to_string());
        }
    }
    // Close the pipe so `wl-copy` sees EOF before we wait.
    drop(child.stdin.take());
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy exited with {status}"))
    }
}

/// Write an OSC52 clipboard escape to stderr.
fn try_osc52(s: &str) -> Result<(), String> {
    write_osc52(&mut std::io::stderr().lock(), s)
}

/// Encode and write `ESC ] 52 ; c ; <base64> BEL` to `out`, enforcing
/// [`OSC52_MAX_BYTES`]. Takes any writer so tests never touch a terminal fd.
fn write_osc52(out: &mut dyn std::io::Write, s: &str) -> Result<(), String> {
    // `dyn Write` methods resolve without importing the trait.
    let seq_len = OSC52_WRAPPER_BYTES + s.len().div_ceil(3) * 4;
    if seq_len > OSC52_MAX_BYTES {
        return Err(format!(
            "text too large for OSC52 ({seq_len} byte sequence > {} byte cap); \
             narrow the selection or install wl-copy",
            OSC52_MAX_BYTES
        ));
    }
    let b64 = base64_encode(s.as_bytes());
    let seq = format!("\x1b]52;c;{b64}\x07");
    debug_assert_eq!(seq.len(), seq_len);
    out.write_all(seq.as_bytes())
        .map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    Ok(())
}

/// Standard base64 (RFC 4648 §4) without new dependencies.
fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        // `chunks(3)` never yields an empty slice, so `[0]` is safe.
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
    }

    #[test]
    fn osc52_writes_exact_escape_to_sink() {
        let mut buf: Vec<u8> = Vec::new();
        write_osc52(&mut buf, "hello").unwrap();
        assert_eq!(buf, b"\x1b]52;c;aGVsbG8=\x07");
        // Empty input is a well-formed (clearing) sequence.
        buf.clear();
        write_osc52(&mut buf, "").unwrap();
        assert_eq!(buf, b"\x1b]52;c;\x07");
    }

    #[test]
    fn osc52_rejects_oversize_input() {
        let big = "x".repeat(OSC52_MAX_BYTES + 1);
        let mut buf: Vec<u8> = Vec::new();
        let err = write_osc52(&mut buf, &big).unwrap_err();
        assert!(
            err.contains("too large for OSC52"),
            "unexpected error: {err}"
        );
        assert!(buf.is_empty(), "rejected input must write nothing");
        // Largest input whose emitted sequence still fits the cap.
        let max_input = (OSC52_MAX_BYTES - OSC52_WRAPPER_BYTES) / 4 * 3;
        let edge = "y".repeat(max_input);
        assert!(write_osc52(&mut Vec::new(), &edge).is_ok());
    }
}
