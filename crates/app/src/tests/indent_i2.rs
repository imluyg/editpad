//! M2/I2：可配置缩进接入编辑语义的护栏。
//!
//! 只盯「写空白」的路径：手动 Tab / Shift+Tab、选区块缩进与反缩进、
//! Tab↔空格互转、智能缩进与兜底、列块 Tab、多光标；不测渲染几何（I3）。

use super::*;
use crate::editor::{BlockSel, CursorPos, EditOp, TabSpaceKind};
use editpad_core::settings::{TabBehavior, TAB_WIDTH_AUTO};

fn configured(tag: &str, width: u8, behavior: TabBehavior) -> Editpad {
    let dir = scratch_dir(tag);
    let mut app = Editpad::default();
    app.settings_path_override = Some(dir.join("config.toml"));
    if width != TAB_WIDTH_AUTO {
        dispatch(&mut app, Message::SettingsTabWidthDelta(width as i32));
    }
    match behavior {
        TabBehavior::Auto => {}
        TabBehavior::Tabs => dispatch(&mut app, Message::SettingsTabBehaviorCycled),
        TabBehavior::Spaces => {
            dispatch(&mut app, Message::SettingsTabBehaviorCycled);
            dispatch(&mut app, Message::SettingsTabBehaviorCycled);
        }
    }
    assert_eq!(app.settings.tab_width, width, "夹具自证：宽度 {width}");
    assert_eq!(
        app.settings.tab_behavior, behavior,
        "夹具自证：形态 {behavior:?}"
    );
    app
}

fn set_buffer(app: &mut Editpad, text: &str) {
    let mut ed = app.cur_handle.borrow_mut();
    ed.doc = editpad_core::Document::from_str(text);
    ed.cursor = CursorPos::default();
    ed.anchor = None;
    ed.extra_cursors.clear();
    ed.block_sel = None;
    ed.undo_stack.clear();
    ed.redo_stack.clear();
    ed.typing_run = None;
    ed.typing_run_multi = None;
    ed.saved_baseline = Some(ed.doc.clone());
}

fn doc(app: &Editpad) -> String {
    app.cur_handle.borrow().doc.to_text()
}

fn set_caret(app: &mut Editpad, line: usize, col: usize) {
    let mut ed = app.cur_handle.borrow_mut();
    ed.cursor = CursorPos { line, col };
    ed.anchor = None;
}

fn select(app: &mut Editpad, anchor: CursorPos, cursor: CursorPos) {
    let mut ed = app.cur_handle.borrow_mut();
    ed.anchor = Some(anchor);
    ed.cursor = cursor;
}

fn tab_key(app: &mut Editpad, outdent: bool) {
    dispatch(app, Message::Edit(EditOp::TabKey(outdent)));
}

fn undo(app: &mut Editpad) {
    dispatch(app, Message::Edit(EditOp::Undo));
}

fn redo(app: &mut Editpad) {
    dispatch(app, Message::Edit(EditOp::Redo));
}

#[test]
fn i2_default_auto_keeps_legacy_indent_bytes_and_undo() {
    let mut app = Editpad::default();
    assert_eq!(app.settings.tab_width, TAB_WIDTH_AUTO);
    assert_eq!(app.settings.tab_behavior, TabBehavior::Auto);
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(
            ed.page_tab_width(),
            4,
            "默认自动宽度只用于显示/宽度的生效值 4"
        );
        assert_eq!(ed.page_tab_behavior(), TabBehavior::Auto);
    }

    let original = "ab\ncd\n    ef\n g";
    set_buffer(&mut app, original);
    set_caret(&mut app, 0, 1);
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "a\tb\ncd\n    ef\n g",
        "默认手动 Tab 仍是字面制表符"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 0, col: 2 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), original, "一次撤销回到按键前");
    redo(&mut app);
    assert_eq!(doc(&app), "a\tb\ncd\n    ef\n g");

    set_buffer(&mut app, "ab\ncd\n    ef\n g");
    select(
        &mut app,
        CursorPos { line: 1, col: 0 },
        CursorPos { line: 2, col: 2 },
    );
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "ab\n\tcd\n\t    ef\n g",
        "选区块每行加一个制表符"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 2, col: 3 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), "ab\ncd\n    ef\n g", "整块缩进一次撤销");

    set_buffer(&mut app, "    ef\n g");
    set_caret(&mut app, 0, 4);
    tab_key(&mut app, true);
    assert_eq!(doc(&app), "ef\n g", "默认反缩进仍至多剥 4 个空格");
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 0, col: 0 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), "    ef\n g");

    set_buffer(&mut app, "a\tb\n\tx");
    dispatch(
        &mut app,
        Message::Edit(EditOp::ConvertTabsSpaces(TabSpaceKind::AllTabsToSpaces)),
    );
    assert_eq!(doc(&app), "a   b\n    x", "默认 Tab→空格仍按 4 列制表位");
    undo(&mut app);
    assert_eq!(doc(&app), "a\tb\n\tx");
}

