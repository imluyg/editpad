//! A8「在文件中查找」core 纯逻辑（设计 docs/find-in-files-design.md）。
//!
//! 三件套：[`walk_files`]（目录遍历，排除规则 + 封顶 + 字典序确定性）、
//! [`find_in_file`]（单文件命中组装：字面/正则/整词）、
//! [`filter_whole_word_text`]（整词过滤的 &str 口径——补齐
//! [`crate::search::filter_whole_word`] 只有 Document 版的缺口）。
//!
//! 已知取舍（设计 §1 披露）：遍历不跟随目录符号链接（防环），符号链
//! 接文件一律跳过（Windows 场景罕见，换无环保证与语义简单）；`.` 开头
//! 的隐藏文件（如 `.gitignore`）参与扫描，文件内容本身常是检索对象。
//! 目录忽略会在内置噪音目录之外读取根及子目录的 `.gitignore`；另外可传
//! 入只作用于本次遍历的包含/排除 glob。

use crate::search::{find_all, find_all_limited, whole_word_bounds_ok, MatchPos};
use std::path::{Path, PathBuf};

/// 无论 `.gitignore` 如何写都会跳过的噪音目录名（防误扫依赖和构建缓存）。
pub const IGNORED_DIRS: &[&str] = &[".git", "node_modules", "target", "dist"];

/// 单文件扫描的大小豁免（字节）：超过即跳过该文件（与保存备份
/// 64 MB 豁免同口径）。执行器在装载前以 metadata 预检。
pub const MAX_SCAN_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// 目录遍历的深度封顶（P148）：`walk_dir` 是递归下降，万级深的目录树
/// （恶意构造或路径异常）可击穿扫描线程栈——栈溢出是进程 abort，
/// catch_unwind 兜不住。96 层远超正常工程嵌套（node_modules ≈15 层）；
/// 超深处静默跳过（与无权限子目录同口径，不算截断）。
pub const MAX_WALK_DEPTH: usize = 96;

/// 遍历结果：文件按全路径**字典序**（跨目录确定性——read_dir 顺序平
/// 台相关，展示与测试都要求稳定）；`truncated` = 实际遇到的文件数超
/// 过封顶（超出者不收入，与「截断明示」的 UI 口径对应）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkOutput {
    pub files: Vec<PathBuf>,
    pub truncated: bool,
}

/// 一次目录遍历的用户过滤条件（glob 语法，`/` 为路径分隔符）。
///
/// 空 `include` = 不限制；非空时文件必须至少匹配一条。`exclude` 命中的
/// 文件或目录整棵跳过。模式不含 `/` 时匹配名字末段，含 `/` 时匹配相对
/// 扫描根的完整路径。`.gitignore` 与内置噪音目录先于这些过滤生效。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalkFilter {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone)]
struct PatternRule {
    pattern: Vec<char>,
    anchored: bool,
    dir_only: bool,
    negated: bool,
}

impl PatternRule {
    /// 解析单条规则；`git_style` 时识别 `#` 注释和 `!` 反选。
    fn parse(line: &str, git_style: bool) -> Option<Self> {
        let mut text = line.trim_end_matches('\r').trim();
        if text.is_empty() || (git_style && text.starts_with('#')) {
            return None;
        }
        let negated = if git_style && text.starts_with('!') {
            text = &text[1..];
            true
        } else {
            false
        };
        let mut anchored = false;
        if let Some(rest) = text.strip_prefix('/') {
            anchored = true;
            text = rest;
        }
        let mut dir_only = false;
        if text.ends_with('/') {
            dir_only = true;
            text = text.trim_end_matches('/');
        }
        if text.is_empty() {
            return None;
        }
        if text.contains('/') {
            anchored = true;
        }
        Some(Self {
            pattern: text.chars().collect(),
            anchored,
            dir_only,
            negated,
        })
    }

    fn matches(&self, rel: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        let target = if self.anchored {
            rel
        } else {
            rel.rsplit('/').next().unwrap_or(rel)
        };
        glob_match(&self.pattern, target)
    }
}

struct IgnoreLayer {
    base: String,
    rules: Vec<PatternRule>,
}

