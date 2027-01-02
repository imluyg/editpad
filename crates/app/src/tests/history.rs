//! 本地文件历史的应用层测试：保存前捕获/回滚、批量替换、恢复、只读副本、
//! 面板与设置开关、独立窗口隔离。

use super::*;
use crate::update::file::drive_manual_save;
use editpad_core::file_history::{CaptureOutcome, FileHistoryStore};
use editpad_core::TextEncoding;
use std::sync::{Arc, Mutex};

fn history_store_for(app: &mut Editpad, dir: &Path) -> FileHistoryStore {
    app.history_root_override = Some(dir.join("history"));
    app.file_history_store().expect("测试普通窗口应有历史存储")
}

fn exact_stamp(path: &Path) -> editpad_core::ExpectedStamp {
    editpad_core::ExpectedStamp::Exact(editpad_core::file_stamp(path).expect("测试文件应有落盘戳"))
}

#[test]
fn manual_save_captures_old_bytes_and_keeps_history_after_success() {
    let dir = scratch_dir("history-save-capture");
    fs_create_dir_all(&dir);
    let path = dir.join("note.txt");
    std::fs::write(&path, b"old\r\n").unwrap();
    let store = FileHistoryStore::new(dir.join("history"));
    let slot = Arc::new(Mutex::new(None::<String>));
    let (saved, conflict) = block_on(drive_manual_save(
        path.clone(),
        editpad_core::Document::from_str("new"),
        TextEncoding::UTF8,
        exact_stamp(&path),
        editpad_core::Lang::ZhCn,
        Some(store.clone()),
        Some(slot.clone()),
        path.clone(),
    ));
    assert!(saved.is_ok(), "保存应成功: {saved:?}");
    assert!(!conflict);
    assert!(slot.lock().unwrap().is_none(), "成功路径不应留错误");
    let list = store.list(&path);
    assert_eq!(list.len(), 1);
    let (_, bytes) = store.read_version(&path, &list[0].version_id).unwrap();
    assert_eq!(bytes, b"old\r\n", "历史保存的是覆盖前的原始字节");
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
}

#[test]
fn failed_save_rolls_back_the_just_captured_history_version() {
    let dir = scratch_dir("history-save-rollback");
    fs_create_dir_all(&dir);
    let path = dir.join("note.txt");
    std::fs::write(&path, b"old").unwrap();
    let store = FileHistoryStore::new(dir.join("history"));
    let stale = editpad_core::ExpectedStamp::Exact((std::time::UNIX_EPOCH, 1));
    let (saved, conflict) = block_on(drive_manual_save(
        path.clone(),
        editpad_core::Document::from_str("new"),
        TextEncoding::UTF8,
        stale,
        editpad_core::Lang::ZhCn,
        Some(store.clone()),
        None,
        path.clone(),
    ));
    assert!(saved.is_err(), "过期戳应拒绝保存");
    assert!(conflict, "磁盘戳不符应走冲突回报");
    assert!(store.list(&path).is_empty(), "保存失败必须撤回刚捕获的版本");
    assert_eq!(std::fs::read(&path).unwrap(), b"old", "磁盘内容保持旧值");
}

#[test]
fn history_failure_is_reported_in_the_slot_but_never_blocks_saving() {
    let dir = scratch_dir("history-save-error");
    fs_create_dir_all(&dir);
    let path = dir.join("note.txt");
    std::fs::write(&path, b"old").unwrap();
    let blocker = dir.join("history-root-is-a-file");
    std::fs::write(&blocker, b"not a directory").unwrap();
    // 根路径是普通文件：历史捕获必然失败。
    let store = FileHistoryStore::new(blocker);
    let slot = Arc::new(Mutex::new(None::<String>));
    let (saved, conflict) = block_on(drive_manual_save(
        path.clone(),
        editpad_core::Document::from_str("new"),
        TextEncoding::UTF8,
        exact_stamp(&path),
        editpad_core::Lang::ZhCn,
        Some(store),
        Some(slot.clone()),
        path.clone(),
    ));
    assert!(saved.is_ok(), "历史失败不得阻断保存: {saved:?}");
    assert!(!conflict);
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
    assert!(
        slot.lock()
            .unwrap()
            .as_deref()
            .is_some_and(|e| !e.is_empty()),
        "历史错误应写入投递槽供状态栏说明"
    );
}

