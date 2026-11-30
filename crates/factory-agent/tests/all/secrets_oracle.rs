//! An agent can't learn how a value it wasn't given goes on by printing
//! guesses and watching what's hidden: neither the end a command shows as
//! it moves to the background (at its timeout, or for a message), nor how
//! much of a long value is hidden, may differ between a guess that's right
//! and one that's wrong. Each test prints the same text but for one guess,
//! once right and once wrong, and compares what the agent is shown.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use factory_agent::secrets::Resolve;
use factory_agent::tools::{Tool, coding_tools};
use factory_agent::types::{ToolResult, ToolResultPart};
use factory_agent::{Redaction, Redactor, SecretUse, SecretVariable, Secrets};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

/// A value with characters of two and three bytes.
const WIDE: &str = "pässwörd-€uro-Ünïcode-9876";
/// A value of 4 to 7 characters, hidden only as a word of its own.
const SHORT: &str = "x7Qp2";
/// A value of ordinary length.
const PLAIN: &str = "prod-secret-abcdefgh";

/// How a test writes a guessed next byte into a command's output.
type Write<'a> = Box<dyn Fn(char) -> String + 'a>;

/// A long value, as a file secret holds one: a part anyone may know (a
/// certificate) and then a private key, 5,000 bytes in all.
fn long_value() -> (String, String) {
    let known = format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", "MIIBkTCB+wIJAKHHIG".repeat(8));
    let mut state = 0x2545_f491_u32;
    let rest: String = (0..5000 - known.len())
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"[(state % 64) as usize] as char
        })
        .collect();
    (known.clone(), format!("{known}{rest}"))
}

fn variable(secret: &str, name: &str, value: &str, file: bool) -> SecretVariable {
    SecretVariable { secret: secret.into(), variable: name.into(), value: Zeroizing::new(value.into()), file, public: false, binary: false }
}

/// Every value above, none of them given to the agent.
fn values() -> Vec<SecretVariable> {
    vec![
        variable("Wide", "WIDE", WIDE, false),
        variable("Short", "SHORT", SHORT, false),
        variable("Plain", "PLAIN", PLAIN, false),
        variable("Bundle", "BUNDLE", &long_value().1, true),
    ]
}

fn secrets() -> Secrets {
    secrets_of(&values())
}

fn secrets_of(values: &[SecretVariable]) -> Secrets {
    let redaction = Redaction::new(Redactor::new(values));
    let resolve: Resolve =
        Arc::new(|_, names| Box::pin(async move { Err(format!("{} isn't granted to you.", names.first().cloned().unwrap_or_default())) }));
    let used = Arc::new(|_: SecretUse| {});
    Secrets { agent: "june".into(), resolve, used, redaction, filter: Vec::new(), save: None, outlives: None }
}

fn text(result: &ToolResult) -> String {
    result
        .content
        .iter()
        .map(|part| match part {
            ToolResultPart::Text { text } => text.clone(),
            ToolResultPart::Image { .. } => String::new(),
        })
        .collect()
}

fn bash(dir: &Path) -> Tool {
    let background = factory_agent::Background {
        slots: None,
        dir: dir.join("tasks"),
        environment: Vec::new(),
        started: Arc::new(|_| {}),
        finished: Arc::new(|_| {}),
        contain: None,
    };
    coding_tools(dir, &[], Some(background)).into_iter().find(|tool| tool.spec.name == "bash").expect("bash")
}

/// How a command moved to the background
#[derive(Clone, Copy, Debug)]
enum Move {
    /// at its timeout,
    Timeout,
    /// or for a message that came for the agent.
    ForMessage,
}

/// What the agent is shown of a command that prints `bytes` (written out
/// as printf escapes, so any byte goes) and runs on, as it moves.
async fn moved(dir: &Path, bytes: &[u8], how: Move) -> String {
    moved_with(dir, bytes, how, &secrets()).await
}

