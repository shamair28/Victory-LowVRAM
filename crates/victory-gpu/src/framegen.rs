//! Standalone AMD FSR 3.1 Frame Generation (FidelityFX API 2.x frame generation
//! + frame interpolation swap chain), decoupled from Streamline/NVIDIA so it
//! pairs cleanly with our PC FidelityFX FSR 4.1.2 / FSR 3.1.6 upscaler.
//!
//! - `VICTORY_FSR_FRAMEGEN=1`: wraps our DXGI swap chain in FidelityFX's frame
//!   interpolation swap chain and runs `DISPATCH_PREPARE_V2` + `CONFIGURE_FRAMEGENERATION`
//!   at every present using the depth, motion vectors, and camera parameters
//!   captured by `victory_hle::modules::fidelityfx` on each `ffxDispatch`.
//! - On Xbox Series S two-plane presentation, the base 3D scene plane (before
//!   HUD overlay composition) is handed directly as `hudless_color`, keeping
//!   the HUD sharp and free of interpolation artifacts.
//! - Uses `amd_fidelityfx_loader_dx12.dll` + `amd_fidelityfx_framegeneration_dx12.dll`
//!   from `VICTORY_FIDELITYFX_DIR`. Anything missing cleanly leaves plain
//!   presentation untouched.
//!
//! Adapted from `trustno1-coder/VIctory-NVIDIA` (`streamline/fsr.rs`, GPL-3.0-or-later).
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::{CStr, c_void};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

use crate::host::HostList;
use crate::object::This;
use crate::resource::HostTexture;

const LOADER: &str = "amd_fidelityfx_loader_dx12.dll";
const FRAMEGEN: &str = "amd_fidelityfx_framegeneration_dx12.dll";

// FidelityFX API 2.x structure types (SDK 2.4.0 headers).
const CREATE_BACKEND_DX12: u64 = 0x0000_0002;
const CREATE_FRAMEGENERATION: u64 = 0x0002_0001;
const CONFIGURE_FRAMEGENERATION: u64 = 0x0002_0002;
const DISPATCH_PREPARE_V2: u64 = 0x0002_000c;
const CREATE_FRAMEGENERATION_VERSION: u64 = 0x0002_000e;
const CREATE_FRAMEGENERATION_HUDLESS: u64 = 0x0002_0009;
const CREATE_SWAPCHAIN_FOR_HWND_DX12: u64 = 0x0003_0006;
const CREATE_SWAPCHAIN_VERSION_DX12: u64 = 0x0003_000b;
const DISPATCH_WAIT_FOR_PRESENTS_DX12: u64 = 0x0003_0007;

// Struct layout versions expected by FidelityFX SDK 2.x providers.
const FRAMEGENERATION_VERSION: u32 = (4 << 22) | 2;
const SWAPCHAIN_VERSION: u32 = 4 << 22;

// Upscale create flags (`FFX_UPSCALE_ENABLE_*`).
const FFX_DISPLAY_RESOLUTION_MOTION_VECTORS: u32 = 1 << 1;
const FFX_MOTION_VECTORS_JITTER_CANCELLATION: u32 = 1 << 2;
const FFX_DEPTH_INVERTED: u32 = 1 << 3;
const FFX_DEPTH_INFINITE: u32 = 1 << 4;

// Frame generation context creation flags.
const FG_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FG_MV_JITTER_CANCELLATION: u32 = 1 << 2;
const FG_DEPTH_INVERTED: u32 = 1 << 3;
const FG_DEPTH_INFINITE: u32 = 1 << 4;
const FG_HIGH_DYNAMIC_RANGE: u32 = 1 << 5;

// Debug overlay flags (`VICTORY_FSR_FRAMEGEN_DEBUG=1`).
const FG_DRAW_DEBUG_TEAR_LINES: u32 = 1 << 0;
const FG_DRAW_DEBUG_PACING_LINES: u32 = 1 << 4;

// FidelityFX resource states / usage / types.
const STATE_COMMON: u32 = 1 << 0;
const STATE_UNORDERED_ACCESS: u32 = 1 << 1;
const STATE_COMPUTE_READ: u32 = 1 << 2;
const STATE_PIXEL_READ: u32 = 1 << 3;
const STATE_COPY_SRC: u32 = 1 << 4;
const STATE_COPY_DEST: u32 = 1 << 5;
const STATE_RENDER_TARGET: u32 = 1 << 8;
const STATE_DEPTH_ATTACHMENT: u32 = 1 << 9;
const TYPE_TEXTURE2D: u32 = 2;
const USAGE_UAV: u32 = 1 << 1;
const USAGE_DEPTHTARGET: u32 = 1 << 2;
const USAGE_STENCILTARGET: u32 = 1 << 5;

