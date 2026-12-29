//! A named pipe that only this user can open, also when one of the two copies
//! runs as administrator.
//!
//! Every user can create a pipe with any name. So whoever connects first checks
//! that the pipe belongs to this user, before sending anything.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Duration;

/// `SECURITY_ATTRIBUTES`
#[repr(C)]
struct Attributes {
    size: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

/// `OVERLAPPED`: an operation that goes on in the background.
#[repr(C)]
struct Operation {
    internal: [usize; 2],
    offset: [u32; 2],
    event: RawHandle,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        access: u32,
        mode: u32,
        most: u32,
        out_size: u32,
        in_size: u32,
        wait: u32,
        attributes: *const Attributes,
    ) -> RawHandle;
    fn ConnectNamedPipe(pipe: RawHandle, operation: *mut Operation) -> i32;
    fn WaitNamedPipeW(name: *const u16, milliseconds: u32) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        attributes: *const Attributes,
        creation: u32,
        flags: u32,
        template: RawHandle,
    ) -> RawHandle;
    fn CreateEventW(attributes: *const Attributes, manual: i32, set: i32, name: *const u16) -> RawHandle;
    fn ReadFile(file: RawHandle, buffer: *mut u8, len: u32, read: *mut u32, operation: *mut Operation)
    -> i32;
    fn WriteFile(
        file: RawHandle,
        buffer: *const u8,
        len: u32,
        written: *mut u32,
        operation: *mut Operation,
    ) -> i32;
    fn WaitForSingleObject(object: RawHandle, milliseconds: u32) -> u32;
    fn GetOverlappedResult(file: RawHandle, operation: *mut Operation, len: *mut u32, wait: i32) -> i32;
    fn CancelIoEx(file: RawHandle, operation: *mut Operation) -> i32;
    fn GetCurrentProcess() -> RawHandle;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: RawHandle, access: u32, token: *mut RawHandle) -> i32;
    fn GetTokenInformation(token: RawHandle, class: i32, out: *mut User, size: u32, needed: *mut u32) -> i32;
    fn ConvertSidToStringSidW(id: *const c_void, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        text: *const u16,
        revision: u32,
        descriptor: *mut *mut c_void,
        size: *mut u32,
    ) -> i32;
    fn GetSecurityInfo(
        object: RawHandle,
        kind: i32,
        wanted: u32,
        owner: *mut *mut c_void,
        group: *mut *mut c_void,
        allowed: *mut *mut c_void,
        audited: *mut *mut c_void,
        descriptor: *mut *mut c_void,
    ) -> u32;
    fn EqualSid(a: *const c_void, b: *const c_void) -> i32;
}

const INVALID: RawHandle = usize::MAX as RawHandle;
const OVERLAPPED: u32 = 0x4000_0000;
const IN_USE: i32 = 5; // ERROR_ACCESS_DENIED
const PIPE_BUSY: i32 = 231;
const PIPE_CONNECTED: i32 = 535;
const ABORTED: i32 = 995;
const PENDING: i32 = 997;

/// Memory that Windows wants back through `LocalFree`.
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: Windows allocated this for us, and it is freed once.
        unsafe { LocalFree(self.0) };
    }
}

/// `TOKEN_USER`, followed by the identity that it points to.
#[repr(C)]
struct User {
    id: *const c_void,
    attributes: u32,
    data: [u64; 16],
}

