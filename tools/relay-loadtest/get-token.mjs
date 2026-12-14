#!/usr/bin/env node
// 登录中继账号并把令牌追加到 tokens.txt。验证码需要人工输入(服务端人机验证,脚本不会自动识别)。
//
// 密码通过环境变量传入,不要写进命令行参数或文件:
//   PowerShell:  $env:RELAY_PASSWORD='你的密码'; node get-token.mjs --url http://43.226.62.254:27197 --username testuser
//   bash:        RELAY_PASSWORD='你的密码' node get-token.mjs --url ... --username testuser
//
// 协议(见 RelayLogin.kt):captcha -> captcha/verify(得 ticket) -> salt -> PBKDF2-SHA256(210000 轮,64 字节,
// 前 32 字节 base64 作为 authKey) -> login。每次登录会在服务端登记一台新设备,令牌绑定该设备。
import crypto from 'node:crypto'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import readline from 'node:readline/promises'
import { exec } from 'node:child_process'

const args = process.argv.slice(2)
const get = (k, d = '') => { const i = args.indexOf(k); return i >= 0 ? args[i + 1] : d }
const base = get('--url').replace(/\/+$/, '')
const username = get('--username')
const out = get('--out', 'tokens.txt')
const password = process.env.RELAY_PASSWORD ?? ''
if (!base || !username || !password) {
  console.error('用法: RELAY_PASSWORD=... node get-token.mjs --url http://host:port --username 用户名 [--out tokens.txt]')
  process.exit(2)
}

async function call(method, route, body) {
  const r = await fetch(base + route, {
    method,
    headers: body ? { 'content-type': 'application/json' } : undefined,
    body: body ? JSON.stringify(body) : undefined,
  })
  const text = await r.text()
  let json
  try { json = JSON.parse(text) } catch { json = { raw: text.slice(0, 200) } }
  if (!r.ok) {
    const e = new Error(`${method} ${route} -> ${r.status} ${json.message ?? json.error ?? json.code ?? text.slice(0, 120)}`)
    e.status = r.status
    e.body = json
    throw e
  }
  return json
}

// 1. 取验证码图片,交给人看
const cap = await call('GET', '/v1/login/captcha')
const file = path.join(os.tmpdir(), `relay-captcha-${Date.now()}.svg`)
fs.writeFileSync(file, cap.svg)
console.log(`验证码图片已保存: ${file}`)
if (process.platform === 'win32') exec(`start "" "${file}"`)
else if (process.platform === 'darwin') exec(`open "${file}"`)
else exec(`xdg-open "${file}"`)

const rl = readline.createInterface({ input: process.stdin, output: process.stdout })
const code = (await rl.question('请输入图片中的验证码: ')).trim()
rl.close()
fs.rmSync(file, { force: true })

// 2. 验证码换 ticket,再取盐、派生密钥、登录
const { ticket } = await call('POST', '/v1/login/captcha/verify', { id: cap.id, code, scene: 'login' })
const { salt, iterations } = await call('POST', '/v1/login/salt', { username })
if (!Number.isInteger(iterations) || iterations < 100000 || iterations > 2000000) throw new Error(`服务器返回的迭代次数不合法: ${iterations}`)
const dk = crypto.pbkdf2Sync(Buffer.from(password, 'utf8'), Buffer.from(salt, 'base64'), iterations, 64, 'sha256')
const authKey = dk.subarray(0, 32).toString('base64')

const deviceId = `loadtest-${crypto.randomBytes(8).toString('hex')}`
let res
try {
  res = await call('POST', '/v1/login/login', {
    username, authKey, captchaTicket: ticket,
    deviceId, deviceName: 'relay-loadtest', platform: 'linux', appVersion: 'loadtest',
  })
} catch (e) {
  if (e.body?.code === '2fa_required') console.error('该账号开启了两步验证,脚本不支持。请换一个未开启 2FA 的测试账号。')
  throw e
}
if (!res.token) throw new Error('服务器没有返回令牌')

fs.appendFileSync(out, res.token + '\n')
console.log(`登录成功: ${res.username},设备 ${deviceId}`)
console.log(`令牌已追加到 ${out}(请勿提交或分享该文件)`)
