//! Live SSH hardening probe (spike E15). Uses the system OpenSSH binaries
//! explicitly (NOT any Git-Bash ssh). Read-only with respect to the user's
//! real known_hosts; temp files go in a fresh temp directory.

use std::fs;
use std::process::Command;

use serde_json::{Value, json};

const SSH: &str = r"C:\Windows\System32\OpenSSH\ssh.exe";
const SSH_KEYGEN: &str = r"C:\Windows\System32\OpenSSH\ssh-keygen.exe";

struct Out {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run(exe: &str, args: &[&str]) -> Out {
    let o = Command::new(exe)
        .args(args)
        .output()
        .expect("failed to spawn process");
    Out {
        code: o.status.code(),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

fn main() {
    let mut report = serde_json::Map::new();

    // versions: ssh -V prints on stderr; both binaries ship in the same OpenSSH install
    let ssh_v = run(SSH, &["-V"]);
    let ssh_version = if ssh_v.stderr.trim().is_empty() {
        ssh_v.stdout.trim().to_string()
    } else {
        ssh_v.stderr.trim().to_string()
    };
    // ssh-keygen has no version flag; usage output proves the binary runs
    let keygen_probe = run(SSH_KEYGEN, &["-?"]);
    report.insert(
        "ssh_version".into(),
        json!({
            "ssh_exe": SSH,
            "ssh_keygen_exe": SSH_KEYGEN,
            "version_output": ssh_version,
            "note": "both binaries ship in the same OpenSSH-for-Windows installation; ssh-keygen has no -V flag",
            "ssh_keygen_invocable": keygen_probe.code.is_some(),
        }),
    );

    // (a) ssh-keygen -F lookup in the user's default known_hosts (read-only)
    let lookup = run(SSH_KEYGEN, &["-F", "192.168.100.169"]);
    let line_count = lookup
        .stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count();
    // stdout may contain key material; only count lines, never print them
    let found = lookup.code == Some(0) && line_count > 0;
    report.insert(
        "known_hosts_lookup".into(),
        json!({
            "cmd": "ssh-keygen -F 192.168.100.169",
            "exit_code": lookup.code,
            "found": found,
            "line_count": line_count,
            "stderr": lookup.stderr.trim(),
        }),
    );

    // temp dir for (b) and (d)
    let tmp = std::env::temp_dir().join(format!("ssh-probe-{}", std::process::id()));
    fs::create_dir_all(&tmp).expect("create temp dir");

    // (b) unknown-host refusal: empty UserKnownHostsFile must stay empty
    let kh = tmp.join("kh");
    fs::write(&kh, b"").expect("create empty kh");
    let kh_str = kh.to_string_lossy().into_owned();
    let refusal = run(
        SSH,
        &[
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            &format!("UserKnownHostsFile={kh_str}"),
            "-o",
            "GlobalKnownHostsFile=NUL",
            "--",
            "mac",
            "true",
        ],
    );
    let kh_len = fs::metadata(&kh).map(|m| m.len()).unwrap_or(u64::MAX);
    report.insert(
        "unknown_host_refusal".into(),
        json!({
            "exit_code": refusal.code,
            "stderr": refusal.stderr.trim(),
            "kh_bytes_after": kh_len,
            "kh_still_empty": kh_len == 0,
        }),
    );

    // (c) normal connect through ssh-config alias with strict checking
    let normal = run(
        SSH,
        &[
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=yes",
            "--",
            "mac",
            "true",
        ],
    );
    report.insert(
        "normal_connect".into(),
        json!({
            "exit_code": normal.code,
            "stderr": normal.stderr.trim(),
        }),
    );

    // (d) defense-in-depth: option-looking destination after `--` must be
    // treated as a hostname, never as an option
    let pwned = tmp.join("pwned.txt");
    let evil_dest = format!(
        "-oProxyCommand=cmd /c echo PWNED > {}",
        pwned.to_string_lossy()
    );
    let inject = run(SSH, &["-o", "BatchMode=yes", "--", &evil_dest]);
    let pwned_exists = pwned.exists();
    report.insert(
        "injection_after_double_dash".into(),
        json!({
            "destination_arg": evil_dest,
            "exit_code": inject.code,
            "stderr": inject.stderr.trim(),
            "pwned_file_exists": pwned_exists,
            "injection_executed": pwned_exists,
        }),
    );

    let _ = fs::remove_dir_all(&tmp);

    let summary = Value::Object(report);
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
}
