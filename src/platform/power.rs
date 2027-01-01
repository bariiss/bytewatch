//! A missing or unknown power source leaves the configured cadence alone.
#[cfg(target_os = "macos")]
pub(super) fn on_battery() -> bool {
    use std::ffi::{c_char, c_void};
    type Ref = *const c_void;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSCopyPowerSourcesInfo() -> Ref;
        fn IOPSGetProvidingPowerSourceType(info: Ref) -> Ref;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringGetCString(value: Ref, buffer: *mut c_char, length: isize, encoding: u32) -> u8;
        fn CFRelease(value: *mut c_void);
    }
    let mut bytes = [0u8; 64];
    // SAFETY: info is a retained snapshot. Read its borrowed power type into a
    // fixed-size buffer before releasing the snapshot. 0x08000100 is UTF-8.
    unsafe {
        let info = IOPSCopyPowerSourcesInfo();
        if info.is_null() {
            return false;
        }
        let kind = IOPSGetProvidingPowerSourceType(info);
        let ok = !kind.is_null()
            && CFStringGetCString(kind, bytes.as_mut_ptr().cast(), bytes.len() as isize, 0x08000100) != 0;
        CFRelease(info.cast_mut());
        ok && bytes.starts_with(b"Battery Power\0")
    }
}

#[cfg(windows)]
pub(super) fn on_battery() -> bool {
    #[repr(C)]
    #[derive(Default)]
    struct PowerStatus {
        ac_line: u8,
        battery: u8,
        percent: u8,
        flags: u8,
        remaining: u32,
        full: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    }
    let mut status = PowerStatus::default();
    // SAFETY: status is a writable SYSTEM_POWER_STATUS with the native layout.
    unsafe { GetSystemPowerStatus(&mut status) != 0 && status.ac_line == 0 && status.battery & 128 == 0 }
}

#[cfg(target_os = "linux")]
pub(super) fn on_battery() -> bool {
    use std::fs::{read_dir, read_to_string};
    let Ok(sources) = read_dir("/sys/class/power_supply") else { return false };
    sources.flatten().any(|source| {
        let path = source.path();
        let is = |file: &str, value: &str| read_to_string(path.join(file)).is_ok_and(|s| s.trim() == value);
        is("type", "Battery") && !is("scope", "Device") && is("status", "Discharging")
    })
}
