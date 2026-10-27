//! Keybindings as data (F-135, F-138): chord normalisation, VS Code style user overrides
//! (`"command": "-id"` removes a binding), GitKraken-compatible defaults and conflict
//! detection. Port of `settings/keybindings.ts`.

use std::collections::{HashMap, HashSet};

use gitaverse_kernel::{AppError, Message, MessageParam, Result};
use gitaverse_ports::Platform;
use serde::Serialize;
use serde_json::Value;

use crate::errors::{invalid, is_js_space, js_prefix, js_trim};
use crate::zod::{self, Check};

/// One keybinding entry as stored in `keybindings.json` (TS `keybindingSchema`, `Keybinding`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Keybinding {
    /// Chord sequence as typed (`ctrl+k ctrl+c`), 1 to 100 characters.
    pub key: String,
    /// Command id (1 to 200 characters); a leading `-` removes bindings of that command.
    pub command: String,
    /// `when` clause (at most 500 characters).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Arguments passed to the command (any JSON, `null` included).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
}

impl Keybinding {
    /// A binding of `key` to `command`, without `when` or `args`.
    pub fn new(key: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            command: command.into(),
            when: None,
            args: None,
        }
    }

    /// Checks an untyped entry against the schema (TS `keybindingSchema.safeParse`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.keybinding-entry`, index 0) with zod's first problem
    /// as `reason`.
    pub fn from_value(value: &Value) -> Result<Self> {
        Self::check(value).map_err(|issue| entry_error(0, &issue.message))
    }

    pub(crate) fn check(value: &Value) -> Check<Self> {
        let map = zod::object(value)?;
        let key = zod::string_len(zod::required(map, "key")?, 1, 100).map_err(|e| e.at("key"))?;
        let command =
            zod::string_len(zod::required(map, "command")?, 1, 200).map_err(|e| e.at("command"))?;
        let when = match map.get("when") {
            None => None,
            Some(w) => Some(
                zod::string_len(w, 0, 500)
                    .map_err(|e| e.at("when"))?
                    .to_owned(),
            ),
        };
        zod::strict(map, &["key", "command", "when", "args"])?;
        Ok(Self {
            key: key.to_owned(),
            command: command.to_owned(),
            when,
            args: map.get("args").cloned(),
        })
    }
}

/// Where a resolved binding comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KeybindingSource {
    /// `default`.
    Default,
    /// `user`.
    User,
}

/// A binding after chord normalisation (TS `ResolvedKeybinding`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedKeybinding {
    /// Normalised chord sequence, e.g. `ctrl+k ctrl+c`.
    pub chord: String,
    /// Command id.
    pub command: String,
    /// Trimmed `when` clause; `None` means always active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Command arguments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    /// Default or user binding.
    pub source: KeybindingSource,
}

/// Kind of a [`KeybindingConflict`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KeybindingConflictKind {
    /// `duplicate`: the same chord sequence.
    Duplicate,
    /// `prefix`: one sequence is the start of another.
    Prefix,
}

/// Two active bindings that cannot both fire (TS `KeybindingConflict`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingConflict {
    /// The (shorter) chord sequence.
    pub chord: String,
    /// The shared `when` clause.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// Duplicate or prefix.
    pub kind: KeybindingConflictKind,
    /// The commands involved, in binding order.
    pub commands: Vec<String>,
    /// For `prefix`: the longer sequence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub with: Option<String>,
}

/// A user entry that could not be used (TS `KeybindingIssue`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingIssue {
    /// Index in the user list.
    pub index: usize,
    /// Why it was skipped.
    pub reason: String,
}

/// Result of [`resolve_keybindings`] (TS `KeybindingResolution`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingResolution {
    /// The active bindings.
    pub bindings: Vec<ResolvedKeybinding>,
    /// Default bindings replaced by a user binding for the same chord and `when`, or removed.
    pub overridden: Vec<ResolvedKeybinding>,
    /// Conflicts among the active bindings.
    pub conflicts: Vec<KeybindingConflict>,
    /// Skipped user entries.
    pub issues: Vec<KeybindingIssue>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Modifier {
    Ctrl,
    Alt,
    Shift,
    Meta,
    Mod,
}