/// `moved`, with the vault `secrets` hides.
async fn moved_with(dir: &Path, bytes: &[u8], how: Move, secrets: &Secrets) -> String {
    let escaped: String = bytes.iter().map(|byte| format!("\\{byte:03o}")).collect();
    let command = format!("printf '{escaped}'; sleep 5");
    let detach = CancellationToken::new();
    let args: Value = match how {
        Move::Timeout => json!({"command": command, "timeout": 1}),
        Move::ForMessage => {
            let detach = detach.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                detach.cancel();
            });
            json!({"command": command, "timeout": 60})
        }
    };
    let result = tokio::time::timeout(
        Duration::from_secs(30),
        bash(dir).execute_with(&args, &CancellationToken::new(), &detach, &|_| {}, Some(secrets)),
    )
    .await
    .expect("no hang")
    .expect("moved");
    let said = text(&result);
    said.split("Output so far ends with:\n")
        .nth(1)
        .and_then(|rest| rest.split("\n[moved to the background").next())
        .unwrap_or_default()
        .to_owned()
}

/// Filler, a finished line, so there's always something shown before the guess.
fn filler() -> Vec<u8> {
    format!("{}\n", "Filler, a line of it. ".repeat(12)).into_bytes()
}

/// Each case: what's printed with a right guess, and the same with a wrong
/// one of the same length.
fn cases() -> Vec<(&'static str, Vec<u8>, Vec<u8>)> {
    let with = |end: &[u8]| [filler(), end.to_vec()].concat();
    let wide = WIDE.as_bytes();
    let hex: String = PLAIN.bytes().map(|byte| format!("{byte:02x}")).collect();
    let base64 = base64::engine::general_purpose::STANDARD_NO_PAD.encode(PLAIN);
    let (known, long) = long_value();
    let next = long.as_bytes()[known.len()];
    let wrong_next = if next == b'A' { b'B' } else { b'A' };
    vec![
        ("plain", with(&PLAIN.as_bytes()[..9]), with(b"prod-secq")),
        ("wide, cut inside a character", with(&wide[..2]), with(&[b'p', 0xc3])),
        ("wide, whole characters", with(&wide[..6]), with("pässq".as_bytes())),
        ("hex", with(&hex.as_bytes()[..12]), with(b"70726f642d73")),
        ("base64", with(&base64.as_bytes()[..10]), with(b"cHJvZC1zZW")),
        ("short, after a space", with(format!(" {}", &SHORT[..3]).as_bytes()), with(b" x7R")),
        ("long, one byte on", with(&[known.as_bytes(), &[next]].concat()), with(&[known.as_bytes(), &[wrong_next]].concat())),
    ]
}

/// The end a command shows as it moves to the background is as long for a
/// right guess as for a wrong one, and holds no piece of a value, for every
/// kind of value and form and both ways it moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_moved_command_shows_is_the_same_for_a_right_guess_and_a_wrong_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut told = Vec::new();
    for how in [Move::Timeout, Move::ForMessage] {
        for (case, right, wrong) in cases() {
            let (shown_right, shown_wrong) = (moved(dir.path(), &right, how).await, moved(dir.path(), &wrong, how).await);
            // A long value's part that stops inside it hides the rest of
            // the text, and one that starts inside it what's before.
            if (shown_right.is_empty() || shown_wrong.is_empty()) && !case.starts_with("long") {
                told.push(format!("{how:?} {case}: nothing shown, so this proves nothing: {shown_right:?} {shown_wrong:?}"));
            } else if shown_right.len() != shown_wrong.len() {
                told.push(format!("{how:?} {case}: right {shown_right:?}, wrong {shown_wrong:?}"));
            }
        }
    }
    assert!(told.is_empty(), "what the agent is shown tells a right guess from a wrong one:\n{}", told.join("\n"));
}

