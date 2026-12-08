# `kupferdraht-cli` reference

Complete command reference for the `kupferdraht-cli` binary — Kupferdraht's
thin CLI wrapper around `kupferdraht-core` for live testing and
single-shot operations against a Wire-compatible backend.

This document is the canonical CLI manual; `README.md` only
covers a quickstart. Every change to a command's flags, output, or
exit semantics updates this file in the same commit per
CLAUDE.md's Freshness rule.

---

## Build

```bash
cargo build --release -p kupferdraht-cli
```

The binary lands at `target/release/kupferdraht-cli`. Examples below
assume you invoke it via that path; aliasing `kupferdraht-cli=...` in
your shell rc is fine.

## Storage layout

Kupferdraht persists session and MLS state under a per-user data
directory:

| File          | Contents                                                         |
|---------------|------------------------------------------------------------------|
| `kupferdraht.db`   | SQLite — sessions, devices, rooms snapshot, timeline events, sync cursor. Whole-DB encrypted via SQLite3MC in its `chacha20` scheme (ChaCha20-Poly1305, raw 32-byte key, 32-byte plaintext header), keyed per account from the OS keystore (ADR-0021). |
| `mls.db`      | openmls's storage — group state, leaf signatures, key packages, ratchet state. Same engine and scheme, its own key. |
| `global.db`   | device-level account registry (`accounts`); same engine and scheme, keyed under the home-scoped `kupferdraht.<home-id>.global-db` id. |
| `home.id`     | the home id (Step 93, ADR-0025): 32 lowercase hex, plaintext — an identifier, not a secret. Created once on the first open (under the home lock); every keystore id of this home (`kupferdraht.<home-id>.…`) and the session label `kupferdraht-<home-id>` carry it. **Never edit, delete or copy it**: a new id orphans every key of the home, a copied home shares keys and label with the original. |
| `kupferdraht.lock` | advisory cross-process lock (Step 85): one in the home (the registry key's and the home id's first creation), one per `accounts/<id>/` (that account's key creation + token refresh). Holds the holder's pid; stays on disk, holds no lock once the process is gone. |
| `sync.lock`   | per `accounts/<id>/` (Step 97d, ADR-0031): one sync dispatch per account at a time across processes — held while a fetched page is processed, waited for up to 5 s. Same mechanics as `kupferdraht.lock`. |

`kupferdraht-cli status` prints the engine actually linked and in effect as
its last line, e.g. `storage: SQLite3 Multiple Ciphers 2.7.1 · chacha20 ·
plaintext header 32`. Databases written before Step 90 (SQLCipher format)
are not migrated — start from a fresh `KUPFERDRAHT_HOME`.

Default location:

| Platform    | Path                                                |
|-------------|-----------------------------------------------------|
| macOS       | `$HOME/Library/Application Support/kupferdraht/`         |
| Linux       | `$XDG_DATA_HOME/kupferdraht/` (or `$HOME/.local/share/kupferdraht/`) |
| Windows     | `%LOCALAPPDATA%\kupferdraht\`                            |

Override the entire base path via `KUPFERDRAHT_HOME=/some/other/dir`.
`home.id`, `global.db` and `kupferdraht.lock` live directly under that
directory, the per-account files under `accounts/<id>/`; nothing else
is written there by Kupferdraht. Two processes may share a home (Step 85):
the databases wait for each other's writes (`busy_timeout` 5 s), and
the two critical sections that cannot be shared — the token refresh and
a first-time key creation — fail fast with exit code 3 when the other
process is inside them; just retry. Two homes may share a keystore
(Step 93): each keys its databases under its own home id and logs in
under its own session label, so a second home of the same user — a
second `KUPFERDRAHT_HOME` on one `KUPFERDRAHT_DEV_KEYSTORE`, or the CLI beside
kupferdraht-tui on one keychain — no longer evicts the first one's session
(observations §83). A home keyed before Step 93 adopts its keys on its
first open by a Step-93 build (the keystore-wide entries stay behind —
a manual cleanup) and takes its own label at its next `login`.

## Environment variables

| Variable         | Effect                                                                |
|------------------|-----------------------------------------------------------------------|
| `KUPFERDRAHT_HOME`    | Override the storage directory shown above. Useful for sandboxed test runs. |
| `KUPFERDRAHT_DEV_KEYSTORE` | Directory for the file-backed dev keystore instead of the OS keyring (the macOS escape hatch for unsigned `cargo build` binaries; also the sandboxed-gate recipe, `docs/LEARNINGS.md` §5.12). **Plaintext key files** — every invocation prints a `WARN` naming the directory (Step 77). The value is a directory, never `1`. |
| `RUST_LOG`       | `tracing-subscriber` filter. Default `warn`. Examples: `RUST_LOG=info`, `RUST_LOG=kupferdraht=debug,kupferdraht_core::wire=trace`. |

## Exit codes

| Code | Meaning                                                                            |
|------|------------------------------------------------------------------------------------|
| 0    | Success.                                                                           |
| 1    | A `KupferdrahtError` from the library (network failure, backend rejection, MLS error, malformed input, missing session, …). Stderr carries `kupferdraht-cli error: <message>`. |
| 2    | Login-specific input error: the password could not be read or was empty.           |
| 3    | `KupferdrahtError::AccountLocked` (Steps 85, 97d): another Kupferdraht process is inside this account's critical section (token refresh, first key creation) or kept the sync lock for more than 5 s — retryable; stderr names the holder's pid when known. |
| 4    | `KupferdrahtError::KeyUnavailable` (Step 96): a database exists but the keystore has no key for it — nothing was written. Retry after unlocking the keystore; if the key is gone for good, remove the account directory and log in again as a new device (stderr names the database). |

Stdout is reserved for command output (CLI is a tool — its stdout
IS its interface). Diagnostic logging from `tracing` goes to stderr.

## Backend selection

The backend is chosen at `login` / `register` / `activate` time;
subsequent commands read it out of `kupferdraht.db`. There is exactly
one way to choose, and it is required: `--api-url`. There is no
default backend and no named preset: a session-creating command
without `--api-url` refuses to run. Earlier versions offered
`-b production|staging` presets for Wire's hosted service; they were
removed before publication because Wire's Terms of Use restrict
third-party clients there (README "Known limitations").

`--api-url <https://…>` points at a self-hosted deployment of
wire-server, Wire's open-source backend (API v14 or v18, negotiated at
login), or at another
backend that speaks the same API (backend-spec §20: changing the
base URL is all a client needs). The WebSocket URL is derived by
Wire's deployment naming convention
(`https://nginz-https.<domain>` → `wss://nginz-ssl.<domain>`; hosts
outside that convention keep their host) and can be overridden with
`--ws-url <wss://…>`. The API URL must be a bare `https://` origin
without a path.

```bash
kupferdraht-cli login --api-url https://nginz-https.chat.example.org -e you@example.org
```

---

## How sync, join, and receive fit together (read this first)

Kupferdraht's commands fall into three orthogonal layers. Knowing
which layer a command operates on tells you when to call it
and what it depends on.

| Command(s)                     | Layer            | What it does                                                                                       | Wire endpoints                                                                            |
|--------------------------------|------------------|----------------------------------------------------------------------------------------------------|-------------------------------------------------------------------------------------------|
| `sync`                         | **Metadata**     | Fetches Wire's room list + member profiles. Updates the in-memory cache + `rooms` / `room_members`. **Does not touch MLS.** | `POST /v{N}/conversations/list-ids` + `POST /v{N}/conversations/list` + `POST /v{N}/list-users` |
| `rooms-join-all`               | **MLS bootstrap** | For each cached room *without* local MLS state → join via external commit; the never-established personal room (epoch 0) is **established** from this device instead (Step 86). Idempotent (skips rooms whose MLS group already exists). | `GET /v{N}/conversations/{d}/{id}/groupinfo` + `POST /v{N}/mls/commit-bundles` per room; personal room at epoch 0: self-claim `POST /v{N}/mls/key-packages/claim/{d}/{u}` + `POST /v{N}/mls/commit-bundles` |
| `rejoin-all`                   | **MLS recovery** | For each cached room *with* local MLS state whose `own_leaf` belongs to a **prior** `device_id` → re-join via external commit (Step 7e). | same as `rooms-join-all`, but only for stale rooms                                        |
| `sync` / `sync-stream`         | **One iteration / loop** | `sync` drives one `Client::sync_once` — rooms-metadata refresh + one notifications drain + cursor advance, in a single iteration. `sync-stream` runs the same loop continuously with `--idle-backoff` between empty drains, refreshing the rooms metadata only on its first iteration, after an event changed the room list, and when it is older than 5 minutes (Step 118); `--transport websocket` (Steps 62/73) switches it to live push — the concrete socket is negotiated per connection (`/v14/events` when the server enables ConsumableNotifications, the legacy `/await` socket otherwise, whose frames only trigger a REST drain (ADR-0030); the startup banner prints the choice). | `GET /v{N}/notifications` · `GET /v{N}/events` or legacy `GET /await` (WS, `--transport websocket`, negotiated per ADR-0019) |
| `send` / `room-create` / etc.  | **App actions**  | Encrypt + POST a `GenericMessage` (`send`); create / invite / kick / leave / rename rooms.        | various                                                                                   |

`sync` is the prerequisite for everything else: without a
populated rooms cache, `rooms-join-all` and `rejoin-all` have
nothing to iterate over and `send` has no group to encrypt to.
Several commands therefore call `sync_once` internally
(see "Workflows" below for which).

```
       ┌─────────────────────────────────────────────┐
       │  Wire Server (truth)                        │
       │  - Room membership (REST)                   │
       │  - MLS GroupInfo per room (REST)            │
       │  - Notifications stream (REST polling)      │
       └─────────────────────────────────────────────┘
              ▲                  ▲                  ▲
              │                  │                  │
       ┌──────┴──────┐  ┌────────┴─────────┐  ┌─────┴──────────────┐
       │ sync        │  │ rooms-join-all   │  │ sync /       │
       │ (metadata)  │  │ rejoin-all       │  │ sync-stream        │
       │             │  │ (MLS join /      │  │ (event drain)      │
       │             │  │  re-join)        │  │                    │
       └──────┬──────┘  └────────┬─────────┘  └─────┬──────────────┘
              ▼                  ▼                  ▼
       ┌─────────────────────────────────────────────────────────────┐
       │ Local kupferdraht.db                                              │
       │ - rooms / room_members  ← sync writes                        │
       │ - openmls (mls.db)      ← rooms-join-all / rejoin-all write │
       │ - timeline_events       ← send / sync / sync-stream    │
       └─────────────────────────────────────────────────────────────┘
```

### Workflows

| Scenario | Command sequence | Notes |
|---|---|---|
| **Fresh install** (first login, or after `logout --purge-device --purge-local`, or `rm -rf ~/.kupferdraht`) | `login` → `sync` → `rooms-join-all` → `sync-stream` | No local MLS state — every cached room is bootstrapped via external commit. |
| **Daily use** (kupferdraht.db preserved, same device_id) | `login` → `sync` → `sync-stream` | Step 7e's reuse path detects the existing device on Wire and rebinds an access token without registering a new client. MLS state is already consistent. |
| **Re-login after device replacement** (kupferdraht.db preserved, but Wire returned a *new* `device_id` because the old client was deleted server-side) | `login` → `sync` → `rejoin-all` → `sync-stream` | Step 7e's recovery path. `rejoin-all` finds rooms whose `own_leaf` belongs to the prior device_id and re-joins each via external commit. |
| **One-shot send** | `login` → `send --id <room>` | Several commands (`send`, `room-invite`, `room-kick`, `room-leave`, `room-create`) call `sync_once` internally so a fresh metadata refresh is not strictly necessary; an explicit `sync` first is still the cleanest pattern. |
| **One-shot receive** | `login` → `sync` | One `Client::sync_once` iteration drains the notification queue + refreshes rooms metadata, then exits. Useful in scripts. |
| **Continuous receive** (long-running) | `login` → `sync-stream --idle-backoff 1` | Blocks until Ctrl-C. Default poll cadence ≤ 2 s. |
| **7-device cap hit at login** | (login fails with `too-many-clients`) → delete a device via Wire web UI → retry `login` | The CLI's `devices` / `device-delete` need an active session, so they cannot recover from this on their own. After regaining a slot via Wire web UI, `device-delete` from the CLI keeps the count manageable on subsequent runs. |

