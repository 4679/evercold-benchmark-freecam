//! dinput8.dll proxy: forward every export to the real system DLL and run the
//! freecam from DllMain. Put the built DLL next to ffxiv_dx11.exe as dinput8.dll.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::win::*;

const SYS_VERSION_DLL: &str = "C:\\Windows\\System32\\dinput8.dll";

static SYS_DLL: AtomicUsize = AtomicUsize::new(0);

fn sys_dll() -> Handle {
    let h = SYS_DLL.load(Ordering::Relaxed);
    if h != 0 {
        return h as Handle;
    }
    unsafe {
        let wide = to_wide(SYS_VERSION_DLL);
        let h = LoadLibraryW(wide.as_ptr());
        SYS_DLL.store(h as usize, Ordering::Relaxed);
        h
    }
}

fn resolve(name: &'static str) -> usize {
    unsafe {
        let mut c = String::from(name);
        c.push('\0');
        GetProcAddress(sys_dll(), c.as_ptr()) as usize
    }
}

macro_rules! fwd {
    ($rust:ident => $name:literal ( $($a:ident : $t:ty),* ) -> $r:ty) => {
        #[no_mangle]
        pub unsafe extern "system" fn $rust($($a: $t),*) -> $r {
            static P: AtomicUsize = AtomicUsize::new(0);
            let mut p = P.load(Ordering::Relaxed);
            if p == 0 {
                p = resolve($name);
                P.store(p, Ordering::Relaxed);
            }
            let f: unsafe extern "system" fn($($t),*) -> $r = std::mem::transmute(p);
            f($($a),*)
        }
    };
}

fwd!(DirectInput8Create => "DirectInput8Create" (hinst: Handle, version: u32, riid: *const c_void, out: *mut *mut c_void, outer: *mut c_void) -> i32);
fwd!(DllCanUnloadNow => "DllCanUnloadNow" () -> i32);
fwd!(DllGetClassObject => "DllGetClassObject" (rclsid: *const c_void, riid: *const c_void, ppv: *mut *mut c_void) -> i32);
fwd!(DllRegisterServer => "DllRegisterServer" () -> i32);
fwd!(DllUnregisterServer => "DllUnregisterServer" () -> i32);
fwd!(GetdfDIJoystick => "GetdfDIJoystick" () -> *mut c_void);
