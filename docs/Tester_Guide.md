# VIctory Low-VRAM Portable (AMD RDNA 2 / 8-12 GB VRAM Edition)

Self-contained portable bundle and working environment for the tuned `cgbj-lowvram` build with **bundled AMD FidelityFX SDK 2.4.0 DX12 DLLs** (FSR 4.1.2 + FSR 3.1.6 + FSR 3.1 Frame Generation 2x), **Renderer Ports**, **Auto-Scaled Thin/Land Worker Threads**, a **Save-Safe Internal Trainer + `F1` In-Game Status HUD**, **Portable Save Manager & PS5 Save Importer**, and **compiler dependency checking / rebuilding**.

## Quick Start

1. Double-click **`Launch-VIctory.bat`** (or run `.\Launch-VIctory.ps1` in PowerShell).
2. Press **`[6]`** to link your GTA VI Xbox dump folder (the folder containing `game_scarlett_master.exe` and `shaders.rpf`).
   - The launcher generates a local portable `victory.toml` storing shader cache (`.\cache\`), saves (`.\data\`), and logs (`.\logs\`) inside this folder.
3. *(Recommended on first run, after rebuilding, GPU driver update, or switching to `Ports=FULL`)* Press **`[3]`** (or **`[W]`**) to **Warm Shaders**.
4. Press **`[1]`** to **Launch GTA VI** (fresh installs start on the **Official Testing Preset** out of the box), **`[M]`** to reset to and launch the **Official Testing Preset**, or **`[E]`** to launch the **Official Testing Build with Memory Patch** (`[M]` + Memory Stack `[V]` ON).

## Official Testing Preset (`[1]` Default / `[M]` One-Key Reset)

| Setting | Value | Notes |
| --- | --- | --- |
| **Console Profile** | `SERIES-S` (`--console series-s`) | Required for GTA VI to invoke FidelityFX FSR & HUD-less plane |
| **Display & Render Scale** | `1920x1080` @ `0.67` | Quality-tier internal scale (`1286x723` → `1920x1080`) |
| **Upscaler** | `FSR4 PC` (4.1.2 INT8) | Uses bundled `.\fsr\` DX12 DLLs |
| **Frame Generation** | `FSR3 2x` (`ON`) | Standalone FSR 3.1 FG + Series S `HUDLessColor` plane (no UI warping) |
| **Renderer Ports** | `CPU` | Ports `1, 2, 6, 7` + `UP_QUEUE`, `JOIN_BARRIERS`, `ASK_SPREAD`, `SYNC_FINE` |
| **Worker Threads** | Auto-scaled (`THIN=6T / LAND=4T` on 16T+) | `4T/3T` on 12T CPUs, `4T/2T` on 8T CPUs |
| **Ambient** | `Dynamic 0.8 + Air 1.5` | Chroma-safe dynamic ambient + horizon air lift |
| **SaveMod Patch** | `ON` | In-memory unencrypted save support (required for imported PS5 saves) |
| **Controls** | `IJKL ON` (`VICTORY_CONTROLS=0`) | Classic pad + IJKL camera controls |
| **HeapSyncIdle / Safe** | `OFF` / `OFF` | Toggle `[H]` or `[J]` only if troubleshooting GPU hangs |
| **Memory Patch (`[V]`)** | `OFF` (Opt-in) | GPU Detile (`256/256 MB` fixed rings, `UploadAhead=0`) + 20 s Hang Watch; uses standard `.\cache\host-pipelines.bin` (no re-warm needed) |
| **Trainer** | `ON` (`$250k` default) | Save-safe internal trainer + `F1` in-game status HUD |

## In-Game Hotkeys (Status HUD & Save-Safe Trainer)

All trainer actions run safely on the game simulation thread, skip the game's cheat flag (`MarkCheatUsed`) so saves remain clean, and target whichever character you are currently controlling.

| Key | Action | Details |
| --- | --- | --- |
| **`F1`** | Toggle Status HUD | Shows/hides the compact top-left overlay (`FPS`, `FG:ON/WAIT/OFF`, `GOD:ON/OFF`, and 4s action toasts). Visible by default when Trainer or FrameGen is ON (set `VICTORY_HUD=0` to start hidden). |
| **`F5`** | Full Heal | Restores health and secondary vitals immediately without flagging cheats. |
| **`F6`** | Toggle God Mode | Auto-heals whenever HP drops below max; status shown live on the `F1` HUD. |
| **`F7`** | Add Cash (Safe-Capped) | Prioritizes **Checking** once unlocked (adds configured amount up to **`$2,000,000`**), otherwise tops up **Pocket Cash** safely up to **`$19,500`** (respecting the game's `$20,000` store-spend stack limit; clamps over-cap Pocket balances back to `$19,500`). Calls `RefreshCashUI()` immediately. |
| **`F8`** | Status Dump | Shows live HP, Wanted level, Pocket, Checking, and Stash balances on the HUD toast and in `.\logs\last-victory.log`. |
| **`F9`** | Clear Wanted Level | Instantly clears all Wanted stars, active police pursuits, and witnesses for you and active companions without flagging cheats. |

> **Tip:** Press `[C]` in the launcher to cycle the Checking cash increment (`$250k` / `$500k` / `$1M` / `$5k` / `$20k` / `$50k` / `$100k`), or `[T]` to disable the trainer.

## What Is Included

- `Launch-VIctory.bat` / `Launch-VIctory.ps1` - Standalone portable launcher (interactive menu + full CLI automation)
- `bin\victory.exe` - Prebuilt release binary compiled with `cargo build --release --locked -p victory`
- `fsr\` - Signed AMD FidelityFX SDK 2.4.0 DX12 DLLs (`amd_fidelityfx_loader_dx12.dll`, `amd_fidelityfx_upscaler_dx12.dll`, `amd_fidelityfx_framegeneration_dx12.dll`)
- `src\` - Full Rust source tree (pinned to Rust `1.98.1` via `rust-toolchain.toml`)
- `tools\ztrx-ps5-save-import\` - Bundled PS5 save converter (ASAV / JSAV / SLAYER1)
- `cache\`, `data\`, `logs\`, `save-backups\` - Self-contained local runtime directories (never touches `%LOCALAPPDATA%` unless you pull/sync via Save Manager). Logs automatically rotate `logs\last-victory.log` → `logs\prev-victory.log` on each launch.

## Key Features (Full Multi-Launcher Parity)

- **Actions:** Fast Launch (`[1]`), Sync / No-Relay Diagnostic Launch (`[2]`), `OFFICIAL TESTING PRESET` (`[M]`), `OFFICIAL TESTING BUILD WITH MEMORY PATCH` (`[E]`), Warm Shaders (`[3]`/`[W]`), Precompile PSOs Offline (`[B]` — compiles recorded title PSOs from `VICTORY_PIPELINE_BOOK=1` into the GPU driver cache, resumable with Ctrl+C), Portable Save Manager (`[4]`), Coloured AppData Save Importer (`[I]` — scans `%LOCALAPPDATA%\victory*` & `victory-*`, highlights the `[NEWEST]` story save, previews unencrypted `ASAV` mission titles, and auto-backs up before importing), Build / Re-Build with stale-source detection (`[5]`), Link Game Directory (`[6]`), Compiler Dependency Checker & Installer (`[7]`).
- **Toggles:** Display Mode (`[D]`), Render Scale (`[R]`: `0.67`/`0.6`/`0.5`/`0.75`/`1.0`/`0.334`), Upscaler (`[F]`: `FSR4 PC` / `FSR3.1 PC` / `OWN`), FSR 3.1 Frame Generation 2x (`[N]`), Renderer Ports `CPU/FULL/OFF` (`[O]`), Opt-In GPU Detile Memory Patch (`[V]`: fixed `256/256 MB` GPU Detile + `UploadAhead=0` + 20 s hang watch), Ambient Mode (`[G]`), HeapSyncIdle RDNA 2 Hang Guard (`[H]`), Safe Mode (`[J]`), IJKL Camera Controls (`[K]`), SaveMod Unencrypted Saves (`[P]`), Save-Safe Trainer (`[T]`), Trainer Cash Amount (`[C]`), Console Profile `Series S / Series X` (`[S]`).
- **CLI Automation:**
  ```powershell
  .\Launch-VIctory.ps1 -Action launch -FrameGen -Trainer -DryRun
  .\Launch-VIctory.ps1 -Action launch -MemoryStack -FrameGen -Trainer -DryRun
  .\Launch-VIctory.ps1 -Action launch -Ports full -Scale 0.6 -Upscaler fsr4 -DryRun
  .\Launch-VIctory.ps1 -Action import-appdata -DryRun
  .\Launch-VIctory.ps1 -Action import-appdata -Source newest
  .\Launch-VIctory.ps1 -Action build
  .\Launch-VIctory.ps1 -Action warm
  .\Launch-VIctory.ps1 -Action backup-saves -Name before-test
  .\Launch-VIctory.ps1 -Action import-ps5 -Source path\to\ps5-save.zip
  ```

## Logs & Crash Reports

Every launch automatically captures full stdout/stderr (including unhandled exception stacks and per-minute memory breakdowns) inside this portable folder:

- **Latest run log:** `.\logs\last-victory.log` (previous run automatically rotated to `.\logs\prev-victory.log` on next launch)
- **Per-minute memory CSV:** `.\cache\memory.csv` (private commit, VRAM, Rust heap, D3D12 upload/shared buffers, slot eviction, bindless feedback, and GPU detile ring stats)
- **Title Breakpad / crash dumps (if generated by the game):** `.\data\7952987A\temp\`

> **Tip when enabling `[V] Memory Stack`:** Press `[3]` (Warm Shaders) once after toggling `[V]` ON to pre-warm `.\cache\host-pipelines-feedback.bin` (it never touches or overwrites your default `host-pipelines.bin`).

## Rebuilding from Source

Press **`[5]`** in the launcher (or run `.\Launch-VIctory.ps1 -Action build`). It verifies Rust `1.98.1` (`x86_64-pc-windows-msvc`) and Visual Studio C++ Build Tools + Windows SDK (offering to install missing dependencies via `winget`/`rustup` upon confirmation), compiles `.\src\`, and copies the updated binary to `.\bin\victory.exe`. If you edit files in `.\src\`, the menu header flags the binary as `STALE` and offers to rebuild before launch.
