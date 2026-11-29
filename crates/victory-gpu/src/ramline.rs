//! Once-a-minute memory telemetry (`memory minute` log line + `<cache>\memory.csv`),
//! ported from `skornuta/victory-memory-stack` (`0004` + `0005` + `0017`).
//!
//! Runs on a dedicated low-priority background thread once started via [`start`].
//! `VICTORY_MEMORY_CSV=<path>` overrides the CSV path; `VICTORY_MEMORY_CSV=0`
//! disables CSV output while keeping the per-minute log line.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, Once, OnceLock};
use std::time::Duration;

static MEMORY_PATH: OnceLock<std::path::PathBuf> = OnceLock::new();

/// Points the memory minute's CSV rows at `path`. Call before the title starts.
pub fn use_memory_path(path: std::path::PathBuf) {
    let _ = MEMORY_PATH.set(path);
}

/// Starts the background 60-second memory-minute sampler once (opt-in via
/// `VICTORY_MEM_TELEMETRY=1`; off by default so normal runs spawn no extra thread).
pub(crate) fn start() {
    if !crate::memtel::on() {
        return;
    }
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("victory-mem-minute".into())
            .spawn(|| loop {
                std::thread::sleep(Duration::from_secs(60));
                minute();
            });
    });
}

/// CSV header columns (in megabytes unless count-named).
const COLUMNS: &str = "unix_s,frame,\
proc_private,proc_peak_private,proc_working_set,sys_avail_phys,sys_commit,sys_commit_limit,\
vram_budget,vram_used,sysmem_gpu_budget,sysmem_gpu_used,\
host_copies_mb,host_windows_mb,snapshot_pool_mb,pool_tex_mb,pool_stage_mb,\
rust_heap,d3d12_upload,d3d12_shared,d3d12_gpu_upload,sysmem_gpu_untracked,\
vram_commit_backing,residual_private,\
host_lists,preludes_made,idle_lists,list_scratch,\
tex_filled_mb,tex_swept_mb,alloc_renewed,prelude_alloc_renewed,idle_lists_trimmed,spare_trimmed_mb,\
slot_evicted,slot_evicted_mb,slot_slots_reset,slot_came_back,slot_came_back_2s,slot_evicting,slot_candidates,slot_kept_seen,slot_blocked,\
fb_copies,fb_parked,fb_unparked,fb_queue_parked,\
detile_raw_used,detile_card_used,detile_raw_size,detile_card_size,detile_to_cpu,detile_shrunk,detile_grown";

