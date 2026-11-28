# VIctory-RDNA → `cgbj-lowvram` Port

**Date:** 2026-11-26
**Source:** https://github.com/XaviFortes/VIctory-RDNA (GPL-3.0-or-later, same license family as cgbj). Built on avatarmanz/VIctory-7900XTX *including* "Renderer Ports 1–7", tuned on an RX 7900 XT, a 24-thread Zen 3 CPU and 64 GB of RAM.
**Target:** `<workspace>` (launcher `[10]`). Release rebuilt at 15:37.
**Backups:** `<workspace>-backups\20261126-1536-pre-rdna-port\` (the 10 files before the port), `...\rdna-port-patches\` (the ported commits as patches).

## How it was ported
- `cgbj-lowvram` is not a git repo, so a scratch branch was made whose tree is exactly `cgbj-lowvram`.
- RDNA's 17 code commits were cherry-picked onto that branch with 3-way merges and the conflicts resolved by hand.
- The result was tested, then copied back byte-for-byte. The tree had not changed since the snapshot (byte comparison).

## Ported (11 commits)

| RDNA commit | What it does | Notes |
|---|---|---|
| `f8eb38d` | `BufferSweep`: dedups slots, caches per-part spans | RDNA's fix for `heap buffers` creeping from 10 to 42 ms over long sessions. One conflict, kept our `buffer_slots_of(part, parts)`. |
| `e4250eb`, `af65a79` | Texture readbacks (`texback`) landed in parallel, scratch reuse, narrower lock; COM objects not dropped on the relay thread | RDNA's `read-backs and lists` went from 11–23 ms to 3.2 ms. |
| `13e1f5e` | `DynamicBits`: packed bitset dynamic-slot allocator, batched `release_dynamic_many` (one lock per list) | Checked against cgbj's early slot recycling (`release_tables`, `settle_for_fence`): same semantics. New test `dynamic_bits_find_what_the_linear_search_found` matches the old linear search on 1,800 random cases. |
| `dc1675b` | Per-slot null-kind cache (skips redundant null writes); land threads `n/3` up to 8, record threads `n/3` within 4..8 | On the 5700X: 5 land threads (was 4), 5 record threads (was 6). Override with `VICTORY_LAND_THREADS` / `VICTORY_VIEW_THREADS`. Kept our `write_stride(index, 0)`. The cache is safe because every slot write goes through `copy_to`, which clears it. |
| `8abd367` | Coalesced `VirtualProtect` for runs of guarded blocks; prebuilt null-descriptor templates | Kept our `&mut Guards`. Falls back to block-by-block if a run is not wholly ours. |
| `6072c37` | AVX2 `word_runs` in `Shadow::take` | The 5700X has AVX2. |
| `fdfb306` | Lock-free `has_pending` fast path, `RwLock<CopiedState>` | |
| `5e6fec2`, `4c210de` | GPU-side card-step copies and `place_copy` on in-place buffers | **No effect in `[10]`:** `VICTORY_INPLACE` defaults to 0 and `[10]` does not set it. Only matters if in-place is turned on. |

Tests (headless, `--test-threads=1`): descriptor 45/46 (the 1 failure is the known AMD `views_are_made_beside_the_heap_and_copied_in`), draw 5, shadow 32, watch 39, land 7, pool 10, resource 13, card_steps 8, texback 1.

## Not ported: depends on Renderer Ports 1–7, which cgbj-lowvram lacks

| RDNA commit | Needs |
|---|---|
| `3c89cc4` in-place CBVs, lock-free mirror, THIN thread scaling | `port.rs` (Port 1/5). THIN scaling is moot: `[10]` sets `THIN_THREADS=4`. |
| `61477a8` strides/view_addr cache | `port_descriptors.rs` (Port 2) |
| `83ba8e2`, `5663897`, `e1f8b65` single-pass `ask_once`, `ASK_SPREAD`, journal shards | Port 7 journal (`journal_mut`, `note_shared`), the `spread()` helpers |
| `b2917b4`, `4487275` `VICTORY_PORT_BUFFERS` | `port.rs` + Port 6/7 |

RDNA's single biggest gain (17.3 → 22.1 fps, rdna14 → rdna18) is `PORT_BUFFERS=1` + `INPLACE=2` + the two GPU-copy commits above. All of it sits on the Ports.

## Update (16:52): Renderer Ports 1–7 ported

`cgbj-lowvram` turned out to branch off XTX earlier than `85d5641`: its GPU crate is nearest XTX `57e55d0`, plus CGBJ's own changes (CGBJ was forked from XTX and was public for about 20 minutes). So the port replays history from that point onto the cgbj-lowvram snapshot, 54 commits in all:
- **17 missing XTX commits:**
  - upload copy queue (`UP_QUEUE`), joined barriers (`JOIN_BARRIERS`), own-memory sends;
  - heap records compared in place with AVX2 (`SYNC_IN_PLACE`), spans fast path, fused under-flight compare;
  - frame meter on its own thread;
  - `SHOW_NEW_LATER`;
  - pooled textures at 64 KiB multiples (`c278f0d`).
- **Prerequisites for the ports:** parallel and halving askings (`122d354`, `c83e54c`, `71537d0`).
- **The ports:** Port 1 `PORT_CONSTANTS`, Port 2 `PORT_DESCRIPTORS` (patches the title's descriptor stores through `victory-loader/descriptor_sites.rs`), Port 5 `PORT_CBV`, Port 6 `PORT_GUARD`, Port 7 `PORT_JOURNAL`.
- **All 17 VIctory-RDNA commits,** including `PORT_BUFFERS`, the GDDR6 big-buffer guard, single-pass `ask_once` + `ASK_SPREAD`, journal shards and the lock-free mirror fast path.

**Where CGBJ's code was kept over upstream's:**
- `Step::Plane` in the placed-copy readers;
- the `CARD_DIRTY` registration in `card_changed_runs`;
- the `record_upload` function (now with the joined aliasing barrier);
- the loader's `hooks` module next to `descriptor_sites`;
- the stride-table scheme (`SLOT_TABLE_STRIDES`);
- `THIN_THREADS` default 4 (RDNA's default is 8–12 threads, for a 24-thread CPU).

**Left out:**
- `027e367`, the translator's computed-index view addresses. It would change every shader and collides with CGBJ's stride tables.
- So, from `61477a8`, only the stride cache. It is now inside `write_stride` and skips rewriting an unchanged word.
- The test module for an upstream copy fix not taken (`c277533`).

**Behaviour changes that are on without any switch:**
- **Pooled textures at 64 KiB multiples** (`VICTORY_POOL_SMALL=1` restores 4 KiB). XTX traced two device losses to a 256×256 block-compressed texture at a 4 KiB offset whose first level the card read 8 KiB past its piece. This may be connected to the shirt patches and stretched polygons in the Progress Report. It costs up to 60 KiB of VRAM per small texture.
- `SHOW_NEW_LATER`, `SYNC_IN_PLACE` and `SPANS_QUICK` are on, as in XTX.

**Tests:**
- victory-gpu modules all pass apart from the known AMD `views_are_made_beside_the_heap_and_copied_in`. That includes port 23, watch 47 (with Port 7's "no write is lost"), pool 11 and shadow 33.
- victory-loader 45/45, victory-hle 155/155.
- The workspace and its tests type-check.

**Files:** backup before this step in `cgbj-lowvram-backups\20261126-1651-pre-renderer-ports\`; all 54 commits as patches in `cgbj-lowvram-backups\renderer-ports-patches\`.

**Launcher:** `[O]` cycles the ports for `[10]` (CLI: `-Ports off|cpu|full`, saved in settings). SafeXtx `[J]` forces it off.

| Mode | Sets |
|---|---|
| OFF (default) | nothing: the build behaves as before, apart from the always-on changes above |
| CPU | `UP_QUEUE`, `JOIN_BARRIERS`, `PORT_CONSTANTS`, `PORT_DESCRIPTORS`, `PORT_GUARD`, `PORT_JOURNAL`, `ASK_SPREAD`, `SYNC_FINE` |
| FULL | CPU + `PORT_CBV` (new shader-cache key: the first run re-translates every shader, so run pre-warm first) + `PORT_BUFFERS` + `INPLACE=1` with `INPLACE_MB=1024` |

Not yet run in-game.

## Options for the rest (before the update above)
1. **Bring over Renderer Ports 1–7 from avatarmanz/VIctory-7900XTX** (96 commits, ~9.3k lines in `victory-gpu`), using the same cherry-pick branch, then RDNA's `PORT_BUFFERS`. All are env-gated, off by default, so each can be A/B tested.
   - **32 GB risk:** in-place mapping locks title pages into physical RAM (`inplace.rs`: "opening locks the pages into the PC's memory"). RDNA recommends 64 GB, and `[10]` already sits at 22 GB private. On this machine try `INPLACE=1` + `VICTORY_INPLACE_MB` capped (e.g. 1024) before `INPLACE=2`.
2. **Without the Ports:** the dense-scene limit is THIN recording (240–433 ms CPU/frame over 4 threads) and `ASYNC_SUBMIT` (75–120 ms). The cheapest experiments are `VICTORY_THIN_THREADS=6`, with `VICTORY_LAND_THREADS=4` to leave cores for the game.
