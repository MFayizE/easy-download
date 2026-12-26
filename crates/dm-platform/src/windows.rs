use std::ffi::{OsStr, OsString, c_void};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::ptr;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS,
    ERROR_INSUFFICIENT_BUFFER, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, GENERIC_WRITE,
    GetLastError, HANDLE, HLOCAL, HWND, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, OWNER_SECURITY_INFORMATION,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL, GetCompressedFileSizeW,
    GetDiskFreeSpaceExW, GetVolumeInformationW, GetVolumePathNameW, INVALID_FILE_SIZE,
    LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx, MOVEFILE_REPLACE_EXISTING,
    MoveFileExW, UnlockFileEx,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::IO::{DeviceIoControl, OVERLAPPED};
use windows_sys::Win32::System::Ioctl::{FILE_SET_SPARSE_BUFFER, FSCTL_SET_SPARSE};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_PROCESS_GROUP, CreateProcessW, DETACHED_PROCESS, GetCurrentProcess, OpenProcess,
    OpenProcessToken, PROCESS_INFORMATION, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, STARTUPINFOW,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SetWindowPos,
};

use crate::error::PlatformError;
use crate::motw::{OriginMetadata, format_windows_zone_identifier};
use crate::{FAT32_MAX_FILE_SIZE, FileSystemKind, VolumeInfo};

/// RAII guard for Win32 heap pointers allocated by APIs requiring `LocalFree`
/// (such as `ConvertSidToStringSidW` and
/// `ConvertStringSecurityDescriptorToSecurityDescriptorW`).
#[derive(Debug)]
pub struct LocalAllocGuard {
    ptr: *mut c_void,
}

impl LocalAllocGuard {
    /// Wraps a non-null `LocalAlloc`-allocated pointer.
    ///
    /// # Safety
    /// `ptr` must be null or a valid pointer allocated by Windows `LocalAlloc`
    /// that is exclusively owned by this guard and not freed elsewhere.
    pub unsafe fn from_raw(ptr: *mut c_void) -> Self {
        Self { ptr }
    }

    pub const fn as_ptr(&self) -> *mut c_void {
        self.ptr
    }
}

impl Drop for LocalAllocGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `self.ptr` was obtained from a Win32 API documented to
            // allocate via `LocalAlloc` and is exclusively owned by this guard;
            // nulling avoids any possibility of double-free.
            unsafe {
                let _ = LocalFree(self.ptr as HLOCAL);
            }
            self.ptr = ptr::null_mut();
        }
    }
}

/// RAII guard for owned Win32 kernel `HANDLE`s.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an exclusively owned valid Win32 handle
            // opened via `OpenProcessToken`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = ptr::null_mut();
        }
    }
}

/// Owned Windows `SECURITY_DESCRIPTOR` restricting access strictly to the
/// current OS user (`D:(A;;GA;;;<USER_SID>)`), backed by [`LocalAllocGuard`].
#[derive(Debug)]
pub struct OwnedSecurityDescriptor {
    guard: LocalAllocGuard,
}

// SAFETY: The underlying Win32 `SECURITY_DESCRIPTOR` allocated by
// `ConvertStringSecurityDescriptorToSecurityDescriptorW` is immutable after
// creation, read-only when passed via `SECURITY_ATTRIBUTES`, and freed once
// exclusively on `Drop` via `LocalFree`.
unsafe impl Send for OwnedSecurityDescriptor {}
// SAFETY: Same as `Send` — read-only Win32 descriptor safe to share across threads.
unsafe impl Sync for OwnedSecurityDescriptor {}

impl OwnedSecurityDescriptor {
    /// Builds a `SECURITY_DESCRIPTOR` from `D:(A;;GA;;;<CURRENT_USER_SID>)`.
    pub fn for_current_user() -> Result<Self, PlatformError> {
        Self::from_sddl(&build_current_user_sddl()?)
    }

    fn from_sddl(sddl: &str) -> Result<Self, PlatformError> {
        let sddl_wide = to_wide_null(OsStr::new(sddl))?;
        let mut sd_ptr: *mut c_void = ptr::null_mut();

        // SAFETY: `sddl_wide` is a NUL-terminated UTF-16 string; `sd_ptr` is a
        // valid stack out-pointer; `SDDL_REVISION_1` is the documented revision.
        // On success, Windows allocates `*sd_ptr` via `LocalAlloc` and we
        // immediately transfer ownership to `LocalAllocGuard`.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_wide.as_ptr(),
                SDDL_REVISION_1,
                &raw mut sd_ptr,
                ptr::null_mut(),
            )
        };
        if ok == 0 || sd_ptr.is_null() {
            // SAFETY: `GetLastError` is always safe to call after a failed Win32 API.
            let code = unsafe { GetLastError() };
            return Err(PlatformError::Win32 {
                code,
                context: "ConvertStringSecurityDescriptorToSecurityDescriptorW",
            });
        }

        // SAFETY: `sd_ptr` was just allocated by
        // `ConvertStringSecurityDescriptorToSecurityDescriptorW` via `LocalAlloc`.
        let guard = unsafe { LocalAllocGuard::from_raw(sd_ptr) };
        Ok(Self { guard })
    }

    /// Returns a `SECURITY_ATTRIBUTES` struct borrowing this descriptor.
    ///
    /// The returned struct is only valid while `self` remains alive.
    pub fn as_security_attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
            lpSecurityDescriptor: self.guard.as_ptr(),
            bInheritHandle: 0,
        }
    }
}

/// Creates a current-user-only Tokio Windows Named Pipe server instance
/// (`D:(A;;GA;;;<USER_SID>)`, `reject_remote_clients(true)`).
#[cfg(feature = "tokio-ipc")]
pub fn create_user_only_named_pipe(
    pipe_name: &str,
    first_pipe_instance: bool,
    sd: &OwnedSecurityDescriptor,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use tokio::net::windows::named_pipe::ServerOptions;

    let mut sa = sd.as_security_attributes();
    let mut opts = ServerOptions::new();
    opts.first_pipe_instance(first_pipe_instance)
        .reject_remote_clients(true);

    // SAFETY: `sa` points to a valid, initialized `SECURITY_ATTRIBUTES` whose
    // `lpSecurityDescriptor` is owned and kept alive by `sd` across the
    // synchronous `CreateNamedPipeW` call inside `create_with_security_attributes_raw`.
    unsafe { opts.create_with_security_attributes_raw(pipe_name, (&raw mut sa).cast::<c_void>()) }
}