fn minute() {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
        PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mb = |v: u64| v >> 20;

    let mut c = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb) };

    let mut p = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    // SAFETY: sized structure.
    unsafe { K32GetPerformanceInfo(&mut p, p.cb) };
    let page = p.PageSize as u64;

    let card = crate::host::host().and_then(|h| h.video_memory()).unwrap_or_default();
    let heap = victory_core::heapcount::sample();
    let d3d = crate::memtel::alive();
    let copies = crate::shadow::memory();
    let pool_mb = crate::pool::memory();
    let alive: Vec<u64> = crate::host::ALIVE.iter().map(|a| a.load(Relaxed)).collect();
    let idle = crate::list::idle_pool();
    let tex_filled = crate::resource::KINDS[1].load(Relaxed);
    let tex_swept = crate::resource::KINDS[3].load(Relaxed);

    let proc_private = c.PrivateUsage as u64;
    let untracked_shared = card[3].saturating_sub(d3d[0] + d3d[1]);
    // System commit charged for VRAM backing (~1:1 on WDDM) plus Rust heap + our tracked CPU D3D12 buffers.
    let residual = proc_private.saturating_sub(card[1] + heap + d3d[0] + d3d[1]);

    // Tier 2 live slot-eviction and bindless-feedback metrics; Tier 3 detile hooked next.
    let sev = [
        crate::resource::SLOT_EVICT[0].load(Relaxed),
        mb(crate::resource::SLOT_EVICT[1].load(Relaxed)),
        crate::resource::SLOT_EVICT[2].load(Relaxed),
        crate::resource::SLOT_EVICT[3].load(Relaxed),
        crate::resource::SLOT_EVICT[4].load(Relaxed),
        crate::resource::SLOT_STATE[0].load(Relaxed),
        crate::resource::SLOT_STATE[3].load(Relaxed),
        crate::resource::SLOT_STATE[1].load(Relaxed),
        crate::resource::SLOT_STATE[2].load(Relaxed),
    ];
    let fb = [
        crate::feedback::STATS[0].load(Relaxed),
        crate::descriptor::parked(),
        crate::feedback::STATS[2].load(Relaxed),
        crate::feedback::STATS[3].load(Relaxed),
    ];
    let det_raw = crate::detile::memory();
    let det = [
        mb(det_raw[0]),
        mb(det_raw[1]),
        mb(det_raw[2]),
        mb(det_raw[3]),
        det_raw[4],
        crate::detile::RESIZES[0].load(Relaxed),
        crate::detile::RESIZES[1].load(Relaxed),
    ];

    let row: Vec<u64> = vec![
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        crate::frame::current(),
        mb(proc_private),
        mb(c.PeakPagefileUsage as u64),
        mb(c.WorkingSetSize as u64),
        mb(p.PhysicalAvailable as u64 * page),
        mb(p.CommitTotal as u64 * page),
        mb(p.CommitLimit as u64 * page),
        mb(card[0]),
        mb(card[1]),
        mb(card[2]),
        mb(card[3]),
        mb(copies[1]),
        mb(copies[3]),
        mb(copies[5]),
        pool_mb[0],
        pool_mb[1],
        mb(heap),
        mb(d3d[0]),
        mb(d3d[1]),
        mb(d3d[2]),
        mb(untracked_shared),
        mb(card[1]),
        mb(residual),
        alive[0],
        crate::host::LISTS[1].load(Relaxed),
        idle.0,
        mb(alive[2]),
        mb(tex_filled),
        mb(tex_swept),
        crate::host::ALLOCATOR_TRIMS[0].load(Relaxed),
        crate::host::ALLOCATOR_TRIMS[1].load(Relaxed),
        crate::list::TRIMMED_LISTS.load(Relaxed),
        mb(crate::host::SPARE_TRIMMED.load(Relaxed)),
        sev[0],
        sev[1],
        sev[2],
        sev[3],
        sev[4],
        sev[5],
        sev[6],
        sev[7],
        sev[8],
        fb[0],
        fb[1],
        fb[2],
        fb[3],
        det[0],
        det[1],
        det[2],
        det[3],
        det[4],
        det[5],
        det[6],
    ];

    let sites: Vec<String> = crate::memtel::by_site()
        .iter()
        .take(12)
        .map(|(s, b, n)| format!("{s} {} MB/{n}", b >> 20))
        .collect();
    if !sites.is_empty() {
        tracing::info!("memory minute: our buffers by site: {}", sites.join(", "));
    }
    tracing::info!(
        "memory minute: private {} MB (peak {} MB), working set {} MB, PC free {} MB, system commit {} of {} MB; \
         card {} of {} MB, shared {} MB; host copies {} MB (windows {} MB, snap {} MB), pool tex {} / stage {} MB, \
         rust heap {} MB, our D3D12 {} MB upload + {} MB shared + {} MB GPU upload (untracked shared {} MB); \
         residual private (excl VRAM/heap/D3D12) {} MB; host lists {}, preludes {}, idle {}, \
         alloc trims {}/{}, idle trimmed {}, spare trimmed {} MB",
        row[2],
        row[3],
        row[4],
        row[5],
        row[6],
        row[7],
        row[9],
        row[8],
        row[11],
        row[12],
        row[13],
        row[14],
        row[15],
        row[16],
        row[17],
        row[18],
        row[19],
        row[20],
        row[21],
        row[23],
        row[24],
        row[25],
        row[26],
        row[30],
        row[31],
        row[32],
        row[33],
    );
    if sev[0] > 0 || sev[5] > 0 || fb[0] > 0 || fb[1] > 0 {
        tracing::info!(
            "memory minute: slot eviction: evicted {} ({} MB, {} slots reset), came back {} ({} <2s), \
             state evicting={} cand={} seen={} blocked={}; feedback: copies {}, parked {}, unparked {}, queue_parked {}",
            sev[0],
            sev[1],
            sev[2],
            sev[3],
            sev[4],
            sev[5],
            sev[6],
            sev[7],
            sev[8],
            fb[0],
            fb[1],
            fb[2],
            fb[3],
        );
    }
    if det[2] > 0 || det[3] > 0 {
        tracing::info!(
            "memory minute: gpu detile: raw {}/{} MB, card {}/{} MB, cpu fallbacks {}, shrunk {}, grown {}",
            det[0],
            det[2],
            det[1],
            det[3],
            det[4],
            det[5],
            det[6],
        );
    }
    for (i, path) in crate::resource::remakes(8).iter().enumerate() {
        tracing::info!("memory minute: evicted copies made again, path {i}: {path}");
    }
    write_row(&row);
}

fn write_row(row: &[u64]) {
    use std::io::Write;
    static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);
    static OFF: OnceLock<bool> = OnceLock::new();
    if *OFF.get_or_init(|| std::env::var_os("VICTORY_MEMORY_CSV").is_some_and(|v| v == "0")) {
        return;
    }
    let mut file = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if file.is_none() {
        let path = std::env::var_os("VICTORY_MEMORY_CSV")
            .map(std::path::PathBuf::from)
            .or_else(|| MEMORY_PATH.get().cloned())
            .unwrap_or_else(|| std::env::temp_dir().join("victory-memory.csv"));
        let Ok(mut made) = std::fs::File::create(&path) else {
            tracing::warn!(path = %path.display(), "memory minute: the CSV could not be made");
            let _ = OFF.set(true);
            return;
        };
        let mut switches: Vec<String> = std::env::vars()
            .filter(|(k, _)| k.starts_with("VICTORY_"))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        switches.sort();
        let _ = writeln!(made, "# switches: {}", switches.join(" "));
        let _ = writeln!(made, "{COLUMNS}");
        tracing::info!(path = %path.display(), "memory minute: a row a minute");
        *file = Some(made);
    }
    if let Some(f) = file.as_mut() {
        let text: Vec<String> = row.iter().map(u64::to_string).collect();
        let _ = writeln!(f, "{}", text.join(","));
        let _ = f.flush();
    }
}
