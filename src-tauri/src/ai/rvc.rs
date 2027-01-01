//! RVC: turns what one voice says into another voice.
//!
//! Three models work together, run by ONNX Runtime on the graphics card:
//!
//! 1. ContentVec hears *what* is said, 50 times a second.
//! 2. RMVPE hears the *pitch*, 100 times a second.
//! 3. The voice model speaks it again in its own voice, at 40 kHz.
//!
//! The first two look at the last 1.1 seconds, because they need to hear around a sound to
//! understand it. The voice model only makes the newest 0.3 seconds, which is much less work.

use std::path::Path;
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::ep;
use ort::session::Session;
use ort::value::Tensor;

use super::dsp::{pitch_from_answer, Mel, Noise};

/// The models listen at 16 kHz and the voice model speaks at 40 kHz.
pub const OUT_RATE: u32 = 40_000;
/// A new piece of sound is converted every 60 ms.
pub const BLOCK_16K: usize = 960;
pub const BLOCK_OUT: usize = 2400;
/// What the first two models look at: 1.105 s. ContentVec turns exactly this into 55 steps.
pub const WINDOW_16K: usize = 17_680;
/// The same window in the voice model's frames of 10 ms, and how many of them it makes.
const WINDOW_FRAMES: usize = 110;
const FRAMES: usize = 30;
const CONTENT_SIZE: usize = 768;
const PITCH_COLUMNS: usize = 128;
/// Two pieces are joined over 12 ms, at the best place within 8 ms.
const JOIN: usize = 480;
const SEARCH: usize = 320;

/// The two models every voice needs.
pub const HELPERS: [&str; 2] = ["contentvec-f.onnx", "rmvpe.onnx"];
/// The voice itself: the first of these that is there. The last is RVC's own base model, which
/// is only good for trying the path.
pub const VOICES: [&str; 2] = ["woman.onnx", "base40k_30.onnx"];

/// Which voice file a folder has, if it has everything else too.
pub fn voice_in(folder: &Path) -> Option<&'static str> {
    let complete = HELPERS.iter().all(|file| folder.join(file).is_file());
    VOICES.into_iter().find(|file| complete && folder.join(file).is_file())
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn environment() -> Result<&'static Environment, String> {
    static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENVIRONMENT.get_or_init(|| ort::init().build().map_err(text)).as_ref().map_err(Clone::clone)
}

/// Opens a model on the graphics card. `fixed` pins a length the model leaves open: the card
/// is many times faster when it knows every size beforehand.
fn open(path: &Path, fixed: Option<(&str, usize)>) -> Result<Session, String> {
    let mut builder = Session::builder(environment()?).map_err(text)?;
    if let Some((name, size)) = fixed {
        builder = builder.with_dimension_override(name, size as i64).map_err(text)?;
    }
    // DirectML asks for the first two settings.
    builder = builder
        .with_memory_pattern(false)
        .map_err(text)?
        .with_parallel_execution(false)
        .map_err(text)?
        .with_execution_providers([ep::DirectML::default().build().error_on_failure()])
        .map_err(text)?;
    builder.commit_from_file(path).map_err(text)
}

pub struct Rvc {
    content: Session,
    pitch: Session,
    voice: Session,
    content_in: String,
    pitch_in: String,
    mel: Mel,
    noise: Noise,
    /// The voice file in use.
    pub voice_file: &'static str,
}

impl Rvc {
    /// Loads the three models from a folder. Takes a few seconds.
    pub fn load(folder: &Path) -> Result<Rvc, String> {
        let voice_file = voice_in(folder).ok_or("the model files are not all there")?;
        let content = open(&folder.join(HELPERS[0]), Some(("audio_dynamic_axes_1", WINDOW_16K)))?;
        let pitch = open(&folder.join(HELPERS[1]), Some(("time", PITCH_COLUMNS)))?;
        let voice = open(&folder.join(voice_file), None)?;
        Ok(Rvc {
            content_in: content.inputs()[0].name().to_string(),
            pitch_in: pitch.inputs()[0].name().to_string(),
            content,
            pitch,
            voice,
            mel: Mel::new(),
            noise: Noise::default(),
            voice_file,
        })
    }

