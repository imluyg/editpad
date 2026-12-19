use super::tests::*;
use super::*;

// ---------- P2 输入法焦点过滤 ----------
#[test]
fn ime_events_are_gated_by_focus() {
    let mut c = core_with("");
    assert!(c.focused, "默认持有焦点（正文是初始焦点控件）");

    // 有焦点：组字串进入正文显示，上屏文本交由应用层插入
    assert!(c.ime_preedit("nihao".to_owned()));
    assert_eq!(c.preedit.as_deref(), Some("nihao"));
    assert_eq!(
        c.ime_commit("你好"),
        ImeCommit::Consumed(Some("你好".into()))
    );
    assert_eq!(c.preedit, None, "上屏后预编辑串必须清掉");

    // 点击查找框（区外）→ 交出焦点；此后 IME 事件一律放行不消费
    c.pointer_focus(false);
    assert!(!c.focused);
    assert!(!c.ime_preedit("pinyin".to_owned()), "未聚焦不得消费预编辑");
    assert_eq!(c.preedit, None);
    assert_eq!(
        c.ime_commit("字"),
        ImeCommit::Ignored,
        "未聚焦时上屏不得进正文"
    );

    // 点回编辑区 → 重新接管焦点，IME 恢复消费
    c.pointer_focus(true);
    assert!(c.ime_preedit("z".to_owned()));
}

#[test]
fn focus_loss_discards_stale_preedit_and_empty_commit_only_clears() {
    let mut c = core_with("");
    c.ime_preedit("wei".to_owned());

    // 组字中途点去别的控件：残留预编辑串不能悬在正文里
    c.pointer_focus(false);
    assert_eq!(c.preedit, None);

    // 空提交（如输入法取消）：只清预编辑、无文本插入，但事件算已消费
    c.pointer_focus(true);
    c.ime_preedit("x".to_owned());
    assert_eq!(c.ime_commit(""), ImeCommit::Consumed(None));
    assert_eq!(c.preedit, None);
    assert_eq!(c.doc.to_text(), "", "空提交不得改动文档");
}

// ---------- P9 CRLF 按 EOL 单元处理 ----------

#[test]
fn backspace_joins_crlf_lines_in_one_press() {
    let mut c = core_with("ab\r\ncd");
    c.cursor = CursorPos { line: 1, col: 0 };
    c.backspace();
    // 旧实现第一下只删 \r：两行没并上，看起来像按键无反应
    assert_eq!(c.doc.to_text(), "abcd", "一次退格必须删掉整个 \\r\\n");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
    assert_eq!(c.line_display_len(0), 4, "并行后不得残留孤立 \\r");

    // 撤销一步回到并行前（快照语义不受 EOL 单元影响）
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "ab\r\ncd");
}

#[test]
fn delete_forward_removes_crlf_in_one_press() {
    let mut c = core_with("ab\r\ncd");
    c.cursor = CursorPos { line: 0, col: 2 }; // 行尾
    c.delete_forward();
    assert_eq!(c.doc.to_text(), "abcd", "一次 Delete 必须删掉整个 \\r\\n");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });

    // 文档末尾的单个字符照常单删；越界探测不得 panic
    c.reset_document(Document::from_str("ab\r"));
    c.cursor = CursorPos { line: 0, col: 2 };
    c.delete_forward();
    assert_eq!(c.doc.to_text(), "ab", "孤立尾部 \\r 单字符删除");
}

#[test]
fn backspace_still_deletes_single_char_within_line() {
    let mut c = core_with("abc\r\ndef");
    c.cursor = CursorPos { line: 0, col: 3 }; // 行尾 'c' 之后
    c.backspace();
    assert_eq!(c.doc.to_text(), "ab\r\ndef", "行内退格不得误删行尾 CRLF");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn backspace_and_delete_forward_report_whether_anything_was_deleted() {
    // 返回值口径：空操作（原点退格 / 末尾前删）= false，真实删除 =
    // true——应用层据此判定置脏与自动保存，空操作不得当编辑。
    let mut c = core_with("abc");
    assert!(!c.backspace(), "文档原点退格是 no-op");
    assert_eq!(c.doc.to_text(), "abc");
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(!c.delete_forward(), "文档末尾前删是 no-op");
    assert_eq!(c.doc.to_text(), "abc");

    assert!(c.backspace(), "行内退格真实删除");
    assert_eq!(c.doc.to_text(), "ab");
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(c.delete_forward(), "行内前删真实删除");
    assert_eq!(c.doc.to_text(), "b");

    // 选区删除同样算真实编辑
    let mut s = core_with("abc");
    s.anchor = Some(CursorPos { line: 0, col: 0 });
    s.cursor = CursorPos { line: 0, col: 2 };
    assert!(s.backspace(), "选区删除真实生效");
    assert_eq!(s.doc.to_text(), "c");
}

#[test]
fn paste_with_exotic_break_advances_the_cursor_like_the_rope_does() {
    // R-22：`measure_insertion` 数的「换行单元」必须与文本入文后 ropey 实际多出的
    // 行数同源。旧实现只认 `\r\n`/`\r`/`\n` 三种 ⇒ 粘贴含 FF/LS 的文本时文档多了一行
    // 而代码不知道：光标停在上一行、列号还把行界字符算进行内，书签平移同样少一格。
    // 第一格是**控制行**（纯 LF，改前改后同结论），第二、三格才是这条修复咬住的东西。
    let rows = [
        ("p\nq", 2, 1, "控制行：LF 换行"),
        ("p\u{000C}q", 2, 1, "FF 在编辑器里同样是行界"),
        ("p\u{2028}q\r\nr", 3, 1, "LS 一个单元 + CRLF 配对一个单元"),
    ];
    for (text, want_line, want_col, why) in rows {
        let mut c = core_with("start\nbelow\n");
        c.cursor = CursorPos { line: 1, col: 0 };
        c.insert_str(text);
        // 夹具自证：粘贴确实造出了那一串行（否则下面的列号断言是空对空）
        assert_eq!(
            (0..c.doc.line_count())
                .map(|i| c.line_body_without_eol(i))
                .collect::<Vec<_>>(),
            if want_line == 2 {
                vec!["start", "p", "qbelow", ""]
            } else {
                vec!["start", "p", "q", "rbelow", ""]
            },
            "{why}：入文后的行结构"
        );
        assert_eq!(
            c.cursor,
            CursorPos {
                line: want_line,
                col: want_col
            },
            "{why}：光标要落在插入文本的真正末尾（行号按全集、列号不含行界字符）"
        );
        assert!(
            c.doc.line_ending() == LineEnding::Lf,
            "{why}：夹具是 LF 文档"
        );
    }
}

#[test]
fn enter_and_paste_follow_dominant_line_ending() {
    // CRLF 文档：回车（插 \n）与粘贴的混合行尾都归一为 \r\n
    let mut c = core_with("a\r\nb");
    c.cursor = CursorPos { line: 0, col: 1 }; // 'a' 之后
    c.insert_str("\n");
    assert_eq!(c.doc.to_text(), "a\r\n\r\nb", "回车应插入主导行尾 CRLF");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 0 });
    assert_eq!(c.doc.line_ending(), LineEnding::CrLf);

    // 此时光标在第 1 行行首；粘贴混合行尾文本统一改写为主导行尾
    c.insert_str("剪贴板\r\n来了\n多行");
    assert_eq!(
        c.doc.to_text(),
        "a\r\n剪贴板\r\n来了\r\n多行\r\nb",
        "粘贴的 LF/CRLF 应统一改写为主导行尾"
    );
    assert_eq!(
        c.cursor,
        CursorPos { line: 3, col: 2 },
        "光标推进按 EOL 单元计列"
    );

    // LF 文档：CRLF 粘贴归一为 \n，行为与旧版一致
    let mut lf = core_with("");
    lf.insert_str("x\r\ny\rz");
    assert_eq!(
        lf.doc.to_text(),
        "x\ny\nz",
        "LF 文档把 CRLF/孤立 CR 归一为 LF"
    );
    assert_eq!(lf.cursor, CursorPos { line: 2, col: 1 });

    // 无换行内容不产生任何改动（光标先移到文末再插入）
    let mut plain = core_with("plain");
    plain.cursor = CursorPos { line: 0, col: 5 };
    plain.insert_str("中文🚀");
    assert_eq!(plain.doc.to_text(), "plain中文🚀");
}

