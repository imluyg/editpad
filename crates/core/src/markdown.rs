//! Markdown 解析（预览面板的语法层，core 纯逻辑）。
//!
//! 手写解析器（构建环境无法引入 pulldown-cmark）。v1 只有「标题/段落/列表/
//! 引用/围栏代码/三种行内标记」，且行内标记是**开关式**（未闭合的 `**` 会一路
//! 染到行尾），预览里真实 .md 文件大面积走样。v2 覆盖：
//!
//! * 块级：`#`~`######` 标题（含 ATX 闭栏 `# 标题 #`）、`---`/`***`/`_ _ _`
//!   分隔线、段落（连续非空行合并）、无序 `- * +` 与有序 `1.`/`1)` 列表
//!   （序号按 GitHub 口径**逐项重号**、缩进层级、任务勾选框，并吃**续行**）、`>` 引用（连续行合并、`>>` 深度、
//!   **内部按块级再解析**：`> - 甲` 里是一个列表项，**懒续行**＝紧跟的正文行不写 `>` 也留在引用里）、
//!   ``` ``` ``` 与 `~~~` 围栏代码（记录 info 串的语言；闭栏长度 ≥ 开栏长度）、
//!   缩进代码块（空行后 ≥4 列或制表符）、整行 HTML 注释（隐去）、GFM 表格
//!   （含 `:---`/`:---:`/`---:` 对齐、`\|` 转义竖线算单元格里的字符）
//! * 行内：`**粗**`/`__粗__`、`*斜*`/`_斜_`、`` `代码` ``（任意反引号成串）、
//!   `~删除线~`/`~~删除线~~`、`[文字](目标)` 链接、`![替代文字](地址)` 图片、
//!   `<https://…>` 自动链接、**裸 URL**（`https://…` 与 `www.…`，GFM autolink literal）、
//!   `\` 转义标点
//! * 行内标记**要求闭合**：找不到闭栏时按字面量输出（与 CommonMark 一致），
//!   不再把后半行整条染色；配对时**跳过当不了闭栏的位置**继续往后找
//!   （`**粗 ** 与 后**` 配到最后那一对，与 CommonMark 同口径）；
//!   开栏与闭栏都按 CommonMark 的**贴边**（flanking）判据——紧跟全角标点的 `**` 开不了栏、
//!   词内的 `_` 不开样式。这批判据的期望值拿 GitHub `/markdown`（cmark-gfm）逐条对拍过，
//!   并拿本仓 40 行真实日志做过整语料差分（强调数 31 比 31）
//! * **编辑面**判据（预览不碰，由应用层落进文档）：[`list_enter_action`] 接住列表项回车、
//!   [`wrap_action`] 包／解行内标记（粗体／斜体／行内代码／删除线／链接一台机器）。
//!   两者的期望值同样拿 GitHub `/markdown` 对拍过——斜体取 `*…*` 而不是 `_…_`，
//!   因为词内的 `_` 开不了栏，中文句子里 `是_重点_的` 在 GitHub 上就是字面量。
//!
//! 明确不支持（保持字面量）：HTML 标签（`<br>` 除外）。

// ── 成本尺子（只在测试里存在）─────────────────────────────────────────────
// 盯的是**为答一个是非题而做的实解析**：块级判据（`starts_new_block`）会拿产出块的
// 那一份解析当布尔问，这类浪费不改变块表输出，因此**没有任何用例能红出来**。
// 本仓口径＝成本契约用计数盯，不用毫秒断言（忙机器假红、温热假绿，见
// `crates/app/src/md_preview.rs` 里 `MD_BUILD_COUNT` 的同族说明）。
#[cfg(test)]
thread_local! {
    /// 表格**单元格**被走行内解析的次数。判据（`is_table_start`）本不该解析内容。
    pub(crate) static MD_TABLE_CELL_PARSES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// 围栏代码块正文被逐行抄进 `Vec<String>` 的次数。未闭栏时这一份是整篇长度。
    pub(crate) static MD_FENCE_BODY_PUSHES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// 注脚标签被**逐条比对／过目**的次数。查表走哈希时它＝定义条数（每条过目一次）；
    /// 谁把查表退回逐条扫 `Vec`，它会立刻涨到「引用数 × 定义数」（现量：300 条脚注
    /// 那样是 18 万、600 条是 72 万）。
    pub(crate) static MD_NOTE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_cell_parse() {
    MD_TABLE_CELL_PARSES.with(|c| c.set(c.get() + 1));
}

#[cfg(test)]
fn note_fence_body() {
    MD_FENCE_BODY_PUSHES.with(|c| c.set(c.get() + 1));
}

#[cfg(test)]
fn note_scan() {
    MD_NOTE_SCANS.with(|c| c.set(c.get() + 1));
}

#[cfg(not(test))]
#[inline]
fn note_cell_parse() {}

#[cfg(not(test))]
#[inline]
fn note_fence_body() {}

#[cfg(not(test))]
#[inline]
fn note_scan() {}

/// 行内样式位标志。
pub const MD_BOLD: u8 = 1 << 0;
pub const MD_ITALIC: u8 = 1 << 1;
pub const MD_CODE: u8 = 1 << 2;
pub const MD_STRIKE: u8 = 1 << 3;
pub const MD_LINK: u8 = 1 << 4;
pub const MD_IMAGE: u8 = 1 << 5;
/// 脚注引用：`text` 先放标签，编号在块级收尾时统一换算成上标数字。
pub const MD_FOOTNOTE: u8 = 1 << 6;

/// 一段同样式文本。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MdSpan {
    pub text: String,
    /// [`MD_BOLD`] 等按位或
    pub style: u8,
    /// 仅 [`MD_LINK`]／[`MD_IMAGE`] 有值：链接目标原文
    pub link: Option<String>,
}

impl MdSpan {
    #[cfg(test)]
    fn plain(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            style: 0,
            link: None,
        }
    }
    pub fn is_bold(&self) -> bool {
        self.style & MD_BOLD != 0
    }
    pub fn is_italic(&self) -> bool {
        self.style & MD_ITALIC != 0
    }
    pub fn is_code(&self) -> bool {
        self.style & MD_CODE != 0
    }
    pub fn is_strike(&self) -> bool {
        self.style & MD_STRIKE != 0
    }
    pub fn is_link(&self) -> bool {
        self.style & MD_LINK != 0
    }
    pub fn is_image(&self) -> bool {
        self.style & MD_IMAGE != 0
    }
    pub fn is_footnote(&self) -> bool {
        self.style & MD_FOOTNOTE != 0
    }
}

/// 一条脚注：编号＋正文（正文已走行内解析）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MdFootnote {
    pub number: usize,
    pub spans: Vec<MdSpan>,
}

/// 表格列的水平对齐。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MdAlign {
    Left,
    Center,
    Right,
}

/// 块级元素。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MdBlock {
    Heading {
        level: usize,
        spans: Vec<MdSpan>,
    },
    Paragraph {
        spans: Vec<MdSpan>,
    },
    /// `lang` = 围栏 info 串首词（``` ```` ```rust → `Some("rust")`）。
    CodeBlock {
        lang: Option<String>,
        lines: Vec<String>,
    },
    /// `order` = 有序列表的序号（无序项为 `None`）；`indent` = 缩进层级
    /// （2 列或一个制表符为一层）；`task` = 任务勾选框状态（`Some(true)` 已勾）。
    ListItem {
        order: Option<usize>,
        indent: usize,
        task: Option<bool>,
        spans: Vec<MdSpan>,
        /// 任务项原始首行行号（顶层文档的 0 起逻辑行；非任务项为 None）。
        source_line: Option<usize>,
    },
    /// 引用块：`depth` ＝行首连续 `>` 的层数；`blocks` ＝**去栏之后**按同一份块级解析走出来的
    /// 内部块——`> - 甲` 里面是一个真的 ListItem，不是"- 甲"这两个字（改前整块只并成一行正文，
    /// 引用里的列表／标题／围栏都把记号原样画出来）。
    Quote {
        depth: usize,
        blocks: Vec<MdBlock>,
    },
    Table {
        align: Vec<MdAlign>,
        header: Vec<Vec<MdSpan>>,
        rows: Vec<Vec<Vec<MdSpan>>>,
    },
    Rule,
    /// 文末注脚区：整篇**最多一块**，永远排在最后（脚注定义行本身不出正文）。
    Footnotes {
        items: Vec<MdFootnote>,
    },
}

/// 文件头元数据块（front matter）**结尾栅栏之后那一行**的下标；不是 front matter 则 `None`。
///
/// 判据取各家渲染器的共同子集：起始栅栏必须**顶格**落在第一行，往后第一个配对的栅栏即收尾
/// （`---` 也接受 `...` 收尾，`+++` 只与 `+++` 配对）。等不到配对就整篇按普通 Markdown 走——
/// 以一个孤立 `---` 开头的文档里那是分隔线，不是元数据。
///
/// ⚠️ 「顶格」是字面意思：起始行一个前导空白都不许有。改前这里 `trim()` 过，于是
/// `"   ---\n第一段正文\n   ---\n第二段"` 这种**缩进的分隔线**被当成元数据开篇栅栏，
/// 把第一条规则连后面第一段正文一起隐去——而 front matter 的门槛本就是「整篇开头就是它」，
/// 缩进的 `---` 在 CommonMark 里是一条分隔线（`is_rule` 也按 trim 认它），不是元数据。
/// 收尾栅栏一侧**照旧容忍缩进**（这条文档只约束起始行，收紧它属于改判，不动）。
///
/// 这一区域在预览里整块隐去（不是降级成段落）：博客／静态站点生成的 `.md` 十有八九带它，
/// 留在那儿会把第一眼的好好一段变成 `title: xxx`；要看原文有左半正文页兜着。
fn front_matter_end(lines: &[&str]) -> Option<usize> {
    let opener = *lines.first()?;
    if opener != "---" && opener != "+++" {
        return None;
    }
    for (j, line) in lines.iter().enumerate().skip(1) {
        let closer = line.trim();
        if closer == opener || (opener == "---" && closer == "...") {
            return Some(j + 1);
        }
    }
    None
}

/// 解析整篇 Markdown。行尾兼容 `\r\n` / `\n` / 孤立 `\r` 与异体行界。
/// 开头若带 front matter（见 `front_matter_end`）则不渲染那一区域。
///
/// 三步：切行 ⇒ 收定义（引用式链接＋脚注，两者都要看整篇）⇒ `parse_lines` 走块级
/// ⇒ 收尾发脚注编号。引用块内部走的是**同一份** `parse_lines`，所以 `> - 甲` 里
/// 是一个真的列表项而不是"- 甲"这两个字。
pub fn parse_markdown(text: &str) -> Vec<MdBlock> {
    let lines = split_lines(text);
    // 引用式链接的定义先收一遍整篇：定义行可以写在用到它的那句**后面**（前向引用）
    let (defs, is_def) = collect_link_defs(&lines);
    let doc_begin = front_matter_end(&lines).unwrap_or(0);
    let orig: Vec<usize> = (0..lines.len()).collect();
    let mut blocks = parse_lines(lines.as_slice(), &orig, &defs, &is_def, doc_begin, None);
    renumber_ordered_lists(&mut blocks);
    assign_footnotes(&mut blocks, &defs);
    blocks
}

/// 引用懒续行是否在引用内仍有可续的开放块：段落、非空列表项，或末尾又落在
/// 这种开放内部块上的嵌套引用。标题、围栏、表格、分隔线、空列表项都不开放。
fn ends_open_paragraph(blocks: &[MdBlock]) -> bool {
    match blocks.last() {
        Some(MdBlock::Paragraph { .. }) => true,
        Some(MdBlock::ListItem { spans, .. }) => !spans.is_empty(),
        Some(MdBlock::Quote { blocks, .. }) => ends_open_paragraph(blocks),
        _ => false,
    }
}

/// 无 `>` 的懒续行在什么情况下**不属于**前面的引用段落：空白行，以及缩进
/// 0–3 格时能另起一块的记号（标题、围栏、分隔线、引用、列表项、HTML 注释）。
/// 缩进 ≥4 的行不会另起块，只作段落的懒续行（其内部的 `#`/`-`/围栏等记号是文字）；
/// 表格、链接/脚注定义行、setext 下划线在这里也都不算断点——强制续行会跳过这些判据。
fn breaks_lazy_quote(line: &str) -> bool {
    if indent_cols(line) >= 4 {
        return false;
    }
    let t = line.trim();
    looks_like_fence(line)
        || heading(t).is_some()
        || is_rule(t)
        || quote(line).is_some()
        || list_item(line).is_some()
        || is_comment_start(line)
}

/// 块级主循环。`doc_begin` ＝第一篇正文的起始行（front matter 之后），缩进代码那一支
/// 用它判断"上面没有正文行可依赖"。`forced_from` 是引用懒续行的起点：从该下标起
/// 的行已在引用层确认是段落文字，只能接到上一段/列表项里，不能再被 setext、
/// 表格、列表等块级记号重新切走。
fn parse_lines(
    lines: &[&str],
    orig: &[usize],
    defs: &LinkDefs,
    is_def: &[bool],
    doc_begin: usize,
    forced_from: Option<usize>,
) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let mut i = doc_begin;
    // 缩进代码能否在此行起头，由「上一块是什么」决定：空白之后、文件头，以及
    // 标题/分隔线/围栏/表格/HTML 注释这些非段落块之后允许；紧接段落、定义行、
    // 引用或列表项的缩进行各有归属（懒续行、段落、子项），不能吞成代码。
    let mut indented_ok = true;

    while i < lines.len() {
        let trimmed = lines[i].trim();

        if trimmed.is_empty() {
            i += 1;
            indented_ok = true;
            continue;
        }

        // 定义行不产生块：它的去处是查表，不是画在预览里
        if is_def[i] {
            i += 1;
            indented_ok = false;
            continue;
        }

        // 缩进代码排在围栏**之前**：4 格以上的 ``` 是代码内容，不是开栏（CommonMark 只允许 3 格）
        if let Some((block, next)) = indented_code(lines, i, indented_ok) {
            blocks.push(block);
            i = next;
            indented_ok = false;
            continue;
        }

        // HTML 注释整块隐去（与浏览器同一观感）
        if let Some(next) = html_comment(lines, i) {
            i = next;
            indented_ok = true;
            continue;
        }

        if let Some((block, next)) = fence(lines, i) {
            blocks.push(block);
            i = next;
            indented_ok = true;
            continue;
        }

        if let Some((level, content)) = heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                spans: inline_with(content, defs),
            });
            i += 1;
            indented_ok = true;
            continue;
        }

        if is_rule(trimmed) {
            blocks.push(MdBlock::Rule);
            i += 1;
            indented_ok = true;
            continue;
        }

        if let Some((block, next)) = table(lines, i, defs) {
            blocks.push(block);
            i = next;
            indented_ok = true;
            continue;
        }

        if let Some((depth, content)) = quote_content(lines[i]) {
            // 同深度的连续引用行收在一起**去栏**后交给同一份 parse_lines：引用里的列表、
            // 标题、代码围栏、表格都是真块。`>>` 的深度在这一格收成 depth，
            // 去栏去掉了所有 `>` ⇒ 内部不会再套出第二层 Quote。
            let mut inner: Vec<String> = vec![content];
            let mut inner_orig: Vec<usize> = vec![orig[i]];
            i += 1;
            while i < lines.len() {
                match quote_content(lines[i]) {
                    Some((same, next_content)) if same == depth => {
                        inner.push(next_content);
                        inner_orig.push(orig[i]);
                        i += 1;
                    }
                    _ => break,
                }
            }
            // 懒续行：紧跟在 `>` 行后面的普通正文行**仍属于这个引用**（GitHub 把它放进同一个
            // `<blockquote>`），但只在引用内最后一块仍是开放段落／列表项（或末尾落在开放
            // 内部的引用）时成立。标题、围栏、表格、分隔线后面没有开放段落可续，不能吞行。
            let inner_refs: Vec<&str> = inner.iter().map(String::as_str).collect();
            // 引用内部的定义已经由全篇预扫并入 defs；这里用同一遍扫描拿到“哪些行
            // 是定义行”，渲染时把它们隐去，避免把 [x]: /url 当正文画出来。
            let (_, mut inner_is_def) = collect_link_defs(&inner_refs);
            let mut quote_blocks =
                parse_lines(&inner_refs, &inner_orig, defs, &inner_is_def, 0, None);
            // 引用内的末尾空行（例如单独一行 >）会关掉开放段落；后面不带 > 的正文
            // 不能借懒续行重新钻回引用里。
            let trailing_blank = inner.last().is_some_and(|line| line.trim().is_empty());
            let open = !trailing_blank && ends_open_paragraph(&quote_blocks);
            if open {
                let forced_start = inner.len();
                let mut consumed_lazy = false;
                loop {
                    let mut lazy_here = false;
                    while i < lines.len() {
                        if lines[i].trim().is_empty() || breaks_lazy_quote(lines[i]) {
                            break;
                        }
                        // 只剥行首空白，行尾留给硬换行判据。
                        inner.push(lines[i].trim_start().to_owned());
                        inner_orig.push(orig[i]);
                        inner_is_def.push(false);
                        i += 1;
                        consumed_lazy = true;
                        lazy_here = true;
                    }
                    // 懒续行之后若又回到同一个引用栏，它仍在同一个引用里，并接续
                    // 刚才的开放段落（引用行、无栏行、引用行可以同属一段）。
                    // 只有真的吃过无栏续行才跨回去；开头的连续引用栏早先已收集。
                    if lazy_here && i < lines.len() {
                        if let Some((same, next_content)) = quote_content(lines[i]) {
                            if same == depth && !next_content.trim().is_empty() {
                                inner.push(next_content);
                                inner_orig.push(orig[i]);
                                inner_is_def.push(false);
                                i += 1;
                                continue;
                            }
                        }
                    }
                    break;
                }
                if consumed_lazy {
                    let inner_refs: Vec<&str> = inner.iter().map(String::as_str).collect();
                    // 这些无栏行已确认是段落文字：重解析时强制它们接在上一段或列表项后，
                    // 不再按 setext 下划线、表格、缩进或列表记号切块；行内语法仍能跨行配对。
                    quote_blocks = parse_lines(
                        &inner_refs,
                        &inner_orig,
                        defs,
                        &inner_is_def,
                        0,
                        Some(forced_start),
                    );
                }
            }
            blocks.push(MdBlock::Quote {
                depth,
                blocks: quote_blocks,
            });
            // 引用以非开放块收尾时，后面紧跟的缩进行才能起缩进代码块。
            indented_ok = !open;
            continue;
        }

        if let Some(item) = list_item(lines[i]) {
            // 首行为空（标记后没有正文）时，续行只需缩进到标记宽度 + 1 列；
            // 标记后的多余空格不是该空项要求的正文列（CommonMark 的 W+1 规则）。
            let marker_cols = lines[i]
                .trim_start()
                .chars()
                .take_while(|c| !matches!(c, ' ' | '\t'))
                .count();
            let empty_item_col = indent_cols(lines[i]) + marker_cols + 1;
            // 一个列表项可能占好几行：正文写完直接回车换行（缩进够 or CommonMark 的
            // lazy continuation 不缩进），或空一行再接第二段。改前这些续行统统掉回
            // 段落分支——项目符号后面接的话被顶到列表外面另起一段，列表看着断了。
            // 项首行行尾的空白是硬换行标记（见 `line_break_kind`），不是正文——与段落
            // 分支同一口径，先摘掉再拼接
            let mut body = String::from(item.content);
            let mut prev_raw = lines[i];
            let mut blanks = 0usize;
            let mut k = i + 1;
            // 项因「空行后下一行不缩进」而结束时，下一行回到顶层；若它是 4 格/Tab
            // 缩进的正文（空项之后常见，如 `-\n\n    foo`），该按顶层缩进代码走。
            let mut code_after_gap = false;
            while k < lines.len() {
                let raw = lines[k];
                let t = raw.trim();
                if t.is_empty() {
                    blanks += 1;
                    k += 1;
                    continue;
                }
                // 另起一块的开头（标题/围栏/分隔线/表格/引用/下一个列表项/定义行）不吃；
                // 空过行之后只有缩进够到正文列的那一行还归本项。引用层已确认的懒续行
                // 必须归本项，不能再被列表标记等拆走。
                let forced = forced_from.is_some_and(|from| k >= from);
                // 首行为空的列表项（`-`、`1.` 或只剩任务框）没有可懒续的段落：第一行
                // 正文必须缩进到正文列，且空行之后项即结束（CommonMark：列表项至多以
                // 一个空行开头）；已有正文的项空白行前可懒续、空白行后要缩进够。
                let continues = if body.is_empty() {
                    blanks == 0 && indent_cols(raw) >= empty_item_col
                } else {
                    blanks == 0 || indent_cols(raw) >= item.content_col
                };
                let new_block = starts_new_block(lines, k, is_def);
                let belongs = forced || (!new_block && continues);
                if !belongs {
                    code_after_gap = blanks > 0 && !new_block;
                    break;
                }
                if !body.is_empty() {
                    if blanks > 0 {
                        // 空过行＝另起一段：用 `\n` 断在项内，比并成一行更像原来的写法
                        let keep = body.trim_end_matches([' ', '\t']).len();
                        body.truncate(keep);
                        body.push('\n');
                    } else {
                        body.push(line_break_kind(prev_raw));
                    }
                }
                // 只摘行首空白（缩进）；行尾空白留给行内解析——普通正文会摘掉它，
                // 行内代码段要原样保留。
                body.push_str(raw.trim_start());
                blanks = 0;
                prev_raw = raw;
                k += 1;
            }
            let body = body.trim_end();
            blocks.push(MdBlock::ListItem {
                order: item.order,
                indent: item.indent,
                task: item.task,
                spans: inline_with(body, defs),
                source_line: item.task.map(|_| orig[i]),
            });
            i = k;
            indented_ok = code_after_gap;
            continue;
        }

        // 行尾空白/反斜杠交给行内解析（普通正文摘掉标记、行内代码段原样保留），
        // 这里只摘行首空白；段落末尾的空白最后统一 trim_end（旧实现逐行 trim）。
        let mut paragraph = String::from(lines[i].trim_start());
        let mut prev_raw = lines[i];
        i += 1;
        let mut setext: Option<usize> = None;
        while i < lines.len() {
            let forced = forced_from.is_some_and(|from| i >= from);
            let next = lines[i].trim();
            if !forced {
                if next.is_empty() {
                    break;
                }
                // 缩进 ≥4 的行不能另起块：CommonMark 里缩进代码与缩进行里的标题/列表/
                // 引用/分隔线/表格记号都只是段落的懒续行（`foo\n    # h` 是一段两行，
                // 不是段落＋标题）；缩进的 setext 下划线同样不成立。制表符按 4 列算。
                if indent_cols(lines[i]) < 4 {
                    // 下划线优先于分隔线：`正文\n---` 是二级标题，不是「段落＋横线」
                    if let Some(level) = setext_level(next) {
                        if !paragraph.contains(HARD_BREAK) {
                            setext = Some(level);
                            i += 1;
                            break;
                        }
                    }
                    if interrupts_paragraph(lines, i, is_def) {
                        break;
                    }
                }
            }
            paragraph.push(line_break_kind(prev_raw));
            paragraph.push_str(lines[i].trim_start());
            prev_raw = lines[i];
            i += 1;
        }
        let paragraph = paragraph.trim_end();
        let spans = inline_with(paragraph, defs);
        blocks.push(match setext {
            Some(level) => MdBlock::Heading { level, spans },
            None => MdBlock::Paragraph { spans },
        });
        // setext 标题允许紧跟缩进代码；普通段落的缩进行是懒续行。
        indented_ok = setext.is_some();
    }
    blocks
}

/// 有序项**重号**。口径拿 GitHub `/markdown` 现量对拍过：`5. 五 / 7. 七 / 空行 / 9. 九 / 2. 二`
/// 在 GitHub 是**一个** `<ol start="5">`（浏览器渲染 5,6,7,8），也就是——除了第一项写下的号，
/// 后面的号一律不采信、逐项 +1，**空行也不另起一个列表**。改前我们原样回声，
/// 于是预览里会冒出「1. 1. 9.」这种作者改完条目忘了改号的数字。
///
/// 层与层各起各的号；中间插入一个**同层**无序项 ⇒ 那一层及更深层的连续号断掉
/// （GitHub 也是两个列表）；而**带缩进**的无序项只是上一层的子列表，外层号照旧续
/// （P470）；回到上一层时接着那层已发到的号继续走。
fn renumber_ordered_lists(blocks: &mut [MdBlock]) {
    // (缩进层, 下一个该发的号)
    let mut levels: Vec<(usize, usize)> = Vec::new();
    for block in blocks.iter_mut() {
        match block {
            MdBlock::ListItem {
                order: Some(n),
                indent,
                ..
            } => {
                levels.retain(|(d, _)| *d <= *indent);
                let next = match levels.iter_mut().find(|(d, _)| *d == *indent) {
                    Some((_, next)) => {
                        let v = *next;
                        *next = v + 1;
                        v
                    }
                    None => {
                        levels.push((*indent, *n + 1));
                        *n
                    }
                };
                *n = next;
            }
            // 无序项：**只断它自己那一层及更深层**（P470）。带缩进的无序项是上一层有序项的
            // 子列表，GitHub 因此照样续外层的号；同层（`indent == 0`）那一形等价于全清，
            // 就是既有的"另起一个列表"行为。别的块（段落／标题／引用）仍断整条号链——
            // 那是多年既有口径，本笔没动。
            MdBlock::ListItem {
                order: None,
                indent,
                ..
            } => levels.retain(|(d, _)| *d < *indent),
            MdBlock::Quote { blocks: inner, .. } => {
                renumber_ordered_lists(inner);
                levels.clear();
            }
            _ => levels.clear(),
        }
    }
}

/// 数字 → 上标字符（`¹²³…`）：预览没有「上标」这种排版属性，用 Unicode 上标数字既不用
/// 多带一份状态，也不会把行距拉开。认不到的字符原样留着。
/// 渲染层注脚区的行首编号共用这一份（正文标记与注脚行的字形必须同一个来源）。
pub fn superscript_digits(n: usize) -> String {
    n.to_string()
        .chars()
        .map(|d| match d {
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            other => other,
        })
        .collect()
}

/// 逐块过一遍**所有**行内段（脚注收尾要按全篇顺序看，一处漏了就少一个编号）。
fn each_span_list(blocks: &mut [MdBlock], f: &mut impl FnMut(&mut Vec<MdSpan>)) {
    for block in blocks.iter_mut() {
        match block {
            MdBlock::Heading { spans, .. } | MdBlock::Paragraph { spans } => f(spans),
            // 引用块内部也是块：脚注编号要一起走进去
            MdBlock::Quote { blocks, .. } => each_span_list(blocks, f),
            MdBlock::ListItem { spans, .. } => f(spans),
            MdBlock::Table { header, rows, .. } => {
                for cell in header.iter_mut().chain(rows.iter_mut().flatten()) {
                    f(cell);
                }
            }
            MdBlock::Footnotes { items } => {
                for item in items.iter_mut() {
                    f(&mut item.spans);
                }
            }
            // 代码块与分隔线里没有行内标记
            MdBlock::CodeBlock { .. } | MdBlock::Rule => {}
        }
    }
}

/// 把一趟行内段里的脚注标记发成上标编号（首引顺序）。
///
/// 单独成函数是因为**同一趟要对两处跑**：正文块（`each_span_list`）与注脚区的定义正文
/// （P471——注脚区是在 `assign_footnotes` 末尾才挂上去的，第一趟走不到定义正文，
/// 于是定义里的嵌套引用 `[^b]` 留着标签原文、样式却是脚注标记＝读起来"见b"）。
/// 新出现的标签按遇到次序追加 ⇒ 两趟共用一份 `order`，同标签同编号。
fn number_footnote_refs(
    spans: &mut [MdSpan],
    order: &mut Vec<String>,
    order_at: &mut std::collections::HashMap<String, usize>,
) {
    for span in spans.iter_mut() {
        if span.style & MD_FOOTNOTE == 0 {
            continue;
        }
        let label = normalize_label(&span.text);
        let idx = match order_at.get(&label) {
            Some(idx) => *idx,
            None => {
                order.push(label.clone());
                order_at.insert(label, order.len() - 1);
                order.len() - 1
            }
        };
        span.text = superscript_digits(idx + 1);
    }
}

/// 脚注收尾：①按**首次引用**的出现顺序发号，把正文里那截标签换成上标数字；②注脚区挂在
/// 最后一块——被引用的按编号排，**从没被引用的定义也排在后面**（用户写下的正文不该消失）。
/// 一张定义表都没有 ⇒ 不产生块。
fn assign_footnotes(blocks: &mut Vec<MdBlock>, defs: &LinkDefs) {
    if defs.notes.is_empty() {
        return;
    }
    let mut order: Vec<String> = Vec::new();
    let mut order_at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    each_span_list(blocks, &mut |spans: &mut Vec<MdSpan>| {
        number_footnote_refs(spans, &mut order, &mut order_at);
    });
    let mut items: Vec<MdFootnote> = Vec::new();
    let mut emitted = vec![false; defs.notes.len()];
    for label in order.iter() {
        if let Some(at) = defs.note_index(label) {
            emitted[at] = true;
            items.push(MdFootnote {
                number: items.len() + 1,
                spans: inline_with(&defs.notes[at].1, defs),
            });
        }
    }
    // 从没被引用的定义也排在末尾（用户写下的正文不该因为忘了引用就消失）。
    // `note_scan` 这把尺子如今只挂在这一趟上：定义表**过一次**，每条记一笔。
    // 改前查表那两处（`has_note` 与首次引用顺序）各自都要逐条比字符串，
    // 现量＝300 条脚注 18 万次比对、600 条 72 万次（文档翻倍工作量四倍）。
    for (at, (_, body)) in defs.notes.iter().enumerate() {
        note_scan();
        if !emitted[at] {
            items.push(MdFootnote {
                number: items.len() + 1,
                spans: inline_with(body, defs),
            });
        }
    }
    // P471 第二趟：定义正文里再引的脚注也要发号。放在这里（而不是塞进上面那一趟）是因为
    // 注脚区此刻还没挂上；条目的**显示序号**已按正文首引顺序定完，这一趟只补上标编号、
    // 不改条目次序，也不回头再过正文（已过号的标记不能再当标签查一遍）。
    for item in items.iter_mut() {
        number_footnote_refs(&mut item.spans, &mut order, &mut order_at);
    }
    if !items.is_empty() {
        blocks.push(MdBlock::Footnotes { items });
    }
}

/// 切行：判据与 [`crate::document::split_lines_keep_ending`] **同一份**（读侧按全集，定案
/// R-11「读按全集」），差别只是这里丢掉行尾。
///
/// 文本以行界收尾时多补一个空末段——那是编辑器的行模型里真实存在的幻影行
/// （`empty_input_yields_no_blocks` 与预览行数都依赖这一格）。
fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = crate::document::split_lines_keep_ending(text)
        .iter()
        .map(|seg| crate::document::trim_line_breaks(seg))
        .collect();
    if text
        .chars()
        .next_back()
        .is_some_and(crate::search::is_line_break)
    {
        lines.push("");
    }
    lines
}

/// 行尾的两种内部哨兵：源文本里的行界在 `split_lines` 时已被切掉，而段落需要既保留
/// “源里是换行、行尾还有空白/反斜杠”这一事实，又让行内解析器分得清换行与空格——
/// CommonMark 的尖括号目标不许含换行、裸目标遇换行即止，行内代码段则要把行尾原样
/// 保留并把换行换成空格。U+000B（软换行）与 U+000C（硬换行）都属于
/// `search::LINE_BREAK_CHARS`，单个源行里不可能出现，拿它们当哨兵不会和用户正文
/// 冲突；普通正文在行内解析时按规则换回空格/`\n`，代码段里都换成空格。
const SOFT_BREAK: char = '\u{000B}';
const HARD_BREAK: char = '\u{000C}';

/// 段落里两行正文之间的分隔：CommonMark 的两种硬换行写法（行尾 **≥2 个空格**，或行尾
/// 一个**落单的 `\`**）返回 [`HARD_BREAK`]，其余返回 [`SOFT_BREAK`]。
/// 落单＝行尾反斜杠的个数是奇数——`foo\\` 里第二个 `\` 被第一个转义掉，那仍是软换行。
/// 只返回哨兵、不在这里摘行尾：行尾空白和反斜杠要留给行内解析，因为它得区分
/// 普通正文（摘掉标记）与行内代码段（原样保留成内容）。
fn line_break_kind(line: &str) -> char {
    if line.ends_with('\\') {
        let run = line.chars().rev().take_while(|&c| c == '\\').count();
        return if run % 2 == 1 { HARD_BREAK } else { SOFT_BREAK };
    }
    if line.ends_with("  ") {
        return HARD_BREAK;
    }
    SOFT_BREAK
}

/// 段落下划线式的标题（setext）：整行都是 `=` ⇒ 一级，整行都是 `-` ⇒ 二级。
///
/// 只在**正在攒的那段正文没被硬换行打断**时才成立（CommonMark 明确排除含硬换行的
/// setext 标题），也只在上面真有一段正文时才查——空行之后的 `---` 仍是分隔线。
fn setext_level(line: &str) -> Option<usize> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    if t.chars().all(|c| c == '=') {
        Some(1)
    } else if t.chars().all(|c| c == '-') {
        Some(2)
    } else {
        None
    }
}

/// `# 标题` → Some((级别, 内容))；# 后必须有空格或就是整行。
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|&c| c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    if rest.is_empty() {
        return Some((level, ""));
    }
    let first = rest.chars().next()?;
    if first != ' ' && first != '\t' {
        return None;
    }
    Some((level, strip_closing_hashes(rest.trim())))
}

/// ATX 闭栏：只有「空格之后的末尾 `#` 串」才算闭栏（`# C#` 的 `#` 是正文）。
fn strip_closing_hashes(content: &str) -> &str {
    let trimmed = content.trim_end();
    if !trimmed.ends_with('#') {
        return trimmed;
    }
    let hashes = trimmed.chars().rev().take_while(|&c| c == '#').count();
    // `#` 恒为一字节，按字节切安全
    let before = &trimmed[..trimmed.len() - hashes];
    if before.is_empty() || before.ends_with(' ') || before.ends_with('\t') {
        before.trim_end()
    } else {
        trimmed
    }
}

/// 分隔线：去掉空白后全部字符同种且属于 `{-, *, _}`、至少 3 个。
fn is_rule(line: &str) -> bool {
    let mut chars = line.trim().chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1usize;
    for c in chars {
        if c != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

/// 引用行：`>` 串 → Some((深度, 内容))。
///
/// ⚠️ 每道栏之后只省**一个**可选空白（CommonMark 的 LB 口径），余下的空白是
/// **内容自己的缩进**：`> - 甲` 与 `>   - 乙` 里后者是父项下的子列表，
/// `>     代码` 那四格是缩进代码。改前这里 `trim_start_matches([' ', '\t'])` 把
/// 缩进一起抹平，引用栏内的子列表在预览里全部贴平父项（现量 `indent` 两档同 0），
/// 用户多敲的那几格空格一个字都不体现。栏后**不带**空白（`>甲`／`>- 甲`）照旧认。
pub(crate) fn quote(line: &str) -> Option<(usize, &str)> {
    // 行首缩进只认 ASCII 空格/Tab（CommonMark 口径），与 list_item 及编辑面
    // quote_list_enter_action 的 head_len 同一份判据。trim_start() 还会吃掉
    // 全角空格、NBSP、NEL 等 Unicode 空白，解析器认引用而编辑面按字节步进
    // 就会切在字符中间 panic。
    let mut rest = line.trim_start_matches([' ', '\t']);
    let mut depth = 0usize;
    while let Some(after) = rest.strip_prefix('>') {
        depth += 1;
        rest = after.strip_prefix([' ', '\t']).unwrap_or(after);
    }
    if depth == 0 {
        return None;
    }
    Some((depth, rest))
}

/// 与 quote 同一份栏深度判据，但把栏后空白里的 Tab 按原始列宽的制表位展开，
/// 并把“一个可选空白”只吃掉一列。这样引用里的缩进代码不会在去栏时凭空少两列。
fn quote_content(line: &str) -> Option<(usize, String)> {
    let mut col = 0usize;
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        match c {
            ' ' => {
                col += 1;
                rest = &rest[1..];
            }
            '\t' => {
                col += 4 - (col % 4);
                rest = &rest[1..];
            }
            _ => break,
        }
    }
    let mut depth = 0usize;
    let mut carried_spaces = 0usize;
    while let Some(after) = rest.strip_prefix('>') {
        depth += 1;
        col += 1;
        rest = after;
        match rest.chars().next() {
            Some(' ') => {
                col += 1;
                rest = &rest[1..];
            }
            Some('\t') => {
                let width = 4 - (col % 4);
                col += width;
                carried_spaces += width.saturating_sub(1);
                rest = &rest[1..];
                // 这个 Tab 还剩内容列，后面的 > 是正文，不是下一道栏。
                if carried_spaces > 0 {
                    break;
                }
            }
            // 栏后没有空白时下一道栏可以紧跟着；其余字符表示栏内容开始。
            Some('>') => {}
            _ => break,
        }
    }
    if depth == 0 {
        return None;
    }
    // 内容自己的前导空白也要按原列宽展开（只展开空白，不碰正文里的 Tab）。
    let mut leading = 0usize;
    while let Some(c) = rest.chars().next() {
        match c {
            ' ' => {
                leading += 1;
                col += 1;
                rest = &rest[1..];
            }
            '\t' => {
                let width = 4 - (col % 4);
                leading += width;
                col += width;
                rest = &rest[1..];
            }
            _ => break,
        }
    }
    let mut content = " ".repeat(carried_spaces + leading);
    content.push_str(rest);
    Some((depth, content))
}

/// 列表项（收**原始行**：缩进层级只看行首空白）。
pub(crate) struct MdListItem<'a> {
    pub(crate) order: Option<usize>,
    pub(crate) indent: usize,
    pub(crate) task: Option<bool>,
    pub(crate) content: &'a str,
    /// 正文起始**列**（行首缩进 + 标记宽度 + 标记后的空白）：续行的归属判据用它。
    content_col: usize,
}

/// 行首空白的列宽（制表符按 4 列，与 [`list_item`] 的缩进层级同一口径）。
fn indent_cols(raw: &str) -> usize {
    let mut cols = 0usize;
    for c in raw.chars() {
        match c {
            ' ' => cols += 1,
            '\t' => cols += 4,
            _ => break,
        }
    }
    cols
}

pub(crate) fn list_item(raw: &str) -> Option<MdListItem<'_>> {
    let mut cols = 0usize;
    let mut idx = 0usize;
    for c in raw.chars() {
        match c {
            ' ' => cols += 1,
            '\t' => cols += 4,
            _ => break,
        }
        idx += c.len_utf8();
    }
    let rest = &raw[idx..];
    // 标记本身的列宽（无序 1 列；有序＝数字位数 + `.`/`)`），续行归属判据要用
    let (order, after, marker_cols) = if let Some(after) = rest.strip_prefix(['-', '*', '+']) {
        (None, after, 1usize)
    } else {
        // 有序：≤9 位数字 + `.` 或 `)`（上限与编辑面进位共用 [`MAX_ORDER_DIGITS`]）
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || digits > MAX_ORDER_DIGITS {
            return None;
        }
        let byte_len: usize = rest[..digits].chars().map(char::len_utf8).sum();
        let head = &rest[..byte_len];
        let tail = &rest[byte_len..];
        let order = head.parse::<usize>().ok()?;
        let after = tail.strip_prefix(['.', ')'])?;
        (Some(order), after, digits + 1)
    };
    // 标记后必须跟空白或直接到行尾（`-`、`1.` 是空列表项），且不能是分隔线
    // （`---` 已在块级先判掉）。CommonMark：标记后的空白可以没有，行尾即空项。
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let ws_cols = indent_cols(after);
    let content = after.trim_start_matches([' ', '\t']);
    let mut task = None;
    let mut body = content;
    // GFM 的任务勾选框两种列表都有（改前只认无序项，`1. [x]` 那格把框当正文原样画出来）
    for (mark, done) in [("[ ] ", false), ("[x] ", true), ("[X] ", true)] {
        if let Some(rest) = content.strip_prefix(mark) {
            task = Some(done);
            body = rest;
            break;
        }
    }
    Some(MdListItem {
        order,
        indent: (cols / 2).min(6),
        task,
        content: body,
        content_col: cols + marker_cols + ws_cols,
    })
}

/// 列表／引用**回车续写**的两种结果（编辑面，预览解析器不用它）。
///
/// 只判**当前这一行**（不看上下文），因为按回车时唯一确定的就是光标所在行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdListEnter {
    /// 接着开下一项：`prefix` ＝缩进＋标记＋空格（有序已进位、任务框给空框）。
    /// `from_col` ＝正文起始列；光标还在标记之前时不接管（那一下就是普通回车）。
    Next { prefix: String, from_col: usize },
    /// 正文是空的 ⇒ **退出这一层**：删掉行内 `[marker_start, marker_end)` 那截标记。
    /// 起点不是恒 0——引用块里的空列表项只该摘掉列表那截、留着栏
    /// （见 [`quote_list_enter_action`]），一层一层退才按得下手。
    Exit {
        marker_start: usize,
        marker_end: usize,
    },
}

/// 有序标记的数字位数上限（P464）。**解析器与编辑面进位共用这一张闸**：
/// 两边各写一个数就是本仓反复被抓的"两份判据各说各话"——编辑面曾没有这道闸，
/// 于是 `18446744073709551615.`（＝`usize::MAX`）进位时 `n + 1` 溢出
/// （debug panic／release 绕回 `0.`），而同一条行在预览里根本不是列表项。
const MAX_ORDER_DIGITS: usize = 9;

/// 列表项回车续写的判据（编辑面）。`marker_end` ＝正文起始的**字符列**，
/// 因标记区全是 ASCII，它同时是字节偏移。
///
/// * `- 甲` → `Next("- ")`；`3. 甲` → `Next("4. ")`（保持零位数宽）；
/// * `- [x] 甲` → `Next("- [ ] ")`（勾带过来就变成"新项也已完成"，是错的）；
/// * `- `（正文空）→ `Exit{2}`：回车退出这个列表，而不是无限接空项。
pub fn list_enter_action(line: &str) -> Option<MdListEnter> {
    let head_len: usize = line
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    let head = &line[..head_len];
    let rest = &line[head_len..];
    // 标记：无序 1 字符；有序＝数字 + `.`/`)`
    let (marker_text, marker_bytes) = match rest.chars().next() {
        Some(c @ ('-' | '*' | '+')) => (c.to_string(), 1usize),
        Some(d) if d.is_ascii_digit() => {
            let digits: usize = rest
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .map(char::len_utf8)
                .sum();
            // 与解析器同一条闸：超出上限 ⇒ 这一行不是列表项，回车就是普通回车
            if digits == 0 || digits > MAX_ORDER_DIGITS {
                return None;
            }
            let sep = rest[digits..]
                .chars()
                .next()
                .filter(|c| matches!(c, '.' | ')'))?;
            let n: usize = rest[..digits].parse().ok()?;
            // 零位宽度保持：`08.` 的下一项是 `09.`，不是 `9.`
            (
                format!("{:0>width$}{sep}", n + 1, width = digits),
                digits + 1,
            )
        }
        _ => return None,
    };
    // 标记后必须紧跟空白（`-abc`、`1.ab` 都不是列表）
    let after = &rest[marker_bytes..];
    let spaces: usize = after
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    if spaces == 0 {
        return None;
    }
    let body = &after[spaces..];
    // 任务框算标记的一部分（有序项同样有，与 `list_item` 的勾选框判据同一口径）：
    // 新项给一个**空框**——把勾带过来就变成「新项也已完成」，那是错的
    let (box_len, box_text, body_text) = match ["[ ]", "[x]", "[X]"]
        .iter()
        .find_map(|m| body.strip_prefix(m))
    {
        Some(tail) => {
            let ws = tail.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
            (3 + ws, "[ ]", &tail[ws..])
        }
        None => (0, "", body),
    };
    let marker_end = head_len + marker_bytes + spaces + box_len;
    if body_text.trim().is_empty() {
        return Some(MdListEnter::Exit {
            marker_start: 0,
            marker_end,
        });
    }
    let prefix = if box_text.is_empty() {
        format!("{head}{marker_text} ")
    } else {
        format!("{head}{marker_text} {box_text} ")
    };
    Some(MdListEnter::Next {
        prefix,
        from_col: marker_end,
    })
}

/// 引用块里的回车续写（编辑面）：行首那几道 `>` 栏跟着接下去，栏里的列表一起接。
///
/// 引用判据与预览解析器**共用一份**（`quote`）——`>甲` 这种栏后不带空格的写法
/// 解析器认，编辑面若不认，同一行就在两处各有一个答案。
///
/// * `> 甲` → `Next("> ")`；`> - 甲` → `Next("> - ")`（`d77caa1` 之后引用块内部
///   本来就按块级解析，栏里的列表是真列表项）；`>> 甲` → `Next(">> ")`；
/// * 栏后没有正文（`>`／`> `）⇒ `Exit` 摘掉那截栏 ⇒ 回车退出引用；
/// * 栏里剩一个空列表项（`> - `）⇒ `Exit` **只删列表那截、留着栏**：一层一层退，
///   按一下键跳掉两层太陡；
/// * 栏后是别的块级开头（`> # 标题`）⇒ 照样续栏——续的是「引用」这一层，与栏里
///   装的是什么块无关（标题本身不续行，那是这一行之外的事）；
/// * 非引用行原样交回 [`list_enter_action`]，普通列表的行为一字不变。
///
/// 续出去的栏一律本仓的正规形（每层一道 `>`、末尾一个空格，行首缩进原样带过来）；
/// 而 `marker_start`／`marker_end`／`from_col` 说的是**当前这一行**的字符列，
/// 所以按原样写的那截（`>甲`、`>  `）用它自己的长度。
pub fn quote_list_enter_action(line: &str) -> Option<MdListEnter> {
    // 不是引用行 ⇒ 原样交回普通列表判据（应用层只调这一个函数，这条退路
    // 就是「普通列表的行为一字不变」的落点）
    let Some((depth, _)) = quote(line) else {
        return list_enter_action(line);
    };
    // 行首缩进（与 list_enter_action 同一口径：`  > 甲` 也是引用）
    let head_len: usize = line
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    // 栏那截按**原样**数到头：`>  ` 后面那两个空格也属于标记，摘栏时要一起摘掉
    let mut bar_end = head_len;
    for _ in 0..depth {
        bar_end += 1; // `>` 本身（quote() 已确认它在这儿，且恒为 ASCII）
        bar_end += line[bar_end..]
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .map(char::len_utf8)
            .sum::<usize>();
    }
    let written = line[..bar_end].chars().count();
    // 续出去的栏＝每层一道 `>` ＋一个空格（`>>` 而不是 `> >`：与用户自己写的那形一致）
    let bars = format!("{}{} ", &line[..head_len], ">".repeat(depth));
    let body = &line[bar_end..];
    match list_enter_action(body) {
        Some(MdListEnter::Next { prefix, from_col }) => Some(MdListEnter::Next {
            prefix: format!("{bars}{prefix}"),
            from_col: written + from_col,
        }),
        Some(MdListEnter::Exit { marker_end, .. }) => Some(MdListEnter::Exit {
            marker_start: written,
            marker_end: written + marker_end,
        }),
        None => {
            if body.trim().is_empty() {
                Some(MdListEnter::Exit {
                    marker_start: 0,
                    marker_end: written,
                })
            } else {
                Some(MdListEnter::Next {
                    prefix: bars,
                    from_col: written,
                })
            }
        }
    }
}

/// 行内标记的种类（**编辑面**：包选区与解包共用一台机器，预览解析器不用它）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdInlineMarker {
    /// `**正文**`
    Bold,
    /// `*正文*`。**不是** `_正文_`：本仓与 GitHub 对拍过的贴边判据里词内的 `_`
    /// 开不了栏（见 `emphasis_flanking_matches_the_github_reference` 钉的 `_词界_斜`），
    /// 而中文句子里被选中的词两侧恰恰紧邻汉字——用 `_` 会让「按了键却没变斜」成常态。
    Italic,
    /// `` `正文` ``
    Code,
    /// `~~正文~~`
    Strike,
    /// `[正文](目标)`——非对称的一对，包完把光标放进目标槽等着填 URL。
    Link,
}

impl MdInlineMarker {
    /// 这一对的开栏串与闭栏串（替换文本直接拿它拼）。
    pub fn pair(self) -> (&'static str, &'static str) {
        match self {
            Self::Bold => ("**", "**"),
            Self::Italic => ("*", "*"),
            Self::Code => ("`", "`"),
            Self::Strike => ("~~", "~~"),
            Self::Link => ("[", "]()"),
        }
    }
}

/// [`wrap_action`] 的产出＝要落下的那一处替换。
///
/// 替换的**范围**＝「选区再向前吃 [`MdWrapEdit::head_cut`] 个字符、向后吃
/// [`MdWrapEdit::tail_cut`] 个字符」——解包时那两截记号本来就长在选区外面。
/// **偏移一律按字符计**，且相对 [`MdWrapEdit::text`] 的起点：判据只吃字符串本身，
/// 字符↔列↔字节的换算留在编辑面，CJK 宽度这类坑就不至于两边各踩一次。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdWrapEdit {
    /// 换进上面那个范围的文本。
    pub text: String,
    /// 范围向选区**前**多吃的字符数（＝连选区外的开栏记号一起删）。
    pub head_cut: usize,
    /// 范围向选区**后**多吃的字符数。
    pub tail_cut: usize,
    /// 替换后的新选区（起点，长度）；`None` ⇒ 不保留选区，只落光标。
    pub select: Option<(usize, usize)>,
    /// 替换后的光标位置（字符偏移）。
    pub caret: usize,
}

/// [`wrap_action`] 的 `before`／`after` 至少给多少个字符才判得出解包。
///
/// 最长的记号串是链接闭栏 `]()`（3 字符），给 4 留一格余量。编辑面按这个数取窗，
/// **不物化整行**——单行 50 MB 的日志取整行串是本仓禁项（P298 立下的口径）。
pub const WRAP_CONTEXT_CHARS: usize = 4;

/// 包／解行内标记的判据（编辑面）。`sel` ＝当前选中的文本，`None` ＝没有选区；
/// `before`／`after` ＝选区紧邻的前／后文本，各给 [`WRAP_CONTEXT_CHARS`] 个字符就够
/// （给长了也无妨——判据只看两端各记号串那么长的一截）。四条落点，按判据顺序：
///
/// ① 选区**整尾**就是这一对（连记号一起选中了 `**甲**`）⇒ 剥掉选区首尾那两截；
/// ② 记号长在选区**外面**（`**甲**` 里只选中 `甲`，或光标停在 `****` 中间）⇒ 把替换
///    范围扩到那两截记号上删掉，正文照常选中。**这一条才是「再按一次就取消」的开关**：
///    第一次包完，选区里剩的是正文，只判选区自身永远解不掉；
/// ③ 没有正文（无选区或空选区）⇒ 插一对空记号，光标落在该写正文的那一格；
/// ④ 其余 ⇒ 首尾各加一截记号，选区两端的空格／制表符提到**标记外**——连选常把行首
///    缩进或词后空白一起带上，那些空白不该被关进粗体里。
///
/// 选区里本来就含同一记号（`*甲*` 再按一次斜体）⇒ 照样再加一层，**不做智能升降级**：
/// 要分清「这一层是不是已有的一半」得把整行重解析，代价与错判面都不划算。跨行的选区
/// 照包，因此**不带**「多行不生效」的提醒分支——段落里连续行本来就并成一份文本，
/// `**甲\n乙**` 确实是一段粗体（钉在 `bold_span_may_cross_lines_in_a_paragraph`）。
pub fn wrap_action(sel: Option<&str>, before: &str, after: &str, m: MdInlineMarker) -> MdWrapEdit {
    let (open, close) = m.pair();
    let open_chars = open.chars().count();
    let close_chars = close.chars().count();
    let body = sel.unwrap_or("");
    let body_chars = body.chars().count();
    // ① 选区自己就是包好的一对。先剥头再剥尾，所以 `**`（只有一截开栏）不会把头尾
    // 算成同一串字符；剥完正文可以为空 ⇒ 选中的本来就是 `****` 那对空标记，整对删掉。
    if let Some(inner) = sel
        .and_then(|s| s.strip_prefix(open))
        .and_then(|rest| rest.strip_suffix(close))
    {
        let n = inner.chars().count();
        return MdWrapEdit {
            text: inner.to_owned(),
            head_cut: 0,
            tail_cut: 0,
            select: (n > 0).then_some((0, n)),
            caret: n,
        };
    }
    // ② 记号紧贴选区两侧 ⇒ 把它们吃进替换范围删掉，正文原样留着并继续选中。
    if before.ends_with(open) && after.starts_with(close) {
        return MdWrapEdit {
            text: body.to_owned(),
            head_cut: open_chars,
            tail_cut: close_chars,
            select: (body_chars > 0).then_some((0, body_chars)),
            caret: body_chars,
        };
    }
    // ③ 空正文 ⇒ 只放一对空记号，光标停在中间那一格。
    if body_chars == 0 {
        return MdWrapEdit {
            text: format!("{open}{close}"),
            head_cut: 0,
            tail_cut: 0,
            select: None,
            caret: open_chars,
        };
    }
    // ④ 两端空白提到标记外。还是先摘头再摘尾（同 ① 的道理），于是纯空白的选区
    // 只会得到空正文；那时不提了——把 `   ` 拆成标记外的空白与标记内的空正文
    // 没有意义，原样包起来反倒看得出发生了什么。
    let lead_len: usize = body
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    let after_lead = &body[lead_len..];
    let trail_len: usize = after_lead
        .chars()
        .rev()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    let (lead, inner, trail) = if after_lead.len() == trail_len {
        ("", body, "")
    } else {
        (
            &body[..lead_len],
            &after_lead[..after_lead.len() - trail_len],
            &body[body.len() - trail_len..],
        )
    };
    let body_off = lead.chars().count() + open_chars;
    let inner_chars = inner.chars().count();
    let text = format!("{lead}{open}{inner}{close}{trail}");
    let (select, caret) = if m == MdInlineMarker::Link {
        // 正文已经就位 ⇒ 光标进 `]()` 的两括号中间等着填目标，不再保留选区
        (None, body_off + inner_chars + close_chars - 1)
    } else {
        (Some((body_off, inner_chars)), body_off + inner_chars)
    };
    MdWrapEdit {
        text,
        head_cut: 0,
        tail_cut: 0,
        select,
        caret,
    }
}

/// 缩进代码块（4 列／制表符）：把行首那 4 列吃掉，剩下的原样留着（含相对缩进）。
fn strip_first_four_columns(line: &str) -> String {
    let mut rest = line;
    let mut cols = 0usize;
    while cols < 4 {
        match rest.chars().next() {
            Some(' ') => {
                rest = &rest[1..];
                cols += 1;
            }
            Some('\t') => {
                rest = &rest[1..];
                cols += 4;
            }
            _ => break,
        }
    }
    rest.to_owned()
}

/// 缩进代码块：行首空白 ≥4 列的那一行起头，一路吃到「缩进不够的正文行」为止，
/// 中间的空行留着（那是代码里的空行），末尾连续空行丢掉。
///
/// `allow` 由 [`parse_lines`] 按上一块类型给出：文件头、空行之后，以及标题、
/// 分隔线、围栏、表格、HTML 注释这些非段落块之后允许起头（cmark-gfm 同此）；
/// 紧跟正文段落的缩进行是懒续行，紧跟列表项的缩进行是子项／续行，紧跟引用/
/// 定义行的是段落内容——这些一律不许吞成缩进代码。旧实现只看「上一行是不是空白」，
/// 于是标题、分隔线、围栏、表格、注释之后的缩进行全被当成段落/标题/列表。
fn indented_code(lines: &[&str], start: usize, allow: bool) -> Option<(MdBlock, usize)> {
    if !allow || indent_cols(lines[start]) < 4 {
        return None;
    }
    let mut body = Vec::new();
    let mut blanks = 0usize;
    let mut k = start;
    while k < lines.len() {
        let line = lines[k];
        // 只含空白的行只有在缩进不足 4 列时才是“待定的空行”；缩进达到 4 列的
        // 空白行本身是代码内容（摘掉 4 列后可能还剩几个有意义的空格）。
        if line.trim().is_empty() && indent_cols(line) < 4 {
            blanks += 1;
            k += 1;
            continue;
        }
        if indent_cols(line) < 4 {
            break;
        }
        for _ in 0..blanks {
            body.push(String::new());
        }
        blanks = 0;
        body.push(strip_first_four_columns(line));
        k += 1;
    }
    // 缩进代码块末尾的空白行（含只带缩进的行）不属于代码内容；真实空行先按
    // blanks 累计，这里再清掉缩进版空白行，保证首尾都不多出空白。
    while body.last().is_some_and(|line| line.trim().is_empty()) {
        body.pop();
    }
    Some((
        MdBlock::CodeBlock {
            lang: None,
            lines: body,
        },
        k,
    ))
}

/// 围栏代码块：```` ``` ```` 与 `~~~`，记录 info 串首词作语言；未闭栏也成块。
///
/// 闭栏要**不短于开栏**且整行除空白外只有同种标记——` ```` ` 里放 ` ``` ` 是教
/// Markdown 的文档最常见的写法，改前内层那三根就收了栏，剩下的当成正文染色。
/// 开栏行的判据（`(标记字符, 开栏长度, info 里的语言名)`，不是开栏 ⇒ `None`）。
///
/// P466：围栏的**规则**在 core 里必须只有一份——`fence`（抄成块）、[`fence_span`]（定跨度）、
/// [`looks_like_fence`]（答布尔）过去各写各的，其中定义行扫描那份写的是"开头像围栏就翻状态"，
/// 于是 `~~~ / ``` / ~~~` 这种混排把它卡在"栏内"，后半篇的 `[^a]:` 与 `[x]:` 整片不收。
pub(crate) fn fence_open(line: &str) -> Option<(char, usize, Option<String>)> {
    // ⚠️ 开栏最多缩进 3 格（CommonMark 的规矩）。`:251` 那条「缩进代码排在围栏之前」
    // 的块级顺序**只在上一行是空行（或文件头）时**才兜得住——`indented_code` 带着
    // `starts_clean` 那一格，所以紧跟正文的 4 格 ```` ``` ```` 躲过它、又在这儿开了栏
    // （现量 `"正文\n    ```\n    x\n    ```"` ＝ 段落＋代码块，示例被吞）。
    // 判据归到开栏自己手上，才与「上一行是什么」无关。
    if indent_cols(line) >= 4 {
        return None;
    }
    let open = line.trim_start();
    // ``` 与 ~~~ 都是围栏（两种 marker 都是三字节 ASCII，切片落在字符边界上）
    let marker = match (open.starts_with("```"), open.starts_with("~~~")) {
        (true, _) => '`',
        (false, true) => '~',
        (false, false) => return None,
    };
    let open_len = open.chars().take_while(|c| *c == marker).count();
    let info = &open[open_len..];
    // CommonMark：反引号围栏的 info 串里不能再有反引号；否则这一行不是围栏，
    // 而是形如三个反引号加一段内容再加三个反引号的行内代码段。
    if marker == '\u{60}' && info.contains('\u{60}') {
        return None;
    }
    // info 串首词是语言；反斜杠标点与实体和正文同一口径解开。
    let info = info.trim_matches([' ', '\t']);
    let lang = info
        .split([' ', '\t'])
        .next()
        .filter(|word| !word.is_empty())
        .map(decode_destination);
    Some((marker, open_len, lang))
}

/// 围栏的**跨度**：从 `start` 开栏 ⇒ 返回 `(内容结束下标, 围栏之后下一行的下标)`。
/// 闭栏＝同种 marker、长度 ≥ 开栏、那一行除空白外没有别的字符；未闭栏吃到篇尾
/// （与 [`fence`] 改前的行为逐字一致——它也是把余下全部当正文）。
fn fence_span(lines: &[&str], start: usize) -> Option<(usize, usize)> {
    let (marker, open_len, _) = fence_open(lines[start])?;
    let mut k = start + 1;
    while k < lines.len() {
        // 闭栏最多缩进 3 列；缩进 4 列的同形行是内容，不是闭栏。
        if indent_cols(lines[k]) >= 4 {
            k += 1;
            continue;
        }
        let candidate = lines[k].trim_matches([' ', '\t']);
        let run = candidate.chars().take_while(|c| *c == marker).count();
        if run >= open_len && candidate.chars().all(|c| c == marker) {
            return Some((k, k + 1));
        }
        k += 1;
    }
    Some((lines.len(), lines.len()))
}

fn fence(lines: &[&str], start: usize) -> Option<(MdBlock, usize)> {
    let (_, _, lang) = fence_open(lines[start])?;
    let (body_end, next) = fence_span(lines, start)?;
    let mut body: Vec<String> = lines[start + 1..body_end]
        .iter()
        .map(|l| {
            note_fence_body();
            strip_fence_indent(l, indent_cols(lines[start]))
        })
        .collect();
    // split_lines 给以行界收尾的文本补一个幻影末行；未闭围栏的正文里它不代表
    // 一条真实空白代码行，丢掉它（真实空行仍保留在前面的元素里）。
    if body_end == lines.len() && body.last().is_some_and(String::is_empty) {
        body.pop();
    }
    Some((MdBlock::CodeBlock { lang, lines: body }, next))
}

/// 围栏开栏缩进 N 列时，每行内容最多摘掉 N 列；跨过 N 列的 Tab 只摘所需宽度，
/// 其余列补成空格，保证代码块内部缩进关系不变（CommonMark 的围栏缩进规则）。
fn strip_fence_indent(line: &str, want_cols: usize) -> String {
    if want_cols == 0 {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len());
    let mut col = 0usize;
    let mut rest = line;
    while col < want_cols {
        let Some(c) = rest.chars().next() else { break };
        match c {
            ' ' => {
                col += 1;
                rest = &rest[1..];
            }
            '\t' => {
                let next = col + 4 - (col % 4);
                rest = &rest[1..];
                if next > want_cols {
                    out.push_str(&" ".repeat(next - want_cols));
                }
                col = next;
            }
            _ => break,
        }
    }
    out.push_str(rest);
    out
}

/// 表格第一行的判定（段落续行要用它断句）。
///
/// 判据只看**形状**（[`table_shape`]）。改前它写成 `table(lines, i, defs).is_some()`，
/// 为了回答「这一行是不是新块」把整张表**每一格都做了行内解析**再丢掉：段落紧贴表格
/// 的文档里，一张 1204 格的表因此被解析两遍（现量＝格解析 2408 次 vs 1204 次）。
fn is_table_start(lines: &[&str], i: usize) -> bool {
    table_shape(lines, i).is_some()
}

/// 这一行是不是 HTML 注释的起头（段落的续行判据要用它断句）。
fn is_comment_start(line: &str) -> bool {
    line.trim().starts_with("<!--")
}

/// HTML 注释 ⇒ 预览里**整块隐去**（浏览器也是这么处理的）：README 里那一排徽章／锚点
/// 注释原先一行行显示出来，看着像排版坏了。
///
/// 只吃**从行首起**的注释：单行闭合（`<!-- … -->`）或跨行吃到 `-->`。行中间的注释
/// 不动——那是正文的一部分，删掉等于吃字。等不到收尾就交回普通解析（原样看得见，
/// 比静默吞掉后半篇正文好查）。
///
/// ⚠️ 「吃字」那半句同样管**收尾之后**：`<!-- 说明 --> 本文档采用 CC 协议` 那一行
/// 注释后面还挂着正文，把整行隐去就是当着用户的面吃掉他写下的那句话（改前实测如此，
/// 与 `:1234` 自己立的底线相反）。所以隐去的前提是**收尾之后这一行内只剩空白**；
/// 否则整块交回普通解析——注释与正文都原样看得见，沿用上面那条既定取舍，
/// 不在行内拆注释（行中间的注释不动＝同一份决定的另一半）。
fn html_comment(lines: &[&str], start: usize) -> Option<usize> {
    let body = lines[start].trim().strip_prefix("<!--")?;
    // 收尾之后只剩空白（或什么都没有）才敢把这一行整行隐去
    if let Some((_, tail)) = body.split_once("-->") {
        return tail.trim().is_empty().then_some(start + 1);
    }
    let mut k = start + 1;
    while k < lines.len() {
        if let Some((_, tail)) = lines[k].split_once("-->") {
            return tail.trim().is_empty().then_some(k + 1);
        }
        k += 1;
    }
    None
}

/// 这一行**看起来**是不是围栏开栏（`starts_new_block` 的判据专用）。
///
/// 改前那一问答的是 `fence(lines, i).is_some()`，而 `fence()` 无论闭没闭栏都返回
/// `Some`——于是为了知道"是不是新块"，它把从这一行到收尾（未闭栏＝到文档末尾）的
/// **整段正文逐行抄进一个新的 `Vec<String>` 再丢掉**。段落紧贴一段没闭栏的代码那种
/// 写法（贴日志、贴报错最常见）现量＝抄行 720 vs 360，正好整篇两遍。
/// 布尔判据只需要行首，这一份就只看行首。
fn looks_like_fence(line: &str) -> bool {
    fence_open(line).is_some()
}

/// 列表标记能否**插入段落中间**（CommonMark）：列表项首行必须有正文（`foo\n* ` 的
/// 空项不打断段落），有序列表还必须从 1 开始（`foo\n2. bar` 是一段两行，不是
/// 段落＋列表）。无序项与 `1.`/`1)` 可以。只用于「段落是否在此断开」——
/// 表格断行、引用懒行和列表项续行仍用 [`starts_new_block`]，那里任何列表标记都另起一块。
fn list_interrupts_paragraph(raw: &str) -> bool {
    list_item(raw).is_some_and(|item| !item.content.is_empty() && item.order.is_none_or(|n| n == 1))
}

/// 单行层面的「会打断段落」记号：标题、围栏、分隔线、引用、能插入段落的列表
/// （[\`list_interrupts_paragraph\`]）、HTML 注释。不含缩进判断（调用方按 0–3 格把关）、
/// 表格（要看下一行，交给 [\`is_table_start\`]）与定义行标记（预扫当下还没标到后面）。
/// 段落续行与链接标题跨行（[\`title_scan\`]）共用这一份记号表。
fn line_interrupts_paragraph(line: &str) -> bool {
    let t = line.trim();
    looks_like_fence(line)
        || heading(t).is_some()
        || is_rule(t)
        || quote(line.trim_end()).is_some()
        || list_interrupts_paragraph(line)
        || is_comment_start(line)
}

/// 这一行是否打断一个**正在进行**的段落：与 [`starts_new_block`] 的差别只在列表标记——
/// 只有能插入段落的列表（见 [`list_interrupts_paragraph`]）才算。
fn interrupts_paragraph(lines: &[&str], i: usize, is_def: &[bool]) -> bool {
    line_interrupts_paragraph(lines[i]) || is_table_start(lines, i) || is_def[i]
}

/// 这一行是不是**另起一块**的开头：列表项续行等场景用它（任何列表标记都另起一块，
/// 包括 `2. bar` 与空项 `-`）；段落内部改用 [`interrupts_paragraph`]。
fn starts_new_block(lines: &[&str], i: usize, is_def: &[bool]) -> bool {
    interrupts_paragraph(lines, i, is_def) || list_item(lines[i]).is_some()
}

/// 表格的**形状**：`(各列对齐方式, 表格之后下一行的下标)`。不成表 ⇒ `None`。
///
/// 成表条件三条（GFM）：表头行含竖线、分隔行只由 `| : - 空格` 组成且至少一格、
/// **表头与分隔行等格**（P465，缺它就等于把多出来的表头格静默裁掉）。
/// 一份两用：[`table`] 用它定位要填内容的区间，[`is_table_start`] 用它答布尔。
/// 这一份**不做行内解析**，所以"这一行是不是新块"那一问的代价与表的格数无关。
fn table_shape(lines: &[&str], start: usize) -> Option<(Vec<MdAlign>, usize)> {
    let head = lines[start].trim();
    if !head.contains('|') {
        return None;
    }
    let delim = lines.get(start + 1)?.trim();
    if delim.is_empty()
        || !delim.contains('-')
        // 分隔行允许空格与 Tab；NBSP 等 Unicode 空白不是 GFM 的分隔空白，拒绝。
        || !delim
            .chars()
            .all(|c| matches!(c, '|' | ':' | '-' | ' ' | '\t'))
        // 整行只有连字符时是 setext 标题下划线（`| a |` 后接 `---` 成二级标题），
        // 不能抢在段落解析前当成一格表格；带 `|` 或对齐冒号的分隔行仍成表。
        || setext_level(delim).is_some()
    {
        return None;
    }
    let cells = split_row(delim);
    // P465：GFM 的成表条件里还有半条——**表头行必须与分隔行等格**。改前只数分隔行，
    // 于是三格的表头配两格的分隔行照样成表，表头随后被 `normalize_row` 裁到两格
    // ⇒ 用户写下的那一列在预览里静默消失（不报错、也不留任何痕迹）。
    // 数据行那一侧相反：多出来的格仍按规范裁掉，所以这道闸只管 start 这一行。
    if split_row(head).len() != cells.len() {
        return None;
    }
    let mut align = Vec::new();
    for cell in &cells {
        align.push(parse_align(cell)?);
    }
    if align.is_empty() {
        return None;
    }
    let mut k = start + 2;
    while k < lines.len() && !breaks_table_row(lines[k]) {
        k += 1;
    }
    Some((align, k))
}

/// GFM 表格数据行的断点：空行，或另起一个块级结构（标题、围栏、分隔线、引用、
/// 列表、缩进代码、HTML 注释）。与段落续行的 [`starts_new_block`] 不同：表体里的
/// 另一个「表头 + 分隔行」与链接定义行仍只是普通数据行（cmark-gfm 实测：表内的
/// `| --- |` 会被当成单元格内容，`[x]: /url` 也成为一格）；原始 HTML 块本仓明确
/// 不支持（保持字面量），所以不在这里断表。
fn breaks_table_row(line: &str) -> bool {
    let t = line.trim();
    t.is_empty()
        || indent_cols(line) >= 4
        || looks_like_fence(line)
        || heading(t).is_some()
        || is_rule(t)
        || quote(line.trim_end()).is_some()
        || list_item(line).is_some()
        || is_comment_start(line)
}

/// GFM 表格：表头行 + 分隔行（只含 `| : - 空格/Tab`）+ 数据行（不必含 `|`）。
///
/// 形状判据在 [`table_shape`]，这里只把区间内的格子填上内容。
fn table(lines: &[&str], start: usize, defs: &LinkDefs) -> Option<(MdBlock, usize)> {
    let (align, end) = table_shape(lines, start)?;
    let cols = align.len();
    let header = normalize_row(
        split_row(lines[start].trim())
            .into_iter()
            .map(|cell| {
                note_cell_parse();
                let cell = unescape_table_pipes(cell);
                inline_with(cell.as_ref(), defs)
            })
            .collect(),
        cols,
    );
    let mut rows = Vec::new();
    for line in &lines[start + 2..end] {
        let row: Vec<Vec<MdSpan>> = split_row(line.trim())
            .into_iter()
            .map(|cell| {
                note_cell_parse();
                let cell = unescape_table_pipes(cell);
                inline_with(cell.as_ref(), defs)
            })
            .collect();
        rows.push(normalize_row(row, cols));
    }
    Some((
        MdBlock::Table {
            align,
            header,
            rows,
        },
        end,
    ))
}

/// 切表格一行：只切在**没被转义**的竖线上。
///
/// `\|` 是单元格里的一个竖线字符（GFM 口径）。改前它照样分列，多出来那一列被
/// `normalize_row` 按列数裁掉＝用户写的字静默消失。反斜杠按**奇数串**才算转义，
/// 所以 `\\|` 是「转义的反斜杠＋真分列」。
///
/// ⚠️ 同一条奇偶判据**也管行首行尾那两道分隔符**：GFM 允许一行不以 `|` 收尾，
/// 于是「最后一格以 `\|` 收尾」时行尾那道竖线是**格内字符**而不是行尾记号。
/// 改前头两步无条件 `strip_prefix`／`strip_suffix`，把 `| x | y \|` 的最后一格
/// 弄成 `y \`（现量）＝多一个反斜杠又少一个竖线，与上面那句「按奇数串才算转义」
/// 各守一边。行首那一侧不可能被转义（要转义它，反斜杠就成了行首字符，
/// `strip_prefix('|')` 本来就落空），所以只有尾部需要这道闸。
fn split_row(line: &str) -> Vec<&str> {
    let mut t = line.trim();
    t = t.strip_prefix('|').unwrap_or(t);
    if let Some(rest) = t.strip_suffix('|') {
        // 尾巴上挂着奇数个反斜杠 ⇒ 那道 `|` 属于格内内容，留着
        if rest.chars().rev().take_while(|c| *c == '\\').count() % 2 == 0 {
            t = rest;
        }
    }
    let mut cells = Vec::new();
    let mut start = 0usize;
    let mut slashes = 0usize;
    for (idx, c) in t.char_indices() {
        match c {
            '\\' => slashes += 1,
            '|' if slashes % 2 == 1 => slashes = 0,
            '|' => {
                cells.push(t[start..idx].trim());
                start = idx + 1;
                slashes = 0;
            }
            _ => slashes = 0,
        }
    }
    cells.push(t[start..].trim());
    cells
}

/// 表格层把 `\|` 还原为格内竖线：摘掉紧邻竖线的那一个反斜杠，再交给行内解析。
///
/// `split_row` 保证留在格内的 `|` 前面都是奇数个反斜杠（偶数个已被当真分列）。
/// 普通文字由行内转义同样会吃掉这个反斜杠，但行内代码段按 CommonMark 不处理
/// 反斜杠转义——不在这里先摘的话，表格代码段里的 `a \| b` 会在预览里多显示
/// 一个反斜杠，与 GFM「表格转义不属于代码内容」的口径不符。
fn unescape_table_pipes(cell: &str) -> std::borrow::Cow<'_, str> {
    if !cell.contains('|') {
        return std::borrow::Cow::Borrowed(cell);
    }
    let mut out = String::with_capacity(cell.len());
    for c in cell.chars() {
        if c == '|' && out.ends_with('\\') {
            // 格内竖线必来自奇数串：紧邻它的那一个反斜杠是表格转义符本身。
            out.pop();
        }
        out.push(c);
    }
    std::borrow::Cow::Owned(out)
}

/// 单元格数补齐／裁到列数。
fn normalize_row(mut row: Vec<Vec<MdSpan>>, cols: usize) -> Vec<Vec<MdSpan>> {
    row.truncate(cols);
    while row.len() < cols {
        row.push(Vec::new());
    }
    row
}

/// `:---`/`:--:`/`---:`；单元格只允许两侧各至多一个冒号、中间全为连字符
/// （两侧空白由 `split_row` 摘掉）。旧实现用 `trim_matches([':', '-', ' '])` 把
/// 内部空白与多余冒号一起抹掉，`-- --`、`::--`、`- - -` 都被误当合法分隔格。
fn parse_align(cell: &str) -> Option<MdAlign> {
    let t = cell.trim();
    let left = t.starts_with(':');
    let right = t.ends_with(':');
    let body = t.strip_prefix(':').unwrap_or(t);
    let body = body.strip_suffix(':').unwrap_or(body);
    if body.is_empty() || !body.chars().all(|c| c == '-') {
        return None;
    }
    Some(match (left, right) {
        (true, true) => MdAlign::Center,
        (false, true) => MdAlign::Right,
        _ => MdAlign::Left,
    })
}

/// 把相邻且样式／链接目标都相同的段并成一段。
fn merge_spans(spans: &mut Vec<MdSpan>) {
    let merged: Vec<MdSpan> =
        std::mem::take(spans)
            .into_iter()
            .fold(Vec::<MdSpan>::new(), |mut acc, span| {
                match acc.last_mut() {
                    Some(last) if last.style == span.style && last.link == span.link => {
                        last.text.push_str(&span.text)
                    }
                    _ => acc.push(span),
                }
                acc
            });
    *spans = merged;
}

/// 查 HTML5 具名实体（完整分号收尾表）。表在 markdown_entities.rs，由标准数据生成。
fn named_entity(name: &str) -> Option<&'static str> {
    crate::markdown_entities::named_entity(name)
}
/// 串首若是一个合法实体引用 ⇒（解码后的文本，吃掉的字节数）。
///
/// 只认带 `;` 收尾的写法（CommonMark 早就不认无分号的老式）。数值型按规范限十进制
/// 1–7 位、十六进制 1–6 位（`x`/`X` 均可），位数超出就不是实体引用、原样留着；具名实体
/// 只查内置表（名字限 ASCII 且 ≤ 10 字符）。数值型挡掉 0、除 Tab 外的 C0 控制字符、
/// 代理区与超出 `char` 上界的码位（规范要求这些换成 U+FFFD，本编辑器按既有口径保留
/// 原文）。**解不动就原样留着**——坏数据被译成一个怪字符，比留着 `&#xD800;` 这种可见的
/// 原文更难查。
fn parse_entity(text: &str) -> Option<(String, usize)> {
    let body = text.strip_prefix('&')?;
    let semicolon = body.find(';')?;
    let name = &body[..semicolon];
    if name.is_empty() || !name.is_ascii() {
        return None;
    }
    let decoded = match name.strip_prefix('#') {
        Some(rest) => {
            let (radix, max_digits, digits) = match rest.as_bytes().first() {
                Some(b'x') | Some(b'X') => (16, 6, &rest[1..]),
                _ => (10, 7, rest),
            };
            // CommonMark：十进制 1–7 位、十六进制 1–6 位。旧实现只看实体名总长 ≤10，
            // 把 8–9 位十进制（&#00000065;）与 7–8 位十六进制（&#x0000041;）也解了。
            if digits.is_empty()
                || digits.len() > max_digits
                || !digits.bytes().all(|b| {
                    if radix == 16 {
                        (b as char).is_ascii_hexdigit()
                    } else {
                        b.is_ascii_digit()
                    }
                })
            {
                return None;
            }
            let cp = u32::from_str_radix(digits, radix).ok()?;
            // CommonMark 与 HTML5 同口径：NUL、代理区和超出 Unicode 上界的数值引用
            // 产出 U+FFFD，而不是把源码原样留在预览里。源码里的实际换行在预览中只是
            // 空白（HTML 也把它折成空白），所以数值引用产出的 LF/CR 同样折成空格。
            if cp == 0 || cp > 0x10FFFF || (0xD800..=0xDFFF).contains(&cp) {
                '\u{FFFD}'.to_string()
            } else if cp == 0x0A || cp == 0x0D {
                " ".to_owned()
            } else {
                char::from_u32(cp)?.to_string()
            }
        }
        None => named_entity(name)?.to_owned(),
    };
    Some((decoded, 1 + semicolon + 1))
}

/// 把串里每个合法实体换成对应字符，其余原样保留（链接目标走这条）。
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        match parse_entity(tail) {
            Some((decoded, consumed)) => {
                out.push_str(&decoded);
                rest = &tail[consumed..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 引用式链接的定义表＋脚注定义表：`[标签]: 目标` 与 `[^标签]: 正文`。
#[derive(Default)]
struct LinkDefs {
    links: std::collections::HashMap<String, String>,
    /// `[^标签]: 正文`，按**定义出现顺序**存；同名只首个生效。
    notes: Vec<(String, String)>,
    /// `notes` 的下标索引（标签 → 第一个定义的位置）。
    ///
    /// 顺序那份不能换成 map（"没被引用的定义也排在注脚区末尾"靠的就是定义顺序），
    /// 但「这标签有定义吗」原先要对整张表逐条比字符串：一个引用比一遍，
    /// 现量＝300 条脚注 18 万次比对、600 条 72 万次（文档翻倍、工作量四倍）。
    /// 有了这一份，查表变成一次哈希。
    note_at: std::collections::HashMap<String, usize>,
}

impl LinkDefs {
    fn get(&self, label: &str) -> Option<&str> {
        self.links.get(label).map(String::as_str)
    }
    /// **首个定义生效**（CommonMark 同口径）：同名的后面那些只当重复，不覆盖。
    fn insert(&mut self, label: String, dest: String) {
        self.links.entry(label).or_insert(dest);
    }
    /// 引用内部的局部定义表并回全篇：链接与脚注都保持“首个定义生效”。
    fn absorb(&mut self, other: LinkDefs) {
        for (label, dest) in other.links {
            self.insert(label, dest);
        }
        for (label, body) in other.notes {
            self.note(label, body);
        }
    }
    fn note(&mut self, label: String, body: String) {
        if self.note_at.contains_key(&label) {
            return;
        }
        self.note_at.insert(label.clone(), self.notes.len());
        self.notes.push((label, body));
    }
    fn has_note(&self, label: &str) -> bool {
        self.note_at.contains_key(label)
    }
    /// 标签对应的定义位置（`notes` 的下标）。
    fn note_index(&self, label: &str) -> Option<usize> {
        self.note_at.get(label).copied()
    }
}

/// 标签规范化：去首尾空白、内部连续空白并成一格、**Unicode 大小写折叠**。
/// 引用式链接的标签匹配**只认这三条**（`[Foo  Bar]` 与 `[foo bar]` 是同一个）。
///
/// 空白只认 CommonMark 规范写的"spaces, tabs, and line endings"＝空格、Tab、LF、CR，
/// 再加上内部行尾哨兵 [`SOFT_BREAK`]/[`HARD_BREAK`]（它们代表源里的行尾，输出前会换回空格）：
/// 与 cmark-gfm 的 `cmark_isspace` 表一致，NBSP、全角空格、em space、FF 都不是
/// 这里的空白，原样留在标签里参与比较。旧实现用 `trim()`＋`is_whitespace()`，
/// 把 `[a\u{A0}b]` 折成 `[a b]`、`[a\u{3000}]` 裁成 `[a]`，误匹配了不同的标签。
///
/// 折叠按 CommonMark 口径（规范例 540：`[ẞ]` 匹配 `[SS]`），不是逐字符
/// `to_lowercase`：先做完整小写映射，再逐字符取完整大写作为比较键——
/// `ß`/`ẞ` → `SS`、`ς` → `Σ`、`ſ` → `S`、`µ` → `Μ`、`ﬀ` → `FF`、`ǰ` → `J̌`、
/// `İ` → `I`+组合点。与 commonmark.js 的标签规范化一致；仅 U+0131（无点 ı）
/// 保留原字，因为 Unicode 默认折叠不把它并入 `i`/`I`（commonmark.js 的大写化会）。
fn normalize_label(s: &str) -> String {
    let is_ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | SOFT_BREAK | HARD_BREAK);
    let mut out = String::new();
    let mut prev_ws = false;
    for c in s.trim_matches(is_ws).chars() {
        if is_ws(c) {
            if !prev_ws {
                out.push(' ');
            }
            prev_ws = true;
        } else {
            prev_ws = false;
            if c == '\u{0131}' {
                out.push(c);
                continue;
            }
            for folded in c.to_lowercase().flat_map(char::to_uppercase) {
                out.push(folded);
            }
        }
    }
    out
}

/// 链接**标签**（定义行 `[label]:`、引用式的 `[ref]`、shortcut）：从开括号之后扫到
/// 第一个未转义 `]`，返回它的字节偏移。标签与"链接文字"（`[text](dest)` 允许成对
/// 嵌套括号）不同：里面**不允许未转义的 `[`**，超过 999 个字符也非法，这两种情况
/// 返回 `None`。反斜杠转义按 ASCII 标点处理（`\]` 不闭合、`\[` 不算括号），
/// 不识别行内代码段（标签里反引号只是普通字符）。
fn link_label_end(s: &str) -> Option<usize> {
    let mut i = 0usize;
    let mut chars = 0usize;
    while i < s.len() {
        let c = s[i..].chars().next()?;
        if c == '\\' {
            i += c.len_utf8();
            chars += 1;
            if let Some(next) = s[i..].chars().next() {
                if is_ascii_punct(next) {
                    i += next.len_utf8();
                    chars += 1;
                }
            }
        } else if c == '[' {
            return None;
        } else if c == ']' {
            return (chars <= 999).then_some(i);
        } else {
            i += c.len_utf8();
            chars += 1;
        }
        if chars > 999 {
            return None;
        }
    }
    None
}

/// 链接定义的行首：`[标签]:` 之后（已去掉冒号后空格/Tab）。标签按 CommonMark 约束
/// （[`link_label_end`]：无未转义 `[`、至多 999 字符）；`[^…]` 是脚注，不从这里进链接表——
/// 让它进链接表的话，注脚正文会被当成 URL，正文里那个 `[^1]` 就渲成断链、注脚整篇消失。
#[cfg(test)]
fn link_def_head(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix('[')?;
    let close = link_label_end(rest)?;
    let label = &rest[..close];
    if label.trim().is_empty() || label.starts_with('^') {
        return None;
    }
    let after = rest[close + 1..].strip_prefix(':')?;
    Some((label, after.trim_start_matches([' ', '\t'])))
}

/// 一行里的「目标 + 可选标题」：返回 `(解码后的目标, 本行是否已带标题)`。
/// 目标为空或本行尾部不合法（多余文字、未闭合标题、括号标题内嵌括号、两个标题……）
/// ⇒ None。目标可带 `<…>` 包裹；目标与标题之间必须有空格或 Tab；尾随内容规则见
/// [`definition_tail_ok`]。
fn link_dest_split(s: &str) -> Option<(&str, &str)> {
    let (dest, tail, bracketed) = if let Some(inner) = s.strip_prefix('<') {
        let end = find_angle_close(inner)?;
        (&inner[..end], &s[1 + end + 1..], true)
    } else {
        let end = bare_destination_end(s)?;
        (&s[..end], &s[end..], false)
    };
    // CommonMark 允许空目标，但裸露形式没有目标本体时不算定义；尖括号 <> 是显式空目标。
    (bracketed || !dest.is_empty()).then_some((dest, tail))
}

#[cfg(test)]
fn link_dest_tail_ok(s: &str) -> Option<(String, bool)> {
    let (dest, tail) = link_dest_split(s)?;
    if !definition_tail_ok(tail) {
        return None;
    }
    let has_title = !tail.trim_start_matches([' ', '\t']).is_empty();
    Some((decode_destination(dest), has_title))
}

/// `[标签]: 目标 "可选标题"` ⇒ Some((规范化标签, 目标))。只吃**一行写完**的写法：
/// 目标可带 `<…>` 包裹；目标后只允许空白，或空白后跟一个合法标题（`"…"`/`'…'`/
/// `(…)`，可含反斜杠转义），标题之后只能再有空格/Tab。其余尾随内容使整行不是定义。
/// 标题内容直接忽略——预览没有 tooltip 这份状态；目标为空 ⇒ 不是定义。
/// 跨行形状见 [`link_def_lines`]。生产路径走 `link_def_lines`，这里只给既有单测用。
#[cfg(test)]
fn link_def(line: &str) -> Option<(String, String)> {
    let (label, after) = link_def_head(line)?;
    if after.is_empty() {
        return None;
    }
    let (dest, _) = link_dest_tail_ok(after)?;
    Some((normalize_label(label), dest))
}

/// 跨行的链接定义（CommonMark）：冒号后目标可以换到下一行；目标行之后若还有一行
/// 合法标题（`"…"`/`'…'`/`(…)`，行首空格/Tab 不限）且本行没带标题，也一并吃掉。
/// 返回 `(规范化标签, 目标, 定义之后下一行的下标)`；标题内容忽略（预览没有 tooltip）。
/// 下一行目标若带尾随垃圾则整条定义不成立（cmark-gfm：`[ref]:\n/url extra` 是两段正文）；
/// 标题行不合法则不消费它，定义本身仍然成立（`[ref]: /url\n"title" extra`）。
/// 定义标签可以跨多行（CommonMark）：从 idx 行的左括号起收，直到同一行出现
/// 未被转义的右括号且紧跟冒号；空行、未转义左括号与超过 999 字符都判非法。
/// 返回（规范化标签，冒号后的本行余串，右括号所在行）。
fn link_def_head_lines(lines: &[&str], idx: usize) -> Option<(String, String, usize)> {
    let first = lines.get(idx)?.trim_start();
    if !first.starts_with('[') {
        return None;
    }
    let mut joined = first.to_owned();
    let mut close_line = idx;
    loop {
        let rest = joined.strip_prefix('[')?;
        if let Some(close) = link_label_end(rest) {
            let label = &rest[..close];
            if label.trim().is_empty() || label.starts_with('^') {
                return None;
            }
            let after = rest[close + 1..].strip_prefix(':')?;
            return Some((
                normalize_label(label),
                after.trim_start_matches([' ', '\t']).to_owned(),
                close_line,
            ));
        }
        if joined.chars().count() > 1000 {
            return None;
        }
        close_line += 1;
        let next = *lines.get(close_line)?;
        if next.trim().is_empty() {
            return None;
        }
        joined.push('\n');
        joined.push_str(next.trim_start_matches([' ', '\t']));
    }
}

fn link_def_lines(lines: &[&str], idx: usize) -> Option<(String, String, usize)> {
    let (label, after, head_line) = link_def_head_lines(lines, idx)?;
    let (dest, tail, dest_line) = if after.is_empty() {
        let cont = lines.get(head_line + 1)?.trim_start_matches([' ', '\t']);
        let (dest, tail) = link_dest_split(cont)?;
        (decode_destination(dest), tail, head_line + 1)
    } else {
        let (dest, tail) = link_dest_split(&after)?;
        (decode_destination(dest), tail, head_line)
    };
    let tail_rest = tail.trim_start_matches([' ', '\t']);
    let mut next = dest_line + 1;
    if !tail_rest.is_empty() {
        // 目标后接标题：必须有空格/Tab 分隔；标题从本行开始，可跨行，必须完整合法。
        if tail_rest.len() == tail.len() {
            return None;
        }
        next = title_scan(lines, dest_line, tail_rest)? + 1;
    } else if let Some(line) = lines.get(next) {
        // 目标行不带标题：下一行若以标题开引号起头，尝试按跨行标题消费；不合法就当
        // 没有标题（定义仍成立、该行留给普通解析，与 cmark-gfm 一致）。
        let t = line.trim_start_matches([' ', '\t']);
        if matches!(t.chars().next(), Some('"' | '\'' | '(')) {
            if let Some(end) = title_scan(lines, next, t) {
                next = end + 1;
            }
        }
    }
    Some((label, dest, next))
}

/// 从第 `start_line` 行的 `rest`（以标题开引号起）扫描一个链接标题，允许跨行：
/// 双引号/单引号标题可含反斜杠转义；括号标题内不能有未转义的 `(`。返回**标题闭合**
/// 所在行下标，当且仅当闭合后只跟空格/Tab；空行或会打断段落的行（[`line_interrupts_paragraph`]，
/// 只看 0–3 格缩进；表格看下一行）、文末、未转义 `(`、闭合后还有字符都使标题不成立 ⇒ None。
/// 行尾反斜杠不转义下一行（cmark-gfm：`"a\\\n"` 的引号照常闭合）。
fn title_scan(lines: &[&str], start_line: usize, rest: &str) -> Option<usize> {
    let mut chars = rest.chars();
    let open = chars.next()?;
    let close = match open {
        '"' | '\'' => open,
        '(' => ')',
        _ => return None,
    };
    let mut line_idx = start_line;
    let mut text = rest;
    let mut from = open.len_utf8();
    loop {
        let mut escaped = false;
        let slice = &text[from..];
        for (off, c) in slice.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' {
                escaped = true;
                continue;
            }
            if c == close {
                let after = &slice[off + c.len_utf8()..];
                return after
                    .trim_start_matches([' ', '\t'])
                    .is_empty()
                    .then_some(line_idx);
            }
            if open == '(' && c == '(' {
                return None;
            }
        }
        line_idx += 1;
        let next = *lines.get(line_idx)?;
        if next.trim().is_empty()
            || (indent_cols(next) < 4
                && (line_interrupts_paragraph(next) || is_table_start(lines, line_idx)))
        {
            return None;
        }
        text = next.trim_start_matches([' ', '\t']);
        from = 0;
    }
}

/// 裸目标从串首扫到 ASCII 空白为止；未转义的圆括号必须成对（`\(`/`\)` 是字面量），
/// 不允许 ASCII 控制字符。违背 ⇒ None（整行不是定义）。
fn bare_destination_end(s: &str) -> Option<usize> {
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < s.len() {
        let c = s[i..].chars().next()?;
        if c == '\\' {
            i += c.len_utf8();
            if let Some(next) = s[i..].chars().next() {
                if is_ascii_punct(next) {
                    i += next.len_utf8();
                }
            }
            continue;
        }
        if matches!(c, ' ' | '\t' | '\n' | '\r') {
            break;
        }
        if c.is_ascii_control() {
            return None;
        }
        if c == '(' {
            depth += 1;
        } else if c == ')' {
            if depth == 0 {
                return None;
            }
            depth -= 1;
        }
        i += c.len_utf8();
    }
    if depth != 0 {
        return None;
    }
    Some(i)
}

/// 目标之后只允许：空格/Tab 结束，或至少一个空格/Tab 后跟一个合法标题，标题后只能
/// 再有空格/Tab。合法标题为 `"…"`、`'…'` 或 `(…)`：反斜杠转义下一个字符；
/// 括号标题里不能有未转义的 `(`。其余（尾随文字、未闭合、两个标题、无空白分隔）⇒ false。
#[cfg(test)]
fn definition_tail_ok(tail: &str) -> bool {
    let rest = tail.trim_start_matches([' ', '\t']);
    rest.is_empty() || (rest.len() < tail.len() && title_tail_ok(rest))
}

/// 一整段是否就是一个合法链接标题，且标题之后只跟空格/Tab。`"…"` 与 `'…'` 可含
/// 反斜杠转义；`(…)` 内不能有未转义的 `(`。用于定义后**另起一行**的标题。
#[cfg(test)]
fn title_tail_ok(rest: &str) -> bool {
    let mut chars = rest.char_indices();
    let Some((_, open)) = chars.next() else {
        return false;
    };
    let close = match open {
        '"' | '\'' => open,
        '(' => ')',
        _ => return false,
    };
    let mut escaped = false;
    for (idx, c) in chars {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if c == close {
            let after = &rest[idx + c.len_utf8()..];
            return after.trim_start_matches([' ', '\t']).is_empty();
        }
        if open == '(' && c == '(' {
            return false;
        }
    }
    false
}

/// `[^标签]: 正文` ⇒ Some((规范化标签, 正文))。正文一律**一行写完**（缩进续行的多段注脚
/// 先不做）；正文为空 ⇒ 不是定义（那行仍是正文）。标签与引用同一套规范化（空白并一格＋
/// 大小写折叠），所以 `[^Note]` 与 `[^note]: …` 配得上。
fn footnote_def(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("[^")?;
    let close = find_bracket(rest)?;
    let label = &rest[..close];
    if label.trim().is_empty() {
        return None;
    }
    let body = rest[close + 1..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start();
    if body.is_empty() {
        return None;
    }
    Some((normalize_label(label), body.to_owned()))
}

/// 整篇扫一遍收定义，同时标出**该被吃掉**的行（代码围栏内、缩进 4 格以上的都不算）。
/// 返回的表在正文解析之前就有了 ⇒ `[ref]` 写在定义行前面也能解析（前向引用）。
///
/// 定义行只能从**块首**开始：它不能打断段落（CommonMark §4.7；脚注定义同），
/// 也不能是引用块或列表项的懒续行——`段落\n[ref]: /url` 里的第二行是段落正文，
/// 不该悄悄从预览里消失、更不该让后面的 `[ref]` 成链。预扫因此维护 `in_paragraph`：
/// 上一块若仍是开放段落（含引用/列表项里未收尾的段落），候选行只是续行、不收；
/// 空白、标题、分隔线、围栏、表格、真正收尾的 HTML 注释与关闭的引用/列表项把它清掉。
fn collect_link_defs(lines: &[&str]) -> (LinkDefs, Vec<bool>) {
    let mut defs = LinkDefs::default();
    let mut consumed = vec![false; lines.len()];
    let mut idx = 0usize;
    let mut in_paragraph = false;
    while idx < lines.len() {
        let raw = lines[idx];
        let t = raw.trim();
        if t.is_empty() {
            in_paragraph = false;
            idx += 1;
            continue;
        }
        // 4 格以上缩进（或制表符）：段落里是懒续行（不结束段落），段落外是缩进代码块。
        // 缩进列只按 ASCII 空格/Tab 数（`indent_cols`，与 `indented_code`/`fence_open`
        // 同一把尺子）；缩进的 `#`、`-`、`>`、`<!--` 都只是文字，所以这一步排在最前。
        if indent_cols(raw) >= 4 {
            idx += 1;
            continue;
        }
        // 整块隐去的 HTML 注释（与块解析同一份 [`html_comment`]）：注释里的
        // `[ref]: /url` 不是定义，注释收尾之后那一行才可能是。未收尾或行尾还挂着
        // 正文的注释不吃，按普通正文走——与块解析同一口径。
        if let Some(next) = html_comment(lines, idx) {
            idx = next;
            in_paragraph = false;
            continue;
        }
        // P466：围栏跨度交给与块解析同一份判据（[`fence_span`]）。改前这里自己记
        // `in_fence` 布尔、"开头像围栏就翻状态" ⇒ `~~~ / ``` / ~~~` 这类混排会把扫描
        // 卡在"栏内"，后半篇的定义行整片不收（前文的引用因此断成字面量）。
        if let Some((_, next)) = fence_span(lines, idx) {
            idx = next;
            in_paragraph = false;
            continue;
        }
        if heading(t).is_some() || is_rule(t) {
            in_paragraph = false;
            idx += 1;
            continue;
        }
        // 整张表（表头/分隔行/数据行）里的 `[x]: /url`、`[^n]: 正文` 都不是定义：
        // GFM 先成表，表体里的这些行只是数据格内容（cmark-gfm 实测表格里
        // `[x]: /url` 成一行、`[x]` 也不解析成链接）。
        if let Some((_, next)) = table_shape(lines, idx) {
            idx = next;
            in_paragraph = false;
            continue;
        }
        if quote(raw).is_some() {
            // 引用块内部的定义也属于全篇定义表，只是定义行本身不画出来。
            // 只收同深度的连续引用行；懒续行无栏，按段落文字处理，不在这里注册定义。
            if let Some((depth, first)) = quote_content(raw) {
                let mut inner: Vec<String> = vec![first];
                let mut scan = idx + 1;
                while scan < lines.len() {
                    match quote_content(lines[scan]) {
                        Some((same, next)) if same == depth => {
                            inner.push(next);
                            scan += 1;
                        }
                        _ => break,
                    }
                }
                let refs: Vec<&str> = inner.iter().map(String::as_str).collect();
                let (inner_defs, _) = collect_link_defs(&refs);
                defs.absorb(inner_defs);
            }
            let (next, open) = quote_definition_scan(lines, idx);
            idx = next;
            in_paragraph = open;
            continue;
        }
        if let Some(item) = list_item(raw) {
            idx += 1;
            // 段落里的 setext 下划线（`-`/`- ` 现在也算空列表项）会把段落收成标题。
            if in_paragraph && setext_level(t).is_some() {
                in_paragraph = false;
                continue;
            }
            // 能打断段落的列表项才结束上一段；`foo\n2. bar`、`foo\n* ` 这类不打断
            // 段落的列表记号只是段落续行。能打断时，非空项自身是开放段落，空项不是。
            if in_paragraph && !list_interrupts_paragraph(raw) {
                continue;
            }
            in_paragraph = !item.content.is_empty();
            continue;
        }
        if in_paragraph {
            // 段落里的标记记号（引用、列表、标题、围栏、表格、分隔线、注释）都已在上面的
            // 「另起一块」分支处理掉，走到这里只剩段落续行。setext 下划线把段落收成标题。
            if setext_level(t).is_some() {
                in_paragraph = false;
            }
            idx += 1;
            continue;
        }
        if let Some((label, body)) = footnote_def(t) {
            defs.note(label, body);
            consumed[idx] = true;
            idx += 1;
            continue;
        }
        if let Some((label, dest, next)) = link_def_lines(lines, idx) {
            defs.insert(label, dest);
            for flag in &mut consumed[idx..next] {
                *flag = true;
            }
            idx = next;
            continue;
        }
        // 普通正文行开启一个段落；紧随其后的定义候选行只是这段的续行。
        in_paragraph = true;
        idx += 1;
    }
    (defs, consumed)
}

/// 预扫遇到一段引用时，按块解析同一口径收下整段（含末尾段落仍开放时的懒续行），
/// 返回 `(下一行下标, 末尾是否仍落在开放段落/非空列表项上)`。引用末尾块不开放
/// （标题、围栏、表格、分隔线、空项……）时后面的无 `>` 行不归它，定义行可在此起头。
fn quote_definition_scan(lines: &[&str], start: usize) -> (usize, bool) {
    let Some((depth, content)) = quote(lines[start]) else {
        return (start + 1, false);
    };
    let mut inner: Vec<&str> = vec![content];
    let mut idx = start + 1;
    while idx < lines.len() {
        match quote(lines[idx]) {
            Some((same, next)) if same == depth => {
                inner.push(next);
                idx += 1;
            }
            _ => break,
        }
    }
    let orig: Vec<usize> = (0..inner.len()).collect();
    let no_def = vec![false; inner.len()];
    let blocks = parse_lines(&inner, &orig, &LinkDefs::default(), &no_def, 0, None);
    let open = ends_open_paragraph(&blocks);
    if open {
        while idx < lines.len() && !lines[idx].trim().is_empty() && !breaks_lazy_quote(lines[idx]) {
            idx += 1;
        }
    }
    (idx, open)
}

/// 生产入口用 `inline_with`（要带定义表）；这份薄壳只给**已有的一批行内单测**用，
/// 它们测的是标记本身、根本没有引用式链接，空表等价于「那条路不存在」。
#[cfg(test)]
fn inline(text: &str) -> Vec<MdSpan> {
    inline_with(text, &LinkDefs::default())
}

/// 块级行内入口：递归展开标记后合并相邻同样式段（`defs`＝引用式链接的定义表）。
fn inline_with(text: &str, defs: &LinkDefs) -> Vec<MdSpan> {
    let mut spans: Vec<MdSpan> = Vec::new();
    parse_inline(text, 0, None, &mut spans, defs);
    merge_spans(&mut spans);
    spans
}

/// 主循环在 `text[i..]` 识别到的一个完整行内锚点构造。
struct LinkHit<'a> {
    /// 构造之后的下标（主循环从这里继续）。
    end: usize,
    /// 标签原文；脚注是去掉 `^` 并 trim 后的标签。
    label: &'a str,
    /// 链接/图片目标；脚注没有目标。
    dest: Option<String>,
    /// `![…]` 图片。
    is_image: bool,
    /// 查到定义的 `[^…]` 脚注引用。
    is_footnote: bool,
}

/// 识别 `[标签](目标)`、`![替代](地址)`、引用式 `[标签][ref]`／`[标签][]`／`[标签]`，
/// 以及已确认定义存在的脚注引用 `[^标签]`；不是构造则 `None`。
///
/// 主循环与强调闭栏的前瞻扫描**共用这一份判据**：链接优先于强调，前瞻遇到完整
/// 构造就整段跳过，标签或目标里的记号不能关闭外层的强调。
fn match_link_at<'a>(text: &'a str, i: usize, defs: &LinkDefs) -> Option<LinkHit<'a>> {
    let c = text[i..].chars().next()?;
    let is_image = c == '!';
    if !(c == '[' || (is_image && text[i + 1..].starts_with('['))) {
        return None;
    }
    let label_at = i + if is_image { 2 } else { 1 };
    let close = find_bracket(&text[label_at..])?;
    let label = &text[label_at..label_at + close];
    // 脚注引用 `[^标签]`：查到定义才接管，查不到就原样留着（与"不给断链"同口径）
    if !is_image {
        if let Some(raw) = label.strip_prefix('^') {
            if defs.has_note(&normalize_label(raw)) {
                return Some(LinkHit {
                    end: label_at + close + 1,
                    label: raw.trim(),
                    dest: None,
                    is_image: false,
                    is_footnote: true,
                });
            }
        }
    }
    // CommonMark：链接不能包含链接（任意嵌套深度，含图片描述里的链接）。标签里
    // 已经有可成立的链接时，外层这一条不是链接，由主循环把外层 `[` 当字面量后
    // 继续扫到内层；图片不受此限（`[![alt](img)](/url)` 仍成立）。
    if !is_image && label_contains_link(label, defs) {
        return None;
    }
    let after = &text[label_at + close + 1..];
    if let Some(dest_end) = after.strip_prefix('(').and_then(find_paren) {
        // dest_end 是**剥掉 `(` 之后**串内的偏移
        let raw_dest = &after[1..1 + dest_end];
        if let Some(dest) = link_dest(raw_dest) {
            return Some(LinkHit {
                end: label_at + close + 2 + dest_end + 1,
                label,
                dest: Some(dest),
                is_image,
                is_footnote: false,
            });
        }
    }
    if !label.trim().is_empty() {
        if let Some((dest, extra)) = reference_dest(after, label, defs) {
            return Some(LinkHit {
                end: label_at + close + 1 + extra,
                label,
                dest: Some(dest),
                is_image,
                is_footnote: false,
            });
        }
    }
    None
}

/// 标签里是否已经含有一个可成立的**链接**（不含图片与脚注）。与主循环同一套跳过
/// 规则：反斜杠转义与行内代码段里的方括号不算构造；图片本身不算链接，但图片描述
/// 里的链接按 CommonMark 仍算（链接不能包含链接，任意嵌套深度）。
fn label_contains_link(label: &str, defs: &LinkDefs) -> bool {
    let mut i = 0usize;
    while i < label.len() {
        let Some(c) = label[i..].chars().next() else {
            break;
        };
        match c {
            '\\' => {
                i += c.len_utf8();
                if let Some(next) = label[i..].chars().next() {
                    i += next.len_utf8();
                }
            }
            '`' => {
                let run = run_len(&label[i..], '`');
                if let Some(close) = find_exact_run(&label[i + run..], '`', run) {
                    i += run + close + run;
                } else {
                    i += run;
                }
            }
            '[' | '!' => {
                if let Some(hit) = match_link_at(label, i, defs) {
                    if !hit.is_image {
                        return true;
                    }
                    if label_contains_link(hit.label, defs) {
                        return true;
                    }
                    i = hit.end;
                } else {
                    i += c.len_utf8();
                }
            }
            _ => i += c.len_utf8(),
        }
    }
    false
}

/// `<br>` 的大小写、空白与自闭合写法。
fn is_br_tag(inner: &str) -> bool {
    let body = inner.trim();
    !body.is_empty()
        && body
            .trim_end_matches(|c: char| c == '/' || c.is_whitespace())
            .eq_ignore_ascii_case("br")
}

/// 主循环会整体消费的尖括号构造：自动链接 `<scheme:…>` 或换行 `<br>`。
/// 是则返回（内部文本，`>` 之后的下标）；其余尖括号内容按普通字面量逐字符处理。
fn angle_at(text: &str, i: usize) -> Option<(&str, usize)> {
    if !text[i..].starts_with('<') {
        return None;
    }
    let end = text[i + 1..].find('>')?;
    let inner = &text[i + 1..i + 1 + end];
    if is_urlish(inner) || is_br_tag(inner) {
        Some((inner, i + 1 + end + 1))
    } else {
        None
    }
}

/// 一层行内扫描：`base` 继承自外层标记（嵌套样式），`link` 是所在链接的目标。
fn parse_inline(text: &str, base: u8, link: Option<&str>, out: &mut Vec<MdSpan>, defs: &LinkDefs) {
    let elem_start = out.len();
    let mut delims: Vec<EmphDelim> = Vec::new();
    let mut lit = String::new();
    macro_rules! flush {
        () => {
            if !lit.is_empty() {
                out.push(MdSpan {
                    text: std::mem::take(&mut lit),
                    style: base,
                    link: link.map(str::to_owned),
                });
            }
        };
    }

    let mut i = 0usize;
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        let c_len = c.len_utf8();

        // 行尾哨兵：普通正文里摘掉换行标记（行尾空格，或硬换行的那一个反斜杠），
        // 软换行输出空格、硬换行输出 `\n`；行内代码段不走这里，保留行尾原文。
        if c == SOFT_BREAK || c == HARD_BREAK {
            if c == HARD_BREAK && text[..i].ends_with('\\') {
                lit.pop();
            } else {
                while lit.ends_with(' ') {
                    lit.pop();
                }
            }
            lit.push(if c == HARD_BREAK { '\n' } else { ' ' });
            i += c_len;
            continue;
        }

        // 转义：`\` + 标点 ⇒ 字面量标点
        if c == '\\' {
            if let Some(next) = text[i + c_len..].chars().next() {
                if is_ascii_punct(next) {
                    lit.push(next);
                    i += c_len + next.len_utf8();
                    continue;
                }
            }
        }

        // HTML 实体：代码段分支自己切原文、不经过这里，所以 `` `&amp;` `` 仍是字面量
        if c == '&' {
            if let Some((decoded, consumed)) = parse_entity(&text[i..]) {
                lit.push_str(&decoded);
                i += consumed;
                continue;
            }
        }

        // 裸链接（GFM 的 autolink literal）：粘贴进来的 URL 过去只是普通文字，而别的
        // 写法都能点——同一篇里"能不能点"取决于有没有那对尖括号，这说不通。
        // 已经在链接里（`link.is_some()`）不再套一层：链接文字里的 URL 不是嵌套链接。
        if link.is_none() && url_boundary_ok(text[..i].chars().next_back()) {
            if let Some((len, dest)) = bare_url(&text[i..]) {
                flush!();
                out.push(MdSpan {
                    text: text[i..i + len].to_owned(),
                    style: base | MD_LINK,
                    link: Some(dest),
                });
                i += len;
                continue;
            }
        }

        // 代码段：任意长度的反引号串成对，内容一律字面量
        if c == '`' {
            let run = run_len(&text[i..], '`');
            if let Some(close) = find_exact_run(&text[i + run..], '`', run) {
                flush!();
                // 代码段里行尾空白/反斜杠是内容（不摘标记），软/硬换行都换成空格
                let raw = text[i + run..i + run + close].replace([SOFT_BREAK, HARD_BREAK], " ");
                out.push(MdSpan {
                    text: trim_code_backticks(&raw).to_owned(),
                    style: base | MD_CODE,
                    link: link.map(str::to_owned),
                });
                i += run + close + run;
                continue;
            }
            lit.push_str(&text[i..i + run]);
            i += run;
            continue;
        }

        // 链接 / 图片：`[标签](目标)`、`![替代](地址)`，以及引用式
        // `[标签][ref]`／`[标签][]`／`[标签]`（目标查定义表）
        if c == '[' || (c == '!' && text[i + 1..].starts_with('[')) {
            if let Some(hit) = match_link_at(text, i, defs) {
                flush!();
                if hit.is_footnote {
                    out.push(MdSpan {
                        // 先放标签：编号要按全篇**首次引用**顺序发，收尾时统一换算
                        text: hit.label.to_owned(),
                        style: base | MD_FOOTNOTE,
                        link: None,
                    });
                } else if hit.is_image {
                    // 图片的 alt 是纯文本：标签里的强调、链接、嵌套图片只贡献文字，
                    // 不继承各自的样式或目标；图片整体只指向自己的目标。
                    let mut alt_spans = Vec::new();
                    parse_inline(hit.label, 0, None, &mut alt_spans, defs);
                    out.push(MdSpan {
                        text: alt_spans.into_iter().map(|span| span.text).collect(),
                        style: base | MD_LINK | MD_IMAGE,
                        link: Some(hit.dest.clone().unwrap_or_default()),
                    });
                } else {
                    parse_inline(
                        hit.label,
                        base | MD_LINK,
                        Some(hit.dest.as_deref().unwrap_or_default()),
                        out,
                        defs,
                    );
                }
                i = hit.end;
                continue;
            }
        }

        // 自动链接 `<https://…>`（HTML 标签按字面量，不吞），但 `<br>` 这一个是换行
        if c == '<' {
            if let Some((inner, end)) = angle_at(text, i) {
                if is_urlish(inner) {
                    flush!();
                    out.push(MdSpan {
                        text: inner.to_owned(),
                        style: base | MD_LINK,
                        link: Some(inner.to_owned()),
                    });
                } else {
                    // 从 Word／Confluence／各种导出工具里最常漏出来的一个标签：
                    // 它不是样式，是**换行**，按字面量显示等于把用户的意思吃掉
                    lit.push('\n');
                }
                i = end;
                continue;
            }
        }

        // 强调 `*`/`_` 与 GFM 删除线 `~`：先按原文记下定界符串与贴边属性，整段扫完
        // 再按 CommonMark/GFM 的定界符栈统一配对。旧实现边扫边贪心配对，看不到后文：
        // `*foo**bar**baz*` 整段只成一层斜体、`**foo *bar** baz*` 找不到能与后文
        // `**` 互配的开栏；`~` 更只认 `~~`，单个 `~`、`~~~`/`~~~~` 与嵌套都不对。
        // GFM 删除线只让 1~2 个 `~` 入栈（3 个及以上整串是字面量）；`*`/`_` 任意
        // 串长都可入栈（配对时可只消耗 1 个或 2 个）。
        if matches!(c, '*' | '_' | '~') {
            let run = run_len(&text[i..], c);
            let prev = text[..i].chars().next_back();
            let next = text[i + run..].chars().next();
            let can_open = can_open_emphasis(c, prev, next);
            let can_close = can_close_emphasis(c, prev, next);
            flush!();
            let idx = out.len() - elem_start;
            out.push(MdSpan {
                text: text[i..i + run].to_owned(),
                style: base,
                link: link.map(str::to_owned),
            });
            let registers = if c == '~' { run <= 2 } else { true };
            if registers && (can_open || can_close) {
                delims.push(EmphDelim {
                    idx,
                    ch: c,
                    count: run,
                    orig: run,
                    can_open,
                    can_close,
                    active: true,
                });
            }
            i += run;
            continue;
        }

        lit.push(c);
        i += c_len;
    }
    flush!();
    if !delims.is_empty() {
        resolve_emphasis(out, elem_start, &mut delims);
    }
}

/// 一枚强调/删除线定界符串在栈里留下的记录（`idx` 相对本次 `parse_inline` 的起始位置）。
/// `orig` 保留原始串长给 CommonMark 的 rule of 3 用；`count` 是还没配掉的字符数
/// （`~` 从不部分消耗：成对即清零，失配或未配则保持原长当字面量）。
struct EmphDelim {
    idx: usize,
    ch: char,
    count: usize,
    orig: usize,
    can_open: bool,
    can_close: bool,
    active: bool,
}

/// CommonMark「强调与加粗」/ GFM 删除线的 `processEmphasis` 等价实现：
/// 从前往后找闭栏，向回找最近的、同种、仍可开栏且不受 rule of 3 禁止的串。
/// `*`/`_`：双方都剩 ≥2 个时取 2 个成粗体，否则取 1 个成斜体；配上的那一对把中间
/// **所有**样式位都或上粗/斜（嵌套按位累积），中间定界符从栈上摘掉（余下的字面星号
/// 仍留在原位并继承外层样式），两端各按剩余个数留下字面量。
/// `~`（GFM 删除线）：只有 1/2 个的串入栈，且必须两端等长才成删除线；无论配上还是
/// 因长度不等失配，都按 cmark-gfm 的 `insert` 把两端与中间定界符一起摘掉（失配时
/// 两端保持字面量，配上时中间所有样式位或上删除线）；3 个及以上整串始终是字面量。
/// 没配上的串原样保留为字面量。旧实现边扫边贪心，没有栈与 rule of 3，许多形状不符。
fn resolve_emphasis(spans: &mut Vec<MdSpan>, elem_start: usize, delims: &mut [EmphDelim]) {
    let mut closer = 0usize;
    while closer < delims.len() {
        if !delims[closer].active || !delims[closer].can_close || delims[closer].count == 0 {
            closer += 1;
            continue;
        }
        let ch = delims[closer].ch;
        let closer_can_open = delims[closer].can_open;
        let closer_orig = delims[closer].orig;
        let mut opener: Option<usize> = None;
        for oi in (0..closer).rev() {
            if !delims[oi].active || delims[oi].count == 0 || delims[oi].ch != ch {
                continue;
            }
            if !delims[oi].can_open {
                continue;
            }
            // rule of 3：两串都能当开/闭栏时，若它们的**原始**长度和是 3 的倍数，
            // 而闭栏自身长度不是 3 的倍数，则不许互配（`**foo*bar*` 里 `**` 不能
            // 被 `*` 收口，`*foo*bar*` 却可以）。
            let odd_match = (closer_can_open || delims[oi].can_close)
                && !closer_orig.is_multiple_of(3)
                && (delims[oi].orig + closer_orig).is_multiple_of(3);
            if !odd_match {
                opener = Some(oi);
                break;
            }
        }
        let Some(oi) = opener else {
            // 找不到开栏：这个闭栏以后也不会再配到更靠前的开栏；若它自己还能开栏
            // 就留在栈上当开栏候选，否则直接摘掉。
            if !closer_can_open {
                delims[closer].active = false;
            }
            closer += 1;
            continue;
        };
        let open_rel = delims[oi].idx;
        let close_rel = delims[closer].idx;
        if ch == '~' {
            // GFM 删除线：等长才成立；长度不等时 cmark-gfm 也会把这一对及中间的
            // 定界符一起从栈上摘掉（但两端保留字面量、别处不再拿它们配对）。
            if delims[oi].orig == delims[closer].orig {
                let open_idx = elem_start + open_rel;
                let close_idx = elem_start + close_rel;
                for span in &mut spans[open_idx + 1..close_idx] {
                    span.style |= MD_STRIKE;
                }
                delims[oi].count = 0;
                delims[closer].count = 0;
            }
            delims[oi].active = false;
            delims[closer].active = false;
            for d in delims.iter_mut() {
                if d.active && d.idx > open_rel && d.idx < close_rel {
                    d.active = false;
                }
            }
            closer += 1;
            continue;
        }
        let use_delims = if delims[oi].count >= 2 && delims[closer].count >= 2 {
            2
        } else {
            1
        };
        let style = if use_delims == 2 { MD_BOLD } else { MD_ITALIC };
        delims[oi].count -= use_delims;
        delims[closer].count -= use_delims;
        let open_idx = elem_start + open_rel;
        let close_idx = elem_start + close_rel;
        for span in &mut spans[open_idx + 1..close_idx] {
            span.style |= style;
        }
        for d in delims.iter_mut() {
            if d.active && d.idx > open_rel && d.idx < close_rel {
                d.active = false;
            }
        }
        if delims[oi].count == 0 {
            delims[oi].active = false;
        }
        if delims[closer].count == 0 {
            delims[closer].active = false;
            closer += 1;
        }
    }
    for d in delims.iter() {
        spans[elem_start + d.idx].text = if d.count == 0 {
            String::new()
        } else {
            d.ch.to_string().repeat(d.count)
        };
    }
    let tail: Vec<MdSpan> = spans
        .drain(elem_start..)
        .filter(|s| !s.text.is_empty())
        .collect();
    spans.extend(tail);
}

/// 强调记号的**贴边**（flanking）判据要用到的"标点"＝CommonMark 0.31.2 的
/// "Unicode punctuation character"：ASCII 标点，或 Unicode 通用类别 P（标点）/S（符号）
/// 里的任意字符（cmark-gfm 走 utf8proc，commonmark.js 用 `/\p{P}\p{S}/u`）。
/// 对拍基准＝GitHub 自己的 `/markdown`（cmark-gfm）：`是**“重点”**的部分`、
/// `foo_bar_baz`、`_词界_斜`、`正文收窄**，不是放开**` 在 GitHub 上**全是字面量**，
/// 而 `定案的**收窄**，不是放开` 里那对 `**` 前后都是汉字 ⇒ GitHub 给出 `<strong>收窄</strong>`。
/// 标准库没有通用类别表，这里放一张由 Node 22 的 `/\p{P}|\p{S}/u` 枚举出的非 ASCII
/// 码点区间表（ASCII 走 `is_ascii_punctuation` 快路径），二分查找。旧实现只列了
/// 手写的 ASCII + 部分 CJK 标点子集，漏掉的 `«`、`–`、`¡`、`¿`、`„`、`©`、`°`、`←`、
/// `〔〕`、`•`、`€`、`±`、`×` 等让 `a*–b–*`、`foo*«bar»*` 这类文本被误渲染成斜体
/// （commonmark.js 对拍 25 例中 20 例不符）。
fn is_emphasis_punct(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    let cp = c as u32;
    let idx = UNICODE_PUNCT_SYMBOL_RANGES.partition_point(|&(lo, _)| lo <= cp);
    idx > 0 && cp <= UNICODE_PUNCT_SYMBOL_RANGES[idx - 1].1
}

/// Unicode 通用类别 P/S 的非 ASCII 码点区间（升序、互不相交）；表由 Node 22 的
/// `/\p{P}|\p{S}/u` 在 U+0080..U+10FFFF 上逐码点枚举生成，请勿手改。
#[rustfmt::skip]
const UNICODE_PUNCT_SYMBOL_RANGES: &[(u32, u32)] = &[
        (0x00A1, 0x00A9),         (0x00AB, 0x00AC),         (0x00AE, 0x00B1),         (0x00B4, 0x00B4),
        (0x00B6, 0x00B8),         (0x00BB, 0x00BB),         (0x00BF, 0x00BF),         (0x00D7, 0x00D7),
        (0x00F7, 0x00F7),         (0x02C2, 0x02C5),         (0x02D2, 0x02DF),         (0x02E5, 0x02EB),
        (0x02ED, 0x02ED),         (0x02EF, 0x02FF),         (0x0375, 0x0375),         (0x037E, 0x037E),
        (0x0384, 0x0385),         (0x0387, 0x0387),         (0x03F6, 0x03F6),         (0x0482, 0x0482),
        (0x055A, 0x055F),         (0x0589, 0x058A),         (0x058D, 0x058F),         (0x05BE, 0x05BE),
        (0x05C0, 0x05C0),         (0x05C3, 0x05C3),         (0x05C6, 0x05C6),         (0x05F3, 0x05F4),
        (0x0606, 0x060F),         (0x061B, 0x061B),         (0x061D, 0x061F),         (0x066A, 0x066D),
        (0x06D4, 0x06D4),         (0x06DE, 0x06DE),         (0x06E9, 0x06E9),         (0x06FD, 0x06FE),
        (0x0700, 0x070D),         (0x07F6, 0x07F9),         (0x07FE, 0x07FF),         (0x0830, 0x083E),
        (0x085E, 0x085E),         (0x0888, 0x0888),         (0x0964, 0x0965),         (0x0970, 0x0970),
        (0x09F2, 0x09F3),         (0x09FA, 0x09FB),         (0x09FD, 0x09FD),         (0x0A76, 0x0A76),
        (0x0AF0, 0x0AF1),         (0x0B70, 0x0B70),         (0x0BF3, 0x0BFA),         (0x0C77, 0x0C77),
        (0x0C7F, 0x0C7F),         (0x0C84, 0x0C84),         (0x0D4F, 0x0D4F),         (0x0D79, 0x0D79),
        (0x0DF4, 0x0DF4),         (0x0E3F, 0x0E3F),         (0x0E4F, 0x0E4F),         (0x0E5A, 0x0E5B),
        (0x0F01, 0x0F17),         (0x0F1A, 0x0F1F),         (0x0F34, 0x0F34),         (0x0F36, 0x0F36),
        (0x0F38, 0x0F38),         (0x0F3A, 0x0F3D),         (0x0F85, 0x0F85),         (0x0FBE, 0x0FC5),
        (0x0FC7, 0x0FCC),         (0x0FCE, 0x0FDA),         (0x104A, 0x104F),         (0x109E, 0x109F),
        (0x10FB, 0x10FB),         (0x1360, 0x1368),         (0x1390, 0x1399),         (0x1400, 0x1400),
        (0x166D, 0x166E),         (0x169B, 0x169C),         (0x16EB, 0x16ED),         (0x1735, 0x1736),
        (0x17D4, 0x17D6),         (0x17D8, 0x17DB),         (0x1800, 0x180A),         (0x1940, 0x1940),
        (0x1944, 0x1945),         (0x19DE, 0x19FF),         (0x1A1E, 0x1A1F),         (0x1AA0, 0x1AA6),
        (0x1AA8, 0x1AAD),         (0x1B4E, 0x1B4F),         (0x1B5A, 0x1B6A),         (0x1B74, 0x1B7F),
        (0x1BFC, 0x1BFF),         (0x1C3B, 0x1C3F),         (0x1C7E, 0x1C7F),         (0x1CC0, 0x1CC7),
        (0x1CD3, 0x1CD3),         (0x1FBD, 0x1FBD),         (0x1FBF, 0x1FC1),         (0x1FCD, 0x1FCF),
        (0x1FDD, 0x1FDF),         (0x1FED, 0x1FEF),         (0x1FFD, 0x1FFE),         (0x2010, 0x2027),
        (0x2030, 0x205E),         (0x207A, 0x207E),         (0x208A, 0x208E),         (0x20A0, 0x20C1),
        (0x2100, 0x2101),         (0x2103, 0x2106),         (0x2108, 0x2109),         (0x2114, 0x2114),
        (0x2116, 0x2118),         (0x211E, 0x2123),         (0x2125, 0x2125),         (0x2127, 0x2127),
        (0x2129, 0x2129),         (0x212E, 0x212E),         (0x213A, 0x213B),         (0x2140, 0x2144),
        (0x214A, 0x214D),         (0x214F, 0x214F),         (0x218A, 0x218B),         (0x2190, 0x2429),
        (0x2440, 0x244A),         (0x249C, 0x24E9),         (0x2500, 0x2775),         (0x2794, 0x2B73),
        (0x2B76, 0x2BFF),         (0x2CE5, 0x2CEA),         (0x2CF9, 0x2CFC),         (0x2CFE, 0x2CFF),
        (0x2D70, 0x2D70),         (0x2E00, 0x2E2E),         (0x2E30, 0x2E5D),         (0x2E80, 0x2E99),
        (0x2E9B, 0x2EF3),         (0x2F00, 0x2FD5),         (0x2FF0, 0x2FFF),         (0x3001, 0x3004),
        (0x3008, 0x3020),         (0x3030, 0x3030),         (0x3036, 0x3037),         (0x303D, 0x303F),
        (0x309B, 0x309C),         (0x30A0, 0x30A0),         (0x30FB, 0x30FB),         (0x3190, 0x3191),
        (0x3196, 0x319F),         (0x31C0, 0x31E5),         (0x31EF, 0x31EF),         (0x3200, 0x321E),
        (0x322A, 0x3247),         (0x3250, 0x3250),         (0x3260, 0x327F),         (0x328A, 0x32B0),
        (0x32C0, 0x33FF),         (0x4DC0, 0x4DFF),         (0xA490, 0xA4C6),         (0xA4FE, 0xA4FF),
        (0xA60D, 0xA60F),         (0xA673, 0xA673),         (0xA67E, 0xA67E),         (0xA6F2, 0xA6F7),
        (0xA700, 0xA716),         (0xA720, 0xA721),         (0xA789, 0xA78A),         (0xA828, 0xA82B),
        (0xA836, 0xA839),         (0xA874, 0xA877),         (0xA8CE, 0xA8CF),         (0xA8F8, 0xA8FA),
        (0xA8FC, 0xA8FC),         (0xA92E, 0xA92F),         (0xA95F, 0xA95F),         (0xA9C1, 0xA9CD),
        (0xA9DE, 0xA9DF),         (0xAA5C, 0xAA5F),         (0xAA77, 0xAA79),         (0xAADE, 0xAADF),
        (0xAAF0, 0xAAF1),         (0xAB5B, 0xAB5B),         (0xAB6A, 0xAB6B),         (0xABEB, 0xABEB),
        (0xFB29, 0xFB29),         (0xFBB2, 0xFBD2),         (0xFD3E, 0xFD4F),         (0xFD90, 0xFD91),
        (0xFDC8, 0xFDCF),         (0xFDFC, 0xFDFF),         (0xFE10, 0xFE19),         (0xFE30, 0xFE52),
        (0xFE54, 0xFE66),         (0xFE68, 0xFE6B),         (0xFF01, 0xFF0F),         (0xFF1A, 0xFF20),
        (0xFF3B, 0xFF40),         (0xFF5B, 0xFF65),         (0xFFE0, 0xFFE6),         (0xFFE8, 0xFFEE),
        (0xFFFC, 0xFFFD),         (0x10100, 0x10102),         (0x10137, 0x1013F),         (0x10179, 0x10189),
        (0x1018C, 0x1018E),         (0x10190, 0x1019C),         (0x101A0, 0x101A0),         (0x101D0, 0x101FC),
        (0x1039F, 0x1039F),         (0x103D0, 0x103D0),         (0x1056F, 0x1056F),         (0x10857, 0x10857),
        (0x10877, 0x10878),         (0x1091F, 0x1091F),         (0x1093F, 0x1093F),         (0x10A50, 0x10A58),
        (0x10A7F, 0x10A7F),         (0x10AC8, 0x10AC8),         (0x10AF0, 0x10AF6),         (0x10B39, 0x10B3F),
        (0x10B99, 0x10B9C),         (0x10D6E, 0x10D6E),         (0x10D8E, 0x10D8F),         (0x10EAD, 0x10EAD),
        (0x10ED0, 0x10ED8),         (0x10F55, 0x10F59),         (0x10F86, 0x10F89),         (0x11047, 0x1104D),
        (0x110BB, 0x110BC),         (0x110BE, 0x110C1),         (0x11140, 0x11143),         (0x11174, 0x11175),
        (0x111C5, 0x111C8),         (0x111CD, 0x111CD),         (0x111DB, 0x111DB),         (0x111DD, 0x111DF),
        (0x11238, 0x1123D),         (0x112A9, 0x112A9),         (0x113D4, 0x113D5),         (0x113D7, 0x113D8),
        (0x1144B, 0x1144F),         (0x1145A, 0x1145B),         (0x1145D, 0x1145D),         (0x114C6, 0x114C6),
        (0x115C1, 0x115D7),         (0x11641, 0x11643),         (0x11660, 0x1166C),         (0x116B9, 0x116B9),
        (0x1173C, 0x1173F),         (0x1183B, 0x1183B),         (0x11944, 0x11946),         (0x119E2, 0x119E2),
        (0x11A3F, 0x11A46),         (0x11A9A, 0x11A9C),         (0x11A9E, 0x11AA2),         (0x11B00, 0x11B09),
        (0x11BE1, 0x11BE1),         (0x11C41, 0x11C45),         (0x11C70, 0x11C71),         (0x11EF7, 0x11EF8),
        (0x11F43, 0x11F4F),         (0x11FD5, 0x11FF1),         (0x11FFF, 0x11FFF),         (0x12470, 0x12474),
        (0x12FF1, 0x12FF2),         (0x16A6E, 0x16A6F),         (0x16AF5, 0x16AF5),         (0x16B37, 0x16B3F),
        (0x16B44, 0x16B45),         (0x16D6D, 0x16D6F),         (0x16E97, 0x16E9A),         (0x16FE2, 0x16FE2),
        (0x1BC9C, 0x1BC9C),         (0x1BC9F, 0x1BC9F),         (0x1CC00, 0x1CCEF),         (0x1CCFA, 0x1CCFC),
        (0x1CD00, 0x1CEB3),         (0x1CEBA, 0x1CED0),         (0x1CEE0, 0x1CEF0),         (0x1CF50, 0x1CFC3),
        (0x1D000, 0x1D0F5),         (0x1D100, 0x1D126),         (0x1D129, 0x1D164),         (0x1D16A, 0x1D16C),
        (0x1D183, 0x1D184),         (0x1D18C, 0x1D1A9),         (0x1D1AE, 0x1D1EA),         (0x1D200, 0x1D241),
        (0x1D245, 0x1D245),         (0x1D300, 0x1D356),         (0x1D6C1, 0x1D6C1),         (0x1D6DB, 0x1D6DB),
        (0x1D6FB, 0x1D6FB),         (0x1D715, 0x1D715),         (0x1D735, 0x1D735),         (0x1D74F, 0x1D74F),
        (0x1D76F, 0x1D76F),         (0x1D789, 0x1D789),         (0x1D7A9, 0x1D7A9),         (0x1D7C3, 0x1D7C3),
        (0x1D800, 0x1D9FF),         (0x1DA37, 0x1DA3A),         (0x1DA6D, 0x1DA74),         (0x1DA76, 0x1DA83),
        (0x1DA85, 0x1DA8B),         (0x1E14F, 0x1E14F),         (0x1E2FF, 0x1E2FF),         (0x1E5FF, 0x1E5FF),
        (0x1E95E, 0x1E95F),         (0x1ECAC, 0x1ECAC),         (0x1ECB0, 0x1ECB0),         (0x1ED2E, 0x1ED2E),
        (0x1EEF0, 0x1EEF1),         (0x1F000, 0x1F02B),         (0x1F030, 0x1F093),         (0x1F0A0, 0x1F0AE),
        (0x1F0B1, 0x1F0BF),         (0x1F0C1, 0x1F0CF),         (0x1F0D1, 0x1F0F5),         (0x1F10D, 0x1F1AD),
        (0x1F1E6, 0x1F202),         (0x1F210, 0x1F23B),         (0x1F240, 0x1F248),         (0x1F250, 0x1F251),
        (0x1F260, 0x1F265),         (0x1F300, 0x1F6D8),         (0x1F6DC, 0x1F6EC),         (0x1F6F0, 0x1F6FC),
        (0x1F700, 0x1F7D9),         (0x1F7E0, 0x1F7EB),         (0x1F7F0, 0x1F7F0),         (0x1F800, 0x1F80B),
        (0x1F810, 0x1F847),         (0x1F850, 0x1F859),         (0x1F860, 0x1F887),         (0x1F890, 0x1F8AD),
        (0x1F8B0, 0x1F8BB),         (0x1F8C0, 0x1F8C1),         (0x1F8D0, 0x1F8D8),         (0x1F900, 0x1FA57),
        (0x1FA60, 0x1FA6D),         (0x1FA70, 0x1FA7C),         (0x1FA80, 0x1FA8A),         (0x1FA8E, 0x1FAC6),
        (0x1FAC8, 0x1FAC8),         (0x1FACD, 0x1FADC),         (0x1FADF, 0x1FAEA),         (0x1FAEF, 0x1FAF8),
        (0x1FB00, 0x1FB92),         (0x1FB94, 0x1FBEF),         (0x1FBFA, 0x1FBFA),
];

/// 行首／行尾按 CommonMark 的规定算空白。
fn flank_ws(c: Option<char>) -> bool {
    match c {
        None => true,
        Some(c) => c.is_whitespace(),
    }
}
fn flank_punct(c: Option<char>) -> bool {
    c.is_some_and(is_emphasis_punct)
}

/// 记号串能否**开栏**：`*`／`~` 只要左贴边；`_` 按 CommonMark 的 `scanDelims` 还要求
/// 「不右贴边，或左侧紧邻标点」（词内 `_` 不开样式，所以 `foo_bar_baz` 与 `_词界_斜`
/// 保持字面量；而两侧都是标点、例如 `._.` 这种 `_` 仍可开闭栏）。
fn can_open_emphasis(c: char, prev: Option<char>, next: Option<char>) -> bool {
    let left = !flank_ws(next) && (!flank_punct(next) || flank_ws(prev) || flank_punct(prev));
    if !left {
        return false;
    }
    if c == '_' {
        let right = !flank_ws(prev) && (!flank_punct(prev) || flank_ws(next) || flank_punct(next));
        !right || flank_punct(prev)
    } else {
        true
    }
}

/// 记号串能否**闭栏**（镜像判据；`_` 同样禁词内，除非右侧紧邻标点）。
fn can_close_emphasis(c: char, prev: Option<char>, next: Option<char>) -> bool {
    let right = !flank_ws(prev) && (!flank_punct(prev) || flank_ws(next) || flank_punct(next));
    if !right {
        return false;
    }
    if c == '_' {
        let left = !flank_ws(next) && (!flank_punct(next) || flank_ws(prev) || flank_punct(prev));
        !left || flank_punct(next)
    } else {
        true
    }
}

/// 从串首数连续同字符的长度。
fn run_len(s: &str, c: char) -> usize {
    s.chars().take_while(|&x| x == c).count()
}

/// 在 `s` 中找第一个长度**恰好等于** `len` 的 `c` 串，返回其起始字节偏移。
///
/// 行内代码段的闭合反引号串必须与开串等长：更长的串不能拆一半来收口，更短的
/// 也不行；`find_bracket` 跳过代码段时用同一判据，免得标签扫描与行内解析分叉。
fn find_exact_run(s: &str, c: char, len: usize) -> Option<usize> {
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next()?;
        if ch == c {
            let run = run_len(&s[i..], c);
            if run == len {
                return Some(i);
            }
            i += run * c.len_utf8();
        } else {
            i += ch.len_utf8();
        }
    }
    None
}

/// `[` 之后找配对的 `]`（按嵌套深度），返回其字节偏移。
///
/// 反斜杠转义与行内代码段里的方括号都是字面内容：`\]` 不闭合标签，行内代码段
/// （与行内解析同一套 `run_len`/`find_exact_run` 配对）里的 `]` 也不闭合；未闭合的
/// 反引号串按字面量留在标签里继续找 `]`，不会吞掉后面的真实闭合。
fn find_bracket(s: &str) -> Option<usize> {
    let mut depth = 1usize;
    let mut i = 0usize;
    while i < s.len() {
        let ch = s[i..].chars().next()?;
        match ch {
            '\\' => {
                i += ch.len_utf8();
                if i < s.len() {
                    let next = s[i..].chars().next()?;
                    i += next.len_utf8();
                }
            }
            '`' => {
                let run = run_len(&s[i..], '`');
                if let Some(close) = find_exact_run(&s[i + run..], '`', run) {
                    i += run + close + run;
                } else {
                    i += run;
                }
            }
            '<' => {
                if let Some((_, end)) = angle_at(s, i) {
                    i = end;
                } else {
                    i += 1;
                }
            }
            '[' => {
                depth += 1;
                i += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => {
                i += ch.len_utf8();
            }
        }
    }
    None
}

/// 行内链接语法里的“空白”：空格、Tab、行尾（LF/CR 与内部软/硬换行哨兵）。CommonMark 的
/// 分隔只认这些；NBSP、全角空格不是空白，属于裸目标内容或普通文字。
fn is_link_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | SOFT_BREAK | HARD_BREAK)
}

/// `(` 已剥掉之后，找配对的 `)`，返回其字节偏移。
///
/// 先按 CommonMark 的形状取出目标与可选标题，再找链接自己的收口：
/// 尖括号目标 `<…>` 里的 `)` 属于路径（不是层级）；引号标题 `"…"`/`'…'` 里的
/// `)` 属于标题；无标题时裸目标只按**未转义**的平衡括号数层级：`\)`/`\(` 是目标
/// 内容的字面标点，不算层级也不收口，`\>` 在尖括号目标里同样不是收口。
/// 标题必须与目标用空白分隔（`<a b>"t"` 不是链接）；括号标题里不允许未转义的
/// `(`（`(ti(t)le)` 整条不成链，`(ti\)tle)` 合法）。
/// 裸目标到空格或 ASCII 控制字符（含行尾与软换行哨兵）即止，且括号必须平衡——
/// 空格出现在平衡括号内部也算非法（`a(b c)` 不成链、`a(b\u{A0}c)` 合法）；
/// 尖括号目标不能含行尾（`<a\nb>` 不成链）。分隔只认 [`is_link_ws`]，不认 NBSP。
/// 旧实现把所有 `)` 一律当层级，于是带 `)` 的本地路径整条不成链、带 `)` 的标题
/// 让链接提前收口并留下 `")` 尾巴；`a\)b` 更是把目标截成 `a\` 并泄漏 `b)`。
/// 改前还按 `char::is_whitespace()` 裁空白、在括号深度里吞空格、不拒控制字符，
/// 把 NBSP/全角空格误当分隔、`a(b c)` 吞成半截目标 `a(b`、`a\x01b` 放行成链。
fn find_paren(s: &str) -> Option<usize> {
    let mut i = 0usize;
    while let Some(c) = s[i..].chars().next() {
        if !is_link_ws(c) {
            break;
        }
        i += c.len_utf8();
    }
    if s[i..].starts_with('<') {
        let end = find_angle_close(&s[i + 1..])?;
        i += 1 + end + 1;
    } else {
        let mut depth = 0usize;
        while i < s.len() {
            let Some(c) = s[i..].chars().next() else {
                break;
            };
            if c == '\\' {
                // 被转义的 ASCII 标点（特别是 `\(`/`\)`）是目标内容的字面字符，
                // 不参与括号层级；非标点前的 `\` 只是普通字符，留给下一轮判断。
                i += c.len_utf8();
                if let Some(escaped) = s[i..].chars().next() {
                    if is_ascii_punct(escaped) {
                        i += escaped.len_utf8();
                    }
                }
                continue;
            }
            if c == '(' {
                depth += 1;
            } else if c == ')' {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            } else if c == ' ' || c.is_ascii_control() {
                // 裸目标不能含空格或 ASCII 控制字符（含行尾与软换行哨兵）；遇之即止，
                // 后面只能接空白/标题；若此时括号还没闭合，整条链接非法。
                break;
            }
            i += c.len_utf8();
        }
        if depth != 0 {
            return None;
        }
    }
    let mut separated = false;
    while let Some(c) = s[i..].chars().next() {
        if !is_link_ws(c) {
            break;
        }
        separated = true;
        i += c.len_utf8();
    }
    let c = s[i..].chars().next()?;
    match c {
        ')' => Some(i),
        // 标题必须与目标用空白分隔（规范：两者同时出现时必须有空格/Tab/换行）；
        // `[x](<a b>"title")` 这种紧贴的写法不是链接。
        c if c == '"' || c == '\'' => {
            if !separated {
                return None;
            }
            let quote = c;
            i += quote.len_utf8();
            let mut closed = false;
            while i < s.len() {
                let ch = s[i..].chars().next()?;
                if ch == '\\' {
                    i += ch.len_utf8();
                    if i < s.len() {
                        let escaped = s[i..].chars().next()?;
                        i += escaped.len_utf8();
                    }
                    continue;
                }
                i += ch.len_utf8();
                if ch == quote {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return None;
            }
            while let Some(w) = s[i..].chars().next() {
                if !is_link_ws(w) {
                    break;
                }
                i += w.len_utf8();
            }
            match s[i..].chars().next() {
                Some(')') => Some(i),
                _ => None,
            }
        }
        '(' => {
            if !separated {
                return None;
            }
            // 括号标题不能含未转义的 `(` 或 `)`（转义的 `\(`/`\)` 是标题内容）；
            // 旧实现按 title_depth 计嵌套，把 `[x](/url (ti(t)le))` 当合法标题。
            i += 1;
            while i < s.len() {
                let ch = s[i..].chars().next()?;
                match ch {
                    '\\' => {
                        i += ch.len_utf8();
                        if let Some(escaped) = s[i..].chars().next() {
                            i += escaped.len_utf8();
                        }
                    }
                    '(' => return None,
                    ')' => {
                        i += ch.len_utf8();
                        while let Some(w) = s[i..].chars().next() {
                            if !is_link_ws(w) {
                                break;
                            }
                            i += w.len_utf8();
                        }
                        return match s[i..].chars().next() {
                            Some(')') => Some(i),
                            _ => None,
                        };
                    }
                    _ => i += ch.len_utf8(),
                }
            }
            None
        }
        _ => None,
    }
}

/// 在尖括号目标的 `<` 之后找收口的 `>`（返回其字节偏移）：`\>` 是被转义的目标
/// 内容不是收口；未转义的 `<` 或行尾（LF/CR/软换行哨兵）都使尖括号目标非法
/// （CommonMark 不允许里面出现未转义尖括号或换行），整条链接退回字面量。
fn find_angle_close(s: &str) -> Option<usize> {
    let mut i = 0usize;
    while i < s.len() {
        let c = s[i..].chars().next()?;
        match c {
            '\\' => {
                i += c.len_utf8();
                if let Some(next) = s[i..].chars().next() {
                    if is_ascii_punct(next) {
                        i += next.len_utf8();
                    }
                }
            }
            '<' => return None,
            '>' => return Some(i),
            '\n' | '\r' | SOFT_BREAK | HARD_BREAK => return None,
            _ => i += c.len_utf8(),
        }
    }
    None
}

/// 链接目标正文的转义与实体**一遍左到右**解开（CommonMark 口径）：`\` 后紧跟
/// ASCII 标点时取字面标点且不再触发实体（`\&amp;` → `&amp;`），非标点前的 `\`
/// 原样保留（`foo\bar` 仍是 `foo\bar`）；`&…;` 按 [`parse_entity`] 解码。
/// 旧实现只调 `decode_entities`，`foo\)\:` 里的反斜杠全部留在目标里。
fn decode_destination(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let c = rest.chars().next().unwrap();
        if c == '\\' {
            if let Some(next) = rest[1..].chars().next() {
                if is_ascii_punct(next) {
                    out.push(next);
                    rest = &rest[1 + next.len_utf8()..];
                    continue;
                }
            }
        } else if c == '&' {
            if let Some((decoded, consumed)) = parse_entity(rest) {
                out.push_str(&decoded);
                rest = &rest[consumed..];
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// `(https://a "标题")` → `Some("https://a")`；空目标 ⇒ `None`（按字面量）。
/// 尖括号目标 `(<C:/My Docs/a.md> "标题")` → `Some("C:/My Docs/a.md")`：
/// 括号内空白属于目标本身，`>` 后的标题忽略。
///
/// 目标里的转义与实体都要解开：`?a=1&amp;b=2` 是真 `&`，`foo\)\:` 是真 `foo):`；
/// 不解开点出去的是错地址或带反斜杠的坏路径。
///
/// 分隔与裁剪只认链接空白 [`is_link_ws`]（空格/Tab/行尾/软硬换行哨兵），不认 NBSP、
/// 全角空格——它们在裸目标里是普通字符（`[x](a\u{00A0}b)` 的目标整段含 NBSP）。
fn link_dest(raw: &str) -> Option<String> {
    let t = raw.trim_matches(is_link_ws);
    if let Some(inner) = t.strip_prefix('<') {
        // 尖括号目标到第一个未转义的 `>` 收口：里面允许空白（带空格的本地路径
        // 很常见）与括号，不能按空白切首段。`>` 之后只能是可选标题，本解析器
        // 不保存 tooltip，直接忽略；缺闭尖括号或出现未转义 `<` 按非法目标处理。
        let end = find_angle_close(inner)?;
        let dest = &inner[..end];
        // [x](<>) 是合法链接，只是目标为空；带未转义小于号/缺闭尖括号的仍按非法处理。
        return Some(decode_destination(dest));
    }
    let head = t
        .split(|c: char| c == ' ' || c.is_ascii_control())
        .next()
        .unwrap_or("");
    Some(decode_destination(head))
}

/// 引用式链接的目标：`[标签][ref]`、`[标签][]`（省略 ref＝标签自己就是引用）、
/// `[标签]`（shortcut）。返回（目标，**标签右括号之后**还要再吃掉多少字节）。
/// 查不到定义 ⇒ `None`——那对括号按字面量留着，**不猜**（写了 `[x]` 但没定义，
/// 用户看得见原样，比给个断链好）。
///
/// 后面紧跟的 `[ref]` 按**链接标签**文法解析（[`link_label_end`]）：含未转义 `[`
/// 或超过 999 字符就不算标签，此时退回 shortcut（`[文字]` 自己去查定义、不消费
/// 后面的方括号）；语法上成立但查不到定义的 `[ref]` 仍会挡住 shortcut（CommonMark）。
fn reference_dest(after: &str, label: &str, defs: &LinkDefs) -> Option<(String, usize)> {
    if let Some(rest) = after.strip_prefix('[') {
        if let Some(close) = link_label_end(rest) {
            let cited = &rest[..close];
            let extra = close + 2;
            // `[标签][]` 空 ref：拿标签去查；否则查 cited（只含空白的 cited 不会匹配任何定义）
            let key = if cited.is_empty() { label } else { cited };
            return Some((defs.get(&normalize_label(key))?.to_owned(), extra));
        }
    }
    Some((defs.get(&normalize_label(label))?.to_owned(), 0))
}

/// 裸 URL 的左边界：前面是字母数字或 URL 里常见的连接符 ⇒ 那是更大的一个词，不是链接起点
/// （`mywww.example.com` 不许切出 `www.example.com`）。中文这类非 ASCII 字符算边界——
/// 「见https://x.com/a」里那个链接该认出来，中文用户粘贴时常常不带空格。
fn url_boundary_ok(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => {
            !(c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '.' | '_' | '-' | '/' | '+' | ':' | ';' | '?' | '&' | '%' | '#' | '@'
                ))
        }
    }
}

/// 裸 URL 的字面量（GFM autolink literal 的子集）：`http(s)://…` 与 `www.….xx…`。
/// 返回（显示文本的字节长，链接目标）。三条口径：
///
/// * 本体只走 **ASCII 可打印**字符——「见 https://x.com/a，谢谢」那个 `，` 必须收尾，
///   中文正文里粘 URL 的人不会替你把标点转义；
/// * 行尾裁剪按 GFM 的 extended autolink path validation 反复向里收：行尾的
///   `?` `!` `.` `,` `:` `*` `_` `~` 不算进链接；仅在以 `)` 收尾时按整串左右括号
///   总数裁掉多出来的右括号（不在结尾的 `)` 照常保留）；以 `;` 收尾且形似实体引用
///   （`&` + 一个以上字母数字 + `;`）时把整段 `&…;` 排除在链接外；
/// * `www.` 没有 scheme，交出去的目标补 `https://`（点开的必须是能打开的地址），
///   但**显示文本保持原样**。
fn bare_url(s: &str) -> Option<(usize, String)> {
    let has_scheme = s.starts_with("http://") || s.starts_with("https://");
    if !has_scheme && !s.starts_with("www.") {
        return None;
    }
    let mut end = 0usize;
    while end < s.len() {
        let c = s[end..].chars().next()?;
        if !c.is_ascii()
            || c.is_whitespace()
            || matches!(c, '<' | '>' | '"' | '\'' | '`' | '[' | ']' | '{' | '}')
        {
            break;
        }
        end += c.len_utf8();
    }
    // 本体到这里全是 ASCII（非 ASCII 已 break），按字节回退安全。GFM 的行尾校验
    // 是反复向里收的：去掉一个标点、括号或实体尾巴后，新的行尾继续接受同一套判据。
    loop {
        let &last = s.as_bytes()[..end].last()?;
        match last {
            b'?' | b'!' | b'.' | b',' | b':' | b'*' | b'_' | b'~' => end -= 1,
            b')' => {
                let body = &s.as_bytes()[..end];
                let closes = body.iter().filter(|&&b| b == b')').count();
                let opens = body.iter().filter(|&&b| b == b'(').count();
                if closes > opens {
                    end -= 1;
                } else {
                    break;
                }
            }
            b';' => {
                // `&` + 一个以上字母数字 + `;` 形似实体引用 ⇒ 整段 `&…;` 排除
                let mut amp = end - 1;
                while amp > 0 && s.as_bytes()[amp - 1].is_ascii_alphanumeric() {
                    amp -= 1;
                }
                if amp < end - 1 && amp > 0 && s.as_bytes()[amp - 1] == b'&' {
                    end = amp - 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    if end == 0 {
        return None;
    }
    let literal = &s[..end];
    let host = if has_scheme {
        literal.split_once("://")?.1
    } else {
        // P460：行尾句点的回退能把本体削到比 `www.` 还短（正文里单写 `www.` ⇒ `www`），
        // 那时它根本不是域名。旧写法 `&literal[4..]` 是按"进来时一定以 `www.` 开头"推的，
        // 那句只对**回退前的 `end`** 成立 ⇒ 越界 panic 炸掉整篇解析。`strip_prefix`
        // 把这条前提写回它该在的位置：削短了就 None，这串原样留在正文。
        literal.strip_prefix("www.")?
    };
    if host.is_empty() {
        return None;
    }
    if !has_scheme && !host.split('/').next().unwrap_or("").contains('.') {
        return None; // `www.x` 不是域名
    }
    let dest = if has_scheme {
        literal.to_owned()
    } else {
        format!("https://{literal}")
    };
    // 目标里的实体要解开（与 `[文字](url)` 同一口径）：`?a=1&amp;b=2` 写成 URL 时是真 `&`
    Some((end, decode_entities(&dest)))
}

/// 自动链接判据：已知 scheme + 无空白。
fn is_urlish(s: &str) -> bool {
    !s.chars().any(char::is_whitespace)
        && (s.starts_with("http://")
            || s.starts_with("https://")
            || s.starts_with("ftp://")
            || s.starts_with("mailto:")
            || s.starts_with("file://"))
}

fn is_ascii_punct(c: char) -> bool {
    matches!(
        c,
        '!' | '"'
            | '#'
            | '$'
            | '%'
            | '&'
            | '\''
            | '('
            | ')'
            | '*'
            | '+'
            | ','
            | '-'
            | '.'
            | '/'
            | ':'
            | ';'
            | '<'
            | '='
            | '>'
            | '?'
            | '@'
            | '['
            | '\\'
            | ']'
            | '^'
            | '_'
            | '`'
            | '{'
            | '|'
            | '}'
            | '~'
    )
}

/// 代码段内容：CommonMark 规定首尾都是空格且内容**不全由空格组成**时，首尾各剥一个
/// 空格（`` ` x ` `` → `x`，`` `   ` `` 三个空格原样保留）。旧实现只看 len>2 与首尾空格，
/// 三个及以上全空格的代码段被误剥成少两个空格。
fn trim_code_backticks(body: &str) -> &str {
    if body.len() >= 2
        && body.starts_with(' ')
        && body.ends_with(' ')
        && body.chars().any(|c| c != ' ')
    {
        &body[1..body.len() - 1]
    } else {
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans_text(spans: &[MdSpan]) -> String {
        spans.iter().map(|s| s.text.as_str()).collect()
    }

    /// 引用块的读数＝（深度，`子块型:正文` 逐条）——测试既盯形状也盯正文。
    fn quote_reading(block: &MdBlock) -> (usize, Vec<(&'static str, String)>) {
        let MdBlock::Quote { depth, blocks } = block else {
            panic!("期望引用块：{block:?}");
        };
        (
            *depth,
            blocks
                .iter()
                .map(|b| match b {
                    MdBlock::Paragraph { spans } => ("paragraph", spans_text(spans)),
                    MdBlock::Heading { spans, .. } => ("heading", spans_text(spans)),
                    MdBlock::ListItem { spans, .. } => ("item", spans_text(spans)),
                    MdBlock::Quote { .. } => ("quote", String::new()),
                    MdBlock::CodeBlock { .. } => ("code", String::new()),
                    MdBlock::Table { .. } => ("table", String::new()),
                    MdBlock::Rule => ("rule", String::new()),
                    MdBlock::Footnotes { .. } => ("notes", String::new()),
                })
                .collect(),
        )
    }

    fn code(text: &str) -> MdSpan {
        MdSpan {
            text: text.into(),
            style: MD_CODE,
            link: None,
        }
    }

    fn styled(text: &str, style: u8) -> MdSpan {
        MdSpan {
            text: text.into(),
            style,
            link: None,
        }
    }

    #[test]
    fn headings_levels_and_content() {
        let blocks = parse_markdown("# 一级\n##二级无空格不当标题\n### 三级 内容");
        // 「##后无空格」不是标题，按普通段落处理 → 共 3 块
        assert_eq!(blocks.len(), 3);
        match &blocks[0] {
            MdBlock::Heading { level, spans } => {
                assert_eq!(*level, 1);
                assert_eq!(spans_text(spans), "一级");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(&blocks[1], MdBlock::Paragraph { .. }));
        match &blocks[2] {
            MdBlock::Heading { level, .. } => assert_eq!(*level, 3),
            other => panic!("{other:?}"),
        }
    }

    /// ATX 闭栏（`# 标题 #`）与「正文里的 #」要分得开。
    #[test]
    fn heading_closing_hashes_are_stripped_only_after_space() {
        let blocks = parse_markdown("## 章节 ## \n### C# 语言\n# #");
        let texts: Vec<String> = blocks
            .iter()
            .map(|b| match b {
                MdBlock::Heading { spans, .. } => spans_text(spans),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(texts, vec!["章节", "C# 语言", ""]);
    }

    #[test]
    fn paragraphs_merge_consecutive_lines_and_stop_at_blank() {
        let blocks = parse_markdown("第一行\n第二行\n\n新段落");
        assert_eq!(blocks.len(), 2);
        match &blocks[0] {
            MdBlock::Paragraph { spans } => {
                assert_eq!(spans_text(spans), "第一行 第二行");
            }
            other => panic!("{other:?}"),
        }
        match &blocks[1] {
            MdBlock::Paragraph { spans } => assert_eq!(spans_text(spans), "新段落"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn code_fence_preserves_inner_lines_without_inline_parsing() {
        let text = "前文\n```\n**不是粗体**\nlet a = 1;\n```\n后文";
        let blocks = parse_markdown(text);
        assert_eq!(blocks.len(), 3);
        match &blocks[1] {
            MdBlock::CodeBlock { lang, lines } => {
                assert_eq!(lang, &None);
                assert_eq!(
                    lines,
                    &vec!["**不是粗体**".to_owned(), "let a = 1;".to_owned()]
                );
            }
            other => panic!("{other:?}"),
        }
        // 未闭合围栏也整体作为代码块
        let blocks = parse_markdown("```\nonly");
        assert!(matches!(blocks[0], MdBlock::CodeBlock { .. }));
    }

    /// 围栏 info 串的语言被记下来（预览可据此排版），`~~~` 同款可用。
    #[test]
    fn fence_records_language_and_accepts_tildes() {
        let blocks = parse_markdown("```rust\nfn main() {}\n```");
        match &blocks[0] {
            MdBlock::CodeBlock { lang, lines } => {
                assert_eq!(lang.as_deref(), Some("rust"));
                assert_eq!(lines, &vec!["fn main() {}".to_owned()]);
            }
            other => panic!("{other:?}"),
        }
        let blocks = parse_markdown("~~~\n裸波浪线\n~~~");
        match &blocks[0] {
            MdBlock::CodeBlock { lang, lines } => {
                assert_eq!(lang, &None);
                assert_eq!(lines, &vec!["裸波浪线".to_owned()]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn lists_quotes_and_rules() {
        let blocks = parse_markdown("- 甲\n* 乙\n1. 丙\n> 引用一句\n---");
        assert_eq!(blocks.len(), 5);
        assert!(matches!(&blocks[0], MdBlock::ListItem { .. }));
        assert!(matches!(&blocks[1], MdBlock::ListItem { .. }));
        match &blocks[2] {
            MdBlock::ListItem { order, .. } => assert_eq!(*order, Some(1)),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            quote_reading(&blocks[3]),
            (1, vec![("paragraph", "引用一句".to_owned())]),
            "{blocks:?}"
        );
        assert_eq!(blocks[4], MdBlock::Rule);
    }

    /// P464＝**panic**＋两套判据：编辑面那条有序标记判据没有解析器 `list_item`
    /// 的「≤9 位数字」那道闸，于是 `18446744073709551615.`（正好是 `usize::MAX`）
    /// 在按回车进位时 `n + 1` 溢出＝**debug 直接炸、release 绕回 `0.`**；
    /// 而预览那一侧同一条行压根不当它是列表项 ⇒ 同一个手势，一边接、一边不接。
    #[test]
    fn p464_huge_ordered_markers_answer_the_same_on_both_sides() {
        // 溢出那一格放在最前：改前要拿到的是 debug 里 `n + 1` 当场 panic 的现场，
        // 不是被后面那格的断言先挡下来。
        let huge = "18446744073709551615. 甲";
        assert!(list_enter_action(huge).is_none(), "{huge} 不该被接成列表项");
        assert!(!matches!(
            parse_markdown(huge).first(),
            Some(MdBlock::ListItem { .. })
        ));
        // 编辑面接不接＝预览里是不是列表项。逐位数字都跑一遍，边界两侧都要同判。
        for digits in 1..=20usize {
            let line = format!("{}9. 甲", "1".repeat(digits - 1));
            let edited = list_enter_action(&line).is_some();
            let parsed = matches!(
                parse_markdown(&line).first(),
                Some(MdBlock::ListItem { order: Some(_), .. })
            );
            assert_eq!(edited, parsed, "{line} 两侧判据不同（位数={digits}）");
        }
        // 九位那形仍然照接（不许把闸收紧到 8 位蒙混过去）
        assert_eq!(
            list_enter_action("999999999. 甲"),
            Some(MdListEnter::Next {
                prefix: "1000000000. ".to_owned(),
                from_col: 11
            }),
            "九位标记仍进位，进位数宽自然超出零位补齐"
        );
    }

    /// 有序序号／缩进层级／任务勾选框——预览要按这三格排版。
    #[test]
    fn list_items_keep_number_indent_and_task_checkbox() {
        let blocks =
            parse_markdown("3. 第三项\n    - 子项（缩进两层）\n- [x] 已完成\n- [ ] 未完成\n");
        assert_eq!(blocks.len(), 4, "{blocks:?}");
        match &blocks[0] {
            MdBlock::ListItem {
                order,
                indent,
                task,
                ..
            } => {
                assert_eq!(*order, Some(3));
                assert_eq!(*indent, 0);
                assert_eq!(*task, None);
            }
            other => panic!("{other:?}"),
        }
        match &blocks[1] {
            MdBlock::ListItem { order, indent, .. } => {
                assert_eq!(*order, None);
                assert_eq!(*indent, 2, "四个空格＝两层");
            }
            other => panic!("{other:?}"),
        }
        match (&blocks[2], &blocks[3]) {
            (
                MdBlock::ListItem {
                    task: Some(true), ..
                },
                MdBlock::ListItem {
                    task: Some(false), ..
                },
            ) => {}
            other => panic!("{other:?}"),
        }
        // 「3.14 是圆周率」不是列表项（数字后没有空格）
        let blocks = parse_markdown("3.14 是圆周率");
        assert!(matches!(&blocks[0], MdBlock::Paragraph { .. }));

        // 有序任务框（GFM 两种列表都有）：改前 `[x]` 留在正文里原样画出来
        let ordered = parse_markdown("1. [x] 做完\n2. [ ] 没做\n");
        assert_eq!(ordered.len(), 2, "{ordered:?}");
        for (want, idx) in [(Some(true), 0usize), (Some(false), 1usize)] {
            match &ordered[idx] {
                MdBlock::ListItem {
                    order, task, spans, ..
                } => {
                    assert_eq!(*task, want, "第 {idx} 项的勾选框状态：{ordered:?}");
                    assert!(order.is_some(), "序号仍在");
                    assert_eq!(
                        spans.iter().map(|s| s.text.as_str()).collect::<String>(),
                        if idx == 0 { "做完" } else { "没做" },
                        "框算标记，不留在正文里"
                    );
                }
                other => panic!("{other:?}"),
            }
        }
    }

    /// 列表项的**续行**留在项里：缩进接着写的、不缩进接着写的（CommonMark 的 lazy
    /// continuation）、空一行再接的第二段，统统并回同一个项目符号；而真正另起一块的
    /// 开头（下一个项／标题／引用／围栏／分隔线／定义行）仍把项收住。
    /// 改前这些续行全掉回段落分支＝符号后面接的话跑出列表，看着像排版坏了。
    #[test]
    fn list_item_continuation_lines_stay_in_the_item() {
        let items = |src: &str| -> Vec<(usize, String)> {
            parse_markdown(src)
                .iter()
                .filter_map(|b| match b {
                    MdBlock::ListItem { indent, spans, .. } => {
                        Some((*indent, spans.iter().map(|s| s.text.as_str()).collect()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            items("- 第一项说明\n  接着写的续行\n- 第二项\n"),
            vec![
                (0, "第一项说明 接着写的续行".to_owned()),
                (0, "第二项".to_owned())
            ],
            "缩进续行并回上一项"
        );
        assert_eq!(
            items("- 第一项\n不缩进也接着写\n"),
            vec![(0, "第一项 不缩进也接着写".to_owned())],
            "lazy continuation：不缩进也归本项"
        );
        assert_eq!(
            items("- 甲  \n  乙\n"),
            vec![(0, "甲\n乙".to_owned())],
            "行尾两个空格＝项内的硬换行，不是两段"
        );
        assert_eq!(
            items("- 第一段\n\n  第二段\n\n下一段\n"),
            vec![(0, "第一段\n第二段".to_owned())],
            "空行后缩进的第二段仍在本项内；顶格那行才是新的一块"
        );
        assert_eq!(
            items("1. 甲\n   续行\n2. 乙\n"),
            vec![(0, "甲 续行".to_owned()), (0, "乙".to_owned())],
            "有序项的续行判据按标记宽度（`1. `＝3 列）"
        );
        assert_eq!(
            items("- 甲\n  - 乙\n"),
            vec![(0, "甲".to_owned()), (1, "乙".to_owned())],
            "嵌套子项是另一项，不是续行"
        );
        assert_eq!(
            items("- [ ] 未完成\n  再补一句\n"),
            vec![(0, "未完成 再补一句".to_owned())],
            "任务项的续行不吃掉勾选框"
        );

        let kinds = |src: &str| -> Vec<&'static str> {
            parse_markdown(src)
                .iter()
                .map(|b| match b {
                    MdBlock::Heading { .. } => "heading",
                    MdBlock::Paragraph { .. } => "paragraph",
                    MdBlock::CodeBlock { .. } => "code",
                    MdBlock::ListItem { .. } => "item",
                    MdBlock::Quote { .. } => "quote",
                    MdBlock::Table { .. } => "table",
                    MdBlock::Rule => "rule",
                    MdBlock::Footnotes { .. } => "notes",
                })
                .collect()
        };
        assert_eq!(
            kinds("- 甲\n  # 标题\n"),
            vec!["item", "heading"],
            "缩进够到正文列的 `#` 仍是标题，不当续行"
        );
        assert_eq!(
            kinds("- 甲\n  > 引用\n"),
            vec!["item", "quote"],
            "引用行不并进列表项"
        );
        assert_eq!(
            kinds("- 甲\n  ```\n  代码\n  ```\n"),
            vec!["item", "code"],
            "项内的围栏自成一块"
        );
        assert_eq!(
            kinds("- 甲\n\n- 乙\n"),
            vec!["item", "item"],
            "松散列表：空行之后的同级项仍是独立项"
        );
    }

    /// 列表标记插入段落/空列表项的 CommonMark 规则（对照 cmark-gfm）：
    /// * 有序列表只有从 1 开始、列表项首行非空才能打断段落——`foo\n2. bar`、`foo\n0. bar`、
    ///   `foo\n* `、`foo\n1. ` 都只是一段两/三行；
    /// * `-`、`*`、`+`、`1.`、`2.` 后直接换行是空列表项；空项没有可懒续的段落，
    ///   首行正文必须缩进到正文列，空行后项即结束，之后的 4 格缩进行是顶层代码；
    /// * 表格断行、引用懒行仍把任何列表标记当新块（`> foo\n2. bar` 断开引用）。
    #[test]
    fn list_markers_interrupt_paragraphs_only_when_nonempty_and_ordered_start_at_one() {
        let para = |src: &str| -> Vec<MdSpan> {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), 1, "{src:?}：应只有一段：{blocks:?}");
            match &blocks[0] {
                MdBlock::Paragraph { spans } => spans.clone(),
                other => panic!("{src:?}：期望段落：{other:?}"),
            }
        };
        // 不能打断段落：有序非 1、空项（`foo\n- ` 是 setext，单列在下面）。
        for (src, text) in [
            ("foo\n2. bar\n", "foo 2. bar"),
            ("foo\n2) bar\n", "foo 2) bar"),
            ("foo\n0. bar\n", "foo 0. bar"),
            ("foo\n* \nbar\n", "foo * bar"),
            ("foo\n1. \nbar\n", "foo 1. bar"),
            ("foo\n2. \nbar\n", "foo 2. bar"),
        ] {
            assert_eq!(spans_text(&para(src)), text, "{src:?}");
        }
        // 引用内部同一份段落判据：`2. bar` 留在引用里，`1. bar` 才断开成列表。
        assert_eq!(
            quote_reading(&parse_markdown("> foo\n> 2. bar\n")[0]),
            (1, vec![("paragraph", "foo 2. bar".to_owned())])
        );
        let quoted_one = parse_markdown("> foo\n> 1. bar\n");
        assert_eq!(
            quote_reading(&quoted_one[0]).1,
            vec![("paragraph", "foo".to_owned()), ("item", "bar".to_owned())]
        );
        // 能打断段落：无序非空、`1.`/`1)`/`01.`。
        for src in [
            "foo\n- bar\n",
            "foo\n1. bar\n",
            "foo\n1) bar\n",
            "foo\n01. bar\n",
        ] {
            let blocks = parse_markdown(src);
            assert!(
                matches!(&blocks[0], MdBlock::Paragraph { spans } if spans_text(spans) == "foo"),
                "{src:?}：{blocks:?}"
            );
            assert!(
                matches!(&blocks[1], MdBlock::ListItem { .. }),
                "{src:?}：{blocks:?}"
            );
        }
        // `foo\n- ` / `foo\n-` 是 setext 下划线，仍是二级标题。
        for src in ["foo\n- \nbar\n", "foo\n-\nbar\n"] {
            let blocks = parse_markdown(src);
            assert!(
                matches!(&blocks[0], MdBlock::Heading { level: 2, spans } if spans_text(spans) == "foo"),
                "{src:?}：{blocks:?}"
            );
            assert!(
                matches!(&blocks[1], MdBlock::Paragraph { spans } if spans_text(spans) == "bar"),
                "{src:?}：{blocks:?}"
            );
        }
        // 标记后直接换行＝空列表项；有序号照样保留。
        for (src, order) in [
            ("-\n", None),
            ("*\n", None),
            ("+\n", None),
            ("1.\n", Some(1)),
            ("2.\n", Some(2)),
            ("01.\n", Some(1)),
        ] {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), 1, "{src:?}：{blocks:?}");
            assert!(
                matches!(&blocks[0], MdBlock::ListItem { order: got, spans, .. }
                    if *got == order && spans.is_empty()),
                "{src:?}：{blocks:?}"
            );
        }
        // 空项后的正文必须缩进到正文列。
        for (src, order) in [
            ("-\n  foo\n", None),
            ("- \n  foo\n", None),
            ("1.\n   foo\n", Some(1)),
            ("2.\n   foo\n", Some(2)),
        ] {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), 1, "{src:?}：{blocks:?}");
            assert!(
                matches!(&blocks[0], MdBlock::ListItem { order: got, spans, .. }
                    if *got == order && spans_text(spans) == "foo"),
                "{src:?}：{blocks:?}"
            );
        }
        // 空项不能懒续：不缩进的下一行另起段落。
        for src in ["-\nfoo\n", "- \nfoo\n"] {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), 2, "{src:?}：{blocks:?}");
            assert!(
                matches!(&blocks[0], MdBlock::ListItem { spans, .. } if spans.is_empty()),
                "{src:?}：{blocks:?}"
            );
            assert!(
                matches!(&blocks[1], MdBlock::Paragraph { spans } if spans_text(spans) == "foo"),
                "{src:?}：{blocks:?}"
            );
        }
        // 空项遇空行即结束：之后 2 格是顶层段落，4 格是顶层缩进代码。
        let after_blank = parse_markdown("-\n\n  foo\n");
        assert_eq!(after_blank.len(), 2, "{after_blank:?}");
        assert!(matches!(&after_blank[0], MdBlock::ListItem { spans, .. } if spans.is_empty()));
        assert!(
            matches!(&after_blank[1], MdBlock::Paragraph { spans } if spans_text(spans) == "foo"),
            "{after_blank:?}"
        );
        let code_after_blank = parse_markdown("-\n\n    foo\n");
        assert_eq!(code_after_blank.len(), 2, "{code_after_blank:?}");
        assert!(
            matches!(&code_after_blank[0], MdBlock::ListItem { spans, .. } if spans.is_empty()),
            "{code_after_blank:?}"
        );
        assert!(
            matches!(&code_after_blank[1], MdBlock::CodeBlock { lines, .. }
                if lines == &vec!["foo".to_owned()]),
            "{code_after_blank:?}"
        );
        // 表格断行与引用懒行仍认任何列表标记。
        let table = parse_markdown("| a | b |\n| - | - |\n2. bar\n");
        assert!(matches!(&table[0], MdBlock::Table { .. }), "{table:?}");
        assert!(
            matches!(&table[1], MdBlock::ListItem { order: Some(2), spans, .. }
                if spans_text(spans) == "bar"),
            "{table:?}"
        );
        let table_dash = parse_markdown("| a | b |\n| - | - |\n-\n");
        assert!(
            matches!(&table_dash[0], MdBlock::Table { .. }),
            "{table_dash:?}"
        );
        assert!(
            matches!(&table_dash[1], MdBlock::ListItem { spans, .. } if spans.is_empty()),
            "{table_dash:?}"
        );
        let quoted_break = parse_markdown("> foo\n* \nbar\n");
        assert_eq!(quoted_break.len(), 3, "{quoted_break:?}");
        assert_eq!(
            quote_reading(&quoted_break[0]),
            (1, vec![("paragraph", "foo".to_owned())])
        );
        assert!(
            matches!(&quoted_break[1], MdBlock::ListItem { spans, .. } if spans.is_empty()),
            "{quoted_break:?}"
        );
        assert!(
            matches!(&quoted_break[2], MdBlock::Paragraph { spans } if spans_text(spans) == "bar"),
            "{quoted_break:?}"
        );
        // 定义预扫同口径：`2. ` 不打断段落 ⇒ 后面的定义样式行留作正文；`- ` 是 setext。
        let cont = parse_markdown("foo\n2. \n[ref]: /url\n\n[ref]\n");
        assert!(
            matches!(&cont[0], MdBlock::Paragraph { spans }
                if spans_text(spans) == "foo 2. [ref]: /url"),
            "{cont:?}"
        );
        assert!(
            matches!(&cont[1], MdBlock::Paragraph { spans }
                if spans_text(spans) == "[ref]" && spans.iter().all(|s| s.link.is_none())),
            "{cont:?}"
        );
        let setext_def = parse_markdown("foo\n- \n[ref]: /url\n\n[ref]\n");
        assert!(
            matches!(&setext_def[0], MdBlock::Heading { level: 2, spans } if spans_text(spans) == "foo"),
            "{setext_def:?}"
        );
        assert!(
            matches!(&setext_def[1], MdBlock::Paragraph { spans }
                if spans.iter().any(|s| s.is_link()
                    && s.text == "ref"
                    && s.link.as_deref() == Some("/url"))),
            "{setext_def:?}"
        );
    }

    /// 引用栏之后**只省一个可选空白**（CommonMark 口径）：余下的空格属于**内容缩进**，
    /// 子列表与缩进代码全靠它。改前 `quote()` 用 `trim_start_matches([' ', '\t'])`
    /// 把它们一起抹平 ⇒ `> - 甲` 与 `>   - 乙` 两档 `indent` 同 0，
    /// 预览里子列表贴平父列表（用户多敲的那两格在右半一个字都不体现）。
    /// ⚠️ 期望里的 `1` 不是"一格空格"：`MdBlock::ListItem.indent` 记的是**档数**
    /// （`(cols / 2).min(6)`＝两格一档，与 `list_items_keep_number_indent_and_task_checkbox`
    /// 那格"四格＝两档"同理）。第一版把这里写成 2，红的是我的期望不是代码。
    #[test]
    fn indent_after_the_quote_bar_belongs_to_the_content() {
        let items = |src: &str| -> Vec<usize> {
            let blocks = parse_markdown(src);
            let MdBlock::Quote { blocks: inner, .. } = &blocks[0] else {
                panic!("期望引用块：{blocks:?}");
            };
            inner
                .iter()
                .map(|b| match b {
                    MdBlock::ListItem { indent, .. } => *indent,
                    other => panic!("期望列表项：{other:?}"),
                })
                .collect()
        };
        assert_eq!(
            items("> - 甲\n>   - 乙\n"),
            vec![0, 1],
            "栏后第二个空格留给内容当缩进＝一档（两格一档）"
        );

        // 反面对照一：栏后一个空格照旧省掉 ⇒ 平级两档都是 0
        assert_eq!(
            items("> - 甲\n> - 乙\n"),
            vec![0, 0],
            "平级列表不许被算成嵌套"
        );
        // 反面对照二：栏后不带空格也认（`>- 甲` 是合法写法）
        assert_eq!(items(">- 甲\n"), vec![0], "栏后可选空白真的可选");
    }

    /// 连续引用行并成一块；`>>` 记深度。
    #[test]
    fn quotes_merge_consecutive_lines_and_track_depth() {
        let blocks = parse_markdown("> 第一句\n> 第二句\n>> 更深的一句");
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        assert_eq!(
            quote_reading(&blocks[0]),
            (1, vec![("paragraph", "第一句 第二句".to_owned())]),
            "同深度连续行仍并成一段"
        );
        assert_eq!(
            quote_reading(&blocks[1]),
            (2, vec![("paragraph", "更深的一句".to_owned())]),
            "`>>` 的深度记在一格上，内部不再套第二层"
        );
    }

    /// 引用块内部**按块级解析**：`> - 甲` 里是一个真的列表项，`> ## 小节` 里是一个标题。
    /// 改前整块只并成一行正文，`- ` 与 `##` 原样画在预览里＝引用里的列表和标题全走样。
    #[test]
    fn quote_bodies_parse_as_blocks() {
        assert_eq!(
            quote_reading(&parse_markdown("> - 甲\n> - 乙\n")[0]),
            (
                1,
                vec![("item", "甲".to_owned()), ("item", "乙".to_owned())]
            ),
            "引用里的两行列表＝两个 ListItem"
        );
        assert_eq!(
            quote_reading(&parse_markdown("> ## 小节\n> 正文\n")[0]),
            (
                1,
                vec![
                    ("heading", "小节".to_owned()),
                    ("paragraph", "正文".to_owned())
                ]
            ),
            "标题升成标题，正文另起一段"
        );
        // 任务框／有序号在引用里也认
        assert_eq!(
            quote_reading(&parse_markdown("> 1. 头一项\n")[0]).1[0].0,
            "item",
            "引用里的有序项"
        );
        // 引用里的围栏是代码，不是带 ``` 的正文
        assert_eq!(
            quote_reading(&parse_markdown("> ```\n> 代码\n> ```\n")[0]).1,
            vec![("code", String::new())],
            "引用里的围栏自成代码块"
        );
        // 行内标记照旧在内部块里解
        let bold = parse_markdown("> 这是 **粗** 的一句\n");
        assert_eq!(
            quote_reading(&bold[0]),
            (1, vec![("paragraph", "这是 粗 的一句".to_owned())]),
            "{bold:?}"
        );
    }

    #[test]
    fn gfm_table_with_alignment_and_padded_rows() {
        let blocks = parse_markdown("| 名称 | 数量 |\n|:-----|-----:|\n| 甲 | 3 |\n| 乙\n");
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        match &blocks[0] {
            MdBlock::Table {
                align,
                header,
                rows,
            } => {
                assert_eq!(align, &vec![MdAlign::Left, MdAlign::Right]);
                assert_eq!(header.len(), 2);
                assert_eq!(spans_text(&header[0]), "名称");
                assert_eq!(rows.len(), 2);
                assert_eq!(spans_text(&rows[0][1]), "3");
                // 缺列的行补空，不越界
                assert_eq!(rows[1].len(), 2);
                assert!(rows[1][1].is_empty());
            }
            other => panic!("{other:?}"),
        }
        // 没有分隔行的竖线文本仍是段落
        let blocks = parse_markdown("| 甲 | 乙 |\n不是表格");
        assert!(
            matches!(&blocks[0], MdBlock::Paragraph { .. }),
            "{blocks:?}"
        );
    }

    /// 缩进代码块（4 格／制表符）：空行之后的缩进行是代码。改前它被当正文走行内解析
    /// ⇒ 里面的 `*x*` 被染色、行首缩进全丢，README 里那张命令输出看着像排版坏了。
    #[test]
    fn indented_blocks_after_a_blank_line_become_code() {
        let blocks = parse_markdown("段落一句\n\n    这是缩进代码\n      多缩两格留着\n\n下一段\n");
        assert_eq!(blocks.len(), 3, "{blocks:?}");
        let MdBlock::CodeBlock { lang, lines } = &blocks[1] else {
            panic!("中间那块该是缩进代码：{blocks:?}");
        };
        assert_eq!(lang, &None, "缩进代码没有语言标注");
        assert_eq!(
            lines,
            &vec!["这是缩进代码".to_owned(), "  多缩两格留着".to_owned()],
            "只吃掉 4 列，相对缩进留着"
        );
        assert!(matches!(&blocks[2], MdBlock::Paragraph { .. }));

        let tabbed = parse_markdown("正文\n\n\t制表符起头\n\t第二行\n");
        let MdBlock::CodeBlock { lines, .. } = &tabbed[1] else {
            panic!("{tabbed:?}");
        };
        assert_eq!(
            lines,
            &vec!["制表符起头".to_owned(), "第二行".to_owned()],
            "一个制表符＝4 列"
        );

        // 反向的那几格：紧跟正文／列表项的缩进行仍不是缩进代码（其他非段落块见下一条）
        assert!(
            matches!(
                &parse_markdown("正文\n    接着写")[0],
                MdBlock::Paragraph { .. }
            ),
            "紧跟正文的缩进行是懒续行"
        );
        let nested = parse_markdown("- 甲\n    - 子项\n");
        assert!(
            nested.iter().all(|b| matches!(b, MdBlock::ListItem { .. })),
            "紧跟列表项的缩进行还是子项：{nested:?}"
        );

        // 文件头第一件事就是缩进代码（上面没有行可依赖）
        let head = parse_markdown("    开头就是代码\n");
        let MdBlock::CodeBlock { lines, .. } = &head[0] else {
            panic!("{head:?}");
        };
        assert_eq!(lines, &vec!["开头就是代码".to_owned()]);
    }

    /// 标题、setext 标题、分隔线、围栏、表格、HTML 注释之后紧跟的缩进行应成为
    /// 缩进代码块（cmark-gfm 同此：这些非段落块后面不接段落懒续行）。旧
    /// `indented_code` 一刀切要求上一行空白，除空行/文件头外全被当段落、标题或列表。
    #[test]
    fn indented_code_starts_after_non_paragraph_blocks() {
        let kinds = |src: &str| -> Vec<&'static str> {
            parse_markdown(src)
                .iter()
                .map(|b| match b {
                    MdBlock::Paragraph { .. } => "paragraph",
                    MdBlock::Heading { .. } => "heading",
                    MdBlock::CodeBlock { .. } => "code",
                    MdBlock::ListItem { .. } => "list",
                    MdBlock::Quote { .. } => "quote",
                    MdBlock::Table { .. } => "table",
                    MdBlock::Rule => "rule",
                    MdBlock::Footnotes { .. } => "notes",
                })
                .collect()
        };
        assert_eq!(kinds("# h\n    code"), vec!["heading", "code"]);
        let blocks = parse_markdown("# h\n    code");
        let MdBlock::CodeBlock { lang, lines } = &blocks[1] else {
            panic!("标题后的缩进行应是代码块：{blocks:?}");
        };
        assert_eq!(lang, &None);
        assert_eq!(lines, &vec!["code".to_owned()]);
        // 缩进行的块记号在代码块里只是普通内容。
        assert_eq!(kinds("# h\n    # x"), vec!["heading", "code"]);
        assert_eq!(kinds("# h\n    - item"), vec!["heading", "code"]);
        assert_eq!(kinds("Title\n===\n    code"), vec!["heading", "code"]);
        assert_eq!(kinds("---\n    code"), vec!["rule", "code"]);
        assert_eq!(kinds("***\n    code"), vec!["rule", "code"]);
        assert_eq!(kinds("```\nx\n```\n    code"), vec!["code", "code"]);
        assert_eq!(kinds("~~~\nx\n~~~\n    code"), vec!["code", "code"]);
        assert_eq!(
            kinds("| a | b |\n| --- | --- |\n    code"),
            vec!["table", "code"]
        );
        assert_eq!(
            kinds("| a | b |\n| --- | --- |\n    # h"),
            vec!["table", "code"]
        );
        assert_eq!(
            kinds("| a | b |\n| --- | --- |\n    - item"),
            vec!["table", "code"]
        );
        let blocks = parse_markdown("<!-- c -->\n    code");
        assert_eq!(blocks.len(), 1, "注释隐去后紧跟的缩进行是代码：{blocks:?}");
        let MdBlock::CodeBlock { lang, lines } = &blocks[0] else {
            panic!("注释后的缩进行应是代码块：{blocks:?}");
        };
        assert_eq!(lang, &None);
        assert_eq!(lines, &vec!["code".to_owned()]);
        assert_eq!(kinds("<!-- c -->\n    # h"), vec!["code"]);
        // Tab 缩进与四空格同一判据。
        assert_eq!(kinds("# h\n\tcode"), vec!["heading", "code"]);
        // 反向：定义行/段落/列表/引用之后的缩进行各有归属，不能被吞成代码。
        assert_eq!(kinds("[x]: /url\n    code"), vec!["paragraph"]);
        assert_eq!(kinds("para\n    code"), vec!["paragraph"]);
        assert_eq!(kinds("- item\n    - sub"), vec!["list", "list"]);
        assert_eq!(kinds("> q\n    code"), vec!["quote"]);
    }

    /// 段落后的缩进行（≥4 列或 Tab）只是懒续行：里面的 `#` 标题、列表记号、`>` 引用、
    /// 分隔线、setext 下划线、表格和 HTML 注释都不能另起块（对照 cmark-gfm）。
    /// 改前 `foo\n    # h` 成段落＋标题、`foo\n    - item` 成段落＋列表、
    /// `foo\n    ---` 被拼成 setext 二级标题、`foo\n    | a | b |\n    | - | - |` 成表。
    #[test]
    fn indented_lines_after_a_paragraph_are_lazy_continuations() {
        let para = |src: &str| -> Vec<MdSpan> {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), 1, "{src:?}：应只有一段：{blocks:?}");
            match &blocks[0] {
                MdBlock::Paragraph { spans } => spans.clone(),
                other => panic!("{src:?}：期望段落：{other:?}"),
            }
        };
        for (src, text) in [
            ("foo\n    # h\n", "foo # h"),
            ("foo\n    - item\n", "foo - item"),
            ("foo\n    1. item\n", "foo 1. item"),
            ("foo\n    > q\n", "foo > q"),
            ("foo\n    ---\n", "foo ---"),
            ("foo\n    ***\n", "foo ***"),
            ("foo\n    ===\n", "foo ==="),
            (
                "foo\n    | a | b |\n    | - | - |\n",
                "foo | a | b | | - | - |",
            ),
            ("foo\n\t- item\n", "foo - item"),
            ("foo\n\t# h\n", "foo # h"),
            ("foo\n    <!-- c -->\n", "foo <!-- c -->"),
            ("foo\n    <div>\n", "foo <div>"),
            ("foo\n    ---\nbar\n", "foo --- bar"),
        ] {
            assert_eq!(spans_text(&para(src)), text, "{src:?}");
        }
        // 续行里的行内语法照常解析：三反引号代码段与强调可跨行。
        let code_spans = para("foo\n    ```\n    code\n    ```\n");
        assert_eq!(spans_text(&code_spans), "foo code");
        assert!(
            code_spans
                .iter()
                .any(|s| s.style == MD_CODE && s.text == "code"),
            "{code_spans:?}"
        );
        let bold = para("foo\n    **bold**\n");
        assert_eq!(spans_text(&bold), "foo bold");
        assert!(
            bold.iter().any(|s| s.style == MD_BOLD && s.text == "bold"),
            "{bold:?}"
        );
        // 引用内的段落同理（去栏之后走同一份段落判据）。
        assert_eq!(
            quote_reading(&parse_markdown("> foo\n>     # h\n")[0]),
            (1, vec![("paragraph", "foo # h".to_owned())])
        );
        // 正面对照：0–3 格的标题/列表仍能打断段落；空行或非段落块之后的缩进行是代码。
        let three_heading = parse_markdown("foo\n   # h\n");
        assert!(
            matches!(&three_heading[0], MdBlock::Paragraph { spans } if spans_text(spans) == "foo")
        );
        assert!(
            matches!(&three_heading[1], MdBlock::Heading { level: 1, spans } if spans_text(spans) == "h")
        );
        let three_list = parse_markdown("foo\n   - item\n");
        assert!(matches!(&three_list[0], MdBlock::Paragraph { .. }));
        assert!(
            matches!(&three_list[1], MdBlock::ListItem { spans, .. } if spans_text(spans) == "item")
        );
        let after_blank = parse_markdown("foo\n\n    # h\n");
        assert!(matches!(&after_blank[0], MdBlock::Paragraph { .. }));
        assert!(matches!(&after_blank[1], MdBlock::CodeBlock { lines, .. }
                if lines == &vec!["# h".to_owned()]));
        let after_heading = parse_markdown("# h\n    # h2\n");
        assert!(matches!(&after_heading[0], MdBlock::Heading { .. }));
        assert!(matches!(&after_heading[1], MdBlock::CodeBlock { lines, .. }
                if lines == &vec!["# h2".to_owned()]));
        let after_setext = parse_markdown("foo\n---\n    code\n");
        assert!(matches!(
            &after_setext[0],
            MdBlock::Heading { level: 2, .. }
        ));
        assert!(matches!(&after_setext[1], MdBlock::CodeBlock { lines, .. }
                if lines == &vec!["code".to_owned()]));
        let indented_after_blank = parse_markdown("foo\n\n    | a | b |\n    | - | - |\n");
        assert!(matches!(
            &indented_after_blank[0],
            MdBlock::Paragraph { .. }
        ));
        assert!(
            matches!(&indented_after_blank[1], MdBlock::CodeBlock { lines, .. }
                if lines == &vec!["| a | b |".to_owned(), "| - | - |".to_owned()])
        );
    }

    /// 闭栏长度要 ≥ 开栏长度：` ```` ` 里放 ` ``` ` 是教 Markdown 的文档最常见的写法，
    /// 改前内层那三根就收了栏 ⇒ 一块裂成两块，剩下的一半当正文染色。
    #[test]
    fn longer_fence_keeps_shorter_fences_inside() {
        let blocks = parse_markdown("````markdown\n```rust\nfn a() {}\n```\n````\n");
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        let MdBlock::CodeBlock { lang, lines } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        assert_eq!(lang.as_deref(), Some("markdown"));
        assert_eq!(
            lines,
            &vec![
                "```rust".to_owned(),
                "fn a() {}".to_owned(),
                "```".to_owned()
            ],
            "内层的 ``` 是内容"
        );
        // 同长的三反引号照常收栏
        let plain = parse_markdown("```\na\n```\n");
        assert_eq!(plain.len(), 1, "{plain:?}");
        // 带 info 的那行不是闭栏
        let with_info = parse_markdown("```\na\n```b\n```\n");
        let MdBlock::CodeBlock { lines, .. } = &with_info[0] else {
            panic!("{with_info:?}");
        };
        assert_eq!(
            lines,
            &vec!["a".to_owned(), "```b".to_owned()],
            "```b 有正文，是代码内容不是闭栏"
        );
    }

    /// HTML 注释隐去：整行 `<!-- … -->`（含跨行的那种）在预览里不占位置。改前它照旧
    /// 是一段正文——README 顶部那一排徽章／锚点注释全裸露着。
    #[test]
    fn html_comments_take_no_room() {
        assert_eq!(
            parse_markdown("正文\n\n<!-- 说明 -->\n\n更多\n").len(),
            2,
            "单行注释不留块"
        );
        assert_eq!(
            parse_markdown("甲\n\n<!--\n隐藏的行\n-->\n\n乙\n").len(),
            2,
            "跨行注释整段吞掉"
        );
        // 夹在两行正文中间：把那段切断，自己不出现
        let mid = parse_markdown("上\n<!-- 注 -->\n下\n");
        assert_eq!(mid.len(), 2, "{mid:?}");

        // 行**中间**的注释不动：那是正文的一部分，删掉等于吃字
        let inline = parse_markdown("前 <!-- 中 --> 后\n");
        let MdBlock::Paragraph { spans } = &inline[0] else {
            panic!("{inline:?}");
        };
        assert_eq!(spans_text(spans), "前 <!-- 中 --> 后");

        // 等不到收尾 ⇒ 交回普通解析（原样看得见，比静默吞掉后半篇好查）
        let open = parse_markdown("<!-- 没关\n");
        let MdBlock::Paragraph { spans } = &open[0] else {
            panic!("{open:?}");
        };
        assert_eq!(spans_text(spans), "<!-- 没关");
    }

    /// 注释**收尾之后同一行还挂着正文**时不许把整行隐去。改前
    /// `<!-- 说明 --> 本文档采用 CC 协议` 这一整行在预览里不出现——用户写下的那句
    /// 声明静默消失，而 `html_comment` 头上的注释自己写着「删掉等于吃字」。
    /// 现在的口径＝这种形状整块交回普通解析，注释与正文都原样看得见；
    /// 「行中间的注释不动」那半条不变，所以不在行内把注释拆掉。
    #[test]
    fn html_comment_leaves_the_prose_after_its_close_visible() {
        let one = parse_markdown("<!-- 说明 --> 本文档采用 CC 协议\n");
        let MdBlock::Paragraph { spans } = &one[0] else {
            panic!("{one:?}");
        };
        assert_eq!(
            spans_text(spans),
            "<!-- 说明 --> 本文档采用 CC 协议",
            "改前这一格根本没有正文块"
        );

        // 夹在两段正文中间：三段都在，中间那段带着尾巴（改前只剩两段）
        let mid = parse_markdown("上\n\n<!-- 注 --> 尾巴\n\n下\n");
        assert_eq!(mid.len(), 3, "{mid:?}");

        // 跨行注释的收尾行带正文：同样不许把正文吞掉
        let cross = parse_markdown("<!--\n隐藏的行\n--> 收尾后有正文\n");
        assert!(
            cross.iter().any(|b| match b {
                MdBlock::Paragraph { spans } => spans_text(spans).contains("收尾后有正文"),
                _ => false,
            }),
            "跨行形状也不许丢正文：{cross:?}"
        );

        // 反面对照：收尾之后确实只剩空白 ⇒ 照旧整块隐去（挡住"干脆不隐注释"）
        assert_eq!(
            parse_markdown("正文\n\n<!-- 说明 -->\n\n更多\n").len(),
            2,
            "行尾没正文的单行注释仍不留块"
        );
        assert_eq!(
            parse_markdown("甲\n\n<!--\n隐藏的行\n-->\n\n乙\n").len(),
            2,
            "行尾没正文的跨行注释仍整段吞掉"
        );
    }

    /// 引用块的**懒续行**：紧跟 `>` 行的普通正文行仍属于这个引用——GitHub `/markdown` 对
    /// `> 一段引用\n继续挂在引用里` 现量输出的是同一个 `<blockquote>` 里的一个 `<p>`。
    /// 改前第二行掉到引用外面另起一段＝写引用时忘了 `>` 就"只剩一行"。
    #[test]
    fn lazy_lines_after_a_quote_stay_inside_it() {
        assert_eq!(
            quote_reading(&parse_markdown("> 一段引用\n继续挂在引用里\n")[0]),
            (1, vec![("paragraph", "一段引用 继续挂在引用里".to_owned())]),
            "第二行不写 `>` 也归这个引用"
        );
        // 空行就断（那是两块，不是一段的懒续行）
        let two = parse_markdown("> 甲\n\n乙\n");
        assert_eq!(two.len(), 2, "{two:?}");
        assert!(matches!(&two[1], MdBlock::Paragraph { .. }));
        // 另起一块的行不吞进来
        assert_eq!(parse_markdown("> 甲\n# 标题\n").len(), 2, "标题不吞进引用");
        assert_eq!(
            parse_markdown("> 甲\n- 项\n").len(),
            2,
            "列表不吞进引用：{:#?}",
            parse_markdown("> 甲\n- 项\n")
        );
        // 引用里的列表项同样吃懒续行（走的是内部那一层列表判据）
        assert_eq!(
            quote_reading(&parse_markdown("> - 甲\n接着写\n")[0]).1,
            vec![("item", "甲 接着写".to_owned())],
            "引用里的项也能接懒续行"
        );
    }

    /// 引用块的懒续行只在引用内最后一块仍开放时成立（对照 cmark-gfm）：
    /// * 开放段落／非空列表项后，无 `>` 的下一行仍归引用；缩进 ≥4 的行及 0–3 格
    ///   的表格、setext 下划线、定义行样式都只是段落文字，不能再被块级判据切走。
    /// * 引用以标题、围栏、表格、分隔线／空列表项收尾时，无 `>` 的行在引用外另起块；
    ///   之后紧跟的缩进行该成缩进代码块。
    /// * 0–3 格缩进的标题、分隔线、围栏、引用、列表项仍能打断懒续行。
    /// * 懒续行与原引用行在行内解析时是同一段：强调、代码段、链接和硬换行可跨行。
    #[test]
    fn quote_lazy_continuation_requires_an_open_paragraph_or_item() {
        let kinds = |src: &str| -> Vec<&'static str> {
            parse_markdown(src)
                .iter()
                .map(|b| match b {
                    MdBlock::Paragraph { .. } => "paragraph",
                    MdBlock::Heading { .. } => "heading",
                    MdBlock::CodeBlock { .. } => "code",
                    MdBlock::ListItem { .. } => "list",
                    MdBlock::Quote { .. } => "quote",
                    MdBlock::Table { .. } => "table",
                    MdBlock::Rule => "rule",
                    MdBlock::Footnotes { .. } => "notes",
                })
                .collect()
        };
        let inner_spans = |src: &str| -> Vec<MdSpan> {
            let blocks = parse_markdown(src);
            let MdBlock::Quote { blocks, .. } = &blocks[0] else {
                panic!("期望引用块：{blocks:?}");
            };
            match &blocks[0] {
                MdBlock::Paragraph { spans } | MdBlock::ListItem { spans, .. } => spans.clone(),
                other => panic!("期望段内文本：{other:?}"),
            }
        };

        // 开放段落：0–3 格普通文本与 ≥4 格缩进行都留在引用里；缩进行里的块记号是文字。
        assert_eq!(
            quote_reading(&parse_markdown("> q\nfoo\n")[0]),
            (1, vec![("paragraph", "q foo".to_owned())]),
            "普通懒行归引用段落"
        );
        for (src, text) in [
            ("> q\n    code\n", "q code"),
            ("> q\n    # h\n", "q # h"),
            ("> q\n    - item\n", "q - item"),
            ("> q\n\t- item\n", "q - item"),
            ("> q\n    ---\n", "q ---"),
            ("> q\n    ```\n", "q ```"),
            ("> q\n===\n", "q ==="),
            ("> q\n    [ref]: /url\n", "q [ref]: /url"),
        ] {
            assert_eq!(
                quote_reading(&parse_markdown(src)[0]),
                (1, vec![("paragraph", text.to_owned())]),
                "缩进的块记号与 setext 样式在懒行里只是文字：{src:?}"
            );
        }
        // 表格也不能在引用懒行中间起表；缩进 0–3 格的表格文本同样是段落文字。
        for src in [
            "> q\n| a | b |\n| --- | --- |\n",
            "> q\n   | a | b |\n   | --- | --- |\n",
        ] {
            assert_eq!(
                quote_reading(&parse_markdown(src)[0]),
                (
                    1,
                    vec![("paragraph", "q | a | b | | --- | --- |".to_owned())]
                ),
                "表格不能在引用懒行中起表：{src:?}"
            );
        }

        // 引用内列表项／嵌套引用仍开放时也接懒行。
        assert_eq!(
            quote_reading(&parse_markdown("> - item\nlazy\n")[0]),
            (1, vec![("item", "item lazy".to_owned())]),
            "引用里的列表项接普通懒行"
        );
        assert_eq!(
            quote_reading(&parse_markdown("> - item\n    lazy2\n")[0]),
            (1, vec![("item", "item lazy2".to_owned())]),
            "引用里的列表项接缩进懒行"
        );
        assert_eq!(
            quote_reading(&parse_markdown("> - item\n    - sub\n")[0]),
            (1, vec![("item", "item - sub".to_owned())]),
            "≥4 格缩进的列表记号在懒行里只是列表项正文"
        );
        assert_eq!(
            quote_reading(&parse_markdown("> - a\n> - b\nlazy\n")[0]),
            (
                1,
                vec![("item", "a".to_owned()), ("item", "b lazy".to_owned()),]
            ),
            "引用里最后一个列表项才接懒行"
        );
        assert_eq!(
            quote_reading(&parse_markdown("> # h\n> - item\nlazy\n")[0]),
            (
                1,
                vec![
                    ("heading", "h".to_owned()),
                    ("item", "item lazy".to_owned()),
                ]
            ),
            "引用内标题后的开放列表项接懒行"
        );
        assert_eq!(
            quote_reading(&parse_markdown("> q\n> - item\nlazy\n")[0]),
            (
                1,
                vec![
                    ("paragraph", "q".to_owned()),
                    ("item", "item lazy".to_owned()),
                ]
            ),
            "引用内段落与列表项各自成立，懒行接最后一个列表项"
        );
        assert_eq!(
            quote_reading(&parse_markdown("> > q\nlazy\n")[0]),
            (2, vec![("paragraph", "q lazy".to_owned())]),
            "嵌套深度引用仍接懒行"
        );

        // 引用末尾不是开放段落／列表项：无 `>` 的行在引用外另起块。
        for (src, expected) in [
            ("> # h\nlazy\n", vec!["quote", "paragraph"]),
            ("> # h\n    code\n", vec!["quote", "code"]),
            ("> q\n> # h\nlazy\n", vec!["quote", "paragraph"]),
            ("> q\n> # h\n    code\n", vec!["quote", "code"]),
            ("> q\n> ---\nlazy\n", vec!["quote", "paragraph"]),
            ("> q\n---\n", vec!["quote", "rule"]),
            ("> q\n***\n", vec!["quote", "rule"]),
            ("> q\n```\ncode\n```\n", vec!["quote", "code"]),
            ("> ---\nlazy\n", vec!["quote", "paragraph"]),
            ("> ```\n> code\n> ```\nlazy\n", vec!["quote", "paragraph"]),
            (
                "> ```\n> code\nlazy\n> ```\n",
                vec!["quote", "paragraph", "quote"],
            ),
            ("> - item\n> # h\nlazy\n", vec!["quote", "paragraph"]),
            ("> q\n> ```\nlazy\n", vec!["quote", "paragraph"]),
            ("> - item\n\nlazy\n", vec!["quote", "paragraph"]),
        ] {
            assert_eq!(kinds(src), expected, "非开放引用不接懒行：{src:?}");
        }

        // 0–3 格缩进的块记号仍可打断开放段落的懒续行；≥4 格缩进的不行（上面已证）。
        for (src, expected) in [
            ("> q\n# h\n", vec!["quote", "heading"]),
            ("> q\n   # h\n", vec!["quote", "heading"]),
            ("> q\n- item\n", vec!["quote", "list"]),
            ("> q\n   - item\n", vec!["quote", "list"]),
            ("> - item\n- item2\n", vec!["quote", "list"]),
        ] {
            assert_eq!(kinds(src), expected, "块记号打断懒续行：{src:?}");
        }

        // 跨懒续行的行内语法：样式与文本作为一个段落解析。
        assert_eq!(
            inner_spans("> *q\nlazy*\n"),
            vec![styled("q lazy", MD_ITALIC)],
            "斜体跨越引用栏与懒行"
        );
        assert_eq!(
            inner_spans("> **q\nlazy**\n"),
            vec![styled("q lazy", MD_BOLD)],
            "粗体跨越引用栏与懒行"
        );
        assert_eq!(
            inner_spans("> `q\nlazy`\n"),
            vec![code("q lazy")],
            "代码段跨越引用栏与懒行"
        );
        assert_eq!(
            inner_spans("> [q\nlazy](/url)\n"),
            vec![MdSpan {
                text: "q lazy".into(),
                style: MD_LINK,
                link: Some("/url".into()),
            }],
            "链接文字跨越引用栏与懒行"
        );
        assert_eq!(
            inner_spans("> - *q\nlazy*\n"),
            vec![styled("q lazy", MD_ITALIC)],
            "引用内列表项的斜体也跨越懒行"
        );
        assert_eq!(
            inner_spans("> > *q\nlazy*\n"),
            vec![styled("q lazy", MD_ITALIC)],
            "嵌套引用的斜体也跨越懒行"
        );
        assert_eq!(
            spans_text(&inner_spans("> q\\\nlazy\n")),
            "q\nlazy",
            "反斜杠硬换行跨越懒行"
        );
        assert_eq!(
            spans_text(&inner_spans("> q  \nlazy\n")),
            "q\nlazy",
            "引用行尾两空格的硬换行跨过懒行"
        );
        assert_eq!(
            spans_text(&inner_spans("> q\nlazy  \nmore\n")),
            "q lazy\nmore",
            "懒行自己的行尾两空格也构成硬换行"
        );
    }

    /// P470＝**更深一层的无序项不该把外层的号断掉**。基准仍是 GitHub `/markdown`：
    /// `5. 五 / （缩进）- 子 / 7. 七` 里那个带缩进的无序项是**第 5 项的子列表**，
    /// 外层还是同一个 `<ol start="5">` ⇒ 渲染 5、6。改前 `levels.clear()` 把外层一起清了
    /// ⇒ `7.` 被当成"另起一个列表的首项"原样回声——正是这个函数存在要防的那件事
    /// （作者插完条目忘了改号）。
    #[test]
    fn p470_a_deeper_unordered_item_keeps_the_outer_numbering() {
        let nums = |src: &str| -> Vec<Option<usize>> {
            parse_markdown(src)
                .iter()
                .filter_map(|b| match b {
                    MdBlock::ListItem { order, .. } => Some(*order),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            nums("5. 五\n   - 子\n7. 七\n"),
            vec![Some(5), None, Some(6)],
            "子层的无序项只该断它自己那一层及更深层"
        );
        // 对照一：同层（缩进 0）那个无序项仍照旧断号＝真的另起一个列表
        assert_eq!(
            nums("5. 五\n- 甲\n7. 七\n"),
            vec![Some(5), None, Some(7)],
            "同层那一形两把尺同答，别被这次放宽带偏"
        );
        // 对照二：子层内部插无序项，只断子层那列号、外层照旧续号
        assert_eq!(
            nums("3. 外\n   1. 内\n   - 内的无序\n   2. 内二\n4. 外二\n"),
            vec![Some(3), Some(1), None, Some(2), Some(4)],
            "两层各起各的号"
        );
    }

    /// 有序项**重号**（对拍基准＝GitHub `/markdown`：`5. 五 / 7. 七 / 空行 / 9. 九 / 2. 二`
    /// 出一个 `<ol start="5">`＝渲染成 5,6,7,8）。改前原样回声，预览里会冒「1. 1. 9.」。
    #[test]
    fn ordered_items_renumber_like_github() {
        let nums = |src: &str| -> Vec<Option<usize>> {
            parse_markdown(src)
                .iter()
                .filter_map(|b| match b {
                    MdBlock::ListItem { order, .. } => Some(*order),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            nums("1. 一\n1. 一\n9. 九\n"),
            vec![Some(1), Some(2), Some(3)],
            "除了第一项，后面写几都不采信"
        );
        assert_eq!(
            nums("5. 五\n7. 七\n\n9. 九\n"),
            vec![Some(5), Some(6), Some(7)],
            "空行不另起一个列表（GitHub 的 <ol start=\"5\"> 同此）"
        );
        assert_eq!(
            nums("3. 三\n4. 四\n"),
            vec![Some(3), Some(4)],
            "本来就对得上时不变"
        );
        assert_eq!(
            nums("1. 外\n   1. 内\n   1. 内二\n"),
            vec![Some(1), Some(1), Some(2)],
            "嵌套层各起各的号"
        );
        assert_eq!(
            nums("1. 外\n   1. 内\n2. 外二\n"),
            vec![Some(1), Some(1), Some(2)],
            "回到上一层接着那层已发到的号走"
        );
        assert_eq!(
            nums("1. 一\n- 无序插一脚\n2. 二\n"),
            vec![Some(1), None, Some(2)],
            "无序项把那层的连续号断掉"
        );
        // 引用块内部是另一份号（自己从 1 起）
        let inside = parse_markdown("> 1. 一\n> 1. 二\n");
        let MdBlock::Quote { blocks: inner, .. } = &inside[0] else {
            panic!("{inside:?}");
        };
        let got: Vec<Option<usize>> = inner
            .iter()
            .filter_map(|b| match b {
                MdBlock::ListItem { order, .. } => Some(*order),
                _ => None,
            })
            .collect();
        assert_eq!(got, vec![Some(1), Some(2)], "{inside:?}");
    }

    /// GFM 表格里的 `\|` 首先是**表格层**的转义：先把紧邻竖线的那一个反斜杠
    /// 摘掉，再把剩下的内容交给行内解析。行内代码段按 CommonMark 不处理反斜杠
    /// 转义，旧实现把 `\|` 原样留给行内解析 ⇒ 表格的代码段里显示成 `a \| b`；
    /// GitHub 的渲染是 `a | b`（表格转义不属于代码内容）。
    #[test]
    fn escaped_pipe_in_table_code_span_renders_as_a_pipe() {
        let blocks = parse_markdown("| code | 值 |\n| --- | --- |\n| `a \\| b` | x |\n");
        let MdBlock::Table { rows, .. } = &blocks[0] else {
            panic!("期望一张表：{blocks:?}");
        };
        assert_eq!(rows[0].len(), 2, "先自证没被切出额外列：{rows:?}");
        assert_eq!(
            spans_text(&rows[0][0]),
            "a | b",
            "代码段里的表格转义反斜杠应在进代码段前被摘掉"
        );
        // 对照：普通文字里的同一格仍渲染为 a | b（摘不摘都同样可见）。
        let plain = parse_markdown("| code | 值 |\n| --- | --- |\n| a \\| b | x |\n");
        let MdBlock::Table { rows, .. } = &plain[0] else {
            panic!("期望一张表：{plain:?}");
        };
        assert_eq!(spans_text(&rows[0][0]), "a | b");
    }

    /// 表格单元里的 `\|` 是一个竖线字符，不是分列记号。改前它照样分列，多出来那一列被
    /// `normalize_row` 按列数裁掉＝用户写的字**静默消失**。
    /// ⚠️ 这条只有 core 作证：预览的块节点数／高度都数不出"某一格少了半句字"，
    /// 已登记成眼验项（带 `\|` 的真实表格开一次真窗口）。
    #[test]
    fn escaped_pipes_stay_inside_their_cell() {
        let blocks = parse_markdown("| a | b |\n|---|---|\n| x \\| y | 2 |\n");
        let MdBlock::Table { header, rows, .. } = &blocks[0] else {
            panic!("期望一张表：{blocks:?}");
        };
        assert_eq!(header.len(), 2);
        assert_eq!(rows[0].len(), 2, "竖线不该多分出一列把正文裁掉：{rows:?}");
        assert_eq!(spans_text(&rows[0][0]), "x | y", "转义的竖线留在单元格里");
        assert_eq!(spans_text(&rows[0][1]), "2");

        // 对照：`\\|`＝转义的反斜杠＋真分列（偶数串反斜杠不挡竖线）
        let two = parse_markdown("| a | b |\n|---|---|\n| x \\\\| y |\n");
        let MdBlock::Table { rows, .. } = &two[0] else {
            panic!("{two:?}");
        };
        assert_eq!(rows[0].len(), 2, "{two:?}");
        assert_eq!(spans_text(&rows[0][0]), "x \\");
        assert_eq!(spans_text(&rows[0][1]), "y");
    }

    /// `\|` 的**奇偶判据**原先只管分列那一段：`split_row` 头两步无条件
    /// `strip_prefix('|')` ＋ `strip_suffix('|')`，于是「最后一格以转义竖线收尾、
    /// 整行不再用 `|` 收尾」（GFM 允许行尾不带分隔符）这种写法，会被把用户写下的
    /// 那道竖线连尾巴的反斜杠一起改坏。与上面那句「反斜杠按奇数串才算转义」
    /// 是同一条判据的两半，改前只守了一边。
    #[test]
    fn a_row_final_escaped_pipe_is_not_the_row_terminator() {
        let blocks = parse_markdown("| a | b |\n|---|---|\n| x | y \\|\n");
        let MdBlock::Table { header, rows, .. } = &blocks[0] else {
            panic!("期望一张表：{blocks:?}");
        };
        assert_eq!(header.len(), 2, "夹具自证：两格表头成表");
        assert_eq!(rows[0].len(), 2, "转义竖线不分列：{rows:?}");
        assert_eq!(spans_text(&rows[0][0]), "x");
        assert_eq!(
            spans_text(&rows[0][1]),
            "y |",
            "行尾那格要留着用户写的竖线（改前那一格尾巴上挂着一个反斜杠）"
        );

        // 反面对照一：正常行尾分隔符照旧剥掉，不许多数出一格
        let term = parse_markdown("| a | b |\n|---|---|\n| x | y |\n");
        let MdBlock::Table { rows, .. } = &term[0] else {
            panic!("{term:?}");
        };
        assert_eq!(rows[0].len(), 2, "{term:?}");
        assert_eq!(spans_text(&rows[0][1]), "y");

        // 反面对照二：`\\|`＝转义的反斜杠＋真行尾分隔符 ⇒ 那道 `|` 仍该被剥掉
        let even = parse_markdown("| a | b |\n|---|---|\n| x | y \\\\|\n");
        let MdBlock::Table { rows, .. } = &even[0] else {
            panic!("{even:?}");
        };
        assert_eq!(rows[0].len(), 2, "{even:?}");
        assert_eq!(spans_text(&rows[0][1]), "y \\");
    }

    /// P465＝**吃字**：GFM 要求表头行与分隔行**格数相等**，不等则整块不成表。
    /// 改前 `table_shape` 只数分隔行有几格，表头随后被 `normalize_row` 裁到那个数
    /// ⇒ 用户写下的第三列在预览里静默消失（不报错、不留痕，唯一的线索是少一列）。
    #[test]
    fn p465_a_header_that_disagrees_with_the_delimiter_row_is_not_a_table() {
        let src = "| 甲 | 乙 | 丙 |\n|--|--|\n| 1 | 2 | 3 |\n";
        let blocks = parse_markdown(src);
        assert!(
            !blocks.iter().any(|b| matches!(b, MdBlock::Table { .. })),
            "格数不符那一形不许当表：{blocks:?}"
        );
        let joined = blocks
            .iter()
            .map(|b| match b {
                MdBlock::Paragraph { spans } => spans_text(spans),
                MdBlock::ListItem { spans, .. } => spans_text(spans),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        for word in ["甲", "乙", "丙", "1", "2", "3"] {
            assert!(joined.contains(word), "{word} 从正文里消失了：{joined:?}");
        }
        // 对照一：等格仍成表（不许把判据整体收紧成"永远不成表"蒙过这一格）
        let ok = parse_markdown("| 甲 | 乙 |\n|--|--|\n| 1 | 2 |\n");
        assert!(
            matches!(&ok[0], MdBlock::Table { header, .. } if header.len() == 2),
            "{ok:?}"
        );
        // 对照二：多出来的格在**数据行**那一侧仍按 GFM 裁掉——规范只要求表头与分隔行等格
        let extra = parse_markdown("| 甲 | 乙 |\n|--|--|\n| 1 | 2 | 3 |\n");
        let MdBlock::Table { rows, .. } = &extra[0] else {
            panic!("数据行多格那一形仍该是表：{extra:?}");
        };
        assert_eq!(rows[0].len(), 2, "数据行多出来的格按 GFM 裁掉：{rows:?}");
    }

    /// GFM 表格的定界行与表体边界（对拍 cmark-gfm）：
    /// * 分隔格只能是可选的冒号 + 至少一个连字符 + 可选冒号，格内空白和多余冒号
    ///   不接受；空格/Tab 作为格两侧空白可以；整行全是连字符的 `---` 是 setext
    ///   标题下划线（`| a |` 后接 `---` 成二级标题），不能抢成表格分隔行。
    /// * 表体行不要求含 `|`：`baz` 是补空列的一行；直到空行或新块（标题/引用/
    ///   列表/围栏/分隔线/缩进代码/注释）才断表；表内再出现表头+分隔行或链接/
    ///   脚注定义行仍是普通数据行（定义行不进入定义表）。旧实现只认含 `|` 的行、
    ///   分隔格用 `trim_matches` 乱抹内部空白/冒号，这些形状全错。
    #[test]
    fn gfm_table_delimiter_grammar_and_body_row_boundaries() {
        let is_table = |src: &str| {
            parse_markdown(src)
                .iter()
                .any(|b| matches!(b, MdBlock::Table { .. }))
        };
        for src in [
            "| a | b |\n| -- -- | --- |\n| c | d |",
            "| a | b |\n| - - - | --- |\n| c | d |",
            "| a | b |\n| ::-- | --- |\n| c | d |",
            "| a | b |\n| --:: | --- |\n| c | d |",
            "| a | b |\n| : | --- |\n| c | d |",
            "| a | b |\n| --- | --- | |",
            "| a | b |\n| --- | --- | x",
            "| a | b |\n|\u{00A0}---\u{00A0}|---|",
        ] {
            assert!(!is_table(src), "分隔格非法不应成表：{src:?}");
        }
        // Tab 是分隔行合法的空白（cmark-gfm 接受）。
        let blocks = parse_markdown("| a | b |\n|\t---\t|\t---\t|\n| c | d |");
        let MdBlock::Table {
            align,
            header,
            rows,
        } = &blocks[0]
        else {
            panic!("Tab 分隔行应成表：{blocks:?}");
        };
        assert_eq!(align, &vec![MdAlign::Left, MdAlign::Left]);
        assert_eq!(spans_text(&header[0]), "a");
        assert_eq!(rows.len(), 1);
        assert_eq!(spans_text(&rows[0][1]), "d");
        // 两侧冒号/无竖线的一列分隔行仍是合法表格；纯连字符让位给 setext。
        for (src, want) in [
            ("| a |\n:---", MdAlign::Left),
            ("| a |\n-:", MdAlign::Right),
            ("| a |\n:---:", MdAlign::Center),
        ] {
            let blocks = parse_markdown(src);
            match &blocks[0] {
                MdBlock::Table { align, .. } => assert_eq!(align[0], want, "{src:?}"),
                other => panic!("{src:?} 应成一列表格：{other:?}"),
            }
        }
        for src in ["| a |\n---", "| a |\n-", "| a |\n----", "| a |\n---\t"] {
            let blocks = parse_markdown(src);
            assert!(
                matches!(&blocks[..], [MdBlock::Heading { level: 2, spans }] if spans_text(spans) == "| a |"),
                "{src:?} 应是二级 setext 标题而非表格：{blocks:?}"
            );
        }
        // 表体：无竖线的普通行也是数据行（补空列），直到空行才断。
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n| c | d |\nbaz\nqux");
        let MdBlock::Table { rows, .. } = &blocks[0] else {
            panic!("应成表：{blocks:?}");
        };
        assert_eq!(rows.len(), 3);
        assert_eq!(spans_text(&rows[1][0]), "baz");
        assert!(rows[1][1].is_empty());
        assert_eq!(spans_text(&rows[2][0]), "qux");
        // 新块在表体里断表。
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n# heading | x\nbaz");
        assert!(
            matches!(&blocks[0], MdBlock::Table { rows, .. } if rows.is_empty()),
            "标题行不能成数据行：{blocks:?}"
        );
        let MdBlock::Heading { level, spans } = &blocks[1] else {
            panic!("应出标题块：{blocks:?}");
        };
        assert_eq!(*level, 1);
        assert_eq!(spans_text(spans), "heading | x");
        assert!(
            matches!(&blocks[2], MdBlock::Paragraph { spans } if spans_text(spans) == "baz"),
            "{blocks:?}"
        );
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n> quote | x\nbaz");
        assert!(
            matches!(&blocks[0], MdBlock::Table { rows, .. } if rows.is_empty())
                && matches!(&blocks[1], MdBlock::Quote { .. }),
            "引用行不能成数据行：{blocks:?}"
        );
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n- item | x");
        assert!(
            matches!(&blocks[0], MdBlock::Table { rows, .. } if rows.is_empty())
                && matches!(&blocks[1], MdBlock::ListItem { spans, .. } if spans_text(spans) == "item | x"),
            "列表行不能成数据行：{blocks:?}"
        );
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n~~~ | x\nbaz\n~~~");
        assert!(
            matches!(&blocks[0], MdBlock::Table { rows, .. } if rows.is_empty())
                && matches!(&blocks[1], MdBlock::CodeBlock { lang: Some(lang), lines } if lang == "|" && lines == &vec!["baz".to_owned()]),
            "围栏行不能成数据行：{blocks:?}"
        );
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n| c | d |\n---");
        assert!(
            matches!(&blocks[0], MdBlock::Table { rows, .. } if rows.len() == 1)
                && matches!(&blocks[1], MdBlock::Rule),
            "分隔线应断表：{blocks:?}"
        );
        // 缩进行先断表（行本身是否成缩进代码块见既有 indented_code 的空行判据）。
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n    indented | x");
        assert!(
            matches!(&blocks[0], MdBlock::Table { rows, .. } if rows.is_empty()),
            "缩进行不能成数据行：{blocks:?}"
        );
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n<!-- comment -->\nbaz");
        assert!(
            matches!(&blocks[..], [MdBlock::Table { rows, .. }, MdBlock::Paragraph { spans }]
                if rows.is_empty() && spans_text(spans) == "baz"),
            "注释行断表且本身隐去：{blocks:?}"
        );
        // 表内的「第二个表格」与链接/脚注定义行都仍是普通数据行。
        let blocks = parse_markdown(
            "| a | b |\n| --- | --- |\n| c | d |\n| e | f |\n| --- | --- |\n| g | h |",
        );
        assert_eq!(blocks.len(), 1, "不应另起第二张表：{blocks:?}");
        let MdBlock::Table { rows, .. } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        assert_eq!(rows.len(), 4);
        assert_eq!(spans_text(&rows[2][0]), "---");
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n[x]: /url\n\n[x]");
        let MdBlock::Table { rows, .. } = &blocks[0] else {
            panic!("定义行应留在表体：{blocks:?}");
        };
        assert_eq!(rows.len(), 1);
        assert_eq!(spans_text(&rows[0][0]), "[x]: /url");
        let MdBlock::Paragraph { spans } = &blocks[1] else {
            panic!("{blocks:?}");
        };
        assert_eq!(spans_text(spans), "[x]");
        assert!(
            spans.iter().all(|s| !s.is_link()),
            "表体里的定义行不该进定义表：{blocks:?}"
        );
        let blocks = parse_markdown("| a | b |\n| --- | --- |\n[^1]: note\n\n[^1]");
        assert!(
            matches!(&blocks[0], MdBlock::Table { rows, .. } if rows.len() == 1 && spans_text(&rows[0][0]) == "[^1]: note")
                && !blocks
                    .iter()
                    .any(|b| matches!(b, MdBlock::Footnotes { .. }))
                && matches!(blocks.get(1), Some(MdBlock::Paragraph { spans }) if spans_text(spans) == "[^1]"),
            "表体里的脚注定义行也不该成定义：{blocks:?}"
        );
    }

    /// P376（池 ⑬）：行内代码段里的 `*` 是**字面量**，不参与样式开关。
    #[test]
    fn code_span_keeps_asterisks_literal() {
        assert_eq!(inline("`a**b**c`"), vec![code("a**b**c")], "代码段整段原样");
        assert_eq!(
            inline("`2 * 3`"),
            vec![code("2 * 3")],
            "代码段里的单个 `*` 也不许被吃掉"
        );

        // 反面对照：代码段**外**的标记照常开关样式
        assert_eq!(
            inline("`x` *y* **z**"),
            vec![
                code("x"),
                MdSpan::plain(" "),
                styled("y", MD_ITALIC),
                MdSpan::plain(" "),
                styled("z", MD_BOLD),
            ],
            "代码段外仍是既定语义"
        );
    }

    /// 双反引号成串：内含单反引号。
    #[test]
    fn code_span_accepts_backtick_runs() {
        assert_eq!(inline("``a`b``"), vec![code("a`b")]);
        assert_eq!(inline("`` x ``"), vec![code("x")], "首尾各一空格被剥掉");
        // 找不到同长闭串时按字面量，不吃掉后文
        assert_eq!(inline("``未闭合"), vec![MdSpan::plain("``未闭合")]);
    }

    /// 反引号串闭合代码段要求与开串**等长**（CommonMark「backtick string of equal length」）：
    /// 双反引号不能给单反引号收口，三反引号也不能给双反引号收口；找不到等长串时
    /// 整段按字面量，而不是拿更长串的一半当闭合。
    #[test]
    fn code_span_closer_must_match_the_opening_run_length() {
        assert_eq!(
            inline("`a``b`"),
            vec![code("a``b")],
            "中间的双反引号不是单反引号代码段的闭合，真正的等长闭串在末尾"
        );
        assert_eq!(
            inline("`a``"),
            vec![MdSpan::plain("`a``")],
            "只有更长的反引号串时不能拆出一段代码"
        );
        assert_eq!(
            inline("``a```"),
            vec![MdSpan::plain("``a```")],
            "三反引号不能给双反引号收口"
        );
    }

    /// 行内代码段里的行尾：行尾空格、Tab、反斜杠都是内容（不按硬换行/转义处理），
    /// 换行统一折成空格；正文则要摘掉行尾空格和硬换行反斜杠。旧实现在段落组装时
    /// 逐行 trim 并把行尾反斜杠摘掉、硬换行在文本里留下真实换行符，导致代码段
    /// 的行尾内容丢失/换行符残留；另外全空格代码段（3 个及以上空格）也被
    /// trim_code_backticks 误剥。
    #[test]
    fn code_spans_keep_line_end_tails_and_fold_line_endings() {
        let code_text = |src: &str| -> String {
            let blocks = parse_markdown(src);
            let mut out = String::new();
            for b in blocks {
                let spans = match b {
                    MdBlock::Paragraph { spans } => spans,
                    MdBlock::ListItem { spans, .. } => spans,
                    _ => Vec::new(),
                };
                for s in spans {
                    if s.style & MD_CODE != 0 {
                        out.push_str(&s.text);
                    }
                }
            }
            out
        };
        let plain = |src: &str| -> String {
            let blocks = parse_markdown(src);
            let spans = match &blocks[0] {
                MdBlock::Paragraph { spans } => spans,
                other => panic!("期望一个段落：{other:?}"),
            };
            spans.iter().map(|s| s.text.as_str()).collect()
        };
        // 软换行折成空格；行尾空格与 Tab 在代码段里原样保留。
        assert_eq!(code_text("`a\nb`"), "a b");
        assert_eq!(code_text("`a \nb`"), "a  b");
        assert_eq!(code_text("`a\t\nb`"), "a\t b");
        // 硬换行（行尾两个空格或反斜杠）在代码段里也只是内容：空格保留、反斜杠保留，
        // 换行折成空格；三空格也是内容。
        assert_eq!(code_text("`a  \nb`"), "a   b");
        assert_eq!(code_text("`a   \nb`"), "a    b");
        assert_eq!(code_text("`a\\\nb`"), "a\\ b");
        assert_eq!(code_text("`a\\  \nb`"), "a\\   b");
        // 续行行首缩进仍是块级空白，代码段里也不保留；首尾空格按规则裁剪。
        assert_eq!(code_text("`a\n  b`"), "a b");
        assert_eq!(code_text("` a\nb `"), "a b");
        assert_eq!(code_text("` a\nb`"), " a b");
        // 全空格代码段不裁剪（首尾都是空格但不是“不全由空格组成”）。
        assert_eq!(code_text("`   `"), "   ");
        assert_eq!(code_text("`  `"), "  ");
        assert_eq!(code_text("` `"), " ");
        assert_eq!(code_text("` \n `"), "  ");
        // 列表项里同样保留行尾内容。
        assert_eq!(code_text("- `a  \nb`"), "a   b");
        // 普通正文对照：硬换行摘标记、软换行折成空格，Tab 不摘。
        assert_eq!(plain("x  \ny"), "x\ny");
        assert_eq!(plain("x\\\ny"), "x\ny");
        assert_eq!(plain("x \ny"), "x y");
        assert_eq!(plain("x\t\ny"), "x\t y");
        assert_eq!(plain("x  \t\ny"), "x  \t y");
        assert_eq!(plain("a\\  \nb"), "a\\\nb");
    }
    #[test]
    fn inline_styles_toggle_and_merge() {
        let spans = inline("**粗**斜*体*普通`code`");
        assert_eq!(
            spans,
            vec![
                styled("粗", MD_BOLD),
                MdSpan::plain("斜"),
                styled("体", MD_ITALIC),
                MdSpan::plain("普通"),
                code("code"),
            ]
        );
    }

    /// 下划线粗斜体、删除线、嵌套：真实 .md 里最常见的四种。
    #[test]
    fn underscore_strike_and_nested_emphasis() {
        assert_eq!(
            inline("__粗__ _斜_ ~~删~~"),
            vec![
                styled("粗", MD_BOLD),
                MdSpan::plain(" "),
                styled("斜", MD_ITALIC),
                MdSpan::plain(" "),
                styled("删", MD_STRIKE),
            ]
        );
        assert_eq!(
            inline("**粗 *both* 粗**"),
            vec![
                styled("粗 ", MD_BOLD),
                styled("both", MD_BOLD | MD_ITALIC),
                styled(" 粗", MD_BOLD),
            ]
        );
        assert_eq!(
            inline("***三合一***"),
            vec![styled("三合一", MD_BOLD | MD_ITALIC)]
        );
    }

    /// v1 的开关式语义（未闭合一路染到行尾）换成「要求闭合」：
    /// 少一个闭栏时整段按字面量，而不是把后半行染色。
    #[test]
    fn unclosed_marker_stays_literal() {
        assert_eq!(inline("**粗但没闭栏"), vec![MdSpan::plain("**粗但没闭栏")]);
        assert_eq!(inline("尾随星号*"), vec![MdSpan::plain("尾随星号*")]);
        // 空内容不成段
        assert_eq!(inline("** **"), vec![MdSpan::plain("** **")]);
    }

    #[test]
    fn backslash_escapes_keep_punctuation_literal() {
        assert_eq!(inline("\\*不是斜体\\*"), vec![MdSpan::plain("*不是斜体*")]);
        assert_eq!(
            inline("a\\b"),
            vec![MdSpan::plain("a\\b")],
            "非标点不脱转义符"
        );
    }

    #[test]
    fn links_images_and_autolinks_carry_target() {
        assert_eq!(
            inline("看 [文档](https://e.io/a) 吧"),
            vec![
                MdSpan::plain("看 "),
                MdSpan {
                    text: "文档".into(),
                    style: MD_LINK,
                    link: Some("https://e.io/a".into()),
                },
                MdSpan::plain(" 吧"),
            ]
        );
        // 标签内的强调继承链接目标
        assert_eq!(
            inline("[**粗链**](http://x)"),
            vec![MdSpan {
                text: "粗链".into(),
                style: MD_BOLD | MD_LINK,
                link: Some("http://x".into()),
            }]
        );
        assert_eq!(
            inline("![图](C:/a/b.png)"),
            vec![MdSpan {
                text: "图".into(),
                style: MD_IMAGE | MD_LINK,
                link: Some("C:/a/b.png".into()),
            }]
        );
        assert_eq!(
            inline("<https://auto.io>"),
            vec![MdSpan {
                text: "https://auto.io".into(),
                style: MD_LINK,
                link: Some("https://auto.io".into()),
            }]
        );
        // 空目标是合法链接（CommonMark）；带标题仍成链，未闭合才按字面量。
        assert_eq!(
            inline("[空]( )"),
            vec![MdSpan {
                text: "空".into(),
                style: MD_LINK,
                link: Some(String::new()),
            }]
        );
        assert_eq!(
            inline("[带标题](https://e.io \"题外话\")"),
            vec![MdSpan {
                text: "带标题".into(),
                style: MD_LINK,
                link: Some("https://e.io".into()),
            }]
        );
        // 未闭合的 `[文字](` 按字面量留着，而里面那串裸 URL **照旧**认成链接。
        // 这条判据改过：原本断的是整串原样，那是「还没有裸 URL 识别」时的产物；
        // GFM 的 autolink literal 在正文里扫 URL，不因前面有个失败的 `[` 就放过。
        assert_eq!(
            inline("[没闭括号](https://e.io"),
            vec![
                MdSpan::plain("[没闭括号]("),
                MdSpan {
                    text: "https://e.io".into(),
                    style: MD_LINK,
                    link: Some("https://e.io".into()),
                },
            ],
            "方括号那截仍是字面量，URL 那截是链接"
        );
    }

    /// CommonMark 的 `<…>` 目标：尖括号内允许空白，整段路径才是目标；
    /// 目标后还可跟空格与标题。旧 link_dest 先剥尖括号再按空白切首段 ⇒
    /// `<C:/My Docs/a.md>` 被截成 `C:/My`；带标题时因要求整串以 `>` 结尾，
    /// 把尖括号和标题一起吞进目标。引用式定义侧一直支持尖括号内空白，两边分叉。
    #[test]
    fn angle_bracket_link_targets_keep_spaces_and_ignore_titles() {
        let linked = |src: &str| -> Vec<(String, String)> {
            inline(src)
                .into_iter()
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        assert_eq!(
            linked("[文档](<C:/My Docs/a.md>)"),
            vec![("文档".to_owned(), "C:/My Docs/a.md".to_owned())],
            "尖括号内的空格属于目标本身，不能按空白截断"
        );
        assert_eq!(
            linked("[带标题](<https://e.io/a b> \"标题 (含空格)\")"),
            vec![("带标题".to_owned(), "https://e.io/a b".to_owned())],
            "尖括号目标后的标题不进入目标"
        );
        assert_eq!(
            linked("![图](<C:/My Pictures/甲 乙.png>)"),
            vec![("图".to_owned(), "C:/My Pictures/甲 乙.png".to_owned())]
        );
        // 对照：不带尖括号的目标仍在第一个空白处结束，标题被忽略。
        assert_eq!(
            linked("[带标题](https://e.io \"题外话\")"),
            vec![("带标题".to_owned(), "https://e.io".to_owned())]
        );
        assert_eq!(
            inline("[空](<>)"),
            vec![MdSpan {
                text: "空".into(),
                style: MD_LINK,
                link: Some(String::new()),
            }]
        );
    }

    /// 链接目标的字符集与分隔按 CommonMark：裸目标不能含空格或 ASCII 控制字符
    /// （U+0000–1F、U+007F，含行尾与软换行），遇之即止且括号须平衡——空格在平衡
    /// 括号内也算非法（`a(b c)` 不成链，`a(b\u{A0}c)` 合法，因为 NBSP 不是空白）；
    /// 尖括号目标不能含行尾（LF/CR/软换行），但可含其它控制字符与空白；
    /// 链接分隔只认空格/Tab/行尾，NBSP、全角空格是裸目标内容。
    /// 旧实现用 `char::is_whitespace()` 裁空白、在括号深度里吞空格、不拒控制字符，
    /// 还因软换行折叠成空格而分不清 `<a\nb>` 与 `<a b>`。
    #[test]
    fn link_destinations_enforce_control_and_whitespace_rules() {
        let lined = |src: &str| -> Vec<(String, String)> {
            parse_markdown(src)
                .into_iter()
                .flat_map(|b| match b {
                    MdBlock::Paragraph { spans } => spans,
                    _ => Vec::new(),
                })
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        let u = |s: &str| s.to_owned();
        // 裸目标含非空白控制字符（0x00/0x01/0x1F/0x7F，含平衡括号内）⇒ 不成链。
        for src in [
            "[x](a\u{0000}b)",
            "[x](a\u{0001}b)",
            "[x](a\u{001F}b)",
            "[x](a\u{007F}b)",
            "[x](a(b\u{0001})c)",
        ] {
            assert_eq!(lined(src), Vec::<(String, String)>::new(), "{src:?}");
        }
        // 平衡括号内的空格/Tab/换行都不合法；裸目标括号必须平衡，遇空白即止。
        for src in [
            "[x](a(b c))",
            "[x](a(b\tc))",
            "[x](a(b\nc))",
            "[x](a(b)c d)",
        ] {
            assert_eq!(lined(src), Vec::<(String, String)>::new(), "{src:?}");
        }
        // 尖括号目标不许含行尾（软换行、硬换行两种、CR），但可含 Tab/控制字符/NBSP。
        for src in [
            "[x](<a\nb>)",
            "[x](<a  \nb>)",
            "[x](<a\\\nb>)",
            "[x](<a\rb>)",
        ] {
            assert_eq!(lined(src), Vec::<(String, String)>::new(), "{src:?}");
        }
        assert_eq!(lined("[x](<a\tb>)"), vec![(u("x"), u("a\tb"))]);
        assert_eq!(lined("[x](<a\u{0001}b>)"), vec![(u("x"), u("a\u{0001}b"))]);
        assert_eq!(lined("[x](<a\u{00A0}b>)"), vec![(u("x"), u("a\u{00A0}b"))]);
        // 裸目标里的 NBSP/全角空格不是空白：整段留在目标里，不被当分隔或裁掉。
        assert_eq!(lined("[x](a\u{00A0}b)"), vec![(u("x"), u("a\u{00A0}b"))]);
        assert_eq!(lined("[x](a\u{3000}b)"), vec![(u("x"), u("a\u{3000}b"))]);
        assert_eq!(
            lined("[x](a(b\u{00A0}c))"),
            vec![(u("x"), u("a(b\u{00A0}c)"))]
        );
        assert_eq!(
            lined("[x](\u{00A0}/url)"),
            vec![(u("x"), u("\u{00A0}/url"))]
        );
        assert_eq!(
            lined("[x](/url\u{00A0}\"title\")"),
            vec![(u("x"), u("/url\u{00A0}\"title\""))]
        );
        assert_eq!(
            lined("[x](/url\u{00A0})"),
            vec![(u("x"), u("/url\u{00A0}"))]
        );
        // 换行作为组件分隔合法；裸目标遇换行即止，其后可接标题；裸目标内含换行不成链。
        assert_eq!(lined("[x](\n/url)"), vec![(u("x"), u("/url"))]);
        assert_eq!(lined("[x](/url\n)"), vec![(u("x"), u("/url"))]);
        assert_eq!(lined("[x](/url\n\"t\")"), vec![(u("x"), u("/url"))]);
        assert_eq!(lined("[x](a\nb)"), Vec::<(String, String)>::new());
        // 软换行在引用标签里规范化为空格（`[foo\nbar]` 匹配 `[foo bar]: /url`）。
        assert_eq!(
            lined("[foo\nbar]\n\n[foo bar]: /url"),
            vec![(u("foo bar"), u("/url"))]
        );
        assert_eq!(
            lined("[x][foo\nbar]\n\n[foo bar]: /url"),
            vec![(u("x"), u("/url"))]
        );
    }
    /// 找链接的闭合 `)` 不能把「目标里的括号」和「标题里的括号」都当层级：
    /// 尖括号目标中的 `)` 是目标内容，引号标题里的 `)` 是标题内容。旧 find_paren
    /// 无条件计数所有括号 ⇒ `<C:/Docs/1) 引言.md>` 提前收口且无闭合 `>`（整条不成链），
    /// 带 `)` 的标题则让链接在标题中间结束、后面的 `")` 泄漏成正文。
    #[test]
    fn parens_inside_link_titles_and_angle_targets_do_not_end_the_link() {
        let linked = |src: &str| -> Vec<(String, String)> {
            inline(src)
                .into_iter()
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        assert_eq!(
            linked("[文档](<C:/Docs/1) 引言.md>)"),
            vec![("文档".to_owned(), "C:/Docs/1) 引言.md".to_owned())],
            "尖括号目标里的 ) 属于目标，不能提前结束链接"
        );
        let title_with_paren = r#"[网址](https://e.io/a "备注 )")"#;
        assert_eq!(
            inline(title_with_paren),
            vec![MdSpan {
                text: "网址".into(),
                style: MD_LINK,
                link: Some("https://e.io/a".into()),
            }],
            "双引号标题里的 ) 不能让链接提前收口并留下尾巴"
        );
        let angle_title = r#"[网址](<https://e.io/a b> "备注 )")"#;
        assert_eq!(
            linked(angle_title),
            vec![("网址".to_owned(), "https://e.io/a b".to_owned())]
        );
        assert_eq!(spans_text(&inline(angle_title)), "网址", "不得留下尾巴");
        // 对照：目标自身的平衡括号仍留在目标里。
        assert_eq!(
            linked("[维基](https://e.io/a_(b))"),
            vec![("维基".to_owned(), "https://e.io/a_(b)".to_owned())]
        );
    }

    /// 行内链接的标题与目标必须用空白分隔（`<a b>"title"`/`<a b>(title)` 整条不成链），
    /// 括号标题里不许有未转义的 `(`（`(ti(t)le)` 不成链，`(ti\)tle)` 与 `(a\(b)` 合法），
    /// 标题后只允许空白再接 `)`。旧 `find_paren` 对括号标题按深度计嵌套且不检查
    /// 目标与标题间的空白，`[x](/url (ti(t)le))`、`[x](<a b>"title")` 都被错误接受。
    /// 空白分隔按 CommonMark 规范接受空格、Tab、换行（commonmark.js 现量拒绝 Tab，
    /// 与定义行同属参考实现偏差，按规范来）。
    #[test]
    fn inline_link_title_separation_and_paren_rules() {
        let linked = |src: &str| -> Vec<(String, String)> {
            inline(src)
                .into_iter()
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        let u = |s: &str| s.to_owned();
        // 合法：带转义括号的括号标题、有空白分隔的括号/引号标题、括号标题后空白。
        for (src, dest) in [
            ("[x](/url (title))", "/url"),
            ("[x](/url (ti\\)tle))", "/url"),
            ("[x](/url (a\\(b))", "/url"),
            ("[x](/url (a\\)b))", "/url"),
            ("[x](/url (title) )", "/url"),
            ("[x](/url  \"title\")", "/url"),
            ("[x](<a b> \"title\")", "a b"),
            ("[x](<a b> (title))", "a b"),
            ("[x](/url\n\"title\")", "/url"),
            ("[x](/url\t\"title\")", "/url"),
        ] {
            assert_eq!(linked(src), vec![(u("x"), u(dest))], "{src:?} 应是合法链接");
        }
        // 非法：括号标题内未转义 `(`、目标与标题紧贴、标题后多余内容、未闭合标题。
        for src in [
            "[x](/url (ti(t)le))",
            "[x](/url (a(b)))",
            "[x](<a b>\"title\")",
            "[x](<url>\"title\")",
            "[x](<a b>(title))",
            "[x](/url (title) extra)",
            "[x](/url \"title\" junk)",
            "[x](/url not a title)",
            "[x](/url \"title\" \"second\")",
            "[x](/url \"title)",
            "[x](/url (title)",
            "[x](/url \"a\" (b))",
        ] {
            assert_eq!(
                linked(src),
                Vec::<(String, String)>::new(),
                "{src:?} 不成链"
            );
            assert_eq!(inline(src), vec![MdSpan::plain(src)], "{src:?} 原样字面量");
        }
        // 对照：无空白时引号/括号属于裸目标的一部分，括号仍按平衡计入。
        assert_eq!(
            linked("[x](/url\"title\")"),
            vec![(u("x"), u("/url\"title\""))]
        );
        assert_eq!(linked("[x](/url((ok)))"), vec![(u("x"), u("/url((ok))"))]);
        // 对照：双引号标题里转义的匹配引号仍是标题内容。
        assert_eq!(linked("[x](/url \"ti\\\"tle\")"), vec![(u("x"), u("/url"))]);
        // 空目标是合法链接，只是没有可点击目标。
        for src in ["[x]()", "[x](<>)"] {
            assert_eq!(
                inline(src),
                vec![MdSpan {
                    text: "x".into(),
                    style: MD_LINK,
                    link: Some(String::new()),
                }],
                "{src:?}"
            );
        }
    }
    /// 链接标签里的 `]` 只有**未被转义**才算收口；写在行内代码段里的 `]` 也属于
    /// 代码内容。旧 find_bracket 无条件计数 ⇒ `[a \] b](url)` 标签提前结束，
    /// `[a `]` b](url)` 被代码段里的 `]` 截断，两条合法链接都退回字面量。
    #[test]
    fn escaped_and_code_span_brackets_do_not_close_link_labels() {
        assert_eq!(
            inline("[a \\] b](https://e.io)"),
            vec![MdSpan {
                text: "a ] b".into(),
                style: MD_LINK,
                link: Some("https://e.io".into()),
            }]
        );
        let spans = inline("[a `]` b](https://e.io)");
        assert!(
            spans.iter().all(|s| s.is_link()),
            "整段都应在链接里：{spans:?}"
        );
        assert_eq!(spans_text(&spans), "a ] b");
        assert!(
            spans
                .iter()
                .all(|s| s.link.as_deref() == Some("https://e.io")),
            "代码段与文字都继承同一目标：{spans:?}"
        );
        // 对照：成对的嵌套方括号仍是标签文字，不能被当成收口。
        assert_eq!(
            inline("[a [b] c](https://e.io)"),
            vec![MdSpan {
                text: "a [b] c".into(),
                style: MD_LINK,
                link: Some("https://e.io".into()),
            }]
        );
    }

    /// 裸 URL 也是链接（GFM 的 autolink literal）。改前粘贴进来的 `https://…` 只是普通文字，
    /// 同一段里 `[文字](url)` 与 `<url>` 都能点——能不能点取决于写法，这说不通。
    #[test]
    fn bare_urls_become_clickable_links() {
        let links = |src: &str| -> Vec<(String, String)> {
            inline_with(src, &LinkDefs::default())
                .iter()
                .filter(|s| s.is_link())
                .map(|s| (s.text.clone(), s.link.clone().unwrap_or_default()))
                .collect()
        };
        assert_eq!(
            links("看 https://example.com/a?b=1 吧"),
            vec![(
                "https://example.com/a?b=1".to_owned(),
                "https://example.com/a?b=1".to_owned()
            )]
        );
        assert_eq!(
            links("访问 www.example.com/x"),
            vec![(
                "www.example.com/x".to_owned(),
                "https://www.example.com/x".to_owned()
            )],
            "显示文本原样，交出去的目标补 https://"
        );
        assert_eq!(
            links("见https://x.com/a，谢谢"),
            vec![("https://x.com/a".to_owned(), "https://x.com/a".to_owned())],
            "中文标点直接收尾（非 ASCII 不进 URL 本体）"
        );
        assert_eq!(
            links("见 https://x.com/a. 下一句"),
            vec![("https://x.com/a".to_owned(), "https://x.com/a".to_owned())],
            "行尾的英文句号不算进链接"
        );
        assert_eq!(
            links("(https://x.com/a_(b))"),
            vec![(
                "https://x.com/a_(b)".to_owned(),
                "https://x.com/a_(b)".to_owned()
            ),],
            "右括号按配对算"
        );
        assert_eq!(
            links("打开 https://x.com/?q=1&amp;r=2 看"),
            vec![(
                "https://x.com/?q=1&amp;r=2".to_owned(),
                "https://x.com/?q=1&r=2".to_owned()
            )],
            "显示留原样、目标解实体（与 `[文字](url)` 同口径）"
        );
        // URL 里的 `_` 不许被当成斜体记号
        let under = inline_with("看 https://x.com/a_b_c 吧", &LinkDefs::default());
        assert!(under.iter().all(|s| s.style & MD_ITALIC == 0), "{under:?}");
        assert_eq!(spans_text(&under), "看 https://x.com/a_b_c 吧");

        // 反向的那些
        assert!(
            links("mywww.example.com").is_empty(),
            "前面是字母数字 ⇒ 不是链接起点"
        );
        assert!(links("`https://x.com/a`").is_empty(), "代码段里是内容");
        assert_eq!(
            links("[看 https://x.com](https://y.com)"),
            vec![("看 https://x.com".to_owned(), "https://y.com".to_owned())],
            "链接文字里的裸 URL 不许再套一层链接"
        );
        assert!(links("https://").is_empty(), "空 host 不是链接");
        assert!(links("www.x").is_empty(), "`www.` 后面没有点号不算域名");
    }

    /// P460＝**崩溃**：正文里只写一个 `www.`（后面什么都不跟，或只跟非 ASCII／空白）时，
    /// 本体扫到 `end=4`、行尾句点回退把它削到 `end=3` ⇒ `&literal[4..]` 越界 panic，
    /// 炸的是**整篇**解析（预览与大纲同一条路）。触发它不需要任何畸形写法，中文正文里
    /// 打「见 www.」就可能碰上。改前这一格红在 panic：byte index 4 is out of bounds of `www`。
    #[test]
    fn p460_bare_url_trimmed_below_the_www_prefix_is_plain_text_not_a_panic() {
        for src in [
            "www.",
            "见 www.中",
            "www..",
            "网址 www. 结尾",
            "第一行 www.\n第二行 甲",
        ] {
            let spans = inline_with(src, &LinkDefs::default());
            assert!(
                spans.iter().all(|s| !s.is_link()),
                "{src:?} 不是域名，不该产出链接"
            );
            // 逐字留在正文：这一串既不当链接、也不许被吞掉或改写字面
            let flat: String = src.chars().filter(|c| *c != '\n').collect();
            assert_eq!(spans_text(&spans).replace('\n', ""), flat, "{src:?}");
            // 整篇入口也跑一遍＝预览每帧真正调的那条路（行定义扫描＋脚注再映射）
            assert!(
                !parse_markdown(src).is_empty(),
                "{src:?} 走整篇解析时被这一 panic 炸掉＝预览整半黑掉"
            );
        }
        // 正对照不许跟着坏：同一判据下真域名照常成链接（摘掉 strip_prefix 换成恒 Some 的
        // 写法会让上面五格全绿而这一格红）
        let ok = inline_with("访问 www.example.com 吧", &LinkDefs::default());
        assert!(
            ok.iter()
                .any(|s| s.is_link() && s.link.as_deref() == Some("https://www.example.com")),
            "真域名那形不能被这次修补弄坏"
        );
    }

    /// 闭栏位置不合格就**跳过它继续往后找**，而不是放弃整对。GitHub `/markdown` 对同一串
    /// `**粗 ** 与 后**` 现量出 `<strong>粗 ** 与 后</strong>`＝这个行为是参照渲染器的行为；
    /// 改前只取第一个同种串，一看不合格就放弃整对，还会把后半截配成一个**假斜体段**。
    #[test]
    fn emphasis_skips_unusable_closers_and_keeps_looking() {
        assert_eq!(
            inline("**粗 ** 与 后**"),
            vec![styled("粗 ** 与 后", MD_BOLD)],
            "中间那串闭不了栏的 `**` 留在正文里，配对配到最后那一对"
        );
        // 反向对照：真的没有可用闭栏 ⇒ 照旧原样（防"继续找"变成乱配）
        assert_eq!(
            inline("**只有开栏没有闭栏"),
            vec![MdSpan::plain("**只有开栏没有闭栏")]
        );
    }

    /// 贴边（flanking）判据。**期望值不是我推的，是 GitHub `/markdown`（cmark-gfm）对同一串的输出**
    /// （2026-10-13 现量：六串一次送审，另拿本仓 40 行真实日志做整语料对拍＝强调数 31 比 31、
    /// 字面量残留 1 比 1、逐条文本相同）：
    ///
    /// * `是**“重点”**的部分` ⇒ GitHub 出**字面量**（前面是汉字、后面是全角引号 ⇒ 开不了栏）；
    /// * `定案的**收窄**，不是放开` ⇒ GitHub 出 `<strong>收窄</strong>`；
    /// * `foo_bar_baz`、`_词界_斜` ⇒ GitHub 出字面量（词内 `_` 不开样式）；
    /// * `正文收窄**，不是放开**` ⇒ 字面量。
    #[test]
    fn emphasis_flanking_matches_the_github_reference() {
        assert_eq!(
            inline("是**“重点”**的部分"),
            vec![MdSpan::plain("是**“重点”**的部分")],
            "GitHub 也不染这处粗体：改前我们把它一路染到行尾"
        );
        assert_eq!(
            inline("定案的**收窄**，不是放开"),
            vec![
                MdSpan::plain("定案的"),
                styled("收窄", MD_BOLD),
                MdSpan::plain("，不是放开"),
            ],
            "闭栏后面紧跟全角逗号照样成立（GitHub 出 <strong>收窄</strong>）"
        );
        assert_eq!(inline("foo_bar_baz"), vec![MdSpan::plain("foo_bar_baz")]);
        assert_eq!(
            inline("no_connect_this"),
            vec![MdSpan::plain("no_connect_this")]
        );
        assert_eq!(
            inline("_词界_斜"),
            vec![MdSpan::plain("_词界_斜")],
            "词内 `_` 禁，GitHub 同"
        );
        assert_eq!(
            inline("_词界_ 斜"),
            vec![styled("词界", MD_ITALIC), MdSpan::plain(" 斜")],
            "对照：闭栏后面是空格就成斜体"
        );
        assert_eq!(
            inline("正文收窄**，不是放开**"),
            vec![MdSpan::plain("正文收窄**，不是放开**")]
        );
        // 行首/行尾按空白算，串首尾的一对照常成立
        assert_eq!(inline("**粗**"), vec![styled("粗", MD_BOLD)]);
        assert_eq!(
            inline("*斜*体"),
            vec![styled("斜", MD_ITALIC), MdSpan::plain("体")]
        );
    }

    /// 强调贴边的“Unicode punctuation”按 CommonMark 0.31.2 定义＝ASCII 标点或
    /// Unicode 通用类别 P/S（cmark-gfm 的 utf8proc / commonmark.js 的 `/\p{P}\p{S}/u`）。
    /// 旧实现手写子集缺 `«`、`–`、`¿`、`„`、`©`、`°`、`←`、`〔〕`、`•`、`€`、`±`、`×` 等，
    /// 让 `foo*«bar»*`、`a*–b–*` 等 20/25 例被误渲染成斜体。
    #[test]
    fn emphasis_flanking_uses_unicode_punctuation_categories() {
        for src in [
            "foo*«bar»*",
            "*foo«*bar",
            "a*–b–*",
            "a*¿b¿*",
            "a*„b“*",
            "a*©b©*",
            "a*°b°*",
            "a*←b←*",
            "a*〔b〕*",
            "a*•b•*",
            "a*€b€*",
            "a*±b±*",
            "a*×b×*",
            "a*→b→*",
            "a*※b※*",
            "a*〜b〜*",
            "a*・b・*",
            "a*‚b‚*",
            "a*‛b‛*",
            "a*‹b›*",
            "a*～b～*",
            "a*【b】*",
            "foo_«bar»_",
            "是**“重点”**的部分",
        ] {
            assert_eq!(
                inline(src),
                vec![MdSpan::plain(src)],
                "{src:?} 按 Unicode 标点判据不该成强调"
            );
        }
        // 正面对照：两侧有空白时标点留在强调内容里（规范允许空白一侧放行）。
        assert_eq!(inline("*«bar»*"), vec![styled("«bar»", MD_ITALIC)]);
        assert_eq!(
            inline("a *–b–* c"),
            vec![
                MdSpan::plain("a "),
                styled("–b–", MD_ITALIC),
                MdSpan::plain(" c")
            ]
        );
        assert_eq!(
            inline("a *©b©* c"),
            vec![
                MdSpan::plain("a "),
                styled("©b©", MD_ITALIC),
                MdSpan::plain(" c")
            ]
        );
        assert_eq!(
            inline("a *„b“* c"),
            vec![
                MdSpan::plain("a "),
                styled("„b“", MD_ITALIC),
                MdSpan::plain(" c")
            ]
        );
        assert_eq!(
            inline("x *±y±* z"),
            vec![
                MdSpan::plain("x "),
                styled("±y±", MD_ITALIC),
                MdSpan::plain(" z")
            ]
        );
        assert_eq!(inline("_«foo»_"), vec![styled("«foo»", MD_ITALIC)]);
        assert_eq!(
            inline("a _–b–_ c"),
            vec![
                MdSpan::plain("a "),
                styled("–b–", MD_ITALIC),
                MdSpan::plain(" c")
            ]
        );
        // 正面：普通字母边界的强调不受影响；粗体前后贴 P/S 且外侧是字母 ⇒ 字面量。
        assert_eq!(
            inline("a*b*c"),
            vec![
                MdSpan::plain("a"),
                styled("b", MD_ITALIC),
                MdSpan::plain("c")
            ]
        );
        assert_eq!(inline("a**©b©**c"), vec![MdSpan::plain("a**©b©**c")]);
    }
    /// 强调闭栏的**前瞻扫描**只把真分隔符当候选：`\*`/`\_`/`\~` 是转义后的字面标点，
    /// 行内代码段里的同种字符是代码内容，都不能收口。旧 `next_emphasis_run` 逐字符找同种
    /// 字符 ⇒ `*a \* b*` 在转义处提前收口并留下孤立反斜杠和尾巴；`*a `b*c` d*` 在代码段
    /// 中间收口、反引号被拆散；粗体与删除线同病。
    #[test]
    fn emphasis_closers_skip_escaped_markers_and_code_spans() {
        assert_eq!(
            inline("*a \\* b*"),
            vec![styled("a * b", MD_ITALIC)],
            "转义星号是字面量，不能当闭栏"
        );
        assert_eq!(
            inline("_a \\_ b_"),
            vec![styled("a _ b", MD_ITALIC)],
            "转义下划线是字面量"
        );
        // 官方参考对 `**a \\** b**` 给的是 `<em><em>a *</em> b</em>*`：反斜杠转义的
        // 那颗 * 是文字，但紧随其后的未转义 * 仍是真定界符，会先与开栏配成斜体；
        // 样式位只记粗/斜不记嵌套层数，故是斜体 `a * b` 加尾部字面 `*`。
        assert_eq!(
            inline("**a \\** b**"),
            vec![styled("a * b", MD_ITALIC), MdSpan::plain("*")],
            "转义星号是文字，紧随的未转义 * 仍是定界符"
        );
        assert_eq!(
            inline("**a \\*\\* b**"),
            vec![styled("a ** b", MD_BOLD)],
            "两颗都转义的星号才是正文，粗体照常"
        );
        // GFM 删除线：`~~a \~~ b~~` 里转义的 `~` 是文字，紧随其后的单 `~` 与开栏的
        // `~~` 长度不等；cmark-gfm 把这对失配定界符连同中间的定界符一起摘掉，
        // 末尾 `~~` 再无开栏可配，整串保持字面量。
        assert_eq!(
            inline("~~a \\~~ b~~"),
            vec![MdSpan::plain("~~a ~~ b~~")],
            "删除线同样跳过转义；单双波浪号失配时整对摘掉"
        );
        assert_eq!(
            inline("~a \\~ b~"),
            vec![styled("a ~ b", MD_STRIKE)],
            "转义波浪号是正文，单 ~ 同长配对"
        );
        assert_eq!(
            inline("*a `b*c` d*"),
            vec![
                styled("a ", MD_ITALIC),
                styled("b*c", MD_ITALIC | MD_CODE),
                styled(" d", MD_ITALIC),
            ],
            "代码段里的 * 不能提前收口，反引号必须成对"
        );
        assert_eq!(
            inline("**a `b**c` d**"),
            vec![
                styled("a ", MD_BOLD),
                styled("b**c", MD_BOLD | MD_CODE),
                styled(" d", MD_BOLD),
            ],
            "粗体里的代码段同样受保护"
        );
        assert_eq!(
            inline("*a ``b`c*d`` e*"),
            vec![
                styled("a ", MD_ITALIC),
                styled("b`c*d", MD_ITALIC | MD_CODE),
                styled(" e", MD_ITALIC),
            ],
            "双反引号代码段按等长闭合串整段跳过"
        );
        // 对照：未配对的反引号只是字面量，不能把真正的闭栏一起吞掉。
        assert_eq!(inline("*a ` b*"), vec![styled("a ` b", MD_ITALIC)]);
        // 对照：转义的反引号不开代码段，紧随其后的 `*` 仍是可用的闭栏。
        assert_eq!(
            inline("*a \\`b* c*"),
            vec![styled("a `b", MD_ITALIC), MdSpan::plain(" c*")]
        );
        // 对照：转义的开栏仍不成样式。
        assert_eq!(inline("\\*a*"), vec![MdSpan::plain("*a*")]);
    }

    /// GFM 删除线的定界符规则（对拍 cmark-gfm / GitHub）：单个 `~` 与两个 `~~`
    /// 都能配对，但两端必须等长；三个及以上 `~` 整串是字面量；同种可以嵌套，
    /// 异种等长也可互包（`~a~~b~~c~`）；`*`/`_` 与 `~` 共用同一栈，先配上的会把
    /// 中间定界符摘掉（`**~~test**~~` 里的 `~~` 不再闭合）。旧实现只认 `~~`、
    /// 贪心找闭栏：`~Strikeout~` 不成删除线、`~~a \~~ b~~` 错成删除线、
    /// `a ~~~foo~~~ b` 却把中间的 `~~` 配成删除线。
    #[test]
    fn strikethrough_delimiters_match_gfm_single_double_and_nesting() {
        assert_eq!(inline("~Strikeout~"), vec![styled("Strikeout", MD_STRIKE)]);
        assert_eq!(
            inline("~~Strikeout~~"),
            vec![styled("Strikeout", MD_STRIKE)]
        );
        assert_eq!(
            inline("~single~ and ~~double~~"),
            vec![
                styled("single", MD_STRIKE),
                MdSpan::plain(" and "),
                styled("double", MD_STRIKE),
            ]
        );
        assert_eq!(inline("~foo~~"), vec![MdSpan::plain("~foo~~")]);
        assert_eq!(inline("~~foo~"), vec![MdSpan::plain("~~foo~")]);
        assert_eq!(
            inline("a ~~~foo~~~ b"),
            vec![MdSpan::plain("a ~~~foo~~~ b")]
        );
        assert_eq!(
            inline("a ~~~~foo~~~~ b"),
            vec![MdSpan::plain("a ~~~~foo~~~~ b")]
        );
        assert_eq!(inline("~~a ~~~ b~~"), vec![styled("a ~~~ b", MD_STRIKE)]);
        assert_eq!(
            inline("~foo ~~bar~~ baz~"),
            vec![styled("foo bar baz", MD_STRIKE)]
        );
        assert_eq!(inline("~a~~b~~c~"), vec![styled("abc", MD_STRIKE)]);
        assert_eq!(inline("~~a~b~c~~"), vec![styled("abc", MD_STRIKE)]);
        assert_eq!(
            inline("~~foo~~bar~~baz~~"),
            vec![
                styled("foo", MD_STRIKE),
                MdSpan::plain("bar"),
                styled("baz", MD_STRIKE),
            ]
        );
        assert_eq!(inline("~a~~b~"), vec![styled("a~~b", MD_STRIKE)]);
        assert_eq!(inline("~~a~b~~"), vec![styled("a~b", MD_STRIKE)]);
        assert_eq!(
            inline("No ~mismatch~~"),
            vec![MdSpan::plain("No ~mismatch~~")]
        );
        assert_eq!(
            inline("~foo~bar"),
            vec![styled("foo", MD_STRIKE), MdSpan::plain("bar")]
        );
        assert_eq!(
            inline("foo~bar~baz"),
            vec![
                MdSpan::plain("foo"),
                styled("bar", MD_STRIKE),
                MdSpan::plain("baz"),
            ]
        );
        assert_eq!(
            inline("foo ~ bar ~ baz"),
            vec![MdSpan::plain("foo ~ bar ~ baz")]
        );
        assert_eq!(inline("~ a ~"), vec![MdSpan::plain("~ a ~")]);
        assert_eq!(inline("~~ a ~~"), vec![MdSpan::plain("~~ a ~~")]);
        assert_eq!(inline("a~~\"foo\"~~"), vec![MdSpan::plain("a~~\"foo\"~~")]);
        assert_eq!(inline("~a \\~ b~"), vec![styled("a ~ b", MD_STRIKE)]);
        assert_eq!(inline("~~a\\~~~"), vec![styled("a~", MD_STRIKE)]);
        assert_eq!(
            inline("**~test**~"),
            vec![styled("~test", MD_BOLD), MdSpan::plain("~")]
        );
        assert_eq!(
            inline("**~~test**~~"),
            vec![styled("~~test", MD_BOLD), MdSpan::plain("~~")]
        );
        assert_eq!(
            inline("~~**test~~**"),
            vec![styled("**test", MD_STRIKE), MdSpan::plain("**")]
        );
        assert_eq!(
            inline("~a **b** c~"),
            vec![
                styled("a ", MD_STRIKE),
                styled("b", MD_STRIKE | MD_BOLD),
                styled(" c", MD_STRIKE),
            ]
        );
        assert_eq!(
            inline("~a `b~c` d~"),
            vec![
                styled("a ", MD_STRIKE),
                styled("b~c", MD_STRIKE | MD_CODE),
                styled(" d", MD_STRIKE),
            ]
        );
        assert_eq!(
            inline("[~~foo~~](url)"),
            vec![MdSpan {
                text: "foo".into(),
                style: MD_LINK | MD_STRIKE,
                link: Some("url".into()),
            }]
        );
        assert_eq!(
            inline("~~[link](url)~~"),
            vec![MdSpan {
                text: "link".into(),
                style: MD_LINK | MD_STRIKE,
                link: Some("url".into()),
            }]
        );
        assert_eq!(
            inline("[~link](url)~"),
            vec![
                MdSpan {
                    text: "~link".into(),
                    style: MD_LINK,
                    link: Some("url".into()),
                },
                MdSpan::plain("~"),
            ]
        );
        assert_eq!(
            inline("~~[link~~](url)"),
            vec![
                MdSpan::plain("~~"),
                MdSpan {
                    text: "link~~".into(),
                    style: MD_LINK,
                    link: Some("url".into()),
                },
            ]
        );
    }

    /// 相邻强调串按 CommonMark 的定界符栈配对：rule of 3 禁止原始长度和为 3 的
    /// 倍数的开闭串互配，最近合格开栏优先，每次至多取 2 个成粗体、否则取 1 个成
    /// 斜体。旧实现边扫边按 3/2/1 贪心递归，看不到后文、也没有 rule of 3，
    /// `*foo**bar**baz*` 整段只成一层斜体、`**foo*bar**` 把星号漏进粗体、
    /// `**foo **bar baz**` 把前两个星号也吞进粗体、`****a****` 留下字面星号。
    #[test]
    fn emphasis_delimiters_follow_rule_of_three_and_stack_pairing() {
        assert_eq!(
            inline("*foo**bar**baz*"),
            vec![
                styled("foo", MD_ITALIC),
                styled("bar", MD_BOLD | MD_ITALIC),
                styled("baz", MD_ITALIC),
            ]
        );
        assert_eq!(inline("**foo*bar**"), vec![styled("foo*bar", MD_BOLD)]);
        assert_eq!(
            inline("***foo**bar*"),
            vec![styled("foo", MD_BOLD | MD_ITALIC), styled("bar", MD_ITALIC)]
        );
        assert_eq!(
            inline("foo***bar***baz"),
            vec![
                MdSpan::plain("foo"),
                styled("bar", MD_BOLD | MD_ITALIC),
                MdSpan::plain("baz"),
            ]
        );
        assert_eq!(
            inline("*foo _bar* baz_"),
            vec![styled("foo _bar", MD_ITALIC), MdSpan::plain(" baz_")]
        );
        assert_eq!(
            inline("**foo **bar baz**"),
            vec![MdSpan::plain("**foo "), styled("bar baz", MD_BOLD)]
        );
        assert_eq!(
            inline("**foo*bar*baz**"),
            vec![
                styled("foo", MD_BOLD),
                styled("bar", MD_BOLD | MD_ITALIC),
                styled("baz", MD_BOLD),
            ]
        );
        assert_eq!(
            inline("**foo*bar*"),
            vec![MdSpan::plain("**foo"), styled("bar", MD_ITALIC)]
        );
        assert_eq!(inline("*foo**bar*"), vec![styled("foo**bar", MD_ITALIC)]);
        assert_eq!(
            inline("***foo*bar***"),
            vec![
                styled("foo", MD_BOLD | MD_ITALIC),
                styled("bar", MD_BOLD),
                MdSpan::plain("*"),
            ]
        );
        assert_eq!(
            inline("*foo**bar***"),
            vec![styled("foo", MD_ITALIC), styled("bar", MD_BOLD | MD_ITALIC)]
        );
        assert_eq!(
            inline("**foo**bar*"),
            vec![styled("foo", MD_BOLD), MdSpan::plain("bar*")]
        );
        assert_eq!(inline("****a****"), vec![styled("a", MD_BOLD)]);
        assert_eq!(
            inline("*****a*****"),
            vec![styled("a", MD_BOLD | MD_ITALIC)]
        );
        assert_eq!(
            inline("***foo**"),
            vec![MdSpan::plain("*"), styled("foo", MD_BOLD)]
        );
        assert_eq!(
            inline("*foo***"),
            vec![styled("foo", MD_ITALIC), MdSpan::plain("**")]
        );
        assert_eq!(
            inline("***foo*"),
            vec![MdSpan::plain("**"), styled("foo", MD_ITALIC)]
        );
        assert_eq!(
            inline("*foo**bar***baz*"),
            vec![
                styled("foo", MD_ITALIC),
                styled("bar", MD_BOLD | MD_ITALIC),
                MdSpan::plain("baz*"),
            ]
        );
        assert_eq!(
            inline("*a **b** c*"),
            vec![
                styled("a ", MD_ITALIC),
                styled("b", MD_BOLD | MD_ITALIC),
                styled(" c", MD_ITALIC),
            ]
        );
        // 两侧都能开/闭的三串／双串交错：参考给出多层嵌套的 <em>，样式位只记斜体
        // 不记层数，合并后是整段斜体。
        assert_eq!(inline("*a **b* c**"), vec![styled("a b c", MD_ITALIC)]);
        assert_eq!(inline("**a *b** c*"), vec![styled("a b c", MD_ITALIC)]);
        assert_eq!(
            inline("***foo*bar**baz***"),
            vec![
                styled("foo", MD_BOLD | MD_ITALIC),
                styled("bar", MD_BOLD),
                MdSpan::plain("baz***"),
            ]
        );
        assert_eq!(
            inline("**foo *bar** baz*"),
            vec![styled("foo bar baz", MD_ITALIC)]
        );
        // `_` 的贴边判据含 CommonMark 的标点例外：两侧都是标点时仍可开闭栏；
        // 纯字母词内的 `_` 仍不开样式。
        assert_eq!(inline("*_*",), vec![styled("_", MD_ITALIC)]);
        assert_eq!(inline("_*_"), vec![styled("*", MD_ITALIC)]);
        assert_eq!(inline("*_foo_*"), vec![styled("foo", MD_ITALIC)]);
        assert_eq!(
            inline("._._."),
            vec![
                MdSpan::plain("."),
                styled(".", MD_ITALIC),
                MdSpan::plain("."),
            ]
        );
        assert_eq!(
            inline("._a_."),
            vec![
                MdSpan::plain("."),
                styled("a", MD_ITALIC),
                MdSpan::plain("."),
            ]
        );
        assert_eq!(inline("a*_*b"), vec![MdSpan::plain("a*_*b")]);
        assert_eq!(inline("a_*_b"), vec![MdSpan::plain("a_*_b")]);
        assert_eq!(inline("foo_«bar»_"), vec![MdSpan::plain("foo_«bar»_")]);
        assert_eq!(inline("_«a»_"), vec![styled("«a»", MD_ITALIC)]);
    }

    /// 链接（含图片、引用式、自动链接）优先于强调：链接构造里的记号属于标签内容，
    /// 不能关闭构造外层的强调；前瞻遇到完整构造要整段跳过。旧实现从开栏处逐字节找
    /// 同种记号 ⇒ `*foo [bar*](/url)` 在标签里提前收口，把 `[bar*]` 拆成斜体文字加
    /// 裸尾巴 `](/url)`，整条链接消失。
    #[test]
    fn links_take_precedence_over_outer_emphasis_markers() {
        let link = |text: &str, dest: &str| MdSpan {
            text: text.into(),
            style: MD_LINK,
            link: Some(dest.into()),
        };
        assert_eq!(
            inline("*foo [bar*](/url)"),
            vec![MdSpan::plain("*foo "), link("bar*", "/url")],
            "标签里的 * 不能关闭外层的 *，外层没有闭栏就保持字面量"
        );
        assert_eq!(
            inline("_foo [bar_](/url)"),
            vec![MdSpan::plain("_foo "), link("bar_", "/url")],
            "下划线同口径"
        );
        assert_eq!(
            inline("*[foo*](/url)"),
            vec![MdSpan::plain("*"), link("foo*", "/url")],
            "整条链接优先于强调"
        );
        assert_eq!(
            inline("**foo [bar**](/url)"),
            vec![MdSpan::plain("**foo "), link("bar**", "/url")],
            "粗体开栏同样不能跨链接配对"
        );
        // 链接整体被跳过之后，外层的闭栏在链接后面 ⇒ 链接本身仍被外层强调包住。
        assert_eq!(
            inline("*foo [bar* baz](/url) x*"),
            vec![
                styled("foo ", MD_ITALIC),
                MdSpan {
                    text: "bar* baz".into(),
                    style: MD_ITALIC | MD_LINK,
                    link: Some("/url".into()),
                },
                styled(" x", MD_ITALIC),
            ],
            "构造内的标签记号不配对，构造外的真闭栏照常配对"
        );
        // 对照：标签里没有记号时，外层强调自然跨过链接。
        assert_eq!(
            inline("*foo [bar](/url) baz*"),
            vec![
                styled("foo ", MD_ITALIC),
                MdSpan {
                    text: "bar".into(),
                    style: MD_ITALIC | MD_LINK,
                    link: Some("/url".into()),
                },
                styled(" baz", MD_ITALIC),
            ]
        );
        // 图片也是优先构造。
        assert_eq!(
            inline("*foo ![bar*](img.png) baz*"),
            vec![
                styled("foo ", MD_ITALIC),
                MdSpan {
                    text: "bar*".into(),
                    style: MD_ITALIC | MD_LINK | MD_IMAGE,
                    link: Some("img.png".into()),
                },
                styled(" baz", MD_ITALIC),
            ]
        );
        // 自动链接整体优先：URL 里的 * 不关闭外层的 *。
        assert_eq!(
            inline("*a <https://x.com/a*b> c*"),
            vec![
                styled("a ", MD_ITALIC),
                MdSpan {
                    text: "https://x.com/a*b".into(),
                    style: MD_ITALIC | MD_LINK,
                    link: Some("https://x.com/a*b".into()),
                },
                styled(" c", MD_ITALIC),
            ]
        );
        // 对照：没配对的方括号不是链接，里面的 * 仍可作闭栏。
        assert_eq!(
            inline("*a [b* c"),
            vec![styled("a [b", MD_ITALIC), MdSpan::plain(" c")]
        );
        // 引用式链接（带 [ref] 与 shortcut）同样优先。
        let paragraph_spans = |src: &str| match parse_markdown(src).remove(0) {
            MdBlock::Paragraph { spans } => spans,
            other => panic!("期望段落：{other:?}"),
        };
        assert_eq!(
            paragraph_spans("*foo [bar*][ref]\n\n[ref]: /url"),
            vec![MdSpan::plain("*foo "), link("bar*", "/url")],
            "引用式链接的标签记号不能关闭外层强调"
        );
        assert_eq!(
            paragraph_spans("*foo [bar*]\n\n[bar*]: /url"),
            vec![MdSpan::plain("*foo "), link("bar*", "/url")],
            "shortcut 引用式链接同口径"
        );
    }
    /// 链接目标的转义与实体按 CommonMark 同一遍左到右解开：`\)`/`\(` 是目标的字面
    /// 括号（不参与收口与层级），`\\` 还原成单个反斜杠，非标点的 `\b` 保留原样；
    /// 反斜杠转义优先于实体起始（`\&amp;` 只吃转义、不把后面的 `amp;` 当实体）。
    /// 旧 find_paren 数所有圆括号、link_dest 只解实体不解转义：`[x](a\)b)` 的目标被
    /// 截成 `a\` 并泄漏 `b)`，`[x](a\(b)` 与 `[x](<a\>b>)` 整条不成链，`foo\)\:` 带残留反斜杠。
    #[test]
    fn escaped_parens_and_backslashes_in_link_destinations() {
        let dest = |src: &str| -> Option<String> { inline(src).into_iter().find_map(|s| s.link) };
        assert_eq!(
            dest("[x](a\\)b)"),
            Some("a)b".to_owned()),
            "转义右括号不提前收口"
        );
        assert_eq!(spans_text(&inline("[x](a\\)b)")), "x", "不得留下尾巴");
        assert_eq!(
            dest("[x](a\\(b)"),
            Some("a(b".to_owned()),
            "转义左括号不计层级"
        );
        assert_eq!(
            dest("[x](foo\\)\\:)"),
            Some("foo):".to_owned()),
            "CommonMark 示例形状"
        );
        assert_eq!(
            dest("[x](<a\\>b>)"),
            Some("a>b".to_owned()),
            "尖括号目标里的 \\> 不是收口"
        );
        assert_eq!(
            dest("[x](foo\\\\bar)"),
            Some("foo\\bar".to_owned()),
            "\\\\ 还原成单个反斜杠"
        );
        assert_eq!(
            dest("[x](foo\\bar)"),
            Some("foo\\bar".to_owned()),
            "非标点前的反斜杠原样保留"
        );
        assert_eq!(
            dest("[x](https://e.io/?a=1&amp;b=2)"),
            Some("https://e.io/?a=1&b=2".to_owned())
        );
        assert_eq!(
            dest("[x](https://e.io/?a=1\\&amp;b=2)"),
            Some("https://e.io/?a=1&amp;b=2".to_owned()),
            "\\& 先按转义吃成字面 &，后面的 amp; 不再组成实体"
        );
        // 对照：未转义的平衡括号仍留在目标里。
        assert_eq!(dest("[x](a(b)c)"), Some("a(b)c".to_owned()));
        assert_eq!(dest("[x](a\\(b\\)c)"), Some("a(b)c".to_owned()));
        // 对照：未转义的 `<` 让尖括号目标非法，退回字面量。
        assert_eq!(dest("[x](<a<b>)"), None);
        assert_eq!(inline("[x](<a<b>)"), vec![MdSpan::plain("[x](<a<b>)")]);
        // 对照：反斜杠后的空格不是标点转义，目标在空格处结束且不成链。
        assert_eq!(dest("[x](a\\ b)"), None);
        // 引用式定义的目标走同一套解码。
        let def_dest = |src: &str| -> Option<String> {
            parse_markdown(src).into_iter().find_map(|b| match b {
                MdBlock::Paragraph { spans } => spans.into_iter().find_map(|s| s.link),
                _ => None,
            })
        };
        assert_eq!(def_dest("[ref]: a\\)b\n\n[ref]"), Some("a)b".to_owned()));
        assert_eq!(def_dest("[ref]: <a\\>b>\n\n[ref]"), Some("a>b".to_owned()));
        assert_eq!(
            def_dest("[ref]: foo\\)\\:\n\n[ref]"),
            Some("foo):".to_owned())
        );
    }
    /// CommonMark：链接不能包含链接（任意嵌套深度，含图片描述里的链接）；内层链接
    /// 成立时外层的 `[...]` 按字面量，后面的 `[ref]` 等仍按自己的规则解析。
    /// 旧 match_link_at 只看最外层括号配不配、目标有没有，`[foo [bar](/uri)](/uri)`
    /// 被并成一条链接 "foo bar"，内层目标与外层字面量一起消失。
    #[test]
    fn links_cannot_contain_links() {
        let link = |text: &str, dest: &str| MdSpan {
            text: text.into(),
            style: MD_LINK,
            link: Some(dest.into()),
        };
        let paragraph_spans = |src: &str| match parse_markdown(src).remove(0) {
            MdBlock::Paragraph { spans } => spans,
            other => panic!("期望段落：{other:?}"),
        };
        assert_eq!(
            inline("[foo [bar](/uri)](/uri)"),
            vec![
                MdSpan::plain("[foo "),
                link("bar", "/uri"),
                MdSpan::plain("](/uri)"),
            ],
            "外层 `[` 与 `](/uri)` 保持字面量，只认内层链接"
        );
        // 外层是引用式：同样不成立；尾随的 `[ref]` 自己仍是 shortcut 链接（与 commonmark.js 对拍）。
        assert_eq!(
            paragraph_spans("[foo [bar](/uri)][ref]\n\n[ref]: /uri"),
            vec![
                MdSpan::plain("[foo "),
                link("bar", "/uri"),
                MdSpan::plain("]"),
                link("ref", "/uri"),
            ]
        );
        // 强调包住内层链接：外层括号按字面量，强调仍照常闭合。
        assert_eq!(
            paragraph_spans("[foo *bar [baz][ref]*][ref]\n\n[ref]: /uri"),
            vec![
                MdSpan::plain("[foo "),
                styled("bar ", MD_ITALIC),
                MdSpan {
                    text: "baz".into(),
                    style: MD_ITALIC | MD_LINK,
                    link: Some("/uri".into()),
                },
                MdSpan::plain("]"),
                link("ref", "/uri"),
            ]
        );
        // 对照：图片可以放进链接（徽章写法），链接成立。
        assert_eq!(
            inline("[![moon](moon.jpg)](/uri)"),
            vec![MdSpan {
                text: "moon".into(),
                style: MD_LINK | MD_IMAGE,
                link: Some("moon.jpg".into()),
            }]
        );
        // 对照：图片描述里可以有链接，图片本身照常成立。
        assert_eq!(
            inline("![foo [bar](/uri)](/url2)"),
            vec![MdSpan {
                text: "foo bar".into(),
                style: MD_LINK | MD_IMAGE,
                link: Some("/url2".into()),
            }]
        );
        assert_eq!(
            inline("[foo ![bar](/img)](/url)"),
            vec![
                link("foo ", "/url"),
                MdSpan {
                    text: "bar".into(),
                    style: MD_LINK | MD_IMAGE,
                    link: Some("/img".into()),
                },
            ]
        );
        // 图片描述里有链接时，外层链接同样不成立（链接不能包含链接，任意深度）。
        assert_eq!(
            inline("[foo ![bar [baz](/u1)](img)](/u2)"),
            vec![
                MdSpan::plain("[foo "),
                MdSpan {
                    text: "bar baz".into(),
                    style: MD_LINK | MD_IMAGE,
                    link: Some("img".into()),
                },
                MdSpan::plain("](/u2)"),
            ]
        );
        // 对照：嵌套方括号里没有链接、代码段与转义里的“链接”都不算，外层照常成立。
        assert_eq!(
            inline("[a [b] c](https://e.io)"),
            vec![link("a [b] c", "https://e.io")]
        );
        assert_eq!(
            inline("[foo `[bar](/u)` baz](/u2)"),
            vec![
                link("foo ", "/u2"),
                MdSpan {
                    text: "[bar](/u)".into(),
                    style: MD_LINK | MD_CODE,
                    link: Some("/u2".into()),
                },
                link(" baz", "/u2"),
            ]
        );
        assert_eq!(
            inline("[foo \\[bar](/u) baz](/u2)"),
            vec![link("foo [bar", "/u"), MdSpan::plain(" baz](/u2)")]
        );
    }
    /// 引用式标签的比较键走 Unicode 大小写折叠（规范例 540：`[ẞ]` 匹配 `[SS]`），
    /// 不是逐字符 `to_lowercase`。旧 normalize_label 用 `to_lowercase`：
    /// `[ς]`/`[Σ]`、`[ſ]`/`[s]`、`[ẞ]`/`[SS]`、`[ﬀ]`/`[ff]`、`[İ]`/`[i̇]` 全都
    /// 认不出定义；而 `[ı]`/`[I]` 按 Unicode 默认折叠不该相等，须保持不匹配。
    #[test]
    fn reference_labels_use_unicode_case_folding() {
        let links = |src: &str| -> Vec<(String, String)> {
            parse_markdown(src)
                .into_iter()
                .flat_map(|b| match b {
                    MdBlock::Paragraph { spans } => spans,
                    _ => Vec::new(),
                })
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        assert_eq!(
            links("[Foo][BaR]\n\n[bar]: /url \"title\""),
            vec![("Foo".to_owned(), "/url".to_owned())],
            "规范例 539：ASCII 大小写不敏感，标题不并入目标"
        );
        assert_eq!(
            links("[\u{1E9E}]\n\n[SS]: /url"),
            vec![("\u{1E9E}".to_owned(), "/url".to_owned())],
            "规范例 540：[ẞ] 匹配 [SS]"
        );
        for (cite, def, text) in [
            ("[ς]", "[Σ]", "ς"),
            ("[ſ]", "[s]", "ſ"),
            ("[µ]", "[μ]", "µ"),
            ("[ﬀ]", "[ff]", "ﬀ"),
            ("[İ]", "[i\u{307}]", "İ"),
            ("[\u{212A}]", "[k]", "\u{212A}"),
            ("[\u{212B}]", "[å]", "\u{212B}"),
        ] {
            assert_eq!(
                links(&format!("{cite}\n\n{def}: /url")),
                vec![(text.to_owned(), "/url".to_owned())],
                "{cite} 应匹配定义 {def}"
            );
        }
        assert_eq!(
            links("[Foo   Bar]\n\n[foo bar]: /url"),
            vec![("Foo   Bar".to_owned(), "/url".to_owned())],
            "内部连续空白并成一格后仍按折叠比较"
        );
        // 对照：Unicode 默认折叠不把无点 ı 并入 i/I（commonmark.js 的大写化会）。
        assert!(links("[ı]\n\n[I]: /url").is_empty(), "ı 不匹配 I");
        assert!(links("[i]\n\n[ı]: /url").is_empty(), "i 不匹配 ı");
    }
    /// GFM 扩展自动链接的行尾校验（path validation）：行尾 `? ! . , : * _ ~` 裁掉；
    /// 仅当以 `)` 收尾时按整串左右括号总数裁掉多出来的右括号；以 `;` 收尾且形似
    /// 实体引用（`&`+字母数字+`;`）时把整段 `&…;` 排除在链接外；去掉后再继续校验。
    /// 旧 bare_url 只裁 `.,;:!?'"` 且见到未配对的 `)` 就在中途断开 ⇒ 行尾 `_`/`*`/`~`
    /// 被吞进链接、`&hl;` 只吐出 `;`、`(business))+ok` 从 `)` 处截断、`a)b` 被截成 `a`。
    #[test]
    fn bare_url_trailing_validation_follows_gfm() {
        let links = |src: &str| -> Vec<(String, String)> {
            inline_with(src, &LinkDefs::default())
                .into_iter()
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        let texts = |src: &str| spans_text(&inline_with(src, &LinkDefs::default()));
        let u = |s: &str| s.to_owned();
        // 规范例 624 的两条既有行为。
        assert_eq!(
            links("Visit www.commonmark.org."),
            vec![(u("www.commonmark.org"), u("https://www.commonmark.org"))]
        );
        assert_eq!(
            links("Visit www.commonmark.org/a.b."),
            vec![(
                u("www.commonmark.org/a.b"),
                u("https://www.commonmark.org/a.b")
            )]
        );
        // 规范例 625：以 `)` 收尾时按整串括号总数裁。
        assert_eq!(
            links("www.google.com/search?q=Markup+(business)"),
            vec![(
                u("www.google.com/search?q=Markup+(business)"),
                u("https://www.google.com/search?q=Markup+(business)")
            )]
        );
        assert_eq!(
            links("www.google.com/search?q=Markup+(business)))"),
            vec![(
                u("www.google.com/search?q=Markup+(business)"),
                u("https://www.google.com/search?q=Markup+(business)")
            )]
        );
        assert_eq!(
            links("(www.google.com/search?q=Markup+(business))"),
            vec![(
                u("www.google.com/search?q=Markup+(business)"),
                u("https://www.google.com/search?q=Markup+(business)")
            )]
        );
        assert_eq!(
            texts("(www.google.com/search?q=Markup+(business))"),
            "(www.google.com/search?q=Markup+(business))"
        );
        // 规范例 626：只有内部括号、不以 `)` 收尾时不做特殊裁剪。
        assert_eq!(
            links("www.google.com/search?q=(business))+ok"),
            vec![(
                u("www.google.com/search?q=(business))+ok"),
                u("https://www.google.com/search?q=(business))+ok")
            )]
        );
        assert_eq!(
            links("https://x.com/a)b"),
            vec![(u("https://x.com/a)b"), u("https://x.com/a)b"))],
            "不在结尾的 `)` 照常保留"
        );
        // 规范例 627：以 `;` 收尾且形似实体引用时整段 `&…;` 排除在链接外。
        assert_eq!(
            links("www.google.com/search?q=commonmark&hl;"),
            vec![(
                u("www.google.com/search?q=commonmark"),
                u("https://www.google.com/search?q=commonmark")
            )]
        );
        assert_eq!(
            texts("www.google.com/search?q=commonmark&hl;"),
            "www.google.com/search?q=commonmark&hl;"
        );
        assert_eq!(
            links("https://x.com/?a=1&amp;"),
            vec![(u("https://x.com/?a=1"), u("https://x.com/?a=1"))],
            "合法实体的 `&amp;` 整段排除，随后按普通正文解码成 &"
        );
        assert_eq!(texts("https://x.com/?a=1&amp;"), "https://x.com/?a=1&");
        // 对照：不以 `;` 收尾的实体仍是 URL 内部内容，目标按既有口径解实体。
        assert_eq!(
            links("https://x.com/?a=1&amp;b=2"),
            vec![(u("https://x.com/?a=1&amp;b=2"), u("https://x.com/?a=1&b=2"))]
        );
        // 行尾 `_`/`*`/`~` 不并入；内部的照常保留。
        assert_eq!(
            links("www.example.com/a_"),
            vec![(u("www.example.com/a"), u("https://www.example.com/a"))]
        );
        assert_eq!(
            links("www.example.com/a*"),
            vec![(u("www.example.com/a"), u("https://www.example.com/a"))]
        );
        assert_eq!(
            links("www.example.com/a~"),
            vec![(u("www.example.com/a"), u("https://www.example.com/a"))]
        );
        assert_eq!(
            links("https://x.com/a_b_"),
            vec![(u("https://x.com/a_b"), u("https://x.com/a_b"))]
        );
        assert_eq!(texts("https://x.com/a_b_"), "https://x.com/a_b_");
        assert_eq!(texts("www.example.com/a*"), "www.example.com/a*");
        assert_eq!(texts("www.example.com/a~"), "www.example.com/a~");
        // 行尾 `;` 不是实体形状时保留（GFM 只裁实体样式的分号）。
        assert_eq!(
            links("https://x.com/a;"),
            vec![(u("https://x.com/a;"), u("https://x.com/a;"))]
        );
        // 规范例 628：`<` 立即结束自动链接。
        assert_eq!(
            links("www.commonmark.org/he<lp"),
            vec![(
                u("www.commonmark.org/he"),
                u("https://www.commonmark.org/he")
            )]
        );
    }
    /// 引用标签的空白规范化只认 CommonMark 写的“空格、Tab、行尾”（cmark-gfm 的
    /// `cmark_isspace` 表：0x20/0x09/0x0A/0x0D）；NBSP、全角空格、em space 不是空白，
    /// 原样参与比较。旧 normalize_label 用 trim() + is_whitespace()，把
    /// `[a\u{A0}b]` 折成 `[a b]`、`[a\u{3000}]` 裁成 `[a]`，误配了不同标签。
    #[test]
    fn reference_label_whitespace_is_only_space_tab_and_line_endings() {
        let links = |src: &str| -> Vec<(String, String)> {
            parse_markdown(src)
                .into_iter()
                .flat_map(|b| match b {
                    MdBlock::Paragraph { spans } => spans,
                    _ => Vec::new(),
                })
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        let u = |s: &str| s.to_owned();
        // 不折叠、不裁剪的非 ASCII 空白：都不该匹配普通空格的标签。
        for (cite, def) in [
            ("[a\u{00A0}b]", "[a b]"),
            ("[\u{00A0}a\u{00A0}]", "[a]"),
            ("[a\u{3000}]", "[a]"),
            ("[\u{2003}a\u{2003}]", "[a]"),
            ("[a\u{2009}b]", "[a b]"),
            ("[a\u{202F}b]", "[a b]"),
        ] {
            assert!(
                links(&format!("{cite}\n\n{def}: /url")).is_empty(),
                "{cite} 不应匹配 {def}"
            );
        }
        // 同字符原样出现时照常匹配。
        assert_eq!(
            links("[a\u{00A0}b]\n\n[a\u{00A0}b]: /url"),
            vec![(u("a\u{00A0}b"), u("/url"))]
        );
        assert_eq!(
            links("[a\u{3000}]\n\n[a\u{3000}]: /url"),
            vec![(u("a\u{3000}"), u("/url"))]
        );
        // 正面对照：空格、Tab、换行仍按规范裁剪与折叠。
        assert_eq!(links("[a\tb]\n\n[a b]: /url"), vec![(u("a\tb"), u("/url"))]);
        assert_eq!(links("[\ta\t]\n\n[a]: /url"), vec![(u("\ta\t"), u("/url"))]);
        assert_eq!(links("[a  b]\n\n[a b]: /url"), vec![(u("a  b"), u("/url"))]);
        assert_eq!(
            links("[a\nb]\n\n[a b]: /url"),
            vec![(u("a b"), u("/url"))],
            "标签跨行时换行按空白折叠，段落合并后显示为空格"
        );
    }
    /// 引用式定义行 `[标签]: 目标 [标题]`：目标后只允许空白或空白+一个合法标题
    /// （`"…"`/`'…'`/`(…)`，可含反斜杠转义），标题后只能再有空格/Tab；其余尾随
    /// 内容整行都不是定义、原样留在段落里（含冒号前有空格、目标与标题无空白分隔、
    /// 裸目标的圆括号不配对）。旧 link_def 取到目标就把尾巴全忽略，23 例输入里
    /// 13 个非法形状全被吃成定义、整行从预览消失。
    #[test]
    fn link_definition_tail_allows_only_whitespace_and_one_title() {
        let links = |src: &str| -> Vec<(String, String)> {
            parse_markdown(src)
                .into_iter()
                .flat_map(|b| match b {
                    MdBlock::Paragraph { spans } => spans,
                    _ => Vec::new(),
                })
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        let para_texts = |src: &str| -> Vec<String> {
            parse_markdown(src)
                .into_iter()
                .filter_map(|b| match b {
                    MdBlock::Paragraph { spans } => {
                        Some(spans.iter().map(|s| s.text.as_str()).collect::<String>())
                    }
                    _ => None,
                })
                .collect()
        };
        let u = |s: &str| s.to_owned();
        // 合法形状：三种标题、转义引号/括号、标题后空白、多空格、无标题、平衡括号目标。
        for (line, dest) in [
            ("[foo]: /url \"title\"", "/url"),
            ("[foo]: /url 'title'", "/url"),
            ("[foo]: /url (title)", "/url"),
            ("[foo]: /url (ti\\)tle)", "/url"),
            ("[foo]: /url \"ti\\\"tle\"", "/url"),
            ("[foo]: /url \"title\"   ", "/url"),
            ("[foo]: /url   \"title\"", "/url"),
            ("[foo]: /url", "/url"),
            ("[foo]: /url(and) \"title\"", "/url(and)"),
            ("[foo]: /url(and)", "/url(and)"),
            ("[foo]: /url\\)ok", "/url)ok"),
        ] {
            assert_eq!(
                links(&format!("{line}\n\n[foo]")),
                vec![(u("foo"), u(dest))],
                "{line} 应是合法定义"
            );
        }
        // 非法尾随内容：整行不得成为定义，原样留在第一个段落里。
        for line in [
            "[foo]: /url \"title\" extra",
            "[foo]: /url not a title",
            "[foo]: /url (title",
            "[foo]: /url \"title",
            "[foo]: /url 'title",
            "[foo]: /url (ti(t)le)",
            "[foo]: <a b> \"title\" extra",
            "[foo]: /url \"title\" \"second\"",
            "[foo]: <url>\"title\"",
            "[foo]: /url(and",
            "[foo]: /url)bad",
            "[foo]: /url(and))",
            "[foo] : /url",
        ] {
            let src = format!("{line}\n\n[foo]");
            assert!(
                links(&src).is_empty(),
                "{line} 不是合法定义，[foo] 不得解析成链接"
            );
            assert_eq!(
                para_texts(&src),
                vec![u(line), u("[foo]")],
                "{line} 应原样保留为段落"
            );
        }
    }
    /// 引用标签按链接标签文法解析：第一个未转义 `]` 收口、里面不许有未转义 `[`、
    /// 至多 999 字符；反斜杠转义的 ASCII 标点跳过（`\]` 不闭合、`\[` 不算括号），
    /// 标签里的反引号不开启代码段（`]` 照样闭合）。定义行、引用式的 `[ref]` 与
    /// shortcut 共用同一判据；`[ref]` 语法不成立（未转义 `[`、>999、未闭合）时退回
    /// shortcut，语法成立但查不到定义的 `[ref]` 仍挡住 shortcut。
    #[test]
    fn link_labels_obey_bracket_and_length_limits() {
        let links = |src: &str| -> Vec<(String, String)> {
            parse_markdown(src)
                .into_iter()
                .flat_map(|b| match b {
                    MdBlock::Paragraph { spans } => spans,
                    _ => Vec::new(),
                })
                .filter(|s| s.is_link())
                .map(|s| (s.text, s.link.unwrap_or_default()))
                .collect()
        };
        let para_count = |src: &str| -> usize {
            parse_markdown(src)
                .into_iter()
                .filter(|b| matches!(b, MdBlock::Paragraph { .. }))
                .count()
        };
        let texts = |src: &str| -> Vec<String> {
            parse_markdown(src)
                .into_iter()
                .filter_map(|b| match b {
                    MdBlock::Paragraph { spans } => {
                        Some(spans.iter().map(|s| s.text.as_str()).collect::<String>())
                    }
                    _ => None,
                })
                .collect()
        };
        let u = |s: &str| s.to_owned();
        let a999 = "a".repeat(999);
        let a1000 = "a".repeat(1000);
        // 未转义方括号、代码段里的 ]、嵌套文字：整行不是定义，引用不解析，原文留在段落。
        for (src, para, text) in [
            ("[foo [bar]]: /url\n\n[foo [bar]]", 2, "[foo [bar]]: /url"),
            ("[foo]: /url\n\n[foo [bar]]", 1, "[foo [bar]]"),
            ("[x][a [b]]\n\n[a [b]]: /url", 2, "[x][a [b]]"),
            ("[a `]` b]: /url\n\n[a `]` b]", 2, "[a ] b]: /url"),
            ("[foo [bar]][]\n\n[foo [bar]]: /url", 2, "[foo [bar]][]"),
        ] {
            assert_eq!(links(src), Vec::<(String, String)>::new(), "{src:?}");
            assert_eq!(para_count(src), para, "{src:?}");
            assert_eq!(texts(src)[0], text, "{src:?}");
        }
        // 反斜杠转义的括号合法（`\]` 不闭合、`\[` 不算括号）。
        assert_eq!(
            links("[x][a\\]b]\n\n[a\\]b]: /url"),
            vec![(u("x"), u("/url"))]
        );
        assert_eq!(
            links("[a \\[b\\]]: /url\n\n[a \\[b\\]]"),
            vec![(u("a [b]"), u("/url"))]
        );
        // 999 字符标签合法，1000 字符非法（定义行、shortcut、引用式同一边界）。
        assert_eq!(
            links(&format!("[{a999}]: /url\n\n[{a999}]")),
            vec![(a999.clone(), u("/url"))]
        );
        assert_eq!(para_count(&format!("[{a1000}]: /url\n\n[{a1000}]")), 2);
        assert_eq!(
            links(&format!("[x][{a999}]\n\n[{a999}]: /url")),
            vec![(u("x"), u("/url"))]
        );
        assert_eq!(para_count(&format!("[x][{a1000}]\n\n[{a1000}]: /url")), 2);
        // 后面的 `[ref]` 语法不成立 ⇒ 退回 shortcut，只链前面的 `[foo]`。
        let long_ref = format!("[foo][{a1000}]\n\n[foo]: /url");
        for src in [
            "[foo][a [b]]\n\n[foo]: /url",
            long_ref.as_str(),
            "[foo][bar\n\n[foo]: /url",
        ] {
            assert_eq!(links(src), vec![(u("foo"), u("/url"))], "{src:?}");
        }
        assert_eq!(texts("[foo][a [b]]\n\n[foo]: /url")[0], "foo[a [b]]");
        assert_eq!(texts("[foo][bar\n\n[foo]: /url")[0], "foo[bar");
        // 语法成立但查不到定义的 `[ref]` 挡住 shortcut；空白-only 也是成立的标签。
        for src in [
            "[foo][missing]\n\n[foo]: /url",
            "[foo][   ]\n\n[foo]: /url",
            "[foo][ ]\n\n[foo]: /url",
            "[foo][\t]\n\n[foo]: /url",
        ] {
            assert_eq!(links(src), Vec::<(String, String)>::new(), "{src:?}");
        }
        // `[]` 是 collapsed：拿链接文字自己查定义。
        assert_eq!(links("[foo][]\n\n[foo]: /url"), vec![(u("foo"), u("/url"))]);
        // 链接文字（不是标签）仍允许成对嵌套方括号：定义只供内层 shortcut 使用。
        let src = "[bar]: /url\n\n[foo [bar]](/other)";
        assert_eq!(links(src), vec![(u("bar"), u("/url"))]);
        assert_eq!(texts(src), vec![u("[foo bar](/other)")]);
    }
    /// HTML 标签**除了 `<br>`** 都按字面量（本解析器不渲 HTML）。`<br>` 单独立出来
    /// 是因为它是「换行」而不是一种样式，见 `br_tags_become_line_breaks`。
    #[test]
    fn html_tags_stay_literal() {
        assert_eq!(
            inline("<div class=\"x\">与</span>"),
            vec![MdSpan::plain("<div class=\"x\">与</span>")]
        );
    }

    /// 引用式链接：目标写在 `[标签]: 目标` 那行里，正文里用 `[文字][标签]`／`[标签][]`／
    /// `[标签]` 三种写法查它。改前这三样全部原样显示，定义行还多占一段正文。
    #[test]
    fn reference_links_resolve_through_the_definition_table() {
        fn links_of(src: &str) -> Vec<(String, String)> {
            parse_markdown(src)
                .iter()
                .flat_map(|b| match b {
                    MdBlock::Paragraph { spans } | MdBlock::Heading { spans, .. } => spans.clone(),
                    _ => Vec::new(),
                })
                .filter(|s| s.is_link())
                .map(|s| (s.text.clone(), s.link.unwrap_or_default()))
                .collect()
        }
        let u = |s: &str| s.to_owned();
        // 三种写法：完整 [文字][ref]、省略 [ref][]、shortcut [ref]
        assert_eq!(
            links_of("见 [文档][ref]。"),
            Vec::<(String, String)>::new(),
            "没定义就**不是**链接：宁可显示原样，不给断链"
        );
        assert_eq!(
            links_of("见 [文档][ref]。\n\n[ref]: https://e.io/a"),
            vec![(u("文档"), u("https://e.io/a"))]
        );
        assert_eq!(
            links_of("[ref][]\n\n[ref]: https://e.io/b"),
            vec![(u("ref"), u("https://e.io/b"))],
            "`[ref][]`＝标签自己就是引用"
        );
        assert_eq!(
            links_of("[ref]\n\n[ref]: https://e.io/c"),
            vec![(u("ref"), u("https://e.io/c"))],
            "shortcut 写法"
        );
        assert_eq!(
            links_of("[Foo   Bar]\n\n[foo bar]: https://e.io/d"),
            vec![(u("Foo   Bar"), u("https://e.io/d"))],
            "标签匹配＝去首尾＋内部空白并一格＋大小写折叠，显示文本原样留着"
        );
        assert_eq!(
            links_of("[x][r]\n\n[r]: <https://e.io/e> \"标题\""),
            vec![(u("x"), u("https://e.io/e"))],
            "`<…>` 包裹的目标与尾随标题都吃掉"
        );
        assert_eq!(
            links_of("[x]: https://e.io/1\n[x]: https://e.io/2\n\n[x]"),
            vec![(u("x"), u("https://e.io/1"))],
            "同名定义**首个生效**"
        );
        assert_eq!(
            links_of("[a] [b]\n\n[a]: https://e.io/1\n[b]: https://e.io/2"),
            vec![(u("a"), u("https://e.io/1")), (u("b"), u("https://e.io/2"))],
            "中间有空格＝两个 shortcut，不是一个 `[a][b]`"
        );
        assert_eq!(
            links_of("![图][img]\n\n[img]: ./a.png"),
            vec![(u("图"), u("./a.png"))],
            "引用式的图片走同一张表"
        );
    }

    /// 定义行本身：**不产生块**。它是查表用的，不是画在预览里的。
    #[test]
    fn definition_lines_are_not_rendered() {
        assert_eq!(
            parse_markdown("见 [文档][ref]。\n\n[ref]: https://e.io/a").len(),
            1,
            "定义行不该留下第二个块"
        );
        // 定义行紧贴上一段（中间没有空行）：它**不是**定义，只是那段正文的续行
        // （CommonMark：链接定义不能打断段落）⇒ 那行留在段落里，下面的 `[ref]` 不成链。
        let mid = parse_markdown("甲\n[ref]: https://e.io\n\n[ref]");
        assert_eq!(
            mid.len(),
            2,
            "定义样式的行留在段落里、[ref] 另起一段：{mid:?}"
        );
        assert!(
            matches!(&mid[0], MdBlock::Paragraph { spans }
                if spans_text(spans) == "甲 [ref]: https://e.io"),
            "改前这一行被吃成定义、段落只剩「甲」：{mid:?}"
        );
        assert!(
            matches!(&mid[1], MdBlock::Paragraph { spans }
                if spans_text(spans) == "[ref]" && spans.iter().all(|s| s.link.is_none())),
            "没有空行 ⇒ 定义不成立，后面的 [ref] 仍是字面量：{mid:?}"
        );
        // 代码围栏里的 `[x]: url` 是代码内容，不进表
        let in_code = parse_markdown("```\n[x]: https://e.io\n```\n\n[x]");
        assert!(
            matches!(&in_code[0], MdBlock::CodeBlock { lines, .. } if lines == &vec!["[x]: https://e.io".to_owned()]),
            "{in_code:?}"
        );
        assert!(
            links_of_none(&in_code),
            "围栏里那行没被收集 ⇒ 下面的 `[x]` 仍是字面量：{in_code:?}"
        );
        // 缩进 4 格＝缩进代码，不是定义
        assert!(
            links_of_none(&parse_markdown("    [x]: https://e.io\n\n[x]")),
            "缩进行不当定义行收：{:#?}",
            parse_markdown("    [x]: https://e.io\n\n[x]")
        );
        // 空目标不算定义 ⇒ 那行照旧是正文
        assert_eq!(
            parse_markdown("[x]: \n\n[x]").len(),
            2,
            "目标为空 ⇒ 那行不是定义，仍当段落"
        );
    }

    /// 定义行只能从块首开始（对照 cmark-gfm 36 个形状）：
    /// * 段落续行、引用/列表项的懒续行、缩进的续行、HTML 注释块里的 `[ref]: /url` /
    ///   `[^1]: note` 都不是定义——原来那行留在正文里，后面的 `[ref]` 保持字面量；
    /// * 空白、标题、setext、分隔线、围栏、缩进代码、真正收尾的 HTML 注释、以非开放块
    ///   收尾的引用，以及列表项空行后的块首，定义照收。
    #[test]
    fn reference_definitions_cannot_interrupt_paragraphs_or_lazy_continuations() {
        fn has_link(blocks: &[MdBlock]) -> bool {
            blocks.iter().any(|b| match b {
                MdBlock::Paragraph { spans }
                | MdBlock::Heading { spans, .. }
                | MdBlock::ListItem { spans, .. } => spans.iter().any(|s| s.link.is_some()),
                MdBlock::Quote { blocks, .. } => has_link(blocks),
                MdBlock::Table { header, rows, .. } => {
                    header.iter().flatten().any(|s| s.link.is_some())
                        || rows.iter().flatten().flatten().any(|s| s.link.is_some())
                }
                _ => false,
            })
        }
        let has_notes = |src: &str| {
            parse_markdown(src)
                .iter()
                .any(|b| matches!(b, MdBlock::Footnotes { .. }))
        };

        // 反例：定义样式的行在段落/懒续行里 ⇒ 留在正文，不收定义。
        for (src, text) in [
            ("foo\n[ref]: /url\n\n[ref]\n", "foo [ref]: /url"),
            ("> foo\n[ref]: /url\n\n[ref]\n", "foo [ref]: /url"),
            ("- foo\n[ref]: /url\n\n[ref]\n", "foo [ref]: /url"),
            ("- foo\n  [ref]: /url\n\n[ref]\n", "foo [ref]: /url"),
            (
                "> foo\n> bar\n[ref]: /url\n\n[ref]\n",
                "foo bar [ref]: /url",
            ),
            ("foo\n    [ref]: /url\n\n[ref]\n", "foo [ref]: /url"),
            ("> foo\n    [ref]: /url\n\n[ref]\n", "foo [ref]: /url"),
        ] {
            let blocks = parse_markdown(src);
            let first = match &blocks[0] {
                MdBlock::Quote { blocks, .. } => &blocks[0],
                other => other,
            };
            let shown = match first {
                MdBlock::Paragraph { spans } | MdBlock::ListItem { spans, .. } => spans_text(spans),
                other => panic!("{src:?}：期望段内文字：{other:?}"),
            };
            assert_eq!(shown, text, "{src:?}：定义样式的行应留在正文里");
            assert!(
                matches!(blocks.last(), Some(MdBlock::Paragraph { spans })
                    if spans_text(spans) == "[ref]" && spans.iter().all(|s| s.link.is_none())),
                "{src:?}：没有成立的定义 ⇒ 后面的 [ref] 保持字面量：{blocks:?}"
            );
            assert!(
                !has_link(&blocks[1..]),
                "{src:?}：只有字面量，不该出现链接：{blocks:?}"
            );
        }
        // 段落、引用、列表项之后紧跟脚注定义样式行：同样不成立，`[^1]` 保持字面量。
        for src in [
            "foo\n[^1]: note\n\n[^1]\n",
            "> foo\n[^1]: note\n\n[^1]\n",
            "- foo\n[^1]: note\n\n[^1]\n",
        ] {
            let blocks = parse_markdown(src);
            assert!(!has_notes(src), "{src:?}：脚注定义不能打断段落：{blocks:?}");
            assert!(
                matches!(blocks.last(), Some(MdBlock::Paragraph { spans })
                    if spans_text(spans) == "[^1]"),
                "{src:?}：后面的 [^1] 仍是字面量：{blocks:?}"
            );
        }
        // HTML 注释块里的定义行不是定义（注释自身照旧隐去）。
        for src in [
            "<!--\n[ref]: /url\n-->\n\n[ref]\n",
            "<!--\n[ref]: /url\n-->\n[ref]\n",
        ] {
            let blocks = parse_markdown(src);
            assert_eq!(
                blocks.len(),
                1,
                "{src:?}：注释隐去后只剩 [ref] 那一段：{blocks:?}"
            );
            assert!(
                matches!(&blocks[0], MdBlock::Paragraph { spans } if spans_text(spans) == "[ref]"),
                "{src:?}：{blocks:?}"
            );
        }
        // 正例：真在块首的定义照收（`[ref]` 成链、定义行本身不出块）。
        for src in [
            "foo\n\n[ref]: /url\n\n[ref]\n",
            "> foo\n\n[ref]: /url\n\n[ref]\n",
            "> foo\n> # h\n[ref]: /url\n\n[ref]\n",
            "# h\n[ref]: /url\n\n[ref]\n",
            "foo\n===\n[ref]: /url\n\n[ref]\n",
            "foo\n---\n[ref]: /url\n\n[ref]\n",
            "---\n[ref]: /url\n\n[ref]\n",
            "    code\n[ref]: /url\n\n[ref]\n",
            "```\ncode\n```\n[ref]: /url\n\n[ref]\n",
            "<!-- c -->\n[ref]: /url\n\n[ref]\n",
            "- foo\n\n[ref]: /url\n\n[ref]\n",
            "- foo\n\n  [ref]: /url\n\n[ref]\n",
            "[ref]: /url\nfoo\n\n[ref]\n",
        ] {
            let blocks = parse_markdown(src);
            assert!(
                matches!(blocks.last(), Some(MdBlock::Paragraph { spans })
                    if spans.iter().any(|s| s.is_link()
                        && s.text == "ref"
                        && s.link.as_deref() == Some("/url"))),
                "{src:?}：块首的定义应被收下、[ref] 应成链：{blocks:?}"
            );
        }
        // 连续定义照收（定义行本身不收尾段落，也不开启段落）。
        let two = parse_markdown("[a]: /a\n[b]: /b\n\n[a] [b]\n");
        assert_eq!(two.len(), 1, "{two:?}");
        assert!(
            matches!(&two[0], MdBlock::Paragraph { spans }
                if spans.iter().filter(|s| s.link.is_some()).count() == 2),
            "{two:?}"
        );
    }

    /// 链接定义可以跨行（CommonMark，对照 cmark-gfm）：
    /// * `[ref]:` 后目标换到下一行（缩进不限）——`[ref]:\n/url` 成链，定义两行都不显示；
    /// * 目标行写完（不论目标本行还是下一行），下一行若是合法标题（`"…"`/`'…'`/`(…)`，
    ///   可再缩进/制表）也属于定义、一并消费；非法标题行不消费但定义仍成立；
    /// * 目标换行后若带尾随垃圾（`/url extra`）整条定义不成立，两行留作正文；
    ///   `[ref]:` 与目标之间夹空行不成立；定义仍不能打断段落；连续多条多行定义都收。
    #[test]
    fn link_definitions_can_span_lines_for_destination_and_title() {
        fn gather(blocks: &[MdBlock], out: &mut Vec<(String, String)>) {
            for b in blocks {
                match b {
                    MdBlock::Paragraph { spans }
                    | MdBlock::Heading { spans, .. }
                    | MdBlock::ListItem { spans, .. } => {
                        for s in spans {
                            if let Some(link) = &s.link {
                                out.push((s.text.clone(), link.clone()));
                            }
                        }
                    }
                    MdBlock::Quote { blocks, .. } => gather(blocks, out),
                    MdBlock::Table { header, rows, .. } => {
                        for s in header.iter().flatten() {
                            if let Some(link) = &s.link {
                                out.push((s.text.clone(), link.clone()));
                            }
                        }
                        for row in rows {
                            for s in row.iter().flatten() {
                                if let Some(link) = &s.link {
                                    out.push((s.text.clone(), link.clone()));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let links = |src: &str| -> Vec<(String, String)> {
            let mut out = Vec::new();
            gather(&parse_markdown(src), &mut out);
            out
        };

        for (src, dest, blocks) in [
            ("[ref]:\n/url\n\n[ref]\n", "/url", 1),
            ("[ref]:\n/url \"title\"\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n\"title\"\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n'title'\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n(title)\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n  \"title\"\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n    \"title\"\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n\t\"title\"\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n(title \\))\n\n[ref]\n", "/url", 1),
            ("[ref]:\n  /url\n  \"title\"\n\n[ref]\n", "/url", 1),
            ("[ref]:\n    /url\n\n[ref]\n", "/url", 1),
            ("[ref]:\n\t/url\n\n[ref]\n", "/url", 1),
            ("[ref]:\n<a b> 't'\n\n[ref]\n", "a b", 1),
            ("[ref]: <a b>\n\"title\"\n\n[ref]\n", "a b", 1),
            ("[ref]:   \n   /url\n\n[ref]\n", "/url", 1),
            ("[ref]: /url\n# h\n\n[ref]\n", "/url", 2),
            ("[ref]: /url\n\"title\"\n# h\n\n[ref]\n", "/url", 2),
        ] {
            let parsed = parse_markdown(src);
            assert_eq!(parsed.len(), blocks, "{src:?}：{parsed:?}");
            let found = links(src);
            assert!(
                found.iter().any(|(t, l)| t == "ref" && l == dest),
                "{src:?}：应解析出指向 {dest} 的链接：{parsed:?}"
            );
        }
        // 目标或标题写到文末：定义完整消费，不留下块。
        assert!(parse_markdown("[ref]:\n/url").is_empty());
        assert!(parse_markdown("[ref]: /url\n\"title\"").is_empty());
        // 连续多条多行定义都收（两条定义共六行全消费）。
        let two = parse_markdown("[a]:\n/a\n\"t1\"\n[b]: /b\n\"t2\"\n\n[a] [b]\n");
        assert_eq!(two.len(), 1, "{two:?}");
        let found = links("[a]:\n/a\n\"t1\"\n[b]: /b\n\"t2\"\n\n[a] [b]\n");
        assert_eq!(
            found,
            vec![
                ("a".to_owned(), "/a".to_owned()),
                ("b".to_owned(), "/b".to_owned())
            ]
        );
        // 目标换行后带尾随垃圾：整条定义不成立，两行留作正文，后面的 [ref] 不成链。
        for src in [
            "[ref]:\n/url extra\n\n[ref]\n",
            "[ref]:\n/url \"title\" extra\n\n[ref]\n",
        ] {
            let parsed = parse_markdown(src);
            assert_eq!(parsed.len(), 2, "{src:?}：{parsed:?}");
            assert!(
                matches!(&parsed[0], MdBlock::Paragraph { spans }
                    if spans_text(spans).starts_with("[ref]: /url")),
                "{src:?}：{parsed:?}"
            );
            assert!(
                matches!(&parsed[1], MdBlock::Paragraph { spans }
                    if spans_text(spans) == "[ref]" && spans.iter().all(|s| s.link.is_none())),
                "{src:?}：{parsed:?}"
            );
        }
        // 标题行不合法：不消费它，但定义本身（无标题）仍成立。
        for line in ["\"title\" extra", "(title (x))", "\"title"] {
            let src = format!("[ref]: /url\n{line}\n\n[ref]\n");
            let parsed = parse_markdown(&src);
            assert_eq!(parsed.len(), 2, "{src:?}：{parsed:?}");
            assert!(
                matches!(&parsed[0], MdBlock::Paragraph { spans } if spans_text(spans) == line),
                "{src:?}：{parsed:?}"
            );
            assert!(
                links(&src).iter().any(|(t, l)| t == "ref" && l == "/url"),
                "{src:?}：定义仍应成立：{parsed:?}"
            );
        }
        // 冒号与目标之间夹空行：不是定义，三行各自成段，[ref] 保持字面量。
        let blank = parse_markdown("[ref]:\n\n/url\n\n[ref]\n");
        assert_eq!(blank.len(), 3, "{blank:?}");
        assert!(
            matches!(&blank[0], MdBlock::Paragraph { spans } if spans_text(spans) == "[ref]:"),
            "{blank:?}"
        );
        assert!(
            matches!(&blank[1], MdBlock::Paragraph { spans } if spans_text(spans) == "/url"),
            "{blank:?}"
        );
        assert!(
            matches!(&blank[2], MdBlock::Paragraph { spans }
                if spans_text(spans) == "[ref]" && spans.iter().all(|s| s.link.is_none())),
            "{blank:?}"
        );
        // 跨行定义仍不能打断段落：三行留在同一段，[ref] 不成链。
        let cont = parse_markdown("foo\n[ref]:\n/url\n\n[ref]\n");
        assert_eq!(cont.len(), 2, "{cont:?}");
        assert!(
            matches!(&cont[0], MdBlock::Paragraph { spans }
                if spans_text(spans) == "foo [ref]: /url"),
            "{cont:?}"
        );
        assert!(
            matches!(&cont[1], MdBlock::Paragraph { spans }
                if spans_text(spans) == "[ref]" && spans.iter().all(|s| s.link.is_none())),
            "{cont:?}"
        );
    }

    /// 链接定义的标题可跨多行（CommonMark，对照 cmark-gfm）：
    /// * 双引号/单引号/括号标题可从目标行开始跨行直到闭合，也可从目标下一行开始再跨行；
    ///   行首空格/Tab 不限，行尾反斜杠不转义下一行，闭合后只许空格/Tab；
    /// * 空行或会打断段落的行（标题等，0–3 格缩进）让标题未闭合 ⇒ 同出现的定义无效；
    /// * 目标行之后的标题若不合法：定义仍成立（无标题），那几行留给普通解析；
    /// * 括号标题内未转义 `(`、闭合后还有字符 ⇒ 同出现的定义失效 / 下一行则不消费。
    #[test]
    fn link_definition_titles_can_span_multiple_lines() {
        fn link_named(blocks: &[MdBlock], name: &str, dest: &str) -> bool {
            blocks.iter().any(|b| match b {
                MdBlock::Paragraph { spans }
                | MdBlock::Heading { spans, .. }
                | MdBlock::ListItem { spans, .. } => spans
                    .iter()
                    .any(|s| s.text == name && s.link.as_deref() == Some(dest)),
                MdBlock::Quote { blocks, .. } => link_named(blocks, name, dest),
                _ => false,
            })
        }
        fn para_text(blocks: &[MdBlock], i: usize) -> String {
            match &blocks[i] {
                MdBlock::Paragraph { spans } => spans_text(spans),
                other => panic!("期望段落：{other:?}"),
            }
        }
        for (src, n) in [
            ("[ref]: /url \"title\nline2\"\n\n[ref]\n", 1),
            ("[ref]: /url 'title\nline2'\n\n[ref]\n", 1),
            ("[ref]: /url (title\nline2)\n\n[ref]\n", 1),
            ("[ref]: /url\n\"title\nline2\"\n\n[ref]\n", 1),
            ("[ref]:\n/url \"title\nline2\"\n\n[ref]\n", 1),
            ("[ref]: /url \"line1\nline2\nline3\"\n\n[ref]\n", 1),
            ("[ref]: /url \"title\\\"\nline2\"\n\n[ref]\n", 1),
            ("[ref]: /url \"ti\\\"tle\"\n\n[ref]\n", 1),
            ("[ref]: /url \"a\\\nb\"\n\n[ref]\n", 1),
            ("[ref]: /url \"a\\\n\"\n\n[ref]\n", 1),
            ("[ref]: /url \"title\n[ref]\"\n\n[ref]\n", 1),
            ("[ref]: /url \"title\n    # h\"\n\n[ref]\n", 1),
        ] {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), n, "{src:?}：{blocks:?}");
            assert!(link_named(&blocks, "ref", "/url"), "{src:?}：{blocks:?}");
        }
        // 标题消费完，后续段落/引用照常解析。
        let after_para = parse_markdown("[ref]: /url \"title\nline2\"\npara\n\n[ref]\n");
        assert_eq!(after_para.len(), 2, "{after_para:?}");
        assert_eq!(para_text(&after_para, 0), "para");
        assert!(link_named(&after_para, "ref", "/url"));
        let after_quote = parse_markdown("[ref]: /url \"title\nline2\"\n> q\n\n[ref]\n");
        assert_eq!(after_quote.len(), 2, "{after_quote:?}");
        assert!(matches!(&after_quote[0], MdBlock::Quote { .. }));
        assert!(link_named(&after_quote, "ref", "/url"));
        // 文末：定义与跨行标题都完整消费，不留块。
        assert!(parse_markdown("[ref]: /url \"title\nline2\"").is_empty());
        assert!(parse_markdown("[ref]: /url\n\"title\nline2\"").is_empty());
        // 连续定义：前一条的标题跨行，后一条照收。
        let two = parse_markdown("[a]: /a \"t1\nx\"\n[b]: /b\n\n[a] [b]\n");
        assert_eq!(two.len(), 1, "{two:?}");
        assert!(link_named(&two, "a", "/a"));
        assert!(link_named(&two, "b", "/b"));
        // 同一行的标题跨行后不合法/未闭合：整条定义不成立，原行留作正文。
        for (src, first) in [
            (
                "[ref]: /url \"title\nline2\" extra\n\n[ref]\n",
                "[ref]: /url \"title line2\" extra",
            ),
            (
                "[ref]: /url (title\n(x)\n)\n\n[ref]\n",
                "[ref]: /url (title (x) )",
            ),
        ] {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), 2, "{src:?}：{blocks:?}");
            assert_eq!(para_text(&blocks, 0), first, "{src:?}");
            assert!(
                matches!(&blocks[1], MdBlock::Paragraph { spans } if spans_text(spans) == "[ref]"),
                "{src:?}：{blocks:?}"
            );
            assert!(!link_named(&blocks, "ref", "/url"), "{src:?}：{blocks:?}");
        }
        // 空行截断 / 标题行打断段落：未闭合 ⇒ 定义不成立，空行/标题按普通块解析。
        let blank = parse_markdown("[ref]: /url \"title\n\nline2\"\n\n[ref]\n");
        assert_eq!(blank.len(), 3, "{blank:?}");
        assert_eq!(para_text(&blank, 0), "[ref]: /url \"title");
        assert_eq!(para_text(&blank, 1), "line2\"");
        assert!(!link_named(&blank, "ref", "/url"));
        let heading = parse_markdown("[ref]: /url \"title\n# h\"\n\n[ref]\n");
        assert_eq!(heading.len(), 3, "{heading:?}");
        assert_eq!(para_text(&heading, 0), "[ref]: /url \"title");
        assert!(
            matches!(&heading[1], MdBlock::Heading { level: 1, spans } if spans_text(spans) == "h\""),
            "{heading:?}"
        );
        assert!(!link_named(&heading, "ref", "/url"));
        // 文末仍未闭合：定义不成立，两行留作正文。
        let eof = parse_markdown("[ref]: /url \"title\nline2\n");
        assert_eq!(eof.len(), 1, "{eof:?}");
        assert_eq!(para_text(&eof, 0), "[ref]: /url \"title line2");
        assert!(!link_named(&eof, "ref", "/url"));
        // 下一行标题不合法：定义仍成立（无标题），标题样式行留给普通解析。
        for (src, first) in [
            (
                "[ref]: /url\n\"title\nline2\" extra\n\n[ref]\n",
                "\"title line2\" extra",
            ),
            ("[ref]: /url\n(title\n(x))\n\n[ref]\n", "(title (x))"),
            (
                "[ref]: /url\n\"title\" \"second\"\n\n[ref]\n",
                "\"title\" \"second\"",
            ),
            (
                "[ref]: /url\n\"title\nline2\" tail\npara\n\n[ref]\n",
                "\"title line2\" tail para",
            ),
        ] {
            let blocks = parse_markdown(src);
            assert_eq!(blocks.len(), 2, "{src:?}：{blocks:?}");
            assert_eq!(para_text(&blocks, 0), first, "{src:?}");
            assert!(link_named(&blocks, "ref", "/url"), "{src:?}：{blocks:?}");
        }
        // 下一行标题跨到打断段落的标题行：标题不成立，但定义仍成立；标题行照常成标题。
        let next_heading = parse_markdown("[ref]: /url\n\"title\n# h\"\n\n[ref]\n");
        assert_eq!(next_heading.len(), 3, "{next_heading:?}");
        assert_eq!(para_text(&next_heading, 0), "\"title");
        assert!(
            matches!(&next_heading[1], MdBlock::Heading { level: 1, spans } if spans_text(spans) == "h\""),
            "{next_heading:?}"
        );
        assert!(link_named(&next_heading, "ref", "/url"));
        // 下一行标题写到文末仍未闭合：定义成立，标题样式行留作段落。
        let next_eof = parse_markdown("[ref]: /url\n\"title\nline2\n");
        assert_eq!(next_eof.len(), 1, "{next_eof:?}");
        assert_eq!(para_text(&next_eof, 0), "\"title line2");
    }

    /// 定义行的「4 格以上是缩进代码」必须与块解析共用同一把 ASCII 列尺子。
    /// 旧写法用 `raw.len() - raw.trim_start().len()` 按**字节**量缩进：全角空格
    /// 一个就占 3 字节，两个（6 字节）被当成缩进代码跳过定义收集，而
    /// `indented_code` 按 ASCII 列数不算缩进 ⇒ 同一行在预览里又变回普通段落，
    /// `[x]` 断成字面量。一个全角空格反而正常、两个就坏，口径随字节数飘。
    #[test]
    fn definition_indent_counts_ascii_columns_not_utf8_bytes() {
        for ws in [
            "\u{3000}",
            "\u{3000}\u{3000}",
            "\u{3000}\u{3000}\u{3000}",
            "\u{a0}\u{a0}\u{a0}",
            "\u{2003}\u{2009}",
        ] {
            let src = format!("{ws}[x]: https://e.io\n\n[x]");
            let blocks = parse_markdown(&src);
            assert_eq!(
                blocks.len(),
                1,
                "ws={ws:?}：定义行不该作为正文留下：{blocks:?}"
            );
            let MdBlock::Paragraph { spans } = &blocks[0] else {
                panic!("ws={ws:?}：引用应先并成一段：{blocks:?}");
            };
            assert!(
                spans.iter().any(|s| s.is_link()
                    && s.text == "x"
                    && s.link.as_deref() == Some("https://e.io")),
                "ws={ws:?}：非 ASCII 空白不算缩进列，定义应被收下：{spans:?}"
            );
        }
        // 反面对照：4 个 ASCII 空格 / 一个制表符仍是缩进代码，定义不进表。
        for ws in ["    ", "\t", " \t"] {
            let src = format!("{ws}[x]: https://e.io\n\n[x]");
            let blocks = parse_markdown(&src);
            assert!(
                matches!(&blocks[0], MdBlock::CodeBlock { lines, .. }
                    if lines == &vec!["[x]: https://e.io".to_owned()]),
                "ws={ws:?}：4 列缩进仍是代码块：{blocks:?}"
            );
            assert!(
                links_of_none(&blocks),
                "ws={ws:?}：缩进代码里的定义不进表：{blocks:?}"
            );
        }
        // 脚注定义走同一收集器：两个全角空格同样不能被当成「4 格缩进代码」。
        let notes = parse_markdown("\u{3000}\u{3000}[^1]: 注脚正文\n\n正文[^1]");
        assert!(
            matches!(notes.last(), Some(MdBlock::Footnotes { items }) if items.len() == 1),
            "全角空格缩进的脚注定义应被收下：{notes:?}"
        );
    }

    /// 一段里没有任何链接 ⇒ true（用来断「这条根本不该进表」）。
    fn links_of_none(blocks: &[MdBlock]) -> bool {
        !blocks.iter().any(|b| match b {
            MdBlock::Paragraph { spans } | MdBlock::Heading { spans, .. } => {
                spans.iter().any(|s| s.is_link())
            }
            _ => false,
        })
    }

    /// P471＝注脚定义里再引另一个注脚 ⇒ 那截标签被**吃掉一半**：样式还是脚注标记、
    /// 文本却留在标签原文，读起来是"见b"（`b` 前面什么都没有）。
    /// 病＝发号那一趟 `each_span_list` 跑的时候注脚区还没挂上（它在 `assign_footnotes`
    /// 末尾才 push），而定义正文是在那一趟**之后**才 `inline_with` 出来的。
    #[test]
    fn p471_a_footnote_reference_inside_a_definition_gets_a_number() {
        let blocks = parse_markdown("正文[^a]收尾。\n\n[^a]: 见[^b]。\n\n[^b]: 乙的正文\n");
        let MdBlock::Footnotes { items } = blocks.last().expect("该有注脚区") else {
            panic!("末块该是注脚区：{blocks:?}");
        };
        assert_eq!(items.len(), 2, "{items:?}");
        let flat = |i: usize| -> String {
            items[i]
                .spans
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
        };
        assert_eq!(flat(1), "乙的正文");
        assert_eq!(
            flat(0),
            "见²。",
            "定义里那个 `[^b]` 要发成 b 的编号（上标），不许留裸标签"
        );
        // 反面对照：不许把定义里的标记当字面量整截留下（那等于告诉读者这里有个引用却
        // 永远点不到）——上面那格已经断了"见[^b]"这种形状，这里再断"裸 b"这一形
        assert!(
            !items[0].spans.iter().any(|s| s.text == "b"),
            "标签原文不许当正文留在注脚里：{:?}",
            items[0].spans
        );

        // 两趟共用**同一份**首引表：定义里回指一个正文已经发过号的标签，必须拿到
        // 同一个编号（第二趟另起一张表的话，这里会冒出"第三条脚注"）
        let back = parse_markdown("正文[^a]与[^b]。\n\n[^a]: 回头看[^b]。\n\n[^b]: 乙\n");
        let MdBlock::Footnotes { items } = back.last().expect("该有注脚区") else {
            panic!("{back:?}");
        };
        let flat = |i: usize| -> String {
            items[i]
                .spans
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
        };
        assert_eq!(items.len(), 2, "回指不该冒出第三条脚注：{items:?}");
        assert_eq!(flat(0), "回头看²。", "定义里的 `[^b]` 用正文那个已发的编号");
    }

    /// 脚注：正文里 `[^标签]` 落一个上标编号，定义行**不进正文**，注脚区挂在最后一块。
    /// 改前那条定义行被**引用式链接的收集器**吃掉（标签＝`^1`），于是 `[^1]` 渲成一条
    /// 下划线断链、注脚正文整篇消失——比"不支持"更糟。
    #[test]
    fn footnotes_become_superscripts_and_a_notes_block() {
        let blocks = parse_markdown("看这句[^1]收尾。\n\n[^1]: 这是注脚正文。\n");
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        let MdBlock::Paragraph { spans } = &blocks[0] else {
            panic!("第一块该是段落：{blocks:?}");
        };
        assert!(
            spans.iter().any(|s| s.is_footnote()),
            "该有一个脚注标记：{spans:?}"
        );
        assert_eq!(spans_text(spans), "看这句¹收尾。", "编号用上标数字");
        let MdBlock::Footnotes { items } = &blocks[1] else {
            panic!("最后一块该是注脚区：{blocks:?}");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].number, 1);
        assert_eq!(spans_text(&items[0].spans), "这是注脚正文。");

        // 注脚正文自己走行内解析（链接那套照用）
        let linked = parse_markdown("[^1]\n\n[^1]: 见 [文档](https://e.io)\n");
        let MdBlock::Footnotes { items } = &linked[linked.len() - 1] else {
            panic!("{linked:?}");
        };
        assert!(
            items[0]
                .spans
                .iter()
                .any(|s| s.is_link() && s.link.as_deref() == Some("https://e.io")),
            "注脚正文里的链接该照解：{:?}",
            items[0].spans
        );
    }

    /// 编号按**首次引用**的顺序发（不是定义顺序），而从没被引用的定义排在注脚区末尾——
    /// 用户写下的注脚正文不该因为忘了引用就消失。
    #[test]
    fn footnote_numbers_follow_first_reference_and_keep_orphans() {
        let blocks = parse_markdown("乙[^b] 甲[^a]\n\n[^a]: 注 A\n[^b]: 注 B\n[^c]: 没人引用\n");
        let MdBlock::Paragraph { spans } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        assert_eq!(spans_text(spans), "乙¹ 甲²", "先引用的拿到 1");
        let MdBlock::Footnotes { items } = &blocks[blocks.len() - 1] else {
            panic!("{blocks:?}");
        };
        let notes: Vec<(usize, String)> = items
            .iter()
            .map(|i| (i.number, spans_text(&i.spans)))
            .collect();
        assert_eq!(
            notes,
            vec![
                (1, "注 B".to_owned()),
                (2, "注 A".to_owned()),
                (3, "没人引用".to_owned())
            ],
            "{blocks:?}"
        );
        assert_eq!(blocks.len(), 2, "三条定义行都不该留下正文块：{blocks:?}");
    }

    /// `link_def` 自己的契约：`[^标签]: 目标` **不进**链接定义表。变异探针现量过＝
    /// 收集顺序已经保证这一点，所以这格护栏平时够不着——它是给"哪天把两次判定调个位"
    /// 那一天买的保险，测试把它钉住，不许静默退化成"注脚正文当 URL、`[^1]` 当断链"。
    #[test]
    fn caret_labels_never_enter_the_link_definition_table() {
        assert!(link_def("[^1]: https://e.io").is_none());
        assert!(
            link_def("[ref]: https://e.io").is_some(),
            "对照：普通标签照收"
        );
        let blocks = parse_markdown("[^1]: https://e.io\n\n[^1]\n");
        let MdBlock::Paragraph { spans } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        assert!(spans.iter().any(|s| s.is_footnote()), "{spans:?}");
        assert!(
            !spans.iter().any(|s| s.is_link()),
            "脚注标记不许长成一条链接：{spans:?}"
        );
    }

    /// 反向的那些：查不到定义就原样留着（不给假引用）；围栏里的定义行是代码内容；
    /// 空正文不算定义。这一格与引用式链接「查不到定义⇒不断链」是同一条口径。
    #[test]
    fn unknown_footnote_markers_stay_literal() {
        let blocks = parse_markdown("这里[^x]没定义\n");
        assert_eq!(blocks.len(), 1, "{blocks:?}");
        let MdBlock::Paragraph { spans } = &blocks[0] else {
            panic!("{blocks:?}");
        };
        assert_eq!(spans_text(spans), "这里[^x]没定义");
        assert!(!spans.iter().any(|s| s.is_footnote()));

        let coded = parse_markdown("```\n[^1]: 在代码里\n```\n\n[^1]\n");
        assert!(
            matches!(&coded[0], MdBlock::CodeBlock { lines, .. } if lines == &vec!["[^1]: 在代码里".to_owned()]),
            "{coded:?}"
        );
        assert!(
            !coded.iter().any(|b| matches!(b, MdBlock::Footnotes { .. })),
            "围栏里那行没进定义表 ⇒ 不产生注脚区：{coded:?}"
        );

        let empty = parse_markdown("[^1]: \n\n正文\n");
        assert!(
            !empty.iter().any(|b| matches!(b, MdBlock::Footnotes { .. })),
            "正文为空不算定义：{empty:?}"
        );
    }

    /// P466＝**后半篇的定义行整片丢**：`collect_link_defs` 自己记一个 `in_fence` 布尔，
    /// 规则是"这行开头像围栏就翻状态"；块解析那套闭栏规则却是"同种 marker＋长度 ≥ 开栏＋
    /// 那一行除空白没有别的字符"。两份判据不是一份 ⇒ `~~~` / ` ``` ` / `~~~` 这种混排
    /// 把扫描**卡在栏内**，之后的 `[^a]: …` 与 `[x]: url` 一律不收 ⇒ 前文的引用断成字面量，
    /// 用户看不出为什么。
    #[test]
    fn p466_the_fence_rule_is_shared_with_the_definition_scan() {
        let has_notes = |src: &str| {
            parse_markdown(src)
                .iter()
                .any(|b| matches!(b, MdBlock::Footnotes { .. }))
        };

        // 混排围栏：块解析认为 `~~~` 那一段到第三行就闭了 ⇒ 后面的定义必须收得到
        let mixed = "~~~\n```rust\nx = 1\n~~~\n\n正文[^a]\n\n[^a]: 注脚正文\n";
        assert!(
            has_notes(mixed),
            "混排围栏把扫描卡在栏内 ⇒ 注脚定义整片丢：{:?}",
            parse_markdown(mixed)
        );
        // 对照一：只用一种 marker（真闭栏）那形不许跟着坏
        assert!(
            has_notes("~~~\ny = 2\n~~~\n\n正文[^a]\n\n[^a]: 注脚正文\n"),
            "单种围栏那形仍要收到后面的定义"
        );
        // 对照二（反）：定义行**在栏内**时仍然不算定义——那是既有行为，
        // 不许为了"共用判据"把围栏内的行放开
        assert!(
            !has_notes("```\n[^a]: 在代码里\n```\n\n正文[^a]\n"),
            "围栏内的定义行不算定义"
        );
    }

    /// `<br>` 的几种写法 ⇒ 换行；代码段里仍是字面量。导出工具（Word／Confluence／
    /// 各种富文本转 Markdown）留下的 `<br>` 按字面量显示，等于把用户写下的
    /// 「这里换行」吃掉。
    #[test]
    fn br_tags_become_line_breaks() {
        for src in ["上<br>下", "上<br/>下", "上<br />下", "上<BR>下"] {
            assert_eq!(inline(src), vec![MdSpan::plain("上\n下")], "{src:?}");
        }
        assert_eq!(
            inline("`上<br>下`"),
            vec![code("上<br>下")],
            "代码段里 `<br>` 是内容不是标记"
        );
    }

    #[test]
    fn crlf_and_lone_cr_split_like_common_editors() {
        // \r 与 \n 都是行界；相邻普通行合并为同一段落
        let blocks = parse_markdown("# T\r\n正文A\r正文B\n");
        assert_eq!(blocks.len(), 2);
        assert!(matches!(&blocks[0], MdBlock::Heading { level: 1, .. }));
        match &blocks[1] {
            MdBlock::Paragraph { spans } => {
                assert_eq!(spans_text(spans), "正文A 正文B");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn empty_input_yields_no_blocks() {
        assert!(parse_markdown("").is_empty());
        assert!(parse_markdown("\n\r\n  \n").is_empty());
    }

    /// 预览分行必须与编辑器的行模型同源（定案 R-11「读按全集」）：用异体行界分隔的正文，
    /// 预览该与同样内容用 `\n` 分隔时逐块相等。改前整块被当成一行＝预览说"一段"、
    /// 编辑器里却是三行。
    #[test]
    fn alternative_line_breaks_split_the_preview_like_the_editor() {
        let lf = parse_markdown("正文A\n正文B\n正文C\n");
        let alt = parse_markdown("正文A\u{2028}正文B\u{000C}正文C\u{0085}");
        assert_eq!(alt, lf, "三种异体行界都要断行");
    }

    /// 两份切行器并成一份之后，与上游行模型逐格对账（行界集是**上游实现**）。
    #[test]
    fn both_splitters_share_one_line_break_rule() {
        for text in [
            "a\nb\r\nc\rd\u{000B}e\u{000C}f\u{0085}g\u{2028}h\u{2029}i",
            "a\u{2028}\n b\r\n\u{000B}",
            "solo\n",
        ] {
            let kept = crate::document::split_lines_keep_ending(text);
            let mut expect: Vec<&str> = kept
                .iter()
                .map(|seg| crate::document::trim_line_breaks(seg))
                .collect();
            if text
                .chars()
                .next_back()
                .is_some_and(crate::search::is_line_break)
            {
                expect.push(""); // 幻影末行：与编辑器的行模型同口径
            }
            assert_eq!(
                split_lines(text),
                expect,
                "markdown 那份必须只多一个幻影末行，判据同一份：{text:?}"
            );
            assert_eq!(
                crate::document::Document::from_str(text).line_count(),
                split_lines(text).len(),
                "读侧切行的行数必须等于编辑器行模型的行数：{text:?}"
            );
        }
    }

    /// 一篇「什么都有一点」的真实 README 片段：块型序列必须逐格对上
    /// （预览的观感取决于块的顺序与类型，而不是某一块单独对不对）。
    #[test]
    fn mixed_document_block_shapes_in_order() {
        let src = "# 标题\n\n段落 **粗** 收尾\n\n- 一\n- [x] 二\n1. 三\n\n> 引用\n\n\
                   | 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n\n```py\nprint(1)\n```\n\n---\n";
        let kinds: Vec<&str> = parse_markdown(src)
            .iter()
            .map(|b| match b {
                MdBlock::Heading { .. } => "heading",
                MdBlock::Paragraph { .. } => "paragraph",
                MdBlock::CodeBlock { .. } => "code",
                MdBlock::ListItem { .. } => "item",
                MdBlock::Quote { .. } => "quote",
                MdBlock::Table { .. } => "table",
                MdBlock::Rule => "rule",
                MdBlock::Footnotes { .. } => "notes",
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                "heading",
                "paragraph",
                "item",
                "item",
                "item",
                "quote",
                "table",
                "code",
                "rule"
            ],
            "{src:?}"
        );
    }

    /// 带元数据头的 `.md`（博客／静态站点生成的十有八九如此）：预览里那一段必须
    /// **整块消失**，剩下的块要与「源文件根本没有这段头」时逐格相同。
    #[test]
    fn front_matter_is_skipped_like_renderers_do() {
        let body = "# 标题\n正文";
        for src in [
            format!("---\ntitle: 你好\ntags: [a, b]\n---\n{body}"),
            format!("---\ntitle: 你好\n...\n{body}"),
            format!("+++\ntitle = \"你好\"\n+++\n{body}"),
            format!("---\n---\n{body}"),
        ] {
            assert_eq!(
                parse_markdown(&src),
                parse_markdown(body),
                "front matter 不该留下任何块：{src:?}"
            );
        }
    }

    /// 判据本身：起始栅栏顶格在第一行、且等得到配对，两者缺一都不算 front matter。
    #[test]
    fn front_matter_needs_its_opener_on_the_first_line() {
        assert_eq!(
            front_matter_end(&split_lines("---\ntitle: x\n---\n正文")),
            Some(3),
            "栅栏行是第 0、2 行 ⇒ 从第 3 行起才是正文"
        );
        assert_eq!(
            front_matter_end(&split_lines("\n---\ntitle: x\n---\n正文")),
            None,
            "首行是空行 ⇒ 不是文件头的元数据"
        );
        assert_eq!(
            front_matter_end(&split_lines("---\ntitle: x\n+++\n正文")),
            None,
            "`---` 开栏只与 `---`／`...` 配对，`+++` 不算它的收尾"
        );
        assert_eq!(
            front_matter_end(&split_lines("---\n正文")),
            None,
            "等不到配对 ⇒ 交回普通解析，那个 `---` 是分隔线"
        );
    }

    /// `:251` 那句「4 格以上的 ```` ``` ```` 是代码内容，不是开栏（CommonMark 只允许 3 格）」
    /// 原先**只靠块级顺序**兜：`indented_code` 要上一行是空行（或文件头）才认，
    /// 紧跟正文的那一发 4 格围栏于是躲过它、被 `fence()` 当成真开栏 ⇒
    /// 教程类 Markdown（README 里教人怎么写围栏）示例后面的正文被吃进代码块。
    /// CommonMark 的规矩是**开栏最多缩进 3 格**，与上一行是不是空行无关，
    /// 所以判据归到 `fence_open` 自己身上。
    #[test]
    fn a_fence_indented_four_columns_is_not_an_opener() {
        let kinds = |src: &str| -> Vec<&'static str> {
            parse_markdown(src)
                .iter()
                .map(|b| match b {
                    MdBlock::Paragraph { .. } => "paragraph",
                    MdBlock::CodeBlock { .. } => "code",
                    _ => "other",
                })
                .collect()
        };
        // 紧跟正文的 4 格围栏：整段照旧是正文（改前它开栏，把示例连尾巴吞成代码块）
        let after_prose = parse_markdown("正文\n    ```\n    x\n    ```\n");
        assert_eq!(
            kinds("正文\n    ```\n    x\n    ```\n"),
            vec!["paragraph"],
            "{after_prose:?}"
        );
        let MdBlock::Paragraph { spans } = &after_prose[0] else {
            panic!("{after_prose:?}");
        };
        let text = spans_text(spans);
        for word in ["正文", "x"] {
            assert!(text.contains(word), "{word} 从正文里消失了：{text:?}");
        }

        // 反面对照一：空行之后的 4 格仍然**是缩进代码**（那条顺序判据照旧说话）
        assert_eq!(
            kinds("\n    ```\n    x\n    ```\n"),
            vec!["code"],
            "≥4 格＋上一行空＝缩进代码块"
        );
        // 反面对照二：3 格以内的围栏照旧开栏（CommonMark 允许它打断段落）
        assert_eq!(
            kinds("正文\n   ```\n   fn a() {}\n   ```\n"),
            vec!["paragraph", "code"],
            "三格开栏是本来的规矩"
        );
    }

    /// 反向的下界：没有配对的开篇栅栏仍是分隔线，栅栏成对但不在首行也不许吞正文。
    #[test]
    fn a_lone_or_later_fence_is_still_a_rule() {
        let kinds = |src: &str| -> Vec<&'static str> {
            parse_markdown(src)
                .iter()
                .map(|b| match b {
                    MdBlock::Heading { .. } => "heading",
                    MdBlock::Paragraph { .. } => "paragraph",
                    MdBlock::CodeBlock { .. } => "code",
                    MdBlock::ListItem { .. } => "item",
                    MdBlock::Quote { .. } => "quote",
                    MdBlock::Table { .. } => "table",
                    MdBlock::Rule => "rule",
                    MdBlock::Footnotes { .. } => "notes",
                })
                .collect()
        };
        assert_eq!(
            kinds("---\n正文"),
            vec!["rule", "paragraph"],
            "孤立的 --- 之后正文照旧渲染"
        );
        assert_eq!(
            kinds("# H\n\n---\n\n正文"),
            vec!["heading", "rule", "paragraph"],
            "栅栏不在第一行 ⇒ 与 front matter 无关"
        );
    }

    /// 「起始栅栏必须**顶格**落在第一行」这句在函数文档与上面那条用例题名里写了两遍，
    /// 改前代码却 `trim()` 了首行：缩进的分隔线也被当成元数据开篇栅栏。
    /// `"   ---\n第一段正文\n   ---\n第二段"` 改前只剩「第二段」一条块——两条规则与
    /// 第一段正文整块隐去；而按 CommonMark 那条缩进的 `---` 就是一条分隔线
    /// （`is_rule` 自己也按 trim 认它），根本不该走 front matter 这条路。
    /// 收尾栅栏一侧**照旧容忍缩进**：这条承诺只管起始行，收紧收尾属于改判，
    /// 所以那也写成一格，免得下一轮有人「顺手统一」。
    #[test]
    fn an_indented_opener_is_a_rule_not_front_matter() {
        assert_eq!(
            front_matter_end(&split_lines("   ---\ntitle: x\n   ---\n正文")),
            None,
            "顶格＝一个前导空白都不许有"
        );
        // 端到端：两条规则＋两段正文都在（改前整篇只剩「第二段」那一个段落块）。
        // 行间的空行是故意的：`正文` 紧跟一行 `---` 会被判成 setext 标题（既定语义，
        // 与本条缺陷无关），拿空行隔开才看得见「规则/段落/规则/段落」这四块。
        let kinds: Vec<&'static str> = parse_markdown("   ---\n\n第一段正文\n\n   ---\n\n第二段\n")
            .iter()
            .map(|b| match b {
                MdBlock::Paragraph { .. } => "paragraph",
                MdBlock::Rule => "rule",
                MdBlock::Heading { .. } => "heading",
                _ => "other",
            })
            .collect();
        assert_eq!(
            kinds,
            vec!["rule", "paragraph", "rule", "paragraph"],
            "缩进栅栏不许把后面的正文一起吞掉"
        );

        // 反面对照：顶格开栏照旧认成 front matter（挡住「一律不认」的过宽修法）
        assert_eq!(
            front_matter_end(&split_lines("---\ntitle: x\n---\n正文")),
            Some(3),
            "顶格开栏＋顶格收尾＝元数据"
        );
        // 收尾行带缩进仍然配对：承诺只约束起始行，这一侧不许跟着收紧
        assert_eq!(
            front_matter_end(&split_lines("---\ntitle: x\n   ---\n正文")),
            Some(3),
            "收尾栅栏容忍缩进＝既定口径"
        );
    }

    /// 实体解码：`&amp;` 这类导出工具留下的转义，预览里该显示成它本来的字符。
    #[test]
    fn named_and_numeric_entities_are_decoded() {
        let blocks = parse_markdown("A &amp; B &lt;x&gt; 空格&nbsp;末 &#65;&#x4e2d;&#9;");
        let MdBlock::Paragraph { spans } = &blocks[0] else {
            panic!("期望一个段落：{blocks:?}");
        };
        assert_eq!(spans_text(spans), "A & B <x> 空格\u{00A0}末 A中\u{0009}");
    }

    /// 不认识的名字、没分号、位数不对的数值引用与转义压住的 `&` 仍原样显示；
    /// 数值引用里的 NUL/代理区/超界码位按 CommonMark 产出 U+FFFD。
    #[test]
    fn undecodable_entities_stay_literal_and_invalid_numeric_references_are_replaced() {
        for src in [
            "&notreal;",
            "&amp",
            "&#;",
            "&#xZZ;",
            "&#12345678;",
            "\\&amp;",
        ] {
            let blocks = parse_markdown(src);
            let MdBlock::Paragraph { spans } = &blocks[0] else {
                panic!("期望一个段落：{src:?}");
            };
            assert_eq!(
                spans_text(spans),
                src.replace("\\&", "&"),
                "{src:?} 该原样显示"
            );
        }
        for src in ["&#0;", "&#xD800;", "&#x110000;"] {
            let blocks = parse_markdown(src);
            let MdBlock::Paragraph { spans } = &blocks[0] else {
                panic!("期望一个段落：{src:?}");
            };
            assert_eq!(spans_text(spans), "\u{FFFD}", "{src:?} 该改成替换字符");
        }
    }

    /// 代码段里不译（CommonMark：代码内容原样），链接目标要译——不解开点出去的是错 URL。
    #[test]
    fn code_keeps_entities_but_link_targets_decode() {
        let blocks = parse_markdown("`&amp;` 与 [&amp;](https://e.io/a?x=1&amp;y=2)");
        let MdBlock::Paragraph { spans } = &blocks[0] else {
            panic!("期望一个段落：{blocks:?}");
        };
        assert_eq!(spans_text(spans), "&amp; 与 &");
        let link = spans
            .iter()
            .find_map(|s| s.link.clone())
            .unwrap_or_default();
        assert_eq!(link, "https://e.io/a?x=1&y=2", "目标里的 &amp; 要解开");
    }

    /// 数值型字符引用按 CommonMark 的位数语法：十进制 1–7 位、十六进制 1–6 位，
    /// `x`/`X` 均可。旧 `parse_entity` 只限制实体名总长 ≤10，把 8–9 位十进制
    /// （`&#00000065;`）与 7–8 位十六进制（`&#x0000041;`）也解成 A；位数超出的
    /// 写进正文或链接目标都该原样保留。
    #[test]
    fn numeric_entities_allow_only_spec_digit_counts() {
        let para = |src: &str| -> String {
            match &parse_markdown(src)[0] {
                MdBlock::Paragraph { spans } => spans_text(spans),
                other => panic!("期望一个段落：{other:?}"),
            }
        };
        // 7 位十进制、6 位十六进制（含大写 X）合法；十进制 8/9 位、十六进制 7/8 位原样。
        assert_eq!(para("&#65;"), "A");
        assert_eq!(para("&#0000065;"), "A");
        assert_eq!(para("&#00000065;"), "&#00000065;");
        assert_eq!(para("&#000000065;"), "&#000000065;");
        assert_eq!(para("&#x41;"), "A");
        assert_eq!(para("&#X41;"), "A");
        assert_eq!(para("&#x000041;"), "A");
        assert_eq!(para("&#x0000041;"), "&#x0000041;");
        assert_eq!(para("&#x00000041;"), "&#x00000041;");
        assert_eq!(para("&#000000000065;"), "&#000000000065;");
        // 非法数字与空位数仍原样。
        for src in ["&#;", "&#x;", "&#12a;", "&#xZZ;"] {
            assert_eq!(para(src), src, "{src:?}");
        }
        // 链接目标走同一判据：合法实体解码，超位数原样留在目标里。
        let dest = |src: &str| -> String {
            parse_markdown(src)
                .into_iter()
                .flat_map(|b| match b {
                    MdBlock::Paragraph { spans } => spans,
                    _ => Vec::new(),
                })
                .find_map(|s| s.link)
                .unwrap_or_default()
        };
        assert_eq!(dest("[x](&#0000065;)"), "A");
        assert_eq!(dest("[x](&#x000041;)"), "A");
        assert_eq!(dest("[x](&#00000065;)"), "&#00000065;");
        assert_eq!(dest("[x](&#x0000041;)"), "&#x0000041;");
    }
    /// 硬换行的两种写法都要在段落的文本里留一个 `\n`（渲染层据此折行），
    /// 单个尾空格与被转义的双反斜杠仍算软换行——不区分这两格就会把「换行」
    /// 变成「每个回车都断行」。
    #[test]
    fn hard_line_breaks_survive_into_the_span_text() {
        let para = |src: &str| -> String {
            match &parse_markdown(src)[0] {
                MdBlock::Paragraph { spans } => spans_text(spans),
                other => panic!("期望一个段落：{other:?}"),
            }
        };
        assert_eq!(para("第一行  \n第二行"), "第一行\n第二行");
        assert_eq!(para("第一行\\\n第二行"), "第一行\n第二行");
        assert_eq!(para("甲  \n乙  \n丙"), "甲\n乙\n丙", "连着三行都硬换行");
        assert_eq!(
            para("第一行 \n第二行"),
            "第一行 第二行",
            "单个尾空格不算硬换行"
        );
        assert_eq!(
            para("第一行\\\\\n第二行"),
            "第一行\\ 第二行",
            "双反斜杠＝转义的反斜杠＋软换行"
        );
        assert_eq!(para("末行  \n"), "末行", "段尾的硬换行标记不产生多余的换行");
    }

    /// 下划线式标题（setext）：`标题` 下面压一行 `=` 或 `-` 就是标题，不是
    /// 「一段正文加一条横线」——后者是改前的读法，看上去像排版坏了。
    #[test]
    fn setext_underlines_upgrade_the_paragraph_to_a_heading() {
        assert_eq!(
            parse_markdown("标题\n==="),
            vec![MdBlock::Heading {
                level: 1,
                spans: vec![MdSpan::plain("标题")],
            }],
            "下划线本身不该留在文本里"
        );
        assert_eq!(
            parse_markdown("甲\n乙\n====="),
            vec![MdBlock::Heading {
                level: 1,
                spans: vec![MdSpan::plain("甲 乙")],
            }],
            "整段正文一起升上去"
        );
        let two = parse_markdown("小节\n---\n正文");
        assert!(
            matches!(two[0], MdBlock::Heading { level: 2, .. }),
            "一行 `-` 是二级标题下划线：{two:?}"
        );
        assert_eq!(two.len(), 2, "下划线被吃掉，不该多出块：{two:?}");
    }

    /// 反向的那些：上面没有正文、上面那段被硬换行打断、带空格的 `- - -`——
    /// 都不许升成标题。（CommonMark 明确排除含硬换行的 setext 标题。）
    #[test]
    fn setext_needs_a_clean_paragraph_above_it() {
        let shapes = |src: &str| -> Vec<String> {
            parse_markdown(src)
                .iter()
                .map(|b| match b {
                    MdBlock::Heading { level, .. } => format!("heading{level}"),
                    MdBlock::Paragraph { .. } => "paragraph".to_owned(),
                    MdBlock::CodeBlock { .. } => "code".to_owned(),
                    MdBlock::ListItem { .. } => "item".to_owned(),
                    MdBlock::Quote { .. } => "quote".to_owned(),
                    MdBlock::Table { .. } => "table".to_owned(),
                    MdBlock::Rule => "rule".to_owned(),
                    MdBlock::Footnotes { .. } => "notes".to_owned(),
                })
                .collect()
        };
        assert_eq!(
            shapes("===\n正文"),
            vec!["paragraph"],
            "上面没正文 ⇒ `===` 只是文字"
        );
        assert_eq!(
            shapes("# H\n==="),
            vec!["heading1", "paragraph"],
            "`#` 标题不是段落，下划线跟它无关"
        );
        assert_eq!(
            shapes("甲  \n乙\n---"),
            vec!["paragraph", "rule"],
            "段里有硬换行就不算 setext"
        );
        assert_eq!(
            shapes("- 项\n---"),
            vec!["item", "rule"],
            "列表项后面的 --- 仍是分隔线"
        );
        assert_eq!(
            shapes("正文\n- - -"),
            vec!["paragraph", "rule"],
            "带空格的 --- 不是下划线"
        );
    }

    /// 列表项**回车续写**的判据：接下一项（有序进位、任务框给空框）、空项退出列表、
    /// 非列表行交回普通回车。编辑面（`enter_markdown`）唯一动手的就是这张表。
    #[test]
    fn enter_action_continues_the_list_or_exits_it() {
        let next = |line: &str| match list_enter_action(line) {
            Some(MdListEnter::Next { prefix, .. }) => prefix,
            other => panic!("期望 Next：{other:?}"),
        };
        let exit = |line: &str| match list_enter_action(line) {
            Some(MdListEnter::Exit {
                marker_start,
                marker_end,
            }) => {
                assert_eq!(marker_start, 0, "普通列表的标记就是从行首起");
                marker_end
            }
            other => panic!("期望 Exit：{other:?}"),
        };
        assert_eq!(next("- 甲"), "- ");
        assert_eq!(next("* 甲"), "* ");
        assert_eq!(next("+ 甲"), "+ ");
        assert_eq!(next("  - 甲"), "  - ", "缩进跟着走");
        assert_eq!(next("\t- 甲"), "\t- ");
        assert_eq!(next("3. 甲"), "4. ");
        assert_eq!(next("3) 甲"), "4) ", "`)` 分隔符同样认");
        assert_eq!(next("08. 甲"), "09. ", "零位宽度保持");
        assert_eq!(next("9. 甲"), "10. ");
        assert_eq!(next("- [x] 甲"), "- [ ] ", "已勾的项接出来是**空框**");
        assert_eq!(next("  * [X] 甲"), "  * [ ] ");
        assert_eq!(
            next("1. [x] 甲"),
            "2. [ ] ",
            "有序任务框：这条期望在本文件里改过两次判据——先按「只有无序项有框」写成 `2. `，\n\
             后来解析器（`list_item`）认了 GFM 的有序任务列表，这条连**输入形状**一起订正，\n\
             两层口径不许再各走各的"
        );

        assert_eq!(exit("- "), 2, "空项：删掉行首这 2 个字符");
        assert_eq!(exit("-   "), 4, "标记后的空白一并删");
        assert_eq!(exit("  -  "), 5, "缩进也算标记那截");
        assert_eq!(exit("2. "), 3);
        assert_eq!(exit("- [ ]"), 5, "只剩一个空框也算空项");

        for line in ["正文", "-abc", "1.ab", "---", "*** 粗", "", "  ", "# 标题"] {
            assert!(list_enter_action(line).is_none(), "{line:?} 不该被当列表项");
        }
    }

    /// 引用块里的回车：栏跟着续、栏里的列表一起续；空栏退引用，空列表项只摘列表那截。
    /// 引用判据拿的是解析器那一份（`quote`），所以 `>甲` 这种不带空格的也算引用。
    #[test]
    fn quote_enter_continues_the_bar_and_the_list_inside_it() {
        let next = |line: &str| match quote_list_enter_action(line) {
            Some(MdListEnter::Next { prefix, .. }) => prefix,
            other => panic!("期望 Next：{other:?}"),
        };
        let exit = |line: &str| match quote_list_enter_action(line) {
            Some(MdListEnter::Exit {
                marker_start,
                marker_end,
            }) => (marker_start, marker_end),
            other => panic!("期望 Exit：{other:?}"),
        };

        assert_eq!(next("> 甲"), "> ");
        assert_eq!(next(">> 甲"), ">> ", "两道栏各带一份");
        assert_eq!(
            next("> - 甲"),
            "> - ",
            "引用里的列表项一起接（d77caa1 之后栏内本来就按块级解析）"
        );
        assert_eq!(next("> 3. 甲"), "> 4. ", "有序号照样进位");
        assert_eq!(next("> - [x] 甲"), "> - [ ] ", "任务框接出来是空框");
        assert_eq!(next("  > 甲"), "  > ", "行首缩进带过来");
        assert_eq!(next(">甲"), "> ", "栏后不带空格也算引用，与解析器同一判据");
        assert_eq!(
            next("> # 标题"),
            "> ",
            "续的是「引用」这一层，与栏里装的是什么块无关"
        );
        assert_eq!(
            next(">[x] 甲"),
            "> ",
            "脱离列表标记的任务框不算列表项，只续栏"
        );

        // 空栏 ⇒ 摘掉原样那截，回车退出引用
        assert_eq!(exit(">"), (0, 1));
        assert_eq!(exit("> "), (0, 2));
        assert_eq!(exit(">   "), (0, 4), "栏后多余空白也算标记那截");
        assert_eq!(exit(">> "), (0, 3));
        assert_eq!(exit("  > "), (0, 4), "行首缩进一起摘");
        // 栏里剩一个空列表项 ⇒ 只摘列表那截、栏留着（一层一层退）
        assert_eq!(exit("> - "), (2, 4));
        assert_eq!(exit(">  3. "), (3, 6));

        // 非引用行＝原样交回普通列表判据（应用层只调这一个函数，退路在这钉住）
        assert_eq!(next("- 甲"), "- ");
        assert_eq!(exit("- "), (0, 2));
        assert!(quote_list_enter_action("正文").is_none());
        assert!(quote_list_enter_action("").is_none());
    }

    /// 行首 Unicode 空白（全角空格、NBSP、NEL 等）不是引用缩进：解析器与编辑面
    /// 都必须按同一份 ASCII 空白口径判，否则回车续写会在多字节字符中间切片。
    #[test]
    fn unicode_leading_whitespace_is_not_quote_indent() {
        for line in [
            "\u{3000}> 甲",
            "\u{00a0}> 甲",
            "\u{2003}> 甲",
            "\u{0085}> 甲",
        ] {
            assert!(
                quote_list_enter_action(line).is_none(),
                "{line:?} 不应被当作引用行续写"
            );
            assert!(quote(line).is_none(), "{line:?} 不应被解析成引用");
        }
        let blocks = parse_markdown("\u{3000}> 甲\n");
        assert!(
            matches!(blocks.as_slice(), [MdBlock::Paragraph { .. }]),
            "全角空格后的 > 只是普通正文：{blocks:?}"
        );
    }

    // ---------- 第 315 轮 C1：包／解行内标记（编辑面判据） ----------

    /// 按 [`MdWrapEdit`] 的偏移取回新选区罩住的那截正文。
    fn selected_body(e: &MdWrapEdit) -> String {
        let (off, len) = e.select.expect("这一格应当保留选区");
        e.text.chars().skip(off).take(len).collect()
    }

    #[test]
    fn wrap_without_selection_inserts_an_empty_pair() {
        for (m, want, caret) in [
            (MdInlineMarker::Bold, "****", 2),
            (MdInlineMarker::Italic, "**", 1),
            (MdInlineMarker::Code, "``", 1),
            (MdInlineMarker::Strike, "~~~~", 2),
            (MdInlineMarker::Link, "[]()", 1),
        ] {
            let e = wrap_action(None, "正文 ", " 结尾", m);
            assert_eq!(e.text, want, "{m:?} 按下去先落一对空记号");
            assert_eq!(e.select, None, "没有正文可选");
            assert_eq!((e.head_cut, e.tail_cut), (0, 0), "没邻接记号可删");
            assert_eq!(e.caret, caret, "{m:?} 光标要落在两记号中间");
        }
    }

    #[test]
    fn wrapping_then_pressing_again_unwraps_it() {
        for (m, open, close) in [
            (MdInlineMarker::Bold, "**", "**"),
            (MdInlineMarker::Italic, "*", "*"),
            (MdInlineMarker::Code, "`", "`"),
            (MdInlineMarker::Strike, "~~", "~~"),
        ] {
            // 第一下：包起来，选区收缩到正文（记号落在选区外）
            let wrapped = wrap_action(Some("重点"), "", "", m);
            assert_eq!(wrapped.text, format!("{open}重点{close}"));
            assert_eq!(selected_body(&wrapped), "重点", "包完选区要还罩住正文");
            // 第二下：记号紧贴选区两侧 ⇒ 判的是邻接上下文，只看选区自身永远解不掉
            let off = wrap_action(Some("重点"), &format!("是{open}"), &format!("{close}的"), m);
            assert_eq!(off.text, "重点", "{m:?} 再按一次要剥回原样");
            assert_eq!(
                (off.head_cut, off.tail_cut),
                (open.chars().count(), close.chars().count()),
                "{m:?} 那两截记号在选区外面，得靠邻接删"
            );
            assert_eq!(selected_body(&off), "重点", "解完仍罩住正文");
        }
    }

    #[test]
    fn a_pair_selected_whole_is_stripped_and_an_empty_one_deleted() {
        let e = wrap_action(Some("**甲**"), "", "", MdInlineMarker::Bold);
        assert_eq!(e.text, "甲");
        assert_eq!((e.head_cut, e.tail_cut), (0, 0), "剥的是选区自身，不动邻接");
        assert_eq!(selected_body(&e), "甲");

        let empty = wrap_action(Some("****"), "", "", MdInlineMarker::Bold);
        assert_eq!(empty.text, "", "选中一对空记号 ⇒ 整对删掉");
        assert_eq!(empty.select, None);

        // 只有一截开栏：先剥头再剥尾，不会把头尾算成同一串字符 ⇒ 照常再加一层
        let half = wrap_action(Some("**甲"), "", "", MdInlineMarker::Bold);
        assert_eq!(half.text, "****甲**");
    }

    #[test]
    fn edge_whitespace_stays_outside_the_markers() {
        let e = wrap_action(Some("  甲  "), "", "", MdInlineMarker::Bold);
        assert_eq!(e.text, "  **甲**  ", "连选带上的空白不该被关进粗体里");
        assert_eq!(selected_body(&e), "甲");
        assert_eq!(e.caret, "  **甲".chars().count());

        // 纯空白的选区：不提空白（一提就只剩空正文），原样包起来反倒看得出发生了什么
        let ws = wrap_action(Some("   "), "", "", MdInlineMarker::Bold);
        assert_eq!(ws.text, "**   **");
        assert_eq!(selected_body(&ws), "   ");
    }

    #[test]
    fn link_wrap_puts_the_caret_where_the_target_goes() {
        let bare = wrap_action(None, "", "", MdInlineMarker::Link);
        assert_eq!(bare.text, "[]()");
        assert_eq!(bare.caret, 1, "先让光标落在括号中间写正文");

        let e = wrap_action(Some("官网"), "", "", MdInlineMarker::Link);
        assert_eq!(e.text, "[官网]()");
        assert_eq!(e.select, None, "正文已就位，不再留着选区");
        assert_eq!(e.caret, "[官网](".chars().count(), "光标进目标槽等着填 URL");

        let off = wrap_action(Some("官网"), "[", "]()", MdInlineMarker::Link);
        assert_eq!(off.text, "官网");
        assert_eq!(
            (off.head_cut, off.tail_cut),
            (1, 3),
            "解包吃掉 `[` 与 `]()`"
        );
    }

    /// 跨行的一段粗体在预览里确实成立 ⇒ 包裹判据**不需要**「多行不生效」的提醒分支。
    /// 对拍基准＝GitHub：同一份文本出 `<strong>甲<br>乙</strong>`。
    #[test]
    fn bold_span_may_cross_lines_in_a_paragraph() {
        assert_eq!(
            parse_markdown("正文 **甲\n乙** 结尾"),
            vec![MdBlock::Paragraph {
                spans: vec![
                    MdSpan::plain("正文 "),
                    styled("甲 乙", MD_BOLD),
                    MdSpan::plain(" 结尾"),
                ]
            }],
            "段落把连续行并成一份文本，粗体跨得过去"
        );
    }

    /// 表格的成本契约：**每一格最多被行内解析一次**。
    ///
    /// 病在判据那一侧——段落续行要用 `is_table_start` 断句，改前它就是
    /// `table(...).is_some()`，于是表格紧贴段落的那一种写法（中间不空行）会把
    /// 整张表解析两遍：一遍为答布尔，一遍为产出。大文档里这一份落在**每次按键**上。
    #[test]
    fn table_cells_are_parsed_exactly_once() {
        let (rows, cols) = (40usize, 4usize);
        fn row(cols: usize, cell: impl Fn(usize) -> String) -> String {
            let mut s = String::new();
            for c in 0..cols {
                s.push_str("| ");
                s.push_str(&cell(c));
                s.push(' ');
            }
            s.push_str("|\n");
            s
        }
        // 段落**紧贴**表格（没有空行）⇒ 段落续行判据会为表格首行问一次 is_table_start
        let mut src = String::from("# 表格\n\n正文第一段最后一行\n");
        src.push_str(&row(cols, |c| format!("列{c}")));
        src.push_str(&row(cols, |_| "-".repeat(8)));
        for r in 0..rows {
            src.push_str(&row(cols, |c| format!("第{r}行第{c}格")));
        }

        MD_TABLE_CELL_PARSES.with(|c| c.set(0));
        let blocks = parse_markdown(&src);
        let parsed = MD_TABLE_CELL_PARSES.with(|c| c.get());

        // 夹具自证：那张表真的成了表（表头＋数据行的每一格都在块里）
        let cells: usize = blocks
            .iter()
            .map(|b| match b {
                MdBlock::Table { header, rows, .. } => {
                    header.len() + rows.iter().map(|r| r.len()).sum::<usize>()
                }
                _ => 0,
            })
            .sum();
        assert_eq!(
            cells,
            (rows + 1) * cols,
            "夹具里的表格没被解析成表格：这条断言就成了空断言"
        );
        assert_eq!(
            cells, parsed,
            "格被行内解析了 {parsed} 次，而表里只有 {cells} 格＝判据那一问把整表又解了一遍"
        );
    }

    /// 围栏正文**只抄一遍**：续行判据那一问不该把整段代码再抄一份然后丢掉。
    ///
    /// `fence()` 未闭栏时会一路吃到文档末尾，改前 `starts_new_block` 就靠它答布尔，
    /// 所以段落紧贴未闭栏的写法（贴日志／贴报错最常见）整篇被抄两遍。
    #[test]
    fn fence_bodies_are_copied_exactly_once() {
        let mut src = String::from("# 未闭栏\n\n正文第一段最后一行\n```text\n");
        // 末行**不带**换行：带了就多一个幻影末行，块里行数就不是 30 了（夹具自证那格
        // 会先把这件事报出来，而不是让下面的等式糊里糊涂成立）
        for i in 0..30 {
            if i > 0 {
                src.push('\n');
            }
            src.push_str(&format!("第{i}行被围栏包着的正文"));
        }

        MD_FENCE_BODY_PUSHES.with(|c| c.set(0));
        let blocks = parse_markdown(&src);
        let copied = MD_FENCE_BODY_PUSHES.with(|c| c.get());

        // 夹具自证：未闭栏确实成了一整块代码（不成块，这条断言就是空断言）
        let lines_in_blocks: usize = blocks
            .iter()
            .map(|b| match b {
                MdBlock::CodeBlock { lines, .. } => lines.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(
            lines_in_blocks, 30,
            "夹具里的未闭栏没吃下 30 行正文：这条断言就成了空断言"
        );
        assert_eq!(
            lines_in_blocks, copied,
            "围栏正文被抄了 {copied} 行，块里只有 {lines_in_blocks} 行＝判据那一问抄了一遍丢掉"
        );
    }

    /// 脚注查表的账：**过目次数与「引用数 × 定义数」脱钩**。
    ///
    /// 病＝标签表是 `Vec`，「这标签有定义吗」每问一次就把整张表逐条比一遍。
    /// 现量：300 条脚注 18 万次比对、600 条 72 万次——文档翻倍、工作量四倍，
    /// 而这一份以前落在**每次按键**的重解析里。
    #[test]
    fn footnote_lookups_do_not_scale_with_refs_times_defs() {
        let n = 120usize;
        let mut src = String::from("# 脚注\n\n正文：");
        for i in 0..n {
            src.push_str(&format!("第一{i}处引用[^{i}]，"));
        }
        src.push_str("收尾。\n\n");
        for i in 0..n {
            src.push_str(&format!("[^{i}]: 第{i}条注脚正文。\n"));
        }

        MD_NOTE_SCANS.with(|c| c.set(0));
        let blocks = parse_markdown(&src);
        let scans = MD_NOTE_SCANS.with(|c| c.get());

        // 夹具自证：n 条定义确实都进了注脚区（不然下面的比值是空比值）
        let defs = blocks
            .iter()
            .find_map(|b| match b {
                MdBlock::Footnotes { items } => Some(items.len()),
                _ => None,
            })
            .expect("夹具的脚注定义应产生注脚区块");
        assert_eq!(defs, n, "注脚区收条数与夹具定义数不符：夹具没被解析成脚注");
        assert!(
            scans <= defs,
            "脚注表被过了 {scans} 次而定义只有 {defs} 条＝查标签还在逐条比对"
        );
    }
}
