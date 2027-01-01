//! Bindings to `scripts/kit.js`, the few browser helpers written as plain
//! script (sandbox, picture shrinking, screen lock, focus handling).

use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = harnessKit, js_name = runJs)]
    fn run_js_raw(code: &str, files: &str, ms: u32) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = harnessKit, js_name = checkPage)]
    fn check_page_raw(html: &str, script: &str, ms: u32) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = harnessKit, js_name = shrinkImage)]
    fn shrink_image_raw(file: &web_sys::File, side: u32, quality: f64) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = harnessKit, js_name = filesOf)]
    fn files_of_raw(event: &JsValue) -> js_sys::Array;
    #[wasm_bindgen(js_namespace = harnessKit)]
    fn save(name: &str, data: &JsValue, mime: &str);
    #[wasm_bindgen(js_namespace = harnessKit)]
    fn media(query: &str, on_change: &js_sys::Function) -> bool;
    /// Whether a media query matches right now.
    #[wasm_bindgen(js_namespace = harnessKit, js_name = matches)]
    pub fn matches_media(query: &str) -> bool;
    #[wasm_bindgen(js_namespace = harnessKit)]
    fn listen(on_saved: &js_sys::Function);
    /// Tell other windows of this app which chats were just saved.
    #[wasm_bindgen(js_namespace = harnessKit, js_name = tell)]
    pub fn tell_windows(ids: &str);
    #[wasm_bindgen(js_namespace = harnessKit)]
    fn frame(run: &js_sys::Function);
    #[wasm_bindgen(js_namespace = harnessKit, js_name = keepAwake)]
    pub fn keep_awake(on: bool);
    #[wasm_bindgen(js_namespace = harnessKit, js_name = askNotify)]
    fn ask_notify_raw() -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = harnessKit)]
    pub fn notify(text: &str, popup: bool);
    #[wasm_bindgen(js_namespace = harnessKit)]
    pub fn dialogs(count: u32);
    #[wasm_bindgen(thread_local_v2, js_namespace = harnessKit, js_name = isMac)]
    static IS_MAC: bool;
}

pub fn is_mac() -> bool {
    IS_MAC.with(|m| *m)
}

/// "⌘" or "Ctrl", for showing shortcuts.
pub fn mod_key() -> &'static str {
    if is_mac() { "⌘" } else { "Ctrl " }
}

/// What came back from the sandbox.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct Report {
    pub ok: bool,
    pub value: String,
    pub logs: Vec<String>,
    pub errors: Vec<String>,
    pub title: String,
    pub text: String,
}

async fn report(p: js_sys::Promise) -> Report {
    JsFuture::from(p).await.ok().and_then(|v| v.as_string()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| Report {
        errors: vec!["the sandbox could not start in this browser".into()],
        ..Default::default()
    })
}

pub async fn run_js(code: &str, files: &str) -> Report {
    report(run_js_raw(code, files, 5000)).await
}

pub async fn check_page(html: &str, script: &str) -> Report {
    report(check_page_raw(html, script, 900)).await
}

/// A picture as a JPEG `data:` URL, at most `side` pixels on its long edge.
pub async fn shrink_image(file: &web_sys::File, side: u32, quality: f64) -> Result<String, String> {
    match JsFuture::from(shrink_image_raw(file, side, quality)).await {
        Ok(v) => v.as_string().ok_or_else(|| "the picture could not be read".to_string()),
        Err(e) => Err(e.as_string().unwrap_or_else(|| "the picture could not be read".into())),
    }
}

pub fn files_of(event: &JsValue) -> Vec<web_sys::File> {
    files_of_raw(event).iter().map(|f| f.unchecked_into()).collect()
}

pub fn save_text(name: &str, text: &str, mime: &str) {
    save(name, &JsValue::from_str(text), mime);
}

pub fn save_bytes(name: &str, bytes: &[u8], mime: &str) {
    save(name, &js_sys::Uint8Array::from(bytes), mime);
}

/// Watch a media query for the app's lifetime; returns whether it matches now.
pub fn watch_media(query: &str, on_change: impl Fn(bool) + 'static) -> bool {
    let cb = Closure::wrap(Box::new(on_change) as Box<dyn Fn(bool)>);
    let now = media(query, cb.as_ref().unchecked_ref());
    cb.forget();
    now
}

/// Hear which chats another window of this app saved.
pub fn on_other_window(f: impl Fn(String) + 'static) {
    let cb = Closure::wrap(Box::new(f) as Box<dyn Fn(String)>);
    listen(cb.as_ref().unchecked_ref());
    cb.forget();
}

/// Run before the next paint (or soon, when the page is in the background).
pub fn next_frame(run: impl FnOnce() + 'static) {
    frame(Closure::once_into_js(run).unchecked_ref());
}

pub async fn ask_notify() -> bool {
    JsFuture::from(ask_notify_raw()).await.ok().and_then(|v| v.as_string()).as_deref() == Some("granted")
}

pub async fn sleep(ms: i32) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        let _ = crate::js::window().set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
    });
    let _ = JsFuture::from(p).await;
}
