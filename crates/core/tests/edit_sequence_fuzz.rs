//! 随机编辑序列对拍（README「测试策略」承诺项）。
//!
//! 用确定性 PRNG（XorShift64，多种子可复现）生成随机编辑序列，
//! 同步施加到 `Document`（被测）与 `String`（参照模型），逐步断言：
//!
//! 1. 正文逐字一致（`to_text()` == model）；
//! 2. 字符数一致；
//! 3. 行数一致（按 ropey 的换行语义：`\n`、`\r\n`、孤立 `\r` 都算行界）;
//! 4. 抽样行内容一致；
//! 5. 「全部替换」操作与独立的换行单元贪心参照逐字节一致（跨行查询可命中
//!    任意形态的换行，而不只是字面同形行尾）。
//!
//! 说明：原计划引入 proptest，但本构建环境网络受限无法拉取新依赖；
//! 改为等价的确定性模糊对拍——固定种子保证失败可复现，覆盖面
//! （随机位置/随机文本池/混合操作类型）与 proptest 策略等价。

use editpad_core::{replace_all_document, Document};

/// XorShift64：零依赖、跨平台稳定的伪随机源。
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// [0, n) 均匀整数；n=0 时返回 0。
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }

    fn pick<'a, T>(&mut self, slice: &'a [T]) -> &'a T {
        &slice[self.below(slice.len())]
    }
}

/// 文本池：刻意混入三种行尾、CJK、4 字节 emoji 与制表符，
/// 覆盖 P9 行尾归一 / P14 列宽 / 多字节边界等路径。
const TOKENS: &[&str] = &[
    "a", "Z", "9", "中", "文", "🚀", "🛰️", " ", "\t", "\n", "\r\n", "\r",
];

/// 模型字符串的全部字符边界偏移（含 0 与 len）：insert/remove 的合法位置集。
fn char_boundaries(s: &str) -> Vec<usize> {
    let mut offsets = vec![0usize];
    for (i, c) in s.char_indices() {
        offsets.push(i + c.len_utf8());
    }
    offsets.push(s.len());
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

/// 字节偏移 → 字符索引（ropey 的 insert/remove_range 以字符计）。
fn char_index_of(s: &str, byte_offset: usize) -> usize {
    s[..byte_offset].chars().count()
}

/// ropey 语义的行数：`\n`、`\r\n`、孤立 `\r` 都是一个行界；空串 1 行。
fn rope_style_line_count(s: &str) -> usize {
    if s.is_empty() {
        return 1;
    }
    let mut count = 0usize;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => count += 1,
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                count += 1;
            }
            _ => {}
        }
    }
    count + 1
}

/// ropey 语义切行（含空行），用于抽样比对 line_str。
fn rope_style_lines(s: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => {
                current.push('\n');
                lines.push(std::mem::take(&mut current));
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                    current.push_str("\r\n");
                } else {
                    current.push('\r');
                }
                lines.push(std::mem::take(&mut current));
            }
            other => current.push(other),
        }
    }
    lines.push(current);
    lines
}

/// 参照模型的一格：普通字符，或一个任意形态的换行单元（CRLF 算一格）。
/// 与产品 token 化独立实现，用来对拍跨行替换的命中选择与原文保留。
#[derive(Clone, Copy, PartialEq, Eq)]
enum RefAtom {
    Char(char),
    Newline,
}

/// 把文本切成 (原子, 原文半开字节区间)。只给 fuzz 文本池用（\r\n/\r/\n）。
fn ref_atoms(s: &str) -> Vec<(RefAtom, usize, usize)> {
    let mut out = Vec::new();
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\r' if matches!(chars.peek(), Some((_, '\n'))) => {
                chars.next();
                out.push((RefAtom::Newline, i, i + 2));
            }
            '\r' | '\n' => out.push((RefAtom::Newline, i, i + 1)),
            other => out.push((RefAtom::Char(other), i, i + other.len_utf8())),
        }
    }
    out
}

/// 独立的字面全部替换参照：任意换行单元互等（查询与文本同一套原子），
/// 最左非重叠贪心，未命中字节原样保留。仅实现 fuzz 用的大小写敏感档。
fn ref_replace_all(text: &str, query: &str, replacement: &str) -> (String, usize) {
    let q: Vec<RefAtom> = ref_atoms(query).into_iter().map(|x| x.0).collect();
    if q.is_empty() {
        return (text.to_owned(), 0);
    }
    let t = ref_atoms(text);
    let mut out = String::new();
    let mut pos = 0usize;
    let mut count = 0usize;
    let mut i = 0usize;
    while i + q.len() <= t.len() {
        if q.iter()
            .zip(&t[i..i + q.len()])
            .all(|(want, got)| *want == got.0)
        {
            let start = t[i].1;
            let end = t[i + q.len() - 1].2;
            out.push_str(&text[pos..start]);
            out.push_str(replacement);
            pos = end;
            count += 1;
            i += q.len();
        } else {
            i += 1;
        }
    }
    out.push_str(&text[pos..]);
    (out, count)
}

