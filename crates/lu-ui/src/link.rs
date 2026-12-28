//! Connection to the background process. All communication happens on threads, the window never
//! waits.

use eframe::egui;
use lu_core::ipc::{Client, Request, Response, State};
use std::{sync::mpsc, thread, time::Duration};

pub enum Incoming {
    State(Box<State>),
    /// The background process is gone or could not be started.
    Lost(String),
    Answer {
        request: Request,
        response: Response,
    },
}

pub struct Link {
    requests: mpsc::Sender<Request>,
    sender: mpsc::Sender<Incoming>,
    incoming: mpsc::Receiver<Incoming>,
    context: egui::Context,
}

impl Link {
    pub fn new(context: egui::Context) -> Self {
        let (sender, incoming) = mpsc::channel();
        let (requests, queue) = mpsc::channel();
        let link = Self {
            requests,
            sender,
            incoming,
            context,
        };
        link.subscribe();
        let (sender, context) = (link.sender.clone(), link.context.clone());
        thread::spawn(move || work(&queue, &sender, &context));
        link
    }

    /// Listens for changes, starts the background process if necessary.
    pub fn subscribe(&self) {
        let (sender, context) = (self.sender.clone(), self.context.clone());
        thread::spawn(move || {
            let result = Client::connect_or_start().and_then(|mut client| {
                let mut response = client.request(&Request::Subscribe)?;
                loop {
                    if let Response::State { state } = response {
                        if sender.send(Incoming::State(state)).is_err() {
                            return Ok(());
                        }
                        context.request_repaint();
                    }
                    response = client.receive()?;
                }
            });
            if let Err(e) = result {
                let _ = sender.send(Incoming::Lost(format!("{e:#}")));
                context.request_repaint();
            }
        });
    }

    pub fn send(&self, request: Request) {
        if takes_long(&request) {
            let (sender, context) = (self.sender.clone(), self.context.clone());
            thread::spawn(move || answer(request, &sender, &context));
        } else {
            let _ = self.requests.send(request);
        }
    }

    pub fn receive(&self) -> impl Iterator<Item = Incoming> {
        self.incoming.try_iter()
    }
}

/// These must not hold up a slider.
fn takes_long(request: &Request) -> bool {
    matches!(
        request,
        Request::Import { .. }
            | Request::Export { .. }
            | Request::Delete { .. }
            | Request::Screenshot { .. }
    )
}

fn work(queue: &mpsc::Receiver<Request>, sender: &mpsc::Sender<Incoming>, context: &egui::Context) {
    while let Ok(first) = queue.recv() {
        // A dragged slider produces more values than anybody can see.
        let requests: Vec<Request> = std::iter::once(first).chain(queue.try_iter()).collect();
        for (i, request) in requests.iter().enumerate() {
            if !requests[i + 1..]
                .iter()
                .any(|later| replaces(later, request))
            {
                answer(request.clone(), sender, context);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Whether `later` makes `earlier` pointless.
fn replaces(later: &Request, earlier: &Request) -> bool {
    match (later, earlier) {
        (Request::SetVolume { .. }, Request::SetVolume { .. }) => true,
        (
            Request::SetProperties {
                id: a,
                monitor: m,
                values: new,
            },
            Request::SetProperties {
                id: b,
                monitor: n,
                values: old,
            },
        ) => a == b && m == n && old.keys().all(|name| new.contains_key(name)),
        (Request::PatchSettings { patch: new }, Request::PatchSettings { patch: old }) => {
            match (new.as_object(), old.as_object()) {
                (Some(new), Some(old)) => old.keys().all(|name| new.contains_key(name)),
                _ => false,
            }
        }
        _ => false,
    }
}

fn answer(request: Request, sender: &mpsc::Sender<Incoming>, context: &egui::Context) {
    let response = Client::connect()
        .and_then(|mut client| client.request(&request))
        .unwrap_or_else(|e| Response::error(&e));
    let _ = sender.send(Incoming::Answer { request, response });
    context.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;
    use lu_core::ipc::Amount;
    use serde_json::json;

    #[test]
    fn only_equal_changes_are_merged() {
        let volume = |v| Request::SetVolume {
            volume: Amount::To(v),
        };
        assert!(replaces(&volume(2.0), &volume(1.0)));
        let patch = |p| Request::PatchSettings { patch: p };
        assert!(replaces(
            &patch(json!({"a": 1, "b": 2})),
            &patch(json!({"a": 0}))
        ));
        assert!(!replaces(&patch(json!({"a": 1})), &patch(json!({"b": 0}))));
        assert!(!replaces(&Request::Quit, &volume(1.0)));
    }
}
