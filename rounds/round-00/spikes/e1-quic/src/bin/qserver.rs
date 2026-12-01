//! qserver: QUIC server for the E1 throughput spike.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use e15_spki_verifier::PinnedClientVerifier;
use quinn::{Connection, RecvStream, SendStream};
use rustls::crypto::{CryptoProvider, verify_tls13_signature as crypto_verify_tls13};
use rustls::pki_types::{CertificateDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, Error, SignatureScheme};

#[derive(Parser)]
struct Args {
    /// Listen address ip:port (unspecified 0.0.0.0/:: is refused)
    #[arg(long)]
    listen: SocketAddr,
    /// Accept any client certificate (still verify its TLS1.3 signature)
    #[arg(long)]
    trust_any: bool,
}

/// Spike-only client verifier: accepts ANY client certificate but still
/// verifies the handshake signature via webpki.
struct TrustAnyClientVerifier {
    provider: Arc<CryptoProvider>,
}

impl fmt::Debug for TrustAnyClientVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TrustAnyClientVerifier")
    }
}

impl ClientCertVerifier for TrustAnyClientVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        match e15_spki_verifier::spki_sha256(end_entity.as_ref()) {
            Ok(spki) => {
                println!("SPIKE: trusting any client SPKI={}", hex_encode(&spki));
                Ok(ClientCertVerified::assertion())
            }
            Err(_) => Err(Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            )),
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.2 not accepted".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, Error> {
        crypto_verify_tls13(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    e1_quic::hex_encode(bytes)
}

async fn handle_stream(mut send: SendStream, mut recv: RecvStream) -> anyhow::Result<()> {
    let mut op = [0u8; 1];
    recv.read_exact(&mut op).await?;
    match op[0] {
        b'P' => {
            let mut payload = [0u8; 8];
            recv.read_exact(&mut payload).await?;
            send.write_all(&payload).await?;
            send.finish()?;
        }
        b'D' => {
            let mut buf = [0u8; 8];
            recv.read_exact(&mut buf).await?;
            let secs = u64::from_be_bytes(buf);
            let zeros = vec![0u8; 64 * 1024];
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(secs) {
                send.write_all(&zeros).await?;
            }
            send.finish()?;
        }
        b'U' => {
            let start = Instant::now();
            let data = recv.read_to_end(usize::MAX).await?;
            let elapsed_ns = start.elapsed().as_nanos() as u64;
            let mut reply = Vec::with_capacity(16);
            reply.extend_from_slice(&(data.len() as u64).to_be_bytes());
            reply.extend_from_slice(&elapsed_ns.to_be_bytes());
            send.write_all(&reply).await?;
            send.finish()?;
        }
        other => anyhow::bail!("unknown op byte {other:#x}"),
    }
    Ok(())
}

async fn handle_conn(conn: Connection) {
    while let Ok((send, recv)) = conn.accept_bi().await {
        tokio::spawn(async move {
            if let Err(e) = handle_stream(send, recv).await {
                eprintln!("stream error: {e}");
            }
        });
    }
    let s = conn.stats();
    println!(
        "{{\"conn_closed\":true,\"remote\":\"{}\",\"path_rtt_ms\":{},\"path_min_rtt_ms\":{},\"cwnd\":{},\"lost_packets\":{},\"congestion_events\":{},\"sent_packets\":{},\"udp_tx_datagrams\":{},\"udp_rx_datagrams\":{},\"udp_tx_bytes\":{},\"udp_rx_bytes\":{}}}",
        conn.remote_address(),
        s.path.rtt.as_secs_f64() * 1000.0,
        s.path.min_rtt.as_secs_f64() * 1000.0,
        s.path.cwnd,
        s.path.lost_packets,
        s.path.congestion_events,
        s.path.sent_packets,
        s.udp_tx.datagrams,
        s.udp_rx.datagrams,
        s.udp_tx.bytes,
        s.udp_rx.bytes,
    );
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    if args.listen.ip().is_unspecified() {
        anyhow::bail!(
            "refusing to listen on unspecified address {}; pass a concrete interface IP",
            args.listen.ip()
        );
    }
    let id = e1_quic::gen_identity();
    println!("SPKI={}", hex_encode(&id.spki));

    let tls = if args.trust_any {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(TrustAnyClientVerifier {
            provider: provider.clone(),
        });
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![id.cert_der.clone()], id.key_der.clone_key())?;
        cfg.alpn_protocols = vec![e1_quic::ALPN_WSH.to_vec()];
        cfg
    } else {
        // pinned mode is unused in this spike's recipe; require explicit trust in future rounds
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(PinnedClientVerifier::new(vec![], provider.clone()));
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![id.cert_der.clone()], id.key_der.clone_key())?;
        cfg.alpn_protocols = vec![e1_quic::ALPN_WSH.to_vec()];
        cfg
    };

    let server_config = e1_quic::quinn_server_config(tls)?;
    let endpoint = quinn::Endpoint::server(server_config, args.listen)?;
    println!("LISTENING={}", args.listen);

    while let Some(incoming) = endpoint.accept().await {
        tokio::spawn(async move {
            match incoming.await {
                Ok(conn) => {
                    println!(
                        "CONNECTION from={} rtt0={:?}",
                        conn.remote_address(),
                        conn.rtt()
                    );
                    handle_conn(conn).await;
                }
                Err(e) => eprintln!("incoming failed: {e}"),
            }
        });
    }
    Ok(())
}
