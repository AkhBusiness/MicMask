//! The sound maths the AI voice needs around its models: bringing the microphone down to
//! 16 kHz, and turning sound into the picture the pitch model looks at.

use std::f64::consts::PI;

/// Splits a stretch of sound into its tones. The length must be a power of two.
pub struct Fft {
    size: usize,
    swap: Vec<usize>,
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Fft {
    pub fn new(size: usize) -> Fft {
        assert!(size.is_power_of_two());
        let bits = size.trailing_zeros();
        Fft {
            size,
            swap: (0..size).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect(),
            cos: (0..size / 2).map(|k| (2.0 * PI * k as f64 / size as f64).cos() as f32).collect(),
            sin: (0..size / 2).map(|k| -(2.0 * PI * k as f64 / size as f64).sin() as f32).collect(),
        }
    }

    /// In place. `re` holds the sound going in and, with `im`, the tones coming out.
    pub fn run(&self, re: &mut [f32], im: &mut [f32]) {
        for i in 0..self.size {
            let j = self.swap[i];
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= self.size {
            let (step, half) = (self.size / len, len / 2);
            for start in (0..self.size).step_by(len) {
                for k in 0..half {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let (xr, xi) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                    re[b] = re[a] - xr;
                    im[b] = im[a] - xi;
                    re[a] += xr;
                    im[a] += xi;
                }
            }
            len *= 2;
        }
    }
}

const FFT_SIZE: usize = 1024;
const HOP: usize = 160;
pub const MELS: usize = 128;

/// Draws the picture of the sound that the pitch model (RMVPE) was trained on: 128 rows from
/// deep to bright, one column every 10 ms, for sound at 16 kHz.
pub struct Mel {
    fft: Fft,
    window: Vec<f32>,
    /// For each row: the first tone it listens to, and how much of that tone and the next ones.
    rows: Vec<(usize, Vec<f32>)>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Default for Mel {
    fn default() -> Mel {
        Mel::new()
    }
}

impl Mel {
    pub fn new() -> Mel {
        // The rows are spread evenly on the "mel" scale between 30 and 8000 Hz, as librosa does
        // with htk=True, and each row is a triangle scaled by its width.
        let to_mel = |hz: f64| 2595.0 * (1.0 + hz / 700.0).log10();
        let to_hz = |mel: f64| 700.0 * (10f64.powf(mel / 2595.0) - 1.0);
        let (low, high) = (to_mel(30.0), to_mel(8000.0));
        let edges: Vec<f64> =
            (0..MELS + 2).map(|i| to_hz(low + (high - low) * i as f64 / (MELS + 1) as f64)).collect();
        let rows = (0..MELS)
            .map(|row| {
                let weights: Vec<f32> = (0..=FFT_SIZE / 2)
                    .map(|bin| {
                        let hz = bin as f64 * 16_000.0 / FFT_SIZE as f64;
                        let rising = (hz - edges[row]) / (edges[row + 1] - edges[row]);
                        let falling = (edges[row + 2] - hz) / (edges[row + 2] - edges[row + 1]);
                        (rising.min(falling).max(0.0) * 2.0 / (edges[row + 2] - edges[row])) as f32
                    })
                    .collect();
                let first = weights.iter().position(|w| *w > 0.0).unwrap_or(0);
                let last = weights.iter().rposition(|w| *w > 0.0).unwrap_or(0);
                (first, weights[first..=last].to_vec())
            })
            .collect();
        Mel {
            fft: Fft::new(FFT_SIZE),
            window: (0..FFT_SIZE)
                .map(|n| (0.5 - 0.5 * (2.0 * PI * n as f64 / FFT_SIZE as f64).cos()) as f32)
                .collect(),
            rows,
            re: vec![0.0; FFT_SIZE],
            im: vec![0.0; FFT_SIZE],
        }
    }

    /// The picture of `sound`, row after row, each `columns` wide. The sound fills the first
    /// `sound.len() / 160 + 1` columns and the rest stay 0, as the model expects.
    pub fn picture(&mut self, sound: &[f32], columns: usize) -> Vec<f32> {
        let mut picture = vec![0f32; MELS * columns];
        let len = sound.len() as isize;
        let used = (sound.len() / HOP + 1).min(columns);
        for column in 0..used {
            // Each column looks at 1024 samples around its moment. Past the ends the sound is
            // mirrored.
            let start = (column * HOP) as isize - (FFT_SIZE / 2) as isize;
            for k in 0..FFT_SIZE {
                let mut at = start + k as isize;
                if at < 0 {
                    at = -at;
                }
                if at >= len {
                    at = 2 * (len - 1) - at;
                }
                self.re[k] = sound[at.clamp(0, len - 1) as usize] * self.window[k];
                self.im[k] = 0.0;
            }
            self.fft.run(&mut self.re, &mut self.im);
            for bin in 0..=FFT_SIZE / 2 {
                self.re[bin] = (self.re[bin] * self.re[bin] + self.im[bin] * self.im[bin]).sqrt();
            }
            for (row, (first, weights)) in self.rows.iter().enumerate() {
                let sum: f32 = weights.iter().zip(&self.re[*first..]).map(|(w, size)| w * size).sum();
                picture[row * columns + column] = sum.max(1e-5).ln();
            }
        }
        picture
    }
}

/// The pitch model answers with 360 numbers per moment: how sure it is of each of 360 pitches,
/// 20 cents apart. This gives the pitch in hertz, or 0 when there is no voice.
pub fn pitch_from_answer(answer: &[f32]) -> f32 {
    pitch_and_sureness(answer).0
}

/// The same, with how sure the model is of that pitch, from 0 to 1.
pub fn pitch_and_sureness(answer: &[f32]) -> (f32, f32) {
    let (center, peak) =
        answer.iter().enumerate().fold((0, f32::MIN), |best, (i, v)| if *v > best.1 { (i, *v) } else { best });
    if peak <= 0.03 {
        return (0.0, peak.max(0.0));
    }
    // The average of the pitches around the surest one, each counted by how sure it is.
    let (mut cents, mut weight) = (0f32, 0f32);
    for i in center.saturating_sub(4)..(center + 5).min(answer.len()) {
        cents += answer[i] * (20.0 * i as f32 + 1997.379_4);
        weight += answer[i];
    }
    (10.0 * 2f32.powf(cents / weight / 1200.0), peak)
}

/// Brings sound from the microphone's rate down to the 16 kHz the models listen at, piece by
/// piece, without letting tones above 8 kHz fold back as false ones.
pub struct To16k {
    /// Input samples per output sample.
    step: f64,
    /// The highest tone kept, as a share of the input's highest.
    keep: f64,
    half: usize,
    sound: Vec<f32>,
    /// How many input samples came before `sound[0]`.
    dropped: u64,
    /// Where in the input the next output sample sits.
    next: f64,
}

impl To16k {
    pub fn new(in_rate: u32) -> To16k {
        let step = in_rate as f64 / 16_000.0;
        let keep = (1.0 / step).min(1.0) * 0.92;
        let half = (16.0 / keep).ceil() as usize;
        // Starting with silence before the first sample.
        To16k { step, keep, half, sound: vec![0.0; half], dropped: 0, next: half as f64 }
    }

    /// How far the output lags behind the input, in seconds.
    pub fn lag(&self) -> f64 {
        self.half as f64 / (self.step * 16_000.0)
    }

    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.sound.extend_from_slice(input);
        let end = self.dropped as f64 + self.sound.len() as f64;
        while self.next + (self.half as f64) < end - 1.0 {
            let center = self.next - self.dropped as f64;
            let first = (center - self.half as f64).ceil() as usize;
            let last = (center + self.half as f64).floor() as usize;
            let mut sum = 0f64;
            for k in first..=last {
                let away = k as f64 - center;
                let x = PI * self.keep * away;
                let wave = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                let fade = 0.5 + 0.5 * (PI * away / self.half as f64).cos();
                sum += self.sound[k] as f64 * wave * fade * self.keep;
            }
            out.push(sum as f32);
            self.next += self.step;
        }
        // Forget what no later output sample can need.
        let unused = ((self.next - self.dropped as f64 - self.half as f64).floor() as usize).saturating_sub(1);
        if unused > 4096 {
            self.sound.drain(..unused);
            self.dropped += unused as u64;
        }
    }
}

/// Random numbers shaped like a bell, for the noise the voice model wants.
pub struct Noise(u32);

impl Default for Noise {
    fn default() -> Noise {
        Noise(0x2545_f491)
    }
}

impl Noise {
    fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }

    pub fn bell(&mut self) -> f32 {
        let (a, b) = (self.unit().max(1e-7), self.unit());
        (-2.0 * a.ln()).sqrt() * (2.0 * std::f32::consts::PI * b).cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: f64, count: usize) -> Vec<f32> {
        (0..count).map(|n| (2.0 * PI * hz * n as f64 / rate).sin() as f32).collect()
    }

    fn size(sound: &[f32]) -> f32 {
        (sound.iter().map(|v| v * v).sum::<f32>() / sound.len() as f32).sqrt() * std::f32::consts::SQRT_2
    }

    #[test]
    fn fft_finds_a_tone() {
        let mut re = tone(8.0, 1024.0, 1024);
        let mut im = vec![0.0; 1024];
        Fft::new(1024).run(&mut re, &mut im);
        let sizes: Vec<f32> = (0..512).map(|k| (re[k] * re[k] + im[k] * im[k]).sqrt()).collect();
        assert!((sizes[8] - 512.0).abs() < 0.5);
        assert!(sizes.iter().enumerate().all(|(k, v)| k == 8 || *v < 0.5));
    }

    #[test]
    fn picture_is_brightest_at_the_tone() {
        // 440 Hz lies between rows on the mel scale; the brightest row must be one whose
        // triangle covers it.
        let picture = Mel::new().picture(&tone(440.0, 16_000.0, 16_000), 128);
        let brightest = (0..MELS).max_by(|a, b| picture[a * 128 + 50].total_cmp(&picture[b * 128 + 50])).unwrap();
        let to_mel = |hz: f64| 2595.0 * (1.0 + hz / 700.0).log10();
        let row = (to_mel(440.0) - to_mel(30.0)) / (to_mel(8000.0) - to_mel(30.0)) * (MELS + 1) as f64 - 1.0;
        assert!((brightest as f64 - row).abs() <= 1.0, "row {brightest}, expected near {row:.1}");
        // Columns past the sound stay 0.
        assert_eq!(picture[50 * 128 + 120], 0.0);
    }

    #[test]
    fn pitch_from_a_clear_answer() {
        let mut answer = vec![0f32; 360];
        for (i, v) in answer.iter_mut().enumerate() {
            *v = (-((i as f32 - 100.0) / 2.0).powi(2)).exp();
        }
        let hz = pitch_from_answer(&answer);
        assert!((hz - 100.6).abs() < 0.3, "{hz}");
        assert_eq!(pitch_from_answer(&vec![0.01; 360]), 0.0);
    }

    #[test]
    fn to_16k_keeps_low_tones_and_drops_high_ones() {
        for rate in [48_000u32, 44_100, 40_000] {
            let mut low = Vec::new();
            To16k::new(rate).push(&tone(1000.0, rate as f64, rate as usize), &mut low);
            assert!((low.len() as i64 - 16_000).abs() < 40, "{rate}: {} samples", low.len());
            let crossings = low.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            assert!((crossings as i64 - 1000).abs() <= 3, "{rate}: {crossings} waves");
            assert!((size(&low[2000..14_000]) - 1.0).abs() < 0.03, "{rate}: size {}", size(&low[2000..14_000]));

            let mut high = Vec::new();
            To16k::new(rate).push(&tone(10_000.0, rate as f64, rate as usize), &mut high);
            assert!(size(&high[2000..14_000]) < 0.01, "{rate}: a 10 kHz tone came through");
        }
    }

    #[test]
    fn to_16k_gives_the_same_in_pieces() {
        let sound = tone(700.0, 48_000.0, 48_000);
        let mut whole = Vec::new();
        To16k::new(48_000).push(&sound, &mut whole);
        let mut pieces = Vec::new();
        let mut down = To16k::new(48_000);
        for piece in sound.chunks(2880) {
            down.push(piece, &mut pieces);
        }
        assert_eq!(whole.len(), pieces.len());
        assert!(whole.iter().zip(&pieces).all(|(a, b)| (a - b).abs() < 1e-6));
    }
}
