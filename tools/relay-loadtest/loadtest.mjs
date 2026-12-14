#!/usr/bin/env node
// Poem relay 并发连接压测。
// 模拟手机/电脑端:保持 socket.io 长连接(path=/v1/updates),每 15s 发一次 ping 并测 RTT。
//
// 用法:
//   npm install
//   node loadtest.mjs --url http://43.226.62.254:27197 --tokens tokens.txt --target 1000
//
// 服务端限制(见 relay.gateway.ts / relay-core.service.ts):
//   * 每来源 IP 每 60s 最多 120 次握手  => 默认爬坡 1.5 连接/秒;单 IP 压测不要调高
//   * 每账号最多 120 条连接             => 需要 ceil(target/100) 个令牌(脚本默认每令牌 100 条)
//   * 全局最多 20000 条连接
import fs from 'node:fs'
import { io } from 'socket.io-client'

function parseArgs(argv) {
  const o = {
    url: '', tokens: '', target: 500, rate: 1.5, hold: 120, perToken: 100,
    pingMs: 15000, connectTimeout: 20000, abortFailPct: 20, clientType: 'user-scoped', json: '',
  }
  for (let i = 0; i < argv.length; i++) {
    const k = argv[i]
    const v = argv[i + 1]
    const num = () => { i++; return Number(v) }
    if (k === '--url') { o.url = v; i++ }
    else if (k === '--tokens') { o.tokens = v; i++ }
    else if (k === '--target') o.target = num()
    else if (k === '--rate') o.rate = num()
    else if (k === '--hold') o.hold = num()
    else if (k === '--per-token') o.perToken = num()
    else if (k === '--ping-ms') o.pingMs = num()
    else if (k === '--connect-timeout') o.connectTimeout = num()
    else if (k === '--abort-fail-pct') o.abortFailPct = num()
    else if (k === '--client-type') { o.clientType = v; i++ }
    else if (k === '--json') { o.json = v; i++ }
    else if (k === '-h' || k === '--help') { usage(); process.exit(0) }
    else { console.error(`未知参数: ${k}`); usage(); process.exit(2) }
  }
  return o
}

function usage() {
  console.log(`参数:
  --url <http://host:port>   中继地址(必填)
  --tokens <file>            令牌文件,每行一个(必填;# 开头为注释)
  --target <n>               目标并发连接数,默认 500
  --rate <n/s>               爬坡速度,默认 1.5(单 IP 握手限流 120/分钟,别超过 1.9)
  --hold <sec>               到达目标后保持多久,默认 120
  --per-token <n>            每个令牌最多连接数,默认 100(服务端上限 120)
  --ping-ms <ms>             应用层 ping 间隔,默认 15000
  --abort-fail-pct <p>       失败率超过 p% 自动停止,默认 20
  --json <file>              结束时把汇总写入 JSON 文件`)
}

const opt = parseArgs(process.argv.slice(2))
if (!opt.url || !opt.tokens) { usage(); process.exit(2) }
if (opt.perToken > 120) { console.error('--per-token 不能超过服务端上限 120'); process.exit(2) }

const allTokens = fs.readFileSync(opt.tokens, 'utf8').split(/\r?\n/).map(s => s.trim()).filter(s => s && !s.startsWith('#'))
if (!allTokens.length) { console.error('令牌文件为空'); process.exit(2) }
// 服务端的 120 条上限是"按账号"计的,同一账号的多个令牌共用名额。所以按令牌里的 user 字段分组。
const byAccount = new Map()
for (const t of allTokens) {
  let user
  try { user = JSON.parse(Buffer.from(t.split('.')[1], 'base64url').toString('utf8')).user } catch { /* ignore */ }
  if (user === undefined) { console.error('有令牌无法解析出账号,已跳过'); continue }
  if (!byAccount.has(user)) byAccount.set(user, [])
  byAccount.get(user).push(t)
}
const accounts = [...byAccount.values()]
const capacity = accounts.length * opt.perToken
console.log(`令牌 ${allTokens.length} 个,属于 ${accounts.length} 个不同账号,总容量 ${capacity} 条连接(每账号 ${opt.perToken})`)
if (opt.target > capacity) {
  console.error(`目标 ${opt.target} 超过容量 ${capacity}。服务端按账号限制连接数,需要至少 ${Math.ceil(opt.target / opt.perToken)} 个不同账号的令牌,或降低 --target`)
  process.exit(2)
}
if (opt.rate > 1.9)
  console.warn(`警告: --rate ${opt.rate} 超过单 IP 握手限流(120/分钟≈2/秒),大量连接会被 "Too many connection attempts" 拒绝`)

// ---------- 统计 ----------
const st = {
  attempted: 0, connected: 0, failed: 0, dropped: 0,
  live: 0, peakLive: 0,
  errors: new Map(),
  connectMs: [], pingMs: [], pingTimeouts: 0, pings: 0,
}
const pct = (arr, p) => {
  if (!arr.length) return 0
  const s = [...arr].sort((a, b) => a - b)
  return s[Math.min(s.length - 1, Math.floor(s.length * p))]
}
const bump = (m, k) => m.set(k, (m.get(k) ?? 0) + 1)
const sockets = []

