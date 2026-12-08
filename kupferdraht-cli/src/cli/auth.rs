// SPDX-FileCopyrightText: 2026 Schwarz Digits KG
// SPDX-License-Identifier: GPL-3.0-only

//! `kupferdraht-cli` authentication + session-lifecycle command handlers.

use std::sync::Arc;

use kupferdraht::storage::{
    DeviceRecord, ExternalSenderKey, OwnUserRecord, ServerConfigRecord, SessionRecord,
    StorageEngineInfo, Store,
};
use kupferdraht::{
    Client, ClientBuilder, Kupferdraht, KupferdrahtError, PendingLogin, PurgeOptions, ServerConfig,
    UserId, now_ms,
};

use super::{
    base64_encode, cli_keystore, explain_missing_password, kupferdraht_home, open_manager, prefix,
    read_device_password, resume_active, resume_client,
};

/// Step 156: keep the backend's own certificate authorities in the home
/// before a login, so it and every later command trust them.
fn remember_ca_file(ca_file: Option<std::path::PathBuf>) -> Result<(), KupferdrahtError> {
    let Some(path) = ca_file else {
        return Ok(());
    };
    let pem = std::fs::read_to_string(&path).map_err(|e| {
        KupferdrahtError::InvalidInput(format!("--ca-file {}: {e}", path.display()))
    })?;
    super::remember_trusted_authorities(&kupferdraht_home()?, &pem)
}

/// The lines `login` and `sso callback` print for the new session.
fn print_session(command: &str, client: &Client) {
    let account = client.account();
    println!("{command} ok");
    println!(
        "  user_id:     {}",
        client.user_id().map_or("—", UserId::as_str)
    );
    println!("  device_id:   {}", client.device_id().unwrap_or("—"));
    println!("  username:    {}", account.username().unwrap_or("—"));
    println!(
        "  team:        {}",
        team_line(account.team_name(), account.team_id())
    );
    println!("  name:        {}", account.display_name());
    println!(
        "  protocols:   {}",
        protocols_line(account.supported_protocols())
    );
    println!("  api_version: {}", client.api_version());
    println!("  server:      {}", client.server_title());
}

/// The account's protocol list as the backend holds it after the login's
/// declaration (Step 167); `—` for a session logged in before.
fn protocols_line(protocols: &[String]) -> String {
    if protocols.is_empty() {
        "—".to_owned()
    } else {
        protocols.join(", ")
    }
}

/// `sso url` (Step 162) — print the URL that starts an SSO login; the
/// browser comes back to `redirect` with the outcome for `sso callback`.
pub(crate) async fn sso_url(
    server: ServerConfig,
    redirect: String,
    provider: Option<String>,
    ca_file: Option<std::path::PathBuf>,
) -> Result<(), KupferdrahtError> {
    remember_ca_file(ca_file)?;
    let app = super::open_manager()?;
    let url = app
        .sso_login_url(server, Some(&redirect), provider.as_deref())
        .await?;
    println!("sso url ok");
    println!("  open this URL in a browser and sign in:");
    println!("    {url}");
    println!();
    println!("The browser then comes back to {redirect}?… — copy that whole URL");
    println!("and run `kupferdraht-cli sso callback` (it asks for the URL).");
    Ok(())
}

/// `sso callback` (Step 162) — log in from the URL the browser came back
/// to, register this device, and persist the account. Mirrors `login`'s
/// phase-2 device registration (including the 7-device-cap recovery).
pub(crate) async fn sso_callback(
    server: ServerConfig,
    callback_url: String,
    delete_device: Option<String>,
    ca_file: Option<std::path::PathBuf>,
) -> Result<(), KupferdrahtError> {
    remember_ca_file(ca_file)?;
    let app = super::open_manager()?;
    let pending = app
        .login_with_sso_callback(server, &callback_url, None)
        .await?;
    let client = match pending.register_device().await {
        Ok(client) => client,
        Err(KupferdrahtError::TooManyDevices) => {
            match recover_device_limit(&pending, delete_device).await? {
                Some(client) => client,
                None => return Ok(()),
            }
        }
        Err(e) => return Err(e),
    };
    print_session("sso callback", &client);
    Ok(())
}

