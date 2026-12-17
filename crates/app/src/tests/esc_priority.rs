//! Esc 优先级回归：一次性裁决/浮层必须先于多光标折叠与列块清除消费 Esc。
//!
//! 2026-12-16 真机发现：多光标在场时第一次 Esc 只折叠多光标，重开确认条仍在，
//! 且折叠不可撤销（快照不含这次 UI 状态变更），违反 I4「Esc 一次取消并保留原状态」。
use super::*;
use crate::editor::{BlockSel, CursorPos};
use editpad_core::TextEncoding;

fn esc() -> Message {
    Message::KeyPressed(
        keyboard::Key::Named(keyboard::key::Named::Escape),
        keyboard::Modifiers::empty(),
    )
}

fn seed_dirty_multi(app: &mut Editpad, text: &str) {
    dispatch(app, Message::Edit(EditOp::InsertText(text.to_owned())));
    let mut ed = app.cur_handle.borrow_mut();
    let last = ed.doc.line_count().saturating_sub(1);
    ed.cursor = CursorPos {
        line: last,
        col: ed.line_display_len(last).min(2),
    };
    ed.anchor = None;
    assert!(
        ed.toggle_extra_cursor(CursorPos { line: 0, col: 1 }),
        "夹具自证：多光标成立"
    );
    if last > 0 {
        ed.bookmarks.insert(0);
    }
}

/// 原始偏差逐格：脏页 + 多光标 + 书签 + 撤销历史 + 重开确认条。
/// 第一次 Esc：只取消确认条，多光标与所有文档/历史状态原样；
/// 第二次 Esc（无提示）：才折叠多光标，仍不动正文/书签/版本。
#[test]
fn esc_cancels_reopen_confirm_first_and_preserves_multi_state() {
    let mut app = Editpad::default();
    seed_dirty_multi(&mut app, "alpha\nbeta\ngamma");
    let id = app.tabs[0].id;
    app.reopen_encoding_confirm = Some((id, TextEncoding::BIG5));
    let before = {
        let ed = app.cur_handle.borrow();
        (
            ed.doc.to_text(),
            ed.cursor,
            ed.extra_cursors.clone(),
            ed.bookmarks.clone(),
            ed.undo_stack.len(),
            ed.redo_stack.len(),
        )
    };
    let version = app.tabs[0].version;
    assert!(app.tabs[0].dirty, "夹具自证：脏页");
    assert!(app.cur_handle.borrow().has_multi(), "夹具自证：多光标在场");

    dispatch(&mut app, esc());
    assert_eq!(
        app.reopen_encoding_confirm, None,
        "第一次 Esc 必须取消重开确认条"
    );
    {
        let ed = app.cur_handle.borrow();
        assert!(ed.has_multi(), "取消确认条不得折叠多光标");
        assert_eq!(ed.doc.to_text(), before.0, "正文不得变");
        assert_eq!(ed.cursor, before.1, "主光标不得动");
        assert_eq!(
            ed.extra_cursors, before.2,
            "附加光标集合（含锚点）必须原样保留"
        );
        assert_eq!(ed.bookmarks, before.3, "书签必须保留");
        assert_eq!(ed.undo_stack.len(), before.4, "撤销栈不得变");
        assert_eq!(ed.redo_stack.len(), before.5, "重做栈不得变");
    }
    assert_eq!(app.tabs[0].version, version, "版本号不得变");
    assert!(app.tabs[0].dirty, "脏点必须保留");
    assert!(
        !app.confirm_visible && !app.pending_close,
        "取消确认条不得误触关窗确认"
    );

    // 空场第二下：仍是 B10 既定口径——折叠为单光标并消费按键。
    dispatch(&mut app, esc());
    let ed = app.cur_handle.borrow();
    assert!(!ed.has_multi(), "无提示时 Esc 照旧折叠多光标");
    assert_eq!(ed.doc.to_text(), before.0, "折叠光标不改正文");
    assert_eq!(ed.bookmarks, before.3, "折叠光标不动书签");
    assert_eq!(app.tabs[0].version, version);
    assert!(
        !app.confirm_visible && !app.pending_close,
        "折叠多光标这一下也不得顺手关窗"
    );
}

