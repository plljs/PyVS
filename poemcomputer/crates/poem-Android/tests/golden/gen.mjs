// 生成跨语言黄金向量：算法与 happy-cli/src/api/encryption.ts 一致（tweetnacl + node:crypto）。
// 用法：node gen.mjs gen            -> 写 vectors.json
//       node gen.mjs verify <file>  -> 校验 Rust 产出的 rust_out.json 能被 Node 解开
// tweetnacl 位置通过环境变量 GOLDEN_DEPS 指定（含 node_modules 的目录）。
import { createRequire } from 'node:module';
import { createCipheriv, createDecipheriv } from 'node:crypto';
import { writeFileSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire((process.env.GOLDEN_DEPS ?? here) + '/');
const tweetnacl = require('tweetnacl');

const fill = (n, v) => new Uint8Array(n).fill(v);
const b64 = (u) => Buffer.from(u).toString('base64');
const unb64 = (s) => new Uint8Array(Buffer.from(s, 'base64'));
const cat = (...a) => Uint8Array.from(a.flatMap((x) => [...x]));

// 与 encryption.ts 的 encryptWithDataKey 相同，但 nonce 固定。
function aesEncrypt(data, key, nonce) {
  const c = createCipheriv('aes-256-gcm', key, nonce);
  const enc = Buffer.concat([c.update(new TextEncoder().encode(JSON.stringify(data))), c.final()]);
  return cat([0], nonce, enc, c.getAuthTag());
}
function aesDecrypt(bundle, key) {
  if (bundle[0] !== 0 || bundle.length < 29) return null;
  try {
    const d = createDecipheriv('aes-256-gcm', key, bundle.slice(1, 13));
    d.setAuthTag(bundle.slice(bundle.length - 16));
    return JSON.parse(Buffer.concat([d.update(bundle.slice(13, bundle.length - 16)), d.final()]).toString('utf8'));
  } catch { return null; }
}
// 与 libsodiumEncryptForPublicKey 相同，但临时密钥与 nonce 固定。
function boxEncrypt(data, recipientPub, ephSecret, nonce) {
  const eph = tweetnacl.box.keyPair.fromSecretKey(ephSecret);
  return cat(eph.publicKey, nonce, tweetnacl.box(data, nonce, recipientPub, ephSecret));
}

if (process.argv[2] === 'gen') {
  const aesKey = fill(32, 7), nonce12 = fill(12, 9);
  // 键按字母序：serde_json 默认字母序输出，JS 按插入序；不一致只会让逐字节比较失败，不影响互通。
  const payload = { content: { n: 1, text: '你好 hello' }, role: 'session' };
  const recvSecret = fill(32, 3);                       // 配对 box 私钥：直接标量，不哈希
  const recv = tweetnacl.box.keyPair.fromSecretKey(recvSecret);
  const sessionKey = fill(32, 42);
  const wrapped = cat([0], boxEncrypt(sessionKey, recv.publicKey, fill(32, 5), fill(24, 6)));
  const contentPub = fill(32, 8);
  const pairingPlain = cat([0], contentPub);
  const pairingBundle = boxEncrypt(pairingPlain, recv.publicKey, fill(32, 11), fill(24, 12));
  const seed = fill(32, 1);
  const sk = tweetnacl.sign.keyPair.fromSeed(seed);
  const msg = new TextEncoder().encode('challenge-bytes');
  const out = {
    aes: { key: b64(aesKey), nonce: b64(nonce12), plain: payload, bundle: b64(aesEncrypt(payload, aesKey, nonce12)) },
    box: { recvSecret: b64(recvSecret), recvPublic: b64(recv.publicKey), sessionKey: b64(sessionKey), wrapped: b64(wrapped),
           ephSecret: b64(fill(32, 5)), nonce: b64(fill(24, 6)) },
    pairing: { bundle: b64(pairingBundle), contentPub: b64(contentPub) },
    sign: { seed: b64(seed), publicKey: b64(sk.publicKey), msg: b64(msg), sig: b64(tweetnacl.sign.detached(msg, sk.secretKey)) },
  };
  writeFileSync(join(here, 'vectors.json'), JSON.stringify(out, null, 2));
  console.log('vectors.json written');
} else if (process.argv[2] === 'verify') {
  const r = JSON.parse(readFileSync(process.argv[3], 'utf8'));
  const key = unb64(r.aesKey);
  const plain = aesDecrypt(unb64(r.aesBundle), key);
  if (JSON.stringify(plain) !== JSON.stringify(r.aesPlain)) throw new Error('Node 解不开 Rust 的 AES bundle');
  const secret = unb64(r.recvSecret);
  const bundle = unb64(r.wrapped).slice(1);
  const opened = tweetnacl.box.open(bundle.slice(56), bundle.slice(32, 56), bundle.slice(0, 32), secret);
  if (!opened || b64(opened) !== r.sessionKey) throw new Error('Node 解不开 Rust 的 dataEncryptionKey');
  const seed = unb64(r.seed);
  const kp = tweetnacl.sign.keyPair.fromSeed(seed);
  if (!tweetnacl.sign.detached.verify(unb64(r.msg), unb64(r.sig), kp.publicKey)) throw new Error('Node 验不过 Rust 的签名');
  console.log('Node verified Rust output: OK');
} else {
  console.error('usage: gen | verify <file>'); process.exit(2);
}
