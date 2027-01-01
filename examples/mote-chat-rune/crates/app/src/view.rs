//! Hot-patchable mote chat shell, following the abus Rune chat visual language:
//! translucent acrylic surfaces, a floating title pill, a slide-in conversation
//! list, asymmetric chat bubbles, an expandable activity card, and a composer
//! that floats over the transcript.

use rune::{
    Color, Cx, El, Icon, ScrollSpec, Shadow, TextStyle, auto_grow, col, el, icon, oklch, oklcha,
    row, text, text_input,
};
use rune_kit::{Markdown, MarkdownStyle};

use crate::{ChatMessage, State, ToolActivity};

static SIDEBAR_ICON: Icon = Icon {
    name: "mote-sidebar",
    view: 16.0,
    body: r#"<rect x="2.2" y="2.8" width="11.6" height="10.4" rx="2.2" stroke="currentColor" stroke-width="1.3"/><path d="M6.4 2.8V13.2" stroke="currentColor" stroke-width="1.3"/>"#,
};

static REFRESH_ICON: Icon = Icon {
    name: "mote-refresh",
    view: 16.0,
    body: r#"<path d="M12.6 6.4A4.8 4.8 0 1 0 13 9.2" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><path d="M12.6 2.6V6.4H8.8" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static PLUS_ICON: Icon = Icon {
    name: "mote-plus",
    view: 16.0,
    body: r#"<path d="M8 3.5V12.5M3.5 8H12.5" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

static SEND_ICON: Icon = Icon {
    name: "mote-send",
    view: 16.0,
    body: r#"<path d="M8 13.2V3.6M4.3 7.1L8 3.4L11.7 7.1" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHEVRON_RIGHT_ICON: Icon = Icon {
    name: "mote-chevron-right",
    view: 16.0,
    body: r#"<path d="M6 3.5L10.5 8L6 12.5" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHEVRON_DOWN_ICON: Icon = Icon {
    name: "mote-chevron-down",
    view: 16.0,
    body: r#"<path d="M3.5 6L8 10.5L12.5 6" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    bg: Color,
    fg: Color,
    muted: Color,
    faint: Color,
    separator: Color,
    accent: Color,
    assistant: Color,
    on_accent: Color,
    dot_idle: Color,
    dot_busy: Color,
    error: Color,
    error_bg: Color,
    acrylic: Color,
    acrylic_rim: Color,
}

fn palette(dark: bool, solid: bool, acrylic: bool) -> Palette {
    let dark_alpha = if solid {
        1.0
    } else if acrylic {
        0.45
    } else {
        0.78
    };
    let light_alpha = if solid {
        1.0
    } else if acrylic {
        0.55
    } else {
        0.82
    };
    if dark {
        Palette {
            dark: true,
            bg: oklcha(0.20, 0.004, 270.0, dark_alpha),
            fg: oklch(0.96, 0.003, 270.0),
            muted: oklch(0.80, 0.004, 270.0),
            faint: oklch(0.66, 0.005, 270.0),
            separator: oklcha(1.0, 0.0, 0.0, 0.08),
            accent: oklch(0.62, 0.20, 255.0),
            assistant: Color::WHITE.alpha(0.10),
            on_accent: Color::WHITE,
            dot_idle: oklch(0.72, 0.17, 150.0),
            dot_busy: oklch(0.80, 0.15, 85.0),
            error: oklch(0.75, 0.16, 25.0),
            error_bg: oklcha(0.75, 0.16, 25.0, 0.14),
            acrylic: Color::WHITE.alpha(0.06),
            acrylic_rim: Color::WHITE.alpha(0.08),
        }
    } else {
        Palette {
            dark: false,
            bg: oklcha(0.985, 0.002, 270.0, light_alpha),
            fg: oklch(0.20, 0.006, 270.0),
            muted: oklch(0.45, 0.007, 270.0),
            faint: oklch(0.55, 0.006, 270.0),
            separator: oklcha(0.0, 0.0, 0.0, 0.08),
            accent: oklch(0.56, 0.20, 255.0),
            assistant: oklcha(0.0, 0.0, 0.0, 0.07),
            on_accent: Color::WHITE,
            dot_idle: oklch(0.62, 0.17, 150.0),
            dot_busy: oklch(0.72, 0.15, 85.0),
            error: oklch(0.55, 0.18, 25.0),
            error_bg: oklcha(0.55, 0.18, 25.0, 0.10),
            acrylic: Color::BLACK.alpha(0.04),
            acrylic_rim: Color::BLACK.alpha(0.06),
        }
    }
}

fn acrylic_card(el: El, p: &Palette, radius: f32, fill: Color) -> El {
    el.radius(radius)
        .fill(fill)
        .border(0.5, p.acrylic_rim)
        .box_shadow(Shadow {
            y: 4.0,
            blur: 16.0,
            spread: -6.0,
            color: Color::BLACK.alpha(if p.dark { 0.32 } else { 0.12 }),
            ..Shadow::default()
        })
}

fn ghost(label: &str, palette: &Palette, ink: Color) -> El {
    el().role("button")
        .label(label)
        .px(8.0)
        .py(3.0)
        .radius(6.0)
        .fill(palette.fg.alpha(0.0))
        .hover(palette.fg.alpha(0.06))
        .press_scale(0.96)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(12.0, 500.0))
                .color(ink),
        )
}

