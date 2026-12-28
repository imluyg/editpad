# 提交与协作约定

> 适用本仓库（个人项目，单线 `main`）。目标只有两条：**`git log` 一眼能读**、
> **每个提交能独立回滚**。约定从简，不引入形式化规范（无 `feat:`/`fix:` 前缀、
> 无语义化版本推导）——个人项目用不上它们的收益，只增加负担。

## 1. 提交信息

### 首行（主题）

- **≤ 50 字，一句话说清「改了什么」**；
- **不加编号前缀**：不写 `P#`、不写「第 N 轮」、不写 `feat:`/`fix:`；
- 不以句号结尾；不用「更新」「修一下」「杂项」这类零信息表述；
- 中文首行即可；若将来面向英文读者，首行改英文、正文保持中文。

### 正文（需要时）

空行之后，固定四段小标题，每段一到几句话。**首行只留结论，证据全部下沉到正文**
——历史上曾把整篇轮次日志塞进首行（最长 1163 字符），`git log --oneline` 与
仓库网页列表都读不了。

```
问题：用户能看到的现象（含复现条件）
原因：根因一句话 + 关键证据（哪个文件/哪个假设破了）
改法：动了哪几处、已知取舍或局限
验证：回归 N 条（说清测什么）+ 全量数字 + clippy 结果
```

**示例**

改前（首行 1163 字符，节选）：

```
字体一致性——方案 c 落地+UI 口径统一。调研结论(逐层核实 vendored 源码):iced 0.14 的
Font::MONOSPACE …
```

改后：

```
正文与 UI 统一钉到 CJK 等宽字体，列宽按实测字形校准

问题：等宽解析落到不含 CJK 的字体上，中文行宽与光标位置逐字漂移。
原因：Family::Monospace 的解析目标由系统默认决定，未覆盖 CJK 等宽候选。
改法：启动期按候选表把 Monospace 钉到首个已安装的 CJK 等宽字体；列宽改实测 advance。
验证：字体解析单测 + 像素级列宽对齐回归；全量测试全绿，clippy 零警告。
```

## 2. 粒度

一个提交 = **一个可独立回滚的变更**，判据是「能否用一句话说清」。

| 情形 | 做法 |
|---|---|
| 同一根因的跨文件同修（实现 + 测试 + 文档） | **合成一条**（拆开会让回滚半途而废） |
| 一轮里互不相干的几件事（如「浮层改版 + 行号裁字 + 输入法焦点」） | **分开提**（回滚其一不牵连其他） |
| 纯格式化 / 纯文档 / 依赖升级 | 各自独立一条，便于 `git blame` 跳过错噪提交 |
| 「先保存一下」的中间态 | 不要提；本地 `stash` 或补完再提 |

## 3. 提交前检查

```powershell
powershell -ExecutionPolicy Bypass -File tools\package-guard-selfcheck.ps1  # 打包来源守卫自测
& "$env:USERPROFILE\.cargo\bin\cargo.exe" test --locked --workspace     # 必须全绿
& "$env:USERPROFILE\.cargo\bin\cargo.exe" clippy --locked --workspace --all-targets -- -D warnings
& "$env:USERPROFILE\.cargo\bin\cargo.exe" fmt --all -- --check
$env:RUSTDOCFLAGS = "-D warnings"
& "$env:USERPROFILE\.cargo\bin\cargo.exe" doc --locked --workspace --no-deps
Remove-Item Env:RUSTDOCFLAGS
```

四道闸门与 CI 一致（`.github/workflows/ci.yml`）；`--locked` 防 `Cargo.lock`
与清单漂移，`package.ps1` 的发布构建同样是 `--locked`。

- 只暂存本提交相关的文件：**显式写路径 `git add <file>`，禁止 `git add -A`**
  （避免把 `dist/`、日志、临时探针一起带进来）；
- 回归测试至少一条，优先放 core 层。

## 4. 历史与改写

- **未推送**：随意 `commit --amend` / `rebase` / 改提交信息，改完自检
  `git diff <旧> <新>` 应为空（只改信息、不动内容）；
- **已推送**：不改写、不 force push；要更正就在后面补一条说明；
- **内部台账（HANDOFF，本地不入库）入账即冻结**：台账按提交哈希登记，一旦登记
  就当冻结，避免「改写完再回头同步台账」的往返。

