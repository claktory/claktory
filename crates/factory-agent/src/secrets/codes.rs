//! The codes Claktory makes that let whoever holds them in: a device's
//! pairing code (`factory://?t=…`, its `claktory://add?code=…` and
//! `https://claktory.com/pair#…` links, or percent-encoded), a pipe's
//! invite (`claktory-pipe://?…`), a move's receive code
//! (`claktory-move://?…`) and a computer's join code
//! (`claktory-worker:<base64url>`). A redactor that hides them
//! (`Redactor::with_codes`) hides every code in one of these shapes,
//! whichever Claktory made it, and tells its hook (`Redactor::on_code`) the
//! secret part of each, so the Claktory that made a live one can cancel it.
//! An org's join link (`https://<org>.claktory.com/join`) isn't one: it lets
//! no one in by itself.

use std::fmt;
use std::sync::{Arc, LazyLock};

use aho_corasick::{AhoCorasick, MatchKind};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use zeroize::Zeroizing;

/// What a code lets in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeKind {
    /// A device, to this Claktory.
    Pairing,
    /// Another Claktory's project, to a pipe.
    Pipe,
    /// This Claktory, moved to the computer that made the code.
    Move,
    /// A computer, as one of this Claktory's.
    Worker,
}

impl CodeKind {
    /// What shows where a code of this kind was.
    pub fn hidden(self) -> &'static str {
        match self {
            CodeKind::Pairing => "[pairing code hidden]",
            CodeKind::Pipe => "[pipe invite hidden]",
            CodeKind::Move => "[move code hidden]",
            CodeKind::Worker => "[worker code hidden]",
        }
    }
}

/// A code a redactor found: its kind and its secret part (a pairing code's
/// token, a pipe invite's or a move code's secret, a join code's token),
/// never the text around it.
#[derive(Clone, PartialEq, Eq)]
pub struct CodeSeen {
    pub kind: CodeKind,
    pub token: Zeroizing<String>,
}

impl fmt::Debug for CodeSeen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CodeSeen").field("kind", &self.kind).finish_non_exhaustive()
    }
}

/// What a redactor calls with each code it hides (`Redactor::on_code`),
/// while it redacts: it must return at once, taking no lock a redactor's
/// caller may hold.
pub type OnCode = Arc<dyn Fn(CodeSeen) + Send + Sync>;

