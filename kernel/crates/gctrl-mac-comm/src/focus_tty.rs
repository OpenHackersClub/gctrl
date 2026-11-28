//! Focus the terminal pane attached to a tty.
//!
//! A process's controlling tty identifies its pane without any hook: iTerm2
//! exposes `tty` on every session and Terminal.app on every tab. The tty
//! reaches AppleScript as `item 1 of argv` after passing
//! [`crate::validate::tty`].
//!
//! iTerm2 is activated before its window is selected. macOS moves to the
//! Space holding a window only when the window is ordered front by the
//! active app; selecting it first, while another app is frontmost, reorders
//! the window on its own Space and `activate` then stays on the current one.

use crate::error::CommError;
use crate::model::FocusResponse;
use crate::validate;

#[cfg(target_os = "macos")]
const FOCUS_BY_TTY: &str = r#"
on run argv
  set target_tty to item 1 of argv
  if application "iTerm2" is running then
    tell application "iTerm2"
      repeat with w in windows
        repeat with t in tabs of w
          repeat with s in sessions of t
            if tty of s is target_tty then
              activate
              select w
              tell t to select
              tell s to select
              return "iterm2"
            end if
          end repeat
        end repeat
      end repeat
    end tell
  end if
  if application "Terminal" is running then
    tell application "Terminal"
      repeat with w in windows
        repeat with t in tabs of w
          if tty of t is target_tty then
            set selected of t to true
            set index of w to 1
            activate
            return "terminal"
          end if
        end repeat
      end repeat
    end tell
  end if
  return "not_found"
end run
"#;

/// Raise the iTerm2 session or Terminal.app tab whose tty is `tty`.
///
/// Returns `focused: true` with `reason` naming the app, or
/// `focused: false, reason: "terminal_not_found"` when no pane matches.
pub async fn focus_tty(tty: &str) -> Result<FocusResponse, CommError> {
    validate::tty(tty)?;

    #[cfg(target_os = "macos")]
    {
        let osa = crate::osascript::Osascript {
            timeout_ms: 3_000,
            target_label: "terminal",
        };
        let out = osa.run_with_args(&[FOCUS_BY_TTY], &[tty]).await?;
        if out.exit_code != 0 {
            return Err(crate::focus::classify_osascript_error(
                out.exit_code,
                &out.stderr,
                "terminal",
            ));
        }
        Ok(match out.stdout.trim() {
            "iterm2" => FocusResponse {
                focused: true,
                reason: Some("iTerm2".into()),
                deduped: false,
            },
            "terminal" => FocusResponse {
                focused: true,
                reason: Some("Terminal".into()),
                deduped: false,
            },
            _ => FocusResponse::skipped("terminal_not_found"),
        })
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err(CommError::NotSupported)
    }
}

#[cfg(target_os = "macos")]
const CLOSE_BY_TTY: &str = r#"
on run argv
  set target_tty to item 1 of argv
  if application "iTerm2" is running then
    tell application "iTerm2"
      repeat with w in windows
        repeat with t in tabs of w
          repeat with s in sessions of t
            if tty of s is target_tty then
              close s
              return "iterm2"
            end if
          end repeat
        end repeat
      end repeat
    end tell
  end if
  if application "Terminal" is running then
    tell application "Terminal"
      repeat with w in windows
        repeat with t in tabs of w
          if tty of t is target_tty then
            close t
            return "terminal"
          end if
        end repeat
      end repeat
    end tell
  end if
  return "not_found"
end run
"#;

/// Close the iTerm2 session or Terminal.app tab whose tty is `tty`.
/// Returns the app that closed it, or `None` when no pane matches. The
/// caller checks that only a shell is left on the tty.
pub async fn close_tty(tty: &str) -> Result<Option<String>, CommError> {
    validate::tty(tty)?;

    #[cfg(target_os = "macos")]
    {
        let osa = crate::osascript::Osascript {
            timeout_ms: 5_000,
            target_label: "terminal",
        };
        let out = osa.run_with_args(&[CLOSE_BY_TTY], &[tty]).await?;
        if out.exit_code != 0 {
            return Err(crate::focus::classify_osascript_error(out.exit_code, &out.stderr, "terminal"));
        }
        Ok(match out.stdout.trim() {
            "iterm2" => Some("iTerm2".into()),
            "terminal" => Some("Terminal".into()),
            _ => None,
        })
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err(CommError::NotSupported)
    }
}

// The line and the Return go as two writes: a TUI that reads them in one
// chunk takes the chunk for a paste and inserts the Return as a newline.
#[cfg(target_os = "macos")]
const TYPE_BY_TTY: &str = r#"
on run argv
  set target_tty to item 1 of argv
  set typed_line to item 2 of argv
  set cr to ASCII character 13
  if application "iTerm2" is running then
    tell application "iTerm2"
      repeat with w in windows
        repeat with t in tabs of w
          repeat with s in sessions of t
            if tty of s is target_tty then
              tell s to write text typed_line newline no
              delay 0.3
              tell s to write text cr newline no
              return "iterm2"
            end if
          end repeat
        end repeat
      end repeat
    end tell
  end if
  return "not_found"
end run
"#;

/// Type `line` and Return into the iTerm2 session whose tty is `tty`,
/// without raising it. Returns `false` when no iTerm2 session has that tty.
pub async fn type_into_tty(tty: &str, line: &str) -> Result<bool, CommError> {
    validate::tty(tty)?;
    validate::typed_line(line)?;

    #[cfg(target_os = "macos")]
    {
        let osa = crate::osascript::Osascript {
            timeout_ms: 5_000,
            target_label: "iTerm2",
        };
        let out = osa.run_with_args(&[TYPE_BY_TTY], &[tty, line]).await?;
        if out.exit_code != 0 {
            return Err(crate::focus::classify_osascript_error(out.exit_code, &out.stderr, "iTerm2"));
        }
        Ok(out.stdout.trim() == "iterm2")
    }

    #[cfg(not(target_os = "macos"))]
    {
        Err(CommError::NotSupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_invalid_tty_before_osascript() {
        for bad in ["ttys003", "/dev/ttys003\"", "/dev/../etc", "/dev/ttys0; rm"] {
            let r = focus_tty(bad).await;
            assert!(
                matches!(r, Err(CommError::Validation { field: "tty", .. })),
                "accepted {bad:?}"
            );
            assert!(matches!(close_tty(bad).await, Err(CommError::Validation { .. })));
            assert!(matches!(type_into_tty(bad, "\\1 approve").await, Err(CommError::Validation { .. })));
        }
    }

    #[tokio::test]
    async fn types_one_printable_line_only() {
        for bad in ["", "\\1 approve\n", "\\1 approve\r\\2 approve", "\u{1b}[A", "é"] {
            let r = type_into_tty("/dev/ttys003", bad).await;
            assert!(
                matches!(r, Err(CommError::Validation { field: "line", .. })),
                "accepted {bad:?}"
            );
        }
    }
}
