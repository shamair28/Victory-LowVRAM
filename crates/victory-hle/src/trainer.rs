//! Opt-in internal trainer for Grand Theft Auto VI (`game_scarlett_master.exe`
//! Xbox Series X|S build `1.0.2.1`, BLAKE3 prefix `b99f876b74d4a77f`).
//!
//! Enabled via `VICTORY_TRAINER=1` (cash delta configurable via
//! `VICTORY_TRAINER_CASH`, default `250000`).
//!
//! Thread-safety architecture:
//! - Hotkeys (`F5`..`F9`) are edge-detected at 125 Hz on `gameinput`'s host
//!   poll thread and latched into `PENDING_KEYS`.
//! - At image load time (before any title thread starts), [`install_hook`]
//!   patches the 5-byte `call 0x141bae8b0` inside the per-frame
//!   `CheatManager::Update` task wrapper (`0x141bae8a0`) to call our Rust
//!   trampoline before tail-jumping to `0x141bae8b0`.
//! - Whenever a hotkey is pending (or auto-heal is due), our hook enqueues a
//!   32-byte closure onto RAGE's built-in serial execution queue #4 via
//!   `EnqueueSerialCallback(4, &closure)` (`0x1402e5b80`) — the exact same
//!   serial barrier Rockstar uses to execute its own cheats, guaranteed not to
//!   race with Law/Dispatch (`0x142e04310`) or AI worker jobs.
//! - Our callback never invokes `MarkCheatUsed` (`0x30119a0`) and never sets
//!   any cheat bits, so saves and achievements remain 100% clean.
//!
//! Hotkeys (active only when the game window has focus):
//! - `F5`: Instant full heal (`HealPedVitals` + `RestorePedSecondary`)
//! - `F6`: Toggle auto-heal / god-mode (refills whenever health drops below max)
//! - `F7`: Add configurable cash (`VICTORY_TRAINER_CASH`, default `$250,000`;
//!         targets Shared Checking first if unlocked, otherwise Pocket Cash <= `$19,500`)
//! - `F8`: Log current player HP, Wanted level, and Pocket / Checking / Stash cash
//! - `F9`: Clear Wanted level & witnesses (`ClearPlayerWantedLevel` + `ClearWantedWitnesses`)

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualProtect,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId};

// Verified RVAs for GTA VI build 1.0.2.1 (`b99f876b74d4a77f`, ImageBase 0x140000000).
const RVA_LOCAL_PLAYER_PED: usize = 0x0ab5_6e38;
const PED_ENTITY_ID_OFF: usize = 0x9c;

// Per-frame `CheatManager::Update` task node (`0x141bae8a0`, 16 bytes):
//   48 83 EC 28        sub rsp, 28h
//   E8 07 00 00 00     call 0x141bae8b0
//   B0 01              mov al, 1
//   48 83 C4 28        add rsp, 28h
//   C3                 ret
const RVA_CHEAT_UPDATE_WRAPPER: usize = 0x01ba_e8a0;
const CHEAT_UPDATE_CALL_OFF: usize = 4;
const CHEAT_UPDATE_ORIG_BYTES: [u8; 16] = [
    0x48, 0x83, 0xec, 0x28, 0xe8, 0x07, 0x00, 0x00, 0x00, 0xb0, 0x01, 0x48, 0x83, 0xc4, 0x28, 0xc3,
];
const RVA_CHEAT_UPDATE_BODY: usize = 0x01ba_e8b0;

// RAGE deferred serial-execution queue (`0x1402e5b80`, queue_id = 4 for cheats):
// copies a `u32` payload via `0x1413b41f0`, runs `invoke(*const u32)` at the
// serial barrier on the main simulation thread, and runs `destroy` (`0x140004380`, `ret`).
const RVA_ENQUEUE_SERIAL_CB: usize = 0x002e_5b80;
const RVA_SERIAL_COPY_U32: usize = 0x013b_41f0;
const RVA_SERIAL_DESTROY_NOOP: usize = 0x0000_4380;
const SERIAL_QUEUE_CHEATS: u32 = 4;

const RVA_GET_PED_VITALS: usize = 0x01a5_96c0;
const VITALS_MAX_HP_OFF: usize = 0x38;
const VITALS_CUR_HP_OFF: usize = 0x40;
const RVA_HEAL_PED_VITALS: usize = 0x02b8_3c90;
const RVA_RESTORE_PED_SECONDARY: usize = 0x00c6_5570;

const RVA_GET_PED_INVENTORY: usize = 0x050a_b0d0;
const RVA_GET_ITEM_QTY64: usize = 0x00b1_ef00;
const RVA_GET_SLOT_GROUP_DESC: usize = 0x0333_8d40;
const RVA_FOR_EACH_SLOT: usize = 0x02eb_7360;
const RVA_FIND_ITEM_IN_SLOT: usize = 0x02eb_6ca0;
const RVA_CLOSURE_COPY_STUB: usize = 0x008d_04c0;
const RVA_REFRESH_CASH_UI: usize = 0x05b7_6b10;

