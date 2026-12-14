# mika125：Mika 更新的 Poem Android 适配记录

> 核对日期：2026-12-05。分支：`mika125`。
> 源代码版本：c73f1a31814221c6394257c5cec2b974490af68a。
> 本文记录 `mika125` 在该基线上的手工适配；它不是已发布版本说明。

本次将 Mika 两个 ZIP 快照之间的更新逐项适配到 Poem。应用代码均通过手工补丁修改，未直接覆盖上游文件，也未执行批量包名、API 或函数名替换。保留 `jensen.poem`、Happy 账户与同步、电脑会话、Poem 更新服务、签名配置，以及 `poemrun`/`poemfs` 文件闸门。

两个输入为 `C:\Users\plone\Downloads\Mika-main (2).zip`、`C:\Users\plone\Downloads\Mika-main (4).zip`，上游版本从 0.1.51 更新到 0.1.54。`mika125` 是本次适配分支名，不等同于应用版本号。Poem 自身版本号尚未调整。

完整上游对比报告位于 [Mika-增量更新报告.md](D:/Mika-comparison-20261205/Mika-增量更新报告.md)，包含 2,582 个变动文件的明细与原始差异。下面只登记实际进入 Poem 工作区的改动，不将未迁移的上游功能记作完成。

## 当前功能状态

| 功能 | 当前状态 | 适配结果 |
|---|---|---|
| SSE 数据帧与停滞检测 | 已实现，首轮核心测试通过 | 统一多行/末尾事件处理，识别只有保活而无数据的连接；保留取消、代理、追踪和终止事件提前退出 |
| 多密钥轮换 | 已实现，核心模型及 Android 接线、工作区转写回归通过 | 覆盖 Anthropic、固定密钥 Responses、图片、TTS、批量 STT；每个逻辑请求不重复尝试同一把密钥 |
| Gemini 参数与地址兼容 | 已实现，首轮核心测试通过 | 兼容地址已有 `/v1`、`/v1beta`；清理不兼容的工具 schema |
| 外部工具 schema | 已实现，核心及 MCP/插件测试通过 | 处理本地引用、联合类型、缺失必填属性，保留服务端自有 `reason` 参数 |
| 通话任务进度 | 已实现，Android 回归通过 | 将滚动文本改为带任务身份的完整状态快照，捕获 UI 两次收集之间结束的快速任务 |
| 工作区视频读取、抽帧、保存 | 已实现，核心回归和 Android 编译通过；真机待验证 | 经 Poem 文件闸门按句柄解码，最多 12 帧；保存至 `Movies/Poem`，沿用确认卡 |
| 输出截断工具调用保护 | 已实现，第三轮核心回归通过 | 被输出上限截断的动作全部不执行，保留调用 ID 返回错误；连续三轮截断结束任务 |
| 提示缓存与流式错误分类 | 已实现，第三轮核心回归通过 | 动态尾部不影响稳定前缀标记；`server_error`/`api_error` 归为可重试的服务故障 |
| 大窗口记忆注入 | 已实现，核心回归通过 | 全量记忆上限随主模型上下文变化，4,000–32,000 token；同时扩充任务层与总额 |
| 沙箱文本与目录工具 | 已实现，10 项新功能测试与 2 项授权目录测试通过 | 按行读取、精确编辑、指纹检查、原子替换和不跟随链接的目录列表 |
| 设置快照持久化 | 已手工接入 15 处设置存储，核心及 Android 回归通过 | 复用 Poem 替换策略，独立临时文件、内容同步、失败清理；开启自主模式及 MCP 设置保存后再发布状态 |
| 付费视频生成 | 未迁移 | 当前没有 `video_generate`、视频服务商配置或生成卡片 |

## 文件逐项说明

以下路径相对 `poemandroid/`。表中 `C` 表示 `core/src/main/kotlin/jensen/poem/core`，`A` 表示 `app/src/main/java/jensen/poem`，`R` 表示 `core/src/main/resources/prompts`。

