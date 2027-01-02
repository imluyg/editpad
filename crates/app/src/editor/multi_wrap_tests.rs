use super::tests::*;
use super::*;

fn wrap_core(text: &str) -> EditorCore {
    let mut c = core_with(text);
    c.set_viewport_width(300.0);
    c.set_viewport_height(220.0);
    c.set_word_wrap(true);
    c
}

fn converge_wrap(c: &mut EditorCore) {
    let n = c.doc.line_count();
    for line in 0..n {
        let t = c.line_text(line);
        c.segments_of_line(line, &t);
    }
    let _ = c.visual_rows_total();
}

#[test]
fn wrap_allows_multi_gestures_and_preserves_cursors_across_toggle() {
    let mut c = wrap_core("foo 111\nfoo 222\nfoo 333\nbar 444\nbaz 555");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 4, col: 1 }));
    assert!(c.add_next_match().unwrap_or(false));
    assert!(c.tap_extra_cursor(CursorPos { line: 3, col: 5 }, ExtraTap::Word));
    assert!(c.tap_extra_cursor(CursorPos { line: 2, col: 1 }, ExtraTap::Line));
    assert_eq!(c.extra_cursors.len(), 4);
    assert_eq!(
        c.extra_cursors
            .iter()
            .filter(|e| e.anchor.is_some())
            .count(),
        3,
        "Alt+双击/三击与 Ctrl+M 都应带出选区，纯 Alt+单击不带"
    );

    let before = c.extra_cursors.clone();
    let (main_cursor, main_anchor) = (c.cursor, c.anchor);
    c.set_word_wrap(false);
    assert_eq!(c.extra_cursors, before, "关折行不得丢/改已有光标与选区");
    assert_eq!((c.cursor, c.anchor), (main_cursor, main_anchor));
    c.set_word_wrap(true);
    assert_eq!(c.extra_cursors, before, "再开折行同样保留");
    assert_eq!((c.cursor, c.anchor), (main_cursor, main_anchor));

    // 组字态仍结构性拒绝，且拒绝时集合不变
    c.ime_preedit("pin".to_owned());
    assert!(!c.toggle_extra_cursor(CursorPos { line: 2, col: 5 }));
    assert!(!c.tap_extra_cursor(CursorPos { line: 2, col: 5 }, ExtraTap::Word));
    c.ime_preedit(String::new());
    assert_eq!(c.extra_cursors, before);
}

#[test]
fn wrap_toggle_clears_vertical_goals_on_both_directions() {
    let mut c = wrap_core("abcdef\nghijkl\nmnopqr");
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    c.goal_px = Some(33.0);
    c.extra_goals.insert(CursorPos { line: 1, col: 2 }, 44.0);
    let before = c.extra_cursors.clone();
    c.set_word_wrap(false);
    assert!(c.goal_px.is_none() && c.extra_goals.is_empty());
    assert_eq!(c.extra_cursors, before);

    let mut d = core_with("abcdef\nghijkl\nmnopqr");
    d.cursor = CursorPos { line: 0, col: 2 };
    assert!(d.toggle_extra_cursor(CursorPos { line: 1, col: 2 }));
    d.goal_px = Some(55.0);
    d.extra_goals.insert(CursorPos { line: 1, col: 2 }, 66.0);
    let before_d = d.extra_cursors.clone();
    d.set_word_wrap(true);
    assert!(
        d.goal_px.is_none() && d.extra_goals.is_empty(),
        "开折行同样必须清空两种目标列"
    );
    assert_eq!(d.extra_cursors, before_d);
}

