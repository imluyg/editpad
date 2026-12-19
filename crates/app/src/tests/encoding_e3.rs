//! M1/E3：按编码重新打开的后台任务、菜单/命令面板入口、脏页确认与状态安全。

use super::*;
use editpad_core::{Document, LineEnding, TextEncoding as TE};
use iced::keyboard::{self, Modifiers};

fn legacy_fixtures() -> [(TE, &'static [u8], &'static str); 4] {
    [
        (
            TE::BIG5,
            &[
                0xc1, 0x63, 0xc5, 0xe9, 0xa4, 0xa4, 0xa4, 0xe5, 0xb4, 0xfa, 0xb8, 0xd5, 0xa1, 0x47,
                0xc3, 0xe4, 0xac, 0xc9, 0xbd, 0x73, 0xbd, 0x58,
            ],
            "繁體中文測試：邊界編碼",
        ),
        (
            TE::SHIFT_JIS,
            &[
                0x93, 0xfa, 0x96, 0x7b, 0x8c, 0xea, 0x82, 0xcc, 0x83, 0x65, 0x83, 0x58, 0x83, 0x67,
                0x81, 0x46, 0x83, 0x56, 0x83, 0x74, 0x83, 0x67, 0x4a, 0x49, 0x53,
            ],
            "日本語のテスト：シフトJIS",
        ),
        (
            TE::EUC_JP,
            &[
                0xc6, 0xfc, 0xcb, 0xdc, 0xb8, 0xec, 0xa5, 0xc6, 0xa5, 0xb9, 0xa5, 0xc8, 0xa1, 0xa7,
                0x45, 0x55, 0x43, 0x2d, 0x4a, 0x50, 0xa4, 0xce, 0xb6, 0xad, 0xb3, 0xa6,
            ],
            "日本語テスト：EUC-JPの境界",
        ),
        (
            TE::EUC_KR,
            &[
                0xc7, 0xd1, 0xb1, 0xb9, 0xbe, 0xee, 0x20, 0xc5, 0xd7, 0xbd, 0xba, 0xc6, 0xae, 0x3a,
                0x20, 0x45, 0x55, 0x43, 0x2d, 0x4b, 0x52, 0x20, 0xb0, 0xe6, 0xb0, 0xe8,
            ],
            "한국어 테스트: EUC-KR 경계",
        ),
    ]
}

fn seed_named_app(tag: &str, text: &str, label: &str) -> (Editpad, PathBuf) {
    let dir = scratch_dir(tag);
    let path = dir.join("note.txt");
    std::fs::write(&path, text.as_bytes()).unwrap();
    seed_existing_named_app(&path, text, label)
}

fn seed_existing_named_app(path: &Path, text: &str, label: &str) -> (Editpad, PathBuf) {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.to_path_buf()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((Document::from_str(text), String::new(), label.to_owned())),
        ),
    );
    assert!(!app.busy, "夹具：装载必须已收口");
    assert!(app.active_load.is_none());
    (app, path.to_path_buf())
}

/// 跑生产后台加载流（build_load_stream → 真实 core 读盘线程）并把完成消息送回 update。
fn finish_active_load(app: &mut Editpad) {
    let job = app.active_load.clone().expect("夹具：应有在途加载任务");
    let messages = block_on(async {
        use iced::futures::StreamExt;
        let mut stream = Box::pin(crate::load::build_load_stream(&job));
        let mut out = Vec::new();
        while let Some(message) = stream.next().await {
            out.push(message);
        }
        out
    });
    for message in messages {
        dispatch(app, message);
    }
}

fn finish_manual_save_ok(app: &mut Editpad) -> TE {
    let tab = app.tab();
    let enc = tab
        .pending_save_encoding
        .expect("Ctrl+S 必须记录本次实际使用的编码");
    let doc = tab.editor.borrow().doc.clone();
    let id = tab.id;
    let version = tab.version;
    let path = tab.path.clone().expect("命名页应有写盘目标");
    let notice =
        editpad_core::save_document_with_encoding(&path, &doc, enc).map_err(|e| e.to_string());
    dispatch(app, Message::Saved(id, version, notice));
    assert!(!app.busy, "保存回报后必须收口 busy");
    enc
}

fn click_row(messages: &mut Vec<Message>, ui: &mut ViewTree, rect: iced::Rectangle) {
    for y in (rect.y as usize + 2..(rect.y + rect.height) as usize - 2).step_by(4) {
        let at = iced::Point::new(rect.x + rect.width / 2.0, y as f32);
        messages.extend(ui.send(
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
            at,
        ));
        messages.extend(ui.send(
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                iced::mouse::Button::Left,
            )),
            at,
        ));
    }
}

