//! Small web_sys helpers: viewport tracking (§7) and scroll nudges.

use std::sync::atomic::{AtomicBool, Ordering};
use wasm_bindgen::{closure::Closure, JsCast};

static PAGE_HIDING: AtomicBool = AtomicBool::new(false);

/// True once the page is being torn down (reload / navigation / tab close).
/// A stream that dies because of that is settled as Paused, not Interrupted.
pub fn page_hiding() -> bool {
    PAGE_HIDING.load(Ordering::Relaxed)
}

/// `flush` runs whenever the page goes away or to the background: the last
/// moment a save is sure to run on a phone.
pub fn setup_pagehide_tracking(flush: impl Fn() + Clone + 'static) {
    let now = flush.clone();
    let on_hide = Closure::wrap(Box::new(move || {
        PAGE_HIDING.store(true, Ordering::Relaxed);
        now();
    }) as Box<dyn FnMut()>);
    let on_visibility = Closure::wrap(Box::new(move || {
        if document().hidden() {
            flush();
        }
    }) as Box<dyn FnMut()>);
    let _ = document().add_event_listener_with_callback("visibilitychange", on_visibility.as_ref().unchecked_ref());
    on_visibility.forget();
    let on_show = Closure::wrap(Box::new(move || PAGE_HIDING.store(false, Ordering::Relaxed)) as Box<dyn FnMut()>);
    let w = window();
    let _ = w.add_event_listener_with_callback("pagehide", on_hide.as_ref().unchecked_ref());
    let _ = w.add_event_listener_with_callback("beforeunload", on_hide.as_ref().unchecked_ref());
    let _ = w.add_event_listener_with_callback("pageshow", on_show.as_ref().unchecked_ref());
    on_hide.forget();
    on_show.forget();
}

pub fn window() -> web_sys::Window {
    web_sys::window().expect("no window")
}

pub fn document() -> web_sys::Document {
    window().document().expect("no document")
}

/// Keep `--vvh` / `--vvtop` in sync with the visual viewport so the composer
/// stays above the keyboard on iPhone Safari. Listens to both `resize` and
/// `scroll` on `visualViewport`, per DESIGN.md §7.
pub fn setup_viewport_tracking() {
    let window = window();
    let Some(viewport) = window.visual_viewport() else {
        return;
    };
    let Some(root) = document()
        .document_element()
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };

    let update_viewport = {
        let viewport = viewport.clone();
        let root = root.clone();
        move || {
            let height = viewport.height();
            let top = viewport.offset_top();
            let style = root.style();
            let _ = style.set_property("--vvh", &format!("{height}px"));
            let _ = style.set_property("--vvtop", &format!("{top}px"));
        }
    };
    update_viewport();

    let on_change =
        Closure::wrap(Box::new(update_viewport) as Box<dyn FnMut()>);
    let target: &web_sys::EventTarget = viewport.dyn_ref().expect("viewport as EventTarget");
    let _ = target.add_event_listener_with_callback("resize", on_change.as_ref().unchecked_ref());
    let _ = target.add_event_listener_with_callback("scroll", on_change.as_ref().unchecked_ref());
    // Leaked on purpose: lives for the app's lifetime.
    on_change.forget();
}

/// Scroll the thread to its bottom (latest message).
pub fn scroll_thread_to_bottom() {
    if let Some(el) = document().get_element_by_id("thread") {
        el.set_scroll_top(el.scroll_height());
    }
}

/// Distance from the thread's bottom edge, in px.
pub fn thread_distance_from_bottom() -> i32 {
    document()
        .get_element_by_id("thread")
        .map(|el| el.scroll_height() - el.scroll_top() - el.client_height())
        .unwrap_or(0)
}

/// How far the top of the view is from the thread's end.
pub fn thread_from_bottom() -> i32 {
    document().get_element_by_id("thread").map(|el| el.scroll_height() - el.scroll_top()).unwrap_or(0)
}

/// After content was added above, put the view back where it was.
pub fn keep_thread_at(from_bottom: i32) {
    crate::kit::next_frame(move || {
        if let Some(el) = document().get_element_by_id("thread") {
            el.set_scroll_top(el.scroll_height() - from_bottom);
        }
    });
}

/// Bring one message into view and mark it for a moment.
pub fn show_message(seq: u64) {
    wasm_bindgen_futures::spawn_local(async move {
        crate::kit::sleep(60).await;
        let Some(el) = document().query_selector(&format!("#thread [data-seq='{seq}']")).ok().flatten() else { return };
        el.scroll_into_view();
        let _ = el.class_list().add_1("is-found");
        crate::kit::sleep(1800).await;
        let _ = el.class_list().remove_1("is-found");
    });
}

