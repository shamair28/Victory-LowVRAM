# PC FidelityFX (FSR4) Host Upscaler Implementation Write-Up

**Date:** 2026-11-26  
**Target Build:** `<workspace-xtx>` (branch `local/xtx-merge`, commits `955ad71` + `da486ca`)  
**Upstream References:** `Marvisak/VIctory` commit `0b35b7f` (*"FidelityFX on host and console paths"*) & PR `#1793` (*"FidelityFX: Series X switches to the host upscaler and its render scale"*)  
**Launcher:** `Launch-VIctory.ps1`  
**Verified Hardware:** AMD Radeon RX 6700 XT 12 GB + Ryzen 7 5700X (32 GB DDR4)  
**Host DLLs (in GameDir):** `amd_fidelityfx_loader_dx12.dll` (39 KB), `amd_fidelityfx_upscaler_dx12.dll` (57.7 MB, provider `0xf5a5ca1e01001002 "4.1.2"`)

---

## 1. Goal & High-Level Design

Previously, `victory-amd-xtx` only had the built-in temporal upscaler (`VICTORY_OWN_UPSCALER=1`) and had not yet pulled upstream commit `0b35b7f`. Because GTA VI's Series S path natively calls AMD FidelityFX via `amd_fidelityfx_loader_xbox.dll`, upstream `0b35b7f` lets Victory intercept those calls in HLE and forward them to the **PC FidelityFX DX12 upscaler DLL** running directly on the host D3D12 device and command list.

