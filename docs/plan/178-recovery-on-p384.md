# Step 178 — Recovery on P-384: the OPRF and the receipts

**Status: proposed 2026-12-17** (draft, from issue #137 item 3). Ships in one step with
natrium-pin-service#17: existing recovery data stops opening, so Kupferdraht and the PIN
service change together.

## Problem

The recovery data seals the account's seed with a PIN (Step 112, ADR-0035):

- `recovery/oprf.rs` runs RFC 9497 in mode OPRF with the suite `P256-SHA256` (the PIN
  service's), through `voprf-ng` over `p256`;
- `recovery/receipt.rs` (Step 124) derives each seed's receipt key pair with
  `DeriveKeyPair` of `P256-SHA256` and signs receipts with ECDSA over P-256.

Issue #137 moves both to P-384.

## Scope

1. **Phase 1.** Whether `voprf-ng` offers RFC 9497's `P384-SHA384` on `p384` 0.14, and
   what else moves with it; the PIN service's protocol for the new suite, the receipt
   curve, its labels and the version it answers; RFC 9497 Appendix A's `P384-SHA384`
   vectors.
2. **The OPRF** on `P384-SHA384`: the blinded element and the evaluation in compressed
   SEC1 of P-384, the finalized output as the suite defines it.
3. **The receipts** on ECDSA P-384 with SHA-384, the key pair from `DeriveKeyPair` of
   `P384-SHA384`, under the labels the PIN service defines (versioned, not the `v1`
   ones).
4. **The recovery data's version** rises; the previous version is refused with a typed
   error, not read under the new suite. No migration (nothing is in production).
5. **Docs:** ADR-0035 (the recovery part) revised + `rules/0035`; `THREAT_MODEL.md`;
   `docs/bindings.md` (`checkRecoveryData` and the restore errors); `CHANGELOG.md`
   (BREAKING).

## Out of scope

- The storage login (Step 177); the PIN service's server side.

## TDD sketch

- RFC 9497's `P384-SHA384` vectors in mode OPRF pass — red;
- the PIN service's interop values for blind, evaluate and finalize — red;
- the receipt key a seed yields matches a known-answer value; a receipt verifies — red;
- data of the previous version is refused with the typed error; the new version
  round-trips — red.

Smoke: export and restore against the test stage's PIN service on the new version; a
wrong PIN counts an attempt, a right one gives it back.
