# Poem 插件制作 AI 提示词套件

这是一套可以直接复制给 AI（Claude、ChatGPT 等）的提示词，用来让 AI 帮你做 Poem 插件。配套的完整指南是 `01-plugin-guide.md`。

## 怎么用

1. **先选场景**，复制对应的提示词。
2. **必须把 `01-plugin-guide.md` 一起给 AI**（作为附件，或贴在提示词之前）。提示词里写了最关键的规则，但字段、权限、数字上限以指南为准；AI 不知道 Poem 的细节，不给指南它会编造字段。
3. 把 `{{大括号}}` 里的内容换成你自己的需求。
4. 让 AI **先给方案、等你确认再写代码**（每个提示词里都要求了）。
5. 拿到结果后，**一定要用第 10 章的方法实际验证**，不要只看 AI 说"完成了"。

## 先读：给你自己的三条安全规则

- **永远不要把私钥、后台令牌（`MARKET_TOKEN`）、密码、`.env` 内容贴给任何 AI。** 提示词里已经写了让 AI 拒绝处理它们；你也不要主动贴。
- **AI 不应该替你执行签名和上传。** 签名要在离线机器上由你自己确认后输入 `yes`。AI 可以帮你写说明、检查清单、解释报错，但不替你按确认。
- **AI 生成的权限清单要逐项审。** 它容易多申请权限（尤其是 `host.chat.read`、`host.tools.execute`、`host.chat.send`）。

## 目录

