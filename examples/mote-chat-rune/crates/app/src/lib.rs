#![forbid(unsafe_code)]

mod bridge;
mod view;

use bridge::{Bridge, HistoryMessage, SessionInfo, StreamEvent};
use rune::{AppSpec, TextEdit};
use std::sync::{Arc, Mutex};

pub use view::view;

pub const TITLE: &str = "mote chat";

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub user: bool,
    pub text: String,
    pub error: bool,
}

pub(crate) enum UiEvent {
    Sessions(Result<Vec<SessionInfo>, String>),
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

fn setup(state: &mut State, waker: rune::Waker) {
    state.waker = Some(waker);
    refresh_sessions(state);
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

fn refresh_sessions(state: &mut State) {
    let Some(waker) = state.waker.clone() else {
        state.status = String::from("Bridge is not connected");
        return;
    };
    let bridge = state.bridge.clone();
    let queue = Arc::clone(&state.queue);
    state.status = String::from("Refreshing…");
    std::thread::spawn(move || {
        let sessions = bridge.sessions();
        push_event(&queue, &Some(waker), UiEvent::Sessions(sessions));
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
    state.session = id.to_owned();
    state.messages.clear();
    state.stream_index = None;
    state.status = String::from("Loading…");
    load_history(state, id.to_owned());
}

fn send_message(state: &mut State) {
    if state.running {
        return;
    }
    let text = state.draft.text.trim().to_owned();
    if text.is_empty() {
        return;
    }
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
    state.messages.push(ChatMessage {
        user: true,
        text: text.clone(),
        error: false,
    });
    state.draft = TextEdit::new("");
    state.draft.focused = true;
    state.running = true;
    state.stream_index = None;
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

fn poll(state: &mut State, _t: f64, _tx: &mut rune::Tx) -> bool {
    let events = {
        let mut queue = state
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *queue)
    };
    if events.is_empty() {
        return false;
    }
    for event in events {
        apply_event(state, event);
    }
    true
}

fn apply_event(state: &mut State, event: UiEvent) {
    match event {
        UiEvent::Sessions(Ok(sessions)) => {
            state.sessions = sessions;
            if state.sessions.is_empty() {
                if state.session.is_empty() {
                    state.session = String::from("default");
                }
                state.messages.clear();
                state.stream_index = None;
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
                state.session = target.clone();
                state.messages.clear();
                state.stream_index = None;
                load_history(state, target);
            }
            state.status = String::from("Ready");
        }
        UiEvent::Sessions(Err(error)) => {
            state.status = format!("Bridge offline: {error}");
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
        UiEvent::Stream(StreamEvent::ToolCall { name, .. }) => {
            state.status = format!("Tool: {name}");
        }
        UiEvent::Stream(StreamEvent::ToolProgress { name, text }) => {
            state.status = format!("{name}: {text}");
        }
        UiEvent::Stream(StreamEvent::ToolResult { name, .. }) => {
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
            state.running = false;
            state.stream_index = None;
            state.status = String::from("Ready");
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
        let mut rt = Runtime::new(
            ready_state(),
            view::view,
            (960.0, 640.0),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert!(rt.find("toolbar").is_some());
        assert!(rt.find("sidebar").is_some());
        assert!(rt.find("transcript").is_some());
        assert!(rt.find("composer").is_some());
        assert!(rt.find("send").is_some());
        assert!(rt.find("refresh").is_some());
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
