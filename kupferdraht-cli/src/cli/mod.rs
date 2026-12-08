// SPDX-FileCopyrightText: 2026 Schwarz Digits KG
// SPDX-License-Identifier: GPL-3.0-only

//! Shared session / room plumbing reused by every CLI command domain.

use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::Arc;

use kupferdraht::keystore::{FileKeyStore, KeyringStore, SecureKeyStore};
use kupferdraht::storage::Store;
use kupferdraht::{Kupferdraht, KupferdrahtError, Room, SyncSettings};

pub(crate) mod access;
pub(crate) mod attachments;
pub(crate) mod auth;
pub(crate) mod avatar;
pub(crate) mod case;
pub(crate) mod config;
pub(crate) mod devices;
pub(crate) mod resend;
pub(crate) mod rooms;
pub(crate) mod sync;
pub(crate) mod task;
pub(crate) mod timeline;
pub(crate) fn kupferdraht_home() -> Result<PathBuf, KupferdrahtError> {
    if let Ok(home) = std::env::var("KUPFERDRAHT_HOME") {
        return Ok(PathBuf::from(home));
    }
    let base = dirs::data_local_dir()
        .ok_or_else(|| KupferdrahtError::Environment("no data_local_dir available".into()))?;
    Ok(base.join("kupferdraht"))
}

/// Step 156: where `login --ca-file` keeps the backend's certificate
/// authorities in the CLI's home.
const TRUSTED_AUTHORITIES: &str = "trusted-ca.pem";

