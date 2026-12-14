# 沙盒不可用时的工具降级审查

审查日期：2026-12-04。范围：`poem-cli` 的查询初始化与能力快照、`poem-tools` 的共享注册入口及执行网关、`poem-shell` 的实时策略执行，以及 Windows 的命令、LSP 和 WASM worker 的 AppContainer/受限令牌启动链路。

工作区在本次审查开始前已有相关修改；本次修复在这些修改之上继续进行，未回退其他工作。

## 行为约定

后端无法落实有效的命令执行策略时，不注册 `Shell`、`Bash`、`PowerShell`、`REPL`。继续创建查询与其他获准工具。旧对话中的命令调用和普通权限批准不能恢复已停用的入口。

文件工具继续执行路径边界、显式拒绝规则和适用的元数据保护。禁用命令不等于开放文件访问。配置类型错误和相互冲突的配置仍返回错误，避免把无效安全配置解释成默认允许。

## 发现与修复

| 发现 | 影响 | 修复位置 |
| --- | --- | --- |
| 是否移除命令依赖 CLI 调用方设置 `without_shell_tools()` | 其他共享注册入口可能向模型展示永远不能执行的命令 | `SandboxExecutionOptions::command_tools_available()`；`ToolRegistry::with_workspace_tools_full()` |
| 后端预检只接收 `SandboxPolicy`，不含独立保存的 `denyRead/denyWrite` | 即使后端声称支持策略，执行器仍会拒绝所有命令；能力快照可能误报可用 | 共享注册预检同时检查拒绝路径；CLI 快照不再为此情况报告可执行后端或宿主降级 |
| 实时配置与 `CliContext` 中的旧快照混用 | 切换设置后，工具展示、诊断与实际执行可能不一致，恢复配置后也可能继续隐藏工具 | CLI 共用 `sandbox_options_for_context()`；注册入口优先加载实时配置 |
| REPL 只在注册时检查宿主执行许可 | 直接取得工具对象调用时，不一定经过注册表的实时授权网关 | REPL 每次调用在解释器探测前检查实时策略，执行器也接入相同实时来源 |
| 文件授权网关在 `enabled=false` 时提前返回 | 显式 `denyRead/denyWrite` 可能被跳过，与命令执行器的拒绝语义不一致 | 即使关闭进程沙盒，显式路径拒绝仍参与文件检查 |
| Windows 新的 restricting SID 没有进入令牌的默认对象 ACL；进程复用不兼容的桌面对象 | 原生测试进程在命令正文执行前以 `STATUS_DLL_INIT_FAILED` 结束 | 补充本次令牌的对象 ACL，并为每次启动持有独立桌面；保留唯一 restricting SID、AppContainer 和 Job Object |
| 后端 API 与策略形状可用，但默认解释器的 CLR 初始化失败 | 模型仍看到命令工具，调用后才得到必然失败的启动结果 | 在临时工作区内执行完整隔离的固定启动探针；注册与有效后端快照共同使用预检结果；缓存 60 秒并允许过期后恢复 |
| 沙盒执行选择解释器时先在宿主试运行候选程序 | 隔离前出现未受沙盒保护的进程启动 | 沙盒路径改为只解析可执行文件，系统 PowerShell/CMD 优先，启动只发生在执行后端内部 |
| 直接调用 Windows 后端未重复核验策略形状 | `Disabled + Full` 等不支持的组合仍可能仅通过 Job Object 运行，遗漏声明的隔离 | `execute` / `execute_controlled` 共用 `enforce_policy()`，在创建进程前拒绝不支持的组合 |
| cwd 的 ACL 直接采用整体 `ReadWrite` 等级 | cwd 只在只读根目录内时，也可能获得写权限；嵌套可写目录把其父目录一起放开 | 按规范化的 cwd 与可读/可写根目录计算实际访问等级；只读策略不采用残留的可写根目录 |
| 已取消的受控执行仍先创建配置占位、启动进程 | 取消结果返回时可能已经发生副作用 | 在策略处理、工作区初始化前检查取消，在启动前再次检查 |
| `ControlledProcessExecutor` 忽略沙盒启用要求，仅检查路径拒绝 | 状态栏、文件建议等辅助命令可绕过命令工具停用，以宿主权限运行 | 无 OS 隔离的辅助网关要求显式宿主执行许可；辅助入口在解释器探测前加载实时策略并检查 |
| CMD 脚本沿用 CRT 参数转义 | 含引号或空格路径的合法命令失败，影响可写根目录验证与正常命令执行 | 对 `cmd.exe /C`、`/K` 的单个脚本尾参数保留原文，使用 `/S` 和外围引号；其他程序保留 CRT 转义 |
| LSP/WASM 共用的 stdio 启动器只传 AppContainer 能力 | 可改写工作区元数据，也可改写公开授权给应用包的外部目录 | 同时传入唯一受限主令牌、独立桌面，并固定和保护各可写根的元数据 |
| stdio 启动器给 cwd 无条件授予整体写等级，额外写根授权失败只记录警告 | 只读 cwd 被改写，或声明的文件策略没有完整落实却继续启动 | 根据 cwd 的实际根归属计算权限；拒绝不支持的等级和未列出的 cwd；额外写根设置失败即拒绝启动 |
| stdio 把 exe 复制到包临时目录 | 程序的相邻 DLL、数据文件和自身位置发生变化 | 保留原程序位置并授权其读取/执行，删除已无调用方的复制路径 |
| 并发首次初始化配置时，一次启动尚在写入，另一次已经尝试固定只读句柄 | 正常并发启动偶发共享冲突（Win32 错误 32） | 配置创建、写入、固定在会话互斥锁内完成；执行期间不持锁 |
| `getrandom 0.2` 静态依赖 `bcrypt.dll` | 完整受限令牌下，WASM worker 在进入代码前以 `0xc0000142` 退出 | 在 vendored 0.2 API 中回移植 0.3.4 的 Windows `ProcessPrng` 后端；保留系统 CSPRNG、唯一 SID 和原文件/网络边界 |
| stdio 启动器默认完整继承宿主环境 | LSP 子进程可读取宿主私有变量和凭据，文件和网络隔离无法消除该泄漏 | 使用共享环境白名单构造继承项，再合并显式请求，底层启动关闭完整继承 |
| stdio 关闭继承时，恢复宿主 profile 路径的逻辑晚于显式请求 | 调用方指定的 `USERPROFILE`、`APPDATA`、`LOCALAPPDATA` 被宿主值覆盖 | 先构造兼容 profile 默认项，再合并显式请求；保留 Windows 对包内 `LOCALAPPDATA` 的重定向 |
| inline 命令发现测试仍断言数据目录已创建 | 与无副作用发现行为及已有回归测试冲突，完整插件测试失败 | 使用独立随机 source，验证工具声明路径替换与元数据一致，且发现前后均未分配目录 |
| Windows 命令与 stdio 启动器在授权前另用宿主 PATH 查找程序 | 显式子进程 PATH 被忽略，相对 cwd 的程序路径不能解析，甚至可能改为启动宿主 PATH 中的同名程序 | 删除后端重复解析器，与实际启动共用按子进程环境和 cwd 查找程序的实现；授权解析后的原程序路径，找不到即报错 |
| Windows 授权代理接受的连接保留非阻塞模式，却直接按阻塞协议读取帧 | 数据尚未到达便把合法请求当作失败；WASM 网络撤权回归也出现 `WouldBlock` | 接受连接后显式切换为阻塞模式并成功设置读写超时，否则关闭该连接；保留逐帧截止时间、token 和实时授权检查；测试 HTTP 服务使用相同修正 |
| 命令输出在宿主中通过 `read_to_end` 无上限积累 | 子进程的 Job/进程内存配额无法限制宿主输出缓冲，持续输出可耗尽聊天进程内存 | Windows、共享 Unix 捕获及 Landlock 读线程共用有界收集，每个流只保留前 1 MiB 原始字节，继续排空并附截断提示 |
| Windows 对合法 UTF-8 文本按 CJK 字符比例猜测并重新解释字节 | `界界界界` 被改为 `LuLuLuLu`，截断处半个字符也会触发错误的整段解码 | 合法 UTF-8 按原文返回；截断时保留完整的 UTF-8、UTF-16 和 GBK 字符，提示在解码后追加 |
| Landlock 的两个执行结果构造缺少现有必填字段 | Linux 条件分支的结果未初始化 `success` 与 `resource_usage` | 正常完成按退出状态设置成功标志，超时设为失败，补充资源快照默认值；Linux 构建仍待具备交叉 C 编译器的环境验证 |

