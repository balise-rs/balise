//! Pinning a call to the SHA-256 fingerprint of a service's public key (SPKI).
//!
//! Only the leaf certificate's `SubjectPublicKeyInfo` DER is hashed and compared against the
//! expected digest; the certificate's name, validity dates and issuer are ignored. rustls still
//! verifies the TLS 1.2/1.3 handshake signature against the leaf certificate so the peer must
//! hold the private key corresponding to the pinned public key.

use std::fmt;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, OtherError, SignatureScheme};

/// Parses `"sha256:<64 hex chars>"` (case-insensitive hex, no colons) into a 32-byte digest.
/// Never echoes `raw` in its error text in case a secret was passed by mistake.
pub(crate) fn parse(raw: &str) -> Result<[u8; 32], &'static str> {
    let Some(hex) = raw.strip_prefix("sha256:") else {
        return Err("it must start with `sha256:`");
    };
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return Err("it must have 64 hexadecimal characters after `sha256:`");
    }
    let mut digest = [0u8; 32];
    for (slot, &[hi, lo]) in digest.iter_mut().zip(bytes.as_chunks::<2>().0) {
        let Some(hi) = hex_nibble(hi) else {
            return Err("it must have 64 hexadecimal characters after `sha256:`");
        };
        let Some(lo) = hex_nibble(lo) else {
            return Err("it must have 64 hexadecimal characters after `sha256:`");
        };
        *slot = (hi << 4) | lo;
    }
    Ok(digest)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Formats a 32-byte SHA-256 digest as `"sha256:<64 lowercase hex chars>"`.
pub(crate) fn format(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for &byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Validates an optional pinned fingerprint against whether the target URL uses TLS.
pub(crate) fn validate(pinned: Option<&str>, tls: bool) -> Result<Option<[u8; 32]>, &'static str> {
    let Some(raw) = pinned else {
        return Ok(None);
    };
    if !tls {
        return Err("pinning requires an `https://` URL");
    }
    parse(raw).map(Some)
}

/// Extracts the full DER-encoded `SubjectPublicKeyInfo` TLV from a DER-encoded X.509
/// `Certificate` (RFC 5280), enforcing strict DER length rules.
pub(crate) fn extract_spki(cert_der: &[u8]) -> Result<&[u8], ()> {
    let cert = read_tlv(cert_der, 0x30)?;
    if !cert.rest.is_empty() {
        return Err(());
    }
    let mut tbs = read_tlv(cert.value, 0x30)?.value;
    // Optional `[0] EXPLICIT Version` (present in v2/v3, absent in v1).
    if tbs.first() == Some(&0xA0) {
        tbs = read_tlv(tbs, 0xA0)?.rest;
    }
    let rest = read_tlv(tbs, 0x02)?.rest; // serialNumber
    let rest = read_tlv(rest, 0x30)?.rest; // signature
    let rest = read_tlv(rest, 0x30)?.rest; // issuer
    let rest = read_tlv(rest, 0x30)?.rest; // validity
    let rest = read_tlv(rest, 0x30)?.rest; // subject
    let spki = read_tlv(rest, 0x30)?; // subjectPublicKeyInfo
    Ok(spki.whole)
}

struct Tlv<'a> {
    whole: &'a [u8],
    value: &'a [u8],
    rest: &'a [u8],
}

/// Reads one strict DER TLV with `expected_tag`.
fn read_tlv(input: &[u8], expected_tag: u8) -> Result<Tlv<'_>, ()> {
    if input.len() < 2 || input[0] != expected_tag {
        return Err(());
    }
    let first = input[1];
    let (len, header_len) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let count = (first & 0x7f) as usize;
        // Reject indefinite length (0x80) and oversized length fields.
        if count == 0 || count > 4 || input.len() < 2 + count {
            return Err(());
        }
        // Reject non-minimal DER length encoding (leading zero byte).
        if input[2] == 0 {
            return Err(());
        }
        let mut len = 0usize;
        for &byte in &input[2..2 + count] {
            len = (len << 8) | (byte as usize);
        }
        // Reject long-form encoding for lengths that fit in short form.
        if len < 0x80 {
            return Err(());
        }
        (len, 2 + count)
    };
    let end = header_len.checked_add(len).ok_or(())?;
    if end > input.len() {
        return Err(());
    }
    Ok(Tlv {
        whole: &input[..end],
        value: &input[header_len..end],
        rest: &input[end..],
    })
}