/// Step 156: the certificate authorities `login --ca-file` kept in the CLI's
/// home, which every command hands the manager; `None` without.
///
/// # Errors
/// `Storage` when the file exists but cannot be read.
pub(crate) fn trusted_authorities(
    home: &std::path::Path,
) -> Result<Option<String>, KupferdrahtError> {
    let path = home.join(TRUSTED_AUTHORITIES);
    match std::fs::read_to_string(&path) {
        Ok(pem) => Ok(Some(pem)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(KupferdrahtError::Storage(format!(
            "{}: {e}",
            path.display()
        ))),
    }
}

/// Step 156: keep `--ca-file`'s certificate authorities in the home.
///
/// # Errors
/// `Storage` when the home or the file cannot be written.
pub(crate) fn remember_trusted_authorities(
    home: &std::path::Path,
    pem: &str,
) -> Result<(), KupferdrahtError> {
    let storage = |e: io::Error| KupferdrahtError::Storage(format!("{}: {e}", home.display()));
    std::fs::create_dir_all(home).map_err(storage)?;
    std::fs::write(home.join(TRUSTED_AUTHORITIES), pem).map_err(storage)
}

pub(crate) fn read_password(from_stdin: bool) -> io::Result<String> {
    read_secret(from_stdin, "Account password: ")
}

/// The password for a device delete: `None` for an empty answer — an
/// account without a password, an SSO user's, sends none (Step 164).
pub(crate) fn read_device_password(from_stdin: bool) -> io::Result<Option<String>> {
    read_secret(
        from_stdin,
        "Account password (empty for an account without one): ",
    )
    .map(optional_password)
}

/// `None` for an empty answer, else the password (Step 164).
fn optional_password(answer: String) -> Option<String> {
    (!answer.is_empty()).then_some(answer)
}

/// A backend's `missing-auth` for a delete without a password, explained:
/// the account has one (Step 164). Every other error passes unchanged.
pub(crate) fn explain_missing_password(err: KupferdrahtError) -> KupferdrahtError {
    match err {
        KupferdrahtError::BackendRejected(msg) if msg.contains("missing-auth") => {
            KupferdrahtError::BackendRejected(format!(
                "{msg} — this account has a password: enter it at the prompt or pass \
                 --password-stdin"
            ))
        }
        other => other,
    }
}

/// A secret from stdin (its first line) or from the TTY with `prompt`,
/// echo off — never from argv (Step 137 for the `zuid` cookie and a
/// link's key, as for passwords).
pub(crate) fn read_secret(from_stdin: bool, prompt: &str) -> io::Result<String> {
    if from_stdin {
        read_secret_line(&mut io::stdin().lock())
    } else {
        rpassword::prompt_password(prompt)
    }
}

/// One line of `reader` — a secret piped on stdin (`--password-stdin`,
/// `--cookie-stdin`, `--key-stdin`): the first line without its line
/// ending, so the newline `echo` or a password manager appends is not
/// part of the secret (Step 137).
pub(crate) fn read_secret_line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The device keystore the CLI hands to [`Kupferdraht`]: the OS keyring in
/// production, or a file-backed store when `KUPFERDRAHT_DEV_KEYSTORE` points
/// at a directory (mirrors the SDK's internal default for the
/// no-`permit_http` path). The file store announces itself with a
/// `WARN` on stderr (the default `RUST_LOG` filter is `warn`) — plaintext
/// key files must never be silent (Step 77).
pub(crate) fn cli_keystore() -> Arc<dyn SecureKeyStore> {
    if let Ok(dir) = std::env::var("KUPFERDRAHT_DEV_KEYSTORE") {
        return Arc::new(FileKeyStore::new(PathBuf::from(dir)));
    }
    Arc::new(KeyringStore::new("kupferdraht"))
}

pub(crate) async fn resume_client() -> Result<Arc<kupferdraht::Client>, KupferdrahtError> {
    let (client, _store) = resume_client_and_store().await?;
    Ok(client)
}

/// Open the device manager on the CLI's home with the CLI's keystore —
/// the one way every command reaches `Kupferdraht` (Step 93: the manager
/// resolves the home id and the cookie label the moment it opens).
pub(crate) fn open_manager() -> Result<Kupferdraht, KupferdrahtError> {
    open_manager_offering(None)
}

/// [`open_manager`], offering the backend only `api_version` when one is
/// given (Step 169: `login --api-version`); `None` offers every version
/// Kupferdraht speaks.
pub(crate) fn open_manager_offering(
    api_version: Option<u32>,
) -> Result<Kupferdraht, KupferdrahtError> {
    let home = kupferdraht_home()?;
    let builder = Kupferdraht::builder().keystore(cli_keystore());
    // Step 156: the authorities `login --ca-file` kept, for every command.
    let builder = match trusted_authorities(&home)? {
        Some(pem) => builder.add_root_certificates(pem),
        None => builder,
    };
    let builder = match api_version {
        Some(version) => builder.api_versions(vec![version]),
        None => builder,
    };
    builder.base_dir(home).build()
}

/// Resume the active account through `Kupferdraht` — the device `GlobalStore`
/// registry picks which account (`active_account`) — and hand the caller
/// back the SDK-opened store via `Client::store()`. Any subsequent direct
/// `store.*` call (`save_session`, `load_rooms`, `load_timeline_events`, …)
/// MUST go through this same handle so it sees the live, keyed connection.
pub(crate) async fn resume_client_and_store()
-> Result<(Arc<kupferdraht::Client>, Arc<dyn Store>), KupferdrahtError> {
    let app = open_manager()?;
    resume_active(&app).await
}

/// The resume half of [`resume_client_and_store`], on an already-open
/// manager — for commands that also read manager-level state (`status`).
pub(crate) async fn resume_active(
    app: &Kupferdraht,
) -> Result<(Arc<kupferdraht::Client>, Arc<dyn Store>), KupferdrahtError> {
    let account_id = app.active_account().await?.ok_or_else(|| {
        KupferdrahtError::InvalidInput(
            "no persisted account — run `kupferdraht-cli login` first".into(),
        )
    })?;
    let client = app.resume(&account_id).await?;
    client.load_rooms_from_store().await?;
    let store = client
        .store()
        .ok_or_else(|| KupferdrahtError::Storage("resume: default store missing".into()))?;
    Ok((client, store))
}

/// Standard prefix for room-targeted CLI commands: resume the client,
/// run `sync_metadata`, look up the requested room. Surfaces the same
/// "room not in cache" error every per-room handler used to inline.
/// `room_id` is echoed back in the return tuple so callers can print
/// it without keeping their own copy around.
pub(crate) async fn resume_with_room(
    room_id: String,
) -> Result<(Arc<kupferdraht::Client>, Arc<Room>, String), KupferdrahtError> {
    let client = resume_client().await?;
    client.sync_once(SyncSettings::default()).await?;
    let room = client
        .room(&room_id)
        .await
        .ok_or_else(|| KupferdrahtError::InvalidInput(format!("room {room_id} not in cache")))?;
    Ok((client, room, room_id))
}

/// Variant of [`resume_with_room`] for message-scoped CLI commands.
/// When the caller did not pass `--id <room>` explicitly, the room is
/// resolved from the message id via [`timeline::resolve_room_for_message`].
pub(crate) async fn resume_with_room_for_message(
    explicit_room_id: Option<String>,
    message_id: &str,
) -> Result<(Arc<kupferdraht::Client>, Arc<Room>, String), KupferdrahtError> {
    let client = resume_client().await?;
    client.sync_once(SyncSettings::default()).await?;
    let room_id = timeline::resolve_room_for_message(&client, explicit_room_id, message_id).await?;
    let room = client
        .room(&room_id)
        .await
        .ok_or_else(|| KupferdrahtError::InvalidInput(format!("room {room_id} not in cache")))?;
    Ok((client, room, room_id))
}

static LOCAL_OFFSET: std::sync::OnceLock<time::UtcOffset> = std::sync::OnceLock::new();

/// Cache the process-local UTC offset — MUST run before the tokio
/// runtime spawns worker threads (`time` refuses the Unix env lookup
/// in a multi-threaded process). Falls back to UTC when the offset
/// cannot be determined.
pub(crate) fn init_local_offset() {
    let offset = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    let _ = LOCAL_OFFSET.set(offset);
}

fn local_offset() -> time::UtcOffset {
    LOCAL_OFFSET.get().copied().unwrap_or(time::UtcOffset::UTC)
}

/// Render a Unix-ms timestamp as RFC 3339 in the process-local offset,
/// truncated to seconds — every human-facing CLI timestamp goes
/// through here. Falls back to the raw number on a (theoretical)
/// out-of-range value.
pub(crate) fn fmt_ms(ms: i64) -> String {
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000) else {
        return ms.to_string();
    };
    let t = t.to_offset(local_offset());
    let Ok(t) = t.replace_nanosecond(0) else {
        return ms.to_string();
    };
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| ms.to_string())
}

