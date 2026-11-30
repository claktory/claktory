//! Secrets for agents' commands. A bash call names the secrets it needs;
//! the program running the agent resolves them (only those granted to the
//! agent) into variables set in that command's environment alone. Values
//! never reach the model: every tool result, streamed or final, passes
//! through a redactor that hides every value it knows, raw or encoded.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use aho_corasick::{AhoCorasick, MatchKind};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use parking_lot::RwLock;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::stream::BoxFuture;
use crate::types::{AssistantMessage, AssistantPart, Message, ToolResult, ToolResultPart, UserContent, UserPart};

mod codes;
pub use codes::{CodeKind, CodeSeen, OnCode};

/// Values this many bytes long or more are hidden wherever they appear.
pub const MIN_REDACTED: usize = 8;

/// Shorter values from this many bytes are hidden only as a whole word
/// (`bounds`): inside a word or a longer number they'd hide
/// ordinary text. Shorter still, they aren't hidden at all.
pub const MIN_TOKEN: usize = 4;

/// One variable a secret sets for a command.
#[derive(Clone)]
pub struct SecretVariable {
    /// The secret's name: "AWS".
    pub secret: String,
    /// The environment variable: "AWS_SECRET_ACCESS_KEY".
    pub variable: String,
    pub value: Zeroizing<String>,
    /// The value goes in a file (mode 0600, removed when the command ends)
    /// and the variable holds its path, as KUBECONFIG does.
    pub file: bool,
    /// Not secret (an AWS region beside its keys): set like the rest, but
    /// never hidden.
    pub public: bool,
    /// A file's bytes that aren't text (an imported .p12), held as standard
    /// base64 in `value`: the file gets the bytes themselves, and what's
    /// hidden is the bytes' forms. Only ever with `file`.
    pub binary: bool,
}

impl SecretVariable {
    /// The value's bytes: decoded for a binary one.
    pub fn bytes(&self) -> Zeroizing<Vec<u8>> {
        value_bytes(&self.value, self.binary)
    }
}

/// A command's secret variables, writing file values in a private folder.
/// `prepare` runs only before the first file, before creating its 0700 folder.
pub fn command_environment(
    variables: &[SecretVariable],
    dir: &std::path::Path,
    mut prepare: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<Vec<(String, Zeroizing<String>)>> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    let mut environment = Vec::with_capacity(variables.len());
    let mut made = false;
    for (index, variable) in variables.iter().enumerate() {
        if !variable.file {
            environment.push((variable.variable.clone(), variable.value.clone()));
            continue;
        }
        if !made {
            prepare()?;
            #[cfg(unix)]
            std::fs::DirBuilder::new().mode(0o700).create(dir)?;
            #[cfg(windows)]
            crate::windows::private::create_dir(dir)?;
            made = true;
        }
        let safe = !variable.variable.is_empty() && variable.variable.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        let name = if safe { variable.variable.clone() } else { format!("secret-{index}") };
        let path = dir.join(name);
        // Made from the folder it's in, never through a link a command left
        // in place of a folder on the way since it was made.
        #[cfg(unix)]
        let mut file = crate::own_files::OwnFolder::new(dir.parent().unwrap_or(dir)).create_new(&path, 0o600)?;
        #[cfg(windows)]
        let mut file = crate::windows::private::create_new(&path)?;
        file.write_all(&variable.bytes())?;
        environment.push((variable.variable.clone(), Zeroizing::new(path.display().to_string())));
    }
    Ok(environment)
}

/// `value`'s bytes: itself, or for a binary one its base64 decoded (empty
/// if it isn't base64, which the vault never stores).
fn value_bytes(value: &str, binary: bool) -> Zeroizing<Vec<u8>> {
    if binary {
        Zeroizing::new(base64::engine::general_purpose::STANDARD.decode(value.as_bytes()).unwrap_or_default())
    } else {
        Zeroizing::new(value.as_bytes().to_vec())
    }
}

impl fmt::Debug for SecretVariable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretVariable")
            .field("secret", &self.secret)
            .field("variable", &self.variable)
            .field("file", &self.file)
            .finish_non_exhaustive()
    }
}

/// Resolves the secrets a command asks for: given the agent's id and the
/// names, every variable of those secrets, or why not (not granted, the
/// vault is locked…), which the agent reads as the call's error.
pub type Resolve = Arc<dyn Fn(String, Vec<String>) -> BoxFuture<Result<Vec<SecretVariable>, String>> + Send + Sync>;

/// A command that ran with secrets, for the vault's log.
#[derive(Clone, Debug, PartialEq)]
pub struct SecretUse {
    pub agent: String,
    /// The secrets' names, as asked.
    pub secrets: Vec<String>,
    pub command: String,
    /// The background task it runs as ("task-12", the id the agent's tasks
    /// are recorded under), when it does: started in the background, or
    /// moved there. None for a command that ran in the foreground to its end.
    pub task: Option<String>,
    /// When it started, in ms since 1970.
    pub started: u64,
}

/// Hears about each command that ran with secrets, once: a background
/// command when it starts; a foreground one when it ends, or moves to the
/// background (then with its task).
pub type Used = Arc<dyn Fn(SecretUse) + Send + Sync>;

/// Whether what a foreground command with secrets started may run on after
/// it ends, holding the secrets it got: given the agent's id, the secrets'
/// names and the command. False stops the command's process group as it
/// ends.
pub type Outlives = Arc<dyn Fn(&str, &[String], &str) -> bool + Send + Sync>;

/// The most a secret saved from a command's output holds, in bytes.
pub const SAVE_MOST: usize = 64 * 1024;

/// A command's whole output to save as a new secret (bash's `save_as`):
/// its name, its one variable, whether that's a file, and what it's for.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct SaveAs {
    pub name: String,
    pub variable: String,
    #[serde(default)]
    pub file: bool,
    #[serde(default)]
    pub description: String,
}

/// Checks a save before its command runs, so a key made at a service is
/// never lost to a refusal after: given the agent's id, the save and the
/// secrets the command runs with, why not, if it may not.
pub type CheckSave = Arc<dyn Fn(String, SaveAs, Vec<String>) -> BoxFuture<Result<(), String>> + Send + Sync>;

/// Saves the command's whole output (stdout) as the new secret, granted to
/// the agent alone: the record of it (for its History line), or why not,
/// and nothing is kept.
pub type StoreSave = Arc<dyn Fn(String, SaveAs, Vec<String>, Zeroizing<Vec<u8>>) -> BoxFuture<Result<String, String>> + Send + Sync>;

/// Saving a command's output as a secret, from the program running the
/// agent.
#[derive(Clone)]
pub struct Save {
    pub check: CheckSave,
    pub store: StoreSave,
}

/// What an agent's bash needs for secrets, from the program running it.
#[derive(Clone)]
pub struct Secrets {
    /// The agent's id, given to `resolve`.
    pub agent: String,
    pub resolve: Resolve,
    pub used: Used,
    /// Hides values in what the agent sees.
    pub redaction: Redaction,
    /// The program, and its arguments, that a command with secrets writes
    /// its log through, so the log holds no value: one that runs
    /// `filter_main`. Empty: such logs hold what the command printed.
    pub filter: Vec<std::ffi::OsString>,
    /// Saving a command's output as a secret (bash's `save_as`); None
    /// where it can't be.
    pub save: Option<Save>,
    /// None: what its commands start may always run on.
    pub outlives: Option<Outlives>,
}

/// Hides secret values in text: each value of `MIN_TOKEN` to `MIN_REDACTED`
/// bytes as it is, only where it stands as a word of its own; each longer
/// one wherever it appears, raw, line by line (PEM keys), in base64 (standard and URL-safe, at
/// each of the 3 alignments it can have inside longer data, without
/// padding), hex (lower and upper case), percent-encoded and JSON-escaped,
/// becomes "[secret AWS/AWS_SECRET_ACCESS_KEY]". Forms of `LONG` bytes or
/// more (a large file's) are found by their pieces instead: each whole piece
/// of one, `PIECE` bytes at each multiple of it, in a part at least
/// 2 × `PIECE` long; the whole form too.
#[derive(Clone, Default)]
pub struct Redactor {
    /// What it was built from, so it can be extended (`with`): each value's
    /// label, bytes, and whether they're text.
    values: Arc<Vec<Hidden>>,
    /// The short forms; None when there are none.
    automaton: Option<AhoCorasick>,
    /// Each pattern's replacement.
    replacements: Arc<Vec<Arc<str>>>,
    /// The values hidden only as a word of their own; None when there are
    /// none. Every match is looked at, overlapping ones too, since one
    /// that isn't a word may hide one that is.
    tokens: Option<AhoCorasick>,
    /// Each token's replacement.
    token_replacements: Arc<Vec<Arc<str>>>,
    /// The same patterns, to tell whether the end of a stream could still
    /// become one (`undecided`).
    prefixes: Option<Arc<aho_corasick::nfa::contiguous::NFA>>,
    /// The long forms.
    pieces: Arc<Pieces>,
    /// The long forms with no piece to index them by.
    plain: Arc<Plain>,
    /// The longest pattern, in bytes.
    longest: usize,
    /// Whether some values it should hide couldn't be read (the vault is
    /// locked), so finding nothing doesn't mean there's nothing.
    partial: bool,
    /// Some value holds a bracket, so a label beside text could rebuild it
    /// ("[secret A/B]" then "x…" makes "]x…"): what it hides is checked
    /// again (`RECHECKS`).
    recheck: bool,
    /// Whether it hides every code in one of Claktory's shapes (`codes`).
    shapes: bool,
    /// The live codes it hides wherever they appear, as values are.
    codes: Arc<Vec<(CodeKind, Zeroizing<String>)>>,
    /// Which code each live code's replacement stands for, by where the
    /// replacement is kept: each live code has one of its own.
    code_marks: Arc<hashbrown::HashMap<usize, usize>>,
    /// What it tells of each code it hides.
    on_code: Option<OnCode>,
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redactor")
            .field("values", &self.values.len())
            .field("patterns", &self.replacements.len())
            .field("long", &self.pieces.forms.len())
            .field("plain", &self.plain.forms.len())
            .field("partial", &self.partial)
            .field("shapes", &self.shapes)
            .field("codes", &self.codes.len())
            .finish()
    }
}

/// Forms at least this long aren't patterns of the automaton, whose size
/// grows with every byte of every pattern (a 1 MB file's forms took GBs and
/// tens of seconds to build): they're found by their pieces.
const LONG: usize = 4096;

/// A long form is indexed by its pieces this long, at each multiple of it,
/// so any part of it at least 2 × PIECE − 1 long holds a whole one.
const PIECE: usize = 32;

/// Pieces with fewer different bytes than this (zeros, "AAAA…") aren't
/// indexed: they'd hide the same bytes anywhere.
const PLAIN: usize = 8;

/// The rolling hash's base.
const BASE: u64 = 0x0100_0000_01b3;

/// A piece's hash: the polynomial of its bytes (each + 1) in `BASE`.
fn piece_hash(piece: &[u8]) -> u64 {
    piece.iter().fold(0u64, |hash, &byte| hash.wrapping_mul(BASE).wrapping_add(u64::from(byte) + 1))
}

/// The forms of `LONG` bytes or more, and an index of their pieces.
#[derive(Default)]
struct Pieces {
    forms: Vec<(Zeroizing<Vec<u8>>, Arc<str>)>,
    /// (the piece's hash, its form, its offset in it), sorted.
    index: Vec<(u64, u32, u32)>,
}

/// A stretch of text to hide.
struct Span<'r> {
    start: usize,
    end: usize,
    replacement: &'r str,
    /// A long form's part that stops inside the form: the form, how far
    /// into it the part goes, and where in the text the part ends (its
    /// `end` is the text's).
    follow: Option<Follow>,
    /// The code it hides, when it's one.
    code: Option<CodeSeen>,
}

/// Where a long form's part stopped inside the form (`Span::follow`).
#[derive(Clone, Copy)]
struct Follow {
    form: u32,
    to: usize,
    at: usize,
}

impl Pieces {
    /// Indexes `form`, or gives it back when every piece of it is plain.
    fn add(&mut self, form: Zeroizing<Vec<u8>>, replacement: Arc<str>) -> Option<(Zeroizing<Vec<u8>>, Arc<str>)> {
        let id = self.forms.len() as u32;
        let before = self.index.len();
        for offset in (0..=form.len() - PIECE).step_by(PIECE) {
            let piece = &form[offset..offset + PIECE];
            let mut seen = [false; 256];
            let distinct = piece.iter().filter(|&&byte| !std::mem::replace(&mut seen[usize::from(byte)], true)).count();
            if distinct >= PLAIN {
                self.index.push((piece_hash(piece), id, offset as u32));
            }
        }
        if self.index.len() == before {
            return Some((form, replacement));
        }
        self.forms.push((form, replacement));
        None
    }

    fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }

    /// Each stretch of `bytes` that's part of a long form and holds one of
    /// its indexed pieces, as long as it goes a whole piece at a time (the
    /// form's last, shorter one whole too), so where it stops says nothing
    /// of whether the text's next byte is the form's. A part that stops
    /// inside the form hides the rest of the text, and one that starts
    /// inside it all of the text before: anything shorter would end where
    /// the part does, a piece further when the text's next bytes complete
    /// one. Unless it's inside a whole form found there (a multi-line
    /// value's other forms match its first line, say).
    fn runs<'r>(&'r self, bytes: &[u8]) -> Vec<Span<'r>> {
        let mut found: Vec<(Span<'r>, bool, bool)> = Vec::new();
        if self.forms.is_empty() || bytes.len() < PIECE {
            return Vec::new();
        }
        let power = (1..PIECE).fold(1u64, |power, _| power.wrapping_mul(BASE));
        let mut hash = piece_hash(&bytes[..PIECE]);
        // The run being read through, and its form: that form's pieces in
        // it are the same run.
        let mut current: Option<(usize, u32)> = None;
        for at in 0..=bytes.len() - PIECE {
            if at > 0 {
                let gone = (u64::from(bytes[at - 1]) + 1).wrapping_mul(power);
                hash = hash.wrapping_sub(gone).wrapping_mul(BASE).wrapping_add(u64::from(bytes[at + PIECE - 1]) + 1);
            }
            let first = self.index.partition_point(|entry| entry.0 < hash);
            let mut best: Option<((Span<'r>, bool, bool), u32)> = None;
            for &(_, id, offset) in self.index[first..].iter().take_while(|entry| entry.0 == hash) {
                if current.is_some_and(|(end, form)| at < end && form == id) {
                    continue;
                }
                let (form, replacement) = &self.forms[id as usize];
                let offset = offset as usize;
                if form[offset..offset + PIECE] != bytes[at..at + PIECE] {
                    continue;
                }
                let (mut start, mut from) = (at, offset);
                while from >= PIECE && start >= PIECE && bytes[start - PIECE..start] == form[from - PIECE..from] {
                    start -= PIECE;
                    from -= PIECE;
                }
                let (mut end, mut to) = (at + PIECE, offset + PIECE);
                let next = |to: usize| (form.len() - to).min(PIECE);
                while to < form.len() && end + next(to) <= bytes.len() && bytes[end..end + next(to)] == form[to..to + next(to)] {
                    end += next(to);
                    to += next(to);
                }
                let follow = (to < form.len()).then_some(Follow { form: id, to, at: end });
                let span = Span { start, end, replacement, follow, code: None };
                if best.as_ref().is_none_or(|((best, _, _), _)| end - start > best.end - best.start) {
                    best = Some(((span, from == 0, to == form.len()), id));
                }
            }
            if let Some((run, id)) = best {
                if current.is_none_or(|(end, _)| run.0.end > end) {
                    current = Some((run.0.end, id));
                }
                found.push(run);
            }
        }
        let whole: Vec<(usize, usize)> =
            found.iter().filter(|(_, starts, ends)| *starts && *ends).map(|(span, _, _)| (span.start, span.end)).collect();
        found
            .into_iter()
            .filter(|(span, starts, ends)| {
                (*starts && *ends) || !whole.iter().any(|&(start, end)| start <= span.start && span.end <= end)
            })
            .map(|(mut span, starts, ends)| {
                if !starts {
                    span.start = 0;
                }
                if !ends {
                    span.end = bytes.len();
                }
                span
            })
            .collect()
    }

    /// Whether `bytes` is, whole, part of a long form.
    fn covers(&self, bytes: &[u8]) -> bool {
        self.runs(bytes).iter().any(|run| run.start == 0 && run.end == bytes.len())
    }
}

/// The long forms with no piece worth indexing (a run of one byte,
/// "abab…"): each found whole by a substring search that reads the text
/// once, never a pattern of the automaton, which took minutes and tens of
/// MB to build for one 64 KiB run of a byte.
#[derive(Default)]
struct Plain {
    forms: Vec<PlainForm>,
}

struct PlainForm {
    form: Zeroizing<Vec<u8>>,
    replacement: Arc<str>,
    /// Hidden only where it stands as a word of its own, as a short value.
    word: bool,
    /// For each of its beginnings, the length of the longest shorter one
    /// that also ends it (Knuth–Morris–Pratt), to find how much of the end
    /// of a stream could still become it.
    borders: Zeroizing<Vec<u32>>,
}

impl Plain {
    fn add(&mut self, form: Zeroizing<Vec<u8>>, replacement: Arc<str>, word: bool) {
        let mut borders = Zeroizing::new(vec![0_u32; form.len()]);
        let mut length = 0_usize;
        for at in 1..form.len() {
            while length > 0 && form[at] != form[length] {
                length = borders[length - 1] as usize;
            }
            if form[at] == form[length] {
                length += 1;
            }
            borders[at] = u32::try_from(length).unwrap_or(0);
        }
        self.forms.push(PlainForm { form, replacement, word, borders });
    }

    fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }

    fn longest(&self) -> usize {
        self.forms.iter().map(|form| form.form.len()).max().unwrap_or(0)
    }

    /// Each whole form in `bytes` (a word's only as a word of its own;
    /// `before` is the byte just before `bytes`).
    fn spans<'r>(&'r self, bytes: &[u8], before: Option<u8>) -> Vec<Span<'r>> {
        let mut spans = Vec::new();
        for plain in &self.forms {
            for start in memchr::memmem::find_iter(bytes, plain.form.as_slice()) {
                let end = start + plain.form.len();
                let ahead = if start == 0 { before } else { Some(bytes[start - 1]) };
                if plain.word && !(bounds(ahead) && bounds(bytes.get(end).copied())) {
                    continue;
                }
                spans.push(Span { start, end, replacement: &plain.replacement, follow: None, code: None });
            }
        }
        spans
    }

    /// Where the end of `bytes` could still become one of the forms: the
    /// start of the longest end that's one's beginning, or `bytes.len()`.
    fn undecided(&self, bytes: &[u8]) -> usize {
        let mut held = bytes.len();
        for plain in &self.forms {
            let form = plain.form.as_slice();
            // At most one byte short of it: a whole one is found, not held.
            let from = bytes.len().saturating_sub(form.len().saturating_sub(1));
            let mut length = 0_usize;
            for &byte in &bytes[from..] {
                while length > 0 && form[length] != byte {
                    length = plain.borders[length - 1] as usize;
                }
                if form[length] == byte {
                    length += 1;
                }
            }
            held = held.min(bytes.len() - length);
        }
        held
    }
}

impl Redactor {
    /// Hides every value of `variables`. Build it from every value there is,
    /// not only those an agent was given, so a value it found some other way
    /// is hidden too.
    pub fn new(variables: &[SecretVariable]) -> Redactor {
        Redactor::build(variables.iter().filter(|variable| !variable.public).map(entry).collect())
    }

    /// This redactor, also hiding `variables`: itself when it hides them
    /// already.
    pub fn with(&self, variables: &[SecretVariable]) -> Redactor {
        let new: Vec<_> = variables
            .iter()
            .filter(|variable| !variable.public)
            .map(entry)
            .filter(|new| !self.values.iter().any(|known| known.0 == new.0 && known.2 == new.2 && *known.1 == *new.1))
            .collect();
        if new.is_empty() {
            return self.clone();
        }
        let mut values = (*self.values).clone();
        values.extend(new);
        self.rebuilt(values, self.codes.clone())
    }

    /// This redactor with the values of `secrets` (by name) first, so a
    /// value two secrets share is named after the one the reader was given,
    /// never one it wasn't: itself when no value of theirs is also an
    /// earlier secret's.
    pub fn naming_first(&self, secrets: &std::collections::BTreeSet<String>) -> Redactor {
        let mine = |label: &str| label.rsplit_once('/').is_some_and(|(secret, _)| secrets.contains(secret));
        let shadowed = self.values.iter().enumerate().any(|(at, (label, value, _))| {
            mine(label) && self.values[..at].iter().any(|(earlier, other, _)| !mine(earlier) && other.trim_ascii() == value.trim_ascii())
        });
        if !shadowed {
            return self.clone();
        }
        let (first, rest): (Vec<Hidden>, Vec<Hidden>) = self.values.iter().cloned().partition(|(label, _, _)| mine(label));
        self.rebuilt(first.into_iter().chain(rest).collect(), self.codes.clone())
    }

    /// This redactor, also hiding every code in one of the shapes Claktory
    /// makes them in (`codes`), and `live`, the codes of this Claktory that
    /// still work, wherever they appear, in every form a value is hidden
    /// in, instead of the live codes it hid before. Each shows as what
    /// its kind says (`CodeKind::hidden`).
    pub fn with_codes(&self, live: &[(CodeKind, Zeroizing<String>)]) -> Redactor {
        let live: Vec<_> = live.iter().filter(|(_, code)| code.trim().len() >= MIN_REDACTED).cloned().collect();
        Redactor { shapes: true, ..self.rebuilt((*self.values).clone(), Arc::new(live)) }
    }

    /// This redactor, telling `hook` of each code it hides (`with_codes`),
    /// as it hides it.
    pub fn on_code(self, hook: OnCode) -> Redactor {
        Redactor { on_code: Some(hook), ..self }
    }

    /// Built again from `values` and `codes`, as it is otherwise.
    fn rebuilt(&self, values: Vec<Hidden>, codes: Arc<Vec<(CodeKind, Zeroizing<String>)>>) -> Redactor {
        Redactor {
            partial: self.partial,
            shapes: self.shapes,
            on_code: self.on_code.clone(),
            ..Redactor::build_with(values, codes, Search::Automaton)
        }
    }

    /// This redactor, known to lack some values it should hide.
    pub fn partial(self) -> Redactor {
        Redactor { partial: true, ..self }
    }

    /// Whether it lacks some values it should hide (`partial`).
    pub fn is_partial(&self) -> bool {
        self.partial
    }

    fn build(values: Vec<Hidden>) -> Redactor {
        Redactor::build_with(values, Arc::default(), Search::Automaton)
    }

    /// `build`, finding the shorter forms with `search`. When the automaton
    /// can't be built, each form is searched for on its own instead: slower,
    /// never hiding less.
    fn build_with(values: Vec<Hidden>, codes: Arc<Vec<(CodeKind, Zeroizing<String>)>>, search: Search) -> Redactor {
        let mut short: Vec<(Zeroizing<Vec<u8>>, Arc<str>)> = Vec::new();
        let mut tokens: Vec<(Zeroizing<Vec<u8>>, Arc<str>)> = Vec::new();
        let mut pieces = Pieces::default();
        let mut plain = Plain::default();
        let mut seen = hashbrown::HashSet::new();
        for (label, value, text) in &values {
            let replacement: Arc<str> = format!("[secret {label}]").into();
            if *text {
                for base in [value.as_slice(), value.trim_ascii()] {
                    if (MIN_TOKEN..MIN_REDACTED).contains(&base.len()) && seen.insert(base.to_vec()) {
                        tokens.push((Zeroizing::new(base.to_vec()), replacement.clone()));
                    }
                }
            }
            // A structured value's secret-looking fields are hidden alone
            // too, each in every form.
            let fields = if *text { fields(value) } else { Vec::new() };
            let every = forms(value, *text).into_iter().chain(fields.iter().flat_map(|field| forms(field, true)));
            for form in every {
                if form.len() < MIN_REDACTED || !seen.insert(form.to_vec()) {
                    continue;
                }
                if form.len() < LONG {
                    short.push((form, replacement.clone()));
                } else if let Some((form, replacement)) = pieces.add(form, replacement.clone()) {
                    plain.add(form, replacement, false);
                }
            }
            // A PEM key's body joined into one line, by its pieces, so it's
            // found however it's wrapped (any line of 2 × PIECE or more).
            if *text {
                let bodies = std::iter::once(value.as_slice()).chain(fields.iter().map(|field| field.as_slice())).flat_map(pem_bodies);
                for body in bodies {
                    if !seen.insert(body.to_vec()) {
                        continue;
                    }
                    if body.len() < 2 * PIECE {
                        if body.len() >= MIN_REDACTED {
                            short.push((body, replacement.clone()));
                        }
                    } else if let Some((body, replacement)) = pieces.add(body, replacement.clone()) {
                        plain.add(body, replacement, false);
                    }
                }
            }
        }
        // Each live code with a replacement of its own, so what's found
        // says which it was.
        let mut code_marks = hashbrown::HashMap::new();
        for (at, (kind, code)) in codes.iter().enumerate() {
            let replacement: Arc<str> = kind.hidden().into();
            for form in forms(code.as_bytes(), true) {
                if form.len() < MIN_REDACTED || !seen.insert(form.to_vec()) {
                    continue;
                }
                code_marks.insert(replacement.as_ptr() as usize, at);
                if form.len() < LONG {
                    short.push((form, replacement.clone()));
                } else if let Some((form, replacement)) = pieces.add(form, replacement.clone()) {
                    plain.add(form, replacement, false);
                }
            }
        }
        // `seen` held copies of the patterns: wipe them too.
        for mut copy in seen.drain() {
            zeroize::Zeroize::zeroize(&mut copy);
        }
        pieces.index.sort_unstable();
        // What the pieces find whole anyway (a long value's lines) needn't
        // be a pattern too.
        if !pieces.is_empty() {
            short.retain(|(form, _)| form.len() < 2 * PIECE - 1 || !pieces.covers(form));
        }
        let (patterns, replacements): (Vec<Zeroizing<Vec<u8>>>, Vec<Arc<str>>) = short.into_iter().unzip();
        let (token_patterns, token_replacements): (Vec<Zeroizing<Vec<u8>>>, Vec<Arc<str>>) = tokens.into_iter().unzip();
        let longest = patterns.iter().chain(&token_patterns).map(|pattern| pattern.len()).max().unwrap_or(0);
        let built = |kind: MatchKind, patterns: &[Zeroizing<Vec<u8>>]| -> Option<AhoCorasick> {
            if patterns.is_empty() {
                return None;
            }
            let built = match search {
                Search::Automaton => AhoCorasick::builder().match_kind(kind).build(patterns.iter().map(|pattern| pattern.as_slice())),
                #[cfg(test)]
                Search::EachForm => return None,
            };
            built.inspect_err(|error| tracing::error!(%error, "could not build the secrets redactor; searching for each value instead")).ok()
        };
        // Every match, overlapping ones too: two values that overlap in the
        // text are hidden as one stretch, never the one found first alone.
        let automaton = built(MatchKind::Standard, &patterns);
        if automaton.is_none() {
            for (pattern, replacement) in patterns.iter().zip(&replacements) {
                plain.add(pattern.clone(), replacement.clone(), false);
            }
        }
        let token_automaton = built(MatchKind::Standard, &token_patterns);
        if token_automaton.is_none() {
            for (pattern, replacement) in token_patterns.iter().zip(&token_replacements) {
                plain.add(pattern.clone(), replacement.clone(), true);
            }
        }
        // A stream holds back a token at its end too: what follows decides
        // whether it's a word of its own.
        let prefixes = if patterns.is_empty() && token_patterns.is_empty() {
            None
        } else {
            aho_corasick::nfa::contiguous::NFA::new(patterns.iter().chain(&token_patterns).map(|pattern| pattern.as_slice())).ok().map(Arc::new)
        };
        let recheck = values.iter().any(|(_, value, _)| value.iter().any(|byte| matches!(byte, b'[' | b']')));
        Redactor {
            values: Arc::new(values),
            automaton,
            replacements: Arc::new(replacements),
            tokens: token_automaton,
            token_replacements: Arc::new(token_replacements),
            prefixes,
            pieces: Arc::new(pieces),
            plain: Arc::new(plain),
            longest,
            partial: false,
            recheck,
            shapes: false,
            codes,
            code_marks: Arc::new(code_marks),
            on_code: None,
        }
    }

