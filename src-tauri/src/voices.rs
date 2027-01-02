//! The ready voices: robot, radio, monster and child.
//!
//! Each is the deeper/higher voice from `pitch`, followed by a "color" that works on one sample
//! at a time, so a ready voice adds no delay of its own.
//!
//! The AI voice is different: it comes from the worker in `ai`, in pieces, and is slower.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;

use lms_mic::Voice;

use crate::ai::rvc::OUT_RATE;
use crate::ai::{AiEngine, AiStatus, Tap};
use crate::pitch::PitchVoice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No color: only the slider's pitch.
    Plain = 0,
    Robot = 1,
    Radio = 2,
    Monster = 3,
    Child = 4,
    /// The AI voices. The pitch is fitted to them by itself, and the slider moves it from there.
    Woman = 5,
    Man = 6,
}

impl Kind {
    pub const ALL: [Kind; 7] =
        [Kind::Plain, Kind::Robot, Kind::Radio, Kind::Monster, Kind::Child, Kind::Woman, Kind::Man];

    /// The name the window uses. Anything unknown is the plain voice.
    pub fn from_name(name: &str) -> Kind {
        match name {
            "robot" => Kind::Robot,
            "radio" => Kind::Radio,
            "monster" => Kind::Monster,
            "child" => Kind::Child,
            "woman" => Kind::Woman,
            "man" => Kind::Man,
            _ => Kind::Plain,
        }
    }

    fn from_number(number: u32) -> Kind {
        Kind::ALL.into_iter().find(|kind| *kind as u32 == number).unwrap_or(Kind::Plain)
    }

    /// The model file of an AI voice. The other voices have none.
    pub fn ai_file(self) -> Option<&'static str> {
        match self {
            Kind::Woman => Some("woman.onnx"),
            Kind::Man => Some("man.onnx"),
            _ => None,
        }
    }

    /// The pitch a ready voice always uses, in semitones. The plain voice and the AI voice
    /// follow the slider.
    pub fn semitones(self) -> Option<f32> {
        match self {
            Kind::Plain | Kind::Woman | Kind::Man => None,
            Kind::Robot | Kind::Radio => Some(0.0),
            Kind::Monster => Some(-7.0),
            Kind::Child => Some(7.0),
        }
    }
}

/// What the window chose. Both outputs read it.
#[derive(Clone)]
pub struct Choice {
    ratio: Arc<AtomicU32>,
    kind: Arc<AtomicU32>,
    ai: Arc<AiEngine>,
}

impl Default for Choice {
    fn default() -> Choice {
        Choice {
            ratio: Arc::new(AtomicU32::new(1f32.to_bits())),
            kind: Arc::new(AtomicU32::new(Kind::Plain as u32)),
            ai: Arc::new(AiEngine::default()),
        }
    }
}

impl Choice {
    /// `slider` is -12 (deepest) to 12 (highest) and only counts for the plain voice.
    /// When off, the voice passes unchanged.
    pub fn set(&self, on: bool, kind: Kind, slider: f32) {
        let kind = if on { kind } else { Kind::Plain };
        let slider = if on && slider.is_finite() { slider.clamp(-12.0, 12.0) } else { 0.0 };
        // The AI voice changes the pitch itself, so the plain pitch stays at normal for it.
        let semitones = if kind.ai_file().is_some() { 0.0 } else { kind.semitones().unwrap_or(slider) };
        self.ratio.store(2f32.powf(semitones / 12.0).to_bits(), Relaxed);
        self.kind.store(kind as u32, Relaxed);
        self.ai.set(kind.ai_file(), slider);
    }

    pub fn ai_status(&self) -> AiStatus {
        self.ai.status()
    }

    /// Says where the AI voice files are. False when the folder doesn't have them.
    pub fn set_models_folder(&self, folder: std::path::PathBuf) -> bool {
        self.ai.set_folder(folder)
    }

    /// The AI engine, to tell it where fetched files go and when they have arrived.
    pub fn ai(&self) -> Arc<AiEngine> {
        self.ai.clone()
    }

    /// A voice for one output that follows this choice.
    pub fn voice(&self) -> MaskVoice {
        MaskVoice {
            pitch: PitchVoice::new(self.ratio.clone(), 1.0),
            kind: self.kind.clone(),
            color: Color::new(48_000.0),
            tap: self.ai.listen(),
            ai: self.ai.clone(),
            from_ai: PitchVoice::new(Arc::new(AtomicU32::new(1f32.to_bits())), 1.0),
            in_rate: 48_000.0,
            written: 0,
            on_ai: false,
        }
    }
}

pub struct MaskVoice {
    pitch: PitchVoice,
    kind: Arc<AtomicU32>,
    color: Color,
    ai: Arc<AiEngine>,
    tap: Tap,
    /// Brings the AI voice's 40 kHz to the output's rate, and rides out its arriving in pieces.
    from_ai: PitchVoice,
    in_rate: f64,
    written: u64,
    on_ai: bool,
}

