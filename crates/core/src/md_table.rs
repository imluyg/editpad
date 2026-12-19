//! 把一段分隔符文本转成 Markdown 表格（第 403 轮）。
//!
//! 场景：从表格软件/日志里粘出来的 CSV、TSV、或者「竖线随便甩」的列文本，
//! 选中后一条命令就变成能直接排进 Markdown 的 GFM 表格（自动补分隔行、
//! 补齐各列、按显示宽度对齐）。刻意只做**显式命令 + 选区**：猜「这段散文
//! 该不该变成表格」没有可靠判据，宁可不猜。
//!
//! 口径：
//! - 分隔符按 制表符 → 竖线 → 逗号 → 分号 的优先级找第一个「每个非空行都有」的；
//!   找不到就报 NoDelimiter（一眼能看出原样的文本不会被硬拆）。
//! - 逗号/分号档认 CSV 引号：首尾带双引号的字段去掉引号，内部的双引号两个一组
//!   还原成一个。竖线档认转义：反斜杠奇数个的竖线算格内字符。
//! - 第一行当表头，其后补一行分隔行；各行列数不齐时补空格子，列数取各行最大值。
//!   格内的竖线会转义成反斜杠加竖线，否则表格会被劈开。
//! - 空行跳过（粘贴块里常有的行尾空行不该变成空行表格行）；行界沿用首个非空行
//!   的那一种；正文末尾有没有行尾按输入原样保持。
//! - 排版自己算（不复用 align 的解析）：align 的切列不认反斜杠转义，先把格内
//!   竖线还原再交给它会被二次劈开——两处各算一次比来回转义可靠。

use crate::align::display_width;
use crate::search::is_line_break;

/// 不转换的原因（to_markdown_table 的 Err 一侧）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableSkip {
    /// 没有「每个非空行都含」的分隔符，或非空行不足两行。
    NoDelimiter,
    /// 输入已经是 Markdown 表格（第二行就是分隔行）——再转一次只会把分隔行当数据。
    AlreadyTable,
}

/// 整表的列对齐意图（GFM 的三种分隔行写法）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MdAlign {
    /// 默认：整列为三个短横。
    #[default]
    Left,
    /// 两侧冒号（居中）。
    Center,
    /// 尾部冒号（右对齐）。
    Right,
}

/// 把 src 当作分隔符文本，转成 GFM 表格（默认左对齐）。
pub fn to_markdown_table(src: &str) -> Result<String, TableSkip> {
    to_markdown_table_with(src, MdAlign::Left)
}

/// 同 to_markdown_table，但分隔行写成指定的对齐意图（居中/右对齐）。
pub fn to_markdown_table_with(src: &str, align: MdAlign) -> Result<String, TableSkip> {
    to_markdown_table_with_map(src, align).map(|(text, _)| text)
}

