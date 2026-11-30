//! POST /images/load: the image archive is kept whole in factoryd's own
//! folder first, and loaded only when every name it would give is the
//! agent's (`claktory-<id>/…`), so a load can't replace an image anyone
//! else runs. Names are read from each of the archive's records of them:
//! Docker's `manifest.json` and `repositories` and an OCI layout's
//! `index.json`, wherever they're repeated.

use std::io::Read;
use std::path::{Path, PathBuf};

use bytes::Bytes;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::{Request, Response};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::engine::{self, Engine};
use super::proxy::Body;
use super::rules::{self, Names, Refused};

/// What's left free on the disk while an archive is kept: a load that
/// would leave less is refused.
const LEAVE_FREE: u64 = 5 << 30;

/// The most one of an archive's name records may hold.
const RECORD_MOST: u64 = 16 << 20;

fn refused(why: impl Into<String>) -> Refused {
    Refused::Forbidden(why.into())
}

/// Keeps the archive in `spool`, checks its names and loads it.
pub(crate) async fn forward(
    engine: &Engine,
    names: &Names,
    spool: &Path,
    head: hyper::http::request::Parts,
    mut body: Incoming,
    query: &[(String, String)],
) -> Result<Response<Body>, Refused> {
    if let Some((key, _)) = query.iter().find(|(key, _)| !matches!(key.as_str(), "quiet" | "platform")) {
        return Err(refused(format!("Claktory doesn't let agents' commands load an image with \"{key}\": it isn't a setting agents may use.")));
    }
    tokio::fs::create_dir_all(spool).await.map_err(|error| refused(format!("Claktory couldn't keep the image: {error}")))?;
    let room = free(spool).saturating_sub(LEAVE_FREE);
    let path = spool.join(format!("load-{}.tar", random_name()));
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .read(true)
        .open(&path)
        .await
        .map_err(|error| refused(format!("Claktory couldn't keep the image: {error}")))?;
    // Unnamed from here on: it goes when it's closed, whatever happens.
    let _ = tokio::fs::remove_file(&path).await;
    let mut kept: u64 = 0;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|error| refused(format!("The image didn't arrive: {error}")))?;
        let Ok(data) = frame.into_data() else { continue };
        kept += data.len() as u64;
        if kept > room {
            return Err(refused("Claktory doesn't let agents' commands load an image this big: it would leave less than 5 GB free on this computer."));
        }
        file.write_all(&data).await.map_err(|error| refused(format!("Claktory couldn't keep the image: {error}")))?;
    }
    file.flush().await.map_err(|error| refused(format!("Claktory couldn't keep the image: {error}")))?;
    let std_file = file.try_clone().await.map_err(|error| refused(error.to_string()))?.into_std().await;
    let found = tokio::task::spawn_blocking(move || names_in(std_file)).await.map_err(|error| refused(error.to_string()))?;
    let found = found.map_err(|why| refused(format!("Claktory couldn't read this image archive's names ({why}), so it isn't loaded.")))?;
    if let Some(name) = found.iter().find(|name| !names.image(name)) {
        return Err(rules::image_named(name, names).err().unwrap_or_else(|| refused("This image archive names an image of someone else's.")));
    }
    use tokio::io::AsyncSeekExt as _;
    file.seek(std::io::SeekFrom::Start(0)).await.map_err(|error| refused(error.to_string()))?;
    let chunks = futures_util::stream::unfold(Some(file), |file| async move {
        let mut file = file?;
        let mut buffer = vec![0u8; 256 << 10];
        match file.read(&mut buffer).await {
            Ok(0) => None,
            Ok(read) => {
                buffer.truncate(read);
                Some((Ok(Frame::data(Bytes::from(buffer))), Some(file)))
            }
            Err(error) => Some((Err(Box::new(error) as Box<dyn std::error::Error + Send + Sync>), None)),
        }
    });
    let mut outgoing = Request::builder().method(head.method).uri(match rules::query_text(query) {
        query if query.is_empty() => head.uri.path().to_owned(),
        query => format!("{}?{query}", head.uri.path()),
    });
    for (name, value) in &head.headers {
        if name != header::CONTENT_LENGTH && name != header::TRANSFER_ENCODING {
            outgoing = outgoing.header(name, value);
        }
    }
    let outgoing = outgoing
        .header(header::CONTENT_LENGTH, HeaderValue::from(kept))
        .body(StreamBody::new(chunks).boxed())
        .map_err(|error| refused(error.to_string()))?;
    let mut sender = engine::connect::<Body>(&engine.socket).await.map_err(refused)?;
    let response = sender.send_request(outgoing).await.map_err(|error| refused(format!("Docker didn't answer: {error}")))?;
    Ok(response.map(|body| body.map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>).boxed()))
}

fn random_name() -> String {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).expect("random numbers");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The bytes free on `place`'s disk.
fn free(place: &Path) -> u64 {
    nix_free(place).unwrap_or(0)
}

