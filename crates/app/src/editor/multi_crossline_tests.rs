//! 多光标跨行同步编辑回归：跨行选区、边界删除、回车模式、书签与随机对拍。
use super::tests::*;
use super::*;

fn text(c: &EditorCore) -> String {
    c.doc.to_text()
}

fn pos(line: usize, col: usize) -> CursorPos {
    CursorPos { line, col }
}

fn extras(c: &EditorCore) -> Vec<CursorPos> {
    c.extra_cursors.iter().map(|e| e.cursor).collect()
}

#[test]
fn crossline_selections_replace_together_and_undo_once() {
    let mut c = core_with("aa\nbbb\ncc\nddd\nee");
    c.anchor = Some(pos(0, 1));
    c.cursor = pos(1, 2);
    c.extra_cursors = vec![ExtraCursor {
        cursor: pos(4, 1),
        anchor: Some(pos(3, 1)),
    }];
    let snapshots = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("中\n🚀")), Some(true));
    assert_eq!(text(&c), "a中\n🚀b\ncc\nd中\n🚀e");
    assert_eq!(c.cursor, pos(1, 1), "主光标落第一份替换文本末尾");
    assert_eq!(extras(&c), vec![pos(4, 1)], "附加光标按各自替换量落点");
    assert!(c.extra_cursors.iter().all(|e| e.anchor.is_none()));
    assert_eq!(c.undo_stack.len(), snapshots + 1, "整批只入一帧撤销");
    assert!(c.undo());
    assert_eq!(text(&c), "aa\nbbb\ncc\nddd\nee", "一步撤销还原正文");
    assert_eq!(c.cursor, pos(1, 2));
    assert_eq!(c.anchor, Some(pos(0, 1)));
    assert_eq!(c.extra_cursors.len(), 1);
    assert_eq!(c.extra_cursors[0].anchor, Some(pos(3, 1)));
}

#[test]
fn backspace_and_delete_merge_crlf_lines_at_all_cursors() {
    let mut c = core_with("a\r\nb\r\nc\r\n");
    c.cursor = pos(0, 1);
    assert!(c.toggle_extra_cursor(pos(1, 1)));
    assert_eq!(c.multi_edit(MultiEditKind::Delete), Some(true));
    assert_eq!(text(&c), "abc\r\n", "两个行尾各吞掉一个完整 CRLF");
    assert_eq!(c.cursor, pos(0, 1));
    assert_eq!(extras(&c), vec![pos(0, 2)]);

    let mut c = core_with("a\r\nb\r\nc\r\n");
    c.cursor = pos(1, 0);
    assert!(c.toggle_extra_cursor(pos(2, 0)));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(text(&c), "abc\r\n", "两个行首退格各合并上一行");
    assert_eq!(c.cursor, pos(0, 1));
    assert_eq!(extras(&c), vec![pos(0, 2)]);
    assert!(c.undo());
    assert_eq!(text(&c), "a\r\nb\r\nc\r\n");
}

#[test]
fn boundary_edits_treat_exotic_breaks_as_single_units() {
    let brk = '\u{000B}';
    let base = format!("a{brk}b{brk}c");
    let mut c = core_with(&base);
    c.cursor = pos(0, 1);
    assert!(c.toggle_extra_cursor(pos(1, 1)));
    assert_eq!(c.multi_edit(MultiEditKind::Delete), Some(true));
    assert_eq!(text(&c), "abc", "行尾 Delete 各吞一个异体行界");

    let mut c = core_with(&base);
    c.cursor = pos(1, 0);
    assert!(c.toggle_extra_cursor(pos(2, 0)));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(text(&c), "abc", "行首退格各吞一个异体行界");
}

#[test]
fn boundary_noops_still_track_through_other_cursor_edits() {
    // 主光标在文档原点退格无操作；附加光标删前一个字符
    let mut c = core_with("ab\ncd");
    c.cursor = pos(0, 0);
    assert!(c.toggle_extra_cursor(pos(1, 1)));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(text(&c), "ab\nd");
    assert_eq!(c.cursor, pos(0, 0), "原点无操作光标原地不动");
    assert_eq!(extras(&c), vec![pos(1, 0)]);

    // 主光标在文档末尾 Delete 无操作；上方附加光标吞掉换行
    let mut c = core_with("a\nb\nc");
    c.cursor = pos(2, 1);
    assert!(c.toggle_extra_cursor(pos(0, 1)));
    assert_eq!(c.multi_edit(MultiEditKind::Delete), Some(true));
    assert_eq!(text(&c), "ab\nc");
    assert_eq!(c.cursor, pos(1, 1), "原本文末的光标被上方删行带到新文末");
    assert_eq!(extras(&c), vec![pos(0, 1)]);
}