/// `login` — authenticate, register this device and persist the account.
/// `api_version` pins the one Wire API version offered (Step 169); `None`
/// offers every version Kupferdraht speaks.
pub(crate) async fn login(
    server: ServerConfig,
    email: String,
    password: String,
    delete_device: Option<String>,
    ca_file: Option<std::path::PathBuf>,
    api_version: Option<u32>,
) -> Result<(), KupferdrahtError> {
    remember_ca_file(ca_file)?;
    // The device manager logs in, registers the account in the device
    // registry (so `accounts` lists it), marks it active, and persists
    // the session — the CLI never constructs the store or keystore beyond
    // handing the manager the device keystore.
    let app = super::open_manager_offering(api_version)?;
    // Phase 1: authenticate. Auth errors (wrong password, missing 2FA)
    // surface here.
    let pending = app.login(server, email, password, None, None).await?;
    // Phase 2: register this device. Wire's per-user device cap surfaces
    // here and is recoverable on the same captured session — no second login.
    let client = match pending.register_device().await {
        Ok(client) => client,
        Err(KupferdrahtError::TooManyDevices) => {
            match recover_device_limit(&pending, delete_device).await? {
                Some(client) => client,
                None => return Ok(()),
            }
        }
        Err(e) => return Err(e),
    };
    print_session("login", &client);
    Ok(())
}

/// Recover from `TooManyDevices` on the same `PendingLogin` — no second
/// login, since the session was captured in phase 1. With `delete_device`,
/// removes that device and retries `register_device` (returns the new
/// `Client`); without it, prints the registered devices and returns `None`
/// so the caller can stop.
pub(crate) async fn recover_device_limit(
    pending: &PendingLogin,
    delete_device: Option<String>,
) -> Result<Option<Arc<Client>>, KupferdrahtError> {
    match delete_device {
        Some(id) => {
            pending.delete_device(&id).await?;
            println!("device-limit: deleted {id}, retrying device registration…");
            Ok(Some(pending.register_device().await?))
        }
        None => {
            println!("device limit reached — too many registered devices. Registered devices:");
            for d in pending.devices().await? {
                println!(
                    "  {}  name={}  model={}",
                    d.device_id,
                    d.display_name.as_deref().unwrap_or("—"),
                    d.model.as_deref().unwrap_or("—"),
                );
            }
            println!("Re-run `login … --delete-device <id>` to free a slot and retry.");
            Ok(None)
        }
    }
}

/// `accounts` — list the accounts registered on this device. Reads the
/// device `GlobalStore` only, so it needs no account unlock.
pub(crate) async fn accounts() -> Result<(), KupferdrahtError> {
    let app = Kupferdraht::open(kupferdraht_home()?, cli_keystore())?;
    let entries = app.accounts().await?;
    if entries.is_empty() {
        println!("no accounts on this device — run `kupferdraht-cli login` first");
        return Ok(());
    }
    let active = app.active_account().await?;
    for entry in &entries {
        let marker = if active.as_deref() == Some(entry.account_id.as_str()) {
            "* "
        } else {
            "  "
        };
        println!("{marker}{}", entry.account_id);
        if let Some(username) = &entry.username {
            println!("    username: {username}");
        }
        if let Some(name) = &entry.display_name {
            println!("    name:     {name}");
        }
        println!("    server:   {}", entry.server);
    }
    Ok(())
}

