//! Browser glue: the real DOM and the real WebSocket behind the pure logic.

use crate::net::{protocols, Session};
use crate::{render, Dom};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::{Document, Element, MessageEvent, WebSocket};

struct WebDom {
    doc: Document,
}

impl Dom for WebDom {
    type Node = Element;

    fn by_id(&self, id: &str) -> Option<Element> {
        self.doc.get_element_by_id(id)
    }

    fn create(&self, tag: &str) -> Element {
        // Tag names are fixed strings in this crate, so this cannot fail.
        self.doc.create_element(tag).expect("valid tag name")
    }

    fn set_text(&self, node: &Element, text: &str) {
        node.set_text_content(Some(text));
    }

    fn set_attr(&self, node: &Element, name: &str, value: &str) {
        let _ = node.set_attribute(name, value);
    }

    fn append(&self, parent: &Element, child: Element) {
        let _ = parent.append_child(&child);
    }

    fn clear(&self, node: &Element) {
        node.set_text_content(None);
    }
}

fn status(dom: &WebDom, text: &str) {
    if let Some(el) = dom.by_id("status") {
        dom.set_text(&el, text);
    }
}

fn token(doc: &Document) -> String {
    doc.query_selector("meta[name=monitor-token]")
        .ok()
        .flatten()
        .and_then(|m| m.get_attribute("content"))
        .unwrap_or_default()
}

#[wasm_bindgen(start)]
pub fn start() {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let dom = Rc::new(WebDom { doc });
    if connect(&dom).is_err() {
        status(&dom, "Could not open the connection.");
    }
}

fn connect(dom: &Rc<WebDom>) -> Result<(), JsValue> {
    let token = token(&dom.doc);
    if token.is_empty() {
        status(
            dom,
            "No token. Open the launch URL printed by armature-monitor.",
        );
        return Ok(());
    }
    let location = web_sys::window().ok_or("no window")?.location();
    let scheme = if location.protocol()? == "https:" {
        "wss"
    } else {
        "ws"
    };
    let url = format!("{scheme}://{}/ws", location.host()?);
    let offered = js_sys::Array::new();
    for p in protocols(&token) {
        offered.push(&JsValue::from_str(&p));
    }
    let ws = WebSocket::new_with_str_sequence(&url, &offered)?;
    status(dom, "Connecting...");

    let session = Rc::new(RefCell::new(Session::default()));
    let code_panel = crate::code::CodePanel::default();
    let on_open = {
        let dom = dom.clone();
        Closure::<dyn FnMut()>::new(move || status(&dom, "Connected."))
    };
    ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));
    let on_message = {
        let dom = dom.clone();
        Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            let Some(text) = ev.data().as_string() else {
                return;
            };
            let mut s = session.borrow_mut();
            match s.apply_text(&text) {
                Ok(true) => {
                    if let Some(snap) = s.snapshot() {
                        render(&*dom, snap, &code_panel);
                    }
                    status(&dom, "Connected.");
                }
                Ok(false) => status(&dom, "Connected."),
                Err(_) => status(&dom, "Ignored a frame the client could not read."),
            }
        })
    };
    ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    let on_close = {
        let dom = dom.clone();
        Closure::<dyn FnMut()>::new(move || status(&dom, "Disconnected. Reload to reconnect."))
    };
    ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
    // The page lives as long as the socket; the callbacks must outlive this call.
    on_open.forget();
    on_message.forget();
    on_close.forget();
    Ok(())
}