注册预检用于决定工具展示；它不能替代执行时的再次校验。配置热更新、后端变化和运行时启动失败仍须在执行层返回错误，禁止隐式转为宿主执行。

## Windows 边界

受限令牌默认对象 ACL 的修改仅作用于本次令牌及其创建的对象。独立桌面不切换宿主 GUI 的窗口站，也不向沙盒授权用户的交互桌面。保护元数据的唯一 SID 不替换为 Everyone、桌面用户或其他共享身份。

原生命令可执行不代表所有解释器可用。本机 Windows PowerShell 仍在 CLR 初始化时返回 `HRESULT 80070005`，这项兼容性问题未修复，PowerShell 的成功执行测试仍失败。`is_available()`/策略形状预检不能证明解释器能够启动。初始化失败保留隔离并报告失败，不触发宿主执行重试。

本轮补齐了上述失败的注册降级：默认解释器在独立临时目录内用完整隔离执行 `exit 0`，超时为 5 秒。失败时隐藏整组命令工具；聊天、文件工具和配置错误处理保持原语义。缓存以解释器路径、参数、PATH 和 SystemRoot 为键，结果有效 60 秒；实际工作区与其他解释器的执行仍独立检查。此改动修复的是“运行时不可用却继续展示工具”，没有将 CLR 兼容性标记为已完成。

