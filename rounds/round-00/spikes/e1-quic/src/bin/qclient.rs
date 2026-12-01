//! qclient: QUIC client for the E1 throughput spike.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use serde_json::json;

#[derive(Parser)]
struct Args {
    #[arg(long)]
    server: SocketAddr,
    /// hex-encoded SHA-256 of the server's pinned SPKI
    #[arg(long)]
    pin: String,
    /// local UDP socket address for the endpoint (default 0.0.0.0:0)
    #[arg(long)]
    bind: Option<SocketAddr>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// N fresh connections; measure connect+handshake time
    Handshake {
        #[arg(long)]
        count: u32,
    },
    /// N sequential echo pings on one connection
    Rtt {
        #[arg(long)]
        count: u32,
    },
    /// One bulk stream
    Bulk {
        #[arg(long)]
        dir: String,
        #[arg(long)]
        secs: u64,
    },
}

fn make_endpoint(
    server: SocketAddr,
    pin: [u8; 32],
    bind: Option<SocketAddr>,
) -> anyhow::Result<(quinn::Endpoint, e1_quic::Identity)> {
    let id = e1_quic::gen_identity();
    let tls =
        e15_spki_verifier::client_config(vec![id.cert_der.clone()], id.key_der.clone_key(), pin)?;
    let client_cfg = e1_quic::quinn_client_config(tls)?;
    let bind: SocketAddr = bind.unwrap_or(if server.is_ipv4() {
        "0.0.0.0:0".parse().unwrap()
    } else {
        "[::]:0".parse().unwrap()
    });
    let mut ep = quinn::Endpoint::client(bind)?;
    ep.set_default_client_config(client_cfg);
    Ok((ep, id))
}

async fn connect(
    ep: &quinn::Endpoint,
    server: SocketAddr,
) -> anyhow::Result<(quinn::Connection, Duration)> {
    let start = Instant::now();
    let conn = ep.connect(server, "localhost")?.await?;
    Ok((conn, start.elapsed()))
}

fn stats_json(conn: &quinn::Connection) -> serde_json::Value {
    let s = conn.stats();
    json!({
        "path_rtt_ms": s.path.rtt.as_secs_f64() * 1000.0,
        "path_min_rtt_ms": s.path.min_rtt.as_secs_f64() * 1000.0,
        "cwnd": s.path.cwnd,
        "lost_packets": s.path.lost_packets,
        "sent_packets": s.path.sent_packets,
        "udp_tx_datagrams": s.udp_tx.datagrams,
        "udp_rx_datagrams": s.udp_rx.datagrams,
        "congestion_events": s.path.congestion_events,
    })
}

fn summarize_ms(times: &[f64]) -> serde_json::Value {
    let mut sorted = times.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    json!({
        "count": sorted.len(),
        "min_ms": sorted.first(),
        "p50_ms": e1_quic::percentile(&sorted, 0.50),
        "p95_ms": e1_quic::percentile(&sorted, 0.95),
        "max_ms": sorted.last(),
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let pin_bytes = e1_quic::hex_decode(&args.pin)?;
    if pin_bytes.len() != 32 {
        anyhow::bail!("pin must be 32 bytes hex");
    }
    let mut pin = [0u8; 32];
    pin.copy_from_slice(&pin_bytes);

    match args.cmd {
        Cmd::Handshake { count } => {
            let mut times = Vec::new();
            let mut errors = 0u32;
            for _ in 0..count {
                let (ep, _id) = make_endpoint(args.server, pin, args.bind)?;
                match connect(&ep, args.server).await {
                    Ok((conn, dt)) => {
                        times.push(dt.as_secs_f64() * 1000.0);
                        conn.close(0u32.into(), b"done");
                    }
                    Err(e) => {
                        errors += 1;
                        eprintln!("handshake error: {e}");
                    }
                }
                ep.close(0u32.into(), b"");
                ep.wait_idle().await;
            }
            let mut summary = summarize_ms(&times);
            summary["op"] = json!("handshake");
            summary["errors"] = json!(errors);
            println!("{summary}");
        }
        Cmd::Rtt { count } => {
            let (ep, _id) = make_endpoint(args.server, pin, args.bind)?;
            let (conn, _) = connect(&ep, args.server).await?;
            let mut times = Vec::new();
            for i in 0..count {
                let payload = (i as u64).to_be_bytes();
                let start = Instant::now();
                let (mut send, mut recv) = conn.open_bi().await?;
                send.write_all(b"P").await?;
                send.write_all(&payload).await?;
                send.finish()?;
                let mut echo = [0u8; 8];
                recv.read_exact(&mut echo).await?;
                times.push(start.elapsed().as_secs_f64() * 1000.0);
                if echo != payload {
                    eprintln!("echo mismatch at ping {i}");
                }
            }
            let mut summary = summarize_ms(&times);
            summary["op"] = json!("rtt");
            summary["conn"] = stats_json(&conn);
            println!("{summary}");
            conn.close(0u32.into(), b"done");
            ep.close(0u32.into(), b"");
            ep.wait_idle().await;
        }
        Cmd::Bulk { dir, secs } => {
            let (ep, _id) = make_endpoint(args.server, pin, args.bind)?;
            let (conn, _) = connect(&ep, args.server).await?;
            let start = Instant::now();
            let bytes: u64 = match dir.as_str() {
                "down" => {
                    let (mut send, mut recv) = conn.open_bi().await?;
                    send.write_all(b"D").await?;
                    send.write_all(&secs.to_be_bytes()).await?;
                    send.finish()?;
                    let data = recv.read_to_end(usize::MAX).await?;
                    data.len() as u64
                }
                "up" => {
                    let (mut send, mut recv) = conn.open_bi().await?;
                    send.write_all(b"U").await?;
                    let zeros = vec![0u8; 64 * 1024];
                    let mut sent = 0u64;
                    let wstart = Instant::now();
                    while wstart.elapsed() < Duration::from_secs(secs) {
                        send.write_all(&zeros).await?;
                        sent += zeros.len() as u64;
                    }
                    send.finish()?;
                    let mut reply = [0u8; 16];
                    recv.read_exact(&mut reply).await?;
                    let server_bytes = u64::from_be_bytes(reply[..8].try_into().unwrap());
                    sent.max(server_bytes)
                }
                other => anyhow::bail!("unknown dir {other}"),
            };
            let elapsed = start.elapsed().as_secs_f64();
            let mbits = (bytes as f64) * 8.0 / elapsed / 1e6;
            let summary = json!({
                "op": "bulk",
                "dir": dir,
                "secs": secs,
                "bytes": bytes,
                "elapsed_s": elapsed,
                "mbit_per_s": mbits,
                "conn": stats_json(&conn),
            });
            println!("{summary}");
            conn.close(0u32.into(), b"done");
            ep.close(0u32.into(), b"");
            ep.wait_idle().await;
        }
    }
    Ok(())
}
