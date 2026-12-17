// SPDX-FileCopyrightText: 2026 Schwarz Digits KG
// SPDX-License-Identifier: GPL-3.0-only

#![cfg(not(target_arch = "wasm32"))]
//! Step 169 — API v18 beside v14, negotiated (TDD red).
//!
//! Kupferdraht spoke v14 and nothing else. It now offers v14 and v18 and takes
//! the highest version the backend lists too — v18 on Wire 5.38.9 and on the
//! Rust server, v14 where a backend stops there — logs the choice, and lets a
//! builder offer fewer versions (the smoke pins one). Every route carries the
//! negotiated version. `docs/wire/api-v14-v18-differences.md` found no request
//! and no field that changes: what v18 adds is read like v14, a meeting
//! conversation (which v14 hides) is no room, the new event types are skipped,
//! and the one new error shape arrives as a backend rejection with its body.

use std::sync::{Arc, Mutex};

use httpmock::Method::{DELETE, GET, POST};
use httpmock::MockServer;
use kupferdraht::keystore::{InMemoryKeyStore, SecureKeyStore};
use kupferdraht::storage::Store;
use kupferdraht::{Client, ClientBuilder, Kupferdraht, KupferdrahtError, RoomType, SyncSettings};
use tempfile::TempDir;

mod common;
use common::login_mocks;

const DOMAIN: &str = "example.test";
const SELF_USER: &str = "user-uuid";
const BOB: &str = "bob-uuid";
const GROUP_UUID: &str = "4b1ff12e-52a2-4b58-9bf6-1b40e64ae7a2";
const MEETING_UUID: &str = "8c2d6f10-3b4e-4c5d-9e6f-7a8b9c0d1e2f";
const DM_UUID: &str = "1d2e3f40-5a6b-4c7d-8e9f-a0b1c2d3e4f5";
const JSON: (&str, &str) = ("content-type", "application/json");

/// What Wire 5.38.9 advertises under `supported`.
const WIRE_5_38_9: &[u32] = &[
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18,
];

/// A conversation object with `extra` fields appended (`extra` starts with a
/// comma, or is empty).
fn conv_json(uuid: &str, conv_type: u8, name: &str, extra: &str) -> String {
    format!(
        r#"{{
            "qualified_id":{{"id":"{uuid}","domain":"{DOMAIN}"}},
            "type":{conv_type},"protocol":"mls","epoch":1,
            "group_id":"Z3Jw","name":"{name}",
            "members":{{
              "self":{{"qualified_id":{{"id":"{SELF_USER}","domain":"{DOMAIN}"}}}},
              "others":[{{"qualified_id":{{"id":"{BOB}","domain":"{DOMAIN}"}}}}]
            }}{extra}
        }}"#
    )
}

