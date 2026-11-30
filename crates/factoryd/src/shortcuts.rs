//! The app's shortcuts (Settings → Shortcuts): which keys and mouse buttons
//! go Back and Forward through what the window showed, and which switch
//! the checklist between a list and a board. The settings file's
//! "shortcuts" keeps only what the person changed, by action, so every
//! device and Rivet see the same; the app listens for them.

use std::collections::BTreeMap;

use factory_protocol::v1;
use serde::{Deserialize, Serialize};

use crate::config::Invalid;
use crate::factory::{Factory, RequestError};

/// One binding as the settings file writes it: its keys alone, or with the
/// platforms it's for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Binding {
    Keys(String),
    On {
        keys: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        platforms: Vec<String>,
    },
}

impl Binding {
    fn keys(&self) -> &str {
        match self {
            Binding::Keys(keys) | Binding::On { keys, .. } => keys,
        }
    }

    /// Empty: every platform.
    fn platforms(&self) -> &[String] {
        match self {
            Binding::Keys(_) => &[],
            Binding::On { platforms, .. } => platforms,
        }
    }

    fn on(keys: &str, platforms: &[&str]) -> Binding {
        Binding::On { keys: keys.to_owned(), platforms: platforms.iter().map(|platform| (*platform).to_owned()).collect() }
    }

    fn wire(&self) -> v1::ShortcutBinding {
        v1::ShortcutBinding { keys: self.keys().to_owned(), platforms: self.platforms().to_vec() }
    }

    fn from_wire(binding: &v1::ShortcutBinding, keys: String) -> Binding {
        match binding.platforms.is_empty() {
            true => Binding::Keys(keys),
            false => Binding::On { keys, platforms: binding.platforms.clone() },
        }
    }
}

/// The settings file's "shortcuts": the person's bindings, by action.
pub type Shortcuts = BTreeMap<String, Vec<Binding>>;

/// Every action, as Settings lists them, with the name the person reads.
const ACTIONS: [(&str, &str); 3] =
    [("back", "Back"), ("forward", "Forward"), ("checklist_layout", "Show the checklist as a list or a board")];

/// Actions added after people could set their own keys: a default of one
/// of these yields to a key the person already gave another action, so
/// their settings still read.
const YIELDING: [&str; 1] = ["checklist_layout"];

fn defaults(action: &str) -> Vec<Binding> {
    let (mouse, key, arrow) = match action {
        "back" => ("MouseBack", "Primary+[", "Alt+ArrowLeft"),
        "forward" => ("MouseForward", "Primary+]", "Alt+ArrowRight"),
        _ => return vec![Binding::Keys("Primary+b".to_owned())],
    };
    vec![Binding::Keys(mouse.to_owned()), Binding::Keys(key.to_owned()), Binding::on(arrow, &["windows", "linux"])]
}

/// `action`'s defaults beside the person's `shortcuts`: a yielding action's
/// without the keys the person gave another action on the same platforms.
fn defaults_beside(action: &str, shortcuts: &Shortcuts) -> Vec<Binding> {
    let mut defaults = defaults(action);
    if YIELDING.contains(&action) {
        defaults.retain(|default| {
            !shortcuts.iter().filter(|(other, _)| other.as_str() != action).flat_map(|(_, bindings)| bindings).any(|binding| {
                canonical(binding.keys()).is_ok_and(|keys| keys == default.keys()) && overlap(binding.platforms(), default.platforms())
            })
        });
    }
    defaults
}

/// The actions' ids as a sentence lists them.
fn listed() -> String {
    let names: Vec<&str> = ACTIONS.iter().map(|(id, _)| *id).collect();
    match names.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

const PLATFORMS: [&str; 4] = ["macos", "windows", "linux", "ipados"];
/// The most bindings an action has.
const MOST: usize = 8;
/// Modifiers, in the order they're kept.
const MODIFIERS: [&str; 5] = ["Primary", "Control", "Alt", "Shift", "Meta"];
const MOUSE: [&str; 2] = ["MouseBack", "MouseForward"];
/// Keys named rather than typed, as KeyboardEvent.key names them.
const NAMED: [&str; 16] = [
    "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "PageUp", "PageDown", "Escape", "Enter", "Tab", "Backspace",
    "Delete", "Insert", "Space", "Plus",
];
/// Keys that type nothing and so may stand alone: the browser keys and the
/// function keys (`function_key`).
const ALONE: [&str; 2] = ["BrowserBack", "BrowserForward"];

fn function_key(key: &str) -> bool {
    key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n)) && !key.starts_with("F0")
}

