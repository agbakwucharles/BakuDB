//! TLS settings for the drivers that take a rustls configuration.

use crate::{
    config::{TlsConfig, TlsMode, expand_home},
    error::{Error, Kind, Result},
};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
    crypto::{CryptoProvider, aws_lc_rs},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
};
use std::sync::Arc;

fn err(m: impl Into<String>) -> Error {
    Error::new(Kind::Tls, m)
}

/// Some drivers look up a process-wide provider.
pub fn install_provider() {
    let _ = aws_lc_rs::default_provider().install_default();
}

pub fn read(path: &str) -> Result<Vec<u8>> {
    let p = expand_home(path);
    std::fs::read(&p).map_err(|e| err(format!("Could not read {}: {e}", p.display())))
}

pub fn certificates(path: &str) -> Result<Vec<CertificateDer<'static>>> {
    let list: Vec<_> = CertificateDer::pem_slice_iter(&read(path)?).collect::<Result<_, _>>().map_err(|e| err(format!("{path}: {e}")))?;
    if list.is_empty() { Err(err(format!("{path} contains no certificate in PEM format."))) } else { Ok(list) }
}

pub fn client_config(c: &TlsConfig) -> Result<ClientConfig> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let base: Arc<dyn ServerCertVerifier> = match (&c.ca_file, c.mode) {
        (_, TlsMode::Require | TlsMode::Prefer | TlsMode::Disable) => Arc::new(Lenient { inner: None, provider: provider.clone() }),
        // A given certificate authority replaces the system's list instead of extending it.
        (Some(ca), mode) => {
            let mut roots = RootCertStore::empty();
            for cert in certificates(ca)? {
                roots.add(cert).map_err(|e| err(format!("{ca}: {e}")))?;
            }
            let v =
                WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build().map_err(|e| err(e.to_string()))?;
            if mode == TlsMode::VerifyCa { Arc::new(Lenient { inner: Some(v), provider: provider.clone() }) } else { v }
        }
        (None, mode) => {
            let v = Arc::new(rustls_platform_verifier::Verifier::new(provider.clone()).map_err(|e| err(e.to_string()))?);
            if mode == TlsMode::VerifyCa { Arc::new(Lenient { inner: Some(v), provider: provider.clone() }) } else { v }
        }
    };
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| err(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(base);
    match (&c.cert_file, &c.key_file) {
        (Some(cert), Some(key)) => {
            let pem = zeroize::Zeroizing::new(read(key)?);
            if String::from_utf8_lossy(&pem).contains("ENCRYPTED") {
                return Err(err("The client key is encrypted. BakuDB needs an unencrypted PEM key.")
                    .hint("Decrypt it with: openssl pkey -in client.key -out client-plain.key"));
            }
            let key = PrivateKeyDer::from_pem_slice(&pem).map_err(|e| err(format!("{key}: {e}")))?;
            builder.with_client_auth_cert(certificates(cert)?, key).map_err(|e| err(e.to_string()))
        }
        _ => Ok(builder.with_no_client_auth()),
    }
}

/// Accepts any certificate, or with `inner`, any host name on a trusted certificate.
#[derive(Debug)]
struct Lenient {
    inner: Option<Arc<dyn ServerCertVerifier>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Lenient {
    fn verify_server_cert(
        &self,
        end: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        match &self.inner {
            None => Ok(ServerCertVerified::assertion()),
            Some(v) => match v.verify_server_cert(end, chain, name, ocsp, now) {
                Err(TlsError::InvalidCertificate(CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. })) => {
                    Ok(ServerCertVerified::assertion())
                }
                other => other,
            },
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

pub fn server_name(host: &str) -> Result<ServerName<'static>> {
    ServerName::try_from(host.to_string()).map_err(|_| err(format!("“{host}” cannot be used as a TLS server name.")))
}

/// Explains the usual certificate problems.
pub fn explain(message: &str) -> Error {
    let lower = message.to_lowercase();
    let e = err(format!("The secure connection failed: {message}"));
    if ["unknownissuer", "unknown issuer", "not trusted", "self-signed", "self signed", "certificate chain", "root"]
        .iter()
        .any(|m| lower.contains(m))
    {
        e.hint("The server's certificate is not signed by an authority this computer trusts. If your provider offers a CA certificate, choose that file under TLS.")
    } else if lower.contains("not valid for name") || lower.contains("notvalidforname") || lower.contains("hostname") {
        e.hint("The certificate was issued for another host name. Connect with the name in the certificate.")
    } else {
        e
    }
}
