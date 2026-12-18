//! WinDive for Windows, the tray app: a notification-area icon, an ask
//! window (Ctrl+Shift+Space) and Settings. See `win::tray`.

// No console window behind the app.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    std::process::exit(windive_windows::win::tray::main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("windive-tray is the Windows app; it runs on Windows only");
    std::process::exit(2);
}
