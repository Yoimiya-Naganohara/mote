//! Background jobs that survive the agent exiting.
//!
//! `mote job-serve` is the detached runner (created through WMI on
//! Windows or in its own Unix session), listening on loopback with a token in
//! `<jobs-dir>/runner.json`. Job records and logs are files under the jobs dir.
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cancel::CANCELLED;

static COUNTER: AtomicU64 = AtomicU64::new(0);

const IDLE_DEFAULT_MS: u64 = 10 * 60 * 1000;
const RUNNER_START_RETRIES_DEFAULT: u32 = 3;
const RUNNER_START_BACKOFF_MS_DEFAULT: u64 = 250;
const RUNNER_START_BACKOFF_MS_MAX: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RunnerStartPolicy {
    retries: u32,
    backoff_ms: u64,
}

impl Default for RunnerStartPolicy {
    fn default() -> Self {
        Self {
            retries: RUNNER_START_RETRIES_DEFAULT,
            backoff_ms: RUNNER_START_BACKOFF_MS_DEFAULT,
        }
    }
}

impl RunnerStartPolicy {
    fn from_env() -> Self {
        Self::from_values(
            crate::config::env_value("JOBS_START_RETRIES"),
            crate::config::env_value("JOBS_START_BACKOFF_MS"),
        )
    }

    fn from_values(retries: Option<String>, backoff_ms: Option<String>) -> Self {
        let defaults = Self::default();
        Self {
            retries: retries
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(defaults.retries),
            backoff_ms: backoff_ms
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(defaults.backoff_ms),
        }
    }

    fn backoff(&self, retry_index: u32) -> Duration {
        if self.backoff_ms == 0 {
            return Duration::ZERO;
        }
        let factor = 1u64 << retry_index.min(63);
        let millis = self
            .backoff_ms
            .saturating_mul(factor)
            .min(RUNNER_START_BACKOFF_MS_MAX);
        Duration::from_millis(millis)
    }
}

fn is_retryable_runner_start_error(error: &str) -> bool {
    error.contains("Win32_Process.Create returned 8")
}

