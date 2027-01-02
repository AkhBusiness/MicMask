//! The AI voice, live.
//!
//! One worker thread runs RVC for the whole app. The outputs (the cable, "hear myself", the
//! test recording) all listen to the same converted sound, so the graphics card does the work
//! once however many of them are on.
//!
//! ```text
//! microphone ─ one output's voice feeds it in ─ worker: 16 kHz ─ RVC ─ 40 kHz ─┬─ cable's voice
//!                                                                              ├─ speakers' voice
//!                                                                              └─ recording's voice
//! ```

pub mod dsp;
pub mod rvc;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use lms_mic::{now_100ns, Ring};
use serde::Serialize;

use dsp::To16k;
use rvc::{has_helpers, Converter, Rvc, BLOCK_16K};

const OFF: u32 = 0;
const LOADING: u32 = 1;
const READY: u32 = 2;
const MISSING: u32 = 3;
const ERROR: u32 = 4;

#[derive(Clone, Debug, Serialize)]
pub struct AiStatus {
    /// "off", "loading", "ready", "missing" (the model files are not on this PC) or "error".
    pub state: &'static str,
    pub detail: String,
    /// How long the models take for one piece of 60 ms.
    pub work_ms: f32,
    /// The voice file in use, once loaded.
    pub voice: String,
    /// How many semitones the pitch is being moved to fit the voice, without the slider.
    pub fit: f32,
    /// The speaker's usual pitch in hertz, 0 until enough has been heard.
    pub usual_hz: f32,
}

struct Shared {
    stop: AtomicBool,
    wanted: AtomicBool,
    state: AtomicU32,
    detail: Mutex<String>,
    voice: Mutex<String>,
    voice_wanted: Mutex<String>,
    /// The folder the user chose for the model files, and a nudge to look there.
    folder_chosen: Mutex<Option<PathBuf>>,
    look_again: AtomicBool,
    /// The folder the program fetches the model files into.
    folder_fetched: Mutex<Option<PathBuf>>,
    fit: AtomicU32,
    usual_hz: AtomicU32,
    work_ms: AtomicU32,
    semitones: AtomicU32,
    in_rate: AtomicU32,
    /// Microphone sound on its way to the worker.
    input: Ring,
    /// Which voice feeds the worker, and when it last did. All voices get the same sound, so
    /// only one of them may pass it on.
    feeder: AtomicU64,
    feeder_seen: AtomicI64,
    next_id: AtomicU64,
    listeners: Mutex<Vec<(u64, Arc<Ring>)>>,
    /// When the last piece came out, and how old its newest sound was then, in 100 ns.
    emit_time: AtomicI64,
    emit_age: AtomicI64,
}

/// One voice's line to the converted sound. Dropping it hangs up.
pub struct Tap {
    pub id: u64,
    /// Converted sound at 40 kHz.
    pub ring: Arc<Ring>,
    shared: Arc<Shared>,
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.shared.listeners.lock().unwrap().retain(|(id, _)| *id != self.id);
    }
}

pub struct AiEngine {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for AiEngine {
    fn default() -> AiEngine {
        AiEngine {
            shared: Arc::new(Shared {
                stop: AtomicBool::new(false),
                wanted: AtomicBool::new(false),
                state: AtomicU32::new(OFF),
                detail: Mutex::new(String::new()),
                voice: Mutex::new(String::new()),
                voice_wanted: Mutex::new(String::new()),
                folder_chosen: Mutex::new(None),
                look_again: AtomicBool::new(false),
                folder_fetched: Mutex::new(None),
                fit: AtomicU32::new(0),
                usual_hz: AtomicU32::new(0),
                work_ms: AtomicU32::new(0),
                semitones: AtomicU32::new(0f32.to_bits()),
                in_rate: AtomicU32::new(0),
                input: Ring::new(96_000 * 2),
                feeder: AtomicU64::new(0),
                feeder_seen: AtomicI64::new(0),
                next_id: AtomicU64::new(1),
                listeners: Mutex::new(Vec::new()),
                emit_time: AtomicI64::new(0),
                emit_age: AtomicI64::new(0),
            }),
            worker: Mutex::new(None),
        }
    }
}

impl AiEngine {
    /// Chooses an AI voice by its file and sets the slider's pitch, or switches the AI voice
    /// off with `None`. The models are loaded the first time one is chosen.
    pub fn set(&self, voice_file: Option<&str>, semitones: f32) {
        let wanted = voice_file.is_some();
        if let Some(file) = voice_file {
            *self.shared.voice_wanted.lock().unwrap() = file.to_string();
        }
        self.shared.semitones.store(semitones.to_bits(), Relaxed);
        self.shared.wanted.store(wanted, Relaxed);
        if wanted {
            let mut worker = self.worker.lock().unwrap();
            if worker.is_none() {
                let shared = self.shared.clone();
                *worker = thread::Builder::new().name("micmask ai".into()).spawn(move || run(shared)).ok();
            }
        }
    }

