use super::*;

// ---------- P8 AltGr ----------

#[test]
fn altgr_character_falls_through_to_text_insert() {
    use iced::keyboard::{self, key::Named};
    let altgr = keyboard::Modifiers::CTRL | keyboard::Modifiers::ALT;

    // 德语布局 @ = AltGr+Q：winit 上报 Ctrl+Alt + 字符 q/@，
    // 不得落入 Ctrl 快捷键分支被吞，必须按普通文本插入
    let at = keyboard::Key::Character("@".into());
    assert!(matches!(
        handle_key_defaults(at, altgr),
        Some(Message::Edit(EditOp::InsertText(t))) if t == "@"
    ));

    let q = keyboard::Key::Character("q".into());
    assert!(matches!(
        handle_key_defaults(q, altgr),
        Some(Message::Edit(EditOp::InsertText(t))) if t == "q"
    ));

    // 纯 Ctrl 的快捷键行为不受影响
    let ctrl = keyboard::Modifiers::CTRL;
    let o = keyboard::Key::Character("O".into());
    assert!(matches!(
        handle_key_defaults(o, ctrl),
        Some(Message::OpenRequested)
    ));

    // Ctrl+不可组合字符仍返回 None（不插入）。P129 后 26 个字母与数字
    // 全部入注册表（e 已是命令面板），探针改用组合键白名单外的字符——
    // combo_string 返回 None → 按键放行
    // ⚠️ P313 起 `-` 已进白名单（Ctrl+- = 缩小字号），探针换成 `%`；
    // 下面紧跟着断 `-` 确实被接管——否则"换探针"就成了把回归藏起来
    let pct = keyboard::Key::Character("%".into());
    assert!(handle_key_defaults(pct, ctrl).is_none());
    let dash = keyboard::Key::Character("-".into());
    assert!(matches!(
        handle_key_defaults(dash, ctrl),
        Some(Message::FontSizeDelta(_))
    ));

    // Shift+字符（无 Ctrl）照常插入
    let bang = keyboard::Key::Character("!".into());
    assert!(matches!(
        handle_key_defaults(bang, keyboard::Modifiers::SHIFT),
        Some(Message::Edit(EditOp::InsertText(t))) if t == "!"
    ));
    let _ = Named::Tab; // 保持 import 使用
}

// ---------- P4 剪贴板 ----------

#[test]
fn ctrl_c_x_v_map_to_clipboard_messages() {
    use iced::keyboard::{self, key::Named};
    let ctrl = keyboard::Modifiers::CTRL;
    let _ = Named::Tab;

    for (letter, expected) in [
        ("c", "copy"),
        ("x", "cut"),
        ("v", "paste"),
        ("C", "copy"), // 大写（Shift 同按）也走同一快捷键
    ] {
        let key = keyboard::Key::Character(letter.into());
        let message = handle_key_defaults(key, ctrl).expect("应产生消息");
        let ok = matches!(
            (&message, expected),
            (Message::CopyRequested, "copy")
                | (Message::CutRequested, "cut")
                | (Message::PasteRequested, "paste")
        );
        assert!(ok, "{letter} 应映射到剪贴板消息，实际 {message:?}");
    }
}

#[test]
fn pasted_text_enters_document_as_dominant_eol() {
    // P9：粘贴不再在 app 层预归一；insert_str 按文档主导行尾统一改写。
    // CRLF 文档进来什么行尾都落成 \r\n，LF 文档落成 \n（与旧版行为一致）。
    let mut crlf = crate::editor::EditorCore::default();
    crlf.reset_document(editpad_core::Document::from_str("a\r\nb"));
    crlf.cursor = crate::editor::CursorPos { line: 1, col: 1 }; // 文末
    crlf.insert_str("x\r\ny\rz");
    assert_eq!(crlf.doc.to_text(), "a\r\nbx\r\ny\r\nz");

    let mut lf = crate::editor::EditorCore::default();
    lf.insert_str("x\r\ny\rz");
    assert_eq!(lf.doc.to_text(), "x\ny\nz");
}

// ---------- P24/P25 手测反馈修复 ----------

#[test]
fn untitled_tabs_get_unique_sequential_names() {
    let mut app = Editpad::default();
    // 初始页即「未命名1」
    assert_eq!(app.tab().base_name_in(editpad_core::Lang::ZhCn), "未命名1");
    assert_eq!(app.title(), "未命名1 - Editpad");

    // 连开两页：未命名2、未命名3，全局唯一
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::NewTab);
    let names: Vec<String> = app
        .tabs
        .iter()
        .map(|t| t.base_name_in(editpad_core::Lang::ZhCn))
        .collect();
    assert_eq!(names, vec!["未命名1", "未命名2", "未命名3"]);

    // 置脏前缀进标签名但不进 title 的基础名判断之外重复
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app
        .tab()
        .display_name_in(editpad_core::Lang::ZhCn)
        .starts_with("● 未命名"));
}

#[test]
fn closed_untitled_numbers_are_reused_and_saving_clears_them() {
    let mut app = Editpad::default();

    // P168 最小空闲复用：关闭「未命名2」后新建，重新拿「未命名2」
    // （旧口径全局单调不复用，序号只增不减——用户复报关 3 出 4、
    // 关 4 出 5 的爬梯）
    dispatch(&mut app, Message::NewTab);
    assert_eq!(
        app.tabs[1].base_name_in(editpad_core::Lang::ZhCn),
        "未命名2"
    );
    app.set_active_tab(1);
    dispatch(&mut app, Message::CloseTabRequest);
    assert_eq!(app.tabs.len(), 1);

    dispatch(&mut app, Message::NewTab);
    assert_eq!(
        app.tabs[1].base_name_in(editpad_core::Lang::ZhCn),
        "未命名2",
        "腾出的号码立即复用"
    );

    // 中段空洞优先填补：开 3 个页关掉中间的 2，新页拿 2 而非 4
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::NewTab);
    assert_eq!(
        app.tabs[2].base_name_in(editpad_core::Lang::ZhCn),
        "未命名3"
    );
    assert_eq!(
        app.tabs[3].base_name_in(editpad_core::Lang::ZhCn),
        "未命名4"
    );
    app.set_active_tab(2); // 激活中间页「未命名3」
    dispatch(&mut app, Message::CloseTabRequest);
    dispatch(&mut app, Message::NewTab);
    assert_eq!(
        app.tabs
            .last()
            .unwrap()
            .base_name_in(editpad_core::Lang::ZhCn),
        "未命名3",
        "优先填补最小空洞"
    );

    // 另存为转正后序号清除，标签显示真实文件名
    // （P349：归属改到**落盘成功**那一步提交，所以这里补一条成功回报）
    app.set_active_tab(1);
    let origin = app.tabs[1].id;
    dispatch(
        &mut app,
        Message::SaveTargetChosen(origin, Some(PathBuf::from("C:/x/real.txt"))),
    );
    assert!(app.busy, "夹具前提：另存为起了一次写盘");
    assert_eq!(
        app.tabs[1].untitled_num,
        Some(2),
        "在途期间序号与标签仍是未命名"
    );
    let v = app.tabs[1].version;
    dispatch(
        &mut app,
        Message::Saved(origin, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert_eq!(
        app.tabs[1].path.as_deref(),
        Some(Path::new("C:/x/real.txt"))
    );
    assert_eq!(app.tabs[1].untitled_num, None);
    assert_eq!(
        app.tabs[1].base_name_in(editpad_core::Lang::ZhCn),
        "real.txt"
    );

    // 加载真实文件同样清除序号（Loaded 路径）
    let mut app2 = Editpad::default();
    dispatch(&mut app2, Message::FileDropped(PathBuf::from("C:/r/a.md")));
    let seq = app2.job_seq;
    dispatch(
        &mut app2,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("x"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app2.tabs[0].untitled_num, None);
    assert_eq!(app2.tabs[0].base_name_in(editpad_core::Lang::ZhCn), "a.md");
}

#[test]
fn english_ui_names_tab_and_window_title_untitled() {
    // P168：英文界面下标签条与窗口标题必须用 UntitledN——此前
    // 页签名取值硬编码中文，状态栏/重命名占位已是
    // UntitledN 而标签/标题仍是「未命名N」，同屏混排（用户复报）
    let mut app = Editpad::default();
    dispatch(&mut app, Message::LanguageToggled);
    assert_eq!(app.lang(), editpad_core::Lang::En, "zh→en 循环切换");

    assert!(
        app.title().contains("Untitled1"),
        "窗口标题应为英文，实际 {}",
        app.title()
    );
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs[1].base_name_in(app.lang()), "Untitled2");
    assert!(
        !app.tabs[1].base_name_in(app.lang()).contains("未命名"),
        "英文界面下标签名不得混入中文占位名"
    );
}

#[test]
fn tab_keymap_new_next_close() {
    use iced::keyboard::{self};
    let ctrl = keyboard::Modifiers::CTRL;

    assert!(matches!(
        handle_key_defaults(keyboard::Key::Character("t".into()), ctrl),
        Some(Message::NewTab)
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Character("w".into()), ctrl),
        Some(Message::CloseTabRequest)
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::Tab), ctrl),
        Some(Message::SwitchTabNext)
    ));
    // 上一标签页：Ctrl+Shift+Tab（与 next 互逆）
    let ctrl_shift = ctrl | keyboard::Modifiers::SHIFT;
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::Tab), ctrl_shift),
        Some(Message::SwitchTabPrev)
    ));
}

#[test]
fn find_navigation_f3_family_and_prev_tab_cycle() {
    use iced::keyboard::{self};
    let none = keyboard::Modifiers::empty();
    let shift = keyboard::Modifiers::SHIFT;

    // F3 家族（裸功能键通道）映射查找导航
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::F3), none),
        Some(Message::FindNext)
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::F3), shift),
        Some(Message::FindPrev)
    ));

    // SwitchTabPrev 循环切换：3 页时从页 0 反向切到最后一页
    //（app_with_tabs 创建后活动页在最后一页，先切回页 0）
    let mut app = app_with_tabs(3);
    dispatch(&mut app, Message::SwitchTab(0));
    assert_eq!(app.active_tab, 0);
    dispatch(&mut app, Message::SwitchTabPrev);
    assert_eq!(app.active_tab, 2, "从页 0 反向应回绕到最后一页");
    dispatch(&mut app, Message::SwitchTabNext);
    assert_eq!(app.active_tab, 0, "正向切回页 0");
}

// ---------- P38 撤销回基线清脏 ----------

#[test]
fn undo_back_to_saved_content_clears_dirty_and_redo_restores() {
    let mut app = loaded_txt_app();
    assert!(!app.tab().dirty);

    // 基线之后编辑置脏 → 自动保存成功落盘 → 当前内容成为磁盘内容
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    assert!(app.tab().dirty);
    let v = app.tab().version;
    let tid = app.tabs[0].id;
    dispatch_tab_autosaved(
        &mut app,
        tid,
        v,
        PathBuf::from("C:/doc/note.txt"),
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );
    assert!(!app.tab().dirty);

    // 再编辑后撤销：内容恰好回到磁盘版本 → dirty 如实回清。
    // 注意先移动光标打断 P37 打字组——否则「?」并入上一组，
    // 一次撤销会直接退回基线之前（那时保持置脏才是正确行为）
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::Right, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::InsertText("?".into())));
    assert!(app.tab().dirty);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(
        !app.tab().dirty,
        "撤销回已保存内容必须回清 dirty（旧实现保持置脏）"
    );
    assert!(!app.any_dirty(), "单页应用：聚合口径同样干净");

    // 重做离开基线 → 重新置脏；再撤又回清
    dispatch(&mut app, Message::Edit(EditOp::Redo));
    assert!(app.tab().dirty, "重做到未保存状态必须重新置脏");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(!app.tab().dirty);
}

#[test]
fn untitled_page_undo_to_blank_clears_dirty() {
    let mut app = Editpad::default();
    // 未命名页的基线 = 初始空白：打字置脏，退净即安全可关
    dispatch(&mut app, Message::Edit(EditOp::InsertText("草稿".into())));
    assert!(app.any_dirty());
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(!app.any_dirty(), "撤销回空白的未命名页不应再拦截关窗");
    assert_eq!(app.tabs.len(), 1);

    // 部分撤销仍视为有未保存内容：两步输入只退一步
    let mut app2 = Editpad::default();
    dispatch(&mut app2, Message::Edit(EditOp::InsertText("a".into())));
    dispatch(&mut app2, Message::Edit(EditOp::InsertText("\n".into()))); // 换行独立成组
    dispatch(&mut app2, Message::Edit(EditOp::Undo));
    assert_eq!(app2.cur_handle.borrow().doc.to_text(), "a");
    assert!(app2.any_dirty(), "\"a\" 从未落盘，必须保持置脏");
}

#[test]
fn noop_backspace_delete_do_not_dirty_clean_tabs() {
    // 空操作的退格/前向删除不算编辑：干净文件在原点按 Backspace、
    // 末尾按 Delete 不得置脏、不得排队自动保存重写磁盘。
    let mut app = loaded_txt_app();
    app.settings.autosave_enabled = true;
    assert!(!app.tab().dirty);
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::DocStart, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::Backspace));
    assert!(!app.tab().dirty, "原点 Backspace 是空操作");
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::DocEnd, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::Delete));
    assert!(!app.tab().dirty, "文档末尾 Delete 是空操作");
    assert!(!app.tabs[0].autosave_inflight, "空操作不得排队自动保存");
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "base");

    // 真删除仍照常置脏并排队自动保存（退格吃掉末尾字符）
    dispatch(&mut app, Message::Edit(EditOp::Backspace));
    assert!(app.tab().dirty, "真实删除必须置脏");
    assert!(app.tabs[0].autosave_inflight, "真实编辑应排队自动保存");
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "bas");
}

#[test]
fn tab_key_maps_to_smart_indent_op() {
    // P121：无选区 Tab 仍插入真实制表符（语义收进 EditOp::TabKey，
    // 由 indent_touched_lines 兜底；显示层展开见 editor.rs）
    use iced::keyboard::{self, key::Named};
    let message = handle_key_defaults(
        keyboard::Key::Named(Named::Tab),
        keyboard::Modifiers::empty(),
    )
    .expect("Tab 应产生编辑消息");
    assert!(matches!(message, Message::Edit(EditOp::TabKey(false))));
}