fn load_ignore_rules(dir: &Path) -> Vec<PatternRule> {
    let Ok(text) = std::fs::read_to_string(dir.join(".gitignore")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| PatternRule::parse(line, true))
        .collect()
}

fn ignored_by_layers(rel: &str, is_dir: bool, layers: &[IgnoreLayer]) -> bool {
    let mut ignored = false;
    for layer in layers {
        let local = if layer.base.is_empty() {
            rel
        } else {
            let Some(rest) = rel.strip_prefix(&layer.base) else {
                continue;
            };
            let Some(rest) = rest.strip_prefix('/') else {
                continue;
            };
            rest
        };
        for rule in &layer.rules {
            if rule.matches(local, is_dir) {
                ignored = !rule.negated;
            }
        }
    }
    ignored
}

fn matches_any(rules: &[PatternRule], rel: &str, is_dir: bool) -> bool {
    rules.iter().any(|rule| rule.matches(rel, is_dir))
}

/// 单条 glob：`*`/`?` 不跨 `/`，`**` 跨目录，支持 `[abc]`、范围与 `[!a]`，
/// 反斜杠转义下一个字符。用状态图搜索，避免大路径上的指数回溯。
fn glob_match(pattern: &[char], text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    let (p_len, t_len) = (pattern.len(), text.len());
    let mut seen = vec![vec![false; t_len + 1]; p_len + 1];
    let mut stack = vec![(0usize, 0usize)];
    while let Some((pi, ti)) = stack.pop() {
        if seen[pi][ti] {
            continue;
        }
        seen[pi][ti] = true;
        if pi == p_len {
            if ti == t_len {
                return true;
            }
            continue;
        }
        match pattern[pi] {
            '*' => {
                let mut next = pi + 1;
                while next < p_len && pattern[next] == '*' {
                    next += 1;
                }
                if next - pi >= 2 {
                    // 跨目录的 `**`；紧邻的 `**/` 可以先吃掉任意前缀
                    if next < p_len && pattern[next] == '/' {
                        stack.push((next + 1, ti));
                    } else {
                        stack.push((next, ti));
                    }
                    if ti < t_len {
                        stack.push((pi, ti + 1));
                    }
                } else {
                    stack.push((next, ti));
                    if ti < t_len && text[ti] != '/' {
                        stack.push((pi, ti + 1));
                    }
                }
            }
            '?' => {
                if ti < t_len && text[ti] != '/' {
                    stack.push((pi + 1, ti + 1));
                }
            }
            '[' => {
                if ti < t_len && text[ti] != '/' {
                    if let Some((next, matched)) = match_class(pattern, pi, text[ti]) {
                        if matched {
                            stack.push((next, ti + 1));
                        }
                    } else if text[ti] == '[' {
                        stack.push((pi + 1, ti + 1));
                    }
                }
            }
            '\\' => {
                if pi + 1 < p_len && ti < t_len && pattern[pi + 1] == text[ti] {
                    stack.push((pi + 2, ti + 1));
                }
            }
            ch => {
                if ti < t_len && ch == text[ti] {
                    stack.push((pi + 1, ti + 1));
                }
            }
        }
    }
    false
}

/// 尝试从 `start` 的 `[` 起匹配一个字符类；返回闭合 `]` 之后的位置与是否命中。
fn match_class(pattern: &[char], start: usize, ch: char) -> Option<(usize, bool)> {
    let mut i = start + 1;
    if i >= pattern.len() {
        return None;
    }
    let negated = pattern[i] == '!' || pattern[i] == '^';
    if negated {
        i += 1;
    }
    let mut matched = false;
    let mut first = true;
    while i < pattern.len() {
        if pattern[i] == ']' && !first {
            return Some((i + 1, matched != negated));
        }
        first = false;
        let low = if pattern[i] == '\\' && i + 1 < pattern.len() {
            i += 1;
            pattern[i]
        } else {
            pattern[i]
        };
        if i + 2 < pattern.len() && pattern[i + 1] == '-' && pattern[i + 2] != ']' {
            let mut end_i = i + 2;
            let high = if pattern[end_i] == '\\' && end_i + 1 < pattern.len() {
                end_i += 1;
                pattern[end_i]
            } else {
                pattern[end_i]
            };
            if low <= ch && ch <= high {
                matched = true;
            }
            i = end_i + 1;
        } else {
            if low == ch {
                matched = true;
            }
            i += 1;
        }
    }
    None
}