#[test]
fn bookmarks_follow_crossline_selection_replacement() {
    let mut c = core_with("aa\nbb\ncc\ndd\nee\nff");
    c.bookmarks = (0..=5).collect();
    c.anchor = Some(pos(0, 1));
    c.cursor = pos(2, 1);
    c.extra_cursors = vec![ExtraCursor {
        cursor: pos(4, 2),
        anchor: Some(pos(4, 0)),
    }];
    assert_eq!(c.multi_edit(MultiEditKind::Insert("Z")), Some(true));
    assert_eq!(text(&c), "aZc\ndd\nZ\nff");
    assert_eq!(
        c.bookmarks,
        [0usize, 1, 2, 3].into_iter().collect(),
        "起点行保留、中间行丢弃、终点并入起点，其后行随删除上移"
    );
    assert_eq!(c.cursor, pos(0, 2));
    assert_eq!(extras(&c), vec![pos(2, 1)]);
}

#[test]
fn enter_plain_assigns_indent_and_caret_per_cursor() {
    let mut c = core_with("  aa\n  bb");
    c.cursor = pos(0, 4);
    assert!(c.toggle_extra_cursor(pos(1, 4)));
    assert_eq!(
        c.multi_edit(MultiEditKind::Enter(EnterMode::Plain)),
        Some(true)
    );
    assert_eq!(text(&c), "  aa\n  \n  bb\n  ");
    assert_eq!(c.cursor, pos(1, 2));
    assert_eq!(extras(&c), vec![pos(3, 2)]);
    assert!(c.undo());
    assert_eq!(text(&c), "  aa\n  bb");
}

#[test]
fn enter_markdown_continues_lists_and_exits_per_cursor() {
    let mut c = core_with("- 甲\n- \n> 乙");
    c.cursor = pos(0, 3);
    assert!(c.toggle_extra_cursor(pos(1, 2)));
    assert!(c.toggle_extra_cursor(pos(2, 3)));
    assert_eq!(
        c.multi_edit(MultiEditKind::Enter(EnterMode::Markdown)),
        Some(true)
    );
    assert_eq!(text(&c), "- 甲\n- \n\n\n> 乙\n> ");
    assert_eq!(c.cursor, pos(1, 2), "列表项接出同样的标记");
    assert_eq!(extras(&c), vec![pos(3, 0), pos(5, 2)], "空项退出、引用续栏");
}

#[test]
fn enter_smart_expands_brace_pairs_at_every_cursor() {
    let mut c = core_with("if (x) {}\nif (y) {}");
    c.set_language(Some("java"));
    c.cursor = pos(0, 8);
    assert!(c.toggle_extra_cursor(pos(1, 8)));
    assert_eq!(
        c.multi_edit(MultiEditKind::Enter(EnterMode::Smart)),
        Some(true)
    );
    assert_eq!(text(&c), "if (x) {\n    \n}\nif (y) {\n    \n}");
    assert_eq!(c.cursor, pos(1, 4), "主光标落第一处展开的中间行");
    assert_eq!(extras(&c), vec![pos(4, 4)], "附加光标也落自己的中间行");
    assert!(c.undo());
    assert_eq!(text(&c), "if (x) {}\nif (y) {}");
}

#[test]
fn enter_smart_mixes_indented_and_plain_regions_in_one_batch() {
    let mut c = core_with("if (x) {\nplain");
    c.set_language(Some("java"));
    c.cursor = pos(0, 8);
    assert!(c.toggle_extra_cursor(pos(1, 2)));
    assert_eq!(
        c.multi_edit(MultiEditKind::Enter(EnterMode::Smart)),
        Some(true)
    );
    assert_eq!(text(&c), "if (x) {\n    \npl\nain");
    assert_eq!(c.cursor, pos(1, 4));
    assert_eq!(extras(&c), vec![pos(3, 0)]);
}

