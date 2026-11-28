//! Compact in-game status HUD (top-left, 5x7 bitmap blitted via D3D12
//! `CopyTextureRegion` right before `framegen::before_present`, so Series S
//! `HUDLessColor` keeps it sharp and warp-free).
//!
//! - Visible by default when `VICTORY_TRAINER=1` or `VICTORY_FSR_FRAMEGEN=1`
//!   (unless `VICTORY_HUD=0`).
//! - Press **`F1`** anytime while the game window has focus to toggle ON/OFF.
//! - Shows live FPS (and ~2x FG estimate when active), FrameGen state,
//!   Trainer God-Mode state, and 4-second confirmation toasts for `F5`/`F6`/`F7`/`F8`.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F1};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::font::{box_size, colours, painted, scale};
use super::{Host, HostList, transition};

const COLUMNS: u32 = 58;
const LINES: u32 = 2;
const UPLOADS: usize = 4;
const TOAST_TTL: Duration = Duration::from_secs(4);
const REFRESH_EVERY: Duration = Duration::from_millis(250);

static FPS_TENTHS: AtomicU32 = AtomicU32::new(0);
static TRAINER_ACTIVE: AtomicBool = AtomicBool::new(false);
static TRAINER_GOD: AtomicBool = AtomicBool::new(false);
static REVISION: AtomicU64 = AtomicU64::new(1);
static TOAST: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn visible_flag() -> &'static AtomicBool {
    static VISIBLE: OnceLock<AtomicBool> = OnceLock::new();
    VISIBLE.get_or_init(|| {
        if std::env::var("VICTORY_HUD").is_ok_and(|v| v.trim() == "0") {
            return AtomicBool::new(false);
        }
        let default_on = crate::framegen::asked()
            || std::env::var("VICTORY_TRAINER").is_ok_and(|v| v.trim() == "1")
            || std::env::var("VICTORY_HUD").is_ok_and(|v| v.trim() == "1");
        AtomicBool::new(default_on)
    })
}

