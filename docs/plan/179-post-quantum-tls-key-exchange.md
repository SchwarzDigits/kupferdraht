# Step 179 — A post-quantum key exchange on the native TLS paths

**Status: proposed 2026-12-17** (draft, from Dependabot's PR #138 and issue #137's
premise). Revises ADR-0044's provider clause; decision D4 (the provider) is Volker's,
after phase 1.

## Problem

Kupferdraht's native TLS runs on rustls with the `ring` provider (ADR-0044): reqwest's
`rustls-tls` and the WebSocket's own configuration (`wire/tls.rs`). `ring` has no ML-KEM,
so the key exchange is X25519 or a NIST curve only:

- under issue #137's premise a recorded session can be decrypted later ("harvest now,
  decrypt later"): access and refresh tokens, the login body, every answer of the
  backend; message content is MLS-protected inside it;
- rustls 0.23.48 deprecates `rustls::crypto::ring::default_provider` ("no support for
  post-quantum algorithms"). Under `#![deny(warnings)]` that is a build error
  (`wire/tls.rs:123`), so Dependabot's weekly group (PR #138) cannot pass, and an
  `#[allow]` is not an option.

The browser's TLS is the browser's own and out of scope.

## Scope

1. **Phase 1 (the basis of D4).**
   - The providers: `aws-lc-rs` (rustls offers `X25519MLKEM768` with it by default) —
     its C and assembly build for Linux, macOS, Android (cargo-ndk) and iOS, on the CI
     runners, and its declared licenses against `deny.toml`'s allow-list and
     GPL-3.0-only (the notices it would add); a pure-Rust provider with ML-KEM, if one
     is fit for production; staying on `ring` is no option past rustls 0.23.48.
   - How reqwest 0.12 takes the provider (`rustls-tls` selects `ring`; a feature without
     a provider plus an installed one), so there is one provider in the graph.
   - Which key-exchange groups the backends offer, with a valid handshake that offers
     `X25519MLKEM768`: Wire 5.38.9 (server 4), the Rust server, the token exchange, the
     storage server; a group they do not offer falls back to X25519, which the step
     records rather than refuses.
2. **The provider** D4 chooses, on reqwest and the WebSocket alike; `ring` out of the
   graph where nothing else pulls it.
3. **Docs:** ADR-0044 revised + `rules/0044`; CLAUDE.md's Stack line and its TLS
   exception; `THREAT_MODEL.md` (the transport's key exchange); `docs/bindings.md` (build
   requirements a C provider adds); `CHANGELOG.md`.

**Until the step lands** (proposed, Volker's call): `.github/dependabot.yml` ignores
`rustls` from 0.23.48 on, so the weekly group can pass.

## Out of scope

- The browser's TLS; the certificate trust of ADR-0044, which stays as it is.

## TDD sketch

- the TLS configuration of reqwest and of the WebSocket offers `X25519MLKEM768` first —
  red;
- the deprecated call is gone (the build under `deny(warnings)` with rustls ≥ 0.23.48);
- `tls_tests` unchanged: an own authority is trusted, an unknown one is
  `CertificateRejected`.

Smoke: login and sync against server 4 and the Rust stack; the negotiated group logged
per backend into `docs/observations.md`.