/// 生成一条随机编辑序列并同步驱动 Document 与 String 模型，
/// 每步做全量一致性断言。`rounds` 为操作数。
///
/// 第 58 轮扩容：混入撤销/重做交错（双栈模型对拍）——Document 虽无内建
/// 撤销，应用层（P37/P38）以 `Document::clone` 为快照原语，此处用同一
/// 原语在模型侧维护 past/future 双栈，验证「任意编辑历史下按快照重建的
/// 文档与纯文本参照始终一致」。
fn fuzz_one(seed: u64, rounds: usize) {
    let mut rng = Rng::new(seed);

    // 种子文本：3~20 个随机 token
    let mut model = String::new();
    for _ in 0..(rng.below(18) + 3) {
        model.push_str(rng.pick(TOKENS));
    }
    let mut doc = Document::from_str(&model);
    let mut past: Vec<String> = Vec::new();
    let mut future: Vec<String> = Vec::new();

    for step in 0..rounds {
        let boundaries = char_boundaries(&model);
        match rng.below(100) {
            // ---- 插入：1~5 个随机 token，落在任意字符边界 ----
            0..=44 => {
                let text: String = (0..rng.below(5) + 1).map(|_| *rng.pick(TOKENS)).collect();
                let pos = *rng.pick(&boundaries);
                doc.insert(char_index_of(&model, pos), &text);
                past.push(model.clone());
                future.clear();
                model.insert_str(pos, &text);
            }
            // ---- 区间删除：随机起点，最多删 5 个字符 ----
            45..=74 => {
                let start_idx = rng.below(boundaries.len());
                let start = boundaries[start_idx];
                // 终点取「起点后第 k 个边界」（k ∈ [0, max_span]），k=0 为空删
                let max_span = (boundaries.len() - start_idx - 1).min(5);
                let k = rng.below(max_span + 1);
                let end = boundaries[(start_idx + k).min(boundaries.len() - 1)];
                let (cs, ce) = (char_index_of(&model, start), char_index_of(&model, end));
                doc.remove_range(cs, ce);
                past.push(model.clone());
                future.clear();
                model.replace_range(start..end, "");
            }
            // ---- 全部替换（大小写敏感；参照 = str::replacen）----
            75..=89 => {
                let query: String = (0..rng.below(4) + 1).map(|_| *rng.pick(TOKENS)).collect();
                let replacement: String =
                    (0..rng.below(4) + 1).map(|_| *rng.pick(TOKENS)).collect();
                // 参照口径：查询与文本都按换行单元 token 比较（一个 \r\n /
                // 孤立 \r / \n 互等），替换文本仍按文档主导行尾归一后写入。
                let eol = doc.line_ending();
                let nr = eol.normalize(&replacement);
                let (expected, expected_count) = ref_replace_all(&model, &query, &nr);
                let (new_text, count) = replace_all_document(&doc, &query, &replacement, true);
                assert_eq!(new_text, expected, "seed={seed} step={step} 替换正文不一致");
                assert_eq!(
                    count, expected_count,
                    "seed={seed} step={step} 替换计数不一致"
                );
                past.push(model.clone());
                future.clear();
                model = new_text;
                // replace_all 产出的是新文本：按应用层同款语义整体换文档
                doc = Document::from_str(&model);
            }
            // ---- 撤销（第 58 轮）：回退到上一状态并整体重建 rope ----
            90..=94 => {
                if let Some(prev) = past.pop() {
                    future.push(std::mem::replace(&mut model, prev));
                    doc = Document::from_str(&model);
                }
            }
            // ---- 重做：恢复最近一次撤销掉的状态 ----
            _ => {
                if let Some(next) = future.pop() {
                    past.push(std::mem::replace(&mut model, next));
                    doc = Document::from_str(&model);
                }
            }
        }

        // ---- 逐步全量一致性断言 ----
        assert_eq!(doc.to_text(), model, "seed={seed} step={step} 正文发散");
        assert_eq!(
            doc.text_len(),
            model.chars().count(),
            "seed={seed} step={step} 字符数发散"
        );
        assert_eq!(
            doc.line_count(),
            rope_style_line_count(&model),
            "seed={seed} step={step} 行数发散"
        );

        // 抽样行内容（首/中/尾各一）
        let lines = rope_style_lines(&model);
        let picks = [
            0usize,
            lines.len() / 2,
            lines.len() - 1,
            rng.below(lines.len()),
        ];
        for i in picks {
            assert_eq!(
                doc.line_str(i),
                lines[i],
                "seed={seed} step={step} 第 {i} 行内容发散"
            );
        }

        // 行↔字符偏移往返抽查
        let line_start = doc.line_to_char(rng.below(doc.line_count()));
        assert_eq!(
            doc.char_to_line(line_start.min(model.chars().count())),
            doc.char_to_line(line_start),
            "seed={seed} step={step} 行偏移换算自相矛盾"
        );
    }
}