#[test]
fn line_op_hotkeys_dispatch_to_edit_ops() {
    // 第 57 轮行操作：组合键 → EditOp 映射抽样（全量覆盖见注册表
    // 分发一致性测试 hotkey_actions_all_dispatch_through_handle_key）
    use iced::keyboard::{self, Modifiers};
    let msg = handle_key_defaults(keyboard::Key::Character("d".into()), Modifiers::CTRL)
        .expect("Ctrl+D 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::DuplicateLines)));
    let msg = handle_key_defaults(keyboard::Key::Character("l".into()), Modifiers::CTRL)
        .expect("Ctrl+L 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::DeleteLines)));
    let msg = handle_key_defaults(
        keyboard::Key::Named(iced::keyboard::key::Named::ArrowUp),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+Up 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::MoveLinesUp)));
    let msg = handle_key_defaults(
        keyboard::Key::Named(iced::keyboard::key::Named::ArrowDown),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+Down 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::MoveLinesDown)));
    // 第 58 轮：大小写转换与行首尾清理（默认键与主流编辑器对齐的 U 系 +
    // 助记 T/L/B；全量覆盖仍由 hotkey_actions_all_dispatch_through_handle_key）
    let msg = handle_key_defaults(
        keyboard::Key::Character("u".into()),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+U 应产生编辑消息");
    assert!(matches!(
        msg,
        Message::Edit(EditOp::ConvertCase(CaseKind::Upper))
    ));
    let msg = handle_key_defaults(keyboard::Key::Character("u".into()), Modifiers::CTRL)
        .expect("Ctrl+U 应产生编辑消息");
    assert!(matches!(
        msg,
        Message::Edit(EditOp::ConvertCase(CaseKind::Lower))
    ));
    for (ch, mode, combo) in [
        ("t", TrimMode::Trailing, "Ctrl+Shift+T"),
        ("l", TrimMode::Leading, "Ctrl+Shift+L"),
        ("b", TrimMode::Both, "Ctrl+Shift+B"),
    ] {
        let msg = handle_key_defaults(
            keyboard::Key::Character(ch.into()),
            Modifiers::CTRL | Modifiers::SHIFT,
        )
        .unwrap_or_else(|| panic!("{combo} 应产生编辑消息"));
        assert!(
            matches!(msg, Message::Edit(EditOp::TrimLines(m)) if m == mode),
            "{combo} 映射到错误的清理模式"
        );
    }
    // 第 59 轮：行排序与去重（S/D=升/降序助记，K=去重；全量覆盖仍由
    // hotkey_actions_all_dispatch_through_handle_key）
    for (ch, order, combo) in [
        ("s", SortOrder::Ascending, "Ctrl+Shift+S"),
        ("d", SortOrder::Descending, "Ctrl+Shift+D"),
    ] {
        let msg = handle_key_defaults(
            keyboard::Key::Character(ch.into()),
            Modifiers::CTRL | Modifiers::SHIFT,
        )
        .unwrap_or_else(|| panic!("{combo} 应产生编辑消息"));
        assert!(
            matches!(msg, Message::Edit(EditOp::SortLines(o)) if o == order),
            "{combo} 映射到错误的排序方向"
        );
    }
    let msg = handle_key_defaults(
        keyboard::Key::Character("k".into()),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+K 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::RemoveDuplicateLines)));
    // 第 60 轮：书签套件（F2 家族 = 主流编辑器同默认键；裸功能键经
    // 第 60 轮扩约的 combo_string 进入热键系统；全量覆盖仍由
    // hotkey_actions_all_dispatch_through_handle_key）
    use iced::keyboard::key::Named as N;
    let msg = handle_key_defaults(keyboard::Key::Named(N::F2), Modifiers::CTRL)
        .expect("Ctrl+F2 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::ToggleBookmark)));
    let msg = handle_key_defaults(keyboard::Key::Named(N::F2), Modifiers::empty())
        .expect("裸 F2 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::BookmarkNext)));
    let msg = handle_key_defaults(keyboard::Key::Named(N::F2), Modifiers::SHIFT)
        .expect("Shift+F2 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::BookmarkPrev)));
    let msg = handle_key_defaults(
        keyboard::Key::Named(N::F2),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+F2 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::BookmarksClearAll)));
    let msg = handle_key_defaults(
        keyboard::Key::Character("c".into()),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+C 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::CopyBookmarkedLines)));
    let msg = handle_key_defaults(
        keyboard::Key::Character("x".into()),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+X 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::RemoveBookmarkedLines)));
    // 第 61 轮：括号匹配跳转（M=Matching 助记）
    let msg = handle_key_defaults(
        keyboard::Key::Character("m".into()),
        Modifiers::CTRL | Modifiers::SHIFT,
    )
    .expect("Ctrl+Shift+M 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::JumpToMatchingBracket)));
    // 第 62 轮：行操作扩充七编辑键 + 一面板键（均可在设置页重映射）
    let key = |ch: &str| {
        handle_key_defaults(
            keyboard::Key::Character(ch.into()),
            Modifiers::CTRL | Modifiers::SHIFT,
        )
    };
    for (ch, want) in [
        ("i", TabSpaceKind::LeadingTabsToSpaces),
        ("o", TabSpaceKind::AllTabsToSpaces),
        ("p", TabSpaceKind::LeadingSpacesToTabs),
    ] {
        let msg = key(ch).unwrap_or_else(|| panic!("Ctrl+Shift+{} 应产生消息", ch.to_uppercase()));
        let Message::Edit(EditOp::ConvertTabsSpaces(got)) = msg else {
            panic!("Ctrl+Shift+{ch} 应分发 ConvertTabsSpaces");
        };
        assert_eq!(got, want, "Ctrl+Shift+{ch} 转换方向不符");
    }
    for (ch, want) in [("j", EditOp::MergeLines), ("h", EditOp::SplitLine)] {
        let msg = key(ch).unwrap_or_else(|| panic!("Ctrl+Shift+{} 应产生消息", ch.to_uppercase()));
        let Message::Edit(got) = msg else {
            panic!("Ctrl+Shift+{ch} 应分发编辑消息");
        };
        assert_eq!(got, want, "Ctrl+Shift+{ch} 分发不符");
    }
    for (ch, want) in [("n", BlankKind::Empty), ("r", BlankKind::Whitespace)] {
        let msg = key(ch).unwrap_or_else(|| panic!("Ctrl+Shift+{} 应产生消息", ch.to_uppercase()));
        let Message::Edit(EditOp::DeleteEmptyLines(got)) = msg else {
            panic!("Ctrl+Shift+{ch} 应分发 DeleteEmptyLines");
        };
        assert_eq!(got, want, "Ctrl+Shift+{ch} 空行口径不符");
    }
    let msg = key("a").expect("Ctrl+Shift+A 应产生消息");
    assert!(matches!(msg, Message::FindAllToggled));
    // 第 63 轮：F5 插入日期时间 + G/Q 复制路径/文件名
    let msg = key_f5().expect("裸 F5 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::InsertDateTime)));
    let msg = key("g").expect("Ctrl+Shift+G 应产生消息");
    assert!(
        matches!(msg, Message::CopyFilePath(None)),
        "热键以活动页为目标"
    );
    let msg = key("q").expect("Ctrl+Shift+Q 应产生消息");
    assert!(matches!(msg, Message::CopyFileName(None)));
    // 第 64 轮：Ctrl+Q 行注释 + Ctrl+Shift+W 恢复上次关闭
    let msg = handle_key_defaults(keyboard::Key::Character("q".into()), Modifiers::CTRL)
        .expect("Ctrl+Q 应产生编辑消息");
    assert!(matches!(msg, Message::Edit(EditOp::ToggleLineComment)));
    let (mods, k) = parse_combo_for_test("Ctrl+Shift+W");
    let msg = handle_key_defaults(k, mods).expect("Ctrl+Shift+W 应产生消息");
    assert!(matches!(msg, Message::ReopenLastClosedFile));
}

#[test]
fn reopen_last_closed_takes_front_and_guards_empty() {
    // 空栈：给提示、不进入加载
    let mut app = Editpad::default();
    dispatch(&mut app, Message::ReopenLastClosedFile);
    assert!(app.status.contains("没有可恢复"), "空栈应有状态栏提示");
    assert!(app.active_load.is_none());
    // 栈非空：取栈顶那一格并走打开管线（Task 被 dispatch 丢弃，仅查状态）
    let dir = scratch_dir("reopen-front-real-file");
    let file = dir.join("recent.txt");
    std::fs::write(&file, "x").unwrap();
    app.closed_stack = vec![file.clone()];
    app.recents_visible = true;
    dispatch(&mut app, Message::ReopenLastClosedFile);
    assert!(app.closed_stack.is_empty(), "恢复即出栈");
    assert!(app.active_load.is_some(), "复用打开管线进入 busy");
    assert!(!app.recents_visible, "面板随动作收起");
    let _ = std::fs::remove_file(&file);
}

/// 「上次关闭」那颗按钮**显示的是 `closed_stack[0]`**（`view/mod.rs:471`），按下去发的
/// 就是 `ReopenLastClosedFile`；而 `remember_closed_tab` 用 `insert(0, …)` 把刚关的放最前、
/// 去重问的也是 `.first()`。改取出栈那端用 `pop()`＝**末尾**＝最久以前关的那一页 ⇒
/// 两格以上时按钮写着 A、实际打开 C。本用例钉住"取栈顶"。
#[test]
fn reopen_last_closed_takes_the_most_recently_closed_page() {
    let mut app = Editpad::default();
    let dir = scratch_dir("reopen-front-order-real-files");
    let recent = dir.join("just-closed.txt");
    let older = dir.join("closed-long-ago.txt");
    std::fs::write(&recent, "recent").unwrap();
    std::fs::write(&older, "older").unwrap();
    app.closed_stack = vec![recent.clone(), older.clone()];
    assert_eq!(
        app.closed_stack[0], recent,
        "夹具自证：栈顶＝最近关的那一页（与按钮显示同一格）"
    );

    dispatch(&mut app, Message::ReopenLastClosedFile);
    assert_eq!(
        app.closed_stack,
        vec![older.clone()],
        "该取走栈顶，留下的是更旧那一格（改前取的是末尾，剩下的是栈顶）"
    );
    assert!(app.active_load.is_some(), "取到就该进入打开管线");
    let _ = std::fs::remove_file(&recent);
    let _ = std::fs::remove_file(&older);
}

/// 被拒的打开不许吃掉「上次关闭」里那一格（P351／P463／P473 那条：没有后果的动作
/// 才有后果）。`start_loading` 的内存护栏那一支**不动 tabs** 地拒开，而本臂在调它
/// **之前**已经出栈 ⇒ 改前那个文件从名单里永久消失，再按一次拿到的是更旧的一格，
/// 而它一直好好躺在磁盘上。判据与装载共用 `load_fits_mem_guard`，不长第二把尺。
#[test]
fn refused_reopen_leaves_the_closed_stack_entry_intact() {
    use crate::session::MULTI_TAB_MEM_CAP_BYTES;
    let dir = scratch_dir("p-reopen-guard");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("big.txt");
    std::fs::write(&file, "x").unwrap();

    // 生产入口造一页命名干净页，再关掉它 ⇒ 进「上次关闭」栈
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(file.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("x"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(file.as_path()),
        "夹具自证：页带上了路径"
    );
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.closed_stack, vec![file.clone()], "夹具自证：关页进了栈");

    // 把那个文件撑到超护栏（稀疏文件，只改元数据长度）
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(MULTI_TAB_MEM_CAP_BYTES + 1)
        .unwrap();

    dispatch(&mut app, Message::ReopenLastClosedFile);
    assert!(
        app.status.contains("内存保护"),
        "拒开必须照旧出声，实得 {:?}",
        app.status
    );
    assert!(app.active_load.is_none(), "夹具自证：这一次确实被拒");
    assert_eq!(
        app.closed_stack,
        vec![file.clone()],
        "被拒的打开不许吃掉那一格（改前栈已空）"
    );

    // 反面对照：文件回到装得下的尺寸 ⇒ 同一格照常开回来
    std::fs::write(&file, "x").unwrap();
    dispatch(&mut app, Message::ReopenLastClosedFile);
    assert!(
        app.active_load.is_some(),
        "装得下就该走打开管线，这道闸不许过宽"
    );
    assert!(app.closed_stack.is_empty(), "兑现即出栈");

    std::fs::remove_dir_all(&dir).ok();
}

/// 重开最近关闭的文件时，栈顶路径可能已被删除或移走。出栈发生在真正读盘之前，
/// 旧实现照旧出栈并启动装载；异步失败只报错、条目已永久消失，之后用户把文件
/// 放回原处也无法靠「重新打开」重试。缺失时必须像内存护栏拒开那样原样保留栈顶。
#[test]
fn reopening_a_missing_closed_file_keeps_the_stack_entry_for_retry() {
    let dir = scratch_dir("reopen-missing-keeps-entry");
    let file = dir.join("gone.txt");
    std::fs::write(&file, "x").unwrap();
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(file.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("x"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.closed_stack, vec![file.clone()], "夹具自证：关页进栈");
    std::fs::remove_file(&file).unwrap();
    assert!(!file.exists());

    dispatch(&mut app, Message::ReopenLastClosedFile);

    assert!(app.active_load.is_none(), "缺失路径不应启动必然失败的装载");
    assert!(app.status_is_error, "缺失应明确报错；实际 {:?}", app.status);
    assert_eq!(
        app.status,
        editpad_core::fmt_suffix(
            app.lang(),
            editpad_core::Key::StRecentMissing,
            &app.closed_stack[0].display().to_string()
        )
    );
    assert_eq!(
        app.closed_stack,
        vec![file.clone()],
        "未兑现的重开不得吃掉栈顶，恢复文件后还要能重试"
    );

    // 文件被放回原处：同一格照常能兑现并出栈。
    std::fs::write(&file, "restored").unwrap();
    dispatch(&mut app, Message::ReopenLastClosedFile);
    assert!(app.active_load.is_some(), "文件恢复后重开应进入装载");
    assert!(app.closed_stack.is_empty(), "兑现后才出栈");
    let _ = std::fs::remove_file(&file);
}

#[test]
fn close_tab_pushes_named_path_into_closed_stack() {
    let mut app = Editpad::default();
    app.tabs[0].path = Some(std::path::PathBuf::from(r"C:\tmp\a.txt"));
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(
        app.closed_stack,
        vec![std::path::PathBuf::from(r"C:\tmp\a.txt")]
    );
    // 同一文件反复开关只占一位（去重保首现=最近期）
    app.tabs[0].path = Some(std::path::PathBuf::from(r"C:\tmp\a.txt"));
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.closed_stack.len(), 1);
    // 未命名页不入栈
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.closed_stack.len(), 1);
}

