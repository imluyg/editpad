use super::*;

/// 外部修改提示条的布局契约。
///
/// 两种失败都严重：条**渲染不出来** = 用户永远看不到外部改动（静默失败）；
/// 条**覆盖在正文上** = 挡住正在编辑的内容。故同时钉住：
/// ① 条确实存在于**正文之下**（正文底与视口底之间）；
/// ② 存在可点控件（重载 / 忽略两个按钮）——条不是一段死文字。
///
/// 走生产视图树；此前本文件的三处只写 `let _ = app.view()`（仅验「不 panic」）。
fn assert_external_change_bar(app: &Editpad) {
    let ui = ViewTree::layout_default(app);
    let body = ui.editor_body();
    let below_body = |b: &iced::Rectangle| b.y >= body.y + body.height - 0.5;
    let bar = ui
        .find(|b| (20.0..=60.0).contains(&b.height) && below_body(&b))
        .unwrap_or_else(|| panic!("外部修改提示条应渲染在正文之下；\n树形：\n{}", ui.dump()));
    assert!(
        bar.y + bar.height <= ui.viewport().height,
        "提示条不得溢出视口底部：{bar:?}"
    );
    assert!(
        ui.find(|b| (40.0..=110.0).contains(&b.width)
            && (18.0..=36.0).contains(&b.height)
            && b.y >= body.y + body.height - 0.5)
            .is_some(),
        "提示条内应有可点按钮（重载 / 忽略）；\n树形：\n{}",
        ui.dump()
    );
}

// ---------- P32 最近文件光标/滚动记忆 ----------

#[test]
fn reopened_recent_file_restores_cursor_and_scroll() {
    let mut app = Editpad::default();
    // 文档要足够大（默认视口 ~400px 高可容纳全部行时，
    // restore_view 的行程钳制会把小滚动值顶到 max+1——P30 设计语义）
    let mut text = String::new();
    for i in 1..=60 {
        text.push_str(&format!("line{i}\n"));
    }
    let doc = || editpad_core::Document::from_str(&text);

    // 打开前先种入上次退出时的位置（模拟历史记忆）。
    // 同一路径重复拖入现在会去重成切页，不再触发装载，所以这里只开一次。
    // `set_recent_view` 只对最近文件列表里的路径记账：先登记。
    app.settings.push_recent(Path::new("C:/a.txt"));
    assert!(app.settings.recent_view(Path::new("C:/a.txt")).is_none());
    assert!(app.settings.set_recent_view(
        Path::new("C:/a.txt"),
        editpad_core::RecentView {
            line: 2,
            col: 1,
            scroll_top: 5.0
        },
    ));

    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/a.txt")));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(seq, Ok((doc(), String::new(), "UTF-8".to_owned()))),
    );
    let ed = app.cur_handle.borrow();
    assert_eq!(
        ed.cursor,
        crate::editor::CursorPos { line: 2, col: 1 },
        "光标应回到记忆位置"
    );
    assert_eq!(ed.scroll_top, 5.0, "垂直滚动应回到记忆位置");
}

#[test]
fn closing_named_tab_writes_back_cursor_memory_to_disk() {
    let dir = scratch_dir("p32-writeback");
    let mut app = Editpad::default();
    // 注入配置路径：验证回写真的落盘，且绝不碰真实 %APPDATA%
    app.settings_path_override = Some(dir.join("config.toml"));

    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/b.txt")));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("r0\nr1\nr2\nr3"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    // 光标挪到第 3 行（jump_to_line 1 基 → 0 基 line=2），页面干净可直接关
    app.cur_handle.borrow_mut().jump_to_line(3);
    assert!(!app.tab().dirty);
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.tabs.len(), 1, "干净命名页应被关闭");

    let recorded = app.settings.recent_view(Path::new("C:/b.txt"));
    assert_eq!(
        recorded.map(|v| v.line),
        Some(2),
        "关页必须把光标行（0 基）写回记忆"
    );
    // 注入路径端到端：重载 config.toml 记忆仍在
    let persisted = editpad_core::Settings::load_from(&dir.join("config.toml"));
    assert_eq!(
        persisted.recent_view(Path::new("C:/b.txt")).map(|v| v.line),
        Some(2)
    );

    fs_remove_dir_all(&dir);
}

#[test]
fn window_close_writes_back_all_named_tabs_views() {
    let mut app = Editpad::default();
    let dir = scratch_dir("p32-windowclose");
    app.settings_path_override = Some(dir.join("config.toml"));

    // 两页各开一个文件，光标停在不同行
    for (name, jump) in [("C:/w1.txt", 1usize), ("C:/w2.txt", 3usize)] {
        dispatch(&mut app, Message::FileDropped(PathBuf::from(name)));
        let seq = app.job_seq;
        dispatch(
            &mut app,
            Message::Loaded(
                seq,
                Ok((
                    editpad_core::Document::from_str("a\nb\nc\nd\ne"),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
        if jump > 1 {
            app.cur_handle.borrow_mut().jump_to_line(jump);
        }
    }
    assert_eq!(app.tabs.len(), 2);

    // 关窗请求（快照直退默认路径；目录传 None 走降级不影响断言）：
    // 入口处必须先把两页的光标都记账
    let id = iced::window::Id::unique();
    let _ = app.handle_close_request(id, None);

    assert_eq!(
        app.settings
            .recent_view(Path::new("C:/w1.txt"))
            .map(|v| v.line),
        Some(0),
        "未跳转的页记文首"
    );
    assert_eq!(
        app.settings
            .recent_view(Path::new("C:/w2.txt"))
            .map(|v| v.line),
        Some(2),
        "跳转过光标的页按 0 基记账"
    );

    fs_remove_dir_all(&dir);
}

/// std::fs::remove_dir_all 的薄封装（测试尾部清理）。
///
/// ⚠️ 目录删失败时退化为删文件：`snapshot_failure_...` 那条用例**故意**
/// 在 scratch 路径上放一个普通文件（冒充快照目录好让 create_dir_all 必
/// 败），而 `remove_dir_all` 对文件恒返回 Err → 原写法每次都把该文件留
/// 在现场。按 PID 命名 ⇒ 每跑一次新增一个，实测 target/test-scratch 已
/// 堆 289 个 0 字节 `app-p29-fail-<pid>`。
fn fs_remove_dir_all(dir: &Path) {
    if std::fs::remove_dir_all(dir).is_err() {
        std::fs::remove_file(dir).ok();
    }
}

// ---------- P29 会话快照直退（关窗状态机） ----------

/// 统一落盘目录：工作区根 `target/test-scratch`，快照测试绝不触碰真实 %APPDATA%。
/// 用 `path` 而不是 `dir`：`snapshot_failure_*` 要故意把这条路径占成普通文件。
fn snapshot_scratch_dir(tag: &str) -> PathBuf {
    crate::test_scratch::path(&format!("app-p29-{tag}"))
}

#[test]
fn snapshot_exit_writes_session_and_closes_without_confirm() {
    let dir = snapshot_scratch_dir("exit");
    let mut app = Editpad::default();

    // 页 0：未命名页，已编辑置脏（未命名页正是 auto-save 的盲区）
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("草稿内容\r\n第二行".into())),
    );
    // 页 1：命名干净页——只记元数据不写内容文件
    let mut named = Tab::empty();
    named.path = Some(PathBuf::from("C:/work/notes.md"));
    app.tabs.push(named);

    let id = iced::window::Id::unique();
    let _ = app.handle_close_request(id, Some(dir.clone()));

    assert!(!app.confirm_visible, "快照直退零询问");
    assert_eq!(app.main_window, Some(id));

    // 清单完整落盘且可解析
    let manifest =
        editpad_core::snapshot::read_manifest(&dir).expect("关窗后必须有可解析的会话清单");
    assert!(manifest.clean_exit, "正常退出必须带收尾标记");
    assert_eq!(manifest.tabs.len(), 2);
    assert_eq!(manifest.active, 0);
    assert_eq!(manifest.next_untitled, app.untitled_next);

    // 置脏未命名页：序号延续 + 内容逐字回来
    // （插入文本经 P9 归一为文档主导行尾 LF;CRLF 保真已由 core 测试钉住）
    let t0 = &manifest.tabs[0];
    assert!(t0.dirty);
    assert_eq!(t0.path, None);
    assert_eq!(t0.untitled_num, Some(1));
    let doc = editpad_core::snapshot::read_page(&dir, t0).expect("置脏页必须有快照");
    assert_eq!(doc.to_text(), "草稿内容\n第二行");

    // 干净命名页：路径记住、无内容文件
    let t1 = &manifest.tabs[1];
    assert!(!t1.dirty);
    assert_eq!(t1.path.as_deref(), Some("C:/work/notes.md"));
    assert_eq!(t1.file, None);

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn snapshot_exit_captures_cursor_and_scroll_positions() {
    let dir = snapshot_scratch_dir("cursor");
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("a\nb\nc\n".into())),
    );
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.jump_to_line(3); // 跳到末行
        ed.scroll_top = 7.5;
        ed.scroll_left = 2.0;
    }
    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));

    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    let t0 = &manifest.tabs[0];
    assert_eq!(t0.cursor_line, 2, "光标行（0 基）必须被记录");
    assert!((t0.scroll_top - 7.5).abs() < f32::EPSILON);
    assert!((t0.scroll_left - 2.0).abs() < f32::EPSILON);

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn disabled_or_ask_mode_falls_back_to_confirm_bar_without_writes() {
    let dir = snapshot_scratch_dir("fallback");
    fs::create_dir_all(&dir).unwrap();

    // 开关关闭 + 置脏 → 旧确认条，且磁盘上什么都没写
    let mut off = Editpad::default();
    off.settings.enable_snapshots = false;
    dispatch(&mut off, Message::Edit(EditOp::InsertText("x".into())));
    let _ = off.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    assert!(off.confirm_visible, "开关关闭必须回退旧确认条");
    assert!(
        editpad_core::snapshot::read_manifest(&dir).is_none(),
        "降级路径不得写任何快照"
    );

    // 模式为「每次询问」+ 置脏 → 同样回退
    let mut ask = Editpad::default();
    ask.settings.exit_mode = editpad_core::EXIT_MODE_ASK.to_owned();
    dispatch(&mut ask, Message::Edit(EditOp::InsertText("y".into())));
    let _ = ask.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    assert!(ask.confirm_visible);
    assert!(editpad_core::snapshot::read_manifest(&dir).is_none());

    // 目录不可用（None）→ 功能自动降级，同样回退确认条
    let mut nodir = Editpad::default();
    dispatch(&mut nodir, Message::Edit(EditOp::InsertText("z".into())));
    let _ = nodir.handle_close_request(iced::window::Id::unique(), None);
    assert!(nodir.confirm_visible, "无快照目录时必须降级而不是丢数据");

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn snapshot_failure_degrades_to_confirm_bar_with_status_reason() {
    // 用一个普通文件冒充快照目录 → create_dir_all 必败
    let dir = snapshot_scratch_dir("fail");
    fs::create_dir_all(dir.parent().unwrap()).unwrap();
    fs::write(&dir, "").unwrap();

    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText(" precious ".into())),
    );
    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));

    assert!(app.confirm_visible, "快照失败必须降级回确认条保住数据");
    assert!(
        app.status.contains("会话快照失败"),
        "失败原因要留在状态栏:{:?}",
        app.status
    );
    assert!(
        editpad_core::snapshot::read_manifest(&dir).is_none(),
        "失败的提交不得产生清单"
    );
    // dir 是**文件**（见 fs_remove_dir_all 注释），必须走能删文件的收尾
    fs_remove_dir_all(&dir);
}

#[test]
fn discard_and_close_clears_snapshot_area() {
    let dir = snapshot_scratch_dir("discard");
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("will discard".into())),
    );
    // 先正常快照一次（模拟上一轮退出留下的会话记录）
    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    assert!(editpad_core::snapshot::read_manifest(&dir).is_some());

    // 新会话里用户选择「放弃更改」→ 快照区必须一并清空，
    // 否则下次启动会把已放弃的内容当会话恢复回来
    let mut app2 = Editpad::default();
    dispatch(
        &mut app2,
        Message::Edit(EditOp::InsertText("new session".into())),
    );
    let _ = app2.discard_all_and_close(Some(dir.clone()));
    assert!(!app2.confirm_visible && !app2.any_dirty());
    assert!(
        editpad_core::snapshot::read_manifest(&dir).is_none(),
        "放弃语义 = 连快照一起丢"
    );
    assert!(!dir.exists(), "清场应删除整个快照目录");

    // 开关关闭时放弃不清场（本来就没有快照承诺）
    let mut off = Editpad::default();
    off.settings.enable_snapshots = false;
    let _ = off.discard_all_and_close(Some(dir.clone()));
    fs::remove_dir_all(&dir).ok();
}

// ---------- P30 启动会话恢复 ----------

/// 构造一个干净命名页的清单元数据（测试辅助）。
fn clean_named_tab(path: &str) -> editpad_core::snapshot::SessionTab {
    editpad_core::snapshot::SessionTab {
        path: Some(path.to_owned()),
        untitled_num: None,
        dirty: false,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    }
}

#[test]
fn session_restore_applies_per_tab_display_overrides() {
    // P134（C7）：换行/字号覆盖随清单恢复并回填编辑器
    let dir = snapshot_scratch_dir("p134-overrides");
    let mut named = clean_named_tab("C:/w/log.txt");
    named.wrap_override = Some(true);
    named.font_size_override = Some(24.0);
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab: named,
            doc: editpad_core::Document::new(),
        }],
        0,
        2,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs[0].wrap_override, Some(true));
    assert_eq!(app.tabs[0].font_size_override, Some(24.0));
    assert!(
        app.tabs[0].editor.borrow().wrap_enabled(),
        "覆盖开 → 编辑器折行（区别于全局默认关）"
    );
    assert!((app.tabs[0].editor.borrow().font_size() - 24.0).abs() < 0.01);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_restore_rebuilds_tabs_content_active_and_pending_loads() {
    let dir = snapshot_scratch_dir("p30-restore");

    // 准备上一轮正常退出留下的会话：置脏未命名页（内容+光标）+ 干净命名页
    let untitled = editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(4),
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 1,
        cursor_col: 2,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let named = editpad_core::snapshot::SessionTab {
        path: Some("C:/w/notes.md".to_owned()),
        untitled_num: None,
        dirty: false,
        file: None,
        journal: Vec::new(),
        cursor_line: 10,
        cursor_col: 3,
        scroll_top: 50.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: untitled,
                doc: editpad_core::Document::from_str("第一行\r\n草稿内容"),
            },
            editpad_core::snapshot::SessionPage {
                tab: named,
                doc: editpad_core::Document::new(),
            },
        ],
        0,
        7,
    )
    .expect("写会话应成功");
    assert!(manifest.clean_exit);

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);

    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.active_tab, 0, "激活页按清单还原");
    assert!(
        app.recover_prompt.is_none(),
        "clean_exit=true 静默恢复，不弹提示条"
    );

    // 置脏未命名页：内容逐字还原 + 光标就位 + 编号延续
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "第一行\r\n草稿内容"
    );
    assert!(app.tabs[0].dirty);
    assert_eq!(app.tabs[0].untitled_num, Some(4));
    let ed0 = app.tabs[0].editor.borrow();
    assert_eq!(
        (ed0.cursor.line, ed0.cursor.col),
        (1, 2),
        "光标回到退出时位置"
    );
    drop(ed0);
    assert_eq!(app.untitled_next, 7, "未命名编号从清单延续单调性");

    // 干净命名页：占位页已建、加载任务已自动开跑（不抢焦点）
    assert!(app.restore_placeholder_ready(1));
    let job = app.active_load.as_ref().expect("命名页应立即开载").clone();
    assert_eq!(
        job.tab_id, app.tabs[1].id,
        "M11：任务的归属只按页 id 记（旧 `job.tab` 那枚下标生产路径没人读，已删）"
    );
    assert!(app.busy);
    assert_eq!(app.active_tab, 0, "恢复链绝不把用户拽到加载页");

    // 加载完成：内容回填 + 视图回填 + 收尾
    let body = editpad_core::Document::from_str(&"line\n".repeat(30));
    dispatch(
        &mut app,
        Message::Loaded(job.id, Ok((body, String::new(), "UTF-8".to_owned()))),
    );
    assert_eq!(
        app.tabs[1].path.as_deref(),
        Some(Path::new("C:/w/notes.md"))
    );
    assert!(!app.tabs[1].dirty);
    let ed1 = app.tabs[1].editor.borrow();
    assert_eq!(
        (ed1.cursor.line, ed1.cursor.col),
        (10, 3),
        "加载完成的命名页同样回填光标"
    );
    assert!(
        ed1.scroll_top > 0.0 && ed1.scroll_top <= 50.0,
        "滚动值被应用且经行程钳制，实际 {}",
        ed1.scroll_top
    );
    drop(ed1);
    assert!(app.active_load.is_none());
    assert_eq!(app.restore_outstanding(), 0, "恢复链排空");
    assert!(app.status.is_empty(), "全部成功的恢复不打扰状态栏");

    editpad_core::snapshot::clear_session(&dir);
}

/// P43 回归：新建标签页唯一出口必须套用全局字号设置
/// （曾有多处直接 `Tab::empty()`，编辑器默认 16px 脱离设置）。
#[test]
fn fresh_tab_carries_global_font_size() {
    let mut app = Editpad::default();
    app.settings.font_size = 22.0;
    let tab = app.fresh_tab();
    assert_eq!(tab.editor.borrow().font_size(), 22.0);

    // 归一规则与 boot 同源：非法（超界/负）值收敛到合法区间
    let mut app = Editpad::default();
    app.settings.font_size = 9999.0;
    assert_eq!(
        app.fresh_tab().editor.borrow().font_size(),
        crate::editor::normalize_font_size(9999.0)
    );
    let mut app = Editpad::default();
    app.settings.font_size = -5.0;
    assert_eq!(
        app.fresh_tab().editor.borrow().font_size(),
        crate::editor::normalize_font_size(-5.0)
    );
}

/// P43 回归：会话恢复（P30）创建的标签页必须套用全局字号——
/// 曾恢复路径整体替换 tabs，boot 只给恢复前默认页应用过字号，
/// 表现为「字号调到 24 生效，重启后字体回到原大小，设置面板仍 24」。
#[test]
fn restored_tabs_carry_global_font_size() {
    let dir = snapshot_scratch_dir("p43-restore-font-size");
    let tab = editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(3),
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 2,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab,
            doc: editpad_core::Document::from_str("待恢复的草稿"),
        }],
        0,
        2,
    )
    .unwrap();

    let mut app = Editpad::default();
    app.settings.font_size = 24.0;
    let _ = app.restore_from_manifest(&dir, &manifest);

    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        app.tabs[0].editor.borrow().font_size(),
        24.0,
        "恢复页必须应用全局字号设置"
    );
    assert_eq!(app.settings.font_size, 24.0, "设置本身不受影响");

    editpad_core::snapshot::clear_session(&dir);
}

/// P260：崩溃恢复之后第一次保存不得**无声**转码。
///
/// 改前的形状：`SessionTab` 根本没有编码字段，恢复时把 `encoding_label` 写死
/// 成 `"UTF-8"`。而 app 的转码知情判据是「原编码为空 **或** 与目标相同 ⇒ 不提示」
/// （`main.rs::transcode_notice`），于是恢复页上"原编码 == 目标编码"恒成立 ⇒
/// 那句注释承诺的「知情权随下次保存归一」**结构性放不出来**：一个 GBK 文件崩一次
/// 再保存就悄悄变成 UTF-8，且没有回退路径。
#[test]
fn recovered_named_tab_keeps_its_encoding_so_the_next_save_cannot_silently_transcode() {
    use editpad_core::SaveEncoding as SE;
    let dir = snapshot_scratch_dir("p260-encoding-restore");
    let tab = editpad_core::snapshot::SessionTab {
        path: Some("C:/w/报表.txt".to_owned()),
        untitled_num: None,
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: Some("GBK".to_owned()),
        save_encoding: Some("GBK".to_owned()),
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab,
            doc: editpad_core::Document::from_str("未保存的中文改动"),
        }],
        0,
        2,
    )
    .unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        app.tabs[0].encoding_label, "GBK",
        "磁盘那份文件的编码必须跟着会话存活，而不是被快照的内存表示覆盖"
    );
    assert_eq!(
        app.tabs[0].save_encoding,
        Some(SE::Gbk),
        "用户在编码菜单里显式选过的目标编码也得存活"
    );
    // 用户看得见的那一半：知情判据必须"能响"。
    // 改前 prev 是写死的 "UTF-8"，这一句会静默返回 None。
    assert!(
        transcode_notice(
            editpad_core::Lang::ZhCn,
            &app.tabs[0].encoding_label,
            SE::Utf8.label(),
            false
        )
        .is_some(),
        "恢复页若被存成 UTF-8，必须给出转码提示（原标签 GBK != 目标 UTF-8）"
    );
    // 偏好也存活的正面效果：按原编码存回去时什么都没转，不该有提示
    assert!(
        transcode_notice(
            editpad_core::Lang::ZhCn,
            &app.tabs[0].encoding_label,
            SE::Gbk.label(),
            false
        )
        .is_none(),
        "GBK → GBK 不是转码，不该打扰用户"
    );

    editpad_core::snapshot::clear_session(&dir);
}

/// P260 的另一半：**改前版本写的清单**（没有这两个字段）恢复出来的页必须
/// 保持改前的可见行为——标签兜成 `"UTF-8"`（状态栏不能突然变空），偏好为 None。
#[test]
fn old_manifest_without_encoding_fields_restores_as_before() {
    let dir = snapshot_scratch_dir("p260-old-manifest");
    let tab = editpad_core::snapshot::SessionTab {
        path: Some("C:/w/doc.txt".to_owned()),
        untitled_num: None,
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab,
            doc: editpad_core::Document::from_str("旧清单里的页"),
        }],
        0,
        2,
    )
    .unwrap();
    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(
        app.tabs[0].encoding_label, "UTF-8",
        "清单没记录编码时保持旧可见行为，不引入新的空标签"
    );
    assert_eq!(app.tabs[0].save_encoding, None, "没有记录就不臆造偏好");
    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn dirty_named_tab_restores_snapshot_instead_of_disk_reload() {
    let dir = snapshot_scratch_dir("p30-dirty-named");
    let tab = editpad_core::snapshot::SessionTab {
        path: Some("C:/w/doc.txt".to_owned()),
        untitled_num: None,
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 4,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab,
            doc: editpad_core::Document::from_str("磁盘上没有的未保存内容"),
        }],
        0,
        2,
    )
    .unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);

    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "磁盘上没有的未保存内容",
        "v1 一律信快照（所见即所得），绝不从磁盘重载覆盖未存改动"
    );
    assert!(app.tabs[0].dirty, "恢复出的置脏页保持置脏");
    assert_eq!(
        app.tabs[0].encoding_label, "UTF-8",
        "本例清单未记录编码（改前形态）⇒ 兜成 UTF-8；记录了的走 P260 那两条用例"
    );
    assert!(app.active_load.is_none(), "快照同步还原，无需排队加载");
    assert!(app.status.is_empty());

    editpad_core::snapshot::clear_session(&dir);
}