impl Voice for MaskVoice {
    fn configure(&mut self, in_rate: f64, out_rate: f64) {
        self.pitch.configure(in_rate, out_rate);
        self.from_ai.configure(OUT_RATE as f64, out_rate);
        self.color = Color::new(out_rate as f32);
        self.in_rate = in_rate;
        self.written = 0;
        self.ai.set_in_rate(in_rate as u32);
    }

    fn write(&mut self, input: &[f32]) {
        self.written += input.len() as u64;
        self.pitch.write(input);
        if Kind::from_number(self.kind.load(Relaxed)).ai_file().is_some() {
            self.ai.feed(self.tap.id, input);
        }
    }

    fn read(&mut self, out: &mut [f32]) {
        let kind = Kind::from_number(self.kind.load(Relaxed));
        if kind.ai_file().is_some() {
            self.on_ai = true;
            if self.ai.ready() {
                let from_ai = &mut self.from_ai;
                self.tap.ring.pop_all(|sound| from_ai.write(sound));
                self.from_ai.read(out);
            } else {
                // Still loading, or it cannot run. Say nothing rather than let the real voice out.
                self.tap.ring.pop_all(|_| {});
                out.fill(0.0);
            }
            return;
        }
        if self.on_ai {
            self.on_ai = false;
            self.tap.ring.pop_all(|_| {});
        }
        self.pitch.read(out);
        self.color.apply(kind, out);
    }

    fn read_position(&self) -> f64 {
        if self.on_ai {
            // The AI voice is this far behind the microphone: the age of its newest sound,
            // plus what of it is still waiting to be played.
            let behind = self.ai.age() + self.from_ai.waiting() / OUT_RATE as f64;
            self.written as f64 - behind * self.in_rate
        } else {
            self.pitch.read_position()
        }
    }
}

/// A small filter that lets some tones through more than others.
#[derive(Clone, Copy)]
struct Filter {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Filter {
    fn new(b: [f32; 3], a: [f32; 3]) -> Filter {
        Filter { b: [b[0] / a[0], b[1] / a[0], b[2] / a[0]], a: [a[1] / a[0], a[2] / a[0]], z: [0.0; 2] }
    }

