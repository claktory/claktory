//! Accounts an agent makes on a site (`browser_sign_up`), on the site's
//! own signup form: the person approves it once on a login card, which
//! says the vault makes the password; the vault makes it and saves it as
//! the site's login (bound to the origin Chrome reported, fill-only for
//! the agent) before anything is typed; then Claktory types the email or
//! username, the password and its confirmation with the browser's keys,
//! ticks the site's terms box if the agent names one (approving the signup
//! accepts the site's terms), sends the form and says what the site
//! showed. From then on `browser_sign_in` signs in there with that login,
//! asking no one. The agent never sees the password.

use std::sync::Arc;

use factory_protocol::v1::{SecretLoginOutcome, SecretRequestState};
use serde_json::Value;

use super::{Field, Form, LoginField, Seen, Settled, Typing, log, login_fields, refused, said, settle, type_fields};
use crate::errands::reader::Page;
use crate::factory::Factory;
use crate::vault::requests::{MOST_CARDLESS_SIGNUPS, MakeRefused};
use crate::vault::sites::Fillable;

/// The tool that makes an account (the Browser extension's).
pub(crate) const SIGN_UP_TOOL: &str = "browser_sign_up";

/// A browser_sign_up call: the form's fields (refs of the page's document,
/// as the agent read them), and, for the request, the email or username,
/// what the site's passwords may be, and why.
pub(crate) struct SignUp {
    pub username: Option<String>,
    pub password: String,
    pub confirm: Option<String>,
    pub agree: Option<String>,
    pub name: Option<String>,
    pub rules: Option<crate::vault::generate::Password>,
    pub reason: String,
}

/// Whether the field (in the reader's world) asks for an email address.
const EMAIL_FIELD: &str = r#"function () {
  const tokens = (this.getAttribute('autocomplete') || '').toLowerCase().split(/\s+/);
  return (this.type || '').toLowerCase() === 'email' || tokens.includes('email');
}"#;

/// Whether the box (in the reader's world) is ticked.
const TICKED: &str = r#"function () {
  return this instanceof HTMLInputElement ? this.checked : this.getAttribute('aria-checked') === 'true';
}"#;

/// Why a box the agent named as a signup's terms isn't ticked by the
/// signup: it isn't an agreement to the site's terms, it binds the person
/// as a payment does (`reader::binds`), which stays theirs, or it agrees to
/// more than the signup needs (marketing), which the person didn't ask
/// for. None when it's the signup's to tick. A heuristic over words,
/// erring toward the person.
fn agreement_refusal(words: &str) -> Option<&'static str> {
    let words = words.to_lowercase();
    let has = |list: &[&str]| list.iter().any(|word| words.contains(word));
    if super::super::reader::binds(&words) {
        return Some("this box agrees to pay, to sign or to a debit, which is the person's to accept (browser_handoff, kind agreement)");
    }
    if has(&["marketing", "newsletter", "promotion", "offers", "advertis", "partners", "third part", "keep me", "product updates", "analytics", "tracking"]) {
        return Some(
            "this box agrees to more than the site's terms (newsletters, marketing, tracking or sharing your data), so the signup doesn't tick it: leave it off unless the person explicitly asked for it",
        );
    }
    if !super::super::reader::agreement(&words) || !has(&["terms", "conditions", "agreement", "policy", "policies", "privacy", "eula"]) {
        return Some("agree takes only the box that accepts the site's terms; any other box is yours to tick with browser_act");
    }
    None
}

