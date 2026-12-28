//! Preview pictures for videos, made by the Windows shell.

use anyhow::{Context, Result, ensure};
use lu_core::library::save_thumbnail;
use std::path::Path;
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
            GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::Shell::{
            IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
            SIIGBF_THUMBNAILONLY,
        },
    },
    core::HSTRING,
};

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

pub fn create(source: &Path, target: &Path) -> Result<()> {
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = shell_picture(source).and_then(|image| save_thumbnail(&image, target));
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

fn shell_picture(source: &Path) -> Result<image::DynamicImage> {
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(source), None)?;
        let bitmap = Bitmap(
            factory
                .GetImage(
                    SIZE { cx: 640, cy: 640 },
                    SIIGBF_BIGGERSIZEOK | SIIGBF_THUMBNAILONLY,
                )
                .context("no thumbnail")?,
        );
        let mut info = BITMAP::default();
        GetObjectW(
            bitmap.0.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        );
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        ensure!(
            (1..=8192).contains(&w) && (1..=8192).contains(&h),
            "size {w} x {h}"
        );
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative = top row first.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        let screen = GetDC(None);
        let lines = GetDIBits(
            screen,
            bitmap.0,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        ensure!(lines == h, "GetDIBits");
        for [b, _, r, a] in pixels.as_chunks_mut().0 {
            std::mem::swap(b, r);
            *a = 255;
        }
        let image = image::RgbaImage::from_raw(w as u32, h as u32, pixels).context("size")?;
        Ok(image.into())
    }
}
