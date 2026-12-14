<!-- translated-from: README.md @ 1b81a1a66192 -->
<div align="center">

<img src="../media/logo.png" alt="Poem" width="88" />

# Poem

**你手机上的 AI 助理：说一句话，它替你操作 App、上网，把事办成。**

它在一块看不见的后台屏上干活，你照样刷你的手机。


<a href="../../LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-lightgrey" alt="license" /></a>

<br/>


<br/>

[English](../../README.md) · 简体中文 · [繁體中文](README.zh-Hant.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [Español](README.es.md)

<br/>

<img src="../media/wechat-send-side.gif" alt="一句话，Poem 在后台屏上打开微信、找到联系人、发出消息" width="640" />

<sub>一句话「给文件传输助手发一条消息」：左边是 Poem 的对话，右边是它在后台屏上的每一步（加速 4 倍，聊天列表已打码）</sub>

</div>

## 一句话，办成一件事

<table>
<tr>
<td align="center" width="33%"><img src="../media/wechat-group.gif" width="230" alt="翻完微信群，总结今天聊了啥" /><br/><b>「总结一下群里今天聊了啥」</b><br/><sub>后台翻完聊天记录再总结</sub></td>
<td align="center" width="33%"><img src="../media/amazon-cart.gif" width="230" alt="在购物网站挑充电器加进购物车" /><br/><b>「30 美元以内、4.5 星以上的充电器」</b><br/><sub>挑好加进购物车，停在结账前</sub></td>
<td align="center" width="33%"><img src="../media/xhs-summary.gif" width="230" alt="总结一位博主最近发的内容" /><br/><b>「总结这个博主最近发了什么」</b><br/><sub>打开 App 逐条看完再整理</sub></td>
</tr>
</table>

<details>
<summary>更多演示</summary>

<table>
<tr>
<td align="center" width="33%"><img src="../media/boss-greet.gif" width="230" alt="在招聘网站上给 3 个岗位打招呼" /><br/>在招聘网站上给 3 个岗位打招呼</td>
<td align="center" width="33%"><img src="../media/google-flights.gif" width="230" alt="找最便宜的直飞航班" /><br/>找旧金山到纽约最便宜的直飞</td>
<td align="center" width="33%"><img src="../media/hacker-news.gif" width="230" alt="读出首页前 5 条和分数" /><br/>读出新闻站首页前 5 条</td>
</tr>
<tr>
<td align="center"><img src="../media/job-greet.jpg" width="230" alt="找岗位、打招呼" /><br/>找岗位、打招呼</td>
<td align="center"><img src="../media/music-vip.jpg" width="230" alt="看广告领听歌权益" /><br/>看广告领听歌权益</td>
<td align="center"><img src="../media/food-order.jpg" width="230" alt="凑满减点外卖，付款前问你" /><br/>凑满减点外卖，付款前问你</td>
</tr>
</table>

</details>

## 为什么是 Poem

| | |
|---|---|
| 📱 **不占你的屏幕** | 在一块单独的后台屏上打开 App、点、打字、翻页，你照常用手机；想看就点开小画面 |
| 🧩 **什么 App 都能用** | 像人一样看屏幕、找按钮，不需要 App 开放接口，也不用事先适配 |
| 🌐 **网页上直接叫它** | 内置浏览器里，对着正在看的这一页说一句，它就在这一页上干活；你一碰页面它就停 |
| 🧠 **越用越会** | 记住你说过的偏好；办成的事自动总结成技能，下次更快更稳 |
| 🔒 **按需共享数据** | 模型服务商与 Happy Relay 分别配置；仅启用需要的远程与同步功能 |
| 🆓 **开源、免费** | Apache-2.0，代码全部公开 |

## 三步开始

1. **下载安装**：使用本地构建或提供的 Poem APK，见[本地分发说明](../source-distribution.md)；包名为 `jensen.poem`。
2. **使用已有配置**：通过现有 Happy 账号入口登录，使用同步或导入的配置；确实需要时再到设置添加服务商，无需启动时重新填写 API（[模型与登录](../models.md)）。
3. **要操作手机 App 时**：按设置里「设置手机操作」的向导，在手机上配对一次无线调试（[设置指南](../setup-guide.md)）。只聊天、上网、处理文件可以跳过这一步。

然后说一句试试：「帮我订明天早上 9:40 和 10:00 的闹钟」「每天早上 8 点看看天气，下雨才告诉我」。

> 💡 手边有电脑？把这句话发给电脑上的 AI 助手，它会帮你装好：<br/>
> 请按本地 `docs/install-with-agent.md` 的步骤，帮我把 Poem 安装到通过 USB 连接的安卓手机上。

## 能做什么

| | |
|---|---|
| **操作 App** | 读长列表和聊天记录、点击输入、分享文字进 App；登录、验证码、付款请你接管 |
| **上网** | 内置电脑版浏览器，登录状态保留，能读页面、下载上传；翻页有节奏，遇到拦截交给你 |
| **此刻的屏幕** | 双击悬浮胶囊，把你正在看的这一屏发给 Poem：「这个怎么回」「帮我记下来」 |
| **定时与条件** | 「明早 9 点提醒我」「每周五做某件事」，到点在原对话里执行 |
| **随时插话、随时停** | 任务进行中继续说话补充要求，还没处理的可以长按撤回或修改；停下后交代做到哪了，说「继续」接着做 |
| **按住说话** | 输入框按住说话，字填进框里改了再发；悬浮胶囊长按说话，松开直接发出。用手机自带的语音识别，没有时可选服务商的语音模型 |
| **文件与计算** | 每个对话一个 Linux 沙箱，跑 Python、Node 和 shell，处理你发来的文件（arm64） |
| **电脑上也能用** | 电脑上的 AI 工具通过 CLI + Skill 或 MCP 给 Poem 派任务（[从电脑使用 Poem](../computer.md)） |

默认是**询问模式**：只有花钱（下单、付款）先问你，其他事直接做完；也可以换成**自主模式**。详见[询问与自主](../modes.md)。

每一项怎么用、有哪些细节，见[详细说明](../features.md)。

<details>
<summary>已经写了使用知识的 App 和网站（没写到的照样能用）</summary>

<!-- generated:knowledge:start -->
<!-- 这一段由 ./gradlew updateReadme 生成，不要手改 -->
| 类别 | 内置 |
|---|---|
| **App** | 阿里巴巴、支付宝、Android 设置、百度、百家号、哔哩哔哩、BOSS直聘、Chrome、得到、大众点评、抖音、飞书、Gmail、京东、即刻、快手、领英、美团、美团外卖、拼多多、QQ、QQ邮箱、QQ音乐、淘宝、Telegram、今日头条、Uber、Uber Eats、微信、微博、WhatsApp、X、闲鱼、小黑盒、小红书、知乎 |
| **网站** | 铁路12306、1688、Amazon、百度搜索、哔哩哔哩、Google Calendar、携程旅行、大众点评、豆瓣、抖音、GitHub、Instagram、京东、Gmail、Google Maps、美团、淘宝网、Telegram、百度贴吧、百度热搜、微博、搜狗微信、WhatsApp、小红书、小宇宙、QQ音乐、YouTube、知乎、BOSS直聘 |
| **通用做法**（技能） | 改 Poem 自己的设置、把内容整理成文字、处理 PDF 文档、查清一件事、消息与邮件、写技能 |
<!-- generated:knowledge:end -->

</details>

<details>
<summary>支持的模型服务商</summary>

<!-- generated:providers:start -->
<!-- 这一段由 ./gradlew updateReadme 生成，不要手改 -->
内置 DeepSeek、通义千问、Kimi、智谱、智谱 Coding Plan、硅基流动、火山方舟、MiniMax、阶跃星辰、腾讯混元、百度千帆、OpenRouter、Requesty、OpenCode Go、Anthropic、Gemini、OpenAI、xAI、Mistral、Groq、Ollama、LM Studio 等服务商预设；其他服务商选「自定义」，OpenAI 兼容、Anthropic、Gemini、OpenAI Responses 接口都能接。
<!-- generated:providers:end -->

也可以不填 Key：ChatGPT（Plus / Pro）、xAI / Grok、OpenRouter 账号登录。添加模型的步骤和各家登录的注意事项见[模型与登录](../models.md)。

</details>

## 能在哪些手机上用

| | 要求 |
|---|---|
| 聊天、上网、文件 | 安卓 11 及以上 |
| 操作手机 App | 安卓 12 及以上；**推荐安卓 14+**（后台屏有自己的焦点，不影响你在主屏打字） |
| Linux 沙箱 | arm64 设备 |

不确定手机是否兼容？运行设置 › 恢复与修复 › **兼容性自检**，再从关于 › 反馈问题复制诊断信息。Poem 问题反馈地址尚未配置。

## 隐私与安全

- 模型请求发送到已配置的服务商。账号登录、远程连接和同步使用已配置的 Happy Relay 服务；共享的数据取决于启用的功能。
- 本地密钥使用 Android Keystore 加密；共享前请检查已启用的同步与远程功能。Poem 发布源尚未配置。
- 自动操作第三方 App 和网站可能违反它们的用户协议，请自行判断。重要的事用询问模式，并检查结果。详见[免责声明](../disclaimer.md)。

<details>
<summary><b>常见问题</b></summary>

**无线调试自己关掉了？** 安卓在换 Wi-Fi、重启后会关掉它。Poem 会在你允许的前提下自己打开；连不上就回到「设置手机操作」重新配对。

**系统里找不到无线调试？** 有的手机系统去掉了这一项，可以用电脑经 USB 启动手机助手，见[设置指南](../setup-guide.md)。

**有的页面读不到、截不到？** 付款、输密码这类页面禁止截屏，Poem 会请你接管。

**能用自己电脑上跑的模型吗？** 可以，服务商选「自定义」，填局域网地址即可。

**更新从哪来？** Poem 仓库和发布源暂未配置，使用提供的 Poem APK 或本地构建；目前没有自动下载发布包的入口。

更多问答见[常见问题](../faq.md)。

</details>

## 社区与贡献

- **文档**：全部文档和阅读顺序见[文档目录](../README.md)
- **反馈问题**：从关于 › 反馈问题复制诊断信息，经约定渠道提供；公开联系方式和 Issue 地址暂未配置。
- **参与贡献**：给某个 App、网站补一份使用知识（纯文本，不用写代码），或者贡献代码，见[贡献指南](../../.github/CONTRIBUTING.zh-CN.md)

## 许可证

[Apache-2.0](../../LICENSE) · [NOTICE](../../NOTICE) · [第三方组件](../../licenses/THIRD_PARTY_NOTICES.md)
