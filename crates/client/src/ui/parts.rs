//! Pieces several screens share.

use leptos::prelude::*;

/// A dialog: bottom sheet on a phone, centered card on a wide screen.
/// Unmounts fully on close (DESIGN.md §7).
#[component]
pub fn Sheet(
    /// Name of the dialog and its heading.
    #[prop(into)]
    title: String,
    #[prop(default = "")] class: &'static str,
    /// Buttons beside Close.
    #[prop(optional, into)]
    actions: ViewFn,
    on_close: Callback<()>,
    children: Children,
) -> impl IntoView {
    let heading = title.clone();
    let close_label = format!("Close {}", title.to_lowercase());
    view! {
        <div class="overlay" role="dialog" aria-modal="true" aria-label=title>
            <button class="overlay-backdrop" tabindex="-1" aria-label=close_label on:click=move |_| on_close.run(())></button>
            <section class=format!("sheet {class}")>
                <div class="sheet-grab" aria-hidden="true"></div>
                <header class="sheet-head">
                    <h2>{heading}</h2>
                    <div class="sheet-head-actions">
                        {actions.run()}
                        <button class="icon-btn" aria-label="Close" on:click=move |_| on_close.run(())>
                            <span class="icon-close" aria-hidden="true"></span>
                        </button>
                    </div>
                </header>
                {children()}
            </section>
        </div>
    }
}

/// A labelled on/off setting.
#[component]
pub fn Switch(
    label: &'static str,
    #[prop(default = "")] hint: &'static str,
    #[prop(into)] on: Signal<bool>,
    set: Callback<bool>,
) -> impl IntoView {
    view! {
        <div class="field">
            <div class="field-row">
                <span class="field-label">{label}</span>
                <button class="switch" class:is-on=move || on.get() role="switch" aria-checked=move || on.get().to_string()
                    aria-label=label on:click=move |_| set.run(!on.get_untracked())>
                    <span class="switch-knob" aria-hidden="true"></span>
                </button>
            </div>
            {(!hint.is_empty()).then(|| view! { <span class="field-hint">{hint}</span> })}
        </div>
    }
}

/// One choice out of a few, as a row of buttons.
#[component]
pub fn Choice<T: Copy + PartialEq + Send + Sync + 'static>(
    label: &'static str,
    #[prop(default = "")] hint: &'static str,
    options: Vec<(T, String)>,
    #[prop(into)] value: Signal<T>,
    set: Callback<T>,
) -> impl IntoView {
    let buttons: Vec<AnyView> = options
        .into_iter()
        .map(|(v, text)| {
            view! {
                <button class="seg-btn" class:is-active=move || value.get() == v aria-pressed=move || (value.get() == v).to_string()
                    on:click=move |_| set.run(v)>{text}</button>
            }
            .into_any()
        })
        .collect();
    view! {
        <div class="field" role="group" aria-label=label>
            <span class="field-label">{label}</span>
            <div class="seg">{buttons}</div>
            {(!hint.is_empty()).then(|| view! { <span class="field-hint">{hint}</span> })}
        </div>
    }
}

pub fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

pub fn short_tokens(n: usize) -> String {
    match n {
        0..=999 => n.to_string(),
        1000..=99_999 => format!("{:.1}k", n as f64 / 1000.0),
        100_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// "$0.0042", or nothing when the price is not known.
pub fn money(usd: f64) -> Option<String> {
    match usd {
        x if x <= 0.0 => None,
        x if x < 0.0001 => Some("<$0.0001".into()),
        x if x < 0.1 => Some(format!("${x:.4}")),
        x => Some(format!("${x:.2}")),
    }
}

pub fn short_model(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).to_string()
}

pub fn is_html(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with(".html") || p.ends_with(".htm")
}

/// Extension of a path, as the language name for highlighting.
pub fn lang_of(path: &str) -> String {
    path.rsplit_once('.').map(|(_, e)| e).unwrap_or("text").to_string()
}

/// Time of day, or the date when it was not today.
pub fn when(ms: f64) -> String {
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let now = js_sys::Date::new_0();
    if d.to_date_string() == now.to_date_string() {
        format!("{}:{:02}", d.get_hours(), d.get_minutes())
    } else {
        String::from(d.to_locale_date_string("default", &js_sys::Object::new()))
    }
}