    /// Where the end of `bytes` could still turn into a value it hides,
    /// once more comes: the start of the longest end that's the beginning of
    /// one of its patterns, or `bytes.len()` when there's none. A stream
    /// holds back only that, and with long forms its last 2 × `PIECE`
    /// bytes, which could be the start of one.
    fn undecided(&self, bytes: &[u8]) -> usize {
        use aho_corasick::Anchored;
        use aho_corasick::automaton::Automaton;
        let mut held = if self.pieces.is_empty() { bytes.len() } else { bytes.len().saturating_sub(2 * PIECE) };
        if self.shapes {
            held = held.min(codes::undecided(bytes));
        }
        if !self.plain.is_empty() {
            held = held.min(self.plain.undecided(bytes));
        }
        let Some(prefixes) = &self.prefixes else {
            // Without it, hold back as much as the longest could need.
            return if self.longest == 0 { held } else { held.min(bytes.len().saturating_sub(self.longest.saturating_sub(1))) };
        };
        let Ok(start) = prefixes.start_state(Anchored::Yes) else {
            return held.min(bytes.len().saturating_sub(self.longest.saturating_sub(1)));
        };
        let earliest = bytes.len().saturating_sub(self.longest.saturating_sub(1));
        (earliest..bytes.len())
            .find(|&from| {
                let mut state = start;
                bytes[from..].iter().all(|&byte| {
                    state = prefixes.next_state(Anchored::Yes, state, byte);
                    !prefixes.is_dead(state)
                })
            })
            .unwrap_or(bytes.len())
            .min(held)
    }

    /// Whether it hides anything.
    pub fn is_empty(&self) -> bool {
        self.automaton.is_none() && self.tokens.is_none() && self.pieces.is_empty() && self.plain.is_empty() && !self.shapes
    }

    /// What to hide in `bytes`, in order and apart. `text`: `bytes` is
    /// UTF-8, and each stretch is widened to whole characters. `before`:
    /// the byte just before `bytes`, when they go on from earlier ones.
    fn spans(&self, bytes: &[u8], text: bool, before: Option<u8>) -> Vec<Span<'_>> {
        let mut spans: Vec<Span<'_>> = match &self.automaton {
            Some(automaton) => automaton
                .find_overlapping_iter(bytes)
                .map(|found| Span {
                    start: found.start(),
                    end: found.end(),
                    replacement: &self.replacements[found.pattern().as_usize()],
                    follow: None,
                    code: None,
                })
                .collect(),
            None => Vec::new(),
        };
        spans.extend(self.plain.spans(bytes, before));
        if let Some(tokens) = &self.tokens {
            for found in tokens.find_overlapping_iter(bytes) {
                let (start, end) = (found.start(), found.end());
                let ahead = if start == 0 { before } else { Some(bytes[start - 1]) };
                if bounds(ahead) && bounds(bytes.get(end).copied()) {
                    spans.push(Span {
                        start,
                        end,
                        replacement: &self.token_replacements[found.pattern().as_usize()],
                        follow: None,
                        code: None,
                    });
                }
            }
        }
        // A long form's part that stops inside it, where the text goes on
        // otherwise, within a whole value found there (a PEM body's line
        // inside the body joined, say), hides only that value.
        let mut runs = self.pieces.runs(bytes);
        for run in &mut runs {
            if let Some(follow) = run.follow
                && follow.at < bytes.len()
                && spans.iter().any(|whole| whole.start <= run.start && follow.at <= whole.end)
            {
                run.end = follow.at;
                run.follow = None;
            }
        }
        spans.extend(runs);
        for span in &mut spans {
            if let Some(&at) = self.code_marks.get(&(span.replacement.as_ptr() as usize)) {
                let (kind, code) = &self.codes[at];
                span.code = Some(CodeSeen { kind: *kind, token: code.clone() });
            }
        }
        if self.shapes {
            spans.extend(codes::find(bytes).into_iter().map(|found| Span {
                start: found.start,
                end: found.end,
                replacement: found.kind.hidden(),
                follow: None,
                code: found.token.map(|token| CodeSeen { kind: found.kind, token }),
            }));
        }
        if text {
            for span in &mut spans {
                while span.start > 0 && bytes[span.start] & 0xC0 == 0x80 {
                    span.start -= 1;
                }
                while span.end < bytes.len() && bytes[span.end] & 0xC0 == 0x80 {
                    span.end += 1;
                }
            }
        }
        spans.sort_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
        let mut merged: Vec<Span<'_>> = Vec::with_capacity(spans.len());
        for span in spans {
            match merged.last_mut() {
                Some(last) if span.start < last.end => {
                    if last.code.is_none() {
                        last.code = span.code;
                    }
                    if span.end > last.end {
                        last.end = span.end;
                        last.follow = span.follow;
                    } else if span.end == last.end {
                        // The form the text went furthest in is the one
                        // that may go on.
                        last.follow = match (last.follow, span.follow) {
                            (Some(kept), Some(found)) if found.at > kept.at => Some(found),
                            (kept, found) => kept.or(found),
                        };
                    }
                }
                _ => merged.push(span),
            }
        }
        merged
    }

    /// `text` with every value hidden; borrowed when there was none. When a
    /// label and the text beside it make a value again, that's hidden too,
    /// and when that keeps happening (a value holding its own label), none
    /// of the text shows.
    pub fn redact<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.redact_with(text, false)
    }

    /// As `redact`, keeping `text`'s lines where they were: a value that
    /// spanned lines leaves as many line breaks after its label, so every
    /// line after it keeps its number (a file read with line numbers).
    pub fn redact_keeping_lines<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.redact_with(text, true)
    }

    fn redact_with<'a>(&self, text: &'a str, lines: bool) -> Cow<'a, str> {
        let first = self.redact_once(text, lines);
        let Cow::Owned(mut out) = first else { return first };
        if !self.recheck {
            return Cow::Owned(out);
        }
        for _ in 0..RECHECKS {
            match self.redact_once(&out, lines) {
                Cow::Borrowed(_) => return Cow::Owned(out),
                Cow::Owned(again) => out = again,
            }
        }
        let breaks = if lines { "\n".repeat(line_breaks(text)) } else { String::new() };
        Cow::Owned(format!("{UNSETTLED}{breaks}"))
    }

    fn redact_once<'a>(&self, text: &'a str, lines: bool) -> Cow<'a, str> {
        if self.is_empty() {
            return Cow::Borrowed(text);
        }
        let spans = self.spans(text.as_bytes(), true, None);
        if spans.is_empty() {
            return Cow::Borrowed(text);
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for mut span in spans {
            self.tell(&mut span);
            out.push_str(&text[last..span.start]);
            out.push_str(span.replacement);
            if lines {
                out.extend(std::iter::repeat_n('\n', line_breaks(&text[span.start..span.end])));
            }
            last = span.end;
        }
        out.push_str(&text[last..]);
        Cow::Owned(out)
    }

    /// `bytes` with every value hidden; borrowed when there was none.
    /// Checked again as `redact` is.
    pub fn redact_bytes<'a>(&self, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        let first = self.redact_bytes_once(bytes);
        let Cow::Owned(mut out) = first else { return first };
        if !self.recheck {
            return Cow::Owned(out);
        }
        for _ in 0..RECHECKS {
            match self.redact_bytes_once(&out) {
                Cow::Borrowed(_) => return Cow::Owned(out),
                Cow::Owned(again) => out = again,
            }
        }
        Cow::Owned(UNSETTLED.as_bytes().to_vec())
    }

    fn redact_bytes_once<'a>(&self, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        if self.is_empty() {
            return Cow::Borrowed(bytes);
        }
        let spans = self.spans(bytes, false, None);
        if spans.is_empty() {
            return Cow::Borrowed(bytes);
        }
        let mut out = Vec::with_capacity(bytes.len());
        let mut last = 0;
        for mut span in spans {
            self.tell(&mut span);
            out.extend_from_slice(&bytes[last..span.start]);
            out.extend_from_slice(span.replacement.as_bytes());
            last = span.end;
        }
        out.extend_from_slice(&bytes[last..]);
        Cow::Owned(out)
    }

    /// Tells the hook (`on_code`) of the code `span` hides, if it hides one.
    fn tell(&self, span: &mut Span<'_>) {
        if let (Some(hook), Some(code)) = (&self.on_code, span.code.take()) {
            hook(code);
        }
    }

    /// The text parts of a tool result, and every string in its details.
    pub fn redact_result(&self, result: &mut ToolResult) {
        if self.is_empty() {
            return;
        }
        for part in &mut result.content {
            if let ToolResultPart::Text { text } = part
                && let Cow::Owned(redacted) = self.redact(text)
            {
                *text = redacted;
            }
        }
        self.redact_value(&mut result.details);
    }

    /// Every string in a JSON value.
    pub fn redact_value(&self, value: &mut Value) {
        self.hide_value(value);
    }

    /// Every text in a message, tool calls' arguments and tool results'
    /// details included, but never a thinking block: its signature binds its
    /// bytes, and a provider refuses one changed. Whether anything was hidden.
    pub fn redact_message(&self, message: &mut Message) -> bool {
        if self.is_empty() {
            return false;
        }
        match message {
            Message::User(user) => match &mut user.content {
                UserContent::Text(text) => self.hide(text),
                UserContent::Parts(parts) => parts.iter_mut().fold(false, |hid, part| match part {
                    UserPart::Text { text } => self.hide(text) | hid,
                    UserPart::Image { .. } => hid,
                }),
            },
            Message::Assistant(reply) => self.redact_reply(reply),
            Message::ToolResult(result) => {
                let texts = result.content.iter_mut().fold(false, |hid, part| match part {
                    ToolResultPart::Text { text } => self.hide(text) | hid,
                    ToolResultPart::Image { .. } => hid,
                });
                self.hide_value(&mut result.details) | texts
            }
            Message::System(system) => self.hide(&mut system.text),
        }
    }

    /// A model's reply with its text and its tool calls' arguments hidden,
    /// its thinking as it was. Whether anything was hidden.
    pub fn redact_reply(&self, reply: &mut AssistantMessage) -> bool {
        if self.is_empty() {
            return false;
        }
        let parts = reply.content.iter_mut().fold(false, |hid, part| match part {
            AssistantPart::Text { text, .. } => self.hide(text) | hid,
            AssistantPart::ToolCall { arguments, .. } => self.hide_value(arguments) | hid,
            AssistantPart::Thinking { .. } => hid,
        });
        match &mut reply.error_message {
            Some(error) => self.hide(error) | parts,
            None => parts,
        }
    }

    fn hide(&self, text: &mut String) -> bool {
        match self.redact(text) {
            Cow::Owned(hidden) => {
                *text = hidden;
                true
            }
            Cow::Borrowed(_) => false,
        }
    }

    fn hide_value(&self, value: &mut Value) -> bool {
        match value {
            Value::String(text) => self.hide(text),
            Value::Array(items) => items.iter_mut().fold(false, |hid, item| self.hide_value(item) | hid),
            Value::Object(fields) => fields.values_mut().fold(false, |hid, field| self.hide_value(field) | hid),
            _ => false,
        }
    }

    /// How much a text cut short for good loses at its end, in bytes: as
    /// long as the longest form a value takes, rounded up, whatever the
    /// text. So what's left ends in no piece of a value, and how much went
    /// says nothing of which values start where it was cut.
    pub fn cut_loss(&self) -> usize {
        // A long form's run that may go on holds its last two pieces and
        // what follows, short of a third.
        let held = if self.pieces.is_empty() { 0 } else { 3 * PIECE };
        if self.is_empty() { 0 } else { self.longest().saturating_sub(1).max(held).div_ceil(CUT_STEP) * CUT_STEP }
    }

    /// `text`, cut short for good at its end (a reader stopped there):
    /// whole values hidden, then its last `cut_loss` bytes left out. What
    /// shows, and how many characters were left out.
    pub fn cut_end(&self, text: &str) -> (String, usize) {
        let hidden = self.redact(text);
        let keep = char_floor(&hidden, hidden.len().saturating_sub(self.cut_loss()));
        (hidden[..keep].to_owned(), hidden[keep..].chars().count())
    }

    /// The longest form of a value it hides, in bytes: a stream holds back
    /// one less, so a value split across chunks is still caught.
    pub fn longest(&self) -> usize {
        let longest = self.longest.max(self.plain.longest());
        if self.pieces.is_empty() { longest } else { longest.max(2 * PIECE) }
    }

    /// The start of `text`, at most `length`, with its values hidden first,
    /// so a value across the cut shows no piece of itself. A cut never
    /// falls inside a "[secret …]" label: the label goes whole or not at all.
    pub fn quote(&self, text: &str, length: Length) -> Quoted {
        let hidden = self.redact(text);
        let end = length.head(&hidden);
        if end == hidden.len() {
            return Quoted { text: hidden.into_owned(), cut: false };
        }
        let end = self.label_across(&hidden, end).map_or(end, |(start, _)| start);
        Quoted { text: hidden[..end].to_owned(), cut: true }
    }

    /// The end of `text`, at most `length`, as `quote` keeps its start.
    pub fn quote_end(&self, text: &str, length: Length) -> Quoted {
        let hidden = self.redact(text);
        let start = length.tail(&hidden);
        if start == 0 {
            return Quoted { text: hidden.into_owned(), cut: false };
        }
        let start = self.label_across(&hidden, start).map_or(start, |(_, end)| end);
        Quoted { text: hidden[start..].to_owned(), cut: true }
    }

    /// As `quote_end`, for a text whose start was cut off before it got
    /// here, maybe inside a value, whose piece then can't be recognized: the
    /// text's first `longest()` bytes go once it's hidden, wherever they end.
    /// `cut` says whether `length` cut it, rather than only that skip.
    pub fn quote_end_of_cut(&self, text: &str, length: Length) -> Quoted {
        let hidden = self.redact(text);
        let mut skip = self.longest().min(hidden.len());
        while !hidden.is_char_boundary(skip) {
            skip += 1;
        }
        let skip = self.label_across(&hidden, skip).map_or(skip, |(_, end)| end);
        let tail = length.tail(&hidden);
        if tail <= skip {
            return Quoted { text: hidden[skip..].to_owned(), cut: false };
        }
        let start = self.label_across(&hidden, tail).map_or(tail, |(_, end)| end);
        Quoted { text: hidden[start..].to_owned(), cut: true }
    }

    /// The "[secret …]" label that starts before byte `at` of `text` and
    /// ends after it, as its start and end. A label it didn't write (one
    /// hidden earlier) ends at the first "]".
    fn label_across(&self, text: &str, at: usize) -> Option<(usize, usize)> {
        let labels: Vec<String> =
            self.values.iter().map(|(label, ..)| format!("[secret {label}]")).chain(std::iter::once(UNSETTLED.to_owned())).collect();
        let reach = labels.iter().map(String::len).max().unwrap_or_default().max(UNSETTLED.len());
        let mut window = at.saturating_sub(reach);
        while !text.is_char_boundary(window) {
            window -= 1;
        }
        let starts = text[window..].match_indices("[secret").map(|(offset, _)| window + offset).take_while(|start| *start < at);
        for start in starts {
            let rest = &text[start..];
            let end = labels
                .iter()
                .filter(|label| rest.starts_with(label.as_str()))
                .map(String::len)
                .max()
                .or_else(|| rest.find(']').map(|close| close + 1))
                .map_or(text.len(), |length| start + length);
            if end > at {
                return Some((start, end));
            }
        }
        None
    }
}