/// Atomically writes `content` to `path` with a strict current-user-only DACL
/// (`D:(A;;GA;;;<USER_SID>)`) applied at file creation time (zero TOCTOU window).
pub fn write_secret_file_user_only(path: &Path, content: &[u8]) -> Result<(), PlatformError> {
    use std::os::windows::io::FromRawHandle as _;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let sd = OwnedSecurityDescriptor::for_current_user()?;
    let mut sa = sd.as_security_attributes();
    let tmp_path = path.with_extension("token.tmp");
    let wide = to_wide_null(tmp_path.as_os_str())?;

    // SAFETY: `wide` is a NUL-terminated UTF-16 path; `sa` holds a valid
    // current-user-only `SECURITY_DESCRIPTOR` kept alive by `sd`. On success,
    // handle ownership transfers immediately to `File::from_raw_handle`.
    let raw_handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_WRITE,
            0,
            &raw mut sa,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    if raw_handle == INVALID_HANDLE_VALUE || raw_handle.is_null() {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "CreateFileW(user-only secret file)",
        });
    }

    // SAFETY: `raw_handle` is a valid, exclusively owned Win32 file handle.
    let mut file = unsafe { File::from_raw_handle(raw_handle) };
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    drop(sd);

    rename_replace(&tmp_path, path)
}

/// Creates one new directory that only the current user can open, as can only they everything
/// created inside it later. The ACL is set at creation; an existing path is an error.
pub fn create_private_dir(path: &Path) -> Result<(), PlatformError> {
    let sid = current_user_sid_string()?;
    let sd = OwnedSecurityDescriptor::from_sddl(&format!("D:P(A;OICI;GA;;;{sid})"))?;
    let sa = sd.as_security_attributes();
    let wide = to_wide_null(path.as_os_str())?;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path and `sa` points to a valid descriptor that
    // `sd` keeps alive for the whole call; the API only reads both.
    let ok = unsafe { CreateDirectoryW(wide.as_ptr(), &raw const sa) };
    if ok == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "CreateDirectoryW(private directory)",
        });
    }
    Ok(())
}

/// The programs that started this process, the nearest first, at most `levels`. The number of a process
/// that has ended can belong to another one by now, so this is a hint and no proof.
pub fn parent_programs(levels: usize) -> Vec<PathBuf> {
    // SAFETY: the call has no pointers. The handle is closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut parents = std::collections::HashMap::new();
    // SAFETY: `PROCESSENTRY32W` is a plain C struct that is valid when zeroed.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0);
    // SAFETY: `snapshot` is open and `entry` is a writable struct of the size that it names.
    let mut found = unsafe { Process32FirstW(snapshot, &raw mut entry) };
    while found != 0 {
        parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
        // SAFETY: as above.
        found = unsafe { Process32NextW(snapshot, &raw mut entry) };
    }
    // SAFETY: `snapshot` is an open handle that is closed once.
    unsafe { CloseHandle(snapshot) };

    let mut id = std::process::id();
    let mut programs = Vec::new();
    for _ in 0..levels {
        match parents.get(&id) {
            Some(&parent) if parent != 0 => id = parent,
            _ => break,
        }
        programs.extend(program_of(id));
    }
    programs
}

fn program_of(process: u32) -> Option<PathBuf> {
    // SAFETY: the call has no pointers. The handle is closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = 1024u32;
    // SAFETY: `handle` is open, and `buf` has room for `len` characters.
    let ok = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &raw mut len)
    };
    // SAFETY: `handle` is an open handle that is closed once.
    unsafe { CloseHandle(handle) };
    let path = buf.get(..usize::try_from(len).ok()?)?;
    (ok != 0).then(|| PathBuf::from(OsString::from_wide(path)))
}

/// Whether `window` (an `HWND`) is the one that the user works in now.
#[must_use]
pub fn is_foreground_window(window: isize) -> bool {
    // SAFETY: the call has no arguments, and its result is only compared.
    window != 0 && unsafe { GetForegroundWindow() } as isize == window
}

/// Puts `window` (an `HWND`) above the other windows. The user goes on typing where they are.
pub fn raise_without_focus(window: isize) {
    if window == 0 {
        return;
    }
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    // Only a window that stays above all may pass the one in front. After that it is a normal window.
    for place in [HWND_TOPMOST, HWND_NOTOPMOST] {
        // SAFETY: the call has no pointers to memory. For a handle that is no window it only fails.
        unsafe { SetWindowPos(window as HWND, place, 0, 0, 0, 0, flags) };
    }
}

/// The "Downloads" folder of the current user, wherever the user has moved it.
pub fn known_downloads_dir() -> Option<PathBuf> {
    let folder = FOLDERID_Downloads;
    let mut raw: *mut u16 = ptr::null_mut();
    // SAFETY: `folder` is a valid GUID on the stack, a null token means the current user, and `raw` is a
    // valid stack out-pointer.
    let result = unsafe {
        SHGetKnownFolderPath(
            &raw const folder,
            KF_FLAG_DEFAULT.cast_unsigned(),
            ptr::null_mut(),
            &raw mut raw,
        )
    };
    let path = (result >= 0 && !raw.is_null()).then(|| {
        // SAFETY: on success `raw` points to a NUL-terminated UTF-16 string.
        let wide = unsafe {
            let len = (0..usize::MAX).take_while(|&i| *raw.add(i) != 0).count();
            std::slice::from_raw_parts(raw, len)
        };
        PathBuf::from(OsString::from_wide(wide))
    });
    // SAFETY: the caller frees the buffer in every case; `CoTaskMemFree` accepts null.
    unsafe { CoTaskMemFree(raw.cast::<c_void>()) };
    path
}

