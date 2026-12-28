//! Records what the speakers play and turns it into a spectrum.

use super::{Courier, Stop};
use anyhow::Result;
use lu_core::audio::Analyzer;
use serde_json::json;
use std::time::{Duration, Instant};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
};

const RATE: u32 = 48_000;
const CHANNELS: u16 = 2;
/// About 30 updates per second, enough for the eye.
const INTERVAL: Duration = Duration::from_millis(33);
/// Nobody plays anything: look less often.
const QUIET_INTERVAL: Duration = Duration::from_millis(100);
const DEVICE_CHECK: Duration = Duration::from_secs(2);
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// Ends the recording even if something fails half way.
struct Recording(IAudioClient);

impl Drop for Recording {
    fn drop(&mut self) {
        let _ = unsafe { self.0.Stop() };
    }
}

pub fn run(stop: &Stop) -> Result<()> {
    let courier = Courier::new("audio", |f| f.audio);
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?;
    // Every round is one output device.
    loop {
        if record(&devices, stop, &courier)? {
            return Ok(());
        }
    }
}

fn default_device(devices: &IMMDeviceEnumerator) -> Result<(IMMDevice, String)> {
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let id = device.GetId()?;
        let name = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0.cast()));
        Ok((device, name))
    }
}

/// Returns true when it was asked to stop and false when another device became the default.
fn record(devices: &IMMDeviceEnumerator, stop: &Stop, courier: &Courier) -> Result<bool> {
    let (device, id) = default_device(devices)?;
    // Windows converts whatever the device uses.
    let block = CHANNELS * size_of::<f32>() as u16;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: CHANNELS,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }?;
    let capture: IAudioCaptureClient = unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            // 200 ms in units of 100 ns
            2_000_000,
            0,
            &format,
            None,
        )?;
        client.GetService()?
    };
    let recording = Recording(client);
    unsafe { recording.0.Start() }?;
    let mut analyzer = Analyzer::new(RATE);
    let mut checked = Instant::now();
    let mut last = Instant::now();
    let mut interval = INTERVAL;
    while !stop.wait(interval) {
        let mut frames = 0;
        loop {
            if unsafe { capture.GetNextPacketSize() }? == 0 {
                break;
            }
            let (mut data, mut count, mut flags) = (std::ptr::null_mut(), 0, 0);
            unsafe {
                capture.GetBuffer(&mut data, &mut count, &mut flags, None, None)?;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    analyzer.push_silence(count as usize);
                } else {
                    let len = count as usize * usize::from(CHANNELS);
                    analyzer.push(
                        std::slice::from_raw_parts(data.cast::<f32>(), len),
                        CHANNELS.into(),
                    );
                }
                capture.ReleaseBuffer(count)?;
            }
            frames += count;
        }
        // Loopback delivers nothing at all while nothing is playing.
        if frames == 0 {
            analyzer.push_silence((last.elapsed().as_secs_f64() * f64::from(RATE)) as usize);
        }
        last = Instant::now();
        interval = match analyzer.analyze() {
            Some(spectrum) => {
                courier.send(json!(spectrum.as_slice()));
                INTERVAL
            }
            None => QUIET_INTERVAL,
        };
        if checked.elapsed() > DEVICE_CHECK {
            checked = Instant::now();
            if default_device(devices)?.1 != id {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