#[test]
fn i2_spaces_two_columns_drive_manual_tab_block_indent_and_outdent() {
    let mut app = configured("i2-spaces-two", 2, TabBehavior::Spaces);
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(ed.page_tab_width(), 2);
        assert_eq!(ed.page_tab_behavior(), TabBehavior::Spaces);
    }
    let original = "ab\ncd\r\n  ef\r\n g\r\nw\r\n\tq";
    set_buffer(&mut app, original);
    set_caret(&mut app, 0, 1);
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "a  b\ncd\r\n  ef\r\n g\r\nw\r\n\tq",
        "显式 2 列空格：单行 Tab 写两个空格，不动 CRLF"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 0, col: 3 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), original, "手动 Tab 一次撤销");
    redo(&mut app);
    assert_eq!(doc(&app), "a  b\ncd\r\n  ef\r\n g\r\nw\r\n\tq");

    let fixture = "\tq\n    x\n   y\n z\nw\n  \n";
    set_buffer(&mut app, fixture);
    select(
        &mut app,
        CursorPos { line: 0, col: 0 },
        CursorPos { line: 5, col: 2 },
    );
    tab_key(&mut app, true);
    assert_eq!(
        doc(&app),
        "q\n  x\n y\nz\nw\n\n",
        "反缩进：已有 \\t 剥一个、4/3/2/1 空格分别至多剥 2 列，空行剥光且保留换行"
    );
    assert_eq!(
        app.cur_handle.borrow().anchor,
        Some(CursorPos { line: 0, col: 0 })
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 5, col: 0 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), fixture, "多行反缩进一次撤销整块");

    set_buffer(&mut app, " z");
    set_caret(&mut app, 0, 2);
    tab_key(&mut app, true);
    assert_eq!(doc(&app), "z", "不足一档的两个空格以下仍退一格");
    undo(&mut app);
    assert_eq!(doc(&app), " z");

    set_buffer(&mut app, "w");
    let undo_before = app.cur_handle.borrow().undo_stack.len();
    tab_key(&mut app, true);
    assert_eq!(doc(&app), "w", "行首无空白时保持 no-op");
    assert_eq!(
        app.cur_handle.borrow().undo_stack.len(),
        undo_before,
        "no-op 不产快照"
    );
}

#[test]
fn i2_selection_indent_covers_crlf_blank_lines_and_line_end_boundaries_once() {
    let mut app = configured("i2-selection-crlf", 2, TabBehavior::Spaces);
    let original = "ab\r\ncd\r\n\r\nef\r\n";
    set_buffer(&mut app, original);
    select(
        &mut app,
        CursorPos { line: 0, col: 1 },
        CursorPos { line: 1, col: 0 },
    );
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "  ab\r\ncd\r\n\r\nef\r\n",
        "选区末点落在下一行行首时，那一行不算触及"
    );
    assert_eq!(
        app.cur_handle.borrow().anchor,
        Some(CursorPos { line: 0, col: 3 })
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 1, col: 0 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), original);

    select(
        &mut app,
        CursorPos { line: 0, col: 1 },
        CursorPos { line: 2, col: 1 },
    );
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "  ab\r\n  cd\r\n  \r\nef\r\n",
        "CRLF 与空白行同样加一档，行尾保持"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 2, col: 3 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), original, "跨行选区缩进仍只占一步撤销");

    set_buffer(&mut app, "    a\n    b\n    c");
    select(
        &mut app,
        CursorPos { line: 0, col: 0 },
        CursorPos { line: 2, col: 4 },
    );
    tab_key(&mut app, true);
    assert_eq!(doc(&app), "  a\n  b\n  c", "跨行选区反缩进一次退 2 列");
    undo(&mut app);
    assert_eq!(doc(&app), "    a\n    b\n    c");
}

