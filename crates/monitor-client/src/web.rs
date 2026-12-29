//! Browser glue: the real DOM and the real WebSocket behind the pure logic.

use crate::editor::{self, EditorUi, Form};
use crate::gate::{
    approve_body, parse_approve_reply, parse_dialog_reply, Gate, Input, Modal, Request, APPROVE_ID,
    BUTTON_ID, CANCEL_ID, DIALOG_ID, GATE_ID,
};
use crate::gpu::{self, device::WgpuRenderer, Stage, Unavailable};
use crate::net::{protocols, Link};
use crate::{render, Dom};
use monitor_core::connection::{Effect, MAX_JITTER_PERMILLE};
use monitor_core::editor::is_doc;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use web_sys::{
    Document, Element, Event, HtmlButtonElement, HtmlDialogElement, HtmlElement,
    HtmlTextAreaElement, MessageEvent, WebSocket, XmlHttpRequest,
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

    fn set_attr(&self, node: &Element, name: &'static str, value: &str) {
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

    fn refocus_if_focused(&self, from: &Element, to: &Element) {
        if self.doc.active_element().is_some_and(|a| a == *from) {
            self.focus(to);
        }
    }
}

impl Form for WebDom {
    fn set_value(&self, node: &Element, value: &str) {
        if let Some(t) = node.dyn_ref::<HtmlTextAreaElement>() {
            t.set_value(value);
        }
    }

    fn refocus_if_inside(&self, from: &Element, to: &Element) {
        let inside = self
            .doc
            .active_element()
            .is_some_and(|a| from.contains(Some(&a)));
        if inside {
            // A banner is not focusable by default; -1 lets script, not Tab, land on it.
            let _ = to.set_attribute("tabindex", "-1");
            if let Some(h) = to.dyn_ref::<HtmlElement>() {
                let _ = h.focus();
            }
        }
    }

    fn set_hidden(&self, node: &Element, hidden: bool) {
        if let Some(h) = node.dyn_ref::<HtmlElement>() {
            h.set_hidden(hidden);
        }
    }

    fn set_enabled(&self, node: &Element, enabled: bool) {
        if let Some(b) = node.dyn_ref::<HtmlButtonElement>() {
            b.set_disabled(!enabled);
        } else if let Some(t) = node.dyn_ref::<HtmlTextAreaElement>() {
            t.set_disabled(!enabled);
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
    let (request, generation) = match page.gate.try_borrow_mut() {
        Ok(mut g) => (g.handle(&*page.dom, input), g.generation()),
        Err(_) => return,
    };
    match request {
        Some(Request::Dialog) => post(
            page,
            "/api/gate/dialog",
            "{}".to_string(),
            generation,
            |g, s, b| Input::Loaded(g, parse_dialog_reply(s, b)),
        ),
        Some(Request::Approve { nonce, hash }) => {
            post(
                page,
                "/api/gate/approve",
                approve_body(&nonce, &hash),
                generation,
                |g, s, b| Input::Approved(g, parse_approve_reply(s, b)),
            );
        }
        None => {}
    }
}

/// A same-origin JSON POST with the page token. A network failure is reported as status 0, which
/// the reply parsers treat as a refusal.
fn post(
    page: &Rc<GatePage>,
    path: &str,
    body: String,
    generation: u64,
    done: fn(u64, u16, &str) -> Input,
) {
    let page = page.clone();
    let token = page.token.clone();
    call(&token, "POST", path, Some(body), move |s, b| {
        dispatch(&page, done(generation, s, b))
    });
}

/// One same-origin request with the page token; `done` gets the status (0 on a network
/// failure) and the body text exactly once.
fn call(
    token: &str,
    method: &str,
    path: &str,
    body: Option<String>,
    done: impl Fn(u16, &str) + 'static,
) {
    let done = Rc::new(done);
    let Ok(xhr) = XmlHttpRequest::new() else {
        done(0, "");
        return;
    };
    let mut sent = xhr
        .open_with_async(method, path, true)
        .and_then(|()| xhr.set_request_header("x-monitor-token", token));
    if body.is_some() {
        sent = sent.and_then(|()| xhr.set_request_header("content-type", "application/json"));
    }
    if sent
        .and_then(|()| xhr.send_with_opt_str(body.as_deref()))
        .is_err()
    {
        done(0, "");
        return;
    }
    let finish = {
        let (done, xhr) = (done.clone(), xhr.clone());
        Closure::<dyn FnMut()>::new(move || {
            let status = xhr.status().unwrap_or(0);
            let text = xhr.response_text().ok().flatten().unwrap_or_default();
            done(status, &text);
        })
    };
    xhr.set_onload(Some(finish.as_ref().unchecked_ref()));
    let failed = Closure::<dyn FnMut()>::new(move || done(0, ""));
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

/// The code tab that has focus, if one does.
fn focused_tab(doc: &Document) -> Option<Element> {
    doc.active_element()?.closest("[role=tab]").ok().flatten()
}

/// The file a code tab stands for. The path is read as a value and never put in a selector.
fn tab_path(tab: &Element) -> Option<String> {
    tab.get_attribute("data-path")
}

/// The tabs of the code panel's tablist, if there is one.
fn tab_els(doc: &Document) -> Option<web_sys::HtmlCollection> {
    let list = doc.query_selector("#code [role=tablist]").ok().flatten()?;
    Some(list.children())
}

/// The position of the code tab that has focus, if one does.
fn focused_tab_index(doc: &Document) -> Option<u32> {
    let tab = focused_tab(doc)?;
    let tabs = tab_els(doc)?;
    (0..tabs.length()).find(|i| tabs.item(*i).is_some_and(|t| t == tab))
}

/// Focus the code tab for `path`, if it is still there. A redraw can drop an old file, which
/// shifts every index, so the tab is found by file and not by position.
fn focus_tab_path(doc: &Document, path: &str) {
    let Some(tabs) = tab_els(doc) else {
        return;
    };
    let found = (0..tabs.length())
        .filter_map(|i| tabs.item(i))
        .find(|t| tab_path(t).as_deref() == Some(path));
    if let Some(t) = found.and_then(|t| t.dyn_into::<HtmlElement>().ok()) {
        let _ = t.focus();
    }
}

/// Focus the tab at `index` of the code panel's tablist, if there is one.
fn focus_tab(doc: &Document, index: u32) {
    let tab = tab_els(doc)
        .and_then(|tabs| tabs.item(index))
        .and_then(|t| t.dyn_into::<HtmlElement>().ok());
    if let Some(t) = tab {
        let _ = t.focus();
    }
}

/// Redraw the panels. A redraw replaces the tabs, so the keyboard goes back to the tab of the
/// same file (`keep`, or the one that had focus).
fn redraw(
    dom: &Rc<WebDom>,
    snap: &monitor_core::Snapshot,
    code: &crate::code::CodePanel,
    keep: Option<String>,
) {
    let had = keep.or_else(|| focused_tab(&dom.doc).and_then(|t| tab_path(&t)));
    render(&**dom, snap, code);
    if let Some(p) = had {
        if focused_tab(&dom.doc).is_none() {
            focus_tab_path(&dom.doc, &p);
        }
    }
}

/// Arrow, Home and End move focus along the code tabs; Enter, Space or a click on a tab shows
/// its file (manual activation, so arrowing never changes the view). These keys only choose
/// which file to read: they never reach the approval gate, which answers only its own trusted
/// button click.
fn wire_tabs(dom: &Rc<WebDom>, link: &Rc<RefCell<Link>>, code: &Rc<crate::code::CodePanel>) {
    let (d, link, panel) = (dom.clone(), link.clone(), code.clone());
    let choose = move |path: String| {
        panel.select(&path);
        if let Some(snap) = link.borrow().session.snapshot() {
            redraw(&d, snap, &panel, Some(path));
        }
    };
    let pick = choose.clone();
    let d = dom.clone();
    listen(dom, crate::code::PANEL_ID, "keydown", move |e| {
        let Some(key) = e.dyn_ref::<web_sys::KeyboardEvent>().map(|k| k.key()) else {
            return;
        };
        let Some(current) = focused_tab_index(&d.doc) else {
            return;
        };
        if key == "Enter" || key == " " {
            if let Some(path) = focused_tab(&d.doc).and_then(|t| tab_path(&t)) {
                e.prevent_default();
                pick(path);
            }
            return;
        }
        let len = tab_els(&d.doc).map_or(0, |tabs| tabs.length());
        if let Some(next) = crate::code::next_tab(len as usize, current as usize, &key) {
            e.prevent_default();
            focus_tab(&d.doc, next as u32);
        }
    });
    listen(dom, crate::code::PANEL_ID, "click", move |e| {
        let tab = e
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            .and_then(|el| el.closest("[role=tab]").ok().flatten());
        if let Some(path) = tab.and_then(|t| tab_path(&t)) {
            choose(path);
        }
    });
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

/// The page's editor: its state machine, and what it needs to talk to the server.
struct EditorPage {
    dom: Rc<WebDom>,
    ui: RefCell<EditorUi>,
    token: String,
}

fn edispatch(page: &Rc<EditorPage>, event: editor::Event) {
    let (request, generation) = match page.ui.try_borrow_mut() {
        Ok(mut ui) => (ui.handle(&*page.dom, event), ui.read_generation()),
        Err(_) => return,
    };
    let p = page.clone();
    match request {
        Some(editor::Request::List) => call(&page.token, "GET", "/api/docs", None, move |s, b| {
            edispatch(&p, editor::Event::Listed(editor::parse_list_reply(s, b)))
        }),
        Some(editor::Request::Read(name)) if is_doc(&name) => {
            let path = format!("/api/docs/{name}");
            call(&page.token, "GET", &path, None, move |s, b| {
                edispatch(
                    &p,
                    editor::Event::LoadedAt(generation, editor::parse_read_reply(s, b)),
                )
            });
        }
        Some(editor::Request::Put {
            name,
            content,
            base_hash,
        }) if is_doc(&name) => {
            let path = format!("/api/docs/{name}");
            let body = editor::put_body(&content, &base_hash);
            call(&page.token, "PUT", &path, Some(body), move |s, b| {
                edispatch(&p, editor::Event::Saved(editor::parse_put_reply(s, b)))
            });
        }
        _ => {}
    }
}

fn wire_editor(page: &Rc<EditorPage>) {
    let dom = &page.dom;
    let p = page.clone();
    listen(dom, editor::DOCS_ID, "click", move |e| {
        let name = e
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
            // The click may land on padding or a child of the button.
            .and_then(|el| {
                el.closest(&format!("[{}]", editor::DOC_ATTR))
                    .ok()
                    .flatten()
            })
            .and_then(|el| el.get_attribute(editor::DOC_ATTR));
        if let Some(name) = name {
            edispatch(&p, editor::Event::Open(name));
        }
    });
    let p = page.clone();
    listen(dom, editor::TEXT_ID, "input", move |e| {
        let text = e
            .target()
            .and_then(|t| t.dyn_into::<HtmlTextAreaElement>().ok())
            .map(|t| t.value());
        if let Some(text) = text {
            edispatch(&p, editor::Event::Edit(text));
        }
    });
    for (id, event) in [
        (editor::REVIEW_ID, editor::Event::Review),
        (editor::SAVE_ID, editor::Event::Save),
        (editor::RELOAD_ID, editor::Event::Reload),
    ] {
        let p = page.clone();
        listen(dom, id, "click", move |e| {
            // Only a click from a real user action saves; a script's `click()` does not.
            if event != editor::Event::Save || e.is_trusted() {
                edispatch(&p, event.clone());
            }
        });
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
    let stage = Rc::new(RefCell::new(Stage::<WgpuRenderer>::default()));
    start_scene(&dom, &stage);
    if connect(&dom, &stage).is_err() {
        status(&dom, "Could not open the connection.");
    }
}

/// Makes the canvas only when the browser has WebGPU; otherwise the page shows the banner and no
/// canvas exists. Runs in the background: the roster and the rest work either way.
fn start_scene(dom: &Rc<WebDom>, stage: &Rc<RefCell<Stage<WgpuRenderer>>>) {
    let Some(host) = dom.by_id("stage") else {
        return;
    };
    if !gpu::device::navigator_gpu_present() {
        gpu::show_unavailable(&**dom, &host, Unavailable::NoWebGpu);
        return;
    }
    let canvas = dom
        .create("canvas")
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .ok();
    let Some(canvas) = canvas else {
        gpu::show_unavailable(&**dom, &host, Unavailable::NoDevice);
        return;
    };
    canvas.set_width(gpu::CANVAS_W);
    canvas.set_height(gpu::CANVAS_H);
    let (dom, stage) = (dom.clone(), stage.clone());
    wasm_bindgen_futures::spawn_local(async move {
        match WgpuRenderer::init(canvas.clone()).await {
            Ok(renderer) => {
                dom.set_attr(&canvas, "aria-hidden", "true");
                dom.append(&host, canvas.into());
                stage.borrow_mut().attach(renderer);
                gpu::device::kick(&stage);
            }
            Err(why) => gpu::show_unavailable(&*dom, &host, why),
        }
    });
}

/// Everything the socket callbacks share. One socket is live at a time; a lost one is replaced
/// after a back-off by a new one that offers the same protocols, so the token still travels
/// only in `Sec-WebSocket-Protocol` and never in a URL.
struct Net {
    dom: Rc<WebDom>,
    stage: Rc<RefCell<Stage<WgpuRenderer>>>,
    url: String,
    offered: js_sys::Array,
    link: Rc<RefCell<Link>>,
    code_panel: Rc<crate::code::CodePanel>,
    announcer: RefCell<monitor_core::announce::Announcer>,
    gate_page: Rc<GatePage>,
    editor_page: Rc<EditorPage>,
    /// The editor looks again only when the gate state changes, so a reconnect that finds the
    /// same state never replaces text the owner typed.
    last_gate: std::cell::Cell<Option<monitor_core::gate::GateState>>,
    sock: RefCell<Option<Sock>>,
}

/// A socket with the callbacks that belong to it, dropped together when it is replaced.
struct Sock {
    ws: WebSocket,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_close: Closure<dyn FnMut()>,
}

impl Sock {
    fn detach(&self) {
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
    }
}

fn connect(dom: &Rc<WebDom>, stage: &Rc<RefCell<Stage<WgpuRenderer>>>) -> Result<(), JsValue> {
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
    let gate_page = Rc::new(GatePage {
        dom: dom.clone(),
        gate: RefCell::new(Gate::default()),
        token: token.clone(),
    });
    wire_gate(&gate_page);
    let editor_page = Rc::new(EditorPage {
        dom: dom.clone(),
        ui: RefCell::new(EditorUi::default()),
        token: token.clone(),
    });
    wire_editor(&editor_page);
    let link = Rc::new(RefCell::new(Link::default()));
    let code_panel = Rc::new(crate::code::CodePanel::default());
    wire_tabs(dom, &link, &code_panel);
    let net = Rc::new(Net {
        dom: dom.clone(),
        stage: stage.clone(),
        url,
        offered,
        link,
        code_panel,
        announcer: RefCell::default(),
        gate_page,
        editor_page,
        last_gate: std::cell::Cell::new(None),
        sock: RefCell::new(None),
    });
    show_link(&net);
    open_socket(&net);
    Ok(())
}

/// Header text, banner, the root's `data-connection` for the stylesheet, and whether the gate
/// and Save may be used. Writes come back only with the first snapshot of a connection.
fn show_link(net: &Net) {
    let view = net.link.borrow().view();
    status(&net.dom, &view.label);
    // Before the first snapshot nothing is known, so the page does not claim there is no plan.
    let no_plan = net
        .link
        .borrow()
        .session
        .snapshot()
        .is_some_and(crate::lane::no_plan);
    if let Some(el) = net.dom.by_id("banner") {
        let text = crate::lane::banner(view.banner.as_deref(), no_plan);
        net.dom.set_text(&el, text.as_deref().unwrap_or_default());
    }
    if let Some(root) = net.dom.doc.document_element() {
        let _ = root.set_attribute("data-connection", view.state);
    }
    dispatch(&net.gate_page, Input::Writes(view.writes));
    if let Ok(mut ui) = net.editor_page.ui.try_borrow_mut() {
        ui.set_writes_off(&*net.dom, !view.writes);
        ui.set_plan_present(&*net.dom, !no_plan);
    }
}

fn open_socket(net: &Rc<Net>) {
    let Ok(ws) = WebSocket::new_with_str_sequence(&net.url, &net.offered) else {
        lost(net);
        return;
    };
    let on_message = {
        let net = net.clone();
        Closure::<dyn FnMut(MessageEvent)>::new(move |ev: MessageEvent| {
            if let Some(text) = ev.data().as_string() {
                on_frame(&net, &text);
            }
        })
    };
    ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    let on_close = {
        let net = net.clone();
        Closure::<dyn FnMut()>::new(move || lost(&net))
    };
    ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
    // The old socket's callbacks are not running: this is called from the retry timer or
    // from the first start, never from inside them.
    let old = net.sock.replace(Some(Sock {
        ws,
        _on_message: on_message,
        _on_close: on_close,
    }));
    if let Some(old) = old {
        old.detach();
    }
}

/// The socket closed or never opened: disable writes, say so, and retry after the back-off.
fn lost(net: &Rc<Net>) {
    let jitter = (js_sys::Math::random() * f64::from(MAX_JITTER_PERMILLE)) as u32;
    let effect = net.link.borrow_mut().on_close(jitter);
    show_link(net);
    let Effect::RetryIn { delay_ms } = effect else {
        return;
    };
    let again = {
        let net = net.clone();
        Closure::once_into_js(move || open_socket(&net))
    };
    if let Some(w) = web_sys::window() {
        let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(
            again.unchecked_ref(),
            i32::try_from(delay_ms).unwrap_or(i32::MAX),
        );
    }
}

fn on_frame(net: &Rc<Net>, text: &str) {
    let result = net
        .link
        .borrow_mut()
        .on_message(text, js_sys::Date::now() as u64);
    show_link(net);
    match result {
        Ok(true) => {
            let link = net.link.borrow();
            let Some(snap) = link.session.snapshot() else {
                return;
            };
            redraw(&net.dom, snap, &net.code_panel, None);
            if let Some(region) = net.dom.by_id(crate::roster::LIVE_ID) {
                let rows = crate::roster::rows(snap);
                let now_ms = js_sys::Date::now() as u64;
                crate::roster::announce(
                    &*net.dom,
                    &region,
                    &mut net.announcer.borrow_mut(),
                    &rows,
                    now_ms,
                );
            }
            gpu::device::update(&net.stage, gpu::crab_specs(snap));
            dispatch(&net.gate_page, Input::State(snap.gate));
            let now = snap.gate;
            if net.last_gate.replace(Some(now)) != Some(now)
                && now != monitor_core::gate::GateState::Hidden
            {
                edispatch(&net.editor_page, editor::Event::Pushed);
            }
        }
        Ok(false) => {}
        Err(_) if net.link.borrow().connection().writes_enabled() => {
            status(&net.dom, "Ignored a frame the client could not read.");
        }
        Err(_) => {}
    }
}
