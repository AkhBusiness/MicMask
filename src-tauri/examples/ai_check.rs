//! Checks the AI voice on a recording, without a microphone or ears.
//!
//!   cargo run --release --example ai_check -- <models folder> <voice.onnx> <speech.wav> <out.wav> [semitones]
//!
//! The recording (16 kHz, one channel, 16 bit) goes through the same converter the app uses, in
//! the same pieces of 60 ms. Then the models themselves are asked about the result:
//! does it have the pitch it should, and does it still say the same thing?

use std::error::Error;
use std::path::Path;
use std::time::Instant;

use micmask_lib::ai::dsp::To16k;
use micmask_lib::ai::rvc::{Converter, Rvc, BLOCK_16K, BLOCK_OUT, OUT_RATE, WINDOW_16K};

type Res<T> = Result<T, Box<dyn Error>>;

fn read_wav(path: &Path) -> Res<Vec<f32>> {
    let bytes = std::fs::read(path)?;
    let number = |at: usize, size: usize| bytes[at..at + size].iter().rev().fold(0usize, |n, b| n << 8 | *b as usize);
    let mut at = 12;
    let mut format = None;
    while at + 8 <= bytes.len() {
        let (name, size) = (&bytes[at..at + 4], number(at + 4, 4));
        if name == b"fmt " {
            format = Some((number(at + 10, 2), number(at + 12, 4), number(at + 22, 2)));
        }
        if name == b"data" {
            if format != Some((1, 16_000, 16)) {
                return Err(format!("the recording must be 16 kHz, one channel, 16 bit, not {format:?}").into());
            }
            let end = (at + 8 + size).min(bytes.len());
            return Ok(bytes[at + 8..end]
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0)
                .collect());
        }
        at += 8 + size + size % 2;
    }
    Err("no sound found in the recording".into())
}

