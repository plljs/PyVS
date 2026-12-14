# ANSYS Agent Hub for WindowsPoem

这是一个集成安装到 WindowsPoem 的 CAE 规划与 ANSYS 插件。调用 `/cae [分析任务]` 后，初始化 Skill 会检查当前可用工具与已配置 MCP，再结合完整能力目录选择适合的 MCP 和 Skills，并规划执行顺序。无需输入 MCP 服务名称。WindowsPoem 当前对命令使用静态 `activateMcp` 列表，因此会先连接 Fluent、Workbench/Mechanical、AEDT 三个 MCP；路由规则决定后续只调用其中相关的一个或多个。

完整迁移包包含整个仓库源码与资料，包括所有 MCP 项目、完整 Skills 树及其脚本/引用/资源、models 示例与结果网格、assets、docs、Subagent、viewer、cfd_agent 和 PoemPlugin 构建源码。插件将 CAE 初始化规划 Skill、ANSYS 总控 Skill、ANSYS 专项 Skills 以及仓库中全部其他 CAE Skills 一并注册；初始化 Skill 会按当前问题检索匹配项。仅排除 `.git`、虚拟环境、依赖缓存、编译缓存和旧构建产物。首次启动时，uv 从网络下载并准备 Python 3.12 与三个已集成 MCP 的依赖；后续启动复用它们。无需预装系统 Python、Rust、uv、Node.js 或这些已集成 MCP 的 Python 包。

**仍然需要 ANSYS 产品本身及有效许可证。**插件不含 Workbench、Mechanical、Fluent、AEDT/HFSS/Maxwell 等商业软件或许可证。工具会自动探测常见 Windows ANSYS 安装路径和 `AWP_ROOT*` 环境变量；若公司自定义安装路径未被探测到，仍需提供对应产品的实际路径。ACT 实时桥接另有 Mechanical 中的一次性扩展安装要求，具体见下方。

## 构建 `.pvix`

仓库维护者重新打包时需要 Windows PowerShell、Rust/Cargo，以及 WindowsPoem 源码仓库：

```powershell
.PoemPlugin\build-pvix.ps1 -PoemRepo D:\poem\poemcomputer
```

默认产物写入 `PoemPlugin\dist\cae-agent-hub-0.2.7.pvix`。构建时将完整仓库源码和资源复制到插件包的 `hub/`，另外把当前 WindowsPoem 插件运行需要的 ANSYS 适配器、MCP 清单、uv 和 Skills 注册目录放在插件根目录。原始模型与结果网格会随包迁移；本地虚拟环境、node_modules、缓存和旧 `.pvix` 不会打包。

## 安装

```powershell
poem plugin install .\PoemPlugin\dist\cae-agent-hub-0.2.7.pvix
```

然后在 WindowsPoem 的“设置 → 插件”中启用 **CAE Agent Hub**。输入 `/cae [任务]` 后，先由初始化 Skill 检查当前工具和 MCP 连接器，再输出简短路由结论，按任务选择一个或多个 MCP 工具与 Skills。无需单独注册当前插件内的 MCP 或输入服务名。WindowsPoem 当前 manifest 的 `activateMcp` 是静态列表，因此本插件的三个 ANSYS 服务进程都会在命令激活时连接；路由会避免调用无关服务的工具，但不会按任务延迟启动或关闭未选服务。

如果计划需要其他 MCP，初始化 Skill 会重新检索 `ToolSearch`、`ListConnectors` 和 Skill 目录；运行期间出现新需求时也会重新路由。已配置且工具已暴露的连接器可以加入执行计划；宿主若提供连接动作，模型也会尝试按宿主流程连接。WindowsPoem 的 `ListConnectors` 只列当前允许范围内已配置的 MCP，不会搜索任意远程目录、安装或注册连接器。**插件 Skill 本身无法让一个从未配置、未暴露的 MCP 自动出现或启动。**遇到这种情况会指出缺失服务和宿主限制，不会伪称成功。`hub/MCP/` 中的源码本身不是可运行连接器。

示例：

```text
/cae 用 Mechanical 对这个悬臂梁做静力应力和挠度分析，载荷 100 N，单位采用 mm-N-MPa。先检查环境和输入文件，保留原模型并在新目录运行，求解后验证反力平衡。
```