/// browser_sign_up: makes `agent` an account on `page`'s site. The caller
/// holds the lane and the input lease.
///
/// - **First:** the same page and field checks as a sign-in's; never at
///   an identity provider (Google, Apple, Microsoft), whose accounts are
///   the person's. With no login for the origin, the person is asked
///   once, on a login card marked as a signup (the agent's email or
///   username, which they may change, and what the password may be);
///   while it waits, nothing is typed, and a new email or username or new
///   password rules change that request.
/// - **Approved:** the login is saved; the next call types it (`send`).
/// - **Or:** the agent holds a login for the origin that no signup made,
///   or one whose account is made: it signs in with browser_sign_in.
pub(crate) async fn sign_up(
    factory: &Arc<Factory>,
    agent: &str,
    page: &Arc<Page>,
    hand: &mut super::super::reader::Hand<'_>,
    document: &str,
    asked: &SignUp,
) -> Result<(String, Value), String> {
    let target = |field: &Option<String>| field.as_deref().map(str::trim).filter(|target| !target.is_empty()).map(str::to_owned);
    let (username, confirm, agree) = (target(&asked.username), target(&asked.confirm), target(&asked.agree));
    let password = asked.password.trim();
    if password.is_empty() {
        return Err(said(refused("invalid_arguments", "name the new password field, as browser_read gave it")));
    }
    let wanted = [(username.as_deref(), Field::Username), (Some(password), Field::Password), (confirm.as_deref(), Field::Password)];
    let (top, origin, fields) = login_fields(page, hand, document, &wanted).await?;
    if let Some(provider) = super::provider(&origin) {
        return Err(said(refused("sensitive_action", format!("an account at {provider} is the person's to make, never an agent's"))));
    }
    let site = crate::vault::logins::site_of(&origin);
    let the_person = factory.lock().config.person().to_owned();
    let latest = factory.vault.login_request(agent, &origin).map_err(|error| error.to_string())?;
    if let Some(waiting) = latest.as_ref().filter(|found| found.state() == SecretRequestState::Pending) {
        if !waiting.signup {
            return Ok((
                format!(
                    "Your sign-in to {site} waits for {the_person} on request {}: make no account there while it waits. You're told when it's in: then sign in with {}.",
                    waiting.id,
                    super::SIGN_IN_TOOL
                ),
                Value::Null,
            ));
        }
        let name = asked.name.as_deref().map(str::trim).filter(|name| !name.is_empty() && *name != waiting.signup_username);
        if name.is_none() && asked.rules.is_none() {
            return Ok((
                format!(
                    "Your account on {site} waits for {the_person} on request {}. You're told when it's approved: then call {SIGN_UP_TOOL} again on the signup form.",
                    waiting.id
                ),
                Value::Null,
            ));
        }
        let changed = factory.vault.change_signup(&waiting.id, name, asked.rules.as_ref()).map_err(|error| error.to_string())?;
        factory.vault_changed();
        crate::vault::requests::show_everywhere(factory, changed);
        return Ok((
            format!(
                "Changed your request to make an account on {site} ({}): {the_person} sees it as it is now. You're told when it's approved: then call {SIGN_UP_TOOL} again on the signup form.",
                waiting.id
            ),
            Value::Null,
        ));
    }
    let login = factory.vault.login_for(agent, &origin)?;
    let approved = latest.filter(|card| {
        card.signup && card.state() == SecretRequestState::Granted && login.as_ref().is_some_and(|login| login.id == card.given_secret_id)
    });
    match (approved, login) {
        (Some(card), Some(login)) => match card.login_outcome() {
            SecretLoginOutcome::SignedIn => {
                Ok((format!("Your account on {site} is made already ({}): sign in with {}.", login.name, super::SIGN_IN_TOOL), Value::Null))
            }
            SecretLoginOutcome::CodeNext => Ok((
                format!(
                    "Your signup on {site} was sent, and the site asked for a code next: read the page and go on from there; sign in with {} later.",
                    super::SIGN_IN_TOOL
                ),
                Value::Null,
            )),
            SecretLoginOutcome::Refused if made_without_card(factory, agent, &card.id) => {
                // The site turned the last try down: the same login takes a
                // new email or username, or a new password, at once.
                let name = asked.name.as_deref().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(&card.signup_username);
                let email = asks_email(&fields, &Typing { page, top: &top, origin: &origin }, name).await?;
                if let Some(why) = person_needed(factory, agent, name, email) {
                    return Err(format!("{why}: make it again with a username, or with an email {the_person} gave you."));
                }
                let signup = crate::vault::asks::Signup { username: name.to_owned(), email };
                let rules = asked.rules.clone().unwrap_or_default();
                let again = crate::vault::requests::make_signup(factory, agent, &origin, &asked.reason, signup, &rules).map_err(|refused| match refused {
                    MakeRefused::Cap => format!("Claktory made {MOST_CARDLESS_SIGNUPS} accounts for you today without asking"),
                    MakeRefused::Refused(why) => why,
                })?;
                let login = factory.vault.login_for(agent, &origin)?.ok_or_else(|| format!("Your login for {site} isn't in the vault any more."))?;
                send(factory, agent, page, hand, (&top, &origin), &fields, &login, &again.id, document, agree.as_deref()).await
            }
            _ => {
                let card_id = card.id.clone();
                send(factory, agent, page, hand, (&top, &origin), &fields, &login, &card_id, document, agree.as_deref()).await
            }
        },
        (None, Some(login)) => Ok((
            format!(
                "You have a login for {site} already ({}): sign in with {} instead. If the site has no account for it, say so in your reply.",
                login.name,
                super::SIGN_IN_TOOL
            ),
            Value::Null,
        )),
        (_, None) => {
            let theirs = signup_email(factory);
            let Some(name) = asked.name.as_deref().map(str::trim).filter(|name| !name.is_empty()).or(Some(theirs.as_str()).filter(|theirs| !theirs.is_empty()))
            else {
                return Err(format!("name: the email or username to make the account with; {the_person} has no email for sign-ups to use instead."));
            };
            let email = asks_email(&fields, &Typing { page, top: &top, origin: &origin }, name).await?;
            let signup = crate::vault::asks::Signup { username: name.to_owned(), email };
            let rules = asked.rules.clone().unwrap_or_default();
            let why = match person_needed(factory, agent, name, email) {
                Some(why) => why,
                None => match crate::vault::requests::make_signup(factory, agent, &origin, &asked.reason, signup.clone(), &rules) {
                    Ok(made) => {
                        let login =
                            factory.vault.login_for(agent, &origin)?.ok_or_else(|| format!("Your login for {site} isn't in the vault any more."))?;
                        let (said, details) =
                            send(factory, agent, page, hand, (&top, &origin), &fields, &login, &made.id, document, agree.as_deref()).await?;
                        return Ok((
                            format!(
                                "The vault made your login for {site} as {}, with no request to {the_person}, who sees the account in their History afterwards. {said}",
                                made.signup_username
                            ),
                            details,
                        ));
                    }
                    Err(MakeRefused::Cap) => format!("Claktory made {MOST_CARDLESS_SIGNUPS} accounts for you today without asking"),
                    Err(MakeRefused::Refused(why)) => why,
                },
            };
            let (request, _) = factory
                .vault
                .ask_signup(agent, &factory.agent_name(agent), &origin, &asked.reason, signup, &asked.rules.clone().unwrap_or_default())
                .map_err(|error| error.to_string())?;
            factory.vault_changed();
            let said = format!(
                "{why}, so Claktory asked {the_person} to make your account on {site} as {}: they may change the email or username. Once they approve, the vault makes the password and saves it as your login for {site}; you're told, and then you call {SIGN_UP_TOOL} again on this form. You never see the password: Claktory types it.",
                request.signup_username
            );
            Ok((said, crate::vault::asks::details(&request)))
        }
    }
}

