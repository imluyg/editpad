use super::*;
use editpad_core::{Document, Key, Lang};
use iced::keyboard::{self, Modifiers};

fn seed_named_app(tag: &str, shown: &str, disk: &str) -> (Editpad, PathBuf) {
    let dir = scratch_dir(tag);
    let path = dir.join("note.txt");
    std::fs::write(&path, shown.as_bytes()).unwrap();
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((Document::from_str(shown), String::new(), "UTF-8".to_owned())),
        ),
    );
    assert!(
        !app.busy && app.active_load.is_none(),
        "夹具：装载必须已收口"
    );
    std::fs::write(&path, disk.as_bytes()).unwrap();
    (app, path)
}

fn finish_active_load(app: &mut Editpad) {
    let job = app.active_load.clone().expect("夹具：应有在途加载任务");
    let messages = block_on(async {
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
fn reload_command_is_discoverable_bilingual_keyless_and_bindable() {
    use crate::hotkeys::{dispatch_action, palette_commands, HOTKEY_ACTIONS};

    let action = HOTKEY_ACTIONS
        .iter()
        .find(|a| a.id == "reload_from_disk")
        .expect("从磁盘重新加载必须注册为可赋键动作");
    assert!(action.default_combos.is_empty(), "新动作不抢占默认键");
    assert_eq!(action.desc, Key::ButtonReload);
    for lang in [Lang::ZhCn, Lang::En] {
        let title = palette_commands(lang)
            .into_iter()
            .find(|c| c.id == "reload_from_disk")
            .expect("命令面板必须列出手动重新加载")
            .title;
        assert_eq!(title, Key::ButtonReload.text(lang));
        assert!(!title.is_empty());
        if lang == Lang::En {
            assert!(!title
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
        }
    }
    for key in [
        Key::ButtonDiscardAndReload,
        Key::ReloadConfirmPrefix,
        Key::ReloadConfirmSuffix,
        Key::StUntitledReload,
    ] {
        assert!(!key.text(Lang::ZhCn).is_empty(), "缺中文文案：{key:?}");
        let en = key.text(Lang::En);
        assert!(!en.is_empty(), "缺英文文案：{key:?}");
        assert!(
            !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "英文文案不许夹汉字：{en:?}"
        );
    }

    let msg = dispatch_action("reload_from_disk", Modifiers::empty()).expect("动作必须走到分发臂");
    assert!(matches!(msg, Message::ReloadFromDisk));

    let mut bind = Editpad::default();
    bind.settings_path_override = Some(scratch_dir("reload-hotkey-config").join("config.toml"));
    dispatch(&mut bind, Message::HotkeyCaptureStarted("reload_from_disk"));
    dispatch(&mut bind, Message::HotkeyCaptureKey("F1".into()));
    assert_eq!(
        bind.settings
            .hotkeys
            .get("reload_from_disk")
            .map(String::as_str),
        Some("F1")
    );
    let routed = handle_key(
        keyboard::Key::Named(keyboard::key::Named::F1),
        Modifiers::empty(),
        &bind.settings.hotkeys,
    )
    .expect("F1 应命中用户给重新加载赋的键");
    assert!(matches!(routed, Message::ReloadFromDisk));
}

#[test]
fn reload_is_in_file_menu_only_for_named_pages() {
    let (mut named, _) = seed_named_app("reload-menu-named", "内容", "内容");
    dispatch(&mut named, Message::MenuToggled(0));
    let file_card = {
        let ui = ViewTree::layout_default(&named);
        ui.find(|r| {
            (180.0..=420.0).contains(&r.width) && r.height > 150.0 && r.y > 30.0 && r.y < 100.0
        })
        .unwrap_or_else(|| panic!("文件菜单卡片；\n{}", ui.dump()))
    };
    let mut messages = Vec::new();
    {
        let mut ui = ViewTree::layout_default(&named);
        click_row(&mut messages, &mut ui, file_card);
    }
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::MenubarCommand(inner) if matches!(inner.as_ref(), Message::ReloadFromDisk)
        )),
        "文件菜单必须可点到从磁盘重新加载；实际 {messages:?}"
    );

    let mut unnamed = Editpad::default();
    dispatch(&mut unnamed, Message::MenuToggled(0));
    let file_card = {
        let ui = ViewTree::layout_default(&unnamed);
        ui.find(|r| {
            (180.0..=420.0).contains(&r.width) && r.height > 150.0 && r.y > 30.0 && r.y < 100.0
        })
        .unwrap_or_else(|| panic!("未命名页文件菜单卡片；\n{}", ui.dump()))
    };
    let mut messages = Vec::new();
    {
        let mut ui = ViewTree::layout_default(&unnamed);
        click_row(&mut messages, &mut ui, file_card);
    }
    assert!(
        !messages.iter().any(|m| matches!(
            m,
            Message::MenubarCommand(inner) if matches!(inner.as_ref(), Message::ReloadFromDisk)
        )),
        "未命名页没有磁盘来源，菜单项必须禁用；实际 {messages:?}"
    );
}

#[test]
fn clean_reload_reads_latest_disk_and_keeps_read_only_lock() {
    let (mut app, path) = seed_named_app("reload-clean", "旧内容", "磁盘新版");
    let id = app.tab().id;
    app.tab_mut().editor.borrow_mut().read_only = true;

    dispatch(&mut app, Message::ReloadFromDisk);
    let job = app.active_load.clone().expect("干净页应直接起后台加载");
    assert!(app.busy);
    assert_eq!(job.tab_id, id, "重载必须落回同一页");
    assert_eq!(job.encoding, None, "手动重新加载走自动编码检测");
    assert_eq!(job.path, std::path::absolute(&path).unwrap());
    assert!(app.reload_confirm.is_none());
    finish_active_load(&mut app);

    assert!(!app.busy && app.active_load.is_none());
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tab().id, id);
    assert_eq!(app.tab().path.as_deref(), Some(path.as_path()));
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "磁盘新版");
    assert!(!app.tab().dirty, "重载后应对齐磁盘基线");
    assert!(
        app.tab().editor.borrow().read_only,
        "手动重载不应解除用户/磁盘只读锁"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "磁盘新版");
}