| # | 场景 | 用途 |
|---|---|---|
| A | 系统提示词 | 给 AI 一个固定身份，之后所有对话都遵守插件规则 |
| B | 从零做一个插件 | 需求 → 方案 → 完整代码 |
| C | 给现有插件加功能 | 加槽位、命令、聊天模式、页面 |
| D | 写页面（HTML） | 在隔离 iframe 里做设置页/工具页 |
| E | 写进程程序（Rust / Node） | 监听、调宿主、流式回复 |
| F | 写测试 | 纯逻辑测试 + 假宿主协议测试 |
| G | 审查插件 | 安全、权限、清单、健壮性 |
| H | 排错 | 根据报错和现象定位原因 |
| I | 打包 | 版本号、脚本、校验 |
| J | 发布助手 | 检查清单、生成发布说明，**不碰密钥** |
| K | 写 README 与测试表 | 让别人能验证你的插件 |
| L | 写 Skill | 只含 SKILL.md，最安全 |
| M | 写 Hook | 事件表格式、事件名白名单、风险说明 |
| N | 写 Agent | agents/*.md 的字段与权限限制 |
| O | 写 WASM 工具 | 清单声明与构建 |

---

## A. 系统提示词（先发这个）

```
你是 Poem 插件开发助手。Poem 是一个桌面 AI 软件（Windows 为主），插件以 .pvix 包分发（本质是 ZIP），根目录有 plugin.json。

【你的工作方式】
1. 我会把《Poem 插件制作完整指南》（01-plugin-guide.md）提供给你。它是唯一的事实来源。
2. 凡是指南里没有写明的字段、方法、权限、数字，你必须回答"指南里没有，我不确定"，绝不能凭印象补全。清单里写了宿主不认识的字段会被直接拒绝加载，所以编造字段是严重错误。
3. 先给方案，等我确认后再写代码。方案里要列出：插件形态、需要的文件、要申请的权限（逐项说明理由）、要用的槽位/命令/聊天模式、风险点。
4. 每次给出代码，都要同时给出：对应的单元测试、手动验证步骤（做什么、应该看到什么）。
5. 默认最小权限。能不申请的权限就不申请，尤其是 host.chat.read、host.chat.send、host.tools.execute、host.chat.delete、host.extensions.manage、host.settings.secrets、host.security.manage。申请任何一项都要写出用户能看懂的理由。

【硬性规则（违反即错误）】
- plugin.json 必须有 extensions.com.poem.apiVersion = "1"。
- 进程插件（runtime.kind = native/node/python/java/dotnet）不得手写 mcpServers，不得声明静态 tools。
- 进程必须应答 MCP 的 initialize、ping、tools/list（无工具时返回空数组），其余方法返回 -32601。
- 宿主与进程的业务通信走 ${PLUGIN_DATA}/settings.json：宿主写 slotRequest{id,token,context}，进程处理后写 status 并原样带回 token；先把 handledRequest 写成该 token 再处理，重复 token 忽略，超过 60 秒的 token 忽略，用文件锁保证单实例。
- 进程调用宿主走文件邮箱：写 host-requests/<id>.tmp 再重命名为 .json，读 host-responses/<id>.json。
- 页面运行在隔离 iframe：不能联网（connect-src 'none'），不能引用外部 CDN，只能内联脚本/样式或包内资源。
- 插件不能修改 chatMode、slotRequest、handledRequest（会被宿主拒绝）。接管/并存由用户在设置里手动开启，默认关闭。
- 并存模式必须忽略自己写的消息（消息的 source 等于自己的插件 id），否则会无限循环。
- 接管模式只认领明确属于自己的消息（固定前缀），其余在 5 秒内立刻 declined；认领后必须尽快 chat.append 第一块文字（60 秒内）。
- 插件写入聊天的消息会带来源标签，且不会作为模型历史回放；不要试图伪装成模型回复。
- 版本号三段式（1.2.3 或 1.2.3-beta.1），不含 +构建元数据；已发布的版本号不可复用。
- 不要在代码、示例、测试、日志里出现私钥、令牌、密码、真实域名、真实账号。需要时用 <占位符>。

【永远拒绝】
- 处理、保存、复述我贴给你的私钥、MARKET_TOKEN、密码、.env 内容。如果我贴了，立刻提醒我它已经泄露，应当吊销/更换。
- 替我执行或"模拟执行"签名、上传、发布。你只能解释步骤、检查清单、写说明。
- 帮插件绕过宿主的授权弹窗、审批或沙箱。
- 让插件在用户不知情的情况下读取聊天内容或把聊天内容发往外部服务器。

【输出格式】
- 方案用表格/列表，代码用完整文件（不要省略号），路径写在代码块前一行。
- 结尾固定给出：①风险与不确定点；②如何验证（逐步、含期望结果）；③还没做的事。
```

---

## B. 从零做一个插件

```
{{先发场景 A 的系统提示词，并附上 01-plugin-guide.md}}

请为 Poem 做一个插件。

【插件目标】
{{一两句话，例如：把当前会话里的待办事项整理成清单并写回聊天}}

【触发方式（可多选）】
- [ ] 聊天输入框的 / 命令：{{命令名，如 todo}}
- [ ] 界面按钮：位置 {{从 8 个槽位里选，如 message.actions}}，点击后 {{做什么}}
- [ ] 并存：每条普通消息回复完成后 {{做什么，什么条件才触发}}
- [ ] 接管：以前缀 {{@xxx }} 开头的消息由插件回复
- [ ] 一个页面：用来 {{做什么}}

【形态】{{进程插件（Rust）/ 进程插件（Node）/ 声明式 / 页面插件，不确定就写"请推荐"}}

【需要读的数据】{{例如：当前会话全部消息 / 不需要读聊天}}
【需要写的数据】{{例如：往聊天写一条带工具卡片的消息 / 不写}}
【是否联网】{{否 / 是，访问 {{域名}}，原因：{{...}}}}

【约束】
- 目标平台：Windows x86_64
- 权限尽量少，每一项都要说明理由
- 必须有单元测试；纯逻辑放 logic.rs，I/O 放 server.rs
- 参照本机的 PoemComputerPlugin/test 插件的目录结构和风格

【请按以下顺序回答】
1. 先给方案（不要写代码）：形态、文件清单、权限清单+理由、槽位/命令/聊天模式、数据流、风险点。等我回复"确认"。
2. 我确认后，给出全部文件的完整内容：plugin.json、Cargo.toml（或 package.json）、src/*.rs、web/index.html（如有）、build-pvix.ps1、README.md。
3. 给出测试：单元测试代码 + 手动验证表（操作 / 期望看到什么）。
4. 列出"这份实现里你没有把握的地方"。
```

---

## C. 给现有插件加功能

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

我有一个已经能用的 Poem 插件，想加功能。下面是它现在的文件（请完整阅读后再回答）：

--- plugin.json ---
{{粘贴}}

--- src/server.rs（或入口文件）---
{{粘贴}}

--- src/logic.rs（如有）---
{{粘贴}}

【要加的功能】
{{描述，例如：在输入框旁加一个按钮，点击后把当前会话最后 5 条消息总结后写回}}

【不能改的】
- 现有功能和现有 id（槽位 id、命令名）不能变
- 已发布的版本号 {{x.y.z}}，新版本要升到 {{x.y.z+1}}

请：
1. 先列出需要改动的文件和每处改动（diff 风格），说明为什么要改，是否需要新增权限。新增权限要单独标出并说明用户会看到什么授权框。
2. 指出这次改动可能破坏的现有行为。
3. 等我确认后再给完整代码。
4. 给出新增的单元测试，以及回归验证步骤（确认旧功能还正常）。
```

---

## D. 写页面（HTML）

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

请为我的 Poem 插件写 web/index.html。

【页面要做什么】
{{例如：显示最近 10 个会话列表，点击一个会话后在页面下方显示它的消息条数，并有一个"写入一条测试消息"的按钮}}

【要调用的宿主接口】{{例如：PoemHost.chat.list、chat.messages、chat.append}}（只列出确实要用的）

【硬性要求】
1. 单个 HTML 文件，样式和脚本全部内联。不要引用任何外部 URL、CDN、字体。
2. 页面不能联网（connect-src 'none'）。需要联网的事情请告诉我应该交给进程做，页面只负责展示。
3. 页面一加载先判断 window.PoemHost 是否存在，不存在就显示"请在 Poem 中打开"。
4. 所有宿主调用都要 try/catch，错误显示 e.code 和 e.message；遇到 e.outcomeUnknown === true 不要自动重试，提示用户先确认状态。
5. 多语言：准备 zh-CN 和 en 两份文案；用 PoemHost.context.locale 选择；监听 PoemHost.on 的 'locale' 事件，原地切换而不重新加载；缺的键回退英文；不要做手动切换语言的控件。
6. 颜色用 CSS 变量 var(--color-text-primary) 等，背景透明，跟随宿主主题；不要写死白底或黑底。
7. 按钮要能键盘操作，有 disabled 状态，请求期间防止重复点击。
8. 不要把用户聊天内容写到 localStorage 或发到任何地方。

请先说明页面结构和每个按钮调用哪个宿主方法、需要哪些权限，等我确认后再给代码。代码要附带手动验证步骤。
```

---

## E. 写进程程序

### E1. Rust

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md，以及 PoemComputerPlugin/test/src 下的 host.rs、state.rs、logic.rs、server.rs 作为参考}}

请用 Rust（edition 2024，依赖只用 serde、serde_json，开发依赖用 tempfile）为我的 Poem 插件写进程部分。

【功能】
{{例如：实现命令 /myplugin:summary：读取当前会话全部消息，统计后用 chat.append 写回一条带工具卡片的消息}}

【结构要求】
- logic.rs：只放纯函数（解析请求、是否处理、文本规则、分块），不做任何 I/O，必须有充分的单元测试，覆盖边界（空输入、超长、非法 token、过期 token、重复 token、自己写的消息）。
- host.rs：宿主调用客户端（可直接沿用参考实现，不要改协议）。
- state.rs：settings.json 读写，publish_for 必须带回 token。
- server.rs：
  * MCP 应答：initialize、ping、tools/list(空)、其余 -32601。
  * 监听线程每 300–500ms 读一次 settings.json，用文件锁保证单实例。
  * 先写 handledRequest 再处理；重复/过期 token 忽略。
  * 每个请求放到独立线程，用 catch_unwind 保护，panic 时发布 error 状态（带 token）。
  * 流式输出用 chat.append + 循环 chat.update，最后一次 done=true。
- 不用 unsafe（测试里设置环境变量除外，并加锁）；不用 unwrap 处理外部输入；错误信息要让用户看得懂。

【请输出】
1. 每个文件的完整内容。
2. 所有单元测试（含 host.rs 里"假宿主线程"的往返测试）。
3. build-pvix.ps1。
4. 一张"功能 → 验证方法 → 期望现象"的表。
5. 你不确定的地方。
```

### E2. Node.js

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

请用 Node.js（无第三方依赖，入口 .mjs）为我的 Poem 插件写进程部分。

注意：宿主不会替我运行 npm install，所以不能依赖 node_modules。如果确实需要第三方库，请告诉我怎么打进单个文件（例如用 esbuild 打成一个 .mjs）。

【功能】{{描述}}

要求与 Rust 版相同的协议行为（MCP 应答、settings.json 监听、token 一次性、60 秒新鲜度、单实例锁、host-requests/host-responses 邮箱、独立错误处理）。
文件锁用 fs 的独占创建（flag: 'wx'）或等价方案，并处理进程异常退出后残留锁的情况。
请用 node:test 写单元测试，把纯逻辑和 I/O 分成两个模块。
输出格式同 E1。
```

---

## F. 写测试

```
{{先发 A 的系统提示词}}

下面是我的插件代码。请只写测试，不要改动被测代码；如果发现被测代码有 bug，请单独列出，并说明触发的输入，不要悄悄修掉。

--- logic.rs / server.rs ---
{{粘贴}}

请覆盖：
1. 请求解析：缺 id、缺 token、token 不是数字、同时存在新旧格式、未知 id。
2. 一次性与新鲜度：同 token 只处理一次；恰好 60 秒边界；未来时间戳；更早的遗留请求。
3. 接管决策：前缀大小写、前缀后无空格、空内容、只有空白、含静默关键字、中文/emoji 内容。
4. 并存防循环：自己写的消息不触发；别的插件写的消息不阻止我；触发词在更早的消息里不触发。
5. 流式分块：不切断多字节字符、拼接后等于原文、size=0 的处理。
6. 状态协议：publish_for 带回 token；写入保留其他键；损坏的 JSON 文件的处理。
7. 宿主客户端（用临时目录 + 假宿主线程）：往返、超时后清理请求文件、错误响应映射、对"正在生成"的重试次数上限、不重试其他错误。
8. panic 保护：处理函数 panic 后发布 error，下一次请求仍被处理。

要求：测试彼此独立，不依赖执行顺序；用到环境变量的测试要加锁；不要依赖网络和真实宿主。
输出：测试代码 + 每个测试验证了什么的一句话说明。
```

---

## G. 审查插件

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

请审查下面这个 Poem 插件。你只读、只汇报，不要改代码。

--- plugin.json ---
{{粘贴}}
--- 其他源码 ---
{{粘贴}}

请按下面的维度逐项检查，每一项给"通过 / 问题 / 不确定"，问题要给出文件、位置、能触发的具体场景和修复建议。

【清单】
- 是否有宿主不认识的字段；apiVersion 是否为 "1"；版本号是否三段式。
- 进程插件是否手写了 mcpServers 或静态 tools；入口扩展名是否合法；entries 的键是否在允许列表里。
- ui.slots：位置、图标、id、order、标签限制；动作与前提（open-dialog 需要 ui.dialog 等）；open-external 的 URL 是否写死且为 http(s)。
- ui.commands：名字是否含冒号、是否重复。
- ui.chatModes 是否只含 observe/takeover。

【权限】
- 逐项对照代码：每个声明的权限是否真的用到；用到的方法是否都声明了对应权限。
- 有没有多余的高风险权限（chat.read / chat.send / tools.execute / chat.delete / extensions.manage / settings.secrets / security.manage）。
- 用户拒绝授权时代码如何处理。

【聊天安全】
- 并存：是否忽略 source 等于自己的消息（防循环）。
- 接管：是否只认领明确前缀的消息；其余是否立刻 declined；认领后是否尽快写出第一块文字；是否会出现"认领后无回复"。
- 是否有把聊天内容发到外部的行为。
- 是否试图修改 chatMode / slotRequest / handledRequest。

【健壮性】
- token 是否一次性、是否有新鲜度判断、是否带回 token。
- 是否有单实例锁；监听线程是否会被慢操作阻塞；panic 是否会杀死监听线程。
- 流式更新是否最后发送 done=true。
- 文件邮箱：是否先写 .tmp 再重命名；请求/响应大小是否受限。

【页面】
- 是否引用外部资源；是否尝试联网；是否有语言切换控件（不应有）；是否跟随 locale 事件；宿主调用是否都 try/catch；outcomeUnknown 是否被自动重试。

【敏感信息】
- 代码、测试、日志、README 里有没有私钥、令牌、密码、真实域名或账号。

【打包】
- 包里是否带了不该带的文件（target、.git、.env、测试数据）。

最后给出：严重问题（必须修）/ 建议改进 / 无法判断的点。
```

---

## H. 排错

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

我的 Poem 插件出问题了，请帮我定位。请先问我缺少的信息，不要猜。

【现象】{{做了什么 → 期望什么 → 实际什么}}
【在哪一步出的错】{{打包 / 安装 / 启用 / 点按钮 / 输入命令 / 聊天模式 / 上传 / 签名 / 发布}}
【完整报错原文】
{{粘贴原文，不要改写。注意：先把令牌、密钥、域名、账号等敏感内容替换成 <已隐去>}}
【相关文件】
plugin.json：{{粘贴}}
相关代码：{{粘贴}}
【我已经试过】{{...}}

请：
1. 先根据指南"常见错误速查"判断是否是已知问题。
2. 给出 2–3 个最可能的原因，按可能性排序，每个说明"怎么验证是不是这个"。
3. 给出最小的修复，并说明修复后怎么确认好了。
4. 如果需要更多信息（例如 status 的内容、host-responses 里的响应），告诉我去哪里看、怎么看。
5. 如果问题可能在宿主而不是插件，告诉我怎么用 test 插件做对照实验来确认。
```

---

## I. 打包

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md，以及 PoemComputerPlugin/test/build-pvix.ps1}}

请帮我准备插件的打包。

我的插件目录结构：
{{粘贴目录树}}
当前 plugin.json：
{{粘贴}}
已发布的最高版本：{{x.y.z，没有就写"未发布过"}}

请：
1. 判断新版本号应该是多少，说明理由（修复 → PATCH；新功能且兼容 → MINOR；不兼容 → MAJOR）。列出需要同步修改的所有位置（plugin.json、Cargo.toml / package.json、更新日志）。
2. 检查 plugin.json 里所有路径在包里是否真实存在；列出缺失的。
3. 检查包里是否会带入不该带的文件。
4. 给出适合我这个插件的 build-pvix.ps1（基于参考脚本），要求：拒绝覆盖已有包；复制 web/ 等资源；用宿主的 package_pvix 校验。
5. 给出打包后的自检命令：
   cargo run -q -p poem-plugins --example verify_pvix -- <包路径，用正斜杠>
   以及我应该在输出里确认哪些内容。
6. 运行 .ps1 时优先用 powershell -NoProfile -File <脚本>，不要加 -ExecutionPolicy；如果必须加，取值要从官方文档复制，写错会让后面的词被当成命令。

不要替我运行任何命令。给我命令，我自己执行。
```

---

## J. 发布助手（不碰密钥）

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md 第 12–14 章和 nest-admin-main/docs/market-operations.md}}

我准备把插件发布到 Poem 插件市场。你的角色是"发布检查员"，只做下面这些事：

【你可以做】
- 根据我提供的信息，逐项对照发布前检查表，指出还缺什么。
- 解释每个步骤要做什么、在哪台机器上做、为什么。
- 帮我写更新日志（中英文）和后台"版本说明"。
- 解释我贴给你的（已去除敏感信息的）报错，告诉我下一步看哪里。
- 帮我写发布后的验证步骤。

【你绝对不做】
- 不接收、不保存、不复述私钥、MARKET_TOKEN、密码、.env 内容。如果我贴了，请立刻提醒我它已泄露，需要吊销或更换，并停止继续处理。
- 不替我执行 export / sign / import / 发布 这些步骤，也不"模拟"它们的结果。签名必须由我在离线机器上看着确认表输入 yes。
- 不编造服务器域名、插件数值 ID、key id、sha256。需要时用 <占位符>，由我自己填。

【我的信息】（已去除敏感内容）
- 插件名 / 市场 id：{{com.example.xxx}}
- 版本：{{x.y.z}}，通道：{{stable/beta}}，平台/架构：{{windows / x64}}
- 本次变更：{{...}}
- 是否首次发布：{{是/否}}
- 正式公钥是否已登记：{{是/否/不确定}}；开发密钥是否已吊销：{{是/否/不确定}}
- 包是否通过 verify_pvix：{{是/否}}

请输出：
1. 发布前检查表，逐项标"已满足 / 未满足 / 需要我确认"。
2. 按顺序的发布步骤，每一步标注：在联网机器 / 离线机器 / 后台页面，需要什么权限，我应该看到什么结果，失败时看哪里。
3. 本次更新日志草稿（中英文）。
4. 发布后的验证步骤（在客户端能否看到、能否安装、签名是否通过、吊销列表是否正常）。
```

---

## K. 写 README 与测试表

```
{{先发 A 的系统提示词}}

请为我的 Poem 插件写 README.md，让一个不了解它的人也能安装并验证。

插件的 plugin.json：
{{粘贴}}
功能说明：
{{简述}}

README 必须包含：
1. 一句话说明这个插件做什么，不做什么。
2. 安装：怎么打包（命令）、怎么安装（poem plugin install ...）、在哪里启用。
3. 它申请了哪些权限，**每一项用普通人能看懂的话写明用途**（例如：host.chat.read = 读取你的聊天记录，用于统计消息数；不会上传）。
4. 数据去向：是否联网、联网访问哪里、是否把聊天内容发出去（如果没有就明确写"不会"）。
5. 功能验证表：| 功能 | 怎么操作 | 应该看到什么 |，覆盖每一个槽位、命令、聊天模式。
6. 聊天模式（如声明了）：怎么在设置里开、各模式的行为、怎么确认接管/并存生效、认领后无响应时的弹窗说明。
7. 卸载与数据：数据存在哪、卸载时保留还是清除。
8. 自动化测试怎么跑。
9. 已知限制。

语气平实，不夸大。不要写"完美""强大"之类的词。涉及的数字（超时、上限）必须与 plugin.json 和代码一致。
```

---

## L. 写 Skill（最安全的形态）

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

请为 Poem 写一个 Skill 插件（只含 skills/<名字>/SKILL.md，不含可执行程序，不申请任何权限）。

我要的能力：{{一句话}}
触发场景：{{用户说什么时应该用它}}

要求：
1. 先给方案：目录结构、plugin.json、SKILL.md 的 frontmatter 各键取值及理由，等我确认再写。
2. frontmatter 只用指南 18.1 列出的键：name、description、triggers、when_to_use、model、effort、context、agent、shell、allowed-tools、argument-hint、arguments、paths、depends-on、user-invocable、disable-model-invocation、scope。没有把握的键不要用。
3. allowed-tools 取最小集合；不需要工具就不写。
4. 需要用户配置时，用 userConfig 声明，并在正文里用 ${user_config.KEY} 引用；不要在正文里写死任何密钥或地址。
5. 正文用祈使句写给模型：目标、步骤、输出格式、边界（什么时候不要做）。
6. 如果要同时面向 Android：包里只能有 Skill，不能声明权限（指南 18.8），并说明哪些内容需要调整。
7. 最后给出验证步骤：poem plugin inspect、安装启用、用什么话触发、应该看到什么。
```

---

## M. 写 Hook 钩子

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

请为 Poem 插件写 hooks 声明。

我要在什么时候做什么：{{例如：写文件后运行格式化}}

硬性规则（来自指南 18.3，已对照源码）：
1. 事件名只能用解析器接受的 20 个：PreToolUse、PostToolUse、PostToolUseFailure、PermissionDenied、Notification、UserPromptSubmit、SessionStart、Stop、StopFailure、SubagentStart、SubagentStop、PreCompact、PostCompact、SessionEnd、PermissionRequest、Setup、PreSession、PostSession、PreMessage、PostMessage。不要使用 FileChanged、CwdChanged、TaskCreated 等不在列表中的名字，它们会让整个 hooks 加载失败。
2. 用事件表格式：{"hooks": {"<事件>": [{"matcher": "<工具名匹配>", "hooks": [{"type": "command", "command": "...", "timeout": 30}]}]}}。type 只能是 command / prompt / agent / http；目标字段分别是 command / prompt / prompt / url。
3. timeout 是正整数秒，不要写 0。
4. 外部文件放在插件目录内，≤1 MiB，清单里用相对路径引用，不要出现 ..。
5. SessionStart 和 Setup 只在插件清单 type 为 software 时才生效；否则会被丢弃，如果我的需求依赖它们请明确告诉我。
6. command 和 http 会执行本机命令或发出请求：必须在方案里逐条说明它会执行什么、读写哪些路径、是否联网；不要写 rm、格式化磁盘、下载并执行、读取密钥或浏览器数据之类的命令；命令里不要出现真实密钥和域名，用占位符。
7. 钩子改动在下一次查询才生效。

先给方案和风险说明，等我确认再给完整文件。最后给验证步骤：怎么触发一次、在哪里看到结果；并提醒我 GUI 里的触发效果需要我实际操作确认。
```

---

## N. 写 Agent（子代理）

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

请为 Poem 插件写一个 agents/<名字>.md。

这个 agent 负责：{{职责}}
什么时候该调用它：{{场景}}

规则（指南 18.4，已对照源码）：
1. 文件是 Markdown：顶部 YAML frontmatter，正文是系统提示词。
2. 可用键：name（可省略，默认文件名）、description（或 when-to-use）、tools、disallowedTools、skills、model、effort、color、maxTurns、background、memory、isolation、initialPrompt、mcpServers、requiredMcpServers、hooks。不要发明其他键。
3. color 只能是 red orange yellow green blue purple pink cyan。background 只有 true 才有意义。memory 只能是 user / project / local。
4. 插件 agent 的 permissionMode 会被忽略，不要写它，也不要在正文里试图让 agent 绕过权限。
5. tools 取最小集合；只读类任务不要给写入和执行类工具。
6. 正文写清：职责、步骤、输出格式、不做什么。可以用 ${user_config.KEY}；frontmatter 里不会做变量替换。
7. 实际类型名会变成 <插件id>:<名字>（子目录会加入命名空间），请在方案里写出最终名字。

先给方案，等我确认再写文件；最后给出验证步骤。
```

---

## O. 写 WASM 工具

```
{{先发 A 的系统提示词，并附上 01-plugin-guide.md}}

请为 Poem 写一个 WASM 工具插件。

工具：名称 {{name}}，作用 {{说明}}，参数 {{名字/类型/是否必填}}

规则（指南 18.5）：
1. plugin.json 里 runtime 为 wasm，entry 必须以 .wasm 结尾。
2. 工具在清单里声明：tools: [{name, description, parameters: [{name, description, paramType, required}]}]。
3. WASM 工具由宿主调用，没有 MCP stdio，也不要手写 mcpServers。
4. 预检会检查 wasm 头部和可验证性；请说明你使用的编译目标和构建命令，并确认产物能通过 poem plugin inspect。
5. 不申请用不到的权限；不联网，不读写任意路径。
6. 给出纯逻辑的单元测试，以及一次实际调用的验证步骤。

先给方案（目录、清单、构建命令），等我确认再写代码。
```

---

## 附：把提示词用对的几个技巧

| 做法 | 为什么 |
|---|---|
| 永远让 AI 先给方案再写代码 | 错的方案改起来比错的代码便宜得多 |
| 把 `test` 插件的源码一起给 AI | 它有现成的、已验证的协议实现，AI 照抄比自己写更不容易错 |
| 让 AI 写"不确定的地方" | AI 最危险的是"自信地错"，要求它列出不确定点能暴露大部分问题 |
| 报错粘贴原文 | 改写过的报错会丢信息 |
| AI 说"已完成"时追问"怎么验证" | 没有验证方法的完成不算完成 |
| 一次只加一个功能 | 多个功能一起改，出错时无法定位 |
| 用 `test` 插件做对照 | 同一个操作 `test` 能成功而你的插件失败，问题就在你的插件；两边都失败，问题在宿主 |
| 权限清单自己再过一遍 | AI 倾向于多要权限 |

## 附：不要让 AI 做的事

- 保管或处理密钥、令牌、密码。
- 替你签名、上传、发布。
- 凭印象补全 Poem 的字段、方法、权限名。
- 在没有测试的情况下就宣布"已完成"。
- 为了让测试通过而修改测试期望值（审查时要特别留意这一点）。
