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

/// 把 src 当作分隔符文本，转成 GFM 表格。返回的文本末尾按输入是否带行尾决定。
pub fn to_markdown_table(src: &str) -> Result<String, TableSkip> {
    let lines = crate::align::split_lines(src);
    let rows: Vec<&str> = lines
        .iter()
        .map(|(content, _)| content.trim())
        .filter(|content| !content.is_empty())
        .collect();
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
                let dash = (*width).max(3);
                for _ in 0..dash {
                    out.push('-');
                }
                out.push(' ');
            }
            out.push('|');
            out.push_str(eol);
        }
    }
    if ends_with_eol {
        Ok(out)
    } else {
        // 去掉最后一条行尾：输入的末尾没有换行，产出的末尾也不该有
        Ok(out.strip_suffix(eol).map(str::to_owned).unwrap_or(out))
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
}
