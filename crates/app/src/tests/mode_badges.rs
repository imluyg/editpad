use super::*;
use crate::view::SnapshotProtection;
use editpad_core::{Document, Key, Lang};

fn badge_texts(app: &Editpad) -> Vec<&'static str> {
    app.status_mode_badges()
}

#[test]
fn mode_badges_persist_after_edits_and_follow_the_active_page() {
    let mut app = loaded_txt_app();
    assert!(badge_texts(&app).is_empty(), "默认页没有任何编辑模式徽标");

    dispatch(&mut app, Message::ToggleOverwrite);
    assert_eq!(
        badge_texts(&app),
        vec![Key::StatusOverwriteBadge.text(Lang::ZhCn)]
    );
    // 后续编辑会清掉瞬时状态文字（防误报/进度等），但覆写模式仍然生效，
    // 所以徽标必须继续在场，不能跟着 status 一起消失。
    dispatch(&mut app, Message::Edit(EditOp::InsertText("X".into())));
    assert!(app.cur_handle.borrow().overwrite);
    assert!(
        app.status.is_empty(),
        "夹具自证：瞬时状态文字已消失，此时仍能靠常驻徽标识别覆写模式；实得 {:?}",
        app.status
    );
    assert_eq!(
        badge_texts(&app),
        vec![Key::StatusOverwriteBadge.text(Lang::ZhCn)],
        "输入后仍应看到覆写徽标"
    );

    dispatch(&mut app, Message::ToggleMonitorFile);
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(app.tab().monitor && app.cur_handle.borrow().read_only);
    let all = vec![
        Key::StatusOverwriteBadge.text(Lang::ZhCn),
        Key::StatusReadOnlyBadge.text(Lang::ZhCn),
        Key::StatusMonitorBadge.text(Lang::ZhCn),
    ];
    assert_eq!(badge_texts(&app), all);
    // 另一个动作接管瞬时状态文字后，三个模式徽标仍常驻。
    // 用复制路径（返回的剪贴板 Task 在测试里被丢弃，不会动系统剪贴板）；
    // 不要在有路径页上派发 OpenContainingFolder——它会真的拉起 Explorer。
    dispatch(&mut app, Message::CopyFilePath(None));
    assert!(!app.status.is_empty());
    assert_eq!(badge_texts(&app), all);

    dispatch(&mut app, Message::NewTab);
    assert!(
        badge_texts(&app).is_empty(),
        "新页是独立的插入/可写/未监视状态"
    );
    dispatch(&mut app, Message::SwitchTab(0));
    assert_eq!(badge_texts(&app), all, "切回原页时三个模式仍按原页展示");
}

#[cfg(windows)]
#[test]
fn revealing_in_explorer_is_inert_in_test_builds() {
    let (mut app, path) = loaded_real_file_app("reveal-inert-existing-target");
    dispatch(&mut app, Message::OpenContainingFolder);
    assert_eq!(app.status, app.t(Key::StRevealedInExplorer));
    assert!(!app.status_is_error);
    let _ = std::fs::remove_file(&path);
}

/// 命名页指向的文件在打开后已被删除/移走时，旧实现仍 spawn 一个
/// `explorer /select,<已不存在路径>` 并报「已在资源管理器中定位文件」；
/// Explorer 只停在桌面，用户得到假成功。定位前必须 metadata，NotFound
/// 明确报错且不调用系统程序（测试态的惰性定位也挡不住旧 handler 的假成功）。
#[cfg(windows)]
#[test]
fn revealing_a_deleted_file_reports_missing_instead_of_fake_success() {
    let (mut app, path) = loaded_real_file_app("reveal-deleted-target");
    std::fs::remove_file(&path).unwrap();
    assert!(!path.exists(), "夹具自证：目标已被删除");

    dispatch(&mut app, Message::OpenContainingFolder);

    assert!(
        app.status_is_error,
        "已删除文件不得报告定位成功，实际状态 {:?}",
        app.status
    );
    assert_eq!(
        app.status,
        app.t(Key::StRevealMissing),
        "应明确说明文件已不存在"
    );
    assert_ne!(app.status, app.t(Key::StRevealedInExplorer));
    let key = Key::StRevealMissing;
    let zh = key.text(Lang::ZhCn);
    let en = key.text(Lang::En);
    assert!(!zh.is_empty() && !en.is_empty());
    assert!(
        !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
        "英文文案不得夹汉字：{en:?}"
    );
}