### 模型请求、流式响应与多密钥

| 文件 | 修改内容 |
|---|---|
| `C/model/SseFramer.kt`（新增） | 提取共享 SSE 组帧器：空行分隔，多行 `data` 合并，EOF 刷出最后一个事件，忽略注释 |
| `C/model/SseStallWatch.kt`（新增） | 使用单调时钟检测只有注释保活、长期无数据的流；超时为读取超时的两倍，0 表示禁用 |
| `C/model/HttpSupport.kt` | 流式读取接入组帧与停滞检测；保留 Poem 的请求追踪、取消和遇终止标记立即结束 |
| `C/model/OpenAiCompatModel.kt` | 已缓冲的 SSE 回复复用共享组帧器；以注释开头的 SSE 也能识别；显式缓存标在动态尾部之前 |
| `C/model/KeyRotation.kt` | 增加泛型轮换、异常调用轮换和有界 cause 链识别；401/403/429 换密钥，取消和任务预算不触发轮换 |
| `C/model/AnthropicModel.kt` | 增加动态密钥供应和拒绝回调，保留过期思考签名的恢复逻辑；兼容已有 `/v1` 的地址；相邻 user 合并后仍把缓存标记保留在动态尾部之前 |
| `C/model/Messages.kt` | 新增默认关闭、不序列化的 `uncached` 标记，供动态请求尾部使用；旧消息格式兼容 |
| `C/model/ModelHttp.kt` | 识别 `rate_limit_exceeded`，将 SSE `server_error`/`api_error` 分类为 500 服务错误，交给既有重试/备援 |
| `C/model/ResponsesModel.kt` | 为固定 API key 请求增加轮换；订阅/登录账户继续采用自己的 token 刷新流程 |
| `C/model/OpenAiSpeechModel.kt` | 普通和流式 TTS 在输出音频前遇密钥拒绝时换下一把；保留原音频格式验证与流式降级 |
| `C/model/GeminiTtsModel.kt` | TTS 增加密钥轮换，避免地址重复拼接 API 版本路径 |
| `C/model/OpenAiImagesModel.kt` | 生成与编辑图片均按请求动态设置密钥，遇拒绝时轮换 |
| `C/model/GeminiImageModel.kt` | 图片请求增加轮换与版本路径兼容，保留图片内容验证 |
| `A/settings/ProviderModelFactory.kt` | 将 Anthropic、固定密钥 Responses 接到 Poem `KeyPoolManager` |
| `A/settings/ProviderServices.kt` | TTS/图片服务使用当前可用密钥和拒绝回调，避免将多行密钥原文作为单个 key 发出 |
| `A/voice/model/VoiceAccountResolver.kt` | 已有服务商账户附带实时密钥读取/拒绝回调；配置指纹继续不包含明文凭据 |
| `A/voice/model/adapters/TtsAdapters.kt` | 将账户轮换回调传入 OpenAI/Gemini TTS |
| `A/voice/model/adapters/SttAdapters.kt` | 批量转写请求接入异常轮换；每次尝试解析当前密钥 |
| `A/voice/VoiceInput.kt` | 旧版转写入口也使用当前可用密钥和同一轮换逻辑 |
| `A/media/AndroidTranscribePort.kt` | 工作区文件转写的迁移/旧版入口均支持密钥轮换；更换密钥不重新读取工作区音频 |

### 工具参数兼容

| 文件 | 修改内容 |
|---|---|
| `C/model/GeminiToolSchema.kt`（新增） | 将 JSON Schema 转为 Gemini 接受的子集；处理 nullable、const、联合类型和缺少 items 的数组；不将 default 当 schema 修改 |
| `C/model/GeminiModel.kt` | 使用新 schema 转换；地址已有 API 版本时不重复拼接，保留 Poem 流式执行路径 |
| `C/tool/ToolSchema.kt`（新增） | 规范化外部对象参数；解析本地 JSON Pointer 引用，限制递归深度并处理循环；合并 allOf 和对象联合分支 |
| `C/tool/ToolDef.kt` | 增加 `fromSchema`，把外部 schema 转为 Poem 工具声明 |
| `C/tool/PluginTool.kt` | 插件工具使用统一外部参数转换 |
| `C/cap/mcp/McpClient.kt` | MCP 工具使用统一转换；保留 Poem 已有的单工具降级和服务端自有 reason 逻辑 |

