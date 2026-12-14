# Poem 本地构建与分发

Poem GitHub 仓库、发布源、公开问题反馈地址和联系方式暂未配置。使用当前完整源码或项目维护者提供的 Poem 安装包。

## Android 安装包

在 Windows 的项目根目录运行（工具链位于项目 environment 目录）：

```powershell
.\build.bat :app:assembleDebug
```

输出为 app/build/outputs/apk/debug/app-debug.apk，正式包名是 `jensen.poem`。调试构建仍需与已安装应用签名一致才能覆盖升级；不要为解决签名问题自动卸载应用。

独立开发验证使用以下命令，包名为 `jensen.poem.dev`，不覆盖正式应用：

```powershell
.\build.bat -PdevInstall :app:assembleDebug :app:assembleDebugAndroidTest
```

共享同一个输出位置，分发前必须核对本次构建的变体与包名。其他系统需要自行配置匹配的 JDK 和 Android SDK，再运行 `./gradlew :app:assembleDebug`。

## 电脑工具

在与手机 APK 对应的源码根目录安装 CLI：

```sh
pipx install ./tools/poem
poem --version
```

也可直接运行 `python3 tools/poem/scripts/poem_cli.py --version`（Windows 用 `py -3`）。支持 Skill 的 Agent 可复制整个 tools/poem 文件夹到自己的技能目录；已有版本先备份，避免重复嵌套。

## 登录与模型

保留 Poem 的 Happy 账号登录、远程连接和配置同步。优先使用已有、同步或导入的模型与 API 设置；仅在实际需要且尚无有效模型时手动配置，不要求初次启动重新设置 API。Poem 账号登录与模型服务商的 OAuth 授权是不同功能。

## 更新与反馈

发布源未配置时不下载更新，联系方式未配置时不显示旧作者二维码。关于 › 反馈问题仍可预览、复制和分享诊断信息。上游法律归属见 NOTICE，第三方组件地址按其许可证保留。
