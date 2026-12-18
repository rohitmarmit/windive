//! Push to talk's microphone on a real Windows PC: the default recording
//! device opens, delivers PCM16 at 24 kHz mono for as long as it is held, and
//! ends cleanly when released. About one second is recorded, kept in memory
//! and dropped: nothing is written or sent anywhere.
//!
//! Needs a microphone, so it only runs with WINDIVE_WINDOWS_MIC=1 (CI
//! runners have none); elsewhere it returns at once.
#![cfg(windows)]

use std::time::{Duration, Instant};

use windive_client_core::runner::Heard;
use windive_windows::win::mic::{Mic, RATE};

#[test]
fn the_default_microphone_records_24_khz_pcm16_until_released() {
    if std::env::var("WINDIVE_WINDOWS_MIC").as_deref() != Ok("1") {
        eprintln!("skipped: set WINDIVE_WINDOWS_MIC=1 on a PC with a microphone");
        return;
    }
    let mic = Mic::start().unwrap_or_else(|why| panic!("{why}"));
    let held = Duration::from_millis(1000);
    let start = Instant::now();
    let mut bytes = 0usize;
    let mut loudest = 0i32;
    let mut ended = false;
    while start.elapsed() < Duration::from_secs(5) {
        if start.elapsed() >= held {
            mic.stop(); // the talk keys are released
        }
        match mic.poll(Duration::from_millis(50)).unwrap() {
            Heard::Audio(pcm) => {
                assert_eq!(pcm.len() % 2, 0, "whole PCM16 samples only");
                loudest = pcm
                    .chunks_exact(2)
                    .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() as i32)
                    .fold(loudest, i32::max);
                bytes += pcm.len();
            }
            Heard::Nothing => {}
            Heard::Ended => {
                ended = true;
                break;
            }
        }
    }
    assert!(ended, "releasing must end the recording");
    let seconds = bytes as f64 / (RATE as f64 * 2.0);
    eprintln!(
        "recorded {seconds:.2} s from {:?} (muted: {}), loudest sample {loudest}, peak seen by the mic {}",
        mic.device,
        mic.muted,
        mic.peak().load(std::sync::atomic::Ordering::Relaxed)
    );
    assert!(!mic.device.is_empty());
    // About the time it was held: the device's start-up costs a little, and
    // the last read after release adds at most one buffer.
    assert!((0.7..=1.4).contains(&seconds), "recorded {seconds:.2} s for 1 s held");
}
