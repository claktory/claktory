use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

thread_local! {
    static SKIP_IMAGE_DATA: Cell<bool> = const { Cell::new(false) };
}

/// Runs `parse` with images' data left out of what it deserializes on this
/// thread (each image's `data` empty, its MIME type kept): for messages read
/// only to show them, which say "[image]", such as a conversation's older
/// segments. Their base64 can be most of a conversation's bytes.
pub fn without_image_data<T>(parse: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            SKIP_IMAGE_DATA.set(self.0);
        }
    }
    let _restore = Restore(SKIP_IMAGE_DATA.replace(true));
    parse()
}

/// An image's base64 data, or nothing inside `without_image_data`. A
/// segment's reference to a stored image (`STORED_IMAGE`) stays one until
/// its reader finds the file (`ImageData::resolve`).
fn image_data<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ImageData, D::Error> {
    if SKIP_IMAGE_DATA.get() {
        serde::de::IgnoredAny::deserialize(deserializer)?;
        Ok(ImageData::default())
    } else {
        let data = String::deserialize(deserializer)?;
        Ok(match data.strip_prefix(STORED_IMAGE) {
            Some(name) => ImageData::new(Repr::Named(Arc::from(name))),
            None => ImageData::from(data),
        })
    }
}

/// What an image's data is in a segment once its bytes are a file of the
/// conversation's (factoryd's `transcript::images`): this, then its name.
pub const STORED_IMAGE: &str = "claktory-image:";

/// Said in an image's place when its file can't be read.
pub const IMAGE_GONE: &str = "[image: its file is no longer on disk]";

thread_local! {
    static NAMING_STORED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `write` with stored images serialized as their names on this thread
/// (`STORED_IMAGE`), for a segment; anywhere else they're their base64.
pub fn naming_stored_images<T>(write: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            NAMING_STORED.set(self.0);
        }
    }
    let _restore = Restore(NAMING_STORED.replace(true));
    write()
}

/// An image's data, shared by every copy of the message it's in. A
/// conversation is copied for each model call (the run's context, the
/// request's), and its images can be most of its bytes; a copy shares them
/// instead. Once saved as a file (`store`), every copy holds only where the
/// file is, and reads it when a request needs it (`base64`, `bytes`). On
/// the wire it's its base64; in a segment, its name.
#[derive(Clone)]
pub struct ImageData(Arc<Shared>);

/// What every copy of an image shares: what it is now, and its size once
/// worked out (`dimensions`).
struct Shared {
    repr: RwLock<Repr>,
    size: std::sync::OnceLock<Option<(u32, u32)>>,
}

#[derive(Clone)]
enum Repr {
    /// Base64, held.
    Inline(Arc<str>),
    /// A file: its path, and its name in a segment (`<sha256>.<ext>`).
    Stored { path: Arc<Path>, name: Arc<str> },
    /// A segment's name for it whose file wasn't found yet: no data.
    Named(Arc<str>),
}

impl ImageData {
    fn new(repr: Repr) -> ImageData {
        ImageData(Arc::new(Shared { repr: RwLock::new(repr), size: std::sync::OnceLock::new() }))
    }

    fn repr(&self) -> Repr {
        self.0.repr.read().clone()
    }

    /// An image stored in the file at `path`, named `name` in a segment.
    pub fn stored(path: PathBuf, name: &str) -> ImageData {
        ImageData::new(Repr::Stored { path: Arc::from(path), name: Arc::from(name) })
    }

