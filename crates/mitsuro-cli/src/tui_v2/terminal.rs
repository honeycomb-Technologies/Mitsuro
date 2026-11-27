//! Outer terminal lifecycle guard for TUI v2.

use std::io::{self, Stdout, Write};

use anyhow::Result;
use crossterm::{
    cursor::{Hide, Show},
    event::{
        DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute, queue,
    terminal::{
        disable_raw_mode, enable_raw_mode, BeginSynchronizedUpdate, EndSynchronizedUpdate,
        EnterAlternateScreen, LeaveAlternateScreen,
    },
};
use ratatui::{backend::CrosstermBackend, Terminal};

type AppTerminal = Terminal<CrosstermBackend<Stdout>>;

pub struct TerminalSession {
    terminal: AppTerminal,
}

impl TerminalSession {
    pub fn enter() -> Result<Self> {
        enable_raw_mode()?;

        let mut stdout = io::stdout();
        if let Err(error) = enter_terminal_modes(&mut stdout) {
            let _ = disable_raw_mode();
            return Err(error.into());
        }

        let backend = CrosstermBackend::new(stdout);
        let terminal = match Terminal::new(backend) {
            Ok(terminal) => terminal,
            Err(error) => {
                restore_terminal_modes();
                return Err(error.into());
            }
        };

        Ok(Self { terminal })
    }

    pub fn draw<F>(&mut self, render: F) -> io::Result<()>
    where
        F: FnOnce(&mut ratatui::Frame),
    {
        // Wrap the full diff + cursor reposition in DEC Mode 2026 synchronized
        // output and hide the cursor before cells flush. Without this, Ratatui
        // walks the visible hardware cursor across animated rows (like the
        // bottom working edge) and emits `Show` before `MoveTo(composer)`.
        begin_synchronized_frame(self.terminal.backend_mut())?;
        let draw_result = self.terminal.draw(render).map(|_| ());
        let end_result = end_synchronized_frame(self.terminal.backend_mut());
        draw_result.and(end_result)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = leave_terminal_modes(self.terminal.backend_mut());
        let _ = disable_raw_mode();
    }
}

fn restore_terminal_modes() {
    let _ = disable_raw_mode();
    let _ = leave_terminal_modes(&mut io::stdout());
}

fn enter_terminal_modes(writer: &mut impl Write) -> io::Result<()> {
    execute!(
        writer,
        Hide,
        EnterAlternateScreen,
        EnableFocusChange,
        EnableMouseCapture,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )
}

fn begin_synchronized_frame(writer: &mut impl Write) -> io::Result<()> {
    queue!(writer, BeginSynchronizedUpdate, Hide)
}

fn end_synchronized_frame(writer: &mut impl Write) -> io::Result<()> {
    execute!(writer, EndSynchronizedUpdate)
}

fn leave_terminal_modes(writer: &mut impl Write) -> io::Result<()> {
    execute!(
        writer,
        EndSynchronizedUpdate,
        PopKeyboardEnhancementFlags,
        Show,
        LeaveAlternateScreen,
        DisableFocusChange,
        DisableMouseCapture,
        DisableBracketedPaste
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_sequences_restore_every_enabled_terminal_mode() {
        let mut enter = Vec::new();
        enter_terminal_modes(&mut enter).expect("enter modes");
        let enter = String::from_utf8(enter).expect("terminal escapes are UTF-8");
        assert!(enter.contains("\x1b[?25l"), "cursor was not hidden");
        assert!(
            enter.contains("\x1b[?1049h"),
            "alternate screen was not entered"
        );
        assert!(
            enter.contains("\x1b[?1004h"),
            "focus reporting was not enabled"
        );
        assert!(
            enter.contains("\x1b[?1000h"),
            "mouse capture was not enabled"
        );
        assert!(
            enter.contains("\x1b[?2004h"),
            "bracketed paste was not enabled"
        );
        assert!(
            enter.contains("\x1b[>1u"),
            "keyboard disambiguation was not enabled"
        );

        let mut leave = Vec::new();
        leave_terminal_modes(&mut leave).expect("leave modes");
        let leave = String::from_utf8(leave).expect("terminal escapes are UTF-8");
        assert!(
            leave.contains("\x1b[<1u"),
            "keyboard disambiguation was not restored"
        );
        assert!(leave.contains("\x1b[?25h"), "cursor was not restored");
        assert!(
            leave.contains("\x1b[?1049l"),
            "alternate screen was not left"
        );
        assert!(
            leave.contains("\x1b[?1004l"),
            "focus reporting was not disabled"
        );
        assert!(
            leave.contains("\x1b[?1000l"),
            "mouse capture was not disabled"
        );
        assert!(
            leave.contains("\x1b[?2004l"),
            "bracketed paste was not disabled"
        );
        assert!(
            leave.contains("\x1b[?2026l"),
            "synchronized output was not ended on exit"
        );
    }

    #[test]
    fn synchronized_frame_hides_cursor_and_wraps_with_dec_2026() {
        let mut frame_bytes = Vec::new();
        begin_synchronized_frame(&mut frame_bytes).expect("begin sync frame");
        end_synchronized_frame(&mut frame_bytes).expect("end sync frame");
        let seq = String::from_utf8(frame_bytes).expect("valid utf8 escapes");
        let begin_pos = seq.find("\x1b[?2026h").expect("DEC 2026 begin");
        let hide_pos = seq.find("\x1b[?25l").expect("cursor hide");
        let end_pos = seq.find("\x1b[?2026l").expect("DEC 2026 end");
        assert!(begin_pos < hide_pos && hide_pos < end_pos);
    }
}
