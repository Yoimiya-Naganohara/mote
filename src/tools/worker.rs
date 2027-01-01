use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{child_env, run_process_cancellable, run_process_with_progress};
use crate::cancel::CANCELLED;
use crate::manifest::ToolManifest;

enum WorkerCallError {
    /// The worker returned a normal `{"error": ...}` response.
    Tool(String),
    /// The worker process or protocol failed; the call may be retried once.
    Transport(String),
    /// The caller cancelled the turn while waiting for the worker.
    Cancelled,
}

impl WorkerCallError {
    fn message(self) -> String {
        match self {
            Self::Tool(message) | Self::Transport(message) => message,
            Self::Cancelled => CANCELLED.to_owned(),
        }
    }
}

struct Worker {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<Option<String>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        super::kill_tree(&mut self.child);
    }
}

impl Worker {
    fn spawn(manifest: &ToolManifest) -> Result<Self, String> {
        let mut builder = Command::new(&manifest.command);
        builder
            .args(&manifest.args)
            .env_clear()
            .envs(child_env(manifest))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(cwd) = &manifest.cwd {
            builder.current_dir(cwd);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            builder.process_group(0);
        }
        let mut child = builder
            .spawn()
            .map_err(|error| format!("spawn `{}`: {error}", manifest.command))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| String::from("worker has no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| String::from("worker has no stdout"))?;
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(line) => {
                        if tx.send(Some(line)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(None);
        });
        Ok(Self {
            child,
            stdin,
            lines,
        })
    }

    fn call(
        &mut self,
        arguments: &Value,
        timeout_ms: u64,
        on_progress: &mut dyn FnMut(&str),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<String, WorkerCallError> {
        let request = json!({ "arguments": arguments });
        writeln!(self.stdin, "{request}")
            .map_err(|error| WorkerCallError::Transport(format!("write worker: {error}")))?;
        self.stdin
            .flush()
            .map_err(|error| WorkerCallError::Transport(format!("flush worker: {error}")))?;
        let deadline = (timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(timeout_ms));
        loop {
            if should_cancel() {
                return Err(WorkerCallError::Cancelled);
            }
            let wait = match deadline {
                Some(deadline) => deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50)),
                None => Duration::from_millis(50),
            };
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(WorkerCallError::Transport(format!(
                    "worker timed out after {timeout_ms} ms"
                )));
            }
            let line = match self.lines.recv_timeout(wait) {
                Ok(Some(line)) => line,
                Ok(None) => {
                    return Err(WorkerCallError::Transport(String::from(
                        "worker closed stdout",
                    )));
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(WorkerCallError::Transport(String::from(
                        "worker closed stdout",
                    )));
                }
            };
            let value: Value = serde_json::from_str(line.trim()).map_err(|error| {
                WorkerCallError::Transport(format!("worker returned invalid JSON: {error}"))
            })?;
            if let Some(error) = value.get("error").and_then(Value::as_str) {
                return Err(WorkerCallError::Tool(error.to_owned()));
            }
            if let Some(result) = value.get("result") {
                return Ok(match result {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
            }
            if let Some(progress) = value.get("progress") {
                let text = match progress {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                on_progress(&text);
                continue;
            }
            return Err(WorkerCallError::Transport(String::from(
                "worker response needs result, error or progress",
            )));
        }
    }
}

struct WorkerSlot {
    identity: String,
    fingerprint: String,
    worker: Arc<Mutex<Worker>>,
    last_used: Instant,
}

const WORKER_LIMIT: usize = 64;
const WORKER_INSTANCES: usize = 1;
const WORKER_IDLE_DEFAULT_MS: u64 = 5 * 60 * 1000;
const WORKER_REAP_MAX_INTERVAL: Duration = Duration::from_secs(30);

fn worker_limit() -> usize {
    crate::config::env_value("WORKER_LIMIT")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(WORKER_LIMIT)
}

/// Maximum concurrent workers per manifest: default 1 (serialized reuse);
/// `0` allows a worker per concurrent call (still bounded by `WORKER_LIMIT`).
fn worker_instances() -> usize {
    crate::config::env_value("WORKER_INSTANCES")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(WORKER_INSTANCES)
}

fn idle_victim(map: &HashMap<String, WorkerSlot>, keep: &str) -> Option<String> {
    map.iter()
        .filter(|(key, slot)| key.as_str() != keep && Arc::strong_count(&slot.worker) == 1)
        .min_by_key(|(_, slot)| slot.last_used)
        .map(|(key, _)| key.clone())
}

fn worker_idle_ttl() -> Option<Duration> {
    let ms = crate::config::env_value("WORKER_IDLE_MS")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(WORKER_IDLE_DEFAULT_MS);
    (ms > 0).then(|| Duration::from_millis(ms))
}

fn expired_idle_workers(
    map: &HashMap<String, WorkerSlot>,
    now: Instant,
    ttl: Duration,
    keep: Option<&str>,
) -> Vec<String> {
    map.iter()
        .filter(|(key, slot)| {
            keep != Some(key.as_str())
                && Arc::strong_count(&slot.worker) == 1
                && now.saturating_duration_since(slot.last_used) >= ttl
        })
        .map(|(key, _)| key.clone())
        .collect()
}

fn ensure_worker_reaper() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let _ = thread::spawn(|| {
            loop {
                let interval = worker_idle_ttl()
                    .map(|ttl| {
                        (ttl / 2).clamp(Duration::from_millis(100), WORKER_REAP_MAX_INTERVAL)
                    })
                    .unwrap_or(WORKER_REAP_MAX_INTERVAL);
                thread::sleep(interval);
                let Some(ttl) = worker_idle_ttl() else {
                    continue;
                };
                let expired = {
                    let mut map = worker_map()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let keys = expired_idle_workers(&map, Instant::now(), ttl, None);
                    keys.into_iter()
                        .filter_map(|key| map.remove(&key))
                        .collect::<Vec<_>>()
                };
                drop(expired);
            }
        });
    });
}

