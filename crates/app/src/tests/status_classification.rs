//! 写状态栏必须经 `set_status`：直接赋 `self.status` 会留下旧的错误/查找标记。
//!
//! 历史缺陷：5 处直写（超大 JSON、热键冲突、自动保存拦外部改动、内存护栏、
//! 保存前外部改动暂停）既不清 `status_is_error`——旧错误让普通提示继续红色 ⚠、
//! 且输入噪声再也不清除它；也不清 `find_status`——关查找栏会误删刚写的新提示。
use super::*;
use editpad_core::Key;

#[test]
fn hotkey_conflict_warning_resets_a_previous_error_flag() {
    let mut app = Editpad::default();
    app.set_status_error("旧错误");
    app.hotkey_capture = Some("clip_history");
    dispatch(&mut app, Message::HotkeyCaptureKey("Ctrl+S".to_owned()));
    assert!(
        app.status.starts_with(app.t(Key::StHotkeyConflictPrefix)),
        "应报与默认保存键冲突：{:?}",
        app.status
    );
    assert!(app.hotkey_capture.is_some(), "冲突后保持录键态");
    assert!(
        !app.status_is_error,
        "普通冲突提示不能继承上一次错误的红色标记"
    );
    assert!(!app.find_status, "新提示不属于查找进度");
}

#[test]
fn autosave_external_skip_is_normal_status_and_clears_find_marker() {
    let (mut app, path) = loaded_real_file_app("status-direct-autosave");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
    std::fs::write(&path, "externally replaced").unwrap();
    app.set_find_status("第 1/1 处匹配".to_owned());
    dispatch(
        &mut app,
        Message::TabAutosaved(
            tid,
            version,
            path.clone(),
            AutosaveOutcome::SkippedExternalChange,
        ),
    );
    assert_eq!(
        app.status,
        app.t(Key::StExternallyModifiedSkip),
        "确实写入了跳自动保存的提示"
    );
    assert!(!app.status_is_error);
    assert!(!app.find_status, "新提示已顶替查找进度，关栏不得误清它");
}

#[test]
fn save_paused_by_external_change_resets_a_previous_error_flag() {
    let (mut app, path) = loaded_real_file_app("status-direct-save-external");
    app.set_status_error("旧错误");
    std::fs::write(&path, "externally replaced").unwrap();
    dispatch(&mut app, Message::SaveRequested);
    assert_eq!(
        app.status,
        app.t(Key::StExternalPaused),
        "保存应被外部改动拦下并提示"
    );
    assert!(!app.status_is_error, "普通暂停提示不能继承旧错误的红色标记");
    assert!(!app.find_status);
}

#[test]
fn oversized_json_warning_is_normal_status_and_clears_find_marker() {
    let mut app = Editpad::default();
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.doc = editpad_core::Document::from_str(&" ".repeat(4_000_001));
        ed.set_language_by_name(Some("JSON"));
    }
    app.set_find_status("第 1/1 处匹配".to_owned());
    dispatch(&mut app, Message::FormatJson);
    assert!(
        app.status.starts_with(app.t(Key::StTooLargeJsonPrefix)),
        "超限应先报不格式化：{:?}",
        app.status
    );
    assert!(!app.status_is_error, "普通超限提示不是红色错误");
    assert!(!app.find_status, "新提示已顶替查找进度，关栏不得误清它");
    assert!(!app.tab().dirty, "超限拒绝不得动文档或置脏");
}
