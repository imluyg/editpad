# Markdown 规范语料生成器

这里保存离线生成 `crates/core/tests/fixtures/markdown/` 的脚本、固定版本与规范源文件。普通 `cargo test` **不运行**这里的 Node 脚本，也不需要 Node、网络或 npm；测试只读已提交的 JSON 语料。

## 固定版本

- CommonMark 0.31.2：`spec/commonmark-0.31.2.json`（官方 `spec.json`）。
- GFM：`spec/gfm-0.29.json`，由 2026-12-30 抓取的官方 GFM 规范页面提取；只采用扩展分节（表格、任务列表、删除线、自动链接字面量、禁止的原始 HTML），CommonMark 基线以 0.31.2 为准。
- 参考投影：`mdast-util-from-markdown` 2.1.0、`micromark-extension-gfm` 3.0.0、`mdast-util-gfm` 3.1.0、`mdast-util-definitions` 6.0.0。

生成物是“可呈现语义”的投影，不是 HTML 字符串：块类型与顺序、标题级别、列表序号/层级/任务、引用深度、表格形状与对齐、代码语言与正文、可见文本与样式集合、链接与图片目标。样式位按集合比较，空段丢弃并合并相邻同样式段。

## 如何重新生成

1. 在临时目录安装 `package.json` 里的依赖（不要把 `node_modules` 放进仓库）。
2. 设置 `EDITPAD_MARKDOWN_SPEC_DIR` 指向 `tools/markdown-conformance/spec`、`EDITPAD_MARKDOWN_OUT_DIR` 指向 `crates/core/tests/fixtures/markdown`，在装有依赖的目录运行 `generate.mjs` 的副本。
3. 运行 `cargo test -p editpad-core --test markdown_conformance -- --nocapture`；出现未登记差异时必须先判断是解析缺陷还是有意偏差。
4. `known-failures.json` 只登记已复现、尚待修的解析缺陷；有意偏差写进 `generate.mjs` 的 `INTENTIONAL` 和 JSON 的 `deviation`，并同步更新设计说明。

`gen-html-entities.py` 是另一次性的辅助脚本：用 Python 标准库 `html.entities.html5` 生成 `crates/core/src/markdown_entities.rs` 的完整 HTML5 具名实体表（2125 条；运行前把 `PYTHONIOENCODING` 设为 UTF-8，并只保留分号收尾名）。

## 许可

规范样例来自 CommonMark 与 GitHub Flavored Markdown 规范，均按 CC BY-SA 4.0 发布；来源、版本和署名见 `crates/core/tests/fixtures/markdown/NOTICE.md`。生成器代码本身属于本仓库，按 Apache-2.0 发布。
