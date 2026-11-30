use std::cmp::Ordering;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::errors::{AgentError, AgentFailure, Error, FsError};
use crate::secrets::{Length, Redactor};
use crate::text::utf16_len;
use crate::tools::bounded;
use crate::types::ToolResult;

/// `path.resolve(cwd, input)`: absolute and lexically normalized, never touching the filesystem.
pub fn resolve(cwd: &Path, input: &str) -> PathBuf {
    let joined = if Path::new(input).is_absolute() { PathBuf::from(input) } else { cwd.join(input) };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn escape(input: &str) -> Error {
    AgentError::new(AgentFailure::WorkspaceEscape { path: input.to_owned() }).into()
}

/// Check addressed paths and existing symlink targets. The shell uses the enclosing environment.
pub async fn workspace_path(cwd: &Path, input: &str) -> Result<PathBuf, Error> {
    let absolute = resolve(cwd, input);
    if !absolute.starts_with(cwd) {
        return Err(escape(input));
    }
    let root = tokio::fs::canonicalize(cwd).await.map_err(|error| Error::fs(error, "realpath", cwd))?;
    let mut existing = absolute.clone();
    loop {
        match tokio::fs::canonicalize(&existing).await {
            Ok(real) => return if real.starts_with(&root) { Ok(absolute) } else { Err(escape(input)) },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && existing != cwd => match existing.parent() {
                Some(parent) => existing = parent.to_path_buf(),
                None => return Err(Error::fs(error, "realpath", &existing)),
            },
            Err(error) => return Err(Error::fs(error, "realpath", &existing)),
        }
    }
}

/// UTF-8 with replacement characters, as `readFile(path, "utf8")`; a directory fails on `read` like Node.
pub async fn read_text(target: &Path) -> Result<String, Error> {
    Ok(String::from_utf8_lossy(&read_bytes(target).await?).into_owned())
}

async fn read_bytes(target: &Path) -> Result<Vec<u8>, Error> {
    match tokio::fs::read(target).await {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.raw_os_error() == Some(libc::EISDIR) => Err(FsError::new(error, "read", None, None).into()),
        Err(error) => Err(Error::fs(error, "open", target)),
    }
}

/// Writes `content` over `target` at once: into a new file beside it, then
/// renamed over it. The new file's name can't be guessed and it's made
/// only where nothing is (never through a file or link put there first).
pub async fn replace_file(target: &Path, content: &str) -> Result<(), Error> {
    use tokio::io::AsyncWriteExt;

    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|error| Error::fs(error, "mkdir", parent))?;
    }
    let (temp, mut file) = new_beside(target).await?;
    let written = match file.write_all(content.as_bytes()).await.and(file.flush().await) {
        Ok(()) => {
            drop(file);
            tokio::fs::rename(&temp, target).await.map_err(|error| Error::fs_rename(error, &temp, target))
        }
        Err(error) => Err(Error::fs(error, "write", &temp)),
    };
    if written.is_err() {
        let _ = tokio::fs::remove_file(&temp).await;
    }
    written
}