fn retry_runner_start<F>(policy: &RunnerStartPolicy, mut attempt: F) -> Result<(), String>
where
    F: FnMut() -> Result<(), String>,
{
    let mut retry_index = 0u32;
    loop {
        match attempt() {
            Ok(()) => return Ok(()),
            Err(error) => {
                if !is_retryable_runner_start_error(&error) || retry_index >= policy.retries {
                    return Err(error);
                }
                let delay = policy.backoff(retry_index);
                let delay_ms = delay.as_millis();
                eprintln!(
                    "warning: job runner start failed (attempt {}/{}): {error}; retrying in {delay_ms} ms",
                    retry_index + 1,
                    policy.retries + 1
                );
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                retry_index += 1;
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct JobRecord {
    id: String,
    state: String,
    #[serde(default)]
    session: String,
    #[serde(default)]
    label: String,
    command: String,
    cwd: String,
    #[serde(default)]
    timeout_ms: u64,
    #[serde(default)]
    pid: Option<u32>,
    created_at: u64,
    started_at: u64,
    updated_at: u64,
    #[serde(default)]
    finished_at: Option<u64>,
    #[serde(default)]
    exit_code: Option<i32>,
    #[serde(default)]
    error: String,
    log_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cancel_requested: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timed_out: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    adopted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct RunnerMeta {
    pid: u32,
    port: u16,
    token: String,
    version: u32,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn new_id() -> String {
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    format!(
        "{:x}-{:x}-{:x}",
        now_ms(),
        nanos ^ ((std::process::id() as u64) << 16),
        count
    )
}

fn random_token() -> String {
    let mut seed =
        now_ms() ^ ((std::process::id() as u64) << 32) ^ COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut out = String::with_capacity(32);
    for _ in 0..4 {
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        let value = seed.wrapping_mul(0x2545F4914F6CDD1D);
        out.push_str(&format!("{value:016x}"));
    }
    out
}

fn read_json<T: for<'de> Deserialize<'de>>(file: &Path) -> Option<T> {
    let text = fs::read_to_string(file).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_json_atomic<T: Serialize>(file: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = file.with_file_name(format!(
        "{}.{}.{}.tmp",
        file.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("tmp"),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    fs::write(&temp, text)?;
    restrict_file(&temp);
    if fs::rename(&temp, file).is_err() {
        let _ = fs::remove_file(file);
        fs::rename(&temp, file)?;
    }
    Ok(())
}

#[cfg(unix)]
fn restrict_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) {}

#[cfg(unix)]
fn restrict_dir(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_dir(_path: &Path) {}

fn runner_file(dir: &Path) -> PathBuf {
    dir.join("runner.json")
}

fn lock_file(dir: &Path) -> PathBuf {
    dir.join("runner.lock")
}

fn records_dir(dir: &Path) -> PathBuf {
    dir.join("jobs")
}

fn logs_dir(dir: &Path) -> PathBuf {
    dir.join("logs")
}

fn save_job(dir: &Path, record: &JobRecord) -> std::io::Result<()> {
    write_json_atomic(
        &records_dir(dir).join(format!("{}.json", record.id)),
        record,
    )
}

fn tail_lines(file: &Path, lines: usize) -> String {
    if lines == 0 {
        return String::new();
    }
    let Ok(mut handle) = fs::File::open(file) else {
        return String::new();
    };
    use std::io::{Read, Seek, SeekFrom};
    let Ok(len) = handle.metadata().map(|meta| meta.len()) else {
        return String::new();
    };
    let chunk = 64 * 1024u64;
    let mut position = len;
    let mut collected = Vec::new();
    let mut newlines = 0usize;
    while position > 0 && newlines <= lines {
        let take = chunk.min(position);
        position -= take;
        if handle.seek(SeekFrom::Start(position)).is_err() {
            break;
        }
        let mut buffer = vec![0u8; take as usize];
        if handle.read_exact(&mut buffer).is_err() {
            break;
        }
        newlines += buffer.iter().filter(|byte| **byte == b'\n').count();
        let mut merged = buffer;
        merged.extend_from_slice(&collected);
        collected = merged;
    }
    let text = String::from_utf8_lossy(&collected);
    let mut parts: Vec<&str> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    if parts.len() > lines {
        parts = parts.split_off(parts.len() - lines);
    }
    parts.join("\n")
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        let output = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output();
        match output {
            Ok(output) => String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()),
            Err(_) => false,
        }
    }
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks whether the pid exists.
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
}

fn kill_pid_tree(pid: u32) {
    if pid == 0 {
        return;
    }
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
        // SAFETY: child leads its own process group; negative pid signals tree.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
}

fn shell_invocation(command: &str, shell: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        let shell_path = if shell.is_empty() {
            String::from("powershell.exe")
        } else {
            shell.to_owned()
        };
        let lower = shell_path.to_ascii_lowercase();
        if lower == "cmd" || lower == "cmd.exe" || lower.ends_with("\\cmd.exe") {
            return (
                shell_path,
                vec![
                    String::from("/d"),
                    String::from("/s"),
                    String::from("/c"),
                    command.to_owned(),
                ],
            );
        }
        return (
            shell_path,
            vec![
                "-NoProfile".to_owned(),
                "-Command".to_owned(),
                command.to_owned(),
            ],
        );
    }
    let shell_path = if shell.is_empty() {
        String::from("/bin/sh")
    } else {
        shell.to_owned()
    };
    (shell_path, vec![String::from("-c"), command.to_owned()])
}

// ---------------------------------------------------------------- client side

fn quote_win_arg(value: &str) -> String {
    if !value.is_empty() && !value.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        value.to_owned()
    } else {
        format!("\"{}\"", value.replace('"', "\\\""))
    }
}

fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn start_runner(dir: &Path, idle_ms: u64) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|error| format!("create jobs dir: {error}"))?;
    let exe = std::env::current_exe().map_err(|error| format!("current exe: {error}"))?;
    let exe = exe.to_string_lossy().into_owned();
    let dir_text = dir.to_string_lossy().into_owned();
    if cfg!(windows) {
        let command_line = [
            quote_win_arg(&exe),
            String::from("job-serve"),
            String::from("--data-dir"),
            quote_win_arg(&dir_text),
            String::from("--idle-ms"),
            idle_ms.to_string(),
        ]
        .join(" ");
        let script = format!(
            "$r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{ CommandLine = {}; CurrentDirectory = {} }}; if ($r.ReturnValue -ne 0) {{ [Console]::Error.Write(\"Win32_Process.Create returned $($r.ReturnValue)\"); exit 1 }}",
            ps_quote(&command_line),
            ps_quote(&dir_text),
        );
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|error| format!("start job runner: {error}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_owned()
            } else if !stdout.trim().is_empty() {
                stdout.trim().to_owned()
            } else {
                format!("exit {:?}", output.status.code())
            };
            return Err(format!("start job runner: {detail}"));
        }
        return Ok(());
    }
    let mut command = Command::new(&exe);
    command
        .arg("job-serve")
        .arg("--data-dir")
        .arg(dir)
        .arg("--idle-ms")
        .arg(idle_ms.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("start job runner: {error}"))?;
    let _ = child.try_wait();
    Ok(())
}

fn rpc_once(meta: &RunnerMeta, request: &Value, timeout: Duration) -> Result<Value, String> {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], meta.port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| format!("connect job runner: {error}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut body = request.clone();
    if let Some(object) = body.as_object_mut() {
        object.insert(String::from("token"), Value::String(meta.token.clone()));
    }
    let line = format!("{body}\n");
    stream
        .write_all(line.as_bytes())
        .map_err(|error| format!("write job runner: {error}"))?;
    let _ = stream.flush();
    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    reader
        .read_line(&mut reply)
        .map_err(|error| format!("read job runner: {error}"))?;
    serde_json::from_str(reply.trim()).map_err(|error| format!("invalid job reply: {error}"))
}

fn ping(meta: &RunnerMeta) -> bool {
    rpc_once(
        meta,
        &json!({ "operation": "ping" }),
        Duration::from_secs(2),
    )
    .map(|value| value.get("ok").and_then(Value::as_bool) == Some(true))
    .unwrap_or(false)
}

fn lock_is_stale(lock: &Path) -> bool {
    let Some(value) = read_json::<Value>(lock) else {
        return true;
    };
    let at = value.get("at").and_then(Value::as_u64).unwrap_or(0);
    at == 0 || now_ms().saturating_sub(at) > 15000
}

fn ensure_runner(dir: &Path, idle_ms: u64) -> Result<RunnerMeta, String> {
    let meta_file = runner_file(dir);
    if let Some(meta) = read_json::<RunnerMeta>(&meta_file) {
        // A freshly spawned runner may be slow to enter its accept loop under
        // load; retry briefly before treating the metadata as stale so two
        // detached runners never compete for the same jobs directory.
        for attempt in 0..3 {
            if ping(&meta) {
                return Ok(meta);
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(250));
            }
        }
    }
    fs::create_dir_all(dir).map_err(|error| format!("create jobs dir: {error}"))?;
    let lock = lock_file(dir);
    let mut locked = false;
    for _ in 0..3 {
        match OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(mut file) => {
                let _ = write!(
                    file,
                    "{}",
                    json!({ "pid": std::process::id(), "at": now_ms() })
                );
                locked = true;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if lock_is_stale(&lock) {
                    let _ = fs::remove_file(&lock);
                    continue;
                }
                let deadline = now_ms() + 15000;
                while now_ms() < deadline {
                    if let Some(meta) = read_json::<RunnerMeta>(&meta_file)
                        && ping(&meta)
                    {
                        return Ok(meta);
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                return Err(String::from("timed out waiting for the job runner"));
            }
            Err(error) => return Err(format!("lock job runner startup: {error}")),
        }
    }
    if !locked {
        return Err(String::from("could not lock the job runner startup"));
    }
    let result = (|| -> Result<RunnerMeta, String> {
        let _ = fs::remove_file(&meta_file);
        let policy = RunnerStartPolicy::from_env();
        retry_runner_start(&policy, || start_runner(dir, idle_ms))?;
        let deadline = now_ms() + 15000;
        while now_ms() < deadline {
            if let Some(meta) = read_json::<RunnerMeta>(&meta_file)
                && ping(&meta)
            {
                return Ok(meta);
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(String::from("job runner did not become ready"))
    })();
    let _ = fs::remove_file(&lock);
    result
}

fn call_runner(dir: &Path, request: &Value) -> Result<Value, String> {
    let idle_ms = crate::config::env_value("JOBS_IDLE_MS")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(IDLE_DEFAULT_MS);
    let mut meta = ensure_runner(dir, idle_ms)?;
    let timeout = Duration::from_secs(60);
    match rpc_once(&meta, request, timeout) {
        Ok(value) => Ok(value),
        Err(error) => {
            if !(error.contains("connect job runner") || error.contains("read job runner")) {
                return Err(error);
            }
            if let Some(current) = read_json::<RunnerMeta>(&runner_file(dir))
                && current.pid == meta.pid
            {
                let _ = fs::remove_file(runner_file(dir));
            }
            meta = ensure_runner(dir, idle_ms)?;
            rpc_once(&meta, request, timeout)
        }
    }
}

fn emit_log_update(
    path: &Path,
    offset: &mut u64,
    pending: &mut String,
    on_progress: &mut dyn FnMut(&str),
) {
    let Ok(mut file) = fs::File::open(path) else {
        return;
    };
    if file.seek(SeekFrom::Start(*offset)).is_err() {
        return;
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
        return;
    }
    *offset += bytes.len() as u64;
    pending.push_str(&String::from_utf8_lossy(&bytes));
    while let Some(position) = pending.find('\n') {
        let line: String = pending.drain(..=position).collect();
        let line = line.trim_end_matches(['\r', '\n']);
        if !line.is_empty() {
            on_progress(line);
        }
    }
}

fn follow_job(
    dir: &Path,
    session: &str,
    arguments: &Value,
    should_cancel: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(&str),
) -> Value {
    let Some(job_id) = arguments
        .get("job_id")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    else {
        return json!({ "ok": false, "error": "job_id is required" });
    };
    let wait_ms = arguments
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(30000);
    let deadline = if wait_ms == 0 {
        None
    } else {
        Some(Instant::now() + Duration::from_millis(wait_ms))
    };
    let status_request = json!({
        "operation": "status",
        "job_id": job_id,
        "session": session,
    });
    let initial = match call_runner(dir, &status_request) {
        Ok(response) => response,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    if initial.get("ok").and_then(Value::as_bool) != Some(true) {
        return initial;
    }
    let finished = |response: &Value| response["job"]["state"].as_str() != Some("running");
    let lines = arguments.get("lines").and_then(Value::as_u64).unwrap_or(80);
    let logs_request = json!({
        "operation": "logs",
        "job_id": job_id,
        "session": session,
        "lines": lines,
    });
    if finished(&initial) {
        return call_runner(dir, &logs_request).unwrap_or(initial);
    }
    let log_path = initial["job"]["log_path"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut offset = 0u64;
    let mut pending = String::new();
    loop {
        if !log_path.is_empty() {
            emit_log_update(Path::new(&log_path), &mut offset, &mut pending, on_progress);
        }
        if should_cancel() {
            return json!({ "ok": false, "error": CANCELLED });
        }
        let status = match call_runner(dir, &status_request) {
            Ok(response) => response,
            Err(error) => return json!({ "ok": false, "error": error }),
        };
        if status.get("ok").and_then(Value::as_bool) != Some(true) {
            return status;
        }
        if finished(&status) {
            if !log_path.is_empty() {
                emit_log_update(Path::new(&log_path), &mut offset, &mut pending, on_progress);
            }
            return call_runner(dir, &logs_request).unwrap_or(status);
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            if !log_path.is_empty() {
                emit_log_update(Path::new(&log_path), &mut offset, &mut pending, on_progress);
            }
            let mut response = call_runner(dir, &logs_request).unwrap_or(status);
            if let Some(object) = response.as_object_mut() {
                object.insert(String::from("follow_timed_out"), Value::Bool(true));
            }
            return response;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn wait_for_job(
    dir: &Path,
    session: &str,
    arguments: &Value,
    should_cancel: &dyn Fn() -> bool,
) -> Value {
    let Some(job_id) = arguments
        .get("job_id")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    else {
        return json!({ "ok": false, "error": "job_id is required" });
    };
    let wait_ms = arguments
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(30000);
    let deadline = if wait_ms == 0 {
        None
    } else {
        Some(Instant::now() + Duration::from_millis(wait_ms))
    };
    loop {
        if should_cancel() {
            return json!({ "ok": false, "error": CANCELLED });
        }
        let request = json!({
            "operation": "status",
            "job_id": job_id,
            "session": session,
        });
        let response = match call_runner(dir, &request) {
            Ok(response) => response,
            Err(error) => return json!({ "ok": false, "error": error }),
        };
        if response.get("ok").and_then(Value::as_bool) != Some(true)
            || response["job"]["state"].as_str() != Some("running")
        {
            return response;
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            let mut response = response;
            if let Some(object) = response.as_object_mut() {
                object.insert(String::from("wait_timed_out"), Value::Bool(true));
            }
            return response;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Tool handler for the built-in `job` tool. `home` locates the jobs dir.
pub fn handle_tool(home: &Path, session: &str, arguments: &Value) -> Value {
    handle_tool_cancellable(home, session, arguments, &|| false)
}

pub fn handle_tool_cancellable(
    home: &Path,
    session: &str,
    arguments: &Value,
    should_cancel: &dyn Fn() -> bool,
) -> Value {
    handle_tool_with_progress(home, session, arguments, should_cancel, &mut |_| {})
}

pub fn handle_tool_with_progress(
    home: &Path,
    session: &str,
    arguments: &Value,
    should_cancel: &dyn Fn() -> bool,
    on_progress: &mut dyn FnMut(&str),
) -> Value {
    let operation = arguments
        .get("operation")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    if !matches!(
        operation.as_str(),
        "start" | "status" | "list" | "logs" | "cancel" | "wait" | "follow"
    ) {
        return json!({ "ok": false, "error": "operation must be one of start, status, list, logs, cancel, wait, follow" });
    }
    let dir = home.join("jobs");
    if operation == "wait" {
        return wait_for_job(&dir, session, arguments, should_cancel);
    }
    if operation == "follow" {
        return follow_job(&dir, session, arguments, should_cancel, on_progress);
    }
    if should_cancel() {
        return json!({ "ok": false, "error": CANCELLED });
    }
    let mut request = arguments.clone();
    if let Some(object) = request.as_object_mut() {
        object.insert(String::from("operation"), Value::String(operation));
        object.insert(String::from("session"), Value::String(session.to_owned()));
    }
    match call_runner(&dir, &request) {
        Ok(response) => response,
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

pub fn job_tool_definition() -> Value {
    json!({
        "type": "function",
        "function": {
            "name": "job",
            "description": "后台任务 长任务 异步任务 job background long-running task / Start and manage background shell jobs that keep running after the agent exits. Operations: start (command required; returns job_id and log_path), status (job_id), wait (job_id; blocks until done or timeout_ms, default 30000, 0 waits until done), follow (job_id; blocks and streams new log lines as progress while running, optional timeout_ms default 30000, 0 waits until done, returns final log tail), list (current session jobs; all=true for all sessions), logs (job_id, optional lines tail), cancel (job_id). Optional start params: cwd, timeout_ms (0 or omitted means no timeout), label, shell, env.",
            "parameters": {
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["start", "status", "wait", "follow", "list", "logs", "cancel"] },
                    "command": { "type": "string" },
                    "cwd": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 0, "description": "For start: run timeout (0/omitted = unlimited). For wait: wait limit in ms (default 30000, 0 = wait until done)." },
                    "label": { "type": "string" },
                    "shell": { "type": "string" },
                    "env": { "type": "object" },
                    "job_id": { "type": "string" },
                    "lines": { "type": "integer", "minimum": 1 },
                    "limit": { "type": "integer", "minimum": 1 },
                    "all": { "type": "boolean" }
                },
                "required": ["operation"]
            }
        }
    })
}

// ---------------------------------------------------------------- runner side

struct State {
    dir: PathBuf,
    token: String,
    idle_ms: u64,
    last_activity: u64,
    jobs: HashMap<String, JobRecord>,
    shutdown: bool,
}

type Shared = Arc<Mutex<State>>;

fn lock(state: &Shared) -> std::sync::MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn load_jobs(state: &Shared) {
    let dir = lock(state).dir.clone();
    let _ = fs::create_dir_all(records_dir(&dir));
    let _ = fs::create_dir_all(logs_dir(&dir));
    restrict_dir(&dir);
    restrict_dir(&records_dir(&dir));
    restrict_dir(&logs_dir(&dir));
    let Ok(entries) = fs::read_dir(records_dir(&dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(mut record) = read_json::<JobRecord>(&path) else {
            continue;
        };
        if record.state == "running" {
            if let Some(pid) = record.pid
                && pid_alive(pid)
            {
                record.adopted = Some(true);
                record.note = Some(String::from(
                    "runner restarted; adopted the still-running process",
                ));
                record.updated_at = now_ms();
                let _ = save_job(&dir, &record);
                let id = record.id.clone();
                let shared = state.clone();
                thread::spawn(move || {
                    loop {
                        thread::sleep(Duration::from_secs(1));
                        let alive = pid_alive(pid);
                        let mut guard = lock(&shared);
                        let Some(current) = guard.jobs.get(&id).cloned() else {
                            return;
                        };
                        if current.state != "running" {
                            return;
                        }
                        if alive {
                            continue;
                        }
                        let cancelled = current.cancel_requested == Some(true);
                        let mut next = current;
                        next.state = if cancelled {
                            String::from("cancelled")
                        } else {
                            String::from("succeeded")
                        };
                        next.pid = None;
                        next.updated_at = now_ms();
                        next.finished_at = Some(now_ms());
                        if !cancelled {
                            next.exit_code = None;
                            next.note = Some(String::from(
                                "runner restarted; process ended and exit status is unknown",
                            ));
                        }
                        let _ = save_job(&guard.dir, &next);
                        guard.jobs.insert(id.clone(), next);
                        guard.last_activity = now_ms();
                        return;
                    }
                });
            } else {
                record.state = String::from("failed");
                record.updated_at = now_ms();
                record.finished_at = Some(now_ms());
                record.error = String::from("process was gone when the job runner restarted");
                let _ = save_job(&dir, &record);
            }
        }
        lock(state).jobs.insert(record.id.clone(), record);
    }
}

fn finish_job(
    shared: &Shared,
    id: &str,
    next_state: &str,
    exit_code: Option<i32>,
    error: String,
    timed_out: bool,
) {
    let mut guard = lock(shared);
    let Some(record) = guard.jobs.get(id).cloned() else {
        return;
    };
    if record.state != "running" {
        return;
    }
    let cancelled = record.cancel_requested == Some(true) && !timed_out;
    let mut next = record;
    next.state = if cancelled {
        String::from("cancelled")
    } else {
        next_state.to_owned()
    };
    next.exit_code = exit_code;
    next.error = if cancelled { String::new() } else { error };
    next.updated_at = now_ms();
    next.finished_at = Some(now_ms());
    next.pid = None;
    if timed_out {
        next.timed_out = Some(true);
    }
    let _ = save_job(&guard.dir, &next);
    guard.jobs.insert(id.to_owned(), next);
    guard.last_activity = now_ms();
}

fn wait_child(shared: Shared, id: String, mut child: Child, timeout_ms: u64) {
    let started = Instant::now();
    let pid = child.id();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let exit_code = status.code();
                let (cancel, timed_out) = {
                    let guard = lock(&shared);
                    let record = guard.jobs.get(&id);
                    (
                        record.and_then(|item| item.cancel_requested) == Some(true),
                        record.and_then(|item| item.timed_out) == Some(true),
                    )
                };
                if cancel && !timed_out {
                    finish_job(&shared, &id, "cancelled", exit_code, String::new(), false);
                } else if timed_out {
                    finish_job(
                        &shared,
                        &id,
                        "failed",
                        exit_code,
                        format!("timed out after {timeout_ms} ms"),
                        true,
                    );
                } else if exit_code == Some(0) {
                    finish_job(&shared, &id, "succeeded", exit_code, String::new(), false);
                } else {
                    finish_job(
                        &shared,
                        &id,
                        "failed",
                        exit_code,
                        format!("exit code {}", exit_code.unwrap_or(-1)),
                        false,
                    );
                }
                return;
            }
            Ok(None) => {}
            Err(error) => {
                finish_job(
                    &shared,
                    &id,
                    "failed",
                    None,
                    format!("wait failed: {error}"),
                    false,
                );
                return;
            }
        }
        let (cancel, timed_out) = {
            let guard = lock(&shared);
            guard
                .jobs
                .get(&id)
                .map(|record| {
                    (
                        record.cancel_requested == Some(true),
                        record.timed_out == Some(true),
                    )
                })
                .unwrap_or((true, false))
        };
        if cancel {
            kill_pid_tree(pid);
        }
        if timeout_ms > 0 && !timed_out && started.elapsed() >= Duration::from_millis(timeout_ms) {
            {
                let mut guard = lock(&shared);
                let dir = guard.dir.clone();
                if let Some(record) = guard.jobs.get_mut(&id) {
                    record.timed_out = Some(true);
                    record.updated_at = now_ms();
                    let _ = save_job(&dir, record);
                }
            }
            kill_pid_tree(pid);
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn error_response(message: impl Into<String>) -> Value {
    json!({ "ok": false, "error": message.into() })
}

fn value_u64(value: Option<&Value>) -> Result<Option<u64>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => {
            if let Some(value) = number.as_u64() {
                Ok(Some(value))
            } else if let Some(value) = number.as_f64() {
                if value.is_finite() && value >= 0.0 {
                    Ok(Some(value.trunc() as u64))
                } else {
                    Err(String::from("expected a non-negative number"))
                }
            } else {
                Err(String::from("expected a non-negative number"))
            }
        }
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) => text
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| String::from("expected a non-negative number")),
        Some(_) => Err(String::from("expected a non-negative number")),
    }
}

fn start_job(shared: &Shared, request: &Value) -> Value {
    let command = request
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if command.trim().is_empty() {
        return error_response("command must be a non-empty string");
    }
    let dir = lock(shared).dir.clone();
    let cwd = request
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            std::env::current_dir()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|_| String::from("."))
        });
    match fs::metadata(&cwd) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return error_response(format!("cwd is not a directory: {cwd}")),
        Err(_) => return error_response(format!("cwd not found: {cwd}")),
    }
    let timeout_ms = match value_u64(request.get("timeout_ms")) {
        Ok(value) => value.unwrap_or(0),
        Err(error) => return error_response(format!("timeout_ms {error}")),
    };
    let session = request
        .get("session")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("default")
        .to_owned();
    let label = request
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let shell = request
        .get("shell")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut extra_env: Vec<(String, String)> = Vec::new();
    if let Some(env) = request.get("env").and_then(Value::as_object) {
        for (key, value) in env {
            match value {
                Value::Null => {}
                Value::String(text) => extra_env.push((key.clone(), text.clone())),
                other => extra_env.push((key.clone(), other.to_string())),
            }
        }
    }
    let id = new_id();
    let log = logs_dir(&dir).join(format!("{id}.log"));
    if let Err(error) = fs::create_dir_all(logs_dir(&dir)) {
        return error_response(format!("create logs dir: {error}"));
    }
    let mut log_options = OpenOptions::new();
    log_options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        log_options.mode(0o600);
    }
    let log_file = match log_options.open(&log) {
        Ok(file) => file,
        Err(error) => return error_response(format!("open log: {error}")),
    };
    restrict_file(&log);
    let error_log = match log_file.try_clone() {
        Ok(file) => file,
        Err(error) => return error_response(format!("clone log handle: {error}")),
    };
    let (file, args) = shell_invocation(&command, &shell);
    let mut builder = Command::new(&file);
    builder
        .args(&args)
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(error_log));
    for (key, value) in &extra_env {
        builder.env(key, value);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        builder.process_group(0);
    }
    let child = match builder.spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_file(&log);
            return error_response(format!("start job: spawn `{file}`: {error}"));
        }
    };
    let pid = child.id();
    let now = now_ms();
    let record = JobRecord {
        id: id.clone(),
        state: String::from("running"),
        session,
        label,
        command,
        cwd,
        timeout_ms,
        pid: Some(pid),
        created_at: now,
        started_at: now,
        updated_at: now,
        finished_at: None,
        exit_code: None,
        error: String::new(),
        log_path: log.to_string_lossy().into_owned(),
        cancel_requested: None,
        timed_out: None,
        adopted: None,
        note: None,
    };
    {
        let mut guard = lock(shared);
        let save_dir = guard.dir.clone();
        guard.jobs.insert(id.clone(), record.clone());
        guard.last_activity = now;
        if let Err(error) = save_job(&save_dir, &record) {
            guard.jobs.remove(&id);
            drop(guard);
            kill_pid_tree(pid);
            return error_response(format!("save job: {error}"));
        }
    }
    let shared_clone = shared.clone();
    let wait_id = id.clone();
    thread::spawn(move || wait_child(shared_clone, wait_id, child, timeout_ms));
    json!({ "ok": true, "job": record })
}

