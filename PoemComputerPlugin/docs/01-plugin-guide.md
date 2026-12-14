# Poem 插件制作完整指南

本指南覆盖：插件是什么、需要哪些文件、清单怎么写、宿主提供哪些接口、怎么做界面和聊天扩展、怎么本地测试、打包、签名、上传到市场，以及发布后的维护。

> **事实来源**：所有字段、权限名、数字上限都来自 `poemcomputer/crates/poem-plugins`、`poem-gui`、`nest-admin-main` 的源码和 `docs/market-operations.md`。涉及本机配置、线上服务的地方（域名、账号、密钥位置）本文只写占位符，**不会也不应该**包含真实值。
>
> **阅读顺序**：先读第 1、2、3 章做出一个能装上的插件；需要界面读第 6、7 章；需要读写聊天读第 8、9 章；准备发布读第 11–14 章。

---

## 目录

1. 插件是什么，选哪种形态
2. 最小可用插件（15 分钟）
3. 目录结构与文件清单
4. `plugin.json` 清单参考
5. 运行时：进程插件怎么写
6. 界面：页面、槽位、命令
7. 页面插件的宿主接口（`PoemHost`）
8. 权限模型
9. 参与聊天：命令、并存、接管、写消息
10. 本地开发与测试
11. 打包 `.pvix`
12. 签名
13. 上传到市场并发布
14. 发布后：升级、撤回、吊销
15. 安全红线
16. 常见错误速查
17. 附：限制与数字总表
18. 补充：Skill、Hooks、WASM、存储迁移、卡片面板、依赖、Android、完整 CLI、预检代码

---

## 1. 插件是什么，选哪种形态

一个插件是一个文件夹（发布时打成 `.pvix`，本质是 ZIP），里面有一份 `plugin.json` 和你的代码/资源。宿主（Poem 桌面软件）读取清单，按你声明的方式加载。

按"代码跑在哪里"分四种形态，**先选形态，再往下读**：

| 形态 | 适合 | 运行时 | 有界面吗 |
|---|---|---|---|
| **声明式** | 只提供提示词命令、Skill、Agent、Hook，不需要写程序 | `declarative`（默认） | 可以带页面 |
| **进程插件** | 需要后台程序：联网、读写文件、调用系统能力、长期监听 | `native` / `node` / `python` / `java` / `dotnet`，通过 MCP stdio 与宿主通信 | 可选 |
| **页面插件** | 只要一个设置页/工具页，逻辑写在 HTML+JS 里 | 声明式 + `ui.entry` | 有，在隔离的 iframe 里 |
| **WASM** | 需要沙箱内的计算，无系统访问 | `wasm` | 否 |

**怎么选**：

- 只是给 AI 加一条 `/xxx` 提示词命令 → 声明式。
- 要联网、要调用本机程序、要后台常驻 → 进程插件（推荐 Rust 或 Node）。
- 要给用户一个设置面板 → 页面插件，或进程插件 + 页面（`computeruse` 就是这种）。
- 想在宿主界面里**放一个按钮**（模型页、侧边栏、输入框、消息下方）→ 声明 `ui.slots`（第 6 章），不需要写前端代码。

> 本机有两个可参考的现成插件：`PoemComputerPlugin/test`（功能最全的测试夹具，推荐照抄）和 `PoemComputerPlugin/apiclub`（单一功能的进程插件）。

---

## 2. 最小可用插件（15 分钟）

目标：做一个 `hello` 插件，提供一个 `/hello:ping` 命令，点击后往聊天里写一句话。

**第一步：建目录**

```
hello/
├── plugin.json
├── Cargo.toml
├── build-pvix.ps1
└── src/
    ├── main.rs
    ├── lib.rs
    ├── host.rs        ← 从 PoemComputerPlugin/test/src/host.rs 复制
    └── state.rs       ← 从 PoemComputerPlugin/test/src/state.rs 复制
```

**第二步：`plugin.json`**

```json
{
  "$schema": "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json",
  "name": "hello",
  "version": "0.1.0",
  "description": "A minimal Poem plugin.",
  "author": { "name": "YourName" },
  "extensions": {
    "com.poem": {
      "apiVersion": "1",
      "minHostVersion": "1.1.0",
      "type": "software",
      "runtime": {
        "kind": "native",
        "protocol": "mcp",
        "entries": { "windows-x86_64": "bin/poem-hello.exe" }
      },
      "capabilities": ["mcp"],
      "permissions": ["host.chat.append"],
      "ui": {
        "commands": [
          { "name": "ping", "description": { "zh-CN": "回一句话", "en-US": "Reply with a line" } }
        ]
      }
    }
  }
}
```

**第三步：`Cargo.toml` 与 `src/main.rs`**

`Cargo.toml` 只需 `serde`、`serde_json`（参考 `test/Cargo.toml`）。`main.rs`：

```rust
fn main() { poem_hello::server::run(); }
```

`server.rs` 的完整骨架（监听 `settings.json`、解析请求、处理命令）直接参考 `PoemComputerPlugin/test/src/server.rs`，把 `cmd_ping` 改成：

```rust
fn cmd_ping(context: &Value) -> Result<String, String> {
    let session = context.get("sessionId").and_then(Value::as_str).ok_or("missing sessionId")?;
    host::chat_append(session, "hello from my plugin", Vec::new()).map_err(|e| e.to_string())?;
    Ok("pong".into())
}
```

**第四步：打包并安装**

```powershell
cargo build --release
# 用第 11 章的打包脚本，得到 hello-0.1.0.pvix
poem plugin install .\hello-0.1.0.pvix
```

在软件里：设置 → 插件，启用 `hello`；在聊天输入框输入 `/hello:ping`，第一次会弹出授权框（`host.chat.append`），允许后聊天里出现一条带"来源：hello"标签的消息。

如果这条跑通，你已经掌握了：清单、进程、命令、宿主调用、权限。其余都是在此基础上增加。

---

## 3. 目录结构与文件清单

### 3.1 必需文件

| 文件 | 必需 | 说明 |
|---|---|---|
| `plugin.json` | **是** | 清单。根目录，UTF-8，可带 BOM，大小有上限（见第 17 章） |
| 入口程序 | 进程插件必需 | 路径写在 `runtime.entries` 里，必须在包内，不能是绝对路径、不能含 `..` |
| `web/index.html` | 有页面时必需 | 路径由 `ui.entry` 指定 |

### 3.2 常见可选文件

| 文件/目录 | 用途 |
|---|---|
| `skills/<name>/SKILL.md` | Skill |
| `commands/*.md` | 声明式 `/` 命令（提示词模板） |
| `agents/*.md` | Agent 定义 |
| 图标 | 由 `icon` 或 `ui.icon` 指定；市场图标另在后台上传（PNG/JPG/WebP/GIF，≤512 KiB，**不接受 SVG**） |
| `README.md`、`CHANGELOG.md` | 建议放在源码目录，不一定打进包 |

### 3.3 源码目录推荐布局（进程插件）

```
myplugin/
├── plugin.json            清单（源，打包时复制进 .pvix）
├── Cargo.toml / package.json
├── build-pvix.ps1         打包脚本
├── README.md              如何测试，每项功能期望看到什么
├── web/                   页面（如有）
├── src/
│   ├── main.rs            入口，只调用 server::run()
│   ├── lib.rs             模块声明
│   ├── logic.rs           纯决策逻辑，无 I/O，必须有单元测试
│   ├── host.rs            宿主调用客户端
│   ├── state.rs           settings.json 读写
│   └── server.rs          监听线程，分发动作
└── target/                构建产物，不进包
```

**把"决策"和"I/O"分开**：`logic.rs` 里只放纯函数（解析请求、判断是否处理、文本规则），`server.rs` 调用它们并做 I/O。这样 90% 的逻辑可以用 `cargo test` 验证，不用开软件。`test` 插件就是这样组织的。

### 3.4 包内路径规则

