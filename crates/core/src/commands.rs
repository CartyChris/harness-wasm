//! The command list behind the `/` menu in the composer and the command
//! palette: names, what they do, and how typed text is matched to them.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    New,
    Plan,
    Web,
    Compact,
    Review,
    Files,
    Search,
    Model,
    Context,
    Log,
    Mode,
    Theme,
    Branch,
    ExportChat,
    Settings,
    Shortcuts,
}

#[derive(Debug, PartialEq)]
pub struct CommandSpec {
    pub id: Command,
    /// Typed after `/`.
    pub name: &'static str,
    pub title: &'static str,
    pub about: &'static str,
    /// Other words people look for.
    pub also: &'static str,
    /// Shown in the palette; `mod` is Cmd on a Mac and Ctrl elsewhere.
    pub keys: &'static str,
}

const fn c(id: Command, name: &'static str, title: &'static str, about: &'static str, also: &'static str, keys: &'static str) -> CommandSpec {
    CommandSpec { id, name, title, about, also, keys }
}

pub static COMMANDS: [CommandSpec; 16] = [
    c(Command::New, "new", "New chat", "Start with a clean page", "clear reset", "mod+shift+o"),
    c(Command::Plan, "plan", "Plan first", "Get a plan to approve before anything changes", "think", ""),
    c(Command::Web, "web", "Search the web", "Let the model look things up; billed per search", "internet online browse google", ""),
    c(Command::Compact, "compact", "Sum up older messages", "Free room in a long chat and keep what matters", "summarize context memory", ""),
    c(Command::Review, "review", "Review changes", "Everything this chat changed, file by file", "diff undo revert", ""),
    c(Command::Files, "files", "Workspace files", "Add, edit, download", "upload import zip download", ""),
    c(Command::Search, "search", "Search all chats", "Find any message", "find", "mod+k"),
    c(Command::Model, "model", "Choose a model", "Pick from the live list", "switch openrouter", ""),
    c(Command::Context, "context", "Context", "What the next request will carry", "tokens budget prompt", ""),
    c(Command::Log, "log", "Event log", "Every step of this chat", "history events", ""),
    c(Command::Mode, "mode", "Approval mode", "Read-only, Ask or Auto", "permissions auto", ""),
    c(Command::Theme, "theme", "Switch light or dark", "", "appearance color", ""),
    c(Command::Branch, "branch", "Branch this chat", "Continue in a copy, keep the original", "fork duplicate copy", ""),
    c(Command::ExportChat, "export", "Save this chat", "As a Markdown file", "download markdown", ""),
    c(Command::Settings, "settings", "Settings", "Connection, agent, appearance, data", "connect token proxy preferences", "mod+,"),
    c(Command::Shortcuts, "help", "Keyboard shortcuts", "", "keys", "?"),
];

/// Commands that fit what was typed, best first. An empty query lists all.
pub fn matching(query: &str) -> Vec<&'static CommandSpec> {
    let q = query.trim().to_lowercase();
    let rank = |s: &CommandSpec| -> Option<u8> {
        if q.is_empty() || s.name == q {
            return Some(0);
        }
        if s.name.starts_with(&q) {
            return Some(1);
        }
        let title = s.title.to_lowercase();
        if title.split(' ').any(|w| w.starts_with(&q)) {
            return Some(2);
        }
        if s.also.split(' ').any(|w| w.starts_with(&q)) {
            return Some(3);
        }
        title.contains(&q).then_some(4)
    };
    let mut hits: Vec<(u8, &CommandSpec)> = COMMANDS.iter().filter_map(|s| rank(s).map(|r| (r, s))).collect();
    hits.sort_by_key(|(r, _)| *r);
    hits.into_iter().map(|(_, s)| s).collect()
}

/// The command being typed: `/` first and nothing but one word after it.
pub fn typing(draft: &str) -> Option<&str> {
    let rest = draft.strip_prefix('/')?;
    (!rest.contains(char::is_whitespace) && !rest.contains('/')).then_some(rest)
}

/// The file name being typed after an `@` at the end of a draft.
pub fn mentioning(draft: &str) -> Option<&str> {
    let word = draft.rsplit(char::is_whitespace).next()?;
    word.strip_prefix('@')
}

/// Put the chosen path where `@…` was typed.
pub fn mention(draft: &str, path: &str) -> String {
    let typed = mentioning(draft).map(|m| m.len() + 1).unwrap_or(0);
    format!("{}{path} ", &draft[..draft.len() - typed])
}

/// A draft that is a whole command: `(command, text after it)`.
pub fn parse(draft: &str) -> Option<(Command, &str)> {
    let rest = draft.trim().strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    COMMANDS.iter().find(|s| s.name.eq_ignore_ascii_case(name)).map(|s| (s.id, args.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_names_titles_and_other_words() {
        assert_eq!(matching("").len(), COMMANDS.len());
        assert_eq!(matching("co")[0].id, Command::Compact);
        assert_eq!(matching("fork")[0].id, Command::Branch);
        assert_eq!(matching("upload")[0].id, Command::Files);
        assert!(matching("zzz").is_empty());
    }

    #[test]
    fn files_by_at_sign() {
        assert_eq!(mentioning("fix @ind"), Some("ind"));
        assert_eq!(mentioning("@"), Some(""));
        assert_eq!(mentioning("fix @index.html now"), None);
        assert_eq!(mentioning("me@home.example"), None);
        assert_eq!(mention("fix\n@ind", "src/index.html"), "fix\nsrc/index.html ");
    }

    #[test]
    fn a_path_or_a_sentence_is_not_a_command() {
        assert_eq!(typing("/pl"), Some("pl"));
        assert_eq!(typing("/usr/bin is a folder"), None);
        assert_eq!(typing("hello /plan"), None);
        assert_eq!(parse("/plan add a login page"), Some((Command::Plan, "add a login page")));
        assert_eq!(parse("/usr/bin"), None);
        assert_eq!(parse("/unknown"), None);
    }
}
