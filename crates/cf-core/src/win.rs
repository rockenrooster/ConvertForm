//! The Windows calls the app needs: text conversion, error text, shell, file identity and times, process priority,
//! pausing and killing worker processes, keeping the PC awake during a batch, the taskbar button's progress, and the
//! single-instance check.

use std::ffi::c_void;
use std::mem::zeroed;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, FILETIME, GENERIC_READ, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, GetFileTime, OPEN_EXISTING, SetFileTime,
};
use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::Diagnostics::Debug::{FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS, FormatMessageW};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;
use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CreateMutexW, GetCurrentProcess, GetCurrentThread, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetPriorityClass, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    THREAD_PRIORITY_BELOW_NORMAL,    THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MessageBoxW, SW_RESTORE, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow,
};
use windows_sys::core::{BOOL, GUID, HRESULT};

use crate::{Error, Result};

pub fn last_error() -> u32 {
    unsafe { GetLastError() }
}

/// The system's text for a Win32 error code, e.g. "Access is denied."
pub fn error_message(code: u32) -> String {
    let mut buffer = [0u16; 512];
    let length = unsafe {
        FormatMessageW(FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS, null(), code, 0, buffer.as_mut_ptr(), buffer.len() as u32, null())
    };
    let text = String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())]);
    let text = text.trim_end();
    if text.is_empty() { format!("Windows error {code}") } else { text.to_string() }
}

/// NUL-terminated UTF-16 copy of `text`, for passing to W APIs.
pub fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// NUL-terminated UTF-16 copy of a path. Paths longer than MAX_PATH get the `\\?\` prefix, so they open even where
/// the long-path setting is off.
pub fn path_wide(path: &Path) -> Vec<u16> {
    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    let mut out = Vec::with_capacity(raw.len() + 8);
    if raw.len() >= 248 && path.is_absolute() && !raw.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]) {
        if raw.starts_with(&[b'\\' as u16, b'\\' as u16]) {
            out.extend("\\\\?\\UNC".encode_utf16());
            out.extend_from_slice(&raw[1..]);
        } else {
            out.extend("\\\\?\\".encode_utf16());
            out.extend(raw.iter().map(|&unit| if unit == b'/' as u16 { b'\\' as u16 } else { unit }));
        }
    } else {
        out.extend_from_slice(&raw);
    }
    out.push(0);
    out
}

