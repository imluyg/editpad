use super::tests::*;
use super::*;

// ---------- P450：光标几何不再整行物化 ----------

/// 预热整行 memo 之后，`caret_rect_at` 与 `ensure_visible_horizontal` 都不许
/// 再取一次串（改前两处各 `line_text()` 一次 + 两遍 `chars().count()`）。
/// 长行夹具是必须的：短行上这点拷贝看不出来，而本仓主用例正是单行日志／长 CSV。
#[test]
fn caret_geometry_reuses_the_line_text_memo() {
    let mut c = core_with(&format!("{}\ntail", "x".repeat(4_000)));
    c.set_viewport_width(600.0);
    c.set_viewport_height(300.0);
    // 预热：同帧同行的第一个消费者取一次（正文绘制/行布局也走这条路径）
    let _ = c.line_text_ref(0);
    let _ = c.take_line_text_calls();
    c.poke_caret();
    c.ensure_visible_horizontal();
    let r = c.caret_rect_at(CursorPos {
        line: 0,
        col: 3_000,
    });
    assert!(
        r.x > 0.0,
        "夹具自证：光标该有正的水平位置（实得 {}）——位置为 0 时判据是空转的",
        r.x
    );
    assert_eq!(
        c.take_line_text_calls(),
        0,
        "预热之后光标几何仍取串：ensure_visible_horizontal／caret_rect_at 又绕开了 memo"
    );
}

// ---------- B10 多光标一期：附加光标集 ----------

#[test]
fn extra_cursor_toggle_add_remove_and_invariants() {
    let mut c = core_with("abcdef\nghijkl\nmnopqr");
    assert!(!c.has_multi());

    // 加两个附加光标（乱序注入 → 恒按文档位序升序）
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 1 }));
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 3 }));
    assert!(c.has_multi());
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 0, col: 3 }, CursorPos { line: 2, col: 1 },],
        "附加光标恒按文档位序升序"
    );
    assert_eq!(
        c.all_cursors(),
        vec![
            CursorPos { line: 0, col: 0 }, // 主光标缺省 (0,0) 并入全集
            CursorPos { line: 0, col: 3 },
            CursorPos { line: 2, col: 1 },
        ],
        "全集 = 主光标 + 附加（去重排序）"
    );

    // 再点同一位置 = 移除
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 3 }));
    assert_eq!(c.extra_cursors.len(), 1);

    // 点击主光标位 = no-op（集合无变化）
    let main = c.cursor;
    assert!(!c.toggle_extra_cursor(main));
    assert_eq!(c.extra_cursors.len(), 1);
}

#[test]
fn extra_cursor_guards_and_cap() {
    // 折行开态允许（软换行多光标）：加得到、关折行后仍保留
    let mut c = core_with("abc\ndef");
    c.set_word_wrap(true);
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 1 }));
    assert!(c.has_multi(), "折行开态应允许 Alt+点击加光标");
    c.set_word_wrap(false);
    assert!(c.has_multi(), "关折行不得丢掉已有附加光标");
    c.collapse_multi();

    // 列块态拒绝
    c.begin_block_select(CursorPos { line: 0, col: 0 });
    c.update_block_select(CursorPos { line: 1, col: 1 });
    assert!(!c.toggle_extra_cursor(CursorPos { line: 0, col: 1 }));
    c.clear_block();

    // 组字态拒绝
    c.ime_preedit("拼音".to_owned());
    assert!(!c.toggle_extra_cursor(CursorPos { line: 0, col: 1 }));
    c.ime_preedit(String::new());

    // 封顶：MAX_EXTRA_CURSORS 个之后拒新增（位置跨越多行构造）
    let lines = "x\n".repeat(MAX_EXTRA_CURSORS / 2 + 2);
    let mut big = core_with(&lines);
    for i in 0..=MAX_EXTRA_CURSORS / 2 + 1 {
        for j in 0..2 {
            if big.extra_cursors.len() >= MAX_EXTRA_CURSORS {
                break;
            }
            let pos = CursorPos { line: i, col: j };
            if pos == big.cursor {
                continue; // 主光标位 (0,0) 跳过
            }
            assert!(big.toggle_extra_cursor(pos), "未封顶前必须可加");
        }
    }
    assert_eq!(big.extra_cursors.len(), MAX_EXTRA_CURSORS);
    assert!(
        !big.toggle_extra_cursor(CursorPos {
            line: MAX_EXTRA_CURSORS / 2 + 2,
            col: 0
        }),
        "封顶后拒新增"
    );

    // 折叠：返回是否原本存在；空集再折叠返回 false
    assert!(big.collapse_multi());
    assert!(!big.has_multi());
    assert!(!big.collapse_multi());
}

#[test]
fn multi_motion_horizontal_crosses_lines_and_vertical_moves_all_cursors() {
    let mut c = core_with("abcdef\nxy\nlonger");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 0 })); // 行首（Left 越界）
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 3 }));

    // Right：主光标 1→2；行 2 光标 3→4；行 1 光标 0→1
    c.apply_motion(Motion::Right, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 1, col: 1 }, CursorPos { line: 2, col: 4 },]
    );

    // 行 1 光标步进到行尾再 Right = 跨到下一行行首（与单光标同口径），
    // 不再删掉该光标；主光标与行 2 光标继续各自步进。
    for _ in 0..2 {
        c.apply_motion(Motion::Right, false);
    }
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 2, col: 0 }, CursorPos { line: 2, col: 6 }],
        "行 1 行尾的 Right 跨到行 2 行首，不丢光标"
    );
    assert!(c.has_multi());

    // Left：主光标回退，行 2 光标回退
    c.apply_motion(Motion::Left, false);
    c.apply_motion(Motion::Left, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 }, "主光标同步回退");
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 1, col: 1 }, CursorPos { line: 2, col: 4 }],
        "两次 Left 各退回一格；跨过行的光标也按单光标语义跨回来"
    );

    // 竖向移动作用于全部光标：各按所在行下移，末行光标不动。
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 2 });
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 2, col: 1 }, CursorPos { line: 2, col: 4 }],
        "竖向移动不得收合多光标"
    );
    assert!(c.has_multi());
}

#[test]
fn multi_collapse_on_select_all_and_preserves_across_word_wrap() {
    // select_all（白名单外）折叠
    let mut c = core_with("ab\ncd");
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 1 }));
    c.select_all();
    assert!(!c.has_multi(), "SelectAll 折叠多光标");

    // 折行开启/关闭都保留多光标（软换行多光标）
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 1 }));
    c.set_word_wrap(true);
    assert!(c.has_multi(), "折行开启不得折叠多光标");
    assert_eq!(c.extra_cursors.len(), 1);
    c.set_word_wrap(false);
    assert!(c.has_multi(), "折行关闭不得折叠多光标");
    assert_eq!(c.extra_cursors.len(), 1);
    // 主光标位置仍在文档范围内
    assert!(c.cursor.line < c.doc.line_count());
}

#[test]
fn caret_rect_at_matches_relative_for_main_cursor() {
    let mut c = core_with("abcdef\nghijkl");
    c.set_viewport_height(400.0);
    c.set_viewport_width(800.0);
    c.cursor = CursorPos { line: 1, col: 3 };
    assert_eq!(
        c.caret_rect_at(c.cursor),
        c.caret_rect_relative(),
        "caret_rect_relative = caret_rect_at(主光标)"
    );
}

// ---------- B10 Phase 2：同步编辑（InsertText/Backspace/Delete） ----------

fn doc_text(c: &EditorCore) -> String {
    c.doc.slice_text(0, c.doc.text_len())
}

#[test]
fn multi_edit_inserts_at_all_cursors_single_snapshot() {
    let mut c = core_with("abc\nabc\nabc");
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 3 }));
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 3 }));
    let snapshots_before = c.undo_stack.len();

    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), Some(true));
    assert_eq!(doc_text(&c), "abcX\nabcX\nabcX", "三点同步插入");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 4 },
        "主光标落插入文本尾"
    );
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 1, col: 4 }, CursorPos { line: 2, col: 4 },],
        "附加光标各自落插入文本尾（位序不变量保持）"
    );
    assert_eq!(
        c.undo_stack.len(),
        snapshots_before + 1,
        "单快照：一次用户操作只入一帧"
    );

    // 一次撤销撤掉整步，且恢复完整多光标态（Snapshot 扩展字段）
    assert!(c.undo());
    assert_eq!(doc_text(&c), "abc\nabc\nabc");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 3 });
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 1, col: 3 }, CursorPos { line: 2, col: 3 },],
        "undo 恢复附加光标集"
    );
    assert!(c.redo());
    assert_eq!(doc_text(&c), "abcX\nabcX\nabcX", "redo 对称");
    assert_eq!(c.extra_cursors.len(), 2);
}