/// Parse a human `--due` value into Unix ms. Accepted forms:
/// RFC 3339 (explicit offset or `Z`), `yyyy-mm-ddThh:mm[:ss]` /
/// `yyyy-mm-dd hh:mm[:ss]` (interpreted in the process-local offset),
/// and bare `yyyy-mm-dd` — due by *end* of that local day (23:59:59).
pub(crate) fn parse_due(raw: &str) -> Result<i64, KupferdrahtError> {
    use time::macros::format_description;
    let s = raw.trim();
    assert!(!s.is_empty() || raw.is_empty(), "trim never grows input");
    if let Ok(t) = time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339) {
        return unix_ms(t);
    }
    let datetime_formats = [
        format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
        format_description!("[year]-[month]-[day]T[hour]:[minute]"),
        format_description!("[year]-[month]-[day] [hour]:[minute]:[second]"),
        format_description!("[year]-[month]-[day] [hour]:[minute]"),
    ];
    for format in datetime_formats {
        if let Ok(t) = time::PrimitiveDateTime::parse(s, format) {
            return unix_ms(t.assume_offset(local_offset()));
        }
    }
    if let Ok(d) = time::Date::parse(s, format_description!("[year]-[month]-[day]")) {
        let end_of_day = d
            .with_hms(23, 59, 59)
            .map_err(|e| KupferdrahtError::InvalidInput(format!("--due: {e}")))?;
        return unix_ms(end_of_day.assume_offset(local_offset()));
    }
    Err(KupferdrahtError::InvalidInput(format!(
        "--due: cannot parse {raw:?} — use ISO 8601: yyyy-mm-dd, \
         yyyy-mm-ddThh:mm[:ss], or RFC 3339 with offset/Z"
    )))
}

/// Resolve the two due-date CLI inputs (`--due` ISO / `--due-ms` raw)
/// into the library's Unix-ms form. clap guarantees mutual exclusion.
pub(crate) fn resolve_due(
    due: Option<String>,
    due_ms: Option<i64>,
) -> Result<Option<i64>, KupferdrahtError> {
    match due {
        Some(s) => parse_due(&s).map(Some),
        None => Ok(due_ms),
    }
}

fn unix_ms(t: time::OffsetDateTime) -> Result<i64, KupferdrahtError> {
    i64::try_from(t.unix_timestamp_nanos() / 1_000_000)
        .map_err(|_| KupferdrahtError::InvalidInput("--due: timestamp out of range".into()))
}

/// Process exit code for a failed command: `AccountLocked` (Step 85) —
/// another Kupferdraht process is inside the account's critical section for a
/// few milliseconds — is retryable and gets its own code (3);
/// `KeyUnavailable` (Step 96, ADR-0029) — a database exists but the
/// keystore returns no key for it — gets 4: retry after unlocking the
/// keystore, or recover by hand. Everything else is 1.
pub(crate) fn exit_code_for(err: &KupferdrahtError) -> u8 {
    match err {
        KupferdrahtError::AccountLocked(_) => 3,
        KupferdrahtError::KeyUnavailable(_) => 4,
        _ => 1,
    }
}

