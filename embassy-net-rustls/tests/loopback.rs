// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A rustls client and a [`TlsSocket`](embassy_net_rustls::TlsSocket) server,
//! each on an embassy-net stack of its own, the two cabled together. On the
//! host, with `RustCrypto`'s provider at both ends.

use std::io::{ErrorKind, Read as _, Write as _};
use std::net::Ipv4Addr;
use std::sync::Arc;

use embassy_futures::block_on;
use embassy_futures::join::join;
use embassy_futures::select::{Either, select, select4};
use embassy_net::tcp::{TcpListener, TcpSocket};
use embassy_net::wire::{IpCidr, Ipv4Cidr};
use embassy_net::{Stack, StackStorage, StaticPool};
use embassy_net_driver_channel::driver::{HardwareAddress, LinkState};
use embassy_net_driver_channel::{RxRunner, State, TxRunner};
use embassy_net_rustls::{OVERHEAD, TlsSocket};
use embassy_time::{Duration, Timer};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, ServerConfig, SignatureScheme};

/// The examples' bench certificate and its key.
static CERT: &[u8] = include_bytes!("../../examples/pic32ck-curiosity-ultra/certs/cert.der");
static KEY: &[u8] = include_bytes!("../../examples/pic32ck-curiosity-ultra/certs/key.der");

const SERVER: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 1);
const CLIENT: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 2);

fn server_config() -> Arc<ServerConfig> {
    let mut config = ServerConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(CERT)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY)))
        .unwrap();
    config.send_tls13_tickets = 0;
    Arc::new(config)
}

/// Takes any certificate: the tests are of the connection.
#[derive(Debug)]
struct AnyCertificate;

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ECDSA_NISTP256_SHA256]
    }
}

/// How a connection ended for the client.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// With a `close_notify`.
    Closed,
    /// The TCP stream ended with no `close_notify`.
    Truncated,
    /// The TCP connection was reset.
    Reset,
}

/// Connects, sends `request`, and reads to the end.
async fn client(stack: Stack<'_>, request: &[u8]) -> (Vec<u8>, End) {
    let (mut rx, mut tx) = (vec![0; 4096], vec![0; 4096]);
    let mut socket = TcpSocket::new(stack, &mut rx, &mut tx).unwrap();
    socket.connect((SERVER, 443)).await.unwrap();
    let config = ClientConfig::builder_with_provider(Arc::new(rustls_rustcrypto::provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCertificate))
        .with_no_client_auth();
    let mut tls = ClientConnection::new(Arc::new(config), ServerName::try_from("pic32ck-624743.local").unwrap()).unwrap();
    tls.writer().write_all(request).unwrap();
    let mut received = Vec::new();
    let mut buffer = [0; 2048];
    loop {
        while tls.wants_write() {
            let mut out = Vec::new();
            tls.write_tls(&mut out).unwrap();
            let mut out = &out[..];
            while !out.is_empty() {
                match socket.write(out).await {
                    Ok(n) => out = &out[n..],
                    Err(_) => return (received, End::Reset),
                }
            }
        }
        let Ok(n) = socket.read(&mut buffer).await else { return (received, End::Reset) };
        let mut data = &buffer[..n];
        // An empty read tells rustls the stream ended.
        loop {
            tls.read_tls(&mut data).unwrap();
            tls.process_new_packets().unwrap();
            match tls.reader().read_to_end(&mut received) {
                Ok(_) => return (received, End::Closed),
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => return (received, End::Truncated),
                Err(e) => assert_eq!(e.kind(), ErrorKind::WouldBlock),
            }
            if data.is_empty() {
                break;
            }
        }
    }
}

/// Carries one stack's packets to the other.
async fn cable(mut from: TxRunner<'_>, mut to: RxRunner<'_>) -> ! {
    loop {
        let packet = from.tx().await;
        let mut buffer = to.rx_buf().await;
        buffer.set_len(packet.len());
        buffer.copy_from_slice(&packet);
        to.rx(buffer).await;
    }
}

