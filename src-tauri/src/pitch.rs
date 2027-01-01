//! The deeper/higher voice.
//!
//! It plays the microphone's sound back a little faster (higher) or slower (deeper). Playing
//! faster uses sound up quicker than it arrives, and playing slower lets it pile up, so every few
//! milliseconds the reader jumps back or forward by one or two waves of the voice. The jump goes
//! to the place that looks most like where it is now, and the two are blended, so it isn't heard.
//!
//! This works on the sound itself, with no analysis window to fill first, which keeps the delay
//! low. With the pitch at normal nothing jumps: the reader only nudges its speed by a fraction of
//! a percent to follow the difference between the microphone's clock and the output's.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;

use lms_mic::Voice;

/// The reader needs one sample behind and two ahead to draw a smooth curve.
const GUARD: f64 = 3.0;

pub struct PitchVoice {
    /// The wanted pitch as a factor, stored as the bits of an `f32`. 1.0 leaves the voice as it is.
    ratio: Arc<AtomicU32>,
    gain: f32,
    in_rate: f64,
    out_rate: f64,

    /// The last two seconds of input.
    history: Vec<f32>,
    mask: usize,
    /// The index given to the first input sample, so that indexes never go below zero.
    origin: u64,
    written: u64,

    /// Where the reader is, in input samples.
    pos: f64,
    /// Where it was before the last jump. Still read while the two are blended.
    old_pos: f64,
    blend_left: u32,
    blend_len: u32,

    /// True while there is nothing to play.
    silent: bool,
    silent_since: u64,
    fade_in_left: u32,

    written_at_read: u64,
    out_since_write: u64,
    /// Input used since sound last arrived.
    gap_used: f64,
    /// The most input ever used between two arrivals, slowly forgotten.
    dip_max: f64,
    /// The smallest reserve seen in this second and in the one before.
    reserve_now: f64,
    reserve_before: f64,
    reserve_count: u64,
    steer: f64,

    lag_min: usize,
    lag_max: usize,
    window: usize,
    stride: usize,
    blend: u32,
    /// One millisecond of input.
    margin: f64,
}

impl PitchVoice {
    /// `gain` is 1.0 in the app. The delay test plays quieter.
    pub fn new(ratio: Arc<AtomicU32>, gain: f32) -> PitchVoice {
        PitchVoice {
            ratio,
            gain,
            in_rate: 0.0,
            out_rate: 0.0,
            history: Vec::new(),
            mask: 0,
            origin: 0,
            written: 0,
            pos: 0.0,
            old_pos: 0.0,
            blend_left: 0,
            blend_len: 0,
            silent: true,
            silent_since: 0,
            fade_in_left: 0,
            written_at_read: 0,
            out_since_write: 0,
            gap_used: 0.0,
            dip_max: 0.0,
            reserve_now: f64::INFINITY,
            reserve_before: f64::INFINITY,
            reserve_count: 0,
            steer: 0.0,
            lag_min: 1,
            lag_max: 2,
            window: 1,
            stride: 1,
            blend: 1,
            margin: 1.0,
        }
    }

    /// How much sound is waiting to be played, in input samples.
    pub fn waiting(&self) -> f64 {
        self.written as f64 - self.pos
    }

    fn at(&self, index: i64) -> f32 {
        self.history[index as u64 as usize & self.mask]
    }

    /// The sound at a position between samples.
    fn sample(&self, position: f64) -> f32 {
        let whole = position.floor();
        let t = (position - whole) as f32;
        let i = whole as i64;
        let (a, b, c, d) = (self.at(i - 1), self.at(i), self.at(i + 1), self.at(i + 2));
        b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
    }

    /// How far to jump, in input samples: the distance at which the sound just before the reader
    /// looks most like the sound just before the place it would land.
    fn best_lag(&self, forward: bool) -> usize {
        let here = self.pos.floor() as i64;
        let window = self.window as i64;
        let likeness = |lag: usize, stride: usize| -> f32 {
            let offset = if forward { lag as i64 } else { -(lag as i64) };
            let (mut both, mut a_energy, mut b_energy) = (0f32, 0f32, 0f32);
            let mut k = 0;
            while k < window {
                let a = self.at(here - window + k);
                let b = self.at(here - window + k + offset);
                both += a * b;
                a_energy += a * a;
                b_energy += b * b;
                k += stride as i64;
            }
            both / (a_energy * b_energy + 1e-12).sqrt()
        };

        // A quick look at every few samples, then a close look around the best one.
        let mut best = (self.lag_min, f32::MIN);
        for lag in (self.lag_min..=self.lag_max).step_by(self.stride) {
            let score = likeness(lag, self.stride);
            if score > best.1 {
                best = (lag, score);
            }
        }
        if self.stride > 1 {
            let from = best.0.saturating_sub(self.stride - 1).max(self.lag_min);
            let to = (best.0 + self.stride - 1).min(self.lag_max);
            best.1 = f32::MIN;
            for lag in from..=to {
                let score = likeness(lag, 1);
                if score > best.1 {
                    best = (lag, score);
                }
            }
        }
        best.0
    }
}

