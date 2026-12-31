use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mote::job;
use serde_json::{Value, json};

fn temp_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("mote-job-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn call(home: &Path, session: &str, args: Value) -> Value {
    let exe = env!("CARGO_BIN_EXE_mote");
    let output = Command::new(exe)
        .arg("job")
        .arg(args.to_string())
        .env("MOTE_HOME", home)
        .env("MOTE_SESSION", session)
        .env("MOTE_JOBS_IDLE_MS", "60000")
        .stdin(Stdio::null())
        .output()
        .expect("run mote job");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON reply: {error}: {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn stop_runner(home: &Path) {
    let meta = fs::read_to_string(home.join("jobs").join("runner.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    if let Some(meta) = &meta {
        let port = meta.get("port").and_then(Value::as_u64).unwrap_or(0);
        let token = meta
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if port > 0
            && let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port as u16))
        {
            use std::io::{BufRead, BufReader, Write};
            let request = json!({ "operation": "shutdown", "token": token });
            let _ = writeln!(stream, "{request}");
            let _ = stream.flush();
            let mut line = String::new();
            let _ = BufReader::new(stream).read_line(&mut line);
        }
    }
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(100));
        if fs::remove_dir_all(home).is_ok() {
            return;
        }
    }
    let _ = fs::remove_dir_all(home);
}

