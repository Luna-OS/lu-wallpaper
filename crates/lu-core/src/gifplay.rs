//! Streaming GIF player: keeps one composited frame in memory instead of all of them.

use crate::i18n::tr;
use anyhow::{Context, Result, ensure};
use gif::{ColorOutput, DecodeOptions, Decoder, DisposalMethod, MemoryLimit};
use std::{io::Cursor, sync::Arc, time::Duration};

type Source = Cursor<Arc<[u8]>>;

pub struct GifPlayer {
    data: Arc<[u8]>,
    decoder: Decoder<Source>,
    width: usize,
    height: usize,
    /// Composited RGBA image.
    canvas: Vec<u8>,
    /// Copy of the canvas for `DisposalMethod::Previous`.
    backup: Vec<u8>,
    /// What has to happen to the last frame before the next one is drawn.
    dispose: DisposalMethod,
    dispose_area: Area,
    frames_in_loop: usize,
}

/// Part of the canvas, already clipped to it.
#[derive(Copy, Clone, Default)]
struct Area {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

fn open(data: &Arc<[u8]>) -> Result<Decoder<Source>> {
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.set_memory_limit(MemoryLimit::Bytes(
        const { std::num::NonZeroU64::new(512 * 1024 * 1024).unwrap() },
    ));
    options
        .read_info(Cursor::new(data.clone()))
        .context(tr("GIF nicht lesbar", "GIF cannot be read"))
}

fn no_frame() -> &'static str {
    tr("GIF enthält kein Bild", "GIF has no image")
}