#[test]
fn mode_badges_show_overwrite_reset_on_document_change_and_english_labels_are_clean() {
    let mut app = loaded_txt_app();
    dispatch(&mut app, Message::ToggleMonitorFile);
    dispatch(&mut app, Message::ToggleOverwrite);
    app.cur_handle.borrow_mut().read_only = true;
    assert_eq!(
        badge_texts(&app),
        vec![
            Key::StatusOverwriteBadge.text(Lang::ZhCn),
            Key::StatusReadOnlyBadge.text(Lang::ZhCn),
            Key::StatusMonitorBadge.text(Lang::ZhCn),
        ]
    );
    // 换入新文档会复位本编辑器的覆写态（既有契约）；常驻徽标必须同步消失，
    // 不能继续谎报 OVR，也不能把只读/监视这两个仍生效的态误清。
    app.cur_handle
        .borrow_mut()
        .reset_document(Document::from_str("另一份文档"));
    assert!(!app.cur_handle.borrow().overwrite);
    assert_eq!(
        badge_texts(&app),
        vec![
            Key::StatusReadOnlyBadge.text(Lang::ZhCn),
            Key::StatusMonitorBadge.text(Lang::ZhCn),
        ],
        "覆写徽标随文档复位消失，只读与监视仍显示"
    );

    let mut en = loaded_txt_app();
    en.settings.language = Lang::En;
    dispatch(&mut en, Message::ToggleOverwrite);
    dispatch(&mut en, Message::ToggleMonitorFile);
    en.cur_handle.borrow_mut().read_only = true;
    assert_eq!(
        badge_texts(&en),
        vec![
            Key::StatusOverwriteBadge.text(Lang::En),
            Key::StatusReadOnlyBadge.text(Lang::En),
            Key::StatusMonitorBadge.text(Lang::En),
        ]
    );
    for key in [
        Key::StatusOverwriteBadge,
        Key::StatusReadOnlyBadge,
        Key::StatusMonitorBadge,
    ] {
        let zh = key.text(Lang::ZhCn);
        let en = key.text(Lang::En);
        assert!(
            !zh.is_empty() && !en.is_empty(),
            "徽标双语均不能为空：{key:?}"
        );
        assert!(
            !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "英文徽标不许夹汉字：{en:?}"
        );
        assert!(
            zh.chars().count() <= 3 && en.chars().count() <= 5,
            "状态栏徽标必须短小：zh={zh:?} en={en:?}"
        );
    }
}

