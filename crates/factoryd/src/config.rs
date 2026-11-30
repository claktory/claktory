//! Factory's settings: one plain JSON file that people, agents and the app all
//! edit. The backend watches it and applies valid changes immediately.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use factory_agent::CacheTtl;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const DEFAULT_COMPACT_AT: u64 = 400_000;
pub const DEFAULT_MODEL: &str = "anthropic/claude-opus-5-5";
pub const DEFAULT_EFFORT: &str = "high";
/// Admin agents hear of a background task running longer than this.
pub const DEFAULT_TASK_ALERT_HOURS: u64 = 24;
pub const EFFORTS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The agent every Factory starts with.
pub const RIVET: &str = "rivet";
/// Rivet's prompt as shipped; the file's trailing newline isn't part of it.
/// Its `{{user}}`-style placeholders are filled in when the system prompt is
/// written (`crate::manual::render`), so the saved copy stays this text.
const RIVET_PROMPT: &str = include_str!("rivet-prompt.md");
/// SHA-256 (hex) of every Rivet prompt Claktory has shipped, this one
/// included, each without trailing whitespace. A Rivet whose prompt is one
/// of them was never edited, so it follows the default: it's given this
/// version's (`Config::follow_default_prompts`). Changing rivet-prompt.md
/// means adding its new hash here, never removing one (a test checks).
const SHIPPED_RIVET_PROMPTS: &[&str] = &[
    "bca7a98f229a7fd785c460a59b1114e04521ae81bf292a6293ca8badec3d654a",
    "ed5aab63acd5bfe29585aa8e7c05a7d8bb26ec96e5dd1335c5ac5a5a631c51a1",
    "bb08afb70c45a65884f0d7e6579839a6840d9ea772340bde8ea48c7c9d7e7c20",
    "5a60c84c032044246db90d6cf9ed775368b9a614a5323ab514b8071b4bbecc8a",
    "7bec0e2d35f7d6689af81cdc0d570c5dba134b22c5b348b9a18d470f6e3a52e9",
    "64894df788d2ada2c1d61feadc84b92fe7d4aae70209c482e46b4b75e640613d",
    "13667721780258db83e69eaeaf656b9d93dc512073ab17b54967bdf2473edc23",
    "e2ff2ec11f50a36790e2565154cdd4fb3898bafb4fa533ff31c60beacd5518e0",
    "3a08dce43408450cf07f61168441c96f43567cf9e3e624ef212183368f3f9fa4",
    "807640ce610ae87fd1a51f72b439d93cef8fbf6e814eace0b3a76ba9e46e21f0",
    // {{user}} for "the person".
    "7d935762bff903785cbbc4d3b57f605b213ddbd4628b6074fa641978c4c88bb7",
    // Connected services.
    "d36d20a71ddcb3df22e8bc47fcd49b3e3e663af41041aef7167b6514924507c8",
    // Approved secret requests (#223).
    "7d84d2855daa56e7a63dae5da9571ee5dd12213651d1541dd0cc773eb47857ae",
    // Files are imported, never copied into the vault by hand.
    "19152eda56fc949cadf3208f1ca9e1e723423ed2bc2a191737884ab84512808f",
    // One thing per card; a procedure as steps.
    "e8d474fd24e29bf2ef91b6aa0926e5fe60bd43a770e1b04f5b46b84a747d2090",
    // Scheduled jobs are monitors (friend bug #10).
    "8dd135c2d9aeda619d89a35ddcbc3567248d1d194a1f5e0297fb4b7049976968",
    // A recurring check reports each new finding; reminders notify (friend bug #10).
    "aab8aa841149c90ec196fc25f6b0db696284a703d130d420ce61997a74e05cfd",
    // Rivet owns the machine's health (friend bug #13).
    "7601e81140d2bbdf3b77c2847d1987e69eb0833c830f9941727d1dca2f5676b3",
    // Newer models (#404).
    "4e315740e5d8c4014539d2972757bf68675bd12488859aca14aa025555bf346f",
    // Approved proposals' grants: review before passing the id.
    "5956a04b1a664ec031dc4c546b0ba7b365f0d19f0b3e4152e6b9ffce2d021d72",
    "5db56c606e08b97af5b757b7f6b4ceff0cb31f3e27dfa18e3e6e8d6120ab0080",
    // What an agent asks of the person is a request (#588).
    "99b17df7a53525dc507dcd12c697581a3ebd25ad082ebc77d2caac41a693ed73",
    // Letting an agent use the browser (browser-simple).
    "54e3b85ea81f1187fdee1343feba7f65314ff6c2839f108f9556ed4dd72e8311",
    // The machine's alerts only when they matter to Claktory; what the person turns down is remembered.
    "f9a254694df4feb6d9648230afffbbbaacb0c8b408abf1b91ecf04adb444faf9",
    // What Rivet makes for the person, shown beside its conversation unasked.
    "55d706e54aed0d742eef5938286dc6575d3b86ae1889c271bbda1fef845d1ebb",
    // Read the settings-file note before editing; a call's result says what Claktory can't use.
    "05dc618ed27f680f732068c1c176537a64bf39dfe79fb5f60c7dab8aed5017ee",
];
/// Rivet is interactive, so it gets medium effort, the Opus 5.5 default.
const RIVET_EFFORT: &str = "medium";
/// What Rivet does, beside its name.
const RIVET_ROLE: &str = "Admin";
/// What Rivet's message box offers in a new Factory, so a new person knows
/// what it's for: examples of what to ask, one per line, which the app shows
/// in turn. Each asks for agents that do a job, not for the job itself.
const RIVET_PLACEHOLDER: &str = "Set up a team that works on my codebase while I sleep\n\
Build me a team that builds an iPhone app for my running club\n\
Set up agents that build and run the website for my bakery\n\
Give me an AI accountant that keeps my books and does my taxes\n\
Set up a team that makes images and short videos for my product launch\n\
Add a reviewer that checks every pull request and fixes failing tests\n\
Set up an agent that drafts my social posts for me to approve\n\
Give me an assistant that reads my inbox every morning and tells me what matters\n\
Set up a travel agent that plans my Japan trip and keeps the bookings together\n\
Set up a researcher that briefs me on my competitors every Monday\n\
Give me an agent that answers my customers' emails in my voice\n\
Set up an agent that tracks my spending and tells me where it goes\n\
Set up a team that finds me a new job and preps me for interviews\n\
Set up a team that turns my podcast episodes into blog posts and clips";

/// Settings in config.json this version doesn't know, by key, in any part
/// of it: a newer Claktory's, read after the supervisor went back to this
/// one (or a typo in a hand edit). They're kept and written back as they
/// were, so a downgrade never makes the file unreadable nor loses a newer
/// setting, and only logged (`Config::unknown_keys`). Versions before this
/// refused a file with any.
pub type Unknown = BTreeMap<String, Value>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// This Claktory's name, the same on every device; unset, this
    /// computer's (`Config::claktory_name`). Only written once set, so a
    /// backend from before it can still read the file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// This Claktory's color, one of `AGENT_COLORS`; unset, one chosen from
    /// its key (`remote::key_color`). Only written once set.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// Agents' contexts are summarized when they reach this many tokens.
    #[serde(default = "default_compact_at")]
    pub compact_at_tokens: u64,
    /// Model for new agents that don't name one: "<provider>/<model id>".
    #[serde(default = "default_model")]
    pub default_model: String,
    #[serde(default = "default_effort")]
    pub default_effort: String,
    /// The model a refused step is retried on for agents that name no
    /// `fallback_model` of their own; empty for none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_fallback_model: String,
    #[serde(default)]
    pub projects: Vec<ProjectConfig>,
    #[serde(default)]
    pub agents: Vec<AgentConfig>,
    /// The person wants highlights shown in the app. Only written when off.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub highlights: bool,
    /// What agents publish for the person on code hosts credits Claktory
    /// ("Made with Claktory", a co-author trailer; the manual's section on
    /// it). Read when an agent's context starts. Only written when off.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub attribution: bool,
    /// Admin agents hear of a background task once it has run this many hours.
    #[serde(default = "default_task_alert_hours", skip_serializing_if = "is_default_task_alert_hours")]
    pub task_alert_hours: u64,
    /// How paired devices on other machines reach Factory (`crate::remote`):
    /// the relays of its private tunnel. Whether they may is decided by the
    /// devices paired, not by this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteConfig>,
    /// When agents with the Resources extension hear the machine runs low.
    /// Only written when changed.
    #[serde(default, skip_serializing_if = "ResourcesConfig::is_default")]
    pub resources: ResourcesConfig,
    /// How the app is laid out, the same on every device. Only written when
    /// changed.
    #[serde(default, skip_serializing_if = "DisplayConfig::is_default")]
    pub display: DisplayConfig,
    /// The person agents work for. Only written when set.
    #[serde(default, skip_serializing_if = "UserConfig::is_default")]
    pub user: UserConfig,
    /// The vault's settings (`crate::vault`). Only written when changed.
    #[serde(default, skip_serializing_if = "VaultConfig::is_default")]
    pub vault: VaultConfig,
    /// When agents compact besides a full context (`crate::idle`). Only
    /// written when changed.
    #[serde(default, skip_serializing_if = "CompactionConfig::is_default")]
    pub compaction: CompactionConfig,
    /// How long prompt caches are asked to last, by provider id or model id
    /// (a model's wins); what isn't listed asks for the provider's default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prompt_cache: BTreeMap<String, CacheTtl>,
    /// Signing in to claktory.com (`crate::account`). Only written when
    /// changed.
    #[serde(default, skip_serializing_if = "AccountConfig::is_default")]
    pub account: AccountConfig,
    /// Organizations (`crate::grants`), while they're being built. Only
    /// written when changed.
    #[serde(default, skip_serializing_if = "OrgConfig::is_default")]
    pub org: OrgConfig,
    /// The organization's rooms this Claktory hosts (`crate::rooms`). Only
    /// written when changed.
    #[serde(default, skip_serializing_if = "RoomsConfig::is_default")]
    pub rooms: RoomsConfig,
    /// The apps installed (`crate::apps`). Only written once there's one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<crate::apps::AppConfig>,
    /// Claktory's browser (`crate::browser_host`). Only written once set.
    #[serde(default, skip_serializing_if = "BrowserConfig::is_default")]
    pub browser: BrowserConfig,
    /// Agents pinned under Rivet in the sidebar, in the person's order
    /// (`crate::pins`): each in a project that isn't archived. Only written
    /// once there's one, so Rivet can pin when asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_agents: Vec<String>,
    /// Project groups in the sidebar, in the person's order
    /// (`crate::project_groups`). Only written once there's one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_groups: Vec<ProjectGroupConfig>,
    /// The app's shortcuts the person changed, by action
    /// (`crate::shortcuts`); the rest keep their defaults.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shortcuts: crate::shortcuts::Shortcuts,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

