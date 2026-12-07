// Minimal Win32 FFI shared by the DLL and the injector.
#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;

pub type Handle = *mut c_void;
pub type Hwnd = *mut c_void;
pub type Bool = i32;

pub const VK_LBUTTON: i32 = 0x01;
pub const VK_RBUTTON: i32 = 0x02;
pub const VK_SHIFT: i32 = 0x10;
pub const VK_LSHIFT: i32 = 0xA0;
pub const VK_RSHIFT: i32 = 0xA1;
pub const VK_CONTROL: i32 = 0x11;
pub const VK_SPACE: i32 = 0x20;
pub const VK_W: i32 = 0x57;
pub const VK_A: i32 = 0x41;
pub const VK_S: i32 = 0x53;
pub const VK_D: i32 = 0x44;
pub const VK_F1: i32 = 0x70;
pub const VK_P: i32 = 0x50;
pub const VK_R: i32 = 0x52;
pub const VK_X: i32 = 0x58;
pub const VK_Z: i32 = 0x5A;
pub const VK_HOME: i32 = 0x24;
pub const VK_END: i32 = 0x23;

pub const SM_CXSCREEN: i32 = 0;
pub const SM_CYSCREEN: i32 = 1;

pub const TH32CS_SNAPPROCESS: u32 = 0x00000002;
pub const PROCESS_ALL_ACCESS: u32 = 0x001F_0FFF;
pub const MEM_COMMIT: u32 = 0x0000_1000;
pub const MEM_RESERVE: u32 = 0x0000_2000;
pub const MEM_RELEASE: u32 = 0x0000_8000;
pub const PAGE_READWRITE: u32 = 0x04;
pub const PAGE_EXECUTE_READWRITE: u32 = 0x40;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
pub struct ProcessEntry32W {
    pub dw_size: u32,
    pub cnt_usage: u32,
    pub th32_process_id: u32,
    pub th32_default_heap_id: usize,
    pub th32_module_id: u32,
    pub cnt_threads: u32,
    pub th32_parent_process_id: u32,
    pub pc_pri_class_base: i32,
    pub dw_flags: u32,
    pub sz_exe_file: [u16; 260],
}

#[link(name = "kernel32")]
extern "system" {
    pub fn GetModuleHandleW(lpModuleName: *const u16) -> Handle;
    pub fn GetModuleFileNameW(hModule: Handle, lpFilename: *mut u16, nSize: u32) -> u32;
    pub fn CreateThread(
        lpThreadAttributes: *mut c_void,
        dwStackSize: usize,
        lpStartAddress: unsafe extern "system" fn(*mut c_void) -> u32,
        lpParameter: *mut c_void,
        dwCreationFlags: u32,
        lpThreadId: *mut u32,
    ) -> Handle;
    pub fn Sleep(dwMilliseconds: u32);
    pub fn GetCurrentProcessId() -> u32;
    pub fn GetTickCount64() -> u64;
    pub fn GetProcAddress(hModule: Handle, lpProcName: *const u8) -> *mut c_void;
    pub fn LoadLibraryW(lpFileName: *const u16) -> Handle;
    pub fn VirtualQuery(lpAddress: *const c_void, lpBuffer: *mut MemoryBasicInformation, dwLength: usize) -> usize;
    pub fn VirtualFree(lpAddress: *mut c_void, dwSize: usize, dwFreeType: u32) -> Bool;
    pub fn VirtualAlloc(lpAddress: *mut c_void, dwSize: usize, flAllocationType: u32, flProtect: u32) -> *mut c_void;
    pub fn VirtualProtect(lpAddress: *mut c_void, dwSize: usize, flNewProtect: u32, lpflOldProtect: *mut u32) -> Bool;
    pub fn FlushInstructionCache(hProcess: Handle, lpBaseAddress: *const c_void, dwSize: usize) -> Bool;
    pub fn GetCurrentProcess() -> Handle;

    pub fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> Handle;
    pub fn Process32FirstW(hSnapshot: Handle, lppe: *mut ProcessEntry32W) -> Bool;
    pub fn Process32NextW(hSnapshot: Handle, lppe: *mut ProcessEntry32W) -> Bool;
    pub fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: Bool, dwProcessId: u32) -> Handle;
    pub fn VirtualAllocEx(hProcess: Handle, lpAddress: *mut c_void, dwSize: usize, flAllocationType: u32, flProtect: u32) -> *mut c_void;
    pub fn VirtualFreeEx(hProcess: Handle, lpAddress: *mut c_void, dwSize: usize, dwFreeType: u32) -> Bool;
    pub fn WriteProcessMemory(hProcess: Handle, lpBaseAddress: *mut c_void, lpBuffer: *const c_void, nSize: usize, lpNumberOfBytesWritten: *mut usize) -> Bool;
    pub fn ReadProcessMemory(hProcess: Handle, lpBaseAddress: *const c_void, lpBuffer: *mut c_void, nSize: usize, lpNumberOfBytesRead: *mut usize) -> Bool;
    pub fn CreateRemoteThread(
        hProcess: Handle,
        lpThreadAttributes: *mut c_void,
        dwStackSize: usize,
        lpStartAddress: unsafe extern "system" fn(*mut c_void) -> u32,
        lpParameter: *mut c_void,
        dwCreationFlags: u32,
        lpThreadId: *mut u32,
    ) -> Handle;
    pub fn WaitForSingleObject(hHandle: Handle, dwMilliseconds: u32) -> u32;
    pub fn CloseHandle(hObject: Handle) -> Bool;
    pub fn IsDebuggerPresent() -> Bool;
}

