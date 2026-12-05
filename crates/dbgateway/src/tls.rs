//! TLS server configuration (rustls, ring provider).

use crate::config::Tls;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use std::sync::Arc;

/// ring is used rather than aws-lc-rs so that Windows and macOS universal
/// builds need no extra native toolchain (CMake/NASM).
#[allow(deprecated)]
pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let certs: Result<Vec<_>, _> = CertificateDer::pem_file_iter(path)
        .map_err(|e| format!("cannot read certificate file {}: {}", path, e))?
        .collect();
    let certs = certs.map_err(|e| format!("invalid certificate in {}: {}", path, e))?;
    if certs.is_empty() {
        return Err(format!("no certificate found in {}", path));
    }
    Ok(certs)
}

pub fn load_key(path: &str) -> Result<PrivateKeyDer<'static>, String> {
    PrivateKeyDer::from_pem_file(path).map_err(|e| format!("cannot read private key {}: {}", path, e))
}

pub fn server_config(t: &Tls) -> Result<Option<Arc<ServerConfig>>, String> {
    let (cert, key) = match (&t.cert, &t.key) {
        (Some(c), Some(k)) => (c, k),
        _ => return Ok(None),
    };
    let versions: &[&'static rustls::SupportedProtocolVersion] = match t.min_version.as_deref() {
        Some("1.3") => &[&rustls::version::TLS13],
        _ => &[&rustls::version::TLS13, &rustls::version::TLS12],
    };
    let builder = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(versions)
        .map_err(|e| format!("TLS configuration: {}", e))?;
    let builder = match &t.client_ca {
        Some(ca) => {
            let mut roots = RootCertStore::empty();
            for c in load_certs(ca)? {
                roots.add(c).map_err(|e| format!("invalid client CA certificate: {}", e))?;
            }
            let v = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider())
                .build()
                .map_err(|e| format!("client certificate verifier: {}", e))?;
            builder.with_client_cert_verifier(v)
        }
        None => builder.with_no_client_auth(),
    };
    let cfg = builder
        .with_single_cert(load_certs(cert)?, load_key(key)?)
        .map_err(|e| format!("TLS certificate/key: {}", e))?;
    Ok(Some(Arc::new(cfg)))
}