/// Persist the post-login artefacts a runtime `Client` carries into
/// `kupferdraht.db` so subsequent `kupferdraht-cli` invocations can `resume`
/// without re-entering the password. Shared by `login` (Step 1)
/// and `activate` (Step 16d) since both terminate in the same
/// fully-unlocked `Client` state.
pub(crate) async fn persist_session_state(
    client: &Arc<Client>,
    store: &Arc<dyn Store>,
    server_config: &ServerConfig,
    session_label: Option<String>,
) -> Result<(), KupferdrahtError> {
    let user_id = client
        .user_id()
        .map_or_else(String::new, |u| u.as_str().to_string());
    let device_id = client.device_id().unwrap_or_default().to_string();
    let account = client.account();
    let session = SessionRecord {
        user_id: user_id.clone(),
        device_id: device_id.clone(),
        access_token: client.access_token().unwrap_or_default(),
        refresh_token: client.refresh_token().unwrap_or_default(),
        session_label,
        api_version: client.api_version(),
        access_token_issued_at_ms: now_ms(),
    };
    store.save_session(&session).await?;
    let device = DeviceRecord {
        user_id: user_id.clone(),
        device_id: device_id.clone(),
        mls_public_key: Some(base64_encode(client.mls_signature_public_key())),
    };
    store.save_device(&device).await?;
    store
        .save_own_user(&OwnUserRecord {
            id: user_id,
            username: account.username().map(str::to_string),
            name: account.display_name().to_string(),
            email: account.email().map(str::to_string),
            team_id: account.team_id().map(str::to_string),
            team_name: account.team_name().map(str::to_string),
            avatar_source: account.avatar_source().clone(),
            team_avatar_version: account.team_avatar_version().map(str::to_string),
            supported_protocols: account.supported_protocols().to_vec(),
        })
        .await?;
    store
        .save_server_config(&ServerConfigRecord {
            api_base_url: server_config.api_base_url.clone(),
            websocket_url: server_config.websocket_url.clone(),
            title: server_config.title.clone(),
        })
        .await?;
    let external_sender_key = ExternalSenderKey {
        purpose: "removal".to_string(),
        signature_scheme: "ecdsa_secp256r1_sha256".to_string(),
        public_key: client.external_sender_key().to_vec(),
    };
    store.save_external_sender_key(&external_sender_key).await?;
    Ok(())
}

pub(crate) async fn register(
    server_config: ServerConfig,
    email: String,
    name: String,
    password: String,
) -> Result<(), KupferdrahtError> {
    let storage_root = kupferdraht_home()?;
    std::fs::create_dir_all(&storage_root).map_err(|e| {
        KupferdrahtError::Environment(format!("mkdir {}: {e}", storage_root.display()))
    })?;
    // `register` does not persist anything locally — the PendingClient
    // is in-memory only (CLAUDE.md §What NOT to do). The caller must
    // run `kupferdraht-cli activate --email --code --password-stdin` to
    // complete the loop, after which the regular session state is
    // written by `persist_session_state`.
    let pending = ClientBuilder::new()
        .server(server_config)
        .base_dir(storage_root)
        .register(name, email.clone(), password)
        .await?;
    println!("register ok — account pending activation");
    println!("  user_id: {}", pending.user_id());
    println!("  email:   {}", pending.email());
    println!();
    println!("Next: run");
    println!(
        "  kupferdraht-cli activate --api-url <url> --email {} --code <CODE> [--password-stdin]",
        pending.email()
    );
    println!("once the activation email has arrived.");
    Ok(())
}

pub(crate) async fn activate(
    server_config: ServerConfig,
    email: String,
    code: String,
    password: String,
) -> Result<(), KupferdrahtError> {
    let storage_root = kupferdraht_home()?;
    let client = ClientBuilder::new()
        .server(server_config.clone())
        .base_dir(storage_root)
        .activate(email, code, password)
        .await?;
    let store = client
        .store()
        .ok_or_else(|| KupferdrahtError::Storage("activate: default store missing".into()))?;
    // Step 93: the session row records the home's label it logged in with.
    let session_label = open_manager()?.session_label();
    persist_session_state(&client, &store, &server_config, Some(session_label)).await?;
    let account = client.account();
    println!("activate ok");
    println!(
        "  user_id:     {}",
        client.user_id().map_or("—", UserId::as_str)
    );
    println!("  device_id:   {}", client.device_id().unwrap_or("—"));
    println!("  username:    {}", account.username().unwrap_or("—"));
    println!(
        "  team:        {}",
        team_line(account.team_name(), account.team_id())
    );
    println!("  name:        {}", account.display_name());
    println!("  api_version: {}", client.api_version());
    println!("  server:      {}", client.server_title());
    Ok(())
}