const OK: u32 = 0;

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Camera and motion parameters captured from the title's `ffxDispatch` upscale.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub render: [u32; 2],
    pub output: [u32; 2],
    pub near: f32,
    pub far: f32,
    pub fov_y: f32,
    pub view_space_to_meters: f32,
    pub reset: bool,
    pub create_flags: u32,
}

#[repr(C)]
struct Header {
    kind: u64,
    next: *mut Header,
}

impl Header {
    fn new(kind: u64) -> Self {
        Header { kind, next: std::ptr::null_mut() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Dims {
    width: u32,
    height: u32,
}

impl From<[u32; 2]> for Dims {
    fn from([width, height]: [u32; 2]) -> Self {
        Dims { width, height }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Floats {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ResourceDescription {
    kind: u32,
    format: u32,
    width: u32,
    height: u32,
    depth: u32,
    mip_count: u32,
    flags: u32,
    usage: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Resource {
    resource: *mut c_void,
    description: ResourceDescription,
    state: u32,
}

impl Resource {
    const NONE: Resource = Resource {
        resource: std::ptr::null_mut(),
        description: ResourceDescription {
            kind: 0,
            format: 0,
            width: 0,
            height: 0,
            depth: 0,
            mip_count: 0,
            flags: 0,
            usage: 0,
        },
        state: STATE_COMMON,
    };

    fn texture(texture: &ID3D12Resource, state: u32) -> Self {
        // SAFETY: live D3D12 resource.
        let desc = unsafe { texture.GetDesc() };
        let mut usage = 0;
        if desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {
            usage |= USAGE_UAV;
        }
        if desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL) {
            usage |= USAGE_DEPTHTARGET | USAGE_STENCILTARGET;
        }
        Resource {
            resource: texture.as_raw(),
            description: ResourceDescription {
                kind: TYPE_TEXTURE2D,
                format: surface_format(desc.Format),
                width: desc.Width as u32,
                height: desc.Height,
                depth: u32::from(desc.DepthOrArraySize),
                mip_count: u32::from(desc.MipLevels),
                flags: 0,
                usage,
            },
            state: ffx_state(state),
        }
    }
}

#[repr(C)]
struct CreateSwapChainForHwnd {
    header: Header,
    swap_chain: *mut *mut c_void,
    hwnd: HWND,
    desc: *const DXGI_SWAP_CHAIN_DESC1,
    fullscreen: *const c_void,
    factory: *mut c_void,
    queue: *mut c_void,
}

#[repr(C)]
struct Version {
    header: Header,
    version: u32,
}

#[repr(C)]
struct CreateFrameGeneration {
    header: Header,
    flags: u32,
    display_size: Dims,
    max_render_size: Dims,
    back_buffer_format: u32,
}

#[repr(C)]
struct CreateBackend {
    header: Header,
    device: *mut c_void,
}

type FrameGenerationCallback = unsafe extern "C" fn(params: *mut Header, user: *mut c_void) -> u32;

#[repr(C)]
struct ConfigureFrameGeneration {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_user: *mut c_void,
    frame_generation_callback: Option<FrameGenerationCallback>,
    frame_generation_callback_user: *mut c_void,
    frame_generation_enabled: bool,
    allow_async_workloads: bool,
    hudless_color: Resource,
    flags: u32,
    only_present_generated: bool,
    generation_rect: Rect,
    frame_id: u64,
}

#[repr(C)]
struct PrepareV2 {
    header: Header,
    frame_id: u64,
    flags: u32,
    command_list: *mut c_void,
    render_size: Dims,
    jitter_offset: Floats,
    motion_vector_scale: Floats,
    frame_time_delta: f32,
    reset: bool,
    camera_near: f32,
    camera_far: f32,
    camera_fov_angle_vertical: f32,
    view_space_to_meters_factor: f32,
    depth: Resource,
    motion_vectors: Resource,
    camera_position: [f32; 3],
    camera_up: [f32; 3],
    camera_right: [f32; 3],
    camera_forward: [f32; 3],
}

type Context = *mut c_void;
type CreateFn = unsafe extern "C" fn(*mut Context, *mut Header, *const c_void) -> u32;
type DestroyFn = unsafe extern "C" fn(*mut Context, *const c_void) -> u32;
type CallFn = unsafe extern "C" fn(*mut Context, *mut Header) -> u32;

struct Ffx {
    create: CreateFn,
    destroy: DestroyFn,
    configure: CallFn,
    dispatch: CallFn,
}
// SAFETY: loaded DLL function pointers.
unsafe impl Send for Ffx {}
unsafe impl Sync for Ffx {}

#[derive(Clone)]
pub(crate) struct Noted {
    depth: Arc<HostTexture>,
    motion: Arc<HostTexture>,
    camera: Camera,
    frame_ms: f32,
}

type LiveContext = (Box<Context>, [u32; 2], [u32; 2], DXGI_FORMAT, u32, DXGI_FORMAT);

struct Live {
    swap_chain_context: Box<Context>,
    swap_chain: *mut c_void,
    framegen: Option<LiveContext>,
    frame_id: u64,
    refused: Option<([u32; 2], [u32; 2])>,
}
// SAFETY: synchronized behind `LIVE` mutex.
unsafe impl Send for Live {}

static FFX: OnceLock<Ffx> = OnceLock::new();
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static LATEST: Mutex<Option<Noted>> = Mutex::new(None);

static SWAP_CHAIN: AtomicBool = AtomicBool::new(false);
static ON: AtomicBool = AtomicBool::new(false);
static PRESENTS_ON: AtomicU64 = AtomicU64::new(0);
static PRESENTS_OFF: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static HUDLESS_GIVEN: AtomicU64 = AtomicU64::new(0);

/// Whether the user asked for FSR 3 frame generation (`VICTORY_FSR_FRAMEGEN=1`).
pub fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| std::env::var("VICTORY_FSR_FRAMEGEN").is_ok_and(|v| v.trim() == "1"))
}

/// Initializes FidelityFX Frame Generation from `dir` (same folder as
/// `VICTORY_FIDELITYFX_DIR`) when `VICTORY_FSR_FRAMEGEN=1` is set.
pub fn init(dir: Option<&Path>) -> bool {
    if !asked() {
        return false;
    }
    if FFX.get().is_some() {
        return true;
    }
    let Some(dir) = dir else {
        tracing::warn!("FSR 3 frame generation: VICTORY_FSR_FRAMEGEN=1 set, but VICTORY_FIDELITYFX_DIR is unset");
        return false;
    };
    match load(dir) {
        Ok(ffx) => {
            let _ = FFX.set(ffx);
            tracing::info!(folder = %dir.display(), "FSR 3 frame generation: loaded FidelityFX loader + framegen DLLs");
            true
        }
        Err(why) => {
            tracing::warn!(folder = %dir.display(), "FSR 3 frame generation: {why}; staying off");
            false
        }
    }
}

fn load(dir: &Path) -> Result<Ffx, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    let loader = std::path::absolute(dir.join(LOADER)).map_err(|e| e.to_string())?;
    let fg = std::path::absolute(dir.join(FRAMEGEN)).map_err(|e| e.to_string())?;
    if !loader.is_file() {
        return Err(format!("missing {LOADER}"));
    }
    if !fg.is_file() {
        return Err(format!("missing {FRAMEGEN}"));
    }
    let wide: Vec<u16> = loader.as_os_str().encode_wide().chain([0]).collect();
    let search = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    // SAFETY: NUL-terminated path to signed FidelityFX loader DLL.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), search) };
    if module.is_null() {
        return Err(format!("{LOADER} did not load ({})", std::io::Error::last_os_error()));
    }
    let find = |name: &CStr| {
        // SAFETY: loaded module and NUL-terminated symbol name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{LOADER} has no {}", name.to_string_lossy()))
    };
    // SAFETY: FidelityFX API 2.x exports matching the C signatures.
    unsafe {
        Ok(Ffx {
            create: std::mem::transmute::<*const c_void, CreateFn>(find(c"ffxCreateContext")?),
            destroy: std::mem::transmute::<*const c_void, DestroyFn>(find(c"ffxDestroyContext")?),
            configure: std::mem::transmute::<*const c_void, CallFn>(find(c"ffxConfigure")?),
            dispatch: std::mem::transmute::<*const c_void, CallFn>(find(c"ffxDispatch")?),
        })
    }
}

/// Whether FSR 3 frame generation is currently active on the swap chain.
pub(crate) fn is_on() -> bool {
    ON.load(Relaxed)
}

/// Delivers a command list's captured upscale inputs at submission time (in
/// exact GPU submission order on `victory-submit`), preventing `VICTORY_THIN`
/// worker threads from overwriting Frame N with Frame N+1 before Present.
pub(crate) fn deliver(noted: Noted) {
    let mut latest = LATEST.lock().unwrap_or_else(|e| e.into_inner());
    *latest = Some(noted);
}

/// Records the latest upscaling's depth & motion vector textures and camera
/// parameters onto `list` so they are delivered in exact GPU submission order
/// when `list` is submitted right before `Present`.
pub fn note_upscale(list: This, depth: This, motion: This, camera: Camera, frame_ms: f32) {
    if !SWAP_CHAIN.load(Acquire) {
        return;
    }
    let (Some(depth), Some(motion)) = (crate::resource::host_copy(depth), crate::resource::host_copy(motion)) else {
        once!(warn, "FSR 3 frame generation: upscale depth or motion vector has no host copy");
        return;
    };
    let noted = Noted { depth, motion, camera, frame_ms };
    if let Some(host_list) = crate::list::host_list(list) {
        host_list.defer_framegen(noted);
    } else {
        deliver(noted);
    }
}

/// Creates FidelityFX's frame interpolation swap chain if `VICTORY_FSR_FRAMEGEN=1`
/// is loaded; returns `None` to fall back to standard `CreateSwapChainForHwnd`.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    let ffx = FFX.get()?;
    let mut made: *mut c_void = std::ptr::null_mut();
    let mut version = Version { header: Header::new(CREATE_SWAPCHAIN_VERSION_DX12), version: SWAPCHAIN_VERSION };
    let mut create = CreateSwapChainForHwnd {
        header: Header::new(CREATE_SWAPCHAIN_FOR_HWND_DX12),
        swap_chain: &mut made,
        hwnd,
        desc,
        fullscreen: std::ptr::null(),
        factory: factory.as_raw(),
        queue: queue.as_raw(),
    };
    create.header.next = (&raw mut version).cast();
    let mut context: Box<Context> = Box::new(std::ptr::null_mut());
    // SAFETY: filled descriptions live across the FFI call.
    let code = unsafe { (ffx.create)(&mut *context, (&raw mut create).cast(), std::ptr::null()) };
    if code != OK || made.is_null() {
        tracing::warn!(code, "FSR 3 frame generation: FidelityFX did not make the swap chain; falling back to plain swap chain");
        return None;
    }
    // SAFETY: swap chain returned with a live refcount by FidelityFX.
    let swap_chain = unsafe { IDXGISwapChain4::from_raw(made) };
    let swap_chain = match swap_chain.cast::<IDXGISwapChain3>() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "FSR 3 frame generation: swap chain lacks IDXGISwapChain3");
            return None;
        }
    };
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Live {
        swap_chain_context: context,
        swap_chain: swap_chain.as_raw(),
        framegen: None,
        frame_id: 0,
        refused: None,
    });
    SWAP_CHAIN.store(true, Release);
    tracing::info!(
        width = desc.Width,
        height = desc.Height,
        format = desc.Format.0,
        "FSR 3 frame generation: FidelityFX frame interpolation swap chain active"
    );
    Some(swap_chain)
}