#[test]
fn e3_reopen_command_is_discoverable_bilingual_keyless_and_bindable() {
    use crate::hotkeys::{dispatch_action, palette_commands, HOTKEY_ACTIONS};
    use crate::state::PaletteMode;
    use editpad_core::{Key, Lang};

    let action = HOTKEY_ACTIONS
        .iter()
        .find(|a| a.id == "reopen_with_encoding")
        .expect("按编码重新打开必须注册为可赋键动作");
    assert!(action.default_combos.is_empty(), "新动作不抢占默认键");
    for lang in [Lang::ZhCn, Lang::En] {
        let title = palette_commands(lang)
            .into_iter()
            .find(|c| c.id == "reopen_with_encoding")
            .expect("命令面板必须列出按编码重新打开")
            .title;
        assert_eq!(title, Key::HkReopenWithEncoding.text(lang));
        assert!(!title.is_empty());
        if lang == Lang::En {
            assert!(!title
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
        }
    }
    for key in [
        Key::MenuReopenWithEncoding,
        Key::HkReopenWithEncoding,
        Key::ReopenEncodingConfirmPrefix,
        Key::ReopenEncodingConfirmMiddle,
        Key::ReopenEncodingConfirmSuffix,
        Key::ButtonDiscardAndReopen,
        Key::StUntitledReopenEncoding,
        Key::StReopenFailed,
    ] {
        assert!(!key.text(Lang::ZhCn).is_empty(), "缺中文文案：{key:?}");
        let en = key.text(Lang::En);
        assert!(!en.is_empty(), "缺英文文案：{key:?}");
        assert!(
            !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "英文文案不许夹汉字：{en:?}"
        );
    }

    let msg =
        dispatch_action("reopen_with_encoding", Modifiers::empty()).expect("动作必须走到分发臂");
    assert!(matches!(msg, Message::ReopenEncodingMenu));

    let (mut app, _path) = seed_named_app("e3-palette", "内容", "UTF-8");
    dispatch(&mut app, msg);
    assert!(app.palette_visible, "命令必须打开九编码选择面板");
    assert_eq!(app.palette_mode, PaletteMode::ReopenEncoding);
    let entries = app.palette_all_entries();
    assert_eq!(entries.len(), TE::ALL.len());
    for (i, enc) in TE::ALL.iter().enumerate() {
        assert_eq!(entries[i].encoding_index, Some(i));
        assert_eq!(entries[i].title, enc.label());
    }
    let shj = TE::ALL.iter().position(|e| *e == TE::SHIFT_JIS).unwrap();
    dispatch(&mut app, Message::PalettePick(shj));
    assert!(!app.palette_visible, "选编码后面板收起");
    assert_eq!(
        app.active_load.as_ref().and_then(|j| j.encoding),
        Some(TE::SHIFT_JIS),
        "选中项必须作为目标编码随后台任务走"
    );
    dispatch(&mut app, Message::CancelLoad);

    // 可赋键：F1 无默认占用；赋上后真实按键通道走到同一消息。
    let mut bind = Editpad::default();
    let cfg = scratch_dir("e3-hotkey-config").join("config.toml");
    bind.settings_path_override = Some(cfg);
    dispatch(
        &mut bind,
        Message::HotkeyCaptureStarted("reopen_with_encoding"),
    );
    dispatch(&mut bind, Message::HotkeyCaptureKey("F1".into()));
    assert_eq!(
        bind.settings
            .hotkeys
            .get("reopen_with_encoding")
            .map(String::as_str),
        Some("F1")
    );
    let routed = handle_key(
        keyboard::Key::Named(keyboard::key::Named::F1),
        Modifiers::empty(),
        &bind.settings.hotkeys,
    )
    .expect("F1 应命中重映射");
    assert!(matches!(routed, Message::ReopenEncodingMenu));
    // 仍保留这条不是 SaveEncoding 菜单项的事实：面板选择不写保存偏好。
    let (mut pref_app, _) = seed_named_app("e3-no-pref", "内容", "UTF-8");
    dispatch(&mut pref_app, Message::ReopenEncodingWith(TE::BIG5));
    assert!(pref_app.tab().save_encoding.is_none());
    dispatch(&mut pref_app, Message::CancelLoad);
}

#[test]
fn e3_file_menu_and_encoding_menu_expose_reopen_only_for_named_pages() {
    let (mut named, _) = seed_named_app("e3-menus-named", "内容", "UTF-8");
    dispatch(&mut named, Message::ToggleEncodingMenu);
    let card = {
        let ui = ViewTree::layout_default(&named);
        ui.find(|r| (190.0..=210.0).contains(&r.width) && r.height > 300.0 && r.y < 50.0)
            .unwrap_or_else(|| panic!("编码菜单卡片；\n{}", ui.dump()))
    };
    let mut messages = Vec::new();
    {
        let mut ui = ViewTree::layout_default(&named);
        click_row(&mut messages, &mut ui, card);
    }
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, Message::ReopenEncodingMenu)),
        "编码菜单必须可点到按编码重新打开；实际 {messages:?}"
    );

    dispatch(&mut named, Message::BarsDismissed);
    dispatch(&mut named, Message::MenuToggled(0));
    let file_card = {
        let ui = ViewTree::layout_default(&named);
        ui.find(|r| {
            (180.0..=400.0).contains(&r.width) && r.height > 150.0 && r.y > 30.0 && r.y < 100.0
        })
        .expect("文件菜单卡片")
    };
    let mut file_messages = Vec::new();
    {
        let mut ui = ViewTree::layout_default(&named);
        click_row(&mut file_messages, &mut ui, file_card);
    }
    assert!(
        file_messages.iter().any(|m| matches!(
            m,
            Message::MenubarCommand(inner) if matches!(inner.as_ref(), Message::ReopenEncodingMenu)
        )),
        "文件菜单必须可点到按编码重新打开；实际 {file_messages:?}"
    );

    let mut unnamed = Editpad::default();
    dispatch(&mut unnamed, Message::ToggleEncodingMenu);
    let unnamed_card = {
        let ui = ViewTree::layout_default(&unnamed);
        ui.find(|r| (190.0..=210.0).contains(&r.width) && r.height > 300.0 && r.y < 50.0)
            .unwrap_or_else(|| panic!("未命名页编码菜单卡片；\n{}", ui.dump()))
    };
    let mut unnamed_messages = Vec::new();
    {
        let mut ui = ViewTree::layout_default(&unnamed);
        click_row(&mut unnamed_messages, &mut ui, unnamed_card);
    }
    assert!(
        !unnamed_messages
            .iter()
            .any(|m| matches!(m, Message::ReopenEncodingMenu)),
        "未命名页的编码菜单入口必须禁用：{unnamed_messages:?}"
    );
    dispatch(&mut unnamed, Message::BarsDismissed);
    dispatch(&mut unnamed, Message::MenuToggled(0));
    let unnamed_file_card = {
        let ui = ViewTree::layout_default(&unnamed);
        ui.find(|r| {
            (180.0..=400.0).contains(&r.width) && r.height > 150.0 && r.y > 30.0 && r.y < 100.0
        })
        .expect("未命名页文件菜单卡片")
    };
    let mut unnamed_file_messages = Vec::new();
    {
        let mut ui = ViewTree::layout_default(&unnamed);
        click_row(&mut unnamed_file_messages, &mut ui, unnamed_file_card);
    }
    assert!(
        !unnamed_file_messages.iter().any(|m| matches!(
            m,
            Message::MenubarCommand(inner) if matches!(inner.as_ref(), Message::ReopenEncodingMenu)
        )),
        "未命名页的文件菜单入口必须禁用：{unnamed_file_messages:?}"
    );
}