/// Computes the SHA-256 digest of `bytes` using rustls's ring hash provider.
pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let suite = rustls::crypto::ring::cipher_suite::TLS13_AES_128_GCM_SHA256
        .tls13()
        .expect("TLS13_AES_128_GCM_SHA256 is a TLS 1.3 cipher suite");
    let digest = suite.common.hash_provider.hash(bytes);
    digest
        .as_ref()
        .try_into()
        .expect("SHA-256 output is 32 bytes")
}

/// Extracts the leaf certificate's SPKI DER and returns its SHA-256 digest.
pub(crate) fn spki_fingerprint(cert_der: &[u8]) -> Result<[u8; 32], ()> {
    let spki = extract_spki(cert_der)?;
    Ok(sha256(spki))
}

fn eq_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug)]
struct KeyMismatch([u8; 32]);

impl fmt::Display for KeyMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "server key is {}", format(&self.0))
    }
}

impl std::error::Error for KeyMismatch {}

#[derive(Debug)]
struct PinnedKeyVerifier {
    expected: [u8; 32],
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedKeyVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let got = spki_fingerprint(end_entity.as_ref())
            .map_err(|()| rustls::Error::InvalidCertificate(CertificateError::BadEncoding))?;
        if eq_digest(&got, &self.expected) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(CertificateError::Other(
                OtherError(Arc::new(KeyMismatch(got))),
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// If `error` came from our [`PinnedKeyVerifier`] rejecting a peer's public key, returns the
/// SHA-256 digest of the key the peer showed.
pub(crate) fn wrong_key(error: &std::io::Error) -> Option<[u8; 32]> {
    let tls_err = error.get_ref()?.downcast_ref::<rustls::Error>()?;
    match tls_err {
        rustls::Error::InvalidCertificate(CertificateError::Other(other)) => {
            other.0.downcast_ref::<KeyMismatch>().map(|m| m.0)
        }
        _ => None,
    }
}

/// Builds a per-call rustls `ClientConfig` that accepts only a leaf certificate whose SPKI
/// SHA-256 digest matches `expected`. Session resumption is disabled so every handshake runs
/// key verification.
pub(crate) fn tls_config(provider: Arc<CryptoProvider>, expected: [u8; 32]) -> Arc<ClientConfig> {
    let algorithms = provider.signature_verification_algorithms;
    let verifier = Arc::new(PinnedKeyVerifier {
        expected,
        algorithms,
    });
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    config.resumption = rustls::client::Resumption::disabled();
    Arc::new(config)
}

#[cfg(test)]
pub(crate) mod test_certs {
    //! Test-only self-signed certificates and private keys for local TLS pinning tests.
    //! Never used in production or outside `#[cfg(test)]`.

    /// Test-only ECDSA P-256 private key A (PKCS#8 DER).
    pub(crate) const KEY_A_HEX: &str = "308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b02010104206aa4a533ef944ae004cafd0c7a7b079e73f9f40e4ae74a4dfe74615500a8b6c7a144034200049d07f0347194aa9fbab13f21738cef4357efa5e5da6c27ee89f979980e47db9e57a035f44c129d979489e1741788f598a61149b7421eefe22595a534ebc88302";

    /// Test-only self-signed certificate for key A: expired (2020-01-01..2020-01-02),
    /// CN=expired.example.invalid (does not match 127.0.0.1, localhost, or ::1).
    pub(crate) const CERT_A1_HEX: &str = "308201653082010ba003020102020111300a06082a8648ce3d04030230223120301e06035504030c17657870697265642e6578616d706c652e696e76616c6964301e170d3230303130313030303030305a170d3230303130323030303030305a30223120301e06035504030c17657870697265642e6578616d706c652e696e76616c69643059301306072a8648ce3d020106082a8648ce3d030107034200049d07f0347194aa9fbab13f21738cef4357efa5e5da6c27ee89f979980e47db9e57a035f44c129d979489e1741788f598a61149b7421eefe22595a534ebc88302a3323030301d0603551d0e041604147b7c8042ea85932c7a48b001f48f90ba08691fef300f0603551d130101ff040530030101ff300a06082a8648ce3d04030203480030450221008635f81d78c90b58c5dc2bcbee7bfbc86837ce30de569a56fa50d8f355a83941022013b0971c084d189c1bc5c308ee5b2058505c66e4d78978a2eae57ec8e74fe765";

    /// Test-only renewed self-signed certificate for the same key A: different serial,
    /// dates (2025..2035), and CN=renewed.example.invalid.
    pub(crate) const CERT_A2_HEX: &str = "308201643082010ba003020102020122300a06082a8648ce3d04030230223120301e06035504030c1772656e657765642e6578616d706c652e696e76616c6964301e170d3235303130313030303030305a170d3335303130313030303030305a30223120301e06035504030c1772656e657765642e6578616d706c652e696e76616c69643059301306072a8648ce3d020106082a8648ce3d030107034200049d07f0347194aa9fbab13f21738cef4357efa5e5da6c27ee89f979980e47db9e57a035f44c129d979489e1741788f598a61149b7421eefe22595a534ebc88302a3323030301d0603551d0e041604147b7c8042ea85932c7a48b001f48f90ba08691fef300f0603551d130101ff040530030101ff300a06082a8648ce3d0403020347003044022079f0d7acaf2554814c8d4bf1b8879ce77215881ee9c8655b64fd10b939c7adb3022039098f8f4d515da752cac8cbea38873fc4c9a4f2cfac85a98c0ee93e136a5c0b";

    /// OpenSSL-computed SPKI SHA-256 fingerprint of key A (shared by CERT_A1 and CERT_A2).
    pub(crate) const FP_A: &str =
        "sha256:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e0409";

    /// Test-only ECDSA P-256 private key B (PKCS#8 DER).
    pub(crate) const KEY_B_HEX: &str = "308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b020101042026ddbf4a4e14ae96de6f84cab4ece10c3462e7b69f400121a39e33253e2f6565a144034200040f2822fc32bb0a7ca023d6a240fa6f54c6b6319a910493a5df3aa2e0e810e7bc7c1b471b5012480d12fdb9ad4b33f189bc2d40972817adb502a034f713c6b258";

    /// Test-only self-signed certificate for key B: CN=other.example.invalid.
    pub(crate) const CERT_B_HEX: &str = "3082016030820107a003020102020133300a06082a8648ce3d0403023020311e301c06035504030c156f746865722e6578616d706c652e696e76616c6964301e170d3236313232323230323732305a170d3336313231393230323732305a3020311e301c06035504030c156f746865722e6578616d706c652e696e76616c69643059301306072a8648ce3d020106082a8648ce3d030107034200040f2822fc32bb0a7ca023d6a240fa6f54c6b6319a910493a5df3aa2e0e810e7bc7c1b471b5012480d12fdb9ad4b33f189bc2d40972817adb502a034f713c6b258a3323030301d0603551d0e04160414178ffba4b72b0196f7a83115ce7d4826e5a41c0d300f0603551d130101ff040530030101ff300a06082a8648ce3d040302034700304402204289cdb5fff195e7744eae7a63e8bf319f2045703ce2c99e7edc5b70d0c5920b02204505ac1d463c69c918160c37063a9a523759da14790412a7ba77d4e2733e131d";

    /// OpenSSL-computed SPKI SHA-256 fingerprint of key B.
    pub(crate) const FP_B: &str =
        "sha256:d8cae5245b6a62301cb6dd2247c5edfda34ced3d9d620c73dc42d45e6e2d67a0";

    /// Test-only self-signed Ed25519 certificate (DER).
    pub(crate) const CERT_ED_HEX: &str = "308201373081eaa00302010202146e85574696dffa6e013cbb51c6854b618f9b140b300506032b657030223120301e06035504030c17656432353531392e6578616d706c652e696e76616c6964301e170d3236313232323230323732305a170d3336313231393230323732305a30223120301e06035504030c17656432353531392e6578616d706c652e696e76616c6964302a300506032b6570032100af9e53f773662aef04dfa79f7845810cb8adb76fcf3c7f6ce86e32670ee9829fa3323030301d0603551d0e041604149157cba12dfba99f0f97b6bf65f2a2b0140af201300f0603551d130101ff040530030101ff300506032b657003410060cdd252ab71d061c1d97385ad571aa204fd0651636c4400ff518546cda85a4b2c11f87e1c07a85ee00c4b8d6b9b02c59301aaef83f3f4dd9e35a9322af93d07";

    /// OpenSSL-computed SPKI SHA-256 fingerprint of the Ed25519 certificate.
    pub(crate) const FP_ED: &str =
        "sha256:9a4715dda2217b1862c7f4693c350c6cf18b444429528a3546065bb86e18425c";

    pub(crate) fn decode_hex(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[hi, lo]| (super::hex_nibble(hi).unwrap() << 4) | super::hex_nibble(lo).unwrap())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_certs::*;
    use super::*;

    #[test]
    fn parses_lowercase_and_uppercase_hex_and_formats_lowercase() {
        let digest = parse(FP_A).unwrap();
        assert_eq!(format(&digest), FP_A);
        let upper = format!(
            "sha256:{}",
            FP_A.strip_prefix("sha256:").unwrap().to_ascii_uppercase()
        );
        assert_eq!(parse(&upper).unwrap(), digest);
    }

    #[test]
    fn rejects_malformed_fingerprints_without_echoing_the_input() {
        let secret = "super-secret-bearer-token-value";
        for bad in [
            "",
            secret,
            "sha1:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e0409",
            "SHA256:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e0409",
            "77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e0409",
            "sha256:77bb9dc2",
            "sha256:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e040900",
            "sha256:77:bb:9d:c2:02:a0:9f:08:ef:9f:be:13:50:61:67:70:ef:57:6a:ae:99:71:5e:30:a7:04:87:76:af:1e:04:09",
            "sha256:zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            "sha256:77bb9dc202a09f08ef9fbe1350616770ef576aae99715e30a7048776af1e040g",
        ] {
            let reason = parse(bad).unwrap_err();
            assert!(!reason.contains(secret), "{reason}");
            assert!(!reason.contains("77bb"), "{reason}");
        }
    }

    #[test]
    fn validate_requires_https_when_pinned() {
        assert_eq!(validate(None, false), Ok(None));
        assert_eq!(validate(None, true), Ok(None));
        assert!(validate(Some(FP_A), true).unwrap().is_some());
        let reason = validate(Some(FP_A), false).unwrap_err();
        assert!(reason.contains("https://"), "{reason}");
    }

    #[test]
    fn extracts_spki_and_matches_openssl_sha256_for_ecdsa_renewed_and_ed25519() {
        assert_eq!(
            format(&spki_fingerprint(&decode_hex(CERT_A1_HEX)).unwrap()),
            FP_A
        );
        assert_eq!(
            format(&spki_fingerprint(&decode_hex(CERT_A2_HEX)).unwrap()),
            FP_A
        );
        assert_eq!(
            format(&spki_fingerprint(&decode_hex(CERT_B_HEX)).unwrap()),
            FP_B
        );
        assert_eq!(
            format(&spki_fingerprint(&decode_hex(CERT_ED_HEX)).unwrap()),
            FP_ED
        );
    }

    #[test]
    fn extracts_spki_from_x509_v1_without_version_field() {
        // Minimal valid DER Certificate with a v1 TBSCertificate (no [0] EXPLICIT version):
        // serialNumber(0x02), signature(0x30), issuer(0x30), validity(0x30), subject(0x30),
        // subjectPublicKeyInfo(0x30).
        let spki = [0x30, 0x05, 0x03, 0x03, 0x00, 0xaa, 0xbb];
        let mut tbs_body = Vec::new();
        tbs_body.extend_from_slice(&[0x02, 0x01, 0x01]); // serialNumber = 1
        tbs_body.extend_from_slice(&[0x30, 0x00]); // signature
        tbs_body.extend_from_slice(&[0x30, 0x00]); // issuer
        tbs_body.extend_from_slice(&[0x30, 0x00]); // validity
        tbs_body.extend_from_slice(&[0x30, 0x00]); // subject
        tbs_body.extend_from_slice(&spki); // subjectPublicKeyInfo
        let mut cert_body = Vec::new();
        cert_body.push(0x30);
        cert_body.push(tbs_body.len() as u8);
        cert_body.extend_from_slice(&tbs_body);
        cert_body.extend_from_slice(&[0x30, 0x00, 0x03, 0x01, 0x00]); // sigAlg + sigVal
        let mut cert = Vec::new();
        cert.push(0x30);
        cert.push(cert_body.len() as u8);
        cert.extend_from_slice(&cert_body);

        assert_eq!(extract_spki(&cert).unwrap(), &spki);
        assert_eq!(spki_fingerprint(&cert).unwrap(), sha256(&spki));
    }

    #[test]
    fn rejects_malformed_der() {
        let mut cert = decode_hex(CERT_A1_HEX);
        // Truncated
        assert!(extract_spki(&cert[..10]).is_err());
        assert!(extract_spki(&[]).is_err());
        // Trailing bytes after outer Certificate SEQUENCE
        cert.push(0x00);
        assert!(extract_spki(&cert).is_err());
        // Indefinite length (0x80)
        assert!(extract_spki(&[0x30, 0x80, 0x00, 0x00]).is_err());
        // Non-minimal long-form length (0x81 0x05 instead of 0x05)
        assert!(extract_spki(&[0x30, 0x81, 0x05, 0x30, 0x03, 0x02, 0x01, 0x01]).is_err());
        // Leading zero in long-form length (0x82 0x00 0x80)
        let mut leading_zero = vec![0x30, 0x82, 0x00, 0x80];
        leading_zero.resize(4 + 0x80, 0);
        assert!(extract_spki(&leading_zero).is_err());
        // Wrong outer tag
        let mut wrong_tag = decode_hex(CERT_A1_HEX);
        wrong_tag[0] = 0x31;
        assert!(extract_spki(&wrong_tag).is_err());
    }
}
