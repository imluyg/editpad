//! 本页自动换行的三态循环必须在状态栏说清落到哪一档。
//!
//! 历史缺陷（B3 后半）：命令面板与可自赋热键的 `tab_wrap_override` 都发
//! `TabWrapOverrideToggled`，三态循环只改内部状态与菜单项的勾，状态栏一字不出；
//! 用户按完命令没有任何可见回声，分不清此刻是跟随全局、强制开还是强制关。
use super::*;
use editpad_core::{Key, Lang};

fn assert_mode(app: &Editpad, expected: Option<bool>, expected_status: String) {
    assert_eq!(app.tab().wrap_override, expected, "三态落点");
    assert_eq!(
        app.cur_handle.borrow().wrap_enabled(),
        expected.unwrap_or(app.settings.word_wrap),
        "生效折行状态必须等于覆盖值或全局值"
    );
    assert_eq!(app.status, expected_status, "状态栏回声要对应刚落入的一档");
}

#[test]
fn wrapping_override_cycle_reports_each_new_mode_in_both_languages() {
    let mut app = loaded_txt_app();
    // 全局开/关只改「跟随全局」时的有效值，不改变三态自身。
    dispatch(&mut app, Message::SettingsWordWrapToggled(true));
    let zh = app.lang();

    dispatch(&mut app, Message::TabWrapOverrideToggled);
    assert_mode(&app, Some(true), Key::MenuTabWrapOn.text(zh).to_owned());

    dispatch(&mut app, Message::TabWrapOverrideToggled);
    assert_mode(&app, Some(false), Key::MenuTabWrapOff.text(zh).to_owned());

    // 回到跟随全局：虽与上一档「关」不同，但全局是开，真正生效状态随之翻回开。
    dispatch(&mut app, Message::TabWrapOverrideToggled);
    assert_mode(&app, None, Key::MenuTabWrapFollow.text(zh).to_owned());

    // 英文界面使用英文文案，完整再走一轮三档。
    app.settings.language = Lang::En;
    dispatch(&mut app, Message::TabWrapOverrideToggled);
    assert_mode(
        &app,
        Some(true),
        Key::MenuTabWrapOn.text(Lang::En).to_owned(),
    );
    dispatch(&mut app, Message::TabWrapOverrideToggled);
    assert_mode(
        &app,
        Some(false),
        Key::MenuTabWrapOff.text(Lang::En).to_owned(),
    );
    dispatch(&mut app, Message::TabWrapOverrideToggled);
    assert_mode(&app, None, Key::MenuTabWrapFollow.text(Lang::En).to_owned());
    assert!(!app
        .status
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
}