#[test]
fn e3_reopen_decodes_four_legacy_fixtures_and_saves_back_byte_identically() {
    for (enc, bytes, text) in legacy_fixtures() {
        let dir = scratch_dir(&format!("e3-legacy-{}", enc.label()));
        let path = dir.join("note.txt");
        // 自动路径遇到这些传统编码字节会跌进 GBK 兜底；前垫 ASCII 让 Big5
        // 那格的替换符占比低于二进制阈值，从而真实走到“乱码命名页→重开”。
        let pad = "Auto-open misread fixture: 0123456789 abcdefghijklmnopqrstuvwxyz\n".repeat(12);
        let expected_text = format!("{pad}{text}");
        let mut source = pad.as_bytes().to_vec();
        source.extend_from_slice(bytes);
        std::fs::write(&path, &source).unwrap();
        let (expected, had_errors) = enc.decode(&source);
        assert!(
            !had_errors && expected == expected_text,
            "夹具自证：目标编码应正确解码"
        );

        // 走真实自动打开链：应以另一编码的乱码命名页落地（不是手工塞状态）。
        let mut app = Editpad::default();
        dispatch(&mut app, Message::FileDropped(path.clone()));
        let auto_job = app.active_load.clone().expect("自动打开应在途");
        assert_eq!(auto_job.encoding, None, "自动入口不带强制目标");
        finish_active_load(&mut app);
        assert!(app.active_load.is_none() && !app.busy);
        assert_eq!(app.tab().path.as_deref(), Some(path.as_path()));
        let auto_text = app.tab().editor.borrow().doc.to_text();
        assert_ne!(
            auto_text,
            expected_text,
            "夹具自证：{} 自动路径应误判为乱码",
            enc.label()
        );
        assert_ne!(
            app.tab().encoding_label,
            enc.label(),
            "自动路径给的是别的编码标签"
        );

        dispatch(&mut app, Message::ReopenEncodingWith(enc));
        let job = app
            .active_load
            .clone()
            .expect("干净命名页应立即开始后台加载");
        assert_eq!(job.encoding, Some(enc), "任务必须携带目标编码");
        assert_eq!(job.tab_id, app.tab().id);
        finish_active_load(&mut app);
        assert_eq!(app.tab().editor.borrow().doc.to_text(), expected_text);
        assert_eq!(app.tab().encoding_label, enc.label());
        assert_eq!(app.tab().source_encoding, Some(enc));
        assert!(!app.tab().dirty);
        assert_eq!(app.tab().path.as_deref(), Some(path.as_path()));

        dispatch(&mut app, Message::SaveRequested);
        assert!(app.busy);
        assert_eq!(finish_manual_save_ok(&mut app), enc);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            source,
            "保存后字节必须与原夹具一致"
        );
        assert!(
            app.status.is_empty(),
            "如实保存不应有转码提示：{:?}",
            app.status
        );
    }
}

