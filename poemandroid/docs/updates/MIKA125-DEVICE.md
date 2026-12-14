# Mika125 真机验证

日期：2026-12-05（America/Los_Angeles）。分支：`mika125`。迁移代码基线：`7df4a1bd0`；本次设备测试、通话窗口修复和本文在该基线上手工修改。未复制 Mika 源文件，保留 Poem 的生产包名和 API。

本轮 APK 构建时 Git 标记为 `7df4a1b`，窗口修复当时位于工作区，已实际编入新包。产物以本文记录的 SHA-256 区分，不将嵌入的基线标记误作修复提交号。

## 环境与数据保护

- Windows，仓库内 `environment/jdk-17`、Android SDK 和 Gradle 缓存，通过 `build.bat` 构建。
- 真机：小米 10 Pro，Android 13 / API 33，arm64。ADB 已授权。
- 原有应用：`jensen.poem`，0.1.43 / 44，Android Debug 签名。本次未卸载、清数据或替换该应用。
- 原应用核对：安装路径保持不变，`lastUpdateTime=2026-12-02 15:06:35`；测试前公开 base.apk 与测试后手机上的 base.apk 的 SHA-256 均为 `1DC8F0CA3B8EC0353ABDF6FB1CFFBCED80E9AB663CC2F12589FB5453137B6F03`。这项核对只读取安装包，不是用户数据备份。
- 定向测试应用使用项目已有的 `-PdevInstall`：`jensen.poem.dev`；测试包为 `jensen.poem.dev.test`。
- 视频短片由测试现场编码生成；文件和设置使用临时目录；相册测试仅删除自己创建的条目。不读取原应用的数据库、账号或个人相册。
- 菜单 `D:\poem\poem_menu.bat` 的 debug/release 选项最终调用 Android `build.bat`。本次直接使用相同构建入口，增加隔离安装和定向测试参数。

## 构建与执行命令

工作目录为 `D:\poem\poemandroid`。所有 Gradle 构建串行执行。

```powershell
& .\build.bat :app:assembleDebug :app:assembleDebugAndroidTest -PdevInstall `
  --offline --console=plain --max-workers=1 --no-parallel `
  '-Dorg.gradle.jvmargs=-Xmx5g -Dfile.encoding=UTF-8' `
  '-Pkotlin.compiler.execution.strategy=in-process'

# 使用菜单同一签名环境；不输出凭据。
. 'D:\poem\poem-keys\set-signing-env.ps1' *> $null
& .\build.bat :app:assembleRelease :app:assemblePerf -PdevInstall `
  --offline --console=plain --max-workers=1 --no-parallel `
  '-Dorg.gradle.jvmargs=-Xmx5g -Dfile.encoding=UTF-8' `
  '-Pkotlin.compiler.execution.strategy=in-process'
```

安装采用 `adb install -r`，没有使用卸载或清数据参数。测试采用 `adb shell am instrument -w -r -e class <定向测试类列表> jensen.poem.dev.test/androidx.test.runner.AndroidJUnitRunner`。ADB 进程退出码不能替代 JUnit 结果，必须核对测试终态和失败/跳过记录。

## 本轮手工修改的文件

路径均相对 `app/src/androidTest/java/jensen/poem/`。