fn acrylic_button(key: &str, label: &str, size: f32, p: &Palette) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .size(size, size)
        .radius(size * 0.5)
        .center()
        .fill(p.acrylic)
        .border(0.5, p.acrylic_rim)
        .hover(if p.dark {
            Color::WHITE.alpha(0.14)
        } else {
            Color::BLACK.alpha(0.09)
        })
        .box_shadow(Shadow {
            y: 2.0,
            blur: 8.0,
            color: Color::BLACK.alpha(if p.dark { 0.30 } else { 0.12 }),
            ..Shadow::default()
        })
        .backdrop_blur(16.0)
        .press_scale(0.92)
}

fn titlebar_button(key: &str, label: &str, glyph: &'static Icon, size: f32, p: &Palette) -> El {
    acrylic_button(key, label, 30.0, p).child(icon(glyph, size).color(p.muted).a11y_hidden())
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let system_dark = cx.system_dark();
    let p = palette(system_dark, false, cx.window_backdrop().is_active());
    let [top, right, bottom, left] = cx.safe_area();
    let bottom_pad = bottom.max(cx.keyboard_inset());
    col()
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom_pad)
        .pl(left)
        .fill(p.bg)
        .child(chat_view(s, cx, &p))
}

fn chat_view(state: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let idle_title = state
        .sessions
        .iter()
        .find(|session| session.id == state.session)
        .map(|session| {
            if session.title.is_empty() {
                String::from("New chat")
            } else {
                session.title.clone()
            }
        })
        .unwrap_or_else(|| {
            if state.session.starts_with("chat-") || state.session.is_empty() {
                String::from("New chat")
            } else {
                state.session.clone()
            }
        });
    let (status_text, status_ink) = if state.status == "Ready" {
        (idle_title, p.fg.alpha(0.82))
    } else {
        (state.status.clone(), p.muted)
    };
    let title_pill = acrylic_card(
        row().h(38.0).px(14.0).center_y().child(
            text(status_text)
                .key("status")
                .font(TextStyle::new(12.0, 500.0))
                .color(status_ink),
        ),
        p,
        19.0,
        p.acrylic,
    )
    .backdrop_blur(16.0);
    let titlebar = row()
        .key("toolbar")
        .absolute(0.0, 0.0)
        .w_full()
        .px(12.0)
        .pt(6.0)
        .pb(2.0)
        .gap(8.0)
        .center_y()
        .child(row().w(68.0).child(
            titlebar_button("sidebar-toggle", "Chats", &SIDEBAR_ICON, 16.0, p).on_press(
                |state: &mut State| {
                    state.show_sidebar = !state.show_sidebar;
                },
            ),
        ))
        .child(el().grow(1.0))
        .child(title_pill)
        .child(el().grow(1.0))
        .child(
            row().w(68.0).gap(8.0).justify_end().child(
                titlebar_button("refresh", "Refresh sessions", &REFRESH_ICON, 14.0, p)
                    .on_press(|state: &mut State| crate::refresh_sessions(state, false)),
            ),
        );

    let (window_w, _) = cx.window_size();
    let sidebar_w = if state.show_sidebar { 236.0 } else { 0.0 };
    let max_text = (window_w - sidebar_w - 36.0 - 26.0).clamp(120.0, 500.0);
    let stamp = state
        .sessions
        .iter()
        .find(|session| session.id == state.session)
        .map(|session| day_label(session.updated_at))
        .unwrap_or_else(|| String::from("Today"));
    let mut log = col().w_full().px(18.0).pt(56.0).pb(0.0).gap(6.0);
    if !state.messages.is_empty() || state.running {
        log = log.child(
            row()
                .w_full()
                .center()
                .child(text(stamp).font(TextStyle::new(11.0, 500.0)).color(p.muted)),
        );
    }
    let last_message = state.messages.len().saturating_sub(1);
    let last_reply = state.messages.iter().rposition(|message| !message.user);
    for (index, message) in state.messages.iter().enumerate() {
        let streaming = state.running && state.stream_index == Some(index);
        let retry =
            !state.running && index == last_message && (message.error || Some(index) == last_reply);
        let show_actions = message.error || state.hovered == Some(index) || index == last_message;
        let copied = state
            .copied
            .is_some_and(|(copied_index, _)| copied_index == index);
        log = log.child(bubble(
            message,
            p,
            format!("msg-{index}"),
            streaming,
            index,
            show_actions,
            copied,
            retry,
            max_text,
        ));
    }
    if state.running && state.stream_index.is_none() {
        log = log.child(bubble(
            &ChatMessage {
                user: false,
                text: String::from("…"),
                error: false,
            },
            p,
            String::from("pending"),
            true,
            usize::MAX,
            false,
            false,
            false,
            max_text,
        ));
    }
    if !state.activity.is_empty() {
        log = log.child(activity_view(state, p));
    }
    log = log.child(el().h(96.0));

    let empty = state.messages.is_empty() && !state.running;
    let transcript = if empty {
        let detail = if state.status == "Ready" || state.status.starts_with("Connecting") {
            String::from("Your messages and replies will appear here.")
        } else {
            state.status.clone()
        };
        col()
            .key("transcript")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .gap(5.0)
            .child(
                text("Start a conversation")
                    .font(TextStyle::new(16.0, 600.0))
                    .color(p.fg),
            )
            .child(
                text(detail)
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.muted)
                    .wrap(),
            )
            .child(
                text("Enter sends · Shift+Enter adds a line · Chats toggles the sidebar")
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.faint),
            )
    } else {
        let log = log
            .scroll(ScrollSpec::stick_bottom())
            .key("transcript")
            .grow(1.0)
            .min_h(0.0);
        rune_theme_opencode::kit(p.dark)
            .scroll_bar(log)
            .grow(1.0)
            .min_h(0.0)
    };

    let composer_field = text_input(&state.draft, TextStyle::new(14.0, 400.0))
        .key("draft")
        .label("Message")
        .placeholder("Message mote…", p.muted)
        .color(p.fg)
        .caret_color(p.fg)
        .return_inserts_newline(false)
        .min_w(0.0)
        .px(12.0)
        .py(0.0)
        .fill(Color::TRANSPARENT)
        .reveal_caret_on_focus(true)
        .on_edit(|state: &mut State| &mut state.draft)
        .on_submit(|state: &mut State, _| crate::send_message(state));
    let composer_input = col().grow(1.0).min_w(0.0).child(
        col()
            .w_full()
            .radius(16.0)
            .clip_rounded(16.0)
            .fill(p.acrylic)
            .border(0.5, p.acrylic_rim)
            .backdrop_blur(18.0)
            .child(col().py(9.0).child(auto_grow(composer_field, 1, 5))),
    );

    let has_content = !state.draft.text.trim().is_empty();
    let send_ready = state.running || has_content;
    let ink = if send_ready {
        p.accent
    } else {
        p.accent.alpha(0.45)
    };
    let send_label = if state.running { "Stop" } else { "Send" };
    let mut send_button = acrylic_button("send", send_label, 30.0, p).child(if state.running {
        el().size(8.4, 8.4).radius(2.0).fill(ink)
    } else {
        icon(&SEND_ICON, 16.8).color(ink).a11y_hidden()
    });
    if state.running {
        send_button = send_button.on_press(|state: &mut State| crate::cancel_turn(state));
    } else if has_content {
        send_button = send_button.on_press(|state: &mut State| crate::send_message(state));
    }

    let composer_row = row()
        .w_full()
        .px(16.0)
        .pt(8.0)
        .pb(14.0)
        .gap(8.0)
        .center_y()
        .child(composer_input)
        .child(send_button);
    let shadow = Color::BLACK.alpha(if p.dark { 0.20 } else { 0.08 });
    let composer = col()
        .key("composer")
        .w_full()
        .gradient(shadow.alpha(0.0), shadow)
        .child(el().h(24.0))
        .child(composer_row);

    let panel = col()
        .w_full()
        .h_full()
        .corners([8.0, 8.0, 8.0, 8.0])
        .fill(p.bg);
    let overlay = col()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .justify_end()
        .child(composer);
    let main = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(transcript)
        .child(overlay)
        .child(titlebar);
    if state.show_sidebar {
        let list = row()
            .w(236.0)
            .h_full()
            .child(history_view(state, p))
            .child(el().w(0.5).h_full().fill(p.separator));
        panel.child(row().w_full().grow(1.0).min_h(0.0).child(list).child(main))
    } else {
        panel.child(main)
    }
}

