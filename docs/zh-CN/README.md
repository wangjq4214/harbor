# Harbor 文档中心

[English](../README.md) | 简体中文

欢迎查阅 Harbor 文档。请根据你的使用方式选择对应入口：

## 终端应用用户

- [应用总览](app/README.md) — 核心能力介绍与阅读导航。
- [快速入门](app/getting-started.md) — 启动 Harbor、标签与分屏操作、复制粘贴与会话内搜索。
- [配置参考](app/configuration.md) — TOML 设置、字体、配色、Shell 启动项、命名配置与热重载规则。
- [命令与快捷键](app/commands.md) — 命令面板、默认快捷键一览与自定义绑定语法。
- [分屏工作区](app/panes.md) — 分屏切分、焦点切换、布局调整与 Shell 集成目录继承。
- [安装与发布](app/releases.md) — MSI 安装包与便携 ZIP 选择、版本升级与发布分级说明。
- [故障排查](app/troubleshooting.md) — 诊断包导出、日志文件位置与常见问题解决。

## Rust 库集成开发者

- [Widget 工具包](widget/README.md) — 声明式组件、Flex 布局、Signal 状态、输入路由与 `winit` 窗口宿主。
- [终端核心](terminal/README.md) — 无头 VT 解析引擎、屏幕模型、协议参考、兼容性与安全边界。

> `harbor-widget` 与 `harbor-terminal` 当前为预 1.0 工作区库。外部项目通过路径或 Git 引用时建议锁定具体提交版本。

## 内部开发与贡献者文档（英文）

- [开发者指南](../developer/README.md) — 内部系统架构、测试套件、性能分析、路线图、当前进度与[设计系统草案](../developer/design-system.md)。
