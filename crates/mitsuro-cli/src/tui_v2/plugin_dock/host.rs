//! Crash-isolated subprocess dock plugin host.
//!
//! Spawns community dock plugins or the internal LibRetro worker as a child
//! process speaking `protocol::{HostMessage, DecodedPluginOutput}`. If a plugin
//! crashes, writes garbage, or hangs, the Mitsuro TUI stays completely intact.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;

use parking_lot::Mutex;

use super::graphics::PluginFrame;
use super::protocol::{read_next_plugin_output, DecodedPluginOutput, HostMessage, StyledTextLine};

const MAX_STDERR_LINES: usize = 16;

#[derive(Debug, Clone)]
pub enum SubprocessFrame {
    None,
    Text(Vec<StyledTextLine>),
    Pixels(PluginFrame),
}

struct SharedChildState {
    frame: SubprocessFrame,
    frame_seq: u64,
    status: Option<String>,
    stderr_tail: VecDeque<String>,
    exited: Option<String>,
}

pub struct SubprocessPlugin {
    child: Child,
    stdin: Option<ChildStdin>,
    shared: Arc<Mutex<SharedChildState>>,
    last_seen_seq: u64,
}

impl SubprocessPlugin {
    pub fn spawn(
        program: &str,
        args: &[String],
        cwd: Option<&Path>,
        cols: u16,
        rows: u16,
        pixel_width: u32,
        pixel_height: u32,
    ) -> anyhow::Result<Self> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }

        let mut child = cmd
            .spawn()
            .map_err(|err| anyhow::anyhow!("Failed to launch dock plugin '{program}': {err}"))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let shared = Arc::new(Mutex::new(SharedChildState {
            frame: SubprocessFrame::None,
            frame_seq: 0,
            status: None,
            stderr_tail: VecDeque::with_capacity(MAX_STDERR_LINES),
            exited: None,
        }));

        if let Some(stdout) = stdout {
            let shared_out = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("mitsuro-dock-stdout".to_owned())
                .spawn(move || {
                    let mut reader = BufReader::new(stdout);
                    loop {
                        match read_next_plugin_output(&mut reader) {
                            Ok(Some(DecodedPluginOutput::TextFrame { lines, status })) => {
                                let mut guard = shared_out.lock();
                                guard.frame = SubprocessFrame::Text(lines);
                                guard.frame_seq = guard.frame_seq.saturating_add(1);
                                if status.is_some() {
                                    guard.status = status;
                                }
                            }
                            Ok(Some(DecodedPluginOutput::PixelFrame {
                                width,
                                height,
                                rgba,
                                status,
                            })) => {
                                let mut guard = shared_out.lock();
                                guard.frame = SubprocessFrame::Pixels(PluginFrame::from_rgba(
                                    rgba, width, height,
                                ));
                                guard.frame_seq = guard.frame_seq.saturating_add(1);
                                if status.is_some() {
                                    guard.status = status;
                                }
                            }
                            Ok(Some(DecodedPluginOutput::Status(text))) => {
                                let mut guard = shared_out.lock();
                                guard.status = Some(text);
                                guard.frame_seq = guard.frame_seq.saturating_add(1);
                            }
                            Ok(Some(DecodedPluginOutput::Log(line))) => {
                                tracing::debug!(target: "mitsuro_dock_plugin", "{line}");
                            }
                            Ok(None) => {
                                let mut guard = shared_out.lock();
                                if guard.exited.is_none() {
                                    guard.exited = Some("Plugin process ended.".to_owned());
                                    guard.frame_seq = guard.frame_seq.saturating_add(1);
                                }
                                break;
                            }
                            Err(err) => {
                                let mut guard = shared_out.lock();
                                guard.exited = Some(format!("Plugin protocol error: {err}"));
                                guard.frame_seq = guard.frame_seq.saturating_add(1);
                                break;
                            }
                        }
                    }
                })?;
        }

        if let Some(stderr) = stderr {
            let shared_err = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("mitsuro-dock-stderr".to_owned())
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let mut guard = shared_err.lock();
                        if guard.stderr_tail.len() >= MAX_STDERR_LINES {
                            guard.stderr_tail.pop_front();
                        }
                        guard.stderr_tail.push_back(trimmed.to_owned());
                    }
                })?;
        }

        let mut plugin = Self {
            child,
            stdin,
            shared,
            last_seen_seq: 0,
        };
        plugin.send(&HostMessage::Init {
            cols,
            rows,
            pixel_width,
            pixel_height,
        });
        Ok(plugin)
    }

    pub fn send(&mut self, msg: &HostMessage) {
        let Some(stdin) = self.stdin.as_mut() else {
            return;
        };
        if let Ok(mut json) = serde_json::to_string(msg) {
            json.push('\n');
            if stdin.write_all(json.as_bytes()).is_err() || stdin.flush().is_err() {
                self.stdin = None;
            }
        }
    }

    /// Check child exit status and return true if a fresh frame/status arrived.
    pub fn poll_update(&mut self) -> bool {
        if let Ok(Some(status)) = self.child.try_wait() {
            let mut guard = self.shared.lock();
            if !status.success() {
                let tail = guard
                    .stderr_tail
                    .back()
                    .map(|line| format!(" ({line})"))
                    .unwrap_or_default();
                guard.exited = Some(format!("Exited with {status}{tail}"));
            } else if guard.exited.is_none() {
                guard.exited = Some("Plugin exited cleanly.".to_owned());
            }
        }
        let seq = self.shared.lock().frame_seq;
        if seq != self.last_seen_seq {
            self.last_seen_seq = seq;
            true
        } else {
            false
        }
    }

    pub fn snapshot(&self) -> (SubprocessFrame, Option<String>, Option<String>) {
        let guard = self.shared.lock();
        (
            guard.frame.clone(),
            guard.status.clone(),
            guard.exited.clone(),
        )
    }
}

impl Drop for SubprocessPlugin {
    fn drop(&mut self) {
        self.send(&HostMessage::Shutdown);
        self.stdin = None;
        // Give the worker up to 500ms to flush SRAM/RTC save files cleanly before killing.
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subprocess_plugin_receives_text_frame_and_isolates_exit() {
        let script = r#"printf '{"type":"text_frame","lines":[{"text":"hello from child","tone":"success"}],"status":"ready"}\n'; exit 0"#;
        let mut host = SubprocessPlugin::spawn(
            "sh",
            &["-c".to_owned(), script.to_owned()],
            None,
            40,
            12,
            320,
            192,
        )
        .expect("spawn sh plugin");

        let mut got_text = false;
        for _ in 0..40 {
            host.poll_update();
            let (frame, status, _) = host.snapshot();
            if let SubprocessFrame::Text(lines) = frame {
                assert_eq!(lines[0].text, "hello from child");
                assert_eq!(status.as_deref(), Some("ready"));
                got_text = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(got_text, "expected text frame from subprocess");
    }

    #[test]
    fn subprocess_crash_is_contained_and_reported() {
        let mut host = SubprocessPlugin::spawn(
            "sh",
            &["-c".to_owned(), "echo 'boom' >&2; exit 42".to_owned()],
            None,
            40,
            12,
            320,
            192,
        )
        .expect("spawn crashing plugin");

        let mut saw_exit = None;
        for _ in 0..40 {
            host.poll_update();
            let (_, _, exited) = host.snapshot();
            if exited.as_ref().is_some_and(|m| m.contains("42")) {
                saw_exit = exited;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(
            saw_exit.as_deref().is_some_and(|m| m.contains("42")),
            "expected contained exit message, got {saw_exit:?}"
        );
    }
}