#[test]
fn e3_nine_encodings_times_lf_crlf_reopen_and_save_byte_roundtrip() {
    for enc in TE::ALL {
        for eol in [LineEnding::Lf, LineEnding::CrLf] {
            let nl = if eol == LineEnding::Lf { "\n" } else { "\r\n" };
            let base = match enc {
                TE::Utf8 { .. } | TE::Utf16Le { .. } | TE::Utf16Be { .. } => {
                    format!("M1 编码闭环 😀 e\u{0301}{nl}第二行")
                }
                TE::Gbk => format!("中文测试{nl}END"),
                TE::Big5 => format!("繁體中文測試{nl}END"),
                TE::ShiftJis | TE::EucJp => format!("日本語テスト{nl}END"),
                TE::EucKr => format!("한국어 테스트{nl}END"),
            };
            let tag = format!(
                "e3-matrix-{}-{}",
                enc.label(),
                if eol == LineEnding::Lf { "lf" } else { "crlf" }
            );
            let dir = scratch_dir(&tag);
            let path = dir.join("note.txt");
            std::fs::write(&path, b"stale").unwrap();
            let (mut app, _) = seed_existing_named_app(&path, "旧内容", "UTF-8");
            editpad_core::save_document_with_encoding(&path, &Document::from_str(&base), enc)
                .expect("生成九编码夹具");
            let source = std::fs::read(&path).unwrap();
            let (decoded, had_errors) = enc.decode(&source);
            assert!(!had_errors, "{tag}: 夹具不应含替换");
            assert_eq!(decoded, base, "{tag}: 夹具可独立解码");

            dispatch(&mut app, Message::ReopenEncodingWith(enc));
            let job = app.active_load.clone().expect("{tag}: 后台重开任务");
            assert_eq!(job.encoding, Some(enc), "{tag}: 目标编码");
            finish_active_load(&mut app);
            assert_eq!(app.tab().editor.borrow().doc.to_text(), base, "{tag}: 正文");
            assert_eq!(app.tab().source_encoding, Some(enc), "{tag}: 源编码事实");
            assert_eq!(app.tab().encoding_label, enc.label(), "{tag}: 状态标签");
            assert!(!app.tab().dirty, "{tag}: 重开后干净");

            dispatch(&mut app, Message::SaveRequested);
            assert!(app.busy, "{tag}: 应启动真实保存流水");
            assert_eq!(
                app.tab().pending_save_encoding,
                Some(enc),
                "{tag}: 沿用源编码"
            );
            assert_eq!(finish_manual_save_ok(&mut app), enc);
            assert_eq!(std::fs::read(&path).unwrap(), source, "{tag}: 字节级往返");
            assert!(app.status.is_empty(), "{tag}: 无转码提示 {:?}", app.status);
        }
    }
}

