//! 第 401 轮：按分隔符对齐的应用层接线。
//!
//! 判据本身在 core（最左优先、运算符两侧不切、CJK 双宽、空行分组）与
//! editor（选区作用域、撤销）两层逐格钉过；这里钉的是**走产品入口**的那几格：
//! 编辑消息真的落到正文、跳过时状态栏说得出理由且不留快照、只读页拒收。

use super::*;

fn app_with(text: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText(text.to_owned())));
    app
}

#[test]
fn align_columns_rewrites_the_page_and_undo_restores_it() {
    let mut app = app_with("a=1\nlonger=22\n");
    dispatch(&mut app, Message::Edit(EditOp::AlignColumns));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a      = 1\nlonger = 22\n",
        "等号要落到同一列"
    );
    assert!(app.tab().dirty, "改动正文就要置脏");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a=1\nlonger=22\n",
        "一步撤销逐字节回来"
    );
}

/// 同一份文档里并排的表格与键值对：一次命令两组各自识别分隔符，都整理好。
/// （改前只认整篇一个分隔符，等号那组被静默跳过——真机自测抓到的第一版行为。）
#[test]
fn one_message_aligns_each_blank_line_group_with_its_own_delimiter() {
    let mut app = app_with("|a|bb|\n|---|---|\n|ccc|d|\n\na=1\nlonger=22\n");
    dispatch(&mut app, Message::Edit(EditOp::AlignColumns));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "| a   | bb  |\n| --- | --- |\n| ccc | d   |\n\na      = 1\nlonger = 22\n",
        "表格按竖线、键值对按等号，各成一组"
    );
}

#[test]
fn skipping_alignment_says_why_and_leaves_no_snapshot() {
    // 没有分隔符：一句回声 + 零快照
    let mut app = app_with("散文\n没有分隔符\n");
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app, Message::Edit(EditOp::AlignColumns));
    assert!(
        app.status.contains("分隔符"),
        "要说清「没找到分隔符」，实得 {:?}",
        app.status
    );
    assert_eq!(
        app.cur_handle.borrow().undo_stack.len(),
        depth,
        "没动正文就不该产快照"
    );
    // 已经对齐：另一句话 + 同样零快照
    let mut app2 = app_with("a  = 1\nbb = 2\n");
    let depth2 = app2.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app2, Message::Edit(EditOp::AlignColumns));
    assert!(
        app2.status.contains("已经"),
        "要说清「已经是这个形状」，实得 {:?}",
        app2.status
    );
    assert_eq!(app2.cur_handle.borrow().undo_stack.len(), depth2);
}

#[test]
fn read_only_pages_reject_alignment_without_touching_anything() {
    let mut app = app_with("a=1\nbb=2\n");
    dispatch(&mut app, Message::ToggleReadOnly);
    assert!(app.cur_handle.borrow().read_only, "前提：页已上锁");
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app, Message::Edit(EditOp::AlignColumns));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a=1\nbb=2\n",
        "只读总闸先拒收，正文一字不动"
    );
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth);
    assert!(
        app.status.contains("只读"),
        "被只读拦下要出声，实得 {:?}",
        app.status
    );
}

/// 第 404 轮：显式分隔符（逗号）——自动识别刻意不认逗号（散文会被排歪），
/// CSV 用这条点名命令；三种结局与自动入口同口径。
#[test]
fn explicit_comma_alignment_handles_csv_columns() {
    let mut app = app_with("a,b\nccc,d\n");
    dispatch(&mut app, Message::Edit(EditOp::AlignColumnsWith(',')));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a  , b\nccc, d\n",
        "逗号左侧只补位、右侧一格"
    );
    // 已对齐 ⇒ 回声 + 零快照
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(&mut app, Message::Edit(EditOp::AlignColumnsWith(',')));
    assert!(app.status.contains("已经"), "实得 {:?}", app.status);
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth);
    // 没有逗号 ⇒ 没找到分隔符
    let mut app2 = app_with("散文\n散文\n");
    dispatch(&mut app2, Message::Edit(EditOp::AlignColumnsWith(',')));
    assert!(app2.status.contains("分隔符"), "实得 {:?}", app2.status);
}

#[test]
fn alignment_is_reachable_from_the_command_palette() {
    let app = Editpad::default();
    let entries = app.palette_all_entries();
    let row = entries
        .iter()
        .find(|e| e.command_id == Some("tool_align_columns"))
        .expect("命令面板里要能找到「按分隔符对齐」");
    assert_eq!(row.detail, "—", "无默认键 ⇒ 键位列给占位符");
    assert!(!row.title.trim().is_empty());
}

/// 对齐命令按竖线切列，但 GFM 表格里的竖线可以用反斜杠转义（按连续反斜杠
/// 串的奇偶判定，与 markdown::split_row 同口径）。旧实现只排除 `||`，把
/// `\|` 也当列分隔符：重排时还会在反斜杠与竖线之间插入列宽填充空格，
/// 转义随之失效、格内后半段被挤成新列，预览里该行格子整体错位/丢字。
#[test]
fn aligning_markdown_table_keeps_escaped_pipes_inside_cells() {
    fn table_cells(text: &str) -> Vec<Vec<String>> {
        fn row_texts(row: &[Vec<editpad_core::markdown::MdSpan>]) -> Vec<String> {
            row.iter()
                .map(|cell| cell.iter().map(|s| s.text.as_str()).collect())
                .collect()
        }
        let blocks = editpad_core::markdown::parse_markdown(text);
        assert_eq!(blocks.len(), 1, "应仍是一张表：{text:?}");
        let editpad_core::markdown::MdBlock::Table { header, rows, .. } = &blocks[0] else {
            panic!("应解析为表格：{text:?}");
        };
        let mut all = vec![row_texts(header)];
        all.extend(rows.iter().map(|row| row_texts(row)));
        all
    }

    // 一个反斜杠：竖线是格内字符，表格仍是两列，文本 a | b 原样。
    let src = "| 项 | 值 |\n| --- | --- |\n| a \\| b | c |\n";
    let mut app = app_with(src);
    dispatch(&mut app, Message::Edit(EditOp::AlignColumns));
    let aligned = app.cur_handle.borrow().doc.to_text();
    assert_eq!(
        table_cells(&aligned),
        table_cells(src),
        "格内转义竖线不得被当成列分隔符：{aligned:?}"
    );
    assert!(
        aligned.contains("a \\| b"),
        "转义竖线必须保持紧邻、不能被填充空格劈开：{aligned:?}"
    );

    // 两个反斜杠：这是转义的反斜杠，后面的竖线是真分列——三列不能被误并成两列。
    let even = "| 项 | 值 | 说明 |\n| --- | --- | --- |\n| a \\\\| b | c |\n";
    let mut app = app_with(even);
    dispatch(&mut app, Message::Edit(EditOp::AlignColumns));
    let aligned = app.cur_handle.borrow().doc.to_text();
    assert_eq!(
        table_cells(&aligned),
        table_cells(even),
        "偶数个反斜杠后的竖线仍是真分列：{aligned:?}"
    );
}
