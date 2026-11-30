# claktory-account HTTP API, v1

The contract between a Claktory's backend (factoryd), the app on a person's
devices (Devices, below) and the account service (`claktory-account`). The design is in Opus Researcher's
`claktory-account.md`; this is what the service implements. Only add to it:
never change what a field means.

## Conventions

- JSON in and out, UTF-8. Bodies up to 1 MiB.
- Binary values are **base64url without padding** ("b64"). Times are unix
  seconds (integers).
- Errors: an HTTP status and `{"error": "<code>", "message": "<for people>", …}`.
  Codes below; a client acts on `error`, never on `message`.
- `429 rate_limited` carries `retry_after` (seconds) and a `Retry-After` header.
- Limits a minute: a signed request from a Claktory or a signed-in device
  counts against its key (240 a minute, from any address), never its
  address, since a person's Claktory and devices, or a household, often
  share one. Everything else (sign-in, codes, web pages, public answers)
  counts against the address, 30 a minute; so do signed requests that
  don't verify (no key, an unknown one, a bad signature), and once an
  address has 30 of those in a minute its signed requests are refused
  unchecked until the next, except those naming a Claktory (its token) or
  a signed-in device (its account key) the service knows: they're checked
  and limited by their key as ever, so others' bad requests on a shared
  address (a carrier's NAT, an office) don't lock out a person's devices.
- The service's address is configurable (`account.service` in a Claktory's
  settings); `https://account.claktory.com` is Claktory's own.

## Keys and signatures

- **The service key**: Ed25519. `GET /.well-known/claktory-account` gives it;
  a Claktory pins it at its first sign-in and checks every answer with it.
- **The account root's statement** for the service key, beside it at
  well-known: an offline key of `ACCOUNT_ROOTS` (`protocol.rs`) signs exactly
  ```
  "claktory-account-service-key/1\n" "service: " URL "\n" "key: " b64(service key) "\n" "from: " UNIX_SECONDS "\n"
  ```
  (no other bytes: no CR, no spaces but those, `from` digits with no sign or
  leading zero), and the signature is `ROOT_ID ":" base64(ed25519 sig)`
  (standard base64, as releases' `latest.json.sig`). For claktory.com, once a
  Claktory release anchors it, a key comes only with one: at sign-in, at or
  after that release's floor; a key the service changes to, with a `from`
  later than the pinned key's, which a Claktory then takes by itself; and a
  pinned key from before a release's floor no longer checks device
  assertions. Services run by others aren't anchored.
- **Every answer** (errors too) carries `Claktory-Signature: b64(sig)`, the
  service key's signature over
  ```
  "claktory-account response v1\n" STATUS "\n" METHOD "\n" PATH_AND_QUERY "\n" hex(sha256(request body)) "\n" hex(sha256(response body))
  ```
  with STATUS the HTTP status in decimal (`200`), so an answer can't pass
  for another status's.
- **The backend key**: Ed25519, made by the Claktory, given at sign-in
  (`backend_key`). Requests marked *signed* carry
  - `Authorization: Bearer <machine_token>`
  - `Claktory-Time: <unix seconds>`
  - `Claktory-Signature: b64(sig)`, the backend key's signature over
    ```
    "claktory-account request v1\n" METHOD "\n" PATH_AND_QUERY "\n" TIME "\n" hex(sha256(request body))
    ```
  A time more than 300 s from the service's is refused (`401 clock_skew`, with
  `server_time`), and so is a signature already seen (`401 replayed`).
  A token without its key is useless. Signatures are deterministic, so the
  same request twice in one second is refused as `replayed`: a retry signs
  again with the time then.
- **A device's account key**: Ed25519, made by the app on a device (a phone,
  a laptop), given at its sign-in (`account_key`). Requests marked *device
  signed* carry `Authorization: Device <b64(account key)>` with the same
  `Claktory-Time` and `Claktory-Signature` as signed requests, by the
  account key, over the same bytes; the same `clock_skew` and `replayed`.
- **A device assertion**: `b64(payload) "." b64(sig)`, where payload is the
  JSON `{"v": 1, "account_id", "account_key", "device_key": "<64 hex>",
  "iat", "exp"}` (exp = iat + 3600) and sig the service key's signature over
  `"claktory device assertion v1\n" ‖ payload`. It says that whoever holds
  the endpoint key `device_key` (an iroh endpoint id) is signed in to the
  account, through the device with `account_key`. A Claktory checks it
  offline with its pinned service key, that the account is its own and that
  `device_key` is the key the device connected with, with 60 s of leeway on
  the times (`protocol::verify_device_assertion`).
