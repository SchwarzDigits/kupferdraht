// SPDX-FileCopyrightText: 2026 Schwarz Digits KG
// SPDX-License-Identifier: GPL-3.0-only

//! The HTTP mocks of a full login, `httpmock` only — shared by the
//! integration tests (`tests/common`) and, through `#[path]`, by the
//! crate's own unit tests (Step 110a).
#![allow(dead_code)]

use httpmock::Method::{GET, POST, PUT};
use httpmock::{Mock, MockServer};

/// The `GET /self` body of the shared login.
const SELF_BODY: &str = r#"{"id":"user-uuid","qualified_id":{"id":"user-uuid","domain":"example.test"},"handle":"alice","name":"Alice Example","email":"alice@example.test"}"#;

/// Authentication: api-version → login → self.
pub fn mount_login(server: &MockServer) {
    mount_login_with_self(server, SELF_BODY);
}

/// [`mount_login`] with the caller's `GET /self` body.
pub fn mount_login_with_self(server: &MockServer, self_body: &str) {
    mount_login_with_self_v(server, 14, &[14], self_body);
}

/// [`mount_login`] on API `version`, the backend advertising `supported`
/// (Step 169: v14 and v18, negotiated).
pub fn mount_login_v(server: &MockServer, version: u32, supported: &[u32]) {
    mount_login_with_self_v(server, version, supported, SELF_BODY);
}

/// [`mount_login_v`] with the caller's `GET /self` body.
pub fn mount_login_with_self_v(
    server: &MockServer,
    version: u32,
    supported: &[u32],
    self_body: &str,
) {
    let discovery = format!(r#"{{"supported":{supported:?},"development":[]}}"#);
    server.mock(move |when, then| {
        when.method(GET).path("/api-version");
        then.status(200)
            .header("content-type", "application/json")
            .body(discovery.clone());
    });
    server.mock(move |when, then| {
        when.method(POST).path(format!("/v{version}/login"));
        then.status(200)
            .header("content-type", "application/json")
            .header("set-cookie", "zuid=test; HttpOnly; Secure; Path=/access")
            .body(r#"{"access_token":"initial.jwt.token","token_type":"Bearer","expires_in":900,"user":"user-uuid"}"#);
    });
    let self_body = self_body.to_owned();
    server.mock(move |when, then| {
        when.method(GET).path(format!("/v{version}/self"));
        then.status(200)
            .header("content-type", "application/json")
            .body(self_body.clone());
    });
}

/// Device registration: clients (POST) → clients (PUT) → access →
/// mls/key-packages → mls/public-keys. Returns the `POST /clients` mock so
/// a test can count registrations.
pub fn mount_device_registration(server: &MockServer) -> Mock<'_> {
    mount_device_registration_v(server, 14)
}

/// [`mount_device_registration`] on API `version`.
pub fn mount_device_registration_v(server: &MockServer, version: u32) -> Mock<'_> {
    let register = server.mock(move |when, then| {
        when.method(POST).path(format!("/v{version}/clients"));
        then.status(201)
            .header("content-type", "application/json")
            .body(r#"{"id":"new-client-id","type":"permanent"}"#);
    });
    server.mock(move |when, then| {
        when.method(PUT)
            .path(format!("/v{version}/clients/new-client-id"));
        then.status(200);
    });
    server.mock(move |when, then| {
        when.method(POST)
            .path(format!("/v{version}/access"))
            .query_param("client_id", "new-client-id")
            .header("cookie", "zuid=test");
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"access_token":"rebound.jwt.token","token_type":"Bearer","expires_in":900,"user":"user-uuid"}"#);
    });
    server.mock(move |when, then| {
        when.method(POST)
            .path(format!("/v{version}/mls/key-packages/self/new-client-id"));
        then.status(201);
    });
    server.mock(move |when, then| {
        when.method(GET).path(format!("/v{version}/mls/public-keys"));
        then.status(200)
            .header("content-type", "application/json")
            .body(r#"{"removal":{"ed25519":"ZWQ=","ecdsa_secp256r1_sha256":"cDI1Ng==","ecdsa_secp384r1_sha384":"cDM4NA==","ecdsa_secp521r1_sha512":"cDUyMQ=="}}"#);
    });
    register
}

/// The eight mocks of a full login flow: [`mount_login`] and
/// [`mount_device_registration`].
pub fn mount_full_login_flow(server: &MockServer) {
    mount_login(server);
    mount_device_registration(server);
}

/// [`mount_full_login_flow`] on API `version`, the backend advertising
/// `supported` (Step 169).
pub fn mount_full_login_flow_v(server: &MockServer, version: u32, supported: &[u32]) {
    mount_login_v(server, version, supported);
    mount_device_registration_v(server, version);
}