/// Decodes up to the first NUL (or the whole slice when there is none).
pub fn from_wide_nul(text: &[u16]) -> String {
    let end = text.iter().position(|&unit| unit == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// Opens a file, folder or program the way Explorer would.
pub fn shell_execute(file: &str, parameters: Option<&str>, verb: Option<&str>) -> Result<()> {
    let file = to_wide(file);
    let parameters = parameters.map(to_wide);
    let verb = verb.map(to_wide);
    let mut info: SHELLEXECUTEINFOW = unsafe { zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    // NOASYNC: finish launching before returning, because the caller may exit right away.
    info.fMask = SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC;
    info.lpFile = file.as_ptr();
    info.lpParameters = parameters.as_ref().map_or(null(), |text| text.as_ptr());
    info.lpVerb = verb.as_ref().map_or(null(), |text| text.as_ptr());
    info.nShow = SW_SHOWNORMAL;
    if unsafe { ShellExecuteExW(&mut info) } != 0 { Ok(()) } else { Err(Error::msg(error_message(last_error()))) }
}

/// Opens a file or folder; a failure is ignored (the click simply does nothing).
pub fn open(path: &Path) {
    let _ = shell_execute(&path.to_string_lossy(), None, None);
}

/// Opens Explorer with the file selected.
pub fn show_in_folder(path: &Path) {
    let _ = shell_execute("explorer.exe", Some(&format!("/select,\"{}\"", path.display())), None);
}

/// A plain Windows message box (for failures before the window exists).
pub fn message_box(title: &str, text: &str) {
    let (title, text) = (to_wide(title), to_wide(text));
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND) };
}

/// Takes the current folder out of Windows' search for DLLs: for a file sent from a USB stick, that folder is the stick's.
pub fn no_dlls_from_the_current_folder() {
    unsafe { SetDllDirectoryW([0u16].as_ptr()) };
}

/// Lets a GUI-subsystem exe print to the console it was started from (the command line). False when there is none.
pub fn attach_parent_console() -> bool {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn open_for(path: &Path, access: u32) -> Option<Handle> {
    let wide = path_wide(path);
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    (handle != INVALID_HANDLE_VALUE && !handle.is_null()).then_some(Handle(handle))
}

/// A file's identity: its volume and file ID, which stay the same whatever path reaches it (mapped drive or UNC,
/// `subst`, junction, symbolic link).
pub fn file_id(path: &Path) -> Option<(u64, u64, u64)> {
    let handle = open_for(path, GENERIC_READ)?;
    let mut info: FILE_ID_INFO = unsafe { zeroed() };
    // FileIdInfo has 128-bit IDs (needed on ReFS); older servers answer only the 64-bit query.
    if unsafe { GetFileInformationByHandleEx(handle.0, FileIdInfo, (&mut info as *mut FILE_ID_INFO).cast(), size_of::<FILE_ID_INFO>() as u32) } != 0 {
        let id = info.FileId.Identifier;
        let high = u64::from_le_bytes(id[8..16].try_into().unwrap_or_default());
        let low = u64::from_le_bytes(id[0..8].try_into().unwrap_or_default());
        return Some((info.VolumeSerialNumber, high, low));
    }
    let mut basic: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    if unsafe { GetFileInformationByHandle(handle.0, &mut basic) } != 0 {
        return Some((basic.dwVolumeSerialNumber as u64, 0, ((basic.nFileIndexHigh as u64) << 32) | basic.nFileIndexLow as u64));
    }
    None
}

/// True only when both paths open the same file; false when that cannot be determined.
pub fn same_file(first: &Path, second: &Path) -> bool {
    match (file_id(first), file_id(second)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// A file's creation and last-write times, as FILETIMEs (100 ns since 1601).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileTimes {
    pub created: u64,
    pub modified: u64,
}

pub fn file_times(path: &Path) -> Option<FileTimes> {
    let handle = open_for(path, GENERIC_READ)?;
    let (mut created, mut accessed, mut written): (FILETIME, FILETIME, FILETIME) = unsafe { (zeroed(), zeroed(), zeroed()) };
    if unsafe { GetFileTime(handle.0, &mut created, &mut accessed, &mut written) } == 0 {
        return None;
    }
    let join = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    Some(FileTimes { created: join(created), modified: join(written) })
}

/// Gives a file the creation and last-write times of another (`None` leaves that time alone).
pub fn set_file_times(path: &Path, created: Option<u64>, modified: Option<u64>) -> bool {
    let Some(handle) = open_for(path, FILE_WRITE_ATTRIBUTES) else {
        return false;
    };
    let split = |t: u64| FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    let created = created.map(split);
    let modified = modified.map(split);
    unsafe {
        SetFileTime(
            handle.0,
            created.as_ref().map_or(null(), |t| t as *const FILETIME),
            null(),
            modified.as_ref().map_or(null(), |t| t as *const FILETIME),
        ) != 0
    }
}

/// How hard this process (and the workers it starts, which inherit it) competes for the CPU.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize, Default)]
pub enum Priority {
    /// Only when nothing else wants the CPU.
    Low,
    /// Below other programs: the PC stays responsive during a batch (the default, as in Resizer3).
    #[default]
    BelowNormal,
    Normal,
}

impl Priority {
    pub fn class(self) -> u32 {
        match self {
            Priority::Low => IDLE_PRIORITY_CLASS,
            Priority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            Priority::Normal => NORMAL_PRIORITY_CLASS,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Priority::Low => "Low",
            Priority::BelowNormal => "Below normal",
            Priority::Normal => "Normal",
        }
    }
}

/// A worker thread's priority: below the window's own, so the window stays quick while every core works.
pub fn set_current_thread_priority(priority: Priority) {
    let level = match priority {
        Priority::Low => THREAD_PRIORITY_LOWEST,
        Priority::BelowNormal => THREAD_PRIORITY_BELOW_NORMAL,
        Priority::Normal => THREAD_PRIORITY_NORMAL,
    };
    unsafe { SetThreadPriority(GetCurrentThread(), level) };
}

/// The window's thread goes before every other thread of the app. The codecs start threads of their own (JPEG XL, HEIF,
/// AVIF, WebP), at normal priority whatever the workers have: with every core busy, a click must not wait behind them.
pub fn put_window_thread_first() {
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
}

pub fn set_process_priority(priority: Priority) {
    unsafe { SetPriorityClass(GetCurrentProcess(), priority.class()) };
}

pub fn set_child_priority(child: &std::process::Child, priority: Priority) {
    unsafe { SetPriorityClass(child.as_raw_handle() as HANDLE, priority.class()) };
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}

/// Pauses every thread of a worker process (an encode stops where it is, using no CPU).
pub fn suspend_process(child: &std::process::Child) -> bool {
    unsafe { NtSuspendProcess(child.as_raw_handle() as HANDLE) >= 0 }
}

pub fn resume_process(child: &std::process::Child) -> bool {
    unsafe { NtResumeProcess(child.as_raw_handle() as HANDLE) >= 0 }
}

/// A Job Object that kills every worker in it when the app ends, however it ends: no encoder is left running.
pub struct Job(HANDLE);

// A job handle may be used from any thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    pub fn new() -> Option<Job> {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return None;
        }
        let job = Job(handle);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        (ok != 0).then_some(job)
    }

    pub fn assign(&self, child: &std::process::Child) -> bool {
        unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

/// Keeps the PC from sleeping while it lives (a batch running overnight finishes). The display may still turn off.
pub struct StayAwake(());

impl StayAwake {
    pub fn new() -> StayAwake {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        StayAwake(())
    }
}

impl Default for StayAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// The visible top-level window of another running copy of this exe (by its file name), if any.
fn other_window() -> HWND {
    struct Search {
        exe: String,
        own: u32,
        found: HWND,
    }
    unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> BOOL {
        let search = unsafe { &mut *(data as *mut Search) };
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
        if pid == search.own || unsafe { IsWindowVisible(window) } == 0 {
            return 1;
        }
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return 1;
        }
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut length) };
        unsafe { CloseHandle(process) };
        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        if ok != 0 && path.rsplit('\\').next().is_some_and(|name| name.eq_ignore_ascii_case(&search.exe)) {
            search.found = window;
            return 0;
        }
        1
    }
    let exe = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
    let mut search = Search { exe, own: std::process::id(), found: null_mut() };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    search.found
}