/// How a shape holds its secret part.
#[derive(Clone, Copy)]
enum Form {
    /// The query after the scheme holds it as `name=`.
    Query(&'static str),
    /// A pairing code, percent-encoded whole.
    Encoded,
    /// `claktory://add?code=<pairing code, percent-encoded>`.
    Add,
    /// The base64url of a join code's JSON, whose `t` it is.
    Worker,
}

/// A shape a code takes: how it starts (matched whatever the case), its
/// kind and form, and whether it's the pairing page's address, which takes
/// what comes before it (`PAGE_SCHEMES`).
struct Shape {
    start: String,
    kind: CodeKind,
    form: Form,
    page: bool,
}

/// The schemes a Claktory app opens: each takes a pairing code bare
/// (`claktory://?t=…`) or in an add link.
const APP_SCHEMES: [&str; 3] = ["claktory", "claktory-dev", "claktory-debug"];

/// The pairing page's address, where a link to it starts.
const PAGE: &str = "claktory.com/pair#";

/// What may come before the pairing page's address and goes with it.
const PAGE_SCHEMES: [&str; 2] = ["https://", "http://"];

/// Every shape, and each again as JSON may write it, with `\/` for `/`.
static SHAPES: LazyLock<Vec<Shape>> = LazyLock::new(|| {
    let mut shapes: Vec<(String, CodeKind, Form)> =
        vec![("factory://".into(), CodeKind::Pairing, Form::Query("t")), ("factory%3a%2f%2f".into(), CodeKind::Pairing, Form::Encoded)];
    for scheme in APP_SCHEMES {
        shapes.push((format!("{scheme}://add"), CodeKind::Pairing, Form::Add));
        shapes.push((format!("{scheme}://?"), CodeKind::Pairing, Form::Query("t")));
    }
    shapes.extend([
        (PAGE.to_owned(), CodeKind::Pairing, Form::Query("t")),
        ("claktory-pipe://".into(), CodeKind::Pipe, Form::Query("s")),
        ("claktory-move://".into(), CodeKind::Move, Form::Query("s")),
        ("claktory-worker:".into(), CodeKind::Worker, Form::Worker),
    ]);
    let escaped: Vec<_> =
        shapes.iter().filter(|(start, _, _)| start.contains('/')).map(|(start, kind, form)| (escape(start), *kind, *form)).collect();
    shapes
        .into_iter()
        .chain(escaped)
        .map(|(start, kind, form)| Shape { page: start == PAGE || start == escape(PAGE), start, kind, form })
        .collect()
});

/// `text` as JSON may write it, each `/` escaped.
fn escape(text: &str) -> String {
    text.replace('/', "\\/")
}

/// What may come before the pairing page's address, as written and escaped.
fn page_schemes() -> impl Iterator<Item = String> {
    PAGE_SCHEMES.iter().flat_map(|scheme| [(*scheme).to_owned(), escape(scheme)])
}

/// A shape counts only with this much after its start: less is how docs
/// and code write one (`factory://?t=<token>`, `"claktory-worker:"`), never
/// a code.
const LEAST_RUN: usize = 16;

/// A stream holds back a shape that reaches its end for at most this many
/// bytes; one that goes on longer is hidden as far as it came.
const HOLD: usize = 8192;

static STARTS: LazyLock<AhoCorasick> = LazyLock::new(|| {
    AhoCorasick::builder()
        .ascii_case_insensitive(true)
        .match_kind(MatchKind::Standard)
        .build(SHAPES.iter().map(|shape| &shape.start))
        .expect("the code shapes make an automaton")
});

/// How each code can begin: each shape's start, the pairing page's with
/// what may come before it too.
static BEGINNINGS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let pages =
        SHAPES.iter().filter(|shape| shape.page).flat_map(|shape| page_schemes().map(move |scheme| format!("{scheme}{}", shape.start)));
    SHAPES.iter().map(|shape| shape.start.clone()).chain(pages).collect()
});

/// Whether `byte` goes on a code: what a URL holds unescaped, and `%`.
/// Whitespace, quotes, `<`, `>`, brackets and anything not ASCII end it.
fn in_code(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~%:/?#@!$&*+,;=".contains(&byte)
}

/// Where the code that goes on from `from` ends.
fn run_end(bytes: &[u8], from: usize) -> usize {
    bytes[from..].iter().position(|&byte| !in_code(byte)).map_or(bytes.len(), |length| from + length)
}

/// A shape found in some bytes: where it is, its kind, and its secret part
/// when it could be read.
pub(super) struct Found {
    pub start: usize,
    pub end: usize,
    pub kind: CodeKind,
    pub token: Option<Zeroizing<String>>,
}

/// Every code in `bytes`, in order of where it starts (they may overlap: an
/// add link holds an encoded code).
pub(super) fn find(bytes: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    for hit in STARTS.find_overlapping_iter(bytes) {
        let Shape { kind, form, .. } = SHAPES[hit.pattern().as_usize()];
        let end = run_end(bytes, hit.end());
        if end - hit.end() < LEAST_RUN {
            continue;
        }
        let start = start_of(bytes, &hit);
        let token = token(form, &bytes[hit.start()..hit.end()], &bytes[hit.end()..end]);
        found.push(Found { start, end, kind, token });
    }
    found
}

/// Where the code `hit` starts: the pairing page's link with what came
/// before its address (`PAGE_SCHEMES`).
fn start_of(bytes: &[u8], hit: &aho_corasick::Match) -> usize {
    let start = hit.start();
    if !SHAPES[hit.pattern().as_usize()].page {
        return start;
    }
    page_schemes()
        .find(|scheme| start >= scheme.len() && bytes[start - scheme.len()..start].eq_ignore_ascii_case(scheme.as_bytes()))
        .map_or(start, |scheme| start - scheme.len())
}