/// Whether the account's name is an email address: the page's field asks
/// for one, or, with no field named, the name has an address's shape.
async fn asks_email(fields: &[LoginField], typing: &Typing<'_>, name: &str) -> Result<bool, String> {
    Ok(match fields.iter().find(|field| field.field == Field::Username) {
        Some(field) => typing.on(&field.object, EMAIL_FIELD, Vec::new()).await.map_err(said)? == true,
        None => looks_like_an_email(name),
    })
}

/// Why the person makes this account's choice on a card rather than
/// Claktory making it at once, None when they needn't: an email address
/// that didn't come from the person: neither their email for
/// sign-ups (their Claktory account's when they chose none) nor one they
/// wrote to the agent themselves. Where an account's password can be
/// reset to is who owns it, so a page never chooses it; a username that
/// isn't an email recovers nothing.
fn person_needed(factory: &Arc<Factory>, agent: &str, name: &str, email: bool) -> Option<String> {
    if !email && !looks_like_an_email(name) {
        return None;
    }
    let theirs = signup_email(factory);
    if !theirs.is_empty() && theirs.eq_ignore_ascii_case(name) {
        return None;
    }
    let person = factory.lock().config.person().to_owned();
    if persons_words(factory, agent).iter().any(|words| says_address(words, name)) {
        return None;
    }
    Some(format!("{name} isn't {person}'s email for sign-ups or one they wrote to you"))
}