    /// What is said in a window of 1.105 s: 55 steps of 768 numbers.
    pub fn content(&mut self, window: &[f32]) -> Result<Vec<f32>, String> {
        let sound = Tensor::from_array(([1usize, WINDOW_16K], window.to_vec().into_boxed_slice())).map_err(text)?;
        let out = self.content.run(ort::inputs![self.content_in.as_str() => sound]).map_err(text)?;
        let (_, steps) = out["unit12"].try_extract_tensor::<f32>().map_err(text)?;
        Ok(steps.to_vec())
    }

    /// The pitch in hertz for each 10 ms of the window, 0 where there is no voice.
    pub fn pitches(&mut self, window: &[f32]) -> Result<Vec<f32>, String> {
        let picture = self.mel.picture(window, PITCH_COLUMNS).into_boxed_slice();
        let picture = Tensor::from_array(([1usize, super::dsp::MELS, PITCH_COLUMNS], picture)).map_err(text)?;
        let out = self.pitch.run(ort::inputs![self.pitch_in.as_str() => picture]).map_err(text)?;
        let (_, answer) = out[0].try_extract_tensor::<f32>().map_err(text)?;
        Ok(answer.chunks_exact(360).take(WINDOW_FRAMES).map(pitch_from_answer).collect())
    }

    /// The newest 0.3 s of the window in the model's voice: 12000 samples at 40 kHz.
    /// `semitones` raises or lowers the pitch.
    pub fn convert(&mut self, window: &[f32], semitones: f32) -> Result<Vec<f32>, String> {
        if window.len() != WINDOW_16K {
            return Err(format!("the window must be {WINDOW_16K} samples, not {}", window.len()));
        }
        let steps = self.content(window)?;
        let pitches = self.pitches(window)?;
        let step_count = steps.len() / CONTENT_SIZE;
        if step_count == 0 || pitches.len() < WINDOW_FRAMES {
            return Err("a model gave a shorter answer than expected".into());
        }

        // The voice model wants both at 100 frames a second, so each step of "what is said"
        // is used twice.
        let mut phone = vec![0f32; FRAMES * CONTENT_SIZE];
        let mut pitch_hz = vec![0f32; FRAMES];
        let mut pitch_number = vec![1i64; FRAMES];
        // The model also wants the pitch as a number from 1 to 255 on a scale that follows
        // hearing, between 50 and 1100 Hz.
        let scale = |hz: f32| 1127.0 * (1.0 + hz / 700.0).ln();
        let (lowest, highest) = (scale(50.0), scale(1100.0));
        let raise = 2f32.powf(semitones / 12.0);
        for frame in 0..FRAMES {
            let at = WINDOW_FRAMES - FRAMES + frame;
            let step = (at / 2).min(step_count - 1);
            phone[frame * CONTENT_SIZE..][..CONTENT_SIZE]
                .copy_from_slice(&steps[step * CONTENT_SIZE..][..CONTENT_SIZE]);
            let hz = pitches[at] * raise;
            pitch_hz[frame] = hz;
            if hz > 0.0 {
                let number = (scale(hz) - lowest) * 254.0 / (highest - lowest) + 1.0;
                pitch_number[frame] = number.round().clamp(1.0, 255.0) as i64;
            }
        }
        let noise: Vec<f32> = (0..192 * FRAMES).map(|_| self.noise.bell() * 0.666_66).collect();

        let out = self
            .voice
            .run(ort::inputs![
                "phone" => Tensor::from_array(([1usize, FRAMES, CONTENT_SIZE], phone.into_boxed_slice())).map_err(text)?,
                "phone_lengths" => Tensor::from_array(([1usize], vec![FRAMES as i64].into_boxed_slice())).map_err(text)?,
                "pitch" => Tensor::from_array(([1usize, FRAMES], pitch_number.into_boxed_slice())).map_err(text)?,
                "pitchf" => Tensor::from_array(([1usize, FRAMES], pitch_hz.into_boxed_slice())).map_err(text)?,
                "ds" => Tensor::from_array(([1usize], vec![0i64].into_boxed_slice())).map_err(text)?,
                "rnd" => Tensor::from_array(([1usize, 192, FRAMES], noise.into_boxed_slice())).map_err(text)?,
            ])
            .map_err(text)?;
        let (_, sound) = out[0].try_extract_tensor::<f32>().map_err(text)?;
        if sound.len() != FRAMES * 400 {
            return Err(format!("the voice model gave {} samples, not {}", sound.len(), FRAMES * 400));
        }
        Ok(sound.to_vec())
    }
}

