//! The app as a component of the `claktory:app@1.2` world `app-with-org`:
//! its exports call [`App`], and [`WasmHost`] is the host's imports.

use std::cell::RefCell;

use serde_json::Value;

use crate::{App, Host, Level, Membership, OrgError};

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
    fn start() {}

    fn stop() {}

    fn upgrade(_from_version: String) {}

    fn call(tool: String, _args: String, _caller: String) -> types::ToolResult {
        types::ToolResult { text: format!("The member app has no tool \"{tool}\"."), data: None, is_error: true }
    }

    fn on_timer(_name: String) {}

    fn on_document(surface: String, _topic: String, _scope: String, _version: u64) {
        with(|app, host| app.on_document(host, &surface));
    }
}

impl exports::claktory::app::views::Guest for Component {
    fn view_open(view: String, _params: String, surface: String) -> Result<(), String> {
        with(|app, host| app.view_open(host, &view, &surface))
    }

    fn view_action(_surface: String, _message: String) {}

    fn view_closed(surface: String) {
        with(|app, _host| app.view_closed(&surface));
    }
}

export!(Component);

/// The host's imports.
struct WasmHost;

impl Host for WasmHost {
    fn push_view(&mut self, surface: &str, message: &Value) -> Result<(), String> {
        host::push_view(surface, &message.to_string())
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
        org::membership().map(|belonging| Membership { org: belonging.org, here: belonging.here })
    }

    fn driver(&mut self) -> Option<String> {
        org::driver()
    }

    fn read(&mut self, topic: &str, scope: &str) -> Result<Option<Value>, OrgError> {
        match org::read(topic, scope) {
            Ok(Some(document)) => serde_json::from_str(&document.body).map(Some).map_err(|why| OrgError::Failed(why.to_string())),
            Ok(None) => Ok(None),
            Err(org::OrgError::NotGranted(permission)) => Err(OrgError::NotGranted(permission)),
            Err(org::OrgError::NoDriver) => Err(OrgError::NoDriver),
            Err(org::OrgError::NotHere) => Err(OrgError::NotHere),
            Err(other) => Err(OrgError::Failed(format!("{other:?}"))),
        }
    }
}
