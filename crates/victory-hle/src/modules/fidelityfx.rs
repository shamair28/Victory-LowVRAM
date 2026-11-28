//! `amd_fidelityfx_loader_xbox.dll`: AMD FidelityFX's API, served by the
//! host's PC build of it on the host GPU when the user names a folder that
//! holds one (`VICTORY_FIDELITYFX_DIR`). Without it, or if it offers no
//! upscaler for the host GPU, this module stays out of the registry and the
//! title's own console DLLs run as before.
//!
//! Works seamlessly with both direct recording and `VICTORY_THIN=1` async
//! list translation (`victory_gpu::external::run_in_order`).
#![allow(non_snake_case)]
// Title code calls these through its import table.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::{CStr, c_char, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};

use victory_gpu::object::Object;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::core::Interface;

use crate::{HleModule, hle_export};

/// The PC build's upscaler, which has the five functions itself.
const DLL: &str = "amd_fidelityfx_upscaler_dx12.dll";

// Return codes.
const OK: u32 = 0;
const UNKNOWN_TYPE: u32 = 2;
const NO_PROVIDER: u32 = 4;
const PARAMETER: u32 = 6;

// Description types.
const CREATE_UPSCALE: u64 = 0x1_0000;
const DISPATCH_UPSCALE: u64 = 0x1_0001;
const CONSOLE_BACKEND: u64 = 0x100_0002;
const HOST_BACKEND: u64 = 2;
const GET_VERSIONS: u64 = 4;
const OVERRIDE_VERSION: u64 = 5;
const GET_PROVIDER_VERSION: u64 = 6;
const MEMORY_USAGE_WITH_DEVICE: u64 = 0x1_0009;

#[repr(C)]
#[derive(Clone, Copy)]
struct Header {
    kind: u64,
    next: *mut Header,
}

/// An upscaler context: flags, largest render and output sizes, a message
/// callback.
#[repr(C)]
#[derive(Clone, Copy)]
struct CreateUpscale {
    header: Header,
    flags: u32,
    max_render: [u32; 2],
    max_output: [u32; 2],
    message: usize,
}

/// The backend description: a device.
#[repr(C)]
struct Backend {
    header: Header,
    device: *mut c_void,
}

/// A resource, its description (type, format, sizes, mips, flags, usage)
/// and the state it is in.
#[repr(C)]
#[derive(Clone, Copy)]
struct Resource {
    resource: *mut c_void,
    description: [u32; 8],
    state: u32,
}

/// One upscaling: the command list, then colour, depth, motion vectors,
/// exposure, reactive mask, transparency mask and output; then jitter,
/// motion-vector scale, sizes, sharpening, frame time, pre-exposure, reset,
/// camera and flags, which pass through.
#[repr(C)]
#[derive(Clone, Copy)]
struct DispatchUpscale {
    header: Header,
    list: *mut c_void,
    resources: [Resource; 7],
    rest: [u32; 18],
}

// SAFETY: `DispatchUpscale` holds plain data plus title COM object pointers
// that `record_external` retains (`AddRef`) until the translating thread runs.
unsafe impl Send for DispatchUpscale {}

const _: () = assert!(size_of::<CreateUpscale>() == 0x30);
const _: () = assert!(size_of::<Resource>() == 0x30);
const _: () = assert!(size_of::<DispatchUpscale>() == 0x1b0);

/// The versions a backend offers: count in and out, ids, names.
#[repr(C)]
struct GetVersions {
    header: Header,
    create_kind: u64,
    device: *mut c_void,
    count: *mut u64,
    ids: *mut u64,
    names: *mut *const c_char,
}

#[repr(C)]
struct OverrideVersion {
    header: Header,
    id: u64,
}

#[repr(C)]
struct ProviderVersion {
    header: Header,
    id: u64,
    name: *const c_char,
}

type Create = unsafe extern "C" fn(*mut *mut c_void, *mut Header, *const c_void) -> u32;
type Destroy = unsafe extern "C" fn(*mut *mut c_void, *const c_void) -> u32;
/// Configure, query and dispatch.
type Call = unsafe extern "C" fn(*mut *mut c_void, *mut Header) -> u32;