/// How many line breaks `text` holds: "\r\n", "\r" and "\n" each one.
fn line_breaks(text: &str) -> usize {
    text.matches('\n').count() + text.match_indices('\r').filter(|(at, _)| text.as_bytes().get(at + 1) != Some(&b'\n')).count()
}

/// How much of a text to keep (`Redactor::quote`).
#[derive(Clone, Copy, Debug)]
pub enum Length {
    Chars(usize),
    /// Bytes, cut where a character starts.
    Bytes(usize),
    /// UTF-16 code units, as models count them.
    Utf16(usize),
}

impl Length {
    /// Where `text`'s start of this length ends, in bytes.
    fn head(self, text: &str) -> usize {
        match self {
            Length::Chars(chars) => text.char_indices().nth(chars).map_or(text.len(), |(index, _)| index),
            Length::Bytes(bytes) => text.floor_char_boundary(bytes),
            Length::Utf16(units) => crate::text::utf16_head(text, units).len(),
        }
    }

    /// Where `text`'s end of this length starts, in bytes.
    fn tail(self, text: &str) -> usize {
        match self {
            Length::Chars(0) => text.len(),
            Length::Bytes(bytes) => text.ceil_char_boundary(text.len().saturating_sub(bytes)),
            Length::Chars(chars) => text.char_indices().rev().nth(chars - 1).map_or(0, |(index, _)| index),
            Length::Utf16(units) => text.len() - crate::text::utf16_tail(text, units).len(),
        }
    }
}

/// A text shortened by `Redactor::quote`.
#[derive(Clone, Debug, PartialEq)]
pub struct Quoted {
    /// What's kept of it, its values hidden.
    pub text: String,
    /// Whether some of it was left out.
    pub cut: bool,
}

impl Quoted {
    /// What's kept, ending in "…" when some was left out.
    pub fn with_ellipsis(self) -> String {
        if self.cut { format!("{}…", self.text) } else { self.text }
    }
}

/// What `Redactor::cut_loss` rounds up to.
const CUT_STEP: usize = 64;

/// The last char boundary of `text` at or before `at`.
fn char_floor(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Whether a short value may start after or end before `byte` (None: the
/// text's start or end): any ASCII byte but a letter, a digit or `_`, so
/// `pin(1234)`, `1234?` or `"1234"`, never inside a word or a longer number.
fn bounds(byte: Option<u8>) -> bool {
    byte.is_none_or(|byte| byte.is_ascii() && !byte.is_ascii_alphanumeric() && byte != b'_')
}

/// How many times hidden text is checked again for a value a label and its
/// neighbours made anew.
const RECHECKS: usize = 4;

/// What shows instead of text whose hiding never settles: a value that
/// holds its own label comes back each time it's hidden.
const UNSETTLED: &str = "[secret: hidden, with what was around it]";

/// How a redactor finds its shorter forms.
#[derive(Clone, Copy)]
enum Search {
    /// One automaton for all of them.
    Automaton,
    /// Each on its own, as when the automaton can't be built.
    #[cfg(test)]
    EachForm,
}

/// A value as the redactor keeps it: its label, bytes, and whether they're
/// text.
type Hidden = (Arc<str>, Zeroizing<Vec<u8>>, bool);

/// Whether `value` (its ends' whitespace aside, as it's hidden) is too
/// strong to find by guessing: `STRONG_BYTES` or more, or a shorter one a
/// guesser needs 2^40 tries for (`guesses_log10`). Hiding a weak value from
/// an agent that wasn't given it would tell it which guess is the value.
pub fn hard_to_guess(value: &[u8]) -> bool {
    const LEAST_GUESSES_LOG10: f64 = 12.04;
    let value = value.trim_ascii();
    value.len() >= STRONG_BYTES || std::str::from_utf8(value).is_ok_and(|text| guesses_log10(text) >= LEAST_GUESSES_LOG10)
}

/// From this many bytes a value counts as too strong to guess, whatever
/// it is: an agent that guesses at one hidden from it needs more tries
/// than it has.
pub const STRONG_BYTES: usize = 8;

/// Whether a value of `STRONG_BYTES` or more, hidden from every agent,
/// still has a common pattern (a word, a date, a keyboard run) that makes
/// it quick to find by guessing at what comes back hidden: under 10^9 tries.
pub fn findable_by_guessing(value: &[u8]) -> bool {
    const FEWEST_GUESSES_LOG10: f64 = 9.0;
    let value = value.trim_ascii();
    (STRONG_BYTES..16).contains(&value.len())
        && std::str::from_utf8(value).is_ok_and(|text| {
            let estimate = zxcvbn::zxcvbn(text, &[]);
            !all_bruteforce(&estimate) && estimate.guesses_log10() < FEWEST_GUESSES_LOG10
        })
}

/// Whether zxcvbn found no pattern in what it estimated: its count is then
/// 10 a character, too few for a random key.
fn all_bruteforce(estimate: &zxcvbn::Entropy) -> bool {
    estimate.sequence().iter().all(|found| matches!(found.pattern, zxcvbn::matching::patterns::MatchPattern::BruteForce))
}

/// How many tries guessing `text` takes, as a power of 10: zxcvbn's count
/// when it finds a pattern in it, otherwise every string of its length
/// from the kinds of character it uses (`all_bruteforce`).
fn guesses_log10(text: &str) -> f64 {
    let estimate = zxcvbn::zxcvbn(text, &[]);
    if !all_bruteforce(&estimate) {
        return estimate.guesses_log10();
    }
    type Kind = (fn(char) -> bool, u32);
    let kinds: [Kind; 4] = [
        (|c| c.is_ascii_lowercase(), 26),
        (|c| c.is_ascii_uppercase(), 26),
        (|c| c.is_ascii_digit(), 10),
        (|c| !c.is_ascii_alphanumeric(), 33),
    ];
    let alphabet: u32 = kinds.iter().filter(|(kind, _)| text.chars().any(kind)).map(|(_, size)| size).sum();
    text.chars().count() as f64 * f64::from(alphabet.max(1)).log10()
}

/// A variable as the redactor keeps it.
fn entry(variable: &SecretVariable) -> Hidden {
    (format!("{}/{}", variable.secret, variable.variable).into(), variable.bytes(), !variable.binary)
}

/// Every form of a value the redactor hides, short ones included (the
/// caller drops those). Bytes that aren't text (`text` false) are hidden
/// raw, in base64 and in hex: their lines, percent-encoding and JSON
/// escapes mean nothing.
fn forms(value: &[u8], text: bool) -> Vec<Zeroizing<Vec<u8>>> {
    if !text {
        let mut forms = Vec::new();
        if value.len() >= MIN_REDACTED {
            forms.push(Zeroizing::new(value.to_vec()));
            for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
                for offset in 0..3 {
                    forms.push(base64_aligned(engine, value, offset));
                }
            }
            forms.extend(wrapped_base64(value));
            forms.push(hex_of(value, true));
            forms.push(hex_of(value, false));
            forms.extend(dump_forms(value));
        }
        return forms;
    }
    let mut bases: Vec<&[u8]> = vec![value];
    let trimmed = value.trim_ascii();
    if trimmed.len() != value.len() {
        bases.push(trimmed);
    }
    let mut forms = Vec::new();
    for base in bases {
        if base.len() < MIN_REDACTED {
            continue;
        }
        forms.push(Zeroizing::new(base.to_vec()));
        if base.contains(&b'\n') {
            // A PEM key's armor ("-----BEGIN OPENSSH PRIVATE KEY-----") is
            // the same in every key and says nothing secret: hiding it would
            // hide it in any output, named after whichever key came first.
            let lines = base.split(|byte| *byte == b'\n').map(<[u8]>::trim_ascii).filter(|line| !is_armor(line));
            forms.extend(lines.map(|line| Zeroizing::new(line.to_vec())));
        }
        for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
            for offset in 0..3 {
                forms.push(base64_aligned(engine, base, offset));
            }
        }
        forms.extend(wrapped_base64(base));
        forms.push(hex_of(base, true));
        forms.push(hex_of(base, false));
        forms.extend(dump_forms(base));
        if !base.iter().all(|byte| unreserved(*byte)) {
            forms.push(percent_encoded(base, true));
            forms.push(percent_encoded(base, false));
            // As Python's quote leaves it, and as JavaScript's encodeURI.
            for kept in [&b"/"[..], b";,/?:@&=+$#!'()*"] {
                forms.push(percent_keeping(base, kept));
            }
        }
        if let Ok(text) = std::str::from_utf8(base)
            && let Ok(json) = serde_json::to_string(text).map(Zeroizing::new)
        {
            let inner = &json.as_bytes()[1..json.len() - 1];
            if inner != base {
                forms.push(Zeroizing::new(inner.to_vec()));
            }
            // As PHP writes JSON, with every slash escaped.
            if inner.contains(&b'/') {
                let mut slashes = Zeroizing::new(Vec::with_capacity(inner.len() + 8));
                for &byte in inner {
                    if byte == b'/' {
                        slashes.push(b'\\');
                    }
                    slashes.push(byte);
                }
                forms.push(slashes);
            }
        }
        forms.extend(escaped_forms(base));
    }
    forms
}

/// `value` as text escaping writes it: HTML's and XML's entities (`&`,
/// `<` and `>` alone, and with quotes too), and Markdown's backslash
/// before each ASCII punctuation mark. Only those that differ from it.
fn escaped_forms(value: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let entities = |quotes: bool| {
        let mut out = Zeroizing::new(Vec::with_capacity(value.len() + 16));
        for &byte in value {
            match byte {
                b'&' => out.extend_from_slice(b"&amp;"),
                b'<' => out.extend_from_slice(b"&lt;"),
                b'>' => out.extend_from_slice(b"&gt;"),
                b'"' if quotes => out.extend_from_slice(b"&quot;"),
                b'\'' if quotes => out.extend_from_slice(b"&#39;"),
                _ => out.push(byte),
            }
        }
        out
    };
    let mut markdown = Zeroizing::new(Vec::with_capacity(value.len() + 16));
    for &byte in value {
        if byte.is_ascii_punctuation() {
            markdown.push(b'\\');
        }
        markdown.push(byte);
    }
    let mut forms: Vec<Zeroizing<Vec<u8>>> = Vec::new();
    for form in [entities(false), entities(true), markdown] {
        if *form != value && !forms.contains(&form) {
            forms.push(form);
        }
    }
    forms
}

/// The bodies of the PEM blocks in `value`, each joined without its line
/// breaks: base64 between a "-----BEGIN …-----" line and its END.
fn pem_bodies(value: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let mut bodies = Vec::new();
    let mut body: Option<Zeroizing<Vec<u8>>> = None;
    for line in value.split(|byte| *byte == b'\n').map(<[u8]>::trim_ascii) {
        if line.starts_with(b"-----BEGIN ") && line.ends_with(b"-----") {
            body = Some(Zeroizing::new(Vec::new()));
        } else if line.starts_with(b"-----END ") && line.ends_with(b"-----") {
            bodies.extend(body.take().filter(|body| !body.is_empty()));
        } else if let Some(body) = &mut body
            && !line.contains(&b':')
        {
            body.extend_from_slice(line);
        }
    }
    bodies
}

/// The fields of a structured value (JSON, INI, .env or YAML) that look
/// secret (`secretish`), each as a tool would print it alone (`jq -r`,
/// `cut -d= -f2`): a JSON string decoded, a line's value unquoted. A region
/// or an email beside them stays readable.
fn fields(value: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let Ok(text) = std::str::from_utf8(value) else { return Vec::new() };
    let mut found = Vec::new();
    if text.trim_start().starts_with(['{', '['])
        && let Ok(mut json) = serde_json::from_str::<Value>(text)
    {
        json_fields(&json, "", &mut found);
        wipe(&mut json);
        return found;
    }
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';', '[']) {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some(at) = line.find(['=', ':']) else { continue };
        let (name, field) = (line[..at].trim(), unquote(line[at + 1..].trim()));
        if secretish(name, field) {
            found.push(Zeroizing::new(field.as_bytes().to_vec()));
        }
    }
    found
}

fn json_fields(json: &Value, name: &str, found: &mut Vec<Zeroizing<Vec<u8>>>) {
    match json {
        Value::String(field) if secretish(name, field) => found.push(Zeroizing::new(field.as_bytes().to_vec())),
        Value::Array(items) => items.iter().for_each(|item| json_fields(item, name, found)),
        Value::Object(fields) => fields.iter().for_each(|(name, field)| json_fields(field, name, found)),
        _ => {}
    }
}

/// Wipes every string of a parsed value, keys too, as it's dropped.
fn wipe(json: &mut Value) {
    use zeroize::Zeroize;
    match json {
        Value::String(text) => text.zeroize(),
        Value::Array(items) => items.iter_mut().for_each(wipe),
        Value::Object(fields) => {
            for (mut name, mut field) in std::mem::take(fields) {
                name.zeroize();
                wipe(&mut field);
            }
        }
        _ => {}
    }
}

fn unquote(field: &str) -> &str {
    for quote in ['"', '\''] {
        if let Some(inner) = field.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote)) {
            return inner;
        }
    }
    field
}

/// A field worth hiding alone: at least 16 characters, and named like a
/// key, token, secret or password, or random-looking (lower and upper case
/// letters and digits with no space, or a long run of hex).
fn secretish(name: &str, field: &str) -> bool {
    const NAMES: [&str; 8] = ["key", "token", "secret", "password", "passwd", "credential", "auth", "private"];
    if field.chars().count() < 16 {
        return false;
    }
    let name = name.to_ascii_lowercase();
    if NAMES.iter().any(|word| name.contains(word)) {
        return true;
    }
    let has = |test: fn(&char) -> bool| field.chars().any(|character| test(&character));
    let random = has(char::is_ascii_lowercase) && has(char::is_ascii_uppercase) && has(char::is_ascii_digit);
    let hex = field.len() >= 32 && field.chars().all(|character| character.is_ascii_hexdigit());
    !field.contains(char::is_whitespace) && (random || hex)
}

/// Base64 as tools wrap it (openssl's 64 columns, MIME's and `base64`'s
/// 76): each whole line, and the last (the caller drops a short one).
fn wrapped_base64(value: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let encoded = Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(value));
    let mut lines = Vec::new();
    for width in [64, 76] {
        if encoded.len() > width {
            lines.extend(encoded.as_bytes().chunks(width).map(|line| Zeroizing::new(line.to_vec())));
        }
    }
    lines
}

