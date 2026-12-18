//! Spoken replies for hands-free listening: Windows' own voice (SAPI, the
//! voice set in Settings > Time & language > Speech), on its own thread,
//! one sentence after another. Nothing leaves the computer.
//!
//! `speaking` is set from just before a sentence until a moment after it
//! ends: the open microphone is muted meanwhile, so WinDive never hears its
//! own voice as a request.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use windows::Win32::Media::Speech::{ISpVoice, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SpVoice};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;

/// After a sentence ends the room still echoes it: keep the mic muted.
const TAIL: Duration = Duration::from_millis(300);
/// Speaking pace, -10 to 10 (Windows' default is 0).
const RATE: i32 = 2;
/// The longest reply read out; the log shows all of it.
const MAX_CHARS: usize = 300;

pub struct Speaker {
    tx: Sender<String>,
    speaking: Arc<AtomicBool>,
}

impl Speaker {
    /// Start the voice thread. Fails when Windows has no voice to speak with.
    pub fn start() -> Result<Speaker, String> {
        let (tx, rx) = mpsc::channel::<String>();
        let (ready_tx, ready) = mpsc::sync_channel(1);
        let speaking = Arc::new(AtomicBool::new(false));
        let flag = speaking.clone();
        std::thread::Builder::new()
            .name("windive-voice".into())
            .spawn(move || {
                // SAFETY: COM on this thread, for its own lifetime.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                // SAFETY: a registered in-process COM class.
                let voice: Result<ISpVoice, _> = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL) };
                let voice = match voice {
                    Ok(v) => {
                        // A little quicker than Windows' default pace: replies
                        // are short, and the microphone waits while it talks.
                        // SAFETY: a live voice.
                        let _ = unsafe { v.SetRate(RATE) };
                        let _ = ready_tx.send(Ok(()));
                        v
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(format!("Windows has no voice to speak with: {e}")));
                        // SAFETY: balances CoInitializeEx above.
                        unsafe { CoUninitialize() };
                        return;
                    }
                };
                while let Ok(text) = rx.recv() {
                    flag.store(true, Ordering::SeqCst);
                    let text = HSTRING::from(text);
                    // SAFETY: a live voice and string; blocks until spoken.
                    let _ = unsafe { voice.Speak(&text, (SPF_IS_NOT_XML.0 | SPF_PURGEBEFORESPEAK.0) as u32, None) };
                    std::thread::sleep(TAIL);
                    flag.store(false, Ordering::SeqCst);
                }
                drop(voice);
                // SAFETY: balances CoInitializeEx above.
                unsafe { CoUninitialize() };
            })
            .map_err(|e| format!("cannot start the voice thread: {e}"))?;
        match ready.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Speaker { tx, speaking }),
            Ok(Err(why)) => Err(why),
            Err(_) => Err("Windows' voice did not start within 5 seconds.".into()),
        }
    }

    /// Say `text` after anything already queued.
    pub fn say(&self, text: &str) {
        let text: String = text.trim().chars().take(MAX_CHARS).collect();
        if text.is_empty() {
            return;
        }
        // Muted from now: the sentence may start before the next mic read.
        self.speaking.store(true, Ordering::SeqCst);
        let _ = self.tx.send(text);
    }

    /// Whether WinDive is speaking (the microphone should not listen).
    pub fn speaking(&self) -> Arc<AtomicBool> {
        self.speaking.clone()
    }
}