### 继续排查的实际证据

- 原生探针在相同隔离下加载 `bcrypt.dll` 返回 Win32 错误 1114；直接打开 `\Device\CNG` 和 `\Device\KsecDD` 时，读取成功，读写访问返回 `STATUS_ACCESS_DENIED`（`0xC0000022`）。这将 CLR 启动问题缩小到了系统运行时资源的授权，而不是 PowerShell 命令内容、工作目录或脚本编码。
- 实验性地在唯一 SID 之外加入 `Everyone` 后，`bcrypt.dll` 可以加载，Windows PowerShell 进入后续初始化；STA 模式随后在 `WaitHandle.WaitOneNative` 返回 `E_ACCESSDENIED`，同一配置改为 MTA 后脚本成功。但新增的原生攻击探针发现，这个共享 SID 同时允许修改工作区外目录的 DACL，为沙盒包身份授权。因此该方案已撤回，最终令牌仍只有本次启动的唯一 restricting SID。
- 仅保留 AppContainer、改用包 SID 的元数据拒绝规则，不能阻止已有元数据写入；对应实验已撤回。独立登录身份的原型在普通用户进程下触发 `CreateProcessAsUserW` 的权限错误 1314，也未保留。禁用用户 SID 的原型又引入注册表和正常文件访问失败，未保留。
- 最终保留的改动是：沙盒 PowerShell 参数使用 MTA，规避已观察到的 STA 等待失败；CLR 启动失败追加隔离状态和未使用宿主重试的诊断。MTA 不能单独解决当前 CLR 初始化失败，依赖 STA 的脚本仍需要单独设计兼容路径。
- 新增 `world_and_app_package_write_grants_do_not_authorize_external_paths`：在临时外部目录授权 Everyone、全部应用包及受限应用包完全控制，并设置低完整性标签；真正运行沙盒子进程，验证原生写入与重写目录 ACL 均得到拒绝访问，普通工作区命令仍运行。这项测试能识别上述共享 SID 方案的越界 ACL 修改。
- 本轮进一步验证了“禁用用户 SID + 为工作区补充登录 SID 授权”的原型：外部文件写入测试失败，且 PowerShell 初始化仍遭注册表拒绝。两个令牌/ACL 实验文件均从本轮开始前的备份恢复，未保留该方案。

剩余工作需要重新设计运行时资源授权或文件系统隔离机制，并通过这些真实进程回归验证。不能将加入共享 SID、放开系统设备 ACL 或接受解释器启动失败当作兼容性修复。

### 本轮执行入口复验

新增真实子进程测试先在修复前复现：不支持的网络/文件系统组合通过直接后端入口成功执行；只读 cwd 中的源文件被覆盖；预先取消仍创建工作区配置。修复后，不支持的组合在普通与受控入口均被拒绝；只读 cwd、嵌套可写目录的父目录和同名前缀兄弟目录保持不可写，额外可写根目录仍可写；预先取消不创建进程或工作区内容。

辅助网关在所有平台的共享入口检查宿主执行许可，`failIfUnavailable=false` 本身不构成宿主执行许可。显式关闭沙盒或设置 `allowUnsandboxedCommands=true` 的既有行为仍可用；路径拒绝继续优先生效。状态栏、文件建议在沙盒要求无法满足时返回空结果，不把辅助命令失败提升为聊天初始化失败。Windows CMD 修复另以真实启动测试覆盖带引号的输入/输出文件和带空格的可执行文件路径。

### 本轮 stdio 与插件 worker 复验

