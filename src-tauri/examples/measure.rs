//! Measures MicMask's delay on this PC. Nothing is saved: the sound is compared in memory.
//!
//!   cargo run --release --example measure -- [semitones ...] [--gain 0.01]
//!
//! It runs the same sound path as the app, with "hear myself" on but very quiet, and for each
//! pitch prints the delay the app works out for itself. At pitch 0 it also measures for real: it
//! records the microphone and what comes out (the speakers' own signal, and "CABLE Output" when
//! VB-CABLE is installed) and finds how far apart the two are.

use std::error::Error;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use lms_mic::{Engine, StreamStatus, Voice};
use micmask_lib::pitch::PitchVoice;
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

type Res<T> = Result<T, Box<dyn Error + Send + Sync>>;

const RATE: usize = 48_000;

#[derive(Clone, Copy)]
enum Source {
    Microphone,
    Speakers,
    CableOutput,
}

struct Take {
    samples: Vec<f32>,
    /// When sample 0 was recorded, in seconds of the performance counter.
    start: f64,
}

fn record(source: Source, seconds: f64) -> Res<Take> {
    let _ = windows_core::init_mta();
    let enumerator = DeviceEnumerator::new()?;
    let device = match source {
        Source::Microphone => enumerator.get_default_device(Direction::Capture)?,
        // Recording a playing device gives back what is being played into it.
        Source::Speakers => enumerator.get_default_device(Direction::Render)?,
        Source::CableOutput => {
            let mut found = None;
            for device in &enumerator.get_device_collection(Direction::Capture)? {
                let device = device?;
                if device.get_friendlyname()?.starts_with("CABLE Output") {
                    found = Some(device);
                }
            }
            found.ok_or("CABLE Output not found")?
        }
    };
    let mut client = device.get_iaudioclient()?;
    let channels = client.get_mixformat()?.get_nchannels() as usize;
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE, channels, None);
    let mode = StreamMode::PollingShared { autoconvert: true, buffer_duration_hns: 2_000_000 };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let capture = client.get_audiocaptureclient()?;

    let frame_bytes = channels * 4;
    let mut bytes = vec![0u8; RATE * frame_bytes];
    let mut samples = Vec::new();
    let mut starts = Vec::new();
    client.start_stream()?;
    let until = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(3));
        while capture.get_next_packet_size()?.is_some_and(|frames| frames > 0) {
            let (frames, info) = capture.read_from_device(&mut bytes)?;
            if frames == 0 {
                break;
            }
            if info.timestamp != 0 {
                starts.push(info.timestamp as f64 / 1e7 - samples.len() as f64 / RATE as f64);
            }
            for frame in bytes[..frames as usize * frame_bytes].chunks_exact(frame_bytes) {
                let sum: f32 = frame
                    .chunks_exact(4)
                    .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
                    .sum();
                samples.push(sum / channels as f32);
            }
        }
    }
    client.stop_stream()?;
    if starts.is_empty() {
        return Err("no sound was recorded".into());
    }
    // Each packet gives its own idea of when sample 0 was. The middle one ignores the odd ones.
    starts.sort_by(f64::total_cmp);
    let mean = samples.iter().sum::<f32>() / samples.len().max(1) as f32;
    for sample in &mut samples {
        *sample -= mean;
    }
    Ok(Take { samples, start: starts[starts.len() / 2] })
}

/// How far `out` is behind `mic` in one window of `out`, in ms, and how alike they are (0 to 1).
fn delay(mic: &Take, out: &Take, from: usize, len: usize) -> Option<(f64, f32)> {
    let same_moment = ((out.start - mic.start) * RATE as f64).round() as i64;
    let y = out.samples.get(from..from + len)?;
    let y_energy: f32 = y.iter().map(|v| v * v).sum();
    let mut best: Option<(usize, f32)> = None;
    for lag in 0..RATE * 300 / 1000 {
        let start = from as i64 + same_moment - lag as i64;
        if start < 0 {
            continue;
        }
        let Some(x) = mic.samples.get(start as usize..start as usize + len) else { continue };
        let (mut both, mut x_energy) = (0f32, 0f32);
        for (a, b) in x.iter().zip(y) {
            both += a * b;
            x_energy += a * a;
        }
        let score = both / (x_energy * y_energy + 1e-20).sqrt();
        if best.is_none_or(|(_, top)| score > top) {
            best = Some((lag, score));
        }
    }
    best.map(|(lag, score)| (lag as f64 * 1000.0 / RATE as f64, score))
}