#[test]
fn i2_tab_space_conversions_use_effective_width() {
    let mut app = configured("i2-convert", 2, TabBehavior::Spaces);
    let original = "a\tb\n\tx\n    y";
    set_buffer(&mut app, original);
    dispatch(
        &mut app,
        Message::Edit(EditOp::ConvertTabsSpaces(TabSpaceKind::AllTabsToSpaces)),
    );
    assert_eq!(doc(&app), "a b\n  x\n    y", "全部 Tab→空格按 2 列落点");
    undo(&mut app);
    assert_eq!(doc(&app), original, "转换命令一次撤销");

    set_buffer(&mut app, "\ta\n\tb");
    dispatch(
        &mut app,
        Message::Edit(EditOp::ConvertTabsSpaces(TabSpaceKind::LeadingTabsToSpaces)),
    );
    assert_eq!(doc(&app), "  a\n  b", "行首 Tab→空格按 2 列");
    undo(&mut app);
    assert_eq!(doc(&app), "\ta\n\tb");

    set_buffer(&mut app, "    x\n  y\n x");
    dispatch(
        &mut app,
        Message::Edit(EditOp::ConvertTabsSpaces(TabSpaceKind::LeadingSpacesToTabs)),
    );
    assert_eq!(
        doc(&app),
        "\t\tx\n\ty\n x",
        "行首空格→Tab：满 2 列才收拢，不足不动"
    );
    undo(&mut app);
    assert_eq!(doc(&app), "    x\n  y\n x");
}

#[test]
fn i2_smart_enter_and_outdent_follow_explicit_shape_while_auto_keeps_inference() {
    // 显式空格：Python 块头后即使文档用制表符缩进，也写 2 个空格。
    let mut app = configured("i2-smart-spaces", 2, TabBehavior::Spaces);
    dispatch(&mut app, Message::SettingsSmartIndentToggled(true));
    app.cur_handle.borrow_mut().set_language(Some("py"));
    let original = "def f():\n\tpass";
    set_buffer(&mut app, original);
    set_caret(&mut app, 0, 8);
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(
        doc(&app),
        "def f():\n  \n\tpass",
        "显式 2 列空格形态压过文档的制表符风格"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 1, col: 2 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), original, "换行与补的那一档仍是一步撤销");

    // 开了 smart_indent 后 Shift+Tab 也必须听显式形态的 2 列，而不是文档步长。
    set_buffer(&mut app, "def f():\n    pass");
    set_caret(&mut app, 1, 6);
    tab_key(&mut app, true);
    assert_eq!(
        doc(&app),
        "def f():\n  pass",
        "显式空格形态下 Shift+Tab 至多退 2 列"
    );
    undo(&mut app);
    assert_eq!(doc(&app), "def f():\n    pass");

    // 显式制表符：新一档写 \t，即使文档用空格；既有空格反缩进仍按生效宽度至多剥。
    let mut app = configured("i2-smart-tabs", 4, TabBehavior::Tabs);
    dispatch(&mut app, Message::SettingsSmartIndentToggled(true));
    app.cur_handle.borrow_mut().set_language(Some("py"));
    set_buffer(&mut app, "    if x:\n\tpass");
    set_caret(&mut app, 0, 9);
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(
        doc(&app),
        "    if x:\n    \t\n\tpass",
        "显式制表符形态压过文档空格风格，新档写一个 Tab"
    );
    undo(&mut app);
    set_buffer(&mut app, "    x\n\t  y");
    set_caret(&mut app, 0, 5);
    tab_key(&mut app, true);
    assert_eq!(
        doc(&app),
        "x\n\t  y",
        "显式制表符形态下，空格行仍按生效宽度 4 至多剥 4 个"
    );
    undo(&mut app);
    set_caret(&mut app, 1, 3);
    tab_key(&mut app, true);
    assert_eq!(doc(&app), "    x\n  y", "制表符整体剥一层后保留行内空格");

    // 自动形态：文档有 2 格证据时，显式宽度 8 不得抢走推断。
    let mut app = configured("i2-smart-auto-infer", 8, TabBehavior::Auto);
    dispatch(&mut app, Message::SettingsSmartIndentToggled(true));
    app.cur_handle.borrow_mut().set_language(Some("py"));
    set_buffer(&mut app, "def f():\n  pass");
    set_caret(&mut app, 0, 8);
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(
        doc(&app),
        "def f():\n  \n  pass",
        "自动形态仍沿用文档自己的 2 格步长"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 1, col: 2 }
    );

    // 自动形态无文档证据：兜底一档取显式宽度（这里是 3），回车与反缩进同一把尺。
    let mut app = configured("i2-smart-auto-fallback", 3, TabBehavior::Auto);
    dispatch(&mut app, Message::SettingsSmartIndentToggled(true));
    app.cur_handle.borrow_mut().set_language(Some("py"));
    set_buffer(&mut app, "def f():");
    set_caret(&mut app, 0, 8);
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(
        doc(&app),
        "def f():\n   ",
        "自动形态无证据时以显式宽度 3 兜底"
    );
    tab_key(&mut app, true);
    assert_eq!(
        doc(&app),
        "def f():\n",
        "反缩进与回车用同一份兜底宽度，一次退净 3 格"
    );
    undo(&mut app);
    assert_eq!(doc(&app), "def f():\n   ");
    undo(&mut app);
    assert_eq!(doc(&app), "def f():");
}