/// Queries the current process user SID as a canonical string (e.g. `S-1-5-21-...`).
pub fn current_user_sid_string() -> Result<String, PlatformError> {
    let mut raw_token: HANDLE = ptr::null_mut();
    // SAFETY: `GetCurrentProcess` returns the pseudo-handle for the current
    // process; `raw_token` is a valid stack out-pointer.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut raw_token) };
    if ok == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "OpenProcessToken",
        });
    }
    let token = OwnedHandle(raw_token);

    let mut needed: u32 = 0;
    // SAFETY: First call with null buffer and zero length queries required
    // buffer size for `TokenUser` per Microsoft Win32 documentation.
    let first =
        unsafe { GetTokenInformation(token.0, TokenUser, ptr::null_mut(), 0, &raw mut needed) };
    if first == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        if code != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
            return Err(PlatformError::Win32 {
                code,
                context: "GetTokenInformation(size)",
            });
        }
    }

    // Allocate aligned `u64` backing storage to satisfy `TOKEN_USER` alignment.
    let buf_words = (needed as usize).div_ceil(size_of::<u64>());
    let mut aligned_buf = vec![0u64; buf_words];
    let buf_bytes = aligned_buf.len() * size_of::<u64>();

    // SAFETY: `aligned_buf` is 8-byte aligned and at least `needed` bytes long;
    // `token.0` is a valid open token handle with `TOKEN_QUERY`.
    let second = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            aligned_buf.as_mut_ptr().cast::<c_void>(),
            u32::try_from(buf_bytes).unwrap_or(u32::MAX),
            &raw mut needed,
        )
    };
    if second == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "GetTokenInformation(data)",
        });
    }

    // SAFETY: `GetTokenInformation(TokenUser)` populated `aligned_buf` with a
    // valid `TOKEN_USER` struct whose `User.Sid` points inside `aligned_buf`.
    let sid_ptr = unsafe { (*aligned_buf.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    if sid_ptr.is_null() {
        return Err(PlatformError::Win32 {
            code: 0,
            context: "TOKEN_USER.User.Sid null",
        });
    }

    // SAFETY: `sid_ptr` points to a valid SID inside live `aligned_buf`.
    unsafe { sid_text(sid_ptr) }
}

/// The text form of a SID, e.g. `S-1-5-21-...`.
///
/// # Safety
/// `sid_ptr` must point to a valid SID that lives during the call.
unsafe fn sid_text(sid_ptr: *mut c_void) -> Result<String, PlatformError> {
    let mut sid_wstr: *mut u16 = ptr::null_mut();
    // SAFETY: `sid_ptr` points to a valid SID, as the caller promises;
    // on success `sid_wstr` is allocated via `LocalAlloc` and immediately
    // wrapped in `LocalAllocGuard`.
    let conv_ok = unsafe { ConvertSidToStringSidW(sid_ptr, &raw mut sid_wstr) };
    if conv_ok == 0 || sid_wstr.is_null() {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "ConvertSidToStringSidW",
        });
    }
    // SAFETY: `sid_wstr` was allocated by `ConvertSidToStringSidW` via `LocalAlloc`.
    let _sid_guard = unsafe { LocalAllocGuard::from_raw(sid_wstr.cast::<c_void>()) };

    // SAFETY: `ConvertSidToStringSidW` guarantees a valid NUL-terminated UTF-16
    // string live until `_sid_guard` drops.
    let len = unsafe {
        let mut n = 0usize;
        while *sid_wstr.add(n) != 0 {
            n += 1;
        }
        n
    };
    // SAFETY: `sid_wstr` is valid for `len` `u16` elements before NUL terminator.
    let slice = unsafe { std::slice::from_raw_parts(sid_wstr, len) };
    let sid_os = OsString::from_wide(slice);
    sid_os
        .into_string()
        .map_err(|_| PlatformError::InvalidInput("Windows SID contained invalid UTF-16".to_owned()))
}

/// `true` if the current user or the administrators of this computer own the open object, such as
/// the pipe behind a client. Any program of any user can create a pipe with a free name.
pub fn is_owned_by_current_user(
    object: &impl std::os::windows::io::AsHandle,
) -> Result<bool, PlatformError> {
    const ADMINISTRATORS: &str = "S-1-5-32-544";
    let mut owner: *mut c_void = ptr::null_mut();
    let mut descriptor: *mut c_void = ptr::null_mut();
    // SAFETY: the handle is open while `object` is borrowed, and the two out-pointers are valid.
    // The parts that are not asked for may be null.
    let code = unsafe {
        GetSecurityInfo(
            object.as_handle().as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &raw mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if code != 0 || owner.is_null() || descriptor.is_null() {
        return Err(PlatformError::Win32 {
            code,
            context: "GetSecurityInfo(owner)",
        });
    }
    // SAFETY: the call above allocated `descriptor` with `LocalAlloc`. `owner` points into it.
    let _guard = unsafe { LocalAllocGuard::from_raw(descriptor) };
    // SAFETY: `owner` is a valid SID while `_guard` lives.
    let owner = unsafe { sid_text(owner) }?;
    Ok(owner == ADMINISTRATORS || owner == current_user_sid_string()?)
}

/// Builds the strict protected current-user SDDL string `D:P(A;;GA;;;<USER_SID>)`.
/// The `P` (`SE_DACL_PROTECTED`) flag prevents NTFS from inheriting broader
/// parent-directory ACEs (e.g. `Users` / `Authenticated Users`) onto secret files or pipes.
pub fn build_current_user_sddl() -> Result<String, PlatformError> {
    let sid = current_user_sid_string()?;
    Ok(format!("D:P(A;;GA;;;{sid})"))
}

/// Reads the DACL of `path` and returns `true` iff it grants access only to the current user,
/// `SYSTEM`, `Administrators`, `Owner Rights` or `Creator Owner` (see
/// [`crate::acl_check::sddl_dacl_is_owner_only`]).
pub fn file_is_owner_only(path: &Path) -> Result<bool, PlatformError> {
    let sddl = file_dacl_sddl(path)?;
    let user_sid = current_user_sid_string()?;
    Ok(crate::acl_check::sddl_dacl_is_owner_only(&sddl, &user_sid))
}

/// Reads the DACL SDDL string for `path`.
pub(crate) fn file_dacl_sddl(path: &Path) -> Result<String, PlatformError> {
    let wide = to_wide_null(path.as_os_str())?;
    let mut sd_ptr: *mut c_void = ptr::null_mut();

    // SAFETY: `wide` is a NUL-terminated UTF-16 path; every optional out-parameter we do not
    // need is null (documented as allowed); `sd_ptr` is a valid stack out-pointer. On success
    // Windows allocates the descriptor with `LocalAlloc`, which we hand to `LocalAllocGuard`.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut sd_ptr,
        )
    };
    if rc != 0 || sd_ptr.is_null() {
        return Err(PlatformError::Win32 {
            code: rc,
            context: "GetNamedSecurityInfoW",
        });
    }
    // SAFETY: `sd_ptr` was just allocated by `GetNamedSecurityInfoW` via `LocalAlloc`.
    let _sd_guard = unsafe { LocalAllocGuard::from_raw(sd_ptr) };

    let mut sddl_ptr: *mut u16 = ptr::null_mut();
    // SAFETY: `sd_ptr` is the valid self-relative descriptor owned by `_sd_guard`;
    // `sddl_ptr` is a valid stack out-pointer; the length out-parameter may be null.
    let ok = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd_ptr,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &raw mut sddl_ptr,
            ptr::null_mut(),
        )
    };
    if ok == 0 || sddl_ptr.is_null() {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "ConvertSecurityDescriptorToStringSecurityDescriptorW",
        });
    }
    // SAFETY: `sddl_ptr` was just allocated by the API above via `LocalAlloc`.
    let sddl_guard = unsafe { LocalAllocGuard::from_raw(sddl_ptr.cast::<c_void>()) };

    // SAFETY: the API returns a NUL-terminated UTF-16 string that stays valid until
    // `sddl_guard` is dropped at the end of this function; we copy it before that.
    let sddl = unsafe {
        let mut len = 0usize;
        while *sddl_ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(sddl_ptr, len))
    };
    drop(sddl_guard);
    Ok(sddl)
}