    /// Its base64, read from its file when it's stored; None when that
    /// can't be read (or it's a name whose file wasn't found).
    pub fn base64(&self) -> Option<Arc<str>> {
        use base64::Engine as _;
        match self.repr() {
            Repr::Inline(data) => Some(data),
            Repr::Stored { path, name } => match read_stored(&path, &name) {
                Ok(bytes) => Some(Arc::from(base64::engine::general_purpose::STANDARD.encode(bytes))),
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "an image's file can't be read");
                    None
                }
            },
            Repr::Named(_) => None,
        }
    }

    /// Its bytes: decoded, or read from its file; None when they can't be.
    pub fn bytes(&self) -> Option<Vec<u8>> {
        use base64::Engine as _;
        match self.repr() {
            Repr::Inline(data) => base64::engine::general_purpose::STANDARD.decode(data.as_bytes()).ok(),
            Repr::Stored { path, name } => read_stored(&path, &name).ok(),
            Repr::Named(_) => None,
        }
    }

    /// Whether it holds no image: empty base64 (as read without its data,
    /// or let go of).
    pub fn is_empty(&self) -> bool {
        matches!(self.repr(), Repr::Inline(data) if data.is_empty())
    }

    /// Its file and its name in a segment, when it's stored.
    pub fn file(&self) -> Option<(PathBuf, String)> {
        match self.repr() {
            Repr::Stored { path, name } => Some((path.to_path_buf(), name.to_string())),
            _ => None,
        }
    }

    /// A segment's name for it whose file wasn't found yet.
    pub fn named(&self) -> Option<String> {
        match self.repr() {
            Repr::Named(name) => Some(name.to_string()),
            _ => None,
        }
    }

    /// From now on it's the file at `path`, named `name` in a segment, in
    /// every copy: they let go of its base64.
    pub fn store(&self, path: PathBuf, name: &str) {
        *self.0.repr.write() = Repr::Stored { path: Arc::from(path), name: Arc::from(name) };
    }

    /// Its width and height in pixels, from what it begins with (its file's
    /// header when stored), worked out once for every copy; None when it
    /// can't be read.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        *self.0.size.get_or_init(|| match self.repr() {
            Repr::Stored { path, .. } => {
                image::ImageReader::open(&*path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
            }
            Repr::Inline(_) | Repr::Named(_) => crate::estimate::image_size(&self.bytes()?),
        })
    }

    /// Lets go of the data: this copy holds none from now on.
    pub fn clear(&mut self) {
        *self = ImageData::default();
    }
}

/// A stored image's bytes, read from its file at `path`, when they're the
/// image its name (`<sha256>.<ext>`) says: a file changed or replaced since
/// is no image of the conversation's.
pub fn read_stored(path: &Path, name: &str) -> std::io::Result<Vec<u8>> {
    use sha2::Digest as _;
    let bytes = std::fs::read(path)?;
    let digest = name.split_once('.').map_or(name, |(digest, _)| digest);
    let found: String = sha2::Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect();
    if !found.eq_ignore_ascii_case(digest) {
        return Err(std::io::Error::other("the image's file doesn't hold the image its name says"));
    }
    Ok(bytes)
}

impl Default for ImageData {
    fn default() -> ImageData {
        ImageData::new(Repr::Inline(Arc::from("")))
    }
}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.repr() {
            Repr::Inline(data) => std::fmt::Debug::fmt(&*data, formatter),
            Repr::Stored { name, .. } => write!(formatter, "Stored({name:?})"),
            Repr::Named(name) => write!(formatter, "Named({name:?})"),
        }
    }
}

impl From<String> for ImageData {
    fn from(data: String) -> ImageData {
        ImageData::new(Repr::Inline(Arc::from(data)))
    }
}

impl From<&str> for ImageData {
    fn from(data: &str) -> ImageData {
        ImageData::new(Repr::Inline(Arc::from(data)))
    }
}

/// The same image: the same base64, or the same file's name; a file is
/// read to compare it with base64.
impl PartialEq for ImageData {
    fn eq(&self, other: &ImageData) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        match (self.repr(), other.repr()) {
            (Repr::Inline(a), Repr::Inline(b)) => a == b,
            // A file is never empty: read without its data, or let go of,
            // isn't the same, and needs no read to say so.
            (Repr::Inline(data), _) | (_, Repr::Inline(data)) if data.is_empty() => false,
            (Repr::Stored { name: a, .. } | Repr::Named(a), Repr::Stored { name: b, .. } | Repr::Named(b)) => a == b,
            _ => self.base64().is_some_and(|a| other.base64().is_some_and(|b| a == b)),
        }
    }
}

impl PartialEq<str> for ImageData {
    fn eq(&self, other: &str) -> bool {
        self.base64().is_some_and(|data| &*data == other)
    }
}

