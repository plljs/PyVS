# Poem 身份与数据迁移状态

更新日期：2026-11-16。工作区：`D:\poem\poemandroid`。

本记录针对当前 Android、core、Happy 模块和随项目分发的工具。工作区没有 `.git`，因此不提供虚构的提交号或“干净工作树”结论。对照材料为用户提供的两个源码 ZIP、当前源码、此次修改前保存的局部副本和构建日志。未修改线上服务器或用户手机上的正式应用。

## 身份与登录

- 已确认：正式 Android `applicationId` 为 `jensen.poem`；独立设备验证使用 `jensen.poem.dev`。
- 已确认：`about/PoemLinks.kt` 中项目仓库、问题反馈、发布列表和更新 API 均未配置，不回退到上游 APK 更新源。
- 已确认：账号登录、注册、两步验证及账号接口沿用 `ComputerHub` → `happy-link/src/main/kotlin/jensen/poem/happy/link/RelayLogin.kt`、`AccountApi`；没有新增独立的 Poem 用户认证协议。手机和电脑共用该账号凭据。
- 已确认：首次进入不强制配置模型/API；保留按需的手机功能引导。第三方模型服务自身的登录仍属于对应模型服务，不替代应用账号登录。

主要证据：`app/build.gradle.kts`、`app/src/main/java/jensen/poem/about/PoemLinks.kt`、`computer/ComputerHub.kt:loginRelay/loginTwoFactor/accountCall`、`ui/Onboarding.kt:start`。

## 此次补齐的数据迁移

1. **偏好字段与文件**：`compat/PoemIdentity.kt` 统一文件命名，并在字段标识边界将旧身份映射到 Poem/Jensen。当前 Poem 文件优先，同文件的规范字段优先。字符串值、字符串集合和用户内容不作名称替换。
2. **未打开功能的数据**：启动时扫描已有品牌偏好文件，不必等待用户逐个打开相应页面。第三方 SDK 的非品牌偏好文件不在该扫描范围内。
3. **旧偏好文件退役**：Poem 文件和迁移标记提交成功后才清理正常可读的重复源文件。已完成 v4 的迁移不重新导入旧字段，避免恢复用户后来主动删除的设置。空或无法确认内容的源文件保留；清理失败不阻止读取已提交的 Poem 设置。
4. **ADB 配对身份**：旧包装密钥只用于读取；读取成功后用 Poem 包装密钥重新加密同一身份。保存失败保留恢复来源，解除配对同时清理对应历史别名。
5. **微信及其他凭据**：新写入使用 Poem 密钥。补齐旧微信 `*-wechat-account` 与此次项目 `*-wechat` 两套历史别名的读取关系。密钥创建在进程内同步，避免并发初始化覆盖密钥。
6. **工作区文件**：启动时将历史输出目录迁入 `.poem_legacy`。已有目标不覆盖，另存带序号的目录；不跟随链接，不重写用户附件内容。旧工具路径在文件入口规范化。
7. **静音恢复记录**：合并旧记录，当前 Poem 记录优先，原子发布后标记旧源已迁移，避免后续反复导入已恢复的记录。
8. **原子写入**：运行记录和 ADB 包装文件共用可靠的替换实现；Windows 短暂占用时有限重试，不先删除原目标。
9. **已有密文主动转换**：应用存储初始化前，明确登记的 17 个密文文件、9 组偏好存储及服务商密钥映射会尝试由已有历史密钥解密，再用 Poem 密钥重加密。核验明文字节一致后才原子发布，不重新序列化密文中的业务 JSON。已转换数据不重复改写，损坏、暂不可读、链接路径或超限数据保留来源，后续可重试；不删除旧 Keystore 密钥。

主要证据：`compat/PoemIdentity.kt`、`core/src/main/kotlin/jensen/poem/core/compat/PoemWorkspaceFiles.kt`、`core/src/main/kotlin/jensen/poem/core/adb/MigratingAdbKeyStore.kt`、`settings/KeyCipher.kt`、`cap/phone/shell/adb/AndroidAdb.kt`、`cap/phone/shell/AudioMuteLedger.kt`、`core/src/main/kotlin/jensen/poem/core/storage/AtomicFiles.kt`。

## 此次发现并修复的功能连接问题

- `RootfsInstaller` 原先把真实 Poem 客户端覆盖为调用自身的 shell 脚本。现在真实客户端写到 `usr/local/bin/poem`，历史命令只作为入口转发；配置标记升至 v2，让已安装的错误配置可以重新修复。
- 应用容器补回分享草稿、个人助手、任务排队、画中画声音操作、MCP 历史记录与通话能力、USB 任务归属迁移、服务商及主动任务用量预算。
- 恢复“完全退出”期间的后台恢复约束，以及启动清理、自动归档和教学期间的任务门禁。
- 接回文字/图片系统分享的接收、取消、重建与草稿持久化流程，分享不会自动提交任务。
- 接回已有的个人助手、文件库、教学及通话页面；补回侧栏搜索和命中消息跳转；通知打开本地对话时切回手机侧。保留现有电脑与账号导航。
- `poem_*` 自身 UI 工具请求接入现有导航与浏览器。
- 修复 Android 测试中迁移后仍调用旧主题函数入口的问题，完整测试 APK 已能编译。
- 真机发现原生启动器虽已改名为 `libpoemrun.so`，二进制仍输出旧握手，导致运行环境准备失败。现已从当前 C 源码重新编译，并在 `preBuild` 加入原生源码和产物的 SHA-256 校验，防止再次打包过期二进制。
- 校验既有运行环境归档及锁定依赖后，离线刷新其中的应用客户端。逐条比较确认仅移除旧客户端、加入 Poem 客户端，上游条目的字节、类型、权限、链接和时间戳不变。这不是重新下载全部第三方依赖的完整重建。
- 真机发现 MIUI 禁止应用创建硬链接，原先设备文件导入的完整文件发布因此失败。新增 Poem 自有 JNI 文件库，经已打开的目录句柄调用 `renameat2(RENAME_NOREPLACE)`；同名文件、悬空链接均不可覆盖，也不降级为先检查再重命名。发布后继续核验文件身份；并发发布只能有一个成功者。

主要证据：`PoemApp.kt`、`ui/MainActivity.kt`、`ui/Navigation.kt`、`ui/ChatDrawer.kt`、`cap/sandbox/RootfsInstaller.kt`、`cap/sandbox/RuntimePreparer.kt`。

## 需要保留的兼容边界

- 旧广播、旧序列化类型、历史工具名、旧命令入口和旧密钥别名用于读取历史数据，不再作为新业务命名。
- WebView 1.12.1 的 `ProfileStore` 提供查询、创建和删除配置，未提供配置重命名或复制接口。新安装用 `poem`；已有 Poem 配置优先；只有旧配置时继续读取它，以保留 Cookie、localStorage 和 IndexedDB。没有直接搬动 WebView 内部数据库。该处理属于读取兼容，不能宣称旧配置目录已物理改名。
- 已登记的历史密文在启动时主动转换，新写入使用 Poem；无法认证的数据保持原样。该扫描不是对整个磁盘或未知第三方文件强行改写，也不提前删除仍可能需要的历史 Keystore 密钥。
- `jensen.poem` 是独立新包，不能直接读取另一应用包的私有沙盒。这里的迁移作用于当前包可访问的历史数据，不代表跨包自动导入旧 Mika 安装的数据。
- 上游法律归属及第三方许可证不作为产品作者字段伪装替换。第三方依赖地址不等同于待配置的 Poem GitHub 仓库地址。

## 验证记录

### 构建和聚焦回归

新原生启动器、文件发布库、开发 APK 和完整测试 APK 均已构建，独立安装到已授权的 Mi 10 Pro。两份 Poem 自有原生产物均通过源码重新编译的逐字节比较，文件库采用 16 KB LOAD 对齐。构建入口仍为 `build.bat`，工具链在项目 `environment` 中。

`D:\poem\reports\continuation-file-publication-build.log` 记录本轮 app 412 项聚焦单测通过，无失败、无跳过。明细为 `D:\poem\reports\continuation-final-rekey-focused-tests.json`。涵盖密文转换、身份与偏好、Happy 电脑凭据和模型同步、服务商/API 设置、代理、记忆和主动任务、通话与语音设置。此前 core 31、Happy 两模块 153 及 CLI 87 项通过的记录保留，不能把不同时间的结果拼成一次最新全量通过。

运行环境刷新工具的 6 项 Python 测试全部通过，日志为 `D:\poem\reports\continuation-final-runtime-refresh-tests.log`。归档逐条比较结果在 `D:\poem\reports\continuation-runtime-archive-verification.json`。

### 完整单测与限制

本轮最终业务源码已完整复跑：日志为 `D:\poem\reports\continuation-final-full-validation.log`，逐项失败和前后差异为 `D:\poem\reports\continuation-final-full-failures.json`。core 3857 项中失败 42、跳过 5；app 2707 项中失败 61、跳过 4；Happy 两模块 153 项全部通过。合计 6717 项、103 项失败、9 项跳过。与本轮首次全量比较，没有新增失败，文档路径错误已修复。APK 的 assembleDebug 任务完成，但整条命令因这两组单测失败返回失败，不能称全量构建与测试全绿。

失败初步归类：19 项在创建符号链接时遇到 Windows 权限限制；29 项缺少 POSIX/unix 文件属性；9 项缺少 POSIX 可执行程序；7 项在工作区句柄路径核验处失败；1 项暴露 Android Log JVM 桩问题；38 项为相关断言或间接失败，尚未逐项排除产品缺陷。JVM 的 NIO 近似实现使用宿主路径和 unix 属性，不能代表手机上的 Android 目录句柄实现。没有为使 Windows 通过而放宽手机文件安全门禁、删除测试或伪造通过结果。

`D:\poem\reports\continuation-windows-filesystem-probe.log` 用当前编译类复现了正常文件在 Windows 上被 NIO 近似实现拒绝：句柄路径的反斜杠与门禁拼接的斜杠不一致，且读取 unix 属性抛出不支持异常。它解释了一类间接失败的共同前提，但不能代替逐项业务测试或直接证明全部剩余断言无缺陷。

### 真机验证

正式包 `jensen.poem` 未覆盖、未卸载，也未读取其私有数据。设备验证仅使用 `jensen.poem.dev` 及测试包；沙箱执行测试使用独立测试根目录。账号凭据测试使用临时测试密钥，不登录真实账号或输出实际令牌。

`D:\poem\reports\continuation-final-device-storage-fixed.log`：43 项中 40 项通过、3 项按原有 assumption 跳过、0 失败。覆盖以下内容：

- 6 项迁移测试：真实 SharedPreferences、Android Keystore 历史密文转 Poem 密钥、工作区文件迁移、链接拒绝、已安装客户端修复，以及真正执行 APK 中的 Poem 原生启动器。
- 分享导出、文件门禁与原子发布：同名文件和悬空链接拒绝、中文/emoji 文件名、并发发布仅一个成功、FIFO 拒绝和目录置换安全。
- 随包运行环境下的 busybox、shell 管道、Python/Node 时区、输出保存、独立工作区、超时和输出限额；禁网状态不能访问宿主套接字或借 `/proc` 访问宿主根目录。

3 项跳过均因为测试夹具无法在该设备建立硬链接，不表示这些断言已通过。该限制也暴露了实际导入发布缺陷，已用不依赖硬链接的原子发布修复，并通过设备验证。

页面测试因 MIUI 对通用 AndroidX 测试页面拦截而一度中断。调试变体增加应用自有、不可被外部启动的测试页面，并从前台启动测试，不更改系统安全开关。旧仓库文档地址断言已按“GitHub 留空、复制当前 Poem 指引”的需求修正。最终 `D:\poem\reports\continuation-final-device-ui-verified.log` 记录图片分享 2 项、电脑连接页 9 项全部通过，无失败、无跳过。

