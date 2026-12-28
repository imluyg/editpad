//! A8「在文件中查找」Phase 1：core 三纯函数单测（设计
//! docs/find-in-files-design.md §7 Phase 1）。
//!
//! 钉住契约：walk_files 的排除规则（隐藏目录/噪音目录常量）、文件数
//! 封顶与截断明示、跨目录字典序确定性；find_in_file 的字面/正则/整
//! 词/单文件封顶组装；filter_whole_word_text 的行界口径（\r\n / 孤立
//! \r / \n 皆行界）、行首尾边界、跨行命中保留。

use editpad_core::{
    filter_whole_word_text, find_all, find_all_regex, find_in_file, walk_files,
    walk_files_filtered, WalkFilter, WalkOutput, IGNORED_DIRS,
};
use std::path::PathBuf;

/// 测试专用临时目录（进程级唯一子目录，测试尾部自行清理）——
/// boundary_inputs.rs 的 scratch 同款。
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("editpad-fif-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&root); // 上次残留清场
        std::fs::create_dir_all(&root).expect("创建临时目录失败");
        Scratch { root }
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("创建子目录失败");
        }
        std::fs::write(&path, content).expect("写文件失败");
        path
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let path = self.root.join(rel);
        std::fs::create_dir_all(&path).expect("创建子目录失败");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn names(out: &WalkOutput) -> Vec<String> {
    out.files
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
        .collect()
}

