//! issue #8：启动模式（`--read-only` / `--new-instance` / `--single-file`）。
//!
//! 三只开关的语义在报告 `docs/cli-launch-modes-design.md` 与决策记录 R-26：
//! 显式启动模式 = **Secondary** 窗口（不取互斥、不轮询转发、不读写会话、
//! 不落盘设置）；`--single-file` 在其上再加「单页 + 打开即替换 + 关页即关窗」；
//! `--read-only` 加「窗口级默认只读」。

use super::*;

/// 构造一个带启动计划的窗口（与 `Editpad::new` 同一条落地路径：
/// 赋 `launch` 后跑一次 `apply_launch_defaults`）。
fn launched(plan: LaunchPlan) -> Editpad {
    let mut app = Editpad::default();
    app.launch = plan;
    app.apply_launch_defaults();
    app
}

/// 喂一次成功的装载结算（与既有 `loaded_txt_app` 同形）。
fn settle_load(app: &mut Editpad, body: &str) {
    let seq = app.job_seq;
    dispatch(
        app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(body),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
}

// ---------- 角色判据 ----------

#[test]
fn launch_plan_role_predicates_follow_explicit_modes() {
    let primary = LaunchPlan::default();
    assert!(!primary.is_secondary());
    assert!(primary.takes_instance_mutex());
    assert!(primary.polls_pending_open());
    assert!(primary.restores_session());
    assert!(primary.persists_settings());

    for plan in [
        LaunchPlan {
            read_only: true,
            ..Default::default()
        },
        LaunchPlan {
            new_instance: true,
            ..Default::default()
        },
        LaunchPlan {
            single_file: true,
            ..Default::default()
        },
    ] {
        assert!(plan.is_secondary(), "{plan:?}");
        assert!(!plan.takes_instance_mutex(), "{plan:?}");
        assert!(!plan.polls_pending_open(), "{plan:?}");
        assert!(!plan.restores_session(), "{plan:?}");
        assert!(!plan.persists_settings(), "{plan:?}");
    }
}

// ---------- Secondary：设置与会话 ----------

#[test]
fn secondary_never_writes_settings() {
    let dir = scratch_dir("launch-secondary-settings");
    let cfg = dir.join("config.toml");
    let mut app = launched(LaunchPlan {
        new_instance: true,
        ..Default::default()
    });
    app.settings_path_override = Some(cfg.clone());
    app.persist_settings();
    assert!(!cfg.exists(), "Secondary 不许落盘设置");

    // 正面对照：同一注入点 Primary 会写（证明上面那句不是「注入点没接上」）
    let mut primary = Editpad::default();
    primary.settings_path_override = Some(cfg.clone());
    primary.persist_settings();
    assert!(cfg.exists(), "夹具自证：Primary 同一注入点能写");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn secondary_session_dir_is_none_and_primary_folds_the_test_override() {
    let dir = scratch_dir("launch-secondary-session");
    let mut app = launched(LaunchPlan {
        read_only: true,
        ..Default::default()
    });
    app.snapshot_dir_override = Some(dir.clone());
    assert!(app.session_dir().is_none(), "Secondary 不读不写会话");

    let mut primary = Editpad::default();
    primary.snapshot_dir_override = Some(dir.clone());
    assert_eq!(
        primary.session_dir(),
        Some(dir.clone()),
        "Primary 用注入目录（测试绝不碰真实 %APPDATA%）"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 关窗路（`CloseRequested` → `handle_close_request`）也必须过 `session_dir`：
/// Secondary 拿到 `None` ⇒ 落到确认条/直接关，不写会话。
#[test]
fn secondary_close_request_never_writes_a_session() {
    let dir = scratch_dir("launch-secondary-close");
    let mut app = launched(LaunchPlan {
        single_file: true,
        ..Default::default()
    });
    app.snapshot_dir_override = Some(dir.clone());
    let id = window::Id::unique();
    let _ = app.update(Message::CloseRequested(id));
    assert!(
        !dir.join("session.toml").exists(),
        "Secondary 关窗不许写会话清单"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn secondary_boot_restore_ignores_the_saved_session() {
    let dir = scratch_dir("launch-secondary-boot");
    let named = |path: &str| editpad_core::snapshot::SessionTab {
        path: Some(path.to_owned()),
        untitled_num: None,
        dirty: false,
        file: None,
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
    let pages: Vec<editpad_core::snapshot::SessionPage> = ["C:/w/a.txt", "C:/w/b.txt"]
        .iter()
        .map(|p| editpad_core::snapshot::SessionPage {
            tab: named(p),
            doc: editpad_core::Document::new(),
        })
        .collect();
    editpad_core::snapshot::write_session(&dir, &pages, 0, 1).expect("写会话应成功");

    let mut app = launched(LaunchPlan {
        new_instance: true,
        ..Default::default()
    });
    app.snapshot_dir_override = Some(dir.clone());
    let _ = app.boot_restore();
    assert_eq!(app.tabs.len(), 1, "Secondary 不许恢复会话");

    // 正面对照：同一份清单，Primary 会恢复成两页
    let mut primary = Editpad::default();
    primary.snapshot_dir_override = Some(dir.clone());
    let _ = primary.boot_restore();
    assert_eq!(primary.tabs.len(), 2, "夹具自证：Primary 能恢复这份清单");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- --read-only：窗口级默认只读 ----------

#[test]
fn read_only_launch_locks_the_initial_page_and_new_tabs() {
    let mut app = launched(LaunchPlan {
        read_only: true,
        ..Default::default()
    });
    assert!(
        app.tabs[0].editor.borrow().read_only,
        "初始页应从第一帧就锁定"
    );
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs.len(), 2, "只读窗口仍是多标签窗口");
    assert!(
        app.tabs[1].editor.borrow().read_only,
        "新页（fresh_tab）也要锁"
    );
}

#[test]
fn read_only_launch_locks_loaded_file_and_says_so() {
    let dir = scratch_dir("launch-readonly-load");
    let path = dir.join("note.txt");
    std::fs::write(&path, "base").unwrap();
    let mut app = launched(LaunchPlan {
        read_only: true,
        ..Default::default()
    });
    dispatch(&mut app, Message::FileDropped(path.clone()));
    settle_load(&mut app, "base");
    assert!(app.tabs[0].editor.borrow().read_only, "装载结算应上锁");
    assert_eq!(
        app.status,
        editpad_core::Key::StReadOnlyWindow.text(app.settings.language),
        "提示要用「只读窗口」那条，不是「磁盘只读」那条"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 反向腿：普通启动装载同一份文件不锁页、也不冒只读提示。
#[test]
fn normal_launch_does_not_lock_loaded_file() {
    let dir = scratch_dir("launch-normal-load");
    let path = dir.join("note.txt");
    std::fs::write(&path, "base").unwrap();
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    settle_load(&mut app, "base");
    assert!(!app.tabs[0].editor.borrow().read_only);
    assert_ne!(
        app.status,
        editpad_core::Key::StReadOnlyWindow.text(app.settings.language)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// P445 的例外（R-26）：窗口默认值**每次装载重新施加**——`Ctrl+R` 的解锁
/// 不跨重载。单文件窗口里替换的正是同一页，所以这一格量得最干净。
#[test]
fn read_only_launch_relocks_after_unlock_and_reload() {
    let dir = scratch_dir("launch-readonly-relock");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "A").unwrap();
    std::fs::write(&b, "B").unwrap();
    let mut app = launched(LaunchPlan {
        read_only: true,
        single_file: true,
        ..Default::default()
    });
    dispatch(&mut app, Message::FileDropped(a.clone()));
    settle_load(&mut app, "A");
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(!app.tabs[0].editor.borrow().read_only, "Ctrl+R 解锁");

    dispatch(&mut app, Message::FileDropped(b));
    assert_eq!(app.tabs.len(), 1, "单文件窗口：替换同一页");
    settle_load(&mut app, "B");
    assert!(
        app.tabs[0].editor.borrow().read_only,
        "下一次装载必须重新上锁（P445 的窗口级例外）"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- 只读页写盘闸 ----------

#[test]
fn read_only_page_refuses_ctrl_s_and_keeps_the_file_intact() {
    let (mut app, path) = loaded_real_file_app("launch-readonly-save");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tabs[0].dirty, "夹具自证：先造出可保存的脏页");
    dispatch(&mut app, Message::ToggleReadOnly);
    dispatch(&mut app, Message::SaveRequested);

    assert_eq!(
        app.status,
        editpad_core::Key::StDocReadOnlyLocked.text(app.settings.language),
        "应给出与其余只读拒收同一句文案"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "base",
        "只读页按 Ctrl+S 不许改写磁盘"
    );

    // 另存为不受这道闸影响（写的是另一个文件）
    let target = path.with_file_name("copy.txt");
    let (_task, started) = app.save_page_as(0, &target);
    assert!(started, "另存为该照常启动");
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn read_only_page_is_not_autosave_ready() {
    let (mut app, path) = loaded_real_file_app("launch-readonly-autosave");
    // 先置脏（此时自动保存还关着，不会排出在途任务），再开开关——
    // `autosave_inflight` = true 的页 `tab_autosave_ready` 恒假，会被当成闸生效。
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    app.settings.autosave_enabled = true;
    assert!(app.tab_autosave_ready(0), "夹具自证：解锁的脏页可自动保存");
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(
        !app.tab_autosave_ready(0),
        "只读页不许进自动保存队列（Ctrl+S 与 autosave 是同一族写者）"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

/// 只读锁定必须作废**在途**的自动保存（P146 代次闸）。
///
/// `tab_autosave_ready` 只挡新的调度，挡不住已经睡下的那条任务：编辑后
/// 在防抖窗内按 `Ctrl+R` 上锁，它醒来照样会写盘。本格用「调度 → 上锁 →
/// 醒来」的真线程顺序量这一格；`lock = false` 是反空转自证（同一条在途
/// 任务不锁时必须真的落盘），否则"没写"可能是因为任务根本没跑。
#[test]
fn locking_a_page_voids_an_autosave_still_in_flight() {
    use std::sync::atomic::Ordering;
    for lock in [false, true] {
        let (mut app, path) = loaded_real_file_app(&format!("lock-voids-autosave-{lock}"));
        app.settings.autosave_enabled = true;
        dispatch(
            &mut app,
            Message::Edit(EditOp::Motion(crate::editor::Motion::DocEnd, false)),
        );
        dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
        let doc = app.tabs[0].editor.borrow().doc.clone();
        assert_eq!(doc.to_text(), "baseXX", "夹具自证：手里是待写的那份内容");
        let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
        // 与生产调度点同一套取法：页 id、代次 Arc、调度时刻的代次值
        let gen = app.tabs[0].autosave_gen.clone();
        let my_gen = gen.load(Ordering::Relaxed);
        let enc = crate::autosave::autosave_encoding(
            app.tabs[0].save_encoding,
            &app.tabs[0].encoding_label,
        )
        .expect("夹具的标签必须指得到可写编码");

        if lock {
            dispatch(&mut app, Message::ToggleReadOnly);
        }

        // 那一份在途写盘此刻醒来（真跑写盘线程，与既有 P146/P381 同款）
        let msg = block_on(drive_autosave_once(
            tid,
            path.clone(),
            doc,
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
        let on_disk = std::fs::read_to_string(&path).unwrap();
        if lock {
            assert_eq!(on_disk, "base", "上锁之后，在途自动保存不得写盘");
            assert!(
                matches!(
                    msg,
                    Message::TabAutosaved(_, _, _, AutosaveOutcome::Superseded)
                ),
                "回报必须是\"已被作废\"，而不是写完了还说没写"
            );
        } else {
            assert_eq!(
                on_disk, "baseXX",
                "反空转自证：不锁时同一份在途写盘要真的落盘"
            );
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

// ---------- --single-file：窗口形态与落点 ----------

#[test]
fn single_file_window_renders_no_tab_bar() {
    let normal = loaded_txt_app();
    let mut single_app = loaded_txt_app();
    single_app.launch = LaunchPlan {
        single_file: true,
        ..Default::default()
    };
    single_app.apply_launch_defaults();

    // 标签条 = 菜单栏与正文之间的那条满宽横带（实测 y≈23.8、高≈32.8）。
    let strip_band = |app: &Editpad| {
        ViewTree::layout_default(app)
            .find(|b| b.width > 1200.0 && b.height < 40.0 && b.y > 23.0 && b.y < 57.0)
    };
    assert!(strip_band(&normal).is_some(), "夹具自证：普通窗口有标签条");
    assert!(
        strip_band(&single_app).is_none(),
        "单文件窗口不应渲染标签条（含右端「+」按钮）"
    );

    // 正文顶边站起来的那段高度就是标签条让出来的。高度上界排除掉整窗根节点
    // （1280×800 也满足「宽 > 1000、高 > 150」，DFS 会先撞上它）。
    let body = |app: &Editpad| {
        ViewTree::layout_default(app)
            .find(|b| b.width > 1000.0 && b.height > 150.0 && b.height < 780.0)
            .expect("应能找到正文区域")
    };
    let (n, s) = (body(&normal), body(&single_app));
    assert!(
        s.y < n.y,
        "正文应从更高处开始：normal y={} single y={}",
        n.y,
        s.y
    );
    assert!(s.height > n.height, "标签条让出的高度应给正文");
}

#[test]
fn single_file_open_replaces_the_only_page() {
    let dir = scratch_dir("launch-single-replace");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "A").unwrap();
    std::fs::write(&b, "B").unwrap();
    let mut app = launched(LaunchPlan {
        single_file: true,
        ..Default::default()
    });

    dispatch(&mut app, Message::FileDropped(a.clone()));
    settle_load(&mut app, "A");
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs[0].path.as_deref(), Some(a.as_path()));

    dispatch(&mut app, Message::FileDropped(b.clone()));
    assert_eq!(app.tabs.len(), 1, "单文件窗口不许新开页");
    settle_load(&mut app, "B");
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs[0].path.as_deref(), Some(b.as_path()));
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "B");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn single_file_dirty_page_refuses_replacement() {
    let dir = scratch_dir("launch-single-dirty");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "A").unwrap();
    std::fs::write(&b, "B").unwrap();
    let mut app = launched(LaunchPlan {
        single_file: true,
        ..Default::default()
    });
    dispatch(&mut app, Message::FileDropped(a.clone()));
    settle_load(&mut app, "A");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tabs[0].dirty, "夹具自证：页面置脏");

    dispatch(&mut app, Message::FileDropped(b));
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(a.as_path()),
        "被拒的替换不许改页归属"
    );
    assert_eq!(
        app.status,
        editpad_core::Key::StSingleFileDirty.text(app.settings.language)
    );
    assert!(!app.busy, "被拒的替换不该留下 busy");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn single_file_new_tab_is_a_noop_with_a_message() {
    let mut app = launched(LaunchPlan {
        single_file: true,
        ..Default::default()
    });
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs.len(), 1, "不许偷偷加页");
    assert_eq!(
        app.status,
        editpad_core::Key::StSingleFileNoNewTab.text(app.settings.language)
    );
}

#[test]
fn single_file_close_last_page_asks_the_runtime_for_the_window() {
    let mut app = launched(LaunchPlan {
        single_file: true,
        ..Default::default()
    });
    assert!(
        app.main_window.is_none(),
        "夹具自证：全新会话还没捕获窗口 id"
    );
    dispatch(&mut app, Message::CloseTabRequest);
    assert_eq!(
        app.pending_window_toggle,
        Some(PendingWindowToggle::Close),
        "关最后一页 = 关窗；没有窗口 id 时先挂起去问运行时"
    );
    assert_eq!(app.tabs.len(), 1, "不许把页删空");
}

#[test]
fn single_file_close_with_unsaved_content_goes_to_window_confirm() {
    let mut app = launched(LaunchPlan {
        single_file: true,
        ..Default::default()
    });
    dispatch(&mut app, Message::Edit(EditOp::InsertText("draft".into())));
    app.main_window = Some(window::Id::unique());
    dispatch(&mut app, Message::CloseTabRequest);
    assert!(
        app.confirm_visible,
        "脏页关最后一页应落到窗口级确认条（复用既有保存/放弃/取消三出口）"
    );
    assert_eq!(app.tabs.len(), 1);
}

#[test]
fn single_file_failed_open_keeps_the_current_document() {
    let dir = scratch_dir("launch-single-failed");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "A").unwrap();
    std::fs::write(&b, "B").unwrap();
    let mut app = launched(LaunchPlan {
        single_file: true,
        ..Default::default()
    });
    dispatch(&mut app, Message::FileDropped(a.clone()));
    settle_load(&mut app, "A");

    dispatch(&mut app, Message::FileDropped(b));
    let seq = app.job_seq;
    dispatch(&mut app, Message::Loaded(seq, Err("boom".to_owned())));
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(a.as_path()),
        "装载失败不许改页归属"
    );
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "A",
        "装载失败时 Viewer 手上的内容原样保留"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
