// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A crypto provider on Cortex-M4 assembly, for cores with its DSP
//! instructions. Its randomness is getrandom's.

use alloc::sync::Arc;

/// A crypto provider with only what a TLS 1.3 server with a P-256
/// certificate needs, using the fastest code there is for this core:
///
/// - suites `TLS13_CHACHA20_POLY1305_SHA256` (first: the fastest in software
///   here) and `TLS13_AES_128_GCM_SHA256` (mandatory in RFC 8446), from
///   rustls-rustcrypto;
/// - key exchange X25519 with salty (Haase's assembly, ~22 ms for both
///   halves) and secp256r1 with P256-Cortex-M4's (~10 ms); rustls takes the
///   client's preferred group of the two, which is almost always X25519;
/// - signing with an ECDSA P-256 key, with P256-Cortex-M4 (~3 ms);
/// - no signature verification: the server asks for no client certificate.
///
/// `rustls_rustcrypto::provider()` would keep every algorithm it has (RSA,
/// P-384, Ed25519, SHA-512...) alive through its tables, and its own key
/// exchanges are private.
#[must_use]
pub fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::CryptoProvider {
        cipher_suites: alloc::vec![rustls_rustcrypto::TLS13_CHACHA20_POLY1305_SHA256, rustls_rustcrypto::TLS13_AES_128_GCM_SHA256],
        kx_groups: alloc::vec![&kx::X25519 as &dyn rustls::crypto::SupportedKxGroup, &kx::SecP256R1],
        signature_verification_algorithms: rustls::crypto::WebPkiSupportedAlgorithms { all: &[], mapping: &[] },
        secure_random: &rustls_rustcrypto::Provider,
        key_provider: &P256Keys,
    }
}

/// `rand_core` 0.6 over getrandom (P256-Cortex-M4's bindings take 0.6).
struct Getrandom06;

impl rand_core_06::RngCore for Getrandom06 {
    fn next_u32(&mut self) -> u32 {
        let mut b = [0; 4];
        self.fill_bytes(&mut b);
        u32::from_le_bytes(b)
    }

    fn next_u64(&mut self) -> u64 {
        let mut b = [0; 8];
        self.fill_bytes(&mut b);
        u64::from_le_bytes(b)
    }

    fn fill_bytes(&mut self, dest: &mut [u8]) {
        // The firmware's backend never fails once its source is set up.
        if getrandom::fill(dest).is_err() {
            dest.fill(0);
            panic!("no randomness");
        }
    }

    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core_06::Error> {
        getrandom::fill(dest).map_err(|_| rand_core_06::Error::from(core::num::NonZeroU32::new(1).unwrap_or(core::num::NonZeroU32::MIN)))
    }
}

impl rand_core_06::CryptoRng for Getrandom06 {}

/// Loads ECDSA P-256 private keys (PKCS #8 holding a SEC1 key), and nothing
/// else. Parsing only: no curve arithmetic until the first signature.
#[derive(Debug)]
struct P256Keys;

impl rustls::crypto::KeyProvider for P256Keys {
    fn load_private_key(&self, key_der: rustls::pki_types::PrivateKeyDer<'static>) -> Result<Arc<dyn rustls::sign::SigningKey>, rustls::Error> {
        let bad = || rustls::Error::General(alloc::string::String::from("not an ECDSA P-256 PKCS #8 key"));
        let rustls::pki_types::PrivateKeyDer::Pkcs8(der) = key_der else { return Err(bad()) };
        let info = pkcs8::PrivateKeyInfoRef::try_from(der.secret_pkcs8_der()).map_err(|_| bad())?;
        info.algorithm
            .assert_oids(pkcs8::ObjectIdentifier::new_unwrap("1.2.840.10045.2.1"), pkcs8::ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7"))
            .map_err(|_| bad())?;
        let key = sec1::EcPrivateKey::try_from(info.private_key.as_bytes()).map_err(|_| bad())?;
        let secret = p256_cortex_m4::SecretKey::from_bytes(key.private_key).map_err(|_| bad())?;
        Ok(Arc::new(P256Key(Arc::new(secret))))
    }
}

/// An ECDSA P-256 key, signing with P256-Cortex-M4.
struct P256Key(Arc<p256_cortex_m4::SecretKey>);

impl core::fmt::Debug for P256Key {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("P256Key")
    }
}

impl rustls::sign::SigningKey for P256Key {
    fn choose_scheme(&self, offered: &[rustls::SignatureScheme]) -> Option<alloc::boxed::Box<dyn rustls::sign::Signer>> {
        offered
            .contains(&rustls::SignatureScheme::ECDSA_NISTP256_SHA256)
            .then(|| alloc::boxed::Box::new(P256Signer(self.0.clone())) as alloc::boxed::Box<dyn rustls::sign::Signer>)
    }

    fn algorithm(&self) -> rustls::SignatureAlgorithm {
        rustls::SignatureAlgorithm::ECDSA
    }
}

