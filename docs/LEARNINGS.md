# Kupferdraht — Session Learnings (2026-04-21 / 2026-04-22)

This document captures what we learned across the first two weeks
of live-testing Kupferdraht against a live Wire v14 backend. It is deliberately
retrospective: what turned out to be wrong, what surprised us,
what the next implementation pass should internalize from day one.
It is not a status report — for the current state of the code,
see `CLAUDE.md` "Current Status" and `docs/observations.md`.

> **Second-pass learnings (Steps 1–6b, 2026-04-23 → 2026-04-28)
> live in [`observations.md`](observations.md) §16 onwards.** The most
> recent entries are the canonical record of every Wire-API
> landmine and openmls quirk discovered while shipping the second
> implementation pass. Read docs/observations.md after this document.

The observations are grouped by category. Each entry states the
original assumption, what actually happened on the live backend, and the
adjustment we made (or still need to make).

---

## 1. Wire API version assumptions

### 1.1 We started on v5; Wire is on v14

We pinned `CLIENT_SUPPORTED = &[5]` because v5 was the version we
had manually read the Kalium source for, and "Wire keeps old
versions alive" made it feel safe. It wasn't.

**What went wrong:**

- Login, `/clients`, `/mls/public-keys`, and every HTTP call we
  exercised works on v5 because Wire's nginx routes them through
  to backends that still handle the v5 shape. That gave us false
  confidence.
- The event stream (`/v5/await`) returned a **generic nginx 403**.
  The versioned route doesn't exist anymore on nginx.
- Falling back to `/await` (unversioned, the v0–v8 path per
  Kalium's `NotificationApiV0`) handshaked successfully, but the
  upstream only delivered **binary frames that didn't decode as
  JSON** and **no message events arrived** even while iOS was
  actively sending.
- v9 introduced `ConsumableNotifications` with per-event
  acknowledgment and a new `/v{N}/events` endpoint. Wire's server
  has effectively migrated to this; the old stream is a nginx-
  level compatibility stub with no usable upstream.

**What to do differently:**

- Pick the **current documented version** (v14 per
  `reference/wire.swagger.json`) as the target. Wire maintains older
  versions for a year or two but features migrate forward; the
  actively-tested server code path is always the current one.
- Accept the consequence: ConsumableNotifications (per-event ack,
  `EventAcknowledgeRequest`, sync markers) is the event-stream
  reality. Don't try to use the v0–v8 model.
- Validate version choice by trying **one endpoint from each
  category** (auth, conversation listing, event stream) before
  building out the HTTP surface, not after.

See observations.md §14 and §15 for the full diagnostic trail.

### 1.2 Wire's MLS ciphersuite is P-256, not the RFC default

We initially set `MLS_CIPHERSUITE =
MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519` (ciphersuite 0x0001)
because it is the RFC 9420 "reference" suite and what openmls's
examples use.

**What went wrong:**

- Every existing Wire conversation's `GroupInfo` reports
  ciphersuite **0x0002**
  (`MLS_128_DHKEMP256_AES128GCM_SHA256_P256`). P-256 presumably
  lets iOS clients back their signing keys with Secure Enclave,
  which only supports NIST curves.
- Our Ed25519-credential KeyPackages could not be claimed into
  P-256 groups; external commits failed with
  `LeafNodeValidation(UnsupportedCredentials)`.
- Discovered only when the first `conversation-rejoin` test hit
  the error — all prior testing (create own group on CS1) hid
  the mismatch because we controlled both sides.

**What to do differently:**

- Fetch `GroupInfo` from any existing conversation **before**
  picking a ciphersuite. The conversation's first 4 bytes after
  `ProtocolVersion=0x0001` are the ciphersuite u16 and they
  dictate what our client has to match.
- Plan for **multi-ciphersuite support** as a follow-on. Wire
  publishes multiple removal keys (`ed25519`,
  `ecdsa_secp256r1_sha256`, …) under `/mls/public-keys`; a
  production-grade client maintains per-suite signature keys and
  KeyPackage pools and picks at runtime based on the target
  conversation's suite.

See CHANGELOG.md §13 and ADR-0008.

### 1.3 RequiredCapabilities expects X509 support

We set the leaf node's capabilities to `[CredentialType::Basic]`
and assumed that was enough because our credential is Basic.

**What went wrong:**

- Wire's e2ei-enrolled groups declare `X509Credential` in their
  `RequiredCapabilities` extension. This means **every member
  must declare they understand X509 leaves**, even if their own
  leaf is Basic.
- External-commit join fails with
  `LeafNodeValidation(UnsupportedCredentials)` because our leaf's
  capabilities list doesn't include `X509`.

**What to do differently:**

- Declare `[Basic, X509]` as supported credential types from day
  one. This is not a claim that we enroll X509 — it's a declaration
  that we can validate a fellow member's X509 leaf.
- Same logic may apply to other group requirements (extensions,
  proposal types). When building our own groups, set
  `RequiredCapabilities` to the smallest intersection of what
  every current and future member can support.

See docs/observations.md references and the Step 2b/1 commit message.

### 1.4 Z-Client is injected from the access token, not set by the client

Wire's backend scopes some endpoints (notably `/mls/commit-bundles`
and `/mls/messages`) to a specific client device. We assumed we
could set `Z-Client: <client_id>` ourselves on the request.

**What went wrong:**

- Wire's **nginx strips** client-supplied `Z-Client` headers on
  the way in. The header visible to the backend comes from a
  different source: nginx itself injects it based on the
  `client_id` claim inside the access token.