#[test]
fn e3_dirty_confirm_cancel_keeps_all_state_and_confirm_resets_only_target() {
    let (mut app, path) = seed_named_app("e3-state-reset", "旧的第一行\n旧的第二行", "UTF-8");
    let first_id = app.tab().id;
    dispatch(&mut app, Message::NewTab);
    let other_id = app.tab().id;
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("保留的其他页".into())),
    );
    let other_text = app.tab().editor.borrow().doc.to_text();
    assert!(app.tab().dirty, "另一页应保持置脏");
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));

    let cursor_before = {
        let handle = app.tabs[0].editor.clone();
        let mut ed = handle.borrow_mut();
        ed.bookmarks.insert(0);
        ed.bookmarks.insert(1);
        ed.cursor = crate::editor::CursorPos { line: 1, col: 5 };
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 1 });
        ed.extra_cursors.push(crate::editor::ExtraCursor {
            cursor: crate::editor::CursorPos { line: 0, col: 1 },
            anchor: None,
        });
        ed.block_sel = Some(crate::editor::BlockSel {
            anchor: crate::editor::CursorPos { line: 0, col: 0 },
            head: crate::editor::CursorPos { line: 0, col: 1 },
        });
        ed.set_language_by_name(Some("Rust"));
        assert!(!ed.undo_stack.is_empty(), "夹具：旧文档留有撤销历史");
        ed.cursor
    };
    app.tabs[0].heartbeat_snap = Some((app.tabs[0].version, "old.txt".to_owned()));
    let gen = app.tabs[0].autosave_gen.clone();
    let gen_before = gen.load(Ordering::Relaxed);
    let old_text = app.tabs[0].editor.borrow().doc.to_text();
    let old_undo = app.tabs[0].editor.borrow().undo_stack.len();
    let old_bookmarks = app.tabs[0].editor.borrow().bookmarks.clone();
    let big5_cn = [0xA4u8, 0xA4, 0xA4, 0xE5];
    std::fs::write(&path, big5_cn).unwrap();

    dispatch(&mut app, Message::ReopenEncodingWith(TE::BIG5));
    assert_eq!(app.reopen_encoding_confirm, Some((first_id, TE::BIG5)));
    assert!(app.active_load.is_none() && !app.busy, "确认前绝不能读盘");
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), old_text);
    assert_eq!(app.tabs[0].editor.borrow().undo_stack.len(), old_undo);
    assert!(app.tabs[0].dirty);
    dispatch(&mut app, Message::CancelEncodingReopen);
    assert_eq!(app.reopen_encoding_confirm, None);
    assert!(app.active_load.is_none() && !app.busy);
    assert_eq!(
        gen.load(Ordering::Relaxed),
        gen_before,
        "取消不得作废在途自动保存"
    );
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), old_text);
    assert_eq!(app.tabs[0].editor.borrow().undo_stack.len(), old_undo);
    assert_eq!(app.tabs[0].editor.borrow().bookmarks, old_bookmarks);
    assert!(app.tabs[0].editor.borrow().block_sel.is_some());
    assert_eq!(app.tabs[0].editor.borrow().extra_cursors.len(), 1);
    assert!(app.tabs[0].dirty, "取消必须保留未保存改动");
    assert_eq!(app.tabs[0].encoding_label, "UTF-8");
    assert_eq!(std::fs::read(&path).unwrap(), big5_cn, "取消不改磁盘");

    dispatch(&mut app, Message::ReopenEncodingWith(TE::BIG5));
    dispatch(&mut app, Message::ConfirmEncodingReopen);
    assert_eq!(app.reopen_encoding_confirm, None);
    assert!(app.busy);
    assert_eq!(
        app.active_load.as_ref().and_then(|j| j.encoding),
        Some(TE::BIG5)
    );
    assert!(
        gen.load(Ordering::Relaxed) > gen_before,
        "确认起读即作废旧自动保存"
    );
    finish_active_load(&mut app);

    assert_eq!(app.tabs.len(), 2, "重开不得丢掉其他页");
    assert_eq!(app.tab().id, first_id);
    assert_eq!(app.tab().path.as_deref(), Some(path.as_path()));
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "中文");
    assert_eq!(app.tab().encoding_label, "Big5");
    assert_eq!(app.tab().source_encoding, Some(TE::BIG5));
    assert!(!app.tab().dirty, "重开后回到新落盘基线");
    assert!(
        app.tab().save_encoding.is_none(),
        "重开按目标编码记录源事实，不遗留可选保存偏好"
    );
    {
        let handle = app.tabs[0].editor.clone();
        let ed = handle.borrow();
        assert!(ed.undo_stack.is_empty() && ed.redo_stack.is_empty());
        assert!(ed.bookmarks.is_empty(), "旧书签坐标作废");
        assert!(ed.block_sel.is_none(), "旧列块作废");
        assert!(ed.extra_cursors.is_empty(), "旧多光标作废");
        assert!(ed.anchor.is_none());
        assert_eq!(ed.highlight_syntax_name().as_deref(), Some("Plain Text"));
        assert!(ed.is_at_saved_content(), "新正文必须是新的脏基线");
        let line = ed.cursor.line.min(ed.doc.line_count().saturating_sub(1));
        assert_eq!(ed.cursor.line, line, "光标必须钳在新文范围");
        assert!(
            ed.cursor.col <= ed.line_display_len(ed.cursor.line),
            "旧光标 {cursor_before:?} 必须钳到新文行尾内，实际 {:?}",
            ed.cursor
        );
    }
    assert_eq!(app.tabs[0].heartbeat_snap, None, "旧心跳快照必须失效");
    assert!(app.manifest_stale(), "会话清单需随新文档重写");
    assert_eq!(app.tabs[1].id, other_id);
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), other_text);
    assert!(app.tabs[1].dirty, "其他页的内容/脏态保持不变");
    assert!(
        app.status.is_empty(),
        "成功重开清掉旧提示：{:?}",
        app.status
    );
    assert!(app.tabs[0].editor.borrow().redo_stack.is_empty());

    // 新基线是真的：改一笔置脏，撤销回新文后必须清脏。
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tab().dirty);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(!app.tab().dirty, "撤销回重开后的新正文应清脏");
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "中文");
}

