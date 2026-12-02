#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = mandrake_launcher::run() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}