#[test]
fn dirty_reload_confirms_before_reading_and_cancel_preserves_the_buffer() {
    let (mut app, path) = seed_named_app("reload-dirty", "旧内容", "磁盘新版");
    let id = app.tab().id;
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("未保存".into())));
    app.tab_mut().editor.borrow_mut().read_only = true;
    assert!(app.tab().dirty);
    assert!(
        app.tabs[0].autosave_inflight,
        "夹具：脏页应有排队中的自动保存"
    );
    let gen = app.tabs[0].autosave_gen.clone();
    let gen_before = gen.load(Ordering::Relaxed);
    let text_before = app.tab().editor.borrow().doc.to_text();
    let undo_before = app.tab().editor.borrow().undo_stack.len();

    dispatch(&mut app, Message::ReloadFromDisk);
    assert_eq!(
        app.reload_confirm,
        Some(id),
        "脏页必须先登记确认，确认绑在页 id 上"
    );
    assert!(!app.busy && app.active_load.is_none(), "确认前绝不能读盘");
    assert_eq!(
        gen.load(Ordering::Relaxed),
        gen_before,
        "确认前不得作废自动保存"
    );
    assert_eq!(app.tab().editor.borrow().doc.to_text(), text_before);
    assert_eq!(app.tab().editor.borrow().undo_stack.len(), undo_before);
    assert!(app.tab().dirty);

    dispatch(&mut app, Message::CancelReloadFromDisk);
    assert_eq!(app.reload_confirm, None);
    assert!(!app.busy && app.active_load.is_none());
    assert_eq!(gen.load(Ordering::Relaxed), gen_before);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), text_before);
    assert_eq!(app.tab().editor.borrow().undo_stack.len(), undo_before);
    assert!(app.tab().dirty);
    assert!(app.tab().editor.borrow().read_only);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "磁盘新版",
        "取消不改磁盘"
    );

    dispatch(&mut app, Message::ReloadFromDisk);
    dispatch(&mut app, Message::ConfirmReloadFromDisk);
    assert_eq!(app.reload_confirm, None);
    let job = app.active_load.clone().expect("确认后应起后台加载");
    assert_eq!(job.tab_id, id);
    assert_eq!(job.encoding, None);
    assert!(
        gen.load(Ordering::Relaxed) > gen_before,
        "确认起读即作废旧自动保存，防止旧缓冲写回"
    );
    finish_active_load(&mut app);

    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tab().id, id);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "磁盘新版");
    assert!(!app.tab().dirty);
    assert!(app.tab().editor.borrow().undo_stack.is_empty());
    assert!(app.tab().editor.borrow().redo_stack.is_empty());
    assert!(app.tab().editor.borrow().read_only);
    assert_eq!(app.tab().encoding_label, "UTF-8");
    assert!(
        app.status.is_empty(),
        "成功重载不遗留旧提示：{:?}",
        app.status
    );
}