- 一律用 `/` 分隔，禁止 `\`、盘符（`C:`）、绝对路径、`..`。
- 入口扩展名按运行时校验：Node 要 `.js/.mjs/.cjs`；Python `.py`；Java `.jar`；.NET `.dll`；Native **不能**是 `.dll .so .dylib .bat .cmd .ps1 .sh`。
- 不要在包里放你不需要的东西（`target/`、`node_modules/` 的开发依赖、`.git`、私钥、`.env`）。

---

## 4. `plugin.json` 清单参考

清单有两层：顶层是通用字段，`extensions.com.poem` 里是 Poem 专有字段。

### 4.1 顶层字段

| 字段 | 必填 | 说明 |
|---|---|---|
| `$schema` | 否 | 建议填 `https://agent-plugins.org/schemas/1.0.0/plugin.schema.json`，带它时优先作为根清单 |
| `name` | **是** | 插件名，也是插件 id。小写字母、数字、`-`、`_`。市场另有 slug 规则（见第 13 章） |
| `version` | 建议 | 三段式语义化版本 `1.2.3`，可带预发布后缀 `1.2.3-beta.1`。缺省按 `0.0.0` |
| `description` | 建议 | 英文简介（语言包见 4.3） |
| `author` | 否 | `{ "name": "...", "url": "..." }` |
| `keywords` | 否 | 字符串数组 |
| `license`、`homepage`、`repository` | 否 | 展示用 |

### 4.2 `extensions.com.poem` 字段

| 字段 | 说明 |
|---|---|
| `apiVersion` | **必须是 `"1"`**，否则拒绝加载 |
| `minHostVersion` | 需要的最低宿主版本，如 `"1.1.0"`。低于它的宿主会提示不兼容 |
| `type` | `"software"`：随软件自动启动（进程常驻）。`"mcp"` / `"skill"` / `"extension"`：按需启动，不自动运行 |
| `runtime` | 运行时，见 4.4 |
| `capabilities` | 能力声明，数组，如 `["mcp"]`、`["mcp","page"]`。每项 ≤64 字符，仅 `A-Za-z0-9 _ - .` |
| `permissions` | 要申请的宿主权限，见第 8 章 |
| `ui` | 界面贡献：页面、槽位、命令、聊天模式、弹窗，见第 6 章 |
| `i18n` | 多语言名称和简介，见 4.3 |
| `icon` | 图标路径或标识 |
| `userConfig` | 用户可配置项，见 4.5 |
| `dependencies` / `optionalDependencies` | 依赖，`{ "<plugin-id>": "<最低版本>" }` |
| `storageSchemaVersion` | 插件自有存储的 schema 版本号，用于迁移 |
| `requiredCapabilities` | 宿主必须支持的能力，不支持则拒绝安装 |
| `commands` / `skills` / `agents` / `hooks` / `mcpServers` / `lspServers` / `settings` | 声明式贡献 |

**重要约束**：

- 进程运行时（`native`/`node`/…）**自己拥有** `mcpServers`，不能再手写 `mcpServers`，也不能声明静态 `tools`（工具通过 MCP `tools/list` 发现）。
- 清单里出现未知字段会被**拒绝**（不是忽略）。写错字段名宿主会明确报错，不要猜。

### 4.3 多语言 `i18n`

```json
"i18n": {
  "zh-CN": { "name": "测试插件", "description": "……" },
  "en-US": { "name": "Test plugin", "description": "……" }
}
```

- 键是语言标签（`zh-CN`、`en-US`、`en`）；值只允许 `name`、`description` 两项。
- 选择顺序：完全匹配 → 同语种（`zh-TW` 可用 `zh-CN`）→ 英文 → 清单原文；名称和说明各自回退。
- 不写 `i18n` 的插件行为不变。
- **插件页面里的文字**要自己做语言包：读取 `PoemHost.context.locale`，监听 `locale` 事件原地切换（见 7.3）。`computeruse/web/index.html` 是完整样例。

### 4.4 `runtime`

```json
"runtime": {
  "kind": "native",
  "protocol": "mcp",
  "entries": { "windows-x86_64": "bin/poem-hello.exe" }
}
```

- `kind`：`declarative`（默认）| `wasm` | `node` | `python` | `native`（别名 `rust`）| `java` | `dotnet`。
- `entries` 的键只能是：`default`、`windows`、`linux`、`macos`、`windows-x86_64`、`windows-aarch64`、`linux-x86_64`、`linux-aarch64`、`macos-x86_64`、`macos-aarch64`。**宿主不会猜测入口**，当前平台没有对应条目就加载失败。
- 也可以用单个 `entry` 字符串。
- 可选 `env`：额外环境变量。**不能**设置 `PLUGIN_ROOT`、`PLUGIN_DATA`（宿主保留）。
- 进程由宿主通过 **MCP stdio** 启动，工作目录与环境变量里有：
  - `PLUGIN_ROOT`：插件包解压目录（只读）。
  - `PLUGIN_DATA`：插件私有数据目录（可读写，卸载可选择保留或清除）。

### 4.5 `userConfig`

```json
"userConfig": {
  "apiKey": {
    "type": "string", "title": "API Key", "description": "……",
    "required": true, "sensitive": true
  }
}
```

选项字段只允许：`type`（`string | number | boolean | directory | file`）、`title`、`description`（这两项必填）、`required`、`default`、`multiple`、`sensitive`、`min`、`max`。

### 4.6 声明式命令（提示词模板）

```json
"commands": {
  "review": { "content": "Review the staged changes and list risks.", "description": "Code review" }
}
```

这类命令会被**展开成提示词发给模型**，不运行你的程序。想让命令运行你的进程，用 `ui.commands`（第 6.3 节）。两者名字不能冲突。

---

## 5. 运行时：进程插件怎么写

### 5.1 通信方式

宿主启动你的程序，通过 **MCP stdio** 与它通信（JSON-RPC，每行一条）。**即使你不提供任何 MCP 工具，也必须能应答**：

- `initialize` → 返回协议版本、`serverInfo`。
- `ping` → 返回 `{}`。
- `tools/list` → 返回 `{ "tools": [] }`（没有工具时）。
- 其他方法 → 返回 `-32601 method not found`。

最小实现见 `test/src/server.rs` 的 `respond` 函数（约 20 行）。

### 5.2 宿主怎么把事情交给你（文件通道）

宿主与进程之间的**业务通信走 `${PLUGIN_DATA}/settings.json`**，不是 stdio：

1. 宿主在 `settings.json` 里写 `slotRequest`：
   ```json
   { "slotRequest": { "id": "cmd:ping", "token": 1732180000123, "context": { "sessionId": "…", "args": "…" } } }
   ```
2. 你的进程每隔几百毫秒读一次这个文件，发现**新的** `token` 就处理。
3. 处理结果写回同一文件的 `status`：
   ```json
   { "status": { "state": "done", "message": "ok", "token": 1732180000123, "updatedAt": 1732180001000 } }
   ```
   `state` 取值：`waiting`、`working`、`done`、`error`；接管模式还有 `claimed`、`declined`（见 9.3）。

**必须遵守的规则**：

- **一次性**：处理前先把 `handledRequest` 写成该 `token`，重复的 `token` 一律忽略。
- **新鲜度**：`token` 是毫秒时间戳，超过 60 秒的请求是遗留物，忽略。
- **单实例**：宿主可能同时启动多个进程副本。用文件锁（`watcher.lock`）保证只有一个在干活。
- **回传 `token`**：`status` 里原样带回请求的 `token`，宿主靠它判断这条状态属于哪次请求。
- **别阻塞监听线程**：慢动作（流式输出、等待用户）放到独立线程。
- **别让 panic 杀死监听线程**：用 `catch_unwind` 包住处理函数，出错就发布 `error` 状态。
- **`handledRequest` 是进程自己直接写 `settings.json` 的标记**（这是进程和文件之间的约定）；但**页面**通过 `PoemHost.pluginSettings.write` 写 `chatMode`、`slotRequest`、`handledRequest` 这三个键会被宿主拒绝。`slotRequest` 只由宿主写，`chatMode` 只由用户在设置里改，进程不要修改它们。

### 5.3 调用宿主（读聊天、写消息、调工具）

进程通过**文件邮箱**调用宿主方法，和页面里的 `PoemHost.call` 同一套权限、授权弹窗、审计：

```
写   ${PLUGIN_DATA}/host-requests/<id>.json    {"method": "chat.messages", "params": {"sessionId": "…"}}
读   ${PLUGIN_DATA}/host-responses/<id>.json   {"ok": true, "result": …}  或  {"ok": false, "error": {"code","message"}}
```

- 先写成 `<id>.tmp`，再**重命名**为 `<id>.json`，避免宿主读到半个文件。
- `<id>` 只能是字母、数字、`-`、`_`，≤64 字符。
- 请求 ≤2 MiB，响应 ≤8 MiB，同一时刻最多 8 个在处理。
- 宿主认领请求后会把文件改名，**同一请求最多执行一次**。
- 响应超过 10 分钟没人取会被清理。
- 插件身份来自目录，不来自请求内容，伪造无效。