/// Who runs this program. Being administrator does not change it.
fn user() -> io::Result<Box<User>> {
    const QUERY: u32 = 8;
    const TOKEN_USER: i32 = 1;
    let mut user = Box::new(User { id: null(), attributes: 0, data: [0; 16] });
    let mut token = null_mut();
    let mut needed = 0;
    // SAFETY: all pointers lead to local variables, and the size is that of `user`,
    // whose address stays the same because it is in a box.
    unsafe {
        check(OpenProcessToken(GetCurrentProcess(), QUERY, &mut token))?;
        let token = OwnedHandle::from_raw_handle(token);
        let size = size_of::<User>() as u32;
        check(GetTokenInformation(token.as_raw_handle(), TOKEN_USER, &mut *user, size, &mut needed))?;
    }
    Ok(user)
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Each settings folder has a pipe of its own. The name is no secret.
fn pipe_name(folder: &Path) -> Vec<u16> {
    // FNV-1a, because the name must stay the same in later versions.
    let hash = folder
        .as_os_str()
        .encode_wide()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, unit| (hash ^ u64::from(unit)).wrapping_mul(0x0100_0000_01b3));
    format!(r"\\.\pipe\bytewatch-mcp-{hash:016x}").encode_utf16().chain([0]).collect()
}

pub struct Listener {
    name: Vec<u16>,
    /// Waits for the next one to connect.
    next: OwnedHandle,
}

impl Listener {
    pub fn open(folder: &Path) -> io::Result<Self> {
        let name = pipe_name(folder);
        let next = create(&name, true).map_err(|error| {
            if error.raw_os_error() == Some(IN_USE) { io::ErrorKind::AddrInUse.into() } else { error }
        })?;
        Ok(Self { name, next })
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        let pipe = self.next.as_raw_handle();
        // SAFETY: the pipe is open, and `wait` keeps the operation until it is over.
        let connected = wait(pipe, None, |operation| unsafe { ConnectNamedPipe(pipe, operation) });
        // Someone who connected and already left also counts as an error. The pipe is
        // used up then.
        let next = create(&self.name, false)?;
        let pipe = std::mem::replace(&mut self.next, next);
        connected.map(|_| Stream(pipe))
    }
}

fn create(name: &[u16], first: bool) -> io::Result<OwnedHandle> {
    const DUPLEX: u32 = 3;
    const FIRST: u32 = 0x0008_0000;
    const REJECT_REMOTE_CLIENTS: u32 = 8;
    const UNLIMITED: u32 = 255;
    const BUFFER: u32 = 65536;
    let user = user()?;
    let mut text = null_mut();
    // SAFETY: `user` holds a valid identity.
    unsafe { check(ConvertSidToStringSidW(user.id, &mut text))? };
    let text = Local(text.cast());
    // SAFETY: Windows returned a text that ends with zero.
    let id = unsafe {
        let start = text.0.cast::<u16>();
        let len = (0..).take_while(|index| *start.add(*index) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(start, len))
    };
    // The user owns the pipe and is the only one with access. Without the label,
    // Windows might keep programs without administrator rights away from ours.
    let rules = format!("O:{id}D:P(A;;GA;;;{id})S:(ML;;NW;;;ME)");
    let rules: Vec<u16> = rules.encode_utf16().chain([0]).collect();
    let mut descriptor = null_mut();
    // SAFETY: the text ends with zero, and the descriptor is freed below.
    unsafe {
        let converted = ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        );
        check(converted)?;
    }
    let descriptor = Local(descriptor);
    let attributes =
        Attributes { size: size_of::<Attributes>() as u32, descriptor: descriptor.0, inherit: 0 };
    let access = DUPLEX | OVERLAPPED | if first { FIRST } else { 0 };
    // SAFETY: the name ends with zero, and the attributes outlive the call.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            access,
            REJECT_REMOTE_CLIENTS,
            UNLIMITED,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    };
    owned(pipe)
}

fn owned(handle: RawHandle) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Windows just opened this for us.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

pub struct Stream(OwnedHandle);

