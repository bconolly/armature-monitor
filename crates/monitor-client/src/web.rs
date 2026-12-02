//! Browser glue: the real DOM and the real WebSocket behind the pure logic.

use crate::gate::{
    approve_body, parse_approve_reply, parse_dialog_reply, Gate, Input, Modal, Request, APPROVE_ID,
    BUTTON_ID, CANCEL_ID, DIALOG_ID, GATE_ID,
};
use crate::net::{protocols, Session};
use crate::{render, Dom};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::{
    Document, Element, Event, HtmlButtonElement, HtmlDialogElement, HtmlElement, MessageEvent,
    WebSocket, XmlHttpRequest,
};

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

impl Modal for WebDom {
    fn show_modal(&self, node: &Element) {
        if let Some(d) = node.dyn_ref::<HtmlDialogElement>() {
            // Throws if the dialog is already open; nothing to do then.
            let _ = d.show_modal();
        }
    }

    fn close_modal(&self, node: &Element) {
        if let Some(d) = node.dyn_ref::<HtmlDialogElement>() {
            d.close();
        }
    }

    fn focus(&self, node: &Element) {
        if let Some(h) = node.dyn_ref::<HtmlElement>() {
            let _ = h.focus();
        }
    }

    fn set_disabled(&self, node: &Element, disabled: bool) {
        if let Some(b) = node.dyn_ref::<HtmlButtonElement>() {
            b.set_disabled(disabled);
        }
    }
}

/// The page's gate: its state machine, and what it needs to talk to the server.
struct GatePage {
    dom: Rc<WebDom>,
    gate: RefCell<Gate>,
    token: String,
}

/// Feed one input to the gate and make the request it asks for. A nested call (the dialog's
/// own `close` event arriving while it is being closed) finds the gate busy and is dropped:
/// it would only report a close the gate already knows about.
fn dispatch(page: &Rc<GatePage>, input: Input) {
    let request = match page.gate.try_borrow_mut() {
        Ok(mut g) => g.handle(&*page.dom, input),
        Err(_) => return,
    };
    match request {
        Some(Request::Dialog) => post(page, "/api/gate/dialog", "{}".to_string(), |s, b| {
            Input::Loaded(parse_dialog_reply(s, b))
        }),
        Some(Request::Approve { nonce, hash }) => {
            post(
                page,
                "/api/gate/approve",
                approve_body(&nonce, &hash),
                |s, b| Input::Approved(parse_approve_reply(s, b)),
            );
        }
        None => {}
    }
}

/// A same-origin JSON POST with the page token. A network failure is reported as status 0, which
/// the reply parsers treat as a refusal.
fn post(page: &Rc<GatePage>, path: &str, body: String, done: fn(u16, &str) -> Input) {
    let Ok(xhr) = XmlHttpRequest::new() else {
        dispatch(page, done(0, ""));
        return;
    };
    let sent = xhr
        .open_with_async("POST", path, true)
        .and_then(|()| xhr.set_request_header("content-type", "application/json"))
        .and_then(|()| xhr.set_request_header("x-monitor-token", &page.token))
        .and_then(|()| xhr.send_with_opt_str(Some(&body)));
    if sent.is_err() {
        dispatch(page, done(0, ""));
        return;
    }
    let finish = {
        let (page, xhr) = (page.clone(), xhr.clone());
        Closure::<dyn FnMut()>::new(move || {
            let status = xhr.status().unwrap_or(0);
            let text = xhr.response_text().ok().flatten().unwrap_or_default();
            dispatch(&page, done(status, &text));
        })
    };
    xhr.set_onload(Some(finish.as_ref().unchecked_ref()));
    let failed = {
        let page = page.clone();
        Closure::<dyn FnMut()>::new(move || dispatch(&page, done(0, "")))
    };
    xhr.set_onerror(Some(failed.as_ref().unchecked_ref()));
    // One pair per request; the browser drops the request object when it is done.
    finish.forget();
    failed.forget();
}

fn listen(dom: &WebDom, id: &str, event: &str, mut f: impl FnMut(&Event) + 'static) {
    let Some(el) = dom.by_id(id) else { return };
    let cb = Closure::<dyn FnMut(Event)>::new(move |e: Event| f(&e));
    let _ = el.add_event_listener_with_callback(event, cb.as_ref().unchecked_ref());
    cb.forget();
}

/// Only a click the browser made from a real user action counts; a script's `click()` or
/// `dispatchEvent` has `isTrusted` false.
fn wire_gate(page: &Rc<GatePage>) {
    let dom = &page.dom;
    let p = page.clone();
    listen(dom, GATE_ID, "click", move |e| {
        let on_button = e
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .is_some_and(|el| el.id() == BUTTON_ID);
        if on_button {
            dispatch(
                &p,
                Input::GateClick {
                    trusted: e.is_trusted(),
                },
            );
        }
    });
    let p = page.clone();
    listen(dom, APPROVE_ID, "click", move |e| {
        dispatch(
            &p,
            Input::ApproveClick {
                trusted: e.is_trusted(),
            },
        );
    });
    let p = page.clone();
    listen(dom, CANCEL_ID, "click", move |_| {
        dispatch(&p, Input::Dismissed)
    });
    // Esc, and every other way the browser closes the dialog.
    let p = page.clone();
    listen(dom, DIALOG_ID, "close", move |_| {
        dispatch(&p, Input::Dismissed)
    });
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

    let gate_page = Rc::new(GatePage {
        dom: dom.clone(),
        gate: RefCell::new(Gate::default()),
        token: token.clone(),
    });
    wire_gate(&gate_page);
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
                        dispatch(&gate_page, Input::State(snap.gate));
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