/// Exclusive Windows lockfile guard using `LockFileEx`.
#[derive(Debug)]
pub struct WindowsLock {
    file: File,
}

impl WindowsLock {
    pub fn try_acquire(lock_path: &Path) -> Result<Self, PlatformError> {
        if let Some(parent) = lock_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)?;

        let handle = file.as_raw_handle();
        // SAFETY: `OVERLAPPED` is a plain C POD struct; zero-initialization
        // sets `Offset = 0, OffsetHigh = 0, hEvent = null` as required for
        // synchronous `LockFileEx` with `LOCKFILE_FAIL_IMMEDIATELY`.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        // SAFETY: `handle` is a valid open `File` handle owned by `file`,
        // `overlapped` is a valid mutable stack struct.
        let ok = unsafe {
            LockFileEx(
                handle,
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                u32::MAX,
                u32::MAX,
                &raw mut overlapped,
            )
        };
        if ok == 0 {
            // SAFETY: `GetLastError` reads thread-local Win32 error state.
            let code = unsafe { GetLastError() };
            if code == ERROR_LOCK_VIOLATION {
                return Err(PlatformError::LockHeld);
            }
            return Err(PlatformError::Win32 {
                code,
                context: "LockFileEx",
            });
        }

        Ok(Self { file })
    }
}

impl Drop for WindowsLock {
    fn drop(&mut self) {
        let handle = self.file.as_raw_handle();
        // SAFETY: Zero-initialized `OVERLAPPED` matches lock offset `(0, 0)`.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        // SAFETY: `handle` is still open until `self.file` drops after this fn.
        unsafe {
            let _ = UnlockFileEx(handle, 0, u32::MAX, u32::MAX, &raw mut overlapped);
        }
    }
}

/// The root of the volume that `dir` lies on, with its NUL at the end.
fn volume_root(dir: &Path) -> Result<Vec<u16>, PlatformError> {
    let dir_wide = to_wide_null(dir.as_os_str())?;
    let mut vol_root = vec![0u16; 512];

    // SAFETY: `dir_wide` is NUL-terminated UTF-16; `vol_root` has capacity 512.
    let ok_root = unsafe {
        GetVolumePathNameW(
            dir_wide.as_ptr(),
            vol_root.as_mut_ptr(),
            u32::try_from(vol_root.len()).unwrap_or(512),
        )
    };
    if ok_root == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "GetVolumePathNameW",
        });
    }
    let end = vol_root.iter().position(|&c| c == 0);
    vol_root.truncate(end.map_or(vol_root.len(), |end| end + 1));
    Ok(vol_root)
}

pub fn allocated_size(path: &Path) -> Result<u64, PlatformError> {
    let wide = to_wide_null(path.as_os_str())?;
    let mut high = 0u32;
    // SAFETY: `wide` is NUL-terminated UTF-16; `high` is a valid stack out-pointer.
    let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &raw mut high) };
    if low == INVALID_FILE_SIZE {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        if code != 0 {
            return Err(PlatformError::Win32 {
                code,
                context: "GetCompressedFileSizeW",
            });
        }
    }
    Ok((u64::from(high) << 32) | u64::from(low))
}

pub fn same_volume(a: &Path, b: &Path) -> Result<bool, PlatformError> {
    let root = |dir| volume_root(dir).map(|root| String::from_utf16_lossy(&root).to_lowercase());
    Ok(root(a)? == root(b)?)
}