- Our `/login` access token carries only the user claim (no
  client, because the client wasn't registered yet at login time).
- `/mls/commit-bundles` rejected our upload with
  `400 "Header Z-Client is required"` even though we were setting
  the header — nginx had stripped it and the token didn't carry
  the claim either.

**What to do differently:**

- After `POST /clients` succeeds, immediately call
  `POST /access?client_id=<id>` with the zuid cookie to re-issue
  the access token **bound to the new client**. Every subsequent
  refresh passes `client_id` along so the token stays scoped.
- Do not trust that HTTP-header pass-through is symmetric between
  Wire's documented API shape and what actually reaches the
  backend — nginx sits in the middle.

See CHANGELOG.md entries for `auth: rebind access token to
client_id after registration`.

### 1.5 Commit-bundle segments must be MlsMessage-framed

The `POST /mls/commit-bundles` endpoint accepts a concatenation of
three TLS-serialized parts. We wrote `commit || group_info ||
welcome?` with `group_info.tls_serialize_detached()` (raw
GroupInfo).

**What went wrong:**

- Wire parses each segment as a full `MlsMessage` envelope
  (`ProtocolVersion || WireFormat || body`). A raw `GroupInfo`
  has no such envelope; Wire's parser reads whatever byte lands
  at the wire-format position and errors out with
  `400 "Unknown ContentType: 31"` (or whatever random byte
  happens to be there).
- openmls provides `impl From<GroupInfo> for MlsMessageOut`; that
  wraps the GroupInfo in the MlsMessage envelope. Using the
  wrapper fixed it.
- The commit and welcome segments happened to come from openmls
  as `MlsMessageOut` already, so they framed correctly — masking
  the bug until we built the GroupInfo segment specially.

**What to do differently:**

- **Every segment of a commit bundle must be MlsMessage-framed,
  without exception.** Enforce this at the helper-function level
  so no callsite can accidentally pass a raw-struct bytes.

### 1.6 WebSocket auth is not HTTP auth

We built the event-stream WebSocket with `Authorization: Bearer`
and `Z-Client` handshake headers, identical to the HTTP API.

**What went wrong:**

- nginx either strips custom headers on WebSocket upgrade, or
  uses a different auth module on the WebSocket path. Bearer
  headers alone yielded `403 Forbidden`.
- The working pattern (found by experiment against the backend and
  confirmed in our tests): pass `?access_token=<token>` as a
  query parameter. (Correction 2026-10-20: the original entry
  credited "Kalium's v0 behavior"; Kalium authenticates its
  WebSocket with a Bearer header via Ktor and never uses the query
  parameter, so that attribution was wrong.) This is the
  JS-compatible channel because
  browser `new WebSocket()` can't set custom headers, so Wire
  standardized on it.
- Keep the `Authorization: Bearer` header too for defensive
  redundancy — some deployments accept it, none reject having
  it alongside the query param.

**What to do differently:**

- Default WebSocket auth goes through the query parameter. Treat
  headers as secondary.
- Do not assume HTTP and WebSocket auth surfaces are identical,
  even when pointed at the same server.

---

## 2. Implementation-order misconceptions

### 2.1 Step 2b (external-commit rejoin) was planned late; reality demands it early

PLAN.md's original "Suggested Order" placed Step 2b *after* Steps
5 and 6: `3 → 4a → 5 → 6 → 2b → 4b → 7 → 8 → 9`. The rationale was
that 2b is a "legacy cleanup" — joining conversations we're
already a member of on some other device.

**What went wrong:**

- A fresh Kupferdraht-CLI client is **never** a member of any existing
  Wire conversation. Our CLI registers a new `client_id` at
  login; the user's iOS-device leaves in every existing group
  are unrelated to our leaf.
- Without Step 2b, Step 5 (send) has no local MLS state to
  encrypt against for any pre-existing conversation. Step 6
  (receive) similarly has no state to decrypt against.
- Live-testing Step 5 and 6 against production-existing
  conversations was therefore **blocked by 2b**, not enabled by
  it.
- We pivoted mid-session: 2b/1 (per-conversation rejoin) landed
  before 5, and the planned 2b/2 (bulk auto-rejoin inside
  `sync()`) was deferred as a production-UX polish.

**What to do differently:**

- In the new plan, put **rejoin/join-existing infrastructure**
  right after account/session setup. A fresh client's first
  real action against an established Wire account is to join
  the groups the user is already a member of on other devices.
- The "forward-message-only" post-compromise-security caveat
  (mentioned in the original Step 2b rationale as "2b alone is
  useless without historical message access") is a MLS property,
  not a 2b flaw. Accepting it is correct.

### 2.2 Step 4 was a monolith; splitting it helped

Original Step 4 bundled: SQLite migration + per-field DEK
encryption + KEK keystore integration + LockedSession vs
UnlockedSession types + AuthMode stubs. Big, scary, deferred-by-
its-own-size.

**What went wrong:**

- Steps 3f (add_members) and 3g (remove_members) landed as code,
  but couldn't be live-tested cross-process because the MLS
  group state lived only in `OpenMlsRustCrypto`'s `MemoryStorage`.
- Each subsequent Step (5, 6) would have hit the same blocker.
- Step 4 didn't block on lack of design; it blocked on lack of a
  *narrow enough chunk* to ship.

**What we learned:**

- Persistent MLS state *alone* (no encryption, no keystore, no
  session-lock typing) is a useful slice. We split Step 4 into
  **4a (persistent state)** and **4b (encryption + session
  lock)**.
- 4a shipped in a day and immediately unblocked 3f/3g live
  testing. 4b remains as the full security-baseline step.

**What to do differently:**

- Design steps as the **smallest slice that unblocks the next
  step's test**. "Right security posture from day one" is a
  plan-document ideal; reality is iterative.
- Document the interim security relaxations explicitly (as we
  did in PLAN.md's "Interim security posture" for 4a) so the
  debt is visible, not hidden.

### 2.3 Over-decomposing Step 3 was right

Step 3 (group creation) was explicitly split into 3a–3g during
planning: credential setup, KeyPackages, external senders,
zero-member create, with-members create, add_members,
remove_members + members. Each sub-step was one commit.

**What worked:**

- Each commit validated one live-against-backend primitive. When
  something broke (ciphersuite mismatch, X509 capability, …),
  we knew exactly which sub-step surfaced it.
- No sub-step took more than 1–2 hours; iteration was fast.

**What to do differently:**

- **Keep the sub-step granularity.** Even when a larger Step
  decomposes into 5+ sub-steps, one commit per sub-step is the
  right unit. The overhead is low (short commit messages) and
  the bisect/rollback value is high.

---

## 3. Rust-specific technical issues

### 3.1 `rusqlite::Connection` is `Send` but not `Sync`

When we swapped `OpenMlsRustCrypto` (whose storage is just a
Mutex-wrapped HashMap, both `Send + Sync`) for
`SqliteStorageProvider<_, rusqlite::Connection>`, the whole
`MlsClient` became `Send + !Sync`.

**What broke:**

- Every async method on `&self` now produces a `!Send` future,
  because `&MlsClient` is `!Send` (borrows of `!Sync` types are
  `!Send`). UniFFI requires `Send` futures.
- `persist_signature(&self).await` inside `MlsClient::new_fresh`
  broke the outer function's future.

**Fix:**

- Moved `persist_signature` from a method to a **free function**
  taking `&Path` and `&SignatureKeyPair` directly. The future
  then holds only `Send + Sync` references.
- Call-sites in `conversations.rs` pattern: load MlsClient after
  the last async boundary, use it synchronously, drop before
  the next await. Owned `MlsClient` crossing an await is fine
  (it's `Send`).

**What to do differently:**

- For types that are `Send + !Sync`, prefer **owned** lifetimes
  across await boundaries, not shared references.
- When touching async trait methods, check `Send` requirements
  of downstream callers first — adding an async method on
  `!Sync` state is a refactor, not a drop-in.

### 3.2 UniFFI `Trait` interfaces need specific Rust shape

`MessageObserver` is a UDL `[Trait]` interface. Rust side must be
`pub trait MessageObserver: Send + Sync` with methods on `&self`
taking owned arguments.

**What worked:**

- Keeping trait methods **synchronous** at the UDL boundary.
  Observers can forward to async work internally but the trait
  surface is sync.
- Argument types as dictionaries (not references) so UniFFI can
  lift into Kotlin/Swift.

### 3.3 `tokio::signal` requires an explicit feature

Our `kupferdraht-cli` `Cargo.toml` had `features = ["macros",
"rt-multi-thread"]`. Adding `tokio::signal::ctrl_c()` for
graceful shutdown of `listen` compiled-error'd with
"could not find `signal` in `tokio`".

**Fix:** add `"signal"` to the feature list.

**What to do differently:**

- Keep an eye on tokio's feature gating. `cargo add tokio
  --features signal` or reading tokio's module docs for the
  gate is a pre-check, not a post-error fix.

### 3.4 `prost-build` needs `protoc`; vendoring solved it

Adding `prost-build` to the `build.rs` failed on a machine
without `protoc`. Solution: `protoc-bin-vendored` as a build-
dep, with `PROTOC` env var set in `build.rs`.

**What to do differently:**

- Any `prost-build` introduction should come with
  `protoc-bin-vendored` from the start. CI and new-contributor
  machines won't have `protoc`.

### 3.5 serde-JSON-error-body captures require read-first

Early HTTP error handlers did `response.json::<ErrorResponse>().await.ok()`
which consumes the body once. If JSON parsing failed, the error
string was empty — we had to debug blind.

**Fix:** read `response.text().await` first into a string, then
attempt JSON parse on that string. Log the raw text in DEBUG.

**What to do differently:**

- Default HTTP-error path: capture raw text first, attempt
  structured parse second, log both.

### 3.6 rust-analyzer lags behind cargo check

During the session, rust-analyzer's diagnostics frequently
contradicted what `cargo check` reported. In every case, cargo
was authoritative — rust-analyzer hadn't re-indexed after the
latest edit.

**What to do differently:**

- Trust `cargo check` / `cargo clippy` over rust-analyzer
  diagnostics when they disagree. Don't chase the
  rust-analyzer warning.

---

## 4. Strategic / architectural learnings

### 4.1 Kalium is a reference trap

PLAN.md v1 had "Kalium prior art" tables on every Step linking
to specific Kalium files and line numbers. The intent: a cheat
sheet for "here's where they solved this, we mirror it."

**Why this was problematic:**

- **Licensing.** Kalium is GPL. Kupferdraht at the time targeted
  Apache-2.0-compatible delivery (ADR-0016 later chose GPL-3.0-only;
  the independence argument stands either way). Deriving code,
  structure, or even naming from Kalium may carry legal risk.
- **Wrong abstractions.** Kalium's architecture is constrained
  by its JVM + CoreCrypto + Ktor + KMP stack. Rust + openmls +
  reqwest + tokio have different idiomatic patterns. Blindly
  mirroring Kalium led us toward JVM-shaped sync code in places.
- **Overly narrow source of truth.** For the Wire *API* (what
  endpoints exist, what JSON shapes), the authoritative source
  is Wire's Swagger (`reference/wire.swagger.json`). Kalium is a
  *consumer* of that API, one step removed from ground truth.

**Decision (this session):**

- **Kalium for API-protocol observation only** — e.g., "what
  does `POST /access` accept for `client_id`?" — where Swagger
  is incomplete.
- **Never Kalium for implementation, structure, or naming.**
- **matrix-rust-sdk (Apache 2.0) as the conceptual model** for
  Kupferdraht's public API. Same domain (E2EE messaging), compatible
  license, widely used, positions Kupferdraht for a future backend
  swap.

See ADR-0008 (v14 as target) and ADR-0009 (matrix-rust-sdk as
model) for the formal records.

### 4.2 Wire's domain vocabulary is an external constraint

Field names that come from Wire's Swagger (`qualified_conversation`,
`key_package_ref`, `mls_public_keys`, …) are **externally
constrained** — Kupferdraht can't rename them without breaking
interoperability. They happen to match Kalium's names too, but
that's because both tools talk to the same backend.

**What to do differently:**

- Keep a clean separation:
  - **Wire Swagger names** live only inside the HTTP layer. Use
    them verbatim in deserializable structs that talk to Wire.
  - **Public API names** (Kupferdraht's UDL, consumer-facing Rust
    API) follow matrix-rust-sdk conventions.
  - **Internal Kupferdraht names** (module structure, private types)
    are our own, matrix-rust-sdk-inspired.
- The HTTP layer is the **only** place the two naming systems
  touch. Mapping happens there, explicitly.

### 4.3 Live testing finds bugs no plan predicts

Every technical learning in Section 1 above was found by running
the CLI against a live backend, not by reading docs or planning.
Each of:
- CS1 vs CS2 ciphersuite
- X509 capability
- Z-Client via token rebind
- MlsMessage wrapping of GroupInfo
- WebSocket auth via query param
- /await unversioned path
- v5 event-stream dead-end

… would have stayed invisible in a pure-design session. They
surfaced because the CLI was exercised end-to-end against
real Wire servers with real iOS counterparts.

**What to do differently:**

- **Every step includes a live-test commit.** No step is "done"
  until a CLI command has round-tripped through the real Wire
  backend.
- The Rust CLI (ADR-0007) is not just a test harness; it's the
  **primary forcing function** for correctness. Keep it primary.
- Discount time estimates for steps that depend on Wire behavior
  we haven't already validated. "Should work per spec" has been
  wrong every time in this session.

---

## 5. Process learnings

### 5.1 Branch-per-step discipline helps; doc-on-main is fine

We established mid-session: every Step gets its own branch
(`step/6-event-stream`), doc/observations updates go to main
directly.

**What worked:**

- Step 6 landed on its branch, got to the v5 dead-end, and
  didn't contaminate main until we explicitly decided to merge
  with the "v5-blocked" closeout commit.
- Cross-cutting doc updates (PLAN.md restructure, observations.md §14)
  on main without a branch-hop were quick and unambiguous.

**Kept as a rule going forward.**

### 5.2 docs/observations.md is where live-test learnings live

We wrote to `docs/observations.md` for every Wire-API surprise, every
security note, every deferred concern. 15 entries by end of
session, covering security, Wire API quirks, deferred work, and
pivot decisions.

**What worked:**

- One file, numbered entries, append-only. Easy to scan for
  "what's open," cross-referenced from commit messages.
- Marking resolved entries with "Fixed (date)" keeps the
  history while signaling closure.

**What to do differently:**

- When an observations entry becomes load-bearing (like observations.md §14 was for
  §15), reference it from ADRs so the decision chain is traceable.

### 5.3 Wire Swagger is the source of truth for API shape

`reference/wire.swagger.json` landed mid-session (user-added). It
immediately became the primary reference for:
- Endpoint discovery
- Request/response schemas
- Status code semantics
- Version differences

Every subsequent Step should cite the Swagger path entry for
the endpoints it uses. See `docs/wire/api-notes.md` for the
extracted view.

### 5.4 Adding a `GenericMessage` field fans out to every struct literal; red-phase stubs must dodge `deny(warnings)`

Two mechanical lessons from Step 60a (the first schema *extension* of
`GenericMessage`, ADR-0014):

- **A new prost field breaks every existing struct literal.** Adding
  `optional TaskPayload task = 1001` required touching nine
  `GenericMessage { .. }` construction sites (builders + tests) to add
  `task: None`. Expected cost, not a design smell — but budget for it
  when extending the envelope, and let the compiler enumerate the
  sites rather than grepping.
- **Tests-first stubs fight `#![deny(warnings)]`.** A red-phase
  `todo!()` stub that nothing outside `#[cfg(test)]` references trips
  `dead_code` in the non-test build and the build dies before the
  failing tests can run. The working pattern: wire minimal
  *declaration glue* (real call sites that compose the stubs and then
  `todo!()`), and demonstrate red with `cargo test -p kupferdraht-core
  --lib` — the full workspace gate only has to pass at the green
  phase.

### 5.5 Rebuild the CLI binary before every smoke — the gate does not

From Step 60c: a post-gate fix (`move_task` bootstrap) went through
fmt/clippy/`cargo test` — none of which refresh
`target/debug/kupferdraht-cli` — and the live smoke then exercised the
*old* binary for twenty minutes. The tell was an error text that no
longer existed in the sources.

- `cargo build --workspace` is part of smoke *preparation*, not just
  the gate; run it after the last code change, before handing out the
  smoke script.
- When a smoke error looks impossible, grep the binary
  (`strings target/debug/kupferdraht-cli | grep "<message>"`) against the
  sources before debugging the code.

### 5.6 Cut decision logic as pure functions at design time, not after review

Step 60c's `move_task` shipped with an unreachable state: referencing
a neighbor required that neighbor to already carry a `sort_key`, and
no call shape existed to create the *first* key — manual ordering
could never start. Unit tests missed it because the guard lived
inside an async `Client` method; only extracting `resolve_move_bounds`
as a pure function (after external review) made the case enumerable
and testable (`(None, None)` = bootstrap). The general form: when an
API takes "references to existing state", write the resolver as a
pure function first and enumerate its empty-state case in tests
before wiring it into the client.

### 5.7 The swagger is not the endpoint's whole truth — api-notes is part of phase-1 orientation

Step 63 built the key-package count call from the pinned swagger,
which does not mark `?ciphersuite=` as required; the live smoke
promptly got `400 Query parameter ciphersuite is required`. The
kicker: `docs/wire/api-notes.md` had documented the parameter all
along ("Kalium uses it to decide when to refill the pool") — the
endpoint's own section was simply not read during orientation. The
charter already names api-notes the live-notes home; the concrete
habit: **for every Wire endpoint a step touches, read its api-notes
section alongside the swagger in phase 1** — the swagger says what
the API schema claims, api-notes says what the backend actually
enforces.

### 5.8 A git-ignored secrets file is only ignored on branches that carry the ignore rule

The Step-62 branch introduced `scripts/smoke.env` (instance URL +
test-user passwords) together with its `.gitignore` entry — but the
entry lived only in that unmerged branch. On the Step-63 branch
(cut from `main`), the same file sat in the working tree unprotected
and ended up staged; only a pre-commit `git status` review caught it
before the credentials reached the public repo. Rules: (1) a secret
file's ignore entry lands on **every** line that can see the file —
in practice: commit the ignore rule on the first branch to merge, or
directly as a one-line chore on main; (2) `git commit` always with
explicit paths after a `git status` read, never from a blind stage.

### 5.9 Fix the defect class, not the instance you were pointed at

The 2026-08 review flagged `notify_message` firing outside the
`inserted` guard in the *text* dispatch path (S6). We fixed exactly
that path — and the re-check found the identical pattern in
`dispatch_inbound_simple` (knock/location/task), two files away.
The habit: when a finding names a pattern, grep for the pattern's
siblings before declaring the class fixed (`grep -rn notify_message`
would have listed both call sites in seconds). A reviewer verifying
the fix will run that grep; run it first.

### 5.10 Ask "who can trigger this path adversarially?" before widening an automatic recovery

Step 64 first made *every* failing `mls-message-add` trigger
discard+rejoin room recovery — reasoned operationally ("a lost
commit should heal now, not on the next message"). The re-check
reasoned adversarially: any group member can post garbage frames,
and garbage in a *healthy* group would have triggered a full
discard+rejoin once per drain — cheap, repeatable epoch churn for
the whole room. The narrowing (heal only on positive
broken-local-state signals: `Storage` / no-local-group) keeps the
operational win and closes the vector. Automatic recovery paths are
attack surface; scope them by evidence of breakage, not by error
occurrence.

### 5.11 A green mock test can pin a stub's dead end — re-audit the pinned contract after every live falsification

Step 14a's tests pinned `create_dm` = "fetch + mirror locally +
sync" with mocks that *listed the conversation unconditionally* —
so the suite stayed green for months while the real server hid
unestablished 1:1s from `list-ids` and every live `create_dm`
dead-ended (observations §66). The mock encoded a hope about the
server contract, and the test then certified the hope. Two habits
from Step 68: (1) when a server contract is the feature, the mock's
shape must come from a live observation (api-notes), not from the
swagger or from what the code under test needs to pass; (2) when a
live smoke falsifies a contract, immediately grep for the tests
that pin the *old* contract — they are now green lies, and updating
them (14a: epoch-1 fixtures now drive the external-join branch) is
part of the fix, not test churn. Related: the first smoke draft
also encoded two wrong assumptions (Welcome absorption; heal
without inbound traffic) — a smoke stage that asserts a path not
under test is a guess, and live runs falsify guesses fast.

### 5.12 A freshly-linked test binary can hang the gate on a macOS keychain prompt — run the suite with `KUPFERDRAHT_DEV_KEYSTORE`

The Step-71 gate stalled for four runs on
`http_hardening::login_rejects_plain_http_url_without_permit_http`
— a pure client-side scheme check that "cannot" be slow. A stack
sample showed the truth: `ClientBuilder::login` →
`install_cookie_label` → `KeyringStore::get_secret` → macOS
keychain, waiting forever for a user-authorization prompt. Every
`kupferdraht-core` lib change relinks the test binaries; a new binary
signature invalidates the keychain grant, and the re-prompt has no
place to appear in a sandboxed/headless gate run. Only the tests
that omit an explicit `.keystore(InMemoryKeyStore)` hit this —
`http_hardening` is the one file that exercises the *default*
keystore path. Fixes that held: (1) run the gate with
`KUPFERDRAHT_DEV_KEYSTORE=<scratch-dir>` (the builder's designed
file-backed dev escape, NG-15 — same trick the smoke scripts
already use); (2) when a test "cannot" be slow but is, `sample
<pid>` beats speculation — the hang was diagnosed in one stack
trace after an hour of scheduling around it.

### 5.13 httpmock pools its servers — `host:port` is not a per-test key; and "green locally" is not "green"

CI was red for three days (Steps 69–71) on one Step-69 test that
passed locally every time. Root cause: the test captured the
client's key-package upload in a `static` keyed by the request's
Host header and looked it up with `find` (first match). httpmock
does not start a fresh server per `MockServer::start()` — it hands
out servers from a **pool** and recycles a finished test's
`host:port` for the next test in the same process. On a many-core
laptop the three tests ran concurrently on three distinct servers;
on the 2-core CI runner the third test landed on a recycled port,
`find` returned the *previous* test's key packages, its Welcome
was built over a foreign key package, and the group never joined
(`MlsGroupMissing` — a misleadingly deep symptom for a fixture
bug). `cargo test -- --test-threads=1` reproduced it locally in
seconds. Two lessons: (1) any per-test state that outlives the
test (statics for fn-pointer matchers) must key on something the
pool cannot recycle, or take the most recent entry — never "the
first for this host"; (2) run new integration tests once with
`--test-threads=1` before declaring green, and **look at the CI
badge after every merge** — nobody had, and three consecutive
"green gate" merges landed on a red main.

Recurred in Step 79 (2026-09-25, CI red on the merge commit): the new
test file's capture statics were keyed by `host:port` — fine in a
parallel run, where every live server has its own port, but under
`--test-threads=1` (and on the CI runner) a later test gets an earlier
test's pooled server back and inherits its captured ciphertexts (`left:
2, right: 1`, then `UnableToDecrypt(AeadError)` on a foreign message).
The local gate had passed because it ran parallel only. Two rules that
would have caught it: run a new test file once with `--test-threads=1`
before the gate (the standing rule since Step 69 — skipped), and any
per-host static a fixture captures into is purged for that host at
fixture setup (a pooled server serves one test at a time, so the purge
is exact).

### 5.14 Before waiting on an "ops flag", read the upstream chart — the knob may not exist

Step 62's smoke sat "blocked on ops" for five days (2026-08-13 →
18) waiting for `consumableNotifications: true`. The flag does exist
in wire-server — but PR #5116 hard-codes it to `false` in the chart
*templates*, so no `values.yaml` change could ever have flipped it;
only Wire could, and the public record says: hard-coded off, no
timeline. Reading
the upstream diff (`gh api repos/wireapp/wire-server/pulls/5116/
files`) took ten minutes and also revealed the real path forward
(the legacy `/await` route carries every push when the flag is
off). Lesson: when a step blocks on an external configuration
change, verify in the upstream source that the change is *possible*
for the party you are waiting on — before waiting. Corollary for
this codebase: the wire-server repo is one `gh api` away; a
behaviour that surprises us live usually has a changelog line.

### 5.15 Mechanical inserts before a `fn` anchor eat the anchor's doc comment

Three times in the Step-72 series the same accident: a scripted
insert placed a new item "before fn X", landing between X's doc
block and X itself — the stray doc merged into the NEW item's docs
(rustdoc then claimed ADR-0014 fallback modes for the case builder,
the exact opposite of ADR-0018), and X went undocumented. Reviews
caught it each time; the third one shipped to the hard stop.
Rule: anchor mechanical inserts on the END of the preceding item (a
closing brace), never on the start of the following `fn`/doc line
— and after any scripted insert, read the seam. Corollary from the
same series: Wire's per-account device cap (~8) is real — every
fresh-home smoke registers devices, and all three test users hit
the cap in two weeks; `login --delete-device` + `device-delete`
clean up, and smoke authors should budget for it.

### 5.16 Phase-7 freshness must grep for the OLD invariant, not just touch the diff's files

Step 73's review found eleven stale doc spots after a phase-7 pass
that had felt thorough. The pattern behind every miss: the pass
updated the homes the *diff* touched (library.md, cli.md prose, the
new api-notes section) but never looked for prose describing the
*old state* elsewhere — ARCHITECTURE §5.3, README, two api-mapping
rows, an `on_typing` rustdoc that still said "pull-only" (stale
since Step 62!), a contradicting api-notes heading two pages above
the new section, rules/0008. Rule: when a step *changes an
invariant* (here: "push = `/v14/events`"), grep the repo for the
old invariant's keywords (`/v14/events`, "pull-only", "retired")
across docs/, rules/, README, and rustdoc — every hit is either
still true or a defect. The diff's file list finds additions;
only the keyword sweep finds contradictions.

### 5.17 A future polled inside `select!` needs a written cancel-safety contract

Step 73's review flagged the legacy frame read as droppable by the
keepalive arm. The claim's mechanism was wrong (`tokio::select!`
commits to the first Ready branch; it never discards a completed
one), but the audit it forced was right: the only thing standing
between `next_legacy_frame` and silent frame loss is that its
single await is the stream read and everything after the message
is consumed runs synchronously to `return`. That property held by
accident, not by contract — one future "answer pings explicitly"
edit inside the read loop would have broken it invisibly, and on
`/await` there is no redelivery. Rule: any future a `select!`
races against a timer gets a `# Cancel safety` doc section
stating the invariant the body must keep; `biased` + data-arm
first is worthwhile determinism but is NOT the protection — a
non-cancel-safe read future loses data with `biased` too.

### 5.18 Smoke with the binary you just built — and verify claims live before designing around them

Two Step-74 lessons in one. (1) The first live smoke ran the STALE
release binary: the implementation had only been debug-built, and
the ad-hoc smoke commands reused `target/release/kupferdraht-cli` from
Step 73 — a full seeding round demonstrated the old behavior. The
scripted smokes never hit this (`smoke-step73.sh` builds first);
ad-hoc smoke sequences must start with `cargo build --release` too.
The accident paid for itself as a same-load A/B (6 commits + 4
rejections vs 3 + 0), but only by luck. (2) The step's scope
halved because the orientation phase re-probed the live claim
before designing: gap-B.25's "permanently wedged rooms / blocked
joins" did not reproduce (the groups had self-healed), so the
"join story for backlogged groups" half of the planned design was
never built. Re-verify a dramatic live finding before sizing a
step around it — the failure you saw may already have resolved
itself.

### 5.19 Hand-over hooks need a stale-sender stage in the smoke

Integration fixtures cannot catch a whole failure class of
"re-broadcast current local state" features: the fixture client is
always fresh (it just folded everything the mock served). Step 75's
invite hook passed all 10 integration tests and then under-delivered
live — the one-shot CLI invited before draining a pending task, so
the late joiner's board was permanently short (MLS has no history;
the hook can only send what the inviter has folded). Any feature
that hands over the sender's CURRENT fold needs a live-smoke stage
where the sender has undrained state, and the freshness expectation
written on the API as a contract (`invite_members` docs; open.md
§68 tracks core-side enforcement).

### 5.20 Live smokes must reuse device slots — fresh homes leak them

`rm -rf $HOME && login` per smoke run registers a new Wire device
every time; Wire caps at 7 per user. Step 75's first run died on
`device limit reached` for test user 1 — the accumulated corpses of
every prior step's smoke. Recovery is painful (map orphaned device
ids to dead local homes, `device-delete` one by one, without
touching real devices like the TUI profiles). Smoke scripts keep
persistent per-user homes and re-login into them (the Step-7e
device-reuse path); fresh rooms per run preserve the test
semantics. `FRESH=1` stays as a deliberate, slot-costing escape
hatch.

### 5.21 Commit messages with backticks go through `-F <file>`

`git commit -m "… \`task mark\` …"` let the shell execute the
backticked text as command substitution — the landed message
contained `plus ;  shows the` where `` `task mark --id <room>` ``
should have been (caught by re-reading `git log -1 --format=%B`,
fixed by amend). Any commit message containing backticks, `$`, or
quotes is written to a scratch file and committed with
`git commit -F <file>` — never inlined through `-m`.

### 5.22 A dependency's migration warning describes THEIR general case — check which path YOU are on

Two Step-76 instances of the same mistake class (a sharper flavor
of §5.18's "verify claims before designing around them"):
(1) openmls 0.9's storage-format warning ("0.8.1 compat needs a
feature") was adopted into the step commissioning as "without it
every installation loses its groups". A negative probe plus a
source read showed the break lives in the serde representation of
a few enums and only manifests in non-self-describing codecs
(bincode) — Kupferdraht's `JsonCodec` was never affected (observations
§73). The plan doc, a manifest comment, and a test doc all carried
the false dramatic claim and needed correction. (2) The step plan
asserted "hpke-rs 0.7 drops libcrux-secrets entirely" from the
crates.io dependency API — which lists DIRECT dependencies only;
the crate stayed in the tree transitively (on the fixed line) and
a red test had encoded the wrong expectation. Upstream changelogs
and registry APIs answer their question, not yours: before
designing a migration step around them, reproduce the claim
against your own configuration (probe build, lockfile, vendored
source).

### 5.23 Validate the sink, not only the source — a second infallible constructor voids source validation

Step 80 hardened `UserId::parse` against path metacharacters and
looked done — until tracing the actual login flow showed the
account identity is built via the INFALLIBLE `UserId::new` from
server-supplied parts, bypassing `parse` entirely; the
malicious-backend path was never covered. The durable fix guards
the SINKS (the two `create_dir_all(account_dir)` materialization
sites refuse path-unsafe ids outright), which covers every present
and future flow regardless of which constructor built the string.
Corollary on layering: the sink guard uses whole-component
semantics (`"uuid@.."` is one harmless directory name — traversal
needs separators) while `parse` is stricter per part; a test case
written on the wrong layer failed and taught the split. When a
validation closes a hole, grep for every OTHER way the same value
is constructed before calling it closed.

### 5.24 A time-based state transition needs three triggers — a live timer, a cycle hook, and a resume sweep

Step 89's ephemeral expiry looked like "spawn a task that sleeps
until the TTL and redacts". Walking the consumer surfaces showed
that alone is wrong on three of them: the one-shot CLI exits before
the task fires; a push-transport consumer has no periodic drain, so a
sync-cycle hook alone would redact hours late; and a restart drops
every in-flight task, so a row whose timer passed while the process
was down would print its body on the first read. The shipped shape
is the union — a per-row `tokio` timer (prompt, native), a sweep at
the end of every dispatch cycle (REST drain AND both push dialects,
folded into the existing Step-74 end-of-cycle hook), and a sweep +
re-arm on `load_rooms_from_store` — with an idempotent, indexed
sweep so duplicate triggers are harmless. Any future "after time T,
local state changes" feature (reminders, drafts expiry, read-marker
decay) should enumerate the same three paths before the first test
is written; the Step-89 test for the resume path
(`overdue_ephemerals_are_swept_on_resume`) is the template.

### 5.25 A new column on a widely-constructed record is 30 mechanical edits — reach for `..Default::default()` in fixtures first

Adding `expires_at_ms` to `TimelineEventRecord` touched 31 struct
literals across core, storage, dispatch, and tests before a single
line of feature code compiled — every site that spelled out all
twelve fields. The handful of fixtures written with
`..TimelineEventRecord::default()` (Step 65 onward) needed nothing.
The record derives `Default` precisely for this; test fixtures and
one-off builders should use the spread, and production sites that
set every field should go through one constructor per path (Step 89
added `Client::outgoing_record` for the three send paths). The next
record column should be a one-file change plus the constructor.

---

### 5.26 A "stay" built on an unreproduced failure is a decision on a rumour — pin the repro before you pay for the workaround

CHANGELOG §52 recorded a > 60 s `PRAGMA key` hang, never root-caused,
and ADR-0013 then carried a vendored OpenSSL into every native build
partly on its strength. Step 88 could not reproduce the hang on the
current SQLite3MC in any configuration — including the exact §52 build
flags — and the other June finding ("header pragma never engages") was
a documented upstream bug fixed a month earlier. Two habits would have
caught both: (1) before a failure becomes a driver in an ADR, it needs
a minimal harness that reproduces it — the harness is then also what
tells you when it is gone; (2) before declaring a vendor feature
"provably broken", search the vendor's issue tracker for the exact
symptom (issue #233 had the diagnosis and the fix). Corollary from the
same step: read the current amalgamation before carrying over build
flags — the `SQLITE_EXTRA_INIT` hook §51 had to add by hand is now
built in, and passing it twice would break initialisation.

### 5.27 Predict each test's colour before the red run — a "red phase" with green tests in it is a labelling defect, not proof

Step 87 wrote three tests for the atomic-migration fix. Only one was
red: the second ("a failed run can be retried once the fault is gone")
was green before the fix too, because the fault model — a migration
that FAILS after an earlier one succeeded — leaves the earlier one
fully committed AND recorded in non-grouped mode, which is retry-safe.
The brick needs the crash BETWEEN a migration's two commits, which no
test can produce without hooking the driver. Habit: before running the
red suite, write next to each test whether it is expected red (pins the
fix), green (pins a preserved property) or green (pins a dependency's
semantics) — then the run confirms the prediction instead of surprising
you, and the module says which test is the guard. Corollary for
storage work: pin a storage invariant at the seam where the fix lives
(`run_migrations` on an in-memory connection, no cipher pragmas) rather
than through the public open path — the test is then engine-agnostic
and a parallel engine-swap step never has to touch it.

### 5.28 A "read it back off the live engine" API costs one round of type surprises — write the read-back test before trusting the pragma's shape

Step 90's swap itself was uneventful: the Step-88 harness had pinned
every mechanic (patch stand-in, pragma order, first-read verification,
in-place fixture rekey), so 770 of 772 tests went green on the first
run after the engine change. The two that stayed red were the ONE new
surface the harness had never exercised: `StorageEngineInfo`, read off
the live connection. SQLite3MC answers `PRAGMA plaintext_header_size`
as TEXT (`"32"`), so `row.get::<_, u32>` failed with `Invalid column
type` — a shape question no amount of reading the engine docs settles
as fast as one failing test does. Two habits follow. (1) When a step
adds a "report what is actually in effect" accessor, its red test is
the cheapest place to learn the engine's answer types — write it first,
read the values as strings, parse deliberately, and treat a parse
failure as runtime data (`KupferdrahtError::Storage`), never a panic or an
assert. (2) A verification harness that goes green on a spike branch
does not cover the production glue you add around it; list the
surfaces the swap adds beyond the harness (here: the engine accessor,
the CLI line, the FFI mirror) and expect exactly those to be where the
first green run stumbles. Bonus, for re-vendoring: the SQLite3MC
release signature is Sigstore keyless (base64-wrapped `.sig` + `.pem`),
verifiable with plain OpenSSL against the embedded certificate —
`PROVENANCE.txt` records which half of the chain was checked, so the
next bump does not have to rediscover the format.

---

### 5.29 "Same engine on every target" is a configuration you pin, not a version you notice — and a browser harness proves persistence across connections, never across sessions

Step 91 put the native SQLite3MC store into the browser. Three
things were cheaper than expected and one was not provable. Cheap:
`sqlite-wasm-rs` 0.6.1 turned out to bundle the byte-identical 2.5.1
amalgamation Kupferdraht vendors — a coincidence of release timing that
would silently drift on the next bump, so the pin is the crate's
`SQLITE_WASM_RS_SOURCE_DIR` pointing at `vendor/sqlite3mc/` in the
root cargo config, plus the engine-identity test on wasm; never "the
versions happen to match". Cheap too: rusqlite 0.37 has no browser
path, but a target arm in the stand-in we already own (a re-export
and two stubs for entry points the wasm engine compiles out) made
rusqlite, refinery and openmls_sqlite_storage run unchanged — read
the sys crate's blocklist against the consumer's `ffi::` symbol set
mechanically before assuming a bump is needed. And cheap: the spike's
first real finding (`PRAGMA journal_mode = WAL` is silently `delete`
on the OPFS VFS, and WAL under exclusive locking traps every later
open) came from one probe test that recorded what the engine
*answered* instead of asserting what the docs promised — the 5.28
habit again. Not provable: reload survival. Every headless run is a
fresh browser profile AND a fresh origin (the test server picks a
random port), so OPFS state cannot outlive a run; the harness pins
persistence across connections and the at-rest bytes, and a
session-level smoke needs a real browser on a fixed origin. Write
that limitation into the test's doc comment the moment you hit it,
or the next reader will spend an hour "fixing" a counter that
correctly reads 1.

---

### 5.30 A browser-level invariant needs a browser-level primitive — and its test can play the other party from inside

Step 92 turned "one tab per account, documented" into an enforced
lease in a day, because the primitive already existed in the platform:
Web Locks are origin-scoped, released by the browser when the holder
dies, and stealable with an observable rejection on the loser's side.
The alternatives on the table — a device per tab, a SharedWorker host,
a lock file — each failed on a browser fact (one cookie jar per origin,
no `SyncAccessHandle` outside dedicated workers, a file that outlives
its owner). Two habits. (1) Before designing coordination, list the
platform's own primitives for exactly that invariant and their failure
behaviour on crash; the one the browser cleans up wins. (2) A lease's
contract has two parties, and the harness runs one worker — so let the
test play the other party with the raw primitive (a second
non-reentrant request in the same agent behaves like another tab), and
let the smoke page play both tabs from one page. The one thing neither
can prove is that a real embedder terminates the evicted worker; that
is a documented contract, and the takeover's bounded wait is what makes
ignoring it fail loudly instead of hanging.

---
### 5.31 An env-var switch has as many activation sites as crates that read it — grep the variable, not the function, before placing a guard

Step 77 was commissioned as "warn once, at activation in
`default_keystore`". The variable it guards, `KUPFERDRAHT_DEV_KEYSTORE`,
is also read by `kupferdraht-cli`'s own `cli_keystore`, which constructs
the `FileKeyStore` directly and never passes through the builder —
the CLI is the main consumer of the escape hatch, so a warn in the
builder alone would have been invisible exactly where it matters.
The fix was to place the warn in the constructor every site shares,
not to add a second warn. Two habits that fall out: (1) when a plan
names the activation point of an env-driven switch, `grep -rn` the
variable across every crate before trusting that point; (2) under the
no-`unsafe` rule a test cannot call `std::env::set_var` (unsafe in
Rust 2024), so keep the env read a one-line wrapper and put the
behaviour to pin — here the warn — in a function the test can reach
without the environment.

---
### 5.32 A queued lock grant cannot be re-taken by the code that needs it — hand it over by stealing, and let the platform's own crash rule be the election

Step 94 built "many tabs, one instance" on the ADR-0023 lease in a
day, but not the way the plan sketched it. The sketch — every tab
queues a `navigator.locks.request`, the grant runs `Kupferdraht.open` —
breaks on a fact §5.30 already recorded for another purpose: a lock is
not reentrant within one agent. The JavaScript that holds the grant
cannot let the Rust open pass its own `ifAvailable` request, and
releasing first hands the lock to the next queued tab before the Rust
request exists (FIFO grant, no gap to re-take). The race-free hand-off
was hiding in the existing takeover: `Kupferdraht.open({ takeOver: true })`
*inside* the grant callback steals the lease from the candidate's own
callback, and because a steal preempts the queue nothing can slip in.
Zero change to the lease code. Three habits. (1) When a plan says
"then X runs inside the grant", check reentrancy and release ordering
of the primitive before designing around it — the hand-off has to be
an operation the primitive defines (here: steal), not a sequence of
two. (2) Read the platform's termination rule before adding liveness
machinery: Web Locks release a dead agent's locks and drop its queued
requests by themselves, so the browser *is* the election and a
heartbeat is a hint at most — the browser test pins promotion on
`worker.terminate()` with no heartbeat involved. (3) A JavaScript
module under test can be loaded by the wasm-bindgen harness as local
snippets even from outside the crate (`module = "/../bindings/…"` is
copied beside the glue, relative imports intact); spike that loading
path first — it decided the whole test design (a JS driver returning
plain outcome objects, Rust asserting) and cost ten minutes to prove.

---

### 5.37 A durable cursor may only move through a source that redelivers — and three Step-97b traps (room-wide typing set, large futures in a long loop, state-keyed timing tests)

B6 was not a coding slip but a design rule: ADR-0019 let the legacy
`/await` socket — best effort, no ack, no redelivery — advance the
same cursor the REST queue pages by. Any frame the socket skipped, and
anything stored between the pre-connect drain and the registration,
fell behind a cursor that had already moved past it. Rule: a
persisted cursor advances only from a source that can hand back
everything before it (the REST queue, an acked `/v14/events` queue); a
best-effort channel may only *trigger* a read from that source
(ADR-0030).

Three traps from the same step:

1. **`TypingEvent.typing_users` is the room's current typing set,
   not the sender.** A test that flattened all events saw `bob` twice
   and looked like a double dispatch; assert per event instead.
2. **Holding a large future across a long-lived `select!` loop trips
   `clippy::large_futures`** (the drain future is ~20 KB). Box the
   `Fuse` that holds it, not the whole loop.
3. **Key mock answers to observable state, not to sleeps.** The
   connect-window test answers `/notifications` by a flag the WS
   handshake callback sets and by the `since` cursor; the coalescing
   test counts drains within a range (2..=3). Eight local runs were
   stable.

Left as is: the held-transient cap (64) is a judgement call; the
"socket ended mid-drain → finish the drain" path has no own test
(cancelling it would lose nothing — the cursor persists per
notification and the reconnect drains again); the live smoke cannot
hit the tens-of-milliseconds connect window on purpose, only the
mock test proves it.

### 5.38 A per-record storage trait leaves atomicity to the caller — and fault-inject with SQLite itself (Step 97c)

`openmls_sqlite_storage` implements openmls's `StorageProvider` one
record per method, each an autocommit statement. Nothing in the API
says "wrap me in a transaction", yet openmls writes a dozen records per
merge and drops the pending commit first — atomicity was always the
application's job. Rule: when a library persists through a trait with
per-record methods, find out where its operations begin and end and
put the transaction boundary there; the trait's generic connection
parameter (`ConnectionRef: Borrow<Connection>`) was the intended hook.

Two cheap, deterministic test tools, no mocking of openmls:

1. **A SQLite trigger is a fault injector.** `CREATE TRIGGER … BEFORE
   INSERT ON openmls_group_data WHEN NEW.data_type = '…' BEGIN SELECT
   RAISE(ABORT, …); END` — created through a second connection to the
   same file — fails exactly one chosen write in the middle of a library
   operation.
2. **`commit_hook` counts transactions.** "Every operation commits once"
   pins the boundary for all operations at once and showed the
   before-state plainly (merge 13, Welcome 12, create 11).

Found on the way: atomicity inside one database does not cover the
step *between* databases — decrypt commits to `mls.db`, the plaintext
reaches `kupferdraht.db` later (open.md §71 B9). And a plan's test sketch
may name a property that is not observable deterministically ("waits,
does not interleave"); replace it with a test of the mechanism that
guarantees it and say so at the approval stop.

### 5.39 `busy_timeout` does not cover a `DEFERRED` read-then-write — and three Step-97d lessons (scope the ADR to today's gap, carry the validation along, observe healing by its first request)

ADR-0024 promised that a second process's write waits out a writer.
Step 85's test proved it for a single-statement write only. The Step-97d
smoke — two `sync` processes on one home — failed one of them with
`database is locked`: the ephemeral sweep opened a `DEFERRED`
transaction, read, then wrote; the other process committed while it
waited, the read snapshot went stale, and SQLite (WAL) failed the
upgrade at once instead of calling the busy handler. Rule: every
transaction that may write starts `IMMEDIATE`; a "the second process
waits" test must include a transaction that reads before it writes.

Three more from the same step:

1. **Scope an ADR to the gap that exists today.** The first ADR-0031
   draft designed for an iOS notification extension (receive-only mode,
   time budget, keychain classes). The reviewer pulled it back: the
   drain and own-commit gaps exist without it. Future platform needs go
   to `open.md`, not into a decision nobody asked for yet.
2. **Moving code moves its input contract.** The config re-fetch moved
   into a follow-up and gained a `debug_assert!` on the property key —
   server data. The Step-95c hostile-input test caught it (§5.36's rule
   again): name the entry check that makes an assertion an invariant,
   or don't assert.
3. **Observe a heal by its first request.** A rejoin starts with
   `GET …/groupinfo`; mocking it with 404 and counting calls made every
   "no rejoin" assertion deterministic, and a failed heal visible.

Left as is: the 60 s abandonment bound is a heuristic; the deferred
`/v14/events` path has no integration test (the feature is disabled on
current wire-servers); a notification with several events that defers
on a later one re-dispatches the earlier ones on retry (MLS ones are
then skipped as stale; Wire notifications normally carry one event);
two processes resuming at the same moment with an aged token still see
Step 85's fail-fast `AccountLocked` from the token refresh.

### 5.40 Commit the irreversible step last — and three Step-97e lessons (a gate needs a fail-closed guard, one event can be two writes, measure without side effects)

Decrypting consumes a key; that is the irreversible step, so it must be
the last to become durable: persist the content, then commit the MLS
state, then the cursor. Every crash point then replays into a correct
state as long as the handlers are idempotent — at-least-once plus
idempotence instead of an outbox. Rule: in a pipeline over two stores,
order the commits so the one that destroys information comes last, and
make everything before it safe to repeat.

Three more from the same step:

1. **A lock discipline needs a guard where it is broken, not only where
   it is kept.** The MLS write gate is taken at sixteen call sites; the
   provider makes any other write fail while a window is open, so a
   forgotten site surfaces as an error instead of a silently rolled-back
   ratchet (nonce reuse). An `assert!` would have crashed consumers; a
   deadlock (a reentrant gate) would have hung them.
2. **"Idempotent per message id" is not enough when one event is two
   writes.** Text + mentions and asset + attachment are two `kupferdraht.db`
   writes; a failure between them replays, the replay sees the row and
   skips the rest (open.md residual). Audit the write count per event,
   not only the dedupe key.
3. **Measure without side effects.** Counting received messages with
   `kupferdraht-cli timeline` between SIGKILLs drained the queue itself (the
   command syncs first) and made every kill look late; counting the
   killed process's own output showed the mid-drain kill.

Step-97d addendum: the pooled-server trap (§5.13) struck again — a
helper copied without its comment took the *first* key-package upload
per host; the CI's scheduling reused a server and two tests failed
there only.

### 5.43 A default must be safe for production; "fast for tests" needs an explicit zero — and pace-test on a paused clock (Step 103)

`SyncSettings::poll_interval: None` meant "no pause", documented as
"primarily useful in tests; production callers should set a value". The
derived `Default` handed exactly that to every consumer who did not read
the doc, and the FFI loop, the most common entry point, inherited it.
Rule: the default is the production behaviour; the test shortcut is an
explicit value (`Some(Duration::ZERO)`). Existing tests did not break —
they already set 1 ms, which is what a test needs anyway.

Pacing is testable without waiting: the FFI loop is generic over its
step, so `#[tokio::test(start_paused = true)]` with a scripted step
measures the pause exactly (`Instant::elapsed()` == 5 s / 7 s / 60 s)
in no wall time. The loops that do real HTTP could only be pinned with
a wall-clock window and a request count (1.5–2.5 s); keeping loop logic
generic over its step is what makes the cheap test possible.

### 5.46 Before a destructive action, ask what the triggering input can prove (Step 106)

Three heal / leave triggers each took a signal at face value: the epoch
number of a message nobody could decrypt, a storage error whose old
meaning ("torn merge") a later step had made impossible, and a Remove
proposal from anyone. None of them could prove what the action assumed
— a missed commit, broken local state, an actual removal. Rule: for
every destructive or group-wide action, name what must be true, then
check whether the trigger is authenticated evidence of it; when it is
not, get the evidence from the party that has it (here the delivery
service's epoch) or wait for the authenticated form (the commit). And
when a step removes a failure mode, re-read the triggers that were
keyed to it.
### 5.45 A "fresh row" flag must come from the same write it describes — and count only the effect under test (Step 105)

Every inbound event decided "fresh or replay" from its first write and
did the second one afterwards. Under at-least-once processing (Step 97e)
that split is a trap: a failure between the two writes leaves the first,
and the replay's duplicate check — correct in itself — then skips the
second forever. Rule: when a duplicate check guards more than one write,
the check and every write it guards are one transaction; the store call
that answers "was it fresh" is the call that writes everything.

Two traps on the way:

1. **A counting test counts everything.** The edit-of-an-edit test
   first expected two `UpdateAt` diffs and passed on the unfixed code —
   the send's own status update was the second one. Measure the delta
   of the step under test (count before, count after), not a total.
2. **Don't truncate the evidence.** The smoke's first read-out cut
   timeline lines at 200 characters and hid the mention suffix, which
   looked exactly like the bug being fixed. Filter lines, not columns,
   when the claim is about a line's tail.
### 5.41 A client-wide timeout is a deadline, not a stall detector — prove it before arguing (Step 98)

`reqwest`'s `ClientBuilder::timeout` runs "from when the request starts
connecting until the response body has finished": it cut off every asset
transfer longer than 30 s, however steadily the bytes flowed. The
reviewer asked whether it was really total or only while waiting — the
answer came from the library's own docs and a red test that streamed a
download past the deadline and saw it cut mid-body. Rule: for streaming
transfers, bound silence (per chunk, per response), not duration; and
for an upload, silence at the sender does not mean silence at the
receiver (kernel send buffers), so there the honest bound is none —
the connection's failure and the caller's cancel.
### 5.42 A derived `Debug` on a secret-carrying type is a leak waiting for one `?value` — and a "nothing leaked" check needs a positive control (Step 101)

No code logged a token field by name, yet every type holding one derived
`Debug`, so any future `debug!(?session)` or an `{:?}` in an error would
have printed it. The login went further and logged the raw `Set-Cookie`
headers "for diagnosis". Rule: a type that carries a secret writes its
own `Debug` (a shared redaction helper keeps it one line per field), and
the test is a sentinel value that must not appear in the output — for
key bytes in their numeric form too.

Two traps:

1. **A log-capture test catches the fixture too.** httpmock logs every
   request it receives, cookies included; the first capture failed on
   the mock server's own lines. Capture Kupferdraht's targets only.
2. **An empty result proves nothing until the check is shown to see.**
   The first smoke ran with `RUST_LOG=kupferdraht_core=debug`, logged no
   debug line at all (the library's tracing target is `kupferdraht`) and
   looked clean. Grep for the line you expect (here "login Set-Cookie
   names") before counting what must be absent.
### 5.44 A synchronous trait over an asynchronous store needs an explicit durability point (Step 104)

`SecureKeyStore` is synchronous because the native keystores are; the
browser keystore can only honour it by answering from memory and writing
to IndexedDB in the background. That is fine for reads and fatal for the
one write that matters: a fresh database key, used to create a database
in the same synchronous call. The trait's shape hid that its contract
("stored") was weaker in the browser than everywhere else. Rule: when an
implementation must weaken a synchronous contract, give the callers an
explicit, awaitable durability point and call it before anything
irreversible depends on the write — here, before the database exists.
The trait could stay unchanged (foreign implementations) because the
durability point lives beside it, not in it.

### 5.54 Take the other side's test values, not your own (Step 112a)

- **Interop vectors beat a round trip.** A seal-then-open round trip
  proves only that Kupferdraht agrees with itself. The PIN service ships the
  values of whole exchanges it computes with its own library; reproducing
  them bit for bit proves Kupferdraht's OPRF client talks to that service.
- **Read the vectors closely.** The service's Unicode vector gives the PIN
  decomposed and the OPRF input composed — the NFC step is not a guess but
  pinned by the other side's data.
- **Slow cryptography in tests:** Argon2id with the real 64 MiB takes many
  seconds unoptimised. A `[profile.dev.package]` override keeps the tests
  on the production parameters instead of a weaker test setting.
- **Inject the randomness a mock must answer to.** The mock PIN service
  cannot compute an answer per request; with the flow's random source fixed
  in the test, the answers are computed ahead of time.

### 5.55 A second way to obtain the same thing inherits the first way's clean-up — check whether it still fits (Step 112b)

- **`cancel` would have deleted the account.** A first setup's `cancel`
  removes the seed *and* the databases — right for a created seed, whose
  databases are new. A recovered seed opens the account's existing
  databases, on the storage server those of every browser of the account;
  reusing the same flag for it would have let "back" on a failed
  registration wipe them. The test that pins it was written only when the
  implementation made the question visible — list the clean-up paths of
  what a new entry point creates while writing the red tests.
- **A detail that crosses a boundary must be carried at every hop.** The
  recovery errors carry `reason` / `attemptsRemaining` / `retryAfter`; the
  binding set them, but the tabs layer rebuilt errors from `name` and
  `message` only. A browser test through a thin tab found nothing because
  none existed — the stub now throws an error with a detail.
- **Generalise the special case you are about to copy.** The tabs failover
  re-resolved only `Client` handles; a second handle kind (`Recovery`)
  became a `reopen()` each proxy provides, not a second `if`.

### 5.56 Model who shares what before predicting an error (Step 114)

- **One seed, one device.** Browsers that hold an account's seed share its
  databases *and* — because a restore brings the recorded device back —
  its Wire device. The plan predicted `NothingStored` for a second
  browser after `purgeDevice`; the smoke showed `SessionExpired`, since
  deleting the shared device ended every browser's session. Drawing the
  ownership (seed → storage subject → databases → recorded device →
  cookies) would have predicted it.
- **Closing without owning.** A live client's database handles are shared
  by the sync loop and the tabs layer's handle table, so "drop it" cannot
  close a database on demand. Swapping the connection for an empty
  in-memory one inside the owner's mutex closes it without an `Option` in
  every accessor — one flag where later calls must be refused.

### 5.47 "In flight" is a claim about one owner — name the owner, and settle every reader (Step 97a, after review)

Step 97a made "a `Sending` row not in flight reads `Failed`" the rule
and kept the in-flight set on the `Client`; its decision text said "in
this process". The review found the gap between the two: two `Client`s
on one store read each other's live sends as failed. Rule: a liveness
claim names its owner precisely (this `Client`, this process, this
device) and states what everyone else sees. Two smaller traps from the
same review: one reader (`find_message_by_id`) bypassed the settling
every other reader applied — a derived status needs one choke point, or
a list of every reader in the review; and a resend path that predated
the in-flight set never joined it — a new invariant must be applied to
the old paths that touch the same rows. A first fix that also mapped
`Failed` to `Sending` while in flight broke Step 79's pin: the failed
first send's own settling `UpdateAt` fires while its guard is still
held.

### 5.57 A keepalive that was never measured may be unnecessary — and an echoed keepalive is a self-inflicted drain (Step 115)

`legacy.rs` has pinged cannon every 25 s since Step 73, because "cannon's idle
timeout closes a silent connection otherwise". Our own `observations.md` §68
recorded the premise as untested: *"not probed: server ping/idle-timeout
behaviour on the legacy route"*. Step 115 needed to know, because a browser
**cannot** send an RFC-6455 Ping — the WebSocket API has no `ping()`, by design,
the user agent owns the connection — so the obvious move was an application text
frame instead.

Both assumptions were wrong. Two browser sockets on `/await`, 392 s:

- The socket that sent **nothing at all** stayed open the whole time — nearly 4x
  the 100 s idle window the Step-73 smoke used. Whether cannon pings us (the
  browser answers Pong invisibly; JS cannot observe control frames) or has no
  idle timeout on this route, the client needs to send nothing.
- The socket sending `"ping"` got **every frame echoed back, 1:1** — 15 sent, 15
  received. In a doorbell design that is a drain per keepalive: the consumer that
  had copied our ping as a text frame was triggering a REST drain every 25 s per
  tab, silently, because a doorbell rings before it parses.

Two things generalise. A comment that says *why* a mechanism exists is not
evidence that it is needed; ours even carried the word "proven", and what was
proven was that pinging works, never that not pinging fails. And a
protocol-level mechanism has no automatic application-level substitute: the
echo made the substitute worse than nothing. When a platform withholds a
primitive, measure whether the thing it guards against actually happens before
building around it.

### 5.58 Rehearse the end state of a merge series before the first merge — textual conflicts are the small part (merging PRs #78–#99, 2026-09-30)

Seventeen open PRs, two stacked chains and six independent ones, merged
in one go. Merged first on a local integration branch (main plus every
PR, conflicts resolved, full gate plus a live smoke), then merged on
GitHub in the same order; main ended bit for bit on the rehearsed tree.

- **The semantic conflicts hid behind clean or doc-only merges.** Step
  109's page gate made every `kupferdraht.db` write take a permit; Step 112b's
  new write (the recovery state) merged without a conflict and without the
  permit. The Step 108 spike's test no longer compiled against the VFS the
  chain pinned, and neither it nor Step 115's browser test was in any CI
  list — both would have merged as dead code. Only building and running the
  combined tree found them.
- **A new test can break an old one by sorting before it.** The wasm test
  runner goes in reverse name order; Step 113's new scenario ran right
  before the hand-off scenario and left the lease held for a moment, which
  CI (slower than a laptop) caught and every local run missed. A scenario
  that asserts a clean start waits for the previous one's release.
- **`git rerere` replays conflict hunks, not the edits beside them.** The
  permit line and a dropped dev-dependency had to be redone by hand on the
  real branches; a tree comparison against the rehearsal proved nothing
  was missed.
- **`git config` in a worktree writes the repository's config.** A
  placeholder identity set for a throwaway worktree authored eight pushed
  commits. Use `git -c user.name=… …` for one command, or set nothing.
- **Know the merge path's permissions before starting:** the `gh` token
  needed the `workflow` scope for PRs that touch `.github/workflows/`.

### 5.59 A flake is a bug until a deterministic test says otherwise (Step 116)

The takeover scenario failed twice on CI and passed on every rerun and
every local run — easy to file as flaky. Reading the assertion instead
("the new leader is `thin` right after it announced itself") pointed at
a message that overtook another, and the deterministic version is cheap:
post the late message yourself. Two traps on the way: a check of the end
state after a pause passed without the fix, because the system recovered
by then — a transient wrong state needs every transition recorded; and
`BroadcastChannel` orders messages per sender only, so any protocol that
learns "who leads" from several senders needs a monotonic stamp and must
use it.

### 5.60 A smoke parameter must reach the code it configures (Step 117)

The first `log=debug` smoke showed only warnings, and the obvious suspect
was the product (release builds stripping debug events, the callsite
cache). A two-minute browser probe test — `init_logging(Debug)`, three
events — proved the product right; the smoke page simply never passed
`&log=` on to its worker's URL, so the worker used the default. Rule: when
a smoke contradicts a unit test, check that the knob reached the code
before suspecting the code. The same run paid for the step at once: the
first warning it forwarded named a real fault (`open.md` §73) that had
been silent in every browser run before.

### 5.61 Check that a smoke exercised its premise before reading its numbers — and a cheap per-pass check may be a safety net (Step 118)

The first idle smoke counted a drain every five seconds and showed a
rename two minutes late; it looked like a failing step. The harness had
logged the browser in with an empty websocket base (`login(api, '', …)`),
so the push socket was never attempted: the run smoked the no-socket
fallback, and the Mac sleeping mid-run distorted it further. Rule: before
reading a smoke's numbers, check that its premise held — here a `WS open`
line in the relay's log. With the socket relayed, the second run showed
the design exactly: room created, renamed and a message, each in the
same second; five silent minutes; then one renewal with one room-list
fetch. Two real faults still came out of the distorted run: the first
drain compared against a cursor the client never had and fetched the
room list twice, and a fresh login revoked the profile's previous cookie
before the killed headless browser had written the new one to disk (wait
before killing it after a login).

The gate caught the other one. Moving the device-baseline check from
"every pass" to "with the room-list refresh" looked like pure savings —
baselines only change when rooms do. But the per-pass check was also the
safety net for a room without a baseline, and a Step-95d test said so.
When a step removes repeated work, ask what else the repetition was
quietly guaranteeing; a local read per pass was never the cost.

### 5.62 Periodic work can carry a guarantee nobody wrote down (Step 119)

Step 118 removed the browser's 2.5 s full pass and with it a write every
pass. Nobody had listed "notice a takeover within seconds" among that
pass's duties, but it was one: the VFS reports a takeover only when a
write meets it, so the eviction showed after ~5 s by accident — and after
Step 118 only at the 5-minute room-list refresh (364 s, found by the
natrium-web SDK, not by our tests or smoke). The fix is an explicit
signal (the VFS's takeover event), not a timer. Rule, extending §5.61:
before removing repeated work, list what each side effect of it guaranteed
— a write, a reconnect, a refresh — and give each guarantee its own
mechanism or an explicit "no longer".

### 5.63 A test harness has its own limits — a pool, a cache (Step 120)

Two failures in Step 120 were the harness's, not the product's. Adding a
third httpmock server per recovery test made the parallel manager suite
hang for good: httpmock serves from a bounded pool, and tests that hold
several servers while waiting for one more wait for each other. Sharing
the exchange's server for the slot query fixed it. And a
warning-capture test, unchanged, failed about once in thirty runs:
`tracing` caches a callsite's interest for every thread, so a parallel
test that hit the callsite with no subscriber can hide the event from the
capture; moving it into its own binary made it deterministic. Rule: when a
suite hangs or a capture comes back empty, check the harness's shared
state (pools, global caches) before the code under test — and give a test
that depends on process-global state a process of its own.

### 5.64 A path no smoke walked keeps its first guess — and so does a comment about data nobody measured (Step 122)

`join_via_link` picked the first cached room whose id ended in the given
domain. Step 8 shipped it with the redeem unsmoked ("needs a second
account"), and Steps 20 and 98b wrapped it for Kotlin, Swift and the
browser without anyone redeeming a link as a user with other rooms —
whose first room of the domain is almost never the link's. Beside it, a
browser doc comment said the domain "comes from the link URL's query" and
the CLI help printed a `https://wire.com/join/<key>/<code>` shape; one
look at an issued link (`https://account.<operator>/conversation-join/?key=…&code=…`)
showed neither was true. The fix needed the Swagger's answer to "which
conversation does this link name" (`GET /conversations/join`), which had
been there all along. Two smaller drifts of the same kind: Step 120's new
`reason` value never reached kupferdraht-tabs' hand-written type union (the
parity test compares names, not values), and the bug report's "the
message is not in `messages()`" did not hold when measured — what was
missing was the signal to read again. Rule: a path exposed without a smoke
says so where it is exposed (plan header, `open.md`), and a statement
about external data (a URL shape, a field's origin) is measured once
before it is written down — a guess repeated in three bindings reads like
a fact.

### 5.65 A smoke that kills the browser tests the browser's disk writes too (Step 124)

Two smoke runs (Steps 123 and 124) met `SessionExpired` on the first
resume after a login; a third passed. The cause was the harness: in the
browser the refresh cookie lives in the browser's own cookie store, Wire
rotates it on every `/access`, and Chrome writes the store to disk late —
the scripts stopped Chrome three seconds after the login, so the restarted
profile held the rotated-away cookie. Kept 40 s, the same flow passed every
time. Before blaming the new dependency (VFS 0.5.0 was the change under
test, and the storage side ruled it out in an hour), ask what else the
harness cut short. Rule: a scripted browser smoke lets the browser live
long enough to persist what the step wrote — or stops it the way a user
would — and a failure that appears only right after a hard stop is first
checked against that.

## 6. What would we do differently from scratch

If we started Kupferdraht over tomorrow with what we know now, the
order would be:

1. **Read the Wire Swagger v14 first.** Map endpoints to our
   planned API surface before writing any code.
2. **Target v14 from day one.** `CLIENT_SUPPORTED = &[14]`.
   Accept ConsumableNotifications as the event model.
3. **Pick P-256 ciphersuite from day one.** Don't start on the
   RFC default.
4. **Declare X509 support in leaf capabilities from day one**
   even when using BasicCredential.
5. **Persistent MLS storage before any test against existing
   conversations.** openmls_sqlite_storage from day one, not
   mid-project.
6. **Access-token rebind in the login flow.** Never ship
   `POST /clients` without the subsequent `/access?client_id=`.
7. **Public API shaped after matrix-rust-sdk.** `Client`,
   `Room`, `Timeline`, `SyncService`, `EncryptionSync` (or
   adjacent names). No Kalium-style scope-nested architecture.
8. **Commit-bundle helper that always emits MlsMessage-framed
   segments.** No raw-struct escape hatch.
9. **HTTP error handler captures raw body text first, parses
   second.** From the first HTTP helper.
10. **Live-test harness (the CLI) ready before Step 1 is
    considered done.** Every step lands a CLI command.

That's about the sum of a session's expensive live debugging
compressed into a ten-point day-zero checklist. The next
implementation pass starts from this checklist.

### 5.32 A storage-format swap must list its smoke fixtures as "existing databases" — and a two-home smoke counts device slots before it logs in

Step 90's "existing developer databases: not migrated — fresh home"
clause was read as "your `~/.kupferdraht`", and nobody re-checked the smoke
fixtures. Two sessions later (Step 86) the bill arrived twice. (1)
Every `~/.kupferdraht-smoke*` home of Steps 68–89 is unreadable now, but the
first failure is not the database: the scripted smokes all `source
smoke.env`, which points the CLI at a **shared `FileKeyStore` dir**
still holding the pre-swap 48-byte blob per account, so even a *fresh*
home dies at login with `DB key material must be 32 bytes (raw key),
got 48` until the keystore dir is swapped too (`KUPFERDRAHT_DEV_KEYSTORE=
<own dir>`). (2) The dead homes' devices still occupy the test user's
slots — user 3 was 7/7 after the one fresh login the step needed —
and freeing a slot is a decision about someone's device, not a smoke
step; the plan's two-device stage stalled on it. Rules: when a step
invalidates a persisted format, enumerate every fixture home **and
keystore dir** the smokes depend on in its "existing databases" clause
and purge their devices in the same session (slots are the scarce
resource, homes are just bytes); and a two-home smoke starts with
`devices` — count first, log in second, because the fresh login you
need for the count may itself take the last slot.


### 5.33 A positional row reader owns every SELECT that feeds it — and "the send fails, everything before it works" is one env var away

Two Step-79 findings, one root each. (1) `read_raw_timeline_row`
reads columns by index; Step 89 appended `expires_at_ms` to it and to
the two SELECTs in `timeline_events.rs` — but not to the task-backfill
query in `tasks.rs` (`load_task_timeline_rows`), which also feeds that
reader. Every V23 backfill of a home with task rows would have failed
with an invalid column index; no test ran that query, and the gate
stayed green for nine days. Rule: when a row reader gains a column,
grep for the reader, not the table — every SELECT that calls it is a
call site — and pin the odd one out with a test that inserts a row and
runs exactly that query (the `tasks.rs` test now does). (2) Producing
a live `Failed` row looked hard because every CLI room command
pre-syncs, so cutting the network kills the sync, not the send. The
library path has no pre-sync: a throwaway program resuming the same
home with `HTTPS_PROXY=http://127.0.0.1:1` fails deterministically at
`POST /v14/mls/messages` after local MLS encryption — a fault injection
that needs no code change and no timing. Its one trap: a helper outside
the workspace is outside the workspace's `[patch.crates-io]`, opens the
SQLite3MC home with plain SQLite, and dies with `unsupported file
format` on the first read — copy the patch section into the helper.

### 5.34 A "missing" pragma may be a dependency default — read it back before recording a residual; and a cross-process harness needs a re-exec child, not a helper binary

Step 85 carried open.md §69's "no `busy_timeout` on any connection"
into its red phase, and the three pins came up **green before the
implementation**: `rusqlite` 0.37 sets `sqlite3_busy_timeout(db, 5000)`
on every connection it opens (observations §84). The §69 grep of
Kupferdraht's own source was right and the conclusion was wrong — a
behaviour can be in effect without a line in our tree. Rule: a
residual about engine behaviour is recorded only after reading the
value back off a live connection (the §5.28 discipline applied to
reviews, not just to new pragmas); the step then pins the value
explicitly so the contract stops depending on a crate default.

Two harness lessons from the same step. (1) Honest cross-process
coverage needs no helper binary: the integration-test binary
re-launches itself (`current_exe()` + `--exact <child test>` +
`--nocapture`), a stdin-gated keystore parks the child inside the
critical section, and the parent asserts the typed refusal and the
holder pid — sixty lines, no workspace member. The one trap: libtest
running single-threaded prints `test <name> ... ` **without a
newline** before the test's own stdout, so the parent must match the
marker with `contains`, never line equality (the first run hung on
exactly that). (2) `flock` binds to the open file description, so two
handles in one process contend like two processes — the in-process
two-thread race test is a real lock test, not a simulation.

And one semantic lesson: a newer persisted timestamp is **not** a
rotation. The just-logged-in client's session row is stamped after the
client object was built and carries the very token that just got the
401; adopting on the stamp alone re-sent the stale token and the
retry failed `Unauthorized`. The signal of another process's refresh
is a *different* access token (the newer stamp only keeps a stale row
— our own failed persist — from winning).

### 5.35 A column nobody reads is a column any writer may clobber — and four Step-93 traps (wasm clippy, shared OPFS origin, validate-before-I/O, live two-home timing)

Step 93 gave `SessionRecord.cookie_label` a meaning (the label a
session was logged in with) fourteen steps after the column was
created — and the first `kupferdraht-cli sync` after a login would have
blanked it: the CLI re-saved the whole row with `cookie_label: None`,
a Step-1 leftover nobody had reason to touch while the column meant
nothing. Found by reading, not by a test (the CLI has no integration
harness). Rule: when a column gains meaning, grep every writer of the
row (`save_session`) in every crate, not just the reader you are
adding, and make partial updates load-then-mutate (the pattern
`token_refresh.rs` already uses) so a writer can only change what it
knows about.

Four traps from the same step. (1) **The CI's wasm32 clippy is part of
the gate whenever a storage/keystore path moves.** The dev
`FileKeyStore` is compiled on wasm too (its tests are not); a helper
extracted for it under `#[cfg(not(wasm32))]` broke the wasm build while
every native check was green. Run the exact `cargo clippy … --target
wasm32-unknown-unknown` line from `ci.yml` locally before the commit —
it is minutes, the CI round trip is not. (2) **wasm integration tests
share one OPFS origin across test files within a browser session.**
`step_91` seeded a keystore id that Step 93 made derivable from
persistent state (`/kupferdraht/home.id`); a test that needs such an id
must read it from the pool or pin it there first — the old assumption
"the pool is fresh" was never true across files, it just never
mattered. (3) **Validate before you resolve.** Moving the home
resolution (which creates `base/` and `home.id`) in front of Step 80's
path-safety refusal made a refused account id leave a home directory
behind; the Step-80 pin ("no directory may be created for a refused
id") caught it at the gate. Input validation goes before any I/O with
side effects, and an existing pin is worth more than a review. (4) **A
live two-home replay gets one direction for free and must wait for the
other.** A home whose token is older than 14 min forces `/access` on
its first `status` — so "second home logs in, first home's next
`/access` succeeds" costs nothing; the reverse direction needs the
first home's re-login *and then* the second home's token to age past
the TTL — schedule that stage, never fake the age (the row is inside
the encrypted database). Count device slots through the login itself:
a fresh login that hits the cap lists the devices and stops without
consuming a slot, which is the "count first" §5.32 asks for without a
resume (a resume would have rotated the very cookie under test).


### 5.36 A rule enforced only by review decays — validate where data enters; and five Step-95 traps (red for the wrong reason, first mock wins, re-read the plan, test the upgrade path, scan with braces)

CLAUDE.md's "Assertions" rule (runtime data is never asserted) has
existed since the 2026-08-13 incident. Step 95c's plan listed seven
known violations; an inventory by operand provenance found **132**,
five of them panicking in release builds from data any room member
controls. A rule nobody checks mechanically erodes one reasonable-looking
`debug_assert!` at a time: every site guarded "its" parameter, and the
parameter's origin was two calls away. The fix that held was not
rewriting 132 assertions but **validating where the data enters** —
the `wire/` decode, the public entry point, the resume load — after
which the assertions below are true code invariants again. Rule: a new
`assert!` / `debug_assert!` on a parameter names, in the same change,
the entry check that makes it an invariant; if there is none, it is a
typed error instead.

Five traps from the same step:

1. **A red test must fail for the named reason.** The "empty removal
   key" test was red-then-green for the wrong reason: its mock body
   omitted the other curves, so decoding failed with `Encoding` before
   the key was ever looked at. Check the red run's panic site or error
   text, not only the variant.
2. **httpmock serves the first matching mock that was created.** A
   hostile variant of a fixture response must be mounted *before* the
   shared login fixture, never after it.
3. **Re-read the plan's recorded decisions before the approval stop.**
   The red-test summary proposed keeping a poisoned MLS mutex
   fail-closed — contradicting plan D4, which the reviewer had already
   accepted (and which the code supports: openmls reloads each group
   from storage per operation). It was caught only by re-reading the
   plan.
4. **Persisted baselines need an upgrade-path test.** Step 95d's tests
   created every device baseline through a join; none started from a
   room that existed before the migration. The live smoke found that
   room's first device change swallowed as its silent baseline. A
   feature that persists state for diffing needs one test that starts
   from a database without it.
5. **Scan with a brace-aware scanner.** A line scanner that treats
   everything after `#[cfg(test)]` as test code skipped eight library
   sites that followed a single-item `#[cfg(test)]` or a mid-file test
   module. Track the item or module the attribute applies to, not "the
   rest of the file".

### 5.49 Cut sub-steps along compile units, not layers — and read the native path before designing a browser variant (Step 110)

- **A sub-step must build on every target by itself.** Step 110 was
  planned as core (110a) and browser binding (110b). The core pieces only
  the browser uses — first setup, `cancel`, `recoveryExpected`, creating
  the seed, removing an account's files — are compiled for wasm and tests
  only (the pattern of `ensure_global_key_durable`); without the binding
  the wasm gate reports them as dead code. The two became one step. Plan a
  split where each half has a consumer on each target.
- **The native code often has the browser case already.** ADR-0035 first
  gave the browser its own device errors (`DeviceRemoved`, cleanup of
  orphaned remote databases). Step 40's device reuse — recorded device,
  replaced device with its history wiped, first registration — covers all
  of it with the seed unchanged; the ADR lost two errors and a branch of
  the user flow. Grep the native login before inventing a browser path.
- **Binding types limit the contract.** `wasm_bindgen::JsError` cannot
  carry a `name`; named errors meant switching the surface to
  `Result<_, JsValue>` (81 mechanical changes). Check what the binding
  type can express before promising a JS contract in an ADR.
- **Test code that only compiles on wasm is invisible to the native
  gate.** The new browser test missed a `JsCast` import; native clippy and
  tests never compile it. Run `scripts/wasm-test.sh` before calling a
  browser test red or green.
- **A derived key closes a durability gap for free.** The device manager
  passes its default provider as a custom one, so
  `ensure_account_keys_durable` skips creating the `kupferdraht.db` key ahead
  (`with_store_key` is false) and the provider makes it synchronously —
  in the browser persisted in the background. In a seed home that key is
  re-derivable from the seed, which is made durable before anything else,
  so a lost write no longer strands a database. Native homes keep the
  behaviour they had.
- **The browser smoke needs the Wire API same-origin.** The browser owns
  the refresh cookie; a local proxy that rewrites its domain to host-only
  and its path to `/` (the natrium showcase's Vite proxy does the same)
  makes the login vertical scriptable in headless Chrome
  (`bindings/web/opfs-smoke/?scenario=login`).

### 5.50 A synchronous open over an asynchronous registration needs an explicit prepare step — and a module worker drops messages it has no handler for yet (Step 111a)

- **Prepare, then open.** `sqlite-remote-vfs` registers asynchronously (it
  starts a worker) while SQLite opens synchronously, and it allows one
  database per registration. The browser storage keeps a per-worker
  registry from path to VFS; every async path that opens a database
  prepares it first (`Kupferdraht.open`, opening an account's storage, `resume`,
  a first setup). A registry keyed by path also answers "does it exist"
  without a synchronous probe open.
- **Delete through the owner of the connection.** Deleting a local VFS
  database with `indexedDB.deleteDatabase` directly would wait behind any
  IndexedDB connection the VFS's worker still holds; its own
  `delete_database` does not — and is synchronous, which kept `cancel`
  synchronous (the red phase had expected otherwise).
- **Port tests by copying, not by recalling.** A carried-over helper
  (the `PROVENANCE.txt` parser) was rewritten from memory and wrong; the
  browser run caught it. Copy the helper, then adapt.
- **Some pins do not survive a change of medium.** OPFS allowed exporting a
  closed database's bytes and asserting "no plaintext at rest"; the VFS's
  block store does not expose them. The guarantee now rests on the VFS's
  own tests with SQLite3MC — recorded, not silently dropped.
- **A module worker drops early messages.** A dedicated module worker that
  sets `onmessage` after a top-level `await` loses what the page posts
  before that line: the scripted login was lost once. A worker that takes
  commands says when it is ready.

### 5.51 A server lease outlives the page that held it — and a new seed must not meet an old key (Step 111b)

- **A reload meets its own lease.** The storage server grants a database
  without a takeover only once the holder's lease expired (30 s by
  default), whoever asks. A killed or reloaded page leaves its lease
  behind: the smoke's resume right after the login run got
  `HeldElsewhere`, 40 s later it worked. Found only live — no test of ours
  runs a lease against a real server. The VFS side made the same instance
  id reacquire its own lease; Step 111d gives each home and account a
  stable id.
- **Forget every derived key with the seed.** The storage-login key is
  stored beside the database keys; `forget_account_secrets` first forgot
  only those. A first setup after a cancelled one would have loaded the
  old login key for the new seed — the new databases under the old
  subject, unreadable with the new seed elsewhere. Any key derived from the
  seed belongs in the same forget.
- **Know which way the error points.** The first server-mode smoke failed
  with `ServiceUnavailable` after the token exchange had admitted the
  user — which located the fault at once: the storage server's origin
  allow-list (a deployment setting). Classifying errors by where they arise
  pays off in the first live run.
- **Synchronous consumers want a cached value.** The VFS asks its token
  source synchronously while SQLite waits; the token therefore lives in a
  cache renewed in the background, and the renewal — not the VFS — carries
  the network calls and their failures.

### 5.52 Check a step against its ADR before building on it — a flag with two meanings hides the gap (Step 111c)

- **The deviation surfaced one layer up.** 111b took the takeover of an
  account's server databases from `Kupferdraht.open({ takeOver })` and opened
  them at login; ADR-0035 had put the takeover on the opening call and
  the open on `registerDevice`. Nothing failed until the tabs layer was
  examined: its lease hand-off always opens with `takeOver: true`, so
  every new leader would have taken another browser's databases, and two
  browsers resuming after an eviction would have taken them from each
  other forever. Re-reading the ADR's API section at the start of a step
  that implements it would have caught it in 111b.
- **One flag, one meaning.** `takeOver` meant "this tab takes the
  origin's instance"; extending it to "and another browser's databases"
  looked natural and was wrong — within one browser a takeover is
  harmless (the other tab's instance is gone), across browsers it is a
  user's decision.
- **A dead leader's last word must not move the view.** The leader's
  eviction notice reaches every tab; sent as an ordinary event it would
  have re-pointed tabs that already follow the next leader back to the
  dead one (the transport treats any event as a sighting). It is a
  message kind of its own.

### 5.53 Question a constraint at its owner before building around it (Step 113)

- **The rule we were working around was the VFS's own.** "After an
  unreachable commit the database must be closed and reopened" looked like
  a law; the first design built a heal task, a backoff, a probe or an
  asynchronous reconnect, live connection swaps and keys kept in memory
  around it. Asked why, the VFS side answered: SQLite does not need it —
  the VFS only does not trust its own blocks. Healing in place at the VFS
  left Kupferdraht a check and a status.
- **Markus's yardstick: every condition makes it more complex.** It was the
  right push; the design shrank twice (a Kupferdraht reopen on use, then the VFS
  healing in place) before a line of the final version was written.
- **Validate the premise before the red phase.** The reopen tests went red
  and green, then out — the design they pinned was dropped. The question
  "why must it be reopened?" belonged in the orientation, not after it.
- **Guard what a guarantee rests on.** In-place healing makes a failed
  commit "not committed" only with a rollback journal; a pin test now fails
  if the browser ever sets `journal_mode` to `MEMORY` or `OFF`.


### 5.48 What the embedder hears is part of a transaction's effect — emit after the commit, before the cursor (Step 109)

Step 109 commits a drained page as a whole (ADR-0037). Six lessons:

1. **A long transaction on a shared connection captures every other
   writer.** `kupferdraht.db` has one connection (and the remote VFS one per
   database). A page transaction held across the drain's awaits would
   have taken in a send's row, a read receipt, a setting — and rolled
   them back with a failing page. Found in orientation, not in a test:
   before holding a transaction across `await`, list who else writes on
   that connection meanwhile. Here: a page gate every write method
   shares and only the page holds exclusively.
2. **Notifications belong to the commit.** Announcing inside the
   transaction tells the embedder of data that may be rolled back, and
   the replay announces it again. Hold them in the page, drop a
   rolled-back notification's share at its savepoint, emit after the
   commit.
3. **…and before the cursor.** The first green build emitted after the
   cursor write. A failed cursor write then replays the page, the replay
   dedupes — and the committed messages are never announced. The Step
   97e test caught it. Order: commit → emit → cursor.
4. **A red test must fail, not hang.** Three tests waited for a
   `commit_page` the old drain never calls; the run hung for ten minutes
   until killed. Every wait on the code under test gets a timeout that
   names what never arrived.
5. **A partial commit moves the cursor to a place the mock never
   served.** After a savepoint rollback the next drain asks for "since
   n2"; the mock only knew n1 and n4 and answered 404. A drain test needs
   the backend's answer for every cursor the code can reach.
6. **Know the replay semantics before asserting them.** Since Step 97e a
   consumed key is `Ok(stale)`, not an error; the red MLS test asserted
   `is_err()`. Assert "not an application message" — the property, not
   the mechanism.

And one tooling note: inserting a helper by script right before
`pub fn lock` separated `lock` from its doc comment; clippy's
`missing_errors_doc` was the only signal. Insert before the doc comment.

### 5.66 A parity test proves a member exists, not that its name is free — and the five-check gate never compiles the browser surface (Step 125)

A one-getter step, and it broke every tab-proxied session before a browser
touched it.

- **A name-for-name mirror can collide with the mirror's own machinery.**
  `Client.handle` was added to the wasm surface and, as ADR-0026 requires,
  to `kupferdraht-tabs`. `HandleProxy` stored a proxy's leader-assigned routing
  id as `this.handle` — so the new getter shadowed that field with a
  getter-only accessor and the constructor's own assignment threw
  `TypeError: setting getter-only property "handle"`. Every
  `restoreLastSession` died. `step_94_tab_proxy_parity.rs` was green
  throughout: it checks that both sides *have* the member, which was true
  and was the problem. The routing id is now `$handle`, as the wire format
  already called it, and a new pin walks the `GETTERS` table asserting no
  proxy assigns `this.<getter> =`. A test that checks presence should be
  asked what it would say about absence of conflict.
- **The gate does not compile the code a browser step changes.** `pub mod
  wasm` is `#[cfg(target_arch = "wasm32")]`, so `cargo build`, `cargo
  clippy --workspace --all-targets` and `cargo test --workspace` — four of
  the five gate commands — never type-checked the new getter. All five were
  green before the browser ran. CI knows this and has a wasm32 job (whose
  own comment records a non-exhaustive match "red for weeks" for exactly
  this reason); `CLAUDE.md`'s gate section did not mention it. The commit
  that follows this step adds them: the five stay the five, and a step
  touching `src/wasm/` or `bindings/web/` adds `cargo check` and
  `cargo clippy --lib` for `wasm32-unknown-unknown` plus
  `scripts/wasm-test.sh`.
- **The embedder's smoke is the one that answers the question.** The value
  itself cannot be pinned in CI (no wasm execution), so it was read through
  an embedder's showcase app against the live account — engine getter and
  the `GET /self` it replaces, side by side, same string. Reading only the new
  path would have proven that *something* produced a handle.

### 5.67 A rename has three layers, and the tests know which one you touched (rename to Kupferdraht, ADR-0041)

- **Count the layers before the sed.** The name sat in branding (crates,
  namespaces, module names), in the consumer API (`Sodium*` types,
  `SODIUM_*`) and in persisted identifiers (HKDF labels, file names,
  keystore ids, the keyring service, a Web Locks lease, a cookie label).
  Only the third layer forced a decision — clean cut or compatible — and
  it had to be taken before the first substitution, because the two
  variants are different edit sets. A mechanical rename also decides
  names it was never asked about: 25 doc mentions of the TUI read
  `kupferdraht-tui` before anyone had chosen that name. List the external
  names (sibling repos, products) and decide them first.
- **The failing tests were the real content of the change.** Nine of 1289
  went red, and every one named a consequence of the clean cut: five
  known-answer vectors tied to the renamed HKDF labels, a cookie-label
  length, a keystore id that grew five bytes past the 255-byte file-name
  budget (the documented domain cap moved from 158 to 153), the migration
  digests and a committed fixture whose refinery checksums pin the shipped
  SQL byte for byte. The vectors were recomputed with an independent
  HKDF-SHA-256 that first reproduced all five old answers; the migrations
  and the fixture kept their bytes. Before a global substitution, grep the
  things a checksum protects: `*.sql`, `tests/fixtures/`, known-answer
  tables.
- **A longer name changes formatting, and formatting changes lints.**
  `KupferdrahtError` pushed four one-line match arms over the width;
  rustfmt turned them into blocks, and `semicolon_if_nothing_returned`
  fired on the block form. Harmless, but invisible until clippy ran.
- **Check which compiler the gate ran on.** This machine had Homebrew's
  Rust 1.99 first on PATH and no rustup toolchain; `rust-toolchain.toml`
  pins 1.98, which only rustup honours. Clippy 1.99 was red with 111
  errors on `main` itself. Even with 1.98 installed, `rustup run 1.98
  cargo clippy` picked Homebrew's `cargo-clippy` driver from PATH. The
  gate is only a gate on the pinned toolchain: print `cargo --version`
  and `cargo clippy --version` at the top of the log.
- **Script the rename on the first day, not when the first PR lands on
  top of it.** A colleague's PR merged mid-way; because every manual
  edit had been captured as a script (the `git mv` list, the perl line
  with its exclusions, the vectors, the two entries), the branch was
  rebuilt on the merged `main` in minutes and differed from the first
  attempt by exactly the PR's six files. An open branch of someone else
  takes the same line first and then rebases; the conflicts shrink to
  real overlaps.

### 5.68 A claim is only as strong as the record behind it (release preparation, 2026-10-07/08)

- **State the claim as practised, not as wished.** The charter said
  "from Swagger + observed behaviour only" and three ADRs said
  "clean-room", while about twenty-five places in `docs/` cited Wire's
  source at file:line, as the observation rule of ADR-0009 permits. The
  cure was not to thin the record but to rewrite the sentence: no Wire
  code in the tree, Wire's repositories read for protocol observation,
  every observation recorded with its source. A weaker sentence that is
  true outlasts a stronger one that is not. Two outside reviews then
  caught two fresh overclaims in sentences written during this very
  cleanup ("nothing of it is reproduced here", "every such observation
  is cited"): absolute words invite the counterexample, so write "only
  identifiers and constants are quoted" and name the five repositories.
- **Generated artifacts rot silently.** The third-party license report
  still listed two GPL crates from `wireapp/proteus` five months after
  Step 9 removed them; no gate regenerates or checks it. Either the
  release step regenerates it, or CI diffs its crate list against
  `Cargo.lock`.
- **A fixture generated from live data carries that data forever.** The
  author's own account on a hosted backend was the test identity in seventeen source
  files, and two openmls 0.8.1 storage fixtures bind their persisted
  keypairs to it, so the swap to synthetic identities stops at those two
  (the pin and the fixtures were retired on 2026-10-08). Choose synthetic
  identities on day one; a fixture is
  the one place a later rename cannot reach.
- **The example output is part of the example.** The examples were
  switched to a self-hosted backend while the output blocks beneath them
  still showed a hosted backend and real handles; a reviewer saw the
  contradiction, the author of the change did not. Read a reference as a
  reader would, block by block.
- **The toolchain trap, measured again.** `rustup run 1.98 cargo …`
  resolves rustc and cargo-clippy from Homebrew on this machine, so a
  deprecation that exists only on 1.99 was diagnosed as a 1.98.1 finding
  and fixed in a commit that had to be reverted. Only prepending the
  toolchain's `bin` directory gives a true pinned run; before trusting a
  red, print `cargo --version`, `cargo clippy --version` and the `rustc`
  cargo will find.
- **The likeliest complaint was never copyright.** The README logged in
  against Wire's hosted service two paragraphs below the Terms-of-Use
  note. The fix was documentation, and the strongest argument,
  that the CLI has no default backend and refuses to run without an
  explicit target, had been in the code all along, unstated.

- **A provenance header is a claim about history; check it against the
  first commit.** The proto header said layout and comments were
  Kupferdraht's own; the file's first version said "we copy only the
  variants we use" from Kalium's `messages.proto`, and the field order
  of `Asset.RemoteData` still showed it five months later. The cure was
  not a better sentence but the GPL's own mechanism: Wire's notice kept
  intact, a modification notice with holder and year (GPL-3.0 §5(a)),
  and one line in the charter that names the single Wire-authored
  artifact in the tree. The same pass retired the dates and process
  narrative from the comments of the shipped core and wrote the rule
  down (CLAUDE.md "Comments in Shipped Code"): a comment describes the
  code and names the decision, the dated record lives in
  `docs/observations.md`.
- **Check a rule's premise against the artefact it judges.** The comment
  convention first banned `6-II-d`-style codes as a "retired numbering
  scheme"; the archived plan is titled Step 6-II and names its sub-steps
  exactly so, only the filename spells `-2`. Purging them would have cut
  about a hundred valid pointers. The rule now says what is true: a
  sub-step code is a pointer like a step number, and only the dated
  narrative and the "V1" wording go.

- **A root `[patch]` is a promise only the root can keep.** Cargo honours
  `[patch]` in the build's root manifest alone, so a library that reaches
  its database engine through one ships a silent default: a consumer that
  does not repeat the entry links vanilla SQLite, the key pragmas are
  ignored as unknown pragmas, and the databases land in plaintext while
  every call returns Ok. Git dependencies are inherited; forks consumed
  by tag put the engine where every consumer gets it, and a second
  rusqlite in the graph is a build error instead of an unencrypted store
  (Step 127, ADR-0042).
- **Gate against what the consumer fetches, not against the working
  tree.** Cargo fetches a git source's tag even when `[patch."<url>"]`
  redirects it to a local path, so the pre-push gate ran on temporary path
  dependencies and the three source pins stayed red by design until the
  tags existed. The lockfile is the test subject: the step's pin reads the
  six `source =` lines, not the manifest. A `version` beside `tag` is not
  decoration either: cargo-deny counts a git dependency without one, in a
  public crate, as a wildcard.
- **A compile-time pin only pins what somebody compiles.** The Swift and
  Kotlin binding tests carry a `PinnedSyncListener` as the contract pin
  of `SyncListener`; Step 39 added `onSessionExpired` and nothing compiled
  the pins again for four months, because no UniFFI track runs in CI and
  the Rust gate compiles the exports, not the generated code
  (observations §93). A pin outside the gate is a note, not a test.

### 5.69 Adopt the sibling surface's answers, and pin behaviour rather than a helper's name (Step 78)

- **A consumer's write-up is the commissioning input.** The first Rust
  embedder's open.md (§8 manager-level sign-out, §10 store destruction)
  said what was missing better than the 2026-09 audit line had; the
  decisions — `Kupferdraht::logout(&client, PurgeOptions, password)`,
  `Kupferdraht::forget_account` for local state only, "signed out" as the
  cleared active account with no schema change — followed from reading it
  with the code review of the browser's purge (Step 114) in hand. The
  browser's answers to the phase-1 questions (backend first, close before
  delete, keys before the registry row) were adopted natively, not
  designed a second time.
- **A pin on a private helper's name breaks on the next rename.**
  `step_121_retired_device_pins.rs` asserted that `remote_resume.rs`
  calls `forget_account`; the helper became `forget_secrets_and_entry`
  and the pin went red for a reason that had nothing to do with retired
  devices. What the pin wanted was "a login that meets a retired device
  forgets its keys" — pin the effect or the public symbol, not a name
  inside a module.
- **The manager's client cache holds only `resume` clients.** A client
  from `login` is the caller's alone, so `forget_account` cannot close it
  and a `resume` right after `login` builds a second client. The tests
  hold their client through `resume` and say so; the gap is recorded
  (open.md §83), not fixed here — a step that notices something adjacent
  writes it down and keeps its scope.

### 5.70 A measured route is a morning's step, the lockfile is the maximal resolve, and the first backend with another suite showed up in the smoke (Step 128)

- **Measure the route before commissioning, in scratch worktrees.** The
  fork cherry-pick, the two code changes and the green gate were measured
  on 2026-10-31 as a candidate; the step on 2026-11-02 replayed them from
  the worktrees that still held the resolved conflicts and the exact
  manifest lines. Nothing had to be rediscovered, and the phase-1
  decisions could be put to Volker with numbers (duplicate families,
  trust in `voprf-ng`, the branch layout).
- **`Cargo.lock` is the maximal resolve; `cargo metadata --offline` needs
  all of it.** The Step 90 provenance pin failed on CI with a crate no
  target builds (`crabgrind` 0.3.1, an optional dependency that is locked
  but never compiled): a build fetches only what it compiles, and the
  runner's cache had hidden this for the old lockfile. `cargo fetch
  --locked` before the tests, verified in an empty `CARGO_HOME`. Locally
  the pin had passed because `cargo tree --target all` had fetched
  everything as a side effect — a green local gate can rest on a side
  effect; a clean cache is the only proof.
- **One collective fork branch per openmls release line.** Chosen over a
  topic branch per change: every site that names the fork names one tag
  (ADR-0042's rule holds literally), and the clean-up when openmls
  catches up happens in one place. An earlier tag stays as long as a
  Kupferdraht release names it. `git tag` on this machine needs `-m`
  (signed annotated tags), and `--reset-author` is not a `git commit`
  flag outside `--amend`.
- **The first backend with another default suite surfaced in the smoke,
  not in production.** A self-hosted team with `defaultCipherSuite: 1`:
  the official client uploads key packages for the default suite only,
  Kupferdraht claims `0x0002`, and `room-invite` says "no KeyPackages (pool
  exhausted or user has no devices?)" — two wrong causes. Beside it,
  `rooms` printed the backend's epoch for a room the device held no MLS
  state for, so the first web messages "vanished" until `room-join`. NG-25's
  premise ("until a backend with another default appears") lasted one
  day; the loud check at login (Step 132) and the erg-C message fix have
  a measured case now.
- **Drive the official client; do not stand in for it.** The stack's
  Kupferdraht↔Kupferdraht smoke cannot see an HPKE derivation both sides
  share; a Welcome from core-crypto and our Welcome into core-crypto can.
  Headless Chrome over the DevTools protocol with the web client's
  `data-uie-name` selectors cost an hour of session quirks (temporary
  versus persistent device, the "already open in this browser" modal, a
  profile that only persists on a graceful close) and gave both Welcome
  directions plus external-commit joins in both roles — 'a Welcome from
  an official client decrypts' is now a sentence with a date.
- **Update a hand-kept attribution file surgically, checked against the
  graph.** `THIRD-PARTY-NOTICES` groups crates by hand (merged author
  strings, fork notes); regenerating it would have churned every line.
  A removed/added diff from `cargo tree`, applied entry by entry, then
  checked against the new graph (presence and license section exact)
  kept the change to the crates that moved. The file's scope rule for
  build tools could not be reproduced from the graph; a version bump
  inherits the file's own marker.

### 5.71 A claim repeats itself in the places that cited it, and a pin needs the word it pins (Step 133)

- **A narrowed claim has echoes.** The review named three documents;
  the grep found the fourth: ADR-0006's Consequences repeated
  "compiler-enforced" and named a `LockedSession` / `UnlockedSession`
  split the threat model itself denies two sections later. Before
  narrowing a claim, grep its key words across `docs/`, `rules/` and the
  ADRs; an ADR gets a revision note, not a rewrite. Historical pointers
  (six ADRs cite the dissolved open.md §71 as the review's reference)
  stay — the pin scoped itself to the living claim homes for that reason.
- **The pin's needle is the decision.** "Marked as a design sketch" was
  the phase-1 answer for the absent auth modes, so the pin needed the
  phrase `design sketch` in the section — and failed on the capital
  letter the prose chose. A doc pin compares text; decide the marker
  together with the wording, and compare case-insensitively when the
  marker is prose.
- **The dropped §71 pointer left a number behind.** The Versions row
  first said "open.md §71, dissolved" and tripped the pin that no claim
  home points at §71. Say what replaced a dissolved section (its steps),
  not its number.

### 5.72 Thirteen small items are one step only if the stubs stay quiet, and a cache is cold, not empty (Step 132)

- **Under `deny(warnings)` a stub must be wired or it fails the build.**
  The red phase added six crate-private functions; unused, each was a
  dead-code error, so the red tree did not compile. Behaviour-preserving
  stubs (`Ok(())`, `None`, `false`, a pass-through) wired into their real
  call sites compile, keep every existing test green and let the new
  tests fail on their assertions — a `todo!()` in a path the suite walks
  takes the suite down with it.
- **"Empty" is not "cold".** `rooms()` hydrating an *empty* cache from
  the store resurrected a room the same cycle had discarded after a
  self-removal (a Step 74 test caught it). The condition is a cache that
  was *never filled*; a cache a sync or a discard emptied is the truth.
  The flag lives beside the cache and is set where the cache is replaced.
- **A getter that loads recurses for the compiler.** `rooms()` →
  `load_rooms_from_store()` → the task backfill → `rooms()`: an async
  cycle only on paper (the cache is warm on the second visit), but
  `Box::pin` is the price of the shortcut. Likewise, wrapping a connect in
  a deadline grew every push-loop future past clippy's `large_futures`
  limit — box the handshake future inside the wrapper, once, not the
  callers.
- **"At resume" has two meanings.** `ClientBuilder::resume` is offline;
  the login pipeline's "resume" is the path that reuses an existing
  device, and the feature configs are refetched on a
  `feature-config.update`. The check went where the configs are fetched,
  the test onto the device-reuse relogin (the manager's login persists
  the session a resume finds; a plain `ClientBuilder::login` does not).
- **Reproduce before you fix, even a one-liner.** Item 13's test produced
  the exact `GroupStateError(PendingProposal)` of open.md §73 after a
  refused flush and a restart; the fix then had two obvious layers
  (rebuild the queue at the first cycle, heal on the send path) and one
  non-obvious guard (a stale staged commit must go before
  `commit_to_pending_proposals`).
- **A wrong name survives until a backend produces the value.**
  `ConvType::Channel = 3` stood for months; Wire's `type` 3 is the
  pending connection, and channels are a flag. The self-hosted stack
  produced one in an afternoon (observations §94). A mapping of a
  foreign enum deserves one live example per variant before it ships.
- **The loud check met its first real backend in the smoke.** With the
  stack's team default on `1`, the relogin on the existing device was
  refused naming both suites; on `2` it passed and the default stays
  `2`. NG-25's premise lasted a day; its mitigation shipped a day later.
- **A wasm-only path without a harness is pinned by review.** The
  browser's `sendBytes` Append has no test: the wasm suite drives no
  asset send. Said so in the plan file and the PR rather than claiming a
  pin that is not there.
- **The gate's wasm clippy is `--lib`; CI's compiles the browser tests
  too.** A changed signature of a wasm-only `pub fn` passed the local
  gate and failed on CI in the Step 115 browser test. CLAUDE.md now names
  the `ci.yml` line to run when a step touches one; the fix-up carried a
  browser case for the new rule.

### 5.73 A decided step is a morning, and the echoes sit in comments and a sibling ADR (Step 135)

- **The plan file carried the decision, so the step was the diff.** Option
  (a) was chosen when the step was commissioned (PR #13); orientation,
  red tests, implementation and docs took one morning because nothing had
  to be weighed. The grep of 5.71 found what the plan file's list had
  not: three source comments (`leaf_identity.rs`, `event_handler.rs`, a
  test comment in `service.rs`) and ADR-0028's negative consequence,
  which inherited the exception. A narrowed claim echoes in code
  comments and in the ADRs that built on it, not only in the doc homes.
- **A scoped capture pins a log line without a global subscriber.** For a
  synchronous function `tracing::subscriber::with_default` with a
  ~25-line `Subscriber` in the test module records `(level, fields)`;
  no dev-dependency, no cross-test interference, unlike Step 101's
  global capture that an async login needed.
- **An `Option` that is always `Some` now stays an `Option`.** Dropping
  the X.509 path made `Message::sender_device_id` always set, but
  narrowing the public type is a `BREAKING` for every binding; the doc
  comment carries the truth until a minor bump collects such changes.

### 5.74 The plan file's fifth item was the wrong symptom, and 23 sites take one scripted pass (Step 137)

- **Reproduce the chain, not the symptom.** The plan file said a case
  snapshot in the same drain as its Welcome persists `sender_authorized =
  false`. The red test on the full chain (no `on_sync_error`, row stored,
  snapshot folded) failed one assertion earlier: the message never reached
  the case dispatch — `decrypt_to_application` resolves the room to its
  group through the cache, reported `no local group_id` and queued a heal
  of the room just joined. The fix moved from the admin check to the
  Welcome dispatch, and the "store instead of cache" alternative was
  moot: the room's members come with the list. Pin what the consumer
  sees first; the internal flag comes last.
- **A crypto/transport rule decided the fix site.** The lazy variant —
  refresh inside `decrypt_to_application` when the group is unknown —
  would have put an HTTP call into the function that locks openmls
  (CLAUDE.md: the two never share a function). The eager refresh in the
  Welcome dispatch is one site and makes the end-of-cycle refresh a no-op.
- **One guard at 23 sites is a script, not 23 edits.** Tracking the
  enclosing `fn` by regex and inserting `path_segment` before each `let
  path = format!(…)` with a dynamic placeholder did all of `wire/http/`
  in one pass; the pass must recognise both helpers (`path_segment` and
  the new `qualified_segments`) as "already checked", and stop at
  `#[cfg(test)]`. The table-driven pin (22 methods × 6 hostile ids,
  catch-all mock at zero calls) is what makes the generated edits safe.
- **A worktree keeps the step moving while a chore PR waits.** The
  archive chore of Step 135 sat uncommitted in the main clone; `git
  worktree add` off `main` with a shared `CARGO_TARGET_DIR` let the red
  tests start at once with warm dependencies. The commit script rebases
  onto `origin/main` before the push.
- **Small lints of the day.** `expect_err` wants `T: Debug` — a `let
  Err(e) = … else` keeps `Debug` off a token-bearing type; pedantic
  `doc_markdown` trips on `UniFFI` in a doc comment; 1.98's
  `map_or_identity` wants `unwrap_or`. A clap pin in a bin crate needs no
  stub (`try_parse_from(...).is_err()`); only the stdin reader did.

### 5.75 The red tests were reviewed before they went green, and the review found the oldest gap (Step 138)

- **A review of the red tests is cheap and found what the plan missed.**
  Six additions came from one read of the red phase: the motivating
  count-0-plus-flag case, a `Read` with receipts on (the READ upload had
  no native pin since 6-II-f; the Step 4 MLS fixture made one in 150
  lines), idempotence, "device-local" in the docs, the `null` projection
  pin. Show the red tests to a reader who sat outside the orientation.
- **A stub that forwards is not an implementation; a stub that
  constructs is.** `Room::read_marker` wired through to the store
  compiled and stayed red on the SQLite `todo!()`; the browser projection
  could not be stubbed (`deny(warnings)` rejects an unconstructed field),
  so its pins were green in the red phase — said so, not hidden.
- **`None` crosses the boundary as whatever the serializer decides.**
  `serde_wasm_bindgen` writes `undefined` unless told `null`; the types
  have said `null` since Step 94 and no consumer compared `=== null`. The
  new views say what the types say, the old ones are open.md §85. A
  browser pin on the serialized value catches this; a pin on the Rust
  struct never will.
- **A crate-private helper the native build never calls is dead code.**
  `Client::read_states` for the browser's `rooms()` failed
  `deny(dead_code)` natively; `pub` with its FFI mirror and mapping row
  was the honest answer, a `cfg(wasm32)` the hack.
- **One directory, a stash for the detour.** Volker prefers one working
  directory; the worktree stays the tool for a blocked `main`. A chore
  in between (the 137 pins) rode on `git stash push -u`, and `git rebase
  --autostash origin/main` moved the step onto a merged `main` with the
  work carried along.
- **A commit script laid out mid-gate gets run mid-gate.** The 137-pins
  script was ready before clippy had reported; it was run, and a
  `too_many_lines` cost a fix-up commit. The script is written after the
  last gate line, never before.
- **The reviewer's remark that read worst was the real bug.** "A cache
  miss must not heal" sounded like the race claim already rejected; the
  red test showed `resync_room` discarding the Welcome-joined group after
  a failed mid-drain refresh (PR #21). Reproduce a remark before ranking
  it.

### 5.76 Four teammates in one working tree, and the pin that broke on the next revision (Step 139)

- **Strict file ownership made parallel teammates safe.** Four cmux
  teammates (core, wasm, tabs, docs) edited one working tree at once;
  each owned a disjoint file list and verified only what its own files
  could prove (native tests, wasm32 clippy, pins). The one dependency
  across the split — the wasm binding needed the core's
  `service_token_exchange()` re-export — cost a wait. Next time the
  accessor goes to the teammate that calls it.
- **The lead gates, the teammates verify.** No teammate ran the
  workspace gate; the lead ran all five plus the wasm32 line twice (the
  second time after a one-line doc comment) and found what no teammate
  could: a rustfmt line break in the lead's own pins, and a Step 135 pin
  on the exact THREAT_MODEL version.
- **A pin on an exact document version breaks on the next revision.**
  Step 135 pinned `**Version:** 0.8`; THREAT_MODEL 0.9 broke it. A pin
  on a version row (`| 0.8` naming Step 135) is right, a pin on the
  header is "at least 0.8" — the header moves with every step that
  touches the model.
- **A red phase on wasm32 cannot be verified without wiring.**
  `deny(warnings)` reports an uncalled stub as dead code, so the wasm32
  check was red on the stubs until `Client.serviceToken` called them
  (LEARNINGS 5.75 again); the browser test targets were checked only in
  the green phase. The honest red report says so.
- **`impl AsyncFn(&str)` breaks a UniFFI future's `Send` proof.** The
  renewal helper's closure took the token by reference and compiled on
  its own, then failed inside the `#[uniffi::export(async_runtime =
  "tokio")]` login that buys a PIN token: a future borrowing the argument
  is higher-ranked over its lifetime. By value (`Fn(Zeroizing<String>) ->
  Fut`) has one concrete future and passes. Core found it; the helper's
  doc names the reason.
- **"A refusal evicts" was not observable; the test says what is.**
  Within half a lifetime nothing is bought, so nothing can be refused
  there; the pin that exists says "no token of before stands in for a
  refusal". A plan sentence about internal state becomes a test about
  behaviour or it becomes a comment.
- **The browser suite is CI-only on this machine.** No Firefox, no
  geckodriver, no JavaScript runtime at all — `scripts/wasm-test.sh` and
  `node --check` cannot run here. The step's two browser scenarios went
  green for the first time in PR #23's CI job; the gate report said
  "browser tests: CI" instead of claiming a run.

### 5.77 A red CI run that found a destructive misreport (Step 140)

- **A VFS's message does not reach rusqlite.** sqlite-remote-vfs records
  `Failure::Plaintext` with its own text, but SQLite turns the VFS's
  error into the bare `SQLITE_PERM` ("access permission denied"). The
  browser test asserted the message and went red in PR #26's first CI
  run. Below a C boundary, assert the code and ask the layer below
  (`Failure`) for the cause; the text is what the layer above prints.
- **Reading the red run found the defect that mattered.** Fixing the
  assertion alone would have gone green. Asking why the code was
  `SQLITE_PERM` led to SQLite3MC reading page 1 at open: a database
  stored in the clear fails the *open*, where `SQLITE_PERM` already meant
  "another device's storage slot" (Step 120) and `DeviceRetired` makes a
  login forget the account's keys (Step 121). A defence-in-depth guard
  would have triggered a destructive reset. The plan's D3 said "an open
  that meets the refusal reports the same", and no test reached the open.
- **A new failure kind meets every existing mapping of its code.** The
  plan read `check_database`, where the VFS's failures are matched, and
  not `browser_open_error`, where `SQLITE_PERM` is mapped by code alone.
  When a dependency adds a failure, grep every site that maps its error
  code (here `PermissionDenied`) before writing the red tests; one code
  with two causes needs the cause from the source before the mapping.
- **A database in the clear needs a second VFS.** The guard sits in the
  VFS, so the test writes the plaintext database through a second
  registration of `RemoteVfs` without the guard over the same home and
  then opens it through Kupferdraht's own path.
- **Wasm-only code outside `src/wasm/` is linted only by the wasm32
  runs.** A `doc_markdown` hit in `storage/browser.rs` passed the five
  native commands and failed the wasm32 clippy: the file is
  `cfg(target_arch = "wasm32")`, like `storage/remote/`. CLAUDE.md names
  `src/wasm/` and `bindings/web/` as the trigger for the wasm32 lines;
  every wasm-only file is one.
- **`wasm-bindgen-test` hides a passing test's console.** The
  `console_log!` line meant to show which path refused (open or first
  statement) appears only on failure, so the green run does not say.
  Both paths give `Storage` and the test pins the outcome; a question
  about the path needs an assertion, not a log line.

### 5.78 Three teammates, a pin from the step before, and a key that outlived its row (Step 130a)

- **Where the key commits decides what a retry can do.** A message key
  commits with its `Sending` row before the upload, so a crash or a
  leader change between the two leaves an orphaned row the key re-drives
  under the same id (Step 79). A reaction toggle cannot be re-driven (a
  repeated toggle flips it back), so its key commits with the reaction
  set after the upload and a known key only answers. One table, two
  write points; the plan's D4 lists each answer.
- **A wipe that forgets the rows must forget the keys.** The Step-40
  new-device wipe cleared `timeline_events` but not `send_keys`: a key
  whose `Failed` row was wiped would have found no row and answered
  "sent" for a message that never left — D4's "no row → stored handle"
  read literally. The core teammate raised it as an open question rather
  than deciding it; the lead added `send_keys` to the wipe list, and the
  wipe test now writes a failed row with its key and expects both gone.
  A new table that answers for rows joins every list that deletes those
  rows.
- **A reclassification breaks the pins of the step before.**
  `step_138_read_state.rs` pinned `markAsUnread` as `mutation`; 130a
  moved it to `idempotent`. The docs teammate flagged it against the web
  teammate's `protocol.js` before the gate ran. Before moving a name
  between classes, grep every pin that names it (5.76 again, one step
  later).
- **A file-wide `allow(dead_code)` hides the function a change
  orphans.** Once the browser's `sendFile` went through `send_keyed`, the
  old wasm `send_bytes` had no caller; `asset_send.rs` carries
  `#![cfg_attr(not(test), allow(dead_code))]`, so neither the native nor
  the wasm32 clippy said so. The web teammate named it in its hand-off
  notes, and core folded it into one `send_bytes(…, key)` per target
  (native stages a file, wasm stays in memory). A module-wide allow is a
  blind spot for every later change in the file, not only for the code
  it was written for. All three findings above came from a teammate's
  notes on what lay outside its own files — the hand-off format ("not
  mine to edit", "say if you want …") earned its keep.
- **Teammates format their own files.** Two concurrent `cargo fmt --all`
  runs rewrote files another teammate was editing (whitespace only, but
  it showed up as foreign diffs). From then on each teammate ran
  `rustfmt` on its own files and the lead ran `cargo fmt --all` once,
  before the gate.
- **A smoke step that expects a failure cannot pipe under `pipefail`.**
  Step 5 reused a message key for a reaction and expected the CLI's
  refusal; `set -o pipefail` turned the expected non-zero exit into a
  FAIL of the step. The manual rerun showed the right refusal. Capture
  the output first (`out=$(… 2>&1) || true`), then assert on it.
- **The browser scenario went green on its first CI run.** The changed
  `electionAndFailover` (a keyed `sendText` resolving on the new leader,
  `createRoom` still `LeaderChanged`) ran for the first time in PR #29's
  CI, as the gate report said it would, and passed with 18 tests.

### 5.79 A transport rule taken from the spec, and a pin that read a version as a float (Step 141)

- **A rule that forbids a backend behaviour needs the live backend's
  word, not the spec's.** Step 132 set `redirect::Policy::none()` on
  both reqwest clients because "Wire's API issues none", taken from
  `backend-spec.md` §15.2 ("`200` raw ciphertext bytes"). cargohold
  answers every local asset download with `302` to a pre-signed S3 URL.
  The httpmock tests were written from the same section, served `200`
  and agreed with the code: a mock built from a document confirms the
  document. Before a step forbids something the backend might do, look
  for it in a captured live exchange or `docs/observations.md`; a spec
  section is a claim to check, not a measurement.
- **A change every request passes through smokes the whole round trip.**
  Step 132's smoke covered its own items by name (the relogin on an
  existing device, the legacy socket's connect, the purge), not a file
  download, which the redirect policy changed as well. The regression
  shipped in v0.1.1 and v0.2.0 and was found by the wire-server-rs
  stack's 18-check smoke, run by Volker against v0.2.0. A transport,
  storage or crypto rule under every request runs the full
  `kupferdraht-smoke.sh --throwaway`, `download-asset` included.
- **A custom credential header is one the HTTP library does not know.**
  reqwest drops `Authorization` on a cross-host redirect, but not
  `Asset-Token`; a `Policy::custom` would have carried it to the asset
  store. Following the one hop by hand with a fresh GET sends nothing
  the URL does not carry itself. Where a library strips credentials on
  redirect, check which headers it counts as credentials.
- **An error body can carry the credential.** S3 echoes the request's
  signature in its XML error body, so the refused hop names host and
  status only and drops the body — the rule the logs already follow for
  the query. `a_refusal_never_repeats_the_query` pins it.
- **A version is not a float.** The gate's first run found
  `step_135_x509_leaves_dropped` parsing THREAT_MODEL's header as an
  `f32`: `0.10` read as `0.1 < 0.8`, so the bump to 0.10 broke a pin
  written two revisions earlier. It now compares `(major, minor)`. The
  third pin in four steps that broke on the value after it (5.76, 5.78):
  write a pin on a version or a list for the values that will follow.
- **"A regression of X" is a `git tag --contains` away.** The plan said
  the regression shipped in v0.2.0, from the smoke's history (18/18 with
  v0.1.0, failing with v0.2.0); `git tag --contains 0818b6f` lists
  v0.1.1 as well, which the smoke had never run against. The CHANGELOG
  entry said "a regression of 0.2.0" until the archive commit corrected
  it. Name the first release from the commit, not from the last green
  run.

### 5.80 Advisories no tool reported, a failure mode measured instead of read, and a gate summary that could have hidden a failure (Step 142)

- **An advisory can exist where no scanner looks.** The three openmls
  advisories are repository advisories of openmls/openmls. RustSec does
  not carry them, and GitHub's global advisory database — what
  Dependabot matches — takes a repository advisory only once GitHub has
  reviewed it: `gh api /advisories/<id>` answers 404 for all three and
  for GHSA-w62v-gv48-63rh of 2026-08-25, while openmls's GHSA-8x3w was
  reviewed the day it was published, as were the checked advisories of
  rustls, hpke-rs and RustCrypto (2026-11-06). So `cargo deny` and
  Dependabot had nothing to match. The high one,
  GHSA-gc79-23g3-8g52, was published 2026-10-08; v0.2.0 was tagged on
  2026-11-03 with openmls 0.9.0 locked. They surfaced when the new fork
  tag was reviewed for Step 142 — its upstream merge commits and
  upstream's CHANGELOG name them — not through a tool.
  `gh api /repos/openmls/openmls/security-advisories?state=published`
  lists them with their patched versions without special rights: for a
  dependency whose maintainers publish there, a green `cargo deny` says
  nothing about it. Step 148 reads that list in CI; until it lands,
  Volker watches openmls's security alerts.
- **A library's security floor belongs in its requirement, not only in
  its lockfile.** `Cargo.lock` binds Kupferdraht's own builds; a Rust
  consumer resolves `openmls = "0.9"` on its own and could land on 0.9.0
  or 0.9.1. Both manifest sites now require 0.9.2, and
  `step_142_openmls_0_9_2_pins` reads lockfile and manifest alike.
- **A failure mode read from the SQL is a hypothesis.** open.md §82
  said "V2+" would fail when applied again. A `BEFORE INSERT` trigger on
  refinery's history table that `RAISE(ABORT)`s one version's row
  reproduces the crash window deterministically, without killing a
  process; three runs showed V2 (a copy-and-swap) surviving and V3–V6
  failing for good. The same trigger is now the step's regression test.
  It is cheap enough to measure before writing the claim down.
- **A gate script reports each command's exit status.** `gate142.sh`
  piped `cargo test` through `sort | uniq -c | sort -rn | head -40` and
  ran without `pipefail`: the "gate exit 0" covered only the last
  command, and a single `FAILED` line could have fallen below line 40.
  The rerun with full output was green (1432 passed, 0 failed), but the
  first report would not have shown a red one. Gate scripts record
  every command's own exit code and count failures separately, never a
  truncated listing.
- **A fork branch is built in its own workspace before it is tagged.**
  `9a228e8e9` records two build breaks on `schwarzdigits/openmls-0.9`
  since Step 128's `a41077bba`: the fork crates name crates.io's
  `openmls_traits` 0.6.0 while `openmls` takes the workspace path, so the
  fork's `cargo check --workspace` failed; and the cherry-picked
  `openmls/Cargo.toml` from upstream `main` broke `test-utils`. Neither
  reached Kupferdraht, which builds only the three crates, so the tags
  of Steps 127/128 shipped with the fork's own CI red. The fix is a root
  `[patch.crates-io]` in the fork; Cargo honours `[patch]` only in a
  build's root manifest, so it stays out of every git consumer
  (ADR-0042's fork table). The consumer's gate does not vouch for the
  fork's.
- **Attribution is checked before a commit is tagged, not after.** The
  fork's merge and build-fix commits first carried a `Co-Authored-By:
  Claude` trailer; the fork is the staging area for upstream
  pull requests, so they were rewritten, signed again, re-tagged and
  force-pushed with lease. A signed tag on a commit with the wrong
  trailer costs a retag; grep the messages before `git tag -s`.

### 5.81 A failover class claimed per method, a public type kept by an internal pass, and a toolchain claim that covered only what had run (Step 130b)

- **A failover class is a claim about every method in it, checked per
  method.** The tabs proxy re-issues an `idempotent` call after a leader
  change without knowing whether the first one landed. `resend` was
  headed for that class while it rejected a `Submitted` row with
  `InvalidInput`: a repeat after a resend that went through would have
  reported a failure for a message that was out. The class stayed;
  `resend` changed (a row this device already sent answers its handle),
  and `a_second_resend_of_a_resent_row_answers_the_first_ones_handle`
  pins the repeat. Before a method joins a re-issued class, the test to
  write is the repeat after success, not the first call.
- **A binding that needs more than the public type carries gets a
  crate-internal path.** The browser's `stoppedAt` names the error
  (`Evicted` after a takeover); the public `ResendSummary` carries id and
  message only, and widening its `pub` tuple would have been BREAKING in
  a patch line. `Client::resend_pass` returns the summary with the error
  beside it, `resend_failed` drops the error. A tuple, not a struct: a
  field read only by `wasm/` would have been dead code natively and drawn
  a warning, which the gate does not answer with `#[allow]`.
- **A toolchain claim in the docs covers only what was run.** bindings.md,
  README and CLAUDE.md said Apple clang 21 suffices for wasm32 — true for
  `cargo check` and `clippy`, the two that ran here since 2026-10-07, and
  neither links. The first link, the first local browser run, failed on
  Apple's `ar`, which indexes no wasm objects; CI had set
  `AR_wasm32_unknown_unknown` all along, so the answer was in the
  repository. Corrected in the build docs, recorded in observations §97.
  A doc that says "all three" needs all three run.
- **The cause is diagnosed before the workaround is written down.**
  `rust-lld` aborting on `libLLVM.dylib` was first noted as a path error
  of the 1.98 toolchain on this Mac, fixed by `DYLD_LIBRARY_PATH`.
  Measured in the archive chore: its rpath points one directory beside
  the library, rustup's proxy covers that, and started directly the
  `rust-lld` of 1.97.1 and 1.99.1 loads while those of 1.98 and 1.99.0
  abort — a packaging matter of two releases that bites only a setup
  bypassing rustup's proxies (this machine's, because Homebrew's Rust
  shadows them). `DYLD_*` cannot cross the `#!/usr/bin/env` of
  `wasm-test.sh` either (SIP strips it), so the workaround needs the
  script's loop run from the shell. Written into the build docs as first
  noted, it would have sent every macOS reader to a variable a normal
  rustup setup does not need; it stays in observations §97.
- **The browser suite runs here now.** 16 suites, 71 tests in headless
  Firefox before the commit, not only in CI. CLAUDE.md asks for
  `wasm-test.sh` on a wasm step; until Step 130b it had never run on this
  machine, so a lesson like Step 125's (a rename only
  `step_94_leader_tab` caught) needed a push to be learned.
- **A test dropped from a proposal is struck where it was proposed, with
  the reason, when it is dropped.** The proposal for decision 3 named a
  `step_94_leader_tab` scenario "resend re-issued after a leader change";
  the plan's test list, written later, left it out, and only the gate
  report said so. The re-issue is the class's mechanism —
  `step_94_leader_tab` tests it for the class, `step_130b_wasm_resend_pins`
  pins the three methods' class — so the scenario would have tested the
  proxy again, not `resend`. Not built either: a browser test that a
  rejected send shows in `failedSends`; the browser suite has no backend,
  and the Step-79 tests cover it natively.

### 5.82 A complete sweep that beat the curated list, a count taken from a tool's summary, and a stale version fixed in one of three places (Step 149)

- **The complete list cost less than assumed, and the curated one would
  have missed both high advisories.** Plan 148 recommended a curated list
  of upstreams — the crates that hold key material, decode peer data or
  run the storage — and called every repository complete but costly. The
  probe measured the cost: 251 repositories, about 265 requests, 14 s
  with eight in parallel, about a quarter of the workflow token's hourly
  limit. It found GHSA-7fx9-626j-vqph in unicode-org/icu4x and
  GHSA-jh2m-fhpj-3vr7 in bytecodealliance/rustix, neither on the curated
  list: a Unicode crate behind `idna` and a filesystem crate behind
  `tempfile` are not what "holds key material" brings to mind. The
  recommendation was written before the measurement. A proposal that
  trades completeness for cost names the measured cost.
- **A floor is read from the fix, and its source is written beside it.**
  rustix's advisory names no patched version, so its floor is the release
  whose `src/fs/xattr.rs` changes (1.1.6); icu_normalizer's patched field
  holds a range, so its floor comes from icu4x 2.4's CHANGELOG. The
  plan's table names each source, and `step_149_advisory_floors` holds
  the five floors. Plan 148 records the matching rule the probe's
  free-text ranges call for (five of nine range-only hits wrong, one
  missed).
- **A count in a commit message is taken from the diff.** Plan, commit
  message and PR body said "17 packages move": cargo's "Locking 17
  packages", which counts the added `synstructure` as well. The
  lockfile diff's `version` lines give 16 moved and one added; corrected
  before the commit. A tool's summary line counts something else until
  it is checked against the artifact.
- **A stale value is grepped across the repository, not fixed where it
  was found.** Step 149 found the notices' crate list still naming
  sqlite-remote-vfs and sqlite-remote-protocol 0.5.0, the version before
  Step 140, and corrected those two lines; the commit message said the
  notices were corrected. The same version stood in the notices'
  paragraph on components outside the crate graph and in the hand-kept
  block of `about.hbs`, so the regenerated HTML report carried it again.
  The archive chore compared every version the notices name with the
  build graph (444 versions of 377 crates, both ways; only that
  paragraph differed) and fixed all three places. Its first comparison
  also reported wasi and wasip2 as different: the regex dropped the
  `+…` build metadata the notices do carry — a check's parser is tried
  on the entries it is unsure of before its result is reported.
  Regenerating a file proves only its generated part; a hand-kept block
  in the template is checked like any hand-written doc. The same
  comparison showed the HTML report covering a different graph from the
  notices (the bindgen member's dependencies in, `zerocopy-derive`
  out). Neither file is checked by a test: Step 150, commissioned by
  Volker for after Step 148 and before v0.2.1.
- **What was left.** Whether Kupferdraht's use reaches the affected
  functions (idna's normalisation, tempfile's xattr calls) was not
  traced; the fix does not depend on it, and the CHANGELOG claims no
  more than "calls none of these crates directly". quinn-udp moved
  although it is never compiled: it is in the lockfile Step 148's check
  reads, and an ignore saying "never compiled" would hold only while
  reqwest's HTTP/3 feature stays off. Once Step 148 lands, its check
  covers the five floors as well; whether `step_149_advisory_floors`
  stays is Step 148's call.

### 5.83 A check built before the question was put, a first Dependabot run a license gate stopped, and a pull request's table that was not the lockfile (Step 148)

- **The check was built before anyone asked whether a check was wanted.**
  Step 148 began as a crate that reads the published advisories of every
  repository behind `Cargo.lock` and decides from their free-text fields
  whether one applies: 2,170 lines, about 700 of them heuristics for those
  fields. Its first run reported seven entries and decided one itself;
  four others needed a reader because the advisory's own fields were
  malformed, two because they concern a feature the rusqlite fork does not
  build. That was the signal, and it was read as more heuristics to write.
  Volker put the question: should a person not look at updates and decide?
  A check that needs heuristics to decide its own hits is a review queue.
  What the existing tools leave open, and the smallest thing that closes
  it, is measured before building, not after. The code was never
  committed, and a dropped approach that never worked leaves no ADR.
- **The measurement that settled it was cheap and came late.** Of the 79
  advisories in the lockfile's repositories, 16 are in neither database;
  eight of those applied to locked versions: openmls's three (the fork,
  Step 142) and five transitive ones, each fixed by a lockfile update
  within the manifests' requirements. A lockfile kept current moves past
  them without anyone knowing the advisory. The numbers took one lookup
  per advisory on top of the sweep phase 1 had already made, and they
  came after the tool. They could have come first.
- **The first run proved the combination and stopped at the gate it should
  stop at.** `lockfile-only`, `dependency-type: all` and one group work
  together for cargo: PR #42 changes `Cargo.lock` alone. `cargo deny`
  failed on it: sqlite-wasm-rs 0.6.2 takes the engine's source from a new
  build dependency, `sqlite3mc-src`, whose license expression names
  `Unlicense`, which `deny.toml` does not allow. A read of the two crates
  behind that: `SQLITE_WASM_RS_SOURCE_DIR` is still honoured, so the
  browser keeps compiling `vendor/sqlite3mc/` (ADR-0022), and the crate's
  amalgamation has the checksums `PROVENANCE.txt` names. "Merges once CI
  is green" is what held; a maintainer's read of 128 moved versions would
  not have looked at a license. Volker: `Unlicense` goes on the allow-list
  of `deny.toml` and `about.toml`; it is permissive, and the list stays
  license-based with no crate exceptions.
- **The license was news only to the gate, and the crate's expression was
  not the whole answer.** The Unlicense is miniz's, and the same expression
  names fastpbkdf2 (CC0-1.0) and Argon2 (CC0-1.0 or Apache-2.0). All three
  stand in `vendor/sqlite3mc/`, byte for byte, since Step 90, while the
  notices and `about.hbs` name MIT and SQLite's public domain alone. A
  sweep of the amalgamation by embedded file found what the expression does
  not name either: sha2 under BSD-3-Clause (Olivier Gay), whose second
  clause asks a binary redistribution to reproduce the notice, and the
  copyright lines of the MIT parts by other holders, AEGIS (Frank Denis)
  and miniz. A vendored C file has no license field for a tool to read, so
  the file is read, once, when it is vendored. Step 150's check of the
  components outside the graph compares versions and would not have found
  this.
- **A pull request's table is not the lockfile.** PR #42's title says 128
  updates, its body 129, and its table lists prost 0.13.5 → 0.14.4, sha2
  0.10.9 → 0.11.0, hkdf, aes and ed25519-dalek 2.2.0 → 3.0.0. None of them
  moved: both versions were locked before and after. The lockfile diff
  says 128 versions out, 128 in; eight of the new ones start a new SemVer
  line because a dependency's own update asks for it (base64 0.23,
  fixedbitset 0.5, hashbrown 0.17, itertools 0.13 and 0.14, petgraph 0.7,
  shlex 2, wit-bindgen 0.57), and `sqlite3mc-src` and `utf_types` are new
  crates. A Dependabot pull request is reviewed from its diff; the same
  lesson as §5.82's count, from another tool's summary.
- **An exception names every source of what it governs, in that source's
  terms.** The CLAUDE.md exception first named only the weekly pull
  request; security updates came in when Volker asked where to switch them
  on. And "within the manifests' requirements" fits cargo, not actions: a
  workflow names a tag, so the first actions pull request (#41) is a major
  bump, `actions/checkout` 4 → 7, green on CI. Volker: action updates of
  any size fall under the exception, and its wording says so.
- **What was left.** `license/cla` stays pending for `dependabot[bot]`,
  the question the plan left to the first run, and blocks both pull
  requests. Every cargo pull request needs the notices by hand until Step
  150 checks them. §5.82 left `step_149_advisory_floors` to this step's
  check; the check is gone, so the pin test stays.

### 5.84 A check proved on one host, a plan's definition CI refuted twice, and a README command that installed nothing (Step 150)

- **The gate was green on the Mac, and CI found three defects it could not
  see.** `cargo install cargo-about` without `--features cli` installs no
  binary at 0.9.2, and cargo still reports success. CI sets
  `CARGO_TERM_COLOR=always`, which colors `cargo tree`'s output, so `MIT OR
  Apache-2.0 (*)` stopped reading as a license until the test passed
  `--color never`. And `errno` and `linux-raw-sys` changed sides between a
  Mac and Linux. A check that reads its build environment is not proven by
  the machine it was written on: the run on a second host is part of proving
  it. Two of the three could have been found here, by a fresh install of the
  pinned version and a test run with CI's environment; the third needs
  another host. Together they took two fix-ups and three CI runs.
- **The plan's definition was the defect, and the first fix stopped at the
  symptom.** The plan and the approved red tests read the markers against
  graphs with build dependencies. `cargo tree --target` resolves a build
  dependency for the host, whatever the target, so those graphs differ per
  host. The first fix took the build edges out, from what the log named, and
  CI refuted it: a proc-macro's dependencies are resolved for the host too,
  `uniffi_macros` → `uniffi_meta` → `uniffi_pipeline` → `tempfile` →
  `rustix` → `errno`. `-e normal,no-proc-macro` holds on both hosts. Asking
  which edges cargo resolves for the host, instead of which edge these two
  crates came through, would have saved the round.
- **The narrower rule has a price.** A crate in no artifact graph may carry
  any marker, since no graph contradicts it. Of the markers this step
  corrected, the graphs hold `errno`, `rustix` and `unicode-ident`; `shlex`
  1.3.0, the `hax-lib` crates and `pkg-config` are in neither graph, so what
  they carry came from the first rule and nothing checks it. The notices'
  header says so: such a marker says at most which build uses the crate.
  Volker kept the rule at the merge; the crate list still counts build
  dependencies and proc-macros.
- **A README command had installed nothing.** README told a reader to run
  `cargo install --locked cargo-about`, which installs no binary at 0.9.2,
  and `cargo about generate about.hbs`, which read another graph than the
  notices. A documented command nobody reruns stays wrong without a sign; the
  new workflow took the same form and was the first clean machine to run it.
  `ci_and_the_readme_regenerate_the_report_the_same_way` now holds both to
  one form.
- **The files' claims about themselves were what failed first.** The notices
  said the report came "from the same graph"; it listed 13 crate versions no
  artifact holds. They said a section names its choice of licenses; the
  largest one did not. Neither was a matter of a version moving. Both stood
  in the text from the day the files were written, because nothing compared
  a sentence with what it describes.
- **What was left.** `licenses.yml` is no required check (Volker), so a red
  run warns and blocks nothing. A cargo Dependabot pull request stays red
  until the notices follow, by design, and §5.83's `license/cla` question is
  still open.

### 5.85 A pin that read a list as text, an assumption a green test exposed, and one fix written three times (Step 130c)

- **The browser suite caught what the gate and a pin passed.** An edit to
  `scripts/wasm-test.sh` ran two names together:
  `step_130c_browser_null_viewsindexeddb_keystore`. Neither suite would have
  run, and `indexeddb_keystore` had run until then. The five were green, the
  wasm32 lines were green, and the pin written for exactly this,
  `contains("step_130c_browser_null_views")`, was green too: the joined word
  contains the name. Only running the whole suite here showed it. A pin on a
  list reads the list's entries, not its text. It now compares whole words,
  and it was seen red against the defect before the fix.
- **A test that should have been red and was not found a wrong assumption.**
  The plan's first D3 added `skip_serializing_if` to `RecoveryStateView`, so
  the pin reading every optional field was to stay red until then. It was
  green. Either the parser found nothing or the assumption was wrong, and one
  look told: the parser found 28 fields, and the attribute was already there.
  The listing it was missing from had been cut by a `head -20` above that
  line. A truncated listing is not a negative result. The same draft's counts
  were off too (21 sites, 12 views), corrected by counting, as in §5.82.
- **A check green from the start needs its own proof.** The types were right,
  so this step's change could never show
  `every_optional_view_field_is_declared_nullable` red. A small input with a
  wrong type and a view without a row shows it names both, as Step 150's small
  inputs do.
- **One fix had been written three times.** §85 said one helper and a sweep.
  Steps 130b and 138 each wrote `serialize_missing_as_null` for their own
  view, Step 139 borrowed Step 138's, and each pinned its own view while the
  older ones stayed as they were. The sweep came to 20 mechanical lines, and
  it needs a breaking release only because the values had shipped against
  their types since the first browser build.
- **What a fixture cannot say.** The views are private to their modules and
  the browser suite has no logged-in client, so the browser test crosses a
  fixture of the same shapes and a source pin holds that every view uses the
  serializer. No test sees a real `messages()` row as a JS value. The
  embedder's integration is the last check, one more reason v0.3.0 ships this
  alone.
- **A red check that said nothing about the code.** The secret and
  vulnerability scan failed twice within ten minutes, on PR #52 and on its
  merge commit, on `curl: (22) … 504`: the job fetches Trivy from GitHub's
  release host without a retry and stopped before any scan ran. A re-run of
  the job went green both times. The log is read before a red is called a
  code failure, or a flake.
- **A release was the first live run over 130 moved versions.** PRs #46 and
  #50 landed without a smoke, as the Dependabot exception allows, and CHANGELOG's
  release process names none either. v0.2.1 was smoked because that seemed
  owed, 24/24. Nothing yet requires it.
- **What was left.** The browser surface has two forms now by decision: `null`
  in views, `undefined` in the getters, the tabs' `homeId` and `cookieLabel`
  and a thrown error's details, each as its type declares.

### 5.86 A documented consumer nobody had checked, a plan that read less than the code, and guards proved by injected defects (Step 143)

- **A module the docs called consumed had no consumer.** A question about
  something else, whether Kupferdraht uses gobley at all, led to looking.
  `docs/bindings.md` and the README said natrium-core consumes `bindings/kmp`
  through a composite build. natrium's `main` and `v2` wrap Kalium and name
  Kupferdraht in no build file, and a search over the two owners finds the
  module's coordinates only here. CI built no Gradle, ORT excluded it, Dependabot
  watches cargo and the actions. Step 150's check held its plugin versions exact
  in the notices, so a check kept a module's attribution honest without anyone
  asking whether the module was used. The claim was true when written and nothing
  re-read it. A consumer named in a doc is a claim like a version, and the only
  check of it is reading the consumer. Volker removed the module (NG-27), as in
  §5.83: a person's question settled what the tooling kept going.
- **The plan read less than the code.** It placed the team fetch in `authenticate`
  and `finalize_sso` alike, and said `proxy.js` would not change. `finalize_into_client`
  is the one path both login kinds end in, so one call does it and an abandoned
  login makes no request; `ClientProxy` defines each getter by hand, as Step 125's
  own pin says. Reading the code before the red tests made both corrections free,
  and the second reached Volker with the tests rather than after them.
- **The phase-1 probe was the cheapest part.** One script against the local stack
  answered what the Swagger leaves open: a plain member reads the own team, another
  team is indistinguishable from an unknown one. It took less than the plan's
  branch for the other answer would have.
- **Guards were proved by injected defects, and one had to be rewritten first.**
  Three tests could only be green before there was a fetch to guard, so §5.85's
  lesson applied at once. Removing `path_segment`, the empty check and the
  lowercase each failed exactly the matching test. Before that, reading the first
  draft found a guard that could not fail: `../../self` is folded by the URL
  parser to `/v14/self`, past the mock counting `/teams/`. `a/b` keeps its path.
- **A live check of the CLI lines was the end-to-end test.** No test sees the value
  on a real backend, and the browser suite has no logged-in client. The smoke
  compared the `team:` lines of an owner and a plain member with the team settings.
- **What was left.** CI builds no Kotlin or Swift binding, and this Mac has no JDK,
  so the FFI record's growth was compiled in Rust and not through a generated
  binding; their tests do not construct `Account`. The personal account's answer
  was not observed: the stack's brig answers `500` to creating one. A failed name
  fetch stays empty until the next login, by decision. ADR-0007,
  `reference/README.md` and comments in `bindings/android`, `bindings/kotlin` and
  `bindings/swift` still name natrium as a consumer.

### 5.87 A scratch build that replaced the plan's crate, "anew" tested by the wrong property, and a fixture that was no phone's photo (Step 144)

- **Two scratch builds replaced the plan's dependency.** The plan named `image` 0.25.
  The same rewrite built both ways and measured in Firefox gave 23 crates and 277 697
  lines against 18 and 87 025, and showed what no reading of the feature list had:
  `image` turns on the JPEG decoder's SIMD natively, with no switch. For a step whose
  whole point is a smaller attack surface, that decided it, at the price of about 200
  lines of own code and `IJG` on the allow-list.
- **The plan read less than the code again (§5.86).** Reading the code before the red
  tests produced five deviations, all of which reached Volker with the tests: where
  the own keys live, a default on `Store`, the fallback between sizes, a polyglot JPEG,
  two keys on the FFI record. One slipped through to implementation: the plan said
  `Response::chunk` exists on both targets, and the browser's response has none. So
  the browser checks the declared length first and the read length after, and a store
  that lies about its length costs one buffered body.
- **"Written anew" was first tested by the wrong property.** The browser test asserted
  that the output differs from the input. A PNG from the same encoder comes out byte
  for byte the same, which is no failure: the promise is that nothing foreign comes
  along, not that bytes change. The five checks were green and only `wasm-test.sh`
  caught it, since that loop existed only there. The replacement puts a `tEXt` chunk
  and trailing data on a PNG and looks for them in the output. A security property is
  worth stating as what must be absent; "different" passes for an encoder that copies
  a crafted file with one byte flipped.
- **The smoke's first failure was the fixture, and it left a fact behind.** Rotation
  failed live while the tests were green: `sips` writes an Exif segment of its own, the
  fixture added one in front of it, and the decoder keeps the last. The fixture was
  wrong and the code was right. It still showed that with two segments Kupferdraht
  reads the last while some viewers read the first, which at worst shows a crafted
  image skewed. The phone's photo announced for the smoke was in the end a built one:
  it proves the path and the corner pixels, not a real camera's Exif. A fixture is a
  claim about what the world sends, and this one was checked only once it failed.
- **A lint's first fix moved it.** `type_complexity` on a test table was answered by
  reshaping the tuple, the green test run did not re-check clippy, and the full gate
  went red on it. Naming the types was the fix. Running clippy after a lint fix is
  cheaper than one gate cycle.
- **What was left.** The browser's download has not run against a backend: the browser
  suite has no logged-in client, so `fetch` following the `302` to the asset store with
  CORS is first exercised by the embedder. CI builds no Kotlin or Swift binding, and
  this Mac has no JDK, so the grown records were compiled in Rust only. A decoder panic
  ends the wasm instance in the browser (THREAT_MODEL L7). HEIC, an iPhone camera's
  default format, is refused with `InvalidInput`; the docs name the four accepted
  formats but not this case. An avatar changed on another device of
  the account shows at the next login, a member's with the next room refresh. Replaced
  avatars stay on the server, as with Wire's clients.

### 5.88 A clock the plan assumed, a test that received nothing, and a build that kept the defect (Step 145)

- **The plan assumed a clock the timeline does not have.** It put the event's `time` into
  `sent_at_ms`. Reading the inbound path before the red tests showed that a message's
  `sent_at_ms` is its receive time and no row carries the server's. Written as planned,
  a catch-up drain would have put every item before the messages it arrived between, and
  `mark_as_read` on an item with a server clock ahead would have set the marker past the
  next message, which would then never count as unread. All of it invisible on a healthy
  dev stack with one clock. Same reading, same result for "live diffs": the browser has
  none, and its documented signal already fits.
- **A derived id is a public id.** Hashing the event's content makes redelivery safe, and
  it also means anyone who saw the event can compute the id. ADR-0028 lets a row's sender
  edit or delete it, so the actor could have rewritten "Bob removed Carol" on everyone's
  timeline. The plan had only refused it on send. A new way of making ids needs the
  question of who else can make one.
- **An injected defect found a test that proved nothing.** With both receive guards off,
  the test of them stayed green: a helper had mounted an empty page for the same cursor,
  httpmock answers with the first match, and the edits never arrived. Such a test is red
  before the feature for the wrong reason (no item yet) and green after it for the wrong
  reason (nothing delivered), so §5.85's and §5.86's practice caught what no red run could.
  A test of "has no effect" needs a check that the input arrived and a control on which
  it does have one. It now has both, and `the_same_event_twice` checks its cursor too.
- **A restored source left the defect in the build.** The defect loop saved a copy and
  moved it back, which keeps the older mtime, so cargo saw nothing to rebuild and the last
  defect stayed compiled. A green-again test failed once and looked flaky; a `touch` ended
  it. After an injected defect, restore with a fresh mtime and rebuild before believing
  either colour.
- **The smoke's cut line hid a false statement.** `mark-read` on an item printed `reason:
  WIRE_RECEIPT_MODE = Off`. The check only looked for no error, and the detail was cut at
  90 characters; the word "skipped" at the end of that cut led to the line. A check of a
  CLI's output should name the words that must be there.
- **wasm-only code again passed the five** (§5.87's lint, CLAUDE.md's warning): an unnamed
  tuple in the projection, red only on the wasm clippy line. Naming it was the fix the
  last section already wrote down, and it should have been the first draft.
- **A red run in a screenshot was another repository's.** Volker's "some checks were not
  successful" was `reklov/kupferdraht`, 30 October. I first guessed at a skipped job on
  the wrong repository, then searched by job names, and the durations settled it. Asking
  for the link would have been quicker. The repository is archived now, as planned.
- **What was left.** The browser's projection and pull have not run against a backend,
  like the avatars of §5.87. The Kotlin and Swift bindings were generated and read, not
  compiled. A `Confirmation` naming an item still lands in its `read_by`, harmless and
  shown by nobody. A rename to the same name is a second item on this stack. A direct room
  starts with an `Added` naming both. Inbound messages show their receive time, so a device
  back from offline shows everything at the sync's time: not this step's, and the reason
  an item cannot do better.

### 5.89 A counterpart that checks, a script that matched return types, and bindings built for the first time (Step 151)

- **The client that checks found what the one that shows hid.** Wire's webapp keeps a
  reply's `quotedMessageSha256` and only reports it; Kalium sets `isVerified` from it and
  a mismatch costs the quote its preview. Against a real Kalium client (Natrium) on the
  dev backend, before the fix: the preview `null`, the hashed times 67 s apart; after it:
  17 of 17. The webapp alone would have passed. An interop test belongs against the
  client that verifies.
- **A mechanical edit across files matched return types.** The script that added a field
  to every struct literal also hit `-> TimelineEventRecord {` in signatures and broke the
  files; `git checkout -- .` and a stricter match fixed it. A pattern for expressions
  must not be able to match a type, and a compile after each pass shows it at once.
- **A stored copy kept the old meaning.** The idempotency key's row kept the device's send
  time after `sent_at_ms` became the backend's; `mark_send_outcome` now updates
  `send_keys` too. Tests that assumed `expires_at = sent_at + ttl` moved to the arrival
  time, which a TTL counts from. Changing what a field means needs every place it is
  copied to, not only where it is set.
- **Bindings no CI builds had rotted.** With a JDK on this Mac the Kotlin bindings built
  for the first time: green after two stale lines from earlier steps. The same lines in
  the Swift test were corrected without Xcode, and passed `swift test` (5 of 5, macOS
  slice) once Xcode was on the Mac, on 2026-11-10.
- **The harness, not the protocol, cost the time.** Natrium's CLI never exits on its own,
  its socket URL needs `wss://`, the dev backend rate-limits logins (`429`, so tokens are
  reused), and a conversation is found only after a sync. Each is now in the harness.
- **What was left.** Old rows keep their receive time: the backend's was never stored.
  The browser's path has not run against a backend.

### 5.90 A count of every room, a test of mine that held for any room, and the comparison where the list is replaced (Step 146)

- **My own test of Step 145 proved nothing.** `rooms_updated` was the number of all rooms
  on every pass and `0` on a push tick. I had pinned `rooms_updated > 0` for a pass with a
  room event and told the embedder that no new signal was needed; both held for any pass.
  The `sven2` session found it from the embedder's side. §5.88 had just written down that
  a test of an effect needs a control without it; this one had none.
- **The plan compared at the wrong place.** It compared the room list only at a stale
  refresh. Comparing wherever the list is replaced names the client's own calls at the
  next pass whether or not the backend echoes them, so other tabs learn of them, and a
  resumed device compares with its stored rooms. The deviation was found by reading where
  the list changes, not where the plan said it does.
- **A name checked for its owner.** Before `changedRooms` replaced the count, Volker asked
  whether it collides with a Wire name; Wire's public repositories and Natrium had no hit.
- **wasm-only code once more.** The push helper was dead in the wasm build; only the wasm
  check said so (§5.87, §5.88).
- **A commit script listed a path that a `git mv` had removed.** The commit failed and
  Volker ran it twice. A script's file list comes from `git status` at writing time.
- **What was left.** The flaky `sync::sender` log test (tracing's interest cache) and a
  CI-only timeout in `step_94_leader_tab`, both met again at the 0.5.0 release.

### 5.91 A promise no test drove, pins of the old shape, and a smoke the stack could not do as asked (Step 152)

- **The docs promised what only one path did.** After the gate was green I saw that under
  `kupferdraht-tabs` a proxy's getters would not follow `setDisplayName`, `setHandle`,
  `uploadAvatar` and `removeAvatar`, while the text I had just written said they do. The
  tab test drove `refreshAccount` only. The four now answer the getters too, and a test
  renames through a tab. A sentence that claims behaviour needs the path it names driven.
- **Pins of the old shape were red only in the full gate.** Step 130a's README table and
  Step 144's `METHODS` rows asserted the old entries; each failed one full gate run. Before
  changing a table, grep the tests for its rows.
- **My red test asked for words I then did not write.** The CHANGELOG pin wanted
  `` `Client::refresh_account` ``; I wrote it with `()`. A pin of prose is cheapest when
  the prose is written from it.
- **The stack could not rename a team.** wire-server-rs answers `PUT /teams/{tid}` with
  `405`; the smoke renamed the throwaway team in galley's table and read it over
  `GET /teams/{tid}` as a plain member, which is the path under test. The dev backend and
  its password were not needed.
- **What was left.** Other tabs, and a proxy reopened after a leader change, keep their
  snapshot until they call `refreshAccount` themselves (approved). A changed team icon was
  not smoked. No test races a refresh against a profile call (approved: `account_gate`
  serialises request, row and swap).

### 5.92 A pool the tests emptied, a filter that made it certain, and a cold build I waited on (Step 147)

- **The tests waited for each other for good.** httpmock lends servers from a pool of 25
  per test binary (`HTTPMOCK_MAX_SERVERS`). The recovery tests took three each, one by one,
  and mine up to six; a run filtered to `recovery` put fourteen of them on the threads at
  once, each holding two and waiting for a third. The first such run sat at 0 % CPU for
  hours before I looked; alone, a test passed in 0.6 s. The token exchange, the slot query
  and the PIN service now share one mock server (their paths differ), and the new tests
  hold at most two. `recovery_tests.rs` had warned of exactly this in a comment. A test
  run that prints nothing for minutes is read at once, not waited on.
- **A cold worktree cost more than it saved.** I put the red tests in a fresh worktree so
  the 152 gate could run undisturbed; its first build had no cache and was still going
  when 152 was committed. Moving the change into the main checkout, on the new commit,
  was quicker. A worktree is cheap for docs, not for a first `cargo test`.
- **The several-faults case was right already.** The plan said `recover` would report a
  file with several faults by its first local one after the change; it already did, since
  the slot only supplied the device id and the header's checks ran in order. What changed
  was only that no request comes before the local verdicts. The red test showed it: it
  failed on its request count, not its reason.
- **What was left.** The check has not run against a real PIN service and storage server,
  and no browser test calls it: the native tests drive it through mocks, and the wasm32
  check, clippy and the tab parity pins hold its binding.

### 5.93 A recipe that loaded what it meant to spare, names that collided, an order I assumed, and the CI-only timeout again (Step 157)

- **My own recipe undid the design it documented.** The first README snippet for the
  wasm version called `await init()` at the top of the worker script, so every tab
  would have loaded the wasm — the thin tabs the module exists to keep light. Found
  while writing the docs, after the tests were green: the option now also takes a
  function the worker calls after `load`, and only a tab about to lead reads it. A
  snippet in the docs is code; read it against the design like code.
- **Two names collided in the red phase.** The browser test's `extern` scenario
  functions had the test functions' names; the wasm build refused them, which no
  native check sees. They carry `_scenario` now, as the older ones differ by name.
- **I assumed an order the runner does not give.** refinery's `get_migrations()` is not
  sorted by version, so "the second to last" was some other migration and the
  migrate-forward test failed for the wrong reason. Sorting fixed it; a red test that
  should be green is read before it is believed.
- **A namespace import kept the red run honest.** Importing the not-yet-existing
  `KUPFERDRAHT_VERSION` by name would have failed the whole driver module and turned
  every tab scenario red; `import * as protocol` let only the new ones fail. And every
  call to a silent fake leader got a timeout, so a red run could not hang.
- **The refusal already existed, unnamed.** refinery refused a newer or divergent
  database since the first migration; the gap was that nobody could tell it from any
  other storage error, and an old tab retried it every few seconds (15 times in 1.5 s
  in the suite). Reading the runner before designing saved a migration guard of our own.
- **The CI-only "timeout waiting for leader-changed" came back** in a new scenario,
  green on a rerun, as on PR #66. Twice is a pattern, not luck: a suspected cause is a
  closed leader's late announcement with a higher epoch holding a fresh tab, unmeasured.
  It wants a step of its own, not a third rerun.

### 5.94 An error behind two wrappers, a fallback that hid the socket, and a smoke script that lost lines (Step 156)

- **The refusal sat two `io::Error`s deep.** `io::Error::source()` skips the error an
  `io::Error` carries, and hyper wraps one `io::Error` in another before rustls'
  `InvalidCertificate`. My first walk looked one level in, and the red test kept
  saying `Network`. Printing the chain level by level showed the nesting; the walk now
  descends into every carried error. A test that stays red after the implementation
  is evidence, not noise.
- **A message that arrived proved nothing about the socket.** When the push connect
  fails, the sync drains without a socket and still delivers; "the message arrived"
  would have been green with the WebSocket refused. The smoke now demands the debug
  line `push: connected to` and fails on `connect failed`. A path with a silent
  fallback needs a positive signal in its smoke.
- **My smoke script lost lines, not the code.** Polling a pipe with `select` and then
  `readline` misses lines already in Python's buffer, so the first run reported the
  socket as not open while it was. A reader thread into a queue fixed it. A red smoke
  check is read against the script before the code.
- **Moving the builder's server out first broke four paths.** `self.server.ok_or_else`
  moves before `self.trust()` borrows; reading the anchors first in each entry point
  fixed it. And the native `HttpClient::new` became browser- and test-only, since
  every native client is now built `with_trust`.
- **The wasm clippy found what no native check compiles.** The browser's `from_pem`
  always returned `Ok`, and pedantic clippy refused the needless `Result` only on
  wasm32. It now checks, as natively, that the text holds a certificate, so `build`
  refuses the same input on every platform. The gate's wasm lines earned their keep
  again (CLAUDE.md, "Warnings are Errors").
- **Left as decided:** the anchors hold for every connection of the app, not one
  server; no pinning (THREAT_MODEL A4); the Kotlin and Swift constructor is generated
  and built, not called by a test of its own. The wire-server-rs side drops its CLI
  build trick in its own session.

### 5.95 Two flakes measured: one fixed by a process of its own, one put where it lives (Step 158)

- **Measure, then choose.** The sender's capture failed 28 of 400 local runs. Reading
  tracing-core 0.1.36 explained it: while only one dispatcher is registered, another
  thread settles a callsite's interest with its own default — none. Three candidates
  were measured, not argued: rebuilding the interest cache 3 of 400, a second live
  dispatcher 0, a process of its own 0. The last is deterministic by construction and
  §5.63's rule again; Volker chose it.
- **My suspicion was refuted by the measurement.** I expected a dead leader's late
  message with a higher epoch; the timeout's report showed none. Load did not
  reproduce the flake locally (35 of 35), and CI was not slower than this Mac, so the
  numbers had to come from CI itself. Of two hits, one was a worker that never started
  under the test runner, the other an event the scenario never heard — neither in the
  election. The earlier reading of a "cascade" as leftover state was the runner's total
  timeout.
- **A report beats a guess.** A timeout that says "timeout waiting for leader-changed"
  cost three retrospectives; one that names the tab's state, its dispatched events, the
  lease and the sightings settled the question in two runs.
- **My own slips.** The first local loop passed `-q` through to the wasm runner and
  measured nothing for five runs; the measurement script looked for a `lib` artifact
  where the crate is `cdylib`, `staticlib` and `rlib`; a commit script again listed a
  path a `git mv` had moved (§5.90); and a 150-run CI loop with a 90-minute ceiling was
  more than Volker wanted — CI measurements stay small, with runs, duration and hit
  probability named first.
- **A test that was green from the start.** The timeout report was built during the
  approved measurement, so its test passed at once; run against `main`'s driver it
  failed, which is what shows it tests something.


### 5.96 A bound that needed a census, a value I first misattributed, and a stack that never compressed (Step 159)

- **A scan made the bound complete.** The plan named three read helpers and "a dozen"
  direct reads; the pin test that looks for every awaited `.json()`, `.text()` or
  `.bytes()` on a response found 23, five of them outside the Wire layer (the PIN
  service, the token exchange, the storage server's slot query). Routing them through
  one module was mechanical once the list was exact; the PIN service and the slot
  query were in no list of the plan.
- **The census also found what is no answer.** The browser's whole-asset download
  reads an encrypted file into memory; a 16 MiB bound there would have broken large
  attachments. It stays outside, named as the pin test's one exception, and its own
  missing bound is in `THREAT_MODEL.md` 0.16 — a gap this step surfaced, not one it
  closes.
- **A number needs its source.** 16 MiB came as "Wire's standard"; it is
  `wire-server-rs`'s bound on a decoded request body, which notes itself as unlike
  Wire, whose services set none. The value still fits an answer (100 events a page),
  so it stayed; the plan names where it comes from.
- **The smoke could not show the feature.** The local stack answered `conversations/list`
  with 3,418 bytes before and after: its nginz quotes the `gzip_types` list, as
  wire-server's docker-compose stacks do, and so compresses no JSON (observations
  §103). Comparing nginz's access log across two smoke runs found it; a green smoke
  alone would have been read as "gzip works live". The gzip path is shown by the unit
  tests; live it is not yet.
- **My own slips.** A first red run filtered the pin test out with the lib filter and
  reported it as passing nothing; two red tests dumped 16 MiB into the log on failure
  until their `Ok` was mapped to its length; and the observation I wrote at the
  commission said the docker-compose stacks "carry the same block" before anyone had
  checked that the block works there.

### 5.97 A checksum file written on the wrong machine, an element I guessed, and a script that knew one OS (Step 153)

- **A warm cache writes an incomplete checksum file.** Gradle's
  `--write-verification-metadata` on this Mac, whose Gradle cache already held the Kotlin
  plugin's graph, left out one POM (`kotlinx-coroutines-bom` 1.6.4) that a fresh resolution
  fetches. A run in a Linux JDK container from an empty cache, as the runner starts, failed
  verification on exactly that file; regenerating there added it. Write such a file where
  the consumer of it runs, from nothing.
- **I guessed an element name.** The red pin asked for `<verify-checksums>`; Gradle writes
  `<verify-metadata>` and checks checksums whenever entries exist. The guessed component
  name (`kotlinx-coroutines-core-jvm`) was right, the element was not; I fixed the pin
  after approval and said so. A pin on a generated file is written after reading one.
- **`build-jvm.sh` knew macOS only.** A JVM binding that had never run on Linux needed the
  library's name and JNA's folder per OS before CI could build it.
- **The red path cost no CI run.** A broken Kotlin assertion failed `./gradlew test`
  locally; the job's verdict is that command's, so the pull request only has to be green.

### 5.98 A browser bound one feature flag away, a decrypt that held three copies, and a plan line the design overtook (Step 160)

- **"No chunk reader in the browser" was a feature flag.** Step 159 accepted a check after
  the read as the browser's weaker bound, because reqwest's wasm response has no
  `chunk()`. Its `bytes_stream()` exists on wasm behind `stream`, over the `fetch` body's
  `ReadableStream`, and `wasm-streams` was already in the lockfile. One loop now serves
  both targets, and the 16 MiB bound holds in the browser before the read, not after it.
  A platform that "cannot" is worth one look at its features before a weaker guarantee
  is written down.
- **The browser's decrypt held the asset three times.** `decrypt_bytes` copied the
  ciphertext through a `Cursor` into `stream_decrypt`'s buffer and wrote the plaintext
  into a third: download, copy and plaintext side by side. Decrypting in the downloaded
  buffer leaves one; the core (`decrypt_in_place`) serves the file path as well. It came
  up only because Volker asked whether the 100 MiB ceiling could be lower.
- **The plan's pin-test line was overtaken by the design.** The plan kept
  `download_asset_bytes` as the pin test's one exception; once the browser reads in
  chunks, the asset reads through `read_bounded` with its own bound and the exception
  went. Said at the approval and recorded in the plan's phase-1 decisions.
- **A stub on a shared path reddened tests outside the step.** `max_ciphertext_len` as
  `todo!()` sat on the consumer's download path, so Step 141's three tests panicked in
  the red run beside the step's own. Said at the approval; a stub that every download
  passes reads less cleanly than one only the new tests reach.

### 5.99 Two premises of the plan were wrong, a guard was missing, and "why" split the step (Step 134)

- **`secure_delete` was on all along.** The plan said it was set nowhere; it was not set
  in our code, but SQLite3MC switches it on for every encrypted database. A red test that
  came out green showed it; reading the amalgamation explained it. A test meant to be red
  that passes is a finding, not a nuisance.
- **"Only a `VACUUM` rewrites old pages" was wrong too.** SQLite3MC's rekey rewrites every
  page, free ones included, in one transaction. Reading the engine's source settled both
  before anything was designed on them.
- **The plan's guard had a hole.** It counted on ADR-0024's account lock against another
  process, but that lock guards two short sections only; another process may have the
  database open. An exclusive SQLite lock detects it, measured.
- **Volker asked why the step was needed,** and the answer split it: the deleted-content
  guarantee is concrete and cheap, the key rotation narrow and the largest part. The
  rotation is parked as Step 161 with phase 1's findings, not dropped.
- **A source pin of another step failed on CI.** Step 113's pin scans every
  `journal_mode` line for a `#[cfg(not(target_arch = "wasm32"))]` within three lines;
  my helper was native-only as a whole, its attribute five lines up. My local gate ran
  the tests of the files I touched, not the pins that read the whole source tree. The
  WAL pragma went back under its call sites' attribute; before a commit that moves a
  pinned pattern, the source-scanning pins run too.

### 5.100 Three residuals checked against the code, and a rule only a tool keeps (Step 136)

- **A residual is a claim about the code; read the code before building on it.** The
  lock-poison recovery assumed a panic under a cache lock was possible; the handlers run
  outside the locks and nothing under them panics. The payload caps assumed an unbounded
  field; Wire bounds every message. Both closed as non-goals in an afternoon instead of
  built in a step.
- **The plan's list was a sample, not the debt.** Seven functions were named; 74 were
  over 40 lines and 13 over the 60-line ceiling by clippy's count. Splitting seven would
  have left the picture as it was.
- **"Split when touched" did not hold — I broke it myself** (Step 156 grew `login` to 60).
  A rule a tool enforces holds; clippy's `too_many_lines`, already denied through
  `clippy::pedantic`, only needed its ceiling lowered to 60.
- **Cargo caches clippy's results across a `clippy.toml` change.** The first run with the
  new ceiling reported nothing; touching a source file made clippy look again.


### 5.101 A delete reaches every copy, the handed-out ones too (Step 84)

- **Follow the data to every holder, not only to its row.** The plan named the row and
  the cache file. Phase 1 found two more holders: the `AssetSummary` the app already
  holds carries the key and the locator in memory, so after the delete it fetched the
  file again, cached it anew and returned the plaintext. A delete that only cleans up
  at rest leaves a working handle. The fix is a check at the point of use (the download
  asks for the row first), not a cleanup.
- **Leaks hide on the failure paths.** The staged ciphertext was moved into the cache on
  success only; every failed upload left a full encrypted copy behind, unnoticed since
  Step 11. A guard that removes the staged copy on every exit (`Drop`) covers the
  failure, the cancellation and the store-less client at once.
- **A fix for new data needs a migration for the old.** Files deleted before the fix
  kept their key; V36 forgets their rows, and the start's sweep their copies. Without it
  the fix would have applied from the release on only.
- **One sweep at the start replaced a public API.** With the deletes, the failed upload
  and the cleared history handled at their source, what is left is Kupferdraht's own
  state the app knows nothing about; removing it at `register_device` / `resume` needed
  no new symbol, no CLI verb and no timer.
- **Only the manager persists a session for `resume`.** A test that logs in through
  `ClientBuilder` and resumes finds "no persisted session"; `Kupferdraht::login` /
  `resume` is the path an app takes and the one such a test needs.

### 5.102 A flow nobody could run had rotted three ways, and a mock proved only what we sent (Step 162)

- **An untested flow is not a working flow.** SSO had shipped in Step 17 with every
  test green, and it had never worked against Wire: the CLI's redirect scheme was
  refused, the cookie never travelled in the redirect, and the browser's
  `initiateSso` failed on its own empty WebSocket URL. All three were invisible
  without an identity provider. Once the reference machine had Keycloak, one live run
  found them in minutes. A surface that cannot be smoked belongs in `open.md`'s gap
  list *and* in the release notes' caveats, not only in an ADR's "Negative".
- **A mock built from our own request proves our request, not the backend's
  contract.** `update_email` had sent only the bearer since Step 22; Wire's
  `/access/self/email` wants the `zuid` cookie too. The httpmock test matched what
  Kupferdraht sent and stayed green for months. The fix came from Wire's route
  definition (`Cookies` beside `Bearer`) and the smoke. For a route whose
  authentication differs from the rest (`/access/*`), the mock should require what
  the route definition requires.
- **Write the red tests after the live check when one is possible.** The first red
  tests assumed a cookie value of `test` and a `/self` with `email` and `handle`. Live,
  the value holds `=` and `.`, and an SSO user has neither field until the address is
  confirmed. The tests were corrected before green, but only because Volker asked
  whether they matched what the server really sends.
- **Measure a limit where the other side measures it.** spar counts 140 bytes after it
  re-serializes the URL, `$` as `%24`; counting the URL as written would have let up
  to two bytes too many through. The source said so in one line (`serializeURIRef'`).
- **Semantics decide a CLI's shape.** `typing --stop` in a fresh process could never
  send, because a stop only follows a start of the same client (matrix-rust-sdk's rule
  too). One command that starts, waits and stops exercises both directions.
- **Tooling:** the persistent gate script changes into the main checkout, so in a
  worktree it gates the wrong tree; a copy that runs in the worktree did the job.
  Editing sources while a background gate or the browser suite compiles makes them
  red for nothing; finish the edits first, then run them.
- **Left open:** an SSO user cannot delete a device through the CLI (`device-delete` and
  `logout --purge-device` want a non-empty password); the smoke left two test devices
  behind. The browser's popup path and a refused login were not run live. ADR-0025,
  ADR-0026 and ADR-0035 still name the old methods where they record past decisions.

### 5.103 Let the server decide what it re-authenticates by (Step 164)

- **A client-side precondition can lock out a whole kind of account.** "The password
  must be non-empty" was right for password accounts and made deleting a device
  impossible for SSO users, who have none. The backend already knows which account
  needs what; an optional password and its answer (`missing-auth`) cover both kinds
  without the library storing or guessing the account's kind — as matrix-rust-sdk's
  `delete_devices(…, auth_data: Option<…>)` leaves it to the server.
- **An empty answer is the natural "none".** The CLI's prompt takes Enter for an
  account without a password; a password user who presses it by mistake gets the
  backend's `missing-auth`, and the CLI says how to give the password.
- **Grep for the old behaviour's tests, not only for its message.** The red phase found
  the pins of the error text, but a unit test that asserted the refusal by its error
  kind (`purge_device_needs_the_password`) only turned up once the implementation ran.
- **"No route to host" to a LAN machine from macOS may be a permission, not the net.**
  The app the session ran in lacked macOS's Local Network permission; every process it
  started, the user's `!` commands included, failed to connect while another app's
  session reached the machine. Ruling out the sandbox did not help; granting the
  permission did.

### 5.104 A rename is not done when it compiles (Steps 163b, 163c)

- **A renamed persisted place keeps its old content where nothing reaches it.**
  Moving the attachment cache from `assets/` to `attachments/` compiled and passed;
  the review asked what still reaches the old directory — neither the start's sweep
  nor a delete for everyone did, so copies of files deleted for everyone would have
  stayed. For every renamed column value, directory or key, ask that question; the
  answer is a migration (V37, V38) or a removal at start.
- **A rename can turn a fixture into a "secret".** `asset-key-130a` stayed under
  gitleaks' entropy threshold, `attachment-key-130a` did not. The scan reads the whole
  history, so a later change of the value does not clear the hit; the allowlist with
  its reason does.
- **Scripts rename identifiers; prose and strings need eyes.** The identifier pass
  with the compiler as the net was safe; the prose pass needed a full review of its
  diff — a byte string it misread flipped strings and code for the rest of a file, and
  "ephemeral" also meant "transient" in places. Wire's names bound by an interface
  (Protobuf fields, `wire::` types) are what the compiler finds; SQL in strings it
  does not.
- **A test filter applies to every target.** `cargo test --test a --test b --lib x`
  filters `a` and `b` by `x` too: they reported 0 tests, and the gate still said
  green. The same slip as 5.92; a target that should run something and ran nothing
  is a failure, not a pass.

### 5.105 A standard's word, a matcher that reads identifiers, and a smoke that passed around a gap (Step 163d)

- **A word Wire uses can be a standard's.** The plan listed `thumbprint` with the
  backend's words to translate and the implementation renamed it to `fingerprint`;
  Volker objected after the fact: it is RFC 7638's JWK Thumbprint, which Wire took
  over, and neither MLS nor openmls name the computation. The rename was reverted, the
  word left the check's list, and the check's doc says so now. Before a rename for
  ADR-0009, grep the openmls fork, RFC 9420 and the RFC the field cites; a term a
  standard owns is the standard's, not the backend's, and stays.
- **The vocabulary check reads identifiers, not prose.** `tokens()` splits a line at
  every character that is not alphanumeric or `_`, and a word's segments must sit in
  one token: `cookie_label` and `cookieLabel` are found, "cookie label" in a doc
  comment or help text is not. The prose pass found such places by eye, and the
  `TEMPORARY` list counts only what the matcher sees. The matcher is the ratchet's whole
  reach; a word written with a space in prose is outside it and stays the reviewer's.
- **A smoke that skips a block passes.** The 163d block ran `profile-set --username`
  only for an account that has a username; both test users on the reference machine had
  none, so the first run said 30 ok, 0 failed with the username path unrun, and the
  skip was one line in the log. The fixture state is the smoke's precondition (the
  users got a username, the second run covered the round trip: 33 ok); a block a smoke
  skips belongs in its RESULT line, not only in the log.
- **A script the next session needs lives in a persistent place.** The session's
  scratchpad goes with the session; the smoke scripts written there were lost twice
  before they moved next to the hand-off notes. Anything a later session, or another
  machine, must run again is written there from the start.

### 5.106 Pins that caught the neighbour, a doc link read as prose, and a disk the suite filled (Step 163e)

- **A pin on a bare substring catches the neighbour it did not mean.** The pin
  `feature_configs(` for the client's accessor also matched the backend layer's
  `fetch_feature_configs(`, a call the step keeps. A pin on a name takes the
  shape of a call or a definition (`.name(`, `fn name(`), not the bare word.
- **Prose read as one token stream gains a false positive: the doc link.**
  `[`Self::room`]` read as prose became "self room". A backticked Rust path is
  code, whose words the code lines already carry, and leaves the prose like
  the endpoint citations before it. Every widening of the matcher's reach
  comes with its exemption and a test for both.
- **Protecting strings keeps SQL safe and hides the pins written as strings.**
  Replacing identifiers outside string literals left the SQL columns and the
  backend's keys untouched — and skipped `"FeatureConfigView"` in a view table
  and `js_name = featureConfigs` in a source pin, which only the full suite
  found. After a scripted rename, grep the tests' string literals for the old
  names before the suite does.
- **A rule file is a doc home of the name it mentions.** 163d renamed
  `cookie_label` and left `rules/0025` saying the name "leaves with Step 163d";
  163e's docs pass found it. Phase 7's map pairs an ADR with its rule when the
  ADR changes; the pair applies as well when a step lands a name an ADR or a
  rule names.
- **A full dev suite needs CI's profile on a small disk.** 160 test binaries
  with debug info plus the incremental cache took 84 GB and filled the 126 GB
  disk; a changed `CARGO_INCREMENTAL` then rebuilt every binary beside the old
  ones and filled it again. `CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0`,
  as `ci.yml` sets them, and `cargo clean -p` before switching a profile.
- **`pkill -f` matches the shell that runs it.** The command line that carried
  the pattern was killed by it; a bracket in the pattern (`cl[i]`) keeps the
  pattern out of its own argv.
- **Identifiers by script and compiler, prose by eyes with the check as the
  oracle.** The identifier pass took minutes with `cargo check` as the net;
  two agents reworded some 350 comment and doc lines against the mapping and
  the check's remaining list, and the review changed none of their wording.
  The check's temporary list stays, empty: a row in it is a conscious
  transition, and the test that pins it empty makes it one.

### 5.107 A fork workspace with two tag sites, a script's line that never ran, and a suite credited with a test it has not got (Step 165)

- **A fork workspace names the tag at more sites than the one its consumer
  reads.** The refinery fork's `refinery_core/Cargo.toml` was moved; its
  `examples/Cargo.toml` names the same rusqlite tag, and cargo resolves the
  workspace as one graph: two tags are two `libsqlite3-sys` with the same
  `links` value, and the check stops. Before a retag, grep the whole fork
  workspace for the old tag; the `links` conflict is the symptom, not the
  cause.
- **A hand-off script runs the lines it carries, not the lines the gate ran.**
  The gate ran `cargo test -p kupferdraht-cli storage_line`; the script said
  `--lib storage_line` on a crate without a library, and `-p refinery_core`
  for a package called `refinery-core`. Both failed on Volker's run, not on
  mine. A script's cargo lines are run once as written before the hand-off,
  or the script is the gate.
- **A sentence that credits a suite with a proof names the test, or it is
  a guess.** Observations §109 said the browser suite opens the 2.5.1
  fixture under 2.7.1; no browser test reads the fixture — the native
  `native_fixture_is_committed_and_readable` does, and the browser suite
  proves the 2.7.1 build on databases of its own. The sentence was written
  from what the suite ought to cover; `grep` for the fixture's path would
  have taken a second. Found while reading the CI log after the green run,
  fixed before the merge.
- **A release three versions behind is read release by release.** 2.7.0's
  changelog names the 2.6.x ChaCha20 counter defect; the 2.7.1 notes do not.
  Had only the newest notes been read, 2.6.x would have looked like an
  ordinary skipped minor. Every intermediate changelog is read when an engine
  moves more than one release.
- **An amalgamation can drop a notice its release notes never mention.** The
  2.7.1 amalgamation embeds libsodium's ChaCha20 and Poly1305 files (since
  2.6.0) under ISC, and reproduces none of libsodium's notice; the only
  header among them is Bernstein's public-domain line. Step 150's duty, the
  file-by-file reading of vendored third-party code, found it; the notices
  now carry the text, and the notices test reads PROVENANCE's
  `embedded-licenses` line so a future release cannot drop a component
  silently.
- **A manifest on tags that do not exist yet blocks every cargo command.**
  Until the three forks were pushed in order, `kupferdraht-core/Cargo.toml`
  named tags cargo could not fetch, and `fmt`, `test` and `metadata` all
  stopped at resolution. The tag diff was parked (`git diff > patch`,
  checkout, run, `git apply`) twice; the lockfile moved only once, after
  the last tag, by `cargo metadata` without `--locked` — eight source lines,
  no version.
- **An upgrade smoke needs the previous binary.** The engine's promise is
  that files written under 2.5.1 open under 2.7.1; the only way to write
  such files on the day is main's CLI, built in a worktree with its own
  target directory (1.2 GB, removed after the run). A kept release binary
  would serve the next engine bump.

### 5.108 A position on a device's clock, a doc pin on a word, and a smoke whose second run met a room that outlived its devices (Step 129a)

- **A position kept on this device's clock cannot travel.** Step 151 made the
  read marker an `arrived_at_ms` on the device's own clock, deliberately, so a
  message delivered late is unread. Step 129a had to carry a position to another
  device, and the only time both devices share is the backend's (`sent_at_ms`,
  what Kalium writes into `LastRead`). The mapping — the latest arrival among
  the room's rows sent by then — went into the store as one query. A design
  that keeps two clocks must say which one leaves the device; the plan's phase 1
  asked exactly that question, and the answer shaped the store before the tests
  were written.
- **A doc pin on a word catches the next entry that uses the word.** Step 138's
  test finds the first CHANGELOG section containing `ReceiptType` and demands
  `BREAKING` in it; the Step 129a entry said "with either `ReceiptType`" under
  `[Unreleased]` and the Step 138 test went red. The entry was reworded ("with
  or without a receipt"). A pin that must survive later entries names the
  change it guards (the sentence, not a type's name), or looks in the release
  section that shipped it.
- **A smoke's second run meets the state its first run left.** The first run
  found the personal room at epoch 0 on wire-ref: the first device established
  it and Added the second through the self-claim, the second absorbed the
  Welcome in `sync` and read the `LastRead`. Both devices were purged at the
  end; the room stayed at its epoch. The second run's first device
  external-joined, nobody Added the second, and every receive check on it
  failed while the sends from it passed (its own read joined it first, Step
  86's inheritance). The script now joins both devices explicitly, and the
  docs say when a device receives positions. A fixture that creates state on a
  shared server is run twice before it is called green.
- **Captures in a static outlive the test that made them.** httpmock reuses
  addresses within a process (§5.13 already), so a `find` over all captures of
  a host returned an earlier test's Welcome and `join_via_welcome` panicked
  three tests deep. The most recent match and a per-test start offset for the
  upload count fixed it; the Step 86 file's `latest_capture` had said so.
- **A reading before the design, by a subagent with pinned revisions, held.**
  The Kalium/proto readings (32, 33) were fetched at pinned commits and
  recorded with permalinks before the rule was fixed; the line anchors are
  ±2 (the raw files carry no numbers), the function names are exact. The
  plan's claim "Wire's clients send and honour `LastRead`" became a cited fact
  before any test depended on it.

### 5.109 A specification written from the code's reading, and two findings that were one question (Step 166)

- **A label the code never switched on was written from memory, and stayed
  wrong for months.** `backend-spec.md` said `404` where Wire answers
  `403 not-connected` for an unknown 1:1 peer, required the team `admin`
  role for a delete that Wire gates by the conversation role, and let a
  `PrivateMessage` commit through in W-2 while §10.2 refused it. None of
  it had broken Kupferdraht, because the client folds every non-2xx into
  `BackendRejected` and switches on four labels only. The correction came
  from the Rust server's golden recordings of the reference server — a
  table of route, case and answer — not from reading code again. A spec's
  error section is written from recorded answers, or it marks the entries
  it has not seen.
- **Two findings that touch one flow are one question.** A-14 (Kupferdraht's
  groups have no team) and A-11 (whether the team delete route checks the
  team) read as independent items; together, decided one way, they would
  have made `delete_room` fail for every room Kupferdraht creates. Asking
  them as one question, with the interplay named, got one decision — both
  as Wire does it — and no code step.

### 5.110 A default the client never read, and a smoke that proved the flip with a second login (Step 167)

- **A backend default about the client, which the client never read, stayed
  wrong for every account.** brig lists `["proteus"]` for a new account and
  Kupferdraht ignored the field, so every Kupferdraht user told Wire's clients
  the opposite of the truth, and the webapp's read-only 1:1 (observations §94)
  had looked like a cipher-suite matter. A field the backend keeps *about* the
  client is read at login and, where it is the client's to say, set.
- **The proof of a state change needs a reader the code under test does not
  own.** The CLI's `protocols:` line after the login shows what the client
  believes; a plain `POST /login` plus `GET /self` beside it showed the
  backend's list before (`["proteus"]`) and after (`["mls"]`) — a second
  device's login reading `["mls"]` without declaring said the same inside
  the code's own vocabulary. Both are in the smoke.
- **A route's shape is read from the server, not the brief.** The per-user
  read is `GET /users/{domain}/{uuid}/supported-protocols`; the unqualified
  form takes the id for a domain. One curl settled it before the spec said
  otherwise.
- **A field added to a pinned surface is found by CI, not by the step's own
  tests.** Four pins of other steps hold the FFI `Account` record's field
  list, the `OwnUserRecord` round trip and the wasm getters' twins in the
  tab proxy; the local gate ran the step's tests and went green, CI's full
  suite went red. Before a field joins a `pub` record or a wasm getter is
  added, `grep` the tests for the type's name and the tab proxy's table —
  the pins say where the surface is written down twice.

### 5.111 A route the clients ask, a refresh that must not fail on it, and a cache-only command that had to go online (Step 168)

- **A route nobody exercised stayed unproven for two servers.** `GET
  /conversations/mls-self` was in the Swagger, in Wire's clients and in
  galley-rs, and Kupferdraht read the self conversation from the list alone
  (Step 86: "not needed"). The server review (Auftrag P) named the gap; the
  route is now the first ask of every rooms refresh, and the smoke reads it
  beside the CLI with a plain GET. A route the reference clients use is
  worth asking even where the list carries the same object: it is the
  contract both sides test.
- **An enrichment must not fail the refresh.** The route's answer replaces
  the list's entry; a `404`, a transport error or an answer of another kind
  leave the list's entry standing and are logged. Server data is never
  asserted (the "another kind of room" case is a warning, not a
  `debug_assert!`), while the merge's own invariant — one personal entry
  after it — is.
- **`sync_once` refreshes only a stale list.** The red test "every refresh
  asks once" first called `sync_once` twice and saw one request: since Step
  118 a second pass skips a fresh list. The test now names the refresh it
  means (`sync_metadata`); the semantics approved did not change, the
  statement did.
- **A cache-only CLI command went online.** `personal-room` was a strict
  local lookup; to say `found: by route` it has to ask the backend, so it
  refreshes first (`sync_metadata`) and its doc says so. Decided in the
  approval, not after.
- **The grep before the field.** After Step 167's lesson, the surfaces this
  step touched were grepped for pins first (FFI `Client`, `cli.md`, the
  matrix, the tab proxy); thirteen pin suites ran green beside the gate, and
  CI found nothing new.

### 5.112 A version joined without a branch: compare first, widen second, print what a check accepts, and regenerate what a tool renders (Step 169)

- **Three sources, one inventory.** The Swagger diff alone overstated (25 of
  49 routes with hits, among them a typing body the v18 document types as a
  string while the code takes the object); wire-server's `Until`/`From`
  boundaries said which hits are version boundaries in the code, and the
  Rust server's paired recordings said what the two versions answer live.
  Only the three together found the one visible difference — meeting
  conversations, hidden under v14, delivered under v18 — that no test under
  v14 could have shown. The inventory is a document of its own
  (`api-v14-v18-differences.md`), the ADR's revision cites it.
- **Decide the exceptions before the code.** Meetings as no room (NG-34), the
  builder pin without an FFI mirror (precedent `permit_http`), the flag on
  `login` alone: three decisions put to Volker with the red tests, each with
  its alternative, approved in one word. Nothing to re-litigate at the gate.
- **An eighth parameter is a struct, not an `#[allow]`.** `LoginPipeline::start`
  took seven arguments; the offer would have been the eighth. The builder's
  settings became `LoginSettings`, and the three `#[allow(too_many_arguments)]`
  the repository already carries stay what they are: debt, not a pattern.
- **A check that accepts two values proves neither.** The smoke's negotiated
  run passed `api_version: (14|18)` and the log did not say which; the smoke
  now prints the version it saw, and the first evidence of "negotiated = 18"
  came from a re-run and a one-login probe. A check names what it expects;
  the log carries what was observed.
- **Dead code hides behind a wasm-only caller.** `select_api_version` kept one
  caller in `remote_resume.rs` (`#[cfg(target_arch = "wasm32")]`); the native
  build flagged it dead the moment the pipeline stopped using it. One
  function with the offer as a parameter replaced it on every target.
- **A cross-repo dependency is part of the hand-over.** The Rust server's
  `run-all.sh` runs the smoke twice with a pin only a Step-169 CLI knows;
  wire-dd named it before the merge: the stack's CLI must be rebuilt from a
  commit that has the flag. The hand-over of the SHA says from which commit.
- **A generated file is regenerated, never rebuilt from a log.** The step's PR
  went red on `cargo deny` for advisories published while it waited, none in
  its code; the fix went on a chore branch, as the `url` update had, and its
  license report was edited by hand because `cargo-about` was not on the
  machine. CI's regeneration then differed twice: by one copyright line, and,
  once that line was taken from the CI log, by the 667 CRLF line endings four
  crates' license texts carry and a log does not. Two fix-ups for a file one
  command renders: the tool belongs on every machine a lockfile changes on,
  and a diff read from a log is text, not bytes.
- **A local `cargo deny` is as fresh as its registry index.** Before an update
  refreshed the index, deny passed a lockfile with the yanked `serde` 1.0.229
  and `ecdsa` 0.17.0 that CI refused; `cargo update --dry-run` first, then
  trust the verdict. The two `unmaintained` ignores in `deny.toml` had been
  dead for a while — cargo-deny's default looks at the workspace's direct
  dependencies alone now — and went with the fix.
