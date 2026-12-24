# Harbor 应用指南

[English](../../app/README.md) | 简体中文

Harbor 是一款以 Windows 为优先目标的 GPU 加速终端应用，具备常驻系统托盘的客户端-服务端架构、支持可折叠垂直标签组（支持组内工作目录继承、Edge 风格拖拽排序与悬停合并成组以及独立 `tab-groups.json` 持久化）、多标签独立分屏工作区、可自定义快捷键、TOML 配置热重载、Shell 集成工作流以及当前会话内搜索能力。

| 我希望…… | 请阅读 |
| --- | --- |
| 启动 Harbor、使用标签与分屏、复制粘贴或搜索终端输出 | [快速入门](getting-started.md) |
| 修改字体、配色、Shell 启动项、命名配置或热重载规则 | [配置参考](configuration.md) |
| 查询命令 ID、命令面板行为或默认快捷键 | [命令与快捷键](commands.md) |
| 通过命令行脚本管理标签组、标签页、窗格、输入与输出抓取 | [CLI 控制面](cli.md) |
| 切分、切换焦点、最大化或关闭独立窗格 | [分屏工作区](panes.md) |
| 导出诊断包、查看日志或排查启动与输入问题 | [故障排查](troubleshooting.md) |
| 选择 MSI 安装包或便携 ZIP、了解升级与本地打包方式 | [Windows 发布与升级](releases.md) |

## 当前范围与边界

- **Windows 优先：** Harbor 提供原生 Windows ConPTY 会话。原生 Unix PTY 生成尚未实现；在 Windows 会话内运行 WSL 或 SSH 需遵循[终端兼容性边界](../terminal/compatibility.md)。
- **显式启用的 Shell 集成：** 命令提示符跳转、命令输出复制以及分屏目录继承均基于标准 OSC 133 与本地 OSC 7 序列实现，不会自动向你的 Shell 配置文件注入脚本。
- **工程进度参考：** 详细的自动化覆盖与桌面验收进度见[开发进度（英文）](../../developer/progress.md)。

如需将 Harbor 的底层组件嵌入到其他 Rust 项目中，请参阅 [Widget 工具包指南](../widget/README.md) 与 [终端核心指南](../terminal/README.md)。