fn request_status(shared: &Shared, request: &Value) -> Value {
    let Some(job_id) = request
        .get("job_id")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    else {
        return error_response("job_id is required");
    };
    let guard = lock(shared);
    match guard.jobs.get(job_id) {
        Some(record) => json!({ "ok": true, "job": record }),
        None => error_response(format!("job not found: {job_id}")),
    }
}

fn request_list(shared: &Shared, request: &Value) -> Value {
    let limit = match value_u64(request.get("limit")) {
        Ok(value) => value.map(|value| value as usize),
        Err(error) => return error_response(format!("limit {error}")),
    };
    let all = request.get("all").and_then(Value::as_bool).unwrap_or(false);
    let session = request
        .get("session")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let guard = lock(shared);
    let mut jobs: Vec<&JobRecord> = guard
        .jobs
        .values()
        .filter(|record| {
            all || session.is_empty()
                || record.session == session
                || (record.session.is_empty() && session == "default")
        })
        .collect();
    jobs.sort_by_key(|job| std::cmp::Reverse(job.updated_at));
    if let Some(limit) = limit {
        jobs.truncate(limit);
    }
    json!({ "ok": true, "jobs": jobs })
}

fn request_logs(shared: &Shared, request: &Value) -> Value {
    let Some(job_id) = request
        .get("job_id")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    else {
        return error_response("job_id is required");
    };
    let lines = match value_u64(request.get("lines")) {
        Ok(value) => value.filter(|value| *value > 0).unwrap_or(80) as usize,
        Err(error) => return error_response(format!("lines {error}")),
    };
    let guard = lock(shared);
    let Some(record) = guard.jobs.get(job_id) else {
        return error_response(format!("job not found: {job_id}"));
    };
    let log = tail_lines(Path::new(&record.log_path), lines);
    json!({ "ok": true, "job": record, "log": log })
}

