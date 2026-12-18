# Step 177 — The storage login on a composite of ML-DSA-87 and ECDSA P-384, bound by its subject

**Status: proposed 2026-12-17** (draft, from issue #137 items 1–2). After Step 175 (the
VFS's `Algorithm::MlDsa87EcdsaP384`); merges only once the test stage runs
natrium-token-exchange#14 and sqlite-remote-server#25 (`ES384`, the binding to the
subject).

## Problem

Issue #137 moves Natrium off 256-bit elliptic curves: at least P-384 everywhere, hybrid
with post-quantum algorithms wherever possible (its "Why" names the sources). Two of
Kupferdraht's own keys are on such curves:

- the storage-login key is Ed25519 (`storage/remote/login_key.rs`, ADR-0035 decision 4),
  derived in the browser from the account's seed under the frozen label
  `kupferdraht/v1/storage-login`; the storage server derives the subject that owns the
  account's databases from its public key;
- the token request sends that public key (`{"audience": "storage", "publicKey": …}`,
  `storage/remote/token_exchange.rs`), and the token's `cnf` binding must equal it
  (ADR-0036).

The recovery's OPRF and receipts are Step 178.

## Scope

1. **Phase 1.**
   - The derivation: the ML-DSA-87 key from a 32-byte seed (FIPS 204's internal key
     generation) and the P-384 scalar, each from the account's seed under a new frozen
     HKDF label; how the VFS's tests (`crates/sqlite-remote-vfs/tests/pq_keys/mod.rs`)
     and Siegelkern derive them, so the same seed gives the same subject everywhere.
   - The composite's encoding: `id-MLDSA87-ECDSA-P384-SHA512` of
     draft-ietf-lamps-pq-composite-sigs-19, checked against the VFS's tests; the draft
     version pinned in the code's comment and the ADR.
   - The crates: `ml-dsa` 0.1 and `p384` 0.14 (the `p256` line Kupferdraht has) —
     maturity, audits, advisories, constant time, zeroize on drop of the secret keys
     (G4), licenses.
2. **The key.** `StorageLoginKey` holds the composite and implements the VFS's `Signer`
   for `Algorithm::MlDsa87EcdsaP384`; stored under a new keystore id; the Ed25519 key and
   its label are no longer derived or read.
3. **The token request** sends `subject` (`sqlite_remote_vfs::subject(&signer)`)
   instead of `publicKey`; the `cnf` check follows the subject.
4. **A new subject is a new storage.** The account's databases on the storage server
   start empty and the slot (ADR-0040) is claimed anew; existing test data is dropped,
   there is no migration (nothing is in production). The databases created from here on
   carry Step 176's page size.
5. **Docs:** ADR-0035 (decision 4) and ADR-0036 (the binding) revised + their `rules/`
   files; `THREAT_MODEL.md` (the storage login's algorithm, what stays on 256-bit
   curves); `docs/bindings.md`; `CHANGELOG.md` (BREAKING for a deployment: the browser
   storage starts empty).

## Out of scope

- Wire's MLS cipher suite and the device keys. The messages stay on suite 2 (P-256),
  which Wire sets; under issue #137's premise that is the largest remaining exposure,
  and Kupferdraht cannot change it alone. The threat model says so.
- The recovery (Step 178) and the native TLS (Step 179).

## TDD sketch

- the same seed yields the same composite public key and subject — a known-answer
  vector, shared with the VFS's tests or Siegelkern's where one exists — red;
- a signature verifies with the VFS's verifier for `MlDsa87EcdsaP384` — red;
- the token request carries `subject` and no `publicKey` (httpmock) — red;
- the composite secret is wiped on drop (compile-time `ZeroizeOnDrop` pin) — red;
- the old label is derived nowhere (a test over the label constants).

Smoke: a browser login against the test stage (new token exchange, storage server with
the subject binding); a second browser restores the same seed and finds the same
databases.