pub fn probe_volume(dir: &Path) -> Result<VolumeInfo, PlatformError> {
    let dir_wide = to_wide_null(dir.as_os_str())?;
    let vol_root = volume_root(dir)?;

    let mut fs_name_buf = [0u16; 64];
    // SAFETY: `vol_root` is NUL-terminated from `GetVolumePathNameW`; optional
    // out-pointers are null per Win32 documentation; `fs_name_buf` is 64 `u16`s.
    let ok_vol = unsafe {
        GetVolumeInformationW(
            vol_root.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            fs_name_buf.as_mut_ptr(),
            u32::try_from(fs_name_buf.len()).unwrap_or(64),
        )
    };
    if ok_vol == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "GetVolumeInformationW",
        });
    }

    let fs_len = fs_name_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(fs_name_buf.len());
    let fs_name = OsString::from_wide(&fs_name_buf[..fs_len])
        .to_string_lossy()
        .to_ascii_uppercase();

    let fs_kind = match fs_name.as_str() {
        "NTFS" => FileSystemKind::Ntfs,
        "REFS" => FileSystemKind::Refs,
        "EXFAT" => FileSystemKind::ExFat,
        "FAT32" | "FAT" => FileSystemKind::Fat32,
        _ => FileSystemKind::Unknown,
    };

    let mut free_bytes_available: u64 = 0;
    // SAFETY: `dir_wide` is NUL-terminated UTF-16; `free_bytes_available` is a
    // valid stack out-pointer; unused outputs are null.
    let ok_space = unsafe {
        GetDiskFreeSpaceExW(
            dir_wide.as_ptr(),
            &raw mut free_bytes_available,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if ok_space == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "GetDiskFreeSpaceExW",
        });
    }

    let (max_file_size, supports_sparse_or_prealloc, supports_motw) = match fs_kind {
        FileSystemKind::Ntfs | FileSystemKind::Refs => (None, true, true),
        FileSystemKind::Fat32 => (Some(FAT32_MAX_FILE_SIZE), false, false),
        _ => (None, false, false),
    };

    Ok(VolumeInfo {
        fs_kind,
        available_bytes: free_bytes_available,
        max_file_size,
        supports_sparse_or_prealloc,
        supports_motw,
    })
}

/// Unprivileged sparse pre-allocation on NTFS/ReFS (`FSCTL_SET_SPARSE(TRUE)` +
/// `SetEndOfFile`); lazy growth on exFAT/FAT32. Never calls `SetFileValidData`.
pub fn prepare_partial_file(
    file: &File,
    total_len: u64,
    fs_kind: FileSystemKind,
) -> Result<(), PlatformError> {
    if matches!(fs_kind, FileSystemKind::Ntfs | FileSystemKind::Refs) {
        set_sparse_flag(file, true)?;
        file.set_len(total_len)?;
    }
    Ok(())
}

/// Best-effort clears the NTFS/ReFS sparse attribute once 100% of bytes are written.
pub fn clear_sparse_flag_best_effort(file: &File, fs_kind: FileSystemKind) {
    if matches!(fs_kind, FileSystemKind::Ntfs | FileSystemKind::Refs) {
        let _ = set_sparse_flag(file, false);
    }
}

fn set_sparse_flag(file: &File, sparse: bool) -> Result<(), PlatformError> {
    let mut buf = FILE_SET_SPARSE_BUFFER {
        SetSparse: u8::from(sparse),
    };
    let mut bytes_returned: u32 = 0;

    // SAFETY: `file.as_raw_handle()` is a valid open file handle; `buf` is a
    // properly sized `FILE_SET_SPARSE_BUFFER` struct; `bytes_returned` is a
    // valid stack out-pointer; `lpOverlapped` is null for synchronous I/O.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            (&raw mut buf).cast::<c_void>(),
            u32::try_from(size_of::<FILE_SET_SPARSE_BUFFER>()).unwrap_or(1),
            ptr::null_mut(),
            0,
            &raw mut bytes_returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "DeviceIoControl(FSCTL_SET_SPARSE)",
        });
    }
    Ok(())
}

/// Writes raw `:Zone.Identifier` NTFS Alternate Data Stream bytes to `path`.
pub fn write_raw_zone_identifier_ads(path: &Path, bytes: &[u8]) -> Result<(), PlatformError> {
    let mut ads_path = OsString::from(path.as_os_str());
    ads_path.push(":Zone.Identifier");

    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&ads_path)?;
    f.write_all(bytes)?;
    f.flush()?;
    Ok(())
}

/// Reads raw `:Zone.Identifier` NTFS Alternate Data Stream bytes from `path` (capped at `16 KiB`).
/// Returns `Ok(None)` when no `:Zone.Identifier` stream is attached.
pub fn read_zone_identifier_ads(path: &Path) -> Result<Option<Vec<u8>>, PlatformError> {
    use std::io::Read as _;

    let mut ads_path = OsString::from(path.as_os_str());
    ads_path.push(":Zone.Identifier");

    let f = match File::open(&ads_path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(PlatformError::Io(err)),
    };
    let mut buf = Vec::new();
    f.take(crate::motw::MAX_RAW_MOTW_BYTES as u64)
        .read_to_end(&mut buf)?;
    if buf.is_empty() {
        Ok(None)
    } else {
        Ok(Some(buf))
    }
}

/// Writes the sanitized `:Zone.Identifier` NTFS Alternate Data Stream to `path`.
pub fn write_zone_identifier_ads(path: &Path, meta: &OriginMetadata) -> Result<(), PlatformError> {
    let content = format_windows_zone_identifier(meta);
    write_raw_zone_identifier_ads(path, content.as_bytes())
}

/// TOCTOU-safe non-clobbering atomic rename using `MoveFileExW(..., 0)`
/// (explicitly omitting `MOVEFILE_REPLACE_EXISTING`) with bounded exponential
/// backoff (`25 ms..500 ms`, max `5 s`) for Windows Defender real-time scan locks.
pub fn rename_noreplace(src: &Path, dst: &Path) -> Result<(), PlatformError> {
    rename_with_flags(src, dst, 0)
}

/// Atomic rename allowing replacement (`MOVEFILE_REPLACE_EXISTING`), used ONLY
/// when `overwrite_existing == true`.
pub fn rename_replace(src: &Path, dst: &Path) -> Result<(), PlatformError> {
    rename_with_flags(src, dst, MOVEFILE_REPLACE_EXISTING)
}

