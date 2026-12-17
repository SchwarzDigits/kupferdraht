# Step 176 — Browser storage: page size, loading on demand, exclusive locking, fewer commits

**Status: proposed 2026-12-17** (draft, from issue #136 items 2–7). After Step 175 (item
4 needs 0.7.2). Decisions D2 and D3 below are Volker's.

## Problem

Issue #136 measured the browser storage with the Siegelkern SDK and the VFS's own tools,
not with Kupferdraht; the numbers show the direction only:

- `sqlite-wasm-rs` builds SQLite with a default page size of 8192, natively it is 4096;
  the VFS stores 4 KB blocks, so every changed page is two blocks (a small commit sends
  16 KB instead of 8 KB, Firefox 162 and Chrome 159);
- every open reads the whole IndexedDB copy into the tab (0.7 s per 100 MB in Firefox,
  1.35 s in Chrome); without a current copy it downloads the whole database (46 s for
  100 MB at 30 ms / 20 Mbit, 2.0 s on demand);
- SQLite writes the change counter in page 1 in every write transaction unless the
  connection keeps its lock; SQLite3MC encrypts page 1 anew, so it goes to the server
  with every commit (26 % fewer commit bytes with `EXCLUSIVE` in the SDK);
- the SDK needed 9 commits for one message sent and one received; Kupferdraht's count is
  not known.

Kupferdraht today: `Cache::Browser`, `instance_id`, `refuse_plaintext`, the defaults
`Load::Preload` and `Memory::Unlimited`; no `page_size`, `locking_mode` or `auto_vacuum`.

## Scope

1. **Phase 1: measure Kupferdraht.** Commits and bytes per database for one message sent
   and one received, a first sync of a room with history, an attachment; the open time
   and memory of a large home. `RemoteVfs::stats()` counts them. The numbers go to
   `docs/observations.md` and are the baseline the steps below are checked against. Also
   read: whether any database is opened through the VFS by more than one connection
   (Kupferdraht's own and `openmls_sqlite_storage`'s on `mls.db`) — item 4 forbids it.
2. **Page size 4096.** `PRAGMA page_size = 4096` after the key and before the first
   write, on every new browser database; checked against SQLite3MC's ChaCha20 cipher in
   phase 1. An existing database keeps 8192 until Step 177 resets the storage, so no
   `VACUUM` (a full upload) is needed.
3. **Loading on demand.** `Load::OnDemand { blocks_per_fetch: 64 }` and
   `Memory::Blocks(n)` at both `Config` sites; `n` from phase 1's working set (the issue
   proposes 4096 blocks, 16 MB).
4. **Exclusive locking.** `PRAGMA locking_mode = EXCLUSIVE` on every connection through
   the VFS, after the `journal_mode = WAL` attempt; only on 0.7.2, which refuses WAL in
   both orders.
5. **Fewer commits.** Where phase 1 shows several commits for one operation, the writes
   go into one transaction. What `openmls_sqlite_storage` writes is the fork's concern: a
   finding there goes to the openmls fork's repository.
6. **D2 — `secure_delete` stays on** (proposed). It is THREAT_MODEL G4's promise since
   Step 134, pinned by `global_store_connection_deletes_securely`; Kupferdraht deletes
   rarely, and where it does — a disappearing message, a delete for everyone — it is the
   privacy-relevant case. `FAST` or `OFF` would leave deleted content in free pages,
   readable to whoever holds the key later. Changing it would revise G4 and need an ADR.
7. **D3 — `auto_vacuum` stays `NONE`** (proposed): the databases mostly grow, and
   `INCREMENTAL` costs about 9 % more pages per commit while they do. Revisit with a
   retention feature.
8. **Docs:** `docs/ARCHITECTURE.md` §7 (the browser storage's settings with the
   measurements), `docs/observations.md` (phase 1 and the after-numbers),
   `CHANGELOG.md`.

## Out of scope

- The storage server's optimisations; the login algorithm (Step 177).

## TDD sketch

- a new browser database reads `page_size` 4096; a database written with 8192 opens and
  works unchanged — red;
- both `Config` sites load on demand with the memory limit — red;
- `locking_mode` reads `exclusive` on a VFS connection, and a WAL request after it is
  refused — red;
- the commit count of a send and of a receive at or below the number phase 1 sets — red;
- `secure_delete` still reads 1 on every browser database (D2).

Smoke: the browser suite; the server mode against the test stage with the phase-1
scenario again, before and after numbers in observations.