#[test]
fn crlf_document_keeps_eol_through_undo() {
    let mut c = core_with("l1\r\nl2\r\n");
    c.cursor = CursorPos { line: 1, col: 2 }; // 行尾
    c.insert_str("\n");
    assert_eq!(c.doc.to_text(), "l1\r\nl2\r\n\r\n", "行尾回车追加一个 CRLF");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "l1\r\nl2\r\n", "撤销完整还原");
    assert_eq!(
        c.doc.line_ending(),
        LineEnding::CrLf,
        "快照携带同一行尾元数据"
    );
}

// ---------- P14 Tab 输入与制表位列宽 ----------

#[test]
fn tab_widths_advance_to_next_tab_stop() {
    // 'a'=1 列；Tab 在第 1 列推进到第 4 列（占 3）；'b'=1 → 共 5
    assert_eq!(display_cols_chars("a\tb".chars()), 5.0);
    // Tab 恰在制表位上：至少仍占 1 列（"abc\t" = 3+1）
    assert_eq!(display_cols_chars("abc\td".chars()), 5.0);
    assert_eq!(display_cols_chars("\t".chars()), TAB_STOP_COLS as f32);

    // prefix_width 按字符索引取前缀宽：过 Tab 处发生跳跃
    assert_eq!(prefix_width("a\tb", 1), 1.0, "只有 'a'");
    assert_eq!(prefix_width("a\tb", 2), 4.0, "'a'+Tab 应到第 4 制表位");
    assert_eq!(prefix_width("a\tb", 3), 5.0, "再加 'b'");

    // 与像素换算单调一致（caret/选区/着色段共用此路径）
    let cw = EditorCore::default().char_width();
    for i in 0..=4 {
        let a = prefix_width("a\tb", i) * cw;
        let b = prefix_width("a\tb", (i + 1).min(3)) * cw;
        assert!(b >= a, "前缀宽必须随索引单调不减");
    }
}

#[test]
fn tab_inserts_as_literal_char_with_tab_aware_caret() {
    // Tab 是真实字符进文档：保存往返不失真，光标按字符推进 1
    let mut c = core_with("");
    c.insert_str("\t");
    assert_eq!(c.doc.to_text(), "\t", "文档存真实 \\t 字符");
    assert_eq!(c.cursor.col, 1);

    // 光标矩形按制表位宽度落位（第 1 个字符之后 = 第 4 显示列）
    let expect_x = c.gutter_width() + prefix_width("\t", 1) * c.char_width();
    assert!((c.caret_rect_relative().x - expect_x).abs() < 1e-4);

    // 行首 Tab 后再打字：后续列宽从制表位起算（hit_test 往返验证）
    c.cursor = CursorPos { line: 0, col: 1 };
    c.insert_str("xy");
    assert_eq!(c.doc.to_text(), "\txy");
    let hit = c.hit_test(
        c.gutter_width() + prefix_width("\txy", 3) * c.char_width() + 1.0,
        0.0,
    );
    assert_eq!(hit.col, 3, "像素位置反查字符索引必须与正向宽度一致");
}

#[test]
fn wide_line_cols_count_tab_expansion_for_hscroll_range() {
    // 含 Tab 的行：水平行程按展开后的显示列计（P13×P14 协同）
    let mut c = core_with(&format!("\t{}\n", "x".repeat(100)));
    c.set_viewport_width(400.0);
    assert_eq!(
        c.max_line_display_cols(),
        TAB_STOP_COLS + 100,
        "行首 Tab 占 4 列，高水位应按展开后计"
    );
}

// ---------- P121 智能缩进回车 ----------

#[test]
fn enter_inherits_leading_indent_of_current_line() {
    let mut c = core_with("    foo\nbar");
    c.cursor = CursorPos { line: 0, col: 7 }; // 行尾
    c.enter();
    assert_eq!(c.doc.to_text(), "    foo\n    \nbar");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 4 }, "光标落到缩进之后");
}

#[test]
fn enter_inside_indent_stops_at_caret() {
    // 光标停在行首空白内：只带到光标处，不把其后的空白拖到新行
    let mut c = core_with("   x");
    c.cursor = CursorPos { line: 0, col: 1 };
    c.enter();
    assert_eq!(c.doc.to_text(), " \n   x");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 });
}

#[test]
fn enter_on_whitespace_only_line_keeps_up_to_caret() {
    // 纯空白行：行首空白整体继承（首个非空白不存在，取光标列兜底）
    let mut c = core_with("\t \nend");
    c.cursor = CursorPos { line: 0, col: 2 };
    c.enter();
    assert_eq!(c.doc.to_text(), "\t \n\t \nend");
}

#[test]
fn enter_uses_dominant_eol_and_is_undoable() {
    // CRLF 文档：换行归一为 \r\n；换行+缩进一次插入、可整体撤销
    let mut c = core_with("  a\r\nb");
    c.cursor = CursorPos { line: 0, col: 3 };
    c.enter();
    assert_eq!(c.doc.to_text(), "  a\r\n  \r\nb");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "  a\r\nb");
}

// ---------- Markdown 页回车接住列表（编辑面） ----------

