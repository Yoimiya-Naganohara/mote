//! Hot-patchable mote chat shell.

use rune::{
    Color, Cx, El, ScrollSpec, Spring, TextStyle, auto_grow, col, el, row, spacer, text, text_input,
};
use rune_kit::{Button, Kit, Markdown, MarkdownStyle};

use crate::{ChatMessage, State};

const SPRING: Spring = Spring::new(0.28, 0.0);
const FONT_UI: TextStyle = TextStyle::new(12.0, 440.0).lh(16.0);
const FONT_UI_SEMIBOLD: TextStyle = TextStyle::new(12.0, 600.0).lh(16.0);
const FONT_MD: TextStyle = TextStyle::new(14.0, 600.0).lh(19.0).tracking(-0.05);

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = cx.system_dark();
    let k = rune_theme_opencode::kit(dark);
    let [top, right, bottom, left] = cx.safe_area();
    let bottom_pad = bottom.max(cx.keyboard_inset());
    let (window_w, _) = cx.window_size();
    let compact = window_w < 620.0;
    let sidebar_w = if compact { 118.0 } else { 210.0 };

    let toolbar = row()
        .key("toolbar")
        .w_full()
        .h(48.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .fill(k.c.bg_deep)
        .child(text(crate::TITLE).font(FONT_MD).color(k.c.text_base))
        .child(
            text(s.status.clone())
                .key("status")
                .font(FONT_UI)
                .color(k.c.text_muted),
        )
        .child(spacer())
        .child(
            Button::new("Refresh")
                .on_press(|state: &mut State| crate::refresh_sessions(state, false))
                .build(&k)
                .key("refresh"),
        );

    let mut sidebar = col()
        .key("sidebar")
        .w(sidebar_w)
        .h_full()
        .padding(8.0)
        .gap(4.0)
        .fill(k.c.bg_base)
        .child(text("Sessions").font(FONT_UI_SEMIBOLD).color(k.c.text_base))
        .child(
            Button::new(if compact { "New" } else { "New chat" })
                .on_press(|state: &mut State| crate::new_chat(state))
                .build(&k)
                .key("new-chat"),
        );
    if s.sessions.is_empty() {
        sidebar = sidebar.child(text("No sessions").font(FONT_UI).color(k.c.text_muted));
    } else {
        for (index, session) in s.sessions.iter().enumerate() {
            let selected = session.id == s.session;
            let id = session.id.clone();
            let title = if session.title.is_empty() {
                session.id.clone()
            } else {
                session.title.clone()
            };
            sidebar = sidebar.child(
                row()
                    .key(format!("session-{index}"))
                    .w_full()
                    .h(30.0)
                    .px(8.0)
                    .gap(6.0)
                    .center_y()
                    .radius(6.0)
                    .fill(if selected {
                        k.c.layer_01
                    } else {
                        k.c.bg_base.alpha(0.0)
                    })
                    .motion(SPRING)
                    .on_press(move |state: &mut State| crate::select_session(state, &id))
                    .child(el().size(6.0, 6.0).radius(3.0).fill(if selected {
                        k.c.bg_accent
                    } else {
                        k.c.border_base
                    }))
                    .child(
                        text(title)
                            .font(if selected { FONT_UI_SEMIBOLD } else { FONT_UI })
                            .color(if selected {
                                k.c.text_base
                            } else {
                                k.c.text_muted
                            }),
                    ),
            );
        }
    }

    let max_text = (window_w - sidebar_w - 36.0 - 26.0).clamp(120.0, 520.0);
    let mut transcript = col()
        .key("transcript")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .gap(8.0)
        .scroll(ScrollSpec::stick_bottom());
    if s.messages.is_empty() {
        transcript = transcript.child(
            text(format!(
                "Connected via {}. Send a message to start.",
                s.bridge.base_url()
            ))
            .font(FONT_UI)
            .color(k.c.text_muted)
            .wrap(),
        );
    } else {
        for (index, message) in s.messages.iter().enumerate() {
            let streaming = s.running && s.stream_index == Some(index);
            let bubble = message_bubble(&k, dark, message, streaming, max_text);
            let mut block = col().gap(2.0).child(bubble);
            if !streaming && !message.error && !message.text.is_empty() {
                let copied = s
                    .copied
                    .is_some_and(|(copied_index, _)| copied_index == index);
                let copy_text = message.text.clone();
                let action = row()
                    .key(format!("copy-{index}"))
                    .h(18.0)
                    .px(4.0)
                    .gap(4.0)
                    .radius(5.0)
                    .center_y()
                    .on_press(move |state: &mut State, tx: &mut rune::Tx| {
                        tx.copy(copy_text.clone());
                        state.copied = Some((index, tx.clock() + 1.2));
                        tx.wake_after(std::time::Duration::from_millis(1200));
                    })
                    .child(
                        text(if copied { "Copied" } else { "Copy" })
                            .font(FONT_UI)
                            .color(if copied {
                                k.c.bg_accent
                            } else {
                                k.c.text_muted
                            }),
                    );
                block = block.child(if message.user {
                    row().justify_end().child(action)
                } else {
                    row().justify_start().child(action)
                });
            }
            transcript = transcript.child(if message.user {
                row().w_full().justify_end().child(block)
            } else {
                row().w_full().justify_start().child(block)
            });
        }
    }

    let composer_field = text_input(&s.draft, TextStyle::new(14.0, 400.0))
        .key("draft")
        .label("Message")
        .placeholder("Message mote…", k.c.text_muted)
        .color(k.c.text_base)
        .caret_color(k.c.text_base)
        .return_inserts_newline(false)
        .min_w(0.0)
        .px(10.0)
        .py(8.0)
        .fill(Color::TRANSPARENT)
        .reveal_caret_on_focus(true)
        .on_edit(|state: &mut State| &mut state.draft)
        .on_submit(|state: &mut State, _| crate::send_message(state));
    let composer_input = col()
        .grow(1.0)
        .min_w(0.0)
        .radius(10.0)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_muted)
        .padding(2.0)
        .child(auto_grow(composer_field, 1, 4));
    let send_label = if s.running { "Stop" } else { "Send" };
    let composer = row()
        .key("composer")
        .w_full()
        .padding(10.0)
        .gap(8.0)
        .center_y()
        .fill(k.c.bg_deep)
        .child(composer_input)
        .child(
            Button::new(send_label)
                .on_press(|state: &mut State| {
                    if state.running {
                        crate::cancel_turn(state);
                    } else {
                        crate::send_message(state);
                    }
                })
                .build(&k)
                .key("send"),
        );

    let content = col().key("content").grow(1.0).min_w(0.0).h_full();
    let content = if s.activity.is_empty() {
        content
    } else {
        content.child(row().w_full().px(12.0).pt(10.0).child(activity_card(&k, s)))
    };
    let content = content.child(transcript).child(composer);
    let body = row()
        .key("body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(sidebar)
        .child(el().w(1.0).h_full().fill(k.c.border_muted))
        .child(content);

    col()
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom_pad)
        .pl(left)
        .fill(k.c.bg_base)
        .child(toolbar)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(body)
}