| 文件 | 改动与目的 |
|---|---|
| `cap/sandbox/WorkspaceFileGateDeviceTest.kt` | 新增真实 Android FD 的整文件替换、0750 权限保留、旧 SHA-256/文件删除冲突、嵌套中文路径和符号/硬链接拒绝测试 |
| `cap/sandbox/SandboxFileToolsDeviceTest.kt` | 新增通过生产动作执行入口调用 read/edit/write/list 的测试，核对 CRLF、中文、精确匹配次数、空替换、指纹冲突和 glob 不跟随目录链接 |
| `settings/SettingsPersistenceDeviceTest.kt` | 新增 Android 文件系统上的设置重载、保存失败、内存观察值、运行中/新任务权限及临时文件清理测试 |
| `media/VideoDeviceTest.kt` | 新增软件 AVC 短片夹具；验证元数据、抽帧与缩放、非法视频/路径、Movies 发布字节一致、取消/失败清理和启动清理范围 |
| `ui/TaskGoalProgressTest.kt` | 接入已有 ForegroundUiRule，以正常前台启动方式适配设备后台启动限制；保留原有界面断言 |
| `voicecall/ui/VoiceCallOverlayTest.kt` | 同上；宿主匹配主界面窗口配置，状态断言使用主题已有的 reduceMotion，模拟连接消除初始化竞态；装配同步生产 taskProgress 订阅，时钟查找使用未合并语义树；新增快速完成的两任务分卡和固定横屏键盘输入用例，原输入用例固定竖屏；通过真实输入/发送及系统返回键验证 |
| `chat/ui/ChatFollowUpTest.kt` | 同上，保留待办消息展示、长按和启动操作断言 |

生产文件 `app/src/main/java/jensen/poem/voicecall/ui/VoiceCallOverlay.kt`：通话 Dialog 显式设置全屏窗口尺寸与 `SOFT_INPUT_ADJUST_RESIZE`，内容改为使用实际窗口测量边界，底部控制台增加滚动容器。它使用独立窗口，仅给 MainActivity 设置该属性不足以防止系统上移 Dialog；项目使用的 Compose 1.7.6 在 `usePlatformDefaultWidth=false` 时还会按配置的屏幕高度重新测量，不能只依靠该开关实现全屏和键盘避让。横屏键盘弹出后，声波、输入行和控制按钮的总高度也可能超过可用空间。保留实际输入、发送点击、输入清空与任务卡片断言，不能以直接调用 session 替代按钮路径。

文档 `docs/updates/MIKA125-DEVICE.md` 新增本轮逐文件改动、构建、真机结果与验证边界；`docs/updates/MIKA125.md` 更新原来的待设备验证状态、debug 产物信息并链接本文。本轮合计 7 个测试文件、1 个生产文件、2 个文档文件。

## 正式签名产物

release 构建结论：**builds**。R8 收缩/混淆和资源收缩已执行，两份 APK 均经 `apksigner verify --verbose` 验证通过（v2，有效签名者 1 个）。`aapt dump badging` 核对包名 `jensen.poem`、版本 0.1.43 / 44、min SDK 29、target SDK 35、compile SDK 36。

产物目录：`D:\poem\poemandroid\app\build\outputs\apk\release`。

| APK | 字节数 | SHA-256 |
|---|---:|---|
| `app-arm64-v8a-release.apk` | 108,715,487 | `36E16CA45043C6BD744060BF749963F4B29404BFD82773ABCF69113327033157` |
| `app-universal-release.apk` | 158,757,944 | `32CA0E1EFE25BADEB8129285CBE14E590F917F34640B86A132211DCBF08E6262` |

这两份包含通话窗口修复的 release APK 生成于 2026-12-05 16:09 UTC（洛杉矶时间 08:09），已重新验签，替代前一轮 14:48 UTC 的产物。正式签名证书 SHA-256：`befb3ed6f667f53ef4baa3463d6c18539798cb945787fde2c1dcecdfd4a06da1`。已安装原应用及本次 debug 的证书 SHA-256：`0434ba57030c4f63cc1ad39045246921061d955742dd3cf5bd0d8d1bfe2c8467`。签名不兼容，未尝试卸载替换原应用。

## 已识别的设备与测试夹具限制