// ---------- P458（语言适配档5）：回车补一档（编辑面＝判据怎么落到文档上） ----------
//
// 接线那一档（设置开关、Markdown 优先、生产消息路）在 `tests/smart_indent.rs`；
// 这里只盯落地的形状。判据本身住在 `editpad_core::indent`，用例在 core 那一侧。

#[test]
fn enter_smart_adds_a_level_after_an_open_brace() {
    let mut c = core_with("if (x) {");
    c.set_language(Some("java"));
    c.cursor = CursorPos { line: 0, col: 8 }; // 行尾（`{` 是第 8 个字符，行体共 8 格）
    c.enter_smart();
    assert_eq!(c.doc.to_text(), "if (x) {\n    ");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 4 });
    assert!(c.undo());
    assert_eq!(
        c.doc.to_text(),
        "if (x) {",
        "换行与补的那一档必须**一次撤销**一起收回，否则撤完留下半截空行"
    );
}

#[test]
fn enter_smart_expands_a_paired_brace_into_three_lines() {
    let mut c = core_with("if (x) {}");
    c.set_language(Some("java"));
    c.cursor = CursorPos {
        line: 0,
        col: 8, // 正卡在 `{`(第 8 个字符) 与 `}`(第 9 个) 之间
    };
    c.enter_smart();
    assert_eq!(c.doc.to_text(), "if (x) {\n    \n}");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 4 });
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "if (x) {}", "展开三行也是一次撤销一发收回");
}

#[test]
fn enter_smart_expands_the_pair_even_when_the_caret_sits_off_the_brace() {
    // P459（编辑面）：`{` 与光标之间那一格空白不许把手势换成另一种结果。
    // 改前现量＝`if (x) { |}` 回车把 `}` 甩到**第 0 列**（走退档那一支），
    // 而紧贴的 `if (x) {|}` 同一手势展开三行——两块落点相差一格空白、产出相差一档。
    let mut c = core_with("if (x) { }");
    c.set_language(Some("java"));
    c.cursor = CursorPos { line: 0, col: 9 }; // `{`=7、空白=8、`}`=9 ⇒ 光标在空白之后
    c.enter_smart();
    assert_eq!(c.doc.to_text(), "if (x) { \n    \n}");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 4 });
    assert!(c.undo());
    assert_eq!(
        c.doc.to_text(),
        "if (x) { }",
        "空白留在原处：展开不许顺手删用户打的字符"
    );

    // 光标紧贴 `{`、`}` 在空白之后＝同一形（右边那截空白由 closers_only_tail 容忍）
    let mut d = core_with("if (x) { }");
    d.set_language(Some("java"));
    d.cursor = CursorPos { line: 0, col: 8 };
    d.enter_smart();
    assert_eq!(d.doc.to_text(), "if (x) {\n    \n }");
    assert_eq!(d.cursor, CursorPos { line: 1, col: 4 });
}

#[test]
fn enter_smart_gives_the_level_back_before_a_trailing_closer() {
    let mut c = core_with("    foo();}");
    c.set_language(Some("java"));
    c.cursor = CursorPos { line: 0, col: 10 }; // `}` 在第 11 个字符处（前面 10 格）
    c.enter_smart();
    assert_eq!(c.doc.to_text(), "    foo();\n}");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 0 });
}

#[test]
fn enter_smart_gives_the_level_back_when_the_closer_is_not_adjacent() {
    // P459：`closers_only_tail` 自写成"连着好几个、中间夹空白"都算只剩闭括号，可②当年
    // 还叠了一句"紧贴光标的那个字符必须是 `}`"——自己允许的形状被自己挡在门外。
    // 改前现量＝这一形给 Plain（`}` 留在原地、一档不退）。
    let mut c = core_with("    foo();  }");
    c.set_language(Some("java"));
    c.cursor = CursorPos { line: 0, col: 10 }; // `;` 之后隔着两格空白才到 `}`
    c.enter_smart();
    assert_eq!(c.doc.to_text(), "    foo();\n  }");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 0 });
}

#[test]
fn enter_smart_uses_the_documents_own_step_not_a_fixed_four() {
    // 一份 2 格一档的 Python：块头后回车只补 2 格。硬补 4 会把整份文件的阶梯推歪，
    // 而 syntect 那里根本没有"这门语言用几格"这个数可取（core 的模块头记着这条现量）。
    let mut c = core_with("def f():\n  pass");
    c.set_language(Some("py"));
    c.cursor = CursorPos { line: 0, col: 8 }; // "def f():" 共 8 格
    c.enter_smart();
    assert_eq!(c.doc.to_text(), "def f():\n  \n  pass");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 2 });
}

/// 纯空白行不是缩进证据：4 格一档的文件里夹一行残留 2 个空格，回车不许按
/// 2 格写（旧采样把那一行的空白原样交出去，与真正的 2 格行无法区分）。
#[test]
fn doc_indent_step_ignores_whitespace_only_lines() {
    let c = core_with("def f():\n    x\n  \n    y");
    assert_eq!(c.doc_indent_step(), Some(4), "纯空白行不许把步长拉成 2");
    // 反面对照：带内容的 2 格行仍然是证据（取最外层那一档）
    let d = core_with("def f():\n    x\n  y");
    assert_eq!(d.doc_indent_step(), Some(2));
}

#[test]
fn enter_smart_follows_the_dominant_line_ending() {
    // CRLF 文档：换行归一成 `\r\n`（两个字符），而光标列按**字符列**给——
    // 这正是 `EnterPlan` 不用"从插入末尾回数几格"的理由（那样在这里就会错两格）。
    let mut c = core_with("if (x) {\r\n}");
    c.set_language(Some("java"));
    c.cursor = CursorPos { line: 0, col: 8 }; // 行体 "if (x) {" 的第 8 格＝`\r` 之前
    c.enter_smart();
    assert_eq!(c.doc.to_text(), "if (x) {\r\n    \r\n}");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 4 });
}

#[test]
fn enter_smart_on_an_unlisted_or_plain_page_equals_the_old_enter() {
    // 判据的 `Plain` 那一支：名单外的语言即使走了新入口，产出也与旧 `enter()` 逐字相同。
    // 这一格与 `tests/smart_indent.rs` 里"设置关着"那一格是**两条不同的路**：
    // 那条钉开关，这条钉"开着也不动名单外"。
    // ⚠️ 这里**逐列对照**而不是点列断言：`insert_str` 的偏移是 `line_to_char＋col`，
    // 列数错一格就越界（ropey 直接 panic，本轮红过一次），而 CRLF 文档里错一格
    // 还能捅进行尾单元中间。让期望值从旧入口自己长出来，这一族错就再也犯不了。
    for text in ["    ERROR boom {", "if (x) {", "  a\n  b", "x"] {
        let body_len = text.lines().next().unwrap().chars().count();
        for col in 0..=body_len {
            let run = |smart: bool| {
                let mut c = core_with(text);
                c.set_language(Some("nosuchlang"));
                c.cursor = CursorPos { line: 0, col };
                if smart {
                    c.enter_smart();
                } else {
                    c.enter();
                }
                (c.doc.to_text(), c.cursor)
            };
            assert_eq!(run(true), run(false), "{text:?} @ 列 {col}");
        }
    }
}

