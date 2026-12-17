// SPDX-FileCopyrightText: 2026 Schwarz Digits KG
// SPDX-License-Identifier: GPL-3.0-only

#![deny(warnings)]
#![deny(clippy::all)]

mod backend;
mod cli;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use crate::cli::{read_password, read_secret};

/// A secret from stdin (`from_stdin`, its first line) or the TTY prompt,
/// or the exit code `2` after a line on stderr; the value may not be
/// empty. Step 137: the refresh cookie and a link's key never go into argv.
fn secret_or_exit(from_stdin: bool, prompt: &str, what: &str) -> Result<String, ExitCode> {
    match read_secret(from_stdin, prompt) {
        Ok(secret) if !secret.is_empty() => Ok(secret),
        Ok(_) => {
            eprintln!("kupferdraht-cli: empty {what}");
            Err(ExitCode::from(2))
        }
        Err(e) => {
            eprintln!("kupferdraht-cli: read {what}: {e}");
            Err(ExitCode::from(2))
        }
    }
}

#[derive(Parser)]
#[command(
    name = "kupferdraht-cli",
    about = "Kupferdraht command-line client — MLS messaging against a self-hosted wire-server"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum TaskCommand {
    /// Create and send a new task (status starts at `open`). Step 60a.
    Add {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Task headline (required, non-empty).
        #[arg(long)]
        title: String,
        /// Free-text description; links are plain text inside it.
        #[arg(long)]
        description: Option<String>,
        /// User id (`<uuid>@<domain>`) of the assignee.
        #[arg(long)]
        assignee: Option<String>,
        /// Due date, ISO 8601: `yyyy-mm-dd` (due by end of that local
        /// day), `yyyy-mm-ddThh:mm[:ss]` (local time), or RFC 3339
        /// with offset/`Z`.
        #[arg(long, conflicts_with = "due_ms")]
        due: Option<String>,
        /// Due date as raw Unix milliseconds (machine escape hatch).
        #[arg(long)]
        due_ms: Option<i64>,
        /// Task priority.
        #[arg(long, value_enum)]
        priority: Option<cli::task::PriorityArg>,
        /// Send the bare payload without the human-readable `Text`
        /// fallback (mode a; official Wire clients then ignore the
        /// message entirely). Without either fallback flag the default
        /// derives from the room's task-list marker (ADR-0020).
        #[arg(long, conflicts_with = "fallback")]
        no_fallback: bool,
        /// Force the human-readable `Text` fallback on (mode c) even
        /// in a marked task-list room.
        #[arg(long)]
        fallback: bool,
    },
    /// List folded tasks: per room (`--id`), or cross-room via
    /// `--mine` (assigned to me, open/in-progress) or `--delegated`
    /// (created by me, assigned to someone else). Steps 60b/60c.
    List {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long, conflicts_with_all = ["mine", "delegated"])]
        id: Option<String>,
        /// Cross-room: tasks assigned to me, still open/in-progress.
        #[arg(long, conflicts_with = "delegated")]
        mine: bool,
        /// Cross-room: tasks I created and assigned to someone else.
        #[arg(long)]
        delegated: bool,
    },
    /// Move a task in the room's manual order: a fractional sort key
    /// between the `--after`/`--before` neighbors, sent as an ordinary
    /// full-state update. Step 60c.
    Move {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// The task's stable `task_id` (from `task list`).
        #[arg(long)]
        task: String,
        /// Place the task after this neighbor `task_id`.
        #[arg(long)]
        after: Option<String>,
        /// Place the task before this neighbor `task_id`.
        #[arg(long)]
        before: Option<String>,
        /// Send the bare payload without the Text fallback (mode a).
        /// Without either fallback flag the default derives from the
        /// room's task-list marker (ADR-0020).
        #[arg(long, conflicts_with = "fallback")]
        no_fallback: bool,
        /// Force the Text fallback on (mode c) even in a marked room.
        #[arg(long)]
        fallback: bool,
    },
    /// Mark a task done (status = done). Step 60b.
    Done {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// The task's stable `task_id` (from `task list`).
        #[arg(long)]
        task: String,
        /// Send the bare payload without the Text fallback (mode a).
        /// Without either fallback flag the default derives from the
        /// room's task-list marker (ADR-0020).
        #[arg(long, conflicts_with = "fallback")]
        no_fallback: bool,
        /// Force the Text fallback on (mode c) even in a marked room.
        #[arg(long)]
        fallback: bool,
    },
    /// Re-assign a task to another member. Step 60b.
    Assign {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// The task's stable `task_id` (from `task list`).
        #[arg(long)]
        task: String,
        /// User id (`<uuid>@<domain>`) of the new assignee.
        #[arg(short = 'u', long)]
        user: String,
        /// Send the bare payload without the Text fallback (mode a).
        /// Without either fallback flag the default derives from the
        /// room's task-list marker (ADR-0020).
        #[arg(long, conflicts_with = "fallback")]
        no_fallback: bool,
        /// Force the Text fallback on (mode c) even in a marked room.
        #[arg(long)]
        fallback: bool,
    },
    /// Edit task fields via a set-only patch (at least one field
    /// required; optional fields can be set, not cleared). Step 60b.
    Edit {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// The task's stable `task_id` (from `task list`).
        #[arg(long)]
        task: String,
        /// New task headline.
        #[arg(long)]
        title: Option<String>,
        /// New free-text description.
        #[arg(long)]
        description: Option<String>,
        /// User id (`<uuid>@<domain>`) of the assignee.
        #[arg(long)]
        assignee: Option<String>,
        /// Due date, ISO 8601: `yyyy-mm-dd` (due by end of that local
        /// day), `yyyy-mm-ddThh:mm[:ss]` (local time), or RFC 3339
        /// with offset/`Z`.
        #[arg(long, conflicts_with = "due_ms")]
        due: Option<String>,
        /// Due date as raw Unix milliseconds (machine escape hatch).
        #[arg(long)]
        due_ms: Option<i64>,
        /// Task priority.
        #[arg(long, value_enum)]
        priority: Option<cli::task::PriorityArg>,
        /// Task status (open | in-progress | done | cancelled).
        #[arg(long, value_enum)]
        status: Option<cli::task::StatusArg>,
        /// Send the bare payload without the Text fallback (mode a).
        /// Without either fallback flag the default derives from the
        /// room's task-list marker (ADR-0020).
        #[arg(long, conflicts_with = "fallback")]
        no_fallback: bool,
        /// Force the Text fallback on (mode c) even in a marked room.
        #[arg(long)]
        fallback: bool,
    },
    /// Set or clear the room's task-list marker (ADR-0020): any
    /// member may flip it; folded into `Room::is_task_list()` and
    /// re-broadcast to invitees. Official clients see nothing.
    /// Step 75.
    Mark {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Clear the marker instead of setting it.
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum AvatarCommand {
    /// Download an avatar, written anew by Kupferdraht: a user's with `--user`,
    /// the team's icon with `--team`.
    Get {
        /// User id (`<uuid>@<domain>`).
        #[arg(long, conflicts_with = "team", required_unless_present = "team")]
        user: Option<String>,
        /// The icon of the account's team, as of the last login.
        #[arg(long)]
        team: bool,
        /// `thumbnail` or `full`. A team icon has one size.
        #[arg(long, default_value = "thumbnail")]
        size: String,
        /// File to write the image to.
        #[arg(long)]
        out: PathBuf,
    },
    /// Set the own avatar from one image file: JPEG, PNG, GIF or WebP.
    Upload {
        /// The image file.
        path: PathBuf,
    },
    /// Remove the own avatar.
    Remove,
}

#[derive(Subcommand)]
enum SsoCommand {
    /// Print the URL that starts an SSO login (Step 162).
    ///
    /// Open it in a browser and sign in at the identity provider; the
    /// browser then comes back to `--redirect`, carrying the outcome. No app
    /// claims the default scheme, so the browser shows the URL (or its
    /// developer tools do): copy it whole for `sso callback`.
    Url {
        /// Base https URL of a self-hosted Wire-compatible backend.
        #[arg(long)]
        api_url: String,
        /// WebSocket URL (wss://…); derived from --api-url when omitted.
        #[arg(long)]
        ws_url: Option<String>,
        /// The identity provider's code; omitted, the backend's default.
        #[arg(short = 'p', long)]
        provider: Option<String>,
        /// Where the browser comes back to. The backend takes only schemes
        /// beginning with `wire`.
        #[arg(long, default_value = "wire-kupferdraht://sso")]
        redirect: String,
        /// PEM file with the backend's own certificate authorities, kept in
        /// the home as `login --ca-file` does (Step 156).
        #[arg(long)]
        ca_file: Option<std::path::PathBuf>,
    },
    /// Log in from the URL the browser came back to after `sso url`.
    ///
    /// The URL carries a session of its own: it is prompted on the TTY (no
    /// echo), or read from stdin's first line with `--callback-stdin`, never
    /// taken as an argument. Registers this device and persists the account
    /// (listable via `accounts`, resumable via `resume`).
    Callback {
        /// Base https URL of a self-hosted Wire-compatible backend.
        #[arg(long)]
        api_url: String,
        /// WebSocket URL (wss://…); derived from --api-url when omitted.
        #[arg(long)]
        ws_url: Option<String>,
        /// Read the callback URL from stdin, its first line, instead of the
        /// TTY prompt.
        #[arg(long)]
        callback_stdin: bool,
        /// On the 7-device cap, delete this device id to free a slot and retry.
        #[arg(long)]
        delete_device: Option<String>,
        /// PEM file with the backend's own certificate authorities, kept in
        /// the home as `login --ca-file` does (Step 156).
        #[arg(long)]
        ca_file: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Authenticate with email + password and persist the session.
    ///
    /// Password is read interactively (TTY prompt, no echo) by default.
    /// Pass `--password-stdin` to read from stdin instead — useful for
    /// piping from a password manager or for non-interactive CI runs.
    ///
    /// There is deliberately no `--password` flag: secrets in argv leak
    /// into `ps`, shell history, and process listings.
    Login {
        /// Base https URL of a self-hosted Wire-compatible backend,
        /// e.g. https://nginz-https.example.org (backend-spec §20:
        /// changing the base URL is all a client needs).
        #[arg(long)]
        api_url: String,
        /// WebSocket URL (wss://…) of that backend; derived from
        /// --api-url by the nginz naming convention when omitted.
        #[arg(long)]
        ws_url: Option<String>,
        #[arg(short = 'e', long)]
        email: String,
        /// Read the password from stdin (non-interactive). Without this
        /// flag the CLI prompts on the TTY.
        #[arg(long)]
        password_stdin: bool,
        /// On `too-many-clients` (the 7-device cap), delete this device
        /// id to free a slot and retry the login. Without it, hitting the
        /// limit just prints the registered devices. Step 24.
        #[arg(long)]
        delete_device: Option<String>,
        /// PEM file with the certificate authorities of a self-hosted
        /// backend, trusted beside the built-in list (Step 156). Kept in
        /// the CLI's home, so every later command trusts them too.
        #[arg(long)]
        ca_file: Option<std::path::PathBuf>,
        /// Offer only this Wire API version to the backend (14 or 18) instead
        /// of every version Kupferdraht speaks; the smoke pins each in turn.
        /// Without it the highest version both sides list is taken.
        #[arg(long)]
        api_version: Option<u32>,
    },
    /// Create a fresh account on the configured backend.
    ///
    /// POSTs `/register` against the chosen backend and prints the
    /// pending user-id plus the email Wire will deliver the activation
    /// code to. Run `kupferdraht-cli activate` once the email arrives to
    /// complete the loop.
    ///
    /// This registers a real account on the backend you name; use a
    /// test instance. The CLI does not enforce this — the operator
    /// does.
    ///
    /// Password is read interactively (TTY prompt, no echo) by
    /// default; pass `--password-stdin` to read from stdin. No
    /// `--password` flag exists — secrets in argv leak.
    Register {
        /// Base https URL of a self-hosted Wire-compatible backend,
        /// e.g. https://nginz-https.example.org (backend-spec §20:
        /// changing the base URL is all a client needs).
        #[arg(long)]
        api_url: String,
        /// WebSocket URL (wss://…) of that backend; derived from
        /// --api-url by the nginz naming convention when omitted.
        #[arg(long)]
        ws_url: Option<String>,
        #[arg(short = 'e', long)]
        email: String,
        #[arg(short = 'n', long)]
        name: String,
        /// Read the password from stdin (non-interactive).
        #[arg(long)]
        password_stdin: bool,
    },
    /// SSO login (Step 17β, interactive / SP-driven).
    Sso {
        #[command(subcommand)]
        action: SsoCommand,
    },
    /// Activate a pending account with the email-delivered code.
    ///
    /// POSTs `/activate` against the chosen backend, then drives the
    /// same login pipeline `kupferdraht-cli login` runs — registers the
    /// device, rebinds the access token, uploads MLS key packages,
    /// and persists the full session state to `kupferdraht.db`. After
    /// this command succeeds, the user can immediately run `rooms`,
    /// `sync`, `send`, etc.
    ///
    /// `--email` must be supplied explicitly because the CLI does not
    /// persist any state between `register` and `activate` invocations
    /// (PendingClient is in-memory only).
    Activate {
        /// Base https URL of a self-hosted Wire-compatible backend,
        /// e.g. https://nginz-https.example.org (backend-spec §20:
        /// changing the base URL is all a client needs).
        #[arg(long)]
        api_url: String,
        /// WebSocket URL (wss://…) of that backend; derived from
        /// --api-url by the nginz naming convention when omitted.
        #[arg(long)]
        ws_url: Option<String>,
        #[arg(short = 'e', long)]
        email: String,
        #[arg(short = 'c', long)]
        code: String,
        /// Read the password from stdin (non-interactive).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Print the most recently persisted session.
    Status,
    /// List the accounts registered on this device (no unlock needed).
    Accounts,
    /// Forget an account on this device without a session (Step 78):
    /// deletes its databases, its keystore entries and its registry row;
    /// other accounts of the home are untouched. The device stays
    /// registered at Wire — delete it with `device-delete` from another
    /// device, or sign in and use `logout --purge-device` instead.
    AccountForget {
        /// Account id (`<uuid>@<domain>`), as printed by
        /// `kupferdraht-cli accounts`.
        #[arg(long)]
        id: String,
    },
    /// Refresh the rooms snapshot in `kupferdraht.db` from a persisted
    /// session — no password required.
    ///
    /// Loads the latest session, server config, device, own user,
    /// and external sender key from `kupferdraht.db`, refreshes the
    /// access token via `POST /v14/access?client_id=<id>` using the
    /// persisted refresh cookie, then drives
    /// `Client::sync_metadata` through
    /// `POST /v14/conversations/list-ids` +
    /// `POST /v14/conversations/list` + `POST /v14/list-users`.
    ///
    /// Requires a prior `kupferdraht-cli login`. Exits non-zero if no
    /// persisted session exists.
    Sync,
    /// Lightweight metadata-only sync — refreshes the local rooms
    /// snapshot from `POST /v14/conversations/list-ids` +
    /// `POST /v14/conversations/list` + `POST /v14/list-users`
    /// **without** draining `/v14/notifications`. Use over `sync`
    /// when you want a cheap freshness check and don't need the
    /// per-event decrypt loop to run (battery, latency, or
    /// background-startup scenarios on future mobile bindings).
    /// Library entry point: `Client::sync_metadata`.
    SyncMetadata,
    /// List the rooms previously written to `kupferdraht.db` by `sync`.
    /// Reads from the local store only — no network, no
    /// authentication. Empty when `sync` has not run.
    Rooms,
    /// Join a single existing MLS group via external commit.
    ///
    /// Fetches the group's current `GroupInfo` from Wire, runs
    /// openmls's external-commit builder locally, and uploads the
    /// resulting commit bundle to `POST /v14/mls/commit-bundles`.
    /// Requires a prior `kupferdraht-cli login` and a recent `kupferdraht-cli
    /// sync` so the target room id is in the cache.
    RoomJoin {
        /// Room id (`<uuid>@<domain>`) as printed by
        /// `kupferdraht-cli rooms`.
        #[arg(long)]
        id: String,
    },
    /// Join every room the local device is not yet a member of via
    /// external commit. Skips rooms whose MLS group is already in the
    /// local openmls storage — no extra network traffic. Prints a
    /// summary and a per-room failure list.
    RoomsJoinAll,
    /// Re-join every room whose persisted MLS leaf belongs to a prior
    /// `device_id` of the same user. Use after a fresh `login` to
    /// recover access to rooms created or joined under an older
    /// device. Skips rooms whose leaf already matches the current
    /// device. Prints a summary and a per-room failure list. Step 7e.
    RejoinAll,
    /// List the members of a room as derived from the local MLS
    /// group's leaves (post-`room-join`). Resolves display name /
    /// username for every other member's leaf via `POST /v14/list-users`.
    RoomMembers {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// List the devices of a room — one per leaf of the local MLS group,
    /// with the MLS thumbprint to compare against the one the official
    /// apps show in the device details. `*` marks this
    /// device. Step 95d.
    RoomDevices {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Encrypt a plain-text `GenericMessage` and POST it to
    /// `/v14/mls/messages`. The room must have a local MLS group
    /// (run `room-join` first if Kupferdraht did not create the group).
    /// Persists a `timeline_events` row with
    /// `delivery_status='submitted'`.
    Send {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Message body to send.
        #[arg(short = 'm', long)]
        message: String,
        /// Send as a disappearing message with this timer in seconds
        /// (1 … 31536000): official clients show a countdown and delete
        /// their copy; Kupferdraht's own copy self-redacts too (Step 89).
        /// `@handle` mentions are not parsed in this mode.
        #[arg(long, value_name = "SECS", conflicts_with = "idempotency_key")]
        ttl: Option<u64>,
        /// Send under this idempotency key (1–128 characters, Step 130a):
        /// a repeat with the same key prints the first send's handle — or
        /// resends a failed one under the same id — instead of sending
        /// twice. Keys live 28 days. Joins the room's MLS group first when
        /// it is missing.
        #[arg(long, value_name = "KEY")]
        idempotency_key: Option<String>,
    },
    /// Re-drive a failed send (a `delivery_status='failed'` row —
    /// the upload never reached the backend) from its persisted row
    /// under the SAME message_id: text incl. reply / mentions,
    /// disappearing text (re-wrapped with its timer), ping, location,
    /// and files (the blob is already uploaded; only the MLS
    /// reference travels again). Task / case / marker snapshots are
    /// refused — re-send the current state instead. Step 79.
    ///
    /// One row via `--message` (room auto-resolved from the id when
    /// `--id` is omitted), or the whole room oldest-first via
    /// `--id <room> --all` — that pass stops at the first hard
    /// error and leaves the rest failed for the next run.
    Resend {
        /// Room id (`<uuid>@<domain>`). Required with
        /// `--all`; optional with `--message` (auto-resolved from
        /// the message id against the local timeline cache).
        #[arg(long)]
        id: Option<String>,
        /// `message_id` of the failed row (from `failed-sends` /
        /// `timeline`, marked `✗`).
        #[arg(
            long = "message",
            conflicts_with = "all",
            required_unless_present = "all"
        )]
        message: Option<String>,
        /// Re-drive every failed send of the room, oldest first.
        #[arg(long, requires = "id")]
        all: bool,
    },
    /// List a room's failed sends (`delivery_status='failed'`),
    /// oldest first — the rows `resend` can re-drive. Step 79.
    FailedSends {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Long-running receive loop — Kupferdraht's canonical continuous-
    /// receive surface (Step 5d). Holds the push socket and drains
    /// `GET /v14/notifications` whenever it rings (`--transport
    /// polling`: drains in a loop, sleeping `--idle-backoff` seconds
    /// between empty drains), dispatching events through the
    /// registered handler. Modelled on
    /// `matrix-rust-sdk::Client::sync()`. **Blocks** until Ctrl-C.
    SyncStream {
        /// Seconds to sleep when a drain returns zero
        /// notifications (polling), or the push pace — at most one
        /// connect, and one drain without a socket, per pace
        /// (websocket). Unset: the library's default, 10 s for both
        /// (Step 118).
        #[arg(long)]
        idle_backoff: Option<u64>,
        /// Receive transport: `websocket` (the default since Step 118,
        /// ADR-0033) holds the push socket — its frames trigger the
        /// REST drain; `polling` drains GET /v14/notifications in a
        /// loop.
        #[arg(long, default_value = "websocket")]
        transport: String,
    },
    /// Create a new MLS room (Step 6a, zero-invitee). The
    /// group is registered server-side via `POST /v14/conversations`
    /// and the local MLS state is built at epoch 0 with Wire's
    /// external sender key in the `external_senders` extension.
    /// Print the `room_id` so subsequent `send` /
    /// `room-join` / `room-members` calls can target it.
    RoomCreate {
        /// Room name (1–256 characters per Wire's schema).
        #[arg(short = 'n', long)]
        name: String,
    },
    /// Invite one or more users into an existing room (Step 6b).
    /// Claims one KeyPackage per device for each invitee, builds a
    /// single Add-commit, uploads it to `/v14/mls/commit-bundles`,
    /// and re-syncs the room metadata. The first invite into a
    /// freshly-created (epoch 0) room also unlocks `send` against
    /// it (CHANGELOG.md §25).
    RoomInvite {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// One or more user ids (`<uuid>@<domain>`),
        /// repeatable.
        #[arg(short = 'u', long = "user", required = true, num_args = 1..)]
        users: Vec<String>,
    },
    /// Remove one or more users from an existing room (Step 6d).
    /// Builds a single Remove-commit covering every leaf belonging
    /// to the listed users (one user can have up to 7 device
    /// leaves), uploads it to `/v14/mls/commit-bundles`, and
    /// re-syncs the room metadata. Self-kick is rejected.
    RoomKick {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// One or more user ids (`<uuid>@<domain>`),
        /// repeatable.
        #[arg(short = 'u', long = "user", required = true, num_args = 1..)]
        users: Vec<String>,
    },
    /// Create — and establish — the MLS 1:1 with the named peer
    /// (Steps 14a + 68). `GET /v14/one2one-conversations/{d}/{u}`
    /// reserves Wire's first-class 1:1 (idempotent server-side —
    /// calling against an existing 1:1 returns it). epoch 0 → claim
    /// the peer's key packages + upload the establishing Add-commit
    /// (only then does wire-server list the room); epoch > 0
    /// → external-commit join; local group present → resume. Runs
    /// `sync_metadata` and prints the resulting `room_id`.
    /// matrix-rust-sdk analog: `Client::create_dm`.
    DmCreate {
        /// Peer user id (`<uuid>@<domain>`).
        #[arg(long)]
        peer: String,
    },
    /// Look up the cached 1:1 room with the named peer
    /// (Step 14a). Strict local-cache lookup — no network, no
    /// authentication. Prints the room id when one is on file,
    /// exits with status 2 otherwise (mirrors `room` /
    /// `room-members` on a cache miss). matrix-rust-sdk analog:
    /// `Client::get_dm_room` (renamed per finding §41).
    DmShow {
        /// Peer user id (`<uuid>@<domain>`).
        #[arg(long)]
        peer: String,
    },
    /// "Look up first, create if missing" convenience for 1:1
    /// rooms (Step 14a). Cache hit prints the existing
    /// room id without any HTTP traffic; cache miss falls through
    /// to `dm-create`. Concurrent invocations against the same
    /// peer de-duplicate the POST. Kupferdraht-specific (no
    /// matrix-rust-sdk analog — see finding §42).
    DmWith {
        /// Peer user id (`<uuid>@<domain>`).
        #[arg(long)]
        peer: String,
    },
    /// Look up the caller's personal room — notes to self, an
    /// MLS group of the user's own devices (Step 86). Strict local-cache
    /// lookup: no network, no authentication. Prints `room_id` + `epoch`
    /// when the last sync's snapshot carries it, exits with status 2
    /// otherwise (run `sync` first). Epoch 0 means nobody established the
    /// group yet — `rooms-join-all` (or `room-join --id <room_id>`)
    /// establishes it from this device. No matrix-rust-sdk analog.
    PersonalRoom,
    /// List every device registered for the authenticated user
    /// (Step 1d). Wire enforces a 7-device cap; this is the
    /// CLI-driven escape hatch when the cap is hit and
    /// `POST /v14/clients` (login) starts failing.
    Devices,
    /// Show this device's server-side MLS key-package pool (Step 63).
    /// Peers claim one package per invite; an empty pool means the
    /// device can no longer be added to new rooms. The sync
    /// loop tops the pool up automatically once per day.
    KeyPackages {
        /// Force a top-up now instead of waiting for the daily
        /// sync-loop check (no-op while the pool is healthy).
        #[arg(long)]
        replenish: bool,
    },
    /// Revoke a registered device by its id (Step 1d).
    /// The backend re-authenticates by the account's password; pass it
    /// via stdin (`--password-stdin`) or be prompted interactively — an
    /// account without one (SSO) answers with an empty line.
    /// Refuses to delete the *current* device — use `logout` for
    /// that once Step 6e ships.
    DeviceDelete {
        /// Device id (hexadecimal) of the device to delete,
        /// as printed by `kupferdraht-cli devices`.
        #[arg(long)]
        id: String,
        /// Read the password from stdin (non-interactive). Without
        /// this flag the CLI prompts on the TTY.
        #[arg(long)]
        password_stdin: bool,
    },
    /// Give a registered device a new display name (Step 1d), the name
    /// the user's device list shows.
    DeviceRename {
        /// Device id of the device to rename, as printed
        /// by `kupferdraht-cli devices`.
        #[arg(long)]
        id: String,
        /// The new display name.
        #[arg(short = 'n', long)]
        name: String,
    },
    /// Read the own account and team again (Step 152) and print them:
    /// `GET /self`, then `GET /teams/{tid}`. On a failure nothing changes.
    AccountRefresh,
    /// Update the authenticated user's profile (Step 2g). At least
    /// one of `--display-name` or `--username` must be supplied.
    /// `--display-name` patches `PUT /v{N}/self`;
    /// `--username` patches `PUT /v{N}/self/handle`. Both are sent
    /// independently when both are supplied.
    ProfileSet {
        /// New display name.
        #[arg(long)]
        display_name: Option<String>,
        /// New username. The backend keeps usernames unique; one
        /// already taken surfaces as `BackendRejected`.
        #[arg(long)]
        username: Option<String>,
    },
    /// Ask the backend to change the account email (Step 98a, renamed in
    /// 162): `PUT /v{N}/access/self/email`. The backend mails a confirmation
    /// link and the address only changes once that link is followed — so a
    /// success here means "mail sent", not "email changed".
    EmailChange {
        /// The new email address.
        #[arg(long)]
        email: String,
    },
    /// Tell a room that this user is typing, then that they stopped
    /// (Step 162): `Room::typing_notice(true)`, `--seconds` later
    /// `typing_notice(false)`. A stop sends only after a start of the same
    /// process, so one command does both. Past 11 seconds the automatic
    /// stop comes first and the explicit one sends nothing.
    Typing {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// How long the notice stands before the stop.
        #[arg(long, default_value_t = 3)]
        seconds: u64,
    },
    /// Change the account password (Step 27). Prompts for the current
    /// and new password on the TTY (no passwords in argv). On success
    /// Wire invalidates every device's session, so all devices must
    /// re-login; registered devices and MLS group state survive.
    ChangePassword,
    /// Rename a room server-side (Step 2g). Sends
    /// `PUT /v{N}/conversations/{domain}/{id}/name`. Wire emits a
    /// `conversation.rename` event to all members.
    RoomRename {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// New room name.
        #[arg(short = 'n', long)]
        name: String,
    },
    /// Leave a room (Step 6e-1). Emits a self-Remove MLS commit to
    /// Wire and discards the local openmls group state. After
    /// success the room no longer appears in `rooms` and `send`
    /// against it fails.
    RoomLeave {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Delete a team room for everyone (Step 23, team-admin
    /// action — distinct from `room-leave`).
    /// `DELETE /v{N}/teams/{tid}/conversations/{cid}`; the owning team id
    /// is read from the room's `team` field. Only valid for team rooms —
    /// a 1:1 / non-team group is rejected (leave it instead).
    RoomDelete {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Mark a message as read (Steps 6-II-f, 138): the device-local
    /// read position moves to it and the room's unread flag clears.
    /// Wire emits `Confirmation { type: READ, first_message_id }`
    /// unless `--no-receipt` is given (a private read — the room learns
    /// nothing) or the account's read receipts are off. Recipients
    /// stamp the `(message_id, reader_user_id)` tuple into
    /// `read_receipts`; Wire web shows a "read" indicator.
    ///
    /// `--id` is optional: when omitted, the CLI looks up the
    /// owning room from the local `timeline_events` table. Pass
    /// it explicitly when the message has not been synced locally
    /// or when the lookup is ambiguous.
    MarkRead {
        /// Room id (`<uuid>@<domain>`). Optional —
        /// auto-resolved from `--message` against the local
        /// timeline cache when omitted.
        #[arg(long)]
        id: Option<String>,
        /// `message_id` of the message to confirm as read.
        #[arg(long = "message")]
        message: String,
        /// Move the read position without confirming to the room.
        #[arg(long = "no-receipt")]
        no_receipt: bool,
    },
    /// Flag a room unread by hand (Step 138): it needs attention again
    /// although its messages are read. Device-local — Wire carries no
    /// message for it; the next `mark-read` of the room clears it.
    MarkUnread {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Toggle a single emoji reaction on (Step 6-II-e). If the
    /// emoji is already in the caller's reaction set on the
    /// target, it is removed; otherwise added. Wire emits a
    /// fresh `Reaction` event carrying the caller's complete
    /// post-toggle set as a comma-separated string.
    ///
    /// `--id` is optional — see `mark-read` for the resolution
    /// rule.
    React {
        /// Room id (`<uuid>@<domain>`). Optional —
        /// auto-resolved from `--message` against the local
        /// timeline cache when omitted.
        #[arg(long)]
        id: Option<String>,
        /// `message_id` of the message to react to.
        #[arg(long = "message")]
        message: String,
        /// Emoji to toggle (e.g. `👍`, `❤️`).
        #[arg(long = "emoji")]
        emoji: String,
        /// Toggle under this idempotency key (1–128 characters, Step
        /// 130a): a repeat with the same key prints the first toggle's
        /// handle and never flips the reaction back.
        #[arg(long, value_name = "KEY")]
        idempotency_key: Option<String>,
    },
    /// Delete-for-everyone a previously-sent text message (Step
    /// 6-II-d). Wire-side emits a `MessageDelete { message_id }`
    /// inside a fresh `GenericMessage`. Receivers tombstone the
    /// row; the body is hidden but the row itself stays so reply
    /// chains remain renderable.
    ///
    /// `--id` is optional — see `mark-read` for the resolution
    /// rule.
    DeleteMessage {
        /// Room id (`<uuid>@<domain>`). Optional —
        /// auto-resolved from `--message` against the local
        /// timeline cache when omitted.
        #[arg(long)]
        id: Option<String>,
        /// `message_id` of the original message being retired
        /// (UUID from prior `send` / `reply` / `timeline` output).
        #[arg(long = "message")]
        message: String,
    },
    /// Edit a previously-sent text message (Step 6-II-c). Wire-side
    /// emits a `MessageEdit { replacing_message_id, text { new_body } }`
    /// inside a regular `GenericMessage`. Receivers replace the
    /// original message_id's body with the new one.
    ///
    /// `--id` is optional — see `mark-read` for the resolution
    /// rule.
    Edit {
        /// Room id (`<uuid>@<domain>`). Optional —
        /// auto-resolved from `--message` against the local
        /// timeline cache when omitted.
        #[arg(long)]
        id: Option<String>,
        /// `message_id` of the original message being replaced
        /// (UUID from prior `send` / `reply` / `timeline` output).
        #[arg(long = "message")]
        message: String,
        /// New body.
        #[arg(short = 'm', long = "new-body")]
        new_body: String,
    },
    /// Send a text reply that quotes a previous message (Step
    /// 6-II-b). Wire-side this emits a `Text.quote.quoted_message_id`
    /// inside a regular `GenericMessage`; receivers thread it as
    /// a quote / reply.
    ///
    /// `--id` is optional — when omitted the CLI looks up the
    /// parent message's room via `--to` against the local
    /// timeline cache.
    Reply {
        /// Room id (`<uuid>@<domain>`). Optional —
        /// auto-resolved from `--to` against the local timeline
        /// cache when omitted.
        #[arg(long)]
        id: Option<String>,
        /// `message_id` of the parent message being quoted (UUID
        /// from prior `send` / `timeline` output).
        #[arg(long = "to")]
        to: String,
        /// Reply body.
        #[arg(short = 'm', long)]
        message: String,
    },
    /// Print persisted timeline rows for a room (Step 6-II-a).
    /// Reads from `timeline_events` only — no network call. Use
    /// after `sync-fetch` / `sync-stream` so the receive-path has
    /// populated the rows first.
    Timeline {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Maximum number of items to print (omitted = no limit).
        #[arg(long)]
        limit: Option<u32>,
        /// Cursor: only items strictly older than this `message_id`
        /// are printed.
        #[arg(long)]
        before: Option<String>,
    },
    /// Sign out of the backend (Step 6e-2; through the device manager
    /// since Step 78). Revokes the refresh cookie server-side via
    /// `POST /v{N}/access/logout` and marks the account signed out: it is
    /// no longer the active account, so the next command asks for a
    /// `login`. With `--purge-device`, **also** issues
    /// `DELETE /v{N}/clients/{device_id}` first to remove the registered
    /// device from Wire entirely (frees a slot in the 7-device cap)
    /// — Wire requires the user's password for that step. With
    /// `--purge-local`, forgets the account on this device: its
    /// databases, its keystore entries, its registry row; other accounts
    /// of the home are untouched.
    ///
    /// Without either flag the local data is preserved and the next
    /// `login` reuses the existing device via the Step 7e reuse path.
    Logout {
        /// Also delete this device from Wire's clients list.
        /// Re-authenticated by the account's password (prompt or
        /// `--password-stdin`); an empty answer for an account without one.
        #[arg(long)]
        purge_device: bool,
        /// Also forget the account on this device (databases, keys,
        /// registry row). The device stays registered at Wire unless
        /// `--purge-device` is given too.
        #[arg(long)]
        purge_local: bool,
        /// Read the password from stdin (only relevant with
        /// `--purge-device`).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Issue (or fetch the existing) reusable guest-link for a room
    /// via `POST /v{N}/conversations/{cnv}/code` (Step 8). Prints
    /// the link the backend issues
    /// (`https://account.<operator>/conversation-join/?key=…&code=…`)
    /// plus whether the link is password-protected. Pass `-p` to require
    /// a password on redeem; the password is read interactively
    /// (TTY, no echo) — there is deliberately no `--password` flag
    /// to keep secrets out of `ps`.
    JoinLinkGenerate {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Issue a password-protected link. The password is read on
        /// the TTY (no echo) and must be ≥ 8 characters per Wire's
        /// schema.
        #[arg(short = 'p', long)]
        password: bool,
    },
    /// Revoke the room's current guest link via
    /// `DELETE /v{N}/conversations/{cnv}/code` (Step 8). Idempotent:
    /// revoking a non-existent code is a no-op.
    JoinLinkRevoke {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Fetch the room's current guest link via
    /// `GET /v{N}/conversations/{cnv}/code` (Step 8). Prints
    /// `(no link issued)` when none is on file.
    JoinLinkCurrent {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Show who may join a room and how (Step 8b): its join rules and the
    /// users allowed. Asks the backend, so the output is the live state,
    /// not the local sync snapshot.
    RoomAccessShow {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Set who may join a room and how (Step 8b, typed by Step 163c).
    RoomAccessSet {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Comma-separated join rules: `private`, `invite`, `link`,
        /// `join-link` (`invite,join-link` lets guests in by the room's
        /// join link).
        #[arg(long)]
        join: String,
        /// Comma-separated users allowed to join: `team-members`,
        /// `non-team-members`, `guests`, `services`.
        #[arg(long)]
        allow: String,
    },
    /// Let guests join a room by its join link (Step 8b): members invite,
    /// and the link admits team members, other users and guests. A room
    /// Kupferdraht creates admits by invite only; calling this once is the
    /// prerequisite for `join-link-generate`.
    RoomAccessAllowGuests {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Redeem a join link and MLS-join the room it names (Steps 8, 122,
    /// 163c). Looks the room up by the link, joins the caller as a member,
    /// then runs `sync_metadata` and the Step-3 external-commit join on
    /// that room. The link's URL — as `join-link-generate` prints it — is
    /// read on the TTY (no echo) or, with `--url-stdin`, as the first line
    /// of stdin — never from argv: it carries the link's secret. The
    /// password (if the link is password-protected) on the TTY.
    JoinViaLink {
        /// Read the link's URL from stdin (its first line) instead of the
        /// TTY prompt.
        #[arg(long)]
        url_stdin: bool,
        /// Supply the link's password. Reads from the TTY (no echo).
        #[arg(short = 'p', long)]
        password: bool,
    },
    /// List the server settings as persisted at the last
    /// successful login or `feature-config.update` event (Step 10c).
    /// Reads from the local store only — no network call. With
    /// `--name <name>` prints one entry's full detail (status,
    /// `last_synced_at_ms`, raw `config_json`); without flags lists
    /// every persisted entry one per line. Empty when login has not
    /// yet populated the persisted server settings.
    Settings {
        /// Show only the server setting matching this name
        /// (`fileSharing`, `mls`, `mlsE2EId`, …).
        #[arg(long)]
        name: Option<String>,
    },
    /// List the account data as persisted at the last login or
    /// `user.properties-set` event (Step 10c). Reads
    /// from the local store only — no network call. With
    /// `--key <key>` prints one entry's full detail (value,
    /// `last_synced_at_ms`); without flags lists every persisted
    /// entry one per line.
    AccountData {
        /// Show only the account-data entry matching this key
        /// (`labels`, …).
        #[arg(long)]
        key: Option<String>,
    },
    /// Encrypt + upload + MLS-send a file as an attachment
    /// (Step 11h, ADR-0011). The team's `fileSharing`
    /// policy from Step 10e gates the call before any
    /// network traffic — `Disabled` rejects with InvalidInput;
    /// `Enabled` proceeds.
    SendFile {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Path to the plaintext file to send. Streamed through
        /// AES-256-CBC + SHA-256; memory profile stays under
        /// ~200 KB regardless of file size.
        #[arg(long)]
        path: PathBuf,
        /// Mime type for the attachment (e.g. `image/png`,
        /// `application/pdf`), carried in the attachment reference.
        #[arg(long)]
        mime: String,
    },
    /// Show or set avatars (Step 144).
    Avatar {
        #[command(subcommand)]
        action: AvatarCommand,
    },
    /// Send a ping to a room (Step 26): a message without content that
    /// draws the room's attention.
    Ping {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Send a repeated ping, sent again to insist, instead of a
        /// plain one.
        #[arg(long)]
        repeated: bool,
    },
    /// Share a `Location` (map point) with a room (Step 26). Wire-side
    /// emits a `GenericMessage { location { longitude, latitude, name?,
    /// zoom? } }`.
    Location {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Latitude in decimal degrees.
        #[arg(long)]
        lat: f32,
        /// Longitude in decimal degrees.
        #[arg(long)]
        lon: f32,
        /// Optional human-readable place label.
        #[arg(long)]
        name: Option<String>,
        /// Optional map zoom level.
        #[arg(long)]
        zoom: Option<i32>,
    },
    /// Tasks / todos (Step 60a, ADR-0014). Wire-side emits a
    /// `GenericMessage` carrying a `TaskPayload` in field 262000 (outside
    /// the content oneof), optionally alongside a human-readable `Text`
    /// fallback official Wire clients render.
    Task {
        #[command(subcommand)]
        action: TaskCommand,
    },
    /// Create or update the room's case (Step 72c,
    /// ADR-0018): patches the folded state and sends the resulting
    /// full CasePayload snapshot (no text fallback; requires the
    /// caller to be a room administrator). Unset flags keep
    /// their current values.
    CaseSet {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
        /// Case identity — honored only when creating.
        #[arg(long = "case-ref")]
        case_ref: Option<String>,
        /// File reference / id in the leading external system.
        #[arg(long = "external-ref")]
        external_ref: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long = "case-type")]
        case_type: Option<String>,
        /// open|active|waiting|resolved|closed|cancelled
        #[arg(long)]
        state: Option<String>,
        /// Free-text sub-state.
        #[arg(long)]
        detail: Option<String>,
        /// User id (`<uuid>@<domain>`) of the assignee.
        #[arg(long)]
        assignee: Option<String>,
        /// Deadline, milliseconds since Unix epoch.
        #[arg(long = "due-ms")]
        due_ms: Option<i64>,
        /// low|normal|high|urgent
        #[arg(long)]
        priority: Option<String>,
        /// Tenant or public authority.
        #[arg(long)]
        authority: Option<String>,
        /// Display-only extras, KEY=VALUE, repeatable. Replaces the
        /// whole extensions map when given.
        #[arg(long = "ext", num_args = 0..)]
        ext: Vec<String>,
    },
    /// Print the folded case state of a room (Step 72c) — the latest
    /// admin-authorized snapshot plus display-only extensions.
    CaseShow {
        /// Room id (`<uuid>@<domain>`).
        #[arg(long)]
        id: String,
    },
    /// Download + decrypt an inbound attachment that has been
    /// dispatched into the local store (Step 11h). Verifies
    /// SHA-256 against the value the MLS-protected attachment reference
    /// carries; rejects tampered ciphertext
    /// with `IntegrityCheck`.
    ///
    /// `--id` is optional — without it the CLI looks up the
    /// owning room from local `timeline_events` (same resolver
    /// as `mark-read` / `react` / etc.). With `--save-to <path>`
    /// the plaintext is streamed to the filesystem; without it
    /// the command prints the attachment's metadata only (filename,
    /// mime, size, sender, cache state).
    DownloadAttachment {
        /// `message_id` of the attachment message.
        #[arg(long = "message")]
        message: String,
        /// Optional explicit room id. Auto-resolved from
        /// `--message` against the local timeline cache when
        /// omitted.
        #[arg(long)]
        id: Option<String>,
        /// Filesystem path to write the decrypted plaintext to.
        /// Without this flag, the command prints metadata only
        /// (useful for inspecting an attachment before deciding to
        /// download multi-megabyte content).
        #[arg(long = "save-to")]
        save_to: Option<PathBuf>,
    },
}

fn main() -> ExitCode {
    // Local-offset lookup must precede the runtime: `time` refuses
    // the Unix env read once worker threads exist.
    cli::init_local_offset();
    async_main()
}

#[tokio::main]
async fn async_main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Login {
            api_url,
            ws_url,
            email,
            password_stdin,
            delete_device,
            ca_file,
            api_version,
        } => {
            let password = match read_password(password_stdin) {
                Ok(p) if !p.is_empty() => p,
                Ok(_) => {
                    eprintln!("kupferdraht-cli: empty password");
                    return ExitCode::from(2);
                }
                Err(e) => {
                    eprintln!("kupferdraht-cli: read password: {e}");
                    return ExitCode::from(2);
                }
            };
            match backend::resolve_server(&api_url, ws_url.as_deref()) {
                Ok(server) => {
                    cli::auth::login(server, email, password, delete_device, ca_file, api_version)
                        .await
                }
                Err(e) => Err(e),
            }
        }
        Command::Register {
            api_url,
            ws_url,
            email,
            name,
            password_stdin,
        } => {
            let password = match read_password(password_stdin) {
                Ok(p) if !p.is_empty() => p,
                Ok(_) => {
                    eprintln!("kupferdraht-cli: empty password");
                    return ExitCode::from(2);
                }
                Err(e) => {
                    eprintln!("kupferdraht-cli: read password: {e}");
                    return ExitCode::from(2);
                }
            };
            match backend::resolve_server(&api_url, ws_url.as_deref()) {
                Ok(server) => cli::auth::register(server, email, name, password).await,
                Err(e) => Err(e),
            }
        }
        Command::Activate {
            api_url,
            ws_url,
            email,
            code,
            password_stdin,
        } => {
            let password = match read_password(password_stdin) {
                Ok(p) if !p.is_empty() => p,
                Ok(_) => {
                    eprintln!("kupferdraht-cli: empty password");
                    return ExitCode::from(2);
                }
                Err(e) => {
                    eprintln!("kupferdraht-cli: read password: {e}");
                    return ExitCode::from(2);
                }
            };
            match backend::resolve_server(&api_url, ws_url.as_deref()) {
                Ok(server) => cli::auth::activate(server, email, code, password).await,
                Err(e) => Err(e),
            }
        }
        Command::Sso { action } => match action {
            SsoCommand::Url {
                api_url,
                ws_url,
                provider,
                redirect,
                ca_file,
            } => match backend::resolve_server(&api_url, ws_url.as_deref()) {
                Ok(server) => cli::auth::sso_url(server, redirect, provider, ca_file).await,
                Err(e) => Err(e),
            },
            SsoCommand::Callback {
                api_url,
                ws_url,
                callback_stdin,
                delete_device,
                ca_file,
            } => {
                let callback =
                    match secret_or_exit(callback_stdin, "SSO callback URL: ", "callback URL") {
                        Ok(callback) => callback,
                        Err(exit) => return exit,
                    };
                match backend::resolve_server(&api_url, ws_url.as_deref()) {
                    Ok(server) => {
                        cli::auth::sso_callback(server, callback, delete_device, ca_file).await
                    }
                    Err(e) => Err(e),
                }
            }
        },
        Command::Status => cli::auth::status().await,
        Command::Accounts => cli::auth::accounts().await,
        Command::AccountForget { id } => cli::auth::account_forget(id).await,
        Command::Sync => cli::sync::sync().await,
        Command::SyncMetadata => cli::sync::sync_metadata().await,
        Command::Rooms => cli::rooms::rooms().await,
        Command::RoomJoin { id } => cli::rooms::room_join(id).await,
        Command::RoomsJoinAll => cli::rooms::rooms_join_all().await,
        Command::RejoinAll => cli::rooms::rejoin_all().await,
        Command::RoomMembers { id } => cli::rooms::room_members(id).await,
        Command::RoomDevices { id } => cli::rooms::room_devices(id).await,
        Command::Send {
            id,
            message,
            ttl,
            idempotency_key,
        } => cli::timeline::send(id, message, ttl, idempotency_key).await,
        Command::Reply { id, to, message } => cli::timeline::reply(id, to, message).await,
        Command::Resend { id, message, all } => cli::resend::resend(id, message, all).await,
        Command::FailedSends { id } => cli::resend::failed_sends(id).await,
        Command::Edit {
            id,
            message,
            new_body,
        } => cli::timeline::edit(id, message, new_body).await,
        Command::DeleteMessage { id, message } => cli::timeline::delete_message(id, message).await,
        Command::React {
            id,
            message,
            emoji,
            idempotency_key,
        } => cli::timeline::react(id, message, emoji, idempotency_key).await,
        Command::MarkRead {
            id,
            message,
            no_receipt,
        } => cli::timeline::mark_read(id, message, no_receipt).await,
        Command::MarkUnread { id } => cli::timeline::mark_unread(id).await,
        Command::SyncStream {
            idle_backoff,
            transport,
        } => cli::sync::sync_stream(idle_backoff, transport).await,
        Command::RoomCreate { name } => cli::rooms::room_create(name).await,
        Command::RoomInvite { id, users } => cli::rooms::room_invite(id, users).await,
        Command::RoomKick { id, users } => cli::rooms::room_kick(id, users).await,
        Command::DmCreate { peer } => cli::rooms::dm_create(peer).await,
        Command::DmShow { peer } => cli::rooms::dm_show(peer).await,
        Command::DmWith { peer } => cli::rooms::dm_with(peer).await,
        Command::PersonalRoom => cli::rooms::personal_room().await,
        Command::Devices => cli::devices::devices().await,
        Command::KeyPackages { replenish } => cli::devices::key_packages(replenish).await,
        Command::DeviceDelete { id, password_stdin } => {
            cli::devices::device_delete(id, password_stdin).await
        }
        Command::DeviceRename { id, name } => cli::devices::device_rename(id, name).await,
        Command::AccountRefresh => cli::auth::account_refresh().await,
        Command::ProfileSet {
            display_name,
            username,
        } => cli::config::profile_set(display_name, username).await,
        Command::EmailChange { email } => cli::config::email_change(email).await,
        Command::Typing { id, seconds } => cli::rooms::typing(id, seconds).await,
        Command::ChangePassword => cli::auth::change_password().await,
        Command::RoomRename { id, name } => cli::rooms::room_rename(id, name).await,
        Command::RoomLeave { id } => cli::rooms::room_leave(id).await,
        Command::RoomDelete { id } => cli::rooms::room_delete(id).await,
        Command::Timeline { id, limit, before } => cli::timeline::timeline(id, limit, before).await,
        Command::Logout {
            purge_device,
            purge_local,
            password_stdin,
        } => cli::auth::logout(purge_device, purge_local, password_stdin).await,
        Command::JoinLinkGenerate { id, password } => {
            let pw = if password {
                match read_password(false) {
                    Ok(p) if !p.is_empty() => Some(p),
                    Ok(_) => {
                        eprintln!("kupferdraht-cli: empty password");
                        return ExitCode::from(2);
                    }
                    Err(e) => {
                        eprintln!("kupferdraht-cli: read password: {e}");
                        return ExitCode::from(2);
                    }
                }
            } else {
                None
            };
            cli::access::join_link_generate(id, pw).await
        }
        Command::JoinLinkRevoke { id } => cli::access::join_link_revoke(id).await,
        Command::JoinLinkCurrent { id } => cli::access::join_link_current(id).await,
        Command::RoomAccessShow { id } => cli::access::room_access_show(id).await,
        Command::RoomAccessSet { id, join, allow } => {
            cli::access::room_access_set(id, join, allow).await
        }
        Command::RoomAccessAllowGuests { id } => cli::access::room_access_allow_guests(id).await,
        Command::JoinViaLink {
            url_stdin,
            password,
        } => {
            let url = match secret_or_exit(url_stdin, "Link URL: ", "url") {
                Ok(url) => url,
                Err(exit) => return exit,
            };
            let pw = if password {
                match secret_or_exit(false, "Link password: ", "password") {
                    Ok(pw) => Some(pw),
                    Err(exit) => return exit,
                }
            } else {
                None
            };
            cli::access::join_via_link(url, pw).await
        }
        Command::Settings { name } => cli::config::settings(name).await,
        Command::AccountData { key } => cli::config::account_data(key).await,
        Command::SendFile { id, path, mime } => cli::attachments::send_file(id, path, mime).await,
        Command::Avatar { action } => match action {
            AvatarCommand::Get {
                user: Some(user),
                size,
                out,
                ..
            } => cli::avatar::get_user(user, size, out).await,
            AvatarCommand::Get { out, .. } => cli::avatar::get_team(out).await,
            AvatarCommand::Upload { path } => cli::avatar::upload(path).await,
            AvatarCommand::Remove => cli::avatar::remove().await,
        },
        Command::Ping { id, repeated } => cli::timeline::ping(id, repeated).await,
        Command::CaseSet {
            id,
            case_ref,
            external_ref,
            title,
            case_type,
            state,
            detail,
            assignee,
            due_ms,
            priority,
            authority,
            ext,
        } => {
            cli::case::case_set(cli::case::CaseSetArgs {
                room_id: id,
                case_ref,
                external_ref,
                title,
                case_type,
                state,
                detail,
                assignee,
                due_ms,
                priority,
                authority,
                ext,
            })
            .await
        }
        Command::CaseShow { id } => cli::case::case_show(id).await,
        Command::Task { action } => match action {
            TaskCommand::Add {
                id,
                title,
                description,
                assignee,
                due,
                due_ms,
                priority,
                no_fallback,
                fallback,
            } => match cli::resolve_due(due, due_ms) {
                Err(e) => Err(e),
                Ok(due_at_ms) => {
                    let draft = kupferdraht::timeline::TaskDraft {
                        title,
                        description,
                        assignee,
                        due_at_ms,
                        priority: priority.map(cli::task::PriorityArg::into_core),
                    };
                    cli::task::add(id, draft, cli::task::fallback_mode(fallback, no_fallback)).await
                }
            },
            TaskCommand::List {
                id,
                mine,
                delegated,
            } => match (id, mine, delegated) {
                (Some(id), _, _) => cli::task::list(id).await,
                (None, true, _) => cli::task::list_mine().await,
                (None, _, true) => cli::task::list_delegated().await,
                (None, false, false) => Err(kupferdraht::KupferdrahtError::InvalidInput(
                    "task list: pass --id <room>, --mine, or --delegated".into(),
                )),
            },
            TaskCommand::Move {
                id,
                task,
                after,
                before,
                no_fallback,
                fallback,
            } => {
                cli::task::move_task(
                    id,
                    task,
                    after,
                    before,
                    cli::task::fallback_mode(fallback, no_fallback),
                )
                .await
            }
            TaskCommand::Done {
                id,
                task,
                no_fallback,
                fallback,
            } => cli::task::done(id, task, cli::task::fallback_mode(fallback, no_fallback)).await,
            TaskCommand::Assign {
                id,
                task,
                user,
                no_fallback,
                fallback,
            } => {
                cli::task::assign(
                    id,
                    task,
                    user,
                    cli::task::fallback_mode(fallback, no_fallback),
                )
                .await
            }
            TaskCommand::Edit {
                id,
                task,
                title,
                description,
                assignee,
                due,
                due_ms,
                priority,
                status,
                no_fallback,
                fallback,
            } => match cli::resolve_due(due, due_ms) {
                Err(e) => Err(e),
                Ok(due_at_ms) => {
                    let patch = kupferdraht::timeline::TaskPatch {
                        title,
                        description,
                        assignee,
                        due_at_ms,
                        priority: priority.map(cli::task::PriorityArg::into_core),
                        status: status.map(cli::task::StatusArg::into_core),
                        sort_key: None,
                    };
                    cli::task::edit(
                        id,
                        task,
                        patch,
                        cli::task::fallback_mode(fallback, no_fallback),
                    )
                    .await
                }
            },
            TaskCommand::Mark { id, clear } => cli::task::mark(id, clear).await,
        },
        Command::Location {
            id,
            lat,
            lon,
            name,
            zoom,
        } => cli::timeline::location(id, lat, lon, name, zoom).await,
        Command::DownloadAttachment {
            message,
            id,
            save_to,
        } => cli::attachments::download_attachment(message, id, save_to).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kupferdraht-cli error: {e}");
            ExitCode::from(cli::exit_code_for(&e))
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::Cli;

    fn argv<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
        let mut v = base.to_vec();
        v.extend_from_slice(extra);
        v
    }

    /// Step 137 (M1), Step 162: the SSO callback carries a session of its
    /// own — as an argument it lands in `ps` and the shell history.
    /// `sso callback` reads it from stdin (`--callback-stdin`) or prompts on
    /// the TTY.
    #[test]
    fn sso_callback_takes_the_url_from_stdin_or_the_prompt_never_from_argv() {
        let base = [
            "kupferdraht-cli",
            "sso",
            "callback",
            "--api-url",
            "https://backend.example",
        ];
        assert!(
            Cli::try_parse_from(argv(
                &base,
                &["--callback", "wire-kupferdraht://sso?credential=x"]
            ))
            .is_err(),
            "--callback must be refused"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &["--callback-stdin"])).is_ok(),
            "--callback-stdin must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &[])).is_ok(),
            "without a flag the callback is prompted"
        );
    }

    /// Step 162: `sso url` takes one redirect and an optional provider —
    /// without one, the backend's default.
    #[test]
    fn sso_url_takes_one_redirect_and_an_optional_provider() {
        let base = [
            "kupferdraht-cli",
            "sso",
            "url",
            "--api-url",
            "https://backend.example",
        ];
        assert!(
            Cli::try_parse_from(argv(&base, &[])).is_ok(),
            "without a provider the backend's default is taken"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &["--provider", "p"])).is_ok(),
            "--provider must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &["--redirect", "wire-app://sso"])).is_ok(),
            "--redirect must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &["--success-redirect", "wire-app://ok"])).is_err(),
            "one redirect, not a pair"
        );
    }

    /// Step 162: `typing --id <room>` starts and, `--seconds` later, stops —
    /// a stop sends only after a start of the same process; the email
    /// change is `email-change`.
    #[test]
    fn typing_and_email_change_parse() {
        let typing = ["kupferdraht-cli", "typing", "--id", "room@example.test"];
        assert!(Cli::try_parse_from(typing).is_ok(), "typing must parse");
        assert!(
            Cli::try_parse_from(argv(&typing, &["--seconds", "5"])).is_ok(),
            "typing --seconds must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&typing, &["--stop"])).is_err(),
            "a stop on its own would send nothing"
        );
        assert!(
            Cli::try_parse_from([
                "kupferdraht-cli",
                "email-change",
                "--email",
                "a@example.test"
            ])
            .is_ok(),
            "email-change must parse"
        );
    }

    /// The same for `join-via-link`'s URL, which carries the link's secret:
    /// `--url-stdin` or the prompt, `-p` keeps prompting for the link's
    /// password.
    #[test]
    fn join_via_link_takes_the_url_from_stdin_or_the_prompt_never_from_argv() {
        let base = ["kupferdraht-cli", "join-via-link"];
        for flag in [
            ["--url", "https://link"],
            ["--code", "c0de"],
            ["--key", "k3y"],
        ] {
            assert!(
                Cli::try_parse_from(argv(&base, &flag)).is_err(),
                "{} must be refused",
                flag[0]
            );
        }
        assert!(
            Cli::try_parse_from(argv(&base, &["--url-stdin"])).is_ok(),
            "--url-stdin must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &["--url-stdin", "-p"])).is_ok(),
            "--url-stdin with the password prompt must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &[])).is_ok(),
            "without a flag the URL is prompted"
        );
    }

    /// Step 138: `mark-read --no-receipt` moves the marker without a
    /// `Confirmation`; `mark-unread --id` flags a room by hand.
    #[test]
    fn mark_read_takes_no_receipt_and_mark_unread_takes_the_room() {
        let read = ["kupferdraht-cli", "mark-read", "--message", "m-1"];
        assert!(
            Cli::try_parse_from(argv(&read, &["--no-receipt"])).is_ok(),
            "--no-receipt must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&read, &[])).is_ok(),
            "the receipt stays the default"
        );
        let unread = ["kupferdraht-cli", "mark-unread"];
        assert!(
            Cli::try_parse_from(argv(&unread, &["--id", "r@d"])).is_ok(),
            "mark-unread --id must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&unread, &[])).is_err(),
            "mark-unread needs the room"
        );
    }

    /// Step 169: `login --api-version <n>` offers one API version to the
    /// backend (the smoke pins v14 and v18 in turn); without the flag the
    /// versions Kupferdraht speaks are offered and the highest common one is
    /// taken.
    #[test]
    fn login_takes_an_optional_api_version() {
        let base = [
            "kupferdraht-cli",
            "login",
            "--api-url",
            "https://backend.example",
            "-e",
            "a@example.test",
        ];
        assert!(
            Cli::try_parse_from(argv(&base, &[])).is_ok(),
            "without the flag the version is negotiated"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &["--api-version", "14"])).is_ok(),
            "--api-version must parse"
        );
        assert!(
            Cli::try_parse_from(argv(&base, &["--api-version", "fourteen"])).is_err(),
            "a version is a number"
        );
    }
}