fn file_stamp(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(meta) => {
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos())
                .unwrap_or_default();
            format!("{}:{}:{modified}", path.display(), meta.len())
        }
        Err(_) => format!("{}:-", path.display()),
    }
}

fn worker_identity(manifest: &ToolManifest) -> String {
    if manifest.path.as_os_str().is_empty() {
        format!("{}|{}|{:?}", manifest.name, manifest.command, manifest.cwd)
    } else {
        manifest.path.to_string_lossy().into_owned()
    }
}

fn worker_fingerprint(manifest: &ToolManifest) -> String {
    let mut env: Vec<(&String, &String)> = manifest.env.iter().collect();
    env.sort();
    let mut parts = vec![
        manifest.command.clone(),
        format!("{:?}", manifest.args),
        format!("{:?}", manifest.cwd),
        format!("{:?}", manifest.inherit_env),
        format!("{env:?}"),
        file_stamp(&manifest.path),
    ];
    if Path::new(&manifest.command).is_file() {
        parts.push(file_stamp(Path::new(&manifest.command)));
    }
    for arg in &manifest.args {
        let path = Path::new(arg);
        let resolved = if path.is_absolute() {
            path.to_path_buf()
        } else if let Some(cwd) = &manifest.cwd {
            Path::new(cwd).join(path)
        } else {
            path.to_path_buf()
        };
        if resolved.is_file() {
            parts.push(file_stamp(&resolved));
        }
    }
    parts.join("|")
}