/// True when this is the only running copy (per instance name). A second start brings the first window forward and
/// returns false. The mutex is held for the life of the process.
pub fn single_instance(name: &str) -> bool {
    let name = to_wide(&format!("Local\\{name}.SingleInstance"));
    let handle = unsafe { CreateMutexW(null(), 1, name.as_ptr()) };
    if handle.is_null() || last_error() != ERROR_ALREADY_EXISTS {
        return true;
    }
    for _ in 0..30 {
        let window = other_window();
        if !window.is_null() {
            unsafe {
                if IsIconic(window) != 0 {
                    ShowWindow(window, SW_RESTORE);
                }
                SetForegroundWindow(window);
            }
            return false;
        }
        match unsafe { WaitForSingleObject(handle, 500) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => return true,
            _ => {}
        }
    }
    false
}

/// What the taskbar button's progress bar shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Progress {
    None,
    /// Green, this many thousandths full.
    Normal(u64),
    /// Yellow: paused.
    Paused(u64),
    /// Red and full: the batch ended with failures.
    Error,
}

const CLSID_TASKBAR_LIST: GUID = GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
const IID_ITASKBAR_LIST3: GUID = GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);
const TBPF_NOPROGRESS: i32 = 0;
const TBPF_NORMAL: i32 = 2;
const TBPF_ERROR: i32 = 4;
const TBPF_PAUSED: i32 = 8;