/// What dumps show of `value` within a line: xxd's groups of two bytes
/// (starting on either byte), od's and `hexdump -C`'s single bytes, each in
/// lower and upper case; and base32 at each of the 5 alignments it can have
/// inside longer data. None for a value of `LONG` / 2 bytes or more: a dump
/// breaks its lines every 16 bytes, so a large file never shows whole in
/// one, and its forms would only cost memory.
fn dump_forms(value: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let mut forms = Vec::new();
    if value.len() >= LONG / 2 {
        return forms;
    }
    for upper in [false, true] {
        forms.push(hex_grouped(value, upper, 2, 0));
        forms.push(hex_grouped(value, upper, 2, 1));
        forms.push(hex_grouped(value, upper, 1, 0));
    }
    for offset in 0..5 {
        forms.push(base32_aligned(value, offset));
    }
    forms
}

/// `value` in hex with a space between groups of `group` bytes, the first
/// group `offset` bytes short (it began before `value`).
fn hex_grouped(value: &[u8], upper: bool, group: usize, offset: usize) -> Zeroizing<Vec<u8>> {
    let digits: &[u8; 16] = if upper { b"0123456789ABCDEF" } else { b"0123456789abcdef" };
    let mut out = Zeroizing::new(Vec::with_capacity(value.len() * 3));
    for (index, byte) in value.iter().enumerate() {
        if index > 0 && (offset + index).is_multiple_of(group) {
            out.push(b' ');
        }
        out.push(digits[usize::from(byte >> 4)]);
        out.push(digits[usize::from(byte & 15)]);
    }
    out
}

/// The base32 characters (RFC 4648) that depend only on `value`, when it
/// sits `offset` bytes (0 to 4) after a 5-byte boundary of longer data.
fn base32_aligned(value: &[u8], offset: usize) -> Zeroizing<Vec<u8>> {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let bits = 8 * (offset + value.len());
    let first = (8 * offset).div_ceil(5);
    let last = bits / 5;
    let bit = |at: usize| -> u8 {
        let byte = at / 8;
        if byte < offset { 0 } else { (value[byte - offset] >> (7 - at % 8)) & 1 }
    };
    let mut out = Zeroizing::new(Vec::with_capacity(last.saturating_sub(first)));
    for character in first..last {
        let index = (0..5).fold(0usize, |index, at| (index << 1) | usize::from(bit(5 * character + at)));
        out.push(ALPHABET[index]);
    }
    out
}

/// Percent-encoding as `percent_encoded`, upper case, leaving `kept` as
/// they are too.
fn percent_keeping(value: &[u8], kept: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(value.len() * 3));
    for byte in value {
        if unreserved(*byte) || kept.contains(byte) {
            out.push(*byte);
        } else {
            out.extend_from_slice(format!("%{byte:02X}").as_bytes());
        }
    }
    out
}

/// `value` in hex, upper or lower case.
fn hex_of(value: &[u8], upper: bool) -> Zeroizing<Vec<u8>> {
    let digits: &[u8; 16] = if upper { b"0123456789ABCDEF" } else { b"0123456789abcdef" };
    let mut out = Zeroizing::new(Vec::with_capacity(value.len() * 2));
    for byte in value {
        out.push(digits[usize::from(byte >> 4)]);
        out.push(digits[usize::from(byte & 15)]);
    }
    out
}

/// A PEM armor line: "-----BEGIN …-----" or "-----END …-----".
fn is_armor(line: &[u8]) -> bool {
    (line.starts_with(b"-----BEGIN ") || line.starts_with(b"-----END ")) && line.ends_with(b"-----")
}

/// The base64 characters that depend only on `value`, when it sits
/// `offset` bytes (0, 1 or 2) after a 3-byte boundary of longer data.
fn base64_aligned(engine: &base64::engine::GeneralPurpose, value: &[u8], offset: usize) -> Zeroizing<Vec<u8>> {
    let mut input = Zeroizing::new(vec![0u8; offset]);
    input.extend_from_slice(value);
    let encoded = Zeroizing::new(engine.encode(input.as_slice()));
    let first = (8 * offset).div_ceil(6);
    let last = (8 * (offset + value.len())) / 6;
    Zeroizing::new(encoded.as_bytes()[first..last.min(encoded.len())].to_vec())
}

fn unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~".contains(&byte)
}

/// Percent-encoding with every byte but RFC 3986's unreserved ones escaped,
/// in upper or lower case hex.
fn percent_encoded(value: &[u8], upper: bool) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(value.len() * 3));
    for byte in value {
        if unreserved(*byte) {
            out.push(*byte);
        } else if upper {
            out.extend_from_slice(format!("%{byte:02X}").as_bytes());
        } else {
            out.extend_from_slice(format!("%{byte:02x}").as_bytes());
        }
    }
    out
}

/// Redacts output that arrives in chunks: it holds back an end of what came
/// so far that could still become a value it hides, until more comes or the
/// stream ends, so a value split across chunks is still caught; the rest
/// goes on at once.
#[derive(Debug)]
pub struct StreamRedactor {
    redactor: Arc<Redactor>,
    pending: Vec<u8>,
    /// After a long form's part that stopped inside the form.
    after: After,
    /// The last byte that went out, which decides whether a short value
    /// right after it stands as a word of its own.
    before: Option<u8>,
    /// What goes out passes through this one too, when a label and what's
    /// beside it could make a value again (`Redactor::recheck`), up to
    /// `RECHECKS` times.
    again: Option<Box<StreamRedactor>>,
}

/// What a stream does after a long form's part that went as far as it
/// had come and stopped inside the form, as `Redactor::redact` hides the
/// rest of a text after one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    /// Nothing such.
    No,
    /// It may go on: the next whole piece decides. The form, and how far
    /// into it the stream has come.
    Following { form: u32, to: usize },
    /// It stopped: nothing more of the stream shows.
    Hidden,
}

impl StreamRedactor {
    pub fn new(redactor: Arc<Redactor>) -> StreamRedactor {
        StreamRedactor::checked(redactor, RECHECKS)
    }

    fn checked(redactor: Arc<Redactor>, rechecks: usize) -> StreamRedactor {
        let again = (redactor.recheck && rechecks > 0).then(|| Box::new(StreamRedactor::checked(redactor.clone(), rechecks - 1)));
        StreamRedactor { redactor, pending: Vec::new(), after: After::No, before: None, again }
    }

    /// What can be shown of the text so far, redacted.
    pub fn push(&mut self, text: &str) -> String {
        if self.redactor.is_empty() {
            return text.to_owned();
        }
        self.pending.extend_from_slice(text.as_bytes());
        // Only whole characters go in and come out, so it stays UTF-8.
        let out = utf8(self.advance(true));
        match &mut self.again {
            Some(again) => again.push(&out),
            None => out,
        }
    }

    /// What can be written of the bytes so far, redacted.
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.redactor.is_empty() {
            return bytes.to_vec();
        }
        self.pending.extend_from_slice(bytes);
        let out = self.advance(false);
        match &mut self.again {
            Some(again) => again.push_bytes(&out),
            None => out,
        }
    }

    /// Takes off what can be shown: everything but an end that could still
    /// become a value, and never part of a value it found. `text`: cut only
    /// between characters.
    fn advance(&mut self, text: bool) -> Vec<u8> {
        if self.redactor.is_empty() {
            return std::mem::take(&mut self.pending);
        }
        if !self.follow(false) {
            return Vec::new();
        }
        let mut cut = self.redactor.undecided(&self.pending);
        while text && cut > 0 && cut < self.pending.len() && self.pending[cut] & 0xC0 == 0x80 {
            cut -= 1;
        }
        self.take(cut, text)
    }

    /// After a long form's part that stopped inside the form, takes off
    /// what goes on with it a whole piece at a time, unshown: whether it
    /// can go on now (the whole form came), and otherwise waits, or hides
    /// the rest. `end`: nothing more comes.
    fn follow(&mut self, end: bool) -> bool {
        loop {
            match self.after {
                After::No => return true,
                After::Hidden => {
                    self.pending.clear();
                    return false;
                }
                After::Following { form: id, to } => {
                    let form = &self.redactor.pieces.forms[id as usize].0;
                    let next = (form.len() - to).min(PIECE);
                    if self.pending.len() < next {
                        if end {
                            self.after = After::Hidden;
                            continue;
                        }
                        return false;
                    }
                    if self.pending[..next] != form[to..to + next] {
                        self.after = After::Hidden;
                        continue;
                    }
                    self.pending.drain(..next);
                    self.after = if to + next == form.len() {
                        self.before = form.last().copied();
                        After::No
                    } else {
                        After::Following { form: id, to: to + next }
                    };
                }
            }
        }
    }

    /// Takes off what's before `cut` (and any value it found that starts
    /// there), redacted. A long form's part that stops inside the form,
    /// where the text ends, is hidden at once, and what comes after it is
    /// followed (`follow`).
    fn take(&mut self, mut cut: usize, text: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut last = 0;
        let mut follow = None;
        for mut span in self.redactor.spans(&self.pending, text, self.before) {
            if span.start >= cut {
                break;
            }
            self.redactor.tell(&mut span);
            out.extend_from_slice(&self.pending[last..span.start]);
            out.extend_from_slice(span.replacement.as_bytes());
            if let Some(found) = span.follow {
                follow = Some(found);
                last = found.at;
                cut = found.at;
                break;
            }
            last = span.end;
            cut = cut.max(span.end);
        }
        out.extend_from_slice(&self.pending[last..cut.max(last)]);
        if let Some(&byte) = self.pending[..cut.max(last)].last() {
            self.before = Some(byte);
        }
        self.pending.drain(..cut.max(last));
        if let Some(found) = follow {
            self.after = After::Following { form: found.form, to: found.to };
            if self.follow(false) {
                out.extend(self.advance_after(text));
            }
        }
        out
    }

    /// What can be shown once a followed part turned out to be the whole
    /// form, of what's left.
    fn advance_after(&mut self, text: bool) -> Vec<u8> {
        let mut cut = self.redactor.undecided(&self.pending);
        while text && cut > 0 && cut < self.pending.len() && self.pending[cut] & 0xC0 == 0x80 {
            cut -= 1;
        }
        self.take(cut, text)
    }

    /// The rest, at the end of the stream, redacted.
    pub fn finish(&mut self) -> String {
        utf8(self.finish_bytes_as(true))
    }

    /// The rest, at the end of a stream of bytes, redacted.
    pub fn finish_bytes(&mut self) -> Vec<u8> {
        self.finish_bytes_as(false)
    }

    fn finish_bytes_as(&mut self, text: bool) -> Vec<u8> {
        if self.redactor.is_empty() {
            return std::mem::take(&mut self.pending);
        }
        if !self.follow(true) {
            return self.again_finish(Vec::new(), text);
        }
        let mut out = self.take(self.pending.len(), text);
        // A part found now that stopped inside the form: nothing follows.
        if self.follow(true) {
            out.extend(self.take(self.pending.len(), text));
        }
        self.again_finish(out, text)
    }

    /// `out`, the last of this stream, through the stream that checks it
    /// again (`again`), and that one's end.
    fn again_finish(&mut self, out: Vec<u8>, text: bool) -> Vec<u8> {
        match &mut self.again {
            Some(again) if text => (again.push(&utf8(out)) + &again.finish()).into_bytes(),
            Some(again) => [again.push_bytes(&out), again.finish_bytes()].concat(),
            None => out,
        }
    }

    /// What shows of `shown`, the end of what it gave out so far, when the
    /// stream stops here for good: what it holds never shows, and with it
    /// as much of `shown` as makes `Redactor::cut_loss` in all (for each
    /// stream that checks it again too), whatever the text, so how much
    /// went says nothing of what it held.
    pub fn stopped<'a>(&self, shown: &'a str) -> &'a str {
        let more = (self.redactor.cut_loss() * self.stages()).saturating_sub(self.holding());
        &shown[..char_floor(shown, shown.len().saturating_sub(more))]
    }

    /// How many streams it passes through, itself and those that check
    /// it again.
    fn stages(&self) -> usize {
        1 + self.again.as_ref().map_or(0, |again| again.stages())
    }

    /// What it and those that check it again hold that would have shown.
    fn holding(&self) -> usize {
        // After a long form's part nothing more shows anyway, however much
        // it holds: what goes is the same, whatever came after the part.
        let held = if self.after == After::No { self.pending.len() } else { 0 };
        held + self.again.as_ref().map_or(0, |again| again.holding())
    }

    /// What it's holding back, unredacted, in bytes.
    pub fn held(&self) -> usize {
        self.pending.len() + self.again.as_ref().map_or(0, |again| again.held())
    }
}

fn utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// The environment variable that gives `filter_main` the values to hide on
/// Windows: a JSON list of ["secret/VARIABLE", value] pairs. A command's own
/// secrets are already in its environment; the filter's copy is unset for
/// the command itself. Elsewhere they come as the first line of its input.
pub const FILTER_VALUES: &str = "CLAKTORY_REDACT";

/// What a log holds instead of a command's output when the filter couldn't
/// read what to hide.
pub const WITHHELD: &str = "[Claktory withheld this command's output: it couldn't read which secret values to hide in it.]\n";

/// Marks a binary value's label in `FILTER_VALUES` (its value is base64):
/// no secret's name can hold it.
const BINARY_LABEL: char = '\u{1}';

/// The values `filter_main` gets, for a command's secrets.
pub(crate) fn filter_values(variables: &[SecretVariable]) -> Zeroizing<String> {
    let pairs: Vec<(String, &str)> = variables
        .iter()
        .filter(|variable| !variable.public)
        .map(|variable| {
            let mark = if variable.binary { BINARY_LABEL.to_string() } else { String::new() };
            (format!("{mark}{}/{}", variable.secret, variable.variable), variable.value.as_str())
        })
        .collect();
    Zeroizing::new(serde_json::to_string(&pairs).unwrap_or_default())
}

