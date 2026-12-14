# Agent 快速路径

简体中文 | [English](agent-quickstart.en.md)

给电脑上的 AI Agent：按下面的固定步骤安装 Poem 并连接手机，不用自己权衡方案。完整说明见[安装](computer-install.md)和[CLI](cli.md)。

## 1. 使用本地 Poem 源码

发布源尚未配置。按[本地分发说明](source-distribution.md)构建或使用提供的 Poem APK，手机与电脑工具尽量使用相同源码版本。

## 2. 选 CLI 还是 Skill

- Agent 支持 Skill：把完整的 tools/poem 文件夹复制到 Agent 技能目录的 poem 子目录中。
- 否则在源码根目录运行 `pipx install ./tools/poem`。

## 3. 验证电脑工具

```sh
python3 tools/poem/scripts/poem_cli.py --version
```

Windows 用 `py -3`。复制了 Skill 时，运行其目录中的 scripts/poem_cli.py；未安装 CLI 时，下文的 poem 命令用该脚本代替。

## 4. 连接

按用户在手机上选的方式连接（设置 › 连接电脑）。Agent 看不到手机：用户没说用哪种时，问一次，不要猜。

1. USB：用已授权的 ADB。
   ```sh
   poem devices --json
   poem connect --device SERIAL --json
   ```
   不止一台在线时问用户用哪台，之后一直用这一台。
2. Wi-Fi / 私有 VPN：用用户给的 HTTP 地址和令牌文件路径（令牌只从文件读，不显示内容）：
   ```sh
   poem --url http://PHONE:8765 --token-file /path/to/token doctor --json
   ```

状态 `unauthorized`：让用户在手机上允许 USB 调试。`offline`：让用户重新插拔数据线。读不到连接信息（`connection_info`）：让用户解锁手机、打开一次 Poem，再运行 `connect`。

## 导出运行记录

任务卡住或结果不对时，把这一轮的脱敏记录拉下来（和手机「查看过程」同一份事件，默认不含截图），再对照 `task status`：

```sh
poem task export TASK_OR_RUN_ID --json
```

头里的 `task_id`、`conversation_id`、run_id 写明对应关系。`partial: true` 表示还在进行。未知编号是明确错误，不是一份空记录。

## 注意

- 不提交手机任务，不打印、不回贴令牌。
- `connect` / `doctor` 成功只说明连通，不代表任务能成功。