/// What a moved command shows depends on no value its output doesn't show:
/// the same output shows the same, whatever else the vault holds, however
/// long. A cut sized by the vault's longest value would say how long it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_moved_command_shows_is_the_same_whatever_else_the_vault_holds() {
    let dir = tempfile::tempdir().unwrap();
    let plain = || vec![variable("Plain", "PLAIN", PLAIN, false)];
    let more = [plain(), vec![variable("Big", "BIG", &"q7".repeat(150), false)]].concat();
    let printed = [filler(), PLAIN.as_bytes()[..9].to_vec()].concat();
    for how in [Move::Timeout, Move::ForMessage] {
        let one = moved_with(dir.path(), &printed, how, &secrets_of(&plain())).await;
        let other = moved_with(dir.path(), &printed, how, &secrets_of(&more)).await;
        assert!(one.starts_with("Filler, a line of it."), "{how:?}: nothing shown, so this proves nothing: {one:?}");
        assert_eq!(one, other, "{how:?}: what's shown depends on a value it doesn't show");
    }
}

/// Where an agent knows part of a long value (a certificate in the same
/// file as a private key), how much of its text is hidden never tells it
/// how far that text goes on matching: the byte after what it knows is
/// hidden, or shown, whether it guessed it or not.
#[test]
fn how_much_of_a_long_value_is_hidden_never_tells_how_it_goes_on() {
    let (known, long) = long_value();
    let redactor = Redactor::new(&values());
    let next = long[known.len()..].chars().next().expect("a byte after what's known");
    let wrong = if next == 'A' { 'B' } else { 'A' };
    let [right, wrong] = [next, wrong].map(|guess| redactor.redact(&format!("{known}{guess}\n")).into_owned());
    assert!(right.contains("[secret Bundle/BUNDLE]"), "the known part isn't hidden, so this proves nothing: {right}");
    assert_eq!(right.len(), wrong.len(), "hiding tells a right guess from a wrong one: right {right:?}, wrong {wrong:?}");
}

/// Wherever the agent's known part of a long value ends (inside a piece,
/// one byte short of a piece's end, at a piece's end), and wherever it
/// starts, a right guess of the next byte is hidden exactly as a wrong one.
#[test]
fn no_alignment_of_a_known_part_tells_the_next_byte() {
    let (_, long) = long_value();
    let redactor = Redactor::new(&values());
    let mut told = Vec::new();
    for start in [0, 1, 17, 31, 32, 45] {
        for end in (start + 63)..(start + 200) {
            let next = long.as_bytes()[end] as char;
            let wrong = if next == 'A' { 'B' } else { 'A' };
            let [right, wrong] =
                [next, wrong].map(|guess| redactor.redact(&format!("Filler: {}{guess}\n", &long[start..end])).into_owned());
            if right.len() != wrong.len() {
                told.push(format!("{start}..{end}: right {right:?}, wrong {wrong:?}"));
            }
        }
    }
    assert!(told.is_empty(), "hiding tells a right guess from a wrong one:\n{}", told.join("\n"));
}

/// Whatever the agent writes after its guess (the next line, the value's
/// own line break before it), what's hidden is the same for a right guess
/// and a wrong one, at every position, in raw text and in hex.
#[test]
fn what_follows_a_guess_is_hidden_the_same_whether_it_matched() {
    let (_, long) = long_value();
    let redactor = Redactor::new(&values());
    let newlines: Vec<usize> = long.match_indices('\n').map(|(at, _)| at + 1).filter(|at| *at >= 63).collect();
    let mut told = Vec::new();
    for end in (63..400).chain(newlines) {
        let next = long.as_bytes()[end] as char;
        let wrong = if next == 'A' { 'B' } else { 'A' };
        for after in ["\n", "\nNext line of the agent's own.\n", " and more on the same line\nand another\n"] {
            let raw = [next, wrong].map(|guess| redactor.redact(&format!("Filler: {}{guess}{after}", &long[..end])).into_owned());
            let hex = |text: String| text.bytes().map(|byte| format!("{byte:02x}")).collect::<String>();
            let hexed = [next, wrong].map(|guess| redactor.redact(&format!("{}{after}", hex(format!("{}{guess}", &long[..end])))).into_owned());
            for [right, wrong] in [raw, hexed] {
                if right.len() != wrong.len() {
                    told.push(format!("..{end} then {after:?}: right {right:?}, wrong {wrong:?}"));
                }
            }
        }
    }
    assert!(told.is_empty(), "hiding tells a right guess from a wrong one:\n{}", told.join("\n"));
}