/// Updates the HUD's live base FPS (in tenths, e.g. `142` = `14.2 fps`).
pub(crate) fn set_fps(tenths: u32) {
    if FPS_TENTHS.swap(tenths, Ordering::Relaxed) != tenths {
        REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Updates the HUD's trainer status indicators (`victory-hle::trainer`).
pub fn set_trainer(active: bool, god_mode: bool) {
    let a = TRAINER_ACTIVE.swap(active, Ordering::Relaxed);
    let g = TRAINER_GOD.swap(god_mode, Ordering::Relaxed);
    if a != active || g != god_mode {
        REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

/// Displays a temporary 4-second confirmation message on line 2 of the HUD.
pub fn toast(message: impl Into<String>) {
    let text = message.into();
    *TOAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((text, Instant::now()));
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// Edge-detects `F1` when our game window has focus.
fn f1_pressed() -> bool {
    static DOWN: AtomicBool = AtomicBool::new(false);
    // SAFETY: plain Win32 key state query.
    let down = unsafe { GetAsyncKeyState(i32::from(VK_F1)) } < 0;
    if DOWN.swap(down, Ordering::Relaxed) || !down {
        return false;
    }
    let mut process = 0u32;
    // SAFETY: plain Win32 foreground window query.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

fn current_lines() -> Vec<String> {
    let fps_t = FPS_TENTHS.load(Ordering::Relaxed);
    let fg_on = crate::framegen::is_on();
    let fg_asked = crate::framegen::asked();
    let trainer = TRAINER_ACTIVE.load(Ordering::Relaxed);
    let god = TRAINER_GOD.load(Ordering::Relaxed);

    let fps_str = if fps_t == 0 {
        "FPS --".to_owned()
    } else if fg_on {
        format!("FPS {}.{} (FG ~{})", fps_t / 10, fps_t % 10, (fps_t * 2 + 5) / 10)
    } else {
        format!("FPS {}.{}", fps_t / 10, fps_t % 10)
    };

    let fg_str = if fg_on {
        "FG:ON"
    } else if fg_asked {
        "FG:WAIT"
    } else {
        "FG:OFF"
    };

    let line1 = if trainer {
        format!(
            "{fps_str} | {fg_str} | GOD:{} | F1:HUD",
            if god { "ON " } else { "OFF" }
        )
    } else {
        format!("{fps_str} | {fg_str} | F1:HUD")
    };

    let toast_text = {
        let mut guard = TOAST.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some((msg, at)) if at.elapsed() < TOAST_TTL => Some(msg.clone()),
            Some(_) => {
                *guard = None;
                None
            }
            None => None,
        }
    };

    let line2 = match toast_text {
        Some(msg) => format!("> {msg}"),
        None if trainer => "F5:HEAL F6:GOD F7:+CASH F8:STAT F9:WANTED".to_owned(),
        None => "VICTORY LOW-VRAM PORTABLE".to_owned(),
    };

    vec![line1, line2]
}

struct Buffers {
    format: DXGI_FORMAT,
    scale: u32,
    pitch: u32,
    uploads: Vec<(ID3D12Resource, *mut u8)>,
    card: ID3D12Resource,
    turn: usize,
    fresh: bool,
    card_is_src: bool,
}

// SAFETY: D3D12 resources are free-threaded; memory only written under Presenter lock.
unsafe impl Send for Buffers {}

impl Buffers {
    fn new(host: &Host, format: DXGI_FORMAT, scale: u32) -> Option<Buffers> {
        let (width, height) = box_size(COLUMNS, LINES, scale);
        let pitch = (width * colours(format)?[0].len() as u32).next_multiple_of(256);
        let bytes = u64::from(pitch) * u64::from(height);
        let uploads = (0..UPLOADS)
            .map(|_| host.upload_buffer(bytes))
            .collect::<Option<Vec<_>>>()?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut card: Option<ID3D12Resource> = None;
        // SAFETY: plain default-heap buffer creation.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut card,
                )
                .ok()?;
        }
        Some(Buffers {
            format,
            scale,
            pitch,
            uploads,
            card: card?,
            turn: 0,
            fresh: false,
            card_is_src: false,
        })
    }

    fn write(&mut self, lines: &[String]) {
        let Some(cols) = colours(self.format) else { return };
        let picture = painted(lines, COLUMNS, LINES, self.scale, cols, self.pitch as usize);
        self.turn = (self.turn + 1) % UPLOADS;
        // SAFETY: mapped upload buffer sized to `picture.len()`, 4-deep ring.
        unsafe {
            std::ptr::copy_nonoverlapping(picture.as_ptr(), self.uploads[self.turn].1, picture.len());
        }
        self.fresh = true;
    }
}

pub(super) struct Hud {
    last_rev: u64,
    last_check: Instant,
    lines: Vec<String>,
    changed: bool,
    buffers: Option<Buffers>,
    failed: bool,
}

impl Hud {
    pub(super) fn new() -> Hud {
        Hud {
            last_rev: 0,
            last_check: Instant::now() - REFRESH_EVERY,
            lines: Vec::new(),
            changed: false,
            buffers: None,
            failed: false,
        }
    }

    pub(super) fn frame(&mut self) {
        if f1_pressed() {
            let was = visible_flag().fetch_xor(true, Ordering::Relaxed);
            tracing::info!(visible = !was, "hud: toggled via F1");
            self.last_rev = 0;
        }
        if !visible_flag().load(Ordering::Relaxed) {
            return;
        }
        let rev = REVISION.load(Ordering::Relaxed);
        let due = self.last_check.elapsed() >= REFRESH_EVERY;
        if rev == self.last_rev && !due {
            return;
        }
        self.last_rev = rev;
        self.last_check = Instant::now();
        let next = current_lines();
        if next != self.lines {
            self.lines = next;
            self.changed = true;
        }
    }

    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
    ) {
        if !visible_flag().load(Ordering::Relaxed) || self.lines.is_empty() || self.failed {
            return;
        }
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let sc = scale(height);
        if self.buffers.as_ref().is_none_or(|b| (b.format, b.scale) != (format, sc)) {
            std::mem::forget(self.buffers.take());
            self.buffers = Buffers::new(host, format, sc);
            self.failed = self.buffers.is_none();
            self.changed = true;
        }
        let Some(buffers) = &mut self.buffers else { return };
        if std::mem::take(&mut self.changed) {
            buffers.write(&self.lines);
        }
        let (w, h) = box_size(COLUMNS, LINES, sc);
        let list = &list.list;
        // SAFETY: open present command list; `back` is in COPY_DEST; dimensions clamped.
        unsafe {
            if std::mem::take(&mut buffers.fresh) {
                if buffers.card_is_src {
                    list.ResourceBarrier(&[transition(
                        &buffers.card,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
                list.CopyResource(&buffers.card, &buffers.uploads[buffers.turn].0);
                list.ResourceBarrier(&[transition(
                    &buffers.card,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                buffers.card_is_src = true;
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffers.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: w,
                            Height: h,
                            Depth: 1,
                            RowPitch: buffers.pitch,
                        },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: w.min(width),
                bottom: h.min(height),
                back: 1,
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&part));
        }
    }
}
