//! 选区文本工具（Base64/URL 编解码等）会替换选区并可能改变行数、引入异种行尾。
//!
//! 复核缺陷：`EditorCore::apply_tool` 绕过 `insert_str` 直接 `remove_range + insert`，
//! 既没把输出里的行尾归一为文档主导风格，也没在新旧行数变化时重映射书签。
//! 结果：在已有 `)` 的行号体系里留下过期/悬空书签，或把 CRLF 混进 LF 文档。
use super::*;
use crate::editor::ToolKind;
use editpad_core::{Document, LineEnding};

fn app_with_text(text: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/tool-invariants.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((Document::from_str(text), String::new(), "UTF-8".to_owned())),
        ),
    );
    app
}

fn doc_text(app: &Editpad) -> String {
    app.cur_handle.borrow().doc.to_text()
}

fn bookmarks(app: &Editpad) -> Vec<usize> {
    app.cur_handle.borrow().bookmarked_lines()
}

#[test]
fn url_decode_adding_newlines_normalizes_eol_and_shifts_bookmarks_below() {
    // 形似 Base64/百分号编码的文本在 LF 文档里解码出 CRLF：必须归一为 LF，
    // 新增的行要把下面那个书签一起下推，不能继续指着已经改名换姓的行。
    let original = "头\n%0D%0A新\n尾";
    let mut app = app_with_text(original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.select_span_quiet(1, 0, 6);
        ed.bookmarks.extend([0, 2]);
    }
    dispatch(
        &mut app,
        Message::Edit(EditOp::ApplyTool(ToolKind::ToolUrlDecode)),
    );
    assert_eq!(
        doc_text(&app),
        "头\n\n新\n尾",
        "CRLF 解码结果必须归一成文档的 LF"
    );
    assert_eq!(app.cur_handle.borrow().doc.line_ending(), LineEnding::Lf);
    assert_eq!(
        bookmarks(&app),
        vec![0, 3],
        "原行 2 的「尾」被推到新行 3，行 0 保持；解码字面量把行 3 变成行号 3"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(doc_text(&app), original, "一次工具替换仍是一步可撤销");
    assert_eq!(bookmarks(&app), vec![0, 2], "撤销把书签也还原");
}

#[test]
fn url_decode_lf_on_a_crlf_page_writes_the_documents_own_line_ending() {
    let original = "甲\r\n%0A新\r\n尾";
    let mut app = app_with_text(original);
    assert_eq!(app.cur_handle.borrow().doc.line_ending(), LineEnding::CrLf);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.select_span_quiet(1, 0, 3);
        ed.bookmarks.extend([0, 2]);
    }
    dispatch(
        &mut app,
        Message::Edit(EditOp::ApplyTool(ToolKind::ToolUrlDecode)),
    );
    assert_eq!(
        doc_text(&app),
        "甲\r\n\r\n新\r\n尾",
        "解码出的裸 LF 必须改写成该文档的 CRLF，不得混排"
    );
    assert_eq!(app.cur_handle.borrow().doc.line_ending(), LineEnding::CrLf);
    assert_eq!(bookmarks(&app), vec![0, 3], "新增行后下方书签同步下移");
}

#[test]
fn encoding_multiline_selection_into_one_line_pulls_below_bookmarks_up() {
    // 反向：把跨两行的选区编码成一行长串，文档净少两行；
    // 选区之后的「丁」原在行 3，新文档里必须落到行 2，不能留下越界行号 3。
    let original = "甲\n乙\n丙\n丁";
    let encoded = editpad_core::toolkit::base64_encode("乙\n丙".as_bytes());
    let mut app = app_with_text(original);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.select_span_quiet(1, 0, 3); // 乙 + \n + 丙
        ed.bookmarks.extend([0, 3]);
    }
    dispatch(
        &mut app,
        Message::Edit(EditOp::ApplyTool(ToolKind::ToolBase64Encode)),
    );
    assert_eq!(doc_text(&app), format!("甲\n{encoded}\n丁"));
    assert_eq!(app.cur_handle.borrow().doc.line_count(), 3);
    assert_eq!(
        bookmarks(&app),
        vec![0, 2],
        "选区下行全被收进编码串，原行 3 的「丁」上移到行 2；行 0 不动"
    );
    assert!(
        bookmarks(&app)
            .iter()
            .all(|&l| l < app.cur_handle.borrow().doc.line_count()),
        "替换后不得留下悬空书签"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(doc_text(&app), original);
    assert_eq!(bookmarks(&app), vec![0, 3], "撤销恢复原行号");
}