/// Copies standard input to standard output with the values in
/// `FILTER_VALUES` hidden, as they stream: what a background command with
/// secrets writes to its log goes through it, so no value lands on disk.
/// It's a process of its own, beside the command, so the log keeps being
/// written while the program running the agents restarts. Run it from that
/// program's own executable (factoryd's `redact`).
pub fn filter_main() -> std::process::ExitCode {
    #[cfg(windows)]
    let done = {
        let values = Zeroizing::new(std::env::var(FILTER_VALUES).unwrap_or_default());
        filter(std::io::stdin().lock(), std::io::stdout().lock(), &values)
    };
    #[cfg(unix)]
    let done = filter_input(std::io::BufReader::with_capacity(64 * 1024, std::io::stdin().lock()), std::io::stdout().lock());
    match done {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

/// `filter`, with the values as the first line of `input` (`filter_values`
/// and a line break) and the output to copy after it. Input that ends
/// before the line does withholds everything, as values that don't read do.
pub fn filter_input(mut input: impl std::io::BufRead, output: impl std::io::Write) -> std::io::Result<()> {
    let mut line = Zeroizing::new(Vec::new());
    input.read_until(b'\n', &mut line)?;
    let values = match line.strip_suffix(b"\n").map(std::str::from_utf8) {
        Some(Ok(values)) => values,
        _ => "",
    };
    filter(input, output, values)
}

/// Copies `input` to `output` as it comes, with `values` (as in
/// `FILTER_VALUES`) hidden.
pub fn filter(mut input: impl std::io::Read, mut output: impl std::io::Write, values: &str) -> std::io::Result<()> {
    let Ok(pairs) = serde_json::from_str::<Vec<(String, String)>>(values) else {
        // Not knowing what to hide, it shows nothing: the command still runs
        // to its end, its output read and dropped.
        output.write_all(WITHHELD.as_bytes())?;
        output.flush()?;
        return std::io::copy(&mut input, &mut std::io::sink()).map(drop);
    };
    let values = pairs
        .into_iter()
        .map(|(label, value)| {
            let value = Zeroizing::new(value);
            match label.strip_prefix(BINARY_LABEL) {
                Some(label) => (Arc::from(label), value_bytes(&value, true), false),
                None => (Arc::from(label.as_str()), Zeroizing::new(value.as_bytes().to_vec()), true),
            }
        })
        .collect();
    let redactor = Redactor::build(values);
    let mut stream = StreamRedactor::new(Arc::new(redactor));
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = match input.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        output.write_all(&stream.push_bytes(&buffer[..read]))?;
        output.flush()?;
    }
    output.write_all(&stream.finish_bytes())?;
    output.flush()
}

/// The redactor in use now, shared: the program running the agents sets a
/// new one whenever the values to hide change, and every redaction after
/// that uses it.
#[derive(Clone, Default)]
pub struct Redaction(Arc<RwLock<Arc<Redactor>>>);

impl fmt::Debug for Redaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Redaction").field(&*self.current()).finish()
    }
}

impl Redaction {
    pub fn new(redactor: Redactor) -> Redaction {
        Redaction(Arc::new(RwLock::new(Arc::new(redactor))))
    }

    pub fn set(&self, redactor: Redactor) {
        *self.0.write() = Arc::new(redactor);
    }

    pub fn current(&self) -> Arc<Redactor> {
        self.0.read().clone()
    }

    pub fn redact(&self, text: &str) -> String {
        self.current().redact(text).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variable(secret: &str, variable: &str, value: &str) -> SecretVariable {
        SecretVariable {
            secret: secret.into(),
            variable: variable.into(),
            value: Zeroizing::new(value.into()),
            file: false,
            public: false,
            binary: false,
        }
    }

    const KEY: &str = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";

    fn redactor() -> Redactor {
        Redactor::new(&[variable("AWS", "AWS_SECRET_ACCESS_KEY", KEY), variable("Short", "PIN", "123")])
    }

    #[test]
    fn a_text_cut_for_good_loses_the_same_whatever_value_it_ended_in() {
        let redactor = redactor();
        let ends = [&KEY[..1], &KEY[..12], "Q", "an ending of its own", ""];
        let cut: Vec<(String, usize)> = ends.iter().map(|end| redactor.cut_end(&format!("{} {end}", "filler ".repeat(40)))).collect();
        for ((shown, left_out), end) in cut.iter().zip(ends) {
            let whole = format!("{} {end}", "filler ".repeat(40));
            assert_eq!(whole.len() - shown.len(), redactor.cut_loss(), "{end:?}");
            assert_eq!(*left_out, redactor.cut_loss(), "{end:?}");
            assert!(!shown.contains(&KEY[..4]), "{shown:?}");
        }
        let (shown, _) = redactor.cut_end(&format!("{KEY} {}", "filler ".repeat(40)));
        assert!(shown.starts_with("[secret AWS/AWS_SECRET_ACCESS_KEY] "), "whole values hidden first: {shown}");
        assert_eq!(Redactor::default().cut_end("all of it"), ("all of it".to_owned(), 0));
    }

    #[test]
    fn values_that_overlap_in_the_text_are_hidden_as_one_stretch() {
        let redactor = Redactor::new(&[variable("A", "A_KEY", "abcdefghij"), variable("B", "B_KEY", "ghijklmnop")]);
        let shown = redactor.redact("x abcdefghijklmnop y").into_owned();
        assert_eq!(shown, "x [secret A/A_KEY] y");
        let shown = redactor.redact("x ghijklmnop then abcdefghij y").into_owned();
        assert_eq!(shown, "x [secret B/B_KEY] then [secret A/A_KEY] y");
    }

    #[test]
    fn a_value_escaped_for_html_or_markdown_is_hidden_too() {
        let redactor = Redactor::new(&[variable("Pw", "PW", "pw&Sec<ret>_x*y'0123")]);
        for escaped in ["pw&amp;Sec&lt;ret&gt;_x*y'0123", "pw&amp;Sec&lt;ret&gt;_x*y&#39;0123", r"pw\&Sec\<ret\>\_x\*y\'0123"] {
            let shown = redactor.redact(&format!("said {escaped} here")).into_owned();
            assert_eq!(shown, "said [secret Pw/PW] here", "{escaped}");
        }
    }

    #[test]
    fn a_value_two_secrets_share_is_named_after_the_one_the_reader_was_given() {
        let shared = "Nq2Vx8Lk4Pz7Hd";
        let redactor = Redactor::new(&[variable("Other", "OTHER", shared), variable("Mine", "MINE", shared), variable("Third", "T", "k7Qv9RwXz2pL")]);
        assert_eq!(redactor.redact(shared), "[secret Other/OTHER]");
        let given: std::collections::BTreeSet<String> = ["Mine".to_owned()].into();
        assert_eq!(redactor.naming_first(&given).redact(&format!("{shared} k7Qv9RwXz2pL")).into_owned(), "[secret Mine/MINE] [secret Third/T]");
        let unrelated: std::collections::BTreeSet<String> = ["Third".to_owned()].into();
        assert_eq!(redactor.naming_first(&unrelated).redact(shared), "[secret Other/OTHER]");
    }

    #[test]
    fn a_short_value_is_hidden_beside_punctuation_but_never_inside_a_word_or_number() {
        let redactor = Redactor::new(&[variable("PIN", "BANK_PIN", "4821")]);
        for beside in ["Is it 4821?", "4821.", "pin(4821)", "[4821]", "4821!", "<4821>", "pin=4821", "\"4821\"", "4821"] {
            assert!(!redactor.redact(beside).contains("4821"), "{beside}");
        }
        for inside in ["a4821", "4821_x", "48210", "14821", "4821é"] {
            assert_eq!(redactor.redact(inside), inside);
        }
    }

    #[test]
    fn only_values_too_strong_to_guess_are_hard_to_guess() {
        for weak in ["1234", "4821", "7731", "482913", "Tr0ub4", "abc123", "", "  4821\n"] {
            assert!(!hard_to_guess(weak.as_bytes()), "{weak}");
        }
        for strong in ["k7#Qv9!", "Xq7z!Rw", "password1", "Summer2024!", "48213907", "Nq2Vx8Lk4Pz7Hd", "wJalrXUtnFEMI/K7MDENG"] {
            assert!(hard_to_guess(strong.as_bytes()), "{strong}");
        }
        assert!(!hard_to_guess(&[0xff, 0x00, 0x13]), "short bytes that aren't text");
    }

    #[test]
    fn a_value_hidden_from_every_agent_is_findable_only_with_a_common_pattern_under_16_bytes() {
        for findable in ["password1", "Summer2024!", "12345678", "qwertyuiop"] {
            assert!(findable_by_guessing(findable.as_bytes()), "{findable}");
        }
        for not in ["Nq2Vx8Lk4Pz7Hd", "k7#Qv9!mZ", "Yh4Rt8nB", "Zx8Cv2Bn", "4821", "password1password1"] {
            assert!(!findable_by_guessing(not.as_bytes()), "{not}");
        }
    }

    #[test]
    fn a_value_across_a_quotes_cut_shows_no_piece_and_its_label_stays_whole() {
        let redactor = redactor();
        let label = "[secret AWS/AWS_SECRET_ACCESS_KEY]";
        for before in 0..=KEY.len() + 4 {
            let text = format!("{}{KEY}{}", "é".repeat(before), "ü".repeat(60));
            let hidden = redactor.redact(&text);
            for length in 0..before + label.len() + 4 {
                for quoted in [redactor.quote(&text, Length::Chars(length)), redactor.quote(&text, Length::Utf16(length))] {
                    assert!(quoted.cut && hidden.starts_with(&quoted.text), "{before} {length}: {quoted:?}");
                    assert!(quoted.text.replace(label, "").chars().all(|c| c == 'é' || c == 'ü'), "{before} {length}: {quoted:?}");
                }
            }
            let text = format!("{}{KEY}{}", "é".repeat(60), "ü".repeat(before));
            let hidden = redactor.redact(&text);
            for length in 0..before + label.len() + 4 {
                let quoted = redactor.quote_end(&text, Length::Chars(length));
                assert!(quoted.cut && hidden.ends_with(&quoted.text), "{before} {length}: {quoted:?}");
                assert!(quoted.text.replace(label, "").chars().all(|c| c == 'é' || c == 'ü'), "{before} {length}: {quoted:?}");
            }
        }
        let whole = format!("a {KEY} b");
        assert_eq!(redactor.quote(&whole, Length::Chars(100)), Quoted { text: format!("a {label} b"), cut: false });
        assert_eq!(redactor.quote_end(&whole, Length::Utf16(100)).with_ellipsis(), format!("a {label} b"));
        assert_eq!(redactor.quote(&whole, Length::Chars(4)).with_ellipsis(), "a …");
    }

    #[test]
    fn public_variables_are_set_but_never_hidden() {
        let region = SecretVariable { public: true, ..variable("AWS", "AWS_REGION", "eu-central-1") };
        let text = format!("arn:aws:s3:eu-central-1 {KEY}");
        let shown = "arn:aws:s3:eu-central-1 [secret AWS/AWS_SECRET_ACCESS_KEY]";
        assert_eq!(Redactor::new(&[variable("AWS", "AWS_SECRET_ACCESS_KEY", KEY), region.clone()]).redact(&text), shown);
        assert_eq!(Redactor::default().with(&[variable("AWS", "AWS_SECRET_ACCESS_KEY", KEY), region.clone()]).redact(&text), shown);
        assert!(!filter_values(&[region]).contains("eu-central-1"));
    }

    #[test]
    fn hides_raw_and_encoded_values() {
        let redactor = redactor();
        let hidden = "[secret AWS/AWS_SECRET_ACCESS_KEY]";
        assert_eq!(redactor.redact(&format!("key={KEY}!")), format!("key={hidden}!"));
        let hex: String = KEY.bytes().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(redactor.redact(&hex), hidden);
        assert_eq!(redactor.redact(&hex.to_uppercase()), hidden);
        let percent = KEY.replace('/', "%2F").replace('+', "%2B");
        assert_eq!(redactor.redact(&format!("?k={percent}&")), format!("?k={hidden}&"));
        let json = serde_json::to_string(&"a\"b\\c/d\ne-f-g-h").unwrap();
        let escaped = Redactor::new(&[variable("J", "J", "a\"b\\c/d\ne-f-g-h")]);
        assert!(escaped.redact(&json).contains("[secret J/J]"), "{}", escaped.redact(&json));
        // Base64 at every alignment, inside longer data.
        for prefix in ["", "x", "xy", "xyz"] {
            for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
                let encoded = engine.encode(format!("{prefix}{KEY} and more"));
                let redacted = redactor.redact(&encoded);
                assert!(redacted.contains(hidden), "{prefix:?}: {redacted}");
            }
        }
    }

    #[test]
    fn skips_values_under_4_and_borrows_when_nothing_matches() {
        let redactor = redactor();
        assert!(matches!(redactor.redact("pin 123 stays"), Cow::Borrowed("pin 123 stays")));
        let empty = Redactor::default();
        assert!(empty.is_empty());
        assert!(matches!(empty.redact(KEY), Cow::Borrowed(_)));
    }

    #[test]
    fn a_value_of_4_to_7_is_hidden_only_as_a_word_of_its_own() {
        let redactor = Redactor::new(&[variable("Bank", "PIN", "123456")]);
        let hidden = "[secret Bank/PIN]";
        assert_eq!(redactor.redact("pin=123456"), format!("pin={hidden}"));
        assert_eq!(redactor.redact("123456"), hidden);
        assert_eq!(redactor.redact("{\"pin\": \"123456\", \"to\": 'x:123456;'}"), format!("{{\"pin\": \"{hidden}\", \"to\": 'x:{hidden};'}}"));
        assert_eq!(redactor.redact("?pin=123456&next"), format!("?pin={hidden}&next"));
        for kept in ["a1234567b", "order 1234567", "v123456", "123456_5", "0123456"] {
            assert!(matches!(redactor.redact(kept), Cow::Borrowed(_)), "{kept}");
        }
        // Beside punctuation it stands apart, in an address too.
        assert_eq!(redactor.redact("https://123456.example.com/x"), format!("https://{hidden}.example.com/x"));
        assert_eq!(redactor.redact("123456.5"), format!("{hidden}.5"));
        // Inside a longer match that isn't a word, a word is still found.
        assert_eq!(redactor.redact("1234567 123456"), format!("1234567 {hidden}"));
    }

    #[test]
    fn a_value_of_8_or_more_is_hidden_inside_an_address_too() {
        let redactor = Redactor::new(&[variable("Site", "PASSWORD", "hunter22")]);
        assert_eq!(redactor.redact("https://matt:hunter22@example.com/a"), "https://matt:[secret Site/PASSWORD]@example.com/a");
        assert_eq!(redactor.redact("xhunter22y"), "x[secret Site/PASSWORD]y");
    }

    #[test]
    fn a_stream_knows_what_came_before_and_after_a_short_value() {
        let redactor = Arc::new(Redactor::new(&[variable("Bank", "PIN", "123456")]));
        let mut stream = StreamRedactor::new(redactor.clone());
        let shown = [stream.push("order x12"), stream.push("3456 and 1234"), stream.push("567\n"), stream.finish()].concat();
        assert_eq!(shown, "order x123456 and 1234567\n");
        let mut stream = StreamRedactor::new(redactor);
        let shown = [stream.push("pin=12"), stream.push("3456"), stream.push(" ok"), stream.finish()].concat();
        assert_eq!(shown, "pin=[secret Bank/PIN] ok");
    }

    #[test]
    fn a_short_value_before_a_long_one_in_bytes_hides_both() {
        let redactor = Arc::new(Redactor::new(&[variable("PIN6", "PIN", "123456"), variable("Expand login", "PASSWORD", "Zq7Pw-long")]));
        let output = b"T2 pin=123456\nT3 Zq7Pw-long\n";
        let hidden = b"T2 pin=[secret PIN6/PIN]\nT3 [secret Expand login/PASSWORD]\n".to_vec();
        assert_eq!(redactor.redact_bytes(output).into_owned(), hidden);
        let mut stream = StreamRedactor::new(redactor);
        let mut shown = stream.push_bytes(output);
        shown.extend(stream.finish_bytes());
        assert_eq!(shown, hidden);
    }