#[test]
fn multi_edit_selection_replace_backspace_delete_inline() {
    // 带选区插入 = 逐点替换选区（模拟 Ctrl+M 词选区后打字）
    let mut c = core_with("foo bar foo");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 3 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 0, col: 11 },
        anchor: Some(CursorPos { line: 0, col: 8 }),
    }];
    assert_eq!(c.multi_edit(MultiEditKind::Insert("XX")), Some(true));
    assert_eq!(doc_text(&c), "XX bar XX", "主/附光标选区同步替换");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 9 });
    assert!(
        c.extra_cursors.iter().all(|e| e.anchor.is_none()),
        "编辑后各光标选区清空"
    );

    // 行内退格：两光标各删前一字符（从后往前应用互不干扰）
    let mut c = core_with("abcdef\nghijkl");
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 3 }));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(doc_text(&c), "abdef\nghjkl");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 1, col: 2 });

    // 行内前向删除
    let mut c = core_with("abcdef\nghijkl");
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 0 }));
    assert_eq!(c.multi_edit(MultiEditKind::Delete), Some(true));
    assert_eq!(doc_text(&c), "bcdef\nhijkl");
}

#[test]
fn multi_edit_noop_variants_produce_no_snapshot() {
    // 主光标在文档原点退格 = no-op；其余光标照常参与
    let mut c = core_with("ab\ncd");
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    let snapshots_before = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(doc_text(&c), "ab\nc");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 }, "原点光标不动");
    assert_eq!(c.undo_stack.len(), snapshots_before + 1);

    // 空文本插入 = Some(false)，不产快照
    let mut c = core_with("ab\ncd");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 1 }));
    let snapshots_before = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("")), Some(false));
    assert_eq!(doc_text(&c), "ab\ncd");
    assert_eq!(c.undo_stack.len(), snapshots_before, "空文本 no-op 无快照");
}

#[test]
fn multi_edit_crossline_edits_apply_and_overlap_still_folds() {
    // 行首退格 = 合并上一行；主光标同时删掉前面的字符——两笔都生效
    let mut c = core_with("abcdef\nghijkl");
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 0 }));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(doc_text(&c), "abdefghijkl", "各删各的：主删 c，附加吞换行");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 5 });

    // 主光标行尾 Delete 吞换行，另一个光标在下一行行内删字符
    let mut c = core_with("abcdef\nghijkl");
    c.cursor = CursorPos { line: 0, col: 6 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    assert_eq!(c.multi_edit(MultiEditKind::Delete), Some(true));
    assert_eq!(doc_text(&c), "abcdefghjkl", "主吞换行，附加删 i");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 6 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 8 });

    // 跨行选区本身可以替换；但另一个光标落在它内部仍是冲突 → 整批回退
    let mut c = core_with("abcdef\nghijkl");
    c.anchor = Some(CursorPos { line: 0, col: 2 });
    c.cursor = CursorPos { line: 1, col: 2 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 0 }));
    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), None);
    assert!(!c.has_multi());

    // 无多光标 = None（调用方走普通路径的信号）
    let mut c = core_with("abc");
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), None);
    assert!(!c.has_multi());
}

#[test]
fn multi_edit_multi_line_insert_shifts_bookmarks_below() {
    // 粘贴（多行文本）走 InsertText 同步管线：跨行插入平移下方书签
    let mut c = core_with("aa\nbb\ncc\ndd");
    c.bookmarks.insert(3); // "dd" 行书签
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    assert_eq!(c.multi_edit(MultiEditKind::Insert("\n")), Some(true));
    assert_eq!(doc_text(&c), "aa\n\nbb\n\ncc\ndd", "两点各插一个换行");
    assert!(c.bookmarks.contains(&5), "dd 行书签随两次插入累计下移 3→5");
}

// ---------- B10 Phase 2：添加下一匹配（Ctrl+M） ----------

#[test]
fn add_next_match_word_cycle_skips_occupied() {
    let mut c = core_with("foo bar foo baz foo");
    c.cursor = CursorPos { line: 0, col: 0 }; // 光标在词 "foo" 上

    // 第 1 次：加 offset 8 的实例（词选区 anchor=8, cursor=11）
    assert_eq!(c.add_next_match(), Ok(true));
    assert_eq!(c.extra_cursors.len(), 1);
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 0, col: 8 })
    );
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 11 });

    // 第 2 次：offset 8 已被占用 → 跳过，加 offset 16
    assert_eq!(c.add_next_match(), Ok(true));
    assert_eq!(c.extra_cursors.len(), 2);
    assert_eq!(
        c.extra_cursors[1].anchor,
        Some(CursorPos { line: 0, col: 16 })
    );
    assert_eq!(c.extra_cursors[1].cursor, CursorPos { line: 0, col: 19 });

    // 第 3 次：无更多匹配 → Err，集合不动
    assert_eq!(
        c.add_next_match(),
        Err(EditErr::NoMoreMatch),
        "环形一圈无匹配 = Err"
    );
    assert_eq!(c.extra_cursors.len(), 2);
}

#[test]
fn add_next_match_selection_text_and_word_end() {
    // 有选区 = 以选区文本检索
    let mut c = core_with("ab cd ab cd");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 2 }; // 选区 "ab"
    assert_eq!(c.add_next_match(), Ok(true));
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 0, col: 6 })
    );
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 8 });

    // 光标在词尾（无选区）= 向左扩展取词；下一实例在后面
    let mut c = core_with("xx yy xx");
    c.cursor = CursorPos { line: 0, col: 2 }; // 词 "xx" 尾
    assert_eq!(c.add_next_match(), Ok(true));
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 0, col: 6 })
    );
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 8 });
}

#[test]
fn add_next_match_guards() {
    // 光标不在词上 → Err
    let mut c = core_with("foo , bar");
    c.cursor = CursorPos { line: 0, col: 5 }; // 空白处
    assert!(c
        .add_next_match()
        .is_err_and(|e| e == EditErr::CursorNotOnWord));

    // 折行开态允许（软换行多光标）
    let mut wrapped = core_with("foo foo");
    wrapped.set_word_wrap(true);
    assert_eq!(wrapped.add_next_match(), Ok(true));
    assert!(wrapped.has_multi(), "折行开态 Ctrl+M 应可加下一匹配");
    wrapped.set_word_wrap(false);
    assert!(wrapped.has_multi(), "关折行仍保留附加光标");

    let mut c = core_with("foo , bar");
    c.cursor = CursorPos { line: 0, col: 5 };

    // 列块态拒绝
    c.begin_block_select(CursorPos { line: 0, col: 0 });
    c.update_block_select(CursorPos { line: 0, col: 1 });
    assert_eq!(c.add_next_match(), Ok(false));
    c.clear_block();

    // 组字态拒绝
    c.ime_preedit("拼音".to_owned());
    assert_eq!(c.add_next_match(), Ok(false));
}

// ---------- B10 Phase 3：边界批 ----------

#[test]
fn multi_edit_boundary_extra_cursor_inside_main_selection_folds() {
    // 附加光标落在主选区内部 = 区间交叠 → 整批折叠回退
    let mut c = core_with("abcdef");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 1 }));
    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), None);
    assert!(!c.has_multi(), "交叠区间折叠回退");

    // 同起点一宽一零（附加光标恰在选区起点）：退化情形同样回退
    let mut c = core_with("abcdef");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 0 }));
    assert_eq!(c.multi_edit(MultiEditKind::Delete), None);
    assert!(!c.has_multi());
}

#[test]
fn multi_edit_boundary_doc_end_and_empty_document() {
    // 文末光标 Delete = no-op，其余光标照常
    let mut c = core_with("abc\ndefg");
    c.cursor = CursorPos { line: 1, col: 4 }; // 文档末尾
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 1 }));
    assert_eq!(c.multi_edit(MultiEditKind::Delete), Some(true));
    assert_eq!(doc_text(&c), "ac\ndefg");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 4 }, "文末光标不动");

    // 空文档：附加光标无处可加（主光标位拒），多光标不可达；
    // multi_edit 短路 None、add_next_match Err
    let mut c = core_with("");
    assert!(!c.toggle_extra_cursor(CursorPos { line: 0, col: 0 }));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), None);
    assert!(c.add_next_match().is_err());

    // 空文档插入（无多光标恒等）：单光标路径不受影响
    c.insert_str("hi");
    assert_eq!(doc_text(&c), "hi");
}