/// Retires the frame generation context before `ResizeBuffers`.
pub(crate) fn resizing() {
    let Some(ffx) = FFX.get() else { return };
    let mut guard = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(live) = guard.as_mut()
        && retire(ffx, live)
    {
        tracing::info!("FSR 3 frame generation: retired context for swap chain resize");
    }
}

fn retire(ffx: &Ffx, live: &mut Live) -> bool {
    let Some((mut context, ..)) = live.framegen.take() else { return false };
    live.frame_id += 1;
    let mut off = ConfigureFrameGeneration {
        header: Header::new(CONFIGURE_FRAMEGENERATION),
        swap_chain: live.swap_chain,
        present_callback: std::ptr::null(),
        present_callback_user: std::ptr::null_mut(),
        frame_generation_callback: None,
        frame_generation_callback_user: std::ptr::null_mut(),
        frame_generation_enabled: false,
        allow_async_workloads: false,
        hudless_color: Resource::NONE,
        flags: 0,
        only_present_generated: false,
        generation_rect: Rect::default(),
        frame_id: live.frame_id,
    };
    let mut wait = Header::new(DISPATCH_WAIT_FOR_PRESENTS_DX12);
    // SAFETY: live contexts; drains in-flight generated presents before destroy.
    unsafe {
        (ffx.configure)(&mut *context, (&raw mut off).cast());
        (ffx.dispatch)(&mut *live.swap_chain_context, &raw mut wait);
        (ffx.destroy)(&mut *context, std::ptr::null());
    }
    live.refused = None;
    ON.store(false, Relaxed);
    true
}