规范化是模型参数适配，不是通用 JSON Schema 校验器。远程 `$ref` 不联网解析，过深/循环引用采用有限结构回退；工具的实际业务校验仍由 MCP 或插件执行端完成。

### 任务执行循环

| 文件 | 修改内容 |
|---|---|
| `C/agent/AgentLoop.kt` | 回复达到 `MaxTokens` 且含动作时跳过执行，逐项回报截断；连续三轮停止，完整回复后重置计数 |
| `C/agent/ReplyCalls.kt` | 为每个未执行动作保留调用 ID，并生成 `truncated_tool_call` 工具结果，保证服务商可继续接收历史 |
| `R/feedback/loop.md` | 增加截断调用的重试提示，明确动作未执行 |
| `C/learn/memory/MemoryContext.kt` | 全量注入预算采用主模型窗口的 1/16，下限 4k、上限 32k；未知窗口保持旧值；检索模式不变 |
| `C/agent/ContextBuilder.kt` | 新增 `ContextBudget.forWindow`，按增加的记忆额同步扩充任务层和总预算，知识层额度不变 |
| `C/agent/AgentLoopPrep.kt` | 准备记忆时传入主模型上下文窗口 |

`AgentLoop.kt` 同时在创建上下文构建器时采用上述窗口预算。

### 通话进度

| 文件 | 修改内容 |
|---|---|
| `A/voicecall/VoiceCallRoute.kt` | 新增 `VoiceCallTaskProgress` 和状态流，包含任务身份、最近 60 步及运行状态；旧 12 行接口保留兼容 |
| `A/voicecall/VoiceCallFeed.kt` | 以任务快照更新步骤卡；新任务创建新卡并结束旧卡；旧接口补齐一次到达的多行步骤 |
| `A/voicecall/ui/VoiceCallController.kt` | 直接收集任务快照，不再独立组合 busy 和滚动文本 |

### 工作区视频

| 文件 | 修改内容 |
|---|---|
| `C/cap/video/VideoPort.kt`（新增） | 定义视频信息、抽帧、影片库保存接口及错误；加入防溢出的均匀采样时间计算 |
| `C/cap/video/VideoCapability.kt`（新增） | 视频能力与工具组，沿用 Poem 能力折叠和提示词装配 |
| `C/cap/video/VideoTools.kt`（新增） | `video_info`、`video_frames`、`video_save`，检查工作区路径和 1–12 帧范围；保存沿用现有确认策略；取消继续向上传播 |
| `C/tool/AgentTool.kt` | 增加视频动作枚举，供日志和能力判断使用 |
| `C/assembly/TaskTools.kt` | 增加可选视频端口并登记视频工具；已有调用者不传端口时不增加能力 |
| `A/media/VideoProbe.kt`（新增） | 用已核实句柄作为 `MediaDataSource`，读取视频轨元数据和 JPEG 帧；在解码阶段缩小画面，降低高分辨率视频的内存占用；旋转宽高适配，释放解码与位图资源 |
| `A/media/AndroidVideoPort.kt`（新增） | 经当前任务 `WorkspaceKey` 与文件闸门访问视频；逐帧检查取消；先验证视频轨，再从同一文件句柄导出 |
| `A/media/VideoExporter.kt`（新增） | 分块写入 MediaStore `Movies/Poem`；限制 1 GiB，取消/失败删未完成条目，完成后发布；清理仅限本应用自己的待完成条目 |
| `A/task/TaskRun.kt` | UI 主任务创建视频端口，读取任务实际工作区；条件检查不创建 |
| `A/task/RunToolStage.kt` | 将视频端口传入 Poem 工具装配 |
| `A/PoemApp.kt` | 启动时清理本应用遗留的待完成影片条目 |
| `R/tools/video_info.md`（新增） | 元数据工具说明 |
| `R/tools/video_frames.md`（新增） | 抽帧工具说明，明确静帧/音轨能力边界 |
| `R/tools/video_save.md`（新增） | 保存工具说明和确认策略 |
| `R/entries/video_frames.md`（新增） | 折叠能力的简短入口说明 |
| `R/capabilities/video.md`（新增） | 视频能力完整说明，使用 Poem 名称与目录 |

