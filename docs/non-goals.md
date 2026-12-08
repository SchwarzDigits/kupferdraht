# Non-goals — decided scope cuts

Deliberate decisions not to build something, kept so they are not
re-litigated. **Not** backlog — each is intentional and backed by an ADR,
by `CLAUDE.md`, or by a design note recorded here; reversing one is a scope
decision, not a bug fix. Open questions and backlog live in `open.md`,
shipped changes in `CHANGELOG.md`. Ids are stable: ADRs and
`docs/LEARNINGS.md` cite them (moved here from `open.md` on 2026-11-01).

The five hard prohibitions of the charter are listed in `CLAUDE.md`
("Functional Scope"); the consumer-facing summary is the README's "Known
limitations".

*Backed by an ADR / CLAUDE.md (pointer only):*
- **NG-1** No outbound AES-GCM for assets — AES-256-CBC only; inbound `AES_GCM` decoded but `download()` returns `InvalidInput` (warn-and-skip). ADR-0011; THREAT_MODEL L6.
- **NG-2** No asset preview pipeline — `Asset.Preview` is in the proto, not consumed. ADR-0011.
- **NG-3** Upload retention = `persistent` only. ADR-0011.
- **NG-4** No link-preview generation — `Text.link_preview` echoed verbatim, never fetched. CLAUDE.md.
- **NG-5** No voice / video / calling — `GenericMessage::Calling` skipped. CLAUDE.md.
- **NG-6** No Proteus encryption / decryption — prekeys generated + uploaded (Wire registration contract), never used; and the account says so: a login declares `supported_protocols = ["mls"]` to the backend (Step 167), so Wire's clients open a 1:1 with a Kupferdraht user over MLS and a Proteus-only user gets none — `proteus` never enters the list, not transitionally. ADR-0001, ADR-0010.
- **NG-7** No e2ei certificate enrollment — leaves advertise `X509` (W-7) but Kupferdraht never enrolls; BasicCredentials path only. CLAUDE.md.
- **NG-8** No user-property writes — `GET /properties` only; config awareness is read-only. ADR-0012.
- **NG-9** No login refusal on hostile feature policy — feature-config fetch is warn-and-continue. ADR-0012.
- **NG-10** No federation across non-Wire backends — single deployment domain. CLAUDE.md.
- **NG-11** External-senders extension = operator trust — the backend has membership-administration authority (Remove proposals) but never content; MLS-standard, visible to all members. ADR-0004 (W-5).
- **NG-12** Asset authenticity from MLS, not local AEAD — AES-256-CBC (unauthenticated) + a SHA-256 carried inside the MLS-encrypted `GenericMessage`. ADR-0011.
- **NG-13** `attachments` FK `ON DELETE NO ACTION` — deliberate, to avoid an FK-cascade history wipe. CHANGELOG.md §32.