/// 〔放弃并关闭〕曾在移除之前把 `path` 清成 None，而 `close_tab_now` 的记录
/// 两步（最近文件光标记忆、上次关闭栈）都按 path 取键 ⇒ 命名页被丢弃后
/// Ctrl+Shift+T 找不回来、光标记忆也没写回。
#[test]
fn discarding_a_dirty_named_page_still_records_it_for_reopen() {
    // ── 单页：置脏 → Ctrl+W → 〔放弃并关闭〕
    let mut app = loaded_txt_app();
    let path = PathBuf::from("C:/doc/note.txt");
    assert_eq!(app.tabs[0].path.as_ref(), Some(&path), "夹具自证：页带路径");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    dispatch(&mut app, Message::CloseTabRequest);
    assert!(app.close_tab_confirm.is_some(), "夹具自证：确认条已起");

    dispatch(&mut app, Message::ConfirmCloseTabDiscard(0));

    assert_eq!(
        app.closed_stack,
        vec![path.clone()],
        "丢弃的命名页也要进上次关闭栈"
    );
    assert!(
        app.settings.recent_view(&path).is_some(),
        "移除前那次光标记忆必须按路径写回"
    );

    // ── 批量：〔关闭其他〕+〔放弃并关闭〕同款
    let paths: Vec<PathBuf> = ["a.txt", "b.txt"]
        .iter()
        .map(|n| PathBuf::from(format!("C:/doc/{n}")))
        .collect();
    let mut app2 = Editpad::default();
    for p in &paths {
        dispatch(&mut app2, Message::FileDropped(p.clone()));
        let seq = app2.job_seq;
        dispatch(
            &mut app2,
            Message::Loaded(
                seq,
                Ok((
                    editpad_core::Document::from_str("x"),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
    }
    app2.set_active_tab(1);
    dispatch(&mut app2, Message::Edit(EditOp::InsertText("y".into())));
    dispatch(&mut app2, Message::CloseOtherTabs(0));
    assert!(
        app2.batch_close_confirm.is_some(),
        "夹具自证：批量确认条已起"
    );

    dispatch(&mut app2, Message::ConfirmBatchCloseDiscard);

    assert!(
        app2.closed_stack.contains(&paths[1]),
        "批量丢弃的命名页也要进上次关闭栈：{:?}",
        app2.closed_stack
    );
}

#[test]
fn invisibles_settings_propagate_to_all_tabs() {
    let mut app = Editpad::default();
    // 造第二页，两页都应收到下发
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::SettingsShowWhitespaceToggled(true));
    dispatch(&mut app, Message::SettingsShowLineEndingsToggled(true));
    assert!(app.settings.show_whitespace && app.settings.show_line_endings);
    for tab in &app.tabs {
        let ed = tab.editor.borrow();
        assert!(ed.show_whitespace && ed.show_line_endings);
    }
    // 关闭单边只动一边
    dispatch(&mut app, Message::SettingsShowWhitespaceToggled(false));
    for tab in &app.tabs {
        let ed = tab.editor.borrow();
        assert!(!ed.show_whitespace && ed.show_line_endings);
    }
}

#[test]
fn perform_backup_modes_and_guards() {
    use editpad_core::settings::{BACKUP_MODE_NONE, BACKUP_MODE_SIMPLE, BACKUP_MODE_TIMESTAMPED};
    let dir = scratch_dir("p64-backup");
    let target = dir.join("note.txt");
    std::fs::write(&target, "OLD-VERSION").unwrap();

    // none 模式：不产生任何文件、无提示
    assert!(perform_backup_before_overwrite(&target, BACKUP_MODE_NONE).is_none());
    // 目标不存在（另存新路径场景）：无旧版可备份
    let ghost = dir.join("ghost.txt");
    assert!(perform_backup_before_overwrite(&ghost, BACKUP_MODE_SIMPLE).is_none());

    // simple：同名 .bak 覆盖式，内容 = 磁盘旧版
    let note = perform_backup_before_overwrite(&target, BACKUP_MODE_SIMPLE).unwrap();
    // P155：备份结果是语言无关的结果类型（文案由状态栏按语言取）——
    // 断言改成「确实是已备份到该 .bak 路径」，比原来的前缀匹配更精确
    assert_eq!(
        note,
        BackupNote::Backed(dir.join("note.txt.bak")),
        "simple 模式应报已备份到同目录 .bak"
    );
    assert!(
        note.text(editpad_core::Lang::ZhCn).contains("已备份"),
        "中文文案仍应是「已备份…」"
    );
    assert!(
        note.text(editpad_core::Lang::En)
            .starts_with("Previous version"),
        "英文文案应本地化"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("note.txt.bak")).unwrap(),
        "OLD-VERSION"
    );

    // timestamped：name.bak.d 目录内 name.YYYYMMDD-HHMMSS.bak
    // （.bak.d 与 simple 的 .bak 文件不同名——模式切换互不污染，
    // 本用例顺序即先 simple 后 timestamped 的实证）
    let note = perform_backup_before_overwrite(&target, BACKUP_MODE_TIMESTAMPED).unwrap();
    assert!(
        matches!(note, BackupNote::Backed(_)),
        "timestamped 模式也应报已备份：{note:?}"
    );
    let bakdir = dir.join("note.txt.bak.d");
    assert!(bakdir.is_dir(), "时间戳模式建目录留存");
    let entries: Vec<_> = std::fs::read_dir(&bakdir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries.len(), 1, "同秒两次调用覆盖同一名，不累积");
    let fname = &entries[0];
    assert!(
        fname.starts_with("note.txt.") && fname.ends_with(".bak"),
        "文件名形如 note.txt.YYYYMMDD-HHMMSS.bak，实际 {fname}"
    );
    assert_eq!(
        std::fs::read_to_string(bakdir.join(fname)).unwrap(),
        "OLD-VERSION"
    );

    // 大文件豁免：set_len 秒建稀疏文件验证阈值短路
    let big = dir.join("big.log");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(MAX_BACKUP_SOURCE_BYTES + 1).unwrap();
    drop(f);
    let note = perform_backup_before_overwrite(&big, BACKUP_MODE_SIMPLE).unwrap();
    assert_eq!(note, BackupNote::SkippedLarge, "超过 64MB 应报跳过备份");
    assert!(
        note.text(editpad_core::Lang::En).contains("64MB"),
        "英文文案应说明阈值"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn menubar_toggle_and_hover_flow() {
    let mut app = Editpad::default();
    // 悬停存位（浮层锚点数据源）
    dispatch(
        &mut app,
        Message::MenubarHovered(iced::Point::new(64.0, 10.0)),
    );
    assert_eq!(app.menubar_pos, (64.0, 10.0));
    // 开 → 同项关 → 异项切换（互斥展开）
    dispatch(&mut app, Message::MenuToggled(0));
    assert_eq!(app.menu_bar_open, Some(0));
    // 第 70 轮：打开瞬间冻结锚点——此后悬停变化不影响已展开浮层
    assert_eq!(app.menubar_anchor, (64.0, 10.0));
    dispatch(
        &mut app,
        Message::MenubarHovered(iced::Point::new(200.0, 10.0)),
    );
    assert_eq!(app.menubar_pos, (200.0, 10.0));
    assert_eq!(app.menubar_anchor, (64.0, 10.0), "展开期间锚点冻结");
    dispatch(&mut app, Message::MenuToggled(0));
    assert_eq!(app.menu_bar_open, None);
    dispatch(&mut app, Message::MenuToggled(1));
    dispatch(&mut app, Message::MenuToggled(2));
    assert_eq!(app.menu_bar_open, Some(2), "异项直接切换");
    // 背板点击落在菜单栏条带内（y < 36）→ 横移切换到目标槽位：
    // 当前开 2，点槽位 0（异项）→ 切到 0；再点槽位 0（同项）→ 关闭
    dispatch(
        &mut app,
        Message::MenubarHovered(iced::Point::new(16.0, 10.0)),
    );
    dispatch(&mut app, Message::MenubarPressed);
    assert_eq!(app.menu_bar_open, Some(0), "条带内异项=横移切换");
    dispatch(
        &mut app,
        Message::MenubarHovered(iced::Point::new(16.0, 10.0)),
    );
    dispatch(&mut app, Message::MenubarPressed);
    assert_eq!(app.menu_bar_open, None, "条带内同项=关闭");
    // 背板点击落在条带外（y ≥ 36）→ 收起
    dispatch(&mut app, Message::MenuToggled(3));
    dispatch(
        &mut app,
        Message::MenubarHovered(iced::Point::new(120.0, 200.0)),
    );
    dispatch(&mut app, Message::MenubarPressed);
    assert_eq!(app.menu_bar_open, None, "条带外=收起");
    // Esc（BarsDismissed）同样收起
    dispatch(&mut app, Message::MenuToggled(3));
    dispatch(&mut app, Message::BarsDismissed);
    assert_eq!(app.menu_bar_open, None);
}

#[test]
fn menubar_slot_idx_math() {
    // 槽位反推：命中区间内给序号，条带内越界给 None（收起菜单）
    assert_eq!(menubar_slot_idx(MENU_BAR_LEFT), Some(0));
    assert_eq!(menubar_slot_idx(MENU_BAR_LEFT + MENU_SLOT_W * 2.5), Some(2));
    assert_eq!(
        menubar_slot_idx(MENU_BAR_LEFT + MENU_SLOT_W * 3.9),
        Some(3),
        "最后一个按钮仍在界内"
    );
    assert_eq!(menubar_slot_idx(0.0), None, "越左：不在任何菜单上");
    assert_eq!(
        menubar_slot_idx(MENU_BAR_LEFT + MENU_SLOT_W * 4.0),
        None,
        "第四个按钮右侧空白：不得钳到最后一个槽位（旧行为会弹出没有高亮项的菜单）"
    );
    assert_eq!(menubar_slot_idx(9_999.0), None, "越右同理");
}

#[test]
fn menubar_command_dismisses_menu_before_running_the_action() {
    let mut app = Editpad::default();

    // 浮层类动作：设置弹窗打开时下拉菜单必须已经收起，关闭弹窗后也不残留。
    app.menu_bar_open = Some(3);
    dispatch(
        &mut app,
        Message::MenubarCommand(Box::new(Message::SettingsToggled)),
    );
    assert_eq!(app.menu_bar_open, None, "选菜单项必须先收起下拉菜单");
    assert!(app.settings_visible, "内层动作仍要照常执行并打开设置");

    // 直接编辑类动作：既有「菜单已收起」的效果，也不能吞掉正文修改。
    app.settings_visible = false;
    app.menu_bar_open = Some(1);
    dispatch(
        &mut app,
        Message::MenubarCommand(Box::new(Message::Edit(EditOp::InsertText(
            "via-menu".into(),
        )))),
    );
    assert_eq!(app.menu_bar_open, None, "编辑类菜单项同样收起菜单");
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "via-menu",
        "包装层只能收起菜单，不能吞掉内层编辑"
    );
}

#[test]
fn menubar_blank_strip_press_closes_menu() {
    // 菜单只有 4 个（0..=3），而旧槽位函数把 x 越右一律钳到 4 —— 点在四个按钮
    // 右侧的空白条带上会弹出「设置」菜单，且没有任何按钮呈高亮态（窗口越宽越
    // 容易点中）。正确语义：条带内越界 = 收起菜单。
    let mut app = Editpad::default();
    app.menu_bar_open = Some(0);
    app.menubar_pos = (9_999.0, 5.0); // y < MENU_BAR_H：确在条带内

    dispatch(&mut app, Message::MenubarPressed);

    assert_eq!(
        app.menu_bar_open, None,
        "越界的条带点击应收起菜单，不得弹出一个没有高亮项的面板"
    );
}

#[test]
fn backup_mode_setting_cycles() {
    let mut app = Editpad::default();
    // 三态循环 none→simple→timestamped→none
    assert_eq!(app.settings.backup_mode, "none", "默认关闭");
    dispatch(&mut app, Message::SettingsBackupModeToggled);
    assert_eq!(app.settings.backup_mode, "simple");
    dispatch(&mut app, Message::SettingsBackupModeToggled);
    assert_eq!(app.settings.backup_mode, "timestamped");
    dispatch(&mut app, Message::SettingsBackupModeToggled);
    assert_eq!(app.settings.backup_mode, "none");
}

#[test]
fn block_selection_edit_and_esc_flow() {
    use crate::editor::BlockSel;
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("abcdef\nghijkl\n".into())),
    );
    // 直接构造块态（生产路径经 Alt+Shift 拖拽，core 生命周期单测覆盖）
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: crate::editor::CursorPos { line: 0, col: 1 },
        head: crate::editor::CursorPos { line: 1, col: 3 },
    });
    // Esc → CancelBlock 编辑臂：清块、不置脏
    let dirty_before = app.any_dirty();
    dispatch(
        &mut app,
        Message::KeyPressed(
            keyboard::Key::Named(keyboard::key::Named::Escape),
            keyboard::Modifiers::empty(),
        ),
    );
    assert!(!app.cur_handle.borrow().has_block(), "Esc 清块");
    assert_eq!(app.any_dirty(), dirty_before, "取消块不改变置脏");

    // 块态下输入：逐行替换块内容
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: crate::editor::CursorPos { line: 0, col: 1 },
        head: crate::editor::CursorPos { line: 1, col: 3 },
    });
    dispatch(&mut app, Message::Edit(EditOp::InsertText("Z".into())));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "aZdef\ngZjkl\n",
        "块内逐行替换 [c0,c1)"
    );

    // 块态下剪切流：Delete 臂删块（剪贴板 Task 被 dispatch 丢弃）。
    // 行0 此时为 "aZdef"，块 [1..4)="Zde" 被删 → "af"
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: crate::editor::CursorPos { line: 0, col: 1 },
        head: crate::editor::CursorPos { line: 0, col: 4 },
    });
    dispatch(&mut app, Message::CutRequested);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "af\ngZjkl\n",
        "剪切删除块内容并清块"
    );
    assert!(!app.cur_handle.borrow().has_block());
}

#[test]
fn shift_tab_in_block_mode_reaches_every_row_of_the_block() {
    use crate::editor::BlockSel;
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("    alpha\n    beta\n".into())),
    );
    // 直接构造块态（生产路径经 Alt+Shift 拖拽，core 生命周期单测覆盖）
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: crate::editor::CursorPos { line: 0, col: 2 },
        head: crate::editor::CursorPos { line: 1, col: 5 },
    });
    app.cur_handle.borrow_mut().cursor = crate::editor::CursorPos { line: 1, col: 5 };
    assert!(app.cur_handle.borrow().has_block(), "夹具自证：块态成立");

    dispatch(&mut app, Message::Edit(EditOp::TabKey(true)));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "alpha\nbeta\n",
        "块态 Shift+Tab 要作用于块跨的每一行，不是只有主光标那一行"
    );
    assert!(
        !app.cur_handle.borrow().has_block(),
        "块随这次结构变更一起收掉"
    );

    // 正对照：块态 Tab 仍是「块内插制表符」（本轮没动那一支的语义）
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: crate::editor::CursorPos { line: 0, col: 0 },
        head: crate::editor::CursorPos { line: 1, col: 2 },
    });
    dispatch(&mut app, Message::Edit(EditOp::TabKey(false)));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "\tpha\n\tta\n",
        "加缩进那支：逐行把块列 [0,2) 换成一个制表符"
    );
}

// ---------- B9 Phase 2：列编辑器对话框 ----------