两组最终设备套件合计 54 项：51 项通过、3 项跳过、0 失败。 开发包实际安装状态也已核对为 Done，版本与当前随包运行环境一致，不仅是隔离夹具通过。最终正常包名的 Debug APK 已用不带开发包参数的 `:app:assembleDebug` 单独构建成功，日志为 `D:\poem\reports\continuation-final-production-build.log`；未将其安装到正式应用上。文档一致性 4 项也已通过，日志为 `D:\poem\reports\continuation-final-ui-test-build.log`。

## 名称审计范围（前次记录）

`D:\poem\reports\continuation-identity-audit.json` 记录 `app/src/main`、`core/src/main`、两个 Happy 模块与 `tools` 的文件名和文本扫描，以及本轮原生启动器与归档核对。清除了旧包名目录下的空目录；该扫描范围没有 Mika/Wangzan 命名文件。42 行文本命中分布于 16 个文件，属于历史读取边界、兼容测试、迁移说明或第三方法律归属。运行环境归档也不再含旧命名客户端条目。构建目录、环境、依赖、用户内容和整个磁盘不属于本次文件名扫描范围。

前次记录中的 38 项间接失败已继续拆解，见下方增量证据；不把 103 项 Windows 失败直接等同于 103 个手机产品缺陷，也不将未验证的行为视为已通过。


## 增量迁移与验证（2026-11-16）

### 产品身份、联系方式与分发

扩展正则加入带空格的旧作者英文拼写，发现并修复了此前窄扫描漏掉的内容。所有 11 种语言的关于页作者统一为 Jensen，数据说明明确区分模型服务商和 Happy Relay 登录、连接与同步。旧作者微信二维码已从资源中移除；`QrImage` 的联系图片保持未配置，不把旧联系地址伪装为 Poem 联系方式。

无发布源时不显示自动更新开关与无效的发布列表按钮，更新行说明发布源未配置。无公开 Issue 地址时，反馈面板仍可独立打开诊断预览、复制和分享；以后配置 Issue 地址时才显示对应外链。

README 及五份现有译文、电脑安装、Agent 安装与快速路径、FAQ、隐私说明和贡献指南改为当前 Poem 的本地源码/APK 分发流程。移除了上游下载、统计徽章、社交群和作者联系入口；不填写虚构的 Poem GitHub 地址。文档不再要求首次启动重填 API，保留已有 Happy 登录、同步和模型导入路径。维护者说明按实际 Gradle 配置说明 perf 使用 debug 签名。新增本地分发说明为 `docs/source-distribution.md` 与英文对应文件。

`D:\poem\reports\continuation-expanded-identity-audit.json` 扩展扫描了正式源码、Happy 模块、工具文件名和产品文档。当前相关源码文本仍有 42 行、16 个文件，分别为历史数据读取/运行环境修复、迁移夹具或法律归属；相关源码和工具文件名没有旧品牌命中，产品分发文档没有旧上游下载/联系 URL。上游法律声明保留；任务回放的历史 PR 链接已明确标为实现溯源。二进制与归档证据仍单独记录，不能由文本扫描推导其内容。

### 完全相同的业务断言在 Android 执行

Gradle 的 `stageFileGateDeviceContracts` 把选定原始 JVM 测试源码逐字节复制到 Android 测试源码目录。只替换平台夹具：文件门禁使用真实 `AndroidFdSys`，中文资源规则使用 Android 资源；不改生成源码中的断言，也不修改原始 JVM 测试。

`D:\poem\reports\continuation-exact-contract-device-tests.log`：63 项通过、零失败、零跳过。覆盖运行环境解包、附件导入、用量统计、微信图片存储/通道、网页下载与上传暂存。与 Windows 失败清单按类名及方法名逐项匹配，有 40 项原始失败断言在该设备直接通过。明细见 `D:\poem\reports\continuation-device-contract-failure-mapping.json`。

该次运行明确未选择依赖硬链接夹具的 WebDownloadsTest 与 UploadStagingTest 对应用例，不把它们算作已通过。随后又准备了安装器、技能同步、进程参数、AndroidSandboxRunTest 和 SandboxPathsTest 的相同源码测试；新增测试 APK 已编译，但在设备重连前不宣称这些新增用例通过。AndroidSandboxRunTest 的硬链接混合夹具同样列为待覆盖边界。

`D:\poem\reports\continuation-device-contract-source-parity.json` 记录当前 12 个原始/生成测试文件逐字节一致及 SHA-256，并列出平台夹具和尚未执行的新增套件。

### JVM 后端补齐与回归

审查还发现测试专用 `NioFdSys` 没有实现硬链接，因此默认“不覆盖发布”在具备 POSIX 支持的 JVM 上也无法正常工作。现补齐 createLink 与错误映射：目标存在时报 EXISTS，保留源文件，不删除或覆盖目标。安卓实现仍使用已验证的原生 renameat2。新增两个直接测试在 Windows 上通过，覆盖跨目录中文名称发布、目标冲突及并发仅一人成功、失败者源文件保留。

`D:\poem\reports\continuation-product-identity-verified-build.log` 和对应 focused-tests JSON 记录本轮 21 项聚焦测试全部通过，同时开发 APK 和完整 Android 测试 APK 构建成功。涵盖全部语言作者/服务说明、未配置联系方式、产品文档 URL、README 译文/生成段落、文档路径及 JVM 发布原语。

### 当前边界

重新安装本轮开发包时，ADB 列表为空，命令返回 device not found，未覆盖或卸载正式应用。此前真机结果仍保留，但本轮关于页及新增安装器等测试尚需手机重新连接后验证。开发包已通过 aapt 核对为 jensen.poem.dev，测试包为 jensen.poem.dev.test。

Goal 保持进行中。本轮全量命令已结束：core 3860 项中 42 项失败、5 项跳过；app 2709 项中 61 项失败、4 项跳过；Happy 两模块沿用未变输入的 153 项通过结果（任务 UP-TO-DATE）。合计 6722 项、103 项失败、9 项跳过，与前次逐方法对比没有新增或消失的失败。日志为 `D:\poem\reports\continuation-expanded-full-validation.log`，完整失败及差异为 `D:\poem\reports\continuation-expanded-full-failures.json`。正常包名的 assembleDebug 已完成，但整体命令因单测失败返回失败，不能称全量全绿。

## 源码与构建续验（2026-11-16）

用户已明确暂时只验证源码和构建。本次没有查询 ADB、安装 APK 或访问手机数据；关于页及新增设备契约测试仍保留为未执行。

飞书连接器此前只在内存映射旧字段，并继续使用旧目录。本次补齐默认目录的实际迁移：旧目录整体以不覆盖目标的重命名发布到 Poem 目录，SQLite 与 WAL/日志、用户文件一起保留；只持久化转换已知的 URL/token 字段名，不替换凭据值和用户文字。新目录或新字段优先，已有两个目录时不自动混合数据库。显式配置路径保持只读兼容语义，帮助命令不触发迁移。

迁移使用外部迁移锁和连接器实例锁。Windows 在重命名前释放旧目录内的锁句柄，避免自身导致目录拒绝访问；期间如果其他消费者打开文件，重命名失败并保留旧目录。POSIX 使用平台独占重命名原语，原语不可用时停止迁移。字段写入失败时保留已迁移且仍可读取的旧键配置，后续启动重新转换。拒绝符号链接及 Windows 目录联接。Linux/macOS 分支本机没有执行，不能由 Windows 测试推导为这些平台通过。

完整飞书连接器套件本次运行 64 项，零失败、零错误，记录 8 个跳过（包含符号链接子测试、POSIX 权限及已有平台限制）。Windows 下整目录迁移、数据库及 sidecar 字节保留、实例占用、并发迁移锁、目标竞态、失败重试、目录联接拒绝均已直接验证。日志为 `D:\poem\reports\continuation-feishu-directory-tests.log`。依赖使用已有的本地隔离目录，没有安装或更新全局依赖。

另修复两处测试规则仍匹配旧包名的遗漏：架构依赖规则现在扫描当前 Poem 包，并断言确实找到核心与 App 依赖；文档规则不再把本项目导入当作外部库，并纳入 Happy 模块源码。飞书配置字段与工具名分别检查。该变更补强验证本身，未改写 Android 业务实现。

最终定向命令的 Debug APK 和 11 项文档/架构测试通过，日志为 `D:\poem\reports\continuation-source-only-build.log`。APK 与此前交付哈希一致。扩展名称审计刷新为 57 行、16 个文件，新增命中来自实际迁移读取和迁移测试；旧品牌源码/工具文件名为零，产品文档旧上游分发联系 URL 为零。明细、改动源码哈希和平台跳过边界见 `D:\poem\reports\continuation-source-only-verification.json`。本次没有重跑完整 JVM 套件，上方 103 项失败是最近一次全量快照，仍待按平台证据逐类收尾。

## 多别名与凭据数据修复（2026-11-16，后续增量）

继续源码审计确认原偏好迁移只按目标名去重，多个旧文件映射到同一目标时会漏掉独有字段；已有迁移标记还可能导致后续恢复的别名未合并即进入清理。现在启动扫描按目标聚合所有别名，以目标文件优先、Poem 别名其次、其他旧别名稳定排序的顺序合并。全部来源读取后统一提交，提交成功才尝试清理非空来源；读取或提交失败保留来源，清理失败可重试。旧版完成标记不再跳过后来恢复的来源。已规范且没有旧来源的读取不提交、不创建旧设置文件。扫描纳入仅存 XML 备份文件的条目；Android 原生恢复行为的新增设备测试仅编译，不宣称已运行。

还确认通用字段替换会把电脑凭据的动态 ID 后缀当作品牌字段，导致两个不同 ID 的凭据键碰撞。本次仅迁移模式字段，配对电脑凭据的动态 ID 保持原样。真实编译类探针在修复前将两条记录变为一条，修复后保留两条；日志分别为 `D:\poem\reports\continuation-credential-key-collision-before.log` 与 after 对应文件。新增回归使用真实 AES-GCM 密文和电脑存储接口验证原 ID、电脑列表、当前选择、各自令牌和密文字节均保留；不尝试猜测或恢复此前已被其他版本覆盖的数据。

JVM 测试专用文件后端也复现了两个问题：源文件缺失时，过宽的重命名错误回退会删除已有目标；Windows 句柄路径使用反斜线，与文件门禁的统一路径形式不一致。现移除删除目标的错误回退，并统一句柄路径。保留 unix 身份属性与硬链接检查，没有以伪造链接数的方式放行。启动参数测试的宿主路径使用本机路径对象，沙箱内的 POSIX 路径保持原断言。

三项新回归在修复前实际失败，修复后与偏好、密文、电脑存储、模型同步、启动参数及 JVM 发布测试一并运行，合计 67 项全部通过、零跳过。详见 `D:\poem\reports\continuation-key-and-nio-regression-after.log` 与 focused-tests 对应 JSON。Happy 两模块另以强制重跑方式执行，153 项通过，日志为 `D:\poem\reports\continuation-happy-login-recheck.log`，不是只复用 UP-TO-DATE 结果。

凭据 ID 和 JVM 后端修复前的一次完整重跑记录为 `D:\poem\reports\continuation-preference-alias-full-validation.log`：core 3861 项中 42 项失败、5 项跳过，app 2720 项中 59 项失败、4 项跳过；Happy 两模块沿用未变输入的 153 项结果。相较先前 103 项失败，启动参数的两项跨平台断言修复，无新增失败。此快照早于后续三项修复，不能代替最新源码的全量结果。

## 当前源码与完整测试结论（2026-11-16）

本节是上述历史快照之后的最新结果。用户限定为源码和本地构建验证；本次没有查询 ADB、安装 APK、执行新增设备测试或访问手机数据。正式应用标识保持 `jensen.poem`，Happy Relay 登录、账号保存与模型同步继续使用现有实现，GitHub 发布源保持未配置。

### 完整测试快照

执行 `build.bat :app:assembleDebug :core:test :app:testDebugUnitTest :happy-link:test :happy-crypto:test --continue`，日志为 `D:\poem\reports\continuation-source-build-final-validation.log`，逐项结果为 `D:\poem\reports\continuation-source-build-final-failures.json`。