先以真实子进程复现 stdio 路径的元数据覆盖、只读 cwd 覆盖、公开低完整性外部目录越界写入及不支持策略仍启动。修复后这些行为全部被拒绝；普通工作区写入、额外写根和 LSP stdio 协议继续运行。根列表全部为空时，cwd 作为显式受限工作区的兼容约定保留；一旦传入根列表，cwd 必须落入所列根内。WASM 调用方现在显式把 worker 临时目录加入读写根，保证请求/响应文件仍可用。

删除临时复制 exe 后，通过实际子进程验证 `current_exe()` 和相邻资源路径均保留。并发配置固定测试同时保留 8 次启动的句柄，验证没有共享冲突，结束后宿主仍可修改配置。

完整隔离最初使 3 项 WASM 真实执行测试以 `0xc0000142` 失败。PE 导入表确认旧 worker 静态导入 `bcrypt.dll`；对 `getrandom 0.2.17` 回移植现有 `getrandom 0.3.4` 的 `ProcessPrng` 绑定后，该导入消失，失败的 WASI 读取、只读拒绝和 HTTP ABI 测试恢复成功。补丁只新增 Windows 10+ 后端和选择分支，保留旧 API、其他平台实现及 legacy win7 分支；来源、许可证和原始 crate SHA-256 记在 `vendor/getrandom/README.poem.md`。系统 CSPRNG 返回失败时明确报错，不能把未初始化数据报告为成功。

上游随机数的 5 项 normal 测试纳入 `windows_metadata`；原生受限子进程和真实 WASI guest 均额外执行随机数调用。此修复适用于本仓库构建的 Rust worker，不改变系统 PowerShell/CLR 的依赖及启动结果。

### 本轮 stdio 环境复验

新增独立宿主进程夹具，以合成变量复现默认继承的私有变量泄漏，以及关闭继承时显式 `USERPROFILE` 被宿主路径覆盖；不修改测试运行器的全局环境。修复后两种模式均运行真正的受限子进程：私有项不继承，白名单项按模式保留，显式敏感名称仍仅按请求传入，显式 profile 基路径生效，Windows 必需启动环境仍存在。Windows 会在传入的 `LOCALAPPDATA` 基路径下附加包目录，测试验证该重定向保持在显式基路径内。LSP 协议测试和完整插件测试同时复验。

插件旧失败已修正为延迟分配的既有约定：发现 inline 命令时替换 `${POEM_PLUGIN_DATA}`，但不创建数据目录。测试采用随机 source 避免用户缓存及其他测试干扰，同时检查命令元数据与工具声明中的路径一致。

### 本轮程序路径复验

真实进程测试先复现了有效 worker 已在显式 PATH 中、stdio 仍返回找不到程序的问题。修复后用同一实现解析并授权实际镜像，覆盖 stdio、普通后端、受控后端和 SandboxManager：显式 PATH、带空格的运行目录以及相对 cwd 的程序路径均正常启动，`current_exe()`、相邻资源和隔离内随机数继续正常。该查找过程只读取路径，不启动宿主探针。

第二项回归把 PATH 明确设置为不包含 `cmd.exe` 的有效目录，验证 stdio 和命令后端均报告失败，工作区内不出现命令标记；stdio 在工作区配置创建前完成程序解析。不存在程序时不使用宿主 PATH 或隐式系统目录作为替代。系统 PowerShell 的 CLR 失败仍可复现，此次路径修复不宣称解决了该兼容性限制。

### 本轮 worker 授权代理复验

完整插件复验首先出现 `guest_rechecks_host_source_policy_between_network_calls` 的本地 HTTP 服务 `WouldBlock`。检查发现真实 worker 授权代理也从非阻塞监听器接受连接后直接读取，未恢复阻塞模式。新增延迟发送且分段传输长度/正文的真实 TCP 回归，在修复前稳定复现连接中止；修复后通过。代理现在只在成功设置阻塞模式及读写超时后处理连接，设置失败则关闭连接。

该回归还验证不发送帧的连接在期限后被拒绝，代理随后仍可处理合法请求；原有伪造 token、超大帧及实时源策略撤权测试保持拒绝语义。没有放宽网络能力或以传输失败替代撤权成功。WASM 撤权测试中的 HTTP 服务同样显式恢复阻塞模式，消除 Windows 接受连接后的读取竞态。

### 本轮显式空值与配置类型复验