/// F6 应分发到列编辑器（注册表→dispatch_action 全链路）。
#[test]
fn column_editor_f6_dispatches() {
    use iced::keyboard::{self, key::Named};
    let msg = handle_key_defaults(
        keyboard::Key::Named(Named::F6),
        keyboard::Modifiers::empty(),
    );
    assert!(matches!(msg, Some(Message::ColumnEditorToggled)));
}

/// 关掉「对话框所属那一页」时对话框必须跟着收。P336 那条「浮层绑在活动页上 ⇒
/// 换页就作废」只挂在 `set_active_tab`，而**移除页**走的是
/// `realign_active_after_removal`／`refresh_cur_handle`，压根不经过那儿 ⇒ 改前框还开着、
/// 活动页已经换人：再按 Enter 就把旧页草稿生成的**多行**内容插进新页并置脏
/// （开着自动保存，两秒后新页磁盘上那份一起被覆写）。
/// 反面对照：关掉的是**别的**页 ⇒ 那一页还在、草稿照旧能用，不许一律收掉。
#[test]
fn closing_the_page_a_column_editor_belongs_to_also_closes_the_dialog() {
    use crate::editor::{BlockSel, CursorPos};
    let mk_block = |app: &mut Editpad| {
        app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
            anchor: CursorPos { line: 0, col: 1 },
            head: CursorPos { line: 1, col: 2 },
        });
    };

    // ---- 缺陷格：关掉的正是对话框那一页 ----
    let mut app = app_with_tabs(2);
    app.set_active_tab(0);
    dispatch(&mut app, Message::ColumnEditorModeToggled);
    dispatch(&mut app, Message::ColumnEditorStartChanged("10".into()));
    mk_block(&mut app);
    dispatch(&mut app, Message::ColumnEditorToggled);
    assert!(app.column_editor_visible, "夹具自证：框在页 0 上开着");
    assert_eq!(
        app.column_editor_tab,
        Some(app.tabs[0].id),
        "夹具自证：开框记下了所属页 id"
    );
    // 关页确认条不是本条要盯的东西：清掉脏标记，走"干净页直落漏斗"那条路
    app.tabs[0].dirty = false;
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.tabs.len(), 1, "夹具自证：页 0 真的被移除了");
    assert!(
        !app.column_editor_visible,
        "所属页被移除 ⇒ 对话框必须收起（改前它留着）"
    );
    assert_eq!(app.column_editor_tab, None, "收框连带作废那份归属记账");
    // 此刻按 Enter 不许把旧页草稿写进幸存的那一页
    let before = app.cur_handle.borrow().doc.to_text();
    let dirty_before = app.tabs[0].dirty;
    dispatch(&mut app, Message::ColumnEditorConfirmed);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        before,
        "对话框已收 ⇒ 确认是 no-op，正文一字不许动"
    );
    assert_eq!(app.tabs[0].dirty, dirty_before, "不许凭空把幸存页置脏");

    // ---- 反面对照：关掉别的页，草稿照旧可用 ----
    let mut app2 = app_with_tabs(2);
    app2.set_active_tab(1);
    dispatch(
        &mut app2,
        Message::Edit(EditOp::InsertText("abcdef\nghijkl\n".into())),
    );
    dispatch(&mut app2, Message::ColumnEditorModeToggled);
    dispatch(&mut app2, Message::ColumnEditorStartChanged("10".into()));
    dispatch(&mut app2, Message::ColumnEditorStepChanged("5".into()));
    mk_block(&mut app2);
    dispatch(&mut app2, Message::ColumnEditorToggled);
    assert!(app2.column_editor_visible, "夹具自证：框在页 1 上开着");
    let owner1 = app2.tabs[1].id;
    app2.tabs[0].dirty = false;
    dispatch(&mut app2, Message::CloseTabAt(0));
    assert_eq!(app2.tabs.len(), 1, "夹具自证：关掉的是另一页");
    assert!(app2.column_editor_visible, "所属页还在 ⇒ 框不许被误收");
    assert_eq!(
        app2.column_editor_tab,
        Some(owner1),
        "归属记账照旧指着那一页"
    );
    dispatch(&mut app2, Message::ColumnEditorConfirmed);
    assert_eq!(
        app2.cur_handle.borrow().doc.to_text(),
        "a10cdef\ng15ijkl\n",
        "草稿仍写进它自己那一页的列块"
    );
}

#[test]
fn column_editor_dialog_open_guard_and_confirm() {
    use crate::editor::{BlockSel, CursorPos, NumBase};
    use iced::keyboard;
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("abcdef\nghijkl\n".into())),
    );

    // 无块打开 → 拒绝 + 错误提示
    dispatch(&mut app, Message::ColumnEditorToggled);
    assert!(!app.column_editor_visible, "无列块不得打开");
    assert!(!app.status.is_empty(), "拒绝必须给状态栏原因");

    // 建块（1 列宽块 [1,2) 两行）→ 打开成功；默认文本模式
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 1 },
        head: CursorPos { line: 1, col: 2 },
    });
    dispatch(&mut app, Message::ColumnEditorToggled);
    assert!(app.column_editor_visible);

    // 序号模式：起始 10 步长 5 补零 2 → 1:1 填充替换 [1,2)
    dispatch(&mut app, Message::ColumnEditorModeToggled);
    assert!(app.column_editor.number_mode);
    dispatch(&mut app, Message::ColumnEditorStartChanged("10".into()));
    dispatch(&mut app, Message::ColumnEditorStepChanged("5".into()));
    dispatch(&mut app, Message::ColumnEditorWidthChanged("2".into()));
    dispatch(&mut app, Message::ColumnEditorConfirmed);
    assert!(!app.column_editor_visible, "成功确认后关闭");
    assert!(app.status.is_empty(), "成功路径清状态栏");
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a10cdef\ng15ijkl\n",
        "序号经 insert_into_block 寄生路径逐行替换"
    );
    // 一次撤销撤掉整步（单快照）
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "abcdef\nghijkl\n");

    // 无效数值：保持打开 + 错误提示（undo 清块，重建块后再开对话框）
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 1 },
        head: CursorPos { line: 1, col: 2 },
    });
    dispatch(&mut app, Message::ColumnEditorToggled);
    assert!(
        app.column_editor.number_mode,
        "草稿跨开合保留（序号模式仍在）"
    );
    dispatch(&mut app, Message::ColumnEditorStartChanged("x".into()));
    dispatch(&mut app, Message::ColumnEditorConfirmed);
    assert!(app.column_editor_visible, "校验失败保持打开");
    assert!(app.status.contains("整数"), "提示具体原因");

    // Esc 关闭（KeyPressed 拦截层），块保留不动
    dispatch(
        &mut app,
        Message::KeyPressed(
            keyboard::Key::Named(keyboard::key::Named::Escape),
            keyboard::Modifiers::empty(),
        ),
    );
    assert!(!app.column_editor_visible);
    assert!(app.cur_handle.borrow().has_block(), "Esc 只关对话框不清块");

    // 重开后再测：补零宽度越界拒绝（草稿跨开合保留；先复位有效数值
    // 隔离宽度这个变量）
    dispatch(&mut app, Message::ColumnEditorToggled);
    dispatch(&mut app, Message::ColumnEditorStartChanged("1".into()));
    dispatch(&mut app, Message::ColumnEditorStepChanged("1".into()));
    dispatch(&mut app, Message::ColumnEditorWidthChanged("99".into()));
    dispatch(&mut app, Message::ColumnEditorConfirmed);
    assert!(app.column_editor_visible, "校验失败保持打开");
    assert!(app.status.contains("上限"), "宽度钳制提示");
    dispatch(&mut app, Message::ColumnEditorToggled);
    assert!(!app.column_editor_visible, "再 toggle = 关闭");

    // 进制循环顺序：Dec→Hex→Bin→Oct→Dec
    assert_eq!(app.column_editor.base, NumBase::Dec);
    dispatch(&mut app, Message::ColumnEditorBaseCycled);
    assert_eq!(app.column_editor.base, NumBase::Hex);
    dispatch(&mut app, Message::ColumnEditorBaseCycled);
    dispatch(&mut app, Message::ColumnEditorBaseCycled);
    assert_eq!(app.column_editor.base, NumBase::Oct);
    dispatch(&mut app, Message::ColumnEditorBaseCycled);
    assert_eq!(app.column_editor.base, NumBase::Dec);
}

// ---------- P336：切页作废绑定在活动页上的浮层 ----------

/// 列编辑器对话框的插入目标是「确认那一刻的活动页」的列块，而那块选区属于
/// **打开对话框那一页**。键盘切页（`Ctrl+Tab` → `SwitchTabNext`）原先只作废
/// 标签右键菜单 ⇒ 对话框在 B 页仍然开着，此时 Enter／「确定」把 A 页草稿生成
/// 的内容插进 B 页正文（B 页没有列块时退化成在光标处插入），并把 B 页置脏。
#[test]
fn switching_tabs_voids_the_column_editor_before_it_can_write_another_page() {
    use crate::editor::{BlockSel, CursorPos};
    use iced::keyboard::{self, key::Named};

    let mut app = Editpad::default();
    dispatch(&mut app, Message::NewTab);
    app.set_active_tab(0);
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("abcdef\nghijkl\n".into())),
    );

    // A 页：建列块 [1,2) × 两行 → 开对话框 → 填文本模式内容
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 1 },
        head: CursorPos { line: 1, col: 2 },
    });
    dispatch(&mut app, Message::ColumnEditorTextChanged("XY".into()));
    dispatch(&mut app, Message::ColumnEditorToggled);
    assert!(
        app.column_editor_visible,
        "夹具自证：A 页对话框已开（无块/软换行会被守卫拒掉）"
    );

    // 真实手势：Ctrl+Tab 切到 B 页（对话框拦截层只管 Esc/Enter，Ctrl 组合照常放行）。
    // 无头 dispatch 不执行 Task::done ⇒ 与 `column_editor_f6_dispatches` 同一手法：
    // 先证键位映射，再直投那条消息。
    let switched = handle_key_defaults(keyboard::Key::Named(Named::Tab), keyboard::Modifiers::CTRL);
    assert!(
        matches!(switched, Some(Message::SwitchTabNext)),
        "夹具自证：Ctrl+Tab 就是「切到下一页」，对话框开着也放行"
    );
    dispatch(&mut app, Message::SwitchTabNext);
    assert_eq!(app.active_tab, 1, "夹具自证：切页后活动页是 B");
    // 「确定」＝真机上 Enter 经 Task 送出的那条消息（无头 dispatch 不执行 Task，故直投）。
    // ⚠️ 判据顺序刻意：先让**用户可感的后果**（内容写进错页）红，机制那一句放最后。
    dispatch(&mut app, Message::ColumnEditorConfirmed);
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "",
        "B 页正文一个字都不许被写进去"
    );
    assert!(!app.tabs[1].dirty, "B 页不得被置脏（否则自动保存会覆写它）");
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "abcdef\nghijkl\n",
        "A 页原样：作废只是收浮层，不代做编辑"
    );
    assert!(
        app.tabs[0].editor.borrow().has_block(),
        "A 页的列块留着，切回去还能接着用"
    );
    assert!(
        !app.column_editor_visible,
        "机制那一半：切页当场作废对话框，而不是靠确认路径里「不可见就返回」那句兜住"
    );
}

// ---------- B9 Phase 3：列编辑器封顶实测 ----------

#[test]
fn column_editor_rows_cap_rejected() {
    use crate::editor::{BlockSel, CursorPos};
    // 100_001 行文档（10 万真实行 + 幻影）× 跨全部行块 → 确认被
    // MAX_COLUMN_SEQ_ROWS 封顶拒绝，对话框保持打开
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("x\n".repeat(100_000))),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.line_count(),
        100_001,
        "10 万真实行 + 幻影末行"
    );
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos {
            line: 100_000,
            col: 0,
        },
    });
    dispatch(&mut app, Message::ColumnEditorToggled);
    assert!(app.column_editor_visible);
    dispatch(&mut app, Message::ColumnEditorModeToggled);
    dispatch(&mut app, Message::ColumnEditorConfirmed);
    assert!(app.column_editor_visible, "封顶拒绝保持打开");
    assert!(app.status.contains("上限"), "提示行数封顶原因");
}

// ---------- B10 多光标一期：折叠矩阵 ----------

#[test]
fn multi_cursor_collapse_matrix() {
    use crate::editor::{CursorPos, ExtraCursor};
    let mk = |app: &mut Editpad| {
        app.cur_handle.borrow_mut().extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 0, col: 3 },
            anchor: None,
        }];
    };
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("abcdef\ngh\n".into())),
    );
    let main_line = app.cur_handle.borrow().cursor.line;

    // Esc = 折叠（KeyPressed 拦截层），主光标不动
    mk(&mut app);
    dispatch(
        &mut app,
        Message::KeyPressed(
            keyboard::Key::Named(keyboard::key::Named::Escape),
            keyboard::Modifiers::empty(),
        ),
    );
    assert!(!app.cur_handle.borrow().has_multi(), "Esc 折叠多光标");
    assert_eq!(app.cur_handle.borrow().cursor.line, main_line, "主光标不动");

    // 白名单内先行（文档未被破坏时验证）：行内 Left/Right 存活
    mk(&mut app);
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::Right, false)),
    );
    assert!(app.cur_handle.borrow().has_multi(), "行内 Right 存活");
    mk(&mut app);
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Left, false)));
    assert!(app.cur_handle.borrow().has_multi(), "行内 Left 存活");

    // 白名单外编辑动作折叠：SelectAll / Enter / DeleteLines（三者会改变
    // 文档或光标，故放在存活验证之后）。
    // ⚠️ 这一格原本写的是 `EditOp::Undo`，而"撤销先把附加光标集清掉"正是
    // P326 修掉的缺陷本身（旧测试把缺陷钉成了契约，改判登记见日档）：
    // Undo/Redo 从此**不能**用 has_multi() 判生死——它们恢复的是快照里的
    // 集合，而那份集合合法地可能本来就是空的。撤销→重做的往返由
    // `multi_undo_redo_round_trip_keeps_the_cursor_set` 逐格盯位置。
    for op in [EditOp::SelectAll, EditOp::Enter, EditOp::DeleteLines] {
        mk(&mut app);
        dispatch(&mut app, Message::Edit(op.clone()));
        assert!(!app.cur_handle.borrow().has_multi(), "{op:?} 折叠多光标");
    }
}

// ---------- B10 Phase 2：同步编辑 + 添加下一匹配 ----------

