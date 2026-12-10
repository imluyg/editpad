//! P398：文档统计卡片的应用层接线。
//!
//! 读数本身在 core（`editpad_core::stats`）里逐格钉过；这里钉的是**接线**：
//! 打开时按当前页现算、选区取真选区、切页/关页/Esc/busy 都收起、
//! 卡片开着时写入闸拒收编辑、重开时重新算而不是沿用旧快照。

use super::*;
use crate::editor::CursorPos;

fn app_with(text: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText(text.to_owned())));
    app
}

#[test]
fn stats_card_snapshots_document_and_selection() {
    let mut app = app_with("abc中文\n\ndef");
    // 选区 = 第一行开头三个字母（"abc"）
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(CursorPos { line: 0, col: 0 });
        ed.cursor = CursorPos { line: 0, col: 3 };
    }
    dispatch(&mut app, Message::StatsToggled);
    assert!(app.stats_visible, "卡片该打开");
    let snap = app.stats_snapshot.expect("打开即算好一份快照");
    let d = snap.doc;
    assert_eq!((d.lines, d.non_blank_lines), (3, 2));
    assert_eq!(d.chars, 10);
    assert_eq!(d.chars_no_space, 8);
    assert_eq!((d.han, d.words, d.paragraphs), (2, 2, 2));
    let (sel, rows) = snap.selection.expect("有选区就该有选区读数");
    assert_eq!(rows, 1, "选区只触及一行");
    assert_eq!((sel.chars, sel.han, sel.words), (3, 0, 1));
    assert_eq!(
        app.stats_tab,
        Some(app.tab().id),
        "读数记在打开那一刻的页上"
    );
    // 再按一次 = 关闭，并把三份账一起清掉
    dispatch(&mut app, Message::StatsToggled);
    assert!(!app.stats_visible);
    assert!(app.stats_snapshot.is_none() && app.stats_tab.is_none());
}

#[test]
fn stats_card_without_selection_says_so_and_recomputes_on_reopen() {
    let mut app = app_with("one two");
    dispatch(&mut app, Message::StatsToggled);
    assert!(
        app.stats_snapshot.expect("快照").selection.is_none(),
        "没有选区就明说没有，不许拿整份读数冒名顶替"
    );
    dispatch(&mut app, Message::StatsToggled);
    // 关掉后改正文，再开必须重算（快照是一次性的，不许沿用旧值）
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("中文".to_owned())),
    );
    dispatch(&mut app, Message::StatsToggled);
    let snap = app.stats_snapshot.expect("快照");
    assert_eq!(snap.doc.han, 2);
    assert_eq!(snap.doc.chars, "中文one two".chars().count());
    assert_eq!(snap.doc.words, 2);
}

#[test]
fn stats_card_closes_on_escape_busy_and_tab_switch() {
    let mut app = app_with("x");
    dispatch(&mut app, Message::StatsToggled);
    assert!(app.stats_visible);
    dispatch(&mut app, Message::BarsDismissed);
    assert!(!app.stats_visible, "Esc 的统一收起出口要收掉它");

    dispatch(&mut app, Message::StatsToggled);
    app.enter_busy();
    assert!(!app.stats_visible, "进 busy 要收起带整窗背板的浮层");

    let mut app = app_with("x");
    dispatch(&mut app, Message::StatsToggled);
    dispatch(&mut app, Message::NewTab);
    assert!(!app.stats_visible, "切页后读数属于旧页 ⇒ 必须收起");
    assert!(app.stats_tab.is_none());
}

#[test]
fn stats_card_closes_when_its_owner_page_is_removed() {
    let mut app = app_with("owner");
    dispatch(&mut app, Message::NewTab); // 第 2 页（干净，可直关）
    dispatch(&mut app, Message::StatsToggled);
    assert!(app.stats_visible, "卡片开在第 2 页上");
    dispatch(&mut app, Message::CloseTabAt(1));
    assert!(!app.stats_visible, "所属页被移除 ⇒ 卡片必须收起");
    assert!(app.stats_tab.is_none(), "记账不许留死页 id");
}

#[test]
fn stats_card_is_modal_for_edits() {
    let mut app = app_with("keep");
    let before = app.cur_handle.borrow().doc.to_text();
    dispatch(&mut app, Message::StatsToggled);
    for (label, op) in [
        ("字符插入", EditOp::InsertText("X".to_owned())),
        ("退格", EditOp::Backspace),
        ("回车", EditOp::Enter),
    ] {
        dispatch(&mut app, Message::Edit(op));
        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            before,
            "{label}：卡片开着时写入闸必须拒收"
        );
    }
    // 正面对照：关掉卡片后同一条动作真的落进正文
    dispatch(&mut app, Message::StatsToggled);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".to_owned())));
    assert_ne!(app.cur_handle.borrow().doc.to_text(), before);
}

#[test]
fn stats_card_is_laid_out_centered_and_disappears_when_closed() {
    let mut app = app_with("hello");
    dispatch(&mut app, Message::StatsToggled);
    let card = ViewTree::layout_default(&app)
        .find(|b| (500.0..=540.0).contains(&b.width) && b.height > 80.0)
        .expect("统计卡片应铺出来");
    assert!(
        (card.center_x() - 640.0).abs() < 2.0,
        "卡片水平居中，实际中心 x = {:.1}",
        card.center_x()
    );
    assert!(
        (card.center_y() - 400.0).abs() < 60.0,
        "卡片垂直居中，实际中心 y = {:.1}",
        card.center_y()
    );
    dispatch(&mut app, Message::StatsToggled);
    assert!(
        ViewTree::layout_default(&app)
            .find(|b| (500.0..=540.0).contains(&b.width) && b.height > 80.0)
            .is_none(),
        "关掉之后卡片不许留在视图树上"
    );
}

#[test]
fn opening_the_stats_card_closes_the_menu_that_launched_it() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::MenuToggled(2)); // 查看
    assert!(app.menu_bar_open.is_some(), "夹具：菜单开着");
    dispatch(&mut app, Message::StatsToggled);
    assert!(app.stats_visible);
    assert!(
        app.menu_bar_open.is_none(),
        "卡片盖在菜单上，关掉卡片后不该再露出一份已经兑现过的菜单"
    );
}

#[test]
fn stats_card_opens_on_read_only_pages() {
    let mut app = app_with("锁定页");
    app.cur_handle.borrow_mut().read_only = true;
    dispatch(&mut app, Message::StatsToggled);
    assert!(app.stats_visible, "只读锁的是写入，不是读数");
    let snap = app.stats_snapshot.expect("快照");
    assert_eq!(snap.doc.han, 3);
}
