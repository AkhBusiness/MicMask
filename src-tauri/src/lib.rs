pub mod ai;
pub mod fetch;
pub mod pitch;
pub mod voices;

use std::path::PathBuf;
use std::sync::Arc;

use ai::AiStatus;
use fetch::{Fetch, FetchStatus};
use lms_mic::{Engine, MicInfo, Status, Voice};
use serde::Serialize;
use tauri::{Manager, State};
use voices::{Choice, Kind};

struct App {
    engine: Engine,
    choice: Choice,
    fetch: Fetch,
}

/// Where fetched AI voice files are kept: the program's own data folder.
fn fetched_folder(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_local_data_dir().map_err(|error| error.to_string())?.join("models"))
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

/// How many megabytes would be fetched for a voice ("woman" or "man"): what is not on the
/// PC yet of the two helper files and the voice's own.
#[tauri::command]
fn models_needed(handle: tauri::AppHandle, voice: String) -> Result<u32, String> {
    let Some(file) = Kind::from_name(&voice).ai_file() else { return Ok(0) };
    let bytes = fetch::needed(&fetched_folder(&handle)?, file).iter().map(|file| file.size).sum();
    Ok(fetch::megabytes(bytes))
}

/// Fetches the AI voice files a voice needs. This is the only time MicMask goes online, and
/// only when the user asks.
#[tauri::command]
fn fetch_models(app: State<'_, App>, handle: tauri::AppHandle, voice: String) -> Result<(), String> {
    let Some(file) = Kind::from_name(&voice).ai_file() else { return Ok(()) };
    let ai = app.choice.ai();
    app.fetch.start(fetched_folder(&handle)?, file, move || ai.look_again());
    Ok(())
}

#[tauri::command]
fn cancel_fetch(app: State<'_, App>) {
    app.fetch.cancel();
}

/// What the window shows: the sound path, the AI voice, and the fetching of its files.
#[derive(Serialize)]
struct Everything {
    #[serde(flatten)]
    sound: Status,
    ai: AiStatus,
    fetch: FetchStatus,
}

#[tauri::command]
fn status(app: State<'_, App>) -> Everything {
    Everything { sound: app.engine.status(), ai: app.choice.ai_status(), fetch: app.fetch.status() }
}

pub fn run() {
    let choice = Choice::default();
    let for_voices = choice.clone();
    let engine = Engine::new(Arc::new(move |_| Box::new(for_voices.voice()) as Box<dyn Voice>));
    tauri::Builder::default()
        .manage(App { engine, choice, fetch: Fetch::default() })
        .setup(|app| {
            if let Ok(folder) = fetched_folder(app.handle()) {
                app.state::<App>().choice.ai().set_fetched_folder(folder);
            }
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
            choose_models_folder,
            models_needed,
            fetch_models,
            cancel_fetch
        ])
        .run(tauri::generate_context!())
        .expect("MicMask could not start");
}