| 模块 | 测试记录 | 失败 | 跳过 |
| --- | ---: | ---: | ---: |
| core | 3863 | 42 | 5 |
| app | 2721 | 57 | 4 |
| happy-link | 120 | 0 | 0 |
| happy-crypto | 33 | 0 | 0 |
| 合计 | 6737 | 99 | 9 |

Happy 两模块在此完整命令中为 UP-TO-DATE；上节单独强制执行的 153 项通过记录仍适用于未变输入。完整命令因 core/app 单测失败返回失败，尽管 assembleDebug 已完成，不能称全量全绿。

安装器此前 14 项测试均在创建测试实例时失败，原因是临时包夹具的普通文件清理调用 POSIX 权限 API。现仅将这处夹具清理改为普通递归删除，保留实际产品和测试主体中的权限、链接与文件门禁检查。14 项已进入主体，3 项通过，另 11 项在实际 POSIX/unix 操作处失败。与先前 103 项失败基线相比，两项启动参数和三项安装器失败消失，一项下载命名测试改为显式暴露 unix 属性异常；该下载测试的原始源码未变，并有先前 Android 通过记录。

### 逐项证据与未验证边界

当前 99 项失败的分类见 `D:\poem\reports\continuation-current-failure-evidence-audit.json`：41 项相同源码、相同方法的原始断言曾在 Android 通过；13 项直接遇到 Windows 符号链接权限限制；9 项缺少 POSIX 命令；26 项直接遇到本机缺失的 unix/POSIX 属性；另 9 项间接断言及 1 项 Android Log JVM 桩错误，已通过隔离执行原始方法捕获底层 unix 属性异常。

隔离诊断没有替换测试断言或文件门禁。每个 Gradle Test 任务只执行一个原始失败方法，JDK Flight Recorder 记录其异常调用栈；10 项均捕获到 `NioFdSys` 的 `View 'unix' not available`。选择清单、紧凑证据及原始 `.jfr` 均保留在 reports，证据文件为 `continuation-isolated-gate-exception-evidence.json`。约 953 MB 可再生成的 JSON 导出已删除，原始记录未删除。

这些分类解释已观察到的首个阻断条件，不证明其后续分支没有问题，也不替代当前新增迁移测试在 Android 上的运行。没有伪造文件身份、链接数或 POSIX 能力来让 Windows 测试变绿。源码未变的历史 Android 通过记录和本次只编译的新增测试明确分开。

### 旧名称的兼容边界

新私有偏好文件统一使用 `poem_`；模式字段的旧名称转换为 Poem/Jensen，凭据、用户文本和动态电脑 ID 不作品牌替换。源码名称审计仍允许旧数据识别常量、迁移夹具与上游法律归属，因此不宣称所有文本命中为零。

还存在两种有意保留的兼容写入，不能称为只读别名：`RootfsInstaller.configure` 为已有用户脚本提供旧命令到唯一 Poem 客户端的转发脚本，`AndroidSandbox.syncClientScript` 刷新已有转发；`PoemWebProfile.select` 在没有 Poem 资料且存在旧资料时继续使用旧 WebView 资料，保留网站登录状态。平台没有受支持的资料重命名/复制 API。扩展审计单独记录这些行为，避免把兼容入口误报为第二套业务实现。

### 最新构建产物

`build.bat -PdevInstall :app:assembleDebug :app:assembleDebugAndroidTest` 成功，日志为 `D:\poem\reports\continuation-source-build-dev-compile.log`。aapt 核对开发包为 `jensen.poem.dev`、测试包为 `jensen.poem.dev.test`。12 个原始测试文件与生成的 Android 测试源码逐字节一致，包含本次更新的启动参数与安装器夹具；这只是编译与源码一致性验证，没有设备执行。

最终产物和源码哈希统一以 `D:\poem\reports\continuation-delivery-verification.json` 为准，开发产物保存在 `D:\poem\reports\source-validation-20261116`。恢复普通包名的构建日志单独保存在 `continuation-source-build-normal-assemble.log`，与上述包含单测失败的完整命令区分。默认 APK 路径为 `app/build/outputs/apk/debug/app-debug.apk`。

## 广播、目录来源与追踪字段续验（2026-11-16）

### 已修复的源码缺口

`ExternalSchedule` 原先将历史广播 action 再次写成了当前 Poem action，与 Manifest 中仍声明的历史入口不一致，旧脚本会被接收器忽略。现集中从 `PoemIdentity.LEGACY_SCHEDULE` 识别历史 action，两种入口都执行同一个受功能开关、限流和参数检查保护的处理器。新增测试从实际 Manifest 读取 action 集合并与接收器核对；修复前该用例实际失败。

`DeviceDirectoryStore` 原先只在返回对象时把目录的历史来源字段显示为 Poem，原始 JSON 未转换。现在在已知 schema 中仅持久化转换精确的 `source` 判别字段，保留根和条目的未知字段、目录路径、名称、描述、授权和修订号。旧数组保持数组形态，不将其中历史布尔字段提升为访问授权。失败提交即使已经改变内存，也会让共享该设置的存储实例停止提供授权快照，并清除提交回调期间可能恢复的同步确认；重启后从持久化设置重新加载。未知 schema 拒绝修改，无需迁移的读取不写入。

上述广播与目录的 4 个新回归在修复前实际失败；修复后与偏好、密文、电脑凭据、模型同步和定时任务测试共 72 项通过。记录为 `D:\poem\reports\continuation-schedule-directory-before.log`、`continuation-schedule-directory-after.log` 及 focused-tests 对应 JSON。新增目录设备用例核对实际 SharedPreferences XML 落盘；本轮只编译，没有连接设备执行。

对两份用户提供的源码 ZIP 做持久化标识候选核对后，又复现了追踪数据迁移遗漏：旧元数据的步骤、状态和排序丢失；历史根记录与当前子记录混存时，导出会抛出索引越界异常。3 项回归在修复前分别实际失败，日志为 `D:\poem\reports\continuation-trace-metadata-before.log`。

新增 `PoemTraceMetadata` 只转换历史追踪器明确拥有的键及截断事件名，已对照更新后 ZIP 中的 `RunTrace.kt`、`TraceFiles.kt` 核对全部 17 个历史元数据键，记录为 `D:\poem\reports\continuation-upstream-trace-field-coverage.json`。已有 Poem 字段优先；未知属性和 Protobuf 字段、字段值、Span/Trace ID、用户标签与请求正文均保留。读取同时规范化内存视图，避免磁盘暂时不可写时无法查看旧记录。

关闭的记录通过原有配额与原子写入机制持久化迁移，迁移临时文件在替换前同步到磁盘。发布失败保留原文件，已完成的文件不会阻止其余文件下次重试；活动记录只规范化读取，不在其写入器下面改写快照。追踪及兼容测试共 28 项通过，包括实际 Protobuf 未知字段保留、部分迁移失败重试和活动记录检查；日志为 `D:\poem\reports\continuation-trace-metadata-focused-final.log`。

### 验证范围

当前仍遵守“只验证源码和本地构建”，没有查询 ADB、安装 APK 或读取手机数据。本机未安装可用的 WSL，且未发现 Docker/Podman 命令；没有安装或修改这些系统组件来隐藏 Windows 的平台限制。上述数据修复均已在本机直接复现并通过定向回归，POSIX 文件门禁的手机端安全检查没有放宽。

### 本轮最终测试与构建记录

最新完整命令为 `build.bat :app:assembleDebug :core:test :app:testDebugUnitTest :happy-link:test --rerun :happy-crypto:test --rerun --continue`，日志为 `D:\poem\reports\continuation-schema-metadata-full-validation.log`。core 3870 项中 42 项失败、5 项跳过；app 2726 项中 57 项失败、4 项跳过；Happy 两模块本次强制执行的 153 项全部通过。合计 6749 项、99 项失败、9 项跳过。assembleDebug 完成，完整命令仍因 core/app 测试失败返回失败。

与上一次交付的 6737 项完整快照按方法标识比较，新增 12 项测试，没有新增或消失的失败；该比较与较早的 103 项失败基线分开保存。结果为 `continuation-schema-metadata-final-failures.json`，交付前后差异为 `continuation-schema-metadata-last-delivery-comparison.json`。从最新完整 XML 中再次提取的迁移、追踪、账号和定时任务定向测试共 100 项，全部通过且无跳过；明细为 `continuation-schema-metadata-focused-tests.json`。

开发 APK 与完整 Android 测试 APK 的编译成功记录为 `continuation-schema-metadata-dev-compile.log`。新增真实设置文件迁移用例仅编译，未在手机运行。正常包名和 11 项文档/架构检查使用独立日志 `continuation-schema-metadata-normal-assemble.log`；最终 APK 身份、源码哈希、原生库与运行环境一致性，以及新迁移代码是否确实打入 APK，统一记录在 `continuation-delivery-verification.json`。以上文件位于 `D:\poem\reports`，当前新增证据优先于上方历史快照。

## 设置提交与静音恢复续验（2026-11-16）

### 提交失败不能视为迁移完成

`PoemPreferenceMigration` 此前只根据当前键名决定是否仍需迁移。Android 的设置提交即使失败，也可能已更新内存；如果历史键只在当前文件中，下一次新建迁移实例会误以为已经完成，跳过必要的磁盘重试。新增两项回归分别模拟提交返回失败和提交抛出异常且内存已经改变，两项在修复前实际失败；原始结果保存在 `D:\poem\reports\continuation-preference-durability-before.xml`。

现按实际共享设置实例记录尚未完成的写入，跨迁移实例保留重试要求，只有成功提交后才恢复无需写入的读取。连续失败继续报错并保留来源；提交期间的同步回调不能递归读取或提交尚未完成的迁移。另两项回归覆盖重复失败和回调重入。这里的 JVM 测试模拟提交行为，不等同于真实手机磁盘故障测试。

### 静音恢复键中的标识属于数据

继续对照两份原始 ZIP 核实 `PrefsMarker` 和 `TaskRecovery` 后，发现静音恢复键拼入了任务 ID 和第三方应用包名。原通用字段转换会将其中的品牌片段一起改写，不仅使索引失配，还会把两个不同应用的恢复值合并。新增回归在修复前实际失败，包含具体键名变化的结果为 `D:\poem\reports\continuation-recovery-key-before.xml`；原始源码格式及哈希为 `continuation-task-recovery-key-provenance.json`。

`PoemIdentity.preferenceKey` 现在保留静音恢复命名空间中的动态标识，与已保留的电脑凭据 ID 一样按数据处理；历史偏好文件仍迁入统一的 Poem 文件名，应用拥有的普通字段仍按原规则转换。回归通过实际标记存储和恢复流程，覆盖旧版单份记录、新版按任务记录、品牌片段同名碰撞、空原值的默认恢复以及恢复后的清理。未读取用户设备或判断历史安装是否曾受影响。

### 本轮验证结果

上述修复新增 5 项 JVM 测试，相关偏好、目录、凭据、电脑模型与任务恢复测试共 64 项通过，结果为 `D:\poem\reports\continuation-preference-durability-targeted-tests.json`。最终完整命令包含普通 Debug 包构建及四模块测试，Happy 两模块强制重跑；日志为 `continuation-preference-durability-full-validation.log`，完整 XML 快照为 `continuation-preference-durability-final-failures.json`。core 3870 项中 42 项失败、5 项跳过；app 2731 项中 57 项失败、4 项跳过；Happy 两模块 153 项全部通过。合计 6754 项、99 项失败、9 项跳过，完整命令因测试失败返回失败，普通 APK 的 assembleDebug 已完成。

与上一份 6749 项交付快照逐个比较测试方法，新增 5 项，没有新增或消失的失败；当前选择的迁移、追踪、账号及任务测试合计 105 项，全部通过且无跳过。比较和定向结果分别为 `continuation-preference-durability-last-delivery-comparison.json`、`continuation-preference-durability-focused-tests.json`。现存失败的诊断边界仍如上文所述：本机缺少相应 unix/POSIX 能力不证明手机端后续分支已经通过。