#[test]
fn e3_read_only_clean_page_reopens_without_writing_and_dirty_still_confirms() {
    let (mut app, path) = seed_named_app("e3-readonly", "旧内容", "UTF-8");
    let gbk = [0xD6u8, 0xD0, 0xCE, 0xC4];
    std::fs::write(&path, gbk).unwrap();
    app.tab_mut().editor.borrow_mut().read_only = true;
    dispatch(&mut app, Message::ReopenEncodingWith(TE::GBK));
    assert!(app.reopen_encoding_confirm.is_none(), "干净只读页无需确认");
    assert!(app.busy && app.active_load.is_some());
    finish_active_load(&mut app);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "中文");
    assert!(app.tab().editor.borrow().read_only, "重开不应解除只读锁");
    assert!(!app.tab().dirty);
    assert_eq!(std::fs::read(&path).unwrap(), gbk, "只读重开只读不写");

    let (mut dirty_app, _) = seed_named_app("e3-readonly-dirty", "旧内容", "UTF-8");
    dispatch(
        &mut dirty_app,
        Message::Edit(EditOp::InsertText("改了".into())),
    );
    dirty_app.tab_mut().editor.borrow_mut().read_only = true;
    let dirty_text = dirty_app.tab().editor.borrow().doc.to_text();
    dispatch(&mut dirty_app, Message::ReopenEncodingWith(TE::GBK));
    assert!(dirty_app.reopen_encoding_confirm.is_some());
    assert!(dirty_app.active_load.is_none(), "只读脏页也要先确认");
    dispatch(&mut dirty_app, Message::CancelEncodingReopen);
    assert!(dirty_app.tab().dirty);
    assert!(dirty_app.tab().editor.borrow().read_only);
    assert_eq!(dirty_app.tab().editor.borrow().doc.to_text(), dirty_text);
}

#[test]
fn e3_untitled_and_busy_reopen_requests_do_not_touch_other_state() {
    use editpad_core::Key;
    let mut unnamed = Editpad::default();
    let untitled_id = unnamed.tab().id;
    dispatch(&mut unnamed, Message::ReopenEncodingMenu);
    assert!(!unnamed.palette_visible, "未命名页不能打开编码选择器");
    assert!(unnamed
        .status
        .contains(&unnamed.t(Key::StUntitledReopenEncoding).to_owned()));
    unnamed.status.clear();
    dispatch(&mut unnamed, Message::ReopenEncodingWith(TE::GBK));
    assert!(unnamed.reopen_encoding_confirm.is_none());
    assert!(unnamed.active_load.is_none() && !unnamed.busy);
    assert_eq!(unnamed.tab().id, untitled_id);
    assert!(unnamed.tab().path.is_none());
    assert!(unnamed
        .status
        .contains(&unnamed.t(Key::StUntitledReopenEncoding).to_owned()));

    let (mut app, _) = seed_named_app("e3-busy-origin", "A 的内容", "UTF-8");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!A".into())));
    let origin_id = app.tab().id;
    let origin_text = app.tab().editor.borrow().doc.to_text();
    let origin_undo = app.tab().editor.borrow().undo_stack.len();
    let origin_path = app.tab().path.clone();
    dispatch(&mut app, Message::ReopenEncodingWith(TE::GBK));
    assert_eq!(app.reopen_encoding_confirm, Some((origin_id, TE::GBK)));
    assert!(app.active_load.is_none(), "脏页确认前不得起加载");
    let other_dir = scratch_dir("e3-busy-other");
    let other_path = other_dir.join("other.txt");
    std::fs::write(&other_path, b"other").unwrap();
    dispatch(&mut app, Message::FileDropped(other_path.clone()));
    let job_before = app.active_load.clone().expect("另一文件的打开任务在途");
    assert_eq!(job_before.encoding, None, "普通打开不得携带强制编码");
    assert_eq!(job_before.path, std::path::absolute(&other_path).unwrap());
    let active_before = app.active_tab;
    let tabs_before = app.tabs.len();
    dispatch(&mut app, Message::ReopenEncodingWith(TE::BIG5));
    dispatch(&mut app, Message::ReopenEncodingMenu);
    dispatch(&mut app, Message::ConfirmEncodingReopen);
    assert!(!app.palette_visible);
    let job_after = app.active_load.as_ref().expect("在途任务不得被替换");
    assert_eq!(job_after.id, job_before.id);
    assert_eq!(job_after.encoding, None);
    assert_eq!(job_after.path, job_before.path);
    assert_eq!(app.active_tab, active_before);
    assert_eq!(app.tabs.len(), tabs_before);
    assert_eq!(app.tabs[0].id, origin_id);
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), origin_text);
    assert_eq!(app.tabs[0].editor.borrow().undo_stack.len(), origin_undo);
    assert!(app.tabs[0].dirty);
    assert_eq!(app.tabs[0].path, origin_path);
    assert_eq!(
        app.reopen_encoding_confirm,
        Some((origin_id, TE::GBK)),
        "忙时确认不得吞掉待确认意图"
    );
    finish_active_load(&mut app);
    assert!(app.active_load.is_none() && !app.busy);
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), origin_text);
    assert!(app.tabs[0].dirty);
    dispatch(&mut app, Message::CancelEncodingReopen);
    assert!(app.reopen_encoding_confirm.is_none());
}