#[test]
fn enter_smart_with_a_selection_defers_to_the_old_enter() {
    // 有选区＝交回旧 `enter()`：`insert_str` 会先把选区整块替换掉，替换跨几行
    // 取决于选区，而新入口按"起点行的下一行"放光标——那种落点上算式不成立。
    // ⚠️ 这条**不比手写常量**，比两个入口的产出：我第一版在这里猜了一个期望串，
    // 形状是错的（选区替换的行数不是人算出来的东西）。对照式不需要猜。
    let build = |smart: bool| {
        let mut c = core_with("aaa\nbbb\nccc");
        c.set_language(Some("java"));
        c.cursor = CursorPos { line: 2, col: 1 };
        c.anchor = Some(CursorPos { line: 0, col: 1 });
        if smart {
            c.enter_smart();
        } else {
            c.enter();
        }
        (c.doc.to_text(), c.cursor)
    };
    assert_eq!(
        build(true),
        build(false),
        "选区路径必须与旧 enter() 逐字同一形状"
    );
}

#[test]
fn enter_markdown_continues_unordered_ordered_and_task_items() {
    let mut c = core_with("- 甲");
    c.cursor = CursorPos { line: 0, col: 3 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "- 甲\n- ");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 2 });
    // 空项上再按一次＝退出列表：标记删掉，留一个段间空行
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "- 甲\n\n");
    assert_eq!(c.cursor, CursorPos { line: 2, col: 0 });

    let mut c = core_with("3. 甲\n尾行");
    c.cursor = CursorPos { line: 0, col: 4 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "3. 甲\n4. \n尾行", "有序号进位");

    let mut c = core_with("- [x] 甲");
    c.cursor = CursorPos { line: 0, col: 7 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "- [x] 甲\n- [ ] ", "已勾的项接出来是空框");

    let mut c = core_with("  - 甲");
    c.cursor = CursorPos { line: 0, col: 5 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "  - 甲\n  - ", "缩进跟着走");
}

#[test]
fn enter_markdown_leaves_non_list_lines_to_smart_indent() {
    // 非列表行＝与 enter() 逐字相同（继承行首缩进、不加标记）
    let mut c = core_with("    foo");
    c.cursor = CursorPos { line: 0, col: 7 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "    foo\n    ");
    // 光标还停在标记之前＝不接管（那一下就是在行首断行，不是续写列表）
    let mut c = core_with("- 甲");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "\n- 甲");
}

#[test]
fn enter_markdown_does_not_number_an_overlong_ordered_marker() {
    // P464（编辑面）：`18446744073709551615.` 正好是 `usize::MAX`——改前这里按回车
    // 进位算 `n + 1` ⇒ **debug 当场 panic**（整条编辑路炸掉）、release 绕回 `0. `。
    // 预览那一侧同一条行不是列表项，所以编辑面也不许接。
    let mut c = core_with("18446744073709551615. 甲");
    c.cursor = CursorPos { line: 0, col: 23 };
    c.enter_markdown();
    assert_eq!(
        c.doc.to_text(),
        "18446744073709551615. 甲\n",
        "超出位数上限那一形＝普通回车，不补标记"
    );
    // 九位仍然照接（把闸收到 8 位也算蒙混过关）
    let mut d = core_with("999999999. 甲");
    d.cursor = CursorPos { line: 0, col: 12 };
    d.enter_markdown();
    assert_eq!(
        d.doc.to_text(),
        "999999999. 甲\n1000000000. ",
        "九位标记照常进位"
    );
}

// ---------- 第 315 轮 C5：Markdown 页回车接住引用块（编辑面） ----------

#[test]
fn enter_markdown_continues_the_quote_bar_and_exits_it() {
    let mut c = core_with("> 甲");
    c.cursor = CursorPos { line: 0, col: 3 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "> 甲\n> ", "栏跟着接下去");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 2 });
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "> 甲\n\n", "空栏上再按一次＝退出引用");

    let mut c = core_with("> - 甲");
    c.cursor = CursorPos { line: 0, col: 5 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "> - 甲\n> - ", "栏里的列表一起接");

    let mut c = core_with(">> 甲");
    c.cursor = CursorPos { line: 0, col: 4 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), ">> 甲\n>> ", "两层栏各带一份");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 3 });

    // 栏里剩一个空列表项：只摘列表那截、栏留着（一层一层退，按一下跳两层太陡）
    let mut c = core_with("> - ");
    c.cursor = CursorPos { line: 0, col: 4 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), "> \n", "摘掉 `- `，栏不跟着一起消失");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 0 });

    // 光标还停在栏之内＝不接管（那一下就是在引用里断行，不是另起一段引用）
    let mut c = core_with("> 甲");
    c.cursor = CursorPos { line: 0, col: 1 };
    c.enter_markdown();
    assert_eq!(c.doc.to_text(), ">\n 甲", "行内断行，续的是普通缩进回车");
}

// ---------- 第 315 轮 C2：Markdown 行内标记包／解（编辑面） ----------

use editpad_core::markdown::MdInlineMarker as M;

#[test]
fn wrap_bold_marks_the_selection_then_unties_it() {
    let mut c = core_with("是重点的");
    c.select_span(0, 1, 2); // 选中「重点」
    assert!(c.wrap_selection(M::Bold));
    assert_eq!(c.doc.to_text(), "是**重点**的");
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 3 }));
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 5 },
        "包完选区还罩住正文"
    );
    // 第二下的选区里只剩正文，记号长在**外面** ⇒ 解包判的是邻接上下文
    assert!(c.wrap_selection(M::Bold));
    assert_eq!(c.doc.to_text(), "是重点的", "再按一次剥回原样");
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 1 }));
    assert_eq!(c.cursor, CursorPos { line: 0, col: 3 });
    // 两下各一个快照：撤销一次退掉解，再撤一次退掉包
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "是**重点**的");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "是重点的");
}

#[test]
fn wrap_without_selection_lands_an_empty_pair_and_the_next_press_eats_it() {
    let mut c = core_with("正文");
    c.cursor = CursorPos { line: 0, col: 1 };
    c.anchor = None;
    assert!(c.wrap_selection(M::Code));
    assert_eq!(c.doc.to_text(), "正``文");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 2 },
        "光标落在两记号中间"
    );
    assert_eq!(c.anchor, None, "零宽不当选区用");
    assert!(c.wrap_selection(M::Code));
    assert_eq!(c.doc.to_text(), "正文", "空对上的再按一次＝整对删掉");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 1 });
}

