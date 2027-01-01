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

use std::collections::VecDeque;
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

/// True when a folder has the two helper models.
pub fn has_helpers(folder: &Path) -> bool {
    HELPERS.iter().all(|file| folder.join(file).is_file())
}

/// Learns how high the speaker usually talks, so the pitch can be moved into the range where
/// the chosen voice sounds like itself. A man speaking as a woman is raised, a woman speaking
/// as a man is lowered, without anyone setting it.
#[derive(Default)]
pub struct PitchFit {
    /// The pitches heard lately, on a scale where one step is one octave.
    heard: VecDeque<f32>,
    middle: Option<f32>,
}

impl PitchFit {
    /// Starts fitting after 0.4 s of voice, and looks back over the last 20 s of voice.
    const ENOUGH: usize = 40;
    const KEEP: usize = 2000;

    /// Takes the pitch of some moments of 10 ms, in hertz. Moments without voice are 0.
    pub fn hear(&mut self, pitches: &[f32]) {
        let before = self.heard.len();
        self.heard.extend(pitches.iter().filter(|hz| (50.0..800.0).contains(*hz)).map(|hz| hz.log2()));
        if self.heard.len() == before {
            return;
        }
        while self.heard.len() > Self::KEEP {
            self.heard.pop_front();
        }
        if self.heard.len() >= Self::ENOUGH {
            // The middle one, not the average: a few wrong readings don't move it.
            let mut sorted: Vec<f32> = self.heard.iter().copied().collect();
            let half = sorted.len() / 2;
            sorted.select_nth_unstable_by(half, f32::total_cmp);
            self.middle = Some(sorted[half]);
        }
    }

    /// The speaker's usual pitch in hertz, once enough has been heard.
    pub fn usual(&self) -> Option<f32> {
        self.middle.map(|octaves| 2f32.powf(octaves))
    }

    /// How many semitones to move the speaker so that their usual pitch lands on `home`.
    pub fn shift_to(&self, home: f32) -> f32 {
        self.middle.map_or(0.0, |octaves| 12.0 * (home.log2() - octaves))
    }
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
    pub voice_file: String,
    /// The pitch where this voice sounds like itself, in hertz, when its file says so.
    pub home: Option<f32>,
    /// What has been learned about the speaker's own pitch.
    pub fit: PitchFit,
    /// The semitones the pitch was moved by in the last piece, fitting and slider together.
    pub shift: f32,
}

/// Opens a voice file and reads the pitch it is at home at, which `export_voice.py` notes in it.
fn open_voice(path: &Path) -> Result<(Session, Option<f32>), String> {
    let voice = open(path, None)?;
    let home = voice.metadata().ok().and_then(|notes| notes.custom("micmask.pitch")).and_then(|hz| hz.parse().ok());
    Ok((voice, home))
}

impl Rvc {
    /// Loads the two helper models and a voice from a folder. Takes a few seconds.
    pub fn load(folder: &Path, voice_file: &str) -> Result<Rvc, String> {
        let content = open(&folder.join(HELPERS[0]), Some(("audio_dynamic_axes_1", WINDOW_16K)))?;
        let pitch = open(&folder.join(HELPERS[1]), Some(("time", PITCH_COLUMNS)))?;
        let (voice, home) = open_voice(&folder.join(voice_file))?;
        Ok(Rvc {
            content_in: content.inputs()[0].name().to_string(),
            pitch_in: pitch.inputs()[0].name().to_string(),
            content,
            pitch,
            voice,
            mel: Mel::new(),
            noise: Noise::default(),
            voice_file: voice_file.to_string(),
            home,
            fit: PitchFit::default(),
            shift: 0.0,
        })
    }

    /// Changes to another voice. The helper models and what is known of the speaker stay.
    pub fn set_voice(&mut self, folder: &Path, voice_file: &str) -> Result<(), String> {
        let (voice, home) = open_voice(&folder.join(voice_file))?;
        self.voice = voice;
        self.home = home;
        self.voice_file = voice_file.to_string();
        Ok(())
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
    /// The pitch is first fitted to the voice, then raised or lowered by `semitones`.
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
        // Learn the speaker's pitch from 60 ms that are new but already have some sound after
        // them, which makes the pitch model surer of them.
        self.fit.hear(&pitches[WINDOW_FRAMES - 12..WINDOW_FRAMES - 6]);
        self.shift = semitones + self.home.map_or(0.0, |home| self.fit.shift_to(home));
        let raise = 2f32.powf(self.shift / 12.0);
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

#[cfg(test)]
mod tests {
    use super::PitchFit;

    #[test]
    fn fits_a_low_voice_to_a_high_one_and_back() {
        let mut fit = PitchFit::default();
        // Nothing heard yet, and silence teaches nothing: the pitch is left alone.
        assert_eq!(fit.shift_to(200.0), 0.0);
        fit.hear(&[0.0; 50]);
        assert!(fit.usual().is_none());

        // A voice around 100 Hz, with a few readings that are wrong by an octave.
        let mut heard = vec![100.0; 60];
        heard.extend([200.0; 5]);
        heard.extend([95.0; 10]);
        heard.extend([106.0; 10]);
        fit.hear(&heard);
        assert!((fit.usual().unwrap() - 100.0).abs() < 1.0);
        assert!((fit.shift_to(200.0) - 12.0).abs() < 0.2);
        assert!((fit.shift_to(50.0) + 12.0).abs() < 0.2);
    }

    #[test]
    fn follows_a_new_speaker_after_a_while() {
        let mut fit = PitchFit::default();
        fit.hear(&vec![100.0; 500]);
        // Someone else takes the microphone. After 20 s of their voice the old one is forgotten.
        fit.hear(&vec![220.0; 2000]);
        assert!((fit.usual().unwrap() - 220.0).abs() < 1.0);
    }
}