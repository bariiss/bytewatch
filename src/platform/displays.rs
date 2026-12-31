//! Read only the presence of an active external display. Never collect its
//! name, serial number, or location. Missing or unsupported information is OK.

#[cfg(target_os = "macos")]
pub fn external() -> Option<bool> {
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayIsBuiltin(display: u32) -> u32;
    }
    let mut displays = [0; 32];
    let mut count = 0;
    // SAFETY: the output array has room for max display IDs. The query uses
    // CoreGraphics IDs only, without touching any AppKit objects.
    unsafe {
        if CGGetActiveDisplayList(displays.len() as u32, displays.as_mut_ptr(), &mut count) != 0 || count == 0
        {
            return None;
        }
        Some(displays[..count as usize].iter().any(|&id| CGDisplayIsBuiltin(id) == 0))
    }
}

#[cfg(target_os = "linux")]
pub fn external() -> Option<bool> {
    use std::fs;

    // "enabled" reports active scanout. Reading "status" can probe hardware
    // and includes connected monitors disabled in the user's display settings.
    let mut active = None;
    for entry in fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let name = entry.file_name();
        let Some((_, port)) = name.to_str()?.split_once('-') else { continue };
        let Ok(enabled) = fs::read_to_string(entry.path().join("enabled")) else { continue };
        if enabled.trim() == "enabled" {
            if external_port(port) {
                return Some(true);
            }
            active = Some(false);
        }
    }
    active
}

#[cfg(any(target_os = "linux", test))]
fn external_port(port: &str) -> bool {
    matches!(port.split('-').next(), Some("HDMI" | "DP" | "DVI" | "VGA" | "USB"))
}

#[cfg(windows)]
pub fn external() -> Option<bool> {
    // DISPLAYCONFIG_PATH_INFO without virtual-mode awareness. Only the target's
    // output technology matters. A single external panel also counts with the lid closed.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Path {
        source: [u32; 5],
        target_adapter: [u32; 2],
        target_id: u32,
        mode_index: u32,
        technology: u32,
        target_rest: [u32; 7],
        flags: u32,
    }
    // DISPLAYCONFIG_MODE_INFO holds a union that includes a 64-bit pixel rate.
    type Mode = [u64; 8];
    #[link(name = "user32")]
    unsafe extern "system" {
        fn QueryDisplayConfig(
            flags: u32,
            count: *mut u32,
            paths: *mut Path,
            modes: *mut u32,
            info: *mut Mode,
            topology: *mut u32,
        ) -> i32;
    }
    const ACTIVE: u32 = 2;
    let mut paths = [Path::default(); 32];
    let mut modes = [[0; 8]; 96];
    let mut count = paths.len() as u32;
    let mut size = modes.len() as u32;
    // SAFETY: both caller-owned arrays have the indicated capacities. Active
    // paths require a null topology pointer. Excess paths return an error.
    let status = unsafe {
        QueryDisplayConfig(
            ACTIVE,
            &mut count,
            paths.as_mut_ptr(),
            &mut size,
            modes.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    if status != 0 || count == 0 {
        return None;
    }
    // Exclude internal, embedded, virtual and unknown outputs.
    Some(
        paths[..count as usize]
            .iter()
            .any(|path| matches!(path.technology, 0..=5 | 8..=10 | 12 | 14..=16 | 18)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_ports_exclude_internal_panels_and_virtual_connectors() {
        for port in ["HDMI-A-1", "DP-2", "DVI-D-1", "VGA-1", "USB-1"] {
            assert!(external_port(port));
        }
        for port in ["eDP-1", "LVDS-1", "Virtual-1", "Writeback-1", "DSI-1"] {
            assert!(!external_port(port));
        }
    }
}