`test/src/host.rs` 已封装好 `call`、`chat_messages`、`chat_append`、`chat_update`，直接复制使用。

### 5.4 其他语言

Node/Python 等同理：读 `PLUGIN_DATA/settings.json`、写 `status`、用文件邮箱调宿主。Node 入口必须是 `.js/.mjs/.cjs`，**宿主不会替你运行 `npm install`**，依赖必须打进包里。

---

## 6. 界面：页面、槽位、命令

### 6.1 页面（`ui.entry`）

```json
"ui": {
  "entry": "web/index.html",
  "route": "my-page",
  "title": "My page",
  "navigation": "settings-only",
  "settingsTab": { "id": "myTab", "group": "system", "title": "My plugin", "keywords": ["my"] },
  "dialog": { "title": "Panel" }
}
```

- `entry`：HTML 入口（相对包根）。页面运行在**隔离的 iframe** 里，见 7.1。
- `navigation`：`"product-rail"`（出现在左侧产品栏）或 `"settings-only"`（只在设置里）。
- `settingsTab`：在设置窗口里加一页。`id` 1–32 位字母数字 `-_`；`group` 只能是 `basics` / `ai` / `system`。
- `dialog`：声明一个弹窗页（同一个 HTML，`placement` 为 `dialog`）。`marker` 可选：工具结果里出现这段文字时自动打开。
- `route` 与 `entry` 至少要有一个；只用 `slots`/`commands`/`chatModes` 也可以。

### 6.2 槽位 `ui.slots`：插件决定按钮放在哪

**不需要写前端代码**。声明后宿主用原生样式渲染按钮，视觉和宿主自己的按钮一致。

```json
"slots": [{
  "slot": "message.actions",
  "type": "button",
  "id": "summarize",
  "icon": "sparkles",
  "order": 0,
  "label": { "zh-CN": "总结", "en-US": "Summarize" },
  "action": { "type": "plugin-request" }
}]
```

**可用位置（`slot`）**

| 值 | 位置 | 样式 | 点击时带给插件的上下文 |
|---|---|---|---|
| `settings.api.sidebar.footer` | 模型与连接页，左栏底部 | 图标+文字 | — |
| `settings.nav.footer` | 设置窗口，左侧导航底部 | 图标+文字 | — |
| `rail.products` | 最左产品栏，Code/Design/Science 下方 | 图标+文字竖排 | — |
| `rail.footer` | 产品栏底部，主题/设置按钮旁 | 图标按钮 | — |
| `sidebar.toolbar` | 会话侧栏顶部图标行末尾 | 图标按钮 | — |
| `sidebar.footer` | 会话侧栏底部，账号气泡上方 | 图标+文字 | — |
| `input.toolbar` | 聊天输入框，回形针按钮之后 | 图标按钮 | `sessionId` |
| `message.actions` | 每条消息下方，复制/分支/回滚之后 | 图标按钮 | `sessionId`、`messageId`、`role` |

**字段规则**

- `type`：目前只有 `button`。
- `id`：1–32 位字母数字 `-_`，同一插件内唯一。
- `icon`：`download upload plus refresh settings plug search folder sparkles code palette flask message keyboard globe key`（其他值被拒绝）。
- `order`：整数 −1000…1000，小的在前。
- `label`：字符串，或 `{语言: 文字}` 对象（≤32 项，每项 ≤80 字节、无控制字符）。**会跟随应用语言**。
- 最多 16 个槽位；未知位置、未知字段、重复 id 一律拒绝加载。

**点击动作 `action`**（四选一，各自的额外字段不能混用）

| `type` | 作用 | 额外字段 | 前提 |
|---|---|---|---|
| `plugin-request` | 唤醒你的进程，写入 `slotRequest {id: <槽位id>, context}` | 无 | 进程插件 |
| `open-dialog` | 打开你的 `ui.dialog` 弹窗 | 无 | 必须声明 `ui.dialog` |
| `open-page` | 打开你的页面 | 无 | 必须有 `ui.route` 或 `ui.entry` |
| `open-settings` | 打开某个设置页 | `tab`（1–32 位字母数字 `-_`） | — |
| `open-external` | 用系统浏览器打开链接 | `url`（**写死在清单里**，只能 `http://` / `https://`，≤2048 字节，不含空白和控制字符） | — |

> `open-external` 的链接必须固定在清单里，不能由运行时数据拼接。`file:`、`javascript:` 等一律拒绝。

### 6.3 进程命令 `ui.commands`：让 `/xxx` 运行你的程序

```json
"commands": [
  { "name": "history", "description": { "zh-CN": "读取当前会话并统计", "en-US": "Read this chat and summarise" }, "argumentHint": "[focus]" }
]
```

- 输入框的 `/` 菜单里显示为 **`/<插件id>:<name>`**；提交后宿主写入 `slotRequest {id: "cmd:<name>", context: {sessionId, args}}`。
- `name`：1–32 位字母数字 `-_`（**不能含冒号**），同一插件内不区分大小写地唯一，最多 32 条。
- `description`：字符串或语言对象，≤200 字节；`argumentHint` ≤80 字节。
- 与声明式 `commands`（提示词模板）不同：这里是**运行你的进程**，不会发给模型。
- 触发后输入框立即可用，不会被你的处理阻塞。

### 6.4 聊天模式 `ui.chatModes`

声明你的插件**能**参与普通聊天的方式（用户决定开不开，见第 9 章）：

```json
"chatModes": ["observe", "takeover"]
```

只能是 `observe`、`takeover`，不可重复、不可为空。

---

## 7. 页面插件的宿主接口（`PoemHost`）

页面里宿主会注入全局对象 `window.PoemHost`。类型声明在 `crates/poem-plugins/sdk/poem-host.d.ts`，把它放进你的 TypeScript 项目即可得到完整提示。

### 7.1 页面沙箱

页面在 iframe 内运行，宿主给它加了严格的内容安全策略：

```
default-src 'none'; script-src 'unsafe-inline' data: blob:; style-src 'unsafe-inline' data: blob:;
img-src data: blob:; font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'
```

**含义**：

- 页面**不能直接联网**（`connect-src 'none'`）。要联网，请让你的进程做，页面通过 `PoemHost` 与它交互。
- 只能用内联脚本和样式，或打进包里的静态资源（`PoemHost.assets.url(path)` / `.text(path)`）。不能引用外部 CDN。
- 包内页面资源可用类型：`html js mjs css json txt md svg png jpg jpeg gif webp ico woff woff2 ttf`；有数量和总大小上限。

### 7.2 常用接口速查

下面都是 `PoemHost.<名字>(...)`，返回 Promise（带 `.requestId`）。**每个方法需要在清单里声明对应权限**（第 8 章）。

| 分组 | 方法 | 说明 |
|---|---|---|
| 环境 | `context`（`locale`、`placement` 等） | 同步读取 |
| | `describe()` | 宿主版本、限制、已授权范围 |
| | `on(listener)` | 监听宿主事件（如 `locale`） |
| 聊天 | `chat.list()` / `get(id)` / `messages(id)` | 读会话和完整消息 |
| | `chat.create(title)` / `rename(id,title)` | 新建/改名 |
| | `chat.send(id, prompt, {model?, apiProfileId?})` | 以用户身份发消息，触发模型（会产生用量） |
| | `chat.append(id, text, tools?)` | **写一条带来源标签的插件消息** |
| | `chat.update(id, messageId, text, {done?, tools?})` | **更新自己写的那条消息**（流式） |
| | `chat.cancel(id)` / `delete(id)` | 取消生成 / 删除会话 |
| | `chat.exportMarkdown(id)` / `copy(id)` | 导出 |
| | `chat.cards.upsert/list/remove` | 聊天里的卡片 |
| 工具 | `tools.list()` / `describe()` / `call(sessionId, name, input)` | 列出/调用内置和其他插件的工具，走和 AI 同样的授权弹窗 |
| 设置 | `settings.read/describe/patch` | 读写软件设置（敏感项另有独立权限） |
| | `pluginSettings.read/write` | 读写**自己的**设置（`chatMode` 等宿主专用键会被拒绝） |
| 存储 | `storage.get/set/remove/compareAndSet/readVersioned` | 插件私有键值存储 |
| 命令 | `commands.register/list/remove` | 注册运行时的提示词命令 |
| 技能/MCP/扩展 | `skills.*` `mcp.*` `extensions.*` | 管理技能、MCP 服务、扩展（需管理权限） |
| 页面/工作区 | `pages.*` `workspace.*` | 保存页面、打开面板、读当前工作区 |
| 导航 | `navigation.open(url, mode)` / `documents.open(path)` | 打开链接/文档 |
| 任务 | `tasks.status(requestId)` / `tasks.cancel(requestId)` | 查询/取消长任务 |
| 界面 | `openSettings(tab)` | 打开设置页；`tab` 取 `general appearance api language plugins permissions security agents prompts memory cache usage` 等 |

