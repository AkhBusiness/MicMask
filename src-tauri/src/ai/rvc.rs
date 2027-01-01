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

use super::dsp::{pitch_and_sureness, Mel, Noise};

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
pub const HELPERS: [&str; 2] = ["contentvec.onnx", "rmvpe.onnx"];

/// True when a folder has the two helper models.
pub fn has_helpers(folder: &Path) -> bool {
    HELPERS.iter().all(|file| folder.join(file).is_file())
}

/// Learns how high the speaker usually talks, so the pitch can be moved into the range where
/// the chosen voice sounds like itself. A man speaking as a woman is raised, a woman speaking
/// as a man is lowered, without anyone setting it.
///
/// A microphone also hears the room: a fan, keys, a film playing. Three things tell the
/// speaker apart. The pitch model is sure of a voice, a voice lasts, and the speaker is much
/// nearer to the microphone than anything else, so louder.
#[derive(Default)]
pub struct PitchFit {
    /// The voice heard lately: its pitch on a scale where one step is one octave, and its
    /// loudness in decibels.
    heard: VecDeque<(f32, f32)>,
    /// A stretch of voice that is still too short to trust.
    waiting: Vec<(f32, f32)>,
    /// How long the stretch going on now is, in moments.
    stretch: usize,
    middle: Option<f32>,
}

/// One moment of 10 ms as the pitch model heard it.
#[derive(Clone, Copy)]
pub struct Moment {
    /// The pitch in hertz, 0 without voice.
    pub hz: f32,
    /// The loudness in decibels, 0 being the loudest a microphone can give.
    pub level: f32,
    /// How sure the pitch model is, from 0 to 1.
    pub sure: f32,
}

impl PitchFit {
    /// Starts fitting after 0.2 s of voice it trusts, which is about one word, and looks back
    /// over the last 20 s of voice.
    const ENOUGH: usize = 20;
    const KEEP: usize = 2000;
    /// Speech gets 0.8 to 0.9 from the pitch model. Noise taken for a voice gets far less.
    const SURE: f32 = 0.5;
    /// Nothing this faint is someone speaking into the microphone.
    const FAINTEST: f32 = -60.0;
    /// A voice holds its pitch for 0.1 s at least, within 3 semitones from moment to moment.
    const STRETCH: usize = 10;
    const STEP: f32 = 0.25;
    /// The speaker's loud moments set the mark: the 20th loudest, so one bang doesn't. Within
    /// 15 dB under it every moment counts in full, which covers a voice's own loud and soft
    /// moments. Further down it counts a hundred times less for every 10 dB.
    const MARK: usize = Self::ENOUGH;
    const FULL: f32 = 15.0;