fn wait_for(home: &Path, session: &str, job_id: &str, states: &[&str]) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        let status = call(
            home,
            session,
            json!({ "operation": "status", "job_id": job_id }),
        );
        assert_eq!(status["ok"], true, "{status}");
        let state = status["job"]["state"].as_str().unwrap_or_default();
        if states.contains(&state) {
            return status["job"].clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "job did not reach {states:?}: {status}"
        );
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn background_jobs_start_log_time_out_cancel_and_scope_sessions() {
    let home = temp_dir();
    let records = home.join("jobs").join("jobs");
    fs::create_dir_all(&records).unwrap();
    fs::write(records.join("broken.json"), "{ not valid json").unwrap();
    let hello = if cfg!(windows) {
        "Write-Output hello; Start-Sleep -Milliseconds 250"
    } else {
        "echo hello; sleep 0.25"
    };
    let sleep = if cfg!(windows) {
        "Start-Sleep -Seconds 20"
    } else {
        "sleep 20"
    };

    let started = call(
        &home,
        "s1",
        json!({ "operation": "start", "command": hello, "label": "hello" }),
    );
    assert_eq!(started["ok"], true, "{started}");
    assert_eq!(started["job"]["session"], "s1");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(home.join("jobs").join("runner.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(home.join("jobs"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
    }
    let hello_id = started["job"]["id"].as_str().expect("job id").to_owned();
    let waited = call(
        &home,
        "s1",
        json!({ "operation": "wait", "job_id": hello_id, "timeout_ms": 10000 }),
    );
    assert_eq!(waited["ok"], true, "{waited}");
    assert_eq!(waited["job"]["state"], "succeeded", "{waited}");
    let finished = wait_for(&home, "s1", &hello_id, &["succeeded", "failed"]);
    assert_eq!(finished["state"], "succeeded", "{finished}");
    assert_eq!(finished["exit_code"], 0);
    let logs = call(
        &home,
        "s1",
        json!({ "operation": "logs", "job_id": hello_id, "lines": 10 }),
    );
    assert_eq!(logs["ok"], true);
    assert!(logs["log"].as_str().unwrap_or_default().contains("hello"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let log_path = logs["job"]["log_path"].as_str().expect("log path");
        let mode = fs::metadata(log_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let timed = call(
        &home,
        "s1",
        json!({ "operation": "start", "command": sleep, "timeout_ms": 250 }),
    );
    assert_eq!(timed["ok"], true, "{timed}");
    let timed_id = timed["job"]["id"].as_str().expect("job id").to_owned();
    let failed = wait_for(&home, "s1", &timed_id, &["failed"]);
    assert!(
        failed["error"]
            .as_str()
            .unwrap_or_default()
            .contains("timed out after 250 ms"),
        "{failed}"
    );

    let other = call(
        &home,
        "s2",
        json!({ "operation": "start", "command": sleep, "label": "other" }),
    );
    assert_eq!(other["ok"], true, "{other}");
    let other_id = other["job"]["id"].as_str().expect("job id").to_owned();
    let still_running = call(
        &home,
        "s2",
        json!({ "operation": "wait", "job_id": other_id, "timeout_ms": 150 }),
    );
    assert_eq!(still_running["ok"], true, "{still_running}");
    assert_eq!(still_running["job"]["state"], "running", "{still_running}");
    assert_eq!(still_running["wait_timed_out"], true, "{still_running}");

    let s1_list = call(&home, "s1", json!({ "operation": "list" }));
    let s1_jobs = s1_list["jobs"].as_array().expect("jobs");
    assert!(s1_jobs.iter().all(|job| job["session"] == "s1"));
    assert!(s1_jobs.iter().all(|job| job["label"] != "other"));
    let all = call(&home, "s1", json!({ "operation": "list", "all": true }));
    assert_eq!(all["jobs"].as_array().expect("jobs").len(), 3);
    let s2_list = call(&home, "s2", json!({ "operation": "list" }));
    assert_eq!(s2_list["jobs"].as_array().expect("jobs").len(), 1);

    let cancelled = call(
        &home,
        "s2",
        json!({ "operation": "cancel", "job_id": other_id }),
    );
    assert_eq!(cancelled["ok"], true, "{cancelled}");
    assert_eq!(cancelled["job"]["state"], "cancelled");

    let invalid = call(&home, "s1", json!({ "operation": "nope" }));
    assert_eq!(invalid["ok"], false);
    let missing = call(
        &home,
        "s1",
        json!({ "operation": "start", "command": "echo hi", "cwd": home.join("missing") }),
    );
    assert_eq!(missing["ok"], false);

    let missing_id = call(&home, "s1", json!({ "operation": "status" }));
    assert_eq!(missing_id["ok"], false);
    assert!(
        missing_id["error"]
            .as_str()
            .unwrap_or_default()
            .contains("job_id is required"),
        "{missing_id}"
    );
    let unknown_id = call(
        &home,
        "s1",
        json!({ "operation": "status", "job_id": "missing-job" }),
    );
    assert_eq!(unknown_id["ok"], false);
    assert!(
        unknown_id["error"]
            .as_str()
            .unwrap_or_default()
            .contains("job not found"),
        "{unknown_id}"
    );

    let meta: Value =
        serde_json::from_str(&fs::read_to_string(home.join("jobs").join("runner.json")).unwrap())
            .unwrap();
    let port = meta["port"].as_u64().unwrap() as u16;
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    {
        use std::io::{BufRead, BufReader, Write};
        writeln!(stream, "{}", json!({ "operation": "list" })).unwrap();
        stream.flush().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        let unauthorized: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(unauthorized["ok"], false, "{unauthorized}");
        assert_eq!(unauthorized["error"], "unauthorized");
    }

    stop_runner(&home);
}

#[test]
fn follow_streams_job_log_lines_as_progress() {
    let home = temp_dir();
    let command = if cfg!(windows) {
        "Write-Output first; Start-Sleep -Milliseconds 600; Write-Output second"
    } else {
        "echo first; sleep 0.6; echo second"
    };
    let started = call(
        &home,
        "s1",
        json!({ "operation": "start", "command": command }),
    );
    assert_eq!(started["ok"], true, "{started}");
    let job_id = started["job"]["id"].as_str().expect("job id").to_owned();
    let mut progress = Vec::new();
    let result = job::handle_tool_with_progress(
        &home,
        "s1",
        &json!({ "operation": "follow", "job_id": job_id, "timeout_ms": 10000 }),
        &|| false,
        &mut |line| progress.push(line.to_owned()),
    );
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["job"]["state"], "succeeded", "{result}");
    assert!(
        result["log"]
            .as_str()
            .unwrap_or_default()
            .contains("second"),
        "{result}"
    );
    assert!(
        progress.iter().any(|line| line.contains("first")),
        "{progress:?}"
    );
    assert!(
        progress.iter().any(|line| line.contains("second")),
        "{progress:?}"
    );
    stop_runner(&home);
}

#[test]
fn idle_runner_exits_and_removes_metadata() {
    let home = temp_dir();
    let data = home.join("jobs");
    fs::create_dir_all(&data).unwrap();
    let exe = env!("CARGO_BIN_EXE_mote");
    let mut child = Command::new(exe)
        .args(["job-serve", "--data-dir"])
        .arg(&data)
        .args(["--idle-ms", "250"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn job-serve");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let status = loop {
        match child.try_wait().expect("wait job-serve") {
            Some(status) => break status,
            None => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "job-serve did not exit while idle"
                );
                thread::sleep(Duration::from_millis(50));
            }
        }
    };
    assert!(status.success(), "{status:?}");
    assert!(!data.join("runner.json").exists());
    let _ = fs::remove_dir_all(&home);
}