/// Serves one connection with `serve` while a client sends `request`: what
/// the client received, and how it ended.
fn run(request: &[u8], serve: impl AsyncFnOnce(TlsSocket<'_, '_, '_>)) -> (Vec<u8>, End) {
    let (mut channel_a, mut channel_b) = (State::<4, 4>::new(), State::<4, 4>::new());
    let (runner_a, device_a) = embassy_net_driver_channel::new(&mut channel_a, HardwareAddress::Ethernet([2, 0, 0, 0, 0, 1]), 1514);
    let (runner_b, device_b) = embassy_net_driver_channel::new(&mut channel_b, HardwareAddress::Ethernet([2, 0, 0, 0, 0, 2]), 1514);
    let (state_a, rx_a, tx_a) = runner_a.split();
    let (state_b, rx_b, tx_b) = runner_b.split();
    state_a.set_link_state(LinkState::Up);
    state_b.set_link_state(LinkState::Up);

    let (mut storage_a, mut storage_b) = (StackStorage::new(), StackStorage::new());
    let (server, mut net_a) = Stack::new(&mut storage_a, Box::leak(Box::new(StaticPool::<1536, 32, 4>::new())), 1);
    let (peer, mut net_b) = Stack::new(&mut storage_b, Box::leak(Box::new(StaticPool::<1536, 32, 4>::new())), 2);
    let (mut device_a, mut device_b) = (device_a, device_b);
    server.add_iface_borrowed(&mut device_a).unwrap().add_ip_addr(IpCidr::V4(Ipv4Cidr::new(SERVER, 24))).unwrap();
    peer.add_iface_borrowed(&mut device_b).unwrap().add_ip_addr(IpCidr::V4(Ipv4Cidr::new(CLIENT, 24))).unwrap();

    let serving = async {
        let mut listener = TcpListener::new(server).unwrap();
        listener.listen(443).unwrap();
        let token = listener.accept().await.unwrap();
        let (mut tcp_rx, mut tcp_tx) = (vec![0; 4096], vec![0; 4096]);
        let mut socket = TcpSocket::new(server, &mut tcp_rx, &mut tcp_tx).unwrap();
        socket.accept(token).await.unwrap();
        let (mut rx, mut plain, mut tx, mut out) = (vec![0; 16_384 + 325], vec![0; 16_384], vec![0; 4096], vec![0; 4096 - OVERHEAD]);
        let connection = embassy_net_rustls::accept(socket, server_config(), &mut rx, &mut plain, &mut tx, &mut out).await.unwrap();
        serve(connection).await;
    };
    let both = select(join(client(peer, request), serving), Timer::after(Duration::from_secs(30)));
    let network = select4(net_a.run(), net_b.run(), cable(tx_a, rx_b), cable(tx_b, rx_a));
    match block_on(select(both, network)) {
        Either::First(Either::First((received, ()))) => received,
        _ => panic!("timed out"),
    }
}

/// Reads `N` bytes.
async fn read<const N: usize>(socket: &mut TlsSocket<'_, '_, '_>) -> [u8; N] {
    use embedded_io_async::Read as _;
    let mut data = [0; N];
    socket.split().0.read_exact(&mut data).await.unwrap();
    data
}

#[test]
fn close_sends_what_is_gathered_then_a_close_notify() {
    use embedded_io_async::Write as _;
    let received = run(b"ping", async |mut socket| {
        assert_eq!(&read::<4>(&mut socket).await, b"ping");
        // No flush: `close` must send it.
        socket.split().1.write_all(b"pong").await.unwrap();
        socket.close().await.unwrap();
    });
    assert_eq!(received, (b"pong".to_vec(), End::Closed));
}

#[test]
fn abort_resets_the_connection() {
    let received = run(b"ping", async |mut socket| {
        assert_eq!(&read::<4>(&mut socket).await, b"ping");
        socket.abort().await.unwrap();
    });
    assert_eq!(received, (Vec::new(), End::Reset));
}

#[cfg(feature = "picoserve")]
#[test]
fn picoserve_serves_over_it_and_closes_cleanly() {
    static BODY: [u8; 40_000] = [b'x'; 40_000];
    let (received, end) = run(b"GET / HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n", async |socket| {
        let app = picoserve::Router::new().route("/", picoserve::routing::get_service(picoserve::response::File::with_content_type("application/octet-stream", &BODY)));
        let config = picoserve::Config::new(picoserve::Timeouts {
            start_read_request: Duration::from_secs(5),
            persistent_start_read_request: Duration::from_secs(5),
            read_request: Duration::from_secs(5),
            write: Duration::from_secs(5),
        });
        let served = picoserve::Server::new(&app, &config, &mut [0; 2048]).serve(socket).await.unwrap();
        assert_eq!(served.handled_requests_count, 1);
    });
    let head = String::from_utf8_lossy(&received[..received.len().min(200)]);
    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    assert!(received.ends_with(&BODY));
    assert_eq!(end, End::Closed);
}