impl PartialEq<&str> for ImageData {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}

impl PartialEq<String> for ImageData {
    fn eq(&self, other: &String) -> bool {
        *self == **other
    }
}

/// Its base64; in a segment (`naming_stored_images`), a stored image's
/// name. A stored image whose file can't be read can't be serialized but
/// in a segment.
impl Serialize for ImageData {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.repr() {
            Repr::Inline(data) => serializer.serialize_str(&data),
            Repr::Stored { name, .. } | Repr::Named(name) if NAMING_STORED.get() => {
                serializer.serialize_str(&format!("{STORED_IMAGE}{name}"))
            }
            Repr::Stored { .. } | Repr::Named(_) => match self.base64() {
                Some(data) => serializer.serialize_str(&data),
                None => Err(serde::ser::Error::custom("an image's file can't be read")),
            },
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub total: f64,
}

impl Cost {
    pub const ZERO: Cost = Cost { input: 0.0, output: 0.0, cache_read: 0.0, cache_write: 0.0, total: 0.0 };
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_1h: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<u64>,
    pub total_tokens: u64,
    pub cost: Cost,
}

impl Usage {
    pub fn empty() -> Usage {
        Usage::default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostTier {
    pub input_tokens_above: u64,
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiers: Option<Vec<CostTier>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub api: String,
    pub provider: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default)]
    pub input: Vec<String>,
    pub cost: ModelCost,
    pub context_window: u64,
    pub max_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_level_map: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum Message {
    User(UserMessage),
    Assistant(AssistantMessage),
    ToolResult(ToolResultMessage),
    /// A harness note, such as the remaining budget, sent as a system turn where the provider has one.
    System(SystemMessage),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemMessage {
    #[serde(rename = "content", alias = "text")]
    pub text: String,
    pub timestamp: u64,
}

impl Message {
    pub fn timestamp(&self) -> u64 {
        match self {
            Message::User(message) => message.timestamp,
            Message::Assistant(message) => message.timestamp,
            Message::ToolResult(message) => message.timestamp,
            Message::System(message) => message.timestamp,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMessage {
    pub content: UserContent,
    pub timestamp: u64,
    /// Set when the person didn't write it: it's an event the harness delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Event>,
    /// The person's: the device they sent it from, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_from: Option<SentFrom>,
    /// The person's: the id their app made up for this send, so it can match
    /// the message it showed at once to this one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    /// The person's: files they attached, which the model reads as tags
    /// after the text (images, when it takes them, are in `content` too).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    /// The person said it: a voice message, `attachments[0]` its recording,
    /// the text what was heard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<Voice>,
    /// The person's: a reply on an item of a checklist, which the model
    /// reads named in the message's tag, so they needn't say which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist_item: Option<ChecklistItemRef>,
}

/// An item of an agent's checklist, as the person's message names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChecklistItemRef {
    /// Whose checklist it's on, by id.
    pub agent: String,
    pub id: u32,
    /// How the receiving agent refers to it: "#297" on its own checklist,
    /// "Ana#12" on another's.
    pub label: String,
    /// Its text when the person sent the message.
    pub text: String,
}

/// A voice message, transcribed on the computer Claktory runs on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    /// How long the recording is.
    pub duration_ms: u64,
    /// The language heard, such as "pl", when the model said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
    /// What the person typed with it, which the message's text
    /// starts with, before the words heard; empty for a voice message alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub typed: String,
}

impl Voice {
    /// How the model reads its length: "42s", "3m 5s".
    fn length(&self) -> String {
        let seconds = self.duration_ms.div_ceil(1000).max(1);
        match (seconds / 60, seconds % 60) {
            (0, seconds) => format!("{seconds}s"),
            (minutes, 0) => format!("{minutes}m"),
            (minutes, seconds) => format!("{minutes}m {seconds}s"),
        }
    }
}

/// A file the person attached to a message, uploaded to the agent's uploads
/// folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub path: String,
    pub name: String,
    /// In bytes.
    pub size: u64,
    /// Such as "image/png"; empty when unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mime: String,
    /// Where the agent reads it when it works on another computer: its copy
    /// there. Empty: at `path`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub there: String,
}

/// The largest image given to the model as an image: 3.75 MiB, 5 MiB in
/// base64, Anthropic's limit (OpenAI's is higher).
pub const MAX_IMAGE_BYTES: u64 = 3 * 1024 * 1024 + 768 * 1024;

impl Attachment {
    /// `<attachment path="…" name="…" size="…" type="…"/>`: how the model reads it.
    fn tag(&self) -> String {
        let kind = if self.mime.is_empty() { String::new() } else { format!(" type=\"{}\"", attribute(&self.mime)) };
        let path = if self.there.is_empty() { &self.path } else { &self.there };
        format!("<attachment path=\"{}\" name=\"{}\" size=\"{}\"{kind}/>", attribute(path), attribute(&self.name), self.size)
    }

    /// The image type models read, from its type or, when the app gave none,
    /// its extension: PNG, JPEG, GIF or WebP; None for anything else.
    pub fn image_type(&self) -> Option<&'static str> {
        let known = ["image/png", "image/jpeg", "image/gif", "image/webp"];
        if let Some(mime) = known.iter().find(|known| self.mime.eq_ignore_ascii_case(known)) {
            return Some(mime);
        }
        // A type the app gave that isn't one of those wins over the name.
        if !self.mime.is_empty() && !self.mime.eq_ignore_ascii_case("application/octet-stream") {
            return None;
        }
        let extension = std::path::Path::new(&self.name).extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            _ => None,
        }
    }

