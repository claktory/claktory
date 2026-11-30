//! The errand's reader (agent-browser.md §3.1, §5.4): Claktory's Chrome
//! extension's reader, `browser-extension/src/content.js`, included as it
//! is and run in an isolated world of the errand's page, which the page can
//! neither see nor call. Its refusal rules and escaping hold as they do in
//! the person's Chrome; on top of them, an agreement that binds the person
//! as a payment does is theirs, every agreement ticked is logged, and
//! clicks are the browser's own input, as a person's are.
//!
//! What it answers is read as strictly as the extension's
//! (`browser::schema`): the page is hostile.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use std::sync::Mutex;
use serde_json::{Value, json};

use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;

use super::cdp::{Cdp, Error, Sent, WAIT};
use super::keys;
use super::pace::{self, Point};
use crate::browser::schema::{self, Answer, Op};

/// The reader, as the extension ships it.
const CONTENT: &str = include_str!("../../../../browser-extension/src/content.js");
/// The longest pause between keys typed into a list for it to jump to an
/// option: lists start over after about a second.
const TYPE_AHEAD_GAP: Duration = Duration::from_millis(600);

/// The isolated world's name.
const WORLD: &str = "claktory-errand";

/// The most page targets asked which one is shown.
const MOST_PAGES: usize = 16;

/// How long a relaunched Chrome is given to list the tabs it restores.
const RESTORING: std::time::Duration = std::time::Duration::from_secs(2);

/// How likely a page target is the errand's tab: seen, then where the
/// errand last was, then with an address.
fn rank(visible: bool, last: bool, url: &str) -> u8 {
    u8::from(visible) * 4 + u8::from(last) * 2 + u8::from(!blank(url))
}

fn blank(url: &str) -> bool {
    url.is_empty() || url == "about:blank"
}

/// Whether a page at `url` may be the agent's to drive: blank, or where
/// the fence lets the browser go (an https site on the internet).
pub(crate) fn drivable(url: &str) -> bool {
    blank(url) || super::fence::check(url).is_ok()
}

/// Which reader it is, written into its source: the errand's copy says
/// true, so nothing a page sets can change which rules it keeps.
const EXTENSION_MODE: &str = "  const ERRAND = false;\n";
const ERRAND_MODE: &str = "  const ERRAND = true;\n";

/// What the reader gets in place of the extension's `chrome`: the listener
/// it adds becomes `__claktoryAsk`, a promise of its answer as JSON; and an
/// element's `click()`, in this world only, notes where the element is
/// instead, for the browser to click there as a person would.
fn source() -> String {
    let content = CONTENT.replacen(EXTENSION_MODE, ERRAND_MODE, 1);
    format!(
        "(() => {{\n\
         if (globalThis.__claktoryAsk) return;\n\
         HTMLElement.prototype.click = function () {{\n\
           const r = this.getBoundingClientRect();\n\
           globalThis.__claktoryClick = {{x: r.left + r.width / 2, y: r.top + r.height / 2}};\n\
         }};\n\
         const chrome = {{runtime: {{id: '{WORLD}', onMessage: {{addListener: (listener) => {{\n\
           globalThis.__claktoryAsk = (command) => new Promise((reply) => {{\n\
             if (listener(command, {{id: '{WORLD}'}}, reply) !== true) reply({{error: 'unsupported_page', why: 'the page couldn\\'t be read'}});\n\
           }}).then((answer) => JSON.stringify(answer));\n\
         }}}}}}}};\n\
         {content}\n\
         }})();"
    )
}

/// Recognises a check that the visitor is a person, which an automated
/// browser can't pass (Melone 37116, Bruno 37122): Cloudflare's "Just a
/// moment..." page or its challenge form, a Turnstile frame that shows,
/// Google's /sorry page, DataDome's captcha frame that shows and HUMAN's
/// px-captcha. Not Cloudflare's script a site keeps on its ordinary pages
/// once the check passed, nor a frame it hides (Ghiaccio 40233: a shop's
/// cookie wall read as a second check). Run in the reader's world, so the
/// page can't hide one by changing what its own scripts see. Its answer:
/// who's checking, or "".
const CHECK: &str = r#"(() => {
  const shown = (el) => {
    const box = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    return box.width >= 20 && box.height >= 20 && style.display !== 'none' && style.visibility !== 'hidden' && Number(style.opacity) > 0;
  };
  const any = (selector) => Array.from(document.querySelectorAll(selector)).some(shown);
  const title = (document.title || '').trim().toLowerCase();
  if (title === 'just a moment...' || title === 'just a moment\u2026') return 'cloudflare';
  if (/(^|\.)google\.[a-z.]+$/.test(location.hostname) && location.pathname.startsWith('/sorry')) return 'google';
  if (document.querySelector('script[src*="/cdn-cgi/challenge-platform/"][src*="/orchestrate/"],#challenge-form,#challenge-stage')) return 'cloudflare';
  if (any('iframe[src*="challenges.cloudflare.com"]')) return 'cloudflare';
  if (any('iframe[src*="captcha-delivery.com"]')) return 'datadome';
  if (document.querySelector('#px-captcha,[id^="px-captcha"]')) return 'human';
  if (any('iframe[src*="arkoselabs.com"],iframe[src*="funcaptcha.com"],iframe[src*="arkoselabs.cn"]')) return 'arkose';
  if (any('iframe[src*="/recaptcha/"][src*="bframe"]')) return 'recaptcha';
  if (any('iframe[src*="hcaptcha.com"][src*="frame=challenge"]')) return 'hcaptcha';
  return '';
})()"#;

/// Whether the field (in the reader's world) takes a code that verifies
/// an account: a text, telephone or number field, not masked, marked for a
/// one-time code or named for a code or a verification; never one named
/// for a card, a bank account, a password, a passkey or a PIN.
const ACCOUNT_CODE: &str = r#"function () {
  if (!(this instanceof HTMLInputElement) || !this.isConnected || this.ownerDocument !== document || this.disabled || this.readOnly) return false;
  if (!['text', 'tel', 'number'].includes((this.type || 'text').toLowerCase())) return false;
  const tokens = (this.getAttribute('autocomplete') || '').toLowerCase().split(/\s+/);
  if (tokens.some((token) => token.startsWith('cc-') || token.endsWith('password'))) return false;
  const security = getComputedStyle(this).webkitTextSecurity;
  if (security && security !== 'none') return false;
  const text = (el) => (el ? el.innerText || el.textContent || '' : '');
  const group = this.closest('[role=group],fieldset');
  const words = [
    Array.from(this.labels || []).map(text).join(' '),
    this.getAttribute('aria-label') || '', this.placeholder || '', this.name || '', this.id || '',
    group ? (group.getAttribute('aria-label') || '') + ' ' + text(group.querySelector('legend')) : '',
  ].join(' ');
  if (/card|cvc|cvv|csc|iban|account number|routing|expir|password|passkey|social security|ssn|\bpin\b/i.test(words)) return false;
  return tokens.includes('one-time-code') || /code|verif|one-time|otp/i.test(words);
}"#;

/// Words on a control that make it an agreement. An agent may accept one
/// as part of what the person asked, unless it [`binds`] them. A heuristic,
/// as the reader's own rules are.
pub(crate) fn agreement(words: &str) -> bool {
    let words = words.to_lowercase();
    ["i agree", "agree to", "accept", "terms", "agreement", "consent"].iter().any(|word| words.contains(word))
}

/// Words of an agreement that bind the person as a payment does: to pay,
/// to sign a document or to a debit from their account, in the languages
/// sites most often use. Such an agreement stays the person's. A heuristic
/// over words, erring toward the person.
pub(crate) fn binds(words: &str) -> bool {
    let words = words.to_lowercase();
    let pays = [
        "pay",
        "charge",
        "billing",
        "bill ",
        "subscription",
        "subscribe",
        "fee",
        "price",
        "purchase",
        "trial",
        "renew",
        "$",
        "€",
        "£",
        "¥",
        "abonn",
        "suscrip",
        "abbonam",
        "zahl",
        "kosten",
        "paiement",
        "pago",
        "prix",
        "precio",
        "preis",
        "essai",
    ];
    pays.iter().any(|word| words.contains(word)) || signs_or_debits(&words)
}

/// Words that sign a document or set up a debit from the person's account,
/// as whole words, so a designer, a confirmation or Feedback isn't one.
pub(crate) fn signs_or_debits(words: &str) -> bool {
    let words = words.to_lowercase();
    let starts = [
        "signatur",
        "esign",
        "signer",
        "signez",
        "unterschr",
        "unterzeichn",
        "firma",
        "debit",
        "lastschrift",
        "prélèvement",
        "prelevement",
        "addebit",
        "domiciliaci",
    ];
    let tokens: Vec<&str> = words.split(|c: char| !c.is_alphanumeric()).filter(|token| !token.is_empty()).collect();
    tokens.iter().enumerate().any(|(n, token)| {
        starts.iter().any(|start| token.starts_with(start))
            || matches!(*token, "mandate" | "mandates" | "mandat" | "mandato")
            // To sign, but not to sign up, in or on.
            || (matches!(*token, "sign" | "signs" | "signed" | "signing")
                && !matches!(tokens.get(n + 1).copied(), Some("up" | "in" | "on" | "out" | "into" | "off" | "me")))
    })
}

/// Why a box that pays, signs or sets up a debit isn't the agent's.
pub(crate) const AGREEMENT: &str =
    "an agreement to pay, to sign or to a debit: the person accepts it (browser_handoff, kind \"agreement\")";

/// Why another control that pays, signs or sets up a debit ("Agree and
/// subscribe", "Adopt and Sign", "Confirm mandate") isn't the agent's.
pub(crate) const AGREEMENT_TO_PAY: &str = "it agrees to pay, to sign or to a debit: the person's (browser_handoff, kind \"payment\")";

/// Why an agreement in a frame of another site (an ad, a widget) is never
/// accepted.
const ANOTHER_SITES_AGREEMENT: &str = "an agreement in a frame of another site: neither yours nor Claktory's to accept";

/// The control an agent's click may agree with, called on the element
/// clicked: the box it ticks (itself, or the box whose label or
/// aria-labelledby it's inside), else itself; all the words that box says
/// (its visible label first, then its own text, aria-labelledby and
/// aria-label, each once: the read's name stops at 200 characters and
/// takes only one of them), whether it's ticked now, whether it's a box
/// and the one clicked, and whether it's a link that goes nowhere (its
/// href empty or `#…`, so what acts is the page's own code).
pub(crate) const CONTROL_STATE: &str = r#"function () {
  if (!this.isConnected) return null;
  const text = (node) => (node.innerText || node.textContent || '');
  const tickable = (el) => el instanceof HTMLInputElement
    ? ['checkbox', 'radio'].includes((el.type || '').toLowerCase())
    : ['checkbox', 'radio', 'switch'].includes((el.getAttribute('role') || '').toLowerCase());
  const says = (el) => {
    const parts = [];
    if (el.labels) for (const label of el.labels) parts.push(text(label));
    const around = el.closest('label');
    if (around) parts.push(text(around));
    if (!(el instanceof HTMLInputElement)) parts.push(text(el));
    for (const id of (el.getAttribute('aria-labelledby') || '').split(/\s+/).filter(Boolean)) {
      const by = document.getElementById(id);
      if (by) parts.push(text(by));
    }
    parts.push(el.getAttribute('aria-label') || '');
    const kept = [];
    for (const part of parts.map((part) => part.trim()).filter(Boolean)) if (!kept.includes(part)) kept.push(part);
    return kept.join(' ').slice(0, 20000);
  };
  let box = tickable(this) ? this : null;
  const label = box ? null : this.closest('label');
  if (label && label.control && tickable(label.control)) box = label.control;
  for (let at = this; at && !box; at = at.parentElement) {
    if (!at.id) continue;
    box = Array.from(document.querySelectorAll('[aria-labelledby]'))
      .find((el) => tickable(el) && el.getAttribute('aria-labelledby').split(/\s+/).includes(at.id)) || null;
  }
  const el = box || this;
  const ticked = el instanceof HTMLInputElement ? el.checked : el.getAttribute('aria-checked') === 'true';
  const link = this.closest('a');
  const href = link ? (link.getAttribute('href') || '').trim() : null;
  return {words: says(el), ticked, box: !!box, own: box === this, inert: href !== null && (href === '' || href.startsWith('#'))};
}"#;

/// What [`CONTROL_STATE`] says of a clicked element.
struct Control {
    words: String,
    ticked: bool,
    /// It ticks a box: itself, or one it labels.
    box_: bool,
    /// It's that box itself.
    own: bool,
    /// A link that goes nowhere: a button in disguise.
    inert: bool,
}

/// An agreement an agent's click accepts, as checked before the click.
struct Agreeing {
    /// Its words, one line, at most [`super::log::AGREEMENT_MAX`] characters.
    words: String,
    /// The origin of its frame; None in the page itself.
    frame: Option<String>,
    /// Whether it was ticked already: a click then unticks it.
    ticked: bool,
    /// The box is what's clicked, not something in its label.
    own: bool,
}

/// A button that agrees as it's pressed ("Agree and continue", "Accept").
fn agreeing_button(role: &str, words: &str) -> bool {
    let words = words.to_lowercase();
    role == "button" && ["agree", "accept", "consent"].iter().any(|word| words.contains(word))
}

/// Roles of a control that acts as it's pressed, which may sign or set up
/// a debit ("Adopt and Sign", "Confirm mandate"). Links only go somewhere.
fn acts(role: &str) -> bool {
    matches!(role, "button" | "menuitem" | "menuitemcheckbox" | "menuitemradio" | "option" | "tab")
}

/// Roles a box ticked to agree may have.
fn tickable(role: &str) -> bool {
    matches!(role, "checkbox" | "switch" | "radio")
}

/// The page's top frame, as Chrome says (bounded).
pub(crate) struct Frame {
    pub id: String,
    pub loader: String,
    pub url: String,
    /// Whose its document is (securityOrigin): for about:blank, the page
    /// that made it, if any.
    pub origin: String,
    /// The frame it's in, when it's a frame of another page: a session of
    /// a frame in another process (site isolation) has it as its root.
    /// Empty for a tab's own page.
    pub parent: String,
}

/// The reader's world in the page's current document.
struct World {
    /// Chrome's loader of the document it's in: a new one is a new page.
    loader: String,
    context: i64,
    /// The document as the agent names it.
    document: String,
}

/// The errand's page: its CDP session, and the reader in it.
pub(crate) struct Page {
    cdp: Arc<Cdp>,
    session: String,
    world: Mutex<Option<World>>,
    documents: AtomicU64,
    /// Where the errand may turn on two-step sign-in, as the person
    /// approved (`super::code::two_step_refusal`).
    two_step: std::sync::Mutex<Vec<String>>,
    /// The origins of the errand agent's own accounts, made with
    /// browser_sign_up (`crate::vault::Vault::own_accounts`): where a code
    /// field takes a code the agent read in its own email.
    own_accounts: std::sync::Mutex<Vec<String>>,
    /// What dismiss cleared: (document, what it was), so one that comes
    /// back isn't dismissed again in a loop (Fugo 40527).
    dismissed: Mutex<Vec<(String, String)>>,
    /// Refs read in a frame, and the frame's world they're acted on in.
    frame_refs: Mutex<std::collections::HashMap<String, frames::FrameRef>>,
    /// Sessions attached to frames in processes of their own, let go at
    /// the next read.
    frame_sessions: Mutex<Vec<String>>,
    /// The reader's worlds in frames in the page's process, by frame and
    /// document.
    frame_worlds: Mutex<std::collections::HashMap<(String, String), i64>>,
    /// The fields Claktory typed a login into, as the reader's world holds
    /// them: blacked out of every screenshot, whatever they show.
    filled: std::sync::Mutex<Vec<String>>,
    /// Agreements the agent's clicks ticked since the step began: (the
    /// origin of their frame, None in the page itself; their words), for
    /// the browser log.
    agreed: std::sync::Mutex<Vec<(Option<String>, String)>>,
}

impl Page {
    pub(crate) fn new(cdp: Arc<Cdp>, session: String) -> Page {
        Page {
            cdp,
            session,
            world: Mutex::new(None),
            documents: AtomicU64::new(0),
            two_step: std::sync::Mutex::new(Vec::new()),
            own_accounts: std::sync::Mutex::new(Vec::new()),
            dismissed: Mutex::new(Vec::new()),
            frame_refs: Mutex::default(),
            frame_sessions: Mutex::default(),
            frame_worlds: Mutex::default(),
            filled: std::sync::Mutex::default(),
            agreed: std::sync::Mutex::default(),
        }
    }

    /// The agreements the agent's clicks ticked since this was last asked:
    /// (the origin of their frame, None in the page itself; their words).
    pub(crate) fn take_agreed(&self) -> Vec<(Option<String>, String)> {
        std::mem::take(&mut *crate::locking::lock(&self.agreed))
    }

    /// Claktory typed a login into `object`.
    pub(crate) fn remember_filled(&self, object: &str) {
        let mut filled = crate::locking::lock(&self.filled);
        if filled.len() >= 64 {
            filled.remove(0);
        }
        filled.push(object.to_owned());
    }

    /// The fields Claktory typed a login into on this page.
    pub(crate) fn filled(&self) -> Vec<String> {
        crate::locking::lock(&self.filled).clone()
    }

    /// Where the errand may turn on two-step sign-in now.
    pub(crate) fn set_two_step(&self, origins: Vec<String>) {
        *crate::locking::lock(&self.two_step) = origins;
    }

    /// Where the person approved two-step sign-in.
    fn two_step(&self) -> Vec<String> {
        crate::locking::lock(&self.two_step).clone()
    }

    /// Where the errand agent's own accounts are now.
    pub(crate) fn set_own_accounts(&self, origins: Vec<String>) {
        *crate::locking::lock(&self.own_accounts) = origins;
    }

    /// Whether `text` goes into a code field the reader keeps from the
    /// agent (`target` of `document`) because it's a code the agent read in
    /// its own email for its own account: the page's own field, at the
    /// origin of an account it made (`set_own_accounts`), one that takes a
    /// code to verify it (`ACCOUNT_CODE`), and a code's characters only.
    /// Everywhere else a code field stays the person's.
    async fn takes_own_code(&self, document: &str, target: &str, text: &str) -> bool {
        let code = !text.is_empty()
            && text.chars().count() <= super::code::CODE_MAX
            && text.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-');
        if !code || self.in_a_frame(target) {
            return false;
        }
        let Ok(top) = self.frame().await else { return false };
        let origin = url::Url::parse(&top.origin).ok().filter(|url| url.scheme() == "https").map(|url| url.origin().ascii_serialization());
        if !origin.is_some_and(|origin| crate::locking::lock(&self.own_accounts).contains(&origin)) {
            return false;
        }
        let Ok((object, frame)) = self.element(document, target).await else { return false };
        if frame.id != top.id || frame.loader != top.loader {
            return false;
        }
        self.call("Runtime.callFunctionOn", json!({"objectId": object, "functionDeclaration": ACCOUNT_CODE, "returnByValue": true}))
            .await
            .is_ok_and(|answer| answer["result"]["value"] == true)
    }