pub(crate) fn parse_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub(crate) fn prefix(s: &str, n: usize) -> String {
    let take = s.chars().take(n).collect::<String>();
    if s.chars().count() > n {
        format!("{take}…")
    } else {
        take
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    /// Step 164: an empty answer is no password; anything else is the password.
    #[test]
    fn an_empty_answer_is_no_password() {
        assert_eq!(optional_password(String::new()), None);
        assert_eq!(optional_password("pw".into()), Some("pw".into()));
    }

    /// Step 164: `missing-auth` says how to give the password; another
    /// refusal stays as the backend put it.
    #[test]
    fn a_missing_password_is_explained() {
        let missing = explain_missing_password(KupferdrahtError::BackendRejected(
            "403 missing-auth: Re-authentication via password required".into(),
        ));
        let wrong = explain_missing_password(KupferdrahtError::BackendRejected(
            "403 invalid-credentials: Authentication failed".into(),
        ));

        assert!(
            matches!(&missing, KupferdrahtError::BackendRejected(msg) if msg.contains("--password-stdin")),
            "{missing:?}"
        );
        assert!(
            matches!(&wrong, KupferdrahtError::BackendRejected(msg) if msg == "403 invalid-credentials: Authentication failed"),
            "{wrong:?}"
        );
    }

    // LOCAL_OFFSET stays unset in tests, so `local_offset()` falls
    // back to UTC — naive inputs are deterministic here.

    /// Step 156: `--ca-file`'s authorities survive into the next command.
    #[test]
    fn trusted_authorities_round_trip_through_the_home() {
        let home = std::env::temp_dir().join(format!("kd-cli-ca-{}", std::process::id()));
        std::fs::create_dir_all(&home).expect("home");
        let pem = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";

        assert_eq!(trusted_authorities(&home).expect("read"), None);
        remember_trusted_authorities(&home, pem).expect("write");
        let read = trusted_authorities(&home).expect("read");
        std::fs::remove_dir_all(&home).ok();

        assert_eq!(read.as_deref(), Some(pem));
    }

    fn ms(t: time::OffsetDateTime) -> i64 {
        i64::try_from(t.unix_timestamp_nanos() / 1_000_000).expect("in range")
    }

    #[test]
    fn parse_due_accepts_rfc3339_with_zone() {
        assert_eq!(
            parse_due("2026-07-20T15:00:00Z").expect("zulu"),
            ms(datetime!(2026-07-20 15:00 UTC))
        );
        assert_eq!(
            parse_due("2026-07-20T15:00:00+02:00").expect("offset"),
            ms(datetime!(2026-07-20 13:00 UTC))
        );
    }

    #[test]
    fn parse_due_naive_datetime_uses_process_offset() {
        for input in [
            "2026-07-20T15:00",
            "2026-07-20T15:00:00",
            "2026-07-20 15:00",
            "2026-07-20 15:00:00",
        ] {
            assert_eq!(
                parse_due(input).expect(input),
                ms(datetime!(2026-07-20 15:00 UTC)),
                "{input}"
            );
        }
    }

    #[test]
    fn parse_due_bare_date_means_end_of_day() {
        assert_eq!(
            parse_due("2026-07-20").expect("date"),
            ms(datetime!(2026-07-20 23:59:59 UTC))
        );
    }

    #[test]
    fn parse_due_rejects_garbage() {
        for input in ["soon", "20.07.2026", "2026-13-01", "1753000000000"] {
            assert!(parse_due(input).is_err(), "{input} must not parse");
        }
    }

    #[test]
    fn account_locked_exits_3_key_unavailable_4_everything_else_1() {
        assert_eq!(
            exit_code_for(&KupferdrahtError::AccountLocked(
                "account alice (pid 1)".into()
            )),
            3
        );
        assert_eq!(
            exit_code_for(&KupferdrahtError::KeyUnavailable("kupferdraht.db".into())),
            4
        );
        assert_eq!(exit_code_for(&KupferdrahtError::Storage("x".into())), 1);
        assert_eq!(exit_code_for(&KupferdrahtError::SessionExpired), 1);
    }

    #[test]
    fn fmt_ms_renders_rfc3339_seconds() {
        assert_eq!(fmt_ms(0), "1970-01-01T00:00:00Z");
        let t = ms(datetime!(2026-07-20 13:00 UTC));
        assert_eq!(fmt_ms(t), "2026-07-20T13:00:00Z");
        // sub-second precision is truncated for display
        assert_eq!(fmt_ms(t + 828), "2026-07-20T13:00:00Z");
    }

    #[test]
    fn fmt_ms_round_trips_through_parse_due() {
        let t = ms(datetime!(2026-07-20 13:00 UTC));
        assert_eq!(parse_due(&fmt_ms(t)).expect("round trip"), t);
    }

    /// Step 137 (M1): a secret on stdin is its first line, without the
    /// line ending — what `echo` or a password manager pipes; a second
    /// line is not part of it.
    #[test]
    fn a_secret_from_stdin_is_its_first_line_without_the_line_ending() {
        let mut piped = std::io::Cursor::new("zuid-value\r\nsecond line\n");
        assert_eq!(read_secret_line(&mut piped).expect("read"), "zuid-value");
        let mut bare = std::io::Cursor::new("zuid-value");
        assert_eq!(read_secret_line(&mut bare).expect("read"), "zuid-value");
    }
}