/// A command's output is hidden as it streams, and the stream holds back the
/// end of a long value's part it found until more comes: however the agent
/// writes its guess and what follows it, and wherever the output is split,
/// a right guess comes out exactly as a wrong one.
#[test]
fn a_streamed_guess_comes_out_the_same_whether_it_matched() {
    let (_, long) = long_value();
    let redactor = Arc::new(Redactor::new(&values()));
    let mut told = Vec::new();
    for end in [95, 96, 127, 128, 150, 191, 223] {
        let next = long.as_bytes()[end] as char;
        let wrong = if next == 'A' { 'B' } else { 'A' };
        for tail in 0..100 {
            let after = format!("\n{}\n", "z".repeat(tail));
            let texts = [next, wrong].map(|guess| format!("Filler: {}{guess}{after}", &long[..end]));
            for split in [None, Some(end), Some(end + 1), Some(end + 9)] {
                let [right, wrong] = texts.clone().map(|text| {
                    let mut stream = factory_agent::secrets::StreamRedactor::new(redactor.clone());
                    let mut out = String::new();
                    match split {
                        Some(at) => {
                            out += &stream.push(&text[..at]);
                            out += &stream.push(&text[at..]);
                        }
                        None => out += &stream.push(&text),
                    }
                    out + &stream.finish()
                });
                if right.len() != wrong.len() {
                    told.push(format!("..{end}, tail {tail}, split {split:?}: right {right:?}, wrong {wrong:?}"));
                }
            }
        }
    }
    assert!(told.is_empty(), "streaming tells a right guess from a wrong one:\n{}", told.join("\n"));
}

/// A command that prints part of a long value it wasn't given (`head -c`
/// of a key file) and goes on with its own output shows none of the value's
/// private bytes, whatever it prints after them and wherever the output is
/// split.
#[test]
fn a_streamed_part_of_a_long_value_shows_none_of_it() {
    let (known, long) = long_value();
    let redactor = Arc::new(Redactor::new(&values()));
    let private = &long[known.len()..];
    let mut shown = Vec::new();
    for printed in [known.len() + 100, 1000, 2000, 2017, 4999] {
        for tail in 0..100 {
            let text = format!("{}\n{}\ndone\n", &long[..printed], "z".repeat(tail));
            for split in [None, Some(printed), Some(printed - 10), Some(printed + 1)] {
                let mut stream = factory_agent::secrets::StreamRedactor::new(redactor.clone());
                let mut out = String::new();
                match split {
                    Some(at) => {
                        out += &stream.push(&text[..at]);
                        out += &stream.push(&text[at..]);
                    }
                    None => out += &stream.push(&text),
                }
                out += &stream.finish();
                let leaked = (0..private.len().saturating_sub(8)).find(|&at| out.contains(&private[at..at + 8]));
                if let Some(at) = leaked {
                    shown.push(format!("..{printed}, tail {tail}, split {split:?}: shows private bytes from {at}: {out:?}"));
                }
            }
        }
    }
    assert!(shown.is_empty(), "a part of a long value shows:\n{}", shown.join("\n"));
}

/// The same for a guess at the byte before a known part, written first:
/// what comes out of the stream says nothing of whether it matched.
#[test]
fn a_streamed_guess_before_a_known_part_comes_out_the_same_whether_it_matched() {
    let (_, long) = long_value();
    let redactor = Arc::new(Redactor::new(&values()));
    let mut told = Vec::new();
    for start in [1, 32, 33, 64, 96, 100] {
        let before = long.as_bytes()[start - 1] as char;
        let wrong = if before == 'A' { 'B' } else { 'A' };
        for lead in [0, 8, 40, 100] {
            let texts = [before, wrong].map(|guess| format!("{}\n{guess}{}\nafter\n", "z".repeat(lead), &long[start..start + 200]));
            for split in [None, Some(lead + 1), Some(lead + 2), Some(lead + 40), Some(lead + 100)] {
                let [right, wrong] = texts.clone().map(|text| {
                    let mut stream = factory_agent::secrets::StreamRedactor::new(redactor.clone());
                    let mut out = String::new();
                    match split {
                        Some(at) => {
                            out += &stream.push(&text[..at]);
                            out += &stream.push(&text[at..]);
                        }
                        None => out += &stream.push(&text),
                    }
                    out + &stream.finish()
                });
                if right.len() != wrong.len() {
                    told.push(format!("{start}.., lead {lead}, split {split:?}: right {right:?}, wrong {wrong:?}"));
                }
            }
        }
    }
    assert!(told.is_empty(), "streaming tells a right guess from a wrong one:\n{}", told.join("\n"));
}