fn request_cancel(shared: &Shared, request: &Value) -> Value {
    let Some(job_id) = request
        .get("job_id")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    else {
        return error_response("job_id is required");
    };
    let pid = {
        let mut guard = lock(shared);
        let dir = guard.dir.clone();
        let Some(record) = guard.jobs.get_mut(job_id) else {
            return error_response(format!("job not found: {job_id}"));
        };
        if record.state != "running" {
            return json!({ "ok": true, "job": record.clone() });
        }
        record.cancel_requested = Some(true);
        record.updated_at = now_ms();
        let pid = record.pid;
        let _ = save_job(&dir, record);
        pid
    };
    if let Some(pid) = pid {
        kill_pid_tree(pid);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snapshot = {
            let guard = lock(shared);
            guard.jobs.get(job_id).cloned()
        };
        if let Some(record) = snapshot {
            if record.state != "running" || Instant::now() >= deadline {
                return json!({ "ok": true, "job": record });
            }
        } else {
            return error_response(format!("job not found: {job_id}"));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn dispatch(shared: &Shared, request: &Value) -> Value {
    let token = request
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or_default();
    {
        let mut guard = lock(shared);
        if token != guard.token {
            return error_response("unauthorized");
        }
        guard.last_activity = now_ms();
        if request.get("operation").and_then(Value::as_str) == Some("shutdown") {
            guard.shutdown = true;
            return json!({ "ok": true });
        }
    }
    match request
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "ping" => json!({ "ok": true, "pid": std::process::id() }),
        "start" => start_job(shared, request),
        "status" => request_status(shared, request),
        "list" => request_list(shared, request),
        "logs" => request_logs(shared, request),
        "cancel" => request_cancel(shared, request),
        other => error_response(format!("unknown job operation: {other}")),
    }
}

fn handle_connection(shared: &Shared, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let response = match serde_json::from_str::<Value>(line.trim()) {
        Ok(request) => dispatch(shared, &request),
        Err(error) => error_response(format!("invalid request JSON: {error}")),
    };
    let text = format!("{response}\n");
    let _ = stream.write_all(text.as_bytes());
    let _ = stream.flush();
}

fn parse_runner_args(args: &[String]) -> Result<(PathBuf, u64), String> {
    let mut dir: Option<PathBuf> = None;
    let mut idle_ms = IDLE_DEFAULT_MS;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--data-dir" => {
                index += 1;
                dir = args.get(index).map(PathBuf::from);
            }
            "--idle-ms" => {
                index += 1;
                if let Some(value) = args.get(index).and_then(|text| text.parse::<u64>().ok()) {
                    idle_ms = value;
                }
            }
            _ => {}
        }
        index += 1;
    }
    Ok((
        dir.ok_or_else(|| String::from("--data-dir is required"))?,
        idle_ms,
    ))
}

