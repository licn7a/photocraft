//! [AGENCYOS] Browser transport for the control dispatcher.
//!
//! Modification for AgencyOS. Upstream's browser build has no way for a page to reach
//! `photocraft_ui_egui::control`: a browser cannot listen on a socket, so the desktop app's TCP
//! transport has no browser equivalent. This module supplies one. It hands the running app the
//! same `ControlRequest` channel the desktop transport feeds (`PhotocraftApp::with_control`) and
//! exposes two functions on `window` so a same-origin parent frame can send one control-protocol
//! JSON line and poll for its reply.
//!
//! Nothing else changes here: the dispatcher, its method table and the command registry are
//! upstream's, untouched. See the branch name and the commit message for the full modification
//! notice under Apache-2.0 section 4(b).

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use photocraft_ui_egui::control::{ControlRequest, ControlResponse};
use serde_json::{Value, json};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

type Pending = HashMap<String, Receiver<ControlResponse>>;
type State = (Sender<ControlRequest>, Pending);

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// The closures handed to JavaScript: dropping one would make the page call into freed memory.
    static KEEP_ALIVE: RefCell<Vec<Closure<dyn FnMut(String) -> JsValue>>> = const { RefCell::new(Vec::new()) };
}

/// Start the transport. The receiver goes to the app, which drains it between frames.
pub fn install() -> Receiver<ControlRequest> {
    let (tx, rx) = channel();
    STATE.with(|state| *state.borrow_mut() = Some((tx, Pending::new())));
    expose();
    rx
}

/// `window.photocraftControlSend(line)`: queue one control-protocol request, reply with its id.
fn send_line(line: &str) -> String {
    let parsed: Value = match serde_json::from_str(line) {
        Ok(value) => value,
        Err(e) => return json!({"error": format!("bad JSON: {e}")}).to_string(),
    };
    let id = match parsed.get("id") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return json!({"error": "missing id"}).to_string(),
    };
    let Some(method) = parsed.get("method").and_then(Value::as_str) else {
        return json!({"error": "missing method"}).to_string();
    };
    let params = parsed.get("params").cloned().unwrap_or(Value::Null);
    let (request, reply) = ControlRequest::new(method, params);
    let queued = STATE.with(|state| {
        let mut guard = state.borrow_mut();
        match guard.as_mut() {
            None => false,
            Some((tx, pending)) => {
                pending.insert(id.clone(), reply);
                tx.send(request).is_ok()
            }
        }
    });
    if queued { id } else { json!({"error": "the editor is not accepting requests yet"}).to_string() }
}

/// `window.photocraftControlPoll(id)`: the reply as JSON text, or `null` while it is pending.
fn poll_line(id: &str) -> Option<String> {
    STATE.with(|state| {
        let mut guard = state.borrow_mut();
        let Some((_, pending)) = guard.as_mut() else {
            return Some(json!({"error": "the transport is not running"}).to_string());
        };
        let Some(reply) = pending.remove(id) else {
            return Some(json!({"error": "unknown request id"}).to_string());
        };
        match reply.try_recv() {
            Ok(value) => Some(value.to_string()),
            Err(TryRecvError::Empty) => {
                pending.insert(id.to_string(), reply);
                None
            }
            Err(TryRecvError::Disconnected) => Some(json!({"error": "the editor dropped the request"}).to_string()),
        }
    })
}

fn expose() {
    let send = Closure::<dyn FnMut(String) -> JsValue>::new(|line: String| JsValue::from_str(&send_line(&line)));
    let poll = Closure::<dyn FnMut(String) -> JsValue>::new(|id: String| match poll_line(&id) {
        Some(text) => JsValue::from_str(&text),
        None => JsValue::NULL,
    });
    if let Some(window) = web_sys::window() {
        let send_fn: &js_sys::Function = send.as_ref().unchecked_ref();
        let poll_fn: &js_sys::Function = poll.as_ref().unchecked_ref();
        let _ = js_sys::Reflect::set(window.as_ref(), &JsValue::from_str("photocraftControlSend"), send_fn);
        let _ = js_sys::Reflect::set(window.as_ref(), &JsValue::from_str("photocraftControlPoll"), poll_fn);
    }
    KEEP_ALIVE.with(|keep| {
        let mut keep = keep.borrow_mut();
        keep.push(send);
        keep.push(poll);
    });
}