开发包和 Android 测试包的编译记录为 `continuation-preference-durability-dev-compile.log`，恢复普通包名及 11 项文档/架构检查的独立记录为 `continuation-preference-durability-normal-assemble.log`。这些日志和最终核验报告均位于 `D:\poem\reports`；最终 APK 身份、源码哈希及代码入包证明以 `continuation-delivery-verification.json` 为准。本轮不执行设备安装、手机数据访问或真实账号登录。

## 工作区迁移后的路径一致性续验（2026-11-16）

此前工作区同时存在历史输出目录和当前导入目录时，迁移会使用带序号的新目录保留历史文件，但旧引用仍固定指向第一个导入目录。这样字节虽然保留，读取或分享却可能选中当前同名文件。新增两项 Android 宿主层 JVM 回归在修复前实际失败，原始记录为 `D:\poem\reports\continuation-workspace-routing-before.xml`。

`PoemWorkspaceFiles` 现在先将选中的目标目录持久化到工作区挂载范围之外的 `sandbox/poem_workspace_migrations`，再移动历史目录。映射文件名使用工作区目录名称的 SHA-256，不包含用户文件路径或内容。重试沿用同一目标；映射发布失败不移动来源；来源和目标同时存在时不覆盖任一目录。未知格式、非法目标、非目录映射存储均保留原样。更早版本已产生带序号导入却没有映射的状态无法可靠反推，旧路径明确拒绝猜测，显式 Poem 路径仍可使用。

`SandboxPort.normalizePath` 将工作区上下文传入文件工具、分享、截图保存与命令工作目录；Android 宿主路径和网页上传中转也使用同一解析规则。当前路径、用户文件名、文件内容和命令文本保持原样。Shell 启动参数为可确定的现有导入目录增加历史路径的运行时绑定，并设置 PRoot 的临时挂载点选项；磁盘中的实际目录仍使用 Poem 名称。这是对历史脚本引用的兼容入口，不是第二套业务实现。

新增 15 项 JVM 测试覆盖冲突后重启、相对路径、工作区隔离、映射写入失败、移动前后中断、目标被占用、元数据损坏与别名选择。包含既有兼容和启动参数测试的定向命令共 35 项全部通过，记录为 `continuation-workspace-routing-targeted.log` 和 `continuation-workspace-routing-targeted-tests.json`。新增原生 Android 用例同时检查实际文件门禁下的网页上传副本、历史 Shell 路径读写以及没有重建磁盘历史目录；本轮仅编译，不能将其记为设备执行通过。

完整命令日志为 `D:\poem\reports\continuation-workspace-routing-full-validation.log`，XML 快照为 `continuation-workspace-routing-final-failures.json`。core 3881 项中 42 项失败、5 项跳过；app 2735 项中 57 项失败、4 项跳过；Happy 两模块本轮强制重跑的 153 项全部通过。总计 6769 项、99 项失败、9 项跳过，普通 APK 的构建完成，完整命令因测试失败返回失败。与上一份 6754 项完整快照逐项比较，新增 15 项测试，失败方法没有新增或消失；对应比较为 `continuation-workspace-routing-last-delivery-comparison.json`，从完整 XML 选取的迁移、账号、追踪与路径测试共 129 项全部通过，明细为 `continuation-workspace-routing-focused-tests.json`。

开发 APK 与 Android 测试 APK 的编译日志为 `continuation-workspace-routing-dev-compile.log`；恢复普通包名并执行 11 项文档/架构检查的独立日志为 `continuation-workspace-routing-normal-assemble.log`。当前源码及产物核验仍以 `continuation-delivery-verification.json` 为准，包括 PRoot 原生库一致性、工作区迁移代码入包证明及测试源码的准确分期。历史设备通过记录只证明当时相同测试方法的执行，不替代本轮修改后的生产实现与新增原生用例的运行验证。全程遵守源码和本地构建范围，没有查询 ADB、安装 APK、访问手机数据或执行真实登录。

## 新建与清理后的输出命名空间续验（2026-11-16）

继续沿目录生命周期检查后，复现了启动准备遗漏：首次创建工作区，或用户清理已迁移的工作区后，宿主路径已解析到 Poem 输出目录，但目录尚不存在，Shell 启动参数不添加历史路径绑定。历史脚本因而可能重新创建磁盘上的历史目录。新增两项宿主 JVM 回归在修复前实际失败，结果保存在 `D:\poem\reports\continuation-workspace-preparation-before.xml`。

`SandboxDirs.ensureBindSources` 现在调用 `PoemWorkspaceFiles.prepareOutputAlias`，在生成启动参数前准备已解析的 Poem 输出目录。清理工作区后保留已有映射，因而重建的是同一命名空间，不会改用第一份同名目录。可确定的默认目录同样在首次启动前准备。目录准备不替换已有文件或链接，不更改尚未迁走的来源，也不为不明确的历史映射猜测目录。准备失败不会阻断无关的当前功能；只有选中的真实目录存在时才添加历史路径的运行时绑定，异常条件下不宣称旧脚本仍已完成兼容。

上述两项回归及三项目标文件、映射歧义、未移动来源保护测试共新增 5 项；相关 JVM 定向测试 40 项全部通过，记录为 `continuation-workspace-preparation-after.log` 和 `continuation-workspace-preparation-targeted-tests.json`。新增 Android 原生用例覆盖新建与清理后通过历史 Shell 路径写入，再用真实文件门禁从对应 Poem 路径读取；该用例仅编译和入包，不代表设备执行通过。

本轮还重新运行离线迁移工具：飞书 19 项中 12 项通过、7 项因平台条件跳过，运行环境打包 6 项全部通过，日志为 `continuation-workspace-preparation-feishu.log` 与 `continuation-workspace-preparation-runtime-tools.log`。`ConversationBrancher` 的分支接口明确只复制 inbox 附件，不迁移生成输出；Manifest 的自动备份设置为关闭，未推断存在额外的全工作区恢复入口。

本轮完整命令日志为 `D:\poem\reports\continuation-workspace-preparation-full-validation.log`，XML 快照为 `continuation-workspace-preparation-final-failures.json`。core 3884 项中 42 项失败、5 项跳过；app 2737 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。总计 6774 项、99 项失败、9 项跳过，完整命令仍返回测试失败，普通 APK 构建已完成。与上一份 6769 项快照相比新增 5 项，失败方法没有新增或消失；选择的迁移、账号、追踪和路径测试合计 134 项，全部通过。比较和定向明细为 `continuation-workspace-preparation-last-delivery-comparison.json`、`continuation-workspace-preparation-focused-tests.json`。

对实际随包 rootfs 进行了不落盘解包、不执行文件的流式读取核验：归档 SHA-256 与运行环境元数据相符，`usr/local/bin/poem` 与当前客户端脚本逐字节一致且具有可执行权限，归档没有旧客户端入口。记录为 `continuation-bundled-poem-client-verification.json`，结合 APK 中运行环境的哈希核验，确认源码脚本确实进入了随包环境；不据此宣称已在 Android 上执行。

开发包和 Android 测试包编译日志为 `continuation-workspace-preparation-dev-compile.log`，普通包及 11 项文档/架构检查日志为 `continuation-workspace-preparation-normal-assemble.log`。当前源码、三种 APK、包名与代码入包证明统一记录在 `continuation-delivery-verification.json`。需求证据与未验证边界另列于 `continuation-goal-requirement-audit.json`：Windows 前置条件后的测试分支及修改后的原生运行仍未执行，因此不将整个迁移目标标为全部验收完成；本轮继续只做源码与本地构建，不操作手机或真实账号。

## 旧设置副本退役与注销保护续验（2026-11-16）

继续检查设置的删除生命周期，复现了旧副本未成功删除时的数据回流问题：首次合并完成后，用户从当前设置删除字段或注销 Relay 账号；下次迁移又从仍存在的旧文件补回缺失字段。两项新增回归在生产修复前实际失败，原始证据为 `D:\poem\reports\continuation-preference-retirement-before.xml`。

`PoemPreferenceMigration` 现在先将全部来源合并到当前文件并确认提交成功，再对已导入的旧副本执行清空并确认提交成功，最后尝试删除旧文件。删除失败留下的空副本不再含有可恢复的设置或账号。旧副本清空失败则停止迁移、不删除来源；即使失败已经改变内存，新建迁移实例仍会重试尚未完成的持久化。提交与退役过程均禁止回调重入，来源不能与当前目标是同一实例。原本为空或无法读出内容的文件保留作为恢复证据，之后重新出现的非空来源仍可导入，没有新增隐藏恢复来源的一次性完成标记。

新增六项 JVM 回归覆盖删除失败后的字段删除、真实账号存储接口注销、清空提交返回失败或抛出异常后的重试、同步回调重入和来源实例错误。包含设置、密文、目录、电脑账号及定时任务的定向测试共 77 项全部通过，明细为 `D:\poem\reports\continuation-preference-retirement-targeted-tests.json`。新增 Android 回归使用独立测试设置文件，检查旧 XML 已清空且注销后不会补回字段；该用例只编译入包，未在设备执行，也不代表真实磁盘故障或真实账号测试。

本轮完整命令日志为 `D:\poem\reports\continuation-preference-retirement-full-validation.log`，XML 结果快照为 `continuation-preference-retirement-final-failures.json`。core 3884 项中 42 项失败、5 项跳过；app 2743 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6780 项、99 项失败、9 项跳过，普通 APK 构建完成，完整命令因测试失败返回失败。与上一份 6774 项快照逐项比较，新增六项测试，失败方法没有新增或消失；选取的迁移、账号、追踪与路径测试 140 项全部通过。比较和定向记录分别为 `continuation-preference-retirement-last-delivery-comparison.json`、`continuation-preference-retirement-focused-tests.json`。

开发包与 Android 测试包编译日志为 `continuation-preference-retirement-dev-compile.log`，恢复普通包名及文档/架构检查的独立日志为 `continuation-preference-retirement-normal-assemble.log`。三种 APK、当前源码哈希、包名及退役代码入包检查统一记录在 `continuation-delivery-verification.json`，需求证据和未验证边界记录在 `continuation-goal-requirement-audit.json`。99 项全量失败仍保留为未通过；Windows 上的首个前置条件异常及历史设备结果不证明本次修改后的原生分支已通过。继续严格限制为源码和本地构建，不查询 ADB、不安装、不读取手机数据、不执行真实登录。

## 加密设置提交的持久化重试续验（2026-11-16）

继续检查凭据重加密流程后，复现了与字段迁移不同的一处提交缺口：历史凭据已在内存中换成 Poem 密文，磁盘提交却失败；新建重加密实例只看到当前密文，跳过了未完成的持久化。两项测试分别模拟提交返回失败和抛出异常，均在生产修复前实际失败，证据为 `D:\poem\reports\continuation-encrypted-preference-durability-before.xml`。

`PoemEncryptedStorageMigration` 现在按共享设置实例保留待完成的提交，直到同步提交成功才清除。重试重新读取当前设置，不缓存或回放旧凭据，因此不会把两次重试之间的注销撤销。连续失败继续计入未解决项；提交期间的同步回调也不能递归提交尚未发布的凭据。成功后回到只读检查，不反复生成新密文或重复写盘。文件型密文的原子发布流程和旧密钥只读策略保持原有实现。

新增五项 JVM 回归覆盖内存已更新的两种失败、连续失败、重试前注销和提交回调重入，包含设置、密文、账号、目录及定时任务的 82 项定向测试全部通过，明细为 `D:\poem\reports\continuation-encrypted-preference-durability-targeted-tests.json`。同时核对 AOSP 设置实现中内存版本、磁盘版本和同步提交的调用关系，依据及具体源码 blob 标识记录在 `continuation-encrypted-preference-durability-platform-evidence.json`。这属于平台源码核对与 JVM 故障注入，不代表用户手机 ROM 或真实磁盘故障已经验证。

