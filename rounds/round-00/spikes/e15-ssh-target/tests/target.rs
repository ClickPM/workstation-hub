use e15_ssh_target::{parse_target, ssh_args};

fn ok(s: &str) {
    assert!(
        parse_target(s).is_ok(),
        "should accept {s:?}: {:?}",
        parse_target(s)
    );
}

fn err(s: &str) {
    assert!(parse_target(s).is_err(), "should reject {s:?}");
}

#[test]
fn accept_valid_targets() {
    for s in [
        "mac",
        "ssh://mac",
        "ssh://clcik@192.168.100.169:22",
        "ssh://[::1]",
        "ssh://[fe80::1]:2222",
        "host.example-1",
    ] {
        ok(s);
    }
    let t = parse_target("ssh://clcik@192.168.100.169:22").unwrap();
    assert_eq!(t.user.as_deref(), Some("clcik"));
    assert_eq!(t.host, "192.168.100.169");
    assert_eq!(t.port, Some(22));
    let t = parse_target("ssh://[fe80::1]:2222").unwrap();
    assert_eq!(t.host, "[fe80::1]");
    assert_eq!(t.port, Some(2222));
    let t = parse_target("mac").unwrap();
    assert_eq!(t.user, None);
    assert_eq!(t.port, None);
}

#[test]
fn reject_invalid_targets() {
    for s in [
        "-oProxyCommand=calc",
        "ssh://-oProxyCommand=calc",
        "ssh://user@-host",
        "ssh://%2DoProxyCommand=x",
        "ssh://a b",
        "ssh://host;id",
        "ssh://host$(id)",
        "ssh://Root@host",
        "ssh://host:abc",
        "ssh://host:0",
        "ssh://host:70000",
        "ssh://user@",
        "ssh://",
        "",
        "ssh://[fe80::1%eth0]",
        "http://host",
        "ssh://host/path",
        "ssh://u@h@h",
    ] {
        err(s);
    }
}

#[test]
fn ssh_args_has_double_dash_before_destination() {
    let t = parse_target("ssh://clcik@192.168.100.169:22").unwrap();
    let args = ssh_args(&t, &["true"]);
    let pos_dashdash = args
        .iter()
        .position(|a| a == "--")
        .expect("must contain --");
    let pos_dest = args
        .iter()
        .position(|a| a == "clcik@192.168.100.169")
        .expect("must contain destination");
    assert_eq!(
        pos_dest,
        pos_dashdash + 1,
        "-- must be immediately before destination"
    );
    // fixed options present (this target has an explicit port)
    let joined1: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(joined1.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
    assert!(
        joined1
            .windows(2)
            .any(|w| w == ["-o", "StrictHostKeyChecking=yes"])
    );
    assert!(joined1.windows(2).any(|w| w == ["-p", "22"]));
    // destination comes after the barrier; fixed command passed as separate args
    let evil = parse_target("host.example-1").unwrap();
    let args = ssh_args(&evil, &["echo", "hi"]);
    let pos = args.iter().position(|a| a == "--").unwrap();
    assert_eq!(args[pos + 1], "host.example-1");
    assert_eq!(args[pos + 2], "echo");
    assert_eq!(args[pos + 3], "hi");
}

#[test]
fn ssh_args_no_port_flag_when_absent() {
    let t = parse_target("mac").unwrap();
    let args = ssh_args(&t, &["true"]);
    assert!(!args.iter().any(|a| a == "-p"));
}