### 沙箱文本与目录

| 文件 | 修改内容 |
|---|---|
| `C/cap/sandbox/SandboxTools.kt` | `read_file` 支持 `startLine`/`lineCount`，16 MiB 内文本返回整文件 SHA-256；超长行按 UTF-8 边界裁剪并返回字节续读位置；新增 `edit_file` 和 `list_files`；工作区覆盖采用原子替换；`**/` 匹配零层目录 |
| `C/cap/sandbox/SandboxGroup.kt` | 登记精确编辑与目录工具及参数、风险、证据记录；扩充读写文件参数 |
| `C/workspace/WorkspaceFileGate.kt` | 新增目录句柄上的属性列表、整文件指纹和 `replaceRegular`；覆盖前验证普通文件与硬链接数，保留权限，在发布前复核指纹；失败清理暂存文件 |
| `C/workspace/FdSys.kt` | `FdStat` 末尾增加可选权限和修改时间，旧构造调用兼容；NIO 测试实现填充对应属性 |
| `A/cap/sandbox/AndroidFdSys.kt` | 从 Android `fstat`/`lstat` 提供权限位与毫秒修改时间，不额外按宿主路径读取属性 |
| `C/tool/AgentTool.kt` | 补充 `EditFile`、`ListFiles` 动作枚举 |
| `C/agent/ModelRouter.kt` | 新文件工具继续只由主模型调用，沿用沙箱工具的分工规则 |
| `R/tools/edit_file.md`（新增） | 精确匹配次数、空替换、指纹和大小限制说明 |
| `R/tools/list_files.md`（新增） | 非递归默认、glob、链接与截断规则说明 |
| `R/tools/read_file.md` | 补充行读取、超长行继续位置及整文件指纹；授权目录仍采用字节读取 |
| `R/tools/write_file.md` | 补充原子覆盖、工作区指纹检查与精确编辑入口 |
| `R/capabilities/sandbox.md` | 增加新工具使用引导，说明文件指纹是乐观检查，不是与任意并发沙箱进程之间的事务 |

目录列表最多返回 1,000 项，并限制遍历数量、深度和时间；不会因为 glob 没有命中就无限扫描。`edit_file` 在构造替换结果前检查膨胀大小，工作区最多 16 MiB，授权目录最多 1 MiB。用户授权目录仍由原有 `FolderFiles` 实现负责写入版本检查；远程、无人值守等未授权任务不能通过新工具取得该访问权。

### 设置快照持久化

上游集中整理了原子文件写入。Poem 已有 `core/storage/AtomicFiles`，因此扩展现有接口，未引入上游的直接覆盖或删除目标再重试策略。以下写入均先将完整内容写到目标同目录的独立临时文件，同步内容后复用原来的替换与 Windows 有界重试；写入失败只清理本次临时文件。内容同步不等同于目录元数据的断电持久性保证。

