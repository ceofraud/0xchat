//! A local TLS server for the certificate-fallback tests.
//!
//! The mIRC-style fallback (connect anyway when the certificate does not
//! verify) is the kind of behaviour that is easy to break silently, so it is
//! covered end-to-end rather than by mocking the handshake. That needs a real
//! TLS server presenting a certificate for the *wrong* hostname — the hosted
//! IRC network situation the fallback exists for.
//!
//! The certificate is generated at test time rather than checked in as a
//! fixture: a committed key pair eventually expires, and regenerating one by
//! hand is exactly the chore that leaves a test disabled.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// The name on the test certificate. Clients connect to `127.0.0.1`, so this
/// never matches and verification must fail.
const WRONG_HOST: &str = "wrong-host.invalid";

/// Start a TLS server on `127.0.0.1:0` whose certificate is valid, self-signed
/// and issued for [`WRONG_HOST`].
///
/// It accepts `accepts` connections and writes `reply` to each — two is the
/// usual number, because the client aborts the first (verified) handshake once
/// it sees the wrong certificate and then reconnects for the unverified retry.
/// Returns the bound port and the server thread's handle.
pub fn spawn_wrong_host_server(reply: &'static [u8], accepts: usize) -> (u16, JoinHandle<()>) {
    let issued = rcgen::generate_simple_self_signed(vec![WRONG_HOST.to_string()])
        .expect("generate a self-signed test certificate");
    let cert: CertificateDer<'static> = issued.cert.der().clone();
    let key: PrivateKeyDer<'static> =
        PrivatePkcs8KeyDer::from(issued.signing_key.serialize_der()).into();

    let config = ServerConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("default protocol versions")
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .expect("build the test server config");
    let config = std::sync::Arc::new(config);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("listener address").port();

    let handle = thread::spawn(move || {
        for _ in 0..accepts {
            let Ok((sock, _)) = listener.accept() else {
                break;
            };
            let Ok(conn) = ServerConnection::new(config.clone()) else {
                continue;
            };
            let mut tls = StreamOwned::new(conn, sock);
            // The verified attempt bails out mid-handshake, so every step
            // here is best-effort: a failure just means this was the
            // connection the client threw away.
            let mut buf = [0u8; 4096];
            let _ = tls.read(&mut buf);
            let _ = tls.write_all(reply);
            let _ = tls.flush();
            // Hold the connection open briefly so the client can read the
            // reply before the socket closes under it.
            thread::sleep(Duration::from_millis(200));
        }
    });

    (port, handle)
}

/// Like [`spawn_wrong_host_server`], but also captures every byte the client
/// sends on the *last* accepted connection (the unverified fallback, once
/// the verified attempt has already been thrown away) — so a test can assert
/// on what actually went out on the wire, not just on what the GUI was told.
pub fn spawn_wrong_host_server_capturing(
    reply: &'static [u8],
    accepts: usize,
) -> (u16, JoinHandle<()>, Arc<Mutex<Vec<u8>>>) {
    let issued = rcgen::generate_simple_self_signed(vec![WRONG_HOST.to_string()])
        .expect("generate a self-signed test certificate");
    let cert: CertificateDer<'static> = issued.cert.der().clone();
    let key: PrivateKeyDer<'static> =
        PrivatePkcs8KeyDer::from(issued.signing_key.serialize_der()).into();

    let config = ServerConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("default protocol versions")
    .with_no_client_auth()
    .with_single_cert(vec![cert], key)
    .expect("build the test server config");
    let config = std::sync::Arc::new(config);

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let port = listener.local_addr().expect("listener address").port();

    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_thread = captured.clone();
    let handle = thread::spawn(move || {
        for i in 0..accepts {
            let Ok((sock, _)) = listener.accept() else {
                break;
            };
            let Ok(conn) = ServerConnection::new(config.clone()) else {
                continue;
            };
            let mut tls = StreamOwned::new(conn, sock);
            let mut buf = [0u8; 4096];
            // Drain whatever the client sends within a short window rather
            // than a single `read`: the registration block is one
            // `write_all` on the client but may still arrive as more than
            // one TLS record.
            let deadline = Instant::now() + Duration::from_millis(500);
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let _ = tls.sock.set_read_timeout(Some(remaining));
                match tls.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if i == accepts - 1 {
                            captured_thread.lock().unwrap().extend_from_slice(&buf[..n]);
                        }
                    }
                }
            }
            let _ = tls.write_all(reply);
            let _ = tls.flush();
            thread::sleep(Duration::from_millis(200));
        }
    });

    (port, handle, captured)
}