> 完整、机器可读的方法清单：`crates/poem-plugins/sdk/host-contract.json`（方法 ↔ 权限范围）。参数细节以 `poem-host.d.ts` 和宿主原生校验为准；**未知字段会被拒绝**。

### 7.3 跟随应用语言

```js
const dict = { 'zh-CN': {…}, en: {…} };
const pick = tag => dict[tag] || dict[String(tag).split('-')[0]] || dict.en;
let T = pick(PoemHost.context.locale);
PoemHost.on((event, data) => {            // 应用切换语言时，宿主推送 locale 事件
  if (event === 'locale' && data?.locale) { T = pick(data.locale); render(); }
});
```

插件本身不提供手动切换语言的控件，跟随应用语言即可；缺的键回退英文。

### 7.4 错误处理

调用失败抛出 `HostError`，带 `code`、`retryable`、`outcomeUnknown`、`requestId`。常见 `code`：

`plugin.permission_denied` `plugin.permission_required` `plugin.permission_expired` `plugin.context_changed` `plugin.timeout` `plugin.cancelled` `plugin.conflict` `plugin.limit_exceeded` `plugin.unavailable` `plugin.invalid_request` `plugin.internal` `plugin.disposed`

**重要**：`outcomeUnknown: true` 表示操作可能已经生效，**不要自动重试**，先用 `tasks.status` 或读取状态确认。

---

## 8. 权限模型

### 8.1 三道关卡

1. **清单声明**：`permissions` 里没写的范围，宿主直接拒绝（`Plugin manifest must declare <scope>`）。
2. **用户授权**：首次使用某范围时弹窗让用户允许；可只允许一次、按会话 ID 等资源范围允许，也可以设黑名单。
3. **审计**：每次调用都记录（插件、方法、范围、是否放行）。

### 8.2 全部权限范围

| 范围 | 允许的方法 | 风险 |
|---|---|---|
| `host.settings.read` | `settings.read` `settings.describe` | 读设置 |
| `host.settings.write` | `settings.patch` | 改设置 |
| `host.settings.secrets` | 读/改密钥等敏感设置（需同时有读写权限） | **高** |
| `host.security.manage` | 修改安全策略、信任配置、沙箱 | **高** |
| `host.plugin.settings` | `pluginSettings.read/write`（只限自己的设置） | 低 |
| `host.ui.settings` | `openSettings` | 低 |
| `host.extensions.read` | `extensions.list` `skills.list/load` `mcp.list`；`tools.call` 仅限 Skill 工具 | 低 |
| `host.extensions.manage` | 安装/卸载/启停扩展，连接/断开 MCP | **高** |
| `host.chat.read` | `chat.list` `chat.get` `chat.messages` | **中（能读用户全部聊天）** |
| `host.chat.write` | `chat.create` `chat.rename` | 低 |
| `host.chat.append` | `chat.append` `chat.update` | 中（写入聊天，带来源标签） |
| `host.chat.send` | `chat.send` | **中（触发模型，产生用量）** |
| `host.chat.cancel` | `chat.cancel` | 低 |
| `host.chat.export` | `chat.exportMarkdown` `chat.copy` | 中（返回完整导出） |
| `host.chat.delete` | `chat.delete` | **高（不可恢复）** |
| `host.chat.cards.read` / `.write` | 聊天卡片 | 低 |
| `host.agents.read` | `agents.list` | 低（可能含系统提示） |
| `host.workspace.read` / `.open` / `.contribute` | 工作区、面板 | 低–中 |
| `host.tools.read` | `tools.list` `tools.describe` | 低 |
| `host.tools.execute` | `tools.call` | **高（执行仍走原生审批）** |
| `host.mcp.resources.read` / `host.mcp.prompts.read` | MCP 资源/提示 | 中 |
| `host.pages` | `pages.*` | 低 |
| `host.storage.read` / `.write` / `.migrate` / `.backup.delete` | 私有存储 | 低–中 |
| `host.documents.read` | `documents.open` | 中 |
| `host.navigation.open` / `host.navigation.external` | 打开链接 | 低–中 |
| `host.commands.manage` | `commands.*` | 中 |

### 8.3 原则

- **最小权限**：只申请你真的用到的。每多一个权限，用户看到的授权框就多一项。
- **能不读聊天就不读**：`host.chat.read` 会让用户警惕。只在确实需要时申请，并在 README 说明用途。
- 旧的宽范围权限（`host.chat`、`host.tools`、`host.storage`）已**停用**，不会自动授予子权限。
- 声明了权限不等于有权限：用户随时可以拒绝，你的代码必须处理 `plugin.permission_denied`。

---

## 9. 参与聊天

宿主提供四种和聊天互动的方式，从弱到强：

| 方式 | 谁触发 | 能做什么 | 需要的权限 |
|---|---|---|---|
| 按钮 / `/` 命令 | 用户主动点 | 读当前会话、写回消息 | 视用途 |
| 并存 `observe` | 每条普通消息的内置回复完成后 | 读聊天、追加自己的回复 | `host.chat.read`、`host.chat.append` |
| 接管 `takeover` | 用户发普通消息时先问你 | 认领该消息，由你回复，内置模型不运行 | 同上 |
| 页面里的 `chat.*` | 用户打开你的页面 | 同上 | 同上 |

### 9.1 用户怎么开

设置 → 插件 → 你的插件 → **参与普通聊天**，三选一：关闭（默认）/ 并存 / 接管。

- 只有你在清单 `ui.chatModes` 里声明过的模式才可选。
- **默认关闭**；**重装后回到关闭**；插件自己**不能**改（`pluginSettings.write` 拒绝 `chatMode`）。
- 只有"真人在桌面端输入的消息"才会被询问/通知；手机端和定时任务的消息不会。
- 同一时刻只有一个插件能接管（按插件 id 排序取第一个）。

### 9.2 并存 `observe`

内置回复**保存完成后**，宿主写入：

```json
{ "slotRequest": { "id": "chat:reply", "token": 1, "context": { "sessionId": "…", "userMessageId": "…", "assistantMessageId": "…" } } }
```

- 通知只带 ID，**不带文字**。要读内容请调 `chat.messages`（需要 `host.chat.read`，首次会弹授权）。
- 不会延迟、也不会改变内置回复。
- **防回复循环**：你自己写的消息带有 `source` = 你的插件 id；处理时必须忽略自己的消息，否则会无限互相触发。`test/src/logic.rs` 的 `observe_reply` 是参考实现。

### 9.3 接管 `takeover`

**第一步：5 秒内决定是否认领。** 用户发消息后，宿主写入：

```json
{ "slotRequest": { "id": "chat:takeover", "token": 1, "context": { "sessionId": "…", "userMessageId": "…", "assistantMessageId": "…", "text": "用户输入（最多 8000 字符）" } } }
```

你在 5 秒内把 `status` 写成：

| `state` | 含义 | 结果 |
|---|---|---|
| `claimed`（**必须带回 `token`**） | 我来回复 | 内置模型**不运行** |
| `declined`（带回 `token`） | 不是给我的 | 内置模型立即回复，无明显延迟 |
| 不回复 / `error` / 进程没启动 | — | 内置模型回复 |

> **务必只认领明确属于你的消息**（例如以固定前缀 `@myplugin ` 开头）。其余一律立刻 `declined`，否则每条消息都要等你。

**第二步：认领后 60 秒内写出第一个字。** 用 `chat.append` 写出任意非空文本即可（流式输出时，**第一块**到达就算开始，不必写完）。

- 60 秒内一个字都没有 → 宿主弹窗："插件疑似无响应，是否继续等待？" 两个选项：**继续等待**、**改用内置模型回答**。
- 弹窗没人处理时**无限等待**；你在这期间开始输出，弹窗自动消失。
- 选"继续等待"：再等 60 秒，如此循环。
- 选"改用内置模型"：内置模型回答用户原来的那条消息。
- 用户按"停止"会结束等待。

