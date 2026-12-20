//! Markdown 编辑面的纯逻辑（块级格式命令、代码围栏状态、任务框定位）。
//!
//! 预览解析在 `markdown.rs`；这里只处理编辑侧的字符串变换，不碰光标/rope/UI。

use crate::document::{split_lines_keep_ending, trim_line_breaks};
use crate::markdown::{fence_open, list_item, quote};

/// 块级格式命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MdBlockOp {
    Heading(usize),
    BulletList,
    OrderedList,
    TaskList,
    Quote,
    ToggleTask,
    /// 选中行包成围栏代码块；若已在完整围栏内则去掉围栏。
    CodeBlock,
}

/// 行是否属于围栏代码区（开栏行、正文行、闭栏行都算）。
///
/// 识别顶格围栏与 `>` 引用内围栏；未闭合围栏按解析器口径一直算到文末。
pub fn code_line_flags(lines: &[&str]) -> Vec<bool> {
    code_line_scan(lines, None).0
}

/// 围栏状态 `(marker, open_len, container_depth)`；`None` = 围栏外。
pub type MdFenceState = Option<(char, usize, usize)>;

/// 从 `initial` 状态起扫描 `lines`，返回每行是否在代码区，以及每行处理后的状态。
/// 供编辑面按行增量缓存：改动行之后截断，用上一行的状态续扫。
pub fn code_line_scan(lines: &[&str], initial: MdFenceState) -> (Vec<bool>, Vec<MdFenceState>) {
    let mut flags = vec![false; lines.len()];
    let mut states: Vec<MdFenceState> = Vec::with_capacity(lines.len());
    let mut state: MdFenceState = initial;
    for (i, line) in lines.iter().enumerate() {
        let (depth, content) = match quote(line) {
            Some((d, rest)) => (d, rest),
            None => (0, line.trim_start()),
        };
        if let Some((marker, open_len, sd)) = state {
            flags[i] = true;
            // 顶格的围栏内，`>` 开头的行只是代码正文（不能按引用栏改判）。
            // 引用内围栏只在**同深度引用内容**上找闭栏；其它行仍算代码区。
            let t = if sd == 0 {
                line.trim()
            } else if depth == sd {
                content.trim()
            } else {
                ""
            };
            let run = t.chars().take_while(|c| *c == marker).count();
            if run >= open_len && t.chars().all(|c| c == marker) {
                state = None;
            }
            states.push(state);
            continue;
        }
        if let Some((marker, open_len, _)) = fence_open(content) {
            flags[i] = true;
            state = Some((marker, open_len, depth));
        }
        states.push(state);
    }
    (flags, states)
}

/// 覆盖 `line` 的代码区（含两端行号）及是否闭合。行不在代码区返回 `None`。
pub fn code_region_bounds(flags: &[bool], line: usize) -> Option<(usize, usize, bool)> {
    if !flags.get(line).copied().unwrap_or(false) {
        return None;
    }
    let mut open = line;
    while open > 0 && flags[open - 1] {
        open -= 1;
    }
    let mut end = line;
    while end + 1 < flags.len() && flags[end + 1] {
        end += 1;
    }
    // 文末仍为 true 且最后一行不是独立围栏记号：按未闭合处理。
    let closed = flags.get(end + 1).copied().unwrap_or(false) || end + 1 < flags.len();
    Some((open, end, closed))
}

struct Line<'a> {
    body: &'a str,
    eol: &'a str,
}

fn split_parts(src: &str) -> Vec<Line<'_>> {
    split_lines_keep_ending(src)
        .into_iter()
        .map(|seg| {
            let body = trim_line_breaks(seg);
            Line {
                body,
                eol: &seg[body.len()..],
            }
        })
        .collect()
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// 行首 `>` 前缀（含其后的一个可选空白）。返回（前导空白, 完整引用前缀, 余下正文）。
fn quote_split(raw: &str) -> (&str, &str) {
    let (_, end, _) = quote_prefix(raw);
    if end == 0 {
        ("", raw)
    } else {
        (&raw[..end], &raw[end..])
    }
}

fn quote_prefix(raw: &str) -> (usize, usize, &str) {
    let head_len: usize = raw
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    let mut end = head_len;
    let mut depth = 0usize;
    loop {
        let rest = &raw[end..];
        let Some(after) = rest.strip_prefix('>') else {
            break;
        };
        depth += 1;
        end += 1;
        let ws = after
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .map(char::len_utf8)
            .take(1)
            .sum::<usize>();
        end += ws;
    }
    if depth == 0 {
        (0, 0, raw)
    } else {
        (head_len, end, &raw[end..])
    }
}