pub(crate) async fn change_password() -> Result<(), KupferdrahtError> {
    let old = rpassword::prompt_password("Current account password: ")
        .map_err(|e| KupferdrahtError::Generic(format!("read current password: {e}")))?;
    let new = rpassword::prompt_password("New password: ")
        .map_err(|e| KupferdrahtError::Generic(format!("read new password: {e}")))?;
    let confirm = rpassword::prompt_password("New password (again): ")
        .map_err(|e| KupferdrahtError::Generic(format!("read new-password confirmation: {e}")))?;
    if new != confirm {
        return Err(KupferdrahtError::InvalidInput(
            "change-password: the two new-password entries do not match".into(),
        ));
    }
    let client = resume_client().await?;
    client.change_password(&old, &new).await?;
    println!("change-password ok");
    println!("  every device's session is now invalidated — other devices must re-login.");
    println!("  this session keeps working until its access token expires (~15 min).");
    Ok(())
}

/// `logout` through the device manager (Step 78): the session ends at the
/// backend and the account is signed out here; the purge flags map onto
/// `PurgeOptions`. The SDK deletes what a purge deletes — the CLI touches
/// no file and no keystore entry itself.
pub(crate) async fn logout(
    purge_device: bool,
    purge_local: bool,
    password_stdin: bool,
) -> Result<(), KupferdrahtError> {
    let app = open_manager()?;
    let (client, _store) = resume_active(&app).await?;
    let account_id = client.account().user_id().as_str().to_owned();
    let device_id = client.device_id().unwrap_or_default().to_string();
    let password = if purge_device {
        read_device_password(password_stdin)
            .map_err(|e| KupferdrahtError::Environment(format!("read password: {e}")))?
    } else {
        None
    };
    let options = PurgeOptions {
        purge_device,
        purge_local,
    };
    app.logout(&client, options, password.as_deref())
        .await
        .map_err(explain_missing_password)?;
    println!("logout ok");
    println!("  account_id:   {account_id}");
    println!("  device_id:    {device_id}");
    println!("  purge_device: {purge_device}");
    println!("  purge_local:  {purge_local}");
    println!("{}", local_state_lines(options));
    Ok(())
}

/// The `logout` local-state lines, truthful for every combination of the
/// purge flags: what stays on this device, what the backend still has, and
/// what the next `login` does. Pure, so the format is unit-tested.
pub(crate) fn local_state_lines(options: PurgeOptions) -> String {
    let local = if options.purge_local {
        "  local state:  forgotten (databases, keys and registry row of the account)"
    } else {
        "  local state:  preserved (signed out; other accounts untouched)"
    };
    let device = if options.purge_device {
        "  device:       deleted at the backend"
    } else {
        "  device:       still registered at the backend"
    };
    let next = if options.purge_device || options.purge_local {
        "  next login:   will register a fresh device + MLS identity"
    } else {
        "  next login:   reuses this device"
    };
    format!("{local}\n{device}\n{next}")
}

/// `account-forget` (Step 78): forget an account on this device without a
/// session — its databases, keystore entries and registry row.
pub(crate) async fn account_forget(account_id: String) -> Result<(), KupferdrahtError> {
    let app = open_manager()?;
    app.forget_account(&account_id).await?;
    println!("account-forget ok");
    println!("  account_id:   {account_id}");
    println!("  local state:  forgotten (databases, keys and registry row of the account)");
    println!(
        "  device:       still registered at the backend (delete it with device-delete from another device)"
    );
    Ok(())
}