#[test]
fn multi_edit_boundary_single_line_document() {
    // 单行文档双光标：插入/退格/删除全行内语义
    let mut c = core_with("abcdef");
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 5 }));
    assert_eq!(c.multi_edit(MultiEditKind::Insert("-")), Some(true));
    assert_eq!(doc_text(&c), "ab-cde-f");
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(doc_text(&c), "abcdef", "两处 '-' 各删一个");
    assert_eq!(c.multi_edit(MultiEditKind::Delete), Some(true));
    assert_eq!(doc_text(&c), "abde", "两点各删一个（f 与 c）");
}

#[test]
fn multi_edit_boundary_crlf_normalization_and_inline_delete() {
    // CRLF 文档：插入 payload 按主导行尾归一；行内退格不吃行尾 \r
    let mut c = core_with("ab\r\ncd");
    assert_eq!(c.doc.line_ending(), LineEnding::CrLf);
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 1 }));
    assert_eq!(c.multi_edit(MultiEditKind::Insert("X\nY")), Some(true));
    assert_eq!(
        doc_text(&c),
        "aX\r\nYb\r\ncX\r\nYd",
        "payload 的 \\n 归一为 CRLF，两点同步插入"
    );
    // 光标落在插入文本尾（跨 CRLF 计量）：主光标 (1,1)、附加 (3,1)
    // ——payload "X\r\nY" 自身跨两行，附加点在 line2 中部插入后其尾
    // 落在新增的 line3
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 3, col: 1 });

    // 行内退格：删 'b'/'d'，不触碰行尾 \r\n
    let mut c = core_with("ab\r\ncd");
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(doc_text(&c), "a\r\nc", "行内删除不吞换行单元");
}

#[test]
fn multi_edit_boundary_phantom_last_line_backspace_merges() {
    // 尾随换行的幻影末行：主光标 (1,0) 退格吞掉 CRLF，另一光标同时删 a
    let mut c = core_with("ab\r\n");
    c.cursor = CursorPos { line: 1, col: 0 }; // 幻影行
    assert!(c.toggle_extra_cursor(CursorPos { line: 0, col: 1 }));
    assert_eq!(c.multi_edit(MultiEditKind::Backspace), Some(true));
    assert_eq!(doc_text(&c), "b", "CRLF 整体删除，另一处删 a");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 1 },
        "主光标落合并结果尾"
    );
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 0 });
}

#[test]
fn multi_edit_boundary_same_start_zero_width_inserts() {
    // 双零宽插入同点（同步编辑落点并位的退化态）：合法；主光标排在前，
    // 两笔依次应用后各自落在自己那份 payload 的末尾
    let mut c = core_with("ab");
    c.cursor = CursorPos { line: 0, col: 1 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 0, col: 1 },
        anchor: None,
    }];
    assert_eq!(c.multi_edit(MultiEditKind::Insert("XY")), Some(true));
    assert_eq!(doc_text(&c), "aXYXYb", "同点两次插入：主光标那份在上");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 3 },
        "主光标落上方那份 payload 尾"
    );
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 5 });
}

// ---------- B10 Phase 3：随机对拍（多光标同步编辑 vs 字符模型 oracle） ----------

/// 字符向量 + 光标偏移的独立模型（不经 multi_edit 任何代码路径）：
/// 同一操作序列在模型上按「偏移降序逐点 splice」重放，逐步与 core
/// 逐字节对拍，收尾撤销到底回初始 + 重放终态一致（P86/P138 骨架）。
#[test]
fn random_multi_cursor_sync_edit_matches_char_model_oracle() {
    struct XorShift64(u64);
    impl XorShift64 {
        fn below(&mut self, n: usize) -> usize {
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
    const CHARS: &[char] = &['a', 'b', 'c', 'd', 'e', ' '];
    // ropey 行界口径切行（本地副本：LF 文档，不含 \r 分支）
    fn lf_line_bodies(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        for ch in s.chars() {
            if ch == '\n' {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.push(ch);
            }
        }
        out.push(cur);
        out
    }
    // 模型偏移 → (行, 列)：行 = 前置 '\n' 数，列 = 行内偏移
    let to_pos = |text: &[char], off: usize| -> CursorPos {
        let line = text[..off].iter().filter(|&&c| c == '\n').count();
        let line_start = text[..off]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |p| p + 1);
        CursorPos {
            line,
            col: off - line_start,
        }
    };
    for seed in [7u64, 0xB10_C0DE, 0x5EED_9999] {
        let mut rng = XorShift64(seed);
        // LF 纯净文档（P86 先例）：3~8 行，每行 0~10 个字母/空格
        let rows = rng.below(6) + 3;
        let mut init = String::new();
        for r in 0..rows {
            for _ in 0..rng.below(11) {
                init.push(CHARS[rng.below(CHARS.len())]);
            }
            if r + 1 < rows {
                init.push('\n');
            }
        }
        let initial = init.clone();
        let mut c = core_with(&init);
        let mut text: Vec<char> = init.chars().collect();

        // 放置主光标 + 2~3 附加：各占一行、列 ∈ [1, 行长]（退格合法），
        // 位置两两不同。行数不足可用（全空行）时放满即止。
        let usable: Vec<usize> = lf_line_bodies(&init)
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.is_empty())
            .map(|(i, _)| i)
            .collect();
        assert!(usable.len() >= 2, "种子 {seed} 初始文档应有可用行");
        let bodies = lf_line_bodies(&init);
        let mut placed: Vec<(usize, usize)> = Vec::new();
        let main_line = usable[rng.below(usable.len())];
        let main_col = rng.below(bodies[main_line].len()) + 1;
        placed.push((main_line, main_col));
        c.cursor = CursorPos {
            line: main_line,
            col: main_col,
        };
        for _ in 0..2 + rng.below(2) {
            let line = usable[rng.below(usable.len())];
            let col = rng.below(bodies[line].len()) + 1;
            if placed.contains(&(line, col)) {
                continue;
            }
            if c.toggle_extra_cursor(CursorPos { line, col }) {
                placed.push((line, col));
            }
        }
        let mut init_extras: Vec<(usize, usize)> = placed[1..].to_vec();
        init_extras.sort_unstable(); // 附加集恒按 (line,col) 位序
        let init_main = placed[0];
        // 模型光标偏移（主在首位）；初始全序与 (line,col) 序一致
        let line_starts: Vec<usize> = {
            let mut v = vec![0usize];
            for (i, ch) in text.iter().enumerate() {
                if *ch == '\n' {
                    v.push(i + 1);
                }
            }
            v
        };
        let off_of = |p: (usize, usize)| line_starts[p.0] + p.1;
        let mut cursors: Vec<usize> = placed.iter().map(|p| off_of(*p)).collect();
        cursors.sort_unstable(); // 降序应用用；主光标身份由 init_cursors 对齐

        let steps = 120;
        for step in 0..steps {
            // 操作选择（门控不满足时退化为插入）：
            // - 退格要求全体光标列 ≥ 1（模型：前驱字符非 '\n' 且非文档头）
            // - 删除要求全体光标处有非换行字符（模型：off < len 且非 '\n'）
            // - 两者都要求无相邻光标：相邻双退格/双删除会并位（core 侧
            //   附加光标去重、模型两侧数量失配），属构造外退化，门控避开
            let occupied: std::collections::HashSet<usize> = cursors.iter().copied().collect();
            let non_adjacent = !cursors.iter().any(|&o| occupied.contains(&(o - 1)));
            let back_ok = non_adjacent && cursors.iter().all(|&o| o > 0 && text[o - 1] != '\n');
            let del_ok = non_adjacent && cursors.iter().all(|&o| o < text.len() && text[o] != '\n');
            let pick = rng.below(100);
            let mut payload = String::new();
            payload.push(CHARS[rng.below(CHARS.len())]);
            if rng.below(5) == 0 {
                payload.push('\n'); // 偶发跨行插入（书签不存在，专注行结构）
            }
            let (is_ins, is_back) = if pick < 50 || (!back_ok && !del_ok) {
                (true, false)
            } else if pick < 75 && back_ok {
                (false, true)
            } else if del_ok {
                (false, false)
            } else {
                (false, true)
            };

            // core 执行（multi_edit 按值收 kind，此处为最后一次使用）
            let kind = if is_ins {
                MultiEditKind::Insert(payload.as_str())
            } else if is_back {
                MultiEditKind::Backspace
            } else {
                MultiEditKind::Delete
            };
            let r = c.multi_edit(kind);
            assert!(
                matches!(r, Some(true)),
                "seed={seed} step={step} 应为实编辑"
            );

            // oracle 重放：偏移降序逐点 splice。门控已保证全体行内合法；
            // payload 归一在 LF 文档为恒等
            let pchars: Vec<char> = if is_ins {
                payload.chars().collect()
            } else {
                Vec::new()
            };
            let mut ops: Vec<usize> = cursors.clone();
            ops.sort_unstable_by_key(|o| std::cmp::Reverse(*o));
            for &o in &ops {
                if is_ins {
                    text.splice(o..o, pchars.iter().copied());
                } else if is_back {
                    text.remove(o - 1);
                } else {
                    text.remove(o);
                }
            }
            // 光标落点：自身调整（插入落 payload 尾 / 退格左移一）+
            // 更小偏移操作的净变化平移（同 kind ⇒ delta 一致：
            // 插入 +len，退格/删除各 -1——删除平移的是删除点之后的
            // 偏移，含自身不变、他点 -1，与 core 落点修正同式）
            let own: isize = if is_ins {
                pchars.len() as isize
            } else if is_back {
                -1
            } else {
                0
            };
            let delta: isize = if is_ins { pchars.len() as isize } else { -1 };
            let old: Vec<usize> = cursors.clone();
            for (i, o) in cursors.iter_mut().enumerate() {
                let shift: isize = old.iter().filter(|&&o2| o2 < old[i]).count() as isize * delta;
                *o = (*o as isize + own + shift) as usize;
            }

            // 逐步对拍：文档逐字节 + 光标全集中（主 + 附加，按位序）
            let core_text = c.doc.to_text();
            let oracle_text: String = text.iter().collect();
            assert_eq!(core_text, oracle_text, "seed={seed} step={step} 文本发散");
            let mut core_pos: Vec<CursorPos> = c
                .extra_cursors
                .iter()
                .map(|e| e.cursor)
                .chain(std::iter::once(c.cursor))
                .collect();
            core_pos.sort_by_key(|p| (p.line, p.col));
            let mut oracle_pos: Vec<CursorPos> =
                cursors.iter().map(|o| to_pos(&text, *o)).collect();
            oracle_pos.sort_by_key(|p| (p.line, p.col));
            assert_eq!(core_pos, oracle_pos, "seed={seed} step={step} 光标发散");
        }

        // 撤销到底回初始（含完整多光标态），重放回终态。
        // ⚠️ P328 起「步数 == 快照数」这条**代理**不再成立：连续单字符输入会并成一组，
        // 栈深从"步数"变成"组数"。正解不是把 `for _ in 0..steps` 的门槛改成 0，
        // 而是改断被代理的那件**事实**——一路撤到底恰好落在初始文档与初始光标集、
        // 一路重放到底恰好落在终态，且两条步数相等（＝快照链闭合，一步不多一步不少）。
        let final_text = c.doc.to_text();
        let final_main = c.cursor;
        let final_extra = c.extra_cursors.clone();
        let mut undo_steps = 0usize;
        while c.undo() {
            undo_steps += 1;
            assert!(
                undo_steps <= steps,
                "seed={seed} 撤销步数越过步数上界（成组只该让栈变浅，不该变深）"
            );
        }
        assert!(undo_steps >= 1, "seed={seed} 连一组都没撤动");
        assert_eq!(c.doc.to_text(), initial, "seed={seed} 撤销到底未回初始");
        assert_eq!(
            c.extra_cursors
                .iter()
                .map(|e| (e.cursor.line, e.cursor.col))
                .collect::<Vec<_>>(),
            init_extras.clone(),
            "seed={seed} 撤销到底附加光标未回初始"
        );
        assert_eq!(
            (c.cursor.line, c.cursor.col),
            init_main,
            "seed={seed} 撤销到底主光标未回初始"
        );
        let mut redo_steps = 0usize;
        while c.redo() {
            redo_steps += 1;
            assert!(redo_steps <= steps, "seed={seed} 重放步数越过步数上界");
        }
        assert_eq!(
            redo_steps, undo_steps,
            "seed={seed} 重放与撤销步数不等 ⇒ 快照链不闭合"
        );
        assert_eq!(c.doc.to_text(), final_text, "seed={seed} 重放终态发散");
        assert_eq!(c.cursor, final_main, "seed={seed} 重放主光标终态发散");
        assert_eq!(
            c.extra_cursors, final_extra,
            "seed={seed} 重放附加光标终态发散"
        );
    }
}