最新完整命令日志为 `D:\poem\reports\continuation-encrypted-preference-durability-full-validation.log`，XML 结果快照为 `continuation-encrypted-preference-durability-final-failures.json`。core 3884 项中 42 项失败、5 项跳过；app 2748 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6785 项、99 项失败、9 项跳过，普通 APK 打包完成，完整命令因测试失败返回失败。与上一份 6780 项快照相比，新增五项测试，失败方法没有新增或消失；选取的迁移、账号、追踪及路径测试 145 项全部通过，明细为 `continuation-encrypted-preference-durability-focused-tests.json`，比较结果为 `continuation-encrypted-preference-durability-last-delivery-comparison.json`。

开发包与 Android 测试包的编译日志为 `continuation-encrypted-preference-durability-dev-compile.log`，恢复普通包名及 11 项文档/架构检查的独立日志为 `continuation-encrypted-preference-durability-normal-assemble.log`。当前三种 APK、源码哈希、包名、空更新仓库和重加密提交保护代码的入包核验，以 `continuation-delivery-verification.json` 为准；需求证据及尚未验证的部分记录在 `continuation-goal-requirement-audit.json`。本轮没有新增设备运行通过的记录，仍保留 99 项全量失败和平台前置条件后的运行验证缺口；全程不查询 ADB、不安装、不读取手机数据或执行真实登录。

## 配对密钥迁移的临时文件隔离续验（2026-11-16）

继续检查手机配对密钥从历史包装密钥迁入 Poem 的写入路径，复现了固定临时文件名的两种问题：同名临时文件会被覆盖并从原位置移走，可能损失恢复证据；同名目录会阻断原本可读的历史密钥迁移。两项新增回归在生产修复前实际失败，原始结果为 `D:\poem\reports\continuation-adb-key-staging-before.xml`。

`WrappedKeyFile.write` 现在在相同父目录中创建本次操作独有的 Poem 临时文件，密文字节同步到磁盘、关闭文件后再通过原有原子替换入口发布。成功或失败都只清理本次创建的临时文件，保留预先存在的同名恢复文件或目录；发布失败时原密钥文件保持可读，之后可以重试。公开构造方式和密文格式不变，迁移只更换包装密钥，不更换 RSA 配对身份。文件字节同步不等于已证明目录项在断电下持久化，本轮没有进行真实断电或磁盘故障测试。

新增三项 JVM 回归覆盖上述两种冲突，以及替换发布失败后的源文件保留、临时文件清理和重试；其中使用真实 RSA 私钥确认迁移前后的配对公钥完全一致。相关 ADB 模块的 84 项 JVM 测试全部通过，记录为 `D:\poem\reports\continuation-adb-key-staging-targeted.log` 和 `continuation-adb-key-staging-targeted-tests.json`。新增 Android Keystore 用例使用独立测试密钥和临时目录检查相同身份与恢复文件保留；该用例仅编译入包，不代表在手机执行通过。

最新完整命令日志为 `D:\poem\reports\continuation-adb-key-staging-full-validation.log`，XML 结果快照为 `continuation-adb-key-staging-final-failures.json`。core 3887 项中 42 项失败、5 项跳过；app 2748 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6788 项、99 项失败、9 项跳过，普通 APK 打包完成，完整命令因测试失败返回失败。与上一份 6785 项快照相比新增三项测试，失败方法没有新增或消失，比较结果为 `continuation-adb-key-staging-last-delivery-comparison.json`。

从完整结果中选取的迁移、账号、追踪、路径及配对密钥测试共 150 项全部通过，明细为 `continuation-adb-key-staging-focused-tests.json`。该集合加入了整套五项配对密钥迁移测试，其中两项此前已有、三项为本轮新增，因此定向集合比上一轮增加五项，完整测试总数增加三项；这两种增量不混用。

开发包与 Android 测试包的编译日志为 `continuation-adb-key-staging-dev-compile.log`，恢复普通包名和 11 项文档/架构检查的独立日志为 `continuation-adb-key-staging-normal-assemble.log`。当前三种 APK 的包名、源码哈希、空更新仓库、临时文件隔离实现和新增 Android 用例的入包核验，统一记录在 `continuation-delivery-verification.json`。需求证据及未完成的运行验证记录在 `continuation-goal-requirement-audit.json`，其中单列配对身份保护：JVM 已验证真实 RSA 公钥连续性，Android Keystore 仅编译，不宣称设备已通过。仍保留原有 99 项全量失败；本轮未查询 ADB、安装、访问手机数据或执行真实登录。

## 配对密钥缺失与不可读状态的区分续验（2026-11-16）

继续核对配对身份的读取契约后，复现了目录被当成“没有密钥”的问题：底层读取直接返回空值，连接入口随后尝试生成新 RSA 身份，最后才在发布时遇到目录错误。两项新增回归在生产修复前实际失败，证据为 `D:\poem\reports\continuation-adb-key-read-boundary-before.xml`，分别覆盖直接读取和经过历史包装密钥兼容层的连接入口。

`WrappedKeyFile.read` 现在只有在明确确认条目不存在时才返回空值；已经存在的非普通文件，或无法确认类型的条目，均按不可读密钥报告，随后由身份来源记录为不可读状态。检查使用叶节点不跟随链接的文件属性，在读取密文、查找或生成包装密钥之前执行。目录和链接本身保持原样，未改写或删除；原有密文格式和真正首次使用时创建身份的流程不变。这里检查的是当前叶节点，不宣称对父路径链接或并发替换路径提供额外保证。

新增三项 JVM 回归覆盖目录分类、连接入口不生成新身份，以及恢复原密文文件后重新加载同一公钥并清除错误状态。相关 ADB 模块 87 项测试全部通过，记录为 `D:\poem\reports\continuation-adb-key-read-boundary-targeted.log` 和 `continuation-adb-key-read-boundary-targeted-tests.json`。恢复用例仅修复独立测试目录，并保留异常目录与原密文副本，不代表本轮操作过手机文件。新增 Android 文件系统用例覆盖目录、叶节点链接和真正缺失的路径，仅编译入包，未在设备执行。

本轮完整命令日志为 `D:\poem\reports\continuation-adb-key-read-boundary-full-validation.log`，XML 快照为 `continuation-adb-key-read-boundary-final-failures.json`。core 3890 项中 42 项失败、5 项跳过；app 2748 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6791 项、99 项失败、9 项跳过，完整命令因测试失败返回失败。与上一份 6788 项快照逐项比较，新增三项测试，失败方法没有新增或减少，记录为 `continuation-adb-key-read-boundary-last-delivery-comparison.json`。从完整结果选取的迁移、账号、追踪、路径及配对密钥测试共 153 项全部通过，明细为 `continuation-adb-key-read-boundary-focused-tests.json`；这一集合与 Happy 两模块的 153 项为不同集合。

开发包和 Android 测试包已成功编译，日志为 `continuation-adb-key-read-boundary-dev-compile.log`。正式包的恢复构建与文档/架构检查使用独立日志 `continuation-adb-key-read-boundary-normal-assemble.log`，最终包名、源码哈希、空更新仓库及当前 APK 代码核验统一记录在 `continuation-delivery-verification.json`，需求证据与未完成验证记录在 `continuation-goal-requirement-audit.json`。记录只有在对应命令成功并完成核验后才作为交付证据。历史 APK 中的迁移代码标记也重新对当前三种 APK 检查，不沿用旧包的通过标志。全量测试仍未通过，Android 原生文件系统和 Keystore 新增用例仍仅编译，整个迁移目标不标为全部验收完成；本轮只进行源码和本地构建，未查询 ADB、安装、访问手机数据或执行真实登录。

## 静音恢复记录归档保留续验（2026-11-16）

继续检查文件型恢复记录，复现了 `audioMuteLedgerFile` 固定归档名的两种问题：后来恢复或导入的旧记录会覆盖已有 `.migrated` 文件；同名归档目录会使已发布合并快照后的归档步骤失败，阻断助手初始化。两项新增 JVM 回归在生产修复前实际失败，证据为 `D:\poem\reports\continuation-audio-recovery-archive-before.xml`，其中四项测试有两项失败。

现在先把合并后的 Poem 记录通过独有临时文件写出、同步文件字节，再使用原有发布入口更新当前文件。之后为历史来源选择空闲归档名，使用不带替换选项的移动；已有归档文件、编号归档或归档目录都保留，不把归档作为下次恢复的输入。源记录的包名、用户编号和恢复模式不改写，当前 Poem 记录仍优先；归档失败时来源仍在，之后可以重试。本改动不宣称父路径链接、并发路径替换或目录项断电持久化已有额外保证。

静音迁移与恢复的 11 项 JVM 测试全部通过，明细为 `continuation-audio-recovery-archive-targeted-tests.json`。新增回归验证再次导入、已有两份归档和同名目录的保留，并经过 `restoreAll` 检查只恢复当前待处理应用、下一次不会从归档重放。测试回调只记录包名和恢复模式，不执行系统音频操作。新增 Android 文件系统用例使用独立缓存目录，验证同样的归档保留与恢复清单；该用例已成功编译入包，未在手机执行。

本轮完整命令日志为 `D:\poem\reports\continuation-audio-recovery-archive-full-validation.log`，结果快照为 `continuation-audio-recovery-archive-final-failures.json`。core 3890 项中 42 项失败、5 项跳过；app 2750 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6793 项、99 项失败、9 项跳过，完整命令因测试失败返回失败。与上一份 6791 项快照逐项比较新增两项测试，失败方法没有新增或减少，记录为 `continuation-audio-recovery-archive-last-delivery-comparison.json`。从完整结果选取的迁移、账号、追踪、路径、配对及静音恢复测试共 164 项全部通过，明细为 `continuation-audio-recovery-archive-focused-tests.json`；新增纳入静音相关的整套 11 项，其中两项是本轮新增，不把定向集合增量当作全量新增测试数。

开发包与 Android 测试包的编译日志为 `continuation-audio-recovery-archive-dev-compile.log`，正式包恢复构建与文档/架构检查的日志为 `continuation-audio-recovery-archive-normal-assemble.log`。当前三种 APK 的包名、源码哈希、空更新仓库、当前与历史迁移代码标记，以 `continuation-delivery-verification.json` 的重新核验结果为准；需求证据与未完成验证记录在 `continuation-goal-requirement-audit.json`。仍保留全量 99 项失败及修改后原生分支尚未执行的边界，整个目标不标为全部验收完成。本轮继续仅做源码和本地构建，不查询 ADB、不安装、不访问手机数据或真实登录。

## 统一登录与模型同步的账号切换续验（2026-11-16）

检查迁移后的 Happy 账号生命周期时，复现了七个异步请求交错的回归场景：远程注销被取消后保留本地账号、旧注销结束后清掉后来登录的账号、旧账号请求的鉴权失败撤销新账号、旧模型同步的成功或失败覆盖新账号的模型或状态、旧同步取消时重置新状态，以及旧改密请求完成后替换新账号。生产修复前实际运行九项测试，其中七项为断言失败，证据为 `D:\poem\reports\continuation-relay-account-lifecycle-before.xml`；假请求路径已按当前 `AccountApi` 实现核对，失败不是路径错误或真实网络故障。

`ComputerHub.signOut` 现在先清本地账号、关闭中继会话并将同步状态置为未登录，再以捕获的原账号 best-effort 请求服务器注销，取消仍按协程规则传播。账号接口的令牌失效只作用于该请求使用且仍为当前值的凭据快照。模型同步与改密请求完成时，核对服务器和账号主密钥身份；已切换账号或退出时不再写入旧结果。模型同步的失败、取消分支也受相同身份检查约束。同一账号的普通令牌续期不会被误当作切换账号，正常同步仍可解密并导入；登录新账号时清除过时的同步进行中状态，不删除本地供应商、API Key、模型选择或用户内容。

