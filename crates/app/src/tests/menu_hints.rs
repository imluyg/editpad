//! 菜单快捷键提示必须跟用户重映射后的生效键位走。
//!
//! 改前菜单栏与正文右键菜单把 `Ctrl+S`、`Ctrl+Z`、`F12` 等出厂键写死在
//! 各处 `item_label` 调用里：用户把动作改到别的键后，菜单仍报旧键，而那个
//! 旧键已经按生效表让出；没有默认键、用户自行赋键的动作则始终不显示。
//! 命令面板与设置页早已读 `effective_combos`，菜单是漏掉的同族调用面。
use super::*;
use editpad_core::Key;

fn label_with(app: &Editpad, key: Key, combo: Option<&str>) -> String {
    let mut s = key.text(app.lang()).to_owned();
    if let Some(combo) = combo {
        s.push_str("  ");
        s.push_str(combo);
    }
    s
}

#[test]
fn menu_hints_use_effective_combos_for_defaults_and_keyless_actions() {
    let app = Editpad::default();
    // 已注册默认键：菜单显示的必须就是生效表（含同义键的首个）。
    for (key, action, combo) in [
        (Key::MenuNew, "new_tab", "Ctrl+T"),
        (Key::MenuOpen, "open", "Ctrl+O"),
        (Key::MenuSave, "save", "Ctrl+S"),
        (Key::MenuSaveAll, "save_all", "F10"),
        (Key::MenuReopenClosed, "reopen_closed_tab", "Ctrl+Shift+W"),
        (Key::MenuUndo, "undo", "Ctrl+Z"),
        (Key::MenuRedo, "redo", "Ctrl+Y"),
        (Key::MenuCopy, "copy", "Ctrl+C"),
        (Key::MenuSelectAll, "select_all", "Ctrl+A"),
        (Key::MenuInsertDateTime, "insert_date_time", "F5"),
        (Key::MenuToggleComment, "toggle_line_comment", "Ctrl+Q"),
        (Key::MenuColumnEditor, "column_editor", "F6"),
        (Key::MenuZoomReset, "zoom_reset", "Ctrl+Shift+0"),
        (Key::MenuPreview, "markdown_preview", "Ctrl+H"),
        (Key::HkDelLine, "del_line", "Ctrl+L"),
        (Key::HkDupLine, "dup_line", "Ctrl+D"),
        (Key::HkBookmarkToggle, "bookmark_toggle", "Ctrl+F2"),
        (Key::FifTitle, "find_in_files", "F12"),
    ] {
        assert_eq!(
            app.action_item_label(key, false, action),
            label_with(&app, key, Some(combo)),
            "{action} 默认菜单提示"
        );
    }
    // 没有默认键且用户尚未赋键：不显示任何键位后缀。
    for (key, action) in [
        (Key::MenuMarkHitLines, "mark_hit_lines"),
        (Key::MenuToHalfwidth, "tool_to_halfwidth"),
        (Key::MenuTabFontReset, "tab_font_reset"),
    ] {
        assert_eq!(
            app.action_item_label(key, false, action),
            label_with(&app, key, None),
            "{action} 无键时不许凭空造提示"
        );
    }
}

#[test]
fn menu_hints_follow_remaps_and_new_bindings_in_both_languages() {
    let mut app = Editpad::default();
    // 经生产录键入口改绑，而不是手写最终显示串。
    dispatch(&mut app, Message::HotkeyCaptureStarted("save"));
    dispatch(&mut app, Message::HotkeyCaptureKey("Ctrl+F3".into()));
    // 裸 F 键已有动作（F1 是使用手册）；Ctrl+F 家族除重做的 Ctrl+F2 外空闲，
    // 重映射演练用未占用的 Ctrl+F3。
    dispatch(&mut app, Message::HotkeyCaptureStarted("undo"));
    dispatch(&mut app, Message::HotkeyCaptureKey("Ctrl+F7".into()));
    dispatch(&mut app, Message::HotkeyCaptureStarted("mark_hit_lines"));
    dispatch(&mut app, Message::HotkeyCaptureKey("Ctrl+F8".into()));
    dispatch(&mut app, Message::HotkeyCaptureStarted("tool_to_halfwidth"));
    dispatch(&mut app, Message::HotkeyCaptureKey("Ctrl+F9".into()));
    dispatch(&mut app, Message::HotkeyCaptureStarted("copy_file_path"));
    dispatch(&mut app, Message::HotkeyCaptureKey("Ctrl+F12".into()));
    let save = app.action_item_label(Key::MenuSave, false, "save");
    assert_eq!(save, label_with(&app, Key::MenuSave, Some("Ctrl+F3")));
    assert!(
        !save.contains("Ctrl+S"),
        "旧键已让出，菜单不能再提示：{save:?}"
    );
    assert_eq!(
        app.action_item_label(Key::MenuUndo, false, "undo"),
        label_with(&app, Key::MenuUndo, Some("Ctrl+F7"))
    );
    // 原先没有键、菜单无后缀的动作：赋键后立刻显示。
    assert_eq!(
        app.action_item_label(Key::MenuMarkHitLines, false, "mark_hit_lines"),
        label_with(&app, Key::MenuMarkHitLines, Some("Ctrl+F8"))
    );
    assert_eq!(
        app.action_item_label(Key::MenuToHalfwidth, false, "tool_to_halfwidth"),
        label_with(&app, Key::MenuToHalfwidth, Some("Ctrl+F9"))
    );
    assert_eq!(
        app.action_item_label(Key::TabCopyPath, false, "copy_file_path"),
        label_with(&app, Key::TabCopyPath, Some("Ctrl+F12"))
    );
    // 切换语言只换主标签，生效组合原样保留。
    app.settings.language = editpad_core::Lang::En;
    assert_eq!(
        app.action_item_label(Key::MenuSave, false, "save"),
        label_with(&app, Key::MenuSave, Some("Ctrl+F3"))
    );
    assert!(app
        .action_item_label(Key::MenuSave, false, "save")
        .starts_with("Save  "));
}