#[test]
fn multi_cursor_sync_edit_via_apply_edit_pipeline() {
    use crate::editor::{CursorPos, ExtraCursor};
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("foo bar foo baz\n".into())),
    );
    // 主光标与附加光标各带词选区（Ctrl+M 形态）
    {
        let mut h = app.cur_handle.borrow_mut();
        h.cursor = CursorPos { line: 0, col: 3 };
        h.anchor = Some(CursorPos { line: 0, col: 0 });
        h.extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 0, col: 11 },
            anchor: Some(CursorPos { line: 0, col: 8 }),
        }];
    }
    // InsertText 走同步管线：两点选区同步替换（apply_edit 分流多光标）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "XX bar XX baz\n",
        "主/附光标选区同步替换"
    );
    assert!(app.tab().dirty, "同步编辑置脏（自动保存语义继承）");
    // 单撤销撤掉整步，且恢复完整多光标态
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "foo bar foo baz\n");
    let h = app.cur_handle.borrow();
    assert_eq!(h.extra_cursors.len(), 1, "undo 恢复附加光标集");
    assert_eq!(
        h.extra_cursors[0].anchor,
        Some(CursorPos { line: 0, col: 8 })
    );
    assert_eq!(h.cursor, CursorPos { line: 0, col: 3 }, "恢复主光标");
    assert_eq!(h.anchor, Some(CursorPos { line: 0, col: 0 }));
}

#[test]
fn multi_cursor_enter_and_line_merge_go_through_apply_edit() {
    use crate::editor::{CursorPos, ExtraCursor};
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("  aa\n  bb".into())),
    );
    {
        let mut h = app.cur_handle.borrow_mut();
        h.cursor = CursorPos { line: 0, col: 4 };
        h.extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 1, col: 4 },
            anchor: None,
        }];
    }
    // E::Enter 已在多光标白名单内：两点各自继承缩进，不折叠回单光标。
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "  aa\n  \n  bb\n  ");
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.cursor, CursorPos { line: 1, col: 2 });
        assert_eq!(h.extra_cursors.len(), 1);
        assert_eq!(h.extra_cursors[0].cursor, CursorPos { line: 3, col: 2 });
    }
    assert!(app.tab().dirty);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "  aa\n  bb");

    // 退格同样经应用层闸门：一个光标在原点无操作，另一个仍合并上一行。
    {
        let mut h = app.cur_handle.borrow_mut();
        h.cursor = CursorPos { line: 0, col: 0 };
        h.extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 1, col: 0 },
            anchor: None,
        }];
    }
    dispatch(&mut app, Message::Edit(EditOp::Backspace));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "  aa  bb");
    assert!(app.cur_handle.borrow().has_multi(), "无操作光标仍保留");
}

#[test]
fn multi_cursor_shift_down_selections_edit_and_undo_via_apply_edit() {
    use crate::editor::{CursorPos, ExtraCursor, Motion};
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("abcd\nefgh\nijkl\nmnop".into())),
    );
    {
        let mut h = app.cur_handle.borrow_mut();
        h.cursor = CursorPos { line: 0, col: 1 };
        h.anchor = None;
        h.extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 2, col: 2 },
            anchor: None,
        }];
    }
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Down, true)));
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.cursor, CursorPos { line: 1, col: 1 });
        assert_eq!(h.anchor, Some(CursorPos { line: 0, col: 1 }));
        assert_eq!(h.extra_cursors.len(), 1);
        assert_eq!(
            h.extra_cursors[0].anchor,
            Some(CursorPos { line: 2, col: 2 })
        );
        assert_eq!(h.extra_cursors[0].cursor, CursorPos { line: 3, col: 2 });
    }
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "aXfgh\nijXop");
    assert!(app.tab().dirty, "替换多选区是一次置脏编辑");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.doc.to_text(), "abcd\nefgh\nijkl\nmnop");
        assert_eq!(h.anchor, Some(CursorPos { line: 0, col: 1 }));
        assert_eq!(h.extra_cursors.len(), 1);
        assert_eq!(
            h.extra_cursors[0].anchor,
            Some(CursorPos { line: 2, col: 2 })
        );
        assert_eq!(h.extra_cursors[0].cursor, CursorPos { line: 3, col: 2 });
    }

    // 只读页仍可导航与扩展选区，但改正文的编辑被总闸拒绝。
    app.cur_handle.borrow_mut().read_only = true;
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Down, true)));
    assert!(app.cur_handle.borrow().extra_cursors[0].cursor.line == 3);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("Y".into())));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "abcd\nefgh\nijkl\nmnop",
        "只读页的导航不被拒收，插入被拒收"
    );
}

#[test]
fn wrap_multi_cursor_stays_multi_through_apply_edit_pipeline() {
    use crate::editor::{CursorPos, Motion};
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("foo 111\nfoo 222\nfoo 333".into())),
    );
    {
        let mut h = app.cur_handle.borrow_mut();
        h.set_viewport_width(300.0);
        h.set_viewport_height(220.0);
        h.cursor = CursorPos { line: 0, col: 1 };
        h.set_word_wrap(true);
    }
    dispatch(&mut app, Message::Edit(EditOp::AddNextMatch));
    assert!(
        app.cur_handle.borrow().has_multi(),
        "折行态 AddNextMatch 经应用层闸门不得折叠"
    );
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Down, false)));
    {
        let h = app.cur_handle.borrow();
        assert!(h.has_multi(), "折行态竖向移动经应用层闸门不得折叠");
        assert_eq!(h.extra_cursors.len(), 1);
    }
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.doc.to_text(), "foo 111\nfXoo 222\nfooX 333");
        assert!(h.has_multi(), "折行态同步输入不折叠");
    }
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "foo 111\nfoo 222\nfoo 333"
    );
}

/// P326：撤销→重做的往返**逐格**保住附加光标集。
///
/// 缺陷形状（改前）：`apply_edit` 的多光标存活白名单不含 Undo/Redo ⇒ 闸门先把
/// 活集合清成空，随后 `undo()` 把这份**空集合**记进 redo 栈（它要的是"改后"那一套
/// 位置），重做时换回来的就是空 ⇒ 多光标全灭，且两侧栈同时被污染。
/// 同一条性质在 `editor/cursors_tests.rs` 里其实早就有人断（`extra_cursors.len()`
/// 在 redo 之后仍是 2），但那一支直调 `EditorCore::redo()`、从不经过这道闸 ⇒
/// 属性断在了错误的层，改前改后都绿。
#[test]
fn multi_undo_redo_round_trip_keeps_the_cursor_set() {
    use crate::editor::{CursorPos, ExtraCursor};
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("foo bar foo baz\n".into())),
    );
    {
        let mut h = app.cur_handle.borrow_mut();
        h.cursor = CursorPos { line: 0, col: 3 };
        h.anchor = Some(CursorPos { line: 0, col: 0 });
        h.extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 0, col: 11 },
            anchor: Some(CursorPos { line: 0, col: 8 }),
        }];
    }
    dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
    let after_doc = app.cur_handle.borrow().doc.to_text();
    let after_state: Vec<(CursorPos, Option<CursorPos>)> = {
        let h = app.cur_handle.borrow();
        h.extra_cursors
            .iter()
            .map(|e| (e.cursor, e.anchor))
            .collect()
    };
    let after_main = app.cur_handle.borrow().cursor;
    // 夹具自证：同步替换真的发生了，且**改后的位置与改前不同**——两者相同的话
    // 下面的位置断言就分辨不出"换回改后"与"换回改前"，等于没牙。
    assert_eq!(after_doc, "XX bar XX baz\n", "夹具前提：两点选区同步替换");
    assert_ne!(
        after_main,
        CursorPos { line: 0, col: 3 },
        "夹具前提：主光标挪过"
    );
    assert_eq!(
        after_state,
        vec![(CursorPos { line: 0, col: 9 }, None)],
        "夹具前提：附加光标落到各自插入尾部"
    );

    dispatch(&mut app, Message::Edit(EditOp::Undo));
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.doc.to_text(), "foo bar foo baz\n", "撤销回到改前正文");
        assert_eq!(h.extra_cursors.len(), 1, "撤销恢复附加光标集");
        assert_eq!(h.cursor, CursorPos { line: 0, col: 3 });
    }

    dispatch(&mut app, Message::Edit(EditOp::Redo));
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.doc.to_text(), after_doc, "重做把正文换回去");
        // 只断"集合非空"会放过"没折叠但换回改前那份"的半修 ⇒ 位置逐格比
        assert_eq!(h.cursor, after_main, "重做落回改后的主光标");
        assert_eq!(h.anchor, None, "重做不留下多余选区");
        let extra: Vec<(CursorPos, Option<CursorPos>)> = h
            .extra_cursors
            .iter()
            .map(|e| (e.cursor, e.anchor))
            .collect();
        assert_eq!(extra, after_state, "重做落回改后的附加光标位置");
    }
}

/// P326 的另一半：闸门不得在 `undo()` **早退之前**清掉集合（栈已空时按撤销
/// 什么都不该发生，光标集也不该被顺手清掉）。与上一条各守一轴：那条盯
/// "往返后位置对不对"，这条盯"没做成的操作也不许留副作用"。
#[test]
fn undo_failure_preserves_the_cursor_set() {
    use crate::editor::{CursorPos, ExtraCursor};
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("abc\n".into())));
    dispatch(&mut app, Message::Edit(EditOp::Undo)); // 撤到底：栈就此为空
    let doc_before = app.cur_handle.borrow().doc.to_text();
    {
        let mut h = app.cur_handle.borrow_mut();
        h.extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 0, col: 2 },
            anchor: None,
        }];
    }
    dispatch(&mut app, Message::Edit(EditOp::Undo)); // 无处可撤
    let h = app.cur_handle.borrow();
    assert!(
        h.has_multi(),
        "失败的撤销不该顺手清掉附加光标集（闸门在 pop 之前就折叠）"
    );
    assert_eq!(h.doc.to_text(), doc_before, "失败的撤销不动正文");
}

/// P326 那一格的**兄弟字段**：附加光标已被挪出 pop 之前的闸门，列块没有。
/// 两处叠着清块——`apply_edit` 的清块白名单不含 Undo/Redo，`undo()` 自己也在
/// pop 之前清——所以按错一下 Ctrl+Z 就吃掉刚框好的矩形，紧接着打字只写进一行
/// 而不是逐行。这里钉应用层那一半（内核那一半见
/// `editor::undo_tests::undo_on_empty_history_changes_nothing_at_all`）。
#[test]
fn undo_failure_preserves_the_column_block() {
    use crate::editor::{BlockSel, CursorPos};
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("abc\n".into())));
    dispatch(&mut app, Message::Edit(EditOp::Undo)); // 撤到底：栈就此为空
    let doc_before = app.cur_handle.borrow().doc.to_text();
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 0, col: 2 },
    });

    dispatch(&mut app, Message::Edit(EditOp::Undo)); // 无处可撤
    assert!(
        app.cur_handle.borrow().has_block(),
        "失败的撤销不该顺手吃掉列块（闸门在 undo() 之前就清）"
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), doc_before);

    // 反面对照：闸门挪位不等于块能跨过正文换血活着——成功的撤销仍须清块，
    // 否则旧坐标系的矩形会作用在新文档上（行号越界即 ropey 越界）。
    // ⚠️ 先手动清掉那块：块态下的 InsertText 会被路由成「逐行替换块内容」，
    // 留着它这一步就不是一次普通编辑了。
    app.cur_handle.borrow_mut().clear_block();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("abc\n".into())));
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 0, col: 2 },
    });
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(
        !app.cur_handle.borrow().has_block(),
        "成功的撤销必须作废旧坐标系的列块"
    );

    // 重做半边同样两处都要放行：成功清块、失败不清块
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 0, col: 2 },
    });
    dispatch(&mut app, Message::Edit(EditOp::Redo)); // 上一步撤下来的货还在栈里
    assert!(
        !app.cur_handle.borrow().has_block(),
        "成功的重做必须清块（同 undo 口径）"
    );
    app.cur_handle.borrow_mut().block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 0, col: 2 },
    });
    dispatch(&mut app, Message::Edit(EditOp::Redo)); // 这一按起重做栈已空
    assert!(
        app.cur_handle.borrow().has_block(),
        "失败的重做不得吃掉列块"
    );
}

#[test]
fn add_next_match_hotkey_dispatch_full_chain() {
    use crate::editor::CursorPos;
    // Ctrl+M 默认键位 → AddNextMatch（注册表默认分发）
    let msg = handle_key_defaults(
        keyboard::Key::Character("m".into()),
        keyboard::Modifiers::CTRL,
    );
    assert!(
        matches!(msg, Some(Message::Edit(EditOp::AddNextMatch))),
        "Ctrl+M 默认分发 add_next_match"
    );
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("foo bar foo".into())),
    );
    // 光标在文本尾 = 词 "foo"（8..11）尾；环形回绕命中开头实例
    dispatch(&mut app, Message::Edit(EditOp::AddNextMatch));
    let dirty_before = app.tab().dirty;
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.extra_cursors.len(), 1, "命中开头实例 (0..3)");
        assert_eq!(
            h.extra_cursors[0].anchor,
            Some(CursorPos { line: 0, col: 0 })
        );
        assert_eq!(h.extra_cursors[0].cursor, CursorPos { line: 0, col: 3 });
    }
    // 再次 Ctrl+M：无更多匹配 → 状态栏提示，集合不动（文档尾部无实例）
    dispatch(&mut app, Message::Edit(EditOp::AddNextMatch));
    assert_eq!(app.cur_handle.borrow().extra_cursors.len(), 1);
    assert!(app.status.contains("匹配"), "无匹配提示上状态栏");
    assert_eq!(app.tab().dirty, dirty_before, "添加匹配纯光标集操作不置脏");
    // 只读页 Ctrl+M 放行（纯导航），同步编辑仍被拒
    dispatch(&mut app, Message::ToggleReadOnly);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "foo bar foo",
        "只读拒收同步编辑"
    );
}