#[test]
fn e3_pending_confirmation_is_bound_to_tab_id_and_survives_switching() {
    let (mut app, _) = seed_named_app("e3-confirm-id", "第一页", "UTF-8");
    let first_id = app.tab().id;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("改".into())));
    dispatch(&mut app, Message::NewTab);
    let second_id = app.tab().id;
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("第二页内容".into())),
    );
    let second_text = app.tab().editor.borrow().doc.to_text();
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::ReopenEncodingWith(TE::GBK));
    dispatch(&mut app, Message::SwitchTab(1));
    assert_eq!(app.reopen_encoding_confirm, Some((first_id, TE::GBK)));
    dispatch(&mut app, Message::ConfirmEncodingReopen);
    let job = app.active_load.clone().expect("确认应加载发起页");
    assert_eq!(job.tab_id, first_id);
    assert_ne!(job.tab_id, second_id);
    assert_eq!(job.encoding, Some(TE::GBK));
    assert_eq!(app.tabs[1].id, second_id);
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), second_text);
    assert!(app.tabs[1].dirty);
    dispatch(&mut app, Message::CancelLoad);
}

#[test]
fn e3_inflight_cancel_and_load_failure_preserve_dirty_original_state() {
    let (mut app, path) = seed_named_app("e3-inflight-cancel", "旧内容", "UTF-8");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    let id = app.tab().id;
    let text = app.tab().editor.borrow().doc.to_text();
    let undo = app.tab().editor.borrow().undo_stack.len();
    let disk_before = std::fs::read(&path).unwrap();
    dispatch(&mut app, Message::ReopenEncodingWith(TE::GBK));
    dispatch(&mut app, Message::ConfirmEncodingReopen);
    assert!(app.busy && app.active_load.is_some());
    dispatch(&mut app, Message::CancelLoad);
    assert!(app.active_load.is_none() && !app.busy);
    assert_eq!(app.tab().id, id);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), text);
    assert_eq!(app.tab().editor.borrow().undo_stack.len(), undo);
    assert!(app.tab().dirty);
    assert_eq!(app.tab().encoding_label, "UTF-8");
    assert_eq!(app.tab().source_encoding, Some(TE::UTF8));
    assert!(app.status.contains("取消"), "实际 {:?}", app.status);
    assert_eq!(std::fs::read(&path).unwrap(), disk_before);

    let (mut fail_app, fail_path) = seed_named_app("e3-inflight-fail", "旧内容", "UTF-8");
    dispatch(
        &mut fail_app,
        Message::Edit(EditOp::InsertText("未保存".into())),
    );
    let fail_id = fail_app.tab().id;
    let fail_text = fail_app.tab().editor.borrow().doc.to_text();
    let fail_undo = fail_app.tab().editor.borrow().undo_stack.len();
    dispatch(&mut fail_app, Message::ReopenEncodingWith(TE::BIG5));
    dispatch(&mut fail_app, Message::ConfirmEncodingReopen);
    std::fs::remove_file(&fail_path).unwrap();
    finish_active_load(&mut fail_app);
    assert!(!fail_app.busy && fail_app.active_load.is_none());
    assert_eq!(fail_app.tabs.len(), 1, "失败不得移除原命名页");
    assert_eq!(fail_app.tab().id, fail_id);
    assert_eq!(fail_app.tab().path.as_deref(), Some(fail_path.as_path()));
    assert_eq!(fail_app.tab().editor.borrow().doc.to_text(), fail_text);
    assert_eq!(fail_app.tab().editor.borrow().undo_stack.len(), fail_undo);
    assert!(fail_app.tab().dirty, "失败不丢未保存改动");
    assert_eq!(fail_app.tab().encoding_label, "UTF-8");
    assert_eq!(fail_app.tab().source_encoding, Some(TE::UTF8));
    assert!(
        fail_app.status.contains("重新打开失败"),
        "失败文案应说明是重新打开：{:?}",
        fail_app.status
    );
}

