# Wire API v14 against v18, for the routes Kupferdraht uses

Step 169's phase 1: every route Kupferdraht calls, compared between API v14 and
v18 of wire-server 5.38.9 — paths, bodies, answers, errors, events. The input to
ADR-0008's revision (v14 and v18, negotiated) and the reason the `wire/` layer
carries no version branch today. Read on 2026-11-26.

## Sources

| Source | What it says |
|---|---|
| `reference/wire.swagger.json`, the v14 document (SHA-256 `aeb634bb…4040`, 234 paths; fetched from the reference machine 2026-11-25) | the frozen v14 surface |
| wire-server 5.38.9's `GET /v18/api/swagger.json` (SHA-256 `5b39b524…a466`), as the Rust server keeps it under `tests/stack/golden/galley/swagger/public-v18.json` | the frozen v18 surface |
| wire-server 5.38.9 (`chart/5.38.9`, commit `c95e5f4`), `libs/wire-api/src/Wire/API/Routes/Public/*.hs` (`From 'V…` / `Until 'V…` on the routes), `services/galley/src/Galley/API/Public/Conversation.hs` (`legacyOwnConversation`, `toLegacyConversationsResponse`), `docs/src/developer/developer/api-versioning.md` ("Versioning changes in events") | which differences are version boundaries in the code, and that events cannot be versioned |
| the Rust server's `15-api-versionen-plan.md` §3–4 | the Swagger comparison overstates: of 301 shared operations 54 differ after resolving the schemas, most without a version boundary in the code |
| the Rust server's recordings against Wire 5.38.9, `golden/galley` (v14, 2026-11-06) against `golden/galley-v18` (2026-11-16), 569 paired cases | live answers of both versions, same requests |

Method: the two Swagger documents, references resolved, diffed per route for the
49 routes of `kupferdraht-core/src/wire/` (path templates blanked); each hit
checked against the Haskell version boundaries and the recordings. The scripts
are not part of the repository; the result is this file.

## Result in one sentence

No request Kupferdraht sends and no field it reads changes between v14 and v18;
v18 adds optional fields and one error shape, and it shows meeting conversations
that v14 hides. v18 is reached by the path prefix alone.

## Differences with a version boundary in the code

| Route (Kupferdraht's use) | v14 | v18 | Kupferdraht |
|---|---|---|---|
| `POST /conversations/list`, `GET /conversations/mls-self`, `GET /one2one-conversations/{d}/{u}`, `POST /conversations` (the rooms refresh, the personal room, the 1:1, room creation) — `Until 'V16` / `From 'V16` | the legacy conversation view: a **meeting conversation is left out** of `found` (`toLegacyConversationsResponse` filters it; the single routes answer `404` for one), `group_conv_type` is `group_conversation` or `channel` | the full view: a meeting conversation is listed with `group_conv_type: "meeting"`; `history: {depth}` appears on every conversation | `list-ids` names meeting conversations in both versions (one handler); under v14 the list drops them, under v18 they arrive. **Decision of Step 169: a `meeting` conversation is no room** (NG-34) — the same rooms under both versions; `history` is ignored like every unread field |
| `DELETE /conversations/{d}/{c}/members/{d}/{u}` (`Room::leave`, the self-removal) — `Until 'V16` / `From 'V16` | `403 invalid-op` / `action-denied`, `404 no-conversation` | the same, plus: with the team setting `preventAdminlessGroups` on, the last admin's removal answers **`403` with the body `{"eligible_members": [<qualified ids>]}`** (no `code`/`label`/`message`), and `conversation.adminless-reminder` events exist | `BackendRejected` carries the body text; nothing parses the label here. The Rust server refuses to switch the setting on (its V-1), so the stack never answers it |
| `GET /feature-configs/backgroundEffects`, `…/meetingsPremium` — `Until 'V17` | `200` | `404 no-endpoint` | not called; the composite `GET /feature-configs` lists both keys under v14 and v18 alike (34 keys live) |
| `POST /register` — `Until 'V18` / `From 'V18` | with a SCIM invitation and another name: the stored name wins | `403 managed-by-scim` | Kupferdraht calls `/register` without a version prefix (so do `/activate`, `/activate/send`, `/api-version`, `/sso/*`, `/await`); unprefixed calls run with v0's behaviour on both servers (the Rust server's V-4) and no team code is sent |
| `PUT /conversations/{d}/{c}/members` — `Until 'V18` / `From 'V18` | — | — | not used (the adminless guard moved into it) |

## Additive changes without a version boundary (5.38.9 answers alike under v14 and v18)

