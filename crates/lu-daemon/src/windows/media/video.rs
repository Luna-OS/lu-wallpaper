//! Video decoding with the Media Foundation media engine.
//!
//! The engine decodes on the graphics card and copies each frame straight into our swap chain,
//! scaling and colour conversion included. The CPU never touches a pixel.

use super::{Command, gpu::Gpu};
use anyhow::{Context, Result, bail};
use lu_core::{fit::Placement, i18n::tr};
use std::path::Path;
use windows::{
    Win32::{
        Foundation::{RECT, S_OK},
        Graphics::{Direct3D11::ID3D11Texture2D, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM},
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{BSTR, Interface, implement},
};

pub struct Video {
    engine: IMFMediaEngine,
    _manager: IMFDXGIDeviceManager,
    pub size: (u32, u32),
    pub has_audio: bool,
}

#[implement(IMFMediaEngineNotify)]
struct Notify(super::Sender);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _param1: usize, _param2: u32) -> windows::core::Result<()> {
        // Everything else only concerns players with a user interface.
        let relevant = [
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
            MF_MEDIA_ENGINE_EVENT_ERROR,
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY,
            MF_MEDIA_ENGINE_EVENT_SEEKED,
        ];
        if relevant.iter().any(|e| e.0 as u32 == event) {
            self.0
                .send(Command::Engine(MF_MEDIA_ENGINE_EVENT(event as i32)));
        }
        Ok(())
    }
}

impl Video {
    /// Starts loading. The result arrives as `Command::Engine`.
    pub fn open(gpu: &Gpu, path: &Path, audio: bool, sender: super::Sender) -> Result<Self> {
        unsafe {
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.context("device manager")?;
            manager.ResetDevice(&gpu.device, token)?;

            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.context("attributes")?;
            let notify: IMFMediaEngineNotify = Notify(sender).into();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attributes.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )?;
            let factory: IMFMediaEngineClassFactory = CoCreateInstance(
                &CLSID_MFMediaEngineClassFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .with_context(|| {
                tr(
                    "Media Foundation fehlt (Windows N? Dann das Media Feature Pack installieren)",
                    "Media Foundation is missing (Windows N? Install the Media Feature Pack)",
                )
            })?;
            // Without sound the audio track is not even decoded.
            let flags = if audio {
                0
            } else {
                MF_MEDIA_ENGINE_FORCEMUTE.0 as u32
            };
            let engine = factory.CreateInstance(flags, &attributes)?;
            engine.SetLoop(true)?;
            engine.SetSource(&BSTR::from(path.to_string_lossy().as_ref()))?;
            Ok(Self {
                engine,
                _manager: manager,
                size: (0, 0),
                has_audio: audio,
            })
        }
    }

    /// Call after `LOADEDMETADATA`.
    pub fn loaded(&mut self) -> Result<()> {
        if !unsafe { self.engine.HasVideo() }.as_bool() {
            bail!(tr(
                "Die Datei enthält kein abspielbares Video",
                "The file does not contain a playable video"
            ));
        }
        let (mut w, mut h) = (0, 0);
        unsafe { self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)) }?;
        self.size = (w, h);
        Ok(())
    }

    /// Reason for an error event.
    pub fn error(&self) -> anyhow::Error {
        let (code, hresult) = unsafe {
            match self.engine.GetError() {
                Ok(e) => (i32::from(e.GetErrorCode()), e.GetExtendedErrorCode()),
                Err(e) => (0, Err(e)),
            }
        };
        let reason = if code == MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED.0
            || code == MF_MEDIA_ENGINE_ERR_DECODE.0
        {
            tr(
                "Windows hat keinen passenden Codec für dieses Video",
                "Windows has no codec for this video",
            )
        } else {
            tr(
                "Das Video konnte nicht geöffnet werden",
                "The video could not be opened",
            )
        };
        match hresult {
            Err(e) => anyhow::Error::new(e).context(reason),
            Ok(()) => anyhow::anyhow!("{reason} ({code})"),
        }
    }

    pub fn play(&self) -> Result<()> {
        Ok(unsafe { self.engine.Play() }?)
    }

    pub fn pause(&self) -> Result<()> {
        Ok(unsafe { self.engine.Pause() }?)
    }

    pub fn set_volume(&self, volume: u8) {
        unsafe {
            let _ = self.engine.SetMuted(volume == 0);
            let _ = self.engine.SetVolume(f64::from(volume) / 100.0);
        }
    }

    pub fn set_speed(&self, speed: f64) {
        unsafe {
            // Loading resets the rate to the default.
            let _ = self.engine.SetDefaultPlaybackRate(speed);
            let _ = self.engine.SetPlaybackRate(speed);
        }
    }

    pub fn position(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    pub fn duration(&self) -> Option<f64> {
        Some(unsafe { self.engine.GetDuration() }).filter(|d| d.is_finite() && *d > 0.0)
    }

    pub fn seek(&self, seconds: f64) -> Result<()> {
        Ok(unsafe { self.engine.SetCurrentTime(seconds) }?)
    }

    /// Presentation time if a new frame is due.
    pub fn tick(&self) -> Option<i64> {
        let mut pts = 0;
        // "No new frame" is the success code S_FALSE, which the safe wrapper swallows.
        let result = unsafe {
            (Interface::vtable(&self.engine).OnVideoStreamTick)(self.engine.as_raw(), &mut pts)
        };
        (result == S_OK).then_some(pts)
    }

    pub fn copy_frame(&self, target: &ID3D11Texture2D, placement: &Placement) -> Result<()> {
        let source = MFVideoNormalizedRect {
            left: placement.left,
            top: placement.top,
            right: placement.right,
            bottom: placement.bottom,
        };
        let d = placement.dst;
        let dst = RECT {
            left: d.x,
            top: d.y,
            right: d.right(),
            bottom: d.bottom(),
        };
        let black = MFARGB {
            rgbBlue: 0,
            rgbGreen: 0,
            rgbRed: 0,
            rgbAlpha: 255,
        };
        unsafe {
            self.engine
                .TransferVideoFrame(target, Some(&source), &dst, Some(&black))
        }
        .context("TransferVideoFrame")
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // Also breaks the reference cycle with the callback.
        let _ = unsafe { self.engine.Shutdown() };
    }
}
