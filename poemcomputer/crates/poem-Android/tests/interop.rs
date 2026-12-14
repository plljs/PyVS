//! 跨语言互通：向量由 `tests/golden/gen.mjs`（tweetnacl + node:crypto，对照 Happy encryption.ts）生成。
//! 没有 vectors.json 时测试直接失败并提示生成命令——不静默跳过。

use poem_android::crypto::*;
use serde_json::Value;
use std::path::PathBuf;

fn golden(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name)
}

fn vectors() -> Value {
    let p = golden("vectors.json");
    let s = std::fs::read_to_string(&p)
        .unwrap_or_else(|_| panic!("缺少 {p:?}；先运行: node tests/golden/gen.mjs gen"));
    serde_json::from_str(&s).unwrap()
}

fn bytes<const N: usize>(v: &Value) -> [u8; N] {
    unb64(v.as_str().unwrap()).unwrap().try_into().unwrap()
}

#[test]
fn aes_bundle_matches_node_byte_for_byte() {
    let v = &vectors()["aes"];
    let key: [u8; 32] = bytes(&v["key"]);
    let nonce: [u8; 12] = bytes(&v["nonce"]);
    let expect = unb64(v["bundle"].as_str().unwrap()).unwrap();
    // Rust 加密必须与 Node 逐字节相同（JSON 序列化顺序一致）。
    assert_eq!(encrypt_with_nonce(&key, &nonce, &v["plain"]), expect);
    // Node 产物 Rust 能解。
    assert_eq!(decrypt(&key, &expect), Some(v["plain"].clone()));
}

#[test]
fn box_wrap_matches_node_and_unwraps() {
    let v = &vectors()["box"];
    let (sk, pk) = box_keypair(bytes(&v["recvSecret"]));
    assert_eq!(
        pk.as_bytes(),
        &bytes::<32>(&v["recvPublic"]),
        "公钥必须是直接标量乘（不哈希）"
    );
    let session_key: [u8; 32] = bytes(&v["sessionKey"]);
    let wrapped = unb64(v["wrapped"].as_str().unwrap()).unwrap();
    // Node 封装的 dataEncryptionKey，Rust 能解出 session key。
    assert_eq!(wrapped[0], 0);
    assert_eq!(box_decrypt(&sk, &wrapped[1..]).unwrap(), session_key);
    // 固定随机量下 Rust 封装与 Node 逐字节相同。
    let mut mine = vec![0u8];
    mine.extend(box_encrypt_with(
        &pk,
        bytes(&v["ephSecret"]),
        bytes(&v["nonce"]),
        &session_key,
    ));
    assert_eq!(mine, wrapped);
}

#[test]
fn ed25519_signature_matches_node() {
    let v = &vectors()["sign"];
    let sig = sign_detached(
        &bytes(&v["seed"]),
        &unb64(v["msg"].as_str().unwrap()).unwrap(),
    );
    assert_eq!(sig.to_vec(), unb64(v["sig"].as_str().unwrap()).unwrap());
}

/// 反向：Rust 产物写文件，由 `node gen.mjs verify` 解开（见 tests/golden/run.sh 或手动执行）。
#[test]
fn write_rust_output_for_node() {
    let all = vectors();
    let key: [u8; 32] = bytes(&all["aes"]["key"]);
    let plain = serde_json::json!({"from": "rust", "text": "回程 ok"});
    let (_sk, pk) = box_keypair(bytes(&all["box"]["recvSecret"]));
    let session_key = [77u8; 32];
    let out = serde_json::json!({
        "aesKey": b64(&key),
        "aesPlain": plain,
        "aesBundle": b64(&encrypt(&key, &plain)),
        "recvSecret": all["box"]["recvSecret"],
        "sessionKey": b64(&session_key),
        "wrapped": b64(&wrap_data_key(&pk, &session_key)),
        "seed": all["sign"]["seed"],
        "msg": all["sign"]["msg"],
        "sig": b64(&sign_detached(&bytes(&all["sign"]["seed"]), &unb64(all["sign"]["msg"].as_str().unwrap()).unwrap())),
    });
    std::fs::write(
        golden("rust_out.json"),
        serde_json::to_string_pretty(&out).unwrap(),
    )
    .unwrap();
}