pub(crate) async fn status() -> Result<(), KupferdrahtError> {
    // The store is whole-DB-encrypted and opened ready by the
    // provider — there is no separate unlock step. Go through the same
    // `resume_client()` path every other CLI subcommand uses rather
    // than opening the store inline.
    if !kupferdraht_db_exists()? {
        println!("no session persisted — run `kupferdraht-cli login` first");
        return Ok(());
    }
    let app = open_manager()?;
    let (client, store) = resume_active(&app).await?;
    let user_id = client.user_id().map_or("—", UserId::as_str);
    let device_id = client.device_id().unwrap_or("—");
    let access_token = client.access_token().unwrap_or_default();
    let device = store.load_device(user_id, device_id).await?;
    // Step 93: the label the persisted session was logged in with — `—`
    // for a session that predates its home's own label.
    let stored_label = store
        .load_session(user_id)
        .await?
        .and_then(|session| session.session_label);
    let engine = client.storage_engine().await?;
    println!("session:");
    println!("  user_id:                   {user_id}");
    println!("  device_id:                 {device_id}");
    let account = client.account();
    println!(
        "  team:                      {}",
        team_line(account.team_name(), account.team_id())
    );
    println!(
        "  protocols:                 {}",
        protocols_line(account.supported_protocols())
    );
    println!("  api_version:               {}", client.api_version());
    println!("  access_token_prefix:       {}", prefix(&access_token, 12));
    if let Some(dev) = device.as_ref().and_then(|d| d.mls_public_key.as_deref()) {
        println!("  mls_public_key_prefix:     {}", prefix(dev, 16));
    } else {
        println!("  mls_public_key_prefix:     —");
    }
    // Step 95d: the device's MLS thumbprint, grouped as the official apps show it.
    println!(
        "  mls_thumbprint:            {}",
        client.own_device_thumbprint().map_or_else(
            |_| "—".to_owned(),
            |tp| super::rooms::grouped_thumbprint(&tp)
        )
    );
    println!(
        "{}",
        home_lines(app.home_id(), &app.session_label(), stored_label.as_deref())
    );
    println!("{}", storage_line(engine.as_ref()));
    Ok(())
}

/// The `team:` value of the login commands and `status` (Step 143): the name
/// and the id, `—` for what the account does not have. Pure, so the format is
/// unit-tested.
/// Step 152: read the own account and team again and print what it says.
pub(crate) async fn account_refresh() -> Result<(), KupferdrahtError> {
    let client = resume_client().await?;
    client.refresh_account().await?;
    let account = client.account();
    println!("account-refresh ok");
    println!("  display_name:  {}", account.display_name());
    println!("  username:      {}", account.username().unwrap_or("—"));
    println!("  email:         {}", account.email().unwrap_or("—"));
    println!(
        "  team:          {}",
        team_line(account.team_name(), account.team_id())
    );
    Ok(())
}

fn team_line(name: Option<&str>, id: Option<&str>) -> String {
    match (name, id) {
        (Some(name), Some(id)) => format!("{name} ({id})"),
        (None, Some(id)) => format!("— ({id})"),
        _ => "—".to_owned(),
    }
}

/// The `status` home lines (Step 93): the home id, the session label in
/// effect for this home and the label the persisted session was logged in
/// with (`—` for a session that predates Step 93 — it still holds the old
/// shared label on the backend's side until its next login). Pure, so the
/// format is unit-tested.
pub(crate) fn home_lines(home_id: &str, session_label: &str, stored_label: Option<&str>) -> String {
    format!(
        "  {:<27}{home_id}\n  {:<27}{session_label}\n  {:<27}{}",
        "home_id:",
        "session_label:",
        "stored_session_label:",
        stored_label.unwrap_or("—")
    )
}

