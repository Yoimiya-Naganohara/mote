//! Hot-patchable mote chat shell, following the abus Rune chat visual language:
//! translucent acrylic surfaces, a floating title pill, a slide-in conversation
//! list, asymmetric chat bubbles, an expandable activity card, and a composer
//! that floats over the transcript.

use rune::{
    Color, Cx, El, FileDialogOptions, Icon, ScrollSpec, Shadow, SurfaceFit, TextStyle, auto_grow,
    col, el, icon, oklch, oklcha, row, text, text_input,
};
use rune_kit::{Markdown, MarkdownStyle};

use crate::{
    Accent, ApiType, ChatMessage, SETTINGS_SEARCH, SettingsPage, State, ThemeMode, ToolActivity,
};

static SIDEBAR_ICON: Icon = Icon {
    name: "mote-sidebar",
    view: 16.0,
    body: r#"<rect x="2.2" y="2.8" width="11.6" height="10.4" rx="2.2" stroke="currentColor" stroke-width="1.3"/><path d="M6.4 2.8V13.2" stroke="currentColor" stroke-width="1.3"/>"#,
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

static IMAGE_ICON: Icon = Icon {
    name: "mote-image",
    view: 16.0,
    body: r#"<rect x="2.4" y="3.2" width="11.2" height="9.6" rx="1.8" stroke="currentColor" stroke-width="1.3" fill="none"/><circle cx="6" cy="6.6" r="1.1" fill="currentColor"/><path d="M3.2 11.4L6.7 8.4L8.9 10.2L10.7 8.8L12.8 11.4" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/>"#,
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

static SETTINGS_ICON: Icon = Icon {
    name: "mote-settings",
    view: 16.0,
    body: r#"<path d="M2.5 4H13.5M2.5 8H13.5M2.5 12H13.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="10" cy="4" r="1.5" fill="currentColor"/><circle cx="5.5" cy="8" r="1.5" fill="currentColor"/><circle cx="9" cy="12" r="1.5" fill="currentColor"/>"#,
};

static BACK_ICON: Icon = Icon {
    name: "mote-back",
    view: 16.0,
    body: r#"<path d="M9.8 3.2L5 8l4.8 4.8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static SEARCH_ICON: Icon = Icon {
    name: "mote-search",
    view: 16.0,
    body: r#"<circle cx="7" cy="7" r="4.2" stroke="currentColor" stroke-width="1.2"/><path d="M10.2 10.2L13.5 13.5" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static CHAT_ICON: Icon = Icon {
    name: "mote-chat-bubble",
    view: 16.0,
    body: r#"<path d="M3 3.5h10a1.5 1.5 0 0 1 1.5 1.5v5A1.5 1.5 0 0 1 13 11.5H7l-3.5 2.5v-2.5A1.5 1.5 0 0 1 1.5 10V5A1.5 1.5 0 0 1 3 3.5z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round"/>"#,
};

static API_ICON: Icon = Icon {
    name: "mote-api",
    view: 16.0,
    body: r#"<circle cx="5.5" cy="8" r="2.3" stroke="currentColor" stroke-width="1.2"/><path d="M7.8 8H14M11.2 8v2.4M13 8v1.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static LINK_ICON: Icon = Icon {
    name: "mote-link",
    view: 16.0,
    body: r#"<path d="M6.5 9.5l3-3M5.2 7.2l-1-1a2.2 2.2 0 0 1 3.1-3.1l1 1M10.8 8.8l1 1a2.2 2.2 0 0 1-3.1 3.1l-1-1" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

static INFO_ICON: Icon = Icon {
    name: "mote-info",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.7" stroke="currentColor" stroke-width="1.2"/><path d="M8 7.2v3.4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="5.2" r=".8" fill="currentColor"/>"#,
};

static EDIT_ICON: Icon = Icon {
    name: "mote-edit",
    view: 16.0,
    body: r#"<path d="M10.7 2.8l2.5 2.5-7.3 7.3-3.1.6.6-3.1z" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round"/><path d="M9.2 4.3l2.5 2.5" stroke="currentColor" stroke-width="1.3"/>"#,
};

static CLOSE_ICON: Icon = Icon {
    name: "mote-close",
    view: 16.0,
    body: r#"<path d="M4.6 4.6L11.4 11.4M11.4 4.6L4.6 11.4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>"#,
};

#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    bg: Color,
    surface: Color,
    fg: Color,
    muted: Color,
    faint: Color,
    separator: Color,
    accent: Color,
    assistant: Color,
    on_accent: Color,
    dot_busy: Color,
    error: Color,
    error_bg: Color,
    acrylic: Color,
    acrylic_rim: Color,
}

impl Palette {
    fn layer1(self) -> Color {
        if self.dark {
            Color::WHITE.alpha(0.04)
        } else {
            Color::BLACK.alpha(0.035)
        }
    }

    fn layer2(self) -> Color {
        if self.dark {
            Color::WHITE.alpha(0.06)
        } else {
            Color::BLACK.alpha(0.055)
        }
    }

    fn layer3(self) -> Color {
        if self.dark {
            Color::WHITE.alpha(0.10)
        } else {
            Color::BLACK.alpha(0.09)
        }
    }

    fn border_base(self) -> Color {
        if self.dark {
            Color::WHITE.alpha(0.08)
        } else {
            Color::BLACK.alpha(0.08)
        }
    }

    fn border_muted(self) -> Color {
        if self.dark {
            Color::WHITE.alpha(0.06)
        } else {
            Color::BLACK.alpha(0.06)
        }
    }

    fn sidebar_bg(self) -> Color {
        if self.dark {
            Color::WHITE.alpha(0.035)
        } else {
            Color::BLACK.alpha(0.035)
        }
    }
}

fn palette(dark: bool, solid: bool, acrylic: bool, accent_mode: Accent) -> Palette {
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
            surface: oklch(0.20, 0.004, 270.0),
            fg: oklch(0.96, 0.003, 270.0),
            muted: oklch(0.80, 0.004, 270.0),
            faint: oklch(0.66, 0.005, 270.0),
            separator: oklcha(1.0, 0.0, 0.0, 0.08),
            accent: accent_mode.color(true),
            assistant: Color::WHITE.alpha(0.10),
            on_accent: Color::WHITE,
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
            surface: oklch(0.985, 0.002, 270.0),
            fg: oklch(0.20, 0.006, 270.0),
            muted: oklch(0.45, 0.007, 270.0),
            faint: oklch(0.55, 0.006, 270.0),
            separator: oklcha(0.0, 0.0, 0.0, 0.08),
            accent: accent_mode.color(false),
            assistant: oklcha(0.0, 0.0, 0.0, 0.07),
            on_accent: Color::WHITE,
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
    let p = palette(
        s.settings.dark(system_dark),
        s.settings.solid(),
        cx.window_backdrop().is_active(),
        s.settings.accent,
    );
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
        .on_paste_content(|state: &mut State, content: &rune::ClipboardContent, _| {
            let _ = crate::paste_attachments(state, content);
        })
        .on_drop_files(|state: &mut State, files, _| crate::attach_files(state, files))
        .child(chat_view(s, cx, &p))
}

fn chat_view(state: &State, cx: &mut Cx<State>, p: &Palette) -> El {
    let chrome = cx.chrome_insets();
    let (window_w, _) = cx.window_size();
    let sidebar_w = if state.show_sidebar { 272.0 } else { 0.0 };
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
    let pill_max = ((window_w - sidebar_w) * 0.48).clamp(80.0, 460.0);
    let title_pill = acrylic_card(
        row().max_w(pill_max).h(30.0).px(12.0).center_y().child(
            text(status_text)
                .key("status")
                .font(TextStyle::new(12.0, 500.0).lh(30.0))
                .color(status_ink)
                .truncate(),
        ),
        p,
        15.0,
        p.acrylic,
    )
    .backdrop_blur(16.0);
    let titlebar = row()
        .key("toolbar")
        .absolute(0.0, 0.0)
        .w_full()
        .h(48.0)
        .pl(12.0 + chrome.leading)
        .pr(12.0 + chrome.trailing)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .window_drag()
        .child(
            titlebar_button("sidebar-toggle", "Chats", &SIDEBAR_ICON, 16.0, p).on_press(
                |state: &mut State| {
                    state.show_sidebar = !state.show_sidebar;
                },
            ),
        )
        .child(title_pill)
        .child(el().grow(1.0))
        .child(
            titlebar_button("settings", "Settings", &SETTINGS_ICON, 15.0, p)
                .on_press(|state: &mut State| crate::toggle_settings(state)),
        );

    let max_text = (window_w - sidebar_w - 36.0 - 26.0).clamp(120.0, 500.0);
    let max_reply = (window_w - sidebar_w - 36.0).clamp(120.0, 780.0);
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
    let mut activity_placed = false;
    for (index, message) in state.messages.iter().enumerate() {
        if Some(index) == last_reply && !state.activity.is_empty() {
            log = log.child(activity_view(state, p));
            activity_placed = true;
        }
        let streaming = state.running && state.stream_index == Some(index);
        let retry =
            !state.running && index == last_message && (message.error || Some(index) == last_reply);
        let show_actions = !streaming
            && !(state.running && index == last_message && !message.user)
            && (message.error || state.hovered == Some(index) || index == last_message);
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
            max_reply,
        ));
    }
    if state.running && state.stream_index.is_none() {
        log = log.child(bubble(
            &ChatMessage {
                user: false,
                text: String::from("…"),
                media: Vec::new(),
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
            max_reply,
        ));
    }
    if !state.activity.is_empty() && !activity_placed {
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
                text(format!(
                    "{} · {} · Settings for theme and accent",
                    if state.settings.enter_sends {
                        "Enter sends"
                    } else {
                        "Enter adds a line"
                    },
                    if state.settings.enter_sends {
                        "Shift+Enter adds a line"
                    } else {
                        "Ctrl+Enter sends"
                    },
                ))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.faint),
            )
    } else {
        let log = log
            .scroll(if state.settings.follow {
                ScrollSpec::stick_bottom()
            } else {
                ScrollSpec::default()
            })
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
        .return_inserts_newline(!state.settings.enter_sends)
        .min_w(0.0)
        .px(12.0)
        .py(0.0)
        .fill(Color::TRANSPARENT)
        .reveal_caret_on_focus(true)
        .on_edit(|state: &mut State| &mut state.draft)
        .on_input_paste(|state: &mut State, content, _| crate::paste_attachments(state, content))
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

    let has_content = !state.draft.text.trim().is_empty() || !state.pending_media.is_empty();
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

    let mut attach_button = acrylic_button("attach", "Attach image", 30.0, p).child(
        icon(&IMAGE_ICON, 15.6)
            .color(if state.running {
                p.muted.alpha(0.45)
            } else {
                p.muted
            })
            .a11y_hidden(),
    );
    if !state.running {
        attach_button = attach_button.on_press(|_: &mut State, tx: &mut rune::Tx| {
            let options = FileDialogOptions::new()
                .add_to_recent(false)
                .filter("Images", &["png", "jpg", "jpeg", "gif", "webp"]);
            tx.open_files(options, |state: &mut State, result, _| {
                crate::attachment_picked(state, result);
            });
        });
    }

    let composer_row = row()
        .w_full()
        .px(16.0)
        .pt(8.0)
        .pb(14.0)
        .gap(8.0)
        .center_y()
        .child(attach_button)
        .child(composer_input)
        .child(send_button);
    let shadow = Color::BLACK.alpha(if p.dark { 0.20 } else { 0.08 });
    let composer = col()
        .key("composer")
        .w_full()
        .gradient(shadow.alpha(0.0), shadow)
        .child(el().h(24.0))
        .child(pending_media_view(state, p, max_text))
        .child(composer_row);

    let panel = col()
        .w_full()
        .h_full()
        .corners([8.0, 8.0, 8.0, 8.0])
        .fill(p.bg);
    let mut overlay = col().absolute(0.0, 0.0).w_full().h_full().justify_end();
    if !state.settings.follow && !empty {
        overlay = overlay.child(
            row().w_full().pr(18.0).pb(4.0).justify_end().child(
                ghost("Jump to latest", p, p.muted)
                    .key("jump-latest")
                    .fill(p.fg.alpha(0.06))
                    .on_press(|_: &mut State, tx: &mut rune::Tx| {
                        tx.scroll_to_bottom("transcript");
                    }),
            ),
        );
    }
    let overlay = overlay.child(composer);
    let main = if state.settings_open {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(settings_page(state, p, window_w < 800.0))
    } else {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(transcript)
            .child(overlay)
            .child(titlebar)
    };
    if state.show_sidebar {
        let list = row()
            .w(272.0)
            .h_full()
            .child(history_view(state, p))
            .child(el().w(0.5).h_full().fill(p.separator));
        panel.child(row().w_full().grow(1.0).min_h(0.0).child(list).child(main))
    } else {
        panel.child(main)
    }
}