unsafe extern "C" fn generate(params: *mut Header, user: *mut c_void) -> u32 {
    let Some(ffx) = FFX.get() else { return 1 };
    // SAFETY: `user` points to the boxed FG context kept alive in `Live::framegen`.
    unsafe { (ffx.dispatch)(user.cast(), params) }
}

/// Records `DISPATCH_PREPARE_V2` onto the present command list `copy` and
/// configures frame generation for the upcoming `Present()`.
pub(crate) fn before_present(
    device: &ID3D12Device,
    swap_chain: &IDXGISwapChain3,
    copy: &HostList,
    size: [u32; 2],
    format: DXGI_FORMAT,
    base: (&ID3D12Resource, u32),
    two_planes: bool,
) {
    if !SWAP_CHAIN.load(Acquire) {
        return;
    }
    let Some(ffx) = FFX.get() else { return };

    // On Series S two-plane presentation, `base` is the clean 3D scene before
    // the HUD overlay is alpha-composited onto the back buffer.
    let hudless = if two_planes {
        // SAFETY: live resource.
        let desc = unsafe { base.0.GetDesc() };
        if [desc.Width as u32, desc.Height] == size {
            Some((base.0.clone(), base.1, desc.Format))
        } else {
            once!(warn, hudless = ?[desc.Width as u32, desc.Height], back_buffer = ?size, "FSR 3 frame generation: base plane size != back buffer; HUD-less disabled");
            None
        }
    } else {
        None
    };
    let hudless_format = hudless.as_ref().map_or(DXGI_FORMAT_UNKNOWN, |(_, _, f)| *f);

    let line = crate::queue::line_on();
    if !line {
        once!(warn, "FSR 3 frame generation: requires ordered submission line (VICTORY_THIN=1 / async submit); staying off");
    }

    let fresh = if line {
        LATEST.lock().unwrap_or_else(|e| e.into_inner()).take()
    } else {
        None
    };

    let mut guard = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(live) = guard.as_mut() else { return };

    if let Some(inputs) = &fresh {
        let render = inputs.camera.render;
        let flags = create_flags(&inputs.camera, format);
        let stale = live.framegen.as_ref().is_some_and(|(_, s, r, f, fl, h)| {
            *s != size
                || r[0] < render[0]
                || r[1] < render[1]
                || *f != format
                || *fl != flags
                || (hudless_format != DXGI_FORMAT_UNKNOWN && *h != hudless_format)
        });
        if stale {
            crate::host::settle_now(crate::host::WHY_SYNC);
            retire(ffx, live);
            tracing::info!(display = ?size, max_render = ?render, "FSR 3 frame generation: recreating context for new size/format");
        }
        if live.framegen.is_none() && live.refused != Some((size, render)) {
            match create_context(ffx, device, size, render, format, flags, hudless_format) {
                Some(context) => {
                    tracing::info!(
                        display = ?size,
                        max_render = ?render,
                        format = format.0,
                        hudless_format = hudless_format.0,
                        flags = format_args!("{flags:#x}"),
                        "FSR 3 frame generation: context created"
                    );
                    live.framegen = Some((context, size, render, format, flags, hudless_format));
                    live.refused = None;
                }
                None => live.refused = Some((size, render)),
            }
        }
    }

    let Some((context, ..)) = live.framegen.as_mut() else {
        PRESENTS_OFF.fetch_add(1, Relaxed);
        return;
    };

    live.frame_id += 1;
    let frame_id = live.frame_id;
    let debug = debug_flags();
    let mut prepared = false;

    if let Some(inputs) = &fresh {
        let camera = inputs.camera;
        let depth_state = inputs.depth.state.load(Acquire);
        let motion_state = inputs.motion.state.load(Acquire);
        copy.keep(&inputs.depth.texture);
        copy.keep(&inputs.motion.texture);
        let depth = Resource::texture(&inputs.depth.texture, depth_state);
        let motion = Resource::texture(&inputs.motion.texture, motion_state);
        let mut prepare = PrepareV2 {
            header: Header::new(DISPATCH_PREPARE_V2),
            frame_id,
            flags: debug,
            command_list: copy.list.as_raw(),
            render_size: camera.render.into(),
            jitter_offset: Floats { x: camera.jitter[0], y: camera.jitter[1] },
            motion_vector_scale: Floats { x: camera.motion_scale[0], y: camera.motion_scale[1] },
            frame_time_delta: if inputs.frame_ms > 0.0 && inputs.frame_ms.is_finite() { inputs.frame_ms } else { 16.67 },
            reset: camera.reset,
            camera_near: camera.near,
            camera_far: camera.far,
            camera_fov_angle_vertical: camera.fov_y,
            view_space_to_meters_factor: if camera.view_space_to_meters > 0.0 && camera.view_space_to_meters.is_finite() {
                camera.view_space_to_meters
            } else {
                1.0
            },
            depth,
            motion_vectors: motion,
            camera_position: [0.0; 3],
            camera_up: [0.0, 1.0, 0.0],
            camera_right: [1.0, 0.0, 0.0],
            camera_forward: [0.0, 0.0, 1.0],
        };
        // SAFETY: live context, open present command list, live textures in current states.
        let code = unsafe { (ffx.dispatch)(&mut **context, (&raw mut prepare).cast()) };
        if code == OK {
            prepared = true;
            once!(
                info,
                render = ?camera.render,
                output = ?camera.output,
                back_buffer = ?size,
                depth_state = format_args!("{depth_state:#x}"),
                motion_state = format_args!("{motion_state:#x}"),
                near = camera.near,
                far = camera.far,
                fov = camera.fov_y,
                jitter = ?camera.jitter,
                mvec_scale = ?camera.motion_scale,
                frame_ms = inputs.frame_ms,
                "FSR 3 frame generation: first frame prepared (FSR4/FSR3 upscale + FSR3 FG)"
            );
        } else {
            FAILED.fetch_add(1, Relaxed);
            once!(warn, code, "FSR 3 frame generation: DISPATCH_PREPARE_V2 failed");
        }
    }

    let on = prepared && line;
    let mut configure = ConfigureFrameGeneration {
        header: Header::new(CONFIGURE_FRAMEGENERATION),
        swap_chain: swap_chain.as_raw(),
        present_callback: std::ptr::null(),
        present_callback_user: std::ptr::null_mut(),
        frame_generation_callback: Some(generate),
        frame_generation_callback_user: (&raw mut **context).cast(),
        frame_generation_enabled: on,
        allow_async_workloads: false,
        hudless_color: match (&hudless, on) {
            (Some((tex, st, _)), true) => Resource::texture(tex, *st),
            _ => Resource::NONE,
        },
        flags: debug,
        only_present_generated: false,
        generation_rect: Rect { left: 0, top: 0, width: size[0] as i32, height: size[1] as i32 },
        frame_id,
    };
    // SAFETY: live context and filled configuration.
    let code = unsafe { (ffx.configure)(&mut **context, (&raw mut configure).cast()) };
    if code != OK {
        once!(warn, code, "FSR 3 frame generation: ffxConfigure failed");
    }
    let on = on && code == OK;
    if ON.swap(on, Relaxed) != on {
        tracing::info!(on, frame_id, "FSR 3 frame generation switched");
    }
    if on {
        PRESENTS_ON.fetch_add(1, Relaxed);
        if hudless.is_some() {
            HUDLESS_GIVEN.fetch_add(1, Relaxed);
            once!(info, two_planes, "FSR 3 frame generation: Series S HUD-less color plane active");
        }
    } else {
        PRESENTS_OFF.fetch_add(1, Relaxed);
    }
}