/// 档5 第六笔：块注释切换的全链路。编辑器级用例（`block_tests::toggle_block_comment_*`）
/// 直接调方法，接不上这三格线也照样绿，所以这里钉：
/// ① 注册表 id → 消息那条臂存在（**无默认键不等于没臂**）；
/// ② 走生产消息路真的把成对标记写进正文；
/// ③ 判不出成对标记的语法（Python）拒收**且状态栏看得见**；
/// ④ 只读页拒收（它写正文 ⇒ 归"可变"那一族，由 `edit_op_mutates` 的 fail-safe 兜住）。
#[test]
fn toggle_block_comment_dispatch_chain_refusal_and_read_only() {
    let mk = || {
        crate::hotkeys::dispatch_action("toggle_block_comment", keyboard::Modifiers::empty())
            .expect("注册了 id 就要有分发分支")
    };
    assert!(
        matches!(mk(), Message::Edit(EditOp::ToggleBlockComment)),
        "分发的必须是块注释这一条"
    );

    // ② 生产消息路：打字进正文 → 派发 → 首尾被成对标记包住（无选区＝整篇）
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("alpha\nbeta\n".into())),
    );
    app.cur_handle
        .borrow_mut()
        .set_language_by_name(Some("Java"));
    dispatch(&mut app, mk());
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "/*alpha\nbeta*/\n",
        "开着生产路却没包＝接线断了（编辑器级用例照不出这格）"
    );

    // ③ 这门语法没有可用的成对标记 ⇒ 正文一字不动，但状态栏要给一句话
    let mut py = Editpad::default();
    dispatch(
        &mut py,
        Message::Edit(EditOp::InsertText("def f():".into())),
    );
    py.cur_handle
        .borrow_mut()
        .set_language_by_name(Some("Python"));
    dispatch(&mut py, mk());
    assert_eq!(py.cur_handle.borrow().doc.to_text(), "def f():");
    assert!(
        py.status.contains("块注释"),
        "拒收要看得见，不能按了没反应：{:?}",
        py.status
    );

    // ④ 只读页：写正文的动作必须被拒
    let mut ro = Editpad::default();
    dispatch(&mut ro, Message::Edit(EditOp::InsertText("alpha\n".into())));
    ro.cur_handle
        .borrow_mut()
        .set_language_by_name(Some("Java"));
    dispatch(&mut ro, Message::ToggleReadOnly);
    dispatch(&mut ro, mk());
    assert_eq!(
        ro.cur_handle.borrow().doc.to_text(),
        "alpha\n",
        "只读页被插进了成对标记＝分类漏登记"
    );
}

/// B10 二期首批（拆行多选）的全链路：注册表 id → 消息 → 集合真的建起来，
/// 且只读页放行（它改的是光标，不是正文）。
#[test]
fn split_selection_by_lines_dispatch_chain_and_read_only() {
    use crate::editor::CursorPos;
    // 无默认键 ⇒ 命令面板/设置页赋键是唯一入口，dispatch_action 那条臂必须存在
    let msg =
        crate::hotkeys::dispatch_action("split_selection_by_lines", keyboard::Modifiers::empty())
            .expect("注册了 id 就要有分发分支");
    assert!(
        matches!(msg, Message::Edit(EditOp::SplitSelectionByLines)),
        "分发的必须是拆行这一条"
    );
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("alpha\nbeta\ngamma\n".into())),
    );
    let dirty_before = app.tab().dirty;
    let undo_before = app.cur_handle.borrow().undo_stack.len();
    {
        let mut h = app.cur_handle.borrow_mut();
        h.cursor = CursorPos { line: 0, col: 0 };
        h.anchor = Some(CursorPos { line: 2, col: 1 });
    }
    dispatch(&mut app, msg);
    {
        let h = app.cur_handle.borrow();
        assert_eq!(h.extra_cursors.len(), 2, "三行选区拆出两条附加光标");
        assert_eq!(h.doc.to_text(), "alpha\nbeta\ngamma\n", "拆行不动正文");
        assert_eq!(
            h.undo_stack.len(),
            undo_before,
            "不产快照 ⇒ 撤销不会退到「拆行之前」那种无意义格"
        );
    }
    assert_eq!(app.tab().dirty, dirty_before, "拆行既不置脏也不清脏");
    // 只读页：分类里它属"不改文档"一族 ⇒ 放行（fail-safe 白名单漏登记会被这条逮到）
    dispatch(&mut app, Message::ToggleReadOnly);
    {
        let mut h = app.cur_handle.borrow_mut();
        h.collapse_multi();
        h.cursor = CursorPos { line: 0, col: 0 };
        h.anchor = Some(CursorPos { line: 2, col: 1 });
    }
    let locked = app.t(editpad_core::Key::StDocReadOnlyLocked).to_owned();
    dispatch(&mut app, Message::Edit(EditOp::SplitSelectionByLines));
    assert!(
        app.cur_handle.borrow().has_multi(),
        "只读页要能用拆行做阅读/选行"
    );
    assert_ne!(app.status, locked, "放行却写了拒收提示 ⇒ 其实被总闸挡了");
    // 正对照：同一页上真正的编辑动作会被总闸拒收，且那条提示可观察
    //（否则上面一句断言分不清"放行"与"这条消息压根没接上"）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("Z".into())));
    assert_eq!(app.status, locked, "夹具自检：只读拒收提示应当可见");
    assert!(
        !app.cur_handle.borrow().doc.to_text().contains('Z'),
        "只读页拒收编辑"
    );
}

/// P328 端到端：拆行造出集合 → 连打三个字符 → **一步**撤销整段收回、
/// 一步重做整段放回，且集合全程不丢（P326＋P327＋P328 三条串成一个用户手势）。
#[test]
fn multi_caret_typing_groups_into_one_undo_step_end_to_end() {
    use crate::editor::CursorPos;
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("alpha\nbeta\ngamma\n".into())),
    );
    {
        let mut h = app.cur_handle.borrow_mut();
        h.cursor = CursorPos { line: 0, col: 0 };
        h.anchor = Some(CursorPos { line: 2, col: 1 });
    }
    dispatch(&mut app, Message::Edit(EditOp::SplitSelectionByLines));
    let n = app.cur_handle.borrow().extra_cursors.len();
    assert_eq!(n, 2, "夹具自证：三行拆出两条附加光标");
    let base = app.cur_handle.borrow().undo_stack.len();
    for ch in ["x", "y", "z"] {
        dispatch(&mut app, Message::Edit(EditOp::InsertText(ch.into())));
    }
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "alphaxyz\nbetaxyz\ngammaxyz\n",
        "逐点同步落字"
    );
    assert_eq!(
        app.cur_handle.borrow().undo_stack.len(),
        base + 1,
        "三击只开一个撤销组（改前＝每击一组，打三个字要按三次 Ctrl+Z）"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "alpha\nbeta\ngamma\n",
        "一步收回整段连续输入"
    );
    assert_eq!(
        app.cur_handle.borrow().extra_cursors.len(),
        n,
        "撤销后集合仍在"
    );
    dispatch(&mut app, Message::Edit(EditOp::Redo));
    {
        let h = app.cur_handle.borrow();
        assert_eq!(
            h.doc.to_text(),
            "alphaxyz\nbetaxyz\ngammaxyz\n",
            "重做整段放回"
        );
        assert_eq!(h.extra_cursors.len(), n, "重做后集合仍在（P326 的成组版）");
    }
}

/// P327 的白名单那一格：`apply_edit` 的存活白名单必须含 SplitSelectionByLines。
/// 生产里这条几乎不可见（拆行要先有跨行选区，而任何造选区的动作都已先折叠），
/// 所以只能注入式地摆出"已有集合 + 无选区"这一格：被拒的拆行不得顺手清掉集合。
#[test]
fn split_refusal_keeps_the_existing_cursor_set() {
    use crate::editor::{CursorPos, ExtraCursor};
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("aaa\nbbb\n".into())),
    );
    {
        let mut h = app.cur_handle.borrow_mut();
        h.extra_cursors = vec![ExtraCursor {
            cursor: CursorPos { line: 0, col: 1 },
            anchor: None,
        }];
        h.anchor = None; // 无选区 ⇒ 这一枪必然被拒，正是要看的形状
    }
    dispatch(&mut app, Message::Edit(EditOp::SplitSelectionByLines));
    let h = app.cur_handle.borrow();
    assert!(
        h.has_multi(),
        "被拒的拆行不得折叠已有集合（闸门须让它存活）"
    );
    assert!(
        app.status.contains("选中"),
        "拒绝理由要上状态栏，不能静默，实得：{}",
        app.status
    );
}

/// 裸功能键便捷构造（第 60 轮热键契约放宽后 F 键可作默认键）。
fn key_f5() -> Option<Message> {
    use iced::keyboard::{self, key::Named};
    handle_key_defaults(
        keyboard::Key::Named(Named::F5),
        keyboard::Modifiers::empty(),
    )
}

#[test]
fn copy_path_and_name_flow_and_unnamed_guard() {
    // 未命名页：不写剪贴板，状态栏提示
    let mut app = Editpad::default();
    dispatch(&mut app, Message::CopyFilePath(None));
    assert!(app.status.contains("没有路径"), "未命名页应提示而非静默");
    dispatch(&mut app, Message::CopyFileName(Some(0)));
    assert!(app.status.contains("没有路径"));
    // 命名页：状态栏反馈复制内容（Task 由 dispatch 丢弃，无副作用）
    app.tabs[0].path = Some(std::path::PathBuf::from(r"C:\tmp\note.txt"));
    dispatch(&mut app, Message::CopyFilePath(Some(0)));
    assert_eq!(app.status, r"已复制 C:\tmp\note.txt");
    dispatch(&mut app, Message::CopyFileName(Some(0)));
    assert_eq!(app.status, "已复制 note.txt");
}

#[test]
fn find_all_panel_toggles_and_goto_selects_hit() {
    // 面板开关只在查找栏可见时有意义；跳转按索引直选命中
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FindAllToggled);
    assert!(!app.find_all_visible, "查找栏未开时面板开关是 no-op");

    dispatch(&mut app, Message::FindToggled);
    assert!(app.find_visible);
    dispatch(&mut app, Message::FindAllToggled);
    assert!(app.find_all_visible);
    dispatch(&mut app, Message::FindAllToggled);
    assert!(!app.find_all_visible);

    // 跳转流：命中表 + 编辑器文档就位后，Goto(i) 选中该命中跨度
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("foo bar\nbaz foo\n".into())),
    );
    app.matches = Rc::new(scanned(vec![
        editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 3,
        },
        editpad_core::MatchPos {
            line: 1,
            col: 4,
            len_chars: 3,
        },
    ]));
    dispatch(&mut app, Message::FindAllGoto(1));
    assert_eq!(app.match_idx, Some(1));
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(
            ed.selected_text(),
            Some("foo".to_owned()),
            "Goto 按命中跨度还原选区"
        );
    }
    // 越界索引安全无操作
    dispatch(&mut app, Message::FindAllGoto(99));
    assert_eq!(app.match_idx, Some(1), "越界索引不得改变当前命中");
}

#[test]
fn match_excerpt_windows_around_hit_column() {
    assert_eq!(
        view::match_excerpt("hello world\n", 6, 96),
        "hello world",
        "短行剥行尾原样返回"
    );
    let long: String = {
        let mut s = String::new();
        for i in 0..200 {
            s.push((b'a' + (i % 26) as u8) as char);
        }
        s
    };
    // 命中在正中：内窗 19 字符 + 两端省略号 = 总长 21
    let out = view::match_excerpt(&long, 100, 21);
    assert!(out.starts_with('…') && out.ends_with('…'));
    assert_eq!(out.chars().count(), 21, "双端截断总长 = max_cols");
    // 命中贴近行首：只截尾部，头部不占位（总长 max_cols-1）
    let head = view::match_excerpt(&long, 2, 11);
    assert!(!head.starts_with('…') && head.ends_with('…'));
    assert_eq!(head.chars().count(), 10, "单端截断省一位给内容");
    // 列越界钳制不 panic
    let _ = view::match_excerpt("abc", 999, 10);
}

#[test]
fn line_ops_flow_through_app_update_marking_dirty() {
    // 行操作经统一编辑入口：置脏 + 可撤销语义与普通编辑完全一致
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("甲\n乙\n丙丁".into())),
    );
    assert!(app.any_dirty());
    // 当前行（第 3 行）上移
    dispatch(&mut app, Message::Edit(EditOp::MoveLinesUp));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "甲\n丙丁\n乙");
    // 复制当前行（第 2 行）到其下方
    dispatch(&mut app, Message::Edit(EditOp::DuplicateLines));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "甲\n丙丁\n丙丁\n乙");
    // 删除当前行（副本）
    dispatch(&mut app, Message::Edit(EditOp::DeleteLines));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "甲\n丙丁\n乙");
    // 行删除可经 Ctrl+Z 撤销
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "甲\n丙丁\n丙丁\n乙");
}

#[test]
fn case_convert_and_trim_flow_through_app_update_marking_dirty() {
    // 第 58 轮：大小写/清理经统一编辑入口——置脏、可撤销与普通编辑一致
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("  hello world  ".into())),
    );
    dispatch(
        &mut app,
        Message::Edit(EditOp::ConvertCase(CaseKind::Upper)),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "  HELLO WORLD  ",
        "无选区=整个文档转换"
    );
    assert!(app.any_dirty());
    dispatch(&mut app, Message::Edit(EditOp::TrimLines(TrimMode::Both)));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "HELLO WORLD");
    // 每步都可撤销，且回退精确
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "  HELLO WORLD  ");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "  hello world  ");
}

#[test]
fn sort_and_dedupe_flow_through_app_update_marking_dirty() {
    // 第 59 轮：排序/去重经统一编辑入口——置脏、可撤销与普通编辑一致
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("梨\n苹果\nApple\n苹果".into())),
    );
    assert!(app.any_dirty());
    // 码点序：'A'(0x41) < 梨(U+68A8) < 苹(U+82F9)
    dispatch(
        &mut app,
        Message::Edit(EditOp::SortLines(SortOrder::Ascending)),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "Apple\n梨\n苹果\n苹果",
        "无选区=全文档排序"
    );
    dispatch(&mut app, Message::Edit(EditOp::RemoveDuplicateLines));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "Apple\n梨\n苹果");
    assert!(app.any_dirty(), "去重改动必须保持置脏");
    // 逐步撤销，回退精确
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "Apple\n梨\n苹果\n苹果"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "梨\n苹果\nApple\n苹果"
    );
}

#[test]
fn bookmark_ops_flow_through_app_update_without_dirtying() {
    // 第 60 轮：书签开关/跳转/清除是纯状态操作——不置脏、不排自动保存；
    // 删除标记行是真编辑——置脏 + 可撤销（文本与书签一并找回）
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("甲\n乙\n丙".into())),
    );
    let dirty_after_typing = app.any_dirty();
    assert!(dirty_after_typing);

    // 开关当前行（第 3 行）：不置脏
    dispatch(&mut app, Message::Edit(EditOp::ToggleBookmark));
    assert_eq!(app.cur_handle.borrow().bookmarked_lines(), vec![2]);
    // 唯一书签就是当前行：跳转原地不动（主流口径）
    dispatch(&mut app, Message::Edit(EditOp::BookmarkPrev));
    assert_eq!(app.cur_handle.borrow().cursor.line, 2);
    // 移到第 1 行再标记，从第 3 行向上跳 → 落第 1 行
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::DocStart, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::ToggleBookmark)); // 行0
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::Down, false)));
    dispatch(&mut app, Message::Edit(EditOp::BookmarkPrev));
    assert_eq!(app.cur_handle.borrow().cursor.line, 0);
    assert_eq!(
        app.any_dirty(),
        dirty_after_typing,
        "书签操作不得改变置脏态"
    );
    // 清除全部：同样不置脏
    dispatch(&mut app, Message::Edit(EditOp::BookmarksClearAll));
    assert!(app.cur_handle.borrow().bookmarked_lines().is_empty());

    // 标记首尾两行后删除标记行：置脏 + 撤销找回
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::DocStart, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::ToggleBookmark)); // 行0
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(Motion::DocEnd, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::ToggleBookmark)); // 行2
    dispatch(&mut app, Message::Edit(EditOp::RemoveBookmarkedLines));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "乙\n",
        "只删标记行，中间行连同其行尾保留"
    );
    assert!(app.any_dirty(), "删除标记行是真编辑");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(ed.doc.to_text(), "甲\n乙\n丙");
        assert_eq!(ed.bookmarked_lines(), vec![0, 2], "撤销一并找回书签");
    }
}

