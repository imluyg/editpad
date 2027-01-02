//! 列对齐（第 401 轮）：按键值对/表格的分隔符把每行的列补齐，让分隔符落到同一列。
//!
//! 形态是**显式命令**（有选区只作用选区，无选区作用整份），不挂在打字路径上，
//! 一步撤销可回。四件事刻意收在这里而不是散在调用点：
//!
//! - **分隔符自动识别**：候选只有竖线、等号、冒号三个（表格、键值对、YAML/JSON 风格）。
//!   逗号刻意不入选：中文正文里逗号太常见，按它对齐只会把散文排歪；需要逗号时
//!   直接调 align_columns（函数本身对任意分隔符都成立）。
//! - **「是不是分隔符」的判据只有一份**（is_separator_at）：识别（detect_in）与切列
//!   （split_fields）共用它，所以不会出现「识别成等号却按双等号切开」那种两边各守
//!   一边的形状。运算符邻接的字符不算分隔符：双等号、大于等于、箭头、协议头、
//!   逻辑或都原样留在字段里；竖线还按连续反斜杠串的奇偶认转义（与
//!   `markdown::split_row` 同口径），Markdown 表头/格内的 `\|` 不算列分隔符。
//! - **按空行分组、每组各自识别**：同一份文档里并排的表格与键值对用的是两种分隔符，
//!   一次命令就把两组都整理好（只会用一种分隔符的版本留给 align_columns）。
//!   分组同时保证并排的两张表互不撑宽。
//! - **行界逐字节保留**：行内容按 crate::search::is_line_break 的全集切，
//!   行尾原样回吐（CRLF／孤立 CR／异体行界都不改写成主导行尾）——对齐是排版动作，
//!   不是行尾归一动作。
//!
//! 不含分隔符的行（注释、标题、散文）与空行一律逐字节原样保留。

use crate::cjk::is_cjk_wide;
use crate::search::is_line_break;

/// 自动识别的候选分隔符（按优先级）。
pub const DELIMITERS: [char; 3] = ['|', '=', ':'];

/// 对齐时「这一格占几列」：CJK 宽字符算 2、其余算 1。
///
/// 制表符按 1 算（字段两端已被 trim，行内制表符在这里没有制表位可依；
/// 这种行本来就排不出稳定版式，不为此引入第二套列模型）。
pub fn display_width(s: &str) -> usize {
    s.chars().map(|c| if is_cjk_wide(c) { 2 } else { 1 }).sum()
}

/// 跳过对齐的原因（align_block 的 Err 一侧）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignSkip {
    /// 选中的文本里没有可用作分隔符的字符（含分隔符的行不足 2 行也算）。
    NoDelimiter,
    /// 找到了分隔符，但补齐后的结果与原文逐字节相同（已经是这个形状）。
    AlreadyAligned,
}

/// 自动识别分隔符后对齐整块文本：**按空行分组、每组各自识别**。
///
/// 返回 Ok＝改写后的文本（保证与输入不同）；Err＝没动的理由，由调用方决定
/// 怎么说给用户听（editpad-core 不持有界面文案）。
pub fn align_block(src: &str) -> Result<String, AlignSkip> {
    let lines = split_lines(src);
    let mut out = String::with_capacity(src.len() + src.len() / 8);
    let mut found_any = false;
    for_each_group(&lines, |group| {
        if is_blank_group(group) {
            push_raw(&mut out, group);
            return;
        }
        match detect_in(group).or_else(|| detect_strict_in(group)) {
            Some(delim) => {
                found_any = true;
                out.push_str(&align_group(group, delim));
            }
            // 这一组没有可用分隔符（散文/代码）：逐字节原样
            None => push_raw(&mut out, group),
        }
    });
    if out == src {
        return Err(if found_any {
            AlignSkip::AlreadyAligned
        } else {
            AlignSkip::NoDelimiter
        });
    }
    Ok(out)
}

