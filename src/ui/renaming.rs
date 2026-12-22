//! Renaming a session in the finder's own query line.
//!
//! Ctrl-R does not close skim: it turns the running finder into a one-line editor.
//! The query line gets a new prompt and the session's title, the header a hint, and
//! the key map is swapped for one that only edits text. Matching is switched off
//! (`options.disabled`), so typing neither filters nor re-ranks: the list, the
//! cursor and the scroll position stay as they were. Esc puts everything back;
//! Enter closes skim with `accept(SAVE)` and the caller writes the name.

use crate::i18n::lang;
use skim::binds::{KeyMap, get_default_key_map, parse_key};
use skim::item::MatchedItem;
use skim::prelude::*;
use skim::tui::actions::ActionCallback;
use skim::tui::{App, Event};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// What Enter closes skim with: `accept(rename)`. Not a key name, so no key sends it.
pub const SAVE: &str = "rename";

/// The finder as it was before Ctrl-R, to put back.
struct Saved {
    id: String,
    keymap: KeyMap,
    query: String,
    cursor_pos: u16,
    prompt: String,
    header: String,
}

#[derive(Default)]
struct State {
    /// Set while the query line is a name box.
    saved: Option<Saved>,
    /// Set by Enter: the session, the name typed, and the search to bring back.
    done: Option<Done>,
}

/// What Enter left for the caller.
#[derive(Debug, PartialEq, Eq)]
pub struct Done {
    pub id: String,
    pub name: String,
    pub query: String,
}

/// The handle the caller keeps to read what Enter left.
#[derive(Clone, Default)]
pub struct Rename(Arc<Mutex<State>>);

impl Rename {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The name Enter saved, once; also lets go of the key map kept for Esc, which
    /// holds this handle through its callbacks.
    pub fn take(&self) -> Option<Done> {
        let mut st = self.lock();
        st.saved = None;
        st.done.take()
    }
}

/// The header shown while renaming, as many lines as the one it replaces so the list
/// does not move: the hint, then blank lines.
fn rename_header(lines: usize, color: bool) -> String {
    let hint = lang().rename_hint();
    let first = if color {
        format!("\x1b[1;38;5;214m{hint}\x1b[0m")
    } else {
        hint.to_string()
    };
    let mut out = first;
    for _ in 1..lines.max(1) {
        out.push_str("\n ");
    }
    out
}

/// Keys that stay as skim has them while renaming: the ones that edit the line.
/// Everything else the default map binds is taken away, and nothing of cck's is
/// bound, so no other key does anything.
fn rename_keymap(handle: &Rename) -> KeyMap {
    let mut map = get_default_key_map();
    let ignore = |map: &mut KeyMap, key: &str| {
        map.insert(parse_key(key).expect("key parses"), vec![Action::Ignore]);
    };
    for key in [
        "up",
        "down",
        "pgup",
        "pgdown",
        "tab",
        "btab",
        "shift-tab",
        "shift-btab",
        "shift-up",
        "shift-down",
        "ctrl-j",
        "ctrl-k",
        "ctrl-n",
        "ctrl-p",
        "ctrl-l",
        "ctrl-q",
        "ctrl-r",
        "alt-h",
        "alt-l",
        "alt-r",
        "double-click",
    ] {
        ignore(&mut map, key);
    }
    let cancel = {
        let h = handle.clone();
        ActionCallback::new_sync(move |app: &mut App| Ok(h.cancel(app)))
    };
    for key in ["esc", "ctrl-c", "ctrl-d", "ctrl-g"] {
        map.insert(
            parse_key(key).expect("key parses"),
            vec![Action::Custom(cancel.clone())],
        );
    }
    let save = {
        let h = handle.clone();
        ActionCallback::new_sync(move |app: &mut App| Ok(h.save(app)))
    };
    map.insert(
        parse_key("enter").expect("key parses"),
        vec![Action::Custom(save)],
    );
    map
}

impl Rename {
    /// Esc: the finder as it was; nothing is written.
    fn cancel(&self, app: &mut App) -> Vec<Event> {
        let Some(saved) = self.lock().saved.take() else {
            return Vec::new();
        };
        app.options.disabled = false;
        app.options.keymap = saved.keymap;
        app.input.value = saved.query;
        app.input.move_cursor_to(saved.cursor_pos);
        app.input.prompt = saved.prompt;
        app.header.header = saved.header;
        vec![Event::Render]
    }

    /// Enter: close skim to write the name; an empty one is Esc.
    fn save(&self, app: &mut App) -> Vec<Event> {
        let name = app.input.value.trim().to_string();
        if name.is_empty() {
            return self.cancel(app);
        }
        let mut st = self.lock();
        let Some(saved) = st.saved.as_ref() else {
            return Vec::new();
        };
        let done = Done {
            id: saved.id.clone(),
            name,
            query: saved.query.clone(),
        };
        st.done = Some(done);
        vec![Event::Action(Action::Accept(Some(SAVE.to_string())))]
    }

    /// Ctrl-R: the query line becomes the name box for the highlighted session.
    fn start(
        &self,
        app: &mut App,
        titles: &HashMap<String, String>,
        id_of: fn(&MatchedItem) -> Option<String>,
        color: bool,
    ) -> Vec<Event> {
        if self.lock().saved.is_some() {
            return Vec::new();
        }
        let found = app
            .item_list
            .selected()
            .as_ref()
            .and_then(id_of)
            .and_then(|id| titles.get(&id).map(|t| (id, t.clone())));
        let Some((id, title)) = found else {
            // A header, a leftover: the finder shows why nothing happens.
            return vec![Event::Action(Action::Accept(Some("ctrl-r".to_string())))];
        };
        // A search typed a moment ago may not have run yet: let it, so the list is
        // the one the query gave, before matching is switched off.
        if app.pending_matcher_restart {
            app.restart_matcher(true);
        }
        let lines = app.header.header.lines().count();
        let saved = Saved {
            id,
            keymap: app.options.keymap.clone(),
            query: app.input.value.clone(),
            cursor_pos: app.input.cursor_pos,
            prompt: app.input.prompt.clone(),
            header: app.header.header.clone(),
        };
        self.lock().saved = Some(saved);
        app.options.disabled = true;
        app.options.keymap = rename_keymap(self);
        app.input.prompt = lang().rename_prompt().to_string();
        app.input.value = title;
        app.input.move_to_end();
        app.header.header = rename_header(lines, color);
        vec![Event::Render]
    }
}

/// Binds Ctrl-R in `options`. `titles` maps session ids to their titles; `id_of`
/// gives the session of a row.
pub fn install(
    options: &mut SkimOptions,
    titles: HashMap<String, String>,
    id_of: fn(&MatchedItem) -> Option<String>,
    color: bool,
) -> Rename {
    let handle = Rename::default();
    let titles = Arc::new(titles);
    let h = handle.clone();
    let start =
        ActionCallback::new_sync(move |app: &mut App| Ok(h.start(app, &titles, id_of, color)));
    options.keymap.insert(
        parse_key("ctrl-r").expect("key parses"),
        vec![Action::Custom(start)],
    );
    handle
}