fn pending_media_view(state: &State, p: &Palette, _max_width: f32) -> El {
    if state.pending_media.is_empty() {
        return el();
    }
    let mut strip = row()
        .key("pending-media")
        .w_full()
        .px(16.0)
        .pb(4.0)
        .gap(8.0);
    for (index, media) in state.pending_media.iter().enumerate() {
        let mut tile = col().gap(2.0).min_w(0.0);
        if let Some((pixels, _, _)) = crate::image_preview(media) {
            tile = tile.child(
                el().key(format!("pending-image-{index}"))
                    .size(56.0, 56.0)
                    .radius(10.0)
                    .clip_rounded(10.0)
                    .pixels_fit(&pixels, SurfaceFit::Fill),
            );
        } else {
            tile = tile.child(
                col()
                    .w(56.0)
                    .h(56.0)
                    .center()
                    .radius(10.0)
                    .fill(p.error_bg)
                    .child(
                        text(String::from("Image"))
                            .font(TextStyle::new(10.5, 500.0))
                            .color(p.error),
                    ),
            );
        }
        let label: String = if media.name.is_empty() {
            String::from("image")
        } else {
            media.name.chars().take(14).collect()
        };
        let remove_index = index;
        tile = tile.child(
            row()
                .w(56.0)
                .gap(2.0)
                .center_y()
                .child(
                    text(label)
                        .font(TextStyle::new(10.5, 400.0))
                        .color(p.muted)
                        .truncate(),
                )
                .child(
                    ghost("×", p, p.muted)
                        .key(format!("remove-image-{index}"))
                        .px(4.0)
                        .py(0.0)
                        .on_press(move |state: &mut State| {
                            if remove_index < state.pending_media.len() {
                                state.pending_media.remove(remove_index);
                            }
                        }),
                ),
        );
        strip = strip.child(tile);
    }
    strip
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
    max_reply: f32,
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
    let image_box = 236.0f32.min((max_text - 30.0).max(72.0));
    let has_media = !message.media.is_empty();
    let bubble_width = if has_media {
        (text_width + 26.0).max(image_box + 26.0)
    } else {
        text_width + 26.0
    };
    let body = if message.user {
        let mut content = col().w_full().min_w(0.0).gap(6.0);
        for (media_index, media) in message.media.iter().enumerate() {
            let media_key = format!("{key}-media-{media_index}");
            if media.kind == "image" {
                if let Some((pixels, width, height)) = crate::image_preview(media) {
                    let scale = (image_box / width.max(1) as f32)
                        .min(image_box / height.max(1) as f32)
                        .min(1.0);
                    let draw_w = (width as f32 * scale).max(1.0);
                    let draw_h = (height as f32 * scale).max(1.0);
                    content = content.child(
                        el().key(media_key)
                            .w(draw_w)
                            .h(draw_h)
                            .radius(12.0)
                            .clip_rounded(12.0)
                            .pixels(&pixels),
                    );
                } else {
                    content = content.child(
                        col()
                            .key(media_key)
                            .w_full()
                            .px(10.0)
                            .py(8.0)
                            .radius(10.0)
                            .fill(palette.on_accent.alpha(0.14))
                            .child(
                                text(format!(
                                    "Image unavailable{}",
                                    if media.name.is_empty() {
                                        String::new()
                                    } else {
                                        format!(": {}", media.name)
                                    }
                                ))
                                .font(TextStyle::new(12.0, 400.0))
                                .color(palette.on_accent.alpha(0.88))
                                .wrap(),
                            ),
                    );
                }
            } else {
                let label = if media.name.is_empty() {
                    media.kind.clone()
                } else {
                    format!("{}: {}", media.kind, media.name)
                };
                content = content.child(
                    col()
                        .w_full()
                        .px(10.0)
                        .py(8.0)
                        .radius(10.0)
                        .fill(palette.on_accent.alpha(0.14))
                        .child(
                            text(label)
                                .font(TextStyle::new(12.0, 500.0))
                                .color(palette.on_accent)
                                .wrap(),
                        ),
                );
            }
        }
        if !message.text.is_empty() {
            content = content.child(
                text(message.text.clone())
                    .font(TextStyle::new(14.0, 400.0).lh(20.0))
                    .color(ink)
                    .wrap(),
            );
        }
        content
    } else if message.error {
        text(message.text.clone())
            .font(TextStyle::new(14.0, 400.0).lh(20.0))
            .color(ink)
            .wrap()
    } else {
        Markdown::new(message.text.clone())
            .streaming(streaming)
            .selectable(true)
            .wrap_code(true)
            .render(&MarkdownStyle::neutral(palette.dark))
    };
    let mut block = col().gap(2.0);
    if message.user || message.error {
        let mut shell = col()
            .w(bubble_width)
            .max_w(max_text)
            .px(if message.user { 13.0 } else { 12.0 })
            .py(8.0)
            .corners(if message.user {
                [18.0, 18.0, 5.0, 18.0]
            } else {
                [14.0, 14.0, 14.0, 14.0]
            })
            .fill(fill);
        if message.error {
            shell = shell.border(0.5, palette.error.alpha(0.30));
        }
        block = block.child(shell.child(body));
    } else {
        block = block
            .w_full()
            .max_w(max_reply)
            .child(col().w_full().max_w(max_reply).px(2.0).py(2.0).child(body));
    }
    if show_actions && index != usize::MAX {
        let copy = message.text.clone();
        let mut actions = row().h(20.0).gap(4.0).center_y();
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
            row().h(20.0).pr(4.0).justify_end().child(actions)
        } else {
            row().h(20.0).pl(4.0).justify_start().child(actions)
        });
    } else {
        block = block.child(el().h(20.0));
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

fn tool_label(name: &str) -> String {
    match name.to_lowercase().as_str() {
        "read_file" | "read" => String::from("Read"),
        "grep" => String::from("Grep"),
        "shell" => String::from("Shell"),
        "analyze" => String::from("Analyze"),
        "generate" => String::from("Generate"),
        "" => String::from("Tool"),
        _ => name.to_owned(),
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else if word == "search" {
        format!("{n} searches")
    } else {
        format!("{n} {word}s")
    }
}

fn activity_summary(activity: &[ToolActivity], p: &Palette) -> El {
    let mut reads = 0;
    let mut searches = 0;
    let mut runs = 0;
    let mut other = 0;
    for tool in activity {
        let key = format!("{} {}", tool.name, tool_label(&tool.name)).to_lowercase();
        if key.contains("read") || key.contains("file") {
            reads += 1;
        } else if key.contains("grep")
            || key.contains("search")
            || key.contains("glob")
            || key.contains("list")
        {
            searches += 1;
        } else if key.contains("shell") || key.contains("exec") || key.contains("command") {
            runs += 1;
        } else {
            other += 1;
        }
    }
    let mut tokens: Vec<(String, Color)> = Vec::new();
    let pair = |verb: &str, object: String, tokens: &mut Vec<(String, Color)>| {
        tokens.push((verb.to_owned(), p.muted));
        tokens.push((object, p.fg));
    };
    if runs > 0 {
        pair("Ran", plural(runs, "command"), &mut tokens);
        let mut groups: Vec<Vec<(String, Color)>> = Vec::new();
        if reads > 0 {
            groups.push(vec![
                (String::from("Read"), p.muted),
                (plural(reads, "file"), p.fg),
            ]);
        }
        if searches > 0 {
            groups.push(vec![(plural(searches, "search"), p.fg)]);
        }
        if other > 0 {
            groups.push(vec![
                (String::from("Used"), p.muted),
                (plural(other, "tool"), p.fg),
            ]);
        }
        if !groups.is_empty() {
            tokens.push((String::from("·"), p.muted));
            for (index, group) in groups.into_iter().enumerate() {
                if index > 0 {
                    tokens.push((String::from(","), p.muted));
                }
                tokens.extend(group);
            }
        }
    } else if reads > 0 {
        pair("Read", plural(reads, "file"), &mut tokens);
        let mut groups: Vec<Vec<(String, Color)>> = Vec::new();
        if searches > 0 {
            groups.push(vec![(plural(searches, "search"), p.fg)]);
        }
        if other > 0 {
            groups.push(vec![
                (String::from("Used"), p.muted),
                (plural(other, "tool"), p.fg),
            ]);
        }
        for (index, group) in groups.into_iter().enumerate() {
            if index > 0 {
                tokens.push((String::from(","), p.muted));
            }
            tokens.extend(group);
        }
    } else if searches > 0 {
        pair("Explored", plural(searches, "search"), &mut tokens);
        if other > 0 {
            tokens.push((String::from("·"), p.muted));
            pair("Used", plural(other, "tool"), &mut tokens);
        }
    } else {
        pair(
            "Used",
            plural(other.max(activity.len().max(1)), "tool"),
            &mut tokens,
        );
    }
    let mut summary = row().gap(4.0).min_w(0.0).center_y();
    for (label_text, color) in tokens {
        summary = summary.child(
            text(label_text)
                .font(TextStyle::new(13.0, 440.0).lh(16.0))
                .color(color),
        );
    }
    summary
}

fn tool_section(tool: &ToolActivity, p: &Palette, index: usize) -> El {
    let label = tool_label(&tool.name);
    let (target, result) = if let Some(rest) = tool.detail.strip_prefix("done: ") {
        (String::new(), rest.to_owned())
    } else {
        (
            tool.detail
                .strip_prefix("args: ")
                .unwrap_or(&tool.detail)
                .to_owned(),
            String::new(),
        )
    };
    let key = format!("{} {}", tool.name, label).to_lowercase();
    let code = key.contains("shell")
        || key.contains("exec")
        || key.contains("command")
        || key.contains("generate");
    let mut row_el = row()
        .key(format!("tool-{index}"))
        .w_full()
        .min_h(28.0)
        .gap(6.0)
        .center_y()
        .child(
            text(label)
                .font(TextStyle::new(13.0, 440.0).lh(16.0))
                .color(p.muted),
        );
    if !target.is_empty() {
        let style = if code {
            TextStyle::new(13.0, 440.0).mono().lh(20.0)
        } else {
            TextStyle::new(13.0, 440.0).lh(16.0)
        };
        row_el = row_el.child(text(target).font(style).color(p.fg).truncate());
    }
    if !result.is_empty() {
        row_el = row_el
            .child(
                el().shrink()
                    .size(6.0, 6.0)
                    .center()
                    .child(el().size(2.25, 2.25).radius(1.125).fill(p.faint)),
            )
            .child(
                text(result)
                    .font(TextStyle::new(13.0, 440.0).lh(16.0))
                    .color(p.muted)
                    .truncate(),
            );
    }
    row_el
}

fn activity_view(state: &State, p: &Palette) -> El {
    let header = row()
        .w_full()
        .min_h(28.0)
        .gap(4.0)
        .center_y()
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
        .child(activity_summary(&state.activity, p))
        .child(
            el().w(16.0).h(24.0).center().child(
                icon(
                    if state.activity_expanded {
                        &CHEVRON_DOWN_ICON
                    } else {
                        &CHEVRON_RIGHT_ICON
                    },
                    16.0,
                )
                .color(p.muted)
                .a11y_hidden(),
            ),
        );
    let card = col().key("activity").w_full().gap(0.0).child(header);
    if !state.activity_expanded {
        return card;
    }
    let mut content = col().grow(1.0).min_w(0.0).py(2.0).pl(12.0);
    for (index, tool) in state.activity.iter().enumerate() {
        content = content.child(tool_section(tool, p, index));
    }
    let content = content
        .scroll(ScrollSpec::default())
        .key("activity-scroll")
        .grow(1.0)
        .min_w(0.0)
        .max_h(220.0)
        .min_h(0.0)
        .scroll_edge_fade(12.0);
    card.child(
        row()
            .w_full()
            .ml(7.0)
            .mb(3.0)
            .child(el().w(2.0).fill(p.border_muted()))
            .child(
                rune_theme_opencode::kit(p.dark)
                    .scroll_bar(content)
                    .grow(1.0)
                    .min_w(0.0)
                    .min_h(0.0),
            ),
    )
}

fn settings_page(state: &State, p: &Palette, compact: bool) -> El {
    let nav = settings_nav(state, p, compact);
    let content = settings_content(state, p, compact);
    let layout = if compact {
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .px(16.0)
            .child(nav)
            .child(content)
    } else {
        row().w_full().h_full().min_h(0.0).justify_center().child(
            row()
                .w_full()
                .max_w(1056.0)
                .h_full()
                .min_h(0.0)
                .px(24.0)
                .child(nav)
                .child(content),
        )
    };
    col()
        .key("settings-page")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(layout)
}

fn settings_nav(state: &State, p: &Palette, compact: bool) -> El {
    let back = row()
        .key("settings-back")
        .role("button")
        .label("Back to chat")
        .help("Back to chat")
        .shrink()
        .h(28.0)
        .px(6.0)
        .mb(if compact { 4.0 } else { 2.0 })
        .radius(6.0)
        .gap(8.0)
        .center_y()
        .hover(p.layer1())
        .press_scale(0.98)
        .on_press(|state: &mut State| crate::close_settings(state))
        .child(icon(&BACK_ICON, 16.0).color(p.muted).a11y_hidden())
        .child(
            text("Back to chat")
                .font(TextStyle::new(13.0, 440.0).lh(16.0))
                .color(p.muted),
        );

    let search = row()
        .w_full()
        .h(28.0)
        .pr(8.0)
        .gap(6.0)
        .radius(6.0)
        .fill(p.fg.alpha(0.0))
        .border(1.0, Color::TRANSPARENT)
        .hover(p.layer1())
        .center_y()
        .child(
            icon(&SEARCH_ICON, 16.0)
                .color(p.muted)
                .ml(6.0)
                .a11y_hidden(),
        )
        .child(
            text_input(&state.settings_search, TextStyle::new(13.0, 440.0).lh(16.0))
                .key("settings-search")
                .label("Search settings")
                .single_line()
                .reveal_caret_on_focus(true)
                .placeholder("Search settings…", p.faint)
                .color(p.fg)
                .caret_color(p.fg)
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .py(0.0)
                .on_edit(|state: &mut State| &mut state.settings_search),
        );

    let query = state.settings_search.text.trim().to_lowercase();
    let body = if query.is_empty() {
        let mut items = col().w_full().gap(4.0);
        for page in SettingsPage::ALL {
            items = items.child(settings_nav_item(page, state.settings_nav == page, p));
        }
        items
    } else {
        let matches: Vec<&crate::SettingsSearchEntry> = SETTINGS_SEARCH
            .iter()
            .filter(|entry| {
                format!(
                    "{} {} {} {}",
                    entry.title,
                    entry.detail,
                    entry.keywords,
                    entry.page.label()
                )
                .to_lowercase()
                .contains(&query)
            })
            .collect();
        let mut results = col().w_full().gap(2.0).pt(6.0).pb(8.0);
        if matches.is_empty() {
            results = results.child(
                row().w_full().px(6.0).py(10.0).child(
                    text(format!("No results for “{query}”"))
                        .font(TextStyle::new(13.0, 440.0))
                        .color(p.faint)
                        .wrap(),
                ),
            );
        } else {
            for (index, entry) in matches.into_iter().enumerate() {
                let page = entry.page;
                results = results.child(
                    col()
                        .w_full()
                        .key(format!("settings-result-{index}"))
                        .role("button")
                        .label(entry.title)
                        .help(entry.detail)
                        .px(8.0)
                        .py(7.0)
                        .radius(6.0)
                        .gap(2.0)
                        .hover(p.layer1())
                        .press_scale(0.98)
                        .on_press(move |state: &mut State| {
                            state.settings_nav = page;
                            state.settings_search = rune::TextEdit::new("");
                        })
                        .child(
                            text(entry.title)
                                .font(TextStyle::new(13.0, 440.0).lh(16.0))
                                .color(p.fg),
                        )
                        .child(
                            text(format!("{} · {}", page.label(), entry.detail))
                                .font(TextStyle::new(11.0, 400.0))
                                .color(p.faint)
                                .truncate(),
                        ),
                );
            }
        }
        results
    };

    if compact {
        col()
            .w_full()
            .pt(24.0)
            .pb(8.0)
            .gap(8.0)
            .child(back)
            .child(search)
            .child(body)
    } else {
        col()
            .w(256.0)
            .h_full()
            .pt(46.0)
            .pr(12.0)
            .pb(40.0)
            .gap(16.0)
            .child(back)
            .child(search)
            .child(body)
    }
}

fn settings_nav_item(page: SettingsPage, active: bool, p: &Palette) -> El {
    let glyph = match page {
        SettingsPage::Appearance => &SETTINGS_ICON,
        SettingsPage::Chat => &CHAT_ICON,
        SettingsPage::Api => &API_ICON,
        SettingsPage::Connection => &LINK_ICON,
        SettingsPage::About => &INFO_ICON,
    };
    row()
        .w_full()
        .key(format!("settings-nav-{}", page.id()))
        .role("button")
        .label(page.label())
        .help(page.label())
        .h(28.0)
        .px(6.0)
        .radius(6.0)
        .gap(8.0)
        .center_y()
        .fill(if active { p.layer3() } else { p.fg.alpha(0.0) })
        .hover(p.layer1())
        .press_scale(0.98)
        .on_press(move |state: &mut State| {
            state.settings_nav = page;
            state.settings_search = rune::TextEdit::new("");
        })
        .child(
            icon(glyph, 16.0)
                .color(if active { p.fg } else { p.muted })
                .a11y_hidden(),
        )
        .child(
            text(page.label())
                .font(TextStyle::new(13.0, 440.0).lh(16.0))
                .color(if active { p.fg } else { p.muted }),
        )
}

fn settings_content(state: &State, p: &Palette, compact: bool) -> El {
    let page = state.settings_nav;
    let header = col()
        .w_full()
        .gap(4.0)
        .pt(if compact { 8.0 } else { 46.0 })
        .pb(24.0)
        .child(
            text(page.title().to_owned())
                .font(TextStyle::new(15.0, 640.0).lh(20.0))
                .color(p.fg),
        )
        .child(
            col().w_full().max_w(560.0).child(
                text(page.subtitle().to_owned())
                    .font(TextStyle::new(13.0, 440.0).lh(24.0))
                    .color(p.muted)
                    .wrap(),
            ),
        );

    let section = match page {
        SettingsPage::Appearance => {
            let theme_label = match state.settings.theme {
                ThemeMode::System => "System",
                ThemeMode::Light => "Light",
                ThemeMode::Dark => "Dark",
            };
            let theme_control = settings_select(
                "theme-select",
                "Theme",
                theme_label,
                |state: &mut State| {
                    state.settings.theme = match state.settings.theme {
                        ThemeMode::System => ThemeMode::Light,
                        ThemeMode::Light => ThemeMode::Dark,
                        ThemeMode::Dark => ThemeMode::System,
                    };
                    crate::save_settings(state);
                },
                p,
            );
            let theme_row = settings_row(
                "settings-row-theme",
                settings_copy("Theme", "Choose light, dark, or follow the system.", p),
                theme_control,
                p,
            );
            let mut accent_control = row().gap(7.0).center_y();
            for (label, mode, key) in [
                ("Blue", Accent::Blue, "accent-blue"),
                ("Graphite", Accent::Graphite, "accent-graphite"),
                ("Green", Accent::Green, "accent-green"),
                ("Pink", Accent::Pink, "accent-pink"),
            ] {
                let active = state.settings.accent == mode;
                accent_control = accent_control.child(
                    el().key(key)
                        .role("button")
                        .label(format!("Accent {label}"))
                        .help(format!("Accent {label}"))
                        .size(22.0, 22.0)
                        .radius(11.0)
                        .fill(mode.color(p.dark))
                        .border(
                            if active { 2.0 } else { 1.0 },
                            if active { p.fg } else { p.border_muted() },
                        )
                        .press_scale(0.92)
                        .on_press(move |state: &mut State| {
                            state.settings.accent = mode;
                            crate::save_settings(state);
                        }),
                );
            }
            let accent_row = settings_row(
                "settings-row-accent",
                settings_copy(
                    "Accent color",
                    "Used for user bubbles, active rows and controls.",
                    p,
                ),
                accent_control,
                p,
            );
            settings_section(
                "Appearance",
                settings_list(vec![theme_row, accent_row], p),
                p,
            )
        }
        SettingsPage::Chat => {
            let enter_row = settings_switch_row(
                "setting-enter-sends",
                "Enter sends",
                "Plain Enter sends; Shift+Enter adds a line",
                state.settings.enter_sends,
                |state: &mut State| {
                    state.settings.enter_sends = !state.settings.enter_sends;
                    crate::save_settings(state);
                },
                p,
            );
            let follow_row = settings_switch_row(
                "setting-follow",
                "Follow latest",
                "Keep the transcript pinned to the newest reply",
                state.settings.follow,
                |state: &mut State| {
                    state.settings.follow = !state.settings.follow;
                    crate::save_settings(state);
                },
                p,
            );
            settings_section("Composer", settings_list(vec![enter_row, follow_row], p), p)
        }
        SettingsPage::Api => {
            let type_control = settings_select(
                "settings-api-type-select",
                "API type",
                state.settings.api_type.label(),
                |state: &mut State| {
                    state.settings.api_type = match state.settings.api_type {
                        ApiType::OpenAiCompatible => ApiType::OpenAi,
                        ApiType::OpenAi => ApiType::Anthropic,
                        ApiType::Anthropic => ApiType::OpenAiCompatible,
                    };
                    crate::save_settings(state);
                },
                p,
            );
            let type_row = settings_row(
                "settings-row-api-type",
                settings_copy(
                    "API type",
                    "Protocol used to talk to the model provider.",
                    p,
                ),
                type_control,
                p,
            );
            let base_url = settings_input(
                &state.settings_api_base_url,
                "settings-api-base-url",
                "Base URL",
                "https://api.openai.com/v1",
                false,
                |state: &mut State| {
                    crate::save_settings(state);
                    &mut state.settings_api_base_url
                },
                p,
            );
            let base_url_row = settings_row(
                "settings-row-api-base-url",
                settings_copy("Base URL", "Endpoint for model API requests.", p),
                base_url,
                p,
            );
            let api_key = settings_input(
                &state.settings_api_key,
                "settings-api-key",
                "API key",
                "sk-…",
                true,
                |state: &mut State| {
                    crate::save_settings(state);
                    &mut state.settings_api_key
                },
                p,
            );
            let api_key_row = settings_row(
                "settings-row-api-key",
                settings_copy(
                    "API key",
                    "Secret key used to authenticate model requests.",
                    p,
                ),
                api_key,
                p,
            );
            let model = settings_input(
                &state.settings_api_model,
                "settings-api-model",
                "Model",
                "gpt-4.1-mini",
                false,
                |state: &mut State| {
                    crate::save_settings(state);
                    &mut state.settings_api_model
                },
                p,
            );
            let model_row = settings_row(
                "settings-row-api-model",
                settings_copy("Model", "Default model used for conversations.", p),
                model,
                p,
            );
            settings_section(
                "Model API",
                settings_list(vec![type_row, base_url_row, api_key_row, model_row], p),
                p,
            )
        }
        SettingsPage::Connection => {
            let bridge_box = row()
                .key("settings-bridge-url")
                .w(216.0)
                .h(28.0)
                .px(10.0)
                .radius(6.0)
                .fill(p.layer1())
                .border(0.5, p.border_muted())
                .center_y()
                .child(
                    text(state.bridge.base_url().to_owned())
                        .font(TextStyle::new(12.0, 440.0).mono().lh(16.0))
                        .color(p.muted)
                        .truncate(),
                );
            let bridge_row = settings_row(
                "settings-row-bridge-url",
                settings_copy(
                    "Bridge URL",
                    "Local HTTP/SSE bridge in front of mote serve.",
                    p,
                ),
                bridge_box,
                p,
            );
            settings_section("Bridge", settings_list(vec![bridge_row], p), p)
        }
        SettingsPage::About => {
            let badge = el()
                .px(8.0)
                .py(3.0)
                .radius(6.0)
                .fill(p.accent.alpha(0.16))
                .child(
                    text(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .font(TextStyle::new(11.0, 600.0))
                        .color(p.accent),
                );
            let about_row = settings_row(
                "settings-about",
                settings_copy("mote chat", "Rune desktop and Android client for mote.", p),
                badge,
                p,
            );
            settings_section("About", settings_list(vec![about_row], p), p)
        }
    };

    let body = col()
        .w_full()
        .gap(32.0)
        .pt(12.0)
        .pb(80.0)
        .child(section)
        .scroll(ScrollSpec::default())
        .key("settings-body")
        .grow(1.0)
        .min_h(0.0);
    let content = col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(body);
    if compact {
        content
    } else {
        content.max_w(728.0).ml(28.0)
    }
}

fn settings_copy(title: &str, detail: &str, p: &Palette) -> El {
    col()
        .gap(4.0)
        .child(
            text(title.to_owned())
                .font(TextStyle::new(13.0, 530.0).lh(16.0))
                .color(p.fg),
        )
        .child(
            text(detail.to_owned())
                .font(TextStyle::new(13.0, 440.0).lh(18.0))
                .color(p.muted)
                .wrap(),
        )
}

fn settings_row(key: &str, copy: El, control: El, _p: &Palette) -> El {
    row()
        .w_full()
        .key(key)
        .gap(16.0)
        .py(20.0)
        .center_y()
        .child(copy.grow(1.0).min_w(0.0))
        .child(control)
}

fn settings_list(rows: Vec<El>, p: &Palette) -> El {
    let mut list = col()
        .w_full()
        .px(20.0)
        .radius(8.0)
        .fill(p.layer1())
        .border(0.5, p.border_muted());
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            list = list.child(
                el().key(format!("settings-separator-{index}"))
                    .w_full()
                    .h(0.5)
                    .fill(p.border_base()),
            );
        }
        list = list.child(row);
    }
    list
}

fn settings_section(title: &str, list: El, p: &Palette) -> El {
    col()
        .w_full()
        .gap(16.0)
        .child(
            text(title.to_owned())
                .font(TextStyle::new(13.0, 530.0).lh(16.0))
                .color(p.fg),
        )
        .child(list)
}

fn settings_select(
    key: &str,
    label: &str,
    value: &str,
    on_press: impl Fn(&mut State) + 'static,
    p: &Palette,
) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(format!("{label}: {value}"))
        .min_w(118.0)
        .h(28.0)
        .pl(10.0)
        .pr(8.0)
        .gap(4.0)
        .radius(6.0)
        .fill(p.layer1())
        .border(0.5, p.border_muted())
        .hover(p.layer2())
        .press_scale(0.99)
        .justify_between()
        .center_y()
        .on_press(on_press)
        .child(
            text(value.to_owned())
                .font(TextStyle::new(13.0, 440.0).lh(16.0))
                .color(p.fg)
                .truncate(),
        )
        .child(icon(&CHEVRON_DOWN_ICON, 12.0).color(p.muted).a11y_hidden())
}

