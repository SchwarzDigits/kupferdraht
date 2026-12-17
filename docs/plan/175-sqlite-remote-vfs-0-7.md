# Step 175 — sqlite-remote-vfs 0.7.2, and the one own copyleft component beside Kupferdraht

**Status: proposed 2026-12-17** (draft, from issue #136 item 1). The precondition of
Step 176 (exclusive locking) and Step 177 (the composite login algorithm). Decision D1
below decided by Volker on 2026-12-17.

## Problem

Kupferdraht pins sqlite-remote-vfs 0.6.0 (`rev = "8e4e7e2"`, a wasm32-only dependency
of `kupferdraht-core`). 0.7.2 brings what Steps 176 and 177 need:

- WAL is refused in exclusive locking mode too, in both orders; before 0.7.2 a WAL
  request after `EXCLUSIVE` takes effect, the WAL stays in memory and a crash leaves a
  database that no longer opens;
- on-demand loading reads behind the block asked for, and the first request goes right
  behind the login proof (one round trip less per connection);
- `Algorithm::MlDsa87EcdsaP384`, the composite login algorithm of Step 177.

Since the issue, 0.7.3 to 0.7.5 have shipped: the blocks a local copy lacks are fetched,
caches sit under the server's cache scope and are checked by the database's `data_id`,
and the application names the browser cache's namespace and can delete the cache
without a login. Phase 1 picks the tag.

Since 0.7.0 the VFS and `sqlite-remote-protocol` are **AGPL-3.0-only** (0.6.0 and
earlier stay Apache-2.0). `deny.toml` and `about.toml` refuse the upgrade as they
stand, `deny.toml` still calls the VFS Apache-2.0 (Step 111's comment), and ADR-0016,
`deny.toml` and `README.md` state that Kupferdraht is the only copyleft component in
the combined work. A VFS and a server of the same minor version work together; VFS 0.6
against a 0.7 server is outside that promise and untested.

## Scope

1. **Phase 1.** The changes from 0.6.0 to 0.7.2 at both `Config` sites
   (`storage/browser.rs`, the local mode; `storage/remote/server.rs`, the server mode)
   and in `RemoteVfs`'s API; who upgrades the storage server on the test stage to 0.7,
   and when — the merge waits for it.
2. **The manifest.** sqlite-remote-vfs (and through it sqlite-remote-protocol) on the
   0.7.2 tag; `Cargo.lock`, `THIRD-PARTY-NOTICES`, `docs/THIRD_PARTY_LICENSES.html`
   (the AGPL text joins them).
3. **The license (D1, decided by Volker on 2026-12-17: accepted).** Allowed by a
   per-crate exception, not by widening the allow-list, so any other AGPL crate still
   blocks the build:
   - `deny.toml`: a `[[licenses.exceptions]]` entry each for `sqlite-remote-vfs` and
     `sqlite-remote-protocol` with `AGPL-3.0-only`; the Apache-2.0 comments corrected;
   - `about.toml`: the same, in step with `deny.toml`;
   - ADR-0016 revised (+ `rules/0016`): the rights to both stay within the Schwarz
     Group — the Siegelkern and the SchwarzDigits organisations belong to it — so the
     combination is its own decision; the exception reaches the browser build only (the VFS is a
     wasm32 dependency, native builds carry no AGPL code); what it means for an
     embedder outside Schwarz Digits that ships the browser build;
   - `README.md`'s licensing paragraph says the same in one sentence.
4. **Behaviour unchanged.** Loading and memory stay `Load::Preload` and
   `Memory::Unlimited`, no new PRAGMA: tuning is Step 176's.
5. **Docs:** `docs/bindings.md` (the browser storage's VFS version), `CHANGELOG.md`.

## Out of scope

- The tuning of Step 176 and the login algorithm of Step 177.
- The storage server's own optimisations (0.7.5–0.7.7): nothing for Kupferdraht beyond
  the server pairing.

## TDD sketch

- the browser suite green on 0.7.2 (`step_108_remote_vfs_spike`, the storage and
  takeover suites, `refuse_plaintext` at both sites);
- `third_party_notices` names the AGPL crates with their license; `cargo deny check`
  passes with the two exceptions and nothing wider.

Smoke: the browser suite (local mode); the server mode against the test stage's
storage server on 0.7, a takeover and a reopen.