#[test]
fn crossline_conflict_is_atomic_and_adjacent_ranges_are_allowed() {
    let mut c = core_with("abcdef");
    c.anchor = Some(pos(0, 0));
    c.cursor = pos(0, 4);
    assert!(c.toggle_extra_cursor(pos(0, 2)));
    let snapshots = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), None);
    assert_eq!(text(&c), "abcdef", "冲突时一字不改");
    assert!(!c.has_multi(), "冲突后折叠为单光标");
    assert_eq!(c.undo_stack.len(), snapshots, "冲突不制造撤销帧");

    let mut c = core_with("abcdef");
    c.anchor = Some(pos(0, 0));
    c.cursor = pos(0, 2);
    c.extra_cursors = vec![ExtraCursor {
        cursor: pos(0, 4),
        anchor: Some(pos(0, 2)),
    }];
    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), Some(true));
    assert_eq!(text(&c), "XXef", "相邻选区 [0,2) 与 [2,4) 各自替换");
    assert_eq!(c.cursor, pos(0, 1));
    assert_eq!(extras(&c), vec![pos(0, 2)]);
}

#[test]
fn random_crossline_selection_replacements_match_splice_oracle() {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self, n: usize) -> usize {
            if n == 0 {
                return 0;
            }
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            (x % n as u64) as usize
        }
    }
    fn at(chars: &[char], off: usize) -> CursorPos {
        let line = chars[..off].iter().filter(|&&c| c == '\n').count();
        let start = chars[..off]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |i| i + 1);
        pos(line, off - start)
    }
    const ALPHABET: &[char] = &['a', 'b', '中', '🚀', ' ', '\n'];
    for seed in [1u64, 0x00C0_FFEE, 0x5EED_1234] {
        let mut rng = Rng(seed);
        for trial in 0..60 {
            let len = 28 + rng.next(40);
            let mut chars: Vec<char> = Vec::with_capacity(len);
            for _ in 0..len {
                chars.push(ALPHABET[rng.next(ALPHABET.len())]);
            }
            let initial: String = chars.iter().collect();
            let n = 2 + rng.next(2);
            // 取 2N 个有序边界；相邻区间之间至少留一格，且游标不会落进别家区间。
            let mut bounds: Vec<usize> = Vec::new();
            let mut tries = 0;
            while bounds.is_empty() {
                tries += 1;
                let mut pick: Vec<usize> = (0..2 * n).map(|_| rng.next(len)).collect();
                pick.sort_unstable();
                pick.dedup();
                let ok = pick.len() == 2 * n
                    && (0..n).all(|i| pick[2 * i] < pick[2 * i + 1])
                    && (1..n).all(|i| pick[2 * i - 1] + 1 < pick[2 * i]);
                if ok {
                    bounds = pick;
                } else if tries > 2000 {
                    panic!("seed={seed} trial={trial} 找不到非交叠区间");
                }
            }
            let ranges: Vec<(usize, usize)> =
                (0..n).map(|i| (bounds[2 * i], bounds[2 * i + 1])).collect();
            let payload: String = (0..1 + rng.next(5))
                .map(|_| {
                    let pool = ['X', 'Y', '中', '\n'];
                    pool[rng.next(pool.len())]
                })
                .collect();
            let pchars: Vec<char> = payload.chars().collect();
            let mut c = core_with(&initial);
            c.cursor = at(&chars, ranges[0].1);
            c.anchor = Some(at(&chars, ranges[0].0));
            c.extra_cursors = ranges[1..]
                .iter()
                .map(|&(s, e)| ExtraCursor {
                    cursor: at(&chars, e),
                    anchor: Some(at(&chars, s)),
                })
                .collect();
            assert_eq!(c.multi_edit(MultiEditKind::Insert(&payload)), Some(true));
            // 独立模型：按区间从后往前直接 splice。
            let mut expected = chars.clone();
            for &(s, e) in ranges.iter().rev() {
                expected.splice(s..e, pchars.iter().copied());
            }
            let expected_text: String = expected.iter().collect();
            assert_eq!(
                text(&c),
                expected_text,
                "seed={seed} trial={trial} 正文发散"
            );
            let mut shift: isize = 0;
            let mut expected_cursors = Vec::new();
            for &(s, e) in &ranges {
                let start = (s as isize + shift) as usize;
                expected_cursors.push(at(&expected, start + pchars.len()));
                shift += pchars.len() as isize - (e - s) as isize;
            }
            assert_eq!(
                c.cursor, expected_cursors[0],
                "seed={seed} trial={trial} 主落点"
            );
            assert_eq!(
                extras(&c),
                expected_cursors[1..].to_vec(),
                "seed={seed} trial={trial} 附加落点"
            );
            assert!(c.undo());
            assert_eq!(text(&c), initial, "seed={seed} trial={trial} 撤销正文");
            assert_eq!(c.anchor, Some(at(&chars, ranges[0].0)));
            assert_eq!(c.cursor, at(&chars, ranges[0].1));
        }
    }
}