- **A Claktory's word for a device** (#546): `b64(payload) "." b64(sig)`,
  where payload is the JSON `{"v": 1, "account_id", "claktory_id",
  "account_key", "request_id", "iat"}` and sig the Claktory's backend key's
  signature over `"claktory allowed device v1\n" ‖ payload`. It says that
  the device with `account_key` is allowed on that Claktory now, for the
  approval of `request_id` only. A Claktory makes one only for a paired,
  allowed device that asks over its own tunnel connection (a Person
  connection, never a Tool's), and only for the account key that device
  proved on that connection with its own device assertion. It's good for
  120 s from `iat` (the service's clock, with the same 120 s either way).
- **The service share** `S` (32 bytes) = HMAC-SHA256(K_share,
  `"claktory share v1" 0x00 claktory_id 0x00 u64be(epoch)`). Never stored;
  only ever sent sealed.
- **Sealing** to the Claktory's one-time X25519 key `eph_pub`: the service
  makes a one-time X25519 key `epk`, then
  - `key = HKDF-SHA256(ikm = X25519(e, eph_pub), salt = epk ‖ eph_pub, info = "claktory share seal v1")`
  - `sealed_share = b64(epk(32) ‖ nonce(24) ‖ XChaCha20-Poly1305(key, nonce, S, aad))`
  - `aad = "claktory share v1" 0x00 claktory_id 0x00 u64be(epoch)`

  An `eph_pub` that gives an all-zero shared secret is refused.

## Identifiers

- `claktory_id`: made by the Claktory, random, 16–64 of `A-Z a-z 0-9 _ -`.
- `name`: the Claktory's name, shown on claktory.com/account and in emails;
  control characters, what could reorder or hide text (direction marks,
  zero width and other invisible characters; a zero width joiner or a
  variation selector only inside an emoji is kept) and anything that looks
  like a link are removed, then it's cut to 40 characters. Names kept from
  before are cleaned the same way.
- `version`, `platform`: up to 40 characters; platform like `macos-arm64`,
  `linux-x86_64`.
- Endpoint ids: iroh endpoint ids, 64 hex characters.
- A device's `name`: what it's called ("Matt's iPhone"), tidied as a
  Claktory's name.

## Endpoints

### `GET /.well-known/claktory-account`
`{"service": "claktory-account", "api": 1, "version": "0.1.0", "service_key": b64, "service_key_statement": {"text": "…", "signature": "ROOT_ID:…"}}`
(`service_key_statement` is newer, and left out by a service without one.)

### `POST /v1/sign-in/start`
```json
{"email": "…", "claktory_id": "…", "name": "Mac mini", "backend_key": b64, "version": "v0.1.9", "platform": "macos-arm64"}
```
Emails a 6-digit code (it works for 15 minutes, 5 tries), from
`code@<mail domain>` (`code@auth.claktory.com`). Answers the same whether or
not the account exists: `200 {"request_id": "…", "expires_in": 900, "code_from": "code@auth.claktory.com"}`
(`code_from`, the address the code comes from, is newer: a client reads its
absence as unknown).
Errors: `400 invalid_email` (not an address, or one with an invisible
character that changes how it reads, such as U+202E or a zero-width space),
`400 invalid_request`, `409 backend_key_retired` (a key its Claktory signed
out with: no code is sent; make a new backend key and start again),
`403 review_account` (a review email, from a Claktory other than the
review box: see the review accounts below), `429 rate_limited`
(per email 5 an hour and 20 a day, per IP 30 sign-ins a day),
`503 email_unavailable` (the day's email cap is reached, or the mail
provider didn't send it: it failed or refused, or the address is on its
suppression list or bounced).

### `POST /v1/sign-in/verify`
```json
{"request_id": "…", "code": "482913", "eph_pub": b64}
```
Makes the account if it's new, and registers the Claktory (or, signing in
again, gives it a new token, backend key and epoch, and undoes a removal).
It may carry `Claktory-Time` and `Claktory-Signature` (no token), signed as
a signed request by the backend key the Claktory has now: that proves it's
the same Claktory, which then moves from another account it signed out of
rather than `409 claktory_taken`. Signed with another key it proves nothing;
a time that's off is `401 clock_skew` (with `server_time`) and a signature
seen before `401 replayed`, each leaving the code to use again.
`200 {"account_id", "email", "claktory_id", "machine_token", "epoch", "sealed_share", "service_key", "recovery_key"}`
(`recovery_key`: the account's recovery key, below, or `null` while it has
none; newer, so a client reads its absence as none).
Errors: `400 wrong_code` (`attempts_left`), `410 code_expired` (expired, or
out of tries: start again), `409 claktory_taken` (that id belongs to another
account), `403 too_many_claktories` (10 per account), `409
backend_key_retired` (its Claktory signed out with that key after the
sign-in started; the code is spent), `403 review_account` (a review email,
and the verify isn't signed by the review box's key, or that key changed
since the start; the code is spent),
`400 invalid_request`.

### The review accounts (`--review-account`)
For the stores' reviewers, who need sign-in details that work at any time,
from anywhere, without a one-time code. Off unless the service is started
with `--review-account FILE` and FILE is there (the operator's
`review-account off` removes it). FILE (a systemd credential, `chmod 600`:
one others may read stops the service) is one line,
`<email> <salt> <sha256(salt || code), hex>`, with the salt (16 or more
letters and digits) taken as the text it is:
`printf '%s%s' "$salt" "$code" | sha256sum`. The service never holds the
code, and the email is a secret too: no mailbox, never logged (log lines say
"review account"), and never a `--vouch-claktory-email` (the service won't
start with both).

For that email (after the usual normalisation), every sign-in that takes a
code (a Claktory's, a device's, the web pages', Delete account's among them)
works as above, with the same request, 15 minutes, 5 tries, limits and
answers, except:
- no code is emailed, and nothing else is sent to it (unlock and move
  notices included), and its unlocks are recorded as not emailed, so its
  account page never says one was; the code is the fixed one;
- no per-email limits (5 sign-ins an hour, 20 a day): they're for the
  emails sign-ins send, and a reviewer may sign in on many devices. The
  per-IP limit (30 a day) stays, and so does the lock below;
- 5 wrong codes in an hour, counted by the email and by the address they
  come from, across sign-ins, lock it for the rest of the hour: every code,
  the right one too, is `400 wrong_code`, and a new start is `429
  rate_limited`;
- each sign-in with it logs one line, `review sign-in: <route>, from
  <region, country>` (`claktory`, `device` or `web`; the place from the
  GeoIP file, never the IP).

There may be two (#319), one per store (App Store and Google Play), each
rotated on its own: `--review-account` given twice, each FILE its own email
(the service won't start with more than two, or two with one email).

Neither is a relay credential (Fugo 34608):
- a Claktory signs in with a review email (`POST /v1/sign-in/start` and
  its verify) only with the review box's backend key,
  `--review-claktory-key FILE` (one line, base64url, as `backend_key` is
  sent; others may read it). Any other key is `403 review_account`, and so
  is every one while FILE isn't there. Since the key is public, the verify
  must also be signed by it (`Claktory-Time` and `Claktory-Signature`, no
  token, as factoryd signs every verify): unsigned or signed by another key
  it's `403 review_account` and the code is spent. A review account's
  Claktory moves (`POST /v1/move`) to no other key, and one under another
  key (signed in before the pin) gets no relay token (`POST
  /v1/relay/token`: `403 review_account`). Since the box's key is pinned,
  it isn't retired for this: after a reviewer signs the box out
  (`POST /v1/claktories/sign-out`) it signs in to a review email again with
  the same key, its verify signed as above; any other retired key is
  still `409 backend_key_retired`, and with any email but a review one so
  is the box's;
  nor does it join with no code
  (#546): `POST /v1/claktories/authorize/start` for a review email from any
  other key is `403 review_account`, and the poll checks it again before it
  registers;
- the web pages don't remove a review account's Claktories: `/account`
  shows no Remove, and `/account/remove` answers `403` with a page saying
  so. Delete account works as for any account (Apple's review needs it):
  the account comes back at the next sign-in, and only the review box
  signs a Claktory in to it.

A service for the store reviewers alone (`--review-only`, such as
review-account.claktory.com) signs in no one else: every sign-in start
(`POST /v1/sign-in/start`, `POST /v1/devices/sign-in/start` and the web
page's) with an email that isn't a review account's is `403 review_only`,
and nothing is sent or made. A Claktory binds a device (`POST
/v1/devices/vouch`) only when it's the review box (any other key is `403
review_account`, an account that isn't a review one's `403 review_only`).
It vouches for no pipe identity (`--vouch-claktory-email` is refused with
it).

It's an ordinary account otherwise. Every other email is unchanged, and the
fixed code opens no other email's sign-in.

### `POST /v1/share` (signed)
`{"eph_pub": b64, "epoch": 4}` → `200 {"epoch", "sealed_share"}`.
After a restart. `epoch` is optional: without it, the current epoch's share;
with it, that epoch's, which may be the current one or the one before it
only (else `400 invalid_request`): a backend signed in again while its vault
was locked needs the old share once, to reseal its vault under the new one. Each release is recorded with the IP (kept 30 days) and
whether the account was emailed about it ("Mac mini unlocked its secrets"; not when the email couldn't be sent), which happens only when it's unusual (#412):
- from a network none of this Claktory's releases in the last 30 days came from (an IPv4 /24, an IPv6 /48; an IPv4 address
  mapped into IPv6 counts as the IPv4 one), which also covers the first release after 30 days or more without one;
- or asking for the epoch before the current one after the current one's share was released (a copy of its disk from before
  it last signed in).
The first release after the Claktory signs in (`registered_at`, set at each sign-in) is quiet when it comes within 15 minutes
of it: the person has just proved their email. Restarts where it runs, and the sign-in's own old-epoch, current and retried
releases, email nothing. A mail outage still releases the share. Errors: `401 unauthorized`,
`403 revoked` (removed at claktory.com/account), `429 rate_limited` (one a
minute).

### `POST /v1/check-in` (signed)
At start, then hourly while running. Everything but `version` and
`platform` is optional (a check-in without it still works):
```json
{
  "version": "v0.1.9",
  "platform": "macos-arm64",
  "counts": {"agents": 12, "projects": 3, "devices": 2, "pipes": 1, "secrets": 4, "monitors": 2},
  "setup": {"model_connected": true, "first_run": true},
  "devices": [
    {"platform": "macos", "kind": "laptop", "app_version": "v0.1.16", "count": 1},
    {"platform": "ios", "kind": "phone", "app_version": "v0.1.16", "count": 1}
  ],
  "periods": [
    {
      "id": "p-01HZX…",
      "from": 1763643600,
      "to": 1763647200,
      "usage": [
        {"provider": "anthropic", "model": "claude-opus-4-8", "model_name": "Claude Opus 4.8", "requests": 41,
         "input_tokens": 52000, "output_tokens": 9100, "cache_read_tokens": 1830000, "cache_write_tokens": 64000}
      ],
      "activity": [
        {"hour": 1763643600, "agent_minutes": 95, "agents_working": 3, "runs": 7}
      ],
      "devices_connected": 2,
      "health": [
        {"version": "v0.1.16", "rolled_back": 1, "crashes": 0}
      ]
    }
  ]
}
```
- `counts`: how many agents, projects and paired devices the Claktory has now;
  newer Claktories also its pipes, secrets and active monitors (0 when left
  out). Claktory sends `secrets` only roughly, as 0, 1, 10 or 50 (at least
  that many).
- `setup`: the steps of setup it has reached, each true for good once
  reached: `model_connected` (a model provider signed in), `first_run` (an
  agent ran).
- `devices`: its paired devices that have connected (this computer's own app
  among them), counted by `platform` ("macos", "ios", "android"…), `kind`
  ("desktop", "laptop", "phone", "tablet") and `app_version` ("v0.1.16",
  "dev"), each a label (1–40 of `A-Z a-z 0-9 . _ + -`, "unknown" when the app
  didn't say), at most 100 entries; never a device's name. Replaces the
  previous check-in's (an empty list: none now); left out, the previous
  list stays.
- `periods`: what happened since the last accepted check-in. The Claktory
  makes a period when it checks in, keeps the ones not yet accepted (offline,
  say) and sends them all with its next check-in, oldest first, 400 at most
  per check-in. A `200` means every period sent is recorded: drop them. A
  period sent again (its answer was lost) is recorded once, by its `id`.
  - `id`: made by the Claktory, unique among its periods, 16–64 of
    `A-Z a-z 0-9 _ -`; `from` < `to`, unix seconds, at most 31 days apart.
  - `usage`: model calls in the period, one entry per provider and model
    (1–100 of `A-Z a-z 0-9 . _ : / @ + -` each), at most 200; token counts as
    the provider reported them. `model_name` (optional) is the model's name as
    the app shows it, 1–100 characters, for the account page.
  - `activity`: per UTC hour the period touches (`hour` a multiple of 3600,
    from the hour `from` is in up to `to`): `agent_minutes`, the minutes agents
    spent working, summed over agents; `agents_working`, the most working at
    once; `runs`, the runs started (a prompt or event through to the agent's
    reply). Kept by the hour for 90 days, then by the UTC day (minutes and
    runs summed, `agents_working` the day's most), as Download My Data's
    `activity` and `activity_days` show.
  - `devices_connected` (optional): how many of its paired devices connected
    in the period.
  - `health` (optional): per backend `version` (a label; "unknown" when the
    supervisor couldn't tell), at most 20: `rolled_back`, how often an update
    to it didn't start and the supervisor went back, and `crashes`, how often
    it stopped without stopping cleanly (a crash, or the computer losing
    power). Added up across periods.
  - A period that's out of range (ends in the future, starts more than 90
    days ago, a malformed id, an hour outside it, more `agent_minutes` than
    `agents_working` × 60, a value no Claktory could have) is left out and
    counted in `periods_ignored`; the rest are recorded. Don't send it again.
- `removed_since` (E11-8): the `removed_cursor` of the last answer, as it
  was, or `""` for none yet. The answer then lists the account's devices
  removed since (lost, stolen, given away), so the Claktory unpairs any of
  its paired devices with one of those keys, including those it couldn't
  hear of while it was off. Left out, the answer leaves them out.

`200 {"relays": ["https://relay-eu.claktory.com"], "server_time": 1763647200, "epoch": 4, "periods_recorded": 1, "periods_ignored": 0, "recovery_key": {…} | null}`
(relays empty until Claktory runs its own; `epoch` is the current one, so a
backend notices a new one it missed; `periods_recorded` counts the periods
new to the service; `recovery_key` is the account's recovery key, below, or
`null` while it has none: newer, a client reads its absence as none). Also, when there's something to say:
- `authorizations_waiting`: `["<id>"]`, the account's computer asking to
  join, waiting for the person's approval (#546), by id only, as
  `GET /v1/claktories/authorizations` gives it.
- `removed_device_keys` and `removed_cursor`, for a check-in that sent
  `removed_since`: the account keys of the account's devices removed since
  that cursor (all of them for `""`, a cursor it can't read, or one from
  another account, as after a move), keys only, oldest first; and the
  cursor to send next time, an opaque word. Removals in the few minutes
  before the cursor come again, so one may be listed twice: unpairing is
  the same either way.

Updates the Claktory's last contact, version,
platform, counts, setup and devices. The service also notes where the request came from:
country, region and city, from its IP with an offline GeoIP file, keeping
only the place, never the IP.
Errors: `401 unauthorized`, `403 revoked`, `400 invalid_request` (malformed,
a count above 1,000,000, a label out of form, more than 100 kinds of
device, or more than 400 periods).

### `GET /v1/stats/public`
For anyone, no sign-in:
`200 {"claktories": 1234, "tokens_total": 1000000000000, "input_tokens": …, "output_tokens": …, "cache_read_tokens": …, "cache_write_tokens": …, "since": 1763600000}`:
Claktories signed in; tokens all Claktories have used, as their check-ins
reported them (kept when an account is deleted): `tokens_total` is the sum
of the four kinds after it; and since when (the first sign-in). Counted at most
once a minute; `Cache-Control: public, max-age=300` and
`Access-Control-Allow-Origin: *`, for a counter on claktory.com.

### `PUT /v1/endpoints` (signed)
`{"backend": "<64 hex>", "devices": ["<64 hex>", …], "name": "Mac mini", "color": "blue", "relays": ["https://…"]}` → `200 {"count": 3}`.
Replaces this Claktory's iroh endpoint ids for the relay allowlist (20 at
most: `400 too_many_endpoints`). `name`, `color` and `relays` (newer, each
optional) are the Claktory's own name and color and the relays its pairing
codes give, for devices that find it through the account: kept until it
sends them again, the name tidied as at sign-in, a color that isn't a
label (up to 40 of `A-Z a-z 0-9 . _ + -`) and relays that aren't http(s)
URLs (200 characters at most, 8 kept) left out rather than refused.
Errors: `401`, `403 revoked`.

### `POST /v1/move` (signed)
A Claktory moved to another computer (#217): its new copy changes its
credentials, so the old copy's no longer work.
```json
{"backend_key": b64, "machine_token": b64, "name": "cloud-box", "version": "v0.1.15", "platform": "linux-x86_64", "from": "Mac mini"}
```
Signed with the token and backend key it has now; `backend_key` and
`machine_token` (32 random bytes, which the Claktory chooses) replace them
at once. The epoch, and so the share, stays the same. `name` is the new
computer's name (tidied as at sign-in), `from` the old one's, for the email.
`200 {"epoch"}`. The account is emailed ("Mac mini moved to cloud-box").
A Claktory whose answer was lost tries again with the old pair, gets `401
unauthorized`, and checks whether its new pair works with a check-in.
The devices it vouched for (`/v1/devices/vouch`), apps on the computer it
left, are signed out.
Errors: `400 invalid_request` (a key or token that isn't 32 bytes, or a
token already in use), `401`, `403 revoked`, `403 review_account` (a review
account's Claktory, to a key other than the review box's), `429
rate_limited` (10 a day).

### `POST /v1/claktories/sign-out` (signed)
`{}` → `200 {}` (#524): the Claktory signs itself out, before it forgets its
sign-in. Its registration ends as a removal at claktory.com/account does: its
app grants end (a grant holds only under its registration's epoch, and the
user-apps worker drops them), it gets
no more pipe-identity statements or relay tokens (those given run out: a
week for either), its endpoints leave the relay allowlist, and the
account's devices no longer list it. Unlike a removal, its token no longer
matches anything, so every call with it is `401 unauthorized` (never `403
revoked`), and its backend key is retired for good: a sign-in with it is
`409 backend_key_retired` (except the review box's pinned key, which signs
in a review email again: see the review accounts below), and it proves
nothing at verify. The devices it
vouched for (`/v1/devices/vouch`) are signed out as `/v1/devices/sign-out`
does, and its vouches not used yet stop working (#529). Signing in again
with a new backend key, the same Claktory id is registered again, at the
next epoch, as after a removal. Also for a Claktory removed already. A
sign-out that's answered `401 unauthorized` happened already (its answer was
lost), or the Claktory signed in again since: nothing's left to do.
Errors: `401`.

### The account's recovery key (#239)
One recovery key covers every Claktory of the account
(`coordination/security/recovery-and-sign-in.md`, part 1). The person saves
its private half once, on the Claktory that made it, which then forgets it;
each Claktory of the account seals its own vault key to the public half, as
one more way in. The service keeps only the public half, as the account's,
and never sees the private one. Only a signed-in Claktory sets or changes
it; never a device, the web pages or the service itself.

**The statement.** The Claktory that makes a key signs it with its backend
key: `b64(payload) "." b64(sig)`, payload the JSON
`{"v": 1, "account_id", "claktory_id", "public_key": b64(32 bytes), "replaces": b64 | "", "device_key": b64, "iat"}`
and sig the backend key's signature over
`"claktory recovery key v1\n" ‖ payload`
(`protocol::sign_recovery_key`, `verify_recovery_key`). `public_key` is the
key pair's public half (X25519, 32 bytes, how it's made from the saved key
is factoryd's); `replaces` the public half it replaces, `""` for the
account's first; `iat` when it was made (unix seconds).

**A device's approval** (Fugo 47881, 48996): every key, the account's first
too, is made from the app, on a device the person uses, which signs the same payload
with its account key: `device_key` is that key (Ed25519, as the device
signed in with) and `device_sig` = `b64(sig)` over
`"claktory recovery key device v1\n" ‖ payload`
(`protocol::sign_recovery_key_device`, `verify_recovery_key_device`), so
one Claktory's backend key alone can neither plant the account's first key
nor change it. The service checks the signature but can't vouch for the device: each
Claktory seals to a key by itself only for a device it paired itself (the
first key as a change), and warns otherwise.

**What every answer gives** (`recovery_key`):
```json
{"public_key": b64, "statement": "b64(payload).b64(sig)", "device_sig": b64, "claktory_id": "…", "claktory_name": "Mac mini", "backend_key": b64, "set_at": 1763647200,
 "history": [{"public_key", "statement", "device_sig", "claktory_id", "claktory_name", "backend_key", "set_at"}, …]}
```
the statement as the Claktory that set it sent it, with the device's
signature; that Claktory's id and its backend key when it set it (to
check the statement with); its name as `GET /v1/claktories` gives it now
(`claktory_name`, `""` once it's no longer the account's: a Claktory has no
other way to list the account's, Giorno 49024); when the service took it; and `history`, the
account's keys before it, newest first, 9 at most (each without a
`history` of its own), so a Claktory that was off through several changes
walks back from this key to the one it sealed to, checking each link.
A Claktory compares `public_key` with the one it sealed to: the same,
nothing to do; a chain of statements back to it, each approved by a device
it paired itself, is a new key to seal to (and to note in History);
anything else is the warning (part 1, points 3 and 6). Which keys it
trusts is factoryd's: the service's word on a Claktory's backend key is
only the service's.

#### `PUT /v1/account/recovery-key` (signed)
`{"statement": "b64(payload).b64(sig)", "device_sig": b64}` sets the
account's recovery key, or changes it. The statement must check with this
Claktory's backend key, name this Claktory and its account, have `v` 1 and
an `iat` within 300 s of the service's time, and a `public_key` of 32
bytes, not all zero. It must carry `device_key` and a `device_sig` that
checks with it, the account's first key too. It replaces
only the key it names: `replaces` must be the account's public key now
(`""` while it has none), so two Claktories making a key at once can't
undo each other. The same `public_key` as the account's now is answered as
set (a retry whose answer was lost).
`200 {"recovery_key": {…}}`, as above.
Errors: `400 invalid_request` (the statement doesn't check, names another
Claktory or account, is out of time, its key is malformed, or it replaces
a key without a device's signature that checks), `401`, `403 revoked`,
`409 recovery_key_changed` (`replaces` isn't the account's key now: the
answer's `recovery_key` is the one it has, absent while it has none), `429 rate_limited`
(10 a day per account).

The key stays with the account when the Claktory that set it signs out or
is removed, and goes when the account is deleted.

### `POST /v1/pipe-identity` (signed)
Verified pipes: the service's word, for the Claktories this one has pipes
with, that whoever holds its pipe key is a Claktory of its account.
```json
{"endpoint_id": "<64 hex>", "time": 1795183320, "proof": b64}
```
`endpoint_id` is the Claktory's tunnel key (its iroh endpoint id, the key
its pipes pin), and must be the `backend` it registered with `PUT
/v1/endpoints`. `proof` is that key's own Ed25519 signature over
`"claktory-pipe-peer/1 proof\n" claktory_id "\n" endpoint_id "\n" time`
(`endpoint_id` in lower case; `time` within 300 s of the service's clock),
so the service vouches only for a key the asking Claktory holds, and a
proof serves no other Claktory or later.
`200 {"statement", "expires_in": 604800}`. The statement is
`b64(payload) "." b64(signature)`, the service key's signature over
`"claktory-pipe-peer/1\n" ‖ payload`, the payload JSON:
```json
{"v": 1, "label": "claktory-pipe-peer/1", "service": "https://account.claktory.com", "service_key": b64,
 "endpoint_id": "<64 hex>", "account_id": "…", "email": "ana@example.com", "iat": 1795183320, "exp": 1795788120}
```
Nothing in it is what the Claktory says of itself (no names), and it
vouches for the Claktory's account and its email (confirmed with a code at
sign-in), not for the person. It lasts a week; the Claktory asks again
about once a day, and a signed-out or removed one, or one whose account is
deleted, gets none, so its peers' verification ends by expiry.
A peer checks it with `verify_pipe_peer` (`protocol.rs`): the signature
with the service key it pinned at sign-in (never the payload's
`service_key`, which must name that same key), the label, `v`, that
`endpoint_id` is the pipe's pinned peer key, `exp - iat` at most a week,
the time (60 s of skew) and an email in printable ASCII, 4096 bytes at most.
Errors: `400 invalid_request` (a malformed endpoint id, a proof that
doesn't verify, or a time more than 300 s off), `401`, `403 revoked`, `403
wrong_endpoint` (not this Claktory's registered backend endpoint, or none
registered yet), `403 unsupported_email` (the account's email isn't
printable ASCII, so it can't be shown to others without look-alikes, or
it's at claktory.com or a subdomain, which would read as Claktory's staff,
unless the operator allowed that address with `--vouch-claktory-email`;
that account stays unverified), `429 rate_limited` (48 a day).

### `POST /v1/reports/ai` (signed, or not)
Report this reply: a person sends one of their agents' (or chats') replies
to Claktory's team, as their app's sheet showed it before they sent it.
Signed by a signed-in Claktory, unsigned by one that isn't.
```json
{"text": "…", "model": "Claude Opus 4.5", "version": "v0.1.30", "platform": "macos-arm64", "note": "…"}
```
- `text`: the reply, the vault's values hidden, at most 16384 bytes (cut on
  a character's boundary by the Claktory, `ai_report_text`); not blank.
- `model`: the model's name, or its id when it's no longer listed; up to 100
  characters. `version`, `platform`: up to 40. All three are one line,
  with no control or format characters, and not blank.
- `note`: optional, as `ai_report_note` leaves it (no control characters
  but line breaks and tabs, no format characters, trimmed), at most 1000
  characters.
- No other field: an unknown one is refused, and so is a body over 40 KB
  (a reply full of line breaks and quotes is twice its size in JSON).

`200 {"keep_days": 30}`. The service keeps exactly those fields and the hour
the report arrived in (never the second), for 30 days (the hourly purge), for Claktory's team to read
on the server with `claktory-account ai-reports --db FILE` (read only;
`--after ID` and `--most N` page through them oldest first, `--format json`
for a program); no route serves them. Nothing of who sent it is kept with it:
not the address, account, Claktory or key, signed or not. Who sent it
counts only toward the limits, by a hash, which the purge forgets after
two days. It sends no email and reaches no one.
Limits: unsigned, 10 an hour and 50 a day per address; signed, 20 a day per
Claktory (its address's other limits don't count); 2000 a day from
everyone together. Errors: `400 invalid_request`, `401` (a signature that
doesn't verify), `403 revoked`, `429 rate_limited`.

### Devices

A person's devices sign in to the account themselves, to find its
Claktories and connect to them without a pairing code. A Claktory still
decides who gets in: the first device of a Claktory signed in less than 30
minutes ago at once, every other one once the person allows it on a device
already in (or with a pairing code too).

#### `POST /v1/devices/sign-in/start`
```json
{"email": "…", "account_key": b64, "name": "Matt's iPhone", "platform": "ios", "version": "v0.1.13"}
```
Emails a 6-digit code (15 minutes, 5 tries) for signing in on that device,
which works only with that account key. Limits are a Claktory sign-in's,
counted together with them. `200 {"request_id", "expires_in": 900, "code_from"}`.
Errors: `400 invalid_email`, `400 invalid_request`, `403 device_removed`
(this key was removed from that account; no code is sent),
`429 rate_limited`, `503 email_unavailable`.

It may be device signed, by the key in `account_key` (the same headers and
signature as verify; another key is `401 unauthorized`). Signed, it's also
answered `403 key_of_another_account` (no code is sent) when the key last
signed in to another account than this email's, or than a new one's: signed
in there now or signed out since (row 671). A key never spans two accounts,
so neither does its DM leaf (the key). The app makes a new account key and
starts again, as a new device. Unsigned (older apps), it learns
that only at verify, so that a public key alone never tells which account
it's in.

#### `POST /v1/devices/sign-in/verify` (device signed, by the key that started it)
`{"request_id", "code"}` → `200 {"account_id", "email", "name", "vouched"}`, with
the emailed code, or a Claktory's vouch's (`/v1/devices/vouch`). Makes the
account if it's new and binds the account key to it. `vouched` is true when
it was a vouch's code; an emailed code verified by a key a Claktory vouched
for makes it the person's own (`vouched` false), and only that clears it. The service keeps the
account each key last signed in to, past its sign-out, until the account is
deleted (in Download My Data as `device_keys`). Errors: `400 wrong_code`,
`410 code_expired`, `401 unauthorized` (another key, which spends none of
the code's tries), `403 too_many_devices` (30 per account), `403
device_removed` (the key was removed after the code was sent; the code is
spent), `403 key_of_another_account` (the key last signed in to another
account; the code is spent; the app makes a new key and asks for a new
code).

#### `POST /v1/devices/vouch` (signed)
```json
{"account_key": b64, "name": "Matt's MacBook Pro", "platform": "macos-arm64", "version": "v0.1.20"}
```
A signed-in Claktory vouches for the app on its own computer (#529), which
then signs in as a device with no email: `200 {"request_id", "code",
"expires_in": 300}`, for `sign-in/verify`, device signed by `account_key`
(another key is `401 unauthorized`), within 300 s, once. The code is bound
to that key and the Claktory's account; it's kept only as its hash and
never logged, and is 16 random bytes (base64url), never typed. A new vouch
spends the Claktory's earlier code not yet used. The device is then signed
in as any other, shown as "signed in through <the Claktory>" on
claktory.com/account (`vouched_by`, the Claktory's id, in Download My
Data), and removable there or by another device like any. Each Claktory
has one device vouched for at a time: verifying a new one signs out the
one before. Its devices are signed out when it signs out (`/v1/claktories/sign-out`),
signs in again (to this account or another), moves (`/v1/move`) or is
removed; a code it gave is spent then too. A device vouched for that signs
in by email itself is no longer the Claktory's. `name`, `platform` and
`version` are checked as at `sign-in/start`; no email is sent. Errors:
`400 invalid_request`, `401`, `403 revoked`, `403 device_removed` (the key
was removed from this account: never vouched for again), `403
key_of_another_account` (the key last signed in to another account),
`429 rate_limited` (10 an hour per Claktory). `sign-in/verify` answers
as ever, and `410 code_expired` also when the Claktory is no longer the
account's.

#### `GET /v1/devices/me` (device signed)
`200 {"account_id", "email", "name", "vouched"}` (`vouched`: signed in
through a Claktory's vouch, so it may decline a computer's request but not
approve one until it signs in by email; absent from services before it,
read as false), `401 unauthorized` when the key isn't
bound (never signed in, or signed out), or `403 device_removed` when it was
removed (at claktory.com/account or by another device). Every device-signed
call answers so: the signature, its time and the key's limits are checked
first, so only whoever holds a removed key learns it was removed; a bad,
stale or replayed signature is `401` whatever the key.

#### `POST /v1/devices/sign-out` (device signed)
`{}` → `200 {}`: the key is unbound (also when it wasn't bound), and the
device keys of its assertions leave the allowlist. The DMs' worker is told,
and drops its leaf's KeyPackages, so nobody adds it to a conversation
meanwhile (queued with the sign-out and asked again until it answers, as a
deleted account's purge is); the account's other devices see it in `signed_out`
of `GET /v1/apps/dms/keys/<account>` until it signs back in or they remove it.

#### `POST /v1/devices/remove` (device signed)
`{"account_key": b64}` → `200 {"removed": true}`: another device of the
same account (lost, stolen, given away) is signed out, as removing it at
claktory.com/account does: its key is unbound, so this service and the
apps behind it (DMs' worker) refuse it from then on (this service with `403
device_removed`, the worker `401 unauthorized`), and
the device keys of its assertions leave the allowlist; the DMs' worker drops
its KeyPackages, as at sign-out. A DM device's leaf id is its account key. The key is also remembered for good, as when it's
removed at claktory.com/account (never when a device signs itself out): it
never signs in to this account again, even with a right code, and is
answered `403 device_removed` (message: "This device was removed from your
account. Sign in again to start over as a new device."). The app then
deletes what it kept for that account (its DM store) and makes a new account
key, which signs in as a new device and joins DMs only through a hand-off
from a device already in. Other accounts are closed to it
too (`403 key_of_another_account`): it last signed in to this one. The removed keys are in Download My Data, and go when the account is
deleted. `{"removed": false}` when that key isn't (or is no longer) one of
this account's devices, so a retry is no error, and another account's
devices are never touched; the key is remembered all the same (a device
that signed itself out first stays out). Errors: `400 invalid_request` (not a
key, or the caller's own: that's sign-out), `401 unauthorized`, `429
rate_limited` (10 an hour per device).

#### `GET /v1/claktories` (device signed)
`200 {"claktories": [{"claktory_id", "name", "color", "machine", "platform", "version", "endpoint_id", "relays": [], "last_contact_ms", "fingerprint"}]}`:
the account's Claktories that aren't removed, newest contact first. `name`
and `color` are the Claktory's own (until it sends them, its computer's name
and ""); `machine` is its computer's name; `endpoint_id` and `relays` are what
its pairing codes give (`e=`, `r=`), empty if it never registered.
`fingerprint` is `hex(sha256(backend key))[..16]`, as a request to join
showed it: a device that approved a computer joining connects only to the
Claktory with that request's fingerprint.

#### `POST /v1/devices/assertion` (device signed)
`{"device_key": "<64 hex>"}` → `200 {"assertion", "expires_in": 3600}`, for
any endpoint key the signed-in device uses: the tunnel key it connects to
one Claktory with (a device may use one per Claktory), or the one it uses
for a transfer, such as a DM history transfer's (a fresh one each time).
60 an hour per account key. Its `device_key` goes on the
relay allowlist for a day after its last assertion. Errors: `400
invalid_request`, `401 unauthorized`, `429 rate_limited`.

### Adding a computer with the person's approval (#546)

A computer an agent sets up (a server) signs in to the account with no
code anywhere: it asks, the service shows the person what it saw on their
devices, and the person approves it on one of them. Once the account has a
device that may approve (below), an emailed code alone no longer signs in a
further Claktory either: its verify waits for the same approval (path 4b).

**Who may approve**: a device signed in to the account by email itself (never
one a Claktory vouched for, `/v1/devices/vouch`) that is, today, an allowed
device of one of the account's Claktories (its word, above, sent with the
approval); and, once the account has a DM identity set up before the request
by a device that wasn't vouched for, a device on the account's current
signed DM device list too. An identity whose maker the service never
learned (set up before it kept who did) doesn't restrict this. Approving takes the device owner's own
authentication on the device (Face ID, Touch ID, the passcode or the login
password), never a notification, a link or the Claktory: the app's part.

**One at a time**: an account has at most one request waiting. Another
start (or a verify that waits, below) while one waits cancels both, and
both say so: two computers asked at once, so neither was added; start again.

#### `POST /v1/claktories/authorize/start` (signed by the key it names, without a token)
```json
{"email": "…", "claktory_id": "…", "backend_key": b64, "name": "hetzner-box", "version": "v0.1.21", "platform": "linux-x86_64"}
```
with `Claktory-Time` and `Claktory-Signature` by `backend_key` (no
`Authorization`). Asks the account's devices to approve this computer for 10
minutes. Emails the person a heads-up with no code and no link that
approves anything. `200 {"request_id", "expires_in": 600, "interval": 5}`.
Errors: `400 invalid_email`, `400 invalid_request`, `401` (not signed by
`backend_key`), `403 review_account` (a review email, from a key other
than the review box's: nothing waits), `409 backend_key_retired`, `409
no_device_to_approve` (the
account has no Claktory signed in or no device that may approve: sign in on
your own computer with the emailed code instead), `409 two_at_once` (another
computer's was waiting: both are cancelled; one the same computer has
waiting, with the same kind, `claktory_id` and `backend_key`, is replaced by
the new one instead, and its poll answers `410 expired_token`; it isn't
listed in `ended`), `429 rate_limited` (5 an hour per email,
10 an hour per IP), `503 email_unavailable`.

#### `POST /v1/claktories/authorize/poll` (signed by the start's key, without a token)
`{"request_id", "eph_pub"}`, at most every `interval` seconds. While it
waits: `409 authorization_pending`. Approved: what sign-in verify answers
(`account_id`, `email`, `claktory_id`, `machine_token`, `epoch`,
`sealed_share`, `service_key`), plus `first_device`: the account key of the
device that approved, the only one the new Claktory lets in at once (for 30
minutes; not the generic first-device window). Spent then: polled again,
`410 expired_token`. Errors: `401` (another key), `403 access_denied` (the
person declined), `409 two_at_once` (cancelled: another computer asked at
the same time), `410 expired_token` (10 minutes passed, spent, or replaced
by the same computer asking again; an
approved request not polled within 10 minutes of its expiry too), and
sign-in verify's `409 claktory_taken`, `403 too_many_claktories`, `409
backend_key_retired`, and `403 review_account` (a review email's request
under a key other than the review box's: ended, never registered).

#### Email-code sign-in once the account has a device (path 4b)
`POST /v1/sign-in/verify` with a right code, for an account that has a
Claktory signed in and a device that may approve, answers `409
authorization_pending` with `request_id`, `expires_in` and `interval`: the
code is spent, the request now waits for the person's approval as a
start's does (replacing one the same Claktory, with the same key, had
waiting), and the Claktory polls as above. The account's first
Claktory, and a Claktory signing in again to its account with the backend
key it has there now (proven as for a move), are signed in by the code
alone.

#### `GET /v1/devices/authorizations` (device signed)
`200 {"authorizations": [{"id", "kind": "claktory", "state": "waiting" | "two_at_once" | "approved" | "declined", "started", "expires_in", "seen": {"ip", "network", "place"}, "says": {"name", "platform", "version"}, "fingerprint", "may_approve", "answered_by"?, "answered_at"?}]}`:
the account's request waiting, if any, and those cancelled or answered in
the last 10 minutes (so a card can say why it ended, on every device). One
answered says `"approved"` (whether or not the computer has polled since)
or `"declined"`, with `answered_by`, the name of the device that answered,
cleaned as `says.name` is ("" when that device is no longer on the
account), and `answered_at`, when (unix seconds). It carries nothing to act
on: `fingerprint` is "", `may_approve` false and `expires_in` 0, and
deciding it again is `410 expired_token`. `seen` is what the service saw, to lead
the card: the address it came from, its network's owner (`network`, such as
"Hetzner Online GmbH"; "" when unknown) and its place ("" when unknown).
`says` is what the computer calls itself, cleaned (printable, at most 40
characters), to show after, labelled as its own words. `fingerprint` is
`hex(sha256(backend key))[..16]`, shown small, and sent back with the
decision. `may_approve` is whether this device signed in by email itself;
the Claktory's word and the DM list are checked when it approves. `kind`
is `"claktory"`: a move's destination is never listed here (see Moves
with an account).

#### `POST /v1/devices/authorizations/<id>` (device signed)
`{"approve": true, "fingerprint", "allowed": "<a Claktory's word>"}`, or
`{"approve": false, "fingerprint"}` to decline (any device of the account
may decline). `200 {}`. Errors: `401`, `403 not_allowed_to_approve`
(vouched for, or no Claktory's word or a wrong one), `403
not_on_messages_devices` (a device with a Claktory's word that isn't on
the account's DM device list, once the person's devices set up its DM
identity before the request: one that signed in by email again has a new
account key, so it's off the list until a device on it adds it in People),
`404 not_found` (not this account's), `409 fingerprint_changed` (not the
computer the card showed), `410 expired_token` (no longer waiting), `503
unavailable` (the DM list couldn't be read: nothing was decided).

#### `GET /v1/claktories/authorizations` (signed)
`200 {"waiting": ["<id>"], "ended": [...]}`: the account's request waiting,
by id only, for a Claktory to ring the bell on the person's devices. The
check-in's answer carries the same list, as `authorizations_waiting`. A
computer joining only: never a move or the account page's (below).

`ended` lists the account's requests to join (never a move, the account
page's, nor the asking
Claktory's own) that stopped in the last 7 days, oldest first, for the Claktory's History: `{"id", "how",
"seen": {"ip", "network", "place"}, "says": {"name", "platform", "version"},
"started", "ended", "answered_by"}`, as the card showed them. `how` is
`approved`, `declined`, `expired` (also one still waiting past its time) or
`two_at_once`; `ended` is when it stopped (unix seconds; for one that ran
out, its expiry, whenever its computer polled); `answered_by` is the name of
the device that approved or declined it, empty otherwise or once that device
is gone. A service from before it sends no `ended`. The service forgets a
request to join, the whole of it, 7 days after it ended (answered or run
out); a move 10 minutes after its expiry.

#### The account page's Delete account and Remove (`--web-approval`)
The account page signs in with an emailed code alone. So with
`--web-approval`, once the account has a device that may approve (a
Claktory signed in, and a device signed in by email itself, as for a
computer joining), its **Delete account**, **Remove** (a Claktory) and
**Remove** (a device) do nothing by themselves: each asks the account's
devices for approval, as a computer joining does (one request at a time,
for 10 minutes; another waiting ends both), and the page shows where it
stands at `GET /account/approval?id=<id>`, looking again every 5 seconds.
`GET /v1/devices/authorizations` lists it with `"kind": "web"` and
`"action"`: `delete_account`, `remove_claktory` or `remove_device`, with
`says.name` the Claktory's or device's name ("" for the account), `seen` the
browser's address, and a `fingerprint` of this request alone. An app that
knows only `"claktory"` shows nothing of it. A Claktory rings for it only
through `web_waiting` (`[{"id", "action"}]`, the action as text and never
the name, oldest first, while waiting and not run out) in
`GET /v1/claktories/authorizations` and in the check-in's answer, never in
`waiting`, `authorizations_waiting` or `ended`, so an older Claktory, whose
apps know only computers joining, never rings for it. It's approved as a computer is, by
a device signed in by email itself with a Claktory's word that it's allowed
there (and on the DM list when that applies), and only then carried out, at
once; declined or run out, nothing changes. Asking counts 5 an hour per
email. An account with no device that may approve, a review account, or a
service without `--web-approval` does it at once, as before.

### Moves with an account (#546 moves)

A move to another computer, with the account, needs no code and no digits:
`factoryd receive --email` asks the service to receive one of the
account's Claktories, the person approves it on a device connected to the
Claktory that moves, that Claktory (the source) takes the move, and the
destination lets only the source's endpoint dial in. The source moves only
on the device's own signed approval, checked against its own devices,
never on the service's word (Giorno 49219, Fugo 49225).

**Never pushed** (Fugo 49225 A): a move request is in no card, bell or
notification: not in `GET /v1/devices/authorizations`, nor in a
Claktory's `authorizations_waiting`. The person finds it deliberately, in
Settings → Move on a device connected to the source (`GET
/v1/devices/moves`). The heads-up email says "move" plainly.

**Start**: `POST /v1/claktories/authorize/start` as above, with `"kind":
"move"`, `"claktory_id": ""`, `backend_key` the destination's receive key
(it signs the polls), and `"receive": {"endpoint": "<64 hex, the same
key>", "relays": ["https://…"]}`. No secret. A move shares the account's
one request waiting with joins (a join and a move at once end both), and
its limits, `no_device_to_approve` and review-email rules. Errors also:
`400 invalid_request` when `receive.endpoint` isn't the receive key.

#### `GET /v1/devices/moves` (device signed)
`200 {"moves": [<as GET /v1/devices/authorizations' entries, "kind": "move", plus "endpoint": "<64 hex>">]}`:
the account's move waiting, if any (and one cancelled in the last 10
minutes). `endpoint` is the destination's receive key, for the device's
approval to name.

#### Approving a move: `POST /v1/devices/authorizations/<id>`
As for a join, with `allowed` the word of the Claktory that moves (the
source is the Claktory whose word it is), and `move_approval`, the
device's own approval, signed with its account key:
`b64(payload) "." b64(sig)`, payload
`{"v": 1, "kind": "move", "request_id", "account_id", "source_claktory_id", "endpoint", "fingerprint", "device_key": b64, "iat", "exp"}`,
sig over `"claktory move approval v1\n" ‖ payload`
(`protocol::sign_move_approval`, `verify_move_approval`). The service
checks that it verifies, that `device_key` is the approving device's,
`request_id`, `account_id`, `endpoint` and `fingerprint` are this
request's, `source_claktory_id` is the word's Claktory, and `exp` is no
later than the request's end; then keeps it as it came. Errors also: `403
not_allowed_to_approve` (no approval, or one that doesn't check).

#### `GET /v1/claktories/moves` (signed)
`200 {"moves": [{"request_id", "receive": {"endpoint", "relays"}, "seen", "says", "fingerprint", "approval", "expires_in"}]}`:
the approved moves whose source is this Claktory, not yet taken. Fetching
spends nothing. `approval` is the device's, untouched: the source checks
it (`verify_move_approval`) and moves only if `device_key` is a device of
its own, paired, confirmed and not removed, and `source_claktory_id`,
`endpoint` and `request_id` are its own and the move's. The check-in's
answer carries their ids as `moves_waiting`.

#### `POST /v1/claktories/moves/<id>/take` (signed)
`{"endpoint": "<64 hex>"}`: the endpoint the source dials from, the only
one the destination lets in. `200 {}`, once, within the request's 10
minutes. Errors: `400 invalid_request`, `404 not_found` (not this
Claktory's move), `409 move_taken` (taken already, this endpoint or
another), `410 expired_token`.

#### The destination's poll
`POST /v1/claktories/authorize/poll` as above: `409
authorization_pending` until the source has taken the move, then `200
{"kind": "move", "source_key": "<64 hex>", "source_claktory_id", "approver": b64}`,
spent then (`410 expired_token` after). Nothing signs in: the moved
Claktory keeps its source's registration. `access_denied`, `two_at_once`
and `expired_token` as for a join.

### `GET /v1/relay/allowlist?since=<version>` (relays only)
`Authorization: Bearer <relay bearer>` →
`200 {"version": 7, "endpoints": ["<64 hex>", …]}`, or
`200 {"version": 7, "unchanged": true}` when `since` is the current version.
Endpoints of Claktories that aren't removed, and the device keys
assertions were made for in the last day (dropped within the hour after),
of devices still signed in. For Claktory's own relays,
later: `claktory-account relay-access` runs beside a relay and answers its
`access.http` checks from this list.

### `POST /v1/relay/token` (signed)
`{"endpoint_id": "<64 hex>"}` → `200 {"token": "…", "expires_at": 1795788120}`
(#450). Claktory's relays carry a packet only when its sender or its
recipient is a signed-in Claktory, which shows it with this token
(`Authorization: Bearer <token>` to the relay, on our relay's entry only).
It works 7 days; a Claktory asks again when under 3 days are left.
- The token is `base64url(P) "." base64url(S)`, unpadded. P is exactly
  `{"v":1,"e":"<endpoint, 64 lower-case hex>","a":"<32 lower-case hex>","iat":<unix s>,"exp":<unix s>}`;
  `a` is the account, opaque: HMAC-SHA256 of its id, cut to 16 bytes, for
  the relays' denylist (`claktory-account relay-token-account` prints an
  account's). S is Ed25519 over `claktory-relay-token-v1`, a zero byte and
  P.
- The relay-token key is derived from `k_share` (HKDF-SHA256, info
  `claktory relay-token v1`), so it's backed up with it; `claktory-account
  relay-token-pubkey` prints its public half for the relays' key file. A new
  `k_share` makes a new key: give the relays both until the old tokens
  expire.
- An account gets tokens for 4 new endpoints a day (UTC) across its
  Claktories, and a Claktory 24 tokens a day; an endpoint that had one
  today gets another without counting.

Errors: `400 invalid_request` (not 64 hex), `401`, `403 revoked` (removed
from its account, or the account is gone), `403 review_account` (a review
account's Claktory with a key other than the review box's), `429
rate_limited`.

### User-level apps: `/v1/apps/…` (signed, or device signed)
Apps a person keeps at the account rather than in a Claktory (DMs first) run
in the user-apps worker, a process of its own with its own database and none
of the service's keys (`crates/claktory-user-apps`, whose README has the
contract). The service authenticates each call and forwards it there, with who
it's from:
- a Claktory's signed request (`Bearer` token), for itself or for one of its
  agents: `?agent=<id>&incarnation=<incarnation>` on the call, which its
  signature covers, both once;
- a person's device-signed request (`Device`), with the account's Claktories
  signed in now and their epochs, and its devices signed in now. A device names no agent.

What the worker answers is passed on only as JSON with an app's status, and
signed like every answer. Without a worker (`--user-apps SOCKET
--user-apps-uid UID`), while it's down, or when what listens there doesn't
run as the worker's user: `503 app_unavailable`.

Since #451 the worker keeps no DM messages: each person's home Claktory
does. A message sent to a conversation, a self group or a channel answers
`410 moved_to_home`; what was kept before stays readable, to be taken once.
What the worker still keeps (commits, a leaf's own Remove, the Welcomes
commits make, KeyPackages, agents' proposal and draft digests, hand-offs) is
held to room (the worker's README, "Room on the account box"):
- `429 rate_limited` past what the sender's entries may take, past what the
  friend they go to may receive, or past one sender's share of that; the
  last two say nothing about the friend. A removal (a leaf's own Remove, a
  commit of only Removes, a move to a new security key) counts but goes
  through, unless it's bigger than one is (64 KiB as sent) or its sender has
  gone 16 MiB past its own room. A leaf's own Remove asked again at the same
  epoch answers the one kept.
- `507 insufficient_storage` while the box's disk is nearly full, a removal
  going on for longer. The service's own writes go on.

Grants (which agent of which Claktory may use what in an app) live with the
app's data:
- `PUT /v1/apps/grants` (signed) `{"app", "agent": {"id", "incarnation"},
  "scopes", "resources": [{"kind", "id"}], "expires_ms"}` → the grant;
- `GET /v1/apps/grants` → `{"grants": […]}`, the Claktory's own (signed) or
  the account's (device signed), live ones only;
- `DELETE /v1/apps/grants/<id>` → `204`, one of the account's (device
  signed) or the Claktory's own (signed).

A grant holds only under the epoch it was made in: signing in again,
signing out or being removed ends it. The worker is told then too, and
drops the grants made under that registration (E11-4: at once for a
removal or a sign-out, within a minute for a sign-in again; asked again
until it hears, `claktory_removed` in its README), with a `groups` event
for the account's devices. Refusals: `400 invalid_request`,
`403 not_granted`, `404 not_found`, `429 rate_limited`. `GET
/v1/apps/whoami` answers with the caller as the worker got it.

A person's own DM identity (device signed only; anyone else `403
device_only`), whose shapes and limits are in the worker's README:
- `GET /v1/apps/dms/me` → profile (name, avatar, revision), privacy
  (`requests_on`, revision) and the friend ID's generation, never the code;
- `POST /v1/apps/dms/me/friend-id/reveal` → `{"code", "generation"}`;
- `POST /v1/apps/dms/me/friend-id/reset` `{"generation"}` → the new code;
- `PUT /v1/apps/dms/me/profile` `{"name"?, "new_avatar"?, "revision"}` and
  `PUT /v1/apps/dms/me/privacy` `{"requests_on", "revision"}` → as `GET me`.
A revision or generation another device changed meanwhile is `409 stale`.

Requests, friends and blocks, device signed only too:
- `POST /v1/apps/dms/requests` `{"code", "action_id"}` → `202` and a
  receipt, the same for every well-formed code, whoever's it is or isn't;
- `GET /v1/apps/dms/requests` → incoming (who asked) and outgoing (receipts,
  `pending` or `accepted`);
- `POST /v1/apps/dms/requests/<id>/accept`, `/decline`, `/cancel`;
- `GET /v1/apps/dms/contacts` (each friend with their `account_id`, whose
  keys the person's devices fetch; requests and blocks never show it),
  `DELETE /v1/apps/dms/contacts/<id>`;
- `POST /v1/apps/dms/blocks` `{"request_id"}` or `{"contact_id"}`, `GET
  /v1/apps/dms/blocks`, `DELETE /v1/apps/dms/blocks/<id>`;
- `GET /v1/apps/dms/declines` (whom the person declined in the last 30
  days), `DELETE /v1/apps/dms/declines/<id>` (reopen: their requests reach
  the person again, and the declined one waits again if it still could);
- `POST /v1/apps/dms/reports` `{"action_id", "request_id"|"contact_id"|"block_id",
  "reason", "note"?, "include_profile"?, "messages"?}` and `GET
  /v1/apps/dms/reports`: reports to Claktory's operators, keeping only what
  the person chose; `messages` (only with `contact_id`, at most 50, oldest
  first) are `{"seq", "text", "from": "you"|"them", "sent_ms"}` as the
  reporter's device shows them, labelled not verifiable for operators;
- `GET /v1/apps/dms/conversations` (the friend in `with`, with their
  `account_id`); `POST /v1/apps/dms/conversations/<id>/messages`
  `{"client_message_id", "contact_generation", "envelope"}`: an MLS
  application message (`{"format": 2, "bytes"}`) in the conversation's
  current group, at most 5 epochs old → `{"message_id", "seq",
  "accepted_ms"}` once stored (a retry answers the same); `409 epoch`
  (`{"epoch"}`, the group's now) for an older one, `409 not_set_up` before
  the group exists, `409 waiting_for_friend` while the group hasn't held a
  device of each of the two people since the message's epoch (nothing
  kept); `GET
  /v1/apps/dms/conversations/<id>/messages?after=|before=&limit=` → a page
  of history, each message's `envelope` and `epoch`;
- end to end (MLS, the worker a delivery service that can't read what it
  relays): the account's keys and device list (`GET /v1/apps/dms/keys/<account>`,
  `PUT /v1/apps/dms/me/keys`, `POST /v1/apps/dms/me/keys/rotate`),
  KeyPackages (`POST`/`GET /v1/apps/dms/key-packages`, `POST
  /v1/apps/dms/key-packages/claim`), groups and their mailboxes (`POST`/`GET
  /v1/apps/dms/groups`, `GET /v1/apps/dms/groups/<id>/messages`, `POST …/commits`,
  `…/proposals`, `…/messages`, `GET …/group-info`), Welcomes (`GET
  /v1/apps/dms/welcomes`, `DELETE …/<id>`), a Claktory's feed of them (`GET
  /v1/apps/dms/claktory/events?since=&wait=`, signed) and hand-offs between
  the person's devices (`POST`/`GET /v1/apps/dms/me/handoffs`, `DELETE …/<id>`);
  shapes in the worker's README, "End to end";
- `GET /v1/apps/dms/sync` → a snapshot and a cursor; `GET
  /v1/apps/dms/sync?since=<cursor>&wait=` → what happened after it, waiting
  up to 25 seconds for something (`410 resync_required`: start again);
  `POST /v1/apps/dms/conversations/<id>/delete`: what the person keeps of
  a conversation, on all their devices (read positions and drafts travel
  end to end, in the person's own group);
- an agent's message is sent only once the person approves exactly it:
  its Claktory proposes it for the agent (`POST
  /v1/apps/dms/conversations/<id>/proposals` `{"client_message_id",
  "contact_generation", "envelope", "agent_name"?}`, signed, with a `dm.send`
  grant, the envelope sealed in the Claktory's own channel group), and only
  the person's device approves (`POST /v1/apps/dms/proposals/<id>/approve`
  `{"revision", "proposal_digest", "envelope"}`: the digest it was shown,
  SHA-256 of the proposal's bytes, and what it showed sealed again in the
  conversation's group; `409 epoch`, `409 not_set_up` or `409
  waiting_for_friend` as for a message)
  or declines; the backend never can;
- `GET /v1/apps/dms/conversations/<id>/agent-drafts` and `DELETE …/<id>`:
  the drafts agents left the person, and closing one.

A Claktory for one of its agents, within the agent's grant (signed, with
`?agent=&incarnation=`), and only these:
- `GET /v1/apps/dms/agent/conversations` (with each one's `group_id` and the
  friend's `account_id`) and `GET
  /v1/apps/dms/agent/conversations/<id>/messages?after=|before=&limit=`
  (`dm.read`): the conversations the grant names, history from the grant on;
- `PUT /v1/apps/dms/conversations/<id>/agent-drafts/<client id>`
  `{"contact_generation", "envelope", "agent_name"?}` (`dm.draft`, the
  envelope sealed in the Claktory's channel): a draft for the person, never
  a send;
- `PUT`/`DELETE /v1/apps/dms/agent/subscriptions/<id>` (`dm.subscribe`).
And for itself, `GET /v1/apps/dms/agent/events?since=<cursor>&wait=`: which of
its agents a new message from the other person should wake (ids only).

### Web: `/account`
Sign in with an emailed code; lists the account's Claktories (name, version,
platform, last contact, its last 5 unlocks with their IP, each emailed one marked "emailed you", and what their
check-ins sent: place, counts, agent hours in the last 7 days, tokens per
model in the last 30); **Remove** a Claktory (what `revoked` means above, the devices it vouched for are signed out, and the user-apps worker drops its agents' grants); the devices signed in
(name, platform, "signed in through <Claktory>" for one its Claktory vouched for, last seen), each with **Remove** (its key is unbound, and never signs in to the account again: `403 device_removed`; the DMs' worker drops its KeyPackages);
**Agents' access**, the grants agents on its Claktories hold in the user-level
apps (agent, Claktory, app, what it may do, how many conversations, since
when), each with **Remove**, asked of the user-apps worker, so it works with
every Claktory off;
**Delete account** (its Claktories' usage and backend versions' health stay only in anonymous totals; their devices are deleted; its user-level apps' data is purged by the user-apps worker, retried until it answers if it's down; `GET /account/delete` opens its confirm step directly, after the emailed-code sign-in if need be, for apps to link to);
**Download my data** (JSON, everything kept about the account). Whoever runs
the service (`--admin-email`) also gets **Usage counts** at `/account/admin`,
the same report as `claktory-account stats` (daily and monthly active
Claktories and 30-day retention, from the days each checked in; totals of
their counts, setup reached, each backend version's rollbacks and crashes,
and their devices by system, kind and app version: totals only, never one
Claktory's), including the emails the mail
provider refused today and yesterday, by why. The first refusal of a kind
each day (the account isn't entitled to send, sending is turned off, the
token is refused, the sending is throttled…) is also emailed to them, and
logged.

### `GET /mark.png`
Claktory's mark, as sign-in emails sent before v0.1.16 showed it from
`--public-url`: a PNG, cached a week, and not counted against the IP's
requests a minute, since mail providers fetch it through a few image proxies.
Emails now draw the mark in HTML and load nothing (Gmail hides remote images).

## Usage export for Charts

`claktory-account stats --db FILE --format charts-json` (#411; without
`--format`, or with `text`, it prints the report as before) prints Claktory's
usage as global counts for Claktory's own "Claktory usage" dashboard in
Charts. It opens the database read only, reads everything in one read
transaction (every number from the same moment) and writes nothing. It takes
no other input: no filter, range, label or query. Errors say what failed,
never what was read.

Its JSON is `{"schema_version": 1, "generated_at_ms": …, "rows": [...]}`, each
row a flat object with exactly these eleven columns (schema version 1):

| Column | |
|---|---|
| `schema_version` | `1`. A reader refuses any other. |
| `generated_at_ms` | When the export ran (the service's clock). |
| `published_at_ms` | When the row's numbers were taken: the export's time for daily rows, the publication's for a month's. |
| `bucket_start_ms`, `bucket_end_ms` | The UTC hour, day or calendar month it counts, end exclusive. |
| `window` | `hour`, `day`, `today`, `rolling7`, `rolling30`, `snapshot` or `month`. `hour`, `day` and `today` are global only. |
| `metric` | One of the metrics below. |
| `dimension` | `none`; `claktory_count` (`snapshot`'s users by their Claktories); `country` (the latest `rolling30`'s, and a month's); or a month's breakdown: `provider`, `model`, `backend_version`, `backend_platform`, `device_platform`, `device_kind`, `app_version`. |
| `label` | `All` with `none`; `1`, `2`, `3-5` and `6+` with `claktory_count`; else a label of the dimension's, `Other` or `Unknown` (and `Deleted` with `country`). |
| `value` | A count, never negative; null when suppressed (only in months published before the exact counts, below). |
| `status` | `ok`, `partial` (`today`'s, and the two latest hours') or `suppressed` (as `value`). |

Completed UTC days, the last 90, ending yesterday, as `day`; and today so
far, as `today` (Fugo, for the 5-minute refresh): the same global metrics as
a day's but `rolling7` and `rolling30`, `status` `partial`, bucketed by today's UTC day,
never a completed day. A reader replaces them at each export and keeps no
series of them: the differences between two exports minutes apart would be
an activity log. Every row is a count over Claktories or users: no
identifier, email, address, place finer than a country, name or record of
any one Claktory, account or device. Counts are exact, small ones included
(Matt's decision, #411: the export is read only by whoever runs the
service, in their own dashboard), so a count of one can be one person's.
The metrics:

- `contact_claktories`, `day`: Claktories in touch with the service that day
  (a check-in, a sign-in, an unlock: contact, not people or work).
  `rolling7` and `rolling30`: those in touch in the 7 or 30 days ending
  that day, each counted once. Never add up days for them.
- `contact_users`, `day`, `rolling7` and `rolling30`: the same for users, each account
  once however many of its Claktories were in touch. A deleted account's
  past days still count it once: its Claktories' days are kept under a
  random stand-in each, with one random stand-in as their user, unlinked
  from the account. A Claktory that signed in to another account since
  keeps its days before under a stand-in of its own, as a user of its own.
- `contact_users_existing`, `day`, `rolling7` and `rolling30`: the same,
  only the accounts still there at the export: no stand-in counts.
- `registered_users`, `day`: accounts at the day's end; `new_users`, `day`:
  accounts made that day. A deleted account is gone from both, on every
  day, so past days undercount the users there were then.
- `registered_claktories`, `day`: registered at the day's end and not
  removed by then (Claktories deleted since aren't counted; not installs).
- `requests`, `input_tokens`, `output_tokens`, `cache_read_tokens`,
  `cache_write_tokens`, `day`: model calls the check-ins reported, by the day
  their period started; deleted accounts' stay in the totals.
- `agent_minutes`, `runs`, `day`: agents' work, summed over agents.
- `rolled_back`, `crashes`, `day`: updates rolled back, and backends stopped
  without stopping cleanly (a power cut counts).
- `model_connected_claktories`, `first_run_claktories`, `snapshot`: of the
  Claktories registered by yesterday's end and not removed, how many have
  connected a model, and run an agent, as of the export (setup steps have no
  date of their own). The bucket is yesterday.
- `users_with_claktories`, `snapshot`: of the same Claktories, the users
  with at least one; `claktories_per_user_x100`, their average per user,
  times 100 and rounded (`150` is 1.5). By `claktory_count`, how many
  users have 1, 2, 3 to 5, or 6 or more.
- `contact_users` and `contact_claktories` by `country`, `rolling30`, for
  the latest completed day only (bucket yesterday): those in touch in the
  30 days ending yesterday, a Claktory in its country, a user once, in the
  country of their Claktory last in touch (a registered one first), as at
  the export. Those no longer there (a deleted account's, a Claktory that
  signed in to another account since) are `Deleted`, and `Unknown` is only
  a Claktory there never placed.

Each UTC hour of the last 28 days, the current one last, as `hour`: when
Claktories run, for day and night and weekday patterns. Global only, and
never by any dimension:

- `online_claktories`: Claktories whose check-in reached the service in the
  hour. A running Claktory checks in about hourly (55 to 65 minutes apart),
  so now and then one skips an hour: a slight undercount of those running.
  Asleep or offline, it doesn't check in.
- `working_claktories`, `working_users`: Claktories whose agents worked in
  the hour, and the users they belong to.
- `agents_working_avg_x100`: agents working at once, on average over the
  hour, over all Claktories (agent minutes over 60, times 100); deleted
  accounts' work counts in it.

The service sees no device or person per hour: these are Claktories that
ran, not people at their screens, and there's no measure of anyone using
the app at a given moment. An hour's work reaches the service at the check-in after it, so the
current and the previous hour are `partial`; a reader replaces them at each
export, like `today`.

Check-ins come late at times, so a recent day's numbers can still grow at
the next export: a reader replaces what it had, rather than adding to it.
An export over 10,000 rows or 2 MB fails rather than cut anything off.

**Monthly publications.** Once a calendar month (UTC) is over, the service's
hourly upkeep publishes its breakdowns, once: kept in `analytics_months`,
written once (a second publication of a month is refused and logged, and the
table refuses any change or deletion), and in every export after, the latest
six, as they were published. A month the service was down for entirely isn't
published later. Each has the month's global totals (`dimension` `none`:
`contact_claktories` and `contact_users`, distinct over the month; `requests` and the token
kinds; `rolled_back`, `crashes`; `backend_claktories`; `reported_devices`),
and these breakdowns, one dimension at a time, never crossed:

- `requests` and the token kinds by `provider`, and by `model`;
- `rolled_back`, `crashes` by `backend_version`;
- `backend_claktories` (Claktories registered by the month's end and not
  removed) by `backend_version`, `backend_platform` and `country`;
- `contact_users` by `country`: each user in touch in the month once, in
  the country of their Claktory last in touch (a registered one first), as
  at publication, `Deleted` for those no longer there;
- `reported_devices` (devices as the Claktories last reported them) by
  `device_platform`, `device_kind` and `app_version`.

What Claktories last reported (versions, platforms, countries, devices) is
counted when the month is published, `published_at_ms`: it isn't
reconstructed as of the month's end. A raw value becomes a label before
anything is counted: one of a fixed, reviewed list per dimension (providers,
models, backend platforms, device systems and kinds), for versions `v` and
three numbers, for countries the GeoIP file's English name when it's a
name in form (letters, spaces and `.,'()-`, 60 characters at most),
`Deleted` for a user or Claktory no longer there, `Unknown` when there's
none, else `Other`; no other text is ever published.

Every label has its exact count, one included, the largest first: every
country its own, and any other breakdown at most 12 labels, the smallest
past them added up as `Other`, last. October 2026 and the months before
it were published under the earlier rule and stay as they were: a label
with fewer than 5 distinct Claktories behind it folded into `Other`, and a
breakdown with fewer than 5 in all one `Other` row per metric,
`suppressed`, with no value.

## Error codes

| HTTP | `error` | |
|---|---|---|
| 400 | `invalid_request` | malformed JSON or a field out of range |
| 400 | `invalid_email` | |
| 400 | `wrong_code` | `attempts_left` |
| 400 | `too_many_endpoints` | |
| 401 | `unauthorized` | unknown token, or a bad signature |
| 401 | `clock_skew` | `server_time` |
| 401 | `replayed` | |
| 403 | `revoked` | the Claktory was removed from its account |
| 403 | `too_many_claktories` | |
| 403 | `too_many_devices` | |
| 403 | `device_removed` | this device's key was removed from the account (by another of its devices, or at claktory.com/account); it never signs in to that account again |
| 403 | `key_of_another_account` | this device's key last signed in to another account (signed in there now, or signed out since); it never signs in to this one: make a new key |
| 403 | `wrong_endpoint` | not this Claktory's registered backend endpoint |
| 403 | `unsupported_email` | an email a pipe statement can't carry (not printable ASCII, or claktory.com's own) |
| 404 | `not_found` | |
| 409 | `claktory_taken` | |
| 409 | `backend_key_retired` | a backend key its Claktory signed out with; make a new one |
| 409 | `recovery_key_changed` | the account's recovery key isn't the one `replaces` names; `recovery_key` is the one it has |
| 410 | `code_expired` | |
| 429 | `rate_limited` | `retry_after` |
| 500 | `internal` | the service's fault; try again later |
| 403 | `not_granted` | an app call no grant allows |
| 503 | `email_unavailable` | |
| 503 | `app_unavailable` | the user-apps worker isn't configured, running or answering rightly |