// ---------- P145：add_next_match 字符/字节单位统一（CJK 回归批） ----------

#[test]
fn add_next_match_multibyte_reports_no_more_match_without_panic() {
    // scan_from（字符偏移）曾直接当 String 字节下标——多字节字符之后
    // 起扫，切点落进续字节或命中坐标越过 ropey 字符口径，双双 panic。
    let mut c = core_with("日本語 x");
    c.cursor = CursorPos { line: 0, col: 5 }; // 词 "x" 上
    assert_eq!(c.add_next_match(), Err(EditErr::NoMoreMatch));
    assert!(c.extra_cursors.is_empty());
}

#[test]
fn add_next_match_multibyte_locates_by_char_offsets() {
    // 跨 CJK 的实例定位必须按字符口径落在正确位置（旧实现按字节混算
    // 会把光标钉进多字节字符中间）。
    let mut c = core_with("中文 foo 日文 foo");
    c.cursor = CursorPos { line: 0, col: 5 }; // 首 "foo" 词尾
    assert_eq!(c.add_next_match(), Ok(true));
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 0, col: 10 })
    );
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 13 });
}

#[test]
fn add_next_match_multibyte_wrap_scan_stays_in_bounds() {
    // 回绕扫描：起点在文档尾（跨 CJK）时同样先换算字节再切，
    // 命中换回字符口径；旧实现曾以越界字符偏移喂 char_to_line panic。
    let mut c = core_with("foo 中文 foo");
    c.cursor = CursorPos { line: 0, col: 10 }; // 第二个 "foo" 词尾
    assert_eq!(c.add_next_match(), Ok(true));
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 0, col: 0 })
    );
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 3 });
}

// ---------- B10 二期：多光标成组打字（P328） ----------

/// 两条光标（主 + 附加）在各自行末连续打三个字符。
#[test]
fn multi_typing_groups_consecutive_single_chars_into_one_undo() {
    let mut c = core_with("alpha\nbeta");
    c.cursor = CursorPos { line: 0, col: 5 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 4 },
        anchor: None,
    }];
    let base = c.undo_stack.len();
    for ch in ["x", "y", "z"] {
        assert_eq!(c.multi_edit(MultiEditKind::Insert(ch)), Some(true));
    }
    assert_eq!(c.doc.to_text(), "alphaxyz\nbetaxyz", "逐点同步落字");
    assert_eq!(
        c.undo_stack.len(),
        base + 1,
        "三连击只该开一个撤销组（改前是每击一组＝打一个字要按 N 次 Ctrl+Z 才回得来）"
    );
    assert!(c.undo());
    assert_eq!(c.undo_stack.len(), base, "一步退回输入前");
    assert_eq!(c.doc.to_text(), "alpha\nbeta", "整组一次撤销全收回");
    assert!(!c.undo(), "组内只有一份快照，再撤就该越过这次输入");
    assert!(c.redo());
    assert_eq!(c.doc.to_text(), "alphaxyz\nbetaxyz", "重做整体恢复该组");
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 1, col: 7 }],
        "重做后附加光标回到组尾（P326 那条不变量的成组版）"
    );
}

#[test]
fn multi_typing_group_opens_new_group_when_a_point_carries_a_selection() {
    // 与单光标同口径：消费选区的那一击永不并入上一组。
    let mut c = core_with("ab\ncd");
    c.cursor = CursorPos { line: 0, col: 2 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 2 },
        anchor: None,
    }];
    let base = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("x")), Some(true));
    let after_x = c.doc.to_text();
    // 给附加光标挂上选区（Ctrl+M 之后的形态）：下一击要吃掉它 ⇒ 开新组
    c.extra_cursors[0].anchor = Some(CursorPos { line: 1, col: 1 });
    assert_eq!(c.multi_edit(MultiEditKind::Insert("y")), Some(true));
    assert_eq!(
        c.undo_stack.len(),
        base + 2,
        "有点在吃选区 ⇒ 不许并进上一组，否则撤销会把没被选区参与的落字一起吞掉"
    );
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), after_x, "一步只撤掉带选区那一击");
}