const RVA_GET_PLAYER_WANTED: usize = 0x04f6_8b80;
const WANTED_LEVEL_OFF: usize = 0x5f2c;
const RVA_CLEAR_WANTED_WITNESSES: usize = 0x02af_50a0;
const RVA_CLEAR_PLAYER_WANTED: usize = 0x0236_7780;

const ITEM_QTY_OFF: usize = 0x18;
const ITEM_SLOT_HASH_OFF: usize = 0x40;

const HASH_CASH_ITEM: u32 = 0x7c40_7083;
const GROUP_CHECKING: u32 = 0x545a_a73a;
const GROUP_POCKET: u32 = 0x96f2_de61;
const GROUP_STASH: u32 = 0xa176_8710;

// Pocket cash (`0xf8248dc6`) has a $20,000 stack validator (`0x149e500`) that
// rejects store transactions if exceeded; Checking (`0x545aa73a`) allows up to $2M.
const POCKET_SAFE_CAP: i64 = 19_500;
const CHECKING_SAFE_CAP: i64 = 2_000_000;

// Virtual key codes for trainer / HUD hotkeys (`F1`, `F5`..`F9`).
pub(crate) const VK_F1: u8 = 0x70;
pub(crate) const VK_F5: u8 = 0x74;
pub(crate) const VK_F6: u8 = 0x75;
pub(crate) const VK_F7: u8 = 0x76;
pub(crate) const VK_F8: u8 = 0x77;
pub(crate) const VK_F9: u8 = 0x78;

const DEFAULT_CASH_DELTA: i64 = 250_000;
const MAX_CASH_DELTA: i64 = 10_000_000;
const AUTO_HEAL_INTERVAL_MS: u64 = 100;

type EnqueueSerialCbFn = unsafe extern "C" fn(queue_id: u32, closure: *const SerialClosure);
type SerialInvokeFn = unsafe extern "C" fn(payload: *const u32);
type GetPedVitalsFn = unsafe extern "C" fn(ped: *mut c_void, create_if_missing: u8) -> *mut c_void;
type HealPedVitalsFn = unsafe extern "C" fn(ped: *mut c_void);
type RestorePedSecondaryFn = unsafe extern "C" fn(ped: *mut c_void);
type GetPedInventoryFn = unsafe extern "C" fn(entity_id: u32) -> *mut c_void;
type GetItemQuantity64Fn = unsafe extern "C" fn(inv: *mut c_void, item_hash: u32, group_hash: u32) -> i64;
type GetSlotGroupDescFn = unsafe extern "C" fn(group_hash: u32) -> *const c_void;
type ForEachSlotInGroupFn = unsafe extern "C" fn(inv: *mut c_void, desc: *const c_void, closure: *mut InvClosure);
type FindItemInSlotFn = unsafe extern "C" fn(
    items: *const *mut c_void,
    count: u16,
    item_hash: u32,
    slot_hash: u32,
) -> *mut c_void;
type RefreshCashUiFn = unsafe extern "C" fn();
type GetPlayerWantedFn = unsafe extern "C" fn(entity_id: u32) -> *mut c_void;
type ClearWantedWitnessesFn = unsafe extern "C" fn(ped: *mut c_void, flag: u8);
type ClearPlayerWantedFn = unsafe extern "C" fn(ped: *mut c_void);

type ClosureInvokeFn = unsafe extern "C" fn(capture: *mut c_void, slot_items: *const c_void, slot_hash: u32) -> u8;

/// Exact 32-byte closure accepted by RAGE `EnqueueSerialCallback` (`0x1402e5b80`).
#[repr(C)]
struct SerialClosure {
    data: *const u32,
    invoke: SerialInvokeFn,
    copy: usize,
    destroy: usize,
}

const _: () = assert!(std::mem::size_of::<SerialClosure>() == 32);

/// Exact RAGE `ForEachSlotInGroup` (`0x2eb7360`) inline closure layout.
/// `0x2eb766b` aligns the closure base up to 16 bytes for the capture pointer,
/// invokes `+0x50`, and skips destruction when `+0x60 == 0`.
#[repr(C, align(16))]
struct InvClosure {
    capture: [u64; 10],
    invoke: ClosureInvokeFn,
    copy: usize,
    destroy: usize,
    _pad: u64,
}

#[repr(C)]
struct AddCashCapture {
    find_item: FindItemInSlotFn,
    delta: i64,
    max_cap: i64,
    found: u8,
    _pad0: [u8; 3],
    slot_hash: u32,
    before: i64,
    after: i64,
}

const _: () = assert!(std::mem::size_of::<AddCashCapture>() <= std::mem::size_of::<[u64; 10]>());

static AUTO_HEAL: AtomicBool = AtomicBool::new(false);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static PREV_KEYS: AtomicU8 = AtomicU8::new(0);
static PENDING_KEYS: AtomicU8 = AtomicU8::new(0);
static LAST_AUTO_HEAL_MS: AtomicU64 = AtomicU64::new(0);
static POLL_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static TICK_LOCK: Mutex<()> = Mutex::new(());
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Whether `VICTORY_TRAINER=1` was requested.
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var("VICTORY_TRAINER").is_ok_and(|v| v.trim() == "1"))
}