fn modifier_alias(name: &str) -> Option<Modifier> {
    Some(match name {
        "ctrl" | "control" => Modifier::Ctrl,
        "alt" | "option" | "opt" => Modifier::Alt,
        "shift" => Modifier::Shift,
        "meta" | "cmd" | "command" | "super" | "win" | "windows" => Modifier::Meta,
        "mod" => Modifier::Mod,
        _ => return None,
    })
}

fn key_alias(key: &str) -> Option<&'static str> {
    Some(match key {
        "esc" => "escape",
        "return" => "enter",
        "del" => "delete",
        "ins" => "insert",
        "pgup" => "pageup",
        "pgdn" | "pagedn" => "pagedown",
        "spacebar" => "space",
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        _ => return None,
    })
}

const NAMED_KEYS: [&str; 15] = [
    "enter",
    "escape",
    "tab",
    "space",
    "backspace",
    "delete",
    "insert",
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pagedown",
];

/// Maximum chords in one sequence (`ctrl+k ctrl+c` has two).
pub const MAX_CHORDS: usize = 4;

fn chord_error(reason: &str) -> AppError {
    invalid(
        Message::new("error.settings.keybinding", "Invalid key chord: {reason}")
            .with_param("reason", reason),
    )
}

/// `^f([1-9]|1\d|2[0-4])$`.
fn is_function_key(key: &str) -> bool {
    key.strip_prefix('f')
        .filter(|n| !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

/// Normalises one chord (`Ctrl+Shift+P`, `cmd+,`, `mod+plus`) to `ctrl+shift+p` form. `mod` is
/// Cmd on macOS and Ctrl elsewhere. Modifiers are ordered ctrl, alt, shift, meta.
///
/// # Errors
///
/// `InvalidArgument` (`error.settings.keybinding`) with the problem as `reason`.
pub fn normalise_chord(chord: &str, platform: Platform) -> Result<String> {
    let text = js_trim(chord);
    if text.is_empty() {
        return Err(chord_error("empty"));
    }
    let mut parts: Vec<&str> = text.split('+').collect();
    let key_raw = if parts.len() >= 2 && parts.ends_with(&["", ""]) {
        parts.truncate(parts.len() - 2);
        "+"
    } else {
        parts.pop().unwrap_or("")
    };
    let mut mods: Vec<Modifier> = Vec::new();
    for p in parts {
        let name = js_trim(p).to_lowercase();
        let Some(alias) = modifier_alias(&name) else {
            return Err(chord_error(&format!(
                "unknown modifier \"{}\"",
                js_prefix(js_trim(p), 20)
            )));
        };
        let m = match alias {
            Modifier::Mod if platform == Platform::Darwin => Modifier::Meta,
            Modifier::Mod => Modifier::Ctrl,
            m => m,
        };
        if !mods.contains(&m) {
            mods.push(m);
        }
    }
    let mut key = js_trim(key_raw).to_lowercase();
    if key == "plus" {
        "+".clone_into(&mut key);
    }
    if let Some(alias) = key_alias(&key) {
        key = alias.to_owned();
    }
    let is_single = key.chars().count() == 1 && !js_trim(&key).is_empty();
    if !is_single && !is_function_key(&key) && !NAMED_KEYS.contains(&key.as_str()) {
        return Err(chord_error(&if key.is_empty() {
            "missing key".to_owned()
        } else {
            format!("unknown key \"{}\"", js_prefix(&key, 20))
        }));
    }
    let mut out: Vec<&str> = [
        (Modifier::Ctrl, "ctrl"),
        (Modifier::Alt, "alt"),
        (Modifier::Shift, "shift"),
        (Modifier::Meta, "meta"),
    ]
    .iter()
    .filter(|(m, _)| mods.contains(m))
    .map(|(_, name)| *name)
    .collect();
    out.push(&key);
    Ok(out.join("+"))
}

/// Normalises a whitespace-separated chord sequence (`ctrl+k ctrl+c`).
///
/// # Errors
///
/// `InvalidArgument` (`error.settings.keybinding`) for an empty sequence, more than
/// [`MAX_CHORDS`] chords or an invalid chord.
pub fn normalise_chord_sequence(sequence: &str, platform: Platform) -> Result<String> {
    let chords: Vec<&str> = js_trim(sequence)
        .split(is_js_space)
        .filter(|c| !c.is_empty())
        .collect();
    if chords.is_empty() {
        return Err(chord_error("empty"));
    }
    if chords.len() > MAX_CHORDS {
        return Err(chord_error("too many chords"));
    }
    let out = chords
        .iter()
        .map(|c| normalise_chord(c, platform))
        .collect::<Result<Vec<_>>>()?;
    Ok(out.join(" "))
}

fn when_of(when: Option<&str>) -> Option<String> {
    let t = js_trim(when?)
        .split(is_js_space)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!t.is_empty()).then_some(t)
}

fn resolve_one(
    b: &Keybinding,
    platform: Platform,
    source: KeybindingSource,
) -> Result<ResolvedKeybinding> {
    let chord = normalise_chord_sequence(&b.key, platform)?;
    Ok(ResolvedKeybinding {
        chord,
        command: b.command.clone(),
        when: when_of(b.when.as_deref()),
        args: b.args.clone(),
        source,
    })
}

/// The `reason` parameter of an error (the TS `message.params.reason`).
fn reason_of(e: &AppError, fallback: &str) -> String {
    match e.message().param("reason") {
        Some(MessageParam::Text(s)) => s.clone(),
        Some(MessageParam::Number(n)) => n.to_string(),
        None => fallback.to_owned(),
    }
}

fn unique(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|s| seen.insert(s.clone()))
        .collect()
}