#[test]
fn add_next_match_in_wrap_scrolls_the_new_visual_row_into_view() {
    let cols = {
        let p = wrap_core("x");
        p.wrap_max_cols()
    };
    let text = format!("tok {} tok", "a".repeat(cols.max(4) * 15));
    let mut c = wrap_core(&text);
    c.cursor = CursorPos { line: 0, col: 1 };
    converge_wrap(&mut c);
    let rows_visible = (c.viewport_h / c.line_height()).max(1.0);
    assert!(
        c.visual_rows_total() as f32 > rows_visible + 2.0,
        "夹具自证：长行应远多于首屏"
    );
    c.scroll_top = 0.0;
    assert_eq!(c.add_next_match(), Ok(true));
    let ec = c.extra_cursors[0];
    let target_row = c.visual_row_of(ec.cursor.line, ec.cursor.col) as f32;
    assert!(
        target_row > rows_visible,
        "夹具自证：新匹配应落在首屏之外（target_row={target_row}, rows_visible={rows_visible}）"
    );
    let last_visible = c.scroll_top + rows_visible - 1.0;
    assert!(
        target_row >= c.scroll_top - 1e-3 && target_row <= last_visible + 1e-3,
        "新匹配的视觉行 {target_row} 未进入视口 [{}, {last_visible}]（旧实现按逻辑行 0 不滚动）",
        c.scroll_top
    );
}

#[test]
fn wrap_multi_vertical_motion_keeps_independent_goals_across_visual_rows() {
    let cols = {
        let p = wrap_core("x");
        p.wrap_max_cols()
    };
    let long = "a".repeat(cols.max(4) * 4);
    let text = format!("{long}\nshort\n{long}\nend");
    let mut c = wrap_core(&text);
    converge_wrap(&mut c);
    let (segs0, segs2) = (c.line_visual_segments(0), c.line_visual_segments(2));
    assert!(
        segs0 >= 3 && segs2 >= 3,
        "夹具自证：两条长行都至少三段（{segs0}/{segs2}，cols={cols}）"
    );

    let p_row = c.visual_row_of(0, 0) + segs0 - 1;
    let (pl, _, ps, pe) = c.locate_visual(p_row);
    assert_eq!(pl, 0);
    assert!(pe - ps >= 8, "段宽太窄，放不下两个目标列（{ps}..{pe}）");
    let e_row = c.visual_row_of(2, 0) + segs2 - 1;
    let (el, _, es, ee) = c.locate_visual(e_row);
    assert_eq!(el, 2);
    assert!(ee - es >= 8);

    let p_start = CursorPos {
        line: 0,
        col: ps + 2,
    };
    let e_start = CursorPos {
        line: 2,
        col: es + 5,
    };
    c.cursor = p_start;
    c.anchor = None;
    assert!(c.toggle_extra_cursor(e_start));
    let p_x = c.caret_rect_at(p_start).x;
    let e_x = c.caret_rect_at(e_start).x;

    // Down：各自从长行最后一段落到后面的短行，像素列被夹紧但目标列保留
    c.apply_motion(Motion::Down, false);
    assert_eq!(c.cursor, CursorPos { line: 1, col: 5 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 3, col: 3 });
    assert!(c.goal_px.is_some(), "主光标目标列应保留");
    assert!(!c.extra_goals.is_empty(), "附加光标目标列应保留");
    let main_goal = c.goal_px.unwrap_or(0.0);
    let extra_goal = c.extra_goals.values().next().copied().unwrap_or(0.0);
    assert!(
        (main_goal - extra_goal).abs() > 0.5,
        "两光标各有自己的目标列（{main_goal} vs {extra_goal}）"
    );

    // Up：回到各自长行最后一段，并按各自目标列恢复原列
    c.apply_motion(Motion::Up, false);
    assert_eq!(c.visual_row_of(c.cursor.line, c.cursor.col), p_row);
    assert_eq!(c.cursor, p_start);
    let e3 = c.extra_cursors[0].cursor;
    assert_eq!(c.visual_row_of(e3.line, e3.col), e_row);
    assert_eq!(e3, e_start);
    assert!((c.caret_rect_at(c.cursor).x - p_x).abs() <= 0.5);
    assert!((c.caret_rect_at(e3).x - e_x).abs() <= 0.5);

    // 非竖向动作清空两种目标列
    c.apply_motion(Motion::Left, false);
    assert!(c.goal_px.is_none() && c.extra_goals.is_empty());
}