impl GifPlayer {
    pub fn new(data: Vec<u8>) -> Result<Self> {
        let data: Arc<[u8]> = data.into();
        let decoder = open(&data)?;
        let (width, height) = (usize::from(decoder.width()), usize::from(decoder.height()));
        ensure!(
            width > 0 && height > 0,
            "{}",
            tr("GIF ist leer", "GIF is empty")
        );
        Ok(Self {
            canvas: vec![0; width * height * 4],
            data,
            decoder,
            width,
            height,
            backup: Vec::new(),
            dispose: DisposalMethod::Any,
            dispose_area: Area::default(),
            frames_in_loop: 0,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width as u32, self.height as u32)
    }

    pub fn canvas(&self) -> &[u8] {
        &self.canvas
    }

    pub fn rewind(&mut self) -> Result<()> {
        self.decoder = open(&self.data)?;
        self.canvas.fill(0);
        self.dispose = DisposalMethod::Any;
        self.frames_in_loop = 0;
        Ok(())
    }

    /// Draws the next frame onto the canvas and returns how long to show it. `None` means that
    /// the file has a single frame, so there is nothing to animate.
    pub fn advance(&mut self) -> Result<Option<Duration>> {
        if let Some(delay) = self.draw_next()? {
            return Ok(Some(delay));
        }
        ensure!(self.frames_in_loop > 0, "{}", no_frame());
        if self.frames_in_loop == 1 {
            return Ok(None);
        }
        self.rewind()?;
        self.draw_next()?.context(no_frame()).map(Some)
    }

    fn draw_next(&mut self) -> Result<Option<Duration>> {
        let stride = self.width * 4;
        let frame = match self.decoder.read_next_frame() {
            Ok(frame) => frame,
            // A truncated file loops at the damaged spot.
            Err(_) if self.frames_in_loop > 0 => None,
            Err(e) => return Err(e).context(tr("GIF ist beschädigt", "GIF is damaged")),
        };
        let Some(frame) = frame else { return Ok(None) };

        let old = self.dispose_area;
        for y in old.y..old.y + old.h {
            let row = y * stride + old.x * 4..y * stride + (old.x + old.w) * 4;
            match self.dispose {
                DisposalMethod::Background => self.canvas[row].fill(0),
                DisposalMethod::Previous => {
                    self.canvas[row.clone()].copy_from_slice(&self.backup[row])
                }
                DisposalMethod::Any | DisposalMethod::Keep => break,
            }
        }
        if frame.dispose == DisposalMethod::Previous {
            self.backup.clone_from(&self.canvas);
        }

        let (x, y) = (usize::from(frame.left), usize::from(frame.top));
        let area = Area {
            x: x.min(self.width),
            y: y.min(self.height),
            w: usize::from(frame.width).min(self.width.saturating_sub(x)),
            h: usize::from(frame.height).min(self.height.saturating_sub(y)),
        };
        let source_rows = frame
            .buffer
            .chunks_exact(usize::from(frame.width).max(1) * 4);
        for (row, source) in (area.y..area.y + area.h).zip(source_rows) {
            let start = row * stride + area.x * 4;
            let target = &mut self.canvas[start..start + area.w * 4];
            for (dst, src) in target
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(source.as_chunks().0)
            {
                if src[3] != 0 {
                    *dst = *src;
                }
            }
        }
        self.dispose = frame.dispose;
        self.dispose_area = area;
        self.frames_in_loop += 1;
        // Browsers treat 0 and 10 ms as 100 ms, files rely on that.
        let delay = if frame.delay <= 1 { 10 } else { frame.delay };
        Ok(Some(Duration::from_millis(u64::from(delay) * 10)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gif::{Encoder, Frame};

    const RED: u8 = 0;
    const BLUE: u8 = 1;
    const CLEAR: u8 = 2;

    fn frame(left: u16, w: u16, pixels: &[u8], dispose: DisposalMethod) -> Frame<'static> {
        Frame {
            left,
            width: w,
            height: 1,
            delay: 4,
            dispose,
            transparent: Some(CLEAR),
            buffer: pixels.to_vec().into(),
            ..Default::default()
        }
    }

    /// 3x1 pixels.
    fn encode(frames: &[Frame]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = Encoder::new(&mut out, 3, 1, &[255, 0, 0, 0, 0, 255, 0, 0, 0]).unwrap();
        for f in frames {
            enc.write_frame(f).unwrap();
        }
        drop(enc);
        out
    }

    fn colours(p: &GifPlayer) -> String {
        p.canvas()
            .chunks(4)
            .map(|c| match c {
                [255, 0, 0, 255] => 'r',
                [0, 0, 255, 255] => 'b',
                [_, _, _, 0] => '.',
                _ => '?',
            })
            .collect()
    }

    fn play(frames: &[Frame], count: usize) -> Vec<String> {
        let mut p = GifPlayer::new(encode(frames)).unwrap();
        (0..count)
            .map(|_| {
                assert_eq!(p.advance().unwrap(), Some(Duration::from_millis(40)));
                colours(&p)
            })
            .collect()
    }

    #[test]
    fn composites_and_loops() {
        let frames = [
            frame(0, 3, &[RED, RED, RED], DisposalMethod::Keep),
            frame(1, 2, &[BLUE, CLEAR], DisposalMethod::Keep),
        ];
        assert_eq!(play(&frames, 4), ["rrr", "rbr", "rrr", "rbr"]);
    }

    #[test]
    fn disposal_methods() {
        let frames = [
            frame(0, 3, &[RED, RED, RED], DisposalMethod::Keep),
            frame(0, 1, &[BLUE], DisposalMethod::Previous),
            frame(1, 1, &[BLUE], DisposalMethod::Background),
            frame(2, 1, &[BLUE], DisposalMethod::Keep),
        ];
        assert_eq!(play(&frames, 4), ["rrr", "brr", "rbr", "r.b"]);
    }

    #[test]
    fn single_frame_stops() {
        let mut p = GifPlayer::new(encode(&[frame(0, 1, &[RED], DisposalMethod::Keep)])).unwrap();
        assert!(p.advance().unwrap().is_some());
        assert_eq!(p.advance().unwrap(), None);
        assert_eq!(colours(&p), "r..");
    }

    #[test]
    fn frame_outside_of_the_canvas_is_clipped() {
        let frames = [
            frame(2, 3, &[RED, BLUE, BLUE], DisposalMethod::Background),
            frame(9, 1, &[RED], DisposalMethod::Keep),
        ];
        let mut p = match GifPlayer::new(encode(&frames)) {
            Ok(p) => p,
            Err(_) => return,
        };
        // Either refused or clipped, but never a panic.
        while p.frames_in_loop < 2 && p.advance().is_ok() {}
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(GifPlayer::new(b"nope".to_vec()).is_err());
        let mut truncated = encode(&[frame(0, 3, &[RED, RED, RED], DisposalMethod::Keep)]);
        truncated.truncate(30);
        if let Ok(mut p) = GifPlayer::new(truncated) {
            assert!(p.advance().is_err());
        }
    }
}
