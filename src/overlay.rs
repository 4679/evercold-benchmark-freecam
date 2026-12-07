//! Layered-window text overlay (no ImGui dependency).
//! Draws into a 32-bit top-down DIB and presents it with UpdateLayeredWindow.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::win::*;

const CLASS_NAME: &str = "EvercoldFreecamOverlay";
const W: i32 = 660;
const H: i32 = 148;

struct Ov {
    hwnd: Hwnd,
    mem_dc: Hdc,
    bitmap: Hbitmap,
    old_bmp: Hbitmap,
    bits: *mut u32,
    font: Hfont,
    visible: bool,
}

unsafe impl Send for Ov {}

static OV: Mutex<Option<Ov>> = Mutex::new(None);

static RAW_INPUT_OK: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn def_proc(h: Hwnd, m: u32, w: usize, l: isize) -> isize {
    DefWindowProcW(h, m, w, l)
}

unsafe fn register_raw_input(hwnd: Hwnd) {
    // an INPUTSINK window must exist; SW_SHOWNOACTIVATE keeps it from stealing focus
    ShowWindow(hwnd, 4);
    let dev = RawInputDevice {
        usage_page: 0x01, // Generic Desktop
        usage: 0x06,      // Keyboard
        flags: RIDEV_INPUTSINK,
        hwnd_target: hwnd,
    };
    let ok = RegisterRawInputDevices(&dev, 1, std::mem::size_of::<RawInputDevice>() as u32) != 0;
    RAW_INPUT_OK.store(ok, Ordering::Relaxed);
    crate::RAW_OK.store(ok, Ordering::Relaxed);
    crate::log(&format!("raw input registered on overlay: {ok}"));
}

unsafe fn draw_line(dc: Hdc, font: Hfont, x: i32, y: i32, s: &str) {
    let wide: Vec<u16> = s.encode_utf16().collect();
    SelectObject(dc, font as Handle);
    SetBkMode(dc, 1); // TRANSPARENT
    SetTextColor(dc, 0x00FF90); // greenish
    TextOutW(dc, x, y, wide.as_ptr(), wide.len() as i32);
}

unsafe fn create() -> Ov {
    let hinst = GetModuleHandleW(std::ptr::null()) as Hinstance;
    let cls = to_wide(CLASS_NAME);
    let mut wc: WndClassExW = std::mem::zeroed();
    wc.cb_size = std::mem::size_of::<WndClassExW>() as u32;
    wc.lpfn_wnd_proc = Some(def_proc);
    wc.h_instance = hinst;
    wc.lpsz_class_name = cls.as_ptr();
    RegisterClassExW(&wc);

    let title = to_wide("");
    let ex_style = 0x00080000 // LAYERED
        | 0x00000020 // TRANSPARENT
        | 0x00000008 // TOPMOST
        | 0x08000000 // NOACTIVATE
        | 0x00000080; // TOOLWINDOW
    let hwnd = CreateWindowExW(
        ex_style,
        cls.as_ptr(),
        title.as_ptr(),
        0x80000000, // WS_POPUP
        0,
        0,
        W,
        H,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        hinst,
        std::ptr::null_mut(),
    );

    let screen = GetDC(std::ptr::null_mut());
    let mem_dc = CreateCompatibleDC(screen);
    let bmi = BitmapInfo {
        header: BitmapInfoHeader {
            size: 40,
            width: W,
            height: -H, // top-down
            planes: 1,
            bit_count: 32,
            compression: 0,
            size_image: (W * H * 4) as u32,
            x_pels: 0,
            y_pels: 0,
            clr_used: 0,
            clr_important: 0,
        },
        colors: [0; 3],
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bmp = CreateDIBSection(screen, &bmi, 0, &mut bits, std::ptr::null_mut(), 0);
    let old = SelectObject(mem_dc, bmp);
    SetBkMode(mem_dc, 1);

    let face = to_wide("Consolas");
    let font = CreateFontW(
        18, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, face.as_ptr(),
    );
    ReleaseDC(std::ptr::null_mut(), screen);



    Ov {
        hwnd,
        mem_dc,
        bitmap: bmp,
        old_bmp: old,
        bits: bits as *mut u32,
        font,
        visible: false,
    }
}

pub fn pump() {
    unsafe {
        let mut msg: MsgBuf = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 1) != 0 {}
    }
}

/// Update overlay text. `show` controls visibility; it also hides when the game
/// window is not in the foreground.
pub fn update(lines: &[String], show: bool) {
    pump();
    let mut g = OV.lock().unwrap();
    if g.is_none() {
        *g = Some(unsafe { create() });
    }
    let ov = g.as_mut().unwrap();
    if ov.hwnd.is_null() {
        return;
    }

    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, &mut pid);
        let active = pid == GetCurrentProcessId();

        if show && active {
            let mut r = Rect::default();
            GetWindowRect(fg, &mut r);
            let dst = Point {
                x: r.left + 18,
                y: r.top + 18,
            };

            // semi-transparent black backdrop (BGRA, premultiplied: rgb=0)
            let total = (W * H) as usize;
            for i in 0..total {
                *ov.bits.add(i) = 0xB400_0000;
            }
            let mut y = 10;
            for line in lines {
                draw_line(ov.mem_dc, ov.font, 12, y, line);
                y += 26;
            }

            // GDI leaves the alpha byte alone; make drawn pixels opaque.
            let n = (W * H) as usize;
            for i in 0..n {
                let p = ov.bits.add(i);
                if (*p & 0x00FF_FFFF) != 0 && (*p >> 24) != 0xFF {
                    *p |= 0xFF00_0000;
                }
            }

            let size = Size { cx: W, cy: H };
            let src = Point { x: 0, y: 0 };
            let blend = BlendFunction {
                blend_op: 0,
                blend_flags: 0,
                source_constant_alpha: 255,
                alpha_format: 1,
            };
            let screen = GetDC(std::ptr::null_mut());
            UpdateLayeredWindow(
                ov.hwnd,
                screen,
                &dst,
                &size,
                ov.mem_dc,
                &src,
                0,
                &blend,
                2, // ULW_ALPHA
            );
            ReleaseDC(std::ptr::null_mut(), screen);
            if !ov.visible {
                ShowWindow(ov.hwnd, 5); // SW_SHOW
                ov.visible = true;
            }
        } else if ov.visible {
            ShowWindow(ov.hwnd, 0); // SW_HIDE
            ov.visible = false;
        }
    }
    let _ = (ov.old_bmp, ov.bitmap);
}