fn settings_switch_control(checked: bool, p: &Palette) -> El {
    let track = row()
        .w(30.0)
        .h(18.0)
        .radius(9.0)
        .px(2.0)
        .center_y()
        .fill(if checked { p.accent } else { p.border_base() });
    let track = if checked {
        track.justify_end()
    } else {
        track.justify_start()
    };
    track.child(el().size(14.0, 14.0).radius(7.0).fill(Color::WHITE))
}

fn settings_switch_row(
    key: &str,
    title: &str,
    detail: &str,
    checked: bool,
    on_toggle: impl Fn(&mut State) + 'static,
    p: &Palette,
) -> El {
    row()
        .w_full()
        .key(key)
        .role("button")
        .label(title)
        .help(title)
        .gap(16.0)
        .py(20.0)
        .center_y()
        .press_scale(0.995)
        .on_press(on_toggle)
        .child(settings_copy(title, detail, p).grow(1.0).min_w(0.0))
        .child(row().child(settings_switch_control(checked, p)))
}

fn settings_input(
    edit: &rune::TextEdit,
    key: &str,
    label: &str,
    placeholder: &str,
    secure: bool,
    on_edit: impl Fn(&mut State) -> &mut rune::TextEdit + 'static,
    p: &Palette,
) -> El {
    let mut input = text_input(edit, TextStyle::new(12.0, 440.0).mono().lh(16.0))
        .key(key)
        .label(label)
        .single_line()
        .reveal_caret_on_focus(true)
        .placeholder(placeholder, p.faint)
        .color(p.fg)
        .caret_color(p.fg)
        .grow(1.0)
        .min_w(0.0)
        .px(0.0)
        .py(0.0)
        .on_edit(on_edit);
    if secure {
        input = input.secure();
    }
    row()
        .w(216.0)
        .h(28.0)
        .px(10.0)
        .radius(6.0)
        .fill(p.layer1())
        .border(0.5, p.border_muted())
        .center_y()
        .child(input)
}