#[repr(C)]
pub struct MemoryBasicInformation {
    pub base_address: *mut c_void,
    pub allocation_base: *mut c_void,
    pub allocation_protect: u32,
    pub partition_id: u16,
    pub region_size: usize,
    pub state: u32,
    pub protect: u32,
    pub ty: u32,
}

#[link(name = "user32")]
extern "system" {
    pub fn GetAsyncKeyState(vKey: i32) -> i16;
    pub fn GetKeyState(vKey: i32) -> i16;
    pub fn GetCursorPos(lpPoint: *mut Point) -> Bool;
    pub fn SetCursorPos(X: i32, Y: i32) -> Bool;
    pub fn GetForegroundWindow() -> Hwnd;
    pub fn GetWindowThreadProcessId(hWnd: Hwnd, lpdwProcessId: *mut u32) -> u32;
    pub fn GetSystemMetrics(nIndex: i32) -> i32;
}

/// UTF-16 helper without allocating in hot paths.
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ---- GDI / layered window / extra user32 ----

pub type Hdc = *mut c_void;
pub type Hbitmap = *mut c_void;
pub type Hfont = *mut c_void;
pub type Hinstance = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Size {
    pub cx: i32,
    pub cy: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct BlendFunction {
    pub blend_op: u8,
    pub blend_flags: u8,
    pub source_constant_alpha: u8,
    pub alpha_format: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct BitmapInfoHeader {
    pub size: u32,
    pub width: i32,
    pub height: i32,
    pub planes: u16,
    pub bit_count: u16,
    pub compression: u32,
    pub size_image: u32,
    pub x_pels: i32,
    pub y_pels: i32,
    pub clr_used: u32,
    pub clr_important: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BitmapInfo {
    pub header: BitmapInfoHeader,
    pub colors: [u32; 3],
}

#[repr(C)]
pub struct WndClassExW {
    pub cb_size: u32,
    pub style: u32,
    pub lpfn_wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub h_instance: Hinstance,
    pub h_icon: Handle,
    pub h_cursor: Handle,
    pub hbr_background: Handle,
    pub lpsz_menu_name: *const u16,
    pub lpsz_class_name: *const u16,
    pub h_icon_sm: Handle,
}

/// Opaque MSG buffer (x64 msg is 48 bytes, keep it generous).
#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct MsgBuf {
    pub data: [u8; 64],
}

#[link(name = "user32")]
extern "system" {
    pub fn RegisterClassExW(lpWndClass: *const WndClassExW) -> u16;
    pub fn CreateWindowExW(
        dwExStyle: u32,
        lpClassName: *const u16,
        lpWindowName: *const u16,
        dwStyle: u32,
        X: i32,
        Y: i32,
        nWidth: i32,
        nHeight: i32,
        hWndParent: Hwnd,
        hMenu: Handle,
        hInstance: Hinstance,
        lpParam: *mut c_void,
    ) -> Hwnd;
    pub fn DefWindowProcW(hWnd: Hwnd, Msg: u32, wParam: usize, lParam: isize) -> isize;
    pub fn UpdateLayeredWindow(
        hWnd: Hwnd,
        hdcDst: Hdc,
        pptDst: *const Point,
        psize: *const Size,
        hdcSrc: Hdc,
        pptSrc: *const Point,
        crKey: u32,
        pblend: *const BlendFunction,
        dwFlags: u32,
    ) -> Bool;
    pub fn ShowWindow(hWnd: Hwnd, nCmdShow: i32) -> Bool;
    pub fn GetDC(hWnd: Hwnd) -> Hdc;
    pub fn ReleaseDC(hWnd: Hwnd, hDC: Hdc) -> i32;
    pub fn GetWindowRect(hWnd: Hwnd, lpRect: *mut Rect) -> Bool;
    pub fn PeekMessageW(msg: *mut MsgBuf, hWnd: Hwnd, min: u32, max: u32, remove: u32) -> Bool;
    pub fn IsWindowVisible(hWnd: Hwnd) -> Bool;
    pub fn SetWindowsHookExW(idHook: i32, lpfn: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>, hmod: Handle, dwThreadId: u32) -> Handle;
    pub fn CallNextHookEx(hhk: Handle, nCode: i32, wParam: usize, lParam: isize) -> isize;
    pub fn GetWindowLongPtrW(hWnd: Hwnd, nIndex: i32) -> isize;
    pub fn SetWindowLongPtrW(hWnd: Hwnd, nIndex: i32, dwNewLong: isize) -> isize;
    pub fn EnumWindows(lpEnumFunc: unsafe extern "system" fn(Hwnd, isize) -> Bool, lParam: isize) -> Bool;
}

#[link(name = "gdi32")]
extern "system" {
    pub fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
    pub fn CreateDIBSection(
        hdc: Hdc,
        pbmi: *const BitmapInfo,
        usage: u32,
        ppvBits: *mut *mut c_void,
        hSection: Handle,
        offset: u32,
    ) -> Hbitmap;
    pub fn SelectObject(hdc: Hdc, h: Handle) -> Handle;
    pub fn DeleteObject(h: Handle) -> Bool;
    pub fn DeleteDC(hdc: Hdc) -> Bool;
    pub fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
    pub fn SetTextColor(hdc: Hdc, color: u32) -> u32;
    pub fn CreateFontW(
        cHeight: i32,
        cWidth: i32,
        cEscapement: i32,
        cOrientation: i32,
        cWeight: i32,
        bItalic: u32,
        bUnderline: u32,
        bStrikeOut: u32,
        iCharSet: u32,
        iOutPrecision: u32,
        iClipPrecision: u32,
        iQuality: u32,
        iPitchAndFamily: u32,
        pszFaceName: *const u16,
    ) -> Hfont;
    pub fn TextOutW(hdc: Hdc, x: i32, y: i32, lpString: *const u16, c: i32) -> Bool;
}


pub const WH_KEYBOARD_LL: i32 = 13;
pub const WM_KEYDOWN: usize = 0x0100;
pub const WM_SYSKEYDOWN: usize = 0x0104;
pub const WM_KEYUP: usize = 0x0101;
pub const WM_SYSKEYUP: usize = 0x0105;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct KbdLlHookStruct {
    pub vk_code: u32,
    pub scan_code: u32,
    pub flags: u32,
    pub time: u32,
    pub dw_extra_info: usize,
}


pub const WM_INPUT: u32 = 0x00FF;
pub const RID_INPUT: u32 = 0x10000003;
pub const RIDEV_INPUTSINK: u32 = 0x00000100;
pub const RIM_TYPEKEYBOARD: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawInputDevice {
    pub usage_page: u16,
    pub usage: u16,
    pub flags: u32,
    pub hwnd_target: Hwnd,
}

/// RAWINPUTHEADER on x64: dwType, dwSize, hDevice, wParam (24 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawInputHeader {
    pub dw_type: u32,
    pub dw_size: u32,
    pub h_device: Handle,
    pub w_param: usize,
}

#[link(name = "user32")]
extern "system" {
    pub fn RegisterRawInputDevices(devices: *const RawInputDevice, num: u32, size: u32) -> Bool;
    pub fn GetRawInputData(
        hRawInput: Handle,
        uiCommand: u32,
        pData: *mut c_void,
        pcbSize: *mut u32,
        cbSizeHeader: u32,
    ) -> u32;
}
