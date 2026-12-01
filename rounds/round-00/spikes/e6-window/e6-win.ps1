param([string]$Cmd = "info", [int]$X = 0, [int]$Y = 0)
# E6 helper: list monitors (rect + effective DPI) and the moonlight top-level
# windows; "move" places the stream window at (X,Y) via SetWindowPos.
Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public delegate bool MonEnum(IntPtr h, IntPtr dc, ref RECT r, IntPtr d);
  public delegate bool WinEnum(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumDisplayMonitors(IntPtr dc, IntPtr clip, MonEnum f, IntPtr d);
  [DllImport("shcore.dll")] public static extern int GetDpiForMonitor(IntPtr h, int t, out uint x, out uint y);
  [DllImport("user32.dll")] public static extern bool EnumWindows(WinEnum f, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr MonitorFromWindow(IntPtr h, uint f);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  public static List<string> Mons() {
    var o = new List<string>();
    EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, (IntPtr h, IntPtr dc, ref RECT r, IntPtr d) => {
      uint x, y; GetDpiForMonitor(h, 0, out x, out y);
      o.Add(String.Format("monitor 0x{0:X} rect=({1},{2})-({3},{4}) dpi={5}", (long)h, r.L, r.T, r.R, r.B, x));
      return true; }, IntPtr.Zero);
    return o;
  }
  public static List<IntPtr> Wins(uint pid) {
    var o = new List<IntPtr>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) o.Add(h); return true; }, IntPtr.Zero);
    return o;
  }
  public static string Desc(IntPtr h) {
    var sb = new StringBuilder(256); GetClassName(h, sb, 256); RECT r; GetWindowRect(h, out r);
    return String.Format("hwnd=0x{0:X} class={1} rect=({2},{3})-({4},{5}) size={6}x{7} dpi={8} monitor=0x{9:X} style=0x{10:X} exstyle=0x{11:X} iconic={12} foreground={13}",
      (long)h, sb, r.L, r.T, r.R, r.B, r.R - r.L, r.B - r.T, GetDpiForWindow(h), (long)MonitorFromWindow(h, 2), GetWindowLong(h, -16), GetWindowLong(h, -20), IsIconic(h), GetForegroundWindow() == h);
  }
}
"@
[void][W]::SetProcessDpiAwarenessContext([IntPtr](-4))  # per-monitor v2, physical coords
function ts { [DateTime]::Now.ToString("HH:mm:ss.fff") }
[W]::Mons() | ForEach-Object { "$(ts) $_" }
$p = Get-Process Moonlight -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { "$(ts) no moonlight process"; exit 1 }
$ws = [W]::Wins([uint32]$p.Id)
$ws | ForEach-Object { "$(ts) pid=$($p.Id) $([W]::Desc($_))" }
if ($Cmd -eq "move") {
  $h = $ws | Where-Object { [W]::Desc($_) -match "class=SDL_app" } | Select-Object -First 1
  if (-not $h) { "$(ts) no SDL_app window"; exit 1 }
  $ok = [W]::SetWindowPos($h, [IntPtr]::Zero, $X, $Y, 0, 0, 0x0001 -bor 0x0004 -bor 0x0010)  # NOSIZE|NOZORDER|NOACTIVATE
  "$(ts) SetWindowPos($X,$Y) -> $ok"
  Start-Sleep -Milliseconds 1500
  "$(ts) after: $([W]::Desc($h))"
}
