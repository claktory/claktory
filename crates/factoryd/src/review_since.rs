//! What changed in a review card's file since the person last looked: the
//! file as it read when they last answered on a review of it (any agent's
//! card, any answer), kept by path, with its text for a text file so the
//! changes can be shown (AskPerson.review_since, DiffReviewFile). Opening,
//! previewing or fetching a file ahead counts for nothing: only an answer
//! says they looked.

use std::ops::Range;
use std::sync::Arc;

use factory_protocol::v1;
use pulldown_cmark::{Event, Options, Parser};
use rusqlite::{OptionalExtension as _, params};

use crate::annotations::anchor::{Doc, Quote, string};
use crate::factory::{Factory, RequestError};
use crate::transcript::now_ms;

pub(crate) const SCHEMA: &str = "
-- What each reviewed file held when the person last answered on a review
-- of it (review_since.rs), by its path as the card names it.
CREATE TABLE review_seen (
    path TEXT PRIMARY KEY,
    -- crate::review_watch::fingerprint then: '<size>:<sha256>'.
    print TEXT NOT NULL,
    at INTEGER NOT NULL,
    -- Its text then, for a text file up to 2 MB; null for any other.
    text TEXT
);
";

/// The most text kept to show changes in: the most a text file can be
/// reviewed at.
const TEXT_MOST: u64 = 2_000_000;

/// A card's AskPerson.review_since from what it read of `review_seen`:
/// when the person last answered on its file, that version's fingerprint
/// and whether its text is kept, each null unless the file the card was
/// last marked at differs from it.
pub(crate) fn since(at: Option<i64>, print: Option<String>, kept: Option<bool>) -> Option<v1::ReviewSince> {
    let (at, print) = (at?, print?);
    let sha = print.split_once(':').map_or(print.as_str(), |(_, sha)| sha);
    Some(v1::ReviewSince { seen_ms: at, seen_sha256: sha.to_owned(), diffable: kept.unwrap_or(false) })
}

/// The file at `path`'s fingerprint and, for a text file small enough, its
/// text: what's kept of it.
fn read(path: &str) -> (String, Option<String>) {
    let print = crate::review_watch::fingerprint(path);
    let small = std::fs::metadata(path).is_ok_and(|meta| meta.len() <= TEXT_MOST);
    let text = small
        .then(|| std::fs::read(path).ok())
        .flatten()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|text| !text.contains('\0'));
    (print, text)
}

/// The person answered on a review of `path`: it reads now as they last
/// looked at it. Other cards waiting on the same file show it.
pub(crate) async fn looked(factory: &Arc<Factory>, path: String) {
    if path.is_empty() {
        return;
    }
    let file = path.clone();
    let Ok((print, text)) = tokio::task::spawn_blocking(move || read(&file)).await else { return };
    if print.is_empty() {
        return;
    }
    let others = {
        let db = factory.store.db();
        let kept = db.execute(
            "INSERT INTO review_seen (path, print, at, text) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (path) DO UPDATE SET print = ?2, at = ?3, text = ?4",
            params![path, print, now_ms(), text],
        );
        if let Err(error) = kept {
            tracing::warn!(%path, %error, "couldn't keep what a reviewed file held");
            return;
        }
        crate::store::query(&db, "SELECT id, agent FROM asks WHERE state = 'pending' AND review = ?1", [&path], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })
        .unwrap_or_default()
    };
    for (id, agent) in others {
        crate::extensions::ask::show(factory, &agent, id, false);
    }
}

/// DiffReviewFile: the changes in review card `seq`'s file since the
/// version its review_since names.
pub(crate) async fn diff(factory: &Arc<Factory>, request: &v1::DiffReviewFile) -> Result<v1::ReviewFileDiff, RequestError> {
    let refused = |why: &str| RequestError::Ask(why.to_owned());
    let card = crate::extensions::ask::card_at(factory, &request.agent_id, request.seq).await?;
    if !card.review_since.is_some_and(|since| since.diffable) {
        return Err(refused("This file hasn't changed since you last answered on it, or its changes can't be shown."));
    }
    let path = card.review_path;
    let seen: Option<String> = factory
        .store
        .db()
        .query_row("SELECT text FROM review_seen WHERE path = ?1", [&path], |row| row.get(0))
        .optional()
        .map_err(|error| refused(&format!("Couldn't read what the file was: {error}")))?
        .flatten();
    let Some(seen) = seen else { return Err(refused("What the file was when you last answered on it isn't kept.")) };
    let file = path.clone();
    let (print, now) = tokio::task::spawn_blocking(move || read(&file)).await.map_err(|error| refused(&error.to_string()))?;
    let Some(now) = now else { return Err(refused("The file isn't text it can show changes in now.")) };
    let sha = print.split_once(':').map_or(print.as_str(), |(_, sha)| sha).to_owned();
    Ok(v1::ReviewFileDiff { sha256: sha, changes: changes(&seen, &now, &path) })
}