fn create_context(
    ffx: &Ffx,
    device: &ID3D12Device,
    size: [u32; 2],
    render: [u32; 2],
    format: DXGI_FORMAT,
    flags: u32,
    hudless_format: DXGI_FORMAT,
) -> Option<Box<Context>> {
    let mut backend = CreateBackend { header: Header::new(CREATE_BACKEND_DX12), device: device.as_raw() };
    let mut hudless = Version {
        header: Header::new(CREATE_FRAMEGENERATION_HUDLESS),
        version: surface_format(hudless_format),
    };
    let use_hudless_fmt = hudless_format != DXGI_FORMAT_UNKNOWN && hudless_format != format;
    if use_hudless_fmt {
        hudless.header.next = (&raw mut backend).cast();
    }
    let first_after_version: *mut Header = if use_hudless_fmt {
        (&raw mut hudless).cast()
    } else {
        (&raw mut backend).cast()
    };
    let mut version = Version {
        header: Header::new(CREATE_FRAMEGENERATION_VERSION),
        version: FRAMEGENERATION_VERSION,
    };
    let mut create = CreateFrameGeneration {
        header: Header::new(CREATE_FRAMEGENERATION),
        flags,
        display_size: size.into(),
        max_render_size: render.into(),
        back_buffer_format: surface_format(format),
    };
    version.header.next = first_after_version;
    create.header.next = (&raw mut version).cast();
    let mut context: Box<Context> = Box::new(std::ptr::null_mut());
    // SAFETY: filled descriptions live across the FFI call.
    let code = unsafe { (ffx.create)(&mut *context, (&raw mut create).cast(), std::ptr::null()) };
    if code != OK || context.is_null() {
        tracing::warn!(code, display = ?size, max_render = ?render, format = format.0, "FSR 3 frame generation: context creation failed");
        return None;
    }
    Some(context)
}