## 5. 发布记录

- 版本号写在 `[workspace.package]`，发布时打 **`v<版本号>`** 标签；`package.ps1` 默认要求 HEAD 带精确标签且标签与版本一致。
- 打包前会检查被跟踪文件是否干净；`tmp/` 等未跟踪临时文件不阻止发布。已有同版本 zip / 校验文件默认拒绝覆盖，只有显式 `-Overwrite` 才可替换。
- 完整版本、验证、手工冒烟与产物核对步骤见 [docs/release-checklist.md](docs/release-checklist.md)。推送、打标签和创建 GitHub Release 仍需维护者明确确认。
- `dist/` 里 exe 与 zip 附 SHA256，与 tag 一起构成可追溯的发行记录；版本节点的表达放在 tag / release note，**不要塞进提交信息**。

## 6. 文案底线

对外可见的一切内容（README、代码注释、提交信息、设置文案、热键描述）使用中性
表述（如「同类编辑器」「主流编辑器」），**不点名其他软件、不引用其界面文案或
命名**。

### 文档地图

- [README.md](README.md)：仓库首页，只留定位、五分钟上手、安全边界和入口；英文摘要为 [README.en.md](README.en.md)。
- [docs/manual.md](docs/manual.md)：完整功能与快捷键参考；功能和限制变化时同步更新。
- [docs/architecture.md](docs/architecture.md) 与 [docs/decisions/](docs/decisions/README.md)：可独立理解的架构与长期取舍；改口径时新增决策，不只改代码注释。
- [docs/accessibility.md](docs/accessibility.md)：当前能力与缺口，不能在验收前写成已支持。
- [docs/release-checklist.md](docs/release-checklist.md) 与 [CHANGELOG.md](CHANGELOG.md)：发布步骤和用户可见变化。
- `HANDOFF.md`、按天日志、个人验收记录只留在本地，不入库，也不能成为公开文档唯一的依据。

### 语言口径

**中文为准**：`README.md` 是仓库首页和权威入口，中文完整功能参考是
`docs/manual.md`；`README.en.md`（英文）是摘要，只在**发版那一笔**同步一次。
首页保持短小，不再承载完整功能清单。这条不靠「自觉」：
`crates/app/src/tests/readmes.rs` 钉住两份 README 的结构齐步、长度上限与共同文档入口，
并钉住两边都不留改走前的老文件名（那是死链）；`docs/manual.md` 必须保留完整章节。
打包脚本 `package.ps1` 会拷两份 README、手册与工程入口文档；改名要同步改它。

界面文案不在此列：`key_table!` 编译期就要求每个 `Key` 中英两列同时给，英文界面
（`Lang::En`）照常可用。"以中文为主"改变的是**散文文档的维护优先级**，不是删翻译。

## 7. 同语义孪生：先合并再改

新增或修改能力时，如果已有**同语义的第二份实现**（rope/`Document` 版与 `&str`
版、流式与一次性、UI 路径与命令行路径…），**先合并成一份再改**。

这条不是审美，是实测账：2026-09-24 体检轮数过一遍，三对复制实现**每一对都
漂移出了口径差**——

| 孪生对 | 漂移出来的后果 |
|---|---|
| 两套整词过滤 | `Document` 版为每个命中物化整行再数全行字符，整词查找在大文件上退化成 O(命中 × 行长)；`&str` 版早已改成按行游标 |
| 两条装载判定 | 流式路径漏了 NUL 嗅探，把**无 BOM 的 UTF-16LE 中文**判成 UTF-8（而两处注释都写着「语义完全一致」） |
| 两条保存管线 | 页签 × 关闭走的分支绕开 `save()`，编码偏好、保存备份、心跳账目三项一起漏掉 |

三对如今都已收口：整词过滤并成了单一实现、页签关闭改走 `save()` 管线、流式
装载补齐了 NUL 嗅探并把两趟合成单趟。

合并优先落在**唯一实现**上（两个入口都调它，而不是互抄一份再各自微调）——此后
结构上就不可能再分叉。反例门槛：仅当两份实现的调用方约束真的不同（如一份必须
流式、一份可以全文驻留）才允许并存，且**必须在那份注释里写清差异是什么**；
「先复制一份比较快」不在此列。