| Where | v18 Swagger adds | Kupferdraht |
|---|---|---|
| `GET /self`, `POST /register` (201) | `type: regular \| app \| bot`, required | ignored (serde's default: unknown fields pass) |
| every conversation object (`found`, `mls-self`, `one2one`, `POST /conversations`, the `data` of conversation events) | `history: {depth}`; `group_conv_type` enum gains `meeting`; the `members.self` description | `history` ignored; `meeting` → no room (above) |
| `POST /list-users` | query `include-contact-status`; items gain `app: {category, description}` and `contact_status: {state}` | not sent; ignored |
| `GET /feature-configs` | keys `preventAdminlessGroups`, `backgroundEffects` in the schema; `mlsMigration.config.allowManualMigration`; `cellsInternal` limits as `-1` | the fetch is generic: every key becomes a `server_settings` row (ADR-0012) |
| conversation events | types `conversation.adminless-reminder`, `conversation.create-meeting`, `conversation.delete-meeting`, `conversation.history-update`; `data` gains `deletion_scheduled_for`, `depth`, `history` | an unknown type parses to no room event and is skipped (`wire/room_event.rs`); Wire's guide: events are not versioned, a client of version N reads every format |
| `POST /mls/messages` (400) | the label `inconsistent-group-state` named in the description | text only |
| `POST /conversations` (400) | label `history-not-supported` (only with a `history` in the request) | not sent |
| `POST /mls/key-packages/claim/…`, `PUT …/self/{c}`, `GET …/count` | the example ciphersuite `0xf031` → `0x0002`: the hybrid Kyber suite is gone (#5224) | Kupferdraht's suite is `0x0002` |
| `GET /sso/initiate-login/{idp}` | query `label` documented | Kupferdraht sends it already (Step 162; the parameter has no version boundary — `APIAuthReq` in `Spar.hs`) |
| `PUT /self/password` | `old_password` optional (an account with SAML credentials only), `new_password` min length 8 | Kupferdraht sends both; the minimum is 8 in the code of every version since 2024 (the v14 document's 6 is stale) |
| `DELETE /clients/{c}` | description: no password for SAML-only accounts | text only |
| `GET /api-version` | the enums list 0–18 | the negotiation reads `supported` |

## Swagger hits that are not differences

- `POST /conversations/{d}/{c}/typing`: the v18 document types the body as the
  string `started | stopped`; the code takes `{"status": …}` in every version
  (the Rust server's plan §3). Kupferdraht sends the object; the smoke on v18
  proves it.
- `GET /notifications`: description only.
- Descriptions and examples elsewhere.

## Identical under v14 and v18

`POST /login`, `POST /access`, `POST /access/logout`, `PUT /access/self/email`,
`POST /activate`, `POST /activate/send`, `GET /await`, `GET /events`,
`POST /assets`, `GET`/`DELETE /assets/{d}/{k}`, `POST`/`GET /clients`,
`GET /clients/{c}`, `POST /conversations/list-ids`,
`GET /conversations/{d}/{c}/groupinfo`, `POST /mls/key-packages/self/{c}`,
`GET /mls/public-keys`, `GET /properties`, `GET /properties/{k}`,
`PUT /self/handle`, `PUT /self/supported-protocols`, `GET /teams/{t}`,
`DELETE /teams/{t}/conversations/{c}`. Also, in the recordings, every paired
galley case but the two per-feature `GET`s answers the same under both versions.

Routes only one document has, none used by Kupferdraht: v14 only
`/teams/{tid}/apps/{uid}`, `/teams/{tid}/features/meetingsPremium`,
`/users/{d}/{u}/clients`; v18 only `/conversations/{d}/{c}/history`,
`/meetings…`, `/sso/get-by-email`, `/teams/{tid}/apps/{app}`,
`/teams/{tid}/features/preventAdminlessGroups`, `/websocket`.

## Consequences

1. `CLIENT_SUPPORTED = &[14, 18]`; the negotiation keeps picking the highest
   version both sides list, v14 where the server stops there; the choice is
   logged. A persisted session keeps its version until the next login.
   `ClientBuilder::api_versions` narrows the offer for a diagnosis (the Rust
   server's smoke runs 14 and 18 in turn).
2. The `wire/` layer needs no branch on the version: the same request bodies,
   the same fields read. Where a later Wire version changes a shape, the branch
   goes into `wire/` and nowhere above (ADR-0008, revision 2).
3. A `group_conv_type: "meeting"` conversation is skipped by the rooms refresh,
   so the rooms are the same under v14 (where the server hides it) and v18.
4. Not compared: `GET /events` beyond the Swagger (ADR-0019 keeps the push
   transport's own negotiation; the Rust server ships it disabled) and anything
   federated.