/// Claktory's account at claktory.com, or at a service of the person's own.
/// What it's signed in with lives in `<home>/account`, never here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountConfig {
    /// Signing in is on (the default): the app asks for it, and a signed-in
    /// Claktory calls the service. Off, nothing calls the service and the app
    /// doesn't ask. Every Claktory with it on must sign in (`crate::account`).
    pub enabled: bool,
    /// The service to sign in at next; empty for claktory.com's
    /// (`crate::account::DEFAULT_SERVICE`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub service: String,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl Default for AccountConfig {
    fn default() -> AccountConfig {
        AccountConfig { enabled: true, service: String::new(), other: Default::default() }
    }
}

impl AccountConfig {
    fn is_default(&self) -> bool {
        *self == AccountConfig::default()
    }
}

/// Claktory's browser (#435): the time zone and languages its pages see,
/// the person's own (`crate::browser_host::locale`; empty: not set), and
/// whether its live view is on (QA and debugging).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrowserConfig {
    /// An IANA name ("Europe/London").
    #[serde(skip_serializing_if = "String::is_empty")]
    pub time_zone: String,
    /// BCP 47 tags, the one preferred first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    /// The live view and the person's turn in it, for QA and debugging
    /// only (Matt's card 222: he never drives the browser): off, a device
    /// can't watch, open, type in, take over or hand back the browser.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub live_view: bool,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl BrowserConfig {
    fn is_default(&self) -> bool {
        *self == BrowserConfig::default()
    }
}

/// Organizations, while they're being built: off, every request is
/// handled as before grants; on, each is also checked against the grants
/// in force (`crate::grants`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrgConfig {
    pub enabled: bool,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl OrgConfig {
    fn is_default(&self) -> bool {
        *self == OrgConfig::default()
    }
}

/// Hosting rooms, for a Claktory outside an organization: off (the
/// default), the room methods answer as if they didn't exist. In an
/// organization it counts for nothing: only the chat Claktory its directory
/// names hosts them (`crate::rooms`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomsConfig {
    pub host: bool,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl RoomsConfig {
    fn is_default(&self) -> bool {
        *self == RoomsConfig::default()
    }
}

/// When agents compact besides a full context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompactionConfig {
    /// An idle agent compacts just before its prompt cache expires.
    pub idle: bool,
    /// Also when the cache lasts only 5 minutes (after 4 idle minutes).
    pub idle_short_cache: bool,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl Default for CompactionConfig {
    fn default() -> CompactionConfig {
        CompactionConfig { idle: true, idle_short_cache: false, other: Default::default() }
    }
}

impl CompactionConfig {
    fn is_default(&self) -> bool {
        *self == CompactionConfig::default()
    }
}

/// The vault's settings. Which secrets exist and who may use them live in
/// the vault itself, never here: agents can edit this file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultConfig {
    /// Minutes a connection stays unlocked after the person gave the vault
    /// passphrase on it, 1 to 60.
    pub unlock_minutes: u32,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl Default for VaultConfig {
    fn default() -> VaultConfig {
        VaultConfig { unlock_minutes: 5, other: Default::default() }
    }
}

impl VaultConfig {
    fn is_default(&self) -> bool {
        *self == VaultConfig::default()
    }
}

/// The person agents work for. Unlike the rest, it keeps what it doesn't
/// know (`other`): a later backend's profile fields (a picture, say) survive
/// a rollback to this one, and a rollback can't refuse the file over them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserConfig {
    /// Their first name, which agents call them by; empty when not given.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Their avatar's colours (`crate::person`). Only written once they
    /// shuffle them.
    #[serde(skip_serializing_if = "AvatarConfig::is_default")]
    pub avatar: AvatarConfig,
    /// The email agents make accounts with (browser_sign_up); empty for
    /// the one Claktory's account is signed in with.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub signup_email: String,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

/// The person's avatar: the seed its colours come from. Keeps what it
/// doesn't know, as `UserConfig` does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AvatarConfig {
    /// Random, made when the person shuffles; empty until then, and the
    /// colours come from this Claktory's key.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub seed: String,
    /// The pair the person picked from the palette (`crate::person::PAIRS`,
    /// an index), used over the seed while set. A plain shuffle clears it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice: Option<u32>,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl AvatarConfig {
    fn is_default(&self) -> bool {
        *self == AvatarConfig::default()
    }
}

impl UserConfig {
    fn is_default(&self) -> bool {
        *self == UserConfig::default()
    }
}

/// The widths the person dragged the sidebar and the right panel to, in
/// logical pixels; 0 for the app's default. The app keeps them in its range.
/// And how much each device zooms the app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplayConfig {
    #[serde(skip_serializing_if = "is_zero")]
    pub sidebar_width: f64,
    #[serde(skip_serializing_if = "is_zero")]
    pub panel_width: f64,
    /// Each device's zoom by its id ("local" for this machine's own app),
    /// `ZOOM_MIN` to `ZOOM_MAX`; actual size (1) isn't written. Written only
    /// once someone zooms, so an untouched file stays readable by a backend
    /// from before it.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub zoom: BTreeMap<String, f64>,
    /// How many bytes of this Claktory's files each device keeps for its
    /// viewers (#446), by its id as for `zoom`, `FILE_CACHE_MIN` to
    /// `FILE_CACHE_MAX`; the default (`FILE_CACHE_DEFAULT`) isn't written.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub file_cache: BTreeMap<String, u64>,
    /// How each kind of window opens by default, by kind (`window_kind`):
    /// true fills the window, false opens it as a pane beside the
    /// conversation. A kind left out opens as it always has.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub open_filling_window: BTreeMap<String, bool>,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

/// How far a device can zoom the app out and in.
pub const ZOOM_MIN: f64 = 0.5;
pub const ZOOM_MAX: f64 = 2.0;

/// How many bytes of files a device keeps for its viewers unless set…
pub const FILE_CACHE_DEFAULT: u64 = 1_000_000_000;
/// …and the least and most it can be set to: 100 MB to 100 GB.
pub const FILE_CACHE_MIN: u64 = 100_000_000;
pub const FILE_CACHE_MAX: u64 = 100_000_000_000;

/// The kinds of window `display.open_filling_window` names, besides one
/// app's views ("app:<app id>"): the viewer's files, every app's views,
/// the app's own pages, a project's Files and an agent's browser, watched.
pub const WINDOW_KINDS: [&str; 15] = [
    "text",
    "image",
    "video",
    "audio",
    "pdf",
    "app",
    "settings",
    "marketplace",
    "changelog",
    "map",
    "usage",
    "inbox",
    "monitors",
    "files",
    "browser",
];

/// Whether `kind` is a kind of window (`WINDOW_KINDS`, or "app:" and an
/// app's id, installed or not yet).
pub fn window_kind(kind: &str) -> bool {
    WINDOW_KINDS.contains(&kind) || kind.strip_prefix("app:").is_some_and(|id| !id.trim().is_empty())
}

/// Why `kind` isn't one, as the app and agents read it.
pub fn not_a_window_kind(kind: &str) -> String {
    format!("\"{kind}\" isn't a kind of window Claktory opens.")
}

/// Panes `show` keeps open besides the conversation, until the person
/// changes it…
pub const DEFAULT_OPEN_PANES: u32 = 4;
/// …and at most: a layout's 12 panes, less the conversation.
pub const MAX_OPEN_PANES: u32 = 11;

/// The most panes `show` keeps open besides the conversation, as the person
/// set it (`State::max_open_panes`; 0 for the default).
pub fn open_panes(chosen: u32) -> u32 {
    if chosen == 0 { DEFAULT_OPEN_PANES } else { chosen.min(MAX_OPEN_PANES) }
}

impl DisplayConfig {
    fn is_default(&self) -> bool {
        *self == DisplayConfig::default()
    }

    fn check(&self) -> Result<(), Invalid> {
        for (name, value) in [("sidebar_width", self.sidebar_width), ("panel_width", self.panel_width)] {
            if !value.is_finite() || value < 0.0 {
                return Err(Invalid::BadDisplay(format!("{name} must be a width of 0 or more")));
            }
        }
        for (device, zoom) in &self.zoom {
            if !(ZOOM_MIN..=ZOOM_MAX).contains(zoom) {
                return Err(Invalid::BadDisplay(format!("zoom.{device} must be from {ZOOM_MIN} to {ZOOM_MAX}")));
            }
        }
        for (device, bytes) in &self.file_cache {
            if !(FILE_CACHE_MIN..=FILE_CACHE_MAX).contains(bytes) {
                return Err(Invalid::BadDisplay(format!("file_cache.{device} must be from {FILE_CACHE_MIN} to {FILE_CACHE_MAX} bytes")));
            }
        }
        if let Some(kind) = self.open_filling_window.keys().find(|kind| !window_kind(kind)) {
            return Err(Invalid::BadDisplay(format!("open_filling_window: {}", not_a_window_kind(kind))));
        }
        Ok(())
    }

