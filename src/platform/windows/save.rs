//! Native common save dialog. Only the proposed name reaches the dialog.

use super::{Handle, wide};
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

#[repr(C)]
struct OpenFileName {
    size: u32,
    owner: Handle,
    instance: Handle,
    filter: *const u16,
    custom_filter: *mut u16,
    max_custom_filter: u32,
    filter_index: u32,
    file: *mut u16,
    max_file: u32,
    file_title: *mut u16,
    max_file_title: u32,
    initial_dir: *const u16,
    title: *const u16,
    flags: u32,
    file_offset: u16,
    file_extension: u16,
    default_extension: *const u16,
    custom_data: isize,
    hook: Handle,
    template_name: *const u16,
    reserved: Handle,
    reserved_number: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    fn GetSaveFileNameW(dialog: *mut OpenFileName) -> i32;
    fn CommDlgExtendedError() -> u32;
}

pub(super) fn history_path(owner: Handle, filename: &str) -> io::Result<Option<PathBuf>> {
    const NO_CHANGE_DIR: u32 = 0x8;
    const PATH_MUST_EXIST: u32 = 0x800;
    const NO_TEST_FILE_CREATE: u32 = 0x10000;
    const EXPLORER: u32 = 0x80000;
    const DONT_ADD_TO_RECENT: u32 = 0x02000000;
    let mut file = wide(filename);
    file.resize(32768, 0);
    let extension = wide(if filename.ends_with(".csv") { "csv" } else { "json" });
    // SAFETY: OPENFILENAMEW consists solely of integers and raw pointers.
    let mut dialog: OpenFileName = unsafe { std::mem::zeroed() };
    dialog.size = size_of::<OpenFileName>() as u32;
    dialog.owner = owner;
    dialog.file = file.as_mut_ptr();
    dialog.max_file = file.len() as u32;
    dialog.default_extension = extension.as_ptr();
    dialog.flags = NO_CHANGE_DIR | PATH_MUST_EXIST | NO_TEST_FILE_CREATE | EXPLORER | DONT_ADD_TO_RECENT;
    // SAFETY: live owner on its UI thread. Both UTF-16 buffers are terminated
    // and live throughout the call. The app mutex is released before entry.
    unsafe {
        if GetSaveFileNameW(&mut dialog) == 0 {
            return match CommDlgExtendedError() {
                0 => Ok(None),
                _ => Err(io::Error::other("save dialog failed")),
            };
        }
    }
    let end = file.iter().position(|&c| c == 0).ok_or_else(|| io::Error::other("invalid filename"))?;
    Ok(Some(OsString::from_wide(&file[..end]).into()))
}