    /// Says where the model files are. False, and nothing changes, when the folder lacks the
    /// two helper models.
    pub fn set_folder(&self, folder: PathBuf) -> bool {
        if !has_helpers(&folder) {
            return false;
        }
        *self.shared.folder_chosen.lock().unwrap() = Some(folder);
        self.shared.look_again.store(true, Relaxed);
        true
    }

    /// Says where fetched model files are put, and looks there.
    pub fn set_fetched_folder(&self, folder: PathBuf) {
        *self.shared.folder_fetched.lock().unwrap() = Some(folder);
        self.look_again();
    }

    /// Looks for the model files again, after some arrived.
    pub fn look_again(&self) {
        self.shared.look_again.store(true, Relaxed);
    }

    pub fn ready(&self) -> bool {
        self.shared.state.load(Relaxed) == READY
    }

    pub fn status(&self) -> AiStatus {
        let state = match self.shared.state.load(Relaxed) {
            LOADING => "loading",
            READY => "ready",
            MISSING => "missing",
            ERROR => "error",
            _ => "off",
        };
        AiStatus {
            state,
            detail: self.shared.detail.lock().unwrap().clone(),
            work_ms: f32::from_bits(self.shared.work_ms.load(Relaxed)),
            fit: f32::from_bits(self.shared.fit.load(Relaxed)),
            usual_hz: f32::from_bits(self.shared.usual_hz.load(Relaxed)),
            voice: self.shared.voice.lock().unwrap().clone(),
        }
    }

    pub fn set_in_rate(&self, rate: u32) {
        self.shared.in_rate.store(rate, Relaxed);
    }

    /// A line for one voice to listen on.
    pub fn listen(&self) -> Tap {
        let id = self.shared.next_id.fetch_add(1, Relaxed);
        let ring = Arc::new(Ring::new(rvc::OUT_RATE as usize));
        self.shared.listeners.lock().unwrap().push((id, ring.clone()));
        Tap { id, ring, shared: self.shared.clone() }
    }

    /// Microphone sound from a voice. Only one voice's sound is passed on; another takes over
    /// when that one has been quiet for a tenth of a second.
    pub fn feed(&self, id: u64, sound: &[f32]) {
        let now = now_100ns();
        if self.shared.feeder.load(Relaxed) != id {
            if now - self.shared.feeder_seen.load(Relaxed) < 1_000_000 {
                return;
            }
            self.shared.feeder.store(id, Relaxed);
        }
        self.shared.feeder_seen.store(now, Relaxed);
        self.shared.input.push(sound, now);
    }

    /// How old the newest converted sound is right now, in seconds: the time since it was
    /// handed to this engine.
    pub fn age(&self) -> f64 {
        let since = now_100ns() - self.shared.emit_time.load(Relaxed);
        (self.shared.emit_age.load(Relaxed) + since) as f64 / 1e7
    }
}

impl Drop for AiEngine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
}

/// Where the model files for a voice are: the folder the user chose, the folder named in
/// `MICMASK_MODELS`, a folder `models` next to the program, the folder they are fetched into,
/// or, when run from the source folder, `trial/models`. The first that has the two helpers
/// and the voice.
pub fn models_folder(chosen: Option<PathBuf>, fetched: Option<PathBuf>, voice: &str) -> Option<PathBuf> {
    let complete = |folder: &PathBuf| has_helpers(folder) && folder.join(voice).is_file();
    let mut places = Vec::new();
    places.extend(chosen);
    if let Some(named) = std::env::var_os("MICMASK_MODELS") {
        places.push(PathBuf::from(named));
    }
    let program = std::env::current_exe().ok();
    if let Some(folder) = program.as_deref().and_then(|program| program.parent()) {
        places.push(folder.join("models"));
    }
    places.extend(fetched);
    if let Some(program) = &program {
        places.extend(program.ancestors().skip(1).take(6).map(|folder| folder.join("trial").join("models")));
    }
    places.into_iter().find(complete)
}