fn rel_names(root: &std::path::Path, out: &WalkOutput) -> Vec<String> {
    let mut names: Vec<String> = out
        .files
        .iter()
        .map(|p| {
            p.strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    names.sort();
    names
}

// ---------- walk_files ----------

#[test]
fn walk_files_skips_hidden_and_ignored_dirs_and_is_deterministic() {
    let s = Scratch::new("walk");
    s.write("a.txt", "hello");
    s.write("sub/b.txt", "world");
    s.write(".hidden/h.txt", "secret");
    s.write("node_modules/n.js", "js");
    s.write("target/t.rs", "rust");
    s.dir("empty_dir");

    let out = walk_files(&s.root, 100);
    assert_eq!(
        names(&out),
        vec!["a.txt".to_owned(), "b.txt".to_owned()],
        "隐藏目录与噪音目录整棵跳过；文件按字典序"
    );
    assert!(!out.truncated);

    // 确定性：重复调用结果逐路径相等
    let again = walk_files(&s.root, 100);
    assert_eq!(out, again, "跨目录字典序确定性（read_dir 顺序无关）");

    // 隐藏文件（`.` 开头的文件）参与扫描：排除规则只作用于目录，
    // .gitignore 这类文件内容本身常是检索对象（模块注释钉契约）
    s.write(".dotfile", "content");
    let out = walk_files(&s.root, 100);
    assert!(names(&out).contains(&".dotfile".to_owned()));
}

#[test]
fn walk_files_cap_and_truncated_flag() {
    let s = Scratch::new("cap");
    s.write("1.txt", "");
    s.write("2.txt", "");
    s.write("3.txt", "");

    // 恰好等于封顶：不判截断
    let out = walk_files(&s.root, 3);
    assert_eq!(out.files.len(), 3);
    assert!(!out.truncated, "文件数恰等于封顶 = 未截断");

    // 超过封顶：截断明示，只保留前 max 个
    let out = walk_files(&s.root, 2);
    assert_eq!(out.files.len(), 2);
    assert!(out.truncated);

    // 封顶 0：不收任何文件，遇文件即截断
    let out = walk_files(&s.root, 0);
    assert!(out.files.is_empty());
    assert!(out.truncated);

    // 空目录：无文件无截断
    let empty = Scratch::new("cap-empty");
    let out = walk_files(&empty.root, 10);
    assert!(out.files.is_empty() && !out.truncated);
}

#[test]
fn walk_files_nested_dirs_recursed_and_root_file_only_tree() {
    let s = Scratch::new("deep");
    s.write("x/y/z/deep.txt", "deep");
    let out = walk_files(&s.root, 10);
    assert_eq!(names(&out), vec!["deep.txt".to_owned()]);

    // 不存在的根：空结果不 panic（无权限/已消失同口径静默跳过）
    let missing = s.root.join("no_such_dir");
    let out = walk_files(&missing, 10);
    assert!(out.files.is_empty() && !out.truncated);
}

/// `.gitignore` 的注释/空行、锚定与尾斜杠、反选、`*`/`**` 和嵌套作用域；
/// 内置噪音目录优先，不能被反选救回。
#[test]
fn walk_files_honors_gitignore_rules_and_nested_scopes() {
    let s = Scratch::new("gitignore");
    s.write(
        ".gitignore",
        "# comment\n\nignored.txt\n*.log\n!keep.log\n/root-only.tmp\nbuild/\nsub/*.gen\ntmp/*.txt\n!tmp/keep.txt\ndeep/**/target.txt\n**/cache/\nnode_modules/keep.txt\n",
    );
    s.write("ignored.txt", "x");
    s.write("sub/ignored.txt", "x");
    s.write("root-only.tmp", "x");
    s.write("sub/root-only.tmp", "x");
    s.write("a.log", "x");
    s.write("keep.log", "x");
    s.write("sub/keep.log", "x");
    s.write("build/out.txt", "x");
    s.write("sub/x.gen", "x");
    s.write("sub/deep/x.gen", "x");
    s.write("tmp/a.txt", "x");
    s.write("tmp/keep.txt", "x");
    s.write("tmp/deep/b.txt", "x");
    s.write("deep/target.txt", "x");
    s.write("deep/a/target.txt", "x");
    s.write("deep/a/keep.txt", "x");
    s.write("src/cache/c.txt", "x");
    s.write("src/cache.txt", "x");
    s.write("nested/.gitignore", "*.secret\n!allowed.secret\n");
    s.write("nested/a.secret", "x");
    s.write("nested/allowed.secret", "x");
    s.write("nested/deeper/b.secret", "x");
    s.write("nested/deeper/allowed.secret", "x");
    s.write("node_modules/keep.txt", "x");

    let out = walk_files(&s.root, 100);
    assert!(!out.truncated);
    assert_eq!(
        rel_names(&s.root, &out),
        vec![
            ".gitignore",
            "deep/a/keep.txt",
            "keep.log",
            "nested/.gitignore",
            "nested/allowed.secret",
            "nested/deeper/allowed.secret",
            "src/cache.txt",
            "sub/deep/x.gen",
            "sub/keep.log",
            "sub/root-only.tmp",
            "tmp/deep/b.txt",
            "tmp/keep.txt",
        ],
        "根规则与嵌套规则按作用域叠加；反选只救回未被目录忽略的项"
    );
}

/// 用户包含/排除：无斜杠模式按末段匹配，含斜杠按相对根路径匹配；
/// 排除目录整棵跳过；包含过滤后的文件才计入封顶。
#[test]
fn walk_files_filtered_applies_include_exclude_and_counts_only_kept_files() {
    let s = Scratch::new("filter");
    for rel in [
        "a.rs",
        "b.rs",
        "c.md",
        "sub/a.rs",
        "sub/b.md",
        "sub/deep/c.rs",
        "vendor/v.rs",
    ] {
        s.write(rel, "x");
    }

    let only_mixed = WalkFilter {
        include: vec!["[ab].rs".into(), "sub/*.md".into()],
        exclude: vec!["sub/deep".into()],
    };
    let out = walk_files_filtered(&s.root, 100, &only_mixed);
    assert_eq!(
        rel_names(&s.root, &out),
        vec!["a.rs", "b.rs", "sub/a.rs", "sub/b.md"],
        "字符类、锚定包含与目录排除同时生效"
    );
    assert!(!out.truncated);

    let narrowed = WalkFilter {
        include: vec!["*.rs".into()],
        exclude: vec!["vendor/**".into(), "sub".into()],
    };
    let out = walk_files_filtered(&s.root, 100, &narrowed);
    assert_eq!(rel_names(&s.root, &out), vec!["a.rs", "b.rs"]);
    let out = walk_files_filtered(&s.root, 2, &narrowed);
    assert_eq!(out.files.len(), 2);
    assert!(!out.truncated, "恰好等于封顶不算截断");

    let include_missing = WalkFilter {
        include: vec!["*.rs".into()],
        exclude: vec!["sub".into(), "vendor".into()],
    };
    let out = walk_files_filtered(&s.root, 0, &include_missing);
    assert!(out.truncated, "过滤后仍有候选文件时照常判截断");

    let only_exclude = WalkFilter {
        include: Vec::new(),
        exclude: vec!["vendor/**".into()],
    };
    let out = walk_files_filtered(&s.root, 100, &only_exclude);
    assert_eq!(
        rel_names(&s.root, &out),
        vec![
            "a.rs",
            "b.rs",
            "c.md",
            "sub/a.rs",
            "sub/b.md",
            "sub/deep/c.rs"
        ],
        "空包含 = 全部，仅排除 vendor"
    );
}

// ---------- find_in_file ----------

#[test]
fn find_in_file_literal_case_and_whole_word() {
    let text = "Word word words wordy Word\nword";

    // 字面不分大小写：6 处
    let hits = find_in_file(text, "word", false, false, false, 100);
    assert_eq!(hits.len(), 6);
    // 字面区分大小写：4 处（word/words/wordy/word 的四个小写前缀）
    assert_eq!(find_in_file(text, "word", true, false, false, 100).len(), 4);

    // 整词（字面模式才生效）：不分大小写下保留 4 处独立词——
    // Word(0,0)、word(0,5)、Word(0,21)、word(1,0)；words/wordy 剔除
    let hits = find_in_file(text, "word", false, false, true, 100);
    assert_eq!(hits.len(), 4, "words/wordy 的命中被整词过滤剔除");
    assert_eq!(
        hits.iter().map(|h| (h.line, h.col)).collect::<Vec<_>>(),
        vec![(0, 0), (0, 5), (0, 22), (1, 0)]
    );

    // 正则模式下整词不生效（边界语义由模式自身表达）
    let re_hits = find_in_file(text, "word", false, true, false, 100);
    let re_hits_ww = find_in_file(text, "word", false, true, true, 100);
    assert_eq!(re_hits, re_hits_ww);
    assert_eq!(re_hits.len(), 6);
}

#[test]
fn find_in_file_regex_and_invalid_regex_fallback() {
    let text = "a1 b22 c333";

    let hits = find_in_file(text, r"\d+", true, true, false, 100);
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].len_chars, 1);
    assert_eq!(hits[2].len_chars, 3, "正则命中跨度 = 实际匹配长度");

    // 无效正则：空表兜底不 panic（UI 层已预校验，此处是竞态防御）
    assert!(find_in_file(text, "(unclosed", true, true, false, 100).is_empty());
}