#[test]
fn combo_string_contract_includes_bare_function_keys() {
    // 第 60 轮扩约：无 Ctrl 仅放行 F1~F12（至多带 Shift）；Alt 恒拒；
    // 裸字符键绝不参与热键（打字正文保护）
    use iced::keyboard::{self, key::Named, Modifiers};
    let f2 = || keyboard::Key::Named(Named::F2);
    assert_eq!(
        combo_string(Modifiers::empty(), &f2()),
        Some("F2".to_owned())
    );
    assert_eq!(
        combo_string(Modifiers::SHIFT, &f2()),
        Some("Shift+F2".to_owned())
    );
    assert_eq!(
        combo_string(Modifiers::CTRL, &f2()),
        Some("Ctrl+F2".to_owned())
    );
    assert_eq!(
        combo_string(Modifiers::CTRL | Modifiers::SHIFT, &f2()),
        Some("Ctrl+Shift+F2".to_owned())
    );
    // Alt 恒拒（AltGr 保护）
    assert_eq!(combo_string(Modifiers::ALT, &f2()), None);
    assert_eq!(combo_string(Modifiers::CTRL | Modifiers::ALT, &f2()), None);
    // 无 Ctrl 的非功能键一律拒绝
    let home = keyboard::Key::Named(Named::Home);
    assert_eq!(combo_string(Modifiers::empty(), &home), None);
    let letter = keyboard::Key::Character("a".into());
    assert_eq!(combo_string(Modifiers::empty(), &letter), None);
    assert_eq!(combo_string(Modifiers::SHIFT, &letter), None);
}

/// 第 315 轮 C7：`Ctrl+H` 是 Markdown 预览的默认键——注册的**这一条**消息，
/// 不是「有某个分支」。闸门 `hotkey_actions_all_dispatch_through_handle_key`
/// 只断"有消息"，指不出它发错给了谁。
#[test]
fn ctrl_h_opens_the_markdown_preview_message() {
    let (mods, key) = parse_combo_for_test("Ctrl+H");
    assert!(
        matches!(
            handle_key_defaults(key, mods),
            Some(Message::PreviewToggled)
        ),
        "Ctrl+H 应发到预览开关"
    );
}

/// 第 315 轮 C0：反引号进了热键系统（Markdown 行内代码的默认键）。
/// 三处口径必须一致——`combo_string` 报的串、注册表里写的串、core
/// `normalize_combo` 认的串：漏任何一侧，要么按下无响应，要么设置页赋不上键。
#[test]
fn backquote_joins_the_combo_whitelist() {
    use iced::keyboard::{self, Modifiers};
    let grave = keyboard::Key::Character("`".into());
    assert_eq!(
        combo_string(Modifiers::CTRL, &grave),
        Some("Ctrl+Backquote".to_owned())
    );
    // 裸反引号还是打字正文，无 Ctrl 一律不参与热键
    assert_eq!(combo_string(Modifiers::empty(), &grave), None);
    // 注册表写法能被测试解析器还原成同一个按键，再报回同一个规范串
    let (mods, key) = parse_combo_for_test("Ctrl+Backquote");
    assert_eq!(combo_string(mods, &key), Some("Ctrl+Backquote".to_owned()));
}

// ---------- P12 高亮后台分批补建 ----------

/// 构造一个启用了 Rust 语法高亮的 N 行文档应用，返回 (状态, 当时代次)。
fn app_with_rs_doc(lines: usize) -> (Editpad, u64) {
    let app = Editpad::default();
    let text = "fn f(x: f64) -> f64 { x /* 注释 */ }\n".repeat(lines);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str(&text));
        ed.set_language(Some("rs"));
    }
    let gen = app
        .cur_handle
        .borrow()
        .highlight_generation()
        .expect("已启用高亮");
    (app, gen)
}

fn pave_payload(app: &Editpad, batch: usize) -> (HlPavePayload, u64) {
    let (gen, highlighter) = app
        .cur_handle
        .borrow()
        .highlight_pave_snapshot()
        .expect("已启用高亮");
    let doc = app.cur_handle.borrow().doc.clone();
    (
        HlPavePayload {
            gen,
            tab_id: app.tabs[0].id,
            doc,
            highlighter,
            total_lines: app.cur_handle.borrow().doc.line_count(),
            cancelled: Arc::new(AtomicBool::new(false)),
            batch_strides: batch,
        },
        gen,
    )
}

#[test]
fn hl_pave_stream_reports_progress_then_installs_final_state() {
    let (mut app, _) = app_with_rs_doc(600);
    let (payload, gen) = pave_payload(&app, 1);

    // 调度登记：HighlightPaveNeeded 应把任务记入在途（幂等性另有专测）
    dispatch(&mut app, Message::HighlightPaveNeeded);
    assert!(app.hl_paving.is_some(), "应登记在途铺建任务");

    // 直接驱动一次完整流并逐条喂给 update（模拟运行时投递）
    let messages = block_on(async {
        let (mut tx, mut rx) = iced::futures::channel::mpsc::channel::<Message>(64);
        drive_hl_pave(payload, pave_run, &mut tx).await;
        drop(tx);
        let mut collected = Vec::new();
        while let Some(message) = rx.next().await {
            collected.push(message);
        }
        collected
    });

    // 600 行 → 4 个完整档位（P147 约定：k 覆盖 [(k-1)*128, k*128)），
    // batch=1 → 4 条进度 + 恰好 1 条完成
    let progresses: Vec<u64> = messages
        .iter()
        .filter_map(|m| match m {
            Message::HlPaveProgress(g, done) => {
                assert_eq!(*g, gen, "进度消息必须携带调度代次");
                Some(*done)
            }
            _ => None,
        })
        .collect();
    assert_eq!(progresses, vec![1, 2, 3, 4], "进度应为累计档位数");
    let dones: Vec<_> = messages
        .iter()
        .filter_map(|m| match m {
            Message::HlPaved(g, _, _) => Some(*g),
            _ => None,
        })
        .collect();
    assert_eq!(dones, vec![gen], "恰好一条完成消息且代次一致");

    // 进度消息刷新状态栏；完成消息安装成果并解除登记
    for message in messages {
        dispatch(&mut app, message);
    }
    assert!(
        matches!(app.status.as_str(), "语法分析中…100%（后台）" | ""),
        "铺建完成后状态应归位，实际 {:?}",
        app.status
    );
    assert_eq!(app.hl_paving, None, "完成后必须解除在途登记");
    assert_eq!(
        app.cur_handle.borrow().highlight_checkpoints_len(),
        Some(1 + 4),
        "初始检查点 + 4 个后台档位（P147 检查点覆盖约定）"
    );
}

#[test]
fn stale_hl_pave_result_is_dropped_after_generation_change() {
    let (mut app, gen0) = app_with_rs_doc(600);
    dispatch(&mut app, Message::HighlightPaveNeeded);
    assert_eq!(app.hl_paving, Some(gen0));

    // 编辑换代：真实编辑触发 invalidate_from → 换代
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert_ne!(
        app.cur_handle.borrow().highlight_generation(),
        Some(gen0),
        "编辑必须换代"
    );
    let len_now = app.cur_handle.borrow().highlight_checkpoints_len();

    // 迟到的旧代成果（内容无关紧要，代次闸门负责拒收）
    let (stale_payload, _) = pave_payload(&app, 32);
    let mut enriched_hl = stale_payload.highlighter.clone();
    enriched_hl.advance_checkpoints(4, 600, &mut |i| format!("let e{i} = {i};"));
    let tid = app.tabs[0].id;
    dispatch(&mut app, Message::HlPaved(gen0, tid, Box::new(enriched_hl)));

    assert_eq!(app.hl_paving, None, "过期任务的登记必须解除");
    assert_eq!(
        app.cur_handle.borrow().highlight_checkpoints_len(),
        len_now,
        "换代后的迟到成果不得覆盖当前高亮器"
    );
}

#[test]
fn cancelled_hl_pave_skips_work_but_still_replies_done() {
    let (app, _) = app_with_rs_doc(600);
    let (payload, _gen) = pave_payload(&app, 1);
    payload.cancelled.store(true, Ordering::Relaxed);
    let base_len = payload.highlighter.checkpoints_len();

    let messages = block_on(async {
        let (mut tx, mut rx) = iced::futures::channel::mpsc::channel::<Message>(64);
        drive_hl_pave(payload, pave_run, &mut tx).await;
        drop(tx);
        let mut collected = Vec::new();
        while let Some(message) = rx.next().await {
            collected.push(message);
        }
        collected
    });

    assert!(
        messages
            .iter()
            .all(|m| !matches!(m, Message::HlPaveProgress(..))),
        "被取消的任务不得产出任何推进进度"
    );
    let dones = messages
        .iter()
        .filter(|m| matches!(m, Message::HlPaved(..)))
        .count();
    assert_eq!(dones, 1, "取消也必须回一条完成消息保持「恰好一条」语义");

    // 兜底/取消路径送回的是起点克隆：安装它等于无变化，UI 不受损
    if let Some(Message::HlPaved(_, _, hl)) = messages.into_iter().next() {
        assert_eq!(hl.checkpoints_len(), base_len);
    }
}

#[test]
fn hl_pave_runner_panic_still_replies_done() {
    // 推进函数崩溃也必须回完成消息（起点克隆兜底），
    // 否则「语法分析中…」永不解除——P5/P10 同款契约
    let (mut app, _) = app_with_rs_doc(600);
    let (payload, gen) = pave_payload(&app, 1);
    let base_len = payload.highlighter.checkpoints_len();

    let messages = block_on(async {
        let (mut tx, mut rx) = iced::futures::channel::mpsc::channel::<Message>(64);
        drive_hl_pave(
            payload,
            |_payload, _report| -> editpad_core::LazyHighlighter { panic!("模拟铺建崩溃") },
            &mut tx,
        )
        .await;
        drop(tx);
        let mut collected = Vec::new();
        while let Some(message) = rx.next().await {
            collected.push(message);
        }
        collected
    });

    assert_eq!(messages.len(), 1, "panic 后只应有兜底完成消息");
    match &messages[0] {
        Message::HlPaved(g, _, hl) => {
            assert_eq!(*g, gen);
            assert_eq!(hl.checkpoints_len(), base_len, "兜底必须是未推进的起点");
        }
        other => panic!("应为 HlPaved，实际 {other:?}"),
    }

    // 喂给 update 后登记解除、状态归零（不卡死）
    dispatch(&mut app, messages.into_iter().next().unwrap());
    assert_eq!(app.hl_paving, None);
}

#[test]
fn schedule_highlight_pave_is_idempotent_until_generation_changes() {
    let (mut app, _) = app_with_rs_doc(600);

    // 首次调度 + 同代重发：不得作废旧任务（取消标志不变、代次不变）
    dispatch(&mut app, Message::HighlightPaveNeeded);
    let flag_first = app.hl_pave_cancel.clone();
    let slot_first = app.hl_paving;
    dispatch(&mut app, Message::HighlightPaveNeeded);
    assert!(
        Arc::ptr_eq(&flag_first, &app.hl_pave_cancel),
        "同代重复请求必须幂等跳过"
    );
    assert_eq!(app.hl_paving, slot_first);

    // 编辑换代后再发：旧任务作废（换新取消标志）、新代次重新出发
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    dispatch(&mut app, Message::HighlightPaveNeeded);
    assert!(
        !Arc::ptr_eq(&flag_first, &app.hl_pave_cancel),
        "换代后必须重排新任务"
    );
    assert_ne!(app.hl_paving, slot_first, "新任务应携带换代后的代次");

    // 纯文本文档（无高亮器）：请求直接清空登记不派发
    let mut plain = Editpad::default();
    plain
        .cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("plain text only\n"));
    dispatch(&mut plain, Message::HighlightPaveNeeded);
    assert_eq!(plain.hl_paving, None);
}

#[test]
fn enter_and_tab_map_to_smart_indent_ops() {
    use iced::keyboard::{self, key::Named};
    let none = keyboard::Modifiers::empty();
    let shift = keyboard::Modifiers::SHIFT;
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::Enter), none),
        Some(Message::Edit(EditOp::Enter))
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::Tab), none),
        Some(Message::Edit(EditOp::TabKey(false)))
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::Tab), shift),
        Some(Message::Edit(EditOp::TabKey(true)))
    ));
}

#[test]
fn word_motion_and_delete_word_hotkeys_dispatch() {
    // P122：Ctrl+←/→ 词导航、Ctrl+Backspace/Delete 删词（Backspace
    // 新入组合键白名单）
    use iced::keyboard::{self, key::Named};
    let ctrl = keyboard::Modifiers::CTRL;
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::ArrowLeft), ctrl),
        Some(Message::Edit(EditOp::Motion(Motion::WordLeft, false)))
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::ArrowRight), ctrl),
        Some(Message::Edit(EditOp::Motion(Motion::WordRight, false)))
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::Backspace), ctrl),
        Some(Message::Edit(EditOp::DeleteWordLeft))
    ));
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Named(Named::Delete), ctrl),
        Some(Message::Edit(EditOp::DeleteWordRight))
    ));
}

#[test]
fn insert_key_toggles_overwrite_mode() {
    use iced::keyboard::{self, key::Named};
    assert!(matches!(
        handle_key_defaults(
            keyboard::Key::Named(Named::Insert),
            keyboard::Modifiers::empty()
        ),
        Some(Message::ToggleOverwrite)
    ));
    let mut app = Editpad::default();
    dispatch(&mut app, Message::ToggleOverwrite);
    assert!(app.cur_handle.borrow().overwrite);
    dispatch(&mut app, Message::ToggleOverwrite);
    assert!(!app.cur_handle.borrow().overwrite);
}

#[test]
fn read_only_lock_blocks_edits_but_allows_navigation() {
    // P126：只读总闸——输入/撤销拒收且不置脏，导航/书签照常
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("abc"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(app.cur_handle.borrow().read_only);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "abc", "只读拒收输入");
    assert!(!app.tab().dirty, "被拒动作不得置脏");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "abc", "只读拒收撤销");
    // 纯导航照常
    dispatch(&mut app, Message::Edit(EditOp::Motion(Motion::End, false)));
    assert_eq!(app.cur_handle.borrow().cursor.col, 3);
    // 解除后恢复编辑
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(!app.cur_handle.borrow().read_only);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "abcX");
}