/// 自动识别要用的分隔符（整块口径）：竖线 → 等号 → 冒号，取第一个合格的。
///
/// 合格 = 含它的非空行**至少 2 行**，且不少于非空行数的一半。两条都是刻意保守：
/// 单行谈不上「对齐」；只覆盖少数行的字符多半是正文里的标点，不是表格结构。
pub fn detect_delimiter(src: &str) -> Option<char> {
    let lines = split_lines(src);
    let mut non_empty = 0usize;
    let mut hits = [0usize; DELIMITERS.len()];
    for (content, _) in &lines {
        if content.trim().is_empty() {
            continue;
        }
        non_empty += 1;
        for (k, delim) in DELIMITERS.iter().enumerate() {
            if split_fields(content, *delim).is_some() {
                hits[k] += 1;
            }
        }
    }
    for (k, delim) in DELIMITERS.iter().enumerate() {
        let n = hits[k];
        if n >= 2 && 2 * n >= non_empty {
            return Some(*delim);
        }
    }
    // 三个结构化分隔符都不成立时，再按「整表等格」的严格判据看逗号/分号/制表符
    let non_blank: Vec<(&str, &str)> = lines
        .iter()
        .copied()
        .filter(|(content, _)| !content.trim().is_empty())
        .collect();
    detect_strict_in(&non_blank)
}

/// 按 delim 给每一行的列补空格；空行分隔的每一段各自计算列宽。
///
/// 不含分隔符的行（注释、标题、散文）与空行逐字节原样保留，行尾也原样保留。
/// 每个字段两端的空白先 trim 掉再补齐（首字段只 trim 尾部——行首缩进是内容），
/// 所以对同一份输入再跑一遍结果不变（幂等）。
pub fn align_columns(src: &str, delim: char) -> String {
    let lines = split_lines(src);
    let mut out = String::with_capacity(src.len() + src.len() / 8);
    for_each_group(&lines, |group| {
        if is_blank_group(group) {
            push_raw(&mut out, group);
        } else {
            out.push_str(&align_group(group, delim));
        }
    });
    out
}

/// 指定分隔符的「对齐一块」：返回改写后的文本；没有可用分隔符、或补完与原文
/// 逐字节相同（已经对齐）时给理由。显式分隔符命令（逗号/分号/制表符）走这一条，
/// 与自动识别共用同一份切列与排版。
pub fn align_columns_block(src: &str, delim: char) -> Result<String, AlignSkip> {
    let lines = split_lines(src);
    let mut any_row = false;
    let mut out = String::with_capacity(src.len() + src.len() / 8);
    for_each_group(&lines, |group| {
        if is_blank_group(group) {
            push_raw(&mut out, group);
            return;
        }
        if group
            .iter()
            .any(|(content, _)| split_fields(content, delim).is_some())
        {
            any_row = true;
        }
        out.push_str(&align_group(group, delim));
    });
    if !any_row {
        return Err(AlignSkip::NoDelimiter);
    }
    if out == src {
        return Err(AlignSkip::AlreadyAligned);
    }
    Ok(out)
}

/// 一组（空行之间）内按给定分隔符对齐；组内不参与对齐的行逐字节原样。
fn align_group(group: &[(&str, &str)], delim: char) -> String {
    let rows: Vec<Option<Vec<&str>>> = group
        .iter()
        .map(|(content, _)| split_fields(content, delim))
        .collect();
    let cols = rows
        .iter()
        .map(|r| r.as_ref().map_or(0, Vec::len))
        .max()
        .unwrap_or(0);
    let mut widths = vec![0usize; cols];
    for row in rows.iter().flatten() {
        for (k, field) in row.iter().enumerate() {
            if k < widths.len() {
                widths[k] = widths[k].max(display_width(field));
            }
        }
    }
    let mut out = String::new();
    for (k, (content, eol)) in group.iter().enumerate() {
        match &rows[k] {
            Some(fields) if !widths.is_empty() => push_row(&mut out, fields, &widths, delim),
            _ => out.push_str(content),
        }
        out.push_str(eol);
    }
    out
}

