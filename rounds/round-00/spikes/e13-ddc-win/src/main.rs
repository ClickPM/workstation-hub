//! ddc: DDC/CI probe for E13 — enumerate monitors, caps string, VCP get/set
//! via dxva2. Windows spike binary.

use std::time::Instant;

use serde_json::json;
use windows::Win32::Devices::Display::{
    CapabilitiesRequestAndCapabilitiesReply, DestroyPhysicalMonitors, GetCapabilitiesStringLength,
    GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    GetVCPFeatureAndVCPFeatureReply, MC_VCP_CODE_TYPE, PHYSICAL_MONITOR, SetVCPFeature,
};
use windows::Win32::Foundation::{GetLastError, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, MONITORINFOEXW};
use windows::Win32::Graphics::Gdi::{HDC, HMONITOR};

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn timestamp() -> String {
    // milliseconds since unix epoch, UTC — enough for event correlation
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("{ms}")
}

struct MonitorEntry {
    device_name: String,
    description: String,
    handle: windows::Win32::Foundation::HANDLE,
}

fn enum_hmonitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn enum_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        // SAFETY: data is the Vec<HMONITOR> pointer passed to EnumDisplayMonitors
        // below, valid for the duration of the enumeration.
        unsafe {
            let vec = &mut *(data.0 as *mut Vec<HMONITOR>);
            vec.push(hmon);
        }
        windows::core::BOOL(1)
    }
    let mut out: Vec<HMONITOR> = Vec::new();
    // SAFETY: enum_cb only writes to `out` through the raw pointer, which
    // remains valid for the whole EnumDisplayMonitors call (same thread).
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_cb),
            LPARAM(&mut out as *mut Vec<HMONITOR> as isize),
        );
    }
    out
}

/// Enumerate physical monitors; each returned HANDLE must be released via
/// destroy_all before exit.
fn enumerate_monitors() -> Vec<MonitorEntry> {
    let mut result = Vec::new();
    for hmon in enum_hmonitors() {
        // SAFETY: hmon is a valid HMONITOR yielded by EnumDisplayMonitors;
        // MONITORINFOEXW is initialized with the correct cbSize as required.
        let device_name = unsafe {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            let ok = GetMonitorInfoW(hmon, &mut info as *mut _ as *mut _);
            if ok.as_bool() {
                wide_to_string(&info.szDevice)
            } else {
                String::from("<unknown>")
            }
        };
        // SAFETY: hmon valid; count pointer is a valid out-param.
        let count = unsafe {
            let mut n = 0u32;
            match GetNumberOfPhysicalMonitorsFromHMONITOR(hmon, &mut n) {
                Ok(()) => n,
                Err(_) => 0,
            }
        };
        if count == 0 {
            result.push(MonitorEntry {
                device_name: device_name.clone(),
                description: "<no physical monitor>".into(),
                handle: windows::Win32::Foundation::HANDLE::default(),
            });
            continue;
        }
        // SAFETY: array of `count` zeroed PHYSICAL_MONITOR is a valid buffer
        // per dxva2 docs; handles retrieved must later be destroyed.
        let physicals = unsafe {
            let mut arr = vec![PHYSICAL_MONITOR::default(); count as usize];
            match GetPhysicalMonitorsFromHMONITOR(hmon, &mut arr) {
                Ok(()) => arr,
                Err(_) => Vec::new(),
            }
        };
        if physicals.is_empty() {
            result.push(MonitorEntry {
                device_name,
                description: "<physical monitor query failed>".into(),
                handle: windows::Win32::Foundation::HANDLE::default(),
            });
            continue;
        }
        for pm in physicals {
            result.push(MonitorEntry {
                device_name: device_name.clone(),
                description: {
                    let desc_copy = pm.szPhysicalMonitorDescription;
                    wide_to_string(&desc_copy)
                },
                handle: pm.hPhysicalMonitor,
            });
        }
    }
    result
}

fn destroy_all(entries: &[MonitorEntry]) {
    let handles: Vec<PHYSICAL_MONITOR> = entries
        .iter()
        .filter(|e| !e.handle.is_invalid())
        .map(|e| PHYSICAL_MONITOR {
            hPhysicalMonitor: e.handle,
            szPhysicalMonitorDescription: [0u16; 128],
        })
        .collect();
    if handles.is_empty() {
        return;
    }
    // SAFETY: handles were obtained from GetPhysicalMonitorsFromHMONITOR and
    // not yet destroyed; the array layout matches the dxva2 contract.
    unsafe {
        let _ = DestroyPhysicalMonitors(&handles);
    }
}

fn last_error_code() -> u32 {
    // SAFETY: trivially safe thread-local getter.
    unsafe { GetLastError().0 }
}

