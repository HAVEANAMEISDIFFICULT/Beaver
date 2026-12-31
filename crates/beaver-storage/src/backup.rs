use beaver_core::{AppSettings, ServerConfig};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

pub const DEFAULT_PBKDF2_ITERS: u32 = 100_000;
const BLOCK_SIZE: usize = 64;

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("密码不能为空")]
    EmptyPassword,
    #[error("备份序列化失败: {0}")]
    Json(#[from] serde_json::Error),
    #[error("备份格式损坏或十六进制解码失败")]
    Malformed,
    #[error("密码错误或备份数据已被篡改（HMAC 校验失败）")]
    AuthenticationFailed,
}

/// 跨设备迁移的明文配置快照
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupBundle {
    pub version: u32,
    pub exported_at: String,
    pub settings: AppSettings,
    pub servers: Vec<ServerConfig>,
}

impl BackupBundle {
    pub fn new(settings: AppSettings, servers: Vec<ServerConfig>) -> Self {
        Self {
            version: 1,
            exported_at: Utc::now().to_rfc3339(),
            settings,
            servers,
        }
    }
}

/// PBKDF2-HMAC-SHA256 + SHA-256-CTR + HMAC-SHA256 Encrypt-then-MAC 加密信封
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedBackupEnvelope {
    pub format: String,
    pub kdf: String,
    pub iterations: u32,
    pub salt_hex: String,
    pub nonce_hex: String,
    pub ciphertext_hex: String,
    pub mac_hex: String,
}

/// 纯 Rust RFC 2104 HMAC-SHA256
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

/// 纯 Rust RFC 2898 PBKDF2-HMAC-SHA256（输出 64 字节：32B 加密密钥 + 32B MAC 密钥）
pub fn pbkdf2_hmac_sha256_64(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 64] {
    let mut out = [0u8; 64];
    for (block_idx, chunk) in out.chunks_mut(32).enumerate() {
        let mut init = Vec::with_capacity(salt.len() + 4);
        init.extend_from_slice(salt);
        init.extend_from_slice(&((block_idx as u32) + 1).to_be_bytes());
        let mut u = hmac_sha256(password, &init);
        let mut t = u;
        for _ in 1..iterations.max(1) {
            u = hmac_sha256(password, &u);
            for (ti, ui) in t.iter_mut().zip(u.iter()) {
                *ti ^= *ui;
            }
        }
        chunk.copy_from_slice(&t);
    }
    out
}

/// SHA-256-CTR 对称流加解密（异或可逆）
fn sha256_ctr_xor(enc_key: &[u8; 32], nonce: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; data.len()];
    let mut counter: u64 = 0;
    for (out_chunk, in_chunk) in out.chunks_mut(32).zip(data.chunks(32)) {
        let mut hasher = Sha256::new();
        hasher.update(enc_key);
        hasher.update(nonce);
        hasher.update(counter.to_be_bytes());
        let ks = hasher.finalize();
        for (o, (b, k)) in out_chunk
            .iter_mut()
            .zip(in_chunk.iter().zip(ks.iter()))
        {
            *o = b ^ k;
        }
        counter += 1;
    }
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn compute_mac(
    mac_key: &[u8; 32],
    iterations: u32,
    salt: &[u8],
    nonce: &[u8],
    ciphertext: &[u8],
) -> [u8; 32] {
    let mut msg = Vec::with_capacity(4 + salt.len() + nonce.len() + ciphertext.len());
    msg.extend_from_slice(&iterations.to_be_bytes());
    msg.extend_from_slice(salt);
    msg.extend_from_slice(nonce);
    msg.extend_from_slice(ciphertext);
    hmac_sha256(mac_key, &msg)
}

/// 使用主密码加密备份包（默认 100,000 次 PBKDF2 迭代）
pub fn encrypt_bundle(
    bundle: &BackupBundle,
    password: &str,
) -> Result<EncryptedBackupEnvelope, BackupError> {
    encrypt_bundle_with_iters(bundle, password, DEFAULT_PBKDF2_ITERS)
}

