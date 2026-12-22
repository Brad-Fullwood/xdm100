//! Threads for everything that can block, so the window does not wait on the mic or PipeWire.
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::{
    os::unix::net::UnixStream,
    process::Command,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread,
    time::Duration,
};
use xdm100_core::{
    gain,
    ipc::{self, Client, Event, Request},
};

pub const LISTEN: Duration = Duration::from_secs(8);

pub enum Update {
    /// The service connection opened or closed.
    Connected(bool),
    Service(Event),
    /// `None` when PipeWire has no XDM-100.
    Gain(Option<f32>),
    Assist(Result<f32, String>),
}

pub enum GainRequest {
    Set(f32),
    Assist,
}

pub struct Workers {
    pub service: Sender<Request>,
    pub gain: Sender<GainRequest>,
}

pub fn start() -> (Workers, UnboundedReceiver<Update>) {
    let (updates, received) = unbounded();
    let (service, service_rx) = channel();
    let (gain, gain_rx) = channel();
    let socket = Arc::new(Mutex::new(None));
    thread::spawn({
        let (updates, socket) = (updates.clone(), socket.clone());
        move || read_service(&updates, &socket)
    });
    thread::spawn(move || write_requests(&service_rx, &socket));
    thread::spawn(move || control_gain(&gain_rx, &updates));
    (Workers { service, gain }, received)
}

fn read_service(updates: &UnboundedSender<Update>, socket: &Mutex<Option<UnixStream>>) {
    let mut started = false;
    loop {
        if let Ok(client) = Client::connect() {
            let ready = client
                .send(&Request::Meters(true))
                .and_then(|()| client.send(&Request::Get));
            let (writer, mut next) = client.split();
            *socket.lock().unwrap() = Some(writer);
            let _ = updates.unbounded_send(Update::Connected(ready.is_ok()));
            while let Ok(event) = next() {
                let _ = updates.unbounded_send(Update::Service(event));
            }
            *socket.lock().unwrap() = None;
        } else if !started {
            started = true;
            let _ = Command::new("systemctl")
                .args(["--user", "start", "xdm100.service"])
                .status();
            continue;
        }
        let _ = updates.unbounded_send(Update::Connected(false));
        thread::sleep(Duration::from_secs(1));
    }
}

/// A slider sends a value for every pixel it moves. The mic gets the newest one 25 times a second.
fn write_requests(requests: &Receiver<Request>, socket: &Mutex<Option<UnixStream>>) {
    let mut held = None;
    while let Some(mut request) = held.take().or_else(|| requests.recv().ok()) {
        while matches!(request, Request::Set(_))
            && let Ok(next) = requests.try_recv()
        {
            if !matches!(next, Request::Set(_)) {
                held = Some(next);
                break;
            }
            request = next;
        }
        if let Some(socket) = &*socket.lock().unwrap() {
            let _ = ipc::send(socket, &request);
        }
        thread::sleep(Duration::from_millis(40));
    }
}

fn control_gain(requests: &Receiver<GainRequest>, updates: &UnboundedSender<Update>) {
    let mut wait = Duration::ZERO;
    loop {
        let mut request =
            match requests.recv_timeout(std::mem::replace(&mut wait, Duration::from_secs(2))) {
                Ok(request) => Some(request),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
        while let Some(GainRequest::Set(_)) = request
            && let Ok(newer) = requests.try_recv()
        {
            request = Some(newer);
        }
        let source = gain::source().ok().flatten();
        let update = match (&source, request) {
            (None, Some(GainRequest::Assist)) => {
                Update::Assist(Err("the mic is not connected".into()))
            }
            (None, _) => Update::Gain(None),
            (Some(source), None) => Update::Gain(Some(source.gain_db)),
            // The next poll reports the gain PipeWire settled on.
            (Some(source), Some(GainRequest::Set(db))) => match gain::set(source, db) {
                Ok(()) => continue,
                Err(_) => Update::Gain(Some(source.gain_db)),
            },
            (Some(source), Some(GainRequest::Assist)) => Update::Assist(
                gain::assist(source, LISTEN)
                    .and_then(|db| gain::set(source, db).map(|()| db))
                    .map_err(|e| format!("{e:#}")),
            ),
        };
        if updates.unbounded_send(update).is_err() {
            return;
        }
    }
}
