// 模拟 Happy 手机：读取 CLI 打印的 happy://terminal?<base64url 公钥> 链接，登录账号并批准配对。
// 用法: node phone_sim.mjs <server> <cli-output-file>
// 依赖 tweetnacl（GOLDEN_DEPS 指向含 node_modules 的目录）。仅用于联调测试，不属于产品。
import { createRequire } from 'node:module';
import { readFileSync } from 'node:fs';

const [server, outFile] = process.argv.slice(2);
const require = createRequire((process.env.GOLDEN_DEPS ?? process.cwd()) + '/');
const nacl = require('tweetnacl');

const b64 = (u) => Buffer.from(u).toString('base64');
const fromUrl = (s) => new Uint8Array(Buffer.from(s.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (s.length % 4)) % 4), 'base64'));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function findLink() {
  for (let i = 0; i < 60; i++) {
    const m = readFileSync(outFile, 'utf8').match(/happy:\/\/terminal\?([A-Za-z0-9_-]+)/);
    if (m) return m[1];
    await sleep(500);
  }
  throw new Error('CLI 输出里没出现配对链接');
}

const computerPub = fromUrl(await findLink());
if (computerPub.length !== 32) throw new Error(`公钥长度 ${computerPub.length} != 32`);

// 登录一个新账号。
const seed = nacl.randomBytes(32);
const kp = nacl.sign.keyPair.fromSeed(seed);
const challenge = nacl.randomBytes(32);
const auth = await fetch(`${server}/v1/auth`, {
  method: 'POST', headers: { 'content-type': 'application/json' },
  body: JSON.stringify({ publicKey: b64(kp.publicKey), challenge: b64(challenge), signature: b64(nacl.sign.detached(challenge, kp.secretKey)) }),
}).then((r) => r.json());
if (!auth.token) throw new Error('手机登录失败: ' + JSON.stringify(auth));

// 手机的内容密钥对；用电脑公钥封装 [0]+content_public_key。
const content = nacl.box.keyPair();
const eph = nacl.box.keyPair();
const nonce = nacl.randomBytes(24);
const plain = Uint8Array.from([0, ...content.publicKey]);
const box = nacl.box(plain, nonce, computerPub, eph.secretKey);
const response = Uint8Array.from([...eph.publicKey, ...nonce, ...box]);

const res = await fetch(`${server}/v1/auth/response`, {
  method: 'POST',
  headers: { 'content-type': 'application/json', authorization: `Bearer ${auth.token}` },
  body: JSON.stringify({ publicKey: b64(computerPub), response: b64(response) }),
});
if (!res.ok) throw new Error(`批准失败 HTTP ${res.status}: ${await res.text()}`);
console.log('PHONE: 已批准配对, 内容公钥 =', b64(content.publicKey));