#[test]
fn multi_typing_group_breaks_on_multi_char_and_newline_payload() {
    // 多字符（粘贴／IME 上屏）开新组，且**其后**的单字符也开新组
    let mut c = core_with("a\nb");
    c.cursor = CursorPos { line: 0, col: 1 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 1 },
        anchor: None,
    }];
    let base = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("x")), Some(true));
    assert_eq!(c.multi_edit(MultiEditKind::Insert("yz")), Some(true));
    assert_eq!(c.multi_edit(MultiEditKind::Insert("w")), Some(true));
    assert_eq!(
        c.undo_stack.len(),
        base + 3,
        "粘贴自成一组，其后单字符另开一组（与单光标 insert_str 的粘贴格同形）"
    );

    // 换行：归一后即使只有一个字符也不并入组
    let mut nl = core_with("a\nb");
    nl.cursor = CursorPos { line: 0, col: 1 };
    nl.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 1 },
        anchor: None,
    }];
    let nl_base = nl.undo_stack.len();
    assert_eq!(nl.multi_edit(MultiEditKind::Insert("x")), Some(true));
    assert_eq!(nl.multi_edit(MultiEditKind::Insert("\n")), Some(true));
    assert_eq!(
        nl.undo_stack.len(),
        nl_base + 2,
        "回车开新组（多光标下每行各断一处，与单光标一样不该并进上一组）"
    );
    assert_eq!(
        nl.doc.to_text(),
        "ax\n\nbx\n",
        "夹具自证：两处都真落了字（各自行末断出一行）"
    );
}

#[test]
fn multi_typing_group_breaks_on_motion_set_change_and_undo() {
    // ①行内 Right 存活集合但打断组（`apply_motion` 两条 Left/Right 分支都调
    //    break_typing ⇒ 共用同一个汇点，这就是"两份组状态一处清"的收益）
    let mut c = core_with("ab\ncd");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 0 },
        anchor: None,
    }];
    let base = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("x")), Some(true));
    c.apply_motion(Motion::Right, false);
    assert!(
        c.has_multi(),
        "夹具自证：行内 Right 集合存活（白名单口径），且两条光标都还在行内"
    );
    assert_eq!(c.multi_edit(MultiEditKind::Insert("y")), Some(true));
    assert_eq!(
        c.undo_stack.len(),
        base + 2,
        "移动过光标 ⇒ 移动后的输入独立成组"
    );

    // ②改过集合（Alt+点击）⇒ 打断
    let mut t = core_with("a\nb\nc");
    t.cursor = CursorPos { line: 0, col: 1 };
    assert_eq!(
        t.multi_edit(MultiEditKind::Insert("x")),
        None,
        "单光标不合成组"
    );
    t.toggle_extra_cursor(CursorPos { line: 1, col: 1 });
    let t_base = t.undo_stack.len();
    assert_eq!(t.multi_edit(MultiEditKind::Insert("y")), Some(true));
    t.toggle_extra_cursor(CursorPos { line: 2, col: 1 }); // 新增一条附加光标
    assert_eq!(t.multi_edit(MultiEditKind::Insert("z")), Some(true));
    assert_eq!(
        t.undo_stack.len(),
        t_base + 2,
        "集合被 Alt+点击改过 ⇒ 下一击开新组（旧组尾已不属于当前集合）"
    );

    // ③撤销打断旧组、新组照旧成（与单光标 undo_tests 里最后一格同形）
    let mut u = core_with("a\nb");
    u.cursor = CursorPos { line: 0, col: 1 };
    u.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 1 },
        anchor: None,
    }];
    let u_base = u.undo_stack.len();
    assert_eq!(u.multi_edit(MultiEditKind::Insert("x")), Some(true));
    assert_eq!(u.multi_edit(MultiEditKind::Insert("y")), Some(true));
    assert_eq!(u.undo_stack.len(), u_base + 1, "xy 并作一组");
    assert!(u.undo());
    assert_eq!(u.doc.to_text(), "a\nb", "一步收回整组");
    assert_eq!(u.multi_edit(MultiEditKind::Insert("z")), Some(true));
    assert_eq!(u.multi_edit(MultiEditKind::Insert("w")), Some(true));
    assert_eq!(
        u.undo_stack.len(),
        u_base + 1,
        "撤销后重新打字另成一组（旧组尾随 break_typing 作废，不会跟新击混在一起）"
    );
    assert_eq!(u.doc.to_text(), "azw\nbzw");
}

/// 动过光标、但两点偏移**重新对齐**回原处的那一格，专门看守 `break_typing` 这个
/// 共用汇点本身。上一条测试里集合变大/移动都会让逐点偏移对不上，于是"逐点对齐"
/// 与"汇点清组尾"两道机制互相顶班（探针把汇点整条摘掉时全量 775 条一条不红＝
/// 双保险喂出的假绿，本仓 R-5 那条教训的形状）。这一格不一样：Right 再 Left 把
/// 两点挪回插入后的原位，只靠偏移比对会误并成一组，拦住它的只有汇点。
/// 单光标同形（`typing_run` 由 `apply_motion` 清，而不是靠 `at == run_end` 兜住）。
#[test]
fn multi_typing_group_broken_by_motion_even_when_offsets_realign() {
    let mut c = core_with("ab\ncd");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 0 },
        anchor: None,
    }];
    let base = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("x")), Some(true));
    c.apply_motion(Motion::Right, false);
    c.apply_motion(Motion::Left, false);
    // 夹具自证：两点确实回到插入后的落点（下面那格考的就只剩"汇点清没清"）
    assert_eq!(
        [c.cursor, c.extra_cursors[0].cursor],
        [CursorPos { line: 0, col: 1 }, CursorPos { line: 1, col: 1 }],
        "夹具自证：Right→Left 之后两点回到组尾原位，逐点偏移会重新对上"
    );
    assert_eq!(c.multi_edit(MultiEditKind::Insert("y")), Some(true));
    assert_eq!(
        c.undo_stack.len(),
        base + 2,
        "动过光标就不许并组——即便偏移重新对齐（这一格看守的是 break_typing 汇点）"
    );
    assert_eq!(c.doc.to_text(), "xyab\nxycd", "夹具自证：两击都落了字");
}

#[test]
fn multi_typing_group_survives_scrolling() {
    // 滚动不打断组（与单光标那条 `typing_run_survives_scrolling_…` 同形）
    let mut c = core_with("a\nb");
    c.cursor = CursorPos { line: 0, col: 1 };
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 1 },
        anchor: None,
    }];
    let base = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("x")), Some(true));
    c.scroll_by_lines(2.0);
    assert_eq!(c.multi_edit(MultiEditKind::Insert("y")), Some(true));
    assert_eq!(c.undo_stack.len(), base + 1, "滚动不改集合，组必须继续");
    assert_eq!(c.doc.to_text(), "axy\nbxy", "夹具自证：两击都逐点落了字");
}

#[test]
fn collapse_keeps_the_single_caret_group_alive() {
    // P328 的"改动面不扩大"验收：折叠**不许**清单光标那份组尾。可达路径就在
    // multi_edit 的回退分支里——跨行选区 ⇒ 折叠集合 ⇒ 交回单光标 `insert_str`，
    // 紧接着这一次打字必须还并得进它原来那一组（若折叠顺手 break_typing，
    // 下面第三步就会多压一份快照）。
    let mut c = core_with("ab\ncd");
    c.cursor = CursorPos { line: 0, col: 2 };
    c.insert_str("x"); // 单光标成组中：组尾 = 3
    let base = c.undo_stack.len();
    assert_eq!(c.typing_run, Some(3), "夹具自证：单光标组已立起来");
    // 附加光标带一条**跨行**选区（多光标一期不做跨行 ⇒ 这一击必然走回退）
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 1, col: 2 },
        anchor: Some(CursorPos { line: 0, col: 1 }),
    }];
    assert_eq!(
        c.multi_edit(MultiEditKind::Insert("y")),
        None,
        "跨行选区 ⇒ 回退：返回 None 交给单光标路径"
    );
    assert!(!c.has_multi(), "回退确实折叠了集合");
    assert_eq!(c.doc.to_text(), "abx\ncd", "回退不动文档");
    assert_eq!(
        c.typing_run,
        Some(3),
        "折叠不得清单光标那份组尾（清了就是改行为）"
    );
    c.insert_str("y"); // 回退后的这一次打字：仍并入同一组
    assert_eq!(c.undo_stack.len(), base, "并入原组 ⇒ 不多压快照");
    assert_eq!(c.doc.to_text(), "abxy\ncd");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "ab\ncd", "整组两步输入一步退净");
}

// ---------- B10 二期首批：选区按行拆分（拆行多选） ----------

