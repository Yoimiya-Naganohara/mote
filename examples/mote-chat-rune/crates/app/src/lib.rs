#![forbid(unsafe_code)]

mod bridge;
mod view;

use base64::Engine as _;
use bridge::{Bridge, HistoryMessage, MediaAttachment, SessionInfo, StreamEvent};
use rune::Color;
use rune::{AppSpec, TextEdit};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub use view::view;

pub const TITLE: &str = "mote chat";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Blue,
    Graphite,
    Green,
    Pink,
}

impl Accent {
    pub(crate) fn color(self, dark: bool) -> Color {
        match (self, dark) {
            (Self::Blue, true) => rune::oklch(0.62, 0.20, 255.0),
            (Self::Blue, false) => rune::oklch(0.56, 0.20, 255.0),
            (Self::Graphite, true) => rune::oklch(0.58, 0.01, 270.0),
            (Self::Graphite, false) => rune::oklch(0.42, 0.01, 270.0),
            (Self::Green, true) => rune::oklch(0.63, 0.15, 150.0),
            (Self::Green, false) => rune::oklch(0.55, 0.15, 150.0),
            (Self::Pink, true) => rune::oklch(0.64, 0.19, 350.0),
            (Self::Pink, false) => rune::oklch(0.57, 0.20, 350.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ApiType {
    #[default]
    OpenAiCompatible,
    OpenAi,
    Anthropic,
}

impl ApiType {
    pub const ALL: [ApiType; 3] = [Self::OpenAiCompatible, Self::OpenAi, Self::Anthropic];

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "OpenAI-compatible",
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
        }
    }

    fn parse(value: Option<&str>) -> Self {
        match value {
            Some("openai") => Self::OpenAi,
            Some("anthropic") => Self::Anthropic,
            _ => Self::OpenAiCompatible,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "openai-compatible",
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    Appearance,
    Chat,
    Api,
    Connection,
    About,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 5] = [
        Self::Appearance,
        Self::Chat,
        Self::Api,
        Self::Connection,
        Self::About,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::Chat => "chat",
            Self::Api => "api",
            Self::Connection => "connection",
            Self::About => "about",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Chat => "Chat",
            Self::Api => "API",
            Self::Connection => "Connection",
            Self::About => "About",
        }
    }

    pub fn title(self) -> &'static str {
        self.label()
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Appearance => "Theme and accent used across the chat interface.",
            Self::Chat => "Composer behavior and how the transcript follows replies.",
            Self::Api => "Model provider endpoint, credentials and default model.",
            Self::Connection => "Local bridge endpoint used by the desktop client.",
            Self::About => "Information about this Rune client.",
        }
    }
}

pub struct SettingsSearchEntry {
    pub page: SettingsPage,
    pub title: &'static str,
    pub detail: &'static str,
    pub keywords: &'static str,
}

pub const SETTINGS_SEARCH: &[SettingsSearchEntry] = &[
    SettingsSearchEntry {
        page: SettingsPage::Appearance,
        title: "Theme",
        detail: "Choose light, dark, or follow the system.",
        keywords: "color scheme dark light system",
    },
    SettingsSearchEntry {
        page: SettingsPage::Appearance,
        title: "Accent color",
        detail: "Used for user bubbles, active rows and controls.",
        keywords: "blue graphite green pink",
    },
    SettingsSearchEntry {
        page: SettingsPage::Chat,
        title: "Enter sends",
        detail: "Plain Enter sends; Shift+Enter adds a line",
        keywords: "keyboard submit newline",
    },
    SettingsSearchEntry {
        page: SettingsPage::Chat,
        title: "Follow latest",
        detail: "Keep the transcript pinned to the newest reply",
        keywords: "scroll bottom transcript",
    },
    SettingsSearchEntry {
        page: SettingsPage::Api,
        title: "API type",
        detail: "Protocol used to talk to the model provider.",
        keywords: "openai anthropic compatible provider protocol",
    },
    SettingsSearchEntry {
        page: SettingsPage::Api,
        title: "Base URL",
        detail: "Endpoint for model API requests.",
        keywords: "endpoint url host openai",
    },
    SettingsSearchEntry {
        page: SettingsPage::Api,
        title: "API key",
        detail: "Secret key used to authenticate model requests.",
        keywords: "token secret password credential",
    },
    SettingsSearchEntry {
        page: SettingsPage::Api,
        title: "Model",
        detail: "Default model used for conversations.",
        keywords: "model name gpt claude",
    },
    SettingsSearchEntry {
        page: SettingsPage::Connection,
        title: "Bridge URL",
        detail: "Local HTTP/SSE bridge in front of mote serve.",
        keywords: "localhost 8787 http sse",
    },
    SettingsSearchEntry {
        page: SettingsPage::About,
        title: "mote chat",
        detail: "Rune desktop and Android client for mote.",
        keywords: "version client about",
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: ThemeMode,
    pub accent: Accent,
    pub enter_sends: bool,
    pub follow: bool,
    pub api_type: ApiType,
    pub api_base_url: String,
    pub api_key: String,
    pub api_model: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            accent: Accent::Blue,
            enter_sends: true,
            follow: true,
            api_type: ApiType::OpenAiCompatible,
            api_base_url: String::new(),
            api_key: String::new(),
            api_model: String::new(),
        }
    }
}

impl Settings {
    pub fn dark(&self, system_dark: bool) -> bool {
        match self.theme {
            ThemeMode::System => system_dark,
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }

    pub fn solid(&self) -> bool {
        self.theme != ThemeMode::System
    }

    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
            return settings;
        };
        settings.theme = match value.get("theme").and_then(serde_json::Value::as_str) {
            Some("light") => ThemeMode::Light,
            Some("dark") => ThemeMode::Dark,
            _ => ThemeMode::System,
        };
        settings.accent = match value.get("accent").and_then(serde_json::Value::as_str) {
            Some("graphite") => Accent::Graphite,
            Some("green") => Accent::Green,
            Some("pink") => Accent::Pink,
            _ => Accent::Blue,
        };
        if let Some(value) = value
            .get("enter_sends")
            .and_then(serde_json::Value::as_bool)
        {
            settings.enter_sends = value;
        }
        if let Some(value) = value.get("follow").and_then(serde_json::Value::as_bool) {
            settings.follow = value;
        }
        if let Some(api) = value.get("api") {
            settings.api_type = ApiType::parse(api.get("type").and_then(serde_json::Value::as_str));
            settings.api_base_url = api
                .get("base_url")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            settings.api_key = api
                .get("api_key")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            settings.api_model = api
                .get("model")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
        }
        settings
    }

    fn to_json(&self) -> String {
        serde_json::json!({
            "theme": match self.theme {
                ThemeMode::System => "system",
                ThemeMode::Light => "light",
                ThemeMode::Dark => "dark",
            },
            "accent": match self.accent {
                Accent::Blue => "blue",
                Accent::Graphite => "graphite",
                Accent::Green => "green",
                Accent::Pink => "pink",
            },
            "enter_sends": self.enter_sends,
            "follow": self.follow,
            "api": {
                "type": self.api_type.as_str(),
                "base_url": self.api_base_url,
                "api_key": self.api_key,
                "model": self.api_model,
            },
        })
        .to_string()
    }

    fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        std::fs::read_to_string(path)
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, self.to_json());
    }
}