| 文件 | 修改内容 |
|---|---|
| `C/storage/AtomicFiles.kt` | 新增 UTF-8 文本与字节快照写入；每次写入独立暂存文件，默认同步内容，不在失败时截断旧目标 |
| `A/storage/AtomicFiles.kt` | App 层现有适配器增加两个 `write` 重载，统一委托核心实现 |
| `A/settings/EnvVarStore.kt` | 环境变量使用统一快照写入，保存后才更新缓存和状态流 |
| `A/settings/DecisionSettings.kt` | 加密决策模型配置统一写入，保留明文字节清理和保存后发布状态 |
| `A/settings/PersonaStore.kt` | 去掉改名失败后的直接覆盖写，保存失败保留已发布的人格列表与激活项 |
| `A/settings/NetProxyStore.kt` | 加密代理使用统一写入；写入失败不更新缓存或通知客户端重连 |
| `A/settings/ApprovalStore.kt` | 自主模式先完成保存再发布状态，防止开启失败却已影响后续任务 |
| `A/settings/AppAccessStore.kt` | 应用访问策略快照统一写入，仍在成功后更新修订和状态 |
| `A/settings/MemorySettings.kt` | 将直接写目标文件改为完整快照发布，保留旧格式升级规则 |
| `A/settings/McpSettings.kt` | 开关、端口、历史权限、明文局域网设置及加密令牌统一写入；四项设置先保存候选值再发布 |
| `A/settings/McpUsbSettings.kt` | 本次开机令牌及电脑连接信息统一写入；删除后再改名的发布回退改为保留旧文件的替换 |
| `A/settings/DeviceAccessSettings.kt` | 加密凭据统一写入，保留撤销失败时关闭访问及删除旧许可的既有策略 |
| `A/settings/RelaySettings.kt` | 网关加密配对配置统一写入，保留原有撤销与内存关闭语义 |
| `A/settings/SmsLoginSettings.kt` | 短信登录配置统一写入，仍先撤销在途尝试、失败时保持禁用并删除旧许可 |
| `A/settings/ProviderPersistence.kt` | 服务商存储的原有写入入口委托统一帮助类，保留 Poem 配置格式和凭据处理 |
| `A/settings/McpServerStore.kt` | MCP 服务器与加密秘密的两个内部写入入口统一发布完整快照 |
| `A/settings/RecommendedTasks.kt` | 推荐任务保存不再直接覆盖旧目标，失败继续返回原有 `SaveFailed` 结果 |

此轮只整理上述设置存储；未宣称所有聊天记录、工作流、备份或技能存储均已适配。

### 回归测试