/// The changes from `before` to `after`, the text of the file at `path`
/// now, line by line, each placed in a Markdown file's formatted view too,
/// unless it changes only how the file is written there (`## Steps` for
/// `## Steps ##`): the formatted view shows no change.
pub(crate) fn changes(before: &str, after: &str, path: &str) -> Vec<v1::ReviewChange> {
    let (old_lines, new_lines): (Vec<&str>, Vec<&str>) = (before.split_inclusive('\n').collect(), after.split_inclusive('\n').collect());
    let ops = similar::capture_diff_slices(similar::Algorithm::Myers, &old_lines, &new_lines);
    let doc = Doc::of(after, path);
    let shapes = doc.projection.is_some().then(|| (Shapes::of(before, &old_lines), Shapes::of(after, &new_lines)));
    // The UTF-16 offset where each line of `after` starts, and its end.
    let mut starts = vec![0usize];
    let mut unit = 0usize;
    for character in after.chars() {
        unit += character.len_utf16();
        if character == '\n' {
            starts.push(unit);
        }
    }
    let line_start = |line: usize| starts.get(line).copied().unwrap_or(unit);
    let mut changes = Vec::new();
    for op in &ops {
        let (old, new) = (op.old_range(), op.new_range());
        if matches!(op, similar::DiffOp::Equal { .. }) {
            continue;
        }
        let shown_alike = shapes.as_ref().is_some_and(|(then, now)| then.around(&old) == now.around(&new));
        let rendered = doc.projection.as_ref().filter(|_| !shown_alike).and_then(|projection| {
            let source: Range<usize> = line_start(new.start)..line_start(new.end);
            if new.is_empty() {
                let at = projection.shown_from(&(source.start..unit)).map_or(projection.text.len(), |shown| shown.start);
                return Some(anchor(&projection.text, &(at..at)));
            }
            projection.shown_from(&source).map(|shown| anchor(&projection.text, &shown))
        });
        changes.push(v1::ReviewChange {
            first_line: u32::try_from(new.start + 1).unwrap_or(u32::MAX),
            lines: u32::try_from(new.len()).unwrap_or(u32::MAX),
            removed: u32::try_from(old.len()).unwrap_or(u32::MAX),
            rendered,
        });
    }
    changes
}

/// A Markdown file's top-level blocks as its formatted view shows them,
/// whatever their markup, each with the lines it spans.
struct Shapes<'a> {
    blocks: Vec<(Range<usize>, Vec<Event<'a>>)>,
}

impl<'a> Shapes<'a> {
    fn of(text: &'a str, lines: &[&str]) -> Shapes<'a> {
        let mut line_of = Vec::with_capacity(text.len() + 1);
        for (line, written) in lines.iter().enumerate() {
            line_of.extend(std::iter::repeat_n(line, written.len()));
        }
        line_of.push(lines.len());
        let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        let (mut blocks, mut depth, mut shape, mut words) = (Vec::new(), 0usize, Vec::new(), String::new());
        let said = |shape: &mut Vec<Event<'a>>, words: &mut String| {
            if !words.is_empty() {
                shape.push(Event::Text(std::mem::take(words).into()));
            }
        };
        for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
            match event {
                Event::Text(ref written) => words.push_str(written),
                Event::SoftBreak => words.push(' '),
                Event::Start(_) | Event::End(_) => {
                    depth = if matches!(event, Event::Start(_)) { depth + 1 } else { depth.saturating_sub(1) };
                    said(&mut shape, &mut words);
                    shape.push(event);
                }
                _ => {
                    said(&mut shape, &mut words);
                    shape.push(event);
                }
            }
            if depth == 0 {
                said(&mut shape, &mut words);
                let first = line_of[range.start.min(text.len())];
                let last = line_of[range.end.saturating_sub(1).clamp(range.start, text.len())];
                blocks.push((first..last.max(first) + 1, std::mem::take(&mut shape)));
            }
        }
        Shapes { blocks }
    }

    /// The blocks the lines `lines` touch, with a line either side, so a
    /// line that joins or parts blocks counts.
    fn around(&self, lines: &Range<usize>) -> Vec<&[Event<'a>]> {
        let (start, end) = (lines.start.saturating_sub(1), lines.end + 1);
        self.blocks.iter().filter(|(spans, _)| spans.start < end && start < spans.end).map(|(_, shape)| shape.as_slice()).collect()
    }
}

