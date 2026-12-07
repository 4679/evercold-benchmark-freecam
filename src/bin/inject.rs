//! Tiny DLL injector: `inject [dll] [exe]`.
//! Defaults: `evercold_freecam.dll` next to this exe, target `ffxiv_dx11.exe`.

use std::ffi::c_void;

#[path = "../win.rs"]
mod win;

use win::*;

fn find_pid(exe_name: &str) -> Option<u32> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() {
            return None;
        }
        let mut entry: ProcessEntry32W = std::mem::zeroed();
        entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
        let mut found = None;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            let name: String = entry
                .sz_exe_file
                .iter()
                .take_while(|&&c| c != 0)
                .map(|&c| char::from_u32(c as u32).unwrap_or('?'))
                .collect();
            if name.eq_ignore_ascii_case(exe_name) {
                found = Some(entry.th32_process_id);
                break;
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
        found
    }
}

unsafe fn inject(pid: u32, dll: &str) -> Result<(), String> {
    let h = OpenProcess(PROCESS_ALL_ACCESS, 0, pid);
    if h.is_null() {
        return Err(format!("OpenProcess failed: {}", std::io::Error::last_os_error()));
    }
    let wide = to_wide(dll);
    let bytes = (wide.len()) * 2;
    let remote = VirtualAllocEx(h, std::ptr::null_mut(), bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if remote.is_null() {
        CloseHandle(h);
        return Err("VirtualAllocEx failed".into());
    }
    let mut written = 0usize;
    if WriteProcessMemory(h, remote, wide.as_ptr() as *const c_void, bytes, &mut written) == 0 {
        VirtualFreeEx(h, remote, 0, MEM_RELEASE);
        CloseHandle(h);
        return Err("WriteProcessMemory failed".into());
    }

    let k32 = GetModuleHandleW(to_wide("kernel32.dll").as_ptr());
    let load_library = GetProcAddress(k32, b"LoadLibraryW\0".as_ptr());
    if load_library.is_null() {
        return Err("LoadLibraryW not found".into());
    }

    let start: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute(load_library);
    let mut tid = 0u32;
    let th = CreateRemoteThread(h, std::ptr::null_mut(), 0, start, remote, 0, &mut tid);
    if th.is_null() {
        VirtualFreeEx(h, remote, 0, MEM_RELEASE);
        CloseHandle(h);
        return Err(format!("CreateRemoteThread failed: {}", std::io::Error::last_os_error()));
    }
    WaitForSingleObject(th, 5000);
    let mut code = 0u32;
    let mut got = 0usize;
    ReadProcessMemory(h, remote, &mut code as *mut u32 as *mut c_void, 4, &mut got);
    log_console(&format!("remote LoadLibraryW returned: {code:#x}"));
    VirtualFreeEx(h, remote, 0, MEM_RELEASE);
    CloseHandle(th);
    CloseHandle(h);
    Ok(())
}

fn log_console(s: &str) {
    println!("{s}");
}

fn main() {
    let mut args = std::env::args().skip(1);
    let here = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let dll = args
        .next()
        .map(|a| a)
        .unwrap_or_else(|| here.join("evercold_freecam.dll").to_string_lossy().into_owned());
    let exe = args.next().unwrap_or_else(|| "ffxiv_dx11.exe".to_string());

    let Some(pid) = find_pid(&exe) else {
        eprintln!("target process not found: {exe}");
        std::process::exit(1);
    };
    println!("target pid={pid}, dll={dll}");
    match unsafe { inject(pid, &dll) } {
        Ok(()) => println!("injected (check freecam.log next to ffxiv_dx11.exe)"),
        Err(e) => {
            eprintln!("inject failed: {e}");
            std::process::exit(1);
        }
    }
}