    /// The agent's tab, attached and brought to the front: the one shown
    /// among those it may drive (`drivable`). Chrome can
    /// hold page targets its tab strip doesn't show (an about:blank beside
    /// the tabs a relaunch restored, Ghiaccio 38463), so with more than
    /// one, each is asked whether it's visible, in a world of Claktory's
    /// where its own script can't answer for it: a visible page beats a
    /// hidden one, then the one at `last` (the address the errand last
    /// drove: a relaunch gives tabs new ids, Ghiaccio 38596), then one with
    /// an address; the first of the best; the others are let go. A tab
    /// elsewhere (the person's mail, opened in their turn to copy a code,
    /// Fugo 38499) is never attached, read or moved. Just relaunched,
    /// Chrome lists the tabs it restores a moment later: it's given
    /// [`RESTORING`] to before a new blank tab is made for want of one.
    pub(crate) async fn shown(cdp: Arc<Cdp>, last: Option<&str>) -> Result<Page, Error> {
        let until = std::time::Instant::now() + RESTORING;
        let pages = loop {
            let targets = cdp.call("Target.getTargets", json!({}), None).await?;
            let pages: Vec<(String, String)> = targets["targetInfos"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|target| target["type"] == "page")
                .filter_map(|target| {
                    let id = target["targetId"].as_str().filter(|id| id.len() <= 128)?;
                    let url = target["url"].as_str().unwrap_or_default();
                    drivable(url).then(|| (id.to_owned(), url.to_owned()))
                })
                .take(MOST_PAGES)
                .collect();
            if !pages.is_empty() || std::time::Instant::now() >= until {
                break pages;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        };
        let attach = async |target: &str| -> Result<String, Error> {
            let attached = cdp.call("Target.attachToTarget", json!({"targetId": target, "flatten": true}), None).await?;
            Ok(attached["sessionId"].as_str().filter(|id| id.len() <= 128).unwrap_or_default().to_owned())
        };
        let detach = async |session: &str| {
            let _ = cdp.call("Target.detachFromTarget", json!({"sessionId": session}), None).await;
        };
        // (rank, target, session)
        let mut best: Option<(u8, String, String)> = None;
        let alone = pages.len() == 1;
        for (target, url) in &pages {
            let Ok(session) = attach(target).await else { continue };
            // Alone, it's the one, shown or not.
            let rank = if alone { 0 } else { rank(Page::new(cdp.clone(), session.clone()).visible().await, last == Some(url.as_str()), url) };
            match &best {
                Some((top, _, _)) if *top >= rank => detach(&session).await,
                _ => {
                    if let Some((_, _, worse)) = best.replace((rank, target.clone(), session)) {
                        detach(&worse).await;
                    }
                }
            }
        }
        // As it is now, not as listed: it may have gone elsewhere since.
        let mut chosen = None;
        if let Some((_, target, session)) = best {
            let page = Page::new(cdp.clone(), session.clone());
            if matches!(page.elsewhere().await, Ok(None)) {
                chosen = Some((target, page));
            } else {
                detach(&session).await;
            }
        }
        let (target, page) = match chosen {
            Some(chosen) => chosen,
            None => {
                let made = cdp.call("Target.createTarget", json!({"url": "about:blank"}), None).await?;
                let target = made["targetId"].as_str().unwrap_or_default().to_owned();
                let session = attach(&target).await?;
                (target, Page::new(cdp.clone(), session))
            }
        };
        // In front, so the person's live view shows the page the errand
        // drives.
        let _ = cdp.call("Target.activateTarget", json!({"targetId": target}), None).await;
        Ok(page)
    }

    /// A blank tab Chrome opened has its address bar focused, not the
    /// page, so a site loaded in it would read `document.hasFocus()` false
    /// until the first click, as no person's tab does: their click, or
    /// the address they typed and sent, gives the page the keyboard. One
    /// click while the tab is still blank, before any site is in it, gives
    /// it to the page, and it stays there as the errand's pages load.
    /// Needs an input lease held: the runner lets no click through
    /// without one.
    pub(super) async fn focus_if_blank(&self) {
        if !self.frame().await.is_ok_and(|frame| frame.url == "about:blank") {
            return;
        }
        for kind in ["mousePressed", "mouseReleased"] {
            if self.mouse(kind, (160.0, 120.0)).await.is_err() {
                return;
            }
        }
    }

    /// Whether the top frame is Chrome's own error page: a page that
    /// didn't load, one the fence stopped, or a site Safe Browsing flags,
    /// since the profile's policy lets no one past its warning. Asked at
    /// the moment of acting; a page Claktory can't read counts as one.
    pub(crate) async fn flagged(&self) -> bool {
        self.frame().await.map_or(true, |frame| frame.url.starts_with("chrome-error:"))
    }

    /// Where the page is when the agent may not drive it: not an https
    /// site on the internet (Chrome's error page, an http page), nor a
    /// blank page such a page wrote. Read, scroll and act refuse it.
    pub(crate) async fn elsewhere(&self) -> Result<Option<String>, Error> {
        let frame = self.frame().await?;
        let made_by = url::Url::parse(&frame.origin).ok().filter(|origin| matches!(origin.scheme(), "http" | "https"));
        let theirs = made_by.as_ref().is_some_and(|origin| super::fence::check(&origin.origin().ascii_serialization()).is_err());
        if drivable(&frame.url) && !theirs {
            return Ok(None);
        }
        let shown = url::Url::parse(&frame.url)
            .ok()
            .map(|url| url.origin().ascii_serialization())
            .filter(|origin| origin != "null")
            .or_else(|| made_by.map(|origin| origin.origin().ascii_serialization()))
            .unwrap_or_else(|| crate::browser::schema::one_line(&frame.url, 100));
        Ok(Some(shown))
    }

    /// Whether the page is shown, asked in a world of Claktory's.
    async fn visible(&self) -> bool {
        let asked = async {
            let Frame { id: frame, .. } = self.frame().await?;
            let made = self
                .call("Page.createIsolatedWorld", json!({"frameId": frame, "worldName": WORLD, "grantUniveralAccess": false}))
                .await?;
            let context = made["executionContextId"].as_i64().unwrap_or_default();
            let state = json!({"expression": "document.visibilityState", "contextId": context, "returnByValue": true});
            self.call("Runtime.evaluate", state).await
        };
        asked.await.is_ok_and(|said| said["result"]["value"] == "visible")
    }

    pub(crate) fn cdp(&self) -> &Arc<Cdp> {
        &self.cdp
    }

    pub(crate) fn session(&self) -> &str {
        &self.session
    }

    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value, Error> {
        self.cdp.call(method, params, Some(&self.session)).await
    }

    /// A call on `session` (a frame's in a process of its own), or the
    /// page's.
    async fn call_on(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value, Error> {
        self.cdp.call(method, params, Some(session.unwrap_or(&self.session))).await
    }

    /// The top frame: its id, its document's loader and its address.
    pub(crate) async fn frame(&self) -> Result<Frame, Error> {
        let tree = self.call("Page.getFrameTree", json!({})).await?;
        let frame = &tree["frameTree"]["frame"];
        let text = |key: &str, max: usize| frame[key].as_str().filter(|s| s.len() <= max).map(str::to_owned);
        match (text("id", 128), text("loaderId", 128), text("url", 8192)) {
            (Some(id), Some(loader), Some(url)) => Ok(Frame {
                id,
                loader,
                url,
                origin: text("securityOrigin", 512).unwrap_or_default(),
                parent: text("parentId", 128).unwrap_or_default(),
            }),
            _ => Err(Error::Refused("Page.getFrameTree".into(), "no top frame".into())),
        }
    }

    /// The name of the document the page shows now, as the agent reads it.
    pub(crate) async fn document(&self) -> Result<String, Error> {
        Ok(self.world().await?.1)
    }

    /// The reader's world in the current document, made when it's new:
    /// (its context, the document's name, whether it's new).
    async fn world(&self) -> Result<(i64, String, bool), Error> {
        let Frame { id: frame, loader, .. } = self.frame().await?;
        if let Some(world) = crate::locking::lock(&self.world).as_ref().filter(|world| world.loader == loader) {
            return Ok((world.context, world.document.clone(), false));
        }
        let made = self
            .call("Page.createIsolatedWorld", json!({"frameId": frame, "worldName": WORLD, "grantUniveralAccess": false}))
            .await?;
        let context = made["executionContextId"]
            .as_i64()
            .ok_or_else(|| Error::Refused("Page.createIsolatedWorld".into(), "no context".into()))?;
        let injected = self
            .call("Runtime.evaluate", json!({"expression": source(), "contextId": context, "returnByValue": true}))
            .await?;
        if injected.get("exceptionDetails").is_some() {
            return Err(Error::Refused("Runtime.evaluate".into(), "the reader didn't start on this page".into()));
        }
        let document = format!("d{}", self.documents.fetch_add(1, Ordering::Relaxed) + 1);
        *crate::locking::lock(&self.world) = Some(World { loader, context, document: document.clone() });
        Ok((context, document, true))
    }

    /// Who's checking that the visitor is a person on the page now, if
    /// anyone ([`CHECK`]).
    pub(crate) async fn check(&self) -> Option<String> {
        let (context, _, _) = self.world().await.ok()?;
        let found = self.call("Runtime.evaluate", json!({"expression": CHECK, "contextId": context, "returnByValue": true})).await.ok()?;
        let found = found["result"]["value"]
            .as_str()
            .filter(|who| matches!(*who, "cloudflare" | "google" | "datadome" | "human" | "arkose" | "recaptcha" | "hcaptcha"))
            .map(str::to_owned);
        // One inside a frame of the page's, at any depth (a site's own
        // challenge frame holding Google's box), as Chrome lists them.
        match found {
            Some(found) => Some(found),
            None => super::screenshot::check_in_frames(self).await.map(str::to_owned),
        }
    }

    /// `expression`'s value in the reader's world, which the page's own
    /// scripts can't reach; None if the page didn't answer.
    pub(crate) async fn in_world(&self, expression: &str) -> Option<Value> {
        let (context, _, _) = self.world().await.ok()?;
        let found = self.call("Runtime.evaluate", json!({"expression": expression, "contextId": context, "returnByValue": true})).await.ok()?;
        found.get("exceptionDetails").is_none().then(|| found["result"]["value"].clone())
    }

    /// Forgets the reader's world: the page went elsewhere.
    pub(crate) fn forget(&self) {
        *crate::locking::lock(&self.world) = None;
    }

    /// Asks the reader `command` in `context`: its answer as JSON, at most
    /// `schema::RESULT_MAX`.
    async fn ask(&self, context: i64, command: Value) -> Result<String, (String, String)> {
        self.ask_on(None, context, command).await
    }

    /// Asks the reader in `context` of `session` (a frame's), or of the
    /// page's.
    async fn ask_on(&self, session: Option<&str>, context: i64, command: Value) -> Result<String, (String, String)> {
        let expression = format!("globalThis.__claktoryAsk({command})");
        let evaluated = self
            .call_on(
                session,
                "Runtime.evaluate",
                json!({"expression": expression, "contextId": context, "awaitPromise": true, "returnByValue": true}),
            )
            .await;
        let evaluated = match evaluated {
            Ok(evaluated) => evaluated,
            // The world went with its document between the check and the
            // call: the page changed.
            Err(Error::Refused(..)) => {
                if session.is_none() {
                    self.forget();
                }
                return Err(stale_document());
            }
            Err(error) => return Err(gone(error)),
        };
        if evaluated.get("exceptionDetails").is_some() {
            return Err(("unsupported_page".to_owned(), "the page couldn't be read".to_owned()));
        }
        match evaluated["result"]["value"].as_str() {
            Some(json) if json.len() <= schema::RESULT_MAX => Ok(json.to_owned()),
            _ => Err(("unsupported_page".to_owned(), "the page's answer was too big or not one".to_owned())),
        }
    }

    /// Reads the page: at most `limit` bytes of its text, and its elements,
    /// agreement checkboxes marked as the person's. A page with nothing
    /// to read yet (a site's script draws it after it loads) is read again
    /// as it draws, for up to `DRAWING`.
    pub(crate) async fn read(&self, limit: usize) -> Result<Answer, (String, String)> {
        self.read_with(limit, 0).await
    }

    /// A read for the agent, with what `hiding` hides hidden wherever the
    /// reader cut something short: the reader goes on as far past each cut
    /// as a value could take, so what's left out to hide a piece of one
    /// comes from there and the agent still gets `limit`.
    pub(crate) async fn read_hiding(&self, limit: usize, hiding: &factory_agent::Redactor) -> Result<Answer, (String, String)> {
        let limit = limit.clamp(1, schema::TEXT_MAX);
        let mut answer = self.read_with(limit, hiding.cut_loss()).await?;
        if let Answer::Page(page) = &mut answer {
            page.hide_cut_values(hiding, limit, frames::FRAME_TEXT);
        }
        Ok(answer)
    }

    async fn read_with(&self, limit: usize, tail: usize) -> Result<Answer, (String, String)> {
        let limit = (limit.clamp(1, schema::TEXT_MAX) + tail).min(schema::TEXT_MAX);
        let began = Instant::now();
        let (document, mut value) = loop {
            let (context, document, _) = self.world().await.map_err(gone)?;
            let json = self.ask(context, json!({"op": "read", "limit": limit, "tail": tail, "budget": schema::RESULT_MAX - 1024})).await?;
            let value: Value = serde_json::from_str(&json).map_err(|_| unreadable())?;
            if value["unsupported_page"] != NOTHING_YET || began.elapsed() >= DRAWING {
                break (document, value);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        };
        if value.get("error").is_none() {
            value["document"] = Value::String(document.clone());
        }
        let op = Op::Read { limit, tail };
        let mut answer = schema::answer(&op, &value.to_string()).map_err(|_| unreadable())?;
        if let Answer::Page(page) = &mut answer {
            let origin = self.frame().await.map(|frame| frame.origin).unwrap_or_default();
            mark_sensitive(&mut page.elements, &origin, &self.two_step());
            // Its frames, beside it: Claktory's to read, never the page's
            // to say (Fugo 40527).
            self.read_frames(page, tail).await;
        }
        Ok(answer)
    }

    /// Scrolls the page `pages` screens as a person does (R11.4): the
    /// mouse goes where the wheel may turn (never over a field, a list, a
    /// frame or a box that scrolls on its own), and turns it in bouts,
    /// each checked again, until the screens asked for or the page's end.
    pub(crate) async fn scroll(&self, hand: &mut Hand<'_>, direction: schema::Direction, pages: u8) -> Result<Answer, (String, String)> {
        let op = Op::Scroll { direction, pages: pages.clamp(1, 3) };
        let sign = if direction == schema::Direction::Up { -1.0 } else { 1.0 };
        let mut spot = self.wheel_start(hand).await?;
        let view = (number(&spot, "view_width")?, number(&spot, "view_height")?);
        let mut at = (number(&spot, "x")?, number(&spot, "y")?);
        if *hand.pointer != Some(at) {
            self.move_to(hand, at, view, 200.0).await?;
        }
        for (n, bout) in pace::bouts(hand.rng, pace::Wheel::HERE, view.1, pages.clamp(1, 3)).into_iter().enumerate() {
            if n > 0 {
                let (pause, drift) = pace::between_bouts(hand.rng);
                let end = Instant::now() + pause;
                if let Some(drift) = drift {
                    hand.wait_until(Instant::now() + drift.after).await?;
                    at = self.wander(hand, at, &drift.legs, view).await?;
                }
                hand.wait_until(end).await?;
                // Nowhere left to turn it (what the box shows now is all
                // fields): the scroll ends where it got to.
                spot = self.errand_op(json!({"op": "wheel_spot", "x": at.0, "y": at.1, "stay": true})).await?;
                if spot["nowhere"] == true {
                    break;
                }
                let now = (number(&spot, "x")?, number(&spot, "y")?);
                if now != at {
                    self.move_to(hand, now, view, 200.0).await?;
                    at = now;
                }
            }
            let (y, end) = (number(&spot, "scroll_y")?, number(&spot, "scroll_max")?);
            if (sign > 0.0 && y >= end) || (sign < 0.0 && y <= 0.0) {
                break;
            }
            let mut next = Instant::now();
            for notch in bout {
                if let Some(by) = notch.nudge {
                    hand.wait_until(next + notch.wait / 4).await?;
                    let to = pace::place(pace::Pointer::HERE, (at.0 + by.0, at.1 + by.1), view);
                    if (to.0 - at.0).hypot(to.1 - at.1) >= 1.0 {
                        self.glide(hand, at, to, DRIFT_WIDTH, view, notch.wait / 2).await?;
                        at = to;
                    }
                }
                next += notch.wait;
                hand.wait_until(next).await?;
                let wheel = json!({"type": "mouseWheel", "x": at.0, "y": at.1, "deltaX": 0, "deltaY": sign * notch.by, "pointerType": "mouse"});
                self.call("Input.dispatchMouseEvent", wheel).await.map_err(gone)?;
            }
        }
        let (pause, _) = pace::between_bouts(hand.rng);
        hand.wait_until(Instant::now() + pause).await?;
        let spot = self.errand_op(json!({"op": "wheel_spot", "x": at.0, "y": at.1, "stay": true})).await?;
        let scrolled = json!({"scroll_y": number(&spot, "scroll_y")?});
        schema::answer(&op, &scrolled.to_string()).map_err(|_| unreadable())
    }

    /// Where a scroll starts: where the mouse is, when the wheel turns the
    /// page there, as a hand already on it; else a place in the middle
    /// third of the screen that turns it, a new one each time, so no spot
    /// comes back scroll after scroll; else wherever the page turns.
    async fn wheel_start(&self, hand: &mut Hand<'_>) -> Result<Value, (String, String)> {
        let first = self.errand_op(json!({"op": "wheel_spot"})).await?;
        let view = (number(&first, "view_width")?, number(&first, "view_height")?);
        let mut tries: Vec<Point> = hand.pointer.iter().copied().collect();
        for _ in 0..3 {
            let middle = (view.0 * hand.rng.between(1.0 / 3.0, 2.0 / 3.0), view.1 * hand.rng.between(1.0 / 3.0, 2.0 / 3.0));
            tries.push(pace::place(pace::Pointer::HERE, middle, view));
        }
        for at in tries {
            let spot = self.errand_op(json!({"op": "wheel_spot", "x": at.0, "y": at.1})).await?;
            if (number(&spot, "x")?, number(&spot, "y")?) == at {
                return Ok(spot);
            }
        }
        Ok(first)
    }

    /// Brings `target` of the page out from under what covers it (a sticky
    /// ad, a bar) or onto the screen, as a person does: the wheel turns
    /// until it's near the middle of the screen, or of the box that scrolls
    /// it. At most twice; whatever covers
    /// it then is the caller's to refuse.
    pub(crate) async fn bring_clear(&self, hand: &mut Hand<'_>, target: &str) -> Result<(), (String, String)> {
        for _ in 0..2 {
            let clear = self.errand_op(json!({"op": "clear_spot", "target": target})).await?;
            let by = number(&clear, "by")?;
            if by.abs() < pace::NEAR_ENOUGH {
                return Ok(());
            }
            // In a box of its own (a dialog's form), the wheel turns over
            // that box; else wherever the page's own scroll turns.
            let spot = self.errand_op(json!({"op": "wheel_spot"})).await?;
            let view = (number(&spot, "view_width")?, number(&spot, "view_height")?);
            let at = match (number(&clear, "x"), number(&clear, "y")) {
                (Ok(x), Ok(y)) => (x, y),
                _ => (number(&spot, "x")?, number(&spot, "y")?),
            };
            self.move_to(hand, at, view, 200.0).await?;
            let mut next = Instant::now();
            for notch in pace::spin_to(hand.rng, pace::Wheel::HERE, by.abs()) {
                next += notch.wait;
                hand.wait_until(next).await?;
                let wheel = json!({"type": "mouseWheel", "x": at.0, "y": at.1, "deltaX": 0, "deltaY": by.signum() * notch.by, "pointerType": "mouse"});
                self.call("Input.dispatchMouseEvent", wheel).await.map_err(gone)?;
            }
            let (pause, _) = pace::between_bouts(hand.rng);
            hand.wait_until(Instant::now() + pause).await?;
        }
        Ok(())
    }

    /// Whether `target` is an element of one of the page's frames, as the last read named it.
    pub(crate) fn in_a_frame(&self, target: &str) -> bool {
        self.frame_origin(target).is_some()
    }

    /// The element `target` of `document`, as the agent read it, for a fill
    /// from the vault (#435 W6, `super::fill`): the reader checks it's still
    /// the element read, visible, enabled, on screen and not covered, then
    /// hands it over by node, never its value. Its Chrome object id, in the
    /// reader's world, and the frame that world lives in (id, loader and
    /// security origin as Chrome says them).
    pub(crate) async fn element(&self, document: &str, target: &str) -> Result<(String, Frame), (String, String)> {
        let (context, now, new) = self.world().await.map_err(gone)?;
        if new || document != now {
            return Err(stale_document());
        }
        let frame = self.frame().await.map_err(gone)?;
        let checked = self.ask(context, json!({"op": "element", "target": target})).await?;
        let checked: Value = serde_json::from_str(&checked).map_err(|_| unreadable())?;
        if let Some(error) = checked["error"].as_str() {
            return Err(failed(error, checked["why"].as_str().unwrap_or_default()));
        }
        let held = self
            .call(
                "Runtime.evaluate",
                json!({"expression": "(() => { const el = globalThis.__claktoryElement; globalThis.__claktoryElement = null; return el; })()", "contextId": context, "returnByValue": false}),
            )
            .await
            .map_err(gone)?;
        let Some(object) = held["result"]["objectId"].as_str().filter(|id| !id.is_empty() && id.len() <= 256) else {
            return Err(("stale_target".to_owned(), "the field went: read the page again".to_owned()));
        };
        // The world is the one made in this document: same loader.
        let world = crate::locking::lock(&self.world).as_ref().map(|world| world.loader.clone());
        if world.as_deref() != Some(frame.loader.as_str()) {
            return Err(stale_document());
        }
        Ok((object.to_owned(), frame))
    }

    /// Checks `target` of `document`, as the agent read it, for a click or
    /// a fill of `text`: still the element read, where it was, not covered
    /// and not off-limits.
    pub(super) async fn validated(&self, document: &str, target: &str, kind: &str, text: &str) -> Result<frames::Place, (String, String)> {
        self.checked(document, target, kind, text).await.map(|(place, _)| place)
    }

    /// [`Self::validated`], and the agreement the click or fill would
    /// accept, if it's one: never one that binds the person as a payment
    /// does, or one in a frame of another site.
    async fn checked(
        &self,
        document: &str,
        target: &str,
        kind: &str,
        text: &str,
    ) -> Result<(frames::Place, Option<Agreeing>), (String, String)> {
        let place = self.place_of(document, target).await?;
        let described = self.ask_on(place.session.as_deref(), place.context, json!({"op": "describe", "kind": kind, "target": target, "text": text})).await?;
        let described: Value = serde_json::from_str(&described).map_err(|_| unreadable())?;
        if let Some(error) = described["error"].as_str() {
            if error == "sensitive_action" && kind == "fill" && self.takes_own_code(document, target, text).await {
                return Ok((place, None));
            }
            let why = described["why"].as_str().unwrap_or_default();
            return Err(failed(error, why));
        }
        let action = &described["action"];
        let words = format!("{} {}", action["name"].as_str().unwrap_or(""), action["shows"].as_str().unwrap_or(""));
        let role = action["role"].as_str().unwrap_or("");
        // On an identity provider's sign-in, only Next and the like (#435
        // W6): a target in a child frame passes its own frame's origin, and
        // false.
        let top = self.frame().await.map_err(gone)?;
        let (origin, main_frame) = match self.frame_origin(target) {
            Some(origin) => (origin, false),
            None => (top.origin.clone(), true),
        };
        // What a click ticks or presses, read whole: the read's name stops
        // short and takes one source of words, and what binds may be at
        // the end or in another.
        let mut agreeing = None;
        if kind == "click" {
            let control = self.control(&place, target).await;
            let whole = format!("{} {words}", control.as_ref().map_or("", |control| control.words.as_str()));
            let boxed = tickable(role) || control.as_ref().is_some_and(|control| control.box_);
            let button = agreeing_button(role, &words);
            if boxed && binds(&whole) {
                return Err(("sensitive_action".to_owned(), AGREEMENT.to_owned()));
            }
            let presses = acts(role) || control.as_ref().is_some_and(|control| control.inert);
            if (button && binds(&whole)) || (presses && signs_or_debits(&whole)) {
                return Err(("sensitive_action".to_owned(), AGREEMENT_TO_PAY.to_owned()));
            }
            if (boxed && agreement(&whole)) || button {
                if !main_frame && !frames::same_site(&top.url, &origin) {
                    return Err(("sensitive_action".to_owned(), ANOTHER_SITES_AGREEMENT.to_owned()));
                }
                let shown = control.as_ref().map(|control| control.words.as_str()).filter(|said| !said.trim().is_empty()).unwrap_or(&words);
                agreeing = boxed.then(|| Agreeing {
                    words: super::handoff::plain_line(shown, super::log::AGREEMENT_MAX),
                    frame: (!main_frame).then(|| origin.clone()),
                    ticked: control.as_ref().is_some_and(|control| control.ticked),
                    own: control.as_ref().is_none_or(|control| control.own),
                });
            }
        }
        // Two-step sign-in (#435 W8b): only where the person approved it,
        // and never an authenticator, security key or passkey.
        if let Some(why) = super::code::two_step_refusal(&words, &origin, &self.two_step()) {
            return Err(("sensitive_action".to_owned(), why.to_owned()));
        }
        if let Some(refused) = super::fill::on_identity_provider(&origin, main_frame, kind, action) {
            return Err(refused);
        }
        Ok((place, agreeing))
    }

    /// What clicking `target` ticks or presses ([`CONTROL_STATE`]), from
    /// the reader's world where it was read; None when that can't be told.
    async fn control(&self, place: &frames::Place, target: &str) -> Option<Control> {
        let value = self.on_target(place, target, CONTROL_STATE).await?;
        Some(Control {
            words: value["words"].as_str()?.to_owned(),
            ticked: value["ticked"].as_bool()?,
            box_: value["box"].as_bool()?,
            own: value["own"].as_bool()?,
            inert: value["inert"].as_bool()?,
        })
    }

    /// What `function` answers called on `target`, in the reader's world
    /// where it was read; None when it can't be called.
    async fn on_target(&self, place: &frames::Place, target: &str, function: &str) -> Option<Value> {
        self.op_at(place, json!({"op": "element", "target": target})).await.ok()?;
        let expression = format!(
            "(() => {{ const el = globalThis.__claktoryElement; globalThis.__claktoryElement = null; return el ? ({function}).call(el) : null; }})()"
        );
        let answer = self
            .call_on(
                place.session.as_deref(),
                "Runtime.evaluate",
                json!({"expression": expression, "contextId": place.context, "returnByValue": true}),
            )
            .await
            .ok()?;
        Some(answer["result"]["value"].clone())
    }

    /// Why a click on `target` is refused before anything else: it leaves,
    /// by its link or its form, for an address the fence never lets the
    /// page go to. None when it doesn't, or the reader can't say.
    pub(crate) async fn fenced_click(&self, document: &str, target: &str) -> Option<(String, String)> {
        let place = self.place_of(document, target).await.ok()?;
        let described = self
            .ask_on(place.session.as_deref(), place.context, json!({"op": "describe", "kind": "click", "target": target, "text": ""}))
            .await
            .ok()?;
        let described: Value = serde_json::from_str(&described).ok()?;
        // Another origin's destination is a whole address; this page's, a path.
        let destination = url::Url::parse(described["action"]["destination"].as_str()?).ok()?;
        let why = super::fence::check(destination.as_str()).err()?;
        let site = destination.origin().ascii_serialization();
        let site = if site == "null" { format!("{}:", destination.scheme()) } else { site };
        Some(("sensitive_action".to_owned(), format!("it goes to {site}: {why}")))
    }

    /// Clicks or fills an element the agent read, as a person does
    /// (R11.4): the mouse travels to it, rests, and presses where the
    /// element is checked to be right then; a fill types each character
    /// with the browser's own keys, the field checked to hold the focus
    /// before every one, and what it holds read back.
    pub(crate) async fn act(&self, hand: &mut Hand<'_>, op: &Op) -> Result<Answer, (String, String)> {
        match op {
            Op::Click { document, target, .. } => {
                if !self.in_a_frame(target) {
                    let _ = self.bring_clear(hand, target).await;
                }
                let (place, agreeing) = self.checked(document, target, "click", "").await?;
                let link = self.op_at(&place, json!({"op": "tab_link", "target": target})).await?;
                match link["href"].as_str() {
                    // Claktory's browser keeps to the tab it drives, where
                    // the fence is: a link to a new tab opens there.
                    Some(address) => {
                        super::fence::go(self, address).await?;
                    }
                    None => {
                        self.click(hand, &place, target).await?;
                        // Ticked, not unticked: in the log with its words.
                        if let Some(agreeing) = agreeing.filter(|agreeing| !agreeing.ticked) {
                            let mut ticked = self.control(&place, target).await.is_none_or(|control| control.ticked);
                            // A box drawn through its label, itself
                            // hidden, is ticked as its label would.
                            if !ticked && agreeing.own {
                                ticked = self.on_target(&place, target, super::code::TICK).await == Some(Value::Bool(true));
                            }
                            if ticked {
                                crate::locking::lock(&self.agreed).push((agreeing.frame, agreeing.words));
                            }
                        }
                    }
                }
                schema::answer(op, r#"{"done":true}"#).map_err(|_| unreadable())
            }
            Op::Fill { document, target, text, .. } => self.fill(hand, op, document, target, text).await,
            _ => Err(("unsupported_target".to_owned(), "only a click or a fill acts on an element".to_owned())),
        }
    }

    /// Clicks `target`, validated: the mouse travels to it and presses,
    /// and the page is given a moment to answer.
    async fn click(&self, hand: &mut Hand<'_>, place: &frames::Place, target: &str) -> Result<(), (String, String)> {
        let aimed = self.op_at(place, json!({"op": "aim", "target": target})).await?;
        let spot = self.spot(place, &aimed).await?;
        let at = self.point_in(hand, &spot, target).await?;
        self.press(hand, &spot, target, at).await?;
        // Pressed and let go: the click is done, whatever comes next.
        tokio::time::sleep(pace::settle(hand.rng)).await;
        Ok(())
    }

    /// Clears what covers the page (#435, Fugo 40527): the overlay that
    /// covers most of it, never one that asks for a password, a card or a
    /// code. A cookie notice gets its most private choice (refusing what's
    /// optional, or only what's needed), else its close, else its
    /// settings and the most private choice there, and its Accept only when
    /// it offers nothing else, said in the answer (Bruno 40530); a pop-up
    /// its close. Only a button pressed as a person does, never a link or
    /// one that sends a form; Escape when there's none. One that comes back
    /// in the same page isn't dismissed again.
    pub(crate) async fn dismiss(&self, hand: &mut Hand<'_>, document: &str) -> Result<Answer, (String, String)> {
        let (context, now, new) = self.world().await.map_err(gone)?;
        if new || document != now {
            return Err(stale_document());
        }
        if untouched(&self.frame().await.map_err(gone)?.url) {
            return Err(("sensitive_action".to_owned(), UNTOUCHED_WHY.to_owned()));
        }
        // The page's own overlay, or else (or when it's only a frame's
        // holder, with no button of its own) another site's frame that
        // covers it.
        let covering = Covering::read(&self.errand_op_in(context, json!({"op": "covers"})).await?)?;
        let mut first = covering.into_iter().next().map(|over| (over, None));
        if first.as_ref().is_none_or(|(over, _)| over.buttons.is_empty())
            && let Some((over, place)) = self.covering_frame().await?
        {
            first = Some((over, Some(place)));
        }
        let Some((over, frame)) = first else {
            return Err(("unsupported_target".to_owned(), "nothing covers the page now: read it again".to_owned()));
        };
        if over.personal {
            return Err((
                "sensitive_action".to_owned(),
                format!("the {} asks for a password, a card or a code: the person's, with browser_handoff", over.kind),
            ));
        }
        let signature = format!("{}\u{1f}{}", frame.is_some(), over.signature());
        if crate::locking::lock(&self.dismissed).iter().any(|(on, what)| *on == now && *what == signature) {
            return Err((
                "unsupported_target".to_owned(),
                format!(
                    "this {} came back after it was dismissed: Claktory doesn't dismiss it again. Work around it, or hand it to the person with browser_handoff",
                    over.kind
                ),
            ));
        }
        let mut answer = schema::Dismissed { done: true, kind: over.kind.to_owned(), pressed: Vec::new(), turned_off: 0, escape: false, accepted_cookies: false, gone: false };
        let pressing = self.pressing(hand, &now, over, frame.as_ref(), &mut answer).await;
        // Once anything was pressed, it counts as dismissed, done or not.
        if !answer.pressed.is_empty() || answer.escape {
            let mut dismissed = crate::locking::lock(&self.dismissed);
            if dismissed.len() >= DISMISSED_KEPT {
                dismissed.remove(0);
            }
            dismissed.push((now.clone(), signature));
        }
        pressing?;
        let (_, current, new) = self.world().await.map_err(gone)?;
        answer.gone = new
            || current != now
            || match &frame {
                None => !self.covering_at(None).await?.iter().any(|left| left.kind == answer.kind),
                Some(_) => self.covering_frame().await.is_ok_and(|left| left.is_none()),
            };
        Ok(Answer::Dismissed(answer))
    }

    /// Presses what dismisses `over` in `document` (in `frame`, when it's
    /// a frame's), saying in `answer` what it pressed: a cookie notice's
    /// settings first, when that's where its private choice is.
    async fn pressing(
        &self,
        hand: &mut Hand<'_>,
        document: &str,
        mut over: Covering,
        frame: Option<&frames::Place>,
        answer: &mut schema::Dismissed,
    ) -> Result<(), (String, String)> {
        let mut opened_settings = false;
        loop {
            match over.pick(opened_settings) {
                Pick::Press(button, accepts) => {
                    let place = self.validated(document, &button.reference, "click", "").await?;
                    answer.pressed.push(button.name.clone());
                    answer.accepted_cookies = accepts;
                    return self.click(hand, &place, &button.reference).await;
                }
                Pick::Settings(button) => {
                    let place = self.validated(document, &button.reference, "click", "").await?;
                    answer.pressed.push(button.name.clone());
                    self.click(hand, &place, &button.reference).await?;
                    opened_settings = true;
                    let (_, now, new) = self.world().await.map_err(gone)?;
                    if new || now != document {
                        return Err(stale_document());
                    }
                    // Its settings, shown in place of the notice or over it.
                    let covering = self.covering_at(frame).await?;
                    match covering.into_iter().find(|over| over.kind == "cookie notice" && !over.personal) {
                        Some(settings) => over = settings,
                        None => return Ok(()),
                    }
                }
                Pick::Save(button) => {
                    // Saved only with every purpose off: a panel may come
                    // with some ticked, and saving those agrees to them
                    // (Fugo 41149). Each one on is turned off, once, as a
                    // person would, then all are read again. Vendor and
                    // legitimate-interest lists on another tab of the
                    // panel aren't reached: a residual Fugo accepted.
                    if over.switches.iter().any(|switch| switch.on) {
                        let mut off = Vec::new();
                        for switch in over.switches.iter().filter(|switch| switch.on).take(20) {
                            let Some(reference) = &switch.reference else { return self.escape(hand, answer).await };
                            let place = self.validated(document, reference, "click", "").await?;
                            self.click(hand, &place, reference).await?;
                            off.push(reference.clone());
                        }
                        answer.turned_off = off.len() as u32;
                        let covering = self.covering_at(frame).await?;
                        let again = covering.into_iter().find(|over| over.kind == "cookie notice" && !over.personal);
                        let save = again.as_ref().and_then(|again| match again.pick(true) {
                            Pick::Save(save) if again.switches.iter().all(|switch| !switch.on) => Some(save.reference.clone()),
                            _ => None,
                        });
                        let Some(save) = save else { return self.escape(hand, answer).await };
                        let name = again.as_ref().and_then(|again| again.buttons.iter().find(|button| button.reference == save)).map(|button| button.name.clone());
                        let place = self.validated(document, &save, "click", "").await?;
                        answer.pressed.push(name.unwrap_or_default());
                        return self.click(hand, &place, &save).await;
                    }
                    let place = self.validated(document, &button.reference, "click", "").await?;
                    answer.pressed.push(button.name.clone());
                    return self.click(hand, &place, &button.reference).await;
                }
                Pick::Escape => return self.escape(hand, answer).await,
            }
        }
    }

    /// Escape, as a person presses it, when nothing else may clear it.
    async fn escape(&self, hand: &mut Hand<'_>, answer: &mut schema::Dismissed) -> Result<(), (String, String)> {
        let pause = pace::hover(hand.rng);
        hand.wait_until(Instant::now() + pause).await?;
        answer.escape = true;
        self.press_key("Escape", "Escape", 27, pace::key_hold(hand.rng, hand.person)).await.map_err(gone)?;
        tokio::time::sleep(pace::settle(hand.rng)).await;
        Ok(())
    }

    async fn fill(&self, hand: &mut Hand<'_>, op: &Op, document: &str, target: &str, text: &str) -> Result<Answer, (String, String)> {
        // Typed text is only characters: Tab moves the keyboard to another
        // field, Enter can send a form or a message (R11.3 #3).
        if text.contains('\t') {
            return Err(("unsupported_target".to_owned(), "a tab moves the keyboard to another field: fill this one without tabs".to_owned()));
        }
        // A line break is Shift+Enter, which writes a new line in a text
        // area or an editor (a post, a message) without sending it; in a
        // one-line field Enter would send the form, so none there.
        let text = &text.replace("\r\n", "\n").replace('\r', "\n");
        let lines = text.contains('\n');
        if !self.in_a_frame(target) {
            let _ = self.bring_clear(hand, target).await;
        }
        let place = self.validated(document, target, "fill", text).await?;
        let planned = pace::typing_time(hand.person, text);
        if planned > FILL_LONGEST {
            return Err((
                "limit_exceeded".to_owned(),
                format!(
                    "typing it at a person's pace takes about {} minutes, more than the {} a fill may: fill a shorter text",
                    planned.as_secs().div_ceil(60),
                    FILL_LONGEST.as_secs() / 60
                ),
            ));
        }
        let aimed = self.op_at(&place, json!({"op": "aim", "target": target})).await?;
        if aimed["field"] == "select" {
            return self.choose(hand, op, &place, &aimed, target, text).await;
        }
        if lines && !matches!(aimed["field"].as_str(), Some("textarea" | "editable")) {
            return Err((
                "unsupported_target".to_owned(),
                "Enter sends a one-line field: fill it without line breaks, and send it with the page's own button".to_owned(),
            ));
        }
        let spot = self.spot(&place, &aimed).await?;
        // In a frame, the frame must hold the keyboard as well.
        if aimed["focused"] != true || place.frame.is_some() {
            // Clicked into, as a person would, to take the keyboard.
            let at = self.point_in(hand, &spot, target).await?;
            self.press(hand, &spot, target, at).await?;
            let pause = pace::to_keys(hand.rng);
            hand.wait_until(Instant::now() + pause).await?;
            if self.focus_held(&place, target).await.is_err() {
                return Err(("unsupported_target".to_owned(), "the field didn't take the keyboard when clicked: the person fills it".to_owned()));
            }
        }
        let of = text.graphemes(true).count();
        let mut typist = pace::Typist::new(hand.person, hand.rng);
        let mut next = Instant::now();
        if aimed["holds_text"] == true {
            // Its text selected whole, to be typed over (or deleted).
            self.focus_held(&place, target).await?;
            let held = pace::key_hold(hand.rng, hand.person);
            let lead = Duration::from_millis(u64::from(hand.rng.whole(25, 70)));
            self.select_all(held, lead).await.map_err(|error| failed_after(gone(error), 0, of))?;
            next = Instant::now() + typist.gap(hand.rng, "", None, held);
            if of == 0 {
                hand.wait_until(next).await?;
                self.focus_held(&place, target).await?;
                self.press_key("Backspace", "Backspace", 8, pace::key_hold(hand.rng, hand.person)).await.map_err(|error| failed_after(gone(error), 0, of))?;
            }
        }
        let prose = aimed["prose"] == true && pace::reads_as_prose(text);
        let strokes = pace::keystrokes(hand.rng, hand.person, &mut typist, text, prose);
        let mut down: Vec<KeyDown> = Vec::new();
        let mut done = 0;
        let mut last: Option<Instant> = None;
        for stroke in strokes {
            if let Some(last) = last {
                next = last + stroke.gap;
            }
            let (key, character) = match &stroke.press {
                pace::Press::Char(c) if c == "\n" => (Some(keys::line_break()), c.as_str()),
                pace::Press::Char(c) => (keys::stroke(c), c.as_str()),
                pace::Press::Backspace => (Some(keys::backspace()), ""),
            };
            let rolls = key.as_ref().is_some_and(|key| key.rolls);
            let unknown = |error: Error| failed_after(("outcome_unknown".to_owned(), format!("a key may not have gone through ({error})")), done, of);
            self.let_go(&mut down, Some((next, rolls))).await.map_err(unknown)?;
            let ready = match hand.wait_until(next).await {
                Ok(()) => self.focus_held(&place, target).await,
                Err(failure) => Err(failure),
            };
            if let Err(failure) = ready {
                let _ = self.let_go(&mut down, None).await;
                return Err(failed_after(failure, done, of));
            }
            last = Some(Instant::now());
            let lead = Duration::from_millis(u64::from(hand.rng.whole(25, 70)));
            let pressed = match key {
                Some(key) => self.key_down(key, lead, stroke.held).await.map(|key| down.push(key)),
                None => self.call("Input.insertText", json!({"text": character})).await.map(drop),
            };
            if let Err(error) = pressed {
                let _ = self.let_go(&mut down, None).await;
                return Err(unknown(error));
            }
            done = if stroke.press == pace::Press::Backspace { done.saturating_sub(1) } else { (done + 1).min(of) };
        }
        self.let_go(&mut down, None)
            .await
            .map_err(|error| failed_after(("outcome_unknown".to_owned(), format!("a key may not have gone through ({error})")), done, of))?;
        // The page reacts (a framework re-rendering, an editor's own
        // rules), then what the field holds is read back.
        tokio::time::sleep(Duration::from_millis(u64::from(hand.rng.whole(150, 400)))).await;
        let typed = self.op_at(&place, json!({"op": "typed", "target": target, "text": text})).await?;
        schema::answer(op, &typed.to_string()).map_err(|_| unreadable())
    }

    /// A list (a `<select>`) set to the option `text` names, as a person
    /// picks one: clicked open, the start of the option's name typed (the
    /// list jumps to it), Enter to close it, then read back.
    async fn choose(&self, hand: &mut Hand<'_>, op: &Op, place: &frames::Place, aimed: &Value, target: &str, text: &str) -> Result<Answer, (String, String)> {
        let choice = self.op_at(place, json!({"op": "choice", "target": target, "text": text})).await?;
        let keys = choice["keys"].as_str().unwrap_or_default().to_owned();
        let spot = self.spot(place, aimed).await?;
        let at = self.point_in(hand, &spot, target).await?;
        self.press(hand, &spot, target, at).await?;
        let pause = pace::to_keys(hand.rng);
        hand.wait_until(Instant::now() + pause).await?;
        if self.focus_held(place, target).await.is_err() {
            return Err(("unsupported_target".to_owned(), "the list didn't take the keyboard when clicked: the person picks it".to_owned()));
        }
        let mut typist = pace::Typist::new(hand.person, hand.rng);
        let mut next = Instant::now();
        for grapheme in keys.graphemes(true) {
            hand.wait_until(next).await?;
            self.focus_held(place, target).await?;
            let held = pace::key_hold(hand.rng, hand.person);
            let down = Instant::now();
            let lead = Duration::from_millis(u64::from(hand.rng.whole(25, 70)));
            if let Err(error) = self.type_one(grapheme, held, lead).await {
                return Err(("outcome_unknown".to_owned(), format!("a key may not have gone through ({error})")));
            }
            next = down + typist.gap(hand.rng, grapheme, None, held).min(TYPE_AHEAD_GAP);
        }
        hand.wait_until(next).await?;
        self.focus_held(place, target).await?;
        if let Err(error) = self.press_key("Enter", "Enter", 13, pace::key_hold(hand.rng, hand.person)).await {
            return Err(("outcome_unknown".to_owned(), format!("the list may not have closed ({error})")));
        }
        tokio::time::sleep(Duration::from_millis(u64::from(hand.rng.whole(150, 400)))).await;
        let typed = self.op_at(place, json!({"op": "typed", "target": target, "text": text})).await?;
        schema::answer(op, &typed.to_string()).map_err(|_| unreadable())
    }

    /// The errand-only ops (content.js's errandOp): their answer, or the
    /// reader's refusal as the extension's.
    async fn errand_op(&self, command: Value) -> Result<Value, (String, String)> {
        let (context, _, _) = self.world().await.map_err(gone)?;
        self.errand_op_in(context, command).await
    }

    async fn errand_op_in(&self, context: i64, command: Value) -> Result<Value, (String, String)> {
        let json = self.ask(context, command).await?;
        let value: Value = serde_json::from_str(&json).map_err(|_| unreadable())?;
        if let Some(error) = value.get("error").and_then(Value::as_str) {
            return Err(failed(error, value["why"].as_str().unwrap_or_default()));
        }
        Ok(value)
    }

    /// The field read still has the keyboard: checked before every key.
    async fn focus_held(&self, place: &frames::Place, target: &str) -> Result<(), (String, String)> {
        if self.op_at(place, json!({"op": "focused", "target": target, "frame": place.frame.is_some()})).await?["focused"] == true {
            Ok(())
        } else {
            Err(("interrupted".to_owned(), "the field lost the keyboard".to_owned()))
        }
    }

    /// Where in `target` to press: near its middle, checked to be on it;
    /// its very middle when that isn't.
    pub(super) async fn point_in(&self, hand: &mut Hand<'_>, spot: &frames::Spot<'_>, target: &str) -> Result<Point, (String, String)> {
        let (rect, view) = (spot.rect, spot.view);
        let aimed = pace::aim(hand.rng, pace::Pointer::HERE, rect, view);
        if self.hits(spot, target, aimed).await.is_ok() {
            return Ok(aimed);
        }
        let middle = pace::place(pace::Pointer::HERE, (rect.0 + rect.2 / 2.0, rect.1 + rect.3 / 2.0), view);
        self.hits(spot, target, middle).await?;
        Ok(middle)
    }

    /// The mouse travels to `at` and presses there as it arrives: right
    /// after `target` is checked to be the element there, nothing awaited
    /// between (R11.3 #1). Held, then let go.
    pub(super) async fn press(&self, hand: &mut Hand<'_>, spot: &frames::Spot<'_>, target: &str, at: Point) -> Result<(), (String, String)> {
        self.move_to(hand, at, spot.view, spot.rect.2.min(spot.rect.3)).await?;
        let pause = pace::poise(hand.rng);
        hand.wait_until(Instant::now() + pause).await?;
        self.hits(spot, target, at).await?;
        let hold = pace::hold(hand.rng);
        if let Err(error) = self.mouse("mousePressed", at).await {
            return Err(("outcome_unknown".to_owned(), format!("the click didn't finish ({error})")));
        }
        let at = self.held_down(hand, at, (!spot.selects).then_some(spot.rect), spot.view, hold).await;
        if let Err(error) = self.mouse("mouseReleased", at).await {
            return Err(("outcome_unknown".to_owned(), format!("the click may have happened: read the page ({error})")));
        }
        Ok(())
    }

    /// The mouse goes from where it is to `to`, a target `width` wide, over
    /// a person's time and in a hand's sub-movements inside the `view`; it
    /// first shows up somewhere inside.
    pub(super) async fn move_to(&self, hand: &mut Hand<'_>, to: Point, view: Point, width: f64) -> Result<(), (String, String)> {
        let from = match *hand.pointer {
            Some(at) => pace::place(pace::Pointer::HERE, at, view),
            None => {
                let start = pace::place(pace::Pointer::HERE, (view.0 * hand.rng.between(0.2, 0.8), view.1 * hand.rng.between(0.2, 0.8)), view);
                (hand.still)()?;
                self.mouse("mouseMoved", start).await.map_err(gone)?;
                *hand.pointer = Some(start);
                start
            }
        };
        let took = pace::travel(hand.rng, (to.0 - from.0).hypot(to.1 - from.1), width);
        self.glide(hand, from, to, width, view, took).await
    }

    /// The mouse goes from `from` to `to`, a target `width` wide, taking
    /// `took`, inside the `view`.
    /// Each move goes out on time, without waiting for Chrome's answer to
    /// the one before, which comes a frame later: waiting would make the
    /// mouse report once a frame and take twice its time. The answers are
    /// all in before it returns, stopped too, so no move reaches the page
    /// after.
    async fn glide(&self, hand: &mut Hand<'_>, from: Point, to: Point, width: f64, view: Point, took: Duration) -> Result<(), (String, String)> {
        let mut next = Instant::now();
        let mut unanswered: VecDeque<Sent<'_>> = VecDeque::new();
        for (point, gap) in pace::path(hand.rng, pace::Pointer::HERE, from, to, width, view, took) {
            next += gap;
            if let Err(stopped) = hand.wait_until(next).await {
                for moved in unanswered {
                    let _ = moved.answered().await;
                }
                return Err(stopped);
            }
            if unanswered.len() >= MOVES_UNANSWERED
                && let Some(oldest) = unanswered.pop_front()
            {
                oldest.answered().await.map_err(gone)?;
            }
            let moved = self.cdp.send_within("Input.dispatchMouseEvent", mouse_event("mouseMoved", point), Some(&self.session), WAIT);
            unanswered.push_back(moved.await.map_err(gone)?);
            *hand.pointer = Some(point);
        }
        for moved in unanswered {
            moved.answered().await.map_err(gone)?;
        }
        Ok(())
    }

    /// The rest of a reading pause, until `until`. In some of the longer
    /// ones the mouse drifts a little once, slowly, as a reader's hand
    /// does: only where it already is on this page, on a page still on its
    /// site, and under an input lease (`lease`, for as long as it may
    /// take); without one it stays still.
    pub(crate) async fn reading_pause<L>(
        &self,
        hand: &mut Hand<'_>,
        until: Instant,
        lease: impl FnOnce(Duration) -> Result<L, (String, String)>,
    ) -> Result<(), (String, String)> {
        let left = until.saturating_duration_since(Instant::now());
        let Some((from, drift)) = hand.pointer.and_then(|from| Some((from, pace::drift(hand.rng, left)?))) else {
            return hand.wait_until(until).await;
        };
        hand.wait_until(Instant::now() + drift.after).await?;
        if !self.flagged().await
            && matches!(self.elsewhere().await, Ok(None))
            && let Ok(_held) = lease(drift.lasts() + DRIFT_SPARE)
            && let Ok(view) = self.view().await
        {
            self.wander(hand, from, &drift.legs, view).await?;
        }
        hand.wait_until(until).await
    }

    /// The mouse moved from `from` along `legs` with no target, each turned
    /// back where it would leave the `view`: where it ends.
    async fn wander(&self, hand: &mut Hand<'_>, from: Point, legs: &[pace::Leg], view: Point) -> Result<Point, (String, String)> {
        let mut at = pace::place(pace::Pointer::HERE, from, view);
        for leg in legs {
            hand.wait_until(Instant::now() + leg.rest).await?;
            let by = pace::fit(at, leg.by, view);
            let to = pace::place(pace::Pointer::HERE, (at.0 + by.0, at.1 + by.1), view);
            self.glide(hand, at, to, DRIFT_WIDTH, view, leg.took).await?;
            at = to;
        }
        Ok(at)
    }

    /// One mouse event at `at`: the left button goes down with a press,
    /// pressed as hard as a mouse button reads (half its range, as Pointer
    /// Events has a mouse's buttons), and up with a release.
    pub(super) async fn mouse(&self, kind: &str, at: Point) -> Result<Value, Error> {
        self.call("Input.dispatchMouseEvent", mouse_event(kind, at)).await
    }

    /// The button held down at `at` for `hold`, the hand mostly moving a
    /// little meanwhile (`pace::wiggle`), inside `within` (the target's
    /// box; none where a move would select its words, which keeps a label
    /// from ticking its box) and the `view`: where the button is let go.
    /// Each move goes out on time, as a glide's do; where Chrome didn't
    /// take one, the button is let go where it last did.
    pub(super) async fn held_down(&self, hand: &mut Hand<'_>, at: Point, within: Option<Rect>, view: Point, hold: Duration) -> Point {
        let pressed = Instant::now();
        let mut next = pressed;
        let mut unanswered = Vec::new();
        let moves = within.map(|within| pace::wiggle(hand.rng, pace::Pointer::HERE, hold, at, within, view)).unwrap_or_default();
        for (wait, point) in moves {
            next += wait;
            tokio::time::sleep_until(next.into()).await;
            let moved = json!({"type": "mouseMoved", "x": point.0, "y": point.1, "button": "left", "buttons": 1, "pointerType": "mouse"});
            match self.cdp.send_within("Input.dispatchMouseEvent", moved, Some(&self.session), WAIT).await {
                Ok(sent) => unanswered.push((point, sent)),
                Err(_) => break,
            }
        }
        let mut at = at;
        for (point, sent) in unanswered {
            if sent.answered().await.is_err() {
                break;
            }
            at = point;
        }
        *hand.pointer = Some(at);
        tokio::time::sleep_until((pressed + hold).into()).await;
        at
    }

    /// Presses `stroke`, Shift `lead` before its key, and keeps it down
    /// until `held` after its key went down, for [`Page::let_go`].
    pub(super) async fn key_down(&self, stroke: keys::Stroke, lead: Duration, held: Duration) -> Result<KeyDown, Error> {
        for (index, event) in stroke.downs.into_iter().enumerate() {
            if index > 0 {
                tokio::time::sleep(lead).await;
            }
            self.call("Input.dispatchKeyEvent", event).await?;
        }
        Ok(KeyDown { until: Instant::now() + held, ups: stroke.ups, rolls: stroke.rolls })
    }

    /// Lets go of the keys held down, each when its time comes: before the
    /// next key goes down (`next`: when, and whether it may roll over the
    /// keys still held), all of them unless they roll over, and then only
    /// those due before it; with no next key, all of them.
    pub(super) async fn let_go(&self, down: &mut Vec<KeyDown>, next: Option<(Instant, bool)>) -> Result<(), Error> {
        down.sort_by_key(|key| key.until);
        let rolled = next.filter(|(_, rolls)| *rolls && down.iter().all(|key| key.rolls)).map(|(at, _)| at);
        while let Some(key) = down.first() {
            if rolled.is_some_and(|at| key.until > at) {
                break;
            }
            let key = down.remove(0);
            tokio::time::sleep_until(key.until.into()).await;
            for event in key.ups {
                self.call("Input.dispatchKeyEvent", event).await?;
            }
        }
        Ok(())
    }

    /// Types `grapheme`: its key, held `held` (Shift first, `lead` before,
    /// for a capital or a symbol), or as text when no key types it.
    pub(super) async fn type_one(&self, grapheme: &str, held: Duration, lead: Duration) -> Result<(), Error> {
        let Some(stroke) = keys::stroke(grapheme) else {
            return self.call("Input.insertText", json!({"text": grapheme})).await.map(drop);
        };
        let mut down = vec![self.key_down(stroke, lead, held).await?];
        self.let_go(&mut down, None).await
    }

    /// A key that types nothing (Backspace), held `held`.
    pub(super) async fn press_key(&self, key: &str, code: &str, vk: u32, held: Duration) -> Result<(), Error> {
        let event = |kind: &str| json!({"type": kind, "key": key, "code": code, "windowsVirtualKeyCode": vk});
        self.call("Input.dispatchKeyEvent", event("rawKeyDown")).await?;
        tokio::time::sleep(held).await;
        self.call("Input.dispatchKeyEvent", event("keyUp")).await.map(drop)
    }

    /// Select-all in the field that has the keyboard (`keys::select_all`),
    /// its key `lead` after the modifier and held `held`: its whole text
    /// selected.
    pub(super) async fn select_all(&self, held: Duration, lead: Duration) -> Result<(), Error> {
        let mut down = vec![self.key_down(keys::select_all(), lead, held).await?];
        self.let_go(&mut down, None).await
    }
}

/// What the reader says of a page with no text and no elements, not even
/// a canvas: one that may not have drawn yet.
const NOTHING_YET: &str = "nothing readable on this page";
/// How long a read waits for a page with nothing to read to draw.
const DRAWING: Duration = Duration::from_secs(6);

/// A key the agent's typing holds down: let go at `until`.
pub(super) struct KeyDown {
    until: Instant,
    ups: Vec<Value>,
    rolls: bool,
}

/// The longest a fill may take, typed at the errand's pace: past it, it's
/// refused rather than typed faster (R11.3 #7).
/// A drift's input lease lasts this much past its planned time.
const DRIFT_SPARE: Duration = Duration::from_secs(2);

/// A drift aims at no target: it ends where its one sub-movement does.
const DRIFT_WIDTH: f64 = 400.0;

const FILL_LONGEST: Duration = Duration::from_secs(15 * 60);

/// An element's box: left, top, width, height, CSS pixels.
type Rect = (f64, f64, f64, f64);

/// Sign-in, payment and check-you're-a-person services: what they show is
/// never read past its place, pressed or dismissed by an errand, whatever
/// covers what (Fugo 40527). Each with its subdomains.
const UNTOUCHED: &[&str] = &[
    "accounts.google.com",
    "appleid.apple.com",
    "login.microsoftonline.com",
    "login.live.com",
    "stripe.com",
    "stripe.network",
    "paypal.com",
    "paypalobjects.com",
    "adyen.com",
    "adyenpayments.com",
    "checkout.com",
    "braintreegateway.com",
    "braintree-api.com",
    "klarna.com",
    "klarnaservices.com",
    "challenges.cloudflare.com",
    "hcaptcha.com",
    "recaptcha.net",
    "captcha-delivery.com",
    "arkoselabs.com",
    "funcaptcha.com",
];

pub(crate) const UNTOUCHED_WHY: &str = "it's a sign-in, a payment or a check that you're a person: the person's, with browser_handoff";

/// Whether `url` is on one of [`UNTOUCHED`]'s services, or Google's
/// reCAPTCHA.
pub(crate) fn untouched(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else { return false };
    let Some(host) = url.host_str().map(|host| host.trim_end_matches('.').to_ascii_lowercase()) else { return false };
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    UNTOUCHED.iter().any(|domain| under(domain)) || ((under("google.com") || under("gstatic.com")) && url.path().starts_with("/recaptcha"))
}

/// How many dismissals a page keeps in mind.
const DISMISSED_KEPT: usize = 64;

/// Something covering the page, as the reader's `covers` said.
struct Covering {
    kind: &'static str,
    personal: bool,
    buttons: Vec<Button>,
    switches: Vec<Switch>,
}

/// A purpose a consent panel may switch on: whether it's on, and the ref
/// that presses it, when something of it shows.
struct Switch {
    reference: Option<String>,
    on: bool,
}

/// A button on it: what it's called, which choice that is, and whether
/// dismiss may press it (a button, not a link, a form's sending or a
/// control that's the person's).
struct Button {
    reference: String,
    name: String,
    choice: Option<&'static str>,
    usable: bool,
}

/// What dismiss does next.
enum Pick<'a> {
    /// Press it; true when it accepts the notice's cookies.
    Press(&'a Button, bool),
    /// Open a cookie notice's settings, for a more private choice there.
    Settings(&'a Button),
    /// Save the settings, once every purpose there is off.
    Save(&'a Button),
    Escape,
}

/// The choices a button's name may be.
const CHOICES: [&str; 5] = ["private", "close", "save", "settings", "accept"];

impl Covering {
    /// The reader's answer, read strictly: at most five, each with at most
    /// 40 buttons.
    fn read(covers: &Value) -> Result<Vec<Covering>, (String, String)> {
        let mut found = Vec::new();
        for over in covers["overlays"].as_array().ok_or_else(unreadable)?.iter().take(5) {
            let kind = schema::OVERLAYS.into_iter().find(|kind| over["kind"] == *kind).ok_or_else(unreadable)?;
            found.push(Covering { kind, personal: over["personal"] != false, buttons: Covering::buttons(over)?, switches: Covering::switches(over)? });
        }
        Ok(found)
    }

    /// Its buttons, as the reader listed them (at most 40).
    fn buttons(over: &Value) -> Result<Vec<Button>, (String, String)> {
        let mut buttons = Vec::new();
        for button in over["buttons"].as_array().ok_or_else(unreadable)?.iter().take(40) {
            let reference = button["ref"].as_str().filter(|id| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())).ok_or_else(unreadable)?;
            let choice = match &button["choice"] {
                Value::Null => None,
                said => Some(CHOICES.into_iter().find(|choice| said == *choice).ok_or_else(unreadable)?),
            };
            let usable = button.get("link").is_none() && button.get("submits").is_none() && button.get("sensitive").is_none();
            let name = schema::one_line(button["name"].as_str().unwrap_or_default(), 200);
            buttons.push(Button { reference: reference.to_owned(), name, choice, usable });
        }
        Ok(buttons)
    }

    /// Its purposes' switches, as the reader listed them (at most 40).
    fn switches(over: &Value) -> Result<Vec<Switch>, (String, String)> {
        let mut switches = Vec::new();
        for switch in over["switches"].as_array().ok_or_else(unreadable)?.iter().take(40) {
            let reference = match &switch["ref"] {
                Value::Null => None,
                said => Some(
                    said.as_str()
                        .filter(|id| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
                        .ok_or_else(unreadable)?
                        .to_owned(),
                ),
            };
            switches.push(Switch { reference, on: switch["on"] != false });
        }
        Ok(switches)
    }

    /// What it is, to know it again: its kind and its buttons' names.
    fn signature(&self) -> String {
        let names: Vec<&str> = self.buttons.iter().take(20).map(|button| button.name.as_str()).collect();
        format!("{}\u{1f}{}", self.kind, names.join("\u{1f}"))
    }

    /// The button to press, the most private first: a cookie notice's
    /// refusal, its close, its settings (then saving them as they are,
    /// once open), and its Accept only when it offers nothing else; a
    /// pop-up's refusal or close. Escape otherwise.
    fn pick(&self, opened_settings: bool) -> Pick<'_> {
        let find = |choice: &str| self.buttons.iter().find(|button| button.usable && button.choice == Some(choice));
        if self.kind == "cookie notice" {
            if let Some(button) = find("private") {
                return Pick::Press(button, false);
            }
            if opened_settings && let Some(button) = find("save") {
                return Pick::Save(button);
            }
            if let Some(button) = find("close") {
                return Pick::Press(button, false);
            }
            if !opened_settings && let Some(button) = find("settings") {
                return Pick::Settings(button);
            }
            // Accept only when it's all the notice offers: never while a
            // refusal, a close or settings is there, even one dismiss can't
            // press (Bruno 40530).
            let offered = |choice: &str| self.buttons.iter().any(|button| button.choice == Some(choice));
            let other = opened_settings || ["private", "close", "save", "settings"].into_iter().any(offered);
            return match find("accept") {
                Some(button) if !other => Pick::Press(button, true),
                _ => Pick::Escape,
            };
        }
        find("private").or_else(|| find("close")).map_or(Pick::Escape, |button| Pick::Press(button, false))
    }
}

/// What paces one step: the errand's person, its random source, where its
/// mouse is, and the check, before every input event, that the errand may
/// still drive (its state, its connection, the browser driven).
pub(crate) struct Hand<'a> {
    pub person: &'a pace::Person,
    pub rng: &'a mut pace::Rng,
    pub pointer: &'a mut Option<Point>,
    pub still: &'a (dyn Fn() -> Result<(), (String, String)> + Send + Sync),
}

impl Hand<'_> {
    /// Waits until `at`, checking at least every quarter second, and once
    /// more at the end, that the errand may still drive.
    pub(crate) async fn wait_until(&self, at: Instant) -> Result<(), (String, String)> {
        loop {
            let now = Instant::now();
            if now >= at {
                return (self.still)();
            }
            (self.still)()?;
            tokio::time::sleep((at - now).min(Duration::from_millis(250))).await;
        }
    }
}

/// How many of a glide's moves may wait for Chrome's answer at once.
const MOVES_UNANSWERED: usize = 32;

/// The mouse event [`Page::mouse`] sends.
fn mouse_event(kind: &str, at: Point) -> Value {
    let mut event = json!({"type": kind, "x": at.0, "y": at.1, "pointerType": "mouse"});
    match kind {
        "mousePressed" => {
            event["button"] = json!("left");
            event["buttons"] = json!(1);
            event["clickCount"] = json!(1);
            event["force"] = json!(0.5);
        }
        "mouseReleased" => {
            event["button"] = json!("left");
            event["buttons"] = json!(0);
            event["clickCount"] = json!(1);
        }
        _ => event["buttons"] = json!(0),
    }
    event
}

/// A number the reader gave, bounded: the page's script can't reach the
/// reader's world, but a page can be any size.
fn number(value: &Value, key: &str) -> Result<f64, (String, String)> {
    value[key].as_f64().filter(|n| n.is_finite() && (-1e7..1e7).contains(n)).ok_or_else(unreadable)
}

/// The box `aim` gave and the viewport's size, both of some size.
fn boxes(aimed: &Value) -> Result<(Rect, Point), (String, String)> {
    let rect = (number(aimed, "left")?, number(aimed, "top")?, number(aimed, "width")?, number(aimed, "height")?);
    let view = (number(aimed, "view_width")?, number(aimed, "view_height")?);
    if view.0 < 1.0 || view.1 < 1.0 || rect.2 <= 0.0 || rect.3 <= 0.0 {
        return Err(unreadable());
    }
    Ok((rect, view))
}

/// A failure partway through typing: how much went in, never typed again.
fn failed_after((error, why): (String, String), done: usize, of: usize) -> (String, String) {
    if done == 0 {
        return (error, why);
    }
    (error, format!("{why}, after {done} of {of} characters were typed: read the page and look at the field; Claktory doesn't type them again"))
}

/// Agreements to pay, to sign or to a debit, and controls that turn on
/// two-step sign-in where the person didn't approve it, marked as the
/// person's: on a page or frame of `origin`.
fn mark_sensitive(elements: &mut [schema::Element], origin: &str, approved: &[String]) {
    for element in elements {
        let words = format!("{} {}", element.name, element.shows.as_deref().unwrap_or(""));
        if element.sensitive.is_none() {
            if tickable(&element.role) && binds(&words) {
                element.sensitive = Some(AGREEMENT.to_owned());
            } else if (agreeing_button(&element.role, &words) && binds(&words)) || (acts(&element.role) && signs_or_debits(&words)) {
                element.sensitive = Some(AGREEMENT_TO_PAY.to_owned());
            }
        }
        if let Some(why) = element.sensitive.is_none().then(|| super::code::two_step_refusal(&words, origin, approved)).flatten() {
            element.sensitive = Some(why.to_owned());
        }
    }
}

/// The page went elsewhere since it was read.
fn stale_document() -> (String, String) {
    ("stale_document".to_owned(), "the page changed since it was read: read it again".to_owned())
}

fn unreadable() -> (String, String) {
    ("unsupported_page".to_owned(), "the page's answer wasn't one Claktory reads".to_owned())
}

/// A reader's failure, as the extension's: only its listed words.
fn failed(error: &str, why: &str) -> (String, String) {
    if schema::ERRORS.contains(&error) {
        (error.to_owned(), schema::one_line(why, 200))
    } else {
        unreadable()
    }
}

/// The browser didn't answer.
fn gone(error: Error) -> (String, String) {
    match error {
        Error::Closed => ("interrupted".to_owned(), "the browser closed".to_owned()),
        other => ("interrupted".to_owned(), schema::one_line(&other.to_string(), 200)),
    }
}

#[path = "frames.rs"]
mod frames;

#[path = "images.rs"]
mod images;

#[cfg(test)]
#[path = "reader_overlays.rs"]
mod overlay_tests;

#[cfg(test)]
#[path = "reader_frames.rs"]
pub(crate) mod frame_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_tab_shown_beats_a_blank_one() {
        assert!(rank(true, false, "https://example.com/dashboard") > rank(true, false, "about:blank"));
        assert!(rank(true, false, "about:blank") > rank(false, true, "https://example.com/"));
        assert!(rank(false, true, "https://example.com/a") > rank(false, false, "https://example.com/b"));
        assert!(rank(false, false, "https://example.com/") > rank(false, false, ""));
    }

    /// A local headless Chrome and a connection to it: None where there's
    /// no Chrome.
    fn chrome() -> Option<(super::super::cdp::Local, Arc<Cdp>, std::path::PathBuf)> {
        use super::super::cdp::{Local, Transport, find_chrome};
        let chrome = find_chrome()?;
        let profile = crate::test_dir::create(&std::env::temp_dir());
        let local = Local::start(&chrome, &profile).unwrap();
        let cdp = Arc::new(Cdp::new(local.connect().unwrap()));
        Some((local, cdp, profile))
    }

    /// Chrome's page targets: (id, address, attached).
    async fn pages(cdp: &Cdp) -> Vec<(String, String, bool)> {
        let listed = cdp.call("Target.getTargets", json!({}), None).await.unwrap();
        listed["targetInfos"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["type"] == "page")
            .map(|t| (t["targetId"].as_str().unwrap().to_owned(), t["url"].as_str().unwrap().to_owned(), t["attached"] == true))
            .collect()
    }

    /// Points the first page at `url` (a data: page, which is no errand's
    /// site), and lets it go.
    async fn first_to(cdp: &Cdp, url: &str) -> String {
        let first = pages(cdp).await[0].0.clone();
        let attached = cdp.call("Target.attachToTarget", json!({"targetId": first, "flatten": true}), None).await.unwrap();
        let session = attached["sessionId"].as_str().unwrap();
        cdp.call("Page.navigate", json!({"url": url}), Some(session)).await.unwrap();
        cdp.call("Target.detachFromTarget", json!({"sessionId": session}), None).await.unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !pages(cdp).await.iter().any(|(id, at, _)| *id == first && at == url) && std::time::Instant::now() < until {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        first
    }

    const MAIL: &str = "data:text/html,<title>Inbox</title>Your code is 123456";
    /// A tab the agent may not drive in front (a data: page here) beside a
    /// blank one Chrome doesn't show: the
    /// agent drives the blank one, and the other tab is never attached,
    /// read or moved.
    #[tokio::test]
    async fn the_page_driven_is_the_errands_never_another_sites_tab_in_front() {
        let Some((local, cdp, _profile)) = chrome() else { return };
        let mail = first_to(&cdp, MAIL).await;
        let made = cdp.call("Target.createTarget", json!({"url": "about:blank", "background": true}), None).await.unwrap();
        let blank = made["targetId"].as_str().unwrap().to_owned();
        assert_eq!(pages(&cdp).await.len(), 2);

        let page = Page::shown(cdp.clone(), None).await.unwrap();
        assert_eq!(page.frame().await.unwrap().url, "about:blank");
        let now = pages(&cdp).await;
        assert_eq!(now.len(), 2, "no new tab: {now:?}");
        assert!(now.iter().any(|(id, _, attached)| *id == blank && *attached), "{now:?}");
        assert!(now.iter().any(|(id, url, attached)| *id == mail && url == MAIL && !*attached), "the mail untouched: {now:?}");
        drop(local);
    }

    #[tokio::test]
    async fn text_in_a_wrapper_with_no_box_of_its_own_is_read_and_clipped_text_is_not() {
        let html = r#"<!doctype html><body>
            <div style="display:contents"><h1>Sign in</h1><p>Wrong email or password.</p></div>
            <div style="height:0"><div style="position:absolute;top:200px">Keep me signed in</div></div>
            <div style="height:0;overflow:hidden"><p>Folded away</p></div>
            <div aria-hidden="true" style="display:contents"><p>Drawn for anyone</p></div>
            <div aria-hidden="true"><p style="position:absolute;top:400px">Under the cover</p></div>
            <div style="position:fixed;top:380px;left:0;width:100%;height:100px;background:#fff">Cover</div>
            <footer>Footer</footer>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        // Hidden from screen readers alone, text is read where it's drawn
        // on top, as a person sees it, never where something covers it.
        for shown in ["Sign in", "Wrong email or password.", "Keep me signed in", "Drawn for anyone", "Cover", "Footer"] {
            assert!(read.text.contains(shown), "{shown} in {:?}", read.text);
        }
        for hidden in ["Folded away", "Under the cover"] {
            assert!(!read.text.contains(hidden), "{hidden} in {:?}", read.text);
        }
    }

    /// A layer hidden by visibility, with its dialog shown again in it (as
    /// Fluent UI draws a modal): the dialog's words and its clickable
    /// cards are read, the layer's own words aren't.
    #[tokio::test]
    async fn a_dialog_shown_inside_a_layer_hidden_by_visibility_is_read() {
        let html = r#"<!doctype html><body><p>Page behind</p>
            <div style="visibility:hidden;position:fixed;inset:0"><span>Layer's own words</span>
              <div role="dialog" style="visibility:visible;position:absolute;top:100px;left:100px;width:300px;background:#fff">
                <div>Please sign in</div>
                <div class="card" style="cursor:pointer" tabindex="-1" onclick="document.title = 'chose Microsoft'">Microsoft</div>
              </div>
            </div>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        for shown in ["Page behind", "Please sign in", "Microsoft"] {
            assert!(read.text.contains(shown), "{shown} in {:?}", read.text);
        }
        assert!(!read.text.contains("Layer's own words"), "{:?}", read.text);
        let card = element(&read, "Microsoft").reference.clone();
        let mut hands = TestHand::new();
        page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &card, None).unwrap()).await.unwrap();
        assert_eq!(seen(&page, "document.title").await, "chose Microsoft");
    }

    /// A page its script draws after it loads is read once it shows; one
    /// that never shows anything says so after a few seconds.
    #[tokio::test]
    async fn a_page_drawn_after_it_loads_is_read_once_it_shows() {
        let html = r#"<!doctype html><body><div id=root></div><script>
            setTimeout(() => { document.getElementById('root').innerHTML = '<h1>Drawn late</h1><button>Continue</button>'; }, 1500);
            </script>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        assert!(read.text.contains("Drawn late"), "{read:?}");
        element(&read, "Continue");
        let Some((_local, empty, _profile)) = page_with("<!doctype html><body><div id=root></div>").await else { return };
        let began = Instant::now();
        let Ok(Answer::Page(nothing)) = empty.read(4096).await else { panic!("a page") };
        assert_eq!(nothing.unsupported_page.as_deref(), Some(NOTHING_YET));
        assert!(began.elapsed() >= DRAWING, "{:?}", began.elapsed());
    }

    /// Only a tab it may not drive: a new blank one, the other left alone.
    #[tokio::test]
    async fn with_only_another_sites_tab_a_new_blank_one_is_driven() {
        let Some((local, cdp, _profile)) = chrome() else { return };
        let mail = first_to(&cdp, MAIL).await;
        let page = Page::shown(cdp.clone(), None).await.unwrap();
        assert_eq!(page.frame().await.unwrap().url, "about:blank");
        let now = pages(&cdp).await;
        assert_eq!(now.len(), 2, "{now:?}");
        assert!(now.iter().any(|(id, url, attached)| *id == mail && url == MAIL && !*attached), "{now:?}");
        drop(local);
    }

    /// A blank tab is given the keyboard in its page, not its address bar,
    /// before any site loads in it.
    #[tokio::test]
    async fn a_blank_tab_is_given_the_focus() {
        let Some((local, cdp, _profile)) = chrome() else { return };
        let page = Page::shown(cdp.clone(), None).await.unwrap();
        assert_eq!(page.frame().await.unwrap().url, "about:blank");
        assert_eq!(page.in_world("document.hasFocus()").await.unwrap(), json!(false), "its address bar has it");
        page.focus_if_blank().await;
        assert_eq!(page.in_world("document.hasFocus()").await.unwrap(), json!(true));
        drop(local);
    }

    /// Just relaunched, Chrome lists the tabs it restores a moment later:
    /// one that comes within the wait is driven, no new tab made
    /// (Ghiaccio 38596).
    #[tokio::test]
    async fn a_tab_restored_a_moment_later_is_driven_not_a_new_one() {
        let Some((local, cdp, _profile)) = chrome() else { return };
        let mail = first_to(&cdp, MAIL).await;
        let later = cdp.clone();
        let restored = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let made = later.call("Target.createTarget", json!({"url": "about:blank", "background": true}), None).await.unwrap();
            made["targetId"].as_str().unwrap().to_owned()
        });
        let page = Page::shown(cdp.clone(), None).await.unwrap();
        let restored = restored.await.unwrap();
        let info = page.call("Target.getTargetInfo", json!({})).await.unwrap();
        assert_eq!(info["targetInfo"]["targetId"].as_str(), Some(restored.as_str()));
        let now = pages(&cdp).await;
        assert_eq!(now.len(), 2, "no new tab: {now:?}");
        assert!(now.iter().any(|(id, url, attached)| *id == mail && url == MAIL && !*attached), "{now:?}");
        drop(local);
    }

    /// Among the agent's own, the tab shown beats a hidden one.
    #[tokio::test]
    async fn among_blank_tabs_the_one_shown_is_driven() {
        let Some((local, cdp, _profile)) = chrome() else { return };
        let first = pages(&cdp).await[0].0.clone();
        let made = cdp.call("Target.createTarget", json!({"url": "about:blank", "background": true}), None).await.unwrap();
        let hidden = made["targetId"].as_str().unwrap().to_owned();
        let page = Page::shown(cdp.clone(), None).await.unwrap();
        let info = page.call("Target.getTargetInfo", json!({})).await.unwrap();
        let driven = info["targetInfo"]["targetId"].as_str().unwrap_or_default().to_owned();
        let now = pages(&cdp).await;
        assert_eq!(now.iter().filter(|(_, _, attached)| *attached).count(), 1, "the other let go: {now:?}");
        assert!(driven == first && driven != hidden, "{driven} of {first} and {hidden}");
        drop(local);
    }

    /// The reader won't read a tab that went where the browser doesn't go.
    #[tokio::test]
    async fn a_tab_on_another_site_is_elsewhere() {
        let Some((_local, page, _profile)) = page_with(FORM).await else { return };
        assert_eq!(page.elsewhere().await.unwrap(), None, "blank, the reader's own");
        let frame = page.frame().await.unwrap();
        page.call("Page.navigate", json!({"url": MAIL, "frameId": frame.id})).await.unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while page.frame().await.unwrap().url != MAIL && std::time::Instant::now() < until {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let there = page.elsewhere().await.unwrap().expect("elsewhere");
        assert!(there.starts_with("data:text/html"), "{there}");
    }

    #[test]
    fn an_agreement_to_pay_to_sign_or_to_a_debit_binds_the_person_and_no_other_does() {
        for words in ["I agree to the Developer Distribution Agreement", "Accept the terms", "I consent to processing", LINKEDIN_PAGES] {
            assert!(agreement(words), "{words}");
            assert!(!binds(words), "{words}");
        }
        for words in ["Organization", "Remember me", "Developer account type"] {
            assert!(!agreement(words), "{words}");
        }
        for words in [
            "By signing up, I agree to the Terms",
            "Agree & sign in",
            "I accept the terms and the confirmation email",
            "I accept the designer's terms",
            "I accept the mandatory terms",
        ] {
            assert!(!binds(words), "{words}");
        }
        for words in [
            "I agree to be charged $9.99 a month after my trial",
            "J'accepte l'abonnement",
            "I agree to sign this lease electronically",
            "I accept the e-sign disclosure",
            "I agree to use my electronic signature",
            "Ich stimme der Unterschrift zu",
            "Acepto firmar el contrato",
            "I authorize this direct debit",
            "I accept the SEPA mandate",
            "Ich erteile ein SEPA-Lastschriftmandat",
            "J'autorise le prélèvement",
            "Autorizzo l'addebito",
            "Acepto la domiciliación bancaria",
        ] {
            assert!(binds(words), "{words}");
        }
        for words in ["Adopt and Sign", "Sign", "Sign here", "Set up Direct Debit", "Confirm mandate"] {
            assert!(signs_or_debits(words), "{words}");
        }
        for words in ["Sign in", "Sign me up", "Feedback", "Coffee prices", "Mandatory fields"] {
            assert!(!signs_or_debits(words), "{words}");
        }
        assert!(tickable("checkbox") && !tickable("button"));
        assert!(acts("tab") && !acts("link"));
        assert!(
            agreeing_button("button", "Agree and subscribe")
                && !agreeing_button("button", "View terms")
                && !agreeing_button("link", "Accept")
        );
    }

    /// LinkedIn's box for making a Page: an agreement with an attestation.
    const LINKEDIN_PAGES: &str = "I verify that I am an authorized representative of this organization and have the right to act on its behalf in the creation and management of this page. The organization and I agree to the additional terms for Pages.";

    #[tokio::test]
    async fn an_agent_ticks_an_agreement_in_the_log_but_never_one_to_pay_sign_or_debit() {
        let long = format!("I agree to the Terms of Service. {} You will be charged $5 a month.", "We keep your data safe. ".repeat(12));
        let html = format!(
            r#"<!doctype html><title>Join</title>
            <label><input type=checkbox id=terms> {LINKEDIN_PAGES}</label>
            <label><input type=checkbox id=pay> I agree to pay $99 a year for the Developer Program</label>
            <label><input type=checkbox id=sign> I agree to sign this lease electronically</label>
            <label><input type=checkbox id=long> {long}</label>
            <button onclick="document.title = 'subscribed'">Agree and subscribe</button>
            <label><input type=checkbox id=debit> I authorize this direct debit</label>
            <label><input type=checkbox id=charge> Charge my card $49 each month</label>
            <span id=benign>I accept the terms</span>
            <label><input type=checkbox id=hidden aria-labelledby=benign> and agree to a $500 annual charge</label>
            <label><input type=checkbox id=inner> I agree to pay $20 a month <span role=button tabindex=0>Yes, that's fine</span></label>
            <button onclick="document.title = 'pressed'">Adopt and Sign</button><button onclick="document.title = 'pressed'">Sign</button>
            <button onclick="document.title = 'pressed'">Sign here</button><button onclick="document.title = 'pressed'">Set up Direct Debit</button>
            <button onclick="document.title = 'pressed'">Confirm mandate</button><a href='#' onclick="document.title = 'pressed'">Sign now</a>
            <button onclick="document.title += ' in'">Sign in</button><button onclick="document.title += ' feedback'">Feedback</button>"#
        );
        let Some((_local, page, _profile)) = page_with(&html).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        assert!(element(&read, "I verify").sensitive.is_none());
        assert_eq!(element(&read, "I agree to pay").sensitive.as_deref(), Some(AGREEMENT));
        assert_eq!(element(&read, "I agree to sign").sensitive.as_deref(), Some(AGREEMENT));
        assert_eq!(element(&read, "Agree and subscribe").sensitive.as_deref(), Some(AGREEMENT_TO_PAY));
        let click = |name: &str| Op::on_element(&read.document, 0, &element(&read, name).reference, None).unwrap();

        // Ticked, and its whole words logged; unticked, nothing logged.
        let clicked = page.act(&mut hands.hand(), &click("I verify")).await;
        assert!(matches!(clicked, Ok(Answer::Clicked(_))), "{clicked:?}");
        assert_eq!(seen(&page, "document.getElementById('terms').checked").await, true);
        let agreed = page.take_agreed();
        assert_eq!(agreed.iter().map(|(_, words)| words.as_str()).collect::<Vec<_>>(), [LINKEDIN_PAGES]);
        page.act(&mut hands.hand(), &click("I verify")).await.unwrap();
        assert!(page.take_agreed().is_empty());

        // What binds is refused: read past the name's 200 characters, from
        // every source of a box's words, agreement words or not, and from
        // what's inside its label; and a press that signs or sets up a debit.
        let named = |name: &str| {
            let element =
                read.elements.iter().find(|element| element.name == name).unwrap_or_else(|| panic!("{name} in {:?}", read.elements));
            Op::on_element(&read.document, 0, &element.reference, None).unwrap()
        };
        for name in [
            "I agree to pay",
            "I agree to sign",
            "Agree and subscribe",
            "We keep your data safe",
            "I authorize this direct debit",
            "Charge my card",
            "I accept the terms",
            "Yes, that's fine",
        ] {
            let refused = page.act(&mut hands.hand(), &click(name)).await.unwrap_err();
            assert_eq!(refused.0, "sensitive_action", "{name}: {refused:?}");
        }
        for name in ["Adopt and Sign", "Sign", "Sign here", "Set up Direct Debit", "Confirm mandate", "Sign now"] {
            let refused = page.act(&mut hands.hand(), &named(name)).await.unwrap_err();
            assert_eq!(refused, ("sensitive_action".to_owned(), AGREEMENT_TO_PAY.to_owned()), "{name}");
        }
        assert_eq!(seen(&page, "document.querySelectorAll('input:checked').length").await, 0);
        assert_eq!(seen(&page, "document.title").await, "Join");
        for name in ["Sign in", "Feedback"] {
            page.act(&mut hands.hand(), &named(name)).await.unwrap_or_else(|refused| panic!("{name}: {refused:?}"));
        }
        assert_eq!(seen(&page, "document.title").await, "Join in feedback");
        assert!(page.take_agreed().is_empty());
    }

    /// A real headless Chrome's page, with `html` as its document: None
    /// where there's no Chrome.
    pub(crate) async fn page_with(html: &str) -> Option<(super::super::cdp::Local, Arc<Page>, std::path::PathBuf)> {
        use super::super::cdp::{Local, Transport, find_chrome};
        let chrome = find_chrome()?;
        room_for_chromes();
        let profile = crate::test_dir::create(&std::env::temp_dir());
        let local = Local::start(&chrome, &profile).unwrap();
        let cdp = Arc::new(Cdp::new(local.connect().unwrap()));
        let targets = cdp.call("Target.getTargets", json!({}), None).await.unwrap();
        let target = targets["targetInfos"].as_array().unwrap().iter().find(|t| t["type"] == "page").unwrap()["targetId"].clone();
        let attached = cdp.call("Target.attachToTarget", json!({"targetId": target, "flatten": true}), None).await.unwrap();
        let page = Arc::new(Page::new(cdp, attached["sessionId"].as_str().unwrap().to_owned()));
        let frame = page.frame().await.unwrap();
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": html})).await.unwrap();
        Some((local, page, profile))
    }

    /// Room for the many Chromes tests run at once: a Mac's 256 open
    /// files by default run out.
    pub(crate) fn room_for_chromes() {
        #[cfg(unix)]
        static RAISED: std::sync::Once = std::sync::Once::new();
        #[cfg(unix)]
        RAISED.call_once(|| {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            // SAFETY: getrlimit and setrlimit only read and write `limit`.
            unsafe {
                if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < 4096 {
                    limit.rlim_cur = limit.rlim_max.min(4096);
                    libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
                }
            }
        });
    }

    const FORM: &str = r#"<!doctype html><title>Sign up</title>
        <h1>Organization</h1><p>Fill this in.</p>
        <label>Name <input id=name></label>
        <label>Password <input type=password id=pw></label>
        <label><input type=checkbox id=terms> I agree to the Developer Distribution Agreement</label>
        <button id=next onclick="document.title = 'clicked ' + event.isTrusted">Next</button>"#;

    pub(crate) fn element<'a>(page: &'a schema::Page, name: &str) -> &'a schema::Element {
        page.elements.iter().find(|element| element.name.contains(name)).unwrap_or_else(|| panic!("{name} in {:?}", page.elements))
    }

    /// A hand for tests: a quick person, a fixed seed, always free to drive.
    pub(crate) struct TestHand {
        person: pace::Person,
        rng: pace::Rng,
        pointer: Option<Point>,
    }

    fn free() -> Result<(), (String, String)> {
        Ok(())
    }

    impl TestHand {
        pub(crate) fn new() -> TestHand {
            TestHand { person: pace::Person { typing_wpm: 75.0, reading_wpm: 300.0 }, rng: pace::Rng::seeded(1), pointer: None }
        }

        pub(crate) fn hand(&mut self) -> Hand<'_> {
            Hand { person: &self.person, rng: &mut self.rng, pointer: &mut self.pointer, still: &free }
        }
    }

    #[tokio::test]
    async fn the_reader_reads_a_page_and_keeps_the_persons_controls_from_the_agent() {
        let Some((_local, page, _profile)) = page_with(FORM).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        assert!(read.text.contains("Organization") && read.title == "Sign up", "{read:?}");
        assert_eq!(element(&read, "Password").sensitive.as_deref(), Some("password"));
        assert!(element(&read, "I agree").sensitive.is_none());
        assert!(element(&read, "Next").sensitive.is_none());
        let document = read.document.clone();

        let password = element(&read, "Password").reference.clone();
        let refused = page.act(&mut hands.hand(), &Op::on_element(&document, 0, &password, Some("hunter2")).unwrap()).await.unwrap_err();
        assert_eq!(refused.0, "sensitive_action");

        // A fill types; a click is the browser's own, as a person's.
        let name = element(&read, "Name").reference.clone();
        let filled = page.act(&mut hands.hand(), &Op::on_element(&document, 0, &name, Some("Copium Labs")).unwrap()).await.unwrap();
        assert!(matches!(filled, Answer::Filled(schema::Filled { took: true, .. })), "{filled:?}");
        let next = element(&read, "Next").reference.clone();
        let clicked = page.act(&mut hands.hand(), &Op::on_element(&document, 0, &next, None).unwrap()).await.unwrap();
        assert!(matches!(clicked, Answer::Clicked(_)));
        let title = page.call("Runtime.evaluate", json!({"expression": "document.title", "returnByValue": true})).await.unwrap();
        assert_eq!(title["result"]["value"], "clicked true");
        let value = page.call("Runtime.evaluate", json!({"expression": "document.getElementById('name').value", "returnByValue": true})).await.unwrap();
        assert_eq!(value["result"]["value"], "Copium Labs");

        // The page can't reach the reader: it lives in a world of its own.
        let seen = page.call("Runtime.evaluate", json!({"expression": "typeof globalThis.__claktoryAsk", "returnByValue": true})).await.unwrap();
        assert_eq!(seen["result"]["value"], "undefined");

        // A ref of another document is stale.
        let stale = page.act(&mut hands.hand(), &Op::on_element("d999", 0, &next, None).unwrap()).await.unwrap_err();
        assert_eq!(stale.0, "stale_document");
    }

    /// A box the page hides and draws through its label is read as the
    /// box, and clicked where it shows: on its label.
    #[tokio::test]
    async fn a_box_drawn_through_its_label_is_clicked_on_its_label() {
        let html = r#"<!doctype html><title>Sign in</title><style>.box { opacity: 0; position: absolute; }</style>
            <input type=checkbox class=box id=keep onchange="document.title = 'kept ' + this.checked">
            <label for=keep>Keep me signed in</label>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let keep = element(&read, "Keep me signed in");
        assert_eq!((keep.role.as_str(), keep.checked.as_deref()), ("checkbox", Some("false")), "{keep:?}");
        let target = keep.reference.clone();
        let clicked = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &target, None).unwrap()).await;
        assert!(matches!(clicked, Ok(Answer::Clicked(_))), "{clicked:?}");
        assert_eq!(seen(&page, "document.title").await, "kept true");
    }

    /// LinkedIn's Edit contact info: a modal dialog over a page kept from
    /// scrolling, its form in a box of its own, a field below what it shows.
    const CONTACT: &str = r#"<!doctype html><title>Profile</title><style>body { overflow: hidden; margin: 0 }
        .overlay { position: fixed; inset: 0; background: rgba(0,0,0,.6) }
        .modal { position: fixed; top: 60px; left: 100px; width: 500px; background: white }
        .content { max-height: 300px; overflow-y: auto; padding: 16px }
        label { display: block; margin: 0 0 140px }</style>
        <div style="height:3000px">Your profile</div>
        <div class=overlay></div>
        <div class=modal role=dialog aria-modal=true aria-labelledby=t><h2 id=t>Edit contact info</h2>
          <div class=content id=content>
            <label>Profile URL <input value="linkedin.com/in/someone"></label>
            <label>Email <input type=email></label>
            <label>Phone number <input type=tel></label>
            <label>Address <textarea></textarea></label>
            <label>Company website <input id=site type=url></label>
          </div>
          <button>Save</button>
        </div>"#;

    #[tokio::test]
    async fn the_wheel_turns_a_dialogs_own_box_and_brings_its_fields_into_view() {
        let Some((_local, page, _profile)) = page_with(CONTACT).await else { return };
        let mut hands = TestHand::new();
        let scrolled = page.scroll(&mut hands.hand(), schema::Direction::Down, 1).await.unwrap();
        let Answer::Scrolled(scrolled) = scrolled else { panic!("scrolled") };
        assert!(scrolled.scroll_y > 50.0, "{scrolled:?}");
        assert_eq!(seen(&page, "document.getElementById('content').scrollTop > 50 && scrollY == 0").await, true);
        // Over the box itself (its padding, between its fields) the wheel
        // turns the box still, however far it's turned.
        let over = seen(&page, "(() => { const c = document.getElementById('content'), r = c.getBoundingClientRect(); return [r.left + 8, r.top + 40, document.elementFromPoint(r.left + 8, r.top + 40) === c]; })()").await;
        assert_eq!(over[2], true, "{over}");
        let at = (over[0].as_f64().unwrap(), over[1].as_f64().unwrap());
        let spot = page.errand_op(json!({"op": "wheel_spot", "x": at.0, "y": at.1, "stay": true})).await.unwrap();
        assert_eq!((spot["x"].as_f64(), spot["y"].as_f64(), spot["scroll_y"].as_f64().unwrap() > 50.0), (Some(at.0), Some(at.1), true), "{spot}");
        page.call("Runtime.evaluate", json!({"expression": "document.getElementById('content').scrollTop = 0"})).await.unwrap();

        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let site = element(&read, "Company website").reference.clone();
        let filled = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &site, Some("https://copium.example")).unwrap()).await;
        assert!(matches!(filled, Ok(Answer::Filled(schema::Filled { took: true, .. }))), "{filled:?}");
        assert_eq!(seen(&page, "document.getElementById('site').value").await, "https://copium.example");
    }

    /// A dialog that holds the keyboard itself, or in its scrolling box, as
    /// accessible dialogs do when they open: the wheel still turns that box,
    /// and its last field is reached.
    #[tokio::test]
    async fn the_wheel_turns_a_dialogs_box_while_the_dialog_holds_the_keyboard() {
        for focused in ["document.querySelector('[role=dialog]')", "document.getElementById('content')"] {
            let Some((_local, page, _profile)) = page_with(CONTACT).await else { return };
            let focus = format!("{focused}.tabIndex = -1; {focused}.focus(); document.activeElement === {focused}");
            assert_eq!(seen(&page, &focus).await, true);
            let mut hands = TestHand::new();
            let scrolled = page.scroll(&mut hands.hand(), schema::Direction::Down, 1).await;
            assert!(matches!(scrolled, Ok(Answer::Scrolled(_))), "{focused}: {scrolled:?}");
            assert_eq!(seen(&page, "document.getElementById('content').scrollTop > 50 && scrollY == 0").await, true, "{focused}");
            page.call("Runtime.evaluate", json!({"expression": "document.getElementById('content').scrollTop = 0"})).await.unwrap();

            let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
            let site = element(&read, "Company website").reference.clone();
            let filled = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &site, Some("https://copium.example")).unwrap()).await;
            assert!(matches!(filled, Ok(Answer::Filled(schema::Filled { took: true, .. }))), "{focused}: {filled:?}");
            assert_eq!(seen(&page, "document.getElementById('site').value").await, "https://copium.example");
        }
    }

    /// LinkedIn's Create a Page form: lists of choices. A fill names the
    /// option as a person reads it (the dash typed as any dash): the list is
    /// clicked open, the option's first letters typed, Enter closes it, and
    /// the page hears it as a person's choice. An option it doesn't have is
    /// refused with the ones it has; a click on a list says to fill it.
    #[tokio::test]
    async fn a_fill_chooses_a_lists_option_as_a_person_picks_it() {
        let html = RECORDED.to_owned()
            + r#"<form onsubmit="events.push({kind: 'submit'}); return false">
              <label>Organization size <select id=size><option>Select size</option><option>0-1 employees</option><option>2-10 employees</option><option>11-50 employees</option><option disabled>Retired</option></select></label>
              <label>Organization type <select id=type><option>Select type</option><option>Public company</option><option>Privately held</option><option>Partnership</option></select></label>
            </form><script>for (const list of document.querySelectorAll('select')) list.addEventListener('change', (e) => events.push({kind: 'change', trusted: e.isTrusted, field: list.id}));</script>"#;
        let Some((_local, page, profile)) = page_with(&html).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        for (list, option) in [("Organization size", "2–10 employees"), ("Organization type", "privately held")] {
            let target = element(&read, list).reference.clone();
            let chosen = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &target, Some(option)).unwrap()).await;
            assert!(matches!(chosen, Ok(Answer::Filled(schema::Filled { took: true, .. }))), "{list}: {chosen:?}");
        }
        assert_eq!(seen(&page, "[size.value, type.value].join('|')").await, "2-10 employees|Privately held");
        // "Pr" for "Privately held" passes "Public company" on the way, as
        // a person's typing does.
        let heard = seen(&page, "JSON.stringify([...new Set(events.filter(e => e.kind == 'change' || e.kind == 'submit').map(e => e.kind + ':' + e.field + ':' + e.trusted))])").await;
        assert_eq!(heard, r#"["change:size:true","change:type:true"]"#, "heard as a person's, nothing sent");

        let size = element(&read, "Organization size").reference.clone();
        let refused = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &size, Some("Retired")).unwrap()).await.unwrap_err();
        assert_eq!(refused.0, "unsupported_target");
        assert!(refused.1.contains(r#"its options are "Select size", "0-1 employees", "2-10 employees", "11-50 employees""#), "{refused:?}");
        let clicked = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &size, None).unwrap()).await.unwrap_err();
        assert!(clicked.1.contains("chosen from with fill"), "{clicked:?}");
        assert_eq!(seen(&page, "size.value").await, "2-10 employees", "left as chosen");
        let _ = std::fs::remove_dir_all(&profile);
    }

    /// Chrome itself refuses an errand's permission prompts, with nothing
    /// shown, so a button that may ask for one is the agent's to click;
    /// choosers, the clipboard and windows stay the person's.
    #[tokio::test]
    async fn an_errand_clicks_what_only_asks_for_a_permission_but_not_a_chooser() {
        let html = r#"<!doctype html><title>Shop</title><p>Filters</p>
            <button onclick="document.title += ' location'">Location</button>
            <button onclick="document.title += ' alerts'">Turn on alerts</button>
            <button onclick="Notification.requestPermission(); document.title += ' reminded'">Remind me</button>
            <button>Share your screen</button>
            <button>Paste from clipboard</button>
            <button onclick="navigator.mediaDevices.getDisplayMedia()">Present</button>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let mut hands = TestHand::new();
        for name in ["Location", "Turn on alerts", "Remind me"] {
            let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
            let target = element(&read, name).reference.clone();
            let clicked = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &target, None).unwrap()).await;
            assert!(matches!(clicked, Ok(Answer::Clicked(_))), "{name}: {clicked:?}");
        }
        assert_eq!(seen(&page, "document.title").await, "Shop location alerts reminded");
        for name in ["Share your screen", "Paste from clipboard", "Present"] {
            let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
            let target = element(&read, name).reference.clone();
            let refused = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &target, None).unwrap()).await.unwrap_err();
            assert_eq!(refused.0, "sensitive_action", "{name}");
        }
    }

    /// What the page saw of the input, as its own script records it.
    pub(crate) async fn seen(page: &Page, expression: &str) -> Value {
        page.call("Runtime.evaluate", json!({"expression": expression, "returnByValue": true})).await.unwrap()["result"]["value"].clone()
    }

    const RECORDED: &str = r#"<script>
        window.events = [];
        for (const kind of ['mousemove', 'mousedown', 'mouseup', 'click', 'keydown', 'keyup', 'input', 'wheel', 'pointermove', 'pointerdown'])
          addEventListener(kind, (e) => events.push({kind, trusted: e.isTrusted, at: e.timeStamp, key: e.key || '', field: (e.target && e.target.id) || '',
            x: e.clientX, y: e.clientY, pressure: e.pressure, delta: e.deltaY}), true);
        </script>"#;

    /// R11 (#530): a person's input, from the browser itself. The mouse
    /// travels before it presses and holds the button a moment; a fill types
    /// every character with a trusted key, over what the field held; a
    /// scroll turns the wheel.
    #[tokio::test]
    async fn a_field_under_a_sticky_ad_is_wheeled_clear_before_its_filled() {
        let html = r#"<!doctype html><body style="margin:0"><div id=spacer>Top</div>
            <label>Company <input id=company type=text style="height:30px"></label><div style="height:3000px">Long</div>
            <div id=ad style="position:fixed;left:0;right:0;bottom:0;height:120px;background:#fc0">An ad</div>
            <script>document.getElementById('spacer').style.height = (innerHeight - 80) + 'px';</script>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let covered = seen(&page, "(() => { const r = document.getElementById('company').getBoundingClientRect(); return document.elementFromPoint(r.left + 5, r.top + r.height / 2).id; })()").await;
        assert_eq!(covered, "ad", "the ad covers the field at first");
        let field = element(&read, "Company").reference.clone();
        let filled = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &field, Some("typed")).unwrap()).await.unwrap();
        assert!(matches!(filled, Answer::Filled(ref filled) if filled.done), "{filled:?}");
        assert_eq!(seen(&page, "document.getElementById('company').value").await, "typed");
        assert!(seen(&page, "scrollY").await.as_f64().unwrap() > 0.0, "the wheel turned");
    }

    #[tokio::test]
    async fn the_errand_moves_types_and_scrolls_as_a_person_does() {
        let html = format!(
            r#"{RECORDED}<label>Name <input id=name value="Old name"></label><label>About <textarea id=about></textarea></label>
            <button id=next onclick="document.title = 'clicked ' + event.isTrusted">Next</button><div style="height:4000px">Long</div>"#
        );
        let Some((_local, page, _profile)) = page_with(&html).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let document = read.document.clone();
        let name = element(&read, "Name").reference.clone();
        let filled = page.act(&mut hands.hand(), &Op::on_element(&document, 0, &name, Some("Copium Labs")).unwrap()).await.unwrap();
        assert!(matches!(filled, Answer::Filled(schema::Filled { took: true, .. })), "{filled:?}");
        assert_eq!(seen(&page, "document.getElementById('name').value").await, "Copium Labs");
        let keys = seen(&page, "events.filter(e => e.kind == 'keydown' && e.field == 'name').map(e => e.key).join('')").await;
        // Select-all as a person's on this computer: Command+A on a Mac.
        let select = if cfg!(target_os = "macos") { "Meta" } else { "Control" };
        assert_eq!(keys, format!("{select}aShiftCopium ShiftLabs"), "{keys}");
        assert_eq!(seen(&page, "events.every(e => e.trusted)").await, true);
        // Keys at a typist's pace, not at once.
        let span = seen(&page, "(() => { const k = events.filter(e => e.kind == 'keydown'); return k[k.length - 1].at - k[0].at; })()").await;
        assert!(span.as_f64().unwrap() > 1500.0, "{span}");

        let next = element(&read, "Next").reference.clone();
        let clicked = page.act(&mut hands.hand(), &Op::on_element(&document, 0, &next, None).unwrap()).await.unwrap();
        assert!(matches!(clicked, Answer::Clicked(_)));
        assert_eq!(seen(&page, "document.title").await, "clicked true");
        let moves = seen(&page, "events.filter(e => e.kind == 'mousemove').length").await;
        assert!(moves.as_u64().unwrap() >= 10, "the mouse travelled: {moves}");
        let held = seen(&page, "(() => { const d = events.findLast(e => e.kind == 'mousedown'), u = events.findLast(e => e.kind == 'mouseup'); return u.at - d.at; })()").await;
        assert!((35.0..400.0).contains(&held.as_f64().unwrap()), "held {held}");
        // As a mouse reports: its button pressed at half the range, in
        // whole pixels on Linux and between them on a Mac.
        assert_eq!(seen(&page, "events.findLast(e => e.kind == 'pointerdown').pressure").await, 0.5);
        // Pressed exactly where the mouse last reported, as a person's is.
        let on_last = seen(
            &page,
            "(() => { const d = events.findLastIndex(e => e.kind == 'pointerdown'), m = events.slice(0, d).findLast(e => e.kind == 'pointermove'); return [events[d].x, events[d].y, m.x, m.y]; })()",
        )
        .await;
        assert!(on_last[0] == on_last[2] && on_last[1] == on_last[3], "{on_last}");
        let fractions = seen(&page, "events.filter(e => e.kind == 'pointermove' && (e.x % 1 || e.y % 1)).length").await.as_u64().unwrap();
        match pace::Pointer::HERE {
            pace::Pointer::Pixels => assert_eq!(fractions, 0, "whole pixels"),
            pace::Pointer::Points => assert!(fractions * 10 >= moves.as_u64().unwrap() * 8, "between pixels: {fractions} of {moves}"),
        }

        // Tab is never typed, nor Enter in a one-line field; in a text area
        // a line break is Shift+Enter, a new line that sends nothing.
        let about = element(&read, "About").reference.clone();
        let name = element(&read, "Name").reference.clone();
        for (target, text) in [(&about, "one\ttwo"), (&name, "one\ntwo")] {
            let refused = page.act(&mut hands.hand(), &Op::on_element(&document, 0, target, Some(text)).unwrap()).await.unwrap_err();
            assert_eq!(refused.0, "unsupported_target", "{text:?}");
        }
        let filled = page.act(&mut hands.hand(), &Op::on_element(&document, 0, &about, Some("one\ntwo")).unwrap()).await.unwrap();
        assert!(matches!(filled, Answer::Filled(ref filled) if filled.done), "{filled:?}");
        assert_eq!(seen(&page, "document.getElementById('about').value").await, "one\ntwo");

        let scrolled = page.scroll(&mut hands.hand(), schema::Direction::Down, 1).await.unwrap();
        let Answer::Scrolled(scrolled) = scrolled else { panic!("scrolled") };
        assert!(scrolled.scroll_y > 100.0, "{scrolled:?}");
        let wheels = seen(&page, "events.filter(e => e.kind == 'wheel' && e.trusted).length").await;
        assert!(wheels.as_u64().unwrap() >= 3, "{wheels}");
        let notches = seen(&page, "events.filter(e => e.kind == 'wheel').map(e => e.delta)").await;
        let deltas: Vec<f64> = notches.as_array().unwrap().iter().map(|delta| delta.as_f64().unwrap()).collect();
        match pace::Wheel::HERE {
            pace::Wheel::Notches => assert!(deltas.iter().all(|delta| *delta == pace::NOTCH), "one notch a wheel event: {notches}"),
            pace::Wheel::Accelerated => {
                assert_eq!(deltas[0], 6554.0 / 65536.0 * 40.0, "a tenth of a line first: {notches}");
                assert!(deltas.iter().any(|delta| *delta > 3.0 * deltas[0] && delta.fract() != 0.0), "then faster: {notches}");
            }
        }
        // The hand on the wheel moves the mouse as it scrolls.
        seen(&page, "events.length = 0").await;
        page.scroll(&mut hands.hand(), schema::Direction::Down, 3).await.unwrap();
        let spots = seen(&page, "[...new Set(events.filter(e => e.kind == 'wheel').map(e => e.x + ',' + e.y))]").await;
        assert!(spots.as_array().unwrap().len() > 1, "{spots}");
    }

    /// A typist's next key often goes down before the last comes up, and
    /// what the field holds in the end is exactly the text, slips and all.
    #[tokio::test]
    async fn keys_roll_over_as_a_typists_and_the_text_typed_is_exact() {
        let html = format!(r#"{RECORDED}<label>About <textarea id=about></textarea></label>"#);
        let Some((_local, page, _profile)) = page_with(&html).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let about = element(&read, "About").reference.clone();
        let text = "then the rest went on to the north";
        let filled = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &about, Some(text)).unwrap()).await.unwrap();
        assert!(matches!(filled, Answer::Filled(ref filled) if filled.done), "{filled:?}");
        assert_eq!(seen(&page, "document.getElementById('about').value").await, text);
        let rolled = seen(
            &page,
            "(() => { const held = new Set(); let rolled = 0; for (const e of events) { if (e.kind == 'keydown') { if (held.size) rolled++; held.add(e.key); } else if (e.kind == 'keyup') held.delete(e.key); } return [rolled, held.size]; })()",
        )
        .await;
        assert!(rolled[0].as_u64().unwrap() >= 3, "rolled over {rolled}");
        assert_eq!(rolled[1], 0, "every key let go: {rolled}");
    }

    /// A scroll starts where the mouse already is when the wheel turns the
    /// page there, as a hand on it does, never from one fixed spot.
    #[tokio::test]
    async fn a_scroll_starts_where_the_mouse_is() {
        let html = format!(r#"{RECORDED}<div style="height:4000px">Long</div>"#);
        let Some((_local, page, _profile)) = page_with(&html).await else { return };
        let mut hands = TestHand::new();
        let view = page.view().await.unwrap();
        for spot in [(0.8, 0.25), (0.2, 0.7)] {
            let to = pace::place(pace::Pointer::HERE, (view.0 * spot.0, view.1 * spot.1), view);
            page.move_to(&mut hands.hand(), to, view, 8.0).await.unwrap();
            seen(&page, "events.length = 0").await;
            page.scroll(&mut hands.hand(), schema::Direction::Down, 1).await.unwrap();
            let first = seen(&page, "(() => { const w = events.find(e => e.kind == 'wheel'); return [w.x, w.y]; })()").await;
            let first = (first[0].as_f64().unwrap(), first[1].as_f64().unwrap());
            assert_eq!(first, (to.0.floor(), to.1.floor()), "the wheel turned where the mouse was, {to:?}");
        }
    }

    /// A slip taken back is made only where words are written: never in a
    /// field for a value, nor one that stops at a length.
    #[tokio::test]
    async fn only_a_field_for_words_takes_a_slip() {
        let html = r#"<label>Post <textarea id=post></textarea></label><label>Search <input id=search type=search></label>
            <label>Email <input id=email type=email></label><label>Code <input id=code autocomplete=one-time-code></label>
            <label>Short <input id=short maxlength=20></label><label>Phone <input id=phone inputmode=tel></label>
            <div id=note contenteditable=true aria-label="Note"></div>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        for (name, prose) in [("Post", true), ("Search", true), ("Note", true), ("Email", false), ("Code", false), ("Short", false), ("Phone", false)] {
            let target = element(&read, name).reference.clone();
            let aimed = page.errand_op(json!({"op": "aim", "target": target})).await.unwrap();
            assert_eq!(aimed["prose"], prose, "{name}: {aimed}");
        }
    }

    /// A mouse reports about every 8 ms however long Chrome takes to answer
    /// each move (about a frame): the moves go out on time, never one each
    /// time Chrome answers the last. Headless, the page sees each as it
    /// comes, not one a frame.
    #[tokio::test]
    async fn the_mouse_reports_at_a_mouses_rate_not_the_pages() {
        let html = r#"<script>window.at = []; addEventListener('pointermove', (e) => at.push(e.timeStamp), true);</script>
            <div style="height:2000px">Far</div>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let mut hands = TestHand::new();
        let view = page.view().await.unwrap();
        for to in [(view.0 - 20.0, view.1 - 20.0), (20.0, 20.0)] {
            page.move_to(&mut hands.hand(), to, view, 8.0).await.unwrap();
        }
        let median = seen(&page, "(() => { const g = at.slice(1).map((t, i) => t - at[i]).filter(g => g < 100).sort((a, b) => a - b); return g[g.length >> 1]; })()").await;
        let count = seen(&page, "at.length").await;
        assert!(median.as_f64().is_some_and(|median| (6.0..11.0).contains(&median)), "median gap {median} ms over {count} moves");
    }

    /// The field loses the keyboard mid-word (the page moves it): typing
    /// stops, says how far it got, and never types again; the other field
    /// gets at most the one key that raced it.
    #[tokio::test]
    async fn typing_stops_when_the_field_loses_the_keyboard() {
        let html = r#"<label>Name <input id=name></label><label>Other <input id=other></label>
            <script>let n = 0; document.getElementById('name').addEventListener('keydown', () => { if (++n == 3) document.getElementById('other').focus(); });</script>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let mut hands = TestHand::new();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let name = element(&read, "Name").reference.clone();
        let refused = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &name, Some("Copium")).unwrap()).await.unwrap_err();
        assert_eq!(refused.0, "interrupted", "{refused:?}");
        // The third keydown (Shift, C, o) moved it: "o" raced, "p" waits.
        assert!(refused.1.contains("after 2 of 6 characters") && refused.1.contains("doesn't type them again"), "{}", refused.1);
        let other = seen(&page, "document.getElementById('other').value").await;
        assert!(other.as_str().unwrap().chars().count() <= 1, "{other}");
    }

    /// Every key keys.rs maps, typed into a field, with Ctrl+A over what it
    /// held: none reaches Chrome's own shortcuts (Fugo 40712, after Shift
    /// and C opened a Mac's settings): the page, its tabs and its window
    /// stay as they were, and the field holds exactly the text.
    #[tokio::test]
    async fn no_key_typed_reaches_the_browsers_own_shortcuts() {
        let Some((_local, page, _profile)) = page_with(r#"<label>Everything <input id=all value="was here"></label>"#).await else { return };
        let mut hands = TestHand::new();
        let targets = |cdp: Arc<Cdp>| async move {
            let listed = cdp.call("Target.getTargets", json!({}), None).await.unwrap();
            // Workers come and go as Chrome's own extensions wake: not a key's doing.
            let mut urls: Vec<String> = listed["targetInfos"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|t| !t["type"].as_str().unwrap().ends_with("worker"))
                .map(|t| format!("{} {}", t["type"].as_str().unwrap(), t["url"].as_str().unwrap()))
                .collect();
            urls.sort();
            urls
        };
        // Chrome 158 preloads its omnibox popup's page a few seconds after it
        // starts, with no input at all (Fugo 41917): waited for before any
        // key, so it's in the targets before as well as after, and anything
        // else new is a key's doing. An older Chrome never shows it.
        let popup = "browser_ui chrome://omnibox-popup.top-chrome/".to_owned();
        for _ in 0..150 {
            if targets(page.cdp().clone()).await.contains(&popup) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let window = |page: &Page| {
            let page = page.cdp().clone();
            async move { page.call("Browser.getWindowForTarget", json!({}), None).await.map(|w| w["bounds"].clone()).ok() }
        };
        let (before, url, bounds) = (targets(page.cdp().clone()).await, page.frame().await.unwrap().url, window(&page).await);
        let every: String = (' '..='~').collect();
        assert_eq!(every.chars().filter(|c| keys::key(&c.to_string()).is_some()).count(), 95, "every printable ASCII has its key");
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let field = element(&read, "Everything").reference.clone();
        let filled = page.act(&mut hands.hand(), &Op::on_element(&read.document, 0, &field, Some(&every)).unwrap()).await.unwrap();
        assert!(matches!(filled, Answer::Filled(schema::Filled { took: true, .. })), "{filled:?}");
        assert_eq!(seen(&page, "document.getElementById('all').value").await, every.as_str());
        assert_eq!(page.frame().await.unwrap().url, url, "the page stayed");
        let after = targets(page.cdp().clone()).await;
        assert_eq!(after, before, "no tab, window or Chrome page opened");
        assert!(after.iter().all(|target| !target.starts_with("page chrome://")), "{after:?}");
        assert_eq!(window(&page).await, bounds, "the window as it was");
    }

    /// Stopped mid-step (the person's Stop or turn): no more input.
    #[tokio::test]
    async fn a_step_stops_at_its_next_event_once_the_errand_may_not_drive() {
        let html = format!("{RECORDED}<label>Name <input id=name></label>");
        let Some((_local, page, _profile)) = page_with(&html).await else { return };
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let name = element(&read, "Name").reference.clone();
        let checks = std::sync::atomic::AtomicUsize::new(0);
        let still = || {
            if checks.fetch_add(1, Ordering::SeqCst) < 20 { Ok(()) } else { Err(("paused".to_owned(), "the person took over".to_owned())) }
        };
        let (person, mut rng, mut pointer) = (pace::Person { typing_wpm: 75.0, reading_wpm: 300.0 }, pace::Rng::seeded(2), None);
        let mut hand = Hand { person: &person, rng: &mut rng, pointer: &mut pointer, still: &still };
        let refused = page.act(&mut hand, &Op::on_element(&read.document, 0, &name, Some("A longer name than twenty checks")).unwrap()).await.unwrap_err();
        assert_eq!(refused.0, "paused", "{refused:?}");
        let after = seen(&page, "events.length").await;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(seen(&page, "events.length").await, after, "nothing more");
        let typed = seen(&page, "document.getElementById('name').value").await;
        assert!(typed.as_str().unwrap().len() < "A longer name than twenty checks".len(), "{typed}");
    }

    /// The wheel never turns over a field or a box that scrolls itself:
    /// with nowhere else on the page, the scroll is refused.
    #[tokio::test]
    async fn the_wheel_turns_only_where_it_changes_nothing_but_the_page() {
        let html = r#"<textarea style="position:fixed;inset:0;width:100%;height:100%"></textarea><div style="height:4000px"></div>"#;
        let Some((_local, page, _profile)) = page_with(html).await else { return };
        let mut hands = TestHand::new();
        let refused = page.scroll(&mut hands.hand(), schema::Direction::Down, 1).await.unwrap_err();
        assert_eq!(refused.0, "unsupported_target", "{refused:?}");
        assert_eq!(seen(&page, "scrollY").await, 0);
    }

    /// In a long reading pause the mouse drifts a little once, now and
    /// then, under a lease of its own; with no place on the page yet, it
    /// stays still.
    #[tokio::test]
    async fn a_reading_pause_now_and_then_drifts_the_mouse_from_where_it_is() {
        let Some((_local, page, _profile)) = page_with(RECORDED).await else { return };
        let left = Duration::from_millis(4500);
        let slow = |seed: u64| pace::drift(&mut pace::Rng::seeded(seed), left).is_some_and(|drift| drift.legs[0].took >= Duration::from_millis(400));
        let seed = (0..).find(|seed| slow(*seed)).unwrap();
        let leased = std::cell::Cell::new(None);
        let moves = || seen(&page, "events.filter(e => e.kind == 'mousemove').length");
        let mut hands = TestHand { rng: pace::Rng::seeded(seed), ..TestHand::new() };
        let lease = |until| {
            leased.set(Some(until));
            Ok(())
        };
        page.reading_pause(&mut hands.hand(), Instant::now() + left, lease).await.unwrap();
        assert_eq!((moves().await, leased.get()), (json!(0), None), "nowhere to drift from");

        let start = (300.0, 200.0);
        let mut hands = TestHand { rng: pace::Rng::seeded(seed), pointer: Some(start), ..TestHand::new() };
        let began = Instant::now();
        page.reading_pause(&mut hands.hand(), began + left, lease).await.unwrap();
        assert!(began.elapsed() >= left);
        assert!(moves().await.as_u64().unwrap() >= 5, "it drifted");
        assert!(leased.get().is_some_and(|until: Duration| until >= DRIFT_SPARE + Duration::from_millis(400)), "{:?}", leased.get());
        let end = hands.pointer.unwrap();
        assert!((end.0 - start.0).hypot(end.1 - start.1) <= 121.0, "{end:?}");
    }

    #[tokio::test]
    async fn a_check_that_the_visitor_is_a_person_is_recognised() {
        let Some((_local, page, _profile)) = page_with("<title>Just a moment...</title><p>Checking your browser</p>").await else { return };
        assert_eq!(page.check().await.as_deref(), Some("cloudflare"));
        let frame = page.frame().await.unwrap();
        let turnstile = r#"<form><iframe src="https://challenges.cloudflare.com/cdn-cgi/challenge-platform/x"></iframe></form>"#;
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": turnstile})).await.unwrap();
        assert_eq!(page.check().await.as_deref(), Some("cloudflare"));
        let challenge = r#"<script src="/cdn-cgi/challenge-platform/h/g/orchestrate/chl_page/v1?ray=1"></script><p>Checking</p>"#;
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": challenge})).await.unwrap();
        assert_eq!(page.check().await.as_deref(), Some("cloudflare"));
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": FORM})).await.unwrap();
        assert_eq!(page.check().await, None);
        // Once it passed, a shop keeps Cloudflare's script and hidden frames
        // on its ordinary pages, a cookie wall over them: no check
        // (Ghiaccio 40233).
        let passed = r#"<script src="/cdn-cgi/challenge-platform/scripts/jsd/main.js"></script>
            <iframe src="https://challenges.cloudflare.com/cdn-cgi/challenge-platform/x" style="display:none"></iframe>
            <iframe src="https://geo.captcha-delivery.com/x" width="0" height="0"></iframe>
            <div role="dialog"><p>We use cookies</p><button>Accept all</button></div>"#;
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": passed})).await.unwrap();
        assert_eq!(page.check().await, None);
    }

    /// #435 W8b (Fugo 40691): recovery codes are withheld whole, text and
    /// all, offered only as a ref; what's inside them isn't offered; and
    /// once withheld they stay withheld, even if the page changes their
    /// words.
    #[tokio::test]
    async fn recovery_codes_are_withheld_from_every_read() {
        let codes = r#"<!doctype html><title>Two-step sign-in</title>
            <h1>Save your backup codes</h1><p>Each works once.</p>
            <div id=codes><ul><li>a8f2-91kd</li><li>c3m9-2wle</li><li>k1vv-o3ds</li></ul>
            <ul><li>7bq1-x0pe</li><li>p0za-77rt</li><li>u8yn-41bc</li></ul><button>Copy u8yn-41bc</button></div>
            <p>Order 1234 shipped on 2026-11-02.</p><button>Continue</button>"#;
        let Some((_local, page, _profile)) = page_with(codes).await else { return };
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let block = element(&read, "recovery codes (withheld)");
        assert_eq!(block.sensitive.as_deref(), Some("recovery codes: the person's (browser_handoff, kind recovery_codes)"));
        let everything = format!("{read:?}");
        for code in ["a8f2-91kd", "7bq1-x0pe", "u8yn-41bc"] {
            assert!(!everything.contains(code), "{code} in {everything}");
        }
        assert!(read.text.contains("Save your backup codes") && read.text.contains("Order 1234"), "{}", read.text);
        assert!(element(&read, "Continue").sensitive.is_none());
        assert!(!read.elements.iter().any(|element| element.name.contains("Copy")), "{:?}", read.elements);
        // Claktory reads them by the ref, as browser_handoff does.
        let (object, _) = page.element(&read.document, &block.reference).await.expect("the block");
        let text = page
            .call("Runtime.callFunctionOn", json!({"objectId": object, "functionDeclaration": "function () { return this.innerText; }", "returnByValue": true}))
            .await
            .unwrap();
        assert!(text["result"]["value"].as_str().unwrap().contains("p0za-77rt"));
        // The page renames its heading: still withheld.
        page.call("Runtime.evaluate", json!({"expression": "document.querySelector('h1').textContent = 'Done'; document.title = 'Done'"})).await.unwrap();
        let Ok(Answer::Page(again)) = page.read(4096).await else { panic!("a page") };
        assert!(!format!("{again:?}").contains("a8f2-91kd"), "{again:?}");
        // An authenticator's setup key (Fugo 42966): an otpauth:// address
        // anywhere, or a typed key on a page about it, is never read nor
        // offered, even as a ref.
        let frame = page.frame().await.unwrap();
        let qr = r#"<title>Authenticator</title><h1>Scan this with your authenticator app</h1>
            <a href="otpauth://totp/Shop:matt?secret=JBSWY3DPEHPK3PXP&issuer=Shop"><img alt="otpauth://totp/Shop:matt?secret=JBSWY3DPEHPK3PXP" src="data:image/png;base64,AAAA"></a>
            <p>otpauth://totp/Shop:matt?secret=JBSWY3DPEHPK3PXP</p><button>Next</button>"#;
        let typed = r#"<title>Authenticator</title><p>Can't scan it? Enter this key instead:</p>
            <p><code>jbsw y3dp ehpk 3pxp</code></p><p>Then type the 6-digit code it shows.</p><button>Verify</button>"#;
        for html in [qr, typed] {
            page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": html})).await.unwrap();
            let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
            let everything = format!("{read:?}").to_lowercase();
            assert!(!everything.contains("jbswy3dp") && !everything.contains("jbsw y3dp") && !everything.contains("otpauth"), "{read:?}");
            assert!(!read.elements.iter().any(|element| element.name.contains("withheld")), "{:?}", read.elements);
            assert!(read.elements.iter().any(|element| element.name == "Next" || element.name == "Verify"), "{:?}", read.elements);
        }
        // Secco 43242: a key drawn a group per element, a key with no
        // digits, a key in a read-only field's value, and a field named by
        // a withheld block: none read nor offered; a sentence of
        // four-letter words on the same page is read.
        let spans = r#"<title>Set up your authenticator</title>
            <p id=k>Your key: <span>JBSW</span><span>Y3DP</span><span>EHPK</span><span>3PXP</span></p>
            <p>Or this one: <b>QWRT XKPL MNBV ZCSD</b></p>
            <input readonly aria-label="Setup key" value="KRSX G5CT MVRX AAAA">
            <input aria-labelledby=k placeholder="Code"><p>Then type this code from your app.</p><button>Verify</button>"#;
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": spans})).await.unwrap();
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        let everything = format!("{read:?}").to_lowercase();
        for part in ["jbsw", "ehpk", "3pxp", "qwrt", "zcsd", "krsx", "setup key"] {
            assert!(!everything.contains(part), "{part} in {read:?}");
        }
        assert!(read.text.contains("this code from your app"), "{}", read.text);
        assert!(read.elements.iter().any(|element| element.name == "Code"), "{:?}", read.elements);
        assert!(read.elements.iter().any(|element| element.name == "Verify"), "{:?}", read.elements);
        // A page about codes too long to scan whole: nothing past the scan
        // is read, and the reader says so.
        let long = "<title>Backup codes</title><h1>Your backup codes</h1><div id=filler></div><ul id=late><li>z9q1-4kfp</li><li>m2xc-81bd</li><li>r5tt-0lqa</li><li>h7wn-3ys2</li></ul>";
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": long})).await.unwrap();
        page.call(
            "Runtime.evaluate",
            json!({"expression": "const f = document.getElementById('filler'); for (let i = 0; i < 6000; i++) { const s = document.createElement('span'); s.textContent = 'word '; f.appendChild(s); }"}),
        )
        .await
        .unwrap();
        let Ok(Answer::Page(long)) = page.read(65536).await else { panic!("a page") };
        assert!(!format!("{long:?}").contains("z9q1"), "{long:?}");
        assert!(long.unsupported.iter().any(|why| why.contains("too long to check")), "{:?}", long.unsupported);
        // Open shadow roots, which an errand reads and the scan doesn't see:
        // one that may hold codes or a key is left out whole, its text and
        // its elements, and the reader says so; another's text is read.
        let shadowed = |html: &str, inside: &str| {
            format!(
                "{{ document.documentElement.innerHTML = {html:?}; document.getElementById('host').attachShadow({{mode: 'open'}}).innerHTML = {inside:?}; }}"
            )
        };
        // A component too long to check whole, its codes past the scan's
        // limit (Fugo 48548): left out, as the page past its cutoff is.
        let long = format!("{}<ul><li>q4ty-8mzx</li><li>b2rk-61dn</li><li>w0pl-3vhc</li><li>e5ga-97sj</li></ul>", "<span>word</span>".repeat(5100));
        let cases = [
            ("<title>Backup codes</title><h1>Save your backup codes</h1><div id=host></div>", "<ul><li>q4ty-8mzx</li><li>b2rk-61dn</li><li>w0pl-3vhc</li><li>e5ga-97sj</li></ul><button>Copy q4ty-8mzx</button>"),
            ("<title>Authenticator</title><p>Can't scan it? Enter this key instead:</p><div id=host></div>", "<code>mfrg gzdf mztw q2lk</code><button>Copy mfrg gzdf mztw q2lk</button>"),
            ("<title>Backup codes</title><h1>Save your backup codes</h1><div id=host></div>", long.as_str()),
        ];
        for (html, inside) in cases {
            let done = page.call("Runtime.evaluate", json!({"expression": shadowed(html, inside)})).await.unwrap();
            assert!(done.get("exceptionDetails").is_none(), "{done}");
            let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
            assert_eq!(read.title, html[7..html.find("</title>").unwrap()]);
            let everything = format!("{read:?}").to_lowercase();
            for part in ["q4ty", "e5ga", "mfrg", "q2lk", "copy"] {
                assert!(!everything.contains(part), "{part} in {read:?}");
            }
            assert!(read.unsupported.iter().any(|why| why.contains("inside a component")), "{:?}", read.unsupported);
        }
        let shop = shadowed("<title>Kettles</title><h1>Kettles</h1><div id=host></div>", "<p>Free delivery over 40 pounds</p><button>Add to basket</button>");
        let done = page.call("Runtime.evaluate", json!({"expression": shop})).await.unwrap();
        assert!(done.get("exceptionDetails").is_none(), "{done}");
        let Ok(Answer::Page(read)) = page.read(4096).await else { panic!("a page") };
        assert!(read.text.contains("Free delivery"), "{read:?}");
        assert!(read.elements.iter().any(|element| element.name == "Add to basket"), "{:?}", read.elements);
        assert!(!read.unsupported.iter().any(|why| why.contains("inside a component")), "{:?}", read.unsupported);
        // An ordinary page with numbers isn't touched.
        let orders = "<title>Orders</title><p>Orders 1001 1002 1003 1004 1005 shipped.</p>";
        page.call("Page.setDocumentContent", json!({"frameId": frame.id, "html": orders})).await.unwrap();
        let Ok(Answer::Page(plain)) = page.read(4096).await else { panic!("a page") };
        assert!(plain.text.contains("1004") && plain.elements.is_empty(), "{plain:?}");
    }

    #[test]
    fn the_reader_is_included_whole() {
        let source = source();
        assert!(source.contains("chrome.runtime.onMessage.addListener"));
        assert!(source.contains("__claktoryReader"));
    }

    #[test]
    fn the_errand_reader_is_built_in_errand_mode_and_the_extension_is_not() {
        assert_eq!(CONTENT.matches(EXTENSION_MODE).count(), 1);
        assert!(!CONTENT.contains(ERRAND_MODE));
        let source = source();
        assert_eq!(source.matches(ERRAND_MODE).count(), 1);
        assert!(!source.contains(EXTENSION_MODE));
    }
}
