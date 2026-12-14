# PoemAI

PoemAI 是面向开发者的 AI Agent 工作台，将项目对话、代码检索、文件编辑、工具执行、变更审阅与多智能体协作整合在同一工作流中。你可以在桌面界面中跟踪任务进展，也可以通过终端执行交互式或脚本化任务。

项目采用 Rust 2024 workspace，提供 CLI、TUI、GUI 三种入口。CLI 与 GUI 复用核心查询和工具执行能力，桌面端基于 Tauri、React 与 TypeScript 构建；会话、权限、模型接入、记忆及插件等能力按模块组织。

本仓库是源码与构建工作区。发行程序由打包脚本生成至 `dist/`，不要将构建缓存、依赖下载、测试数据库或本机凭据作为源码提交。在线模型调用需要自行配置供应商、模型及凭据；本地工作区不意味着模型推理全部离线运行。

> 本页包含项目概览、启动、Windows 完整打包、测试与验收入口。详细设计、配置和平台说明见[下方文档导航](#文档导航)。

## 主要能力

| 能力 | 说明 |
| --- | --- |
| 三种交互入口 | CLI 用于命令与自动化，TUI 用于终端交互，GUI 用于可视化会话和任务管理 |
| 项目与会话管理 | 组织历史对话、多面板工作及独立工作目录；未指定工作目录时可使用默认路径下的会话目录 |
| 工具与文件工作流 | 检索、读取、写入和编辑文件，执行终端命令，查看工具参数、结果与错误 |
| 变更审阅 | 生成期间以胶囊汇总文件改动，右侧查看文件列表、版本差异及打开/定位操作 |
| 多智能体协作 | 将任务交给子智能体，跟踪执行状态、输出和后续交互 |
| 模型与协议接入 | 按配置接入模型供应商，并处理 Anthropic Messages、OpenAI Chat Completions 与 Responses 等协议 |
| 记忆与检索 | 提供可配置的记忆模式和 MemOS 相关存储、检索及后台处理能力；外部服务按需配置 |
| 扩展与权限 | 结合 Skill、MCP、插件、权限规则和沙箱配置扩展执行能力；实际可用范围取决于环境及授权 |

不同工具与集成有各自的运行依赖和验收条件。普通单元测试、Python 参考样本生成和真实服务验收是不同层级的验证，不能互相替代。

## 目录结构

```text
rust/
├─ crates/          Rust 工作区源码、GUI 前端及内置资源
├─ scripts/         构建、打包、服务管理与回归/验收脚本
├─ resources/       产品资源与模板
├─ skills/          技能脚本和说明
├─ plugins/         插件源码、清单及相关资源
├─ template_ingest/ 模板导入工具源码
├─ fixtures/        测试输入和基线
├─ vendor/          构建所需的第三方源码补丁与许可证
├─ xtask/           工作区任务工具
├─ docs/            分主题文档与设计说明
├─ .cargo/          Cargo 与链接器配置
├─ Cargo.toml       Rust 工作区配置
└─ Cargo.lock       Rust 依赖锁文件
```

`target/`、`dist/`、`node_modules/`、`.venv-memos-reference/`、`.memos-services/` 是构建、安装或测试时生成的本地目录，不属于需要上传的源码。`vendor/`、GUI 的 `public/`、资源和有效依赖锁文件则应保留。清理前仍需备份需要留存的测试数据。

## 五分钟上手

```bash
# 构建并启动交互式 CLI/TUI
cargo run -p poem-cli -- --tui

# 一次性提问（适合脚本）
cargo run -p poem-cli -- query "解释 Rust 的所有权"

# 运行工作区测试
cargo test --workspace
```

首次构建建议使用支持项目当前语法的较新 Rust stable 工具链；模型交互还需要配置至少一个供应商及凭据。完整安装、配置和平台说明见[快速开始](docs/01-getting-started/README.md)。

## 用 Happy 手机 App 远程操控（`poem Androidlogin`）

`crates/poem-Android` 以 Rust 原生实现 Happy 客户端协议，让 Happy 手机 App 查看并操控本机 PoemAI 会话，不依赖 Node。设计见 [plans/happy-native-integration.md](plans/happy-native-integration.md)。

```bash
# 构建（可执行文件需要 cli 特性；poem 主程序会把 Androidlogin 转发给同目录的 poem-android）
cargo build -p poem-Android --features cli --release

poem Androidlogin --server https://你的-happy-服务器   # 终端显示二维码，用手机 App 扫码
poem Androidlogin --status                              # 查看登录状态
poem Androidlogin --relogin                             # 忽略已保存凭据，重新配对
poem Androidlogin --logout                              # 删除本机凭据
```

- 服务器地址优先级：`--server` > 环境变量 `HAPPY_SERVER_URL` > Happy 官方默认地址。
- 凭据保存在用户数据目录的 `poem/happy/credentials.json`，Windows 下用 `icacls` 限制为仅当前用户。
- 手机批准即在本机执行工具：审批超时、断线、回复缺字段一律按拒绝处理。
- `poem-android.exe` 必须与 `poem` 主程序在同一目录；`build-cli-release.bat` 会一并打包。
- 状态：加密格式已与 Happy 参照实现逐字节对照通过；与真实手机的完整联调尚未完成。

## Windows 完整打包

### 构建环境

- Windows Rust MSVC 工具链、MSVC C++ 构建工具及 Windows SDK；GUI 运行还需 WebView2 环境。
- 可从命令行调用的 Node.js 与 npm，前端和内置 Node 工具使用各自的依赖清单/锁文件。
- 使用 Python 技能或相关工具时需准备对应 Python 环境；Python 与 Node.js 从宿主环境解析，不是打包后即可在任意机器完全免依赖运行。
- 首次构建和安装 npm/Cargo 依赖需要相应网络访问；本地服务打包会优先使用 `.memos-services/downloads` 中已有 ZIP，只有缺失时才尝试联网下载。

### 当前完整打包命令

在仓库根目录执行以下命令，生成 CLI、GUI、资源以及本地服务依赖：

```powershell
Set-Location D:\Desktop\PoemAI\poemcli\rust

powershell.exe -NoProfile -ExecutionPolicy Bypass `
  -File ".\scripts\package-all.ps1" `
  -IncludeLocalServices `
  -LocalServicesDirectory ".\.memos-services\windows"

if ($LASTEXITCODE -ne 0) { throw '完整打包失败，请检查上方错误和构建日志' }
```

PowerShell 换行使用反引号，反引号后不要再加空格；命令末尾不要附加中文逗号。相同参数也可以通过根目录的 `build-all-release.bat` 传递给打包脚本。

| 参数 | 含义 |
| --- | --- |
| `-IncludeLocalServices` | 准备并复制本地服务程序至发行目录，不代表这些服务会在打包时自动启动 |
| `-DownloadLocalServices` | 兼容旧命令的保留参数；常规打包会自动使用本地 ZIP，缺失时才下载。使用 `-Offline` 可禁止联网下载 |
| `-LocalServicesDirectory` | 服务解压和准备目录，此处为 `.memos-services/windows` |
| `-LocalServicesCacheDirectory` | 可选 ZIP 缓存位置，默认 `.memos-services/downloads`；缓存中已有 ZIP 时直接使用，不要求 URL 或 SHA256 环境变量 |
| `-IncludeSdk` | 可选附带 SDK 和相关示例/源码；要求仓库中存在脚本列出的完整 SDK 输入，不是上述命令的默认内容 |
| `-ValidateOnly` | 只运行输入资源与宿主工具预检，不清理发行目录；不代替实际编译、服务下载或最终发行校验 |

本地服务包括 PostgreSQL、Redis、Neo4j、RabbitMQ 及 Java/Erlang 等运行依赖；Qdrant 在当前准备脚本中为可选项，以实际准备结果为准。将服务程序放入发行包与在 GUI 设置中启用它们是两件事。

### 输出与重建

```text
dist/
├─ PoemAI.exe                桌面程序及服务模式入口
├─ poemcli.exe              CLI 程序
├─ *.dll                     必需的 Rust 运行库等文件
├─ resources/                内置技能、图标、语言等资源
├─ services/                 使用 IncludeLocalServices 时包含
├─ memos-local-services.ps1  同上，本地服务管理脚本
├─ release-manifest.json     发行内容清单
└─ sdk/                      仅使用 IncludeSdk 时包含
```

应保留整个发行目录及其资源/DLL，不要仅复制 EXE。源码构建的内部可执行文件名为 `poem-cli-app.exe`、`poem-gui-app.exe`，打包后对外命名为 `poemcli.exe`、`PoemAI.exe`。

**完整打包会先删除并重建 `dist/`。** 执行前退出正在使用该目录的程序，把需要保留的文件和数据移到其他位置。`.memos-services/windows` 与 `downloads` 是可重建的准备目录，不应上传源码仓库；删除后再次执行完整命令会重新准备依赖，并可能重新下载。

如果只想先检查资源和基本工具环境，可单独运行：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File ".\scripts\package-all.ps1" -ValidateOnly
if ($LASTEXITCODE -ne 0) { throw '打包预检失败' }
```

## 测试与验收

以下示例使用 Windows PowerShell，先进入含 `Cargo.toml` 的仓库根目录：

```powershell
Set-Location D:\Desktop\PoemAI\poemcli\rust
```

### Rust 测试与 Python 参考数据的区别

| 类型 | 用途 | 前置条件 |
| --- | --- | --- |
| Rust 单元测试 | 验证实现，直接读取已提交的测试样本 | Rust 与 Cargo 依赖 |
| Python 参考脚本 | 执行上游参考逻辑，重新生成对照样本 | Python 环境、相应 Python 包及上游 MemOS 源码 |
| 真实服务验收 | 验证数据库、消息队列和持久化集成 | 单独启动的测试服务及连接凭据；不是只运行 Python |

日常验证不需要重建 Python 样本，也不需要启动全部外部服务：

```powershell
cargo test -p poem-memory --lib

# 只验证 BM25 与分词的现有参考样本
cargo test -p poem-memory --lib python_numeric_reference
cargo test -p poem-memory --lib upstream_python_tokenizer_reference
```

完整工作区包含 Tauri GUI。首次检出或删除 `ui/dist` 后，需先在 `poemcomputer` 目录安装前端依赖并构建资源，再运行完整检查（需要 Node.js 22 和 npm）：

```powershell
npm --prefix crates/poem-gui/ui ci
npm --prefix crates/poem-gui/ui run build
cargo clippy --workspace --locked --all-targets
cargo test --workspace --locked
```

Tauri 的 `generate_context!()` 在 Clippy 和测试编译时也会读取 `ui/dist`，直接调用 Cargo 不会自动执行前端构建。CI 会按上述顺序准备资源。

`cargo test --workspace` 用于更广的工作区检查。部分真实服务用例标记为 `ignored`，普通测试通过不代表已完成服务验收。Windows 上若完整调试测试链接出现 `too many exported symbols`，这是 DLL 导出符号限制，应单独处理构建问题，不能视为测试通过。

### Python 参考环境

`.venv-memos-reference` 仅用于参考验证，不是 Rust 程序的运行依赖，也不应上传 GitHub。若环境仍存在，直接使用其中的解释器，无需激活：

```powershell
.\.venv-memos-reference\Scripts\python.exe --version
.\.venv-memos-reference\Scripts\python.exe scripts\memos-bm25-reference.py
.\.venv-memos-reference\Scripts\python.exe scripts\memos-tokenizer-reference.py
```

删除现有环境前，建议先保存依赖版本。下面的导出文件包含当前环境实际安装的包；检查是否包含本机路径后再决定是否提交：

```powershell
.\.venv-memos-reference\Scripts\python.exe -m pip freeze > requirements-memos-reference.txt
```

重建环境需要已安装 Python 3.12：

```powershell
py -3.12 -m venv .venv-memos-reference

# 已保存依赖版本时，优先按清单恢复
.\.venv-memos-reference\Scripts\python.exe -m pip install -r requirements-memos-reference.txt

# 如果没有依赖清单，可改用这一条安装下列两个参考脚本的基础依赖
# 此方式未锁定版本，不保证与历史样本生成环境完全一致
# .\.venv-memos-reference\Scripts\python.exe -m pip install numpy rank-bm25 scikit-learn jieba
```

当前部分 `scripts/memos-*-reference.py`、`*-golden.py` 固定读取本机上游路径：

```text
C:\Users\ljs\Downloads\MemOS-main\src\memos\
```

换电脑时，需准备对应版本的上游 MemOS 源码，并调整脚本中的 `source`、`upstream` 等路径。仅安装 Python 包不能替代上游源码。上面的依赖列表也不是所有参考脚本的完整依赖，运行其他脚本前应检查其导入和前置说明。

**这些参考脚本会写入仓库，不是只读测试。** 例如 BM25 脚本更新 `crates/poem-memory/tests/fixtures/memos-bm25-reference.json`；分词脚本还会更新 `crates/poem-memory/src/data/memos-stopwords.json`。重新生成后应检查差异，再运行相应 Rust 测试，不能直接把生成成功当成验证通过。两个示例不调用在线模型或外部数据库。

### 真实服务验收

现有验收入口是 PowerShell + Rust 测试，需先准备隔离的服务。不要指向生产实例：部分用例包含服务重启、进程终止、事务及持久化测试。源码目录中的 `.memos-services` 是验收时生成的本地依赖/数据目录，不参与源码分发；删除后需重新准备。

| 服务 | 准备脚本 | 启动/停止脚本 | 约定 |
| --- | --- | --- | --- |
| Redis | `scripts/memos-prepare-redis.sh` | `scripts/memos-start-redis.sh [stop]` | WSL，端口 26379 |
| PostgreSQL / pgvector | `scripts/memos-prepare-postgres.sh` | `scripts/memos-start-postgres.sh [stop]` | WSL，端口 26432 |
| RabbitMQ | `scripts/memos-prepare-rabbitmq.sh` | `scripts/memos-start-rabbitmq.sh [stop]` | WSL，AMQP 端口 26473 |
| Neo4j | `scripts/memos-download-neo4j.ps1`，下载后另行解压 | `scripts/memos-start-neo4j.ps1 [-Stop]` | Windows + JDK，端口写入实例状态文件 |

WSL 脚本使用 `apt-get download`、`dpkg-deb`，并依赖特定包名/版本和解压路径；需使用具备相应软件源与工具的发行版，不能保证任意 Ubuntu/Debian 版本直接适配。尤其 RabbitMQ 准备脚本固定 Erlang 包版本，启动脚本固定 RabbitMQ 4.0.5 目录；缺包应先修正环境/版本，不要继续运行验收。Windows `prepare-local-services.ps1` 生成的 `windows/` 目录用于本地服务打包，不能直接替代这些 WSL 验收目录。

以下以已配置的 WSL `Ubuntu` 为例，将仓库路径转为 WSL 路径；根据需要选择服务执行，首次准备会下载依赖：

```powershell
$Repo = (Get-Location).Path
$WslRepo = (& wsl.exe -d Ubuntu -- wslpath -a -u ($Repo.Replace('\', '/'))).Trim()
if ($LASTEXITCODE -ne 0 -or !$WslRepo.StartsWith('/')) { throw '无法解析 WSL 仓库路径' }

# Redis（Neo4j / Redis 验收使用）
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-prepare-redis.sh"
if ($LASTEXITCODE -ne 0) { throw 'Redis 准备失败' }
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-start-redis.sh"
if ($LASTEXITCODE -ne 0) { throw 'Redis 启动失败' }

# PostgreSQL / RabbitMQ 验收使用
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-prepare-postgres.sh"
if ($LASTEXITCODE -ne 0) { throw 'PostgreSQL 准备失败' }
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-start-postgres.sh"
if ($LASTEXITCODE -ne 0) { throw 'PostgreSQL 启动失败' }
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-prepare-rabbitmq.sh"
if ($LASTEXITCODE -ne 0) { throw 'RabbitMQ 准备失败' }
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-start-rabbitmq.sh"
if ($LASTEXITCODE -ne 0) { throw 'RabbitMQ 启动失败' }
```

Neo4j 的旧参考验收入口要求解压在 `.memos-services/neo4j-community-2026.09.0/`，不是 `.memos-services/windows/neo4j/`。在专用测试目录中准备，并先设置指向受支持 JDK 的 `JAVA_HOME`：

```powershell
# 分片下载脚本使用 PowerShell 7 的并行功能，调用 pwsh.exe
pwsh.exe -NoProfile -File scripts\memos-download-neo4j.ps1
if ($LASTEXITCODE -ne 0) { throw 'Neo4j 下载或校验失败' }
Expand-Archive -LiteralPath .memos-services\neo4j-community-2026.09.0-verified.zip -DestinationPath .memos-services
# 启动脚本会写入专用实例配置；不要将其指向已有生产数据库
pwsh.exe -NoProfile -File scripts\memos-start-neo4j.ps1 -JavaHome $env:JAVA_HOME
if ($LASTEXITCODE -ne 0) { throw 'Neo4j 启动失败' }
```

服务准备好后，在 Windows 仓库根目录执行所需验收入口：

```powershell
# 两个入口内部使用 cargo --offline；首次运行前先准备 Cargo 依赖缓存
cargo fetch --locked
if ($LASTEXITCODE -ne 0) { throw 'Cargo 依赖准备失败' }
New-Item -ItemType Directory -Force docs\memos-migration | Out-Null

# 已启动 Neo4j + Redis；读取 neo4j-instance.json 和 Redis 测试凭据
pwsh.exe -NoProfile -File scripts\memos-run-real-acceptance.ps1 -LogPrefix local-real-services
if ($LASTEXITCODE -ne 0) { throw 'Neo4j / Redis 验收失败，请检查日志' }

# 已启动 PostgreSQL + RabbitMQ；读取约定测试端口及 password.txt
pwsh.exe -NoProfile -File scripts\memos-run-postgres-rabbit-acceptance.ps1 -LogPrefix local-native-storage
if ($LASTEXITCODE -ne 0) { throw 'PostgreSQL / RabbitMQ 验收失败，请检查日志' }
```

日志写入 `docs/memos-migration/<LogPrefix>-*.log`。检查日志中实际执行的用例数和失败数，`0 passed`、全部跳过或仅编译成功不等于验收完成。若服务目录、密码文件或实例 JSON 缺失，应重新准备服务，而不是生成空文件绕过检查。

验收结束后按需停服；以下命令使用前面设置的 `$WslRepo`：

```powershell
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-start-redis.sh" stop
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-start-postgres.sh" stop
wsl.exe -d Ubuntu -- sh "$WslRepo/scripts/memos-start-rabbitmq.sh" stop
pwsh.exe -NoProfile -File scripts\memos-start-neo4j.ps1 -Stop
```

PostgreSQL 与 RabbitMQ 的参考启动脚本会将真实运行数据放在 WSL 用户的 `~/.local/share/poem-memos-*`，路径记录于各自的 `data-path.txt`；删除仓库中的 `.memos-services` 不会同步删除这些数据。Python 虚拟环境、服务安装包、数据库数据、实例密码及验收日志均不应作为源码上传。

## 文档导航

| 主题 | 内容 |
| --- | --- |
| [项目概述](docs/02-overview/README.md) | 背景、目标、能力边界与版本策略 |
| [产品与功能](docs/03-product/README.md) | CLI/TUI/GUI、工具、MCP、插件和语音 |
| [架构设计](docs/04-architecture/README.md) | 分层架构、crate 拓扑、数据流与生命周期 |
| [算法与实现](docs/05-algorithms/README.md) | Agent 循环、上下文压缩、记忆检索、DAG 调度、限流算法 |
| [安全模型](docs/06-security/README.md) | 沙箱、权限、Guardian、密钥和威胁模型 |
| [开发指南](docs/07-development/README.md) | 环境、编码规范、测试、调试和扩展方式 |
| [集成与 API](docs/08-integration/README.md) | Provider、MCP、插件、App Server 和桥接协议 |
| [部署与发布](docs/09-operations/README.md) | 构建、Windows 打包、发布清单和故障排查 |
| [配置参考](docs/10-reference/README.md) | 配置文件、环境变量、CLI 命令和退出码 |
| [示例与教程](docs/11-tutorials/README.md) | 常见任务的端到端示例 |
| [附录](docs/12-appendix/README.md) | 术语、兼容性、变更记录和贡献流程 |

## 许可证

MIT。详见[许可证与致谢](docs/12-appendix/license.md)。