struct Host {
    create: Create,
    destroy: Destroy,
    configure: Call,
    query: Call,
    dispatch: Call,
    device: ID3D12Device,
    override_version: Option<(u64, String)>,
}

// SAFETY: D3D12 devices are free-threaded; the rest is code.
unsafe impl Send for Host {}
// SAFETY: as above.
unsafe impl Sync for Host {}

static HOST: OnceLock<Host> = OnceLock::new();
/// Serializes host FidelityFX context mutations (`dispatch` / `configure` /
/// `destroy`) across `VICTORY_THIN=1` worker threads.
static FFX_LOCK: Mutex<()> = Mutex::new(());
/// Remembers `CreateUpscale.flags` per live upscaler context for FSR 3 FG.
static CONTEXT_FLAGS: OnceLock<Mutex<std::collections::HashMap<usize, u32>>> = OnceLock::new();

fn context_flags() -> std::sync::MutexGuard<'static, std::collections::HashMap<usize, u32>> {
    CONTEXT_FLAGS
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Serves the title's FidelityFX calls with the PC upscaler in `dir`
/// (`VICTORY_FIDELITYFX_DIR`) if it offers one for the host GPU; else the
/// title's own DLLs run. Call once, before the import registry is first
/// used: it holds this module only when serving.
pub fn use_host_dir(dir: Option<&Path>) {
    let Some(dir) = dir else {
        tracing::info!(
            "no FidelityFX folder (VICTORY_FIDELITYFX_DIR): a title's own FidelityFX DLLs run"
        );
        return;
    };
    match load(dir) {
        Ok((host, versions)) => {
            tracing::info!(folder = %dir.display(), versions, "FidelityFX: the host's upscaler serves the title's");
            let _ = HOST.set(host);
            let _ = victory_gpu::framegen::init(Some(dir));
        }
        Err(why) => tracing::warn!(
            folder = %dir.display(),
            "FidelityFX: {why}; the title's own DLLs run"
        ),
    }
}

/// Whether the host's FidelityFX serves the title's.
pub(crate) fn serving() -> bool {
    HOST.get().is_some()
}