pub fn connect(folder: &Path) -> io::Result<Stream> {
    const READ_AND_WRITE: u32 = 0xc000_0000;
    const EXISTING: u32 = 3;
    /// The other side learns who we are, but cannot act in our name.
    const IDENTIFY_ONLY: u32 = 0x0011_0000;
    const LONGEST_WAIT: u32 = 2000;
    let name = pipe_name(folder);
    let open = || {
        // SAFETY: the name ends with zero.
        owned(unsafe {
            CreateFileW(
                name.as_ptr(),
                READ_AND_WRITE,
                0,
                null(),
                EXISTING,
                OVERLAPPED | IDENTIFY_ONLY,
                null_mut(),
            )
        })
    };
    let pipe = open().or_else(|error| {
        if error.raw_os_error() != Some(PIPE_BUSY) {
            return Err(error);
        }
        // SAFETY: the name ends with zero.
        check(unsafe { WaitNamedPipeW(name.as_ptr(), LONGEST_WAIT) })?;
        open()
    })?;
    if !is_ours(&pipe)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(Stream(pipe))
}

/// Whether the pipe belongs to this user. Nobody can make a pipe that belongs to
/// someone else.
fn is_ours(pipe: &OwnedHandle) -> io::Result<bool> {
    const KERNEL_OBJECT: i32 = 6;
    const OWNER: u32 = 1;
    let user = user()?;
    let (mut owner, mut descriptor) = (null_mut(), null_mut());
    // SAFETY: the pipe is open. `owner` leads into `descriptor`, which is freed last.
    unsafe {
        let error = GetSecurityInfo(
            pipe.as_raw_handle(),
            KERNEL_OBJECT,
            OWNER,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let _descriptor = Local(descriptor);
        Ok(!owner.is_null() && EqualSid(owner, user.id) != 0)
    }
}

impl Stream {
    pub fn read(&mut self, buffer: &mut [u8], longest: Duration) -> io::Result<usize> {
        let (pipe, len) = (self.0.as_raw_handle(), buffer.len() as u32);
        let start = buffer.as_mut_ptr();
        // SAFETY: `wait` returns after the operation is over, so the buffer outlives it.
        wait(pipe, Some(longest), |operation| unsafe { ReadFile(pipe, start, len, null_mut(), operation) })
    }

    pub fn write(&mut self, bytes: &[u8], longest: Duration) -> io::Result<usize> {
        // In parts, so that a slow reader makes progress that we can see.
        let bytes = &bytes[..bytes.len().min(32768)];
        let (pipe, len) = (self.0.as_raw_handle(), bytes.len() as u32);
        // SAFETY: `wait` returns after the operation is over, so the bytes outlive it.
        wait(pipe, Some(longest), |operation| unsafe {
            WriteFile(pipe, bytes.as_ptr(), len, null_mut(), operation)
        })
    }
}

/// Starts an operation and waits until it is over, but not longer than `longest`.
/// Returns how many bytes were moved.
fn wait(
    pipe: RawHandle,
    longest: Option<Duration>,
    start: impl FnOnce(*mut Operation) -> i32,
) -> io::Result<usize> {
    const FOREVER: u32 = u32::MAX;
    // SAFETY: no pointers involved.
    let event = owned(unsafe { CreateEventW(null(), 1, 0, null()) })?;
    let mut operation = Operation { internal: [0; 2], offset: [0; 2], event: event.as_raw_handle() };
    if start(&mut operation) == 0 {
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(PENDING) => {}
            // Someone was faster than we were with waiting.
            Some(PIPE_CONNECTED) => return Ok(0),
            _ => return Err(error),
        }
    }
    let longest = longest.map_or(FOREVER, |time| time.as_millis().clamp(1, 1_000_000) as u32);
    let mut len = 0;
    // SAFETY: the pipe and the event are open. `GetOverlappedResult` waits until
    // Windows no longer uses `operation`, also after it was canceled.
    let done = unsafe {
        if WaitForSingleObject(event.as_raw_handle(), longest) != 0 {
            CancelIoEx(pipe, &mut operation);
        }
        check(GetOverlappedResult(pipe, &mut operation, &mut len, 1))
    };
    match done {
        Err(error) if error.raw_os_error() == Some(ABORTED) => Err(io::ErrorKind::TimedOut.into()),
        done => done.map(|()| len as usize),
    }
}