fn create_flags(camera: &Camera, format: DXGI_FORMAT) -> u32 {
    let mut flags = 0;
    if camera.create_flags & FFX_DISPLAY_RESOLUTION_MOTION_VECTORS != 0 {
        flags |= FG_DISPLAY_RESOLUTION_MV;
    }
    if camera.create_flags & FFX_MOTION_VECTORS_JITTER_CANCELLATION != 0 {
        flags |= FG_MV_JITTER_CANCELLATION;
    }
    if camera.create_flags & FFX_DEPTH_INVERTED != 0 {
        flags |= FG_DEPTH_INVERTED;
    }
    if camera.create_flags & FFX_DEPTH_INFINITE != 0 {
        flags |= FG_DEPTH_INFINITE;
    }
    if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
        flags |= FG_HIGH_DYNAMIC_RANGE;
    }
    flags
}

fn debug_flags() -> u32 {
    static FLAGS: OnceLock<u32> = OnceLock::new();
    *FLAGS.get_or_init(|| {
        if std::env::var("VICTORY_FSR_FRAMEGEN_DEBUG").is_ok_and(|v| v.trim() == "1") {
            FG_DRAW_DEBUG_TEAR_LINES | FG_DRAW_DEBUG_PACING_LINES
        } else {
            0
        }
    })
}