fn rename_with_flags(src: &Path, dst: &Path, flags: u32) -> Result<(), PlatformError> {
    const BACKOFF_MS: [u64; 5] = [25, 50, 100, 250, 500];
    const MAX_RETRY_DURATION: Duration = Duration::from_secs(5);

    let src_wide = to_wide_null(src.as_os_str())?;
    let dst_wide = to_wide_null(dst.as_os_str())?;
    let started = Instant::now();
    let mut attempt: usize = 0;

    loop {
        // SAFETY: Both `src_wide` and `dst_wide` are valid NUL-terminated
        // UTF-16 paths; `flags` is either `0` (strictly non-clobbering) or
        // `MOVEFILE_REPLACE_EXISTING` when explicit overwrite was requested.
        let ok = unsafe { MoveFileExW(src_wide.as_ptr(), dst_wide.as_ptr(), flags) };
        if ok != 0 {
            return Ok(());
        }

        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        if flags == 0 && (code == ERROR_ALREADY_EXISTS || code == ERROR_FILE_EXISTS) {
            return Err(PlatformError::AlreadyExists);
        }

        if (code == ERROR_SHARING_VIOLATION || code == ERROR_ACCESS_DENIED)
            && started.elapsed() < MAX_RETRY_DURATION
        {
            let delay_ms = BACKOFF_MS[attempt.min(BACKOFF_MS.len() - 1)];
            attempt += 1;
            thread::sleep(Duration::from_millis(delay_ms));
            continue;
        }

        return Err(PlatformError::Win32 {
            code,
            context: "MoveFileExW",
        });
    }
}

/// Spawns a detached background child process on Windows with
/// `bInheritHandles = FALSE` and `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP`
/// so the background daemon NEVER inherits caller stdout/stderr pipes
/// (preventing hangs in PowerShell, scripts, or `Command::output()`) and does
/// not attach a ~8 MB `conhost.exe` console host.
pub fn spawn_detached_background(exe: &Path, args: &[OsString]) -> Result<(), PlatformError> {
    let mut cmdline = quote_windows_arg(exe.as_os_str());
    for arg in args {
        cmdline.push(" ");
        cmdline.push(quote_windows_arg(arg));
    }
    let mut cmdline_wide = to_wide_null(&cmdline)?;
    let exe_wide = to_wide_null(exe.as_os_str())?;

    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = u32::try_from(size_of::<STARTUPINFOW>()).unwrap_or(0);
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

    // SAFETY: `exe_wide` is a NUL-terminated UTF-16 executable path; `cmdline_wide`
    // is a mutable NUL-terminated UTF-16 buffer as required by `CreateProcessW`;
    // `bInheritHandles = 0` prevents inheriting any parent pipe handles; `si` and
    // `pi` are valid zero-initialized structs with `si.cb` set.
    let ok = unsafe {
        CreateProcessW(
            exe_wide.as_ptr(),
            cmdline_wide.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0, // bInheritHandles = FALSE
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
            ptr::null(),
            ptr::null(),
            &raw const si,
            &raw mut pi,
        )
    };
    if ok == 0 {
        // SAFETY: `GetLastError` reads thread-local Win32 error state.
        let code = unsafe { GetLastError() };
        return Err(PlatformError::Win32 {
            code,
            context: "CreateProcessW(detached daemon)",
        });
    }

    let _proc = OwnedHandle(pi.hProcess);
    let _thread = OwnedHandle(pi.hThread);
    Ok(())
}

/// Quotes a single argument following MSVC `CommandLineToArgvW` rules.
fn quote_windows_arg(arg: &OsStr) -> OsString {
    let text = arg.to_string_lossy();
    let needs_quotes = text.is_empty() || text.chars().any(|c| c == ' ' || c == '\t' || c == '"');
    if !needs_quotes {
        return OsString::from(arg);
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in text.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..=(backslashes * 2) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    OsString::from(out)
}

/// Returns current local wall-clock `(day_of_week, hour)` where
/// `day_of_week` is `0 = Monday .. 6 = Sunday` and `hour` is `0..=23`.
/// Automatically respects OS timezone and DST rules via `GetLocalTime`.
pub fn local_weekday_hour() -> (u8, u8) {
    let mut st = windows_sys::Win32::Foundation::SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    // SAFETY: `st` is a valid writable stack `SYSTEMTIME` struct passed to `GetLocalTime`.
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&raw mut st);
    }
    // Windows `wDayOfWeek` is 0=Sunday..6=Saturday -> map to 0=Monday..6=Sunday.
    let dow = u8::try_from((st.wDayOfWeek + 6) % 7).unwrap_or(0);
    let hour = u8::try_from(st.wHour % 24).unwrap_or(0);
    (dow, hour)
}

/// RAII guard closing a Win32 registry `HKEY` handle on drop.
struct HKeyGuard(windows_sys::Win32::System::Registry::HKEY);

impl Drop for HKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is an open handle returned by `RegCreateKeyExW` and
            // is closed exactly once on drop.
            unsafe {
                let _ = windows_sys::Win32::System::Registry::RegCloseKey(self.0);
            }
        }
    }
}

/// Reads the default (`""`) `REG_SZ` string value of `HKEY_CURRENT_USER\<subkey>`.
/// Returns `Ok(None)` when the key or default value does not exist.
pub fn hkcu_get_default_string(subkey: &str) -> Result<Option<String>, PlatformError> {
    hkcu_get_string(subkey, "")
}

/// The same for the value `name`; `""` is the default value.
pub fn hkcu_get_string(subkey: &str, name: &str) -> Result<Option<String>, PlatformError> {
    use windows_sys::Win32::System::Registry::RRF_RT_REG_SZ;

    let bytes = hkcu_get_value(subkey, name, RRF_RT_REG_SZ)?;
    Ok(bytes.map(|bytes| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|&unit| unit != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }))
}

/// The bytes of the `REG_BINARY` value `name`.
pub fn hkcu_get_binary(subkey: &str, name: &str) -> Result<Option<Vec<u8>>, PlatformError> {
    use windows_sys::Win32::System::Registry::RRF_RT_REG_BINARY;

    hkcu_get_value(subkey, name, RRF_RT_REG_BINARY)
}

/// Another type than `kind` is an error.
fn hkcu_get_value(subkey: &str, name: &str, kind: u32) -> Result<Option<Vec<u8>>, PlatformError> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegGetValueW};

    let subkey_w = to_wide_null(OsStr::new(subkey))?;
    let name_w = to_wide_null(OsStr::new(name))?;
    let mut byte_len: u32 = 0;
    // SAFETY: `subkey_w` and `name_w` are NUL-terminated UTF-16; a null data pointer queries the
    // required buffer size in bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            name_w.as_ptr(),
            kind,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut byte_len,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(PlatformError::Win32 {
            code: status,
            context: "RegGetValueW(size)",
        });
    }
    if byte_len == 0 {
        return Ok(Some(Vec::new()));
    }
    // Room for the NUL that the system adds to a text without one.
    let mut buf = vec![0u8; byte_len as usize + 2];
    let mut actual_bytes = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    // SAFETY: `buf` has `actual_bytes` writable bytes; both names are NUL-terminated.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            name_w.as_ptr(),
            kind,
            ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &raw mut actual_bytes,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(PlatformError::Win32 {
            code: status,
            context: "RegGetValueW(read)",
        });
    }
    buf.truncate(actual_bytes as usize);
    Ok(Some(buf))
}