| 文件（测试目录） | 验证内容 |
|---|---|
| `core/src/test/kotlin/jensen/poem/core/model/SseFramerTest.kt`（新增） | 多行数据、EOF、注释、无冒号 data 字段和保活停滞计时 |
| `core/src/test/kotlin/jensen/poem/core/model/GeminiToolSchemaTest.kt`（新增） | nullable、联合/常量、数组 items、属性名和字面默认值保留 |
| `core/src/test/kotlin/jensen/poem/core/tool/ToolSchemaTest.kt`（新增） | 本地引用、缺失必填属性、联合 required、Unicode/转义 JSON Pointer、循环引用、字面数据 |
| `core/src/test/kotlin/jensen/poem/core/model/GeminiModelTest.kt` | 地址自带版本路径 |
| `core/src/test/kotlin/jensen/poem/core/model/GeminiTtsModelTest.kt` | 版本路径、TTS 401 换密钥 |
| `core/src/test/kotlin/jensen/poem/core/model/KeyRotationModelsTest.kt` | 包装异常 429、取消/预算排除、Anthropic 403 换密钥 |
| `core/src/test/kotlin/jensen/poem/core/model/OpenAiSpeechModelTest.kt` | 音频输出前 429 换密钥 |
| `core/src/test/kotlin/jensen/poem/core/cap/video/VideoToolsTest.kt`（新增） | 无端口隐藏、元数据与多帧、路径/数量校验、确认策略、只读任务、错误/取消和采样溢出 |
| `app/src/test/java/jensen/poem/voicecall/VoiceCallFeedTest.kt` | 一次多步、滚动窗口、快速完成任务快照与不同任务分卡 |
| `app/src/test/java/jensen/poem/voicecall/VoiceCallRouteTest.kt` | 22 步超过旧窗口仍保留、下一任务重置、快速成功任务终态 |
| `app/src/test/java/jensen/poem/voice/model/VoiceAccountResolverTest.kt` | 已解析账户实时选 key、拒绝回调和凭据脱敏 |
| `app/src/test/java/jensen/poem/media/AndroidTranscribePortTest.kt` | 文件转写遇 401 更换 key，保持同一协议且工作区文件只读一次 |
| `core/src/test/kotlin/jensen/poem/core/agent/AgentLoopTest.kt` | 截断调用即使参数能解析也不执行，连续三次停止，完整回复重置计数 |
| `core/src/test/kotlin/jensen/poem/core/model/AnthropicModelTest.kt` | 地址已有 `/v1`，以及角色合并后动态尾部的缓存标记位置 |
| `core/src/test/kotlin/jensen/poem/core/model/OpenAiCompatModelTest.kt` | 动态尾部缓存标记、不序列化临时标志、流式服务错误分类 |
| `core/src/test/kotlin/jensen/poem/core/model/OpenAiImagesModelTest.kt` | 图片生成和 multipart 编辑遇 429 换 key |
| `core/src/test/kotlin/jensen/poem/core/model/GeminiImageModelTest.kt` | 图片已有版本路径与 403 换 key |
| `core/src/test/kotlin/jensen/poem/core/model/ResponsesModelTest.kt` | 固定 API key 的 401 轮换，独立于订阅刷新 |
| `core/src/test/kotlin/jensen/poem/core/learn/memory/MemoryContextTest.kt` | 记忆预算上下限与大窗口保留更多记忆 |
| `core/src/test/kotlin/jensen/poem/core/agent/ContextBuilderTest.kt` | 记忆预算增加不挤占知识层额度 |
| `core/src/test/kotlin/jensen/poem/core/prompt/PromptLayoutTest.kt` | 登记视频入口/能力，提示词大小统计统一按 LF，避免 Windows 换行影响 |
| `core/src/test/resources/prompt-surface/sizes.txt` | 手工更新新增视频提示词与截断反馈对应的大小基准 |
| `core/src/test/kotlin/jensen/poem/core/tool/ToolRiskTest.kt` | 增加视频工具风险分类和只读入口拒绝检查 |
| `core/src/test/kotlin/jensen/poem/core/cap/sandbox/SandboxFileToolsTest.kt`（新增） | 按行读中文/CRLF、空文件/越界行、超长行继续、匹配次数、空白替换、旧指纹拒绝、原子发布失败、权限保留、暂存期间修改、目录 glob/截断/链接、膨胀限制与只读任务 |
| `core/src/test/kotlin/jensen/poem/core/cap/sandbox/FolderFilesTest.kt` | 精确编辑传递读取时指纹；过期指纹、授权目录行模式及远程任务拒绝 |
| `core/src/test/kotlin/jensen/poem/core/testing/PromptSurface.kt` | 快照比较统一 CRLF/LF，避免 Windows checkout 导致只有换行不同的假失败 |
| `core/src/test/kotlin/jensen/poem/core/agent/PromptSurfaceTest.kt` | 分层提示词大小与 token 统计统一 LF；人格测试先统一换行再截取段落，避免 Windows 下失去截断边界 |
| `core/src/test/kotlin/jensen/poem/core/storage/AtomicFilesTest.kt`（新增） | UTF-8/二进制/空快照、发布失败保留目标和清理临时文件、缺少父目录、并发写入各自暂存 |
| `app/src/test/java/jensen/poem/settings/SettingsPersistenceTest.kt`（新增） | 模拟发布失败，检查自主模式、MCP 四项设置、环境变量、人格、代理和记忆的内存状态及连接回调 |
| `app/src/test/java/jensen/poem/settings/ProviderStoreTest.kt` | 将保存失败注入点改为目标发布失败，验证上下文与每日预算回滚，不依赖旧固定临时文件名 |
| `app/src/test/java/jensen/poem/settings/SmsLoginSettingsTest.kt` | 通过真实发布失败检查撤销，明确断言保存失败及重载后仍禁用，避免临时文件名变化使测试误通过 |