fn ffx_state(state: u32) -> u32 {
    let s = D3D12_RESOURCE_STATES(state as i32);
    if s == D3D12_RESOURCE_STATE_COMMON {
        return STATE_COMMON;
    }
    let mut out = 0;
    if s.contains(D3D12_RESOURCE_STATE_UNORDERED_ACCESS) {
        out |= STATE_UNORDERED_ACCESS;
    }
    if s.contains(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE) {
        out |= STATE_COMPUTE_READ;
    }
    if s.contains(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE) {
        out |= STATE_PIXEL_READ;
    }
    if s.contains(D3D12_RESOURCE_STATE_COPY_SOURCE) {
        out |= STATE_COPY_SRC;
    }
    if s.contains(D3D12_RESOURCE_STATE_COPY_DEST) {
        out |= STATE_COPY_DEST;
    }
    if s.contains(D3D12_RESOURCE_STATE_RENDER_TARGET) {
        out |= STATE_RENDER_TARGET;
    }
    if s.contains(D3D12_RESOURCE_STATE_DEPTH_WRITE) || s.contains(D3D12_RESOURCE_STATE_DEPTH_READ) {
        out |= STATE_DEPTH_ATTACHMENT;
    }
    if out == 0 { STATE_COMMON } else { out }
}

fn surface_format(format: DXGI_FORMAT) -> u32 {
    match format {
        DXGI_FORMAT_R32G32B32A32_TYPELESS => 1,
        DXGI_FORMAT_R32G32B32A32_UINT => 2,
        DXGI_FORMAT_R32G32B32A32_FLOAT => 3,
        DXGI_FORMAT_R16G16B16A16_FLOAT => 4,
        DXGI_FORMAT_R32G32_FLOAT => 6,
        DXGI_FORMAT_R8_UINT | DXGI_FORMAT_X32_TYPELESS_G8X24_UINT | DXGI_FORMAT_X24_TYPELESS_G8_UINT => 7,
        DXGI_FORMAT_R32_UINT
        | DXGI_FORMAT_R24G8_TYPELESS
        | DXGI_FORMAT_D24_UNORM_S8_UINT
        | DXGI_FORMAT_R24_UNORM_X8_TYPELESS => 8,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => 9,
        DXGI_FORMAT_R8G8B8A8_UNORM => 10,
        DXGI_FORMAT_R8G8B8A8_SNORM => 11,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => 12,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => 13,
        DXGI_FORMAT_B8G8R8A8_UNORM => 14,
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => 15,
        DXGI_FORMAT_R11G11B10_FLOAT => 16,
        DXGI_FORMAT_R10G10B10A2_UNORM => 17,
        DXGI_FORMAT_R16G16_FLOAT => 18,
        DXGI_FORMAT_R16G16_UINT => 19,
        DXGI_FORMAT_R16_FLOAT => 21,
        DXGI_FORMAT_R16_UINT => 22,
        DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_D16_UNORM => 23,
        DXGI_FORMAT_R16_SNORM => 24,
        DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_A8_UNORM => 25,
        DXGI_FORMAT_R8G8_UNORM => 26,
        DXGI_FORMAT_R8G8_UINT => 27,
        DXGI_FORMAT_R32_FLOAT
        | DXGI_FORMAT_D32_FLOAT
        | DXGI_FORMAT_R32G8X24_TYPELESS
        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
        | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => 28,
        DXGI_FORMAT_R9G9B9E5_SHAREDEXP => 29,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => 30,
        DXGI_FORMAT_R32G32_TYPELESS => 31,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => 32,
        DXGI_FORMAT_R16G16_TYPELESS => 33,
        DXGI_FORMAT_R16_TYPELESS => 34,
        DXGI_FORMAT_R8_TYPELESS => 35,
        DXGI_FORMAT_R8G8_TYPELESS => 36,
        DXGI_FORMAT_R32_TYPELESS => 37,
        DXGI_FORMAT_R8_SNORM => 39,
        _ => 0,
    }
}