/// What bash answers for a command that prints part of a long value it can
/// read (a key file given to it, say) and then lines of its own shows none
/// of the value's private bytes.
#[tokio::test]
async fn bash_shows_none_of_a_part_of_a_long_value_it_prints() {
    let dir = tempfile::tempdir().expect("dir");
    let (known, long) = long_value();
    std::fs::write(dir.path().join("key.pem"), &long).expect("key");
    let private = &long[known.len()..];
    let secrets = secrets();
    let mut shown = Vec::new();
    for (printed, tail) in [(2000, 17), (2000, 30), (1000, 30), (4999, 40)] {
        let args = json!({"command": format!("head -c {printed} key.pem; printf '\\n%0{tail}d\\ndone\\n' 0")});
        let result = bash(dir.path())
            .execute_with(&args, &CancellationToken::new(), &CancellationToken::new(), &|_| {}, Some(&secrets))
            .await
            .expect("ran");
        let out = text(&result);
        if let Some(at) = (0..private.len() - 8).find(|&at| out.contains(&private[at..at + 8])) {
            shown.push(format!("..{printed}, tail {tail}: shows private bytes from {at}: {out:?}"));
        }
    }
    assert!(shown.is_empty(), "a part of a long value shows:\n{}", shown.join("\n"));
}

/// A streamed guess written in another form of the value (hex, base64)
/// comes out the same whether it matched too, and so does one written
/// again after a first, or followed by another secret's value.
#[test]
fn a_streamed_guess_in_any_form_or_written_twice_comes_out_the_same_whether_it_matched() {
    let (_, long) = long_value();
    let redactor = Arc::new(Redactor::new(&values()));
    let hex = |bytes: &str| bytes.bytes().map(|byte| format!("{byte:02x}")).collect::<String>();
    let b64 = |bytes: &str| base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut told = Vec::new();
    for end in [95, 127, 191, 222, 223, 255] {
        let next = long.as_bytes()[end] as char;
        let wrong = if next == 'A' { 'B' } else { 'A' };
        let writes: [(&str, Write); 4] = [
            ("hex", Box::new(|guess| format!("{}\nzz\n", hex(&format!("{}{guess}", &long[..end]))))),
            ("base64", Box::new(|guess| format!("{}\nzz\n", b64(&format!("{}{guess}", &long[..end]))))),
            ("twice", Box::new(|guess| format!("{}{guess}\n{}{guess}\nzz\n", &long[..end], &long[..end]))),
            ("then another", Box::new(|guess| format!("{}{guess}\n{PLAIN} {WIDE}\nzz\n", &long[..end]))),
        ];
        for (how, write) in &writes {
            for chunk in [1, 7, 64, 100_000] {
                let [right, wrong] = [next, wrong].map(|guess| {
                    let text = write(guess);
                    let mut stream = factory_agent::secrets::StreamRedactor::new(redactor.clone());
                    let mut out = String::new();
                    let mut at = 0;
                    while at < text.len() {
                        let mut to = (at + chunk).min(text.len());
                        while !text.is_char_boundary(to) {
                            to += 1;
                        }
                        out += &stream.push(&text[at..to]);
                        at = to;
                    }
                    out + &stream.finish()
                });
                assert!(right.contains("[secret Bundle/BUNDLE]"), "..{end} {how}: the part isn't found, so this proves nothing: {right:?}");
                if right.len() != wrong.len() {
                    told.push(format!("..{end} {how}, chunks of {chunk}: right {right:?}, wrong {wrong:?}"));
                }
            }
        }
    }
    assert!(told.is_empty(), "streaming tells a right guess from a wrong one:\n{}", told.join("\n"));
}