#[test]
fn reload_resolves_only_its_own_external_change_entry() {
    let (mut app, _) = seed_named_app("reload-queue-a", "A 旧", "A 磁盘新版");
    let id_a = app.tab().id;
    let path_b = scratch_dir("reload-queue-b").join("b.txt");
    std::fs::write(&path_b, "B 旧").unwrap();
    dispatch(&mut app, Message::FileDropped(path_b.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                Document::from_str("B 旧"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    let id_b = app.tab().id;
    assert_ne!(id_a, id_b);
    std::fs::write(&path_b, "B 磁盘新版").unwrap();
    app.external_change = Some(vec![id_a, id_b]);

    dispatch(&mut app, Message::ReloadFromDisk);
    assert_eq!(app.active_load.as_ref().map(|j| j.tab_id), Some(id_b));
    assert_eq!(app.active_load.as_ref().and_then(|j| j.encoding), None);
    assert_eq!(
        app.external_change,
        Some(vec![id_a]),
        "只摘掉本次重载的页，其他页的外部改动提示仍保留"
    );
    finish_active_load(&mut app);
    assert_eq!(app.tab().id, id_b);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "B 磁盘新版");
    assert!(!app.tab().dirty);

    dispatch(&mut app, Message::SwitchTab(0));
    assert_eq!(app.tab().id, id_a);
    dispatch(&mut app, Message::ReloadFromDisk);
    assert_eq!(app.active_load.as_ref().map(|j| j.tab_id), Some(id_a));
    assert_eq!(app.external_change, None, "最后一页已重载，提示条应收起");
    finish_active_load(&mut app);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "A 磁盘新版");
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "B 磁盘新版",
        "重载 A 不得影响 B"
    );
}

#[test]
fn reload_guards_untitled_busy_and_escape_without_losing_data() {
    let mut unnamed = Editpad::default();
    dispatch(&mut unnamed, Message::ReloadFromDisk);
    assert!(!unnamed.busy && unnamed.active_load.is_none());
    assert!(unnamed.reload_confirm.is_none());
    assert!(
        unnamed
            .status
            .contains(&unnamed.t(Key::StUntitledReload).to_owned()),
        "未命名页应明确说没有磁盘来源：{:?}",
        unnamed.status
    );

    let (mut app, _) = seed_named_app("reload-busy", "A", "A2");
    let id = app.tab().id;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("dirty".into())));
    dispatch(&mut app, Message::ReloadFromDisk);
    assert_eq!(app.reload_confirm, Some(id));

    let other = scratch_dir("reload-busy-other").join("other.txt");
    std::fs::write(&other, "OTHER").unwrap();
    dispatch(&mut app, Message::FileDropped(other.clone()));
    let job_before = app.active_load.clone().expect("另一文件的打开任务在途");
    let tabs_before = app.tabs.len();
    let doc_before = app.tabs[0].editor.borrow().doc.to_text();
    dispatch(&mut app, Message::ConfirmReloadFromDisk);
    assert_eq!(app.reload_confirm, Some(id), "忙时不得吞掉待确认意图");
    let job_after = app.active_load.as_ref().expect("在途任务不得被替换");
    assert_eq!(job_after.id, job_before.id);
    assert_eq!(job_after.path, job_before.path);
    assert_eq!(app.tabs.len(), tabs_before);
    assert_eq!(app.tabs[0].id, id);
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), doc_before);
    assert!(app.tabs[0].dirty);
    finish_active_load(&mut app);

    // 单独挂一个脏页确认并按 Esc：只收确认，绝不能再拿它去弹关窗/关页确认。
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::ReloadFromDisk);
    assert_eq!(app.reload_confirm, Some(id));
    let doc_before = app.tabs[0].editor.borrow().doc.to_text();
    dispatch(&mut app, Message::EscapePressed);
    assert_eq!(app.reload_confirm, None);
    assert!(
        !app.confirm_visible,
        "Esc 只收重载确认，不得继续触发退出确认"
    );
    assert!(
        app.pending_window_toggle.is_none(),
        "Esc 只收重载确认，不得把空场关窗意图挂起"
    );
    assert!(!app.busy && app.active_load.is_none());
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), doc_before);
    assert!(app.tabs[0].dirty);
}

