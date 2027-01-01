//! Finding microphones and the virtual cable.

use serde::Serialize;
use wasapi::{Device, DeviceEnumerator, Direction, WasapiError};

type WasapiRes<T> = Result<T, WasapiError>;

#[derive(Clone, Debug, Serialize)]
pub struct MicInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

/// The real microphones. The cable's own recording side is left out: choosing it would feed the
/// cable back into itself.
pub fn list_microphones() -> Result<Vec<MicInfo>, String> {
    // On a thread of its own, because the caller's thread may already use COM in another mode.
    std::thread::spawn(|| {
        let _ = windows_core::init_mta();
        list().map_err(|e| e.to_string())
    })
    .join()
    .map_err(|_| "Could not list the microphones".to_string())?
}

fn list() -> WasapiRes<Vec<MicInfo>> {
    let enumerator = DeviceEnumerator::new()?;
    let default_id = enumerator
        .get_default_device(Direction::Capture)
        .and_then(|d| d.get_id())
        .unwrap_or_default();
    let mut mics = Vec::new();
    for device in &enumerator.get_device_collection(Direction::Capture)? {
        let Ok(device) = device else { continue };
        if is_virtual_cable(&device) {
            continue;
        }
        let (Ok(id), Ok(name)) = (device.get_id(), device.get_friendlyname()) else { continue };
        mics.push(MicInfo { is_default: id == default_id, id, name });
    }
    Ok(mics)
}

/// True for any VB-Audio cable, on either side.
pub fn is_virtual_cable(device: &Device) -> bool {
    let interface = device.get_interface_friendlyname().unwrap_or_default();
    let name = device.get_friendlyname().unwrap_or_default();
    interface.contains("VB-Audio") || name.contains("VB-Audio")
}

/// The playing side of the basic VB-CABLE, "CABLE Input". Other apps record it as "CABLE Output".
pub fn find_cable(enumerator: &DeviceEnumerator) -> WasapiRes<Option<Device>> {
    for device in &enumerator.get_device_collection(Direction::Render)? {
        let Ok(device) = device else { continue };
        let name = device.get_friendlyname().unwrap_or_default();
        if name.starts_with("CABLE Input") && is_virtual_cable(&device) {
            return Ok(Some(device));
        }
    }
    Ok(None)
}

/// The speakers for "hear myself" and for playing the test recording: the default ones of Windows.
/// Never the cable, or the call would hear it twice.
pub fn find_speakers(enumerator: &DeviceEnumerator) -> Result<Device, Box<dyn std::error::Error>> {
    // For testing on a PC whose default speakers are the cable: part of another device's name.
    if let Ok(wanted) = std::env::var("LMS_MIC_TEST_SPEAKERS") {
        for device in &enumerator.get_device_collection(Direction::Render)? {
            let Ok(device) = device else { continue };
            if device.get_friendlyname().unwrap_or_default().contains(&wanted) {
                return Ok(device);
            }
        }
    }
    let device = enumerator.get_default_device(Direction::Render)?;
    if is_virtual_cable(&device) {
        return Err("The default speakers are the virtual cable".into());
    }
    Ok(device)
}