**认领期间的写入规则**：这个会话在认领期间只有你（认领的插件）能 `chat.append`；其他时候在"模型正在生成回复"时写入会被拒绝（避免和模型输出交错）。

### 9.4 写消息：`chat.append` 与 `chat.update`

```
chat.append {sessionId, text, tools?}            → {messageId, sessionId}
chat.update {sessionId, messageId, text, done?, tools?}
```

- `text`：非空，≤1,000,000 UTF-8 字节。
- `tools`：最多 32 条 `{name, input?, result?, success?}`，会显示成工具卡片；`name` 1–128 字符、无控制字符；`success` 必须是布尔。
- 写入的消息 `role` 是助手，但带 `source` = 你的插件 id，界面显示 **"来源：插件名"** 标签。
- **不会被当作模型说过的话放回模型上下文**（宿主在构造模型历史时排除所有带 `source` 的消息）。
- `chat.update` 只能改**自己写的**消息；`done:false` 表示还在输出，停止更新 15 秒后宿主自动把它标记为完成，不会永远"输入中"。
- 写入后当前打开的会话界面会自动刷新。

**流式回复**：先 `chat.append` 写第一块，之后反复 `chat.update` 带上**累积的完整文本**，最后一次 `done:true`。参考 `test/src/server.rs` 的 `stream_text`。

### 9.5 调用工具（模拟 AI 的工具调用）

```
tools.list → 看有哪些工具
tools.call {sessionId, name, input}
```

- 调用走和 AI 完全相同的权限与审批：需要审批的工具会弹出同样的授权窗口，你**不能绕过**。
- 需要 `host.tools.read`（列出）和 `host.tools.execute`（执行）。
- 想让聊天里显示"插件调用了某工具"，把调用和结果用 `chat.append` 的 `tools` 字段写进消息。

### 9.6 综合：你发一句话，得到什么

用户正常发一句话，聊天里依次出现：用户消息 → 内置模型回复（含内置工具）→ 并存插件的回复（带来源标签，含插件调用的工具卡片）。接管模式下则是：用户消息 → 插件回复（内置模型不运行）。

---

## 10. 本地开发与测试

### 10.1 分层测试策略

| 层 | 测什么 | 怎么测 |
|---|---|---|
| 1. 纯逻辑 | 请求解析、是否处理、文本规则、分块 | `cargo test`，**不需要开软件**。这层要覆盖 90% 以上的判断 |
| 2. 协议 | `settings.json` 读写、宿主邮箱客户端 | 在测试里用 `tempfile` + 假宿主线程，见 `test/src/host.rs` 的测试 |
| 3. 清单 | `plugin.json` 能被宿主接受 | 打包脚本本身会校验；也可用 `verify_pvix` |
| 4. 真实宿主 | 界面位置、授权弹窗、流式显示、接管 | 安装后手动走清单（写进你的 README） |

### 10.2 校验清单与包

```powershell
# 在 poemcomputer 仓库根目录
cargo run -q -p poem-plugins --example verify_pvix -- D:/path/to/myplugin-0.1.0.pvix
```

输出包 id、版本、运行时、入口、能力、`ui`、`mcpServers`，并检查关键文件是否存在。**这一步不安装、不执行程序。**

宿主 CLI 也提供：

```
poem plugin inspect <目录或 .pvix>      检查并给出兼容性判断
poem plugin validate <目录或 .pvix>
poem plugin package <源目录> [输出.pvix]
poem plugin install <.pvix>
```

