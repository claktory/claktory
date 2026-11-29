//! A pkarr relay on 127.0.0.1 for tests: it keeps what's put and answers
//! gets, and, given the keys it knows, answers only requests signed by one
//! of them within a minute of now, as a lookup of one's own may. It notes
//! every request it gets.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iroh::{PublicKey, Signature};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use url::Url;

/// A request the stand-in got: its method and path, and whose signature
/// held, if one did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub signer: Option<PublicKey>,
}

pub struct StandIn {
    /// Where it answers, as `Lookup::Url` takes it.
    pub url: Url,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl StandIn {
    /// Starts one; `known`: None answers anyone.
    pub async fn run(known: Option<Vec<PublicKey>>) -> StandIn {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let url: Url = format!("http://{}/pkarr", listener.local_addr().expect("its address")).parse().expect("a URL");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let records: Arc<Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (log, records, known) = (log.clone(), records.clone(), known.clone());
                tokio::spawn(async move {
                    let _ = answer(stream, &log, &records, known.as_deref()).await;
                });
            }
        });
        StandIn { url, seen }
    }

    /// Every request it got, oldest first.
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Waits up to `wait` for a request like `seen`; whether it came.
    pub async fn heard(&self, seen: &Seen, wait: Duration) -> bool {
        let until = tokio::time::Instant::now() + wait;
        while tokio::time::Instant::now() < until {
            if self.seen().contains(seen) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.seen().contains(seen)
    }
}

async fn answer(
    stream: tokio::net::TcpStream,
    log: &Mutex<Vec<Seen>>,
    records: &Mutex<HashMap<String, Vec<u8>>>,
    known: Option<&[PublicKey]>,
) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    stream.read_line(&mut line).await?;
    let mut words = line.split_whitespace();
    let (method, path) = (words.next().unwrap_or_default().to_owned(), words.next().unwrap_or_default().to_owned());
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        stream.read_line(&mut header).await?;
        let Some((name, value)) = header.trim_end().split_once(':') else { break };
        headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = headers.get("content-length").and_then(|length| length.parse().ok()).unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await?;
    let signer = signer(&headers, &method, &path);
    log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Seen { method: method.clone(), path: path.clone(), signer });
    let allowed = known.is_none_or(|known| signer.is_some_and(|signer| known.contains(&signer)));
    let (status, answer) = {
        let mut records = records.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match (allowed, method.as_str()) {
            (false, _) => ("403 Forbidden", Vec::new()),
            (true, "PUT") => {
                records.insert(path, body);
                ("204 No Content", Vec::new())
            }
            (true, _) => match records.get(&path) {
                Some(record) => ("200 OK", record.clone()),
                None => ("404 Not Found", Vec::new()),
            },
        }
    };
    let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", answer.len());
    let stream = stream.get_mut();
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&answer).await
}

/// The key whose signature over this request holds, made within a minute,
/// checked as the interface says rather than with this crate's own
/// signing.
fn signer(headers: &HashMap<String, String>, method: &str, path: &str) -> Option<PublicKey> {
    let key: PublicKey = headers.get("claktory-endpoint")?.parse().ok()?;
    let time: u64 = headers.get("claktory-time")?.parse().ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    if now.abs_diff(time) > 60 {
        return None;
    }
    let signature = Signature::from_bytes(&crate::signature_of_header(headers.get("claktory-signature")?)?);
    let message = format!("claktory lookup request v1\n{method}\n{path}\n{time}");
    key.verify(message.as_bytes(), &signature).ok().map(|()| key)
}
