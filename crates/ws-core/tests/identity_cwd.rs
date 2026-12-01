//! 单段相对路径的身份文件加载（独立进程：改 cwd）。
#![cfg(unix)]

use std::path::Path;
use ws_core::identity::Identity;

#[test]
fn load_or_create_single_segment_relative_path() {
    let base = std::env::temp_dir().join(format!(
        "ws-identity-cwd-{}-{:016x}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&base).unwrap();
    std::env::set_current_dir(&base).unwrap();
    let first = Identity::load_or_create(Path::new("identity.pem"));
    let first = first.expect("first load_or_create must succeed");
    let second = Identity::load_or_create(Path::new("identity.pem"))
        .expect("second load_or_create must succeed");
    assert_eq!(first.host_id(), second.host_id());
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(base.join("identity.pem"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    std::env::set_current_dir("/").unwrap();
    std::fs::remove_dir_all(&base).unwrap();
}