/// 组内识别分隔符：与 detect_delimiter 同口径，只是分母是这一组的行数。
fn detect_in(group: &[(&str, &str)]) -> Option<char> {
    let mut hits = [0usize; DELIMITERS.len()];
    for (content, _) in group {
        for (k, delim) in DELIMITERS.iter().enumerate() {
            if split_fields(content, *delim).is_some() {
                hits[k] += 1;
            }
        }
    }
    for (k, delim) in DELIMITERS.iter().enumerate() {
        let n = hits[k];
        if n >= 2 && 2 * n >= group.len() {
            return Some(*delim);
        }
    }
    None
}

/// 严格的整表判据：逗号、分号、制表符只在这一条下才被自动认出来。
///
/// 判据是「每一行都能切出**同样多**（≥2）的格子」——散文里的逗号数不可能行行
/// 相等，而 CSV/TSV 的行数天然等格。制表符另加一条：去掉行首空白后还得有制表符
/// （否则代码缩进用的制表符会被当成列分隔符）。
fn detect_strict_in(group: &[(&str, &str)]) -> Option<char> {
    for delim in ['\t', ',', ';'] {
        let mut cols: Option<usize> = None;
        let mut ok = true;
        for (content, _) in group {
            if delim == '\t' && !content.trim_start().contains('\t') {
                ok = false;
                break;
            }
            match split_fields(content, delim) {
                Some(fields) if fields.len() >= 2 => match cols {
                    None => cols = Some(fields.len()),
                    Some(n) if n == fields.len() => {}
                    Some(_) => {
                        ok = false;
                        break;
                    }
                },
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok && group.len() >= 2 && cols.is_some() {
            return Some(delim);
        }
    }
    None
}

/// 连续的「空行」或「非空行」各成一段（空行本身也是一段，原样回吐）。
fn for_each_group<'a>(lines: &[(&'a str, &'a str)], mut f: impl FnMut(&[(&'a str, &'a str)])) {
    let mut i = 0usize;
    while i < lines.len() {
        let start = i;
        let blank = lines[i].0.trim().is_empty();
        while i < lines.len() && lines[i].0.trim().is_empty() == blank {
            i += 1;
        }
        f(&lines[start..i]);
    }
}

fn is_blank_group(group: &[(&str, &str)]) -> bool {
    group
        .first()
        .is_none_or(|(content, _)| content.trim().is_empty())
}

/// 原样回吐一组：内容与行界都逐字节保留。
fn push_raw(out: &mut String, group: &[(&str, &str)]) {
    for (content, eol) in group {
        out.push_str(content);
        out.push_str(eol);
    }
}

/// 把一行的字段拼回去：字段间是「空格+分隔符+空格」（挨着空字段的那一侧不留空格），
/// 非末列补齐到该列的列宽，末列不加尾随空格。
fn push_row(out: &mut String, fields: &[&str], widths: &[usize], delim: char) {
    // 分隔符两侧的空白口径：竖线/等号/冒号两侧各留一格；逗号与分号只留后面
    //（CSV 里 "a  , b" 那种前置空格读起来像多了一个空列）；制表符一格都不留，
    // 否则 TSV 的每个格子都被空格包住，别的工具按制表符取值时多出空白。
    let sp_before = matches!(delim, '|' | '=' | ':');
    let sp_after = matches!(delim, '|' | '=' | ':' | ',' | ';');
    for (k, field) in fields.iter().enumerate() {
        if k > 0 {
            if sp_before && !fields[k - 1].is_empty() {
                out.push(' ');
            }
            out.push(delim);
            if sp_after && !field.is_empty() {
                out.push(' ');
            }
        }
        out.push_str(field);
        if k + 1 < fields.len() {
            let w = widths
                .get(k)
                .copied()
                .unwrap_or_else(|| display_width(field));
            for _ in display_width(field)..w {
                out.push(' ');
            }
        }
    }
}

/// 切一行的字段。没有任何「真分隔符」时返回 None（这一行不参与对齐）。
///
/// 首字段只 trim 尾部（行首缩进属于内容，trim 掉就是改正文），其余字段两端都 trim。
fn split_fields(line: &str, delim: char) -> Option<Vec<&str>> {
    let mut fields: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut found = false;
    let mut prev: Option<char> = None;
    // 当前字符之前紧邻的连续反斜杠个数：竖线转义按奇偶判定。
    let mut backslashes = 0usize;
    let mut it = line.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let next = it.peek().map(|(_, nc)| *nc);
        if c == delim && is_separator_at(prev, c, next, delim, backslashes) {
            fields.push(&line[start..i]);
            start = i + c.len_utf8();
            found = true;
        }
        prev = Some(c);
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
    }
    if !found {
        return None;
    }
    fields.push(&line[start..]);
    Some(
        fields
            .into_iter()
            .enumerate()
            .map(|(k, f)| if k == 0 { f.trim_end() } else { f.trim() })
            .collect(),
    )
}