/// Whether the trainer is active for this image (`VICTORY_TRAINER=1` + verified build 1.0.2.1).
pub fn enabled() -> bool {
    asked() && crate::runtime::is_build_1_0_2_1()
}

/// Cash amount added per `F7` press (`VICTORY_TRAINER_CASH`, default `250000`).
pub fn cash_delta() -> i64 {
    static DELTA: OnceLock<i64> = OnceLock::new();
    *DELTA.get_or_init(|| {
        std::env::var("VICTORY_TRAINER_CASH")
            .ok()
            .and_then(|v| v.trim().replace(['_', ',', '$'], "").parse::<i64>().ok())
            .filter(|&v| v > 0)
            .map_or(DEFAULT_CASH_DELTA, |v| v.clamp(1, MAX_CASH_DELTA))
    })
}

/// Returns `true` if `vk` is a trainer/HUD hotkey that should be suppressed from the game.
pub(crate) fn consumes_key(vk: u8) -> bool {
    if vk == VK_F1 {
        return true;
    }
    enabled() && matches!(vk, VK_F5 | VK_F6 | VK_F7 | VK_F8 | VK_F9)
}

/// Records our `gameinput` background poll thread ID so device-connect
/// callbacks running on that thread never trigger trainer game-thread calls.
pub(crate) fn note_poll_thread() {
    // SAFETY: plain Win32 query of current thread's OS ID.
    let tid = unsafe { GetCurrentThreadId() };
    POLL_THREAD_ID.store(tid, Ordering::Release);
}

/// Edge-detects `F5`..`F8` at 125 Hz on `gameinput`'s 8 ms host poll thread
/// and latches pending actions into `PENDING_KEYS` so quick taps are never
/// missed between frames.
pub(crate) fn poll_hotkeys_from_host(held_vks: &[u8], is_focused: bool) {
    if !enabled() {
        return;
    }
    if !is_focused {
        PREV_KEYS.store(0, Ordering::Relaxed);
        return;
    }
    let mut cur = 0u8;
    for (bit, vk) in [VK_F5, VK_F6, VK_F7, VK_F8, VK_F9].into_iter().enumerate() {
        if held_vks.contains(&vk) {
            cur |= 1u8 << bit;
        }
    }
    let prev = PREV_KEYS.swap(cur, Ordering::Relaxed);
    let edges = cur & !prev;
    if edges != 0 {
        PENDING_KEYS.fetch_or(edges, Ordering::AcqRel);
        tracing::info!(edges = format_args!("{edges:#06b}"), "trainer: hotkey queued");
    }
}

/// Allocates one 4 KiB `RWX` page within ±2 GiB of `near` for a `call/jmp rel32` trampoline.
fn alloc_near(near: usize) -> Option<usize> {
    let base = near & !0xffff;
    (0x10_0000usize..0x7000_0000)
        .step_by(0x10_0000)
        .flat_map(|d| [base.checked_sub(d), base.checked_add(d)])
        .flatten()
        .find_map(|addr| {
            // SAFETY: probes free virtual address space at `addr`; fails cleanly if occupied.
            let got = unsafe {
                VirtualAlloc(
                    addr as *const _,
                    4096,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                )
            } as usize;
            (got != 0).then_some(got)
        })
}

/// Patches a 5-byte `call rel32` (`E8 ...`) at `call_site` (whose original target is
/// `orig_callee`) to route through a 25-byte trampoline that invokes `callback` and
/// then tail-jumps to `orig_callee`.
///
/// # Safety
/// `call_site` must point to a mapped 5-byte `E8 rel32` instruction that is not yet
/// executing concurrently, and `orig_callee` must remain mapped for the image's lifetime.
unsafe fn patch_call_site(
    call_site: usize,
    orig_callee: usize,
    callback: unsafe extern "C" fn(),
) -> Result<usize, &'static str> {
    let tramp = alloc_near(call_site).ok_or("no free virtual memory within +/-2 GiB for trampoline")?;

    let rel_to_tramp = i32::try_from(tramp as i64 - (call_site as i64 + 5))
        .map_err(|_| "trampoline out of rel32 range from call site")?;
    let rel_to_orig = i32::try_from(orig_callee as i64 - (tramp as i64 + 25))
        .map_err(|_| "original callee out of rel32 range from trampoline")?;

    let mut stub = [0u8; 25];
    stub[0..4].copy_from_slice(&[0x48, 0x83, 0xec, 0x28]); // sub rsp, 28h
    stub[4..6].copy_from_slice(&[0x48, 0xb8]); // mov rax, imm64
    stub[6..14].copy_from_slice(&(callback as usize as u64).to_le_bytes());
    stub[14..16].copy_from_slice(&[0xff, 0xd0]); // call rax
    stub[16..20].copy_from_slice(&[0x48, 0x83, 0xc4, 0x28]); // add rsp, 28h
    stub[20] = 0xe9; // jmp rel32
    stub[21..25].copy_from_slice(&rel_to_orig.to_le_bytes());

    let mut call_bytes = [0u8; 5];
    call_bytes[0] = 0xe8; // call rel32
    call_bytes[1..5].copy_from_slice(&rel_to_tramp.to_le_bytes());

    // SAFETY: `tramp` is fresh RWX memory; `call_site` is made writable briefly before
    // any title thread executes it, then restored and flushed from the instruction cache.
    unsafe {
        std::ptr::copy_nonoverlapping(stub.as_ptr(), tramp as *mut u8, stub.len());
        let proc = GetCurrentProcess();
        FlushInstructionCache(proc, tramp as *const _, stub.len());

        let mut old = 0u32;
        if VirtualProtect(call_site as *const _, 5, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return Err("VirtualProtect failed on call site");
        }
        std::ptr::copy_nonoverlapping(call_bytes.as_ptr(), call_site as *mut u8, 5);
        VirtualProtect(call_site as *const _, 5, old, &mut old);
        FlushInstructionCache(proc, call_site as *const _, 5);
    }

    Ok(tramp)
}

