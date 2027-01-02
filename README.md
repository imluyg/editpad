<div align="center">

# Editpad

**轻量文本编辑器 · Rust + iced 自绘 · 大文件不卡 · 中文输入法可用**

**简体中文** | [English](README.en.md)

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE-APACHE)
![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-0078D6)
![Rust](https://img.shields.io/badge/rust-stable-DEA584?logo=rust)

<img src="docs/assets/screenshot-dark.png" width="820" alt="Editpad — 深色主题、Rust 语法着色、标签条与状态栏">

用 Rust 从零实现的窗口化记事本：多标签页、会话快照恢复、自绘虚拟化编辑器，
为大文件日志、中文输入与日常文本编辑场景打磨。

</div>

> 完整功能与快捷键见 [功能手册](docs/manual.md)；每个版本的变化见 [更新记录](CHANGELOG.md)。

## 亮点

- **大文件**——rope 存储、后台流式加载与视口虚拟化渲染，加载时界面仍可操作，超大日志不会因为整篇排版而卡死。
- **中文友好**——系统输入法内联组字，CJK 双宽列与真实字形布局对齐，光标、点击和选区不漂移。
- **尽量不丢工作**——置脏关窗默认不打断，快照按 write-ahead 落盘，运行中心跳备份未保存页；具体保护边界见下文。
- **能力可发现也能改键**——`Ctrl+E` 模糊搜索全部命令，`F4` 在命令面板内直接赋键，菜单、状态栏与设置共享同一套能力。
- **绿色分发**——单个 exe，配置与快照按程序所在路径隔离到 `%APPDATA%`，多份拷贝互不干扰。

## 快速开始

直接使用请从 [Releases](https://github.com/imluyg/editpad/releases) 下载 Windows 压缩包，解压后运行 `editpad.exe`。

从源码构建需要 Windows 10/11、Rust 工具链，以及 Windows 10 SDK（`crates/app/build.rs` 调 SDK 的 `rc.exe` 编译图标和版本资源）。

```powershell
cargo run --release          # 运行
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
./package.ps1                # 发布打包：build → stage → zip → SHA256
```

大文件验收样本不入库，可用 `powershell -ExecutionPolicy Bypass -File .\tools\gen-bench-log.ps1` 生成后再打开。完整说明见功能手册。

## 五分钟上手

- **打开与保存**：拖入文件或按 `Ctrl+O`；`Ctrl+S` 写回源文件，`Ctrl+Shift+S` 另存。“编辑后自动写盘”默认关闭，可在设置中开启。
- **查找、替换与跳转**：`Ctrl+F`、`Ctrl+H` 与 `F12` 分别覆盖当前页查找替换、在文件中查找；支持字面、整词与正则，跳转行接受 `行:列`。在文件中查找会遵循常用 `.gitignore` 规则，并可用包含/排除 glob 收窄范围。
- **命令面板**：按 `Ctrl+E` 搜任何命令；选中一行后按 `F4` 可立即给它绑定快捷键，不必绕到设置页。
- **顺手编辑**：多标签、列块、支持跨行同步编辑、软换行逐视觉行导航与完整键盘导航的多光标、行操作、文本转换、JSON 校验、Markdown 预览与文档统计都可在菜单或命令面板里找到。
- **找回工作**：标签右键可固定或恢复上次关闭的页面；异常退出后启动会提示恢复未保存工作区。
- **保存前版本历史**：显式保存覆盖已有文件前，旧版原始字节留在本机实例数据目录；可在「文件历史…」面板恢复（仅内存、可撤销）或另存只读副本。自动保存与独立窗口不记录。
- **按自己习惯调整**：主题可选浅色、深色或跟随系统，Windows 高对比度会采用系统配色，关闭系统动画时光标与滚动条保持常显；字体、缩进、自动保存、备份、快照与全部快捷键都在“设置”里，中英文界面可切换。`F1` 打开随包使用手册。

## 会话快照与安全边界

关闭窗口时默认不逐个询问是否保存，而是把未保存内容写入本机快照区，然后直接退出；下次启动会恢复上次界面。**快照不是保存**：它不改写源文件，确认内容已保存请按 `Ctrl+S`。`设置 → 会话与隐私` 可把关窗行为改为“每次询问”，也可关闭快照或恢复。

编辑期间每 10 秒检查一次置脏页并写入快照。16 MB 及以下的页面按整页更新；16–256 MB 的大页先按低频写整页 base（停止编辑约 30 秒后的下一拍，或持续编辑满 3 分钟后的下一拍，每拍至多一个大页），之后每个有正文变化的心跳拍只追加增量段，不再等 30 秒或 3 分钟；单次改动过大、累计段或段数超过上限、文档大幅缩小或写入失败重试时回退整页写。恢复按 base 与增量段重放，段缺失或损坏时保留有效前缀并在状态栏提示降级。恢复时超出内存护栏（默认 256 MB）的未保存页不再直接放弃，而是保留为待载入标签页：不占内存、不参与保存与自动保存；腾出空间后可点开载入，单页超限需明确确认，丢弃需二次确认，心跳与退出会继续保留其快照。超过 256 MB 的页面仍只在正常退出时写入。边界与回退条件见[设计决策 0002](docs/decisions/0002-snapshots-and-close.md)与功能手册；旧版 0.2.0 读新清单只认 base，升级后请不要再用旧版打开待裁决的恢复会话。快照是位于本机实例数据目录中的明文文件，请按自己的隐私要求决定是否启用。

通过文件参数打开文件（例如双击关联文件）时会优先打开指定文件，不自动替换旧会话；若旧快照里还有未保存内容，顶部会提供“追加恢复”入口，裁决前旧快照不会被心跳覆盖。

**文件历史不是快照，也不是保存**：默认开启，只在显式保存（保存、全部保存、另存为覆盖、在文件中全部替换）覆盖已有文件前记录旧版原始字节，写入实例数据目录的 `history\`；每文件最多 20 个版本、总量 256 MiB、单文件上限 64 MiB，超限按最旧淘汰。自动保存、新文件和独立窗口不记录，外部程序改动不跟踪。关闭开关只停止新增，已有历史要另行确认「清空全部历史」；恢复只在当前页内存中整体替换、可一步撤销且绝不立即写盘，只读副本是临时标签、不进会话快照也不自动保存，可另存为带走。

诊断日志保存在同一实例数据目录的 `logs\` 下，只记版本、平台和固定事件，不含正文、剪贴板或密钥；可在“设置 → 关于”复制诊断信息或打开日志目录，不会上传。

## 文档

- **[功能手册](docs/manual.md)**——完整功能、快捷键、文件处理与限制说明。
- **[更新记录](CHANGELOG.md)**——每个版本的用户可见变化。
- **[架构说明](docs/architecture.md)**——core/app 分层、编辑与渲染模型、异步任务和持久化。
- **[设计决策](docs/decisions/README.md)**——编码、快照、搜索等长期约束及取舍。
- **[无障碍现状](docs/accessibility.md)**——当前能力、已知缺口与推进方向。
- **[发布检查表](docs/release-checklist.md)**——版本、验证、打包与产物核对步骤。
- **[参与开发](CONTRIBUTING.md)**——提交规范、本地闸门、文档与设计约定。

## 参与开发

提交前请依次跑完四道闸门：

```powershell
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
$env:RUSTDOCFLAGS = "-D warnings"; cargo doc --locked --workspace --no-deps
```

测试夹具与临时文件不要提交；行为变化至少补一条回归用例，优先放在 core 层。写作、提交粒度和发布约定见 [CONTRIBUTING.md](CONTRIBUTING.md)。`HANDOFF.md`、按天工作日志与个人操作记录不入库。

## License

Licensed under `Apache-2.0`（见 [LICENSE-APACHE](LICENSE-APACHE)），与 Rust 生态惯例一致。

文档口径：中文 README 以本文为准；[README.en.md](README.en.md) 是发版时同步的摘要。
