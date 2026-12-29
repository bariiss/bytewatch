//! Windows checks signatures. They are in the program itself or, for most parts of
//! Windows, in a catalog that lists many files.

use crate::origin::{Origin, Stamp, signer};
use std::ffi::c_void;
use std::fs::{self, File};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

/// `WINTRUST_FILE_INFO`
#[repr(C)]
struct FileInfo {
    size: u32,
    path: *const u16,
    file: Handle,
    subject: *const Guid,
}

/// `WINTRUST_CATALOG_INFO`
#[repr(C)]
struct CatalogInfo {
    size: u32,
    version: u32,
    catalog: *const u16,
    /// Hash of the program in hexadecimal digits.
    tag: *const u16,
    path: *const u16,
    file: Handle,
    hash: *const u8,
    hash_size: u32,
    context: *const c_void,
    admin: Handle,
}

/// `WINTRUST_DATA`
#[repr(C)]
struct TrustData {
    size: u32,
    policy: *mut c_void,
    sip: *mut c_void,
    ui: u32,
    revocation: u32,
    kind: u32,
    subject: *const c_void,
    action: u32,
    state: Handle,
    url: *const u16,
    flags: u32,
    context: u32,
    settings: *mut c_void,
}

/// `CATALOG_INFO`
#[repr(C)]
struct CatalogFile {
    size: u32,
    path: [u16; 260],
}

/// The beginning of `CRYPT_PROVIDER_CERT`
#[repr(C)]
struct ProviderCertificate {
    size: u32,
    certificate: *const c_void,
}

#[link(name = "wintrust")]
unsafe extern "system" {
    fn WinVerifyTrust(window: Handle, action: *const Guid, data: *mut TrustData) -> i32;
    fn WTHelperProvDataFromStateData(state: Handle) -> *mut c_void;
    fn WTHelperGetProvSignerFromChain(
        data: *mut c_void,
        signer: u32,
        is_counter_signer: i32,
        counter_signer: u32,
    ) -> *mut c_void;
    fn WTHelperGetProvCertFromChain(signer: *mut c_void, index: u32) -> *const ProviderCertificate;
    fn CryptCATAdminAcquireContext2(
        admin: *mut Handle,
        subsystem: *const Guid,
        algorithm: *const u16,
        policy: *const c_void,
        flags: u32,
    ) -> i32;
    fn CryptCATAdminReleaseContext(admin: Handle, flags: u32) -> i32;
    fn CryptCATAdminCalcHashFromFileHandle2(
        admin: Handle,
        file: Handle,
        size: *mut u32,
        hash: *mut u8,
        flags: u32,
    ) -> i32;
    fn CryptCATAdminEnumCatalogFromHash(
        admin: Handle,
        hash: *const u8,
        size: u32,
        flags: u32,
        previous: *mut Handle,
    ) -> Handle;
    fn CryptCATAdminReleaseCatalogContext(admin: Handle, catalog: Handle, flags: u32) -> i32;
    fn CryptCATCatalogInfoFromContext(catalog: Handle, info: *mut CatalogFile, flags: u32) -> i32;
}

