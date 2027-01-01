use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::content::ContentBlock;

const SESSION_CACHE_LIMIT: usize = 128;
const SESSION_CACHE_LIMIT_ENV: &str = "SESSION_CACHE_LIMIT";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub updated_at: u64,
    pub message_count: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SessionMeta {
    #[serde(default)]
    title: Option<String>,
}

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
    /// Media content blocks (image/audio/file, plus optional text blocks). Text-only
    /// messages leave this empty for backward-compatible JSONL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content_parts: Vec<ContentBlock>,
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
            content_parts: Vec::new(),
            tool_call_id: None,
            name: None,
            tool_calls: None,
            at: now_ms(),
        }
    }

    pub fn user_with_parts(text: &str, content_parts: Vec<ContentBlock>) -> Self {
        let mut message = Self::user(text);
        message.content_parts = content_parts;
        message
    }

    pub fn assistant(content: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: String::from("assistant"),
            content,
            content_parts: Vec::new(),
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
        Self::tool_with_parts(call_id, name, content, Vec::new())
    }

    pub fn tool_with_parts(
        call_id: &str,
        name: &str,
        content: String,
        content_parts: Vec<ContentBlock>,
    ) -> Self {
        Self {
            role: String::from("tool"),
            content: Some(content),
            content_parts,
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

struct CachedSession {
    len: u64,
    modified: Option<SystemTime>,
    messages: Vec<StoredMessage>,
}

pub struct SessionStore {
    dir: PathBuf,
    cache_limit: usize,
    cache: Mutex<HashMap<String, CachedSession>>,
}

impl SessionStore {
    pub fn new(home: &Path) -> Self {
        let cache_limit = crate::config::env_value(SESSION_CACHE_LIMIT_ENV)
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(SESSION_CACHE_LIMIT);
        Self::with_cache_limit(home, cache_limit)
    }

    pub fn with_cache_limit(home: &Path, cache_limit: usize) -> Self {
        Self {
            dir: home.join("sessions"),
            cache_limit,
            cache: Mutex::new(HashMap::new()),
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

    fn meta_path(&self, session: &str) -> Result<PathBuf, String> {
        Self::validate_id(session)?;
        Ok(self.dir.join(format!("{session}.meta.json")))
    }

    pub fn load(&self, session: &str) -> Result<Vec<StoredMessage>, String> {
        let path = self.path(session)?;
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !path.is_file() {
            cache.remove(session);
            return Ok(Vec::new());
        }
        let metadata =
            fs::metadata(&path).map_err(|error| format!("stat {}: {error}", path.display()))?;
        let len = metadata.len();
        let modified = metadata.modified().ok();
        if let Some(entry) = cache.get(session)
            && entry.len == len
            && entry.modified == modified
        {
            return Ok(entry.messages.clone());
        }
        drop(cache);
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
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.cache_limit > 0 {
            while cache.len() >= self.cache_limit && !cache.contains_key(session) {
                if let Some(victim) = cache.keys().next().cloned() {
                    cache.remove(&victim);
                } else {
                    break;
                }
            }
            cache.insert(
                session.to_owned(),
                CachedSession {
                    len,
                    modified,
                    messages: messages.clone(),
                },
            );
        }
        Ok(messages)
    }

    pub fn append(&self, session: &str, message: &StoredMessage) -> Result<(), String> {
        let path = self.path(session)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        let before = fs::metadata(&path)
            .ok()
            .map(|meta| (meta.len(), meta.modified().ok()));
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| format!("open {}: {error}", path.display()))?;
        let line =
            serde_json::to_string(message).map_err(|error| format!("encode message: {error}"))?;
        let written = line.len() as u64 + 1;
        writeln!(file, "{line}").map_err(|error| format!("write {}: {error}", path.display()))?;
        drop(file);
        let after = fs::metadata(&path)
            .map(|meta| (meta.len(), meta.modified().ok()))
            .ok();
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = cache.get_mut(session) {
            let unchanged = before
                .as_ref()
                .is_some_and(|(len, modified)| entry.len == *len && entry.modified == *modified);
            match (unchanged, before, after) {
                (true, Some((before_len, _)), Some((len, modified)))
                    if len == before_len + written =>
                {
                    entry.messages.push(message.clone());
                    entry.len = len;
                    entry.modified = modified;
                }
                _ => {
                    cache.remove(session);
                }
            }
        }
        Ok(())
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

    pub fn title(&self, session: &str) -> Result<Option<String>, String> {
        let path = self.meta_path(session)?;
        if !path.is_file() {
            return Ok(None);
        }
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("read {}: {error}", path.display()))?;
        let meta: SessionMeta = serde_json::from_str(&text)
            .map_err(|error| format!("parse {}: {error}", path.display()))?;
        Ok(meta
            .title
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty()))
    }

    pub fn set_title(&self, session: &str, title: &str) -> Result<(), String> {
        let path = self.path(session)?;
        if !path.is_file() {
            return Err(format!("session `{session}` not found"));
        }
        let title = title.trim();
        if title.is_empty() {
            return Err(String::from("title must not be empty"));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        let meta_path = self.meta_path(session)?;
        let meta = SessionMeta {
            title: Some(title.to_owned()),
        };
        let text = serde_json::to_string(&meta)
            .map_err(|error| format!("encode session meta: {error}"))?;
        fs::write(&meta_path, text)
            .map_err(|error| format!("write {}: {error}", meta_path.display()))
    }

    pub fn rename_id(&self, session: &str, new_session: &str) -> Result<(), String> {
        let old_path = self.path(session)?;
        let new_path = self.path(new_session)?;
        if !old_path.is_file() {
            return Err(format!("session `{session}` not found"));
        }
        if new_path.is_file() {
            return Err(format!("session `{new_session}` already exists"));
        }
        fs::rename(&old_path, &new_path)
            .map_err(|error| format!("rename {}: {error}", old_path.display()))?;
        let old_meta = self.meta_path(session)?;
        let new_meta = self.meta_path(new_session)?;
        if old_meta.is_file() {
            fs::rename(&old_meta, &new_meta)
                .map_err(|error| format!("rename {}: {error}", old_meta.display()))?;
        }
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.remove(session);
        cache.remove(new_session);
        Ok(())
    }

    pub fn delete(&self, session: &str) -> Result<bool, String> {
        let path = self.path(session)?;
        let existed = path.is_file();
        if existed {
            fs::remove_file(&path)
                .map_err(|error| format!("delete {}: {error}", path.display()))?;
        }
        let meta = self.meta_path(session)?;
        if meta.is_file() {
            let _ = fs::remove_file(&meta);
        }
        let mut cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.remove(session);
        Ok(existed)
    }

    pub fn summary(&self, session: &str) -> Result<SessionSummary, String> {
        let path = self.path(session)?;
        if !path.is_file() {
            return Err(format!("session `{session}` not found"));
        }
        let messages = self.load(session)?;
        let updated_at = messages
            .iter()
            .map(|message| message.at)
            .max()
            .unwrap_or_else(|| file_updated_ms(&path));
        let title = self
            .title(session)?
            .or_else(|| default_session_title(&messages));
        Ok(SessionSummary {
            id: session.to_owned(),
            title,
            updated_at,
            message_count: messages.len(),
        })
    }

    pub fn list_details(&self) -> Result<Vec<SessionSummary>, String> {
        let mut details = Vec::new();
        for id in self.list()? {
            details.push(self.summary(&id)?);
        }
        details.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(details)
    }
}

fn default_session_title(messages: &[StoredMessage]) -> Option<String> {
    messages
        .iter()
        .find(|message| message.role == "user")
        .and_then(|message| message.content.as_deref())
        .map(|text| {
            let line = text.lines().next().unwrap_or_default().trim();
            if line.chars().count() > 60 {
                let mut title: String = line.chars().take(60).collect();
                title.push('…');
                title
            } else {
                line.to_owned()
            }
        })
        .filter(|title| !title.is_empty())
}

fn file_updated_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_messages_and_lists_sessions() {
        let home = std::env::temp_dir().join(format!("mote-store-{}", std::process::id()));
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
    fn session_cache_sees_appends_from_another_store() {
        let home = std::env::temp_dir().join(format!("mote-store-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let first = SessionStore::new(&home);
        let second = SessionStore::new(&home);
        first.append("s1", &StoredMessage::user("one")).unwrap();
        assert_eq!(first.load("s1").unwrap().len(), 1);
        second
            .append(
                "s1",
                &StoredMessage::assistant(Some(String::from("two")), Vec::new()),
            )
            .unwrap();
        let messages = first.load("s1").unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].content.as_deref(), Some("two"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn session_cache_is_bounded_and_evicted_sessions_still_load() {
        let home =
            std::env::temp_dir().join(format!("mote-store-cache-limit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let store = SessionStore::new(&home);
        for index in 0..(SESSION_CACHE_LIMIT + 5) {
            let id = format!("s{index}");
            store.append(&id, &StoredMessage::user("hi")).unwrap();
            assert_eq!(store.load(&id).unwrap().len(), 1);
        }
        let cached = store
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len();
        assert!(cached <= SESSION_CACHE_LIMIT, "cache_len={cached}");
        let messages = store.load("s0").unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content.as_deref(), Some("hi"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn session_cache_limit_zero_disables_cache_but_loads() {
        let home =
            std::env::temp_dir().join(format!("mote-store-cache-disabled-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let store = SessionStore::with_cache_limit(&home, 0);
        store.append("s1", &StoredMessage::user("hi")).unwrap();
        assert_eq!(store.load("s1").unwrap().len(), 1);
        assert_eq!(store.load("s1").unwrap().len(), 1);
        assert!(
            store
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .is_empty()
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn session_title_rename_delete_and_details_roundtrip() {
        let home = std::env::temp_dir().join(format!("mote-store-manage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let store = SessionStore::new(&home);
        store
            .append("s1", &StoredMessage::user("hello world"))
            .unwrap();
        store
            .append(
                "s1",
                &StoredMessage::assistant(Some(String::from("answer")), Vec::new()),
            )
            .unwrap();
        let details = store.list_details().unwrap();
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].id, "s1");
        assert_eq!(details[0].title.as_deref(), Some("hello world"));
        assert_eq!(details[0].message_count, 2);
        assert!(details[0].updated_at > 0);

        store.set_title("s1", "  Custom title  ").unwrap();
        assert_eq!(store.title("s1").unwrap().as_deref(), Some("Custom title"));
        assert_eq!(
            store.summary("s1").unwrap().title.as_deref(),
            Some("Custom title")
        );
        assert!(store.set_title("s1", "   ").is_err());
        assert!(store.set_title("missing", "x").is_err());

        store.rename_id("s1", "s2").unwrap();
        assert!(store.load("s1").unwrap().is_empty());
        assert_eq!(store.list().unwrap(), vec![String::from("s2")]);
        assert_eq!(store.title("s2").unwrap().as_deref(), Some("Custom title"));
        assert!(store.rename_id("s2", "s2").is_err());
        assert!(store.rename_id("missing", "x").is_err());

        assert!(store.delete("s2").unwrap());
        assert!(!store.delete("s2").unwrap());
        assert!(store.list().unwrap().is_empty());
        assert!(store.title("s2").unwrap().is_none());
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
