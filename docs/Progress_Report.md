# GTA VI (`cgbj-lowvram`) — Progress Report & Handoff

**Date:** 2026-11-26  
**Target Repo:** `<workspace>` (Launcher Option **`[10]`** in `Launch-VIctory.ps1`)  
**Hardware:** AMD Radeon RX 6700 XT (12 GB VRAM, WDDM local budget `11,474 MB`), AMD Ryzen 7 5700X (8C/16T), 32 GB System RAM, Windows 11.  
**Hard Constraints:**
- **NEVER** modify anything inside `<game_dir>`.
- Keep sibling repos (`VIctory`, `victory-fork`, `xcl`, `victory-amd`, `victory-amd-xtx`, `victory-amd-xtx-cgbj`, `cgbj-mirror`) untouched.
- PowerShell 5.1 syntax (`;` not `&&`). Run `victory-gpu` unit tests with `-- --test-threads=1` (shared D3D12 host device).
- Note: `<workspace>` is not a git repo (extracted/copied tree); check file timestamps or backups before large refactors.

---

## 1. Executive Summary — Where the Build Stands Right Now

- **Crash Stability:** **100% solved** the `VICTORY_THIN=1` + `VICTORY_CARD_STEPS=2` `0x887A0007` device-removal crash. Verified across 3× consecutive 180 s automated 3D-world runs, a **37-minute continuous live gameplay session**, and subsequent multi-minute live sessions with **zero crashes**.
- **Framerates:**
  - **Normal gameplay / indoors / light outdoors:** **`11–17.8 fps` (`56–93 ms/frame`)** (for context, upstream `README.md` reports `60–90 ms` outdoors and `100–165 ms` in dense chases on an **i9-12900K + RX 7900 XTX + 64 GB RAM**).
  - **Heavy draw-call scenes (`6,000–9,300` draws / `45k–62k` `VICTORY_THIN` calls/frame):** **`4.6–9.4 fps` (`106–217 ms/frame`)**, **100% CPU-bound** on `VICTORY_THIN` (4 worker threads) + `VICTORY_ASYNC_SUBMIT` (GPU 3D utilization sits at only `41–57%` with `30–200 ms` idle clock).
- **Upscaling:** Ported thin-compatible **Native PC FidelityFX (`FSR 4.1.2` & `FSR 3.1.6`)** plus `VICTORY_RENDER_SCALE` / `VICTORY_OWN_UPSCALER` / `VICTORY_NO_WATCHDOG` hooks. Eliminated severe 6-copy temporal ghosting. Running **FSR 4.1.2 @ `0.67` render scale (`1280×720 → 1920×1080`)** cleanly on RDNA 2.
- **Lighting & Colors:** Kept full dynamic **`VICTORY_AMBIENT=0.8` + `VICTORY_AMBIENT_AIR=1.5`** (instead of flat `constant:0.2`) and patched `ambient.rs` with chroma-safe clamping + a magenta-probe detector. Diffuse purple/magenta GI bleed is fixed; bright backlit cloth (curtains, banners) is reduced ~80% to a faint pastel tint (separate subsurface/transmission pass).
- **Memory Footprint (latest live session, 12+ min in-world):** `Private 22.18 GB` | `Working Set 18.93 GB` | `Shared GPU 6.33 GB` | `VRAM 9.19 GB / 11.47 GB` | `Free RAM 4.68 GB`.

---

## 2. Major Wins — How We Fixed `THIN + CARD_STEPS` & Got Playable Framerates

### A. Fixing `VICTORY_THIN=1` + `VICTORY_CARD_STEPS=2` Device Removal (`0x887A0007`) — 100% SOLVED
- **Root Cause (proven via `diag` D3D12 Debug + DRED capture):**
  - Zero GPU hangs, zero TDRs, zero dangling descriptor slots (`book.rs: 0`).
  - **`Live ID3D12CommandAllocator` hit `2,045`** (`1,292` live `HostList`s + `743` permanent per-list `Prelude`s), hitting AMD/WDDM's ~2,048 command allocator limit (`D3D12: Kernel memory failure. id=834` → `DXGI_ERROR_DEVICE_RESET 0x887A0007`).