impl Voice for PitchVoice {
    fn configure(&mut self, in_rate: f64, out_rate: f64) {
        let size = ((in_rate * 2.0) as usize).next_power_of_two();
        *self = PitchVoice::new(self.ratio.clone(), self.gain);
        self.in_rate = in_rate;
        self.out_rate = out_rate;
        self.history = vec![0.0; size];
        self.mask = size - 1;
        self.origin = size as u64;
        self.written = self.origin;
        self.written_at_read = self.origin;
        self.silent_since = self.origin;
        self.pos = self.origin as f64;
        // Voices go from about 77 to 400 waves a second. A jump between 6.5 and 13 ms always
        // holds a whole number of waves of any of them.
        self.lag_min = (in_rate * 0.0065) as usize;
        self.lag_max = (in_rate * 0.013) as usize;
        self.window = (in_rate * 0.008) as usize;
        self.stride = ((in_rate / 16_000.0).round() as usize).max(1);
        self.blend = ((out_rate * 0.003) as u32).max(1);
        self.margin = in_rate * 0.001;
    }

    fn write(&mut self, input: &[f32]) {
        for sample in input {
            self.history[self.written as usize & self.mask] = *sample;
            self.written += 1;
        }
        self.out_since_write = 0;
    }

    fn read_position(&self) -> f64 {
        self.pos - self.origin as f64
    }

