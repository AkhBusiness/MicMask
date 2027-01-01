//! Opens one sound device the fastest way it allows.

use wasapi::{
    AudioClient, Device, Direction, Handle, SampleType, StreamMode, TimingMode, WasapiError,
    WaveFormat,
};

type WasapiRes<T> = Result<T, WasapiError>;

pub struct Opened {
    pub client: AudioClient,
    pub event: Handle,
    pub rate: u32,
    pub channels: usize,
    /// How often Windows takes or gives sound, in frames.
    pub period_frames: u32,
    pub buffer_frames: u32,
    /// True when Windows agreed to a shorter period than its usual 10 ms.
    pub low_latency: bool,
}

/// Opens the device in shared mode with 32-bit float samples, woken by events.
/// First it asks for the shortest period the driver offers. If that fails it takes the usual one.
pub fn open(device: &Device, direction: Direction) -> WasapiRes<Opened> {
    let mut client = device.get_iaudioclient()?;
    let mut fast = None;

    if let Ok((format, _)) = client.get_current_shared_mode_engine_period() {
        if is_float32(&format) {
            if let Ok(periods) = client.get_shared_mode_engine_period(&format) {
                if periods.min > 0 && periods.min < periods.default {
                    let started =
                        client.initialize_shared_audio_stream(&format, TimingMode::Events, periods.min);
                    if started.is_ok() {
                        fast = Some((format.get_samplespersec(), format.get_nchannels() as usize, periods.min));
                    } else {
                        // A client that failed to start can't be trusted to start again.
                        client = device.get_iaudioclient()?;
                    }
                }
            }
        }
    }

    let (rate, channels, period_frames, low_latency) = match fast {
        Some((rate, channels, period)) => (rate, channels, period, true),
        None => {
            let mix = client.get_mixformat()?;
            let rate = mix.get_samplespersec();
            let channels = mix.get_nchannels() as usize;
            let format = WaveFormat::new(32, 32, SampleType::Float, rate as usize, channels, None);
            let (default_period, _) = client.get_device_period()?;
            let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 };
            client.initialize_client(&format, direction, mode, None)?;
            let period = (default_period as i128 * rate as i128 / 10_000_000) as u32;
            (rate, channels, period.max(1), false)
        }
    };

    let event = client.set_get_eventhandle()?;
    let buffer_frames = client.get_buffer_size()?;
    Ok(Opened { client, event, rate, channels, period_frames, buffer_frames, low_latency })
}

fn is_float32(format: &WaveFormat) -> bool {
    format.get_bitspersample() == 32 && matches!(format.get_subformat(), Ok(SampleType::Float))
}