fn message_bubble(
    k: &Kit,
    dark: bool,
    message: &ChatMessage,
    streaming: bool,
    max_text: f32,
) -> El {
    let text_width: f32 = message
        .text
        .chars()
        .map(|ch| if ch.is_ascii() { 7.2 } else { 13.5 })
        .sum::<f32>()
        .clamp(40.0, max_text.max(60.0));
    let bubble_width = (text_width + 26.0).min(max_text);
    let fill = if message.user {
        k.c.bg_accent.alpha(0.24)
    } else {
        k.c.layer_01
    };
    let body = if message.error || message.user {
        text(message.text.clone())
            .font(FONT_UI)
            .color(k.c.text_base)
            .wrap()
    } else {
        Markdown::new(message.text.clone())
            .streaming(streaming)
            .selectable(true)
            .wrap_code(true)
            .render(&MarkdownStyle::neutral(dark))
    };
    col()
        .w(bubble_width)
        .max_w(max_text)
        .px(12.0)
        .py(8.0)
        .corners(if message.user {
            [16.0, 16.0, 6.0, 16.0]
        } else {
            [16.0, 16.0, 16.0, 6.0]
        })
        .fill(fill)
        .child(body)
}

fn activity_card(k: &Kit, s: &State) -> El {
    let mut card = col()
        .key("activity")
        .w_full()
        .padding(10.0)
        .gap(4.0)
        .radius(10.0)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .child(text("Activity").font(FONT_UI_SEMIBOLD).color(k.c.text_base));
    for item in &s.activity {
        let detail = if item.detail.is_empty() {
            String::from(if item.done { "done" } else { "running" })
        } else {
            item.detail.clone()
        };
        card = card.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(if item.done {
                    k.c.bg_accent
                } else {
                    k.c.text_muted
                }))
                .child(text(item.name.clone()).font(FONT_UI).color(k.c.text_base))
                .child(spacer())
                .child(text(detail).font(FONT_UI).color(k.c.text_muted)),
        );
    }
    card
}
