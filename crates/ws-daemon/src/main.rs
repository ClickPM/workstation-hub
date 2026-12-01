//! macOS / Linux 协作服务端占位入口；运行单元、身份与信任建立随网络层落地。

fn main() {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        println!(
            "ws-daemon {}: run / identity / trust land with the network layer",
            env!("CARGO_PKG_VERSION")
        );
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        eprintln!("ws-daemon: unsupported operating system");
    }
    std::process::exit(2);
}
