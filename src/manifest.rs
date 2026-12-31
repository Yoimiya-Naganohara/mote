use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolManifest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_parameters", alias = "inputSchema")]
    pub parameters: Value,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub inherit_env: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub dangerous: bool,
    /// Keep one long-lived process and exchange JSON lines instead of spawning
    /// a process per call. Worker contract: read `{"arguments": ...}` lines on
    /// stdin, write `{"result": "..."}` or `{"error": "..."}` lines on stdout,
    /// exit on stdin EOF.
    #[serde(default)]
    pub persistent: bool,
    /// Stream non-empty stderr lines as tool progress events while a one-shot
    /// process tool is still running.
    #[serde(default)]
    pub progress_stderr: bool,
    #[serde(skip)]
    pub path: PathBuf,
}

fn default_parameters() -> Value {
    json!({ "type": "object", "properties": {} })
}

impl ToolManifest {
    pub fn definition(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": self.name,
                "description": self.description,
                "parameters": self.parameters,
            }
        })
    }
}

pub fn parse_manifest(text: &str, path: &Path) -> Result<ToolManifest, String> {
    let mut manifest: ToolManifest = serde_json::from_str(text)
        .map_err(|error| format!("{}: parse manifest: {error}", path.display()))?;
    manifest.path = path.to_path_buf();
    validate_manifest(&manifest)?;
    Ok(manifest)
}

pub fn validate_manifest(manifest: &ToolManifest) -> Result<(), String> {
    if manifest.name.trim().is_empty() {
        return Err(String::from("tool name must not be empty"));
    }
    if manifest.name != manifest.name.trim() {
        return Err(String::from(
            "tool name must not have surrounding whitespace",
        ));
    }
    if !manifest
        .name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
    {
        return Err(format!(
            "tool name `{}` may contain only letters, digits, '_', '-' or '.'",
            manifest.name
        ));
    }
    if matches!(manifest.name.as_str(), "job" | "tool_find") || manifest.name.starts_with("mcp__") {
        return Err(format!("tool name `{}` is reserved", manifest.name));
    }
    if manifest.command.trim().is_empty() {
        return Err(String::from("tool command must not be empty"));
    }
    let Some(object) = manifest.parameters.as_object() else {
        return Err(String::from("tool parameters must be a JSON object"));
    };
    if let Some(kind) = object.get("type").and_then(Value::as_str)
        && kind != "object"
    {
        return Err(String::from("tool parameters type must be \"object\""));
    }
    Ok(())
}

fn collect_jsons(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(value) => value,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            collect_jsons(&path, depth + 1, out);
        } else if file_type.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".tool.json"))
        {
            out.push(path);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ToolSet {
    pub tools: Vec<ToolManifest>,
    pub manifest_paths: Vec<String>,
}

impl ToolSet {
    pub fn load(dirs: &[PathBuf]) -> Result<Self, String> {
        let mut files = Vec::new();
        for dir in dirs {
            collect_jsons(dir, 0, &mut files);
        }
        files.sort();
        let mut tools = Vec::new();
        let mut names = HashSet::new();
        let mut manifest_paths = Vec::new();
        for path in files {
            let text = fs::read_to_string(&path)
                .map_err(|error| format!("read {}: {error}", path.display()))?;
            let manifest = parse_manifest(&text, &path)?;
            if !names.insert(manifest.name.clone()) {
                return Err(format!(
                    "duplicate tool `{}` at {}",
                    manifest.name,
                    path.display()
                ));
            }
            manifest_paths.push(path.to_string_lossy().into_owned());
            tools.push(manifest);
        }
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self {
            tools,
            manifest_paths,
        })
    }

    pub fn find(&self, name: &str) -> Option<&ToolManifest> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    pub fn definitions(&self) -> Vec<Value> {
        self.tools.iter().map(ToolManifest::definition).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_manifest() {
        let text = r#"{
            "name": "echo",
            "description": "Echo arguments",
            "parameters": { "type": "object", "properties": { "text": { "type": "string" } } },
            "command": "node",
            "args": ["echo.js"]
        }"#;
        let manifest = parse_manifest(text, Path::new("echo.tool.json")).expect("manifest");
        assert_eq!(manifest.name, "echo");
        assert_eq!(manifest.parameters["type"], "object");
    }

    #[test]
    fn rejects_bad_names_and_parameters() {
        let reserved = r#"{ "name": "job", "command": "x" }"#;
        assert!(parse_manifest(reserved, Path::new("a")).is_err());
        let mcp_reserved = r#"{ "name": "mcp__fake__echo", "command": "x" }"#;
        assert!(parse_manifest(mcp_reserved, Path::new("c")).is_err());
        let bad_params = r#"{ "name": "x", "parameters": [], "command": "x" }"#;
        assert!(parse_manifest(bad_params, Path::new("b")).is_err());
    }

    #[test]
    fn loads_manifest_from_extension_directory() {
        let dir = std::env::temp_dir().join(format!("mote-manifest-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("echo.tool.json"),
            r#"{ "name": "echo", "command": "node", "args": ["echo.js"] }"#,
        )
        .unwrap();
        let set = ToolSet::load(std::slice::from_ref(&dir)).expect("load");
        assert_eq!(set.tools.len(), 1);
        assert_eq!(set.tools[0].name, "echo");
        let _ = fs::remove_dir_all(&dir);
    }
}
