//! 静默清空状态栏也必须让分类标记归零：空栏不能仍被记成错误或查找进度。
use super::*;

#[test]
fn renaming_to_the_same_name_silently_clears_the_old_error_classification() {
    let (mut app, _) = loaded_real_file_app("status-clear-rename-same");
    app.set_status_error("上一次保存失败");
    app.renaming_tab = Some(app.tabs[0].id);
    app.rename_input = "note.txt".to_owned();
    dispatch(&mut app, Message::TabRenameCommitted);
    assert!(app.renaming_tab.is_none(), "原名提交应静默收摊");
    assert!(app.status.is_empty(), "静默收摊应清掉旧错误文字");
    assert!(!app.status_is_error, "空状态栏不得继续带着旧错误分类");
    assert!(!app.find_status);
}

#[test]
fn typing_away_find_progress_also_drops_its_find_marker() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("abc".into())));
    app.set_find_status("第 1/3 处匹配".to_owned());
    assert!(app.find_status && !app.status_is_error);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.status.is_empty(), "编辑噪声应清掉一次性查找进度文字");
    assert!(
        !app.find_status,
        "文字已清掉，关查找栏不应再把它当自己的进度"
    );
    assert!(!app.status_is_error);
}