真实进程回归先复现：显式传入 `PATH=""` 后，Windows 启动器仍恢复宿主 PATH，执行了本应找不到的 `cmd.exe`；原生子进程也观察到空 PATH 被覆盖。原因有两处：命令后端先丢弃所有空值，启动器的必要环境补全又把已存在的空值当作缺失项。现在保留显式空值，仅为缺失变量补充必要启动环境。

回归覆盖 stdio 的两种继承模式、直接后端、受控后端及 SandboxManager；在实际受限原生进程中读取 Windows 原始环境块，确认 `PATH`、`PATHEXT`、`LANG` 和自定义变量的空值均存在且不重复。显式空 PATH 和指向空目录的 PATH 均不能使用宿主 PATH 查找程序；stdio 的大小写混合 `pAtH` 覆盖同样生效。缺失的 `SystemRoot` 等必要变量仍正常补全，原有元数据保护与外部写入拒绝回归继续通过。

另先复现 `protectWorkspaceMetadata: "false"` 被静默接受。该设置现在通过 `Option<bool>` 反序列化；字符串、数字、数组和对象返回配置错误，缺失或 null 保持默认保护，显式布尔值继续生效。共享解析测试覆盖直接配置和 sandbox 包装配置；CLI 回归检查这些错误不会被命令工具自动停用吞掉。两项 PowerShell CLR 启动失败仍保留原成功执行断言。

### 本轮输出收集与编码复验

以真正的隔离原生进程分别向 stdout、stderr 各写入 3 MiB，并在输出完成后写入工作区标记。修复前，直接后端返回的 stdout 达到 3,145,880 字节，超过约定的 1 MiB 上限。修复后，普通后端、受控后端和 SandboxManager 均只保留每个流前 1,048,576 个原始字节，再附一条截断提示；子进程仍能写完全部输出并完成标记，证明没有在上限处停止读取或提前关闭管道。

输出收集使用固定大小的读取缓冲，并丢弃超过保留上限的数据；输出内存不再随子进程总输出量增加。上限针对原始管道字节，解码后的 UTF-8 字符串大小可能不同，另有固定的提示和解码内存开销。不会把截断改成命令执行失败。原有退出状态、超时、取消、令牌和 Job 行为保留。

受控后端与受控管理器均以真实进程验证：两条输出流超过上限后，等待中的进程仍会被超时或取消终止；超时返回有界的部分输出和提示，取消仍返回 `Cancelled`。共享进程执行器另覆盖正常完成和超时后的双流输出；边界测试覆盖空流、未达上限、恰好上限、超出一个字节、大量超出、读取中断及读取错误。

同时先复现普通合法 UTF-8 中文 `界界界界` 被已有乱码猜测改为 `LuLuLuLu`，现在有效 UTF-8 保持原文。相同问题也在 `poem-shell` 的 PowerShell 解码器中复现并修正，新增落盘输出规范化回归，确认文件中的合法中文保持不变。截断边界覆盖三字节中文、四字节表情、UTF-16 代理对以及 GBK 双字节字符，避免半个字符令整个前缀被误解码；截断提示在 Windows 解码后追加。LSP/WASM 的长连接 stdio 协议不经过命令输出收集器，因此不截断协议帧。

Landlock 的独立输出读线程也接入相同的收集器；源码检查补齐其正常/超时 `SandboxResult` 构造中缺失的 `success`、`resource_usage` 字段。已尝试 `cargo check -p poem-sandbox --lib --target x86_64-unknown-linux-gnu`，在依赖 `ring` 的构建阶段因缺少 `x86_64-linux-gnu-gcc` 停止，尚未到达本 crate 的 Linux 分支检查；不能据此宣称 Linux 构建或运行通过。

MCP、其他插件执行模型和所有平台上的完整沙盒能力仍不属于本次已验证结论。Linux/macOS 的实际运行仍需要对应平台测试。

## 回归验证

工具集成测试覆盖：命令缺席与旧调用拒绝、普通读写继续、元数据和目录联接保护、两个注册表之间的隔离、路径拒绝、无调用方覆盖时的后端预检、实时配置优先级，以及直接 REPL 调用时的实时撤权/配置读取失败。

CLI 测试覆盖：命令停用后查询仍到达测试模型、无效配置仍报错、修改设置文件后工具与诊断同步恢复。