fn settings_path() -> Option<PathBuf> {
    let base = std::env::var_os("MOTE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|home| PathBuf::from(home).join(".mote"))
        })?;
    Some(base.join("chat-rune.json"))
}

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub user: bool,
    pub text: String,
    pub media: Vec<MediaAttachment>,
    pub error: bool,
}

const MAX_PENDING_MEDIA: usize = 4;
const MAX_ATTACHMENT_BYTES: u64 = 24 * 1024 * 1024;

type ImagePreview = (rune::Pixels, u32, u32);

thread_local! {
    static IMAGE_PREVIEWS: RefCell<HashMap<u64, Option<ImagePreview>>> =
        RefCell::new(HashMap::new());
}

fn image_cache_key(media: &MediaAttachment) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    media.mime_type.hash(&mut hasher);
    media.base64_data().hash(&mut hasher);
    hasher.finish()
}

/// Decode an image attachment into a bounded preview texture (max 480 px side).
pub(crate) fn image_preview(media: &MediaAttachment) -> Option<ImagePreview> {
    let data = media.base64_data()?;
    let key = image_cache_key(media);
    IMAGE_PREVIEWS.with(|cache| {
        if let Some(found) = cache.borrow().get(&key) {
            return found.clone();
        }
        let decoded = (|| {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(data)
                .ok()?;
            let (width, height, rgba) =
                rune::image::decode_embedded_raster_rgba(&bytes, 480, 480 * 480)?;
            if width == 0 || height == 0 {
                return None;
            }
            Some((rune::Pixels::from_rgba(width, height, rgba), width, height))
        })();
        let mut cache = cache.borrow_mut();
        if cache.len() >= 128 {
            cache.clear();
        }
        cache.insert(key, decoded.clone());
        decoded
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolActivity {
    pub name: String,
    pub detail: String,
    pub done: bool,
}

#[derive(Clone, Default)]
struct SessionView {
    messages: Vec<ChatMessage>,
    running: bool,
    stream_index: Option<usize>,
    activity: Vec<ToolActivity>,
    activity_expanded: bool,
    copied: Option<(usize, f64)>,
    hovered: Option<usize>,
    status: String,
    loaded: bool,
}

pub(crate) trait ChatView {
    fn messages_mut(&mut self) -> &mut Vec<ChatMessage>;
    fn stream_index_mut(&mut self) -> &mut Option<usize>;
    fn activity_mut(&mut self) -> &mut Vec<ToolActivity>;
    fn running_mut(&mut self) -> &mut bool;
    fn status_mut(&mut self) -> &mut String;
}

impl ChatView for State {
    fn messages_mut(&mut self) -> &mut Vec<ChatMessage> {
        &mut self.messages
    }

    fn stream_index_mut(&mut self) -> &mut Option<usize> {
        &mut self.stream_index
    }

    fn activity_mut(&mut self) -> &mut Vec<ToolActivity> {
        &mut self.activity
    }

    fn running_mut(&mut self) -> &mut bool {
        &mut self.running
    }

    fn status_mut(&mut self) -> &mut String {
        &mut self.status
    }
}

impl ChatView for SessionView {
    fn messages_mut(&mut self) -> &mut Vec<ChatMessage> {
        &mut self.messages
    }

    fn stream_index_mut(&mut self) -> &mut Option<usize> {
        &mut self.stream_index
    }

    fn activity_mut(&mut self) -> &mut Vec<ToolActivity> {
        &mut self.activity
    }

    fn running_mut(&mut self) -> &mut bool {
        &mut self.running
    }

    fn status_mut(&mut self) -> &mut String {
        &mut self.status
    }
}

pub(crate) enum UiEvent {
    Sessions {
        result: Result<Vec<SessionInfo>, String>,
        quiet: bool,
    },
    History(String, Result<Vec<HistoryMessage>, String>),
    Stream(String, StreamEvent),
    Cancel(String, Result<(), String>),
    Renamed {
        session: String,
        title: String,
        result: Result<(), String>,
    },
    Deleted {
        session: String,
        result: Result<(), String>,
    },
}

pub struct State {
    pub draft: TextEdit,
    pub messages: Vec<ChatMessage>,
    pub sessions: Vec<SessionInfo>,
    pub session: String,
    pub status: String,
    pub running: bool,
    pub stream_index: Option<usize>,
    pub activity: Vec<ToolActivity>,
    pub activity_expanded: bool,
    pub copied: Option<(usize, f64)>,
    pub hovered: Option<usize>,
    pub hovered_session: Option<String>,
    pub history_search: TextEdit,
    pub show_sidebar: bool,
    pub drafts: HashMap<String, String>,
    pub drafts_media: HashMap<String, Vec<MediaAttachment>>,
    pub pending_media: Vec<MediaAttachment>,
    pub settings: Settings,
    pub settings_open: bool,
    pub settings_nav: SettingsPage,
    pub settings_search: TextEdit,
    pub settings_api_base_url: TextEdit,
    pub settings_api_key: TextEdit,
    pub settings_api_model: TextEdit,
    pub renaming: Option<(String, TextEdit)>,
    pub delete_armed: Option<String>,
    loaded: bool,
    background: HashMap<String, SessionView>,
    pub bridge: Bridge,
    queue: Arc<Mutex<Vec<UiEvent>>>,
    waker: Option<rune::Waker>,
}

impl Default for State {
    fn default() -> Self {
        let mut draft = TextEdit::new("");
        draft.focused = true;
        let settings = Settings::load();
        let settings_api_base_url = TextEdit::new(settings.api_base_url.clone());
        let settings_api_key = TextEdit::new(settings.api_key.clone()).secure();
        let settings_api_model = TextEdit::new(settings.api_model.clone());
        Self {
            draft,
            messages: Vec::new(),
            sessions: Vec::new(),
            session: String::new(),
            status: String::from("Connecting…"),
            running: false,
            stream_index: None,
            activity: Vec::new(),
            activity_expanded: false,
            copied: None,
            hovered: None,
            hovered_session: None,
            history_search: TextEdit::new(""),
            show_sidebar: !cfg!(target_os = "android"),
            drafts: HashMap::new(),
            drafts_media: HashMap::new(),
            pending_media: Vec::new(),
            settings,
            settings_open: false,
            settings_nav: SettingsPage::default(),
            settings_search: TextEdit::new(""),
            settings_api_base_url,
            settings_api_key,
            settings_api_model,
            renaming: None,
            delete_armed: None,
            loaded: false,
            background: HashMap::new(),
            bridge: Bridge::from_env(),
            queue: Arc::new(Mutex::new(Vec::new())),
            waker: None,
        }
    }
}

pub fn desktop_spec() -> AppSpec<State> {
    app_spec((960.0, 640.0))
}

fn app_spec(size: (f32, f32)) -> AppSpec<State> {
    AppSpec::<State> {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new(TITLE, size, State::default, view::view)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

fn setup(state: &mut State, waker: rune::Waker) {
    state.waker = Some(waker);
    refresh_sessions(state, false);
}

fn push_event(queue: &Arc<Mutex<Vec<UiEvent>>>, waker: &Option<rune::Waker>, event: UiEvent) {
    queue
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(event);
    if let Some(waker) = waker {
        waker();
    }
}

pub(crate) fn refresh_sessions(state: &mut State, quiet: bool) {
    let Some(waker) = state.waker.clone() else {
        if !quiet {
            state.status = String::from("Bridge is not connected");
        }
        return;
    };
    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    if !quiet {
        state.status = String::from("Refreshing…");
    }
    std::thread::spawn(move || {
        let result = bridge.sessions();
        push_event(&queue, &Some(waker), UiEvent::Sessions { result, quiet });
    });
}

fn load_history(state: &mut State, session: String) {
    let Some(waker) = state.waker.clone() else {
        return;
    };
    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    std::thread::spawn(move || {
        let result = bridge.history(&session);
        push_event(&queue, &Some(waker), UiEvent::History(session, result));
    });
}

fn clear_active(state: &mut State) {
    state.messages.clear();
    state.pending_media.clear();
    state.running = false;
    state.stream_index = None;
    state.activity.clear();
    state.activity_expanded = false;
    state.copied = None;
    state.hovered = None;
    state.loaded = false;
}

fn stash_active(state: &mut State) {
    if state.session.is_empty() {
        return;
    }
    let view = SessionView {
        messages: std::mem::take(&mut state.messages),
        running: state.running,
        stream_index: state.stream_index.take(),
        activity: std::mem::take(&mut state.activity),
        activity_expanded: state.activity_expanded,
        copied: state.copied.take(),
        hovered: state.hovered.take(),
        status: state.status.clone(),
        loaded: state.loaded,
    };
    state.background.insert(state.session.clone(), view);
}

fn restore_active(state: &mut State, view: SessionView) {
    state.messages = view.messages;
    state.running = view.running;
    state.stream_index = view.stream_index;
    state.activity = view.activity;
    state.activity_expanded = view.activity_expanded;
    state.copied = view.copied;
    state.hovered = view.hovered;
    state.status = view.status;
    state.loaded = view.loaded;
}

impl State {
    pub(crate) fn is_session_running(&self, id: &str) -> bool {
        if id == self.session {
            self.running
        } else {
            self.background.get(id).is_some_and(|view| view.running)
        }
    }
}

fn activate_session(state: &mut State, id: String) {
    state.session = id.clone();
    state.hovered_session = None;
    state.delete_armed = None;
    state.renaming = None;
    let draft = state.drafts.get(&id).cloned().unwrap_or_default();
    state.draft = TextEdit::new(draft);
    state.draft.focused = true;
    state.pending_media = state.drafts_media.remove(&id).unwrap_or_default();
    if let Some(view) = state.background.remove(&id) {
        let should_load = !view.loaded && !view.running && view.messages.is_empty();
        restore_active(state, view);
        if should_load {
            state.status = String::from("Loading…");
            load_history(state, id);
        }
    } else {
        clear_active(state);
        state.status = String::from("Loading…");
        load_history(state, id);
    }
}

fn select_session(state: &mut State, id: &str) {
    if state.settings_open {
        close_settings(state);
    }
    if state.session == id {
        return;
    }
    state.hovered_session = None;
    state.delete_armed = None;
    state.renaming = None;
    if !state.session.is_empty() {
        state
            .drafts
            .insert(state.session.clone(), state.draft.text.clone());
        state.drafts_media.insert(
            state.session.clone(),
            std::mem::take(&mut state.pending_media),
        );
    }
    stash_active(state);
    activate_session(state, id.to_owned());
}

fn new_chat(state: &mut State) {
    if state.settings_open {
        close_settings(state);
    }
    state.hovered_session = None;
    state.delete_armed = None;
    state.renaming = None;
    if !state.session.is_empty() {
        state
            .drafts
            .insert(state.session.clone(), state.draft.text.clone());
        state.drafts_media.insert(
            state.session.clone(),
            std::mem::take(&mut state.pending_media),
        );
    }
    stash_active(state);
    state.session = format!("chat-{}", now_ms());
    state.draft = TextEdit::new("");
    state.draft.focused = true;
    state.pending_media.clear();
    clear_active(state);
    state.loaded = true;
    state.status = String::from("Ready");
}

fn send_message(state: &mut State) {
    if state.running {
        return;
    }
    let text = state.draft.text.trim().to_owned();
    if text.is_empty() && state.pending_media.is_empty() {
        return;
    }
    send_text(state, text);
}

fn send_text(state: &mut State, text: String) {
    let media = std::mem::take(&mut state.pending_media);
    send_text_with_media(state, text, media);
}

fn send_text_with_media(state: &mut State, text: String, media: Vec<MediaAttachment>) {
    let Some(waker) = state.waker.clone() else {
        state.status = String::from("Bridge is not connected");
        state.pending_media = media;
        return;
    };
    let session = if state.session.is_empty() {
        String::from("default")
    } else {
        state.session.clone()
    };
    state.session = session.clone();
    state.background.remove(&session);
    state.drafts.remove(&session);
    state.drafts_media.remove(&session);
    state.delete_armed = None;
    state.renaming = None;
    state.messages.push(ChatMessage {
        user: true,
        text: text.clone(),
        media: media.clone(),
        error: false,
    });
    state.draft = TextEdit::new("");
    state.draft.focused = true;
    state.running = true;
    state.stream_index = None;
    state.activity.clear();
    state.activity_expanded = false;
    state.copied = None;
    state.hovered = None;
    state.loaded = true;
    state.status = String::from("Generating…");

    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    std::thread::spawn(move || {
        let mut terminal = false;
        let event_session = session.clone();
        let result = bridge.send(&session, &text, &media, &mut |event| {
            if matches!(event, StreamEvent::Done { .. } | StreamEvent::Error { .. }) {
                terminal = true;
            }
            push_event(
                &queue,
                &Some(waker.clone()),
                UiEvent::Stream(event_session.clone(), event),
            );
        });
        if let Err(error) = result {
            push_event(
                &queue,
                &Some(waker),
                UiEvent::Stream(
                    session.clone(),
                    StreamEvent::Error {
                        message: error,
                        cancelled: false,
                    },
                ),
            );
        } else if !terminal {
            push_event(
                &queue,
                &Some(waker),
                UiEvent::Stream(
                    session,
                    StreamEvent::Error {
                        message: String::from("stream ended without done/error"),
                        cancelled: false,
                    },
                ),
            );
        }
    });
}

fn dismiss_error(state: &mut State, index: usize) {
    if state.running {
        return;
    }
    if state
        .messages
        .get(index)
        .is_some_and(|message| message.error)
    {
        state.messages.remove(index);
        state.stream_index = None;
        state.hovered = None;
        state.copied = None;
        if state.status.starts_with("Error:") {
            state.status = String::from("Ready");
        }
    }
}

fn retry_last(state: &mut State) {
    if state.running {
        return;
    }
    let Some(index) = state.messages.iter().rposition(|message| message.user) else {
        return;
    };
    let media = state.messages[index].media.clone();
    let text = state.messages[index].text.trim().to_owned();
    if text.is_empty() && media.is_empty() {
        return;
    }
    state.messages.truncate(index);
    state.hovered = None;
    state.copied = None;
    send_text_with_media(state, text, media);
}

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

fn attach_image_bytes(
    state: &mut State,
    mime_type: &str,
    bytes: &[u8],
    name: &str,
) -> Result<(), String> {
    if state.pending_media.len() >= MAX_PENDING_MEDIA {
        return Err(format!("Up to {MAX_PENDING_MEDIA} images per message"));
    }
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err(String::from("Image is too large (max 24 MB)"));
    }
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    let name = if name.trim().is_empty() {
        String::from("image")
    } else {
        name.to_owned()
    };
    state
        .pending_media
        .push(MediaAttachment::image(mime_type, data, name));
    Ok(())
}

fn attach_image_path(state: &mut State, path: &Path) -> Result<(), String> {
    let mime = image_mime_for_path(path)
        .ok_or_else(|| String::from("Only image files can be attached"))?;
    let metadata = std::fs::metadata(path).map_err(|error| format!("Image: {error}"))?;
    if metadata.len() > MAX_ATTACHMENT_BYTES {
        return Err(String::from("Image is too large (max 24 MB)"));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("Image: {error}"))?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("image");
    attach_image_bytes(state, mime, &bytes, name)
}

pub(crate) fn attach_files(state: &mut State, files: &[PathBuf]) {
    if state.running {
        state.status = String::from("Wait for the turn to finish");
        return;
    }
    let images: Vec<&Path> = files
        .iter()
        .map(PathBuf::as_path)
        .filter(|path| image_mime_for_path(path).is_some())
        .collect();
    if images.is_empty() {
        state.status = String::from("Only image files can be attached (PNG, JPEG, GIF or WebP)");
        return;
    }
    let mut attached = 0usize;
    let mut error = None;
    for path in images {
        match attach_image_path(state, path) {
            Ok(()) => attached += 1,
            Err(message) => {
                error = Some(message);
                break;
            }
        }
    }
    state.status = match (attached, error) {
        (0, Some(error)) => error,
        (0, None) => String::from("No image attached"),
        (count, Some(error)) => format!("Attached {count} image(s); {error}"),
        (1, None) => String::from("Image attached"),
        (count, None) => format!("Attached {count} images"),
    };
}

pub(crate) fn attachment_picked(state: &mut State, result: rune::FileDialogFilesResult) {
    match result {
        Ok(Some(files)) => attach_files(state, &files),
        Ok(None) => {}
        Err(error) => state.status = format!("Image dialog: {error}"),
    }
}

pub(crate) fn paste_attachments(state: &mut State, content: &rune::ClipboardContent) -> bool {
    let has_content = content.image().is_some() || !content.files().is_empty();
    if !has_content {
        return false;
    }
    if state.running {
        state.status = String::from("Wait for the turn to finish");
        return true;
    }
    let mut attached = 0usize;
    let mut error = None;
    if let Some(image) = content.image() {
        match attach_image_bytes(state, "image/png", image.png(), "pasted.png") {
            Ok(()) => attached += 1,
            Err(message) => error = Some(message),
        }
    }
    if error.is_none() {
        for path in content
            .files()
            .iter()
            .filter(|path| image_mime_for_path(path).is_some())
        {
            match attach_image_path(state, path) {
                Ok(()) => attached += 1,
                Err(message) => {
                    error = Some(message);
                    break;
                }
            }
        }
    }
    state.status = match (attached, error) {
        (0, Some(error)) => error,
        (0, None) => String::from("Only image files can be attached"),
        (1, None) => String::from("Image attached"),
        (count, None) => format!("Attached {count} images"),
        (count, Some(error)) => format!("Attached {count} image(s); {error}"),
    };
    true
}

pub(crate) fn open_settings(state: &mut State) {
    state.settings_open = true;
    state.settings_search = TextEdit::new("");
    state.delete_armed = None;
    state.renaming = None;
    state.hovered_session = None;
}

pub(crate) fn close_settings(state: &mut State) {
    if state.settings_open {
        state.settings_open = false;
        state.settings_search = TextEdit::new("");
    }
}

pub(crate) fn toggle_settings(state: &mut State) {
    if state.settings_open {
        close_settings(state);
    } else {
        open_settings(state);
    }
}

pub(crate) fn save_settings(state: &mut State) {
    state.settings.api_base_url = state.settings_api_base_url.text.clone();
    state.settings.api_key = state.settings_api_key.text.clone();
    state.settings.api_model = state.settings_api_model.text.clone();
    state.settings.save();
}

pub(crate) fn commit_rename(state: &mut State) {
    let Some((id, edit)) = state.renaming.take() else {
        return;
    };
    let title = edit.text.trim().to_owned();
    if title.is_empty() {
        return;
    }
    rename_session(state, &id, title);
}

fn rename_session(state: &mut State, id: &str, title: String) {
    let Some(waker) = state.waker.clone() else {
        state.status = String::from("Bridge is not connected");
        return;
    };
    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    let session = id.to_owned();
    std::thread::spawn(move || {
        let result = bridge.rename(&session, &title);
        push_event(
            &queue,
            &Some(waker),
            UiEvent::Renamed {
                session,
                title,
                result,
            },
        );
    });
}

fn delete_session(state: &mut State, id: &str) {
    if state.is_session_running(id) {
        state.status = String::from("Wait for the turn to finish before deleting");
        state.delete_armed = None;
        return;
    }
    let Some(waker) = state.waker.clone() else {
        state.status = String::from("Bridge is not connected");
        return;
    };
    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    let session = id.to_owned();
    state.delete_armed = None;
    state.status = String::from("Deleting…");
    std::thread::spawn(move || {
        let result = bridge.delete(&session);
        push_event(&queue, &Some(waker), UiEvent::Deleted { session, result });
    });
}

fn cancel_turn(state: &mut State) {
    if !state.running {
        return;
    }
    let Some(waker) = state.waker.clone() else {
        return;
    };
    let session = if state.session.is_empty() {
        String::from("default")
    } else {
        state.session.clone()
    };
    state.status = String::from("Cancelling…");
    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    std::thread::spawn(move || {
        let result = bridge.cancel(&session);
        push_event(&queue, &Some(waker), UiEvent::Cancel(session, result));
    });
}

fn poll(state: &mut State, t: f64, _tx: &mut rune::Tx) -> bool {
    let events = {
        let mut queue = state
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *queue)
    };
    let mut changed = !events.is_empty();
    for event in events {
        apply_event(state, event);
    }
    if state.copied.is_some_and(|(_, until)| t >= until) {
        state.copied = None;
        changed = true;
    }
    for view in state.background.values_mut() {
        if view.copied.is_some_and(|(_, until)| t >= until) {
            view.copied = None;
            changed = true;
        }
    }
    changed
}

fn apply_stream<T: ChatView>(target: &mut T, event: StreamEvent) -> bool {
    match event {
        StreamEvent::Delta(text) => {
            if let Some(index) = *target.stream_index_mut() {
                if let Some(message) = target.messages_mut().get_mut(index) {
                    message.text.push_str(&text);
                }
            } else {
                let messages = target.messages_mut();
                messages.push(ChatMessage {
                    user: false,
                    text: text.clone(),
                    media: Vec::new(),
                    error: false,
                });
                *target.stream_index_mut() = Some(messages.len() - 1);
            }
            *target.status_mut() = String::from("Generating…");
            false
        }
        StreamEvent::ToolCall { name, arguments } => {
            let label = if name.is_empty() {
                String::from("tool")
            } else {
                name.clone()
            };
            *target.status_mut() = format!("Tool: {label}");
            target.activity_mut().push(ToolActivity {
                name: label,
                detail: truncate_chars(&arguments, 80),
                done: false,
            });
            false
        }
        StreamEvent::ToolProgress { name, text } => {
            let label = if name.is_empty() {
                String::from("tool")
            } else {
                name.clone()
            };
            if let Some(entry) = target
                .activity_mut()
                .iter_mut()
                .rev()
                .find(|entry| entry.name == label && !entry.done)
            {
                entry.detail = truncate_chars(&text, 120);
            } else {
                target.activity_mut().push(ToolActivity {
                    name: label,
                    detail: truncate_chars(&text, 120),
                    done: false,
                });
            }
            *target.status_mut() = format!("{name}: {text}");
            false
        }
        StreamEvent::ToolResult { name, text } => {
            let label = if name.is_empty() {
                String::from("tool")
            } else {
                name.clone()
            };
            if let Some(entry) = target
                .activity_mut()
                .iter_mut()
                .rev()
                .find(|entry| entry.name == label && !entry.done)
            {
                entry.done = true;
                if !text.is_empty() {
                    entry.detail = format!("done: {}", truncate_chars(&text, 90));
                }
            } else {
                target.activity_mut().push(ToolActivity {
                    name: label,
                    detail: truncate_chars(&text, 120),
                    done: true,
                });
            }
            *target.status_mut() = format!("{name} done");
            false
        }
        StreamEvent::Done { text } => {
            if let Some(index) = *target.stream_index_mut() {
                if let Some(message) = target.messages_mut().get_mut(index) {
                    message.text = text;
                }
            } else if !text.is_empty() {
                target.messages_mut().push(ChatMessage {
                    user: false,
                    text,
                    media: Vec::new(),
                    error: false,
                });
            }
            for entry in target.activity_mut() {
                entry.done = true;
            }
            *target.running_mut() = false;
            *target.stream_index_mut() = None;
            *target.status_mut() = String::from("Ready");
            true
        }
        StreamEvent::Error { message, cancelled } => {
            *target.running_mut() = false;
            *target.stream_index_mut() = None;
            if cancelled {
                *target.status_mut() = String::from("Cancelled");
            } else {
                target.messages_mut().push(ChatMessage {
                    user: false,
                    text: message.clone(),
                    media: Vec::new(),
                    error: true,
                });
                *target.status_mut() = format!("Error: {message}");
            }
            true
        }
    }
}

fn apply_event(state: &mut State, event: UiEvent) {
    match event {
        UiEvent::Sessions {
            result: Ok(sessions),
            quiet,
        } => {
            state.sessions = sessions;
            if quiet {
                if state.sessions.is_empty() {
                    if state.session.is_empty() {
                        state.session = String::from("default");
                    }
                    return;
                }
                if state.session.is_empty() {
                    let target = state.sessions[0].id.clone();
                    activate_session(state, target);
                }
                return;
            }
            if state.sessions.is_empty() {
                if state.session.is_empty() {
                    state.session = String::from("default");
                    clear_active(state);
                    state.loaded = true;
                    state.status = String::from("Ready");
                }
                return;
            }
            let previous = state.session.clone();
            let target = if state.sessions.iter().any(|session| session.id == previous) {
                previous.clone()
            } else {
                state.sessions[0].id.clone()
            };
            if target != previous {
                if !previous.is_empty() {
                    state
                        .drafts
                        .insert(previous.clone(), state.draft.text.clone());
                    state
                        .drafts_media
                        .insert(previous.clone(), std::mem::take(&mut state.pending_media));
                }
                stash_active(state);
                activate_session(state, target);
            } else if !state.loaded && !state.running && state.messages.is_empty() {
                state.status = String::from("Ready");
                load_history(state, target);
            }
            if !state.running
                && (state.status.is_empty()
                    || state.status == "Connecting…"
                    || state.status == "Loading…")
            {
                state.status = String::from("Ready");
            }
        }
        UiEvent::Sessions {
            result: Err(error),
            quiet,
        } => {
            if !quiet {
                state.status = format!("Bridge offline: {error}");
            }
        }
        UiEvent::History(session, Ok(history)) => {
            let messages: Vec<ChatMessage> = history
                .into_iter()
                .map(|message| ChatMessage {
                    user: message.role == "user",
                    text: message.text,
                    media: message.media,
                    error: false,
                })
                .collect();
            if session == state.session {
                if state.running {
                    return;
                }
                state.messages = messages;
                state.stream_index = None;
                state.activity.clear();
                state.activity_expanded = false;
                state.copied = None;
                state.hovered = None;
                state.status = String::from("Ready");
                state.loaded = true;
            } else {
                let view = state.background.entry(session).or_default();
                if !view.running {
                    view.messages = messages;
                    view.stream_index = None;
                    view.activity.clear();
                    view.activity_expanded = false;
                    view.copied = None;
                    view.hovered = None;
                    view.status = String::from("Ready");
                    view.loaded = true;
                }
            }
        }
        UiEvent::History(session, Err(error)) => {
            if session == state.session {
                state.status = format!("History failed: {error}");
            } else if let Some(view) = state.background.get_mut(&session) {
                view.status = format!("History failed: {error}");
            }
        }
        UiEvent::Stream(session, event) => {
            let terminal = if session == state.session {
                apply_stream(state, event)
            } else {
                let view = state
                    .background
                    .entry(session)
                    .or_insert_with(|| SessionView {
                        running: true,
                        status: String::from("Generating…"),
                        loaded: true,
                        ..SessionView::default()
                    });
                apply_stream(view, event)
            };
            if terminal {
                refresh_sessions(state, true);
            }
        }
        UiEvent::Cancel(session, Ok(())) => {
            let _ = session;
        }
        UiEvent::Cancel(session, Err(error)) => {
            if session == state.session {
                state.status = format!("Cancel failed: {error}");
            } else if let Some(view) = state.background.get_mut(&session) {
                view.status = format!("Cancel failed: {error}");
            }
        }
        UiEvent::Renamed {
            session,
            title,
            result: Ok(()),
        } => {
            if let Some(row) = state.sessions.iter_mut().find(|row| row.id == session) {
                row.title = title;
            }
            if session == state.session {
                state.status = String::from("Renamed");
            }
        }
        UiEvent::Renamed {
            result: Err(error), ..
        } => {
            state.status = format!("Rename failed: {error}");
        }
        UiEvent::Deleted {
            session,
            result: Ok(()),
        } => {
            state.sessions.retain(|row| row.id != session);
            state.drafts.remove(&session);
            state.drafts_media.remove(&session);
            state.background.remove(&session);
            if state.session == session {
                state.hovered_session = None;
                state.delete_armed = None;
                state.renaming = None;
                clear_active(state);
                if let Some(next) = state.sessions.first().map(|row| row.id.clone()) {
                    activate_session(state, next);
                } else {
                    state.session = format!("chat-{}", now_ms());
                    state.draft = TextEdit::new("");
                    state.draft.focused = true;
                    state.loaded = true;
                    state.status = String::from("Ready");
                }
            } else {
                state.status = String::from("Conversation deleted");
            }
        }
        UiEvent::Deleted {
            result: Err(error), ..
        } => {
            state.status = format!("Delete failed: {error}");
        }
    }
}

#[cfg(target_os = "android")]
pub fn start() {
    rune::App::new(app_spec((390.0, 844.0))).run();
}

#[cfg(target_os = "android")]
rune::android_main!(start);

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn ready_state() -> State {
        let mut state = State::default();
        state.status = String::from("Ready");
        state.session = String::from("s1");
        state.sessions = vec![SessionInfo {
            id: String::from("s1"),
            title: String::from("Test session"),
            updated_at: 0,
            message_count: 1,
        }];
        state.messages = vec![ChatMessage {
            user: true,
            text: String::from("hello"),
            media: Vec::new(),
            error: false,
        }];
        state
    }

    #[test]
    fn shell_renders_sessions_and_composer() {
        let mut state = ready_state();
        state.messages.push(ChatMessage {
            user: false,
            text: String::from("hello back"),
            media: Vec::new(),
            error: false,
        });
        state.activity.push(ToolActivity {
            name: String::from("read"),
            detail: String::from("reading"),
            done: false,
        });
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("toolbar").is_some());
        assert!(rt.find("sidebar").is_some());
        assert!(rt.find("new-chat").is_some());
        assert!(rt.find("transcript").is_some());
        assert!(rt.find("activity").is_some());
        assert!(rt.find("copy-1").is_some());
        assert!(rt.find("composer").is_some());
        assert!(rt.find("send").is_some());
        assert!(rt.find("settings").is_some());
        assert!(rt.find("sidebar-settings").is_some());
        assert!(rt.find("refresh").is_none());
        assert!(rt.find("copy-chat").is_none());
        assert!(rt.find("rename-s1").is_some());
        assert!(rt.find("delete-s1").is_some());
    }

    #[test]
    fn settings_parse_round_trip_and_theme_modes() {
        let settings = Settings {
            theme: ThemeMode::Dark,
            accent: Accent::Pink,
            enter_sends: false,
            follow: false,
            api_type: ApiType::Anthropic,
            api_base_url: String::from("https://api.anthropic.com"),
            api_key: String::from("sk-secret"),
            api_model: String::from("claude-sonnet"),
        };
        let json = settings.to_json();
        assert_eq!(Settings::parse(&json), settings);
        assert!(json.contains("\"api\""));
        assert_eq!(Settings::parse("not json"), Settings::default());
        assert!(settings.dark(false));
        assert!(settings.solid());
        let system = Settings::default();
        assert!(!system.dark(false));
        assert!(system.dark(true));
        assert!(!system.solid());
    }

    #[test]
    fn settings_panel_renders_appearance_and_behavior_controls() {
        let mut state = ready_state();
        state.settings_open = true;
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("settings-page").is_some());
        assert!(rt.find("toolbar").is_none());
        assert!(rt.find("sidebar").is_some());
        assert!(rt.find("sidebar-settings").is_some());
        assert!(rt.find("settings-back").is_some());
        assert!(rt.find("settings-search").is_some());
        assert!(rt.find("settings-nav-appearance").is_some());
        assert!(rt.find("settings-nav-api").is_some());
        assert!(rt.find("theme-select").is_some());
        assert!(rt.find("accent-blue").is_some());
        assert!(rt.find("accent-pink").is_some());
        assert!(rt.find("setting-enter-sends").is_none());
    }

    #[test]
    fn settings_chat_and_api_pages_render_controls() {
        let mut state = ready_state();
        state.settings_open = true;
        state.settings_nav = SettingsPage::Chat;
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("setting-enter-sends").is_some());
        assert!(rt.find("setting-follow").is_some());

        let mut state = ready_state();
        state.settings_open = true;
        state.settings_nav = SettingsPage::Api;
        let mut rt = Runtime::new(state, view::view, (390.0, 844.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("settings-api-type-select").is_some());
        assert!(rt.find("settings-api-base-url").is_some());
        assert!(rt.find("settings-api-key").is_some());
        assert!(rt.find("settings-api-model").is_some());
    }

    #[test]
    fn settings_search_matches_api_fields() {
        let mut state = ready_state();
        state.settings_open = true;
        state.settings_nav = SettingsPage::Appearance;
        state.settings_search = TextEdit::new("endpoint");
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("settings-result-0").is_some());
        assert!(rt.find("settings-nav-appearance").is_none());
    }

    #[test]
    fn selecting_session_closes_settings() {
        let mut state = ready_state();
        crate::open_settings(&mut state);
        assert!(state.settings_open);
        crate::select_session(&mut state, "s1");
        assert!(!state.settings_open);
    }

    #[test]
    fn renamed_and_deleted_events_update_the_session_list() {
        let mut state = ready_state();
        apply_event(
            &mut state,
            UiEvent::Renamed {
                session: "s1".into(),
                title: "Renamed".into(),
                result: Ok(()),
            },
        );
        assert_eq!(state.sessions[0].title, "Renamed");
        assert_eq!(state.status, "Renamed");

        apply_event(
            &mut state,
            UiEvent::Deleted {
                session: "s1".into(),
                result: Ok(()),
            },
        );
        assert!(state.sessions.is_empty());
        assert!(state.session.starts_with("chat-"));
        assert!(state.messages.is_empty());
        assert_eq!(state.status, "Ready");
    }

    #[test]
    fn new_chat_clears_transcript_and_preserves_draft() {
        let mut state = ready_state();
        state.draft = TextEdit::new("draft for s1");
        crate::new_chat(&mut state);
        assert!(state.session.starts_with("chat-"));
        assert!(state.messages.is_empty());
        assert!(state.activity.is_empty());
        assert!(state.draft.text.is_empty());
        assert_eq!(
            state.drafts.get("s1").map(String::as_str),
            Some("draft for s1")
        );
    }

    #[test]
    fn activity_card_expands_to_show_tool_details() {
        let mut state = ready_state();
        state.activity.push(ToolActivity {
            name: String::from("read"),
            detail: String::from("{\"path\":\"a\"}"),
            done: true,
        });
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("activity").is_some());
        assert!(rt.find("activity-scroll").is_none());

        let mut state = ready_state();
        state.activity_expanded = true;
        state.activity.push(ToolActivity {
            name: String::from("read"),
            detail: String::from("{\"path\":\"a\"}"),
            done: true,
        });
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("activity-scroll").is_some());
    }

    #[test]
    fn error_bubble_renders_retry_and_dismiss_actions() {
        let mut state = ready_state();
        state.status = String::from("Error: boom");
        state.messages.push(ChatMessage {
            user: false,
            text: String::from("boom"),
            media: Vec::new(),
            error: true,
        });
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("retry-1").is_some());
        assert!(rt.find("dismiss-1").is_some());
        assert!(rt.find("copy-1").is_some());
    }

    #[test]
    fn dismissing_an_error_restores_ready_status() {
        let mut state = ready_state();
        state.status = String::from("Error: boom");
        state.messages.push(ChatMessage {
            user: false,
            text: String::from("boom"),
            media: Vec::new(),
            error: true,
        });
        crate::dismiss_error(&mut state, 1);
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.status, "Ready");
    }

    #[test]
    fn sidebar_toggle_hides_conversation_list() {
        let mut state = ready_state();
        state.show_sidebar = false;
        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("sidebar").is_none());
        assert!(rt.find("sidebar-toggle").is_some());
        assert!(rt.find("session-s1").is_none());
    }

    #[test]
    fn tool_events_populate_and_finish_activity_card() {
        let mut state = ready_state();
        state.running = true;
        let session = state.session.clone();
        apply_event(
            &mut state,
            UiEvent::Stream(
                session.clone(),
                StreamEvent::ToolCall {
                    name: String::from("read"),
                    arguments: String::from("{\"path\":\"a\"}"),
                },
            ),
        );
        apply_event(
            &mut state,
            UiEvent::Stream(
                session.clone(),
                StreamEvent::ToolProgress {
                    name: String::from("read"),
                    text: String::from("scanning"),
                },
            ),
        );
        assert_eq!(
            state.activity,
            vec![ToolActivity {
                name: String::from("read"),
                detail: String::from("scanning"),
                done: false,
            }]
        );
        apply_event(
            &mut state,
            UiEvent::Stream(
                session,
                StreamEvent::ToolResult {
                    name: String::from("read"),
                    text: String::from("ok"),
                },
            ),
        );
        assert_eq!(state.activity.len(), 1);
        assert!(state.activity[0].done);
        assert_eq!(state.activity[0].detail, "done: ok");
        assert_eq!(state.status, "read done");
    }

    #[test]
    fn stream_events_build_and_finish_a_reply() {
        let mut state = ready_state();
        state.running = true;
        state.stream_index = None;
        let session = state.session.clone();
        apply_event(
            &mut state,
            UiEvent::Stream(session.clone(), StreamEvent::Delta("hel".into())),
        );
        apply_event(
            &mut state,
            UiEvent::Stream(session.clone(), StreamEvent::Delta("lo".into())),
        );
        assert_eq!(
            state.messages.last().map(|m| m.text.as_str()),
            Some("hello")
        );
        assert!(state.running);
        apply_event(
            &mut state,
            UiEvent::Stream(
                session,
                StreamEvent::Done {
                    text: "hello".into(),
                },
            ),
        );
        assert!(!state.running);
        assert_eq!(state.status, "Ready");
        assert_eq!(state.messages.len(), 2);
    }

    #[test]
    fn cancelled_stream_keeps_partial_reply_and_marks_cancelled() {
        let mut state = ready_state();
        state.running = true;
        state.stream_index = None;
        let session = state.session.clone();
        apply_event(
            &mut state,
            UiEvent::Stream(session.clone(), StreamEvent::Delta("part".into())),
        );
        apply_event(
            &mut state,
            UiEvent::Stream(
                session,
                StreamEvent::Error {
                    message: "cancelled".into(),
                    cancelled: true,
                },
            ),
        );
        assert!(!state.running);
        assert_eq!(state.status, "Cancelled");
        assert_eq!(state.messages.last().map(|m| m.text.as_str()), Some("part"));
    }

    #[test]
    fn switching_sessions_keeps_background_stream_and_draft() {
        let mut state = ready_state();
        state.sessions.push(SessionInfo {
            id: String::from("s2"),
            title: String::from("Second"),
            updated_at: 1,
            message_count: 0,
        });
        state.running = true;
        state.status = String::from("Generating…");
        apply_event(
            &mut state,
            UiEvent::Stream("s1".into(), StreamEvent::Delta("partial".into())),
        );
        state.draft = TextEdit::new("draft for s1");

        crate::select_session(&mut state, "s2");
        assert_eq!(state.session, "s2");
        assert!(!state.running);
        assert!(state.messages.is_empty());
        assert!(state.is_session_running("s1"));
        state.draft = TextEdit::new("draft for s2");

        apply_event(
            &mut state,
            UiEvent::Stream("s1".into(), StreamEvent::Delta(" more".into())),
        );
        assert!(state.is_session_running("s1"));
        assert!(!state.running);

        crate::select_session(&mut state, "s1");
        assert_eq!(state.session, "s1");
        assert!(state.running);
        assert_eq!(state.draft.text, "draft for s1");
        assert_eq!(
            state.messages.last().map(|m| m.text.as_str()),
            Some("partial more")
        );

        apply_event(
            &mut state,
            UiEvent::Stream(
                "s1".into(),
                StreamEvent::Done {
                    text: "finished".into(),
                },
            ),
        );
        assert!(!state.running);
        assert_eq!(state.status, "Ready");
        assert_eq!(
            state.messages.last().map(|m| m.text.as_str()),
            Some("finished")
        );
        crate::select_session(&mut state, "s2");
        assert_eq!(state.draft.text, "draft for s2");
    }

    #[test]
    fn new_chat_while_running_keeps_previous_turn_in_background() {
        let mut state = ready_state();
        state.running = true;
        state.status = String::from("Generating…");
        apply_event(
            &mut state,
            UiEvent::Stream("s1".into(), StreamEvent::Delta("part".into())),
        );
        crate::new_chat(&mut state);
        assert!(state.session.starts_with("chat-"));
        assert!(!state.running);
        assert!(state.messages.is_empty());
        assert!(state.is_session_running("s1"));

        apply_event(
            &mut state,
            UiEvent::Stream(
                "s1".into(),
                StreamEvent::Done {
                    text: "late reply".into(),
                },
            ),
        );
        assert!(!state.is_session_running("s1"));
        crate::select_session(&mut state, "s1");
        assert_eq!(
            state.messages.last().map(|m| m.text.as_str()),
            Some("late reply")
        );
        assert_eq!(state.status, "Ready");
    }

    #[test]
    fn deleting_active_session_restores_running_background_session() {
        let mut state = ready_state();
        state.sessions.push(SessionInfo {
            id: String::from("s2"),
            title: String::from("Second"),
            updated_at: 1,
            message_count: 0,
        });
        state.running = true;
        state.status = String::from("Generating…");
        apply_event(
            &mut state,
            UiEvent::Stream("s1".into(), StreamEvent::Delta("partial".into())),
        );
        crate::select_session(&mut state, "s2");
        assert_eq!(state.session, "s2");
        assert!(state.is_session_running("s1"));

        apply_event(
            &mut state,
            UiEvent::Deleted {
                session: "s2".into(),
                result: Ok(()),
            },
        );
        assert_eq!(state.session, "s1");
        assert!(state.running);
        assert!(state.is_session_running("s1"));
        assert_eq!(
            state.messages.last().map(|m| m.text.as_str()),
            Some("partial")
        );
    }

    fn tiny_png() -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")
            .expect("tiny png base64")
    }

    #[test]
    fn attaches_previews_and_renders_pending_image() {
        let mut state = ready_state();
        let file =
            std::env::temp_dir().join(format!("mote-rune-attach-{}.png", std::process::id()));
        std::fs::write(&file, tiny_png()).expect("write png");
        crate::attach_files(&mut state, std::slice::from_ref(&file));
        let _ = std::fs::remove_file(&file);
        assert_eq!(state.pending_media.len(), 1);
        assert_eq!(state.pending_media[0].mime_type, "image/png");
        assert!(state.pending_media[0].data.is_some());
        assert!(crate::image_preview(&state.pending_media[0]).is_some());

        let mut rt = Runtime::new(state, view::view, (960.0, 640.0), Env::new(true, 2.0));
        rt.frame(0.0);
        assert!(rt.find("pending-media").is_some());
        assert!(rt.find("pending-image-0").is_some());
        assert!(rt.find("remove-image-0").is_some());
        assert!(rt.find("attach").is_some());
    }

    #[test]
    fn session_switch_preserves_pending_images_and_allows_media_only_send() {
        let mut state = ready_state();
        state.sessions.push(SessionInfo {
            id: String::from("s2"),
            title: String::from("Second"),
            updated_at: 1,
            message_count: 0,
        });
        state.pending_media.push(MediaAttachment::image(
            "image/png",
            "aGVsbG8=".into(),
            "a.png",
        ));
        crate::select_session(&mut state, "s2");
        assert!(state.pending_media.is_empty());
        crate::select_session(&mut state, "s1");
        assert_eq!(state.pending_media.len(), 1);

        state.draft = TextEdit::new("");
        crate::send_message(&mut state);
        assert_eq!(state.status, "Bridge is not connected");
        assert_eq!(state.pending_media.len(), 1);
    }
}
