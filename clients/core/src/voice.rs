//! Hands-free listening: find where speech starts and ends in an open
//! microphone, so the person talks without holding a key. Pure.
//!
//! An energy detector over 20 ms frames of the brain's audio format (PCM16,
//! 24 kHz, mono). The noise floor is the quietest frame of the last 3 s:
//! speech dips between syllables and keeps it low, while a steady fan or
//! hum lifts it within seconds and stops counting as speech. Speech is a
//! run of frames well above the floor; an utterance ends after a pause. A short
//! lead-in from before the start is kept, so the first syllable is not cut.
//! The audio streams to the brain while the person talks (`feed_live`), so
//! the brain can start transcribing in the pause at the end, before the
//! utterance is over; a cough or click is then thrown away. The brain acts
//! only on speech addressed to WinDive (`hands_free` in `input.audio.end`).

use std::collections::VecDeque;

/// Samples a second (the brain's rate).
pub const RATE: usize = 24_000;
/// One analysis frame: 20 ms of PCM16.
const FRAME_BYTES: usize = RATE / 50 * 2;
/// Speech frames in a row that start an utterance (80 ms).
const START_FRAMES: u32 = 4;
/// Quiet frames in a row that end one (600 ms): the brain starts
/// transcribing after 250 ms of it, so this wait mostly overlaps that; a
/// longer pause mid-thought is joined back by the brain (JOIN_S).
pub const END_FRAMES: u32 = 30;
/// Kept from before the start (300 ms).
const LEAD_FRAMES: usize = 15;
/// Less speech than this is a cough or a click, not a request (300 ms).
const MIN_SPEECH_FRAMES: u32 = 15;
/// The longest utterance sent at once (25 s), under the brain's limit.
const MAX_FRAMES: u32 = 25 * 50;
/// The quietest RMS that counts as speech, whatever the room.
const MIN_RMS: f64 = 400.0;
/// Speech is this many times the noise floor; once talking, a frame above
/// `KEEP` times the start threshold still counts (softer word endings).
const OVER_FLOOR: f64 = 3.0;
const KEEP: f64 = 0.6;
/// Frames the noise floor looks back over (3 s), and the fewest it needs.
const FLOOR_FRAMES: usize = 150;
const FLOOR_MIN_FRAMES: usize = 25;
/// The floor before enough frames came.
const START_FLOOR: f64 = 150.0;

#[derive(Debug)]
struct Utterance {
    speech: u32,
    quiet: u32,
    frames: u32,
}

/// What the open microphone heard, as it happens.
#[derive(Debug, Clone, PartialEq)]
pub enum Live {
    /// More of the utterance under way (the first carries the lead-in).
    Audio(Vec<u8>),
    /// The utterance ended: send it on.
    End,
    /// What was sent was a cough or a click: throw it away.
    Discard,
}

#[derive(Debug, Default)]
pub struct Vad {
    partial: Vec<u8>,
    lead: VecDeque<Vec<u8>>,
    levels: VecDeque<f64>,
    run: u32,
    now: Option<Utterance>,
    /// `feed`: audio of the utterance still under way, from earlier calls.
    held: Vec<u8>,
}

fn rms(frame: &[u8]) -> f64 {
    let n = frame.len() / 2;
    if n == 0 {
        return 0.0;
    }
    let sum: f64 = frame
        .chunks_exact(2)
        .map(|b| {
            let s = i16::from_le_bytes([b[0], b[1]]) as f64;
            s * s
        })
        .sum();
    (sum / n as f64).sqrt()
}

impl Vad {
    /// Feed microphone PCM (any length); returns the utterances that ended.
    pub fn feed(&mut self, pcm: &[u8]) -> Vec<Vec<u8>> {
        let mut done = Vec::new();
        let mut now = Vec::new();
        for event in self.feed_live(pcm) {
            match event {
                Live::Audio(a) => now.extend(a),
                Live::End => done.push(std::mem::take(&mut now)),
                Live::Discard => {
                    now.clear();
                    self.held.clear();
                }
            }
        }
        if !done.is_empty() {
            // The first utterance began in an earlier call.
            let first = std::mem::take(&mut done[0]);
            done[0] = [std::mem::take(&mut self.held), first].concat();
        }
        self.held.extend(now);
        done
    }