    #[test]
    fn hides_each_line_of_a_multi_line_value() {
        let pem = "-----BEGIN KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\nBKcwggSjAgEAAoIBAQC7\n-----END KEY-----\n";
        let redactor = Redactor::new(&[variable("Deploy", "SSH_KEY", pem)]);
        assert_eq!(redactor.redact("got   MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n"), "got   [secret Deploy/SSH_KEY]\n");
    }

    #[test]
    fn a_pem_keys_armor_stays_and_its_body_is_hidden() {
        let deploy = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUA\nAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtz\n-----END OPENSSH PRIVATE KEY-----\n";
        let backup = "-----BEGIN OPENSSH PRIVATE KEY-----\nc3NoLWVkMjU1MTkAAAAgQ2xha3Rvcnkg\nVGVzdCBLZXkgT25seSBGYWtlIEtleQ==\n-----END OPENSSH PRIVATE KEY-----\n";
        let redactor = Redactor::new(&[variable("Deploy", "SSH_KEY", deploy), variable("Backup", "SSH_KEY", backup)]);
        // Each body line is hidden under its own key's name.
        let shown = redactor.redact(backup);
        assert_eq!(shown, "[secret Backup/SSH_KEY]");
        // Part of one, as `head -2` prints it: the armor shows, the body doesn't.
        let head = "-----BEGIN OPENSSH PRIVATE KEY-----\nc3NoLWVkMjU1MTkAAAAgQ2xha3Rvcnkg\n";
        let shown = redactor.redact(head);
        assert!(shown.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----\n"), "the armor stays");
        assert!(shown.ends_with("\n[secret Backup/SSH_KEY]\n") && !shown.contains("c3NoLWVk"), "the body is hidden: {shown:?}");
        assert_eq!(redactor.redact("b3BlbnNzaC1rZXktdjEAAAAABG5vbmUA"), "[secret Deploy/SSH_KEY]");
        // The armor alone, as tools print it about any key, isn't a secret.
        let about = "ssh-keygen wrote -----BEGIN OPENSSH PRIVATE KEY----- to id_ed25519";
        assert!(matches!(redactor.redact(about), Cow::Borrowed(_)));
    }

    #[test]
    fn streams_catch_a_value_split_across_chunks() {
        let redactor = Arc::new(redactor());
        for split in 1..KEY.len() {
            let mut stream = StreamRedactor::new(redactor.clone());
            let mut shown = stream.push(&format!("before {}", &KEY[..split]));
            assert!(!shown.contains(&KEY[..split.min(4)]), "{split}: {shown}");
            shown.push_str(&stream.push(&format!("{} after", &KEY[split..])));
            shown.push_str(&stream.finish());
            assert_eq!(shown, "before [secret AWS/AWS_SECRET_ACCESS_KEY] after");
        }
        // Byte by byte, with multi-byte characters around.
        let mut stream = StreamRedactor::new(redactor);
        let text = format!("é{KEY}ü{KEY}");
        let mut shown = String::new();
        for character in text.chars() {
            shown.push_str(&stream.push(&character.to_string()));
            assert!(!shown.contains(&KEY[..4]), "{shown}");
        }
        shown.push_str(&stream.finish());
        assert_eq!(shown, "é[secret AWS/AWS_SECRET_ACCESS_KEY]ü[secret AWS/AWS_SECRET_ACCESS_KEY]");
    }

    #[test]
    fn streams_hold_back_only_what_could_still_become_a_value() {
        let mut stream = StreamRedactor::new(Arc::new(redactor()));
        assert_eq!(stream.push("listening on :3000\n"), "listening on :3000\n", "nothing to wait for");
        assert_eq!(stream.push("key: wJalrX"), "key: ", "the start of the key waits");
        assert_eq!(stream.held(), 6);
        assert_eq!(stream.push("Ut but not"), "wJalrXUt but not", "it wasn't the key after all");
        assert_eq!(stream.push(&format!(" {KEY}\n")), " [secret AWS/AWS_SECRET_ACCESS_KEY]\n");
        assert_eq!(stream.held(), 0);
    }

    /// Without its automaton (one too large to build), a redactor searches
    /// for each form on its own and hides as much: short values still only
    /// as words, and streams still hold back what could become one.
    #[test]
    fn without_its_automaton_it_hides_the_same() {
        let values = vec![
            entry(&variable("AWS", "AWS_SECRET_ACCESS_KEY", KEY)),
            entry(&variable("Bank", "PIN", "123456")),
        ];
        let (fast, each) = (Redactor::build(values.clone()), Redactor::build_with(values, Arc::default(), Search::EachForm));
        assert!(fast.automaton.is_some() && each.automaton.is_none() && each.tokens.is_none());
        let percent = KEY.replace('/', "%2F").replace('+', "%2B");
        let hex: String = KEY.bytes().map(|byte| format!("{byte:02x}")).collect();
        for text in [format!("key={KEY}!"), format!("?k={percent}&"), hex, "pin=123456 x123456 1234567".to_owned()] {
            assert_eq!(each.redact(&text), fast.redact(&text), "{text}");
        }
        assert_eq!(each.redact("pin=123456 x123456"), "pin=[secret Bank/PIN] x123456");
        let each = Arc::new(each);
        for split in 1..KEY.len() {
            let mut stream = StreamRedactor::new(each.clone());
            let shown = [stream.push(&format!("a {}", &KEY[..split])), stream.push(&format!("{} b", &KEY[split..])), stream.finish()].concat();
            assert_eq!(shown, "a [secret AWS/AWS_SECRET_ACCESS_KEY] b", "{split}");
        }
    }

    /// A file secret's secret-looking fields are hidden when printed alone
    /// (`cut -d= -f2`, `jq -r`), its ordinary ones stay readable, and a PEM
    /// key's body is found however it's wrapped.
    #[test]
    fn a_file_secrets_fields_are_hidden_alone() {
        let ini = "[default]\naws_access_key_id = AKIAIOSFODNN7EXAMPLE\naws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\nregion = us-east-1\n";
        let env = "export API_TOKEN=\"sk-live-0123456789abcdef\"\nDATABASE_HOST=db.internal.example.com\nSESSION=aB3dE6gH9jK2mN5pQ8sT\n";
        let yaml = "user: deploy@example.com\npassword: 'correct horse battery staple'\n";
        let body = base64::engine::general_purpose::STANDARD.encode(noise(480, 7));
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            body.as_bytes().chunks(64).map(|line| std::str::from_utf8(line).unwrap()).collect::<Vec<_>>().join("\n")
        );
        let json = serde_json::json!({"type": "service_account", "client_email": "svc@my-project.iam.gserviceaccount.com", "private_key": pem}).to_string();
        let file = |name: &str, value: &str| SecretVariable { file: true, ..variable(name, "FILE", value) };
        let redactor = Redactor::new(&[file("AWS", ini), file("Env", env), file("Yaml", yaml), file("GCP", &json)]);
        for (shown, label) in [
            ("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "AWS"),
            ("AKIAIOSFODNN7EXAMPLE", "AWS"),
            ("sk-live-0123456789abcdef", "Env"),
            ("aB3dE6gH9jK2mN5pQ8sT", "Env"),
            ("correct horse battery staple", "Yaml"),
        ] {
            assert_eq!(redactor.redact(&format!("{shown}\n")), format!("[secret {label}/FILE]\n"), "{shown}");
        }
        for kept in ["us-east-1", "db.internal.example.com", "deploy@example.com", "svc@my-project.iam.gserviceaccount.com", "service_account"] {
            assert!(matches!(redactor.redact(kept), Cow::Borrowed(_)), "{kept}");
        }
        // `jq -r .private_key`: the PEM as it was, its lines real ones.
        let printed = redactor.redact(&pem).into_owned();
        assert!(!printed.contains(&body[..64]) && printed.contains("[secret GCP/FILE]"), "{printed}");
        // The body joined, or wrapped at another width.
        let joined = redactor.redact(&body).into_owned();
        assert_eq!(joined, "[secret GCP/FILE]");
        let rewrapped: Vec<&str> = body.as_bytes().chunks(70).map(|line| std::str::from_utf8(line).unwrap()).collect();
        let shown = redactor.redact(&rewrapped.join("\n")).into_owned();
        assert!(rewrapped[..rewrapped.len() - 1].iter().all(|line| !shown.contains(line)), "{shown}");
    }

    /// The common encodings beyond plain base64, hex and percent-encoding,
    /// each as the tool that makes it prints it (made with Python's own).
    #[test]
    fn hides_the_encodings_tools_print() {
        let redactor = redactor();
        let hidden = "[secret AWS/AWS_SECRET_ACCESS_KEY]";
        let hides = |redactor: &Redactor, text: &str, label: &str| {
            let shown = redactor.redact(text).into_owned();
            assert!(shown.contains(label), "{text} → {shown}");
            shown
        };
        // base64.b32encode(b"xyz" + KEY + b" tail"): only what depends on
        // the key alone is hidden.
        let shown = hides(&redactor, "PB4XU52KMFWHEWCVORXEMRKNJEXUWN2NIRCU4RZLMJIHQUTGNFBVSRKYIFGVATCFJNCVSIDUMFUWY===", hidden);
        assert!(shown.starts_with("PB4XU") && !shown.contains("MFWHEWCVORXEMRKNJEXU"), "{shown}");
        // xxd's groups of two bytes, the key starting on a group's second
        // byte, and od's single bytes.
        hides(&redactor, "00000000: 0077 4a61 6c72 5855 746e 4645 4d49 2f4b 374d 4445 4e47 2b62 5078 5266 6943 5945 5841 4d50 4c45 4b45 59", hidden);
        let pin = Redactor::new(&[variable("AWS", "PREFIX", "wJalrXUtnF")]);
        hides(&pin, "0000000 77 4a 61 6c 72 58 55 74 6e 46\n", "[secret AWS/PREFIX]");
        hides(&pin, "0000000 77 4A 61 6C 72 58 55 74 6E 46\n", "[secret AWS/PREFIX]");
        // urllib.parse.quote leaves the slash; PHP's JSON escapes it.
        hides(&redactor, "?k=wJalrXUtnFEMI/K7MDENG%2BbPxRfiCYEXAMPLEKEY&", hidden);
        hides(&redactor, r#"{"key":"wJalrXUtnFEMI\/K7MDENG+bPxRfiCYEXAMPLEKEY"}"#, hidden);
        let spaced = Redactor::new(&[variable("Site", "PASSWORD", "pass word+/x9z")]);
        hides(&spaced, "q=pass%20word%2B/x9z", "[secret Site/PASSWORD]");
        hides(&spaced, "q=pass%20word+/x9z", "[secret Site/PASSWORD]");
        // A text value's base64 as `base64` wraps it at 76 columns.
        let long = Redactor::new(&[variable("Token", "TOKEN", &"Ab9-".repeat(25))]);
        let wrapped = "QWI5LUFiOS1BYjktQWI5LUFiOS1BYjktQWI5LUFiOS1BYjktQWI5LUFiOS1BYjktQWI5LUFiOS1B\nYjktQWI5LUFiOS1BYjktQWI5LUFiOS1BYjktQWI5LUFiOS1BYjktQWI5LQ==\n";
        let shown = hides(&long, wrapped, "[secret Token/TOKEN]");
        assert!(!shown.contains("QWI5LUFi") && !shown.contains("YjktQWI5"), "{shown}");
    }

    /// A label beside the text after it can make another value again
    /// ("[secret A/KEY]" then "Zq9-wxyz" holds "]Zq9-wxyz"): that's hidden
    /// too, in text, in bytes and in a stream however it's split.
    #[test]
    fn a_value_a_label_makes_again_is_hidden_too() {
        let redactor = Arc::new(Redactor::new(&[variable("A", "KEY", "abcdefgh12"), variable("B", "KEY", "]Zq9-wxyz")]));
        let text = "abcdefgh12Zq9-wxyz.";
        let shown = redactor.redact(text).into_owned();
        assert!(!shown.contains("]Zq9-wxyz"), "{shown}");
        assert_eq!(shown, "[secret A/KEY[secret B/KEY].");
        assert_eq!(redactor.redact_bytes(text.as_bytes()).into_owned(), shown.as_bytes());
        for step in [1, 3, text.len()] {
            let mut stream = StreamRedactor::new(redactor.clone());
            let mut streamed = String::new();
            for chunk in text.as_bytes().chunks(step) {
                streamed.push_str(&stream.push(std::str::from_utf8(chunk).expect("ASCII")));
            }
            streamed.push_str(&stream.finish());
            assert_eq!(streamed, shown, "{step} at a time");
        }
        // A value that holds its own label comes back every time it's
        // hidden: none of the text shows then.
        let own = Redactor::new(&[variable("S", "V", "[secret S/V]")]);
        assert_eq!(own.redact("it is [secret S/V] here"), UNSETTLED);
        // Values without brackets aren't checked again.
        assert!(!Redactor::new(&[variable("A", "KEY", "abcdefgh12")]).recheck);
    }

    /// A filter that can't read what to hide shows none of the output.
    #[test]
    fn the_filter_withholds_everything_when_its_values_dont_read() {
        for values in ["", "not json", "{\"a\": 1}"] {
            let mut output = Vec::new();
            filter(Trickle(format!("the key is {KEY}\n").into_bytes(), 5), &mut output, values).expect("filtered");
            assert_eq!(String::from_utf8(output).expect("text"), WITHHELD, "{values:?}");
        }
    }

    /// Hands out its bytes a few at a time, as a pipe might.
    struct Trickle(Vec<u8>, usize);

    impl std::io::Read for Trickle {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let take = self.1.min(self.0.len()).min(buffer.len());
            buffer[..take].copy_from_slice(&self.0[..take]);
            self.0.drain(..take);
            Ok(take)
        }
    }

    #[test]
    fn the_filter_hides_values_in_bytes_as_they_stream() {
        let values = filter_values(&[variable("AWS", "AWS_SECRET_ACCESS_KEY", KEY)]);
        let mut input = format!("start {KEY} and ").into_bytes();
        input.push(0xff);
        input.extend_from_slice(b"\xff binary \x00 ");
        input.extend_from_slice(STANDARD_NO_PAD.encode(KEY).as_bytes());
        input.extend_from_slice(b" end");
        for step in [1, 3, 7, 64 * 1024] {
            let mut output = Vec::new();
            filter(Trickle(input.clone(), step), &mut output, &values).unwrap();
            let mut expected = b"start [secret AWS/AWS_SECRET_ACCESS_KEY] and \xff".to_vec();
            // The encoding's last character also depends on what follows, so it stays.
            let encoded = STANDARD_NO_PAD.encode(KEY);
            expected.extend_from_slice(b"\xff binary \x00 [secret AWS/AWS_SECRET_ACCESS_KEY]");
            expected.extend_from_slice(format!("{} end", &encoded[encoded.len() - 1..]).as_bytes());
            assert_eq!(String::from_utf8_lossy(&output), String::from_utf8_lossy(&expected), "{step} bytes at a time");
            assert_eq!(output, expected, "other bytes pass as they are");
        }
        // With no values to hide it's a plain copy.
        let mut output = Vec::new();
        filter(Trickle(input.clone(), 5), &mut output, "[]").unwrap();
        assert_eq!(output, input);
    }

    /// On its input the filter gets the values first, as one line, then the
    /// output to copy; input that ends before that line withholds it all.
    #[test]
    fn the_filter_reads_its_values_from_the_first_line() {
        let values = filter_values(&[variable("AWS", "AWS_SECRET_ACCESS_KEY", KEY)]);
        let input = format!("{}\nkey {KEY}\nmore\n", values.as_str());
        let mut output = Vec::new();
        filter_input(std::io::BufReader::new(Trickle(input.into_bytes(), 3)), &mut output).expect("filtered");
        assert_eq!(String::from_utf8(output).expect("text"), "key [secret AWS/AWS_SECRET_ACCESS_KEY]\nmore\n");
        let cut = values[..values.len() / 2].to_owned();
        let mut output = Vec::new();
        filter_input(std::io::BufReader::new(Trickle(cut.into_bytes(), 3)), &mut output).expect("filtered");
        assert_eq!(String::from_utf8(output).expect("text"), WITHHELD);
    }

    #[test]
    fn a_binary_value_is_hidden_raw_in_base64_and_in_hex() {
        let bytes: Vec<u8> = (0..48u8).map(|byte| byte.wrapping_mul(37) ^ 0xa5).collect();
        let p12 = SecretVariable {
            file: true,
            binary: true,
            ..variable("Android", "UPLOAD_P12", &base64::engine::general_purpose::STANDARD.encode(&bytes))
        };
        assert_eq!(p12.bytes().as_slice(), bytes.as_slice(), "decoded for the file");
        let hidden = b"[secret Android/UPLOAD_P12]";
        let redactor = Redactor::new(std::slice::from_ref(&p12));
        let mut raw = b"before ".to_vec();
        raw.extend_from_slice(&bytes);
        assert!(redactor.redact_bytes(&raw).windows(hidden.len()).any(|window| window == hidden), "raw bytes");
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(redactor.redact(&hex), "[secret Android/UPLOAD_P12]");
        assert_eq!(redactor.redact(&hex.to_uppercase()), "[secret Android/UPLOAD_P12]");
        for prefix in [&b""[..], b"x", b"xy"] {
            let mut data = prefix.to_vec();
            data.extend_from_slice(&bytes);
            for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
                let shown = redactor.redact(&engine.encode(&data)).into_owned();
                assert!(shown.contains("[secret Android/UPLOAD_P12]"), "{prefix:?}: {shown}");
            }
        }
        // Wrapped as openssl base64 and base64 -b 76 print it.
        let long: Vec<u8> = (0..300u32).map(|i| (i.wrapping_mul(151) ^ 0x5a) as u8).collect();
        let cert = SecretVariable { binary: true, ..variable("Android", "CERT", &base64::engine::general_purpose::STANDARD.encode(&long)) };
        let wrapped = Redactor::new(std::slice::from_ref(&cert));
        let encoded = base64::engine::general_purpose::STANDARD.encode(&long);
        for width in [64, 76] {
            let lines: Vec<&str> = encoded.as_bytes().chunks(width).map(|line| std::str::from_utf8(line).unwrap()).collect();
            let shown = wrapped.redact(&lines.join("\n")).into_owned();
            assert!(!lines.iter().any(|line| shown.contains(line)), "{width}: {shown}");
        }
        // A command's filter gets it marked binary, and hides the same.
        let values = filter_values(std::slice::from_ref(&p12));
        let mut output = Vec::new();
        filter(Trickle(raw.clone(), 5), &mut output, &values).unwrap();
        assert_eq!(output, [&b"before "[..], hidden].concat());
        let mut output = Vec::new();
        filter(Trickle(hex.into_bytes(), 3), &mut output, &values).unwrap();
        assert_eq!(output, hidden);
    }

