//! evercold-freecam: injectable free camera for the FFXIV Evercold benchmark.
//!
//! The benchmark is 100% cutscene, and cutscenes never call
//! `Camera::SetCameraLookAt` (verified: 0 calls). They drive the scene camera
//! directly, so we hook the render layer instead:
//!
//!   RenderCamera::LoadMatrix(RenderCamera*, Matrix4x4* view_matrix)
//!
//! and substitute our own view matrix for the active game camera only.
//! This is the same idea Ktisis' work camera uses (scene/render camera level),
//! which is why it works for cutscenes too.

#![allow(non_snake_case, non_upper_case_globals, static_mut_refs)]

mod overlay;
mod proxy;
mod win;

use std::ffi::c_void;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use win::*;

/// `call RenderCamera::LoadMatrix` inside the scene camera update path.
const LOADMATRIX_CALL_SIG: &str = "E8 ?? ?? ?? ?? 48 8B 17 48 8D 4D E0";
/// `call CameraManager::GetActiveCamera` (member function, rcx = manager)
const GETCAM_SIG: &str = "E8 ?? ?? ?? ?? 45 32 FF 40 32 FF";
/// `lea rcx, [rip+X]` right before a call to GetActiveCamera -> X = static CameraManager.
/// (8.0 keeps CameraManager as a standalone global object, not inside Control.)
const PROLOGUE_LEN: usize = 13; // 48 89 5C 24 .. / 57 / 48 81 EC ....
const OFF_SCENE_CAM_RENDER: usize = 0xF0;
const OFF_RC_PROJ: usize = 0x1A0; // ProjectionMatrix
const OFF_RC_FOV: usize = 0x1E8;
const OFF_FW_DELTA: usize = 0x16C0;
const OFF_FW_REAL_DELTA: usize = 0x16C4;
const OFF_FW_DELTA_OVERRIDE: usize = 0x16C8;
const OFF_FW_DELTA_FACTOR: usize = 0x16CC;
const OFF_FW_GAME_SPEED: usize = 0x17B8;
const OFF_FW_PAUSE_COUNTER: usize = 0x17D0;
const FRAMEWORK_SIG: &str = "48 8B 1D ?? ?? ?? ?? 8B 7C 24";
const SOUNDMANAGER_SIG: &str = "48 89 35 ?? ?? ?? ?? 48 83 C4 20";
const OFF_SM_MASTER_VOLUME: usize = 0x34; // CameraBase.SceneCamera(0x10) + SceneCamera.RenderCamera(0xE0)

type LoadMatrixFn = unsafe extern "system" fn(*mut u8, *mut f32) -> *mut u8;

#[derive(Clone, Copy)]
struct CamState {
    enabled: bool,
    pos: [f32; 3],
    interp: [f32; 3],
    yaw: f32,
    pitch: f32,
    speed: f32,
    pos_ready: bool,
    zoom: f32,          // 1.0 = engine projection, >1 = narrower fov (zoom in)
    base_m11: f32,
    base_m22: f32,
    base_fov: f32,
    zoom_captured: bool,
    fov_mode: u8,       // 0=probing, 1=engine recomputes from fov, 2=scale projection
    probe_written: bool,
    paused: bool,
    shift_active: bool,
    freeze_delta: f32,
}