fn pick_monitor(entries: &[MonitorEntry], filter: Option<&str>) -> anyhow::Result<usize> {
    let candidates: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.handle.is_invalid())
        .map(|(i, _)| i)
        .collect();
    let chosen = match filter {
        Some(f) => {
            let f = f.to_lowercase();
            candidates
                .iter()
                .copied()
                .filter(|&i| {
                    entries[i].description.to_lowercase().contains(&f)
                        || entries[i].device_name.to_lowercase().contains(&f)
                })
                .collect::<Vec<_>>()
        }
        None => candidates.clone(),
    };
    match chosen.len() {
        1 => Ok(chosen[0]),
        0 => anyhow::bail!("no monitor matches filter {filter:?}"),
        n => anyhow::bail!(
            "{n} monitors match filter {filter:?} — pass --monitor to disambiguate: {}",
            chosen
                .iter()
                .map(|&i| format!(
                    "[{i}] {} {}",
                    entries[i].device_name, entries[i].description
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ),
    }
}

fn parse_hex_code(s: &str) -> anyhow::Result<u8> {
    let v = u32::from_str_radix(s, 16)?;
    if v > 0xFF {
        anyhow::bail!("vcp code out of range: {s}");
    }
    Ok(v as u8)
}

fn cmd_list(entries: &[MonitorEntry]) {
    for (i, e) in entries.iter().enumerate() {
        println!(
            "{}",
            json!({
                "index": i,
                "device_name": e.device_name,
                "description": e.description,
                "ddc_capable": !e.handle.is_invalid(),
            })
        );
    }
}

fn cmd_caps(entries: &[MonitorEntry], idx: usize) -> anyhow::Result<()> {
    let h = entries[idx].handle;
    // SAFETY: h is a valid physical monitor handle; len is a valid out-param.
    let len = unsafe {
        let mut n = 0u32;
        if GetCapabilitiesStringLength(h, &mut n) == 0 {
            anyhow::bail!(
                "GetCapabilitiesStringLength failed, err={}",
                last_error_code()
            );
        }
        n
    };
    let mut buf = vec![0u8; len as usize + 1];
    let start = Instant::now();
    // SAFETY: buf is len+1 bytes, larger than the required length; dxva2 writes
    // at most len characters plus NUL.
    let rc = unsafe { CapabilitiesRequestAndCapabilitiesReply(h, &mut buf) };
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    if rc == 0 {
        anyhow::bail!("CapabilitiesRequest failed, err={}", last_error_code());
    }
    let caps = String::from_utf8_lossy(&buf)
        .trim_end_matches('\0')
        .to_string();
    println!(
        "{}",
        json!({
            "t": timestamp(),
            "monitor": entries[idx].description,
            "caps_len": len,
            "elapsed_ms": elapsed,
            "caps": caps,
        })
    );
    Ok(())
}

fn vcp_get(h: windows::Win32::Foundation::HANDLE, code: u8) -> (bool, u32, u32, i32, f64, u32) {
    let mut cur = 0u32;
    let mut max = 0u32;
    let mut vtype = MC_VCP_CODE_TYPE(0);
    let start = Instant::now();
    // SAFETY: h valid; all out-params are valid pointers.
    let rc = unsafe {
        GetVCPFeatureAndVCPFeatureReply(h, code, Some(&mut vtype), &mut cur, Some(&mut max))
    };
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    (rc != 0, cur, max, vtype.0, elapsed, last_error_code())
}

fn cmd_get(entries: &[MonitorEntry], idx: usize, code: u8, repeat: u32, interval_ms: u64) {
    let h = entries[idx].handle;
    for attempt in 0..repeat {
        let (ok, cur, max, vtype, elapsed, err) = vcp_get(h, code);
        println!(
            "{}",
            json!({
                "t": timestamp(),
                "attempt": attempt,
                "code": format!("{code:02x}"),
                "ok": ok,
                "current": if ok { json!(cur) } else { json!(null) },
                "max": if ok { json!(max) } else { json!(null) },
                "vcp_type": vtype,
                "elapsed_ms": elapsed,
                "last_error": err,
            })
        );
        if attempt + 1 < repeat && interval_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(interval_ms));
        }
    }
}

fn cmd_set(entries: &[MonitorEntry], idx: usize, code: u8, value: u32) {
    let h = entries[idx].handle;
    let start = Instant::now();
    // SAFETY: h is a valid physical monitor handle.
    let rc = unsafe { SetVCPFeature(h, code, value) };
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    println!(
        "{}",
        json!({
            "t": timestamp(),
            "code": format!("{code:02x}"),
            "value": value,
            "ok": rc != 0,
            "elapsed_ms": elapsed,
            "last_error": last_error_code(),
        })
    );
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut positional: Vec<String> = Vec::new();
    let mut monitor_filter: Option<String> = None;
    let mut repeat: u32 = 1;
    let mut interval_ms: u64 = 0;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--monitor" => {
                i += 1;
                monitor_filter = args.get(i).cloned();
            }
            "--repeat" => {
                i += 1;
                repeat = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(1);
            }
            "--interval-ms" => {
                i += 1;
                interval_ms = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }
    let cmd = positional.first().map(|s| s.as_str()).unwrap_or("list");

    let entries = enumerate_monitors();
    let rc = (|| -> anyhow::Result<()> {
        match cmd {
            "list" => {
                cmd_list(&entries);
                Ok(())
            }
            "caps" => {
                let idx = pick_monitor(&entries, monitor_filter.as_deref())?;
                cmd_caps(&entries, idx)
            }
            "get" => {
                let code = parse_hex_code(
                    positional
                        .get(1)
                        .ok_or_else(|| anyhow::anyhow!("usage: ddc get <code hex>"))?,
                )?;
                let idx = pick_monitor(&entries, monitor_filter.as_deref())?;
                cmd_get(&entries, idx, code, repeat, interval_ms);
                Ok(())
            }
            "set" => {
                let code = parse_hex_code(
                    positional
                        .get(1)
                        .ok_or_else(|| anyhow::anyhow!("usage: ddc set <code hex> <value>"))?,
                )?;
                let value: u32 = positional
                    .get(2)
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| anyhow::anyhow!("usage: ddc set <code hex> <value>"))?;
                let idx = pick_monitor(&entries, monitor_filter.as_deref())?;
                cmd_set(&entries, idx, code, value);
                Ok(())
            }
            other => anyhow::bail!("unknown command {other:?}"),
        }
    })();
    destroy_all(&entries);
    rc
}
