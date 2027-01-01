//! The running sound path: one thread records the microphone, and one thread per output plays it.
//!
//! ```text
//! microphone ─┬─ queue ─ Voice ─ CABLE Input   (what Discord hears as "CABLE Output")
//!             └─ queue ─ Voice ─ speakers      ("hear myself", only when switched on)
//! ```
//!
//! Each output has its own [`Voice`], because each device has its own clock and the voice is also
//! the part that absorbs the small speed difference between the microphone and that device.

use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::Serialize;
use wasapi::{DeviceEnumerator, Direction};

use crate::clock::{now_100ns, AudioPriority};
use crate::devices::{find_cable, is_virtual_cable};
use crate::ring::Ring;
use crate::stream::open;

/// What an app does to the sound, between the microphone and one output. One channel.
///
/// The microphone and the output run on different clocks and may use different sample rates, so
/// a voice must cope with input that arrives in bursts and a little too fast or too slow.
pub trait Voice: Send {
    /// Called once before any sound, with the microphone's and the output's sample rates.
    fn configure(&mut self, in_rate: f64, out_rate: f64);
    /// New sound from the microphone.
    fn write(&mut self, input: &[f32]);
    /// Fill `out` completely. Called from the output's thread each time the device wants more.
    fn read(&mut self, out: &mut [f32]);
    /// Which input sample the next output sample comes from, counted from the first one written.
    /// Used to measure the delay.
    fn read_position(&self) -> f64;
}

/// Makes the voice for an output. Called again each time that output restarts.
pub type VoiceFactory = Arc<dyn Fn(Output) -> Box<dyn Voice> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Output {
    /// VB-CABLE's "CABLE Input".
    Cable = 0,
    /// The default speakers or headphones, so the user hears themself.
    Monitor = 1,
}

#[derive(Clone, Debug, Serialize)]
pub struct StreamStatus {
    /// "off", "starting", "running", "missing" (the device is not there) or "error".
    pub state: &'static str,
    /// The error, when there is one.
    pub detail: String,
    pub device: String,
    pub rate: u32,
    pub period_ms: f32,
    pub low_latency: bool,
    /// Outputs only: from the moment Windows recorded the sound until it leaves this app's
    /// buffer for the device.
    pub delay_ms: f32,
    /// The extra delay the device reports for itself.
    pub device_latency_ms: f32,
    /// Outputs only: how often the device ran out of sound.
    pub underruns: u32,
}