/// The rooms list on API `version`: list-ids, list and list-users
/// (`users_body`); the notifications are mounted by the caller.
fn mount_rooms_v(server: &MockServer, version: u32, convs: &[(&str, String)], users_body: &str) {
    let ids: Vec<String> = convs
        .iter()
        .map(|(uuid, _)| format!(r#"{{"id":"{uuid}","domain":"{DOMAIN}"}}"#))
        .collect();
    let ids_body = format!(
        r#"{{"qualified_conversations":[{}],"has_more":false,"paging_state":"END"}}"#,
        ids.join(",")
    );
    server.mock(move |when, then| {
        when.method(POST)
            .path(format!("/v{version}/conversations/list-ids"));
        then.status(200)
            .header(JSON.0, JSON.1)
            .body(ids_body.clone());
    });
    let found: Vec<String> = convs.iter().map(|(_, json)| json.clone()).collect();
    let list_body = format!(
        r#"{{"found":[{}],"not_found":[],"failed":[]}}"#,
        found.join(",")
    );
    server.mock(move |when, then| {
        when.method(POST)
            .path(format!("/v{version}/conversations/list"));
        then.status(200)
            .header(JSON.0, JSON.1)
            .body(list_body.clone());
    });
    let users_body = users_body.to_owned();
    server.mock(move |when, then| {
        when.method(POST).path(format!("/v{version}/list-users"));
        then.status(200)
            .header(JSON.0, JSON.1)
            .body(users_body.clone());
    });
}

/// `GET /v{version}/notifications` answering `body` for every call.
fn mount_notifications_v(server: &MockServer, version: u32, body: &str) {
    let body = body.to_owned();
    server.mock(move |when, then| {
        when.method(GET).path(format!("/v{version}/notifications"));
        then.status(200).header(JSON.0, JSON.1).body(body.clone());
    });
}

const EMPTY_PAGE: &str = r#"{"notifications":[],"has_more":false}"#;

/// A login through `ClientBuilder`, offering `offered` when given.
async fn login_v(
    server: &MockServer,
    offered: Option<Vec<u32>>,
) -> Result<(Arc<Client>, Arc<dyn Store>), KupferdrahtError> {
    let home = TempDir::new().expect("TempDir");
    let home_path = home.path().to_path_buf();
    let _ = Box::leak(Box::new(home));
    let keystore: Arc<dyn SecureKeyStore> = Arc::new(InMemoryKeyStore::new());
    let mut builder = ClientBuilder::new()
        .server(common::server_config(&server.base_url()))
        .permit_http()
        .base_dir(home_path)
        .keystore(keystore);
    if let Some(versions) = offered {
        builder = builder.api_versions(versions);
    }
    let client = builder
        .login("alice@example.test".into(), "pw".into(), None)
        .await?
        .register_device()
        .await?;
    let store = client.store().expect("client has an SDK-opened store");
    Ok((client, store))
}

async fn sync(client: &Client) {
    client
        .sync_once(SyncSettings::default())
        .await
        .expect("sync_once");
}

// ---- the negotiation ----

/// Wire 5.38.9 lists v0 to v18: the login takes v18 and every later call
/// carries it (no `/v14/` route is mounted here).
#[tokio::test]
async fn a_server_with_v18_is_spoken_to_in_v18() {
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 18, WIRE_5_38_9);
    let (client, _store) = login_v(&server, None).await.expect("login over v18");
    assert_eq!(client.api_version(), 18);

    mount_rooms_v(
        &server,
        18,
        &[(GROUP_UUID, conv_json(GROUP_UUID, 0, "G", ""))],
        r#"{"found":[]}"#,
    );
    mount_notifications_v(&server, 18, EMPTY_PAGE);
    sync(&client).await;
    assert_eq!(
        client.rooms().await.len(),
        1,
        "the rooms refresh ran over v18"
    );
}

/// A backend that stops at v14 is spoken to in v14, as before.
#[tokio::test]
async fn a_server_that_stops_at_v14_is_spoken_to_in_v14() {
    let server = MockServer::start();
    common::mount_full_login_flow(&server);
    let (client, _store) = login_v(&server, None).await.expect("login over v14");
    assert_eq!(client.api_version(), 14);
}

/// The builder may offer fewer versions than Kupferdraht speaks: the smoke
/// pins v14 against a backend that has v18 too.
#[tokio::test]
async fn the_builder_offers_fewer_versions_on_request() {
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 14, &[14, 18]);
    let (client, _store) = login_v(&server, Some(vec![14]))
        .await
        .expect("login pinned to v14");
    assert_eq!(client.api_version(), 14);
}

/// The device manager hands the offered versions to every client it builds.
#[tokio::test]
async fn the_device_manager_passes_the_offered_versions_to_its_clients() {
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 14, &[14, 18]);
    let home = TempDir::new().expect("TempDir");
    let keystore: Arc<dyn SecureKeyStore> = Arc::new(InMemoryKeyStore::new());
    let client = Kupferdraht::builder()
        .base_dir(home.path().to_path_buf())
        .keystore(keystore)
        .permit_http()
        .api_versions(vec![14])
        .build()
        .expect("open the home")
        .login(
            common::server_config(&server.base_url()),
            "alice@example.test".into(),
            "pw".into(),
            None,
            None,
        )
        .await
        .expect("login")
        .register_device()
        .await
        .expect("register device");
    assert_eq!(client.api_version(), 14);
}

/// A version Kupferdraht does not speak is refused before any request.
#[tokio::test]
async fn a_version_kupferdraht_does_not_speak_is_refused_before_a_request() {
    let server = MockServer::start();
    let discovery = server.mock(|when, then| {
        when.method(GET).path("/api-version");
        then.status(200)
            .header(JSON.0, JSON.1)
            .body(r#"{"supported":[14,15,18],"development":[]}"#);
    });
    let err = login_v(&server, Some(vec![15]))
        .await
        .err()
        .expect("v15 is not spoken");
    assert!(
        matches!(err, KupferdrahtError::InvalidInput(_)),
        "expected InvalidInput, got {err:?}"
    );
    discovery.assert_calls(0);
}

/// No version in common is the environment error, naming both lists.
#[tokio::test]
async fn no_common_version_is_an_environment_error_naming_both_sides() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/api-version");
        then.status(200)
            .header(JSON.0, JSON.1)
            .body(r#"{"supported":[15,16,17],"development":[]}"#);
    });
    let err = login_v(&server, None).await.err().expect("no overlap");
    match err {
        KupferdrahtError::Environment(message) => {
            assert!(message.contains("[14, 18]"), "{message}");
            assert!(message.contains("[15, 16, 17]"), "{message}");
        }
        other => panic!("expected the environment error, got {other:?}"),
    }
}

// ---- the choice in the logs ----