    /// Feed microphone PCM (any length); returns what to send now: the
    /// audio of the utterance under way (consecutive audio joined), its end,
    /// or a discard.
    pub fn feed_live(&mut self, pcm: &[u8]) -> Vec<Live> {
        let mut out: Vec<Live> = Vec::new();
        self.partial.extend_from_slice(pcm);
        let whole = self.partial.len() / FRAME_BYTES * FRAME_BYTES;
        let frames: Vec<u8> = self.partial.drain(..whole).collect();
        for frame in frames.chunks_exact(FRAME_BYTES) {
            for event in self.frame(frame) {
                match (out.last_mut(), event) {
                    (Some(Live::Audio(a)), Live::Audio(b)) => a.extend(b),
                    (_, e) => out.push(e),
                }
            }
        }
        out
    }

    /// True while an utterance is under way.
    pub fn hearing(&self) -> bool {
        self.now.is_some()
    }

    /// Forget everything heard (the microphone was muted): no utterance is
    /// sent for what came before.
    pub fn reset(&mut self) {
        // What was sent of an utterance under way stays at the brain: the
        // caller discards it there (`Live::Discard`).
        let levels = std::mem::take(&mut self.levels);
        *self = Vad {
            levels,
            ..Vad::default()
        };
    }

    fn floor(&self) -> f64 {
        if self.levels.len() < FLOOR_MIN_FRAMES {
            return START_FLOOR;
        }
        self.levels.iter().copied().fold(f64::INFINITY, f64::min)
    }

    fn threshold(&self) -> f64 {
        (self.floor() * OVER_FLOOR).max(MIN_RMS)
    }

