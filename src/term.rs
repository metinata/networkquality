//! The live progress line on the terminal.

use std::io::{IsTerminal, Write};

use crate::measure::Progress;
use crate::report;

/// Rewrites one line of stderr in place while the test runs.
pub struct ProgressLine {
    enabled: bool,
    /// The terminal understands escape codes. Old Windows consoles do not,
    /// and would print them as text.
    escapes: bool,
    /// Characters of the line on the screen; 0 when none is shown.
    shown: usize,
}

impl ProgressLine {
    /// Shows progress only when stderr is a terminal.
    pub fn new() -> ProgressLine {
        let enabled = std::io::stderr().is_terminal();
        ProgressLine {
            enabled,
            escapes: enabled && enable_escape_codes(),
            shown: 0,
        }
    }

    pub fn update(&mut self, p: &Progress) {
        if !self.enabled {
            return;
        }
        let line = match p {
            Progress::Config => "Getting the test configuration...".to_string(),
            Progress::Idle => "Measuring the latency of the idle connection...".to_string(),
            Progress::Load(load) => report::progress_line(load),
            Progress::Router => "Pinging the router with the line idle again...".to_string(),
        };
        let line = fit(&line, width().unwrap_or(80).saturating_sub(1));
        let mut err = std::io::stderr().lock();
        let _ = write!(err, "{}{line}", self.erase());
        let _ = err.flush();
        self.shown = line.chars().count();
    }

    pub fn clear(&mut self) {
        if self.shown > 0 {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "{}", self.erase());
            let _ = err.flush();
            self.shown = 0;
        }
    }

    /// Moves to the start of the line and erases what is shown there.
    fn erase(&self) -> String {
        if self.escapes {
            "\r\x1b[2K".to_string()
        } else {
            format!("\r{:width$}\r", "", width = self.shown)
        }
    }
}

impl Default for ProgressLine {
    fn default() -> Self {
        ProgressLine::new()
    }
}

impl Drop for ProgressLine {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Cuts `line` to `width` characters, so it never wraps (a wrapped line
/// cannot be rewritten in place).
fn fit(line: &str, width: usize) -> String {
    if line.chars().count() <= width {
        line.to_string()
    } else {
        let mut s: String = line.chars().take(width.saturating_sub(3)).collect();
        s.push_str("...");
        s
    }
}

/// Turns on escape codes for stderr; false if the console cannot do them.
#[cfg(windows)]
fn enable_escape_codes() -> bool {
    use windows_sys::Win32::System::Console::{
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_ERROR_HANDLE,
        SetConsoleMode,
    };
    // SAFETY: GetStdHandle has no preconditions; the mode functions get the
    // handle it returned and a valid pointer to a local.
    unsafe {
        let handle = GetStdHandle(STD_ERROR_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(handle, &mut mode) == 0 {
            // Not a console (a terminal such as mintty's pipe): it handles
            // the codes itself.
            return true;
        }
        mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
            || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
    }
}

#[cfg(not(windows))]
fn enable_escape_codes() -> bool {
    true
}

#[cfg(windows)]
fn width() -> Option<usize> {
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_ERROR_HANDLE,
    };
    // SAFETY: the info struct is plain data, zero is a valid value, and the
    // call writes it through a valid pointer.
    unsafe {
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if GetConsoleScreenBufferInfo(GetStdHandle(STD_ERROR_HANDLE), &mut info) == 0 {
            return None;
        }
        let w = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
        usize::try_from(w).ok().filter(|w| *w > 0)
    }
}

#[cfg(unix)]
fn width() -> Option<usize> {
    // SAFETY: winsize is plain data and TIOCGWINSZ writes it through a valid
    // pointer.
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDERR_FILENO, libc::TIOCGWINSZ, &mut ws) != 0 {
            return None;
        }
        Some(usize::from(ws.ws_col)).filter(|w| *w > 0)
    }
}

#[cfg(not(any(windows, unix)))]
fn width() -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_are_cut() {
        assert_eq!(fit("short", 10), "short");
        assert_eq!(fit("0123456789abc", 10), "0123456...");
        assert_eq!(fit("0123456789", 10), "0123456789");
    }

    #[test]
    fn without_escape_codes_the_line_is_erased_with_spaces() {
        let line = |escapes, shown| ProgressLine {
            enabled: true,
            escapes,
            shown,
        };
        assert_eq!(line(true, 5).erase(), "\r\x1b[2K");
        assert_eq!(line(false, 5).erase(), "\r     \r");
        assert_eq!(line(false, 0).erase(), "\r\r");
    }
}
