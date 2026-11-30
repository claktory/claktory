//! Rivet's cards for the apps installed in this Claktory:
//! installing or updating one, undoing a change to what one reads or who
//! uses it, and giving one its secret: a secret already in the vault, or one
//! the person types on the card. Each is asked by a tool of the App grants
//! extension (`crate::extensions::app_grants`), only Rivet's; only the
//! person's approval does anything, and it does exactly what the card
//! showed, checked again then:
//!
//! - An install is bound to the file (its SHA-256, so its publisher's key
//!   and everything it asks for), where it came from, the version installed
//!   when it was asked, and the card as shown (`Install::digest`). Approved,
//!   the file is read again and its review made again; anything different
//!   installs nothing. Installing gives the app nothing (no data, no agent),
//!   as the person's own install doesn't.
//! - A secret is bound to the app as installed (its SHA-256) and the sites
//!   it can reach, which the card names as where the value can go. A vault
//!   secret is given to the app, never copied or read; a typed one goes
//!   from the person's field into the vault (`set_entered`), never held for
//!   Undo, kept in the card or shown to an agent.
//! - Undo is the person's own (`crate::apps::changes::undo`).

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use factory_protocol::v1;
use prost::Message;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::factory::Factory;

/// An app to install or update, as its card showed it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Install {
    /// The file on this Claktory's computer, absolute; '' for one of the
    /// release's own.
    pub path: String,
    /// One of the release's own apps, by id; '' for a file.
    pub bundled: String,
    /// A GitHub release's link, its file downloaded and kept when it
    /// was asked (`crate::apps::link::stage`) and installed from there,
    /// never downloaded again; '' for a file or one of the release's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub link: String,
    /// The file's SHA-256, hex.
    pub sha256: String,
    pub id: String,
    pub version: String,
    /// The SHA-256 of the version installed when it was asked; '' when none
    /// was.
    pub installed: String,
    /// The card as shown: v1::AppInstallProposal, protobuf, base64.
    pub card: String,
    /// Binds all of the above (`Install::bound`).
    pub digest: String,
}

impl Install {
    /// What an approval binds to, hex SHA-256.
    pub(crate) fn bound(&self) -> String {
        let bound = serde_json::json!({
            "v": 1,
            "path": self.path,
            "bundled": self.bundled,
            "link": self.link,
            "sha256": self.sha256,
            "id": self.id,
            "version": self.version,
            "installed": self.installed,
            "card": self.card,
        });
        crate::encoding::hex(&Sha256::digest(bound.to_string().as_bytes()))
    }

    /// The card it shows.
    pub(crate) fn proposal(&self) -> Option<v1::AppInstallProposal> {
        let bytes = STANDARD.decode(&self.card).ok()?;
        v1::AppInstallProposal::decode(bytes.as_slice()).ok()
    }
}

/// An app's secret, given from the vault or typed by the person, as its
/// card showed it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Secret {
    pub app: String,
    /// The manifest's name for it.
    pub name: String,
    /// The app as installed when it was asked: its SHA-256, and the sites it
    /// can reach, which the card said the value can go to.
    pub sha256: String,
    pub hosts: Vec<String>,
    /// A vault secret to give it: its id and name then. None: the person
    /// types it on the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<VaultSecret>,
    /// Typed on the card: the card as shown (v1::AppSecretEntry,
    /// protobuf, base64); '' for a vault secret.
    #[serde(default)]
    pub card: String,
}

impl Secret {
    /// The entry card it shows, when it's typed on the card.
    pub(crate) fn entry(&self) -> Option<v1::AppSecretEntry> {
        if self.vault.is_some() || self.card.is_empty() {
            return None;
        }
        let bytes = STANDARD.decode(&self.card).ok()?;
        v1::AppSecretEntry::decode(bytes.as_slice()).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct VaultSecret {
    pub id: String,
    pub name: String,
}

/// Where an app is read from: a file, one of the release's own, or a
/// GitHub release's link.
#[derive(Clone, Copy, Debug)]
pub(crate) struct From<'a> {
    pub path: &'a str,
    pub bundled: &'a str,
    pub link: &'a str,
}

impl Install {
    pub(crate) fn from(&self) -> From<'_> {
        From { path: &self.path, bundled: &self.bundled, link: &self.link }
    }
}