/// Creates `HKEY_CURRENT_USER\<subkey>` (if missing) and sets its default (`""`)
/// value to `REG_SZ` `value`. Strictly HKCU-only (never HKLM).
pub fn hkcu_set_default_string(subkey: &str, value: &str) -> Result<(), PlatformError> {
    hkcu_set_string(subkey, "", value)
}

/// The same for the value `name`; `""` is the default value.
pub fn hkcu_set_string(subkey: &str, name: &str, value: &str) -> Result<(), PlatformError> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCreateKeyExW,
        RegSetValueExW,
    };

    let subkey_w = to_wide_null(OsStr::new(subkey))?;
    let name_w = to_wide_null(OsStr::new(name))?;
    let val_w = to_wide_null(OsStr::new(value))?;
    let mut hkey: HKEY = ptr::null_mut();
    // SAFETY: `subkey_w` is NUL-terminated UTF-16; `HKEY_CURRENT_USER` is per-user root;
    // `hkey` receives the opened handle guarded by `HKeyGuard`.
    let create_rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            ptr::null(),
            &raw mut hkey,
            ptr::null_mut(),
        )
    };
    if create_rc != ERROR_SUCCESS {
        return Err(PlatformError::Win32 {
            code: create_rc,
            context: "RegCreateKeyExW",
        });
    }
    let guard = HKeyGuard(hkey);
    let byte_len = u32::try_from(val_w.len() * 2).map_err(|_| {
        PlatformError::InvalidInput("registry value exceeds u32 byte length".to_owned())
    })?;
    // SAFETY: `guard.0` is valid for `KEY_SET_VALUE`; `name_w` and `val_w` are NUL-terminated UTF-16
    // with exact byte length `val_w.len() * 2`.
    let set_rc = unsafe {
        RegSetValueExW(
            guard.0,
            name_w.as_ptr(),
            0,
            REG_SZ,
            val_w.as_ptr().cast(),
            byte_len,
        )
    };
    if set_rc != ERROR_SUCCESS {
        return Err(PlatformError::Win32 {
            code: set_rc,
            context: "RegSetValueExW",
        });
    }
    Ok(())
}

/// Deletes the value `name` of `HKEY_CURRENT_USER\<subkey>`. Returns `Ok(false)` when absent.
pub fn hkcu_delete_value(subkey: &str, name: &str) -> Result<bool, PlatformError> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyValueW};

    let subkey_w = to_wide_null(OsStr::new(subkey))?;
    let name_w = to_wide_null(OsStr::new(name))?;
    // SAFETY: both names are NUL-terminated UTF-16; strictly deletes under `HKEY_CURRENT_USER`.
    let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, subkey_w.as_ptr(), name_w.as_ptr()) };
    match rc {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND => Ok(false),
        code => Err(PlatformError::Win32 {
            code,
            context: "RegDeleteKeyValueW",
        }),
    }
}

/// Deletes `HKEY_CURRENT_USER\<subkey>`. Returns `Ok(false)` when absent.
pub fn hkcu_delete_subkey(subkey: &str) -> Result<bool, PlatformError> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW};

    let subkey_w = to_wide_null(OsStr::new(subkey))?;
    // SAFETY: `subkey_w` is NUL-terminated UTF-16; strictly deletes under `HKEY_CURRENT_USER`.
    let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr()) };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if rc != ERROR_SUCCESS {
        return Err(PlatformError::Win32 {
            code: rc,
            context: "RegDeleteKeyW",
        });
    }
    Ok(true)
}

fn to_wide_null(s: &OsStr) -> Result<Vec<u16>, PlatformError> {
    let mut wide: Vec<u16> = Vec::with_capacity(s.len() + 1);
    for unit in s.encode_wide() {
        if unit == 0 {
            return Err(PlatformError::InvalidInput(
                "Windows path/string contains embedded NUL".to_owned(),
            ));
        }
        wide.push(unit);
    }
    wide.push(0);
    Ok(wide)
}

/// A request to the system not to go to sleep by itself. It ends when the handle is closed.
pub fn keep_system_awake(reason: &str) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::FromRawHandle as _;
    use windows_sys::Win32::System::Power::{
        PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows_sys::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };

    let mut text = to_wide_null(OsStr::new(reason)).ok()?;
    let context = REASON_CONTEXT {
        Version: 0, // POWER_REQUEST_CONTEXT_VERSION
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: text.as_mut_ptr(),
        },
    };
    // SAFETY: `context` and its NUL-terminated `text` live until after the call, which copies them.
    let handle = unsafe { PowerCreateRequest(&raw const context) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: a new and valid handle that nobody else owns.
    let request = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) };
    // SAFETY: `handle` is open, because `request` lives.
    let set = unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) };
    (set != 0).then_some(request)
}

/// Moves a file or a folder to the recycle bin. Without one that can take it, nothing happens.
pub fn move_to_trash(path: &Path) -> Result<(), PlatformError> {
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };

    // Fits: the largest one is 0x400.
    #[allow(clippy::cast_possible_truncation)]
    const FLAGS: u16 = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;

    let mut from = to_wide_null(path.as_os_str())?;
    // The call knows neither longer paths nor the `\\?\` form, and it would take wildcards.
    let plain = path.is_absolute()
        && from.len() <= 260
        && !from.starts_with(&[u16::from(b'\\'), u16::from(b'\\'), u16::from(b'?')])
        && !from
            .iter()
            .any(|&unit| unit == u16::from(b'*') || unit == u16::from(b'?'));
    if !plain || !fits_in_recycle_bin(path)? {
        return Err(PlatformError::Unsupported("recycle bin".to_owned()));
    }
    // The list of paths ends with an empty one.
    from.push(0);
    // The shell wants a thread that it can use as it likes.
    let code = thread::spawn(move || {
        // SAFETY: no reserved pointer; matched by `CoUninitialize` when it succeeds.
        let com = unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        let mut operation = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            fFlags: FLAGS,
            ..SHFILEOPSTRUCTW::default()
        };
        // SAFETY: `operation` is valid, and `from` ends with two NUL and lives until the end.
        let code = unsafe { SHFileOperationW(&raw mut operation) };
        if com >= 0 {
            // SAFETY: `CoInitializeEx` has succeeded on this thread.
            unsafe { CoUninitialize() };
        }
        if operation.fAnyOperationsAborted == 0 {
            code
        } else {
            1223 // ERROR_CANCELLED
        }
    })
    .join()
    .unwrap_or(1);
    match u32::try_from(code) {
        Ok(0) if !path.exists() => Ok(()),
        code => Err(PlatformError::Win32 {
            code: code.unwrap_or(1),
            context: "SHFileOperationW",
        }),
    }
}