fn history_view(state: &State, p: &Palette) -> El {
    let new_chat_button = acrylic_button("new-chat", "New chat", 30.0, p)
        .child(icon(&PLUS_ICON, 15.0).color(p.fg).a11y_hidden())
        .on_press(|state: &mut State| crate::new_chat(state))
        .absolute(230.0, 10.0);

    let search = text_input(&state.history_search, TextStyle::new(12.0, 400.0).lh(16.0))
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
            .w(194.0)
            .h(32.0)
            .pl(12.0)
            .pr(12.0)
            .center_y()
            .child(search),
        p,
        19.0,
        p.acrylic,
    )
    .backdrop_blur(16.0)
    .absolute(10.0, 9.0);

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

    let mut list = col().w_full().px(8.0).pt(48.0).pb(6.0).gap(2.0);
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
        let running = state.is_session_running(session.id.as_str());
        let armed = state.delete_armed.as_deref() == Some(session.id.as_str());
        let renaming = state
            .renaming
            .as_ref()
            .filter(|(id, _)| id == &session.id)
            .map(|(_, edit)| edit);
        list = list.child(session_row(
            session,
            session.id == state.session && !state.settings_open,
            state.hovered_session.as_deref() == Some(session.id.as_str()),
            running,
            armed,
            renaming,
            p,
        ));
    }
    let list = list
        .scroll(ScrollSpec::default())
        .key("history")
        .grow(1.0)
        .min_h(0.0);
    let settings_button = row()
        .key("sidebar-settings")
        .role("button")
        .label("Settings")
        .help("Settings")
        .w_full()
        .px(18.0)
        .py(9.0)
        .gap(8.0)
        .center_y()
        .fill(if state.settings_open {
            p.accent.alpha(0.16)
        } else {
            p.fg.alpha(0.0)
        })
        .hover(p.layer1())
        .press_scale(0.98)
        .on_press(|state: &mut State| crate::open_settings(state))
        .child(
            icon(&SETTINGS_ICON, 15.0)
                .color(if state.settings_open { p.fg } else { p.muted })
                .a11y_hidden(),
        )
        .child(
            text("Settings")
                .font(
                    TextStyle::new(13.0, if state.settings_open { 530.0 } else { 440.0 }).lh(16.0),
                )
                .color(if state.settings_open { p.fg } else { p.muted }),
        );

    col()
        .key("sidebar")
        .w(272.0)
        .h_full()
        .fill(p.sidebar_bg())
        .child(list)
        .child(search_card)
        .child(new_chat_button)
        .child(el().w_full().h(0.5).fill(p.separator))
        .child(settings_button)
}

