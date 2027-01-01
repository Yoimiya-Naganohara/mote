use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub inherit_env: Vec<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderProcessConfig {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub inherit_env: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HookConfig {
    pub event: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_base_url")]
    pub base_url: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default = "default_api_key_env")]
    pub api_key_env: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub system: String,
    #[serde(default = "default_max_tool_rounds")]
    pub max_tool_rounds: usize,
    #[serde(default = "default_tool_timeout_ms")]
    pub tool_timeout_ms: u64,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    #[serde(default)]
    pub hooks: Vec<HookConfig>,
    #[serde(default = "default_max_tool_output_bytes")]
    pub max_tool_output_bytes: usize,
    /// Inline media blocks larger than this are offloaded to artifacts; `0` keeps all inline.
    #[serde(default = "default_max_inline_media_bytes")]
    pub max_inline_media_bytes: usize,
    /// Optional total per-media-block byte limit; `0` disables the limit.
    #[serde(default)]
    pub max_media_bytes: usize,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_request_timeout_ms")]
    pub request_timeout_ms: u64,
    #[serde(default = "default_max_retries")]
    pub max_retries: usize,
    #[serde(default)]
    pub max_context_messages: usize,
    #[serde(default)]
    pub lazy_tools: bool,
    #[serde(default)]
    pub provider_process: Option<ProviderProcessConfig>,
}

fn default_base_url() -> String {
    String::from("https://api.openai.com/v1")
}

fn default_model() -> String {
    String::from("gpt-4o-mini")
}

fn default_api_key_env() -> String {
    String::from("OPENAI_API_KEY")
}

fn default_max_tool_rounds() -> usize {
    16
}

fn default_tool_timeout_ms() -> u64 {
    30_000
}

fn default_max_tool_output_bytes() -> usize {
    64 * 1024
}

fn default_max_inline_media_bytes() -> usize {
    256 * 1024
}

fn default_request_timeout_ms() -> u64 {
    120_000
}

fn default_max_retries() -> usize {
    2
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_url: default_base_url(),
            model: default_model(),
            api_key_env: default_api_key_env(),
            api_key: String::new(),
            system: String::new(),
            max_tool_rounds: default_max_tool_rounds(),
            tool_timeout_ms: default_tool_timeout_ms(),
            extensions: Vec::new(),
            mcp_servers: Vec::new(),
            hooks: Vec::new(),
            max_tool_output_bytes: default_max_tool_output_bytes(),
            max_inline_media_bytes: default_max_inline_media_bytes(),
            max_media_bytes: 0,
            headers: HashMap::new(),
            request_timeout_ms: default_request_timeout_ms(),
            max_retries: default_max_retries(),
            max_context_messages: 0,
            lazy_tools: false,
            provider_process: None,
        }
    }
}

impl Config {
    pub fn config_file(home: &std::path::Path) -> PathBuf {
        home.join("config.json")
    }

    pub fn load() -> Result<(Self, PathBuf), String> {
        let home = home_dir();
        let config = Self::load_from(&home)?;
        Ok((config, home))
    }

    pub fn load_from(home: &std::path::Path) -> Result<Self, String> {
        let path = Self::config_file(home);
        let mut config = if path.is_file() {
            let text = fs::read_to_string(&path)
                .map_err(|error| format!("read {}: {error}", path.display()))?;
            let text = text.trim_start_matches('\u{feff}');
            serde_json::from_str(text)
                .map_err(|error| format!("parse {}: {error}", path.display()))?
        } else {
            Config::default()
        };
        if let Some(value) = env_value("BASE_URL")
            && !value.trim().is_empty()
        {
            config.base_url = value.trim().to_owned();
        }
        if let Some(value) = env_value("MODEL")
            && !value.trim().is_empty()
        {
            config.model = value.trim().to_owned();
        }
        if let Some(value) = env_value("API_KEY_ENV")
            && !value.trim().is_empty()
        {
            config.api_key_env = value.trim().to_owned();
        }
        if let Some(value) = env_value("API_KEY")
            && !value.trim().is_empty()
        {
            config.api_key = value.trim().to_owned();
        }
        if let Some(value) = env_value("SYSTEM") {
            config.system = value;
        }
        if let Some(value) = env_value("HEADERS")
            && !value.trim().is_empty()
            && let Ok(map) = serde_json::from_str::<HashMap<String, String>>(value.trim())
        {
            config.headers.extend(map);
        }
        if let Some(value) = env_value("REQUEST_TIMEOUT_MS")
            && let Ok(ms) = value.trim().parse::<u64>()
        {
            config.request_timeout_ms = ms;
        }
        if let Some(value) = env_value("MAX_RETRIES")
            && let Ok(retries) = value.trim().parse::<usize>()
        {
            config.max_retries = retries;
        }
        if let Some(value) = env_value("MAX_INLINE_MEDIA_BYTES")
            && let Ok(bytes) = value.trim().parse::<usize>()
        {
            config.max_inline_media_bytes = bytes;
        }
        if let Some(value) = env_value("MAX_MEDIA_BYTES")
            && let Ok(bytes) = value.trim().parse::<usize>()
        {
            config.max_media_bytes = bytes;
        }
        if let Some(value) = env_value("MAX_CONTEXT_MESSAGES")
            && let Ok(max) = value.trim().parse::<usize>()
        {
            config.max_context_messages = max;
        }
        if let Some(value) = env_value("LAZY_TOOLS")
            && !value.trim().is_empty()
        {
            config.lazy_tools = matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            );
        }
        if let Some(value) = env_value("EXTENSIONS")
            && !value.trim().is_empty()
        {
            config.extensions = value
                .split(if cfg!(windows) { ';' } else { ':' })
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect();
        }
        if config.extensions.is_empty() {
            let default = home.join("extensions").to_string_lossy().into_owned();
            config.extensions.push(default);
        }
        Ok(config)
    }

    pub fn api_key(&self) -> String {
        if !self.api_key.trim().is_empty() {
            return clean_env_value(&self.api_key);
        }
        std::env::var(&self.api_key_env)
            .map(|value| clean_env_value(&value))
            .unwrap_or_default()
    }

    pub fn extension_paths(&self, home: &std::path::Path) -> Vec<PathBuf> {
        self.extensions
            .iter()
            .map(|dir| {
                let path = PathBuf::from(dir);
                if path.is_absolute() {
                    path
                } else {
                    home.join(path)
                }
            })
            .collect()
    }
}

fn clean_env_value(value: &str) -> String {
    value
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_owned()
}

/// New `MOTE_*` environment variables take precedence; legacy
/// `TINY_AGENT_*` variables remain accepted for existing setups.
pub fn env_value(name: &str) -> Option<String> {
    std::env::var(format!("MOTE_{name}"))
        .ok()
        .or_else(|| std::env::var(format!("TINY_AGENT_{name}")).ok())
}

pub fn home_dir() -> PathBuf {
    if let Some(dir) = env_value("HOME")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir.trim());
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    let current = home.join(".mote");
    let legacy = home.join(".tiny-agent");
    if !current.exists() && legacy.exists() {
        legacy
    } else {
        current
    }
}
