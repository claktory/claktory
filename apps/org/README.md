# The org app

An organization's admin panel, on its org Claktory: who can join, its
people and their devices, its Claktories and who's in each, their pipes,
providers, usage sharing and updates. A WebAssembly component of the
`claktory:app@1.2` world `app-with-org`, with the `claktory:org`
interface, which Claktory gives only to an app of its own tier whose
manifest asks for `[org]`. The org Claktory installs it at its first
start; nobody installs it from the Marketplace.

## How it works

- **No power of its own.** Every read and publish goes through
  `claktory:org`, and Claktory checks it against whoever drives the call:
  the agent calling a tool, or the person acting in the view. So the
  app shows a control only where `may` says that person can write
  (`src/view.rs`), and an agent is refused exactly where a person without
  the grant is (`src/tools.rs`).
- **Nothing kept.** Documents are read again for every frame, as the
  person it's drawn for; the app's store holds none of them.
- **Changes** (`src/edit.rs`, `src/doc.rs`) are functions of the document
  in force: each is published with the version it was made on, and if
  someone else published in between, applied again to theirs, so it
  never undoes another change. `org_put` replaces a whole document and is
  refused over an old version instead.
- **The view:** `main`, four tabs (People, Claktories, Devices, Usage).
  Each control publishes when it's used; a refused change goes back to
  what's in force with one line saying why. Lists are templates over the
  data model, so a surface holds the same components however large the
  organization. Open with `{"tab": "devices"}` or `{"claktory": "<id>"}`
  to start there. It's drawn again whenever a document changes
  (`on-document`).
- **Tools,** by scope: `read` gives `org_status`, `org_get` and
  `org_waiting_devices`; `write` also `org_put`, `org_decide_device`,
  `org_admission`, `org_people`, `org_admin`, `org_claktory`,
  `org_agent_access` and `org_chat_visitors`. What an agent may read or
  change is its `org.<piece>.<access>` grants, which only a person gives.
- **The chat Claktory** (the directory's `chat` place): every grants
  document the app builds keeps its `visitor` records exactly the
  admins (`chat.rs`), so an admin change carries them with it;
  `org_chat_visitors` builds its document again, for factoryd's deploy
  step when it lists the chat Claktory itself.

## Building

```sh
rustup target add wasm32-wasip2
cargo test                                   # the logic, natively, against a stand-in host
./build.sh                                   # dist/org.clapp, signed with a development key
```

A bundle signed with a development key installs as tier Local, which
can't ask for `[org]`: Claktory's own bundle is signed with
`scripts/sign-clapp.sh --claktory`.