/// An insertion-ordered grouping (JavaScript `Map` iteration order).
struct Groups<'a, K> {
    order: Vec<K>,
    map: HashMap<K, Vec<&'a ResolvedKeybinding>>,
}

impl<'a, K: std::hash::Hash + Eq + Clone> Groups<'a, K> {
    fn new() -> Self {
        Self {
            order: Vec::new(),
            map: HashMap::new(),
        }
    }

    fn push(&mut self, key: K, b: &'a ResolvedKeybinding) {
        if let Some(list) = self.map.get_mut(&key) {
            list.push(b);
        } else {
            self.order.push(key.clone());
            self.map.insert(key, vec![b]);
        }
    }

    fn iter(&self) -> impl Iterator<Item = (&K, &Vec<&'a ResolvedKeybinding>)> {
        self.order
            .iter()
            .filter_map(|k| self.map.get(k).map(|v| (k, v)))
    }
}

fn when_key(b: &ResolvedKeybinding) -> &str {
    b.when.as_deref().unwrap_or("")
}

/// Finds conflicting bindings: identical sequences (and `when`) for different commands, and a
/// sequence that is a strict prefix of another with the same `when` (the prefix would fire
/// before the longer sequence can be typed).
pub fn detect_keybinding_conflicts(bindings: &[ResolvedKeybinding]) -> Vec<KeybindingConflict> {
    let mut conflicts = Vec::new();
    let mut groups: Groups<'_, (String, String)> = Groups::new();
    for b in bindings {
        groups.push((b.chord.clone(), when_key(b).to_owned()), b);
    }
    for (_, g) in groups.iter() {
        let commands = unique(g.iter().map(|b| b.command.clone()));
        if let Some(first) = g.first()
            && commands.len() > 1
        {
            conflicts.push(KeybindingConflict {
                chord: first.chord.clone(),
                when: first.when.clone(),
                kind: KeybindingConflictKind::Duplicate,
                commands,
                with: None,
            });
        }
    }
    // Index by chord and, for every multi-chord sequence, by each of its proper prefixes (at
    // most MAX_CHORDS - 1), so the scan is linear in the number of bindings.
    let mut by_chord: Groups<'_, String> = Groups::new();
    for b in bindings {
        by_chord.push(b.chord.clone(), b);
    }
    let mut longer_by_prefix: HashMap<String, Vec<String>> = HashMap::new();
    for seq in &by_chord.order {
        let chords: Vec<&str> = seq.split(' ').collect();
        for n in 1..chords.len() {
            let prefix = chords.get(..n).unwrap_or_default().join(" ");
            longer_by_prefix
                .entry(prefix)
                .or_default()
                .push(seq.clone());
        }
    }
    for (a, shorts_all) in by_chord.iter() {
        let Some(longers) = longer_by_prefix.get(a) else {
            continue;
        };
        let whens = unique(shorts_all.iter().map(|b| when_key(b).to_owned()));
        for longer in longers {
            let longs_all = by_chord.map.get(longer).map_or(&[][..], Vec::as_slice);
            for w in &whens {
                let shorts: Vec<_> = shorts_all.iter().filter(|b| when_key(b) == w).collect();
                let longs: Vec<_> = longs_all.iter().filter(|b| when_key(b) == w).collect();
                if shorts.is_empty() || longs.is_empty() {
                    continue;
                }
                conflicts.push(KeybindingConflict {
                    chord: a.clone(),
                    when: (!w.is_empty()).then(|| w.clone()),
                    kind: KeybindingConflictKind::Prefix,
                    commands: unique(shorts.iter().chain(&longs).map(|b| b.command.clone())),
                    with: Some(longer.clone()),
                });
            }
        }
    }
    conflicts
}