/// Installs the load-time `CheatManager::Update` (`0x141bae8a4`) hook for build `1.0.2.1`.
///
/// Must be called after `set_main_image_hash` and before any title thread begins running.
/// Returns `true` when the hook is active.
///
/// # Safety
/// `base..base + size` must be the mapped title image, with no title thread running yet.
pub unsafe fn install_hook(base: usize, size: usize) -> bool {
    if !asked() {
        return false;
    }
    if !crate::runtime::is_build_1_0_2_1() {
        tracing::warn!(
            "trainer: VICTORY_TRAINER=1 set, but loaded image does not match verified build 1.0.2.1; hook not installed"
        );
        return false;
    }
    let Some(end) = RVA_CHEAT_UPDATE_WRAPPER.checked_add(CHEAT_UPDATE_ORIG_BYTES.len()) else {
        return false;
    };
    if end > size || RVA_CHEAT_UPDATE_BODY >= size {
        tracing::warn!("trainer: CheatManager::Update RVA outside mapped image; hook not installed");
        return false;
    }
    let wrapper = base + RVA_CHEAT_UPDATE_WRAPPER;
    // SAFETY: `wrapper..wrapper + 16` is inside the mapped title image.
    let actual = unsafe { std::slice::from_raw_parts(wrapper as *const u8, CHEAT_UPDATE_ORIG_BYTES.len()) };
    if actual != CHEAT_UPDATE_ORIG_BYTES {
        tracing::warn!(
            rva = format_args!("{RVA_CHEAT_UPDATE_WRAPPER:#x}"),
            "trainer: CheatManager::Update bytes differ from expected build 1.0.2.1 signature; hook not installed"
        );
        return false;
    }
    let call_site = wrapper + CHEAT_UPDATE_CALL_OFF;
    let orig_callee = base + RVA_CHEAT_UPDATE_BODY;
    // SAFETY: verified exact 16-byte wrapper signature, no title threads started yet.
    match unsafe { patch_call_site(call_site, orig_callee, on_cheat_manager_tick) } {
        Ok(tramp) => {
            HOOK_INSTALLED.store(true, Ordering::Release);
            let cash = cash_delta();
            victory_gpu::hud::set_trainer(true, AUTO_HEAL.load(Ordering::Relaxed));
            tracing::info!(
                call_site = format_args!("{call_site:#x}"),
                trampoline = format_args!("{tramp:#x}"),
                cash_delta = cash,
                pocket_cap = POCKET_SAFE_CAP,
                checking_cap = CHECKING_SAFE_CAP,
                "trainer: hooked CheatManager::Update (serial queue #4, save-safe; F1=HUD, F5=Full Heal, F6=God-Mode, F7=+Cash [Pocket <=${POCKET_SAFE_CAP} / Checking +${cash}], F8=Status, F9=Clear Wanted)"
            );
            true
        }
        Err(why) => {
            tracing::warn!(why, "trainer: failed to install CheatManager::Update hook");
            false
        }
    }
}

/// Runs once per frame from the patched `call` inside `CheatManager::Update` (`0x141bae8a4`).
/// Fast-paths immediately when idle; otherwise enqueues [`execute_trainer_serial`] onto
/// RAGE's serial queue #4 (`0x1402e5b80`) so all game-state mutations run at Rockstar's
/// exact serial barrier (never concurrently with Law/Dispatch or AI worker jobs).
unsafe extern "C" fn on_cheat_manager_tick() {
    if !HOOK_INSTALLED.load(Ordering::Acquire) {
        return;
    }
    let Some(base) = crate::runtime::main_image() else {
        return;
    };

    static TICK_ANNOUNCED: std::sync::Once = std::sync::Once::new();
    TICK_ANNOUNCED.call_once(|| {
        // SAFETY: plain Win32 query of current thread's OS ID.
        let tid = unsafe { GetCurrentThreadId() };
        tracing::info!(
            hook_tid = tid,
            title_main_tid = victory_loader::main_thread_id(),
            poll_tid = POLL_THREAD_ID.load(Ordering::Acquire),
            "trainer: CheatManager::Update tick active (dispatching via RAGE serial queue #4)"
        );
    });

    let pending = PENDING_KEYS.load(Ordering::Acquire);
    let auto_heal = AUTO_HEAL.load(Ordering::Relaxed);
    if pending == 0 && !auto_heal {
        return;
    }

    let now_ms = EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64;
    if pending == 0 && now_ms.saturating_sub(LAST_AUTO_HEAL_MS.load(Ordering::Relaxed)) < AUTO_HEAL_INTERVAL_MS {
        return;
    }

    let pressed = PENDING_KEYS.swap(0, Ordering::AcqRel);
    let auto_heal = AUTO_HEAL.load(Ordering::Relaxed);
    if pressed == 0 && !auto_heal {
        return;
    }
    LAST_AUTO_HEAL_MS.store(now_ms, Ordering::Relaxed);

    let payload: u32 = u32::from(pressed) | (u32::from(auto_heal) << 8);
    let closure = SerialClosure {
        data: &raw const payload,
        invoke: execute_trainer_serial,
        copy: base + RVA_SERIAL_COPY_U32,
        destroy: base + RVA_SERIAL_DESTROY_NOOP,
    };
    // SAFETY: `EnqueueSerialCallback(4, &closure)` (`0x1402e5b80`) copies `payload`
    // immediately via `0x1413b41f0` into queue #4's ring buffer before returning.
    unsafe {
        let enqueue: EnqueueSerialCbFn = std::mem::transmute(base + RVA_ENQUEUE_SERIAL_CB);
        enqueue(SERIAL_QUEUE_CHEATS, &raw const closure);
    }
}