/// Reading the app as Marketplace → Apps does before installing (no
/// approve): its review, or why not. A link's release is downloaded and
/// kept (`crate::apps::link::stage`); with `sha256`, the file kept by it is
/// reviewed instead, never downloaded again.
pub(crate) async fn review(factory: &Arc<Factory>, from: From<'_>, sha256: &str) -> Result<v1::AppPermissions, String> {
    let request = v1::InstallLocalApp {
        path: from.path.to_owned(),
        bundled: from.bundled.to_owned(),
        link: from.link.to_owned(),
        sha256: if from.link.is_empty() { String::new() } else { sha256.to_owned() },
        ..Default::default()
    };
    match factory.install_local_app(&request).await {
        Ok(Some(permissions)) => Ok(permissions),
        Ok(None) => Err("Claktory couldn't read this app.".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

/// The installed app's SHA-256, '' when it isn't installed.
pub(crate) fn installed_sha(factory: &Factory, id: &str) -> String {
    factory.lock().config.apps.iter().find(|app| app.id == id).map(|app| app.sha256.clone()).unwrap_or_default()
}

/// Where it comes from, for the person.
pub(crate) fn source_words(from: From<'_>, permissions: &v1::AppPermissions) -> String {
    if !from.link.is_empty() {
        return match &permissions.origin {
            Some(origin) => format!("its GitHub release {} in {}", origin.tag, origin.repository),
            None => "a GitHub release".to_owned(),
        };
    }
    if from.path.is_empty() { "Claktory's own apps, in this release".to_owned() } else { format!("the file {}", from.path) }
}

/// The install card for `permissions`, read from `from`.
pub(crate) fn install(factory: &Factory, from: From<'_>, permissions: v1::AppPermissions) -> Install {
    let installed = installed_sha(factory, &permissions.id);
    let card = v1::AppInstallProposal {
        update: !permissions.installed_version.is_empty(),
        source: source_words(from, &permissions),
        permissions: Some(permissions.clone()),
    };
    let mut install = Install {
        path: from.path.to_owned(),
        bundled: from.bundled.to_owned(),
        link: from.link.to_owned(),
        sha256: permissions.sha256,
        id: permissions.id,
        version: permissions.version,
        installed,
        card: STANDARD.encode(card.encode_to_vec()),
        digest: String::new(),
    };
    install.digest = install.bound();
    install
}

/// Whether the install is still the one the card showed: the same file,
/// read and reviewed again, from the same place, over the same version.
pub(crate) async fn check_install(factory: &Arc<Factory>, asked: &Install) -> Result<(), String> {
    if asked.digest != asked.bound() {
        return Err("This request can't be read as it was asked: dismiss it.".to_owned());
    }
    let permissions = review(factory, asked.from(), &asked.sha256).await.map_err(|why| format!("{why} Nothing was installed."))?;
    if permissions.sha256 != asked.sha256 {
        return Err(format!(
            "{}'s file changed after this was asked, so nothing was installed. Ask Rivet for a new request.",
            name_of(asked)
        ));
    }
    if installed_sha(factory, &asked.id) != asked.installed {
        return Err(format!(
            "{} was installed, updated or uninstalled after this was asked, so nothing was done. Ask Rivet for a new request.",
            name_of(asked)
        ));
    }
    if install(factory, asked.from(), permissions).digest != asked.digest {
        return Err(format!(
            "What {} can reach reads differently now from what this request showed, so nothing was installed. Ask Rivet for a new request.",
            name_of(asked)
        ));
    }
    Ok(())
}

fn name_of(asked: &Install) -> String {
    asked.proposal().and_then(|card| card.permissions).map_or_else(|| asked.id.clone(), |permissions| permissions.name)
}

/// Installs it, checked again first.
pub(crate) async fn apply_install(factory: &Arc<Factory>, asked: &Install) -> Result<String, String> {
    check_install(factory, asked).await?;
    let request = v1::InstallLocalApp {
        path: asked.path.clone(),
        bundled: asked.bundled.clone(),
        link: asked.link.clone(),
        approve: true,
        sha256: asked.sha256.clone(),
        ..Default::default()
    };
    factory.install_local_app(&request).await.map_err(|error| format!("{error} Nothing was installed."))?;
    let name = name_of(asked);
    Ok(if asked.installed.is_empty() {
        format!(
            "{name} {} is installed and starting. It has nothing to read and no agent uses it: give it what the work needs with apps_set_access.",
            asked.version
        )
    } else {
        format!("{name} is updated to {}. What it reads and which agents use it stay as they were.", asked.version)
    })
}

/// The person dismissed the card: a release's file kept for it goes.
pub(crate) fn dismissed_install(factory: &Factory, asked: &Install) {
    if !asked.link.is_empty() {
        let _ = crate::apps::link::forget(factory, &asked.sha256);
    }
}

/// An undo still to make: the change exists, isn't undone, and the app
/// wasn't installed again since.
pub(crate) fn check_undo(factory: &Factory, change: i64) -> Result<crate::apps::changes::Change, String> {
    let found =
        crate::apps::changes::find(factory, change).ok_or_else(|| "That change can't be found: dismiss this request.".to_owned())?;
    if found.undone_by.is_some() {
        return Err("That change was undone already: dismiss this request.".to_owned());
    }
    let installed = factory.lock().config.apps.iter().any(|app| app.id == found.app && app.installed_ms <= found.at);
    if !installed {
        return Err(format!("{} was uninstalled since, so there's nothing to undo: dismiss this request.", found.labels.app));
    }
    Ok(found)
}

/// Undoes it as the person's Undo does.
pub(crate) async fn apply_undo(factory: &Arc<Factory>, change: i64) -> Result<String, String> {
    check_undo(factory, change)?;
    let undone = crate::apps::changes::undo(factory, &v1::UndoAppAccessChange { change_id: change.to_string() })
        .await
        .map_err(|error| error.to_string())?;
    let mut said = if undone.change_id.is_empty() {
        "Nothing was left to undo.".to_owned()
    } else {
        format!("Undone, as change {}.", undone.change_id)
    };
    for kept in &undone.kept {
        said.push(' ');
        said.push_str(kept);
    }
    Ok(said)
}

/// The app's sites, its manifest's SHA-256 and name, as installed now.
pub(crate) fn app_now(factory: &Factory, app: &str) -> Option<(String, Vec<String>, Arc<crate::apps::bundle::Manifest>)> {
    let sha = factory.lock().config.apps.iter().find(|installed| installed.id == app).map(|installed| installed.sha256.clone())?;
    let manifest = factory.apps.manifest(app)?;
    Some((sha, manifest.hosts.clone(), manifest))
}

/// "Telegram can send it to: api.telegram.org." or "Telegram can't reach
/// the internet."
pub(crate) fn where_it_goes(app: &str, hosts: &[String]) -> String {
    if hosts.is_empty() { format!("{app} can't reach the internet.") } else { format!("{app} can send it to: {}.", hosts.join(", ")) }
}

/// Why a vault secret can't be an app's, or None when it can: one value,
/// not a file, not one that asks each time.
pub(crate) fn unfit(secret: &v1::SecretInfo, person: &str) -> Option<String> {
    let name = &secret.name;
    if secret.connection.is_some() || secret.variables.is_empty() {
        return Some(format!("{name} is a connected service, which apps can't be given. Make a secret from it, and give that."));
    }
    if secret.variables.len() > 1 {
        return Some(format!("{name} holds {} values, and an app's secret is one.", secret.variables.len()));
    }
    if secret.variables.iter().any(|variable| variable.file) {
        return Some(format!("{name} is kept as a file, and an app's secret is a value."));
    }
    if secret.ask_each_time {
        return Some(format!("{name} asks {person} each time it's used, so no app can use it."));
    }
    None
}

/// A vault secret by name (any case) or id.
pub(crate) fn vault_secret(factory: &Factory, wanted: &str) -> Option<v1::SecretInfo> {
    let wanted = wanted.trim();
    factory.vault.state(|_, _| false).secrets.into_iter().find(|secret| secret.id == wanted || secret.name.eq_ignore_ascii_case(wanted))
}

/// Whether the secret's card still holds: the app as installed then, the
/// sites it named, the secret it asks for, and a vault secret still one an
/// app can have.
pub(crate) fn check_secret(factory: &Factory, asked: &Secret) -> Result<(), String> {
    let Some((sha, hosts, manifest)) = app_now(factory, &asked.app) else {
        return Err("That app isn't installed any more: dismiss this request.".to_owned());
    };
    if sha != asked.sha256 || hosts != asked.hosts {
        return Err(format!(
            "{} was updated after this was asked, so where it can send the secret may have changed. Nothing was saved. Ask Rivet for a new request.",
            manifest.name
        ));
    }
    if manifest.secret(&asked.name).is_none() {
        return Err(format!("{} doesn't ask for that secret any more: dismiss this request.", manifest.name));
    }
    if let Some(vault) = &asked.vault {
        let person = factory.person_capitalized();
        let Some(secret) = vault_secret(factory, &vault.id).filter(|secret| secret.id == vault.id) else {
            return Err(format!("The secret {} isn't with your secrets any more: dismiss this request.", vault.name));
        };
        if let Some(why) = unfit(&secret, &person) {
            return Err(format!("{why} Dismiss this request."));
        }
    }
    Ok(())
}

/// Gives the app the vault secret: a grant to the app, never a copy; the
/// app's grant of the one it had for that name goes.
pub(crate) async fn apply_bind(factory: &Arc<Factory>, asked: &Secret) -> Result<String, String> {
    check_secret(factory, asked)?;
    let Some(vault) = &asked.vault else { return Err("This request is for a secret typed on the card.".to_owned()) };
    let grantee = crate::apps::grantee(&asked.app);
    let had = factory.lock().config.apps.iter().find(|app| app.id == asked.app).and_then(|app| app.secrets.get(&asked.name).cloned());
    factory.vault.grant(&vault.id, &grantee, "").map_err(|error| error.to_string())?;
    let (app, name, id) = (asked.app.clone(), asked.name.clone(), vault.id.clone());
    let others = factory
        .edit_config(|config| {
            let installed = config
                .apps
                .iter_mut()
                .find(|installed| installed.id == app)
                .ok_or_else(|| crate::factory::RequestError::Apps("That app isn't installed any more.".to_owned()))?;
            installed.secrets.insert(name.clone(), id.clone());
            Ok(installed.secrets.values().cloned().collect::<Vec<String>>())
        })
        .await
        .map_err(|error| error.to_string())?;
    // The secret it had, unless it still uses it for another of its names.
    if let Some(had) = had.filter(|had| *had != vault.id && !others.contains(had)) {
        let _ = factory.vault.revoke(&had, &grantee, "");
    }
    factory.vault_changed();
    factory.apps_changed();
    factory.apps.poke();
    let app_name = factory.apps.manifest(&asked.app).map_or_else(|| asked.app.clone(), |manifest| manifest.name.clone());
    Ok(format!("{app_name} has {} as its {} now. Its value wasn't copied: it stays with the person's secrets.", vault.name, asked.name))
}

/// Saves what the person typed on an entry card as the app's secret, as
/// Marketplace → Apps does (`Factory::set_app_secret`). The value goes
/// nowhere else, and why it couldn't be saved never holds it.
pub(crate) async fn set_entered(factory: &Arc<Factory>, asked: &Secret, value: &str) -> Result<String, String> {
    check_secret(factory, asked)?;
    let request = v1::SetAppSecret { app_id: asked.app.clone(), name: asked.name.clone(), value: value.to_owned() };
    factory.set_app_secret(&request).await.map_err(|error| error.to_string())?;
    factory.apps.poke();
    let app_name = factory.apps.manifest(&asked.app).map_or_else(|| asked.app.clone(), |manifest| manifest.name.clone());
    Ok(format!(
        "{app_name}'s {} is saved with the person's secrets, given to {app_name} alone. {}",
        asked.name,
        where_it_goes(&app_name, &asked.hosts)
    ))
}

/// The entry card for a secret typed on the card, base64.
pub(crate) fn entry_card(manifest: &crate::apps::bundle::Manifest, app: &str, name: &str, hosts: &[String]) -> String {
    let spec = manifest.secret(name);
    let card = v1::AppSecretEntry {
        app_id: app.to_owned(),
        app_name: manifest.name.clone(),
        name: name.to_owned(),
        label: spec.map(|spec| spec.label.clone()).unwrap_or_default(),
        description: spec.map(|spec| spec.description.clone()).unwrap_or_default(),
        hosts: hosts.to_vec(),
        icon: manifest.icon.clone(),
    };
    STANDARD.encode(card.encode_to_vec())
}