/// c 这个位置是不是「结构性分隔符」（而不是运算符/URL 的一部分）。
///
/// 判据只看紧邻上下文——这是刻意的局部判据：不需要理解行内语法，
/// 也就不会因为某一行写法奇怪而整块判断漂移。竖线多看一眼紧邻的反斜杠
/// 连续串（奇偶即可）：Markdown 用 `\|` 在格内写竖线，`\\|` 则是转义的
/// 反斜杠后跟真分列；只排除 `||` 会把转义竖线也切开，重排后 `\\` 与
/// `|` 之间被塞进列宽填充空格，转义失效、格内文字变成新列。
fn is_separator_at(
    prev: Option<char>,
    c: char,
    next: Option<char>,
    delim: char,
    backslashes: usize,
) -> bool {
    if c != delim {
        return false;
    }
    match delim {
        // 逻辑或是两个字符，不是两列；反斜杠按连续串奇偶判转义
        '|' => backslashes.is_multiple_of(2) && prev != Some('|') && next != Some('|'),
        // 双等号 / 大于等于 / 箭头 / 复合赋值 一律不是分隔符
        '=' => !prev.is_some_and(is_operator_char) && !next.is_some_and(is_operator_char),
        // 双冒号（Rust 路径、C++）与协议头不是分隔符
        ':' => !matches!(prev, Some(':' | '/')) && !matches!(next, Some(':' | '/')),
        _ => true,
    }
}

/// 与等号相邻时说明它是运算符（而不是键值对的分隔符）的字符。
fn is_operator_char(c: char) -> bool {
    matches!(
        c,
        '=' | '!' | '<' | '>' | '+' | '-' | '*' | '/' | '%' | '&' | '|' | '^' | '~'
    )
}