    /// The file as an image for the model, when it's one models read and no
    /// bigger than `MAX_IMAGE_BYTES`; None otherwise, or if it can't be read.
    pub fn image(&self) -> Option<UserPart> {
        use base64::Engine as _;
        let mime_type = self.image_type()?;
        let file = std::fs::File::open(&self.path).ok()?;
        if file.metadata().ok()?.len() > MAX_IMAGE_BYTES {
            return None;
        }
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_IMAGE_BYTES + 1), &mut bytes).ok()?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return None;
        }
        Some(UserPart::Image { data: base64::engine::general_purpose::STANDARD.encode(&bytes).into(), mime_type: mime_type.to_owned() })
    }
}

/// The device the person sent a message from, which the model reads with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SentFrom {
    /// "Matt's iPhone", "Studio".
    pub device: String,
    /// "desktop", "laptop", "phone" or "tablet"; empty when the app didn't say.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
}

/// `<sent from="Matt's iPhone" device="phone">`, with `voice="42s"` when
/// they said it and `about="checklist item #12: …"` when it replies on an
/// item: how the model reads who sent the person's message.
fn sent_tag(sent_from: Option<&SentFrom>, voice: Option<&Voice>, item: Option<&ChecklistItemRef>) -> String {
    let mut tag = String::from("<sent");
    if let Some(sent_from) = sent_from {
        tag.push_str(&format!(" from=\"{}\"", attribute(&sent_from.device)));
        if !sent_from.kind.is_empty() {
            tag.push_str(&format!(" device=\"{}\"", attribute(&sent_from.kind)));
        }
    }
    if let Some(voice) = voice {
        tag.push_str(&format!(" voice=\"{}\"", voice.length()));
    }
    if let Some(item) = item {
        // Its values are hidden already: the cut keeps a label whole.
        let text = crate::Redactor::default().quote(&item.text, crate::Length::Chars(160)).text;
        tag.push_str(&format!(" about=\"checklist item {}: {}\"", attribute(&item.label), attribute(&text)));
    }
    tag.push_str(">\n");
    tag
}

/// A value as it goes between an attribute's quotes in a tag the model
/// reads: a double quote becomes a single one and a line break a space, so it
/// can't end the attribute, and `<` and `>` become `&lt;` and `&gt;` (`&`
/// first, `&amp;`), so it can't start a tag or seem to end this one, even to
/// a model that reads loosely. An `&` in an old message's attribute reads
/// differently from this version on: a one-time cache miss, accepted.
fn attribute(value: &str) -> String {
    value.replace('&', "&amp;").replace('"', "'").replace(['\n', '\r'], " ").replace('<', "&lt;").replace('>', "&gt;")
}