1. 小米最初返回 `INSTALL_FAILED_USER_RESTRICTED`。用户开启 USB 安装并允许后，隔离 debug 应用和测试 APK 均成功安装。
2. 初版文件工具测试尝试直接构造 core 内部 ActionPass，测试编译拒绝；已改用项目已有的 `runAction`，经生产动作执行入口调用。
3. 默认 Qualcomm AVC 编码器拒绝 160×96 测试夹具配置，发生在进入应用视频解码代码之前。夹具改为明确选择系统软件 AVC 编码器，且导出失败/清理测试不再依赖编码器。
4. 本机应用沙箱不允许创建硬链接。相关测试遵循现有契约的 Assume 规则记录为跳过，不宣称已在该机验证硬链接场景。
5. 首轮在界面测试启动时停留于桌面，随后终止测试进程。该不完整轮次不作为整轮通过；界面测试改为使用仓库已有的前台启动规则后重跑。
6. 相册清理测试的收尾曾再次删除已经不存在的 URI，被 Android 返回 SecurityException。现已在确认启动清理删除条目后从测试的待清理列表移除，避免重复删除；应用生产代码未因该夹具问题改动。
7. 通话球的持续装饰帧让 Compose 状态测试等待空闲超时。状态用例改用主题已有的减少动画模式；不以这些状态断言代替连续动画帧率或视觉平滑性验证。
8. 旧通话 UI 测试装配仍合并 busy/lines，导致初始进度被当作旧基线丢弃；生产 VoiceCallController 已使用 taskProgress。测试现与生产装配一致，并新增快速完成的连续两任务 UI 回归。时钟位于合并语义节点内部，测试查找改为未合并语义树，保留文本断言。
9. 模拟连接协程曾通过尚未赋值的外部 lateinit Call 变量获取连接对象，导致偶发 Provider 失败。改为接收 Call 自身的连接 lambda，直接使用已初始化的 rt；未改变生产连接实现。
10. 设备会根据传感器自动进入横屏。通话输入失败时的截图及窗口记录确认 Dialog 使用 `adjust=pan`，输入框位于负 Y 且高度为零。先将测试宿主设为与 MainActivity 一致的 edge-to-edge/adjustResize 后复测仍失败；仅修复独立 Dialog 的窗口属性仍不足以容纳横屏键盘和控制台，因此继续为控制台增加滚动。测试等待真实 IME 动画后的可见状态再点击发送。旧失败日志保留用于追溯，不计为通过。
11. 修正窗口测量后，独立竖屏/横屏输入的 2 项定向测试通过；随后 50 项整组中 46 项通过、3 项跳过、1 项失败，失败发生在横屏发送完成后读取任务列表。发送清空与任务进度断言均已通过，但短窗口内键盘和控制区占满高度，LazyColumn 不会组成任务卡片。横屏用例增加真实返回键收起 IME 后读取任务卡片；竖屏保留键盘打开时的卡片断言。最终结论以修正后的整组重跑为准，不累计这轮结果。
12. 上述测试调整后的整组仍有 1 项竖屏输入失败：控件已可见，但真实 IME 动画仍在改变窗口坐标，点击完成时文本未清空。测试改为等待输入框与发送按钮的窗口坐标连续稳定 500 ms 再执行单次点击；不重试点击，也不绕过输入清空、任务执行和卡片断言。这是测试时钟与真实系统动画的同步处理，应用代码与已完成的 release/perf 构建不再变动。

## 验证边界

本轮定向设备测试使用模拟模型/音频会话，不等于真实付费模型、服务商账号轮换、麦克风通话或全部 UI/端到端功能验收。单台 Android 13 设备不能覆盖其他 Android 版本和 OEM。上一轮 585 项主机定向回归仍单独记录在 [MIKA125.md](MIKA125.md)，不与重复设备轮次累加。

正式 release 签名与手机现有 debug 签名不同，不能直接覆盖安装。正式签名包的构建/验签和 debug/perf 隔离包的设备执行结果须分别记录；不以隔离包启动成功宣称正式签名 APK 已安装。

## 隔离构建产物

以下均为 `jensen.poem.dev` / `Poem Voice Edition`、0.1.43 / 44，不覆盖原应用。debug 是设备测试宿主；perf 执行 R8 与资源收缩，使用 debug 证书且不可调试，用于优化代码的启动冒烟。

