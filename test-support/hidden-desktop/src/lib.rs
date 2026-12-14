//! Test support: run GUI processes on a private Windows desktop that is never shown, so tests that need a real
//! game client stay off the user's screen.
//!
//! A desktop created with `CreateDesktopW` belongs to the current window station but is never switched to;
//! windows created on it exist and render, but nobody sees them. Windows only; elsewhere this crate is empty.

#![cfg(windows)]

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE, WAIT_OBJECT_0};
use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, HDESK};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, STARTUPINFOW, TerminateProcess,
    WaitForSingleObject,
};

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Quote one argument by the rules `CommandLineToArgvW` and the MSVC runtime use to split command lines.
fn quote(arg: &str, out: &mut String) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
}

fn command_line(program: &Path, args: &[String]) -> String {
    let mut line = String::new();
    quote(&program.to_string_lossy(), &mut line);
    for arg in args {
        line.push(' ');
        quote(arg, &mut line);
    }
    line
}

/// A private desktop. Closed on drop (Windows destroys it once no process uses it).
pub struct HiddenDesktop {
    handle: HDESK,
    name: String,
}

impl HiddenDesktop {
    /// Create a uniquely named desktop for this process.
    pub fn new() -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("hidden-desktop-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let wname = wide(OsStr::new(&name));
        // SAFETY: wname is a NUL-terminated UTF-16 string that outlives the call; the optional pointers are null.
        let handle = unsafe {
            CreateDesktopW(wname.as_ptr(), std::ptr::null(), std::ptr::null(), 0, GENERIC_ALL, std::ptr::null())
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(HiddenDesktop { handle, name })
    }

    /// Start `program` with `args` on this desktop, without a console window.
    pub fn spawn(&self, program: &Path, args: &[String]) -> io::Result<HiddenProcess> {
        let mut line = wide(OsStr::new(&command_line(program, args)));
        let mut desktop = wide(OsStr::new(&self.name));
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: desktop.as_mut_ptr(),
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        // SAFETY: every pointer is either null or points to a live, NUL-terminated buffer or initialized struct
        // that outlives the call; CreateProcessW may write to `line`, which is mutable and owned here.
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                CREATE_NO_WINDOW,
                std::ptr::null(),
                std::ptr::null(),
                &startup,
                &mut info,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the thread handle is valid and not used again.
        unsafe { CloseHandle(info.hThread) };
        Ok(HiddenProcess { handle: info.hProcess, pid: info.dwProcessId })
    }
}

impl Drop for HiddenDesktop {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateDesktopW and is closed exactly once.
        unsafe { CloseDesktop(self.handle) };
    }
}

/// A process started on a hidden desktop. Killed (by its own handle) on drop if still running.
pub struct HiddenProcess {
    handle: HANDLE,
    pub pid: u32,
}

// The process handle may be used from any thread.
unsafe impl Send for HiddenProcess {}

impl HiddenProcess {
    /// The exit code, if the process has exited.
    pub fn try_wait(&self) -> Option<u32> {
        // SAFETY: the handle is valid until drop.
        if unsafe { WaitForSingleObject(self.handle, 0) } != WAIT_OBJECT_0 {
            return None;
        }
        let mut code = 0;
        // SAFETY: as above; `code` is a valid out pointer.
        unsafe { GetExitCodeProcess(self.handle, &mut code) };
        Some(code)
    }

    pub fn kill(&mut self) {
        if self.try_wait().is_none() {
            // SAFETY: the handle is valid until drop. Waiting makes sure files are closed before returning.
            unsafe {
                TerminateProcess(self.handle, 1);
                WaitForSingleObject(self.handle, 10_000);
            }
        }
    }
}

impl Drop for HiddenProcess {
    fn drop(&mut self) {
        self.kill();
        // SAFETY: closed exactly once.
        unsafe { CloseHandle(self.handle) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quoted(arg: &str) -> String {
        let mut s = String::new();
        quote(arg, &mut s);
        s
    }

    #[test]
    fn quoting_follows_the_msvc_rules() {
        assert_eq!(quoted("plain"), "plain");
        assert_eq!(quoted(""), r#""""#);
        assert_eq!(quoted("a b"), r#""a b""#);
        assert_eq!(quoted(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quoted(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quoted(r"C:\no\space"), r"C:\no\space");
    }

    #[test]
    fn runs_a_process_on_the_hidden_desktop() {
        let desktop = HiddenDesktop::new().unwrap();
        let cmd = Path::new(&std::env::var("ComSpec").unwrap()).to_path_buf();
        let process = desktop.spawn(&cmd, &["/c".into(), "exit 7".into()]).unwrap();
        let start = std::time::Instant::now();
        while process.try_wait().is_none() {
            assert!(start.elapsed().as_secs() < 10, "process did not exit");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(process.try_wait(), Some(7));
    }
}