`rooms-join-all` and `rejoin-all` are deliberately separate.
They cover orthogonal recovery scenarios (no local state vs.
stale local state) and the diagnostic output of each tells you
exactly what happened — a single combined command would hide
the distinction.

---

## Commands

The natural order is **set-up → discover → act**:

```
login → status → sync → rooms → room-create / room-join → room-invite → send → sync

# After a device replacement (e.g. fresh install with a copied
# mls.db, or Wire UI manually deleting the prior client):
login → rejoin-all → ...
```

Run `kupferdraht-cli <subcommand> --help` for the same information at
the prompt.

### `login`

Authenticate with email + password, register a new device on Wire,
upload Proteus prekeys + the MLS public key, generate the initial
KeyPackage pool, and persist the session.

Since Step 167 a login also declares the account's protocol to the backend:
`PUT /v14/self/supported-protocols` with `["mls"]`, unless `GET /self` lists
exactly that already. A refusal is logged and the login stands. The output's
`protocols:` line shows the backend's list afterwards (`mls` once declared);
`status` shows the same, `—` for a session logged in before.

```bash
kupferdraht-cli login --api-url https://nginz-https.example.com -e <email>
kupferdraht-cli login --api-url https://nginz-https.example.com -e you@example.com --password-stdin   # piped
```

| Flag                     | Required | Description                                      |
|--------------------------|----------|--------------------------------------------------|
| `--api-url <url>`        | yes      | Base https URL of a self-hosted Wire-compatible backend ("Backend selection" above). |
| `--ws-url <url>`         | no       | WebSocket URL override (`wss://…`); only with `--api-url`, derived by nginz convention when omitted. |
| `-e`, `--email`          | yes      | Wire account email.                              |
| `--password-stdin`       | no       | Read the password from stdin (its first line; no TTY prompt). Useful for password-manager pipes and non-interactive runs. |
| `--delete-device <id>`   | no       | On `too-many-clients`: delete this device id to free a slot, then retry the login (Step 24). |
| `--ca-file <path>`       | no       | PEM file with the certificate authorities of a self-hosted backend, trusted beside the built-in list (Step 156, ADR-0044). Kept in the CLI's home as `trusted-ca.pem`, so every later command trusts them too. |
| `--api-version <n>`      | no       | Offer only this Wire API version (14 or 18) instead of both (Step 169, ADR-0008); the Rust server's smoke pins each in turn. Without it the highest version both sides list is taken. The output's `api_version:` line shows the choice; a version Kupferdraht does not speak fails before any request. |

