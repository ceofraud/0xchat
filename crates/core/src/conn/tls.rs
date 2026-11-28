//! Transport setup: address resolution, TCP connect, and the rustls
//! client configuration — the verifying one, and the deliberately
//! unverified fallback mIRC-style clients offer for servers with a bad
//! certificate.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use super::{Stream, ATTEMPT_TIMEOUT, CONNECT_TIMEOUT, READ_POLL_TIMEOUT, TLS_HANDSHAKE_TIMEOUT};

/// Resolve `addr` (`host:port`) into socket addresses, IPv4 first, then IPv6.
/// Most IRC networks answer IPv4 immediately, while a black-holed IPv6 (the
/// pureirc case) would otherwise burn the first attempt slot.
pub(super) fn resolve_addrs_v4_first(addr: &str) -> Result<Vec<std::net::SocketAddr>, String> {
    use std::net::ToSocketAddrs;
    let mut addrs: Vec<std::net::SocketAddr> = addr
        .to_socket_addrs()
        .map_err(|e| format!("resolve failed: {e}"))?
        .collect();
    addrs.sort_by_key(|a| a.is_ipv6()); // IPv4 (false) first, IPv6 (true) last
    Ok(addrs)
}

/// One TCP connect to `a`, bounded by the per-attempt timeout and whatever
/// remains of the overall `deadline`.
pub(super) fn connect_address(
    a: std::net::SocketAddr,
    deadline: std::time::Instant,
) -> Result<TcpStream, String> {
    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
    if remaining.is_zero() {
        return Err("connect failed: timed out".into());
    }
    TcpStream::connect_timeout(&a, ATTEMPT_TIMEOUT.min(remaining)).map_err(|e| {
        let hint = crate::conn::local_network_hint(&a, &e).unwrap_or_default();
        format!("connect failed: {e}{hint}")
    })
}

/// The rustls crypto provider, built once. `ring`, not the `aws-lc-rs`
/// default, which needs CMake and (Windows) NASM to build. Passed
/// explicitly rather than installed as a process-global default, so the
/// engine stays safe to embed in a host that's already chosen its own.
fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    static PROVIDER: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| Arc::new(rustls::crypto::ring::default_provider()))
        .clone()
}

/// The trusted root certificates, loaded once. OS trust store first, so
/// the client honours whatever the machine trusts (corporate roots, an
/// admin-added IRC CA) — what `native-tls` did implicitly. Falls back to
/// the bundled Mozilla set when the platform store is missing/empty, the
/// normal state of a minimal Linux container.
fn root_store() -> Arc<RootCertStore> {
    static ROOTS: OnceLock<Arc<RootCertStore>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let mut store = RootCertStore::empty();
            let native = rustls_native_certs::load_native_certs();
            for cert in native.certs {
                let _ = store.add(cert);
            }
            if store.is_empty() {
                store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            }
            Arc::new(store)
        })
        .clone()
}

/// The normal client config: verify the certificate chain and the hostname.
fn verifying_config() -> Result<Arc<ClientConfig>, String> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(c) = CONFIG.get() {
        return Ok(c.clone());
    }
    let config = ClientConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS init failed: {e}"))?
        .with_root_certificates(root_store())
        .with_no_client_auth();
    let config = Arc::new(config);
    Ok(CONFIG.get_or_init(|| config).clone())
}

/// The mIRC-style fallback config: accept the certificate whatever it
/// says. Used only after a verified handshake already failed on the same
/// address; every connection that ends up here is reported to the GUI and
/// badged "TLS (certificate not verified)" — never silent.
fn unverified_config() -> Result<Arc<ClientConfig>, String> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(c) = CONFIG.get() {
        return Ok(c.clone());
    }
    let config = ClientConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS init failed: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert {
            provider: crypto_provider(),
        }))
        .with_no_client_auth();
    let config = Arc::new(config);
    Ok(CONFIG.get_or_init(|| config).clone())
}