#[allow(clippy::useless_conversion, reason = "statvfs's field types differ between macOS and Linux")]
fn nix_free(place: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::ffi::CString::new(place.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs is plain data, for statvfs to fill.
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a valid C string and `stats` is a statvfs to fill.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stats) } != 0 {
        return None;
    }
    Some(u64::from(stats.f_bavail).saturating_mul(u64::from(stats.f_frsize)))
}

/// Every name an image archive gives: plain or gzip-compressed tar.
pub(crate) fn names_in(mut file: std::fs::File) -> Result<Vec<String>, String> {
    let mut magic = [0u8; 2];
    let read = file.read(&mut magic).map_err(|error| error.to_string())?;
    use std::io::Seek as _;
    file.seek(std::io::SeekFrom::Start(0)).map_err(|error| error.to_string())?;
    if read == 2 && magic == [0x1f, 0x8b] {
        names_in_tar(flate2::read::GzDecoder::new(file))
    } else if read == 2 && (magic == [0x42, 0x5a] || magic == [0xfd, 0x37] || magic == [0x28, 0xb5]) {
        Err("only a plain or gzip-compressed archive is read".to_owned())
    } else {
        names_in_tar(file)
    }
}

fn names_in_tar(reader: impl Read) -> Result<Vec<String>, String> {
    let mut archive = tar::Archive::new(reader);
    let mut names = Vec::new();
    for entry in archive.entries().map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path: PathBuf = entry.path().map_err(|error| error.to_string())?.into_owned();
        let record = path.strip_prefix("./").unwrap_or(&path).to_string_lossy().into_owned();
        if !matches!(record.as_str(), "manifest.json" | "repositories" | "index.json") {
            continue;
        }
        let mut text = Vec::new();
        entry.take(RECORD_MOST + 1).read_to_end(&mut text).map_err(|error| error.to_string())?;
        if text.len() as u64 > RECORD_MOST {
            return Err(format!("its {record} is too big"));
        }
        let value: Value = serde_json::from_slice(&text).map_err(|_| format!("its {record} isn't JSON"))?;
        names.extend(record_names(&record, &value)?);
    }
    Ok(names)
}

/// The names one record gives.
fn record_names(record: &str, value: &Value) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    match record {
        "manifest.json" => {
            for image in value.as_array().ok_or("its manifest.json isn't a list")? {
                for tag in image["RepoTags"].as_array().into_iter().flatten() {
                    names.push(tag.as_str().ok_or("a name in its manifest.json isn't text")?.to_owned());
                }
            }
        }
        "repositories" => {
            for (repository, tags) in value.as_object().ok_or("its repositories isn't an object")? {
                for tag in tags.as_object().ok_or("its repositories isn't read")?.keys() {
                    names.push(format!("{repository}:{tag}"));
                }
            }
        }
        _ => {
            for manifest in value["manifests"].as_array().into_iter().flatten() {
                let annotations = &manifest["annotations"];
                let full = annotations["io.containerd.image.name"].as_str();
                if let Some(full) = full {
                    names.push(full.to_owned());
                }
                if let Some(reference) = annotations["org.opencontainers.image.ref.name"].as_str() {
                    // A bare tag names nothing by itself; the engine names
                    // it only with a full name beside it, checked above.
                    if reference.contains('/') || full.is_none() {
                        names.push(reference.to_owned());
                    }
                }
            }
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn archive(records: &[(&str, Value)]) -> std::fs::File {
        let path = std::env::temp_dir().join(format!("docker-load-{}", random_name()));
        let mut file = std::fs::OpenOptions::new().create_new(true).read(true).write(true).open(&path).expect("a file");
        std::fs::remove_file(&path).expect("unnamed");
        {
            let mut builder = tar::Builder::new(&mut file);
            for (path, value) in records {
                let bytes = value.to_string().into_bytes();
                let mut header = tar::Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, path, bytes.as_slice()).expect("appended");
            }
            builder.finish().expect("finished");
        }
        use std::io::Seek as _;
        file.seek(std::io::SeekFrom::Start(0)).expect("rewound");
        file
    }

    #[test]
    fn an_archive_s_names_come_from_every_record_of_them() {
        let file = archive(&[
            ("manifest.json", json!([{"RepoTags": ["claktory-mia/app:1"]}])),
            ("repositories", json!({"postgres": {"16": "abc"}})),
            ("./manifest.json", json!([{"RepoTags": ["postgres:16"]}])),
            ("index.json", json!({"manifests": [{"annotations": {"io.containerd.image.name": "docker.io/library/nginx:1", "org.opencontainers.image.ref.name": "1"}}]})),
        ]);
        let names = names_in(file).expect("read");
        assert_eq!(names, ["claktory-mia/app:1", "postgres:16", "postgres:16", "docker.io/library/nginx:1"]);
        let only_a_tag = archive(&[("index.json", json!({"manifests": [{"annotations": {"org.opencontainers.image.ref.name": "latest"}}]}))]);
        assert_eq!(names_in(only_a_tag).expect("read"), ["latest"]);
    }
}
