//! TLS to a database server.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;

use querion_db_protocol::{ClientCertificate, Error, FilePath, Server, TlsMode};
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, ring};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use zeroize::Zeroizing;

/// The mode of a connection: its own, else the default of its host.
pub(crate) fn mode(server: &Server, is_loopback: bool) -> TlsMode {
    if server.host.starts_with('/') {
        return TlsMode::Off;
    }
    // Docker's own ends carry the traffic, unless they cross a network
    // in clear.
    let local = is_loopback || server.docker.as_ref().is_some_and(|docker| !docker.network);
    match server.tls {
        Some(mode) => mode,
        None if local && server.ca.is_none() => TlsMode::Prefer,
        None => TlsMode::Verify,
    }
}

pub(crate) fn config(server: &Server, mode: TlsMode) -> Result<ClientConfig, Error> {
    let provider = Arc::new(ring::default_provider());
    let builder = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|err| Error::new(format!("TLS: {err}")))?;
    let verifier: Arc<dyn ServerCertVerifier> = if mode == TlsMode::Verify {
        let (roots, _) = roots(server.ca.as_ref())?;
        WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|err| Error::new(format!("TLS: {err}")))?
    } else {
        Arc::new(Unchecked(provider))
    };
    let builder = builder
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    match &server.client {
        None => Ok(builder.with_no_client_auth()),
        Some(ClientCertificate { cert, key }) => {
            let certs = certificates(&cert.0)?;
            let private = private_key(&key.0)?;
            builder
                .with_client_auth_cert(certs, private)
                .map_err(|err| Error::new(format!("{}: {err}", key.0.display())))
        }
    }
}

/// The certificates a server's is checked by: those of `ca`, else the
/// system's that can be used.
pub(crate) fn roots(
    ca: Option<&FilePath>,
) -> Result<(RootCertStore, Vec<CertificateDer<'static>>), Error> {
    let mut roots = RootCertStore::empty();
    let mut kept = Vec::new();
    if let Some(FilePath(path)) = ca {
        for cert in certificates(path)? {
            roots
                .add(cert.clone())
                .map_err(|err| Error::new(format!("{}: {err}", path.display())))?;
            kept.push(cert);
        }
        return Ok((roots, kept));
    }
    let loaded = rustls_native_certs::load_native_certs();
    for cert in loaded.certs {
        if roots.add(cert.clone()).is_ok() {
            kept.push(cert);
        }
    }
    if roots.is_empty() {
        let why = loaded
            .errors
            .first()
            .map_or_default(|err| format!(": {err}"));
        return Err(Error::new(format!(
            "the system has no certificates to check the server's by{why}"
        )));
    }
    Ok((roots, kept))
}

fn read(path: &Path) -> Result<(Vec<u8>, fs::Metadata), Error> {
    let failed = |err: io::Error| Error::new(format!("{}: {err}", path.display()));
    let meta = fs::metadata(path).map_err(failed)?;
    // Reading a pipe would wait for its writer.
    if !meta.is_file() {
        return Err(Error::new(format!("{}: not a file", path.display())));
    }
    Ok((fs::read(path).map_err(failed)?, meta))
}

fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>, Error> {
    let (text, _) = read(path)?;
    certificates_in(&text, path)
}

fn certificates_in(text: &[u8], path: &Path) -> Result<Vec<CertificateDer<'static>>, Error> {
    let certs: Result<Vec<_>, pem::Error> = CertificateDer::pem_slice_iter(text).collect();
    match certs {
        Ok(certs) if certs.is_empty() => Err(Error::new(format!(
            "{}: no certificate in it",
            path.display()
        ))),
        Ok(certs) => Ok(certs),
        Err(err) => Err(Error::new(format!("{}: {err}", path.display()))),
    }
}

/// The key by libpq's rule: not readable by others, and by a group only
/// when root owns it.
fn private_key(path: &Path) -> Result<PrivateKeyDer<'static>, Error> {
    let text = key_text(path)?;
    key_in(&text, path)
}

fn key_text(path: &Path) -> Result<Zeroizing<Vec<u8>>, Error> {
    let (text, meta) = read(path)?;
    let text = Zeroizing::new(text);
    let open = if meta.uid() == 0 { 0o037 } else { 0o077 };
    if meta.mode() & open != 0 {
        return Err(Error::new(format!(
            "{}: group or others have access to it; chmod 600 it",
            path.display()
        )));
    }
    Ok(text)
}

fn key_in(text: &[u8], path: &Path) -> Result<PrivateKeyDer<'static>, Error> {
    PrivateKeyDer::from_pem_slice(text).map_err(|err| {
        Error::new(match err {
            pem::Error::NoItemsFound => format!("{}: no private key in it", path.display()),
            err => format!("{}: {err}", path.display()),
        })
    })
}

/// A client's certificate and key as PEM, checked as `config` checks
/// them, for a driver that reads them itself.
pub(crate) fn client_pem(
    client: &ClientCertificate,
) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), Error> {
    let (cert, _) = read(&client.cert.0)?;
    certificates_in(&cert, &client.cert.0)?;
    let key = key_text(&client.key.0)?;
    key_in(&key, &client.key.0)?;
    Ok((cert, key))
}

/// Takes any certificate; the server still has to hold its key.
#[derive(Debug)]
struct Unchecked(Arc<CryptoProvider>);

impl ServerCertVerifier for Unchecked {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = &self.0.signature_verification_algorithms;
        rustls::crypto::verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(host: &str, tls: Option<TlsMode>, ca: bool) -> Server {
        Server {
            name: "a".to_owned(),
            host: host.to_owned(),
            port: 5432,
            user: "me".to_owned(),
            database: None,
            tls,
            ca: ca.then(|| FilePath("/ca".into())),
            client: None,
            keyring: false,
            tunnel: None,
            docker: None,
        }
    }

    #[test]
    fn the_default_mode_is_verify_but_for_this_machine() {
        let mode = |host, loopback, tls, ca| mode(&server(host, tls, ca), loopback);
        assert_eq!(mode("db", false, None, false), TlsMode::Verify);
        assert_eq!(mode("::1", true, None, false), TlsMode::Prefer);
        assert_eq!(mode("::1", true, None, true), TlsMode::Verify);
        assert_eq!(mode("/run", true, None, false), TlsMode::Off);
        for tls in [TlsMode::Off, TlsMode::Prefer, TlsMode::Require] {
            assert_eq!(mode("db", false, Some(tls), false), tls);
            assert_eq!(mode("::1", true, Some(tls), false), tls);
        }
        let socket = mode("/run", true, Some(TlsMode::Prefer), false);
        assert_eq!(socket, TlsMode::Off);
    }
}