#[test]
fn i2_column_block_tab_and_outdent_use_page_indent_unit() {
    let mut app = configured("i2-column-block", 2, TabBehavior::Spaces);
    let original = "aa\nbb\ncc";
    set_buffer(&mut app, original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.block_sel = Some(BlockSel {
            anchor: CursorPos { line: 0, col: 0 },
            head: CursorPos { line: 1, col: 1 },
        });
        assert!(ed.has_block(), "夹具自证：列块成立");
    }
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "  a\n  b\ncc",
        "列块态 Tab：按生效的空格单位逐行填入，不是字面 Tab"
    );
    assert!(
        !app.cur_handle.borrow().has_block(),
        "与既有口径一致：填入后块消费掉"
    );
    undo(&mut app);
    assert_eq!(doc(&app), original, "列块插入一格撤销回原文");

    let original = "    a\n  b\n c\n    d";
    set_buffer(&mut app, original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.block_sel = Some(BlockSel {
            anchor: CursorPos { line: 0, col: 2 },
            head: CursorPos { line: 2, col: 4 },
        });
        ed.cursor = CursorPos { line: 2, col: 2 };
    }
    tab_key(&mut app, true);
    assert_eq!(
        doc(&app),
        "  a\nb\nc\n    d",
        "列块态 Shift+Tab：块跨的每行各退至多 2 列，块外行不动"
    );
    assert!(!app.cur_handle.borrow().has_block());
    undo(&mut app);
    assert_eq!(doc(&app), original, "列块反缩进一格撤销回原文");
}

#[test]
fn i2_multi_cursor_tab_indents_every_cursor_once_and_keeps_cursors() {
    let mut app = configured("i2-multi-insert", 2, TabBehavior::Spaces);
    let original = "a\nb\n  c";
    set_buffer(&mut app, original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.cursor = CursorPos { line: 0, col: 1 };
        assert!(ed.toggle_extra_cursor(CursorPos { line: 1, col: 1 }));
        assert!(ed.toggle_extra_cursor(CursorPos { line: 2, col: 3 }));
        assert!(ed.has_multi(), "夹具自证：两条附加光标");
    }
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "a  \nb  \n  c  ",
        "多光标无选区时每个光标各写入 2 个空格"
    );
    {
        let ed = app.cur_handle.borrow();
        assert!(ed.has_multi(), "Tab 后多光标集合必须保留");
        assert_eq!(ed.cursor, CursorPos { line: 0, col: 3 });
        let mut extras: Vec<CursorPos> = ed.extra_cursors.iter().map(|e| e.cursor).collect();
        extras.sort_by_key(|p| (p.line, p.col));
        assert_eq!(
            extras,
            vec![CursorPos { line: 1, col: 3 }, CursorPos { line: 2, col: 5 }]
        );
    }
    undo(&mut app);
    assert_eq!(doc(&app), original, "多光标 Tab 一个手势只占一步撤销");
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(ed.cursor, CursorPos { line: 0, col: 1 });
        let mut extras: Vec<CursorPos> = ed.extra_cursors.iter().map(|e| e.cursor).collect();
        extras.sort_by_key(|p| (p.line, p.col));
        assert_eq!(
            extras,
            vec![CursorPos { line: 1, col: 1 }, CursorPos { line: 2, col: 3 }],
            "撤销同时恢复多光标落点"
        );
    }
    redo(&mut app);
    assert_eq!(doc(&app), "a  \nb  \n  c  ", "重做恢复整批插入");
    assert!(app.cur_handle.borrow().has_multi());
}

