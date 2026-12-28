//! Named pipe server for UI and CLI.

use crate::{engine::Message, platform::Mailbox};
use anyhow::Result;
use interprocess::local_socket::{
    GenericNamespaced, ListenerOptions, Stream, ToNsName, traits::ListenerExt as _,
};
use lu_core::ipc::{Request, Response, read_line, socket_name, write_line};
use std::{
    io::{BufReader, Write},
    sync::mpsc,
    thread,
};

const STACK: usize = 512 * 1024;

pub fn start(mailbox: Mailbox) -> Result<()> {
    let name = socket_name().to_ns_name::<GenericNamespaced>()?;
    let listener = ListenerOptions::new().name(name).create_sync()?;
    thread::Builder::new()
        .name("ipc".into())
        .stack_size(STACK)
        .spawn(move || {
            for connection in listener.incoming() {
                match connection {
                    Ok(stream) => {
                        let mailbox = mailbox.clone();
                        let spawned = thread::Builder::new()
                            .name("ipc-client".into())
                            .stack_size(STACK)
                            .spawn(move || {
                                if let Err(e) = serve(stream, &mailbox) {
                                    log::debug!("client: {e:#}");
                                }
                            });
                        if let Err(e) = spawned {
                            log::error!("client thread: {e}");
                        }
                    }
                    Err(e) => {
                        log::warn!("pipe: {e}");
                        // Never spin if the pipe is permanently broken.
                        thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
            }
        })?;
    Ok(())
}

fn serve(stream: Stream, mailbox: &Mailbox) -> Result<()> {
    let mut stream = BufReader::new(stream);
    loop {
        let request = match read_line::<Request>(&mut stream) {
            Ok(Some(request)) => request,
            Ok(None) => return Ok(()),
            Err(e) => {
                write_line(stream.get_mut(), &Response::error(&e))?;
                return Err(e);
            }
        };
        let (sender, receiver) = mpsc::channel();
        if request == Request::Subscribe {
            mailbox.send(Message::Subscribe(sender));
            for state in receiver {
                write_line(stream.get_mut(), &state)?;
            }
            return Ok(());
        }
        mailbox.send(Message::Request(
            request,
            Box::new(move |response| {
                let _ = sender.send(response);
            }),
        ));
        match receiver.recv() {
            Ok(response) => write_line(stream.get_mut(), &response)?,
            // Shutting down.
            Err(_) => return Ok(stream.get_mut().flush()?),
        }
    }
}