#[allow(clippy::too_many_arguments)]
fn bubble(
    message: &ChatMessage,
    palette: &Palette,
    key: String,
    streaming: bool,
    index: usize,
    show_actions: bool,
    copied: bool,
    retry: bool,
    max_text: f32,
) -> El {
    let (fill, ink) = if message.user {
        (palette.accent, palette.on_accent)
    } else if message.error {
        (palette.error_bg, palette.error)
    } else {
        (palette.assistant, palette.fg)
    };
    let text_width: f32 = message
        .text
        .chars()
        .map(|ch| if ch.is_ascii() { 7.2 } else { 13.5 })
        .sum::<f32>()
        .clamp(40.0, max_text.max(60.0));
    let bubble_width = text_width + 26.0;
    let body = if message.user || message.error {
        text(message.text.clone())
            .font(TextStyle::new(14.0, 400.0).lh(19.0))
            .color(ink)
            .wrap()
    } else {
        Markdown::new(message.text.clone())
            .streaming(streaming)
            .selectable(true)
            .wrap_code(true)
            .render(&MarkdownStyle::neutral(palette.dark))
    };
    let mut block = col().gap(2.0).child(
        col()
            .w(bubble_width)
            .max_w(max_text)
            .px(13.0)
            .py(8.0)
            .corners(if message.user {
                [18.0, 18.0, 5.0, 18.0]
            } else {
                [18.0, 18.0, 18.0, 5.0]
            })
            .fill(fill)
            .child(body),
    );
    if show_actions && index != usize::MAX {
        let copy = message.text.clone();
        let mut actions = row().h(18.0).gap(6.0).center_y();
        if message.error {
            actions = actions.child(
                text("Failed")
                    .font(TextStyle::new(11.0, 600.0))
                    .color(palette.error),
            );
        }
        actions = actions.child(
            ghost(
                if copied { "Copied" } else { "Copy" },
                palette,
                if copied {
                    palette.accent
                } else {
                    palette.muted
                },
            )
            .key(format!("copy-{index}"))
            .on_press(move |state: &mut State, tx: &mut rune::Tx| {
                tx.copy(copy.clone());
                state.copied = Some((index, tx.clock() + 1.2));
                tx.wake_after(std::time::Duration::from_millis(1200));
            }),
        );
        if message.error {
            actions = actions.child(
                ghost("Dismiss", palette, palette.muted)
                    .key(format!("dismiss-{index}"))
                    .on_press(move |state: &mut State| crate::dismiss_error(state, index)),
            );
        }
        if retry {
            actions = actions.child(
                ghost(
                    if message.error { "Retry" } else { "Regenerate" },
                    palette,
                    palette.muted,
                )
                .key(format!("retry-{index}"))
                .on_press(|state: &mut State| crate::retry_last(state)),
            );
        }
        block = block.child(if message.user {
            row().h(18.0).pr(4.0).justify_end().child(actions)
        } else {
            row().h(18.0).pl(4.0).justify_start().child(actions)
        });
    } else {
        block = block.child(el().h(18.0));
    }
    let line = if message.user {
        row().w_full().justify_end().child(block)
    } else {
        row().w_full().justify_start().child(block)
    };
    line.key(key)
        .on_hover_change(move |state: &mut State, inside: bool, _: &mut rune::Tx| {
            if inside {
                state.hovered = Some(index);
            } else if state.hovered == Some(index) {
                state.hovered = None;
            }
        })
}