#[link(name = "crypt32")]
unsafe extern "system" {
    fn CertGetNameStringW(
        certificate: *const c_void,
        kind: u32,
        flags: u32,
        parameter: *const c_void,
        name: *mut u16,
        size: u32,
    ) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryDosDeviceW(drive: *const u16, target: *mut u16, size: u32) -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Paths from kernel events start with a device instead of a drive letter.
fn openable(path: &str) -> String {
    if path.starts_with(r"\Device\") { format!(r"\\?\GLOBALROOT{path}") } else { path.to_owned() }
}

pub fn stamp(path: &str) -> Stamp {
    let file = fs::metadata(openable(path)).ok()?;
    let numbers = [file.creation_time(), file.last_write_time(), file.file_size(), 0];
    Some(numbers.map(u64::cast_signed))
}

pub fn of(path: &str) -> Option<Origin> {
    if !path.contains('\\') {
        return None;
    }
    if let Some(name) = store_package(path) {
        return Some(Origin::Package(name));
    }
    let path = openable(path);
    // The file stays open, so nobody can replace it in the meantime.
    let file = File::open(&path).ok()?;
    let path = wide(&path);
    match embedded(&file, &path) {
        Some(Origin::Unsigned) => by_catalog(&file, &path).or(Some(Origin::Unsigned)),
        origin => origin,
    }
}

/// Apps from the Microsoft Store are signed as a whole. Windows checks that when it
/// installs them, to a folder that nobody else can write to.
fn store_package(path: &str) -> Option<String> {
    let programs = std::env::var("ProgramW6432").or_else(|_| std::env::var("ProgramFiles")).ok()?;
    let (drive, folder) = programs.split_at_checked(2).filter(|(drive, _)| drive.ends_with(':'))?;
    let mut device = [0u16; 512];
    // SAFETY: the size is that of the buffer.
    unsafe { QueryDosDeviceW(wide(drive).as_ptr(), device.as_mut_ptr(), device.len() as u32) };
    let device = String::from_utf16_lossy(device.split(|unit| *unit == 0).next()?);
    let on_drive = |start: &str| {
        let (first, rest) = path.split_at_checked(start.len())?;
        (!start.is_empty() && first.eq_ignore_ascii_case(start)).then_some(rest)
    };
    let rest = on_drive(drive).or_else(|| on_drive(&device))?;
    let (first, rest) = rest.split_at_checked(folder.len())?;
    let (apps, rest) = rest.split_at_checked(r"\WindowsApps\".len())?;
    let is_store = first.eq_ignore_ascii_case(folder) && apps.eq_ignore_ascii_case(r"\WindowsApps\");
    // "Name_Version_Architecture__Publisher"
    let name = rest.split_once('\\')?.0.split('_').next()?;
    (is_store && !name.is_empty()).then(|| name.to_owned())
}

/// The signature inside of the program.
fn embedded(file: &File, path: &[u16]) -> Option<Origin> {
    const FILE: u32 = 1;
    let info = FileInfo {
        size: size_of::<FileInfo>() as u32,
        path: path.as_ptr(),
        file: file.as_raw_handle(),
        subject: null(),
    };
    verify(FILE, (&raw const info).cast())
}

/// A signature in one of the catalogs of Windows. `None` if no catalog has the file.
fn by_catalog(file: &File, path: &[u16]) -> Option<Origin> {
    const CATALOG: u32 = 2;
    // Old catalogs only have the second one.
    for algorithm in ["SHA256", "SHA1"] {
        let mut admin = null_mut();
        let (mut hash, mut hash_size) = ([0u8; 64], 64);
        // SAFETY: the sizes are those of the buffers, and everything that was acquired is
        // released after its last use.
        let origin = unsafe {
            if CryptCATAdminAcquireContext2(&mut admin, null(), wide(algorithm).as_ptr(), null(), 0) == 0 {
                continue;
            }
            let handle = file.as_raw_handle();
            let hashed =
                CryptCATAdminCalcHashFromFileHandle2(admin, handle, &mut hash_size, hash.as_mut_ptr(), 0);
            let catalog = if hashed == 0 {
                null_mut()
            } else {
                CryptCATAdminEnumCatalogFromHash(admin, hash.as_ptr(), hash_size, 0, null_mut())
            };
            let mut found = CatalogFile { size: size_of::<CatalogFile>() as u32, path: [0; 260] };
            let mut origin = None;
            if !catalog.is_null() {
                if CryptCATCatalogInfoFromContext(catalog, &mut found, 0) != 0 {
                    let digits = hash.iter().take(hash_size as usize).map(|byte| format!("{byte:02X}"));
                    let tag = wide(&digits.collect::<String>());
                    let info = CatalogInfo {
                        size: size_of::<CatalogInfo>() as u32,
                        version: 0,
                        catalog: found.path.as_ptr(),
                        tag: tag.as_ptr(),
                        path: path.as_ptr(),
                        file: handle,
                        hash: hash.as_ptr(),
                        hash_size,
                        context: null(),
                        admin,
                    };
                    origin = verify(CATALOG, (&raw const info).cast());
                }
                CryptCATAdminReleaseCatalogContext(admin, catalog, 0);
            }
            CryptCATAdminReleaseContext(admin, 0);
            origin
        };
        if origin.is_some() {
            return origin;
        }
    }
    None
}

/// Lets Windows check a signature. `subject` has to fit `kind`.
fn verify(kind: u32, subject: *const c_void) -> Option<Origin> {
    /// `WINTRUST_ACTION_GENERIC_VERIFY_V2`
    const VERIFY: Guid = Guid(0x00aa_c56b, 0xcd44, 0x11d0, [0x8c, 0xc2, 0, 0xc0, 0x4f, 0xc2, 0x95, 0xee]);
    const NO_WINDOW: Handle = usize::MAX as Handle;
    const NO_UI: u32 = 2;
    const BEGIN: u32 = 1;
    const END: u32 = 2;
    const NO_REVOCATION_CHECK: u32 = 0x10;
    const NO_NETWORK: u32 = 0x1000;
    /// Results: no signature, or a kind of file that cannot have one.
    const NONE: [u32; 3] = [0x800b_0100, 0x800b_0001, 0x800b_0003];
    const CHANGED: u32 = 0x8009_6010;
    let mut data = TrustData {
        size: size_of::<TrustData>() as u32,
        policy: null_mut(),
        sip: null_mut(),
        ui: NO_UI,
        revocation: 0,
        kind,
        subject,
        action: BEGIN,
        state: null_mut(),
        url: null(),
        flags: NO_REVOCATION_CHECK | NO_NETWORK,
        context: 0,
        settings: null_mut(),
    };
    // SAFETY: `data` and what it points to outlive both calls, and the second one
    // releases the state after its last use.
    unsafe {
        let result = WinVerifyTrust(NO_WINDOW, &VERIFY, &mut data).cast_unsigned();
        let origin = match result {
            0 => name(data.state).as_deref().and_then(signer).map(Origin::Signed),
            CHANGED => Some(Origin::Changed),
            result if NONE.contains(&result) => Some(Origin::Unsigned),
            _ => None,
        };
        data.action = END;
        WinVerifyTrust(NO_WINDOW, &VERIFY, &mut data);
        origin
    }
}

/// Name in the certificate that signed the program.
///
/// # Safety
///
/// `state` has to come from a check that was not ended yet.
unsafe fn name(state: Handle) -> Option<String> {
    const SIMPLE_NAME: u32 = 4;
    let mut name = [0u16; 512];
    // SAFETY: each function returns null or something that lives as long as the state.
    let len = unsafe {
        let data = WTHelperProvDataFromStateData(state);
        if data.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(data, 0, 0, 0);
        if signer.is_null() {
            return None;
        }
        let certificate = WTHelperGetProvCertFromChain(signer, 0).as_ref()?.certificate;
        if certificate.is_null() {
            return None;
        }
        CertGetNameStringW(certificate, SIMPLE_NAME, 0, null(), name.as_mut_ptr(), name.len() as u32)
    };
    // The length includes the zero at the end.
    let name = name.get(..(len as usize).checked_sub(1)?)?;
    Some(String::from_utf16_lossy(name))
}