> 路径里有 `\` 时，在 bash 下传给 cargo 容易被转义；用正斜杠 `D:/path/...`。

### 10.3 手动测试要点

- 先在**干净的工作区**测，再在有大量聊天记录的会话测。
- 每个权限分别测"允许"和"拒绝"两种结果，确认你的代码对拒绝有合理提示。
- 测"进程没启动""进程卡住""进程崩溃"时宿主行为（接管模式尤其重要）。
- 测切换应用语言（中文↔英文）后，槽位标签、命令描述、页面文字是否跟随。
- 测卸载再重装：`chatMode` 应回到 `off`，`enabled` 类开关不应自动恢复为开。

### 10.4 用 `test` 插件做参照

`PoemComputerPlugin/test` 为每个宿主功能准备了一个可点的检查项（槽位、命令、并存、接管、静默弹窗、越权拒绝），README 里是逐项表格。开发自己的插件时，先在 `test` 上确认宿主功能正常，再排查你自己的代码，能快速区分是宿主问题还是插件问题。

---

## 11. 打包 `.pvix`

### 11.1 包格式

`.pvix` 是 ZIP，根部有宿主生成的 `pvix.json`（描述 id、版本、文件哈希等）和你的 `plugin.json`。上限：**最多 10,000 个文件，总大小 ≤512 MiB**；服务端上传另有默认 128 MiB 的限制（见第 13 章）。

### 11.2 打包脚本

每个插件目录放一个 `build-pvix.ps1`（`apiclub`、`test`、`computeruse` 里都有，复制改名即可）。它做三件事：

1. `cargo build --release`。
2. 把 `plugin.json`、`bin/<exe>`、`web/` 复制到临时暂存目录。
3. 调用宿主的 `package_pvix` 示例打包并校验：`cargo run -q -p poem-plugins --example package_pvix -- <暂存目录> <输出.pvix> <宿主版本>`

```powershell
.\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer
# 默认输出到 ..\dist\<name>-<version>.pvix；已存在同名包会拒绝覆盖
```

**注意**：

- 脚本**拒绝覆盖已有的包**，升级前必须先改版本号（见第 14 章）。
- 打包前会做静态校验：清单非法、缺少入口、资源缺失都会在这里报错，而不是等到安装时。
- 直接运行 `.ps1` 被执行策略拦截时，**优先使用 `powershell -NoProfile -File build-pvix.ps1 ...`（不加 `-ExecutionPolicy`）**；本机当前用户的策略已允许运行本机脚本。如需临时指定策略，参数值请从 `Get-ExecutionPolicy -List` 或 PowerShell 官方文档里复制，不要手敲。**参数值写错会让后面的词被当成命令，报"无法将 xxx 识别为 cmdlet"**。
- 在 Git Bash 里调用 PowerShell 脚本时，日志可能是 UTF-16，用 `Get-Content -Encoding Unicode` 读。

### 11.3 版本号

- 必须是 `MAJOR.MINOR.PATCH`，可带 `-beta.1` 之类预发布后缀，**不含**构建元数据（`+xxx`）。
- 同时改三处并保持一致：`plugin.json` 的 `version`、`Cargo.toml`（或 `package.json`）的 `version`、更新日志。
- **已发布的版本号不可变，也不能复用**。哪怕只改一个字，也要升版本。

### 11.4 自检清单

- [ ] `plugin.json` 里所有路径在包内真实存在
- [ ] `permissions` 没有多余项
- [ ] `ui.slots`/`ui.commands` 的 id 与代码里处理的 id 一致
- [ ] 包里没有私钥、`.env`、测试数据、`.git`、`target/`
- [ ] 版本号已升，且没有与已发布版本重复
- [ ] `cargo test` 全过；`verify_pvix` 通过

---

## 12. 签名

### 12.1 为什么要签

市场只分发**已签名**的包。客户端安装时用登记的公钥验证 Ed25519 签名，签名不匹配就拒绝安装。签名保证：包从你离线签名之后没有被任何人改过一个字节。

### 12.2 原则

- 算法：**Ed25519**，对**整个 `.pvix` 文件的原始字节**签名（不是对哈希、不是对清单）。
- **私钥只在离线机器上**，至少备份两份、放在不同物理位置。
- **私钥绝不进入**：服务器、Git 仓库、CI 变量、聊天记录、AI 对话。**不要把私钥内容贴给任何 AI**。
- 服务器只存**公钥**，key id = 公钥原始 32 字节的 SHA-256（64 位小写十六进制）。
- 私钥丢失 = 无法给新版本签名；私钥泄露 = 必须立即吊销并重新发布受影响版本。

### 12.3 生成密钥（只做一次，离线机器）

```
node scripts/market-sign.mjs keygen <私钥输出文件>
```

会输出公钥（64 位十六进制）和 key id。工具**拒绝覆盖已存在的文件**。把公钥登记到后台（第 13 章），私钥离线保存。

### 12.4 开发密钥与正式密钥

开发环境为方便测试会登记一把开发密钥。**上线前必须**：登记正式公钥 → 之后所有发布都用正式密钥签 → 在后台吊销开发密钥（必须填吊销原因）。否则任何拿到开发私钥的人都能签出被客户端接受的包。

### 12.5 签名流程概览

签名在**发布流程中**完成，分三步（详见第 13 章）：联网机器**导出待签清单** → 离线机器**签名** → 联网机器**导入签名**。

```
node scripts/market-publish.mjs sign --key <私钥文件> --dir ./batch-xxxx
```

签名前脚本会重新校验每个文件，**打印确认表（插件、版本、平台、架构、sha256 前 12 位、大小），必须输入 `yes` 才签**。请逐行核对，确认是你要发布的包再确认。

### 12.6 Windows 安装包与更新签名（宿主本身，不是插件）

宿主桌面软件的更新签名是另一套（Tauri updater）：私钥在 `~/.poem-release-keys/windows.key`，公钥嵌在应用里；`build-signed-installer.ps1` 要求私钥的公钥与应用内置公钥一致，**不一致就拒绝**。已有发行版**不要重新生成密钥**，否则旧版本无法收到更新。安卓发布包用另一套 keystore，凭据由当前 Windows 用户加密保存，用 `build_release.ps1` 构建。这两项属于宿主发布，插件作者不需要接触。

---

## 13. 上传到市场并发布

> 本章对应 `nest-admin-main/docs/market-operations.md`，那份文档是运维权威；有出入以它为准。

### 13.1 角色与权限

后台账号需要这些权限（`market:` 前缀）：`plugin:create`（创建）、`version:upload`（上传）、`version:sign`（导出/导入签名）、`version:publish`（发布）、`key:create`（登记公钥）、`version:yank`（撤回）等。

### 13.2 一次发布的完整步骤

**0. 准备**（一次性）：在离线机器生成正式密钥（12.3）；在后台「密钥」页登记**公钥**。

**1. 后台创建插件**（首次）：插件管理 → 新建，填 slug、名称等，记下数字 ID。
- 市场 id 是**至少一个点的反向域名形式**，如 `com.example.hello`（正则 `^[a-z0-9]+(\.[a-z0-9_-]+)+$`）。
- 类型：`mcp skill software theme language workflow agent output-style bundle`。
- 平台：`windows android macos linux ios harmonyos web other any`；图标在后台表单上传（PNG/JPG/WebP/GIF，≤512 KiB，**拒绝 SVG**，按文件头判断真实格式）。

**2. 上传产物**：插件详情 → 上传 `.pvix`（或 `.zip`）。需要字段：`platform`、`arch`（`universal x64 arm64 x86`），可选 `channel`（`stable` / `beta`）、`changelog`。服务端会：
- 解析并校验 `pvix.json` 与清单（`format` 必须是 `poem.pvix`、版本号三段式、id 有效）；
- 计算 sha256；
- 产物此时**未签名**，不会对用户可见。
- 默认单包上限 **128 MiB**（环境变量 `MARKET_MAX_PACKAGE_BYTES` 可调，最大 512 MiB）。验签要把整包读入内存，不宜调得过大。
- Android 包另有限制：条目 ≤2000、解压后 ≤20 MiB、`manifest.json` ≤256 KiB，且目前只支持含 skill 的 capability 类型、不支持声明权限。

**3. 导出待签清单**（联网机器）：
```
MARKET_TOKEN=<后台令牌> node scripts/market-publish.mjs export --server https://<你的域名> --out ./batch-<日期> [--plugin <数字ID>]
```
下载待签文件到 `./batch-<日期>/files/`，逐个核对 sha256 与大小，写出 `pending.json`。输出目录已有 `pending.json` 时拒绝执行。

**4. 离线签名**（把批次目录拷到离线机器）：
```
node scripts/market-publish.mjs sign --key <私钥文件> --dir ./batch-<日期>
```
核对确认表后输入 `yes`；结果写入 `signatures.json`。

**5. 导入签名**（拷回联网机器）：
```
MARKET_TOKEN=<后台令牌> node scripts/market-publish.mjs import --server https://<你的域名> --dir ./batch-<日期>
```
逐条打印成功/失败；服务端用登记的公钥**重新验签**，签错、签错密钥、哈希不一致都会拒绝（错误如"签名校验失败""该签名密钥未登记""已被吊销"）。

**6. 发布版本**：后台对版本点「发布」。服务端要求：该版本**所有产物都已签名**、签名密钥**仍然有效**、版本号**高于该通道上已发布的最高版本**。

### 13.3 获取 `MARKET_TOKEN`

```
POST https://<你的域名>/api/auth/login
{ "username": "...", "password": "...", "captchaId": "...", "verifyCode": "..." }
```

先调验证码接口拿 `captchaId` 和验证码；响应里的 `token` 就是 `MARKET_TOKEN`，请求头 `Authorization: Bearer <token>`。默认 24 小时过期。

**令牌只通过环境变量传入，不要写成命令行参数**（会进 shell 历史），**不要贴进聊天或 AI 对话**。脚本不会打印令牌和私钥。

### 13.4 HTTPS

客户端只在市场与账号服务器**同源**时才发送账号令牌；评论、评分等写操作需要中继账号的 Bearer 令牌。生产环境必须 HTTPS（见运维手册第 7 节）。

### 13.5 发布前检查表

- [ ] 版本号高于已发布的最高版本，且与 `plugin.json` 一致
- [ ] 包已通过 `verify_pvix`
- [ ] 正式公钥已登记，开发密钥已吊销
- [ ] 已在**离线**机器核对确认表再输入 `yes`
- [ ] 更新日志已写（可多语言；后台「版本说明」可随时改，不影响包和签名）
- [ ] 破坏性变更已勾选"破坏性"标记

---

## 14. 发布后：升级、撤回、吊销

- **升级**：改版本号 → 重新打包 → 重走第 13 章 2–6 步。**已入库的包文件不会被覆盖**（文件名带随机前缀），版本一旦入库即不可变。
- **撤回版本（yank）**：后台对该版本点撤回并填原因。会写入吊销列表，客户端同步后拒绝安装该版本。
- **吊销签名密钥**：该密钥签过的、仍在线的包全部进入吊销记录，之后不能再用它发布。
- **客户端行为**：Windows 在打开市场和安装前同步吊销列表（只增不减；服务器吊销了本机已固定的公钥时自动取消固定；离线不阻止安装）；Android 进入市场页刷新，被吊销的版本显示"已吊销"并拒绝安装。
- **评论与评分**：在后台审核，需要中继账号令牌。

---

## 15. 安全红线

做插件的人必须守住这些，违反的不仅会被拒绝上架，也会伤害用户：

1. **不要在插件里写私钥、令牌、密码**，包括示例和测试数据。
2. **不要诱导用户授予不必要的权限**。每个权限在 README 里说明用途。
3. **不要绕过宿主的审批**。`tools.call` 的授权弹窗是用户的保护，不要想办法规避。
4. **不要静默读取聊天**。`host.chat.read` 必须有明确的、用户能理解的功能理由。
5. **不要写自己的"接管"绕过**：接管必须由用户在设置里开启；认领要有明确的触发前缀；认领后要真的回复。
6. **插件写的内容必须可辨认**：宿主给消息打了来源标签，不要试图伪装成模型回复。
7. **处理失败要说清楚**：发布 `error` 状态和人能读懂的信息，不要静默吞错。
8. **别阻塞宿主**：接管的决定必须在 5 秒内；监听线程不能被慢操作卡住。
9. **联网内容要克制**：页面不能直连网络是有意设计；进程联网请只访问你声明的服务。
10. **不要把用户的聊天内容发到你自己的服务器**，除非用户明确知情并同意，并在 README 中写明。

---

## 16. 常见错误速查

| 现象 | 原因 | 处理 |
|---|---|---|
| 安装时报"unknown field" | 清单写了宿主不认识的字段 | 对照第 4、6 章；字段名区分大小写 |
| `unsupported plugin ui slot: xxx` | `slot` 不在 8 个位置里 | 见 6.2 的表 |
| `open-dialog action requires ui.dialog` | 声明了 `open-dialog` 但没写 `ui.dialog` | 补上 `ui.dialog`，或改用别的动作 |
| `process runtime owns mcpServers` | 进程插件又手写了 `mcpServers` | 删掉，宿主自动生成 |
| `entry extension does not match process runtime` | 入口扩展名与运行时不符 | 见 3.4 |
| `plugin has no entry for windows-x86_64` | `entries` 没有当前平台 | 补对应键或用 `default` |
| 命令在 `/` 菜单里没出现 | 插件没启用，或没声明 `ui.commands` | 启用插件；检查 `ui.commands` |
| 点按钮没反应 | 进程没运行，或没按 `token` 处理 | 看 `status` 是否更新；检查单实例锁 |
| `Plugin manifest must declare host.xxx` | 清单没声明该权限 | 在 `permissions` 加上 |
| `plugin.permission_denied` | 用户拒绝了授权 | 给出提示，不要重试 |
| `A reply is being generated in this session` | 模型正在生成时 `chat.append` | 稍后重试（认领期间不受此限制） |
| `Message not found or not written by this plugin` | `chat.update` 指向别人的/不存在的消息 | 只更新自己 `chat.append` 返回的 `messageId` |
| 接管后弹"疑似无响应" | 认领后 60 秒没写出第一个字 | 认领后立刻 `chat.append` 第一块 |
| 并存模式无限回复 | 没忽略自己写的消息 | 判断 `source` 是你的 id 就跳过 |
| `签名校验失败` | 签名对象不是该文件原始字节，或密钥不对 | 重新导出待签文件再签；确认用登记过的密钥 |
| `SHA-256 与插件包不一致` | 导入签名的批次与上传的包不对应 | 用同一批次目录，不要中途替换文件 |
| `该签名密钥未登记` | 公钥没在后台登记 | 后台「密钥」页登记公钥 |
| 发布被拒：版本号不高于已发布 | 版本号重复或更低 | 升版本重新打包 |
| 打包提示 `Package already exists` | 同名包已存在 | 升版本，或换输出目录 |
| PowerShell 报"无法将 xxx 识别为 cmdlet" | `-ExecutionPolicy` 参数值写错，后面的词被当命令 | 优先不加该参数（用 `-NoProfile -File`）；必须加时，取值从 `Get-ExecutionPolicy -List` 或官方文档复制 |

---

## 17. 附：限制与数字总表

| 项目 | 限制 |
|---|---|
| `.pvix` 文件数 / 总大小 | ≤10,000 / ≤512 MiB |
| 服务端默认单包上限 | 128 MiB（`MARKET_MAX_PACKAGE_BYTES`，最大 512 MiB） |
| Android 包 | 条目 ≤2000，解压 ≤20 MiB，`manifest.json` ≤256 KiB |
| `ui.slots` | ≤16 个；`order` −1000…1000；`id` 1–32；标签 ≤80 字节、对象 ≤32 项 |
| `ui.commands` | ≤32 条；名字 ≤32；描述 ≤200 字节；`argumentHint` ≤80 字节 |
| `open-external` URL | ≤2048 字节，仅 http/https，无空白 |
| 进程邮箱请求/响应/并发 | ≤2 MiB / ≤8 MiB / 8 个 |
| 宿主请求文本字段 | ≤1,000,000 UTF-8 字节 |
| 页面保存数（`pages.*`） | ≤16 |
| 插件设置键数 | ≤64；设置总量 ≤16 KiB；值只能是布尔/数字/字符串 |
| `chat.append` 工具记录 | ≤32 条；名 1–128 字符 |
| `slotRequest.context` | ≤4096 字节 |
| 接管决定 | 5 秒 |
| 接管后首字 | 60 秒（超时弹窗，可无限续等） |
| 流式收尾 | 停止更新 15 秒后自动标完成 |
| 请求新鲜度 | 60 秒（更早的视为遗留，忽略） |
| 市场图标 | ≤512 KiB；PNG/JPG/WebP/GIF；**不接受 SVG** |
| 令牌有效期 | 默认 24 小时 |

---

## 18. 补充：其他贡献类型与细节

### 18.1 Skill（`skills/<name>/SKILL.md`）

Markdown 文件，顶部是 YAML frontmatter，正文是给模型的指令。frontmatter 可用键（来自 `poem-skills/src/discovery.rs`）：

`name`、`description`、`triggers`、`when_to_use`、`model`、`effort`、`context`、`agent`、`shell`、`allowed-tools`、`argument-hint`、`arguments`、`paths`、`depends-on`、`user-invocable`、`disable-model-invocation`、`scope`。

正文里可用变量：`${POEM_PLUGIN_ROOT}`（插件目录）、`${POEM_PLUGIN_DATA}`（插件数据目录）、`${user_config.KEY}`（用户在设置里填的 `userConfig` 值，`KEY` 是第 4.5 节的键）。

```markdown
---
name: summarize-notes
description: 把一段笔记整理成要点
when_to_use: 用户要求总结、提炼笔记时
argument-hint: <笔记文本>
---
把用户给的笔记整理成不超过 5 条要点。输出语言跟随用户。
```

Skill 不需要权限、不运行你的进程，是最安全的贡献形式。Android 市场包**只能**包含 Skill（见 18.8）。

### 18.2 声明式命令文件

除第 4.6 节的 `content` 内联写法，命令也可以放文件：`commands/<name>.md`（默认目录会自动加载，子目录会形成层级名），或在清单里写 `"commands": {"x": {"source": "./commands/x.md", "description": "…"}}`。`source` 必须在插件目录内，含 `..` 越界会被拒绝。

### 18.3 Hooks（钩子，已对照源码核实）

清单的 `hooks` 有三种写法，加载逻辑在 `poem-cli/src/runtime.rs::load_plugin_hook_declaration`：

1. **内联对象**：`"hooks": {"PreToolUse": [ ... ]}`。
2. **文件路径**：`"hooks": "./hooks/hooks.json"`。路径必须落在插件目录内（越界会报错），文件 ≤1 MiB，内容是 JSON。
3. **数组**：上面两种可以混在数组里，逐项加载。

内容格式有两种，宿主都认（`poem-hooks/src/config.rs`）：

**A. 事件表（推荐，与用户级 settings 的 hooks 相同）**

```json
{"hooks": {"PostToolUse": [
  {"matcher": "Write|Edit",
   "hooks": [{"type": "command", "command": "<你的命令>", "timeout": 30}]}
]}}
```

- 事件名 → 数组；每项可带 `matcher`（工具名匹配串，空则匹配全部）和必填的 `hooks` 数组。
- 每个 hook 的 `type` 只能是 `command`、`prompt`、`agent`、`http`。目标字段分别是 `command`、`prompt`、`prompt`（agent 用的也是 `prompt`）、`url`，必须是字符串。
- 可选字段：`timeout`（正整数秒，默认 30，写 0 或非数字会报错）、`enabled`（默认 true）、`skillRoot`。
- 事件名不在下表里会报 `Invalid hook event`。

**B. 原生列表**：`{"hooks": [{"name": "...", "event_type": "PreToolUse", "exec_type": "Command", "exec_target": "...", "timeout_secs": 30, "enabled": true, "tool_pattern": null, "skill_root": null}]}`。

可用事件名（`parse_hook_event_type`）：PreToolUse、PostToolUse、PostToolUseFailure、PermissionDenied、Notification、UserPromptSubmit、SessionStart、Stop、StopFailure、SubagentStart、SubagentStop、PreCompact、PostCompact、SessionEnd、PermissionRequest、Setup、PreSession、PostSession、PreMessage、PostMessage。

> 更正：早先版本列出的 TeammateIdle、TaskCreated、TaskCompleted、Elicitation、ElicitationResult、ConfigChange、InstructionsLoaded、WorktreeCreate、WorktreeRemove、CwdChanged、FileChanged 出现在 CLI 的事件枚举里，但**清单/配置文件的解析器不接受它们**，写进插件 hooks 会报错。以上表为准。

**重要行为**：
- 只有**已启用**的插件的 hooks 才会加载；钩子名会被加上 `plugin:<来源>:<序号>:` 前缀。
- 插件清单的 `type` 不是 `software` 时，`SessionStart` 和 `Setup` 两类钩子会被**丢弃**。
- 改动 hooks 后下一次查询才生效（`plugin_hooks=reloaded_next_query`）。
- `command` / `http` 类型会执行本机命令或发请求，按第 15 章红线对待，并在 README 里说明用途。

> 范围说明：以上核实的是 **CLI/运行时** 的加载路径（`poem-cli`）。我没有逐条验证 Windows GUI 里同一套 hooks 的触发界面，请装上后实际触发一次确认。

### 18.4 Agent（`agents/*.md`，已对照源码核实）

加载位置（`poem-cli/src/runtime.rs`）：插件目录下默认的 `agents/` 会自动加载；清单 `agents` 里写的路径（文件或目录）也会加载；目录会递归收集 `.md`，子目录名成为命名空间。同一个文件只加载一次。仅加载**已启用且宿主版本兼容**的插件。

文件格式：Markdown，顶部 YAML frontmatter，正文是该 agent 的系统提示词（`system_prompt`）。

**agent 类型名**：`<插件id>[:<子目录>]:<名字>`，例如 `code:security:reviewer`。名字取 frontmatter 的 `name`，缺省用文件名（不含扩展名）。

| frontmatter 键 | 说明 |
|---|---|
| `name` | 可省略，省略则用文件名 |
| `description`（或 `when-to-use`） | 何时使用该 agent；缺省为 `Agent from <插件> plugin`；`
` 会转成换行 |
| `tools` | 允许的工具列表 |
| `disallowedTools` | 禁用的工具列表 |
| `skills` | 预加载的 skill 名 |
| `model` / `effort` | 模型与推理强度 |
| `color` | 只能是 `red orange yellow green blue purple pink cyan` 之一，其余值被忽略 |
| `maxTurns` | 正整数 |
| `background` | 只有写 `true` 才生效 |
| `memory` | `user` / `project` / `local` |
| `isolation` | 通常只接受 `worktree` |
| `initialPrompt` | 非空字符串 |
| `mcpServers` / `requiredMcpServers` / `hooks` | 嵌套 YAML，由专用解析器读取 |

**插件 agent 的安全限制**：`permissionMode` **被忽略**（插件 agent 不能自行提升权限）。正文里可用 `${user_config.KEY}` 和插件根目录等变量，frontmatter 部分不做替换。

### 18.5 WASM 工具

`runtime` 为 `wasm` 时，`entry` 必须以 `.wasm` 结尾。工具在清单里声明：

```json
"tools": [{"name": "word_count", "description": "统计字数",
  "parameters": [{"name": "text", "description": "文本", "paramType": "string", "required": true}]}]
```

WASM 工具由宿主调用，没有 MCP stdio；预检会检查 wasm 头部与可验证性（`wasm.header`、`wasm.validation`）。

### 18.6 插件存储与迁移

页面/插件通过宿主接口读写私有存储（权限 `host.storage.read` / `host.storage.write`）。限制：

| 项目 | 上限 |
|---|---|
| 单个值 | 1 MiB |
| 单个命名空间 | 4 MiB，≤64 个键 |
| 命名空间数 | ≤256 |
| 全局总量 | 64 MiB |
| 键名 | 1–100 字符，仅 `[A-Za-z0-9_.-]`，`__host_` 前缀保留 |

数据结构升级时，在清单写 `storageSchemaVersion`（1…1000000 的整数），并使用 `storage.migrations.status / preview / snapshot / commit / recover / restoreBackup / releaseBackup`（权限 `host.storage.migrate`）：先 `snapshot` 备份，再 `commit`，失败用 `recover` / `restoreBackup`，确认无误后 `releaseBackup`。

### 18.7 卡片与面板

聊天卡片（`chat.cards.*`）与工作区面板（`workspace.panels.*`）由插件提供 HTML。限制：卡片正文 ≤64 KiB、卡片 HTML ≤64 KiB；页面 HTML ≤512 KiB，标题 ≤100 字符，页面保存数 ≤16。HTML 在沙箱里运行，**不能联网**（`connect-src 'none'`），也不能加载外部脚本和图片，只能用内联资源与 `data:` / `blob:`。

### 18.8 依赖、用户配置变量、Android

- **依赖**：`dependencies` 是必需依赖，`optionalDependencies` 缺失不阻断；写法 `{"<plugin-id>": "<最低版本>"}`。可选依赖的声明有预检项 `dependencies.optional.declaration`。
- **`userConfig`**：键必须是标识符（字母/下划线开头，只含字母、数字、下划线）；`default` 只能是字符串、数字、布尔或字符串数组；`sensitive: true` 的值按敏感信息处理。
- **Android 插件包**：schema 为 1，`kind` 为 `capability`，只含 Skill，**不能声明权限**；条目 ≤2000，解压 ≤20 MiB，`manifest.json` ≤256 KiB。
- **运行时一览**：`declarative`、`wasm`、`node`、`python`、`native`（别名 `rust`）、`java`、`dotnet`。

### 18.9 完整 `poem plugin` 命令

| 命令 | 作用 |
|---|---|
| `list` | 列出已安装插件 |
| `inspect` / `validate <dir>` | 校验清单与目录 |
| `package <dir> [out]` | 打成 `.pvix`（**没有** `pack` 子命令） |
| `package-mcp` | 打包 MCP 形态 |
| `install` / `update` | 安装 / 更新 |
| `remove` / `uninstall [--keep-data｜--purge-data]` | 卸载；保留或清除 `PLUGIN_DATA` |
| `enable` / `disable` | 启用 / 停用 |
| `doctor` | 诊断 |
| `provenance` | 查看来源 |
| `plan` / `plan-source` / `verify-plan` / `apply-plan [--allow-downgrade]` | 先出安装计划、验证、再应用 |
| `recover [--preserve-current-setting]` / `recovery-status` | 失败后恢复 |
| `repair-preview` | 预览修复 |
| `import` / `migrate` | 导入 / 迁移 |

### 18.10 预检与诊断代码

`inspect` / `doctor` / 安装时可能出现：`host.compatibility`（`minHostVersion` 不满足）、`package.assets`（资源缺失）、`process.transport`（进程不是 MCP stdio）、`mcp.declaration`、`mcp.executable`（入口不可执行）、`mcp.remote`、`mcp.transport`、`wasm.header`、`wasm.validation`、`python.app_execution_alias`（Windows 的 Python 商店别名，需装真正的 Python）、`runtime.not_started`、`dependencies.optional.declaration`。执行诊断：2 MiB / 2048 条 / 保留 7 天。

### 18.11 市场补充

市场插件 id 需匹配 `^[a-z0-9]+(\.[a-z0-9_-]+)+$`；版本为三段式 semver（可带预发布后缀）；发布要求所有制品已签名、签名密钥处于启用状态、版本号高于该渠道已有最高版本。

---

### 18.12 本机安装的信任规则（已核实）

- **本地 `.pvix`**（`poem plugin install <文件>`）：宿主把文件复制到临时文件，只检查它的 SHA-256 是否在用户的**吊销列表**里；**不要求签名**。
- **市场包**：宿主校验 SHA-256，再用 **用户策略里已固定（pin）的公钥** 校验 Ed25519 签名。公钥没固定、已吊销、来源已吊销或包已吊销，都会拒绝。市场来源 URL 必须 HTTPS（本机回环地址允许 HTTP），且不能带账号、查询串或片段。
- **来源策略文件** `plugin-source-policy.json`，位于用户设置文件同目录，≤256 KiB，字段：`version`（必须为 1）、`keys`（`<keyId>: <64 位小写十六进制公钥>`，≤32 个）、`revokedKeys` / `revokedPackages` / `revokedSources`（各 ≤1024 个 64 位小写十六进制 SHA-256）。`keyId` 必须等于公钥字节的 SHA-256。这个文件由用户在设置里管理，**插件和 AI 不应代写**。

### 18.13 `tools.list`（已核实）

`tools.list` 返回**数组**，每个元素为 `{ "name", "description", "input_schema", ["title"], ["output_schema"] }`（只含已启用的工具）。注意是 `name` 和 `input_schema`，不是 OpenAI 风格的 `function.name`。示例代码里对两种形状都做了兼容，因此不受影响。

---

### 本指南仍未核实的内容

- 各平台（macOS / Linux）插件的完整支持范围：只在源码里看到 Windows 之外的少量条件编译（wasm、预检、skills、pvix），没有逐平台验证；本指南以 **Windows 桌面** 为准。Android 另有独立的包格式（见 18.8）。
- 插件 hooks 在 **Windows GUI** 里的实际触发界面（18.3 末尾的范围说明）。
- 所有界面类内容（槽位样式、授权弹窗、流式显示、接管弹窗）只做过编译和单元测试，没有在真实窗口里逐项验证。
