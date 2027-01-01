pub mod pitch;

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;

use lms_mic::{Engine, MicInfo, Status, Voice};
use pitch::PitchVoice;
use tauri::State;

struct App {
    engine: Engine,
    /// The pitch factor both voices read, as the bits of an `f32`.
    ratio: Arc<AtomicU32>,
}

#[tauri::command]
fn microphones() -> Result<Vec<MicInfo>, String> {
    lms_mic::list_microphones()
}

#[tauri::command]
fn set_microphone(app: State<'_, App>, id: Option<String>) {
    app.engine.set_microphone(id);
}

/// `semitones` is -12 (deepest) to 12 (highest). When off, the voice passes unchanged.
#[tauri::command]
fn set_voice(app: State<'_, App>, on: bool, semitones: f32) {
    let semitones = if on && semitones.is_finite() { semitones.clamp(-12.0, 12.0) } else { 0.0 };
    app.ratio.store(2f32.powf(semitones / 12.0).to_bits(), Relaxed);
}

#[tauri::command]
fn set_hear(app: State<'_, App>, on: bool) {
    app.engine.set_monitor(on);
}

#[tauri::command]
fn status(app: State<'_, App>) -> Status {
    app.engine.status()
}

pub fn run() {
    let ratio = Arc::new(AtomicU32::new(1f32.to_bits()));
    let for_voices = ratio.clone();
    let engine = Engine::new(Arc::new(move |_| {
        Box::new(PitchVoice::new(for_voices.clone(), 1.0)) as Box<dyn Voice>
    }));
    tauri::Builder::default()
        .manage(App { engine, ratio })
        .invoke_handler(tauri::generate_handler![microphones, set_microphone, set_voice, set_hear, status])
        .run(tauri::generate_context!())
        .expect("MicMask could not start");
}
