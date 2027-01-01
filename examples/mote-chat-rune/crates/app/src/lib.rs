#![forbid(unsafe_code)]

mod bridge;
mod view;

use bridge::{Bridge, HistoryMessage, SessionInfo, StreamEvent};
use rune::{AppSpec, TextEdit};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub use view::view;

pub const TITLE: &str = "mote chat";

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub user: bool,
    pub text: String,
    pub error: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolActivity {
    pub name: String,
    pub detail: String,
    pub done: bool,
}

pub(crate) enum UiEvent {
    Sessions {
        result: Result<Vec<SessionInfo>, String>,
        quiet: bool,
    },
    History(String, Result<Vec<HistoryMessage>, String>),
    Stream(StreamEvent),
    Cancel(Result<(), String>),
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
    pub bridge: Bridge,
    queue: Arc<Mutex<Vec<UiEvent>>>,
    waker: Option<rune::Waker>,
}

impl Default for State {
    fn default() -> Self {
        let mut draft = TextEdit::new("");
        draft.focused = true;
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

fn select_session(state: &mut State, id: &str) {
    if state.running || state.session == id {
        return;
    }
    state
        .drafts
        .insert(state.session.clone(), state.draft.text.clone());
    state.session = id.to_owned();
    let draft = state.drafts.get(id).cloned().unwrap_or_default();
    state.draft = TextEdit::new(draft);
    state.draft.focused = true;
    state.messages.clear();
    state.stream_index = None;
    state.activity.clear();
    state.copied = None;
    state.status = String::from("Loading…");
    load_history(state, id.to_owned());
}

fn new_chat(state: &mut State) {
    if state.running {
        return;
    }
    state
        .drafts
        .insert(state.session.clone(), state.draft.text.clone());
    state.session = format!("chat-{}", now_ms());
    state.draft = TextEdit::new("");
    state.draft.focused = true;
    state.messages.clear();
    state.stream_index = None;
    state.activity.clear();
    state.copied = None;
    state.status = String::from("Ready");
}

fn send_message(state: &mut State) {
    if state.running {
        return;
    }
    let text = state.draft.text.trim().to_owned();
    if text.is_empty() {
        return;
    }
    send_text(state, text);
}

fn send_text(state: &mut State, text: String) {
    let Some(waker) = state.waker.clone() else {
        state.status = String::from("Bridge is not connected");
        return;
    };
    let session = if state.session.is_empty() {
        String::from("default")
    } else {
        state.session.clone()
    };
    state.session = session.clone();
    state.drafts.remove(&session);
    state.messages.push(ChatMessage {
        user: true,
        text: text.clone(),
        error: false,
    });
    state.draft = TextEdit::new("");
    state.draft.focused = true;
    state.running = true;
    state.stream_index = None;
    state.activity.clear();
    state.copied = None;
    state.status = String::from("Generating…");

    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    std::thread::spawn(move || {
        let mut terminal = false;
        let result = bridge.send(&session, &text, &mut |event| {
            if matches!(event, StreamEvent::Done { .. } | StreamEvent::Error { .. }) {
                terminal = true;
            }
            push_event(&queue, &Some(waker.clone()), UiEvent::Stream(event));
        });
        if let Err(error) = result {
            push_event(
                &queue,
                &Some(waker),
                UiEvent::Stream(StreamEvent::Error {
                    message: error,
                    cancelled: false,
                }),
            );
        } else if !terminal {
            push_event(
                &queue,
                &Some(waker),
                UiEvent::Stream(StreamEvent::Error {
                    message: String::from("stream ended without done/error"),
                    cancelled: false,
                }),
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
    let text = state.messages[index].text.trim().to_owned();
    if text.is_empty() {
        return;
    }
    state.messages.truncate(index);
    state.hovered = None;
    state.copied = None;
    send_text(state, text);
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
        push_event(&queue, &Some(waker), UiEvent::Cancel(result));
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
    changed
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
                    state.session = target.clone();
                    load_history(state, target);
                }
                return;
            }
            if state.sessions.is_empty() {
                if state.session.is_empty() {
                    state.session = String::from("default");
                }
                state.messages.clear();
                state.stream_index = None;
                state.activity.clear();
                state.status = String::from("Ready");
                return;
            }
            let previous = state.session.clone();
            let target = if state.sessions.iter().any(|session| session.id == previous) {
                previous.clone()
            } else {
                state.sessions[0].id.clone()
            };
            if target != previous || state.messages.is_empty() {
                state
                    .drafts
                    .insert(previous.clone(), state.draft.text.clone());
                state.session = target.clone();
                let draft = state.drafts.get(&target).cloned().unwrap_or_default();
                state.draft = TextEdit::new(draft);
                state.draft.focused = true;
                state.messages.clear();
                state.stream_index = None;
                state.activity.clear();
                state.copied = None;
                state.status = String::from("Ready");
                load_history(state, target);
            }
            state.status = String::from("Ready");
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
            if session != state.session {
                return;
            }
            state.messages = history
                .into_iter()
                .map(|message| ChatMessage {
                    user: message.role == "user",
                    text: message.text,
                    error: false,
                })
                .collect();
            state.stream_index = None;
            state.activity.clear();
            state.copied = None;
            state.status = String::from("Ready");
        }
        UiEvent::History(session, Err(error)) => {
            if session == state.session {
                state.status = format!("History failed: {error}");
            }
        }
        UiEvent::Stream(StreamEvent::Delta(text)) => {
            if let Some(index) = state.stream_index {
                if let Some(message) = state.messages.get_mut(index) {
                    message.text.push_str(&text);
                }
            } else {
                state.messages.push(ChatMessage {
                    user: false,
                    text: text.clone(),
                    error: false,
                });
                state.stream_index = Some(state.messages.len() - 1);
            }
            state.status = String::from("Generating…");
        }
        UiEvent::Stream(StreamEvent::ToolCall { name, arguments }) => {
            let label = if name.is_empty() {
                String::from("tool")
            } else {
                name.clone()
            };
            state.status = format!("Tool: {label}");
            state.activity.push(ToolActivity {
                name: label,
                detail: truncate_chars(&arguments, 80),
                done: false,
            });
        }
        UiEvent::Stream(StreamEvent::ToolProgress { name, text }) => {
            let label = if name.is_empty() {
                String::from("tool")
            } else {
                name.clone()
            };
            if let Some(entry) = state
                .activity
                .iter_mut()
                .rev()
                .find(|entry| entry.name == label && !entry.done)
            {
                entry.detail = truncate_chars(&text, 120);
            } else {
                state.activity.push(ToolActivity {
                    name: label,
                    detail: truncate_chars(&text, 120),
                    done: false,
                });
            }
            state.status = format!("{name}: {text}");
        }
        UiEvent::Stream(StreamEvent::ToolResult { name, text }) => {
            let label = if name.is_empty() {
                String::from("tool")
            } else {
                name.clone()
            };
            if let Some(entry) = state
                .activity
                .iter_mut()
                .rev()
                .find(|entry| entry.name == label && !entry.done)
            {
                entry.done = true;
                if !text.is_empty() {
                    entry.detail = format!("done: {}", truncate_chars(&text, 90));
                }
            } else {
                state.activity.push(ToolActivity {
                    name: label,
                    detail: truncate_chars(&text, 120),
                    done: true,
                });
            }
            state.status = format!("{name} done");
        }
        UiEvent::Stream(StreamEvent::Done { text }) => {
            if let Some(index) = state.stream_index {
                if let Some(message) = state.messages.get_mut(index) {
                    message.text = text;
                }
            } else if !text.is_empty() {
                state.messages.push(ChatMessage {
                    user: false,
                    text,
                    error: false,
                });
            }
            for entry in &mut state.activity {
                entry.done = true;
            }
            state.running = false;
            state.stream_index = None;
            state.status = String::from("Ready");
            refresh_sessions(state, true);
        }
        UiEvent::Stream(StreamEvent::Error { message, cancelled }) => {
            state.running = false;
            state.stream_index = None;
            if cancelled {
                state.status = String::from("Cancelled");
            } else {
                state.messages.push(ChatMessage {
                    user: false,
                    text: message.clone(),
                    error: true,
                });
                state.status = format!("Error: {message}");
            }
            refresh_sessions(state, true);
        }
        UiEvent::Cancel(Ok(())) => {}
        UiEvent::Cancel(Err(error)) => {
            state.status = format!("Cancel failed: {error}");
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
        assert!(rt.find("refresh").is_some());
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
        apply_event(
            &mut state,
            UiEvent::Stream(StreamEvent::ToolCall {
                name: String::from("read"),
                arguments: String::from("{\"path\":\"a\"}"),
            }),
        );
        apply_event(
            &mut state,
            UiEvent::Stream(StreamEvent::ToolProgress {
                name: String::from("read"),
                text: String::from("scanning"),
            }),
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
            UiEvent::Stream(StreamEvent::ToolResult {
                name: String::from("read"),
                text: String::from("ok"),
            }),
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
        apply_event(
            &mut state,
            UiEvent::Stream(StreamEvent::Delta("hel".into())),
        );
        apply_event(&mut state, UiEvent::Stream(StreamEvent::Delta("lo".into())));
        assert_eq!(
            state.messages.last().map(|m| m.text.as_str()),
            Some("hello")
        );
        assert!(state.running);
        apply_event(
            &mut state,
            UiEvent::Stream(StreamEvent::Done {
                text: "hello".into(),
            }),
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
        apply_event(
            &mut state,
            UiEvent::Stream(StreamEvent::Delta("part".into())),
        );
        apply_event(
            &mut state,
            UiEvent::Stream(StreamEvent::Error {
                message: "cancelled".into(),
                cancelled: true,
            }),
        );
        assert!(!state.running);
        assert_eq!(state.status, "Cancelled");
        assert_eq!(state.messages.last().map(|m| m.text.as_str()), Some("part"));
    }
}
