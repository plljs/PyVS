# 电脑端 CLI / Skill：安装、升级和卸载

[English](computer-install.en.md) · [连接与任务命令](cli.md) · [MCP 配置](mcp.md)

从电脑使用 Poem 的总入口是[从电脑使用 Poem](computer.md)：在那里选好用 CLI + Skill 还是 MCP、经 USB 还是 Wi-Fi / VPN 连接。这一页只讲 CLI 和 Skill 怎么装、怎么升级和卸载；用 MCP 客户端的不用看本文，按 [MCP 指南](mcp.md)配置。

Agent 想走固定的最短路径：见 [Agent 快速路径](agent-quickstart.md)。

## 开始之前

- 让能执行命令、支持 Skill 的电脑 Agent 用 Poem：装 [Skill](#skill安装)，它自带 CLI 脚本，不必另装 CLI。
- 在终端或脚本里派任务：装 [CLI](#cli安装)，使用 `poem` 命令。

手机端先按[本地分发说明](source-distribution.md)安装 Poem 并打开一次，使用已有或同步的设置。操作手机 App 还需完成[设置指南](setup-guide.md)；安装电脑工具不会自动安装手机 APK。

下文命令均在选定的 Poem 源码根目录运行，发布源尚未配置。

## CLI：安装

需要 Python 3.10+ 和 pipx；ADB 连接还需 Android platform-tools。在源码根目录安装：

```bash
pipx install ./tools/poem
poem --version
```

pipx 里的包名是 `poem-phone-cli`，命令是 `poem`。CLI 有自己的版本号，和 APK 版本不同。已有仓库检出时，也可以在仓库根目录 `pipx install ./tools/poem`，或者不安装、直接运行 `python3 tools/poem/scripts/poem_cli.py`（Windows 用 `py -3`）。

## CLI：升级、回退和卸载

选择新版或旧版本地源码，再用 --force 重新安装：

```bash
pipx install --force ./tools/poem
```

切换源码版本使用上面的本地重装命令。卸载：

```bash
pipx uninstall poem-phone-cli
```

## Skill：安装

Skill 就是仓库里的 `tools/poem` 文件夹：`SKILL.md` 告诉 Agent 怎么用，`scripts/poem_cli.py` 是自带的 CLI，只依赖 Python 3.10+（ADB 连接另需 platform-tools）。

1. 准备并解压与手机 APK 对应的完整 Poem 源码。
2. 把其中**整个** `tools/poem` 文件夹复制到你的 Agent 的技能目录（位置见该 Agent 自己的说明）。结果应该是 `<技能目录>/poem/SKILL.md`，不要多嵌套一层 `poem`。
3. 检查自带脚本能运行：

   ```bash
   python3 <技能目录>/poem/scripts/poem_cli.py --version   # Windows 用 py -3 代替 python3
   ```

4. 重开 Agent 会话，确认它能看到名为 `poem` 的 Skill。

电脑上已有 `poem` 命令时，Skill 会优先用它；更新 Skill 不会更新全局 CLI，两者各自维护。

## Skill：升级、回退和卸载

- **升级或回退**：把旧的 `poem` 文件夹移到技能目录之外备份，再复制目标版本的整个 `tools/poem` 文件夹，不要在旧文件夹上合并复制。
- **卸载**：只删除技能目录里的 `poem` 文件夹。

改完都要重开 Agent 会话。

## 装好之后：连接检查

只装了 Skill 时，下面的 `poem` 换成 `python3 <技能目录>/poem/scripts/poem_cli.py`（Windows 用 `py -3`）。

经 USB 或已连接的无线 ADB：

```bash
poem devices --json
poem connect --device SERIAL --json
poem doctor --device SERIAL --json
```

直接经 Wi-Fi／私有网络（先在手机的 设置 › 连接电脑 里开启网络访问）：

```bash
poem --url http://PHONE:8765 --token-file /path/to/private-token-file doctor --json
```

**`connect` 和 `doctor` 成功不等于任务做成。** 它们只说明接口连得上、能读到设备状态；`doctor` 把模型配置记为 unverified，也不说明 Agent 已加载 Skill。要验证真实任务，用 `poem task run` 派一个简单任务，再用 `poem task wait` 看到 `done` 并核对结果，见[任务命令](cli.md#任务命令)。

| 现象 | 处理 |
| --- | --- |
| `incompatible_api` | 手机上的 APK 太旧，不带任务 API v1，更新 APK。 |
| `stale_connection` | 手机重启过，重新运行 `connect`。 |
| `device_selection` | 不止一台手机在线，用 `poem devices` 查到序列号后加 `--device SERIAL`。 |
| `connection_info` | 读不到 Poem 的连接信息（手机锁着、还没打开过 Poem 等）：解锁手机、打开一次 Poem 后再运行 `connect`。 |
| `adb` / `adb_unavailable` | 确认 adb 在 PATH 里、手机在 `adb devices` 里显示为 `device`，在手机上打开一次 Poem 后再运行 `connect`。 |
| Agent 看不到 Skill | 检查是否多嵌套了一层文件夹、`scripts/` 是否一起复制，然后重开会话。 |

卸载电脑端工具不会删除手机数据，也不会关闭手机上的电脑连接。要停止远程访问，在手机的 设置 › 连接电脑 里关闭对应开关。
