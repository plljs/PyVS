//! 对照 Happy `packages/happy-cli/src/api/encryption.ts` 的密码学。
//!
//! 重要：配对用 box 密钥对对私钥**直接**做标量乘（tweetnacl `box.keyPair.fromSecretKey`），
//! 不做 SHA-512；App 侧的 `libsodiumPublicKeyFromSecretKey` 才先哈希，二者不可混用。
//!
//! 注意：本文件尚未在本机编译（无 Rust 工具链），且尚未跑跨语言黄金测试（见方案 9.1）。

use crate::HappyError;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use crypto_box::{PublicKey, SalsaBox, SecretKey};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::Value;

const VERSION: u8 = 0;
const GCM_NONCE: usize = 12;
const GCM_TAG: usize = 16;
const BOX_NONCE: usize = 24;

/// 标准 base64（带填充）。
pub fn b64(data: &[u8]) -> String {
    STANDARD.encode(data)
}

/// base64url（无填充）。
pub fn b64url(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}

/// 标准 base64 解码。
pub fn unb64(s: &str) -> Result<Vec<u8>, HappyError> {
    STANDARD
        .decode(s)
        .map_err(|e| HappyError::Base64(e.to_string()))
}

/// 加密：`[0x00][nonce 12B][ciphertext][tag 16B]`，明文为 JSON 的 UTF-8 字节。
pub fn encrypt_with_nonce(key: &[u8; 32], nonce: &[u8; GCM_NONCE], value: &Value) -> Vec<u8> {
    let plain = serde_json::to_vec(value).expect("Value 序列化不会失败");
    let ct_tag = Aes256Gcm::new(key.into())
        .encrypt(Nonce::from_slice(nonce), plain.as_ref())
        .expect("aes-gcm 加密");
    let mut out = Vec::with_capacity(1 + GCM_NONCE + ct_tag.len());
    out.push(VERSION);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&ct_tag);
    out
}

/// 加密（随机 nonce）。
pub fn encrypt(key: &[u8; 32], value: &Value) -> Vec<u8> {
    let nonce: [u8; GCM_NONCE] = rand::random();
    encrypt_with_nonce(key, &nonce, value)
}

/// 解密；任何格式或校验错误都返回 `None`，不 panic。
pub fn decrypt(key: &[u8; 32], bundle: &[u8]) -> Option<Value> {
    if bundle.len() < 1 + GCM_NONCE + GCM_TAG || bundle[0] != VERSION {
        return None;
    }
    let nonce = &bundle[1..1 + GCM_NONCE];
    let plain = Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), &bundle[1 + GCM_NONCE..])
        .ok()?;
    serde_json::from_slice(&plain).ok()
}

/// 配对用 box 密钥对：私钥直接作标量，不做 SHA-512。
pub fn box_keypair(secret: [u8; 32]) -> (SecretKey, PublicKey) {
    let sk = SecretKey::from(secret);
    let pk = sk.public_key();
    (sk, pk)
}

