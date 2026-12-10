//! 第 403 轮：转 Markdown 表格的应用层接线。
//!
//! 判据本身在 core 的 md_table（分隔符识别、CSV 引号、竖线转义、列宽、行界），
//! 这里只钉**走产品入口**的那几格：只作用选区、一步撤销、已经/不能转时出声且
//! 不产快照、只读页拒收、命令面板找得到。

use super::*;

fn app_with(text: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText(text.to_owned())));
    app
}

/// 已按文件加载完成的一页：**不经 InsertText** —— 那条路会把换行归一成文档的
/// 主导行尾（空文档是 LF），CRLF 夹具放进它就看不见行界保留了。
fn app_loaded_with(text: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/table.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(text),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app
}

#[test]
fn converts_the_selection_only_and_undo_brings_the_csv_back() {
    let mut app = app_with("a,bb\nccc,d\ntail\n");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 0 });
        ed.cursor = crate::editor::CursorPos { line: 1, col: 5 };
    }
    dispatch(&mut app, Message::Edit(EditOp::ToMarkdownTable));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "| a   | bb |\n| --- | --- |\n| ccc | d |\ntail\n",
        "只转选区两行，第三行原样留着"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a,bb\nccc,d\ntail\n",
        "一步撤销逐字节回到 CSV"
    );
}

#[test]
fn whole_document_conversion_keeps_crlf_and_says_already_a_table() {
    let mut app = app_loaded_with("a,b\r\nc,d\r\n");
    dispatch(&mut app, Message::Edit(EditOp::ToMarkdownTable));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "| a | b |\r\n| --- | --- |\r\n| c | d |\r\n",
        "行界沿用输入的 CRLF，末尾行尾也保留"
    );
    // 再执行一次：已是表格 ⇒ 一句回声、不产快照
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app, Message::Edit(EditOp::ToMarkdownTable));
    assert!(
        app.status.contains("Markdown 表格"),
        "实得 {:?}",
        app.status
    );
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth);
}

#[test]
fn no_delimiter_says_so_and_leaves_the_text_alone() {
    let mut app = app_with("散文一行\n散文两行\n");
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app, Message::Edit(EditOp::ToMarkdownTable));
    assert!(app.status.contains("分隔符"), "实得 {:?}", app.status);
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "散文一行\n散文两行\n"
    );
}

#[test]
fn read_only_pages_reject_the_conversion() {
    let mut app = app_with("a,b\nc,d\n");
    dispatch(&mut app, Message::ToggleReadOnly);
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app, Message::Edit(EditOp::ToMarkdownTable));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a,b\nc,d\n",
        "只读总闸先拒收"
    );
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth);
    assert!(app.status.contains("只读"), "实得 {:?}", app.status);
}

/// 第 404 轮：对齐意图（居中/右对齐）经消息层落到分隔行。
#[test]
fn alignment_intent_reaches_the_separator_row() {
    let mut app = app_with("a,b\ncc,d\n");
    dispatch(
        &mut app,
        Message::Edit(EditOp::ToMarkdownTableAligned(
            editpad_core::md_table::MdAlign::Center,
        )),
    );
    assert!(
        app.cur_handle
            .borrow()
            .doc
            .to_text()
            .contains("| :---: | :---: |"),
        "实得 {:?}",
        app.cur_handle.borrow().doc.to_text()
    );
}

/// 第 404 轮：反向导出（表格 → CSV）经消息层落地，且一步可撤销。
#[test]
fn table_exports_back_to_csv_and_undoes() {
    let mut app = app_with("| a | b |\n| --- | --- |\n| 1 | 2 |\n");
    dispatch(&mut app, Message::Edit(EditOp::TableToDelimited(',')));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a,b\n1,2\n",
        "分隔行丢掉、竖线换成逗号"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "| a | b |\n| --- | --- |\n| 1 | 2 |\n"
    );
    // 不是表格 ⇒ 回声 + 零快照
    let mut app2 = app_with("散文\n散文\n");
    let depth = app2.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app2, Message::Edit(EditOp::TableToDelimited(',')));
    assert!(
        app2.status.contains("不是 Markdown 表格"),
        "实得 {:?}",
        app2.status
    );
    assert_eq!(app2.cur_handle.borrow().undo_stack.len(), depth);
}

#[test]
fn the_command_is_reachable_from_the_palette() {
    let app = Editpad::default();
    let entries = app.palette_all_entries();
    let row = entries
        .iter()
        .find(|e| e.command_id == Some("tool_md_table"))
        .expect("命令面板里要能找到「转为 Markdown 表格」");
    assert_eq!(row.detail, "—", "无默认键");
    assert!(!row.title.trim().is_empty());
}