/// ITaskbarList3's methods as far as SetProgressState, in their order (IUnknown, ITaskbarList, ITaskbarList2, then 3).
#[repr(C)]
struct TaskbarListVtbl {
    _query_interface: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    hr_init: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    _add_tab_to_mark_fullscreen: [usize; 5],
    set_progress_value: unsafe extern "system" fn(*mut c_void, HWND, u64, u64) -> HRESULT,
    set_progress_state: unsafe extern "system" fn(*mut c_void, HWND, i32) -> HRESULT,
}

/// The taskbar button's progress bar (ITaskbarList3), used from the window's own thread.
pub struct Taskbar {
    list: *mut *const TaskbarListVtbl,
    shown: Option<(Progress, Instant)>,
}

impl Taskbar {
    pub fn new() -> Option<Taskbar> {
        unsafe {
            CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            let mut p: *mut c_void = null_mut();
            if CoCreateInstance(&CLSID_TASKBAR_LIST, null_mut(), CLSCTX_INPROC_SERVER, &IID_ITASKBAR_LIST3, &mut p) < 0 || p.is_null() {
                return None;
            }
            let list = p as *mut *const TaskbarListVtbl;
            if ((**list).hr_init)(p) < 0 {
                ((**list).release)(p);
                return None;
            }
            Some(Taskbar { list, shown: None })
        }
    }