`ToolRiskTest.kt` 同时补充新沙箱工具分类；`sizes.txt` 随新增文件工具提示词手工更新。

### 提示词快照基准

快照先生成到仓库外的 `D:\Mika-comparison-20261205\prompt-review-actual` 用于核对，再逐段手工修改以下仓库文件，没有直接用生成命令覆盖源文件。

| 文件（`core/src/test/resources/prompt-surface/` 下） | 修改内容 |
|---|---|
| `tools.txt` | 加入 `edit_file`/`list_files` 完整定义，更新读写文件说明与参数 |
| `layers/all.txt` | 沙箱展开后的系统说明、工具数量、精确编辑/目录定义和读写参数 |
| `layers/sizes.txt` | 全能力组合从 84 项工具更新到 86 项，记录实际字节数和估算 token |
| `system/everything.txt` | 全能力组合工具数量 85→87，加入新工具指纹，更新沙箱说明 |
| `system/phone-sandbox-offline.txt` | 离线沙箱组合 45→47 项，更新说明与指纹 |
| `system/phone-sandbox-preparing.txt` | 准备中的沙箱组合 45→47 项，更新说明与指纹 |
| `system/phone-web-sandbox-online.txt` | 网页/在线沙箱组合 68→70 项，更新说明与指纹 |
| `feedback-tools.txt` | 沙箱能力展开提示的第四项随工具登记顺序由 `search_files` 改为 `edit_file` |
| `feedback-loop.txt` | 补齐旧基准遗漏的屏幕文本 `<untrusted>` 包装；生产代码原本已有该行为，本轮没有修改此安全边界 |

## 验证记录

命令在 `D:\poem\poemandroid` 执行，使用仓库 `build.bat` 配置的 JDK 17、Android SDK 和缓存。为避免本项目默认 2 GiB 编译堆不足，当前验证临时使用单 worker、5 GiB 堆和进程内 Kotlin 编译；未修改仓库构建内存默认值。

1. 第一轮 `:core:test`：**通过，137 项，0 失败、0 错误**。覆盖 Anthropic、Responses、OpenAI 兼容接口、Gemini、图片、TTS、SSE 与 schema。该轮早于新增视频工具。
2. 视频、MCP 和插件测试：**通过，46 项，0 失败、0 错误**。包含 MCP HTTP/旧 SSE/stdio、插件工具与 7 项视频工具测试。
3. 执行循环、进度工具、Anthropic/OpenAI 与视频的第三轮核心回归：**通过，141 项，0 失败、0 错误**。其中含三项新截断保护测试、动态尾部缓存测试和错误帧分类测试。
4. Android 完整主代码/单元测试源码编译及定向回归：**通过，167 项，0 失败、0 错误**。包括 ProviderStore、账户解析、语音适配器、统一语音入口和通话任务流。
5. 大窗口记忆、图片/Responses 轮换、提示词/风险约束：151 项中 150 项通过；唯一失败是 `sizes.txt` 的 CRLF/LF 差异，统计字节数完全一致，已修复比较逻辑。该次失败中断了后续 Android 转写测试与 APK 打包，不能将二者记作完成。
6. 沙箱文件工具及上述核心回归：**172 项通过，0 失败**；另 9 项完整提示词快照场景在仓库外生成用于人工核对，生成模式不计为基准比较通过。该轮 **17 项 Android 转写测试通过，debug APK 打包成功**；当时尚未包含后续设置持久化修改。日志 `D:\Mika-comparison-20261205\mika125-validation-files.log`。
7. 最终综合定向回归：**296 项核心测试、289 项 Android 测试全部通过，0 失败、0 错误、0 跳过**，共 585 项。核心包括 9 项提示词快照的普通基准比较、10 项文件工具及 4 项快照持久化测试；Android 包括 6 项新保存失败测试、96 项服务商存储测试，以及本轮接入的全部设置存储、工作区转写、语音账户与通话进度用例。此次没有传入快照生成属性或仓库外 init-script。`:app:assembleDebug` 同轮成功，完整构建耗时 11 分 27 秒。日志 `D:\Mika-comparison-20261205\mika125-validation-final.log`。
8. 后续已接入小米 10 Pro（Android 13 / API 33），使用 `jensen.poem.dev` 隔离安装完成 **50 项设备定向测试：47 通过、3 项硬链接测试因系统限制跳过、0 失败**；随后重复 3 项通话输入/分卡用例均通过。设备覆盖 Android 文件描述符、设置保存、视频解码/MediaStore 和界面；修复通话 Dialog 的全屏测量、键盘缩放及短窗口控制区滚动问题。正式 release 重建/验签成功，perf 优化隔离包安装后 3 次冷启动均成功。详细证据与限制见 [MIKA125-DEVICE.md](MIKA125-DEVICE.md)。上述 585 项仍专指主机定向测试，不与重复设备轮次相加，也不表示运行过完整 core/Android 测试全集。

