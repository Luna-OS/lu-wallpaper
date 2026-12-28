//! Writes files in the background.
//!
//! Dragging a slider changes a value many times per second. The engine thread owns windows that
//! are attached to Explorer's input queue and must not wait for the disk, so writes are handed
//! over here and merged.

use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf, sync::mpsc, thread, time::Duration};

const DELAY: Duration = Duration::from_millis(400);

pub struct Saver {
    sender: Option<mpsc::Sender<(PathBuf, Option<Value>)>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Saver {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel::<(PathBuf, Option<Value>)>();
        let thread = thread::Builder::new()
            .name("saver".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                while let Ok(first) = receiver.recv() {
                    let mut files = BTreeMap::from([first]);
                    let mut open = true;
                    let deadline = std::time::Instant::now() + DELAY;
                    while open {
                        let left = deadline.saturating_duration_since(std::time::Instant::now());
                        match receiver.recv_timeout(left) {
                            Ok((path, value)) => {
                                files.insert(path, value);
                            }
                            Err(_) => open = false,
                        }
                    }
                    for (path, value) in files {
                        let result = match value {
                            Some(value) => lu_core::json::write(&path, &value),
                            None => match std::fs::remove_file(&path) {
                                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                                _ => Ok(()),
                            },
                        };
                        if let Err(e) = result {
                            log::error!("save: {e:#}");
                        }
                    }
                }
            })
            .ok();
        Self {
            sender: Some(sender),
            thread,
        }
    }

    /// `None` deletes the file.
    pub fn save(&self, path: PathBuf, value: Option<Value>) {
        if let Some(sender) = &self.sender {
            let _ = sender.send((path, value));
        }
    }
}

impl Drop for Saver {
    /// Writes everything that is still pending.
    fn drop(&mut self) {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