/// The shell deletes for good, without a word, what is too large for the bin or lies on a drive
/// without one.
fn fits_in_recycle_bin(path: &Path) -> Result<bool, PlatformError> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeNameForVolumeMountPointW,
    };
    const DRIVE_FIXED: u32 = 3;
    const BINS: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume";

    let root = volume_root(path.parent().unwrap_or(path))?;
    // SAFETY: `root` is NUL-terminated.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Ok(false);
    }
    let mut name = [0u16; 64];
    // SAFETY: `root` is NUL-terminated and ends with a backslash; `name` has 64 units.
    let named = unsafe { GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), 64) };
    let name = String::from_utf16_lossy(&name);
    let volume = name.find('{').zip(name.find('}'));
    let key = volume
        .filter(|_| named != 0)
        .map(|(from, to)| format!(r"{BINS}\{}", &name[from..=to]));
    let number = |value: &str| -> Option<u64> {
        let bytes = hkcu_get_value(
            key.as_deref()?,
            value,
            windows_sys::Win32::System::Registry::RRF_RT_REG_DWORD,
        );
        let bytes: [u8; 4] = bytes.ok()??.try_into().ok()?;
        Some(u64::from(u32::from_le_bytes(bytes)))
    };
    if number("NukeOnDelete") == Some(1) {
        return Ok(false);
    }
    let limit = if let Some(megabytes) = number("MaxCapacity") {
        megabytes << 20
    } else {
        let mut total = 0u64;
        // SAFETY: `root` is NUL-terminated, and `total` can be written.
        let known = unsafe {
            GetDiskFreeSpaceExW(
                root.as_ptr(),
                ptr::null_mut(),
                &raw mut total,
                ptr::null_mut(),
            )
        };
        if known == 0 {
            return Ok(false);
        }
        // What Windows takes until the user changes it: 10 % of the first 40 GB, 5 % of the rest.
        total / 20 + total.min(40 << 30) / 20
    };
    Ok(crate::trash::size_of(path)? <= limit)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn current_user_sid_sddl_and_security_descriptor_succeed_and_drop_cleanly() {
        let sid = current_user_sid_string().expect("query current user SID");
        assert!(sid.starts_with("S-1-"), "unexpected SID: {sid}");

        let sddl = build_current_user_sddl().expect("build SDDL");
        assert_eq!(sddl, format!("D:P(A;;GA;;;{sid})"));

        let sd = OwnedSecurityDescriptor::for_current_user().expect("create security descriptor");
        let sa = sd.as_security_attributes();
        assert!(!sa.lpSecurityDescriptor.is_null());
        assert_eq!(sa.bInheritHandle, 0);
        drop(sd);
    }

    #[test]
    fn write_zone_identifier_ads_persists_sanitized_motw_on_ntfs() {
        let dir = TempDir::new().expect("tempdir");
        let info = probe_volume(dir.path()).expect("probe");
        if !info.supports_motw {
            return;
        }

        let target = dir.path().join("installer.exe.ddpart");
        fs::write(&target, b"MZ-test").expect("write target");

        let meta = OriginMetadata {
            host_url: "https://user:pass@cdn.example.com/installer.exe?X-Amz-Signature=secret"
                .to_owned(),
            referrer_url: Some("https://example.com/download?tok=1".to_owned()),
            timestamp_secs: 1_797_619_200,
        };
        write_zone_identifier_ads(&target, &meta).expect("write Zone.Identifier ADS");

        let mut ads_path = OsString::from(target.as_os_str());
        ads_path.push(":Zone.Identifier");
        let content = fs::read_to_string(&ads_path).expect("read Zone.Identifier ADS");
        assert!(content.starts_with("[ZoneTransfer]\r\nZoneId=3\r\n"));
        assert!(content.contains("HostUrl=https://cdn.example.com/installer.exe\r\n"));
        assert!(!content.contains("secret"));
        assert!(!content.contains("pass"));
    }

    #[test]
    fn a_file_of_the_system_is_not_owned_by_the_user() {
        let own = tempfile::tempfile().expect("own file");
        assert!(is_owned_by_current_user(&own).expect("owner"));
        // `TrustedInstaller` owns it.
        let root = std::env::var_os("SystemRoot").expect("SystemRoot");
        let system = File::open(Path::new(&root).join("System32").join("ntdll.dll"));
        assert!(!is_owned_by_current_user(&system.expect("system file")).expect("owner"));
    }

    #[test]
    fn hkcu_registry_round_trip_and_cleanup() {
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = hkcu_delete_subkey(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let subkey = format!(
            "Software\\Google\\Chrome\\NativeMessagingHosts\\io.github.mfayize.downdeck.native_host.test.{}.{nanos}",
            std::process::id()
        );
        let _cleanup = Cleanup(subkey.clone());

        assert_eq!(hkcu_get_default_string(&subkey).expect("absent"), None);
        hkcu_set_default_string(&subkey, "C:\\test\\manifest.json").expect("set");
        assert_eq!(
            hkcu_get_default_string(&subkey).expect("get"),
            Some("C:\\test\\manifest.json".to_owned())
        );
        assert!(hkcu_delete_subkey(&subkey).expect("delete"));
        assert_eq!(hkcu_get_default_string(&subkey).expect("deleted"), None);
    }
}