#[test]
fn i2_multi_cursor_shift_tab_and_selection_tab_operate_on_line_union_once() {
    // Shift+Tab：每个光标所在行各退一档，列随剥除量平移，一步撤销。
    let mut app = configured("i2-multi-outdent", 2, TabBehavior::Spaces);
    let original = "  a\n    b\n c";
    set_buffer(&mut app, original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.cursor = CursorPos { line: 0, col: 3 };
        assert!(ed.toggle_extra_cursor(CursorPos { line: 1, col: 5 }));
    }
    tab_key(&mut app, true);
    assert_eq!(doc(&app), "a\n  b\n c", "多光标反缩进作用于每个光标所在行");
    {
        let ed = app.cur_handle.borrow();
        assert!(ed.has_multi());
        assert_eq!(ed.cursor, CursorPos { line: 0, col: 1 });
        assert_eq!(ed.extra_cursors[0].cursor, CursorPos { line: 1, col: 3 });
    }
    undo(&mut app);
    assert_eq!(doc(&app), original, "多光标反缩进一步撤销正文与光标");
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(ed.cursor, CursorPos { line: 0, col: 3 });
        assert_eq!(ed.extra_cursors[0].cursor, CursorPos { line: 1, col: 5 });
    }

    // 带选区的多光标 Tab：对每个光标触及的行取并集缩进，不把选区替换成空白。
    let mut app = configured("i2-multi-selection", 2, TabBehavior::Spaces);
    let original = "a\nb\nc\nd";
    set_buffer(&mut app, original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(CursorPos { line: 0, col: 0 });
        ed.cursor = CursorPos { line: 1, col: 0 };
        assert!(ed.toggle_extra_cursor(CursorPos { line: 2, col: 1 }));
        ed.extra_cursors[0].anchor = Some(CursorPos { line: 2, col: 0 });
    }
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "  a\nb\n  c\nd",
        "各光标选区触及的行并集各加 2 个空格"
    );
    {
        let ed = app.cur_handle.borrow();
        assert!(ed.has_multi(), "带选区多光标 Tab 后集合保留");
        assert_eq!(
            ed.anchor,
            Some(CursorPos { line: 0, col: 0 }),
            "列 0 的锚点保持列 0（与单光标同口径）"
        );
        assert_eq!(
            ed.extra_cursors[0].anchor,
            Some(CursorPos { line: 2, col: 0 }),
            "列 0 的附加选区锚点保持列 0"
        );
        assert_eq!(ed.extra_cursors[0].cursor, CursorPos { line: 2, col: 3 });
    }
    undo(&mut app);
    assert_eq!(doc(&app), original, "带选区多光标缩进仍是一步撤销");
}

#[test]
fn i2_settings_change_reaches_existing_and_new_tabs_without_touching_documents_or_history() {
    let dir = scratch_dir("i2-propagate");
    let config = dir.join("config.toml");
    let mut app = Editpad::default();
    app.settings_path_override = Some(config.clone());
    set_buffer(&mut app, "first");
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs.len(), 2);
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("second".to_owned())),
    );
    let before = app
        .tabs
        .iter()
        .map(|tab| {
            let ed = tab.editor.borrow();
            (
                ed.doc.to_text(),
                ed.undo_stack.len(),
                ed.redo_stack.len(),
                ed.page_tab_width(),
                ed.page_tab_behavior(),
            )
        })
        .collect::<Vec<_>>();
    let versions: Vec<u64> = app.tabs.iter().map(|tab| tab.version).collect();
    let dirty: Vec<bool> = app.tabs.iter().map(|tab| tab.dirty).collect();
    assert_eq!(before[0].3, 4);
    assert_eq!(before[1].0, "second");

    dispatch(&mut app, Message::SettingsTabWidthDelta(3));
    dispatch(&mut app, Message::SettingsTabBehaviorCycled);
    dispatch(&mut app, Message::SettingsTabBehaviorCycled);
    assert_eq!(app.settings.tab_width, 3);
    assert_eq!(app.settings.tab_behavior, TabBehavior::Spaces);
    for (tab, old) in app.tabs.iter().zip(before.iter()) {
        let ed = tab.editor.borrow();
        assert_eq!(ed.page_tab_width(), 3, "每个已开页面都收到新宽度");
        assert_eq!(
            ed.page_tab_behavior(),
            TabBehavior::Spaces,
            "每个已开页面都收到新形态"
        );
        assert_eq!(ed.doc.to_text(), old.0, "改设置不得动正文");
        assert_eq!(ed.undo_stack.len(), old.1, "改设置不得进撤销栈");
        assert_eq!(ed.redo_stack.len(), old.2);
    }
    assert_eq!(
        app.tabs.iter().map(|tab| tab.version).collect::<Vec<_>>(),
        versions,
        "版本号不变"
    );
    assert_eq!(
        app.tabs.iter().map(|tab| tab.dirty).collect::<Vec<_>>(),
        dirty,
        "脏标记不变"
    );
    let loaded = editpad_core::Settings::load_from(&config);
    assert_eq!(loaded.tab_width, 3);
    assert_eq!(loaded.tab_behavior, TabBehavior::Spaces);

    // 活动页（第二页）立即按新的 3 列空格生效。
    assert_eq!(app.active_tab, 1);
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "second   ",
        "已开页面改设置后立刻按 3 列空格写 Tab"
    );

    // 新建页（fresh_tab）继承同一份页面生效值。
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs.len(), 3);
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(ed.page_tab_width(), 3, "新建页必须继承宽度");
        assert_eq!(
            ed.page_tab_behavior(),
            TabBehavior::Spaces,
            "新建页必须继承形态"
        );
    }
    set_caret(&mut app, 0, 0);
    tab_key(&mut app, false);
    assert_eq!(doc(&app), "   ");
}