#[test]
fn find_in_file_max_hits_truncates() {
    let text = "x x x x x";
    assert_eq!(find_in_file(text, "x", true, false, false, 100).len(), 5);
    let hits = find_in_file(text, "x", true, false, false, 3);
    assert_eq!(hits.len(), 3, "单文件命中封顶截断");
    // 空查询恒空（find_all 契约透传）
    assert!(find_in_file(text, "", true, false, false, 100).is_empty());
}

#[test]
fn find_in_file_cap_returns_and_allocates_only_the_limit() {
    // O-13 ②：字面非整词路径的封顶已下推进扫描内核——命中取满即早退，
    // 不再「先全收进 Vec 再 truncate」。
    // 前提：命中数远超上限（10 万个 `the`，全在同一个长行上）。
    let text = "the ".repeat(100_000);
    let all = find_all(&text, "the", true);
    assert_eq!(all.len(), 100_000, "用例前提：命中数 ≫ 上限");

    let hits = find_in_file(&text, "the", true, false, false, 3);
    assert_eq!(
        hits,
        all.into_iter().take(3).collect::<Vec<_>>(),
        "封顶结果 == 全量扫描的前 3 个（序列与坐标一字不差）"
    );
    // 分配形状：`Vec::truncate` 不缩容，改前 capacity 跟着 10 万个命中走；
    // 现在内核写满即停，capacity 只到上限量级。用分配量而非耗时作证据。
    assert!(
        hits.capacity() <= 3 * 2 + 8,
        "只允许上限量级的分配，实际 capacity={}",
        hits.capacity()
    );

    // 「恰好等于命中数」与「上限大于命中数」都不该丢命中、不该判截断
    assert_eq!(
        find_in_file(&text, "the", true, false, false, 100_000).len(),
        100_000
    );
    assert_eq!(
        find_in_file(&text, "the", true, false, false, 100_001).len(),
        100_000
    );
    assert!(find_in_file(&text, "the", true, false, false, 0).is_empty());

    // app 层在用的预编译入口走同一个 `literal_hits`，同口径
    let matcher = editpad_core::FifMatcher::build("the", true, false).unwrap();
    assert_eq!(
        editpad_core::find_in_file_with(&text, &matcher, false, 3).unwrap(),
        find_in_file(&text, "the", true, false, false, 3),
        "find_in_file 与 find_in_file_with 的封顶结果必须一致"
    );
}

