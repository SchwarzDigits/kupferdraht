# Target Wire API v14 and v18, negotiated

Condensed from `docs/adrs/0008-target-wire-api-v14.md` (revision 2, Step 169).

- **Speak Wire API v14 and v18, nothing else.** `CLIENT_SUPPORTED = &[14, 18]`; `GET /api-version` → the highest version both sides list, v14 where the server stops there; the choice is logged at `info` with the backend's list and kept by a resumed session.
- **Do not target v5 or any version below v14.**
- **No version branch above `wire/`.** v14 and v18 answer every route Kupferdraht uses alike (`docs/wire/api-v14-v18-differences.md`); where a later version changes a shape, the branch goes into `wire/` and nowhere above.
- **A pin is a diagnostic knob, not a feature.** `ClientBuilder::api_versions` / `KupferdrahtBuilder::api_versions` / `login --api-version <n>` narrow the offer (Rust + CLI only, no FFI/wasm mirror); a version Kupferdraht does not speak is `InvalidInput` before any request.
- **A meeting conversation (`group_conv_type: "meeting"`, v18) is no room** (NG-34) — the rooms are the same under both versions.
- **Implement the event stream on the v9+ `ConsumableNotifications` model:** `GET /v{N}/events`, per-event `EventAcknowledgeRequest`, sync-marker cursor across reconnects. *Exception (ADR-0019):* the version-less legacy `/await` socket is the negotiated push fallback while ConsumableNotifications is upstream-disabled — see `0019-auto-negotiate-push-transport.md`; the REST surface is unaffected.
- **Validate every HTTP call against `reference/wire.swagger.json` (v14)**; the v18 document is compared in the differences file, not kept.
- The next version joins the same way: compare the used routes first, record the differences, then widen `CLIENT_SUPPORTED`.