/// Scroll on the next tick, after DOM updates land — only while the reader
/// is pinned to the bottom, so streaming never yanks someone reading back.
pub fn schedule_scroll_to_bottom(ctx: &crate::state::AppCtx) {
    use leptos::prelude::GetUntracked;
    if !ctx.pinned.get_untracked() {
        return;
    }
    // One scroll per tick is enough however many things asked for it.
    thread_local!(static WAITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if WAITING.replace(true) {
        return;
    }
    let pinned = ctx.pinned;
    let callback = Closure::once_into_js(move || {
        WAITING.set(false);
        if pinned.get_untracked() {
            scroll_thread_to_bottom();
        }
    });
    let _ = window().set_timeout_with_callback(callback.unchecked_ref());
}

/// Run on any key press anywhere in the app.
pub fn on_keydown(run: impl Fn(web_sys::KeyboardEvent) + 'static) {
    let cb = Closure::wrap(Box::new(run) as Box<dyn Fn(web_sys::KeyboardEvent)>);
    let _ = window().add_event_listener_with_callback("keydown", cb.as_ref().unchecked_ref());
    cb.forget();
}

/// Put the cursor in the message box.
pub fn focus_composer() {
    if let Some(el) = document().query_selector(".composer-input").ok().flatten() {
        let _ = el.unchecked_into::<web_sys::HtmlElement>().focus();
    }
}

/// Keep the highlighted row of a list in view.
pub fn show_active(selector: &'static str) {
    crate::kit::next_frame(move || {
        if let Some(el) = document().query_selector(selector).ok().flatten() {
            el.scroll_into_view_with_bool(false);
        }
    });
}

/// Bring a section of an open sheet to the top, once it is in the page.
pub fn scroll_to_id(id: &str) {
    let id = id.to_string();
    crate::kit::next_frame(move || {
        if let Some(el) = document().get_element_by_id(&id) {
            el.scroll_into_view();
        }
    });
}

/// Let the same file be picked again.
pub fn clear_input(event: &web_sys::Event) {
    if let Some(input) = event.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        input.set_value("");
    }
}

/// True while the user is typing in a field.
pub fn in_text_field() -> bool {
    document().active_element().is_some_and(|e| matches!(e.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"))
}

/// Set an attribute on `<html>` and the browser's own bar color.
pub fn set_theme(name: &str, text_percent: u16, bar: &str) {
    if let Some(root) = document().document_element() {
        let _ = root.set_attribute("data-theme", name);
        let _ = root.unchecked_ref::<web_sys::HtmlElement>().style().set_property("--text-scale", &format!("{}", f64::from(text_percent) / 100.0));
    }
    if let Some(meta) = document().query_selector("meta[name=theme-color]").ok().flatten() {
        let _ = meta.set_attribute("content", bar);
    }
}

/// Copy text to the clipboard, then toast. Uses the async Clipboard API
/// when allowed, else the textarea + execCommand fallback (older iOS, file://).
pub fn copy_text(ctx: crate::state::AppCtx, text: String) {
    wasm_bindgen_futures::spawn_local(async move {
        let api_ok = wasm_bindgen_futures::JsFuture::from(window().navigator().clipboard().write_text(&text)).await.is_ok();
        let ok = api_ok || copy_fallback(&text);
        crate::state::show_toast(&ctx, if ok { "Copied" } else { "Copy failed — select the text manually" });
    });
}

fn copy_fallback(text: &str) -> bool {
    use wasm_bindgen::JsValue;
    let doc = document();
    let Ok(el) = doc.create_element("textarea") else { return false };
    let _ = js_sys::Reflect::set(&el, &JsValue::from_str("value"), &JsValue::from_str(text));
    let _ = el.set_attribute("readonly", "");
    let _ = el.set_attribute("style", "position:fixed;top:0;left:0;opacity:0;font-size:16px");
    let Some(body) = doc.body() else { return false };
    let _ = body.append_child(&el);
    let call = |target: &JsValue, name: &str, args: &js_sys::Array| -> Option<JsValue> {
        let f: js_sys::Function = js_sys::Reflect::get(target, &JsValue::from_str(name)).ok()?.dyn_into().ok()?;
        f.apply(target, args).ok()
    };
    call(&el, "select", &js_sys::Array::new());
    let ok = call(&doc, "execCommand", &js_sys::Array::of1(&JsValue::from_str("copy"))).and_then(|v| v.as_bool()).unwrap_or(false);
    el.remove();
    ok
}