#[test]
fn find_in_file_regex_cap_returns_and_allocates_only_the_limit() {
    // L-20：正则档的封顶同样下推进扫描内核——上面那条 O-13 用例只管了字面档，
    // 而 FIF 的 64MB 豁免让正则档能在「合法用户动作」上跑到千万级命中：
    // 「先全收再 truncate」要物化整份跨度表＋整份 MatchPos 表（24B/条），
    // 面板却只留 1000 条。
    let text = "the ".repeat(100_000);
    let all = find_all_regex(&text, "t.e", true).unwrap();
    assert_eq!(all.len(), 100_000, "用例前提：命中数 ≫ 上限");

    let hits = find_in_file(&text, "t.e", true, true, false, 3);
    assert_eq!(
        hits,
        all.into_iter().take(3).collect::<Vec<_>>(),
        "封顶结果 == 全量扫描的前 3 个（序列与坐标一字不差）"
    );
    // 分配形状：`Vec::truncate` 不缩容，改前 capacity 跟着 10 万个命中走。
    assert!(
        hits.capacity() <= 3 * 2 + 8,
        "只允许上限量级的分配，实际 capacity={}",
        hits.capacity()
    );

    // 「恰好等于命中数」与「上限大于命中数」都不该丢命中
    assert_eq!(
        find_in_file(&text, "t.e", true, true, false, 100_000).len(),
        100_000
    );
    assert_eq!(
        find_in_file(&text, "t.e", true, true, false, 100_001).len(),
        100_000
    );
    assert!(find_in_file(&text, "t.e", true, true, false, 0).is_empty());

    // 预编译入口与 find_in_file 同一条内核（S-4：孪生不各写一份）
    let matcher = editpad_core::FifMatcher::build("t.e", true, true).unwrap();
    assert_eq!(
        editpad_core::find_in_file_with(&text, &matcher, false, 3).unwrap(),
        find_in_file(&text, "t.e", true, true, false, 3),
        "find_in_file 与 find_in_file_with 的正则封顶结果必须一致"
    );
}

#[test]
fn find_in_file_regex_limit_is_exactly_the_full_scan_prefix() {
    // 封顶不得改变命中序列：与全量正则扫描的前缀逐点相等（含 0、超量、
    // CRLF/孤立 CR、跨行模式、零宽模式、多字节列号）。
    // 这条是上面那条 capacity 判据的另一半：capacity 只证明"少装了"，
    // 本条证明"没装错、没漏装"。
    let long_line = "a1 ".repeat(500);
    let texts = [
        "",
        "x x x x x",
        "the cat\nthe bat the\n",
        "a\r\nb\r\na\r\na",
        "中文中文\n🚀中🚀\n",
        &long_line,
    ];
    for text in texts {
        for pattern in [r"\d", "word", r"中|🚀", r"\s", "a\na", r"1|the", ""] {
            for cs in [true, false] {
                let all = find_all_regex(text, pattern, cs)
                    .unwrap_or_else(|e| panic!("模式 {pattern:?} 应能编译：{e}"));
                for limit in [0usize, 1, 2, 7, 999, usize::MAX] {
                    let mut want = all.clone();
                    want.truncate(limit);
                    assert_eq!(
                        find_in_file(text, pattern, cs, true, false, limit),
                        want,
                        "text={text:?} pattern={pattern:?} cs={cs} limit={limit}"
                    );
                }
            }
        }
    }
}