fn run(shared: Arc<Shared>) {
    let set = |state: u32, detail: String| {
        *shared.detail.lock().unwrap() = detail;
        shared.state.store(state, Relaxed);
    };
    let find = |voice: &str| {
        let chosen = shared.folder_chosen.lock().unwrap().clone();
        let fetched = shared.folder_fetched.lock().unwrap().clone();
        models_folder(chosen, fetched, voice)
    };
    let mut loaded: Option<Converter> = None;
    let mut folder = PathBuf::new();
    let mut failed = false;
    // A voice that could not be opened. It is not tried again until another is chosen.
    let mut bad_voice: Option<String> = None;
    let mut down: Option<To16k> = None;
    let mut rate = 0;
    let mut taken = 0u64;
    let mut sound = Vec::new();

    while !shared.stop.load(Relaxed) {
        // The user chose a folder: try again, and from there if the models came from elsewhere.
        if shared.look_again.swap(false, Relaxed) {
            failed = false;
            bad_voice = None;
            if shared.folder_chosen.lock().unwrap().as_ref().is_some_and(|chosen| *chosen != folder) {
                loaded = None;
            }
        }
        if !shared.wanted.load(Relaxed) {
            // Idle. The models stay loaded, so switching back is instant.
            failed = false;
            bad_voice = None;
            if shared.state.load(Relaxed) != OFF {
                set(OFF, String::new());
            }
            shared.input.pop_all(|s| taken += s.len() as u64);
            if let Some(converter) = &mut loaded {
                converter.reset();
            }
            down = None;
            thread::sleep(Duration::from_millis(20));
            continue;
        }

        if loaded.is_none() {
            if failed {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            set(LOADING, String::new());
            let voice = shared.voice_wanted.lock().unwrap().clone();
            match find(&voice) {
                None => {
                    failed = true;
                    set(MISSING, String::new());
                }
                Some(found) => match Rvc::load(&found, &voice) {
                    Ok(rvc) => {
                        *shared.voice.lock().unwrap() = voice;
                        folder = found;
                        loaded = Some(Converter::new(rvc));
                    }
                    Err(error) => {
                        failed = true;
                        set(ERROR, error);
                    }
                },
            }
            // What was said while loading is old by now.
            shared.input.pop_all(|s| taken += s.len() as u64);
            continue;
        }
        let converter = loaded.as_mut().unwrap();

        // Another voice was chosen: only its own file is loaded, the helpers stay.
        let voice = shared.voice_wanted.lock().unwrap().clone();
        if converter.rvc().voice_file != voice {
            if bad_voice.as_deref() != Some(voice.as_str()) {
                set(LOADING, String::new());
                // The voice may be in another folder than the one in use: load all from there.
                if !folder.join(&voice).is_file() && find(&voice).is_some() {
                    loaded = None;
                    continue;
                }
                let opened = match folder.join(&voice).is_file() {
                    true => converter.rvc().set_voice(&folder, &voice),
                    false => Err(String::new()),
                };
                match opened {
                    Ok(()) => {
                        converter.reset();
                        *shared.voice.lock().unwrap() = voice;
                    }
                    Err(error) => {
                        set(if error.is_empty() { MISSING } else { ERROR }, error);
                        bad_voice = Some(voice);
                    }
                }
            }
            shared.input.pop_all(|s| taken += s.len() as u64);
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        if shared.state.load(Relaxed) != READY {
            set(READY, String::new());
        }

        let in_rate = shared.in_rate.load(Relaxed);
        if in_rate == 0 {
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        if in_rate != rate || down.is_none() {
            rate = in_rate;
            down = Some(To16k::new(rate));
            converter.reset();
        }
        let down = down.as_mut().unwrap();

        sound.clear();
        shared.input.pop_all(|s| {
            taken += s.len() as u64;
            down.push(s, &mut sound);
        });
        if sound.is_empty() {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        // When the newest sample of this batch reached the engine.
        let (fed, fed_time) = shared.input.stamp();
        let batch_end = fed_time - ((fed.saturating_sub(taken)) as f64 / rate as f64 * 1e7) as i64;

        // Too far behind (the graphics card was busy): skip the oldest sound instead of
        // getting later and later.
        let mut batch = &sound[..];
        if batch.len() > 4 * BLOCK_16K {
            let skip = batch.len() - 2 * BLOCK_16K;
            converter.skip(&batch[..skip]);
            batch = &batch[skip..];
        }

        let semitones = f32::from_bits(shared.semitones.load(Relaxed));
        let lag = down.lag();
        let started = Instant::now();
        let mut pieces = 0;
        let result = converter.push(batch, semitones, |piece, waiting, held_back| {
            pieces += 1;
            for (_, ring) in shared.listeners.lock().unwrap().iter() {
                ring.push(piece, 0);
            }
            let now = now_100ns();
            let age = (now - batch_end) as f64 / 1e7 + waiting as f64 / 16_000.0 + held_back as f64 + lag;
            shared.emit_age.store((age * 1e7) as i64, Relaxed);
            shared.emit_time.store(now, Relaxed);
        });
        if pieces > 0 {
            let each = started.elapsed().as_secs_f32() * 1000.0 / pieces as f32;
            shared.work_ms.store(each.to_bits(), Relaxed);
            let rvc = converter.rvc();
            shared.fit.store((rvc.shift - semitones).to_bits(), Relaxed);
            shared.usual_hz.store(rvc.fit.usual().unwrap_or(0.0).to_bits(), Relaxed);
        }
        if let Err(error) = result {
            // Stay failed until the AI voice is switched off and on again.
            failed = true;
            loaded = None;
            set(ERROR, error);
        }
    }
}