fn compare(name: &str, mic: &Take, out: Res<Take>) {
    let out = match out {
        Ok(out) => out,
        Err(error) => return println!("  {name}: could not record ({error})"),
    };
    let mut found = Vec::new();
    for window in 1..5 {
        if let Some((ms, likeness)) = delay(mic, &out, window * RATE, RATE) {
            println!("  {name}: second {window}: {ms:6.1} ms   (likeness {likeness:.2})");
            if likeness > 0.5 {
                found.push(ms);
            }
        }
    }
    if found.is_empty() {
        println!("  {name}: no clear match. Is the microphone muted?");
    } else {
        found.sort_by(f64::total_cmp);
        println!("  {name}: MEASURED {:.1} ms", found[found.len() / 2]);
    }
}

fn show(name: &str, s: &StreamStatus) {
    print!("  {name:<8} {:<8}", s.state);
    if s.state == "running" {
        print!(
            " {} Hz, every {:.2} ms{}, device adds {:.1} ms",
            s.rate,
            s.period_ms,
            if s.low_latency { " (fast mode)" } else { "" },
            s.device_latency_ms
        );
        if name != "mic" {
            print!(", app delay {:.1} ms, ran dry {} times", s.delay_ms, s.underruns);
        }
        print!("  [{}]", s.device);
    } else if !s.detail.is_empty() {
        print!(" {}", s.detail);
    }
    println!();
}

fn main() -> Res<()> {
    let mut semitones = Vec::new();
    let mut gain = 0.01f32;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--gain" {
            gain = args.next().ok_or("--gain needs a number")?.parse()?;
        } else {
            semitones.push(arg.parse::<f32>()?);
        }
    }
    if semitones.is_empty() {
        semitones.push(0.0);
    }

    println!("Microphones:");
    for mic in lms_mic::list_microphones()? {
        println!("  {}{}", mic.name, if mic.is_default { "  (default)" } else { "" });
    }

    let ratio = Arc::new(AtomicU32::new(1f32.to_bits()));
    let for_voices = ratio.clone();
    let engine = Engine::new(Arc::new(move |_| {
        Box::new(PitchVoice::new(for_voices.clone(), gain)) as Box<dyn Voice>
    }));
    engine.set_monitor(true);
    thread::sleep(Duration::from_secs(2));

    for pitch in semitones {
        ratio.store(2f32.powf(pitch / 12.0).to_bits(), Relaxed);
        println!("\nPitch {pitch:+} semitones");
        thread::sleep(Duration::from_secs(4));
        let status = engine.status();
        show("mic", &status.mic);
        show("cable", &status.cable);
        show("speakers", &status.monitor);

        if pitch == 0.0 {
            let takes: Vec<_> = [Source::Microphone, Source::Speakers, Source::CableOutput]
                .into_iter()
                .map(|source| thread::spawn(move || record(source, 6.0)))
                .collect();
            let mut takes = takes.into_iter().map(|t| t.join().expect("a recorder crashed"));
            let (mic, speakers, cable) = (takes.next().unwrap(), takes.next().unwrap(), takes.next().unwrap());
            match mic {
                Ok(mic) => {
                    compare("to speakers", &mic, speakers);
                    if status.cable.state == "running" {
                        compare("to CABLE Output", &mic, cable);
                    }
                }
                Err(error) => println!("  could not record the microphone ({error})"),
            }
        } else {
            thread::sleep(Duration::from_secs(3));
        }
        let status = engine.status();
        show("cable", &status.cable);
        show("speakers", &status.monitor);
    }
    Ok(())
}