新增 `RelayAccountLifecycleTest` 共十项 JVM 测试，除七个回归场景外，还覆盖当前账号令牌失效、当前账号正常模型解密导入和令牌续期后的同步。与电脑账号、模型存储、偏好及加密迁移一起运行的 80 项测试全部通过，明细为 `continuation-relay-account-lifecycle-targeted-tests.json`。所有 HTTP 往返均使用注入的内存实现，密码包装和模型密文来自合成测试身份，不访问真实账号或服务器。这些用例验证挂起请求之间的交错，不宣称已为所有线程提供全局原子比较与更新，也不把它们当作全部账号 UI 路径的验证。

完整命令日志为 `D:\poem\reports\continuation-relay-account-lifecycle-full-validation.log`，结果快照为 `continuation-relay-account-lifecycle-final-failures.json`。core 3890 项中 42 项失败、5 项跳过；app 2760 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6803 项、99 项失败、9 项跳过，完整命令因测试失败返回失败。与上一份 6793 项快照逐项比较，新增十项测试，失败方法没有新增或减少，记录为 `continuation-relay-account-lifecycle-last-delivery-comparison.json`。迁移、账号、追踪、路径、配对及静音恢复的定向集合共 174 项全部通过，明细为 `continuation-relay-account-lifecycle-focused-tests.json`；该集合与 Happy 两模块的 153 项分别统计。

开发包与既有 Android 测试包的构建命令已成功，日志为 `continuation-relay-account-lifecycle-dev-compile.log`；本轮没有新增 Android 测试，未变更的测试包任务可复用已有产物。正式包恢复构建及文档/架构检查日志为 `continuation-relay-account-lifecycle-normal-assemble.log`。当前三种 APK 的包名、源码哈希、空更新仓库以及账号身份检查代码的入包证明，以 `continuation-delivery-verification.json` 的重新核验结果为准；需求证据与未完成部分列在 `continuation-goal-requirement-audit.json`。全量 99 项失败和原生运行验证缺口继续保留，不将整个目标标为全部验收完成。本轮没有查询 ADB、安装、访问手机数据或执行真实登录、注销与改密。

## 同账号模型同步的请求顺序续验（2026-11-16）

继续核对同一 Happy 账号同时发起的模型同步，复现七个旧请求干扰新请求的场景：旧成功结果覆盖新模型、旧鉴权失败撤销仍在使用的账号、旧服务器或网络错误替换成功状态、旧请求取消重置后发请求的进行中或已完成状态、旧空响应或不可解密响应替换新成功状态，以及退出后恢复相同凭据时旧请求重新获得写入机会。`RelayAccountLifecycleTest` 增至十七项，在生产修复前实际运行，其中七项断言失败；原始证据为 `D:\poem\reports\continuation-model-sync-ordering-before.xml`。

`ComputerHub.syncComputerModels` 现在为每次调用建立独立请求标识，只允许仍为最新请求且服务器与账号主密钥身份一致的响应修改模型、同步状态或撤销凭据。请求归属检查与模型更新共用专用锁，成功、空响应、密钥不匹配、鉴权失败、其他异常和取消分支均检查归属；取消仍向调用方传播。`adopt`、`forgetRelay` 和 `tokenRejected` 三个生命周期入口会使已有同步请求失效，即使后来恢复相同凭据，原请求也不再生效。同身份普通令牌续期仍允许正常同步。此处保护模型同步请求的归属，不宣称所有账号存储操作都已具有跨线程事务语义。

修复后，账号生命周期十七项用例与电脑账号、模型存储、设置及加密迁移一起运行，共 87 项定向测试全部通过，明细为 `continuation-model-sync-ordering-targeted-tests.json`。新增七项用例中的服务器错误与网络异常、空响应与不可解密响应分别在同一用例内覆盖两种结果，不重复计为独立测试。全部 HTTP 为注入的内存实现，模型密文由合成测试身份产生，没有访问真实服务器或手机。

完整命令日志为 `D:\poem\reports\continuation-model-sync-ordering-full-validation.log`，结果快照为 `continuation-model-sync-ordering-final-failures.json`。core 3890 项中 42 项失败、5 项跳过；app 2767 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6810 项、99 项失败、9 项跳过，完整命令因测试失败返回失败。与上一份 6803 项快照逐项比较新增七项测试，失败方法没有新增或减少，记录为 `continuation-model-sync-ordering-last-delivery-comparison.json`。从完整结果选取的迁移、账号、追踪、路径、配对和静音恢复集合共 181 项全部通过，明细为 `continuation-model-sync-ordering-focused-tests.json`；该集合与 Happy 两模块的 153 项分别统计。

开发包与既有 Android 测试包的构建命令已成功，日志为 `continuation-model-sync-ordering-dev-compile.log`。本轮没有新增 Android 用例，测试包任务复用了未变更的已有产物，不计为本轮执行过原生测试。普通包恢复及十一项文档/架构检查使用独立日志 `continuation-model-sync-ordering-normal-assemble.log`；交付以 `continuation-delivery-verification.json` 对成功构建日志、三种实际 APK 包名、当前源码与原生资源哈希、空更新仓库，以及所有继承迁移代码和本轮请求归属实现的重新核验为准。需求证据与未验证部分列在 `continuation-goal-requirement-audit.json`。仍保留全量 99 项失败和原生运行验证缺口，不将整个迁移目标标为全部验收完成；本轮只验证源码与本地构建，未查询 ADB、安装、访问手机数据或执行真实登录、注销与改密。

## 中继凭据、列表刷新与会话缓存续验（2026-11-16）

继续检查电脑列表与连接缓存，新增 `RelayListLifecycleTest`。首轮十二项用例中十一项在行为修复前断言失败，证据为 `D:\poem\reports\continuation-relay-list-lifecycle-before.xml`。覆盖同服务器换令牌或主密钥仍复用旧连接、清除账号后继续使用缓存连接发请求、旧列表成功或失败干扰新刷新、旧鉴权失败清除新账号、切回手机或解除直连配对后仍接收旧结果，以及列表鉴权失败未使已有模型同步失效。首轮仅将列表诊断调用改为可注入回调，默认仍写 Android 日志；测试注入空回调，未全局替换 Android 桩或放宽测试配置。

`ComputerHub` 现在只复用服务器、主密钥和令牌快照全部一致的中继客户端；电脑接口和聊天入口都先解析当前账号。列表循环在网络返回和异常分支重新检查协程取消状态及当前归属，直连路径核对当前打开的电脑与中继账号状态，中继路径核对服务器和主密钥。鉴权失败只作用于仍为当前值的凭据；同账号令牌已续期时使用新令牌重试，不注销账号。中继列表的当前凭据失效统一经过 `tokenRejected`，使已有模型同步请求也失效。Socket 拒绝监听同时核对客户端实例与完整凭据快照；真实 Socket 事件交付不属于本轮已执行的验证范围。

完成上述 Hub 修复后，独立补充并复现一项更低层的缓存问题：已取消的旧请求在传输层延迟完成后，仍清空 `RelayClient` 的会话解密缓存，导致新列表里显示的会话无法打开。该单项回归在 Happy 层修复前实际断言失败，证据为 `D:\poem\reports\continuation-relay-list-lifecycle-cache-before.xml`。`RelayClient.sessions` 现在在 HTTP 返回后及解析完成、发布缓存前检查取消状态，阻止这种过期缓存写入。用例使用合成账号产生真实会话密文，并验证新显示的会话仍可通过 `ComputerHub.session` 打开，没有调用聊天运行体的网络启动方法。

最终本类十三项用例与既有账号生命周期、电脑存储、设置和加密迁移一起运行，共 100 项定向测试全部通过，明细为 `continuation-relay-list-lifecycle-targeted-tests.json`。其中一项保留相同凭据正常复用连接的正向验证；服务器错误和网络异常在同一用例内分别覆盖，不重复计数。HTTP 和直连传输均为注入实现，Socket scope 在连接启动前已经取消，没有真实服务器、账号或手机操作。这些测试验证挂起请求与取消后延迟完成的交错，不宣称已提供全局跨线程账号事务或验证所有 UI 路径。

完整命令日志为 `D:\poem\reports\continuation-relay-list-lifecycle-full-validation.log`，结果快照为 `continuation-relay-list-lifecycle-final-failures.json`。core 3890 项中 42 项失败、5 项跳过；app 2780 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6823 项、99 项失败、9 项跳过，完整命令因测试失败返回失败。与上一份 6810 项快照逐项比较新增十三项测试，失败方法没有新增或减少，记录为 `continuation-relay-list-lifecycle-last-delivery-comparison.json`。从完整结果选取的迁移、账号、追踪、路径、配对和静音恢复集合共 194 项全部通过，明细为 `continuation-relay-list-lifecycle-focused-tests.json`，与 Happy 两模块的 153 项分别统计。

开发包与既有 Android 测试包的构建命令已成功，日志为 `continuation-relay-list-lifecycle-dev-compile.log`。本轮未新增 Android 用例，未变更的测试包任务复用已有产物，不计为原生运行验证。普通包恢复及十一项文档/架构检查使用独立日志 `continuation-relay-list-lifecycle-normal-assemble.log`；交付以 `continuation-delivery-verification.json` 对成功构建日志、三种 APK 包名、当前源码与原生资源哈希、空更新仓库，以及当前 APK 中继承与新增迁移代码标记的重新核验为准。生产代码相对本轮原始备份的差异保存在 `continuation-relay-list-lifecycle-source.patch`，需求证据及未完成部分记录在 `continuation-goal-requirement-audit.json`。仍保留 99 项全量失败、真实 Socket 事件与原生运行验证缺口，不将整个迁移目标标为全部验收完成；本轮没有查询 ADB、安装、访问手机数据或执行真实登录、注销与改密。

## 请求归属与续期令牌原子发布续验（2026-11-16）

继续审计 Happy 的 HTTP 续期回调，复现七个请求归属场景：旧响应修改另一服务器上使用相同令牌的账号、替换主密钥后的账号、退出或令牌拒绝后恢复相同凭据的账号，请求取消后仍发布续期结果，以及替换处理器后将旧请求结果交给另一存储实例。修复前运行十项用例，其中七项断言失败，原始证据为 `D:\poem\reports\continuation-relay-token-renewal-before.xml`。响应由 OkHttp 应用拦截器直接构造，没有向下调用传输链或建立 Socket。

`OkRelayHttp.prepareTokenRenewal` 在切换到 IO、执行 HTTP 之前捕获本次请求的续期处理器，响应返回后先检查协程取消状态，再按原有成功状态、已登录请求和续期头格式规则处理。`ComputerHub` 只为当前服务器和令牌匹配的账号创建处理器，并捕获账号完整快照。后来的处理器替换不会转移已发请求的归属。当前项目只有这个 Hub 接入该回调，已同步替换原有响应阶段才读取处理器的入口，没有同时维护两套续期实现；Happy 的请求路径、鉴权头和续期头协议不变。

`ComputerStore` 以实例内监视器统一保护账号读取、保存、清除、快照捕获和续期发布。快照包含完整凭据与内存中的版本对象；每次保存或清除都替换版本对象，因此注销后写回完全相同的字段也不是原请求的账号生命周期。`renewRelayToken` 在同一监视器内核对版本和凭据，并只修改令牌。版本不写入设置，不增加持久化字段，不改变原有密文格式。此保证限定于同一存储实例的受保护方法，不覆盖直接改写 SharedPreferences、多实例事务或磁盘故障持久化。

新增 `RelayTokenRenewalTest` 共十一项 JVM 用例，包含上述七个回归、正常续期、匿名或失败响应、异常或未变化的续期头，以及多个线程竞争同一快照时只能有一个发布成功。与既有账号、列表、电脑模型、偏好及加密迁移测试一起运行的 111 项定向测试全部通过，明细为 `continuation-relay-token-renewal-targeted-tests.json`。正常续期仍保留服务器与账号主密钥；所有凭据均为合成数据，未登录真实服务或操作手机。

