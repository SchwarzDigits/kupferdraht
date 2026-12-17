# Step 169 — API v18 beside v14, negotiated

**Status: MERGED 2026-12-17** — commit `14f2814` (PR #135, merge `a9aea0b`; the
dependency fix PR #139 joined the branch as `3b28328` before the merge); smoke on
2026-11-27 with the Rust server's stack smoke, 22 checks each, the CLI built from the
branch: the Rust stack pinned to 14, pinned to 18 and negotiated → 18; server 4 (Wire
5.38.9) negotiated → 18; the Rust server's `run-all.sh` with the stack CLI rebuilt from
`14f2814` (2026-12-08) and again from the merged main `a9aea0b` (2026-12-17): v14 28/28,
v18 28/28, cross-team 15/15 each time. Tests:
`step_169_api_version_18` (12), `wire::version` (6), the CLI's parse test; the inventory
is `docs/wire/api-v14-v18-differences.md`, the decision ADR-0008 revision 2.
Retrospective: LEARNINGS 5.112.

**Commissioned 2026-11-25** (Volker). Large; after Step 168 and the Rust server's
SCIM-groups work. Revises ADR-0008.

## Problem

`CLIENT_SUPPORTED = &[14]` (`wire/version.rs`): Kupferdraht speaks v14 and nothing
else. Wire 5.38.9 and the Rust server serve v14 and v18; the Rust server's plan
switches every other version off. A client pinned to one version cannot follow the
servers, and no test says what v18 changes for the routes Kupferdraht uses.

## Scope

1. **Phase 1: the differences.** For every route Kupferdraht uses, v14 against v18:
   paths, bodies, answers, errors, events. Sources: the Rust server's
   `15-api-versionen-plan.md` and the Swagger golden files under its
   `tests/stack/golden/` (v14 and v18), read against `reference/wire.swagger.json`.
   The list becomes `docs/wire/api-v14-v18-differences.md` and the input to ADR-0008's
   revision (which versions, how negotiated, how a difference is handled in code).
2. **Negotiation.** `CLIENT_SUPPORTED = &[14, 18]`; `GET /api-version` picks the
   highest version both sides support, v14 when the server has no newer one, and the
   choice is logged. Every route carries `/v{N}/` from the negotiated version already
   (`api_version` threads through `wire/http`); where v18 differs, the `wire/` layer
   branches on the version — never the layers above it.
3. **Both versions against the stack.** `kupferdraht-smoke.sh` (the Rust server's
   repository) gets a version switch (default: negotiated) and `run-all.sh` runs it
   once with v14 and once with v18.
4. **Docs:** ADR-0008 revised + `rules/0008-…`, CLAUDE.md's "Wire API: v14 Only"
   becomes "v14 and v18", `docs/wire/api-notes.md`, `docs/backend-spec.md` §3.1,
   `README.md`, `docs/cli.md` (`status` shows the negotiated version), `CHANGELOG.md`
   (BREAKING if a public type changes; expected not).

## Out of scope

- Versions other than 14 and 18; `/events` (consumable notifications; a non-goal of
  the coordinator's list, ADR-0019 keeps the negotiation of the push transport as it
  is).
- Federation.

## TDD sketch

- `negotiate`: `[14, 18]` against a server with `[14, 18]` → 18, with `[14]` → 14, with
  `[18]` → 18, with `[15, 16]` → the existing no-overlap error — red;
- every difference of phase 1 with a route test per version (httpmock on `/v18/…`),
  the v14 tests untouched — red;
- the version in the logs and in `status` — red.

Smoke: the regular smoke twice on wire-dev, v14 and v18; on server 4 negotiated (18).
