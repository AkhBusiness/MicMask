pub mod ai;
pub mod pitch;
pub mod voices;

use std::sync::Arc;

use ai::AiStatus;
use lms_mic::{Engine, MicInfo, Status, Voice};
use serde::Serialize;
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

/// `voice` is "own", "robot", "radio", "monster", "child", "woman" or "man". `semitones` is the
/// slider, -12 (deepest) to 12 (highest). It counts for "own" and for the two AI voices, where it
/// moves the pitch away from the one fitted to the voice. When off, the voice passes unchanged.
#[tauri::command]
fn set_voice(app: State<'_, App>, on: bool, voice: String, semitones: f32) {
    app.choice.set(on, Kind::from_name(&voice), semitones);
}

#[tauri::command]
fn set_hear(app: State<'_, App>, on: bool) {
    app.engine.set_monitor(on);
}

/// Starts or stops the test recording. It stays in memory and is never saved.
#[tauri::command]
fn record(app: State<'_, App>, on: bool) {
    app.engine.set_recording(on);
}

/// Plays the test recording on the speakers, or stops it.
#[tauri::command]
fn play(app: State<'_, App>, on: bool) {
    app.engine.set_playing(on);
}

/// Says where the AI voice files are. False when the folder doesn't have them.
#[tauri::command]
fn set_models_folder(app: State<'_, App>, folder: String) -> bool {
    app.choice.set_models_folder(folder.into())
}

/// Lets the user pick the folder with the AI voice files. Gives the folder back, nothing when
/// the user closed the dialog, or an error when the files are not in it.
#[tauri::command]
async fn choose_models_folder(app: State<'_, App>, window: tauri::WebviewWindow) -> Result<Option<String>, String> {
    let Some(picked) = rfd::AsyncFileDialog::new().set_parent(&window).pick_folder().await else {
        return Ok(None);
    };
    let folder = picked.path().to_path_buf();
    match app.choice.set_models_folder(folder.clone()) {
        true => Ok(Some(folder.to_string_lossy().into_owned())),
        false => Err("the files are not in that folder".into()),
    }
}

/// What the window shows: the sound path, and the AI voice.
#[derive(Serialize)]
struct Everything {
    #[serde(flatten)]
    sound: Status,
    ai: AiStatus,
}

#[tauri::command]
fn status(app: State<'_, App>) -> Everything {
    Everything { sound: app.engine.status(), ai: app.choice.ai_status() }
}

pub fn run() {
    let choice = Choice::default();
    let for_voices = choice.clone();
    let engine = Engine::new(Arc::new(move |_| Box::new(for_voices.voice()) as Box<dyn Voice>));
    tauri::Builder::default()
        .manage(App { engine, choice })
        .setup(|app| {
            // A test opens the window without taking the keyboard away from whoever uses the PC.
            let quiet = std::env::var_os("MICMASK_TEST").is_some();
            let config = &app.config().app.windows[0];
            tauri::WebviewWindowBuilder::from_config(app.handle(), config)?.focused(!quiet).build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            microphones,
            set_microphone,
            set_voice,
            set_hear,
            record,
            play,
            status,
            set_models_folder,
            choose_models_folder
        ])
        .run(tauri::generate_context!())
        .expect("MicMask could not start");
}
