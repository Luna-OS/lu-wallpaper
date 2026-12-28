//! Windows looks for screen savers with the extension `.scr`. This one only passes its arguments
//! on to the real program next to it and waits: Windows considers the screen saver finished as
//! soon as this process ends.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let program = std::env::current_exe()
        .map(|path| path.with_file_name(format!("lu-wallpaper{}", std::env::consts::EXE_SUFFIX)));
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let mut command = match program {
        Ok(program) => Command::new(program),
        Err(_) => return ExitCode::FAILURE,
    };
    if arguments.is_empty() {
        // Double click or "Configure" in the context menu.
        command.arg("/c");
    }
    match command.args(arguments).status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
