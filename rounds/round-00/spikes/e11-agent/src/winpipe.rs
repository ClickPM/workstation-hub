// Win32 helpers: current-user SID, restricted pipe security descriptor,
// overlapped pipe I/O, server-process image verification.
//
// NOTE: synchronous pipe file objects serialize all I/O per object, so a
// blocked ReadFile would freeze WriteFile on the same instance. The server
// therefore uses FILE_FLAG_OVERLAPPED and manual overlapped ReadFile/WriteFile.
use anyhow::{Result, anyhow};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree, WAIT_OBJECT_0};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, INFINITE, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
    CreateEventW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, ResetEvent, WaitForSingleObject,
};
use windows::core::{HSTRING, PWSTR};

pub fn current_user_sid_string() -> Result<String> {
    // SAFETY: token handle valid (opened, closed before return); buffer sized per the
    // OS-reported length; SID string freed with LocalFree after copying.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut len: u32 = 0;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut _),
            len,
            &mut len,
        )?;
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(tu.User.Sid, &mut s)?;
        let out = s.to_string()?;
        LocalFree(Some(HLOCAL(s.0 as *mut _)));
        CloseHandle(token)?;
        Ok(out)
    }
}

/// Returns (security attributes, raw SD pointer). The SD is intentionally
/// never freed (process-lifetime objects).
pub fn make_restricted_sa(sddl: &str) -> Result<(SECURITY_ATTRIBUTES, PSECURITY_DESCRIPTOR)> {
    // SAFETY: returned SD is intentionally leaked (process lifetime), so `sa` never
    // dangles; ConvertStringSecurityDescriptorToSecurityDescriptorW output is valid.
    unsafe {
        let hsddl = HSTRING::from(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &hsddl,
            SDDL_REVISION_1,
            &mut sd,
            None,
        )?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        Ok((sa, sd))
    }
}

pub fn pipe_name(sid: &str) -> String {
    format!(r"\\.\pipe\workstation-hub.{sid}")
}

/// Create one overlapped pipe instance. `first` adds FILE_FLAG_FIRST_PIPE_INSTANCE.
pub fn create_pipe_instance(
    name: &str,
    sa: *const SECURITY_ATTRIBUTES,
    first: bool,
) -> Result<HANDLE> {
    // SAFETY: `sa` (when non-null) points at a valid SECURITY_ATTRIBUTES whose SD
    // outlives the call; wide name is a valid null-terminated UTF-16 string.
    unsafe {
        let wide = HSTRING::from(name);
        let mut openmode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        if first {
            openmode = FILE_FLAG_FIRST_PIPE_INSTANCE | PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
        }
        let h = CreateNamedPipeW(
            &wide,
            openmode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            16,
            65536,
            65536,
            0,
            Some(sa),
        );
        if h.is_invalid() {
            Err(anyhow!(
                "CreateNamedPipeW failed: {}",
                windows::core::Error::from_thread()
            ))
        } else {
            Ok(h)
        }
    }
}

fn last_error() -> u32 {
    windows::core::Error::from_thread().code().0 as u32
}

/// Block until a client connects (overlapped ConnectNamedPipe).
pub fn accept_pipe(h: HANDLE) -> Result<()> {
    // SAFETY: valid pipe instance handle; `ov` and `ev` outlive the connect because we
    // wait for completion inline before returning.
    unsafe {
        let ev = CreateEventW(None, true, false, None)?;
        let mut ov = OVERLAPPED {
            hEvent: ev,
            ..Default::default()
        };
        let r = ConnectNamedPipe(h, Some(&mut ov));
        let out = match r {
            Ok(()) => Ok(()),
            Err(e) => {
                let code = e.code().0 as u32;
                // 0x80070213 = ERROR_PIPE_CONNECTED, 0x800703E5 = ERROR_IO_PENDING
                if code == 0x80070213 {
                    Ok(())
                } else if code == 0x800703E5 {
                    WaitForSingleObject(ev, INFINITE);
                    let mut n: u32 = 0;
                    match GetOverlappedResult(h, &ov, &mut n, false) {
                        Ok(()) => Ok(()),
                        Err(e2) => {
                            if e2.code().0 as u32 == 0x80070213 {
                                Ok(())
                            } else {
                                Err(e2.into())
                            }
                        }
                    }
                } else {
                    Err(e.into())
                }
            }
        };
        CloseHandle(ev)?;
        out
    }
}