    fn frame(&mut self, frame: &[u8]) -> Vec<Live> {
        let level = rms(frame);
        self.levels.push_back(level);
        if self.levels.len() > FLOOR_FRAMES {
            self.levels.pop_front();
        }
        let threshold = self.threshold();
        if let Some(u) = &mut self.now {
            u.frames += 1;
            if level > threshold * KEEP {
                u.speech += 1;
                u.quiet = 0;
            } else {
                u.quiet += 1;
            }
            if u.quiet >= END_FRAMES || u.frames >= MAX_FRAMES {
                let u = self.now.take().unwrap();
                let end = if u.speech >= MIN_SPEECH_FRAMES {
                    Live::End
                } else {
                    Live::Discard
                };
                return vec![Live::Audio(frame.to_vec()), end];
            }
            return vec![Live::Audio(frame.to_vec())];
        }
        self.lead.push_back(frame.to_vec());
        if self.lead.len() > LEAD_FRAMES {
            self.lead.pop_front();
        }
        self.run = if level > threshold { self.run + 1 } else { 0 };
        if self.run >= START_FRAMES {
            let pcm: Vec<u8> = self.lead.drain(..).flatten().collect();
            self.now = Some(Utterance {
                frames: (pcm.len() / FRAME_BYTES) as u32,
                speech: self.run,
                quiet: 0,
            });
            self.run = 0;
            return vec![Live::Audio(pcm)];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ms` of a tone at `amp` (0 = silence), PCM16 little endian.
    fn tone(ms: usize, amp: f64) -> Vec<u8> {
        let n = RATE * ms / 1000;
        (0..n)
            .flat_map(|i| {
                let s = (amp * (i as f64 * 2.0 * std::f64::consts::PI * 220.0 / RATE as f64).sin()) as i16;
                s.to_le_bytes()
            })
            .collect()
    }

    /// `ms` of speech-like sound: 200 ms syllables with short dips.
    fn speech(ms: usize, amp: f64) -> Vec<u8> {
        let mut out = Vec::new();
        while out.len() / 2 * 1000 / RATE < ms {
            out.extend(tone(200, amp));
            out.extend(tone(60, 30.0));
        }
        out
    }

    fn ms(pcm: &[u8]) -> usize {
        pcm.len() / 2 * 1000 / RATE
    }

    #[test]
    fn a_spoken_request_comes_out_whole_with_its_lead_in_after_the_pause() {
        let mut v = Vad::default();
        assert!(v.feed(&tone(1000, 50.0)).is_empty(), "room noise is not speech");
        assert!(v.feed(&speech(1500, 6000.0)).is_empty());
        assert!(v.hearing());
        // A short pause between words keeps it going.
        assert!(v.feed(&tone(400, 0.0)).is_empty());
        assert!(v.feed(&speech(500, 6000.0)).is_empty());
        let out = v.feed(&tone(900, 0.0));
        assert_eq!(out.len(), 1);
        let got = ms(&out[0]);
        // 300 ms lead-in + 1500 + 400 + 500 + the 600 ms closing pause.
        assert!((3200..=3360).contains(&got), "{got} ms");
        assert!(!v.hearing());
    }

    #[test]
    fn speech_streams_while_it_is_heard_and_a_cough_is_taken_back() {
        let mut v = Vad::default();
        assert!(v.feed_live(&tone(1000, 50.0)).is_empty());
        let start = v.feed_live(&speech(1000, 6000.0));
        assert!(
            matches!(&start[..], [Live::Audio(a)] if ms(a) >= 1000),
            "sent as it is heard"
        );
        let more = v.feed_live(&tone(100, 0.0));
        assert!(matches!(&more[..], [Live::Audio(_)]));
        let end = v.feed_live(&tone(700, 0.0));
        assert!(matches!(end.last(), Some(Live::End)), "{:?}", end.len());
        v.feed_live(&tone(500, 50.0));
        let cough = v.feed_live(&[tone(160, 8000.0), tone(1000, 0.0)].concat());
        assert_eq!(cough.last(), Some(&Live::Discard));
    }

    #[test]
    fn a_click_or_cough_is_not_sent() {
        let mut v = Vad::default();
        v.feed(&tone(500, 50.0));
        let out = v.feed(&[tone(160, 8000.0), tone(1000, 0.0)].concat());
        assert!(out.is_empty());
        assert!(!v.hearing());
    }

    #[test]
    fn a_steady_loud_room_raises_the_floor_and_a_voice_above_it_still_counts() {
        let mut v = Vad::default();
        // A fan at RMS ~700 for 6 s: speech at first (at most one
        // utterance), then the floor catches up.
        let early = v.feed(&tone(6000, 1000.0));
        assert!(early.len() <= 1);
        assert!(!v.hearing(), "a steady fan is no longer speech");
        assert!(v.feed(&tone(3000, 1000.0)).is_empty());
        let voice: Vec<u8> = speech(1500, 9000.0)
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .zip(
                tone(2000, 1000.0)
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]])),
            )
            .flat_map(|(a, f)| a.saturating_add(f).to_le_bytes())
            .collect();
        let mut out = v.feed(&voice);
        out.extend(v.feed(&tone(1000, 1000.0)));
        assert_eq!(out.len(), 1, "the voice over the fan is heard");
    }

    #[test]
    fn a_monologue_is_cut_at_the_longest_utterance() {
        let mut v = Vad::default();
        let out = v.feed(&speech(26_000, 6000.0));
        assert_eq!(out.len(), 1);
        assert!(ms(&out[0]) <= 25_300, "{}", ms(&out[0]));
    }

    #[test]
    fn reset_forgets_a_half_heard_utterance_and_odd_bytes_wait_for_more() {
        let mut v = Vad::default();
        v.feed(&tone(600, 6000.0));
        assert!(v.hearing());
        v.reset();
        assert!(!v.hearing());
        assert!(v.feed(&tone(1000, 0.0)).is_empty());
        // Frames split anywhere, even mid-sample, read the same.
        let speech = [tone(1000, 6000.0), tone(1000, 0.0)].concat();
        let mut out = Vec::new();
        for piece in speech.chunks(777) {
            out.extend(v.feed(piece));
        }
        assert_eq!(out.len(), 1);
    }
}
