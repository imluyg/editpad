//! 「本页字号重置」的状态栏回声必须与真实发生的事一致。
//!
//! 历史缺陷（B3）：没有本页字号覆盖（本来就跟随全局）的页执行重置时，
//! 旧实现无条件把字号写回全局并报「本页字号已重置为全局默认」——实际没有
//! 任何状态被重置。命令面板与自赋热键走同一个消息，因此这条谎报可达。
use super::*;
use editpad_core::Key;

#[test]
fn reset_font_without_a_page_override_never_claims_it_reset_anything() {
    let mut app = loaded_txt_app();
    assert_eq!(app.tab().font_size_override, None, "夹具：本页没有字号覆盖");
    let global = app.settings.font_size;
    let before = app.cur_handle.borrow().font_size();

    dispatch(&mut app, Message::TabFontSizeReset);

    assert!((app.cur_handle.borrow().font_size() - before).abs() < 0.01);
    assert!(
        !app.status.contains(Key::StTabFontReset.text(app.lang())),
        "无覆盖的页什么都没重置，状态栏不得报「已重置」：{:?}",
        app.status
    );
    assert_eq!(
        app.status,
        format!(
            "{}{global:.0}",
            Key::StTabFontAlreadyGlobal.text(app.lang())
        ),
        "无覆盖时应如实说明仍在跟随全局及其当前字号"
    );

    // 正向对照：真有本页覆盖时仍执行重置，并沿用既有成功回声。
    dispatch(&mut app, Message::TabFontSizeDelta(2.0));
    assert_eq!(
        app.tab().font_size_override,
        Some(global + 2.0),
        "夹具：先造出真实的本页覆盖"
    );
    dispatch(&mut app, Message::TabFontSizeReset);
    assert_eq!(app.tab().font_size_override, None);
    assert!((app.cur_handle.borrow().font_size() - global).abs() < 0.01);
    assert_eq!(
        app.status,
        format!("{}{global:.0}", Key::StTabFontReset.text(app.lang()))
    );

    // 英文界面同样如实措辞，且不得回落到「已重置」；随后在已有覆盖时重置仍用既有成功文案。
    app.settings.language = editpad_core::Lang::En;
    dispatch(&mut app, Message::TabFontSizeReset);
    assert_eq!(
        app.status,
        format!(
            "{}{global:.0}",
            Key::StTabFontAlreadyGlobal.text(editpad_core::Lang::En)
        )
    );
    assert!(app
        .status
        .starts_with("This tab's font size already follows"));
    dispatch(&mut app, Message::TabFontSizeDelta(2.0));
    assert_eq!(app.tab().font_size_override, Some(global + 2.0));
    dispatch(&mut app, Message::TabFontSizeReset);
    assert_eq!(
        app.status,
        format!(
            "{}{global:.0}",
            Key::StTabFontReset.text(editpad_core::Lang::En)
        )
    );
}