#[test]
fn reload_confirmation_is_bound_to_original_tab_and_cleared_when_it_closes() {
    let (mut app, _) = seed_named_app("reload-bound", "A 旧", "A 新版");
    let id_a = app.tab().id;
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("A 未保存".into())),
    );
    dispatch(&mut app, Message::NewTab);
    let id_b = app.tab().id;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("B 正文".into())));
    let text_b = app.tab().editor.borrow().doc.to_text();
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::ReloadFromDisk);
    assert_eq!(app.reload_confirm, Some(id_a));

    app.set_active_tab(1);
    assert_eq!(app.tab().id, id_b);
    assert_eq!(
        app.reload_confirm,
        Some(id_a),
        "切到另一页后确认仍绑原页，不能变成对当前页的重载"
    );
    dispatch(&mut app, Message::ConfirmReloadFromDisk);
    let job = app.active_load.clone().expect("确认应加载发起页");
    assert_eq!(job.tab_id, id_a);
    assert_ne!(job.tab_id, id_b);
    finish_active_load(&mut app);
    assert_eq!(app.tab().id, id_a);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "A 新版");
    let b = app.tabs.iter().find(|t| t.id == id_b).expect("B 页仍在");
    assert_eq!(b.editor.borrow().doc.to_text(), text_b);
    assert!(b.dirty, "重载原页不得动另一页正文或脏态");
    assert!(!app.busy, "第一段重载完成后应空闲");

    // 再挂一次确认后强制关掉发起页：残留下标会把另一次确认指到别的页上。
    dispatch(&mut app, Message::Edit(EditOp::InsertText("又改了".into())));
    assert!(!app.busy, "编辑不应令测试夹具进入 busy");
    dispatch(&mut app, Message::ReloadFromDisk);
    assert!(!app.busy, "脏页登记确认不应起后台任务");
    assert_eq!(app.reload_confirm, Some(id_a));
    app.set_active_tab(1);
    assert!(!app.busy, "切页不应令测试夹具进入 busy");
    assert_eq!(app.close_tabs_now(&[0]), 1);
    assert!(!app.busy, "关闭确认所属页不应令测试夹具进入 busy");
    assert_eq!(app.reload_confirm, None, "发起页已关，确认必须一并作废");
    dispatch(&mut app, Message::ConfirmReloadFromDisk);
    assert!(
        !app.busy && app.active_load.is_none(),
        "迟到确认不得启动装载：busy={} active_load={:?} confirm={:?}",
        app.busy,
        app.active_load.as_ref().map(|j| (j.id, j.tab_id)),
        app.reload_confirm
    );
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tab().id, id_b);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), text_b);
}

#[test]
fn reload_and_encoding_reopen_confirmations_are_mutually_exclusive() {
    let (mut app, _) = seed_named_app("reload-confirm-owner", "旧", "新");
    let id = app.tab().id;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    dispatch(
        &mut app,
        Message::ReopenEncodingWith(editpad_core::TextEncoding::GBK),
    );
    assert_eq!(
        app.reopen_encoding_confirm,
        Some((id, editpad_core::TextEncoding::GBK))
    );
    dispatch(&mut app, Message::ReloadFromDisk);
    assert_eq!(app.reload_confirm, Some(id));
    assert_eq!(
        app.reopen_encoding_confirm, None,
        "新的手动重载确认必须接管旧提示条"
    );
    dispatch(
        &mut app,
        Message::ReopenEncodingWith(editpad_core::TextEncoding::GBK),
    );
    assert_eq!(
        app.reopen_encoding_confirm,
        Some((id, editpad_core::TextEncoding::GBK))
    );
    assert_eq!(app.reload_confirm, None);
    assert!(!app.busy && app.active_load.is_none());
    dispatch(&mut app, Message::ConfirmReloadFromDisk);
    assert!(!app.busy && app.active_load.is_none());
    assert!(app.tab().dirty, "旧确认已被接管，迟到点击不能丢改动");
}