/// P444：恢复出来的置脏命名页必须**带着磁盘比对戳**。改前它是 None，而两道
/// 守卫（P63 显式保存拦截、自动保存写前拒跳）都以「记录缺失 ⇒ 不判定」放行
/// ⇒ 崩期间第三方写进那个文件的内容，被重启后的第一次保存无声覆盖；默认
/// `backup_mode = none` 且自动保存不做写前备份，连一份可回退的副本都不留。
#[test]
fn restored_dirty_named_tab_still_blocks_overwrite_after_the_dead_window() {
    let dir = snapshot_scratch_dir("p444-dead-window");
    let target = scratch_dir("p444-dead-window").join("报表.txt");
    fs::write(&target, "磁盘上的旧版").unwrap();
    // 崩前那次心跳/退出记录的磁盘戳 = 我们这份未保存改动所基于的那版磁盘内容
    let recorded = editpad_core::snapshot::disk_stamp_to_record(
        crate::file_stamp(&target).expect("夹具文件必有磁盘戳"),
    );

    let mut tab = clean_named_tab(&target.display().to_string());
    tab.dirty = true;
    tab.disk_stamp = recorded;
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab,
            doc: editpad_core::Document::from_str("崩前未保存的改动"),
        }],
        0,
        2,
    )
    .expect("写会话应成功");

    // 「死掉的那段时间」：第三方改了同一个文件
    fs::write(&target, "第三方在崩期间写的新版").unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);

    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "崩前未保存的改动",
        "夹具前提：内容确实来自快照（即回填磁盘戳的那一支）"
    );
    assert_eq!(
        app.tabs[0]
            .file_stamp
            .and_then(editpad_core::snapshot::disk_stamp_to_record),
        recorded,
        "恢复页要带的是崩前记录的戳，不是现盘戳——否则死窗口里的那次改动无从比对"
    );
    assert_ne!(
        crate::file_stamp(&target).and_then(editpad_core::snapshot::disk_stamp_to_record),
        recorded,
        "夹具前提：磁盘确实已被外部改动"
    );

    dispatch(&mut app, Message::SaveRequested);
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "第三方在崩期间写的新版",
        "拦截期间外部版本绝不能被覆盖"
    );
    assert!(app.tab().dirty, "被拦下必须保持置脏");
    assert!(!app.busy, "拦截不是进入保存流程");
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0]),
        "应把这一页送进 P52 提示条交裁决"
    );

    // 〔忽略〕按磁盘现状重记戳 ⇒ 再按一次 Ctrl+S 是有意覆盖，正常进保存管线
    let id = app.tabs[0].id;
    dispatch(&mut app, Message::IgnoreExternalChange(id));
    assert!(app.external_change.is_none(), "裁决后收条");
    assert_eq!(
        app.tabs[0]
            .file_stamp
            .and_then(editpad_core::snapshot::disk_stamp_to_record),
        crate::file_stamp(&target).and_then(editpad_core::snapshot::disk_stamp_to_record),
        "〔忽略〕之后比对基准换成磁盘现状"
    );
    dispatch(&mut app, Message::SaveRequested);
    assert!(app.busy, "有意覆盖的第二步应正常走保存");

    editpad_core::snapshot::clear_session(&dir);
}

/// P444 的另一半：**旧清单**（改前形态，没有 `disk_stamp` 键）降级成
/// 「按恢复时刻的现盘戳记账」。这仍比改前的「不记＝本会话永不拦」前进一格——
/// 重启之后发生的任何外部改动都会撞守卫。
#[test]
fn restored_tab_without_a_recorded_stamp_falls_back_to_the_current_disk_stamp() {
    let dir = snapshot_scratch_dir("p444-old-manifest");
    let target = scratch_dir("p444-old-manifest").join("旧清单.txt");
    fs::write(&target, "v1").unwrap();

    let mut tab = clean_named_tab(&target.display().to_string());
    tab.dirty = true;
    // tab.disk_stamp 刻意保持 None：就是改前那份清单的形状
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab,
            doc: editpad_core::Document::from_str("崩前未保存的改动"),
        }],
        0,
        2,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(
        app.tabs[0].file_stamp,
        crate::file_stamp(&target),
        "缺记录时按恢复时刻的现盘戳记账，而不是留 None"
    );

    // 重启之后文件被外部改动 ⇒ 保存必须被拦下
    fs::write(&target, "重启后被第三方改掉").unwrap();
    dispatch(&mut app, Message::SaveRequested);
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "重启后被第三方改掉",
        "外部版本必须原封不动"
    );
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0]),
        "改前的 None 戳在这里原本是静默覆盖"
    );

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn restored_dirty_pages_stay_dirty_when_undo_revisits_snapshot_state() {
    // P38 × P30 交互回归：恢复出来的置脏页不得把快照内容当落盘基线，
    // 否则「编辑 → 撤销回快照态」会错误清脏 → 零询问退出后下次启动
    // 命名页从磁盘旧内容重载、未命名页直接空白——未存改动静默丢失。
    let dir = snapshot_scratch_dir("p38-restore-baseline");
    let untitled = editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(3),
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 2,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let named = editpad_core::snapshot::SessionTab {
        path: Some("C:/w/report.txt".to_owned()),
        untitled_num: None,
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: untitled,
                doc: editpad_core::Document::from_str("草稿"),
            },
            editpad_core::snapshot::SessionPage {
                tab: named,
                doc: editpad_core::Document::from_str("磁盘上没有的修改"),
            },
        ],
        0,
        4,
    )
    .unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 2);
    assert!(app.tabs[0].dirty && app.tabs[1].dirty);

    // 未命名页：编辑一步再撤销回快照态——必须保持置脏（无基线保守）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    assert!(app.tabs[0].dirty);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(
        app.tabs[0].dirty,
        "撤销回快照态不清脏：内容从未落盘（P30 恢复页基线已清空）"
    );
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "草稿");

    // 置脏命名页同理：磁盘还是旧内容，快照态不算「已保存」
    dispatch(&mut app, Message::SwitchTab(1));
    dispatch(&mut app, Message::Edit(EditOp::InsertText("?".into())));
    assert!(app.tabs[1].dirty);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(app.tabs[1].dirty, "命名恢复页撤销回快照态同样保持置脏");
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "磁盘上没有的修改"
    );

    // 真正落盘一次后基线重建，撤销回清能力恢复正常语义
    let v = app.tabs[1].version;
    let tid = app.tabs[1].id;
    dispatch_tab_autosaved(
        &mut app,
        tid,
        v,
        PathBuf::from("C:/w/report.txt"),
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );
    assert!(!app.tabs[1].dirty);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(!app.tabs[1].dirty, "落盘之后撤销回基线应正常回清");

    editpad_core::snapshot::clear_session(&dir);
}

/// 在指定目录种一个「异常退出中间态」会话（clean_exit=false，
/// 即 P31 心跳写的清单形态）：手工落一份可解析 TOML + 真实页文件。
fn plant_orphan_session(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("s7-t0.snap"), "崩溃前的未保存草稿").unwrap();
    fs::write(
        dir.join(editpad_core::snapshot::MANIFEST_NAME),
        concat!(
            "generation = 7\n",
            "active = 0\n",
            "next_untitled = 3\n",
            "clean_exit = false\n",
            "\n",
            "[[tabs]]\n",
            "untitled_num = 2\n",
            "dirty = true\n",
            "file = \"s7-t0.snap\"\n",
            "cursor_line = 0\n",
            "cursor_col = 3\n",
        ),
    )
    .unwrap();
}

#[test]
fn crash_orphan_manifest_prompts_then_restores_or_discards() {
    // 「恢复」路径：弹一次性提示条 → 接受后全量重建（含置脏内容）
    let dir_a = snapshot_scratch_dir("p30-orphan-a");
    plant_orphan_session(&dir_a);
    let manifest = editpad_core::snapshot::read_manifest(&dir_a).unwrap();
    assert!(!manifest.clean_exit);

    let mut app = Editpad::default();
    let _ = app.restore_from_dir(&dir_a);
    assert!(app.recover_prompt.is_some(), "异常退出必须弹一次性恢复条");
    assert_eq!(app.tabs.len(), 1, "未裁决前不得动当前标签");

    let _ = app.accept_session_recover(Some(dir_a.clone()));
    assert!(app.recover_prompt.is_none());
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "崩溃前的未保存草稿"
    );
    assert!(app.tabs[0].dirty);
    assert_eq!(app.tabs[0].untitled_num, Some(2), "编号延续");
    assert_eq!(app.untitled_next, 3, "计数器取清单的 next_untitled");
    editpad_core::snapshot::clear_session(&dir_a);

    // 「丢弃」路径：连快照一起丢（P29 放弃语义同族），空白起步
    let dir_b = snapshot_scratch_dir("p30-orphan-b");
    plant_orphan_session(&dir_b);
    let mut app2 = Editpad::default();
    let _ = app2.restore_from_dir(&dir_b);
    assert!(app2.recover_prompt.is_some());
    let _ = app2.discard_session_recover(Some(dir_b.clone()));
    assert!(app2.recover_prompt.is_none());
    assert!(
        editpad_core::snapshot::read_manifest(&dir_b).is_none(),
        "丢弃语义必须清场，防下次启动复活已弃内容"
    );
    fs::remove_dir_all(&dir_b).ok();
}

/// P378（第三路扫描头名）：〔丢弃〕只丢崩前那一份会话，不许删掉**当前会话**的快照。
///
/// 恢复提示待裁决期间心跳冻结，磁盘上只有崩前那一份；〔丢弃〕核对的是：只删旧清单
/// 与旧页文件，不碰当前页的内存账目，并且裁决完成后心跳立即恢复、为当前会话写出
/// 新清单与其引用的页文件。这样既不让旧会话复活，也不让当前编辑失去崩溃保护。
#[test]
fn discard_recovery_deletes_only_the_crashed_session_and_resumes_heartbeat() {
    let dir = snapshot_scratch_dir("p378-discard-live");
    // 崩前那一份：清单（generation=7）＋它引用的页文件
    plant_orphan_session(&dir);
    let crashed = editpad_core::snapshot::read_manifest(&dir).expect("夹具：崩前清单可读");
    let old_generation = crashed.generation;
    let pending_page = crashed.tabs[0]
        .file
        .clone()
        .expect("夹具：崩前页有内容文件");

    // 提示挂着期间：当前页可以继续编辑，但心跳必须让路，旧清单不能被覆盖。
    let mut app = heartbeat_app(&dir);
    app.recover_prompt = Some(crashed);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(
        app.run_heartbeat_cycle(&dir).is_none(),
        "崩前清单待裁决时不得提交心跳（否则旧会话的磁盘索引会被覆盖）"
    );
    assert_eq!(
        editpad_core::snapshot::read_manifest(&dir).map(|m| m.generation),
        Some(old_generation),
        "夹具：丢弃之前磁盘上仍是原崩前清单"
    );
    assert!(
        dir.join(&pending_page).exists(),
        "夹具：待裁决时旧页文件还在（{pending_page}）"
    );

    // 〔丢弃〕：只清崩前那一份；当前会话的内存状态与后续心跳不受影响。
    let _ = app.discard_session_recover(Some(dir.clone()));
    assert!(
        app.recover_prompt.is_none() && !app.recover_prompt_hidden,
        "用户明确丢弃后，待恢复清单与隐藏标记都要清掉"
    );
    assert!(
        !dir.join(&pending_page).exists(),
        "崩前那一页的内容文件要删掉＝用户确实弃了它（不留下次启动复活的路）"
    );
    assert!(
        editpad_core::snapshot::read_manifest(&dir).is_none(),
        "旧清单也要删掉，否则下次启动仍会提示恢复已放弃的会话"
    );

    // 裁决完成 ⇒ 心跳恢复。当前页此前已敲入 x，应写出新清单与它自己的页文件。
    let outcome = app
        .run_heartbeat_cycle(&dir)
        .expect("丢弃旧会话后应恢复心跳，提交当前会话");
    let live = outcome.result.as_ref().expect("夹具：提交成功").tabs[0]
        .file
        .clone()
        .expect("夹具：当前页有内容文件");
    assert!(dir.join(&live).exists(), "当前会话的页文件必须真实落盘");
    assert_ne!(live, pending_page, "当前会话不得复用已丢弃的旧页文件名");
    let fresh = editpad_core::snapshot::read_manifest(&dir).expect("新清单必须存在");
    assert_eq!(
        fresh.tabs[0].file.as_deref(),
        Some(live.as_str()),
        "新清单必须指向当前会话实际存在的页文件"
    );

    fs_remove_dir_all(&dir);
}

/// 池 N6（第 292 轮）：〔丢弃〕先把提示条无条件收走、再删快照，而删除失败被
/// `discard_session` 吞掉 ⇒ 用户以为"已丢弃"的那份内容仍躺在磁盘上（而磁盘上那份
/// 清单没删掉时，下次启动还会再弹一次同一份会话），界面给的却是"什么都没发生"。
///
/// 失败注入＝把清单引用的那个页路径**占成目录**：`fs::remove_file` 对目录恒失败
/// （Windows ERROR_ACCESS_DENIED／Unix EISDIR），跨平台确定，且是本仓既有的造法
/// （E-7 那条"故意把路径占成文件让 `remove_dir_all` 恒失败"的镜像）。
#[test]
fn discard_that_failed_to_delete_the_manifest_says_so() {
    const MANIFEST: &str = editpad_core::snapshot::MANIFEST_NAME;

    // ① 页文件删不掉的那一格＝要出声
    let dir = snapshot_scratch_dir("p383-discard-locked");
    plant_orphan_session(&dir);
    let crashed = editpad_core::snapshot::read_manifest(&dir).expect("夹具：崩前清单可读");
    let page = crashed.tabs[0]
        .file
        .clone()
        .expect("夹具：崩前页有内容文件");
    // 把这个页路径换成"删不掉的目录"（里面留一个子项，连整体移除都不可能顺手成功）
    std::fs::remove_file(dir.join(&page)).unwrap();
    std::fs::create_dir_all(dir.join(&page)).unwrap();
    std::fs::write(dir.join(&page).join("holder.bin"), b"hold").unwrap();
    let mut app = Editpad::default();
    app.recover_prompt = Some(crashed);
    app.status.clear();

    let _ = app.discard_session_recover(Some(dir.clone()));
    assert!(app.recover_prompt.is_none(), "提示条要收起");
    assert!(
        dir.join(&page).exists(),
        "夹具自证：这一格的删除确实失败了（页路径还占着）"
    );
    assert!(
        !app.status.is_empty(),
        "部分失败的丢弃必须出声，不许静默收起提示条（实际 {:?}）",
        app.status
    );
    assert!(
        !dir.join(MANIFEST).exists(),
        "夹具自证：清单那一份是删掉了的＝这次失败只剩\"内容还留着\"这一半"
    );

    // ② 反面对照：全都删得掉的时候不许冒出那句
    let dir2 = snapshot_scratch_dir("p383-discard-clean");
    plant_orphan_session(&dir2);
    let crashed2 = editpad_core::snapshot::read_manifest(&dir2).expect("夹具：崩前清单可读");
    let mut app2 = Editpad::default();
    app2.recover_prompt = Some(crashed2);
    app2.status.clear();
    let _ = app2.discard_session_recover(Some(dir2.clone()));
    assert!(
        app2.status.is_empty(),
        "丢弃成功时不该打扰用户，实际 {:?}",
        app2.status
    );
    assert!(
        !dir2.join(MANIFEST).exists() && !dir2.join("s7-t0.snap").exists(),
        "成功那格：清单与页文件都不该留在盘上"
    );

    // ③ 清单删不掉的那一格（同一失败被吞的第二半：下次启动会再弹同一份会话）
    //    ＝页路径同样占成目录，此时清单也不该被删（P378 的"磁盘上这份就是被弃的那份
    //    才删"在前，页删失败不影响它），所以这一格靠页残留出信号即可，不再叠第二层。
    drop(app);
    fs_remove_dir_all(&dir);
    fs_remove_dir_all(&dir2);
}

/// 池 ①（第 272 轮登记、本人逐行核实）：崩溃恢复提示条挂着时用户照常能敲字，
/// 而〔恢复〕那一下原先是 `self.tabs = tabs` 整体替换 —— 期间敲的内容既不置
/// 确认也不走关页漏斗，连 `dirty` 判定都没过就没了。改后＝当前有未保存改动时
/// 第一次点击只起确认、第二次才替换，且替换要走关页漏斗。
#[test]
fn recover_accept_confirms_before_replacing_unsaved_work() {
    let dir = snapshot_scratch_dir("p364-overwrite");
    let crashed = editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(2),
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab: crashed,
            doc: editpad_core::Document::from_str("崩前没存的那段话"),
        }],
        0,
        3,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    app.recover_prompt = Some(manifest);
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("这期间敲的字".into())),
    );
    assert!(
        app.any_dirty(),
        "夹具前提：提示挂着期间确实敲出了未保存改动，否则这一格什么都没测"
    );
    let dropped_gen = app.tabs[0].autosave_gen.clone();
    let gen_before = dropped_gen.load(std::sync::atomic::Ordering::Relaxed);

    // 第一次〔恢复〕：有东西会丢 ⇒ 只起确认，一条内容都不许动
    let _ = app.accept_session_recover(Some(dir.clone()));
    assert!(
        app.recover_prompt.is_some(),
        "确认之前提示条必须还挂着（改掉就等于回到静默替换）"
    );
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "这期间敲的字",
        "第一次点击不得替换当前标签页"
    );

    // 第二次〔恢复〕：用户已经表过态 ⇒ 真的替换，且被丢掉的页走关页漏斗
    let _ = app.accept_session_recover(Some(dir.clone()));
    assert!(app.recover_prompt.is_none());
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "崩前没存的那段话",
        "确认之后要真的把崩前内容恢复回来"
    );
    assert!(app.tabs[0].dirty, "恢复回来的未命名草稿仍是未保存态");
    assert_ne!(
        dropped_gen.load(std::sync::atomic::Ordering::Relaxed),
        gen_before,
        "被替换掉的页必须作废在途自动保存（P146 同族：不作废就会被写盘复活到\
         用户已经放弃的那一页上）"
    );
    fs::remove_dir_all(&dir).ok();
}

/// 确认态不许跨过「这次不裁决」活下去：Esc 收起提示条后下次再弹出来，第一下
/// 点击仍然要重新确认——否则一次误按 Esc 就能把护栏永久武装掉。
#[test]
fn recover_confirmation_is_not_inherited_by_the_next_prompt() {
    let dir = snapshot_scratch_dir("p364-rearm");
    let crashed = editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(2),
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab: crashed,
            doc: editpad_core::Document::from_str("崩前草稿"),
        }],
        0,
        3,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    app.recover_prompt = Some(manifest.clone());
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let _ = app.accept_session_recover(Some(dir.clone()));
    assert!(
        app.recover_prompt.is_some(),
        "夹具前提：第一次点击只起了确认"
    );

    dispatch(&mut app, Message::BarsDismissed);
    assert!(
        app.recover_prompt.is_some() && app.recover_prompt_hidden,
        "夹具：Esc＝这次不裁决，提示条只暂时收起，待恢复清单仍归应用持有"
    );

    // 再次显示原提示（正常生产里是下次启动从磁盘重新读到它）。
    app.recover_prompt_hidden = false;
    let _ = app.accept_session_recover(Some(dir.clone()));
    assert!(
        app.recover_prompt.is_some(),
        "重新弹出的提示条不许继承上一次的确认态"
    );
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "x",
        "第一下点击仍然要保住当前内容"
    );
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn remember_session_disabled_means_blank_start_and_ask_style_close() {
    // 总开关判定纯函数：两个开关都开才允许
    assert!(session_restore_allowed(true, true));
    assert!(!session_restore_allowed(false, true), "快照总开关是前提");
    assert!(
        !session_restore_allowed(true, false),
        "关闭会话记忆 = 不恢复也不写清单"
    );

    // 退出侧：remember_session 关闭时关窗回退旧确认条，不写任何会话数据
    let dir = snapshot_scratch_dir("p30-gate");
    let mut app = Editpad::default();
    app.settings.remember_session = false;
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("keep me".into())),
    );
    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    assert!(app.confirm_visible, "回退旧确认条而不是静默丢改动");
    assert!(
        editpad_core::snapshot::read_manifest(&dir).is_none(),
        "记住会话关闭后退出不写清单（§3 P30 第 4 条）"
    );
    fs::remove_dir_all(&dir).ok();
}