/// NaCl box 封装：`[ephemeral_pub 32B][nonce 24B][ciphertext]`（可注入随机量，便于测试向量）。
pub fn box_encrypt_with(
    recipient: &PublicKey,
    eph_secret: [u8; 32],
    nonce: [u8; BOX_NONCE],
    data: &[u8],
) -> Vec<u8> {
    let eph = SecretKey::from(eph_secret);
    let ct = SalsaBox::new(recipient, &eph)
        .encrypt((&nonce).into(), data)
        .expect("box 加密");
    let mut out = Vec::with_capacity(32 + BOX_NONCE + ct.len());
    out.extend_from_slice(eph.public_key().as_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

/// NaCl box 封装（随机临时密钥与 nonce）。
pub fn box_encrypt(recipient: &PublicKey, data: &[u8]) -> Vec<u8> {
    box_encrypt_with(recipient, rand::random(), rand::random(), data)
}

/// 解开 `box_encrypt` 产物；格式或校验错误返回 `None`。
pub fn box_decrypt(my_secret: &SecretKey, bundle: &[u8]) -> Option<Vec<u8>> {
    if bundle.len() < 32 + BOX_NONCE + 16 {
        return None;
    }
    let mut eph = [0u8; 32];
    eph.copy_from_slice(&bundle[..32]);
    let nonce = &bundle[32..32 + BOX_NONCE];
    SalsaBox::new(&PublicKey::from(eph), my_secret)
        .decrypt(nonce.into(), &bundle[32 + BOX_NONCE..])
        .ok()
}

/// `dataEncryptionKey` = `0x00 || box(data_key → content_public_key)`。
pub fn wrap_data_key(content_pub: &PublicKey, data_key: &[u8; 32]) -> Vec<u8> {
    let mut out = vec![VERSION];
    out.extend(box_encrypt(content_pub, data_key));
    out
}

/// 会话数据密钥的管理员副本:格式与 [`wrap_data_key`] 完全相同
/// (`0x00 ‖ 临时公钥 32B ‖ nonce 24B ‖ 密文 48B`,共 105 字节)。
/// 服务器只存不解,只有持管理员私钥者能解开。
pub fn admin_box(admin_pub: &PublicKey, data_key: &[u8; 32]) -> Vec<u8> {
    wrap_data_key(admin_pub, data_key)
}

/// 管理员公钥标识 kid:公钥前 8 字节的小写 hex(16 字符)。
pub fn kid_of(public: &[u8; 32]) -> String {
    public[..8].iter().map(|b| format!("{b:02x}")).collect()
}

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// 恢复码:`master(32B) ‖ SHA-256(master)[..2]` 做 RFC4648 base32(大写,无填充,共 55 字符),
/// 每 4 字符以 `-` 分组。仅供本地展示,不得上传或写日志。
pub fn recovery_code(master: &[u8; 32]) -> String {
    use sha2::{Digest, Sha256};
    let mut payload = [0u8; 34];
    payload[..32].copy_from_slice(master);
    payload[32..].copy_from_slice(&Sha256::digest(master)[..2]);
    let mut chars = Vec::with_capacity(55);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in payload {
        acc = (acc << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            chars.push(B32[((acc >> bits) & 31) as usize]);
        }
        acc &= (1 << bits) - 1;
    }
    if bits > 0 {
        chars.push(B32[((acc << (5 - bits)) & 31) as usize]);
    }
    chars
        .chunks(4)
        .map(|c| std::str::from_utf8(c).expect("ascii"))
        .collect::<Vec<_>>()
        .join("-")
}

/// 解析恢复码:容忍小写、空白与多余的 `-`;长度、字符集或校验和不对返回 `None`。
pub fn parse_recovery_code(code: &str) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut payload = Vec::with_capacity(34);
    let (mut acc, mut bits, mut n) = (0u32, 0u32, 0usize);
    for ch in code.chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let v = B32
            .iter()
            .position(|&x| x as char == ch.to_ascii_uppercase())? as u32;
        n += 1;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            payload.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    if n != 55 || payload.len() != 34 || acc != 0 {
        return None;
    }
    let mut master = [0u8; 32];
    master.copy_from_slice(&payload[..32]);
    (Sha256::digest(master)[..2] == payload[32..]).then_some(master)
}

/// Ed25519 detached 签名；对应 tweetnacl `sign.keyPair.fromSeed(secret)` + `sign.detached`。
pub fn sign_detached(secret: &[u8; 32], msg: &[u8]) -> [u8; 64] {
    SigningKey::from_bytes(secret).sign(msg).to_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aes_roundtrip_and_layout() {
        let key = [7u8; 32];
        let v = json!({"a": 1, "b": "你好"});
        let nonce = [9u8; 12];
        let bundle = encrypt_with_nonce(&key, &nonce, &v);
        assert_eq!(bundle[0], 0);
        assert_eq!(&bundle[1..13], &nonce);
        let plain_len = serde_json::to_vec(&v).unwrap().len();
        assert_eq!(bundle.len(), 1 + 12 + plain_len + 16);
        assert_eq!(decrypt(&key, &bundle), Some(v));
    }

    #[test]
    fn aes_rejects_bad_input_without_panic() {
        let key = [1u8; 32];
        assert_eq!(decrypt(&key, &[]), None);
        assert_eq!(decrypt(&key, &[0u8; 28]), None);
        let mut b = encrypt(&key, &json!(1));
        b[0] = 1;
        assert_eq!(decrypt(&key, &b), None);
        let mut b = encrypt(&key, &json!(1));
        let last = b.len() - 1;
        b[last] ^= 1;
        assert_eq!(decrypt(&key, &b), None);
        assert_eq!(decrypt(&[2u8; 32], &encrypt(&key, &json!(1))), None);
    }

    #[test]
    fn box_roundtrip() {
        let (sk, pk) = box_keypair([3u8; 32]);
        let bundle = box_encrypt(&pk, b"hello");
        assert_eq!(box_decrypt(&sk, &bundle).as_deref(), Some(&b"hello"[..]));
        assert_eq!(box_decrypt(&sk, &bundle[..40]), None);
    }

    #[test]
    fn wrap_data_key_unwraps_to_session_key() {
        let (sk, pk) = box_keypair([5u8; 32]);
        let session_key = [42u8; 32];
        let wrapped = wrap_data_key(&pk, &session_key);
        assert_eq!(wrapped[0], 0);
        assert_eq!(box_decrypt(&sk, &wrapped[1..]).unwrap(), session_key);
    }

    #[test]
    fn admin_box_opens_only_with_admin_key() {
        let (sk, pk) = box_keypair([11u8; 32]);
        let (other, _) = box_keypair([12u8; 32]);
        let data_key = [77u8; 32];
        let b = admin_box(&pk, &data_key);
        assert_eq!(b.len(), 105);
        assert_eq!(b[0], 0);
        assert_eq!(box_decrypt(&sk, &b[1..]).unwrap(), data_key);
        assert_eq!(box_decrypt(&other, &b[1..]), None);
    }

    #[test]
    fn kid_is_16_lowercase_hex() {
        let mut pk = [0u8; 32];
        pk[..8].copy_from_slice(&[0xAB, 0xCD, 0x01, 0x02, 0x0f, 0xf0, 0x99, 0x00]);
        let kid = kid_of(&pk);
        assert_eq!(kid, "abcd01020ff09900");
        assert_eq!(kid.len(), 16);
    }

    /// 固定向量(与手机端对照):master 全 0。
    const KNOWN_ZERO_CODE: &str =
        "AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAG-M2A";

    #[test]
    fn recovery_code_roundtrip_and_known_vector() {
        let code = recovery_code(&[0u8; 32]);
        assert_eq!(code, KNOWN_ZERO_CODE);
        assert_eq!(parse_recovery_code(&code), Some([0u8; 32]));
        let master: [u8; 32] = std::array::from_fn(|i| (i * 7 + 3) as u8);
        let code = recovery_code(&master);
        assert_eq!(code.replace('-', "").len(), 55);
        assert!(code.split('-').all(|g| g.len() <= 4));
        assert_eq!(parse_recovery_code(&code), Some(master));
        // 容忍小写、空白、多余的 '-'
        let sloppy = format!(" {}-- ", code.to_lowercase().replace('-', " - "));
        assert_eq!(parse_recovery_code(&sloppy), Some(master));
    }

    #[test]
    fn recovery_code_rejects_typos() {
        let master = [9u8; 32];
        let code = recovery_code(&master);
        let chars: Vec<char> = code.chars().collect();
        for i in (0..chars.len()).filter(|&i| chars[i] != '-') {
            let mut bad = chars.clone();
            bad[i] = if chars[i] == 'A' { 'B' } else { 'A' };
            let bad: String = bad.into_iter().collect();
            assert_eq!(parse_recovery_code(&bad), None, "位置 {i}");
        }
        assert_eq!(parse_recovery_code(""), None);
        assert_eq!(parse_recovery_code(&code[..code.len() - 2]), None);
        assert_eq!(parse_recovery_code(&format!("{code}A")), None);
        assert_eq!(parse_recovery_code(&code.replace('A', "1")), None);
    }

    #[test]
    fn base64_variants() {
        let s = b64url(&[0xfb, 0xff, 0xfe, 0x01]);
        assert!(!s.contains(['+', '/', '=']));
        assert_eq!(unb64(&b64(&[1, 2, 3])).unwrap(), vec![1, 2, 3]);
        assert!(unb64("!!!").is_err());
    }
}