/// The person's email for sign-ups: the one they chose, else their
/// Claktory account's; empty when there's neither.
fn signup_email(factory: &Arc<Factory>) -> String {
    let (chosen, account) = {
        let inner = factory.lock();
        (inner.config.signup_email(""), inner.config.account.clone())
    };
    if !chosen.is_empty() {
        return chosen;
    }
    factory.account.signed_in_as(&account).map(|(_, email, _)| email.trim().to_owned()).unwrap_or_default()
}

/// What the person wrote to `agent` themselves, in its conversation as
/// loaded: their messages from a device (never one Claktory delivered for
/// them, such as an approved proposal), what they typed and said.
fn persons_words(factory: &Arc<Factory>, agent: &str) -> Vec<String> {
    let inner = factory.lock();
    let Some(transcript) = inner.agents.get(agent).and_then(|runtime| runtime.transcript.as_ref()) else { return Vec::new() };
    transcript
        .in_memory()
        .filter_map(|entry| match &entry.kind {
            Some(factory_protocol::v1::entry::Kind::User(user)) if user.sent_from.is_some() => {
                Some(if user.typed.is_empty() { user.text.clone() } else { format!("{}\n{}", user.typed, user.heard) })
            }
            _ => None,
        })
        .collect()
}

/// Whether `words` hold `address` whole, case aside.
fn says_address(words: &str, address: &str) -> bool {
    words
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | '`' | '*'))
        .map(|token| token.trim_end_matches(['.', ':', '!', '?']))
        .any(|token| token.eq_ignore_ascii_case(address))
}

/// Whether request `id` is a signup Claktory made `agent` without a card.
fn made_without_card(factory: &Arc<Factory>, agent: &str, id: &str) -> bool {
    factory.vault.cardless_signups(Some(agent)).is_ok_and(|made| made.iter().any(|(request, _)| request.id == id))
}

/// An address someone@somewhere.tld, as far as its shape says.
fn looks_like_an_email(name: &str) -> bool {
    name.split_once('@')
        .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.'))
}