fn name(action: &str) -> &str {
    ACTIONS.iter().find(|(id, _)| *id == action).map_or(action, |(_, name)| name)
}

/// Whether `key`, one of `keys`, types something (so it needs a modifier
/// besides Shift), or why it isn't a key.
fn typed(key: &str, keys: &str) -> Result<bool, String> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_uppercase() => {
            Err(format!("Write the letter in \"{keys}\" in lowercase (\"{}\"), with Shift if you mean it.", c.to_lowercase()))
        }
        (Some(c), None) if !c.is_whitespace() && !c.is_control() => Ok(true),
        _ if NAMED.contains(&key) => Ok(true),
        _ if ALONE.contains(&key) || function_key(key) => Ok(false),
        _ => Err(format!(
            "\"{key}\" in \"{keys}\" isn't a key Claktory knows: a character it types, or ArrowLeft, F5, Escape and the like. Modifiers are {}.",
            MODIFIERS.join(", ")
        )),
    }
}

/// `keys` as they're kept, modifiers in order, or why they can't be read.
pub(crate) fn canonical(keys: &str) -> Result<String, String> {
    if keys.trim().is_empty() {
        return Err("A shortcut needs a key.".to_owned());
    }
    if MOUSE.contains(&keys) {
        return Ok(keys.to_owned());
    }
    let parts: Vec<&str> = keys.split('+').collect();
    let mut modifiers: Vec<&str> = Vec::new();
    let mut key = None;
    for part in &parts {
        if MODIFIERS.contains(part) {
            if modifiers.contains(part) {
                return Err(format!("\"{keys}\" names {part} twice."));
            }
            modifiers.push(part);
        } else if MOUSE.contains(part) {
            return Err(format!("{part} works alone, without other keys."));
        } else {
            let typed = typed(part, keys)?;
            if key.is_some() {
                return Err(format!("\"{keys}\" has more than one key besides its modifiers."));
            }
            key = Some((*part, typed));
        }
    }
    let Some((key, typed)) = key else { return Err(format!("\"{keys}\" has only modifiers: add a key.")) };
    if modifiers.contains(&"Primary") && modifiers.contains(&"Meta") {
        return Err(format!("\"{keys}\" can't have Primary and Meta together: Primary is ⌘ on a Mac."));
    }
    if modifiers.contains(&"Primary") && modifiers.contains(&"Control") {
        return Err(format!("\"{keys}\" can't have Primary and Control together: Primary is Ctrl on Windows and Linux."));
    }
    if typed && modifiers.iter().all(|modifier| *modifier == "Shift") {
        return Err(format!(
            "\"{keys}\" needs Primary (⌘ or Ctrl), Control, Alt or Meta with it, or it would take the key from your typing."
        ));
    }
    let ordered: Vec<&str> = MODIFIERS.iter().copied().filter(|modifier| modifiers.contains(modifier)).chain([key]).collect();
    Ok(ordered.join("+"))
}

/// Whether two bindings' platforms meet (empty: all of them).
fn overlap(a: &[String], b: &[String]) -> bool {
    a.is_empty() || b.is_empty() || a.iter().any(|platform| b.contains(platform))
}

/// Whether `shortcuts` can be kept: every action known, every binding
/// readable, no keys twice on a platform. Why not, in words to show.
pub(crate) fn validate(shortcuts: &Shortcuts) -> Result<(), Invalid> {
    let bad = |why: String| Err(Invalid::BadShortcuts(why));
    let names: Vec<&str> = ACTIONS.iter().map(|(id, _)| *id).collect();
    let mut seen: Vec<(String, &[String], &str)> = Vec::new();
    for (action, bindings) in shortcuts {
        if !names.contains(&action.as_str()) {
            return bad(format!("There's no shortcut \"{action}\": the shortcuts are {}.", listed()));
        }
        if bindings.len() > MOST {
            return bad(format!("{} has {} keys; at most {MOST}.", name(action), bindings.len()));
        }
        for binding in bindings {
            if let Some(platform) = binding.platforms().iter().find(|platform| !PLATFORMS.contains(&platform.as_str())) {
                return bad(format!("\"{platform}\" isn't a platform: {}.", PLATFORMS.join(", ")));
            }
            let keys = canonical(binding.keys()).map_err(Invalid::BadShortcuts)?;
            if let Some((_, _, other)) = seen.iter().find(|(was, platforms, _)| *was == keys && overlap(platforms, binding.platforms())) {
                return match *other == action.as_str() {
                    true => bad(format!("{keys} is in {} twice.", name(action))),
                    false => bad(format!("{keys} already goes {}.", name(other))),
                };
            }
            seen.push((keys, binding.platforms(), action));
        }
    }
    // An action left to its defaults keeps them: they mustn't meet another's.
    for (action, _) in ACTIONS.iter().filter(|(action, _)| !shortcuts.contains_key(*action)) {
        for binding in defaults_beside(action, shortcuts) {
            if let Some((keys, _, other)) =
                seen.iter().find(|(keys, platforms, _)| *keys == binding.keys() && overlap(platforms, binding.platforms()))
            {
                return bad(format!("{keys} already goes {} by default, so it can't go {} too.", name(action), name(other)));
            }
        }
    }
    Ok(())
}