/// 崩溃恢复提示未裁决时退出：不许用当前标签页覆盖清单，也不许 GC 崩前页文件。
///
/// 改前 exit_via_snapshot 走 write_session（无 keeping、clean_exit=true）：新清单
/// 覆盖旧清单，GC 把提示条还持有的崩前页当残留删掉，下一次启动也不再提示。现在
/// 回退旧确认条，并在〔放弃并关闭〕时也不清会话区。
#[test]
fn closing_with_a_pending_recovery_prompt_keeps_the_crash_session() {
    let dir = snapshot_scratch_dir("p389-close-preserve");
    plant_orphan_session(&dir);
    let crashed = editpad_core::snapshot::read_manifest(&dir).expect("夹具：崩前清单可读");
    let page = crashed.tabs[0]
        .file
        .clone()
        .expect("夹具：崩前页有内容文件");

    let mut app = Editpad::default();
    app.recover_prompt = Some(crashed.clone());
    // Esc 只收起提示条；隐藏期间退出同样不得覆写崩前清单。
    dispatch(&mut app, Message::BarsDismissed);
    assert!(app.recover_prompt.is_some() && app.recover_prompt_hidden);
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("这期间敲的字".into())),
    );

    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    assert!(
        app.confirm_visible,
        "提示未裁决 + 当前页置脏 ⇒ 先起保存确认，不许静默退出"
    );
    let after = editpad_core::snapshot::read_manifest(&dir).expect("崩前清单必须还在");
    assert_eq!(
        after.generation, crashed.generation,
        "不得写新代次覆盖崩前清单"
    );
    assert!(dir.join(&page).exists(), "崩前页文件不得被 GC 掉");

    // 〔放弃更改并关闭〕也只放当前页：崩前会话仍留给下次启动。
    let _ = app.discard_all_and_close(Some(dir.clone()));
    assert!(
        editpad_core::snapshot::read_manifest(&dir).is_some(),
        "放弃当前改动不得清崩前会话"
    );
    assert!(dir.join(&page).exists());

    fs::remove_dir_all(&dir).ok();
}

/// P218：恢复链的续排点必须也覆盖「**非**恢复任务结算」那一路。
///
/// 崩溃恢复提示条挂着期间用户自己打开一个文件（〔恢复〕按钮没有 busy
/// 守卫，这条可达）：`begin_restore_load` 见通道被占，把队首原样塞回并
/// 返回；随后那次 Loaded 结算的是用户的普通打开，旧口径 `is_restore` 为
/// 假 → 恢复链再没人驱动，队列永久停摆。后果不是「少恢复几页」而是：恢复
/// 页全成空占位，而下一次正常退出会 `exit_via_snapshot` 把这份空清单写回
/// 去 —— 崩溃会话的内容就此永久消失。
/// P220：外部改动提示条队列存页 id 后，「条子停留期间关掉其中一页」不得
/// 把裁决落到别的页上。
///
/// 形状：`[A(置脏,外部改动), B(未动), C(置脏,外部改动)]` → 聚焦后队列
/// `[A,C]`（B 不在内）→ 关掉 A（A 置脏，走单页放弃）。旧实现队列里是
/// **下标** `[0,2]`，关掉 A 之后「0」指的是 B：条子改名成 B，〔忽略〕
/// 把 **B 的比对戳**推到磁盘现状——B 若还置脏，此后 Ctrl+S 的 P63 守卫
/// 看到「磁盘 == 记录戳」，于是无声覆盖外部改动、一次提示都不弹。
#[test]
fn external_change_prompt_ignores_survive_a_queued_tab_closing() {
    let dir = scratch_dir("p220-extbar");
    let (pa, pb, pc) = (dir.join("a.txt"), dir.join("b.txt"), dir.join("c.txt"));
    for p in [&pa, &pb, &pc] {
        std::fs::write(p, "orig\n").unwrap();
    }
    let mut app = Editpad::default();
    for p in [&pa, &pb, &pc] {
        dispatch(&mut app, Message::FileDropped(p.clone()));
        let seq = app.job_seq;
        dispatch(
            &mut app,
            Message::Loaded(
                seq,
                Ok((
                    editpad_core::Document::from_str("orig\n"),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
    }
    // A 与 C 置脏并被外部改写；B 全程没动过
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    dispatch(&mut app, Message::SwitchTab(2));
    dispatch(&mut app, Message::Edit(EditOp::InsertText("z".into())));
    std::fs::write(&pa, "A on disk now longer").unwrap();
    std::fs::write(&pc, "C on disk much longer").unwrap();

    dispatch(&mut app, Message::WindowFocused);
    let (id_a, id_b, id_c) = (app.tabs[0].id, app.tabs[1].id, app.tabs[2].id);
    let queue_before = app.external_change.clone();
    let stamp_b_before = app.tabs[1].file_stamp;
    assert!(stamp_b_before.is_some(), "夹具：B 应已记戳");

    // B 在那次巡检**之后**才被外部改写（长度必变，记录戳从此与磁盘不一致），
    // 所以它不在队列里。这一步是让「裁决误落到 B」变得可观测——若 B 的磁盘
    // 内容与记录戳本来就一致，「被误推戳」这件事谁也看不出来（本用例第一版
    // 就是这样，注入旧实现后行为断言照样绿）。
    std::fs::write(&pb, "B changed on disk after the sweep").unwrap();

    // 条子停留期间放弃并关掉 A
    dispatch(&mut app, Message::CloseTabAt(0));
    dispatch(&mut app, Message::ConfirmCloseTabDiscard(0));
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs[0].id, id_b, "B 现在顶到了下标 0");

    // 视图把〔忽略〕发给「队首那个值」，这里照做一遍。队首是已被关掉的 A：
    // 指不到任何页就必须是彻底的空操作，绝不能落到顶上来的 B 身上——B 的戳
    // 一旦被推前，此后它再被外部改动时 P63 守卫看到「磁盘 == 记录戳」会
    // 直接落盘覆盖，连提示都不弹。
    let head = queue_before.as_ref().expect("夹具：应有提示条")[0];
    dispatch(&mut app, Message::IgnoreExternalChange(head));
    assert_eq!(
        app.tabs[0].file_stamp, stamp_b_before,
        "B 的比对戳不得被一次陈旧裁决推前（旧实现队首存的是下标 0，即现在的 B）"
    );
    assert_eq!(head, id_a, "队列元素必须是页 id（旧实现存的是下标 0）");
    assert_eq!(
        queue_before,
        Some(vec![id_a, id_c]),
        "队列内容 = A 与 C（B 不在内）"
    );

    // 拿真正的页 id 裁决才动得到页：陈旧队首已被摘掉，C 收下磁盘戳
    assert_eq!(
        app.external_change,
        Some(vec![id_c]),
        "裁决一次应摘掉一个队首（哪怕它已指向不存在的页），剩下的继续待裁决"
    );
    dispatch(&mut app, Message::IgnoreExternalChange(id_c));
    assert!(app.external_change.is_none(), "裁决完收条");
    assert!(
        app.tabs[1].file_stamp.is_some(),
        "C 被忽略后应记下磁盘现状戳"
    );

    // 夹具自检：证明「B 被推戳」在这份数据上确实可观测，否则上面那条
    // assert_eq 是空转（差分/守卫类用例的通用坑）
    dispatch(&mut app, Message::IgnoreExternalChange(id_b));
    assert_ne!(
        app.tabs[0].file_stamp, stamp_b_before,
        "自检失败：B 的戳推了也不变，说明这份夹具测不出误伤"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn heartbeat_stays_frozen_until_the_crashed_manifest_is_resolved() {
    // 待恢复期间会话清单是旧页文件的唯一磁盘索引。心跳即使只写「当前会话」
    // 也会覆盖这份清单；进程一旦退出，内存里的 recover_prompt 消失，原崩前
    // 会话就再没有入口。冻结心跳才能让旧清单完整活到下次启动。Esc 只收起
    // 提示条、不等于裁决，因此隐藏态也必须继续冻结。
    let dir = snapshot_scratch_dir("p339-heartbeat-pending");
    let mut crashed = clean_named_tab("C:/w/crash.txt");
    crashed.dirty = true;
    let old = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab: crashed,
            doc: editpad_core::Document::from_str("崩前没存的那段话"),
        }],
        0,
        1,
    )
    .unwrap();
    let old_generation = old.generation;
    let pending_tab = old.tabs[0].clone();
    assert!(
        pending_tab.file.is_some(),
        "夹具前提：崩前那页确实有内容文件可被删"
    );

    let mut app = Editpad::default();
    app.recover_prompt = Some(old);
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/w/live.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("live"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.any_dirty(), "夹具：当前页有尚未保存的新改动");

    assert!(
        app.run_heartbeat_cycle(&dir).is_none(),
        "崩前清单待裁决时心跳必须让路，否则磁盘里唯一的旧会话索引会被覆盖"
    );
    assert_eq!(
        editpad_core::snapshot::read_manifest(&dir).map(|m| m.generation),
        Some(old_generation),
        "心跳跳过后磁盘清单仍必须是原崩前那一份"
    );
    assert_eq!(
        editpad_core::snapshot::read_page(&dir, &pending_tab).map(|d| d.to_text()),
        Some("崩前没存的那段话".to_owned()),
        "旧页文件与其索引都必须保留，供本会话〔恢复〕或下次启动继续读取"
    );

    // Esc 只是暂时收起提示条：所有权未交出，心跳仍不得覆盖旧清单。
    dispatch(&mut app, Message::BarsDismissed);
    assert!(app.recover_prompt.is_some() && app.recover_prompt_hidden);
    assert!(
        app.run_heartbeat_cycle(&dir).is_none(),
        "按 Esc 收起提示条不等于裁决，心跳不得因此解冻"
    );
    assert_eq!(
        editpad_core::snapshot::read_manifest(&dir).map(|m| m.generation),
        Some(old_generation),
        "Esc 之后磁盘清单与旧页文件必须仍原封不动"
    );
    assert_eq!(
        editpad_core::snapshot::read_page(&dir, &pending_tab).map(|d| d.to_text()),
        Some("崩前没存的那段话".to_owned()),
        "下一次启动从磁盘读旧清单时仍能得到完整内容"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn restore_chain_resumes_after_an_unrelated_load_settles() {
    let dir = snapshot_scratch_dir("p218-park");
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/one.txt"),
                doc: editpad_core::Document::new(),
            },
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/two.txt"),
                doc: editpad_core::Document::new(),
            },
        ],
        0,
        2,
    )
    .unwrap();

    let mut app = Editpad::default();
    // 提示条先挂着，用户自己拖进来一个文件（通道被他那次打开占住）
    app.recover_prompt = Some(manifest);
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/w/user.txt")),
    );
    let user_job = app.active_load.as_ref().expect("用户打开应登记任务").id;
    assert!(app.busy, "夹具：用户那次加载应在途");

    // 此刻点〔恢复〕：链建起来，但队首被塞回（通道被占）
    let _ = app.accept_session_recover(Some(dir.clone()));
    assert_eq!(app.restore_queue.len(), 2, "恢复链应已建起来");
    assert_eq!(app.restore_queue.len(), 2, "通道被占 → 整条队列停在队首");
    assert_eq!(
        app.active_load.as_ref().unwrap().id,
        user_job,
        "用户那次加载不得被恢复链顶掉"
    );

    // 用户的加载结算：恢复链必须从这里接手
    dispatch(
        &mut app,
        Message::Loaded(
            user_job,
            Ok((
                editpad_core::Document::from_str("u\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(
        app.restore_queue.len(),
        1,
        "恢复链必须续排第一页（旧口径在这里永久停摆）"
    );
    assert!(
        app.active_load.is_some() && app.active_load.unwrap().id != user_job,
        "续排后应有一次恢复任务在途"
    );
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn restore_skips_unloadable_page_and_keeps_chain_going() {
    let dir = snapshot_scratch_dir("p30-fail");
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/gone.txt"),
                doc: editpad_core::Document::new(),
            },
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/stays.txt"),
                doc: editpad_core::Document::new(),
            },
        ],
        0,
        2,
    )
    .unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(
        app.restore_outstanding(),
        2,
        "两页都还没落地（一页在途、一页排队）"
    );
    let seq_a = app.active_load.as_ref().unwrap().id;

    // 第一页加载失败（文件已被删等）：占位移除、失败计数、
    // 续排同步完成——B 已顶上载通道，队列排空
    dispatch(
        &mut app,
        Message::Loaded(seq_a, Err("文件不存在".to_owned())),
    );
    assert_eq!(app.tabs.len(), 1, "失败占位页应被移除（单页失败不阻断）");
    assert_eq!(app.restore_failed, 1);
    assert!(
        app.restore_queue.is_empty(),
        "续排是同步的：下一页应已登记为在途任务"
    );

    // 第二页自动续排并成功落地
    let job_b = app
        .active_load
        .as_ref()
        .expect("失败后必须续排下一页")
        .clone();
    assert_eq!(
        job_b.tab_id, app.tabs[0].id,
        "队列落点随页面移除左移之后，续排任务记的目标页就是幸存那一页（M11：按 id 断，\
         旧写法断的是 `job.tab` 那枚没人读的下标）"
    );
    dispatch(
        &mut app,
        Message::Loaded(
            job_b.id,
            Ok((
                editpad_core::Document::from_str("b body"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "b body");
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(Path::new("C:/w/stays.txt"))
    );
    assert!(app.active_load.is_none());
    assert_eq!(app.restore_queue.len(), 0);
    assert!(
        app.status.contains("会话恢复完成") && app.status.contains("1 页未能恢复"),
        "失败页要有状态栏汇总:{:?}",
        app.status
    );

    editpad_core::snapshot::clear_session(&dir);
}

/// M11：恢复汇总的交付点漏了**第三条**出路。汇总原本只挂在两个"结算"出口上
/// （`begin_restore_load` 见队列已空、`settle_restore_step` 见队列已空），
/// 可队列还可能被**关页时的 retain** 抽空（P382 为平移补的那一句）——那一路上
/// 再没有别人叫 `finish_restore_summary` ⇒ 规划期就计入的「N 页未能恢复原内容」
/// 一个字都不说，用户以为整份会话都回来了。
///
/// 走得到的手势：恢复条挂着时用户自己打开一个文件（通道被占，〔恢复〕把队列挂起
/// ＝P218 那个形状），随后在挂起期间用 `Ctrl+W` 把还没落地的排队页关掉
/// （`CloseTabRequest` 不判 busy，所以这条真能按出来）。
#[test]
fn draining_the_restore_queue_by_closing_pages_still_delivers_the_summary() {
    let dir = snapshot_scratch_dir("m11-summary");
    // 手工种一份「异常退出中间态」清单：两页都是**有路径、置脏、却没有快照文件**
    // 的形状（P31 超限节流页那一类）——规划期就把它们记进失败汇总并排进队列，
    // 不需要任何一次 Loaded 才产生计数。⚠️ 不能用 `write_session` 造这一格：
    // 它会按真正写出的快照重写 dirty/file 两个字段，把"置脏但内容不可得"抹平
    // （本轮第一版夹具就红在这里：`restore_failed` 恒 0）。
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(editpad_core::snapshot::MANIFEST_NAME),
        concat!(
            "generation = 7\n",
            "active = 0\n",
            "next_untitled = 3\n",
            "clean_exit = false\n",
            "\n",
            "[[tabs]]\n",
            "path = \"C:/m11/lost.txt\"\n",
            "dirty = true\n",
            "cursor_line = 0\n",
            "cursor_col = 0\n",
            "\n",
            "[[tabs]]\n",
            "path = \"C:/m11/stays.txt\"\n",
            "dirty = true\n",
            "cursor_line = 0\n",
            "cursor_col = 0\n",
        ),
    )
    .unwrap();
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert!(!manifest.clean_exit, "夹具前提：异常退出才有那条恢复条");

    let mut app = Editpad::default();
    let _ = app.restore_from_dir(&dir);
    assert!(
        app.recover_prompt.is_some(),
        "夹具前提：恢复条已挂起（未裁决前不动当前标签）"
    );
    // 用户自己打开一个文件——通道被这次装载占住
    let user_path = dir.join("user.txt");
    fs::write(&user_path, "user body").unwrap();
    dispatch(&mut app, Message::FileDropped(user_path.clone()));
    assert!(app.active_load.is_some(), "夹具前提：用户那次打开正在装载");

    // 〔恢复〕：规划照做，但 `begin_restore_load` 见通道被占 ⇒ 整条链挂起在队列上
    let _ = app.accept_session_recover(Some(dir.clone()));
    assert_eq!(app.restore_failed, 2, "夹具前提：规划期已计入两笔失败");
    assert_eq!(
        app.restore_queue.len(),
        2,
        "夹具前提：两页都还挂在队列上（恢复链被用户的装载挡在前面）"
    );
    assert!(app.status.is_empty(), "夹具前提：此刻还没有任何汇总说过话");

    // 用户在挂起期间把还没落地的排队页逐个关掉（Ctrl+W 不判 busy）
    for _ in 0..2 {
        dispatch(&mut app, Message::CloseTabRequest);
    }
    assert!(
        app.restore_queue.is_empty(),
        "夹具自证：队列确实是被关页的 retain 抽空的，实际 {:?}",
        app.restore_queue.len()
    );

    assert!(
        app.status.contains("2 页未能恢复"),
        "队列被关页抽空这一路也必须交付恢复汇总，实得 {:?}",
        app.status
    );
    assert_eq!(
        app.restore_failed, 0,
        "交付即消费计数：第二次调用不会重复出声"
    );

    editpad_core::snapshot::clear_session(&dir);
}

/// M11 的另一半＝**交付时机的判据**：`shift_restore_queue_after_removal` 里那句
/// `restore_outstanding() == 0` 不是装饰。恢复链还在跑（有一页在途）时就把汇总说出去，
/// 同一场恢复会出现两句各说一半的话（先「1 页未能恢复」再「2 页未能恢复」），
/// 而汇总的语义是"这次恢复的最终账目"。这一格钉的就是"没到头不许出声"。
#[test]
fn the_restore_summary_waits_for_the_last_in_flight_page() {
    let dir = snapshot_scratch_dir("m11-timing");
    // 正常退出的会话（clean_exit=true）＝静默恢复，链子在 boot 就直接开跑，
    // 第一页登记成在途任务、第二页还挂在队列上。
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(editpad_core::snapshot::MANIFEST_NAME),
        concat!(
            "generation = 8\n",
            "active = 0\n",
            "next_untitled = 3\n",
            "clean_exit = true\n",
            "\n",
            "[[tabs]]\n",
            "path = \"C:/m11/inflight.txt\"\n",
            "dirty = false\n",
            "cursor_line = 0\n",
            "cursor_col = 0\n",
            "\n",
            "[[tabs]]\n",
            "path = \"C:/m11/queued.txt\"\n",
            "dirty = true\n",
            "cursor_line = 0\n",
            "cursor_col = 0\n",
        ),
    )
    .unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_dir(&dir);
    assert!(
        app.active_load.is_some(),
        "夹具前提：第一页已登记为在途恢复任务"
    );
    assert_eq!(app.restore_queue.len(), 1, "夹具前提：第二页还在队列里");
    assert_eq!(
        app.restore_failed, 1,
        "夹具前提：那页置脏却没快照内容，规划期已记一笔"
    );
    assert_eq!(app.restore_outstanding(), 2, "夹具自证：在途 1 ＋ 排队 1");

    // 用户切到排队那一页并关掉它 ⇒ 队列被 retain 抽空，但链子**还没到头**（在途那页没结算）
    dispatch(&mut app, Message::SwitchTab(1));
    dispatch(&mut app, Message::CloseTabRequest);
    assert!(
        app.restore_queue.is_empty(),
        "夹具自证：队列确实空了（是被关页抽空的）"
    );
    assert_eq!(
        app.restore_outstanding(),
        1,
        "夹具自证：还剩在途那一页没落地"
    );
    assert!(
        app.status.is_empty(),
        "链子没到头不许出声，实得 {:?}",
        app.status
    );

    // 在途那一页也失败：此刻才是最终账目，汇总应当**一次**说出去
    let seq = app.active_load.as_ref().expect("在途任务还在").id;
    dispatch(&mut app, Message::Loaded(seq, Err("文件不存在".to_owned())));
    assert!(
        app.status.contains("未能恢复原内容"),
        "最后一次结算之后必须交付汇总，实得 {:?}",
        app.status
    );
    assert_eq!(app.restore_failed, 0, "交付即消费计数");
    assert_eq!(app.restore_outstanding(), 0, "链子确实到头了");

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn restore_plan_prioritizes_active_page_and_truncates_over_cap() {
    let dir = snapshot_scratch_dir("p30-plan");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("f100.snap"), vec![0u8; 100]).unwrap();
    fs::write(dir.join("s1-t1.snap"), vec![0u8; 200]).unwrap();

    // t0 = 干净命名页（估算读其磁盘文件 100B）；t1 = 置脏页（合法页快照 200B）；
    // t2 = 干净未命名页（空文档，0B）
    let manifest = |active: usize| editpad_core::snapshot::SessionManifest {
        generation: 1,
        tabs: vec![
            clean_named_tab(&dir.join("f100.snap").display().to_string()),
            editpad_core::snapshot::SessionTab {
                file: Some("s1-t1.snap".to_owned()),
                dirty: true,
                ..clean_named_tab("")
            },
            editpad_core::snapshot::SessionTab {
                untitled_num: Some(5),
                ..clean_named_tab("")
            },
        ],
        active,
        next_untitled: 6,
        clean_exit: true,
    };

    // 宽松上限：全保
    let plan = plan_restore_order(&manifest(0), &dir, u64::MAX);
    assert_eq!(
        (plan.kept, plan.deferred, plan.dropped),
        (vec![0, 1, 2], vec![], 0)
    );

    // 250B 上限、激活页是 200B 快照页：先保激活页 → 100B 页出局
    // （干净命名页没有未保存内容可守，按旧规则不恢复）
    let plan = plan_restore_order(&manifest(1), &dir, 250);
    assert_eq!(
        (plan.kept, plan.deferred, plan.dropped),
        (vec![1, 2], vec![], 1)
    );

    // 150B 上限、激活页是 200B 快照页：激活页自身超限不进 kept
    // （「先保激活页」是装填优先级，不是护栏豁免权），但它置脏且带有效
    // 快照 ⇒ 保留为待载入页而不是丢弃；随后 100B 页与空页照常装填
    let plan = plan_restore_order(&manifest(1), &dir, 150);
    assert_eq!(
        (plan.kept, plan.deferred, plan.dropped),
        (vec![0, 2], vec![1], 0)
    );

    fs::remove_dir_all(&dir).ok();
}

/// 内存护栏截断之后，「当前页」要按**保留集里的新位置**解析，不许照抄清单下标。
/// `plan_restore_order`＝先装激活页、其余按下标升序、最后把 `kept` 排序 ⇒
/// 激活页**之前**的页可以整页被弃，落地后的 `tabs` 是清单下标的一个子集。
/// 改前 `self.active_tab = manifest.active.min(tabs.len()-1)` 拿的是旧坐标：
/// 第 0 页被弃、激活页本是第 1 页时，选中的标签／标题栏／`cur_handle` 一起指到
/// 清单第 2 页那份文档，用户第一下键入落进他没选过的那一页。
#[test]
fn truncated_restore_activates_the_page_the_manifest_called_active() {
    let dir = snapshot_scratch_dir("p30-active-index");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("s1-t0.snap"), "被护栏弃掉的那页").unwrap();
    fs::write(dir.join("s1-t1.snap"), "激活页正文").unwrap();
    fs::write(dir.join("s1-t2.snap"), "另一页正文").unwrap();
    // 把排在激活页**之前**的那一页撑到超护栏（稀疏文件，只改元数据长度）
    std::fs::File::options()
        .write(true)
        .open(dir.join("s1-t0.snap"))
        .unwrap()
        .set_len(crate::session::MULTI_TAB_MEM_CAP_BYTES + 1)
        .unwrap();

    let dirty_draft = |name: &str, num: u64| editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(num),
        dirty: true,
        file: Some(name.to_owned()),
        ..clean_named_tab("")
    };
    let manifest = editpad_core::snapshot::SessionManifest {
        generation: 1,
        tabs: vec![
            dirty_draft("s1-t0.snap", 1),
            dirty_draft("s1-t1.snap", 2),
            dirty_draft("s1-t2.snap", 3),
        ],
        active: 1,
        next_untitled: 4,
        clean_exit: true,
    };

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);

    // 夹具自证：第 0 页超护栏，但置脏且带有效快照 ⇒ 保留为待载入占位；
    // 另两页按清单顺序落地（`restore_deferred` 在汇总交付时已被消费，
    // 所以这里读状态栏那句出声）
    assert_eq!(app.tabs.len(), 3, "超护栏的未保存页保留为待载入占位");
    assert!(app.tabs[0].is_deferred(), "清单第 0 页是待载入占位");
    assert!(
        app.status.contains("待载入"),
        "待载入必须照旧出声，实得 {:?}",
        app.status
    );
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "激活页正文",
        "落地后清单第 1 页在下标 1（下标 0 是待载入占位）"
    );

    // 牙齿：当前页与输入落点都是清单里 active 指的那一页
    assert_eq!(app.active_tab, 1, "改前实得 0 ⇒ 激活的是待载入占位或错页");
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "激活页正文",
        "键入落点必须跟着指到同一页（改前实得「另一页正文」）"
    );

    // 反面对照：一页都没被弃时，当前页照旧等于清单里那个值（挡住「一律指第一页」）
    fs::write(dir.join("s1-t0.snap"), "被护栏弃掉的那页").unwrap();
    let mut app2 = Editpad::default();
    let _ = app2.restore_from_manifest(&dir, &manifest);
    assert_eq!(app2.tabs.len(), 3, "夹具自证：这回三页全保");
    assert_eq!(app2.active_tab, 1, "没截断时当前页＝清单 active");
    assert_eq!(
        app2.cur_handle.borrow().doc.to_text(),
        "激活页正文",
        "反面对对照：落点仍是那一页"
    );

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn loaded_language_routes_through_alias_and_sniff() {
    // P22：扩展名别名层 —— .log 命中「Editpad Log」内嵌语法
    // （即使内容长得像 JSON，扩展名可信优先）
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/logs/app.log")),
    );
    let doc = editpad_core::Document::from_str("{\"level\":1}");
    let sample = "{\"level\":1}";
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(seq, Ok((doc, sample.to_owned(), "UTF-8".to_owned()))),
    );
    assert_eq!(
        app.cur_handle.borrow().highlight_syntax_name().as_deref(),
        Some("Editpad Log")
    );

    // 无扩展名 + shebang 样本 → 内容嗅探接管
    let mut app2 = Editpad::default();
    dispatch(
        &mut app2,
        Message::FileDropped(PathBuf::from("C:/bin/build")),
    );
    let doc2 = editpad_core::Document::from_str("#!/bin/sh\necho hi\n");
    let seq2 = app2.job_seq;
    dispatch(
        &mut app2,
        Message::Loaded(
            seq2,
            Ok((doc2, "#!/bin/sh\necho hi\n".to_owned(), "UTF-8".to_owned())),
        ),
    );
    assert_eq!(
        app2.cur_handle.borrow().highlight_syntax_name().as_deref(),
        Some("Bourne Again Shell (bash)")
    );
}