/// The `status` storage line — engine release, cipher scheme and header
/// mode as the open store reports them (Step 90, ADR-0021), or a neutral
/// note when the backend reports no engine (a custom `StorageProvider`).
/// Pure, so the format is unit-tested.
pub(crate) fn storage_line(engine: Option<&StorageEngineInfo>) -> String {
    match engine {
        Some(info) => format!(
            "storage: {} {} · {} · plaintext header {}",
            info.engine, info.version, info.cipher, info.plaintext_header_size
        ),
        None => "storage: (engine not reported by this backend)".to_owned(),
    }
}

pub(crate) fn kupferdraht_db_exists() -> Result<bool, KupferdrahtError> {
    // Per-account layout: a session is persisted if any account directory
    // exists under `accounts/`.
    let accounts = kupferdraht_home()?.join("accounts");
    Ok(std::fs::read_dir(&accounts)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use kupferdraht::PurgeOptions;
    use kupferdraht::storage::StorageEngineInfo;

    use super::{home_lines, local_state_lines, storage_line, team_line};

    #[test]
    fn team_line_names_what_the_account_has() {
        assert_eq!(
            team_line(Some("Fixture Team"), Some("team-uuid")),
            "Fixture Team (team-uuid)"
        );
        assert_eq!(team_line(None, Some("team-uuid")), "— (team-uuid)");
        assert_eq!(team_line(None, None), "—");
    }

    #[test]
    fn storage_line_names_engine_cipher_and_header_mode() {
        let info = StorageEngineInfo {
            engine: "SQLite3 Multiple Ciphers".into(),
            version: "2.7.1".into(),
            cipher: "chacha20".into(),
            plaintext_header_size: 32,
        };
        assert_eq!(
            storage_line(Some(&info)),
            "storage: SQLite3 Multiple Ciphers 2.7.1 · chacha20 · plaintext header 32"
        );
    }

    #[test]
    fn storage_line_is_neutral_when_the_backend_reports_no_engine() {
        assert_eq!(
            storage_line(None),
            "storage: (engine not reported by this backend)"
        );
    }

    /// Step 93: three aligned lines like the rest of `status`.
    #[test]
    fn home_lines_name_home_id_session_label_and_stored_label() {
        assert_eq!(
            home_lines("0123abcd", "kupferdraht-0123abcd", Some("kupferdraht-old")),
            "  home_id:                   0123abcd\n  \
             session_label:             kupferdraht-0123abcd\n  \
             stored_session_label:      kupferdraht-old"
        );
    }

    /// Step 78: `logout` names what stays here, what the backend keeps and
    /// what the next login does, for every combination of the purge flags.
    #[test]
    fn local_state_lines_name_the_outcome_of_every_purge_combination() {
        let lines = |purge_device, purge_local| {
            local_state_lines(PurgeOptions {
                purge_device,
                purge_local,
            })
        };
        assert_eq!(
            lines(false, false),
            "  local state:  preserved (signed out; other accounts untouched)\n  \
             device:       still registered at the backend\n  \
             next login:   reuses this device"
        );
        assert_eq!(
            lines(true, false),
            "  local state:  preserved (signed out; other accounts untouched)\n  \
             device:       deleted at the backend\n  \
             next login:   will register a fresh device + MLS identity"
        );
        assert_eq!(
            lines(false, true),
            "  local state:  forgotten (databases, keys and registry row of the account)\n  \
             device:       still registered at the backend\n  \
             next login:   will register a fresh device + MLS identity"
        );
        assert_eq!(
            lines(true, true),
            "  local state:  forgotten (databases, keys and registry row of the account)\n  \
             device:       deleted at the backend\n  \
             next login:   will register a fresh device + MLS identity"
        );
    }

    /// A session persisted before Step 93 has no recorded label.
    #[test]
    fn home_lines_show_a_dash_for_a_session_without_a_label() {
        assert!(
            home_lines("0123abcd", "kupferdraht-0123abcd", None)
                .ends_with("stored_session_label:      —")
        );
    }
}