fn check_prompt_beats_multi(
    label: &str,
    arm: impl FnOnce(&mut Editpad),
    cleared: impl FnOnce(&Editpad) -> bool,
) {
    let mut app = Editpad::default();
    seed_dirty_multi(&mut app, "one\ntwo\nthree");
    arm(&mut app);
    let text = app.cur_handle.borrow().doc.to_text();
    let extras = app.cur_handle.borrow().extra_cursors.clone();
    dispatch(&mut app, esc());
    let ed = app.cur_handle.borrow();
    assert_eq!(ed.doc.to_text(), text, "{label}: Esc 收提示不得动正文");
    assert!(ed.has_multi(), "{label}: 提示在场时 Esc 不得折叠多光标");
    assert_eq!(ed.extra_cursors, extras, "{label}: 附加光标与锚点原样");
    drop(ed);
    assert!(cleared(&app), "{label}: Esc 必须先消费在场的一次性提示");
    assert_ne!(
        app.pending_window_toggle,
        Some(PendingWindowToggle::Close),
        "{label}: 不得把收起提示叠加成关窗"
    );
}

/// 不只修重开确认一家：KeyPressed 的 Esc 拦截对其它浮层/裁决也必须是提示优先。
#[test]
fn esc_prompt_wins_over_multi_for_reopen_external_change_find_and_close_confirm() {
    check_prompt_beats_multi(
        "重开确认",
        |app| app.reopen_encoding_confirm = Some((app.tabs[0].id, TextEncoding::GBK)),
        |app| app.reopen_encoding_confirm.is_none(),
    );
    check_prompt_beats_multi(
        "外部修改提示条",
        |app| app.external_change = Some(vec![app.tabs[0].id]),
        |app| app.external_change.is_none(),
    );
    check_prompt_beats_multi(
        "查找栏",
        |app| app.find_visible = true,
        |app| !app.find_visible,
    );
    check_prompt_beats_multi(
        "关窗确认条",
        |app| {
            app.confirm_visible = true;
            app.pending_close = true;
        },
        |app| !app.confirm_visible && !app.pending_close,
    );
}

/// 列块态走同一条 KeyPressed Esc 拦截链，原实现同样会把块先清掉。
#[test]
fn esc_cancels_reopen_confirm_before_clearing_block_selection() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("alpha\nbeta\ngamma".to_owned())),
    );
    let id = app.tabs[0].id;
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = None;
        ed.cursor = CursorPos { line: 0, col: 1 };
        ed.bookmarks.insert(0);
        ed.block_sel = Some(BlockSel {
            anchor: CursorPos { line: 0, col: 0 },
            head: CursorPos { line: 1, col: 2 },
        });
        assert!(ed.has_block(), "夹具自证：列块成立");
    }
    app.reopen_encoding_confirm = Some((id, TextEncoding::BIG5));
    let text = app.cur_handle.borrow().doc.to_text();
    dispatch(&mut app, esc());
    assert_eq!(
        app.reopen_encoding_confirm, None,
        "列块在场时第一次 Esc 仍先取消重开确认"
    );
    {
        let ed = app.cur_handle.borrow();
        assert!(ed.has_block(), "取消确认条不得清掉列块选区");
        assert_eq!(ed.bookmarks.len(), 1, "书签保留");
        assert_eq!(ed.doc.to_text(), text, "正文保留");
    }
    // 空场第二下：列块 Esc 清块仍消费按键。
    dispatch(&mut app, esc());
    let ed = app.cur_handle.borrow();
    assert!(!ed.has_block(), "无提示时 Esc 照旧清列块");
    assert_eq!(ed.bookmarks.len(), 1);
    assert_eq!(ed.doc.to_text(), text);
    drop(ed);
    assert!(
        !app.confirm_visible && !app.pending_close,
        "清列块不得触发关窗"
    );
}