#[test]
fn split_selection_by_lines_lands_one_cursor_per_touched_line() {
    // 四行三种长度（含一行空行）；主光标在区间内 ⇒ 它自己那行不进附加集
    let mut c = core_with("alpha\nbeta\n\ngamma");
    c.cursor = CursorPos { line: 0, col: 1 };
    c.anchor = Some(CursorPos { line: 3, col: 2 });
    let undo_before = c.undo_stack.len();
    assert_eq!(c.split_selection_by_lines(), Ok(true));
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 5 },
        "主光标留在自己那行、落到正文末尾（ensure_visible 只锚主光标）"
    );
    assert_eq!(
        c.anchor, None,
        "跨行主选区必须落掉：留着它，下一次插入会撞 multi_edit 的跨行回退"
    );
    assert_eq!(
        c.extra_cursors
            .iter()
            .map(|e| (e.cursor, e.anchor))
            .collect::<Vec<_>>(),
        vec![
            (CursorPos { line: 1, col: 4 }, None),
            (CursorPos { line: 2, col: 0 }, None),
            (CursorPos { line: 3, col: 5 }, None),
        ],
        "每行一条光标：空行落 col 0，行长取正文长度不含行尾"
    );
    assert_eq!(c.doc.to_text(), "alpha\nbeta\n\ngamma", "拆行不改正文");
    assert_eq!(c.undo_stack.len(), undo_before, "纯光标态操作不产快照");
    assert!(
        !c.extra_cursors.iter().any(|e| e.cursor == c.cursor),
        "附加集不得含主光标位（去重只在附加集内部做，压位会双插）"
    );
}

#[test]
fn split_then_type_once_per_line_appends_exactly_once() {
    // 主光标落在区间中间 ⇒ 每行恰好一个 "X"。这条断的是**结果文本**：
    // sort_dedup_cursors 从不把附加光标与主光标对比，multi_edit 的干扰判定
    // 又放行"同起点两个零宽插入"，一旦把主行也塞进附加集就是同一行插两份，
    // 而 all_cursors() 的 dedup 让屏幕上完全看不出来。
    let mut c = core_with("alpha\nbeta\n\ngamma");
    c.cursor = CursorPos { line: 1, col: 2 };
    c.anchor = Some(CursorPos { line: 3, col: 2 });
    assert_eq!(c.split_selection_by_lines(), Ok(true));
    assert_eq!(
        c.cursor,
        CursorPos { line: 1, col: 4 },
        "主行仍是主光标那一行"
    );
    assert_eq!(
        c.multi_edit(MultiEditKind::Insert("X")),
        Some(true),
        "拆出来的集合要走同步编辑管线"
    );
    assert_eq!(
        c.doc.to_text(),
        "alpha\nbetaX\nX\ngammaX",
        "选区内三行各加一个 X（主行不得出现两个；第 0 行在选区外，一字不动）"
    );
}

#[test]
fn split_without_a_range_is_an_error_or_no_change() {
    let mut c = core_with("aaa\nbbb\nccc");
    // 无选区 ⇒ Err（静默不应会被当成"这条命令坏了"）
    assert!(matches!(
        c.split_selection_by_lines(),
        Err(EditErr::NoSelection)
    ));
    assert!(!c.has_multi());

    c.cursor = CursorPos { line: 1, col: 1 };
    // 零宽"选区"（锚点与光标同位）＝屏幕上没有选区 ⇒ 与上面那一格**同一个答复**
    // （P461）。旧期望 `Ok(false)` 钉的正是那条不一致：同一落点、锚点收着与挂着
    // 给出两种答案，用户看不出差别在哪，只会觉得这条命令"有时不吭声、有时报没选区"。
    c.anchor = Some(CursorPos { line: 1, col: 1 });
    assert!(
        matches!(c.split_selection_by_lines(), Err(EditErr::NoSelection)),
        "零宽锚点必须与「无选区」同判"
    );
    assert_eq!(
        c.anchor,
        Some(CursorPos { line: 1, col: 1 }),
        "被拒的尝试不许吃掉选区"
    );

    // 只触及一行 ⇒ 什么都不改（这条命令唯一的承诺是"产生多个光标"，
    // 单行产生不出第二个，把用户选区吃掉是净损失）
    c.anchor = Some(CursorPos { line: 1, col: 0 });
    assert_eq!(c.split_selection_by_lines(), Ok(false));
    assert!(!c.has_multi(), "单行拆不出第二个光标");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 }, "主光标没被挪走");
    assert_eq!(c.anchor, Some(CursorPos { line: 1, col: 0 }));
}

// ---------- 多光标完整键盘导航与逐光标目标列 ----------

#[test]
fn vertical_motion_keeps_the_goal_column_across_a_short_line() {
    let mut c = core_with("abcdef\nx\nabcdef");
    c.cursor = CursorPos { line: 0, col: 4 };
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 }, "短行先夹紧");
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 2, col: 4 }, "回长行恢复原列");
    c.apply_motion(Motion::Up, false);
    c.apply_motion(Motion::Up, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 4 }, "往返都保持目标列");

    // 横向移动清除目标列：随后从新列开始一段新的竖向序列。
    c.apply_motion(Motion::Left, false);
    c.apply_motion(Motion::Down, false);
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 2, col: 3 });
}

#[test]
fn vertical_goal_uses_pixel_columns_across_cjk_and_tabs() {
    let mut c = core_with("a中b\nxxxxx\n中ab");
    c.cursor = CursorPos { line: 0, col: 2 }; // 像素列 = 1 + 2 = 3
    c.apply_motion(Motion::Down, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 1, col: 3 },
        "显示列 3 落在 xxxxx 的第 3 列"
    );
    c.apply_motion(Motion::Down, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 2, col: 2 },
        "中ab 的显示列 3 是字符列 2"
    );
    c.apply_motion(Motion::Up, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 3 });
    c.apply_motion(Motion::Up, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });

    let mut t = core_with("\tab\nxxxxxxxx");
    t.cursor = CursorPos { line: 0, col: 1 }; // 行首 Tab 之后的显示列
    let tab_col = char_cols_with_width('\t', 0, t.tab_width) as usize;
    t.apply_motion(Motion::Down, false);
    assert_eq!(
        t.cursor,
        CursorPos {
            line: 1,
            col: tab_col
        }
    );
    t.apply_motion(Motion::Up, false);
    assert_eq!(t.cursor, CursorPos { line: 0, col: 1 });
}

#[test]
fn undo_and_redo_clear_all_cursor_goal_columns() {
    let mut c = core_with("");
    c.insert_str("abcdef\nx\nabcdef");
    c.cursor = CursorPos { line: 0, col: 4 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 4 }));
    c.apply_motion(Motion::Down, false);
    assert!(c.goal_px.is_some(), "竖向移动已建立主光标目标列");
    assert!(c.undo());
    assert_eq!(c.goal_px, None, "成功撤销后主光标目标列为空");
    assert!(c.extra_goals.is_empty(), "成功撤销后附加目标列为空");
    assert!(c.redo());
    assert_eq!(c.goal_px, None, "成功重做后主光标目标列为空");
    assert!(c.extra_goals.is_empty(), "成功重做后附加目标列为空");
}

#[test]
fn multi_cursor_vertical_moves_each_cursor_and_keeps_independent_goals() {
    let mut c = core_with("abcdef\nx\nabcdef\ny\nabcdef");
    c.cursor = CursorPos { line: 0, col: 4 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 5 }));
    assert!(c.toggle_extra_cursor(CursorPos { line: 4, col: 2 }));
    let snapshots = c.undo_stack.len();
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 });
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 3, col: 1 }, CursorPos { line: 4, col: 2 }],
        "附加光标各自下移；已在末行的光圈原地保留"
    );
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 2, col: 4 });
    assert_eq!(
        c.extra_cursors.iter().map(|e| e.cursor).collect::<Vec<_>>(),
        vec![CursorPos { line: 4, col: 2 }, CursorPos { line: 4, col: 5 }],
        "主光标回目标列 4，5 列的光标跨短行回到 5，2 列的光标保持在末行原位"
    );
    assert!(c.has_multi());
    assert_eq!(c.undo_stack.len(), snapshots, "导航不产生快照");
}

#[test]
fn multi_cursor_shift_vertical_extends_each_selection_then_edits_once() {
    let mut c = core_with("abcd\nefgh\nijkl\nmnop");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 2 }));
    let snapshots = c.undo_stack.len();
    c.apply_motion(Motion::Down, true);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 });
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 1 }));
    assert_eq!(c.extra_cursors.len(), 1);
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 3, col: 2 });
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 2, col: 2 })
    );
    assert!(c.has_multi(), "Shift 扩展不得收合多光标");
    assert_eq!(c.undo_stack.len(), snapshots, "扩展选区不产生快照");

    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), Some(true));
    assert_eq!(c.doc.to_text(), "aXfgh\nijXop");
    assert!(c.undo(), "一次替换可撤销");
    assert_eq!(c.doc.to_text(), "abcd\nefgh\nijkl\nmnop");
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 1 }));
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 });
    assert_eq!(
        c.extra_cursors
            .iter()
            .map(|e| (e.anchor, e.cursor))
            .collect::<Vec<_>>(),
        vec![(
            Some(CursorPos { line: 2, col: 2 }),
            CursorPos { line: 3, col: 2 }
        )],
        "撤销同时还原各光标的跨行选区"
    );
}