    /// Keeps the tones below `freq`.
    fn low_pass(rate: f32, freq: f32) -> Filter {
        let (sin, cos) = (TAU * freq / rate).sin_cos();
        let alpha = sin / 1.414;
        Filter::new([(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    /// Keeps the tones above `freq`.
    fn high_pass(rate: f32, freq: f32) -> Filter {
        let (sin, cos) = (TAU * freq / rate).sin_cos();
        let alpha = sin / 1.414;
        Filter::new([(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    /// Makes the tones below `freq` louder by `decibels`.
    fn low_shelf(rate: f32, freq: f32, decibels: f32) -> Filter {
        let amp = 10f32.powf(decibels / 40.0);
        let (sin, cos) = (TAU * freq / rate).sin_cos();
        let beta = 2.0 * amp.sqrt() * sin / 2.0 * 2f32.sqrt();
        Filter::new(
            [
                amp * ((amp + 1.0) - (amp - 1.0) * cos + beta),
                2.0 * amp * ((amp - 1.0) - (amp + 1.0) * cos),
                amp * ((amp + 1.0) - (amp - 1.0) * cos - beta),
            ],
            [(amp + 1.0) + (amp - 1.0) * cos + beta, -2.0 * ((amp - 1.0) + (amp + 1.0) * cos), (amp + 1.0) + (amp - 1.0) * cos - beta],
        )
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// What turns the pitched voice into a robot, a radio or a monster.
struct Color {
    rate: f32,
    kind: Kind,
    /// Where the robot's hum or the monster's growl is in its wave, 0 to 1.
    wave: f32,
    echo: Vec<f32>,
    echo_at: usize,
    filters: Vec<Filter>,
}

impl Color {
    fn new(rate: f32) -> Color {
        Color { rate, kind: Kind::Plain, wave: 0.0, echo: Vec::new(), echo_at: 0, filters: Vec::new() }
    }

    fn start(&mut self, kind: Kind) {
        let rate = self.rate;
        self.kind = kind;
        self.wave = 0.0;
        self.echo_at = 0;
        // The robot's metal ring: a very short echo, 8 ms.
        self.echo = if kind == Kind::Robot { vec![0.0; (rate * 0.008) as usize] } else { Vec::new() };
        self.filters = match kind {
            Kind::Plain | Kind::Robot | Kind::Woman | Kind::Man => vec![],
            // A small speaker: no deep and no bright tones. The last filter softens the crackle.
            Kind::Radio => vec![
                Filter::high_pass(rate, 350.0),
                Filter::high_pass(rate, 350.0),
                Filter::low_pass(rate, 3000.0),
                Filter::low_pass(rate, 3000.0),
                Filter::low_pass(rate, 3400.0),
            ],
            Kind::Monster => vec![Filter::low_shelf(rate, 220.0, 7.0)],
            Kind::Child => vec![Filter::high_pass(rate, 220.0)],
        };
    }

    fn apply(&mut self, kind: Kind, sound: &mut [f32]) {
        if kind != self.kind {
            self.start(kind);
        }
        match kind {
            Kind::Plain | Kind::Woman | Kind::Man => {}
            Kind::Robot => {
                // Multiplying by a steady 70 Hz hum takes the melody out of the voice.
                let step = 70.0 / self.rate;
                for sample in sound {
                    let hummed = *sample * (self.wave * TAU).sin() * 1.4;
                    self.wave = (self.wave + step).fract();
                    let ringing = hummed + 0.5 * self.echo[self.echo_at];
                    self.echo[self.echo_at] = ringing;
                    self.echo_at = (self.echo_at + 1) % self.echo.len();
                    *sample = ringing * 0.7;
                }
            }
            Kind::Radio => {
                let (band, soften) = self.filters.split_at_mut(4);
                for sample in sound {
                    let mut value = *sample;
                    for filter in band.iter_mut() {
                        value = filter.run(value);
                    }
                    // Pushed too loud, like a cheap radio.
                    *sample = soften[0].run((value * 4.0).tanh()) * 0.6;
                }
            }
            Kind::Monster => {
                // A slow 32 Hz tremble makes the growl.
                let step = 32.0 / self.rate;
                for sample in sound {
                    let deep = self.filters[0].run(*sample);
                    let growl = deep * (1.0 + 0.45 * (self.wave * TAU).sin());
                    self.wave = (self.wave + step).fract();
                    *sample = (growl * 1.5).tanh() * 0.8;
                }
            }
            Kind::Child => {
                for sample in sound {
                    *sample = self.filters[0].run(*sample);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn tone(freq: f32, size: f32) -> Vec<f32> {
        (0..RATE as usize).map(|n| (n as f32 * freq * TAU / RATE).sin() * size).collect()
    }

    /// How much of one tone is in the sound, as the size of its wave.
    fn amount(sound: &[f32], freq: f32) -> f32 {
        let (mut sin, mut cos) = (0f32, 0f32);
        for (n, sample) in sound.iter().enumerate() {
            let angle = n as f32 * freq * TAU / RATE;
            sin += sample * angle.sin();
            cos += sample * angle.cos();
        }
        2.0 * (sin * sin + cos * cos).sqrt() / sound.len() as f32
    }

    fn colored(kind: Kind, mut sound: Vec<f32>) -> Vec<f32> {
        let mut color = Color::new(RATE);
        for block in sound.chunks_mut(128) {
            color.apply(kind, block);
        }
        sound
    }

    #[test]
    fn every_voice_gives_sound_that_is_not_too_loud() {
        for kind in Kind::ALL {
            // A loud voice: a 150 Hz wave with its overtones.
            let mut voice = tone(150.0, 0.5);
            for (sample, over) in voice.iter_mut().zip(tone(450.0, 0.3)) {
                *sample += over;
            }
            let sound = colored(kind, voice);
            let loudest = sound.iter().fold(0f32, |top, v| top.max(v.abs()));
            let level = (sound.iter().map(|v| v * v).sum::<f32>() / sound.len() as f32).sqrt();
            println!("{kind:?}: loudest {loudest:.2}, level {level:.2}");
            assert!(sound.iter().all(|v| v.is_finite()), "{kind:?} broke");
            assert!(loudest <= 1.0, "{kind:?} is too loud");
            assert!(level > 0.1, "{kind:?} is too quiet");
        }
    }

    #[test]
    fn radio_keeps_only_the_middle() {
        let through = |freq| amount(&colored(Kind::Radio, tone(freq, 0.01)), freq);
        let (deep, middle, bright) = (through(80.0), through(1000.0), through(8000.0));
        println!("radio: 80 Hz {deep:.5}, 1000 Hz {middle:.5}, 8000 Hz {bright:.5}");
        assert!(deep < middle / 10.0 && bright < middle / 10.0);
    }

    #[test]
    fn robot_takes_the_melody_out() {
        let sound = colored(Kind::Robot, tone(200.0, 0.5));
        let (kept, below, above) = (amount(&sound, 200.0), amount(&sound, 130.0), amount(&sound, 270.0));
        println!("robot: 200 Hz {kept:.3}, 130 Hz {below:.3}, 270 Hz {above:.3}");
        assert!(kept < 0.02 && below > 0.1 && above > 0.1);
    }

    #[test]
    fn switched_off_is_the_plain_voice() {
        let choice = Choice::default();
        choice.set(true, Kind::Monster, 3.0);
        assert!(f32::from_bits(choice.ratio.load(Relaxed)) < 0.7);
        choice.set(false, Kind::Monster, 3.0);
        assert_eq!(f32::from_bits(choice.ratio.load(Relaxed)), 1.0);
        assert_eq!(choice.kind.load(Relaxed), Kind::Plain as u32);
        choice.set(true, Kind::Plain, 12.0);
        assert_eq!(f32::from_bits(choice.ratio.load(Relaxed)), 2.0);
    }
}