pub fn serve(args: &[String]) -> ! {
    let (dir, idle_ms) = match parse_runner_args(args) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("mote job runner: {error}");
            std::process::exit(2);
        }
    };
    let _ = fs::create_dir_all(&dir);
    let shared: Shared = Arc::new(Mutex::new(State {
        dir: dir.clone(),
        token: random_token(),
        idle_ms,
        last_activity: now_ms(),
        jobs: HashMap::new(),
        shutdown: false,
    }));
    load_jobs(&shared);
    let listener = match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("mote job runner: listen failed: {error}");
            std::process::exit(1);
        }
    };
    let _ = listener.set_nonblocking(true);
    let port = listener.local_addr().map(|addr| addr.port()).unwrap_or(0);
    let meta = RunnerMeta {
        pid: std::process::id(),
        port,
        token: lock(&shared).token.clone(),
        version: 1,
    };
    if let Err(error) = write_json_atomic(&runner_file(&dir), &meta) {
        eprintln!("mote job runner: write runner.json: {error}");
        std::process::exit(1);
    }
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                handle_connection(&shared, stream);
                lock(&shared).last_activity = now_ms();
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => {}
        }
        let should_exit = {
            let guard = lock(&shared);
            let running = guard.jobs.values().any(|job| job.state == "running");
            guard.shutdown
                || (guard.idle_ms > 0
                    && !running
                    && now_ms().saturating_sub(guard.last_activity) >= guard.idle_ms)
        };
        if should_exit {
            let current = read_json::<RunnerMeta>(&runner_file(&dir));
            if current
                .map(|meta| meta.pid == std::process::id())
                .unwrap_or(false)
            {
                let _ = fs::remove_file(runner_file(&dir));
            }
            std::process::exit(0);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_start_policy_defaults_and_overrides() {
        let defaults = RunnerStartPolicy::default();
        assert_eq!(
            defaults,
            RunnerStartPolicy {
                retries: RUNNER_START_RETRIES_DEFAULT,
                backoff_ms: RUNNER_START_BACKOFF_MS_DEFAULT,
            }
        );
        assert_eq!(
            RunnerStartPolicy::from_values(Some(String::from("0")), Some(String::from("0"))),
            RunnerStartPolicy {
                retries: 0,
                backoff_ms: 0,
            }
        );
        assert_eq!(
            RunnerStartPolicy::from_values(
                Some(String::from(" not-a-number ")),
                Some(String::from("-1"))
            ),
            defaults
        );
    }

    #[test]
    fn runner_start_backoff_is_exponential_and_capped() {
        let policy = RunnerStartPolicy {
            retries: 10,
            backoff_ms: 100,
        };
        assert_eq!(policy.backoff(0), Duration::from_millis(100));
        assert_eq!(policy.backoff(1), Duration::from_millis(200));
        assert_eq!(policy.backoff(2), Duration::from_millis(400));
        assert_eq!(
            policy.backoff(20),
            Duration::from_millis(RUNNER_START_BACKOFF_MS_MAX)
        );
        let no_delay = RunnerStartPolicy {
            retries: 1,
            backoff_ms: 0,
        };
        assert_eq!(no_delay.backoff(0), Duration::ZERO);
    }

    #[test]
    fn runner_start_retries_transient_wmi_failure() {
        let policy = RunnerStartPolicy {
            retries: 3,
            backoff_ms: 0,
        };
        let mut attempts = 0u32;
        let result = retry_runner_start(&policy, || {
            attempts += 1;
            if attempts < 3 {
                Err(String::from(
                    "start job runner: Win32_Process.Create returned 8",
                ))
            } else {
                Ok(())
            }
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(attempts, 3);
    }

    #[test]
    fn runner_start_stops_at_retry_limit() {
        let policy = RunnerStartPolicy {
            retries: 2,
            backoff_ms: 0,
        };
        let mut attempts = 0u32;
        let error = retry_runner_start(&policy, || {
            attempts += 1;
            Err(String::from(
                "start job runner: Win32_Process.Create returned 8",
            ))
        })
        .expect_err("retry limit should fail");
        assert!(error.contains("Win32_Process.Create returned 8"), "{error}");
        assert_eq!(attempts, 3);
    }

    #[test]
    fn runner_start_does_not_retry_non_transient_errors() {
        let policy = RunnerStartPolicy {
            retries: 5,
            backoff_ms: 0,
        };
        let mut attempts = 0u32;
        let error = retry_runner_start(&policy, || {
            attempts += 1;
            Err(String::from("start job runner: access denied"))
        })
        .expect_err("permanent error should fail");
        assert!(error.contains("access denied"), "{error}");
        assert_eq!(attempts, 1);
    }
}