There is **no** `--password` flag by design — secrets in argv leak
into `ps`, shell history, and process listings. Without
`--password-stdin` the CLI prompts on the TTY with `rpassword`
(echo off); from stdin a secret is its first line, without the line
ending. The same rule holds for the callback URL of `sso callback`
(`--callback-stdin`, Step 162; it carries a session) and a join link's URL
(`join-via-link --url-stdin`, Step 163c; it carries the link's secret).

A backend whose team default MLS ciphersuite is not Kupferdraht's
(`mls.config.defaultCipherSuite` other than `2`) is refused at login
with `backend default ciphersuite <n> is not ours (2)` (Step 132, NG-25);
the operator sets the team default to `2` — smoked 2026-11-02 against a
self-hosted stack (observations §94).

Re-running `login` against the same account creates a **new device**
on Wire, which enforces a per-user device cap of 7. When the cap is
hit, login fails with `too-many-clients` — the CLI then **prints the
registered devices**. Re-run with `--delete-device <id>` to remove one
(freeing a slot) and retry the login in a single invocation:

```bash
kupferdraht-cli login --api-url https://nginz-https.example.com -e you@example.com                       # prints the device list
kupferdraht-cli login --api-url https://nginz-https.example.com -e you@example.com --delete-device <id>  # frees a slot + retries
```

### `register`

Create a fresh account. POSTs `/register` against the chosen
backend and prints the pending `user_id` plus the email Wire will
deliver the activation code to. Nothing is persisted locally — the
in-memory `PendingClient` does not survive the process. Run
`kupferdraht-cli activate` once the email arrives to complete the loop.

```bash
kupferdraht-cli register --api-url https://nginz-https.example.com -e alice+test@example.com -n "Alice"
kupferdraht-cli register --api-url https://nginz-https.example.com -e alice+test@example.com -n "Alice" --password-stdin
```

| Flag                     | Required | Description                                                      |
|--------------------------|----------|------------------------------------------------------------------|
| `--api-url <url>`        | yes      | Self-hosted Wire-compatible backend ("Backend selection" above). `--ws-url` optional. |
| `-e`, `--email`          | yes      | Email to register; Wire delivers the activation code here.       |
| `-n`, `--name`           | yes      | Display name for the new account.                                |
| `--password-stdin`       | no       | Read the password from stdin (no TTY prompt).                    |

Same no-`--password`-flag rule as `login`: secrets in argv leak.

### `activate`

Redeem the email-delivered activation code and complete the post-
registration handshake. POSTs `/activate`, then drives the same
login pipeline `kupferdraht-cli login` runs (device registration, access-
token rebind, MLS key-package upload) and persists the full session
state to `kupferdraht.db`. After this command succeeds, `rooms`, `sync`,
`send`, etc. work immediately.

```bash
kupferdraht-cli activate --api-url https://nginz-https.example.com -e alice+test@example.com -c "ABC123"
kupferdraht-cli activate --api-url https://nginz-https.example.com -e alice+test@example.com -c "ABC123" --password-stdin
```

| Flag                     | Required | Description                                                      |
|--------------------------|----------|------------------------------------------------------------------|
| `--api-url <url>`        | yes      | Same custom backend the `register` call used. `--ws-url` optional. |
| `-e`, `--email`          | yes      | Email used at `register` time. Required explicitly because the CLI does not persist any state between `register` and `activate` invocations. |
| `-c`, `--code`           | yes      | Activation code from Wire's delivery email.                      |
| `--password-stdin`       | no       | Read the password from stdin.                                    |

The password must be re-supplied here because each CLI process
starts with a fresh in-memory state — `register`'s `PendingClient`
(and its `Zeroizing<String>`-wrapped password) is gone by the time
`activate` runs.

### `sso url`

```bash
kupferdraht-cli sso url --api-url https://nginz-https.example.com                       # the backend's default provider
kupferdraht-cli sso url --api-url https://nginz-https.example.com -p wire-<provider-id> # a named provider
kupferdraht-cli sso url --api-url https://nginz-https.example.com --redirect wire-myapp://sso
```

Step 162 (`ClientBuilder::sso_login_url`, ADR-0043). Prints the URL that starts
an SSO login; open it in a browser and sign in at the identity provider.
`-p/--provider` names the provider by its code (validated with
`HEAD /sso/initiate-login/{id}`; an unknown one errors); omitted, the backend's
default from `GET /sso/settings` (none configured: an error). The browser then
comes back to `--redirect` (default `wire-kupferdraht://sso`) with the outcome in
the query. The backend takes only redirect schemes beginning with `wire` and at
most 140 bytes per redirect as it counts them; Kupferdraht refuses anything else
before a request. No app claims the default scheme, so the browser shows the URL
it was sent to, or its developer tools do (the `Location` of the last `303`):
copy it whole for `sso callback`. `--ca-file <path>` keeps a self-hosted
backend's certificate authorities in the home, as `login --ca-file` does
(Step 156); `sso callback` takes it too.

### `sso callback`

```bash
kupferdraht-cli sso callback --api-url https://nginz-https.example.com                       # prompts for the URL (no echo)
kupferdraht-cli sso callback --api-url https://nginz-https.example.com --callback-stdin < callback.txt
kupferdraht-cli sso callback --api-url https://nginz-https.example.com --callback-stdin --delete-device <id> < callback.txt   # frees a slot on the 7-device cap
```

Step 162 (`ClientBuilder::login_with_sso_callback`). Takes the URL the browser
came back to after `sso url`, mints the session from the cookie in it
(`POST /access`, no device id), then registers this device and persists the
account — immediately listable via `accounts` and resumable via `resume`,
exactly like `login`. A refused login errors with the backend's reason. The URL
is read on the TTY (no echo) or, with `--callback-stdin`, as the first line of
stdin — never from an argument: it carries a session of its own and would land
in `ps` and the shell history like a password (Step 137). The 7-device cap is
recoverable with `--delete-device` on the same session (no re-auth).

### `status`

Print the most-recently-persisted session: `user_id`, `device_id`,
`api_version` (the version negotiated at that login, 14 or 18 — Step 169),
`access_token_issued_at_ms`, and key prefixes for
the access token and the MLS public key, the device's `mls_thumbprint`
(Step 95d — the MLS thumbprint the official apps show, in 2-character groups); then the home lines (Step 93)
— `home_id` (the id in `$KUPFERDRAHT_HOME/home.id`), `session_label` (the
login label in effect for this home, `kupferdraht-<home-id>`) and
`stored_session_label` (the label the persisted session was logged in with;
`—` for a session persisted before Step 93, which still holds the old
shared label on Wire's side until its next `login`) — followed by one
`storage:` line naming the whole-DB encryption engine, cipher scheme
and header mode read off the open store (`storage: SQLite3 Multiple
Ciphers 2.7.1 · chacha20 · plaintext header 32`; a custom
`StorageProvider` that reports no engine prints `storage: (engine not
reported by this backend)`).

```bash
kupferdraht-cli status
```

```text
session:
  user_id:                   f7da3466-…@example.com
  device_id:                 3a1f…
  team:                      Acme (6ba7b810-…)
  protocols:                 mls
  api_version:               14
  access_token_prefix:       eyJhbGciOiJI…
  mls_public_key_prefix:     MCowBQYDK2VwAy…
  home_id:                   0123456789abcdef0123456789abcdef
  stored_session_label:      kupferdraht-0123456789abcdef0123456789abcdef
  stored_session_label:      kupferdraht-0123456789abcdef0123456789abcdef
storage: SQLite3 Multiple Ciphers 2.7.1 · chacha20 · plaintext header 32
```

A `stored_session_label` that differs from `session_label` (or shows `—`) is a
two-home diagnosis in one glance: this session was not logged in under
this home's label.

`team:` (Step 143) is the team's name and id as of the last login: `—` for a
personal account, and `— (<id>)` when the login could not fetch the name. It
stays that way until the next login, since `status` makes no network calls.
`login`, `activate` and `sso callback` print the same line.

No flags. No network calls. Run this first when something feels
off. An `access_token_issued_at_ms` older than ~15 minutes is no
longer a problem on its own: the next command's `resume` refreshes
the token in place via an `/access` rebind with the persisted
refresh cookie (CHANGELOG.md §51). You only need to re-`login` once the
refresh cookie itself expires or is revoked.

### `accounts`

List the accounts registered on this device, reading only the
device-level `GlobalStore` (`global.db`) — **no account unlock and no
network calls**. The active account is marked with `*`.

```bash
kupferdraht-cli accounts
```

```text
* user-uuid@example.com
    username: alice
    name:     Alice Example
    server:   https://nginz-https.example.com
```

The registry is populated by `login` (which registers the account, marks
it active, and persists the session via the device manager). Empty until
the first `login`.

### `sync`

One iteration of the matrix-rust-sdk-shaped sync family (Step 14b).
Drives `Client::sync_once(SyncSettings::default())`:

1. Refreshes the access token via `POST /v{N}/access` using the
   persisted refresh cookie.
2. Lists room IDs (`POST /v{N}/conversations/list-ids`)
   and fetches their metadata
   (`POST /v{N}/conversations/list`).
3. Resolves member display names / usernames
   (`POST /v{N}/list-users`).
4. Drains `GET /v{N}/notifications` once, decrypts + dispatches
   every queued event through the registered handler, and
   advances the persisted `last_event_id` cursor.
5. Writes everything back into `rooms` + `room_members` in
   `kupferdraht.db`.

```bash
kupferdraht-cli sync
```

No flags. Idempotent. Output is a short summary: the rooms that changed
since the previous pass (Step 146), each on a line of its own, and the
events drained. A new device's first `sync` names every room.

```
sync ok
  rooms changed:          1
    <uuid>@<domain>
  notifications drained:  3
```

Requires a prior `login`. For continuous receive use
[`sync-stream`](#sync-stream).

> **Step 14b note:** The previous `sync-fetch` subcommand has been
> removed. `sync` is now the canonical one-iteration entry point —
> it does what `sync` + `sync-fetch` used to do in two steps.

Since Step 95d `sync` and `sync-stream` also print every change of a
room's device set (`devices changed in <room>` with `+` / `-` lines and
each device's MLS thumbprint) — see `room-devices`.

### `sync-metadata`

Lightweight metadata-only refresh. Drives `Client::sync_metadata()`:
runs the rooms list-ids → list → list-users round-trip
and replaces the local `rooms` + `room_members` snapshot,
**without** draining `/v{N}/notifications`. The
per-event MLS-decrypt loop that `sync` performs is skipped.

```bash
kupferdraht-cli sync-metadata
```

Output:

```
sync-metadata ok
  rooms cached: 18
```

Use over `sync` when you want a cheap freshness check and don't
need queued events processed. Typical scenarios on future
non-CLI bindings: background-startup, battery-conscious mobile
launches, or "verify what's there before deciding whether to
drain". Pair with a later `sync` once foreground attention
arrives. Decision rationale: CHANGELOG.md §46 (three-tier
composability — `rooms` /`sync-metadata` / `sync`).

### `sync-stream`

Long-running polling loop — Kupferdraht's canonical continuous-receive
surface. Repeatedly drains `/v{N}/notifications` and dispatches
events through the registered handler; sleeps `--idle-backoff`
seconds between empty drains. Modelled on
`matrix_sdk::Client::sync()`. Blocks until Ctrl-C.

```bash
kupferdraht-cli sync-stream
kupferdraht-cli sync-stream --idle-backoff 1     # snappier latency, more idle traffic
```

| Flag             | Required | Default | Description |
|------------------|----------|---------|-------------|
| `--idle-backoff` | no       | `2`     | Seconds to sleep when a drain returns zero notifications. Lower values cut perceived receive latency at the cost of more idle HTTP traffic against `/notifications`. |

Output:

```
sync-stream — polling /v14/notifications continuously
  idle backoff:  2s
  press Ctrl-C to stop
[message] room=<room>@<domain> sender=… "hello"
[message] room=… sender=… "ping"
^C
sync-stream stopped
```

Since Step 118 (ADR-0033) `sync-stream` holds the push socket by
default — the socket negotiated per connection (the legacy `/await`
doorbell on current wire-servers), each frame triggering a REST drain;
without a socket it drains anyway, at most once per push pace.
`--transport polling` drains in a loop instead. `--idle-backoff <s>`
sets the polling pause or the push pace; unset, the library's
default applies (10 s for both). See the `sync` /
`sync-stream` table entry above.

### `rooms`

List the rooms previously written to `kupferdraht.db` by `sync`. Reads
the local store only — no network, no authentication. Each room
shows its `unread` count (Step 67 — inbound messages newer than the
device-local read marker; `mark-read` advances the marker, no marker
means everything inbound counts) and, after `mark-unread`, the hand-set
flag (`unread: 0 (flagged by hand)`, Step 138).

```bash
kupferdraht-cli rooms
```

Output (one block per room):

```
- c0ffee01-0000-4000-8000-000000000001@example.com
    type:   group | direct_message | channel | personal
    name:   Kupferdraht 6b smoke 3 | —          # — for DMs and the personal room
    epoch:  1                              # local MLS group epoch
    members (2):
      * a11ce000-…@example.com — Alice Example @alice
        8d1f2c34-…@example.com — Bob Example @bob
```

The `*` prefix marks the local device. For DMs, an extra
`counterpart:` line names the peer.

### `room-create`

Create a new MLS room (Step 6a, zero-invitee). The group is
registered server-side via `POST /v{N}/conversations` and the local
MLS state is built at epoch 0 with Wire's backend removal key in the
`external_senders` extension.

```bash
kupferdraht-cli room-create -n "Kupferdraht 6c smoke"
```

| Flag             | Required | Description                                       |
|------------------|----------|---------------------------------------------------|
| `-n`, `--name`   | yes      | Room name (1–256 characters per Wire's schema).   |

Output prints the room id so subsequent commands can
target it. The room is **inert** until a successful `room-invite`
advances it past epoch 0 — application messages at epoch 0 are
rejected by Wire (`mls-protocol-error`, CHANGELOG.md §25).

### `dm-create`

Create — and **establish** — the Wire MLS 1:1 with a peer
(Steps 14a + 68). `GET /v{N}/one2one-conversations/{d}/{u}`
reserves Wire's first-class 1:1 — idempotent server-side, so
calling against an existing 1:1 returns it rather than erroring.
The reservation alone leaves the room hidden from
`list-ids` (`docs/wire/api-notes.md`), so the command then
branches: `epoch == 0` → claim the peer's key packages and upload
the establishing Add-commit; `epoch > 0` → join via external
commit; local group already present → plain resume. Ends with a
metadata sync and prints the resulting `room_id`.

```bash
kupferdraht-cli dm-create --peer c0ffee02-…@example.com
```

| Flag       | Required | Description                                                  |
|------------|----------|--------------------------------------------------------------|
| `--peer`   | yes      | Peer's user id `<uuid>@<domain>`.                  |

Output prints `room_id` + `epoch`. Subsequent `send` / `timeline` /
other room commands target the printed id. Multiple `dm-create`
calls against the same peer return the same room — Wire allows at
most one 1:1 per `(self, peer)` pair.

### `dm-show`

Strict local-cache lookup of the 1:1 with a peer (Step 14a). No
network, no authentication. Prints `room_id` + `epoch` on a cache
hit; exits with status 2 on a miss (run `sync` first to populate
the cache, or `dm-create` / `dm-with` to ensure a 1:1 exists).

```bash
kupferdraht-cli dm-show --peer c0ffee02-…@example.com
```

| Flag       | Required | Description                                                  |
|------------|----------|--------------------------------------------------------------|
| `--peer`   | yes      | Peer's user id `<uuid>@<domain>`.                  |

### `dm-with`

"Look up first, create if missing" convenience for 1:1
rooms (Step 14a). Cache hit prints the existing `room_id`
without any HTTP traffic; cache miss falls through to `dm-create`.
Concurrent invocations against the same peer de-duplicate the POST.

```bash
kupferdraht-cli dm-with --peer c0ffee02-…@example.com
```

| Flag       | Required | Description                                                  |
|------------|----------|--------------------------------------------------------------|
| `--peer`   | yes      | Peer's user id `<uuid>@<domain>`.                  |

This is the recommended command for "give me the DM with this user,
whatever it takes" — the dominant caller shape for Wire's
first-class 1:1 endpoint.

### `personal-room`

Look up the caller's personal room (Step 86) — the
notes-to-self room, an MLS group of the user's own devices and the
private cross-device channel (personal task list, read position,
drafts later ride it). Since Step 168 the command refreshes the rooms
snapshot from the backend first (`Client::sync_metadata`, so it needs
the network and a live session) and says which way the room was
found: `by route` — the backend's own route for it, the way Wire's
clients ask — or `from the list`, the rooms list's entry when the route
answered `404` or failed. Exits with status 2 when neither has one.

```bash
kupferdraht-cli personal-room
```

No flags. Output:

```
personal-room ok
  room_id: <uuid>@<domain>
  epoch:   0
  found:   by route
  note:    not established yet — `rooms-join-all` establishes it from this device
```

Epoch 0 means no device has established the group yet; run
`rooms-join-all` (or `room-join --id <room_id>`) — see there for
what "establish" does. Afterwards `send --id <room_id>` and
`task add --id <room_id>` work like in any room, and every other
device of the same user reads them after its own `sync` +
`rooms-join-all`.

### `room-join`

Join one specific existing MLS group via external commit. Fetches
the group's current `GroupInfo` from Wire, runs openmls's external-
commit builder locally, and uploads the resulting commit bundle to
`POST /v{N}/mls/commit-bundles`.

```bash
kupferdraht-cli room-join --id <uuid>@<domain>
```

| Flag       | Required | Description                                                   |
|------------|----------|---------------------------------------------------------------|
| `--id`     | yes      | Room id (`<uuid>@<domain>`) as printed by `rooms`. |

Requires a prior `sync` so the target room is in the cache.
**Not idempotent:** re-running against an already-joined room issues a
fresh external commit — a resync that rebuilds the local group from
Wire's current `GroupInfo` and advances the epoch by one (live
2026-09-24: epoch 3 → 4 on a second `room-join`). `rooms-join-all` is
the idempotent form: it skips rooms whose group is already in openmls
storage.

**Personal room (Step 86):** when `--id` names the user's personal
room and the snapshot shows `epoch: 0`, Wire has no `GroupInfo` yet
(`404 mls-missing-group-info`, live 2026-09-24) — the command
**establishes** the group from this device instead: local group
under the snapshot's `group_id`, the user's other devices Added
(they absorb the Welcome on their next `sync`) or a self-update
commit when this is the only device, then `epoch: 1`. Any later
device of the same user external-joins as usual. A rejected
establishing commit discards the local group so a retry (after a
fresh `sync`) starts clean.

### `rooms-join-all`

Join every room the local device is not yet a member of via external
commit. Skips rooms already in openmls storage with no extra network
traffic. Prints a summary and a per-room failure list.

```bash
kupferdraht-cli rooms-join-all
```

No flags. Use this after a fresh `login` to bootstrap into every
room Kupferdraht can see. The personal room is healed on the
same pass (Step 86): established when it is still at epoch 0,
external-joined when another own device got there first — both
count under `joined`.

### `rejoin-all`

Re-join every room whose persisted MLS leaf belongs to a prior
`device_id` of the same user. Step 7e's recovery surface for the
"re-login changed my device id, prior-session rooms are
unreachable" case. Idempotent: rooms whose leaf already matches
the current device are reported as `already_current` and skipped.

```bash
kupferdraht-cli rejoin-all
```

No flags. Per-room flow:

1. Skip rooms with no `group_id` (un-`sync`'d) and rooms whose
   `group_id` is unknown to the local openmls storage (never
   joined by *any* device — covered by `rooms-join-all`).
2. Inspect the persisted group's `own_leaf` credential. When the
   identity matches the current device, count as
   `already_current` and continue.
3. Otherwise: drop the stale group state and re-join via the
   unchanged external-commit path.

Output:

```
rejoin-all
  attempted:       20
  already_current: 18
  resynced:        2
  failed:          0
```

Per-room failures are listed under `failed:` with the room id and
the surfaced error text — one stuck room does not block recovery
of the others.

Note that `login` now reuses the persisted device whenever Wire
still has it (Step 7e), so day-to-day flows do not need to call
`rejoin-all`. Reach for it after a deliberate device-replacement
(persisted client deleted via the Wire UI, fresh install with a
copied `mls.db`, or any other case where the active `device_id`
changed under the same `user_id`).

### `room-members`

List the members of a room as derived from the local MLS group's
leaves (post-`room-join`). Resolves display name / username for every
other member's leaf via `POST /v{N}/list-users`. A member with an avatar shows its
`avatar_version` (Step 144).

```bash
kupferdraht-cli room-members --id <uuid>@<domain>
```

| Flag       | Required | Description                                       |
|------------|----------|---------------------------------------------------|
| `--id`     | yes      | Room id.                                |

Output:

```
room-members
  room_id: c0ffee01-…@example.com
  count:   2
  * a11ce000-…@example.com — Alice Example @alice  [admin]
    8d1f2c34-…@example.com — Bob Example @bob
```

The `*` prefix marks the local device; `[admin]` marks room
administrators (Step 72a — the ADR-0018 case-fold gate keys off this
role).

### `room-devices`

List the devices of a room — one per leaf of the local MLS group
(Step 95d) — with the **MLS thumbprint** of each device's signature key,
printed in 2-character groups as the official apps
show it in the device details, so the two can be compared by eye. `*`
marks this device. An e2ei X.509 device is listed with `(identity not
parsed)`.

```bash
kupferdraht-cli room-devices --id <room>@<domain>
```

| Flag   | Required | Description                     |
|--------|----------|---------------------------------|
| `--id` | yes      | Room id.              |

Output:

```
room-devices
  room_id: <room>@<domain>
  count:   N
  * <user>@<domain> / <device>  [basic]
      mls thumbprint: oK Iy wv GU pT VT …
    <user>@<domain> / <device>  [basic]
      mls thumbprint: …
```

### `room-invite`

Invite one or more Wire users into an existing room (Step 6b /
6c). Claims one KeyPackage per device for each invitee, builds a
single Add-commit, uploads it to `/v{N}/mls/commit-bundles`, and
re-syncs the room metadata.

```bash
kupferdraht-cli room-invite --id <room>@<domain> -u <user>@<domain>
kupferdraht-cli room-invite --id <room>@<domain> -u alice@... -u bob@...   # multi
```

| Flag            | Required | Description                                                                |
|-----------------|----------|----------------------------------------------------------------------------|
| `--id`          | yes      | Room id.                                                         |
| `-u`, `--user`  | yes      | One or more user ids. Repeat the flag for multiple invitees.    |

Self-bootstrap: the orchestrator also claims the caller's own
`KeyPackage`s (excluding the current device) and folds them into
the same commit. Wire enforces every device of every member-user to
have a leaf (observations.md §27); without the self-claim the upload
trips `409 mls-client-mismatch`.

Idempotent re-invites: a follower-pass duplicate filter drops any
KeyPackage whose signature key already corresponds to a current
group member.

The first `room-invite` against a freshly-`room-create`d room is
also what advances it from epoch 0 → 1 and unlocks `send`.

### `room-kick`

Remove one or more Wire users from an existing room (Step 6d).
Builds a single Remove-commit covering every leaf belonging to
the listed users (one user can have up to 7 device leaves),
uploads it to `/v{N}/mls/commit-bundles`, and re-syncs the room
metadata.

```bash
kupferdraht-cli room-kick --id <room>@<domain> -u <user>@<domain>
kupferdraht-cli room-kick --id <room>@<domain> -u alice@... -u bob@...   # multi
```

| Flag            | Required | Description                                                                |
|-----------------|----------|----------------------------------------------------------------------------|
| `--id`          | yes      | Room id.                                                         |
| `-u`, `--user`  | yes      | One or more user ids. Repeat the flag for multiple targets.     |

**Self-kick is rejected.** Removing your own last device from a
room collapses your own MLS state in a way that needs the proper
logout / device-revocation lifecycle. Trying surfaces
`KupferdrahtError::InvalidInput` with a clear message.

A user not currently in the room — or a malformed user_id — is
also surfaced as `InvalidInput`; the call is a no-op against
Wire when no leaf can be removed.

Output:

```
room-kick ok
  room_id: <room>@<domain>
  kicked:  N
  epoch:   <new>
  members (M):
    * <self> — <name> @<handle>
      <other> — <name> @<handle>
      ...
```

### `send` (with mentions, Step 6-II-g)

The `send` command auto-parses `@<username>` tokens in the body
and resolves each one to a user id via
`POST /v{N}/list-users`. Each
resolved username becomes a `Mention { start, length,
user id }` entry in the outbound `Text.mentions`,
with offsets in UTF-16 code units to match what
iOS / Android / Web emit. Usernames the backend can't resolve are
left as plain text in the body.

```bash
kupferdraht-cli send --id <room>@<domain> -m "hi @alice, see this"
# Output adds a `mentions: N` line when at least one username
# resolved.
```

The `timeline` printer suffixes mention-carrying lines with
`[mentions: @<uid>@<domain> @<uid>@<domain>]` so the
ids land in the visible output.

### `send`

Encrypt a plain-text `GenericMessage` and POST it to
`/v{N}/mls/messages`. The room must have a local MLS group (run
`room-join` first if Kupferdraht did not create the group). Persists a
`timeline_events` row as `delivery_status='sending'` before the upload
and settles it to `'submitted'` (or `'failed'`) after (Step 97a).

```bash
kupferdraht-cli send --id <room>@<domain> -m "hello"
kupferdraht-cli send --id <room>@<domain> -m "Your one-time code: 123456" --ttl 300
# Retry-safe: the same key prints the first send's handle, nothing is sent twice
kupferdraht-cli send --id <room>@<domain> -m "hello" --idempotency-key order-4711
```

| Flag              | Required | Description                                       |
|-------------------|----------|---------------------------------------------------|
| `--id`            | yes      | Room id.                                |
| `-m`, `--message` | yes      | UTF-8 message body.                               |
| `--ttl <SECS>`   | no       | **Step 89.** Send as a disappearing message with this timer (1 … 31536000 s): official clients show a countdown and delete their copy, Kupferdraht's own row self-redacts too (`Timeline::send_disappearing_text`). `@username` mentions are not parsed in this mode (a disappearing message carries none). |
| `--idempotency-key <KEY>` | no | **Step 130a.** Send under this key (1–128 characters) through `Timeline::send_keyed`: a repeat with the same key prints the first send's handle instead of sending again — or resends a failed send under the same `message_id`; a key used in another room or for a reaction, or still in flight, fails `InvalidInput`. Keys are kept 28 days. Joins the room's MLS group first when it is missing; `@username` mentions are parsed as without the flag. Conflicts with `--ttl`. |

Output:

```
send ok
  room_id:    <room>@<domain>
  message_id: <uuid>
  sent_at:    <rfc3339, local offset>
```

With `--ttl`, two more lines follow:

```
  ttl:        300s
  expires_at: <rfc3339, local offset>
```

With `--idempotency-key`, the key closes the block:

```
  idempotency_key: order-4711
```

### `failed-sends` (Step 79)

List a room's failed sends — `timeline_events` rows with
`delivery_status='failed'` (the upload never reached the backend,
Step 25a) or an abandoned `'sending'` row (the send was interrupted,
Step 97a), oldest first, in the `timeline` rendering (`✗`; a send
still in flight shows `…`). These are
the rows `resend` can re-drive; task / case / marker snapshots are
listed too (nothing hides) but are refused by `resend`. Library:
`Room::failed_sends`.

```bash
kupferdraht-cli failed-sends --id <room>@<domain>
```

Output:

```
failed-sends ok
  room_id: <room>@<domain>
  failed:  N
    [<sent_at rfc3339>] ✗ (<message_id>)  <body or <kind …> preview>[  (reply to <parent_id>)]
```

### `resend` (Step 79)

Re-drive a failed send from its persisted row under the **same
message_id** — text incl. reply / mentions, disappearing text (re-wrapped
with its timer), ping, location, and files (the blob is already on
`/v14/assets`; only the MLS reference travels again). A task / case /
marker snapshot is refused with a pointer at the state-sending command
(`task edit` / `case-set` / `task mark`) — re-sending a stale snapshot
could regress the receivers' state. Library: `Timeline::resend` /
`Timeline::resend_failed`.

```bash
kupferdraht-cli resend --message <message_id>                 # one row; room auto-resolved
kupferdraht-cli resend --id <room>@<domain> --message <id>    # one row, explicit room
kupferdraht-cli resend --id <room>@<domain> --all             # every failed row, oldest first
```

| Flag        | Required | Description |
|-------------|----------|-------------|
| `--message` | with one row | `message_id` of the failed row (from `failed-sends` / `timeline`). |
| `--id`      | with `--all` | Room id. Optional with `--message` (auto-resolved from the message id against the local timeline cache). |
| `--all`     | no       | Re-drive every failed send of the room, oldest first. The pass **stops at the first hard error** (a stuck message must not be overtaken) and leaves the rest `failed` for the next run; snapshot rows are skipped. |

Output (one row):

```
resend ok
  room_id:    <room>@<domain>
  message_id: <uuid>            # unchanged
  sent_at:    <rfc3339>         # re-stamped to the resend instant
```

Output (`--all`):

```
resend ok
  room_id:   <room>@<domain>
  resent:    N
    <message_id>  sent_at <rfc3339>
  skipped:   M
    <message_id>  (snapshot row — re-send the current state instead)
  stopped:   <message_id>: <error>      # only when the pass stopped early
  remaining: K                          # failed rows behind the stop, not attempted
```

A failed resend exits non-zero (the row stays `failed`); a `--all` pass
exits zero and reports its stop in the summary — re-run it once the
backend is back. This is the CLI form of the reconnect contract
(`docs/library.md` "Reconnect contract"): the core never retries on its
own.

### `devices`

List every device registered for the authenticated user
(`GET /v{N}/clients`). Wire enforces a 7-device cap; this command
is the CLI escape hatch when the cap is hit and `login` (which
calls `POST /v{N}/clients`) starts failing.

```bash
kupferdraht-cli devices
```

No flags — reads the current session.

Output (`*` marks the current device):

```
devices ok
  registered: M/7
    * <device_id> [desktop] — <display name> (last_seen: <local time>)
      <device_id> [phone] — <display name> (last_seen: <local time>)
      ...
```

The kind is `phone`, `tablet`, `desktop`, `legal-hold` or `other` (a device
that names no kind, or one this release does not know).

### `key-packages`

Show this device's server-side MLS key-package pool (Step 63,
`GET /v{N}/mls/key-packages/self/{client}/count`). Every peer that
adds this device to a room claims one package; an empty pool
means the device can no longer be added to new rooms. The
sync loop tops the pool back up automatically (below 50 → refill to
100, checked at most once per 24 h); `--replenish` forces the top-up
now.

```bash
kupferdraht-cli key-packages
kupferdraht-cli key-packages --replenish
```

| Flag          | Required | Description                                        |
|---------------|----------|----------------------------------------------------|
| `--replenish` | no       | Force a top-up now (no-op while the pool is healthy). |

Output:

```
key-packages
  server pool:  N (target 100, auto top-up below 50)
  status:       LOW — auto top-up on next sync, or run --replenish
```

### `device-delete`

Revoke a registered device by its id
(`DELETE /v{N}/clients/{id}`). The backend re-authenticates the delete by
the account's password — pass it via stdin (`--password-stdin`) or
be prompted on the TTY. An account without a password, an SSO
user's, answers the prompt with Enter (or pipes an empty line):
no password goes along, and the backend decides (Step 164).

The CLI **refuses** to delete the current device (Kupferdraht's own
session would be revoked mid-call). Use `logout` once Step 6e
ships for that flow.

```bash
kupferdraht-cli device-delete --id <device_id>
kupferdraht-cli device-delete --id <device_id> --password-stdin < pw.txt
echo | kupferdraht-cli device-delete --id <device_id> --password-stdin   # an SSO account
```

| Flag                | Required | Description                                              |
|---------------------|----------|----------------------------------------------------------|
| `--id`              | yes      | Device id (hexadecimal) of the device to delete.         |
| `--password-stdin`  | no       | Read password from stdin instead of prompting.           |

Output:

```
device-delete ok
  device_id: <device_id>
```

Common errors:
- `403 invalid-credentials` — password mismatch, or a password
  given for an account without one; surfaced as `BackendRejected`.
  Re-run with the correct password, or with none.
- `403 missing-auth` — no password given, but the account has one;
  the CLI adds how to enter it.
- `404 client-not-found` — the device id doesn't belong to
  this user (or already deleted). Re-run `devices` to see what
  remains.

### `device-rename`

Give a registered device a new display name (`PUT /v{N}/clients/{id}`).
The name shows up in the device list of every app of the account.

```bash
kupferdraht-cli device-rename --id <device_id> -n "MacBook Pro M2"
```

| Flag           | Required | Description                                          |
|----------------|----------|------------------------------------------------------|
| `--id`         | yes      | Device id of the device to rename.                   |
| `-n`, `--name` | yes      | The new display name.                                |

Output:

```
device-rename ok
  device_id:    <device_id>
  display_name: <new display name>
```

### `account-refresh`

Read the own account and team again (Step 152): `GET /self`, then
`GET /teams/{tid}` for a team member. It prints what the account says now; on
a failure nothing changes and the command exits with the error.

```
account-refresh ok
  display_name:  Alice
  username:      alice
  email:         alice@example.com
  team:          Acme (<team id>)
```

### `profile-set`

Update the authenticated user's profile (Step 2g). At least
one of `--display-name` or `--username` must be supplied; both can
be supplied in one call (each is sent as a separate request).

```bash
kupferdraht-cli profile-set --display-name "Alice (Kupferdraht)"
kupferdraht-cli profile-set --username "alice"
kupferdraht-cli profile-set --display-name "Alice" --username "alice2"
```

| Flag             | Required                  | Description                                                                  |
|------------------|---------------------------|------------------------------------------------------------------------------|
| `--display-name` | one of these two required | Patches `PUT /v{N}/self`.                                                    |
| `--username`     | one of these two required | Patches `PUT /v{N}/self/handle`. The backend keeps usernames unique — one already taken surfaces as `BackendRejected`. |

Output:

```
profile-set ok
  display_name: <new display_name>     # only if --display-name was passed
  username:     <new username>         # only if --username was passed
```

Note: the local `Account` snapshot (visible via `kupferdraht-cli status`)
reflects login-time values until the next `sync`.

### `email-change`

Ask the backend to change the account email (Step 98a, renamed in Step 162 —
the CLI consumer of `Client::request_email_change`). The backend answers
before the address changes: it mails a confirmation link to the new address
and applies the change only once that link is followed, so a success here
means "mail sent", not "email changed".

```bash
kupferdraht-cli email-change --email "new@example.com"
```

| Flag      | Required | Description                                                                 |
|-----------|----------|-----------------------------------------------------------------------------|
| `--email` | yes      | Sends `PUT /v{N}/access/self/email` with `{"email": "..."}`. Must not be empty.     |

Output:

```
email-change ok
  verification sent to: <email>
  the address changes once the link in that mail is followed
```

### `change-password`

Change the account password (Step 27). Prompts on the TTY for the
current password, the new password, and a confirmation — no passwords
are passed as arguments (they would leak into `ps` / shell history).

```bash
kupferdraht-cli change-password
# Current account password: ****
# New password: ****
# New password (again): ****
```

Sends `PUT /v{N}/self/password` with `{"old_password","new_password"}`.
On success Wire **invalidates every device's session**, so all other
devices must re-`login`; registered devices and MLS group state survive.
This session keeps working until its access token expires (~15 min).
`403 invalid-credentials` (wrong current password) and `400` (password
too short / policy) surface as `BackendRejected`.

Output:

```
change-password ok
  every device's session is now invalidated — other devices must re-login.
  this session keeps working until its access token expires (~15 min).
```

### `room-rename`

Rename a room server-side (Step 2g)
(`PUT /v{N}/conversations/{domain}/{id}/name`). Wire emits a
`conversation.rename` event to all members; their clients show
the new name on their next sync.

```bash
kupferdraht-cli room-rename --id <room>@<domain> -n "New room name"
```

| Flag         | Required | Description                          |
|--------------|----------|--------------------------------------|
| `--id`       | yes      | Room id.                   |
| `-n`, `--name` | yes    | New room name.                       |

Output:

```
room-rename ok
  room_id: <room>@<domain>
  name:    <new name>
```

Common errors:
- `403 invalid-op` — the calling user lacks the role to rename
  the room (e.g. read-only member). Surfaced as
  `BackendRejected`.
- `404 no-conversation` — `room_id` doesn't exist or the user
  is not a member.

### `mark-read`

Mark a message as read (Steps 6-II-f, 138): the device-local read
position moves to it (forward only) and the room's hand-set unread
flag clears. Wire-side emits a `Confirmation { type: READ,
first_message_id }` carrying just the supplied id. Recipients stamp
`(message_id, reader_user_id)` into `read_receipts`; Wire web shows a
"read" indicator next to the original message. With `--no-receipt` the
read is private: the position moves, the room learns nothing.

Since Step 129a the read also reaches the account's other devices: a
`LastRead` for the room goes into the personal room, with or without
`--no-receipt`, and their read position follows — Wire's own apps included.
A device not yet in the personal room joins it first. The upload is best
effort: a refusal is logged, the local read stands, the output does not
change.

**Step 10f gate**: when the user has read receipts disabled
(`WIRE_RECEIPT_MODE = 0` — toggled via Wire-Web → Settings →
"Read receipts"), this command short-circuits without sending the
`Confirmation`. The output prints `mark-read skipped` and the
reason. Other Wire clients respect the same setting, so peers
won't expect a receipt.

```bash
kupferdraht-cli mark-read --id <room>@<domain> --message <message_id>
kupferdraht-cli mark-read --message <message_id> --no-receipt
```

| Flag           | Required | Description                                                                       |
|----------------|----------|-----------------------------------------------------------------------------------|
| `--id`         | no¹      | Room id. When omitted, auto-resolved from `--message` against local timeline. |
| `--message`    | yes      | `message_id` of the message to confirm.                                           |
| `--no-receipt` | no       | A private read (Step 138): move the read position, send no `Confirmation`. |

¹ The CLI looks the message up in `timeline_events`. If the
message hasn't been synced locally (run `sync` /
`sync-stream` / `timeline --id <room>` first) or matches multiple
rooms (UUIDv4 collisions don't happen in practice), the CLI
errors out with a hint to pass `--id` explicitly. Same rule
applies to `react`, `delete-message`, `edit`, `reply`.

Output (receipts on):

```
mark-read ok
  room_id:           <room>@<domain>
  target:            <message_id>
  confirmation_event: <fresh uuid>
  confirmed_at:      <rfc3339, local offset>
  read_marker:       <rfc3339, local offset>
```

Output (`--no-receipt` — a private read):

```
mark-read private
  room_id:           <room>@<domain>
  target:            <message_id>
  read_marker:       <rfc3339, local offset>
```

Output (receipts off — gate fired):

```
mark-read skipped
  room_id:           <room>@<domain>
  target:            <message_id>
  reason:            WIRE_RECEIPT_MODE = Off
  read_marker:       <rfc3339, local offset>
```

Output (a room event's item, Step 145 — the marker moves, the room is told nothing):

```
mark-read skipped
  room_id:           <room>@<domain>
  target:            <item_id>
  reason:            a room event, not a message
  read_marker:       <rfc3339, local offset>
```

`read_marker` is the room's device-local read position afterwards —
`none` when the message is not in the local timeline (the position
does not move then; the flag still clears).

The local `read_receipts` table also records the caller's own
receipt so `timeline` shows `✓×N` (where N is the count of
distinct reader user-ids that have confirmed).

Idempotence: receiving the same `Confirmation` for the same
`(message, reader)` pair is a `INSERT OR IGNORE` no-op.

### `mark-unread`

Flag a room unread by hand (Step 138): it needs attention again although
its messages are read. Device-local — Wire carries no message for it, so
no other client and no other device of the account learns of it; the next
`mark-read` of the room (with or without receipt) clears it. Idempotent.
Reads the local store only.

```bash
kupferdraht-cli mark-unread --id <room>@<domain>
```

| Flag   | Required | Description                                   |
|--------|----------|-----------------------------------------------|
| `--id` | yes      | Room id; must be known locally (`sync` first). |

Output:

```
mark-unread ok
  room_id:           <room>@<domain>
  unread:            0
  marked_unread:     true
```

`rooms` shows the flag as `unread: 0 (flagged by hand)`.

### `typing`

Tell a room that this user is typing, then that they stopped (Step 162 — the
CLI consumer of `Room::typing_notice`, Step 21's send side). It sends the start,
holds it `--seconds`, then sends the stop. A stop sends only after a start of
the same process, so one command does both; past 11 seconds the automatic stop
comes first and the explicit one sends nothing. The other members see it in
`sync-stream` as a typing line.

```bash
kupferdraht-cli typing --id <room>@<domain>
kupferdraht-cli typing --id <room>@<domain> --seconds 8
```

| Flag        | Required | Description                                   |
|-------------|----------|-----------------------------------------------|
| `--id`      | yes      | Room id; must be known locally (`sync` first). |
| `--seconds` | no       | How long the notice stands before the stop (default 3). |

Output:

```
typing ok
  room_id: <room>@<domain>
  started; the stop follows in 3 s
  stopped
```

### `react`

Toggle a single emoji reaction on a message (Step 6-II-e).
Wire's `Reaction` payload is the caller's COMPLETE current
set of emojis on the parent (comma-separated CSV); the CLI
loads the existing set, toggles `--emoji` in or out, and
sends the new set.

```bash
kupferdraht-cli react --id <room>@<domain> --message <message_id> --emoji "👍"
# Re-run with the same emoji to toggle off:
kupferdraht-cli react --id <room>@<domain> --message <message_id> --emoji "👍"
# Retry-safe: a repeat with the same key never toggles back
kupferdraht-cli react --message <message_id> --emoji "👍" --idempotency-key like-4711
```

| Flag        | Required | Description                                                                       |
|-------------|----------|-----------------------------------------------------------------------------------|
| `--id`      | no       | Room id. Auto-resolved from `--message` when omitted (see `mark-read`). |
| `--message` | yes      | `message_id` of the message to react to.                                          |
| `--emoji`   | yes      | Emoji to toggle (single, e.g. `👍`).                                              |
| `--idempotency-key <KEY>` | no | **Step 130a.** Toggle under this key (1–128 characters) through `Timeline::send_keyed`: a repeat with the same key prints the first toggle's handle and never flips the reaction back; a new key toggles again. A key used for a message, in another room, or still in flight fails `InvalidInput`. Kept 28 days. The output ends with an `idempotency_key:` line. |

Output:

```
react ok
  room_id:        <room>@<domain>
  target:         <message_id>
  emoji_toggled:  👍
  reaction_event: <fresh uuid>
  applied_at:     <rfc3339, local offset>
```

The `timeline` printer suffixes message lines with their
reaction summary `[👍×2 ❤️×1]` when reactions are present.

Idempotence: the receive path uses Wire's "replace the
sender's full set" semantic, so redelivery of the same
`Reaction` event is a no-op (the resulting set is identical).

### `delete-message`

Delete-for-everyone a previously-sent text message (Step
6-II-d). Wire-side: `GenericMessage { content: MessageDelete
{ message_id } }`. Receivers tombstone the row — body
hidden, but the row stays so reply chains stay renderable. Only your
own messages (from any of your devices) can be deleted for everyone —
another user's message is refused before anything is sent (Step 95b,
ADR-0028).

```bash
kupferdraht-cli delete-message --id <room>@<domain> --message <message_id>
```

| Flag           | Required | Description                                                                       |
|----------------|----------|-----------------------------------------------------------------------------------|
| `--id`         | no       | Room id. Auto-resolved from `--message` when omitted (see `mark-read`). |
| `--message`    | yes      | `message_id` of the message to delete.                                            |

Output:

```
delete-message ok
  room_id:      <room>@<domain>
  target:       <message_id>
  delete_event: <fresh uuid for the delete event itself>
  redacted_at:  <rfc3339, local offset>
```

The local `timeline_events` row gets `body_ct` cleared and
`redacted_at_ms` stamped. The `timeline` printer renders
redacted rows as `<redacted>` with `(deleted)` suffix.

A file message goes entirely (Step 84): its key's row and its cached
ciphertext on this device, and its upload at the server (best effort —
a refusal is logged, the delete stands). A received delete does the
same locally. `download-attachment` of the message then fails with "no attachment
row … or it was deleted".

Idempotence: receiving the same `MessageDelete` twice is a
no-op — the SQL guard `redacted_at_ms IS NULL OR
redacted_at_ms < ?` blocks redelivery from re-firing.

### `edit`

Replace the body of a previously-sent text message (Step
6-II-c). Wire-side: a `GenericMessage { content: MessageEdit
{ replacing_message_id, text { new_body } } }`. The recipient's
client mutates the existing row in place — the original
`message_id` stays valid. Only your own messages (from any of your
devices) can be edited — another user's message is refused before
anything is sent (Step 95b, ADR-0028: every receiver would reject it).

```bash
kupferdraht-cli edit --id <room>@<domain> --message <message_id> -m "<new body>"
```

| Flag             | Required | Description                                                                       |
|------------------|----------|-----------------------------------------------------------------------------------|
| `--id`           | no       | Room id. Auto-resolved from `--message` when omitted (see `mark-read`). |
| `--message`      | yes      | `message_id` of the original to replace.                                          |
| `-m`, `--new-body` | yes    | Updated body.                                                                     |

Output:

```
edit ok
  room_id:    <room>@<domain>
  replacing:  <original message_id>
  new_body:   <new body>
  edit_event: <fresh uuid for the edit event itself>
  edited_at:  <rfc3339 when the edit was applied locally>
```

The local `timeline_events` row for the original message_id has
its body replaced and `edited_at_ms` stamped. The `timeline`
printer suffixes edited lines with `(edited at <ts>)`.

Idempotence: receiving the same `MessageEdit` twice (Wire
redelivery) is a no-op — the SQL `UPDATE` only fires when the
incoming `edited_at_ms` is strictly newer than the persisted
one, so a redelivered older edit cannot roll back a newer one.

### `reply`

Send a text message that quotes a previous one in the same room
(Step 6-II-b). Wire-side: a regular `GenericMessage` whose
`Text.quote.quoted_message_id` points at the parent. Receivers
thread it as a quote / reply.

```bash
kupferdraht-cli reply --id <room>@<domain> --to <message_id> -m "..."
```

| Flag           | Required | Description                                                                                 |
|----------------|----------|---------------------------------------------------------------------------------------------|
| `--id`         | no       | Room id. Auto-resolved from `--to` (the parent's id) when omitted (see `mark-read`). |
| `--to`         | yes      | `message_id` of the parent message (UUID from `send` / `timeline`).                         |
| `-m`, `--message` | yes   | Reply body.                                                                                 |

Output:

```
reply ok
  room_id:    <room>@<domain>
  reply_to:   <parent message_id>
  message_id: <new uuid>
  sent_at:    <rfc3339, local offset>
```

The `timeline` printer renders replies with a `↳ in reply to
<parent>` decoration above the body.

### `ping`

Send a ping to a room (Step 26): a message without content that draws
the room's attention; receivers show it with no body.

```bash
kupferdraht-cli ping --id <room>@<domain>
# A repeated ping, sent again to insist:
kupferdraht-cli ping --id <room>@<domain> --repeated
```

| Flag         | Required | Description                                       |
|--------------|----------|---------------------------------------------------|
| `--id`       | yes      | Room id.                                |
| `--repeated` | no       | Send a repeated ping instead of a plain one.      |

Output:

```
ping ok
  room_id:    <room>@<domain>
  repeated:   false
  message_id: <fresh uuid>
  sent_at:    <rfc3339, local offset>
```

The `timeline` printer renders an inbound ping as `<ping>` or
`<ping (repeated)>`.

### `location`

Share a `Location` (map point) with a room (Step 26). Wire-side this is a
`GenericMessage { location { longitude, latitude, name?, zoom? } }`.

```bash
kupferdraht-cli location --id <room>@<domain> --lat 48.1372 --lon 11.5756
# With a label and zoom level:
kupferdraht-cli location --id <room>@<domain> --lat 48.1372 --lon 11.5756 --name "Marienplatz" --zoom 16
```

| Flag     | Required | Description                          |
|----------|----------|--------------------------------------|
| `--id`   | yes      | Room id.                   |
| `--lat`  | yes      | Latitude in decimal degrees.         |
| `--lon`  | yes      | Longitude in decimal degrees.        |
| `--name` | no       | Optional human-readable place label. |
| `--zoom` | no       | Optional map zoom level.             |

Output:

```
location ok
  room_id:    <room>@<domain>
  lat/lon:    48.1372, 11.5756
  name:       Marienplatz        (only when given)
  zoom:       16                 (only when given)
  message_id: <fresh uuid>
  sent_at:    <rfc3339, local offset>
```

The `timeline` printer renders an inbound location as
`<location 48.1372, 11.5756 "Marienplatz", zoom=16>` (label and zoom
only when present).

### `case-set` / `case-show`

Per-room case state (Step 72c, ADR-0018). `case-set`
patches the folded state — unset flags keep their values — bumps
`revision`, and sends the resulting **full** `CasePayload` snapshot
(no text fallback; plain Wire clients see nothing). Requires the
caller to be a room administrator; the receive-side fold
ignores non-admin snapshots either way. `case-show` prints the
folded state (latest admin-authorized core + display-only
extensions).

```bash
kupferdraht-cli case-set  --id <uuid>@<domain> --title "Building permit, 1 Sample Street"     --state active --external-ref "REF 12/2026-K" --authority BA-Central     --ext source=portal --ext cost_center=4711
kupferdraht-cli case-show --id <uuid>@<domain>
```

| Flag | Description |
|------|-------------|
| `--id` | Room id (required). |
| `--case-ref` | Case identity — honored only on create (default: generated UUID). |
| `--title` / `--case-type` / `--detail` / `--external-ref` / `--authority` | Core text fields. |
| `--state` | `open`\|`active`\|`waiting`\|`resolved`\|`closed`\|`cancelled`. |
| `--assignee` | User id (`<uuid>@<domain>`). |
| `--due-ms` | Deadline (Unix ms). |
| `--priority` | `low`\|`normal`\|`high`\|`urgent`. |
| `--ext KEY=VALUE` | Display-only extras, repeatable; replaces the whole map when given. |

Inviting a member re-broadcasts the current snapshot automatically
(ADR-0018) — a fresh member sees the case on their first sync.

### `timeline`

Print persisted timeline rows for a room (Step 6-II-a), in the order they
arrived, each with its `sent_at_ms`: when the backend took it (Step 151), so a
row delivered late shows an earlier time than the one above it. Outbound
rows (`→`) come from prior `send` calls; inbound rows (`←`) come
from notifications drained on the receive path; a `✗` row is an
outbound send whose upload failed (Step 25a) — `resend` re-drives it
(Step 79).

The CLI implementation drains pending notifications **before**
reading so users get the expected "show me what's new" behaviour
in one shot. Non-text rows render as previews: `<attachment …>`,
`<ping>`, `<location …>`, `<task …>` and — since Step 72b —
`<case <case_ref> rev <n> <title>>` (the folded room state comes
from `case-show`, landing in 72c). A room event (Step 145) prints as
a system line: `* alice@d added bob@d, carol@d`, `* bob@d joined`,
`* bob@d left`, `* alice@d removed bob@d`, `* alice@d renamed the room
to "…"`, `* alice@d created the room "…"`. Since Step 89 a live disappearing
row carries a `⏱ until <ts>` suffix and an elapsed one prints
`(expired)` in place of `(deleted)` — the pre-read drain also runs
the expiry sweep, so a row whose timer passed while the CLI was not
running is already tombstoned when it prints. The underlying library call (`Client::messages` /
`Room::messages` / `Timeline::items`) is still local-cache-only
— long-running consumers should keep `sync-stream` running
separately and treat `timeline` as a pure cache read.

```bash
kupferdraht-cli timeline --id <room>@<domain>
kupferdraht-cli timeline --id <room>@<domain> --limit 10
kupferdraht-cli timeline --id <room>@<domain> --before <message_id>
```

| Flag        | Required | Description                                                            |
|-------------|----------|------------------------------------------------------------------------|
| `--id`      | yes      | Room id.                                                     |
| `--limit`   | no       | Max items to return (omitted = no limit). Returns the newest window of size `limit`, then sorted oldest-first. **Semantic change:** `--limit 0` now prints zero items — the 0-as-no-limit sentinel is gone. |
| `--before`  | no       | Cursor: only items strictly older than this `message_id` are returned. |

Output (oldest-first):

```
timeline ok
  room_id:  <room>@<domain>
  drained:  K       # notifications drained from /v{N}/notifications this call
  items:    N
    [<sent_at rfc3339>] → <own_user_id> (<message_id>)  <body>
    [<sent_at rfc3339>] ← <peer_user_id> (<message_id>)  <body>
    ...
```

### `task add` (Step 60a)

Create and send a task into a room (ADR-0014). The library generates
the stable `task_id` (UUID) and stamps `status: open`; state changes
travel as later full-state updates (Step 60b). Without a fallback
flag the encoding mode derives from the room's task-list marker
(Step 75, ADR-0020): an unmarked room also carries a human-readable
`Text` fallback ("☐ <title> — @<handle>") that official Wire clients
render, a marked room sends the bare payload. `--no-fallback` forces
mode a (bare payload; official clients ignore the message entirely),
`--fallback` forces mode c — an explicit flag always wins.

`--due` takes ISO 8601: `yyyy-mm-dd` (due by **end** of that local
day, 23:59:59), `yyyy-mm-ddThh:mm[:ss]` or `yyyy-mm-dd hh:mm[:ss]`
(local time), or RFC 3339 with explicit offset/`Z`. `--due-ms` remains
as a raw Unix-milliseconds escape hatch (mutually exclusive). The wire
format and library API stay epoch-ms (`due_at_ms`) — an unambiguous,
integer-sortable instant; ISO is the CLI's human boundary only. All
CLI timestamp *output* is RFC 3339 in the local offset, truncated to
seconds (`task list`, `timeline`, send echoes, `config`).

```sh
kupferdraht-cli task add --id <room>@<domain> --title "Prepare deploy" \
  [--description "Runbook: https://…"] \
  [--assignee <uuid>@<domain>] \
  [--due 2026-07-20T15:00] \
  [--priority low|medium|high|urgent] \
  [--no-fallback | --fallback]
```

```
task add ok
  room_id:    <room>@<domain>
  title:      Prepare deploy
  assignee:   <uuid>@<domain>
  due:        2026-07-20T15:00:00+02:00
  priority:   high
  fallback:   auto (from the room's task-list marker)
  message_id: <uuid>
  sent_at:    <rfc3339, local offset>
```

### `task list` (Steps 60b/60c)

The **folded** task list of a room: one entry per `task_id`, latest
full state wins (LWW in arrival order); manually moved tasks come
first in `sort_key` order, the rest by due date (deadlines before
none), then priority (urgent first), then first-seen. Drains pending
notifications first so fresh updates are folded in. A deleted task
message drops out of the fold (its body is wiped); a task whose only
message was deleted disappears. Reads the materialized `tasks` table
(fold-on-write) — no timeline re-fold per invocation.

Cross-room views (Step 60c) replace `--id`: `--mine` lists tasks
assigned to this account that are still open/in-progress;
`--delegated` lists tasks this account created and assigned to
someone else (any status, so progress stays visible).

```sh
kupferdraht-cli task list --id <room>@<domain>
kupferdraht-cli task list --mine
kupferdraht-cli task list --delegated
```

```
task list ok
  room_id: <room>@<domain>
  tasks:   N
    ☐ "<title>" [open] @<assignee> due=<rfc3339> prio=<p>  (task_id=…, updated=<rfc3339>, by=<creator>)
    ☑ "<done title>" [done]  (task_id=…, updated=<rfc3339>, by=<creator>)

task list --mine ok
  tasks: N
    ☐ "<title>" [open] @<me>  (room=<room>@<domain>, task_id=…, updated=<rfc3339>)
```

### `task done` / `task assign` / `task edit` (Step 60b)

Change a task by sending a new **full-state** message (create ==
update, ADR-0014): the CLI reads the current folded state, applies the
change, and sends the result — every receiver folds it in (LWW).
`--task` takes the stable `task_id` printed by `task list`. All three
accept `--no-fallback` / `--fallback`; without either flag the mode
derives from the room's task-list marker (ADR-0020). `edit` is
set-only: fields can be set, not cleared; `--status open` on a done
task reopens it.

```sh
kupferdraht-cli task done   --id <room>@<domain> --task <task_id>
kupferdraht-cli task assign --id <room>@<domain> --task <task_id> -u <uuid>@<domain>
kupferdraht-cli task edit   --id <room>@<domain> --task <task_id> \
  [--title "…"] [--description "…"] [--assignee <uuid>@<domain>] \
  [--due <iso-8601>] [--priority low|medium|high|urgent] \
  [--status open|in-progress|done|cancelled]
```

```
task done ok
  room_id:    <room>@<domain>
  task_id:    <task_id>
  message_id: <uuid>
  sent_at:    <rfc3339, local offset>
```

### `task move` (Step 60c)

Move a task in the room's manual order. The CLI computes a fractional
`sort_key` strictly between the `--after`/`--before` neighbors
(omitting one means the corresponding end of the list; omitting
**both** moves the task to the front of the manual order — the way to
key a room's first task) and sends it as an ordinary full-state
update — a move touches exactly one task. Manual ordering opts in per
task: a referenced neighbor must already carry a `sort_key` (i.e.
must have been moved itself); keyless tasks sort after all keyed
ones.

```sh
kupferdraht-cli task move --id <room>@<domain> --task <task_id> \
  [--after <task_id>] [--before <task_id>] [--no-fallback | --fallback]
```

```
task move ok
  room_id:    <room>@<domain>
  task_id:    <task_id>
  message_id: <uuid>
  sent_at:    <rfc3339, local offset>
```

### `task mark` (Step 75)

Set or clear the room's task-list marker (ADR-0020): a
`TaskListMarker` full-state message (`GenericMessage` field 262002,
bare payload — official Wire clients see nothing). Any member may
flip it; there is no admin gate. A marked room groups under
task-list navigation in consumers (`Room::is_task_list()`), task
sends default to the bare payload, and `invite_members`
re-broadcasts the marker plus every task's folded state to late
joiners. `task list` shows the marker state.

```sh
kupferdraht-cli task mark --id <room>@<domain> [--clear]
```

```
task mark ok
  room_id:   <room>@<domain>
  task_list: marked
```

### `logout`

Sign out of the backend (Step 6e-2; through the device manager since
Step 78 — `Kupferdraht::logout`). Issues `POST /v{N}/access/logout` to
revoke the refresh cookie server-side and marks the account
signed out: it is no longer the active account, so the next command
answers "no persisted account — run `kupferdraht-cli login` first". With
`--purge-device`, **also** issues `DELETE /v{N}/clients/{device_id}`
first to remove the registered device entirely (frees a 7-cap slot) —
re-authenticated by the account's password; an account without one, an
SSO user's, answers the prompt with Enter (Step 164). With `--purge-local`, the SDK
forgets the account on this device: its directory under
`accounts/<id>/` (databases, locks, attachment cache), its keystore entries and
its registry row; other accounts of the home, `global.db` and `home.id`
are untouched. The CLI itself deletes no file and no keystore entry.

```bash
# Sign out — kills the refresh cookie, keeps the device and the data:
kupferdraht-cli logout

# Also delete the device at the backend (the data stays here):
pbpaste | kupferdraht-cli logout --purge-device --password-stdin

# Leave this device for good — device deleted, account forgotten here:
pbpaste | kupferdraht-cli logout --purge-device --purge-local --password-stdin
```

| Flag                 | Required | Description                                                                              |
|----------------------|----------|------------------------------------------------------------------------------------------|
| `--purge-device`     | no       | Also delete the device at the backend (the password; none — Enter — for an SSO account). |
| `--purge-local`      | no       | Also forget the account on this device: databases, keys, registry row.                   |
| `--password-stdin`   | no       | Read password from stdin. Only relevant with `--purge-device`. Without it, the CLI prompts. |

Output:

```
logout ok
  account_id:   <uuid>@<domain>
  device_id:    <device_id>
  purge_device: true | false
  purge_local:  true | false
  local state:  preserved (signed out; other accounts untouched) | forgotten (databases, keys and registry row of the account)
  device:       still registered at the backend | deleted at the backend
  next login:   reuses this device | will register a fresh device + MLS identity
```

Common errors:
- `403 invalid-credentials` (logout) — refresh cookie already
  invalid (e.g. previously logged out). Surfaced as
  `BackendRejected`.
- `403 invalid-credentials` (delete-device) — wrong password.
  Surfaced as `BackendRejected`. Nothing local changes in this case
  (delete-device runs first); the call can be repeated.

Notes:
- Without either purge flag, local state is preserved and the next
  `login` reuses this device via the Step 7e reuse path (no extra
  7-cap slot consumed).
- `--purge-local` alone leaves the device registered at the backend —
  the next `login` registers a fresh one, and the old device keeps its
  slot until `device-delete` removes it.

### `account-forget`

Forget an account on this device without a session (Step 78 —
`Kupferdraht::forget_account`): its directory under `accounts/<id>/`,
its keystore entries and its registry row go; other accounts of the
home are untouched. Reads only the device registry — no account unlock
and no network call. The device stays registered at the backend: delete
it with `device-delete` from another device, or sign in and use
`logout --purge-device` instead.

```bash
kupferdraht-cli account-forget --id <uuid>@<domain>
```

| Flag       | Required | Description                                                  |
|------------|----------|--------------------------------------------------------------|
| `--id`     | yes      | Account id, as printed by `kupferdraht-cli accounts`. |

Output:

```
account-forget ok
  account_id:   <uuid>@<domain>
  local state:  forgotten (databases, keys and registry row of the account)
  device:       still registered at the backend (delete it with device-delete from another device)
```

Common errors:
- `InvalidInput: unknown account: …` — the registry does not know the
  id (never logged in here, or already forgotten).
- The access token expires naturally within its remaining ~15 min
  TTL; logout only kills the refresh cookie that would otherwise
  rebind it.

### `room-leave`

Leave a room (Step 6e-1). Issues
`DELETE /v{N}/conversations/{domain}/{id}/members/{self_d}/{self_uuid}`
to Wire — the **server** then produces the MLS Remove commit on the
leaver's behalf via its external-sender authority (observations.md §31,
the flow every Wire client uses). Locally, Kupferdraht discards the persisted MLS group
state and re-syncs metadata so the room drops out of `rooms`.

After a successful leave:
- `rooms` no longer lists the room.
- `send` against the room id fails (no local group).
- The remaining members receive the server-built Remove commit
  via their `/v{N}/notifications` stream.

```bash
kupferdraht-cli room-leave --id <room>@<domain>
```

| Flag    | Required | Description           |
|---------|----------|-----------------------|
| `--id`  | yes      | Room id.    |

Output:

```
room-leave ok
  room_id: <room>@<domain>
```

Common errors:
- `403 invalid-op` — the calling user lacks the role to leave
  this room.
- `404 no-conversation` — `room_id` is unknown or the user is
  not a member.

---

### `room-delete`

Delete a team room for **everyone** (Step 23) — a team-admin
action, distinct from `room-leave` (which only removes you). Issues
`DELETE /v{N}/teams/{tid}/conversations/{cid}`; the owning team id is
read from the room's `team` field, falling back to your own team
(`GET /self`) since the backend's room-list response often omits it. An
account in no team is rejected. A `404` (already gone) is treated as
idempotent success. On success the cache is re-synced so the room drops
out of `rooms`.

```bash
kupferdraht-cli room-delete --id <room>@<domain>
```

| Flag    | Required | Description           |
|---------|----------|-----------------------|
| `--id`  | yes      | Room id.    |

Output:

```
room-delete ok
  room_id: <room>@<domain>
```

Common errors:
- `InvalidInput` — `room_id` is not a team room (no owning
  team); use `room-leave` instead.
- `403` — the calling user lacks the team-admin role.

---

### room-access-show / room-access-set / room-access-allow-guests (Step 8b)

Show and set who may join a room and how: its join rules and the users
allowed (typed by Step 163c). The prerequisite for `join-link-generate`:
the backend refuses a join link (`403 access-denied`) for a room whose
join rules lack `join-link`. A room Kupferdraht creates admits by invite
only.

```bash
kupferdraht-cli room-access-show --id <room-id>
kupferdraht-cli room-access-set --id <room-id> \
    --join invite,join-link \
    --allow team-members,non-team-members,guests
kupferdraht-cli room-access-allow-guests --id <room-id>   # the same, in one word
```

`room-access-show` asks the backend
(`POST /v{N}/conversations/list`), so the output is the live state, not
the local sync snapshot:

```
room-access
  room_id:    <room>@<domain>
  join_rules: [invite, join-link]
  allowed:    [team-members, non-team-members, guests]
```

`--join` is comma-separated: `private` (nobody joins, the room keeps its
members), `invite` (a member adds the user), `join-link` (by the room's
join link), `link` (by a link the backend defines; Kupferdraht never sets
it). `--allow` is comma-separated: `team-members`, `non-team-members`,
`guests` (no account), `services` (bots). Both must name at least one
value; an unknown name is refused before any request.

`allow-guests` sets what the official clients set when guest links are
turned on in a room's settings: `invite,join-link` for
`team-members,non-team-members,guests`.

**Errors:**
- `403 access-denied` / `403 action-denied` — caller's role lacks
  the `modify_conversation_access` permission.
- `403 invalid-op` — the backend rejected the combination as invalid
  (e.g. `link` without `join-link` in some team configurations).
- `404 no-conversation` — unknown room.

### join-link-generate (Step 8)

Issue (or fetch the existing) reusable guest-link for a
room. Sends
`POST /v{N}/conversations/{cnv}/code`. Prints the link the backend
issues (`https://account.<operator>/conversation-join/?key=…&code=…`)
and whether the link is password-protected.

```bash
kupferdraht-cli join-link-generate --id <room-id>      # open link
kupferdraht-cli join-link-generate --id <room-id> -p   # password-protected (TTY prompt)
```

`-p` reads the password from the TTY (no echo). Wire requires
≥ 8 characters when present.

**Errors:**
- `403 access-denied` — caller's role can't issue codes.
- `404 no-conversation` — unknown room.

### join-link-current (Step 8)

Fetch the room's current guest link via
`GET /v{N}/conversations/{cnv}/code`. Prints `(no link issued)`
when none is on file.

```bash
kupferdraht-cli join-link-current --id <room-id>
```

### join-link-revoke (Step 8)

Revoke the room's current guest link via
`DELETE /v{N}/conversations/{cnv}/code`. Idempotent: revoking a
non-existent code prints success.

```bash
kupferdraht-cli join-link-revoke --id <room-id>
```

### join-via-link (Steps 8, 122, 163c)

Redeem a join link and MLS-join the room it names. The link's URL — as
`join-link-generate` prints it — carries the link's secret, so it is
read on the TTY (no echo) or, with `--url-stdin`, as the first line of
stdin, never from an argument (Steps 137, 163c). A URL that is no join
link is refused before any request. Four phases:
`GET /v{N}/conversations/join` (the room the link names),
`POST /v{N}/conversations/join` (membership), `sync_metadata`, then the
Step-3 external-commit `join_room` — skipped when the room's group is
here already. Prints the `room_id` of the joined room.

```bash
kupferdraht-cli join-via-link                            # prompts for the URL (no echo)
kupferdraht-cli join-via-link --url-stdin < link.txt
kupferdraht-cli join-via-link --url-stdin -p < link.txt  # the password is prompted on the TTY
```

`-p` reads the link's password from the TTY (no echo); supply it
when the link was issued password-protected. Step 122 dropped
`--domain`: the link does not carry it, and the room id finds the
room. Step 163c replaced `--code` / `--key-stdin` by the URL.

**Errors:**
- `403 invalid-conversation-password` — wrong password (or none
  supplied for a protected link).
- `404 no-conversation-code` — link revoked, never issued, or of
  another operator (a redeem reaches only the own backend's
  rooms); nothing was redeemed.
- `409 guest-links-disabled` — Wire team has the feature off.

### settings (Step 10c)

List the server's settings (the team-level ones) as persisted at
the last successful login or `feature-config.update` event. Reads from
the local store only — no network call. Empty when login has not yet
populated the V18 `feature_configs` table.

```bash
kupferdraht-cli settings                   # list every persisted entry
kupferdraht-cli settings --name fileSharing  # detail for one entry
```

**Brief listing format:** `<name>  <status>  <config_json>` per row,
sorted alphabetically by name.

**Detail format:** four lines — `name`, `status` (`—` when null),
`last_synced_at` (RFC 3339), raw `config_json`. Use this for settings whose
brief `config_json` is too long to read inline.

**Typical output for a full-plan team:** 30+ entries on a full team
plan — `fileSharing`, `mls`, `mlsE2EId`, `selfDeletingMessages`,
`appLock`, `legalhold`, `classifiedDomains`, `conferenceCalling`,
`digitalSignatures`, plus further team features (`cellsInternal`,
`apps`, `meetings`, `validateSAMLemails`, …). The exact set depends
on the team's plan and Wire-side feature flags. Trimmed-down team
plans may show fewer.

**Note:** Kupferdraht does not yet *react* to most of these — typed getters
(`Client::file_sharing` for Step 11, `Client::read_receipt_setting` for
Step 6-II-f gating) land in 10e. The brief listing is the diagnostic
surface for "what does the server say about this team?".

### account-data (Step 10c)

List the authenticated user's account data as persisted at the last
login or `user.properties-set` event. Reads from the local store
only — no network call.

```bash
kupferdraht-cli account-data                       # list every entry
kupferdraht-cli account-data --key WIRE_RECEIPT_MODE  # detail for one
```

**Brief listing format:** `<key>  <value-or-truncated>` per row,
sorted alphabetically. Values longer than 80 bytes are replaced by
`<N bytes — run with --key for full output>`; Wire-Web's `webapp`
blob can be multiple KB and is the most common offender.

**Detail format:** three lines — `key`, `last_synced_at`, full
`value`.

**Out of scope (V1):** `PUT /v{N}/properties/{key}` and
`DELETE /v{N}/properties/{key}` are intentionally not implemented per
ADR-0012 §Out of scope. Kupferdraht reads only; the user sets and clears
account data via Wire's other clients. The next sync cycle picks the
new value up via the `user.properties-set` event (Step 10d).

### send-file (Step 11h)

Encrypt + upload + MLS-send a file as an attachment
(Step 11, ADR-0011). The team's `fileSharing` policy (Step 10e)
gates the call before any Wire network traffic — `Disabled`
rejects with `InvalidInput`, `Enabled` proceeds (the common case per
Step-10 carryover §C).

```bash
kupferdraht-cli send-file --id <room>@<domain> --path <path> --mime <mime>
```

| Flag       | Required | Description                                                         |
|------------|----------|---------------------------------------------------------------------|
| `--id`     | yes      | Room id.                                                  |
| `--path`   | yes      | Plaintext file path. Streamed through AES-256-CBC + SHA-256.        |
| `--mime`   | yes      | Mime type (e.g. `image/png`), carried in the attachment reference.  |

Output:

```
send-file ok
  room_id:    <room>@<domain>
  path:       <local-path>
  mime:       <mime>
  message_id: <fresh uuid>
  sent_at:    <rfc3339, local offset>
```

**Cache:** the encrypted ciphertext tempfile is moved into
`~/.kupferdraht/<account_id>/attachments/<message_id>.enc` after a
successful send so a future `download-attachment` on the same device
hits the local file. Plaintext is never persisted by Kupferdraht
(ADR-0011 §Plaintext persistence).

**Errors:**
- `InvalidInput` — `fileSharing` policy rejected (disabled or
  mime not in allow-list), or `--path` unreadable.
- `BackendRejected` — `/v14/assets` returned 4xx/5xx (413 =
  attachment exceeds Wire's per-message cap; 403 =
  `not-allowed-by-team-feature-config` if Wire-server enforces
  the policy server-side too).

### download-attachment (Step 11h)

Download + decrypt an inbound attachment that has been dispatched
into the local store. Verifies SHA-256 against the value the
MLS-protected attachment reference carries; rejects
tampered ciphertext with `IntegrityCheck`. Wire answers the download
of a local attachment with `302` to a pre-signed URL on its attachment store; the
command follows that one redirect without credentials (Step 141). A
download longer than the sender's declared size (`size_bytes`) plus
32 bytes stops with `IntegrityCheck` and leaves nothing in the cache
(Step 160). A file deleted for everyone has no attachment row any more and
fails with `InvalidInput` (Step 84).

```bash
kupferdraht-cli download-attachment --message <id> [--id <room>] [--save-to <path>]
```

| Flag         | Required | Description                                                                       |
|--------------|----------|-----------------------------------------------------------------------------------|
| `--message`  | yes      | `message_id` of the attachment message.                                           |
| `--id`       | no       | Room id. Auto-resolved from `--message` against the local timeline cache when omitted (same resolver as `mark-read`). |
| `--save-to`  | no       | Filesystem path to write the decrypted plaintext to. Without this flag, prints metadata only — useful for inspecting multi-megabyte attachments before deciding to decrypt. |

Output (metadata only — no `--save-to`):

```
download-attachment (metadata only — pass --save-to <path> to decrypt)
  message_id: <id>
  room_id:    <room>@<domain>
  filename:   <the sender's filename or —>
  mime:       <mime type>
  size_bytes: <plaintext size>
  sender:     <user-id>
  cached:     <path of the cached ciphertext or —>
```

Output (`--save-to <path>` supplied):

```
download-attachment ok
  message_id: <id>
  room_id:    <room>@<domain>
  filename:   <the sender's filename or —>
  mime:       <mime type>
  size_bytes: <plaintext size>
  sender:     <user-id>
  saved_to:   <path>
```

**Cache:** the encrypted ciphertext is downloaded once and cached
at `~/.kupferdraht/<account_id>/attachments/<message_id>.enc`; subsequent
calls re-decrypt from the cache without re-hitting Wire.

**Errors:**
- `InvalidInput` — the sender used AES-GCM (unsupported in
  V1 per ADR-0011 §AES-GCM toleration); attachment not in local
  store; no store available (client built without `base_dir`).
- `IntegrityCheck` — SHA-256 mismatch over the downloaded
  ciphertext. Suggests a tampered Wire `/v14/assets` response.
- `BackendRejected` — `/v14/assets/...` returned 4xx/5xx.

### Pre-smoke checklist for Step 11h live tests

Step-10 learnings carryover §D + §E (see
`docs/plan/archive/11-asset-content.md` §11e) flag two pre-flight tasks
before exercising the attachment pipeline against a live backend:

1. **Counterpart sender available** — for the inbound round-trip
   you need a second account that can emit an attachment from an official Wire client
   into a shared room. Without this you cannot validate the
   decrypt path end-to-end; outbound-only smoke is fine but
   doesn't pin the receive side.
2. **Wire-Web still emits `AES_CBC`** — open Wire-Web DevTools →
   Network → inspect a Wire-Web attachment upload's MLS payload →
   confirm `Asset.RemoteData.encryption = 0` (AES_CBC). If it
   shows `1` (AES_GCM), Wire's deployed format has changed
   during Step 11's implementation window — stop and open a
   follow-up ADR before running the inbound smoke.

---

### avatar (Step 144)

Show or set avatars. Every image is decoded and written anew by Kupferdraht: JPEG,
or PNG where it is transparent, with the metadata gone.

```bash
kupferdraht-cli avatar get --user <uuid>@<domain> [--size thumbnail|full] --out <file>
kupferdraht-cli avatar get --team --out <file>
kupferdraht-cli avatar upload <file>     # JPEG, PNG, GIF or WebP; at most 4 MiB, 4096 × 4096
kupferdraht-cli avatar remove
```

`avatar get` prints the MIME type, the size and the path, or `avatar: —` for a user
or team without one, and then writes no file. `avatar upload` prints the new
`avatar_version`. `room-members` prints each member's `avatar_version`.

## Workflows

### First-time setup (fresh device)

```bash
kupferdraht-cli login --api-url https://nginz-https.example.com -e you@example.com
kupferdraht-cli status                              # confirm session persisted
kupferdraht-cli sync                                # populate rooms cache
kupferdraht-cli rooms                               # see what's there
kupferdraht-cli rooms-join-all                      # bootstrap into every room (establishes the personal room, Step 86)
kupferdraht-cli personal-room                       # your notes-to-self room: room_id, epoch, how it was found
kupferdraht-cli room-members --id <some-room>       # verify membership
kupferdraht-cli send --id <some-room> -m "hello"    # send your first message
```

### Daily use after a previous login

```bash
# resume auto-refreshes a stale token; re-login only if the refresh cookie expired:
kupferdraht-cli status                              # optional: inspect token age
# Then:
kupferdraht-cli sync                                # refresh metadata + drain events (Step 14b)
kupferdraht-cli rooms                               # see updates
```

### Live regression baseline

Before testing a new Step's CLI subcommand against Wire, prove
Steps 1–6b still work end-to-end:

```bash
./scripts/smoke-baseline.sh
```

The script walks `status` → `sync` → `rooms` →
`send` (into a known-good 2-member room) and exits non-zero on the
first failure. The send target is
`KUPFERDRAHT_BASELINE_ROOM=<room-id>` (required).

---

## See also

- `README.md` — high-level Kupferdraht overview and quickstart.
- `docs/library.md` — the Rust `kupferdraht-core` library API
  (`ClientBuilder`, `Client`, `Room`, `Timeline`, …).
- `docs/bindings.md` — Kotlin / Swift / WASM consumption of the
  generated UniFFI bindings.
- `docs/wire/api-notes.md` — Wire HTTP endpoint observations.
- `docs/wire/mls-deviations.md` — places Wire deviates from
  RFC 9420.
- `docs/observations.md` — Wire/MLS observation log, indexed §1…§N (resolved changes: `CHANGELOG.md`; open items: `open.md`).
- `PLAN.md` — the ten-step roadmap that drives the CLI's growth.


---

### Example Workflow:

```bash
  ./target/release/kupferdraht-cli login --api-url https://nginz-https.example.com -e you@example.com
  ./target/release/kupferdraht-cli status
  ./target/release/kupferdraht-cli sync
  ./target/release/kupferdraht-cli rooms | grep -B1 -A4 "<room name>"
```

Note the <uuid>@<domain> of the new group from the output; below, replace <ROOM> with that id.

```bash
  ./target/release/kupferdraht-cli rooms-join-all
  ./target/release/kupferdraht-cli room-members --id <ROOM>
  ./target/release/kupferdraht-cli room-invite --id <ROOM> -u 8d1f2c34-aaaa-bbbb-cccc-dddddddddddd@example.com
  ./target/release/kupferdraht-cli room-members --id <ROOM>
  ./target/release/kupferdraht-cli send --id <ROOM> -m "6c smoke ok"
```