// 测试钩子（O-13 早退契约）：`walk_dir` 里 `std::fs::read_dir` 的**调用次数**。
//
// 「封顶后不再进剩余目录」在返回值上完全不可观测（收与不收结果同为前
// `max_files` 个），而耗时断言在本仓库不被接受（忙机器既可能假红也可能假绿，
// 台账 P69 已为此降级过一项）；syscall 次数是与机器性能无关的**次数**命题，
// 与 app 层 `EditorCore::line_text_calls` 同形状，生产构建整块不参与编译。
#[cfg(test)]
thread_local! {
    static READ_DIR_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 递归遍历 `root` 下的普通文件。跳过：`.` 开头的隐藏目录、
/// [`IGNORED_DIRS`] 中的目录、一切符号链接（目录防环，文件防出界）。
/// 无权限 / 已消失的子目录静默跳过（不中断整个扫描）。
///
/// `max_files` = 文件数封顶（0 = 不收任何文件，遇到文件即判截断）。
pub fn walk_files(root: &Path, max_files: usize) -> WalkOutput {
    walk_files_filtered(root, max_files, &WalkFilter::default())
}

/// 带用户包含/排除过滤的 [`walk_files`]。
///
/// 根与进入的每个非隐藏子目录都会读取 `.gitignore`（后匹配的规则优先，
/// 子目录规则只作用于该子树，`!` 可反选）；内置噪音目录始终跳过。
pub fn walk_files_filtered(root: &Path, max_files: usize, filter: &WalkFilter) -> WalkOutput {
    let mut out = WalkOutput {
        files: Vec::new(),
        truncated: false,
    };
    let include: Vec<PatternRule> = filter
        .include
        .iter()
        .filter_map(|pattern| PatternRule::parse(pattern, false))
        .collect();
    let exclude: Vec<PatternRule> = filter
        .exclude
        .iter()
        .filter_map(|pattern| PatternRule::parse(pattern, false))
        .collect();
    let mut layers = Vec::new();
    walk_dir(
        root,
        "",
        max_files,
        0,
        &mut out,
        &mut layers,
        &include,
        &exclude,
    );
    out.files.sort();
    out.files.dedup();
    out
}

#[allow(clippy::too_many_arguments)]
fn walk_dir(
    dir: &Path,
    base_rel: &str,
    max_files: usize,
    depth: usize,
    out: &mut WalkOutput,
    layers: &mut Vec<IgnoreLayer>,
    include: &[PatternRule],
    exclude: &[PatternRule],
) {
    // O-13：封顶已判 → 逐层立即收口。旧实现只在当前目录 return，父层的
    // for 继续对**剩余每个目录** read_dir + 判文件——20k 上限之后面对百万
    // 条目树全是白做的 syscall。收口点放在函数首与循环首，递归的每一层都受管。
    if out.truncated {
        return;
    }
    // P148：深度封顶——超深处整棵子树跳过（递归下降无界曾可击穿栈）
    if depth >= MAX_WALK_DEPTH {
        return;
    }
    #[cfg(test)]
    READ_DIR_CALLS.with(|c| c.set(c.get() + 1));
    // read_dir 失败（无权限/已消失）：跳过该子树，不中断
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let rules = load_ignore_rules(dir);
    let pushed_layer = if rules.is_empty() {
        false
    } else {
        layers.push(IgnoreLayer {
            base: base_rel.to_owned(),
            rules,
        });
        true
    };
    for entry in entries.flatten() {
        if out.truncated {
            break; // 同上：封顶后连剩余条目都不必再看
        }
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let rel = if base_rel.is_empty() {
            name.to_string()
        } else {
            format!("{base_rel}/{name}")
        };
        if ft.is_dir() {
            // 隐藏目录（`.` 开头）与噪音目录常量：整棵子树跳过
            if name.starts_with('.') || IGNORED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            if ignored_by_layers(&rel, true, layers) || matches_any(exclude, &rel, true) {
                continue;
            }
            walk_dir(
                &entry.path(),
                &rel,
                max_files,
                depth + 1,
                out,
                layers,
                include,
                exclude,
            );
        } else if ft.is_file() {
            if ignored_by_layers(&rel, false, layers) || matches_any(exclude, &rel, false) {
                continue;
            }
            if !include.is_empty() && !matches_any(include, &rel, false) {
                continue;
            }
            if out.files.len() >= max_files {
                out.truncated = true; // 封顶后仍遇到真实文件 → 截断明示
                break;
            }
            out.files.push(entry.path());
        }
        // 符号链接（file_type 既非 dir 也非 file）：一律跳过（防环）
    }
    if pushed_layer {
        layers.pop();
    }
}

/// 单文件命中组装（设计 §3.2）。字面走 `crate::search::find_all_limited`
/// （封顶即早退）、正则走 [`crate::search::find_all_regex_compiled_limited`]
/// （取满封顶即收工，剩余正文不匹配）；整词只作用于字面模式（正则的
/// 边界语义由模式自身表达，与编辑器查找栏同口径）。`max_hits` = 单文件命中
/// 封顶，超出截断（截断事实由调用方按总量口径统一明示）。
///
/// **正则无效返回空表**（UI 层启动扫描前已预校验，此处兜底不 panic）；
/// 但正则**运行期**失败（回溯超限等）不在这里吞——那是本文件之外的调用方
/// 需要区分的第二件事，走 [`find_in_file_with`] 的 `Err`。
///
/// 结果恒等于「全量扫描 → 按同一顺序取前 `max_hits` 个」，见
/// `tests/find_in_files.rs` 的对拍用例。
pub fn find_in_file(
    text: &str,
    query: &str,
    case_sensitive: bool,
    regex: bool,
    whole_word: bool,
    max_hits: usize,
) -> Vec<MatchPos> {
    // 与 find_in_file_with 同一具身体（S-4：孪生不各写一份）：本函数的
    // 「无效即空表」是它对 UI 预校验的既有承诺，运行期失败在此降级为空。
    let Some(matcher) = FifMatcher::build(query, case_sensitive, regex) else {
        return Vec::new();
    };
    find_in_file_with(text, &matcher, whole_word, max_hits).unwrap_or_default()
}

/// 字面模式的命中装配（[`find_in_file`] 与 [`find_in_file_with`] 共用）。
///
/// **O-13：封顶只在「字面 + 非整词」路径下推进扫描内核**——
/// [`crate::search::find_all_limited`] 取满 `max_hits` 即早退，不再
/// 「先全收再截断」（旧路径在 64MB 文件搜 `the` 要先收约 100 万个
/// `MatchPos`、24B/个，然后丢弃尾部）。
///
/// 整词路径**不能**提前封顶：[`filter_whole_word_text`] 只会减少命中，
/// 若先截断原始命中再过滤，`max_hits` 个原始命中过滤后可能只剩几个，
/// 比「全量过滤再截断」少报（口径必须与编辑器查找栏的整词计数一致）。
fn literal_hits(
    text: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    max_hits: usize,
) -> Vec<MatchPos> {
    if whole_word {
        filter_whole_word_text(text, find_all(text, query, case_sensitive))
    } else {
        find_all_limited(text, query, case_sensitive, max_hits)
    }
}

/// P146：预编译查找器——FIF 扫描对至多 2 万文件逐个匹配，
/// 正则曾每文件重新编译一次（O(文件数) 次编译放大）。编译一次、
/// [`find_in_file_with`] 跨文件复用；字面模式零成本直通。
pub enum FifMatcher {
    Literal { query: String, case_sensitive: bool },
    Regex(fancy_regex::Regex),
}

impl FifMatcher {
    /// 组装查找器：正则模式编译失败返回 None（与 find_in_file 的
    /// 「正则无效返回空表」口径一致，调用方据此整批提前收尾）。
    pub fn build(query: &str, case_sensitive: bool, regex: bool) -> Option<Self> {
        if regex {
            Some(Self::Regex(
                crate::search::compile_regex(query, case_sensitive).ok()?,
            ))
        } else {
            Some(Self::Literal {
                query: query.to_owned(),
                case_sensitive,
            })
        }
    }

    /// 批量替换的纯计算（**不落盘**）：与 [`find_in_file_with`] 共用同一个
    /// matcher 与整词口径，调用方负责编码识别、备份与原子保存。
    /// 返回 `(新文本, 替换次数)`；正则运行期错误（回溯超限等）上抛，
    /// 与 `find_in_file_with` 的 Err 口径一致。
    pub fn replace_all(
        &self,
        text: &str,
        replacement: &str,
        whole_word: bool,
    ) -> Result<(String, usize), String> {
        match self {
            Self::Literal {
                query,
                case_sensitive,
            } => {
                let out = if whole_word {
                    crate::search::replace_all_word(text, query, replacement, *case_sensitive)
                } else {
                    crate::search::replace_all(text, query, replacement, *case_sensitive)
                };
                Ok(out)
            }
            Self::Regex(re) => {
                // 计数与替换分两趟：try_replacen 不把「命中次数」交回来，
                // 而运行期错误必须在计数趟就上抛（不能静默报 0 处）。
                let mut count = 0usize;
                for m in re.find_iter(text) {
                    m.map_err(|e| e.to_string())?;
                    count += 1;
                }
                if count == 0 {
                    return Ok((text.to_owned(), 0));
                }
                let out = re
                    .try_replacen(text, 0, replacement)
                    .map_err(|e| e.to_string())?;
                Ok((out.into_owned(), count))
            }
        }
    }
}

/// 单文件命中组装的复用版：命中口径与 [`find_in_file`] 完全一致
/// （整词只作用于字面模式），只是正则来自预编译的 [`FifMatcher`]。
///
/// **`Err` = 这个文件没能完成匹配**（fancy-regex 的运行期错误，最常见是
/// 回溯超限——引擎默认上限 100 万步，见 `search::regex_replace_propagates_
/// runtime_errors_instead_of_panic`）。调用方必须把它与「扫完但零命中」
/// 分开报：两者都当成零命中，就等于替用户把一个坏查询伪装成一个好答案。
///
/// ⚠️ `Err` 的可见范围是**前 `max_hits` 条之内**：正则档取满封顶即收工
/// （[`crate::search::find_all_regex_compiled_limited`]），封顶之后才发生的
/// 回溯超限不再上抛——那批命中本来就不报，而"跑完整个文件"换来一个用户
/// 已经看不到的错误，代价是整份命中表先物化（64MB 文件查 `.` ≈ GB 级）。
/// 封顶之前的失败一条不漏（见测试 `find_in_file_with_reports_regex_
/// runtime_error_not_empty_hits`）。
pub fn find_in_file_with(
    text: &str,
    matcher: &FifMatcher,
    whole_word: bool,
    max_hits: usize,
) -> Result<Vec<MatchPos>, String> {
    let mut hits = match matcher {
        FifMatcher::Regex(re) => {
            crate::search::find_all_regex_compiled_limited(text, re, max_hits)?
        }
        FifMatcher::Literal {
            query,
            case_sensitive,
        } => literal_hits(text, query, *case_sensitive, whole_word, max_hits),
    };
    // 只有整词档还靠这一刀：原始命中必须全量扫（过滤只减不增，先截后滤会
    // 少报），截断只能发生在过滤之后。字面非整词与正则两档已在内核里取满即停。
    hits.truncate(max_hits);
    Ok(hits)
}

/// [`crate::search::filter_whole_word`] 的 &str 版：只保留命中起点前
/// 一字符与终点后一字符**均非词字符**的命中（行首/行尾视为边界）；
/// 跨行命中（`len_chars` 含行界单元，行内边界语义不成立）一律保留。
///
/// 边界判定与 Document 版共用同一个 `whole_word_bounds_ok`（O-12 起
/// 单实现，杜绝两份逻辑各改一处）。
///
/// 行界口径与 [`crate::search::find_all`] 对齐（P147）：切行复用同一
/// [`for_each_line`](crate::search::for_each_line)——行界全集为
/// `\r\n` / 孤立 `\r` / `\n` / VT / FF / NEL / LS / PS。曾自写
/// `find(['\r','\n'])` 切行：VT 等之后的命中行号大于过滤器自身推进的
/// 行号，被防御分支按「行号越界」整体丢弃（`ab\u{000B}cd` 查 `cd`
/// 整词返回 0 命中，应为 1）。`hits` 须按行序升序（`find_all` /
/// `find_all_regex` 的输出序）。
pub fn filter_whole_word_text(text: &str, hits: Vec<MatchPos>) -> Vec<MatchPos> {
    let mut out = Vec::with_capacity(hits.len());
    let mut pending = hits.into_iter().peekable();
    crate::search::for_each_line(text, |line_idx, content| {
        // 只为本行确有命中时切 Vec（无命中行零分配，大文件不再逐行小分配）
        if !matches!(pending.peek(), Some(h) if h.line == line_idx) {
            return;
        }
        let content: Vec<char> = content.chars().collect();
        while let Some(hit) = pending.peek().copied() {
            if hit.line < line_idx {
                pending.next();
                continue; // 行号回退：防御性丢弃（正常输出序不出现）
            }
            if hit.line > line_idx {
                break; // 本行无命中，交由后续行处理
            }
            pending.next();
            if whole_word_bounds_ok(&content, hit) {
                out.push(hit);
            }
        }
    });
    // 行界之后仍有残留命中（行号越过末行）按防御口径丢弃
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 统一落盘入口：工作区根 target/test-scratch（cargo clean 可回收）。
    fn scratch(tag: &str) -> PathBuf {
        crate::test_scratch::dir(&format!("fif-{tag}"))
    }

    #[test]
    fn fif_matcher_replace_all_matches_find_semantics() {
        let literal = FifMatcher::build("a", false, false).expect("字面 matcher");
        let (out, n) = literal.replace_all("A a b", "X", false).unwrap();
        assert_eq!((out.as_str(), n), ("X X b", 2), "大小写不敏感 + 全局");

        let word = FifMatcher::build("cat", true, false).expect("字面 matcher");
        let (out, n) = word.replace_all("cat concat cat", "dog", true).unwrap();
        assert_eq!((out.as_str(), n), ("dog concat dog", 2), "整词只替换独立词");

        let regex = FifMatcher::build("(a)(b)", true, true).expect("正则 matcher");
        let (out, n) = regex.replace_all("ab", "$2$1", false).unwrap();
        assert_eq!(
            (out.as_str(), n),
            ("ba", 1),
            "组引用按 fancy-regex 语法展开"
        );

        let zero = FifMatcher::build("(?m)^", true, true).expect("正则 matcher");
        let (out, n) = zero.replace_all("a\nb", "> ", false).unwrap();
        assert_eq!((out.as_str(), n), ("> a\n> b", 2), "零宽命中也要计数并替换");
    }

    #[test]
    fn walk_files_stops_reading_sibling_dirs_once_capped() {
        // O-13 早退契约：封顶判定后**逐层收口**，剩余目录连 read_dir 都不发。
        // 用 syscall 次数而非耗时作证据：旧实现在此处会对剩余 4 个目录继续
        // read_dir（计数 7），新实现只读到触发截断的那个目录（计数 3）——
        // 返回值两边完全相同，光看 WalkOutput 判不出差别。
        let root = scratch("cap-early-exit");
        for i in 0..6 {
            let dir = root.join(format!("d{i}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("f.txt"), "x").unwrap();
        }

        // 未触顶：root + 6 个子目录 = 7 次 read_dir，收满 6 个文件、不判截断
        READ_DIR_CALLS.with(|c| c.set(0));
        let out = walk_files(&root, 100);
        let full = READ_DIR_CALLS.with(|c| c.get());
        assert_eq!(out.files.len(), 6);
        assert!(!out.truncated);
        assert_eq!(full, 7, "对照项：整棵树都要读到");

        // 触顶：只走进「收满的那一个」与「判截断的那一个」子目录
        READ_DIR_CALLS.with(|c| c.set(0));
        let out = walk_files(&root, 1);
        let capped = READ_DIR_CALLS.with(|c| c.get());
        assert_eq!(out.files.len(), 1, "封顶 1 只留 1 个");
        assert!(out.truncated, "封顶后仍遇真实文件 → 截断明示");
        assert_eq!(
            capped, 3,
            "read_dir 次数应为 root+2 个子目录（改前为 7：剩余 4 个目录白读）"
        );

        // 封顶 0：走进第一个子目录即判截断，其余 5 个目录不再 read_dir
        READ_DIR_CALLS.with(|c| c.set(0));
        let out = walk_files(&root, 0);
        let zero = READ_DIR_CALLS.with(|c| c.get());
        assert!(out.files.is_empty() && out.truncated);
        assert_eq!(zero, 2, "root + 第一个子目录即收口（改前为 7）");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn find_all_limited_is_exactly_the_find_all_prefix() {
        // 封顶不得改变命中序列：与 find_all 的前缀逐点相等（含 0、超量、
        // 跨行查询走全量分支、CRLF/孤立 CR、多字节列号）
        let long_line = "x ".repeat(500);
        let texts = [
            "",
            "x x x x x",
            "the cat\nthe bat the\n",
            "a\r\nb\r\na\r\na",
            "中文中文\n🚀中🚀\n",
            &long_line,
        ];
        for text in texts {
            for query in ["x", "the", "中", "🚀", "a", "\n", "a\na", ""] {
                for cs in [true, false] {
                    let all = find_all(text, query, cs);
                    for limit in [0usize, 1, 2, 7, 999, usize::MAX] {
                        let mut want = all.clone();
                        want.truncate(limit);
                        assert_eq!(
                            find_all_limited(text, query, cs, limit),
                            want,
                            "text={text:?} query={query:?} cs={cs} limit={limit}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn regex_cap_stops_the_engine_once_the_limit_is_full() {
        // L-20：封顶下推进正则跨度内核。返回条数与 capacity 都分不清「取满即停」
        // 与「扫完全程再截断」——两者结果一字不差，只有"内核被喂了几条跨度"能分开，
        // 而那正是 GB 级临时内存与 24KB 的差别。
        let text = "a1 ".repeat(2_000);
        let matcher = FifMatcher::build(r"\d", true, true).unwrap();

        // 对照项：不封顶时内核逐条物化（否则本用例是空转，红不出任何东西）
        crate::search::take_regex_spans_pushed();
        let all = find_in_file_with(&text, &matcher, false, usize::MAX).unwrap();
        assert_eq!(all.len(), 2_000, "用例前提：命中数 ≫ 上限");
        assert_eq!(
            crate::search::take_regex_spans_pushed(),
            2_000,
            "对照项：全量档逐条物化"
        );

        crate::search::take_regex_spans_pushed();
        let hits = find_in_file_with(&text, &matcher, false, 3).unwrap();
        assert_eq!(
            crate::search::take_regex_spans_pushed(),
            3,
            "改前为 2 000：整表物化再 truncate"
        );
        assert_eq!(
            hits,
            all.iter().take(3).copied().collect::<Vec<_>>(),
            "前 3 条与全量扫描逐点相等（早退不许漏掉任何一条该报的命中）"
        );
        // 手算坐标：前缀对拍两边共用同一份换算，钉不住"跨度被挪位/终点写成起点"
        // 这一类形状（那种错两边一起错）。夹具 "a1 "×2000 无换行，`\d` 命中在第
        // 1/4/7 列、各 1 字符。
        assert_eq!(
            hits.iter()
                .map(|h| (h.line, h.col, h.len_chars))
                .collect::<Vec<_>>(),
            vec![(0, 1, 1), (0, 4, 1), (0, 7, 1)],
            "封顶档的换算结果与改前逐格相同（早退没把游标推进的起点状态带错）"
        );

        // 封顶 0：连一次引擎都不必驱动
        crate::search::take_regex_spans_pushed();
        assert!(find_in_file_with(&text, &matcher, false, 0)
            .unwrap()
            .is_empty());
        assert_eq!(
            crate::search::take_regex_spans_pushed(),
            0,
            "封顶 0 = 整档不跑，不是跑完再丢弃"
        );
    }
}
