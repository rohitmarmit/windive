//! Push to talk's microphone: the default recording device through WASAPI
//! in shared mode, converted by Windows itself to what the brain takes
//! (PCM16, 24 kHz, mono; AUTOCONVERTPCM with the default resampler).
//!
//! The device is open only between `Mic::start` (talk keys down) and
//! `Mic::stop` (released): Windows shows its microphone-in-use icon for
//! exactly that time. A capture thread reads every 10 ms and hands the
//! samples over a channel; `poll` is the runner's `Speech`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use windive_client_core::runner::Heard;
use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_NOT_FOUND, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Variant::VT_LPWSTR;

/// What the brain takes: PCM16 mono at 24 kHz (protocol x-media kind 2).
pub const RATE: u32 = 24_000;
const BYTES_PER_SAMPLE: u16 = 2;
/// The shared-mode buffer: 200 ms, in 100 ns units. Read every 10 ms.
const BUFFER_100NS: i64 = 2_000_000;
const READ_EVERY: Duration = Duration::from_millis(10);
/// How long `start` waits for the device to open, so a missing or blocked
/// microphone is reported when the talk keys go down, not after.
const OPEN_WAIT: Duration = Duration::from_secs(3);

/// PKEY_Device_FriendlyName (functiondiscoverykeys_devpkey.h), kept here so
/// the crate needs no Devices feature for one constant.
const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// The loudest sample of a recording at or under which it is digital
/// silence: no room noise at all, so the microphone is muted, switched off
/// or not the one the user speaks into.
pub const SILENT_PEAK: u32 = 2;

pub const NO_MIC: &str = "No microphone found. Plug one in, or pick one in Windows Settings > System > Sound > Input.";
pub const MIC_BLOCKED: &str = "Windows blocks the microphone for desktop apps. Turn on \"Let desktop apps access \
     your microphone\" in Windows Settings > Privacy & security > Microphone, then try again.";

/// An open microphone, recording until [`Mic::stop`].
pub struct Mic {
    stop: Arc<AtomicBool>,
    samples: Receiver<Result<Vec<u8>, String>>,
    thread: Option<JoinHandle<()>>,
    /// The device's name as Windows shows it in Sound settings.
    pub device: String,
    /// Windows has the device muted: it records silence.
    pub muted: bool,
    peak: Arc<AtomicU32>,
}

/// What the capture thread reports once the device is open.
struct Opened {
    device: String,
    muted: bool,
}

impl Mic {
    /// Open the default recording device and start recording. Fails with a
    /// sentence for the user when there is no microphone or Windows blocks it.
    pub fn start() -> Result<Mic, String> {
        let stop = Arc::new(AtomicBool::new(false));
        // Unbounded: the session, consent and first frame may take a moment
        // while the user already speaks; nothing of it may be dropped.
        let (samples_tx, samples) = mpsc::channel();
        let (opened_tx, opened) = mpsc::sync_channel(1);
        let flag = stop.clone();
        let peak = Arc::new(AtomicU32::new(0));
        let loudest = peak.clone();
        let thread = std::thread::Builder::new()
            .name("windive-mic".into())
            .spawn(move || record(&flag, &opened_tx, &samples_tx, &loudest))
            .map_err(|e| format!("cannot start the microphone thread: {e}"))?;
        let mut mic = Mic {
            stop,
            samples,
            thread: Some(thread),
            device: String::new(),
            muted: false,
            peak,
        };
        match opened.recv_timeout(OPEN_WAIT) {
            Ok(Ok(o)) => {
                mic.device = o.device;
                mic.muted = o.muted;
                Ok(mic)
            }
            Ok(Err(why)) => Err(why),
            Err(_) => Err("The microphone did not open within 3 seconds.".into()),
        }
    }

    /// The talk keys were released: record what is buffered, then close the
    /// device. `poll` returns `Ended` once the last samples are taken.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// The loudest sample recorded so far (0 to 32768), shared: it can be
    /// read after the recording moved elsewhere.
    pub fn peak(&self) -> Arc<AtomicU32> {
        self.peak.clone()
    }

