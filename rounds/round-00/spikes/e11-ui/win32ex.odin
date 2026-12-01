package e11ui

// Missing win32 bindings not present in core:sys/windows.
import win32 "core:sys/windows"

foreign import kernel32ex "system:Kernel32.lib"

@(default_calling_convention = "system")
foreign kernel32ex {
	MsgWaitForMultipleObjectsEx :: proc(
		nCount: win32.DWORD,
		pHandles: ^win32.HANDLE,
		dwMilliseconds: win32.DWORD,
		dwWakeMask: win32.DWORD,
		dwFlags: win32.DWORD,
	) -> win32.DWORD ---
	QueryFullProcessImageNameW :: proc(
		hProcess: win32.HANDLE,
		dwFlags: win32.DWORD,
		lpExeName: win32.wstring,
		lpdwSize: ^win32.DWORD,
	) -> win32.BOOL ---
	GetNamedPipeServerProcessId :: proc(
		Pipe: win32.HANDLE,
		ServerProcessId: ^win32.DWORD,
	) -> win32.BOOL ---
}

MWMO_INPUTAVAILABLE :: 0x0004
QS_ALLINPUT_EX :: 0x04FF