struct P256Signer(Arc<p256_cortex_m4::SecretKey>);

impl core::fmt::Debug for P256Signer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("P256Signer")
    }
}

impl rustls::sign::Signer for P256Signer {
    fn sign(&self, message: &[u8]) -> Result<alloc::vec::Vec<u8>, rustls::Error> {
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(message);
        let signature = self.0.sign_prehashed(&digest, Getrandom06).to_untagged_bytes();
        Ok(der_signature(&signature[..32], &signature[32..]))
    }

    fn scheme(&self) -> rustls::SignatureScheme {
        rustls::SignatureScheme::ECDSA_NISTP256_SHA256
    }
}

/// An ECDSA signature as TLS carries it: DER `SEQUENCE { INTEGER r, INTEGER
/// s }`, each integer minimal and positive.
fn der_signature(r: &[u8], s: &[u8]) -> alloc::vec::Vec<u8> {
    fn integer(out: &mut alloc::vec::Vec<u8>, value: &[u8]) {
        let first = value.iter().position(|&b| b != 0).unwrap_or(value.len() - 1);
        let value = &value[first..];
        let pad = value[0] & 0x80 != 0;
        out.push(0x02);
        #[expect(clippy::cast_possible_truncation, reason = "at most 33 bytes")]
        out.push((value.len() + usize::from(pad)) as u8);
        if pad {
            out.push(0);
        }
        out.extend_from_slice(value);
    }
    let mut body = alloc::vec::Vec::with_capacity(70);
    integer(&mut body, r);
    integer(&mut body, s);
    let mut out = alloc::vec::Vec::with_capacity(72);
    out.push(0x30);
    #[expect(clippy::cast_possible_truncation, reason = "at most 70 bytes")]
    out.push(body.len() as u8);
    out.extend_from_slice(&body);
    out
}

/// The two key exchanges.
mod kx {
    use alloc::boxed::Box;

    use rustls::crypto::{ActiveKeyExchange, SharedSecret, SupportedKxGroup};
    use rustls::{NamedGroup, PeerMisbehaved};

    use super::Getrandom06;

    fn invalid() -> rustls::Error {
        rustls::Error::from(PeerMisbehaved::InvalidKeyShare)
    }

    /// X25519 with salty.
    #[derive(Debug)]
    pub struct X25519;

    impl SupportedKxGroup for X25519 {
        fn name(&self) -> NamedGroup {
            NamedGroup::X25519
        }

        fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
            let mut secret = [0u8; 32];
            getrandom::fill(&mut secret).map_err(|_| rustls::Error::General(alloc::string::String::from("no randomness")))?;
            let mut base = [0u8; 32];
            base[0] = 9;
            let public = salty::agreement::x25519(secret, base);
            Ok(Box::new(X25519Exchange { secret, public }))
        }
    }

    struct X25519Exchange {
        secret: [u8; 32],
        public: [u8; 32],
    }

    impl Drop for X25519Exchange {
        fn drop(&mut self) {
            // SAFETY: a plain write to our own field, volatile so it stays.
            unsafe { core::ptr::write_volatile(&raw mut self.secret, [0; 32]) };
        }
    }

    impl ActiveKeyExchange for X25519Exchange {
        fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, rustls::Error> {
            let peer: [u8; 32] = peer.try_into().map_err(|_| invalid())?;
            let shared = salty::agreement::x25519(self.secret, peer);
            // RFC 7748 section 6.1: an all-zero result means a small-order
            // point from the peer.
            if shared == [0; 32] {
                return Err(invalid());
            }
            Ok(shared.as_slice().into())
        }

        fn pub_key(&self) -> &[u8] {
            &self.public
        }

        fn group(&self) -> NamedGroup {
            NamedGroup::X25519
        }
    }

    /// secp256r1 with P256-Cortex-M4.
    #[derive(Debug)]
    pub struct SecP256R1;

    impl SupportedKxGroup for SecP256R1 {
        fn name(&self) -> NamedGroup {
            NamedGroup::secp256r1
        }

        fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
            let secret = p256_cortex_m4::SecretKey::random(Getrandom06);
            let public = secret.public_key().to_uncompressed_sec1_bytes();
            Ok(Box::new(SecP256R1Exchange { secret, public }))
        }
    }

    struct SecP256R1Exchange {
        secret: p256_cortex_m4::SecretKey,
        public: [u8; 65],
    }

    impl ActiveKeyExchange for SecP256R1Exchange {
        fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, rustls::Error> {
            // Checks that the point is on the curve.
            let peer = p256_cortex_m4::PublicKey::from_sec1_bytes(peer).map_err(|_| invalid())?;
            Ok(self.secret.agree(&peer).as_bytes().as_slice().into())
        }

        fn pub_key(&self) -> &[u8] {
            &self.public
        }

        fn group(&self) -> NamedGroup {
            NamedGroup::secp256r1
        }
    }
}