以上各轮存在重复测试，不将 137、46、141 等轮次相加作为独立测试数量；585 是最终单轮中两个模块实际执行的测试数量。第三轮与早期 Android 定向回归的完整构建日志位于 `D:\Mika-comparison-20261205\mika125-validation.log`。迁移基线 `7df4a1bd0` 的 120 个改动文件均在本文登记；后续设备验证的 10 个改动文件及 `git diff --check` 结果单独记录在设备报告。

先前默认堆不足的失败构建和并行编译产生的旧 core 接口错误，不计作有效验证结果。

### Debug 安装包

- 文件：[app-debug.apk](D:/poem/poemandroid/app/build/outputs/apk/debug/app-debug.apk)，221,971,962 字节，已包含后续真机定位的通话窗口修复。
- 构建完成时间：2026-12-05 15:47:48 UTC（洛杉矶时间 2026-12-05 07:47:48）。
- SHA-256：`7C8B693A008CEACE6A5860AF1A790FF054E73804167A70CA626619231C2DB602`。
- `aapt dump badging` 核对：使用 `-PdevInstall` 的 `jensen.poem.dev`、`Poem Voice Edition`、版本 `0.1.43`/`44`，min SDK 29、target SDK 35、compile SDK 36。原应用 `jensen.poem` 保留。
- `apksigner verify --verbose` 通过，APK Signature Scheme v2 有效，1 个签名者。这是本地 debug 产物，不是正式发布包。

## 尚未迁移的上游功能

本轮尚未完成全部 Mika 更新，以下功能仍需后续逐文件适配及端到端验证：

- FrontDesk 常驻前台、聊天/语音共同派单与任务托盘。
- 小应用清单、SQLite 数据、动作引擎、撤销、导入导出、WebView 和市场。
- 手机数据直接读写及对应 helper 协议。
- 离线识别模型、资源下载管理和离线语音 UI。
- Telegram、Discord、Slack 频道及其后台生命周期。
- 付费视频生成、视频服务商设置及聊天媒体卡片。
- 系统数字助理、胶囊框选截图与对应系统入口。
- 任务手机席位、执行窗口、全局暂停、队列/恢复等运行架构更新。
- 标准技能的 GitHub/压缩包/YAML/附件导入与来源跟踪。
- 沙箱后台作业、项目环境变量、HTML 预览、其他文件导出与备份改动（本轮已迁移按行读取、精确编辑和目录列表）。

Poem 原有的批量改名、Happy/电脑端集成和安全文件访问使上述内容无法通过直接合并替代手工适配；后续应继续按完整功能链迁移，而不只增加界面入口。
