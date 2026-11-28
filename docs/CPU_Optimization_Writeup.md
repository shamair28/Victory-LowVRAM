# CPU-Side Optimization: Write-Up

**Date:** 2026-11-26
**Build:** `<workspace>` (launcher `[10]`, Ports = CPU)
**Hardware:** Ryzen 7 5700X (8C/16T), RX 6700 XT 12 GB, 32 GB DDR4
**Details:** `RDNA_Port_Writeup.md`. Patches: `<workspace>-backups\renderer-ports-patches\`

## The problem
In busy scenes (6,000+ draws a frame) this build is limited by the CPU, not the GPU. Every frame, the layer has to do four kinds of work before the card can run anything:
- record the game's commands into D3D12 lists (`THIN`, 4 threads);
- find which of the game's descriptor records and buffers changed, by asking Windows which memory pages were written, then comparing them;
- copy constant buffers and other title memory up to the card;
- copy results back to title memory.

The GPU sat 41–57% busy while waiting on this.

## What was done
The fork was missing upstream work, so 54 commits were replayed onto it, in history order:
- the missing VIctory-7900XTX commits;
- VIctory-7900XTX's Renderer Ports;
- all of VIctory-RDNA's CPU work.

Wherever upstream and CGBJ disagreed, CGBJ's code was kept.

### 1. Less work per frame (Renderer Ports, from VIctory-7900XTX)
| Port | Switch | What it saves |
|---|---|---|
| 1 | `PORT_CONSTANTS` | The game's 32-bit graphics heap (185 MB) is read by the card where it is, so nothing is copied up or back for it. |
| 2 | `PORT_DESCRIPTORS` | The game's own descriptor stores are patched to report which slot they wrote. Before, changed heap pages were found by page-write tracking and every record on them was compared. |
| 6 | `PORT_GUARD` | Memory-write guards share one lock between page faults and refreshes, and refresh planning runs on the helper threads instead of the submitting thread. |
| 7 | `PORT_JOURNAL` | Heap records are requested when the game submits, not later while the frame is being prepared, and the record of changed pages is split into parts with their own locks. |

### 2. Cheaper copies and barriers (VIctory-7900XTX)
- **`UP_QUEUE`:** uploads into card memory go through the GPU's copy queue, off the main command list.
- **`JOIN_BARRIERS`:** neighbouring resource barriers are merged into a single D3D12 call.
- **`SYNC_IN_PLACE`:** heap records are compared where they lie in memory, once each, with AVX2, instead of being copied out first.

### 3. Hot-path cleanups (VIctory-RDNA)
- **Buffer sweep dedup:** stops the `heap buffers` pass from creeping from ~10 ms to 40+ ms over long sessions.
- **Packed descriptor allocator:** dynamic descriptor slots are tracked in a packed bitset, freed with one lock per command list instead of thousands of locks a frame.
- **Parallel texture readbacks:** they are landed across several threads with a reused scratch buffer.
- **Lock-free fast paths:** for shadow-buffer checks and empty descriptor slots.
- **AVX2 scan of written memory** and **merged `VirtualProtect` calls** for runs of guarded pages.
- **Skipped redundant writes:** of null descriptors and unchanged stride words (the strides sit in uncached GPU-visible memory).

### 4. Tuned for this CPU, not a 24-thread one
- `THIN` stays at 4 threads. RDNA's default of 8–12 would compete with the game on an 8-core CPU.
- Landing threads went from 4 to 5 and record threads from 6 to 5 (their default is a third of the hardware threads).

## Results (same PC, median, 2-minute warm-up skipped)
| Scene | Before: XTX + CGBJ build | After: this build, Ports = CPU |
|---|---|---|
| Light (< 3k draws): CPU prep / fps | 37.3 ms / 10.1 fps | **31.0 ms / 19.2 fps** |
| Medium (3–6k): CPU prep / fps | 43.0 ms / 8.5 fps | **36.8 ms / 14.6 fps** |
| Dense (6k+): CPU prep / fps | 54.3 ms / 6.7 fps | **43.9 ms / 10.9 fps** |

- **CPU prep:** 19–20% lower in every scene band.
- **Frame rate:** up about 60–90%. Part of that gain also comes from fixing the `THIN` device resets, the upload queue and the texture pool.
- **Draws dropped for want of a pipeline:** about 270 per frame on the pre-port build, about 115 now.
- **Stability:** 30 minutes with 0 device removals.

Measured from a live session (17:02–17:15, Claude and Chrome closed) against the earlier `[9]` session. These are not same-scene replays.

## Toggle
Launcher key `[O]`, or `-Ports` on the command line:
- **OFF:** none of the ports.
- **CPU (current):** the ports above, `UP_QUEUE`, `JOIN_BARRIERS`, `ASK_SPREAD`.
- **FULL:** adds Port 5 (constant buffers read in place), `PORT_BUFFERS` and in-place mapping capped at 1 GB.
  - Its first run re-translates every shader.
  - In-place mapping pins game memory in RAM.

SafeXtx (`[J]`) turns the ports off.

## Still CPU-bound
Dense scenes still record and submit about 45–60k calls a frame. Next steps, in order of risk:
1. Try FULL: Port 5 and in-place buffers remove most per-frame constant-buffer copies.
2. Try `VICTORY_THIN_THREADS=6`.
