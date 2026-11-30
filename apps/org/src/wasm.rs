//! The app as a component of the `claktory:app@1.2` world `app-with-org`:
//! its exports call [`App`], and [`WasmHost`] is the host's imports.

use std::cell::RefCell;

use serde_json::Value;

use crate::{Agent, App, DeployRole, DeployState, Deploying, Document, Host, Level, Membership, OrgError, Pulled, PulledClaktory, Role, WaitingDevice};

wit_bindgen::generate!({
    world: "app-with-org",
    // The host's own world, so the app always builds against it.
    path: "../../crates/claktory-apps/wit",
    // claktory:org comes from wit/deps.
    generate_all,
});

use claktory::app::host;
use claktory::app::types;
use claktory::org::org;

thread_local! {
    static APP: RefCell<App> = RefCell::new(App::default());
}

fn with<T>(run: impl FnOnce(&mut App, &mut WasmHost) -> T) -> T {
    APP.with(|app| run(&mut app.borrow_mut(), &mut WasmHost))
}

struct Component;

impl Guest for Component {
    fn start() {
        with(|app, host| app.start(host));
    }

    fn stop() {
        with(|app, host| app.stop(host));
    }

    fn upgrade(_from_version: String) {}

    fn call(tool: String, args: String, _caller: String) -> types::ToolResult {
        let output = with(|app, host| app.call(host, &tool, &args));
        types::ToolResult { text: output.text, data: output.data.map(|data| data.to_string()), is_error: output.is_error }
    }

    fn on_timer(_name: String) {}

    fn on_document(surface: String, topic: String, scope: String, version: u64) {
        with(|app, host| app.on_document(host, &surface, &topic, &scope, version));
    }
}

impl exports::claktory::app::views::Guest for Component {
    fn view_open(view: String, params: String, surface: String) -> Result<(), String> {
        with(|app, host| app.view_open(host, &view, &params, &surface))
    }

    fn view_action(surface: String, message: String) {
        with(|app, host| app.view_action(host, &surface, &message));
    }

    fn view_closed(surface: String) {
        with(|app, host| app.view_closed(host, &surface));
    }
}

export!(Component);

fn error(error: org::OrgError) -> OrgError {
    match error {
        org::OrgError::NotGranted(permission) => OrgError::NotGranted(permission),
        org::OrgError::NoDriver => OrgError::NoDriver,
        org::OrgError::NotHere => OrgError::NotHere,
        org::OrgError::Locked => OrgError::Locked,
        org::OrgError::Invalid(why) => OrgError::Invalid(why),
        org::OrgError::Stale(version) => OrgError::Stale(version),
        org::OrgError::Failed(why) => OrgError::Failed(why),
    }
}

/// The host's imports.
struct WasmHost;

impl Host for WasmHost {
    fn kv_get(&mut self, key: &str) -> Option<Vec<u8>> {
        host::kv_get(key)
    }

    fn kv_set(&mut self, key: &str, value: &[u8]) -> Result<(), String> {
        host::kv_set(key, value)
    }

    fn push_view(&mut self, surface: &str, message: &Value) -> Result<(), String> {
        host::push_view(surface, &message.to_string())
    }

    fn now(&mut self) -> u64 {
        wasi::clocks::wall_clock::now().seconds
    }

    fn log(&mut self, level: Level, message: &str) {
        let level = match level {
            Level::Error => host::LogLevel::Error,
            Level::Warn => host::LogLevel::Warn,
            Level::Info => host::LogLevel::Info,
            Level::Debug => host::LogLevel::Debug,
        };
        host::log(level, message);
    }

    fn membership(&mut self) -> Option<Membership> {
        org::membership().map(|belonging| Membership {
            org: belonging.org,
            role: match belonging.role {
                org::Role::Org => Role::Org,
                org::Role::Member => Role::Member,
            },
            here: belonging.here,
        })
    }

    fn driver(&mut self) -> Option<String> {
        org::driver()
    }

    fn may(&mut self, permission: &str) -> bool {
        org::may(permission)
    }

    fn read(&mut self, topic: &str, scope: &str) -> Result<Option<Document>, OrgError> {
        let Some(document) = org::read(topic, scope).map_err(error)? else { return Ok(None) };
        let body = serde_json::from_str(&document.body).map_err(|why| OrgError::Failed(format!("{topic} doesn't read as JSON: {why}")))?;
        Ok(Some(Document { version: document.version, body }))
    }

    fn publish(&mut self, topic: &str, scope: &str, body: &Value, after: u64) -> Result<u64, OrgError> {
        org::publish(topic, scope, &body.to_string(), after).map_err(error)
    }

    fn waiting(&mut self) -> Result<Vec<WaitingDevice>, OrgError> {
        Ok(org::waiting()
            .map_err(error)?
            .into_iter()
            .map(|device| WaitingDevice { id: device.id, email: device.email, name: device.name, platform: device.platform, asked: device.asked, another_account: device.another_account })
            .collect())
    }

    fn decide_device(&mut self, id: &str, approve: bool) -> Result<(), OrgError> {
        org::decide_device(id, approve).map_err(error)
    }

    fn agents(&mut self) -> Result<Vec<Agent>, OrgError> {
        Ok(org::agents().map_err(error)?.into_iter().map(|agent| Agent { id: agent.id, name: agent.name, principal: agent.principal }).collect())
    }

    fn release(&mut self) -> Result<Option<String>, OrgError> {
        org::release().map_err(error)
    }

    fn pulled(&mut self, topic: &str, scope: &str) -> Result<Option<Pulled>, OrgError> {
        Ok(org::pulled(topic, scope).map_err(error)?.map(|list| Pulled {
            current: list.current,
            signed_at: list.signed_at,
            every: list.every,
            claktories: list
                .claktories
                .into_iter()
                .map(|one| PulledClaktory { claktory: one.claktory, holds: one.holds, seen_at: one.seen_at, behind: one.behind })
                .collect(),
        }))
    }

    fn deploy(&mut self, name: &str, size: &str, host: &str, role: DeployRole) -> Result<String, OrgError> {
        let role = match role {
            DeployRole::Member => org::DeployRole::Member,
            DeployRole::Chat => org::DeployRole::Chat,
        };
        org::deploy(name, size, host, role).map_err(error)
    }

    fn deploys(&mut self) -> Result<Vec<Deploying>, OrgError> {
        Ok(org::deploys()
            .map_err(error)?
            .into_iter()
            .map(|one| Deploying {
                id: one.id,
                name: one.name,
                host: one.host,
                role: match one.role {
                    org::DeployRole::Member => DeployRole::Member,
                    org::DeployRole::Chat => DeployRole::Chat,
                },
                state: match one.state {
                    org::DeployState::Asking => DeployState::Asking,
                    org::DeployState::Started => DeployState::Started,
                    org::DeployState::Joined => DeployState::Joined,
                    org::DeployState::Failed => DeployState::Failed,
                },
                why: one.why,
                at: one.at,
            })
            .collect())
    }
}
