//! Browser Worker transport for the fork-owned Rodent IV UCI interface.
//! This is intentionally only the message transport; asynchronous UCI
//! startup/game lifecycle is owned by the web app integration task.

use std::cell::Cell;
use std::io;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};

use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{ErrorEvent, Event, MessageEvent, Url, Worker};

use super::worker_protocol::{self, decode_message};
use super::{EngineEvent, UciTransport};

const WORKER_SCRIPT: &str = "engine/worker-bootstrap.js";

#[wasm_bindgen::prelude::wasm_bindgen(inline_js = r#"
export function postWorkerMessage(worker, payload) {
    worker.postMessage(JSON.parse(payload));
}

export function serializeWorkerMessage(data) {
    const serialized = JSON.stringify(data);
    if (typeof serialized !== "string") {
        throw new Error("Worker message is not JSON serializable");
    }
    return serialized;
}
"#)]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(catch, js_name = postWorkerMessage)]
    fn post_worker_message(worker: &Worker, payload: &str) -> Result<(), JsValue>;

    #[wasm_bindgen::prelude::wasm_bindgen(catch, js_name = serializeWorkerMessage)]
    fn serialize_worker_message(data: &JsValue) -> Result<String, JsValue>;
}

/// Owns the Worker, message receiver, and every callback registered with it.
/// The unbounded standard channel keeps callbacks nonblocking and preserves
/// Worker event order; the egui logic pass drains it with `try_recv`.
pub struct WorkerTransport {
    worker: Worker,
    events: Receiver<EngineEvent>,
    sender: Sender<EngineEvent>,
    closed: Rc<Cell<bool>>,
    shutdown: bool,
    message: Option<Closure<dyn FnMut(MessageEvent)>>,
    error: Option<Closure<dyn FnMut(ErrorEvent)>>,
    message_error: Option<Closure<dyn FnMut(Event)>>,
}

impl WorkerTransport {
    /// Create the fork Worker and send its startup payload. The `run` message
    /// disables Ponder; callers must wait for `WorkerDataReady` and then send
    /// `uci` asynchronously rather than using the blocking engine handshake.
    pub fn start() -> io::Result<Self> {
        let worker_url = worker_url().map_err(js_error)?;
        let worker = Worker::new(&worker_url.href()).map_err(js_error)?;
        let (sender, events) = mpsc::channel();
        let closed = Rc::new(Cell::new(false));

        let message = make_message_listener(sender.clone(), Rc::clone(&closed));
        let error = make_error_listener(sender.clone(), Rc::clone(&closed));
        let message_error = make_message_error_listener(sender.clone(), Rc::clone(&closed));
        let mut transport = Self {
            worker,
            events,
            sender,
            closed,
            shutdown: false,
            message: Some(message),
            error: Some(error),
            message_error: Some(message_error),
        };

        if let Err(error) = transport.install_listeners() {
            transport.shutdown();
            return Err(js_error(error));
        }
        let startup = worker_protocol::startup_message().map_err(io::Error::other)?;
        if let Err(error) = transport.post_json(&startup) {
            transport.shutdown();
            return Err(error);
        }

        Ok(transport)
    }

    fn install_listeners(&self) -> Result<(), JsValue> {
        let message = self
            .message
            .as_ref()
            .ok_or_else(|| JsValue::from_str("Worker message listener was released"))?;
        let error = self
            .error
            .as_ref()
            .ok_or_else(|| JsValue::from_str("Worker error listener was released"))?;
        let message_error = self
            .message_error
            .as_ref()
            .ok_or_else(|| JsValue::from_str("Worker messageerror listener was released"))?;

        self.worker
            .add_event_listener_with_callback("message", message.as_ref().unchecked_ref())?;
        self.worker
            .add_event_listener_with_callback("error", error.as_ref().unchecked_ref())?;
        self.worker.add_event_listener_with_callback(
            "messageerror",
            message_error.as_ref().unchecked_ref(),
        )
    }

    fn post_json(&self, payload: &str) -> io::Result<()> {
        post_worker_message(&self.worker, payload).map_err(js_error)
    }

    fn enqueue(&self, event: EngineEvent) {
        let _ = self.sender.send(event);
    }
}