fn worker_map() -> &'static Mutex<HashMap<String, WorkerSlot>> {
    static WORKERS: OnceLock<Mutex<HashMap<String, WorkerSlot>>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn acquire_worker(manifest: &ToolManifest) -> Result<(String, Arc<Mutex<Worker>>), String> {
    ensure_worker_reaper();
    let identity = worker_identity(manifest);
    let fingerprint = worker_fingerprint(manifest);
    let mut stale = Vec::new();
    let mut evicted = Vec::new();
    let instances = worker_instances();
    let (slot_key, worker) = {
        let mut map = worker_map()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        if let Some(ttl) = worker_idle_ttl() {
            for key in expired_idle_workers(&map, now, ttl, None) {
                if let Some(slot) = map.remove(&key) {
                    evicted.push(slot);
                }
            }
        }
        // Drop any stale pool members for this manifest whose fingerprint changed.
        let mismatched: Vec<String> = map
            .iter()
            .filter(|(_, slot)| slot.identity == identity && slot.fingerprint != fingerprint)
            .map(|(key, _)| key.clone())
            .collect();
        for key in mismatched {
            if let Some(slot) = map.remove(&key) {
                stale.push(slot);
            }
        }
        let candidates: Vec<String> = map
            .iter()
            .filter(|(_, slot)| slot.identity == identity && slot.fingerprint == fingerprint)
            .map(|(key, _)| key.clone())
            .collect();
        // Prefer an idle worker (one whose mutex is free).
        if let Some(key) = candidates.iter().find(|key| {
            map.get(*key)
                .is_some_and(|slot| slot.worker.try_lock().is_ok())
        }) {
            let slot = map.get_mut(key).expect("chosen worker slot");
            slot.last_used = now;
            return Ok((key.clone(), slot.worker.clone()));
        }
        let can_spawn = instances == 0 || candidates.len() < instances;
        if can_spawn {
            let limit = worker_limit();
            if limit > 0 {
                while map.len() >= limit {
                    let Some(victim) = idle_victim(&map, "") else {
                        break;
                    };
                    if let Some(slot) = map.remove(&victim) {
                        evicted.push(slot);
                    }
                }
            }
            let key = next_worker_key(&identity);
            let worker = Arc::new(Mutex::new(Worker::spawn(manifest)?));
            map.insert(
                key.clone(),
                WorkerSlot {
                    identity,
                    fingerprint,
                    worker: worker.clone(),
                    last_used: now,
                },
            );
            (key, worker)
        } else {
            // Pool is full and every worker is busy: queue behind the least
            // recently used one (calls on the same worker serialize).
            let key = candidates
                .iter()
                .min_by_key(|key| map.get(*key).map(|slot| slot.last_used))
                .cloned()
                .expect("worker candidate");
            let slot = map.get_mut(&key).expect("busy worker slot");
            slot.last_used = now;
            (key, slot.worker.clone())
        }
    };
    drop(stale);
    drop(evicted);
    Ok((slot_key, worker))
}

