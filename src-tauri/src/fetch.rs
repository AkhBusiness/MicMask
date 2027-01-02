//! Fetches the AI voice files, which are too big for the setup.
//!
//! Nothing is fetched until the user asks. Each file is checked against its fingerprint
//! before it is used, and a download that was cut off goes on where it stopped.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::ai::rvc::HELPERS;

/// A file on the download page: its name, its size in bytes and its SHA-256 fingerprint.
pub struct Remote {
    pub name: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const FILES: [Remote; 4] = [
    Remote {
        name: "contentvec.onnx",
        size: 377_860_710,
        sha256: "798ca3231c8027e734666b5ca9574c5836979e59823f7b8d00b10ffcee69a43b",
    },
    Remote {
        name: "rmvpe.onnx",
        size: 361_688_443,
        sha256: "5370e71ac80af8b4b7c793d27efd51fd8bf962de3a7ede0766dac0befa3660fd",
    },
    Remote {
        name: "woman.onnx",
        size: 112_481_025,
        sha256: "a97d9795e5ccc3c5851b5572474b9641230c26204d54dff290dec4789d960dc1",
    },
    Remote {
        name: "man.onnx",
        size: 112_481_025,
        sha256: "03b929c0d3b304c53b2e7bcfe8cb2c8292aef2728f38486d2ded32b7a57e0a1e",
    },
];

/// Where the files are fetched from. `MICMASK_MODELS_URL` names another place, for tests.
const SOURCE: &str = "https://github.com/AkhBusiness/MicMask/releases/download/models-1/";

fn source() -> String {
    let mut from = std::env::var("MICMASK_MODELS_URL").unwrap_or_else(|_| SOURCE.to_string());
    if !from.ends_with('/') {
        from.push('/');
    }
    from
}

/// The files a voice needs that are not in the folder yet: the two helpers and its own.
pub fn needed(folder: &Path, voice_file: &str) -> Vec<&'static Remote> {
    FILES
        .iter()
        .filter(|file| HELPERS.contains(&file.name) || file.name == voice_file)
        .filter(|file| fs::metadata(folder.join(file.name)).map_or(true, |found| found.len() != file.size))
        .collect()
}

const IDLE: u32 = 0;
const RUNNING: u32 = 1;
const DONE: u32 = 2;
const ERROR: u32 = 3;

#[derive(Clone, Debug, Serialize)]
pub struct FetchStatus {
    /// "idle", "running", "done" or "error".
    pub state: &'static str,
    pub detail: String,
    /// Megabytes fetched so far, and to fetch in all.
    pub done_mb: u32,
    pub total_mb: u32,
}

#[derive(Default)]
struct Shared {
    state: AtomicU32,
    detail: Mutex<String>,
    done: AtomicU64,
    total: AtomicU64,
    cancel: AtomicBool,
    /// True while the fetching thread is alive.
    busy: AtomicBool,
}

#[derive(Default)]
pub struct Fetch {
    shared: Arc<Shared>,
}

pub fn megabytes(bytes: u64) -> u32 {
    (bytes as f64 / 1e6).round() as u32
}

impl Fetch {
    /// Starts fetching what `voice_file` needs into `folder`. `finished` is called when all of
    /// it is there and checked. Does nothing while a fetch is going on.
    pub fn start(&self, folder: PathBuf, voice_file: &str, finished: impl FnOnce() + Send + 'static) {
        if self.shared.busy.swap(true, Relaxed) {
            return;
        }
        let files = needed(&folder, voice_file);
        let shared = self.shared.clone();
        shared.cancel.store(false, Relaxed);
        shared.done.store(0, Relaxed);
        shared.total.store(files.iter().map(|file| file.size).sum(), Relaxed);
        shared.detail.lock().unwrap().clear();
        shared.state.store(RUNNING, Relaxed);
        let work = move || {
            let result = fetch_all(&shared, &folder, &files);
            match result {
                Ok(true) => {
                    shared.state.store(DONE, Relaxed);
                    finished();
                }
                Ok(false) => shared.state.store(IDLE, Relaxed),
                Err(error) => {
                    *shared.detail.lock().unwrap() = error;
                    shared.state.store(ERROR, Relaxed);
                }
            }
            shared.busy.store(false, Relaxed);
        };
        if thread::Builder::new().name("micmask fetch".into()).spawn(work).is_err() {
            self.shared.state.store(ERROR, Relaxed);
            self.shared.busy.store(false, Relaxed);
        }
    }

