# 发布检查表

> 外部发布（打 tag、推送、创建 GitHub Release）必须获得明确确认。本清单描述准备与验证步骤，不授权自动发布。

## 1. 版本与记录

- [ ] `Cargo.toml` 的 `[workspace.package].version`、`Cargo.lock` 与新的 `CHANGELOG.md` 小节一致，版本为 `X.Y.Z`。
- [ ] README 的精简入口与 `docs/manual.md` 的功能、限制描述和代码一致。
- [ ] `docs/architecture.md`、`docs/decisions/`、`docs/accessibility.md` 仅包含可公开且仍成立的信息。
- [ ] 不把本地工作日志、私密路径或临时验证产物加入版本库。

## 2. 自动闸门

```powershell
powershell -ExecutionPolicy Bypass -File tools/package-guard-selfcheck.ps1
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
$env:RUSTDOCFLAGS = "-D warnings"; cargo doc --locked --workspace --no-deps
```

四道闸门与 CI 一致；任何一项失败都不打包。版本与打包守卫由自测脚本用临时仓库验证，不触碰本仓库 tag。

## 3. 打包与产物

- 确认待发布提交已获得批准并打上 `vX.Y.Z`；不匹配或工作树有被跟踪文件改动时，`package.ps1` 默认拒绝。
- 运行 `./package.ps1` 完成 `--locked` 发布构建、版本资源校验与打包；同名 zip / 校验文件默认拒绝覆盖，重跑须明确传 `-Overwrite`。
- 解压产物并运行一次：应包含单 exe、双语 README、手册、变更记录、许可证与离线可看的截图。
- 核对 zip 与 exe 的 SHA256 和 `dist/Editpad-X.Y.Z-sha256.txt` 一致；核对清单的版本、提交和标签。
- 不把 `-SkipCheck` 生成的 `[UNTAGGED]` 包当作正式发行版。

## 4. 手工冒烟（发布候选）

- [ ] 启动、新建、输入、保存、另存为、全部保存；关闭后从会话快照恢复。
- [ ] 打开 UTF-8、GBK、UTF-16LE/BE 各一份文件，不改编码保存并核对字节；显式改编码后核对提示与结果。
- [ ] 用真实中文输入法完成一次组字、撤销与提交，确认候选框位置与正文位置一致。
- [ ] 打开大日志：加载期间可移动/操作窗口，打开后滚动、查找和编辑；核对本次构建的性能记录。
- [ ] 在脏未命名页和命名页上模拟异常终止，重新启动并验证恢复；大文档记录首次 base、增量段、强制终止后的恢复结果（含是否降级）。
- [ ] 在外部编辑同一文件后尝试保存，应出现冲突提示，外部版本未被无提示覆盖。

## 5. 发布后

- Release 说明取自 `CHANGELOG.md` 当前小节，附校验文件内容与实际下载链接。
- 记录发布使用的提交、tag、产物哈希和手工检查结果；不预先写入未发布的数字。
- 发布包是历史记录，不原地改写；需要修复时发布新版本。