    /// Takes some moments of 10 ms, one after the other.
    pub fn hear(&mut self, moments: &[Moment]) {
        let mut learned = false;
        for moment in moments {
            let voice =
                (50.0..800.0).contains(&moment.hz) && moment.sure >= Self::SURE && moment.level >= Self::FAINTEST;
            let now = (moment.hz.max(1.0).log2(), moment.level);
            let last = self.waiting.last().or(self.heard.back()).map_or(now.0, |before| before.0);
            if voice && (self.stretch == 0 || (now.0 - last).abs() < Self::STEP) {
                self.stretch += 1;
                if self.stretch < Self::STRETCH {
                    self.waiting.push(now);
                    continue;
                }
                self.heard.extend(self.waiting.drain(..));
                self.heard.push_back(now);
                learned = true;
            } else {
                // The stretch broke. What waited was too short to be a voice.
                self.waiting.clear();
                self.stretch = 0;
                if voice {
                    self.waiting.push(now);
                    self.stretch = 1;
                }
            }
        }
        while self.heard.len() > Self::KEEP {
            self.heard.pop_front();
        }
        if !learned || self.heard.len() < Self::ENOUGH {
            return;
        }

        let mut levels: Vec<f32> = self.heard.iter().map(|moment| moment.1).collect();
        let (_, mark, _) = levels.select_nth_unstable_by(Self::MARK - 1, |a, b| b.total_cmp(a));
        let mark = *mark;
        // The middle pitch, not the average: a few wrong readings don't move it. Each moment
        // counts by its loudness, so a film in the room gives way as soon as the speaker talks.
        let mut counted: Vec<(f32, f32)> = self
            .heard
            .iter()
            .map(|&(octaves, level)| (octaves, 10f32.powf((level - mark + Self::FULL).min(0.0) / 5.0)))
            .collect();
        counted.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let half = counted.iter().map(|moment| moment.1).sum::<f32>() / 2.0;
        let mut so_far = 0.0;
        for (octaves, weight) in counted {
            so_far += weight;
            if so_far >= half {
                self.middle = Some(octaves);
                break;
            }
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
    /// How sure the pitch model was of each pitch it last gave, from 0 to 1.
    sure: Vec<f32>,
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
        // Our ContentVec file is made for exactly this window, so it has no open length.
        let content = open(&folder.join(HELPERS[0]), None)?;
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
            sure: Vec::new(),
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
        let (pitches, sure) = answer.chunks_exact(360).take(WINDOW_FRAMES).map(pitch_and_sureness).unzip();
        self.sure = sure;
        Ok(pitches)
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
        let moments: Vec<Moment> = (WINDOW_FRAMES - 12..WINDOW_FRAMES - 6)
            .map(|at| {
                let power = window[at * 160..][..160].iter().map(|s| s * s).sum::<f32>() / 160.0;
                Moment { hz: pitches[at], level: 10.0 * power.max(1e-12).log10(), sure: self.sure[at] }
            })
            .collect();
        self.fit.hear(&moments);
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
    use super::{Moment, PitchFit};

    /// `count` moments of a clear voice at one pitch and loudness.
    fn voice(hz: f32, level: f32, count: usize) -> Vec<Moment> {
        vec![Moment { hz, level, sure: 0.85 }; count]
    }

    fn quiet(count: usize) -> Vec<Moment> {
        vec![Moment { hz: 0.0, level: -90.0, sure: 0.0 }; count]
    }

    #[test]
    fn fits_a_low_voice_to_a_high_one_and_back() {
        let mut fit = PitchFit::default();
        // Nothing heard yet, and silence teaches nothing: the pitch is left alone.
        assert_eq!(fit.shift_to(200.0), 0.0);
        fit.hear(&quiet(50));
        assert!(fit.usual().is_none());

        // A voice around 100 Hz, in words with gaps between them.
        for hz in [100.0, 95.0, 106.0, 100.0, 112.0, 100.0, 90.0] {
            fit.hear(&voice(hz, -20.0, 30));
            fit.hear(&quiet(12));
        }
        assert!((fit.usual().unwrap() - 100.0).abs() < 1.0);
        assert!((fit.shift_to(200.0) - 12.0).abs() < 0.2);
        assert!((fit.shift_to(50.0) + 12.0).abs() < 0.2);
    }

    #[test]
    fn follows_a_new_speaker_after_a_while() {
        let mut fit = PitchFit::default();
        fit.hear(&voice(100.0, -20.0, 500));
        // Someone else takes the microphone. After 20 s of their voice the old one is forgotten.
        fit.hear(&quiet(20));
        fit.hear(&voice(220.0, -20.0, 2000));
        assert!((fit.usual().unwrap() - 220.0).abs() < 1.0);
    }

    #[test]
    fn short_and_unsure_sounds_are_not_a_voice() {
        let mut fit = PitchFit::default();
        // Clicks and squeaks: many of them, each shorter than 0.1 s.
        for _ in 0..200 {
            fit.hear(&voice(320.0, -30.0, 6));
            fit.hear(&quiet(20));
        }
        assert!(fit.usual().is_none());
        // A hum the pitch model is not sure of, and a sound too faint to be the speaker.
        fit.hear(&vec![Moment { hz: 300.0, level: -30.0, sure: 0.2 }; 500]);
        fit.hear(&voice(300.0, -75.0, 500));
        assert!(fit.usual().is_none());
        // A pitch that jumps about is not one voice either.
        for i in 0..300 {
            fit.hear(&voice(if i % 2 == 0 { 150.0 } else { 400.0 }, -30.0, 1));
        }
        assert!(fit.usual().is_none());
    }

    #[test]
    fn the_speaker_wins_over_a_film_in_the_room() {
        let mut fit = PitchFit::default();
        // A film plays for a long time before the speaker says anything.
        for _ in 0..50 {
            fit.hear(&voice(300.0, -50.0, 40));
            fit.hear(&quiet(10));
        }
        assert!((fit.usual().unwrap() - 300.0).abs() < 3.0);
        // The speaker's first 0.3 s, 30 dB louder, are enough.
        fit.hear(&voice(100.0, -20.0, 30));
        assert!((fit.usual().unwrap() - 100.0).abs() < 1.0);
        // The film goes on between the speaker's words and changes nothing.
        for _ in 0..20 {
            fit.hear(&quiet(10));
            fit.hear(&voice(300.0, -50.0, 40));
        }
        assert!((fit.usual().unwrap() - 100.0).abs() < 1.0);
    }

    #[test]
    fn one_loud_laugh_does_not_move_it() {
        let mut fit = PitchFit::default();
        for _ in 0..10 {
            fit.hear(&voice(100.0, -20.0, 40));
            fit.hear(&quiet(10));
        }
        fit.hear(&voice(300.0, -8.0, 30));
        assert!((fit.usual().unwrap() - 100.0).abs() < 1.0);
    }
}