/// Invoked by RAGE's serial queue #4 drainer (exact same serial barrier as Rockstar's
/// built-in cheats, with Law/Dispatch `0x142e04310` and parallel jobs quiescent).
unsafe extern "C" fn execute_trainer_serial(payload_ptr: *const u32) {
    if payload_ptr.is_null() {
        return;
    }
    let Some(base) = crate::runtime::main_image() else {
        return;
    };
    let Ok(_guard) = TICK_LOCK.try_lock() else {
        return;
    };

    static SERIAL_ANNOUNCED: std::sync::Once = std::sync::Once::new();
    SERIAL_ANNOUNCED.call_once(|| {
        // SAFETY: plain Win32 query of current thread's OS ID.
        let tid = unsafe { GetCurrentThreadId() };
        tracing::info!(
            serial_tid = tid,
            title_main_tid = victory_loader::main_thread_id(),
            "trainer: executing inside RAGE serial queue #4 barrier"
        );
    });

    // SAFETY: queue #4 passes a pointer to the copied 4-byte `payload`.
    let payload = unsafe { *payload_ptr };
    let pressed = (payload & 0xff) as u8;
    let auto_heal_requested = (payload & 0x100) != 0;

    // SAFETY: `base` is verified build 1.0.2.1, running at serial queue #4 barrier.
    let ped = unsafe { read_local_ped(base) };
    if ped.is_null() {
        if pressed != 0 {
            tracing::info!("trainer: local player ped is not spawned yet (menu/loading)");
        }
        return;
    }

    if pressed & 0b0001 != 0 {
        // F5: Instant Full Heal
        // SAFETY: verified serial-barrier call on non-null local player ped.
        unsafe { heal_ped(base, ped, true) };
    }

    if pressed & 0b0010 != 0 {
        // F6: Toggle Auto-Heal / God-Mode
        let next = !AUTO_HEAL.load(Ordering::Relaxed);
        AUTO_HEAL.store(next, Ordering::Relaxed);
        victory_gpu::hud::set_trainer(true, next);
        victory_gpu::hud::toast(if next { "GOD MODE: ON" } else { "GOD MODE: OFF" });
        tracing::info!(
            auto_heal = next,
            "trainer: Auto-Heal / God-Mode {}",
            if next { "ON" } else { "OFF" }
        );
        if next {
            // SAFETY: verified serial-barrier call on non-null local player ped.
            unsafe { heal_ped(base, ped, false) };
        }
    } else if auto_heal_requested && AUTO_HEAL.load(Ordering::Relaxed) {
        // Auto-heal only when health drops below max (avoids redundant HUD notifications).
        // SAFETY: verified serial-barrier read/call on non-null local player ped.
        unsafe {
            if let Some((cur, max)) = read_ped_hp(base, ped)
                && max > 0.0
                && cur < max - 0.5
            {
                heal_ped(base, ped, false);
            }
        }
    }

    if pressed & 0b0100 != 0 {
        // F7: Add Cash (+VICTORY_TRAINER_CASH, default $250,000)
        // SAFETY: verified serial-barrier call on non-null local player ped.
        unsafe { add_cash(base, ped, cash_delta()) };
    }

    if pressed & 0b0_1000 != 0 {
        // F8: Read-only Status Dump
        // SAFETY: verified serial-barrier read on non-null local player ped.
        unsafe { log_status(base, ped) };
    }

    if pressed & 0b1_0000 != 0 {
        // F9: Clear Wanted Level & Witnesses
        // SAFETY: verified serial-barrier call on non-null local player ped.
        unsafe { clear_wanted(base, ped) };
    }
}

unsafe fn read_local_ped(base: usize) -> *mut c_void {
    // SAFETY: `RVA_LOCAL_PLAYER_PED` holds `CPed*` in `.data` of build 1.0.2.1.
    unsafe { *((base + RVA_LOCAL_PLAYER_PED) as *const *mut c_void) }
}

