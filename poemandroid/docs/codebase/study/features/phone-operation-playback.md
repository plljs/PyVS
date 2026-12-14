# 手机模式操作回放：不可用原因分析

## 2026-11-19 修复进展

以下“根因”和“独立问题”保留的是修复前的分析基线；当前源码已做以下调整：

- 正式导航新增 Report / Playback，并从手机聊天回复、运行过程接入任务报告与操作回放。报告证据页可以跳到对应截图。
- 报告连接实际任务存活状态，前台页面在任务运行时每秒读取本地记录；缺帧时再尝试最多 5 次，离开前台停止刷新。页面提供加载、空记录、已清理、读取失败和手动刷新状态。
- 按事件顺序补入未被 TaskPlayback 引用的 Media，并对重复 Media 去重；普通截图不虚构点击标记。
- 当前播放位置按截图编号定位；解码完成后才开始该帧计时。刷新可重新解码主图及报告缩略图，解码失败可以跳过。
- RunHandle 截图通过临时文件完整写入后替换目标文件，避免播放器看到尚未写完的 JPEG。
- 保留最近 30 次运行、受保护页面无法截图、子任务并非全部采集等边界仍然存在；本次未承诺完整连续录屏。

验证结果：通过项目自带 `build.bat` 执行 `:app:assembleDebug`，并执行 TaskReportViewModelTest（8 项）、TaskPlaybackActionsTest（8 项）、TaskReportExportTest（4 项）、RunStoreTest（12 项），共 32 项全部通过。包标识为 `jensen.poem`，产物为 `app/build/outputs/apk/debug/app-debug.apk`。当前 `adb devices -l` 未检测到设备，因此未安装，也未声称正式导航和播放器通过本轮真机交互验证。

### 同日真机验证补充

设备 576e085c / Mi 10 Pro 重新连接后，使用 `adb install -r` 成功安装上述 APK，未卸载、未清空应用数据。通过已有手机会话检查正式页面：

- 聊天“操作回放”打开成功，显示 21 帧及截图；自动播放从第 1 帧推进至第 21 帧。
- 手动切换到第 20 帧后刷新，仍为第 20 帧且处于暂停状态。
- 点击画面可打开全屏截图，系统返回依次关闭全屏、回到聊天。
- “任务报告”打开成功，报告缩略图正常显示；点击“结束时页面”进入回放第 21 帧，返回回到报告。
- “查看过程”进入运行过程，其中的回放入口打开第 1 / 21 帧；返回回到运行过程。
- 本轮检查未发现应用崩溃，结束时回到原手机聊天。未调用模型生成新任务，未验证后台录制、受保护页面和子任务截图覆盖。

分析时间：2026-11-18T23:01:22（本机时间）。范围仅限手机聊天回复下的“任务报告 / 操作回放”，包括记录采集、文件存储、页面导航与播放器。个人助手 `PersonalReplayDialog` 和经验路线自动执行 `core/replay` 是另外两套功能，未把它们混作聊天回放。

## 基线与检查方式

- 仓库分支为 master，尚无 HEAD 提交；相关应用源文件均为未跟踪文件。因此本报告描述当前工作区，不代表某个已提交版本。
- 只读分析源码并通过已授权 ADB 读取两次现存运行记录；未调用模型、执行手机任务、清空数据或修改应用源码，未构建或运行测试。
- 设备：576e085c / Mi 10 Pro；应用：jensen.poem。只在本机内存分析记录、图片结构和计数，没有在报告中保存用户对话或截图。

## 直接根因：按钮没有接入真实导航（Confirmed）

1. `app/src/main/java/jensen/poem/ui/ChatScreen.kt:210–211` 的 `openReport` 和 `openPlayback` 默认是空 lambda。
2. `ChatScreen.kt:1321–1338 / ReplyActions` 在有 runId 时显示报告、回放按钮，点击调用以上回调。
3. `app/src/main/java/jensen/poem/ui/MainActivity.kt:530–568` 创建正式 ChatScreen 时只传入 `openRun`（运行过程）和 `openSource`（来源），没有传入报告、回放的回调。
4. `app/src/main/java/jensen/poem/ui/Navigation.kt:12 / Route` 没有报告、回放页面路由；MainActivity 的路由分发也没有创建这两个页面。
5. 全局检索 `TaskReportScreen(` / `TaskPlaybackScreen(` / `TaskReportViewModel(`：生产代码仅有定义，实际创建这些页面的调用出现在测试代码中。

所以“按钮存在、点击无反应”是确定的应用集成遗漏，发生在读取文件之前。`任务报告` 同样受影响。联网、登录、模型是否支持看图，都不能补上这个导航缺口。

## 手机现存数据的验证（Confirmed）

| 运行编号 | 事件数 | 操作回放步骤 | 回放引用帧数 | 实存 JPEG | 引用文件缺失 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 20261118-223011-mxjfdw | 21 | 1 | 1 | 1 | 0 |
| 20261118-223225-am4hik | 190 | 10 | 19 | 21 | 0 |

两份 JSONL 均可按行解析。22 个 JPEG 均通过文件头、结尾及尺寸标记检查，尺寸为 720×450；这不是对 Android 播放器逐帧解码成功的声称。当前样本不支持“没有截图所以无法打开”的解释。第二次运行另有 2 条 Media 事件；播放器优先 TaskPlayback 序列，不自动把全部 Media 合入。