/// Overlapped pipe handle shared by one reader thread and one writer thread.
/// The read event is only ever used by the reader thread, the write event only
/// by the writer thread, so one struct can be shared without extra locking.
pub struct OvPipe {
    pub h: HANDLE,
    rev: HANDLE,
    wev: HANDLE,
}

// SAFETY: the pipe handle supports concurrent overlapped operations as long as
// each uses a distinct OVERLAPPED; read uses only `rev`, write uses only `wev`.
unsafe impl Send for OvPipe {}
// SAFETY: same reasoning; concurrent &self read/write touch disjoint events.
unsafe impl Sync for OvPipe {}

impl OvPipe {
    pub fn new(h: HANDLE) -> Result<Self> {
        // SAFETY: event creation with default security; failure surfaced as Err.
        unsafe {
            let rev = CreateEventW(None, true, false, None)?;
            let wev = CreateEventW(None, true, false, None)?;
            Ok(Self { h, rev, wev })
        }
    }

    /// Read up to buf.len() bytes; Ok(None) = EOF / broken pipe.
    pub fn read(&self, buf: &mut [u8]) -> Result<Option<usize>> {
        // SAFETY: valid overlapped pipe handle; `ov` and `buf` outlive the operation
        // because completion is always awaited inline; only the reader thread uses `rev`.
        unsafe {
            let mut ov = OVERLAPPED {
                hEvent: self.rev,
                ..Default::default()
            };
            let _ = ResetEvent(self.rev);
            match ReadFile(self.h, Some(buf), None, Some(&mut ov)) {
                Ok(()) => {
                    let mut n: u32 = 0;
                    GetOverlappedResult(self.h, &ov, &mut n, false)?;
                    Ok(Some(n as usize))
                }
                Err(e) => {
                    let code = e.code().0 as u32;
                    if code == 0x800703E5 {
                        // ERROR_IO_PENDING
                        let wr = WaitForSingleObject(self.rev, INFINITE);
                        if wr != WAIT_OBJECT_0 {
                            return Err(anyhow!("read wait failed: {}", last_error()));
                        }
                        let mut n: u32 = 0;
                        match GetOverlappedResult(self.h, &ov, &mut n, false) {
                            Ok(()) => Ok(Some(n as usize)),
                            Err(e2) => {
                                let c2 = e2.code().0 as u32;
                                // ERROR_BROKEN_PIPE 109, ERROR_HANDLE_EOF 38, ERROR_NO_DATA 232
                                if c2 == 0x8007006D || c2 == 0x80070026 || c2 == 0x800700E8 {
                                    Ok(None)
                                } else {
                                    Err(e2.into())
                                }
                            }
                        }
                    } else if code == 0x8007006D || code == 0x80070026 || code == 0x800700E8 {
                        Ok(None)
                    } else {
                        Err(e.into())
                    }
                }
            }
        }
    }

    pub fn write_all(&self, mut buf: &[u8]) -> Result<()> {
        // SAFETY: valid overlapped pipe handle; `ov` and `buf` outlive the operation
        // because completion is always awaited inline; only the writer thread uses `wev`.
        unsafe {
            while !buf.is_empty() {
                let mut ov = OVERLAPPED {
                    hEvent: self.wev,
                    ..Default::default()
                };
                let _ = ResetEvent(self.wev);
                let n: usize = match WriteFile(self.h, Some(buf), None, Some(&mut ov)) {
                    Ok(()) => {
                        let mut n: u32 = 0;
                        GetOverlappedResult(self.h, &ov, &mut n, false)?;
                        n as usize
                    }
                    Err(e) => {
                        let code = e.code().0 as u32;
                        if code == 0x800703E5 {
                            let wr = WaitForSingleObject(self.wev, INFINITE);
                            if wr != WAIT_OBJECT_0 {
                                return Err(anyhow!("write wait failed: {}", last_error()));
                            }
                            let mut n: u32 = 0;
                            match GetOverlappedResult(self.h, &ov, &mut n, false) {
                                Ok(()) => n as usize,
                                Err(e2) => return Err(e2.into()),
                            }
                        } else {
                            return Err(e.into());
                        }
                    }
                };
                if n == 0 {
                    return Err(anyhow!("pipe write wrote 0 bytes"));
                }
                buf = &buf[n..];
            }
            Ok(())
        }
    }
}