fn tool_section(tool: &ToolActivity, p: &Palette) -> El {
    let (color, label) = if tool.done {
        (p.dot_idle, "done")
    } else {
        (p.dot_busy, "running")
    };
    let mut block = col().w_full().min_w(0.0).gap(1.0).child(
        row()
            .gap(6.0)
            .center_y()
            .child(el().size(6.0, 6.0).radius(3.0).fill(color))
            .child(
                text(tool.name.clone())
                    .font(TextStyle::new(12.0, 600.0))
                    .color(p.fg.alpha(0.78)),
            )
            .child(text(label).font(TextStyle::new(12.0, 400.0)).color(p.faint)),
    );
    if !tool.detail.is_empty() {
        block = block.child(
            col().w_full().min_w(0.0).pl(12.0).child(
                text(tool.detail.clone())
                    .font(TextStyle::new(11.0, 400.0).mono().lh(16.0))
                    .color(p.faint)
                    .wrap(),
            ),
        );
    }
    block
}

fn activity_view(state: &State, p: &Palette) -> El {
    let count = state.activity.len();
    let running = state.activity.iter().filter(|item| !item.done).count();
    let (summary, dot) = if running > 0 {
        let summary = if count > 1 {
            format!("Working… · {count} steps")
        } else {
            String::from("Working…")
        };
        (summary, p.dot_busy)
    } else if count == 1 {
        (String::from("1 step completed"), p.dot_idle)
    } else {
        (format!("{count} steps completed"), p.dot_idle)
    };
    let header = row()
        .w_full()
        .h(22.0)
        .px(4.0)
        .radius(7.0)
        .gap(6.0)
        .center_y()
        .hover(p.fg.alpha(0.06))
        .role("button")
        .label(if state.activity_expanded {
            "Hide tool details"
        } else {
            "Show tool details"
        })
        .help(if state.activity_expanded {
            "Hide tool details"
        } else {
            "Show tool details"
        })
        .on_press(|state: &mut State| {
            state.activity_expanded = !state.activity_expanded;
        })
        .child(el().size(6.0, 6.0).radius(3.0).fill(dot))
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(summary)
                    .font(TextStyle::new(12.0, 600.0))
                    .color(p.fg.alpha(0.82))
                    .truncate(),
            ),
        )
        .child(
            icon(
                if state.activity_expanded {
                    &CHEVRON_DOWN_ICON
                } else {
                    &CHEVRON_RIGHT_ICON
                },
                11.0,
            )
            .color(p.muted)
            .a11y_hidden(),
        );
    let mut card = acrylic_card(
        col().w_full().px(8.0).py(5.0).gap(6.0).child(header),
        p,
        14.0,
        p.acrylic,
    )
    .backdrop_blur(12.0)
    .key("activity");
    if !state.activity_expanded {
        return card;
    }
    card = card.child(el().w_full().h(0.5).fill(p.separator));
    let mut content = col().w_full().min_w(0.0).gap(6.0);
    for tool in &state.activity {
        content = content.child(tool_section(tool, p));
    }
    let content = content
        .scroll(ScrollSpec::stick_bottom())
        .key("activity-scroll")
        .max_h(200.0)
        .min_h(0.0)
        .scroll_edge_fade(12.0);
    card.child(
        rune_theme_opencode::kit(p.dark)
            .scroll_bar(content)
            .min_h(0.0),
    )
}

