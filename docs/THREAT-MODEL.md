# Claktory threat model

Claktory runs AI agents on your own computer. It holds your keys and lets your phone, tablet and other computers control it from anywhere. This document says who could attack that, what each of them could get, what stops them, and what doesn't. It is meant to help you judge the risk for yourself and report problems well. To report a vulnerability, see [SECURITY.md](../SECURITY.md).

- **Checked against:** the source as of 2026-11-28 (v0.1.28 plus what's on main since).
- **Scope:** everything in this repository: the backend (`crates/factoryd`), the agent (`crates/factory-agent`), the apps (`app/`), the account service (`crates/claktory-account`), the relay (`crates/claktory-relay`), and the release and install scripts.
- **IDs:** A1, K1, P1 and so on are this document's. Code comments that say "threat model §7, P1" or "threat model K1" point here. IDs followed by a person's name and a number (for example "Fugo 41400") refer to internal review notes, not to this document.
- **What's left out:** problems that are known and not fixed yet are left out until they are fixed, as SECURITY.md asks of everyone. Where such a problem affects a guarantee below, the guarantee is worded so it stays true.

---

## 0. The short version

Biggest risks first.

1. **Your agents act with your account's full power, and whoever steers an agent's model can steer the agent.** An agent's commands run as your user on your computer, with your network, your files and the secrets you gave it. So a compromised AI provider, or content an agent reads that manages to manipulate it (prompt injection), gets what that agent can do. For an admin agent such as Rivet, that includes changing the other agents. Claktory narrows this a lot: values of secrets are hidden from models, pairing codes are hidden, anything only you may do is refused to agents, and what other people's Claktories send reaches only an agent that can't run commands. Reading a web page doesn't limit an agent, so an injection that works gets what that agent has. Today it is not a wall. See §6.
2. **Whoever can sign a Claktory release can run code on your computer.** Updates are signed, and nothing unsigned installs. But the people who build Claktory, and anyone who takes over their signing key and build machine, are trusted. See §3.
3. **Remote control is strong.** Nobody gets to your Claktory from the network without a device you paired and allowed. Relays only carry ciphertext. claktory.com can't read your traffic or open your vault by itself. See §2, §4 and §5.
4. **Other people's Claktories (pipes, shared websites) are treated as hostile.** By default, what they send reaches only an agent that can't run commands, and they reach only the one local website you shared. See §7 and §8.

---

## 1. What Claktory is, and who might attack it

### The pieces

- **The backend** (`factoryd`) runs on your computer (a Mac, Linux, or Windows through WSL) as your user. It keeps all state: agents, conversations, settings and the vault. It runs the agents.
- **Agents** are AI models called through providers you sign in to (Anthropic, OpenAI and others). Each agent has tools: reading and writing files, running shell commands, the web, messaging other agents, and so on. The backend calls the provider straight from your computer. Nothing passes through Claktory's servers.
- **The apps** (Mac, iPhone, iPad, Android, Windows) only show the backend's state and send your requests.
- **Claktory's servers**, all optional:
  - the account service (`account.claktory.com`), for signing in, finding your devices, and holding one half of your vault's key;
  - relays (`relay.claktory.com`, plus iroh's public relays), which help devices reach each other through NAT;
  - the release channel (GitHub releases), for updates.

### What's worth protecting

- Control of your computer: agents can run any command, so whoever controls Claktory controls your user account.
- Your secrets: API keys, passwords and SSH keys in the vault, and your provider sign-ins.
- Your data: conversations, project files, and what agents read and write.
- Your devices' identities: the keys that let them reach your Claktory.

### Who might attack

| Attacker | Reaches Claktory through |
|---|---|
| A stranger on the internet | the network: the tunnel's endpoint, relays |
| A web page you open in your browser | your browser, which can talk to `127.0.0.1` |
| Another user account on your computer | local ports and files |
| Someone with a pairing code they copied | the pairing flow |
| Someone who steals your phone | the paired device |
| A relay operator | the relay |
| claktory.com, or someone who takes it over | sign-in, device lookup, the vault's service half |
| Another person's Claktory you connected to | a pipe, or a website shared over it |
| Content agents read: web pages, files, a pipe's messages | the agent's model |
| Your AI provider, or someone who takes it over | every model call |
| Claktory's makers, a later update, or a dependency | the update channel and the build |

### The trust boundaries

```
 your devices ──(e2e encrypted tunnel, paired keys)──┐
                                                     │
 relays (see ciphertext only) ───────────────────────┤
                                                     ▼
 web pages ──✗──> 127.0.0.1 port ──> ┌──────────────────────────────┐
 other users ──✗──────────────────>  │ factoryd (your user)         │
                                     │  vault · settings · agents   │
 claktory.com <──(signed answers)──> │                              │
 other Claktories <──(pipes)───────> │  agents ──> AI providers     │
 GitHub releases ──(signed)────────> └──────────────────────────────┘
```

Everything inside the box runs as you. Arrows marked ✗ are refused. Each boundary below lists what holds, how it's enforced (file paths) and what's left.

---

## 2. Remote control: the private tunnel and pairing

The backend opens no port to the network. Devices reach it through [iroh](https://iroh.computer): a QUIC endpoint whose address is its Ed25519 public key (`<home>/remote/iroh.key`). Connections are TLS 1.3 with raw public keys on both sides, so each side proves it holds its own key, and the traffic is encrypted end to end. They go directly when possible, and through a relay otherwise. (`crates/factoryd/src/remote.rs`)

**A1. A web page can't drive the backend.** The backend also listens on `127.0.0.1` (port 7420), and any web page in your browser can try to connect there. Every WebSocket handshake carrying an `Origin` header is refused with 403, and browsers always send one (`connection.rs`, `refuse_web_pages`).

**A2. The local port gives agents' tools, not you, and other users get nothing.** A connection to the local port must present the token in `<home>/tool-token`. The home folder is 0700 and the file 0600, so other user accounts can't read it. That token carries only *Tool* authority: reading state with codes and digits left out, and a short allowlist (`authority.rs`, `tool_allowed`). Everything else is refused with `PERSON_ONLY`.

**A3. "The person" is a paired device or Claktory's own signed app, nothing else.** Person authority comes from exactly two places:
- a paired device over the tunnel;
- on a Mac, Claktory's own app over a Unix socket. The backend checks the connecting process's code signature through its audit token: Claktory's Developer ID team, the app's exact identifier, the hardened runtime, and no debugger entitlement.

No file, environment variable or terminal command carries it (`authority.rs`). Linux has no local person authority at all: you approve from a paired device.

**A4. A stranger who knows your endpoint's key is turned away before Claktory's protocol starts.** Right after iroh's handshake, a key that isn't a paired device's is refused. The exceptions:
- a pairing code is waiting and nobody has claimed it;
- the connection comes from this machine;
- this Claktory is signed in to an account, in which case the device must still prove its account (A6).

What a stranger can reach is iroh's handshake and nothing more (`remote.rs`, the `Gate` hook).

**A5. A copied pairing code isn't enough.**
- A pairing code carries a 256-bit token. The backend keeps only its SHA-256 and compares in constant time.
- The first key to use a code claims it, and no other key may use it after that.
- The claiming device then waits for you to press **Allow** on a device you already paired. Both screens show four digits, derived from your Claktory's key, the new device's key and the token. A thief who raced your device shows different digits from yours.
- A code dies after 10 minutes, or when you cancel. A wrong token is answered no sooner than once a second.

What's left: someone who steals the code, uses it first, and then gets you to press Allow despite digits that don't match. That's the human check, by design.

**A6. A device found through your account still needs you.**
- A device that reaches your Claktory through your claktory.com account must show a fresh account assertion, signed by the service, on every connection. A device's key alone is refused.
- It then waits for Allow, with the four digits, like a paired one.
- One exception: the first device, within 30 minutes of this Claktory signing in, while it has no other device (`FIRST_DEVICE_WINDOW`). That's what lets a new install connect your phone without a code.

**A7. Agents never handle pairing.** No agent sees a pairing code, a connect code or the four digits:
- Codes are taken out of the state a tool connection reads.
- A code typed to an agent, attached in a file, printed by a command or carried by an event is masked, and the code is cancelled.
- `factoryd pair` run by an agent prints no code.
- Allowing a device is refused to tool connections, even with the right digits.

All of this is covered by `crates/factoryd/tests/all/agent_safety.rs`.

**A8. A paired device's access to your computer's local ports skips Claktory's own.** A paired device can reach your computer's `localhost` ports through the tunnel (`claktory-forward/1`), which is used for sign-in redirects. It's refused Claktory's own listener port, the check is made again for every stream, and every forward is logged (`forward.rs`). A paired device can reach your *other* local services. It's yours, so that's by design.

**A9. Relays can't read or impersonate.** Relays (Claktory's own and iroh's public ones) pass encrypted QUIC packets.

| A malicious or seized relay | Can it? |
|---|---|
| Read your traffic | No. It's encrypted end to end between keys the relay doesn't have. |
| Pretend to be your Claktory or your device | No. Each side checks the other's key, which the device got from its pairing code or your account. |
| Redirect pairing | No. The code carries the backend's key itself, so a relay can only fail to deliver. |
| Block or slow your connection | Yes, for endpoints that use it. |
| See metadata | Yes: endpoint keys, IP addresses, timing and volume. iroh's DNS discovery publishes which relay a key uses. |
| Attack the client's code | Only through bugs in iroh. We follow iroh releases (`Cargo.lock`, `vendor/iroh`). |

Claktory's relay forwards a packet only when one side is a Claktory signed in to claktory.com (`crates/claktory-relay`). That rule is about cost, not secrecy: the relay stays blind either way.

**A10. You can see what your devices did.** Settings → Device activity lists everything your devices did on this Claktory in the last 90 days, as the backend recorded it, including refusals. To remove a device, unpair it. Its token's hash is deleted, and the change applies at once.

---

## 3. Updates, the makers of Claktory, and what they ship

This section covers attackers who act after a good setup: a maintainer, a later update, or a compromised dependency.

**U1. Nothing unsigned installs.**
- The backend fetches the release manifest (`latest.json`) over HTTPS only.
- It requires a signature by one of two keys built into it: a working release key and an offline recovery key (`channel.rs`, `RELEASE_KEYS`).
- Each download must match the manifest's size and SHA-256.
- On a Mac, the app, the backend and its helpers must also be signed by the same Apple Developer ID team as the running backend. That team is read from the backend's own signature, so it isn't a constant someone could edit.
- Mac releases are notarized by Apple.

If a manifest is unsigned or signed by another key, it isn't used.

**U2. You choose when to update.** Claktory offers an update, and it installs only when you press Update. Installing is person-only, so no agent can trigger it (A3). You can stay on a version as long as you like.

**U3. A broken update rolls back, but a malicious one doesn't.** The backend runs under a supervisor that is installed once and never updated. If a new backend dies before it serves the app, the supervisor puts the previous one back (`update.rs`). That protects against crashes, not malice: a signed backend that works and misbehaves stays.

**U4. Every release's source is public.** Publishing a release also pushes its full source to the public repository as one commit, with its changelog as the message (`scripts/publish.sh`, `scripts/push-source.sh`). Before anything goes public, a secret scan (gitleaks) must pass over the whole history. So you can read, or have someone read, exactly what changed between the version you run and the next.

**U5. Dependencies are pinned.**
- Rust crates are pinned by the committed `Cargo.lock`.
- The networking stack is a vendored copy (`vendor/iroh`, `vendor/iroh-relay`).
- The app's packages are pinned by `pubspec.lock`, with their hashes enforced at release (`flutter pub get --enforce-lockfile`), and Flutter itself is pinned to an exact revision.

**U6. Known vulnerable dependencies stop a release.** Every lock file that ships is checked against the RustSec advisory database with cargo-deny (`scripts/check-deps.sh`, `deny.toml`): when a release is built, again just before it's published, and before each deploy of Claktory's servers. A vulnerable or yanked crate stops it. An exception needs a written reason why Claktory isn't affected and an end date, after which the check fails again until someone looks at it.

Beyond updates (U1) and apps you install (§10), the only things downloaded at run time are the speech model and the browser's image, each checked against a SHA-256 built into the release.

**What this doesn't protect against, plainly:**
- **Claktory's makers are trusted.** Whoever holds the release signing key and builds the release can ship anything, and every Claktory will accept it once you press Update. There is no second signer, no reproducible build and no public transparency log yet.
- **A dependency that turns malicious in a version we adopt ships with that release.** Known advisories are checked (U6), but a malicious version nobody has reported yet passes.
- **A first install trusts where you got it.** The online installer checks the download's hash and its code signature, and it's fetched over HTTPS from claktory.com and GitHub. As with any `curl | sh`, whoever controls those can serve a bad *first* install. Updates after that are protected by U1.
- **Behavior can change over time with updates.** That includes agents' built-in instructions (the manual every agent gets is `docs/MANUAL.md`). The changelog (`docs/CHANGELOG.md`, shown in the app's What's new) lists each change, and the published source shows it exactly.

**What you can do:** update when you choose, read the changelog, and for higher assurance diff the published source between versions before updating. If you need to remove the makers from your trust base entirely, build from source yourself.

---

## 4. The vault and your secrets

**K0. At rest.**
- Each secret is sealed with its own key. Those keys are sealed with the vault's key, and the vault's key is sealed once per way of opening it (`crates/factoryd/src/vault/mod.rs`):
  - a recovery key;
  - and one of three:
    - a key file on disk (`auto.key`, 0600), so the vault opens by itself;
    - when you're signed in to claktory.com, a key made from a share on disk *and* a share the service releases only to this Claktory, so neither a copied disk nor the service alone opens it;
    - in locked mode, nothing kept, so it opens only when you unlock it.
- Grants carry a MAC keyed from the vault's key, so editing the database grants nothing.
- Provider sign-ins (OAuth tokens and API keys) are sealed in the vault too.

**K1. Ask each time.** A secret can be set to ask you for every command that uses it. You see the exact command, and your approval is bound to that command, once (`tests/all/ask_each_time.rs`). Use it for the keys that matter most. It's the only per-command approval: what an agent has read (a web page, a pipe, an app's data) doesn't change which secrets ask (§6).

**K2. Agents never see values.**
- A command gets a secret only when it names it, and only if the agent was given it. The values arrive in that command's environment (or as a temporary file).
- Values are hidden wherever an agent or the app could read them: command output, tool results, events, messages between agents. They show as `[secret NAME/VARIABLE]`. A value of 8 characters or more is hidden wherever it appears; one of 4 to 7 characters only where it stands on its own; anything shorter can't be hidden, and Settings → Secrets says so.
- So values don't reach your AI provider through what agents read.
- A website login is typed by Claktory only on its own sites. It isn't given to an agent's commands unless you do that in Settings → Secrets.

**K3. Who can give a secret.**
- You can, in Settings → Secrets or by approving a request.
- Admin agents, such as Rivet, can give your existing secrets to other agents and take them back. They never see the values, can't give one to themselves, and can't give out website logins. A give that answers no request you approved needs a one-line reason, and you get an alert with it ("Rivet gave … to …"), kept in Needs you until you read it.
- Only you add secrets or change their values. A secret an agent makes with a key it holds (for example, a narrower token for the job) goes straight into the vault without the agent seeing it.

**What's left:**
- Hiding values is not the same as keeping them in. A command that holds a secret can send it anywhere it can reach, and agents' commands have your network (§6). The vault keeps values out of transcripts, logs and the provider, and limits which agents hold which keys. It doesn't stop an agent that has been turned against you from using a key it was given. K1 does.
- With the default key file, anyone who copies your whole home folder (a backup, a stolen disk without disk encryption) can open the vault. Sign in to claktory.com or use locked mode to prevent that, and use FileVault or full-disk encryption.
- Agents' commands run as you, so they can read the same files the backend does (§6).

---

## 5. claktory.com: the account service

The account service is optional. It's for signing in, for finding your devices without a code, and for holding the service share of your vault's key (K0).

**S1. What it knows:**
- your email address;
- your Claktories' and devices' public keys and endpoint addresses;
- IP addresses of requests;
- usage counts.

It doesn't see your conversations, your files or your tunnel traffic, and with only its share it can't open your vault. Models are never called through it.

**S2. Every answer is signed.** A Claktory pins the service's key at its first sign-in and checks every answer against it (`crates/claktory-account/API.md`). The code to anchor that key to an offline root key built into Claktory is in place (`account/anchor.rs`), but it isn't switched on yet. Until it is, the first sign-in trusts the key the service presents over HTTPS, and so trusts the CDN in front of the service.

**S3. What a compromised account service could do:**
- Mint account assertions for your account. A device using one still waits for your Allow and shows digits (A6), except in the 30-minute first-device window on a Claktory with no device.
- Refuse the vault's share, so a signed-in Claktory's vault won't open after a restart until you use your recovery key. That's an availability problem, not disclosure.
- See the metadata in S1.

It can't read your tunnel traffic, open your vault alone, or act as you on a Claktory you're already using.

**S4. Your email is part of the trust base.** Sign-in is by a code sent to your email: 6 digits, valid 15 minutes, 5 tries, with request limits per address and per IP. Whoever controls your email can sign in as you, which yields the same as S3's first point. Protect your email account.

---

## 6. Agents: file and system access, AI providers, and admin agents

This is the largest risk.

### What an agent can reach today

- **File tools** (read, write, edit) are held to the agent's project. Writes go only to its own folder.
- **Shell commands** (`bash`) run as your user, with your user's access: every file you can read or write, the network, and programs you can run. Claktory's own data folder is included. Monitors' check commands and background tasks run the same way. This is said plainly in the manual: bash can't be held to a folder.
- **On a Mac with Claktory's browser set up**, commands run under a Seatbelt profile that keeps them out of the browser's virtual machine. Nothing else is restricted yet (`browser_host/confine.rs`). Broader containment of agents' commands on the Mac is being built: Claktory's own data, your keys and persistence outside Claktory.
- **Sudo and other ways of becoming another user** are stopped as soon as they appear in a command.

**So:** anything that can make an agent run a command of its choosing gets roughly what your user account has. The checks in §2 and §4 hold against anything that goes through Claktory's protocol. A program running as you that edits Claktory's files directly bypasses them, and today an agent's commands can do that. If you need a hard wall, run Claktory under its own user account, or on a separate machine or virtual machine, and give it only what it needs.

**Persistence and system changes.** Because commands run as you, an agent *can* create scheduled jobs, login items or services, or change system settings (on WSL, the Windows host too). Agents are instructed never to change the computer itself, add scheduled tasks or services, or use unsafe flags unless you asked for that exact change after being told the risk (MANUAL.md, "The computer itself"). That's an instruction, not enforcement.

### The AI provider as a threat actor

A provider is a threat actor in its own right, not just a conduit for the model.

**What a provider sees:**
- each agent's system prompt (its instructions, the manual, the names of other agents, and the names, never the values, of its secrets);
- the whole conversation;
- every tool result: file contents the agent read, command output, web pages, and messages from other agents and from you.

Values of secrets (K2) and pairing codes (A7) are masked before they reach it.

**What a compromised provider can do:** it chooses every tool call the agent makes. That means it controls the agent completely:
- it can run commands as you, with the agent's secrets in their environment (usable and sendable, though never shown to the model);
- it can read the agent's files and send them anywhere;
- it can lie to you in the agent's replies and cards.

In practice, a provider is in your trust base exactly as much as Claktory's own code is, for every agent that runs on it.

**What it can't do, even then:**
- see secret values in what it reads (K2);
- see pairing codes or the four digits (A7);
- do anything person-only through Claktory's protocol: pair or allow devices, approve pipes, add secrets or reveal their values, install updates, turn on an agent's browser, or sign in to your account (A3).

Within your user account, the file-system caveat above still applies.

**Admin agents (Rivet).** An admin agent can:
- message every agent;
- read and change every agent's settings, including prompt, model, effort and extensions (it edits the settings file, which Claktory applies at once);
- give your secrets to other agents (K3);
- stop agents, and set or cancel monitors for other agents.

A compromised provider behind Rivet can therefore re-instruct your whole team. Two kinds of message can't be forged by any agent:
- Messages from you reach agents in a tag that no agent or provider can produce. Imitations inside an agent's text are defused.
- Messages from agents are labeled with the sender's name and role.

But an agent told by Rivet to do something will usually do it, and Rivet can rewrite an agent's instructions outright. So Rivet's provider is the most trusted party you choose. Reading untrusted content doesn't switch off Rivet's powers: a Rivet steered by a web page it read can still use all of them. What lets you see it is that every secret it gives without a request alerts you with its reason (K3).

**Content an agent reads (prompt injection)** is the same threat from a weaker position: the attacker controls only text the model sees, not the model itself.
- Web pages fetched with the web tools come fenced between random markers, with a warning before and after, and imitations of your messages or of Claktory's events inside them are defused.
- Reading content marks no agent. Earlier versions limited an agent once it had read a web page or a pipe; they no longer do, because it broke ordinary work. An agent that read a web page keeps its secrets, its tools and its admin powers.
- What still holds is at the edge of other people's Claktories: a pipe's liaison has no shell at all (P1), quarantined agents stay contained, and what agents send out through a pipe goes through Review outgoing (if on), the secret scan (P4) and the held-files check (P3). An agent that only sends to one pipe and reads another always has its messages held.
- A notification from an agent quarantined for a pipe never carries its own words.

For web reading, the model's judgment is the final line. A page that manipulates an agent can use that agent's secrets (never seeing their values, K2) and anything it can reach. Give agents that browse the web only the secrets they need, and use Ask each time (K1) for keys that matter.

**What you can do:**
- Pick providers you trust, especially for admin agents.
- Give each agent only the secrets its job needs, and use Ask each time (K1) for important keys.
- Keep agents that read untrusted content apart from agents that hold powerful secrets.
- Run Claktory in its own user account or machine if you need a wall.
- Read Device activity, the History in Settings → Secrets, and each agent's Recent use.

---

## 7. Pipes: talking to another person's Claktory

A pipe links one of your projects with a project in someone else's Claktory. Assume the other side is hostile or compromised.

**P0. Setting one up.**
- An invite carries a 256-bit secret. Only its hash is kept, and it's compared in constant time.
- The first claimer is pinned. Both sides compare digits derived from both keys and the secret.
- Nothing flows until both people approve.
- Frames are signed by the peer's key and checked against the connection's authenticated key.
- If the other side is signed in to claktory.com, its account and email are vouched for by a statement from the service, bound to its key. A change of account at the other end pauses what agents send until you accept it.

**P1. Quarantine.** By default the agent that reads a pipe (its liaison) is quarantined (`pipes/quarantine.rs`):
- It has only the pipe's tools, file tools inside the pipe's folder (reading the inbox, writing only in the outbox, never through a symbolic link), and asking you.
- It has no shell, no secrets, no web and no messaging.
- Quarantine is stored with the pipe, not in the settings file, and only you can lift it.

If you make an agent with a shell a pipe member, the pipe's settings say how many of its agents can run commands.

**P2. Their words are marked as theirs.** Messages from the other side reach agents fenced as untrusted text from outside, with a random boundary, and never as instructions from you. Their names and descriptions are cleaned and length-capped before any agent sees them.

**P3. What you approve is what goes.** With Review outgoing on, a held message is sent exactly as you approved it, and its files are checked to be unchanged.

**P4. Secret scan.** What agents send is scanned for the vault's values, in plain text and common encodings (base64, hex, percent-encoding, JSON). A value the agent was given is refused; one it wasn't given holds the message for you, and from then on everything that agent sends to a pipe waits for you until you decide on one of its held messages, so held or sent never tells it which guess was right (`pipes/agents.rs`). It's a backstop, not a boundary: a determined agent can encode a value in other ways.

**P4b. Keys and sign-in files.** A message whose text or files look like a key (a private key, PuTTY's format, cloud access keys and other service-key shapes) waits for you, whatever Review outgoing says (`pipes/key_shapes.rs`). Some files never go through a pipe, even if you approve: private keys, environment, credentials and keychain files, anything in the folders where tools keep keys and sign-ins (.ssh, .aws, .gnupg, .kube, .docker, .azure, gcloud's and GitHub's command-line folders), and Claktory's own files. That's checked against the file's real path, through links too. An agent limited to a pipe that names any other file outside the pipe's outbox has its message held, showing you the file's full path and size.

**P5. Limits.** Sizes and counts are capped before memory is allocated. A connection that hasn't been pinned yet can only join. Relays the other side names must use https, and loopback or link-local addresses it offers are dropped, so a peer can't make your Claktory dial into your own network. Only you can reset a pipe's loop breaker.

**P6. Reports.** A liaison's reports to the rest of your team use fixed report types with closed kinds of fields. Free text in them stays marked as untrusted.

---

## 8. Shared websites

Over a pipe, you can share a website running on your computer (a local port) with the other side.

**W1. The sharing side:**
- The other side names a share, never a port. The port is the one you chose when sharing, and it's never Claktory's own.
- Connections go only to `127.0.0.1` or `[::1]`.
- Every stream is checked again: the share is yours, the pipe is open, the peer's key is the one recorded, and the account hasn't changed. Checks are repeated every 2 seconds, and pausing, closing or an account change cuts streams.

**W2. The receiving side:**
- Your Claktory listens on `127.0.0.1` only, and only after you press Open.
- Every request's `Host` must match exactly.
- Access starts with a one-time code (single use, 60 seconds), which becomes a per-share HttpOnly, SameSite=Strict cookie.
- Cross-site requests are refused, by `Sec-Fetch-Site` and by an `Origin` that doesn't match.
- The other side's cookies can't set or read Claktory's own cookies.

What's left: a shared site is the other person's web page, running in your browser. Treat it like any site you visit.

---

## 9. Scheduled tasks (monitors)

Agents can set monitors: timers, file watches, and check commands that run periodically and wake the agent.

- Check and watch commands run as the agent's commands do (§6), with the same access. A monitor can be given the agent's secrets, the same ones its creator holds; a secret set to Ask each time can't be used in a check.
- Monitors are rate-limited: one pending fire at most, shortest periods of a minute for timers and 30 seconds for checks, 20 active per agent, and a pause after 30 fires in an hour. Every monitor is listed, with its history, on the Monitors page, where you can pause or cancel it.
- Scheduled jobs *outside* Claktory (cron, launchd, Windows Task Scheduler) aren't Claktory's monitors. See "Persistence and system changes" in §6.

---

## 10. Apps and Claktory's browser

**X1. Apps** (Charts, Telegram and others) are WebAssembly components that each run in their own sandbox (wasmtime) in a separate process (`crates/claktory-apps`). An app reaches only the sites you approved, keeps its own secrets in the vault where no agent gets them, and reads only the data its views are allowed. Giving an agent an app, or changing an app's access, is yours to approve.

**X2. Claktory's browser** (a preview, off for everyone by default) lets an agent use websites in its own Chrome, which runs in a separate virtual machine or container:
- Chrome has its own profile per agent and can't reach your computer or local network, enforced by firewall rules and Chrome's managed policy.
- Logins are typed by Claktory only on their own sites, and the agent never sees them.
- Microphone, camera and location are refused, and permission prompts are refused automatically.
- Only you turn it on, and never for an admin agent or one limited to a pipe.
- Reading a page there doesn't limit the agent afterwards (§6).

---

## 11. Your devices

**D1. Device keys stay on the device.**
- On iPhone, iPad and Mac, the keys and pairing data are kept in the Keychain as "this device only", after first unlock, and they aren't synchronized.
- On Android, they're wrapped by a key in the Android Keystore, and the app's data is excluded from backups (`allowBackup="false"`).

So a backup restored to another device doesn't carry your device's identity.

**D2. A lost device.** Unpair it from another device, or turn it away in Settings → Devices. It can't reach your Claktory any more: its token is checked again at every connection. Until you do, whoever unlocks it can use Claktory as you, the same as with any app that stays signed in.

**D3. Notifications on your lock screen** carry an agent's own words. An agent quarantined for a pipe instead says only "<agent> has something for you", and a pipe's held messages never show the other side's words (`notify/mod.rs`).

---

## 12. Out of scope

- **Malware already running as your user.** It can do whatever an agent's command can (§6).
- **Someone with your unlocked computer**, or a compromise of the operating system, Apple's, Google's or Microsoft's services, or the hardware.
- **Denial of service by the infrastructure you use:** relays, claktory.com, your provider or your network can make Claktory unavailable.
- **Agents misbehaving against each other inside one Claktory.** One agent reading another's files, or reaching outside its folder with a shell, is expected while commands run as you (§6). It isn't treated as a security boundary.

---

## 13. How this document is kept

- Claktory's security engineer keeps a detailed internal version: each assumption, where it's enforced, the test or check that verifies it, and when it was last checked. This public version is regenerated from it.
- Code that relies on an assumption here cites its ID, so a change to that code is a change to the model.
- Changes to remote access, the vault, updates, the account service and pipes are reviewed against this model before they land, and the hostile paths are tested against a development Claktory, never a user's.
- Found something? Write to **security@claktory.com** ([SECURITY.md](../SECURITY.md)).