#[test]
fn read_only_lock_blocks_a_drag_that_started_before_the_lock() {
    // P379：拖拽起步判的是**按下那一刻**的锁定态（dnd.rs 的 begin_dnd_at），
    // 释放执行判的是**释放那一刻**的锁定态（apply_edit 总闸）。中途一次
    // Ctrl+R 上锁后，这次释放仍把字搬走并置脏＝只读页被改＋自动保存覆写磁盘。
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("abcd\nefgh\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 自证这确实是一次已经起步的拖拽（未锁态下候选→超阈值→拖拽态）
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 1 });
        ed.cursor = crate::editor::CursorPos { line: 0, col: 3 };
        assert!(
            ed.begin_dnd_at(crate::editor::CursorPos { line: 0, col: 2 }),
            "夹具自证：未锁时拖拽应能起步"
        );
        assert!(ed.update_dnd(60.0, 60.0), "夹具自证：越过阈值应进入拖拽态");
        assert!(ed.dnd.as_ref().unwrap().started);
        // 视图侧在发布释放消息之前就 take 掉了会话
        ed.dnd.take();
    }
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(app.cur_handle.borrow().read_only, "夹具自证：中途上锁成功");
    let locked = app.t(editpad_core::Key::StDocReadOnlyLocked).to_owned();
    // 两个变体各钉一格：move 改内容，copy **也**改内容（在落点插入一份）
    for copy in [false, true] {
        dispatch(
            &mut app,
            Message::Edit(EditOp::DropSelection {
                line: 1,
                col: 2,
                copy,
            }),
        );
        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            "abcd\nefgh\n",
            "锁定之后 copy={copy} 都搬不动字"
        );
        assert!(
            !app.tab().dirty,
            "被拒动作不得置脏（脏一次＝排一次自动保存）"
        );
        assert_eq!(app.status, locked, "被拒要出声，与其余写操作同口径");
    }
    // 反面对照：解锁后同一手势照旧生效（挡住"拖拽一律拒收"这种过窄修法）
    dispatch(&mut app, Message::ToggleReadOnly);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 1 });
        ed.cursor = crate::editor::CursorPos { line: 0, col: 3 };
    }
    dispatch(
        &mut app,
        Message::Edit(EditOp::DropSelection {
            line: 1,
            col: 2,
            copy: false,
        }),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "ad\nefbcgh\n",
        "解锁后拖拽仍照常"
    );
    assert!(app.tab().dirty);
}

/// 把一次「已起步的拖拽」摆到给定 app 上：选区在 0 行、落点在 `drop_line` 行。
/// 落点是上一次鼠标移动时算好的（视图侧 `update_dnd` 写的就是这个字段），
/// 本函数直接摆它＝把时间拨到「鼠标已经拖到那一行」那一刻。
fn start_drag_to_line(app: &mut Editpad, drop_line: usize) {
    let mut ed = app.cur_handle.borrow_mut();
    // 同一夹具里可能已经挂着一份会话（正对照那一格就是先验证"会话还活着"）
    ed.cancel_dnd();
    ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 1 });
    ed.cursor = crate::editor::CursorPos { line: 0, col: 3 };
    assert!(
        ed.begin_dnd_at(crate::editor::CursorPos { line: 0, col: 2 }),
        "夹具自证：拖拽应能起步"
    );
    let d = ed.dnd.as_mut().unwrap();
    d.started = true;
    d.drop = crate::editor::CursorPos {
        line: drop_line,
        col: 0,
    };
}

/// 装载一份三行文档并把当前页命名起来（与同文件那几条拖拽用例同一夹具口径）。
fn loaded_three_line_app(tag_path: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(PathBuf::from(tag_path)));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("abcd\nefgh\nijkl\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app
}

/// 拖拽会话的落点属于**按下与拖动那一刻**的那套坐标系：正文一变就该作废它。
/// `EditorCore::cancel_dnd` 的注释从这条功能落地起就写着「Esc／其他键按下」取消，
/// 而当时只实现了 Esc 那一条腿（`E::CancelBlock` 臂）——按住左键期间键盘事件照旧
/// 进得来（`Message::KeyPressed` 开头只看热键捕获态与面板态，既不闸 `busy`
/// 也不看在途拖拽），于是「拖住的同时按一下」会让落点那一行不再存在，
/// 或者指的是另一行内容。
#[test]
fn an_edit_that_lands_while_a_drag_is_pending_voids_the_drop_point() {
    let mut app = loaded_three_line_app("C:/dnd-stale.txt");
    start_drag_to_line(&mut app, 2);

    dispatch(&mut app, Message::Edit(EditOp::InsertText("\n".to_owned())));
    assert!(
        app.cur_handle.borrow().dnd.is_none(),
        "正文真的变了 ⇒ 在途拖拽的落点作废（改前它带着旧行号一直活着，\n        释放时按那个行号去问已经不存在的那一行）"
    );
    // 这条纪律只收会话，不顺手改选区以外的账：置脏与版本照常推进
    assert!(app.tab().dirty, "被插入的这一改本身仍要置脏");
}

/// 与上一条**对称**的那一半：**没改成正文**的动作不许吃掉在途拖拽
/// （P351／P463／P377 那条「没有后果的动作不许留后果」）。
/// 两格各钉一条早退出路，末尾再给一格正对照＝闸门不许排在改动判定之前。
#[test]
fn an_edit_that_changed_nothing_keeps_the_pending_drag_session() {
    // ① 撤销栈是空的：这一按连正文都没碰
    let mut app = loaded_three_line_app("C:/dnd-undo.txt");
    start_drag_to_line(&mut app, 2);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(
        app.cur_handle.borrow().dnd.is_some(),
        "失败的撤销不许吃掉这次拖拽（会话作废是「正文变了」的后果，这里没变）"
    );

    // ② 只读页：总闸在改动之前就拒收，同样不许留痕迹
    let mut app2 = loaded_three_line_app("C:/dnd-locked.txt");
    start_drag_to_line(&mut app2, 2);
    dispatch(&mut app2, Message::ToggleReadOnly);
    let before = app2.cur_handle.borrow().doc.to_text();
    dispatch(
        &mut app2,
        Message::Edit(EditOp::InsertText("\n".to_owned())),
    );
    assert!(
        app2.cur_handle.borrow().dnd.is_some(),
        "被拒的编辑同样不许吃会话"
    );
    assert_eq!(
        app2.cur_handle.borrow().doc.to_text(),
        before,
        "夹具自证：这一按确实一个字都没写"
    );

    // 正对照：解锁后同一击既改正文、也作废会话（挡住"闸在开头一律收"那种修法）
    dispatch(&mut app2, Message::ToggleReadOnly);
    start_drag_to_line(&mut app2, 2);
    dispatch(
        &mut app2,
        Message::Edit(EditOp::InsertText("\n".to_owned())),
    );
    assert!(
        app2.cur_handle.borrow().dnd.is_none(),
        "真的改到正文就该作废"
    );
}

#[test]
fn edit_op_mutates_classification_is_failsafe() {
    // P126：白名单外默认按可变拒绝（fail-safe）——新变体忘登记时
    // 只读误伤导航会被本测试的显式断言暴露
    assert!(crate::update::edit_op_mutates(&EditOp::InsertText(
        "a".into()
    )));
    assert!(crate::update::edit_op_mutates(&EditOp::Undo));
    assert!(crate::update::edit_op_mutates(&EditOp::Redo));
    assert!(crate::update::edit_op_mutates(&EditOp::Enter));
    // 档5 第六笔：块注释切换写正文 ⇒ 必须归在"可变"那一侧（只读页要拒收）。
    // 这条断言的意义是**显式**：fail-safe 默认也会拒，但默认挡住不等于登记过，
    // 哪天白名单被反着改写（默认放行）它就漏了。
    assert!(crate::update::edit_op_mutates(&EditOp::ToggleBlockComment));
    assert!(crate::update::edit_op_mutates(&EditOp::DeleteWordLeft));
    assert!(!crate::update::edit_op_mutates(&EditOp::Motion(
        Motion::Left,
        false
    )));
    assert!(!crate::update::edit_op_mutates(&EditOp::SelectAll));
    assert!(!crate::update::edit_op_mutates(&EditOp::ToggleBookmark));
    assert!(!crate::update::edit_op_mutates(
        &EditOp::CopyBookmarkedLines
    ));
    assert!(!crate::update::edit_op_mutates(
        &EditOp::JumpToMatchingBracket
    ));
    assert!(!crate::update::edit_op_mutates(&EditOp::CancelBlock));
    // B10：添加下一匹配只动光标集，不改文档（只读页放行）
    assert!(!crate::update::edit_op_mutates(&EditOp::AddNextMatch));
    // B10 二期首批：拆行多选同族——只把选区换成「每行一条光标」，正文一字不动
    assert!(!crate::update::edit_op_mutates(
        &EditOp::SplitSelectionByLines
    ));
    // P379：拖拽释放两个变体都改内容（move 先删后插、copy 在落点插一份）
    // ⇒ 白名单里不该有它。这一格此前是反向断言的缺席＝注释说"一律按可变
    // 处理"而代码把它放进了"不改内容"，两个变体各钉一次防"只修一半"。
    assert!(crate::update::edit_op_mutates(&EditOp::DropSelection {
        line: 0,
        col: 0,
        copy: false,
    }));
    assert!(crate::update::edit_op_mutates(&EditOp::DropSelection {
        line: 0,
        col: 0,
        copy: true,
    }));
    // P310（A6）：命中→书签是标注、复制命中行是纯读取 ⇒ 同族放行
    assert!(!crate::update::edit_op_mutates(
        &EditOp::MarkHitLinesAsBookmarks
    ));
    assert!(!crate::update::edit_op_mutates(&EditOp::CopyHitLines));
    // 第 401 轮：对齐会重排正文里的空白 ⇒ 属"可变"那一侧（只读页要拒收）。
    // fail-safe 默认也会拦，这一格是**显式登记**：哪天白名单反着写，它当场红。
    assert!(crate::update::edit_op_mutates(&EditOp::AlignColumns));
}

#[test]
fn fuzzy_score_ranks_subsequence_and_rejects_missing() {
    // 子序列命中、连续串加分、词首加分、完全不匹配拒绝
    assert!(crate::fuzzy_score("切换只读锁定（Ctrl+R 解除）", "只读").is_some());
    assert!(
        crate::fuzzy_score("切换只读锁定", "read").is_none(),
        "中文标题不命中英文"
    );
    let direct = crate::fuzzy_score("command_palette", "cpal");
    assert!(direct.is_some());
    // 连续命中得分高于离散命中（同为子序列）
    let consecutive = crate::fuzzy_score("abcdef", "abc").unwrap();
    let discrete = crate::fuzzy_score("aXbXc", "abc").unwrap();
    assert!(consecutive > discrete);
    // 空查询全过
    assert_eq!(crate::fuzzy_score("任意", ""), Some(0));
}

#[test]
fn palette_open_filter_execute_and_tabs_mode() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("base"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 命令模式：打开即列出全部注册表动作，聚焦自动请求
    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::Commands),
    );
    assert!(app.palette_visible);
    let all = app.palette_filtered().len();
    assert!(all > 60, "注册表全量命令应入面板，实际 {all}");
    // 过滤：只读命令可被中文检索
    dispatch(&mut app, Message::PaletteInputChanged("只读".into()));
    let filtered = app.palette_filtered();
    assert!(!filtered.is_empty(), "中文模糊检索应命中只读命令");
    assert!(filtered.iter().all(|e| e.command_id.is_some()));
    // 执行选中命令（首个含「只读」的应为 toggle_read_only）
    dispatch(&mut app, Message::PaletteExecute);
    assert!(!app.palette_visible, "执行后面板关闭");
    assert!(
        app.cur_handle.borrow().read_only,
        "「只读」首条应执行 toggle_read_only"
    );
    // 标签模式：列出当前会话页并执行 SwitchTab
    dispatch(&mut app, Message::NewTab);
    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::Tabs),
    );
    assert_eq!(app.palette_mode, crate::state::PaletteMode::Tabs);
    assert_eq!(app.palette_filtered().len(), 2, "两个标签页全部列出");
    dispatch(&mut app, Message::PaletteInputChanged("a.txt".into()));
    assert_eq!(app.palette_filtered().len(), 1, "按文件名过滤");
    dispatch(&mut app, Message::PaletteExecute);
    assert!(!app.palette_visible);
    // 选中第 0 页（a.txt 是唯一过滤结果）
    assert_eq!(app.tabs.len(), 2);
}

// ---------- P135：拖拽移动/复制选区（路线图 B8） ----------

#[test]
fn drop_selection_move_via_apply_edit_marks_dirty_and_single_undo() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/dnd.txt")));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("abcd\nefgh\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 造选区 "bc"（0,1)-(0,3)
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 1 });
        ed.cursor = crate::editor::CursorPos { line: 0, col: 3 };
    }
    // 拖拽移动到行 1 列 2（"ef" 之后）
    dispatch(
        &mut app,
        Message::Edit(crate::editor::EditOp::DropSelection {
            line: 1,
            col: 2,
            copy: false,
        }),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "ad\nefbcgh\n");
    assert!(app.tab().dirty, "移动 = 编辑，应置脏");
    // 单快照：一次撤销整体还原
    dispatch(&mut app, Message::Edit(crate::editor::EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "abcd\nefgh\n");
    // 复制变体：源保留
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 1 });
        ed.cursor = crate::editor::CursorPos { line: 0, col: 3 };
    }
    dispatch(
        &mut app,
        Message::Edit(crate::editor::EditOp::DropSelection {
            line: 1,
            col: 2,
            copy: true,
        }),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "abcd\nefbcgh\n");
}

/// P463（应用层后果）：新建的空白页上点〔删除空行〕——文档一字未动，
/// 但改前那条 no-op 返回 true，于是 `update/edit.rs` 照样置脏并 `note_mutation()`
/// 排一次自动保存：标签出现 ● 、关窗无谓拦截。
/// 上面 `block_tests::p463_...` 盯编辑器层的快照，这一格盯用户看得见的那两个后果。
#[test]
fn deleting_empty_lines_on_a_fresh_empty_page_leaves_it_clean() {
    let mut app = Editpad::default();
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "",
        "夹具自证：新页就是空文档"
    );
    assert!(!app.tab().dirty, "夹具自证：刚建出来不该带脏");
    dispatch(
        &mut app,
        Message::Edit(EditOp::DeleteEmptyLines(BlankKind::Empty)),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "");
    assert!(!app.tab().dirty, "空文档点删除空行＝不许置脏");
    dispatch(
        &mut app,
        Message::Edit(EditOp::DeleteEmptyLines(BlankKind::Whitespace)),
    );
    assert!(!app.tab().dirty, "含空白口径同样不许置脏");
}