```powershell
cargo test -p poem-tools --test sandbox_availability -- --test-threads=1
cargo test -p poem-cli --lib sandbox_ -- --test-threads=1
cargo test -p poem-sandbox --test windows_metadata -- --test-threads=1
cargo test -p poem-sandbox --lib -- --test-threads=1
cargo check -p poem-sandbox --lib --target x86_64-unknown-linux-gnu
cargo test -p poem-lsp --lib -- --test-threads=1
cargo test -p poem-plugins --lib wasm::tests -- --test-threads=1
cargo test -p poem-plugins --lib -- --test-threads=1
cargo test -p poem-shell --lib sandbox -- --test-threads=1
cargo test -p poem-shell --lib windows_runtime_probe -- --test-threads=1
cargo test -p poem-shell --lib process_gateway -- --test-threads=1
cargo test -p poem-cli --lib hook_commands -- --test-threads=1
```

本机验证结果：

本轮重新执行了沙盒完整单元测试、Windows 集成测试、Shell 完整单元测试、CLI `sandbox_`、工具 `sandbox_availability` 及下列格式检查，并尝试 Linux 交叉检查。LSP、WASM、插件完整测试及其他专项条目记录此前的验证结果。

| 检查 | 结果 |
| --- | --- |
| `poem-cli`：`--lib sandbox_` | 本轮最终代码复验 54 项通过；无效配置回归新增元数据保护的字符串、数字、数组和对象类型，含辅助命令在解释器解析前拒绝的测试 |
| `poem-tools`：`sandbox_availability` | 10 项通过，含真实解释器启动结果与自动停用命令工具、普通读写继续的验证 |
| `poem-sandbox`：`windows_metadata` | 本轮 37 项通过，1 项 PowerShell CLR 失败；新增真实双流大输出、有界保留和完成标记、超时及取消回归。另覆盖空环境、程序路径、stdio 元数据、只读 cwd、未授权/无效策略、原始程序位置、隔离内随机数，以及上游随机数 5 项测试 |
| `poem-sandbox`：完整单元测试 | 本轮 115 项通过；增加共享输出收集、双流正常完成与超时、读取边界/错误、UTF-8 原文和 UTF-8/UTF-16/GBK 截断回归；原有并发与隔离测试保留 |
| `poem-sandbox`：Linux 交叉检查 | 未通过：依赖 `ring` 缺少交叉 C 编译器 `x86_64-linux-gnu-gcc`，本 crate 的 Linux 条件代码尚未完成编译检查 |
| `poem-lsp`：完整单元测试 | 本轮 44 项通过，含真实隔离 stdio 协议交互 |
| `poem-plugins`：`--lib wasm::tests` | 本轮 34 项通过，1 项原有 GUI 测试跳过；覆盖真实 guest 随机数、只读文件、网络 ABI 和进程清理 |
| `poem-plugins`：完整单元测试 | 本轮 318 项通过，1 项原有 GUI 测试跳过；新增授权帧延迟/分段发送与空闲超时后恢复服务回归，修复 Windows 接受连接后的读取竞态；inline 数据目录维持无副作用发现行为 |
| `poem-shell`：`--lib sandbox` | 20 项通过，1 项失败 |
| `poem-shell`：完整单元测试 | 本轮 104 项通过，1 项失败（仍为 PowerShell CLR 初始化）；新增 PowerShell 合法 UTF-8 中文和落盘输出转码回归，保留元数据保护类型校验 |
| `poem-shell`：`windows_runtime_probe` | 2 项通过：缓存失败、到期恢复及程序/参数/环境变化失效 |
| `poem-shell`：`process_gateway` | 本轮 9 项通过：宿主许可、沙盒拒绝、路径拒绝、取消、超时与输出约束 |
| `poem-cli`：`--lib hook_commands` | 本轮 6 项通过：工作区信任、托管限制、路径拒绝及沙盒要求 |
| 语言包 | 4 个 JSON 可解析，中英文的两份提示文案分别一致 |
| 补丁与测试格式 | `git diff --check`、共享输出收集、Landlock、Windows 后端、环境处理、启动器、stdio 沙盒、Windows 集成测试、共享沙盒配置、插件 host/wasm 的 `rustfmt --check` 通过；`commands.rs` 和 shell `executor.rs` 保留原有其他函数的格式。vendored 文件与原始 crate 比对，35 个文件字节一致，既有文件只修改 `src/lib.rs` |

仍未通过的两项 PowerShell 测试分别是 `powershell_runs_and_cannot_write_protected_metadata` 和
`default_windows_sandbox_powershell_writes_in_cwd_and_reports_denials`，均因 Windows PowerShell
在 CLR 初始化阶段返回 `HRESULT 80070005`、退出码 `-65536`。这些测试保留原成功执行断言，未通过接受初始化失败来掩盖问题。