插件先按物理领域和目标结果选择 Fluent、Workbench/Mechanical 或 AEDT，再选相应 Skill；单物理场默认只使用一个 MCP，只有明确的跨物理场传递/交叉校核才组合多个。比如“热分析”无法区分固体热应力、流体传热或 Icepak 电子散热时，会先询问。若“Mechanical”指外部现有 GUI 会话且候选会话不唯一，或 AEDT 操作需要挑选 PID/端口，仍会要求确认目标软件会话，以免控制错窗口。

## 还需要哪些软件？

| 项目 | 是否必须 | 用途与说明 |
|---|---|---|
| WindowsPoem 桌面端 | 必须 | 安装插件，托管 Skills/MCP 并调用模型。 |
| ANSYS 求解器产品 | 必须，按任务选择 | Fluent 任务需 ANSYS Fluent；结构分析需 ANSYS Mechanical（通常经 Workbench）；HFSS/Maxwell/Icepak 等需 Electronics Desktop 对应模块。**仅装其中一种时，对应工具可用；未安装的产品仍会报告不可用。** |
| Ansys 许可证 | 真实求解必需 | 需要该产品和所用功能对应的有效许可证；探测到 exe 并不证明许可证可用。 |
| 网络连接 | 首次使用必需 | 下载 Python 3.12 与锁定的 PyPI 依赖。下载后可复用本机缓存；断网的冷启动无法自动配环境。 |
| Mechanical ACT 扩展 | 按需 | Workbench MCP 的“当前已打开 Mechanical 实时桥接”需要安装随插件附带的 `install-mechanical-act.ps1` 并重启 Mechanical。Workbench journal、独立 Mechanical CLI 及不依赖现有 GUI 的流程不使用这个桥接扩展。安装命令：`powershell -ExecutionPolicy Bypass -File "<已安装插件目录>\install-mechanical-act.ps1" -AnsysRoot "C:\Program Files\ANSYS Inc\v261"`。 |
| PyFluent / PyMechanical / PyWorkbench / PyAEDT | 不需手动安装 | 首次 MCP 启动由插件按锁文件自动安装到隔离的插件环境。它们是 Python API 依赖，不能代替 ANSYS 求解器或许可证。 |
| 系统 Python、Rust、Node.js、独立 MCP 配置 | 不需要 | 插件包自带 uv；打包者才需要 Rust/Cargo 来重建 `.pvix`。 |

## 工具选择和安全边界

- **Fluent CFD：**检测 Fluent、批处理 journal、管理 PyFluent 实时会话。默认只启用批处理/桥接需要的工具；PyFluent 功能按锁定依赖提供。
- **Workbench/Mechanical：**运行 journal、管理 Workbench 工程/Mechanical 会话和结构工作流。如果 Mechanical 实时 ACT 桥接未装好，MCP 会说明限制；不会假装已经连接。
- **AEDT：**覆盖 HFSS、Maxwell、Icepak 等 Electronics Desktop。`/cae` 自动启动 MCP，但出于防误操作，AEDT 操作仍须明确 PID 或 gRPC 端口；智能体会先列出实际会话并在不唯一时问你选哪个，决不会挑“最近/前台”实例。
- **MCP 工具调用权限：**由 WindowsPoem 的 MCP 工具权限、工作区执行规则以及正常系统授权决定；插件声明本身不会绕过审批。

### 更新适配器

插件内 MCP 源码从本仓库构建时冻结到包内。如需源码变更生效，请重新运行构建脚本、提高插件 `version`，然后用 Poem 插件更新/重装新 PVIX；仅修改主仓库 `MCP/` 中的文件不会改变已安装插件副本。

## 设计与限制

- `.pvix` 内含真实 MCP 服务而非只有 Skills；启用插件不等于 Ansys 产品或许可证存在。
- Python 环境安装是懒加载的：用户首次显式 `/cae` 即开始，依赖下载安装失败会作为 MCP 启动错误显示。
- 根目录 [`LICENSE`](../LICENSE) 规定非商业用途限制；各独立许可组件继续适用其自身许可。uv 与延后下载的 Python 包适用其上游许可，见 [第三方声明](THIRD_PARTY_NOTICES.md)。