    /// Stops the fetch. What has arrived is kept for the next try.
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Relaxed);
    }

    pub fn status(&self) -> FetchStatus {
        let state = match self.shared.state.load(Relaxed) {
            RUNNING => "running",
            DONE => "done",
            ERROR => "error",
            _ => "idle",
        };
        FetchStatus {
            state,
            detail: self.shared.detail.lock().unwrap().clone(),
            done_mb: megabytes(self.shared.done.load(Relaxed)),
            total_mb: megabytes(self.shared.total.load(Relaxed)),
        }
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// True when everything arrived, false when the user stopped it.
fn fetch_all(shared: &Shared, folder: &Path, files: &[&Remote]) -> Result<bool, String> {
    fs::create_dir_all(folder).map_err(text)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build())
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .into();
    let from = source();
    let mut before = 0;
    for file in files {
        if !fetch_one(shared, &agent, &from, folder, file, before)? {
            return Ok(false);
        }
        before += file.size;
    }
    Ok(true)
}

/// Fetches one file beside its final place, checks it, and only then gives it its name.
/// `before` is the size of the files already done, for the progress.
fn fetch_one(
    shared: &Shared,
    agent: &ureq::Agent,
    from: &str,
    folder: &Path,
    file: &Remote,
    before: u64,
) -> Result<bool, String> {
    let part = folder.join(format!("{}.part", file.name));
    let mut have = fs::metadata(&part).map_or(0, |found| found.len());
    if have > file.size {
        have = 0;
    }
    if have < file.size {
        let mut request = agent.get(&format!("{from}{}", file.name));
        if have > 0 {
            request = request.header("Range", &format!("bytes={have}-"));
        }
        let mut response = request.call().map_err(text)?;
        // A server that doesn't know "go on from here" sends the whole file again.
        let goes_on = have > 0 && response.status().as_u16() == 206;
        if !goes_on {
            have = 0;
        }
        let mut out = OpenOptions::new().create(true).write(true).append(goes_on).truncate(!goes_on).open(&part).map_err(text)?;
        let mut reader = response.body_mut().as_reader();
        let mut piece = vec![0u8; 256 * 1024];
        loop {
            shared.done.store(before + have, Relaxed);
            if shared.cancel.load(Relaxed) {
                return Ok(false);
            }
            let count = reader.read(&mut piece).map_err(text)?;
            if count == 0 {
                break;
            }
            out.write_all(&piece[..count]).map_err(text)?;
            have += count as u64;
            if have > file.size {
                break;
            }
        }
        out.flush().map_err(text)?;
    }
    shared.done.store(before + have.min(file.size), Relaxed);

    if have != file.size || fingerprint(&part)? != file.sha256 {
        let _ = fs::remove_file(&part);
        return Err(format!("{} did not arrive whole", file.name));
    }
    fs::rename(&part, folder.join(file.name)).map_err(text)?;
    Ok(true)
}

fn fingerprint(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(text)?;
    let mut hasher = Sha256::new();
    let mut piece = vec![0u8; 1024 * 1024];
    loop {
        let count = file.read(&mut piece).map_err(text)?;
        if count == 0 {
            break;
        }
        hasher.update(&piece[..count]);
    }
    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_needs_the_helpers_and_its_own_file() {
        let nowhere = Path::new("a folder that is not there");
        let names: Vec<&str> = needed(nowhere, "man.onnx").iter().map(|file| file.name).collect();
        assert_eq!(names, ["contentvec.onnx", "rmvpe.onnx", "man.onnx"]);
        // The list must know every file the program asks for.
        for helper in HELPERS {
            assert!(FILES.iter().any(|file| file.name == helper));
        }
        for kind in crate::voices::Kind::ALL {
            if let Some(voice) = kind.ai_file() {
                assert!(FILES.iter().any(|file| file.name == voice));
            }
        }
    }

    #[test]
    fn megabytes_are_rounded() {
        assert_eq!(megabytes(852_030_178), 852);
        assert_eq!(megabytes(0), 0);
    }
}