/// Text from outside, as it goes inside an `<event>` tag: every `<` that
/// would open or close one of Claktory's tags (`</event>`, `<sent from=…>`,
/// `< /Event >` and the like) becomes `&lt;`, so a message, a task's output
/// or an app's event can't end its event early and pass what follows off as
/// the person or as another event. Text without one is returned as it is,
/// byte for byte, so conversations keep their prompt cache.
fn defuse(text: &str) -> std::borrow::Cow<'_, str> {
    let dangerous: Vec<usize> = text.match_indices('<').map(|(at, _)| at).filter(|&at| crate::text::message_tag_at(text, at)).collect();
    if dangerous.is_empty() {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut defused = String::with_capacity(text.len() + dangerous.len() * 3);
    let mut from = 0;
    for at in dangerous {
        defused.push_str(&text[from..at]);
        defused.push_str("&lt;");
        from = at + 1;
    }
    defused.push_str(&text[from..]);
    std::borrow::Cow::Owned(defused)
}

impl UserMessage {
    pub fn text(text: impl Into<String>, timestamp: u64) -> UserMessage {
        UserMessage {
            content: UserContent::Parts(vec![UserPart::Text { text: text.into() }]),
            timestamp,
            event: None,
            sent_from: None,
            client_id: String::new(),
            attachments: Vec::new(),
            voice: None,
            checklist_item: None,
        }
    }

    pub fn event(text: impl Into<String>, event: Event, timestamp: u64) -> UserMessage {
        UserMessage { event: Some(event), ..UserMessage::text(text, timestamp) }
    }

    /// What the model reads: an event comes wrapped in a tag naming where it's
    /// from, so it's never mistaken for the person; the person's message, in
    /// one naming the device they sent it from, when known, and saying when
    /// they said it (a voice message), with a tag for each file attached
    /// after its text. A voice message's recording isn't one: the agent reads
    /// its words.
    pub fn for_model(&self) -> UserMessage {
        let attachments = self.attachments.get(usize::from(self.voice.is_some())..).unwrap_or_default();
        let (open, close) = match (&self.event, &self.sent_from) {
            (Some(event), _) => {
                // An agent's id too, when its name doesn't say it, so a reply reaches it.
                let mut id =
                    if event.id.is_empty() || event.id == event.from { String::new() } else { format!(" id=\"{}\"", attribute(&event.id)) };
                // An agent's message's number, so a reply can say it answers it.
                if let Some(provenance) = event.provenance.as_ref().filter(|provenance| provenance.message != 0) {
                    id.push_str(&format!(" msg=\"{}\"", provenance.message));
                }
                // Sent quietly: it waited rather than wake the agent, and
                // Claktory's line on the batch it came in goes first.
                let mut before = String::new();
                if let Some(provenance) = event.provenance.as_ref().filter(|provenance| provenance.quiet) {
                    id.push_str(" quiet=\"true\"");
                    if !provenance.quiet_note.is_empty() {
                        before = format!("<event source=\"host\" from=\"Claktory\">\n{}\n</event>\n", defuse(&provenance.quiet_note));
                    }
                }
                (format!("{before}<event source=\"{}\" from=\"{}\"{id}>\n", event.source.name(), attribute(&event.from)), "\n</event>")
            }
            (None, sent_from) if sent_from.is_some() || self.voice.is_some() || self.checklist_item.is_some() => {
                (sent_tag(sent_from.as_ref(), self.voice.as_ref(), self.checklist_item.as_ref()), "\n</sent>")
            }
            (None, _) if attachments.is_empty() => return self.clone(),
            (None, _) => (String::new(), ""),
        };
        let tags = if attachments.is_empty() {
            None
        } else {
            let tags: Vec<String> = attachments.iter().map(Attachment::tag).collect();
            let written = match &self.content {
                UserContent::Text(text) => !text.is_empty(),
                UserContent::Parts(parts) => parts.iter().any(|part| matches!(part, UserPart::Text { text } if !text.is_empty())),
            };
            Some(format!("{}{}", if written { "\n" } else { "" }, tags.join("\n")))
        };
        // An event's text comes from outside (another agent, a task, an app):
        // it can't open or close a tag. The person's own text is theirs.
        let inside = |text: &str| if self.event.is_some() { defuse(text).into_owned() } else { text.to_owned() };
        let content = match &self.content {
            UserContent::Text(text) if tags.is_none() => UserContent::Text(format!("{open}{}{close}", inside(text))),
            UserContent::Text(text) => UserContent::Text(format!("{open}{}{}{close}", inside(text), tags.unwrap_or_default())),
            UserContent::Parts(parts) => {
                let mut wrapped = Vec::with_capacity(parts.len() + 3);
                if !open.is_empty() {
                    wrapped.push(UserPart::Text { text: open });
                }
                wrapped.extend(parts.iter().map(|part| match part {
                    UserPart::Text { text } => UserPart::Text { text: inside(text) },
                    other => other.clone(),
                }));
                if let Some(tags) = tags {
                    wrapped.push(UserPart::Text { text: tags });
                }
                if !close.is_empty() {
                    wrapped.push(UserPart::Text { text: close.to_owned() });
                }
                UserContent::Parts(wrapped)
            }
        };
        UserMessage { content, timestamp: self.timestamp, ..UserMessage::text("", 0) }
    }
}

