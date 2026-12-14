# Computer Use 插件更新说明

## 1.3.1
- 传统应用的输入不再静默失败：`type` 发送后读回输入框的值，没变化时用 UI Automation `set_value` 写入并验证，仍失败则返回明确错误。
- 单个字符键和 `backspace` 被应用丢弃时，同样先用 UI Automation 在焦点输入框里应用并读回验证（隐藏桌面里也可用，不需要焦点），再考虑申请焦点。
- 无法读回验证的快捷键、方向键，结果明确标注“已发送但无法确认，请截图确认”。
- 管理员权限的应用：输入前检测目标进程是否提升权限，是则直接说明原因（Windows UIPI 会拦截），不再静默丢失。
- 新增“短暂占用焦点”：后台输入被丢弃且应用在真实桌面时，经客户端弹窗征得用户同意（按应用、本会话有效）后，只对这一次调用改用前台投递；用户拒绝、超时或客户端不支持弹窗都按拒绝处理。

## 1.3.0
- 浏览器（Chrome、Edge、Brave 等 Chromium 系）里的键盘和鼠标可用：插件自己启动的浏览器带上 DevTools 管道，`left_click`、`right_click`、`double_click`、`triple_click`、`mouse_move`、`left_click_drag`、`scroll`、`type`、`key` 都通过管道在浏览器内部投递，不经过系统输入队列，也不会抢占你的屏幕、光标或焦点。
- 安全边界：只允许 `Input.dispatchMouseEvent`、`Input.dispatchKeyEvent`、`Input.insertText` 等固定方法，不能执行页面脚本、导航或读取 Cookie；用匿名管道，不开 TCP 端口；只对插件自己启动、使用全新临时 profile 的浏览器启用。
- 文字输入支持中文等任意字符；组合键支持 Ctrl、Shift、Alt、Win 与字母、数字、方向键、F1-F12。
- 其他应用的输入路径不变。

## 1.2.9
- `open_application` 新增可选参数 `url`：浏览器（Chrome、Edge、Firefox、Brave 等）启动时直接打开该网页，无需输入文字或按组合键。仅接受 http/https，且始终排在所有浏览器参数之后。非浏览器应用传 `url` 会报错。
- 背景：Chromium 窗口在隔离桌面里不接受后台的键盘和点击输入，插件不会自动退回前台输入，因此用启动参数完成“打开某网页”。

## 1.2.8
- 授权记忆 30 分钟后过期，过期后再次请求会重新弹窗。
- 截图超过 24 小时自动删除（原来只按数量清理）。

## 1.2.7
- 截图由插件保存到 `${PLUGIN_DATA}/screenshots/`，结果的 `_meta["poemai/screenshotFiles"]` 给出路径，供客户端显示虚拟桌面画面。最多保留 300 张。

## 1.2.6
- 修复：授权记录是完整路径（如 `C:\Program Files\...\chrome.exe`）时，窗口应用名 `chrome` 匹配不上，导致截图提示 “No granted window is visible”。

## 1.2.5
- 浏览器默认申请 `full` 权限（原来是 `read`）。终端/IDE 仍为 `click`，交易类仍为 `read`。

## 1.2.4
- 不再回退到 PowerShell(Win32) 授权弹窗；应用内弹窗不可用时返回明确错误。设置了 `POEMAI_COMPUTER_USE_PERMISSION_COMMAND` 时仍使用该外部命令。
- `request_access` 的授权在同一插件进程内只询问一次；新增应用、更高权限或新增剪贴板/组合键开关时仍会询问。
