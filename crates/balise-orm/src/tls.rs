//! TLS to PostgreSQL, as libpq reads it from the URL: `sslmode`, from `disable` to
//! `verify-full`, `prefer` by default, and `sslrootcert`, the authority of a private
//! database. The certificate is verified against the roots of Mozilla, built in, or that
//! file's. rustls makes the handshake; the driver only sees a stream.

/// How the connection uses TLS: `sslmode` in the URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// In clear.
    Disable,
    /// TLS when the server offers it, its certificate not verified.
    Prefer,
    /// TLS always, its certificate not verified.
    Require,
    /// TLS always, a certificate signed by a trusted authority, for any name.
    VerifyCa,
    /// TLS always, a certificate signed by a trusted authority, for the URL's host.
    VerifyFull,
}

/// The TLS of a URL, and the URL as the driver reads it: without `sslrootcert`, and with the
/// `sslmode` it knows, `require` for the modes that verify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tls {
    pub mode: Mode,
    /// The PEM file of the authorities trusted instead of Mozilla's.
    pub root: Option<String>,
    pub url: String,
}

/// Reads the TLS parameters of a PostgreSQL URL; an unknown `sslmode` is an error.
pub fn of(url: &str) -> Result<Tls, String> {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let mut mode = Mode::Prefer;
    let mut root = None;
    let mut kept: Vec<&str> = Vec::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "sslmode" => {
                mode = match value {
                    "disable" => Mode::Disable,
                    "prefer" => Mode::Prefer,
                    "require" => Mode::Require,
                    "verify-ca" => Mode::VerifyCa,
                    "verify-full" => Mode::VerifyFull,
                    other => return Err(format!("`sslmode={other}` is not a mode")),
                }
            }
            "sslrootcert" => root = Some(decoded(value)),
            _ => kept.push(pair),
        }
    }
    kept.push(match mode {
        Mode::Disable => "sslmode=disable",
        Mode::Prefer => "sslmode=prefer",
        Mode::Require | Mode::VerifyCa | Mode::VerifyFull => "sslmode=require",
    });
    Ok(Tls {
        mode,
        root,
        url: format!("{base}?{}", kept.join("&")),
    })
}

/// A value of the URL's query, its `%XX` decoded: `%2Fetc%2Fca.pem`.
fn decoded(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(feature = "postgres")]
pub use connector::{Connector, Refused, refused};

#[cfg(feature = "postgres")]
mod connector {
    use std::future::Future;
    use std::io;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::{Context, Poll};