#[test]
fn i2_tabs_behavior_writes_tabs_and_ignores_document_space_style() {
    let mut app = configured("i2-tabs-behavior", 2, TabBehavior::Tabs);
    let original = "    x\nab";
    set_buffer(&mut app, original);
    select(
        &mut app,
        CursorPos { line: 0, col: 0 },
        CursorPos { line: 0, col: 4 },
    );
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "\t    x\nab",
        "显式制表符形态：选区块缩进写一个 \\t，不是宽度个空格"
    );
    undo(&mut app);
    assert_eq!(doc(&app), original);
    set_caret(&mut app, 1, 1);
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "    x\na\tb",
        "显式制表符形态：手动 Tab 写一个字面制表符"
    );
    undo(&mut app);
    assert_eq!(doc(&app), original);
    // 宽度仍决定既有 Tab 的显示列与转换落点：2 列下 a\tb 只补 1 个空格。
    set_buffer(&mut app, "a\tb");
    dispatch(
        &mut app,
        Message::Edit(EditOp::ConvertTabsSpaces(TabSpaceKind::AllTabsToSpaces)),
    );
    assert_eq!(doc(&app), "a b", "形态为制表符不改变宽度对转换落点的作用");
}

#[test]
fn i2_enter_on_plain_auto_and_explicit_spaces_keeps_plain_line_break_shape() {
    // 非智能回车（默认 smart_indent 关）不吃宽度/形态：只抄当前行行首空白，行尾不补空格。
    let mut app = configured("i2-plain-enter", 2, TabBehavior::Spaces);
    let original = "  ab";
    set_buffer(&mut app, original);
    set_caret(&mut app, 0, 4);
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(
        doc(&app),
        "  ab\n  ",
        "普通回车沿用现行口径：只抄原有行首空白"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 1, col: 2 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), original);
    let mut plain = Editpad::default();
    set_buffer(&mut plain, "ab");
    set_caret(&mut plain, 0, 2);
    dispatch(&mut plain, Message::Edit(EditOp::Enter));
    assert_eq!(doc(&plain), "ab\n", "默认纯回车不变");
    redo(&mut plain);
    assert_eq!(doc(&plain), "ab\n");
    assert_eq!(
        plain.cur_handle.borrow().cursor,
        CursorPos { line: 1, col: 0 }
    );
}

#[test]
fn i2_tab_inside_an_auto_completed_pair_uses_the_page_space_unit() {
    let mut app = configured("i2-auto-pair-tab", 2, TabBehavior::Spaces);
    dispatch(&mut app, Message::SettingsAutoPairToggled(true));
    set_buffer(&mut app, "");
    set_caret(&mut app, 0, 0);
    dispatch(&mut app, Message::Edit(EditOp::TypedPair('(')));
    assert_eq!(doc(&app), "()", "前提：自动补对只写括号，不额外发明空白");
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 0, col: 1 }
    );
    tab_key(&mut app, false);
    assert_eq!(
        doc(&app),
        "(  )",
        "补对光标停在中间时，Tab 仍按本页 2 列空格写一档"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        CursorPos { line: 0, col: 3 }
    );
    undo(&mut app);
    assert_eq!(doc(&app), "()");
    undo(&mut app);
    assert_eq!(doc(&app), "", "补对与手工 Tab 各自可撤");
}
