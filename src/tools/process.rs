use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::cancel::CANCELLED;

/// How long to wait for stdout/stderr pipes after the child itself exits.
/// A descendant may keep the pipe open indefinitely; waiting forever would
/// hang the whole agent even though the tool command already finished.
const PIPE_DRAIN_GRACE: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub struct ProcessOutput {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

pub(crate) fn kill_tree(child: &mut std::process::Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // SAFETY: the child leads its own process group; a stale pid is
        // rejected by the kernel (ESRCH) and is safe.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn run_process(
    command: &str,
    args: &[String],
    envs: Vec<(String, String)>,
    cwd: Option<&str>,
    input: &str,
    timeout_ms: u64,
) -> Result<ProcessOutput, String> {
    run_process_inner(command, args, envs, cwd, input, timeout_ms, &|| false, None)
}

pub fn run_process_cancellable(
    command: &str,
    args: &[String],
    envs: Vec<(String, String)>,
    cwd: Option<&str>,
    input: &str,
    timeout_ms: u64,
    should_cancel: &dyn Fn() -> bool,
) -> Result<ProcessOutput, String> {
    run_process_inner(
        command,
        args,
        envs,
        cwd,
        input,
        timeout_ms,
        should_cancel,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_process_with_progress(
    command: &str,
    args: &[String],
    envs: Vec<(String, String)>,
    cwd: Option<&str>,
    input: &str,
    timeout_ms: u64,
    should_cancel: &dyn Fn() -> bool,
    on_stderr_line: &mut dyn FnMut(&str),
) -> Result<ProcessOutput, String> {
    run_process_inner(
        command,
        args,
        envs,
        cwd,
        input,
        timeout_ms,
        should_cancel,
        Some(on_stderr_line),
    )
}

#[allow(clippy::too_many_arguments)]
fn run_process_inner(
    command: &str,
    args: &[String],
    envs: Vec<(String, String)>,
    cwd: Option<&str>,
    input: &str,
    timeout_ms: u64,
    should_cancel: &dyn Fn() -> bool,
    mut on_stderr_line: Option<&mut dyn FnMut(&str)>,
) -> Result<ProcessOutput, String> {
    if should_cancel() {
        return Err(CANCELLED.to_owned());
    }
    let mut builder = Command::new(command);
    builder
        .args(args)
        .env_clear()
        .envs(envs)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        builder.current_dir(cwd);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        builder.process_group(0);
    }
    let mut child = builder
        .spawn()
        .map_err(|error| format!("spawn `{command}`: {error}"))?;

    let payload = input.to_owned();
    if let Some(mut stdin) = child.stdin.take() {
        thread::spawn(move || {
            let _ = stdin.write_all(payload.as_bytes());
            let _ = stdin.flush();
        });
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (out_buf, out_done) = spawn_capture(stdout);
    let (err_buf, err_done, err_lines) = if on_stderr_line.is_some() {
        let (buffer, lines, done) = spawn_line_capture(stderr);
        (buffer, done, Some(lines))
    } else {
        let (buffer, done) = spawn_capture(stderr);
        (buffer, done, None)
    };

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        emit_progress(err_lines.as_ref(), on_stderr_line.as_mut());
        if should_cancel() {
            kill_tree(&mut child);
            return Err(CANCELLED.to_owned());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                kill_tree(&mut child);
                return Err(format!("wait for `{command}`: {error}"));
            }
        }
        if timeout_ms > 0 && Instant::now() >= deadline {
            kill_tree(&mut child);
            return Err(format!("process timed out after {timeout_ms} ms"));
        }
        thread::sleep(Duration::from_millis(10));
    };
    let drain_deadline = Instant::now() + PIPE_DRAIN_GRACE;
    wait_capture(&out_done, drain_deadline);
    wait_capture(&err_done, drain_deadline);
    emit_progress(err_lines.as_ref(), on_stderr_line.as_mut());
    let stdout = captured_text(&out_buf);
    let stderr = captured_text(&err_buf);
    Ok(ProcessOutput {
        status,
        stdout,
        stderr,
    })
}

fn emit_progress(
    lines: Option<&mpsc::Receiver<String>>,
    callback: Option<&mut &mut dyn FnMut(&str)>,
) {
    let (Some(lines), Some(callback)) = (lines, callback) else {
        return;
    };
    while let Ok(line) = lines.try_recv() {
        (**callback)(&line);
    }
}

fn spawn_capture<R: Read + Send + 'static>(
    pipe: Option<R>,
) -> (Arc<Mutex<Vec<u8>>>, mpsc::Receiver<()>) {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let (done, finished) = mpsc::channel();
    let target = buffer.clone();
    thread::spawn(move || {
        if let Some(mut pipe) = pipe {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => target
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .extend_from_slice(&chunk[..read]),
                }
            }
        }
        let _ = done.send(());
    });
    (buffer, finished)
}

fn spawn_line_capture<R: Read + Send + 'static>(
    pipe: Option<R>,
) -> (
    Arc<Mutex<Vec<u8>>>,
    mpsc::Receiver<String>,
    mpsc::Receiver<()>,
) {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let (line_tx, lines) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let target = buffer.clone();
    thread::spawn(move || {
        if let Some(pipe) = pipe {
            let mut reader = BufReader::new(pipe);
            let mut chunk = Vec::new();
            loop {
                chunk.clear();
                match reader.read_until(b'\n', &mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        target
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .extend_from_slice(&chunk);
                        let text = String::from_utf8_lossy(&chunk);
                        let line = text.trim_end_matches(['\r', '\n']);
                        if !line.is_empty() {
                            let _ = line_tx.send(line.to_owned());
                        }
                    }
                }
            }
        }
        let _ = done.send(());
    });
    (buffer, lines, finished)
}

fn wait_capture(finished: &mpsc::Receiver<()>, deadline: Instant) {
    match finished.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(()) | Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => {}
    }
}

fn captured_text(buffer: &Arc<Mutex<Vec<u8>>>) -> String {
    let bytes = buffer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    String::from_utf8_lossy(&bytes).into_owned()
}
