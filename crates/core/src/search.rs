//! 纯文本查找与替换。
//!
//! M1 采用 O(n·m) 字符级扫描，几十 MB 量级完全够用；
//! M2 随 rope 化升级为增量匹配。
//!
//! 大小写语义（第 306 轮 M10b＝定案 R-21 **改判**）：不敏感时按 **Unicode 简单大小写折叠**，
//! 与正则 `(?i)` 用同一份表、同一个算法（判据只有一份，在 [`crate::case_fold`]）。
//! 折叠是 1:1 的字符映射 ⇒ 命中跨度的字符数不受折叠影响，位置计数仍然安全。
//! 字节窗口扫描（O-11／O-13 量出来的快路径）只在"整段是 ASCII"时使用——
//! ASCII 上逐字节 XOR 0x20 与 Unicode 折叠逐对等价，那条等价由用例穷举 128×128 钉住。

/// 一个匹配的位置：行号、行内字符列（均从 0 计）。
///
/// **API 变更（P26）**：新增 `len_chars` 字段——命中的「选区显示字符跨度」，
/// 与编辑器 `select_span` / `line_display_len` 同一坐标口径：
/// 行尾 `\r` 不计、每跨一行计 1。单行命中它恒等于查询字符数；
/// 跨行命中在 CRLF 文档上小于原始字符数（`\r\n` 整体只计 1），
/// 因此可以直接喂给 `select_span` 还原选区，不会多走一格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchPos {
    pub line: usize,
    pub col: usize,
    /// 命中的选区显示跨度（见结构体文档），单位与光标列一致。
    pub len_chars: usize,
}

use crate::case_fold::{case_fold_eq, compare_key};
use crate::document::Document;

/// 整词判定的词字符：Unicode 字母/数字 + 下划线（`\w` 的宽松近似；
/// CJK 连续段落同属一个词，与主流编辑器的整词口径一致）。
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

// ---------- 行界口径（查找 ↔ ropey 对齐） ----------

/// ropey `unicode_lines`（默认特性）的**行界全集**：`\n`、孤立 `\r`、VT、FF、NEL、LS、PS
/// （`\r\n` 是这两位的配对，算一个行界单元）。
///
/// 全仓**读**的方向——行号、列夹紧、点击落点、切行、跨行查找——都以此为准；
/// **写**的方向（[`crate::document::LineEnding::normalize`] 与主导行尾检测）刻意只处理
/// `\r\n` / `\n` / 孤立 `\r` 三种：异体行界字符是用户文件里的**数据**，改写它等于
/// 静默变更内容（定案见 `docs/决策记录.md` R-11）。
///
/// 这份表必须由用例钉住"与 ropey 完备且最小一致"（见 `line_break_chars_match_ropey_exactly`）：
/// 它是**上游实现**，ropey 哪天加/减一个行界字符，整套坐标系会无声漂移。
pub const LINE_BREAK_CHARS: [char; 7] = [
    '\n', '\r', '\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}',
];

/// `c` 本身是否构成一个行界。CRLF 的配对宽度只有 `line_break_byte_len` 关心，
/// 因为它要看后一个字符。
pub fn is_line_break(c: char) -> bool {
    LINE_BREAK_CHARS.contains(&c)
}

/// `text` 里的**行界单元**个数（R-22：全仓"这段文本跨了几行"只问这一句）。
///
/// CRLF 计一个单元，异体行界（VT/FF/NEL/LS/PS）各计一个 ⇒ 与 ropey 的行号增量
/// 同源。算式**不重写一遍**，而是复用 [`for_each_line`] 那一份切行（其内核
/// `for_each_line_until`）：行界单元数恒等于最后一行的下标。此前各处各写一份
/// `matches('\n').count()`，那是同一判据的第二份抄本，只认 `\n` ⇒ 异体行界与
/// CR-only 文档上少算（书签重映射漂移、状态栏报「已复制 0 行」）。
pub fn line_break_units(text: &str) -> usize {
    let mut last_index = 0usize;
    let _ = for_each_line_until(text, |line_idx, _| {
        last_index = line_idx;
        std::ops::ControlFlow::Continue(())
    });
    last_index
}

/// 去掉 `text` **末尾**的所有行界（[`str::trim_end_matches`] 的全集版：
/// 反复剥掉末尾那一个行界单元，直到末尾不是行界为止）。
///
/// 单个单元的剥法复用 [`crate::document::trim_line_breaks`] 那一份（CRLF 配对
/// 只在它那里判一次），本函数只负责「反复」；异体行界各算一个单元，故 `"a\r\n"`
/// 剥到 `"a"`、`"a\u{000B}"` 也剥到 `"a"`，而只 `trim_end_matches('\n')` 的旧写法
/// 会在前者留下孤立的 `"a\r"`。
pub fn trim_end_line_breaks(text: &str) -> &str {
    let mut rest = text;
    loop {
        let next = crate::document::trim_line_breaks(rest);
        if next.len() == rest.len() {
            return rest;
        }
        rest = next;
    }
}

/// ropey `unicode_lines` 行界全集的判定：`c` 构成的行界共几字节
/// （CRLF 配对算一个单元计 2 字节），非行界返回 0。
///
/// 这是查找模块与编辑器（ropey 默认 `unicode_lines` 特性）行号坐标的
/// 唯一对齐点：全集见 [`LINE_BREAK_CHARS`]。旧实现只认 `\n`，在含孤立 `\r`
/// 的文档上（加载器明确支持的经典 Mac CR 文件）所有命中的行号都会漂移、
/// 选区定位错位。
fn line_break_byte_len(c: char, next: Option<char>) -> usize {
    if !is_line_break(c) {
        return 0;
    }
    let mut len = c.len_utf8();
    if c == '\r' && next == Some('\n') {
        len += '\n'.len_utf8();
    }
    len
}

/// 按 ropey 行界全集把 `text` 切成行并逐行回调（行内容不含行界）。
///
/// 公开形态不变（app 层在用）。需要在命中数封顶时早退的调用方走
/// `for_each_line_until`——切行逻辑仅此一份，两者不可能口径漂移。
pub fn for_each_line(text: &str, mut f: impl FnMut(usize, &str)) {
    let _ = for_each_line_until(text, |line_idx, line| {
        f(line_idx, line);
        std::ops::ControlFlow::Continue(())
    });
}

/// [`for_each_line`] 的可早退版：回调返回 [`std::ops::ControlFlow::Break`]
/// 时立刻停止切行与后续字符扫描（O-13「命中取满即收口」的基础设施）。
///
/// `pub(crate)` 而非私有：语言嗅探取「编辑器的第一行」也走这一份（`highlight.rs`
/// 的 `first_line_language`）——只数一行不必把整份样本切完，而**判据必须是同一份**，
/// 不能再抄一遍 `str::lines()`（那正是 R-11「读按全集」历来漏的地方）。
pub(crate) fn for_each_line_until(
    text: &str,
    mut f: impl FnMut(usize, &str) -> std::ops::ControlFlow<()>,
) -> std::ops::ControlFlow<()> {
    let mut line_start = 0usize;
    let mut line_idx = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().copied().map(|(_, nc)| nc);
        let blen = line_break_byte_len(c, next);
        if blen == 0 {
            continue;
        }
        f(line_idx, &text[line_start..i])?;
        line_idx += 1;
        line_start = i + blen;
        if c == '\r' && next == Some('\n') {
            // 消费 CRLF 配对的 \n。**按字符身份判，不按宽度**：旧判据写成
            // `blen == 2`，而 NEL(U+0085) 本身就是 2 字节 → 「NEL 后紧跟一个
            // 字符」时那个字符被无条件吃掉，NEL+\n 并成一行（行内容里还留着
            // 裸 \n），此后所有行号左移一位（P217）。
            chars.next();
        }
    }
    f(line_idx, &text[line_start..])
}

/// 在片段内找第一个「完整落在片段内」的行界，返回 (起始字节偏移, 字节数)。
///
/// 片段末尾悬置的 `\r` 不在此返回——它可能是跨块 `\r\n` 的前半，
/// 由调用方按 [`MultiLineScanner::pending_cr`] 同款逻辑裁决。
fn next_line_break(s: &str) -> Option<(usize, usize)> {
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().copied().map(|(_, nc)| nc);
        let blen = line_break_byte_len(c, next);
        if blen == 0 {
            continue;
        }
        if c == '\r' && next.is_none() {
            return None; // 片段末尾的 \r：跨块归并悬置
        }
        return Some((i, blen));
    }
    None
}

/// 找出全部匹配（按文档顺序）。查询串为空时返回空表。
///
/// P26：查询含行界字符（`\n`，P257 起另含 `\r`）时走 `MultiLineScanner`
/// 跨行归一分支——文本侧 `\r\n` / 孤立 `\r` / `\n` 都算一个换行单元，
/// 与查询侧 `query_tokens` 的归一逐字对齐；不含行界的查询维持原有
/// 单行路径，行为零变化。
pub fn find_all(text: &str, query: &str, case_sensitive: bool) -> Vec<MatchPos> {
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    let q: Vec<char> = query.chars().collect();
    if query_is_multiline(q.iter().copied()) {
        scan_multiline_str(text, &q, case_sensitive, &mut out, usize::MAX);
        return out;
    }
    // O-11：查询备好一次，逐行只碰字节（旧版此处是跨行复用的 Vec<char>）
    let lq = LiteralQuery::new(query, case_sensitive);
    for_each_line(text, |line_idx, line| {
        scan_line(line, &lq, line_idx, &mut out, usize::MAX);
    });
    out
}

/// 字面查找的**封顶**版：取满 `limit` 个命中即刻早退（O-13）。
///
/// 结果恒等于 `find_all(text, query, case_sensitive)` 的前 `limit` 个——
/// 旧做法「全收进 Vec 再 truncate」在 64MB 文件搜 `the` 要先收约 100 万
/// 个 `MatchPos`（24B/个）再丢弃，且剩余文本继续白扫。
///
/// 跨行查询同样走封顶：`MultiLineScanner` 到点后不再吃 token（此前那条
/// 分支是全量物化再 `truncate`，「取满即收工」的承诺对含换行的查询不成立）。
/// 结果仍与 `find_all(..).take(limit)` 相等。`limit == 0` 直接空表。
pub(crate) fn find_all_limited(
    text: &str,
    query: &str,
    case_sensitive: bool,
    limit: usize,
) -> Vec<MatchPos> {
    let mut out = Vec::new();
    if query.is_empty() || limit == 0 {
        return out;
    }
    let q: Vec<char> = query.chars().collect();
    if query_is_multiline(q.iter().copied()) {
        scan_multiline_str(text, &q, case_sensitive, &mut out, limit);
        return out;
    }
    let lq = LiteralQuery::new(query, case_sensitive);
    let _ = for_each_line_until(text, |line_idx, line| {
        scan_line(line, &lq, line_idx, &mut out, limit);
        if out.len() >= limit {
            std::ops::ControlFlow::Break(())
        } else {
            std::ops::ControlFlow::Continue(())
        }
    });
    out
}

