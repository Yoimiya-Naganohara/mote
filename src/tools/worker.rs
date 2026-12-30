use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::{Value, json};

use super::{child_env, run_process};
use crate::manifest::ToolManifest;

enum WorkerCallError {
    /// The worker returned a normal `{"error": ...}` response.
    Tool(String),
    /// The worker process or protocol failed; the call may be retried once.
    Transport(String),
}

impl WorkerCallError {
    fn message(self) -> String {
        match self {
            Self::Tool(message) | Self::Transport(message) => message,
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

    fn call(&mut self, arguments: &Value, timeout_ms: u64) -> Result<String, WorkerCallError> {
        let request = json!({ "arguments": arguments });
        writeln!(self.stdin, "{request}")
            .map_err(|error| WorkerCallError::Transport(format!("write worker: {error}")))?;
        self.stdin
            .flush()
            .map_err(|error| WorkerCallError::Transport(format!("flush worker: {error}")))?;
        let deadline = (timeout_ms > 0).then(|| Instant::now() + Duration::from_millis(timeout_ms));
        let line = match deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(WorkerCallError::Transport(format!(
                        "worker timed out after {timeout_ms} ms"
                    )));
                }
                match self.lines.recv_timeout(remaining) {
                    Ok(Some(line)) => line,
                    Ok(None) => {
                        return Err(WorkerCallError::Transport(String::from(
                            "worker closed stdout",
                        )));
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        return Err(WorkerCallError::Transport(format!(
                            "worker timed out after {timeout_ms} ms"
                        )));
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(WorkerCallError::Transport(String::from(
                            "worker closed stdout",
                        )));
                    }
                }
            }
            None => match self.lines.recv() {
                Ok(Some(line)) => line,
                Ok(None) | Err(_) => {
                    return Err(WorkerCallError::Transport(String::from(
                        "worker closed stdout",
                    )));
                }
            },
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
        Err(WorkerCallError::Transport(String::from(
            "worker response needs result or error",
        )))
    }
}

struct WorkerSlot {
    fingerprint: String,
    worker: Arc<Mutex<Worker>>,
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
    let identity = worker_identity(manifest);
    let fingerprint = worker_fingerprint(manifest);
    let mut stale = None;
    let worker = {
        let mut map = worker_map()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = map.get(&identity)
            && slot.fingerprint == fingerprint
        {
            return Ok((identity, slot.worker.clone()));
        }
        let worker = Arc::new(Mutex::new(Worker::spawn(manifest)?));
        if let Some(old) = map.insert(
            identity.clone(),
            WorkerSlot {
                fingerprint,
                worker: worker.clone(),
            },
        ) {
            stale = Some(old.worker);
        }
        worker
    };
    drop(stale);
    Ok((identity, worker))
}

fn evict_worker(identity: &str, worker: &Arc<Mutex<Worker>>) {
    let mut map = worker_map()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if map
        .get(identity)
        .is_some_and(|slot| Arc::ptr_eq(&slot.worker, worker))
    {
        map.remove(identity);
    }
}

fn run_persistent_tool(
    manifest: &ToolManifest,
    arguments: &Value,
    timeout_ms: u64,
) -> Result<String, String> {
    let mut last_error = String::new();
    for attempt in 0..2 {
        let (identity, worker) = acquire_worker(manifest)?;
        let result = {
            let mut guard = worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.call(arguments, timeout_ms)
        };
        match result {
            Ok(text) => return Ok(text),
            Err(error @ WorkerCallError::Tool(_)) => return Err(error.message()),
            Err(error @ WorkerCallError::Transport(_)) if attempt == 0 => {
                evict_worker(&identity, &worker);
                last_error = error.message();
            }
            Err(error @ WorkerCallError::Transport(_)) => return Err(error.message()),
        }
    }
    Err(last_error)
}

pub fn run_tool(
    manifest: &ToolManifest,
    arguments: &serde_json::Value,
    timeout_ms: u64,
) -> Result<String, String> {
    if manifest.persistent {
        return run_persistent_tool(manifest, arguments, timeout_ms)
            .map_err(|error| format!("tool `{}`: {error}", manifest.name));
    }
    let output = run_process(
        &manifest.command,
        &manifest.args,
        child_env(manifest),
        manifest.cwd.as_deref(),
        &format!("{arguments}\n"),
        timeout_ms,
    )
    .map_err(|error| format!("tool `{}`: {error}", manifest.name))?;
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
