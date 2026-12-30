use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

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

    fn call(&mut self, arguments: &Value, timeout_ms: u64) -> Result<String, String> {
        let request = json!({ "arguments": arguments });
        writeln!(self.stdin, "{request}").map_err(|error| format!("write worker: {error}"))?;
        self.stdin
            .flush()
            .map_err(|error| format!("flush worker: {error}"))?;
        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(1));
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("worker timed out after {timeout_ms} ms"));
            }
            let line = match self
                .lines
                .recv_timeout(remaining.min(Duration::from_millis(100)))
            {
                Ok(Some(line)) => line,
                Ok(None) => return Err(String::from("worker closed stdout")),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(String::from("worker closed stdout"));
                }
            };
            let value: Value = serde_json::from_str(line.trim())
                .map_err(|error| format!("worker returned invalid JSON: {error}"))?;
            if let Some(error) = value.get("error").and_then(Value::as_str) {
                return Err(error.to_owned());
            }
            if let Some(result) = value.get("result") {
                return Ok(match result {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                });
            }
            return Err(String::from("worker response needs result or error"));
        }
    }
}

fn worker_key(manifest: &ToolManifest) -> String {
    let mut env: Vec<(&String, &String)> = manifest.env.iter().collect();
    env.sort();
    format!(
        "{:?}|{}|{:?}|{:?}|{:?}|{:?}",
        manifest.path, manifest.command, manifest.args, manifest.cwd, manifest.inherit_env, env
    )
}

fn worker_map() -> &'static Mutex<HashMap<String, Arc<Mutex<Worker>>>> {
    static WORKERS: OnceLock<Mutex<HashMap<String, Arc<Mutex<Worker>>>>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn evict_worker(key: &str, worker: &Arc<Mutex<Worker>>) {
    let mut map = worker_map()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(current) = map.get(key)
        && Arc::ptr_eq(current, worker)
    {
        map.remove(key);
    }
}

fn run_persistent_tool(
    manifest: &ToolManifest,
    arguments: &Value,
    timeout_ms: u64,
) -> Result<String, String> {
    let key = worker_key(manifest);
    let mut last_error = String::new();
    for attempt in 0..2 {
        let worker = {
            let mut map = worker_map()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(worker) = map.get(&key) {
                worker.clone()
            } else {
                let worker = Arc::new(Mutex::new(Worker::spawn(manifest)?));
                map.insert(key.clone(), worker.clone());
                worker
            }
        };
        let result = {
            let mut guard = worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.call(arguments, timeout_ms)
        };
        match result {
            Ok(text) => return Ok(text),
            Err(error) if attempt == 0 => {
                evict_worker(&key, &worker);
                last_error = error;
            }
            Err(error) => return Err(error),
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