/// Combines defaults and user entries. User entries are applied in order: `"-command"` removes
/// earlier bindings of that command (for the same chord when `key` parses; entries without a
/// usable chord remove every binding of the command), any other entry replaces default bindings
/// with the same chord and `when`. Invalid user entries are skipped and reported.
pub fn resolve_keybindings(
    defaults: &[Keybinding],
    user: &[Value],
    platform: Platform,
) -> KeybindingResolution {
    let mut issues = Vec::new();
    let mut overridden = Vec::new();
    let mut active: Vec<ResolvedKeybinding> = defaults
        .iter()
        .filter_map(|d| resolve_one(d, platform, KeybindingSource::Default).ok())
        .collect();
    for (index, raw) in user.iter().enumerate() {
        let b = match Keybinding::check(raw) {
            Ok(b) => b,
            Err(issue) => {
                issues.push(KeybindingIssue {
                    index,
                    reason: issue.message,
                });
                continue;
            }
        };
        if let Some(command) = b.command.strip_prefix('-') {
            if command.is_empty() {
                issues.push(KeybindingIssue {
                    index,
                    reason: "empty command".to_owned(),
                });
                continue;
            }
            let chord = normalise_chord_sequence(&b.key, platform).ok();
            let matches = |x: &ResolvedKeybinding| {
                x.command == command && chord.as_ref().is_none_or(|c| &x.chord == c)
            };
            overridden.extend(
                active
                    .iter()
                    .filter(|x| x.source == KeybindingSource::Default && matches(x))
                    .cloned(),
            );
            active.retain(|x| !matches(x));
            continue;
        }
        let r = match resolve_one(&b, platform, KeybindingSource::User) {
            Ok(r) => r,
            Err(e) => {
                issues.push(KeybindingIssue {
                    index,
                    reason: reason_of(&e, "invalid chord"),
                });
                continue;
            }
        };
        let replaced = |x: &ResolvedKeybinding| {
            x.source == KeybindingSource::Default && x.chord == r.chord && x.when == r.when
        };
        overridden.extend(active.iter().filter(|x| replaced(x)).cloned());
        active.retain(|x| !replaced(x));
        active.push(r);
    }
    let conflicts = detect_keybinding_conflicts(&active);
    KeybindingResolution {
        bindings: active,
        overridden,
        conflicts,
        issues,
    }
}

