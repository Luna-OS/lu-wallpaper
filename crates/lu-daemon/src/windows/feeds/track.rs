//! The song that is playing right now, from any player that supports the media overlay of Windows.

use super::{Courier, Stop};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use windows::{
    Foundation::TypedEventHandler,
    Media::{
        Control::{
            GlobalSystemMediaTransportControlsSession as Session,
            GlobalSystemMediaTransportControlsSessionManager as Manager,
        },
        MediaPlaybackType,
    },
    Storage::Streams::{Buffer, DataReader, InputStreamOptions},
};

/// How often the thread looks whether an event has arrived.
const INTERVAL: Duration = Duration::from_millis(250);
/// Cover art larger than this is left out.
const MAX_COVER: u64 = 8 * 1024 * 1024;

/// Removes the event handler of a session.
struct Watched {
    session: Session,
    token: i64,
}

impl Watched {
    fn new(session: Session, changed: &Arc<AtomicBool>) -> Result<Self> {
        let changed = changed.clone();
        let token = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            changed.store(true, Ordering::Release);
            Ok(())
        }))?;
        Ok(Self { session, token })
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.token);
    }
}

pub fn run(stop: &Stop) -> Result<()> {
    let courier = Courier::new("track", |f| f.now_playing);
    let manager = Manager::RequestAsync()?.join()?;
    let switched = Arc::new(AtomicBool::new(true));
    let changed = Arc::new(AtomicBool::new(true));
    let flag = switched.clone();
    let token = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        flag.store(true, Ordering::Release);
        Ok(())
    }))?;
    let mut current: Option<Watched> = None;
    let mut sent = None;
    loop {
        if switched.swap(false, Ordering::AcqRel) {
            // There is an error instead of an empty result if nothing is playing.
            current = manager
                .GetCurrentSession()
                .ok()
                .and_then(|s| Watched::new(s, &changed).ok());
            changed.store(true, Ordering::Release);
        }
        if changed.swap(false, Ordering::AcqRel) {
            let track = match &current {
                Some(watched) => describe(&watched.session).unwrap_or_default(),
                None => None,
            };
            let track = track.unwrap_or(Value::Null).to_string();
            if sent.as_ref() != Some(&track) {
                if courier.send(json!(track)) {
                    sent = Some(track);
                } else {
                    changed.store(true, Ordering::Release);
                }
            }
        }
        if stop.wait(INTERVAL) {
            break;
        }
    }
    let _ = manager.RemoveCurrentSessionChanged(token);
    Ok(())
}

fn describe(session: &Session) -> Result<Option<Value>> {
    let media = session.TryGetMediaPropertiesAsync()?.join()?;
    let title = media.Title()?.to_string();
    if title.is_empty() {
        return Ok(None);
    }
    let kind = match media.PlaybackType().and_then(|t| t.Value()) {
        Ok(MediaPlaybackType::Music) => "Music",
        Ok(MediaPlaybackType::Video) => "Video",
        Ok(MediaPlaybackType::Image) => "Image",
        _ => "Unknown",
    };
    let genres: Vec<String> = media
        .Genres()
        .map(|g| g.into_iter().map(|g| g.to_string()).collect())
        .unwrap_or_default();
    Ok(Some(json!({
        "AlbumArtist": media.AlbumArtist()?.to_string(),
        "AlbumTitle": media.AlbumTitle()?.to_string(),
        "AlbumTrackCount": media.AlbumTrackCount()?,
        "Artist": media.Artist()?.to_string(),
        "Genres": genres,
        "PlaybackType": kind,
        "Subtitle": media.Subtitle()?.to_string(),
        "Thumbnail": cover(&media).ok(),
        "Title": title,
        "TrackNumber": media.TrackNumber()?,
    })))
}

/// Cover art as base64.
fn cover(
    media: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Result<String> {
    let stream = media.Thumbnail()?.OpenReadAsync()?.join()?;
    let size = stream.Size()?;
    anyhow::ensure!(size > 0 && size <= MAX_COVER, "cover has {size} bytes");
    let buffer = Buffer::Create(size as u32)?;
    let buffer = stream
        .ReadAsync(&buffer, size as u32, InputStreamOptions::None)?
        .join()?;
    let mut bytes = vec![0; buffer.Length()? as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
    Ok(base64(&bytes))
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .chain([&0, &0])
            .take(3)
            .fold(0u32, |n, b| n << 8 | u32::from(*b));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_with_padding() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
        ] {
            assert_eq!(super::base64(plain.as_bytes()), coded);
        }
    }
}