    /// Whether a window of `kind` opens filling the window, as set; None
    /// when it opens as it always has. One app's setting comes before every
    /// app's.
    pub fn fills(&self, kind: &str, app_id: &str) -> Option<bool> {
        let own = (kind == "app" && !app_id.is_empty()).then(|| format!("app:{app_id}"));
        own.and_then(|own| self.open_filling_window.get(&own)).or_else(|| self.open_filling_window.get(kind)).copied()
    }
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

fn is_zero_count(value: &u32) -> bool {
    *value == 0
}

/// The Resources extension's alerts (`crate::extensions::resources`), and
/// the build caches' budget (`crate::extensions::tree::caches`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResourcesConfig {
    /// Memory used above this percentage for a few minutes.
    pub ram_percent: u32,
    /// A volume Factory uses with less free than this many GB or
    /// `disk_free_percent` of it, whichever is smaller; 0 turns it off.
    pub disk_free_gb: u32,
    pub disk_free_percent: u32,
    /// The processors busier than this percentage for several minutes; 0, as
    /// unless set, turns it off.
    pub cpu_percent: u32,
    /// GB the build caches of one checkout or project folder may take before
    /// its Rust targets are trimmed, while a volume is below
    /// `build_cache_floor_gb`; 0 never trims them. Only written when
    /// changed, so a backend from before it reads the rest.
    #[serde(skip_serializing_if = "is_default_build_cache")]
    pub build_cache_gb: f64,
    /// GB a volume keeps free before build caches on it are cleared (or 15%
    /// of it, whichever is smaller); 0 never clears them. Only written when
    /// changed, as the one before.
    #[serde(skip_serializing_if = "is_default_build_cache_floor")]
    pub build_cache_floor_gb: f64,
    /// Admin agents hear the alerts (friend bug #54): true unless changed,
    /// and only written then, as the next one.
    #[serde(skip_serializing_if = "is_true")]
    pub alerts_to_admins: bool,
    /// Agents chosen to hear them as well, or instead, by id.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alert_agents: Vec<String>,
    /// Agents' heavy jobs (builds, test suites) this computer runs at once
    /// (`crate::heavy`); 0, as unless set, one for every 6 processor cores.
    /// Only written when set, so a backend from before it reads the rest.
    #[serde(skip_serializing_if = "is_zero_count")]
    pub heavy_slots: u32,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

const DEFAULT_BUILD_CACHE_GB: f64 = 25.0;

fn is_default_build_cache(gb: &f64) -> bool {
    *gb == DEFAULT_BUILD_CACHE_GB
}

const DEFAULT_BUILD_CACHE_FLOOR_GB: f64 = 60.0;

fn is_default_build_cache_floor(gb: &f64) -> bool {
    *gb == DEFAULT_BUILD_CACHE_FLOOR_GB
}

impl Default for ResourcesConfig {
    fn default() -> ResourcesConfig {
        ResourcesConfig {
            ram_percent: 90,
            disk_free_gb: 10,
            disk_free_percent: 10,
            cpu_percent: 0,
            build_cache_gb: DEFAULT_BUILD_CACHE_GB,
            build_cache_floor_gb: DEFAULT_BUILD_CACHE_FLOOR_GB,
            alerts_to_admins: true,
            alert_agents: Vec::new(),
            heavy_slots: 0,
            other: Default::default(),
        }
    }
}

impl ResourcesConfig {
    fn is_default(&self) -> bool {
        *self == ResourcesConfig::default()
    }