fn entry_error(index: usize, reason: &str) -> AppError {
    invalid(
        Message::new(
            "error.settings.keybinding-entry",
            "Keybinding {index} is not valid: {reason}",
        )
        .with_param("index", index)
        .with_param("reason", reason),
    )
}

/// Validates a whole user list strictly (for `set_user`): the first bad entry is reported.
/// Removal entries (`-command`) may have an unparsable chord (they then match by command).
///
/// # Errors
///
/// `InvalidArgument` (`error.settings.keybinding-entry`) with the entry's `index` and the
/// problem as `reason`.
pub fn validate_user_keybindings(user: &[Value], platform: Platform) -> Result<Vec<Keybinding>> {
    let mut out = Vec::with_capacity(user.len());
    for (index, raw) in user.iter().enumerate() {
        let b = Keybinding::check(raw).map_err(|issue| entry_error(index, &issue.message))?;
        if !b.command.starts_with('-')
            && let Err(e) = resolve_one(&b, platform, KeybindingSource::User)
        {
            return Err(entry_error(index, &reason_of(&e, "invalid chord")));
        }
        out.push(b);
    }
    Ok(out)
}

const DEFAULTS: [(&str, &str); 40] = [
    ("mod+p", "palette.open"),
    ("mod+o", "repo.open"),
    ("mod+shift+o", "repo.clone"),
    ("mod+t", "tab.new"),
    ("mod+w", "tab.close"),
    ("ctrl+tab", "tab.next"),
    ("ctrl+shift+tab", "tab.previous"),
    ("mod+1", "tab.select-1"),
    ("mod+2", "tab.select-2"),
    ("mod+3", "tab.select-3"),
    ("mod+4", "tab.select-4"),
    ("mod+5", "tab.select-5"),
    ("mod+6", "tab.select-6"),
    ("mod+7", "tab.select-7"),
    ("mod+8", "tab.select-8"),
    ("mod+9", "tab.select-last"),
    ("mod+shift+s", "stage.all"),
    ("mod+shift+u", "unstage.all"),
    ("mod+enter", "commit.commit"),
    ("mod+shift+enter", "commit.commit-and-push"),
    ("mod+shift+a", "commit.amend"),
    ("mod+f", "search.open"),
    ("mod+shift+f", "search.commits"),
    ("mod+b", "branch.create"),
    ("mod+l", "remote.pull"),
    ("mod+shift+p", "remote.push"),
    ("mod+shift+l", "remote.fetch"),
    ("mod+z", "undo.last"),
    ("mod+shift+z", "undo.redo"),
    ("mod+,", "settings.open"),
    ("mod+shift+d", "diff.toggle-view"),
    ("mod+shift+h", "history.file"),
    ("mod+shift+b", "blame.toggle"),
    ("mod+shift+t", "stash.push"),
    ("mod+shift+e", "terminal.toggle"),
    ("alt+t", "files.open-terminal"),
    ("alt+o", "files.open-file-manager"),
    ("alt+e", "files.open-editor"),
    ("f5", "repo.refresh"),
    ("escape", "ui.dismiss"),
];

/// GitKraken-style defaults (about 40 of the ~50 shortcuts; `mod` is Ctrl or Cmd). Command ids
/// are the application command names; hosts map the UI-only ones (TS `defaultKeybindings`).
pub fn default_keybindings() -> Vec<Keybinding> {
    DEFAULTS
        .iter()
        .map(|(key, command)| Keybinding::new(*key, *command))
        .collect()
}

#[cfg(test)]
#[path = "keybindings_tests.rs"]
mod tests;
