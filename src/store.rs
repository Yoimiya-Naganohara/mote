use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredMessage {
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default)]
    pub at: u64,
}

impl StoredMessage {
    pub fn user(text: &str) -> Self {
        Self {
            role: String::from("user"),
            content: Some(text.to_owned()),
            tool_call_id: None,
            name: None,
            tool_calls: None,
            at: now_ms(),
        }
    }

    pub fn assistant(content: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: String::from("assistant"),
            content,
            tool_call_id: None,
            name: None,
            tool_calls: if tool_calls.is_empty() {
                None
            } else {
                Some(tool_calls)
            },
            at: now_ms(),
        }
    }

    pub fn tool(call_id: &str, name: &str, content: String) -> Self {
        Self {
            role: String::from("tool"),
            content: Some(content),
            tool_call_id: Some(call_id.to_owned()),
            name: Some(name.to_owned()),
            tool_calls: None,
            at: now_ms(),
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub struct SessionStore {
    dir: PathBuf,
}

impl SessionStore {
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("sessions"),
        }
    }

    pub fn validate_id(id: &str) -> Result<(), String> {
        if id.is_empty()
            || !id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            return Err(String::from(
                "session id must contain only letters, digits, '-', '_' or '.'",
            ));
        }
        Ok(())
    }

    pub fn path(&self, session: &str) -> Result<PathBuf, String> {
        Self::validate_id(session)?;
        Ok(self.dir.join(format!("{session}.jsonl")))
    }

    pub fn load(&self, session: &str) -> Result<Vec<StoredMessage>, String> {
        let path = self.path(session)?;
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        let mut messages = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let message = serde_json::from_str::<StoredMessage>(line)
                .map_err(|error| format!("parse {} line {}: {error}", path.display(), index + 1))?;
            messages.push(message);
        }
        Ok(messages)
    }

    pub fn append(&self, session: &str, message: &StoredMessage) -> Result<(), String> {
        let path = self.path(session)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| format!("open {}: {error}", path.display()))?;
        let line =
            serde_json::to_string(message).map_err(|error| format!("encode message: {error}"))?;
        writeln!(file, "{line}").map_err(|error| format!("write {}: {error}", path.display()))
    }

    pub fn list(&self) -> Result<Vec<String>, String> {
        if !self.dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.dir)
            .map_err(|error| format!("read {}: {error}", self.dir.display()))?
        {
            let entry = entry.map_err(|error| format!("read entry: {error}"))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if let Some(id) = name.strip_suffix(".jsonl") {
                ids.push(id.to_owned());
            }
        }
        ids.sort();
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_messages_and_lists_sessions() {
        let home = std::env::temp_dir().join(format!("tiny-agent-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let store = SessionStore::new(&home);
        store.append("s1", &StoredMessage::user("hi")).unwrap();
        store
            .append(
                "s1",
                &StoredMessage::assistant(Some(String::from("hello")), Vec::new()),
            )
            .unwrap();
        let messages = store.load("s1").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content.as_deref(), Some("hi"));
        assert_eq!(messages[1].content.as_deref(), Some("hello"));
        assert_eq!(store.list().unwrap(), vec![String::from("s1")]);
        assert!(store.path("../escape").is_err());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn serializes_tool_messages_for_the_provider() {
        let message = StoredMessage::tool("call_1", "echo", String::from("ok"));
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["role"], "tool");
        assert_eq!(value["tool_call_id"], "call_1");
        assert_eq!(value["content"], "ok");
    }
}