- **Fixes Applied:**
  - [crates/victory-gpu/src/host.rs](../crates/victory-gpu/src/host.rs): Replaced `HostList::prelude: OnceLock<Option<Prelude>>` with `Mutex<Option<Prelude>>` backed by a bounded shared `PRELUDE_POOL` (`PRELUDE_POOL_MOST = 128`), borrowed on `HostList::prelude()` and returned on `HostList::reset()`. Capped `line.landed` retention lag in `land()` to `bury_lag().min(4)`.
  - [crates/victory-gpu/src/list.rs](../crates/victory-gpu/src/list.rs): Lowered `IDLE_MOST` from `(512, 256<<20)` → `(256, 128<<20)`. Changed `detach()` / `detach_parts()` to leave `list.host = None` (no eager `fresh_list()`), lazily acquiring from `IDLE` in `reset()`. Added `boxed_back(kind)` (no `HostList` allocated until `reset`).
  - [crates/victory-gpu/src/list/thin.rs](../crates/victory-gpu/src/list/thin.rs): Capped `BACKS` at `BACKS_MOST = 64`; `Recording::drop` clears `back.host = None`, `earlier`, `gate` and drops overflow `Box<List>`. `back_list()` uses `boxed_back()`.
  - [crates/victory-gpu/src/queue/behind.rs](../crates/victory-gpu/src/queue/behind.rs): Lowered default `VICTORY_SUBMIT_DEPTH` (`runs_most()`) from `64` → `32`.
  - [crates/victory-gpu/src/host/card_steps.rs](../crates/victory-gpu/src/host/card_steps.rs): Bounded `POOL_MOST = 8` and capped `cool_down` lag to `bury_lag().min(16)`.

### B. 2.5–3× Streaming FPS Jump via Texture Pooling (`TEXTURE_POOL=1`, `16 MiB` blocks)
- Switching `[10]` from `VICTORY_TEXTURE_POOL=0` to **`VICTORY_TEXTURE_POOL=1` + `VICTORY_POOL_BLOCK_MB=16`**:
  - Cut `MakeResident` waits **4.6×** (`176k → 38k`).
  - Boosted world-streaming FPS **2.5–3×** (`2.4–3.1 fps → 6.0–10.8 fps` during heavy streaming, `10.1–17.8 fps` steady state).
  - *Trade-off:* After ~25+ min of driving across districts, internal fragmentation can strand `~2.4 GB` inside partially-occupied `16 MiB` blocks (see Section 5).

### C. Thin-Compatible Native PC FidelityFX (FSR 3.1.6 & FSR 4.1.2) + Render Scale Hooks
- **Why:** Victory's built-in temporal upscaler caused severe 6-copy ghosting on moving objects (planes/birds/cars).
- **Files added/modified:**
  - [crates/victory-gpu/src/external.rs](../crates/victory-gpu/src/external.rs) & [lib.rs](../crates/victory-gpu/src/lib.rs): Thin-aware external dispatch bridge (`host_device`, `host_texture`, `record`, `run_in_order`, `is_thin`, `wait_idle`).
  - [crates/victory-gpu/src/list/thin.rs](../crates/victory-gpu/src/list/thin.rs): Added `EXTERNAL` opcode (`record_external`, executed in-order in `translate()`, cleaned up on abandon in `Front::leave` & `Recording::drop`).
  - [crates/victory-gpu/src/draw.rs](../crates/victory-gpu/src/draw.rs): Added `State::host_state_lost()` so host root signatures/heaps/PSOs rebind cleanly after external FidelityFX dispatches.
  - [crates/victory-hle/src/modules/fidelityfx.rs](../crates/victory-hle/src/modules/fidelityfx.rs), [mod.rs](../crates/victory-hle/src/modules/mod.rs), [Cargo.toml](../crates/victory-hle/Cargo.toml), [apps/victory/src/run.rs](../apps/victory/src/run.rs), [crates/victory-core/src/config.rs](../crates/victory-core/src/config.rs): Ported PC FidelityFX bridge with `FFX_LOCK` serialization, `ctx_handle` copy-by-value for thin deferral, and `wait_idle()` in `ffxDestroyContext`.
  - [crates/victory-loader/src/hooks.rs](../crates/victory-loader/src/hooks.rs), [lib.rs](../crates/victory-loader/src/lib.rs), [windows.rs](../crates/victory-loader/src/windows.rs): Ported `VICTORY_RENDER_SCALE`, `VICTORY_OWN_UPSCALER`, `VICTORY_NO_WATCHDOG` hooks from `victory-amd-xtx-cgbj`.
  - `Launch-VIctory.ps1`: Wired `[F]` (`fsr4` / `fsr3` / `own`) and `[R]` (render scale) into option `[10]`.