unsafe fn read_ped_entity_id(ped: *mut c_void) -> u32 {
    // SAFETY: caller guarantees `ped` is a live `CPed*`.
    unsafe { *(ped.cast::<u8>().add(PED_ENTITY_ID_OFF).cast::<u32>()) }
}

unsafe fn read_ped_hp(base: usize, ped: *mut c_void) -> Option<(f32, f32)> {
    // SAFETY: verified `GetPedVitals(ped, 0)` ABI on build 1.0.2.1.
    unsafe {
        let get_vitals: GetPedVitalsFn = std::mem::transmute(base + RVA_GET_PED_VITALS);
        let vitals = get_vitals(ped, 0);
        if vitals.is_null() {
            return None;
        }
        let max_hp = *(vitals.cast::<u8>().add(VITALS_MAX_HP_OFF).cast::<f32>());
        let cur_hp = *(vitals.cast::<u8>().add(VITALS_CUR_HP_OFF).cast::<f32>());
        Some((cur_hp, max_hp))
    }
}

unsafe fn heal_ped(base: usize, ped: *mut c_void, verbose: bool) {
    // SAFETY: verified `HealPedVitals` (`0x2b83c90`) + `RestorePedSecondary` (`0x0c65570`)
    // ABIs on build 1.0.2.1; skips `MarkCheatUsed` (`0x30119a0`).
    unsafe {
        let before = read_ped_hp(base, ped);
        let heal: HealPedVitalsFn = std::mem::transmute(base + RVA_HEAL_PED_VITALS);
        let restore_secondary: RestorePedSecondaryFn = std::mem::transmute(base + RVA_RESTORE_PED_SECONDARY);
        heal(ped);
        restore_secondary(ped);
        if verbose {
            let after = read_ped_hp(base, ped);
            if let Some((cur, max)) = after {
                victory_gpu::hud::toast(format!("HEALED {cur:.0}/{max:.0}"));
            } else {
                victory_gpu::hud::toast("HEALED");
            }
            tracing::info!(?before, ?after, "trainer: Full Heal applied (save-safe, no cheat flag)");
        }
    }
}

unsafe extern "C" fn add_cash_cb(
    capture: *mut c_void,
    slot_items: *const c_void,
    slot_hash: u32,
) -> u8 {
    if capture.is_null() || slot_items.is_null() {
        return 1;
    }
    // SAFETY: `capture` points to `AddCashCapture` inside our 16-byte-aligned `InvClosure`;
    // `slot_items` is the slot array header (`+0x08` = `items`, `+0x10` = `u16 count`).
    unsafe {
        let cap = &mut *(capture as *mut AddCashCapture);
        let items = *(slot_items.cast::<u8>().add(0x08).cast::<*const *mut c_void>());
        let count = *(slot_items.cast::<u8>().add(0x10).cast::<u16>());
        if items.is_null() || count == 0 {
            return 1;
        }
        let item = (cap.find_item)(items, count, HASH_CASH_ITEM, slot_hash);
        if item.is_null() {
            return 1;
        }
        let qty_ptr = item.cast::<u8>().add(ITEM_QTY_OFF).cast::<i64>();
        let before = *qty_ptr;
        // If a slot was previously pushed above its safe stack cap (e.g. >$20k
        // pocket cash), clamp cleanly down to `max_cap` so store transactions work.
        let after = if before > cap.max_cap {
            cap.max_cap
        } else {
            before.saturating_add(cap.delta).min(cap.max_cap)
        };
        *qty_ptr = after;
        cap.found = 1;
        cap.slot_hash = *(item.cast::<u8>().add(ITEM_SLOT_HASH_OFF).cast::<u32>());
        cap.before = before;
        cap.after = after;
        0
    }
}

unsafe fn add_cash_in_group(
    base: usize,
    inv: *mut c_void,
    group_hash: u32,
    delta: i64,
    max_cap: i64,
) -> Option<(u32, i64, i64, i64)> {
    // SAFETY: verified inventory slot-group descriptor, iterator, and item lookup ABIs.
    unsafe {
        let get_qty: GetItemQuantity64Fn = std::mem::transmute(base + RVA_GET_ITEM_QTY64);
        let get_desc: GetSlotGroupDescFn = std::mem::transmute(base + RVA_GET_SLOT_GROUP_DESC);
        let for_each: ForEachSlotInGroupFn = std::mem::transmute(base + RVA_FOR_EACH_SLOT);
        let find_item: FindItemInSlotFn = std::mem::transmute(base + RVA_FIND_ITEM_IN_SLOT);

        let desc = get_desc(group_hash);
        if desc.is_null() {
            return None;
        }
        // Pre-query runs the game's own `inv` validity guard before iterating.
        let _ = get_qty(inv, HASH_CASH_ITEM, group_hash);

        let mut closure = InvClosure {
            capture: [0u64; 10],
            invoke: add_cash_cb,
            copy: base + RVA_CLOSURE_COPY_STUB,
            destroy: 0,
            _pad: 0,
        };
        let cap_ptr = closure.capture.as_mut_ptr().cast::<AddCashCapture>();
        cap_ptr.write(AddCashCapture {
            find_item,
            delta,
            max_cap,
            found: 0,
            _pad0: [0; 3],
            slot_hash: 0,
            before: 0,
            after: 0,
        });

        for_each(inv, desc, &mut closure);

        let cap = cap_ptr.read();
        if cap.found == 0 {
            return None;
        }
        let verified_total = get_qty(inv, HASH_CASH_ITEM, group_hash);
        Some((cap.slot_hash, cap.before, cap.after, verified_total))
    }
}