static STATE: Mutex<CamState> = Mutex::new(CamState {
    enabled: false,
    pos: [0.0; 3],
    interp: [0.0; 3],
    yaw: 0.0,
    pitch: 0.0,
    speed: 12.0,
    pos_ready: false,
    zoom: 1.0,
    base_m11: 0.0,
    base_m22: 0.0,
    base_fov: 0.0,
    zoom_captured: false,
    fov_mode: 0,
    probe_written: false,
    paused: false,
    shift_active: false,
    freeze_delta: 0.000001,
});

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);
static SELF_HMODULE: AtomicUsize = AtomicUsize::new(0);
static TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_RENDER_CAM: AtomicUsize = AtomicUsize::new(0);
static CAMERA_MANAGER: AtomicUsize = AtomicUsize::new(0);
static GETCAM_ADDR: AtomicUsize = AtomicUsize::new(0);
static HOOKED: AtomicBool = AtomicBool::new(false);
static CALLS: AtomicU64 = AtomicU64::new(0);
static MATCHED: AtomicU64 = AtomicU64::new(0);
static MAIN_CAM: AtomicUsize = AtomicUsize::new(0);
static FRAMEWORK: AtomicUsize = AtomicUsize::new(0);
static SOUND_MANAGER: AtomicUsize = AtomicUsize::new(0);
static SND_MASTER_ORIG: Mutex<Option<f32>> = Mutex::new(None);
static SND_MUTED_ORIG: Mutex<Option<[u8; 21]>> = Mutex::new(None);
static SND_VOL_ORIG: Mutex<Option<[f32; 21]>> = Mutex::new(None);
static GAME_HWND: AtomicUsize = AtomicUsize::new(0);
static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
pub(crate) static RAW_STATE: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
pub(crate) static HOOK_STATE: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
pub(crate) static RAW_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static RAW_OK: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_raw_key(vk: u32, down: bool) {
    if (vk as usize) < 256 {
        RAW_STATE[vk as usize].store(down, Ordering::Relaxed);
        RAW_HITS.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) unsafe fn handle_raw_input(lparam: isize) {
    let mut buf = [0u8; 128];
    let mut size = buf.len() as u32;
    let got = GetRawInputData(
        lparam as Handle,
        RID_INPUT,
        buf.as_mut_ptr() as *mut c_void,
        &mut size,
        std::mem::size_of::<RawInputHeader>() as u32,
    );
    if got == u32::MAX || got == 0 || size < 32 {
        return;
    }
    let ty = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]);
    if ty != RIM_TYPEKEYBOARD {
        return;
    }
    let flags = u16::from_ne_bytes([buf[26], buf[27]]);
    let vk = u16::from_ne_bytes([buf[30], buf[31]]);
    set_raw_key(vk as u32, flags & 1 == 0);
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    if code >= 0 && lparam != 0 {
        let kb = lparam as *const KbdLlHookStruct;
        let vk = (*kb).vk_code as usize;
        if vk < 256 {
            let down = wparam == WM_KEYDOWN || wparam == WM_SYSKEYDOWN;
            HOOK_STATE[vk].store(down, Ordering::Relaxed);
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
}

unsafe extern "system" fn input_thread(_: *mut c_void) -> u32 {
    let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), std::ptr::null_mut(), 0);
    if hook.is_null() {
        log("warning: keyboard hook install failed, falling back to GetAsyncKeyState");
        return 0;
    }
    HOOK_ACTIVE.store(true, Ordering::SeqCst);
    log(&format!("keyboard hook installed: {:#x}", hook as usize));
    let mut msg: MsgBuf = std::mem::zeroed();
    loop {
        // low level hooks are dispatched from this thread's message pump
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 1) != 0 {}
        Sleep(1);
    }
}
static SND_DIAG: AtomicUsize = AtomicUsize::new(0);
static MOUSE_ACC_X: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static MOUSE_ACC_Y: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
static LAST_FRAME: Mutex<Option<Instant>> = Mutex::new(None);
static SHOW_OVERLAY: AtomicBool = AtomicBool::new(true);
#[derive(Clone, Copy)]
struct SeenEntry {
    ptr: usize,
    count: u64,
    last: u64,
}
static SEEN: Mutex<Vec<SeenEntry>> = Mutex::new(Vec::new());

pub(crate) fn log(msg: &str) {
    let mut g = LOG.lock().unwrap();
    if let Some(f) = g.as_mut() {
        let _ = writeln!(f, "[{}] {}", now_secs(), msg);
        let _ = f.flush();
    }
}

fn now_secs() -> f64 {
    unsafe { GetTickCount64() as f64 / 1000.0 }
}

unsafe fn module_file_name(h: Handle) -> String {
    let mut buf = [0u16; 1024];
    let n = GetModuleFileNameW(h, buf.as_mut_ptr(), buf.len() as u32);
    String::from_utf16_lossy(&buf[..n as usize])
}

unsafe fn open_log() {
    let dll_path = module_file_name(SELF_HMODULE.load(Ordering::SeqCst) as Handle);
    let mut candidates: Vec<String> = Vec::new();
    if let Some(i) = dll_path.rfind('\\') {
        candidates.push(format!("{}freecam.log", &dll_path[..i + 1]));
    }
    if let Ok(tmp) = std::env::var("TEMP") {
        candidates.push(format!("{tmp}\\evercold-freecam.log"));
    }
    for path in candidates {
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            *LOG.lock().unwrap() = Some(f);
            log(&format!("log opened: {path}"));
            return;
        }
    }
}

fn parse_pattern(s: &str) -> Vec<Option<u8>> {
    s.split_whitespace()
        .map(|t| {
            if t == "??" || t == "?" {
                None
            } else {
                u8::from_str_radix(t, 16).ok()
            }
        })
        .collect()
}