/// Something other than the person prompting the agent: the program running
/// it, another agent, or a background task finishing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub source: EventSource,
    /// Who it's from, for the model and the person: "Factory", an agent's name, a task's id.
    pub from: String,
    /// The sending agent's id, or the task's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// One line for people; the text is for the model.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    /// Only for the context it's in: compaction leaves it out, because the
    /// next context's setup says the same (such as a change to the agent's
    /// settings).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transient: bool,
    /// Pipe: the pipe's messages it brings, by their number in the pipe.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pipe_seqs: Vec<u64>,
    /// Agent: where the message stands among the others; None for
    /// other sources and messages from before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Provenance>,
}

/// An agent's message, as Claktory recorded it: its number, which the
/// agent reads (`msg="…"`) and can answer, what it answers and why it was
/// sent, as the sender said.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    /// Its number in Claktory's records (this recipient's copy of it).
    pub message: u64,
    /// The messages to the sender it answers, by their numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reply_to: Vec<u64>,
    /// handoff, decision_request, decision or status, as the sender said;
    /// empty when it didn't.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub intent: String,
    /// Sent quietly: it didn't wake the agent, and waited for its next wake
    /// (or its next step, if it was working).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// Claktory's line on the quiet messages that came with this one ("While
    /// you were idle, 4 quiet messages came…"), on the first of them only; the
    /// model reads it just before it, in a tag of Claktory's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quiet_note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EventSource {
    /// The program running the agent.
    Host,
    Agent,
    Task,
    /// A monitor the agent (or another agent) set, firing.
    Monitor,
    /// An app the agent hears (its events).
    App,
    /// A pipe to another Claktory: its messages, for its lead.
    Pipe,
}