    /// Bytes that look random (xorshift).
    fn noise(length: usize, mut seed: u64) -> Vec<u8> {
        (0..length)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 24) as u8
            })
            .collect()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// What's between `before` and `after` is only `hidden`, once or more.
    fn only_hidden(shown: &[u8], before: &[u8], after: &[u8], hidden: &[u8]) -> bool {
        let Some(middle) = shown.strip_prefix(before).and_then(|rest| rest.strip_suffix(after)) else { return false };
        !middle.is_empty() && middle.len() % hidden.len() == 0 && middle.chunks(hidden.len()).all(|chunk| chunk == hidden)
    }

    #[test]
    fn a_large_file_is_quick_to_take_in_and_hidden_every_way() {
        let bytes = noise(1024 * 1024 - 1, 0x9e37_79b9_7f4a_7c15);
        let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let blob = SecretVariable { file: true, binary: true, ..variable("Big", "BLOB", &encoded) };
        let redactor = Redactor::new(std::slice::from_ref(&blob));
        // Its forms aren't the automaton's patterns, which took GBs: only
        // a wrapped encoding's short last line is.
        let automaton = redactor.automaton.as_ref().map_or(0, AhoCorasick::memory_usage);
        assert!(automaton < 64 * 1024, "{automaton} bytes");
        assert!(redactor.replacements.len() <= 2, "{redactor:?}");
        // Another value taken in, or the same again, costs no rebuild of it.
        let again = redactor.with(std::slice::from_ref(&blob));
        assert!(Arc::ptr_eq(&again.pieces, &redactor.pieces));
        let hidden = "[secret Big/BLOB]";

        // Raw, whole and in part (head -c, a hexdump's slice).
        let raw = [&b"before "[..], &bytes, b" after"].concat();
        assert_eq!(redactor.redact_bytes(&raw).as_ref(), b"before [secret Big/BLOB] after");
        // A part cut off inside its pieces takes what's right beside it too.
        let part = [&b"x"[..], &bytes[5000..5100], b"y"].concat();
        assert_eq!(redactor.redact_bytes(&part).as_ref(), b"[secret Big/BLOB]");
        // Hex, base64 at each alignment, and wrapped as openssl and base64 print it.
        let hexed = hex(&bytes);
        assert_eq!(redactor.redact(&format!("{hexed}\n")), format!("{hidden}\n"));
        assert_eq!(redactor.redact(&hexed.to_uppercase()), hidden);
        assert_eq!(redactor.redact(&format!("= {} =", &hexed[999..1999])), hidden);
        for prefix in [&b""[..], b"x", b"xy"] {
            for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
                let data = engine.encode([prefix, &bytes].concat());
                let shown = redactor.redact(&data).into_owned();
                assert!(shown.contains(hidden) && shown.len() < 100, "{prefix:?}: {}", &shown[..shown.len().min(200)]);
            }
        }
        for width in [64, 76] {
            let lines: Vec<&str> = encoded.as_bytes().chunks(width).map(|line| std::str::from_utf8(line).unwrap()).collect();
            let shown = redactor.redact(&lines.join("\n")).into_owned();
            assert!(!lines.iter().any(|line| line.len() >= MIN_REDACTED && shown.contains(line)), "{width}");
        }
        // Plain stretches of it don't hide the same bytes elsewhere.
        let zeros = format!("{} 0000000000000000000000000000000000000000000000000000000000000000", "A".repeat(80));
        assert!(matches!(redactor.redact(&zeros), Cow::Borrowed(_)));

        // Streamed, as a command prints it, at any pace: nothing of it shows,
        // and what's around it does (a smaller file, as long a form all the same).
        let bytes = noise(100 * 1024, 7);
        let blob = SecretVariable {
            file: true,
            binary: true,
            ..variable("Big", "BLOB", &base64::engine::general_purpose::STANDARD.encode(&bytes))
        };
        let redactor = Redactor::new(std::slice::from_ref(&blob));
        let raw = [&b"before "[..], &bytes, b" after"].concat();
        let values = filter_values(std::slice::from_ref(&blob));
        for step in [7, 1000, 64 * 1024] {
            let mut output = Vec::new();
            filter(Trickle(raw.clone(), step), &mut output, &values).unwrap();
            assert!(
                only_hidden(&output, b"before ", b" after", hidden.as_bytes()),
                "{step}: {}",
                String::from_utf8_lossy(&output[..output.len().min(300)])
            );
            assert!(output.len() < 200, "{step}: {} bytes", output.len());
        }
        let text = format!("hex: {} done\n", hex(&bytes));
        let mut stream = StreamRedactor::new(Arc::new(redactor.clone()));
        let mut shown = String::new();
        for chunk in text.as_bytes().chunks(333) {
            shown.push_str(&stream.push(std::str::from_utf8(chunk).unwrap()));
            assert!(stream.held() < 4 * 1024, "{} held", stream.held());
        }
        shown.push_str(&stream.finish());
        assert_eq!(shown, format!("hex: {hidden} done\n"));
    }

    /// A long value with nothing to index (a run of one byte, "abab…") is
    /// found whole by a search, not built into the automaton, which took
    /// minutes for one 64 KiB run; and it's hidden all the same, in a
    /// stream too, split anywhere.
    #[test]
    fn a_long_value_with_nothing_to_index_is_quick_to_take_in_and_hidden() {
        use base64::Engine as _;
        for value in ["a".repeat(65_536), "ab".repeat(32_768), "xyz".repeat(2_000)] {
            let began = std::time::Instant::now();
            let redactor = Redactor::new(&[variable("Low", "LOW", &value)]);
            assert!(began.elapsed() < std::time::Duration::from_secs(5), "{:?}", began.elapsed());
            let automaton = redactor.automaton.as_ref().map_or(0, AhoCorasick::memory_usage);
            assert!(automaton < 64 * 1024, "{automaton} bytes");
            assert!(!redactor.plain.is_empty(), "{redactor:?}");
            let hidden = "[secret Low/LOW]";
            assert_eq!(redactor.redact(&format!("x {value} y")), format!("x {hidden} y"));
            let encoded = base64::engine::general_purpose::STANDARD_NO_PAD.encode(&value);
            // Its base64 as any value's: the characters it fixes, not a last
            // one that's partly whatever follows.
            let text = format!("b64 {encoded}.");
            let shown = redactor.redact(&text);
            assert!(shown.starts_with(&format!("b64 {hidden}")) && shown.len() < 30, "{shown}");
            // Short of the whole, it isn't the value.
            let part = &value[..value.len() - 1];
            assert_eq!(redactor.redact(part), part);
            assert!(redactor.longest() >= value.len(), "{}", redactor.longest());

            // Split anywhere, a stream holds back only an end that could
            // still become it, and shows it hidden once whole.
            let redactor = Arc::new(redactor);
            for chunk in [333, 4096, 70_000] {
                let mut stream = StreamRedactor::new(redactor.clone());
                let text = format!("start {value} end\n");
                let mut shown = String::new();
                for piece in text.as_bytes().chunks(chunk) {
                    shown.push_str(&stream.push(std::str::from_utf8(piece).unwrap()));
                    assert!(stream.held() < value.len(), "{} held", stream.held());
                }
                shown.push_str(&stream.finish());
                assert_eq!(shown, format!("start {hidden} end\n"), "{chunk}");
            }
            // An end that can't become it isn't held.
            let mut stream = StreamRedactor::new(redactor.clone());
            assert_eq!(stream.push("nothing like it\n"), "nothing like it\n");
        }
    }

    #[test]
    fn a_large_text_value_hides_its_lines_and_any_long_part() {
        let lines: Vec<String> = (0..400).map(|line| hex(&noise(20, line + 1))).collect();
        let value = lines.join("\n");
        assert!(value.len() >= LONG);
        let redactor = Redactor::new(&[variable("Creds", "JSON", &value)]);
        let hidden = "[secret Creds/JSON]";
        assert_eq!(redactor.redact(&format!("{value}\n")), format!("{hidden}\n"));
        assert_eq!(redactor.redact(&format!(": {} :", lines[123])), format!(": {hidden} :"));
        // A part cut off inside its pieces hides a piece's length beside it.
        let middle = &value[1000..3000];
        let around = format!("{}[{middle}]{}", "<".repeat(PIECE), ">".repeat(PIECE));
        let shown = redactor.redact(&around);
        assert_eq!(shown.trim_start_matches('<').trim_end_matches('>'), hidden, "{shown}");
        assert_eq!(redactor.redact(&format!("[{}]", &value[1024..2976])), hidden);
    }

    #[test]
    fn a_long_value_streamed_whole_hides_only_itself_and_in_part_the_rest() {
        let lines: Vec<String> = (0..400).map(|line| hex(&noise(20, line + 1))).collect();
        let value = lines.join("\n");
        let redactor = Arc::new(Redactor::new(&[variable("Creds", "JSON", &value)]));
        let streamed = |text: &str, chunk: usize| {
            let mut stream = StreamRedactor::new(redactor.clone());
            let mut out = String::new();
            for piece in text.as_bytes().chunks(chunk) {
                out.push_str(&stream.push(std::str::from_utf8(piece).expect("ascii")));
            }
            out + &stream.finish()
        };
        for chunk in [7, 100, 4096, 1 << 20] {
            // Other forms' parts in a piece of it may take what came
            // before in the same chunk; what follows it always shows.
            let whole = streamed(&format!("start\n{value}\ndone\n"), chunk);
            assert!(whole.ends_with("[secret Creds/JSON]\ndone\n") && whole.matches("[secret").count() == 1, "{chunk}: {whole}");
            let part = streamed(&format!("start\n{}\ndone\n", &value[..2000]), chunk);
            assert!(part.ends_with("[secret Creds/JSON]") && !part.contains(&value[1000..1032]), "{chunk}: {part}");
        }
    }

    #[test]
    fn redaction_is_shared_and_swappable() {
        let redaction = Redaction::default();
        let copy = redaction.clone();
        assert_eq!(copy.redact(KEY), KEY);
        redaction.set(redactor());
        assert_eq!(copy.redact(KEY), "[secret AWS/AWS_SECRET_ACCESS_KEY]");
        let wider = copy.current().with(&[variable("Mail", "RESEND_API_KEY", "re_123456789abcdef")]);
        assert_eq!(wider.redact(&format!("{KEY} re_123456789abcdef")), "[secret AWS/AWS_SECRET_ACCESS_KEY] [secret Mail/RESEND_API_KEY]");
    }
}