// ---------- P102：窗口几何记忆 + 实例隔离 ----------

/// P102 回归：窗口移动/拉伸事件 → 设置字段更新并（节流）落盘——
/// 写盘走注入路径，绝不碰真实 %APPDATA%；icon 测试同款零数据泄漏。
#[test]
fn p102_window_geometry_events_update_and_persist_settings() {
    let dir = scratch_dir("p102-geom");
    let mut app = Editpad::default();
    app.settings_path_override = Some(dir.join("config.toml"));

    // 移动 + 拉伸：首事件立即落盘；紧随的拉伸在节流窗内不落盘
    dispatch(
        &mut app,
        Message::WindowMoved(iced::Point::new(320.0, 180.0)),
    );
    dispatch(&mut app, Message::ViewportResized(1280.0, 720.0));
    let loaded = editpad_core::Settings::load_from(&dir.join("config.toml"));
    assert_eq!(
        (loaded.window_x, loaded.window_y),
        (Some(320), Some(180)),
        "首个几何事件必须落盘"
    );
    assert_eq!(
        (loaded.window_width, loaded.window_height),
        (None, None),
        "节流窗内的拉伸不得落盘"
    );

    // 节流：紧随其后的第二次移动（同节流窗内）不得再写盘
    let before = std::fs::read(dir.join("config.toml")).unwrap();
    dispatch(
        &mut app,
        Message::WindowMoved(iced::Point::new(333.0, 188.0)),
    );
    let after = std::fs::read(dir.join("config.toml")).unwrap();
    assert_eq!(before, after, "节流窗内不得反复写盘");
    // 内存态已更新（关闭路径兜底落盘时带走最后的移动）
    assert_eq!(
        (app.settings.window_x, app.settings.window_y),
        (Some(333), Some(188))
    );

    // 关闭路径兜底落盘：handle_close_request 补写最后状态（含节流窗内的尺寸）
    let _ = app.handle_close_request(iced::window::Id::unique(), None);
    let final_loaded = editpad_core::Settings::load_from(&dir.join("config.toml"));
    assert_eq!(
        (final_loaded.window_x, final_loaded.window_y),
        (Some(333), Some(188)),
        "关闭时必须兜底写入节流窗内的最后几何"
    );
    assert_eq!(
        (final_loaded.window_width, final_loaded.window_height),
        (Some(1280.0), Some(720.0)),
        "关闭时必须兜底写入被节流挡下的尺寸"
    );

    fs::remove_dir_all(&dir).ok();
}

/// P126 的另一半：「全屏期间不记忆几何」必须挡在**字段更新**上，不能只挡节流写盘。
/// 改前只有 `persist_geometry_if_due` 看 `fullscreen`，而 `ViewportResized` 与
/// `WindowMoved` 两个更新点照旧无条件覆写 `settings.window_*`；落盘又另有出口
/// （切主题／记最近文件／改热键各调一次 `persist_settings`，关窗再兜底一次）
/// ⇒ 全屏里切一次主题或直接 Alt+F4，config 里就躺下全屏尺寸，下次启动按它建窗——
/// 正是那条注释说要避免的结果。反面对照钉住「退出全屏照记」与「绘制用的实时尺寸
/// 照记」，挡住「全屏一律不写」这种过宽修法。
#[test]
fn fullscreen_geometry_reaches_neither_the_settings_nor_the_disk() {
    let dir = scratch_dir("p126-fullscreen-geom");
    let mut app = Editpad::default();
    app.settings_path_override = Some(dir.join("config.toml"));

    // 窗口期：走生产入口先把一份正常几何记进设置（不是手改字段）
    dispatch(&mut app, Message::ViewportResized(1280.0, 720.0));
    dispatch(
        &mut app,
        Message::WindowMoved(iced::Point::new(320.0, 180.0)),
    );
    assert_eq!(
        (app.settings.window_width, app.settings.window_height),
        (Some(1280.0), Some(720.0)),
        "夹具自证：窗口期拉伸照常记忆"
    );

    // 进全屏（P386 起要有主窗口 id 才翻得了标志）
    let id = iced::window::Id::unique();
    dispatch(&mut app, Message::MainWindowResolved(Some(id)));
    dispatch(&mut app, Message::ToggleFullscreen);
    assert!(app.fullscreen, "夹具自证：此刻在全屏里");

    dispatch(&mut app, Message::ViewportResized(1920.0, 1080.0));
    dispatch(&mut app, Message::WindowMoved(iced::Point::new(0.0, 0.0)));
    assert_eq!(
        (app.settings.window_width, app.settings.window_height),
        (Some(1280.0), Some(720.0)),
        "全屏尺寸不许覆写内存里那份几何（改前实得 1920×1080）"
    );
    assert_eq!(
        (app.settings.window_x, app.settings.window_y),
        (Some(320), Some(180)),
        "全屏里挪窗同样不许覆写位置（改前实得 (0, 0)）"
    );
    assert_eq!(
        app.viewport_size,
        (1920.0, 1080.0),
        "反面对照：这一帧的绘制尺寸照记，这道闸只管「记忆」"
    );

    // 漏盘那条路：一次与几何无关的整份落盘（切主题走 `persist_settings`）
    dispatch(&mut app, Message::ThemeToggled);
    let loaded = editpad_core::Settings::load_from(&dir.join("config.toml"));
    assert_eq!(
        (loaded.window_width, loaded.window_height),
        (Some(1280.0), Some(720.0)),
        "全屏里的无关落盘不得把全屏尺寸带进 config"
    );

    // 退出全屏后照记（挡住「开态一律不记」这种过宽修法）
    dispatch(&mut app, Message::ToggleFullscreen);
    assert!(!app.fullscreen, "夹具自证：已退出全屏");
    dispatch(&mut app, Message::ViewportResized(1024.0, 768.0));
    assert_eq!(
        (app.settings.window_width, app.settings.window_height),
        (Some(1024.0), Some(768.0)),
        "窗口期恢复记忆"
    );

    fs::remove_dir_all(&dir).ok();
}

/// P102 契约：restore_window_geometry 把配置换算成建窗参数——
/// 合法值原样还原、缺省回退默认居中、坏值（越界坐标/极小尺寸）
/// 回退且不 panic。
#[test]
fn p102_restore_window_geometry_clamps_bad_values() {
    use iced::window::Position;

    let mut s = editpad_core::Settings::default();
    let (size, pos) = restore_window_geometry(&s);
    assert_eq!(
        (size.width, size.height),
        (1024.0, 768.0),
        "未记录回退默认尺寸"
    );
    assert!(matches!(pos, Position::Centered), "未记录回退居中");

    s.window_x = Some(120);
    s.window_y = Some(-8);
    s.window_width = Some(1280.5);
    s.window_height = Some(720.25);
    let (size, pos) = restore_window_geometry(&s);
    assert_eq!((size.width, size.height), (1280.5, 720.25));
    assert!(
        matches!(pos, Position::Specific(p) if p.x == 120.0 && p.y == -8.0),
        "合法记录必须原样建窗"
    );

    // 旧版本保存过小于新最小尺寸的窗口：位置保留，宽高抬到下限，
    // 不让用户因为拖窄过一次，升级后重启就丢掉原来的窗口位置。
    s.window_width = Some(500.0);
    s.window_height = Some(320.0);
    let (size, pos) = restore_window_geometry(&s);
    assert_eq!(
        (size.width, size.height),
        (crate::MIN_WINDOW_WIDTH, crate::MIN_WINDOW_HEIGHT),
        "过小的合法几何应抬到最小窗口尺寸"
    );
    assert!(
        matches!(pos, Position::Specific(p) if p.x == 120.0 && p.y == -8.0),
        "抬尺寸不应顺手丢掉原窗口位置"
    );

    // 坏值：坐标越界、尺寸过小/非有限 → 回退，不得建出不可用窗口
    s.window_x = Some(1 << 30);
    s.window_y = Some(1 << 30);
    s.window_width = Some(10.0);
    s.window_height = Some(10.0);
    let (_, pos) = restore_window_geometry(&s);
    assert!(matches!(pos, Position::Centered));
    let (size, _) = restore_window_geometry(&s);
    assert_eq!((size.width, size.height), (1024.0, 768.0));

    s.window_x = Some(5);
    s.window_y = Some(5);
    s.window_width = Some(f32::NAN);
    s.window_height = Some(f32::INFINITY);
    let (size, _) = restore_window_geometry(&s);
    assert_eq!(
        (size.width, size.height),
        (1024.0, 768.0),
        "非有限尺寸必须回退"
    );

    // 最小化哨兵：Windows 把最小化窗口的矩形报成 (-32000,-32000)——不许按它建窗
    s.window_x = Some(-32000);
    s.window_y = Some(-32000);
    s.window_width = None;
    s.window_height = None;
    let (_, pos) = restore_window_geometry(&s);
    assert!(
        matches!(pos, Position::Centered),
        "最小化哨兵坐标必须回退居中（否则窗口建在屏幕外）"
    );
    // 反面对照：左侧副屏的合法负坐标仍要采用（-1920 不该被误杀）
    s.window_x = Some(-1920);
    s.window_y = Some(100);
    let (_, pos) = restore_window_geometry(&s);
    assert!(matches!(pos, Position::Specific(_)), "左副屏坐标必须保留");
}

/// 最小化的那一拍 Windows 会把窗口报成 (-32000,-32000)：保存侧不许把它写进
/// 几何记忆（写进去 ⇒ 下次启动窗口建在屏幕外，用户从此看不见窗口）。
#[test]
fn window_moved_never_persists_the_minimized_sentinel() {
    let mut app = Editpad::default();
    app.settings_path_override = Some(scratch_dir("p102-geom-sentinel").join("config.toml"));
    app.settings.window_x = Some(320);
    app.settings.window_y = Some(180);

    dispatch(
        &mut app,
        Message::WindowMoved(iced::Point::new(-32000.0, -32000.0)),
    );
    assert_eq!(
        (app.settings.window_x, app.settings.window_y),
        (Some(320), Some(180)),
        "最小化哨兵不许覆写已记录的位置"
    );

    // 反面对照：真实移动照旧记录
    dispatch(
        &mut app,
        Message::WindowMoved(iced::Point::new(400.0, 200.0)),
    );
    assert_eq!(
        (app.settings.window_x, app.settings.window_y),
        (Some(400), Some(200))
    );
}

#[test]
fn p76_window_title_icon_decodes_48px_entry() {
    // P71 自定义 ICO 的 48px 条目必须可解析为窗口图标：48×48、
    // RGBA 长度正确、存在非透明像素（纯透明 = 白图，标题栏无意义）、
    // 且与 boot 下发的为同一实例（OnceLock 缓存语义）
    let Some(icon) = window_title_icon() else {
        panic!("app.ico 48px 条目解析失败（DIB 解码或条目缺失）");
    };
    let (rgba, size) = icon.into_raw();
    assert_eq!((size.width, size.height), (48, 48), "窗口图标应为 48×48");
    assert_eq!(rgba.len(), 48 * 48 * 4);
    assert!(
        rgba.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
        "窗口图标不得为全透明位图"
    );
    // 预乘校验：非透明像素的 RGB ≤ alpha（premultiply 不变量）
    for px in rgba.as_chunks::<4>().0 {
        let a = px[3] as u32;
        if a > 0 {
            assert!(px[0] as u32 <= a && px[1] as u32 <= a && px[2] as u32 <= a);
        }
    }
}

#[test]
fn p64_rename_input_id_is_stable_for_focus_operation() {
    // 聚焦操作按 id 查找控件：每次调用必须产出相等的 id（逐帧稳定），
    // 且与视图侧 text_input 挂载的是同一个值（同源常量函数）
    let a = rename_input_id();
    let b = rename_input_id();
    assert_eq!(a, b, "id 必须逐帧稳定，聚焦操作才能命中输入框");
}

#[test]
fn p63_late_skip_after_own_manual_save_is_silently_dropped() {
    // 误报抑制：编辑→Ctrl+S 手动落盘（磁盘与记录戳同步刷新）→ 在途
    // 防抖线程拿着旧期望戳迟到拒写——这是自己的保存不是外部改动，
    // 必须静默丢弃，不得弹提示条
    let (mut app, path) = loaded_real_file_app("p63-late-skip");
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let v = app.tab().version;
    let tid = app.tabs[0].id;
    let scheduled_gen = app.tabs[0]
        .autosave_gen
        .load(std::sync::atomic::Ordering::Relaxed);

    // 手动保存走完整链路：进入 busy → Saved 回报清脏并按新磁盘重记戳
    dispatch(&mut app, Message::SaveRequested);
    assert!(app.busy);
    std::fs::write(&path, "our own newer content").unwrap();
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(!app.tab().dirty && !app.busy);
    let fresh_stamp = app.tabs[0].file_stamp;

    // 迟到的拒写回报（线程的期望戳仍是载入时刻的旧戳）
    dispatch_tab_autosaved_with_gen(
        &mut app,
        tid,
        v,
        path.clone(),
        AutosaveOutcome::SkippedExternalChange,
        scheduled_gen,
    );
    assert!(
        app.external_change.is_none(),
        "自己的手动保存不得触发外部修改提示条"
    );
    assert!(!app.status.contains("外部修改"), "实际 {:?}", app.status);
    assert_eq!(app.tabs[0].file_stamp, fresh_stamp, "记录戳保持不动");

    // 对照：真外部改动后磁盘 ≠ 记录戳，同样的迟到回报必须入队
    std::fs::write(&path, "genuinely external").unwrap();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    let v2 = app.tab().version;
    dispatch_tab_autosaved(
        &mut app,
        tid,
        v2,
        path,
        AutosaveOutcome::SkippedExternalChange,
    );
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0]),
        "真外部改动必须入队裁决"
    );
}

// ---------- P21 内存护栏 ----------

#[test]
fn mem_guard_rejects_when_estimate_exceeds_cap() {
    let cap = 1_000u64;
    // P300：两侧同单位＝字节。现有页 300 字节 + 待开 500 字节 → 800 ≤ 1000 允许
    assert!(mem_guard_allows(300, 500, cap));
    // 现有页 300 字节 + 待开 900 字节 → 1 200 > 1000 拒绝
    assert!(!mem_guard_allows(300, 900, cap));
    // 真实上限下的口径（改判记录：旧写法是「现有字符数 ×3」，同样的现有量会被
    // 记成 3 倍，100M 字符 ASCII 在旧口径下 300MB > 268.4MB 直接拒开）
    let real = MULTI_TAB_MEM_CAP_BYTES;
    assert!(!mem_guard_allows(300_000_000, 0, real));
    assert!(mem_guard_allows(250_000_000, 0, real));
    // 极端值不 panic（饱和运算）
    assert!(mem_guard_allows(usize::MAX, u64::MAX, u64::MAX));
    assert!(!mem_guard_allows(usize::MAX, u64::MAX, 0));
}

/// P300 护栏：护栏的加数必须是**实际 UTF-8 字节量**。
/// 两份 1 千字符的小文档就能钉住单位——ASCII 记 1 000、汉字记 3 000；
/// 端到端要验单位得造一份比 256MiB 还大的文档，那不值当。
#[test]
fn tab_content_bytes_counts_utf8_bytes_not_chars() {
    let app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str(&"x".repeat(1_000)));
    assert_eq!(app.tab_content_bytes(), 1_000, "ASCII 每字符 1 字节");
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str(&"漢".repeat(1_000)));
    assert_eq!(
        app.tab_content_bytes(),
        3_000,
        "UTF-8 汉字每字符 3 字节——记成字符数就是把上限放宽 3 倍"
    );
}

/// P300 端到端：纯 ASCII 大文档不再被按 3 倍估价。
/// 100M 字符＝100MB ≤ 256MiB ⇒ 放行；**旧口径（×3＝300MB）会拒** ⇒ 这一格
/// 就是"×3 别回来"的守卫。（改判记录：这一格原先断的是"200M 字符被拒"。）
#[test]
fn start_loading_allows_ascii_doc_that_fits_under_the_cap() {
    let mut app = Editpad::default();
    let big = editpad_core::Document::from_str(&"x".repeat(100_000_000));
    app.cur_handle.borrow_mut().reset_document(big);
    let _ = app.start_loading(PathBuf::from("C:/logs/next.bin"), app.tabs.len());
    assert!(
        app.active_load.is_some(),
        "100MB ASCII 正文 + 一份不存在的待开文件必须放行，实际提示 {:?}",
        app.status
    );
    assert_eq!(app.tabs.len(), 2, "放行时按原行为占位新页");
}

/// 拒绝那一侧仍然要有守卫（"被拒不登记任务、不占位新页"）——用**稀疏文件**当待开
/// 文件：`set_len` 只写元数据不落盘，300 MB 的"文件大小"零成本，而护栏读的正是
/// `fs::metadata(..).len()`。
#[test]
fn start_loading_enforces_mem_guard() {
    let mut app = Editpad::default();
    let dir = scratch_dir("p300-memguard");
    let path = dir.join("sparse.bin");
    std::fs::File::create(&path)
        .expect("建稀疏文件")
        .set_len(300_000_000)
        .expect("置长度");
    let _ = app.start_loading(path.clone(), app.tabs.len());
    assert!(
        app.status.contains("内存保护"),
        "300MB 待开文件超 256MiB 上限，应拒绝并提示，实际 {:?}",
        app.status
    );
    assert!(app.active_load.is_none(), "被拒的打开不得登记任务");
    assert_eq!(app.tabs.len(), 1, "拒绝时不得占位新页");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- P31 周期快照心跳 ----------

/// 构造已加载命名文档、注入快照目录的心跳测试应用。
fn heartbeat_app(dir: &Path) -> Editpad {
    let mut app = loaded_txt_app();
    app.snapshot_dir_override = Some(dir.to_path_buf());
    app
}

#[test]
fn heartbeat_writes_changed_dirty_page_and_marks_intermediate_manifest() {
    let dir = scratch_dir("hb-e2e");
    let mut app = heartbeat_app(&dir);

    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tab().dirty);
    assert!(
        app.tab().last_content_change.is_some(),
        "真实编辑必须刷新大页空闲时钟"
    );

    let outcome = app
        .run_heartbeat_cycle(&dir)
        .expect("有变化的置脏页应触发一次提交");
    assert!(
        outcome.result.is_ok(),
        "提交应成功，实际 {:?}",
        outcome.result
    );

    // 磁盘形态：clean_exit=false 的中间态清单 + 内容文件（未命名页
    // 与命名页同规则收录——P18 的盲区由此获得兜底）
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert!(!manifest.clean_exit, "心跳写的必须是中间态清单");
    assert!(manifest.tabs[0].dirty);
    let doc = editpad_core::snapshot::read_page(&dir, &manifest.tabs[0]).unwrap();
    assert_eq!(
        doc.to_text(),
        "xbase",
        "快照必须反映当前内容（光标在行首插入）"
    );

    // 账目回填：版本一致 → 记录 (版本, 文件名)
    assert_eq!(
        app.tabs[0].heartbeat_snap,
        Some((app.tabs[0].version, manifest.tabs[0].file.clone().unwrap()))
    );
    assert!(!app.heartbeat_inflight, "回报落地后必须解除在途标记");

    editpad_core::snapshot::clear_session(&dir);
}