#[test]
fn find_in_file_with_reports_regex_runtime_error_not_empty_hits() {
    // N-15 更正后的真缺陷：旧写法 `.unwrap_or_default()` 把 fancy-regex 的
    // **运行期**错误（回溯超限，引擎默认上限 100 万步）吞成空表——于是
    // 「这个文件没跑完」在面板上长成「这个文件没命中」的样子，一个坏查询
    // 被伪装成一个好答案。
    //
    // 与「无效正则」分开钉：编译期失败仍走 build→None→空表兜底（见
    // `find_in_file_regex_and_invalid_regex_fallback`），那是 UI 预校验之后
    // 的竞态防御，不是本条要区分的那件事。
    let matcher = editpad_core::FifMatcher::build("(a|b|ab)*(?>c)", true, true).unwrap();
    let err = editpad_core::find_in_file_with(&"ab".repeat(60), &matcher, false, 100)
        .expect_err("运行期错误必须上抛，不得静默成空表");
    assert!(!err.is_empty(), "错误串要能给用户看");

    // 同一条正则换成短文本：必须真的返回命中——证明上面那条红是「跑失败」
    // 而不是「这模式本来就跑不出东西」（否则本用例是空转）。注意文本要能
    // 走完 `(a|b|ab)*(?>c)`：`ab` 只到「无命中」，`abc` 才真出一个命中。
    let ok = editpad_core::find_in_file_with("abc", &matcher, false, 100).unwrap();
    assert_eq!(ok.len(), 1);
}

#[test]
fn whole_word_cap_counts_filtered_hits_not_raw_hits() {
    // 整词路径**故意不**提前封顶的理由所在：过滤只减不增，若先截原始命中
    // 再过滤就会少报。这里前 2 个原始命中（concat/concatenation 里的 cat）
    // 都不成立整词，只有后 3 个成立——上限 2 必须拿到第 3、4 个成立的命中。
    let text = "concat concatenation cat cat cat";
    let hits = find_in_file(text, "cat", true, false, true, 2);
    assert_eq!(hits.len(), 2, "封顶按**过滤后**的命中数计");
    assert_eq!(
        hits.iter().map(|h| h.col).collect::<Vec<_>>(),
        vec![21, 25],
        "若误把封顶下推到原始命中，这里会返回 0 个"
    );
}

// ---------- filter_whole_word_text ----------

#[test]
fn whole_word_text_boundaries_and_adjacent_words() {
    // 行首/行尾 = 边界；紧贴词字符 = 剔除
    let text = "cat catalog cat";
    let hits = find_all(text, "cat", true);
    assert_eq!(hits.len(), 3);
    let kept = filter_whole_word_text(text, hits);
    assert_eq!(
        kept,
        vec![
            editpad_core::MatchPos {
                line: 0,
                col: 0,
                len_chars: 3
            },
            editpad_core::MatchPos {
                line: 0,
                col: 12,
                len_chars: 3
            }
        ],
        "catalog 的命中被剔除，行首/行尾两处保留"
    );

    // 前后都是标点 = 边界成立
    let kept = filter_whole_word_text("(cat)-cat.", find_all("(cat)-cat.", "cat", true));
    assert_eq!(kept.len(), 2);
}

#[test]
fn whole_word_text_line_ending_semantics() {
    // CRLF：行界口径与 find_all 一致——\r\n 整体是行界，
    // 行首/行尾判定按剥掉行尾单元的内容算
    let text = "ab\r\ncd ab\r\n";
    let hits = find_all(text, "ab", true);
    assert_eq!(hits.len(), 2, "行 0 的 ab 与行 1 的 ab");
    let kept = filter_whole_word_text(text, hits);
    assert_eq!(kept.len(), 2, "两处命中各自独立成词，全部保留");

    // 孤立 \r 同样是行界（P78：ropey 三种行尾单元口径一致）
    let text = "ab\rcd ab";
    let kept = filter_whole_word_text(text, find_all(text, "ab", true));
    assert_eq!(kept.len(), 2);

    // 跨行命中（查询含 \n）：行内边界语义不成立，一律保留
    let text = "ab\ncd";
    let hits = find_all(text, "b\nc", true);
    assert_eq!(hits.len(), 1);
    assert_eq!(filter_whole_word_text(text, hits).len(), 1);
}

