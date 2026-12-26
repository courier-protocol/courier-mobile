use crate::server::SimServer;
use axum::http::{header, StatusCode};
use axum::routing::any;
use axum::Router;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// What the HTTPS server does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ServerMode {
    /// A Courier server with the front end of `courier-net`: TLS 1.3, HTTP/1.1 and HTTP/2.
    Courier,
    /// Every answer is a redirect to another host.
    Redirect,
    /// Every answer has a CBOR type and a body of 1 MiB.
    LargeBody,
    /// A Courier server that supports only TLS 1.2.
    Tls12,
    /// A valid answer with 4000 bytes, in TLS records with one byte each. It has about 90 KiB on
    /// the wire.
    SmallRecords,
    /// Interim responses without an end.
    EndlessInterim,
    /// The TLS handshake has about 180 KiB of certificates.
    LargeHandshake,
}

/// An HTTPS server on the loopback interface with a certificate of a test CA. It ends when the
/// object is released.
#[derive(uniffi::Object)]
pub struct TlsServer {
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
    ended: Arc<AtomicBool>,
    port: u16,
    ca: Vec<u8>,
}

fn tls(name: &str, mode: ServerMode) -> (rustls::ServerConfig, Vec<u8>) {
    let mut ca = rcgen::CertificateParams::new(Vec::new()).expect("parameters");
    ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    ca.distinguished_name
        .push(rcgen::DnType::CommonName, "courier-mobile test CA");
    let ca_key = rcgen::KeyPair::generate().expect("key");
    let ca_der = ca.self_signed(&ca_key).expect("certificate").der().to_vec();
    let issuer = rcgen::Issuer::new(ca, ca_key);
    let key = rcgen::KeyPair::generate().expect("key");
    let mut leaf = rcgen::CertificateParams::new(vec![name.to_string()]).expect("a valid name");
    // The systems of Apple accept a server certificate only with this usage and for at most 825
    // days.
    leaf.extended_key_usages
        .push(rcgen::ExtendedKeyUsagePurpose::ServerAuth);
    let now = std::time::SystemTime::now();
    let day = std::time::Duration::from_secs(86_400);
    leaf.not_before = (now - day).into();
    leaf.not_after = (now + 90 * day).into();
    let cert = leaf.signed_by(&key, &issuer).expect("certificate");
    let config = if mode == ServerMode::Tls12 {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let key = rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).expect("key");
        rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS12])
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .expect("certificate")
    } else if mode == ServerMode::LargeHandshake {
        // The client reads the whole chain before it checks the first certificate.
        let mut large = rcgen::CertificateParams::new(Vec::new()).expect("parameters");
        let text = "x".repeat(60_000);
        large
            .distinguished_name
            .push(rcgen::DnType::CommonName, text);
        let large = large.self_signed(&key).expect("certificate").der().clone();
        let chain = vec![cert.der().clone(), large.clone(), large.clone(), large];
        let key = rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).expect("key");
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .expect("certificate")
    } else {
        let (cert, key) = (cert.pem(), key.serialize_pem());
        courier_net::server::tls_config(cert.as_bytes(), key.as_bytes()).expect("configuration")
    };
    (config, ca_der)
}

/// The answers that no HTTP server gives. Ends when the client closes the connection.
fn hostile_answer(tcp: TcpStream, config: Arc<rustls::ServerConfig>, mode: ServerMode) {
    let run = || -> std::io::Result<()> {
        tcp.set_nonblocking(false)?;
        let tls = rustls::ServerConnection::new(config).map_err(std::io::Error::other)?;
        let mut s = rustls::StreamOwned::new(tls, tcp);
        let _ = s.read(&mut [0; 4096])?;
        if mode == ServerMode::SmallRecords {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/cbor\r\n\
                        Content-Length: 4000\r\n\r\n";
            for b in head.bytes().chain(std::iter::repeat_n(0, 4000)) {
                s.write_all(&[b])?;
                s.flush()?;
            }
        }
        if mode == ServerMode::EndlessInterim {
            loop {
                s.write_all(&b"HTTP/1.1 103 Early Hints\r\n\r\n".repeat(100))?;
            }
        }
        // Waits for the end of the client.
        s.read(&mut [0; 1]).map(|_| ())
    };
    let _ = run();
}

#[uniffi::export]
impl TlsServer {
    /// `certificate_name` is the name in the certificate. Another name than the one of the
    /// request tests the check of the client.
    #[uniffi::constructor]
    pub fn new(server: Arc<SimServer>, certificate_name: String, mode: ServerMode) -> Arc<Self> {
        let app = match mode {
            ServerMode::Courier | ServerMode::Tls12 => courier_net::server::router(server),
            ServerMode::SmallRecords | ServerMode::EndlessInterim | ServerMode::LargeHandshake => {
                Router::new()
            }
            ServerMode::Redirect => {
                let to = [(header::LOCATION, "https://other.example.com/")];
                Router::new().fallback(any(move || async move { (StatusCode::FOUND, to) }))
            }
            ServerMode::LargeBody => {
                let ty = [(header::CONTENT_TYPE, "application/cbor")];
                Router::new().fallback(any(move || async move { (ty, vec![0u8; 1 << 20]) }))
            }
        };
        let (config, ca) = tls(&certificate_name, mode);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a free port");
        let port = listener.local_addr().expect("an address").port();
        listener.set_nonblocking(true).expect("a socket option");
        let ended = Arc::new(AtomicBool::new(false));
        if matches!(
            mode,
            ServerMode::SmallRecords | ServerMode::EndlessInterim | ServerMode::LargeHandshake
        ) {
            let (config, end) = (Arc::new(config), ended.clone());
            std::thread::spawn(move || {
                while !end.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((tcp, _)) => {
                            let config = config.clone();
                            std::thread::spawn(move || hostile_answer(tcp, config, mode));
                        }
                        Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
                    }
                }
            });
            return Arc::new(TlsServer {
                runtime: Mutex::new(None),
                ended,
                port,
                ca,
            });
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.spawn(async move {
            let config = axum_server::tls_rustls::RustlsConfig::from_config(Arc::new(config));
            let app = app.into_make_service_with_connect_info::<SocketAddr>();
            let server = axum_server::from_tcp_rustls(listener, config).expect("a listener");
            let _ = server.serve(app).await;
        });
        Arc::new(TlsServer {
            runtime: Mutex::new(Some(runtime)),
            ended,
            port,
            ca,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The certificate of the test CA in DER form.
    pub fn ca_certificate(&self) -> Vec<u8> {
        self.ca.clone()
    }
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Relaxed);
        let mut r = self.runtime.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(r) = r.take() {
            // Does not wait, so an object can be released in an asynchronous context.
            r.shutdown_background();
        }
    }
}
