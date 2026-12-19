//! 书签跳转与清空在「什么都没发生」时必须给出准确回声。
//!
//! 历史缺陷（B4）：`BookmarkNext`／`BookmarkPrev`／`BookmarksClearAll` 三臂
//! 丢弃编辑器返回值且从不写 hint。无书签、只剩当前行这一枚书签、或本就空集
//! 时按热键/命令面板毫无反应，与同仓括号跳转、跳转历史空栈的明确提示不一致。
use super::*;
use crate::editor::CursorPos;
use editpad_core::{Key, Lang};

fn no_other_bookmark(lang: Lang) -> String {
    Key::HintNoOtherBookmark.text(lang).to_owned()
}

fn state_snapshot(app: &Editpad) -> (CursorPos, Vec<usize>, u64, usize, usize, bool) {
    let ed = app.cur_handle.borrow();
    (
        ed.cursor,
        ed.bookmarked_lines(),
        app.tab().version,
        ed.undo_stack.len(),
        ed.redo_stack.len(),
        app.tab().dirty,
    )
}

#[test]
fn empty_bookmark_navigation_and_clear_say_why_nothing_happened() {
    let mut app = loaded_txt_app();
    assert!(app.cur_handle.borrow().bookmarked_lines().is_empty());
    for lang in [Lang::ZhCn, Lang::En] {
        app.settings.language = lang;
        for op in [EditOp::BookmarkNext, EditOp::BookmarkPrev] {
            app.set_status("哨兵");
            let before = state_snapshot(&app);
            dispatch(&mut app, Message::Edit(op.clone()));
            assert_eq!(app.status, no_other_bookmark(lang), "{op:?} 无书签");
            assert_eq!(state_snapshot(&app), before, "{op:?} 空转不得改任何状态");
        }
        app.set_status("哨兵");
        let before = state_snapshot(&app);
        dispatch(&mut app, Message::Edit(EditOp::BookmarksClearAll));
        assert_eq!(
            app.status,
            Key::StNoBookmarks.text(lang),
            "空集合清空应直说还没有书签"
        );
        assert_eq!(state_snapshot(&app), before, "空集清空不得改任何状态");
    }
}

#[test]
fn sole_bookmark_on_the_cursor_line_says_no_other_and_real_jump_stays_quiet() {
    let mut app = loaded_txt_app();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("甲\n乙\n丙".into())),
    );
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::DocStart, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Down, false)));
    dispatch(&mut app, Message::Edit(EditOp::ToggleBookmark));
    assert_eq!(app.cur_handle.borrow().bookmarked_lines(), vec![1]);
    assert_eq!(app.cur_handle.borrow().cursor.line, 1);

    // 唯一书签就在当前行：不是「还没有书签」，而是「没有其他书签可跳转」。
    for op in [EditOp::BookmarkNext, EditOp::BookmarkPrev] {
        app.set_status("哨兵");
        let before = state_snapshot(&app);
        dispatch(&mut app, Message::Edit(op.clone()));
        assert_eq!(app.status, no_other_bookmark(app.lang()), "{op:?} 仅当前行");
        assert_eq!(
            state_snapshot(&app),
            before,
            "{op:?} 原地空转不得改任何状态"
        );
    }

    // 正向对照：再加一枚别行书签，跳转真的发生，且不得误报失败提示。
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Down, false)));
    dispatch(&mut app, Message::Edit(EditOp::ToggleBookmark));
    assert_eq!(app.cur_handle.borrow().bookmarked_lines(), vec![1, 2]);
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Up, false)));
    app.status.clear();
    dispatch(&mut app, Message::Edit(EditOp::BookmarkNext));
    assert_eq!(app.cur_handle.borrow().cursor.line, 2, "应从行1跳到行2");
    assert!(
        app.status.is_empty(),
        "真实跳转不该回失败提示：{:?}",
        app.status
    );

    // 有书签时清空真的发生；再次清空才是空转并给「还没有书签」。
    dispatch(&mut app, Message::Edit(EditOp::BookmarksClearAll));
    assert!(app.cur_handle.borrow().bookmarked_lines().is_empty());
    app.set_status("哨兵");
    dispatch(&mut app, Message::Edit(EditOp::BookmarksClearAll));
    assert_eq!(
        app.status,
        Key::StNoBookmarks.text(app.lang()),
        "第二次清空必须明确说还没有书签"
    );
}
