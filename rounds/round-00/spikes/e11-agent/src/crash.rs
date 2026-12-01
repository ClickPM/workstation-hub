// Crash capture: panic hook -> log + minidump via helper thread -> abort;
// SetUnhandledExceptionFilter -> dump with exception pointers.
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, MINIDUMP_EXCEPTION_INFORMATION, MINIDUMP_TYPE, MiniDumpWriteDump,
    SetUnhandledExceptionFilter,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId};

pub fn log_dir() -> PathBuf {
    let p = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()))
        .join("WorkstationHubSpike")
        .join("logs");
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn dump_dir() -> PathBuf {
    let p = PathBuf::from(std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into()))
        .join("WorkstationHubSpike")
        .join("dumps");
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn log_line(who: &str, msg: &str) {
    let path = log_dir().join("agent.log");
    let line = format!("{:?} [{}] {}\n", std::time::SystemTime::now(), who, msg);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
    eprint!("{line}");
}

// MiniDumpNormal | MiniDumpWithThreadInfo
const DUMP_TYPE: MINIDUMP_TYPE = MINIDUMP_TYPE(4096);

fn write_dump(exc: Option<*const EXCEPTION_POINTERS>) -> Option<PathBuf> {
    // SAFETY: all handles are valid (current process, file just created); `mei` outlives
    // the synchronous MiniDumpWriteDump call; `exc` (when Some) points at valid OS-owned
    // exception data for the duration of the call.
    unsafe {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let path = dump_dir().join(format!("agent-{ts}.dmp"));
        let file = std::fs::File::create(&path).ok()?;
        use std::os::windows::io::AsRawHandle;
        let hfile = HANDLE(file.as_raw_handle() as _);
        let mei = MINIDUMP_EXCEPTION_INFORMATION {
            ThreadId: GetCurrentThreadId(),
            ExceptionPointers: exc.map(|p| p as *mut _).unwrap_or(std::ptr::null_mut()),
            ClientPointers: false.into(),
        };
        let excparam = if exc.is_some() {
            Some(&mei as *const MINIDUMP_EXCEPTION_INFORMATION)
        } else {
            None
        };
        let r = MiniDumpWriteDump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            hfile,
            DUMP_TYPE,
            excparam,
            None,
            None,
        );
        if r.is_ok() { Some(path) } else { None }
    }
}


enum DumpReq {
    Panic(String, Sender<()>),
}

pub fn install(panic_log_name: &'static str) {
    // helper thread: serializes dump writing outside the panicking thread
    let (tx, rx) = channel::<DumpReq>();
    std::thread::Builder::new()
        .name("crashdump-helper".into())
        .spawn(move || {
            while let Ok(req) = rx.recv() {
                match req {
                    DumpReq::Panic(info, ack) => {
                        log_line(panic_log_name, &format!("panic captured: {info}"));
                        match write_dump(None) {
                            Some(p) => log_line(panic_log_name, &format!("minidump written: {}", p.display())),
                            None => log_line(panic_log_name, "minidump write FAILED"),
                        }
                        let _ = ack.send(());
                    }
                }
            }
        })
        .expect("spawn crash helper");
    let tx: Sender<DumpReq> = tx;
    std::panic::set_hook(Box::new(move |info| {
        let msg = format!("{info}");
        let (ack_tx, ack_rx) = channel::<()>();
        let _ = tx.send(DumpReq::Panic(msg, ack_tx));
        // panic=abort kills us right after the hook; wait for the dump to land
        let _ = ack_rx.recv_timeout(std::time::Duration::from_secs(5));
        log_line(panic_log_name, "panic hook done, aborting");
    }));

    // SAFETY: registering a process-wide filter with a valid extern "system" fn.
    unsafe {
        SetUnhandledExceptionFilter(Some(unhandled_filter));
    }
}

// SAFETY: `info` is valid OS-owned exception data for the duration of the filter call.
unsafe extern "system" fn unhandled_filter(info: *const EXCEPTION_POINTERS) -> i32 {
    log_line("crash", "unhandled exception filter invoked");
    match write_dump(Some(info)) {
        Some(p) => log_line("crash", &format!("exception minidump written: {}", p.display())),
        None => log_line("crash", "exception minidump write FAILED"),
    }
    0 // EXCEPTION_CONTINUE_SEARCH
}
