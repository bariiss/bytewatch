//! macOS checks code signatures.

use crate::origin::{Origin, Stamp, signer};
use std::ffi::{CStr, c_char, c_void};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::ptr::null;

type Ref = *const c_void;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecCodeInfoCertificates: Ref;
    fn SecStaticCodeCreateWithPath(path: Ref, flags: u32, code: *mut Ref) -> i32;
    fn SecStaticCodeCheckValidity(code: Ref, flags: u32, requirement: Ref) -> i32;
    fn SecRequirementCreateWithString(text: Ref, flags: u32, requirement: *mut Ref) -> i32;
    fn SecCodeCopySigningInformation(code: Ref, flags: u32, information: *mut Ref) -> i32;
    fn SecCertificateCopySubjectSummary(certificate: Ref) -> Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *mut c_void);
    fn CFURLCreateFromFileSystemRepresentation(
        allocator: Ref,
        path: *const u8,
        len: isize,
        is_folder: u8,
    ) -> Ref;
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    fn CFStringGetCString(text: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
}

const UTF8: u32 = 0x0800_0100;

/// An object that is ours to release. Never null.
struct Owned(Ref);

impl Owned {
    fn new(object: Ref) -> Option<Self> {
        // Not `then_some`, which would create one for null too, and release it.
        (!object.is_null()).then(|| Self(object))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the object is alive and this was the only owner we know of.
        unsafe { CFRelease(self.0.cast_mut()) }
    }
}

pub fn stamp(path: &str) -> Stamp {
    let file = fs::metadata(path).ok()?;
    Some([file.dev().cast_signed(), file.ino().cast_signed(), file.ctime(), file.ctime_nsec()])
}

pub fn of(path: &str) -> Option<Origin> {
    const VALID: i32 = 0;
    const UNSIGNED: i32 = -67062;
    const CHANGED: i32 = -67061;
    if !path.starts_with('/') {
        return None;
    }
    let code = open(path)?;
    match check(&code, None) {
        VALID => {}
        UNSIGNED => return Some(Origin::Unsigned),
        CHANGED => return Some(Origin::Changed),
        _ => return None,
    }
    if check(&code, Some(c"anchor apple")) == VALID {
        return Some(Origin::Signed("Apple".to_owned()));
    }
    // Anybody can sign with a certificate of their own, or with none at all. Apple
    // gives out those that name a developer.
    if check(&code, Some(c"anchor apple generic")) != VALID {
        return Some(Origin::Unsigned);
    }
    signer(&certificate(&code)?).map(Origin::Signed)
}

fn open(path: &str) -> Option<Owned> {
    let mut code = null();
    // SAFETY: the length is that of the path, and `code` receives an object of ours.
    unsafe {
        let path = CFURLCreateFromFileSystemRepresentation(null(), path.as_ptr(), path.len() as isize, 0);
        let path = Owned::new(path)?;
        SecStaticCodeCreateWithPath(path.0, 0, &mut code);
    }
    Owned::new(code)
}

/// Checks the signature and the program, and that it meets a requirement.
fn check(code: &Owned, requirement: Option<&CStr>) -> i32 {
    const FAILED: i32 = -1;
    /// Programs can have a part for each kind of processor, and any of them can run.
    const ALL_PARTS: u32 = 1;
    /// Pictures and texts next to the program are many, and not what runs.
    const NO_RESOURCES: u32 = 1 << 2;
    const NO_NETWORK: u32 = 1 << 29;
    // SAFETY: all objects live until the end of this block.
    unsafe {
        let mut compiled = null();
        if let Some(requirement) = requirement {
            let Some(text) = Owned::new(CFStringCreateWithCString(null(), requirement.as_ptr(), UTF8)) else {
                return FAILED;
            };
            SecRequirementCreateWithString(text.0, 0, &mut compiled);
            if compiled.is_null() {
                return FAILED;
            }
        }
        let compiled = Owned::new(compiled);
        let requirement = compiled.as_ref().map_or(null(), |requirement| requirement.0);
        SecStaticCodeCheckValidity(code.0, ALL_PARTS | NO_RESOURCES | NO_NETWORK, requirement)
    }
}

/// Name in the certificate that signed the program.
fn certificate(code: &Owned) -> Option<String> {
    const SIGNING_INFORMATION: u32 = 1 << 1;
    let (mut information, mut name) = (null(), [0; 512]);
    // SAFETY: values from the dictionary and the array live as long as these do, and
    // the size is that of the buffer.
    unsafe {
        SecCodeCopySigningInformation(code.0, SIGNING_INFORMATION, &mut information);
        let information = Owned::new(information)?;
        let certificates = CFDictionaryGetValue(information.0, kSecCodeInfoCertificates);
        if certificates.is_null() || CFArrayGetCount(certificates) == 0 {
            return None;
        }
        let summary = SecCertificateCopySubjectSummary(CFArrayGetValueAtIndex(certificates, 0));
        let summary = Owned::new(summary)?;
        if CFStringGetCString(summary.0, name.as_mut_ptr(), name.len() as isize, UTF8) == 0 {
            return None;
        }
        Some(CStr::from_ptr(name.as_ptr()).to_str().ok()?.to_owned())
    }
}
