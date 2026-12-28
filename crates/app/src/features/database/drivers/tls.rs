//! Who a server is. A certificate is looked at with the authorities of this
//! system and the ones of the user's file; a server that isn't who it says
//! gets no password.
//!
//! One crate of cryptography is in the program, `ring`. MySQL's driver asks
//! `rustls` for "the usual one", which panics if a second one ever comes with
//! another dependency and nobody chose: [`install`] chooses.

use gentle_core::db::model::{DbProblem, Tls};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

/// Before any connection. Where another one was chosen it stays.
pub(super) fn install() {
    let _ = ring::default_provider().install_default();
}

/// The authorities of the system and of the file: only the ones that can be
/// used, for one that isn't well written is no reason to stop.
fn authorities(file: Option<&str>) -> Result<Vec<CertificateDer<'static>>, DbProblem> {
    let mut all = Vec::new();
    if let Some(file) = file.filter(|file| !file.is_empty()) {
        let wrong = |why: String| DbProblem::Tls(format!("the file of authorities: {why}"));
        let bytes = fs::read(file).map_err(|error| wrong(error.to_string()))?;
        all.extend(CertificateDer::pem_slice_iter(&bytes).flatten());
        if all.is_empty() {
            all.push(CertificateDer::from(bytes));
        }
        all.retain(good);
        if all.is_empty() {
            return Err(wrong("there is no certificate in it".into()));
        }
    }
    let system = rustls_native_certs::load_native_certs().certs;
    all.extend(system.into_iter().filter(good));
    if all.is_empty() {
        return Err(DbProblem::Tls("this system has no authorities".into()));
    }
    Ok(all)
}

fn good(one: &CertificateDer<'static>) -> bool {
    RootCertStore::empty().add(one.clone()).is_ok()
}

/// How a connection is made, for the drivers that take it whole.
pub(super) fn config(tls: Tls, file: Option<&str>) -> Result<ClientConfig, DbProblem> {
    let provider = Arc::new(ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|error| DbProblem::Tls(error.to_string()))?;
    if tls != Tls::Verify {
        let anyone = Arc::new(Anyone(provider));
        return Ok(builder
            .dangerous()
            .with_custom_certificate_verifier(anyone)
            .with_no_client_auth());
    }
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(authorities(file)?);
    Ok(builder.with_root_certificates(roots).with_no_client_auth())
}

/// The authorities in a file, for the drivers that only take one. Nothing
/// secret is in it; it goes away with this.
pub(super) struct Bundle(PathBuf);

impl Bundle {
    pub(super) fn new(file: Option<&str>) -> Result<Self, DbProblem> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let mut text = String::new();
        for one in authorities(file)? {
            let body = STANDARD.encode(&one);
            text.push_str("-----BEGIN CERTIFICATE-----\n");
            for from in (0..body.len()).step_by(64) {
                text.push_str(&body[from..body.len().min(from + 64)]);
                text.push('\n');
            }
            text.push_str("-----END CERTIFICATE-----\n");
        }
        let wrong = |error: std::io::Error| DbProblem::Tls(error.to_string());
        loop {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("gentle-shell-gpui-ca-{}-{next}.pem", std::process::id());
            let path = std::env::temp_dir().join(name);
            let mut options = fs::File::options();
            // A new one, that nobody else had there nor can write.
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = match options.open(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                file => file.map_err(wrong)?,
            };
            let bundle = Self(path);
            file.write_all(text.as_bytes()).map_err(wrong)?;
            return Ok(bundle);
        }
    }

    pub(super) fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// The error of TLS that there is in the reasons of another one, said.
pub(super) fn why(error: &(dyn std::error::Error + 'static)) -> Option<String> {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(found) = error.downcast_ref::<Error>() {
            return Some(found.to_string());
        }
        // An error of input and output keeps its reason apart.
        if let Some(io) = error.downcast_ref::<std::io::Error>()
            && let Some(inside) = io.get_ref()
            && let Some(found) = inside.downcast_ref::<Error>()
        {
            return Some(found.to_string());
        }
        next = error.source();
    }
    None
}

/// Takes whoever answers: only what [`Tls::Require`] says.
#[derive(Debug)]
struct Anyone(Arc<CryptoProvider>);

impl ServerCertVerifier for Anyone {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        one: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let known = &self.0.signature_verification_algorithms;
        verify_tls12_signature(message, one, signed, known)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        one: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let known = &self.0.signature_verification_algorithms;
        verify_tls13_signature(message, one, signed, known)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_isnt_of_authorities_is_said() {
        let path = std::env::temp_dir().join(format!("gsg-database-ca-{}", std::process::id()));
        fs::write(&path, "nothing").unwrap();
        let file = path.to_str().unwrap();
        assert!(matches!(
            config(Tls::Verify, Some(file)),
            Err(DbProblem::Tls(_))
        ));
        assert!(matches!(Bundle::new(Some(file)), Err(DbProblem::Tls(_))));
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            config(Tls::Verify, Some(file)),
            Err(DbProblem::Tls(_))
        ));
    }

    #[test]
    fn the_authorities_of_the_system_are_in_a_file_while_it_is_needed() {
        let bundle = Bundle::new(None).unwrap();
        let path = bundle.path().clone();
        let text = fs::read(&path).unwrap();
        assert!(CertificateDer::pem_slice_iter(&text).flatten().count() > 20);
        drop(bundle);
        assert!(!path.exists());
    }

    #[test]
    fn whoever_asks_for_the_usual_cryptography_has_it() {
        install();
        install();
        let _ = ClientConfig::builder();
    }
}