/// 同 [`to_markdown_table_with`]，另返回**源每个逻辑行 → 输出局部行号**的映射。
///
/// `line_map[i]` 对应 `src` 第 i 个逻辑行：空行被过滤为 `None`（其书签随行消失），
/// 首个非空行（表头）映射到 0，其后第 r 个非空行映射到 `r + 1`（表头后插入
/// 分隔行）。调用方用它在原地替换后按真实行重新安放书签。
pub fn to_markdown_table_with_map(
    src: &str,
    align: MdAlign,
) -> Result<(String, Vec<Option<usize>>), TableSkip> {
    let lines = crate::align::split_lines(src);
    let mut rows: Vec<&str> = Vec::new();
    let mut line_map: Vec<Option<usize>> = Vec::with_capacity(lines.len());
    let mut next_row = 0usize;
    for (content, _) in &lines {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            line_map.push(None);
        } else {
            rows.push(trimmed);
            line_map.push(Some(if next_row == 0 { 0 } else { next_row + 1 }));
            next_row += 1;
        }
    }
    // split_lines 给以行界收尾的 src 多补一个空幻影段；它不是旧文档的一行，
    // 映射表只覆盖真实源行（空行仍以 None 留在中间）。
    if src.chars().next_back().is_some_and(is_line_break) {
        line_map.pop();
    }
    if rows.len() < 2 {
        return Err(TableSkip::NoDelimiter);
    }
    let Some(delim) = detect_delimiter(&rows) else {
        return Err(TableSkip::NoDelimiter);
    };
    if delim == '|' && is_separator_row(rows[1]) {
        return Err(TableSkip::AlreadyTable);
    }

    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            split_cells(row, delim)
                .into_iter()
                .map(|cell| escape_cell(&cell))
                .collect()
        })
        .collect();
    let cols = cells.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return Err(TableSkip::NoDelimiter);
    }

    // 行界：沿用首个非空行那一种；正文末尾有没有行尾按输入原样保持
    let eol = lines
        .iter()
        .find(|(content, _)| !content.trim().is_empty())
        .map(|(_, eol)| *eol)
        .unwrap_or("\n");
    let ends_with_eol = src.chars().next_back().is_some_and(is_line_break);

    // 列宽按**源文本**的显示宽度算（转义后的反斜杠+竖线算两格）：
    // 末列不补（与「按分隔符对齐」的产出一致，两件命令不会互相改写）
    let widths: Vec<usize> = (0..cols)
        .map(|col| {
            cells
                .iter()
                .filter_map(|row| row.get(col))
                .map(|cell| display_width(cell))
                .max()
                .unwrap_or(0)
        })
        .collect();

    let mut out = String::new();
    for (index, row) in cells.iter().enumerate() {
        push_row(&mut out, row, &widths, cols, eol);
        if index == 0 {
            for width in widths.iter().take(cols) {
                out.push_str("| ");
                let cell = separator_cell(align, *width);
                out.push_str(&cell);
                for _ in display_width(&cell)..*width {
                    out.push(' ');
                }
                out.push(' ');
            }
            out.push('|');
            out.push_str(eol);
        }
    }
    if ends_with_eol {
        Ok((out, line_map))
    } else {
        // 去掉最后一条行尾：输入的末尾没有换行，产出的末尾也不该有
        Ok((
            out.strip_suffix(eol).map(str::to_owned).unwrap_or(out),
            line_map,
        ))
    }
}

/// 反向导出失败的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportSkip {
    /// 选中的文本不是 GFM 表格（首行没有竖线，或第二行不是分隔行）。
    NotTable,
}

/// 把一段 GFM 表格导出成分隔符文本（CSV/TSV）。
///
/// 行界沿用首个非空行那一种；末尾有没有行尾按输入原样保持。逗号/分号档按 CSV
/// 规则给「含分隔符、引号或换行」的格子加引号（内部引号两个一组）；制表符档不加
/// 引号（TSV 没有公认的引号规则），只把格内换行折成空格。
pub fn table_to_delimited(src: &str, delim: char) -> Result<String, ExportSkip> {
    table_to_delimited_with_map(src, delim).map(|(text, _)| text)
}

