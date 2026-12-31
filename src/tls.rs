//! TLS：自签证书 + 客户端指纹固定（首次连接由人工核对指纹）。

use crate::error::{AppError, Result};
use crate::util;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::RootCertStore;
use rustls::{
    ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme,
};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// 指纹不匹配时放进 rustls 错误里的标记，客户端据此给出明确提示。
pub const MISMATCH_TAG: &str = "agent-cli-x-fingerprint-mismatch";

pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Public HTTPS downloads use WebPKI roots. Peer connections use their own pinned verifier.
pub(crate) fn origin_config() -> Result<Arc<ClientConfig>> {
    static CFG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(c) = CFG.get() {
        return Ok(c.clone());
    }
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| AppError::internal(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(CFG.get_or_init(|| Arc::new(cfg)).clone())
}

pub fn fingerprint(der: &[u8]) -> String {
    format!("sha256:{}", util::sha256_hex(der))
}

pub fn generate(home: &Path) -> Result<String> {
    let ck = rcgen::generate_simple_self_signed(vec!["agent-cli-x".to_string()])
        .map_err(|e| AppError::internal(format!("failed to generate certificate: {e}")))?;
    let cert = ck.cert.der().to_vec();
    let key = ck.key_pair.serialize_der();
    fs::create_dir_all(home)?;
    util::atomic_write(&home.join("cert.der"), &cert)?;
    let key_path = home.join("key.der");
    util::atomic_write(&key_path, &key)?;
    util::restrict_permissions(&key_path);
    Ok(fingerprint(&cert))
}

pub fn local_fingerprint(home: &Path) -> Result<String> {
    let cert = fs::read(home.join("cert.der")).map_err(|e| {
        AppError::config(format!(
            "failed to read certificate: {e}. Run `agent-cli-x init` first"
        ))
    })?;
    Ok(fingerprint(&cert))
}

pub fn server_config(home: &Path) -> Result<(Arc<ServerConfig>, String)> {
    let cert = fs::read(home.join("cert.der")).map_err(|e| {
        AppError::config(format!(
            "failed to read certificate: {e}. Run `agent-cli-x init` first"
        ))
    })?;
    let key = fs::read(home.join("key.der"))
        .map_err(|e| AppError::config(format!("failed to read private key: {e}")))?;
    let fp = fingerprint(&cert);
    let cfg = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| AppError::internal(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert)],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)),
        )
        .map_err(|e| AppError::config(format!("invalid certificate/private key: {e}")))?;
    Ok((Arc::new(cfg), fp))
}

/// 校验器：仍完整验证握手签名，只是用“证书指纹固定”代替 CA 链。
/// `pin` 为 None 时只用于发现指纹，调用方不得在这种连接上发送 token。
#[derive(Debug)]
pub struct PinVerifier {
    pin: Option<String>,
    pub seen: Mutex<Option<String>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let fp = fingerprint(end_entity.as_ref());
        *self.seen.lock().unwrap() = Some(fp.clone());
        match &self.pin {
            Some(pin) if !pin.eq_ignore_ascii_case(&fp) => {
                Err(rustls::Error::General(format!("{MISMATCH_TAG}: {fp}")))
            }
            _ => Ok(ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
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
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// 本机证书与私钥，作为 TLS 客户端证书向 hub 证明“这个指纹就是我”。
pub struct Identity {
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}

impl Identity {
    pub(crate) fn sign_hub_challenge(&self, challenge: &[u8]) -> Result<(&[u8], Vec<u8>)> {
        use ring::{rand::SystemRandom, signature};

        let rng = SystemRandom::new();
        let key = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            self.key.secret_der(),
            &rng,
        )
        .map_err(|e| AppError::config(format!("invalid machine identity: {e}")))?;
        let proof = key
            .sign(&rng, challenge)
            .map_err(|_| AppError::internal("failed to sign Hub challenge"))?;
        Ok((self.cert.as_ref(), proof.as_ref().to_vec()))
    }
}

pub fn identity(home: &Path) -> Result<Identity> {
    let read = |name: &str| {
        fs::read(home.join(name)).map_err(|e| {
            AppError::config(format!(
                "failed to read {name}: {e}. Run `agent-cli-x init` first"
            ))
        })
    };
    Ok(Identity {
        cert: CertificateDer::from(read("cert.der")?),
        key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(read("key.der")?)),
    })
}

/// hub 的 TLS 配置：客户端证书可选（查询不需要），接受任意自签证书，但照常验证握手签名。
pub fn hub_server_config(dir: &Path) -> Result<Arc<ServerConfig>> {
    let id = identity(dir)?;
    let cfg = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| AppError::internal(e.to_string()))?
        .with_client_cert_verifier(Arc::new(AnyClientCert(provider())))
        .with_single_cert(vec![id.cert], id.key)
        .map_err(|e| AppError::config(format!("invalid certificate/private key: {e}")))?;
    Ok(Arc::new(cfg))
}

/// 不看证书由谁签发，只要求对方持有私钥；身份由证书指纹决定。
#[derive(Debug)]
struct AnyClientCert(Arc<CryptoProvider>);

impl ClientCertVerifier for AnyClientCert {
    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// `identity` 非空时附带客户端证书（Hub 上报及反向连接使用）。
pub fn client_config(
    pin: Option<&str>,
    identity: Option<Identity>,
) -> Result<(Arc<ClientConfig>, Arc<PinVerifier>)> {
    let provider = provider();
    let verifier = Arc::new(PinVerifier {
        pin: pin.map(|s| s.to_string()),
        seen: Mutex::new(None),
        provider: provider.clone(),
    });
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| AppError::internal(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone());
    let cfg = match identity {
        Some(id) => cfg
            .with_client_auth_cert(vec![id.cert], id.key)
            .map_err(|e| AppError::config(format!("invalid certificate/private key: {e}")))?,
        None => cfg.with_no_client_auth(),
    };
    Ok((Arc::new(cfg), verifier))
}