fn history_view(state: &State, p: &Palette) -> El {
    let new_chat_button = acrylic_button("new-chat", "New chat", 30.0, p)
        .child(icon(&PLUS_ICON, 15.0).color(p.fg.alpha(0.78)).a11y_hidden())
        .on_press(|state: &mut State| crate::new_chat(state))
        .absolute(196.0, 8.0);

    let search = text_input(&state.history_search, TextStyle::new(12.0, 400.0))
        .label("Search chats")
        .single_line()
        .reveal_caret_on_focus(true)
        .placeholder("Search…", p.muted)
        .color(p.fg)
        .caret_color(p.fg)
        .grow(1.0)
        .min_w(0.0)
        .px(2.0)
        .py(4.0)
        .fill(p.fg.alpha(0.0))
        .on_edit(|state: &mut State| &mut state.history_search);
    let search_card = acrylic_card(
        row()
            .w(178.0)
            .h(30.0)
            .pl(12.0)
            .pr(12.0)
            .center_y()
            .child(search),
        p,
        19.0,
        p.acrylic,
    )
    .backdrop_blur(16.0)
    .absolute(10.0, 8.0);

    let query = state.history_search.text.trim().to_lowercase();
    let mut visible: Vec<&crate::bridge::SessionInfo> = state
        .sessions
        .iter()
        .filter(|session| {
            query.is_empty()
                || session.title.to_lowercase().contains(&query)
                || session.id.to_lowercase().contains(&query)
        })
        .collect();
    visible.sort_by_key(|a| std::cmp::Reverse(a.updated_at));

    let mut list = col().w_full().px(8.0).pt(46.0).pb(6.0).gap(2.0);
    if visible.is_empty() {
        let message = if state.sessions.is_empty() {
            "No conversations yet"
        } else {
            "No matching chats"
        };
        list = list.child(
            row().w_full().px(8.0).py(10.0).child(
                text(message)
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.faint),
            ),
        );
    }
    for session in visible {
        list = list.child(session_row(
            session,
            session.id == state.session,
            state.hovered_session.as_deref() == Some(session.id.as_str()),
            p,
        ));
    }
    let list = list
        .scroll(ScrollSpec::default())
        .key("history")
        .grow(1.0)
        .min_h(0.0);

    col()
        .key("sidebar")
        .w(236.0)
        .h_full()
        .fill(p.fg.alpha(0.03))
        .child(list)
        .child(search_card)
        .child(new_chat_button)
        .child(el().w_full().h(0.5).fill(p.separator))
}