fn load(dir: &Path) -> Result<(Host, String), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    };
    let path = std::path::absolute(dir.join(DLL)).map_err(|e| e.to_string())?;
    if !path.is_file() {
        return Err(format!("no {DLL} there"));
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let search = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    // SAFETY: a NUL-terminated path to the user's FidelityFX build.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), search) };
    if module.is_null() {
        return Err(format!(
            "{DLL} did not load ({})",
            std::io::Error::last_os_error()
        ));
    }
    let find = |name: &CStr| {
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{DLL} has no {}", name.to_string_lossy()))
    };
    let device = victory_gpu::external::host_device().ok_or("there is no host GPU")?;
    // SAFETY: the API's exports, with its signatures.
    let mut host = unsafe {
        Host {
            create: std::mem::transmute::<*const c_void, Create>(find(c"ffxCreateContext")?),
            destroy: std::mem::transmute::<*const c_void, Destroy>(find(c"ffxDestroyContext")?),
            configure: std::mem::transmute::<*const c_void, Call>(find(c"ffxConfigure")?),
            query: std::mem::transmute::<*const c_void, Call>(find(c"ffxQuery")?),
            dispatch: std::mem::transmute::<*const c_void, Call>(find(c"ffxDispatch")?),
            device,
            override_version: None,
        }
    };
    let available = versions(&host)?;
    let list = available
        .iter()
        .map(|(_, name)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if let Ok(want) = std::env::var("VICTORY_FIDELITYFX_VERSION") {
        let want = want.trim();
        if !want.is_empty() {
            match pick_version(&available, want) {
                Some((id, name)) => {
                    tracing::info!(
                        requested = want,
                        selected = name.as_str(),
                        id = format_args!("{id:#x}"),
                        "FidelityFX: pinning host upscaler version (VICTORY_FIDELITYFX_VERSION)"
                    );
                    host.override_version = Some((id, name));
                }
                None => tracing::warn!(
                    requested = want,
                    available = list.as_str(),
                    "FidelityFX: VICTORY_FIDELITYFX_VERSION matched no host provider; using default"
                ),
            }
        }
    }
    Ok((host, list))
}

/// Picks the first provider whose name matches `want` (exact, or version
/// prefix such as `"3.1"` matching `"3.1.6"`).
fn pick_version(available: &[(u64, String)], want: &str) -> Option<(u64, String)> {
    available
        .iter()
        .find(|(_, name)| name == want)
        .or_else(|| {
            available.iter().find(|(_, name)| {
                name.starts_with(want)
                    && matches!(name.as_bytes().get(want.len()), None | Some(b'.' | b' '))
            })
        })
        .cloned()
}

fn versions(host: &Host) -> Result<Vec<(u64, String)>, String> {
    let mut count = 0u64;
    let mut query = GetVersions {
        header: Header {
            kind: GET_VERSIONS,
            next: null_mut(),
        },
        create_kind: CREATE_UPSCALE,
        device: host.device.as_raw(),
        count: &mut count,
        ids: null_mut(),
        names: null_mut(),
    };
    // SAFETY: a version query naming the host device.
    let code = unsafe { (host.query)(null_mut(), &mut query.header) };
    if code != OK || count == 0 {
        return Err(format!(
            "it offers no upscaler for the host GPU (code {code})"
        ));
    }
    let mut ids = vec![0u64; count as usize];
    let mut names = vec![null::<c_char>(); count as usize];
    query.ids = ids.as_mut_ptr();
    query.names = names.as_mut_ptr();
    // SAFETY: as above, with room for `count` ids and names.
    unsafe { (host.query)(null_mut(), &mut query.header) };
    Ok(ids
        .into_iter()
        .zip(names)
        .filter(|(_, n)| !n.is_null())
        // SAFETY: NUL-terminated names the DLL keeps.
        .map(|(id, n)| (id, unsafe { CStr::from_ptr(n) }.to_string_lossy().into_owned()))
        .collect())
}

fn link(upscale: &mut CreateUpscale, backend: &mut Backend) {
    let after = upscale.header.next;
    // SAFETY: the title's chain.
    backend.header.next = match unsafe { after.as_ref() } {
        Some(h) if h.kind == CONSOLE_BACKEND => h.next,
        _ => after,
    };
    backend.header.kind = HOST_BACKEND;
    upscale.header.next = &raw mut backend.header;
}

fn host_state(state: u32) -> Option<u32> {
    Some(match state {
        0x1 | 0x80 => 0,  // common, present
        0x2 => 0x8,       // unordered access
        0x4 => 0x40,      // compute read
        0x8 => 0x80,      // pixel read
        0xc => 0xc0,      // both
        0x10 => 0x800,    // copy source
        0x20 => 0x400,    // copy destination
        0x100 => 0x4,     // render target
        0x200 => 0x10,    // depth write
        _ => return None, // generic read, indirect arguments
    })
}

extern "C" fn ffxCreateContext(
    context: *mut *mut c_void,
    desc: *mut Header,
    memory: *const c_void,
) -> u32 {
    let Some(host) = HOST.get() else {
        return NO_PROVIDER;
    };
    if context.is_null() || desc.is_null() {
        return PARAMETER;
    }
    // SAFETY: the title passes a chain of descriptions.
    let kind = unsafe { (*desc).kind };
    if kind != CREATE_UPSCALE {
        once!(
            warn,
            kind = format_args!("{kind:#x}"),
            "FidelityFX: only the upscaler runs on the host; another effect was refused"
        );
        return NO_PROVIDER;
    }
    let _guard = FFX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: an upscaler description, by its type.
    let mut upscale = unsafe { desc.cast::<CreateUpscale>().read() };
    let mut backend = Backend {
        header: Header {
            kind: HOST_BACKEND,
            next: null_mut(),
        },
        device: host.device.as_raw(),
    };
    link(&mut upscale, &mut backend);
    let mut override_ver = host.override_version.as_ref().map(|(id, _)| OverrideVersion {
        header: Header {
            kind: OVERRIDE_VERSION,
            next: backend.header.next,
        },
        id: *id,
    });
    if let Some(ov) = override_ver.as_mut() {
        backend.header.next = &raw mut ov.header;
        upscale.header.next = &raw mut backend.header;
    }
    // SAFETY: a PC chain; the title's later descriptions live for the call.
    let code = unsafe { (host.create)(context, &mut upscale.header, memory) };
    if code != OK {
        tracing::error!(code, render = ?upscale.max_render, output = ?upscale.max_output, flags = format_args!("{:#x}", upscale.flags), "FidelityFX: the host refused the title's upscaler");
        return code;
    }
    let mut version = ProviderVersion {
        header: Header {
            kind: GET_PROVIDER_VERSION,
            next: null_mut(),
        },
        id: 0,
        name: null(),
    };
    // SAFETY: a provider query on the context just made.
    unsafe { (host.query)(context, &mut version.header) };
    // SAFETY: a NUL-terminated name the DLL keeps, if any.
    let name = (!version.name.is_null())
        .then(|| unsafe { CStr::from_ptr(version.name) }.to_string_lossy());
    tracing::info!(
        provider = name.as_deref().unwrap_or("?"),
        id = format_args!("{:#x}", version.id),
        render = ?upscale.max_render,
        output = ?upscale.max_output,
        flags = format_args!("{:#x}", upscale.flags),
        "FidelityFX: upscaler context on the host"
    );
    // SAFETY: `context` was populated by a successful `host.create`.
    let handle = unsafe { *context } as usize;
    context_flags().insert(handle, upscale.flags);
    OK
}

extern "C" fn ffxDestroyContext(context: *mut *mut c_void, memory: *const c_void) -> u32 {
    let Some(host) = HOST.get() else {
        return NO_PROVIDER;
    };
    // Ensure any queued `VICTORY_THIN=1` dispatches and in-flight GPU work
    // using this context have finished before destroying it.
    victory_gpu::external::wait_idle();
    let _guard = FFX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if !context.is_null() {
        // SAFETY: title context slot.
        let handle = unsafe { *context } as usize;
        context_flags().remove(&handle);
    }
    // SAFETY: the title passes its context.
    unsafe { (host.destroy)(context, memory) }
}

/// Settings (key-value pairs, debug messages) name nothing console-specific.
extern "C" fn ffxConfigure(context: *mut *mut c_void, desc: *mut Header) -> u32 {
    let Some(host) = HOST.get() else {
        return NO_PROVIDER;
    };
    let _guard = FFX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the title passes its context and descriptions.
    unsafe { (host.configure)(context, desc) }
}

extern "C" fn ffxQuery(context: *mut *mut c_void, desc: *mut Header) -> u32 {
    let Some(host) = HOST.get() else {
        return NO_PROVIDER;
    };
    if desc.is_null() {
        return PARAMETER;
    }
    // SAFETY: the title passes a description.
    let kind = unsafe { (*desc).kind };
    if kind == GET_VERSIONS || kind == MEMORY_USAGE_WITH_DEVICE {
        once!(
            warn,
            kind = format_args!("{kind:#x}"),
            "FidelityFX: a query naming a device was refused"
        );
        return PARAMETER;
    }
    // SAFETY: as above.
    unsafe { (host.query)(context, desc) }
}

/// Executes a host `ffxDispatch` onto the real (non-thin) command list `list`.
fn run_dispatch(
    host: &Host,
    ctx_handle: usize,
    create_flags: u32,
    mut dispatch: DispatchUpscale,
    list: *const Object,
) -> u32 {
    // Capture title resource pointers for depth (1) and motion vectors (2)
    // before substituting host D3D12 pointers so FSR 3 FG can track them.
    let title_depth = dispatch.resources[1].resource.cast::<Object>().cast_const();
    let title_motion = dispatch.resources[2].resource.cast::<Object>().cast_const();

    // Alive for the call (the list holds them too).
    let mut textures = Vec::new();
    for r in dispatch
        .resources
        .iter_mut()
        .filter(|r| !r.resource.is_null())
    {
        let wanted = host_state(r.state);
        let texture = wanted.and_then(|w| {
            victory_gpu::external::host_texture(list, r.resource.cast::<Object>(), w)
                .filter(|&(_, state)| state == w)
        });
        let Some((texture, _)) = texture else {
            once!(
                warn,
                state = r.state,
                "FidelityFX: a resource has no host texture in its state; the upscaling did not run"
            );
            return PARAMETER;
        };
        r.resource = texture.as_raw();
        textures.push(texture);
    }
    let render = [dispatch.rest[4], dispatch.rest[5]];
    let output = [dispatch.rest[6], dispatch.rest[7]];
    once!(
        info,
        ?render,
        ?output,
        textures = ?textures.iter().map(|t| {
            // SAFETY: a live texture.
            let d = unsafe { t.GetDesc() };
            (d.Width, d.Height, d.Format.0)
        }).collect::<Vec<_>>(),
        "FidelityFX: first upscaling, host textures (w, h, format)"
    );
    let _guard = FFX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = ctx_handle as *mut c_void;
    let code = victory_gpu::external::record(list, |host_list| {
        dispatch.list = host_list.as_raw();
        // SAFETY: the PC dispatch on host objects; the context is the host's.
        unsafe { (host.dispatch)(&raw mut ctx, &raw mut dispatch.header) }
    })
    .unwrap_or(PARAMETER);
    if code == OK && !title_depth.is_null() && !title_motion.is_null() {
        let camera = victory_gpu::framegen::Camera {
            jitter: [f32::from_bits(dispatch.rest[0]), f32::from_bits(dispatch.rest[1])],
            motion_scale: [f32::from_bits(dispatch.rest[2]), f32::from_bits(dispatch.rest[3])],
            render,
            output,
            near: f32::from_bits(dispatch.rest[13]),
            far: f32::from_bits(dispatch.rest[14]),
            fov_y: f32::from_bits(dispatch.rest[15]),
            view_space_to_meters: f32::from_bits(dispatch.rest[16]),
            reset: (dispatch.rest[12] & 0xff) != 0,
            create_flags,
        };
        let frame_ms = f32::from_bits(dispatch.rest[10]);
        victory_gpu::framegen::note_upscale(list, title_depth, title_motion, camera, frame_ms);
    } else if code != OK {
        once!(
            error,
            code,
            ?render,
            ?output,
            "FidelityFX: host ffxDispatch returned an error"
        );
    }
    code
}

extern "C" fn ffxDispatch(context: *mut *mut c_void, desc: *mut Header) -> u32 {
    let Some(host) = HOST.get() else {
        return NO_PROVIDER;
    };
    if context.is_null() || desc.is_null() {
        return PARAMETER;
    }
    // SAFETY: the title passes a description and a live context handle slot.
    let kind = unsafe { (*desc).kind };
    if kind != DISPATCH_UPSCALE {
        once!(
            warn,
            kind = format_args!("{kind:#x}"),
            "FidelityFX: only upscaling runs on the host; a dispatch was refused"
        );
        return UNKNOWN_TYPE;
    }
    // SAFETY: an upscaling, by its type.
    let mut dispatch = unsafe { desc.cast::<DispatchUpscale>().read() };
    // SAFETY: `context` points at the title's opaque `ffxContext` handle.
    let ctx_handle = unsafe { *context } as usize;
    let list = dispatch.list.cast::<Object>().cast_const();
    let mut retain = Vec::with_capacity(7);
    for r in &dispatch.resources {
        if !r.resource.is_null() {
            retain.push(r.resource.cast::<Object>().cast_const());
        }
    }
    // Note: if `VICTORY_THIN=1` defers execution, clear any stack-allocated
    // extension chain pointer on the copied header (GTA VI passes null).
    let had_next = !dispatch.header.next.is_null();
    if had_next && victory_gpu::external::is_thin() {
        once!(
            warn,
            "FidelityFX: clearing chained dispatch extension pointer under VICTORY_THIN=1"
        );
        dispatch.header.next = null_mut();
    }
    let create_flags = context_flags().get(&ctx_handle).copied().unwrap_or(0);
    let sync_code = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(OK));
    let sync_code_out = sync_code.clone();
    let deferred = victory_gpu::external::run_in_order(list, &retain, move |effective_list| {
        let code = run_dispatch(host, ctx_handle, create_flags, dispatch, effective_list);
        sync_code_out.store(code, std::sync::atomic::Ordering::Release);
    });
    if deferred {
        OK
    } else {
        sync_code.load(std::sync::atomic::Ordering::Acquire)
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "fidelityfx",
        dlls: &["amd_fidelityfx_loader_xbox.dll"],
        exports: vec![
            hle_export!(ffxConfigure),
            hle_export!(ffxCreateContext),
            hle_export!(ffxDestroyContext),
            hle_export!(ffxDispatch),
            hle_export!(ffxQuery),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(kind: u64, next: *mut Header) -> Header {
        Header { kind, next }
    }

    #[test]
    fn the_console_backend_becomes_the_hosts() {
        let mut version = header(0x1_000b, null_mut());
        let mut console = Backend {
            header: header(CONSOLE_BACKEND, &raw mut version),
            device: 0x1234 as *mut c_void,
        };
        let mut upscale = CreateUpscale {
            header: header(CREATE_UPSCALE, &raw mut console.header),
            flags: 0x29,
            max_render: [1280, 720],
            max_output: [1920, 1080],
            message: 0,
        };
        let mut backend = Backend {
            header: header(0, null_mut()),
            device: 0x5678 as *mut c_void,
        };
        link(&mut upscale, &mut backend);
        assert_eq!(upscale.header.next, &raw mut backend.header);
        assert_eq!(backend.header.kind, HOST_BACKEND);
        assert_eq!(backend.header.next, &raw mut version);
        assert_eq!(backend.device, 0x5678 as *mut c_void);
        let mut upscale = CreateUpscale {
            header: header(CREATE_UPSCALE, &raw mut version),
            ..upscale
        };
        link(&mut upscale, &mut backend);
        assert_eq!(backend.header.next, &raw mut version);
    }

    #[test]
    fn without_the_dll_the_titles_own_runs() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).err().unwrap().contains(DLL));
        assert!(!serving());
        let symbol = victory_pe::ImportSymbol::Name {
            hint: 0,
            name: "ffxCreateContext".into(),
        };
        let resolver = crate::HleResolver::new(crate::HostPolicy::none());
        assert_eq!(
            resolver.classify("amd_fidelityfx_loader_xbox.dll", &symbol),
            None
        );
    }

    #[test]
    fn resource_states_read_as_the_pc_backend_reads_them() {
        assert_eq!(host_state(0xc), Some(0xc0));
        assert_eq!(host_state(0x2), Some(0x8));
        assert_eq!(host_state(0x200), Some(0x10));
        assert_eq!(host_state(0x14), None);
    }

    #[test]
    fn pick_version_matches_exact_and_prefix() {
        let versions = vec![
            (0xf5a5ca1e01001002, "4.1.2".to_owned()),
            (0xf5a5ca1e00c01006, "3.1.6".to_owned()),
            (0xf5a5ca1e00803004, "2.3.4".to_owned()),
        ];
        assert_eq!(pick_version(&versions, "3.1.6").unwrap().0, 0xf5a5ca1e00c01006);
        assert_eq!(pick_version(&versions, "3.1").unwrap().0, 0xf5a5ca1e00c01006);
        assert_eq!(pick_version(&versions, "3").unwrap().0, 0xf5a5ca1e00c01006);
        assert_eq!(pick_version(&versions, "9.0"), None);
    }
}