/// 按行界全集切行，返回 (行内容, 行界)；最后一行没有行界时第二项为空串。
///
/// pub(crate)：转 Markdown 表格（md_table）也按同一份行界口径切行——两份
/// 各写一个 str::lines 是 R-11 那一族的老坑。
pub(crate) fn split_lines(src: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut it = src.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let next = it.peek().map(|(_, nc)| *nc);
        let blen = if c == '\r' && next == Some('\n') {
            2
        } else if is_line_break(c) {
            c.len_utf8()
        } else {
            0
        };
        if blen == 0 {
            continue;
        }
        out.push((&src[start..i], &src[i..i + blen]));
        start = i + blen;
        if c == '\r' && next == Some('\n') {
            it.next();
        }
    }
    out.push((&src[start..], ""));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 竖线表格：三行三列，单元格长短不一；补齐后每列左缘对齐，且再跑一遍不变。
    #[test]
    fn markdown_table_gets_padded_pipes_and_widths() {
        let src = "|a|bb|\n|---|---|\n|ccc|d|\n";
        let out = align_columns(src, '|');
        assert_eq!(out, "| a   | bb  |\n| --- | --- |\n| ccc | d   |\n");
        assert_eq!(align_columns(&out, '|'), out, "幂等：再对齐一次逐字节不变");
    }

    /// 键值对：等号落到同一列；末列不加尾随空格。
    #[test]
    fn key_value_rows_share_the_equals_column() {
        let src = "a=1\nlonger=22\n";
        assert_eq!(align_columns(src, '='), "a      = 1\nlonger = 22\n");
        // 行尾原有空白被收掉（对齐就是在重排字段两侧的空白）
        assert_eq!(align_columns("a = 1   \nbb = 2\n", '='), "a  = 1\nbb = 2\n");
    }

    /// 汉字占两列：列宽按显示宽度算，不按字符数算。
    #[test]
    fn cjk_fields_pad_by_display_width() {
        let src = "名字 = 1\nx = 2\n";
        assert_eq!(align_columns(src, '='), "名字 = 1\nx    = 2\n");
        assert_eq!(display_width("名字"), 4);
        assert_eq!(display_width("ab"), 2);
        assert_eq!(display_width("a中b"), 4);
    }

    /// 空行分组：并排的两张表各自算列宽，不互相撑宽。
    #[test]
    fn blank_lines_split_groups_so_tables_do_not_widen_each_other() {
        let src = "a = 1\nbb = 2\n\nccc = 3\nd = 4\n";
        assert_eq!(
            align_columns(src, '='),
            "a  = 1\nbb = 2\n\nccc = 3\nd   = 4\n"
        );
    }

    /// 一次命令里，每一组各自识别分隔符：表格用竖线、键值对用等号。
    #[test]
    fn each_blank_line_group_picks_its_own_delimiter() {
        let src = "|a|bb|\n|---|---|\n|ccc|d|\n\na=1\nlonger=22\n";
        assert_eq!(
            align_block(src).unwrap(),
            "| a   | bb  |\n| --- | --- |\n| ccc | d   |\n\na      = 1\nlonger = 22\n"
        );
        // 只给一种分隔符的旧入口仍只作用那一种：竖线版本不碰等号那组
        assert_eq!(
            align_columns(src, '|'),
            "| a   | bb  |\n| --- | --- |\n| ccc | d   |\n\na=1\nlonger=22\n"
        );
    }

    /// 不含分隔符的那一组一字不动，其余组照常对齐。
    #[test]
    fn a_group_without_a_delimiter_is_left_alone() {
        let src = "散文一\n散文二\n\na=1\nbb=2\n";
        assert_eq!(
            align_block(src).unwrap(),
            "散文一\n散文二\n\na  = 1\nbb = 2\n"
        );
    }

    /// 不含分隔符的行（注释、散文）与行首缩进都逐字节原样。
    #[test]
    fn lines_without_a_separator_and_their_indent_are_untouched() {
        let src = "# note   \n  a = 1\n\tb = 2\n";
        assert_eq!(
            align_columns(src, '='),
            "# note   \n  a = 1\n\tb  = 2\n",
            "注释行连行尾空白都不动；缩进留在首字段里不被吃掉"
        );
    }

    /// 行界逐字节保留：CRLF 仍是 CRLF、异体行界（U+2028）仍是它自己。
    #[test]
    fn line_endings_are_preserved_verbatim() {
        let src = "a=1\r\nbb=2\r\n\r\ncc=3\u{2028}ddd=4";
        assert_eq!(
            align_columns(src, '='),
            "a  = 1\r\nbb = 2\r\n\r\ncc  = 3\u{2028}ddd = 4"
        );
    }

    /// 识别优先级：竖线 > 等号 > 冒号；同一份文本里两个候选都在时取竖线。
    #[test]
    fn detection_prefers_pipe_then_equals_then_colon() {
        assert_eq!(detect_delimiter("|a|b|\n|---|---|\n|c|d|\n"), Some('|'));
        assert_eq!(detect_delimiter("a=b\nc=d\n"), Some('='));
        assert_eq!(detect_delimiter("k: v\nx: y\n"), Some(':'));
        assert_eq!(detect_delimiter("|a=1|\n|---|\n|b=2|\n"), Some('|'));
    }

    /// 运算符、协议头、逻辑或都不是分隔符——这是「不该把代码排歪」的那道闸。
    #[test]
    fn operators_and_urls_do_not_count_as_delimiters() {
        for src in [
            "if a == b\nif c >= d\n",
            "https://a\nhttps://b\n",
            "a || b\nc || d\n",
            "x::y\np::q\n",
        ] {
            assert_eq!(
                detect_delimiter(src),
                None,
                "不该把运算符/协议头/双冒号当分隔符：{src:?}"
            );
        }
        // 正对照：同一个字符在真正的键值对位置上照旧被识别
        assert_eq!(detect_delimiter("a=1\nb=2\n"), Some('='));
        // 运算符不在行里时，等号照常参与对齐（正面对照的第二格）
        assert_eq!(
            align_columns("a=1\nb=2\nif x == y\n", '='),
            "a = 1\nb = 2\nif x == y\n"
        );
    }

    /// 识别要过两道门槛：至少两行、且不少于非空行数的一半。
    #[test]
    fn detection_needs_at_least_two_rows_and_half_of_the_opaque_lines() {
        assert_eq!(detect_delimiter("a=b"), None, "单行谈不上对齐");
        assert_eq!(
            detect_delimiter("a=b\n散文一\n散文二\n"),
            None,
            "命中行只占三分之一"
        );
        assert_eq!(detect_delimiter("a=b\n散文\n"), None, "过半但只有一行命中");
        assert_eq!(
            detect_delimiter("a=b\nc=d\n散文\n散文\n"),
            Some('='),
            "两行命中、两行散文：正好过半"
        );
    }

    /// 三种结局都要说得出理由（调用方据此给状态栏那句话）。
    #[test]
    fn align_block_reports_why_it_did_nothing() {
        assert_eq!(
            align_block("散文\n没有分隔符\n"),
            Err(AlignSkip::NoDelimiter)
        );
        assert_eq!(
            align_block("a  = 1\nbb = 2\n"),
            Err(AlignSkip::AlreadyAligned)
        );
        assert_eq!(
            align_block("a=1\nbb=2\n").as_deref(),
            Ok("a  = 1\nbb = 2\n")
        );
    }

    /// 各行列数不同时，只补到这一行自己的末列；末列永不加尾随空格。
    #[test]
    fn ragged_rows_pad_only_up_to_their_last_field() {
        assert_eq!(
            align_columns("a,b\nccc,d,eee\n", ','),
            "a  , b\nccc, d, eee\n"
        );
    }

    /// 逗号/分号/制表符只在「整表等格」时才被自动认出来——散文不会被排歪。
    #[test]
    fn strict_rule_detects_csv_tsv_but_not_prose_or_code_indent() {
        assert_eq!(detect_delimiter("a,b\nc,d\n"), Some(','));
        assert_eq!(detect_delimiter("a;b\nc;d\n"), Some(';'));
        assert_eq!(detect_delimiter("a\tb\nc\td\n"), Some('\t'));
        // 散文：逗号数行行不等 ⇒ 不认
        assert_eq!(
            detect_delimiter("你好,世界\n今天天气不错,我们出发,好吗\n"),
            None
        );
        // 代码缩进用的制表符不是列分隔符
        assert_eq!(detect_delimiter("\tfn main()\n\tlet x = 1;\n"), None);
        // 行数不足两行同样不认
        assert_eq!(detect_delimiter("a,b\n"), None);
    }

    /// 显式分隔符入口（逗号/分号/制表符）的排版口径与三种结局。
    #[test]
    fn explicit_delimiter_alignment_spaces_csv_and_tsv_columns() {
        assert_eq!(align_columns("a,b\nccc,d\n", ','), "a  , b\nccc, d\n");
        assert_eq!(align_columns("a\tb\nccc\td\n", '\t'), "a  \tb\nccc\td\n");
        assert_eq!(
            align_columns_block("散文\n散文\n", ','),
            Err(AlignSkip::NoDelimiter)
        );
        // 已经对齐：再跑一次逐字节相同 ⇒ AlreadyAligned（不产快照的调用方依据）
        assert_eq!(
            align_columns_block("a  , b\nccc, d\n", ','),
            Err(AlignSkip::AlreadyAligned)
        );
        assert!(align_columns_block("a,b\nccc,d\n", ',').is_ok());
    }

    /// 空输入 / 只有行界：原样回去，不 panic。
    #[test]
    fn empty_and_line_break_only_inputs_round_trip() {
        assert_eq!(align_columns("", '='), "");
        assert_eq!(align_columns("\n\r\n", '='), "\n\r\n");
        assert_eq!(detect_delimiter(""), None);
    }
}