#[test]
fn batch_replace_captures_each_written_file_and_skips_open_tabs() {
    use crate::find_scan::{
        fif_replace_all_with_history, fif_replace_preview, FifReplaceAllPayload,
        FifReplacePreviewPayload,
    };
    let dir = scratch_dir("history-fif-apply");
    fs_create_dir_all(&dir);
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "cat\n").unwrap();
    std::fs::write(&b, "cat\n").unwrap();
    let preview = fif_replace_preview(&FifReplacePreviewPayload {
        seq: 1,
        paths: vec![a.clone(), b.clone()],
        query: "cat".into(),
        replacement: "dog".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(preview.files, 2);

    let store = FileHistoryStore::new(dir.join("history"));
    let mut open_paths = std::collections::HashSet::new();
    open_paths.insert(editpad_core::lexical_path_key(&b));
    let applied = fif_replace_all_with_history(
        &FifReplaceAllPayload {
            seq: 1,
            targets: preview.targets,
            query: "cat".into(),
            replacement: "dog".into(),
            case_sensitive: true,
            regex: false,
            whole_word: false,
            open_paths,
        },
        Some(&store),
    );
    assert_eq!(
        (applied.files, applied.replacements, applied.skipped),
        (1, 1, 1)
    );
    assert!(applied.history_error.is_none());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "dog\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "cat\n");
    let list = store.list(&a);
    assert_eq!(list.len(), 1);
    let (_, bytes) = store.read_version(&a, &list[0].version_id).unwrap();
    assert_eq!(bytes, b"cat\n");
    assert!(store.list(&b).is_empty(), "被打开的页跳过后不应有捕获");
}

#[test]
fn batch_history_failure_is_attached_to_the_result_without_blocking_writes() {
    use crate::find_scan::{
        fif_replace_all_with_history, fif_replace_preview, FifReplaceAllPayload,
        FifReplacePreviewPayload,
    };
    let dir = scratch_dir("history-fif-error");
    fs_create_dir_all(&dir);
    let a = dir.join("c.txt");
    std::fs::write(&a, "cat\n").unwrap();
    let preview = fif_replace_preview(&FifReplacePreviewPayload {
        seq: 1,
        paths: vec![a.clone()],
        query: "cat".into(),
        replacement: "dog".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    let blocker = dir.join("history-root-is-a-file");
    std::fs::write(&blocker, b"not a dir").unwrap();
    let store = FileHistoryStore::new(blocker);
    let applied = fif_replace_all_with_history(
        &FifReplaceAllPayload {
            seq: 1,
            targets: preview.targets,
            query: "cat".into(),
            replacement: "dog".into(),
            case_sensitive: true,
            regex: false,
            whole_word: false,
            open_paths: std::collections::HashSet::new(),
        },
        Some(&store),
    );
    assert_eq!((applied.files, applied.replacements), (1, 1));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "dog\n");
    assert!(
        applied.history_error.is_some_and(|e| !e.is_empty()),
        "历史异常应随结果回传"
    );
}

fn app_with_old_version(tag: &str) -> (Editpad, PathBuf, String) {
    let (mut app, path) = loaded_real_file_app(tag);
    let dir = path.parent().unwrap().to_path_buf();
    app.history_root_override = Some(dir.join("history"));
    let store = app.file_history_store().unwrap();
    std::fs::write(&path, b"old").unwrap();
    let CaptureOutcome::Stored(meta) = store.capture_file(&path, 1_700_000_000_000).unwrap() else {
        panic!("夹具：历史捕获应成功");
    };
    std::fs::write(&path, b"new").unwrap();
    app.tab_mut()
        .editor
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("new"));
    app.tab_mut().dirty = false;
    (app, path, meta.version_id)
}

#[test]
fn restore_is_one_undoable_in_memory_edit_and_never_writes_disk() {
    let (mut app, path, version_id) = app_with_old_version("history-restore-undo");
    let tab_id = app.tab().id;
    let expected_version = app.tab().version;
    dispatch(
        &mut app,
        Message::HistoryRestoreFinished {
            tab_id,
            expected_version,
            version_id,
            outcome: crate::state::HistoryRestoreOutcome::Ready(editpad_core::Document::from_str(
                "old",
            )),
        },
    );
    assert!(!app.busy);
    assert_eq!(app.tab().editor.borrow().doc.to_text(), "old");
    assert!(app.tab().dirty, "恢复内容偏离当前磁盘基线应置脏");
    assert_eq!(std::fs::read(&path).unwrap(), b"new", "恢复绝不立即写盘");

    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.tab().editor.borrow().doc.to_text(),
        "new",
        "一次撤销必须回到恢复前内容"
    );
    assert!(!app.tab().dirty, "撤销回磁盘基线应恢复干净");
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
}