/// Sends the approved signup `card`: ticks `agree` (a ref of `document`)
/// if named, types `login` into `fields`, sends the form and reads what
/// the site shows; the card and the log say how it went.
#[allow(clippy::too_many_arguments)]
async fn send(
    factory: &Arc<Factory>,
    agent: &str,
    page: &Arc<Page>,
    hand: &mut super::super::reader::Hand<'_>,
    (top, origin): (&super::super::reader::Frame, &str),
    fields: &[LoginField],
    login: &Fillable,
    card: &str,
    document: &str,
    agree: Option<&str>,
) -> Result<(String, Value), String> {
    let site = crate::vault::logins::site_of(origin);
    let (person, the_person) = {
        let inner = factory.lock();
        (inner.config.person_capitalized().to_owned(), inner.config.person().to_owned())
    };
    for field in fields {
        if super::value_for(login, field.field).is_none_or(|value| value.value.is_empty()) {
            return Err(format!("{} has no {}, so it can't fill this field.", login.name, field.field.word()));
        }
    }
    let outcome = |outcome: SecretLoginOutcome| match factory.vault.set_login_outcome(card, outcome) {
        Ok(now) => crate::vault::requests::show_everywhere(factory, now),
        Err(error) => tracing::warn!(%error, "a signup card's outcome wasn't kept"),
    };
    let errand = factory.driving(agent).map(|errand| errand.id).unwrap_or_default();
    let entry = |action: String, outcome: String, target: String| log::Entry {
        errand: errand.clone(),
        agent: agent.to_owned(),
        origin: origin.to_owned(),
        action,
        outcome,
        target,
        ..Default::default()
    };
    let typing = Typing { page, top, origin };
    // The site's terms, accepted by the signup the person approved: only
    // the box the agent named, only one that says it accepts the site's
    // terms and nothing more, ticked before anything is typed.
    let ticked = match agree {
        None => false,
        Some(target) => {
            let words = tick(page, hand, &typing, document, target).await?;
            log::write(
                factory,
                &log::Entry { agreement: true, ..entry(format!("Agreement ticked on {origin}"), String::new(), words) },
            );
            true
        }
    };
    let before = type_fields(factory, agent, &errand, &typing, hand, fields, login).await?;
    let Some(password_field) = fields.iter().rev().find(|field| field.field == Field::Password) else {
        return Err(said(refused("invalid_arguments", "name the new password field, as browser_read gave it")));
    };
    let password = super::value_for(login, Field::Password).map(|value| value.value.as_str()).unwrap_or_default();
    let (seen, now) = settle(page, hand, &typing, &password_field.object, password, &before, Form::SignUp).await.map_err(said)?;
    let address = url::Url::parse(&now.url)
        .map(|url| format!("{}{}", url.origin().ascii_serialization(), super::super::fence::path_of(&url)))
        .unwrap_or_default();
    let agreed = if ticked { " Claktory ticked the terms box you named, as the signup accepts the site's terms." } else { "" };
    let logged = |outcome: String| log::write(factory, &entry(format!("Signed up with {}", login.name), outcome, String::new()));
    let told = match seen {
        Seen::Settled(Settled::SignedIn) => {
            outcome(SecretLoginOutcome::SignedIn);
            logged(String::new());
            format!(
                "Made your account on {site}: it left its signup page for {address}.{agreed} Read the page to go on. From now on {} signs you in there with {}, asking no one.",
                super::SIGN_IN_TOOL,
                login.name
            )
        }
        Seen::Settled(Settled::CodeNext) => {
            outcome(SecretLoginOutcome::CodeNext);
            logged("it asks for a code next".to_owned());
            format!(
                "Sent your signup on {site}.{agreed} It asks for a code next: if the site sent it to your own email, read it there and type it into the field; one sent to {the_person}'s phone or email is theirs (browser_handoff, kind code)."
            )
        }
        Seen::Settled(Settled::Refused) => {
            outcome(SecretLoginOutcome::Refused);
            logged("the site didn't accept it".to_owned());
            format!(
                "{site} showed its signup form again with an error.{agreed} Take a browser_screenshot to see what it says. {person} is asked again on the same request, where they may change the email or username; if the password was the problem, call {SIGN_UP_TOOL} with password_rules the site takes, which changes that request. Nothing more is sent until they approve it again."
            )
        }
        Seen::Check(who) => {
            outcome(SecretLoginOutcome::Unspecified);
            logged(format!("a check that you're a person ({who})"));
            format!(
                "Sent your signup on {site}, and the site shows a check that you're a person.{agreed} Your account isn't made yet: get past the check yourself (browser_screenshot shows it; act on it as a person would), then read the page."
            )
        }
        Seen::Settled(Settled::Form) => {
            outcome(SecretLoginOutcome::Unspecified);
            logged("still on the signup page".to_owned());
            format!(
                "No account yet: {site} still shows its signup form at {address}, with no error Claktory recognized.{agreed} Take a browser_screenshot to see what it says (a field it still wants, a check that you're a person, or something else); once it's ready, call {SIGN_UP_TOOL} again to send it. Don't say the account is made."
            )
        }
        Seen::Settled(Settled::Unsure(path) | Settled::Asks(path)) => {
            outcome(SecretLoginOutcome::Unspecified);
            logged(format!("the site asks for more at {path}"));
            format!(
                "Sent your signup on {site}; it went to {address}, which asks for something more (often to confirm your email address).{agreed} Read the page to see what it asks, and go on from there; don't say the account is made until the site says so."
            )
        }
    };
    Ok((told, Value::Null))
}