/// 最小窗口宽度下，三个徽标都在场时也不能把状态栏右侧三颗身份按钮挤出视口。
/// 视图树夹具读不到文字，改用底部行叶子数与按钮几何/点击消息共同作判据：
/// 徽标确实渲染（叶子 +3）、右侧按钮仍在视口内且点得动。
#[test]
fn mode_badges_render_without_overflowing_the_minimum_width_status_bar() {
    fn bottom_texts(app: &Editpad) -> usize {
        ViewTree::layout_default(app)
            .find_all(|r| r.y > 770.0 && (20.0..=21.5).contains(&r.height))
            .len()
    }
    for lang in [Lang::ZhCn, Lang::En] {
        let mut bare = Editpad::default();
        bare.settings.language = lang;
        bare.viewport_size = (780.0, 800.0);
        let before = bottom_texts(&bare);

        let mut app = loaded_txt_app();
        app.settings.language = lang;
        app.viewport_size = (780.0, 800.0);
        dispatch(&mut app, Message::ToggleOverwrite);
        dispatch(&mut app, Message::ToggleMonitorFile);
        app.cur_handle.borrow_mut().read_only = true;
        let after = bottom_texts(&app);
        assert_eq!(
            after,
            before + 3,
            "{lang:?}: 三个模式徽标必须真的画进状态栏底部行（裸页 {before} 个叶子，点亮后 {after} 个）"
        );

        let (buttons, messages) = {
            let ui = ViewTree::layout_default(&app);
            let buttons = ui
                .find_all(|r| r.y > 770.0 && r.width >= 22.0 && (21.5..=24.0).contains(&r.height));
            assert_eq!(
                buttons.len(),
                3,
                "{lang:?}: 行尾、编码、语法三颗按钮都必须有正宽高；实得 {buttons:?}\n{}",
                ui.dump()
            );
            for button in &buttons {
                assert!(
                    button.x >= 0.0 && button.x + button.width <= 780.0 + 0.01,
                    "{lang:?}: 状态栏按钮被徽标挤出窗口：{button:?}"
                );
            }
            let mut messages = Vec::new();
            let mut ui = ViewTree::layout_default(&app);
            for button in &buttons {
                let at = iced::Point::new(
                    button.x + button.width / 2.0,
                    button.y + button.height / 2.0,
                );
                messages.extend(ui.send(
                    iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                        iced::mouse::Button::Left,
                    )),
                    at,
                ));
                messages.extend(ui.send(
                    iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                        iced::mouse::Button::Left,
                    )),
                    at,
                ));
            }
            (buttons, messages)
        };
        assert!(!buttons.is_empty());
        assert!(messages.iter().any(|m| matches!(m, Message::ToggleEolMenu)));
        assert!(messages
            .iter()
            .any(|m| matches!(m, Message::ToggleEncodingMenu)));
        assert!(messages.iter().any(|m| matches!(
            m,
            Message::PaletteToggled(crate::state::PaletteMode::Syntax)
        )));
    }
}

/// 未命名页没有 path，`check_external_changes` 永远跳过它；旧 `ToggleMonitorFile`
/// 却不看路径就把 monitor 置真、报「已开启文件监视」并点亮常驻 `● 监视`。
/// 这会让用户以为正在盯盘，实际什么都没做。未命名页必须当场说明先保存，
/// 状态与徽标都不改；有路径的页照常开启。
#[test]
fn monitoring_an_untitled_page_is_refused_and_says_save_first() {
    let mut untitled = Editpad::default();
    dispatch(&mut untitled, Message::ToggleMonitorFile);
    assert!(!untitled.tab().monitor, "未命名页不得开启实际不工作的监视");
    assert!(untitled.status_is_error);
    assert_eq!(
        untitled.status,
        untitled.t(Key::StUntitledMonitor),
        "必须明确告诉用户未命名页要先保存"
    );
    assert!(
        untitled.status_mode_badges().is_empty(),
        "拒绝开启后不得点亮 ● 监视 徽标"
    );

    let mut named = loaded_txt_app();
    dispatch(&mut named, Message::ToggleMonitorFile);
    assert!(named.tab().monitor, "有路径的页照常开启监视");
    assert!(!named.status_is_error);
    assert_eq!(
        named.status_mode_badges(),
        vec![Key::StatusMonitorBadge.text(Lang::ZhCn)],
        "真正开启后常驻监视徽标才出现"
    );

    let key = Key::StUntitledMonitor;
    let zh = key.text(Lang::ZhCn);
    let en = key.text(Lang::En);
    assert!(!zh.is_empty() && !en.is_empty());
    assert!(
        !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
        "英文文案不得夹汉字：{en:?}"
    );
}