unsafe fn refresh_cash_ui(base: usize) {
    // SAFETY: verified zero-arg `RefreshCashUI()` (`0x5b76b10`) on build 1.0.2.1;
    // reads Checking/Stash/Pocket/Total and dispatches `0x0b7cbb0` to UI/shop state.
    unsafe {
        let refresh: RefreshCashUiFn = std::mem::transmute(base + RVA_REFRESH_CASH_UI);
        refresh();
    }
}

unsafe fn add_cash(base: usize, ped: *mut c_void, delta: i64) {
    // SAFETY: verified `GetPedInventory` (`0x50ab0d0`) ABI on build 1.0.2.1.
    unsafe {
        let entity_id = read_ped_entity_id(ped);
        let get_inv: GetPedInventoryFn = std::mem::transmute(base + RVA_GET_PED_INVENTORY);
        let inv = get_inv(entity_id);
        if inv.is_null() {
            tracing::warn!(entity_id = format_args!("{entity_id:#x}"), "trainer: player has no inventory component yet");
            return;
        }

        // Prefer Shared Checking (supports up to $2,000,000 natively) when unlocked;
        // fall back to Pocket Cash capped safely at $19,500 (under the $20,000
        // stack limit that otherwise blocks store transactions).
        for (label, group_hash, cap) in [
            ("Checking", GROUP_CHECKING, CHECKING_SAFE_CAP),
            ("Pocket", GROUP_POCKET, POCKET_SAFE_CAP),
        ] {
            if let Some((slot_hash, before, after, verified_total)) =
                add_cash_in_group(base, inv, group_hash, delta, cap)
            {
                refresh_cash_ui(base);
                let upper = label.to_ascii_uppercase();
                victory_gpu::hud::toast(format!("{upper} ${before} -> ${after}"));
                tracing::info!(
                    account = label,
                    slot_hash = format_args!("{slot_hash:#x}"),
                    delta,
                    cap,
                    before,
                    after,
                    verified_total,
                    "trainer: {label} cash updated (${before} -> ${after}, cap=${cap}, total=${verified_total}, UI refreshed)"
                );
                return;
            }
        }
        victory_gpu::hud::toast("NO CASH SLOT FOUND");
        tracing::warn!("trainer: no cash item (0x7c407083) found in Checking or Pocket slot groups");
    }
}

unsafe fn read_wanted_level(base: usize, ped: *mut c_void) -> Option<i32> {
    // SAFETY: verified `GetPlayerWanted(entity_id)` (`0x4f68b80`) + `+0x5f2c` level offset on build 1.0.2.1.
    unsafe {
        let entity_id = read_ped_entity_id(ped);
        let get_wanted: GetPlayerWantedFn = std::mem::transmute(base + RVA_GET_PLAYER_WANTED);
        let wanted = get_wanted(entity_id);
        if wanted.is_null() {
            return None;
        }
        Some(*(wanted.cast::<u8>().add(WANTED_LEVEL_OFF).cast::<i32>()))
    }
}

unsafe fn clear_wanted(base: usize, ped: *mut c_void) {
    // SAFETY: runs inside RAGE serial queue #4 (same barrier as Cheat 4);
    // `ClearPlayerWantedLevel` (`0x2367780`) clears wanted + dispatch/LOS state and
    // already calls `ClearWantedWitnesses(ped, 1)` (`0x2af50a0`) when wanted <= 0.
    // When clearing from >0 stars, follow up with `ClearWantedWitnesses(ped, 1)` so
    // active witnesses mid-report are cleared too. Never calls `MarkCheatUsed`.
    unsafe {
        let before = read_wanted_level(base, ped);
        let clear_player_wanted: ClearPlayerWantedFn = std::mem::transmute(base + RVA_CLEAR_PLAYER_WANTED);
        clear_player_wanted(ped);
        if before.is_some_and(|w| w > 0) {
            let clear_witnesses: ClearWantedWitnessesFn = std::mem::transmute(base + RVA_CLEAR_WANTED_WITNESSES);
            clear_witnesses(ped, 1);
        }
        let after = read_wanted_level(base, ped);
        match (before, after) {
            (Some(b), Some(a)) if b > 0 => victory_gpu::hud::toast(format!("WANTED CLEARED ({b} -> {a})")),
            (Some(0), Some(0)) => victory_gpu::hud::toast("WANTED: 0 (CLEAR)"),
            _ => victory_gpu::hud::toast("WANTED CLEARED"),
        }
        tracing::info!(?before, ?after, "trainer: Clear Wanted applied (serial queue #4, save-safe)");
    }
}