/// Feeds RVC a running stream: takes sound at 16 kHz as it comes and gives back pieces of 60 ms
/// at 40 kHz that follow each other without a click.
pub struct Converter {
    rvc: Rvc,
    /// The last 1.105 s, the newest sample last.
    window: Vec<f32>,
    /// How much of the window is new since the last piece.
    fresh: usize,
    /// The start of the next piece, already made, to blend into it.
    kept: Vec<f32>,
}

impl Converter {
    pub fn new(rvc: Rvc) -> Converter {
        Converter { rvc, window: vec![0.0; WINDOW_16K], fresh: 0, kept: vec![0.0; JOIN] }
    }

    /// The models themselves, for checks that want to listen with them.
    pub fn rvc(&mut self) -> &mut Rvc {
        &mut self.rvc
    }

    /// Forgets the sound heard so far, after a break.
    pub fn reset(&mut self) {
        self.window.fill(0.0);
        self.kept.fill(0.0);
        self.fresh = 0;
    }

    fn slide(&mut self, sound: &[f32]) {
        let count = sound.len();
        self.window.copy_within(count.., 0);
        self.window[WINDOW_16K - count..].copy_from_slice(sound);
    }

    /// Hears sound without converting it. Used to catch up after falling behind.
    pub fn skip(&mut self, sound: &[f32]) {
        for piece in sound.chunks(WINDOW_16K) {
            self.slide(piece);
        }
        self.fresh = 0;
    }

    /// Takes sound at 16 kHz. For every 60 ms collected, `emit` gets the piece at 40 kHz, how
    /// many of the samples just taken were still waiting behind it, and how many seconds of its
    /// newest sound are held back for the next piece.
    pub fn push(
        &mut self,
        sound: &[f32],
        semitones: f32,
        mut emit: impl FnMut(&[f32], usize, f32),
    ) -> Result<(), String> {
        let mut rest = sound;
        while !rest.is_empty() {
            let take = (BLOCK_16K - self.fresh).min(rest.len());
            let (now, later) = rest.split_at(take);
            self.slide(now);
            self.fresh += take;
            rest = later;
            if self.fresh < BLOCK_16K {
                continue;
            }
            self.fresh = 0;

            let made = self.rvc.convert(&self.window, semitones)?;
            // Of the new sound, use 60 ms and keep 12 ms for the next join. Start where it
            // looks most like what was kept last time, so the join can't be heard.
            let earliest = made.len() - (BLOCK_OUT + JOIN + SEARCH);
            let mut best = (0, f32::MIN);
            for shift in 0..=SEARCH {
                let candidate = &made[earliest + shift..][..JOIN];
                let (mut both, mut energy) = (0f32, 1e-9f32);
                for (a, b) in candidate.iter().zip(&self.kept) {
                    both += a * b;
                    energy += a * a;
                }
                let score = both / energy.sqrt();
                if score > best.1 {
                    best = (shift, score);
                }
            }
            let start = earliest + best.0;
            let mut piece = made[start..start + BLOCK_OUT].to_vec();
            for (i, sample) in piece[..JOIN].iter_mut().enumerate() {
                let new_share = (std::f32::consts::FRAC_PI_2 * i as f32 / JOIN as f32).sin().powi(2);
                *sample = self.kept[i] * (1.0 - new_share) + *sample * new_share;
            }
            self.kept.copy_from_slice(&made[start + BLOCK_OUT..][..JOIN]);
            let held_back = (made.len() - (start + BLOCK_OUT)) as f32 / OUT_RATE as f32;
            emit(&piece, rest.len(), held_back);
        }
        Ok(())
    }
}
