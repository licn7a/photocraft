//! [AGENCYOS] File bytes for the browser control transport.
//!
//! Modification for AgencyOS. The control protocol's file methods (`app.open`, `app.save`) read and
//! write through `Services::automation_read` and `Services::automation_write`, which only the
//! desktop build wires (to a filesystem under its automation roots). A browser has no filesystem,
//! so this module supplies the same two capabilities over the page: the page hands document bytes
//! in under a key, and takes saved bytes back out under the same key.
//!
//! The key is an opaque label, never resolved and never written anywhere. Nothing is capped and no
//! temporary file is made: the bytes exist only in memory between the two calls, and the caller
//! stores them wherever it keeps documents.
//!
//! See the branch name and the commit message for the Apache-2.0 section 4(b) modification notice.

use std::cell::RefCell;
use std::collections::HashMap;

use photocraft_ui_egui::AutomationReadResult;
use serde_json::Value;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsValue;

type Blobs = HashMap<String, Vec<u8>>;

thread_local! {
    /// Bytes the page provided, waiting for `app.open`.
    static INBOUND: RefCell<Blobs> = RefCell::new(HashMap::new());
    /// Bytes the app wrote, waiting for the page to take them.
    static OUTBOUND: RefCell<Blobs> = RefCell::new(HashMap::new());
}

/// Expose the page's side of the transport on `window`. The closures live for the page's lifetime.
pub fn install() {
    let Some(window) = web_sys::window() else { return };
    let put = Closure::<dyn FnMut(JsValue, JsValue) -> JsValue>::new(put_file).into_js_value();
    let take = Closure::<dyn FnMut(JsValue) -> JsValue>::new(take_file).into_js_value();
    let keys = Closure::<dyn FnMut() -> JsValue>::new(saved_keys).into_js_value();
    let _ = js_sys::Reflect::set(window.as_ref(), &JsValue::from_str("photocraftPutFile"), &put);
    let _ = js_sys::Reflect::set(window.as_ref(), &JsValue::from_str("photocraftTakeFile"), &take);
    let _ = js_sys::Reflect::set(window.as_ref(), &JsValue::from_str("photocraftSavedKeys"), &keys);
}

/// `window.photocraftPutFile(key, bytes)`: the bytes `app.open` should read for `key`.
/// Returns the number of bytes kept, or an error string.
fn put_file(key: JsValue, bytes: JsValue) -> JsValue {
    let Some(key) = key.as_string() else {
        return JsValue::from_str("error: the key must be a string");
    };
    let data = js_sys::Uint8Array::new(&bytes).to_vec();
    let len = data.len();
    INBOUND.with(|inbound| {
        inbound.borrow_mut().insert(key, data);
    });
    JsValue::from_f64(len as f64)
}

/// `window.photocraftTakeFile(key)`: the bytes the app saved for `key`, as a Uint8Array, or null.
/// Taking them removes them, so a stale copy is never read twice.
fn take_file(key: JsValue) -> JsValue {
    let Some(key) = key.as_string() else { return JsValue::NULL };
    match OUTBOUND.with(|outbound| outbound.borrow_mut().remove(&key)) {
        Some(bytes) => js_sys::Uint8Array::from(bytes.as_slice()).into(),
        None => JsValue::NULL,
    }
}

/// `window.photocraftSavedKeys()`: keys holding bytes the page has not taken yet.
fn saved_keys() -> JsValue {
    let keys: Vec<String> = OUTBOUND.with(|outbound| outbound.borrow().keys().cloned().collect());
    js_sys::Array::from_iter(keys.into_iter().map(JsValue::from)).into()
}

/// `Services::automation_read`: the bytes the page provided for `key`.
pub fn read(key: &str) -> Result<AutomationReadResult, String> {
    let bytes = INBOUND.with(|inbound| inbound.borrow_mut().remove(key)).ok_or_else(|| {
        format!("no bytes are waiting for `{key}`: call window.photocraftPutFile(key, bytes) first")
    })?;
    let name = key.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or(key).to_string();
    Ok(AutomationReadResult { name, bytes, save_path: Some(key.to_string()) })
}

/// `Services::automation_write`: keep the bytes for the page to take, and wake it.
pub fn write(key: &str, bytes: &[u8]) -> Result<(), String> {
    OUTBOUND.with(|outbound| {
        outbound.borrow_mut().insert(key.to_string(), bytes.to_vec());
    });
    if let Some(window) = web_sys::window()
        && let Ok(event) = web_sys::Event::new("photocraft-saved")
    {
        let _ = window.dispatch_event(&event);
    }
    Ok(())
}

/// `Services::automation_authorize`: the page owns the bytes it hands in and asks for, so there is
/// no filesystem authority to check. The key is a label, never a path to resolve.
pub fn authorize(_key: &str, _params: &Value) -> photocraft_engine::Result<()> {
    Ok(())
}