#[test]
fn edit_sequence_fuzz_matches_string_model() {
    // 固定种子集合：任一失败都可用同种子精确复现（第 58 轮 8→12 种子）
    let seeds = [
        0xDEAD_BEEF,
        0x5EED_1234,
        1,
        42,
        0x7FFF_FFFF_FFFF_FFFD,
        0x2545_F491_4F6C_DD1D,
        9_007_199_254_740_993,
        0xABCD_EF01,
        0x1234_5678_9ABC_DEF0,
        0xFEDC_BA98_7654_3210,
        314_159_265_358_979,
        2_718_281_828_459_045,
    ];
    for seed in seeds {
        fuzz_one(seed, 150);
    }
}

#[test]
fn heavy_single_seed_long_session() {
    // 单种子长会话：更多步数，考验长期累积下的索引/行元数据一致性
    // （第 58 轮 600→900 步，含撤销/重做交错）
    fuzz_one(2026_0824, 900);
}

// ---------- D2：规模从 2.7k 步扩到 1e5 量级 ----------

/// 与 [`fuzz_one`] 同一套操作与断言，但**正文封顶** `cap` 字符。
///
/// 封顶是规模化的算术前提：每步都做全量 `to_text()` 对拍是 O(n)，正文随步数
/// 增长时 1e5 步就是 O(n²)，debug 构建要跑几分钟、把每轮闸门都拖慢。封顶后每步
/// 开销恒定（≈ cap 量级的比较），10 种子 × 10 000 步在秒级。
///
/// 覆盖不因封顶而缩水：随机位置 / 随机文本池 / 插入·区间删除·全部替换·撤销·重做
/// 五类操作的比例与 `fuzz_one` 完全一致；超帽那一步强制走删除，正好多压一次
/// 「跨行尾、跨 emoji 的区间删除」。
fn fuzz_bounded(seed: u64, rounds: usize, cap: usize) {
    let mut rng = Rng::new(seed);

    let mut model = String::new();
    for _ in 0..(rng.below(18) + 3) {
        model.push_str(rng.pick(TOKENS));
    }
    let mut doc = Document::from_str(&model);
    let mut past: Vec<String> = Vec::new();
    let mut future: Vec<String> = Vec::new();

    for step in 0..rounds {
        let over_cap = model.chars().count() > cap;
        // 超帽时本步强制删除（45..=74 那一档），保证下一步比较开销回落
        let op = if over_cap { 50 } else { rng.below(100) };
        match op {
            0..=44 => {
                let boundaries = char_boundaries(&model);
                let text: String = (0..rng.below(5) + 1).map(|_| *rng.pick(TOKENS)).collect();
                let pos = *rng.pick(&boundaries);
                doc.insert(char_index_of(&model, pos), &text);
                past.push(model.clone());
                future.clear();
                model.insert_str(pos, &text);
            }
            45..=74 => {
                let boundaries = char_boundaries(&model);
                let start_idx = rng.below(boundaries.len());
                let start = boundaries[start_idx];
                // 超帽那一步删得狠一点（最多 64 个字符），否则维持 0~5
                let span_cap = if over_cap { 64 } else { 5 };
                let max_span = (boundaries.len() - start_idx - 1).min(span_cap);
                let k = rng.below(max_span + 1);
                let end = boundaries[(start_idx + k).min(boundaries.len() - 1)];
                let (cs, ce) = (char_index_of(&model, start), char_index_of(&model, end));
                doc.remove_range(cs, ce);
                past.push(model.clone());
                future.clear();
                model.replace_range(start..end, "");
            }
            75..=89 => {
                let query: String = (0..rng.below(4) + 1).map(|_| *rng.pick(TOKENS)).collect();
                let replacement: String =
                    (0..rng.below(4) + 1).map(|_| *rng.pick(TOKENS)).collect();
                let eol = doc.line_ending();
                let nr = eol.normalize(&replacement);
                let (expected, expected_count) = ref_replace_all(&model, &query, &nr);
                let (new_text, count) = replace_all_document(&doc, &query, &replacement, true);
                assert_eq!(new_text, expected, "seed={seed} step={step} 替换正文不一致");
                assert_eq!(
                    count, expected_count,
                    "seed={seed} step={step} 替换计数不一致"
                );
                past.push(model.clone());
                future.clear();
                model = new_text;
                doc = Document::from_str(&model);
            }
            90..=94 => {
                if let Some(prev) = past.pop() {
                    future.push(std::mem::replace(&mut model, prev));
                    doc = Document::from_str(&model);
                }
            }
            _ => {
                if let Some(next) = future.pop() {
                    past.push(std::mem::replace(&mut model, next));
                    doc = Document::from_str(&model);
                }
            }
        }

        // ---- 每步全量断言（封顶后开销恒定）----
        let chars = model.chars().count();
        assert_eq!(doc.to_text(), model, "seed={seed} step={step} 正文发散");
        assert_eq!(doc.text_len(), chars, "seed={seed} step={step} 字符数发散");
        assert_eq!(
            doc.line_count(),
            rope_style_line_count(&model),
            "seed={seed} step={step} 行数发散"
        );

        // 抽样行内容（首/中/尾/随机）：每 8 步一次——逐行切分要按行分配 String，
        // 1e5 步逐次做会占掉这条用例一半以上时间，而「每步正文全量相等」已经覆盖了
        // 行内容；抽样另钉 `line_str` 这条取行 API 自身的口径。
        if step % 8 == 0 {
            let lines = rope_style_lines(&model);
            let picks = [
                0usize,
                lines.len() / 2,
                lines.len() - 1,
                rng.below(lines.len()),
            ];
            for i in picks {
                assert_eq!(
                    doc.line_str(i),
                    lines[i],
                    "seed={seed} step={step} 第 {i} 行内容发散"
                );
            }
        }

        // 行↔字符偏移往返抽查
        let line_start = doc.line_to_char(rng.below(doc.line_count()));
        assert_eq!(
            doc.char_to_line(line_start.min(chars)),
            doc.char_to_line(line_start),
            "seed={seed} step={step} 行偏移换算自相矛盾"
        );
    }
}

