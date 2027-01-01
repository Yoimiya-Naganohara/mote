#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rune::{App, Titlebar, WindowBackdrop, WindowOptions};

fn main() {
    let options = WindowOptions::default()
        .transparent(true)
        .resizable(true)
        .min_size((700.0, 480.0))
        .windows(|w| w.tool_window(false));
    App::new(mote_chat_rune::desktop_spec())
        .window_options(options)
        .titlebar(Titlebar::new(48.0))
        .window_backdrop(WindowBackdrop::Acrylic)
        .run();
}
