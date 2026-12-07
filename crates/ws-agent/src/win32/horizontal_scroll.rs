//! MX Master 横向侧滚轮在 Moonlight 串流窗口内的方向反转。
//!
//! Moonlight 6.2.0 只提供纵滚轮/横滚轮一起反转的开关，无法只反转横向侧滚轮。
//! 这里用一个随 `ws-agent` 启动的 Windows PowerShell 辅助进程安装 `WH_MOUSE_LL`
//! 鼠标钩子：仅当 `Moonlight.exe` 的 `SDL_app` 串流窗口位于前台时反转
//! `WM_MOUSEHWHEEL`，其余应用与纵向滚轮始终保持原样。
//!
//! 辅助进程使用 Windows 自带的 PowerShell/.NET，不依赖 Logi Options+ 或第三方软件；
//! Rust 侧不直接调用 Win32 FFI，也不使用 `unsafe`。

#![deny(unsafe_code)]

use std::process::Stdio;
use tokio::process::{Child, Command};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 由 `ws-agent` 持有生命周期的横向滚动反转辅助进程。
pub struct HorizontalScrollInverter {
    child: Child,
}

impl HorizontalScrollInverter {
    /// 启动辅助进程。失败只记录警告，不阻止 `ws-agent` 正常启动。
    pub fn start() -> Result<Self, String> {
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let powershell = std::path::Path::new(&system_root)
            .join("System32")
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let script = helper_script().replace("PARENT_PID", &std::process::id().to_string());

        let mut command = Command::new(powershell);
        command
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-Command",
            ])
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true);
        let child = command
            .spawn()
            .map_err(|err| format!("spawn horizontal scroll inverter failed: {err}"))?;
        Ok(Self { child })
    }

    /// 精确结束本进程持有的辅助进程并回收句柄。
    pub async fn shutdown(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill().await;
        }
        let _ = self.child.wait().await;
    }
}

fn helper_script() -> &'static str {
    r#"
Add-Type -Language CSharp -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class WsMoonlightHorizontalScroll {
    private const int WH_MOUSE_LL = 14;
    private const int WM_MOUSEHWHEEL = 0x020E;
    private const uint LLMHF_INJECTED = 0x00000001;
    private const uint LLMHF_LOWER_IL_INJECTED = 0x00000002;
    private const uint MOUSEEVENTF_HWHEEL = 0x00001000;
    private static bool _sending;
    private static IntPtr _hook = IntPtr.Zero;
    private static readonly LowLevelMouseProc Proc = HookCallback;
    private static int _parentPid;

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT {
        public int X;
        public int Y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MSLLHOOKSTRUCT {
        public POINT pt;
        public uint mouseData;
        public uint flags;
        public uint time;
        public UIntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MSG {
        public IntPtr hwnd;
        public uint message;
        public UIntPtr wParam;
        public IntPtr lParam;
        public uint time;
        public POINT pt;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MOUSEINPUT {
        public int dx;
        public int dy;
        public uint mouseData;
        public uint dwFlags;
        public uint time;
        public UIntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Explicit)]
    private struct INPUT_UNION {
        [FieldOffset(0)]
        public MOUSEINPUT mi;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct INPUT {
        public uint type;
        public INPUT_UNION U;
    }

    private delegate IntPtr LowLevelMouseProc(int nCode, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SetWindowsHookEx(int idHook, LowLevelMouseProc lpfn, IntPtr hMod, uint dwThreadId);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnhookWindowsHookEx(IntPtr hhk);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr GetModuleHandle(string lpModuleName);

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetClassName(IntPtr hWnd, StringBuilder lpClassName, int nMaxCount);

    [DllImport("user32.dll")]
    private static extern int GetMessage(out MSG lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax);

    [DllImport("user32.dll")]
    private static extern bool TranslateMessage(ref MSG lpMsg);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr DispatchMessage(ref MSG lpMsg);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint SendInput(uint nInputs, ref INPUT pInputs, int cbSize);

    public static int Run(int parentPid) {
        _parentPid = parentPid;
        _hook = SetWindowsHookEx(WH_MOUSE_LL, Proc, GetModuleHandle(null), 0);
        if (_hook == IntPtr.Zero) {
            return 2;
        }

        var parentTimer = new Timer(delegate(object state) {
            try {
                using (Process.GetProcessById(_parentPid)) { }
            }
            catch {
                Environment.Exit(0);
            }
        }, null, 1000, 1000);

        MSG msg;
        while (GetMessage(out msg, IntPtr.Zero, 0, 0) > 0) {
            TranslateMessage(ref msg);
            DispatchMessage(ref msg);
        }

        parentTimer.Dispose();
        UnhookWindowsHookEx(_hook);
        return 0;
    }

    private static IntPtr HookCallback(int nCode, IntPtr wParam, IntPtr lParam) {
        if (nCode >= 0 && wParam.ToInt64() == WM_MOUSEHWHEEL && !_sending) {
            MSLLHOOKSTRUCT info = (MSLLHOOKSTRUCT)Marshal.PtrToStructure(lParam, typeof(MSLLHOOKSTRUCT));
            bool injected = (info.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED)) != 0;
            if (!injected && IsMoonlightStreamForeground()) {
                short delta = (short)(info.mouseData >> 16);
                if (delta != 0 && delta != short.MinValue && SendInvertedHorizontalWheel(delta)) {
                    return new IntPtr(1);
                }
            }
        }
        return CallNextHookEx(_hook, nCode, wParam, lParam);
    }

    private static bool SendInvertedHorizontalWheel(short delta) {
        INPUT input = new INPUT();
        input.type = 0; // INPUT_MOUSE
        input.U.mi.dx = 0;
        input.U.mi.dy = 0;
        input.U.mi.mouseData = unchecked((uint)(int)(-delta));
        input.U.mi.dwFlags = MOUSEEVENTF_HWHEEL;
        input.U.mi.time = 0;
        input.U.mi.dwExtraInfo = UIntPtr.Zero;

        _sending = true;
        try {
            return SendInput(1, ref input, Marshal.SizeOf(typeof(INPUT))) == 1;
        }
        finally {
            _sending = false;
        }
    }

    private static bool IsMoonlightStreamForeground() {
        IntPtr foreground = GetForegroundWindow();
        if (foreground == IntPtr.Zero) {
            return false;
        }

        uint pid;
        if (GetWindowThreadProcessId(foreground, out pid) == 0) {
            return false;
        }

        var className = new StringBuilder(256);
        if (GetClassName(foreground, className, className.Capacity) == 0) {
            return false;
        }
        if (!string.Equals(className.ToString(), "SDL_app", StringComparison.Ordinal)) {
            return false;
        }

        try {
            using (Process process = Process.GetProcessById((int)pid)) {
                return string.Equals(process.ProcessName, "Moonlight", StringComparison.OrdinalIgnoreCase);
            }
        }
        catch {
            return false;
        }
    }
}
'@
[WsMoonlightHorizontalScroll]::Run(PARENT_PID)
"#
}

#[cfg(test)]
mod tests {
    use super::helper_script;

    #[test]
    fn helper_targets_only_moonlight_horizontal_wheel() {
        let script = helper_script();
        assert!(script.contains("WM_MOUSEHWHEEL"));
        assert!(script.contains("\"SDL_app\""));
        assert!(script.contains("\"Moonlight\""));
        assert!(script.contains("CallNextHookEx"));
        assert!(script.contains("SendInput"));
        assert!(script.contains("LLMHF_INJECTED"));
        assert!(!script.contains("Logi Options"));
    }
}
