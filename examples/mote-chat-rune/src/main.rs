#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    rune::run(mote_chat_rune::desktop_spec());
}