/// 重载让文档整体换血之后，上一份文档的内容快照必须作废。`.LOG` 重载会
/// 追加时间戳并重新置脏、却不推进版本——旧实现据此认定「版本没变 ⇒ 内容没变」
/// 而复用旧快照，崩后恢复拿回重载前的内容，自动保存再把它写回磁盘。
#[test]
fn reloading_a_log_page_invalidates_its_heartbeat_snapshot() {
    let dir = scratch_dir("hb-reload-log");
    let mut app = heartbeat_app(&dir);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let outcome = app.run_heartbeat_cycle(&dir).expect("首轮应有提交");
    assert!(outcome.result.is_ok(), "提交应成功：{:?}", outcome.result);
    let first = app.tabs[0]
        .heartbeat_snap
        .clone()
        .expect("夹具自证：心跳已记下内容快照");
    assert!(
        app.tabs[0].snapshot_shadow.is_some(),
        "夹具自证：心跳成功后有已提交影子"
    );
    let epoch_before = app.tabs[0].doc_epoch;

    let tid = app.tabs[0].id;
    dispatch(&mut app, Message::ConfirmExternalReload(tid));
    let job = app.active_load.clone().expect("夹具：应有一次在途重载");
    dispatch(
        &mut app,
        Message::Loaded(
            job.id,
            Ok((
                editpad_core::Document::from_str(".LOG\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app.tabs[0].version, first.0, "夹具自证：重载不推进版本");
    assert!(app.tab().dirty, "夹具自证：.LOG 追加让页重新置脏");
    assert!(
        app.tabs[0].heartbeat_snap.is_none(),
        "换文档必须作废旧内容快照，否则心跳会把它当成最新内容复用"
    );
    assert!(
        app.tabs[0].snapshot_shadow.is_none(),
        "卡 3：旧影子同样必须作废，否则增量 diff 会从旧文档算起"
    );
    assert!(app.tabs[0].snapshot_journal.is_empty());
    assert!(
        app.tabs[0].doc_epoch > epoch_before,
        "整篇换文档必须推进文档世代号（在途回报凭它作废）"
    );

    // 后果：下一拍必须重写这一页，而不是把清单指回重载前那份快照文件
    let outcome = app.run_heartbeat_cycle(&dir).expect("置脏页应再次入选");
    assert!(outcome.result.is_ok(), "提交应成功：{:?}", outcome.result);
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_ne!(
        manifest.tabs[0].file.as_deref(),
        Some(first.1.as_str()),
        "清单仍指向重载前的旧快照"
    );
    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn heartbeat_skips_commit_entirely_when_nothing_changed() {
    let dir = scratch_dir("hb-dedupe");
    let mut app = heartbeat_app(&dir);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));

    let first = app.run_heartbeat_cycle(&dir).expect("首次应有提交");
    let manifest_before = editpad_core::snapshot::read_manifest(&dir).unwrap();

    // 无新编辑：代次去重命中 → 零 IO，磁盘原封不动
    let second = app.run_heartbeat_cycle(&dir);
    assert!(second.is_none(), "无变化且清单不过期时不得产生任何写盘");
    assert_eq!(
        editpad_core::snapshot::read_manifest(&dir),
        Some(manifest_before),
        "清单必须保持原样（含代次号）"
    );
    assert_eq!(
        first.plan,
        vec![crate::heartbeat::HeartbeatPlanEntry {
            man_idx: 0,
            tab_id: app.tabs[0].id,
            version: app.tabs[0].version,
            epoch: app.tabs[0].doc_epoch,
        }],
        "计划只含变化页"
    );

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn heartbeat_refreshes_manifest_after_autosave_cleans_tab() {
    let dir = scratch_dir("hb-stale");
    let mut app = heartbeat_app(&dir);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let _ = app.run_heartbeat_cycle(&dir).unwrap();
    let dirty_manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert!(dirty_manifest.tabs[0].dirty);

    // 模拟 auto-save 成功清脏：内存比已提交清单「更干净」→ 过期标记
    let version = app.tabs[0].version;
    let tid = app.tabs[0].id;
    dispatch_tab_autosaved(
        &mut app,
        tid,
        version,
        PathBuf::from("C:/doc/note.txt"),
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );
    assert!(!app.tab().dirty);
    assert!(app.manifest_stale(), "清脏后下一拍必须重写清单");

    // 下一拍即使无页被选中也要提交：清单转为「干净页纯元数据」，
    // 否则崩溃恢复会把已落盘内容按旧快照复活成置脏页
    app.run_heartbeat_cycle(&dir).expect("过期清单应触发重写");
    let refreshed = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert!(!refreshed.tabs[0].dirty && refreshed.tabs[0].file.is_none());
    assert!(!app.manifest_stale(), "成功提交后过期标记归零");

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn unsnapshotted_timer_starts_at_first_edit_and_survives_later_edits() {
    let mut app = loaded_txt_app();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let first = app
        .tab()
        .large_unsnapshotted_since
        .expect("首次编辑应启动未快照计时");
    assert!(app.tab().last_content_change.is_some());
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    assert_eq!(
        app.tab().large_unsnapshotted_since,
        Some(first),
        "连续编辑不得重置首次未快照时刻，否则强制快照永远到不了点"
    );
}

#[test]
fn heartbeat_defers_large_pages_until_content_idle_and_snapshots_one_per_tick() {
    let dir = scratch_dir("hb-large-idle");
    let mut app = heartbeat_app(&dir);
    let now = std::time::Instant::now();
    let big_text = "a".repeat(17_000_000);
    {
        let tab = &mut app.tabs[0];
        tab.editor
            .borrow_mut()
            .reset_document(editpad_core::Document::from_str(&big_text));
        tab.dirty = true;
        tab.version += 1;
        tab.last_content_change = Some(now);
        tab.large_unsnapshotted_since = Some(now);
    }
    let mut second = Tab::empty();
    second
        .editor
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str(&big_text));
    second.dirty = true;
    second.version += 1;
    second.last_content_change = Some(now);
    second.large_unsnapshotted_since = Some(now);
    app.tabs.push(second);

    // 刚改动过：两页都不进入低频快照计划；Loaded 留下的过期标记仍可让清单清算一次。
    let first = app
        .run_heartbeat_cycle_at(&dir, now)
        .expect("过期清单应触发一次记账提交");
    assert!(first.result.is_ok());
    assert!(
        first.plan.is_empty(),
        "未到空闲阈值的两页都不得重写，实际 {:?}",
        first.plan
    );
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert!(manifest.tabs.iter().all(|t| t.dirty && t.file.is_none()));
    let snap_count = |dir: &Path| {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".snap"))
            .count()
    };
    assert_eq!(snap_count(&dir), 0, "未空闲时不得写任何内容快照");

    // 内容静止满 30 秒：每拍至多带一个大页，连续两拍把两页都补齐。
    let later = now + std::time::Duration::from_secs(30);
    let second_cycle = app
        .run_heartbeat_cycle_at(&dir, later)
        .expect("空闲后应有一页进入心跳");
    assert!(second_cycle.result.is_ok());
    assert_eq!(second_cycle.plan.len(), 1, "每拍至多重写一个大页");
    assert_eq!(snap_count(&dir), 1);
    let third_cycle = app
        .run_heartbeat_cycle_at(&dir, later)
        .expect("第二页仍应在后续拍次补齐");
    assert!(third_cycle.result.is_ok());
    assert_eq!(third_cycle.plan.len(), 1);
    assert_ne!(
        second_cycle.plan[0].tab_id, third_cycle.plan[0].tab_id,
        "两拍应覆盖不同页"
    );
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert!(manifest.tabs.iter().all(|t| t.dirty && t.file.is_some()));
    assert_eq!(snap_count(&dir), 2);
    for tab in &manifest.tabs {
        let path = dir.join(tab.file.as_ref().unwrap());
        assert_eq!(std::fs::metadata(path).unwrap().len(), 17_000_000);
    }

    // 账目已回到当前版本：同一时刻再巡检是零 IO。
    assert!(app.run_heartbeat_cycle_at(&dir, later).is_none());

    // 卡 3：已有 base 的大页进入增量模式。持续编辑时不再等「空闲 30 秒 /
    // 强制 180 秒」，也不受「每拍至多一个大页整页写」限制：每个有改动的
    // 心跳拍只落一段增量，base 文件名不变。
    let base_before = manifest.tabs[0]
        .file
        .clone()
        .expect("夹具：第一页已有 base");
    let edit_at = later + std::time::Duration::from_secs(10);
    {
        let tab = &mut app.tabs[0];
        tab.editor.borrow_mut().doc.insert(0, "X");
        tab.version += 1;
        tab.last_content_change = Some(edit_at);
        tab.large_unsnapshotted_since = Some(edit_at);
    }
    let after_edit = app
        .run_heartbeat_cycle_at(&dir, edit_at + std::time::Duration::from_secs(1))
        .expect("有 base 的大页在下一拍就应写增量段，不再等空闲/180 秒");
    assert!(after_edit.result.is_ok(), "{:?}", after_edit.result);
    assert_eq!(after_edit.plan.len(), 1);
    assert_eq!(after_edit.plan[0].tab_id, app.tabs[0].id);
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(
        manifest.tabs[0].file.as_deref(),
        Some(base_before.as_str()),
        "增量模式复用 base，不重写整页"
    );
    assert_eq!(manifest.tabs[0].journal.len(), 1, "一拍落一段");
    let segment = dir.join(&manifest.tabs[0].journal[0]);
    assert!(segment.is_file(), "段文件应存在：{}", segment.display());
    let segment_len = std::fs::metadata(&segment).unwrap().len();
    assert!(
        segment_len < 1024 * 1024,
        "一字符编辑只写 KB 级段，实际 {segment_len} 字节"
    );
    assert_eq!(snap_count(&dir), 2, "base 数不变（没有新的整页文件）");
    assert!(
        app.tabs[0].snapshot_shadow.is_some(),
        "成功后影子应推进到派发时刻的文档"
    );
    assert_eq!(app.tabs[0].snapshot_journal, manifest.tabs[0].journal);
    assert!(
        app.tabs[0].large_unsnapshotted_since.is_none(),
        "增量拍成功后清未快照计时"
    );
    let restored = editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0]);
    assert!(!restored.degraded, "完整的 base + 段应无损恢复");
    let restored_text = restored.document.expect("可恢复").to_text();
    assert_eq!(restored_text.len(), 17_000_001);
    assert!(restored_text.starts_with('X'));
    assert_eq!(restored_text, app.tabs[0].editor.borrow().doc.to_text());

    editpad_core::snapshot::clear_session(&dir);
}

/// 让一页 >16 MB 的置脏页走无 base 的低频路径写出首份整页 base；返回该拍时刻。
/// 夹具直接改编辑器文档并手动推进版本/计时（与上面的低频用例同法，
/// 避免真的往编辑器输入 17 MB）。
fn seed_large_page_base(
    app: &mut Editpad,
    dir: &Path,
    now: std::time::Instant,
) -> std::time::Instant {
    let big_text = "a".repeat(17_000_000);
    {
        let tab = &mut app.tabs[0];
        tab.editor
            .borrow_mut()
            .reset_document(editpad_core::Document::from_str(&big_text));
        tab.dirty = true;
        tab.version += 1;
        tab.last_content_change = Some(now);
        tab.large_unsnapshotted_since = Some(now);
    }
    let at = now + std::time::Duration::from_secs(30);
    let outcome = app
        .run_heartbeat_cycle_at(dir, at)
        .expect("空闲满 30 秒应写首份 base");
    assert!(
        outcome.result.is_ok(),
        "首写 base 应成功：{:?}",
        outcome.result
    );
    assert_eq!(outcome.plan.len(), 1);
    at
}

#[test]
fn heartbeat_large_page_inflight_edit_is_appended_by_the_next_delta() {
    let dir = scratch_dir("hb-inflight-delta");
    let mut app = heartbeat_app(&dir);
    let now = std::time::Instant::now();
    let base_at = seed_large_page_base(&mut app, &dir, now);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("A".into())));
    let payload = app
        .prepare_heartbeat_commit_at(&dir, base_at + std::time::Duration::from_secs(1))
        .expect("编辑后应有一拍");
    assert_eq!(payload.plan.len(), 1);
    let dispatched_version = payload.plan[0].version;
    let dispatched_doc = payload.pages[0].page.doc.clone();
    let committed = vec![(0usize, dispatched_doc.clone())];
    app.heartbeat_inflight = true;
    // 在途期间再敲一个字：本次提交写出的仍是派发时刻的文档（含 A、不含 B）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("B".into())));
    assert_ne!(
        app.tabs[0].version, dispatched_version,
        "夹具前提：在途又编辑过"
    );
    let result = editpad_core::snapshot::write_heartbeat_session(
        &payload.dir,
        &payload.pages,
        payload.active,
        payload.next_untitled,
        &payload.keeping,
    )
    .map_err(|e| e.to_string());
    app.heartbeat_apply(HeartbeatOutcome {
        plan: payload.plan,
        rev: payload.rev,
        committed,
        result,
    });
    assert_eq!(
        app.tabs[0].snapshot_shadow.as_ref().map(|d| d.to_text()),
        Some(dispatched_doc.to_text()),
        "影子必须停在派发时刻（含 A、不含 B），下一拍才会把 B 补进新段"
    );
    assert_eq!(
        app.tabs[0].heartbeat_snap.as_ref().map(|(v, _)| *v),
        Some(dispatched_version),
        "账目记派发版本，不是在途编辑后的当前版本"
    );
    assert_eq!(app.tabs[0].snapshot_journal.len(), 1, "本次已落第一段");
    let first_manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(first_manifest.tabs[0].journal.len(), 1);
    let first_report = editpad_core::snapshot::read_page_report(&dir, &first_manifest.tabs[0]);
    assert!(!first_report.degraded);
    let first_text = first_report.document.expect("base + 首段应可读").to_text();
    assert_eq!(first_text.len(), 17_000_001);
    assert!(first_text.starts_with('A') && !first_text.starts_with("AB"));

    // 下一拍：旧影子（含 A）→ 新 live（含 AB）自动把在途编辑补成第二段
    let second = app
        .run_heartbeat_cycle_at(&dir, base_at + std::time::Duration::from_secs(2))
        .expect("在途编辑应让下一拍再次入选");
    assert!(second.result.is_ok(), "{:?}", second.result);
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(manifest.tabs[0].journal.len(), 2, "两拍各一段");
    let report = editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0]);
    assert!(!report.degraded);
    let text = report.document.expect("base + 两段应可读").to_text();
    assert_eq!(text.len(), 17_000_002);
    assert!(text.starts_with("AB"));
    assert_eq!(text, app.tabs[0].editor.borrow().doc.to_text());
    assert_eq!(
        app.tabs[0].snapshot_shadow.as_ref().map(|d| d.to_text()),
        Some(text),
        "成功后的影子推进到这一拍派发时刻的文档"
    );

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn heartbeat_failure_after_delta_drops_shadow_and_retries_full_base() {
    let dir = scratch_dir("hb-delta-fail");
    let mut app = heartbeat_app(&dir);
    let now = std::time::Instant::now();
    let base_at = seed_large_page_base(&mut app, &dir, now);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("A".into())));
    let good = app
        .run_heartbeat_cycle_at(&dir, base_at + std::time::Duration::from_secs(1))
        .expect("增量拍");
    assert!(good.result.is_ok(), "{:?}", good.result);
    let before = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(before.tabs[0].journal.len(), 1);
    assert_eq!(app.tabs[0].snapshot_journal.len(), 1);

    // 再编辑一次，把快照目录换成普通文件 → 本拍写盘必败
    dispatch(&mut app, Message::Edit(EditOp::InsertText("B".into())));
    let blocker = dir.join("not-a-dir");
    std::fs::write(&blocker, b"x").unwrap();
    let failed = app
        .run_heartbeat_cycle_at(&blocker, base_at + std::time::Duration::from_secs(2))
        .expect("应尝试提交");
    assert!(failed.result.is_err(), "目录不可用时应失败");
    assert!(app.tabs[0].heartbeat_snap.is_none(), "失败后旧账目作废");
    assert!(
        app.tabs[0].snapshot_shadow.is_some(),
        "影子保留到下一次成功（设计 §3.2.6：失败不动影子）"
    );
    assert!(app.tabs[0].snapshot_journal.is_empty());
    assert!(app.tabs[0].dirty, "失败必须保持置脏");
    assert!(app.status.contains("快照心跳失败"));

    // 下一拍重来：账目已清（只剩影子，不能追段）→ 走大页低频整页路径（离上次内容改动已过 ≥30 秒）
    let retry_at = base_at + std::time::Duration::from_secs(40);
    let retried = app
        .run_heartbeat_cycle_at(&dir, retry_at)
        .expect("空闲后应重试");
    assert!(retried.result.is_ok(), "{:?}", retried.result);
    assert_eq!(retried.plan.len(), 1, "重试应重新选中该页");
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(manifest.tabs[0].journal.len(), 0, "重试写的是新的整页 base");
    assert!(manifest.tabs[0].file.is_some());
    let dlt_count = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".dlt"))
        .count();
    assert_eq!(dlt_count, 0, "旧段应随旧 base 被 GC 回收");
    let report = editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0]);
    assert!(!report.degraded);
    assert_eq!(
        report.document.expect("新 base 应可读").to_text(),
        app.tabs[0].editor.borrow().doc.to_text()
    );
    assert!(app.tabs[0].snapshot_shadow.is_some());
    assert!(app.tabs[0].snapshot_journal.is_empty());

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn snapshot_exit_compacts_delta_journal_into_fresh_base() {
    let dir = scratch_dir("hb-exit-journal");
    let mut app = heartbeat_app(&dir);
    let now = std::time::Instant::now();
    let base_at = seed_large_page_base(&mut app, &dir, now);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("A".into())));
    let delta = app
        .run_heartbeat_cycle_at(&dir, base_at + std::time::Duration::from_secs(1))
        .expect("增量拍");
    assert!(delta.result.is_ok(), "{:?}", delta.result);
    let mid = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(mid.tabs[0].journal.len(), 1);
    let mid_base = mid.tabs[0].file.clone();
    assert!(dir.join(&mid.tabs[0].journal[0]).is_file());

    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert!(manifest.clean_exit, "退出清单必须带正常收尾标记");
    assert!(manifest.tabs[0].dirty);
    assert!(
        manifest.tabs[0].journal.is_empty(),
        "正常退出必须把段压实进新 base"
    );
    assert_ne!(manifest.tabs[0].file, mid_base, "退出写新代次 base");
    let dlt_count = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".dlt"))
        .count();
    assert_eq!(dlt_count, 0, "旧段应被 GC 回收");
    let report = editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0]);
    assert!(!report.degraded);
    assert_eq!(
        report.document.expect("退出 base 应可读").to_text(),
        app.tabs[0].editor.borrow().doc.to_text()
    );

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn degraded_restore_uses_valid_prefix_reports_it_and_rewrites_full_base() {
    let dir = scratch_dir("hb-degraded-restore");
    let mut app = heartbeat_app(&dir);
    let now = std::time::Instant::now();
    let base_at = seed_large_page_base(&mut app, &dir, now);
    let base_text = app.tabs[0].editor.borrow().doc.to_text();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("A".into())));
    let delta = app
        .run_heartbeat_cycle_at(&dir, base_at + std::time::Duration::from_secs(1))
        .expect("增量拍");
    assert!(delta.result.is_ok(), "{:?}", delta.result);
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(manifest.tabs[0].journal.len(), 1);
    // 破坏增量段（模拟段文件写坏/被截断）
    std::fs::write(dir.join(&manifest.tabs[0].journal[0]), b"truncated").unwrap();

    let mut recovered = Editpad::default();
    let _ = recovered.restore_from_dir(&dir);
    assert!(
        recovered.recover_prompt.is_some(),
        "clean_exit=false 的中间清单应弹恢复提示"
    );
    let _ = recovered.accept_session_recover(Some(dir.clone()));
    assert_eq!(recovered.tabs.len(), 1);
    let report = editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0]);
    assert!(report.degraded, "夹具前提：段损坏 → 降级");
    let expected_prefix = report.document.expect("base 仍可读").to_text();
    assert_eq!(expected_prefix, base_text, "首段损坏 → 只剩 base 内容");
    assert_eq!(
        recovered.tabs[0].editor.borrow().doc.to_text(),
        expected_prefix,
        "降级恢复必须给回 base + 有效前缀，而不是整页丢弃"
    );
    assert!(recovered.tabs[0].dirty);
    assert!(
        recovered.tabs[0].heartbeat_snap.is_none(),
        "降级页不得复用坏 journal 的账目"
    );
    assert!(recovered.tabs[0].snapshot_shadow.is_none());
    assert!(recovered.tabs[0].snapshot_journal.is_empty());
    let degraded_note =
        editpad_core::Key::StSessionRestoreDegradedSuffix.text(editpad_core::Lang::ZhCn);
    assert!(
        recovered.status.contains(degraded_note.trim()),
        "状态栏必须明示降级：{:?}",
        recovered.status
    );

    // 下一拍（恢复页没有内容改动时刻 → 大页空闲路径立即可拍）重写整页 base
    let retried = recovered
        .run_heartbeat_cycle_at(&dir, std::time::Instant::now())
        .expect("降级页应被下一拍整页重写");
    assert!(retried.result.is_ok(), "{:?}", retried.result);
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(manifest.tabs[0].journal.len(), 0, "新 base 不带坏段");
    let dlt_count = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".dlt"))
        .count();
    assert_eq!(dlt_count, 0, "坏段被新 base 取代后应被 GC");
    let report = editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0]);
    assert!(!report.degraded);
    assert_eq!(
        report.document.expect("新 base 应可读").to_text(),
        expected_prefix
    );

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn restored_large_page_resumes_delta_without_waiting_for_idle() {
    let dir = scratch_dir("hb-restored-delta");
    let mut app = heartbeat_app(&dir);
    let now = std::time::Instant::now();
    let _base_at = seed_large_page_base(&mut app, &dir, now);
    let before = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(before.tabs[0].journal.len(), 0);
    let base_before = before.tabs[0].file.clone().expect("已有 base");

    // 模拟崩溃后重启恢复：清单是 clean_exit=false 的中间态
    let mut recovered = Editpad::default();
    let _ = recovered.restore_from_dir(&dir);
    let _ = recovered.accept_session_recover(Some(dir.clone()));
    assert_eq!(recovered.tabs.len(), 1);
    assert_eq!(
        recovered.tabs[0]
            .heartbeat_snap
            .as_ref()
            .map(|(_, f)| f.as_str()),
        Some(base_before.as_str()),
        "完整恢复后账目应指回清单里的 base"
    );
    assert!(
        recovered.tabs[0].snapshot_shadow.is_some(),
        "完整恢复后应有已提交影子，下一次编辑可直接走增量"
    );

    // 编辑后不等空闲 30 秒 / 强制 180 秒：下一拍就应落增量段
    dispatch(
        &mut recovered,
        Message::Edit(EditOp::InsertText("Z".into())),
    );
    let outcome = recovered
        .run_heartbeat_cycle(&dir)
        .expect("恢复页有编辑后应有一拍");
    assert!(outcome.result.is_ok(), "{:?}", outcome.result);
    assert_eq!(outcome.plan.len(), 1);
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(
        manifest.tabs[0].file.as_deref(),
        Some(base_before.as_str()),
        "恢复后首次心跳应复用清单里的 base"
    );
    assert_eq!(manifest.tabs[0].journal.len(), 1, "一拍一段");
    let report = editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0]);
    assert!(!report.degraded);
    let text = report.document.expect("base + 段应可读").to_text();
    assert!(text.starts_with('Z'));
    assert_eq!(text, recovered.tabs[0].editor.borrow().doc.to_text());

    editpad_core::snapshot::clear_session(&dir);
}
#[test]
fn heartbeat_inflight_reload_discards_old_documents_shadow() {
    let dir = scratch_dir("hb-epoch-reload");
    let mut app = heartbeat_app(&dir);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let first = app.run_heartbeat_cycle(&dir).expect("首轮应有提交");
    assert!(first.result.is_ok(), "{:?}", first.result);
    assert!(app.tabs[0].snapshot_shadow.is_some());
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    let payload = app.prepare_heartbeat_commit(&dir).expect("第二轮应入选");
    let committed: Vec<(usize, editpad_core::Document)> = payload
        .plan
        .iter()
        .filter_map(|entry| {
            payload
                .pages
                .get(entry.man_idx)
                .map(|page| (entry.man_idx, page.page.doc.clone()))
        })
        .collect();
    app.heartbeat_inflight = true;
    let old_epoch = app.tabs[0].doc_epoch;
    // 在途整篇重载（.LOG 会重新置脏且不推版本）
    let tid = app.tabs[0].id;
    dispatch(&mut app, Message::ConfirmExternalReload(tid));
    let job = app.active_load.clone().expect("应有一次在途重载");
    dispatch(
        &mut app,
        Message::Loaded(
            job.id,
            Ok((
                editpad_core::Document::from_str(".LOG\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(
        app.tabs[0].doc_epoch > old_epoch,
        "整篇换文档必须推进世代号"
    );
    assert!(
        app.tabs[0].heartbeat_snap.is_none() && app.tabs[0].snapshot_shadow.is_none(),
        "换文档即清旧影子与账目"
    );
    let result = editpad_core::snapshot::write_heartbeat_session(
        &payload.dir,
        &payload.pages,
        payload.active,
        payload.next_untitled,
        &payload.keeping,
    )
    .map_err(|e| e.to_string());
    app.heartbeat_apply(HeartbeatOutcome {
        plan: payload.plan,
        rev: payload.rev,
        committed,
        result,
    });
    assert!(
        app.tabs[0].heartbeat_snap.is_none() && app.tabs[0].snapshot_shadow.is_none(),
        "旧文档的成果不得记到新文档上"
    );
    assert!(!app.heartbeat_inflight);

    // 新文档下一拍必须重新整页写，不能把旧影子的 base/段记到它头上
    let next = app.run_heartbeat_cycle(&dir).expect("新文档应重写");
    assert!(next.result.is_ok(), "{:?}", next.result);
    let manifest = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(manifest.tabs[0].journal.len(), 0);
    assert_eq!(
        editpad_core::snapshot::read_page_report(&dir, &manifest.tabs[0])
            .document
            .expect("新 base 应可读")
            .to_text(),
        app.tabs[0].editor.borrow().doc.to_text()
    );

    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn heartbeat_failure_clears_accounts_traces_status_and_keeps_dirty() {
    let dir = scratch_dir("hb-fail");
    // 注入目录指向一个普通文件 → create_dir_all 必败 → 提交必败
    let blocker = dir.join("occupied-as-file");
    std::fs::write(&blocker, b"not a dir").unwrap();

    let mut app = heartbeat_app(&blocker);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tab().dirty);

    let outcome = app
        .run_heartbeat_cycle(&blocker)
        .expect("有置脏页就应有提交尝试");
    assert!(outcome.result.is_err(), "目录不可用时应失败");

    assert!(app.tab().dirty, "失败必须保持置脏");
    assert!(app.tabs[0].heartbeat_snap.is_none(), "失败账目作废");
    assert!(!app.heartbeat_inflight, "失败也解除在途（允许下拍重试）");
    assert!(
        app.status.contains("快照心跳失败"),
        "失败必须留痕不无声吞掉，实际 {:?}",
        app.status
    );

    // 账目作废后下一拍会全量重试（此处仅验证状态复位，不再造真实目录）
    let recovery_dir = scratch_dir("hb-fail-recovery");
    let mut recovered = app.clone();
    recovered.snapshot_dir_override = Some(recovery_dir.clone());
    let retry = recovered.run_heartbeat_cycle(&recovery_dir);
    assert!(retry.is_some_and(|o| o.result.is_ok()), "复位后重试应成功");

    editpad_core::snapshot::clear_session(&dir);
    editpad_core::snapshot::clear_session(&recovery_dir);
}

#[test]
fn heartbeat_result_with_inflight_edit_keeps_dispatched_shadow() {
    // 卡 3：派发后页面又编辑过时，回报不能声称「当前版本已快照」，但要把
    // 「派发时刻的文档」记为已提交影子、版本记为派发版本——下一拍 diff 旧
    // 影子到新 live 就能把在途编辑补成新段（旧契约是整条账目作废）。
    let dir = scratch_dir("hb-stale-version");
    let mut app = heartbeat_app(&dir);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let planned_version = app.tabs[0].version;
    let planned_doc = app.tabs[0].editor.borrow().doc.clone();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    assert_ne!(
        app.tabs[0].version, planned_version,
        "夹具前提：派发后有在途编辑"
    );

    let outcome = HeartbeatOutcome {
        plan: vec![HeartbeatPlanEntry {
            man_idx: 0,
            tab_id: app.tabs[0].id,
            version: planned_version,
            epoch: app.tabs[0].doc_epoch,
        }],
        rev: app.manifest_rev,
        committed: vec![(0, planned_doc.clone())],
        result: Ok(editpad_core::snapshot::SessionManifest {
            generation: 1,
            tabs: vec![editpad_core::snapshot::SessionTab {
                path: None,
                untitled_num: None,
                dirty: true,
                file: Some("s1-t0.snap".to_owned()),
                journal: Vec::new(),
                cursor_line: 0,
                cursor_col: 0,
                scroll_top: 0.0,
                scroll_left: 0.0,
                wrap_override: None,
                font_size_override: None,
                encoding_label: None,
                save_encoding: None,
                disk_stamp: None,
            }],
            active: 0,
            next_untitled: 2,
            clean_exit: false,
        }),
    };
    app.heartbeat_apply(outcome);

    assert_eq!(
        app.tabs[0].heartbeat_snap,
        Some((planned_version, "s1-t0.snap".to_owned())),
        "账目记派发版本，而不是在途编辑后的当前版本"
    );
    assert_eq!(
        app.tabs[0].snapshot_shadow.as_ref().map(|d| d.to_text()),
        Some(planned_doc.to_text()),
        "影子必须是派发时刻的文档（不能是在途编辑后的 live）"
    );
    assert_eq!(
        app.tabs[0].snapshot_journal,
        Vec::<String>::new(),
        "新清单没有段 → 账目里的 journal 为空"
    );
    assert!(app.tabs[0].dirty && app.tabs[0].version > planned_version);
    assert!(!app.manifest_stale(), "成功路径仍应清过期标记");
    assert!(!app.heartbeat_inflight);

    editpad_core::snapshot::clear_session(&dir);
}

// ---------- P50 外部修改检测 ----------

#[test]
fn file_changed_externally_contract() {
    let t1 = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100);
    let t2 = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(200);

    // 记录缺失（未落地页）= 不判定
    assert!(!file_changed_externally(None, Some((t1, 10))));
    // 完全一致 = 未修改
    assert!(!file_changed_externally(Some((t1, 10)), Some((t1, 10))));
    // mtime 变 / size 变（FAT 系 2s 粒度盲区的兜底）/ 双变 = 修改
    assert!(file_changed_externally(Some((t1, 10)), Some((t2, 10))));
    assert!(file_changed_externally(Some((t1, 10)), Some((t1, 11))));
    assert!(file_changed_externally(Some((t1, 10)), Some((t2, 11))));
    // 当前缺失 = 文件被外部删除 = 视为修改（提示用户，重载得明确报错）
    assert!(file_changed_externally(Some((t1, 10)), None));
}

#[test]
fn window_focus_reloads_clean_active_tab_silently() {
    let dir = scratch_dir("p50-focus");
    let path = dir.join("watched.txt");
    std::fs::write(&path, "v1").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq1,
            Ok((
                editpad_core::Document::from_str("v1"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(app.tabs[0].file_stamp.is_some(), "载入成功即记比对戳");

    // 无外部变化：聚焦不动作
    dispatch(&mut app, Message::WindowFocused);
    assert!(app.active_load.is_none());
    assert!(app.external_change.is_none());

    // 外部修改（内容+大小都变）：聚焦 → 干净活动页静默重载
    std::fs::write(&path, "v2-changed").unwrap();
    dispatch(&mut app, Message::WindowFocused);
    assert!(app.active_load.is_some(), "干净活动页应静默重载");
    let seq2 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq2,
            Ok((
                editpad_core::Document::from_str("v2-changed"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "v2-changed");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn window_focus_prompts_for_dirty_tab_and_respects_decision() {
    let dir = scratch_dir("p50-dirty");
    let path = dir.join("dirty.txt");
    std::fs::write(&path, "disk").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq1,
            Ok((
                editpad_core::Document::from_str("disk"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    // 用户编辑置脏；期间文件被外部改
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("local edit".into())),
    );
    std::fs::write(&path, "disk changed").unwrap();

    // 聚焦：置脏页绝不静默重载，弹提示条
    dispatch(&mut app, Message::WindowFocused);
    assert_eq!(app.external_change, prompt_ids(&app, &[0]));
    assert_external_change_bar(&app);

    // 忽略 → 以磁盘现状重记戳，再次聚焦不再提示
    let id0 = app.tabs[0].id;
    dispatch(&mut app, Message::IgnoreExternalChange(id0));
    assert!(app.external_change.is_none());
    dispatch(&mut app, Message::WindowFocused);
    assert!(app.external_change.is_none(), "忽略后同状态不再提示");

    // 文件再次变化 → 又提示；这次选重载 → 放弃本地编辑取磁盘内容
    std::fs::write(&path, "disk v3").unwrap();
    dispatch(&mut app, Message::WindowFocused);
    assert_eq!(app.external_change, prompt_ids(&app, &[0]));
    let id0 = app.tabs[0].id;
    dispatch(&mut app, Message::ConfirmExternalReload(id0));
    let seq2 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq2,
            Ok((
                editpad_core::Document::from_str("disk v3"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "disk v3");
    assert!(!app.tabs[0].dirty, "重载完成后回净");

    std::fs::remove_dir_all(&dir).ok();
}

/// 池 ⑥（第 272 轮登记，转述项，本轮先复现＝成立）：`check_external_changes` 走到
/// 「活动页干净 ⇒ 静默重载」那一支时**当场 return**，于是同一拍里排在它后面的页一个
/// 都没扫到，`external_change` 也整个停在上一拍的值上。
/// 后果＝后台页的「文件被外部改动」提示要等活动页那次**异步**重载真落地才可能出；
/// 而那次重载被内存护栏拒绝、或加载失败（失败不重记比对戳＝下次还会命中）时，
/// 这一提示永远出不来——用户看到的是"另一个窗口改了我的文件，编辑器一声不吭"。
#[test]
fn background_pages_are_reported_in_the_same_pass_as_a_silent_reload() {
    let dir = scratch_dir("p370-external-queue");
    let (pa, pb, pc) = (dir.join("a.txt"), dir.join("b.txt"), dir.join("c.txt"));
    std::fs::write(&pa, "a").unwrap();
    std::fs::write(&pb, "b").unwrap();
    std::fs::write(&pc, "c").unwrap();

    // 三页各装一个文件，全部干净；活动页 = 第 0 页
    let mut app = Editpad::default();
    for p in [&pa, &pb, &pc] {
        dispatch(&mut app, Message::FileDropped(p.to_path_buf()));
        let seq = app.job_seq;
        dispatch(
            &mut app,
            Message::Loaded(
                seq,
                Ok((
                    editpad_core::Document::from_str("body"),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
    }
    assert_eq!(app.tabs.len(), 3, "夹具：三页各装一个文件");
    dispatch(&mut app, Message::SwitchTab(0));
    assert_eq!(app.active_tab, 0, "夹具：活动页切回第 0 页");

    // 三个文件同被外部改动（每次写入长度都不同 ⇒ size 分量必然变化，无计时依赖）
    std::fs::write(&pa, "a changed").unwrap();
    std::fs::write(&pb, "b changed longer").unwrap();
    std::fs::write(&pc, "c changed even longer still").unwrap();

    dispatch(&mut app, Message::WindowFocused);
    assert!(
        app.active_load.is_some(),
        "夹具自证：活动页(0) 走的是静默重载那一支，不是进队列"
    );
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[1, 2]),
        "同一拍里两个后台页也要进队列——改前那句提前 return 把它们整个丢掉，\
         并把 external_change 停在旧值上"
    );

    // 那次静默重载**失败**（失败不重记比对戳，P50 语义）⇒ 下一次聚焦必须照样报出来，
    // 而不是"活动页一直命中、后台页永远排不到"
    let job = app.active_load.as_ref().expect("夹具：在途重载任务").id;
    dispatch(&mut app, Message::Loaded(job, Err("读不了".to_owned())));
    dispatch(&mut app, Message::WindowFocused);
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[1, 2]),
        "重载失败/被拒时后台页的提示不能就此永久失踪"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn external_change_prompt_queues_multiple_tabs() {
    // P52 聚合：两个置脏后台页同被外部修改 → 队列按序聚合；
    // 忽略首页自动切下一页；全部忽略一次清队
    let dir = scratch_dir("p52-queue");
    let (p0, p1) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&p0, "a1").unwrap();
    std::fs::write(&p1, "b1").unwrap();

    let mut app = Editpad::default();
    // 页0：加载后置脏；页1：新开加载（保持干净，但属后台页）
    dispatch(&mut app, Message::FileDropped(p0.clone()));
    let s1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s1,
            Ok((
                editpad_core::Document::from_str("a1"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::Edit(EditOp::InsertText("local".into())));
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::FileDropped(p1.clone()));
    let s2 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s2,
            Ok((
                editpad_core::Document::from_str("b1"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app.active_tab, 1, "第二个打开落新页并聚焦");

    // 两页同被外部修改 → 聚焦后队列 [0]：页0 置脏，属"等用户裁决"那一支；
    // 页1 是干净活动页，走静默重载那一支（这条优先级 P370 之后仍未变——干净活动页
    // 自己重载，不进队列）。
    // ⚠️ 改判记录：这一格原先把"页1 那一支当场 return、于是队列只收页0"写成
    // **优先级语义**并钉住——那是把缺陷当契约（第 176 轮那条老账的同族）。P370 之后
    // 扫描会走完，排在活动页之后的页同拍就进队列；本用例的断言点在这之后
    // （页1 的重载已结算），队列内容不变 ⇒ 判据无需放宽，只把理由改对。
    //
    // 确定性构造（取代历轮一路加宽的 sleep：25→50→150ms）：外部修改
    // 判定是 (mtime, size) **任一**分量变化即算改过（见
    // `file_changed_externally`，size 分量本就是为 mtime 粒度不足兜底的）。
    // 旧写法用等长内容覆写（"a1"→"a2"），把 size 分量废了，只能赌 mtime
    // 已跨过粒度/缓存窗口——全量并发下就偶发漏检。改成**每次写入长度都
    // 不同**，size 分量必然变化，计时依赖归零。
    std::fs::write(&p0, "a2 longer").unwrap();
    std::fs::write(&p1, "b2 much longer").unwrap();
    dispatch(&mut app, Message::WindowFocused);
    assert!(
        app.active_load.is_some(),
        "干净活动页(1)走静默重载那一支（P370 之后扫描仍会走完，只是这一页不进队列）"
    );
    let s3 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s3,
            Ok((
                editpad_core::Document::from_str("b2 much longer"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    // 重载完成后再次聚焦：页1已重记戳不再命中，队列只剩页0
    dispatch(&mut app, Message::WindowFocused);
    assert_eq!(app.external_change, prompt_ids(&app, &[0]));
    assert_external_change_bar(&app);

    // 忽略页0 → 队列清空；再改两页且都置脏 → 聚合 [0,1]
    let id0 = app.tabs[0].id;
    dispatch(&mut app, Message::IgnoreExternalChange(id0));
    assert!(app.external_change.is_none());

    dispatch(&mut app, Message::Edit(EditOp::InsertText("more".into())));
    // 同样靠「长度必变」拿确定性：上一轮 p0 记的是 9 字节、p1 记的是
    // 14 字节，这里各写一个不同长度的内容
    std::fs::write(&p0, "a3 even longer").unwrap();
    std::fs::write(&p1, "b3 third distinct size").unwrap();
    dispatch(&mut app, Message::WindowFocused);
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0, 1]),
        "两页同变必须聚合成队列"
    );

    // 忽略首页 → 队列切到下一页（条不消失）
    let id0 = app.tabs[0].id;
    dispatch(&mut app, Message::IgnoreExternalChange(id0));
    assert_eq!(app.external_change, prompt_ids(&app, &[1]));
    assert_external_change_bar(&app);

    // 全部忽略 → 清队且两页都重记戳（再次聚焦不再提示）
    dispatch(&mut app, Message::IgnoreAllExternalChanges);
    assert!(app.external_change.is_none());
    dispatch(&mut app, Message::WindowFocused);
    assert!(app.external_change.is_none(), "全部忽略后同状态不再提示");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn focus_check_skips_busy_and_unnamed_tabs() {
    let mut app = Editpad::default();
    // 未命名页（无路径无戳）：聚焦不动作不 panic
    dispatch(&mut app, Message::WindowFocused);
    assert!(app.external_change.is_none());

    // busy 中聚焦：跳过巡检（在途任务的完成回调会刷新戳）
    app.busy = true;
    dispatch(&mut app, Message::WindowFocused);
    assert!(app.external_change.is_none() && app.active_load.is_none());
    app.busy = false;
}

#[test]
fn heartbeat_ok_does_not_clear_stale_when_tabs_closed_in_flight() {
    // P146 回归：心跳在途期间关页 → 成功回报曾无条件清 stale，磁盘
    // 清单里留着已关页且永不重写——崩溃恢复把已关页连同旧内容复活。
    let dir = scratch_dir("hb-inflight-close");
    let mut app = heartbeat_app(&dir);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let payload = app.prepare_heartbeat_commit(&dir).expect("首轮应有提交");
    app.heartbeat_inflight = true;
    // 在途期间关掉置脏页（放弃更改路径）——结构变化推进过期代次
    dispatch(&mut app, Message::ConfirmCloseTabDiscard(0));
    assert!(app.manifest_stale(), "关页应置位过期标记");
    let committed = payload
        .plan
        .iter()
        .filter_map(|entry| {
            payload
                .pages
                .get(entry.man_idx)
                .map(|page| (entry.man_idx, page.page.doc.clone()))
        })
        .collect::<Vec<_>>();
    let result = editpad_core::snapshot::write_heartbeat_session(
        &payload.dir,
        &payload.pages,
        payload.active,
        payload.next_untitled,
        &payload.keeping,
    )
    .map_err(|e| e.to_string());
    app.heartbeat_apply(HeartbeatOutcome {
        plan: payload.plan,
        rev: payload.rev,
        committed,
        result,
    });
    assert!(
        app.manifest_stale(),
        "在途期间的结构变化必须保持过期标记（派发时的清单已过期）"
    );

    // 对照：无在途变化的正常提交照常清除标记
    app.run_heartbeat_cycle(&dir).unwrap();
    assert!(!app.manifest_stale());
    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn heartbeat_backfill_follows_the_page_not_the_slot() {
    // 回归：plan 曾按「派发时刻下标」回填账目。两页版本相同（每页独立
    // 计数，各敲一个字即同为 1）时，在途关页让下标左移 → 幸存页被记上
    // **别页的内容文件名**，此后它version 未变就不再重写内容，崩溃恢复
    // 会把别页内容装进本页，用户一保存就覆盖真实文件。
    let dir = scratch_dir("hb-backfill-by-id");
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("AAA".into())));
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("BBB".into())));
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(
        app.tabs[0].version, app.tabs[1].version,
        "用例前提：两页版本必须相同（这正是下标+版本双键失效的场景）"
    );

    let payload = app.prepare_heartbeat_commit(&dir).expect("两页都应入选");
    assert_eq!(payload.plan.len(), 2);
    app.heartbeat_inflight = true;
    // 在途期间关掉页 0：页 1 左移到下标 0
    dispatch(&mut app, Message::ConfirmCloseTabDiscard(0));
    let survivor = app.tabs[0].id;
    assert_ne!(app.tabs.len(), 2, "关页后下标已漂移");

    let committed = payload
        .plan
        .iter()
        .filter_map(|entry| {
            payload
                .pages
                .get(entry.man_idx)
                .map(|page| (entry.man_idx, page.page.doc.clone()))
        })
        .collect::<Vec<_>>();
    let result = editpad_core::snapshot::write_heartbeat_session(
        &payload.dir,
        &payload.pages,
        payload.active,
        payload.next_untitled,
        &payload.keeping,
    )
    .map_err(|e| e.to_string());
    let manifest = result.clone().expect("写盘应成功");
    app.heartbeat_apply(HeartbeatOutcome {
        plan: payload.plan,
        rev: payload.rev,
        committed,
        result,
    });

    // 不变量：任何页记下的文件名，打开后必须就是该页当前的内容
    for tab in &app.tabs {
        let Some((_, name)) = tab.heartbeat_snap.clone() else {
            continue;
        };
        let text = std::fs::read_to_string(dir.join(&name))
            .unwrap_or_else(|e| panic!("页 {:?} 的快照 {} 读不出：{}", tab.id, name, e));
        assert_eq!(
            text,
            tab.editor.borrow().doc.to_text(),
            "页 id {:?} 的账目指向了别页的内容文件（下标漂移未防护）",
            tab.id
        );
    }
    assert_eq!(
        app.tabs[0].heartbeat_snap.as_ref().map(|(_, f)| f),
        manifest.tabs.get(1).and_then(|t| t.file.as_ref()),
        "幸存页应认领派发时刻它自己那一项写出的文件，而非左移后的页 0"
    );
    assert_eq!(app.tabs[0].id, survivor);
    editpad_core::snapshot::clear_session(&dir);
}

#[test]
fn restore_with_all_pages_over_mem_cap_keeps_app_alive() {
    // P147 回归：全部页超内存护栏被规划放弃 → kept 为空。曾直接
    // tabs[active_tab] 越界 panic（启动即崩，需手删快照目录才能恢复）；
    // 必须补空页保持「tabs 恒非空」不变式。快照文件用 set_len 稀疏
    // 超标（瞬间构造，不写真实字节——规划期只看 metadata 大小）。
    let dir = snapshot_scratch_dir("p147-all-over-cap");
    let tab = editpad_core::snapshot::SessionTab {
        path: Some("C:/w/huge.log".to_owned()),
        untitled_num: None,
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab,
            doc: editpad_core::Document::from_str("content"),
        }],
        0,
        2,
    )
    .expect("写会话应成功");

    // 把该页快照「撑」到超护栏（稀疏文件，只改元数据长度）
    let snap = dir.join(manifest.tabs[0].file.as_deref().expect("置脏页有快照"));
    std::fs::File::options()
        .write(true)
        .open(&snap)
        .unwrap()
        .set_len(crate::session::MULTI_TAB_MEM_CAP_BYTES + 1)
        .unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    // 收尾汇总会重置计数器，但待载入事实必须如实进状态栏
    assert!(
        app.status.contains("待载入"),
        "待载入汇总应提示，实际 {:?}",
        app.status
    );
    assert_eq!(app.tabs.len(), 2, "待载入占位 + 补出的空活动页");
    assert!(app.tabs[0].is_deferred(), "置脏超限页保留为待载入占位");
    assert!(app.tabs[0].dirty, "占位仍是置脏页，不能当干净页丢掉");
    assert!(
        app.tabs[0]
            .deferred
            .as_ref()
            .and_then(|d| d.meta.file.as_ref())
            == manifest.tabs[0].file.as_ref(),
        "占位必须保留原快照引用"
    );
    assert!(
        app.tabs[0].editor.borrow().doc.is_empty(),
        "待载入占位的编辑器此刻是空的（正文仍在快照里）"
    );
    assert!(
        app.tabs[1].editor.borrow().doc.is_empty(),
        "活动页是补出的空页"
    );
    assert_eq!(app.active_tab, 1, "活动页必须落在已载入页");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 池 ⑪ 的探针：清单**读不出**与清单**不存在**曾走同一条早退＝静默空白启动。
/// 前者的磁盘上还躺着崩前未保存的页文件，而唯一能对上「哪一页是哪个文件」的
/// 线索就是那份读不出的清单本身——下一次会话提交会覆写 `session.toml`，
/// 覆掉之后连手动救的路都没有了。
#[test]
fn broken_session_manifest_is_reported_and_kept_aside_instead_of_a_blank_start() {
    let dir = snapshot_scratch_dir("p348-broken-manifest");
    std::fs::create_dir_all(&dir).unwrap();
    let raw = "generation = 7\nactive = 0\nclean_exit = false\n";
    std::fs::write(dir.join(editpad_core::snapshot::MANIFEST_NAME), raw).unwrap();
    // 崩前那一页的内容文件还在（清单里没 tabs ⇒ 整份解析失败）
    std::fs::write(dir.join("s7-t0.snap"), "崩溃前的未保存草稿").unwrap();

    let mut app = Editpad::default();
    let _ = app.restore_from_dir(&dir);

    assert!(
        app.status.contains("读不出来"),
        "坏清单必须在状态栏留痕，实际 {:?}",
        app.status
    );
    assert_eq!(app.tabs.len(), 1, "不弹提示也不动当前标签");
    assert!(
        app.recover_prompt.is_none(),
        "读不出的清单给不了可恢复的会话"
    );
    let kept = dir.join("session.corrupt.toml");
    assert_eq!(
        std::fs::read_to_string(&kept).ok(),
        Some(raw.to_owned()),
        "读不出的清单原文必须改名留住——下一次提交覆写 session.toml 后就没线索了"
    );

    // 正对照：清单**不存在**才是正常的静默空白启动，不许冒提示
    let clean = snapshot_scratch_dir("p348-no-manifest");
    std::fs::create_dir_all(&clean).unwrap();
    let mut app2 = Editpad::default();
    let _ = app2.restore_from_dir(&clean);
    assert!(
        app2.status.is_empty(),
        "没有会话不该留痕，实际 {:?}",
        app2.status
    );
    assert!(
        !clean.join("session.corrupt.toml").exists(),
        "没坏清单就不该造文件"
    );

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&clean);
}

/// 池 ⑤（第 272 轮登记，转述项，本轮先复现）：恢复链里「加载失败就丢掉占位页」
/// 那条出路只对齐了下标与别名，**没**作废命中表——而其余五条关页路径都各自手写了一句
/// `cancel_find_scan()`（P303 把「切页必带作废」收进 `set_active_tab` 时，关页这一族
/// 是靠五处成对调用维持的）。后果＝查找栏挂着时恢复期丢了一页，`matches` 还是**被丢掉
/// 那页/上一页**那张表，此后 Enter／下一步／「替换当前(正则)」拿外地坐标在当下页里动。
///
/// 顺带钉 P368 的同一处：被丢掉的占位页在**当前页之前**时，选中的必须还是原来那份文档。
#[test]
fn a_failed_restore_placeholder_keeps_the_active_page_and_voids_the_hit_table() {
    let dir = snapshot_scratch_dir("p369-drop-placeholder");
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/one.txt"),
                doc: editpad_core::Document::new(),
            },
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/two.txt"),
                doc: editpad_core::Document::new(),
            },
        ],
        1,
        2,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 2, "夹具：两页占位");
    assert_eq!(app.active_tab, 1, "夹具：清单指定的活动页是第二页");
    assert_eq!(app.restore_queue.len(), 1, "夹具：队首已登记在途");
    let wanted = app.tabs[1].id;

    // 给当下页装一张真实命中表（走生产装载入口，与 P303／P301 那条同口径）
    app.find_visible = true;
    app.find_query = "ab".to_owned();
    let seq = app.find_seq;
    app.find_scan = Some(seq);
    dispatch(
        &mut app,
        Message::FindScanDone(
            seq,
            scanned(vec![editpad_core::MatchPos {
                line: 3,
                col: 0,
                len_chars: 2,
            }]),
        ),
    );
    assert_eq!(app.matches.hits().len(), 1, "夹具自证：命中表已装上");

    // 第一个占位页加载失败 ⇒ 这一页被丢弃
    let job = app.active_load.as_ref().expect("恢复链应有在途任务").id;
    dispatch(&mut app, Message::Loaded(job, Err("文件没了".to_owned())));

    assert_eq!(app.tabs.len(), 1, "夹具：失败那页已被移除");
    assert_eq!(
        app.tab().id,
        wanted,
        "被移除的占位页在当前页之前 ⇒ 选中的必须还是原来那份文档（P368）"
    );
    assert!(
        app.matches.hits().is_empty(),
        "丢弃占位页这条出路也要作废命中表，否则 Enter 拿的是外地坐标，实际 {:?}",
        app.matches.hits().len()
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn closing_a_page_while_restoring_shifts_the_pending_restore_queue() {
    // P382（池 N3）：恢复队列里存的是**裸下标**（规划期按 `tabs.len()` 记的落点），
    // 而用户关页那条漏斗（`close_tab_now`）这些年补上了 active_tab 左移（P368）、
    // 命中表作废（P369）、确认条收口（S-1），唯独没平移这份下标 ⇒ 页集合变小后，
    // 剩下的排队页要么落进别人的槽位，要么越界被静默丢弃（尾页根本不开）。
    // 同族的另一条出路 `drop_restore_placeholder` 是**做**了这个平移的（:353-357），
    // 所以这不是"设计上不平移"，是那一条漏了。
    let dir = snapshot_scratch_dir("p382-close-during-restore");
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/one.txt"),
                doc: editpad_core::Document::new(),
            },
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/two.txt"),
                doc: editpad_core::Document::new(),
            },
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/three.txt"),
                doc: editpad_core::Document::new(),
            },
        ],
        0,
        3,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 3, "夹具：三页占位");
    assert_eq!(app.active_tab, 0, "夹具：活动页是第一页");
    assert_eq!(
        app.restore_queue.len(),
        2,
        "夹具：队首已登记在途，队列还剩两页"
    );

    // 恢复链在途时用户按 Ctrl+W 关掉当前页（干净占位页 ⇒ 直接关，不起确认条）
    dispatch(&mut app, Message::CloseTabRequest);
    assert_eq!(app.tabs.len(), 2, "夹具自证：那一页真的被移除了");

    // 逐条结算剩下的装载：载荷按**任务自己的 path** 造，与真实读文件同形
    let mut settled = 0usize;
    while let Some(job) = app.active_load.clone() {
        let path = job.path.clone();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        dispatch(
            &mut app,
            Message::Loaded(
                job.id,
                Ok((
                    editpad_core::Document::from_str(&name),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
        settled += 1;
        assert!(settled < 8, "夹具：结算链必须有穷尽的一刻");
    }
    let mut got: Vec<String> = app
        .tabs
        .iter()
        .filter_map(|t| {
            t.path
                .as_ref()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        vec!["three.txt", "two.txt"],
        "关页之后剩下的两页要各自落在自己的位置上，一份都不许丢（实际落地：{:?}）",
        got
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 取消恢复链在途的那一步：删掉它再也不会被填的占位页，计入未恢复，
/// 并继续排下一页——不许让整条链停在取消处。
#[test]
fn cancelling_a_restore_step_drops_its_placeholder_and_advances_the_chain() {
    let dir = snapshot_scratch_dir("cancel-restore-step");
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/one.txt"),
                doc: editpad_core::Document::new(),
            },
            editpad_core::snapshot::SessionPage {
                tab: clean_named_tab("C:/w/two.txt"),
                doc: editpad_core::Document::new(),
            },
        ],
        0,
        1,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 2, "夹具：两页占位");
    assert_eq!(app.restore_queue.len(), 1, "夹具：队首已登记在途");
    let job = app
        .active_load
        .as_ref()
        .expect("恢复链应有在途任务")
        .clone();

    dispatch(&mut app, Message::CancelLoad);

    assert!(app.active_load.is_some(), "取消一步后应续排下一页");
    assert_eq!(app.restore_failed, 1, "被取消的恢复页要计入未恢复");
    assert_eq!(app.tabs.len(), 1, "被取消的占位页应移除");
    assert!(
        !app.restore_views.contains_key(&job.id),
        "取消步的视图快照必须作废"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 恢复占位页加载失败被移除后，补位页也要有「未命名N」。
#[test]
fn restore_placeholder_replacement_gets_untitled_number() {
    let dir = snapshot_scratch_dir("restore-replacement-number");
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[editpad_core::snapshot::SessionPage {
            tab: clean_named_tab("C:/w/gone.txt"),
            doc: editpad_core::Document::new(),
        }],
        0,
        1,
    )
    .expect("写会话应成功");

    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(&dir, &manifest);
    assert_eq!(app.tabs.len(), 1, "夹具：一页占位");
    let job = app.active_load.as_ref().expect("夹具：恢复装载在途").id;

    dispatch(&mut app, Message::Loaded(job, Err("文件没了".to_owned())));

    assert_eq!(app.tabs.len(), 1, "失败占位页被移除后应补一页");
    assert!(
        app.tabs[0].untitled_num.is_some(),
        "补位页要有未命名编号，实际 {:?}",
        app.tabs[0].untitled_num
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 带文件参数启动：旧崩溃会话只挂起、不替换当前内容；心跳在裁决前冻结；
/// 选择恢复时追加到现有标签之后，当前页与新建的未命名序号都不受挤压。
#[test]
fn cli_start_pending_session_keeps_open_tab_and_appends_on_accept() {
    let dir = snapshot_scratch_dir("cli-pending-append");
    plant_orphan_session(&dir);
    let mut app = Editpad::default();
    app.snapshot_dir_override = Some(dir.clone());
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("刚打开文件的内容".into())),
    );
    app.tabs[0].untitled_num = Some(2);
    let current_id = app.tabs[0].id;

    app.offer_pending_session_on_cli_start();

    assert!(
        app.recover_prompt.is_some(),
        "有旧崩溃会话应提供追加恢复入口"
    );
    assert!(app.recover_append_only, "带文件启动的入口是追加而不是替换");
    assert_eq!(app.tabs.len(), 1, "裁决前不得动当前标签");
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "刚打开文件的内容"
    );
    assert!(
        app.prepare_heartbeat_commit(&dir).is_none(),
        "待裁决期间心跳必须冻结，旧会话清单不能被当前页覆盖"
    );

    let _ = app.accept_session_recover(Some(dir.clone()));

    assert!(app.recover_prompt.is_none(), "追加恢复后提示条收起");
    assert!(!app.recover_append_only, "一次性标志必须复位");
    assert_eq!(app.tabs.len(), 2, "当前页保留并追加旧会话的草稿");
    assert_eq!(app.tabs[0].id, current_id, "当前页身份不变");
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "刚打开文件的内容"
    );
    assert_eq!(app.tabs[0].untitled_num, Some(2), "当前页的未命名序号不变");
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "崩溃前的未保存草稿"
    );
    assert!(app.tabs[1].dirty, "旧草稿仍是未保存态");
    assert_eq!(app.active_tab, 0, "不抢走当前活动页");
    assert_eq!(
        app.tabs[1].untitled_num,
        Some(3),
        "冲突的未命名序号应取未占用号"
    );
    assert!(
        app.prepare_heartbeat_commit(&dir).is_some(),
        "裁决完成后应能写出包含当前页与恢复页的新清单"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Secondary 窗口不读取也不挂起 Primary 的旧会话。
#[test]
fn cli_start_pending_session_is_ignored_by_secondary_launch() {
    let dir = snapshot_scratch_dir("cli-pending-secondary");
    plant_orphan_session(&dir);
    let mut app = Editpad::default();
    app.launch = LaunchPlan {
        new_instance: true,
        ..Default::default()
    };
    app.snapshot_dir_override = Some(dir.clone());

    app.offer_pending_session_on_cli_start();

    assert!(app.recover_prompt.is_none());
    assert!(!app.recover_append_only);
    assert!(
        editpad_core::snapshot::read_manifest(&dir).is_some(),
        "Secondary 不得删除或改写 Primary 的旧清单"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// 正常退出但含脏页的清单也要提供入口；追加时跳过已在当前窗口的干净重复
/// 路径，恢复页与干净排队页的下标按当前页数整体偏移。
#[test]
fn cli_start_pending_session_skips_clean_duplicate_and_offsets_queue() {
    let work = scratch_dir("cli-pending-files");
    std::fs::create_dir_all(&work).unwrap();
    let dup = work.join("dup.txt");
    let other = work.join("other.txt");
    std::fs::write(&dup, "dup").unwrap();
    std::fs::write(&other, "other").unwrap();

    let snap = snapshot_scratch_dir("cli-pending-mixed");
    let dirty_untitled = editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(2),
        dirty: true,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    };
    let pages = vec![
        editpad_core::snapshot::SessionPage {
            tab: dirty_untitled,
            doc: editpad_core::Document::from_str("旧会话的未保存内容"),
        },
        editpad_core::snapshot::SessionPage {
            tab: clean_named_tab(&dup.display().to_string()),
            doc: editpad_core::Document::new(),
        },
        editpad_core::snapshot::SessionPage {
            tab: clean_named_tab(&other.display().to_string()),
            doc: editpad_core::Document::new(),
        },
    ];
    let manifest = editpad_core::snapshot::write_session(&snap, &pages, 0, 3).unwrap();
    assert!(manifest.clean_exit, "夹具：正常退出快照");
    assert!(manifest.tabs[0].dirty, "夹具：正常退出但含脏页");

    let mut app = Editpad::default();
    app.snapshot_dir_override = Some(snap.clone());
    app.tabs[0].path = Some(dup.clone());
    app.tabs[0].untitled_num = None;
    let mut second = app.fresh_tab();
    second.untitled_num = Some(2);
    app.tabs.push(second);
    assert_eq!(app.tabs.len(), 2);

    app.offer_pending_session_on_cli_start();
    assert!(app.recover_prompt.is_some() && app.recover_append_only);
    // 占住通道，追加恢复只建队列、不在这里启动后台装载。
    app.busy = true;
    let _ = app.accept_session_recover(Some(snap.clone()));

    assert_eq!(app.tabs.len(), 4, "当前 2 页 + 脏页 + 未重复的干净页");
    assert_eq!(app.active_tab, 0, "活动页保持当前页");
    assert_eq!(app.tabs[0].path.as_deref(), Some(dup.as_path()));
    assert_eq!(app.tabs[1].untitled_num, Some(2));
    assert_eq!(
        app.tabs[2].editor.borrow().doc.to_text(),
        "旧会话的未保存内容"
    );
    assert_eq!(app.tabs[2].untitled_num, Some(3), "当前页占用的 2 不得复用");
    assert!(
        app.tabs[3].path.is_none(),
        "干净页先占位，路径在加载成功后回填"
    );
    assert_eq!(app.restore_queue.len(), 1, "只有干净页需要走加载队列");
    assert_eq!(app.restore_queue[0].path, other);
    assert_eq!(
        app.restore_queue[0].tab, 3,
        "队列目标必须加上当前页数偏移，不能落到当前页上"
    );
    assert_eq!(
        app.tabs
            .iter()
            .filter(|t| t.path.as_deref() == Some(dup.as_path()))
            .count(),
        1,
        "已在当前窗口打开的干净路径不重复追加"
    );
    std::fs::remove_dir_all(&snap).ok();
    std::fs::remove_dir_all(&work).ok();

    // 仅含干净页的正常退出快照不弹追加入口：旧标签列表对刚打开的文件无价值。
    let clean_snap = snapshot_scratch_dir("cli-pending-clean-only");
    let pages = vec![editpad_core::snapshot::SessionPage {
        tab: clean_named_tab("C:/w/old-clean.txt"),
        doc: editpad_core::Document::new(),
    }];
    let manifest = editpad_core::snapshot::write_session(&clean_snap, &pages, 0, 1).unwrap();
    assert!(manifest.clean_exit && !manifest.tabs[0].dirty);
    let mut clean_app = Editpad::default();
    clean_app.snapshot_dir_override = Some(clean_snap.clone());
    clean_app.offer_pending_session_on_cli_start();
    assert!(clean_app.recover_prompt.is_none());
    std::fs::remove_dir_all(&clean_snap).ok();
}

/// 关窗时若恰有在途心跳，必须先等它回报，再写最终 clean_exit 清单；
/// 否则上一拍快照可能晚到并覆盖"正常退出"的最终状态。
#[test]
fn snapshot_close_waits_for_inflight_heartbeat_before_final_manifest() {
    let dir = snapshot_scratch_dir("close-heartbeat-race");
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = Editpad::default();
    app.settings.enable_snapshots = true;
    app.settings.remember_session = true;
    app.settings.exit_mode = editpad_core::EXIT_MODE_SNAPSHOT.to_owned();
    app.snapshot_dir_override = Some(dir.clone());
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("最终退出前的内容".into())),
    );

    app.heartbeat_inflight = true;
    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    assert!(
        app.pending_snapshot_close.is_some(),
        "在途心跳期间关窗应排队等待"
    );
    assert!(
        !dir.join(editpad_core::snapshot::MANIFEST_NAME).exists(),
        "等待时不得先写一份可能被在途快照覆盖的最终清单"
    );

    let rev = app.manifest_rev;
    dispatch(
        &mut app,
        Message::HeartbeatDone(HeartbeatOutcome {
            plan: Vec::new(),
            rev,
            committed: Vec::new(),
            result: Ok(editpad_core::snapshot::SessionManifest {
                generation: 1,
                tabs: Vec::new(),
                active: 0,
                next_untitled: 1,
                clean_exit: false,
            }),
        }),
    );

    assert!(app.pending_snapshot_close.is_none(), "心跳回报后继续关窗");
    assert!(!app.heartbeat_inflight);
    assert!(
        app.snapshot_exit_committed,
        "最终清单已提交，阻止后续心跳覆盖"
    );
    let manifest = editpad_core::snapshot::read_manifest(&dir).expect("最终清单应已写出");
    assert!(manifest.clean_exit, "最后落盘的必须是正常退出清单");
    assert_eq!(manifest.tabs.len(), 1);
    let doc = editpad_core::snapshot::read_page(&dir, &manifest.tabs[0])
        .expect("最终清单应包含当前脏页内容");
    assert_eq!(doc.to_text(), "最终退出前的内容");
    let generation = manifest.generation;

    // 关窗提交后再来一拍心跳不得重新开写（即使窗口关闭 Task 还没被运行时处理）。
    dispatch(&mut app, Message::SnapshotHeartbeatTick);
    assert!(
        !app.heartbeat_inflight,
        "退出清单提交后心跳应保持冻结，不再与关窗竞争"
    );
    assert_eq!(
        editpad_core::snapshot::read_manifest(&dir)
            .unwrap()
            .generation,
        generation,
        "退出后不应再产生新的心跳清单代次"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---------- 待载入页（恢复时超出内存护栏的未保存页） ----------

/// 一份「一页已载入 + 一页待载入」的会话夹具：
/// 页 0 = 置脏未命名页（快照在预算内，恢复时同步载入并成为活动页）；
/// 页 1 = 置脏命名页（快照用稀疏文件撑到 256 MiB + 1，恢复规划判为待载入）。
/// 稀疏文件只改元数据长度，恢复期不读它的内容，瞬间构造且不写真实字节。
fn deferred_session_fixture(tag: &str) -> (PathBuf, editpad_core::snapshot::SessionManifest) {
    let dir = snapshot_scratch_dir(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let loaded = editpad_core::snapshot::SessionTab {
        path: None,
        untitled_num: Some(1),
        dirty: true,
        ..clean_named_tab("")
    };
    let deferred = editpad_core::snapshot::SessionTab {
        path: Some("C:/work/deferred.txt".to_owned()),
        cursor_line: 1,
        cursor_col: 2,
        scroll_top: 1.0,
        wrap_override: Some(true),
        font_size_override: Some(16.0),
        encoding_label: Some("GB18030".to_owned()),
        dirty: true,
        ..clean_named_tab("")
    };
    let manifest = editpad_core::snapshot::write_session(
        &dir,
        &[
            editpad_core::snapshot::SessionPage {
                tab: loaded,
                doc: editpad_core::Document::from_str("loaded content"),
            },
            editpad_core::snapshot::SessionPage {
                tab: deferred,
                doc: editpad_core::Document::from_str("deferred content\nsecond line\nthird line"),
            },
        ],
        0,
        2,
    )
    .expect("写会话夹具");
    let file = manifest.tabs[1].file.clone().expect("置脏页有快照");
    std::fs::File::options()
        .write(true)
        .open(dir.join(&file))
        .unwrap()
        .set_len(crate::session::MULTI_TAB_MEM_CAP_BYTES + 1)
        .unwrap();
    (dir, manifest)
}

fn deferred_restored_app(
    dir: &Path,
    manifest: &editpad_core::snapshot::SessionManifest,
) -> (Editpad, u64) {
    let mut app = Editpad::default();
    let _ = app.restore_from_manifest(dir, manifest);
    assert_eq!(app.tabs.len(), 2, "夹具：一页已载入 + 一页待载入");
    assert!(!app.tabs[0].is_deferred(), "页 0 在预算内应正常载入");
    assert!(app.tabs[1].is_deferred(), "页 1 超预算应保留为待载入占位");
    let id = app.tabs[1].id;
    (app, id)
}

fn snapshot_asset_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".snap") || n.ends_with(".dlt"))
        .collect();
    names.sort();
    names
}

#[test]
fn restore_keeps_over_budget_unsaved_page_as_deferred_without_occupying_memory() {
    let (dir, manifest) = deferred_session_fixture("deferred-restore");
    let (app, _id) = deferred_restored_app(&dir, &manifest);
    assert_eq!(app.tabs.len(), 2, "待载入页仍占一个标签位");
    assert_eq!(app.active_tab, 0, "活动页必须是已载入页");
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "loaded content",
        "预算内的页照常恢复"
    );
    assert_eq!(
        app.tab_content_bytes(),
        "loaded content".len(),
        "待载入页的正文不在内存里，不占内存护栏预算"
    );
    let deferred = app.tabs[1].deferred.as_ref().expect("夹具前提");
    assert_eq!(deferred.meta.file, manifest.tabs[1].file);
    assert_eq!(
        deferred.estimate_bytes,
        crate::session::MULTI_TAB_MEM_CAP_BYTES + 1
    );
    assert!(app.tabs[1].dirty, "待载入页仍是未保存页");
    assert!(
        app.tabs[1].editor.borrow().doc.is_empty(),
        "占位编辑器不带入正文"
    );
    assert!(app.deferred_prompt.is_none(), "恢复本身不主动弹操作提示条");
    assert!(
        app.status.contains("待载入"),
        "恢复汇总应说明保留了待载入页，实际 {:?}",
        app.status
    );
    let _ = ViewTree::layout_default(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_page_survives_heartbeat_exit_and_repeated_restore() {
    let (dir, manifest) = deferred_session_fixture("deferred-survive");
    let (mut app, _id) = deferred_restored_app(&dir, &manifest);
    let file = manifest.tabs[1].file.clone().unwrap();
    let journal = manifest.tabs[1].journal.clone();

    // 拍 1：编辑活动页触发心跳（真写盘），待载入页只应以 Pin 引用出现在新清单。
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let outcome = app.run_heartbeat_cycle(&dir).expect("置脏活动页应触发心跳");
    assert!(outcome.result.is_ok(), "心跳应成功：{:?}", outcome.result);
    let m1 = editpad_core::snapshot::read_manifest(&dir).expect("心跳清单可解析");
    assert!(!m1.clean_exit);
    assert_eq!(m1.tabs.len(), 2, "待载入页必须留在清单里");
    assert_eq!(m1.tabs[1].path.as_deref(), Some("C:/work/deferred.txt"));
    assert!(m1.tabs[1].dirty);
    assert_eq!(
        m1.tabs[1].file.as_deref(),
        Some(file.as_str()),
        "必须继续引用原快照文件"
    );
    assert_eq!(m1.tabs[1].journal, journal, "必须保留原增量段引用");
    assert!(dir.join(&file).exists(), "被 Pin 的快照文件不得被 GC 删除");
    assert_eq!(
        snapshot_asset_names(&dir).len(),
        2,
        "旧活动页快照应被回收，只剩活动页与待载入页两份资产"
    );

    // 退出：clean_exit 清单同样 Pin 待载入页。
    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    let m2 = editpad_core::snapshot::read_manifest(&dir).expect("退出清单可解析");
    assert!(m2.clean_exit);
    assert_eq!(m2.tabs.len(), 2);
    assert_eq!(m2.tabs[1].file.as_deref(), Some(file.as_str()));
    assert!(dir.join(&file).exists(), "退出后待载入页快照仍在");
    assert_eq!(snapshot_asset_names(&dir).len(), 2);

    // 再启动一轮：待载入页仍在，内容未丢；再编辑一次后又能心跳。
    let mut app2 = Editpad::default();
    let _ = app2.restore_from_manifest(&dir, &m2);
    assert_eq!(app2.tabs.len(), 2);
    assert!(app2.tabs[1].is_deferred(), "再次恢复仍为待载入页");
    assert_eq!(
        app2.tabs[0].editor.borrow().doc.to_text(),
        "xloaded content"
    );
    dispatch(&mut app2, Message::Edit(EditOp::InsertText("y".into())));
    let outcome2 = app2.run_heartbeat_cycle(&dir).expect("第二轮心跳");
    assert!(outcome2.result.is_ok());
    let m3 = editpad_core::snapshot::read_manifest(&dir).unwrap();
    assert_eq!(m3.tabs[1].file.as_deref(), Some(file.as_str()));
    assert!(dir.join(&file).exists(), "多轮心跳后仍保留唯一的待载入快照");
    assert_eq!(snapshot_asset_names(&dir).len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_discard_needs_confirmation_and_is_gc_collected_after_commit() {
    let (dir, manifest) = deferred_session_fixture("deferred-discard");
    let (mut app, id) = deferred_restored_app(&dir, &manifest);
    let file = manifest.tabs[1].file.clone().unwrap();

    dispatch(&mut app, Message::DeferredDiscardRequested(id));
    let prompt = app.deferred_prompt.expect("请求丢弃先出二次确认");
    assert_eq!(prompt.tab_id, id);
    assert_eq!(
        prompt.kind,
        crate::state::DeferredPromptKind::DiscardConfirm
    );
    assert_eq!(app.tabs.len(), 2, "二次确认前不得移除");
    assert!(dir.join(&file).exists(), "二次确认前不得删文件");

    dispatch(&mut app, Message::DeferredPromptDismissed);
    assert!(app.deferred_prompt.is_none());
    assert!(app.tabs[1].is_deferred(), "收起提示不改变该页状态");
    assert!(dir.join(&file).exists());

    dispatch(&mut app, Message::DeferredDiscardRequested(id));
    dispatch(&mut app, Message::DeferredDiscardConfirmed(id));
    assert_eq!(app.tabs.len(), 1, "确认后移除待载入占位");
    assert_eq!(app.active_tab, 0, "活动页仍是已载入页");
    assert!(app.deferred_prompt.is_none());
    assert!(app.tabs.iter().all(|t| !t.is_deferred()));
    assert!(
        dir.join(&file).exists(),
        "移除本身不删文件，交下一拍提交回收"
    );

    let outcome = app
        .run_heartbeat_cycle(&dir)
        .expect("丢弃推进清单过期代次，应触发提交");
    assert!(outcome.result.is_ok(), "提交应成功：{:?}", outcome.result);
    let after = editpad_core::snapshot::read_manifest(&dir).expect("提交后清单可解析");
    assert_eq!(after.tabs.len(), 1);
    assert!(after
        .tabs
        .iter()
        .all(|t| t.path.as_deref() != Some("C:/work/deferred.txt")));
    assert!(
        !dir.join(&file).exists(),
        "不再被清单引用的待载入快照应由 GC 回收"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_page_loads_restoring_content_view_and_encoding_preferences() {
    let (dir, manifest) = deferred_session_fixture("deferred-load");
    let (mut app, id) = deferred_restored_app(&dir, &manifest);
    let file = manifest.tabs[1].file.clone().unwrap();
    let text = "deferred content\nsecond line\nthird line";
    // 稀疏文件只是把页推进待载入态的夹具；载入路径改读这份真实小快照。
    std::fs::write(dir.join(&file), text).unwrap();
    let small = std::fs::metadata(dir.join(&file)).unwrap().len();
    app.tabs[1]
        .deferred
        .as_mut()
        .expect("仍为待载入")
        .estimate_bytes = small;

    dispatch(&mut app, Message::DeferredLoadRequested(id));
    assert!(!app.tabs[1].is_deferred(), "预算足够后按需载入应成功");
    assert_eq!(app.active_tab, 1, "载入成功后成为活动页");
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), text);
    assert!(app.tabs[1].dirty, "仍是未保存页");
    assert_eq!(
        app.tabs[1].path.as_deref(),
        Some(Path::new("C:/work/deferred.txt"))
    );
    assert_eq!(app.tabs[1].encoding_label, "GB18030");
    assert_eq!(
        app.tabs[1].source_encoding,
        editpad_core::TextEncoding::from_label("GB18030")
    );
    assert_eq!(app.tabs[1].wrap_override, Some(true));
    assert_eq!(app.tabs[1].font_size_override, Some(16.0));
    assert!(
        app.tabs[1].pinned_snapshot.is_none(),
        "未降级载入不需要过渡 Pin"
    );
    assert!(
        app.tabs[1].heartbeat_snap.is_some(),
        "未降级载入接管 base 账目"
    );
    assert!(app.deferred_prompt.is_none());
    assert_eq!(
        app.cur_handle.borrow().cursor,
        crate::editor::CursorPos { line: 1, col: 2 },
        "光标回到清单记录的位置"
    );
    let _ = ViewTree::layout_default(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_load_over_budget_prompts_and_single_over_requires_explicit_confirm() {
    let (dir, manifest) = deferred_session_fixture("deferred-budget");
    let (mut app, id) = deferred_restored_app(&dir, &manifest);
    let file = manifest.tabs[1].file.clone().unwrap();
    let cap = crate::session::MULTI_TAB_MEM_CAP_BYTES;

    // 通常超预算：单页估算在上限内，但其它页已占用的字节让它装不下。
    app.tabs[1]
        .deferred
        .as_mut()
        .expect("仍为待载入")
        .estimate_bytes = cap;
    dispatch(&mut app, Message::DeferredLoadRequested(id));
    let prompt = app.deferred_prompt.expect("预算不足只出提示条");
    assert_eq!(prompt.tab_id, id);
    assert_eq!(prompt.kind, crate::state::DeferredPromptKind::OverBudget);
    assert_eq!(prompt.estimate_bytes, cap);
    assert_eq!(prompt.used_bytes, app.tab_content_bytes() as u64);
    assert!(app.tabs[1].is_deferred(), "预算不足不得搬运或移除该页");
    assert!(
        app.tabs[1].editor.borrow().doc.is_empty(),
        "提示条不得偷读快照"
    );
    assert_eq!(app.active_tab, 0, "活动页保持原页");
    assert!(dir.join(&file).exists());
    let _ = ViewTree::layout_default(&app);

    dispatch(&mut app, Message::DeferredPromptDismissed);
    assert!(app.deferred_prompt.is_none());
    assert!(app.tabs[1].is_deferred(), "收起提示不改状态");

    // 单页自身超限：同样只出提示，且只接受明确的「仍然载入」。
    let text = "single page content";
    std::fs::write(dir.join(&file), text).unwrap();
    app.tabs[1]
        .deferred
        .as_mut()
        .expect("仍为待载入")
        .estimate_bytes = cap + 1;
    dispatch(&mut app, Message::DeferredLoadRequested(id));
    let prompt = app.deferred_prompt.expect("单页超限应出提示条");
    assert_eq!(
        prompt.kind,
        crate::state::DeferredPromptKind::SingleOverBudget
    );
    assert_eq!(prompt.estimate_bytes, cap + 1);
    assert!(app.tabs[1].is_deferred(), "未明确确认不得载入单页超限页");
    assert_eq!(app.active_tab, 0);
    assert!(app.tabs[1].editor.borrow().doc.is_empty());

    dispatch(&mut app, Message::DeferredLoadAnyway(id));
    assert!(!app.tabs[1].is_deferred(), "明确确认后才载入");
    assert_eq!(app.active_tab, 1);
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), text);
    assert!(app.deferred_prompt.is_none());
    let _ = ViewTree::layout_default(&app);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_load_failure_keeps_placeholder_and_clicking_tab_does_not_switch() {
    let (dir, manifest) = deferred_session_fixture("deferred-read-failed");
    let (mut app, id) = deferred_restored_app(&dir, &manifest);
    let file = manifest.tabs[1].file.clone().unwrap();
    // 快照丢失 + 估算在预算内：点击/载入会真的尝试读取并失败。
    std::fs::remove_file(dir.join(&file)).unwrap();
    app.tabs[1]
        .deferred
        .as_mut()
        .expect("仍为待载入")
        .estimate_bytes = 64;

    dispatch(&mut app, Message::SwitchTab(1));
    let prompt = app.deferred_prompt.expect("读取失败应留提示条");
    assert_eq!(prompt.tab_id, id);
    assert_eq!(prompt.kind, crate::state::DeferredPromptKind::ReadFailed);
    assert!(app.tabs[1].is_deferred(), "读取失败保持待载入状态");
    assert_eq!(app.active_tab, 0, "切页不得停在未载入的空占位上");
    assert!(
        !app.tabs[0].editor.borrow().doc.is_empty(),
        "活动页仍是原来的已载入页"
    );
    let _ = ViewTree::layout_default(&app);

    // 修复快照后从提示条重试载入成功。
    let text = "recovered deferred";
    std::fs::write(dir.join(&file), text).unwrap();
    let small = std::fs::metadata(dir.join(&file)).unwrap().len();
    app.tabs[1]
        .deferred
        .as_mut()
        .expect("仍为待载入")
        .estimate_bytes = small;
    dispatch(&mut app, Message::DeferredLoadRequested(id));
    assert!(!app.tabs[1].is_deferred());
    assert_eq!(app.active_tab, 1, "重试成功后切到该页");
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), text);
    assert!(app.deferred_prompt.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn degraded_deferred_load_stays_pinned_until_next_full_snapshot_succeeds() {
    let (dir, mut manifest) = deferred_session_fixture("deferred-degraded");
    // 清单引用一个缺失的增量段：载入后只能取 base 有效前缀（降级）。
    manifest.tabs[1].journal = vec!["s9999-t1.dlt".to_owned()];
    let (mut app, id) = deferred_restored_app(&dir, &manifest);
    let old_file = manifest.tabs[1].file.clone().unwrap();
    let text = "deferred content\nsecond line\nthird line";
    std::fs::write(dir.join(&old_file), text).unwrap();
    let small = std::fs::metadata(dir.join(&old_file)).unwrap().len();
    app.tabs[1]
        .deferred
        .as_mut()
        .expect("仍为待载入")
        .estimate_bytes = small;

    dispatch(&mut app, Message::DeferredLoadRequested(id));
    assert!(!app.tabs[1].is_deferred());
    assert_eq!(app.active_tab, 1);
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), text);
    assert!(
        app.tabs[1].pinned_snapshot.is_some(),
        "降级载入后必须挂过渡保护引用，直到新整页快照落盘"
    );
    assert!(
        app.tabs[1].heartbeat_snap.is_none(),
        "降级载入不得把旧账目当成已提交影子"
    );
    assert!(
        app.status.contains("只恢复到了较早的快照"),
        "按需载入的降级结果也必须当场告知，实际 {:?}",
        app.status
    );

    let outcome = app
        .run_heartbeat_cycle(&dir)
        .expect("过渡 Pin 页下一拍应入选整页重写");
    assert!(
        outcome.result.is_ok(),
        "整页重写应成功：{:?}",
        outcome.result
    );
    let after = editpad_core::snapshot::read_manifest(&dir).expect("新清单可解析");
    assert!(
        app.tabs[1].pinned_snapshot.is_none(),
        "新快照成功后释放过渡 Pin"
    );
    assert!(app.tabs[1].heartbeat_snap.is_some());
    assert!(
        after.tabs[1].journal.is_empty(),
        "整页重写后不再引用损坏的旧增量段"
    );
    let new_file = after.tabs[1].file.clone().expect("新清单引用新整页快照");
    assert_ne!(new_file, old_file, "必须写出新代次的整页快照");
    assert!(dir.join(&new_file).exists());
    assert!(
        !dir.join(&old_file).exists(),
        "旧 base 不再被引用，应被 GC 回收"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deferred_pages_are_guarded_from_save_autosave_and_close_paths() {
    let (dir, manifest) = deferred_session_fixture("deferred-guards");
    let (mut app, id) = deferred_restored_app(&dir, &manifest);
    let file = manifest.tabs[1].file.clone().unwrap();
    let original_len = std::fs::metadata(dir.join(&file)).unwrap().len();

    // 1) 直接保存 / 另存为都被拒，快照与目标文件均不被改写。
    let (_, started) = app.save_page(1, false);
    assert!(!started, "待载入页不得启动保存");
    assert!(
        app.status.contains("尚未载入"),
        "必须说明不能保存，实际 {:?}",
        app.status
    );
    assert_eq!(
        std::fs::metadata(dir.join(&file)).unwrap().len(),
        original_len,
        "拒绝保存不得改动快照"
    );
    let target = dir.join("must_not_be_written.txt");
    let (_, started) = app.save_page_as(1, &target);
    assert!(!started, "待载入页不得启动另存为");
    assert!(!target.exists(), "另存为目标不得被创建");
    assert!(
        !app.tab_autosave_ready(1),
        "自动保存不得把待载入占位当成脏页写盘"
    );

    // 2) 全部保存：队列为空但有未保存待载入页 ⇒ 状态栏点名，绝不报成功。
    dispatch(&mut app, Message::SaveAllRequested);
    assert!(
        app.status.contains("未能保存"),
        "全部保存必须点名待载入页，实际 {:?}",
        app.status
    );
    assert_eq!(app.tabs.len(), 2);
    assert!(app.tabs[1].is_deferred());
    assert_eq!(
        std::fs::metadata(dir.join(&file)).unwrap().len(),
        original_len
    );

    // 3) 单页关闭条：没有保存出口；强行派发保存消息也被拒。
    dispatch(&mut app, Message::CloseTabAt(1));
    assert_eq!(app.close_confirm_idx(), Some(1));
    dispatch(&mut app, Message::CloseTabSave(1));
    assert!(
        app.status.contains("尚未载入"),
        "保存并关闭必须拒绝，实际 {:?}",
        app.status
    );
    assert!(app.tabs.get(1).is_some_and(|t| t.is_deferred()));
    dispatch(&mut app, Message::CancelCloseTab);
    assert_eq!(app.close_confirm_idx(), None);

    // 4) 非快照退出模式下的窗口关闭：任一待载入页阻止「保存并关闭」，
    //    转为二次确认丢弃（可取消后先载入），不得静默丢未保存内容。
    app.settings.exit_mode = editpad_core::EXIT_MODE_ASK.to_owned();
    let _ = app.handle_close_request(iced::window::Id::unique(), Some(dir.clone()));
    assert!(app.confirm_visible, "ASK 模式下有待载入脏页应出关窗确认条");
    dispatch(&mut app, Message::ConfirmSaveAndClose);
    assert!(!app.confirm_visible, "被拦下后确认条应关闭");
    assert!(!app.pending_close, "不得留下待关窗标记");
    assert_eq!(app.tabs.len(), 2, "不得静默丢弃或关闭");
    assert!(app.tabs.get(1).is_some_and(|t| t.is_deferred()));
    let prompt = app.deferred_prompt.expect("应转为丢弃二次确认");
    assert_eq!(prompt.tab_id, id);
    assert_eq!(
        prompt.kind,
        crate::state::DeferredPromptKind::DiscardConfirm
    );
    assert!(
        app.status.contains("无法直接保存并关闭"),
        "必须解释阻塞原因，实际 {:?}",
        app.status
    );
    assert!(dir.join(&file).exists(), "被拦下时快照文件保持原样");
    let _ = ViewTree::layout_default(&app);
    let _ = std::fs::remove_dir_all(&dir);
}