完整命令日志为 `D:\poem\reports\continuation-relay-token-renewal-full-validation.log`，结果快照为 `continuation-relay-token-renewal-final-failures.json`。core 3890 项中 42 项失败、5 项跳过；app 2791 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6834 项、99 项失败、9 项跳过，完整命令因测试失败返回失败。与上一份 6823 项快照逐项比较新增十一项测试，失败方法没有新增或减少，记录为 `continuation-relay-token-renewal-last-delivery-comparison.json`。选取的迁移、账号、追踪、路径、配对和静音恢复集合共 205 项全部通过，明细为 `continuation-relay-token-renewal-focused-tests.json`，与 Happy 模块的 153 项分别统计。

开发包与既有 Android 测试包的构建命令已成功，日志为 `continuation-relay-token-renewal-dev-compile.log`。本轮没有新增 Android 用例，构建成功不代表已在设备执行。普通包恢复及十一项文档/架构检查使用独立日志 `continuation-relay-token-renewal-normal-assemble.log`；交付以 `continuation-delivery-verification.json` 对成功构建日志、三种实际 APK 包名、当前源码与原生资源哈希、空更新仓库，以及当前 APK 中继承与新增迁移代码标记的重新核验为准。生产代码差异保存在 `continuation-relay-token-renewal-source.patch`，需求证据及未验证边界记录在 `continuation-goal-requirement-audit.json`。仍保留全量 99 项失败及原生运行验证缺口，不将整个迁移目标标为全部验收完成；本轮没有查询 ADB、安装、访问手机数据或执行真实登录、注销与改密。


## 账号接口与多步改密的生命周期续验（2026-11-16）

继续沿账号页面的实际调用检查，发现只比较凭据字段仍无法区分退出后恢复相同凭据的新会话。旧请求不仅可能清除新会话，也可能把旧资料或错误交回页面；AccountScreen 会将令牌拒绝解释为退出，因此仅阻止存储删除不足以保护页面。新增 RelayAccountOwnershipTest，第一批十二项用例在修复前有九项断言失败，原始证据为 D:/poem/reports/continuation-relay-account-ownership-before.xml。补充检查多步改密和同一个账号调用块的连续请求时，又用两项断言失败证明原先缺少请求边界校验，证据为 D:/poem/reports/continuation-relay-account-ownership-step-before.xml。这些是复现场景计数，不是十一个独立根因。

ComputerStore 的内存快照现在区分登录生命周期和凭据版本：显式保存或清除账号会开启新生命周期；正常 HTTP 续期保留生命周期，只更新凭据版本。账号读取结果可跨普通续期返回，但旧凭据的拒绝不能删除新令牌；退出后恢复完全相同的字段也不再接受旧结果。条件清除与条件改密发布在同一存储实例的监视器内完成，改密成功后结束原生命周期，使旧请求和待发续期失效。没有增加持久化字段或改变账号密文格式。

ComputerHub.accountCall 捕获一次快照并贯穿整个调用，过期结果与错误向调用方报告取消，页面已有的取消处理不会将其显示成当前账号错误或跳转退出。AccountApi 在请求前后检查取消状态和宿主提供的生命周期条件，覆盖匿名 salt 请求、取回主密钥和提交新密码等步骤；流程失效后不再开始下一步。改密最终令牌仍使用原流程的 Happy 协议和密码包装算法，普通令牌续期不会阻止有效的改密结果写入。既有 RelayAccountLifecycleTest 中旧拒绝的预期从服务器异常改为取消，与页面处理约定一致。

新增十八项 JVM 用例全部通过；与既有电脑账号、列表、模型、偏好及加密迁移一起运行的 129 项定向测试全部通过，明细为 D:/poem/reports/continuation-relay-account-ownership-targeted-tests.json。新增用例包含普通续期的成功路径、同凭据恢复、取消后的拒绝、多步请求停止，以及同一生命周期并发改密完成只能一个发布成功。所有账号、密码和响应均为合成测试数据，没有建立真实连接或执行真实账号操作。页面行为依据源码检查，未运行 Android UI 测试。

本轮完整构建和全量测试日志为 D:/poem/reports/continuation-relay-account-ownership-full-validation.log。core 3890 项中 42 项失败、5 项跳过；app 2809 项中 57 项失败、4 项跳过；Happy 两模块强制重跑的 153 项全部通过。合计 6852 项、99 项失败、9 项跳过，完整命令因测试失败返回失败。与上一份 6834 项结果逐项比较新增十八项测试，失败方法没有新增或减少，证据为 D:/poem/reports/continuation-relay-account-ownership-last-delivery-comparison.json。完整结果选取的迁移、账号、追踪、路径、配对与静音恢复集合共 223 项全部通过；该集合与 Happy 两模块分别统计。最终三种 APK 的构建日志、实际包名、源码及原生资源哈希、空更新仓库与代码入包核验，以 D:/poem/reports/continuation-delivery-verification.json 为准。

检查和写入之间仍可能发生其他线程的生命周期变化；这些检查不能撤销服务器已经接收的操作，也不提供跨实例存储或全局账号/UI 事务。直接修改 SharedPreferences、磁盘失败持久化、原生执行和真实服务器行为未由本轮验证。继续遵守仅验证源码与本地构建的范围，整个迁移目标保持进行中。

## 模型同步的登录生命周期与取消续验（2026-11-16）

继续检查模型导入的请求归属，新增 RelayModelOwnershipTest 共十六项 JVM 用例。修复前其中十二项断言失败，原始证据为 D:/poem/reports/continuation-relay-model-ownership-before.xml。覆盖相同凭据重新保存、清除后恢复、同主密钥重新登录、改密发布结束旧生命周期，以及这些变化后的旧成功、拒绝、其他异常、空结果、不可解密结果和取消。另有传输层在取消后仍返回成功、401、404 或网络错误的用例，防止已取消请求继续改变模型缓存或凭据。分组用例中的多个响应不重复计为测试数量；十二项失败也不等于十二个独立根因。

ComputerHub.syncComputerModels 和 isLatestModelSync 现在同时核对最新模型请求标识及 ComputerStore.RelaySnapshot 的登录生命周期，复用已有 ownsRelayAccount 和 clearRelayAccountIfCurrent，不再只比较服务器和主密钥。普通令牌续期保留生命周期，显式登录、清除或改密发布使旧请求失效。当前凭据确实被拒绝时按快照条件清除账号；清除后保留 NoAccount 状态，不再覆盖成 Failed。同一登录的旧令牌被拒绝而新令牌已续期时保留账号，模型同步记为失败，等待后续刷新。

模型拉取的成功和异常先作为结果保存，在解释结果及进入发布区域前检查协程取消状态，防止不响应取消的传输层稍后成功、404 或异常继续产生业务写入。取消仅在请求仍归属于当前生命周期和最新模型请求时恢复 Idle，不覆盖后来登录或后来请求的状态。既有 RelayAccountLifecycleTest 的续期正向用例改为调用实际 renewRelayToken；saveRelayAccount 表示显式保存新登录，不能继续用它模拟普通续期。

修复后十六项新增用例与既有账号、列表、电脑模型、偏好及加密迁移共 145 项定向测试全部通过，明细为 D:/poem/reports/continuation-relay-model-ownership-targeted-tests.json。正向用例保留实际令牌续期、当前模型解密与初次导入、当前网络失败保留账号和缓存，以及旧令牌拒绝不撤销续期凭据。请求和凭据均为注入的内存实现与合成数据，没有真实账号操作。该修改没有新增持久化字段、改变私有数据密文或调整 Happy 模型同步密钥派生与网络协议。

全量命令实际统计 6868 项、99 项失败、9 项跳过：core 3890 项中 42 项失败、5 项跳过，app 2825 项中 57 项失败、4 项跳过，强制重跑的 Happy 两模块 153 项全部通过。完整命令因测试失败返回失败。与上一份 6852 项结果逐方法比较，失败没有新增或减少，证据为 D:/poem/reports/continuation-relay-model-ownership-last-delivery-comparison.json。选取的迁移、账号、追踪、路径、配对与静音恢复集合共 239 项全部通过；该集合与 Happy 模块分别统计。现有 Windows/POSIX 前置条件和历史 Android 结果仍不能证明未执行的新原生分支。

本轮的三种 APK、源码及原生资源哈希、空更新仓库和代码入包核验以 D:/poem/reports/continuation-delivery-verification.json 为准。完整命令日志为 D:/poem/reports/continuation-relay-model-ownership-full-validation.log，源码差异为 D:/poem/reports/continuation-relay-model-ownership-source.patch。开发包和既有 Android 测试包构建记录在 D:/poem/reports/continuation-relay-model-ownership-dev-compile.log；普通包及十一项文档/架构检查记录在 D:/poem/reports/continuation-relay-model-ownership-normal-assemble.log。既有测试包的构建与复用不计为设备执行。范围仍是同一 ComputerStore 的生命周期检查和模型请求锁；检查后其他线程仍可能切换账号，不提供跨账号、模型存储的全局事务。没有验证设备运行、真实服务器或直接修改偏好的路径，整体目标继续进行。

## 配对密钥清理与解除失败续验（2026-11-16）

检查私有配对身份文件时确认 WrappedKeyFile.clear 忽略 File.delete 的失败返回值，可能在文件仍存在时继续后续清理；AndroidAdb 又忽略 Keystore 包装别名删除异常，界面无法区分清理是否完成。AdbIdentitySource.forget 在实际清除前只丢弃缓存、未重置 Loaded 等状态，失败后诊断状态也可能与缓存不符。首批 AdbKeyClearTest 九项与 AdbUnpairCleanupTest 五项在修复前共十四项中有七项断言失败，原始证据分别为 D:/poem/reports/continuation-adb-key-clear-before-AdbKeyClearTest.xml 和 D:/poem/reports/continuation-adb-key-clear-before-AdbUnpairCleanupTest.xml。

WrappedKeyFile.clear 改为 Files.deleteIfExists：没有文件时正常结束，实际删除失败时向调用方抛出异常，只操作选定条目、不递归删除目录、不清理历史恢复文件。AdbIdentitySource.forget 在调用可失败的清理前同时重置缓存与 NotLoaded 状态。AndroidAdb 在文件清除后继续删除当前 Poem 与历史包装别名，遇到异常不再忽略；可能部分完成，需要重试，不能宣称文件与 Keystore 构成原子事务。

BuiltinShellEngine.unpair 在清理前关闭已配对和 USB 启动标记，并以进程内 cleanupPending 阻止自动重连。失败显示 Failed(Unknown) 并记录诊断，取消继续向调用方传播，均不报告 NotPaired 成功；迟来的 helper 状态不会掩盖未完成的清理。重试和再次配对先重试清理，清理成功后才能恢复通常的配对流程。该标记不持久化；重启后的行为由已写入的配对、USB 标记及平台实际状态决定，不保证跨进程保留未完成清理的错误提示，也不宣称所有配对与解除操作已具有全局事务语义。

修复后，新增两类共十七项用例与既有密钥读取、迁移、配对、助手引擎和设置流程合计 118 项定向测试全部通过，明细为 D:/poem/reports/continuation-adb-key-clear-targeted-tests.json。比首批多出的三项覆盖重配对不能绕过失败清理、清理重试成功后正常配对，以及迟来的 helper 事件。文件用例在宿主临时目录使用合成 AES/RSA 密钥，平台生命周期用例注入内存实现；没有访问真实手机或 Android Keystore。实际别名删除只通过源码与编译检查，未执行 Android 运行验证。

另核对当前 D:/poem/poemcomputer/crates/poem-Android/src/login.rs 的 sync_key 与安卓 ModelSync.syncKey，均使用 Poem Sync 及 models/v1 派生路径；双方模型 KV 键均为 sync:models:v1。Python 独立复算结果与已有 Kotlin 固定向量一致，证据为 D:/poem/reports/continuation-desktop-model-source-parity.json。此项是当前电脑端与安卓源码及独立向量比较，没有编译或运行 Rust，没有新增未经证据支持的历史加密域回退。

