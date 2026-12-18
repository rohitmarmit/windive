//! The real Windows backends. Compiled on Windows only; every decision they
//! make lives in the OS-neutral modules next to this one, tested on any OS.

pub mod ax;
pub mod caption;
pub mod capture;
pub mod credentials;
pub mod cursor;
pub mod ink;
pub mod input;
pub mod jpeg;
pub mod mic;
pub mod monitor;
pub mod overlay;
pub mod pill;
pub mod probe;
pub mod speak;
pub mod tray;

use std::sync::OnceLock;
use windive_client_core::backend::Backends;
use windive_client_core::privacy::TargetBinding;

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoIncrementMTAUsage, CoInitializeEx};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};

use crate::winlist;

/// The process-wide MTA reference taken by the first `init`.
static MTA: OnceLock<Result<(), String>> = OnceLock::new();

/// On every thread that makes backends, before any of them: per-monitor DPI
/// awareness (every coordinate is a physical pixel) and a COM apartment.
///
/// The first call also keeps the multithreaded apartment alive for the rest
/// of the process (CoIncrementMTAUsage). Without it, when the last thread in
/// the MTA exits, Windows tears the apartment down while the `windows` crate
/// still caches WinRT activation factories from it (GraphicsCaptureSession,
/// GraphicsCaptureItem): the next thread to make backends used a dangling
/// factory and crashed with an access violation in IsSupported. A
/// long-running app that opens a session per request on a worker thread
/// would hit that on its second request.
pub fn init() -> Result<(), String> {
    MTA.get_or_init(|| {
        // SAFETY: takes one process-wide reference on the MTA; never released,
        // so the apartment lives as long as the process.
        unsafe { CoIncrementMTAUsage() }
            .map(|_cookie| ())
            .map_err(|e| format!("COM: {e}"))
    })
    .clone()?;
    // SAFETY: process-wide settings, called before any window or COM object.
    unsafe {
        // Fails when already set (by a manifest): fine either way.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        if hr.is_err() {
            return Err(format!("COM: {}", windows::core::Error::from(hr)));
        }
    }
    Ok(())
}

/// The app instance for `--private NAME`: the process of the topmost visible
/// window whose executable is NAME.exe (a Store app's through its frame).
/// When none matches, the error lists the windows that were considered.
pub fn find_target(name: &str) -> Result<TargetBinding, String> {
    winlist::find_target_in(
        &probe::raw_windows(),
        name,
        &probe::memo_start_time(),
        &probe::image_path,
        &probe::title,
    )
}

/// Capture, UI Automation, input and the process probe. `target` is the
/// bound instance in Private mode; None for full screen.
pub fn backends(target: Option<TargetBinding>, background: bool) -> Result<Backends, String> {
    Ok(Backends {
        capture: Box::new(capture::WinCapture::new(target)?),
        ax: Box::new(ax::WinAx::new(background)?),
        input: Box::new(input::WinInput::default()),
        probe: Box::new(probe::WinProbe),
    })
}