/// Periodic telemetry: `(presents_on, presents_off, failed, hudless_given)`.
pub(crate) fn line_counts() -> Option<(u64, u64, u64, u64)> {
    static LINES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let due = LINES.fetch_add(1, Relaxed) % 10 == 9;
    (SWAP_CHAIN.load(Relaxed) && due).then(|| {
        (
            PRESENTS_ON.swap(0, Relaxed),
            PRESENTS_OFF.swap(0, Relaxed),
            FAILED.swap(0, Relaxed),
            HUDLESS_GIVEN.swap(0, Relaxed),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_match_sdk_headers() {
        assert_eq!(size_of::<Header>(), 16);
        assert_eq!(size_of::<ResourceDescription>(), 32);
        assert_eq!(size_of::<Resource>(), 48);
        assert_eq!(size_of::<CreateFrameGeneration>(), 40);
        assert_eq!(size_of::<CreateSwapChainForHwnd>(), 64);
        assert_eq!(std::mem::offset_of!(ConfigureFrameGeneration, hudless_color), 64);
        assert_eq!(std::mem::offset_of!(ConfigureFrameGeneration, generation_rect), 120);
        assert_eq!(std::mem::offset_of!(ConfigureFrameGeneration, frame_id), 136);
        assert_eq!(size_of::<ConfigureFrameGeneration>(), 144);
        assert_eq!(std::mem::offset_of!(PrepareV2, command_list), 32);
        assert_eq!(std::mem::offset_of!(PrepareV2, frame_time_delta), 64);
        assert_eq!(std::mem::offset_of!(PrepareV2, camera_near), 72);
        assert_eq!(std::mem::offset_of!(PrepareV2, depth), 88);
        assert_eq!(std::mem::offset_of!(PrepareV2, camera_position), 184);
        assert_eq!(size_of::<PrepareV2>(), 232);
    }

    #[test]
    fn states_and_formats_match_ffx() {
        assert_eq!(ffx_state(0), STATE_COMMON);
        assert_eq!(ffx_state(0x8), STATE_UNORDERED_ACCESS);
        assert_eq!(ffx_state(0xC0), STATE_COMPUTE_READ | STATE_PIXEL_READ);
        assert_eq!(ffx_state(0x20), STATE_DEPTH_ATTACHMENT);
        assert_eq!(surface_format(DXGI_FORMAT_R8G8B8A8_UNORM), 10);
        assert_eq!(surface_format(DXGI_FORMAT_R10G10B10A2_UNORM), 17);
        assert_eq!(surface_format(DXGI_FORMAT_R32_TYPELESS), 37);
    }
}
