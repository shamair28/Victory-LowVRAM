# VIctory Low-VRAM (AMD RDNA 2 / 8–12 GB VRAM / 32 GB RAM)

A performance- and memory-focused fork of [VIctory](https://github.com/Marvisak/VIctory), a compatibility layer that runs an Xbox Series title natively on Windows from files supplied by the user.

This branch builds on [VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX), [VIctory-RDNA](https://github.com/XaviFortes/VIctory-RDNA), low-VRAM residency work, and [skornuta/victory-memory-stack](https://github.com/skornuta/victory-memory-stack) to keep **8–12 GB VRAM (AMD RDNA 2 Wave64)** and **32 GB system RAM** PCs stable, crash-free, and responsive without sacrificing visual fidelity.

**This repository contains no game files, proprietary binaries, or assets.** You must supply your own copy of the title. All tracked files are statically enforced by `cargo xtask policy` (see [docs/asset-policy.md](docs/asset-policy.md)). This project is not affiliated with or endorsed by any game developer or publisher.

---

## Target Hardware & Measured Baseline

Tuned and verified on:
- **CPU:** AMD Ryzen 7 5700X (8C / 16T)
- **GPU:** AMD Radeon RX 6700 XT (12 GB VRAM, RDNA 2 native Wave64, WDDM local budget `11,474 MB`)
- **RAM:** 32 GB DDR4 · Windows 11
- **Profile:** `--console series-s`, `1920x1080` @ `0.67` render scale, PC **FSR 4.1.2 INT8** + standalone **FSR 3.1 Frame Generation 2x**, `Ports = CPU`, `THIN = 6T / LAND = 4T`

| Scene Band | Native Base FPS | With FSR 3.1 FrameGen 2x | Notes |
| --- | --- | --- | --- |
| Menus, videos, loading | 30 fps | — | — |
| Light (`1k–4k` draws) | **19.5 fps** | **~39 fps** | `THIN=6T / LAND=4T` + `Ports=CPU` |
| Medium (`4k–6.5k` draws) | **13.3–14.6 fps** | **~27–29 fps** | `pool.rs` 7% hysteresis (`10×` less heap churn) |
| Dense (`6.5k–10k` draws) | **11.0–12.5 fps** | **~22–25 fps** | `0` device removals over 30+ min continuous runs |
| FrameGen stability | — | `off=0, failed=0, hudless=100%` | Deferred `submit`-thread delivery (zero UI warping) |

---

## Key Enhancements Over Upstream

### 1. RDNA 2 / 12 GB VRAM & 32 GB RAM Stability
- **Bounded `ID3D12CommandAllocator` Pool:** Eliminated `DXGI_ERROR_DEVICE_RESET (0x887A0007)` under `VICTORY_THIN=1` + `VICTORY_CARD_STEPS=2` caused by hitting AMD/WDDM's ~2,048 per-device command allocator ceiling (`PRELUDE_POOL` capped at `128`, `line.landed` capped to `bury_lag().min(4)`, `IDLE_MOST` bounded, lazy host list acquisition).
- **16 MiB Texture Pool + 7% `spares()` Hysteresis + Unlock-Before-Drop (`pool.rs`):** Prevents pre-allocation oscillation across the 85% VRAM line (`85% -> 78%` hysteresis cut heap churn **10×**), drops freed D3D12 heaps outside the pool mutex so WDDM destruction never stalls `victory-land`, and drains sparse blocks above `VICTORY_POOL_DRAIN_PERCENT`.
- **32 GB RAM Residency & OOM Guard (`residency.rs`):** Tracks live Windows physical RAM and commit headroom (`GlobalMemoryStatusEx`), applies soft prefetch caps and 500 ms allocation-failure backoff, and immediately recycles dynamic descriptor slots on submission completion (`Detached::release_tables`).
- **No-BVH RT Shader Skipping:** Skips ~1,000 `CS_RaytracingResolve` and `CS_ScreenProbes_ActivateRays` compute pipelines when `VICTORY_BVH_BUILDER=0`.

### 2. Native PC FidelityFX FSR 4.1.2 / 3.1.6 Upscaling & FSR 3.1 Frame Generation 2x
- **Thin-Compatible PC FidelityFX Bridge (`fidelityfx.rs`, `external.rs`, `list/thin.rs`):** Intercepts `amd_fidelityfx_loader_xbox.dll` and routes upscaling directly to AMD FidelityFX SDK 2.4.0 PC DX12 DLLs (`VICTORY_FIDELITYFX_DIR`), supporting **FSR 4.1.2 INT8** (default) and **FSR 3.1.6 analytical** (`VICTORY_FIDELITYFX_VERSION=3.1.6`).
- **Arbitrary Render Scales (`hooks.rs`):** Patches the console scale loads dynamically so `0.67` (Quality), `0.6` (`1152x648` Balanced — divisible by 8/16 to avoid odd-height cloth artifacts), `0.5` (Performance), `0.75`, `1.0`, and `0.334` all work cleanly.
- **Standalone FSR 3.1 Frame Generation 2x (`framegen.rs`, `VICTORY_FSR_FRAMEGEN=1`):** Uses the Series S dual-plane `HUDLessColor` surface for clean HUD interpolation and delivers inputs via `HostList::defer_framegen` on `victory-submit` to prevent `THIN` worker races.

### 3. CPU Optimization Pack (54-Commit XTX + Renderer Ports + VIctory-RDNA)
- **Renderer Ports 1, 2, 5, 6, 7 (`PORT_CONSTANTS`, `PORT_DESCRIPTORS`, `PORT_CBV`, `PORT_GUARD`, `PORT_JOURNAL`):** Plus `UP_QUEUE`, `JOIN_BARRIERS`, `SYNC_IN_PLACE`, `ASK_SPREAD`, `SYNC_FINE`, `BufferSweep` dedup, `DynamicBits` packed bitset allocator, parallel texture readbacks, AVX2 `word_runs`, and coalesced `VirtualProtect`.
- **Auto-Scaled Worker Threads:** Tuned for 8-core/16-thread CPUs (`VICTORY_THIN_THREADS=6` + `VICTORY_LAND_THREADS=4`, auto-scaled down on 8T/12T CPUs).

### 4. Vetted `skornuta/victory-memory-stack` Port (All Switches Opt-In / Off by Default)
Ported strictly per `AGENTS.md` Path B invariants without breaking existing defaults or `VICTORY_INDIRECT_CARD_BUDGET`:
- **Tier 1 — Telemetry, Hang Watch & Allocator/List Trim:** Striped per-thread Rust heap counter (`heapcount.rs`), `ID3DDestructionNotifier` call-site tracker (`memtel.rs`), 60 s `memory minute` logger + `<cache>\memory.csv` (`ramline.rs`), release-build stack dumps + `VICTORY_HANG_WATCH_S`, and `VICTORY_ALLOCATOR_TRIM=1` (`Spare::trim`, `trim_stale_idle`).
- **Tier 2 — 2-Line Slot Eviction + Bindless Shader Usage Feedback (`0006`+`0007` + `0009`–`0012`):** Shaders mark read view-heap texture slots into reserved slot `null - 1` (`VICTORY_BINDLESS_FEEDBACK=1`); unread bindless textures are evicted above VRAM high-water (`VICTORY_SLOT_EVICT=1`) with their slots parked to prevent re-upload thrash. Uses an isolated `host-pipelines-feedback.bin` pipeline library and isolated `shader_cache.rs` key so default runs are untouched.
- **Tier 3 — GPU Compute Detiling & Dynamic Ring Trim (`0001`+`0003`+`0014`+`0015`):** `Layout::copy_table` + compute-shader texture detiling on the GPU (`VICTORY_GPU_DETILE=1`) with dynamic ring trim (`VICTORY_GPU_DETILE_TRIM=1`) and lazy pooled `CpuStaging` fallback.
- *(Intentionally skipped upstream duplicates/conflicts: `0020` Prelude Pool — already covered by `VICTORY_LAZY_PRELUDE` + `PRELUDE_POOL`; `0023` Budget Pack — conflicts with default-ON `VICTORY_INDIRECT_CARD_BUDGET`; `0024` Compare in Pieces — superseded by 64 KiB `PAGE` buffers in `shadow.rs`.)*

### 5. Visual, Correctness & Quality-of-Life Fixes
- **Chroma-Safe Dynamic Ambient & Air Lift (`ambient.rs`):** Eliminates neon-magenta GI feedback bleed in shadows while preserving dynamic `VICTORY_AMBIENT=0.8` + `VICTORY_AMBIENT_AIR=1.5` lighting.
- **Silver / Mercury "Cyborg Eyes" Reflection Fix (`ambient.rs`, `draw.rs`):** `Role::Reflection` handling on `CS_UpdateHistory*` + `CS_BilateralBlurAndUpdateHistory*` (`VICTORY_AMBIENT_REFLECT=1.5`).
- **Upstream Safety Fixes:** BC7 rotation only in modes 4 & 5 (`6726920a`), placed-view padding & 1M ownerless cap (`502f54ce`), raw buffer view clamping (`aec85efb`), scalar unspill bounds (`8ddcf358`), and placed-view `alias_of` `Held` UAF pin (`#1487`).
- **Opt-In Save-Safe Internal Trainer v2.2 + `F1` Status HUD (`trainer.rs`, `host/hud.rs`):** Enabled only with `VICTORY_TRAINER=1`. Hooks `CheatManager::Update` at load time and dispatches `F5` (Heal), `F6` (God Mode), `F7` (Safe-Capped Cash), `F8` (Status), and `F9` (Clear Wanted) onto RAGE's own Serial Queue `#4` without ever calling `MarkCheatUsed`.

---

## Building & Running from Source

### Prerequisites
- **Windows 10/11 x64** with an AVX2 CPU and a Direct3D 12 GPU supporting **Shader Model 6.6** and **Mesh Shaders**
- **Rust `1.98.1`** (`x86_64-pc-windows-msvc`, pinned in `rust-toolchain.toml`) + **Visual Studio C++ Build Tools** + Windows SDK
- Your own Xbox Series dump of the title (stored **outside** this repository)
- *(Optional, for PC FSR 4 / FSR 3.1 / FrameGen)* AMD FidelityFX SDK 2.4.0 DX12 DLLs (`amd_fidelityfx_loader_dx12.dll`, `amd_fidelityfx_upscaler_dx12.dll`, `amd_fidelityfx_framegeneration_dx12.dll`) placed in a folder pointed to by `VICTORY_FIDELITYFX_DIR` (or `.\fsr\` in a portable layout)

### Build
```powershell
git clone https://github.com/shamair28/Victory-LowVRAM.git
cd Victory-LowVRAM
cargo build --release --locked -p victory
```

### Launch via Interactive Launcher (Recommended)
Run the included launcher script (supports both git checkouts — storing caches/saves in `%LOCALAPPDATA%\Victory-LowVRAM` outside `.victory-root` — and self-contained portable folders):
```powershell
.\scripts\Launch-VIctory.ps1
```
Or double-click `scripts\Launch-VIctory.cmd`:
1. Press **`[6]`** to link your game dump directory.
2. Press **`[3]`** once to pre-warm translated shaders (`victory shaders`).
3. Press **`[1]`** to launch with the **Official Testing Preset** (or **`[M]`** to reset & launch).
4. *(Memory Patch preset)* Press **`[E]`** to launch the **Official Testing Build with Memory Patch** (`[M]` + GPU Detile `[V]` ON: fixed `256/256 MB` GPU Detile rings + `UploadAhead=0` + `HangWatch 20s`, reusing your standard warmed `host-pipelines.bin`).
5. *(Offline PSO precompilation)* Every launch records all ~84,000 title pipelines asynchronously via `VICTORY_PIPELINE_BOOK=1`. After one boot to the menu/world, press **`[B]`** (`victory warm`) to precompile recorded D3D12 PSOs offline into your GPU driver cache (resumable anytime with `Ctrl+C`) to eliminate live PSO-compile hitches when entering new areas.

### Manual CLI Usage
```powershell
copy victory.example.toml victory.toml   # set game_dir, cache_dir, data_dir OUTSIDE this repo
target\release\victory.exe shaders --jobs 16 <game_dir>\shaders.rpf
target\release\victory.exe run --execute --console series-s <game_dir>\game_scarlett_master.exe
```

---

## Documentation

### Low-VRAM / RDNA 2 Fork Docs
- [docs/Experiments.md](docs/Experiments.md) — Living log of shipped wins, held-off backlog items, and reverted/abandoned dead ends (including `victory-memory-stack` audit and 6950 XT tester crash forensics)
- [docs/Tester_Guide.md](docs/Tester_Guide.md) — Quick-start guide, launcher keymap, Official Testing Preset, in-game `F1`/`F5`–`F9` hotkeys, and log/crash-report paths
- [docs/RDNA_Port_Writeup.md](docs/RDNA_Port_Writeup.md) — Technical breakdown of the 54-commit XTX + Renderer Ports 1–7 + VIctory-RDNA port
- [docs/CPU_Optimization_Writeup.md](docs/CPU_Optimization_Writeup.md) — CPU-side bottleneck analysis and before/after measurements on Ryzen 7 5700X
- [docs/FSR4_PC_Implementation_Writeup.md](docs/FSR4_PC_Implementation_Writeup.md) — PC FidelityFX FSR 4.1.2 / 3.1.6 HLE bridge, render-scale hooks, barrier joining, and relay interaction
- [docs/XTX_CGBJ_CherryPick_Writeup.md](docs/XTX_CGBJ_CherryPick_Writeup.md) — 32 GB RAM residency guard, immediate slot recycling, RT pipeline skipping, and streaming fixes
- [docs/Progress_Report.md](docs/Progress_Report.md) — Early RDNA 2 command-allocator crash root cause (`0x887A0007`), texture pooling, and memory-leak audit

### Upstream Architecture & Reference Docs
- [docs/architecture.md](docs/architecture.md)
- [docs/asset-policy.md](docs/asset-policy.md)
- [docs/findings.md](docs/findings.md)
- [docs/replay.md](docs/replay.md)
- [docs/bug-journal.md](docs/bug-journal.md)
- [docs/fork-ray-tracing.md](docs/fork-ray-tracing.md)
- [docs/README-fxceless.md](docs/README-fxceless.md)

---

## Credits

This project builds on the work of the broader VIctory community:
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors — core loader, runtime HLE services, D3D12 back end, shader recompiler, and FidelityFX bridge.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)** — foundational fork and community PRs.
- **[avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)** — `THIN` recording, `ASYNC_SUBMIT`, `UP_QUEUE`, `JOIN_BARRIERS`, `CARD_STEPS`, and Renderer Ports 1–7.
- **[XaviFortes/VIctory-RDNA](https://github.com/XaviFortes/VIctory-RDNA)** — `BufferSweep`, `DynamicBits`, parallel `texback`, AVX2 `word_runs`, and RDNA CPU hot-path cleanups.
- **[skornuta/victory-memory-stack](https://github.com/skornuta/victory-memory-stack)** — opt-in GPU compute detiling, 2-line VRAM slot eviction, bindless usage feedback, allocator/ring trimming, and per-minute memory telemetry.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)** — ray tracing fixes, cube gradients, sparse textures.
- **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)** — ambient light stand-in, pipeline workers, and work by romainhedouin.
- **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)** & **[myokex/victory-amd](https://github.com/myokex/victory-amd)** (with Spexivus, joroyt, tightfall, Joshua Odom).
- **Geckomacabre** and **cxy0072019-sketch** — texture read-back.
- **[XCL](https://github.com/ivall/xcl)** (GPL-2.0-only) — referenced for behavioral comparison; no code copied.

---

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE). The single non-source exception (`crates/victory-formats/src/bcpack-tables.bin`) is documented in [docs/asset-policy.md](docs/asset-policy.md).
