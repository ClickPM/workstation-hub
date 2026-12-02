//! Windows `ws-local` 命名管道服务端与客户端安全连接封装（规则 7、02 § 4.1、裁定门 #8）。
//!
//! 即使 `ws-agent` 以 `default-features = false` 被 `ws-cli` 依赖，客户端侧
//! （`current_user_sid_string`、`default_pipe_name`、`connect_verified`、`VerifiedPipeClient`）
//! 仍完整可用，确保 `ws-cli` 保持 `#![forbid(unsafe_code)]` 且不引入 agent 业务依赖。

use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;

/// 命名管道操作错误。
#[derive(Debug, Error)]
pub enum IpcError {
    /// 操作系统或 Win32 错误。
    #[error("named pipe OS error: {0}")]
    Os(#[from] io::Error),
    /// Win32 API 返回错误。
    #[error("named pipe Win32 error: {0}")]
    Win32(String),
    /// 服务端进程映像路径与期望的已安装 `ws-agent.exe` 不匹配（02 § 4.1）。
    #[error("named pipe server image mismatch: expected {expected}, actual {actual}")]
    ServerImageMismatch {
        /// 期望的服务端可执行文件路径。
        expected: PathBuf,
        /// 实际查询到的服务端可执行文件路径。
        actual: PathBuf,
    },
    /// 非 Windows 平台不可用。
    #[error("Windows named pipe IPC is only available on Windows")]
    UnsupportedPlatform,
}

/// 内核对象 DACL 中单条 ACE 的结构化摘要（规避 SDDL 将 `-500` RID 折叠为 `LA` 的别名差异）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaclAceInfo {
    /// ACE 类型（`0` = `ACCESS_ALLOWED_ACE_TYPE`）。
    pub ace_type: u8,
    /// 访问掩码（命名管道 `GA` 经内核映射后为 `FILE_ALL_ACCESS = 0x001F_01FF`）。
    pub mask: u32,
    /// 受托人规范数字 SID（形如 `S-1-5-21-...`，永不折叠为 `LA` 等缩写）。
    pub sid: String,
}

/// 校验命名管道回读的 DACL SDDL 是否严格仅包含当前用户 SID 的单条 `FA` 允许项。
///
/// Windows `ConvertSecurityDescriptorToStringSecurityDescriptorW` 会将本机内置管理员
/// （RID `-500`，即 `S-1-5-21-<domain>-500`）缩写为 SDDL 别名 `LA`，而普通用户 SID
/// （例如 ROG 上的 `-1006`）必须完整匹配原 SID，绝不接受 `LA` 放宽。
pub fn sddl_matches_user_only_dacl(sddl: &str, user_sid: &str) -> bool {
    if sddl == format!("D:(A;;FA;;;{user_sid})") {
        return true;
    }
    is_local_builtin_admin_sid(user_sid) && sddl == "D:(A;;FA;;;LA)"
}

fn is_local_builtin_admin_sid(sid: &str) -> bool {
    // 域/本机账户 SID 形态为 `S-1-5-21-<sub1>-<sub2>-<sub3>-<rid>`，内置管理员 RID 为 500。
    let Some(rest) = sid.strip_prefix("S-1-5-21-") else {
        return false;
    };
    let mut parts = rest.split('-');
    let mut count = 0usize;
    let mut last = "";
    for p in &mut parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        count += 1;
        last = p;
    }
    count == 4 && last == "500"
}

/// 标准化 Windows 路径用于忽略大小写与 `\\?\` 前缀的等值比对。
pub fn normalize_windows_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\??\"))
        .unwrap_or(&raw);
    stripped.replace('/', "\\").to_ascii_lowercase()
}

/// 生成默认命名管道路径：`\\.\pipe\workstation-hub.<用户SID>`。
pub fn pipe_name_for_sid(sid: &str) -> String {
    format!(r"\\.\pipe\workstation-hub.{sid}")
}