    /// Shows `progress` on the button of `window`; sent again every two seconds (Explorer may have restarted).
    pub fn show(&mut self, window: HWND, progress: Progress) {
        let again = progress != Progress::None && self.shown.is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(2));
        if self.shown.is_some_and(|(p, _)| p == progress) && !again {
            return;
        }
        unsafe {
            let (v, p) = (&**self.list, self.list as *mut c_void);
            match progress {
                Progress::None => {
                    (v.set_progress_state)(p, window, TBPF_NOPROGRESS);
                }
                Progress::Normal(k) => {
                    (v.set_progress_state)(p, window, TBPF_NORMAL);
                    (v.set_progress_value)(p, window, k.min(1000), 1000);
                }
                Progress::Paused(k) => {
                    (v.set_progress_state)(p, window, TBPF_PAUSED);
                    (v.set_progress_value)(p, window, k.min(1000), 1000);
                }
                Progress::Error => {
                    (v.set_progress_state)(p, window, TBPF_ERROR);
                    (v.set_progress_value)(p, window, 1000, 1000);
                }
            }
        }
        self.shown = Some((progress, Instant::now()));
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        unsafe { ((**self.list).release)(self.list as *mut c_void) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paths_get_the_extended_prefix() {
        let short = from_wide_nul(&path_wide(Path::new("C:\\a\\b.txt")));
        assert_eq!(short, "C:\\a\\b.txt");
        let long = format!("C:\\{}\\x.jpg", "d".repeat(300));
        assert!(from_wide_nul(&path_wide(Path::new(&long))).starts_with("\\\\?\\C:\\ddd"));
        let unc = format!("\\\\server\\share\\{}\\x.jpg", "d".repeat(300));
        assert!(from_wide_nul(&path_wide(Path::new(&unc))).starts_with("\\\\?\\UNC\\server\\share\\ddd"));
    }

    #[test]
    fn identity_sees_through_different_paths() {
        let dir = std::env::temp_dir().join(format!("cf-win-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let other = dir.join(".").join("a.txt");
        assert!(same_file(&file, &other));
        let different = dir.join("b.txt");
        std::fs::write(&different, b"y").unwrap();
        assert!(!same_file(&file, &different));
        assert!(!same_file(&file, &dir.join("missing.txt")));
        let times = file_times(&file).unwrap();
        assert!(set_file_times(&different, None, Some(times.modified - 10_000_000)));
        assert_eq!(file_times(&different).unwrap().modified, times.modified - 10_000_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Physical memory free right now, in bytes (0 if unknown).
pub fn available_memory() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 { 0 } else { status.ullAvailPhys }
}

// ------------------------------------------------------------------------------- files sent to the running window

/// The pipe the running window listens on for files given to a later start (Send to, a double-click while it is
/// open). Local only; other user accounts cannot write to it (a pipe's default security lets them read at most).
fn open_pipe_name(instance: &str) -> Vec<u16> {
    to_wide(&format!(r"\\.\pipe\{instance}.Open"))
}

/// Hands `paths` to the running instance's window. True if it took them.
pub fn send_to_running(instance: &str, paths: &[std::path::PathBuf]) -> bool {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, GENERIC_WRITE};
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
    // UTF-16, each path ended by a NUL: every Windows path survives the trip.
    let mut bytes = Vec::new();
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain([0]) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    let name = open_pipe_name(instance);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let pipe = unsafe { CreateFileW(name.as_ptr(), GENERIC_WRITE, 0, null(), OPEN_EXISTING, 0, null_mut()) };
        if pipe != INVALID_HANDLE_VALUE {
            let mut written_all = true;
            for chunk in bytes.chunks(32 * 1024) {
                let mut written = 0u32;
                if unsafe { WriteFile(pipe, chunk.as_ptr(), chunk.len() as u32, &mut written, null_mut()) } == 0 || written as usize != chunk.len() {
                    written_all = false;
                    break;
                }
            }
            unsafe { CloseHandle(pipe) };
            return written_all;
        }
        match unsafe { GetLastError() } {
            ERROR_PIPE_BUSY => unsafe {
                WaitNamedPipeW(name.as_ptr(), 500);
            },
            // The window is still starting: its pipe is not there yet.
            ERROR_FILE_NOT_FOUND => std::thread::sleep(Duration::from_millis(100)),
            _ => return false,
        }
    }
    false
}

/// Listens for files from later starts (see [send_to_running]) and calls `on_paths` with each start's files.
pub fn listen_for_paths(instance: &str, on_paths: impl Fn(Vec<std::path::PathBuf>) + Send + 'static) {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::ERROR_PIPE_CONNECTED;
    use windows_sys::Win32::Storage::FileSystem::{PIPE_ACCESS_INBOUND, ReadFile};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    let name = open_pipe_name(instance);
    let spawned = std::thread::Builder::new().name("open-files".into()).spawn(move || {
        let mut told = false;
        loop {
            let pipe = unsafe {
                CreateNamedPipeW(
                    name.as_ptr(),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    0,
                    64 * 1024,
                    0,
                    null(),
                )
            };
            if pipe == INVALID_HANDLE_VALUE {
                // Tried again: files sent later should still arrive.
                if !std::mem::replace(&mut told, true) {
                    crate::log::write("the pipe for files sent to this window could not be made");
                }
                std::thread::sleep(Duration::from_secs(5));
                continue;
            }
            let connected = unsafe { ConnectNamedPipe(pipe, null_mut()) } != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                let mut bytes = Vec::new();
                let mut buffer = [0u8; 16 * 1024];
                loop {
                    let mut read = 0u32;
                    let ok = unsafe { ReadFile(pipe, buffer.as_mut_ptr(), buffer.len() as u32, &mut read, null_mut()) };
                    if ok == 0 || read == 0 || bytes.len() > 64 << 20 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..read as usize]);
                }
                let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                let paths: Vec<std::path::PathBuf> =
                    units.split(|&u| u == 0).filter(|s| !s.is_empty()).map(|s| std::ffi::OsString::from_wide(s).into()).collect();
                on_paths(paths);
            }
            unsafe {
                DisconnectNamedPipe(pipe);
                CloseHandle(pipe);
            }
        }
    });
    if spawned.is_err() {
        crate::log::write("the thread for files sent to this window could not start");
    }
}