impl EventSource {
    pub fn name(self) -> &'static str {
        match self {
            EventSource::Host => "host",
            EventSource::Agent => "agent",
            EventSource::Task => "task",
            EventSource::Monitor => "monitor",
            EventSource::App => "app",
            EventSource::Pipe => "pipe",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserContent {
    Text(String),
    Parts(Vec<UserPart>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UserPart {
    Text {
        text: String,
    },
    Image {
        #[serde(deserialize_with = "image_data")]
        data: ImageData,
        mime_type: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMessage {
    pub content: Vec<AssistantPart>,
    pub api: String,
    pub provider: String,
    pub model: String,
    pub usage: Usage,
    pub stop_reason: StopReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub timestamp: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StopReason {
    Stop,
    Length,
    ToolUse,
    Error,
    Aborted,
    Pending,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AssistantPart {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_signature: Option<String>,
    },
    Thinking {
        thinking: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking_signature: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        redacted: Option<bool>,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thought_signature: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResultMessage {
    pub tool_call_id: String,
    pub tool_name: String,
    pub content: Vec<ToolResultPart>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    pub is_error: bool,
    /// When it ended, in ms since 1970.
    pub timestamp: u64,
    /// When the tool began running, in ms since 1970; None in transcripts
    /// written before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ToolResultPart {
    Text {
        text: String,
    },
    Image {
        #[serde(deserialize_with = "image_data")]
        data: ImageData,
        mime_type: String,
        /// The SHA-256 of its bytes (hex), on images read with a hash: such
        /// an image goes to Anthropic once, as a file, and later requests
        /// name it (`providers::anthropic::files`). Without one (read
        /// before), it always goes inline, as it went then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    pub content: Vec<ToolResultPart>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub details: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminate: Option<bool>,
}

impl ToolResult {
    pub fn text(text: impl Into<String>, details: Value) -> ToolResult {
        ToolResult { content: vec![ToolResultPart::Text { text: text.into() }], details, usage: None, terminate: None }
    }

    pub fn error(message: impl Into<String>) -> ToolResult {
        ToolResult::text(message, Value::Object(Map::new()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum StreamEvent {
    Start { partial: AssistantMessage },
    TextStart { content_index: usize, partial: AssistantMessage },
    TextDelta { content_index: usize, delta: String, partial: AssistantMessage },
    TextEnd { content_index: usize, content: String, partial: AssistantMessage },
    ThinkingStart { content_index: usize, partial: AssistantMessage },
    ThinkingDelta { content_index: usize, delta: String, partial: AssistantMessage },
    ThinkingEnd { content_index: usize, content: String, partial: AssistantMessage },
    ToolcallStart { content_index: usize, partial: AssistantMessage },
    ToolcallDelta { content_index: usize, delta: String, partial: AssistantMessage },
    ToolcallEnd { content_index: usize, tool_call: AssistantPart, partial: AssistantMessage },
    Done { reason: StopReason, message: AssistantMessage },
    Error { reason: StopReason, error: AssistantMessage },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum AgentEvent {
    AgentStart,
    TurnStart,
    MessageStart {
        message: Message,
    },
    MessageUpdate {
        message: Message,
        assistant_message_event: Box<StreamEvent>,
    },
    MessageEnd {
        message: Message,
    },
    ToolExecutionStart {
        tool_call_id: String,
        tool_name: String,
        args: Value,
    },
    ToolExecutionUpdate {
        tool_call_id: String,
        tool_name: String,
        args: Value,
        partial_result: ToolResult,
    },
    ToolExecutionEnd {
        tool_call_id: String,
        tool_name: String,
        result: ToolResult,
        is_error: bool,
    },
    TurnEnd {
        message: Message,
        tool_results: Vec<Message>,
    },
    AgentEnd {
        messages: Vec<Message>,
    },
    /// The response that the last `MessageStart` began failed transiently. It ends that message in place of
    /// `MessageEnd` and is not part of the context; the same request is sent again after `delay_ms`.
    Retrying {
        message: Message,
        attempt: u32,
        delay_ms: u64,
    },
    /// The response that the last `MessageStart` began failed because none of
    /// the provider's accounts can take a request now (`accounts::none_left`),
    /// or because it can't connect, after the quick retries (`until_ms` None).
    /// It ends that message in place of `MessageEnd` and is not part of the
    /// context; the run waits until `until_ms` (ms since 1970), or, when None,
    /// until the person changes something, then sends the request again.
    Waiting {
        message: Message,
        until_ms: Option<u64>,
    },
    /// The context was replaced by a summary of it. `messages` is the new context, which `state.messages` now
    /// holds: the summary as a user message, followed by the run's prompt when it was the latest message.
    Compacted {
        summary: String,
        tokens_before: u64,
        messages: Vec<Message>,
        /// What writing the summary took: a model request like any other.
        #[serde(default)]
        usage: Usage,
        #[serde(default)]
        reason: crate::compaction::Reason,
    },
}

/// `JSON.stringify` equality for values that may have gone through `f64`.
pub fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_json(x, y)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(key, x)| y.get(key).is_some_and(|y| same_json(x, y))),
        _ => a == b,
    }
}