/// 生成带唯一后缀的测试管道路径：`\\.\pipe\workstation-hub.<用户SID>.<suffix>`。
pub fn test_pipe_name_for_sid(sid: &str, suffix: &str) -> String {
    format!(r"\\.\pipe\workstation-hub.{sid}.{suffix}")
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
        FILE_SHARE_NONE, OPEN_EXISTING,
    };
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::core::{PCWSTR, PWSTR};

    fn wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    struct LocalMemGuard(HLOCAL);
    impl Drop for LocalMemGuard {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                // SAFETY: `self.0` 来自 Win32 LocalAlloc 类 API（ConvertSidToStringSidW /
                // ConvertStringSecurityDescriptorToSecurityDescriptorW / GetSecurityInfo 等），只释放一次。
                let _ = unsafe { LocalFree(Some(self.0)) };
            }
        }
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` 为本模块持有的有效内核句柄，只关闭一次。
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub fn current_user_sid_string() -> Result<String, IpcError> {
        let mut token = HANDLE::default();
        // SAFETY: `GetCurrentProcess()` 返回伪句柄；`token` 由 `HandleGuard` 管理释放。
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
            .map_err(|e| IpcError::Win32(format!("OpenProcessToken failed: {e}")))?;
        let _token_guard = HandleGuard(token);

        let mut needed = 0u32;
        // SAFETY: 首次调用传空缓冲获取所需字节数。
        let first = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
        if first.is_ok() || needed == 0 {
            return Err(IpcError::Win32(
                "GetTokenInformation did not return required size".into(),
            ));
        }
        let last = io::Error::last_os_error();
        if last.raw_os_error().map(|c| c as u32) != Some(ERROR_INSUFFICIENT_BUFFER.0) {
            return Err(IpcError::Os(last));
        }

        let mut buf = vec![0u8; needed as usize];
        // SAFETY: `buf` 大小至少为 `needed` 字节，由内核写入 `TOKEN_USER` 及尾随 SID。
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                needed,
                &mut needed,
            )
        }
        .map_err(|e| IpcError::Win32(format!("GetTokenInformation(TokenUser) failed: {e}")))?;

        // SAFETY: `buf` 已由 `GetTokenInformation(TokenUser)` 填充有效 `TOKEN_USER`。
        let token_user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
        let mut sid_pwstr = PWSTR::null();
        // SAFETY: `token_user.User.Sid` 指向 `buf` 内的合法 SID；结果由 `LocalMemGuard` 释放。
        unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr) }
            .map_err(|e| IpcError::Win32(format!("ConvertSidToStringSidW failed: {e}")))?;
        let _sid_guard = LocalMemGuard(HLOCAL(sid_pwstr.0.cast()));
        // SAFETY: `sid_pwstr` 为 Win32 分配的 NUL 结尾 UTF-16 字符串。
        let sid = unsafe { sid_pwstr.to_string() }
            .map_err(|e| IpcError::Win32(format!("invalid UTF-16 SID: {e}")))?;
        Ok(sid)
    }

    fn query_process_image_path(pid: u32) -> Result<PathBuf, IpcError> {
        // SAFETY: 仅申请 `PROCESS_QUERY_LIMITED_INFORMATION`，无提权需求。
        let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
            .map_err(|e| IpcError::Win32(format!("OpenProcess({pid}) failed: {e}")))?;
        let _guard = HandleGuard(proc_handle);

        let mut cap = 1024usize;
        loop {
            let mut buf = vec![0u16; cap];
            let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
            // SAFETY: `buf` 长度至少为 `len` 个 u16，用于接收进程完整 Win32 路径。
            let res = unsafe {
                QueryFullProcessImageNameW(
                    proc_handle,
                    PROCESS_NAME_WIN32,
                    PWSTR::from_raw(buf.as_mut_ptr()),
                    &mut len,
                )
            };
            match res {
                Ok(()) => {
                    let os = std::ffi::OsString::from_wide(&buf[..len as usize]);
                    return Ok(PathBuf::from(os));
                }
                Err(_) => {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error().map(|c| c as u32) == Some(ERROR_INSUFFICIENT_BUFFER.0)
                        && cap < 32_768
                    {
                        cap *= 2;
                        continue;
                    }
                    return Err(IpcError::Os(err));
                }
            }
        }
    }

    /// 已校验服务端进程映像路径的 Windows 命名管道同步客户端连接。
    pub struct VerifiedPipeClient {
        file: std::fs::File,
        server_pid: u32,
        server_image_path: PathBuf,
    }

    impl VerifiedPipeClient {
        /// 服务端进程号。
        pub fn server_pid(&self) -> u32 {
            self.server_pid
        }

        /// 经 `QueryFullProcessImageNameW` 校验后的服务端可执行文件路径。
        pub fn server_image_path(&self) -> &Path {
            &self.server_image_path
        }

        /// 读取一帧完整 `ws-local` payload（上限 1 MiB）。
        pub fn read_frame(&mut self) -> Result<Vec<u8>, ws_proto::frame::FrameError> {
            ws_proto::frame::read_frame(&mut self.file, ws_proto::frame::MAX_CONTROL_FRAME_LEN)
        }

        /// 读取并解码一条 `LocalMessage`。
        pub fn read_local_message(
            &mut self,
        ) -> Result<ws_proto::local::LocalMessage, ws_proto::frame::FrameError> {
            let payload = self.read_frame()?;
            ws_proto::frame::decode_payload(&payload)
        }

        /// 写入一条 `LocalMessage` 帧。
        pub fn write_local_message(
            &mut self,
            value: &ws_proto::local::LocalMessage,
        ) -> Result<(), ws_proto::frame::FrameError> {
            ws_proto::frame::write_frame(&mut self.file, value)
        }
    }

    impl io::Read for VerifiedPipeClient {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.file.read(buf)
        }
    }

    impl io::Write for VerifiedPipeClient {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.file.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }

    pub fn connect_verified(
        pipe_name: &str,
        expected_server_exe: &Path,
    ) -> Result<VerifiedPipeClient, IpcError> {
        let wide = wide_null(OsStr::new(pipe_name));
        // SAFETY: `wide` 为合法 NUL 结尾 UTF-16 管道路径；返回句柄立即交由 `OwnedHandle` 托管。
        let handle = unsafe {
            CreateFileW(
                PCWSTR::from_raw(wide.as_ptr()),
                (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(|_| IpcError::Os(io::Error::last_os_error()))?;
        if handle == INVALID_HANDLE_VALUE {
            return Err(IpcError::Os(io::Error::last_os_error()));
        }
        // SAFETY: `handle` 为刚打开的有效独占文件/管道句柄，转交 `OwnedHandle` 保证所有路径关闭。
        let owned = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        let file = std::fs::File::from(owned);

        let mut server_pid = 0u32;
        // SAFETY: `file` 持有有效的已连接命名管道句柄。
        unsafe { GetNamedPipeServerProcessId(HANDLE(file.as_raw_handle()), &mut server_pid) }
            .map_err(|e| IpcError::Win32(format!("GetNamedPipeServerProcessId failed: {e}")))?;

        let actual_path = query_process_image_path(server_pid)?;
        let expected_resolved = std::fs::canonicalize(expected_server_exe)
            .unwrap_or_else(|_| expected_server_exe.to_path_buf());
        let actual_resolved =
            std::fs::canonicalize(&actual_path).unwrap_or_else(|_| actual_path.clone());

        if normalize_windows_path(&actual_resolved) != normalize_windows_path(&expected_resolved) {
            return Err(IpcError::ServerImageMismatch {
                expected: expected_server_exe.to_path_buf(),
                actual: actual_path,
            });
        }

        Ok(VerifiedPipeClient {
            file,
            server_pid,
            server_image_path: actual_path,
        })
    }

    #[cfg(feature = "agent")]
    pub mod server {
        use super::*;
        use tokio::net::windows::named_pipe::NamedPipeServer;
        use windows::Win32::Security::Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW,
            ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
            SE_KERNEL_OBJECT,
        };
        use windows::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
            DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, PSECURITY_DESCRIPTOR, PSID,
            SECURITY_ATTRIBUTES,
        };
        use windows::Win32::Storage::FileSystem::{
            FILE_ALL_ACCESS, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
            PIPE_ACCESS_DUPLEX,
        };
        use windows::Win32::System::Pipes::{
            CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
            PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
        };
        use windows::Win32::System::SystemServices::{
            ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE,
        };

        /// 命名管道经内核 `CreateNamedPipeW` 映射后的完整权限掩码（`FILE_ALL_ACCESS`）。
        pub const PIPE_FILE_ALL_ACCESS: u32 = FILE_ALL_ACCESS.0;

        /// 构造仅放行当前用户 SID 的 SDDL：`D:(A;;GA;;;<UserSid>)`。
        pub fn user_only_dacl_sddl(user_sid: &str) -> String {
            format!("D:(A;;GA;;;{user_sid})")
        }

        fn query_object_dacl_aces(handle: HANDLE) -> Result<Vec<DaclAceInfo>, IpcError> {
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut sd = PSECURITY_DESCRIPTOR::default();
            // SAFETY: `handle` 为有效内核对象句柄；`sd` 由 `LocalMemGuard` 释放，
            // `dacl` 指向 `sd` 内部缓冲，在 `_sd_guard` 存活期间有效且不得单独释放。
            let err = unsafe {
                GetSecurityInfo(
                    handle,
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(&mut dacl),
                    None,
                    Some(&mut sd),
                )
            };
            if err.0 != 0 {
                return Err(IpcError::Os(io::Error::from_raw_os_error(err.0 as i32)));
            }
            let _sd_guard = LocalMemGuard(HLOCAL(sd.0));
            if dacl.is_null() {
                return Err(IpcError::Win32(
                    "pipe security descriptor has NULL DACL".into(),
                ));
            }

            let mut info = ACL_SIZE_INFORMATION::default();
            // SAFETY: `dacl` 为 `GetSecurityInfo` 返回的有效非空 `ACL` 指针，`info` 类型与 `AclSizeInformation` 匹配。
            unsafe {
                GetAclInformation(
                    dacl,
                    (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                    u32::try_from(std::mem::size_of::<ACL_SIZE_INFORMATION>())
                        .expect("ACL_SIZE_INFORMATION size"),
                    AclSizeInformation,
                )
            }
            .map_err(|e| IpcError::Win32(format!("GetAclInformation failed: {e}")))?;

            let mut out = Vec::with_capacity(info.AceCount as usize);
            for idx in 0..info.AceCount {
                let mut ace_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                // SAFETY: `idx < info.AceCount`，`dacl` 在 `_sd_guard` 存活期间有效。
                unsafe { GetAce(dacl, idx, &mut ace_ptr) }
                    .map_err(|e| IpcError::Win32(format!("GetAce({idx}) failed: {e}")))?;
                if ace_ptr.is_null() {
                    return Err(IpcError::Win32(format!("GetAce({idx}) returned null")));
                }
                // SAFETY: `GetAce` 返回的每条 ACE 均以 `ACE_HEADER` 起始。
                let header = unsafe { &*(ace_ptr as *const ACE_HEADER) };
                let ace_type = header.AceType;
                if u32::from(ace_type) != ACCESS_ALLOWED_ACE_TYPE
                    && u32::from(ace_type) != ACCESS_DENIED_ACE_TYPE
                {
                    return Err(IpcError::Win32(format!(
                        "unexpected ACE type {ace_type} at index {idx}"
                    )));
                }
                // SAFETY: `ACCESS_ALLOWED_ACE` 与 `ACCESS_DENIED_ACE` 内存布局完全一致
                // （`Header`、`Mask`、`SidStart`），`&raw const (*ace).SidStart` 指向 ACE 内嵌 SID 起始地址。
                let (mask, sid_ptr) = unsafe {
                    let ace = ace_ptr as *const ACCESS_ALLOWED_ACE;
                    let mask = (*ace).Mask;
                    let sid_start = std::ptr::addr_of!((*ace).SidStart);
                    (mask, PSID(sid_start.cast_mut().cast()))
                };
                let mut sid_pwstr = PWSTR::null();
                // SAFETY: `sid_ptr` 指向 ACE 内的有效二进制 SID；输出字符串由 `LocalMemGuard` 释放。
                unsafe { ConvertSidToStringSidW(sid_ptr, &mut sid_pwstr) }.map_err(|e| {
                    IpcError::Win32(format!("ConvertSidToStringSidW(ACE {idx}) failed: {e}"))
                })?;
                let _sid_guard = LocalMemGuard(HLOCAL(sid_pwstr.0.cast()));
                // SAFETY: `sid_pwstr` 为 Win32 分配的 NUL 结尾 UTF-16 字符串。
                let sid = unsafe { sid_pwstr.to_string() }
                    .map_err(|e| IpcError::Win32(format!("invalid UTF-16 ACE SID: {e}")))?;
                out.push(DaclAceInfo {
                    ace_type,
                    mask,
                    sid,
                });
            }
            Ok(out)
        }

        fn query_object_dacl_sddl(handle: HANDLE) -> Result<String, IpcError> {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            // SAFETY: `handle` 为有效内核对象句柄；`sd` 由 `LocalMemGuard` 释放。
            let err = unsafe {
                GetSecurityInfo(
                    handle,
                    SE_KERNEL_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    None,
                    None,
                    Some(&mut sd),
                )
            };
            if err.0 != 0 {
                return Err(IpcError::Os(io::Error::from_raw_os_error(err.0 as i32)));
            }
            let _sd_guard = LocalMemGuard(HLOCAL(sd.0));

            let mut sddl_pwstr = PWSTR::null();
            // SAFETY: `sd` 由 `GetSecurityInfo` 返回；`sddl_pwstr` 由 `LocalMemGuard` 释放。
            unsafe {
                ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    sd,
                    SDDL_REVISION_1,
                    DACL_SECURITY_INFORMATION,
                    &mut sddl_pwstr,
                    None,
                )
            }
            .map_err(|e| {
                IpcError::Win32(format!(
                    "ConvertSecurityDescriptorToStringSecurityDescriptorW failed: {e}"
                ))
            })?;
            let _sddl_guard = LocalMemGuard(HLOCAL(sddl_pwstr.0.cast()));
            // SAFETY: `sddl_pwstr` 为 Win32 返回的 NUL 结尾 UTF-16 字符串。
            let sddl = unsafe { sddl_pwstr.to_string() }
                .map_err(|e| IpcError::Win32(format!("invalid UTF-16 SDDL: {e}")))?;
            Ok(sddl)
        }

        /// 创建一个带用户独占 DACL、`PIPE_REJECT_REMOTE_CLIENTS` 与可选
        /// `FILE_FLAG_FIRST_PIPE_INSTANCE` 的异步 `NamedPipeServer` 实例。
        pub fn create_pipe_instance(
            pipe_name: &str,
            user_sid: &str,
            first_instance: bool,
        ) -> Result<NamedPipeServer, IpcError> {
            let sddl = user_only_dacl_sddl(user_sid);
            let sddl_w = wide_null(OsStr::new(&sddl));
            let mut sd = PSECURITY_DESCRIPTOR::default();
            // SAFETY: `sddl_w` 为合法 NUL 结尾 UTF-16 字符串；输出的 `sd` 由 `LocalMemGuard` 释放。
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    PCWSTR::from_raw(sddl_w.as_ptr()),
                    SDDL_REVISION_1,
                    &mut sd,
                    None,
                )
            }
            .map_err(|e| {
                IpcError::Win32(format!(
                    "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {e}"
                ))
            })?;
            let _sd_guard = LocalMemGuard(HLOCAL(sd.0));

            let sa = SECURITY_ATTRIBUTES {
                nLength: u32::try_from(std::mem::size_of::<SECURITY_ATTRIBUTES>())
                    .expect("SECURITY_ATTRIBUTES size"),
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };

            let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
            if first_instance {
                open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
            }
            let pipe_mode =
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
            let name_w = wide_null(OsStr::new(pipe_name));

            // SAFETY: `name_w` 与 `sa`（含 `_sd_guard` 持有的安全描述符）在调用期间有效。
            let handle = unsafe {
                CreateNamedPipeW(
                    PCWSTR::from_raw(name_w.as_ptr()),
                    open_mode,
                    pipe_mode,
                    PIPE_UNLIMITED_INSTANCES,
                    65_536,
                    65_536,
                    0,
                    Some(&sa),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(IpcError::Os(io::Error::last_os_error()));
            }

            // SAFETY: `handle` 为刚创建的 `FILE_FLAG_OVERLAPPED` 命名管道服务端句柄；
            // 若 `from_raw_handle` 失败，立即 `CloseHandle` 防止泄漏。
            match unsafe { NamedPipeServer::from_raw_handle(handle.0) } {
                Ok(server) => Ok(server),
                Err(err) => {
                    // SAFETY: `from_raw_handle` 失败未接管所有权，由本处关闭句柄。
                    let _ = unsafe { CloseHandle(handle) };
                    Err(IpcError::Os(err))
                }
            }
        }

        /// 读取已有 `NamedPipeServer` 句柄的 DACL SDDL 文本，用于安全审计与单测核验。
        pub fn pipe_dacl_sddl(server: &NamedPipeServer) -> Result<String, IpcError> {
            query_object_dacl_sddl(HANDLE(server.as_raw_handle()))
        }

        /// 直接解析已有 `NamedPipeServer` 句柄的内核 DACL ACE 列表，返回每条 ACE 的规范数字 SID。
        pub fn pipe_dacl_aces(server: &NamedPipeServer) -> Result<Vec<DaclAceInfo>, IpcError> {
            query_object_dacl_aces(HANDLE(server.as_raw_handle()))
        }
    }
}

/// 查询当前进程所属 Windows 用户的字符串 SID（例如 `S-1-5-21-...`）。
pub fn current_user_sid_string() -> Result<String, IpcError> {
    #[cfg(windows)]
    {
        imp::current_user_sid_string()
    }
    #[cfg(not(windows))]
    {
        Err(IpcError::UnsupportedPlatform)
    }
}

/// 返回当前用户的默认 `ws-local` 命名管道路径：`\\.\pipe\workstation-hub.<用户SID>`。
pub fn default_pipe_name() -> Result<String, IpcError> {
    let sid = current_user_sid_string()?;
    Ok(pipe_name_for_sid(&sid))
}

#[cfg(windows)]
pub use imp::VerifiedPipeClient;

/// 连接到指定命名管道，并校验服务端进程可执行映像路径等于 `expected_server_exe`。
#[cfg(windows)]
pub fn connect_verified(
    pipe_name: &str,
    expected_server_exe: &Path,
) -> Result<VerifiedPipeClient, IpcError> {
    imp::connect_verified(pipe_name, expected_server_exe)
}

#[cfg(all(windows, feature = "agent"))]
pub use imp::server::{
    PIPE_FILE_ALL_ACCESS, create_pipe_instance, pipe_dacl_aces, pipe_dacl_sddl, user_only_dacl_sddl,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_windows_path_strips_prefix_and_case() {
        assert_eq!(
            normalize_windows_path(Path::new(r"\\?\D:\App\WS-Agent.exe")),
            r"d:\app\ws-agent.exe"
        );
        assert_eq!(
            normalize_windows_path(Path::new("d:/app/ws-agent.exe")),
            r"d:\app\ws-agent.exe"
        );
    }

    #[test]
    fn sddl_user_only_handles_builtin_admin_la_alias_without_relaxing_normal_users() {
        let regular_sid = "S-1-5-21-2652019415-315109242-3581226067-1006";
        assert!(sddl_matches_user_only_dacl(
            &format!("D:(A;;FA;;;{regular_sid})"),
            regular_sid
        ));
        assert!(
            !sddl_matches_user_only_dacl("D:(A;;FA;;;LA)", regular_sid),
            "non-500 user SID must never accept LA alias"
        );
        assert!(!sddl_matches_user_only_dacl(
            &format!("D:(A;;FA;;;{regular_sid})(A;;FR;;;WD)"),
            regular_sid
        ));

        // CI runner（windows-2025）内置管理员 RID -500：Windows 将 SDDL 文本折叠为 LA。
        let admin_sid = "S-1-5-21-123456789-987654321-1122334455-500";
        assert!(sddl_matches_user_only_dacl("D:(A;;FA;;;LA)", admin_sid));
        assert!(sddl_matches_user_only_dacl(
            &format!("D:(A;;FA;;;{admin_sid})"),
            admin_sid
        ));
        assert!(!sddl_matches_user_only_dacl(
            "D:(A;;FA;;;LA)(A;;FR;;;WD)",
            admin_sid
        ));
        assert!(!sddl_matches_user_only_dacl("D:(A;;FA;;;WD)", admin_sid));
    }

    #[cfg(all(windows, feature = "agent"))]
    #[tokio::test]
    async fn named_pipe_dacl_first_instance_verify_and_roundtrip() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use ws_proto::frame::{
            MAX_CONTROL_FRAME_LEN, decode_payload, encode_frame, parse_frame_header,
        };
        use ws_proto::local::{
            ClientKind, LocalHello, LocalMessage, LocalMethod, LocalRequest, LocalResponse,
            LocalTrustListResult, encode_raw,
        };
        use ws_proto::wire::ids::RequestId;
        use ws_proto::wire::rpc::Delivery;

        let sid = current_user_sid_string().expect("current user SID");
        assert!(sid.starts_with("S-1-"), "unexpected SID format: {sid}");
        let pipe_name = test_pipe_name_for_sid(
            &sid,
            &format!("t{}-{:016x}", std::process::id(), rand::random::<u64>()),
        );

        let server = create_pipe_instance(&pipe_name, &sid, true).expect("first pipe instance");
        let sddl = pipe_dacl_sddl(&server).expect("read back pipe DACL SDDL");
        let aces = pipe_dacl_aces(&server).expect("read back pipe DACL ACEs");
        println!("ROG named pipe DACL SDDL => {sddl}, ACEs => {aces:?}");
        // 直接核验内核 DACL 的每条 ACE：必须恰好 1 条 ACCESS_ALLOWED_ACE、权限为 FILE_ALL_ACCESS、
        // 且受托人数字 SID 严格等于当前用户 SID（无论当前用户是普通用户 -1006 还是 CI 内置管理员 -500）。
        assert_eq!(
            aces,
            vec![DaclAceInfo {
                ace_type: 0,
                mask: PIPE_FILE_ALL_ACCESS,
                sid: sid.clone(),
            }],
            "pipe DACL must contain exactly one ACCESS_ALLOWED ACE for current user SID"
        );
        // 同时核验 SDDL 文本（普通用户严格比对完整 SID，内置管理员 -500 允许 Windows 缩写 LA）。
        assert!(
            sddl_matches_user_only_dacl(&sddl, &sid),
            "pipe DACL SDDL must allow only current user SID (got {sddl}, user {sid})"
        );

        // 重复创建首实例必须被 FILE_FLAG_FIRST_PIPE_INSTANCE 以 ERROR_ACCESS_DENIED (5) 拒绝。
        let dup_err = create_pipe_instance(&pipe_name, &sid, true).unwrap_err();
        match dup_err {
            IpcError::Os(ref e) => assert_eq!(
                e.raw_os_error(),
                Some(5),
                "duplicate first instance must fail with ERROR_ACCESS_DENIED (5), got {e:?}"
            ),
            other => panic!("expected OS error 5, got {other:?}"),
        }

        // 先测映像路径不匹配：用首实例接一次连接，connect_verified 发现映像不符必须拒绝。
        let pipe_for_mismatch = pipe_name.clone();
        let accept_mismatch = tokio::spawn(async move {
            let _ = server.connect().await;
            server
        });
        let wrong_exe = PathBuf::from(r"C:\Windows\System32\notepad.exe");
        let mismatch_res =
            tokio::task::spawn_blocking(move || connect_verified(&pipe_for_mismatch, &wrong_exe))
                .await
                .unwrap();
        assert!(
            matches!(mismatch_res, Err(IpcError::ServerImageMismatch { .. })),
            "mismatched server exe must be rejected"
        );
        let old_server = accept_mismatch.await.unwrap();

        // 再建下一实例测匹配当前进程 exe 并在真实命名管道上完成 ws-local 帧往返。
        let mut srv =
            create_pipe_instance(&pipe_name, &sid, false).expect("second instance for roundtrip");
        drop(old_server);
        let server_task = tokio::spawn(async move {
            srv.connect().await.expect("server accept");
            let mut hdr = [0u8; 4];
            srv.read_exact(&mut hdr).await.expect("read hello header");
            let len = parse_frame_header(hdr, MAX_CONTROL_FRAME_LEN).unwrap();
            let mut body = vec![0u8; len];
            srv.read_exact(&mut body).await.expect("read hello body");
            let hello: LocalMessage = decode_payload(&body).unwrap();
            assert!(matches!(hello, LocalMessage::LocalHello(_)));

            srv.read_exact(&mut hdr).await.expect("read req header");
            let len = parse_frame_header(hdr, MAX_CONTROL_FRAME_LEN).unwrap();
            let mut body = vec![0u8; len];
            srv.read_exact(&mut body).await.expect("read req body");
            let LocalMessage::Request(req) = decode_payload::<LocalMessage>(&body).unwrap() else {
                panic!("expected LocalRequest");
            };
            assert_eq!(req.method, LocalMethod::TrustList);

            let resp = LocalMessage::Response(LocalResponse {
                request_id: req.request_id,
                method: req.method,
                outcome: Ok(encode_raw(&LocalTrustListResult { clients: vec![] }).unwrap()),
            });
            let out = encode_frame(&resp).unwrap();
            srv.write_all(&out).await.expect("write response");
            srv.flush().await.expect("flush response");
        });

        let current_exe = std::env::current_exe().expect("current_exe");
        let pipe_for_ok = pipe_name.clone();
        let client_res = tokio::task::spawn_blocking(move || {
            let mut client =
                connect_verified(&pipe_for_ok, &current_exe).expect("verified connect");
            assert_eq!(client.server_pid(), std::process::id());
            let hello = LocalMessage::LocalHello(LocalHello {
                api_revision: ws_proto::version::API_REVISION,
                client_kind: ClientKind::Cli,
                pid: std::process::id(),
            });
            client.write_local_message(&hello).expect("write hello");
            let req = LocalMessage::Request(LocalRequest {
                request_id: RequestId::from([5u8; 16]),
                delivery: Delivery::AtLeastOnce,
                method: LocalMethod::TrustList,
                params: None,
            });
            client.write_local_message(&req).expect("write request");
            client.read_local_message().expect("read response")
        })
        .await
        .unwrap();

        server_task.await.unwrap();
        assert!(matches!(
            client_res,
            LocalMessage::Response(LocalResponse {
                method: LocalMethod::TrustList,
                outcome: Ok(_),
                ..
            })
        ));
    }
}