#[test]
fn wrap_link_hands_the_caret_to_the_target_slot() {
    let mut c = core_with("官网");
    c.select_span(0, 0, 2);
    assert!(c.wrap_selection(M::Link));
    assert_eq!(c.doc.to_text(), "[官网]()");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 5 },
        "光标在括号中间，等着贴 URL"
    );
    assert_eq!(c.anchor, None);
}

#[test]
fn wrap_keeps_cjk_columns_and_multiline_selections() {
    // 汉字列宽：选区起点在 CJK 之后，记号与光标都得落在**字符**列上
    let mut c = core_with("甲乙丙丁");
    c.select_span(0, 2, 2);
    assert!(c.wrap_selection(M::Italic));
    assert_eq!(c.doc.to_text(), "甲乙*丙丁*");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 5 });
    // 跨行选区照包（粗体跨行在预览里确实成立）
    let mut c = core_with("甲\n乙");
    c.select_span(0, 0, 4);
    assert!(c.wrap_selection(M::Bold));
    assert_eq!(c.doc.to_text(), "**甲\n乙**");
    assert_eq!(
        c.doc.line_count(),
        2,
        "包一层不改行数＝书签映射本来就不必动"
    );
}

// ---------- P122 删词（Ctrl+Backspace / Ctrl+Delete） ----------
#[test]
fn delete_word_left_removes_to_word_start_and_is_undoable() {
    let mut c = core_with("foo   bar");
    c.cursor = CursorPos { line: 0, col: 9 };
    assert!(c.delete_word(true));
    assert_eq!(c.doc.to_text(), "foo   ", "只删词本身，行中空白保留");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 6 });
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "foo   bar");
}

#[test]
fn delete_word_left_crosses_line_and_merges() {
    let mut c = core_with("ab\n");
    c.cursor = CursorPos { line: 1, col: 0 }; // 幻影行
    assert!(c.delete_word(true));
    assert_eq!(c.doc.to_text(), "ab", "删掉幻影行前的换行单元");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn delete_word_right_removes_to_word_end() {
    let mut c = core_with("ab  cd");
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(c.delete_word(false));
    assert_eq!(c.doc.to_text(), "  cd", "词尾删词不动行中空白");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });
}

#[test]
fn delete_word_with_selection_deletes_selection_instead() {
    let mut c = core_with("abcdef");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.delete_word(true));
    assert_eq!(c.doc.to_text(), "cdef", "有选区退化为删选区");
}

#[test]
fn delete_word_at_document_edge_is_noop() {
    let mut c = core_with("ab");
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(!c.delete_word(true));
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(!c.delete_word(false));
    assert_eq!(c.doc.to_text(), "ab");
}

#[test]
fn current_line_copy_text_includes_line_ending() {
    let mut c = core_with("a\r\nb\nc");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert_eq!(c.current_line_copy_text(), "a\r\n", "CRLF 行按原样取整行");
    c.cursor = CursorPos { line: 1, col: 0 };
    assert_eq!(c.current_line_copy_text(), "b\n");
    c.cursor = CursorPos { line: 2, col: 1 };
    assert_eq!(c.current_line_copy_text(), "c", "无行尾的末行只取正文");
    // 幻影末行 = 空串
    let mut p = core_with("x\n");
    p.cursor = CursorPos { line: 1, col: 0 };
    assert_eq!(p.current_line_copy_text(), "");
}

// ---------- P123 查找命中高亮 ----------

#[test]
fn match_line_pieces_split_multiline_hits_by_display_span() {
    let c = core_with("ab\ncd\r\nef");
    // 单行命中：恒等片段
    assert_eq!(
        c.match_line_pieces(&editpad_core::MatchPos {
            line: 0,
            col: 1,
            len_chars: 1
        }),
        vec![(0, 1, 2)]
    );
    // 跨行命中：显示跨度口径（\r\n 计 1）——"d" + 换行 + "e"
    assert_eq!(
        c.match_line_pieces(&editpad_core::MatchPos {
            line: 1,
            col: 1,
            len_chars: 3
        }),
        vec![(1, 1, 2), (2, 0, 1)]
    );
    // 零宽命中与行号越界：空表（绘制层跳过）
    assert!(c
        .match_line_pieces(&editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 0
        })
        .is_empty());
    assert!(c
        .match_line_pieces(&editpad_core::MatchPos {
            line: 9,
            col: 0,
            len_chars: 2
        })
        .is_empty());
}

// ---------- P125 覆写模式 ----------

#[test]
fn overwrite_typing_replaces_char_in_line() {
    let mut c = core_with("abc");
    c.overwrite = true;
    c.cursor = CursorPos { line: 0, col: 1 };
    c.insert_str("X");
    assert_eq!(c.doc.to_text(), "aXc");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn overwrite_at_line_end_appends_and_newline_never_overwrites() {
    let mut c = core_with("ab");
    c.overwrite = true;
    c.cursor = CursorPos { line: 0, col: 2 };
    c.insert_str("c");
    assert_eq!(c.doc.to_text(), "abc", "行尾无字符可替换：照常追加");
    c.cursor = CursorPos { line: 0, col: 3 };
    c.insert_str("\n");
    assert_eq!(c.doc.to_text(), "abc\n", "换行永不参与覆写");
}

#[test]
fn overwrite_multi_char_paste_still_inserts() {
    let mut c = core_with("abc");
    c.overwrite = true;
    c.cursor = CursorPos { line: 0, col: 0 };
    c.insert_str("XY");
    assert_eq!(c.doc.to_text(), "XYabc", "多字符（粘贴/IME 上屏）恒插入");
}

#[test]
fn overwrite_typing_groups_into_single_undo() {
    let mut c = core_with("abcdef");
    c.overwrite = true;
    c.cursor = CursorPos { line: 0, col: 0 };
    for ch in ["X", "Y", "Z"] {
        c.insert_str(ch);
    }
    assert_eq!(c.doc.to_text(), "XYZdef");
    assert!(c.undo(), "连续覆写打字成组：一次撤销");
    assert_eq!(c.doc.to_text(), "abcdef");
}

/// 回归：`Document::remove_range` 收的是**字符**下标，旧实现传的
/// `char::len_utf8()`（字节数）——压在 3 字节汉字上打一个字母会连带吃掉
/// 后面两个字符（本例把下一行都吸进来了）。
#[test]
fn overwrite_replaces_exactly_one_wide_char() {
    let mut c = core_with("中心\nnext");
    c.overwrite = true;
    c.cursor = CursorPos { line: 0, col: 0 };
    c.insert_str("A");
    assert_eq!(c.doc.to_text(), "A心\nnext", "只吃掉光标下的那一个字符");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 1 });
}