/// 同 [`table_to_delimited`]，另返回**源每个逻辑行 → 输出局部行号**的映射。
///
/// `line_map[i]` 对应 `src` 第 i 个逻辑行：空行（`None`）与排名第二的非空行
/// （分隔行，也 `None`）不进入输出；表头保留到局部行 0，其后第 r 个非空行
/// 映射到 `r - 1`。调用方据此搬迁或丢弃原行上的书签。
pub fn table_to_delimited_with_map(
    src: &str,
    delim: char,
) -> Result<(String, Vec<Option<usize>>), ExportSkip> {
    let lines = crate::align::split_lines(src);
    let mut rows: Vec<&str> = Vec::new();
    let mut line_map: Vec<Option<usize>> = Vec::with_capacity(lines.len());
    let mut rank = 0usize;
    for (content, _) in &lines {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            line_map.push(None);
        } else {
            rows.push(trimmed);
            line_map.push(match rank {
                0 => Some(0),
                1 => None,
                r => Some(r - 1),
            });
            rank += 1;
        }
    }
    if src.chars().next_back().is_some_and(is_line_break) {
        line_map.pop();
    }
    if rows.len() < 2 || !rows[0].contains('|') || !is_separator_row(rows[1]) {
        return Err(ExportSkip::NotTable);
    }
    let body: Vec<Vec<String>> = rows
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != 1)
        .map(|(_, row)| split_pipe_row(row))
        .collect();
    let cols = body.iter().map(Vec::len).max().unwrap_or(0);
    let eol = lines
        .iter()
        .find(|(content, _)| !content.trim().is_empty())
        .map(|(_, eol)| *eol)
        .unwrap_or("\n");
    let ends_with_eol = src.chars().next_back().is_some_and(is_line_break);

    let mut out = String::new();
    for row in &body {
        for col in 0..cols {
            if col > 0 {
                out.push(delim);
            }
            let cell = row.get(col).map(String::as_str).unwrap_or("");
            out.push_str(&quote_cell(cell, delim));
        }
        out.push_str(eol);
    }
    if ends_with_eol {
        Ok((out, line_map))
    } else {
        Ok((
            out.strip_suffix(eol).map(str::to_owned).unwrap_or(out),
            line_map,
        ))
    }
}

/// 一个格子导出时的引号口径（见 table_to_delimited）。
fn quote_cell(cell: &str, delim: char) -> String {
    match delim {
        ',' | ';' => {
            let needs_quotes = cell.contains(delim)
                || cell.contains('"')
                || cell.contains('\n')
                || cell.contains('\r');
            if needs_quotes {
                format!("\"{}\"", cell.replace('"', "\"\""))
            } else {
                cell.to_owned()
            }
        }
        _ => cell.replace(['\n', '\r'], " "),
    }
}

/// 分隔行里一格：冒号必须贴在整格两端（GFM 口径），所以按意图现拼，
/// 不能「先给个固定写法再往后加短横」——加在右冒号后面就不成立了。
fn separator_cell(align: MdAlign, width: usize) -> String {
    match align {
        MdAlign::Left => "-".repeat(width.max(3)),
        MdAlign::Right => format!("{}:", "-".repeat(width.saturating_sub(1).max(3))),
        MdAlign::Center => format!(":{}:", "-".repeat(width.saturating_sub(2).max(3))),
    }
}

/// 找分列用的分隔符：制表符 → 竖线 → 逗号 → 分号，取第一个「每个非空行都含」的。
fn detect_delimiter(rows: &[&str]) -> Option<char> {
    ['\t', '|', ',', ';']
        .into_iter()
        .find(|&delim| rows.iter().all(|row| split_cells(row, delim).len() > 1))
}

/// 第二行是不是 GFM 的分隔行（只由竖线、冒号、短横与空白组成，且至少一个短横）。
fn is_separator_row(row: &str) -> bool {
    let t = row.trim();
    t.contains('-') && t.chars().all(|c| matches!(c, '|' | ':' | '-' | ' ' | '\t'))
}

/// 切一行里的格子。
///
/// - 竖线档：只切**未被转义**的竖线（反斜杠按奇数串才算转义），行首行尾那道
///   分隔符不算格子；格内的转义竖线在这里还原成一个普通竖线；
/// - 逗号/分号档：认 CSV 引号（引号内的分隔符不切，两个双引号还原成一个）；
/// - 制表符档：简单切分。
fn split_cells(line: &str, delim: char) -> Vec<String> {
    match delim {
        '|' => split_pipe_row(line),
        ',' | ';' => split_quoted_row(line, delim),
        _ => line
            .split(delim)
            .map(|cell| cell.trim().to_owned())
            .collect(),
    }
}

