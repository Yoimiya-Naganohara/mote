//! Process-backed tools: environment filtering, one-shot and persistent workers.

mod env;
mod process;
mod worker;

pub(crate) use env::child_env;
pub use env::child_env_for;
pub(crate) use process::kill_tree;
pub use process::{ProcessOutput, run_process};
pub use worker::{run_tool, run_tool_with_progress};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::ToolManifest;
    use serde_json::json;
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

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
    fn process_returns_after_child_exit_even_if_descendant_holds_pipes() {
        if !std::process::Command::new("node")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
        {
            return;
        }
        let script = "const {spawn}=require('node:child_process');\
            spawn(process.execPath,['-e','setTimeout(()=>{},3000)'],{stdio:'inherit',detached:true}).unref();\
            console.log('parent-done');process.exit(0);";
        let started = Instant::now();
        let output = run_process(
            "node",
            &[String::from("-e"), String::from(script)],
            Vec::new(),
            None,
            "",
            5000,
        )
        .expect("run process");
        let elapsed = started.elapsed();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stdout.contains("parent-done"), "{}", output.stdout);
        assert!(
            elapsed < Duration::from_millis(2500),
            "waited too long for descendant-held pipe: {elapsed:?}"
        );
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