fn row_icon_button(
    key: String,
    label: &str,
    glyph: &'static Icon,
    ink: Color,
    fill: Color,
    hover: Color,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .size(22.0, 22.0)
        .shrink()
        .radius(6.0)
        .center()
        .fill(fill)
        .hover(hover)
        .press_scale(0.9)
        .child(icon(glyph, 12.0).color(ink).a11y_hidden())
        .on_press(on_press)
}

#[allow(clippy::too_many_arguments)]
fn session_row(
    session: &crate::bridge::SessionInfo,
    active: bool,
    hovered: bool,
    running: bool,
    armed: bool,
    renaming: Option<&rune::TextEdit>,
    p: &Palette,
) -> El {
    let open_id = session.id.clone();
    let rename_id = session.id.clone();
    let dbl_rename_id = session.id.clone();
    let delete_id = session.id.clone();
    let hover_id = session.id.clone();
    let title = if session.title.is_empty() {
        String::from("New chat")
    } else {
        session.title.clone()
    };
    let rename_title = title.clone();
    let rename_icon_title = title.clone();
    let subtitle = if running {
        String::from("Generating…")
    } else if session.updated_at == 0 {
        format!("{} messages", session.message_count)
    } else {
        when(session.updated_at)
    };
    let body = if let Some(edit) = renaming {
        row().grow(1.0).min_w(0.0).px(6.0).py(4.0).child(
            text_input(edit, TextStyle::new(12.0, 400.0))
                .key(format!("rename-input-{}", session.id))
                .label("Conversation title")
                .single_line()
                .reveal_caret_on_focus(true)
                .color(p.fg)
                .caret_color(p.fg)
                .grow(1.0)
                .min_w(0.0)
                .px(6.0)
                .py(3.0)
                .radius(6.0)
                .fill(p.fg.alpha(0.06))
                .on_edit(|state: &mut State| &mut state.renaming.as_mut().unwrap().1)
                .on_submit(|state: &mut State, _| crate::commit_rename(state)),
        )
    } else {
        row()
            .grow(1.0)
            .min_w(0.0)
            .px(8.0)
            .py(7.0)
            .on_press(move |state: &mut State| crate::select_session(state, &open_id))
            .on_double_press(move |state: &mut State| {
                let mut edit = rune::TextEdit::new(rename_title.clone());
                edit.focused = true;
                state.renaming = Some((dbl_rename_id.clone(), edit));
                state.delete_armed = None;
            })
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
                            .color(if running { p.dot_busy } else { p.faint })
                            .truncate(),
                    ),
            )
    };
    let mut row = row()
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
        .child(body);
    if hovered || armed || active || renaming.is_some() {
        if renaming.is_none() {
            row = row.child(row_icon_button(
                format!("rename-{}", session.id),
                "Rename conversation",
                &EDIT_ICON,
                p.faint,
                p.fg.alpha(0.0),
                p.fg.alpha(0.10),
                move |state: &mut State| {
                    let mut edit = rune::TextEdit::new(rename_icon_title.clone());
                    edit.focused = true;
                    state.renaming = Some((rename_id.clone(), edit));
                    state.delete_armed = None;
                    state.hovered_session = None;
                },
            ));
        }
        row = row.child(row_icon_button(
            format!("delete-{}", session.id),
            if armed {
                "Click again to delete conversation"
            } else {
                "Delete conversation"
            },
            &CLOSE_ICON,
            if armed { p.accent } else { p.faint },
            if armed {
                p.accent.alpha(0.18)
            } else {
                p.fg.alpha(0.0)
            },
            if armed {
                p.accent.alpha(0.26)
            } else {
                p.fg.alpha(0.10)
            },
            move |state: &mut State| {
                if state.delete_armed.as_deref() == Some(delete_id.as_str()) {
                    state.delete_armed = None;
                    crate::delete_session(state, &delete_id);
                } else {
                    state.delete_armed = Some(delete_id.clone());
                }
            },
        ));
    } else if running {
        row = row.child(el().shrink().size(6.0, 6.0).radius(3.0).fill(p.dot_busy));
    } else {
        row = row.child(el().shrink().w(48.0));
    }
    row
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