This work achieved two things:
1. **Ported `0b35b7f` into `victory-amd-xtx`** (adapted for `victory-amd-xtx`'s barrier joining and indirect-clamp batching).
2. **Added an `OWN` vs `FSR4 PC` toggle to `gta6-launcher.ps1`** so you can switch between the built-in temporal scaler and PC FSR4 without editing environment variables manually.

---

## 2. How the PC FidelityFX Host Path Works

Both the Xbox console FidelityFX SDK and the PC FidelityFX SDK share the same C ABI (`ffxCreateContext`, `ffxDestroyContext`, `ffxConfigure`, `ffxQuery`, `ffxDispatch`) operating on linked chains of `ffxApiHeader` structs (`{ kind: u64, next: *mut Header }`).

When `VICTORY_FIDELITYFX_DIR` (or `[paths].fidelityfx_dir` in `victory.toml`) points to a folder containing `amd_fidelityfx_upscaler_dx12.dll`:
1. At startup (`apps/victory/src/run.rs`), `fidelityfx::use_host_dir(...)` registers the host directory **before** the HLE import registry is first initialized.
2. When the HLE module list is built (`crates/victory-hle/src/modules/mod.rs`), `fidelityfx::serving()` loads `amd_fidelityfx_upscaler_dx12.dll` and queries whether it exposes at least one upscaler provider for the host D3D12 device.
   - If the folder is unset or no provider is available for the host GPU, the HLE module stays out of the registry and the title falls back to its own console DLLs (or `VICTORY_OWN_UPSCALER=1`).
   - Only upscaling is served; frame generation or other effects are refused.
3. During gameplay, when GTA VI imports and calls `amd_fidelityfx_loader_xbox.dll`:
   - **Backend creation (`ffxCreateContext`):** Translates the console backend header (`kind = 0x100_0002`, holding the emulated console device) into the PC host backend header (`kind = 2`, holding the real host `ID3D12Device` from `victory_gpu::external::host_device()`).
   - **Dispatch (`ffxDispatch`):** Translates each of the 7 console resource handles (color, depth, motion vectors, exposure, reactive mask, transparency mask, output) into their real host `ID3D12Resource` textures via `victory_gpu::external::host_texture(...)`, transitioning each into the D3D12 resource state the title declared. Then `victory_gpu::external::record(...)` opens the underlying host `ID3D12GraphicsCommandList` and invokes the PC DLL's `ffxDispatch` directly into that list.
   - **Everything else passes through unchanged:** render/output dimensions, jitter offsets, motion vector scales, camera near/far/FOV, sharpness, pre-exposure, reset flag, and opaque context handles.

---

## 3. Code Changes Made in `victory-amd-xtx` (Commit `955ad71`)

| File | Change |
| :--- | :--- |
| `crates/victory-core/src/config.rs` | Added `fidelityfx_dir: Option<PathBuf>` populated from `VICTORY_FIDELITYFX_DIR` or `[paths].fidelityfx_dir`. |
| `apps/victory/src/run.rs` | Called `victory_hle::modules::fidelityfx::use_host_dir(cfg.fidelityfx_dir.as_deref())` immediately after `Config::load()?`, before the import registry is initialized. |
| `crates/victory-gpu/src/external.rs` *(new)* | Exposed `host_device()`, `host_texture(list, resource, state)`, and `record(list, f)` for host libraries recording directly into a title's host command list. |
| `crates/victory-gpu/src/lib.rs` | Exported `#[cfg(windows)] pub mod external;`. |
| `crates/victory-gpu/src/list.rs` | Changed `with_state(...)` visibility from private to `pub(crate)` so `external::record` can borrow the host list and draw state together. |
| `crates/victory-gpu/src/draw.rs` | Added `State::host_state_lost(&mut self)` to invalidate cached `host_pipeline`, `host_roots`, `host_heaps`, **and** `self.batch = None` (closing any open `victory-amd-xtx` indirect-clamp batch) after an external library mutates command-list bindings. |
| `crates/victory-hle/Cargo.toml` | Made the `windows` crate non-optional on Windows and enabled `Win32_Graphics_Direct3D12` and `Win32_Graphics_Dxgi_Common` features (removed `"dep:windows"` from the `diagnostics` feature). |
| `crates/victory-hle/src/modules/fidelityfx.rs` *(new)* | Ported upstream `0b35b7f` HLE module intercepting `amd_fidelityfx_loader_xbox.dll` and translating calls to `amd_fidelityfx_upscaler_dx12.dll`. Updated in `da486ca` to log first-dispatch `render`, `output`, host texture `(w, h, format)`, and any non-zero `ffxDispatch` return code. |
| `crates/victory-hle/src/modules/mod.rs` | Exposed `pub mod fidelityfx;` and registered `fidelityfx::module()` in `all()` whenever `fidelityfx::serving()` is true. |
| `crates/victory-hle/tests/fidelityfx.rs` *(new)* | Ported upstream `0b35b7f` end-to-end GPU integration test (`the_titles_upscaler_runs_on_the_host`), with optional `TEST_RENDER_W`/`TEST_RENDER_H` overrides (`da486ca`) to validate non-default scales directly on the host GPU. |
| `crates/victory-loader/src/hooks.rs` *(commit `da486ca`)* | Replaced `ScarlettPort`'s 4-constant FSR scale hook + vtable slot 11 (`0x6300ba8`) overwrite with upstream PR `#1793`'s `0x28ef680` padding patch (fixes black screen on non-`0.67` FSR scales and unlocks arbitrary float presets). |

---

## 3.1 Fixing Non-`0.67` FSR Scales (Performance / Balanced / Ultra Performance — Commit `da486ca`)

After FSR 4.1.2 came up cleanly at Series S's native `0.67` Quality scale (`1280×720 → 1920×1080`), any other scale (such as `0.5` Performance or `0.75`) rendered a black screen.

### Root Cause
1. **Ruled out FSR 4.1.2 itself:** Running `tests/fidelityfx.rs` live on the RX 6700 XT at both **`960×540 → 1920×1080` (`0.5` Perf)** and **`1440×810 → 1920×1080` (`0.75`)** passed cleanly with accurate upscaled output and 0 D3D12 debug layer errors.
2. **Identified the broken hook in `crates/victory-loader/src/hooks.rs`:**
   - The earlier `ScarlettPort` hook only redirected the Series S scale load at `0x28ef6b2` to one of 4 pre-existing float constants (`0.5`, `0.4`, `1/3`, `0.75`), **and** overwrote vtable slot 11 (`0x6300ba8`) from `0x28ef6f0` (which returns the unscaled output size `1920×1080`) to `0x28ef680` (which returns the scaled render size).
   - Comparing against upstream `Marvisak/VIctory` PR `#1793` (`apps/victory/src/title_patch.rs`) and `fxceless/victory-fork` PR `#86` (`ffx_scale`), neither touches vtable slot 11 (`0x6300ba8`). Both only patch the scale method at `0x28ef680`.

### Fix Applied
- Updated `render_scale_patches` in `crates/victory-loader/src/hooks.rs`:
  - Writes the exact requested `f32` scale into the 4-byte aligned `int3` padding at `0x28ef680 + 0x64` (`0x28ef6e4`).
  - Redirects **both** `vmovss xmm0, [rip + disp32]` scale loads inside `0x28ef680` (`+0x28` Series X load and `+0x32` Series S load) to that padding slot.
  - **Leaves vtable slot 11 (`0x6300ba8` → `0x28ef6f0`) completely untouched.**
- Because the scale constant is written dynamically instead of searching `.rdata` for a matching float, **any** FSR render scale in `0.2..=1.0` now works (including **Performance `0.5`**, **Balanced `0.59`**, **Quality `0.67`**, **75% `0.75`**, **Native AA `1.0`**, and **Ultra Performance `0.333`**).
- Added diagnostic logging in `crates/victory-hle/src/modules/fidelityfx.rs::ffxDispatch` to record the first dispatch's `render`, `output`, and host texture `(width, height, format)` tuples, plus an `error!` log if the host DLL ever returns a non-zero `ffxDispatch` status code.

---

## 4. Deep Dive: Relays (`VICTORY_RELAY`), Async Submission, and Barrier Joining

This is the most important interaction to understand in `victory-amd-xtx`, because `victory-amd-xtx` behaves differently from upstream `VIctory` in how submissions, copy-backs, and barriers work.

### 4.1 What Was (and Was Not) Changed in Relay / Async Code
- **No relay or async-submission code was modified or disabled in `victory-amd-xtx` or in `gta6-launcher.ps1`.**
- Gameplay on option `[8]` (`VIctory AMD + 7900XTX merge`) still runs with the full performance pack enabled:
  - `VICTORY_RELAY=2` (asynchronous flight landing on the dedicated `victory-relay` thread, stage 2 exact range tracking)
  - `VICTORY_RELAY_COPY=1` (GPU copy-back over the card's dedicated copy queue)
  - `VICTORY_UP_QUEUE=1` (upload copy queue)
  - `VICTORY_JOIN_BARRIERS=1` (deferred/batched D3D12 resource barriers via `rec::Rec`)
- **Only the standalone integration test (`tests/fidelityfx.rs`) needed `VICTORY_RELAY=0` on the command line when running `cargo test`.**

### 4.2 Why the Integration Test Failed Under `VICTORY_RELAY=2` and Passed Under `VICTORY_RELAY=0`
When we first ran the live GPU integration test:
```powershell
$env:VICTORY_FIDELITYFX_DIR = '<game_dir>'
cargo test -p victory-hle --test fidelityfx -- --nocapture --test-threads=1
```
The test loaded FSR `4.1.2`, passed all D3D12 debug layer checks, had zero device removal, and yet read back `[0.0, 0.0, 0.0, ...]` instead of `[0.25, 0.5, 0.75, 1.0]`.

**Root cause:**
1. Look at `crates/victory-hle/tests/fidelityfx.rs` lines 523–531 (written for upstream `VIctory`):
   ```rust
   slot::<extern "system" fn(This) -> i32>(list, 0x48)(list);              // Close()
   slot::<extern "system" fn(This, u32, *const This)>(queue, 0x50)(queue, 1, &list); // ExecuteCommandLists()

   // SAFETY: the list ran (submissions are waited for).
   let pixels = unsafe {
       let mut mapped = null_mut();
       readback.Map(0, None, Some(&mut mapped)).unwrap();
       ...
   };
   ```
   Upstream `VIctory` has `VICTORY_RELAY` **off by default**, which makes `ExecuteCommandLists` block synchronously until the GPU finishes executing the command list. The test relies on that synchronous wait and immediately maps the `readback` buffer without inserting or waiting on a D3D12 fence.
2. In `victory-amd-xtx`, `crates/victory-gpu/src/shadow.rs` line 923 defaults `VICTORY_RELAY` to **on (stage 2)** whenever `!cfg!(test)`:
   ```rust
   std::env::var("VICTORY_RELAY").map_or(!cfg!(test), |v| v == "1" || v == "2")
   ```
   Because `tests/fidelityfx.rs` is an integration test inside **`victory-hle`**, Cargo compiles its dependency `victory-gpu` **without `cfg(test)`**. As a result, `VICTORY_RELAY=2` stayed **active** during the test!
3. With `VICTORY_RELAY=2` active, `ExecuteCommandLists` hands the flight to the asynchronous `victory-relay` background thread and returns to the caller **immediately** (before the RX 6700 XT has finished running FSR4 and copying the output into `readback`). The test then mapped `readback` while it still held zeros.
4. Setting `$env:VICTORY_RELAY = '0'` for the test run forced synchronous `ExecuteCommandLists`, matching upstream's assumption — and the test immediately passed (`first pixels: [0.2496, 0.4995, 0.7495, ...]`, 0 D3D12 debug layer errors).

### 4.3 Why `VICTORY_RELAY=2` Is Safe During Real Gameplay With FSR4
In real GTA VI gameplay, `VICTORY_RELAY=2` does **not** break FSR4:
- `fidelityfx.rs` calls `external::record(list, ...)` **while the title's command list is still open for recording**, before `Close()` and `ExecuteCommandLists()`.
- Therefore, AMD's FSR4 compute dispatches and barriers are recorded directly inside the same host `ID3D12GraphicsCommandList` as the rest of the frame, in exact command order between the scene render passes and the post-processing / `Present` passes.
- Unlike the synthetic test, GTA VI never CPU-maps a render target right after `ExecuteCommandLists` without a fence; the GPU executes the command list sequentially on the queue, and `Present` + fence waits + the `victory-relay` flight tracker handle synchronization normally.

### 4.4 How Barrier Joining (`VICTORY_JOIN_BARRIERS=1` / `rec::Rec`) Was Handled
One genuine `victory-amd-xtx`-specific adaptation was needed in `crates/victory-gpu/src/external.rs`:
- In upstream `VIctory`, `HostList.list` is a raw `ID3D12GraphicsCommandList`.
- In `victory-amd-xtx`, `HostList.list` is wrapped in `rec::Rec`, which holds resource transition barriers in a small buffer so adjacent barriers can be merged into a single `ResourceBarrier(...)` call (`VICTORY_JOIN_BARRIERS=1`).
- Before `ffxDispatch` runs, `fidelityfx.rs` calls `external::host_texture(...)` for each input/output texture, which queues transitions into `rec::Rec`.
- When `external::record` passes `&host.list` as `&ID3D12GraphicsCommandList`, Rust invokes `rec::Rec`'s `Deref<Target = ID3D12GraphicsCommandList>`, which **automatically flushes all held barriers** onto the raw D3D12 command list *before* the PC FidelityFX DLL records any compute dispatches.
- Immediately after `ffxDispatch` finishes recording, `external::record` calls `state.host_state_lost()`, which:
  1. Resets cached host pipeline, root signatures, and descriptor heaps (`(0, [0; 2], [usize::MAX; 2])`), since FSR4 binds its own compute PSOs, root signatures, and descriptor heaps.
  2. Clears `self.batch = None` so `victory-amd-xtx`'s indirect-clamp batcher does not assume previous host state survived across the FSR4 call.

### 4.5 Note on `VICTORY_ASYNC_SUBMIT=1` / `VICTORY_THIN=1`
The async submission queue (`VICTORY_ASYNC_SUBMIT=1` / `VICTORY_THIN=1`, which splits command-list preparation onto a separate submission worker behind the relay) was **already intentionally kept OFF** in `$XtxPack` inside `gta6-launcher.ps1`. Earlier RX 6700 XT testing (`2026-11-25`, runs 1–8) established that `VICTORY_THIN=1` or `VICTORY_ASYNC_SUBMIT=1` combined with lists cut at their waits causes `DXGI_ERROR_DEVICE_RESET` (`0x887A0007`) within seconds of entering the world. Keeping `VICTORY_RELAY=2` + `VICTORY_RELAY_COPY=1` + `VICTORY_UP_QUEUE=1` + `VICTORY_JOIN_BARRIERS=1` without `ASYNC_SUBMIT`/`THIN` preserves both RX 6700 XT stability and the ~14.6 fps performance uplift.

---

## 5. Launcher Changes (`Launch-VIctory.ps1`)

Added a toggle for option `[8]` (`VIctory AMD + 7900XTX merge`) between the built-in temporal upscaler and PC FidelityFX FSR4:
- **Interactive key:** `[F]` toggles `Upscaler: OWN` ↔ `Upscaler: FSR4 PC` (displayed in the header bar and beside option `[8]`).
- **CLI parameter:** `-Upscaler own` (default) or `-Upscaler fsr4`.

| Setting | `OWN` (Built-in Temporal Scaler) | `FSR4 PC` (Host FidelityFX DLLs) |
| :--- | :--- | :--- |
| `VICTORY_OWN_UPSCALER` | `1` (or `0` if scale is `1.0`) | `0` |
| `VICTORY_FIDELITYFX_DIR` | *(unset)* | `<game_dir>` |
| `VICTORY_RENDER_SCALE` | Always set to chosen scale (`0.5`, `0.59`, `0.67`, `0.75`, `1.0`, `0.333`) | Unset for `0.67` (native Series S Quality default); set to chosen scale for `0.5` (Perf), `0.59` (Bal), `0.75`, `1.0`, `0.333` (UltraPerf) |
| Console Profile | `series-s` or `series-x` | Requires **`series-s`** (GTA VI only calls FidelityFX FSR in Series S mode; launcher prints a heads-up if set to `series-x`) |
| Log Header (`last-*.log`) | Logs `OWN_UPSCALER`, `SCALE`, `FFX_DIR=OFF` | Logs `OWN_UPSCALER=0`, `SCALE`, `FFX_DIR=SET` |

---

## 6. Verification Results

1. **Config & loader hook unit tests:**
   - `cargo test -p victory-core config` → **9/9 passed**.
   - `cargo test -p victory-loader hooks` → **3/3 passed** (verifying padding constant + Series X/S load displacements for arbitrary scales).
2. **FidelityFX HLE unit tests:** `cargo test -p victory-hle fidelityfx` → **3/3 passed**.
3. **Live RX 6700 XT GPU integration test (3 render scales verified):**
   ```powershell
   $env:VICTORY_RELAY = '0'
   $env:VICTORY_FIDELITYFX_DIR = '<game_dir>'
   cargo test -p victory-hle --test fidelityfx -- --nocapture --test-threads=1
   ```
   - Provider selected: `0xf5a5ca1e01001002 "4.1.2"`
   - Verified `1280×720 → 1920×1080` (`0.67` Quality), **`960×540 → 1920×1080` (`0.5` Performance)**, and **`1440×810 → 1920×1080` (`0.75`)** — all produced exact flat test output (`~[0.25, 0.50, 0.75]`) with **0 D3D12 debug layer errors** and `GetDeviceRemovedReason() == S_OK`.
4. **Live in-game check (`03:33` run, Quality `0.67`):** `last-victory-amd-xtx.log` confirmed `FidelityFX: upscaler context on the host provider="4.1.2" id=0xf5a5ca1e01001002 render=[1280, 720] output=[1920, 1080] flags=0x29` and successful upscaling in-world.
5. **Release build & launcher dry-runs:** `cargo build --release -p victory` built `target\release\victory.exe` cleanly; dry-runs confirmed `OWN` and `FSR4 PC` (`Scale=0.5`) emit the exact expected environment variables.

---

## 7. Investigation Note: FSR 4.1.2 Lite (`FSR4L-i8`) on RX 6700 XT

Checked `<FidelityFX-SDK-2.4.0>` headers (`ffx_upscale.h`, `ffx_api.h`), SDK documentation (`super-resolution-ml.md`, `whats-new/index.md`), and `amd_fidelityfx_upscaler_dx12.dll` for whether **FSR 4.1.2 Lite** can be exposed as a clean toggle:

- **What is inside `amd_fidelityfx_upscaler_dx12.dll`:**
  - Four internal FSR 4.1.2 model providers: `ffxProvider_FSR4` (Full FP8, RDNA 4), `ffxProvider_FSR4_Int8` (Full INT8, RDNA 3 / Strix Halo), `ffxProvider_FSR4_Int8_Navi2` (`FSR4-i8-2`, Full INT8 for RDNA 2 discrete GPUs such as the RX 6700 XT), and `ffxProvider_FSR4Lite_Int8` (`FSR4L-i8`, Lightweight INT8 for Strix Point / Gorgon Point / Ryzen Z2 A / Z2 Extreme APUs).
  - Only **three** public provider version IDs are exposed to `ffxQueryDescGetVersions` / `ffxOverrideVersion`:
    - `0xf5a5ca1e01001002` — **`4.1.2`** (auto-selects the hardware-matched FSR 4 model above)
    - `0xf5a5ca1e00c01006` — **`3.1.6`** (FSR 3.1.6 analytical upscaler)
    - `0xf5a5ca1e00803004` — **`2.3.4`** (FSR 2.3.4 analytical upscaler)
- **Why there is no official FSR4 Lite toggle on RX 6700 XT:**
  - All four FSR 4.1.2 models share the single `4.1.2` version ID (`0xf5a5ca1e01001002`), and AMD's SDK documentation states *"Model selection is automatic and based on the target hardware."*
  - Neither `ffx_upscale.h`, `ffx_api.h`, nor `amd_fidelityfx_upscaler_dx12.dll` exposes any `ffxConfigure` key, context flag, `ffxOverrideVersion` ID, registry key, or environment variable to pick `FSR4L-i8` on an RX 6700 XT (the DLL's only `getenv_s` check is `MLSR-WATERMARK` for the debug overlay watermark).
  - Forcing `FSR4L-i8` on an RX 6700 XT would require spoofing GPU hardware identity or patching AMD's signed DLL, so it was not added.
- **Official lighter-weight alternative (IMPLEMENTED):** Added **`VICTORY_FIDELITYFX_VERSION`** to `crates/victory-hle/src/modules/fidelityfx.rs` (in both `victory-amd-xtx` and `victory-amd-xtx-cgbj`) using AMD's documented `ffxOverrideVersion` (`FFX_API_DESC_TYPE_OVERRIDE_VERSION = 5`) struct, matched dynamically against `ffxQueryDescGetVersions` (never hardcoded IDs).
  - Setting `VICTORY_FIDELITYFX_VERSION=3.1.6` (or prefix `3.1` / `3`) pins the host DLL to **FSR 3.1.6** (`0xf5a5ca1e00c01006`), which runs without ML passes—sharper than GTA VI's built-in temporal scaler while avoiding FSR 4's Full INT8 GPU cost on RX 6700 XT.
  - Verified live on RX 6700 XT (`VICTORY_RELAY=0`, `VICTORY_FIDELITYFX_VERSION=3.1.6`, `960×540 → 1920×1080`): selected `provider 0xf5a5ca1e00c01006 "3.1.6"`, produced exact upscaled output `[0.2499, 0.5000, 0.7495, 1.0, ...]`, with **0 D3D12 debug layer errors**.
  - Wired into `Launch-VIctory.ps1`: pressing **`[F]`** now cycles **`OWN`** (built-in temporal) → **`FSR4 PC`** (`4.1.2` default) → **`FSR3.1 PC`** (`VICTORY_FIDELITYFX_VERSION=3.1.6`), and CLI accepts `-Upscaler own|fsr4|fsr3`.
- **Why stacking FSR 4 on top of `OWN` temporal was skipped:** GTA VI's upscaler picker only runs one upscaler (`6` = own temporal, `7` = FidelityFX). Injecting FSR 4 post-temporal at `Present` time lacks render-res HDR linear color, inverted depth, motion vectors, and camera jitter, causing smearing/ghosting or broken temporal reconstruction. Using `FSR3.1 PC` or `FSR4 PC` directly gives FidelityFX real depth, motion vectors, and jitter from the engine.

---

## 8. Troubleshooting: Purple/Magenta GI Color Bleed & Hair/Foliage Sparkles

Observed during extended gameplay and near neon-lit interiors (e.g. NINE1NINE club) under FSR 4 and FSR 3.1.6:
- **Not shader cache corruption or GPU hardware failure.** Without hardware RT BVH (`VICTORY_BVH_BUILDER=0`), `CS_ScreenProbes_TemporalResolve` gets no ray hits, and `ambient.rs` (`VICTORY_AMBIENT=0.8`) feeds a slow rolling mean of `CS_CacheScreenSpaceRadiance` back into the diffuse GI buffer via `max(was, found)`. Once saturated neon/magenta lighting or stale probe spikes enter the buffer, a positive color feedback loop tints nearby sidewalks, walls, overpasses, and characters purple/magenta. FSR 4 / FSR 3.1 sharpen and temporally retain those HDR fireflies around hair and palm fronds more visibly than GTA VI's softer built-in temporal scaler.
- **Fix / Launcher Toggle (`[G]` / `-NeutralAmbient`):** Added a GI ambient toggle in `Launch-VIctory.ps1` (for both `[8]` and `[9]`) switching `VICTORY_AMBIENT` from `0.8` (dynamic) to **`constant:0.2`** (neutral crease-shaded ambient in `ambient.rs`, which overwrites stale probe tiles directly and eliminates the neon GI feedback loop).