#[test]
fn whole_word_text_multi_line_line_numbers_match_find_all() {
    // 多行文本上命中行号/列与 find_all 输出严格一致（整词过滤不改坐标）
    let text = "one two\nthree four five\nsix seven";
    let hits = find_all(text, "seven", true);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 2);
    assert_eq!(hits[0].col, 4);
    assert_eq!(
        filter_whole_word_text(text, hits.clone()),
        hits,
        "整词命中原样保留（坐标不动）"
    );

    // 忽略大小写口径下 word 边界判定不受大小写影响
    let text = "Word WORD word";
    let hits = find_all(text, "word", false);
    assert_eq!(filter_whole_word_text(text, hits).len(), 3);
}

#[test]
fn ignored_dirs_constant_pins_phase_one_scope() {
    // 钉住一期排除范围（设计 §1）：改动须同步设计文档与 README 披露
    assert_eq!(IGNORED_DIRS, &[".git", "node_modules", "target", "dist"]);
}

#[test]
fn whole_word_text_full_line_break_set_matches_find_all() {
    // P147 回归：切行曾只认 \r\n——VT/FF/NEL/LS/PS 之后的命中行号大于
    // 过滤器自身推进的行号，被防御分支整体丢弃（`ab\u{000B}cd` 查 `cd`
    // 整词返回 0 命中，应为 1）。现与 find_all 共用同一 for_each_line。
    // 全集：\n、\r\n、孤立 \r、VT(\u{B})、FF(\u{C})、NEL(\u{85})、
    // LS(\u{2028})、PS(\u{2029})。
    let cases: Vec<(&str, &str)> = vec![
        ("ab\u{000B}cd", "VT"),
        ("ab\u{000C}cd", "FF"),
        ("ab\u{0085}cd", "NEL"),
        ("ab\u{2028}cd", "LS"),
        ("ab\u{2029}cd", "PS"),
        ("ab\rcd", "孤立 CR"),
        ("ab\r\ncd", "CRLF"),
        ("ab\ncd", "LF"),
    ];
    for (text, note) in cases {
        let hits = find_all(text, "cd", true);
        assert_eq!(hits.len(), 1, "{note}: find_all 应有 1 命中");
        let kept = filter_whole_word_text(text, hits);
        assert_eq!(kept.len(), 1, "{note}: 整词过滤不得丢弃行界后的命中");
        assert_eq!(kept[0].line, 1, "{note}: 命中应在第 1 行");
    }

    // 对照：VT 前的命中照常按词边界过滤（不是「全部保留」的假阳性）
    let text = "cd\u{000B}xcd";
    let kept = filter_whole_word_text(text, find_all(text, "cd", true));
    assert_eq!(kept.len(), 1, "VT 前独立 cd 保留，VT 后词中 cd 滤除");
    assert_eq!(kept[0].line, 0);
}

#[test]
fn walk_files_depth_cap_skips_bottomless_trees() {
    // P148 回归：递归下降曾无深度上限——万级深目录树可击穿扫描线程栈
    //（进程 abort）。超深处整棵子树静默跳过；浅层文件照常收录。
    let scratch = Scratch::new("depth-cap");
    let mut deep = scratch.root.clone();
    for i in 0..(editpad_core::MAX_WALK_DEPTH + 16) {
        deep = deep.join(format!("d{i}"));
    }
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("bottom.txt"), "too deep").unwrap();
    std::fs::write(scratch.root.join("shallow.txt"), "reachable").unwrap();

    let out = walk_files(&scratch.root, 1000);
    assert_eq!(out.files.len(), 1, "超深子树应整棵跳过，只收录浅层文件");
    assert!(out.files[0].ends_with("shallow.txt"));
    assert!(!out.truncated, "深度跳过不算截断（与文件数封顶口径区分）");
}