#[test]
fn restore_result_is_dropped_when_the_page_changed_or_locked() {
    let (mut app, path, version_id) = app_with_old_version("history-restore-stale");
    let tab_id = app.tab().id;
    let expected_version = app.tab().version;
    dispatch(
        &mut app,
        Message::HistoryRestoreFinished {
            tab_id,
            expected_version: expected_version + 99,
            version_id: version_id.clone(),
            outcome: crate::state::HistoryRestoreOutcome::Ready(editpad_core::Document::from_str(
                "old",
            )),
        },
    );
    assert_eq!(
        app.tab().editor.borrow().doc.to_text(),
        "new",
        "版本不符不得覆盖"
    );
    assert!(app.status_is_error, "应报告页面已变化");

    app.tab_mut().editor.borrow_mut().read_only = true;
    dispatch(
        &mut app,
        Message::HistoryRestoreFinished {
            tab_id,
            expected_version,
            version_id,
            outcome: crate::state::HistoryRestoreOutcome::Ready(editpad_core::Document::from_str(
                "old",
            )),
        },
    );
    assert_eq!(
        app.tab().editor.borrow().doc.to_text(),
        "new",
        "只读页不得恢复"
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
}

#[test]
fn preview_creates_a_clean_read_only_tab_excluded_from_the_session() {
    let (mut app, path) = loaded_real_file_app("history-preview-tab");
    let dir = path.parent().unwrap().to_path_buf();
    let data = crate::state::HistoryPreviewData {
        source_name: "note.txt".into(),
        captured_unix_ms: 1_700_000_000_000,
        encoding_label: "UTF-8".into(),
        source_encoding: Some(TextEncoding::UTF8),
        doc: editpad_core::Document::from_str("old\nline2"),
    };
    dispatch(
        &mut app,
        Message::HistoryPreviewFinished {
            version_id: "v0000000000001-000".into(),
            outcome: crate::state::HistoryPreviewOutcome::Ready(data),
        },
    );
    assert!(!app.busy);
    assert_eq!(app.tabs.len(), 2, "副本应在新标签打开");
    assert_eq!(app.active_tab, 1);
    let preview = app.tab();
    assert_eq!(preview.editor.borrow().doc.to_text(), "old\nline2");
    assert!(preview.editor.borrow().read_only, "历史副本必须只读");
    assert!(!preview.dirty, "副本不进入脏页统计");
    assert!(preview.path.is_none());
    assert!(preview.history_preview.is_some());
    let label = preview.display_name_in(editpad_core::Lang::ZhCn);
    assert!(
        label.contains("历史版本") && label.contains("note.txt"),
        "{label}"
    );
    assert_eq!(app.session_tab_indices(), vec![0]);
    assert_eq!(app.session_active_index(), 0);

    // 快照准备也只看普通页；只读副本不在清单里。
    app.touch_manifest_stale();
    let payload = app
        .prepare_heartbeat_commit(&dir)
        .expect("清单过期应产生快照载荷");
    assert_eq!(payload.pages.len(), 1);
    assert_eq!(payload.active, 0);

    // 历史副本的只读是身份，不能用 Ctrl+R 解锁。
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(app.cur_handle.borrow().read_only);
    assert!(app.status_is_error);

    // 另存为成功后转成普通页并解除临时只读。
    let target = dir.join("saved-copy.txt");
    let preview_id = app.tab().id;
    let preview_version = app.tab().version;
    dispatch(
        &mut app,
        Message::SaveTargetChosen(preview_id, Some(target.clone())),
    );
    dispatch(
        &mut app,
        Message::Saved(
            preview_id,
            preview_version,
            Ok(editpad_core::EncodeNotice::default()),
        ),
    );
    let tab = app.tab();
    assert!(tab.history_preview.is_none(), "另存为应清除副本标记");
    assert_eq!(tab.path.as_deref(), Some(target.as_path()));
    assert!(!tab.editor.borrow().read_only);
    assert!(app.session_tab_indices().contains(&app.active_tab));
}

#[test]
fn file_history_palette_lists_restore_preview_and_clear_actions() {
    let (mut app, path) = loaded_real_file_app("history-palette");
    let dir = path.parent().unwrap().to_path_buf();
    let store = history_store_for(&mut app, &dir);
    std::fs::write(&path, b"one").unwrap();
    let CaptureOutcome::Stored(first) = store.capture_file(&path, 1_700_000_000_000).unwrap()
    else {
        panic!("夹具：第一次捕获应成功");
    };
    std::fs::write(&path, b"two").unwrap();
    let CaptureOutcome::Stored(second) = store.capture_file(&path, 1_700_000_001_000).unwrap()
    else {
        panic!("夹具：第二次捕获应成功");
    };

    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::FileHistory),
    );
    assert!(app.palette_visible);
    assert_eq!(
        app.history_versions.len(),
        2,
        "打开时现读版本列表，最新在前"
    );
    assert_eq!(app.history_versions[0].version_id, second.version_id);
    let entries = app.palette_filtered();
    assert_eq!(entries.len(), 5, "清空一行 + 两个版本各两行");
    assert!(entries.iter().any(|e| matches!(
        e.history_action,
        Some(crate::state::HistoryPaletteAction::ClearFile)
    )));
    assert!(entries.iter().any(|e| matches!(
        &e.history_action,
        Some(crate::state::HistoryPaletteAction::Restore(id)) if id == &second.version_id
    )));
    assert!(entries.iter().any(|e| matches!(
        &e.history_action,
        Some(crate::state::HistoryPaletteAction::Preview(id)) if id == &first.version_id
    )));

    // 切到别的面板模式即丢弃历史列表缓存。
    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::Commands),
    );
    assert!(app.palette_visible);
    assert!(app.history_versions.is_empty());
    // 再切回文件历史可重新读取；同模式再按关闭并清空。
    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::FileHistory),
    );
    assert_eq!(app.history_versions.len(), 2);
    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::FileHistory),
    );
    assert!(!app.palette_visible);
    assert!(app.history_versions.is_empty());
}