fn anchor(text: &[u16], range: &Range<usize>) -> v1::TextAnchor {
    let quote = Quote::of(text, range);
    v1::TextAnchor {
        start: i32::try_from(range.start).unwrap_or(i32::MAX),
        end: i32::try_from(range.end).unwrap_or(i32::MAX),
        exact: string(&quote.exact),
        prefix: string(&quote.prefix),
        suffix: string(&quote.suffix),
        first_line: 0,
        last_line: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::changes;

    /// Each change says where it is in the file as it reads now and how
    /// many old lines it took; a removal has no lines of its own; in
    /// Markdown each is placed in the formatted text as comments are.
    #[test]
    fn changes_are_lines_of_the_file_now_and_places_in_its_formatted_text() {
        let before = "# Plan\n\nShip on Monday.\n\nTell Ana.\n\nOld note.\n";
        let after = "# Plan\n\nShip on **Tuesday**.\n\nTell Ana.\n\nAsk Bea first.\n";
        let found = changes(before, after, "/tmp/plan.md");
        let lines: Vec<(u32, u32, u32)> = found.iter().map(|change| (change.first_line, change.lines, change.removed)).collect();
        assert_eq!(lines, [(3, 1, 1), (7, 1, 1)]);
        let shown: Vec<String> = found.iter().map(|change| change.rendered.clone().expect("shown").exact).collect();
        assert_eq!(shown, ["Ship on Tuesday.", "Ask Bea first."]);

        let removed = changes("a\nb\nc\n", "a\nc\n", "/tmp/notes.md");
        assert_eq!(removed.iter().map(|change| (change.first_line, change.lines, change.removed)).collect::<Vec<_>>(), [(2, 0, 1)]);
        let gap = removed[0].rendered.clone().expect("a place for the gap");
        assert_eq!((gap.start, gap.end, gap.suffix.as_str()), (2, 2, "c"));

        let plain = changes("one\ntwo\n", "one\nthree\nfour\n", "/tmp/notes.txt");
        assert_eq!(plain.iter().map(|change| (change.first_line, change.lines, change.removed)).collect::<Vec<_>>(), [(2, 2, 1)]);
        assert!(plain[0].rendered.is_none());
    }

    /// A change only to how the Markdown is written still shows in its text,
    /// but has no place in the formatted view, which reads as before.
    #[test]
    fn a_change_the_formatted_view_doesnt_show_has_no_place_there() {
        let unseen = |before: &str, after: &str| {
            let found = changes(before, after, "/tmp/plan.md");
            assert!(!found.is_empty(), "{before:?} → {after:?}");
            found.iter().all(|change| change.rendered.is_none())
        };
        assert!(unseen("# Plan\n\n## Steps\n\nGo.\n", "# Plan\n\n## Steps ##\n\nGo.\n"));
        assert!(unseen("Steps\n=====\n\nGo.\n", "# Steps\n\nGo.\n"));
        assert!(unseen("1. Ask\n2. Book\n3. Wait for Pam\n", "1. Ask\n2. Book\n2. Wait for Pam\n"));
        assert!(unseen("Ship *soon*.\n", "Ship _soon_.\n"));
        assert!(unseen("Go.\n", "Go.\n\n"));

        assert!(!unseen("## Steps\n\nGo.\n", "# Steps\n\nGo.\n"), "another level");
        assert!(!unseen("Ship on Monday.\n", "Ship on **Monday**.\n"), "bold");
        assert!(!unseen("3. Ask\n4. Book\n", "2. Ask\n4. Book\n"), "the list's first number");
        assert!(!unseen("One.\n\nTwo.\n", "One.\nTwo.\n"), "two paragraphs made one");
        let mixed = changes("## Steps\n\nShip on Monday.\n", "## Steps ##\n\nShip on Tuesday.\n", "/tmp/plan.md");
        let shown: Vec<Option<String>> = mixed.iter().map(|change| change.rendered.clone().map(|at| at.exact)).collect();
        assert_eq!(shown, [None, Some("Ship on Tuesday.".to_owned())]);
    }
}
