#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rune::{App, WindowBackdrop, WindowOptions};

fn main() {
    let options = WindowOptions::default()
        .transparent(true)
        .borderless(true)
        .resizable(true)
        .min_size((420.0, 400.0))
        .windows(|w| w.tool_window(true));
    App::new(mote_chat_rune::desktop_spec())
        .window_options(options)
        .window_backdrop(WindowBackdrop::Acrylic)
        .run();
}