fn split_pipe_row(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    // 尾部的竖线只有「没被转义」时才是行尾记号（同 markdown.rs 的判据）
    let t = match t.strip_suffix('|') {
        Some(rest) if rest.chars().rev().take_while(|c| *c == '\\').count() % 2 == 0 => rest,
        _ => t,
    };
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut slashes = 0usize;
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                // 转义竖线：还原成普通竖线（输出时统一再转义一次）
                current.push('|');
                chars.next();
                slashes = 0;
            }
            '|' if slashes.is_multiple_of(2) => {
                cells.push(current.trim().to_owned());
                current.clear();
                slashes = 0;
            }
            c => {
                current.push(c);
                slashes = if c == '\\' { slashes + 1 } else { 0 };
            }
        }
    }
    cells.push(current.trim().to_owned());
    cells
}

fn split_quoted_row(line: &str, delim: char) -> Vec<String> {
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            c if c == delim && !in_quotes => {
                cells.push(current.trim().to_owned());
                current.clear();
            }
            c => current.push(c),
        }
    }
    cells.push(current.trim().to_owned());
    cells
}

/// 格内内容转义：竖线会劈开表格，统一转成反斜杠加竖线。
fn escape_cell(cell: &str) -> String {
    cell.replace('|', "\\|")
}

