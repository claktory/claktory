//! Sound files in the viewer (previews/audio.rs): an agent shows one as an
//! "audio" pane, the app reads it a range at a time with its length and
//! waveform, and one some players can't play (an Ogg Opus voice note)
//! comes as a copy every app plays, with the original's version.

use std::path::Path;

use crate::common::{Client, View, apply_request, create_agent, create_project, send_message, start, temp_dir};
use factory_protocol::v1::{self, AgentStatus, FilePreview, client_message, server_message::Body, view_node::Node};

/// A one-second Ogg Opus voice note: a 440 Hz tone, mono, 48 kHz.
const OPUS: &[u8] = include_bytes!("../fixtures/sound/tone.opus");

fn idle(view: &View, agent: &str) -> bool {
    let agent = view.agent(agent);
    agent.status() == AgentStatus::Idle && agent.queued_messages == 0
}

fn read(path: &Path, playable: bool, waveform: bool, offset: u64, max_bytes: u64) -> client_message::Body {
    client_message::Body::ReadFile(v1::ReadFile { path: path.display().to_string(), playable, waveform, offset, max_bytes, ..Default::default() })
}

fn content(body: Body) -> v1::FileContent {
    match body {
        Body::FileContent(content) => content,
        other => panic!("expected file content, got {other:?}"),
    }
}

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A WAV of a 440 Hz tone, 16-bit PCM, `channels` channels.
fn tone(rate: u32, channels: u16, seconds: f32) -> Vec<u8> {
    let frames = (rate as f32 * seconds) as u32;
    let data = frames * u32::from(channels) * 2;
    let mut bytes = [b"RIFF".as_slice(), &(36 + data).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes()].concat();
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    bytes.extend_from_slice(&(channels * 2).to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for frame in 0..frames {
        let sample = ((frame as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 12_000.0) as i16;
        for _ in 0..channels {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
    }
    bytes
}

/// The layout's panes, depth first, as "kind path".
fn panes(node: Option<&v1::ViewNode>) -> Vec<String> {
    fn walk(node: &v1::ViewNode, out: &mut Vec<String>) {
        match &node.node {
            Some(Node::Leaf(leaf)) => out.push(format!("{} {}", leaf.kind, leaf.path).trim().to_owned()),
            Some(Node::Split(split)) => split.children.iter().for_each(|child| walk(child, out)),
            None => {}
        }
    }
    let mut out = Vec::new();
    if let Some(node) = node {
        walk(node, &mut out);
    }
    out
}

/// What `factoryd audio` says of a sound file: its length in ms.
fn length(bytes: &[u8], extension: &str) -> u64 {
    let dir = temp_dir();
    let file = dir.join(format!("sound.{extension}"));
    std::fs::write(&file, bytes).expect("write");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_factoryd"))
        .args(["audio", "--extension", extension])
        .stdin(std::fs::File::open(&file).expect("open"))
        .output()
        .expect("factoryd audio");
    let said: serde_json::Value = serde_json::from_slice(&out.stderr).expect("JSON");
    said["duration_ms"].as_u64().unwrap_or_else(|| panic!("not decoded: {said}"))
}

/// The decoder, shut in, reads no file by its path, writes none, reaches
/// no network and starts no program, and still decodes an Opus voice note
/// from its standard input (Fugo's review).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_decoder_is_shut_in_and_still_decodes() {
    if crate::common::in_a_sandbox() {
        eprintln!("inside a sandbox the decoder can't shut itself in: skipped");
        return;
    }
    let dir = temp_dir();
    let secret = dir.join("secret.txt");
    std::fs::write(&secret, "the person's own file").expect("write");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("port").port().to_string();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_factoryd"))
        .args(["audio", "--probe", &secret.display().to_string(), &port])
        .output()
        .expect("factoryd audio --probe");
    let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
    assert_eq!(
        got,
        serde_json::json!({ "shut_in": true, "read": false, "listed": false, "wrote": false, "connected": false, "ran": false }),
        "everything a hostile file would try is refused"
    );
    assert!(!dir.join("written-by-the-decoder").exists());
    assert_eq!(length(OPUS, "ogg"), 1000);
}

/// A WAV every player plays comes as it is, a range at a time, with its
/// length and waveform when asked; and with them when it's unchanged.
#[tokio::test]
async fn a_sound_file_is_shown_and_read_with_its_length_and_waveform() {
    if crate::common::in_a_sandbox() {
        eprintln!("inside a sandbox the decoder can't shut itself in: skipped");
        return;
    }
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, workspace, _) = Client::connect(addr).await;
    let mut view = View { workspace, ..View::default() };
    let site = dir.join("site");
    apply_request(&mut client, &mut view, create_project("Site", &site)).await;
    apply_request(&mut client, &mut view, create_agent("site", "Builder", "")).await;
    let bytes = tone(44_100, 2, 2.0);
    std::fs::write(site.join("tone.wav"), &bytes).expect("write");
    let path = std::fs::canonicalize(site.join("tone.wav")).expect("path");

    apply_request(&mut client, &mut view, send_message("builder", r#"call show {"path":"tone.wav"}"#)).await;
    view.follow(&mut client, |view| idle(view, "builder")).await;
    assert_eq!(panes(view.agent("builder").layout.as_ref()), ["chat", &format!("audio {}", path.display())]);

    let played = content(client.request(read(&path, true, true, 0, 0)).await.body);
    assert_eq!(played.error, "");
    assert_eq!((played.mime.as_str(), played.preview(), played.data.as_slice()), ("audio/wav", FilePreview::None, bytes.as_slice()));
    assert_eq!((played.sha256.as_str(), played.duration_ms, played.waveform.len()), (sha(&bytes).as_str(), 2000, 200));
    assert!(played.waveform.iter().all(|level| *level > 240), "a steady tone is loud all along");

    // A range from an offset, with the whole file's hash; without the
    // waveform unless asked.
    let range = content(client.request(read(&path, true, false, 1000, 500)).await.body);
    assert_eq!((range.data.as_slice(), range.sha256.as_str(), range.duration_ms), (&bytes[1000..1500], played.sha256.as_str(), 2000));
    assert!(range.waveform.is_empty());
    let plain = content(client.request(read(&path, false, false, 0, 0)).await.body);
    assert_eq!((plain.mime.as_str(), plain.duration_ms, plain.waveform.len()), ("audio/wav", 0, 0));

    // The copy the app kept, opened again: no bytes, but its waveform.
    let again = client_message::Body::ReadFile(v1::ReadFile {
        path: path.display().to_string(),
        waveform: true,
        unless_sha256: played.sha256.clone(),
        ..Default::default()
    });
    let unchanged = content(client.request(again).await.body);
    assert!(unchanged.unchanged && unchanged.data.is_empty());
    assert_eq!((unchanged.duration_ms, unchanged.waveform), (2000, played.waveform));
}

/// An Ogg Opus voice note comes as a copy every app plays (AAC in an M4A
/// where Claktory has an encoder, else a WAV), read a range at a time, with
/// the original's version and size.
#[tokio::test]
async fn an_ogg_opus_voice_note_comes_as_a_copy_every_app_plays() {
    if crate::common::in_a_sandbox() {
        eprintln!("inside a sandbox the decoder can't shut itself in: skipped");
        return;
    }
    let dir = temp_dir();
    let (addr, factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;
    let path = dir.join("voice note.ogg");
    std::fs::write(&path, OPUS).expect("write");

    let first = content(client.request(read(&path, true, true, 0, 1000)).await.body);
    assert_eq!(first.error, "");
    assert_eq!(first.preview(), FilePreview::Made, "{first:?}");
    assert!(matches!(first.mime.as_str(), "audio/mp4" | "audio/wav"), "{}", first.mime);
    assert_eq!((first.sha256.as_str(), first.original_size), (sha(OPUS).as_str(), OPUS.len() as u64));
    assert!(first.duration_ms.abs_diff(1000) < 30, "{} ms", first.duration_ms);
    assert!(!first.waveform.is_empty());

    let mut copy = first.data.clone();
    while (copy.len() as u64) < first.size {
        let next = content(client.request(read(&path, true, false, copy.len() as u64, 1000)).await.body);
        assert_eq!((next.preview(), next.offset, next.sha256.as_str()), (FilePreview::Made, copy.len() as u64, first.sha256.as_str()));
        assert!(!next.data.is_empty());
        copy.extend(next.data);
    }
    let extension = if first.mime == "audio/mp4" { "m4a" } else { "wav" };
    assert!(length(&copy, extension).abs_diff(1000) < 100, "the copy plays the same second");
    let kept = factory.home().root().join("cache/previews").join(format!("{}.{extension}", first.sha256));
    assert_eq!(std::fs::read(&kept).expect("kept"), copy);

    // Asked again, the same copy; the original itself without `playable`.
    let again = content(client.request(read(&path, true, false, 0, 0)).await.body);
    assert_eq!(again.data, copy);
    let original = content(client.request(read(&path, false, false, 0, 0)).await.body);
    assert_eq!((original.mime.as_str(), original.preview(), original.data.as_slice()), ("audio/ogg", FilePreview::None, OPUS));
}

/// What can't be decoded comes as it is, marked as having no copy, with no
/// length or waveform.
#[tokio::test]
async fn a_damaged_sound_file_comes_as_it_is_without_a_copy() {
    let dir = temp_dir();
    let (addr, _factory) = start(&dir).await;
    let (mut client, _, _) = Client::connect(addr).await;
    let path = dir.join("broken.ogg");
    let mut broken = OPUS[..60].to_vec();
    broken.extend(std::iter::repeat_n(0x5a, 4000));
    std::fs::write(&path, &broken).expect("write");
    let read = content(client.request(read(&path, true, true, 0, 0)).await.body);
    assert_eq!(read.error, "");
    assert_eq!((read.mime.as_str(), read.data.as_slice()), ("audio/ogg", broken.as_slice()));
    assert_eq!((read.preview(), read.duration_ms, read.waveform.len()), (FilePreview::Unavailable, 0, 0));
}