/// What the Workspace says of each action.
pub(crate) fn workspace(shortcuts: &Shortcuts) -> Vec<v1::Shortcut> {
    ACTIONS
        .iter()
        .map(|(action, _)| {
            let defaults = defaults_beside(action, shortcuts);
            let kept = shortcuts.get(*action);
            v1::Shortcut {
                action: (*action).to_owned(),
                bindings: kept.unwrap_or(&defaults).iter().map(Binding::wire).collect(),
                defaults: defaults.iter().map(Binding::wire).collect(),
                changed: kept.is_some(),
            }
        })
        .collect()
}

impl Factory {
    /// SetShortcut: one action's bindings, or its defaults again. The keys
    /// are kept as `canonical` writes them; bindings the same as the
    /// defaults are the defaults.
    pub async fn set_shortcut(&self, request: v1::SetShortcut) -> Result<(), RequestError> {
        let action = request.action.clone();
        if !ACTIONS.iter().any(|(id, _)| *id == action) {
            let why = format!("There's no shortcut \"{action}\": the shortcuts are {}.", listed());
            return Err(RequestError::Invalid(Invalid::BadShortcuts(why)));
        }
        let bindings = match request.reset {
            true => None,
            false => {
                let mut bindings = Vec::with_capacity(request.bindings.len());
                for binding in &request.bindings {
                    let keys = canonical(&binding.keys).map_err(|why| RequestError::Invalid(Invalid::BadShortcuts(why)))?;
                    bindings.push(Binding::from_wire(binding, keys));
                }
                Some(bindings)
            }
        };
        self.edit_config(move |config| {
            match bindings {
                Some(bindings) if bindings != defaults(&action) => {
                    config.shortcuts.insert(action, bindings);
                }
                _ => {
                    config.shortcuts.remove(&action);
                }
            }
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::canonical;

    /// Keys are kept with their modifiers in one order; what would take a
    /// key from typing, or can't be pressed, is refused.
    #[test]
    fn keys_are_read_in_one_order_and_what_would_swallow_typing_is_refused() {
        assert_eq!(canonical("Shift+f+Primary").as_deref(), Ok("Primary+Shift+f"));
        assert_eq!(canonical("Alt+Control+ArrowLeft").as_deref(), Ok("Control+Alt+ArrowLeft"));
        for alone in ["MouseBack", "MouseForward", "F5", "F24", "BrowserBack", "Shift+F1"] {
            assert_eq!(canonical(alone).as_deref(), Ok(alone), "{alone}");
        }
        for (keys, why) in [
            ("f", "needs Primary"),
            ("Shift+f", "needs Primary"),
            ("ArrowLeft", "needs Primary"),
            ("Primary+F", "lowercase (\"f\")"),
            ("Primary+Meta+[", "Primary is ⌘ on a Mac"),
            ("Primary+Control+[", "Primary is Ctrl on Windows and Linux"),
            ("Primary+MouseBack", "works alone"),
            ("Primary+a+b", "more than one key"),
            ("Primary+Primary+a", "names Primary twice"),
            ("Primary+Alt", "only modifiers"),
            ("Cmd+[", "\"Cmd\" in \"Cmd+[\" isn't a key Claktory knows"),
            ("Primary+F25", "isn't a key Claktory knows"),
            ("Primary+F0", "isn't a key Claktory knows"),
            ("", "needs a key"),
        ] {
            let said = canonical(keys).expect_err(keys);
            assert!(said.contains(why), "{keys}: {said}");
        }
    }
}