pub fn encrypt_bundle_with_iters(
    bundle: &BackupBundle,
    password: &str,
    iterations: u32,
) -> Result<EncryptedBackupEnvelope, BackupError> {
    if password.is_empty() {
        return Err(BackupError::EmptyPassword);
    }
    let plaintext = serde_json::to_vec(bundle)?;
    let salt: [u8; 16] = *Uuid::new_v4().as_bytes();
    let nonce: [u8; 16] = *Uuid::new_v4().as_bytes();

    let derived = pbkdf2_hmac_sha256_64(password.as_bytes(), &salt, iterations);
    let mut enc_key = [0u8; 32];
    let mut mac_key = [0u8; 32];
    enc_key.copy_from_slice(&derived[..32]);
    mac_key.copy_from_slice(&derived[32..]);

    let ciphertext = sha256_ctr_xor(&enc_key, &nonce, &plaintext);
    let mac = compute_mac(&mac_key, iterations, &salt, &nonce, &ciphertext);

    Ok(EncryptedBackupEnvelope {
        format: "beaver-enc-v1".to_string(),
        kdf: "pbkdf2-hmac-sha256".to_string(),
        iterations,
        salt_hex: hex::encode(salt),
        nonce_hex: hex::encode(nonce),
        ciphertext_hex: hex::encode(ciphertext),
        mac_hex: hex::encode(mac),
    })
}

/// 验签并解密备份包（恒定时间校验 HMAC-SHA256 防篡改与错密）
pub fn decrypt_bundle(
    env: &EncryptedBackupEnvelope,
    password: &str,
) -> Result<BackupBundle, BackupError> {
    if password.is_empty() {
        return Err(BackupError::EmptyPassword);
    }
    if env.format != "beaver-enc-v1" || env.iterations == 0 {
        return Err(BackupError::Malformed);
    }
    let salt = hex::decode(&env.salt_hex).map_err(|_| BackupError::Malformed)?;
    let nonce_vec = hex::decode(&env.nonce_hex).map_err(|_| BackupError::Malformed)?;
    let ciphertext = hex::decode(&env.ciphertext_hex).map_err(|_| BackupError::Malformed)?;
    let expected_mac = hex::decode(&env.mac_hex).map_err(|_| BackupError::Malformed)?;
    if salt.len() != 16 || nonce_vec.len() != 16 || expected_mac.len() != 32 {
        return Err(BackupError::Malformed);
    }
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&nonce_vec);

    let derived = pbkdf2_hmac_sha256_64(password.as_bytes(), &salt, env.iterations);
    let mut enc_key = [0u8; 32];
    let mut mac_key = [0u8; 32];
    enc_key.copy_from_slice(&derived[..32]);
    mac_key.copy_from_slice(&derived[32..]);

    let actual_mac = compute_mac(&mac_key, env.iterations, &salt, &nonce, &ciphertext);
    if !ct_eq(&actual_mac, &expected_mac) {
        return Err(BackupError::AuthenticationFailed);
    }

    let plaintext = sha256_ctr_xor(&enc_key, &nonce, &ciphertext);
    let bundle: BackupBundle = serde_json::from_slice(&plaintext)?;
    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use beaver_core::{ProviderKind, ProxyMode, ServerRoute};

    #[test]
    fn hmac_sha256_matches_rfc4231_case2() {
        // RFC 4231 Test Case 2
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn encrypted_backup_roundtrip_and_tamper_rejection() {
        let mut settings = AppSettings::default();
        settings.webdav_url = "https://dav.example.com/beaver".into();
        let srv = ServerConfig {
            id: "s1".into(),
            name: "家里 NAS".into(),
            kind: ProviderKind::Emby,
            user_id: "u1".into(),
            username: "admin".into(),
            access_token: "secret-tok".into(),
            proxy_mode: ProxyMode::Direct,
            custom_proxy_url: None,
            sort_order: 0,
            enabled: true,
            routes: vec![ServerRoute {
                id: "r1".into(),
                server_id: "s1".into(),
                label: "主线".into(),
                base_url: "http://192.168.1.2:8096".into(),
                priority: 0,
                last_latency_ms: Some(12),
                is_active: true,
            }],
        };
        let bundle = BackupBundle::new(settings.clone(), vec![srv.clone()]);
        let env = encrypt_bundle_with_iters(&bundle, "MasterPass!123", 1000).unwrap();

        let restored = decrypt_bundle(&env, "MasterPass!123").unwrap();
        assert_eq!(restored.settings.webdav_url, settings.webdav_url);
        assert_eq!(restored.servers, vec![srv]);

        assert!(matches!(
            decrypt_bundle(&env, "WrongPass"),
            Err(BackupError::AuthenticationFailed)
        ));

        let mut tampered = env.clone();
        let mut ct = hex::decode(&tampered.ciphertext_hex).unwrap();
        ct[0] ^= 0xFF;
        tampered.ciphertext_hex = hex::encode(ct);
        assert!(matches!(
            decrypt_bundle(&tampered, "MasterPass!123"),
            Err(BackupError::AuthenticationFailed)
        ));
    }
}
