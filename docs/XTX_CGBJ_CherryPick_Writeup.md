# `victory-amd-xtx-cgbj` Cherry-Pick & Fork Write-Up

**Date:** 2026-11-26  
**New Fork Worktree:** `<workspace-xtx-cgbj>` (branch `local/xtx-cgbj`, commit `ab54037`, local-only)  
**Parent Branch (untouched):** `<workspace-xtx>` (branch `local/xtx-merge`, commit `da486ca`)  
**Cherry-Pick Source:** `cgbj-lowvram ancestor` (GPL-3.0-or-later fork of `VIctory-7900XTX`)  
**Launcher:** `Launch-VIctory.ps1` (Option **`[9]`**)  
**Target PC:** Ryzen 7 5700X (8C/16T), 32 GB DDR4, AMD Radeon RX 6700 XT 12 GB

---

## 1. Why Fork & Cherry-Pick Instead of Running `cgbj` Directly

Diffing `cgbj` (low-VRAM fork ancestor) against `victory-amd-xtx` showed that both share the same `VIctory-7900XTX` ancestor, then diverged in complementary directions:
- **`victory-amd-xtx` (`local/xtx-merge`) is ahead on GPU speedups, FSR4, and AMD stability:** it has `VICTORY_UP_QUEUE=1` (`upq.rs`), `VICTORY_JOIN_BARRIERS=1` (`rec.rs`), `VICTORY_HEAP_SYNC_IDLE`, `VICTORY_POOL_SMALL`, PC FidelityFX FSR4 (`fidelityfx.rs` + `external.rs`), PR `#1793` arbitrary FSR render-scale hooks (`hooks.rs`), lighting stand-ins (`stand_in.rs`), the `ScarlettPort` 32 KiB mesh+pixel linker (`link.rs`), Series S overlay presentation (`over.rs`), KBM/IJKL controls, and SaveMod.
- **`cgbj` (low-VRAM fork ancestor) was built on an RTX 5090 (32 GB RAM):** it still enables `VICTORY_THIN=1` + `VICTORY_CARD_STEPS=2` (which immediately trigger `0x887A0007` device reset on RX 6700 XT), and lacks `UP_QUEUE`, `JOIN_BARRIERS`, PC FSR4, and `hooks.rs`. However, it contains valuable **32 GB RAM OOM/residency management, immediate descriptor-slot recycling, no-BVH RT shader skipping, blocking fence waits, audio/DirectStorage stability fixes, and a guarded-lane shader translator fix**.

Forking `local/xtx-merge` into `local/xtx-cgbj` keeps the existing `victory-amd-xtx` build completely intact while layering only the conflict-free `cgbj` upgrades on top.

### Worktree & Config Isolation
- Created sibling worktree: `git -C <workspace-amd> worktree add -b local/xtx-cgbj <workspace-xtx-cgbj> local/xtx-merge`
- Local config (`<workspace>\victory.toml`):
  - `cache_dir = '%LOCALAPPDATA%\victory-amd-xtx-cgbj\cache'` (isolated shader/pipeline cache)
  - `data_dir = '%LOCALAPPDATA%\victory-amd\data'` (shares saves with `victory-amd` & `victory-amd-xtx`)

---

## 2. Cherry-Picked Changes (Commit `ab54037`, 17 Files, +650 / -67 Lines)

### A. 32 GB RAM Residency & OOM Guard
| File | What Changed |
| :--- | :--- |
| `crates/victory-gpu/src/residency.rs` *(new, 201L)* | Monitors Windows physical RAM and pagefile commit headroom (`GlobalMemoryStatusEx`, sampled at most once per 32 ms), enters pressure at `<= 3 GiB RAM` or `<= 4 GiB commit` (recovers at `>= 5 GiB / 6 GiB`), flags `critical_commit()` below `1.5 GiB` or after an `E_OUTOFMEMORY` error (500 ms backoff), and computes soft per-frame prefetch caps (`64 MiB` under mild pressure, `16 MiB` under critical commit). |
| `crates/victory-gpu/src/lib.rs` | Registered `#[cfg(windows)] mod residency;`. |
| `crates/victory-gpu/src/host.rs` | Wired `residency::refresh()` and a new `trim_spare_chunks()` into the 1-second `sweep()` pass; scaled `ram_idle_ms()`, `give_chunks()`, and `bury_lag()` (default `16` instead of `64` on `<= 32 GiB` hosts); reported `residency::allocation_error(&e)` when `upload_buffer()` fails. |
| `crates/victory-gpu/src/pool.rs` | Added 500 ms growth backoff (`retry_growth_at` + `Pool::grow`) so a failed 64 MiB block doesn't spam driver allocations on every small texture; added `Pool::reclaim()` called from `room()` to shed spare texture/staging blocks under pressure; gated speculative bindless staging growth on `residency::allow_staging_growth(false)`; reported `CreateHeap` failures to `residency::allocation_error`. |
| `crates/victory-gpu/src/shadow.rs` | Added `live_span_bytes()` helper for residency pressure diagnostics. |
| `crates/victory-gpu/src/resource.rs` | Reported `no host texture` creation errors to `residency::allocation_error(e)`. |
| `crates/victory-gpu/src/texture.rs` | Added `live_staging_bytes()`, switched `let_go_idle()` to `residency::headroom()`, and gated non-pooled fallback uploads on `upload_refused()` / `allow_staging_growth(false)` during speculative bindless sweeps. |
| `crates/victory-gpu/src/texture/ahead.rs` | Capped speculative lookahead queue at `32 MiB` on `<= 32 GiB` RAM hosts, gated new jobs on `allow_staging_growth(false)`, tracked `IN_FLIGHT`, and moved `ON_THEIR_WAY` removal *after* `job.then` callbacks so slot flips are visible before waiters wake. |
| `crates/victory-gpu/src/draw.rs` | Applied `residency::prefetch_limit(...)` to the bindless texture pass (unless `VICTORY_TEXTURE_STAGE_MB` is explicitly overridden) and broke early when `!admit_texture_pass(baking)` or `upload_refused()`. |