#[test]
fn page_switch_closes_history_palette_and_clears_its_cache() {
    let (mut app, path) = loaded_real_file_app("history-palette-switch");
    let dir = path.parent().unwrap().to_path_buf();
    let store = history_store_for(&mut app, &dir);
    let CaptureOutcome::Stored(_) = store.capture_file(&path, 1_700_000_000_000).unwrap() else {
        panic!("夹具：捕获应成功");
    };
    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::FileHistory),
    );
    assert!(app.palette_visible && !app.history_versions.is_empty());
    dispatch(&mut app, Message::NewTab);
    assert!(!app.palette_visible, "换页必须收起历史面板");
    assert!(app.history_versions.is_empty(), "旧页版本列表不得留给新页");
    assert_eq!(app.active_tab, 1);
}

#[test]
fn disabling_file_history_stops_capture_but_keeps_existing_versions() {
    let dir = scratch_dir("history-setting-toggle");
    fs_create_dir_all(&dir);
    let path = dir.join("note.txt");
    std::fs::write(&path, b"old").unwrap();
    let mut app = Editpad::default();
    let store = history_store_for(&mut app, &dir);
    assert!(matches!(
        store.capture_file(&path, 1).unwrap(),
        CaptureOutcome::Stored(_)
    ));
    assert!(app.file_history_capture_store().is_some());
    dispatch(&mut app, Message::SettingsFileHistoryToggled(false));
    assert!(!app.settings.enable_file_history);
    assert!(
        app.file_history_capture_store().is_none(),
        "关闭后不得再捕获"
    );
    assert_eq!(store.list(&path).len(), 1, "关闭开关不得删除已有历史");
    dispatch(&mut app, Message::SettingsFileHistoryToggled(true));
    assert!(app.file_history_capture_store().is_some());

    // 独立窗口既不读也不写历史。
    app.launch.new_instance = true;
    assert!(app.file_history_store().is_none());
    assert!(app.file_history_capture_store().is_none());
    app.launch.new_instance = false;

    // 清空完成回报：松开 busy、清掉面板缓存。
    app.busy = true;
    app.history_versions = store.list(&path);
    dispatch(
        &mut app,
        Message::FileHistoryClearFinished {
            scope: crate::state::HistoryClearScope::All,
            outcome: crate::state::HistoryClearOutcome::Done(1),
        },
    );
    assert!(!app.busy);
    assert!(app.history_versions.is_empty());
    assert!(app.status.contains("已清空"), "实际状态: {:?}", app.status);
}