/// A new, empty file beside `target`, under a name no one can guess.
async fn new_beside(target: &Path) -> Result<(PathBuf, tokio::fs::File), Error> {
    let name = target.file_name().map_or_else(|| "file".into(), |name| name.to_string_lossy());
    let mut tries = 0;
    loop {
        let temp = target.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
        match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&temp).await {
            Ok(file) => return Ok((temp, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && tries < 3 => tries += 1,
            Err(error) => return Err(Error::fs(error, "open", &temp)),
        }
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                lines.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') { 2 } else { 1 };
                start = i;
            }
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

fn aborted(cancel: &CancellationToken) -> Result<(), Error> {
    if cancel.is_cancelled() { Err(Error::Aborted) } else { Ok(()) }
}

#[derive(Deserialize)]
struct ReadArgs {
    path: String,
    offset: Option<u64>,
    limit: Option<u64>,
}

pub async fn read_file(cwd: &Path, args: &Value, cancel: &CancellationToken, redactor: &Redactor) -> Result<ToolResult, Error> {
    let args: ReadArgs = serde_json::from_value(args.clone())?;
    let target = workspace_path(cwd, &args.path).await?;
    aborted(cancel)?;
    let bytes = read_bytes(&target).await?;
    Ok(render_read(args, &target, &bytes, redactor))
}

pub fn read_opened(args: &Value, target: &Path, bytes: &[u8], redactor: &Redactor) -> Result<ToolResult, Error> {
    Ok(render_read(serde_json::from_value(args.clone())?, target, bytes, redactor))
}

fn render_read(args: ReadArgs, target: &Path, bytes: &[u8], redactor: &Redactor) -> ToolResult {
    let offset = usize::try_from(args.offset.unwrap_or(1)).unwrap_or(usize::MAX).max(1);
    let limit = usize::try_from(args.limit.unwrap_or(200)).unwrap_or(usize::MAX);
    // Hidden whole before its lines are numbered and a window of them is
    // cut, so a value across lines or the window's edge shows no piece of
    // itself; every line keeps its number.
    let text = String::from_utf8_lossy(bytes);
    let text = redactor.redact_keeping_lines(&text);
    let lines = split_lines(&text);
    let end = lines.len().min((offset - 1).saturating_add(limit));
    let shown: Vec<String> =
        lines.get(offset - 1..end).unwrap_or(&[]).iter().enumerate().map(|(i, line)| format!("{}: {line}", offset + i)).collect();
    let text = format!("{}\n[Lines {offset}-{end} of {}]", bounded(redactor, &shown.join("\n")), lines.len());
    ToolResult::text(
        text,
        json!({"path": args.path, "absolute": target, "offset": offset, "end": end, "totalLines": lines.len(), "sourceBytes": bytes.len()}),
    )
}

#[derive(Deserialize)]
struct WriteArgs {
    path: String,
    content: String,
}

pub async fn write_file(cwd: &Path, args: &Value, cancel: &CancellationToken) -> Result<ToolResult, Error> {
    let args: WriteArgs = serde_json::from_value(args.clone())?;
    let target = workspace_path(cwd, &args.path).await?;
    aborted(cancel)?;
    let existed = tokio::fs::metadata(&target).await.is_ok();
    replace_file(&target, &args.content).await?;
    let text = format!("{} {} ({} characters).", if existed { "Replaced" } else { "Created" }, args.path, utf16_len(&args.content));
    Ok(ToolResult::text(text, json!({"path": args.path, "absolute": target, "existed": existed})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Edit {
    old_text: String,
    new_text: String,
    replace_all: Option<bool>,
}

#[derive(Deserialize)]
struct EditArgs {
    path: String,
    edits: Vec<Edit>,
}

fn invalid_edit(path: &str, reason: &str) -> Error {
    AgentError::new(AgentFailure::InvalidEdit { path: path.to_owned(), reason: reason.to_owned() }).into()
}

type Line<'a> = (usize, &'a str);

fn lines_at(text: &str) -> Vec<Line<'_>> {
    let mut start = 0;
    text.split('\n')
        .map(|line| {
            let at = start;
            start += line.len() + 1;
            (at, line)
        })
        .collect()
}

fn occurrences(text: &str, needle: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find(needle) {
        let start = from + found;
        starts.push(start);
        from = start + text[start..].chars().next().map_or(1, char::len_utf8);
    }
    starts
}

/// Whole-line windows equal to `old` once each line passes through `norm`; a trailing newline in `old` stays in the span.
fn line_windows(lines: &[Line], old: &str, norm: fn(&str) -> &str) -> Vec<Range<usize>> {
    let body = old.strip_suffix('\n');
    let wanted: Vec<&str> = body.unwrap_or(old).split('\n').map(norm).collect();
    let newline = usize::from(body.is_some());
    lines
        .windows(wanted.len() + newline)
        .filter(|window| window.iter().zip(&wanted).all(|((_, line), want)| norm(line) == *want))
        .map(|window| {
            let (last_start, last) = window[wanted.len() - 1];
            window[0].0..last_start + last.len() + newline
        })
        .collect()
}

fn bigrams(text: &str) -> Vec<(char, char)> {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut pairs: Vec<(char, char)> = chars.windows(2).map(|pair| (pair[0], pair[1])).collect();
    pairs.sort_unstable();
    pairs
}

fn dice(a: &[(char, char)], b: &[(char, char)]) -> f64 {
    let (mut i, mut j, mut shared) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            Ordering::Less => i += 1,
            Ordering::Greater => j += 1,
            Ordering::Equal => (i, j, shared) = (i + 1, j + 1, shared + 1),
        }
    }
    if a.is_empty() || b.is_empty() { 0.0 } else { 2.0 * shared as f64 / (a.len() + b.len()) as f64 }
}

fn not_found(original: &str, old: &str, redactor: &Redactor) -> String {
    let mut reason = String::from("oldText not found");
    let Some(first) = old.split('\n').find(|line| !line.trim().is_empty()) else { return reason };
    // The file hidden whole first, so a value across lines shows no piece.
    let hidden = redactor.redact_keeping_lines(original);
    let lines = lines_at(&hidden);
    let wanted = bigrams(first);
    let mut close: Vec<(f64, usize, &str)> = lines
        .iter()
        .enumerate()
        .map(|(index, (_, line))| (dice(&wanted, &bigrams(line)), index + 1, *line))
        .filter(|(score, ..)| *score >= 0.5)
        .collect();
    close.sort_by(|a, b| b.0.total_cmp(&a.0));
    let shown: Vec<String> = close
        .into_iter()
        .take(3)
        .map(|(_, number, line)| format!("\n  {number}: {}", redactor.quote(line, Length::Chars(120)).with_ellipsis()))
        .collect();
    if !shown.is_empty() {
        reason.push_str("; closest lines:");
        reason.push_str(&shown.concat());
    }
    reason
}

fn ambiguous(lines: &[Line], ranges: &[Range<usize>], qualifier: &str, advice: &str) -> String {
    let mut numbers: Vec<usize> = ranges.iter().map(|range| lines.partition_point(|(at, _)| *at <= range.start)).collect();
    numbers.dedup();
    let mut listed: Vec<String> = numbers.iter().take(10).map(usize::to_string).collect();
    if numbers.len() > 10 {
        listed.push("…".into());
    }
    format!("oldText matches {} times{qualifier}, at lines {}; {advice}", ranges.len(), listed.join(", "))
}

/// The ranges `old` replaces, and whether they matched only after ignoring whitespace.
fn locate(original: &str, lines: &[Line], old: &str, replace_all: bool, redactor: &Redactor) -> Result<(Vec<Range<usize>>, bool), String> {
    if old.is_empty() {
        return Err("oldText is empty".into());
    }
    if replace_all {
        let ranges: Vec<Range<usize>> = original.match_indices(old).map(|(start, _)| start..start + old.len()).collect();
        return if ranges.is_empty() { Err(not_found(original, old, redactor)) } else { Ok((ranges, false)) };
    }
    let ranges: Vec<Range<usize>> = occurrences(original, old).into_iter().map(|start| start..start + old.len()).collect();
    match ranges.len() {
        0 => {}
        1 => return Ok((ranges, false)),
        _ => return Err(ambiguous(lines, &ranges, "", "add surrounding context or set replaceAll")),
    }
    if old.trim().is_empty() {
        return Err(not_found(original, old, redactor));
    }
    let mut spans = line_windows(lines, old, str::trim_end);
    if spans.len() != 1 {
        spans = line_windows(lines, old, str::trim);
    }
    match spans.len() {
        0 => Err(not_found(original, old, redactor)),
        1 => Ok((spans, true)),
        _ => Err(ambiguous(lines, &spans, " after ignoring whitespace", "add surrounding context")),
    }
}

pub async fn edit_file(cwd: &Path, args: &Value, cancel: &CancellationToken, redactor: &Redactor) -> Result<ToolResult, Error> {
    let args: EditArgs = serde_json::from_value(args.clone())?;
    let target = workspace_path(cwd, &args.path).await?;
    aborted(cancel)?;
    let before = read_text(&target).await?;
    let newline = if before.contains("\r\n") { "\r\n" } else { "\n" };
    let original = before.replace("\r\n", "\n");
    let lines = lines_at(&original);
    let mut failures = Vec::new();
    let mut loose = Vec::new();
    let mut replacements = Vec::new();
    for (index, edit) in args.edits.iter().enumerate() {
        match locate(&original, &lines, &edit.old_text.replace("\r\n", "\n"), edit.replace_all == Some(true), redactor) {
            Ok((ranges, whitespace)) => {
                if whitespace {
                    loose.push(format!("edits[{index}]"));
                }
                let text = edit.new_text.replace("\r\n", "\n");
                replacements.extend(ranges.into_iter().map(|range| (range, index, text.clone())));
            }
            Err(reason) => failures.push(format!("edits[{index}]: {reason}")),
        }
    }
    replacements.sort_by_key(|(range, _, _)| range.start);
    let mut overlaps: Vec<(usize, usize)> = replacements
        .windows(2)
        .filter(|pair| pair[1].0.start < pair[0].0.end)
        .map(|pair| (pair[0].1.min(pair[1].1), pair[0].1.max(pair[1].1)))
        .collect();
    overlaps.sort_unstable();
    overlaps.dedup();
    failures.extend(overlaps.into_iter().map(|(a, b)| format!("edits[{a}] and edits[{b}]: replacement ranges overlap")));
    if !failures.is_empty() {
        return Err(invalid_edit(&args.path, &failures.join("\n")));
    }
    let mut after = original.clone();
    for (range, _, text) in replacements.iter().rev() {
        after.replace_range(range.clone(), text);
    }
    let after = after.replace('\n', newline);
    aborted(cancel)?;
    if read_text(&target).await? != before {
        return Err(invalid_edit(&args.path, "file changed while preparing the edit"));
    }
    tokio::fs::write(&target, &after).await.map_err(|error| Error::fs(error, "open", &target))?;
    // Shown hidden whole on both sides, before it's cut to fit: a value
    // across lines shows no piece of itself between the diff's marks.
    let diff = crate::tools::diff::two_files_patch(
        &args.path,
        &args.path,
        &redactor.redact_keeping_lines(&before),
        &redactor.redact_keeping_lines(&after),
    );
    let mut text = bounded(redactor, &diff);
    if !loose.is_empty() {
        text = format!("{} matched only after ignoring whitespace.\n{text}", loose.join(", "));
    }
    Ok(ToolResult::text(text, json!({"path": args.path, "absolute": target, "diff": diff})))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALUE: &str = "QZ81first-of-it-x7Kp\nQZ82second-of-it-m4Rt\nQZ83third-of-it-b9Lw";

    fn hiding() -> Redactor {
        Redactor::new(&[crate::secrets::SecretVariable {
            secret: "Cert".into(),
            variable: "CERT".into(),
            value: zeroize::Zeroizing::new(VALUE.into()),
            file: false,
            public: false,
            binary: false,
        }])
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_is_replaced_through_a_new_file_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("notes.md");
        std::fs::write(&target, "old").unwrap();
        // What a guess at the old temporary name would have caught.
        std::fs::write(dir.path().join("notes.md.tmp"), "planted").unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "untouched").unwrap();
        let other = dir.path().join("other.md");
        std::os::unix::fs::symlink(&victim, dir.path().join("other.md.tmp")).unwrap();

        replace_file(&target, "new").await.unwrap();
        replace_file(&other, "fresh").await.unwrap();

        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "fresh");
        assert!(!std::fs::symlink_metadata(&other).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(dir.path().join("notes.md.tmp")).unwrap(), "planted");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        assert!(std::fs::symlink_metadata(dir.path().join("other.md.tmp")).unwrap().file_type().is_symlink());
        let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["notes.md", "notes.md.tmp", "other.md", "other.md.tmp", "victim"], "nothing else left beside them");
    }

    fn said(result: &crate::types::ToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|part| match part {
                crate::types::ToolResultPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn pieces(text: &str) -> Vec<&'static str> {
        ["QZ81", "QZ82", "QZ83", "first-of", "second-of", "third-of"].into_iter().filter(|piece| text.contains(piece)).collect()
    }

    /// A value across lines is hidden in read_file's numbered window, in
    /// edit_file's diff and in its hint, wherever the window or the diff
    /// cuts it, and every line keeps its number.
    #[tokio::test]
    async fn a_value_across_lines_shows_no_piece_where_a_file_is_cut() {
        let dir = std::env::temp_dir().join(format!("fs-hide-{}-{}", std::process::id(), crate::clock::now_ms()));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("key.txt"), format!("one\n{VALUE}\nafter\nend\n")).expect("file");
        let redactor = hiding();
        let cancel = CancellationToken::new();
        for (offset, limit) in [(1, 200), (1, 2), (2, 1), (3, 1), (3, 2), (4, 3)] {
            let read = read_file(&dir, &json!({"path": "key.txt", "offset": offset, "limit": limit}), &cancel, &redactor).await.expect("read");
            let text = said(&read);
            assert!(pieces(&text).is_empty(), "{offset}/{limit}: {text}");
            assert_eq!(read.details["totalLines"], 7, "{offset}/{limit}");
        }
        let whole = read_file(&dir, &json!({"path": "key.txt"}), &cancel, &redactor).await.expect("read");
        let whole = said(&whole);
        assert!(whole.starts_with("1: one\n2: [secret Cert/CERT]\n3: \n4: \n5: after\n6: end"), "{whole}");

        let edit = json!({"path": "key.txt", "edits": [{"oldText": "after", "newText": "later"}]});
        let edited = edit_file(&dir, &edit, &cancel, &redactor).await.expect("edited");
        let shown = said(&edited);
        assert!(pieces(&shown).is_empty() && pieces(&edited.details.to_string()).is_empty(), "{shown}");
        let missing = json!({"path": "key.txt", "edits": [{"oldText": "QZ82second-of-it-m4RX", "newText": "x"}]});
        let refused = edit_file(&dir, &missing, &cancel, &redactor).await.expect_err("not found").to_string();
        assert!(pieces(&refused).is_empty(), "{refused}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