#[test]
fn multi_cursor_merge_on_same_landing_prefers_the_longer_selection() {
    let mut c = core_with("abc\nabc\nabc");
    c.cursor = CursorPos { line: 2, col: 2 };
    c.anchor = Some(CursorPos { line: 2, col: 0 });
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    c.apply_motion(Motion::Down, true);
    assert_eq!(c.cursor, CursorPos { line: 2, col: 2 });
    assert_eq!(
        c.anchor,
        Some(CursorPos { line: 1, col: 2 }),
        "同一落点保留跨度更长的选区，主光标身份不变"
    );
    assert!(!c.has_multi(), "同一落点合并为一个光标");
}

#[test]
fn multi_cursor_word_home_end_and_page_motions_move_every_cursor() {
    let mut c = core_with("foo bar\nbaz qux\nabcdef\nghijkl");
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 0 }));
    c.apply_motion(Motion::WordRight, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 3 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 1, col: 3 });
    c.apply_motion(Motion::End, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 7 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 1, col: 7 });
    c.apply_motion(Motion::Home, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 1, col: 0 });

    // PageDown 同样逐光标生效：视口 3 行，两个不同行的光标各下移 3 行。
    let doc = (0..40)
        .map(|i| format!("line{i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut c = core_with(&doc);
    c.set_viewport_height(c.line_height() * 3.0);
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 10, col: 3 }));
    c.apply_motion(Motion::PageDown, false);
    assert_eq!(c.cursor.line, 3);
    assert_eq!(c.extra_cursors[0].cursor.line, 13);
    assert!(c.has_multi());

    let mut c = core_with("ab\ncd");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    c.apply_motion(Motion::DocEnd, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 2 });
    assert!(!c.has_multi(), "文档首尾会让全部光标汇合");
}

#[test]
fn multi_cursor_non_vertical_action_clears_every_goal_column() {
    // 主光标与附加光标都先走一段竖向序列建立目标列，再横向移动清除；
    // 若只清主光标，主光标下一次 Down 会仍按旧目标列落到第 2 行第 4 列。
    let mut c = core_with("abcdef\nx\nabcdef");
    c.cursor = CursorPos { line: 0, col: 4 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 4 }));
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 });
    c.apply_motion(Motion::Left, false);
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 2, col: 0 }, "旧目标列已清");
    assert!(c.has_multi());
}

#[test]
fn multi_cursor_boundary_motion_collapses_selection_without_closing_set() {
    let mut c = core_with("abc\ndef");
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 1 }));
    c.anchor = Some(CursorPos { line: 0, col: 1 });
    c.apply_motion(Motion::Up, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 }, "首行不再上移");
    assert_eq!(c.anchor, None, "非扩展移动先塌掉选区");
    assert!(c.has_multi(), "边界不动的附加光标不应被删掉");
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 0, col: 1 });
}

#[test]
fn split_works_in_wrap_and_is_refused_in_block_and_preedit() {
    // 三种互斥态各配一支干净夹具（复用一支会让"前一格的副作用"混进后一格）
    let mut wrap = core_with("aaa\nbbb\nccc");
    wrap.cursor = CursorPos { line: 0, col: 0 };
    wrap.anchor = Some(CursorPos { line: 2, col: 1 });
    wrap.set_word_wrap(true);
    assert_eq!(wrap.split_selection_by_lines(), Ok(true));
    assert!(wrap.has_multi(), "折行开态应允许按行拆分出多光标");
    assert_eq!(
        wrap.extra_cursors
            .iter()
            .map(|e| e.cursor)
            .collect::<Vec<_>>(),
        vec![CursorPos { line: 1, col: 3 }, CursorPos { line: 2, col: 3 }]
    );

    let mut block = core_with("aaa\nbbb\nccc");
    block.cursor = CursorPos { line: 0, col: 0 };
    block.anchor = Some(CursorPos { line: 2, col: 1 });
    block.begin_block_select(CursorPos { line: 0, col: 0 });
    block.update_block_select(CursorPos { line: 2, col: 1 });
    assert_eq!(block.split_selection_by_lines(), Ok(false));
    assert!(!block.has_multi(), "列块态拒绝（块插入有自己的几何）");

    let mut pre = core_with("aaa\nbbb\nccc");
    pre.cursor = CursorPos { line: 0, col: 0 };
    pre.anchor = Some(CursorPos { line: 2, col: 1 });
    assert!(pre.ime_preedit("拼音".to_owned()));
    assert!(pre.preedit.is_some(), "夹具前提：组字态真的成立");
    assert_eq!(pre.split_selection_by_lines(), Ok(false));
    assert!(!pre.has_multi(), "组字期拒绝多光标（设计 §3.7）");
}

#[test]
fn split_respects_the_cursor_cap_atomically() {
    // 超封顶 ⇒ Err 且**全有或全无**：连用户已有的集合都不清（清理只准发生在守卫之后）
    let big = "a\n".repeat(MAX_EXTRA_CURSORS + 2);
    let mut c = core_with(&big);
    c.cursor = CursorPos { line: 0, col: 0 };
    c.anchor = Some(CursorPos {
        line: MAX_EXTRA_CURSORS + 1,
        col: 1,
    });
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 0, col: 1 },
        anchor: None,
    }];
    assert!(matches!(
        c.split_selection_by_lines(),
        Err(EditErr::ExtraCursorCap(MAX_EXTRA_CURSORS))
    ));
    assert_eq!(c.extra_cursors.len(), 1, "被拒的拆行不得动已有附加光标集");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });

    // 边界：附加恰好等于封顶 ⇒ 放行（拒得太早等于把额度砍掉）
    let exact = "a\n".repeat(MAX_EXTRA_CURSORS + 1);
    let mut ok = core_with(&exact);
    ok.cursor = CursorPos { line: 0, col: 0 };
    ok.anchor = Some(CursorPos {
        line: MAX_EXTRA_CURSORS,
        col: 1,
    });
    assert_eq!(ok.split_selection_by_lines(), Ok(true));
    assert_eq!(ok.extra_cursors.len(), MAX_EXTRA_CURSORS);
}

#[test]
fn split_selection_by_lines_never_materialises_a_line() {
    // 落点只要正文长度（line_body_len_chars 不物化整行），所以**取串次数不得随行数增长**。
    // 本仓主夹具就是单行 50 MB 日志，逐行取串＝每行一份整行副本（P298 那条账否掉的写法）。
    // 读数允许 1 次：`ensure_visible` 只为**主光标那一行**量一次水平可见性，
    // 那是任何挪主光标的操作都要付的既有成本（智能 Home 同例），与附加行数无关。
    fn split_fetches(lines: usize) -> usize {
        let long: String = (0..lines)
            .map(|_| format!("{}\n", "x".repeat(20_000)))
            .collect();
        let mut c = core_with(&long);
        c.cursor = CursorPos { line: 0, col: 0 };
        c.anchor = Some(CursorPos {
            line: lines - 1,
            col: 5,
        });
        c.take_line_text_calls(); // 清零
        assert_eq!(c.split_selection_by_lines(), Ok(true));
        assert_eq!(
            c.extra_cursors.len(),
            lines - 1,
            "夹具自检：附加光标真的按行数拆出来了"
        );
        c.take_line_text_calls()
    }
    let few = split_fetches(4);
    let many = split_fetches(20);
    assert_eq!(few, many, "拆行的取串次数随行数长了：又在逐行物化整行");
    assert!(many <= 1, "取串 {many} 次，超出主光标那一行的既有口径");
    // 反空转（正对照）：同一支仪表在真的取串时必须非零，否则上面两条恒绿
    let c = core_with("abc\ndef");
    c.take_line_text_calls();
    c.line_text(0);
    assert_eq!(c.take_line_text_calls(), 1, "仪表自检：取串确实计数");
}

// ---------- B10 二期收尾：鼠标落点连选区进集合（「选区镜像同步」） ----------