unsafe fn log_status(base: usize, ped: *mut c_void) {
    // SAFETY: verified read-only vitals + `GetItemQuantity64` + `GetPlayerWanted` ABIs on build 1.0.2.1.
    unsafe {
        let entity_id = read_ped_entity_id(ped);
        let hp = read_ped_hp(base, ped);
        let wanted = read_wanted_level(base, ped);
        let get_inv: GetPedInventoryFn = std::mem::transmute(base + RVA_GET_PED_INVENTORY);
        let get_qty: GetItemQuantity64Fn = std::mem::transmute(base + RVA_GET_ITEM_QTY64);
        let inv = get_inv(entity_id);
        let (pocket, checking, stash) = if inv.is_null() {
            (0, 0, 0)
        } else {
            (
                get_qty(inv, HASH_CASH_ITEM, GROUP_POCKET),
                get_qty(inv, HASH_CASH_ITEM, GROUP_CHECKING),
                get_qty(inv, HASH_CASH_ITEM, GROUP_STASH),
            )
        };
        let hp_str = match hp {
            Some((c, m)) => format!("{c:.0}/{m:.0}"),
            None => "--".to_owned(),
        };
        let w_str = wanted.map_or_else(|| "-".to_owned(), |w| w.to_string());
        victory_gpu::hud::toast(format!("HP {hp_str} | W:{w_str} | PKT ${pocket} | CHK ${checking}"));
        tracing::info!(
            entity_id = format_args!("{entity_id:#x}"),
            ?hp,
            ?wanted,
            pocket,
            checking,
            stash,
            auto_heal = AUTO_HEAL.load(Ordering::Relaxed),
            cash_delta = cash_delta(),
            "trainer: status"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inv_closure_layout_matches_game_abi() {
        assert_eq!(std::mem::align_of::<InvClosure>(), 16);
        assert_eq!(std::mem::offset_of!(InvClosure, capture), 0x00);
        assert_eq!(std::mem::offset_of!(InvClosure, invoke), 0x50);
        assert_eq!(std::mem::offset_of!(InvClosure, copy), 0x58);
        assert_eq!(std::mem::offset_of!(InvClosure, destroy), 0x60);
        assert_eq!(std::mem::size_of::<InvClosure>(), 0x70);
        assert!(std::mem::size_of::<AddCashCapture>() <= 80);
    }

    #[test]
    fn default_cash_delta_is_250k() {
        assert_eq!(DEFAULT_CASH_DELTA, 250_000);
        assert!(MAX_CASH_DELTA >= DEFAULT_CASH_DELTA);
    }

    #[test]
    fn serial_closure_layout_matches_rage_abi() {
        assert_eq!(std::mem::size_of::<SerialClosure>(), 32);
        assert_eq!(std::mem::offset_of!(SerialClosure, data), 0x00);
        assert_eq!(std::mem::offset_of!(SerialClosure, invoke), 0x08);
        assert_eq!(std::mem::offset_of!(SerialClosure, copy), 0x10);
        assert_eq!(std::mem::offset_of!(SerialClosure, destroy), 0x18);
    }

    #[test]
    fn call_site_trampoline_runs_hook_then_original_callee() {
        static HOOK_HITS: AtomicU32 = AtomicU32::new(0);
        static ORIG_HITS: AtomicU32 = AtomicU32::new(0);

        unsafe extern "C" fn mock_hook() {
            HOOK_HITS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe extern "C" fn mock_orig_callee() {
            ORIG_HITS.fetch_add(1, Ordering::SeqCst);
        }

        // Allocate an RWX page holding the exact 16-byte `CheatManager::Update`
        // wrapper at +0x00, followed by a 12-byte body at +0x10 that calls `mock_orig_callee`.
        let page = unsafe { VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(page, 0);

        let mut body = [0u8; 20];
        body[0..4].copy_from_slice(&[0x48, 0x83, 0xec, 0x28]); // sub rsp, 28h
        body[4..6].copy_from_slice(&[0x48, 0xb8]); // mov rax, mock_orig_callee
        body[6..14].copy_from_slice(&(mock_orig_callee as usize as u64).to_le_bytes());
        body[14..16].copy_from_slice(&[0xff, 0xd0]); // call rax
        body[16..20].copy_from_slice(&[0x48, 0x83, 0xc4, 0x28]); // add rsp, 28h
        unsafe {
            std::ptr::copy_nonoverlapping(CHEAT_UPDATE_ORIG_BYTES.as_ptr(), page as *mut u8, 16);
            std::ptr::copy_nonoverlapping(body.as_ptr(), (page + 16) as *mut u8, body.len());
            *((page + 16 + body.len()) as *mut u8) = 0xc3; // ret
            FlushInstructionCache(GetCurrentProcess(), page as *const _, 64);

            let tramp = patch_call_site(page + CHEAT_UPDATE_CALL_OFF, page + 16, mock_hook)
                .expect("trampoline install should succeed");
            assert_ne!(tramp, 0);

            let wrapper: unsafe extern "C" fn() -> u8 = std::mem::transmute(page);
            let ret = wrapper();
            assert_eq!(ret, 1);
            assert_eq!(HOOK_HITS.load(Ordering::SeqCst), 1);
            assert_eq!(ORIG_HITS.load(Ordering::SeqCst), 1);
        }
    }
}
