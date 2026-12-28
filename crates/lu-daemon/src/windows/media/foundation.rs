//! Media Foundation, loaded at run time.
//!
//! It is missing in the "N" editions of Windows. A normal import would keep the whole program from
//! starting there, although pictures, GIFs and web pages work without it.

use anyhow::{Context, Result};
use lu_core::i18n::tr;
use std::{mem::transmute, sync::OnceLock};
use windows::{
    Win32::{
        Media::MediaFoundation::{
            IMFAttributes, IMFDXGIDeviceManager, MF_VERSION, MFSTARTUP_NOSOCKET,
        },
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{HRESULT, PCSTR, s, w},
};

type Untyped = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type CreateManager =
    unsafe extern "system" fn(*mut u32, *mut Option<IMFDXGIDeviceManager>) -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;

struct Functions {
    startup: Startup,
    shutdown: Shutdown,
    create_manager: CreateManager,
    create_attributes: CreateAttributes,
}

fn functions() -> Result<&'static Functions> {
    static FUNCTIONS: OnceLock<Option<Functions>> = OnceLock::new();
    let load = || unsafe {
        let library = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let find = |name: PCSTR| GetProcAddress(library, name);
        // The signatures are the documented ones.
        Some(Functions {
            startup: transmute::<Untyped, Startup>(find(s!("MFStartup"))?),
            shutdown: transmute::<Untyped, Shutdown>(find(s!("MFShutdown"))?),
            create_manager: transmute::<Untyped, CreateManager>(find(s!(
                "MFCreateDXGIDeviceManager"
            ))?),
            create_attributes: transmute::<Untyped, CreateAttributes>(find(s!(
                "MFCreateAttributes"
            ))?),
        })
    };
    FUNCTIONS.get_or_init(load).as_ref().with_context(missing)
}

pub fn missing() -> &'static str {
    tr(
        "Media Foundation fehlt (Windows N? Dann das Media Feature Pack installieren)",
        "Media Foundation is missing (Windows N? Install the Media Feature Pack)",
    )
}

/// Keeps Media Foundation running.
pub struct MediaFoundation(&'static Functions);

impl MediaFoundation {
    pub fn start() -> Result<Self> {
        let functions = functions()?;
        unsafe { (functions.startup)(MF_VERSION, MFSTARTUP_NOSOCKET) }
            .ok()
            .context("Media Foundation")?;
        Ok(Self(functions))
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        let _ = unsafe { (self.0.shutdown)() };
    }
}

/// The manager and the token that is needed to give it a device.
pub fn create_manager() -> Result<(IMFDXGIDeviceManager, u32)> {
    let (mut token, mut manager) = (0, None);
    unsafe { (functions()?.create_manager)(&mut token, &mut manager) }.ok()?;
    Ok((manager.context("device manager")?, token))
}

pub fn create_attributes(size: u32) -> Result<IMFAttributes> {
    let mut attributes = None;
    unsafe { (functions()?.create_attributes)(&mut attributes, size) }.ok()?;
    attributes.context("attributes")
}