    /// The next samples, waiting at most `wait`. Everything already captured
    /// comes in one piece.
    pub fn poll(&self, wait: Duration) -> Result<Heard, String> {
        let mut pcm = match self.samples.recv_timeout(wait) {
            Ok(Ok(pcm)) => pcm,
            Ok(Err(why)) => return Err(why),
            Err(RecvTimeoutError::Timeout) => return Ok(Heard::Nothing),
            Err(RecvTimeoutError::Disconnected) => return Ok(Heard::Ended),
        };
        while let Ok(more) = self.samples.try_recv() {
            pcm.extend(more?);
        }
        Ok(Heard::Audio(pcm))
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The user-facing reason for a WASAPI failure.
fn reason(step: &str, e: &windows::core::Error) -> String {
    match e.code() {
        c if c == E_ACCESSDENIED => MIC_BLOCKED.into(),
        c if c == ERROR_NOT_FOUND.to_hresult() => NO_MIC.into(),
        _ => format!("The microphone could not {step}: {e}"),
    }
}

/// What to tell the user about a finished recording, or None when it holds sound.
pub fn silence_hint(device: &str, muted: bool, peak: u32) -> Option<String> {
    if muted {
        return Some(format!(
            "Your microphone ({device}) is muted in Windows. Unmute it (the mic key, or Windows Settings > \
             System > Sound > Input) and try again."
        ));
    }
    (peak <= SILENT_PEAK).then(|| {
        format!(
            "Your microphone ({device}) recorded only silence. It may be switched off with a mic key, or it is \
             not the one you speak into: pick it in Windows Settings > System > Sound > Input."
        )
    })
}

fn record(
    stop: &AtomicBool,
    opened: &SyncSender<Result<Opened, String>>,
    samples: &mpsc::Sender<Result<Vec<u8>, String>>,
    peak: &AtomicU32,
) {
    // SAFETY: COM for this thread only, released before it ends.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if com.is_err() {
        let _ = opened.send(Err(format!("The microphone could not start (COM: {com:?}).")));
        return;
    }
    let (client, capture, o) = match open() {
        Ok(parts) => parts,
        Err(why) => {
            let _ = opened.send(Err(why));
            // SAFETY: balances the CoInitializeEx above.
            unsafe { CoUninitialize() };
            return;
        }
    };
    let _ = opened.send(Ok(o));
    let mut failed = None;
    loop {
        // Checked before the read: the samples captured up to the release
        // are still read once more below.
        let last = stop.load(Ordering::SeqCst);
        match read(&capture) {
            Ok(pcm) if !pcm.is_empty() => {
                let loudest = pcm
                    .chunks_exact(2)
                    .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() as u32)
                    .max()
                    .unwrap_or(0);
                peak.fetch_max(loudest, Ordering::Relaxed);
                if samples.send(Ok(pcm)).is_err() {
                    break; // nobody is listening any more
                }
            }
            Ok(_) => {}
            Err(e) => {
                failed = Some(reason("record", &e));
                break;
            }
        }
        if last {
            break;
        }
        std::thread::sleep(READ_EVERY);
    }
    // SAFETY: stopping our own stream; then COM is released for this thread.
    unsafe {
        let _ = client.Stop();
    }
    drop(capture);
    drop(client);
    if let Some(why) = failed {
        let _ = samples.send(Err(why));
    }
    // SAFETY: balances the CoInitializeEx above, after every COM object is dropped.
    unsafe { CoUninitialize() };
}

/// The device's friendly name, or a generic one.
fn device_name(device: &IMMDevice) -> String {
    // SAFETY: a read-only property store; the PROPVARIANT is cleared after
    // its string is copied out.
    unsafe {
        let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
            return "the default microphone".into();
        };
        let Ok(mut value) = store.GetValue(&FRIENDLY_NAME) else {
            return "the default microphone".into();
        };
        let inner = &value.Anonymous.Anonymous;
        let name = if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
            inner.Anonymous.pwszVal.to_string().ok()
        } else {
            None
        };
        let _ = PropVariantClear(&mut value);
        name.unwrap_or_else(|| "the default microphone".into())
    }
}

fn open() -> Result<(IAudioClient, IAudioCaptureClient, Opened), String> {
    // SAFETY: WASAPI calls on this thread's COM apartment; `format` lives
    // across Initialize, which copies it.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|e| reason("open", &e))?;
        let device = devices
            .GetDefaultAudioEndpoint(eCapture, eConsole)
            .map_err(|e| reason("be found", &e))?;
        let opened = Opened {
            device: device_name(&device),
            // A muted endpoint still records, as silence: report it.
            muted: device
                .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
                .and_then(|v| v.GetMute())
                .is_ok_and(|m| m.as_bool()),
        };
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|e| reason("open", &e))?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * BYTES_PER_SAMPLE as u32,
            nBlockAlign: BYTES_PER_SAMPLE,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_100NS,
                0,
                &format,
                None,
            )
            .map_err(|e| reason("open", &e))?;
        let capture: IAudioCaptureClient = client.GetService().map_err(|e| reason("open", &e))?;
        client.Start().map_err(|e| reason("start", &e))?;
        Ok((client, capture, opened))
    }
}

/// Everything captured since the last read, as PCM16 bytes.
fn read(capture: &IAudioCaptureClient) -> windows::core::Result<Vec<u8>> {
    let mut out = Vec::new();
    // SAFETY: each GetBuffer is paired with its ReleaseBuffer, and the data
    // pointer is read only within the frame count it reported.
    unsafe {
        while capture.GetNextPacketSize()? > 0 {
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            let bytes = frames as usize * BYTES_PER_SAMPLE as usize;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                out.resize(out.len() + bytes, 0);
            } else {
                out.extend_from_slice(std::slice::from_raw_parts(data, bytes));
            }
            capture.ReleaseBuffer(frames)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_or_muted_recording_says_which_microphone_and_what_to_do() {
        let muted = silence_hint("Headset", true, 9000).unwrap();
        assert!(muted.contains("(Headset) is muted"), "{muted}");
        let silent = silence_hint("Array", false, SILENT_PEAK).unwrap();
        assert!(silent.contains("(Array) recorded only silence"), "{silent}");
        assert_eq!(silence_hint("Array", false, 102), None, "room noise is sound");
    }
}