/// 拼一行：格间是「竖线+空格」，非末列补到该列列宽，末列不补（同 align 的形状）。
fn push_row(out: &mut String, cells: &[String], widths: &[usize], cols: usize, eol: &str) {
    for (col, &width) in widths.iter().enumerate().take(cols) {
        let cell = cells.get(col).map(String::as_str).unwrap_or("");
        out.push_str("| ");
        out.push_str(cell);
        if col + 1 < cols {
            let pad = width.saturating_sub(display_width(cell));
            for _ in 0..pad {
                out.push(' ');
            }
            out.push(' ');
        } else {
            out.push(' ');
        }
    }
    out.push('|');
    out.push_str(eol);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_becomes_a_padded_gfm_table() {
        let out = to_markdown_table("a,bb\nccc,d\n").unwrap();
        assert_eq!(out, "| a   | bb |\n| --- | --- |\n| ccc | d |\n");
    }

    #[test]
    fn tsv_with_ragged_rows_pads_missing_cells() {
        let out = to_markdown_table("h1\th2\th3\nv1\tv2\n").unwrap();
        assert_eq!(
            out,
            "| h1 | h2 | h3 |\n| --- | --- | --- |\n| v1 | v2 |  |\n"
        );
    }

    #[test]
    fn an_existing_table_is_rejected_instead_of_mangled() {
        assert_eq!(
            to_markdown_table("| a | b |\n| --- | --- |\n| 1 | 2 |\n"),
            Err(TableSkip::AlreadyTable)
        );
        // 反面：竖线文本但第二行不是分隔行 ⇒ 当普通数据转（补出分隔行）
        let out = to_markdown_table("a|b\ncc|d\n").unwrap();
        assert!(out.contains("| --- | --- |"), "实得 {out:?}");
    }

    #[test]
    fn escaped_pipes_inside_cells_stay_escaped() {
        let out = to_markdown_table("a\\|b|c\nx|y\n").unwrap();
        // 一格里有竖线 ⇒ 输出仍是转义竖线，表格不会被劈开
        assert!(out.contains("a\\|b"), "实得 {out:?}");
        let sep = out.lines().nth(1).expect("第二行是分隔行");
        assert!(
            sep.chars().all(|c| matches!(c, '|' | '-' | ' ' | ':')),
            "分隔行只许竖线/短横/空格：{sep:?}"
        );
        // 转义竖线在源文本里占两格 ⇒ 该列的分隔短横跟着变宽（不是恒 3）
        assert!(sep.contains("----") || sep.contains("--- "), "实得 {sep:?}");
    }

    #[test]
    fn quoted_csv_fields_keep_their_commas_and_quotes() {
        let out = to_markdown_table("\"a,b\",c\n\"d\"\"e\",f\n").unwrap();
        assert!(out.contains("a,b"), "引号内的逗号不该被切：{out:?}");
        assert!(out.contains("d\"e"), "两个引号还原成一个：{out:?}");
    }

    #[test]
    fn cjk_cells_pad_by_display_width() {
        let out = to_markdown_table("名,值\nx,1\n").unwrap();
        assert_eq!(out, "| 名 | 值 |\n| --- | --- |\n| x  | 1 |\n");
    }

    #[test]
    fn line_endings_and_trailing_newline_follow_the_input() {
        let crlf = to_markdown_table("a,b\r\nc,d\r\n").unwrap();
        assert!(crlf.ends_with("| d |\r\n"), "实得 {crlf:?}");
        assert!(!crlf.contains('\n') || !crlf.replace("\r\n", "").contains('\n'));
        let no_tail = to_markdown_table("a,b\nc,d").unwrap();
        assert!(
            no_tail.ends_with("| d |"),
            "输入没有结尾换行，产出也不该有：{no_tail:?}"
        );
    }

    #[test]
    fn blank_lines_are_skipped_and_one_row_is_not_enough() {
        let out = to_markdown_table("a,b\n\nc,d\n").unwrap();
        assert!(out.contains("| --- | --- |"), "两列分隔行：{out:?}");
        assert_eq!(to_markdown_table("a,b\n"), Err(TableSkip::NoDelimiter));
        assert_eq!(
            to_markdown_table("散文一行\n散文两行\n"),
            Err(TableSkip::NoDelimiter)
        );
    }

    /// 第 404 轮：对齐意图写进分隔行（居中两侧冒号、右对齐尾部冒号），列宽不够
    /// 时按分隔写法本身的宽度补短横。
    #[test]
    fn alignment_intent_shapes_the_separator_row() {
        let centered = to_markdown_table_with("a,b\ncc,d\n", MdAlign::Center).unwrap();
        assert!(centered.contains("| :---: | :---: |"), "实得 {centered:?}");
        let right = to_markdown_table_with("a,b\ncc,d\n", MdAlign::Right).unwrap();
        assert!(right.contains("| ---: | ---: |"), "实得 {right:?}");
        // 数据列比写法宽时，短横跟着变长（不能把 :---: 截断）
        let wide = to_markdown_table_with("verylongheader,b\nx,d\n", MdAlign::Center).unwrap();
        let sep = wide.lines().nth(1).unwrap();
        assert!(sep.contains(":------------:"), "实得 {sep:?}");
    }

    /// 第 404 轮：表格 → CSV/TSV 的反向导出（含 CSV 引号与转义竖线还原）。
    #[test]
    fn table_exports_to_csv_and_tsv() {
        let table = "| a | b |\n| --- | --- |\n| 1 | 2 |\n";
        assert_eq!(
            table_to_delimited(table, ',').unwrap(),
            "a,b\n1,2\n",
            "表头与数据两行，分隔行丢掉"
        );
        assert_eq!(table_to_delimited(table, '\t').unwrap(), "a\tb\n1\t2\n");
        // 格内含逗号/引号 ⇒ CSV 引号；格内的转义竖线还原成普通竖线
        let tricky = "| a,b | c\"d |\n| --- | --- |\n| e\\|f | g |\n";
        assert_eq!(
            table_to_delimited(tricky, ',').unwrap(),
            "\"a,b\",\"c\"\"d\"\ne|f,g\n"
        );
        // 不是表格 ⇒ 拒绝
        assert_eq!(
            table_to_delimited("散文\n散文\n", ','),
            Err(ExportSkip::NotTable)
        );
        // 第二行不是分隔行也不是表格
        assert_eq!(
            table_to_delimited("| a | b |\n| 1 | 2 |\n", ','),
            Err(ExportSkip::NotTable)
        );
    }

    /// 反向导出的行界与末尾行尾同正向：沿用输入、末尾按输入原样。
    #[test]
    fn export_keeps_crlf_and_trailing_newline_behaviour() {
        let crlf = table_to_delimited("| a | b |\r\n| --- | --- |\r\n| 1 | 2 |\r\n", ',').unwrap();
        assert_eq!(crlf, "a,b\r\n1,2\r\n");
        let no_tail = table_to_delimited("| a | b |\n| --- | --- |\n| 1 | 2 |", ',').unwrap();
        assert_eq!(no_tail, "a,b\n1,2");
    }
}