/// Minimal capturing `tracing::Subscriber` — records the rendered fields
/// of every event Kupferdraht emits; installed once as the global default
/// (the Step 95a / Step 101 pattern).
#[derive(Default)]
struct CaptureSubscriber {
    events: Arc<Mutex<Vec<String>>>,
}

impl tracing::Subscriber for CaptureSubscriber {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if !event.metadata().target().starts_with("kupferdraht") {
            return;
        }
        let mut rendered = String::new();
        event.record(&mut FieldRenderer(&mut rendered));
        self.events.lock().expect("capture lock").push(rendered);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

struct FieldRenderer<'a>(&'a mut String);

impl tracing::field::Visit for FieldRenderer<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

fn captured_events() -> Arc<Mutex<Vec<String>>> {
    static EVENTS: std::sync::OnceLock<Arc<Mutex<Vec<String>>>> = std::sync::OnceLock::new();
    EVENTS
        .get_or_init(|| {
            let subscriber = CaptureSubscriber::default();
            let events = Arc::clone(&subscriber.events);
            tracing::subscriber::set_global_default(subscriber)
                .expect("the only global subscriber of this test binary");
            events
        })
        .clone()
}

/// The negotiation is logged with the version taken and the backend's list.
#[tokio::test]
async fn the_negotiated_version_is_logged() {
    let events = captured_events();
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 18, WIRE_5_38_9);
    let (client, _store) = login_v(&server, None).await.expect("login over v18");
    assert_eq!(client.api_version(), 18);

    let captured = events.lock().expect("capture lock");
    let logged = captured
        .iter()
        .any(|e| e.contains("api_version=18") && e.contains("supported=[0, 1, 2"));
    assert!(
        logged,
        "no event names the negotiated version and the backend's list: {captured:#?}"
    );
}

// ---- what v18 answers ----

/// `GET /self` gains `type`, every conversation `history`, `list-users`
/// items `app` and `contact_status`: read like v14.
#[tokio::test]
async fn what_v18_adds_is_read_like_v14() {
    let server = MockServer::start();
    login_mocks::mount_login_with_self_v(
        &server,
        18,
        WIRE_5_38_9,
        r#"{"id":"user-uuid","qualified_id":{"id":"user-uuid","domain":"example.test"},
            "handle":"alice","name":"Alice Example","email":"alice@example.test",
            "type":"regular","supported_protocols":["mls"]}"#,
    );
    login_mocks::mount_device_registration_v(&server, 18);
    let (client, _store) = login_v(&server, None).await.expect("login over v18");

    mount_rooms_v(
        &server,
        18,
        &[(
            DM_UUID,
            conv_json(
                DM_UUID,
                2,
                "",
                r#","history":{"depth":"all"},"group_conv_type":null"#,
            ),
        )],
        r#"{"found":[
             {"qualified_id":{"id":"bob-uuid","domain":"example.test"},
              "name":"Bob Example","handle":"bobx","type":"regular",
              "contact_status":{"state":"contactable"},"supported_protocols":["mls"]}
           ]}"#,
    );
    mount_notifications_v(&server, 18, EMPTY_PAGE);
    sync(&client).await;

    let rooms = client.rooms().await;
    assert_eq!(rooms.len(), 1);
    assert_eq!(rooms[0].room_type(), RoomType::DirectMessage);
    let bob = rooms[0].counterpart().expect("the 1:1 has a counterpart");
    assert_eq!(bob.display_name.as_deref(), Some("Bob Example"));
}

/// v14 leaves a meeting conversation out of the list; v18 lists it with
/// `group_conv_type: "meeting"`. It is no room under either (NG-34).
#[tokio::test]
async fn a_meeting_conversation_is_no_room() {
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 18, WIRE_5_38_9);
    let (client, _store) = login_v(&server, None).await.expect("login over v18");
    mount_rooms_v(
        &server,
        18,
        &[
            (GROUP_UUID, conv_json(GROUP_UUID, 0, "G", "")),
            (
                MEETING_UUID,
                conv_json(
                    MEETING_UUID,
                    0,
                    "Standup",
                    r#","group_conv_type":"meeting","history":{"depth":"all"}"#,
                ),
            ),
        ],
        r#"{"found":[]}"#,
    );
    mount_notifications_v(&server, 18, EMPTY_PAGE);
    sync(&client).await;

    let rooms = client.rooms().await;
    assert_eq!(rooms.len(), 1, "the meeting is no room: {rooms:?}");
    assert_eq!(rooms[0].id(), format!("{GROUP_UUID}@{DOMAIN}"));
}

