# What Harness does

Every feature, setting, shortcut and saved-data format, with the check that
guards it. A change may add to this list; it must not take anything away.

- `tests/dom/baseline.mjs`: the 80 checks that describe the build of Nov 13,
  2026 (Stage 3.1). They pass on that build and on this one.
- `tests/dom/features.mjs`: what Stage 4 added.
- `tests/dom/compat.mjs`: saved chats move from every earlier build to this
  one and back.
- `tests/e2e/*.mjs`: the same app in real Chrome, with layout, screenshots and
  the code sandbox.

## Chat

| Feature | Since |
|---|---|
| Streaming replies as safe Markdown: headings, lists, tables, quotes, links, code cards | 2 |
| Nested and task lists, strikethrough, bare links, colored code, Show all on long code | 4 |
| Copy reply, copy code, Regenerate, Retry, Stop (keeps the partial text) | 2, 3 |
| Pause and Resume; a reload or crash comes back as a paused turn | 3 |
| Send while a reply runs: it is read before the next step | 4 |
| Edit an earlier message: what came after is set aside, never deleted | 4 |
| Branch a chat at any message, or open the part that was set aside | 4 |
| Thinking text, folded | 4 |
| Tokens, cost, speed and time under each reply, when the model reports them | 4 |
| Pictures: pick, paste or drop, up to four per message | 4 |
| Jump to latest; long chats load their newest part first | 3, 4 |

## Agent

| Feature | Since |
|---|---|
| Tool loop with a step limit (8 by default, 16, 32 or 64 in Settings) | 3, 4 |
| `list_files` `read_file` `search_files` `write_file` `edit_file` `delete_file` | 3 |
| `multi_edit` `update_plan` `ask_user` `run_js` `check_page` | 4 |
| Read-only, Ask and Auto modes; Default, Allow, Ask or Deny for each tool | 3 |
| The change is shown before you allow it; Allow once, Always allow, Deny | 3 |
| Allow this turn | 4 |
| Undo one edit; undo everything a turn changed | 3, 4 |
| Plan first: nothing changes until you approve the plan | 4 |
| A checklist above the message box while it works | 4 |
| Your instructions in every chat; AGENTS.md or CLAUDE.md for one workspace | 4 |

`run_js` and `check_page` run in an iframe with its own empty origin and a
policy that blocks every request. Code there cannot reach the app, its storage
or the access token, and `run_js` is stopped after 5 seconds.

## Long and shaky runs

| Feature | Since |
|---|---|
| Context budget (24k by default, 12k to 200k), repo map, oldest turns trimmed first | 3, 4 |
| Old tool output is shortened before any turn is trimmed | 4 |
| Older messages are summed up when a chat outgrows its budget, or with `/compact` | 4 |
| Busy or overloaded model: tried again after the wait it asks for | 4 |
| Fallback models, in your order; each switch is shown in the chat | 4 |
| A dropped reply is picked up where it broke (twice per step at most) | 4 |
| Replies cut off by a length limit or an early end are carried on | 4 |
| Web search run by OpenRouter (`/web`, mode menu, Settings; off at first), cited pages listed | 4 |
| `@` in the box offers workspace files | 4 |
| Preview and page check include the scripts, styles and SVGs a page links to, and the preview follows edits | 4 |
| Two open windows keep each other up to date | 4 |
| A spending limit per reply; the run stops there and waits | 4 |
| The screen stays on while a reply runs; optional notification when it needs you | 4 |

## Around the chat

| Feature | Since |
|---|---|
| Chat list: new, switch, rename, delete (asks first) | 2 |
| Search in all chats, pin, grouped by day, Undo after delete, unsent text kept per chat | 4 |
| Context sheet, event log with Copy JSON | 3 |
| Workspace sheet: add, upload, edit, download, zip, review changes, put a file back | 4 |
| Preview in a sandboxed frame, source, full screen, copy | 2, 3 |
| Preview: check for errors, reload, download, phone width, beside the chat on a wide screen | 4 |
| Commands: `/` in the message box, or Cmd/Ctrl+K | 4 |
| Export and import of all chats as JSON, without URL or token | 3 |
| One chat as Markdown | 4 |

## Settings

Proxy URL, access token (masked, Show/Hide), Test proxy, locked model with
live list, approval mode, workspace tools on/off, tool permissions, export,
import (Stage 2 and 3). Model filter with price and context, recent models,
fallback models, thinking effort, temperature, instructions, steps, context
budget, spending limit per reply, sum up long chats, pick up dropped replies, keep the screen on, notify,
theme, text size, wrap code, Enter sends (Stage 4).

Someone who already used Harness keeps the dark look; a new profile follows
the device.

## Keyboard

| Keys | Does | Since |
|---|---|---|
| Cmd/Ctrl+Enter | Send | 2 |
| Enter | New line, or send when "Enter sends" is on | 2, 4 |
| Cmd/Ctrl+K | Commands and search | 4 |
| Cmd/Ctrl+Shift+O | New chat | 4 |
| Cmd/Ctrl+B | Show or hide the chat list | 4 |
| Cmd/Ctrl+, | Settings | 4 |
| Up, in an empty box | Edit the last message | 4 |
| / | Commands | 4 |
| Esc | Close what is on top | 4 |
| ? | List of shortcuts | 4 |

## Saved data

IndexedDB `harness`, store `kv`: one record `s:<id>` per chat with its
append-only event log, and `meta:migrated`. In localStorage:

| Key | Holds | Since |
|---|---|---|
| `harness.sessions` | text-only copy of every chat in the Stage 2 shape, so an older build still opens them | 2 |
| `harness.settings` `harness.model` `harness.model_migrated` | connection, locked model | 2 |
| `harness.mode` `harness.rules` `harness.tools` `harness.live` | approval mode, tool rules, tools switch, crash checkpoint | 3 |
| `harness.prefs` `harness.plan` `harness.drafts` | Stage 4 settings, plan mode, unsent text | 4 |

Event kinds: `user/message` `turn/start` `assistant/message` `tool/decision`
`tool/result` `turn/pause` `turn/resume` `turn/end` `edit/undo` (Stage 3), and
`session/rewind` `context/compact` `turn/usage` `turn/fallback` `user/steer`
`workspace/edit` (Stage 4). The Stage 4 kinds sit in a separate `ext` list of
the record: an older build reads the rest and ignores them. Kinds this build
does not know are kept as they are and written back.

## Known limits of going back

An older build opens chats written here, with two differences. It does not
know that messages were set aside by an edit, so it shows them again, and it
does not see files changed by hand.