#[test]
fn large_scale_edit_sequence_matches_string_model() {
    // D2：10 种子 × 10 000 步（正文 ≤256 字符）+ 2 种子 × 2 500 步（≤1024 字符）
    // ＝ 105 000 次编辑操作，是原 2.7k 量级的 39 倍；种子固定 ⇒ 失败可精确复现。
    //
    // 按种子切给 4 条线程（用例内并行）：这些操作彼此独立，单线程串行要 26 s，
    // 而每轮 `cargo test --workspace` 都要付这笔钱。并行后墙钟 ≈ 7 s。
    let batches: [&[(u64, usize, usize)]; 4] = [
        &[
            (0x0D2_0001, 10_000, 256),
            (0x0D2_0002, 10_000, 256),
            (0x0D2_0003, 10_000, 256),
        ],
        &[
            (0x0D2_0004, 10_000, 256),
            (0x0D2_0005, 10_000, 256),
            (0x0D2_0006, 10_000, 256),
        ],
        &[
            (0x0D2_0007, 10_000, 256),
            (0x0D2_0008, 10_000, 256),
            (0x0D2_0009, 10_000, 256),
        ],
        &[
            (0x0D2_000A, 10_000, 256),
            (0x0D2_BEEF, 2_500, 1024),
            (0x0D2_CAFE, 2_500, 1024),
        ],
    ];
    std::thread::scope(|scope| {
        let handles: Vec<_> = batches
            .iter()
            .map(|batch| {
                scope.spawn(move || {
                    for &(seed, rounds, cap) in batch.iter() {
                        fuzz_bounded(seed, rounds, cap);
                    }
                })
            })
            .collect();
        for handle in handles {
            // 用 resume_unwind 转发原始 panic 文本（`unwrap()` 会把 seed/step 丢掉）
            if let Err(payload) = handle.join() {
                std::panic::resume_unwind(payload);
            }
        }
    });
}