fn session_row(
    session: &crate::bridge::SessionInfo,
    active: bool,
    hovered: bool,
    p: &Palette,
) -> El {
    let open_id = session.id.clone();
    let hover_id = session.id.clone();
    let title = if session.title.is_empty() {
        String::from("New chat")
    } else {
        session.title.clone()
    };
    let subtitle = if session.updated_at == 0 {
        format!("{} messages", session.message_count)
    } else {
        when(session.updated_at)
    };
    row()
        .w_full()
        .key(format!("session-{}", session.id))
        .radius(8.0)
        .gap(2.0)
        .pr(4.0)
        .center_y()
        .fill(if active {
            p.accent.alpha(0.16)
        } else {
            p.fg.alpha(0.0)
        })
        .hover(p.fg.alpha(0.05))
        .on_hover_change(move |state: &mut State, inside: bool, _: &mut rune::Tx| {
            if inside {
                state.hovered_session = Some(hover_id.clone());
            } else if state.hovered_session.as_deref() == Some(hover_id.as_str()) {
                state.hovered_session = None;
            }
        })
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .px(8.0)
                .py(7.0)
                .on_press(move |state: &mut State| crate::select_session(state, &open_id))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .font(TextStyle::new(13.0, if active { 600.0 } else { 500.0 }))
                                .color(if active { p.fg } else { p.muted })
                                .truncate(),
                        )
                        .child(
                            text(subtitle)
                                .font(TextStyle::new(11.0, 400.0))
                                .color(p.faint)
                                .truncate(),
                        ),
                ),
        )
        .child(el().shrink().size(4.0, 4.0).radius(2.0).fill(if hovered {
            p.accent
        } else {
            Color::TRANSPARENT
        }))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn when(updated: u64) -> String {
    let delta = now_ms().saturating_sub(updated);
    if delta < 60_000 {
        String::from("Just now")
    } else if delta < 3_600_000 {
        format!("{} min ago", delta / 60_000)
    } else if delta < 86_400_000 {
        format!("{} h ago", delta / 3_600_000)
    } else if delta < 7 * 86_400_000 {
        format!("{} d ago", delta / 86_400_000)
    } else {
        date_string(updated / 1_000)
    }
}

fn day_label(updated: u64) -> String {
    if updated == 0 {
        return String::from("Today");
    }
    let now = now_ms();
    let today = now / 86_400_000;
    let day = updated / 86_400_000;
    match today.saturating_sub(day) {
        0 => String::from("Today"),
        1 => String::from("Yesterday"),
        _ => date_string(updated / 1_000),
    }
}

fn date_string(secs: u64) -> String {
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}