#[test]
fn overwrite_on_final_char_of_document_does_not_overrun() {
    // 文档只剩一个 3 字节字符：旧实现按 0..3 删，右端点越出文本长度
    let mut c = core_with("中");
    c.overwrite = true;
    c.cursor = CursorPos { line: 0, col: 0 };
    c.insert_str("A");
    assert_eq!(c.doc.to_text(), "A", "覆写最后一个字符不得越界、不得多吃");
}

#[test]
fn apply_tool_transforms_selection_and_reselects() {
    let mut c = core_with("foo bar");
    c.select_span(0, 4, 3); // 选中 "bar"
    assert!(c.apply_tool(ToolKind::ToolBase64Encode).unwrap());
    assert_eq!(c.doc.to_text(), "foo YmFy");
    assert_eq!(
        c.selected_text().as_deref(),
        Some("YmFy"),
        "选区保持覆盖新文本"
    );
    // 解码往返
    assert!(c.apply_tool(ToolKind::ToolBase64Decode).unwrap());
    assert_eq!(c.doc.to_text(), "foo bar");
    // 无选区 → Err
    c.anchor = None;
    c.cursor = CursorPos { line: 0, col: 7 };
    assert!(c.apply_tool(ToolKind::ToolMd5).is_err());
    // 无效 Base64 → Err 不动文档
    c.select_span(0, 0, 1);
    assert!(c.apply_tool(ToolKind::ToolBase64Decode).is_err());
    assert_eq!(c.doc.to_text(), "foo bar");
}