pub fn sddl_of_sd(sd: PSECURITY_DESCRIPTOR) -> Result<String> {
    // SAFETY: `sd` points at a valid security descriptor we created; returned string
    // freed with LocalFree after copying.
    unsafe {
        let mut s = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut s,
            None,
        )?;
        let out = s.to_string()?;
        LocalFree(Some(HLOCAL(s.0 as *mut _)));
        Ok(out)
    }
}

/// Verify the server process behind a client pipe handle has the expected image path.
pub fn verify_server_image(client_pipe: HANDLE, expected: &str) -> Result<()> {
    // SAFETY: client pipe handle is valid/open; process handle closed before return;
    // buffer is valid writable memory of the reported length.
    unsafe {
        let mut pid: u32 = 0;
        GetNamedPipeServerProcessId(client_pipe, &mut pid)?;
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(proc, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)?;
        let image = String::from_utf16_lossy(&buf[..len as usize]);
        CloseHandle(proc)?;
        if image.eq_ignore_ascii_case(expected) {
            Ok(())
        } else {
            Err(anyhow!(
                "server image mismatch: got {image}, want {expected}"
            ))
        }
    }
}

pub enum Rd {
    Data(usize),
    Eof,
    Timeout,
}

impl OvPipe {
    /// Read with a timeout in ms. On timeout the pending op is cancelled.
    pub fn read_timeout(&self, buf: &mut [u8], timeout_ms: u32) -> Result<Rd> {
        // SAFETY: valid overlapped pipe handle; `ov` and `buf` outlive the operation:
        // completion is either awaited inline or the operation is cancelled and drained.
        unsafe {
            let mut ov = OVERLAPPED {
                hEvent: self.rev,
                ..Default::default()
            };
            let _ = ResetEvent(self.rev);
            let pending = match ReadFile(self.h, Some(buf), None, Some(&mut ov)) {
                Ok(()) => {
                    let mut n: u32 = 0;
                    GetOverlappedResult(self.h, &ov, &mut n, false)?;
                    return Ok(Rd::Data(n as usize));
                }
                Err(e) => {
                    let code = e.code().0 as u32;
                    if code == 0x800703E5 {
                        true
                    } else if code == 0x8007006D || code == 0x80070026 || code == 0x800700E8 {
                        return Ok(Rd::Eof);
                    } else {
                        return Err(e.into());
                    }
                }
            };
            if pending {
                let wr = WaitForSingleObject(self.rev, timeout_ms);
                if wr.0 == 0x00000102 {
                    // WAIT_TIMEOUT: cancel and drain
                    let _ = windows::Win32::System::IO::CancelIoEx(self.h, Some(&raw const ov));
                    let mut n: u32 = 0;
                    let _ = GetOverlappedResult(self.h, &ov, &mut n, true);
                    return Ok(Rd::Timeout);
                }
                let mut n: u32 = 0;
                match GetOverlappedResult(self.h, &ov, &mut n, false) {
                    Ok(()) => Ok(Rd::Data(n as usize)),
                    Err(e2) => {
                        let c2 = e2.code().0 as u32;
                        if c2 == 0x8007006D || c2 == 0x80070026 || c2 == 0x800700E8 {
                            Ok(Rd::Eof)
                        } else {
                            Err(e2.into())
                        }
                    }
                }
            } else {
                Ok(Rd::Eof)
            }
        }
    }
}