## 原有采集与播放链路（Confirmed）

- `app/src/main/java/jensen/poem/task/TaskRun.kt / runs.open(goal)` 创建 files/runs/<runId>，将 RunHandle 交给 AgentLoop。
- `TaskRun.kt:983 / toolDispatcher` 主任务明确设置 `recordFrames = true`，不是默认关闭了录制。
- `core/src/main/kotlin/jensen/poem/core/uistate/Interfaces.kt / prepare、execute` 为界面写操作采集前后画面和操作标记。
- `core/src/main/kotlin/jensen/poem/core/uistate/ScreenSession.kt:217 / playbackFrame` 单次截图最多等待 1 秒，会检查页面权限、防截屏及窗口状态；不要求主模型具备视觉能力。
- `core/src/main/kotlin/jensen/poem/core/action/ActionExecutor.kt:265 / TaskPlayback` 保存截图并记录 beforeId / afterId。
- `app/src/main/java/jensen/poem/record/RunStore.kt / RunHandle` 异步压缩保存 JPEG 和事件。
- `app/src/main/java/jensen/poem/ui/TaskReportViewModel.kt:38 / load` 将事件转换成播放帧，过滤不存在或空文件。
- `app/src/main/java/jensen/poem/ui/TaskPlaybackScreen.kt:63` 已实现前后帧、定时播放、倍速、滑动、阶段定位、全屏和操作标记。

该功能是录制画面的只读播放，不是把操作再执行一遍，也不是连续录屏视频。

## 接入页面后仍需处理的独立问题

### 记录加载仅一次（Confirmed；触发条件需实际运行验证）

`TaskReportScreen.kt:56–60 / rememberReport` 只执行一次 vm.load，不观察文件更新。若任务仍在进行、画面尚未落盘或页面先加载为空，继续留在页面不会自动补入后续截图。TaskReportViewModel 使用 RunTimelineViewModel 默认 alive=false，也未连接实际运行状态。

### 加载异常没有页面级恢复（Confirmed）

同一加载协程没有 try/catch、显式错误状态和重试入口。RunStore.events 使用 readLines，存在 I/O 异常传播路径。无法仅凭源码认定必然崩溃；可以确认异常不会转换为可恢复的加载失败页面。

### 回放与普通截图不合并（Confirmed）

`TaskReportViewModel.kt:59–74 / playbackSteps` 只要存在任何 TaskPlayback，就直接返回这类事件；仅当完全没有 TaskPlayback 才退回 Media。若部分操作录制失败、存在只有 Media 的可用画面，不会补进现有操作回放。第二份实机样本有 21 张图片，但正式播放序列只引用其中 19 张。这是覆盖缺口，不能说图片丢失。

### 文件存在不等于可解码（Confirmed；本次未发现坏文件）

`TaskReportViewModel.kt:47` 仅检查长度；`TaskPlaybackScreen.kt:216–228` 解码失败会提示画面缺失，但仍通知 ready，自动播放可以继续到下一帧。应区分“已删除 / 写入未完成 / 解码失败”，并提供刷新或跳过。

### 保留策略会使旧对话入口失效（Confirmed）

`RunStore.kt:45、163 / prune` 默认仅保留最近 30 次运行并删除旧目录。聊天消息里的 runId 与记录保留周期不同；旧消息仍能显示入口，但没有可恢复的截图。需在入口区分可用、已清理、未采集，不应让所有记录看起来都能播放。

### 截图有意降级，采集链路需要显示原因（Confirmed）

`ScreenSession.playbackFrame` 遇到安全页面、没有窗口、权限或超时会取不到图。`RunHandle.media` 的待写队列上限为 4，过载时丢最旧帧。它们可能导致不完整播放，但本次两份样本的回放引用文件没有缺失，不能把这些可能路径冒充本次根因。

### 主任务以外不保证采集（Confirmed，影响范围有限）

TaskRun.kt 的 childTools 创建未设置 recordFrames，而 TaskTools.kt 默认 false。当前不能保证子任务画面出现在主任务回放里；这不解释普通聊天按钮无响应。

## 为什么现有测试没有发现主问题（Confirmed）

`app/src/androidTest/java/jensen/poem/ui/TaskReportScreenTest.kt:50–60` 自建 page 状态并直接实例化报告和回放页面。它能验证页面本身，不能证明 MainActivity 正式导航已接上。本次未运行这些测试。

## 建议修复顺序

1. 加入 Report / Playback 正式路由和对应 MainActivity 页面分发；ChatScreen 必须传入真实回调，避免用户可见按钮依赖空实现。
2. 使用可保存的 runId、初始截图编号和共享 TaskReportViewModel，接通报告→证据帧→回放、回放→返回及运行过程入口。
3. 增加加载 / 空记录 / 已清理 / 部分缺帧 / 失败重试状态；活动任务及异步落盘场景应支持刷新。
4. 将 TaskPlayback 与未覆盖的 Media 按实际事件关联补齐，保留已有动作定位，不凭轮次猜测。
5. 只需拿现存 19 帧的任务记录检查打开、播放、定位和返回，不必重复调用模型生成测试任务。

以上为 2026-11-18 的分析结论；后续源码修复情况见本文开头的更新记录。