#[test]
fn e3_stale_loaded_result_cannot_overwrite_a_newer_reopen() {
    let (mut app, _) = seed_named_app("e3-stale-run", "base", "UTF-8");
    dispatch(&mut app, Message::ReopenEncodingWith(TE::BIG5));
    let job1 = app.active_load.clone().expect("第一次强制重开");
    assert_eq!(job1.encoding, Some(TE::BIG5));
    dispatch(&mut app, Message::CancelLoad);
    dispatch(&mut app, Message::ReopenEncodingWith(TE::SHIFT_JIS));
    let job2 = app.active_load.clone().expect("第二次强制重开");
    assert_ne!(job1.id, job2.id);
    assert_eq!(job2.encoding, Some(TE::SHIFT_JIS));
    // 旧任务的 Ok 迟到：必须按任务号丢弃，且不能清掉新任务/busy。
    dispatch(
        &mut app,
        Message::Loaded(
            job1.id,
            Ok((
                Document::from_str("旧任务正文"),
                String::new(),
                "Big5".to_owned(),
            )),
        ),
    );
    assert!(app.busy, "新任务仍在途");
    assert_eq!(app.active_load.as_ref().map(|j| j.id), Some(job2.id));
    assert_eq!(
        app.active_load.as_ref().and_then(|j| j.encoding),
        Some(TE::SHIFT_JIS)
    );
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "base");
    assert_eq!(app.tab().encoding_label, "UTF-8");
    dispatch(&mut app, Message::CancelLoad);
}

#[test]
fn e3_confirm_voids_inflight_autosave_and_success_drops_stale_heartbeat() {
    let (mut app, path) = seed_named_app("e3-autosave-race", "base", "UTF-8");
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
    assert!(app.tabs[0].autosave_inflight, "编辑后应排上在途自动保存");
    let stale_doc = app.tabs[0].editor.borrow().doc.clone();
    let (id, version) = (app.tabs[0].id, app.tabs[0].version);
    let gen = app.tabs[0].autosave_gen.clone();
    let my_gen = gen.load(Ordering::Relaxed);
    let enc = crate::autosave::autosave_encoding(&app.tabs[0]);
    app.tabs[0].heartbeat_snap = Some((version, "base.bin".to_owned()));
    let gbk = [0xD6u8, 0xD0, 0xCE, 0xC4];
    std::fs::write(&path, gbk).unwrap();
    dispatch(&mut app, Message::ReopenEncodingWith(TE::GBK));
    dispatch(&mut app, Message::ConfirmEncodingReopen);
    assert!(app.busy && app.active_load.is_some());
    assert!(gen.load(Ordering::Relaxed) > my_gen);
    let msg = block_on(crate::autosave::drive_autosave_once(
        id,
        path.clone(),
        stale_doc,
        version,
        gen,
        my_gen,
        AutosaveTask {
            encoding: enc,
            expected_stamp: None,
            delay: std::time::Duration::from_millis(20),
            lang: editpad_core::Lang::default(),
        },
    ));
    assert!(
        matches!(
            msg,
            Message::TabAutosaved(_, _, _, AutosaveOutcome::Superseded, _)
        ),
        "过期自动保存必须回报 Superseded：{msg:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), gbk, "旧缓冲不得覆写磁盘");
    dispatch(&mut app, msg);
    finish_active_load(&mut app);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "中文");
    assert!(!app.tab().dirty);
    assert_eq!(app.tab().source_encoding, Some(TE::GBK));
    assert_eq!(app.tab().heartbeat_snap, None, "旧心跳快照不得复用");
    assert!(!app.tabs[0].autosave_inflight);
}