/// 置脏页的快照保护必须可从常驻徽标判断；设置关闭、Secondary、待裁决
/// 都要落回“无快照”，16–256 MB 则明确显示“低频快照”，不能笼统写成“已保护”。
#[test]
fn snapshot_protection_badge_tracks_coverage_boundaries() {
    let mut app = loaded_txt_app();
    assert_eq!(app.snapshot_protection(), SnapshotProtection::Clean);
    assert_eq!(app.snapshot_protection_badge(), None, "干净页不占状态栏");

    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert_eq!(app.snapshot_protection(), SnapshotProtection::Protected);
    assert_eq!(
        app.snapshot_protection_badge(),
        Some(Key::StatusSnapshotProtectedBadge.text(Lang::ZhCn))
    );

    app.recover_prompt = Some(editpad_core::snapshot::SessionManifest {
        generation: 1,
        tabs: Vec::new(),
        active: 0,
        next_untitled: 1,
        clean_exit: false,
    });
    assert_eq!(
        app.snapshot_protection(),
        SnapshotProtection::PendingRecovery
    );
    assert_eq!(
        app.snapshot_protection_badge(),
        Some(Key::StatusSnapshotUnprotectedBadge.text(Lang::ZhCn))
    );
    app.recover_prompt = None;

    app.settings.enable_snapshots = false;
    assert_eq!(app.snapshot_protection(), SnapshotProtection::Disabled);
    app.settings.enable_snapshots = true;
    app.settings.exit_mode = editpad_core::EXIT_MODE_ASK.to_owned();
    assert_eq!(app.snapshot_protection(), SnapshotProtection::Disabled);
    app.settings.exit_mode = editpad_core::EXIT_MODE_SNAPSHOT.to_owned();

    app.launch = LaunchPlan {
        new_instance: true,
        ..Default::default()
    };
    assert_eq!(app.snapshot_protection(), SnapshotProtection::Secondary);
    app.launch = LaunchPlan::default();

    // 17 MB = 超过 16 MB 但仍在 256 MB 上限内：低频快照，非普通心跳。
    let big = Document::from_str(&"a".repeat(17_000_000));
    app.cur_handle.borrow_mut().reset_document(big);
    app.tabs[0].dirty = true;
    assert_eq!(app.snapshot_protection(), SnapshotProtection::LowFrequency);
    assert_eq!(
        app.snapshot_protection_badge(),
        Some(Key::StatusSnapshotLowFrequencyBadge.text(Lang::ZhCn))
    );
    app.settings.language = Lang::En;
    assert_eq!(
        app.snapshot_protection_badge(),
        Some(Key::StatusSnapshotLowFrequencyBadge.text(Lang::En))
    );

    // 卡 3：已有 base 与已提交影子的大页进入增量模式 → 徽标改「增量快照」。
    let live = app.tabs[0].editor.borrow().doc.clone();
    app.tabs[0].heartbeat_snap = Some((app.tabs[0].version, "s1-t0.snap".to_owned()));
    app.tabs[0].snapshot_shadow = Some(live);
    assert_eq!(app.snapshot_protection(), SnapshotProtection::Incremental);
    assert_eq!(
        app.snapshot_protection_badge(),
        Some(Key::StatusSnapshotIncrementalBadge.text(Lang::En))
    );
    app.settings.language = Lang::ZhCn;
    assert_eq!(
        app.snapshot_protection_badge(),
        Some(Key::StatusSnapshotIncrementalBadge.text(Lang::ZhCn))
    );
    app.tabs[0].heartbeat_snap = None;
    app.tabs[0].snapshot_shadow = None;
    assert_eq!(app.snapshot_protection(), SnapshotProtection::LowFrequency);

    for key in [
        Key::StatusSnapshotProtectedBadge,
        Key::StatusSnapshotUnprotectedBadge,
        Key::StatusSnapshotLowFrequencyBadge,
        Key::StatusSnapshotIncrementalBadge,
    ] {
        let zh = key.text(Lang::ZhCn);
        let en = key.text(Lang::En);
        assert!(!zh.is_empty() && !en.is_empty());
        assert!(!en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
    }
}