/// 行内列表标记（在引用前缀之后）。
struct ListMark<'a> {
    indent: &'a str,
    kind: char,
    task: Option<bool>,
    content: &'a str,
}

fn list_mark<'a>(rest: &'a str) -> Option<ListMark<'a>> {
    let item = list_item(rest)?;
    let indent_len: usize = rest
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    // quote_prefix 已经把 `>` 剥掉，剩下的是缩进+标记。
    let n = &item;
    let kind = if n.order.is_some() { 'o' } else { 'u' };
    // list_item 的 content 是 rest 的子切片：长度差就是整个标记区的长度。
    let p = rest.len() - n.content.len();
    Some(ListMark {
        indent: &rest[..indent_len],
        kind,
        task: n.task,
        content: &rest[p..],
    })
}

fn atx(rest: &str) -> Option<(usize, &str)> {
    let indent_len: usize = rest
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    let t = &rest[indent_len..];
    let level = t.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = &t[level..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let mut content = after;
    // 去掉开栏后一个可选空白
    if let Some(rest) = content.strip_prefix([' ', '\t']) {
        content = rest;
    }
    // 去可选闭栏（仅在空白之后）
    let trimmed = content.trim_end();
    let hash_start = trimmed.trim_end_matches('#').len();
    if hash_start < trimmed.len()
        && (hash_start == 0 || trimmed[..hash_start].ends_with([' ', '\t']))
    {
        content = &content[..hash_start];
    }
    Some((level, content))
}

fn return_quote(ws: &str, rest: &str) -> String {
    format!("{ws}> {rest}")
}

/// 对触及行做块级格式变换。`src` 是这些行的原文（含各自行尾），`code[i]` 表示该行在代码区。
/// 返回 `None` = 无变化；`Some(text)` = 新文本（行尾、未触及内容原样）。
pub fn format_lines(src: &str, op: MdBlockOp, code: &[bool]) -> Option<String> {
    let parts = split_parts(src);
    let code_at = |i: usize| code.get(i).copied().unwrap_or(false);
    let mut out: Vec<String> = Vec::with_capacity(parts.len());
    match op {
        MdBlockOp::Heading(level) => {
            let level = level.clamp(1, 6);
            let elig: Vec<usize> = (0..parts.len())
                .filter(|&i| !is_blank(parts[i].body) && !code_at(i))
                .collect();
            if elig.is_empty() {
                return None;
            }
            let all_same = elig.iter().all(|&i| {
                let (_, rest) = quote_split(parts[i].body);
                let ws: usize = rest
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .map(char::len_utf8)
                    .sum();
                atx(&rest[ws..]).map(|(l, _)| l) == Some(level)
            });
            for (i, l) in parts.iter().enumerate() {
                if !elig.contains(&i) {
                    out.push(format!("{}{}", l.body, l.eol));
                    continue;
                }
                let (q, rest) = quote_split(l.body);
                let ws: usize = rest
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .map(char::len_utf8)
                    .sum();
                let indent = &rest[..ws];
                let content = atx(&rest[ws..]).map(|(_, c)| c).unwrap_or(&rest[ws..]);
                let new_body = if all_same {
                    format!("{q}{indent}{content}")
                } else if content.is_empty() {
                    format!("{q}{indent}{}", "#".repeat(level))
                } else {
                    format!("{q}{indent}{} {content}", "#".repeat(level))
                };
                out.push(format!("{new_body}{}", l.eol));
            }
        }
        MdBlockOp::BulletList | MdBlockOp::OrderedList | MdBlockOp::TaskList => {
            let elig: Vec<usize> = (0..parts.len())
                .filter(|&i| !is_blank(parts[i].body) && !code_at(i))
                .collect();
            if elig.is_empty() {
                return None;
            }
            let target = match op {
                MdBlockOp::BulletList => 'b',
                MdBlockOp::OrderedList => 'o',
                _ => 't',
            };
            let is_target = |i: usize| -> bool {
                let (_, rest) = quote_split(parts[i].body);
                match list_mark(rest) {
                    Some(m) => match target {
                        'b' => m.kind == 'u' && m.task.is_none(),
                        't' => m.task.is_some(),
                        _ => m.kind == 'o',
                    },
                    None => false,
                }
            };
            let all_target = elig.iter().all(|&i| is_target(i));
            let mut stack: Vec<(String, usize)> = Vec::new();
            for (i, l) in parts.iter().enumerate() {
                if is_blank(l.body) || code_at(i) {
                    out.push(format!("{}{}", l.body, l.eol));
                    continue;
                }
                let (q, rest) = quote_split(l.body);
                let mark = list_mark(rest);
                let plain_indent_len: usize = rest
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .map(char::len_utf8)
                    .sum();
                let indent = mark
                    .as_ref()
                    .map(|m| m.indent)
                    .unwrap_or(&rest[..plain_indent_len]);
                let content = mark
                    .as_ref()
                    .map(|m| m.content)
                    .unwrap_or(&rest[plain_indent_len..]);
                if all_target {
                    out.push(format!("{q}{indent}{content}{}", l.eol));
                    continue;
                }
                let marker = match target {
                    'b' => "- ".to_owned(),
                    't' => "- [ ] ".to_owned(),
                    _ => {
                        let key = format!("{q}{indent}");
                        let next = match stack.iter_mut().find(|(k, _)| *k == key) {
                            Some((_, n)) => {
                                let v = *n;
                                *n += 1;
                                v
                            }
                            None => {
                                stack.push((key, 2));
                                1
                            }
                        };
                        format!("{next}. ")
                    }
                };
                out.push(format!("{q}{indent}{marker}{content}{}", l.eol));
            }
        }
        MdBlockOp::Quote => {
            let elig: Vec<usize> = (0..parts.len())
                .filter(|&i| !is_blank(parts[i].body) && !code_at(i))
                .collect();
            if elig.is_empty() {
                return None;
            }
            let all_quoted = elig.iter().all(|&i| quote(parts[i].body).is_some());
            for (i, l) in parts.iter().enumerate() {
                if is_blank(l.body) || code_at(i) {
                    out.push(format!("{}{}", l.body, l.eol));
                    continue;
                }
                let head_len: usize = l
                    .body
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .map(char::len_utf8)
                    .sum();
                let (ws, rest) = (&l.body[..head_len], &l.body[head_len..]);
                let line_text = if all_quoted {
                    let after_bar = rest.strip_prefix('>').unwrap_or(rest);
                    let after_ws = after_bar.strip_prefix([' ', '\t']).unwrap_or(after_bar);
                    format!("{ws}{after_ws}{}", l.eol)
                } else if quote(l.body).is_some() {
                    // 混合选区：已有引用的行不再叠层，未引用的行补一层。
                    format!("{}{}", l.body, l.eol)
                } else {
                    format!("{}{}", return_quote(ws, rest), l.eol)
                };
                out.push(line_text);
            }
        }
        MdBlockOp::ToggleTask => {
            let mut touched = false;
            for (i, l) in parts.iter().enumerate() {
                if code_at(i) {
                    out.push(format!("{}{}", l.body, l.eol));
                    continue;
                }
                let (q, rest) = quote_split(l.body);
                let Some(m) = list_mark(rest).filter(|m| m.task.is_some()) else {
                    out.push(format!("{}{}", l.body, l.eol));
                    continue;
                };
                let checked = m.task == Some(true);
                let marker_len = rest.len() - m.content.len();
                let prefix = &rest[..marker_len];
                let new_prefix = if checked {
                    prefix.replacen("[x]", "[ ]", 1).replacen("[X]", "[ ]", 1)
                } else {
                    prefix.replacen("[ ]", "[x]", 1)
                };
                out.push(format!("{q}{new_prefix}{}{}", m.content, l.eol));
                touched = true;
            }
            if !touched {
                return None;
            }
        }
        MdBlockOp::CodeBlock => return None,
    }
    let text: String = out.concat();
    (text != src).then_some(text)
}
/// 在原始行里定位任务勾选框：返回（行内字符列, 当前是否勾选）。
/// 只认任务项，非任务行/代码行调用方需自行过滤。
pub fn task_checkbox(line: &str) -> Option<(usize, bool)> {
    let (_, rest) = quote_split(line);
    let m = list_mark(rest)?;
    let checked = m.task?;
    let pre = &rest[..rest.len() - m.content.len()];
    let idx = pre.find('[')? + 1;
    let col = line[..line.len() - rest.len() + idx].chars().count();
    Some((col, checked))
}

/// 把任务框内字符换成目标状态，返回新的整行。
pub fn set_task_checked(line: &str, checked: bool) -> Option<String> {
    let (col, was) = task_checkbox(line)?;
    if was == checked {
        // 实际字符可能是 X/x 的另一种写法，仍返回 None 表示无需变。
        return None;
    }
    let idx = line.char_indices().nth(col)?.0;
    let ch = if checked { 'x' } else { ' ' };
    let end = idx + line[idx..].chars().next()?.len_utf8();
    let mut out = String::with_capacity(line.len());
    out.push_str(&line[..idx]);
    out.push(ch);
    out.push_str(&line[end..]);
    Some(out)
}

/// 任务行期望状态校验：状态不符返回 `None`（预览过期）。
pub fn task_line_if_expected(line: &str, expected: bool) -> Option<String> {
    let (_, checked) = task_checkbox(line)?;
    if checked != expected {
        return None;
    }
    set_task_checked(line, !checked)
}

/// 包一层围栏（未闭合/无围栏时用来包住选区）。返回（内容, 围栏串）。
pub fn fence_for(content: &str) -> String {
    let mut longest = 0usize;
    let mut run = 0usize;
    for c in content.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat(longest.max(2) + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_cover_plain_and_quoted_fences() {
        let doc = "正文\n```rs\n- 不是列表\n> 不是引用\n```\n- 是列表\n> 引用\n> ```\n> **不粗**\n> ```\n后半";
        let lines: Vec<&str> = doc.lines().collect();
        let f = code_line_flags(&lines);
        assert_eq!(
            f,
            vec![false, true, true, true, true, false, false, true, true, true, false]
        );
    }

    #[test]
    fn resumable_scan_matches_full_scan_after_a_cut() {
        let doc = "正文\n```\n- 码\n```\n> ```\n> 引\n> ```\n后";
        let lines: Vec<&str> = doc.lines().collect();
        let full = code_line_flags(&lines);
        for cut in 0..=lines.len() {
            let (a, sa) = code_line_scan(&lines[..cut], None);
            let initial = sa.last().copied().flatten();
            let (b, _) = code_line_scan(&lines[cut..], initial);
            let joined: Vec<bool> = a.into_iter().chain(b).collect();
            assert_eq!(joined, full, "cut={cut}");
        }
    }

    #[test]
    fn headings_toggle_and_preserve_eol() {
        let src = "甲\r\n## 乙 \r\n";
        let out = format_lines(src, MdBlockOp::Heading(2), &[false, false]).unwrap();
        assert_eq!(out, "## 甲\r\n## 乙 \r\n");
        let back = format_lines(&out, MdBlockOp::Heading(2), &[false, false]).unwrap();
        assert_eq!(back, "甲\r\n乙 \r\n");
    }

    #[test]
    fn lists_convert_and_number_per_group() {
        let src = "甲\n乙\n  - 丙\n";
        let out = format_lines(src, MdBlockOp::OrderedList, &[false, false, false]).unwrap();
        assert_eq!(out, "1. 甲\n2. 乙\n  1. 丙\n");
        let task = format_lines(&out, MdBlockOp::TaskList, &[false, false, false]).unwrap();
        assert_eq!(task, "- [ ] 甲\n- [ ] 乙\n  - [ ] 丙\n");
    }

    #[test]
    fn quote_toggles_one_level() {
        let src = "> 甲\n乙\n";
        let out = format_lines(src, MdBlockOp::Quote, &[false, false]).unwrap();
        assert_eq!(out, "> 甲\n> 乙\n");
        let out2 = format_lines(&out, MdBlockOp::Quote, &[false, false]).unwrap();
        assert_eq!(out2, "甲\n乙\n");
    }

    #[test]
    fn task_toggle_and_locate() {
        let src = "- [x] 甲\n- [ ] 乙\n- 丙\n";
        let out = format_lines(src, MdBlockOp::ToggleTask, &[false, false, false]).unwrap();
        assert_eq!(out, "- [ ] 甲\n- [x] 乙\n- 丙\n");
        assert_eq!(task_checkbox("> 1. [X] 甲"), Some((6, true)));
        assert_eq!(
            set_task_checked("- [x] 甲", false).as_deref(),
            Some("- [ ] 甲")
        );
        assert_eq!(task_line_if_expected("- [ ] 甲", true), None);
        assert_eq!(
            task_line_if_expected("- [ ] 甲", false).as_deref(),
            Some("- [x] 甲")
        );
    }

    #[test]
    fn nested_quotes_unquote_one_level_and_lists_keep_the_quote_prefix() {
        let src = "> > 甲\n> > 乙\n";
        let once = format_lines(src, MdBlockOp::Quote, &[false, false]).unwrap();
        assert_eq!(once, "> 甲\n> 乙\n");
        let twice = format_lines(&once, MdBlockOp::Quote, &[false, false]).unwrap();
        assert_eq!(twice, "甲\n乙\n");
        let listed = "> - 甲\n> - 乙\n";
        let numbered = format_lines(listed, MdBlockOp::OrderedList, &[false, false]).unwrap();
        assert_eq!(numbered, "> 1. 甲\n> 2. 乙\n");
        let bullets = format_lines(&numbered, MdBlockOp::BulletList, &[false, false]).unwrap();
        assert_eq!(bullets, "> - 甲\n> - 乙\n");
    }

    #[test]
    fn fence_helpers() {
        assert_eq!(fence_for("普通"), "```");
        assert_eq!(fence_for("a ```` b"), "`````");
    }
}