#[test]
fn apply_tool_hash_replaces_selection_with_hex() {
    let mut c = core_with("abc");
    c.select_span(0, 0, 3);
    assert!(c.apply_tool(ToolKind::ToolSha256).unwrap());
    assert_eq!(
        c.doc.to_text(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
#[test]
fn overwrite_resets_on_document_change() {
    let mut c = core_with("a");
    c.overwrite = true;
    c.reset_document(Document::from_str("b"));
    assert!(!c.overwrite, "换文档复位为插入模式");
}

/// R-11／R-22 的尾族：`insert_str` 的覆写判据只排 `\n`/`\r`，把 VT/FF/NEL/LS/PS
/// 这类异体行界当成普通可覆盖字符。它们是 ropey 行模型里真正的换行单元，
/// 覆写模式必须像遇到 `\n` 一样只插入分隔、不得吃掉后一个字符。
#[test]
fn overwrite_single_exotic_line_break_inserts_instead_of_eating_the_next_char() {
    let rows = [
        ("\n", "LF 对照"),
        ("\u{000B}", "VT"),
        ("\u{000C}", "FF"),
        ("\u{0085}", "NEL"),
        ("\u{2028}", "LS"),
        ("\u{2029}", "PS"),
    ];
    for (sep, label) in rows {
        let mut c = core_with("abcd");
        c.overwrite = true;
        c.cursor = CursorPos { line: 0, col: 1 };
        c.insert_str(sep);
        assert_eq!(
            c.doc.to_text(),
            format!("a{sep}bcd"),
            "{label}: 单字符行界不得被覆写成普通字而吃掉 b"
        );
        assert!(c.undo(), "{label}: 这一步仍应可撤销");
        assert_eq!(c.doc.to_text(), "abcd", "{label}: 撤销不得留下被吞掉的 b");
    }
}

/// 行界必须是撤销打字组的分隔：`a`＋异体行界＋`b` 若被并进同一快照，一次
/// Ctrl+Z 会把三字一起撤掉，而 LF 对照组只撤掉 b。用同一张表把两个口径钉成一份。
#[test]
fn exotic_line_break_breaks_the_typing_undo_group_like_lf() {
    let rows = [
        ("\n", "LF 对照"),
        ("\u{000B}", "VT"),
        ("\u{000C}", "FF"),
        ("\u{0085}", "NEL"),
        ("\u{2028}", "LS"),
        ("\u{2029}", "PS"),
    ];
    for (sep, label) in rows {
        let mut c = core_with("");
        c.insert_str("a");
        c.insert_str(sep);
        c.insert_str("b");
        assert_eq!(c.doc.to_text(), format!("a{sep}b"), "{label}: 夹具正文");
        assert!(c.undo(), "{label}: 第一次撤销");
        assert_eq!(
            c.doc.to_text(),
            format!("a{sep}"),
            "{label}: 第一次撤销只应撤掉行界后的 b，不得越过行界"
        );
        assert!(c.undo(), "{label}: 第二次撤销");
        assert_eq!(c.doc.to_text(), "a", "{label}: 第二次只撤掉行界");
        assert!(c.undo(), "{label}: 第三次撤销");
        assert_eq!(c.doc.to_text(), "", "{label}: 第三次才撤掉 a");
        assert!(!c.undo(), "{label}: 历史应已清空且不得多造快照");
    }
}

// ---------- 关态横向剔除的窗口求解（纯函数 + 退路门控） ----------
//
// xs 口径 = `shape_row_xs`：`len == 字符数 + 1`，`xs[i]` 为第 i 个字符左缘、
// 末项为行尾 x，单调不减。下列用例一律用「每字符 10px」的理想表，
// 使「哪几个字符该留在窗口里」可以手算核对。

#[test]
fn h_clip_window_of_xs_covers_exactly_the_char_band() {
    let xs: Vec<f32> = (0..=10).map(|i| i as f32 * 10.0).collect(); // 10 字符 × 10px
                                                                    // 可视区覆盖整行 → 不剔
    assert_eq!(visible_window_of_xs(&xs, 0.0, 100.0, 0), (0, 10));
    // 左界 50 压在字符 5 的起点上：字符 4 占 [40,50] 恰好整枚在界外
    assert_eq!(visible_window_of_xs(&xs, 50.0, 100.0, 0), (5, 10));
    // 左界 55 落在字符 5 内部 → 横跨边界的字符必须保留
    assert_eq!(visible_window_of_xs(&xs, 55.0, 100.0, 0), (5, 10));
    // 右界 90：字符 9 起点恰为 90（零宽度落在界外）→ 弃
    assert_eq!(visible_window_of_xs(&xs, 0.0, 90.0, 0), (0, 9));
    // 右界 95：字符 9 占 [90,100] 被右界切到 → 保留
    assert_eq!(visible_window_of_xs(&xs, 0.0, 95.0, 0), (0, 10));
    // 两侧各留余量（边界子串独立 shaping 的连字/字距差推到裁剪带里）
    assert_eq!(visible_window_of_xs(&xs, 50.0, 100.0, 2), (3, 10));
    // 可视区整体在行右端之外 → 空窗口（一字符都不必 shape）
    assert_eq!(visible_window_of_xs(&xs, 500.0, 600.0, 0), (10, 10));
    // 可视区整体在行左端之外（横向滚动量不足以为负的退化控件）→ 同样空窗口
    assert_eq!(visible_window_of_xs(&xs, -50.0, -10.0, 0), (0, 0));
}

#[test]
fn h_clip_window_of_xs_degrades_safely_on_degenerate_input() {
    // 空行（表只有一项 = 行首 0）
    assert_eq!(visible_window_of_xs(&[0.0], 0.0, 100.0, 0), (0, 0));
    // 单字符行，可视区盖住它
    assert_eq!(visible_window_of_xs(&[0.0, 10.0], 0.0, 10.0, 0), (0, 1));
    // 区间反向 / 零宽 → 宁可不剔
    let xs: Vec<f32> = (0..=10).map(|i| i as f32 * 10.0).collect();
    assert_eq!(visible_window_of_xs(&xs, 80.0, 20.0, 0), (0, 10));
    assert_eq!(visible_window_of_xs(&xs, 50.0, 50.0, 0), (0, 10));
    // NaN（bounds/滚动量异常）→ 整行，恒安全
    assert_eq!(
        visible_window_of_xs(&xs, f32::NAN, 100.0, 0),
        (0, 10),
        "NaN 不得把正文剔空"
    );
    assert_eq!(
        visible_window_of_xs(&xs, 0.0, f32::INFINITY, 0),
        (0, 10),
        "INFINITY 右界 = 不剔"
    );
    // 余量再大也不会越界（lo≤hi 恒成立）
    let (lo, hi) = visible_window_of_xs(&xs, 50.0, 60.0, 999);
    assert_eq!((lo, hi), (0, 10));
}

#[test]
fn h_clip_window_falls_back_to_full_line_unless_layout_matches() {
    let long = "z".repeat(2000);
    let mut c = core_with(&long);
    let text = c.line_text(0);
    assert_eq!(text.chars().count(), 2000);
    let x_to = 6000.0f32;
    // ① 本行未注入布局 → 整行（列模型反推窗口是 O(行长)，剔了反而更贵）
    assert_eq!(
        c.h_clip_window(0, &text, 2000, 5000.0, x_to),
        (0, 2000, 0.0)
    );
    // ② 表没盖住本帧右缘（P443 之前写的是「表长与行字符数不吻合」——行刚变短/
    //    变长是同一件事的一种，前缀表盖不住右缘也算）→ 整行
    c.set_row_layout(0, (0..=5).map(|i| i as f32 * 10.0).collect::<Vec<f32>>());
    assert_eq!(
        c.h_clip_window(0, &text, 2000, 5000.0, x_to),
        (0, 2000, 0.0)
    );
    // 吻合后按表裁剪：每字符 10px ⇒ 可视区 [5000,6000] 是字符 500..600，
    // 左右各 64 字符余量 → [436, 664)，起点像素 = 4360
    c.set_row_layout(0, (0..=2000).map(|i| i as f32 * 10.0).collect::<Vec<f32>>());
    assert_eq!(
        c.h_clip_window(0, &text, 2000, 5000.0, x_to),
        (436, 664, 4360.0),
        "窗口与行首偏移必须同源（偏移取自行级布局，不是列模型）"
    );
    // ③ 字号失配（缩放帧旧 xs）→ 整行，与 px_of_len 同一判据
    c.row_layouts_font_size = c.font_size + 5.0;
    assert_eq!(
        c.h_clip_window(0, &text, 2000, 5000.0, x_to),
        (0, 2000, 0.0)
    );
    c.row_layouts_font_size = c.font_size;
    // ④ 可视区盖住整行 → 走整行退路（常见短行路径零行为变更）
    assert_eq!(c.h_clip_window(0, &text, 2000, 0.0, 1e9), (0, 2000, 0.0));
}

// ---------- P443 超长行的前缀排版（一行只 shape 够本帧用的那一段） ----------

#[test]
fn p443_char_prefix_end_splits_on_char_boundaries() {
    use crate::editor::metrics::char_prefix_end;
    let t = "中a文b";
    assert_eq!(char_prefix_end(t, 0), 0);
    assert_eq!(char_prefix_end(t, 1), 3, "第 1 个字符是三字节的中文字");
    assert_eq!(char_prefix_end(t, 2), 4);
    assert_eq!(char_prefix_end(t, 99), t.len(), "n 超过字符数时交整条");
}

#[test]
fn p443_shape_row_xs_covering_extends_until_the_band_is_covered() {
    let line = "x".repeat(4000);
    let font = iced::Font::MONOSPACE;
    // 故意只给 4 个字符的起始前缀：算式必须自己按倍扩展，直到盖住 band_right
    let t = shape_row_xs_covering(font, 16.0, &line, 4, 1200.0, 4000).expect("该有字形");
    let covered = t.len() - 1;
    assert!(covered > 4, "只给 4 个字符时应当扩展，实得 {covered}");
    assert!(
        t[covered] >= 1200.0,
        "扩展后必须盖到右缘，实得 {}",
        t[covered]
    );
    assert!(
        covered < 4000,
        "盖得住右缘就不必 shape 整行，实得 {covered}（额度没生效）"
    );
    // want == lens 那一档＝与改前逐字同一条路径（不扩展、也不截）
    let full = shape_row_xs_covering(font, 16.0, &line, 4000, 1e9, 4000).expect("该有字形");
    assert_eq!(
        full.len().saturating_sub(1),
        4000,
        "want == lens 必须交整行表"
    );
}

#[test]
fn p443_h_clip_window_accepts_a_prefix_table_that_reaches_the_band() {
    let long = "z".repeat(2000);
    let mut c = core_with(&long);
    let text = c.line_text(0);
    assert_eq!(text.chars().count(), 2000, "夹具自检");
    // 前缀表：0..=200 字符、每字符 10px（表尾 2000px，比行长短得多）
    let prefix: Vec<f32> = (0..=200).map(|i| i as f32 * 10.0).collect();
    c.set_row_layout(0, prefix);
    // 右缘 800px 在覆盖内 ⇒ 敢剔，且剔到「视口右缘 + 两侧余量」而不是整行
    let (lo, hi, _) = c.h_clip_window(0, &text, 2000, 0.0, 800.0);
    assert_eq!(
        (lo, hi),
        (0, 144),
        "前缀盖得住右缘时必须按视口剔（800px = 第 80 列 + 64 余量）"
    );
    assert!(hi < 2000, "剔完还剩 {hi}／2000，等于没剔");
    // 右缘 5000px 超出表的覆盖 ⇒ 宁可不剔（整行＝既有口径，绝不因剔除漏画）
    assert_eq!(
        c.h_clip_window(0, &text, 2000, 0.0, 5000.0),
        (0, 2000, 0.0),
        "前缀盖不住右缘时不许剔"
    );
}

/// `shape_row_xs` 把 cosmic-text 的 `g.start` 当**字节**偏移回切字符序号
/// （`text[..g.start]`），这一步没有 `is_char_boundary` 判据：
/// 它的成立前提是"簇起点永远落在字符边界上"，而那是本仓之外的保证。
/// 本用例不证那条前提（证不了），钉的是前提一旦被破坏当场就红——纯 ASCII 行
/// 照不出这种破坏（字节＝字符），所以夹具必须带多字节字符。
#[test]
fn shaping_multibyte_lines_returns_one_x_per_char() {
    let font = iced::Font::MONOSPACE;
    for text in [
        "中文字",         // 每字 3 字节
        "a中b文",         // 多字节与普通字符交错
        "abc\u{1F600}中", // 4 字节 emoji
        "official 中文",  // 连字候选（fi）后面跟多字节
        "   中文",        // 行首空白 + 多字节
    ] {
        let xs = crate::editor::metrics::shape_row_xs(font, 16.0, text)
            .unwrap_or_else(|| panic!("{text:?} 该有布局（量度失败＝整行退回列模型）"));
        assert_eq!(
            xs.len(),
            text.chars().count() + 1,
            "{text:?}：表长必须＝字符数 + 1（行尾那格），实得 {}",
            xs.len()
        );
        assert!(
            xs.windows(2).all(|w| w[1] > w[0]),
            "{text:?}：每个字符都占正宽度 ⇒ 逐格严格递增，实得 {xs:?}"
        );
    }
}

/// C1：字形起点（**字节**）→ 字符序号不再逐个从行首回数（那是 O(行长²)）。
///
/// 判据取**次数**（与构建档无关）：换算累计数过的字符数必须 ≤ 行字节数。
/// 改前这一格是 n(n-1)/2 步——release 实测 2 万字符/行 `shape_row_xs` 11.27 ms
/// 里 9.84 ms 花在这一步，改后总步数 2 万、同一条路径降到 1.4 ms 量级。
/// 下界那一句是夹具自证：读数为 0 等于根本没走换算（例如量度失败提前返回）。
#[test]
fn shaping_long_lines_indexes_glyph_starts_in_one_pass() {
    use crate::editor::metrics::{shape_row_xs, take_cluster_index_steps};
    let font = iced::Font::MONOSPACE;
    let _ = take_cluster_index_steps();
    let text = "x".repeat(20_000);
    let xs = shape_row_xs(font, 16.0, &text).expect("该有布局（量度失败＝整行退回列模型）");
    assert_eq!(
        xs.len(),
        text.chars().count() + 1,
        "夹具自证：表长必须＝字符数 + 1（行尾那格）"
    );
    let steps = take_cluster_index_steps();
    assert!(
        steps > 0,
        "夹具自证：确实换算过字形起点（读数 0 说明这条路径没走）"
    );
    assert!(
        steps <= text.len(),
        "每个字节最多数一次：实得 {steps} 步／{} 字节（从行首回数会是 {} 步量级）",
        text.len(),
        text.len() * text.len().saturating_sub(1) / 2
    );
}

/// 同一契约的多字节格：步数按**字符**结算（不是字节），且表仍逐字符递增。
/// 夹具混了 1/3/4 字节（emoji）三种宽度，专防"按字节当字符"这种静默错位。
#[test]
fn shaping_multibyte_rows_indexes_glyph_starts_in_one_pass() {
    use crate::editor::metrics::{shape_row_xs, take_cluster_index_steps};
    let font = iced::Font::MONOSPACE;
    let text = "a中\u{1F600}x".repeat(500);
    let _ = take_cluster_index_steps();
    let xs = shape_row_xs(font, 16.0, &text).expect("该有布局");
    let chars = text.chars().count();
    assert_eq!(xs.len(), chars + 1, "夹具自证：表长＝字符数 + 1");
    let steps = take_cluster_index_steps();
    assert!(steps > 0, "夹具自证：确实换算过字形起点");
    assert!(
        steps <= chars,
        "多字节行按字符结算：实得 {steps} 步／{chars} 字符（按字节回数会多 2～3 倍，从行首回数会是平方量级）"
    );
    assert!(
        xs.windows(2).all(|w| w[1] > w[0]),
        "逐字符递增：多字节混排不许有零宽格"
    );
}

/// 换算出来的字符序号必须**落在正确的字形上**（不是只看表长）：逐格拿同源前缀
/// 宽做 oracle 对拍。表长 + 严格递增在"整体错位一格"时照样成立，只有这条能抓。
#[test]
fn shaped_multibyte_columns_match_prefix_widths() {
    use crate::editor::metrics::{char_prefix_end, measure_text_width, shape_row_xs};
    let font = iced::Font::MONOSPACE;
    let text = "ab中文x".repeat(40);
    let chars = text.chars().count();
    let xs = shape_row_xs(font, 16.0, &text).expect("该有布局");
    assert_eq!(xs.len(), chars + 1, "夹具自证：表长＝字符数 + 1");
    for k in (1..=chars).step_by(5) {
        let end = char_prefix_end(&text, k);
        let expect = measure_text_width(font, 16.0, &text[..end]).expect("前缀该有宽度");
        assert!(
            (xs[k] - expect).abs() <= 0.51,
            "第 {k} 个字符左缘 {:.3} 与同源前缀宽 {:.3} 不符（差 {:.3}）",
            xs[k],
            expect,
            (xs[k] - expect).abs()
        );
    }
}

/// 单调游标的**退路**：簇序倒退（上游理论上不产出）时退回"从行首回数"的旧算式，
/// 与改前逐字等价。这条退路只能在单元级喂出来（生产路径给不出乱序），所以直接
/// 拿手算的字节位置钉。
#[test]
fn cluster_cursor_falls_back_when_a_start_goes_backwards() {
    use crate::editor::metrics::ClusterCursor;
    let text = "a中b文"; // 字节：a=0, 中=1..4, b=4, 文=5..8
    let mut c = ClusterCursor::new();
    assert_eq!(c.index_of(text, 0), 0);
    assert_eq!(c.index_of(text, 4), 2, "\"a中\" 两个字符");
    assert_eq!(c.index_of(text, 5), 3, "游标续数一格");
    assert_eq!(c.index_of(text, 5), 3, "同簇多字形（字节不变）不重数");
    assert_eq!(
        c.index_of(text, 1),
        1,
        "倒退：退回从行首回数，仍给正确序号（a=1 字符）"
    );
    assert_eq!(c.index_of(text, 8), 4, "退路之后游标重新对齐到行尾");
}