### B. Immediate Dynamic Descriptor-Slot Recycling
| File | What Changed |
| :--- | :--- |
| `crates/victory-gpu/src/list.rs` | Added `Detached::release_tables(&mut self)` calling `self._state.tables_done()`. |
| `crates/victory-gpu/src/host.rs` | Called `detached.release_tables()` immediately upon GPU submission completion in both `relay_land()` and `settle()`, instead of holding dynamic descriptor slots across the full `bury_lag()` delay. |
| `crates/victory-gpu/src/draw.rs` | Added `crate::host::settle_for_fence()` fallback retry on all three `host.dynamic(...)` allocation sites (root UAV, root SRV, fresh descriptor table) so momentary slot exhaustion settles completed flights and retries instead of dropping draws. |

### C. No-BVH RT Shader Skipping & Scene-Producer Priority
| File | What Changed |
| :--- | :--- |
| `crates/victory-gpu/src/pipeline/make.rs` | Skips ~1,000 `CS_RaytracingResolve` (`VICTORY_RT_RESOLVE=0` default) and `CS_ScreenProbes_ActivateRays` (`VICTORY_ACTIVATE_RAYS=0` default) compute pipelines when `VICTORY_BVH_BUILDER` is not enabled—stopping them from clogging the pipeline compiler queue or wasting frame time. Prioritizes confirmed opening-scene and decoration-bake producers (`scene_input`, using expanded 7-hash `pub(crate) const BAKE_PIXEL_SHADERS` in `draw.rs`). Caps default pipeline worker threads to `<= 8` on `<= 32 GiB` RAM hosts (`worker_count_for`). |