/// A certificate verifier that accepts any server certificate — mIRC's
/// "accept invalid certificate", so a hosted network presenting a
/// provider cert for a different hostname stays reachable. Signature
/// checking still delegates to the real provider: only *identity* checks
/// are skipped, not a malformed handshake.
#[derive(Debug)]
struct AcceptAnyServerCert {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Run the TLS handshake on a fresh socket. With `verify` the certificate
/// chain AND hostname are checked (the secure default); without it the
/// handshake accepts any certificate — the mIRC-style fallback for servers
/// whose certificate doesn't match the address you connected to.
pub(super) fn tls_handshake(
    stream: TcpStream,
    host: &str,
    verify: bool,
    connect_deadline: Instant,
) -> Result<Stream, String> {
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(1)))
        .map_err(|e| format!("set_write_timeout failed: {e}"))?;
    stream
        .set_nodelay(true)
        .map_err(|e| format!("set_nodelay failed: {e}"))?;
    // bound the handshake: a server that completes TCP connect and says
    // nothing would otherwise hang this thread forever ("connecting..."
    // with no way out but Disconnect). apply_read_timeout replaces this
    // with the short read-loop timeout once the handshake is done.
    stream
        .set_read_timeout(Some(TLS_HANDSHAKE_TIMEOUT))
        .map_err(|e| format!("set_read_timeout failed: {e}"))?;

    let config = if verify {
        verifying_config()?
    } else {
        unverified_config()?
    };
    let name = server_name(host)?;
    let conn = ClientConnection::new(config, name).map_err(|e| format!("TLS init failed: {e}"))?;
    let mut tls = StreamOwned::new(conn, stream);
    // drive the handshake to completion NOW, not lazily on first read:
    // establish_transport needs a cert problem reported here so it can
    // retry this mirror unverified, rather than surfacing much later as a
    // read error on a connection the GUI already considers up
    let mut io = HandshakeIo {
        socket: &mut tls.sock,
        deadline: connect_deadline.min(Instant::now() + TLS_HANDSHAKE_TIMEOUT),
    };
    while tls.conn.is_handshaking() {
        match tls.conn.complete_io(&mut io) {
            Ok(_) => {}
            Err(e) => return Err(format!("TLS handshake failed: {e}")),
        }
    }
    Ok(Stream::Tls(Box::new(tls)))
}

/// Apply the remaining *total* deadline on every I/O call, including
/// inside rustls's complete_io loop, so a peer trickling bytes can't reset
/// the handshake budget indefinitely.
struct HandshakeIo<'a> {
    socket: &'a mut TcpStream,
    deadline: Instant,
}
impl HandshakeIo<'_> {
    fn remaining(&self) -> io::Result<Duration> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "TLS handshake deadline elapsed",
            ))
        } else {
            Ok(remaining)
        }
    }
}
impl Read for HandshakeIo<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.remaining()?))?;
        self.socket.read(bytes)
    }
}
impl Write for HandshakeIo<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket
            .set_write_timeout(Some(self.remaining()?.min(Duration::from_secs(1))))?;
        self.socket.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.remaining()?;
        self.socket.flush()
    }
}

/// Resolve the SNI/verification name for `host`. rustls needs a typed name
/// and, unlike `native-tls`, won't silently accept a bare IP as a DNS name
/// — an address like `/server 192.0.2.1` needs explicit classification.
pub(super) fn server_name(host: &str) -> Result<ServerName<'static>, String> {
    // an IPv6 literal arrives bracketed, as `[2001:db8::1]:6697` needs it
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return Ok(ServerName::IpAddress(ip.into()));
    }
    ServerName::try_from(host.to_string()).map_err(|e| format!("invalid server name {host:?}: {e}"))
}

/// Apply the short read timeout so the read loop keeps draining commands
/// while idle. Set only AFTER any handshake — the timeout would otherwise
/// apply to the handshake's own reads too, routinely over 120ms, aborting
/// it instead of just the idle poll.
pub(super) fn apply_read_timeout(stream: &Stream) -> Result<(), String> {
    stream
        .socket()
        .set_write_timeout(Some(std::time::Duration::from_secs(1)))
        .map_err(|e| format!("set_write_timeout failed: {e}"))?;
    stream
        .socket()
        .set_read_timeout(Some(READ_POLL_TIMEOUT))
        .map_err(|e| format!("set_read_timeout failed: {e}"))
}

/// Connect a plain TCP socket to `addr`, trying each resolved address one
/// at a time (IPv4 first) with a short per-attempt timeout and an overall
/// budget. Sequential, not parallel: a burst of near-simultaneous
/// connections trips a multi-mirror server's clone protection and gets
/// the session killed; a single dead address costs at most `ATTEMPT_TIMEOUT`.
pub(super) fn tcp_connect(addr: &str) -> Result<TcpStream, String> {
    let addrs = resolve_addrs_v4_first(addr)?;
    if addrs.is_empty() {
        return Err("connect failed: no addresses resolved".into());
    }
    let deadline = std::time::Instant::now() + CONNECT_TIMEOUT;
    let mut last_err = String::from("connect failed: no addresses resolved");
    for a in addrs {
        match connect_address(a, deadline) {
            Ok(s) => return Ok(s),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod deadline_tests {
    use super::*;
    #[test]
    fn stalled_handshake_obeys_the_overall_connection_deadline() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_silent_peer, _) = listener.accept().unwrap();
        let start = Instant::now();
        assert!(
            tls_handshake(client, "localhost", true, start + Duration::from_millis(30)).is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