/// From v16 on, with `preventAdminlessGroups` on, the last admin's removal
/// answers `403` with `{"eligible_members": […]}` and no label. The leave
/// fails as a backend rejection carrying that body.
#[tokio::test]
async fn the_adminless_refusal_of_a_leave_is_a_backend_rejection_with_its_reason() {
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 18, WIRE_5_38_9);
    let (client, _store) = login_v(&server, None).await.expect("login over v18");
    mount_rooms_v(
        &server,
        18,
        &[(GROUP_UUID, conv_json(GROUP_UUID, 0, "G", ""))],
        r#"{"found":[]}"#,
    );
    mount_notifications_v(&server, 18, EMPTY_PAGE);
    sync(&client).await;
    let removal = server.mock(|when, then| {
        when.method(DELETE).path(format!(
            "/v18/conversations/{DOMAIN}/{GROUP_UUID}/members/{DOMAIN}/{SELF_USER}"
        ));
        then.status(403)
            .header(JSON.0, JSON.1)
            .body(r#"{"eligible_members":[{"domain":"example.test","id":"bob-uuid"}]}"#);
    });

    let room = client.rooms().await.into_iter().next().expect("the room");
    let err = room.leave().await.expect_err("the leave is refused");

    removal.assert_calls(1);
    match err {
        KupferdrahtError::BackendRejected(message) => {
            assert!(message.contains("403"), "{message}");
            assert!(message.contains("eligible_members"), "{message}");
        }
        other => panic!("expected BackendRejected, got {other:?}"),
    }
}

/// The event types v18 adds (`conversation.history-update`,
/// `conversation.adminless-reminder`, the meeting pair) are skipped; the
/// sync goes on. Events are not versioned, so this holds under v14 too.
#[tokio::test]
async fn the_new_event_types_are_skipped_and_the_sync_goes_on() {
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 18, WIRE_5_38_9);
    let (client, _store) = login_v(&server, None).await.expect("login over v18");
    mount_rooms_v(
        &server,
        18,
        &[(GROUP_UUID, conv_json(GROUP_UUID, 0, "G", ""))],
        r#"{"found":[]}"#,
    );
    let page = format!(
        r#"{{"notifications":[{{"id":"n1","payload":[
            {{"type":"conversation.history-update","time":"2026-11-26T10:00:00.000Z",
              "qualified_from":{{"id":"{BOB}","domain":"{DOMAIN}"}},
              "qualified_conversation":{{"id":"{GROUP_UUID}","domain":"{DOMAIN}"}},
              "data":{{"history":{{"depth":"all"}}}}}},
            {{"type":"conversation.adminless-reminder","time":"2026-11-26T10:00:01.000Z",
              "qualified_from":{{"id":"{BOB}","domain":"{DOMAIN}"}},
              "qualified_conversation":{{"id":"{GROUP_UUID}","domain":"{DOMAIN}"}},
              "data":{{"deletion_scheduled_for":"2026-12-03T10:00:01.000Z"}}}},
            {{"type":"conversation.delete-meeting","time":"2026-11-26T10:00:02.000Z",
              "qualified_from":{{"id":"{BOB}","domain":"{DOMAIN}"}},
              "qualified_conversation":{{"id":"{MEETING_UUID}","domain":"{DOMAIN}"}},
              "data":{{}}}}
        ]}}],"has_more":false,"time":"2026-11-26T10:00:03.000Z"}}"#
    );
    mount_notifications_v(&server, 18, &page);

    sync(&client).await;

    assert_eq!(
        client.rooms().await.len(),
        1,
        "the room stands, nothing else was made"
    );
}

/// A feature key v18 adds (`preventAdminlessGroups`) becomes a server
/// setting row like every other key — the fetch is generic (ADR-0012).
#[tokio::test]
async fn a_feature_key_v18_adds_is_a_setting_row_like_any_other() {
    let server = MockServer::start();
    login_mocks::mount_full_login_flow_v(&server, 18, WIRE_5_38_9);
    server.mock(|when, then| {
        when.method(GET).path("/v18/feature-configs");
        then.status(200).header(JSON.0, JSON.1).body(
            r#"{"mls":{"status":"enabled","lockStatus":"unlocked","config":{
                   "defaultCipherSuite":2,"allowedCipherSuites":[2],"defaultProtocol":"mls",
                   "supportedProtocols":["mls"],"protocolToggleUsers":[]}},
                "preventAdminlessGroups":{"status":"disabled","lockStatus":"locked","config":{
                   "deletionTimeoutDuration":"P7D","promotionStrategy":"random"}}}"#,
        );
    });
    let (client, _store) = login_v(&server, None).await.expect("login over v18");

    let row = client
        .server_setting("preventAdminlessGroups")
        .await
        .expect("read the settings")
        .expect("a row for the v18 key");
    assert_eq!(row.status.as_deref(), Some("disabled"));
    assert!(row.config_json.contains("P7D"), "{}", row.config_json);
}
