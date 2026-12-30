use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::manifest::ToolManifest;

fn is_secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "AUTH",
    ]
    .iter()
    .any(|part| upper.contains(part))
}

pub fn child_env_for(
    inherit_env: &[String],
    extra: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let allowed: HashSet<String> = inherit_env
        .iter()
        .map(|name| name.trim().to_ascii_uppercase())
        .filter(|name| !name.is_empty())
        .collect();
    let mut env = Vec::new();
    for (key, value) in std::env::vars() {
        let upper = key.to_ascii_uppercase();
        if is_secret_name(&key) && !allowed.contains(&upper) {
            continue;
        }
        env.push((key, value));
    }
    for (key, value) in extra {
        env.push((key.clone(), value.clone()));
    }
    env
}

fn child_env(manifest: &ToolManifest) -> Vec<(String, String)> {
    child_env_for(&manifest.inherit_env, &manifest.env)
}

pub struct ProcessOutput {
    pub status: std::process::ExitStatus,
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
    let out_handle = thread::spawn(move || read_all(stdout));
    let err_handle = thread::spawn(move || read_all(stderr));

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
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
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(ProcessOutput {
        status,
        stdout,
        stderr,
    })
}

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
        kill_tree(&mut self.child);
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

fn read_all<R: Read + Send + 'static>(pipe: Option<R>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn shell_manifest(command: &str, args: &[&str]) -> ToolManifest {
        ToolManifest {
            name: String::from("echo"),
            description: String::new(),
            parameters: json!({ "type": "object" }),
            command: command.to_owned(),
            args: args.iter().map(|item| (*item).to_owned()).collect(),
            env: HashMap::new(),
            inherit_env: Vec::new(),
            cwd: None,
            dangerous: false,
            persistent: false,
            path: PathBuf::new(),
        }
    }

    #[test]
    fn runs_a_simple_process_tool() {
        let manifest = if cfg!(windows) {
            shell_manifest("cmd", &["/C", "echo", "hello"])
        } else {
            shell_manifest("sh", &["-c", "echo hello"])
        };
        let result = run_tool(&manifest, &json!({}), 5000).expect("run tool");
        assert!(result.contains("hello"), "{result}");
    }

    #[test]
    fn timeout_kills_the_process() {
        let (command, args) = if cfg!(windows) {
            (
                String::from("ping"),
                vec![
                    String::from("-n"),
                    String::from("20"),
                    String::from("127.0.0.1"),
                ],
            )
        } else {
            (
                String::from("sh"),
                vec![String::from("-c"), String::from("sleep 20")],
            )
        };
        let started = Instant::now();
        let error = match run_process(&command, &args, Vec::new(), None, "", 150) {
            Ok(_) => panic!("process should time out"),
            Err(error) => error,
        };
        assert!(error.contains("timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn child_env_strips_secret_variables() {
        let manifest = shell_manifest("x", &[]);
        let env = child_env(&manifest);
        let keys: HashSet<String> = env.into_iter().map(|(key, _)| key).collect();
        let secret = format!("TINY_AGENT_TEST_{}", std::process::id());
        // SAFETY: scoped test variable; no other thread reads it.
        unsafe {
            std::env::set_var(format!("{secret}_API_KEY"), "secret");
        }
        let keys2: HashSet<String> = child_env(&manifest)
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        assert!(!keys.contains(&secret));
        assert!(!keys2.contains(&format!("{secret}_API_KEY")));
    }
}