/// Where the end of `bytes` could still become, or go on with, a code once
/// more comes: the start of the earliest such end, or `bytes.len()`.
pub(super) fn undecided(bytes: &[u8]) -> usize {
    let mut held = bytes.len();
    for hit in STARTS.find_overlapping_iter(bytes) {
        if run_end(bytes, hit.end()) == bytes.len() && bytes.len() - hit.start() < HOLD {
            held = held.min(start_of(bytes, &hit));
        }
    }
    for start in BEGINNINGS.iter() {
        let start = start.as_bytes();
        let longest = (start.len() - 1).min(bytes.len());
        if let Some(length) = (1..=longest).rev().find(|&length| bytes[bytes.len() - length..].eq_ignore_ascii_case(&start[..length])) {
            held = held.min(bytes.len() - length);
        }
    }
    held
}

/// The secret part of a code that starts `start` and goes on with `run`.
fn token(form: Form, start: &[u8], run: &[u8]) -> Option<Zeroizing<String>> {
    let run = std::str::from_utf8(run).ok()?;
    let found = match form {
        Form::Query(name) => value(run, name)?,
        Form::Encoded => {
            let whole = Zeroizing::new([start, run.as_bytes()].concat());
            let decoded = percent_decode(std::str::from_utf8(&whole).ok()?);
            pairing_token(&decoded)?
        }
        Form::Add => pairing_token(&value(run, "code")?)?,
        Form::Worker => {
            let body: String = run.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
            let body = Zeroizing::new(body);
            let json = Zeroizing::new(URL_SAFE_NO_PAD.decode(body.as_bytes()).ok()?);
            let mut code: serde_json::Value = serde_json::from_slice(&json).ok()?;
            let token = code.get("t").and_then(|token| token.as_str()).map(|token| Zeroizing::new(token.to_owned()));
            super::wipe(&mut code);
            token?
        }
    };
    (!found.is_empty()).then_some(found)
}

/// A pairing code's token: `t` in its query.
fn pairing_token(code: &str) -> Option<Zeroizing<String>> {
    let query = code.get(..10).filter(|scheme| scheme.eq_ignore_ascii_case("factory://")).map(|_| &code[10..])?;
    value(query, "t")
}

/// The value of `name` in a query (`?a=1&b=2`, or `a=1&b=2` after a `#`),
/// percent-decoded.
fn value(query: &str, name: &str) -> Option<Zeroizing<String>> {
    query.split(['?', '&', '#']).find_map(|part| part.strip_prefix(name)?.strip_prefix('=')).map(percent_decode)
}