*Standalone design notes (no ADR — kept so the rationale survives):*
- **NG-15** macOS keychain re-prompts per fresh build — dev-time only; `KUPFERDRAHT_DEV_KEYSTORE` is the workaround.
- **NG-16** Inbound / download cache filename carries `message_id` (`{message_id}.enc`); the send-side temp uses a random name.
- **NG-17** *(Step 79, 2026-09-24)* No resend of task / case / marker snapshot rows and no background resend scheduler — `Timeline::resend` refuses full-state snapshots (a stale replay can regress every receiver's LWW fold; re-send the current state via `update_task` / `set_case` / `set_task_list`), and retrying after an outage is the consumer's loop (`docs/library.md` "Reconnect contract"). ADR-0014 / ADR-0018 / ADR-0020; plan `docs/plan/archive/79-failed-send-recovery.md`.

*Retired:*
- **NG-14** *(browser delivery by polling only)* — retired by Step 115 /
  Step 118 (ADR-0033): the browser has a push doorbell and push is the
  default where a target has one. The id stays for the ADRs that cite it.

*Decided by Kupferdraht's purpose (2026-11-01, Volker):*
- **NG-18** No contact discovery and no direct contact initiation —
  no `/search/contacts` (find a user by handle) and none of Wire's
  `/connections` model (connect, accept, block). Kupferdraht's current
  purpose requires that a user cannot search for other users and cannot
  open a contact on their own: who talks to whom is set up by the
  embedding application and the backend it runs against, not discovered
  in the client. Blocking has no object without connections. A DM needs
  the peer's qualified id (`dm_with`, `create_dm`). Supersedes the
  "Safety & contacts" group of the 2026-07-19 gap map (open.md §64).
- **NG-19** No Wire push registration (`/push/tokens`, APNs / FCM) —
  mobile wake-up rides the embedding application's own push path
  (team decision 2026-08); a Kupferdraht-side surface would only be
  needed if the stock Wire push path ever came back into play.
- **NG-20** No history for a new device — a systemic MLS boundary (no
  server archive): a device that joins a group sees what arrives after
  its join. The task join snapshot (ADR-0014 decision 6) is the
  task-side answer; a key backup is a non-goal too (NG-30). Consumers
  should state the limit to their users.
- **NG-21** No presence / "online" status — Wire barely has it, and
  privacy argues against it.
- **NG-22** One account per browser in the server mode — the browser
  keeps one `zuid` per backend domain, so `resume` of an account other
  than the last one logged in is `SessionExpired` (the cookie names
  another user). Not planned (Markus, 2026-09-30): the browser deployment
  has one account per browser; revisit only if several accounts on one
  backend become a use case.
- **NG-23** No iOS notification service extension (NSE) — noted 2026-09-28
  while designing ADR-0031, whose Consequences hold the technical list. A
  second process started by a push, with a hard time and memory budget and
  killed without warning, needs more than ADR-0031: a receive-only drain
  mode (no own commits, no healing, stop before what needs the app), a
  time budget, database keys readable while the device is locked (a shared
  keychain access group, `kSecAttrAccessibleAfterFirstUnlock`, ADR-0029),
  and care with iOS terminating a suspended process that holds a file lock
  in a shared container (`0xdead10cc`) — `kupferdraht.lock` is held across
  `POST /access`. Not planned; an iOS consumer that needs it reopens the
  question with that list.
- **NG-24** Linux desktop is not a supported target of the keystore yet —
  `keyring`'s `linux-native` feature is the kernel keyring (keyutils): in
  memory, lost on reboot and when the persistent keyring expires, after
  which the account's databases cannot be opened on that machine
  (ADR-0029 never replaces a key; a re-login registers a new device and the
  local history is gone). Decided 2026-11-01 (Volker): no step until Linux
  is actually used; Markus had deferred it on 2026-09-27. The route when it
  is: `keyring`'s `linux-native-sync-persistent` + `crypto-rust` features
  (Secret Service over the sync libdbus backend — the async one can block
  inside tokio), `libdbus-1-dev` in CI or the crate's `vendored` feature
  (AFL-2.1 into `deny.toml`), and an ADR for headless Linux without a
  Secret Service (unsupported, a passphrase keystore, or systemd-creds /
  TPM). `Cargo.toml`, `keystore/`, `docs/library.md` and the threat model
  point here.
- **NG-25** One MLS ciphersuite, not negotiated —
  MLS_128_DHKEMP256_AES128GCM_SHA256_P256 (`0x0002`, `MlsClient::MLS_CIPHERSUITE`)
  is fixed; `mls.config.defaultCipherSuite` / `allowedCipherSuites` are
  stored with the other feature configs and not consumed, and the
  key-package pool is single-suite. Decided 2026-11-01 (Volker): no
  negotiation until a backend with another default appears; what ships
  instead is a loud mismatch check — `KupferdrahtError::CiphersuiteMismatch`
  wherever the feature configs are fetched (Step 132) — so a differing
  backend fails at the gate rather than on the first group add. One such
  backend appeared on 2026-11-02 — a self-hosted wire-server whose team
  default is `1` (observations §94); the decision stands, the operator
  sets the team's default to `2` for Kupferdraht devices.
- **NG-26** No processed-ids journal for the pull path — the Step-64 dedup
  catches a notification whose id equals the page cursor; a crash after
  dispatch and before `save_sync_state`, where the unsaved notification
  carries a different id, can dispatch it twice. Accepted 2026-11-01
  (Volker): text is guarded by the UNIQUE constraint and the S6 guard,
  replayed MLS ciphertexts die at openmls' replay protection, and the
  spurious recovery of the early version is excluded since Step 64. An
  idempotent dispatch or a journal is a design pass of its own if a
  duplicate ever shows up.

*Decided by who uses it (2026-11-09, Volker):*

- **NG-27** No Kotlin Multiplatform bindings module. `bindings/kmp` (Step 42,
  generated by gobley's cargo and UniFFI Gradle plugins) is removed: nothing in
  reach consumed it, natrium's `main` and `v2` wrap Kalium, and the CI, ORT and
  Dependabot never covered it, so whether it still built was unknown. gobley's
  last release pins UniFFI to one patch version and came out in October 2025,
  so an upgrade would wait for it. Kotlin/JVM, Android, Swift and the browser
  never needed it. The price: no Kotlin/Native path to iOS, which is what
  gobley's cinterop gave; UniFFI's Swift binding cannot be called from
  Kotlin/Native. A KMP consumer brings the module back from git (v0.3.0 has it)
  with a CI job, or does its own wrapping.

*Decided with the browser embedder (2026-11-09, Volker):*

- **NG-28** No signal at the moment of the client's own room call. When
  `createRoom`, `renameRoom`, `deleteRoom`, `invite`, `kick`, `leave` or
  `joinViaLink` resolves, `rooms()` already shows the result, so the caller
  holds what it needs; the next pass names the room in `changedRooms` for
  everyone else, every tab included (Step 146). The embedder's R8 asked for
  it "before the next sync pass" and accepted this instead.
- **NG-29** No following of account changes by itself. A renamed team, a
  new icon, or a name, handle or avatar changed on another device stays as it
  was until the embedder calls `refreshAccount()` (Step 152): `team.update`
  reaches only a team's admins and is not stored, and a timer would be a
  request the embedder did not ask for. The embedder knows its own moments,
  such as the start and window focus.
- **NG-30** No key backup (mnemonic). Step 12 is dropped (Volker,
  2026-11-10): Wire's API v14 has no endpoint for it (`docs/observations.md`
  §62), and the plan stood pending from April without a way to build it.
  Losing a native device means a new MLS identity without history
  (THREAT_MODEL N6); the browser brings its account back with recovery data
  (ADR-0035). A key backup returns only as a new step with its own design.
- **NG-31** No published native packages and no support tiers. The Kotlin
  (JVM, Android) and Swift (iOS, macOS) bindings are built by the scripts in
  `bindings/`, and the FFI layer keeps parity with the Rust API, but Kupferdraht
  publishes no Maven or SwiftPM release, builds no Android ABI but arm64-v8a, and
  states no support tiers or ABI guarantee (the rest of Step 20, dropped by
  Volker on 2026-11-10). The KMP consumer Step 20 was planned for wraps Kalium
  (NG-27), and no native consumer is in reach. A native consumer brings it back
  as a new step, with the support-tier ADR Step 20e named as its precondition.
- **NG-32** No recovery from a poisoned cache lock. A lock is poisoned only by a
  panic while it is held; the app's handlers run outside the locks, on a copy of
  the handler list, and what runs under the 21 cache locks (the rooms cache, the
  typing state, the handler and listener registries) is a clone, an insert, a
  replacement or a `retain` — nothing that panics. So the `expect("… poisoned")`
  stays (Volker, 2026-11-17, closing Step 136's first item); the rule that keeps
  it so is that no foreign code runs under a lock. `lock_mls` keeps its recovery.
- **NG-33** No length caps on Kupferdraht's own payloads (`TaskPayload`,
  `CasePayload`, `TaskListMarker`, `extensions`). Wire's `/v14/mls/messages`
  bounds every message to kilobytes (ADR-0011), so no field outgrows one
  message; many large tasks fill the store as many text messages do, which are
  not capped either. Per-field caps would be a protocol decision every client
  keeps, with an ADR, for little gain (Volker, 2026-11-17, closing Step 136's
  second item).
- **NG-34** Meeting conversations are no rooms. API v18 delivers a conversation
  with `group_conv_type: "meeting"` (Wire's meetings; v14 leaves it out of the
  conversation list and answers `404` for one); Kupferdraht's rooms refresh
  skips it, so the rooms are the same under v14 and v18. Calling is out of
  scope (CLAUDE.md "Hard out-of-scope"), and a meeting without its calls would
  be an empty room (Volker, 2026-11-27, Step 169).