/// Ticks the box `target` of `document` for a signup, as a person ticks
/// it (the mouse onto it, pressed), if it's the page's own, isn't ticked
/// yet, and says it accepts the site's terms and nothing more
/// (`agreement_refusal`): its words, for the log.
async fn tick(
    page: &Arc<Page>,
    hand: &mut super::super::reader::Hand<'_>,
    typing: &Typing<'_>,
    document: &str,
    target: &str,
) -> Result<String, String> {
    let (object, frame) = match page.element(document, target).await {
        Ok(found) => found,
        Err(_) if page.in_a_frame(target) => {
            return Err(said(refused("unsupported_target", "Claktory ticks only the page's own box, never one in a frame")));
        }
        Err(why) => return Err(said(why)),
    };
    if frame.id != typing.top.id || frame.loader != typing.top.loader {
        return Err(said(refused("stale_document", "the page changed: read it again")));
    }
    if typing.on(&object, super::super::code::BOX, Vec::new()).await.map_err(said)? != true {
        return Err(said(refused("unsupported_target", "agree takes a box that isn't ticked yet (a checkbox or a switch)")));
    }
    let words = typing.on(&object, &super::super::code::box_words(), Vec::new()).await.map_err(said)?;
    let words = super::super::handoff::plain_line(words.as_str().unwrap_or_default(), super::super::code::WORDS_MAX);
    if let Some(why) = agreement_refusal(&words) {
        return Err(said(refused("sensitive_action", why)));
    }
    if typing.press_on(hand, &object, "box").await.is_err() || typing.on(&object, TICKED, Vec::new()).await.map_err(said)? != true {
        // Drawn through its label, the box itself hidden: ticked as the
        // person's agreement card ticks it.
        if typing.on(&object, super::super::code::TICK, Vec::new()).await.map_err(said)? != true {
            return Err(said(refused("interrupted", "the page didn't keep the box ticked, so nothing was sent")));
        }
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signup_ticks_only_a_box_that_accepts_the_sites_terms_and_nothing_more() {
        for words in [
            "I agree to the Terms of Service and Privacy Policy",
            "I accept the terms and conditions",
            "By signing up, I agree to the User Agreement",
        ] {
            assert_eq!(agreement_refusal(words), None, "{words}");
        }
        for words in [
            "Remember me",
            "I agree to receive marketing emails and the Terms",
            "I agree to the Terms and to be charged $9.99 a month after my trial",
            "I accept the subscription terms",
            "I consent to processing of my data",
            "J'accepte les conditions générales et l'abonnement mensuel",
            "I agree to the Terms and to share my data with partners",
            "I accept the Terms. Keep me updated about new features",
            "I agree to the Terms and to analytics and tracking cookies",
            "I agree to the Terms and to use my electronic signature",
            "I accept the Terms and authorize a direct debit",
        ] {
            assert!(agreement_refusal(words).is_some(), "{words}");
        }
    }

    #[test]
    fn an_address_the_person_wrote_counts_only_whole() {
        assert!(says_address("Use Ana@Mail.example for it.", "ana@mail.example"));
        assert!(says_address("sign up as (ana@mail.example), please", "ana@mail.example"));
        assert!(!says_address("use ana@mail.example.org", "ana@mail.example"));
        assert!(!says_address("xana@mail.example", "ana@mail.example"));
        assert!(!says_address("ana at mail.example", "ana@mail.example"));
    }

    #[test]
    fn a_name_without_a_field_is_an_email_only_by_its_shape() {
        assert!(looks_like_an_email("runner@mail.example"));
        assert!(!looks_like_an_email("runner"));
        assert!(!looks_like_an_email("@mail.example"));
        assert!(!looks_like_an_email("runner@localhost"));
    }
}