/// Alt+双击：那个词连选区一起进集合 ⇒ 同步编辑替掉的是**词本体**，
/// 不是"在词尾插一份"。判据落在结果文本上（附加光标集从不与主光标去重，
/// 只看集合会放过"同一处插两份"这一族错）。
#[test]
fn tap_word_extra_owns_selection_and_replaces_it_once() {
    let mut c = core_with("abc def\nabc ghi");
    c.cursor = CursorPos { line: 0, col: 7 }; // 主光标停在行一正文末尾（区间之外）
    assert!(c.tap_extra_cursor(CursorPos { line: 1, col: 1 }, ExtraTap::Word));
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 1, col: 0 }),
        "Alt+双击造的附加光标必须带锚点"
    );
    assert_eq!(
        c.extra_cursors[0].cursor,
        CursorPos { line: 1, col: 3 },
        "落点在词尾（与不按 Alt 的双击同一个词口径）"
    );
    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), Some(true));
    assert_eq!(c.doc.to_text(), "abc defX\nX ghi", "每点各替一次");
}

/// 先 Alt+点在词中间、再 Alt+双击同一个词：被新区间吞掉的那个点必须让位。
/// 留着它不是"插错位置"，而是下一次打字整个集合被 `multi_edit` 的干扰判据
/// 折叠清空——所以这条断言盯的是"没被折叠"。
#[test]
fn tap_word_subsumes_point_inside_it() {
    let mut c = core_with("abc def\nabc ghi");
    c.cursor = CursorPos { line: 0, col: 7 };
    assert!(c.tap_extra_cursor(CursorPos { line: 1, col: 1 }, ExtraTap::Point));
    assert!(c.tap_extra_cursor(CursorPos { line: 1, col: 1 }, ExtraTap::Word));
    assert_eq!(
        c.extra_cursors.len(),
        1,
        "落在新选区内部的点已被吞并，不该并存"
    );
    assert_eq!(c.multi_edit(MultiEditKind::Insert("X")), Some(true));
    assert!(c.has_multi(), "同步编辑不得把集合折叠掉");
    assert_eq!(c.doc.to_text(), "abc defX\nX ghi");
}

/// 同一段再点一次 = 取消（与点位移除那条同一手感）。摘掉这一步不会把结果文本
/// 改错——它只是"把同一段重新交一遍"，所以这一格是那条机制唯一的看守。
#[test]
fn tap_word_twice_toggles_the_selection_off() {
    let mut c = core_with("abc def\nabc ghi");
    c.cursor = CursorPos { line: 0, col: 7 };
    assert!(c.tap_extra_cursor(CursorPos { line: 1, col: 1 }, ExtraTap::Word));
    assert_eq!(c.extra_cursors.len(), 1);
    assert!(
        c.tap_extra_cursor(CursorPos { line: 1, col: 2 }, ExtraTap::Word),
        "同一个词（换个字符位置点）再双击一次应识别成同一段"
    );
    assert!(c.extra_cursors.is_empty(), "同一段再点一次＝把它移出集合");
}

/// Alt+三击：整行**正文**进选区，故意不含行尾换行——跨行选区会让
/// `multi_edit` 的 `range_crosses_lines` 整批折叠，功能当场看起来是坏的。
#[test]
fn tap_line_extra_covers_body_not_the_line_break() {
    let mut c = core_with("hello world\nsecond line\nthird");
    c.cursor = CursorPos { line: 0, col: 11 };
    assert!(c.tap_extra_cursor(CursorPos { line: 1, col: 3 }, ExtraTap::Line));
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 1, col: 0 })
    );
    assert_eq!(
        c.extra_cursors[0].cursor,
        CursorPos { line: 1, col: 11 },
        "止于正文末尾"
    );
    assert_eq!(c.multi_edit(MultiEditKind::Insert("Q")), Some(true));
    assert_eq!(c.doc.to_text(), "hello worldQ\nQ\nthird");
    assert_eq!(
        c.doc.line_count(),
        3,
        "换行单元还在：含行尾的选区跨行 ⇒ 整批折叠并把换行吞掉"
    );
}

/// 主光标落在要被选中的词内部 ⇒ 拒绝（它的零宽插入点会撞上"点在区间内部"
/// 那条干扰判据）。带正对照：主光标挪出去后同一手势必须成立，否则上一条恒真。
#[test]
fn tap_word_rejected_when_main_cursor_sits_inside_the_word() {
    let mut c = core_with("abcdef\nxyz");
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(
        !c.tap_extra_cursor(CursorPos { line: 0, col: 4 }, ExtraTap::Word),
        "主光标在区间内部时不得落进集合"
    );
    assert!(c.extra_cursors.is_empty(), "被拒的尝试一字未动");
    c.cursor = CursorPos { line: 1, col: 3 };
    assert!(
        c.tap_extra_cursor(CursorPos { line: 0, col: 4 }, ExtraTap::Word),
        "正对照：主光标移出区间后同一手势成立"
    );
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 0, col: 0 })
    );
}

/// 四条鼠标生产者共用同一组结构性互斥与封顶（守卫合并的靶子）：
/// 折行开态／列块态／组字态一律拒，且拒绝时一字未动；正对照＝清掉后成立。
#[test]
fn tap_extra_selection_shares_the_gesture_guards_and_cap() {
    let mut c = core_with("abc def\nghi jkl");
    c.cursor = CursorPos { line: 1, col: 7 };
    c.set_word_wrap(true);
    assert!(
        c.tap_extra_cursor(CursorPos { line: 0, col: 1 }, ExtraTap::Word),
        "折行开态 Alt+双击选词应成立"
    );
    assert_eq!(c.extra_cursors.len(), 1);
    c.extra_cursors.clear();
    c.set_word_wrap(false);
    c.begin_block_select(CursorPos { line: 0, col: 0 });
    assert!(!c.tap_extra_cursor(CursorPos { line: 0, col: 1 }, ExtraTap::Word));
    c.clear_block();
    c.ime_preedit("pin".to_owned());
    assert!(!c.tap_extra_cursor(CursorPos { line: 0, col: 1 }, ExtraTap::Word));
    c.ime_preedit(String::new());
    assert!(c.extra_cursors.is_empty(), "三态各自拒绝：集合必须还是空的");
    assert!(
        c.tap_extra_cursor(CursorPos { line: 0, col: 1 }, ExtraTap::Word),
        "正对照：守卫清掉后同一手势成立"
    );

    // 封顶：填满集合后新增被拒（被拒的行上没有点可吞并，所以走的是纯封顶）
    let lines = "x\n".repeat(MAX_EXTRA_CURSORS / 2 + 2);
    let mut big = core_with(&lines);
    for i in 0..=MAX_EXTRA_CURSORS / 2 + 1 {
        for j in 0..2 {
            if big.extra_cursors.len() >= MAX_EXTRA_CURSORS {
                break;
            }
            let pos = CursorPos { line: i, col: j };
            if pos == big.cursor {
                continue;
            }
            assert!(big.tap_extra_cursor(pos, ExtraTap::Point));
        }
    }
    assert_eq!(big.extra_cursors.len(), MAX_EXTRA_CURSORS);
    assert!(
        !big.tap_extra_cursor(
            CursorPos {
                line: MAX_EXTRA_CURSORS / 2 + 2,
                col: 0
            },
            ExtraTap::Line
        ),
        "封顶后 Alt+三击也拒新增"
    );
    assert_eq!(big.extra_cursors.len(), MAX_EXTRA_CURSORS);
}

/// 行内左/右箭头在多光标态先把**各点**选区塌掉。主光标与附加光标是两侧
/// 各一份副本，只修一边就是本仓"分叉只守一边"的第 7 次 ⇒ 两条断言分开放，
/// 两发变异各咬一条。判据落结果文本：没塌掉的那一侧，打字替掉的是
/// "选区 + 一格"。
#[test]
fn horizontal_step_collapses_every_selection_in_multi() {
    let mut c = core_with("abc def\nghi jkl");
    c.cursor = CursorPos { line: 0, col: 3 };
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    assert!(c.tap_extra_cursor(CursorPos { line: 1, col: 1 }, ExtraTap::Word));
    assert_eq!(
        c.selected_text().as_deref(),
        Some("abc"),
        "夹具自检：主光标带着选区进来"
    );
    assert!(
        c.extra_cursors[0].anchor.is_some(),
        "夹具自检：附加光标也带着选区进来"
    );

    c.apply_motion(Motion::Right, false);
    assert_eq!(c.anchor, None, "非扩展步进先塌掉主光标选区");
    assert!(
        c.extra_cursors.iter().all(|e| e.anchor.is_none()),
        "附加光标同样塌掉"
    );
    assert_eq!(c.multi_edit(MultiEditKind::Insert("Z")), Some(true));
    assert_eq!(
        c.doc.to_text(),
        "abc Zdef\nghi Zjkl",
        "塌掉后是纯插入：谁也不该多吞一个字符"
    );
}