### D. Chroma-Safe Dynamic `VICTORY_AMBIENT=0.8` + `VICTORY_AMBIENT_AIR=1.5`
- **Why not `constant:0.2`:** `constant:0.2` ([ambient.rs:296-300](../crates/victory-gpu/src/ambient.rs#L296-L300)) throws away screen radiance, directional bounce, outdoor sky light, and disables `VICTORY_AMBIENT_AIR`, flattening the game's entire look.
- **Root causes of purple/magenta in stock `0.8`:**
  1. `LUMA`-only clamping (`Blue = 0.0722` weight) let corrupt blue/magenta probe energy slip through `was` and `radiance`.
  2. Per-channel `max(was, found)` spliced Red from `found` + Blue from `was` → pure neon magenta.
  3. Independent per-channel harmonic clamping (`0.2 * all .. 2.5 * all`) stretched R/G/B apart by up to 12.5×, feeding back through `CS_CacheScreenSpaceRadiance`.
  4. `VICTORY_AMBIENT_AIR=1.5` wasn't enabled on `0.8` in `[10]`.
- **Fixes kept in [crates/victory-gpu/src/ambient.rs](../crates/victory-gpu/src/ambient.rs):**
  - Peak-channel clamping (`max(lum, peak * 0.5)`) + chroma damping (`0.75` in `keep`, `0.65` in `raise`) + coherent luminance-weighted directional shading.
  - Luminance-continuous blending instead of per-channel `max(was, found)`.
  - Magenta-probe detector (`min(R, B) > G * 1.15`) in both `raise` and `keep` to replace corrupt neon-magenta screen-probe pixels with `found` while leaving blue sky, warm sun, and green foliage untouched.
  - Wired `VICTORY_AMBIENT=0.8` + `VICTORY_AMBIENT_AIR=1.5` as default for `[10]` (`[G]` still toggles `constant:0.2`).

---

## 3. Memory Leak Audit & What Regressed vs. What Worked

During the 37-minute session, process memory climbed to **`23.80 GB` Private / `21.10 GB` Working Set / `7.36 GB` GPU Shared / `1.69 GB` Free RAM**, causing paging and frame times to creep from ~67 ms → 156 ms.

### Experiments Tried — Detailed Scorecard

| Experiment / Change | Result | Status |
|---|---|---|
| **Nulling + retiring `HostHeap::kept` inside `HostHeap::release()`** | **SEVERE REGRESSION:** Ran per-slot `CopyDescriptorsSimple` + `kept.lock()` + `retire()` on the relay landing thread (`Detached::release_tables`). Blew up `read-backs and lists` **10× (`8.0 ms → 79.0 ms/frame`)** and `the rest` (`5.2 ms → 20.4 ms/frame`), starving GPU to 43% busy, dropping FPS to `4.6–7.7 fps`, and causing early rendering artifacts on Jason from backed-up readbacks. | **REVERTED** |
| **Live `$fs.Flush($true)` every 2 s in `gta6-launcher.ps1`** | **SEVERE REGRESSION (+25 ms/frame avg, up to +159 ms spikes!):** Synchronous `FlushFileBuffers()` on the game drive (same drive as GTA VI's 16 DirectStorage `.rpf` workers) stalled PowerShell's stdout pipe → filled 4 KB pipe → blocked `victory.exe`'s tracing lock inside `self.log_messages()` (`read-backs`: `6.2 ms → 20.7 ms`, `the rest`: `3.9 ms → 13.8 ms`, max `89.4 ms`). | **REVERTED** |
| **`mapped_bytes()` + `buffer_slot_gone()` in `heap_buffer_pass` (`draw.rs`)** | **REGRESSION + ZERO BENEFIT:** Ran `QueryWorkingSetEx` across thousands of `View::Placed` buffer slots/frame, spiking `heap buffers` up to `49.8–65.5 ms` (vs `13–15 ms`), yet only unmade **`1` slot in 10 minutes** (`unmapped_buffer_slots_unmade=1`) because GTA VI keeps its bindless buffer virtual pools committed. | **REVERTED** |
| **Lock-free `away_len` fast path in `HostHeap::texture_slot_here()`** | Avoids locking `self.away` mutex on every live texture slot when `away` is empty. Zero downside. | **KEPT** |
| **`VICTORY_WINDOW_KB=1024` + `VICTORY_WINDOW_TAILS=1` (A/B test)** | **WORSE:** Used *more* Shared GPU RAM (`6,385–6,802 MB` vs `6,176–6,463 MB`) and added `+2–3 ms` copy overhead due to overlapping windows. Matches CGBJ's own `Did not work` note (`256 + TAILS` = 5.5 GB vs 3.3 GB). | **NOT ENABLED** |
| **`VICTORY_POOL_BLOCK_MB=4` and `=8`** | **INSTANT CRASH (`0x80070057` `E_INVALIDARG`)** on `ID3D12GraphicsCommandList::Close()` at frame 32 (`4 MB`) and frame 64 (`8 MB`). `16 MiB` is the minimum safe block size (sailed past frame 256 & 37 min cleanly). | **REVERTED TO `16`** |
| **`VICTORY_FETCH_CHECK=1`** | Actively catches & repairs `1.2–11.25` torn `RELAY_COPY` readback pieces/frame (`100%` repaired whole) for ~`3–5 ms/frame` on parallel landing threads. Does **not** eliminate the giant stretched polygon (see Section 5). | **CURRENTLY ON IN `[10]`** |
| **Chroma-safe `ambient.rs` + magenta-probe guard + `VICTORY_AMBIENT_AIR=1.5`** | **BIG VISUAL WIN, 0 ms COST:** Preserves real dynamic `0.8` GI & indoor lighting, removes diffuse neon-magenta bleed and cuts backlit cloth magenta ~80%. | **KEPT** |

---

## 4. Current Active Configuration (Launcher Option `[10]`)

In `Launch-VIctory.ps1` (with `gta6-launcher.settings.json`: `series-s`, `1920x1080`, `renderScale=0.67`, `upscalerMode=fsr4`, `saveModOn=true`, `neutralAmbient=false`, `safeXtx=false`):

```text
VICTORY_TEXTURE_NO_WAIT=1    VICTORY_RELAY=2              VICTORY_WIDE_BACK=1
VICTORY_CARD_REHASH_RUNS=1   VICTORY_JOIN_COPIES=1        VICTORY_INDIRECT_WINDOW=1
VICTORY_RELAY_COPY=1         VICTORY_CARD_STEPS=2         VICTORY_INDIRECT_BATCH=2
VICTORY_MAP_THREADS=1        VICTORY_TITLE_PRIORITIES=0   VICTORY_CARD_AWAKE=1
VICTORY_SHOW_AFTER=1         VICTORY_FETCH_CHECK=1        VICTORY_D3D12_DRED=light
VICTORY_SKIP_PIPELINES=none  VICTORY_THIN=1               VICTORY_THIN_THREADS=4
VICTORY_JOIN_PARTS=1         VICTORY_UPLOAD_AHEAD=1       VICTORY_CARD_BUFFERS_MIN_KB=64
VICTORY_CARD_BUFFERS_MB=1024 VICTORY_TEXTURE_POOL=1       VICTORY_POOL_BLOCK_MB=16
VICTORY_LEVELS_ON_DEMAND=0   VICTORY_AMBIENT=0.8          VICTORY_AMBIENT_AIR=1.5
VICTORY_OWN_UPSCALER=0       VICTORY_FIDELITYFX_DIR=<GameDir>
```

---

## 5. Remaining Open Issues & Recommended Next Steps for Claude

1. **Long-Session VRAM Stranding in `16 MiB` Texture Pool Blocks (Causes Black Shirt Patches After ~25 min):**
   - Since `VICTORY_POOL_BLOCK_MB=4` and `8` crash with `0x80070057`, we must stay on `16 MiB` blocks.
   - After 20–25+ min of driving across districts, `MB of texture blocks free` climbs to `~2.4–2.5 GB` stranded inside partially-occupied `16 MiB` blocks, pushing VRAM to `9.9 GB / 11.47 GB` and starving ped/clothing decoration bakes.
   - **Recommended fix:** Implement an **intermittent sparse-block drainer** in [pool.rs](../crates/victory-gpu/src/pool.rs) + [resource.rs](../crates/victory-gpu/src/resource.rs):
     - When VRAM > ~80%, mark blocks with `< 15%` occupancy as `draining` so `Pool::take_ripe()` stops placing new textures into them.
     - Have `resource::let_go_idle()` prioritize evicting unreferenced idle textures inside `draining` blocks so those blocks empty to `whole()` and return cleanly to D3D12.
     - *(Also note: glowing white "cyborg eyes" on Jason & NPCs in the shop turned out NOT to be missing textures — both characters' eyes and the glass cases blew out white together from unoccluded indoor specular sky reflections with RT off, and looked normal at other angles.)*

2. **Intermittent Stretched/Exploding Mesh Polygon:**
   - Still occurred intermittently in the shop even with `VICTORY_FETCH_CHECK=1` ON.
   - **Recommended next step:** A/B test **`VICTORY_CARD_STEPS=1`** (or `0`) and **`VICTORY_INDIRECT_BATCH=1`** to isolate whether `CARD_STEPS=2` or `INDIRECT_BATCH=2` is racing a skinned/cloth vertex buffer. (And if `VICTORY_FETCH_CHECK=1` isn't noticeably helping tree flicker vs the ~3–5 ms merge cost, it can be toggled off.)

3. **Residual Faint Purple/Green Tint on Backlit Cloth (Curtains, Hanging Banners):**
   - Our `ambient.rs` fix knocked out diffuse magenta GI bleed and cut backlit cloth magenta ~80%, leaving only a faint pastel tint + occasional green edge on thin backlit cloth.
   - This comes from a separate **subsurface/transmission** shader pass beyond `CS_ScreenProbes_TemporalResolve` (check `docs/bug-journal.md` note on transmission prefilter or inspect shaders writing transmission/backlit radiance).

4. **Long-Session Host RAM / GPU Shared Growth (Without Touching the Hot Path):**
   - Why `LOOSE` 4 MiB shadow windows accumulate over 30–40 min: `BufferSweep::ranges` (`draw.rs`) and `HostHeap::kept` (both title slots and the 1,048,576-slot circular dynamic pool) pin `Arc<Shadow>` / COM refs so `shadow::let_go_idle()` sees `strong_count > 1` or `references > 1`.
   - **Critical lesson learned:** NEVER do per-slot D3D12 calls or `retire()` inside `HostHeap::release()`, and NEVER call `mapped_bytes()` per slot inside `heap_buffer_pass`.
   - **Safe approach if RAM pressure returns on 30+ min drives:** Add a **low-frequency, off-hot-path** sweep (e.g., only once every 5–10 seconds when `residency::pressured()` is true) that cleans a bounded batch of *inactive* freed dynamic slots using a single batched `CopyDescriptorsSimple` over contiguous free runs, or lowers `HostHeap::dynamic` from `1,048,576` (`DYNAMIC << 2`) to `262,144` (`DYNAMIC`, if peak dynamic slot demand fits) so the circular cursor naturally overwrites stale `kept` refs 4× sooner with zero extra work.

5. **CPU-Bound Scaling in Dense Scenes (`4.6–9.4 fps` when `thin` hits 45k–62k calls/frame):**
   - GPU sits at `41–57%` 3D utilization while `VICTORY_THIN_THREADS=4` burns `240–433 ms` CPU/frame and `VICTORY_ASYNC_SUBMIT` burns `75–120 ms` CPU/frame.
   - Worth testing `VICTORY_THIN_THREADS=6` on the 8C/16T 5700X (watch for contention with the 4 landing threads and game threads).

---

## 6. Quick Reference — Key Logs & Test Commands

- **Live gameplay log:** `logs\last-victory.log` (read live via `FileStream` with `FileShare.ReadWrite` — do NOT add `Flush($true)` to `Launch-VIctory.ps1`).
- **Automated 3D-world test harness:** `<scratch>\run-diag.ps1` (uses `VICTORY_KEYS='12:Enter,16:Enter,...'` to auto-enter gameplay).
- **Build & targeted tests:**
  ```powershell
  Set-Location '<workspace>'
  cargo test -p victory-gpu --lib ambient:: -- --test-threads=1
  cargo test -p victory-gpu --lib list::thin:: -- --test-threads=1
  cargo build --release --bin victory
  ```
- *(Note: `descriptor::host::tests::views_are_made_beside_the_heap_and_copied_in` is a pre-existing failure on AMD drivers due to shader-visible CPU descriptor handle layout; all other 36/37 `descriptor::host` tests pass.)*
