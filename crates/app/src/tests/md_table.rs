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

/// 书签是行号：转表格会为表头补分隔行，同时过滤掉选区内空行。
/// 区域内书签要按真实行映射搬迁（空行丢、数据行落新行），区域后的整体平移。
#[test]
fn csv_to_table_carries_bookmarks_to_their_new_rows_and_drops_blank_lines() {
    let original = "a,bb\n\nccc,d\ntail\n";
    let mut app = app_with(original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 0 });
        ed.cursor = crate::editor::CursorPos { line: 2, col: 5 };
        ed.bookmarks.extend([0, 1, 2, 3]);
    }
    dispatch(&mut app, Message::Edit(EditOp::ToMarkdownTable));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "| a   | bb |\n| --- | --- |\n| ccc | d |\ntail\n"
    );
    assert_eq!(
        app.cur_handle.borrow().bookmarked_lines(),
        vec![0, 2, 3],
        "表头行留 0、空行书签丢弃、原数据行 2 落到新行 2、行 3 尾行仍为 3"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), original);
    assert_eq!(
        app.cur_handle.borrow().bookmarked_lines(),
        vec![0, 1, 2, 3],
        "撤销把书签也带回原行号"
    );
    // 隔离验证「空行书签必须丢弃」：不能因新坐标恰好撞上表头/数据行而蒙混。
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.bookmarks.clear();
        ed.bookmarks.insert(1);
    }
    dispatch(&mut app, Message::Edit(EditOp::ToMarkdownTable));
    assert!(
        app.cur_handle.borrow().bookmarked_lines().is_empty(),
        "空行 1 在输出里没有对应行，它自己的书签必须消失"
    );
}

#[test]
fn aligned_table_conversion_uses_the_same_bookmark_row_mapping() {
    let mut app = app_with("a,b\nc,d\ntail\n");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 0 });
        ed.cursor = crate::editor::CursorPos { line: 1, col: 3 };
        ed.bookmarks.extend([0, 1, 2]);
    }
    dispatch(
        &mut app,
        Message::Edit(EditOp::ToMarkdownTableAligned(
            editpad_core::md_table::MdAlign::Center,
        )),
    );
    assert!(app
        .cur_handle
        .borrow()
        .doc
        .to_text()
        .contains("| :---: | :---: |"));
    assert_eq!(
        app.cur_handle.borrow().bookmarked_lines(),
        vec![0, 2, 3],
        "居中对齐入口也必须搬运书签：表头 0、数据行 1→2、尾行 2→3"
    );
}

/// 反向导出会删掉分隔行与空行：分隔行/空行上的书签随行消失，数据行前移，
/// 表格之后的尾行书签按净减少行数上移，不能留在越界的旧行号。
#[test]
fn table_export_maps_rows_and_drops_separator_and_blank_bookmarks() {
    let original = "| a | b |\n\n| --- | --- |\n| 1 | 2 |\ntail\n";
    let mut app = app_with(original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 0 });
        ed.cursor = crate::editor::CursorPos { line: 3, col: 9 };
        ed.bookmarks.extend([0, 1, 2, 3, 4]);
    }
    dispatch(&mut app, Message::Edit(EditOp::TableToDelimited(',')));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "a,b\n1,2\ntail\n");
    assert_eq!(
        app.cur_handle.borrow().bookmarked_lines(),
        vec![0, 1, 2],
        "表头 0 保留、空行与分隔行书签消失、数据行 3→1、尾行 4→2"
    );
    assert!(
        app.cur_handle
            .borrow()
            .bookmarked_lines()
            .iter()
            .all(|&l| l < app.cur_handle.borrow().doc.line_count()),
        "导出后不得留下悬空书签"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), original);
    assert_eq!(
        app.cur_handle.borrow().bookmarked_lines(),
        vec![0, 1, 2, 3, 4]
    );
    // 隔离验证空行与分隔行的书签都真正丢弃（不与表头/数据行书签相撞）。
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.bookmarks.clear();
        ed.bookmarks.extend([1, 2]);
    }
    dispatch(&mut app, Message::Edit(EditOp::TableToDelimited(',')));
    assert!(
        app.cur_handle.borrow().bookmarked_lines().is_empty(),
        "空行 1 与分隔行 2 均无输出行，它们自己的书签必须全部丢弃"
    );
}

/// TSV 以制表符定列，格内的字面制表符不能被原样带出去：否则导出后同一行会
/// 被拆成比表格更多的列（表头甚至还多出半截正文），粘进表格软件整行错位。
/// TSV 没有公认的引号规则，与换行同口径折成空格，保证每行恰为表格列数。
#[test]
fn table_export_to_tsv_folds_literal_tabs_inside_cells_to_spaces() {
    let src = "| a\tb | c |\n| --- | --- |\n| 1\t2 | 3 |\n";
    let mut app = app_with(src);
    dispatch(&mut app, Message::Edit(EditOp::TableToDelimited('\t')));
    let out = app.cur_handle.borrow().doc.to_text();
    assert_eq!(
        out, "a b\tc\n1 2\t3\n",
        "格内制表符必须折成空格，不能被当成 TSV 列分隔符：{out:?}"
    );
    assert!(
        out.lines().all(|line| line.split('\t').count() == 2),
        "每行都必须恰好两列：{out:?}"
    );
}