fn find_sig(hay: &[u8], pat: &[Option<u8>]) -> Option<usize> {
    let (anchor_idx, anchor) = pat.iter().enumerate().find_map(|(i, p)| p.map(|b| (i, b)))?;
    let mut pos = 0usize;
    let end = hay.len().checked_sub(pat.len())?;
    while pos <= end {
        let found = hay[pos + anchor_idx..=end + anchor_idx]
            .iter()
            .position(|&b| b == anchor)?;
        let start = pos + found - anchor_idx;
        let mut ok = true;
        for (j, p) in pat.iter().enumerate() {
            if let Some(b) = p {
                if hay[start + j] != *b {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            return Some(start);
        }
        pos = start - anchor_idx + 1;
    }
    None
}

unsafe fn pe_image_size(base: *const u8) -> usize {
    let e_lfanew = *(base.add(0x3C) as *const u32) as usize;
    let opt = base.add(e_lfanew + 4 + 20);
    *(opt.add(56) as *const u32) as usize
}

unsafe fn module() -> Option<(*const u8, usize)> {
    let h = GetModuleHandleW(to_wide("ffxiv_dx11.exe").as_ptr());
    if h.is_null() {
        return None;
    }
    let base = h as *const u8;
    Some((base, pe_image_size(base)))
}

/// Resolve a `call rel32` at `p` to its target address.
unsafe fn call_target(p: *const u8) -> usize {
    (p as usize)
        .wrapping_add(5)
        .wrapping_add(*(p.add(1) as *const i32) as isize as usize)
}

unsafe fn write_abs_jmp(p: *mut u8, dest: usize) {
    *p = 0x48;
    *p.add(1) = 0xB8;
    *(p.add(2) as *mut u64) = dest as u64;
    *p.add(10) = 0xFF;
    *p.add(11) = 0xE0;
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn calc_view(st: &CamState) -> [f32; 16] {
    let (sy, cy) = (st.yaw.sin(), st.yaw.cos());
    let (sp, cp) = (st.pitch.sin(), st.pitch.cos());
    let f = [sy * cp, sp, cy * cp];
    let up = [0.0f32, 1.0, 0.0];
    let mut s = [
        up[1] * f[2] - up[2] * f[1],
        up[2] * f[0] - up[0] * f[2],
        up[0] * f[1] - up[1] * f[0],
    ];
    let sl = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt().max(1e-6);
    s = [s[0] / sl, s[1] / sl, s[2] / sl];
    let u = [
        f[1] * s[2] - f[2] * s[1],
        f[2] * s[0] - f[0] * s[2],
        f[0] * s[1] - f[1] * s[0],
    ];
    let p = [-dot(st.interp, s), -dot(st.interp, u), -dot(st.interp, f)];
    [
        s[0], u[0], f[0], 0.0,
        s[1], u[1], f[1], 0.0,
        s[2], u[2], f[2], 0.0,
        p[0], p[1], p[2], 1.0,
    ]
}

unsafe fn init_from_matrix(m: &[f32; 16], st: &mut CamState) {
    let s = [m[0], m[4], m[8]];
    let u = [m[1], m[5], m[9]];
    let f = [m[2], m[6], m[10]];
    let p = [m[12], m[13], m[14]];
    st.pos = [
        -(p[0] * s[0] + p[1] * u[0] + p[2] * f[0]),
        -(p[0] * s[1] + p[1] * u[1] + p[2] * f[1]),
        -(p[0] * s[2] + p[1] * u[2] + p[2] * f[2]),
    ];
    st.yaw = f[0].atan2(f[2]);
    st.pitch = f[1].asin();
    st.interp = st.pos;
    st.pos_ready = true;
    log(&format!(
        "init from view matrix: pos={:?} yaw={:.3} pitch={:.3}",
        st.pos, st.yaw, st.pitch
    ));
}

unsafe extern "system" fn hk_load_matrix(camera: *mut u8, matrix: *mut f32) -> *mut u8 {
    let calls = CALLS.fetch_add(1, Ordering::Relaxed);
    let tramp = TRAMPOLINE.load(Ordering::SeqCst);
    let orig: LoadMatrixFn = std::mem::transmute(tramp);
    let active = !camera.is_null() && camera as usize == MAIN_CAM.load(Ordering::SeqCst);

    if !camera.is_null() {
        let now_ms = GetTickCount64();
        let mut seen = SEEN.lock().unwrap();
        if let Some(e) = seen.iter_mut().find(|e| e.ptr == camera as usize) {
            e.count += 1;
            e.last = now_ms;
        } else if seen.len() < 16 {
            seen.push(SeenEntry { ptr: camera as usize, count: 1, last: now_ms });
        } else if let Some(e) = seen.iter_mut().min_by_key(|e| e.last) {
            *e = SeenEntry { ptr: camera as usize, count: 1, last: now_ms };
        }
    }

    if active && !matrix.is_null() {
        let mut st = *STATE.lock().unwrap();
        if st.enabled {
            MATCHED.fetch_add(1, Ordering::Relaxed);
            if !st.pos_ready {
                let src = std::slice::from_raw_parts(matrix, 16);
                let mut m = [0f32; 16];
                m.copy_from_slice(src);
                init_from_matrix(&m, &mut st);
                *STATE.lock().unwrap() = st;
            }
            if st.pos_ready {
                frame_update(&mut st);
                // FOV / zoom: adaptively pick "write engine fov" vs "scale projection".
                let proj = camera.add(OFF_RC_PROJ);
                let proj_m22 = proj.add(5 * 4) as *mut f32;
                if (st.zoom - 1.0).abs() > 0.001 {
                    let mut changed = false;
                    if !st.zoom_captured {
                        st.base_m11 = read_f32_at(proj);
                        st.base_m22 = read_f32_at(proj_m22 as *const u8);
                        st.base_fov = read_f32_at(camera.add(OFF_RC_FOV)).max(0.02);
                        st.zoom_captured = true;
                        st.fov_mode = 0;
                        st.probe_written = false;
                        changed = true;
                        log(&format!(
                            "zoom baseline: fov={:.4} m11={} m22={}",
                            st.base_fov, st.base_m11, st.base_m22
                        ));
                    }
                    let want_fov = (st.base_fov / st.zoom).clamp(0.02, 3.0);
                    let fov_ptr = camera.add(OFF_RC_FOV) as *mut f32;
                    let fov2_ptr = camera.add(OFF_RC_FOV + 4) as *mut f32;
                    match st.fov_mode {
                        0 => {
                            if !st.probe_written {
                                *fov_ptr = want_fov;
                                *fov2_ptr = want_fov;
                                st.probe_written = true;
                                changed = true;
                            } else {
                                let m22 = read_f32_at(proj_m22 as *const u8);
                                let expect = 1.0 / (want_fov * 0.5).tan();
                                if ((m22 - expect) / expect).abs() < 0.05 {
                                    st.fov_mode = 1;
                                    log("fov mode: engine recomputes projection from fov");
                                } else {
                                    st.fov_mode = 2;
                                    *fov_ptr = st.base_fov;
                                    *fov2_ptr = st.base_fov;
                                    log("fov mode: scale projection matrix");
                                }
                                changed = true;
                            }
                        }
                        1 => {
                            *fov_ptr = want_fov;
                            *fov2_ptr = want_fov;
                        }
                        _ => {
                            *(proj as *mut f32) = st.base_m11 * st.zoom;
                            *proj_m22 = st.base_m22 * st.zoom;
                            if MATCHED.load(Ordering::Relaxed) % 600 == 0 {
                                log(&format!(
                                    "proj: m11={:.4} m22={:.4} zoom={:.3} expect_m22={:.4}",
                                    read_f32_at(proj),
                                    read_f32_at(proj_m22 as *const u8),
                                    st.zoom,
                                    st.base_m22 * st.zoom
                                ));
                            }
                        }
                    }
                    if changed {
                        *STATE.lock().unwrap() = st;
                    }
                }

                let mut m = calc_view(&st);
                let origin = camera.add(0x90) as *mut f32;
                *origin = st.pos[0];
                *origin.add(1) = st.pos[1];
                *origin.add(2) = st.pos[2];
                // persist the per-frame movement/zoom back into shared state
                *STATE.lock().unwrap() = st;
                return orig(camera, m.as_mut_ptr());
            }
        }
    }

    if calls % 600 == 0 {
        log(&format!(
            "LoadMatrix calls={calls} matched={} main_cam={:#x} active={active}",
            MATCHED.load(Ordering::Relaxed),
            MAIN_CAM.load(Ordering::SeqCst)
        ));
    }
    orig(camera, matrix)
}

unsafe fn read_f32_at(p: *const u8) -> f32 {
    *(p as *const f32)
}

/// Pick the real screen camera among all RenderCameras that LoadMatrix sees.
unsafe fn pick_main_camera() {
    let screen_w = GetSystemMetrics(SM_CXSCREEN).max(1) as f32;
    let screen_h = GetSystemMetrics(SM_CYSCREEN).max(1) as f32;
    let target_aspect = screen_w / screen_h;

    let now_ms = GetTickCount64();
    let seen = SEEN.lock().unwrap().clone();
    {
        // drop entries that have not been used for a while (freed by scene changes)
        let mut s = SEEN.lock().unwrap();
        s.retain(|e| now_ms.saturating_sub(e.last) < 10_000);
    }

    let mut desc = String::new();
    let mut best_main: (usize, u64) = (0, 0);
    let mut best_any: (usize, u64) = (0, 0);
    for e in seen.iter().copied() {
        // Only touch cameras that were used within the last 500ms: their memory is
        // guaranteed live, old (freed) scene cameras are never dereferenced.
        if now_ms.saturating_sub(e.last) > 500 {
            continue;
        }
        let p = e.ptr as *const u8;
        let ortho = p.add(0x200).read();
        let aspect = read_f32_at(p.add(0x1F0));
        let fov = read_f32_at(p.add(0x1E8));
        desc.push_str(&format!(
            "\n  cam={:#x} n={} age={}ms ortho={} aspect={aspect:.3} fov={fov:.3}",
            e.ptr,
            e.count,
            now_ms.saturating_sub(e.last),
            ortho
        ));
        if ortho == 0 {
            if e.count > best_any.1 {
                best_any = (e.ptr, e.count);
            }
            if (aspect - target_aspect).abs() < 0.2 && e.count > best_main.1 {
                best_main = (e.ptr, e.count);
            }
        }
    }
    let pick = if best_main.1 > 0 { best_main } else { best_any };
    if pick.0 != 0 {
        let prev = MAIN_CAM.swap(pick.0, Ordering::SeqCst);
        if prev != pick.0 {
            let mut st = STATE.lock().unwrap();
            if st.enabled && st.pos_ready {
                st.pos_ready = false;
            }
            drop(st);
            log(&format!(
                "main camera selected: {:#x} (prev {prev:#x}, screen_aspect={target_aspect:.3}){desc}",
                pick.0
            ));
        }
    } else if !desc.is_empty() {
        log(&format!("no live non-ortho camera yet{desc}"));
    }
}

unsafe fn install_inline_hook(target: usize, detour: usize) -> Result<usize, String> {
    if target == 0 {
        return Err("null target".into());
    }
    let p = target as *const u8;
    // sanity-check the expected prologue so we don't patch something random
    let b = std::slice::from_raw_parts(p, PROLOGUE_LEN);
    let ok = b[0] == 0x48
        && b[1] == 0x89
        && b[2] == 0x5C
        && b[3] == 0x24
        && b[5] == 0x57
        && b[6] == 0x48
        && b[7] == 0x81
        && b[8] == 0xEC;
    if !ok {
        return Err(format!(
            "unexpected prologue at {target:#x}: {}",
            b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
        ));
    }

    let tramp = VirtualAlloc(
        std::ptr::null_mut(),
        64,
        MEM_COMMIT | MEM_RESERVE,
        PAGE_EXECUTE_READWRITE,
    );
    if tramp.is_null() {
        return Err("VirtualAlloc failed".into());
    }
    std::ptr::copy_nonoverlapping(p, tramp as *mut u8, PROLOGUE_LEN);
    write_abs_jmp((tramp as *mut u8).add(PROLOGUE_LEN), target + PROLOGUE_LEN);

    let mut old = 0u32;
    if VirtualProtect(target as *mut c_void, PROLOGUE_LEN, PAGE_EXECUTE_READWRITE, &mut old) == 0 {
        return Err("VirtualProtect failed".into());
    }
    let tp = target as *mut u8;
    write_abs_jmp(tp, detour);
    *tp.add(12) = 0x90;
    VirtualProtect(target as *mut c_void, PROLOGUE_LEN, old, &mut old);
    FlushInstructionCache(GetCurrentProcess(), target as *const c_void, PROLOGUE_LEN);

    Ok(tramp as usize)
}

/// Locate the static CameraManager object (8.0) and the GetActiveCamera function.
unsafe fn find_camera_manager(base: *const u8, hay: &[u8]) -> Option<(usize, usize)> {
    let hit = find_sig(hay, &parse_pattern(GETCAM_SIG))?;
    let getcam = call_target(base.add(hit));
    let mut i = 0usize;
    while i + 12 <= hay.len() {
        if hay[i] == 0x48 && hay[i + 1] == 0x8D && hay[i + 2] == 0x0D && hay[i + 7] == 0xE8 {
            if call_target(base.add(i + 7)) == getcam {
                let disp = *(base.add(i + 3) as *const i32) as isize;
                let g = base.offset(i as isize + 7 + disp) as usize;
                return Some((g, getcam));
            }
        }
        i += 1;
    }
    None
}

unsafe fn find_framework() -> Option<*mut u8> {
    let (base, size) = module()?;
    let hay = std::slice::from_raw_parts(base, size);
    let hit = find_sig(hay, &parse_pattern(FRAMEWORK_SIG))?;
    let disp = *(base.add(hit + 3) as *const i32) as isize;
    let g = base.offset(hit as isize + 7 + disp);
    let fw = *(g as *const *mut u8);
    if fw.is_null() {
        None
    } else {
        Some(fw)
    }
}

unsafe fn find_sound_manager() -> Option<*mut u8> {
    let (base, size) = module()?;
    let hay = std::slice::from_raw_parts(base, size);
    let hit = find_sig(hay, &parse_pattern(SOUNDMANAGER_SIG))?;
    let disp = *(base.add(hit + 3) as *const i32) as isize;
    let g = base.offset(hit as isize + 7 + disp);
    let sm = *(g as *const *mut u8);
    if sm.is_null() {
        None
    } else {
        Some(sm)
    }
}

unsafe fn is_readable2(addr: usize, len: usize) -> bool {
    let mut mbi: MemoryBasicInformation = std::mem::zeroed();
    if addr == 0 {
        return false;
    }
    if VirtualQuery(addr as *const c_void, &mut mbi, std::mem::size_of::<MemoryBasicInformation>()) == 0 {
        return false;
    }
    let prot = mbi.protect & 0xff;
    matches!(prot, 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80)
        && addr + len <= mbi.base_address as usize + mbi.region_size
}

const OFF_SM_BUS_MUTED: usize = 0x1E0; // FixedSizeArray21<bool>
const OFF_SM_VOLUME: usize = 0x3C; // FixedSizeArray21<float>

unsafe fn apply_mute(paused: bool) {
    let sm = SOUND_MANAGER.load(Ordering::SeqCst) as *mut u8;
    if sm.is_null() || !is_readable2(sm as usize + OFF_SM_MASTER_VOLUME, 4) {
        return;
    }
    let master = sm.add(OFF_SM_MASTER_VOLUME) as *mut f32;
    if paused {
        let mut g = SND_MASTER_ORIG.lock().unwrap();
        if g.is_none() {
            *g = Some(*master);
        }
        drop(g);
        *master = 0.0;
    } else if let Some(v) = SND_MASTER_ORIG.lock().unwrap().take() {
        *master = v;
    }
}

static ORIG_WNDPROC: AtomicUsize = AtomicUsize::new(0);
const GWLP_WNDPROC: i32 = -4;
const WM_MOUSEWHEEL: u32 = 0x020A;

unsafe extern "system" fn game_wnd_proc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    if msg == WM_MOUSEWHEEL {
        let delta = ((wparam as i64 >> 16) as i16) as f32 / 120.0;
        if delta != 0.0 {
            let mut st = STATE.lock().unwrap();
            if st.enabled {
                st.speed = (st.speed * (1.0 + 0.15 * delta)).clamp(1.0, 400.0);
            }
            drop(st);
        }
    }
    let orig = ORIG_WNDPROC.load(Ordering::SeqCst);
    if orig != 0 {
        let f: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize =
            std::mem::transmute(orig);
        f(hwnd, msg, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

unsafe fn install_wnd_proc(hwnd: Hwnd) {
    if hwnd.is_null() {
        return;
    }
    let cur = GetWindowLongPtrW(hwnd, GWLP_WNDPROC) as usize;
    if cur == 0 || cur == game_wnd_proc as *const () as usize {
        return;
    }
    ORIG_WNDPROC.store(cur, Ordering::SeqCst);
    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, game_wnd_proc as *const () as isize);
    log(&format!("window proc hooked: hwnd={:#x} orig={cur:#x}", hwnd as usize));
}

unsafe extern "system" fn enum_proc(h: Hwnd, l: isize) -> Bool {
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, &mut pid);
    if pid == GetCurrentProcessId() && IsWindowVisible(h) != 0 {
        let mut r = Rect::default();
        if GetWindowRect(h, &mut r) != 0 && r.right - r.left > 320 && r.bottom - r.top > 200 {
            *(l as *mut usize) = h as usize;
            return 0;
        }
    }
    1
}

unsafe fn refresh_game_hwnd() {
    let mut out = 0usize;
    EnumWindows(enum_proc, &mut out as *mut usize as isize);
    if out != 0 {
        let prev = GAME_HWND.swap(out, Ordering::SeqCst);
        if prev != out || ORIG_WNDPROC.load(Ordering::SeqCst) == 0 {
            install_wnd_proc(out as Hwnd);
        }
    }
}

unsafe fn refresh_active_render_cam() -> Result<(), String> {
    let getcam = GETCAM_ADDR.load(Ordering::SeqCst);
    let cm = CAMERA_MANAGER.load(Ordering::SeqCst);
    if getcam == 0 || cm == 0 {
        return Err("camera manager not resolved".into());
    }
    let f: unsafe extern "system" fn(*mut u8) -> *mut u8 = std::mem::transmute(getcam);
    let cam = f(cm as *mut u8);
    if cam.is_null() {
        return Err("GetActiveCamera returned null".into());
    }
    let rc = *(cam.add(OFF_SCENE_CAM_RENDER) as *const *mut u8);
    if rc.is_null() {
        return Err("active camera has no RenderCamera".into());
    }
    ACTIVE_RENDER_CAM.store(rc as usize, Ordering::SeqCst);
    Ok(())
}

unsafe fn install_once() -> Result<(), String> {
    let (base, size) = module().ok_or("module not loaded")?;
    let hay = std::slice::from_raw_parts(base, size);

    let hit = find_sig(hay, &parse_pattern(LOADMATRIX_CALL_SIG))
        .ok_or("LoadMatrix call signature not found")?;
    let target = call_target(base.add(hit));

    if let Some((g, getcam)) = find_camera_manager(base, hay) {
        CAMERA_MANAGER.store(g, Ordering::SeqCst);
        GETCAM_ADDR.store(getcam, Ordering::SeqCst);
        log(&format!("CameraManager={g:#x} GetActiveCamera={getcam:#x}"));
    } else {
        log("warning: CameraManager global not resolved (freecam will not match)");
    }

    if let Some(sm) = find_sound_manager() {
        SOUND_MANAGER.store(sm as usize, Ordering::SeqCst);
        log(&format!("SoundManager={:#x}", sm as usize));
    } else {
        log("warning: SoundManager not resolved (pause will not mute)");
    }

    if let Some(fw) = find_framework() {
        FRAMEWORK.store(fw as usize, Ordering::SeqCst);
        log(&format!("Framework={:#x}", fw as usize));
    } else {
        log("warning: Framework not resolved (pause unavailable)");
    }

    let tramp = install_inline_hook(target, hk_load_matrix as *const () as usize)?;
    TRAMPOLINE.store(tramp, Ordering::SeqCst);
    HOOKED.store(true, Ordering::SeqCst);
    log(&format!(
        "HOOKED RenderCamera::LoadMatrix target={target:#x} tramp={tramp:#x}"
    ));
    Ok(())
}

fn poll_key(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 }
}

fn key_parts(vk: i32) -> (bool, bool, bool) {
    let p = poll_key(vk);
    (false, false, p)
}

fn key(vk: i32) -> bool {
    poll_key(vk)
}

fn key_pressed(vk: i32) -> bool {
    unsafe { GetAsyncKeyState(vk) as u16 & 1 != 0 }
}

/// Runs inside the render thread (every LoadMatrix for the main camera), so
/// movement is synced to actual frames instead of our 1ms polling thread.
unsafe fn frame_update(st: &mut CamState) {
    let now = Instant::now();
    let dt = {
        let mut last = LAST_FRAME.lock().unwrap();
        let dt = match *last {
            Some(t) => (now - t).as_secs_f32(),
            None => {
                // first call ever: start the clock, nothing to advance yet
                *last = Some(now);
                return;
            }
        };
        // same render frame calls LoadMatrix several times; only advance once
        if dt < 0.002 {
            return;
        }
        *last = Some(now);
        dt.clamp(0.0, 0.1)
    };

    // mouse delta accumulated by the polling thread
    let dx = MOUSE_ACC_X.swap(0, Ordering::Relaxed) as f32;
    let dy = MOUSE_ACC_Y.swap(0, Ordering::Relaxed) as f32;
    if dx != 0.0 || dy != 0.0 {
        st.yaw -= dx * 0.004;
        st.pitch += dy * 0.004;
        let lim = 1.54;
        st.pitch = st.pitch.clamp(-lim, lim);
    }

    // zoom
    if key(VK_Z) {
        st.zoom = (st.zoom * (1.0 + dt * 2.0)).min(12.0);
    }
    if key(VK_X) {
        st.zoom = (st.zoom / (1.0 + dt * 2.0)).max(0.4);
    }

    let mut move_f = 0.0f32;
    let mut move_s = 0.0f32;
    let mut move_y = 0.0f32;
    if key(VK_W) {
        move_f -= 1.0;
    }
    if key(VK_S) {
        move_f += 1.0;
    }
    if key(VK_D) {
        move_s += 1.0;
    }
    if key(VK_A) {
        move_s -= 1.0;
    }
    if key(VK_SPACE) {
        move_y += 1.0;
    }
    if key(VK_CONTROL) {
        move_y -= 1.0;
    }
    // smooth the camera position a little (Ktisis-style lerp)
    let a = 1.0 - 0.5f32.powf(dt * 50.0);
    for i in 0..3 {
        st.interp[i] += (st.pos[i] - st.interp[i]) * a;
    }
    if move_f == 0.0 && move_s == 0.0 && move_y == 0.0 {
        return;
    }

    let shift = key(VK_LSHIFT) || key(VK_RSHIFT) || key(VK_SHIFT);
    st.shift_active = shift;
    let spd = st.speed * if shift { 4.0 } else { 1.0 };
    let f = [
        st.yaw.sin() * st.pitch.cos(),
        st.pitch.sin(),
        st.yaw.cos() * st.pitch.cos(),
    ];
    let r = [st.yaw.cos(), 0.0, -st.yaw.sin()];
    let step = spd * dt;
    for i in 0..3 {
        st.pos[i] += (f[i] * move_f + r[i] * move_s) * step;
    }
    st.pos[1] += move_y * step * 0.5; // vertical felt ~2x faster; match horizontal pace
}

unsafe fn apply_pause_frame(fw: *mut u8, paused: bool) {
    if fw.is_null() {
        return;
    }
    *(fw.add(OFF_FW_DELTA_OVERRIDE) as *mut f32) = if paused { 0.000001f32 } else { 0.0f32 };
    *(fw.add(OFF_FW_PAUSE_COUNTER) as *mut i32) = if paused { 1 } else { 0 };
}

unsafe fn set_paused(st: &mut CamState, paused: bool) {
    st.paused = paused;
    let fw = FRAMEWORK.load(Ordering::SeqCst) as *mut u8;
    if fw.is_null() {
        st.paused = false;
        return;
    }
    apply_pause_frame(fw, paused);
    let r = |off: usize| read_f32_at(fw.add(off));
    log(&format!(
        "pause={paused} fw={:#x} dt={:.6} real={:.6} override={:.6} factor={:.6} speed={:.3} pc={}",
        fw as usize, r(OFF_FW_DELTA), r(OFF_FW_REAL_DELTA), r(OFF_FW_DELTA_OVERRIDE),
        r(OFF_FW_DELTA_FACTOR), r(OFF_FW_GAME_SPEED),
        *(fw.add(OFF_FW_PAUSE_COUNTER) as *const i32)
    ));
}


unsafe extern "system" fn overlay_thread(_: *mut c_void) -> u32 {
    let mut last_draw = Instant::now();
    loop {
        // pump often so WM_INPUT (raw keyboard) is processed with low latency
        overlay::pump();
        Sleep(4);
        if last_draw.elapsed().as_millis() < 250 {
            continue;
        }
        last_draw = Instant::now();
        let st = *STATE.lock().unwrap();
        let lines = vec![
            "Evercold Freecam   [F1] overlay   [HOME] on/off".to_string(),
            format!(
                "freecam {} | pause {} | zoom {:.2} [Z/X,R] {} | speed {:.1} [wheel]{}",
                if st.enabled { "ON " } else { "OFF" },
                if st.paused { "ON " } else { "OFF" },
                st.zoom,
                match st.fov_mode {
                    0 => "probe",
                    1 => "engine-fov",
                    _ => "proj-scale",
                },
                st.speed,
                if st.shift_active { " x4" } else { "" }
            ),
            format!(
                "keys W:{} A:{} S:{} D:{} Spc:{} Ctl:{} Shift:{}",
                if key(VK_W) { 1 } else { 0 },
                if key(VK_A) { 1 } else { 0 },
                if key(VK_S) { 1 } else { 0 },
                if key(VK_D) { 1 } else { 0 },
                if key(VK_SPACE) { 1 } else { 0 },
                if key(VK_CONTROL) { 1 } else { 0 },
                if key(VK_LSHIFT) || key(VK_RSHIFT) || key(VK_SHIFT) { 1 } else { 0 }
            ),
            format!(
                "pos {:.1}, {:.1}, {:.1}   yaw {:.3}   pitch {:.3}",
                st.pos[0], st.pos[1], st.pos[2], st.yaw, st.pitch
            ),
        ];
        drop(st);
        overlay::update(&lines, SHOW_OVERLAY.load(Ordering::Relaxed));
    }
}

unsafe extern "system" fn init_thread(_: *mut c_void) -> u32 {
    open_log();
    log("init thread started");
    let mut last_frame = Instant::now();
    let mut last_hook_try = Instant::now();
    let mut last_refresh = Instant::now();
    let mut last_pause_diag = Instant::now();
    let mut last_overlay = Instant::now();
    let mut prev_p = false;
    let mut prev_f1 = false;
    let mut prev_rbtn = false;

    loop {
        let now = Instant::now();
        let dt = (now - last_frame).as_secs_f32().min(0.05);
        last_frame = now;

        if !HOOKED.load(Ordering::SeqCst) && last_hook_try.elapsed().as_secs_f32() > 0.5 {
            last_hook_try = now;
            if let Err(e) = install_once() {
                log(&format!("install failed: {e}"));
            }
        }

        if GAME_HWND.load(Ordering::SeqCst) == 0 || last_refresh.elapsed().as_secs_f32() > 2.0 {
            refresh_game_hwnd();
        }

        if HOOKED.load(Ordering::SeqCst) && last_refresh.elapsed().as_secs_f32() > 2.0 {
            last_refresh = now;
            pick_main_camera();
        }

        if key_pressed(VK_HOME) {
            let mut st = STATE.lock().unwrap();
            if !st.enabled {
                st.enabled = true;
                st.pos_ready = false;
                log("freecam ON");
                set_paused(&mut st, true);
            } else {
                st.enabled = false;
                st.pos_ready = false;
                st.zoom = 1.0;
                st.zoom_captured = false;
                set_paused(&mut st, false);
                log(&format!(
                    "freecam OFF (last pos={:?} yaw={:.3} pitch={:.3})",
                    st.pos, st.yaw, st.pitch
                ));
            }
        }

        // accumulate mouse deltas here (1ms) so the render thread gets smooth input.
        // On the first frame after RMB goes down, only recenter - never apply the
        // distance from wherever the cursor happened to be (that made the view snap).
        let rbtn = key(VK_RBUTTON);
        let cx = GetSystemMetrics(SM_CXSCREEN) / 2;
        let cy = GetSystemMetrics(SM_CYSCREEN) / 2;
        if rbtn {
            if !prev_rbtn {
                SetCursorPos(cx, cy);
            } else {
                let mut p = Point::default();
                if GetCursorPos(&mut p) != 0 {
                    let dx = p.x - cx;
                    let dy = p.y - cy;
                    if dx != 0 || dy != 0 {
                        SetCursorPos(cx, cy);
                        MOUSE_ACC_X.fetch_add(dx, Ordering::Relaxed);
                        MOUSE_ACC_Y.fetch_add(dy, Ordering::Relaxed);
                    }
                }
            }
        }
        prev_rbtn = rbtn;
        if key_pressed(VK_R) {
            let mut st = STATE.lock().unwrap();
            st.zoom = 1.0;
            st.zoom_captured = false;
            log("zoom reset");
        }

        // Pause: P (edge detected from key-down state, GetAsyncKeyState bit0 is flaky)
        let p_down = key(VK_P);
        if p_down && !prev_p {
            let mut st = STATE.lock().unwrap();
            let p = !st.paused;
            set_paused(&mut st, p);
        }
        prev_p = p_down;

        // keep re-applying while paused (the game may reset these fields)
        {
            let st = *STATE.lock().unwrap();
            if st.paused {
                apply_pause_frame(FRAMEWORK.load(Ordering::SeqCst) as *mut u8, true);
                if last_pause_diag.elapsed().as_secs_f32() > 1.0 {
                    last_pause_diag = now;
                    let fw = FRAMEWORK.load(Ordering::SeqCst) as *mut u8;
                    if !fw.is_null() {
                        let r = |off: usize| read_f32_at(fw.add(off));
                        log(&format!(
                            "pause diag: dt={:.6} real={:.6} override={:.6} factor={:.6} speed={:.3} pc={}",
                            r(OFF_FW_DELTA), r(OFF_FW_REAL_DELTA), r(OFF_FW_DELTA_OVERRIDE),
                            r(OFF_FW_DELTA_FACTOR), r(OFF_FW_GAME_SPEED),
                            *(fw.add(OFF_FW_PAUSE_COUNTER) as *const i32)
                        ));
                    }
                }
            }
        }

        let f1_down = key(VK_F1);
        if f1_down && !prev_f1 {
            let v = !SHOW_OVERLAY.load(Ordering::Relaxed);
            SHOW_OVERLAY.store(v, Ordering::Relaxed);
        }
        prev_f1 = f1_down;

        Sleep(1);
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(_hinst: Handle, reason: u32, _reserved: *mut c_void) -> i32 {
    const DLL_PROCESS_ATTACH: u32 = 1;
    if reason == DLL_PROCESS_ATTACH {
        SELF_HMODULE.store(_hinst as usize, Ordering::SeqCst);
        let mut tid = 0u32;
        CreateThread(
            std::ptr::null_mut(),
            0,
            init_thread,
            std::ptr::null_mut(),
            0,
            &mut tid,
        );
        CreateThread(
            std::ptr::null_mut(),
            0,
            overlay_thread,
            std::ptr::null_mut(),
            0,
            &mut tid,
        );
    }
    1
}