// 测试仪表（L-19）：封顶档一共结算了多少行。
// 判据要的是「取满即收工、剩余正文不扫」——只看返回条数分不清
// "提前停了"和"扫完全程再截断"，这两者的内存一样但 CPU 差一个文档长度。
#[cfg(test)]
thread_local! {
    static DOC_SCAN_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_doc_scan_lines() -> usize {
    DOC_SCAN_LINES.with(|s| s.replace(0))
}

/// 在 [`Document`]（rope）上直接查找，语义与 [`find_all`] 完全一致（P10）。
///
/// 与 `find_all(&doc.to_text(), ..)` 相比省掉整份全文 String：
/// 按存储块零拷贝迭代、手工按行界全集分段，峰值内存只多一个「当前行」
/// 缓冲（复用分配，长度 = 最长行）。行界口径与 ropey 一致（含孤立
/// `\r` 等），与编辑器行号同源；`\r\n` 跨块悬置裁决保证逐字节等价。
pub fn find_all_document(doc: &Document, query: &str, case_sensitive: bool) -> Vec<MatchPos> {
    find_all_document_limited(doc, query, case_sensitive, usize::MAX)
}

/// [`find_all_document`] 的**封顶档**（L-19）：收集到 `limit` 条就收工，
/// 不再把剩余正文扫完。
///
/// 为什么要它：文档查找链此前**没有任何命中数上限**，`\d+` 打在 49MB 日志上
/// 实测产 **630 万**条 ⇒ 单份 `Vec<MatchPos>` 151 MB（`MatchPos`＝3×usize＝24 B），
/// 而查找框里连打 5 个字符就是 5 次到货。app 层按「探测式」用它：
/// `limit = 上限 + 1`，回长度超过上限即证明"还有更多"（见 app 的
/// `FIND_HITS_CAP`），这样封顶是**数出来的**而不是猜的。
///
/// 语义与 [`find_all_document`] 逐格相同，只是可能提前收尾：字面档按行流式
/// 扫到第 `limit` 条即返回；跨行查询共用 `MultiLineScanner` 的封顶（到点后
/// 不再吃 token），不再全量物化后 `truncate`。
pub fn find_all_document_limited(
    doc: &Document,
    query: &str,
    case_sensitive: bool,
    limit: usize,
) -> Vec<MatchPos> {
    let mut out = Vec::new();
    if query.is_empty() || limit == 0 {
        return out;
    }
    let q: Vec<char> = query.chars().collect();

    // P26：跨行查询与 find_all 共用同一个扫描器（对拍不发散的结构保证），
    // rope 按存储块流式喂入，窗口缓冲 O(查询长度)
    if query_is_multiline(q.iter().copied()) {
        scan_multiline_chunks(doc, &q, case_sensitive, &mut out, limit);
        return out;
    }

    let mut line = String::new();
    let mut line_idx = 0usize;
    let lq = LiteralQuery::new(query, case_sensitive); // O-11：备好一次
                                                       // 上块以 \r 结尾：下块若以 \n 开头则并入同一 CRLF 单元（不另起一行）
    let mut pending_cr = false;
    for chunk in doc.chunks() {
        let mut rest = chunk;
        if pending_cr {
            pending_cr = false;
            if let Some(stripped) = rest.strip_prefix('\n') {
                rest = stripped; // \r\n 跨块：\n 已随上块的 \r 一并结算
            }
        }
        // 块边界可能落在任意位置：行界前的残段累积进当前行缓冲，
        // 遇到完整行界才结算一行——保证与全文单遍切分逐字节等价
        while let Some((pos, blen)) = next_line_break(rest) {
            // 只数主路（LF/CRLF 都走这里；以 `\r` 结尾的块是少数派分支）
            #[cfg(test)]
            DOC_SCAN_LINES.with(|s| s.set(s.get() + 1));
            line.push_str(&rest[..pos]);
            scan_line(&line, &lq, line_idx, &mut out, limit);
            if out.len() >= limit {
                return out; // L-19：取满即收工，剩余正文不扫
            }
            line.clear();
            line_idx += 1;
            rest = &rest[pos + blen..];
        }
        if rest.ends_with('\r') {
            // 悬置 \r 必是行界（孤立或 CRLF 均然）：行内容到此结算，
            // 是否吞掉下块开头的 \n 交 pending_cr 裁决
            line.push_str(&rest[..rest.len() - '\r'.len_utf8()]);
            scan_line(&line, &lq, line_idx, &mut out, limit);
            if out.len() >= limit {
                return out;
            }
            line.clear();
            line_idx += 1;
            pending_cr = true;
        } else {
            line.push_str(rest);
        }
    }
    scan_line(&line, &lq, line_idx, &mut out, limit);
    out
}

/// 整词边界判定的**唯一实现**（[`filter_whole_word`] 与其 `&str` 孪生
/// [`crate::find_in_files::filter_whole_word_text`] 共用，O-12 起结构上
/// 不可能再漂移）：命中起点前一字符与终点后一字符均非词字符才保留。
///
/// 三条边界口径由本函数钉住，两侧传入的 `content` 必须是**行内容字符**：
/// * `hit.col == 0` → 行首即边界；
/// * `end == content.len()` → 行尾即边界；
/// * `end > content.len()` → 跨行命中（`len_chars` 含行界单元，行内边界
///   语义不成立），一律保留。
pub(crate) fn whole_word_bounds_ok(content: &[char], hit: MatchPos) -> bool {
    let end = hit.col + hit.len_chars;
    if end > content.len() {
        return true; // 跨行命中：保留
    }
    let before_ok = hit.col == 0 || !is_word_char(content[hit.col - 1]);
    let after_ok = end == content.len() || !is_word_char(content[end]);
    before_ok && after_ok
}

#[cfg(test)]
thread_local! {
    /// 测试钩子（O-12 成本形状契约）：[`filter_whole_word`] **物化行内容缓冲的
    /// 次数**。耗时断言在本仓库不被接受（忙机器上既可能假绿也可能假红），而
    /// 「同一行只物化一次」本质是**次数**命题，与机器性能无关。
    /// 生产构建整字段不参与编译（与 app 层 `EditorCore::line_text_calls` 同形状）。
    static WHOLE_WORD_LINE_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 物化第 `line` 行的「行内容字符」到 `buf`（行尾换行单元按全集截断）。
///
/// 零拷贝读法：`line_to_char` + `chars_from` 走 rope 叶片迭代，
/// `take(line_len_chars)` 把范围钉回本行——不产生整行 `String`。
/// 截断用**行界全集**（R-22）：此前只截 `\n`/`\r`，VT/FF/NEL/LS/PS 会留在
/// content 里，于是「查询以行界结尾」的跨行命中在 exotic 收尾行上
/// `end == content.len()`，`whole_word_bounds_ok` 的跨行判定失手（把它当
/// 行内命中，前一个字符是词字符就丢掉）；`&str` 孪生的 content 本来就不含
/// 行界（`for_each_line` 切过），两边形不成同一结论。现在两边都不含行界，
/// `end > content.len()` 就是唯一的跨行判据。
fn fill_line_chars(doc: &Document, line: usize, buf: &mut Vec<char>) {
    buf.clear();
    buf.extend(
        doc.chars_from(doc.line_to_char(line))
            .take(doc.line_len_chars(line))
            .take_while(|&c| !is_line_break(c)),
    );
    #[cfg(test)]
    WHOLE_WORD_LINE_BUILDS.with(|c| c.set(c.get() + 1));
}

/// 整词过滤：只保留命中起点前一字符与终点后一字符**均非词字符**的
/// 命中（行首/文档首与行尾/文档尾视为边界）。
///
/// 跨行命中的 `len_chars` 含行界单元，行内边界语义不成立，一律保留；
/// 正则模式不适用整词（边界语义由正则自身表达），调用方自行判定。
///
/// **成本口径（O-12）**：行内容缓冲**只在行号变化时物化一次**（缓冲复用），
/// 故成本是 O(命中所在行数 × 行长) 而非旧的 O(命中数 × 行长)——旧实现每个
/// 命中都 `line_str().chars().collect::<Vec<char>>()` 把整行物化两遍，
/// 20MB 单行里搜 `name` 即上万次整行拷贝。命中不要求有序：行号一变就重建，
/// 乱序输入结果与有序输入同口径（只是退化回逐命中成本）。
pub fn filter_whole_word(doc: &Document, hits: Vec<MatchPos>) -> Vec<MatchPos> {
    let mut out = Vec::with_capacity(hits.len());
    let mut cur_line = usize::MAX;
    let mut content: Vec<char> = Vec::new();
    for hit in hits {
        if hit.line != cur_line {
            cur_line = hit.line;
            fill_line_chars(doc, hit.line, &mut content);
        }
        if whole_word_bounds_ok(&content, hit) {
            out.push(hit);
        }
    }
    out
}

/// 字面查询的预处理产物（O-11）：一次备好，逐行复用。
///
/// 两套备料对应两条扫描路（[`LiteralQuery::byte_scan_ok`] 裁决走哪条）：
/// * `folded`＝**按 ASCII 折过**的查询字节，喂 [`find_next`] 的字节窗口扫描；
/// * `keys`＝查询各字符的比较键（[`crate::case_fold::compare_key`]），喂 [`next_char_match`] 的字符窗口扫描。
///
/// `chars` 是查询字符数＝命中的 `len_chars`（单行命中无换行跨越，显示跨度就等于它；
/// 简单折叠是 1:1 映射 ⇒ 命中窗口的字符数恒等于它，异体字命中也一样）。
struct LiteralQuery {
    /// 折叠后的查询字节（大小写敏感时即原始字节）
    folded: Vec<u8>,
    /// 查询各字符的折叠代表（Unicode 简单折叠）
    keys: Vec<char>,
    /// 查询字符数
    chars: usize,
    /// 大小写口径（透传给 [`find_next`] 的首字节过滤与逐字节比较）
    case_sensitive: bool,
    /// 查询本身是否纯 ASCII——不敏感时它决定字节快路径还能不能用
    ascii_query: bool,
}

impl LiteralQuery {
    fn new(query: &str, case_sensitive: bool) -> Self {
        Self {
            folded: query
                .as_bytes()
                .iter()
                .map(|&b| fold_byte(b, case_sensitive))
                .collect(),
            keys: query
                .chars()
                .map(|c| compare_key(c, case_sensitive))
                .collect(),
            chars: query.chars().count(),
            case_sensitive,
            ascii_query: query.is_ascii(),
        }
    }

    /// 这段正文能不能走**字节**窗口扫描（不敏感时字节折叠＝XOR 0x20，只对 ASCII 成立）。
    ///
    /// 敏感时永远能——折叠是恒等映射，字节比较就是逐字节相等。
    /// 不敏感时要求**两侧都纯 ASCII**：
    /// ①查询含非 ASCII ⇒ 它的折叠类里可能有 ASCII 成员（U+017F LONG S 与 's' 同类），
    ///   而字节比较只会拿那 2 个 UTF-8 字节去等；
    /// ②正文含非 ASCII ⇒ 那种异体字符就落在正文里，同一个理由漏掉。
    /// ASCII∩ASCII 那一档，"逐字节 XOR 0x20 相等"与"Unicode 折叠同类"**逐对等价**
    /// （128×128 穷举钉住，见 `case_fold_eq_on_ascii_matches_unicode_folding`），
    /// 加上 UTF-8 自同步性保证命中起点必落在字符边界 ⇒ 快路径不是"近似"而是同一个集合。
    fn byte_scan_ok(&self, hay: &str) -> bool {
        self.case_sensitive || (self.ascii_query && hay.is_ascii())
    }

    /// 流式替换跨块时要留多少尾字节才装得下"可能的半个命中"。
    ///
    /// 敏感／字节档＝查询字节数；不敏感的字符档＝命中窗口最长按每字符 4 字节算
    /// （查询 `"K"` 可以命中 3 字节的 U+212A ⇒ 按 `folded.len()` 留会把跨块命中切碎）。
    /// 多留无害（carry 只是晚一点冲刷），少留才会漏命中。
    fn tail_reserve(&self) -> usize {
        if self.case_sensitive {
            self.folded.len()
        } else {
            4 * self.chars
        }
    }

    /// 给一段正文**一次**定档（判据本身要过一遍正文，别在每个命中上重问，见 [`ScanArm`]）。
    fn arm_for(&self, hay: &str) -> ScanArm {
        #[cfg(test)]
        ARM_DECISIONS.with(|c| c.set(c.get() + 1));
        if self.byte_scan_ok(hay) {
            ScanArm::Byte
        } else {
            ScanArm::Char
        }
    }
}

/// 这一段正文这次扫描走哪条档（[`LiteralQuery::byte_scan_ok`] 的两种答案）。
///
/// **一次定档、整段复用**：分派判据本身要过一遍正文（`is_ascii`），若每个命中都重问
/// 一次，整篇替换就退化成 O(正文 × 命中数)——第 306 轮 `search_fold_bench` 的
/// `replace_all ascii` 那一格就是这么卡住的（15 MB 正文 × 20 万命中）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanArm {
    /// 字节窗口扫描（ASCII 正文／大小写敏感）
    Byte,
    /// 逐字符比较折叠代表（正文或查询含非 ASCII）
    Char,
}

/// 在 `hay[from..]` 中找下一个折叠命中窗口，返回**字节区间** `[起, 止)`。
///
/// 两条扫描路共用这一个入口 ⇒ 结构上不可能出现"查找用一套折叠、替换用另一套"
/// （M8/M9 那一族分叉的形状就是这么关掉的）。走哪条由调用方按段一次定档（[`ScanArm`]）。
fn next_match_in(
    arm: ScanArm,
    hay: &str,
    lq: &LiteralQuery,
    from: usize,
) -> Option<(usize, usize)> {
    match arm {
        ScanArm::Byte => {
            #[cfg(test)]
            BYTE_ARM_SCANS.with(|c| c.set(c.get() + 1));
            find_next(hay.as_bytes(), &lq.folded, lq.case_sensitive, from)
                .map(|i| (i, i + lq.folded.len()))
        }
        ScanArm::Char => {
            #[cfg(test)]
            CHAR_ARM_SCANS.with(|c| c.set(c.get() + 1));
            next_char_match(hay, lq, from)
        }
    }
}

// 测试仪表（M10b）：两条扫描档各被调用了几次。
// 统一折叠之后，"字节快路径没被顺手关掉"必须**数出来**——把分派恒写成字符档也能让
// 全套命中用例一字不差地全绿（只是每次查找都退化成逐字符），那条收益点就无声消失了。
#[cfg(test)]
thread_local! {
    static BYTE_ARM_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CHAR_ARM_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 取走并清零两个档的计数（测试仪表）。
#[cfg(test)]
pub(crate) fn take_arm_scans() -> (usize, usize) {
    (
        BYTE_ARM_SCANS.with(|c| c.replace(0)),
        CHAR_ARM_SCANS.with(|c| c.replace(0)),
    )
}

// 测试仪表（M10b 成本形状契约，同 O-12 的 WHOLE_WORD_LINE_BUILDS 那一族）：
// 定档发生了多少次。判据本身要过一遍正文，所以"每段一次"与"每命中一次"是
// O(正文) 与 O(正文 × 命中数) 的差别——命中用例对这两种全绿，只能数出来。
#[cfg(test)]
thread_local! {
    static ARM_DECISIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_arm_decisions() -> usize {
    ARM_DECISIONS.with(|c| c.replace(0))
}

/// 字符窗口扫描：按**字节偏移**推进，比较两侧字符的比较键
/// （[`crate::case_fold::compare_key`]）。
///
/// 折叠判据换成 Unicode 那一侧之后，字节窗口不再够用（UTF-8 上不存在"逐字节的折叠"
/// 运算），这条就是 O-11 之前那个形状，只在字节档不成立的正文／查询上走。
/// 三点成本纪律——第 306 轮第一版用 `char_indices()` 从头走一遍再丢前缀，密集命中下
/// 退化成 O(正文 × 命中数)，40 MB 整篇替换直接跑不动（`search_fold_bench` 当场量到的）：
/// * 起点**夹到字符边界**后从那里开始，不从头重走；
/// * 首字符不等就前进一个字符，不起窗口比对；
/// * 零分配（不养滑动窗口缓冲：命中要连续比下去，失配就整窗作废重来）。
///
/// `from` 允许落在字符中间（调用方按字节前进 1 以保留重叠命中语义）：非边界的起点夹到
/// 下一个边界 ⇒ 命中集合不变，因为命中本来就只能从字符边界起。
fn next_char_match(hay: &str, lq: &LiteralQuery, from: usize) -> Option<(usize, usize)> {
    let keys = &lq.keys;
    let mut base = from;
    while base < hay.len() && !hay.is_char_boundary(base) {
        base += 1;
    }
    while base < hay.len() {
        let first = hay[base..].chars().next()?;
        if compare_key(first, lq.case_sensitive) != keys[0] {
            base += first.len_utf8();
            continue;
        }
        let mut end = base + first.len_utf8();
        let mut matched = true;
        for &k in &keys[1..] {
            if end >= hay.len() {
                return None; // 正文不够长：这个位置往后的窗口更补不满
            }
            let c = hay[end..].chars().next()?;
            if compare_key(c, lq.case_sensitive) != k {
                matched = false;
                break;
            }
            end += c.len_utf8();
        }
        if matched {
            return Some((base, end));
        }
        base += first.len_utf8();
    }
    None
}

/// 单行字面扫描：滑动窗口找命中，只在真正命中时才折算字符列号。
///
/// 正确性依据见 [`LiteralQuery::byte_scan_ok`] 与 [`next_char_match`]：字节档与字符档
/// 给出同一个命中集合。字符列号靠**游标推进**：命中按字节序递增，每次只把
/// 「上次结算点到本次命中点」的缺口折成字符数（非续字节计数），
/// 故一行的折算总量 = 该行字节数，与命中数无关。
///
/// 命中后起点前进 **1 字节**而非查询长度：保留重叠命中语义（旧实现的
/// `for start in 0..=(len-q.len())` 天然重叠，`"aaa"` 搜 `"aa"` 得两处）。
///
/// `limit` 是 `out` 的**容量上限**（O-13）：写满即返回，故 `out` 长度恒
/// 不超过 limit（不是「先写满再截断」）。不限的调用方传 `usize::MAX`。
fn scan_line(
    line: &str,
    lq: &LiteralQuery,
    line_idx: usize,
    out: &mut Vec<MatchPos>,
    limit: usize,
) {
    let hay = line.as_bytes();
    let arm = lq.arm_for(line);
    let mut from = 0usize;
    let mut settled = 0usize; // 已折进 col 的字节前缀
    let mut col = 0usize;
    while let Some((i, _)) = next_match_in(arm, line, lq, from) {
        for &b in &hay[settled..i] {
            // 续字节 (10xx_xxxx) 不起始新字符 ⇒ 非续字节数即字符数
            col += (b & 0xC0 != 0x80) as usize;
        }
        settled = i;
        if out.len() >= limit {
            return;
        }
        out.push(MatchPos {
            line: line_idx,
            col,
            len_chars: lq.chars,
        });
        from = i + 1;
    }
}

// ---------- P26：跨行查询的归一化扫描 ----------

/// 文本流归一后的扫描 token：普通字符，或一个换行单元。
///
/// 文本侧 `\r\n`、孤立 `\r`、`\n` 三种行尾一律折叠成 [`ScanToken::Newline`]
/// （与 ropey/编辑器的行界口径一致）；查询侧按 [`query_tokens`] 走**同一套**
/// 归一（`\r\n` 并成一个单元、孤立 `\r` 与 `\n` 各算一个），故含换行的查询
/// 能命中任何形态的文本换行。
///
/// 除 `\r`/`\n` 之外的单字符行界（VT/FF/NEL/LS/PS）在查询侧仍按普通字符
/// 处理（＝匹配不到任何 token），所以含这类字符的查询在查找侧结构性 0 命中。
/// 替换侧也遵守同一结论：先由 [`query_has_exotic_line_break`] 判成 no-op；
/// 正常换行查询的替换则使用同一份 token 扫描器，不再另按原始字节解释。
#[derive(Clone, Copy, PartialEq, Debug)]
enum ScanToken {
    Char(char),
    Newline,
}

/// 查询串 -> token 序列：与文本侧 `MultiLineScanner::push_str` **同一套**
/// 行界归一口径（P257）。
///
/// 必须**成对判** `\r\n`：若拆成两个 Newline token，查询 `"a\r\nb"` 就只能
/// 匹配「a + 两个换行 + b」（空行），与文本侧把 CRLF 计成一个单元的 token
/// 不等。孤立 `\r` 与 `\n` 各算一个单元，与文本侧逐字对齐。
fn query_tokens(q: &[char]) -> Vec<ScanToken> {
    let mut out = Vec::with_capacity(q.len());
    let mut i = 0usize;
    while i < q.len() {
        match q[i] {
            '\n' => {
                out.push(ScanToken::Newline);
                i += 1;
            }
            '\r' => {
                out.push(ScanToken::Newline);
                // 查询里的 \r\n 是一个逻辑换行：整体消费（与 normalize 同口径）
                i += if q.get(i + 1) == Some(&'\n') { 2 } else { 1 };
            }
            c => {
                out.push(ScanToken::Char(c));
                i += 1;
            }
        }
    }
    out
}

/// 该查询是否需要走跨行滑动窗口内核——**全仓唯一判据**（`find_all`、
/// `find_all_limited`、`find_all_document`、`replace_all_word` 的「跨行命中一律
/// 保留」与测试侧 oracle 共用，防止五份副本各自漂移）。
///
/// 判据不能只认 `\n`：字面 `\r` 在文本侧同样是换行单元，查询 `"a\rb"` 应能
/// 跨任意换行命中。字面替换的各入口也共用这一问：普通档与整词档对多行查询
/// 直接走上方的 token 跨度内核；查询自身含异体行界时则在更早处由
/// [`query_has_exotic_line_break`] 统一 no-op（查找侧对同查询也是 0 命中）。
fn query_is_multiline(mut q: impl Iterator<Item = char>) -> bool {
    q.any(|c| c == '\n' || c == '\r')
}

/// token 判等：普通字符走 [`case_fold_eq`]（Unicode 简单折叠，全仓唯一判据）；
/// 换行单元只与换行单元相等。
///
/// 这里不存在「字面 `\r` 恒失配」：`query_tokens` 把查询里的 `\r` / `\n` / `\r\n`
/// 归一成 `Newline` 单元，与文本侧同一套。真正恒不相等的是查询侧的异体行界
/// （按 `Char`）与文本侧（折成 `Newline`）——所以含这类字符的查询匹配不到，
/// 替换入口也必须先守 [`query_has_exotic_line_break`]。
fn token_matches(qt: ScanToken, tt: ScanToken, case_sensitive: bool) -> bool {
    match (qt, tt) {
        (ScanToken::Char(a), ScanToken::Char(b)) => case_fold_eq(a, b, case_sensitive),
        (ScanToken::Newline, ScanToken::Newline) => true,
        _ => false,
    }
}

/// 窗口槽位：token + 产生它时的 (line, col) 显示坐标。
///
/// 坐标推进规则与编辑器一致：普通字符列 +1；换行单元本身记在当前
/// 行末列，随后行号 +1、列归零。孤立 `\r` 也算行界（ropey 默认
/// `unicode_lines` 特性行界含 `\r`，编辑器行号同源），跨行命中在
/// 此类文档上的 (line, col) 同样可被 `select_span` 正确还原。
struct WindowSlot {
    token: ScanToken,
    line: usize,
    col: usize,
    /// 产生这个 token 的原文半开字节区间 `[start_byte, end_byte)`。
    /// 查找只读坐标；替换内核靠它把命中原样切回原文字节（含 CRLF / 异体行界）。
    start_byte: usize,
    end_byte: usize,
}

/// 跨行滑动窗口扫描器——[`find_all`] 与 [`find_all_document`] 共用，
/// 结构上保证两条路径逐字节对拍不发散。
///
/// * 文本按任意片段推送（`push_str` / `finish`），块边界可以落在
///   包括 `\r\n` 中间在内的任意位置：`\r` 悬置到下一片段裁决；
/// * 窗口缓冲 O(查询长度)，峰值内存与文档大小无关；
/// * 行列坐标随推送增量维护，无需回看已消费文本；
/// * 命中判定沿用单行路径的两条契约：仅 ASCII 折叠、重叠窗口逐一
///   上报（每个可能补全命中的 token 都触发一次完整比较）。
struct MultiLineScanner {
    q: Vec<ScanToken>,
    case_sensitive: bool,
    buf: std::collections::VecDeque<WindowSlot>,
    cur_line: usize,
    cur_col: usize,
    /// 上一推送片段以 `\r` 结尾且尚未裁决是否 CRLF
    pending_cr: bool,
    /// 已推送片段的累计字节数；`pending_cr` 对应 `byte_pos - 1`。
    byte_pos: usize,
    /// 命中数上限（`usize::MAX` = 不收工）；到点后不再吃 token
    limit: usize,
    done: bool,
    /// 替换内核开启：每个命中另存一份原文半开字节跨度，供非重叠贪心改写。
    /// 查找路径为 `None`，不额外分配这一列。
    match_spans: Option<Vec<(usize, usize)>>,
}

impl MultiLineScanner {
    fn new(q: &[char], case_sensitive: bool, limit: usize) -> Self {
        Self {
            q: query_tokens(q),
            case_sensitive,
            buf: std::collections::VecDeque::with_capacity(q.len().min(4096)),
            cur_line: 0,
            cur_col: 0,
            pending_cr: false,
            byte_pos: 0,
            limit,
            done: false,
            match_spans: None,
        }
    }

    /// 供字面替换使用的扫描器：命中时记录原文半开字节区间。
    fn new_for_replacement(q: &[char], case_sensitive: bool) -> Self {
        let mut scanner = Self::new(q, case_sensitive, usize::MAX);
        scanner.match_spans = Some(Vec::new());
        scanner
    }

    /// 推送一段任意长度的文本片段。
    ///
    /// 结构与 [`crate::document::EolCounter`] 同构：peekable 单遍扫描，
    /// `\r` 在片段末尾时悬置到下一片段裁决，孤立 `\r` 当场定案为换行。
    fn push_str(&mut self, text: &str, out: &mut Vec<MatchPos>) {
        if self.done {
            return;
        }
        let base = self.byte_pos;
        let mut chars = text.char_indices().peekable();
        // 先裁决上一片段悬置的 `\r`（片段边界切在 `\r\n` 中间的情况）
        if self.pending_cr {
            match chars.peek().copied() {
                Some((_, '\n')) => {
                    chars.next();
                    self.pending_cr = false;
                    self.push_token(ScanToken::Newline, base.saturating_sub(1), base + 1, out);
                }
                Some(_) => {
                    // 孤立 `\r` 定案；当前字符留给下方常规循环处理
                    self.pending_cr = false;
                    self.push_token(ScanToken::Newline, base.saturating_sub(1), base, out);
                }
                None => return, // 空片段：继续悬置
            }
        }
        if self.done {
            self.byte_pos = base + text.len();
            return;
        }
        while let Some((i, c)) = chars.next() {
            if self.done {
                break;
            }
            let start = base + i;
            match c {
                '\r' => match chars.peek().copied() {
                    Some((_, '\n')) => {
                        chars.next();
                        self.push_token(ScanToken::Newline, start, start + 2, out);
                    }
                    Some(_) => self.push_token(ScanToken::Newline, start, start + 1, out), // 孤立 `\r`
                    None => self.pending_cr = true, // 片段末尾：悬置待下片段裁决
                },
                // 行界全集（除 `\r\n` 外的单字符行界，`\r` 已由上面那支裁决）：
                // 与编辑器行号同源，判据只有 [`is_line_break`] 这一份
                c if is_line_break(c) => {
                    self.push_token(ScanToken::Newline, start, start + c.len_utf8(), out)
                }
                other => {
                    self.push_token(ScanToken::Char(other), start, start + other.len_utf8(), out)
                }
            }
        }
        self.byte_pos = base + text.len();
    }

    /// 文本推送完毕：悬置的 `\r` 以孤立换行定案并做最后一次窗口检查。
    fn finish(&mut self, out: &mut Vec<MatchPos>) {
        if self.done {
            return;
        }
        if self.pending_cr {
            self.pending_cr = false;
            let end = self.byte_pos;
            self.push_token(ScanToken::Newline, end.saturating_sub(1), end, out);
        }
    }

    /// 吞入一个 token：维护坐标与 O(查询长度) 窗口，必要时上报命中。
    ///
    /// 命中跨度 = 窗口内 token 数——正是「选区显示跨度」口径：
    /// 普通字符计 1、每次跨行计 1（`\r\n` 整体计 1）。
    fn push_token(
        &mut self,
        token: ScanToken,
        start_byte: usize,
        end_byte: usize,
        out: &mut Vec<MatchPos>,
    ) {
        #[cfg(test)]
        MULTILINE_TOKENS.with(|c| c.set(c.get() + 1));
        let qlen = self.q.len();
        // 尾 token 快速过滤：新进 token 必须等于查询尾 token 才可能补全命中
        let may_complete = token_matches(self.q[qlen - 1], token, self.case_sensitive);

        let slot = WindowSlot {
            token,
            line: self.cur_line,
            col: self.cur_col,
            start_byte,
            end_byte,
        };
        if slot.token == ScanToken::Newline {
            self.cur_line += 1;
            self.cur_col = 0;
        } else {
            self.cur_col += 1;
        }

        if self.buf.len() == qlen {
            self.buf.pop_front();
        }
        self.buf.push_back(slot);

        if may_complete && self.buf.len() == qlen && self.window_matches() {
            let front_line = self.buf[0].line;
            let front_col = self.buf[0].col;
            let hit_start = self.buf[0].start_byte;
            let hit_end = self.buf[self.buf.len() - 1].end_byte;
            out.push(MatchPos {
                line: front_line,
                col: front_col,
                len_chars: qlen,
            });
            if let Some(spans) = self.match_spans.as_mut() {
                spans.push((hit_start, hit_end));
            }
            if out.len() >= self.limit {
                self.done = true;
            }
        }
    }
    fn window_matches(&self) -> bool {
        self.buf
            .iter()
            .zip(self.q.iter())
            .all(|(slot, &qt)| token_matches(qt, slot.token, self.case_sensitive))
    }
}

/// [`find_all`] 的跨行入口：&str 一次喂入。
fn scan_multiline_str(
    text: &str,
    q: &[char],
    case_sensitive: bool,
    out: &mut Vec<MatchPos>,
    limit: usize,
) {
    let mut scanner = MultiLineScanner::new(q, case_sensitive, limit);
    scanner.push_str(text, out);
    scanner.finish(out);
}

#[cfg(test)]
thread_local! {
    /// 测试钩子：跨行扫描实际吃进的 token 数。封顶档的判据是「取满即收工」，
    /// 只看返回条数分不清"提前停了"和"扫完全程再截断"（两者内存差一个文档长度）。
    static MULTILINE_TOKENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_multiline_tokens() -> usize {
    MULTILINE_TOKENS.with(|c| c.replace(0))
}

/// [`find_all_document`] 的跨行入口：rope 存储块零拷贝流式喂入。
fn scan_multiline_chunks(
    doc: &Document,
    q: &[char],
    case_sensitive: bool,
    out: &mut Vec<MatchPos>,
    limit: usize,
) {
    let mut scanner = MultiLineScanner::new(q, case_sensitive, limit);
    for chunk in doc.chunks() {
        if scanner.done {
            break;
        }
        scanner.push_str(chunk, out);
    }
    scanner.finish(out);
}

/// 查询里是否含非 `\r`/`\n` 的行界字符。
///
/// 文本侧这些字符被折成 `Newline`，而查询侧按 [`query_tokens`] 只把 `\r`/`\n`
/// 当换行——于是查询本身含这种字符时，显示侧结构性 0 命中。替换必须沿用
/// 同一判据提前 no-op，否则 `replace_all*` 的原始字节窗口会把它当成普通字面量
/// 替换掉（「面板无匹配，文档却被改了」）。
fn query_has_exotic_line_break(q: &[char]) -> bool {
    q.iter()
        .any(|&c| is_line_break(c) && c != '\r' && c != '\n')
}

/// 用与 [`find_all`] 相同的 token 窗口扫描查询，只收集原文半开字节跨度。
///
/// 行界按文本实际形态保留（CRLF / 孤立 CR / 异体行界都能被查询里的一个换行
/// 单元命中）；重叠窗口由贪心替换阶段过滤。
fn multiline_match_spans(text: &str, q: &[char], case_sensitive: bool) -> Vec<(usize, usize)> {
    let mut scanner = MultiLineScanner::new_for_replacement(q, case_sensitive);
    let mut matches = Vec::new();
    scanner.push_str(text, &mut matches);
    scanner.finish(&mut matches);
    scanner.match_spans.unwrap_or_default()
}

/// 把扫描器报出的命中跨度按**非重叠贪心**写进结果串。
///
/// 与旧字面替换的最左优先口径一致：前一处替换消费到 `end`，下一个 `start`
/// 落在 `pos` 之前的重叠命中跳过；原文里没被命中的部分（包括 CRLF 与异体
/// 行界）逐字节原样保留。
fn replace_spans(
    text: &str,
    spans: &[(usize, usize)],
    replacement: &str,
    cap_hint: usize,
) -> (String, usize) {
    let mut out = String::with_capacity(cap_hint);
    let mut pos = 0usize;
    let mut count = 0usize;
    for &(start, end) in spans {
        if start < pos {
            continue;
        }
        out.push_str(&text[pos..start]);
        out.push_str(replacement);
        pos = end;
        count += 1;
    }
    out.push_str(&text[pos..]);
    (out, count)
}

/// 「替换当前」的选区核验：选区是否**恰好等于**面板查询经查找内核认定的
/// 一处命中。
///
/// 不能只把两边按文档主导行尾归一后做字符串比较：查询里的 `\n` 可以命中
/// 文档中的异体行界（U+2028 等），选区取到的是原字符，归一后仍不相等；直接
/// 字符串比会让「替换当前」把这样的命中当成未选中而跳过。这里复用与
/// [`find_all`] 同源的 token 内核，要求命中的原文字节恰为整段。
pub fn literal_matches_whole_text(text: &str, query: &str, case_sensitive: bool) -> bool {
    if query.is_empty() {
        return false;
    }
    let q: Vec<char> = query.chars().collect();
    if query_has_exotic_line_break(&q) {
        return false;
    }
    if query_is_multiline(q.iter().copied()) {
        return multiline_match_spans(text, &q, case_sensitive)
            .iter()
            .any(|&(start, end)| start == 0 && end == text.len());
    }
    // 单行查询不跨任何行界，故待核验的选区也必须不含行界。
    if text.chars().any(is_line_break) {
        return false;
    }
    let mut a = text.chars();
    let mut b = query.chars();
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if case_fold_eq(x, y, case_sensitive) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// 光标 (line, col) 处（含该位置命中）之后的第一个匹配下标；
/// 没有更靠后的则回卷到第一个——对应编辑器「向下查找」的环绕语义。
pub fn next_from(matches: &[MatchPos], line: usize, col: usize) -> Option<usize> {
    matches
        .iter()
        .position(|m| m.line > line || (m.line == line && m.col >= col))
        .or(if matches.is_empty() { None } else { Some(0) })
}

/// 光标之前的最后一个匹配下标；没有则回卷到最后一个。
pub fn prev_from(matches: &[MatchPos], line: usize, col: usize) -> Option<usize> {
    matches
        .iter()
        .rposition(|m| m.line < line || (m.line == line && m.col < col))
        .or(if matches.is_empty() {
            None
        } else {
            Some(matches.len() - 1)
        })
}

/// 单字节大小写折叠（**只**对 ASCII 有效）＝字节快路径专用。
/// （≥0x80 的 UTF-8 字节原样保留。）
///
/// 它与 [`crate::case_fold::case_fold_eq`] 给出同一个集合**仅在 ASCII 上**：
/// 那条等价由 `case_fold_eq_on_ascii_matches_unicode_folding` 对 128×128 全对穷举钉住，
/// 而 [`LiteralQuery::byte_scan_ok`] 保证只有"查询与正文都是 ASCII"时才走到这里。
/// 换句话说：这不是折叠口径的第二份定义，是它在 ASCII 档上的等价形式。
#[inline]
fn fold_byte(b: u8, case_sensitive: bool) -> u8 {
    if case_sensitive {
        b
    } else {
        b.to_ascii_lowercase()
    }
}

/// 在 `hay[from..]` 中找第一个「折叠后等于 fq」的字节窗口，返回命中起点；
/// 没有完整窗口则返回 None。
///
/// 字节级匹配的正确性依据 UTF-8 自同步性：任何字符编码的首字节要么是
/// ASCII（<0x80）要么是前导字节（≥0xC0），续字节一律落在 0x80..0xC0——
/// 所以查询首字节只可能等值于某个字符边界上的字节，逐字节推进不会把
/// 多字节字符切进命中窗口。
fn find_next(hay: &[u8], fq: &[u8], case_sensitive: bool, from: usize) -> Option<usize> {
    let first = fq[0];
    let len = fq.len();
    let mut i = from;
    while i + len <= hay.len() {
        // 首字节快速过滤：绝大多数位置在此被跳过
        if fold_byte(hay[i], case_sensitive) != first {
            i += 1;
            continue;
        }
        if hay[i..i + len]
            .iter()
            .zip(fq)
            .all(|(&h, &q)| fold_byte(h, case_sensitive) == q)
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// 全部替换，返回 (新文本, 替换次数)。
///
/// P11 重写：扫描推进不经过全文 `Vec<char>`（每字符 4 字节，50MB 文档的替换峰值
/// 曾达原文 ×5），内存峰值降为「输入 + 输出」两份；ASCII 正文继续走字节窗口。
/// 折叠语义＝与查找同一个判据（`next_match_in` 一条入口 ⇒ 不可能出现「条上显示
/// N 处命中、按全部替换报 0 处」那种分叉）：最左优先、命中后整体跳过命中窗口
/// （不重叠）、空查询是 no-op。
pub fn replace_all(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> (String, usize) {
    if query.is_empty() {
        return (text.to_owned(), 0);
    }
    let q: Vec<char> = query.chars().collect();
    if query_has_exotic_line_break(&q) {
        return (text.to_owned(), 0);
    }
    if query_is_multiline(q.iter().copied()) {
        let spans = multiline_match_spans(text, &q, case_sensitive);
        return replace_spans(text, &spans, replacement, text.len());
    }
    let lq = LiteralQuery::new(query, case_sensitive);
    let mut out = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut pos = 0usize; // 已消费的原文边界 = 下一个搜索起点
    let arm = lq.arm_for(text);
    while let Some((hit, end)) = next_match_in(arm, text, &lq, pos) {
        out.push_str(&text[pos..hit]);
        out.push_str(replacement);
        pos = end;
        count += 1;
    }
    out.push_str(&text[pos..]);
    (out, count)
}

/// 整词全部替换：与 [`replace_all`] 同语义，但命中起点前一字符与终点
/// 后一字符**均非词字符**才替换（行首/文档首与行尾/文档尾视为边界）。
/// 仅字面查询适用；正则模式的整词由模式自身表达。
///
/// 与流式 [`replace_all_document`] 不同，本函数工作在全文 `&str` 上——
/// 边界判定需要窥视命中两侧字符，调用方负责文档规模上限（与正则
/// 替换同款防冻结口径）。
pub fn replace_all_word(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> (String, usize) {
    if query.is_empty() {
        return (text.to_owned(), 0);
    }
    let q: Vec<char> = query.chars().collect();
    if query_has_exotic_line_break(&q) {
        return (text.to_owned(), 0);
    }
    if query_is_multiline(q.iter().copied()) {
        let spans = multiline_match_spans(text, &q, case_sensitive);
        return replace_spans(text, &spans, replacement, text.len());
    }
    let lq = LiteralQuery::new(query, case_sensitive);
    // 多行查询已由同一个 token 内核按跨度直接替换（跨行命中一律不清边界，
    // 与显示侧口径一致）；走到这里的只有单行查询，按命中两侧字符判整词界。
    let mut out = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut pos = 0usize; // 已确认写出的原文边界
    let mut i = 0usize; // 下一个搜索起点
    let arm = lq.arm_for(text);
    while let Some((hit, end)) = next_match_in(arm, text, &lq, i) {
        // [`next_match_in`] 两条扫描路都只从字符边界起命中 ⇒ hit 与 end 恒为字符边界
        let before_ok = hit == 0 || !text[..hit].chars().next_back().is_some_and(is_word_char);
        let after_ok = !text[end..].chars().next().is_some_and(is_word_char);
        if before_ok && after_ok {
            out.push_str(&text[pos..hit]);
            out.push_str(replacement);
            pos = end;
            count += 1;
            i = pos;
        } else {
            // 边界失格：只前进一个字节继续扫，保持与 find_all 的
            // 非重叠命中序列可对拍
            i = hit + 1;
        }
    }
    out.push_str(&text[pos..]);
    (out, count)
}

/// 在 [`Document`]（rope）上直接全部替换（P11/P19 协同项）。
///
/// 与 `replace_all(&doc.to_text(), ..)` 相比省掉整份全文 String 拷贝：
/// 按存储块零拷贝迭代、流式写入输出串，峰值内存 ≈ 输出文本自身 +
/// 一个小于查询长度的跨块残段缓冲。匹配语义与 [`replace_all`] 完全
/// 一致；空查询返回 (全文, 0)，保持 no-op 约定。
///
/// 行尾归一（P26「替换当前」同口径下沉至此）：查询与替换文本里的换行
/// 一律先改写为文档主导行尾再匹配/写入——CRLF 文档上跨行查询 `a\nb`
/// 才找得到，替换文本里的 `\n` 也不会在结果里制造混合行尾。
pub fn replace_all_document(
    doc: &Document,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> (String, usize) {
    if query.is_empty() {
        let mut whole = String::with_capacity(doc.text_len_bytes());
        for chunk in doc.chunks() {
            whole.push_str(chunk);
        }
        return (whole, 0);
    }
    let eol = doc.line_ending();
    let replacement = eol.normalize(replacement);
    let q: Vec<char> = query.chars().collect();
    let cap_hint = if replacement.len() >= query.len() {
        doc.text_len_bytes()
    } else {
        0
    };
    if query_has_exotic_line_break(&q) {
        return (doc.to_text(), 0);
    }
    if query_is_multiline(q.iter().copied()) {
        // 含换行的查询：用与 `find_all` 同源的 token 窗口找出原文跨度，
        // 再替换**原文字节**。旧实现先把查询归一成文档主导行尾再按字节扫，
        // 于是查询里的换行能命中文本中的 U+2028/000B 等异体行界（显示侧 token
        // 相等）却在替换侧按字节不等而报 0 处；统一走同一份 token 判据。
        let text = doc.to_text();
        let spans = multiline_match_spans(&text, &q, case_sensitive);
        return replace_spans(&text, &spans, &replacement, cap_hint);
    }
    let lq = LiteralQuery::new(query, case_sensitive);
    // 输出容量提示（O-15b）：原状 `String::new()` 从 0 翻倍长到全文大小，
    // 50MB 即 20+ 次 realloc、等量 memcpy，峰值还多一倍。
    // ⚠️ 只在**替换不短于查询**时预容量——那时输出长度 ≥ 输入长度，按文档
    // 字节数预置恰好是下界；替换更短（尤其整篇删空）时输出可能远小于输入，
    // 照抄全文预容量会凭空多占一个全文大小的缓冲，比翻倍增长更糟 → 交给
    // String 自身的增长策略。`with_capacity(0)` 不分配，等价于 new()。
    let mut out = String::with_capacity(cap_hint);
    // 跨块残段：块边界可能落在任意位置，末尾不足一个查询长度的尾巴
    // 先攒着，与下一块拼接后再扫（复用分配，峰值 ≈ 存储块 + 查询长度）
    let mut carry = String::new();
    let mut count = 0usize;
    for chunk in doc.chunks() {
        carry.push_str(chunk);
        count += drain_matches(&mut carry, &mut out, &lq, &replacement, false);
    }
    count += drain_matches(&mut carry, &mut out, &lq, &replacement, true);
    (out, count)
}

/// 把 `carry` 里能确定的扫描结果冲进 `out`（流式替换的内核）。
///
/// * `final_pass=false`：块迭代进行中——末尾可能构成跨块命中的残段
///   保留在 `carry` 里等待后续数据（留多少由 [`LiteralQuery::tail_reserve`] 定，
///   折叠后的命中窗口可能比查询字节串更长：查询 `"K"` 能命中 3 字节的 U+212A）；
/// * `final_pass=true`：数据到齐，冲刷全部剩余内容并清空 `carry`。
///
/// 返回本次确认的替换次数。ropey 的块边界必落在字符边界上，但本函数
/// 的游标按字节推进，切分点需回退对齐到字符边界再分家。
fn drain_matches(
    carry: &mut String,
    out: &mut String,
    lq: &LiteralQuery,
    replacement: &str,
    final_pass: bool,
) -> usize {
    let mut count = 0usize;
    let mut consumed = 0usize; // carry 中已确认处理完的边界（恒为字符边界）
    let arm = lq.arm_for(carry); // 每块定一次档，不在每个命中上重过正文
    while let Some((hit, end)) = next_match_in(arm, carry, lq, consumed) {
        out.push_str(&carry[consumed..hit]);
        out.push_str(replacement);
        consumed = end;
        count += 1;
    }
    if final_pass {
        out.push_str(&carry[consumed..]);
        carry.clear();
        return count;
    }
    // 末尾可能构成跨块命中的残段留给下一轮；其余已确认无命中的原文直接冲走
    let tail = lq.tail_reserve().saturating_sub(1);
    let mut keep_from = consumed.max(carry.len().saturating_sub(tail));
    while keep_from > consumed && !carry.is_char_boundary(keep_from) {
        keep_from -= 1;
    }
    if keep_from > consumed {
        out.push_str(&carry[consumed..keep_from]);
    }
    // 就地丢弃已确认前缀（尾部 memmove，不重新分配）
    carry.replace_range(..keep_from, "");
    count
}

// ---------- P70 正则查找/替换 ----------

/// 编译正则（P70）：fancy-regex（回溯引擎，支持环视/反向引用等
/// 主流编辑器级能力；病态模式可能慢——app 侧有后台扫描+防抖兜底）。
/// 大小写不敏感经 `(?i)` 前缀注入。错误信息原样返回（含模式错误
/// 位置），调用方直接展示。
pub fn compile_regex(pattern: &str, case_sensitive: bool) -> Result<fancy_regex::Regex, String> {
    let wrapped = if case_sensitive {
        pattern.to_owned()
    } else {
        format!("(?i){pattern}")
    };
    fancy_regex::Regex::new(&wrapped).map_err(|e| e.to_string())
}

/// P70：正则查找——对全文单遍扫描（`text` 为 `doc.to_text()` 全文，
/// 调用方负责在后台线程产生）。命中跨度换算为
/// [`MatchPos`]（line/col/len_chars），行尾 `\r\n` 计 1 字符（与 P26
/// 选区跨度口径一致，跨行命中可直接喂 `select_span`）。
pub fn find_all_regex(
    text: &str,
    pattern: &str,
    case_sensitive: bool,
) -> Result<Vec<MatchPos>, String> {
    let re = compile_regex(pattern, case_sensitive)?;
    find_all_regex_compiled(text, &re)
}

/// P146：已编译正则的扫描半程（[`find_all_regex`] 拆分）——
/// FIF 对至多 2 万文件逐个匹配，正则曾每文件重新编译一次（O(文件数)
/// 次编译放大），现在编译一次跨文件复用。
pub fn find_all_regex_compiled(
    text: &str,
    re: &fancy_regex::Regex,
) -> Result<Vec<MatchPos>, String> {
    Ok(spans_to_matchpos(text, &regex_spans(text, re, usize::MAX)?))
}

/// [`find_all_regex_compiled`] 的**封顶档**：引擎取满 `limit` 条跨度即收工，
/// 剩余正文不再匹配，结果恒等于全量扫描的前 `limit` 条。
///
/// FIF 的单文件命中走这一档（[`crate::find_in_files::find_in_file_with`]）：
/// 旧写法「整表物化再 `truncate`」在 64 MB 文件上跑正则查 `.`，要先把
/// 6 300 万条跨度与同量 [`MatchPos`]（24 B/条）全收进内存，再丢掉尾部——
/// 面板只留 1 000 条，内存却按命中总数走。字面档的同一件事早在 O-13 就用
/// [`find_all`] 的封顶版封住了，这条链是那个口径漏掉的另一半。
pub fn find_all_regex_compiled_limited(
    text: &str,
    re: &fancy_regex::Regex,
    limit: usize,
) -> Result<Vec<MatchPos>, String> {
    Ok(spans_to_matchpos(text, &regex_spans(text, re, limit)?))
}

/// 正则跨度的**封顶内核**，三个入口共用这一份循环（S-4：孪生不各写一份）：
/// [`find_all_regex_compiled`]（&str 全量档）、[`find_all_regex_compiled_limited`]
/// （&str 封顶档）与 [`find_all_regex_document_limited`]（Document 封顶档）。
///
/// 用 `take(limit)` 而不是「循环体里判满再 break」：`break` 之前 for 已经把
/// 下一次 `next()` 调出去了，limit 之后那一条仍会驱动引擎走完回溯，还可能把
/// 它跑出的运行期错误递到 `map_err` 面前。取满即**不再向引擎要下一条**才叫早退。
fn regex_spans(
    text: &str,
    re: &fancy_regex::Regex,
    limit: usize,
) -> Result<Vec<(usize, usize)>, String> {
    let mut spans = Vec::new();
    for m in re.find_iter(text).take(limit) {
        let m = m.map_err(|e| e.to_string())?;
        spans.push((m.start(), m.end()));
        #[cfg(test)]
        REGEX_SPANS_PUSHED.with(|c| c.set(c.get() + 1));
    }
    Ok(spans)
}

// 测试仪表（L-20）：正则跨度内核一共物化了几条跨度。
// 返回条数与 capacity 都分不清「取满即停」与「扫完全程再截断」——后者结果
// 一字不差，只是内存按命中总数走；判据要的是那条被丢掉的本体。
#[cfg(test)]
thread_local! {
    static REGEX_SPANS_PUSHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 取走并清零 [`REGEX_SPANS_PUSHED`]（测试仪表）。
#[cfg(test)]
pub(crate) fn take_regex_spans_pushed() -> usize {
    REGEX_SPANS_PUSHED.with(|c| c.replace(0))
}

/// 跨度序列 → [`MatchPos`] 的**稀疏档**：逐命中问 rope 的索引树，
/// O(命中数 × log 文档)，**不再随文档长度增长**。
///
/// 与 [`spans_to_matchpos`]（游标档，O(文档)）逐格等价，口径由三处钉住：
/// * 行号＝ropey `unicode_lines` 的行界全集，与游标档用的
///   [`line_break_byte_len`] 是同一个集合（ropey 的 `unicode_lines` 特征
///   即 UAX#14 换行准则）；
/// * 命中起于 CRLF 的 `\n` 那一格＝N-09 的「行界单元归属于它终止的那一行」，
///   这里靠「前一字节是 `\r`」减一列，而 `\r` 在 UAX#14 里永远是行界，
///   故该判据与游标档的 `inside` 分支同集；
/// * `len_chars` 与游标档共用 [`span_unit_count`]，算式只有一份。
///
/// 两档的选择见 [`find_all_regex_document`] 的密度判据。
fn spans_to_matchpos_rope(doc: &Document, text: &str, spans: &[(usize, usize)]) -> Vec<MatchPos> {
    let mut out = Vec::with_capacity(spans.len());
    for &(start, end) in spans {
        let char_at = doc.byte_to_char(start);
        let line = doc.char_to_line(char_at);
        let mut col = char_at - doc.line_to_char(line);
        // 命中恰起于 CRLF 的 `\n`：该单元归上一行、列取行尾列（N-09/core-B）。
        // 游标档在这一格会返回 (上一行, 行尾列)，而 ropey 把 `\r`、`\n` 记在
        // 同一行内且各占一字符 ⇒ 不减这一列就会多出一列。
        if start > 0 && text.as_bytes()[start - 1] == b'\r' && text[start..].starts_with('\n') {
            col -= 1;
        }
        out.push(MatchPos {
            line,
            col,
            len_chars: span_unit_count(text, start, end),
        });
    }
    out
}

/// 一个命中跨度内的**选区显示长度**（单位与光标列一致，`\r\n` 计 1 字符）。
/// 游标档与稀疏档共用（口径仅此一份）。
fn span_unit_count(text: &str, start: usize, end: usize) -> usize {
    let mut len_chars = 0usize;
    let mut b = start;
    while b < end {
        let c = text[b..].chars().next().unwrap_or('\0');
        b += c.len_utf8();
        if c == '\r' && text[b..].starts_with('\n') {
            b += 1;
        }
        len_chars += 1;
    }
    len_chars
}

/// 稀疏档的门槛：平均命中间隔小于这么多字节时，游标档「顺着走过去」比
/// 每命中三次树查询更便宜，仍走游标档。
///
/// 数值是**量出来的**，不是估的：`examples/regex_scan_bench` 在 49MB 档扫一遍
/// 密度轴（release，同一次运行内对比，两边都算上那份 `to_text`）⇒
/// 间隔 200 字节处树查表**更慢**（92.6 → 116.9 ms），间隔 500 字节处已经开始赚
/// （89.4 → 60.6 ms），1 字节/百万字节处 94.2 → 17.7 ms（**5.3×**）。
/// 交叉点落在 200~500 之间，取靠下的 256 ⇒ 判据宁可保守：选错成"走游标档"
/// 只是没赚到，选错成"走树查表"是真的变慢。
///
/// ⚠️ 同一张表在间隔 ≤200 的几格里，「新」比「旧＋拷贝」高 ≈10%，两个构建档
/// 一致。成因是仪表自身：那一行同时存着两份 49MB 缓冲（`旧` 复用的那份 +
/// `新` 内部新分配的那份），不是产品侧的回退，故**不据此下结论**，也不给
/// 这些格子配护栏。
const MATCHPOS_ROPE_MIN_GAP_BYTES: usize = 256;

/// L-17：文档版正则扫描——与 [`find_all_regex_compiled`] 同一份引擎调用，
/// 但**跨度换算按密度选档**：命中稀疏时改走 rope 索引树，换算成本从
/// O(文档) 降到 O(命中数)。
///
/// 为什么值得分档（50MB 档实测，release）：全文单遍正则引擎本身 180~350 ms
/// 是硬账，而原来的换算无论几条命中都要把正文再走一遍——**一条**命中落在
/// 53MB 单行日志末尾时，换算仍要 160 ms。改后该格换算 ≈0 ms。
/// 那份 `to_text()` 全文拷贝（53MB）引擎仍必需，本轮只把它自己快了 2 倍
/// （见 [`Document::to_text`]）。
pub fn find_all_regex_document(
    doc: &Document,
    pattern: &str,
    case_sensitive: bool,
) -> Result<Vec<MatchPos>, String> {
    find_all_regex_document_limited(doc, pattern, case_sensitive, usize::MAX)
}

/// [`find_all_regex_document`] 的**封顶档**（L-19）：收到 `limit` 条跨度就
/// 停引擎，后面的正文不再匹配。
///
/// ⚠️ 这份拷贝（`doc.to_text()`）省不掉——正则引擎要一段连续 `&str`，
/// 这是它与字面档的本质差别（第 211 轮量过：拷贝 13~15 ms，而跨度换算才是
/// 大账）。本函数封的是**命中表**的规模（630 万条＝151 MB 那份），
/// 顺带让引擎提前收工。
pub fn find_all_regex_document_limited(
    doc: &Document,
    pattern: &str,
    case_sensitive: bool,
    limit: usize,
) -> Result<Vec<MatchPos>, String> {
    let re = compile_regex(pattern, case_sensitive)?;
    let text = doc.to_text();
    let spans = regex_spans(&text, &re, limit)?;
    Ok(matchpos_for_document(doc, &text, &spans))
}

/// 两档的分派（单独抽出，便于测试直接对拍同一批跨度）。
fn matchpos_for_document(doc: &Document, text: &str, spans: &[(usize, usize)]) -> Vec<MatchPos> {
    // 命中互不重叠 ⇒ spans.len() ≤ text.len()+1 ⇒ 乘 256 后仍远小于 usize
    // 上限（文档得接近 70 PB 才溢出）。
    if spans.len() * MATCHPOS_ROPE_MIN_GAP_BYTES < text.len() {
        spans_to_matchpos_rope(doc, text, spans)
    } else {
        spans_to_matchpos(text, spans)
    }
}

/// P70：正则替换——`replacement` 用 fancy-regex 语法（`$1`/`${1}` 组
/// 引用，`$$` 为字面 `$；与字面模式的 `\n` 转义不同语法，UI 需提示）。
/// 返回 `(新文本, 替换次数)`。
pub fn replace_all_regex(
    text: &str,
    pattern: &str,
    replacement: &str,
    case_sensitive: bool,
) -> Result<(String, usize), String> {
    let re = compile_regex(pattern, case_sensitive)?;
    // 计数走错误传播：find_iter 的运行期错误不得静默吞掉（否则计数
    // 为 0 时会误报「无替换」），也不得与替换趟的结果口径不一致。
    let mut count = 0usize;
    for m in re.find_iter(text) {
        m.map_err(|e| e.to_string())?;
        count += 1;
    }
    if count == 0 {
        return Ok((text.to_owned(), 0));
    }
    // 不可用 replace_all：其内部 unwrap 会把运行期错误（如回溯超限）
    // 直接 panic（UI 线程调用即整应用崩溃），必须走 try_replacen 上抛。
    let out = re
        .try_replacen(text, 0, replacement)
        .map_err(|e| e.to_string())?
        .into_owned();
    Ok((out, count))
}

/// 对字节偏移 `byte_start` 处的当前正则命中做单次替换展开（支持
/// `$1`/`${1}` 组引用），专为零宽命中设计——常规命中可直接对命中文本
/// `Regex::replace`，零宽命中拿不到命中文本，须在原文上按位置重取
/// 捕获组。`text` 须包含该命中（零宽命中必为单行，所在行即可），
/// `byte_start` 为命中起点在 `text` 内的字节偏移。
pub fn expand_regex_at(
    text: &str,
    byte_start: usize,
    pattern: &str,
    replacement: &str,
    case_sensitive: bool,
) -> Result<String, String> {
    let re = compile_regex(pattern, case_sensitive)?;
    let caps = re
        .captures_from_pos(text, byte_start)
        .map_err(|e| e.to_string())?
        .ok_or("无匹配")?;
    let m0 = caps.get(0).ok_or("无匹配")?;
    if m0.start() != byte_start {
        // 行窗口内首个匹配不在命中位置（多行命中被窗口截断等异常形态）：
        // 显式报错而非静默错位展开
        return Err(format!(
            "命中位置漂移（期望 {byte_start}，实际 {}）",
            m0.start()
        ));
    }
    let mut out = String::new();
    caps.expand(replacement, &mut out);
    Ok(out)
}

// 测试仪表（L-17）：游标档在两次命中之间走过多少个字符。
// 判据要的是「换算这一程不再随文档长度走」，用次数而不是 ms（定案 R-1）。
#[cfg(test)]
thread_local! {
    static CURSOR_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 取走并清零 [`CURSOR_STEPS`]（测试仪表）。
#[cfg(test)]
pub(crate) fn take_cursor_steps() -> usize {
    CURSOR_STEPS.with(|s| s.replace(0))
}

/// 跨度序列 → [`MatchPos`]：单遍游标推进（避免每命中一次
/// `text[..start].chars().count()` 的 O(命中×文档) 复杂度）。
/// 行尾 `\r\n` 计 1 字符（与 P26 选区跨度口径一致，跨行命中可直接喂 `select_span`）。
///
/// 这是**密集档**：成本 O(文档长度)，与命中数无关。命中稀疏时改走
/// [`spans_to_matchpos_rope`]（O(命中数)），两者由 [`matchpos_for_document`]
/// 按密度择一，且必须逐格等价（对拍见测试）。
///
/// **行界归属口径（N-09）**：行界单元归属于它**终止**的那一行，故起于单元
/// 内部或本体的命中（正则 `\n` 打在 CRLF 上是最典型的一种）归上一行、列取
/// 上一行的行尾列。`替换当前` 与选中两侧共用的换算入口在 app 层只有一个
/// （[`find_all_regex_document`]），两档只是同一口径的两种走法，不是第二份口径。
fn spans_to_matchpos(text: &str, spans: &[(usize, usize)]) -> Vec<MatchPos> {
    let mut out = Vec::with_capacity(spans.len());
    let mut byte_pos = 0usize;
    let mut char_pos = 0usize;
    let mut line = 0usize;
    let mut line_start_char = 0usize;

    let advance_to = |text: &str,
                      byte_pos: &mut usize,
                      char_pos: &mut usize,
                      line: &mut usize,
                      line_start_char: &mut usize,
                      target: usize|
     -> Option<(usize, usize)> {
        while *byte_pos < target {
            #[cfg(test)]
            CURSOR_STEPS.with(|s| s.set(s.get() + 1));
            let c = text[*byte_pos..].chars().next().unwrap_or('\0');
            let unit_line = *line;
            let unit_col = *char_pos - *line_start_char;
            *byte_pos += c.len_utf8();
            if c == '\r' && text[*byte_pos..].starts_with('\n') {
                // CRLF 是一个行界单元、占 2 字节计 1 字符。能进到这里说明
                // target 已在 `\r` 之后，若恰指在那个 `\n` 上（inside）就落在
                // 单元**内部**：按「行界单元归属于它终止的那一行」交回上一行
                // 的行尾列，而不是越过单元后的下一行 col 0——core-B。
                //
                // ⚠️ 这一格还必须**把游标停住、不跨过去**：跨过去就把游标推到了
                // target 之后，下一条命中若起于同一单元（`\s` 先吃掉 `\r`、再吃掉
                // `\n` 正是这种，L-17 的两档对拍第一次量到这个形状），
                // 游标已在它前面 ⇒ 报出「下一行 col 0」＝同一个命中同一处偏移
                // 却给出两个归属，选中/替换当前会动到行首那个字符。
                // 停在 `\n` 上是安全的：`\r` 已在上一轮计入本单元，下一轮从 `\n`
                // 续走仍只加一个字符、只进一次行号。
                if *byte_pos == target {
                    return Some((unit_line, unit_col));
                }
                *byte_pos += 1;
                *char_pos += 1;
                *line += 1;
                *line_start_char = *char_pos;
                continue;
            }
            *char_pos += 1;
            if line_break_byte_len(c, None) > 0 {
                *line += 1;
                *line_start_char = *char_pos;
            }
        }
        None
    };

    for &(start, end) in spans {
        let inside_break = advance_to(
            text,
            &mut byte_pos,
            &mut char_pos,
            &mut line,
            &mut line_start_char,
            start,
        );
        let (hit_line, col) = match inside_break {
            Some(pos) => pos,
            None => (line, char_pos - line_start_char),
        };
        // 命中跨度：与稀疏档共用 span_unit_count（算式仅此一份）
        out.push(MatchPos {
            line: hit_line,
            col,
            len_chars: span_unit_count(text, start, end),
        });
        advance_to(
            text,
            &mut byte_pos,
            &mut char_pos,
            &mut line,
            &mut line_start_char,
            end,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------- 大小写折叠：ASCII 档的等价、Unicode 档的口径、与正则逐对同结论 ----------

    /// **字节快路径的成立依据**：不敏感时「逐字节 XOR 0x20 相等」与「Unicode 简单折叠
    /// 同类」在 ASCII×ASCII 上**逐对等价**——128×128 全穷举，一个字符都不放过。
    /// [`LiteralQuery::byte_scan_ok`] 就是靠这条才敢在 ASCII 正文上继续走字节窗口
    /// （O-11／O-13 那两组量出来的收益点不必为此变慢）。它红了＝快路径在骗人。
    #[test]
    fn case_fold_eq_on_ascii_matches_unicode_folding() {
        for a in 0u8..=127 {
            for b in 0u8..=127 {
                let (ca, cb) = (a as char, b as char);
                assert_eq!(
                    ca.eq_ignore_ascii_case(&cb),
                    case_fold_eq(ca, cb, false),
                    "ASCII 档上两套折叠分叉：U+{a:02X} ↔ U+{b:02X}"
                );
            }
        }
        // 大小写敏感时字节比较＝精确比较（这条永远走快路径，与 ASCII 无关）
        for a in 0u8..=127 {
            for b in 0u8..=127 {
                assert_eq!(
                    a == b,
                    case_fold_eq(a as char, b as char, true),
                    "敏感档不该折：U+{a:02X} ↔ U+{b:02X}"
                );
            }
        }
    }

    /// 非 ASCII 折叠按 **Unicode 简单折叠**（第 306 轮 R-21 改判：此前只折 ASCII）。
    /// 折得的与折不得的都钉：İ↔i、I↔ı、ß↔s 是多字符映射 ⇒ 两侧都不折，
    /// 这一族顺带防住"以为 Unicode 折叠就能折一切"的误解（R-21 那三族重合）。
    #[test]
    fn case_fold_eq_folds_unicode_but_not_multigraph_mappings() {
        assert!(case_fold_eq('a', 'A', false));
        assert!(!case_fold_eq('a', 'B', false));
        assert!(!case_fold_eq('a', 'A', true));
        assert!(case_fold_eq('a', 'a', true));
        for (a, b) in [
            ('Ä', 'ä'),
            ('É', 'é'),
            ('Ö', 'ö'),
            ('Ü', 'ü'),
            ('Å', 'å'),
            ('Σ', 'σ'),
            ('Σ', 'ς'),
            ('Ω', 'ω'),
            ('Α', 'α'),
            ('А', 'а'),
            ('И', 'и'),
            ('ẞ', 'ß'),
            ('ǅ', 'ǆ'),
            ('Ŋ', 'ŋ'),
            ('µ', 'μ'),
            ('K', '\u{212A}'), // KELVIN SIGN 折进 ASCII
            ('S', '\u{17F}'),  // LONG S 同理
        ] {
            assert!(
                case_fold_eq(a, b, false),
                "U+{:04X} ↔ U+{:04X} 该折叠",
                a as u32,
                b as u32
            );
            assert!(case_fold_eq(b, a, false), "反向也该折：U+{:04X}", b as u32);
            assert!(
                !case_fold_eq(a, b, true),
                "敏感档不该折：U+{:04X}",
                a as u32
            );
        }
        for (a, b) in [('\u{130}', 'i'), ('I', '\u{131}'), ('ß', 's'), ('ı', 'i')] {
            assert!(
                !case_fold_eq(a, b, false),
                "U+{:04X} ↔ U+{:04X} 是多字符映射或无映射，两侧都不折",
                a as u32,
                b as u32
            );
        }
        // 中文无大小写概念：同字相等、异字不等
        assert!(case_fold_eq('中', '中', false));
        assert!(!case_fold_eq('中', '文', false));
    }

    /// 类代表是**幂等**的（`class_key(class_key(c)) == class_key(c)`），扫遍 BMP＋
    /// 常用补充平面。这是"拿最小码点当类身份证"这个做法的前提——不幂等就意味着
    /// 同一个类有两个代表，判等会漏。
    #[test]
    fn class_key_is_idempotent_over_a_wide_sweep() {
        use crate::case_fold::class_key;
        for cp in (0u32..=0x10_FFFF).step_by(7) {
            if let Some(c) = char::from_u32(cp) {
                let k = class_key(c);
                assert_eq!(
                    class_key(k),
                    k,
                    "U+{:04X} 的类代表 U+{:04X} 自己不稳定",
                    c as u32,
                    k as u32
                );
            }
        }
    }

    /// 统一口径的**正面证明**：逐对问两套引擎同一个问题，答案必须一样——
    /// 判据 `case_fold_eq(a, b, false)` ⇔ 正则 `(?i)a` 命中 `b`。
    /// 用的是真·fancy-regex（不是我对它行为的想象），字符表覆盖 R-21 那 16 对、
    /// 三族重合、以及折进 ASCII 的两个异体。
    #[test]
    fn literal_folding_matches_regex_case_insensitivity_pairwise() {
        let alphabet: Vec<char> = vec![
            'a', 'A', 'k', 'K', 's', '\u{17F}', '\u{212A}', 'Ä', 'ä', 'Ö', 'ö', 'ß', '\u{1E9E}',
            'Σ', 'σ', 'ς', 'Ω', 'ω', 'Α', 'α', 'А', 'а', 'И', 'и', 'Ŋ', 'ŋ', 'ǅ', 'ǆ', 'İ', 'i',
            'ı', 'µ', 'μ', '中', '文', '0', '_', '-',
        ];
        assert!(alphabet.len() >= 30, "字符表被裁小了＝这条对拍失去判别力");
        for &a in &alphabet {
            let re = compile_regex(&a.to_string(), false)
                .unwrap_or_else(|e| panic!("{a:?} 当模式不该报错：{e}"));
            for &b in &alphabet {
                let by_regex = re
                    .is_match(&b.to_string())
                    .unwrap_or_else(|e| panic!("{a:?} 匹配 {b:?} 报错：{e}"));
                assert_eq!(
                    case_fold_eq(a, b, false),
                    by_regex,
                    "字面与正则在 U+{:04X} ↔ U+{:04X} 上分叉",
                    a as u32,
                    b as u32
                );
            }
        }
    }

    /// 统一折叠**不许把字节快路径一起关掉**（O-11／O-13 那两组量出来的收益点）：分派要真的
    /// 发生，而且得用观察量数出来——把 [`LiteralQuery::byte_scan_ok`] 恒写成 `false` 也能让
    /// 全套命中用例一字不差地全绿（只是每次查找退化成逐字符），那种"悄悄没了"必须有闸。
    /// 夹具一律用打不中的查询 ⇒ 每行恰好一次扫描，计数才是确定的。
    #[test]
    fn unicode_folding_still_dispatches_ascii_text_to_the_byte_arm() {
        take_arm_scans();
        find_all("alpha line\nbeta line\ngamma", "zzz", false);
        assert_eq!(
            take_arm_scans(),
            (3, 0),
            "纯 ASCII 正文＋ASCII 查询：一行都不许掉进字符档"
        );

        find_all("alpha\n世界你好\nbeta", "zzz", false);
        assert_eq!(take_arm_scans(), (2, 1), "只有含非 ASCII 的那一行走字符档");

        find_all("alpha\nbeta", "\u{212A}", false);
        assert_eq!(
            take_arm_scans(),
            (0, 2),
            "查询含非 ASCII：正文是 ASCII 也走字符档"
        );

        find_all("世界你好\n再见", "zzz", true);
        assert_eq!(
            take_arm_scans(),
            (2, 0),
            "大小写敏感＝折叠恒等，非 ASCII 也走字节档"
        );

        // 字符档不是摆设：异体字命中确实只在它上面才看得见
        assert_eq!(find_all("x\u{212A}x", "K", false).len(), 1);
        assert!(take_arm_scans().1 > 0, "字符档确实被走过");
    }

    /// **成本形状契约**（M10b）：定档按"每段正文一次"走，不随命中数增长。
    /// 分派判据本身要过一遍正文（`is_ascii`），所以"每段一次"与"每命中一次"的差别是
    /// O(正文) 与 O(正文 × 命中数)——命中用例对两种写法**一律全绿**，只能数出来。
    /// 这条不是预防性的：第 306 轮第一版就是把定档写在了扫描循环里，
    /// `search_fold_bench` 的 `replace_all ascii`（15 MB × 20 万命中）当场跑不完。
    #[test]
    fn scan_arm_is_decided_per_haystack_not_per_match() {
        // 每行 3 处命中、共 500 行 ⇒ "按行/按段"与"按命中"这两种写法数出来不同
        let text = "batch batch batch line\n".repeat(500);
        take_arm_decisions();
        let (out, hits) = replace_all(&text, "batch", "X", false);
        assert_eq!(
            (hits, out.matches("X line").count()),
            (1500, 500),
            "夹具前提：1500 处替换落在 500 行上"
        );
        assert_eq!(
            take_arm_decisions(),
            1,
            "整篇替换＝一次定档；每命中定一次就是 O(正文 × 命中数)"
        );

        take_arm_decisions();
        assert_eq!(find_all(&text, "batch", false).len(), 1500);
        assert_eq!(
            take_arm_decisions(),
            501,
            "查找按行定档：500 行＋尾随行尾后的空行＝501 次，不随 1500 个命中增长"
        );

        take_arm_decisions();
        let doc = Document::from_str(&text);
        assert_eq!(replace_all_document(&doc, "batch", "X", false).1, 1500);
        let decisions = take_arm_decisions();
        assert!(
            decisions < 1500,
            "流式替换按块定档，次数应与块数同阶而不是贴上命中数，实得 {decisions}"
        );
    }

    /// 分派只决定**成本**，不许决定语义：把同一段正文强行按任意一档扫，命中集合要一致。
    /// 第 306 轮探针（把分派钉死成"永远字符档"再跑全套用例）就是靠这条抓出真 bug：
    /// 字符档一度无条件比 `class_key` ⇒ 敏感档在 `"ab AB ab"` 上多命中一处 `AB`，
    /// 当时只靠"敏感档永远走字节档"侥幸不发作。比较键因此改成跟着口径走
    /// （[`crate::case_fold::compare_key`]），这一格把那次发现永久钉住。
    #[test]
    fn scan_arms_agree_and_sensitive_mode_never_folds() {
        let forced = |text: &str, query: &str, cs: bool, arm: ScanArm| -> Vec<(usize, usize)> {
            let lq = LiteralQuery::new(query, cs);
            let mut out = Vec::new();
            let mut from = 0usize;
            while let Some((s, e)) = next_match_in(arm, text, &lq, from) {
                out.push((s, e));
                from = s + 1; // 与 scan_line 同款：前进一字节，保留重叠命中语义
            }
            out
        };
        // 两档本就等价的那些形状（ASCII 正文＋ASCII 查询）：集合与字节跨度都逐格对
        for (text, query, cs) in [
            ("ab AB ab\nbaba\n", "ab", true),
            ("ab AB ab\nbaba\n", "ab", false),
            ("aaa", "aa", false),
            ("kake", "ak", false),
        ] {
            assert_eq!(
                forced(text, query, cs, ScanArm::Byte),
                forced(text, query, cs, ScanArm::Char),
                "两档不等价: {text:?} 查询 {query:?} cs={cs}"
            );
        }
        // 敏感档即便走字符档也不许折叠；不敏感档则必须折叠
        assert_eq!(
            forced("ab AB ab", "ab", true, ScanArm::Char).len(),
            2,
            "敏感档：字符档多命中一处 AB＝比较键没跟口径走"
        );
        assert_eq!(forced("ab AB ab", "ab", false, ScanArm::Char).len(), 3);
        // 异体字只有字符档看得见（这一格同时说明"永远字节"是错的＝探针 B 的红点）
        assert_eq!(forced("x\u{212A}x", "k", false, ScanArm::Char).len(), 1);
        assert_eq!(forced("x\u{212A}x", "k", false, ScanArm::Byte).len(), 0);
    }

    /// 第 208 轮 L-15：这张命中表是否"按行升序、且同行内按列不重叠"。
    /// 这正是 app 层 `FindHitTable::windowable` 用的那条判据——P296 的绘制窗口与
    /// P297 的刻度跳扫都挂在它上面，判据为假时两处都**静默**退回整表线性扫。
    fn windowable(t: &[MatchPos]) -> bool {
        t.windows(2).all(|w| {
            w[0].line <= w[1].line
                && (w[0].line != w[1].line || w[0].col + w[0].len_chars <= w[1].col)
        })
    }

    /// L-15 的现量结论：**每个**命中表生产者的输出都满足 `windowable`。
    ///
    /// 逐个生产者过一遍（含三条最容易出乱序的形状：同行多命中、跨行查询、
    /// 混合行尾 CRLF/LF/CR），并在报告里留下各自的命中数——"生产侧天然升序"
    /// 这句话此前只是眼力判断。
    #[test]
    fn p299_every_hit_producer_keeps_scan_order() {
        // 每行 "abc" 出现 3 次（同行多命中），共 5 行，行尾故意混着 CRLF/LF/CR
        let mut text = String::new();
        for i in 0..5 {
            text.push_str(&format!("row{i} abc deb abc xyz abc"));
            text.push_str(match i % 3 {
                0 => "\r\n",
                1 => "\n",
                _ => "\r",
            });
        }
        let doc = Document::from_str(&text);

        let cases: Vec<(&str, Vec<MatchPos>)> = vec![
            ("find_all(同行多命中)", find_all(&text, "abc", true)),
            ("find_all(忽略大小写)", find_all(&text, "ABC", false)),
            ("find_all(跨行查询)", find_all(&text, "abc\nrow1", true)),
            ("find_all_limited", find_all_limited(&text, "abc", true, 6)),
            ("find_all_document", find_all_document(&doc, "abc", true)),
            (
                "find_all_document(跨行查询)",
                find_all_document(&doc, "abc\r\nrow1", true),
            ),
            (
                "filter_whole_word",
                filter_whole_word(&doc, find_all_document(&doc, "abc", true)),
            ),
            (
                "find_all_regex",
                find_all_regex(&text, "a(b|b)c", true).unwrap(),
            ),
            (
                "find_all_regex(跨行模式)",
                find_all_regex(&text, "abc\\s+deb", true).unwrap(),
            ),
            (
                "find_all_regex(空匹配)",
                find_all_regex(&text, "x*", true).unwrap(),
            ),
            (
                "find_all_regex_document",
                find_all_regex_document(&doc, "a(b|b)c", true).unwrap(),
            ),
        ];
        for (name, hits) in &cases {
            eprintln!(
                "[L-15] {name}: {} 条命中，windowable={}",
                hits.len(),
                windowable(hits)
            );
            assert!(!hits.is_empty(), "{name} 这一格夹具没产出命中，等于没测");
            assert!(
                windowable(hits),
                "{name} 产出的命中表不满足「按行升序＋同行不重叠」——app 层两处快速路径会静默退回线性扫"
            );
        }
    }

    /// L-17：跨度换算的两档必须逐格等价。
    ///
    /// 稀疏档是**新增的第二份走法**（rope 索引树 vs 游标走过去），一旦与游标档
    /// 分叉，正则查找的行列就会错——正是本仓反复咬人的"口径分叉"形状，所以判据
    /// 取"每条命中逐个对"，且每格先断"确实扫出了命中"（空表会让相等变成空话）。
    /// 夹具把行界形态铺满：CRLF／LF／CR／VT／FF／NEL／LS／PS、纯空行、无行尾的
    /// 末行、多字节与 emoji 列号，外加一条"命中起于 CRLF 的 `\n`"的 N-09 特例。
    #[test]
    fn l17_matchpos_rope_map_matches_the_cursor_walk_hit_for_hit() {
        let fixtures = [
            "a\r\nb\nc\rd\n",
            "a\r\n\r\nb",
            "abc",
            "abc\n",
            "\n",
            "\r\n",
            "a\n\n\nb",
            "x\u{000B}y\u{000C}z\u{0085}w\u{2028}v\u{2029}u",
            "中\r\n文\ncr\rls\u{2028}end",
            "\u{1F680}\r\na\u{1F680}b\n",
            "aaa\r\naaa\naaa\r\n",
        ];
        let patterns = [
            "a",
            ".",
            "\\s",
            "\\S",
            "x*",
            "a*",
            "^a",
            "a$",
            "(?m)^a",
            "\\r",
            "\\n",
            "\\r?\\n",
            "\\d+",
            "[^x]+",
            "\\b\\w+\\b",
            ".*",
            "\\v",
            "\\u{2028}",
            "a.c",
            "中",
            "\\p{Emoji}",
        ];
        let mut pairs = 0usize;
        for text in fixtures {
            let doc = Document::from_str(text);
            for p in patterns {
                let re = compile_regex(p, true).expect("合法模式");
                let spans: Vec<(usize, usize)> = re
                    .find_iter(text)
                    .filter_map(|m| m.ok())
                    .map(|m| (m.start(), m.end()))
                    .collect();
                if spans.is_empty() {
                    continue;
                }
                pairs += 1;
                let walk = spans_to_matchpos(text, &spans);
                let rope = spans_to_matchpos_rope(&doc, text, &spans);
                assert_eq!(
                    rope, walk,
                    "模式 {p:?} 在 {text:?} 上两档分叉：稀疏档 {rope:?} vs 游标档 {walk:?}"
                );
            }
        }
        // 每一格都要"有命中"才作数；这个下界由夹具本身钉住（不是凑的）。
        assert!(
            pairs >= fixtures.len() * patterns.len() / 2,
            "只有 {pairs} 格产生命中，覆盖面太薄"
        );
    }

    /// L-17 的**次数**判据（不报 ms 之外的东西；ms 见日档两档读数）：
    /// 命中稀疏时，跨度换算一步都不该走；同时留一条正对照——密集模式必须
    /// 走过大量字符，否则"稀疏档 0 步"这句是瞎的。
    #[test]
    fn l17_sparse_hits_do_not_rewalk_the_document() {
        let mut text = String::new();
        for i in 0..20_000 {
            text.push_str("line without hits ");
            text.push_str(&i.to_string());
            text.push('\n');
        }
        text.push_str("TAIL_ZZ_END\n");
        let doc = Document::from_str(&text);
        assert_eq!(doc.line_count(), 20_002, "夹具自检：行数");
        assert_eq!(doc.text_len(), text.len(), "夹具自检：纯 ASCII");

        let _ = take_cursor_steps();
        // 正对照：每行都命中 ⇒ 密度判据选游标档，且确实重走了正文
        let dense = find_all_regex_document(&doc, "line", true).unwrap();
        let dense_steps = take_cursor_steps();
        assert_eq!(dense.len(), 20_000, "正对照夹具自检：命中数");
        assert!(
            dense_steps > text.len() / 2,
            "正对照失效：密集档只走了 {dense_steps} 步"
        );

        // 稀疏档：唯一一条命中落在 48 万字符之外 ⇒ 一步都不该走
        let sparse = find_all_regex_document(&doc, "TAIL_ZZ_END", true).unwrap();
        assert_eq!(
            take_cursor_steps(),
            0,
            "稀疏档仍重走了正文（改前这一步＝整份文档长度）"
        );
        assert_eq!(
            sparse,
            vec![MatchPos {
                line: 20_000,
                col: 0,
                len_chars: 11
            }],
            "稀疏档的行列换算必须与游标档同值"
        );
    }

    /// core-B 的**残留一格**（本轮两档对拍量出来的，不是推出来的）：`\s` 在一个
    /// CRLF 上会先吃掉 `\r`、再吃掉 `\n` ⇒ 同一个行界单元里落进两条命中。两条都
    /// 该归上一行的行尾列；改前第二条报成「下一行 col 0」，于是「选中/替换当前」
    /// 会动到下一行第一个字符却仍报成功——正是 N-09 当年要关的那个洞，只关了一半。
    #[test]
    fn two_hits_on_the_two_bytes_of_one_crlf_both_belong_to_the_previous_line() {
        let text = "a\r\nb\n";
        let doc = Document::from_str(text);
        let want = vec![
            MatchPos {
                line: 0,
                col: 1,
                len_chars: 1,
            },
            MatchPos {
                line: 0,
                col: 1,
                len_chars: 1,
            },
            MatchPos {
                line: 1,
                col: 1,
                len_chars: 1,
            },
        ];
        assert_eq!(
            find_all_regex(text, r"\s", true).unwrap(),
            want,
            "游标档：同一 CRLF 的两条命中归属必须一致"
        );
        assert_eq!(
            find_all_regex_document(&doc, r"\s", true).unwrap(),
            want,
            "文档版入口必须与 `&str` 版同值"
        );
    }

    #[test]
    fn find_all_basic_and_case_folding() {
        let text = "ab AB ab\nbaba\n";
        // 区分大小写："ab" → 第0行 col 0、col 6；第1行 "baba" 中 col 1
        assert_eq!(
            find_all(text, "ab", true),
            vec![
                MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 2
                },
                MatchPos {
                    line: 0,
                    col: 6,
                    len_chars: 2
                },
                MatchPos {
                    line: 1,
                    col: 1,
                    len_chars: 2
                },
            ]
        );
        // 不区分大小写：第0行多出 col 3（"AB"）
        assert_eq!(
            find_all(text, "ab", false),
            vec![
                MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 2
                },
                MatchPos {
                    line: 0,
                    col: 3,
                    len_chars: 2
                },
                MatchPos {
                    line: 0,
                    col: 6,
                    len_chars: 2
                },
                MatchPos {
                    line: 1,
                    col: 1,
                    len_chars: 2
                },
            ]
        );
    }

    #[test]
    fn find_chinese_and_empty_query() {
        let text = "你好，世界\n你好\n";
        assert_eq!(
            find_all(text, "你好", true),
            vec![
                MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 2
                },
                MatchPos {
                    line: 1,
                    col: 0,
                    len_chars: 2
                },
            ]
        );
        assert!(find_all(text, "", true).is_empty());
        assert!(find_all(text, "不存在", true).is_empty());
    }

    #[test]
    fn find_line_numbers_align_with_ropey_unicode_lines() {
        // 行界口径与 ropey `unicode_lines` 全集对齐：孤立 \r 也是行界。
        // 旧实现只认 \n，经典 Mac CR 文件上所有命中行号漂移、选区错位。
        // "a\rb" 在编辑器里是两行（ropey 行界），b 在第 1 行第 0 列。
        let text = "a\rb";
        assert_eq!(
            find_all(text, "b", true),
            vec![MatchPos {
                line: 1,
                col: 0,
                len_chars: 1
            }]
        );
        // 单字符行界 VT/FF/NEL/LS/PS 同口径
        for br in ['\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}'] {
            let text = format!("a{br}b");
            assert_eq!(
                find_all(&text, "b", true),
                vec![MatchPos {
                    line: 1,
                    col: 0,
                    len_chars: 1
                }],
                "行界字符 U+{:04X}",
                br as u32
            );
        }
        // rope 路径与 str 路径同口径
        let doc = Document::from_str("a\rb");
        assert_eq!(
            find_all_document(&doc, "b", true),
            find_all("a\rb", "b", true),
        );
        // 正则路径同口径
        assert_eq!(
            find_all_regex("a\rb", "b", true).unwrap(),
            vec![MatchPos {
                line: 1,
                col: 0,
                len_chars: 1
            }]
        );
        // 跨行查询沿用 P26 归一口径：查询 \n 命中孤立 \r 的行界
        assert_eq!(
            find_all("a\rb", "a\nb", true),
            vec![MatchPos {
                line: 0,
                col: 0,
                len_chars: 3
            }]
        );
    }

    #[test]
    fn next_prev_wrap_around_cursor() {
        let ms = find_all("aXaXaX", "a", true);
        // 光标在 col 1 → 下一个是 col 2；上一个回卷到最后
        assert_eq!(next_from(&ms, 0, 1), Some(1));
        assert_eq!(prev_from(&ms, 0, 1), Some(0));
        // 光标越过最后一个 → 向下回卷到第一个
        assert_eq!(next_from(&ms, 0, 5), Some(0));
        // 光标在最前 → 向上回卷到最后一个
        assert_eq!(prev_from(&ms, 0, 0), Some(2));
        assert_eq!(next_from(&[], 0, 0), None);
    }

    #[test]
    fn replace_all_counts_and_preserves_rest() {
        let (out, n) = replace_all("aa bb aa", "AA", "c", false);
        assert_eq!(out, "c bb c");
        assert_eq!(n, 2);

        let (out, n) = replace_all("中文内容", "内容", "text", true);
        assert_eq!(out, "中文text");
        assert_eq!(n, 1);

        let (out, n) = replace_all("abc", "abcd", "x", true);
        assert_eq!(out, "abc");
        assert_eq!(n, 0);

        // 空查询是 no-op
        let (out, n) = replace_all("abc", "", "x", true);
        assert_eq!(out, "abc");
        assert_eq!(n, 0);
    }

    // ---------- P10：rope 直查与 find_all 逐字节对拍 ----------

    /// 确定性伪随机串（小字母表 + 换行 + CRLF + 多字节字符），
    /// 保证两条路径在跨块边界、行尾形态各异的输入上完全一致。
    fn pseudo_random_text(seed: u64, len: usize) -> String {
        const ALPHABET: [char; 8] = ['a', 'b', 'c', '\n', '\r', '中', '🚀', 'x'];
        let mut state = seed | 1;
        let mut out = String::with_capacity(len * 4);
        for _ in 0..len {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            out.push(ALPHABET[(state >> 33) as usize % ALPHABET.len()]);
        }
        out
    }

    /// `LINE_BREAK_CHARS` 是**上游 ropey 实现**在本仓的抄本，所以它必须自己
    /// 证明"完备且最小"（第 242 轮：`line_body_len_chars` 曾只认 `\n`/`\r`，
    /// 于是以 FF 结尾的行多算 1 列，而那是 app 侧约 70 处列夹紧唯一的长度来源）：
    /// - **完备**：表里每个字符 ropey 真当行界（少一格 ⇒ 本仓行号与编辑器分叉）；
    /// - **最小**：紧邻的几个"常被误当换行"的控制/格式字符，ropey 都不当行界
    ///   （多一格 ⇒ 把用户正文里的字符当行尾剥掉）。
    ///
    /// ropey 哪天改动这个集合，本条会红——那是**唯一**能提前发现坐标系无声漂移的闸。
    #[test]
    fn line_break_chars_match_ropey_exactly() {
        use crate::document::Document;
        for &c in &LINE_BREAK_CHARS {
            let doc = Document::from_str(&format!("a{c}b"));
            assert_eq!(
                doc.line_count(),
                2,
                "{c:?} 是行界，ropey 却把它留在同一行？"
            );
            assert!(is_line_break(c), "{c:?} 在表里但判据说不是行界");
        }
        for &c in &[
            '\u{001C}', // FILE SEPARATOR
            '\u{001D}', '\u{001E}', '\u{0084}', '\u{200E}', '\u{202A}',
        ] {
            let doc = Document::from_str(&format!("a{c}b"));
            assert_eq!(
                doc.line_count(),
                1,
                "{c:?} 不是行界，ropey 把它切成两行了？"
            );
            assert!(!is_line_break(c), "{c:?} 不该进表");
        }
        // 表规模自证：删掉一格 ⇒ 上面第一圈少跑一格而全绿
        assert_eq!(
            LINE_BREAK_CHARS.len(),
            7,
            "行数与判据的格数不匹配（改表要连这条一起改）"
        );
    }

    /// R-22：「这段文本跨了几行」的**唯一算式**。
    ///
    /// 两个判据都从 [`is_line_break`] 那一份派生（切行复用 [`for_each_line_until`]），
    /// 所以这张表同时钉住三件事：①行界全集（VT/FF/NEL/LS/PS 各算一个单元）；
    /// ②CRLF 只算一个单元（**控制行**：纯 LF 与 CRLF 成对出现，配对必须同数——
    /// 「按全集数但不配对」的错修法会被控制行当场抓住）；③末尾收口连 `\r` 一起剥
    /// （只 `trim_end_matches('\n')` 会在 `"a\r\n"` 上留下 `"a\r"`）。
    /// 最后一格 `line_count == units + 1` 才是「与编辑器同源」的证明：少算一格的
    /// 旧算式（`matches('\n').count()`）在这里直接红。
    #[test]
    fn line_break_units_and_trim_follow_the_full_break_set() {
        let rows: &[(&str, usize, &str)] = &[
            ("", 0, ""),
            ("a", 0, "a"),
            ("a\nb", 1, "a\nb"),
            ("a\r\nb", 1, "a\r\nb"), // 控制行：CRLF 配对与纯 LF 同数
            ("a\n", 1, "a"),         // 控制行：纯 LF 收尾
            ("a\r\n", 1, "a"),       // 收尾要连 \r 一起剥
            ("a\r", 1, "a"),
            ("a\u{000B}b", 1, "a\u{000B}b"),         // VT
            ("a\u{000C}b\u{000C}", 2, "a\u{000C}b"), // FF 两处，尾部剥一个
            ("a\u{0085}\nb", 2, "a\u{0085}\nb"),     // NEL 紧邻 LF＝两个单元，不是「2 字节＝一对」
            ("x\u{2028}y\u{2029}z", 2, "x\u{2028}y\u{2029}z"),
            ("\n\n", 2, ""),
            ("a\n\nb", 2, "a\n\nb"),
            ("中\u{000B}文", 1, "中\u{000B}文"), // 多字节字符旁的行界
        ];
        use crate::document::Document;
        for &(text, units, trimmed) in rows {
            assert_eq!(line_break_units(text), units, "行界单元数: {text:?}");
            assert_eq!(trim_end_line_breaks(text), trimmed, "尾部收口: {text:?}");
            assert_eq!(
                Document::from_str(text).line_count(),
                units + 1,
                "编辑器里 {text:?} 的行数应等于单元数 +1（不同源即坐标系分叉）"
            );
        }
        // 反向对照：本条存在的理由——只认 '\n' 的旧算式在异体行界与 CR-only 上少算。
        // 修复退回旧写法时红在这一格，而不是红在"期望值写错了"。
        assert_eq!("a\u{000B}b".matches('\n').count(), 0);
        assert_eq!(line_break_units("a\u{000B}b"), 1);
        assert_eq!("a\rb\rc".matches('\n').count(), 0);
        assert_eq!(line_break_units("a\rb\rc"), 2);
    }

    /// P217 回归：行界字符**后面紧跟另一个行界字符**时必须切成两行。
    ///
    /// 旧切行用 `blen == 2` 当「这是 CRLF 成对」的判据，而 NEL(U+0085) 本身就是
    /// 2 字节，于是 NEL 后面那个字符被无条件 `chars.next()` 吃掉：`"a\u{85}\nb"`
    /// 切成两行（第二行是 `"\nb"`），此后所有行号左移一位。用户可见后果：查找
    /// 全部/在文件中查找报的行号与编辑器不一致，点上去选中的也不是那一处。
    ///
    /// ⚠️ 这条**测不出**在既有对拍里不是偶然：`find_all_char_ref` 那份 oracle
    /// 与本函数共用 `for_each_line`，切错时两者一起错，「新码 == 旧码」恒成立。
    /// 能暴露它的是与 **rope 路径**（`find_all_document`，行号来自 ropey）同结论。
    #[test]
    fn consecutive_line_breaks_split_into_separate_lines() {
        const BREAKS: [char; 7] = [
            '\n', '\r', '\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}',
        ];
        for &a in &BREAKS {
            for &b in &BREAKS {
                let text = format!("x{a}{b}y");
                // 只有 \r\n 是一整个行界；其余任意两两组合都是两个行界 → 三行
                let paired = a == '\r' && b == '\n';
                let mut lines: Vec<(usize, String)> = Vec::new();
                for_each_line(&text, |i, l| lines.push((i, l.to_owned())));
                assert_eq!(lines.len(), if paired { 2 } else { 3 }, "{text:?} 切行数错");
                assert!(
                    lines.iter().all(|(_, l)| !l.contains(BREAKS)),
                    "{text:?}: 行内容里不得残留行界字符：{lines:?}"
                );
                let y = lines.iter().position(|(_, l)| l == "y").expect("应有 y 行");
                assert_eq!(y, if paired { 1 } else { 2 }, "{text:?}: y 的行号错");
                assert_eq!(
                    find_all(&text, "y", true),
                    find_all_document(&Document::from_str(&text), "y", true),
                    "{text:?}: 与 rope 路径口径分叉"
                );
            }
        }
    }

    #[test]
    fn find_all_document_matches_find_all_exactly() {
        let fixtures = [
            "",                       // 空文档
            "single line no newline", // 单行无换行
            "foo\nbar foo\n",         // 常规多行（尾换行）
            "a\r\nb\r\nc",            // CRLF：\r\n 是一个行界单元
            "x\r\ny\nz\rw",           // 混合 + 孤立 \r（孤立 \r 也是行界）
            "中文中文\n🚀🚀中\n",     // 多字节字符列号
            "\tindent\ttab\t\n",      // Tab 原样计数
            "aaaa aa\naa",            // 重叠命中窗口
        ];
        for text in fixtures {
            let doc = Document::from_str(text);
            // P26：查询清单补入跨行查询（含首尾换行、纯换行、含 \r 的永不命中例）
            for query in [
                "a", "aa", "foo", "中", "🚀x", "\r", "\r\n", "zz", "\n", "\nfoo", "foo\nbar",
                "a\nb", "\n\n", "a\r\nb",
            ] {
                for cs in [true, false] {
                    assert_eq!(
                        find_all_document(&doc, query, cs),
                        find_all(text, query, cs),
                        "不一致: text={text:?} query={query:?} cs={cs}"
                    );
                }
            }
        }
    }

    #[test]
    fn find_all_document_matches_find_all_on_random_texts() {
        for seed in [1u64, 0xDEAD_BEEF, 12345] {
            let text = pseudo_random_text(seed, 20_000);
            let doc = Document::from_str(&text);
            // P26：随机文本对拍补跨行查询——字母表自带 \n 与孤立 \r，
            // 命中会落在各种行尾形态与块相位上
            for query in [
                "a", "ab", "c\n", "中", "xx", "a\r", "\n", "a\nb", "\na", "a\na",
            ] {
                assert_eq!(
                    find_all_document(&doc, query, false),
                    find_all(&text, query, false),
                    "seed={seed} query={query:?}"
                );
            }
        }
    }

    #[test]
    fn find_all_document_handles_long_lines_and_empty_query() {
        // 超长单行（> ropey 默认块大小若干倍），覆盖块边界残段累积逻辑
        let long = format!("{}needle{}\n", "x".repeat(100_000), "y".repeat(50_000));
        let doc = Document::from_str(&long);
        assert_eq!(
            find_all_document(&doc, "needle", true),
            vec![MatchPos {
                line: 0,
                col: 100_000,
                len_chars: 6
            }]
        );
        // 空查询约定：返回空表
        assert!(find_all_document(&doc, "", true).is_empty());
    }

    #[test]
    fn find_all_pins_line_and_multibyte_columns() {
        // 钉住精确坐标：跨行长短交替 + 空行 + 多字节行（O-11 之前这条回归的是
        // 「跨行复用 Vec<char> 是否残留上一行状态」；内核改字节扫描后缓冲已不
        // 存在，但坐标断言本身仍是想要的不变量——列号按**字符**而非字节）
        let text = "the quick brown fox jumps over the lazy dog\n短行 the\n\nthe end 🚀\nno match here\nthe";
        let want = vec![
            MatchPos {
                line: 0,
                col: 0,
                len_chars: 3,
            },
            MatchPos {
                line: 0,
                col: 31,
                len_chars: 3,
            },
            MatchPos {
                line: 1,
                col: 3,
                len_chars: 3,
            },
            MatchPos {
                line: 3,
                col: 0,
                len_chars: 3,
            },
            MatchPos {
                line: 5,
                col: 0,
                len_chars: 3,
            },
        ];
        assert_eq!(find_all(text, "the", true), want);
        let doc = Document::from_str(text);
        assert_eq!(find_all_document(&doc, "the", true), want);
    }

    /// O-11 参照实现：字面查找的**旧逐字符算法**原样留档（P11 / 第 39 轮的
    /// 形状），只当差分对拍的 oracle。
    ///
    /// 为什么非要留一份旧代码：重构后 `find_all` 与 `find_all_document` 共用
    /// **同一个**新内核，它俩互相相等已经不构成证据（同一段代码自己等于自己）。
    /// 真正的论点是「字节窗口匹配 ≡ 逐字符窗口匹配」，那只靠 UTF-8 自同步性
    /// 推演不够，必须有独立参照。跨行查询走另一个内核（本次未触碰），直接委托
    /// 生产实现跳过对拍。
    fn find_all_char_ref(text: &str, query: &str, case_sensitive: bool) -> Vec<MatchPos> {
        let mut out = Vec::new();
        if query.is_empty() {
            return out;
        }
        let q: Vec<char> = query.chars().collect();
        if query_is_multiline(q.iter().copied()) {
            return find_all(text, query, case_sensitive);
        }
        let mut lc: Vec<char> = Vec::new();
        for_each_line(text, |line_idx, line| {
            lc.clear();
            lc.extend(line.chars());
            if lc.len() < q.len() {
                return;
            }
            let first = q[0];
            'window: for start in 0..=(lc.len() - q.len()) {
                if !case_fold_eq(first, lc[start], case_sensitive) {
                    continue;
                }
                for (offset, &qc) in q.iter().enumerate().skip(1) {
                    if !case_fold_eq(qc, lc[start + offset], case_sensitive) {
                        continue 'window;
                    }
                }
                out.push(MatchPos {
                    line: line_idx,
                    col: start,
                    len_chars: q.len(),
                });
            }
        });
        out
    }

    /// O-11 主护栏：字节扫描与旧的逐字符扫描**逐点相等**（行号/列号/跨度），
    /// 并顺带交叉钉住 O-13 的「封顶 == 全量前缀」在新内核上仍成立。
    #[test]
    fn find_all_byte_scan_equals_char_scan_on_random_texts() {
        let queries = [
            "a", "aa", "中", "🚀", "ab", "a中", "\r", "x", " ", "行", "the", "THe",
        ];
        for seed in [101u64, 202, 30303, 0xC0FFEE] {
            let text = pseudo_random_text(seed, 20_000);
            let doc = Document::from_str(&text);
            // 加载度自检：随机样本字母表是 a b c \n \r 中 🚀 x，若哪天生成器
            // 变了导致这些查询全部空对空，本用例就成了假绿——先钉住它真的忙。
            let load = find_all(&text, "a", true).len();
            assert!(
                load > 1000,
                "seed={seed} 样本里 'a' 命中仅 {load}，对拍已失去判别力"
            );
            assert!(
                text.contains('中') && text.contains('🚀') && text.contains('\r'),
                "seed={seed} 样本必须含多字节与 \\r 行界"
            );
            for q in queries {
                for cs in [true, false] {
                    let got = find_all(&text, q, cs);
                    assert_eq!(
                        got,
                        find_all_char_ref(&text, q, cs),
                        "字节扫描与逐字符参照不等: seed={seed} query={q:?} cs={cs}"
                    );
                    assert_eq!(
                        find_all_document(&doc, q, cs),
                        got,
                        "rope 路径须与全文路径同结果: seed={seed} query={q:?} cs={cs}"
                    );
                    for limit in [0usize, 1, 7, 500] {
                        let want: Vec<MatchPos> = got.iter().take(limit).cloned().collect();
                        assert_eq!(
                            find_all_limited(&text, q, cs, limit),
                            want,
                            "封顶版不再是全量前缀: seed={seed} query={q:?} limit={limit}"
                        );
                    }
                }
            }
        }
    }

    /// O-11 的行界口径定例：`pseudo_random_text` 的字母表里没有 VT/FF/NEL/LS/PS
    /// 这四个「也算行界」的字符，而字面查找按行切分（`for_each_line`）——查询
    /// 若含这些字符，命中集合取决于**切行口径**，正是新旧实现最容易分叉的地方。
    /// 逐字符参照与字节扫描必须在每一种形态上给出同一张表。
    #[test]
    fn find_all_byte_scan_agrees_with_char_scan_on_exotic_line_breaks() {
        let fixtures = [
            "a\u{b}a\u{c}a",           // VT / FF 也是行界
            "\u{85}ab\u{85}cd",        // NEL
            "行\u{2028}前\u{2029}后",  // LS / PS
            "x\r\ny\rz\nw",            // CRLF / 孤立 CR / LF 混排
            "\u{1F600}\u{b}\u{1F600}", // 4 字节字符夹一个行界
            "a\u{b}",                  // 行界收尾
        ];
        let queries = [
            "a",
            "\u{b}",
            "\u{c}",
            "\u{85}",
            "\u{2028}",
            "\u{2029}",
            "\u{1F600}",
            "ab",
            "x\r",
            "\r",
            "行",
            "前",
            "后",
            // 定例 4（x\r\ny\rz\nw）只有拉丁短串可命中——「x\r」按下面的行界口径
            // 永不命中，故必须补 x / y / cd，否则该定例是空对空的假绿
            "x",
            "y",
            "cd",
            "z",
        ];
        for text in fixtures {
            let doc = Document::from_str(text);
            let mut any_hit = 0usize;
            for q in queries {
                for cs in [true, false] {
                    let got = find_all(text, q, cs);
                    assert_eq!(
                        got,
                        find_all_char_ref(text, q, cs),
                        "行界定例不等: text={text:?} query={q:?} cs={cs}"
                    );
                    assert_eq!(
                        find_all_document(&doc, q, cs),
                        got,
                        "rope 路径 text={text:?} query={q:?}"
                    );
                    any_hit += got.len();
                }
            }
            assert!(any_hit > 0, "定例 {text:?} 一条都没命中，对拍失去判别力");
        }
        // 显式钉住一条**既有口径**（本次重构原样保留，不是新决策）：VT/FF/NEL/
        // LS/PS 属于行界全集 ⇒ 它们不进入行内容 ⇒ 查询里含这些字符时**永不命中**，
        // 即便文本里确有该字符。与「查询含 \r 也永不命中」同族。改这条要先过
        // N-09 那张分叉矩阵（半修行界口径会把「找不到」变成「找得到换不掉」）。
        assert!(
            find_all("a\u{b}b", "\u{b}", true).is_empty(),
            "VT 是行界：不得作为行内命中"
        );
        assert!(
            find_all("行\u{2028}前", "\u{2028}", true).is_empty(),
            "LS 是行界：同上"
        );
        assert_eq!(
            find_all("a\u{b}b", "a", true),
            vec![MatchPos {
                line: 0,
                col: 0,
                len_chars: 1
            }],
            "VT 前的一段就是一条独立行"
        );
        assert_eq!(
            find_all("a\u{b}b", "b", true),
            vec![MatchPos {
                line: 1,
                col: 0,
                len_chars: 1
            }],
            "VT 之后的内容算下一行"
        );
    }

    // ---------- P26：跨行查询 ----------

    #[test]
    fn multiline_query_hits_on_every_eol_style() {
        // 同一查询在三种行尾形态的文档上都应命中同一位置：
        // 查询的字面 \n 与文本侧 \n / \r\n / 孤立 \r 全部判等
        for text in ["x a\nb y", "x a\r\nb y", "x a\rb y"] {
            let hits = find_all(text, "a\nb", true);
            assert_eq!(
                hits,
                vec![MatchPos {
                    line: 0,
                    col: 2,
                    len_chars: 3
                }],
                "text={text:?}"
            );
            let doc = Document::from_str(text);
            assert_eq!(
                find_all_document(&doc, "a\nb", true),
                hits,
                "rope 路径同结果"
            );
        }
    }

    #[test]
    fn multiline_match_positions_follow_crossing_semantics() {
        // 命中起点行号按换行单元推进：跨过孤立 \r 也算一行（与 ropey
        // 默认 unicode_lines 行界一致，select_span 可直接还原选区）
        let text = "one\ntwo\rthree\n";
        assert_eq!(Document::from_str(text).line_count(), 4, "\\r 应计作行界");
        let hits = find_all(text, "two\nthree", true);
        assert_eq!(
            hits,
            vec![MatchPos {
                line: 1,
                col: 0,
                len_chars: 9
            }]
        );
        let doc = Document::from_str(text);
        assert_eq!(find_all_document(&doc, "two\nthree", true), hits);
    }

    #[test]
    fn multiline_len_chars_is_display_span() {
        // CRLF 文档上原始字符跨度是 4（a,\r,\n,b），显示跨度只记 3：
        // 行尾 \r 不计、每跨一行计 1。用行列换算验证「选区还原」：
        // 起点 + 显示跨度走线得到的切片恰为匹配文本本身
        let doc = Document::from_str("xx a\r\nb yy");
        let hit = find_all_document(&doc, "a\nb", true);
        assert_eq!(
            hit,
            vec![MatchPos {
                line: 0,
                col: 3,
                len_chars: 3
            }]
        );

        // 模拟 select_span 的走线：显示跨度 3 = 行内 1 字符 + 1 次跨行 + 行内 1 字符
        let start = doc.line_to_char(hit[0].line) + hit[0].col;
        let end = doc.line_to_char(hit[0].line + 1) + 1;
        assert_eq!(doc.slice_text(start, end), "a\r\nb");
    }

    #[test]
    fn multiline_query_starting_with_newline_covers_line_break() {
        // 以 \n 开头的查询：命中点挂在上一行行末列，选区恰好覆盖换行符
        let hits = find_all("x\nb", "\nb", true);
        assert_eq!(
            hits,
            vec![MatchPos {
                line: 0,
                col: 1,
                len_chars: 2
            }]
        );
        // 查询就是裸 \n：文档里每个行界各得一个命中
        assert_eq!(
            find_all("a\nb\n", "\n", true),
            vec![
                MatchPos {
                    line: 0,
                    col: 1,
                    len_chars: 1
                },
                MatchPos {
                    line: 1,
                    col: 1,
                    len_chars: 1
                },
            ]
        );
    }

    /// 查询整体就是一个裸 `\r`（查找框真能敲出来的形状，也是 `query_is_multiline`
    /// 文档里那条实测的形状）与裸 `\n` 同价：每个行界各得一个命中。
    /// P257 换了契约（查询侧与文本侧同一套换行归一），本文件里旧契约那句
    /// 「查询字面 `\r` 对任何文本 token 都失配」却没跟着改，而这个形状一直没格钉 ⇒
    /// 注释是残骸、行为无人点名。本格两样一起收。
    #[test]
    fn bare_cr_query_matches_line_breaks_exactly_like_bare_lf() {
        let want = vec![
            MatchPos {
                line: 0,
                col: 1,
                len_chars: 1,
            },
            MatchPos {
                line: 1,
                col: 1,
                len_chars: 1,
            },
        ];
        assert_eq!(
            find_all("a\nb\n", "\r", true),
            want,
            "LF 文档上的裸 \\r 查询"
        );
        // 三条路径同源：rope 侧与 &str 侧不许分叉，\n 写法给出同一份
        assert_eq!(
            find_all_document(&Document::from_str("a\nb\n"), "\r", true),
            want,
            "rope 路径与 &str 路径在裸 \\r 查询上分叉"
        );
        assert_eq!(find_all("a\nb\n", "\n", true), want);
        // 反面对照：文档里一个行界都没有 ⇒ 恒零命中（不是"失配"，是"没有单元可配"）
        assert!(find_all("abc", "\r", true).is_empty());
    }

    /// P257 改判：本用例的前身 `multiline_query_with_literal_cr_never_matches`
    /// 钉的是「含字面 `\r` 的查询恒不命中」。那条契约与替换侧对立——
    /// `replace_all_document` 内部先 `eol.normalize(query)`，会把查询里的 `\r`
    /// 改写成本文档主导换行——于是查找框输入 `\r` 时面板显示 0 处，「全部替换」
    /// 却报告并执行 N 处（实测 LF 文档 Find=`\r`/Replace=`X` 得 `aXbXcXaXbX`，
    /// 整篇行尾被删光）。现按**新契约**钉住：查询侧与文本侧同一套换行归一，
    /// `\r` / `\n` / `\r\n` 三种写法**互相等价**。
    #[test]
    fn multiline_query_cr_lf_and_crlf_forms_are_equivalent() {
        for text in ["a\r\nb", "a\nb", "a\rb"] {
            for query in ["a\r\nb", "a\nb", "a\rb"] {
                let want = find_all(text, "a\nb", true);
                assert_eq!(
                    find_all(text, query, true),
                    want,
                    "文本 {text:?} 查询 {query:?}：与 LF 写法不等价"
                );
                assert_eq!(
                    find_all_document(&Document::from_str(text), query, true),
                    want,
                    "rope 路径与 &str 路径在文本 {text:?} 查询 {query:?} 上分叉"
                );
            }
        }
        // 精确形状：跨度按"换行单元计 1"——`\r\n` 在查询与文本两侧都只算一个
        // token，所以 `"a\r\nb"` 的查询长度是 3 而非 4。
        assert_eq!(
            find_all("a\r\nb", "a\r\nb", true),
            vec![MatchPos {
                line: 0,
                col: 0,
                len_chars: 3
            }]
        );
        // 孤立 `\r` 与 `\n` 同样各算一个单元（与 ropey/编辑器行号同源）
        assert_eq!(
            find_all("x\ry", "x\ry", true),
            vec![MatchPos {
                line: 0,
                col: 0,
                len_chars: 3
            }]
        );
        assert_eq!(
            find_all("x\ry", "x\ny", true),
            find_all("x\ry", "x\ry", true),
            "CR 文档上两种写法必须给出同一命中"
        );
        // 反例护栏：`\r\n` 查询是**一个**单元，不是空行（两个单元）。
        // 若哪天有人把它拆成两个 Newline token，这条会红。
        assert!(find_all("a\r\n\r\nb", "a\r\nb", true).is_empty());
        assert_eq!(find_all("a\r\n\r\nb", "a\r\n\r\nb", true).len(), 1);
    }

    #[test]
    fn multiline_overlapping_matches_are_reported_per_position() {
        // 重叠契约与单行路径一致：每个可能补全命中的窗口终点都独立判定
        let hits = find_all("a\na\na", "a\na", true);
        assert_eq!(
            hits,
            vec![
                MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 3
                },
                MatchPos {
                    line: 1,
                    col: 0,
                    len_chars: 3
                },
            ]
        );
        assert_eq!(
            find_all_document(&Document::from_str("a\na\na"), "a\na", true),
            hits
        );
    }

    #[test]
    fn multiline_edges_return_no_matches_without_panicking() {
        // 查询长于文本 / 文本没有任何换行：零命中
        assert!(find_all("ab", "a\nb", true).is_empty());
        assert!(find_all("abc", "\n", true).is_empty());
        assert!(find_all_document(&Document::from_str("abc"), "a\nb", true).is_empty());
        // 大小写折叠照常作用于普通字符（\n 自身无大小写概念）
        assert_eq!(
            find_all("A\r\nB", "a\nb", false),
            vec![MatchPos {
                line: 0,
                col: 0,
                len_chars: 3
            }]
        );
    }

    #[test]
    fn scanner_fragment_boundaries_agree_with_single_push() {
        // 片段边界穷举对拍：任意切分位置的多次推送必须与一次整段推送、
        // 以及 find_all 参照实现三者一致。重点覆盖边界落在 \r\n 中间、
        // 片段以孤立 \r 结尾等悬置裁决路径（ropey 块边界虽保证不切 CRLF，
        // 本契约让扫描器不依赖该善意）。
        let texts = [
            "a\r\nb\rc\n\rd",
            "x\r\n\r\ny",
            "end\r",
            "pre\r\r\npost",
            "\r\n\r\n\r",
            "中\n\r🚀\r\n文",
        ];
        let queries: Vec<Vec<char>> = ["a\nb", "\n", "b\nc", "a\na", "中\n"]
            .iter()
            .map(|q| q.chars().collect())
            .collect();
        for text in texts {
            for q in &queries {
                // 参照一：一次整段推送
                let mut whole_out = Vec::new();
                let mut whole = MultiLineScanner::new(q, false, usize::MAX);
                whole.push_str(text, &mut whole_out);
                whole.finish(&mut whole_out);

                // 参照二：逐字符碎片化推送（极端块相位）
                let mut frag_out = Vec::new();
                let mut frag = MultiLineScanner::new(q, false, usize::MAX);
                for c in text.chars() {
                    let mut buf = [0u8; 4];
                    frag.push_str(c.encode_utf8(&mut buf), &mut frag_out);
                }
                frag.finish(&mut frag_out);

                // 地面真值：find_all 参照路径
                let truth = find_all(text, &q.iter().collect::<String>(), false);

                assert_eq!(
                    whole_out,
                    truth,
                    "text={text:?} q={:?} 整段推送偏离参照",
                    String::from_iter(q.iter())
                );
                assert_eq!(
                    frag_out,
                    truth,
                    "text={text:?} q={:?} 碎片化推送偏离参照",
                    String::from_iter(q.iter())
                );
            }
        }
    }

    // ---------- P11：字节级替换与 rope 流式替换 ----------

    /// 旧实现的等价参照：P11 之前的 Vec<char> 逐字符算法，用于对拍。
    /// （4 字节/char，50MB 文档峰值 ≈ 原文 ×5——正是本次重写要消掉的。）
    fn replace_all_vecchar_reference(
        text: &str,
        query: &str,
        replacement: &str,
        case_sensitive: bool,
    ) -> (String, usize) {
        if query.is_empty() {
            return (text.to_owned(), 0);
        }
        let t: Vec<char> = text.chars().collect();
        let q: Vec<char> = query.chars().collect();
        if q.len() > t.len() {
            return (text.to_owned(), 0);
        }
        let mut out = String::new();
        let mut i = 0usize;
        let mut count = 0usize;
        while i <= t.len() - q.len() {
            if (0..q.len()).all(|k| case_fold_eq(q[k], t[i + k], case_sensitive)) {
                out.push_str(replacement);
                i += q.len();
                count += 1;
            } else {
                out.push(t[i]);
                i += 1;
            }
        }
        out.extend(t[i.min(t.len())..].iter());
        (out, count)
    }

    #[test]
    fn replace_all_matches_vecchar_reference_on_fixtures() {
        // 覆盖：多字节字符、4 字节 emoji、CRLF/孤立 CR、Tab、大小写折叠、
        // 查询比原文长、空替换、替换文本含查询本身、命中首尾相邻
        let fixtures = [
            "",
            "aaa",
            "aaaa",
            "ab AB ab\nbaba\n",
            "中文ABC中文abc",
            "🚀🚀x🚀",
            "a\r\nb\r\nc\r\n",
            "x\r\ny\nz\rw",
            "\ttab\tsep\t\n",
            "abcabcabc",
            "needleatstartneedleatend",
        ];
        for text in fixtures {
            // 含 `\r`/`\n` 的查询自 P257 起按换行单元跨行匹配（可命中 CRLF/异体
            // 行界），不再是下面这份逐字符原始字节参照能描述的语义；多行档的
            // 同源对拍见 `replace_all_follows_find_all_across_every_eol_form`。
            for query in ["a", "aa", "ab", "中", "中文", "🚀", "needle", "zz"] {
                for replacement in ["", "X", "XY长", "ab"] {
                    for cs in [true, false] {
                        assert_eq!(
                            replace_all(text, query, replacement, cs),
                            replace_all_vecchar_reference(text, query, replacement, cs),
                            "不一致: text={text:?} query={query:?} repl={replacement:?} cs={cs}"
                        );
                    }
                }
            }
        }
    }

    /// 字面替换的命中必须是查找命中表的**非重叠贪心子集**：查询里的换行
    /// 单元可命中 CRLF/孤立 CR/异体行界；原文里没被替换的行界逐字节保留。
    #[test]
    fn replace_all_follows_find_all_across_every_eol_form() {
        let line_breaks = [
            "\n", "\r", "\r\n", "\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}",
        ];
        for sep in line_breaks {
            let text = format!("left{sep}right");
            for query in ["\n", "\r", "\r\n"] {
                let hits = find_all(&text, query, true);
                assert_eq!(hits.len(), 1, "查找先命中：sep={sep:?} query={query:?}");
                let (out, n) = replace_all(&text, query, "X", true);
                assert_eq!(
                    n, 1,
                    "替换数必须等于查找命中数：sep={sep:?} query={query:?}"
                );
                assert_eq!(
                    out, "leftXright",
                    "只换命中的换行单元，不动两侧：sep={sep:?}"
                );
            }
        }

        // 不重叠贪心：查询 `a\nb` 在 `a\nb\na\nb` 有两处，替换后得到 `X\nX`。
        let text = "a\nb\na\nb";
        let hits = find_all(text, "a\nb", true);
        assert_eq!(hits.len(), 2);
        assert_eq!(replace_all(text, "a\nb", "X", true), ("X\nX".to_owned(), 2));
    }

    /// 反方向：查询自身含异体行界时，显示侧结构性 0 命中；替换（普通/整词/文档）
    /// 也必须一个字节都不改，不得让原始字节窗口替用户改掉文档。
    #[test]
    fn exotic_break_in_query_never_replaces_when_find_is_empty() {
        for sep in ["\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}"] {
            for wrap in [("", ""), ("(", ")")] {
                let text = format!("{}a{sep}b{}", wrap.0, wrap.1);
                let query = format!("a{sep}b");
                let doc = Document::from_str(&text);
                assert!(
                    find_all(&text, &query, true).is_empty(),
                    "夹具：查询含异体行界在显示侧应 0 命中：sep={sep:?}"
                );
                assert_eq!(replace_all(&text, &query, "X", true), (text.clone(), 0));
                assert_eq!(
                    replace_all_word(&text, &query, "X", true),
                    (text.clone(), 0)
                );
                assert_eq!(
                    replace_all_document(&doc, &query, "X", true),
                    (text.clone(), 0)
                );
            }
        }
    }

    /// 文档路径对拍：跨异体行界的查询能被 `replace_all_document` 真正换掉，
    /// 未命中的异体行界保留原字节；整词档沿用相同 token 口径。
    #[test]
    fn document_replace_handles_exotic_breaks_like_find_all() {
        let text = "a\u{2028}X\u{2029}Y\u{000B}Z";
        let query = "X\nY";
        let doc = Document::from_str(text);
        assert_eq!(
            find_all_document(&doc, query, true).len(),
            1,
            "夹具：显示侧应命中"
        );
        assert_eq!(
            replace_all_document(&doc, query, "Q\nR", true),
            ("a\u{2028}Q\nR\u{000B}Z".to_owned(), 1),
            "只替换命中的 X+PS+Y，前后其他异体行界保持原字节"
        );
        assert_eq!(
            replace_all_word(text, query, "Q", true),
            ("a\u{2028}Q\u{000B}Z".to_owned(), 1),
            "整词档跨行命中同样保留并替换"
        );
    }

    /// 「替换当前」的整段核验：选区含真实异体行界、查询用 `\n` 书写时，
    /// 查找可命中；核验必须复用 token 口径认定它确实是整段命中。
    #[test]
    fn literal_matches_whole_text_accepts_token_equal_exotic_separator() {
        for sep in ["\u{000B}", "\u{2028}", "\u{2029}", "\r\n", "\n"] {
            let selected = format!("left{sep}right");
            assert!(
                literal_matches_whole_text(&selected, "left\nright", true),
                "真实选区 {sep:?} 应由换行查询整段匹配"
            );
            assert!(literal_matches_whole_text(&selected, "LEFT\nRIGHT", false));
        }
        assert!(!literal_matches_whole_text(
            "left\nright",
            "left\nright ",
            true
        ));
        assert!(!literal_matches_whole_text("left\nright", "left", true));
        assert!(!literal_matches_whole_text(
            "a\u{2028}b",
            "a\u{2028}b",
            true
        ));
    }

    #[test]
    fn replace_all_greedy_leftmost_semantics_are_pinned() {
        // 最左优先 + 命中后整体跳过查询长度（不重叠）：
        // "aaaa" 替换 "aa" → 两处；"aaa" → 一处 + 尾部残余
        assert_eq!(replace_all("aaaa", "aa", "b", true), ("bb".to_owned(), 2));
        assert_eq!(replace_all("aaa", "aa", "b", true), ("ba".to_owned(), 1));

        // 多字节字符不被切坏：emoji 与中文夹着的命中原样保留其余字符
        assert_eq!(
            replace_all("🚀中🚀", "中", "", true),
            ("🚀🚀".to_owned(), 1)
        );
        assert_eq!(
            replace_all("中文内容", "内容", "text", true),
            ("中文text".to_owned(), 1)
        );

        // 不区分大小写时 ASCII 折叠、非 ASCII 精确：İ(U+0130) 与 ı(U+0131)
        // 都不折叠为 i，只有 'i' 和 'I' 两处命中
        assert_eq!(replace_all("İiIı", "i", "X", false), ("İXXı".to_owned(), 2));
    }

    #[test]
    fn replace_all_document_matches_replace_all_exactly() {
        let fixtures = [
            "",
            "single line no newline",
            "foo bar foo\nbar foo\n",
            "a\r\nb\r\nc",
            "x\r\ny\nz\rw",
            "中文中文\n🚀🚀中\n",
            "aaaa aa\naa",
        ];
        for text in fixtures {
            let doc = Document::from_str(text);
            // Document 路径的既定语义含行尾归一：对拍基准用同口径归一后
            // 的查询（EOL 无关查询归一为恒等，等价性不受影响）
            let eol = doc.line_ending();
            for query in ["a", "aa", "foo", "中", "🚀", "\r\n", "zz"] {
                for cs in [true, false] {
                    assert_eq!(
                        replace_all_document(&doc, query, "X", cs),
                        replace_all(text, &eol.normalize(query), "X", cs),
                        "不一致: text={text:?} query={query:?} cs={cs}"
                    );
                }
            }
        }
        // 空查询 no-op：返回全文与 0 次
        let doc = Document::from_str("hello\nworld");
        assert_eq!(
            replace_all_document(&doc, "", "X", true),
            (doc.to_text(), 0)
        );
    }

    /// O-15b：输出**容量提示**不得改变结果，且两个分支都要走到。
    ///
    /// 既有对拍用例的替换串一律不短于查询（`"X"` / `"<R>"`），只走「预容量」
    /// 那一支；「替换更短甚至删空 → 不预容量」这一支此前从未与 `replace_all`
    /// 对拍过。本条把两个方向一起钉住（结果必须与朴素实现逐字节相同）。
    #[test]
    fn replace_all_document_capacity_branches_match_plain_replace() {
        let fixtures = ["", "aaaa aa\naa", "中文中文\n🚀🚀中\n", "x\r\ny\nz\rw"];
        for text in fixtures {
            let doc = Document::from_str(text);
            let eol = doc.line_ending();
            for (query, repl) in [
                ("a", "aaaaaa"), // 变长 → 预容量支
                ("aa", "X"),     // 变短 → 不预容量支
                ("中文", ""),    // 整篇删空 → 不预容量支（预置会白占全文大小）
                ("\r\n", "|"),   // 行界相关 + 变短
            ] {
                for cs in [true, false] {
                    assert_eq!(
                        replace_all_document(&doc, query, repl, cs),
                        replace_all(text, &eol.normalize(query), repl, cs),
                        "不一致: text={text:?} query={query:?} repl={repl:?} cs={cs}"
                    );
                }
            }
        }
    }

    #[test]
    fn replace_all_document_matches_on_random_texts() {
        for seed in [2u64, 0xFEED_FACE, 98765] {
            let text = pseudo_random_text(seed, 20_000);
            let doc = Document::from_str(&text);
            for query in ["a", "ab", "c\n", "中", "xx", "a\r", "🚀"] {
                let (streamed, n_streamed) = replace_all_document(&doc, query, "<R>", false);
                let (plain, n_plain) =
                    replace_all(&text, &doc.line_ending().normalize(query), "<R>", false);
                assert_eq!(streamed, plain, "seed={seed} query={query:?}");
                assert_eq!(n_streamed, n_plain);
            }
        }
    }

    #[test]
    fn replace_all_document_normalizes_query_and_replacement_eol() {
        // 行尾归一（P26「替换当前」同口径下沉）：CRLF 文档上跨行查询
        // 找得到（旧实现纯字节匹配恒零命中——查找侧归一、替换侧不归一
        // 的「找得到换不掉」）；替换文本里的 \n 改写为主导行尾，
        // 不再在结果里制造混合行尾。
        let doc = Document::from_str("a\r\nX\r\nb\r\nX\r\nb");
        let (out, n) = replace_all_document(&doc, "X\nb", "Y\nZ", true);
        assert_eq!(n, 2);
        assert_eq!(out, "a\r\nY\r\nZ\r\nY\r\nZ");
        // 反向：LF 文档上 \r\n 形式的查询同样命中 LF 换行单元
        let doc = Document::from_str("a\nX\nb");
        let (out, n) = replace_all_document(&doc, "X\r\nb", "Y", true);
        assert_eq!(n, 1);
        assert_eq!(out, "a\nY");
    }

    #[test]
    fn replace_all_document_hits_across_chunk_boundaries() {
        // 单行远超 ropey 存储块：把命中串放到一串不同偏移上，
        // 无论块边界落在命中的哪个位置（前缀/中间/后缀跨块）都必须命中
        let needle = "needle";
        let total = 60_000usize;
        let mut offset = 0usize;
        while offset + needle.len() <= total - 100 {
            let mut text = String::with_capacity(total);
            text.push_str(&"x".repeat(offset));
            text.push_str(needle);
            text.push_str(&"y".repeat(total - offset - needle.len()));
            let doc = Document::from_str(&text);
            let (out, n) = replace_all_document(&doc, needle, "NEEDLE", true);
            assert_eq!(n, 1, "offset={offset} 应恰有一处命中");
            let mut expected = String::with_capacity(total);
            expected.push_str(&"x".repeat(offset));
            expected.push_str("NEEDLE");
            expected.push_str(&"y".repeat(total - offset - needle.len()));
            assert_eq!(out, expected, "offset={offset} 替换结果不一致");
            offset += 511; // 步长取奇数，覆盖相对块边界的全部相位
        }
    }

    /// 跨块命中的**字符档**孪生格（M10b）：上一格 `replace_all_document_hits_across_chunk_boundaries`
    /// 用 `case_sensitive=true`，走的是字节档，残段留的是 `folded.len()-1` 字节——
    /// 那条公式在字符档下**不够长**：三个 ASCII 查询字符可以命中 9 字节的
    /// `U+212A ×3`，块边界落在窗口中间时，留少了就把一个命中切成两半。
    /// ⇒ [`LiteralQuery::tail_reserve`] 的 4×字符数上界有看守，不是随手写的保守值。
    ///
    /// ⚠️ 夹具必须是**三个**字符：两字符的窗口只需要携带 1 个字符，而 carry 恒结束于
    /// 字符边界，`snap 回边界`那一步会顺手把整个尾字符留下 ⇒ 旧公式照样全绿
    /// （第 306 轮先用 2 字符夹具探针 PROBE-TAIL 实测过：七格全绿＝假守卫）。
    /// ⚠️ 命中还要**密到足以撞上块边界**：块约 984 字节，一个 9 字节的窗口随机摆放
    /// 几十个只有 ~0.9% 概率被边界切开 ⇒ 改成"每 989 字节放一个窗口"，周期与块长互质，
    /// 60 个单元把所有相位都覆盖一遍（探针实测这才是有牙的夹具）。
    #[test]
    fn replace_all_document_hits_across_chunks_in_the_char_arm() {
        let query = "kkk"; // 3 个 ASCII 字节，命中的却是 9 字节的 Kelvin 异体
        let hay = "\u{212A}\u{212A}\u{212A}";
        let units = 6_000usize;
        // 10 字节一个窗口簇：块边界（约 984 字节）几乎必然落在某个窗口**中间**，
        // 而"落在窗口后半"正是残段留少了的丢命中形状。稀疏摆放（每 989 字节一个）
        // 实测探针全绿＝相位撞不上，夹具白写。
        let text = format!("{hay}x").repeat(units);
        let doc = Document::from_str(&text);
        assert!(
            doc.chunks().count() > 20,
            "夹具前提：正文要真的被切成多块，否则跨块无从谈起"
        );
        let (out, n) = replace_all_document(&doc, query, "KKK", false);
        assert_eq!(
            n, units,
            "每个 Kelvin 三元组都要被替换，块边界落在窗口里也不许丢"
        );
        let expected = "KKKx".repeat(units);
        assert_eq!(out, expected, "整篇结果逐字节相同");
    }

    #[test]
    fn replace_all_document_query_longer_than_chunk_still_works() {
        // 查询比单个存储块还长的极端情况：残段缓冲必须能攒到完整窗口
        let query = "Q".repeat(9_000);
        let mut text = "a".repeat(20_000);
        text.push_str(&query);
        text.push_str(&"b".repeat(20_000));
        let doc = Document::from_str(&text);
        let (out, n) = replace_all_document(&doc, &query, "HIT", true);
        assert_eq!(n, 1);
        assert_eq!(
            out,
            format!("{}HIT{}", "a".repeat(20_000), "b".repeat(20_000))
        );
    }

    // ---------- P70 正则查找/替换 ----------

    #[test]
    fn regex_find_maps_line_col_and_multiline_span() {
        // CRLF 文档：命中含跨行（\r\n 计 1 字符，P26 选区跨度口径）
        let text = "foo 1\r\nbar 22\r\nfoo 333";
        let hits = find_all_regex(text, r"\d+", false).expect("合法模式");
        assert_eq!(
            hits,
            vec![
                MatchPos {
                    line: 0,
                    col: 4,
                    len_chars: 1
                },
                MatchPos {
                    line: 1,
                    col: 4,
                    len_chars: 2
                },
                MatchPos {
                    line: 2,
                    col: 4,
                    len_chars: 3
                },
            ]
        );

        // 跨行命中：\r\n 计 1，行号推进、列号回行首
        // （'1' + '\r\n'单元 + 'bar' = 5 字符）
        let hits = find_all_regex(text, r"1\r\nbar", false).expect("合法模式");
        assert_eq!(
            hits,
            vec![MatchPos {
                line: 0,
                col: 4,
                len_chars: 5
            }]
        );
    }

    #[test]
    fn regex_case_flag_and_invalid_pattern() {
        let text = "Foo foo FOO";
        assert_eq!(find_all_regex(text, "foo", false).unwrap().len(), 3);
        assert_eq!(find_all_regex(text, "foo", true).unwrap().len(), 1);

        // 非法模式 → Err 带引擎错误信息（调用方直接展示）
        let err = find_all_regex(text, "(unclosed", true).unwrap_err();
        assert!(!err.is_empty());

        assert!(compile_regex("(?i)ok", true).is_ok());
    }

    #[test]
    fn regex_replace_expands_capture_groups() {
        // $1 组引用：日期重排
        let text = "2026-08-25 2026-01-02";
        let (out, n) =
            replace_all_regex(text, r"(\d{4})-(\d{2})-(\d{2})", "$3/$2/$1", true).unwrap();
        assert_eq!(out, "25/08/2026 02/01/2026");
        assert_eq!(n, 2);

        // 零命中：原文返回、次数 0
        let (out, n) = replace_all_regex(text, "zzz", "x", true).unwrap();
        assert_eq!(n, 0);
        assert_eq!(out, text);

        // 非法模式 → Err
        assert!(replace_all_regex(text, "[", "x", true).is_err());
    }

    #[test]
    fn filter_whole_word_checks_both_boundaries() {
        // 词字符包围的命中剔除；行首/行尾/标点边界保留；下划线算词字符
        let doc = Document::from_str("cat concat scat cat_\ncat");
        let hits = find_all_document(&doc, "cat", true);
        assert_eq!(hits.len(), 5);
        let words = filter_whole_word(&doc, hits);
        // 独立的 cat：行 0 首位与行 1；cat_ 的 cat 后随下划线（词字符）剔除
        assert_eq!(
            words,
            vec![
                MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 3
                },
                MatchPos {
                    line: 1,
                    col: 0,
                    len_chars: 3
                },
            ]
        );
        // 行尾命中：后边界 = 行尾，保留
        let doc = Document::from_str("x cat");
        assert_eq!(
            filter_whole_word(&doc, find_all_document(&doc, "cat", true)),
            vec![MatchPos {
                line: 0,
                col: 2,
                len_chars: 3
            }]
        );
    }

    /// **参考实现**（O-12 等价性对拍的基准）：每个命中都把整行物化成
    /// `Vec<char>`，成本 O(命中数 × 行长)。语义与正式实现同规——行内容按
    /// **行界全集**截断。⚠️ 它起初照抄的是改前实现（只截 `\n`/`\r`），而那
    /// 一版在「查询以行界结尾 + 异体行界收尾行」上把跨行命中判成行内命中而
    /// 丢掉；照抄它当基准会把缺陷钉成规格，故一并纠正。
    fn filter_whole_word_naive(doc: &Document, hits: Vec<MatchPos>) -> Vec<MatchPos> {
        hits.into_iter()
            .filter(|hit| {
                let content: Vec<char> = doc
                    .line_str(hit.line)
                    .chars()
                    .take_while(|&c| !is_line_break(c))
                    .collect();
                let end = hit.col + hit.len_chars;
                if end > content.len() {
                    return true; // 跨行命中：保留
                }
                let before_ok = hit.col == 0 || !is_word_char(content[hit.col - 1]);
                let after_ok = end == content.len() || !is_word_char(content[end]);
                before_ok && after_ok
            })
            .collect()
    }

    /// O-12 的语义钉：穷尽边界表上，「按行游标复用的新实现」「改前的朴素
    /// 实现」「`&str` 孪生 `filter_whole_word_text`」三方逐点相等。
    #[test]
    fn filter_whole_word_agrees_with_naive_reference_and_str_twin() {
        use crate::find_in_files::filter_whole_word_text;
        // 每条形如 (文本, 查询)：行界形态 × 邻字符形态 的笛卡尔覆盖
        let cases: &[(&str, &str)] = &[
            // 行首 / 行尾 / 行中间
            ("cat", "cat"),
            ("cat dog", "cat"),
            ("dog cat", "cat"),
            ("dog cat dog", "cat"),
            ("concat catalog", "cat"),
            ("cat concat scat cat_\ncat", "cat"),
            // 行尾形态：LF / CRLF / 孤立 CR / 无行尾 / 末行为空
            ("cat\r\ncat dog\r\n", "cat"),
            ("cat\rcat dog\r", "cat"),
            ("cat\ncat\n", "cat"),
            // VT/FF/NEL/LS/PS 结尾：Document 版把该行界字符留在 content 里，
            // &str 孪生的 content 不含它——两种形状必须得出同一结论
            ("cat\u{000B}xcat", "cat"),
            ("cat\u{000C}cat", "cat"),
            ("cat\u{0085}cat", "cat"),
            ("cat\u{2028}cat", "cat"),
            ("cat\u{2029}cat", "cat"),
            // 邻字符类别：标点 / 空白 / 下划线 / CJK（词字符）/ emoji（非词字符）
            ("(cat)-cat.", "cat"),
            ("_cat cat_", "cat"),
            ("中cat cat中", "cat"),
            ("\u{1F680}cat cat\u{1F680}", "cat"),
            ("  cat  ", "cat"),
            // 大小写折叠命中本体（边界判定与大小写无关）
            ("Cat CAT cat", "cat"),
            // 重叠命中窗口
            ("aaaa aa\naa", "aa"),
            // 跨行命中（查询含 \n → len_chars 含行界单元，end 越过行内容）
            ("cat\ncat", "t\nc"),
            ("cat\r\ndog", "t\nd"),
            ("cat\rcat", "t\nc"),
            // 查询以行界结尾 + 行以异体行界收尾：行内容若留着那个行界字符，
            // end 恰等于 content.len()，跨行判定失手（两边形不成同一结论）
            ("xa\u{000B}y", "a\n"),
            // 空行 / 空文档
            ("\n\ncat", "cat"),
            ("", "cat"),
        ];
        for (text, query) in cases {
            let doc = Document::from_str(text);
            for cs in [true, false] {
                let hits = find_all_document(&doc, query, cs);
                assert_eq!(hits, find_all(text, query, cs), "命中表 {text:?}");
                let fast = filter_whole_word(&doc, hits.clone());
                assert_eq!(
                    fast,
                    filter_whole_word_naive(&doc, hits.clone()),
                    "新实现偏离改前语义: text={text:?} query={query:?} cs={cs}"
                );
                assert_eq!(
                    fast,
                    filter_whole_word_text(text, hits),
                    "与 &str 孪生口径分叉: text={text:?} query={query:?} cs={cs}"
                );
            }
        }
    }

    #[test]
    fn filter_whole_word_keeps_cross_line_hits_and_ignores_hit_order() {
        // 跨行命中（end > 行内容长度）一律保留：真实命中（查询含 \n）…
        let doc = Document::from_str("cat\ncat");
        let hits = find_all_document(&doc, "t\nc", true);
        assert_eq!(
            hits,
            vec![MatchPos {
                line: 0,
                col: 2,
                len_chars: 3
            }]
        );
        assert_eq!(filter_whole_word(&doc, hits.clone()), hits);
        // …与手工构造的越界命中同口径（end 恰等于行内容是「行尾」，不是越界）
        assert_eq!(
            filter_whole_word(
                &doc,
                vec![
                    MatchPos {
                        line: 0,
                        col: 1,
                        len_chars: 3
                    }, // end=4 > 3：跨行
                    MatchPos {
                        line: 0,
                        col: 0,
                        len_chars: 3
                    }, // end=3 = 行尾：保留
                    MatchPos {
                        line: 0,
                        col: 0,
                        len_chars: 2
                    }, // end=2 < 3：后邻 't' 为词字符 → 剔除
                ]
            ),
            vec![
                MatchPos {
                    line: 0,
                    col: 1,
                    len_chars: 3
                },
                MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 3
                },
            ],
            "越界命中保留、行尾命中保留、词内命中剔除"
        );

        // 乱序命中表：行号一变就重建缓冲，结果与有序输入同集合（口径不依赖顺序）
        let doc = Document::from_str("cat concat\ncat\ndog cat");
        let hits = find_all_document(&doc, "cat", true);
        let kept_asc = filter_whole_word(&doc, hits.clone());
        let mut rev = hits.clone();
        rev.reverse();
        let mut kept_rev = filter_whole_word(&doc, rev);
        kept_rev.sort_by_key(|h| (h.line, h.col));
        assert_eq!(
            kept_asc,
            vec![
                MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 3
                },
                MatchPos {
                    line: 1,
                    col: 0,
                    len_chars: 3
                },
                MatchPos {
                    line: 2,
                    col: 4,
                    len_chars: 3
                },
            ]
        );
        assert_eq!(kept_asc, kept_rev, "乱序输入不得改变过滤结果");
    }

    #[test]
    fn filter_whole_word_materializes_each_hit_line_once() {
        // 成本形状契约（非耗时）：命中数 ≫ 命中行数时，行内容缓冲只按
        // **行**物化。改前每个命中物化整行两遍（整行 String + Vec<char>），
        // 本用例的计数会是 202 而非 2——断言与机器性能无关。
        let text = format!("{}cat dog\ncat\n", "cat ".repeat(200));
        let doc = Document::from_str(&text);
        let hits = find_all_document(&doc, "cat", true);
        assert_eq!(hits.len(), 202, "前提：201 个命中挤在同一个长行上");

        WHOLE_WORD_LINE_BUILDS.with(|c| c.set(0));
        let kept = filter_whole_word(&doc, hits.clone());
        let builds = WHOLE_WORD_LINE_BUILDS.with(|c| c.get());

        assert_eq!(
            builds, 2,
            "命中只分布在 2 行 → 只物化 2 次（改前为 202 次）"
        );
        assert_eq!(kept.len(), 202, "全部命中各自独立成词，都应保留");
        assert_eq!(kept, filter_whole_word_naive(&doc, hits), "省钱不改语义");
    }

    #[test]
    fn replace_all_word_respects_boundaries() {
        // 词内命中不替换（concat 内部的 cat 前邻 n，非词边界）；
        // 文首独立词替换
        let (out, n) = replace_all_word("cat concat scat", "cat", "dog", true);
        assert_eq!((out.as_str(), n), ("dog concat scat", 1));
        // 标点/行尾边界保留命中
        let (out, n) = replace_all_word("(cat), cat", "cat", "dog", true);
        assert_eq!((out.as_str(), n), ("(dog), dog", 2));
        // 与 find_all + filter_whole_word 的命中序列对拍（不重叠语义一致）
        for text in ["aa a aa", "aaa", "aaba", "cat concat cat cat"] {
            let doc = Document::from_str(text);
            let hits = filter_whole_word(&doc, find_all_document(&doc, "cat", true));
            let expected = hits.len();
            let (_, n) = replace_all_word(text, "cat", "X", true);
            assert_eq!(n, expected, "text={text:?}");
        }
    }

    /// P222：整词替换的数量必须等于「整词过滤器保留的命中里，贪心取出的
    /// 非重叠子集」——条上看到几处（能同时换的）就换几处。用小字母表
    /// {a, ., 空格, \n} 穷举文本（长度 0..=4）× 查询（长度 1..=2）跑一遍：
    /// 当初正是这条没测，1306 例单向分叉（全部含换行的查询：显示 N 处命中、
    /// 替换 0 处）才能活到审计那天。
    ///
    /// 为什么要先做「非重叠」折算而不是直接比命中数：`find_all` 有意保留
    /// 重叠命中（起点前进 1，O-11 钉过的契约），而一次替换会吃掉后一个重叠
    /// 命中的立足点——`"..."` 查 `".."` 保留 2 处却只能换 1 处，这是正确的。
    /// 既有 `replace_all_word_respects_boundaries` 的对拍只喂单行、不重叠的
    /// 查询，两类岔路都测不到。
    #[test]
    fn whole_word_replace_all_matches_the_filter_on_every_small_case() {
        const ALPHA: [char; 4] = ['a', '.', ' ', '\n'];
        let enumerate = |len: usize| -> Vec<String> {
            (0..4u32.pow(len as u32))
                .map(|code| {
                    let mut rest = code;
                    let mut s = String::new();
                    for _ in 0..len {
                        s.push(ALPHA[(rest % 4) as usize]);
                        rest /= 4;
                    }
                    s
                })
                .collect()
        };
        let texts: Vec<String> = (0..=4).flat_map(enumerate).collect();
        let queries: Vec<String> = (1..=2).flat_map(enumerate).collect();
        let mut loaded = 0usize;
        for text in &texts {
            let doc = Document::from_str(text);
            for query in &queries {
                let kept = filter_whole_word(&doc, find_all(text, query, true));
                // 贪心折算成非重叠子集（本字母表全为 1 字节字符，故
                // line_to_char + col 就是字符偏移）
                let mut expected = 0usize;
                let mut free_from = 0usize;
                for h in &kept {
                    let start = doc.line_to_char(h.line) + h.col;
                    if start >= free_from {
                        expected += 1;
                        free_from = start + h.len_chars;
                    }
                }
                let (out, n) = replace_all_word(text, query, "X", true);
                assert_eq!(
                    n,
                    expected,
                    "文本 {text:?} 查询 {query:?}：过滤器保留 {} 处（非重叠 {expected} 处），替换了 {n} 处",
                    kept.len()
                );
                if n > 0 {
                    // 数量对了还得真的换了东西（防空转）
                    assert!(
                        out.contains('X'),
                        "文本 {text:?} 查询 {query:?}：n={n} 却没写入替换串"
                    );
                    loaded += 1;
                }
            }
        }
        assert!(
            loaded > 500,
            "自检：这批组合里必须有足够多真的发生替换，否则整条用例是空转（实际 {loaded}）"
        );
    }

    /// P372（池 ⑧）：整词替换的「跨行」判据必须与显示侧**同一份**。
    ///
    /// 异体行界字符（VT/FF/NEL/LS/PS）在查询侧按**普通字符**处理（[`query_tokens`]
    /// 里那条有意裁决），于是这类查询在显示侧结构性 0 命中；而 `replace_all_word`
    /// 那半把「是否跨行」判成了行界**全集** ⇒ 整词边界检查被一并跳过，面板写着
    /// 「无匹配」、按全部替换却报「已替换 N 处」并真的改掉文档——正是 P257 那条
    /// 不变式（替换数不得超过面板显示数）剩下的那一角。
    #[test]
    fn whole_word_replace_with_exotic_break_does_not_outnumber_the_panel() {
        let text = "xa\u{000B}by\n";
        let query = "a\u{000B}b";
        let doc = Document::from_str(text);
        // 夹具自证：显示侧结构性 0 命中（查询里的 VT 在文本侧被折成 Newline 单元）
        let hits = find_all(text, query, true);
        assert!(
            hits.is_empty(),
            "夹具：含异体行界的查询面板应 0 命中，实际 {hits:?}"
        );
        let kept = filter_whole_word(&doc, hits);
        assert!(kept.is_empty(), "夹具：整词过滤器同样 0 命中");

        let (out, n) = replace_all_word(text, query, "X", true);
        assert_eq!(n, 0, "面板 0 处的整词查询不得替换任何东西（改前实测 n=1）");
        assert_eq!(out, text, "一个字节都不该动");

        // 反面对照：真跨行查询（含 `\n`）仍走「跨行命中一律保留」，P222 那半没被改弱
        let ml_text = "xa\nby\n";
        let ml_doc = Document::from_str(ml_text);
        let ml_kept = filter_whole_word(&ml_doc, find_all(ml_text, "a\nb", true));
        assert_eq!(
            ml_kept.len(),
            1,
            "夹具：跨行命中应保留（行内边界语义不适用）"
        );
        let (ml_out, ml_n) = replace_all_word(ml_text, "a\nb", "X", true);
        assert_eq!(ml_n, 1, "两侧同为 1 才叫一致");
        assert_eq!(ml_out, "xXy\n", "且真的换了（防空转）");
    }

    /// P257：**查找面板显示的命中数**与**全部替换报告的次数**必须同源。
    ///
    /// 两件事在用户眼前是同一句话——「找到 N 处」与「替换了 N 处」——所以它们
    /// 结构性相等才可信。改前的实测背离（9 格，见本轮台账）：查询含字面 `\r`
    /// 时显示侧恒 0（`query_is_multiline` 只认 `\n` ⇒ 走单行路径，而行内容里
    /// 不可能有 `\r`），替换侧却先 `eol.normalize(query)` 把那个 `\r` 改写成本
    /// 文档主导换行 ⇒ 凭空造出命中。LF 文档 `a\nb\nc\na\nb\n` 以 Find=`\r`、
    /// Replace=`X` 实得 `aXbXcXaXbX`：**面板写着无匹配，整篇行尾却被删光**。
    ///
    /// ## 为什么不是简单两边比个数
    /// 面板列的是**可跳转的位置**，替换天然是**非重叠改写**：查询 `"aa"` 打在
    /// `"aaaa"` 上面板给 3 处（位置 0/1/2 都能跳），替换只吃 2 处。所以真不变式
    /// 是「替换数 == 面板命中表贪心取出的非重叠子集大小」——与 P222 那条穷举
    /// 对拍同款折算。又因贪心折算要按**字符**偏移算跨度，而行界在 CRLF 文档里
    /// 占 2 字符、在 token 跨度里只计 1（`len_chars` 的既定口径，见
    /// [`MultiLineScanner::push_token`]），故折算只对 LF / CR 两家精确；CRLF 家
    /// 与混行尾文档退而断**方向**：替换绝不得超过面板显示数——那正是
    /// 「面板说无匹配、文档却被改掉」的形状，也是本条要防的那个回归。
    #[test]
    fn find_panel_count_equals_replace_all_count() {
        // 把面板命中表贪心折算成非重叠子集大小（P222 同款算法）
        let greedy = |doc: &Document, hits: &[MatchPos]| -> usize {
            let mut n = 0usize;
            let mut free_from = 0usize;
            for h in hits {
                let start = doc.line_to_char(h.line) + h.col;
                if start >= free_from {
                    n += 1;
                    free_from = start + h.len_chars;
                }
            }
            n
        };
        let enumerate = |alphabet: &[char], len: usize| -> Vec<String> {
            let n = alphabet.len() as u32;
            (0..n.pow(len as u32))
                .map(|code| {
                    let mut rest = code;
                    let mut s = String::new();
                    for _ in 0..len {
                        s.push(alphabet[(rest % n) as usize]);
                        rest /= n;
                    }
                    s
                })
                .collect::<Vec<_>>()
        };
        // 三家各自齐行尾（CRLF 由 LF 家族整串改写而来，不含裸 \r）
        let mut texts: Vec<(&str, String)> = Vec::new();
        for len in 0..=4 {
            for t in enumerate(&['a', 'b', '\n'], len) {
                texts.push(("LF", t.clone()));
                texts.push(("CRLF", t.replace('\n', "\r\n")));
            }
            for t in enumerate(&['a', 'b', '\r'], len) {
                texts.push(("CR", t));
            }
        }
        let queries = [
            "a", "ab", "\n", "\r", "\n\n", "\r\n", "a\n", "a\r", "a\r\n", "\ra", "b\n",
        ];
        let mut n_cells = 0usize;
        // 改前必然翻红的格：齐行尾文档 + 含 \r 的查询 + 真的有替换发生
        let mut cr_query_replaced = 0usize;
        for (style, text) in &texts {
            let doc = Document::from_str(text);
            let eol = doc.line_ending();
            // 行界占 1 字符时贪心折算精确（LF / CR 两家）
            let exact = *style == "LF" || *style == "CR";
            for query in &queries {
                for cs in [true, false] {
                    // 显示路径（view/scans.rs:129-131）：unescape 后**不**归一；
                    // 非整词看裸命中表，整词看过滤器保留的那部分
                    let hits = find_all_document(&doc, query, cs);
                    let shown = hits.len();
                    let hits_word = filter_whole_word(&doc, find_all_document(&doc, query, cs));
                    let shown_word = hits_word.len();
                    // 替换路径·非整词（core 内部自行归一查询）
                    let (_, n_plain) = replace_all_document(&doc, query, "X", cs);
                    // 替换路径·整词（update/find.rs 先归一再走 &str 版）
                    let (_, n_word) = replace_all_word(text, &eol.normalize(query), "X", cs);
                    if exact {
                        assert_eq!(
                            n_plain,
                            greedy(&doc, &hits),
                            "{style} 文本 {text:?} 查询 {query:?} cs={cs}：非整词替换数 != 面板命中贪心折算"
                        );
                        assert_eq!(
                            n_word,
                            greedy(&doc, &hits_word),
                            "{style} 文本 {text:?} 查询 {query:?} cs={cs}：整词替换数 != 面板整词命中贪心折算"
                        );
                    }
                    assert!(
                        n_plain <= shown,
                        "{style} 文本 {text:?} 查询 {query:?} cs={cs}：面板 {shown} 处却替换了 {n_plain} 处——\
                         替换不得超过面板显示数（P257 的形状）"
                    );
                    assert!(
                        n_word <= shown_word,
                        "{style} 文本 {text:?} 查询 {query:?} cs={cs}：面板整词 {shown_word} 处却整词替换了 {n_word} 处"
                    );
                    if query.contains('\r') && n_plain > 0 {
                        cr_query_replaced += 1;
                    }
                    n_cells += 1;
                }
            }
        }
        assert!(n_cells > 2000, "自检：组合数只有 {n_cells}，穷举没跑起来");
        assert!(
            cr_query_replaced > 20,
            "自检：含 \\r 的查询必须真的在齐行尾文档上产生替换（实际 {cr_query_replaced} 格），\
             否则本用例对 P257 那格背离已经失去判别力"
        );

        // ---- 混行尾：只防危险方向（欠替换另有登记，见台账 §2）----
        for text in ["a\nb\nc\na\nb\rc\ra\nb", "\r", "a\r\nb\rc", "x\ny\rz\n"] {
            let doc = Document::from_str(text);
            let eol = doc.line_ending();
            for query in &queries {
                let shown = find_all_document(&doc, query, true).len();
                let shown_word =
                    filter_whole_word(&doc, find_all_document(&doc, query, true)).len();
                let (_, n_plain) = replace_all_document(&doc, query, "X", true);
                let (_, n_word) = replace_all_word(text, &eol.normalize(query), "X", true);
                assert!(
                    shown >= n_plain && shown_word >= n_word,
                    "混行尾文本 {text:?} 查询 {query:?}：面板 {shown}/{shown_word} 处却替换了 \
                     {n_plain}/{n_word} 处——绝不允许替换比面板显示的更多"
                );
            }
        }
    }

    #[test]
    fn regex_replace_propagates_runtime_errors_instead_of_panic() {
        // fancy-regex 存在编译期拦不住的运行期错误（回溯超限，默认上限
        // 100 万步）。替换路径必须上抛 Err 而非 panic——旧实现走
        // replace_all（内部 unwrap），在 UI 线程调用即整应用崩溃。
        // 触发构造取自 fancy-regex 官方超限用例的模式加长文本：歧义
        // 分割（a/b/ab）无法被引擎专项优化消除，120 字节即确定性触限
        // （实测约 17ms，耗时被封顶）。
        let text = "ab".repeat(60);
        let err = replace_all_regex(&text, "(a|b|ab)*(?>c)", "x", true).unwrap_err();
        assert!(!err.is_empty());
        // 查找路径同一口径：运行期错误同样上抛，不静默吞
        assert!(find_all_regex(&text, "(a|b|ab)*(?>c)", true).is_err());
    }

    #[test]
    fn expand_regex_at_expands_zero_width_match_in_place() {
        // 零宽命中按位置展开：$0 引用整段命中、空匹配也能展开
        assert_eq!(
            expand_regex_at("abc", 1, "b*", "[${0}]", true).unwrap(),
            "[b]"
        );
        assert_eq!(expand_regex_at("abc", 1, "x*", "Y", true).unwrap(), "Y");
        // 组引用与常规命中同样可用
        assert_eq!(
            expand_regex_at("a1b", 0, r"a(\d)", "<$1>", true).unwrap(),
            "<1>"
        );
        // 行窗口内首个匹配不在命中位置：显式报错而非静默错位展开
        assert!(expand_regex_at("abc", 1, "c", "Y", true).is_err());
    }

    #[test]
    fn regex_multiline_mode_documented_via_inline_flags() {
        // ^ $ 默认只锚文本首尾；逐行锚定用 (?m) 内联标志（UI 提示口径）
        let text = "a1\nb2\na3";
        assert_eq!(find_all_regex(text, "^a.", false).unwrap().len(), 1);
        assert_eq!(find_all_regex(text, "(?m)^a.", false).unwrap().len(), 2);
    }

    #[test]
    fn regex_hit_inside_a_line_break_unit_belongs_to_the_line_it_ends() {
        // N-09/core-B 口径：**行界单元归属于它终止的那一行**。`\r\n` 占 2 字节
        // 却只计 1 字符，于是「命中恰起于该单元的 `\n`」是落在行界**内部**的
        // 位置——归上一行、列取上一行的行尾列，而不是下一行 col 0。
        // 为什么要钉：`替换当前` 拿 (line,col,len) 去 ropey 定位字符，行号错一
        // 行就作用到相邻字符上、却照样回报成功。
        assert_eq!(
            find_all_regex("a\r\nb", r"\n", true).unwrap(),
            vec![MatchPos {
                line: 0,
                col: 1,
                len_chars: 1
            }],
            "命中起于 CRLF 的 \\n：应归上一行的行尾列"
        );
        // 同一单元的另一角：命中起于行界本体起始（`\r`）——现状本就归上一行，
        // 钉住防止改 B 时把它一起改坏。
        assert_eq!(
            find_all_regex("a\r\nb", r"\r", true).unwrap(),
            vec![MatchPos {
                line: 0,
                col: 1,
                len_chars: 1
            }],
            "命中起于 CRLF 的 \\r：仍归上一行"
        );
        // 单字节行界本体（`\n` / 孤立 `\r`）同规则。
        assert_eq!(
            find_all_regex("a\nb", r"\n", true).unwrap(),
            vec![MatchPos {
                line: 0,
                col: 1,
                len_chars: 1
            }],
            "命中起于裸 \\n：归上一行"
        );
        assert_eq!(
            find_all_regex("a\rb", r"\r", true).unwrap(),
            vec![MatchPos {
                line: 0,
                col: 1,
                len_chars: 1
            }],
            "命中起于孤立 \\r：归上一行"
        );
        // D 情形（命中跨度内含行界）不动：line = 起点行，`\r\n` 计 1 字符。
        assert_eq!(
            find_all_regex("a\r\nb", r"\r?\n", true).unwrap(),
            vec![MatchPos {
                line: 0,
                col: 1,
                len_chars: 1
            }],
            "跨行命中按起点行归属、CRLF 计 1"
        );
        // 游标不得因上述改动作废：多处命中仍各自归对行。
        assert_eq!(
            find_all_regex("a\r\nb\r\nc", r"\n", true).unwrap(),
            vec![
                MatchPos {
                    line: 0,
                    col: 1,
                    len_chars: 1
                },
                MatchPos {
                    line: 1,
                    col: 1,
                    len_chars: 1
                }
            ],
            "两处 CRLF 的 \\n 命中分别归各自行尾"
        );
        // 行界之后照常命中：游标跨过单元后不得少算一行。
        assert_eq!(
            find_all_regex("a\r\nb\r\nc", "b", true).unwrap(),
            vec![MatchPos {
                line: 1,
                col: 0,
                len_chars: 1
            }]
        );
    }

    /// L-19（第 215 轮）：封顶档的两件事——**是前缀**（同序同值，不能挑着留）
    /// 与**真的提前收工**（不是"扫完全程再截断"）。
    ///
    /// 第二件用行结算次数当判据：只看返回条数分不清这两种，而它们内存一样、
    /// CPU 差一个文档长度。正对照（不封顶时必须走完全程）挡住"计数器恒零"式假绿。
    #[test]
    fn find_all_document_limited_is_a_prefix_and_really_stops_early() {
        let doc = Document::from_str(&"xx hello xx\n".repeat(4_000));
        assert_eq!(doc.line_count(), 4_001, "夹具自证：行数");
        let full = find_all_document(&doc, "hello", true);
        assert_eq!(full.len(), 4_000, "夹具自证：每行一颗命中");

        let _ = take_doc_scan_lines();
        let capped = find_all_document_limited(&doc, "hello", true, 10);
        assert_eq!(capped, full[..10], "封顶档必须是全量档的前缀");
        let lines = take_doc_scan_lines();
        assert!(lines <= 11, "取满 10 条就该收工，却结算了 {lines} 行");

        // 正对照：不封顶时该走完全程，否则上面那句"少扫"是瞎的
        let _ = take_doc_scan_lines();
        let all = find_all_document_limited(&doc, "hello", true, usize::MAX);
        assert_eq!(all, full, "limit 大于总数 ⇒ 与全量逐格相同");
        assert!(
            take_doc_scan_lines() >= 4_000,
            "正对照失效：不封顶也没扫完整篇"
        );

        assert!(find_all_document_limited(&doc, "hello", true, 0).is_empty());
        // 跨行查询同一封顶：结果必须是前缀，而且**真的提前收工**
        //（旧写法全量物化再 truncate，token 数会等于整篇）。
        // 期望值先算好再清零计数器——全量档也在同一线程里吃 token。
        let expected = find_all_document(&doc, "xx\nxx", true)[..7].to_vec();
        let _ = take_multiline_tokens();
        let multi = find_all_document_limited(&doc, "xx\nxx", true, 7);
        assert_eq!(multi, expected, "跨行查询的封顶档也该是前缀");
        assert!(!multi.is_empty(), "夹具自证：跨行那格确实有命中");
        let fed = take_multiline_tokens();
        assert!(
            fed < 200,
            "跨行封顶档必须取满即收工，实际吃进 {fed} 个 token（整篇 {} 行）",
            doc.line_count()
        );

        // &str 路径同款（FIF 的每文件封顶走这条）
        let text = "xx hello xx\n".repeat(4_000);
        let expected_str = find_all(&text, "xx\nxx", true)[..7].to_vec();
        let _ = take_multiline_tokens();
        let str_multi = find_all_limited(&text, "xx\nxx", true, 7);
        assert_eq!(str_multi, expected_str, "两条路径给出同一前缀");
        let fed = take_multiline_tokens();
        assert!(
            fed < 200,
            "&str 路径同样取满即收工，实际吃进 {fed} 个 token"
        );
    }

    /// L-19：正则档的封顶——引擎取满即停，产出同样是前缀。
    #[test]
    fn find_all_regex_document_limited_stops_at_the_probe() {
        let doc = Document::from_str(&"a1 b\n".repeat(500));
        let full = find_all_regex_document(&doc, r"\d", true).unwrap();
        assert_eq!(full.len(), 500, "夹具自证：每行一颗数字");
        assert_eq!(
            find_all_regex_document_limited(&doc, r"\d", true, 20).unwrap(),
            full[..20],
            "正则封顶档也必须是前缀"
        );
        assert!(find_all_regex_document_limited(&doc, r"\d", true, 0)
            .unwrap()
            .is_empty());
        // 无效模式在两种档位上同样报错（不因封顶而吞掉）
        assert!(find_all_regex_document_limited(&doc, "(unclosed", true, 5).is_err());
    }

    /// M10b／定案 **R-21 改判**（第 306 轮）：字面与正则的折叠口径**已统一**到 Unicode
    /// 简单折叠。这张表由第 303 轮那张"分歧清单"翻过来——R-21 当时留下的验收单写着
    /// 「表里 16 对应当全部转成两侧都命中，而不是删掉了事」，本轮照单执行。
    /// 后面那三族 AGREE 的格子原样保留：它们才是"统一"停在哪的边界。
    #[test]
    fn case_folding_scope_literal_and_regex_agree_everywhere() {
        let unified: &[(char, char)] = &[
            ('Ä', 'ä'),
            ('É', 'é'),
            ('Ö', 'ö'),
            ('Ü', 'ü'),
            ('Å', 'å'),
            ('Σ', 'σ'),
            ('Σ', 'ς'),
            ('Ω', 'ω'),
            ('Α', 'α'),
            ('А', 'а'),
            ('И', 'и'),
            ('ẞ', 'ß'),
            ('ǅ', 'ǆ'),
            ('Ŋ', 'ŋ'),
            // 「折进 ASCII」的两个异体：正文是异体字、查询是普通字母
            ('K', '\u{212A}'),
            ('S', '\u{017F}'),
        ];
        assert_eq!(
            unified.len(),
            16,
            "第 303 轮实测出来的就是 16 对，删格要连这条一起改"
        );
        for (a, b) in unified {
            for (q, hay) in [(*a, *b), (*b, *a)] {
                let text = format!("x{hay}x");
                let query = q.to_string();
                let doc = Document::from_str(&text);
                let lit = find_all(&text, &query, false).len();
                let rex = find_all_regex(&text, &query, false)
                    .unwrap_or_else(|e| panic!("{query:?}: 正则不该报错，实际 {e}"))
                    .len();
                assert_eq!(
                    (lit, rex),
                    (1, 1),
                    "U+{:04X} ↔ U+{:04X}：统一口径之后两侧都必须命中",
                    q as u32,
                    hay as u32
                );
                // 一个判据喂五条入口 ⇒ 结构上不该再有「面板 N 处、替换 0 处」那种分叉
                assert_eq!(
                    find_all_document(&doc, &query, false).len(),
                    1,
                    "rope 流式档同样要命中：U+{:04X} ↔ U+{:04X}",
                    q as u32,
                    hay as u32
                );
                assert_eq!(
                    replace_all(&text, &query, "Z", false).1,
                    1,
                    "替换侧必须与查找侧同结论"
                );
                assert_eq!(
                    replace_all_document(&doc, &query, "Z", false).1,
                    1,
                    "流式替换侧必须同结论"
                );
                assert_eq!(
                    replace_all_word(&text, &query, "Z", false).1,
                    0,
                    "整词档：命中夹在词字符中间，不该替换"
                );
                let wtext = format!("-{hay}-");
                assert_eq!(
                    replace_all_word(&wtext, &query, "Z", false).1,
                    1,
                    "整词档：两侧是标点，该替换"
                );
            }
        }

        // AGREE 的三族（缺了它们，这张表就只是"两边不同"而无一句"两边相同"）：
        // ① ASCII 大小写——两口径重合
        for (q, hay) in [('A', 'a'), ('Z', 'z'), ('z', 'Z')] {
            let text = format!("x{hay}x");
            assert_eq!(
                (
                    find_all(&text, &q.to_string(), false).len(),
                    find_all_regex(&text, &q.to_string(), false).unwrap().len()
                ),
                (1, 1),
                "ASCII 那一对必须两侧都命中"
            );
        }
        // ② 无大小写之分的字符
        for c in ['中', '0', '。'] {
            let text = format!("x{c}x");
            assert_eq!(
                (
                    find_all(&text, &c.to_string(), false).len(),
                    find_all_regex(&text, &c.to_string(), false).unwrap().len()
                ),
                (1, 1),
                "{c:?} 与大小写无关，两侧都应命中"
            );
        }
        // ③ 两种口径**都不**折叠的多字符映射（regex 的 (?i) 也不做 full folding）
        for (q, hay) in [('İ', 'i'), ('i', 'İ'), ('I', 'ı'), ('ı', 'I')] {
            let text = format!("x{hay}x");
            assert_eq!(
                (
                    find_all(&text, &q.to_string(), false).len(),
                    find_all_regex(&text, &q.to_string(), false).unwrap().len()
                ),
                (0, 0),
                "U+{:04X} ↔ U+{:04X}：多字符映射两侧都不折（这条也防止有人误以为正则更全）",
                q as u32,
                hay as u32
            );
        }

        // 大小写**敏感**时两侧当然一致（都是精确比较）
        let text = "xäx".to_owned();
        assert_eq!(
            (
                find_all(&text, "Ä", true).len(),
                find_all_regex(&text, "Ä", true).unwrap().len()
            ),
            (0, 0),
            "开着大小写敏感，两侧都必须一个不中"
        );

        // ⚠️ 字面档其实有**两条扫描路**：单行查询在"查询与正文都是 ASCII"时走字节窗口，
        // 其余一律走逐字符比较（跨行查询永远走这条）。上面那些格子的正文含非 ASCII ⇒
        // 已经两条路都踩到了；这一格再钉一次"跨行那条也用同一个折叠判据"，
        // 否则有人改了折叠原语而字符那一侧无人看守（第 303 轮就是这么漏的）。
        let hay_multi = "xÄ\ny".to_owned();
        let q_multi = "xä\ny".to_owned();
        assert_eq!(
            (
                find_all(&hay_multi, &q_multi, false).len(),
                find_all_regex(&hay_multi, &q_multi, false).unwrap().len()
            ),
            (1, 1),
            "跨行查询走字符那一侧：折叠判据与字节侧同一个"
        );
    }
}