impl UciTransport for WorkerTransport {
    fn send(&mut self, command: &str) -> io::Result<()> {
        if self.closed.get() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Rodent Worker transport is closed",
            ));
        }
        if command.contains('\n') || command.contains('\r') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "UCI commands must contain exactly one line",
            ));
        }

        let payload = worker_protocol::command_message(command).map_err(io::Error::other)?;
        if let Err(error) = self.post_json(&payload) {
            self.enqueue(EngineEvent::TransportError(error.to_string()));
            self.shutdown();
            return Err(error);
        }
        Ok(())
    }

    fn events(&self) -> &Receiver<EngineEvent> {
        &self.events
    }

    fn shutdown(&mut self) {
        if self.shutdown {
            return;
        }
        self.shutdown = true;
        self.closed.set(true);
        self.remove_listeners();
        self.worker.terminate();
        // Closures stay owned until listeners are removed and the Worker has
        // been terminated, so JS can never call a dropped wasm-bindgen shim.
        self.message.take();
        self.error.take();
        self.message_error.take();
    }
}

impl Drop for WorkerTransport {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_url() -> Result<Url, JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("window is unavailable"))?;
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("document is unavailable"))?;
    let base_uri = document
        .base_uri()?
        .ok_or_else(|| JsValue::from_str("document base URI is unavailable"))?;
    Url::new_with_base(WORKER_SCRIPT, &base_uri)
}

fn make_message_listener(
    sender: Sender<EngineEvent>,
    closed: Rc<Cell<bool>>,
) -> Closure<dyn FnMut(MessageEvent)> {
    Closure::wrap(Box::new(move |event: MessageEvent| {
        if closed.get() {
            return;
        }
        let result = serialize_worker_message(&event.data())
            .map_err(js_error)
            .and_then(|json| {
                decode_message(&json).map_err(|message| {
                    io::Error::new(io::ErrorKind::InvalidData, message)
                })
            });
        match result {
            Ok(Some(EngineEvent::WorkerFinished)) => {
                if !closed.replace(true) {
                    let _ = sender.send(EngineEvent::TransportError(
                        "Rodent Worker finished unexpectedly".to_owned(),
                    ));
                    let _ = sender.send(EngineEvent::WorkerFinished);
                }
            }
            Ok(Some(event)) => {
                let terminal_error = matches!(event, EngineEvent::TransportError(_));
                let _ = sender.send(event);
                if terminal_error {
                    closed.set(true);
                }
            }
            Ok(None) => {}
            Err(error) => {
                let _ = sender.send(EngineEvent::TransportError(error.to_string()));
                closed.set(true);
            }
        }
    }) as Box<dyn FnMut(MessageEvent)>)
}

fn make_error_listener(
    sender: Sender<EngineEvent>,
    closed: Rc<Cell<bool>>,
) -> Closure<dyn FnMut(ErrorEvent)> {
    Closure::wrap(Box::new(move |event: ErrorEvent| {
        if !closed.replace(true) {
            let details = format!(
                "{} ({}:{}:{})",
                event.message(),
                event.filename(),
                event.lineno(),
                event.colno()
            );
            let _ = sender.send(EngineEvent::TransportError(details));
        }
    }) as Box<dyn FnMut(ErrorEvent)>)
}

fn make_message_error_listener(
    sender: Sender<EngineEvent>,
    closed: Rc<Cell<bool>>,
) -> Closure<dyn FnMut(Event)> {
    Closure::wrap(Box::new(move |event: Event| {
        if !closed.replace(true) {
            let _ = sender.send(EngineEvent::TransportError(format!(
                "Rodent Worker could not deserialize a `{}` message",
                event.type_()
            )));
        }
    }) as Box<dyn FnMut(Event)>)
}

fn js_error(error: JsValue) -> io::Error {
    io::Error::other(format!("browser Worker bridge failed: {error:?}"))
}

impl WorkerTransport {
    fn remove_listeners(&mut self) {
        if let Some(message) = &self.message {
            let _ = self.worker.remove_event_listener_with_callback(
                "message",
                message.as_ref().unchecked_ref(),
            );
        }
        if let Some(error) = &self.error {
            let _ = self
                .worker
                .remove_event_listener_with_callback("error", error.as_ref().unchecked_ref());
        }
        if let Some(message_error) = &self.message_error {
            let _ = self.worker.remove_event_listener_with_callback(
                "messageerror",
                message_error.as_ref().unchecked_ref(),
            );
        }
    }
}