#[test]
fn wrap_multi_home_end_and_shift_selection_follow_each_visual_segment() {
    let cols = {
        let p = wrap_core("x");
        p.wrap_max_cols()
    };
    let long = "a".repeat(cols.max(4) * 4);
    let text = format!("{long}\n{long}");
    let mut c = wrap_core(&text);
    converge_wrap(&mut c);
    let (segs0, segs1) = (c.line_visual_segments(0), c.line_visual_segments(1));
    assert!(segs0 >= 3 && segs1 >= 3);

    let v_last0 = c.visual_row_of(0, 0) + segs0 - 1;
    let (_, _, ps, pe) = c.locate_visual(v_last0);
    let v_mid1 = c.visual_row_of(1, 0) + 1;
    let (_, _, es, ee) = c.locate_visual(v_mid1);
    assert!(pe - ps >= 4 && ee - es >= 4);

    c.cursor = CursorPos {
        line: 0,
        col: ps + 1,
    };
    c.anchor = None;
    assert!(c.toggle_extra_cursor(CursorPos {
        line: 1,
        col: es + 1
    }));

    c.apply_motion(Motion::Home, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: ps });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 1, col: es });
    c.apply_motion(Motion::End, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: pe });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 1, col: ee });
    c.apply_motion(Motion::LogicalEnd, false);
    assert_eq!(
        c.cursor,
        CursorPos {
            line: 0,
            col: c.line_display_len(0)
        }
    );
    assert_eq!(
        c.extra_cursors[0].cursor,
        CursorPos {
            line: 1,
            col: c.line_display_len(1)
        }
    );
    c.apply_motion(Motion::LogicalHome, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 1, col: 0 });

    // Shift+Down：各光标从自己的起点独立扩展出选区
    c.apply_motion(Motion::Down, true);
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 0 }));
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos { line: 1, col: 0 })
    );
    assert!(c.visual_row_of(c.cursor.line, c.cursor.col) > 0);
    assert!(
        c.visual_row_of(
            c.extra_cursors[0].cursor.line,
            c.extra_cursors[0].cursor.col
        ) > c.visual_row_of(1, 0)
    );
}