    use rustls::client::WebPkiServerVerifier;
    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::crypto::WebPkiSupportedAlgorithms;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore};
    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
    use tokio_postgres::Socket;
    use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};

    use super::{Mode, Tls};

    /// What makes the TLS of each connection: the configuration of rustls for the URL's mode.
    #[derive(Clone)]
    pub struct Connector(Arc<ClientConfig>);

    impl Connector {
        /// The connector of `tls`; an error when its `sslrootcert` cannot be read.
        pub fn new(tls: &Tls) -> Result<Connector, String> {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let mut roots = RootCertStore::empty();
            match &tls.root {
                Some(path) => {
                    let certificates = CertificateDer::pem_file_iter(path)
                        .and_then(|certificates| certificates.collect::<Result<Vec<_>, _>>())
                        .map_err(|error| format!("`{path}`: {error}"))?;
                    if certificates.is_empty() {
                        return Err(format!("`{path}` holds no certificate"));
                    }
                    for certificate in certificates {
                        roots
                            .add(certificate)
                            .map_err(|error| format!("`{path}`: {error}"))?;
                    }
                }
                None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
            }
            let algorithms = provider.signature_verification_algorithms;
            let webpki =
                WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
                    .build()
                    .map_err(|error| error.to_string())?;
            let verifier: Arc<dyn ServerCertVerifier> = match tls.mode {
                Mode::VerifyFull => webpki,
                Mode::VerifyCa => Arc::new(AnyName(webpki)),
                Mode::Disable | Mode::Prefer | Mode::Require => Arc::new(Unverified(algorithms)),
            };
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|error| error.to_string())?
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_no_client_auth();
            Ok(Connector(Arc::new(config)))
        }
    }

    impl MakeTlsConnect<Socket> for Connector {
        type Stream = Stream;
        type TlsConnect = Handshake;
        type Error = io::Error;

        fn make_tls_connect(&mut self, domain: &str) -> io::Result<Handshake> {
            let name = ServerName::try_from(domain.to_string())
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
            Ok(Handshake {
                config: self.0.clone(),
                name,
            })
        }
    }

    pub struct Handshake {
        config: Arc<ClientConfig>,
        name: ServerName<'static>,
    }

    impl TlsConnect<Socket> for Handshake {
        type Stream = Stream;
        type Error = io::Error;
        type Future = Pin<Box<dyn Future<Output = io::Result<Stream>> + Send>>;

        fn connect(self, socket: Socket) -> Self::Future {
            Box::pin(async move {
                let connector = tokio_rustls::TlsConnector::from(self.config);
                connector.connect(self.name, socket).await.map(Stream)
            })
        }
    }

    /// A connection in TLS.
    pub struct Stream(tokio_rustls::client::TlsStream<Socket>);

    impl TlsStream for Stream {
        fn channel_binding(&self) -> ChannelBinding {
            ChannelBinding::none()
        }
    }

    impl AsyncRead for Stream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for Stream {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Pin::new(&mut self.0).poll_write(cx, buf)
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_flush(cx)
        }

        fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.0).poll_shutdown(cx)
        }
    }

    /// `verify-ca`: the authority is checked, not the name.
    #[derive(Debug)]
    struct AnyName(Arc<WebPkiServerVerifier>);

    impl ServerCertVerifier for AnyName {
        fn verify_server_cert(
            &self,
            end_entity: &CertificateDer<'_>,
            intermediates: &[CertificateDer<'_>],
            server_name: &ServerName<'_>,
            ocsp_response: &[u8],
            now: UnixTime,
        ) -> Result<ServerCertVerified, rustls::Error> {
            match self.0.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            ) {
                Err(rustls::Error::InvalidCertificate(
                    CertificateError::NotValidForName
                    | CertificateError::NotValidForNameContext { .. },
                )) => Ok(ServerCertVerified::assertion()),
                verified => verified,
            }
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            self.0.verify_tls12_signature(message, cert, dss)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            self.0.verify_tls13_signature(message, cert, dss)
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.0.supported_verify_schemes()
        }
    }

    /// `prefer` and `require`: encrypted, whoever the server is, as libpq does. The handshake
    /// is still checked against the certificate it presents.
    #[derive(Debug)]
    struct Unverified(WebPkiSupportedAlgorithms);

    impl ServerCertVerifier for Unverified {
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
            rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.0.supported_schemes()
        }
    }

    /// Why TLS refused a connection, when it did: not worth trying again.
    pub enum Refused {
        /// The certificate is not trusted, or not the host's.
        Certificate(String),
        /// The server does not speak TLS, which the URL requires.
        NoTls,
    }

    /// Whether `error`, from the driver's connection, is a refusal of TLS.
    pub fn refused(error: &tokio_postgres::Error) -> Option<Refused> {
        let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
        while let Some(error) = source {
            if error.to_string() == "server does not support TLS" {
                return Some(Refused::NoTls);
            }
            let inner = error
                .downcast_ref::<io::Error>()
                .and_then(|io| io.get_ref())
                .map(|inner| inner as &(dyn std::error::Error + 'static))
                .unwrap_or(error);
            if let Some(rustls::Error::InvalidCertificate(certificate)) =
                inner.downcast_ref::<rustls::Error>()
            {
                // rustls names this one only by its variant.
                let cause = match certificate {
                    CertificateError::UnknownIssuer => {
                        "it is signed by an authority the app does not trust".to_string()
                    }
                    other => other.to_string(),
                };
                return Some(Refused::Certificate(cause));
            }
            source = error.source();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_url_says_how_tls_is_used() {
        let tls = of("postgres://u:p@db:5432/shop").unwrap();
        assert_eq!(tls.mode, Mode::Prefer);
        assert_eq!(tls.url, "postgres://u:p@db:5432/shop?sslmode=prefer");
        let tls = of(
            "postgres://u:p@db/shop?application_name=shop&sslmode=verify-full&sslrootcert=%2Fetc%2Fca.pem",
        )
        .unwrap();
        assert_eq!(tls.mode, Mode::VerifyFull);
        assert_eq!(tls.root.as_deref(), Some("/etc/ca.pem"));
        assert_eq!(
            tls.url,
            "postgres://u:p@db/shop?application_name=shop&sslmode=require"
        );
        assert_eq!(
            of("postgres://db/shop?sslmode=disable").unwrap().mode,
            Mode::Disable
        );
        assert_eq!(
            of("postgres://db/shop?sslmode=allow").unwrap_err(),
            "`sslmode=allow` is not a mode"
        );
    }

    /// On the PostgreSQL of `BALISE_TEST_POSTGRES`, started with TLS by `just test-postgres`
    /// (the image's own certificate, self-signed): each mode, and the certificate trusted
    /// through `sslrootcert`. A server without TLS checks that a required one is refused.
    #[cfg(feature = "postgres")]
    #[tokio::test]
    async fn each_mode_connects_or_refuses_as_libpq_does() {
        use crate::database::{Address, Connection};
        use crate::schema::Engine;
        use balise_core::error_codes::{DB0044, DB0045, DB0046};

        let Ok(server) = std::env::var("BALISE_TEST_POSTGRES") else {
            eprintln!("PostgreSQL skipped: set BALISE_TEST_POSTGRES, or run `just test-postgres`");
            return;
        };
        let with = |query: &str| {
            let sep = if server.contains('?') { '&' } else { '?' };
            Address::Postgres(format!("{server}{sep}{query}"))
        };
        let encrypted = async |address: &Address| {
            let db = Connection::open(address, Engine::Postgres).await?;
            let rows = db
                .rows("SELECT ssl::text FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
                .await
                .unwrap();
            Ok::<_, balise_core::event::Event>(rows[0][0].as_deref() == Some("true"))
        };
        let clear = Connection::open(&with("sslmode=disable"), Engine::Postgres)
            .await
            .unwrap();
        let ssl = clear.rows("SHOW ssl").await.unwrap();
        assert!(!encrypted(&with("sslmode=disable")).await.unwrap());
        if ssl[0][0].as_deref() != Some("on") {
            assert!(!encrypted(&with("sslmode=prefer")).await.unwrap());
            let error = encrypted(&with("sslmode=require")).await.unwrap_err();
            assert_eq!(error.code, Some(DB0045));
            eprintln!("TLS skipped: the server has `ssl = off`; `just test-postgres` turns it on");
            return;
        }
        // Encrypted by default, whoever answers.
        assert!(encrypted(&Address::Postgres(server.clone())).await.unwrap());
        assert!(encrypted(&with("sslmode=require")).await.unwrap());
        // Its certificate is signed by no authority of Mozilla's.
        let error = encrypted(&with("sslmode=verify-full")).await.unwrap_err();
        assert_eq!(error.code, Some(DB0044), "{}", error.message);
        assert!(
            error
                .message
                .ends_with("is not trusted: it is signed by an authority the app does not trust"),
            "{}",
            error.message
        );
        // Trusted through `sslrootcert`: for any name with `verify-ca`.
        let file = clear
            .rows("SELECT pg_read_file(current_setting('ssl_cert_file'))")
            .await
            .unwrap();
        let root = std::env::temp_dir().join("balise-orm-tests-ca.pem");
        std::fs::write(&root, file[0][0].as_deref().unwrap()).unwrap();
        let trusted = format!("sslmode=verify-ca&sslrootcert={}", root.display());
        assert!(encrypted(&with(&trusted)).await.unwrap());
        let missing = "sslmode=verify-ca&sslrootcert=/nowhere/ca.pem";
        let error = encrypted(&with(missing)).await.unwrap_err();
        assert_eq!(error.code, Some(DB0046), "{}", error.message);
    }
}