fn write_wav(path: &Path, sound: &[f32], rate: u32) -> Res<()> {
    let mut bytes = Vec::with_capacity(44 + sound.len() * 2);
    let size = sound.len() as u32 * 2;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&size.to_le_bytes());
    for sample in sound {
        bytes.extend_from_slice(&((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    Ok(std::fs::write(path, bytes)?)
}

fn level(sound: &[f32]) -> f32 {
    (sound.iter().map(|v| v * v).sum::<f32>() / sound.len().max(1) as f32).sqrt()
}

fn middle(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

/// How alike two lists of numbers point, from -1 to 1.
fn alike(a: &[f32], b: &[f32]) -> f32 {
    let (mut both, mut a_size, mut b_size) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        both += x * y;
        a_size += x * x;
        b_size += y * y;
    }
    both / (a_size * b_size + 1e-12).sqrt()
}

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        return Err("use: ai_check <models folder> <voice.onnx> <speech.wav> <out.wav> [semitones]".into());
    }
    let semitones: f32 = args.get(5).map(|s| s.parse()).transpose()?.unwrap_or(0.0);
    let spoken = read_wav(Path::new(&args[3]))?;
    println!("recording: {:.1} s, level {:.3}", spoken.len() as f32 / 16_000.0, level(&spoken));

    let loading = Instant::now();
    let mut converter = Converter::new(Rvc::load(Path::new(&args[1]), &args[2])?);
    println!("models loaded in {:.1} s; the voice is at home at {:?} Hz", loading.elapsed().as_secs_f32(), converter.rvc().home);

    // Through the converter, in the app's pieces.
    let mut converted: Vec<f32> = Vec::new();
    let mut took = Vec::new();
    let mut fitted = 0f32;
    for (number, piece) in spoken.chunks(BLOCK_16K).enumerate() {
        let started = Instant::now();
        converter.push(piece, semitones, |sound, _, _| converted.extend_from_slice(sound))?;
        took.push(started.elapsed().as_secs_f32() * 1000.0);
        // Say when the fitting moves, to see how soon it finds the speaker.
        let now = converter.rvc().shift - semitones;
        if (now - fitted).abs() >= 1.0 {
            let at = (number + 1) * BLOCK_16K;
            println!("  at {:.2} s the fitting moves to {now:+.1} semitones", at as f32 / 16_000.0);
            fitted = now;
        }
    }
    write_wav(Path::new(&args[4]), &converted, OUT_RATE)?;
    println!(
        "fitting: the speaker is usually at {:.0} Hz, so the pitch is moved by {:+.1} semitones, and {semitones:+.1} from the slider",
        converter.rvc().fit.usual().unwrap_or(0.0),
        converter.rvc().shift - semitones
    );
    let warm = took.split_off(took.len().min(5));
    let slowest = warm.iter().copied().fold(0f32, f32::max);
    println!("pieces: {}, each takes {:.1} ms, the slowest {:.1} ms", warm.len(), middle(warm), slowest);

    let peak = converted.iter().fold(0f32, |top, v| top.max(v.abs()));
    println!(
        "result: {:.1} s, level {:.3}, loudest {:.2}, all numbers fine: {}",
        converted.len() as f32 / OUT_RATE as f32,
        level(&converted),
        peak,
        converted.iter().all(|v| v.is_finite())
    );

    // Where pieces meet there must be no jump.
    let usual = middle(converted.windows(2).map(|w| (w[1] - w[0]).abs()).collect());
    let jumps_at = |offset: usize| {
        (1..converted.len() / BLOCK_OUT - 1)
            .filter(|k| {
                let at = k * BLOCK_OUT + offset;
                (converted[at] - converted[at - 1]).abs() > 20.0 * usual.max(1e-4)
            })
            .count()
    };
    // Speech has steep places of its own, so count them in the middle of pieces too. Joins are
    // clean when they show no more of them than the middles do.
    println!(
        "steep places: {} at the {} joins, {} in the middle of pieces",
        jumps_at(0),
        converted.len() / BLOCK_OUT - 2,
        jumps_at(BLOCK_OUT / 2)
    );

    // Bring the result back to 16 kHz and ask the models about both.
    let mut back = Vec::new();
    To16k::new(OUT_RATE).push(&converted, &mut back);
    let rvc = converter.rvc();
    let windows: Vec<usize> = (0..)
        .map(|i| 8000 + i * 12_000)
        .take_while(|at| at + WINDOW_16K + 2000 <= spoken.len().min(back.len()))
        .collect();

    let (mut pitch_in, mut pitch_out) = (Vec::new(), Vec::new());
    for at in &windows {
        pitch_in.extend(rvc.pitches(&spoken[*at..at + WINDOW_16K])?.into_iter().filter(|hz| *hz > 0.0));
        pitch_out.extend(rvc.pitches(&back[*at..at + WINDOW_16K])?.into_iter().filter(|hz| *hz > 0.0));
    }
    let (voiced_in, voiced_out) = (pitch_in.len(), pitch_out.len());
    let (hz_in, hz_out) = (middle(pitch_in), middle(pitch_out));
    println!(
        "pitch: {hz_in:.0} Hz in ({voiced_in} moments with voice), {hz_out:.0} Hz out ({voiced_out}), {:+.1} semitones",
        12.0 * (hz_out / hz_in.max(1.0)).log2()
    );

    // "What is said" is 55 steps of 768 numbers per window. The result lags a little, so try a
    // few lags and take the best. For comparison, the same against sound from a second later.
    let mut best = (0, f32::MIN);
    for lag in [0usize, 160, 320, 480, 640, 800, 960, 1280] {
        let mut sum = 0.0;
        for at in &windows {
            let a = rvc.content(&spoken[*at..at + WINDOW_16K])?;
            let b = rvc.content(&back[at + lag..at + lag + WINDOW_16K])?;
            sum += a.chunks_exact(768).zip(b.chunks_exact(768)).map(|(x, y)| alike(x, y)).sum::<f32>() / 55.0;
        }
        let score = sum / windows.len().max(1) as f32;
        if score > best.1 {
            best = (lag, score);
        }
    }
    let mut other = 0.0;
    let mut pairs = 0;
    for pair in windows.windows(2) {
        let a = rvc.content(&spoken[pair[0]..pair[0] + WINDOW_16K])?;
        let b = rvc.content(&back[pair[1]..pair[1] + WINDOW_16K])?;
        other += a.chunks_exact(768).zip(b.chunks_exact(768)).map(|(x, y)| alike(x, y)).sum::<f32>() / 55.0;
        pairs += 1;
    }
    println!(
        "says the same thing: {:.2} (1 is identical) at a lag of {} ms; against other words: {:.2}",
        best.1,
        best.0 as f32 / 16.0,
        other / pairs.max(1) as f32
    );
    Ok(())
}