#[test]
fn wrap_multi_selection_edit_and_single_undo_across_visual_segments() {
    let cols = {
        let p = wrap_core("x");
        p.wrap_max_cols()
    };
    let long = "a".repeat(cols.max(4) * 4);
    let text = format!("{long}\n{long}");
    let mut c = wrap_core(&text);
    converge_wrap(&mut c);
    let (segs0, segs1) = (c.line_visual_segments(0), c.line_visual_segments(1));
    assert!(segs0 >= 3 && segs1 >= 3);

    let p_last = c.visual_row_of(0, 0) + segs0 - 1;
    let (_, _, p_last_s0, p_last_s1) = c.locate_visual(p_last);
    let (_, _, p_prev_s0, _) = c.locate_visual(p_last - 1);
    let e_last = c.visual_row_of(1, 0) + segs1 - 1;
    let (_, _, e_last_s0, e_last_s1) = c.locate_visual(e_last);
    let (_, _, e_prev_s0, _) = c.locate_visual(e_last - 1);
    let p_end = p_last_s0 + 1;
    let e_end = e_last_s0 + 1;
    assert!(p_end <= p_last_s1 && e_end <= e_last_s1);

    c.cursor = CursorPos {
        line: 0,
        col: p_end,
    };
    c.anchor = Some(CursorPos {
        line: 0,
        col: p_prev_s0,
    });
    c.extra_cursors = vec![ExtraCursor {
        cursor: CursorPos {
            line: 1,
            col: e_end,
        },
        anchor: Some(CursorPos {
            line: 1,
            col: e_prev_s0,
        }),
    }];

    let s0: Vec<char> = c.line_text(0).chars().collect();
    let s1: Vec<char> = c.line_text(1).chars().collect();
    let mut exp0: String = s0[..p_prev_s0].iter().collect();
    exp0.push('Z');
    exp0.extend(s0[p_end..].iter());
    let mut exp1: String = s1[..e_prev_s0].iter().collect();
    exp1.push('Z');
    exp1.extend(s1[e_end..].iter());
    let expected = format!("{exp0}\n{exp1}");

    let base_undos = c.undo_stack.len();
    assert_eq!(c.multi_edit(MultiEditKind::Insert("Z")), Some(true));
    assert_eq!(
        c.doc.to_text(),
        expected,
        "跨视觉段的两处选区应各自被 Z 替换"
    );
    assert_eq!(c.undo_stack.len(), base_undos + 1, "两处替换只占一步撤销");

    assert!(c.undo());
    assert_eq!(c.doc.to_text(), text, "一次撤销还原全部正文");
    assert!(c.has_multi(), "撤销恢复附加光标");
    assert_eq!(c.extra_cursors.len(), 1);
    assert_eq!(
        c.extra_cursors[0].anchor,
        Some(CursorPos {
            line: 1,
            col: e_prev_s0
        })
    );
    assert_eq!(
        c.extra_cursors[0].cursor,
        CursorPos {
            line: 1,
            col: e_end
        }
    );
    assert!(c.redo());
    assert_eq!(c.doc.to_text(), expected, "重做恢复两处编辑");
}

#[test]
fn wrap_multi_vertical_goals_respect_cjk_and_tab_widths() {
    let mut c = wrap_core("中中中中abcd\naaaaaaaaaaaaaaaa\n\tabcdefghij\nbbbbbbbbbbbbbbbb");
    c.cursor = CursorPos { line: 0, col: 2 };
    c.anchor = None;
    assert!(c.toggle_extra_cursor(CursorPos { line: 2, col: 3 }));
    let px0 = c.caret_rect_at(c.cursor).x;
    let ex0 = c.caret_rect_at(c.extra_cursors[0].cursor).x;
    c.apply_motion(Motion::Down, false);
    assert_eq!(
        c.cursor,
        CursorPos { line: 1, col: 4 },
        "CJK 目标列：两个汉字占 4 列"
    );
    assert_eq!(
        c.extra_cursors[0].cursor,
        CursorPos { line: 3, col: 6 },
        "Tab（默认 4 列）+ 两个字母 = 6 列"
    );
    assert!((c.caret_rect_at(c.cursor).x - px0).abs() <= 0.5);
    assert!((c.caret_rect_at(c.extra_cursors[0].cursor).x - ex0).abs() <= 0.5);
}

#[test]
fn wrap_multi_page_motion_moves_every_cursor_by_one_page() {
    let text: String = (0..30).map(|i| format!("line-{i:02}-abcdef\n")).collect();
    let mut c = wrap_core(&text);
    converge_wrap(&mut c);
    c.cursor = CursorPos { line: 0, col: 3 };
    c.anchor = None;
    assert!(c.toggle_extra_cursor(CursorPos { line: 5, col: 4 }));
    let page = ((c.viewport_h / c.line_height()) as usize).max(1);
    assert!(page >= 2 && 5 + page < 30, "夹具自证：page={page}");
    c.apply_motion(Motion::PageDown, false);
    assert_eq!(c.cursor, CursorPos { line: page, col: 3 });
    assert_eq!(
        c.extra_cursors[0].cursor,
        CursorPos {
            line: 5 + page,
            col: 4
        }
    );
    c.apply_motion(Motion::PageUp, false);
    assert_eq!(c.cursor, CursorPos { line: 0, col: 3 });
    assert_eq!(c.extra_cursors[0].cursor, CursorPos { line: 5, col: 4 });
}