/// `text` with each `%XX` made the byte it stands for.
fn percent_decode(text: &str) -> Zeroizing<String> {
    let bytes = text.as_bytes();
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len()));
    let mut at = 0;
    while at < bytes.len() {
        let pair = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match pair {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    Zeroizing::new(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;

    use zeroize::Zeroizing;

    use super::{CodeKind, CodeSeen, URL_SAFE_NO_PAD};
    use crate::secrets::{Redactor, SecretVariable, StreamRedactor};
    use crate::types::{Message, ToolResult, ToolResultPart, UserContent, UserMessage, UserPart};
    use base64::Engine;

    const TOKEN: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
    const SECRET: &str = "4b227777d4dd1fc61c6f884f48641d02b4d121d3fd328cb08b5531fcacdabf8a";

    fn pairing() -> String {
        format!("factory://?t={TOKEN}&name=Ana%27s%20Claktory&e=k51qzi5uqu5dl&color=teal&r=https%3A%2F%2Frelay.example%2F")
    }

    fn worker() -> String {
        let json = format!(r#"{{"e":"k51qzi5uqu5dl","c":"prime","t":"{SECRET}"}}"#);
        format!("claktory-worker:{}", URL_SAFE_NO_PAD.encode(json))
    }

    /// Each shape, its kind, and its secret part.
    fn shapes() -> Vec<(String, CodeKind, &'static str)> {
        let encoded = crate::secrets::percent_encoded(pairing().as_bytes(), true);
        let encoded = std::str::from_utf8(&encoded).expect("ascii").to_owned();
        vec![
            (pairing(), CodeKind::Pairing, TOKEN),
            (format!("claktory://add?code={encoded}"), CodeKind::Pairing, TOKEN),
            (format!("claktory://add?code={}", encoded.to_lowercase()), CodeKind::Pairing, TOKEN),
            (encoded.clone(), CodeKind::Pairing, TOKEN),
            (format!("https://claktory.com/pair#t={TOKEN}&name=Ana&e=k51qzi5uqu5dl"), CodeKind::Pairing, TOKEN),
            (format!("claktory-pipe://?w={TOKEN}&s={SECRET}&e=k51qzi5uqu5dl&x=1767225600&p=Launch%20plans"), CodeKind::Pipe, SECRET),
            (format!("claktory-move://?s={SECRET}&e=k51qzi5uqu5dl&m=server&v=v0.1.34&o=linux&h=x86_64"), CodeKind::Move, SECRET),
            (worker(), CodeKind::Worker, SECRET),
            // The apps' own schemes take a bare code too, and the dev apps'.
            (format!("claktory://?t={TOKEN}&e=k51qzi5uqu5dl"), CodeKind::Pairing, TOKEN),
            (format!("claktory-dev://?t={TOKEN}&e=k51qzi5uqu5dl"), CodeKind::Pairing, TOKEN),
            (format!("claktory-debug://add?code={encoded}"), CodeKind::Pairing, TOKEN),
            // As JSON may write them.
            (format!("factory:\\/\\/?t={TOKEN}&name=Home"), CodeKind::Pairing, TOKEN),
            (format!("https:\\/\\/claktory.com\\/pair#t={TOKEN}&name=Ana"), CodeKind::Pairing, TOKEN),
            (format!("claktory-pipe:\\/\\/?s={SECRET}&e=k51qzi5uqu5dl"), CodeKind::Pipe, SECRET),
        ]
    }

    /// What a hook was told.
    type Told = Arc<Mutex<Vec<(CodeKind, String)>>>;

    /// A redactor hiding codes, and what its hook was told.
    fn hiding(live: &[(CodeKind, &str)]) -> (Redactor, Told) {
        let told = Arc::new(Mutex::new(Vec::new()));
        let hook = told.clone();
        let live: Vec<_> = live.iter().map(|(kind, code)| (*kind, Zeroizing::new((*code).to_owned()))).collect();
        let redactor = Redactor::default()
            .with_codes(&live)
            .on_code(Arc::new(move |seen: CodeSeen| hook.lock().push((seen.kind, seen.token.to_string()))));
        (redactor, told)
    }

    #[test]
    fn every_shape_is_hidden_and_its_secret_part_told() {
        for (code, kind, token) in shapes() {
            let (redactor, told) = hiding(&[]);
            for (before, after, shown) in
                [("Here: ", "", ""), ("open <", "> now", "> now"), ("(\"", "\")", "\")"), ("", ".\nNext", "\nNext")]
            {
                assert_eq!(redactor.redact(&format!("{before}{code}{after}")), format!("{before}{}{shown}", kind.hidden()), "{code}");
            }
            let told = told.lock();
            assert!(!told.is_empty() && told.iter().all(|seen| *seen == (kind, token.to_owned())), "{code}: {told:?}");
        }
    }

    #[test]
    fn codes_are_hidden_in_what_a_model_reads_and_in_streams() {
        let (redactor, told) = hiding(&[]);
        for (code, kind, _) in shapes() {
            let mut said = Message::User(UserMessage::text(format!("pair with {code} please"), 0));
            assert!(redactor.redact_message(&mut said));
            let Message::User(user) = &said else { unreachable!() };
            assert!(
                matches!(&user.content, UserContent::Parts(parts) if parts == &[UserPart::Text { text: format!("pair with {} please", kind.hidden()) }])
            );
            let mut result = ToolResult::text(format!("cat code.txt\n{code}\n"), serde_json::json!({ "code": code }));
            redactor.redact_result(&mut result);
            assert!(matches!(&result.content[0], ToolResultPart::Text { text } if *text == format!("cat code.txt\n{}\n", kind.hidden())));
            assert_eq!(result.details["code"], kind.hidden());
            for chunk in [1, 3, 7, 64, 4096] {
                let mut stream = StreamRedactor::new(Arc::new(redactor.clone()));
                let text = format!("log: {code}\ndone\n");
                let mut out = String::new();
                for piece in text.as_bytes().chunks(chunk) {
                    out.push_str(&stream.push(std::str::from_utf8(piece).expect("ascii")));
                }
                out.push_str(&stream.finish());
                assert_eq!(out, format!("log: {}\ndone\n", kind.hidden()), "{chunk}: {code}");
            }
        }
        assert!(told.lock().iter().all(|(_, token)| token == TOKEN || token == SECRET));
    }

    #[test]
    fn a_live_code_is_hidden_alone_and_told_with_its_kind() {
        let (redactor, told) = hiding(&[(CodeKind::Pairing, TOKEN), (CodeKind::Move, SECRET)]);
        assert_eq!(redactor.redact(&format!("token {TOKEN}, secret {SECRET}")), "token [pairing code hidden], secret [move code hidden]");
        assert_eq!(*told.lock(), [(CodeKind::Pairing, TOKEN.to_owned()), (CodeKind::Move, SECRET.to_owned())]);
        // In the forms a value is hidden in too.
        assert!(redactor.redact(&format!("in base64: {}", URL_SAFE_NO_PAD.encode(TOKEN))).starts_with("in base64: [pairing code hidden]"));
        // Kept as values are added, and the hook with them.
        let wider = redactor.with(&[SecretVariable {
            secret: "Mail".into(),
            variable: "KEY".into(),
            value: "re_123456789abcdef".to_owned().into(),
            file: false,
            public: false,
            binary: false,
        }]);
        assert_eq!(wider.redact(&format!("{TOKEN} re_123456789abcdef")), "[pairing code hidden] [secret Mail/KEY]");
        assert_eq!(told.lock().len(), 4);
        // Live codes replaced: the old one is no longer hidden alone.
        let (now, _) = hiding(&[(CodeKind::Pipe, SECRET)]);
        assert_eq!(now.redact(&format!("{TOKEN} {SECRET}")), format!("{TOKEN} [pipe invite hidden]"));
    }

    #[test]
    fn what_only_looks_like_a_code_shows() {
        let (redactor, told) = hiding(&[]);
        for text in [
            // A file's hash, and a commit's.
            format!("sha256 {TOKEN}  claktory.dmg"),
            "commit 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b".to_owned(),
            // An org's join link lets no one in.
            "Join at https://acme.claktory.com/join or claktory://join?link=https%3A%2F%2Facme.claktory.com%2Fjoin".to_owned(),
            // How docs and code write one.
            "A code reads factory://?t=<token>&name=…, a join code claktory-worker:<base64url>.".to_owned(),
            r#"format!("factory://?t={token}&name={}", name); const CODE_PREFIX: &str = "claktory-worker:";"#.to_owned(),
            "~/.claktory-worker/trees and ~/.claktory-move/receive.log, ALPN claktory-worker/1".to_owned(),
            "https://claktory.com/pair and https://claktory.com/download".to_owned(),
        ] {
            assert_eq!(redactor.redact(&text), text);
        }
        assert!(told.lock().is_empty());
        // A redactor not asked to hide codes hides none.
        assert_eq!(Redactor::default().redact(&pairing()), pairing());
        assert!(Redactor::default().is_empty() && !redactor.is_empty());
    }

    #[test]
    fn a_stream_holds_back_only_what_could_still_be_a_code() {
        let (redactor, _) = hiding(&[]);
        let mut stream = StreamRedactor::new(Arc::new(redactor));
        assert_eq!(stream.push("plain text, then fact"), "plain text, then ");
        assert_eq!(stream.push("s\n"), "facts\n");
        assert_eq!(stream.push("claktory-pipe://?w=1"), "");
        assert_eq!(stream.push(" short\n"), "claktory-pipe://?w=1 short\n");
        assert_eq!(stream.held(), 0);
    }
}
