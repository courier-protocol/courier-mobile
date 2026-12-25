use crate::server::SimServer;
use axum::http::{header, StatusCode};
use axum::routing::any;
use axum::Router;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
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
}

/// An HTTPS server on the loopback interface with a certificate of a test CA. It ends when the
/// object is released.
#[derive(uniffi::Object)]
pub struct TlsServer {
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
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
    } else {
        let (cert, key) = (cert.pem(), key.serialize_pem());
        courier_net::server::tls_config(cert.as_bytes(), key.as_bytes()).expect("configuration")
    };
    (config, ca_der)
}

#[uniffi::export]
impl TlsServer {
    /// `certificate_name` is the name in the certificate. Another name than the one of the
    /// request tests the check of the client.
    #[uniffi::constructor]
    pub fn new(server: Arc<SimServer>, certificate_name: String, mode: ServerMode) -> Arc<Self> {
        let app = match mode {
            ServerMode::Courier | ServerMode::Tls12 => courier_net::server::router(server),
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
        let mut r = self.runtime.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(r) = r.take() {
            // Does not wait, so an object can be released in an asynchronous context.
            r.shutdown_background();
        }
    }
}