impl StreamStatus {
    fn new(state: &'static str) -> StreamStatus {
        StreamStatus {
            state,
            detail: String::new(),
            device: String::new(),
            rate: 0,
            period_ms: 0.0,
            low_latency: false,
            delay_ms: 0.0,
            device_latency_ms: 0.0,
            underruns: 0,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    /// The loudest microphone sample since the last call, 0 to 1.
    pub level: f32,
    pub mic: StreamStatus,
    pub cable: StreamStatus,
    pub monitor: StreamStatus,
}

struct Slot {
    ring: Mutex<Option<Arc<Ring>>>,
    ring_gen: AtomicU64,
    status: Mutex<StreamStatus>,
    delay_ms: AtomicU32,
    underruns: AtomicU32,
}

impl Slot {
    fn new(state: &'static str) -> Slot {
        Slot {
            ring: Mutex::new(None),
            ring_gen: AtomicU64::new(0),
            status: Mutex::new(StreamStatus::new(state)),
            delay_ms: AtomicU32::new(0),
            underruns: AtomicU32::new(0),
        }
    }

    fn publish(&self, ring: Option<Arc<Ring>>) {
        *self.ring.lock().unwrap() = ring;
        self.ring_gen.fetch_add(1, Relaxed);
    }

    fn set(&self, state: &'static str, detail: String) {
        let mut status = self.status.lock().unwrap();
        if status.state != state || status.detail != detail {
            *status = StreamStatus::new(state);
            status.detail = detail;
        }
    }

    fn snapshot(&self) -> StreamStatus {
        let mut status = self.status.lock().unwrap().clone();
        if status.state == "running" {
            status.delay_ms = f32::from_bits(self.delay_ms.load(Relaxed));
            status.underruns = self.underruns.load(Relaxed);
        }
        status
    }
}

struct Shared {
    stop: AtomicBool,
    voices: VoiceFactory,
    mic_id: Mutex<Option<String>>,
    mic_gen: AtomicU64,
    mic: Mutex<StreamStatus>,
    monitor_on: AtomicBool,
    /// The microphone's sample rate, 0 until it has been opened once.
    capture_rate: AtomicU32,
    /// Goes up each time the microphone is opened again. Outputs then start again too.
    capture_gen: AtomicU64,
    level: AtomicU32,
    slots: [Slot; 2],
}

impl Shared {
    fn stopping(&self) -> bool {
        self.stop.load(Relaxed)
    }

    fn wanted(&self, which: Output) -> bool {
        !self.stopping() && (which == Output::Cable || self.monitor_on.load(Relaxed))
    }

    /// Waits, but not longer than `keep_waiting` stays true.
    fn pause(&self, ms: u64, keep_waiting: impl Fn() -> bool) {
        let mut left = ms;
        while left > 0 && keep_waiting() {
            thread::sleep(Duration::from_millis(left.min(50)));
            left = left.saturating_sub(50);
        }
    }
}

/// Owns the microphone and the outputs. Dropping it stops everything.
pub struct Engine {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Engine {
    /// Starts with the default microphone and the cable. "Hear myself" is off.
    pub fn new(voices: VoiceFactory) -> Engine {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            voices,
            mic_id: Mutex::new(None),
            mic_gen: AtomicU64::new(0),
            mic: Mutex::new(StreamStatus::new("starting")),
            monitor_on: AtomicBool::new(false),
            capture_rate: AtomicU32::new(0),
            capture_gen: AtomicU64::new(0),
            level: AtomicU32::new(0),
            slots: [Slot::new("starting"), Slot::new("off")],
        });
        let mut threads = Vec::new();
        let spawn = |name: &str, work: Box<dyn FnOnce() + Send>| {
            thread::Builder::new().name(name.into()).spawn(work).expect("could not start a sound thread")
        };
        let s = shared.clone();
        threads.push(spawn("lms-mic capture", Box::new(move || run_capture(s))));
        let s = shared.clone();
        threads.push(spawn("lms-mic cable", Box::new(move || run_output(s, Output::Cable))));
        let s = shared.clone();
        threads.push(spawn("lms-mic monitor", Box::new(move || run_output(s, Output::Monitor))));
        Engine { shared, threads }
    }

    /// `None` is the default microphone.
    pub fn set_microphone(&self, id: Option<String>) {
        *self.shared.mic_id.lock().unwrap() = id;
        self.shared.mic_gen.fetch_add(1, Relaxed);
    }

    /// Switches "hear myself" on or off.
    pub fn set_monitor(&self, on: bool) {
        self.shared.monitor_on.store(on, Relaxed);
    }

    pub fn status(&self) -> Status {
        Status {
            level: f32::from_bits(self.shared.level.swap(0, Relaxed)),
            mic: self.shared.mic.lock().unwrap().clone(),
            cable: self.shared.slots[Output::Cable as usize].snapshot(),
            monitor: self.shared.slots[Output::Monitor as usize].snapshot(),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

type Res<T> = Result<T, Box<dyn Error>>;

fn run_capture(shared: Arc<Shared>) {
    let _ = windows_core::init_mta();
    let _priority = AudioPriority::enter();
    while !shared.stopping() {
        let generation = shared.mic_gen.load(Relaxed);
        if let Err(error) = capture_session(&shared, generation) {
            let mut status = StreamStatus::new("error");
            status.detail = error.to_string();
            *shared.mic.lock().unwrap() = status;
            shared.pause(1000, || !shared.stopping() && shared.mic_gen.load(Relaxed) == generation);
        }
    }
}

/// Records until the app stops, another microphone is chosen, or the device fails.
fn capture_session(shared: &Shared, generation: u64) -> Res<()> {
    let wanted = shared.mic_id.lock().unwrap().clone();
    let enumerator = DeviceEnumerator::new()?;
    let device = match &wanted {
        Some(id) => enumerator.get_device(id)?,
        None => enumerator.get_default_device(Direction::Capture)?,
    };
    let opened = open(&device, Direction::Capture)?;
    let capture = opened.client.get_audiocaptureclient()?;
    let rate = opened.rate;
    let channels = opened.channels;
    let frame_bytes = channels * 4;

    let mut status = StreamStatus::new("running");
    status.device = device.get_friendlyname().unwrap_or_default();
    status.rate = rate;
    status.period_ms = opened.period_frames as f32 * 1000.0 / rate as f32;
    status.low_latency = opened.low_latency;
    status.device_latency_ms = opened.client.get_stream_latency().unwrap_or(0) as f32 / 10_000.0;
    *shared.mic.lock().unwrap() = status;

    shared.capture_rate.store(rate, Relaxed);
    shared.capture_gen.fetch_add(1, Relaxed);

    let mut bytes = vec![0u8; (opened.buffer_frames as usize).max(rate as usize / 10) * frame_bytes];
    let mut mono: Vec<f32> = Vec::with_capacity(bytes.len() / frame_bytes);
    let mut rings: [(u64, Option<Arc<Ring>>); 2] = [(u64::MAX, None), (u64::MAX, None)];
    let mut silent_waits = 0;

    opened.client.start_stream()?;
    while !shared.stopping() && shared.mic_gen.load(Relaxed) == generation {
        if opened.event.wait_for_event(200).is_err() {
            silent_waits += 1;
            if silent_waits > 10 {
                return Err("The microphone stopped sending sound".into());
            }
            continue;
        }
        silent_waits = 0;

        while let Some(frames) = capture.get_next_packet_size()?.filter(|frames| *frames > 0) {
            let needed = frames as usize * frame_bytes;
            if bytes.len() < needed {
                bytes.resize(needed, 0);
            }
            let (frames, info) = capture.read_from_device(&mut bytes[..needed])?;
            if frames == 0 {
                break;
            }

            mono.clear();
            let mut peak = 0f32;
            for frame in bytes[..frames as usize * frame_bytes].chunks_exact(frame_bytes) {
                let mut sum = 0f32;
                for sample in frame.chunks_exact(4) {
                    sum += f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]);
                }
                let value = sum / channels as f32;
                peak = peak.max(value.abs());
                mono.push(value);
            }
            // The bits of positive floats sort like the floats themselves.
            shared.level.fetch_max(peak.min(1.0).to_bits(), Relaxed);

            // The packet's time is that of its first frame.
            let end_time = match info.timestamp {
                0 => now_100ns(),
                start => start as i64 + frames as i64 * 10_000_000 / rate as i64,
            };
            for (slot, (seen, ring)) in shared.slots.iter().zip(rings.iter_mut()) {
                let current = slot.ring_gen.load(Relaxed);
                if *seen != current {
                    *ring = slot.ring.lock().unwrap().clone();
                    *seen = current;
                }
                if let Some(ring) = ring {
                    ring.push(&mono, end_time);
                }
            }
        }
    }
    let _ = opened.client.stop_stream();
    Ok(())
}

enum End {
    Stopped,
    /// The device is not on this PC.
    Missing,
}

fn run_output(shared: Arc<Shared>, which: Output) {
    let _ = windows_core::init_mta();
    let _priority = AudioPriority::enter();
    let slot = &shared.slots[which as usize];
    while !shared.stopping() {
        if !shared.wanted(which) {
            slot.set("off", String::new());
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let outcome = output_session(&shared, which);
        slot.publish(None);
        match outcome {
            Ok(End::Stopped) => continue,
            Ok(End::Missing) => slot.set("missing", String::new()),
            Err(error) => slot.set("error", error.to_string()),
        }
        shared.pause(1500, || shared.wanted(which));
    }
}

/// Plays until the app stops, the output is switched off, the microphone restarts, or the device
/// fails.
fn output_session(shared: &Shared, which: Output) -> Res<End> {
    let slot = &shared.slots[which as usize];
    let enumerator = DeviceEnumerator::new()?;
    let device = match which {
        Output::Cable => match find_cable(&enumerator)? {
            Some(device) => device,
            None => return Ok(End::Missing),
        },
        Output::Monitor => {
            let device = enumerator.get_default_device(Direction::Render)?;
            if is_virtual_cable(&device) {
                return Err("The default speakers are the virtual cable".into());
            }
            device
        }
    };
    let opened = open(&device, Direction::Render)?;
    let render = opened.client.get_audiorenderclient()?;
    let rate = opened.rate;
    let channels = opened.channels;
    let frame_bytes = channels * 4;
    let buffer = opened.buffer_frames;

    // The microphone decides the input rate, so wait until it has been opened.
    while shared.capture_rate.load(Relaxed) == 0 {
        if !shared.wanted(which) {
            return Ok(End::Stopped);
        }
        thread::sleep(Duration::from_millis(20));
    }
    let capture_gen = shared.capture_gen.load(Relaxed);
    let in_rate = shared.capture_rate.load(Relaxed);

    let mut voice = (shared.voices)(which);
    voice.configure(in_rate as f64, rate as f64);
    let ring = Arc::new(Ring::new(in_rate as usize));
    slot.publish(Some(ring.clone()));

    // Keep one period waiting in the device, plus a little in case this thread wakes up late.
    let period = opened.period_frames;
    let spare = period.min(rate * 5 / 1000).max(rate * 2 / 1000);
    let target = (period + spare).min(buffer);

    let mut status = StreamStatus::new("running");
    status.device = device.get_friendlyname().unwrap_or_default();
    status.rate = rate;
    status.period_ms = period as f32 * 1000.0 / rate as f32;
    status.low_latency = opened.low_latency;
    status.device_latency_ms = opened.client.get_stream_latency().unwrap_or(0) as f32 / 10_000.0;
    slot.delay_ms.store(0, Relaxed);
    slot.underruns.store(0, Relaxed);
    *slot.status.lock().unwrap() = status;

    let mut mono = vec![0f32; buffer as usize];
    let mut bytes = vec![0u8; buffer as usize * frame_bytes];
    render.write_to_device(&bytes[..target as usize * frame_bytes], None)?;
    opened.client.start_stream()?;

    let mut delay = 0f64;
    let mut rounds = 0u64;
    let mut silent_waits = 0;
    while shared.wanted(which) && shared.capture_gen.load(Relaxed) == capture_gen {
        if opened.event.wait_for_event(200).is_err() {
            silent_waits += 1;
            if silent_waits > 10 {
                return Err("The device stopped taking sound".into());
            }
            continue;
        }
        silent_waits = 0;
        rounds += 1;

        let padding = opened.client.get_current_padding()?;
        if padding == 0 && rounds > 20 {
            slot.underruns.fetch_add(1, Relaxed);
        }
        let want = target.saturating_sub(padding).min(buffer - padding.min(buffer)) as usize;
        if want == 0 {
            continue;
        }

        ring.pop_all(|samples| voice.write(samples));
        let read_at = voice.read_position();
        voice.read(&mut mono[..want]);

        let (pushed, end_time) = ring.stamp();
        if end_time != 0 {
            let recorded = end_time as f64 - (pushed as f64 - read_at) / in_rate as f64 * 1e7;
            let ms = (now_100ns() as f64 - recorded) / 1e4 + padding as f64 * 1000.0 / rate as f64;
            if (0.0..2000.0).contains(&ms) {
                delay = if delay == 0.0 { ms } else { delay + (ms - delay) * 0.02 };
                slot.delay_ms.store((delay as f32).to_bits(), Relaxed);
            }
        }

        // The voice goes to the front left and right speakers. Any other channels stay silent.
        for (sample, frame) in mono[..want].iter().zip(bytes.chunks_exact_mut(frame_bytes)) {
            let value = sample.clamp(-1.0, 1.0).to_le_bytes();
            for (channel, out) in frame.chunks_exact_mut(4).enumerate() {
                out.copy_from_slice(if channel < 2 { &value } else { &[0; 4] });
            }
        }
        render.write_to_device(&bytes[..want * frame_bytes], None)?;
    }
    let _ = opened.client.stop_stream();
    Ok(End::Stopped)
}