    fn read(&mut self, out: &mut [f32]) {
        let count = out.len();
        if count == 0 || self.in_rate == 0.0 {
            out.fill(0.0);
            return;
        }
        let wanted = f32::from_bits(self.ratio.load(Relaxed)) as f64;
        let ratio = if wanted.is_finite() { wanted.clamp(0.5, 2.0) } else { 1.0 };
        let shifting = (ratio - 1.0).abs() > 0.002;
        let nominal = self.in_rate / self.out_rate * ratio;

        // Sound arrives in bursts. Remember the most that was ever used up between two bursts:
        // that much must be kept in reserve right after one.
        let arrived = self.written - self.written_at_read;
        self.written_at_read = self.written;
        if arrived > 0 {
            self.gap_used = 0.0;
        }
        let forget = (-(count as f64) / (self.out_rate * 10.0)).exp();
        self.dip_max = (self.dip_max * forget).max(self.gap_used + count as f64 * nominal);

        let start_reserve = self.dip_max + GUARD + 2.0 * self.margin;
        let head = self.written as f64 - self.pos;
        if !self.silent && head > self.in_rate * 0.5 {
            // The output stood still for a long time. Skip to now.
            self.silent = true;
            self.silent_since = self.written - start_reserve.ceil() as u64;
        }
        if self.silent {
            if ((self.written - self.silent_since) as f64) < start_reserve {
                out.fill(0.0);
                self.out_since_write += count as u64;
                return;
            }
            self.pos = self.written as f64 - start_reserve;
            self.blend_left = 0;
            self.fade_in_left = self.blend;
            self.silent = false;
            self.gap_used = 0.0;
            self.reserve_now = f64::INFINITY;
            self.reserve_before = f64::INFINITY;
        }

        // At normal pitch, follow the clocks by reading a touch faster or slower.
        if shifting {
            self.steer = 0.0;
            self.reserve_now = f64::INFINITY;
            self.reserve_before = f64::INFINITY;
        } else {
            let floor = (self.dip_max - self.gap_used).max(0.0) + GUARD;
            let reserve = self.written as f64 - self.pos - floor;
            self.reserve_now = self.reserve_now.min(reserve);
            self.reserve_count += count as u64;
            if self.reserve_count >= self.out_rate as u64 {
                self.reserve_before = self.reserve_now;
                self.reserve_now = f64::INFINITY;
                self.reserve_count = 0;
            }
            let lowest = self.reserve_now.min(self.reserve_before);
            self.steer = if lowest.is_finite() {
                ((lowest - 1.5 * self.margin) / self.in_rate * 0.25).clamp(-0.005, 0.005)
            } else {
                0.0
            };
        }
        let step = nominal * (1.0 + self.steer);
        let need = self.blend as f64 * step + GUARD;
        let starved_after = (self.out_rate * 0.05) as u64;

        for i in 0..count {
            let head = self.written as f64 - self.pos;
            if self.blend_left == 0 {
                if head < need {
                    if self.out_since_write + i as u64 > starved_after {
                        // The microphone has stopped. Go quiet instead of repeating the last wave.
                        self.silent = true;
                        self.silent_since = self.written;
                        out[i..].fill(0.0);
                        break;
                    }
                    // Nearly out of sound: go back a wave or two, as late as possible.
                    let lag = self.best_lag(false) as f64;
                    let room = ((head - GUARD) / step).floor().max(0.0) as u32;
                    self.old_pos = self.pos;
                    self.pos -= lag;
                    self.blend_len = room.min(self.blend);
                    self.blend_left = self.blend_len;
                } else {
                    // More in reserve than the next gap can use: skip a wave or two.
                    let floor = (self.dip_max - self.gap_used).max(0.0) + GUARD;
                    let slack = if shifting { 0.0 } else { 4.0 * self.margin };
                    if head - self.lag_max as f64 >= floor + need + self.margin + slack {
                        let lag = self.best_lag(true) as f64;
                        self.old_pos = self.pos;
                        self.pos += lag;
                        self.blend_len = self.blend;
                        self.blend_left = self.blend_len;
                    }
                }
            }

            let mut value = self.sample(self.pos);
            if self.blend_left > 0 {
                let new_share = 1.0 - self.blend_left as f32 / self.blend_len as f32;
                if self.written as f64 - self.old_pos > GUARD {
                    value = self.sample(self.old_pos) * (1.0 - new_share) + value * new_share;
                }
                self.old_pos += step;
                self.blend_left -= 1;
            }
            if self.fade_in_left > 0 {
                value *= 1.0 - self.fade_in_left as f32 / self.blend as f32;
                self.fade_in_left -= 1;
            }
            self.pos += step;
            self.gap_used += step;
            out[i] = value * self.gain;
        }
        self.out_since_write += count as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    /// Runs a steady tone through the voice the way the app does on a real PC: sound arrives
    /// 10 ms at a time, and the output asks for 2.67 ms at a time. Returns the last two seconds.
    fn run(semitones: f32, tone: f64) -> Vec<f32> {
        let ratio = Arc::new(AtomicU32::new(2f32.powf(semitones / 12.0).to_bits()));
        let mut voice = PitchVoice::new(ratio, 1.0);
        voice.configure(RATE, RATE);
        let mut out = Vec::new();
        let mut block = [0f32; 128];
        let mut written = 0usize;
        for round in 0..(6.0 * RATE / 128.0) as usize {
            while written + 480 <= round * 128 + 480 {
                let burst: Vec<f32> = (written..written + 480)
                    .map(|n| (n as f64 * tone * std::f64::consts::TAU / RATE).sin() as f32)
                    .collect();
                voice.write(&burst);
                written += 480;
            }
            voice.read(&mut block);
            out.extend_from_slice(&block);
        }
        out.split_off(out.len() - 2 * RATE as usize)
    }

    /// Waves per second, from how often the sound crosses zero going up.
    fn frequency(sound: &[f32]) -> f64 {
        let crossings = sound.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        crossings as f64 * RATE / sound.len() as f64
    }

    /// The smallest and largest size of the wave, worked out at every sample from its height and
    /// its slope. For a clean tone of this frequency both are 1. A badly placed jump cancels the
    /// wave for a moment or puts a kink in it, and either shows here.
    fn wave_size(sound: &[f32], tone: f64) -> (f64, f64) {
        let turn = (tone * std::f64::consts::TAU / RATE).sin();
        sound.windows(3).fold((f64::MAX, f64::MIN), |(low, high), w| {
            let slope = (w[2] as f64 - w[0] as f64) / (2.0 * turn);
            let size = (w[1] as f64 * w[1] as f64 + slope * slope).sqrt();
            (low.min(size), high.max(size))
        })
    }

    fn check(semitones: f32, tone: f64) {
        let sound = run(semitones, tone);
        let wanted = tone * 2f64.powf(semitones as f64 / 12.0);
        let got = frequency(&sound);
        let (low, high) = wave_size(&sound, wanted);
        println!("{semitones:+3} at {tone:3} Hz: {got:6.1} Hz (wanted {wanted:6.1}), wave size {low:.3} to {high:.3}");
        assert!((got / wanted - 1.0).abs() < 0.01, "wrong pitch");
        assert!(low > 0.98 && high < 1.02, "the wave is not smooth");
    }

    #[test]
    fn normal_pitch_leaves_the_voice_alone() {
        check(0.0, 120.0);
        check(0.0, 260.0);
    }

    #[test]
    fn deeper() {
        for tone in [90.0, 120.0, 180.0, 260.0] {
            check(-4.0, tone);
            check(-12.0, tone);
        }
    }

    #[test]
    fn higher() {
        for tone in [90.0, 120.0, 180.0, 260.0] {
            check(4.0, tone);
            check(12.0, tone);
        }
    }

    #[test]
    fn goes_quiet_when_the_microphone_stops() {
        let ratio = Arc::new(AtomicU32::new(1.26f32.to_bits()));
        let mut voice = PitchVoice::new(ratio, 1.0);
        voice.configure(RATE, RATE);
        voice.write(&vec![0.5; 4800]);
        let mut block = [0f32; 480];
        for _ in 0..20 {
            voice.read(&mut block);
        }
        assert!(block.iter().all(|v| *v == 0.0));
    }
}