| APK | 字节数 | SHA-256 |
|---|---:|---|
| `debug/app-debug.apk` | 221,971,962 | `7C8B693A008CEACE6A5860AF1A790FF054E73804167A70CA626619231C2DB602` |
| `perf/app-arm64-v8a-perf.apk` | 108,943,583 | `F6A3E8618A017944790A358CA1A45A7113BBB5D288341A489253F2A2602C721A` |
| `perf/app-universal-perf.apk` | 158,986,040 | `30B1E17E70817455E9B740FA62CB206AF16CDD48DFBA8790A9100CD8A58C55EC` |

debug 生成于 2026-12-05 15:47:48 UTC，perf 生成于 16:28 UTC；debug 与 perf arm64 已通过 apksigner v2 验证。`:app:assembleRelease :app:assemblePerf` 最终串行构建 **BUILD SUCCESSFUL in 36m 55s**，日志 `D:\Mika-comparison-20261205\mika125-release-final-build.log`。

## 最终设备测试结果

包含通话窗口修复的 debug 应用及最终测试 APK 在同一设备整组执行：**50 项发现，47 项通过，3 项 Assume 跳过，0 失败**。JUnit 原始尾部为 `OK (50 tests)`，但其中 3 项的状态码是 `-4`，不将它们计为通过。整组耗时 41.357 秒。

| 测试类 | 发现 | 通过 | 跳过 |
|---|---:|---:|---:|
| WorkspaceFileGateDeviceTest | 21 | 18 | 3 |
| SandboxFileToolsDeviceTest | 2 | 2 | 0 |
| SettingsPersistenceDeviceTest | 2 | 2 | 0 |
| VideoDeviceTest | 5 | 5 | 0 |
| SandboxSmokeTest | 2 | 2 | 0 |
| TaskGoalProgressTest | 1 | 1 | 0 |
| VoiceCallOverlayTest | 14 | 14 | 0 |
| ChatFollowUpTest | 3 | 3 | 0 |

随后单独重复竖屏输入、横屏键盘输入、快速连续任务分卡三项：**3 项全部通过**，10.447 秒。这些是重复验证，不加入独立测试总数。

最终日志：`D:\Mika-comparison-20261205\mika125-device-stable-50.log`、`mika125-device-repeat-input.log`；最终测试构建日志 `mika125-device-stable-test-build.log`，构建成功耗时 2 分 16 秒。之前名称含 final/verified 的失败日志保留用于追溯，不能据其名称代替结果。

对应 `app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk` 为 7,407,422 字节，SHA-256 为 `53E1C653F08BDF047686DE1E41C28DAE18ACEA7028E8D6AE51636FB3627155AB`。源码及文档的最终 `git diff --check` 检查通过。

## perf 真机启动

整组 debug 测试完成后，通过 `adb install -r` 安装上述 arm64 perf 包。安装成功，手机上 `jensen.poem.dev` 的 base.apk SHA-256 与该产物一致；包 flags 中没有 `DEBUGGABLE`。原应用安装路径与安装包哈希再次确认未变。

仅对 `jensen.poem.dev` 执行三轮 `am force-stop` 后 `am start -W`，结果如下：

| 轮次 | 状态 | 启动类型 | TotalTime / WaitTime（毫秒） |
|---|---|---|---|
| 1 | ok | COLD | 1606 / 1621 |
| 2 | ok | COLD | 1838 / 1850 |
| 3 | ok | COLD | 544 / 549 |

这是启动冒烟记录，未做控制环境下的性能基准，不能据三次数字判断优化幅度。最后进程 PID 11506 保持运行，该 PID 的 AndroidRuntime error 日志为空。已查看设备截图，独立应用的「手机操作」引导页正常显示；没有配置额外设备权限或云端账号。设备自动旋转恢复为 `free`。

证据：`D:\Mika-comparison-20261205\mika125-perf-startup.log`、`mika125-perf-runtime.log`、`mika125-perf-home.png`。任务结束时手机上的隔离应用为 perf 版，原 `jensen.poem` 仍保留。
