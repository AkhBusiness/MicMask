pub mod pitch;
pub mod voices;

use std::sync::Arc;

use lms_mic::{Engine, MicInfo, Status, Voice};
use tauri::State;
use voices::{Choice, Kind};

struct App {
    engine: Engine,
    choice: Choice,
}

#[tauri::command]
fn microphones() -> Result<Vec<MicInfo>, String> {
    lms_mic::list_microphones()
}

#[tauri::command]
fn set_microphone(app: State<'_, App>, id: Option<String>) {
    app.engine.set_microphone(id);
}

/// `voice` is "own", "robot", "radio", "monster" or "child". `semitones` is the slider, -12
/// (deepest) to 12 (highest), and only counts for "own". When off, the voice passes unchanged.
#[tauri::command]
fn set_voice(app: State<'_, App>, on: bool, voice: String, semitones: f32) {
    app.choice.set(on, Kind::from_name(&voice), semitones);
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
    let choice = Choice::default();
    let for_voices = choice.clone();
    let engine = Engine::new(Arc::new(move |_| Box::new(for_voices.voice()) as Box<dyn Voice>));
    tauri::Builder::default()
        .manage(App { engine, choice })
        .invoke_handler(tauri::generate_handler![microphones, set_microphone, set_voice, set_hear, status])
        .run(tauri::generate_context!())
        .expect("MicMask could not start");
}
