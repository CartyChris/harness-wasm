//! What each command of the `/` menu and the palette does.

use crate::agent;
use crate::js;
use crate::kit;
use crate::state::{keep_draft, open_chat, show_toast, with_current, AppCtx, FilesTab};
use crate::storage::{self, Theme};
use harness_core::commands::Command;
use harness_core::{export, Session};
use leptos::prelude::*;

/// New empty session, made current. Reuses an existing empty one at the top
/// instead of stacking blank chats.
pub fn new_session(ctx: &AppCtx) {
    let reuse = ctx.sessions.with_untracked(|s| s.iter().find(|s| s.events.is_empty()).map(|s| s.id.clone()));
    let id = match reuse {
        Some(id) => id,
        None => {
            let session = Session::new(storage::uid("s"), storage::NEW_CHAT_TITLE.to_string(), storage::now_ms());
            let id = session.id.clone();
            ctx.sessions.update(|sessions| sessions.insert(0, session));
            id
        }
    };
    open_chat(ctx, &id);
    ctx.pinned.set(true);
    storage::save_sessions(ctx);
    ctx.drawer_open.set(false);
}

/// True when the page is showing the dark look right now.
pub fn is_dark(theme: Theme) -> bool {
    match theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => !kit::matches_media("(prefers-color-scheme: light)"),
    }
}

pub fn set_plan(ctx: &AppCtx, on: bool) {
    ctx.plan_mode.set(on);
    storage::save_plan(on);
}

/// Save the open chat as a Markdown file.
pub fn save_chat(ctx: &AppCtx) {
    let s = ctx.settings.get_untracked();
    let file = with_current(ctx, |c| (!c.events.is_empty()).then(|| (export::file_stem(&c.title), export::to_markdown(c, &[s.token.as_str(), s.base_url.as_str()]))));
    match file.flatten() {
        Some((name, text)) => {
            kit::save_text(&format!("{name}.md"), &text, "text/markdown");
            show_toast(ctx, "Chat saved as Markdown");
        }
        None => show_toast(ctx, "This chat is still empty"),
    }
}

/// Run a command. `args` is what was typed after its name.
pub fn run(ctx: &AppCtx, command: Command, args: &str) {
    match command {
        Command::New => {
            new_session(ctx);
            js::focus_composer();
        }
        Command::Plan => {
            if args.is_empty() {
                let on = !ctx.plan_mode.get_untracked();
                set_plan(ctx, on);
                show_toast(ctx, if on { "Plan first: nothing changes until you approve" } else { "Plan first is off" });
            } else {
                set_plan(ctx, true);
                agent::send(ctx, args.to_string());
            }
        }
        Command::Web => {
            if args.is_empty() {
                ctx.set_prefs(|p| p.web = !p.web);
                show_toast(ctx, if ctx.prefs.with_untracked(|p| p.web) { "The model can search the web" } else { "Web search is off" });
            } else {
                ctx.set_prefs(|p| p.web = true);
                agent::send(ctx, args.to_string());
            }
        }
        Command::Compact => agent::compact_now(ctx, args.to_string()),
        Command::Review => ctx.files_open.set(Some(FilesTab::Changes)),
        Command::Files => ctx.files_open.set(Some(FilesTab::Files)),
        Command::Search => {
            ctx.palette_query.set(args.to_string());
            ctx.palette_open.set(true);
        }
        Command::Model => {
            ctx.settings_at.set(Some("Model"));
            ctx.settings_open.set(true);
        }
        Command::Context => ctx.context_open.set(true),
        Command::Log => ctx.log_open.set(true),
        Command::Mode => ctx.mode_menu_open.set(true),
        Command::Theme => {
            let dark = is_dark(ctx.prefs.with_untracked(|p| p.theme));
            ctx.set_prefs(|p| p.theme = if dark { Theme::Light } else { Theme::Dark });
        }
        Command::Branch => agent::branch(ctx, None),
        Command::ExportChat => save_chat(ctx),
        Command::Settings => ctx.settings_open.set(true),
        Command::Shortcuts => ctx.help_open.set(true),
    }
    keep_draft(ctx);
}