fn next_worker_key(identity: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!("{identity}#{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

fn evict_worker(identity: &str, worker: &Arc<Mutex<Worker>>) {
    let mut map = worker_map()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let key = map
        .iter()
        .find(|(_, slot)| slot.identity == identity && Arc::ptr_eq(&slot.worker, worker))
        .map(|(key, _)| key.clone());
    if let Some(key) = key {
        map.remove(&key);
    }
}

fn run_persistent_tool(
    manifest: &ToolManifest,
    arguments: &Value,
    timeout_ms: u64,
    on_progress: &mut dyn FnMut(&str),
    should_cancel: &dyn Fn() -> bool,
) -> Result<String, String> {
    let mut last_error = String::new();
    for attempt in 0..2 {
        if should_cancel() {
            return Err(CANCELLED.to_owned());
        }
        let (identity, worker) = acquire_worker(manifest)?;
        let mut emitted = false;
        let result = {
            let mut guard = worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.call(
                arguments,
                timeout_ms,
                &mut |text| {
                    emitted = true;
                    on_progress(text);
                },
                should_cancel,
            )
        };
        match result {
            Ok(text) => return Ok(text),
            Err(WorkerCallError::Cancelled) => {
                evict_worker(&identity, &worker);
                return Err(CANCELLED.to_owned());
            }
            Err(error @ WorkerCallError::Tool(_)) => return Err(error.message()),
            Err(error @ WorkerCallError::Transport(_))
                if attempt == 0 && !emitted && !should_cancel() =>
            {
                evict_worker(&identity, &worker);
                last_error = error.message();
            }
            Err(error @ WorkerCallError::Transport(_)) => {
                if should_cancel() {
                    evict_worker(&identity, &worker);
                    return Err(CANCELLED.to_owned());
                }
                return Err(error.message());
            }
        }
    }
    Err(last_error)
}

pub fn run_tool_cancellable(
    manifest: &ToolManifest,
    arguments: &serde_json::Value,
    timeout_ms: u64,
    on_progress: &mut dyn FnMut(&str),
    should_cancel: &dyn Fn() -> bool,
) -> Result<String, String> {
    if manifest.persistent {
        return run_persistent_tool(manifest, arguments, timeout_ms, on_progress, should_cancel)
            .map_err(|error| format_tool_error(manifest, error));
    }
    let output = if manifest.progress_stderr {
        run_process_with_progress(
            &manifest.command,
            &manifest.args,
            child_env(manifest),
            manifest.cwd.as_deref(),
            &format!("{arguments}\n"),
            timeout_ms,
            should_cancel,
            on_progress,
        )
    } else {
        run_process_cancellable(
            &manifest.command,
            &manifest.args,
            child_env(manifest),
            manifest.cwd.as_deref(),
            &format!("{arguments}\n"),
            timeout_ms,
            should_cancel,
        )
    }
    .map_err(|error| format_tool_error(manifest, error))?;
    if !output.status.success() {
        let text = if output.stderr.trim().is_empty() {
            output.stdout.trim()
        } else {
            output.stderr.trim()
        };
        return Err(format!(
            "tool `{}` exited with {}: {text}",
            manifest.name,
            output.status.code().unwrap_or(-1)
        ));
    }
    Ok(output.stdout.trim_end().to_owned())
}

fn format_tool_error(manifest: &ToolManifest, error: String) -> String {
    if error == CANCELLED {
        error
    } else {
        format!("tool `{}`: {error}", manifest.name)
    }
}

pub fn run_tool_with_progress(
    manifest: &ToolManifest,
    arguments: &serde_json::Value,
    timeout_ms: u64,
    on_progress: &mut dyn FnMut(&str),
) -> Result<String, String> {
    run_tool_cancellable(manifest, arguments, timeout_ms, on_progress, &|| false)
}

pub fn run_tool(
    manifest: &ToolManifest,
    arguments: &serde_json::Value,
    timeout_ms: u64,
) -> Result<String, String> {
    run_tool_cancellable(manifest, arguments, timeout_ms, &mut |_| {}, &|| false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    fn idle_worker() -> Arc<Mutex<Worker>> {
        let manifest = ToolManifest {
            name: String::from("evict"),
            description: String::new(),
            parameters: json!({ "type": "object" }),
            command: String::from("node"),
            args: vec![String::from("-e"), String::from("process.stdin.resume();")],
            env: HashMap::new(),
            inherit_env: Vec::new(),
            cwd: None,
            dangerous: false,
            persistent: true,
            progress_stderr: false,
            path: PathBuf::from("evict.tool.json"),
        };
        Arc::new(Mutex::new(Worker::spawn(&manifest).expect("spawn worker")))
    }

    #[test]
    fn evicts_oldest_idle_worker_but_keeps_busy_and_selected_workers() {
        if !Command::new("node")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
        {
            return;
        }
        let now = Instant::now();
        let mut map = HashMap::new();
        for (key, age) in [("old", 30), ("busy", 20), ("mid", 10), ("recent", 0)] {
            map.insert(
                key.to_owned(),
                WorkerSlot {
                    identity: key.to_owned(),
                    fingerprint: String::from("same"),
                    worker: idle_worker(),
                    last_used: now - Duration::from_secs(age),
                },
            );
        }
        let held = map.get("busy").unwrap().worker.clone();
        assert_eq!(idle_victim(&map, "recent").as_deref(), Some("old"));
        assert_eq!(idle_victim(&map, "old").as_deref(), Some("mid"));
        assert_eq!(
            expired_idle_workers(&map, now, Duration::from_secs(15), None),
            vec![String::from("old")]
        );
        assert!(expired_idle_workers(&map, now, Duration::from_secs(15), Some("old")).is_empty());
        drop(held);
        assert_eq!(idle_victim(&map, "old").as_deref(), Some("busy"));
        let mut expired = expired_idle_workers(&map, now, Duration::from_secs(15), None);
        expired.sort();
        assert_eq!(expired, vec![String::from("busy"), String::from("old")]);
    }
}