全量命令统计 6885 项、99 项失败、9 项跳过：core 3907 项中 42 项失败、5 项跳过，app 2825 项中 57 项失败、4 项跳过，强制重跑的 Happy 两模块 153 项全部通过。命令因测试失败返回失败。与上一份 6868 项快照逐方法比较，失败没有新增或减少；从完整结果选取的迁移、账号、路径、追踪、配对与恢复集合共 256 项全部通过，与 Happy 两模块分别统计。比较证据为 D:/poem/reports/continuation-adb-key-clear-last-delivery-comparison.json。只读运行 wsl.exe --list --quiet 确认本机未安装 WSL，记录为 D:/poem/reports/continuation-local-posix-runner-inventory.json，没有安装或修改系统环境；此结果不能代替 POSIX 或 Android 分支运行验证。

本轮完整命令日志为 D:/poem/reports/continuation-adb-key-clear-full-validation.log，生产和测试代码差异为 D:/poem/reports/continuation-adb-key-clear-source.patch。开发包与既有 Android 测试包构建记录为 D:/poem/reports/continuation-adb-key-clear-dev-compile.log，普通包及文档/架构检查记录为 D:/poem/reports/continuation-adb-key-clear-normal-assemble.log。最终三种 APK 的包名、源码与原生资源哈希、空更新仓库及代码入包核验以 D:/poem/reports/continuation-delivery-verification.json 为准。源码与本地构建仍是本轮范围，设备端授权记录、真实 Keystore 行为与系统权限撤回不计为本轮已验证，整体目标继续进行。

## 登录服务器配置保留续验（2026-11-16）

发现 ComputerHub.lastServer 将任何包含 :44755 的已保存地址替换为默认服务器，路径或查询参数中的相同片段也会触发。这会使已经迁移成功的 relay.server 无法作为登录预填显示。没有证据能把某个端口上的全部自定义服务器判定为废弃，因此删除该字符串规则：明确保存的非空白地址原样返回；仅在缺失或全为空白时使用现有 Happy 默认服务器。读取不回写服务器配置，不修改账号密文或其他偏好。

新增 RelayServerPreferenceTest 八项 JVM 用例，修复前五项断言失败，原始证据为 D:/poem/reports/continuation-relay-server-preference-before.xml。覆盖不同自定义端口、路径和查询参数、重新创建 Hub、清除配置、空白配置、账号及用户内容保持，以及历史偏好迁移后继续预填。修复后的新用例和既有账号、模型、偏好及加密迁移共 153 项定向测试全部通过，明细为 D:/poem/reports/continuation-relay-server-preference-targeted-tests.json。

核对当前安卓默认地址与 D:/poem/poemcomputer/crates/poem-Android/src/cli_args.rs 中的 DEFAULT_SERVER 一致，证据为 D:/poem/reports/continuation-relay-server-default-source-parity.json。此项仅为源码一致性；没有编译或运行 Rust，没有请求服务器、验证地址可用性或执行真实登录。测试使用合成内存偏好和账号，不访问手机。

全量命令实际统计 6893 项、99 项失败、9 项跳过：core 3907 项中 42 项失败、5 项跳过，app 2833 项中 57 项失败、4 项跳过，Happy 两模块强制重跑的 153 项全部通过。与上一份快照逐方法比较，失败没有新增或减少；完整命令仍因测试失败返回失败。选取的迁移、账号、模型、路径、追踪、配对和恢复集合共 264 项全部通过，与 Happy 两模块分别统计。证据为 D:/poem/reports/continuation-relay-server-preference-last-delivery-comparison.json 和 D:/poem/reports/continuation-relay-server-preference-focused-tests.json。Windows 前置条件失败及历史 Android 记录不能证明当前未执行的原生分支通过。

完整命令日志为 D:/poem/reports/continuation-relay-server-preference-full-validation.log，代码差异为 D:/poem/reports/continuation-relay-server-preference-source.patch。开发包与既有 Android 测试包构建使用 D:/poem/reports/continuation-relay-server-preference-dev-compile.log，普通包恢复与十一项文档/架构检查使用 D:/poem/reports/continuation-relay-server-preference-normal-assemble.log。三种 APK 的实际包名、源码及原生资源哈希、空更新仓库与当前代码入包核验以 D:/poem/reports/continuation-delivery-verification.json 为准；构建结果不代表设备执行。源码与本地构建是本轮范围，整体迁移目标继续进行。

## 登录、注册与两步验证的请求归属续验（2026-11-16）

检查登录入口时复现：请求发出后退出、清除或替换账号，迟到的登录、注册和两步验证成功仍可能重新保存旧账号；同一 Hub 较早的请求也可能覆盖较新的尝试。旧错误和两步验证质询还会被 ComputerPairScreen 当作当前结果。新增 RelayLoginOwnershipTest 首批十六项用例在修复前十二项断言失败，原始证据为 D:/poem/reports/continuation-relay-login-ownership-before.xml。这是失败场景数量，不代表十二个独立根因。

ComputerHub 的三个认证入口现在共享 authenticate：发起时检查取消并登记本 Hub 的最新请求，捕获 ComputerStore 的登录生命周期；成功保存、失败返回和每一步 HTTP 前后均核对归属。显式保存、清除、退出和改密完成使旧生命周期失效，普通令牌续期不影响当前登录尝试。即使没有已登录账号也能捕获生命周期，避免首次登录的迟到响应撤销退出操作。ComputerStore.saveRelayAccountIfCurrentLogin 在同一实例监视器内核对生命周期并保存，避免独立检查后无条件写入。

RelayLogin 的可选 beforeRequest 回调统一放在 HTTP 步骤前后，默认调用仍检查协程取消；验证码核验或 salt 返回后请求已失效时，不再继续发送注册或密码登录。接口路径、匿名请求方式、Happy 密钥派生、账号密文和持久化字段均保持原协议。已失效的错误和质询向页面报告取消；页面已有取消分支不会将其当作新账号的错误。已发出的请求可能已经被服务器处理，此修复不撤销远端副作用。

修复后二十项新增用例与既有账号、模型、服务器配置、偏好及加密迁移共 173 项定向测试全部通过，明细为 D:/poem/reports/continuation-relay-login-ownership-targeted-tests.json。另补的四项检查两个 Hub 共享同一存储、两步验证取消、预先取消时不创建 deviceId 或发请求，以及本地凭据加密失败时保留真实错误。最后一项曾复现新增保护错误地将本地写入失败转换为取消，证据为 D:/poem/reports/continuation-relay-login-ownership-publication-before.xml（二十项中一项断言失败）；已将远端响应过滤与本地发布分开，使加密失败不再被掩盖，旧账号和记住的服务器仍保留。测试使用合成账号、内存偏好和直接注入的 HTTP 响应，部分故意在取消后继续返回；没有 Socket、真实服务器、账号或手机操作。

最新请求顺序仅在同一 Hub 内保证；条件保存和生命周期在同一 ComputerStore 实例内保证，包括共享此实例的多个 Hub，不提供跨存储实例、直接偏好写入或全局账号/UI 事务。活跃登录开始时按既有逻辑创建的 deviceId 不会在后续取消时删除。没有验证 Android Keystore、设备界面或真实服务，构建与代码入包检查不能替代这些运行证据。

最终全量命令统计 6913 项、99 项失败、9 项跳过：core 3907 项中 42 项失败、5 项跳过，app 2853 项中 57 项失败、4 项跳过，Happy 两模块强制重跑的 153 项全部通过。与上一份 6893 项快照逐方法比较，失败没有新增或减少；命令仍因测试失败返回失败。选取的迁移、账号、模型、服务器配置、路径、追踪、配对和恢复集合共 284 项全部通过，与 Happy 两模块分别统计。证据为 D:/poem/reports/continuation-relay-login-ownership-last-delivery-comparison.json 和 D:/poem/reports/continuation-relay-login-ownership-focused-tests.json。宿主平台前置条件失败和历史 Android 结果仍不能证明当前未执行的原生分支。

完整日志为 D:/poem/reports/continuation-relay-login-ownership-full-validation.log，代码差异为 D:/poem/reports/continuation-relay-login-ownership-source.patch。开发包和既有 Android 测试包构建使用 D:/poem/reports/continuation-relay-login-ownership-dev-compile.log，普通包恢复与十一项文档/架构检查使用 D:/poem/reports/continuation-relay-login-ownership-normal-assemble.log。最终三种 APK 的实际包名、源码及原生资源哈希、空更新仓库和当前代码入包检查以 D:/poem/reports/continuation-delivery-verification.json 为准。没有 ADB 查询、安装、手机数据访问或真实账号操作，整体迁移目标继续进行。

## 模型导入与设置发布续验（2026-11-16）

核对模型私有设置的实际读写链路，发现 ComputerModelsStore.update 先发布 StateFlow 再加密和保存；失败会使当前界面与保存内容不一致，首次同步还可能错误标记为已初始化。新增 ComputerModelsPublicationTest 九项用例，修复前七项断言失败，证据为 D:/poem/reports/continuation-model-import-publication-before.xml。覆盖初次同步、后续缓存、编辑密钥及未知字段、导入、删除、选择、观察者发布顺序，以及运行状态不落盘和保存期间的状态变化。

现在先构造并加密新状态，保存回调成功返回后再发布 StateFlow；加密或回调抛错时保留原先发布的模型、缓存、选择和初始化状态。setStatus 与数据更新使用同一存储实例监视器，避免发布顺序调整后覆盖较晚的运行状态；手动缓存导入也在同一监视器内读取和合并。真实 SharedPreferences 仍使用 apply，回调返回不等于磁盘同步成功，不宣称实现磁盘事务或回滚回调已经部分产生的副作用。

ComputerModelsScreen 原先先同步、再无条件导入缓存，同步失败或没有当前账号也可能重新覆盖手机编辑。按钮现调用 syncComputerModels(importProfiles = true)，只在本次成功响应仍归属于当前登录和最新模型请求时导入。ComputerModelsStore.onSynced 将新缓存、时间及供应商合并放进一次加密保存，不再分两次发布；同 id 以此次电脑配置为准，仅手机存在的供应商、账号选择和协议未知字段保留。默认后台同步仍只刷新缓存，首次同步自动种入模型的行为不变；明确导入旧缓存的独立 API 仍保留。

修复后九项保存测试和十二项 RelayModelImportTest，与既有账号、模型、偏好、加密及服务器配置共 194 项定向测试全部通过，证据为 D:/poem/reports/continuation-model-import-publication-targeted-tests.json。新集成用例覆盖单次发布、网络或服务器失败、无远端值、密钥不匹配、未登录、取消后延迟响应、退出、被较新后台请求取代、保存失败后重试、默认后台同步、空配置及首次导入。全部使用合成账号、内存保存回调和注入 HTTP，没有 Socket、手机、真实账号或 Android Keystore 操作。界面连接点仅由源码和编译验证；锁与条件检查仍不构成跨账号、模型存储或全局 UI 事务。

最终全量命令统计 6934 项、99 项失败、9 项跳过：core 3907 项中 42 项失败、5 项跳过，app 2874 项中 57 项失败、4 项跳过，Happy 两模块强制重跑的 153 项全部通过。与上一份 6913 项快照逐方法比较，失败没有新增或减少；完整命令仍因测试失败返回失败。迁移、账号、模型、配置、路径、追踪、配对和恢复重点集合共 305 项全部通过，与 Happy 两模块分别统计。证据为 D:/poem/reports/continuation-model-import-publication-last-delivery-comparison.json 和 D:/poem/reports/continuation-model-import-publication-focused-tests.json。Windows/POSIX 前置条件和历史 Android 结果仍不能证明当前未执行的原生分支。

完整日志为 D:/poem/reports/continuation-model-import-publication-full-validation.log，代码差异为 D:/poem/reports/continuation-model-import-publication-source.patch。开发包与既有 Android 测试包构建使用 D:/poem/reports/continuation-model-import-publication-dev-compile.log，普通包恢复与十一项文档/架构检查使用 D:/poem/reports/continuation-model-import-publication-normal-assemble.log。最终三种 APK 的包名、源码及原生资源哈希、空更新仓库和当前代码入包检查以 D:/poem/reports/continuation-delivery-verification.json 为准。继续遵守仅验证源码和本地构建的范围，整体迁移目标继续进行。