### D. Stability, Streaming & Shader Translator Fixes
| File | What Changed |
| :--- | :--- |
| `crates/victory-gpu/src/fence.rs` | Replaced `return E_NOTIMPL` on blocking null-event guest fence waits with a `WaitOnAddress` / `WakeByAddressAll` wait loop (250 ms timeout, 10 ms slices calling `queue::release_held(false)`). |
| `crates/victory-gpu/src/indirect.rs` | Changed `VICTORY_INDIRECT_REST` default from `1` to `0` so one oversized indirect draw record does not zero out subsequent valid draws on the same command list. |
| `crates/victory-hle/src/modules/dstorage.rs` | Added `VICTORY_DSTORAGE_STAGING_MB` floor (default **256 MiB** instead of the title's 32 MiB request) so multi-MB RPF chunks don't starve worker threads during streaming / map / menu loads. |
| `crates/victory-hle/src/modules/audio.rs` | Capped empty decode iterations per voice at 8 (prevents broken looping voices from holding locks / stalling audio) and allowed ended voices to recover when the title refills an input buffer. |
| `crates/victory-shader/src/resource.rs` & `crates/victory-shader/src/emit/lower.rs` | Included per-instruction EXEC lane guards (`lanes.guards[b][i]`) when pruning dead join edges in `Tracer::descriptor()` and `live()`, and added intra-block `restored_lanes` (`v_readlane_b32` / `v_writelane_b32`) tracking. |

---

## 3. Conflict Checks & What Was Intentionally Preserved / Skipped

Every overlapping file was diffed line-by-line against `local/xtx-merge` to prevent regressions:
1. **Preserved `indirect.rs` tessellated-terrain fix:** `victory-amd-xtx` has the newer `g = uint3(min(g.x, 65535u), 1u, 1u);` fix (fixing black ground near camera), whereas `cgbj` still had the older `min(g.y, 1u), min(g.z, 1u)`. Kept `1u, 1u`.
2. **Preserved `list.rs` `rec::Rec` barrier joining & `external.rs` visibility:** Kept `pub(crate) fn with_state(...)` (required by PC FSR4 `external::record`) and kept `list.list.barriers(...)` (required by `VICTORY_JOIN_BARRIERS=1`); `cgbj` used raw `ResourceBarrier`.
3. **Preserved `pool.rs` `VICTORY_POOL_SMALL`:** Kept `victory-amd-xtx`'s 4 KiB small-texture alignment switch intact alongside `cgbj`'s `reclaim()` and `grow()` backoff.
4. **Skipped `compose.rs`:** `victory-amd-xtx` already implements Series S dual-plane overlay presentation in `over.rs`; adding `compose.rs` would conflict.
5. **Skipped Wave32-only NVIDIA shader hacks (`emit/mod.rs`):** RX 6700 XT supports Wave64 natively (`min=32 max=64`), so NVIDIA-specific Wave32 kernel hashes / `driver_loop` lowering were left out to avoid unnecessary shader-cache churn or RDNA 2 regressions.
6. **Skipped `cgbj`'s `THIN=1` / `CARD_STEPS=2` launcher defaults:** Known to cause `0x887A0007` device resets on RX 6700 XT.

---

## 4. Pause Menu / Map Crash Analysis & Launcher Integration (`gta6-launcher.ps1`)

Inspecting `logs\last-victory-amd-xtx.log` from the `03:35` crash showed the `0x887A0007` (`DXGI_ERROR_DEVICE_RESET`) occurred immediately after opening the menu/map triggered compilation of 6 brand-new UI/map vertex+pixel pipelines (`dfafaf385b2f94e8`, `399fb47cddf25609`, `43ae3b9e9f9d6ad7`, `82db80097adc3dbf`, `042d5f1faac4e052`, `77e92c43a0a48a2d`) alongside live submissions.

### Changes in `Launch-VIctory.ps1`
- **Added launch option `[9]` (`VIctory AMD + XTX + CGBJ`)**, rebuild option `[U]` → `[7]`, and shader pre-warm `[W]` → `[5]`.
- **Full Opus / XTX toggle support on `[9]`:** Inherits `$XtxPack` plus `[F]` (`OWN` / `FSR4 PC`), `[R]` (`0.5` Perf / `0.59` Bal / `0.67` Qual / `0.75` / `1.0` / `0.333` UltraPerf), `[D]` Display, `[S]` Console, `[H]` `HeapSyncIdle`, `[K]` `IJKL`, and `[P]` `SaveMod`.
- **Added `CgbjPack` defaults on `[9]`:** Sets `VICTORY_AMBIENT_AIR=1.5` (clears milky indoor haze) and `VICTORY_DSTORAGE_STAGING_MB=256` (in addition to `VICTORY_RT_RESOLVE=0`, `VICTORY_ACTIVATE_RAYS=0`, `VICTORY_INDIRECT_REST=0`, and `residency.rs` which are active by default in code).
- **Added menu/map crash isolation toggle `[J]` (`SafeXtx` / `-SafeXtx`):** Applies to both `[8]` and `[9]`. When ON, overrides `VICTORY_UP_QUEUE=0`, `VICTORY_JOIN_BARRIERS=0`, and `VICTORY_HEAP_SYNC_IDLE=1` so you can immediately A/B test whether the newest upload-queue / barrier-joining optimizations trigger the pause/map `0x887A0007` reset on RX 6700 XT.
- **Added GI ambient toggle `[G]` (`NeutralAmbient` / `-NeutralAmbient`):** Applies to both `[8]` and `[9]`. Switches `VICTORY_AMBIENT` between `0.8` (dynamic screen-space radiance estimate) and `constant:0.2` (neutral crease-shaded ambient that overwrites stale RTGI probe buffers directly, preventing the purple/magenta neon GI color feedback loop around clubs/emissives).
- **Upscaler cycle `[F]`:** Cycles `OWN` (built-in temporal) → `FSR4 PC` (`4.1.2` Full INT8) → `FSR3.1 PC` (`VICTORY_FIDELITYFX_VERSION=3.1.6`, analytical without ML overhead).

---

## 5. Verification Results

- `cargo test -p victory-shader --lib a_guarded_access` → **1/1 passed**
- `cargo test -p victory-gpu --lib residency -- --test-threads=1` → **passed**
- `cargo test -p victory-gpu --lib pipeline::make -- --test-threads=1` → **passed**
- `cargo test -p victory-hle --lib audio` → **passed**
- `cargo build --release -p victory` → built `target\release\victory.exe` cleanly in 1m 03s (0 errors)
- Launcher dry-runs verified both default `[9]` (`FSR4 PC`, `Scale=0.5`) and `-SafeXtx` modes emit the exact expected environment variables and log to `logs\last-victory-amd-xtx-cgbj.log`.