    fn check(&self) -> Result<(), Invalid> {
        for (name, value, least) in
            [("ram_percent", self.ram_percent, 1), ("disk_free_percent", self.disk_free_percent, 1), ("cpu_percent", self.cpu_percent, 0)]
        {
            if !(least..=100).contains(&value) {
                return Err(Invalid::BadResources(format!("{name} must be from {least} to 100")));
            }
        }
        if !self.build_cache_gb.is_finite() || self.build_cache_gb < 0.0 {
            return Err(Invalid::BadResources("build_cache_gb must be 0 (never trimmed) or more".to_owned()));
        }
        if !self.build_cache_floor_gb.is_finite() || self.build_cache_floor_gb < 0.0 {
            return Err(Invalid::BadResources("build_cache_floor_gb must be 0 (never cleared) or more".to_owned()));
        }
        if self.heavy_slots > crate::heavy::MOST_SLOTS {
            return Err(Invalid::BadResources(format!("heavy_slots must be from 0 (automatic) to {}", crate::heavy::MOST_SLOTS)));
        }
        Ok(())
    }
}

/// The private tunnel's settings. `port` and `listen` were the TLS
/// listener's, which is gone: still read, so older files load, and kept, but
/// unused.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConfig {
    #[serde(default, skip_serializing_if = "is_zero_port")]
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub listen: String,
    /// The relays devices reach Factory through when there's no direct path,
    /// as URLs; empty for the default one (Claktory's own, `remote::DEFAULT_RELAY`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<String>,
    /// Where the tunnel publishes and looks up where it can be reached:
    /// n0's (the default), none, or a pkarr relay of one's own. A Claktory in
    /// an organization takes its organization's instead.
    #[serde(default, skip_serializing_if = "is_n0")]
    pub lookup: claktory_lookup::Lookup,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

/// Why a lookup's URL isn't taken: plain http would name each endpoint
/// looked up, and carry its signature, in clear.
pub const NOT_A_LOOKUP: &str = "isn't an https URL (plain http only on this computer: localhost, 127.0.0.1 or ::1)";

fn is_n0(lookup: &claktory_lookup::Lookup) -> bool {
    *lookup == claktory_lookup::Lookup::N0
}

fn is_zero_port(port: &u16) -> bool {
    *port == 0
}

impl RemoteConfig {
    pub fn check(&self) -> Result<(), Invalid> {
        for relay in &self.relays {
            let url: iroh::RelayUrl = relay.parse().map_err(|_| Invalid::BadRemote(format!("relay \"{relay}\" isn't a URL")))?;
            if !matches!(url.scheme(), "http" | "https") {
                return Err(Invalid::BadRemote(format!("relay \"{relay}\" isn't an http or https URL")));
            }
        }
        if let claktory_lookup::Lookup::Url { url, .. } = &self.lookup
            && !claktory_lookup::allowed(url)
        {
            return Err(Invalid::BadRemote(format!("lookup \"{url}\" {NOT_A_LOOKUP}")));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectConfig {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    /// Folders some of its agents work in, in the person's order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<FolderConfig>,
    /// Put away, with nothing deleted: its agents don't run (what's sent to
    /// them waits), their monitors pause, no agent can message them, and the
    /// Map leaves it out, until it's unarchived.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// The project's shared outcome, team and rules, in the system prompt
    /// of every agent in it, above each one's own instructions. Empty adds
    /// nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub brief: String,
    /// A command the landing queue runs in an agent's checkout once it's
    /// rebased, before its branch lands; it lands only if it passes. Empty
    /// runs none (`trees::queue`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub land_check: String,
    /// The check's time limit in minutes; 0 for the default
    /// (`trees::queue::CHECK_MINUTES`).
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub land_check_minutes: u32,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

/// A named row in the sidebar gathering projects (`crate::project_groups`).
/// Arrangement only: a project in a group works exactly as one outside any.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectGroupConfig {
    /// Never given to another group, so a device still showing a deleted
    /// group can't act on a new one.
    pub id: String,
    pub name: String,
    /// When it was made, in ms since 1970.
    #[serde(default)]
    pub created: i64,
    /// Its projects' ids. A project is in one group at most: the first that
    /// lists it. An archived project stays listed, so it comes back to its
    /// group; a deleted one is left out when the file is next written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

/// A folder inside a project, where some of its agents work. It only scopes
/// where they work: messaging and everything else stay project-wide.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FolderConfig {
    /// Unique within the project.
    pub id: String,
    pub name: String,
    /// In memory always absolute. In the file: relative when inside
    /// Claktory's home (its territory, resolved against the home it's
    /// read from), absolute anywhere else, such as a repository outside
    /// the workspace.
    pub path: PathBuf,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl ProjectConfig {
    pub fn folder(&self, id: &str) -> Option<&FolderConfig> {
        self.folders.iter().find(|folder| folder.id == id)
    }
}

/// A project or folder path as read: relative in the file means under
/// the Claktory home it was read from.
fn resolve(path: &mut PathBuf, root: &Path) {
    if path.is_relative() {
        *path = root.join(&path);
    }
}

/// A project or folder path as written: inside the root it's emitted
/// relative, so the file doesn't name the machine. The root itself
/// stays as it is.
fn relativize(path: &mut PathBuf, root: &Path) {
    if let Ok(rest) = path.strip_prefix(root)
        && !rest.as_os_str().is_empty()
    {
        *path = rest.to_path_buf();
    }
}

/// Whether `read`, a settings file's text, writes any project or folder
/// path relative.
fn any_relative(read: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(read) else { return false };
    let relative = |path: &Value| path.as_str().is_some_and(|path| std::path::Path::new(path).is_relative());
    value["projects"].as_array().into_iter().flatten().any(|project| {
        relative(&project["path"]) || project["folders"].as_array().into_iter().flatten().any(|folder| relative(&folder["path"]))
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub id: String,
    /// One of `AGENT_COLORS`. Factory gives every agent one and saves it
    /// (`Config::keep_colors`), so it never follows the agent's place.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    /// The id of the project the agent works in; none for the workspace itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The agent it's nested under in the sidebar, in the same project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The agent it reports to, which sees how it's set up (agents_inspect):
    /// one in its project, or an admin agent. One that isn't, or that would
    /// close a loop, is ignored (`Config::lead`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    pub name: String,
    /// What it does ("Coordinator"), shown with its name; empty for none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// Instructions added to the agent's system prompt. Older configs call it "purpose".
    #[serde(default, alias = "purpose")]
    pub prompt: String,
    pub model: String,
    pub effort: String,
    /// The model a step `model` refused is retried on, once per refused
    /// turn; empty uses `default_fallback_model`, and with both empty a
    /// refusal just ends the step.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fallback_model: String,
    /// Its own compaction threshold, in tokens; None (left out) follows
    /// everyone's, `Config::compact_at_tokens` (`Config::compact_at`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_at_tokens: Option<u64>,
    /// What its message box says when empty; empty for "Message <name>".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub placeholder: String,
    /// The id of the project folder it works in; empty for the project's own
    /// folder. One its project doesn't have is ignored, like a bad `parent`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// Its extensions' settings by extension id, e.g. `{"agents": {"reachable": false}}`.
    /// Anything left out takes the extension's default.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<String, Map<String, Value>>,
    /// Its character's shape as chosen; left out, automatic.
    #[serde(default, skip_serializing_if = "Avatar::is_automatic")]
    pub avatar: Avatar,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

/// An agent's character as chosen in its settings: `shape` empty for
/// automatic (`crate::characters`). Only a choice is kept, never what
/// automatic picks; one this Factory doesn't know is kept too, and drawn as
/// automatic.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Avatar {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub shape: String,
    /// Characters had faces once: still read, so older files stay valid,
    /// and ignored (dropped when the file is next saved).
    #[serde(default, skip_serializing)]
    pub face: String,
    /// Settings this version doesn't know, kept and written back as they
    /// were (`Unknown`).
    #[serde(flatten)]
    pub other: Unknown,
}

impl Avatar {
    pub fn is_automatic(&self) -> bool {
        self.shape.is_empty()
    }
}

fn default_compact_at() -> u64 {
    DEFAULT_COMPACT_AT
}

fn default_model() -> String {
    DEFAULT_MODEL.to_owned()
}

fn default_effort() -> String {
    DEFAULT_EFFORT.to_owned()
}

fn default_task_alert_hours() -> u64 {
    DEFAULT_TASK_ALERT_HOURS
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_default_task_alert_hours(hours: &u64) -> bool {
    *hours == DEFAULT_TASK_ALERT_HOURS
}

fn yes() -> bool {
    true
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if passes a reference
fn is_true(value: &bool) -> bool {
    *value
}

/// Rivet is the admin agent: it sees and messages every agent, and hands out
/// work without hearing back, so no agent can message it. It points the
/// person at what it sets up with highlights.
fn rivet_extensions() -> BTreeMap<String, Map<String, Value>> {
    let mut agents = Map::new();
    agents.insert("reachable".to_owned(), Value::Bool(false));
    agents.insert("admin".to_owned(), Value::Bool(true));
    let mut highlight = Map::new();
    highlight.insert("enabled".to_owned(), Value::Bool(true));
    BTreeMap::from([("agents".to_owned(), agents), ("highlight".to_owned(), highlight)])
}

/// A new Factory: no projects, and Rivet in the workspace.
impl Default for Config {
    fn default() -> Config {
        let rivet = AgentConfig {
            id: RIVET.to_owned(),
            project: None,
            parent: None,
            lead: None,
            name: "Rivet".to_owned(),
            role: RIVET_ROLE.to_owned(),
            prompt: RIVET_PROMPT.trim_end().to_owned(),
            model: default_model(),
            effort: RIVET_EFFORT.to_owned(),
            color: AGENT_COLORS[0].to_owned(),
            placeholder: RIVET_PLACEHOLDER.to_owned(),
            folder: String::new(),
            extensions: rivet_extensions(),
            avatar: Avatar { shape: "hexagon".to_owned(), face: String::new(), other: Default::default() },
            fallback_model: String::new(),
            compact_at_tokens: None,
            other: Default::default(),
        };
        Config {
            name: String::new(),
            color: String::new(),
            compact_at_tokens: DEFAULT_COMPACT_AT,
            default_model: default_model(),
            default_effort: default_effort(),
            projects: Vec::new(),
            agents: vec![rivet],
            highlights: true,
            attribution: true,
            task_alert_hours: DEFAULT_TASK_ALERT_HOURS,
            remote: None,
            resources: ResourcesConfig::default(),
            display: DisplayConfig::default(),
            user: UserConfig::default(),
            vault: VaultConfig::default(),
            compaction: CompactionConfig::default(),
            prompt_cache: BTreeMap::new(),
            account: AccountConfig::default(),
            org: OrgConfig::default(),
            rooms: RoomsConfig::default(),
            apps: Vec::new(),
            browser: BrowserConfig::default(),
            default_fallback_model: String::new(),
            pinned_agents: Vec::new(),
            project_groups: Vec::new(),
            shortcuts: Default::default(),
            other: Default::default(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config.json is not valid: {0}")]
    Parse(#[from] serde_json::Error),
    #[error(transparent)]
    Invalid(#[from] Invalid),
}

/// The longest name the person may give themselves: it's in every
/// agent's system prompt.
pub(crate) const PERSON_NAME_MOST: usize = 64;

#[derive(Debug, thiserror::Error)]
pub enum Invalid {
    #[error("id \"{0}\" must be non-empty and use only a-z, 0-9 and -")]
    BadId(String),
    #[error("two entries have the id \"{0}\"")]
    DuplicateId(String),
    #[error("\"{0}\" has an empty name")]
    EmptyName(String),
    #[error("project \"{0}\": path must be absolute")]
    RelativePath(String),
    #[error("project \"{project}\": folder \"{folder}\" needs an absolute path")]
    RelativeFolder { project: String, folder: String },
    #[error("agent \"{agent}\" is in project \"{project}\", which doesn't exist")]
    UnknownProject { agent: String, project: String },
    #[error("model \"{0}\" must look like \"provider/model-id\"")]
    BadModel(String),
    #[error("effort \"{0}\" must be one of off, minimal, low, medium, high, xhigh, max")]
    BadEffort(String),
    #[error("compact_at_tokens must be positive")]
    ZeroCompaction,
    #[error("agent \"{0}\": compact_at_tokens must be positive")]
    ZeroAgentCompaction(String),
    #[error("task_alert_hours must be positive")]
    ZeroTaskAlert,
    #[error("remote: {0}")]
    BadRemote(String),
    #[error("resources: {0}")]
    BadResources(String),
    #[error("display: {0}")]
    BadDisplay(String),
    #[error("{0}")]
    BadShortcuts(String),
    #[error("vault: unlock_minutes must be 1 to 60")]
    BadVault,
    #[error("account: service \"{0}\" must be an https:// address (http:// only on this computer)")]
    BadAccountService(String),
    #[error("prompt_cache: \"{0}\" must be a provider whose cache lifetime can be chosen ({providers}) or one of their models (\"anthropic/<model id>\")", providers = CACHE_TTL_PROVIDERS.join(", "))]
    BadPromptCache(String),
    #[error("prompt_cache: \"{0}\" can't be \"{1}\": it's {2}")]
    BadPromptCacheTtl(String, String, String),
    #[error("prompt_cache: \"{0}\"'s cache lifetime can't be chosen yet")]
    PromptCacheNotOffered(String),
    #[error("color \"{0}\" must be one of blue, violet, green, pink, teal, amber, red, slate")]
    BadColor(String),
    #[error("{0} \"{1}\" can't have line breaks or hidden characters")]
    BadName(&'static str, String),
    #[error("{0} can be at most {1} characters")]
    NameTooLong(&'static str, usize),
    #[error("agent \"{agent}\": extensions setting \"{setting}\" must be {expected}")]
    BadExtensionSetting { agent: String, setting: String, expected: String },
    #[error("notifications: {0}")]
    BadNotifications(String),
    #[error("\"{0}\" isn't an email address.")]
    BadSignupEmail(String),
    /// Guard 9 (browser-simple.md): Lucy's words, as Settings shows them.
    #[error("{0}")]
    BrowserRefused(&'static str),
}

impl Config {
    /// Reads the settings as kept at `root` (the Claktory home the file
    /// belongs to): a project or folder path written relative is under
    /// the root — Claktory's own territory, the same wherever the home
    /// moves — and is resolved against it here. Absolute paths (external
    /// folders, and every path a config written before relative forms
    /// holds) are kept as they are, so old files read forever.
    pub fn parse(text: &str, root: &Path) -> Result<Config, ConfigError> {
        Self::parse_settled(text, root).map(|(config, _)| config)
    }

    /// `parse`, and the agents it turned the browser off for since they
    /// can't have it, so the caller saves the file: otherwise the file
    /// keeps it on, and it comes back once that agent could have it again.
    pub(crate) fn parse_settled(text: &str, root: &Path) -> Result<(Config, Vec<String>), ConfigError> {
        let mut config: Config = serde_json::from_str(text)?;
        for project in &mut config.projects {
            resolve(&mut project.path, root);
            for folder in &mut project.folders {
                resolve(&mut folder.path, root);
            }
        }
        config.clean_names();
        let dropped = config.drop_refused_browsers();
        config.validate()?;
        Ok((config, dropped))
    }

    /// Turns the Browser extension off for every agent it's refused for
    /// (`browser_refused`), so a file edited by hand, or kept from a build
    /// before admin agents were refused the browser, still reads; the agents it was turned off for.
    pub(crate) fn drop_refused_browsers(&mut self) -> Vec<String> {
        let mut dropped = Vec::new();
        for agent in &mut self.agents {
            if browser_on(agent) && browser_refused(agent).is_some() {
                browser_off(agent);
                tracing::warn!(agent = %agent.id, "turned the browser off for an agent that can't have it");
                dropped.push(agent.id.clone());
            }
        }
        dropped
    }

    /// After a reload from `before`, the settings in effect: an agent the
    /// file turns the browser on for that hadn't it on (one the file adds
    /// too) has it turned off, since only the person turns it on, in the
    /// app, which changes memory and the file together. The agents it was
    /// turned off for.
    pub(crate) fn keep_browsers_off(&mut self, before: &Config) -> Vec<String> {
        let mut off = Vec::new();
        for agent in &mut self.agents {
            if browser_on(agent) && !before.agent(&agent.id).is_some_and(browser_on) {
                browser_off(agent);
                tracing::warn!(agent = %agent.id, "kept the browser off: only the person turns it on");
                off.push(agent.id.clone());
            }
        }
        off
    }

    /// After a reload from `before`: the browser's time zone stays as it
    /// was, since browser hours follow it and only the person sets them
    /// (Settings → Claktory's browser). Whether the file had another.
    pub(crate) fn keep_browser_zone(&mut self, before: &Config) -> bool {
        if self.browser.time_zone == before.browser.time_zone {
            return false;
        }
        tracing::warn!("kept the browser's time zone: only the person changes it");
        self.browser.time_zone.clone_from(&before.browser.time_zone);
        true
    }

    /// After an edit from `before`: an agent made admin while it had the
    /// browser has it turned off (its profile goes too, by the
    /// caller); one given the browser while it can't have it is refused.
    /// The agents whose browser was turned off.
    pub(crate) fn settle_browsers(&mut self, before: &Config) -> Result<Vec<String>, Invalid> {
        let mut off = Vec::new();
        for agent in &mut self.agents {
            let Some(why) = browser_refused(agent) else { continue };
            if !browser_on(agent) {
                continue;
            }
            let had = before.agent(&agent.id).is_some_and(|was| {
                browser_on(was) && browser_refused(was).is_none()
            });
            if !had {
                return Err(Invalid::BrowserRefused(why));
            }
            browser_off(agent);
            off.push(agent.id.clone());
        }
        Ok(off)
    }

    /// Takes out of every name the file holds what `validate` refuses in
    /// one (`clean_name`): a file someone or an agent edited, or one kept
    /// before names were checked so, still reads, and no name can reorder
    /// or hide what's around it where it shows (row 1730, Fugo). A name
    /// left empty is its entry's id.
    fn clean_names(&mut self) {
        let clean = |name: &mut String, id: &str| {
            if name_hides(name) {
                *name = clean_name(name);
                if name.is_empty() {
                    id.clone_into(name);
                }
            }
        };
        clean(&mut self.name, "");
        clean(&mut self.user.name, "");
        for project in &mut self.projects {
            clean(&mut project.name, &project.id);
            for folder in &mut project.folders {
                clean(&mut folder.name, &folder.id);
            }
        }
        for agent in &mut self.agents {
            clean(&mut agent.name, &agent.id);
            clean(&mut agent.role, "");
        }
    }

    /// This Claktory's name: as set, or this computer's.
    pub fn claktory_name(&self) -> String {
        match self.name.trim() {
            "" => crate::remote::machine_name().to_owned(),
            name => name.to_owned(),
        }
    }

    /// This Claktory's color: as set, or `default` (`remote::key_color`).
    pub fn claktory_color<'a>(&'a self, default: &'a str) -> &'a str {
        if self.color.is_empty() { default } else { &self.color }
    }

    /// Where the file holds settings this version doesn't know
    /// (`Unknown`), such as "display.pane_rules" or "agents[ed].notify", to
    /// log.
    pub fn unknown_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        let mut add = |at: &str, other: &Unknown| {
            keys.extend(other.keys().map(|key| if at.is_empty() { key.clone() } else { format!("{at}.{key}") }))
        };
        add("", &self.other);
        add("account", &self.account.other);
        add("compaction", &self.compaction.other);
        add("org", &self.org.other);
        add("vault", &self.vault.other);
        add("user", &self.user.other);
        add("user.avatar", &self.user.avatar.other);
        add("display", &self.display.other);
        add("resources", &self.resources.other);
        if let Some(remote) = &self.remote {
            add("remote", &remote.other);
        }
        for project in &self.projects {
            add(&format!("projects[{}]", project.id), &project.other);
            for folder in &project.folders {
                add(&format!("projects[{}].folders[{}]", project.id, folder.id), &folder.other);
            }
        }
        for agent in &self.agents {
            add(&format!("agents[{}]", agent.id), &agent.other);
            add(&format!("agents[{}].avatar", agent.id), &agent.avatar.other);
        }
        for app in &self.apps {
            add(&format!("apps[{}]", app.id), &app.other);
        }
        keys
    }

    /// The user's name, when it's set.
    pub fn user_name(&self) -> Option<&str> {
        Some(self.user.name.trim()).filter(|name| !name.is_empty())
    }

    /// The email agents make accounts with: the person's choice, else
    /// `account_email` (the one Claktory's account is signed in with,
    /// empty when it isn't); empty when there's neither.
    pub fn signup_email(&self, account_email: &str) -> String {
        let chosen = self.user.signup_email.trim();
        if chosen.is_empty() { account_email.trim().to_owned() } else { chosen.to_owned() }
    }

    /// How agents and Factory's texts call the user: their name, or "the
    /// person" when it isn't set.
    pub fn person(&self) -> &str {
        self.user_name().unwrap_or("the person")
    }

    /// `person` at the start of a sentence: their name, or "The person".
    pub fn person_capitalized(&self) -> &str {
        self.user_name().unwrap_or("The person")
    }

    /// The settings as written at `root`, in the new form: a project or
    /// folder path inside the root (Claktory's own territory) is emitted
    /// relative to it, so the file stays true when the home moves to
    /// another machine; paths outside stay absolute. A backend from before
    /// relative forms can't read a file that holds one, so only a move
    /// (`move_import`), into a home with no older backend to go back to,
    /// writes the file this way; every other write keeps the file's form
    /// (`to_json_keeping_form`).
    pub fn to_json(&self, root: &Path) -> Result<String, serde_json::Error> {
        let mut config = self.clone();
        for project in &mut config.projects {
            relativize(&mut project.path, root);
            for folder in &mut project.folders {
                relativize(&mut folder.path, root);
            }
        }
        let mut text = serde_json::to_string_pretty(&config)?;
        text.push('\n');
        Ok(text)
    }

    /// The settings in the form `read`, the file as it is now, has: the new
    /// form (`to_json`) once it writes any path relative (a move put it
    /// there, or the person did), else every path absolute, as every
    /// version reads it. The supervisor can hand the file back to the
    /// backend before an update, during the update's trial or any time
    /// after when the new one keeps failing to start, so no write of
    /// Claktory's, nor the person's settings changes, may move a file an
    /// older backend reads into a form it can't.
    pub fn to_json_keeping_form(&self, root: &Path, read: &str) -> Result<String, serde_json::Error> {
        if any_relative(read) {
            return self.to_json(root);
        }
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    pub fn validate(&self) -> Result<(), Invalid> {
        crate::shortcuts::validate(&self.shortcuts)?;
        if self.compact_at_tokens == 0 {
            return Err(Invalid::ZeroCompaction);
        }
        if let Some(agent) = self.agents.iter().find(|agent| agent.compact_at_tokens == Some(0)) {
            return Err(Invalid::ZeroAgentCompaction(agent.id.clone()));
        }
        if self.task_alert_hours == 0 {
            return Err(Invalid::ZeroTaskAlert);
        }
        if let Some(remote) = &self.remote {
            remote.check()?;
        }
        self.resources.check()?;
        self.display.check()?;
        if !(1..=60).contains(&self.vault.unlock_minutes) {
            return Err(Invalid::BadVault);
        }
        if !self.account.service.is_empty() && crate::account::service_url(&self.account.service).is_none() {
            return Err(Invalid::BadAccountService(self.account.service.clone()));
        }
        for (key, ttl) in &self.prompt_cache {
            let provider = key.split_once('/').map_or(key.as_str(), |(provider, model)| if model.is_empty() { "" } else { provider });
            if !CACHE_TTL_PROVIDERS.contains(&provider) {
                return Err(Invalid::BadPromptCache(key.clone()));
            }
            if !cache_ttl_choices(provider).contains(ttl) {
                return Err(Invalid::BadPromptCacheTtl(key.clone(), ttl.as_str().to_owned(), choices_text(provider)));
            }
        }
        check_model(&self.default_model)?;
        check_effort(&self.default_effort)?;
        if !self.default_fallback_model.is_empty() {
            check_model(&self.default_fallback_model)?;
        }
        let mut ids = HashSet::new();
        for project in &self.projects {
            check_entry("project name", &project.id, &project.name, &mut ids)?;
            if !project.path.is_absolute() {
                return Err(Invalid::RelativePath(project.id.clone()));
            }
            let mut folder_ids = HashSet::new();
            for folder in &project.folders {
                check_entry("folder name", &folder.id, &folder.name, &mut folder_ids)?;
                if !folder.path.is_absolute() {
                    return Err(Invalid::RelativeFolder { project: project.id.clone(), folder: folder.id.clone() });
                }
            }
        }
        check_name("Claktory name", &self.name)?;
        check_name("your name", &self.user.name)?;
        if !self.user.signup_email.is_empty() && !is_email(&self.user.signup_email) {
            return Err(Invalid::BadSignupEmail(clean_name(&self.user.signup_email)));
        }
        if !self.color.is_empty() && !AGENT_COLORS.contains(&self.color.as_str()) {
            return Err(Invalid::BadColor(self.color.clone()));
        }
        let mut agent_ids = HashSet::new();
        for agent in &self.agents {
            check_entry("name", &agent.id, &agent.name, &mut agent_ids)?;
            check_name("role", &agent.role)?;
            if let Some(project) = &agent.project
                && self.project(project).is_none()
            {
                return Err(Invalid::UnknownProject { agent: agent.id.clone(), project: project.clone() });
            }
            check_model(&agent.model)?;
            check_effort(&agent.effort)?;
            if !agent.fallback_model.is_empty() {
                check_model(&agent.fallback_model)?;
            }
            if !agent.color.is_empty() && !AGENT_COLORS.contains(&agent.color.as_str()) {
                return Err(Invalid::BadColor(agent.color.clone()));
            }
            crate::extensions::validate(agent)?;
            if browser_on(agent)
                && let Some(why) = browser_refused(agent)
            {
                return Err(Invalid::BrowserRefused(why));
            }
        }
        Ok(())
    }

    pub fn project(&self, id: &str) -> Option<&ProjectConfig> {
        self.projects.iter().find(|project| project.id == id)
    }

    pub fn agent(&self, id: &str) -> Option<&AgentConfig> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    /// When `agent`'s context is compacted: its own threshold, or everyone's.
    pub fn compact_at(&self, agent: &AgentConfig) -> u64 {
        agent.compact_at_tokens.unwrap_or(self.compact_at_tokens)
    }

    pub fn agent_mut(&mut self, id: &str) -> Option<&mut AgentConfig> {
        self.agents.iter_mut().find(|agent| agent.id == id)
    }

    /// The agent `agent` reports to: its `lead`, when that's another agent,
    /// in its project or an admin agent, whose own leads don't come back to
    /// it. So leads never make a loop.
    pub fn lead(&self, agent: &AgentConfig) -> Option<&AgentConfig> {
        let lead = self.lead_as_written(agent)?;
        let mut seen = HashSet::new();
        let mut next = Some(lead);
        while let Some(current) = next {
            if current.id == agent.id {
                return None;
            }
            if !seen.insert(current.id.as_str()) {
                // A loop further up, which doesn't go through `agent`.
                break;
            }
            next = self.lead_as_written(current);
        }
        Some(lead)
    }

    /// `agent`'s `lead`, if it's another agent in its project or an admin agent.
    fn lead_as_written(&self, agent: &AgentConfig) -> Option<&AgentConfig> {
        let lead = self.agent(agent.lead.as_deref()?)?;
        (lead.id != agent.id && (lead.project == agent.project || crate::proposals::is_admin(lead))).then_some(lead)
    }

    /// Whether `lead` leads `agent`: an admin agent leads every other one;
    /// any other agent, those that report to it, directly or through others.
    pub fn leads(&self, lead: &AgentConfig, agent: &AgentConfig) -> bool {
        if lead.id == agent.id {
            return false;
        }
        if crate::proposals::is_admin(lead) {
            return true;
        }
        let mut seen = HashSet::new();
        let mut next = self.lead(agent);
        while let Some(current) = next {
            if current.id == lead.id {
                return true;
            }
            if !seen.insert(current.id.as_str()) {
                return false;
            }
            next = self.lead(current);
        }
        false
    }

    /// Why `agent` can't report to `lead` (an id), if it can't: it must be
    /// another agent, in its project or an admin agent, and not one that
    /// reports to `agent`.
    pub fn lead_refused(&self, agent: &AgentConfig, lead: &str) -> Option<String> {
        let Some(lead) = self.agent(lead) else { return Some("That agent no longer exists.".to_owned()) };
        if lead.id == agent.id {
            return Some(format!("{} can't report to itself.", agent.name));
        }
        if lead.project != agent.project && !crate::proposals::is_admin(lead) {
            return Some(format!(
                "{} is in another project, so {} can't report to {}. Choose an agent in {}'s project, or an admin agent.",
                lead.name, agent.name, lead.name, agent.name
            ));
        }
        let mut seen = HashSet::new();
        let mut next = Some(lead);
        while let Some(current) = next {
            if current.id == agent.id {
                return Some(format!("{} reports to {}, so {} can't report to {}.", lead.name, agent.name, agent.name, lead.name));
            }
            if !seen.insert(current.id.as_str()) {
                break;
            }
            next = self.lead(current);
        }
        None
    }

    /// Leads that can't be any more, because the agent is gone or now in
    /// another project, are forgotten.
    pub fn forget_stale_leads(&mut self) {
        let stale: Vec<String> = self
            .agents
            .iter()
            .filter(|agent| agent.lead.as_deref().is_some_and(|lead| self.lead_as_written(agent).is_none_or(|found| found.id != lead)))
            .map(|agent| agent.id.clone())
            .collect();
        for agent in &mut self.agents {
            if stale.contains(&agent.id) {
                agent.lead = None;
            }
        }
    }

    /// The agent's project is archived: it doesn't run, and no agent can
    /// message it.
    pub fn archived(&self, agent: &AgentConfig) -> bool {
        agent.project.as_deref().and_then(|project| self.project(project)).is_some_and(|project| project.archived)
    }

    /// The project folder the agent works in, if it's in one its project has.
    pub fn agent_folder(&self, agent: &AgentConfig) -> Option<&FolderConfig> {
        let project = self.project(agent.project.as_deref()?)?;
        project.folder(&agent.folder)
    }
}

/// Whether `name` holds a character no name may: a line break or other
/// control, or one that shows nothing or reorders the text around it (bidi
/// controls, zero widths and joiners, the BOM: the set DM certificates'
/// names are checked against, `certificate::hidden_in`), but for an emoji's
/// own variation selector, right after it (❤️), and a joiner between two
/// emoji (👩‍💻, Fugo 53113).
pub(crate) fn name_hides(name: &str) -> bool {
    claktory_dm_crypto::certificate::hidden_in(name).next().is_some()
}

/// `name` without what `name_hides` finds: line breaks and tabs as spaces,
/// the rest left out, trimmed. For names that come from outside
/// (a pipe's other side, a device's own name, a friend's) and names in a
/// file.
/// Why `agent` can't have the Browser extension, as far as its settings
/// say: an admin agent. Agents limited to a pipe or to reading
/// reports are refused by `errands::refused`, which knows them.
pub(crate) fn browser_refused(agent: &AgentConfig) -> Option<&'static str> {
    crate::proposals::is_admin(agent).then_some("Admin agents can't use the browser.")
}

/// Whether `agent`'s settings turn its Browser extension on, whether or not
/// Claktory's browser can run here: a file is held to the same rules on a
/// computer without it, so it's right when the browser comes.
pub(crate) fn browser_on(agent: &AgentConfig) -> bool {
    agent.extensions.get(crate::extensions::browser::ID).and_then(|settings| settings.get("enabled")).and_then(Value::as_bool) == Some(true)
}

/// Turns `agent`'s Browser extension off.
pub(crate) fn browser_off(agent: &mut AgentConfig) {
    agent.extensions.entry(crate::extensions::browser::ID.to_owned()).or_default().insert("enabled".to_owned(), Value::Bool(false));
}

pub(crate) fn clean_name(name: &str) -> String {
    claktory_account::protocol::without_hidden(name)
}

/// The longest email address there is.
const EMAIL_MOST: usize = 254;

/// Whether `text` is an email address, as far as its shape says: a name,
/// an @ and a domain with a dot, on one line of at most 254 characters,
/// with no spaces or hidden characters.
fn is_email(text: &str) -> bool {
    let shaped = text.rsplit_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
    });
    shaped && text.chars().count() <= EMAIL_MOST && !text.chars().any(char::is_whitespace) && !name_hides(text)
}

/// Refuses a name `name_hides` finds something in, saying which (`what`:
/// "role", "project name"…) and the name without it.
fn check_name(what: &'static str, name: &str) -> Result<(), Invalid> {
    if name_hides(name) { Err(Invalid::BadName(what, clean_name(name))) } else { Ok(()) }
}

fn check_entry(what: &'static str, id: &str, name: &str, seen: &mut HashSet<String>) -> Result<(), Invalid> {
    // Ids name folders on disk, so they must not be able to escape them.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return Err(Invalid::BadId(id.to_owned()));
    }
    if !seen.insert(id.to_owned()) {
        return Err(Invalid::DuplicateId(id.to_owned()));
    }
    if name.trim().is_empty() {
        return Err(Invalid::EmptyName(id.to_owned()));
    }
    check_name(what, name)
}

/// Whether `prompt` is a Rivet prompt some version of Claktory shipped.
fn shipped_default(prompt: &str) -> bool {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(prompt.trim_end().as_bytes());
    let hex: String = crate::encoding::hex(&hash);
    SHIPPED_RIVET_PROMPTS.contains(&hex.as_str())
}

pub fn check_model(model: &str) -> Result<(), Invalid> {
    match model.split_once('/') {
        Some((provider, id)) if !provider.is_empty() && !id.is_empty() => Ok(()),
        _ => Err(Invalid::BadModel(model.to_owned())),
    }
}

/// The colors an agent can have, in the palette's order.
pub const AGENT_COLORS: [&str; 8] = ["blue", "violet", "green", "pink", "teal", "amber", "red", "slate"];

/// How each of `AGENT_COLORS` looks, as the app draws it (`agentColors` in
/// app/lib/identity.dart).
const AGENT_RGB: [[u8; 3]; 8] = [
    [0x2F, 0x6F, 0xEB],
    [0x7B, 0x52, 0xE0],
    [0x1F, 0x85, 0x49],
    [0xC7, 0x35, 0x8A],
    [0x11, 0x80, 0x8A],
    [0xA8, 0x60, 0x09],
    [0xD0, 0x3C, 0x3C],
    [0x5A, 0x63, 0x77],
];

/// Providers whose requests can choose how long the prompt cache lasts, and
/// the lifetimes each offers, its default first.
pub const CACHE_TTL_PROVIDERS: &[&str] = &["anthropic", "openai"];

/// `provider`'s choices, as words: "5m or 1h".
fn choices_text(provider: &str) -> String {
    cache_ttl_choices(provider).iter().map(|ttl| ttl.as_str()).collect::<Vec<_>>().join(" or ")
}

/// The lifetimes `provider`'s cache can be asked to last; none for one whose
/// requests can't choose.
pub fn cache_ttl_choices(provider: &str) -> &'static [CacheTtl] {
    match provider {
        "anthropic" => &[CacheTtl::FiveMinutes, CacheTtl::OneHour],
        "openai" => &[CacheTtl::ThirtyMinutes, CacheTtl::TwelveHours],
        _ => &[],
    }
}

/// The choices the app offers, and UpdateSettings takes: OpenAI's only from
/// the release after the one that first reads them, so that a rollback never
/// meets a config.json it refuses (#281).
pub fn cache_ttl_offered(provider: &str) -> &'static [CacheTtl] {
    match provider {
        "openai" => &[],
        provider => cache_ttl_choices(provider),
    }
}

/// How long a cache is asked to last unless set (Matt's call): an hour, so
/// an idle conversation is compacted just before it expires (`crate::idle`)
/// rather than paying for the whole context again after 5 minutes. Only the
/// default: config.json holds nothing new, and a set "5m" still wins.
pub const DEFAULT_CACHE_TTL: CacheTtl = CacheTtl::OneHour;

/// OpenAI's own lifetime from GPT-5.6 on, which its requests ask for by
/// sending nothing: at least 30 minutes. The ChatGPT subscription (Codex)
/// lets no request choose, and keeps it as long (measured, #281).
pub const OPENAI_CACHE_TTL: CacheTtl = CacheTtl::ThirtyMinutes;

impl Config {
    /// How long the prompt cache of `model` ("provider/model id", or a
    /// provider alone) lasts: its own setting, its provider's, or the
    /// provider's default (`DEFAULT_CACHE_TTL` on Anthropic,
    /// `OPENAI_CACHE_TTL` on OpenAI's models that have one); None where
    /// Claktory can neither choose it nor know it.
    pub fn cache_ttl(&self, model: &str) -> Option<CacheTtl> {
        let (provider, id) = model.split_once('/').unwrap_or((model, ""));
        let set = || self.prompt_cache.get(model).or_else(|| self.prompt_cache.get(provider)).copied();
        // A model that keeps its cache as OpenAI likes: unknown.
        let known = id.is_empty() || factory_agent::providers::catalog::has_cache_lifetime(provider, id);
        match provider {
            "anthropic" => Some(set().unwrap_or(DEFAULT_CACHE_TTL)),
            "openai" if known => Some(set().unwrap_or(OPENAI_CACHE_TTL)),
            "openai-codex" if known => Some(OPENAI_CACHE_TTL),
            _ => None,
        }
    }

    /// The default prompt an agent can go back to, with its placeholders:
    /// Rivet's, as this version ships it. None for any other agent.
    pub fn default_prompt(agent: &AgentConfig) -> Option<&'static str> {
        (agent.id == RIVET).then(|| RIVET_PROMPT.trim_end())
    }

    /// Leaves out pins that can't be (`crate::pins`): agents gone, outside
    /// projects (already at the top), in an archived project, or pinned
    /// twice. Says whether any went, so the file is written back.
    pub fn prune_pins(&mut self) -> bool {
        let before = self.pinned_agents.len();
        let mut seen = std::collections::BTreeSet::new();
        let pinned = std::mem::take(&mut self.pinned_agents);
        self.pinned_agents = pinned
            .into_iter()
            .filter(|id| self.agent(id).is_some_and(|agent| agent.project.is_some() && !self.archived(agent)) && seen.insert(id.clone()))
            .collect();
        self.pinned_agents.len() != before
    }

    /// Lists each project in one group at most, the first that listed it,
    /// and only projects that exist (`crate::project_groups`). Says whether
    /// any changed, so the file is written back.
    pub fn prune_project_groups(&mut self) -> bool {
        let projects: std::collections::BTreeSet<&str> = self.projects.iter().map(|project| project.id.as_str()).collect();
        let mut seen = std::collections::BTreeSet::new();
        let mut changed = false;
        for group in &mut self.project_groups {
            let before = group.projects.len();
            group.projects.retain(|id| projects.contains(id.as_str()) && seen.insert(id.clone()));
            changed |= group.projects.len() != before;
        }
        changed
    }

    /// The group a project is in, if any.
    pub fn project_group_of(&self, project: &str) -> Option<&ProjectGroupConfig> {
        self.project_groups.iter().find(|group| group.projects.iter().any(|id| id == project))
    }

    /// Gives an agent whose prompt is still a default Claktory shipped (any
    /// version, trailing whitespace aside) this version's, so a prompt nobody
    /// edited follows the default; a prompt someone edited stays theirs. Says
    /// whether any changed, so the file is written back.
    pub fn follow_default_prompts(&mut self) -> bool {
        let mut changed = false;
        for agent in &mut self.agents {
            if let Some(default) = Config::default_prompt(agent)
                && agent.prompt != default
                && shipped_default(&agent.prompt)
            {
                agent.prompt = default.to_owned();
                changed = true;
            }
        }
        changed
    }

    /// Gives every agent without a color one, and says whether any needed
    /// it, so the file is written back. An agent keeps the color it had in
    /// `before`, the config this one replaces, and one new since gets
    /// `next_color`. With no `before` (the file read at start, maybe from
    /// before colors were saved) an agent gets the color its place in the
    /// list used to give it, so nothing looks different.
    pub fn keep_colors(&mut self, before: Option<&Config>) -> bool {
        let mut filled = false;
        for index in 0..self.agents.len() {
            if !self.agents[index].color.is_empty() {
                continue;
            }
            let color = match before {
                None => AGENT_COLORS[index % AGENT_COLORS.len()].to_owned(),
                Some(before) => match before.agent(&self.agents[index].id) {
                    Some(old) if !old.color.is_empty() => old.color.clone(),
                    _ => self.next_color().to_owned(),
                },
            };
            self.agents[index].color = color;
            filled = true;
        }
        filled
    }

    /// The color a new agent gets: the one that looks least like any color
    /// the agents have, so they're all as easy to tell apart as they can be.
    /// Once every color is taken, the one fewest agents have.
    pub fn next_color(&self) -> &'static str {
        let mut used = Vec::with_capacity(self.agents.len());
        for agent in &self.agents {
            if let Some(color) = AGENT_COLORS.iter().position(|color| *color == agent.color) {
                used.push(color);
            }
        }
        let mut best = (0, f32::MIN, usize::MAX);
        for (candidate, rgb) in AGENT_RGB.iter().enumerate() {
            // How far it is from the closest color in use, and how many have it.
            let mut nearest = f32::INFINITY;
            let mut uses = 0;
            for &color in &used {
                nearest = nearest.min(oklab_distance(*rgb, AGENT_RGB[color]));
                uses += usize::from(color == candidate);
            }
            let better = match nearest.total_cmp(&best.1) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Equal => uses < best.2,
                std::cmp::Ordering::Less => false,
            };
            if better {
                best = (candidate, nearest, uses);
            }
        }
        AGENT_COLORS[best.0]
    }
}

/// How different two colors look: their distance in Oklab, a color space
/// where equal distances look about equally different.
fn oklab_distance(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (a, b) = (oklab(a), oklab(b));
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn oklab(rgb: [u8; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|channel| {
        let c = f32::from(channel) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub fn check_effort(effort: &str) -> Result<(), Invalid> {
    if EFFORTS.contains(&effort) { Ok(()) } else { Err(Invalid::BadEffort(effort.to_owned())) }
}

/// A readable id derived from `name` that `taken` doesn't already use:
/// "Release Notes" → "release-notes", then "release-notes-2", ...
/// An id for a new agent named `name` in `project`: its name ("frontend");
/// when an agent in another project has that id, the project's id and its
/// name ("web-site-frontend"); otherwise a number ("frontend-2").
/// `same_project` says whether the agent with an id is in `project`.
pub fn agent_id(name: &str, project: Option<&str>, taken: impl Fn(&str) -> bool, same_project: impl Fn(&str) -> bool) -> String {
    let base = unique_id(name, "agent", |_| false);
    if let Some(project) = project
        && taken(&base)
        && !same_project(&base)
    {
        let flavored = format!("{project}-{base}");
        if !taken(&flavored) {
            return flavored;
        }
    }
    unique_id(&base, "agent", taken)
}

pub fn unique_id(name: &str, fallback: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut base = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            base.push(c.to_ascii_lowercase());
        } else if !base.is_empty() && !base.ends_with('-') {
            base.push('-');
        }
    }
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        base = fallback.to_owned();
    }
    if !taken(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}-{n}");
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// UI state that belongs to the workspace rather than to a device (tenet 7).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_project: Option<String>,
    /// Each project's explorer, by project id, and each of its folders' by
    /// "<project id>/<folder id>".
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub explorer: std::collections::BTreeMap<String, FolderView>,
    /// Agents with a run that ended since the person last opened them.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unseen: std::collections::BTreeSet<String>,
    /// The extension whose panel is open beside each agent, by agent id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub open_panels: std::collections::BTreeMap<String, String>,
    /// Agents whose nested agents are folded away in the sidebar.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub collapsed: std::collections::BTreeSet<String>,
    /// Project folders (project id, folder id) whose agents are folded away in the sidebar.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub collapsed_folders: std::collections::BTreeSet<(String, String)>,
    /// Projects folded in the sidebar (Lucy's ux/projects-sidebar.md §4).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub collapsed_projects: std::collections::BTreeSet<String>,
    /// Project groups folded in the sidebar, by group id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub collapsed_project_groups: std::collections::BTreeSet<String>,
    /// The sidebar's Projects and Chats sections, folded away.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub projects_collapsed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chats_collapsed: bool,
    /// The most panes `show` keeps open besides the conversation (Settings
    /// → Display), 1 to `MAX_OPEN_PANES`; 0 for `DEFAULT_OPEN_PANES`. Kept
    /// here rather than in config.json, which a backend from before it
    /// would refuse whole after a rollback.
    #[serde(default, skip_serializing_if = "is_zero_count")]
    pub max_open_panes: u32,
}

/// How a project's explorer is opened up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FolderView {
    /// Expanded folders, relative to the project folder.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub expanded: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show_all: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_giving_an_admin_agent_the_browser_reads_with_it_off_and_asks_to_be_saved() {
        let root = Path::new("/tmp/claktory-config-test");
        let mut config = Config::default();
        let text = config.to_json(root).expect("json");
        assert!(Config::parse_settled(&text, root).expect("parses").1.is_empty(), "nothing to save");
        config.agents[0].extensions.entry(crate::extensions::browser::ID.to_owned()).or_default().insert("enabled".to_owned(), Value::Bool(true));
        let text = config.to_json(root).expect("json");
        let (read, dropped) = Config::parse_settled(&text, root).expect("parses");
        assert_eq!(dropped, [read.agents[0].id.clone()], "saved, so the file no longer has it on");
        assert!(!browser_on(&read.agents[0]));
    }

    /// Agents make accounts with the person's chosen email, else the
    /// account's; one that isn't an email address isn't kept.
    #[test]
    fn the_signup_email_is_the_chosen_one_else_the_accounts_and_an_address() {
        let mut config = Config::default();
        assert_eq!(config.signup_email(" matt@mail.example "), "matt@mail.example");
        assert_eq!(config.signup_email(""), "");
        config.user.signup_email = "agents@mail.example".into();
        assert_eq!(config.signup_email("matt@mail.example"), "agents@mail.example");
        assert!(config.validate().is_ok());
        for bad in ["matt", "matt@", "@mail.example", "matt@mail", "matt@.example", "ma tt@mail.example", "matt@mail.example.", "m\u{202E}att@mail.example"] {
            config.user.signup_email = bad.into();
            assert!(matches!(config.validate(), Err(Invalid::BadSignupEmail(_))), "{bad:?}");
        }
        config.user.signup_email = format!("{}@mail.example", "m".repeat(250));
        assert!(matches!(config.validate(), Err(Invalid::BadSignupEmail(_))), "too long");
    }

    /// Row 1730: what a name may not hold, and the same name without it.
    #[test]
    fn a_name_holds_nothing_that_hides_or_reorders_text() {
        for hiding in ["Ana\u{202E}", "A\u{2066}na\u{2069}", "A\u{200E}na", "Ana\u{061C}", "A\u{200B}na", "A\u{200D}na", "\u{FEFF}Ana", "An\u{2060}a", "Ana\n", "A\u{7}na", "\u{FE0F}Ana"] {
            assert!(name_hides(hiding), "{hiding:?}");
        }
        for fine in ["Ana", "Ana Lee", "Ana \u{2764}\u{FE0F}", "Zoë", "Студия", "スタジオ", ""] {
            assert!(!name_hides(fine), "{fine:?}");
        }
        assert_eq!(clean_name("\u{202E}Mac\u{200B} mini\u{2066}\u{2069}\u{FEFF}"), "Mac mini");
        assert_eq!(clean_name("Two\nlines\u{7}"), "Two lines");
        assert_eq!(clean_name("\u{2764}\u{200B}\u{FE0F}\u{FE0F} \u{FE0F}x"), "\u{2764}\u{FE0F} x");
        assert!(!name_hides(&clean_name("\u{2764}\u{200B}\u{FE0F}\u{FE0F} \u{FE0F}x")));
        assert_eq!(clean_name("\u{200B}\u{202E}"), "");
    }

    /// A file's names are cleaned, not refused, so a file kept before still
    /// reads; one left empty is its entry's id. A device's are refused.
    #[test]
    fn names_in_the_file_are_cleaned_and_from_a_device_refused() {
        let text = r#"{"name": "Studio\u202e", "user": {"name": "Ma\u200btt"},
            "projects": [{"id": "site", "name": "\u200b", "path": "/tmp/site", "folders": [{"id": "app", "name": "App\u2066", "path": "/tmp/app"}]}],
            "agents": [{"id": "ana", "name": "A\u202ana", "role": "Back\u200dend", "project": "site",
                "prompt": "", "model": "anthropic/claude-haiku-4-5", "effort": "low"}]}"#;
        // A full path on Windows starts with its drive.
        #[cfg(windows)]
        let text = &text.replace("\"/tmp/", "\"C:/tmp/");
        let config = Config::parse(text, Path::new("/tmp")).expect("reads");
        assert_eq!((config.name.as_str(), config.user.name.as_str()), ("Studio", "Matt"));
        assert_eq!((config.projects[0].name.as_str(), config.projects[0].folders[0].name.as_str()), ("site", "App"));
        assert_eq!((config.agents[0].name.as_str(), config.agents[0].role.as_str()), ("Ana", "Backend"));
        let mut renamed = config.clone();
        renamed.agents[0].name = "A\u{202E}na".into();
        assert!(matches!(renamed.validate(), Err(Invalid::BadName("name", name)) if name == "Ana"));
        let mut renamed = config;
        renamed.projects[0].folders[0].name = "App\u{FEFF}".into();
        assert!(matches!(renamed.validate(), Err(Invalid::BadName("folder name", _))));
    }

    /// A joiner between two emoji is theirs, kept and allowed; anywhere else
    /// it's taken out of a name, and refused in one from a device (Fugo
    /// 53113). The refusal names the field.
    #[test]
    fn a_joiner_only_between_emoji() {
        for kept in ["👩\u{200D}💻", "🏳\u{FE0F}\u{200D}🌈", "❤\u{FE0F}\u{200D}🔥", "🧑🏽\u{200D}💻"] {
            assert!(!name_hides(kept), "{kept:?}");
            assert_eq!(clean_name(kept), kept);
        }
        for (hides, clean) in [
            ("A\u{200D}na", "Ana"),
            ("\u{200D}👍", "👍"),
            ("👍\u{200D}", "👍"),
            ("👍\u{200D}\u{200D}💻", "👍💻"),
            ("a\u{200D}💻", "a💻"),
        ] {
            assert!(name_hides(hides), "{hides:?}");
            assert_eq!(clean_name(hides), clean);
            assert!(!name_hides(clean));
        }
        let text = r#"{"agents": [{"id": "ana", "name": "Ana", "role": "🧑🏽‍💻",
            "prompt": "", "model": "anthropic/claude-haiku-4-5", "effort": "low"}]}"#;
        let mut config = Config::parse(text, Path::new("/tmp")).expect("reads");
        assert_eq!(config.agents[0].role, "🧑🏽\u{200D}💻");
        config.agents[0].role = "Back\u{200D}end".into();
        let refused = config.validate().expect_err("refused");
        assert!(matches!(&refused, Invalid::BadName("role", role) if role == "Backend"));
        assert_eq!(refused.to_string(), "role \"Backend\" can't have line breaks or hidden characters");
    }

    /// How long each model's cache lasts: Anthropic's an hour unless set;
    /// OpenAI's from GPT-5.6 on 30 minutes unless set, the subscription's
    /// always (it can't be asked for more), and earlier models' unknown.
    #[test]
    fn each_provider_s_cache_lifetime_is_known_or_set_or_none() {
        let mut config = Config::default();
        let ttl = |config: &Config, model: &str| config.cache_ttl(model).map(CacheTtl::as_str);
        assert_eq!(ttl(&config, "anthropic/claude-opus-4-8"), Some("1h"));
        assert_eq!(ttl(&config, "openai/gpt-5.6-sol"), Some("30m"));
        assert_eq!(ttl(&config, "openai"), Some("30m"));
        assert_eq!(ttl(&config, "openai/gpt-5.5"), None, "kept as OpenAI likes");
        assert_eq!(ttl(&config, "openai-codex/gpt-6.1-sol"), Some("30m"));
        assert_eq!(ttl(&config, "openai-codex"), Some("30m"));
        assert_eq!(ttl(&config, "openrouter/anthropic/claude-opus-4.5"), None);
        config.prompt_cache.insert("openai".into(), CacheTtl::TwelveHours);
        assert_eq!(ttl(&config, "openai/gpt-5.6-sol"), Some("12h"));
        assert_eq!(ttl(&config, "openai/gpt-5.5"), None);
        assert!(config.validate().is_ok());
        config.prompt_cache.insert("openai".into(), CacheTtl::OneHour);
        assert!(config.validate().is_err(), "an hour isn't OpenAI's");
        config.prompt_cache.clear();
        config.prompt_cache.insert("openai-codex".into(), CacheTtl::ThirtyMinutes);
        assert!(config.validate().is_err(), "the subscription can't choose");
        // This release offers no choice for OpenAI yet; it reads one.
        assert!(cache_ttl_offered("openai").is_empty());
        assert_eq!(cache_ttl_offered("anthropic"), [CacheTtl::FiveMinutes, CacheTtl::OneHour]);
    }

    /// How windows open, as the settings file says: one app's setting
    /// comes before every app's, and a kind that isn't one is an error in
    /// the file, naming it.
    #[test]
    fn windows_open_as_the_settings_file_says_and_an_unknown_kind_is_an_error() {
        let root = Path::new("/tmp/claktory-home");
        let text = r#"{"display": {"open_filling_window": {"app": true, "app:charts": false, "pdf": true}}}"#;
        let config = Config::parse(text, root).expect("it reads");
        assert_eq!(config.display.fills("app", "charts"), Some(false));
        assert_eq!(config.display.fills("app", "notes"), Some(true));
        assert_eq!(config.display.fills("pdf", ""), Some(true));
        assert_eq!(config.display.fills("text", ""), None);
        // A sound file's pane, as the viewer's kinds name it.
        let sound = Config::parse(r#"{"display": {"open_filling_window": {"audio": true}}}"#, root).expect("audio reads");
        assert_eq!(sound.display.fills("audio", ""), Some(true));
        let wrong = Config::parse(r#"{"display": {"open_filling_window": {"chat": true}}}"#, root).expect_err("the conversation isn't one");
        assert!(wrong.to_string().contains("\"chat\" isn't a kind of window Claktory opens."), "{wrong}");
    }

    /// A newer Claktory's settings, read after the supervisor went back to
    /// this one: every part of the file reads, and keeps them for when the
    /// newer one comes back.
    #[test]
    fn settings_this_version_doesnt_know_are_kept_wherever_they_are() {
        let root = Path::new("/tmp/claktory-home");
        let text = r#"{
            "pane_rules": {"max": 3},
            "display": {"sidebar_width": 300, "max_open_panes": 5},
            "account": {"enabled": false, "region": "eu"},
            "compaction": {"idle": true, "later": 1},
            "vault": {"unlock_minutes": 5, "touch_id": true},
            "resources": {"gpu_percent": 80},
            "remote": {"relays": [], "mesh": "on"},
            "user": {"name": "Matt", "avatar": {"seed": "ab", "hue": 3}},
            "projects": [{"id": "site", "name": "Site", "path": "/tmp/site", "pinned": true,
                          "folders": [{"id": "ui", "name": "UI", "path": "/tmp/site/ui", "color": "red"}]}],
            "agents": [{"id": "ed", "name": "Ed", "model": "anthropic/claude-sonnet-4-5", "effort": "off",
                        "purpose": "Old name for the prompt.", "notify": "always", "avatar": {"shape": "circle", "ring": 2}}]
        }"#;
        // A full path on Windows starts with its drive.
        #[cfg(windows)]
        let text = &text.replace("\"/tmp/", "\"C:/tmp/");
        let config = Config::parse(text, root).expect("a newer Claktory's settings read");
        assert_eq!(config.agents[0].prompt, "Old name for the prompt.", "the old alias still reads");
        assert_eq!(config.display.sidebar_width, 300.0);
        let mut keys = config.unknown_keys();
        keys.sort();
        assert_eq!(
            keys,
            [
                "account.region",
                "agents[ed].avatar.ring",
                "agents[ed].notify",
                "compaction.later",
                "display.max_open_panes",
                "pane_rules",
                "projects[site].folders[ui].color",
                "projects[site].pinned",
                "remote.mesh",
                "resources.gpu_percent",
                "user.avatar.hue",
                "vault.touch_id",
            ]
        );
        // Written back as they were, whichever form the file takes.
        for written in [config.to_json(root).expect("json"), config.to_json_keeping_form(root, text).expect("json")] {
            let value: Value = serde_json::from_str(&written).expect("json");
            assert_eq!(value["pane_rules"]["max"], 3, "{written}");
            assert_eq!(value["display"]["max_open_panes"], 5);
            assert_eq!(value["vault"]["touch_id"], true);
            assert_eq!(value["remote"]["mesh"], "on");
            assert_eq!(value["user"]["avatar"]["hue"], 3);
            assert_eq!(value["projects"][0]["pinned"], true);
            assert_eq!(value["projects"][0]["folders"][0]["color"], "red");
            assert_eq!(value["agents"][0]["notify"], "always");
            assert_eq!(value["agents"][0]["avatar"]["ring"], 2);
            assert_eq!(Config::parse(&written, root).expect("reads again"), config);
        }
    }

    /// A changed rivet-prompt.md needs its hash in SHIPPED_RIVET_PROMPTS, or
    /// the next version wouldn't know it as a default.
    #[test]
    fn this_versions_rivet_prompt_is_a_shipped_default() {
        assert!(
            shipped_default(RIVET_PROMPT),
            "add rivet-prompt.md's SHA-256 (without trailing whitespace) to SHIPPED_RIVET_PROMPTS, keeping the others"
        );
        assert!(shipped_default(&format!("{}\n\n \t", RIVET_PROMPT.trim_end())), "trailing whitespace aside");
        assert!(!shipped_default(&format!("{} Be brief.", RIVET_PROMPT.trim_end())));
        assert!(!Config::default().follow_default_prompts(), "a new Claktory's is this version's");
    }

    /// The fallback-model fields (#225) are checked like any other model
    /// name, and empty means none.
    #[test]
    fn fallback_models_are_validated_and_optional() {
        let mut config = Config::default();
        assert!(config.validate().is_ok(), "empty fallbacks are fine");
        config.default_fallback_model = "not-a-model".into();
        assert!(config.validate().is_err());
        config.default_fallback_model = "anthropic/claude-haiku-4-5".into();
        assert!(config.validate().is_ok());
        config.agents[0].fallback_model = "nope".into();
        assert!(config.validate().is_err());
        config.agents[0].fallback_model = "anthropic/claude-sonnet-4-5".into();
        assert!(config.validate().is_ok());
    }
}