function openOne(idx) {
  const group = accounts[Math.floor(idx / opt.perToken)]
  const token = group[idx % group.length]
  const t0 = Date.now()
  st.attempted++
  const s = io(opt.url, {
    path: '/v1/updates',
    transports: ['websocket'],
    auth: { token, clientType: opt.clientType, appState: 'background' },
    reconnection: false, // 压测里不自动重连,掉线要如实统计
    timeout: opt.connectTimeout,
    forceNew: true,
  })
  let up = false
  let timer = null
  s.on('connect', () => {
    up = true
    st.connected++
    st.live++
    st.peakLive = Math.max(st.peakLive, st.live)
    st.connectMs.push(Date.now() - t0)
    // 错开首次 ping,避免所有连接同一时刻发包
    const jitter = Math.floor(Math.random() * opt.pingMs)
    timer = setTimeout(function tick() {
      if (!s.connected) return
      const p0 = Date.now()
      st.pings++
      s.timeout(10000).emit('ping', (err) => {
        if (err) st.pingTimeouts++
        else st.pingMs.push(Date.now() - p0)
      })
      timer = setTimeout(tick, opt.pingMs)
    }, jitter)
  })
  s.on('connect_error', (e) => {
    st.failed++
    bump(st.errors, String(e?.message ?? e).slice(0, 80))
  })
  s.on('disconnect', (reason) => {
    if (timer) clearTimeout(timer)
    if (up) {
      up = false
      st.live--
      if (reason !== 'io client disconnect') {
        st.dropped++
        bump(st.errors, `disconnect: ${reason}`)
      }
    }
  })
  sockets.push(s)
}

function snapshot(phase, elapsed) {
  const fr = st.attempted ? (st.failed / st.attempted) * 100 : 0
  const mem = process.memoryUsage().rss / 1048576
  console.log(
    `[${String(elapsed).padStart(5)}s ${phase.padEnd(5)}] live=${st.live} attempted=${st.attempted} failed=${st.failed}(${fr.toFixed(1)}%) dropped=${st.dropped}`
    + ` | connect p50/p95=${pct(st.connectMs, 0.5)}/${pct(st.connectMs, 0.95)}ms`
    + ` | ping p50/p95=${pct(st.pingMs, 0.5)}/${pct(st.pingMs, 0.95)}ms timeouts=${st.pingTimeouts}`
    + ` | client rss=${mem.toFixed(0)}MB`,
  )
  return fr
}

// ---------- 主流程 ----------
const startedAt = Date.now()
let phase = 'ramp'
let opened = 0
let stopping = false
console.log(`压测开始: url=${opt.url} target=${opt.target} rate=${opt.rate}/s hold=${opt.hold}s tokens=${tokens.length}`)
console.log(`预计爬坡 ${(opt.target / opt.rate).toFixed(0)}s`)

const rampTimer = setInterval(() => {
  // 每 100ms 补齐应开的连接数,速率更平滑
  const should = Math.min(opt.target, Math.floor(((Date.now() - startedAt) / 1000) * opt.rate))
  while (opened < should) openOne(opened++)
  if (opened >= opt.target && phase === 'ramp') {
    phase = 'hold'
    holdStart = Date.now()
    console.log(`已发起全部 ${opt.target} 个连接,进入保持阶段 ${opt.hold}s`)
    clearInterval(rampTimer)
  }
}, 100)
let holdStart = 0

const reportTimer = setInterval(() => {
  const fr = snapshot(phase, Math.round((Date.now() - startedAt) / 1000))
  if (st.attempted >= 50 && fr > opt.abortFailPct) {
    console.error(`失败率 ${fr.toFixed(1)}% 超过 ${opt.abortFailPct}%,自动停止`)
    finish('aborted')
  }
  if (phase === 'hold' && Date.now() - holdStart >= opt.hold * 1000) finish('completed')
}, 5000)

function finish(reason) {
  if (stopping) return
  stopping = true
  clearInterval(rampTimer)
  clearInterval(reportTimer)
  snapshot('final', Math.round((Date.now() - startedAt) / 1000))
  const summary = {
    reason, url: opt.url, target: opt.target, rate: opt.rate, hold: opt.hold,
    attempted: st.attempted, connected: st.connected, failed: st.failed, dropped: st.dropped, peakLive: st.peakLive,
    connectP50: pct(st.connectMs, 0.5), connectP95: pct(st.connectMs, 0.95), connectP99: pct(st.connectMs, 0.99),
    pingP50: pct(st.pingMs, 0.5), pingP95: pct(st.pingMs, 0.95), pingP99: pct(st.pingMs, 0.99),
    pings: st.pings, pingTimeouts: st.pingTimeouts,
    errors: Object.fromEntries(st.errors),
  }
  console.log('\n===== 汇总 =====')
  console.log(JSON.stringify(summary, null, 2))
  if (opt.json) fs.writeFileSync(opt.json, JSON.stringify(summary, null, 2))
  for (const s of sockets) s.disconnect()
  setTimeout(() => process.exit(reason === 'completed' ? 0 : 1), 1500)
}
process.on('SIGINT', () => finish('interrupted'))
