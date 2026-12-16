use super::tests::*;
use super::*;
// P398：全角/半角互转的转换方向
use editpad_core::toolkit::Width;

// ---------- 第 57 轮：行操作套件 ----------

#[test]
fn delete_current_line_removes_whole_line_and_is_undoable() {
    let mut c = core_with("alpha\nbeta\ngamma");
    c.cursor = CursorPos { line: 1, col: 2 }; // 行中任意列都删整行
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "alpha\ngamma");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 0 }, "光标落到删除起点");
    assert!(c.undo(), "行删除必须可撤销");
    assert_eq!(c.doc.to_text(), "alpha\nbeta\ngamma");
}

#[test]
fn delete_current_line_handles_crlf_tail_and_phantom_last_line() {
    // CRLF 文档按整行（含 \r\n 单元）删除，不留孤立 \r
    let mut c = core_with("a\r\nb\r\nc");
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "b\r\nc");
    // 尾行无行尾：删除后前一行行尾保持原样
    c.cursor = CursorPos { line: 1, col: 1 };
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "b\r\n");
    // 幻影末行（尾随行尾产生的空行）：退化为吃掉前面的换行单元
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "b");
    // 只剩一行内容：删成空文档（主流编辑器同款手感）
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "");
}

#[test]
fn delete_on_empty_document_is_noop() {
    let mut c = core_with("");
    assert!(!c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "");
}

#[test]
fn delete_current_line_on_single_newline_document_no_underflow() {
    // 文档恰为一个换行符（唯一内容就是行尾）：光标在幻影末行时
    // start == 1，旧实现直接回看 start-2 触发 usize 下溢崩溃。
    // 钉死正确形态：退化为吃掉这唯一的换行单元，删成空文档。
    let mut c = core_with("\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 0 }, "光标归零");
    assert!(c.undo(), "必须可撤销");
    assert_eq!(c.doc.to_text(), "\n");
    // 孤立 \r 同口径（ropey unicode_lines 把它当行界）
    let mut d = core_with("\r");
    d.cursor = CursorPos { line: 1, col: 0 };
    assert!(d.delete_current_lines());
    assert_eq!(d.doc.to_text(), "");
}

#[test]
fn delete_selection_spans_lines_and_col0_end_excludes_last_line() {
    let mut c = core_with("l1\nl2\nl3\nl4");
    // 选区从 l1 中间拉到 l3 行首：l3 不算触及（选区没盖到它的字符）
    c.anchor = Some(CursorPos { line: 0, col: 2 });
    c.cursor = CursorPos { line: 2, col: 0 };
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "l3\nl4");
}

#[test]
fn duplicate_line_inserts_copy_below_and_is_undoable() {
    let mut c = core_with("one\ntwo");
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.duplicate_current_lines());
    assert_eq!(c.doc.to_text(), "one\none\ntwo");
    assert_eq!(c.cursor.line, 1, "光标落到副本首行");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "one\ntwo");
}

#[test]
fn duplicate_tail_line_without_newline_terminates_copy_properly() {
    // 尾块本身无行尾：副本必须独立成行（先补主导行尾）
    let mut c = core_with("one\ntail");
    c.cursor = CursorPos { line: 1, col: 1 };
    assert!(c.duplicate_current_lines());
    assert_eq!(c.doc.to_text(), "one\ntail\ntail");
    // 空文档 / 幻影末行：无内容可复制
    let mut empty = core_with("");
    assert!(!empty.duplicate_current_lines());
}

#[test]
fn duplicate_last_real_line_of_trailing_newline_doc_no_blank_line() {
    // P80 勘误（第 60 轮书签测试揪出）：文档以换行收尾时，末真实行
    // 的块文本自带行尾，旧判定 end<len 误判「块无行尾」误补行尾，
    // 副本前凭空多出一个空行。钉死正确形态防回退。
    let mut c = core_with("one\ntwo\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    assert!(c.duplicate_current_lines());
    assert_eq!(c.doc.to_text(), "one\ntwo\ntwo\n");
    assert_eq!(c.cursor.line, 2, "光标落到副本首行");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "one\ntwo\n");
    // 末真实行为空行时同样成立（复制出独立空行，而非两个）
    let mut d = core_with("x\n\n");
    d.cursor = CursorPos { line: 1, col: 0 };
    assert!(d.duplicate_current_lines());
    assert_eq!(d.doc.to_text(), "x\n\n\n");
}

#[test]
fn move_line_swaps_with_neighbor_respects_boundaries_and_undo() {
    let mut c = core_with("a\nb\nc");
    c.cursor = CursorPos { line: 1, col: 0 };
    assert!(c.move_current_lines(true));
    assert_eq!(c.doc.to_text(), "b\na\nc");
    assert_eq!(c.cursor.line, 0);
    assert!(!c.move_current_lines(true), "已在顶行不得再动");
    assert!(c.move_current_lines(false));
    assert_eq!(c.doc.to_text(), "a\nb\nc");
    assert!(c.move_current_lines(false));
    assert_eq!(c.doc.to_text(), "a\nc\nb");
    assert!(!c.move_current_lines(false), "已在底行不得再动");
    // 边界 no-op 不产生快照：一步撤销恰好回到三行换位前
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "a\nb\nc");
}

#[test]
fn move_multi_line_block_rotates_as_a_unit_preserving_order() {
    let mut c = core_with("p\nq1\nq2\nr");
    c.anchor = Some(CursorPos { line: 1, col: 0 });
    c.cursor = CursorPos { line: 2, col: 1 };
    assert!(c.move_current_lines(true));
    assert_eq!(c.doc.to_text(), "q1\nq2\np\nr", "上移=整块与上一行换位");
    assert!(c.undo());
    assert!(c.move_current_lines(false));
    assert_eq!(c.doc.to_text(), "p\nr\nq1\nq2", "下移=整块与下一行换位");
}

#[test]
fn move_line_rebuilds_with_dominant_crlf_and_keeps_col() {
    let mut c = core_with("abcdef\r\nsecond\r\nc");
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.move_current_lines(false));
    assert_eq!(
        c.doc.to_text(),
        "second\r\nabcdef\r\nc",
        "CRLF 文档换位不产生混合行尾"
    );
    assert_eq!(c.cursor, CursorPos { line: 1, col: 3 }, "光标列尽量保持");
}

/// P258：行块重建的「末尾补回换行」判据必须看**被替换区域自身**是否以行尾
/// 收尾，而不是看区域末址等不等于文档长度。
///
/// 后果不止是少一个字节：文档以换行收尾时末真实行的 `re == text_len`，旧判据
/// 在此不补 ⇒ 行尾被吃掉，`len_lines` 随之少一行——**行号/滚动条/书签的总行数
/// 当场和屏幕对不上**，存盘也少一个换行。同一判据在 [`EditorCore::collect_line_block`]
/// 的 `nl_tail`（第 64 轮「勘误第二半」）与 P80 的 `duplicate_current_lines`
/// 都已修过，`move_current_lines` / `trim_touched_lines` 是漏抄的两份副本。
#[test]
fn line_block_rebuild_preserves_document_trailing_newline() {
    // --- 移动末行：LF 文档 ---
    let mut c = core_with("l1\nl2\nl3\n");
    c.cursor = CursorPos { line: 2, col: 0 };
    assert!(c.move_current_lines(true));
    assert_eq!(
        c.doc.to_text(),
        "l1\nl3\nl2\n",
        "把末行上移不得吃掉文档末尾换行"
    );
    assert_eq!(
        c.doc.line_count(),
        4,
        "行数不变式：末行上移前后各 4 行（含幻影末行）"
    );

    // --- 移动末行：CRLF 文档（补回的必须是主导行尾，不产生混合行尾）---
    let mut d = core_with("l1\r\nl2\r\nl3\r\n");
    d.cursor = CursorPos { line: 2, col: 0 };
    assert!(d.move_current_lines(true));
    assert_eq!(d.doc.to_text(), "l1\r\nl3\r\nl2\r\n");

    // --- 清理末行行尾空白 ---
    let mut e = core_with("a  \nb  \n");
    assert!(e.trim_touched_lines(TrimMode::Trailing));
    assert_eq!(
        e.doc.to_text(),
        "a\nb\n",
        "整篇去尾空白同样不得吃掉文档末尾换行"
    );
    let mut f = core_with("x  \ny  \n");
    f.anchor = Some(CursorPos { line: 1, col: 0 });
    f.cursor = CursorPos { line: 1, col: 1 };
    assert!(f.trim_touched_lines(TrimMode::Trailing));
    assert_eq!(f.doc.to_text(), "x  \ny\n", "只清末行时末尾换行仍在");

    // --- 反对照：原本就没有末尾换行的文档，不许被"补"出来 ---
    let mut g = core_with("l1\nl2\nl3");
    g.cursor = CursorPos { line: 2, col: 0 };
    assert!(g.move_current_lines(true));
    assert_eq!(g.doc.to_text(), "l1\nl3\nl2", "无尾随换行的文档保持无");
    let mut h = core_with("a  \nb  ");
    assert!(h.trim_touched_lines(TrimMode::Trailing));
    assert_eq!(h.doc.to_text(), "a\nb", "同理：清理不新增行尾");

    // --- 多行块整体轮换、且块尾就是文档末尾换行（幻影行未进重建列表）---
    let mut i = core_with("p\nq1\nq2\n");
    i.anchor = Some(CursorPos { line: 1, col: 0 });
    // 光标必须落在末行**列 > 0**：选区末端的 col 0 不算触及该行（既有口径），
    // 那样只剩一行参与，测不到"块尾=文档末尾换行"的形状。
    i.cursor = CursorPos { line: 2, col: 1 };
    assert!(i.move_current_lines(true));
    assert_eq!(
        i.doc.to_text(),
        "q1\nq2\np\n",
        "三行块与顶行轮换后末尾换行仍在"
    );
    assert_eq!(i.doc.line_count(), 4, "行数不变式：仍是 4 行（含幻影末行）");
}

#[test]
fn move_line_clamps_caret_column_to_the_landing_line() {
    // 多行选区且光标停在块首行时，落点行换进来的是**别的内容**（下移落 b+1
    // = 原块尾行内容），旧实现把列钳到「光标自己那一行」的长度（还含行尾），
    // 列就悬空了——下一次编辑喂给 ropey 的偏移直接越出文本长度。
    let mut c = core_with("1234567890\nx\ny");
    c.cursor = CursorPos { line: 0, col: 10 };
    c.anchor = Some(CursorPos { line: 1, col: 1 });
    assert!(c.move_current_lines(false));
    let landing = c.cursor.line;
    assert_eq!(c.doc.line_str(landing).trim_end_matches(['\r', '\n']), "x");
    assert!(
        c.cursor.col <= c.line_display_len(landing),
        "移动行后光标列必须钳到落点行：col {} > 行 {} 的显示长 {}",
        c.cursor.col,
        landing,
        c.line_display_len(landing)
    );
    // 越界列的现实后果：下一次打字即 ropey 越界
    c.insert_str("Z");
    assert!(c.doc.to_text().contains("xZ"), "钳列后打字应正常落在落点行");
}

#[test]
fn reset_document_clears_block_selection() {
    // 列块坐标属于**旧文档的坐标系**。`reset_document`（打开文件/静默重载/
    // 会话恢复都走它）复位了光标、附加光标、撤销栈、书签、查找命中、覆写与
    // 组字，却漏了 block_sel —— 块留在原地，指向新文档里不存在或无关的行。
    let mut c = core_with("1\n2\n3\n4\n5\n6\n7\n8\n9\n10");
    c.begin_block_select(CursorPos { line: 0, col: 0 });
    c.update_block_select(CursorPos { line: 9, col: 1 });
    c.finish_block_select();
    assert!(c.has_block(), "用例前提：跨 10 行的列块已建立");

    c.reset_document(editpad_core::Document::from_str("short"));

    assert!(!c.has_block(), "换文档必须作废旧坐标系的列块");
    assert!(
        !c.delete_block_content(),
        "块已作废：块删除必须是 no-op（旧代码在此按旧行号索引新文档 → ropey 越界）"
    );

    // 同款出口的第二个入口：全部替换 / JSON 格式化走 replace_whole_document
    let mut d = core_with("1\n2\n3\n4\n5\n6\n7\n8\n9\n10");
    d.begin_block_select(CursorPos { line: 0, col: 0 });
    d.update_block_select(CursorPos { line: 9, col: 1 });
    d.finish_block_select();
    d.replace_whole_document(editpad_core::Document::from_str("short"));
    assert!(!d.has_block(), "整体替换同样作废列块");
}

// ---------- 大小写转换与行首尾清理（第 58 轮） ----------

#[test]
fn convert_case_selection_scoped_and_crlf_preserved() {
    let mut c = core_with("abc\r\nDef G");
    // 跨行选区：第一行 col2 起盖到第二行 col3（"c\r\nDef"）
    c.anchor = Some(CursorPos { line: 0, col: 2 });
    c.cursor = CursorPos { line: 1, col: 3 };
    assert!(c.convert_case(CaseKind::Upper));
    // 只有选区内字符变大写；换行单元字节原样保留
    assert_eq!(c.doc.to_text(), "abC\r\nDEF G");
    assert_eq!(c.doc.line_ending(), LineEnding::CrLf, "主导行尾元数据不变");
    // 转换结果保持选中：起点不动、终点按新偏移落位
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 2 }));
    assert_eq!(
        c.cursor,
        CursorPos { line: 1, col: 3 },
        "终点=新文本结束处（'DEF'后）"
    );
    // 撤销逐字节还原
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "abc\r\nDef G");
}

#[test]
fn convert_case_without_selection_transforms_whole_document_idempotent_no_snapshot() {
    let mut c = core_with("abc\n123 中文\nx");
    c.cursor = CursorPos { line: 1, col: 1 };
    let depth = c.undo_stack.len();
    assert!(c.convert_case(CaseKind::Upper));
    assert_eq!(
        c.doc.to_text(),
        "ABC\n123 中文\nX",
        "数字/CJK 不参与大小写映射"
    );
    assert_eq!(c.cursor, CursorPos { line: 1, col: 1 }, "光标行列尽量保持");
    // 幂等 no-op：再转一次不动、不追加快照
    assert!(!c.convert_case(CaseKind::Upper));
    assert_eq!(c.undo_stack.len(), depth + 1, "幂等调用不产生撤销快照");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "abc\n123 中文\nx");
}

#[test]
fn convert_case_expanding_mapping_keeps_selection_over_result_and_undo_exact() {
    // ß→SS 是 Unicode 全量映射的加长案例：选区终点必须按新长度重算
    let mut c = core_with("aß b");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 2 }; // 选区 = "aß"
    assert!(c.convert_case(CaseKind::Upper));
    assert_eq!(c.doc.to_text(), "ASS b");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 3 },
        "终点按 SS 新长度落位"
    );
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "aß b", "加长映射撤销后逐字节还原");
    // İ→i̇（i+U+0307 组合点）同样加长，且绝不产生换行
    let mut t = core_with("İX");
    assert!(t.convert_case(CaseKind::Lower));
    assert_eq!(t.doc.to_text(), "i\u{307}x");
    assert_eq!(t.doc.line_count(), 1);
}

#[test]
fn convert_width_selection_scoped_one_to_one_and_undoable() {
    let mut c = core_with("\u{ff21}\u{ff22}\u{ff23} ｄｅｆ\r\n中文。");
    // 选区 = 行 0 的前三个全角字母
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 3 };
    assert!(c.convert_width(Width::Half));
    assert_eq!(
        c.doc.to_text(),
        "ABC ｄｅｆ\r\n中文。",
        "只转选区；空格、其余行、全角句号都不动"
    );
    // 1:1 映射 ⇒ 选区与光标原样保留
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 0 }));
    assert_eq!(c.cursor, CursorPos { line: 0, col: 3 });
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "\u{ff21}\u{ff22}\u{ff23} ｄｅｆ\r\n中文。");
}

#[test]
fn convert_width_whole_document_is_idempotent_and_keeps_cursor() {
    // 无选区 = 整份；1/全角逗号/全角空格/制表符各一处
    let mut c = core_with("a1,中。\n\u{3000}tab\tb");
    c.cursor = CursorPos { line: 1, col: 1 };
    let depth = c.undo_stack.len();
    assert!(c.convert_width(Width::Full));
    assert_eq!(
        c.doc.to_text(),
        "ａ１，中。\n\u{3000}ｔａｂ\tｂ",
        "汉字与全角句号（U+3002）不参与映射；全角空格与制表符原样"
    );
    assert_eq!(
        c.cursor,
        CursorPos { line: 1, col: 1 },
        "1:1 映射 ⇒ 光标行列不动"
    );
    // 幂等：再转一次不动、不追加快照
    assert!(!c.convert_width(Width::Full));
    assert_eq!(c.undo_stack.len(), depth + 1, "幂等调用不产生撤销快照");
    // 反向：全角回半角，全角空格归一成半角空格（单向归一，见 core 的文档）
    assert!(c.convert_width(Width::Half));
    assert_eq!(c.doc.to_text(), "a1,中。\n tab\tb");
}

#[test]
fn cjk_spacing_is_selection_scoped_and_keeps_selection_over_the_result() {
    let mut c = core_with("中文English混排\nold");
    // 选区 = 第一行整行（11 个字符）
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 11 };
    assert!(c.space_cjk_latin());
    assert_eq!(
        c.doc.to_text(),
        "中文 English 混排\nold",
        "只转选区，第二行不动"
    );
    // 结果保持选中：起点不动、终点按新长度（13）落位
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 0 }));
    assert_eq!(c.cursor, CursorPos { line: 0, col: 13 });
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "中文English混排\nold");
}

#[test]
fn cjk_punctuation_whole_document_is_idempotent_and_spares_code_like_text() {
    let mut c = core_with("今天,很好.\nfile.txt 1,000");
    c.cursor = CursorPos { line: 0, col: 1 };
    let depth = c.undo_stack.len();
    assert!(c.normalize_cjk_punctuation());
    assert_eq!(
        c.doc.to_text(),
        "今天，很好。\nfile.txt 1,000",
        "中文后的 , . 转全角；文件名的点与千分位逗号原样"
    );
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 1 },
        "无选区时光标尽量保持"
    );
    // 幂等：再跑一次不动、不追加快照
    assert!(!c.normalize_cjk_punctuation());
    assert_eq!(c.undo_stack.len(), depth + 1);
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "今天,很好.\nfile.txt 1,000");
}

// ---------- 第 401 轮：按分隔符对齐 ----------

#[test]
fn align_columns_is_selection_scoped_and_undoable() {
    let mut c = core_with("a=1\nlonger=2\nnot touched\n");
    // 选区 = 前两行（第 2 行第 8 列为止）
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 1, col: 8 };
    assert!(c.align_columns().is_ok());
    assert_eq!(
        c.doc.to_text(),
        "a      = 1\nlonger = 2\nnot touched\n",
        "只对齐选区内那两行，第三行一字不动"
    );
    // 有选区 ⇒ 结果整体重新选中：起点不动、终点按新文本长度重算
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 0 }));
    assert_eq!(c.cursor, CursorPos { line: 1, col: 10 });
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "a=1\nlonger=2\nnot touched\n");
}

#[test]
fn align_columns_whole_document_keeps_the_caret_line() {
    let mut c = core_with("|a|bb|\n|---|---|\n|ccc|d|\n");
    c.cursor = CursorPos { line: 2, col: 1 };
    assert!(c.align_columns().is_ok());
    assert_eq!(
        c.doc.to_text(),
        "| a   | bb  |\n| --- | --- |\n| ccc | d   |\n"
    );
    assert_eq!(c.cursor.line, 2, "无选区时光标留在原来那一行");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "|a|bb|\n|---|---|\n|ccc|d|\n");
}

#[test]
fn align_columns_silently_skips_and_never_snapshots() {
    // 没有分隔符：不动、不产快照
    let mut c = core_with("散文一行\n散文两行");
    let depth = c.undo_stack.len();
    assert_eq!(
        c.align_columns(),
        Err(editpad_core::align::AlignSkip::NoDelimiter)
    );
    assert_eq!(c.doc.to_text(), "散文一行\n散文两行");
    assert_eq!(c.undo_stack.len(), depth, "没动就不该有快照");
    // 已经对齐：同样不动、不产快照（否则每次点都堆一层没用的撤销）
    let mut c2 = core_with("a  = 1\nbb = 2\n");
    let depth2 = c2.undo_stack.len();
    assert_eq!(
        c2.align_columns(),
        Err(editpad_core::align::AlignSkip::AlreadyAligned)
    );
    assert_eq!(c2.undo_stack.len(), depth2);
}

#[test]
fn trim_modes_strip_unicode_whitespace_on_whole_document() {
    // 全角空格 U+3000 / NBSP / Tab 都属 Unicode White_Space 口径
    let mut c = core_with("\u{3000}a b\u{a0}\r\n\t中 文  \r\n  尾无行尾 ");
    assert!(c.trim_touched_lines(TrimMode::Trailing));
    assert_eq!(
        c.doc.to_text(),
        "\u{3000}a b\r\n\t中 文\r\n  尾无行尾",
        "去尾不动行首；文档末行无行尾的形态保持"
    );
    // 去首：LF 主导文档重建后统一主导行尾（P73 行操作同哲学）
    let mut c2 = core_with("  x\ty\r\n\t\tz  \n W");
    assert!(c2.trim_touched_lines(TrimMode::Leading));
    assert_eq!(c2.doc.to_text(), "x\ty\nz  \nW");
    // 两端都去
    let mut c3 = core_with("  a  \r\n\tb\t");
    assert!(c3.trim_touched_lines(TrimMode::Both));
    assert_eq!(c3.doc.to_text(), "a\r\nb");
}

#[test]
fn trim_selection_scope_only_touched_lines() {
    let mut c = core_with("  a\r\n  b\r\n  c");
    // 选区从第 1 行行首拉到第 2 行中间：触及行=0..=1，第 3 行不得波及
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 1, col: 2 };
    assert!(c.trim_touched_lines(TrimMode::Leading));
    assert_eq!(c.doc.to_text(), "a\r\nb\r\n  c");
}

/// 选区尾落在某行**行首**时 `touched_lines` 故意不含那一行（那一行的正文一个
/// 字符都没被选到），而光标正停在那一行上 ⇒ 清理之后光标必须还留在原地。
/// 改前那句 `clamp(a, b)` 把人从第 2 行拽进触及范围末行（第 1 行），下一次打字
/// 就落进了那一行——本操作增不了也减不了行，这道钳在这里只剩副作用。
#[test]
fn trim_does_not_move_the_caret_off_an_untouched_line() {
    let mut c = core_with("  a\n  b\n  c");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 2, col: 0 };
    assert_eq!(
        c.touched_lines(),
        (0, 1),
        "夹具自检：光标所在那一行不在触及范围里"
    );
    assert!(c.trim_touched_lines(TrimMode::Leading));
    assert_eq!(
        c.doc.to_text(),
        "a\nb\n  c",
        "触及行清掉缩进、第三行一字不动"
    );
    assert_eq!(c.cursor.line, 2, "光标不许被挪进触及范围");

    // 正对照：光标本就落在被清理的那一行上 ⇒ 行号不变、列钳到清理后的行长
    let mut d = core_with("  a\n  b\n  c");
    d.anchor = Some(CursorPos { line: 0, col: 0 });
    d.cursor = CursorPos { line: 1, col: 2 };
    assert!(d.trim_touched_lines(TrimMode::Leading));
    assert_eq!(d.cursor.line, 1, "本就在触及行上：行号照旧");
    assert_eq!(
        d.cursor.col, 1,
        "列钳到清理后的行长（那一行被削短到 1 字符）"
    );
}

#[test]
fn trim_noop_empty_and_phantom_edge_cases() {
    // 空文档：无可清理
    let mut c = core_with("");
    assert!(!c.trim_touched_lines(TrimMode::Both));
    // 全干净文档：no-op 不产快照
    let mut d = core_with("clean\r\ntoo");
    let depth = d.undo_stack.len();
    assert!(!d.trim_touched_lines(TrimMode::Both));
    assert_eq!(d.undo_stack.len(), depth, "幂等调用不产生撤销快照");
    // 幻影末行参与清理但「尾随换行」形态保持
    let mut e = core_with("x  \r\n");
    assert!(e.trim_touched_lines(TrimMode::Trailing));
    assert_eq!(e.doc.to_text(), "x\r\n");
    assert!(e.undo());
    assert_eq!(e.doc.to_text(), "x  \r\n");
}

// ---------- 第 59 轮：行排序与去重 ----------

#[test]
fn sort_lines_whole_document_both_directions_and_undo() {
    // 码点序大小写敏感：'B'(0x42) < 'a'(0x61)
    let mut c = core_with("pear\napple\nBanana");
    let depth = c.undo_stack.len();
    assert!(c.sort_lines(SortOrder::Ascending));
    assert_eq!(c.doc.to_text(), "Banana\napple\npear");
    assert_eq!(c.doc.line_count(), 3, "行数不变");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.sort_lines(SortOrder::Descending));
    assert_eq!(
        c.doc.to_text(),
        "pear\napple\nBanana",
        "对已升序文档降序=精确倒转"
    );
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 1 },
        "光标按索引钳回触及块内、列尽量保持"
    );
    // 撤销逐步逐字节还原
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "Banana\napple\npear");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "pear\napple\nBanana");
    assert_eq!(c.undo_stack.len(), depth);
}

#[test]
fn sort_lines_already_sorted_is_idempotent_no_snapshot() {
    let mut c = core_with("a\nb\nc");
    let depth = c.undo_stack.len();
    assert!(!c.sort_lines(SortOrder::Ascending), "已升序不得重复产快照");
    assert_eq!(c.undo_stack.len(), depth);
    // 单行 / 空文档 / 纯幻影：无从排序
    let mut one = core_with("solo");
    assert!(!one.sort_lines(SortOrder::Descending));
    let mut empty = core_with("");
    assert!(!empty.sort_lines(SortOrder::Ascending));
    let mut blank = core_with("\n");
    assert!(!blank.sort_lines(SortOrder::Ascending));
    assert_eq!(blank.doc.to_text(), "\n", "纯幻影文档原样保留");
}

#[test]
fn sort_lines_selection_scope_excludes_outside_lines() {
    let mut c = core_with("zeta\nalpha\nmid\nbeta\nlast");
    // 选区盖到第 2~4 行（0 起 1..=3）：首尾两行不得波及
    c.anchor = Some(CursorPos { line: 1, col: 0 });
    c.cursor = CursorPos { line: 3, col: 2 };
    assert!(c.sort_lines(SortOrder::Ascending));
    assert_eq!(c.doc.to_text(), "zeta\nalpha\nbeta\nmid\nlast");
}

#[test]
fn sort_lines_preserves_trailing_shape_and_rebuilds_dominant_eol() {
    // 文档以换行收尾：幻影末行不参与排序，尾随换行仍留在文档末尾
    let mut c = core_with("b\r\n\r\na\r\n");
    assert!(c.sort_lines(SortOrder::Ascending));
    assert_eq!(
        c.doc.to_text(),
        "\r\na\r\nb\r\n",
        "空行为真实内容排到最前，尾随换行形态保持"
    );
    // 无尾随换行的文档末行：排序后仍不以换行收尾
    let mut e = core_with("a\nzz\nb");
    assert!(e.sort_lines(SortOrder::Descending));
    assert_eq!(e.doc.to_text(), "zz\nb\na", "末行无换行的形态保持");
    // 混合行尾经重建归一到主导行尾（P9 同哲学）
    let mut f = core_with("b\r\nA\na\r\n");
    assert!(f.sort_lines(SortOrder::Ascending));
    assert_eq!(
        f.doc.to_text(),
        "A\r\na\r\nb\r\n",
        "混合行尾统一为主导 CRLF"
    );
    assert_eq!(f.doc.line_ending(), LineEnding::CrLf);
}

#[test]
fn sort_orders_by_codepoint_including_emoji_and_cjk() {
    // 4 字节 emoji（U+1F600）> CJK（U+4E2D）> ASCII，按码点一字节不乱
    let mut c = core_with("😀\n中\nA\na");
    assert!(c.sort_lines(SortOrder::Ascending));
    assert_eq!(c.doc.to_text(), "A\na\n中\n😀");
    assert!(c.sort_lines(SortOrder::Descending));
    assert_eq!(c.doc.to_text(), "😀\n中\na\nA");
}

#[test]
fn dedupe_keeps_first_occurrence_preserving_order_and_undo() {
    let mut c = core_with("b\na\nb\nc\na\nb");
    let depth = c.undo_stack.len();
    assert!(c.remove_duplicate_lines());
    assert_eq!(c.doc.to_text(), "b\na\nc", "保留首次出现，其余相对次序不变");
    assert_eq!(c.cursor.line, 0, "光标钳回块内");
    assert_eq!(c.undo_stack.len(), depth + 1, "单次去重只产一个快照");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "b\na\nb\nc\na\nb");
    assert_eq!(c.undo_stack.len(), depth, "撤销后栈深回落");
    // 文档末尾无换行且重复发生在末行：收尾形态保持
    let mut d = core_with("x\nx");
    assert!(d.remove_duplicate_lines());
    assert_eq!(d.doc.to_text(), "x");
}

#[test]
fn dedupe_selection_scope_and_crlf_rebuild() {
    let mut c = core_with("keep\r\nDUP\r\nDUP\r\nDUP\r\nkeep2");
    // 选区只盖中间三行 DUP（1..=3）
    c.anchor = Some(CursorPos { line: 1, col: 1 });
    c.cursor = CursorPos { line: 3, col: 1 };
    assert!(c.remove_duplicate_lines());
    assert_eq!(
        c.doc.to_text(),
        "keep\r\nDUP\r\nkeep2",
        "范围外行不波及，CRLF 整单元重建"
    );
    assert_eq!(c.doc.line_ending(), LineEnding::CrLf, "主导行尾元数据不变");
}

#[test]
fn dedupe_noop_unique_or_single_line_no_snapshot() {
    let mut c = core_with("one\ntwo\nthree");
    let depth = c.undo_stack.len();
    assert!(!c.remove_duplicate_lines(), "无重复不得产快照");
    assert_eq!(c.undo_stack.len(), depth);
    let mut one = core_with("only");
    assert!(!one.remove_duplicate_lines());
    let mut empty = core_with("");
    assert!(!empty.remove_duplicate_lines());
}

#[test]
fn sort_dedupe_on_phantom_line_selection_is_safe_noop() {
    // 幻影排除的守卫路径：选区恰好只有幻影末行 / 实线+幻影行首时
    // 不得整数下溢，一律安全 no-op
    let mut c = core_with("a\n");
    c.cursor = CursorPos { line: 1, col: 0 }; // 光标停在幻影行
    assert!(!c.sort_lines(SortOrder::Ascending));
    assert!(!c.remove_duplicate_lines());
    assert_eq!(c.doc.to_text(), "a\n", "文档原样保留");
    let mut d = core_with("x\ny\n");
    d.anchor = Some(CursorPos { line: 1, col: 0 });
    d.cursor = CursorPos { line: 2, col: 0 }; // 触及块=y 行（幻影行首不算触及）
    assert!(!d.sort_lines(SortOrder::Descending));
    assert!(!d.remove_duplicate_lines());
    assert_eq!(d.doc.to_text(), "x\ny\n");
}

#[test]
fn lone_carriage_return_is_a_line_break_in_ropey_terms() {
    // 主线 A（第 59 轮）口径钉子：审查中曾假设「孤立 \r 是内容、行操作
    // 吞它是缺陷」，实测证伪——ropey 把 `\r\n` / `\n` / 孤立 `\r` 都
    // 视为换行单元，P73/P75 剥离口径正确。本测试钉死该口径防回退。
    // ① 文档以孤立 \r 收尾：多出一个幻影空行，排序不得把它当真实
    //    内容搬到最前；尾随换行形态保持（归一到主导行尾；本文档
    //    CRLF×2 > 孤立\r×1，主导=CRLF）
    let mut c = core_with("c\r\nb\r\na\r");
    assert_eq!(c.doc.line_count(), 4, "孤立 \\r 是换行：其后是幻影空行");
    assert!(c.sort_lines(SortOrder::Ascending));
    assert_eq!(
        c.doc.to_text(),
        "a\r\nb\r\nc\r\n",
        "幻影不参与排序，尾随换行保持"
    );
    // ② 行移动沿用同一剥离口径（P73 原行为不变）。
    //    ⚠️ P258 改判：本格的预期值原先是 `"p\r\nz\r\nq"`——即把文档末尾那个
    //    孤立 `\r` 吃掉。那不是口径，是缺陷本身被钉成了契约：同一测试的 ① 格
    //    （`sort_lines` 走 `collect_line_block` 的 `phantom_tail` + `nl_tail`）
    //    在同样的"以孤立 \r 收尾"文档上给出 `"a\r\nb\r\nc\r\n"`，即**按主导行尾
    //    补回**。两条路径处理同一件事却给出相反结论，收口后移动与排序同口径。
    let mut d = core_with("p\r\nq\r\nz\r");
    d.cursor = CursorPos { line: 2, col: 0 };
    assert!(d.move_current_lines(true));
    assert_eq!(
        d.doc.to_text(),
        "p\r\nz\r\nq\r\n",
        "末行以孤立 \\r 收尾=有行尾的普通行：行尾按主导行尾补回，与 ① 的排序路径同口径"
    );
    assert_eq!(d.doc.line_count(), 4, "补回后行数与移动前一致");
    // ③ 清理：去首只动行首；混合行尾块经主导行尾重建（P9 口径）
    let mut e = core_with(" x\nabc\r");
    assert!(e.trim_touched_lines(TrimMode::Leading));
    assert_eq!(e.doc.to_text(), "x\nabc\n");
    // ④ 去重逐字节比对行内容（不含换行单元）
    let mut f = core_with("dup\r\nx\r\ndup");
    assert!(f.remove_duplicate_lines());
    assert_eq!(f.doc.to_text(), "dup\r\nx", "去重同样逐字节保留行内容");
}

// ---------- 第 60 轮：书签套件 ----------

#[test]
fn bookmark_toggle_and_query_basics() {
    let mut c = core_with("alpha\nbeta\ngamma\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    assert!(c.toggle_bookmark());
    assert!(c.is_bookmarked(1));
    assert_eq!(c.bookmarked_lines(), vec![1]);
    // 再按一次 = 摘除
    assert!(!c.toggle_bookmark());
    assert!(!c.is_bookmarked(1));
    assert!(c.bookmarked_lines().is_empty());
    // 多行标记仍按升序返回
    c.cursor = CursorPos { line: 2, col: 0 };
    c.toggle_bookmark();
    c.cursor = CursorPos { line: 0, col: 0 };
    c.toggle_bookmark();
    assert_eq!(c.bookmarked_lines(), vec![0, 2]);
}

#[test]
fn bookmark_next_prev_wrap_and_stay() {
    let mut c = core_with("l0\nl1\nl2\nl3\nl4\n");
    // 无书签：跳转 no-op
    assert!(!c.next_bookmark(true));
    assert_eq!(c.cursor.line, 0);
    c.cursor = CursorPos { line: 1, col: 3 };
    c.toggle_bookmark(); // bm {1}
    c.cursor = CursorPos { line: 3, col: 0 };
    c.toggle_bookmark(); // bm {1,3}
                         // 向后：3 → 回绕 1，落行首、清选区
    assert!(c.next_bookmark(true));
    assert_eq!(c.cursor.line, 1);
    assert_eq!(c.cursor.col, 0, "跳转落行首");
    assert!(c.anchor.is_none());
    // 再向后：1 → 3（正常前进）
    assert!(c.next_bookmark(true));
    assert_eq!(c.cursor.line, 3);
    // 向前：3 → 1；再向前：1 → 无更前 → 回绕 3
    assert!(c.next_bookmark(false));
    assert_eq!(c.cursor.line, 1);
    assert!(c.next_bookmark(false));
    assert_eq!(c.cursor.line, 3);
    // 唯一书签恰为当前行：两个方向都原地不动
    c.clear_bookmarks();
    c.cursor = CursorPos { line: 2, col: 1 };
    c.toggle_bookmark(); // bm {2}，光标就在行 2
    assert!(!c.next_bookmark(true));
    assert_eq!(c.cursor.line, 2);
    assert!(!c.next_bookmark(false));
    assert_eq!(c.cursor.line, 2);
    // 清空后再跳 no-op；空集合清除幂等 false
    assert!(c.clear_bookmarks());
    assert!(!c.next_bookmark(true));
    assert!(!c.clear_bookmarks());
}

#[test]
fn bookmark_toggle_enters_undo_history() {
    let mut c = core_with("a\nb\n");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.toggle_bookmark(); // 快照1 {bm:{}} → bm {0}
    c.insert_str("x"); // 快照2 {bm:{0}} → "xa\nb\n"
    c.cursor = CursorPos { line: 1, col: 0 };
    c.toggle_bookmark(); // 快照3 {bm:{0}} → bm {0,1}
    assert_eq!(c.bookmarked_lines(), vec![0, 1]);
    // 撤销书签开关：bm 回到 {0}（开关本身可撤销）
    c.undo();
    assert_eq!(c.bookmarked_lines(), vec![0]);
    // 撤销打字：打字快照同样携带书签，bm 保持 {0}
    c.undo();
    assert_eq!(c.bookmarked_lines(), vec![0]);
    assert_eq!(c.doc.to_text(), "a\nb\n");
    // 撤销第一个开关：bm 回到空
    c.undo();
    assert!(c.bookmarked_lines().is_empty());
    assert!(!c.undo(), "撤销栈已空");
}

#[test]
fn copy_marked_lines_order_dominant_eol_and_trailing_newline() {
    let mut c = core_with("one\r\ntwo\r\nthree\r\n"); // CRLF 主导
    c.cursor = CursorPos { line: 2, col: 0 };
    c.toggle_bookmark();
    c.cursor = CursorPos { line: 0, col: 0 };
    c.toggle_bookmark();
    // 升序输出、主导行尾、每行带行尾（粘贴到他处保持整行语义）
    assert_eq!(c.copy_bookmarked_lines().unwrap(), "one\r\nthree\r\n");
    // LF 主导 + emoji/CJK 行正文原样
    let mut d = core_with("🦀\n中\nx\n");
    d.cursor = CursorPos { line: 1, col: 0 };
    d.toggle_bookmark();
    assert_eq!(d.copy_bookmarked_lines().unwrap(), "中\n");
    // 无书签 None；空文档唯一空行被标 = 空正文行仍产行尾
    assert!(core_with("a\n").copy_bookmarked_lines().is_none());
    let mut e = core_with("");
    e.toggle_bookmark();
    assert_eq!(e.copy_bookmarked_lines().unwrap(), "\n");
}

#[test]
fn remove_marked_lines_disjoint_runs_and_undo_restores() {
    let mut c = core_with("a\nb\nc\nd\ne\nf\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    c.toggle_bookmark(); // 1
    c.cursor = CursorPos { line: 3, col: 0 };
    c.toggle_bookmark(); // 3（与 4 连续成段）
    c.cursor = CursorPos { line: 4, col: 0 };
    c.toggle_bookmark(); // bm {1,3,4}
    assert!(c.remove_bookmarked_lines());
    assert_eq!(c.doc.to_text(), "a\nc\nf\n", "不连续段整段删除");
    assert!(c.bookmarked_lines().is_empty(), "被删的正是全部书签行");
    assert_eq!(c.cursor.line, 1, "光标落在首个被删段起点");
    // 撤销：文本与书签一并找回
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "a\nb\nc\nd\ne\nf\n");
    assert_eq!(c.bookmarked_lines(), vec![1, 3, 4]);
    // 无书签 no-op 不产快照
    assert!(c.clear_bookmarks());
    let depth = c.undo_stack.len();
    assert!(!c.remove_bookmarked_lines());
    assert_eq!(c.undo_stack.len(), depth, "no-op 不得入栈");
}

/// P269：跨行选区**末点落在行首**时，其下的书签要上移几格。
///
/// 病灶在 `edit.rs` 的两份手写副本里：`vanished = if e.col == 0 { e.line - 1 - s.line }
/// else { e.line - s.line }`。末点在行首时该行内容确实没被吃，但它前面那个换行被
/// 吃掉了 ⇒ 编号里照样少一行，多减的那个 1 让**其下所有书签少上移一行**：琥珀圆点、
/// 滚动条刻度、`BookmarkNext` 目标，以及「删除带书签的行」（会删错一行）全跟着指错。
#[test]
fn bookmark_below_cross_line_selection_ending_at_col_zero_shifts_by_the_true_line_count() {
    let doc = "r0\nr1\nr2\nr3\nr4\n";

    // ---- A：删除选区（`delete_selection` 那一份副本）----
    let mut c = core_with(doc);
    c.cursor = CursorPos { line: 4, col: 0 };
    assert!(c.toggle_bookmark(), "书签打在最后一行真实行 r4");
    c.anchor = Some(CursorPos { line: 1, col: 0 });
    c.cursor = CursorPos { line: 3, col: 0 }; // 末点正好落在 r3 行首
    assert!(c.delete_selection());
    assert_eq!(
        c.doc.to_text(),
        "r0\nr3\nr4\n",
        "选区把 1..3 并成一条结果行：6 行（含幻影末行）变 4 行，净少 2"
    );
    assert_eq!(
        c.bookmarked_lines(),
        vec![2],
        "r4 现在是第 2 行 ⇒ 书签必须上移正好 2 格（旧写法只移 1 格 → 停在 3）"
    );

    // ---- 同一形状走插入路径、以及末点不在行首的正对照，各自单开用例：
    // 判据虽已收成一份 `vanished_lines`，但**两个调用点各自有名可指**，
    // 万一将来又被人拆成两份副本，红的那条会直接说是哪条路径丢了看守。
}

/// P269 的另一半：同一形状走**插入**路径（`insert_str` 那份副本）。
#[test]
fn bookmark_shifts_the_same_way_on_the_insert_path() {
    let mut d = core_with("r0\nr1\nr2\nr3\nr4\n");
    d.cursor = CursorPos { line: 4, col: 0 };
    assert!(d.toggle_bookmark());
    d.anchor = Some(CursorPos { line: 1, col: 0 });
    d.cursor = CursorPos { line: 3, col: 0 };
    d.insert_str("X");
    assert_eq!(d.doc.to_text(), "r0\nXr3\nr4\n");
    assert_eq!(
        d.bookmarked_lines(),
        vec![2],
        "输入路径必须与删除路径同口径（两份副本曾经各错各的）"
    );
}

/// P269 的正对照：末点**不在**行首时行为不变（旧写法这一支本来就对）。
#[test]
fn bookmark_shift_is_unchanged_when_the_selection_ends_midline() {
    // 选 `(1,0)→(3,2)` 吃掉 "r1\nr2\nr3" ⇒ 剩 "r0\n" + "\nr4\n"，r4 从 4 变 2
    let mut e = core_with("r0\nr1\nr2\nr3\nr4\n");
    e.cursor = CursorPos { line: 4, col: 0 };
    assert!(e.toggle_bookmark());
    e.anchor = Some(CursorPos { line: 1, col: 0 });
    e.cursor = CursorPos { line: 3, col: 2 };
    assert!(e.delete_selection());
    assert_eq!(e.doc.to_text(), "r0\n\nr4\n");
    assert_eq!(
        e.bookmarked_lines(),
        vec![2],
        "末点不在行首时同样少 2 行——这一支改前就是对的，本用例防我改坏它"
    );
}

#[test]
fn remove_marked_lines_crlf_last_real_line_and_phantom() {
    // 末真实行被标：块区间含其行尾，删除后前文的尾随换行保持
    //（与 Ctrl+L 同区间口径）
    let mut c = core_with("1\r\n2\r\n3\r\n");
    c.cursor = CursorPos { line: 2, col: 0 };
    c.toggle_bookmark();
    assert!(c.remove_bookmarked_lines());
    assert_eq!(c.doc.to_text(), "1\r\n2\r\n");
    // 幻影末行单独被标：退化为吃掉前面的换行单元
    let mut d = core_with("x\ny\n");
    d.cursor = CursorPos { line: 2, col: 0 };
    d.toggle_bookmark();
    assert!(d.remove_bookmarked_lines());
    assert_eq!(d.doc.to_text(), "x\ny");
    // 空文档唯一空行被标：无可删
    let mut e = core_with("");
    e.toggle_bookmark();
    assert!(!e.remove_bookmarked_lines());
    assert_eq!(e.doc.to_text(), "");
    // 文档恰为一个换行符：幻影末行被标时 start == 1，不得回看
    // start-2（旧实现 usize 下溢崩溃），退化为吃掉唯一换行单元
    let mut f = core_with("\n");
    f.cursor = CursorPos { line: 1, col: 0 };
    f.toggle_bookmark();
    assert!(f.remove_bookmarked_lines());
    assert_eq!(f.doc.to_text(), "");
}

#[test]
fn bookmark_remap_on_typing_newlines_and_selection_replace() {
    // 上方插行：书签下移
    let mut c = core_with("a\nb\nc\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    c.toggle_bookmark(); // bm{1}
    c.cursor = CursorPos { line: 0, col: 0 };
    c.insert_str("x\n");
    assert_eq!(c.doc.to_text(), "x\na\nb\nc\n");
    assert_eq!(c.bookmarked_lines(), vec![2]);
    // 下方插行：不动
    c.cursor = CursorPos { line: 4, col: 0 };
    c.insert_str("\n");
    assert_eq!(c.bookmarked_lines(), vec![2]);
    // 跨行选区替换变体 A：选区含终点行首字符（r3 后缀幸存）
    // → 终点行书签并入结果行，被替换内容（r1）的书签消失
    let mut d = core_with("r0\nr1\nr2\nr3\nr4\n");
    d.cursor = CursorPos { line: 1, col: 0 };
    d.toggle_bookmark(); // r1（将被替换掉的内容）
    d.cursor = CursorPos { line: 3, col: 0 };
    d.toggle_bookmark(); // r3（后缀幸存）
    d.cursor = CursorPos { line: 1, col: 0 };
    d.anchor = Some(CursorPos { line: 3, col: 1 });
    d.insert_str("Z");
    assert_eq!(d.doc.to_text(), "r0\nZ3\nr4\n");
    assert_eq!(
        d.bookmarked_lines(),
        vec![1],
        "r3 的书签并入结果行，r1 的随内容消失"
    );
    // 变体 B：选区止于终点行行首（该行不算触及、整行并入结果行）
    // → 其书签同样并入结果行；起点行整行被吃 → 自身书签丢弃
    let mut e = core_with("r0\nr1\nr2\nr3\nr4\n");
    e.cursor = CursorPos { line: 1, col: 0 };
    e.toggle_bookmark(); // r1
    e.cursor = CursorPos { line: 3, col: 0 };
    e.toggle_bookmark(); // r3
    e.cursor = CursorPos { line: 1, col: 0 };
    e.anchor = Some(CursorPos { line: 3, col: 0 });
    e.insert_str("Z");
    assert_eq!(e.doc.to_text(), "r0\nZr3\nr4\n");
    assert_eq!(
        e.bookmarked_lines(),
        vec![1],
        "r3 整行并入结果行 → 书签并入行1；r1 随内容消失"
    );
}

#[test]
fn bookmark_remap_on_line_suite_ops() {
    // 删行（选区跨行）：区间内书签消失，下方上移
    let mut c = core_with("0\n1\n2\n3\n4\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    c.toggle_bookmark();
    c.cursor = CursorPos { line: 4, col: 0 };
    c.toggle_bookmark(); // bm{1,4}
    c.cursor = CursorPos { line: 0, col: 0 };
    c.anchor = Some(CursorPos { line: 2, col: 1 });
    assert!(c.delete_current_lines());
    assert_eq!(c.doc.to_text(), "3\n4\n");
    assert_eq!(
        c.bookmarked_lines(),
        vec![1],
        "行1 书签随行消失，行4 上移到行1"
    );
    // 复制行：下方书签下推，副本不带书签
    let mut d = core_with("a\nb\nc\n");
    d.cursor = CursorPos { line: 0, col: 0 };
    d.toggle_bookmark();
    d.cursor = CursorPos { line: 2, col: 0 };
    d.toggle_bookmark(); // bm{0,2}
    assert!(d.duplicate_current_lines());
    assert_eq!(d.doc.to_text(), "a\nb\nc\nc\n");
    assert_eq!(d.bookmarked_lines(), vec![0, 2], "副本不带书签");
    // 移行：块内书签随内容轮转
    let mut e = core_with("p\nq\nr\ns\n");
    e.cursor = CursorPos { line: 2, col: 0 };
    e.toggle_bookmark(); // bm{2}（r）
    e.cursor = CursorPos { line: 1, col: 0 };
    assert!(e.move_current_lines(false)); // q 下移：p r q s
    assert_eq!(e.doc.to_text(), "p\nr\nq\ns\n");
    assert_eq!(e.bookmarked_lines(), vec![1], "r 的书签随内容上移");
    assert!(e.move_current_lines(true)); // r 上移回：p q r s
    assert_eq!(e.doc.to_text(), "p\nq\nr\ns\n");
    assert_eq!(e.bookmarked_lines(), vec![2]);
    // 相邻行书签换入块尾（上移时上行书签落到块尾位置）
    let mut f = core_with("p\nq\nr\n");
    f.cursor = CursorPos { line: 0, col: 0 };
    f.toggle_bookmark(); // bm{0}（p）
    f.cursor = CursorPos { line: 1, col: 0 };
    assert!(f.move_current_lines(true)); // q 上移：q p r
    assert_eq!(f.doc.to_text(), "q\np\nr\n");
    assert_eq!(f.bookmarked_lines(), vec![1], "p 的书签随内容下移");
}

#[test]
fn bookmark_remap_on_sort_and_dedup() {
    // 排序：书签跟随行内容（稳定排序排列反演映射）
    let mut c = core_with("c\na\nb\n");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.toggle_bookmark(); // c 行
    assert!(c.sort_lines(SortOrder::Ascending));
    assert_eq!(c.doc.to_text(), "a\nb\nc\n");
    assert_eq!(c.bookmarked_lines(), vec![2], "书签跟着 c 行走");
    assert!(c.sort_lines(SortOrder::Descending));
    assert_eq!(c.doc.to_text(), "c\nb\na\n");
    assert_eq!(c.bookmarked_lines(), vec![0]);
    // 去重：重复项的书签随行丢弃；首现保留项书签原位
    let mut d = core_with("x\ny\nx\nx\n");
    d.cursor = CursorPos { line: 2, col: 0 };
    d.toggle_bookmark(); // 第二个 x（重复项）
    assert!(d.remove_duplicate_lines());
    assert_eq!(d.doc.to_text(), "x\ny\n");
    assert!(d.bookmarked_lines().is_empty(), "重复项书签随行丢弃");
    let mut e = core_with("x\ny\nx\n");
    e.cursor = CursorPos { line: 0, col: 0 };
    e.toggle_bookmark(); // 首个 x（保留项）
    assert!(e.remove_duplicate_lines());
    assert_eq!(e.doc.to_text(), "x\ny\n");
    assert_eq!(e.bookmarked_lines(), vec![0], "保留项书签原位");
    // 幻影末行（块外）书签不受排序影响
    let mut f = core_with("b\na\n");
    f.cursor = CursorPos { line: 2, col: 0 };
    f.toggle_bookmark(); // 幻影行
    assert!(f.sort_lines(SortOrder::Ascending));
    assert_eq!(f.doc.to_text(), "a\nb\n");
    assert_eq!(f.bookmarked_lines(), vec![2], "幻影行号恒不变");
}

#[test]
fn bookmark_remap_on_merge_ops_and_replace_all() {
    // 回退并行：两行书签取并集落在幸存行
    let mut c = core_with("a\nb\n");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.toggle_bookmark();
    c.cursor = CursorPos { line: 1, col: 0 };
    c.toggle_bookmark(); // bm{0,1}
    c.cursor = CursorPos { line: 1, col: 0 };
    c.backspace();
    assert_eq!(c.doc.to_text(), "ab\n", "b 并上行 a，幻影末行保持");
    assert_eq!(c.bookmarked_lines(), vec![0], "并集落在幸存行");
    // 行尾 Delete 吞换行：下一行书签并入当前行
    let mut d = core_with("a\nb\n");
    d.cursor = CursorPos { line: 0, col: 1 };
    d.toggle_bookmark();
    d.delete_forward();
    assert_eq!(d.doc.to_text(), "ab\n");
    assert_eq!(d.bookmarked_lines(), vec![0]);
    // 行中 Delete 不改结构：书签不动
    let mut e = core_with("ab\ncd\n");
    e.cursor = CursorPos { line: 1, col: 0 };
    e.toggle_bookmark();
    e.cursor = CursorPos { line: 0, col: 0 };
    e.delete_forward();
    assert_eq!(e.doc.to_text(), "b\ncd\n");
    assert_eq!(e.bookmarked_lines(), vec![1]);
    // 全部替换：书签清空，撤销经快照找回
    let mut f = core_with("a\nb\n");
    f.cursor = CursorPos { line: 1, col: 0 };
    f.toggle_bookmark();
    f.replace_whole_document(editpad_core::Document::from_str("zz\n"));
    assert!(f.bookmarked_lines().is_empty());
    assert!(f.undo());
    assert_eq!(f.bookmarked_lines(), vec![1], "撤销找回整体替换前的书签");
    // 加载新文档（reset）：书签清空且撤销链已清
    let mut g = core_with("a\nb\n");
    g.cursor = CursorPos { line: 1, col: 0 };
    g.toggle_bookmark();
    g.reset_document(editpad_core::Document::from_str("q\n"));
    assert!(g.bookmarked_lines().is_empty());
}

#[test]
fn bookmark_gutter_reserves_strip_without_moving_line_numbers() {
    // 第 60 轮：gutter = 书签条带 + 间距 + 数字宽。条带加在左侧，
    // 行号右缘 = gutter − GUTTER_MIN 的 P66附 对齐契约不受影响
    //（数字盒右缘相对 gutter 右缘的偏移公式未动）。
    let c = core_with("a\nb\nc\n"); // 行数 1 位 → 取 max(3) 位
    let expect = BOOKMARK_STRIP + GUTTER_MIN + 3.0 * c.char_width();
    assert!((c.gutter_width() - expect).abs() < 1e-3, "gutter 公式漂移");
}

// ---------- 第 62 轮：行操作扩充（Tab↔空格 / 合并拆分 / 删空行） ----------

#[test]
fn tab_space_pure_helpers_match_render_tab_stops() {
    // detab：与渲染同源（TAB_STOP_COLS=4、宽字符计 2 显示列）
    assert_eq!(expand_tabs_in("\t\tX", true, TAB_STOP_COLS), "        X");
    assert_eq!(
        expand_tabs_in(" \tX", true, TAB_STOP_COLS),
        "    X",
        "悬置空格后的 Tab 补齐到下一制表位"
    );
    assert_eq!(
        expand_tabs_in("a\tb", true, TAB_STOP_COLS),
        "a\tb",
        "行首模式不碰行中 Tab"
    );
    assert_eq!(
        expand_tabs_in("a\tb", false, TAB_STOP_COLS),
        "a   b",
        "全部模式按显示列展开"
    );
    assert_eq!(
        expand_tabs_in("中\tX", false, TAB_STOP_COLS),
        "中  X",
        "宽字符占 2 列，Tab 只需补 2 格到列 4"
    );
    // entab：只有「恰好到制表位且攒够 ≥2 格」才收拢成 Tab
    assert_eq!(entab_leading_ws("    X", TAB_STOP_COLS), "\tX");
    assert_eq!(
        entab_leading_ws("   X", TAB_STOP_COLS),
        "   X",
        "不足一档保持原样（幂等）"
    );
    assert_eq!(
        entab_leading_ws("      X", TAB_STOP_COLS),
        "\t  X",
        "收一档、余两格悬置保留"
    );
    assert_eq!(
        entab_leading_ws(" \t X", TAB_STOP_COLS),
        " \t X",
        "既有 Tab 前后的零星空格不收拢（不破坏既有对齐）"
    );
    assert_eq!(
        entab_leading_ws("\u{3000}X", TAB_STOP_COLS),
        "\u{3000}X",
        "全角空格等其他空白不参与收拢"
    );
    assert_eq!(
        entab_leading_ws("  ", TAB_STOP_COLS),
        "  ",
        "整行短空白原样"
    );
}

#[test]
fn i1_strip_one_indent_unit_takes_an_explicit_width() {
    for width in [1usize, 2, 3, 4, 8] {
        assert_eq!(
            crate::editor::strip_one_indent_unit("\tx", width),
            "x",
            "既有制表符仍按一档去除：宽度 {width}"
        );
        assert_eq!(
            crate::editor::strip_one_indent_unit(&format!("{}x", " ".repeat(width)), width),
            "x",
            "恰好一档空格：宽度 {width}"
        );
        assert_eq!(
            crate::editor::strip_one_indent_unit(&format!("{}x", " ".repeat(width + 2)), width,),
            "  x",
            "只有一档宽度被去掉、余下空格保留：宽度 {width}"
        );
        assert_eq!(
            crate::editor::strip_one_indent_unit("x", width),
            "x",
            "无空白不动"
        );
        assert_eq!(
            crate::editor::strip_one_indent_unit("\u{3000}x", width),
            "\u{3000}x",
            "全角空格不是缩进档，任何宽度都不剥"
        );
    }
}

#[test]
fn convert_tabs_spaces_scopes_noop_and_bookmarks() {
    // 有选区只转触及行
    let mut c = core_with("\tX\nY\tZ\n");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.convert_tabs_spaces(TabSpaceKind::AllTabsToSpaces));
    assert_eq!(c.doc.to_text(), "    X\nY\tZ\n", "范围外行不被波及");
    // 无选区转全文
    assert!(c.convert_tabs_spaces(TabSpaceKind::AllTabsToSpaces));
    assert_eq!(c.doc.to_text(), "    X\nY   Z\n");
    // 幂等 no-op 不产快照（第二次已无 Tab）
    let snaps = c.undo_stack.len();
    assert!(!c.convert_tabs_spaces(TabSpaceKind::AllTabsToSpaces));
    assert_eq!(c.undo_stack.len(), snaps, "no-op 不得产快照");
    // 行数不变的恒等映射：书签原位保留
    let mut d = core_with("\ta\nb\n");
    d.cursor = CursorPos { line: 1, col: 0 };
    d.toggle_bookmark();
    assert!(d.convert_tabs_spaces(TabSpaceKind::LeadingTabsToSpaces));
    assert_eq!(d.doc.to_text(), "    a\nb\n");
    assert_eq!(d.bookmarked_lines(), vec![1], "恒等映射书签不动");
    // 空格→制表符：整档收拢、不足一档保持
    let mut e = core_with("    a\n  b\n");
    assert!(e.convert_tabs_spaces(TabSpaceKind::LeadingSpacesToTabs));
    assert_eq!(e.doc.to_text(), "\ta\n  b\n");
}

#[test]
fn merge_lines_block_next_line_and_phantom() {
    // 触及块合成一行：各段 trim 后单空格连接，空白行消失
    let mut c = core_with("alpha\n beta \n\ngamma\ndelta\n");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 2, col: 1 }; // 触及 0..=2 行
    assert!(c.merge_lines());
    assert_eq!(c.doc.to_text(), "alpha beta\ngamma\ndelta\n");
    // 无选区 = 当前行并入下一行；末行无从并 → no-op
    let mut d = core_with("one\ntwo\nthree");
    d.cursor = CursorPos { line: 1, col: 1 };
    assert!(d.merge_lines());
    assert_eq!(d.doc.to_text(), "one\ntwo three");
    assert!(!d.merge_lines(), "末行没有下一行可并");
    // 幻影末行不参与合并，尾随换行形态保持（光标落行 2 行首才触及
    // 行 0..=1——选区字节半开口径）
    let mut e = core_with("x\ny\n");
    e.anchor = Some(CursorPos { line: 0, col: 0 });
    e.cursor = CursorPos { line: 2, col: 0 };
    assert!(e.merge_lines());
    assert_eq!(e.doc.to_text(), "x y\n");
    // CRLF 文档：主导行尾重建不产混合尾
    let mut f = core_with("a\r\nb\r\n");
    f.cursor = CursorPos { line: 0, col: 0 };
    assert!(f.merge_lines());
    assert_eq!(f.doc.to_text(), "a b\r\n");
}

#[test]
fn merge_lines_bookmark_collapse_and_below_shift() {
    // 并入行的书签随内容消失；撤销经快照整体找回
    let mut c = core_with("a\nbb\nccc\nlow\n");
    c.cursor = CursorPos { line: 2, col: 0 };
    c.toggle_bookmark(); // 将被并入的行
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 2, col: 3 };
    assert!(c.merge_lines());
    assert_eq!(c.doc.to_text(), "a bb ccc\nlow\n");
    assert!(c.bookmarked_lines().is_empty(), "并入行书签丢弃");
    // 块外下方行书签随净减行数上移：low 原行 3 → 行 1
    let mut d = core_with("p\nq\nr\nlow\n");
    d.cursor = CursorPos { line: 3, col: 0 };
    d.toggle_bookmark();
    // 触及块 0..=2（光标列 >0 才「触及」第 2 行——选区字节半开口径）
    d.anchor = Some(CursorPos { line: 0, col: 0 });
    d.cursor = CursorPos { line: 2, col: 1 };
    assert!(d.merge_lines());
    assert_eq!(d.doc.to_text(), "p q r\nlow\n");
    assert_eq!(d.bookmarked_lines(), vec![1], "块外书签按行数增量平移");
    assert!(d.undo());
    assert_eq!(d.bookmarked_lines(), vec![3], "撤销整体回滚");
}

#[test]
fn split_line_cursor_selection_and_noop() {
    // 无选区：光标处断行，光标落后半段行首
    let mut c = core_with("abcd\n");
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.split_line());
    assert_eq!(c.doc.to_text(), "ab\ncd\n");
    assert_eq!(c.cursor, CursorPos { line: 1, col: 0 });
    // 空行正中断行：与回车同款——凭空多出一个空行（不是 no-op）
    let mut d = core_with("a\n\nb\n");
    d.cursor = CursorPos { line: 1, col: 0 };
    assert!(d.split_line());
    assert_eq!(d.doc.to_text(), "a\n\n\nb\n", "原尾随换行保持");
    // 选区独立成行：前后残文各留原行
    let mut e = core_with("one two three\n");
    e.anchor = Some(CursorPos { line: 0, col: 4 });
    e.cursor = CursorPos { line: 0, col: 7 };
    assert!(e.split_line());
    assert_eq!(e.doc.to_text(), "one \ntwo\n three\n");
    assert_eq!(e.cursor, CursorPos { line: 1, col: 0 });
    // CRLF 文档用主导行尾断行
    let mut f = core_with("ab\r\ncd\r\n");
    f.cursor = CursorPos { line: 0, col: 1 };
    assert!(f.split_line());
    assert_eq!(f.doc.to_text(), "a\r\nb\r\ncd\r\n");
}

#[test]
fn line_body_without_eol_strips_the_full_break_set() {
    // R-22 的同族第五处：ropey 的 `line()` 带行尾，而这里把「一行的内容」交给
    // 合并／排序／去重／复制命中行／拆行比对。旧写法只剥 `\r\n`/`\n`/`\r` 三种
    // ⇒ VT/FF/NEL/LS/PS 结尾的行把行界字符当成正文带回去（合并行拼出双分隔符、
    // 复制多一个空行）。剥法复用 core 的 `trim_line_breaks` 那一份。
    let rows = [
        ("a\n", "a", "控制行：纯 LF"),
        ("a\r\n", "a", "控制行：CRLF 配对只剥一次"),
        ("a\r", "a", "控制行：孤立 CR"),
        ("a\u{000B}", "a", "VT"),
        ("a\u{000C}", "a", "FF"),
        ("a\u{0085}", "a", "NEL"),
        ("a\u{2028}", "a", "LS"),
        ("a\u{2029}", "a", "PS"),
        ("a", "a", "末行没有行尾：一字不剥"),
        ("a b\u{000B}", "a b", "行内有空白，尾部仍只剥行界"),
        ("", "", "空文档的末行"),
    ];
    for (doc, want_body, why) in rows {
        let c = core_with(doc);
        assert_eq!(
            c.line_body_without_eol(0),
            want_body,
            "{why}：行内容不该带行界字符"
        );
    }
}

#[test]
fn split_line_crlf_multiline_selection_leaves_no_stray_cr() {
    // R-22 的另一半：切分要按行界**配对**收口。旧写法先把选区 normalize 到主导
    // 行尾、再 `split('\n')` ⇒ CRLF 的前半 `\r` 留在片段尾部，而片段之间又用主导
    // 行尾 "\r\n" 重新 join ⇒ 正文里多出 "X\r\r\n"＝一个凭空空行（行数与书签映射
    // 都按少算的那几格走）。控制行＝同形状的纯 LF 文档，改前改后必须一字不差。
    let mut lf = core_with("aX\nYb\n");
    lf.anchor = Some(CursorPos { line: 0, col: 1 });
    lf.cursor = CursorPos { line: 1, col: 1 };
    assert!(lf.split_line());
    assert_eq!(lf.doc.to_text(), "a\nX\nY\nb\n", "纯 LF：本次改动零影响");
    assert_eq!(lf.doc.line_count(), 5, "含行尾产生的末空行");

    let mut c = core_with("aX\r\nYb\r\n");
    c.anchor = Some(CursorPos { line: 0, col: 1 });
    c.cursor = CursorPos { line: 1, col: 1 };
    assert!(c.split_line());
    assert_eq!(c.doc.to_text(), "a\r\nX\r\nY\r\nb\r\n");
    assert_eq!(
        c.doc.line_count(),
        5,
        "CRLF 文档拆行不得凭空多出一个空行（旧写法得 6 行：\"X\\r\" 与 \"\\r\\n\" 之间那格）"
    );
}

#[test]
fn split_line_treats_exotic_breaks_like_the_dominant_one() {
    // 同一条命令、同一个行结构，分隔符是 LF／VT／LS 必须给同一张结果表：
    // 旧写法 `split('\n')` 只在 LF 处切开，VT/LS 留在片段里 ⇒ `middle.len()` 少算
    // ⇒ 块内书签映射按错的行数记账（选区内部明明有 3 个行界却只当 1 行搬）。
    // 参照格＝纯 LF，那是改前改后都不变的既定行为。
    let mut reference: Option<(String, Vec<String>, Vec<usize>, String)> = None;
    for sep in ['\n', '\u{000B}', '\u{2028}'] {
        let mut c = core_with(&format!("a{sep}b{sep}c{sep}d\n"));
        c.cursor = CursorPos { line: 2, col: 0 };
        c.toggle_bookmark();
        c.anchor = Some(CursorPos { line: 0, col: 1 });
        c.cursor = CursorPos { line: 3, col: 1 };
        assert!(c.split_line(), "分隔符 {sep:?}：拆行必须落地");
        let bodies: Vec<String> = (0..c.doc.line_count())
            .map(|i| c.line_body_without_eol(i))
            .collect();
        let bm = c.bookmarked_lines();
        assert_eq!(bm.len(), 1, "分隔符 {sep:?}：书签不多不少一条");
        let got = (
            c.doc.to_text(),
            bodies,
            bm.clone(),
            c.line_body_without_eol(bm[0]),
        );
        match &reference {
            None => {
                assert_eq!(
                    got.0, "a\n\nb\nc\nd\n\n",
                    "参照格（纯 LF）钉住改前行为，免得整族一起漂"
                );
                reference = Some(got);
            }
            Some(want) => assert_eq!(
                &got, want,
                "分隔符 {sep:?} 应与纯 LF 同结论（行结构相同，只有分隔符字节不同）"
            ),
        }
    }
}

#[test]
fn split_line_bookmark_shifts_below_block() {
    // 摘出行首片段：块 [0..=0] 由 1 行变 3 行，块外 low 书签 +2
    let mut c = core_with("aXb\nlow\n");
    c.cursor = CursorPos { line: 1, col: 0 };
    c.toggle_bookmark();
    c.anchor = Some(CursorPos { line: 0, col: 1 });
    c.cursor = CursorPos { line: 0, col: 2 };
    assert!(c.split_line());
    assert_eq!(c.doc.to_text(), "a\nX\nb\nlow\n");
    assert_eq!(c.bookmarked_lines(), vec![3], "块外书签随行数增量下移");
    assert!(c.undo());
    assert_eq!(c.bookmarked_lines(), vec![1]);
}

#[test]
fn p463_deleting_empty_lines_from_an_empty_document_has_no_consequences() {
    // 空文档＝`collect_line_block` 给一行、且那一行是空的 ⇒ `kept` 少一行 ⇒ 走过
    // 「全删空」的特殊形态走进 `apply_line_block`：重建串为空、`push_nl` 被算成 false，
    // 于是**文档一字未动**，却照样 snapshot、返回 true。
    // 后果（`update/edit.rs` 那一层）＝置脏、排一次自动保存、撤销栈多一个空组
    // ——用户看到新建的空白页标题上出现"已修改"，第一下 Ctrl+Z 像没反应。
    for kind in [BlankKind::Empty, BlankKind::Whitespace] {
        let mut c = core_with("");
        assert!(!c.delete_empty_lines(kind), "{kind:?}：空文档没有可删的行");
        assert_eq!(c.doc.to_text(), "", "{kind:?}");
        assert!(
            !c.undo(),
            "{kind:?}：没有后果的动作不该有状态后果（P351 口径）"
        );
    }
    // 反面对照不许跟着收窄：单行文档里真有一个空行可删时照旧动手
    let mut one = core_with("\n");
    assert!(
        one.delete_empty_lines(BlankKind::Empty),
        "{:?} 档：这里确实少一个字节",
        one.doc.to_text()
    );
    assert_eq!(one.doc.to_text(), "");

    // 只含空白的一行同理：Whitespace 档删它＝真改动，Empty 档不动它＝真 no-op
    let mut ws = core_with(" ");
    assert!(
        !ws.delete_empty_lines(BlankKind::Empty),
        "严格口径不认纯空白行 ⇒ no-op"
    );
    assert!(!ws.undo(), "严格口径那一下不许入栈");
    assert!(ws.delete_empty_lines(BlankKind::Whitespace));
    assert_eq!(ws.doc.to_text(), "");
}

#[test]
fn delete_empty_lines_modes_scope_and_bookmarks() {
    // 严格口径只删零字符行；幻影末行不参与、尾随换行保持
    let mut c = core_with("a\n\nb\n \n\n");
    assert!(c.delete_empty_lines(BlankKind::Empty));
    assert_eq!(c.doc.to_text(), "a\nb\n \n", "\" \" 行在严格口径下幸存");
    // 含空白口径把纯空白行一并删掉（删到文档尾：保留末行行尾形态）
    let mut d = core_with("a\n\nb\n \n\n");
    assert!(d.delete_empty_lines(BlankKind::Whitespace));
    assert_eq!(d.doc.to_text(), "a\nb\n");
    // 块夹在内容中间且全删空：必须补一个衔接换行，前后不得粘连
    let mut g = core_with("a\n\n\nb");
    assert!(g.delete_empty_lines(BlankKind::Empty));
    assert_eq!(g.doc.to_text(), "a\nb", "中段全删空补一个衔接符");
    // 选区限定作用域（光标落行 2 行首=字节止于行 1 末，触及 0..=1；
    // 半开口径：光标在行首不「触及」该行本身）
    let mut e = core_with("\n\nkeep\n\n\n");
    e.anchor = Some(CursorPos { line: 0, col: 0 });
    e.cursor = CursorPos { line: 2, col: 0 };
    assert!(e.delete_empty_lines(BlankKind::Empty));
    assert_eq!(e.doc.to_text(), "keep\n\n\n", "文档头空块全删不补衔接符");
    // 书签跟随幸存行压缩上移；无可删时 no-op
    let mut f = core_with("x\n\ny\nz\n");
    f.cursor = CursorPos { line: 2, col: 0 };
    f.toggle_bookmark(); // y 行
    assert!(f.delete_empty_lines(BlankKind::Empty));
    assert_eq!(f.doc.to_text(), "x\ny\nz\n");
    assert_eq!(f.bookmarked_lines(), vec![1], "幸存行书签随压缩上移");
    let snaps = f.undo_stack.len();
    assert!(!f.delete_empty_lines(BlankKind::Whitespace));
    assert_eq!(f.undo_stack.len(), snaps);
}

/// 无选区〔删除空行〕的块边界取的是**旧**末行（幻影行）。`shift_bookmarks_below`
/// 只搬边界之上的行 ⇒ 恰在幻影行上的那条书签原地留着；F2 再跳过去就把光标送到
/// 越界行号，下一次打字在 `line_to_char` 处 panic。
#[test]
fn deleting_empty_lines_drops_a_bookmark_on_the_phantom_row() {
    let mut c = core_with("a\n\n\n\n");
    let phantom = c.doc.line_count() - 1;
    assert_eq!(phantom, 4, "夹具自证：末尾确实是幻影行");
    c.cursor = CursorPos {
        line: phantom,
        col: 0,
    };
    assert!(c.toggle_bookmark());
    assert_eq!(
        c.bookmarked_lines(),
        vec![phantom],
        "夹具自证：幻影行已标记"
    );

    assert!(c.delete_empty_lines(BlankKind::Empty));
    assert_eq!(c.doc.to_text(), "a\n");
    assert!(
        c.bookmarked_lines().iter().all(|&l| l < c.doc.line_count()),
        "行数收缩后不得留下悬空书签：{:?}（行数 {}）",
        c.bookmarked_lines(),
        c.doc.line_count()
    );
    // 后果那半：导航不许把光标送到越界行，后续编辑不许 panic
    assert!(!c.next_bookmark(true), "没有可用书签了");
    assert!(c.cursor.line < c.doc.line_count());
    c.insert_str("x");
    assert_eq!(c.doc.to_text(), "a\nx", "光标收敛到末行后照常打字");

    // 兜底那一半：即便别处塞进悬空行号（文档变短与再映射之间没有全局锁），
    // 导航也不许把它当落点
    c.bookmarks.insert(99);
    assert!(!c.next_bookmark(true), "悬空行号不参与跳转");
    assert!(c.cursor.line < c.doc.line_count());
}

#[test]
fn selection_display_len_matches_len_chars_semantics() {
    // 单行：纯列差
    let mut c = core_with("hello world\n");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 0, col: 5 };
    assert_eq!(c.selection_display_len(), Some(5));
    // 跨行 LF：换行计 1——「b+\n + cd+\n + e」= 6
    let mut d = core_with("ab\ncd\nef\n");
    d.anchor = Some(CursorPos { line: 0, col: 1 });
    d.cursor = CursorPos { line: 2, col: 1 };
    assert_eq!(
        d.selection_display_len(),
        Some(6),
        "与查找命中 len_chars 同口径"
    );
    // CRLF：\r\n 整体计 1——「b + \r\n + c」= 3
    let mut e = core_with("ab\r\ncd\r\n");
    e.anchor = Some(CursorPos { line: 0, col: 1 });
    e.cursor = CursorPos { line: 1, col: 1 };
    assert_eq!(e.selection_display_len(), Some(3));
    // 无选区 → None
    let g = core_with("abc");
    assert_eq!(g.selection_display_len(), None);
}

#[test]
fn insert_date_time_format_and_edit_pipeline() {
    let mut c = core_with("log: \n");
    c.cursor = CursorPos { line: 0, col: 5 };
    let stamp = c.insert_date_time();
    // 格式钉子：YYYY-MM-DD HH:MM（16 字符、分隔符位固定）
    assert_eq!(stamp.len(), 16, "{stamp}");
    let b = stamp.as_bytes();
    assert_eq!((b[4], b[7], b[10], b[13]), (b'-', b'-', b' ', b':'));
    assert!(stamp.as_bytes()[..16]
        .iter()
        .all(|&x| x.is_ascii_digit() || x == b'-' || x == b' ' || x == b':'));
    assert_eq!(c.doc.to_text(), format!("log: {stamp}\n"), "插在光标处");
    assert!(!c.undo_stack.is_empty(), "插入是真实编辑，产快照");
    // 撤销完整移除时间戳
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "log: \n");
}

#[test]
fn toggle_line_comment_wrap_unwrap_roundtrip() {
    // 默认语法（未设置语言）→ `//`；空行不参与
    let mut c = core_with("alpha\nbeta\n\ngamma");
    assert!(c.toggle_line_comment());
    assert_eq!(c.doc.to_text(), "// alpha\n// beta\n\n// gamma");
    // 全部已注释 → 去一层（往返幂等）
    assert!(c.toggle_line_comment());
    assert_eq!(c.doc.to_text(), "alpha\nbeta\n\ngamma");
    // 缩进保留、插在首个非空白前；混合块按「非全注释」统一加
    let mut d = core_with("  indented\nplain\n");
    assert!(d.toggle_line_comment());
    assert_eq!(d.doc.to_text(), "  // indented\n// plain\n");
    // 剥层时连紧随的一个空格一起剥，多余空格保留
    let mut e = core_with("// nospace\n//  keeps double\n");
    assert!(e.toggle_line_comment());
    assert_eq!(e.doc.to_text(), "nospace\n keeps double\n");
    // 已是注释态的判定看缩进后前缀：整块已注释才剥
    let mut f = core_with("// a\nb\n");
    assert!(f.toggle_line_comment());
    assert_eq!(f.doc.to_text(), "// // a\n// b\n");
    // 无变化 no-op 不产快照（空文档）
    let mut g = core_with("");
    assert!(!g.toggle_line_comment());
}

#[test]
fn toggle_block_comment_wraps_and_unwraps_the_touched_lines() {
    // 无选区＝**整篇**（`collect_line_block` 在 anchor 为空时给 (0, count-1)，
    // 行注释多年也是这条）。我第一版把这里写成"只作用当前行"，测试直接打回：
    // 左值 `/*alpha\nbeta*/` 就是整篇被包的形状。
    let mut c = core_with("alpha\nbeta\n");
    c.set_language_by_name(Some("Java"));
    c.cursor = CursorPos { line: 0, col: 0 };
    assert!(c.toggle_block_comment());
    assert_eq!(c.doc.to_text(), "/*alpha\nbeta*/\n");
    assert!(c.toggle_block_comment());
    assert_eq!(c.doc.to_text(), "alpha\nbeta\n", "再按一次必须逐字回到原样");

    // 只要包一行就**得选一行**：选区限定首行。
    // ⚠️ 第二下必须**重新框好同一段**再按——`apply_line_block` 收尾会把 anchor 清成
    // None（这条骨架行注释也共用多年，不是本轮新语义），所以"连按两次"的第二下
    // 默认作用范围是整篇而不是刚才那一段。真窗口的观感（连按两次该不该退回原范围）
    // 已记进 docs/days 与手测清单，等用户点单要不要改这条既有语义。
    let mut s = core_with("alpha\nbeta\n");
    s.set_language_by_name(Some("Java"));
    s.anchor = Some(CursorPos { line: 0, col: 0 });
    s.cursor = CursorPos { line: 0, col: 5 };
    assert!(s.toggle_block_comment());
    assert_eq!(
        s.doc.to_text(),
        "/*alpha*/\nbeta\n",
        "选区只碰首行就只包首行"
    );
    s.anchor = Some(CursorPos { line: 0, col: 0 });
    s.cursor = CursorPos { line: 0, col: 9 };
    assert!(s.toggle_block_comment());
    assert_eq!(
        s.doc.to_text(),
        "alpha\nbeta\n",
        "同一范围再按一次必须剥回来"
    );

    // 跨三行选区：开标记落首行缩进后、闭标记接末行正文尾；一次撤销整组收回
    let mut d = core_with("alpha\nbeta\ngamma\n");
    d.set_language_by_name(Some("Java"));
    d.anchor = Some(CursorPos { line: 0, col: 0 });
    d.cursor = CursorPos { line: 2, col: 5 };
    assert!(d.toggle_block_comment());
    assert_eq!(d.doc.to_text(), "/*alpha\nbeta\ngamma*/\n");
    assert!(d.undo());
    assert_eq!(
        d.doc.to_text(),
        "alpha\nbeta\ngamma\n",
        "一次写回＝一个撤销组，不许剥两次才回原样"
    );

    // 缩进保留：开标记插在缩进**之后**，不把行首空白卷进注释里
    let mut e = core_with("    indented\n");
    e.set_language_by_name(Some("Java"));
    assert!(e.toggle_block_comment());
    assert_eq!(e.doc.to_text(), "    /*indented*/\n");
    assert!(e.toggle_block_comment());
    assert_eq!(e.doc.to_text(), "    indented\n");

    // 整块没有非空白字符 ⇒ 拒绝（不许插出一对空标记）；空文档同一条
    let mut blank = core_with("   \n");
    blank.set_language_by_name(Some("Java"));
    assert!(!blank.toggle_block_comment(), "纯空白块该拒绝");
    assert_eq!(blank.doc.to_text(), "   \n");
    let mut g = core_with("");
    g.set_language_by_name(Some("Java"));
    assert!(!g.toggle_block_comment(), "空文档 no-op，不产快照");
}

#[test]
fn toggle_block_comment_inserts_the_pair_verbatim() {
    // ⚠️ 这条盯的是"不自己补空格"：现量里 HTML 的成对标记**自带那截空格**
    // （`"<!-- "` 与 `" -->"`），而 C 家族不带（`"/*"`／`"*/"`）。
    // 动作层若统一补一个空格，两种语言就是两种错——HTML 会写成 `<!--  x  -->`。
    let mut h = core_with("正文\n");
    h.set_language_by_name(Some("HTML"));
    assert!(h.toggle_block_comment());
    assert_eq!(
        h.doc.to_text(),
        "<!-- 正文 -->\n",
        "HTML 的标记自带空格，原样插"
    );
    assert!(h.toggle_block_comment());
    assert_eq!(h.doc.to_text(), "正文\n");

    // Lua 用的是长括号那一形，两侧都不带空格
    let mut l = core_with("local x = 1\n");
    l.set_language_by_name(Some("Lua"));
    assert!(l.toggle_block_comment());
    assert_eq!(l.doc.to_text(), "--[[local x = 1--]]\n");
    assert!(l.toggle_block_comment());
    assert_eq!(l.doc.to_text(), "local x = 1\n");

    // 我们自嵌的 PowerShell：内置包没有这门，标记来自手写表那一行
    let mut p = core_with("Get-Process\n");
    p.set_language_by_name(Some("Editpad PowerShell"));
    assert!(p.toggle_block_comment());
    assert_eq!(p.doc.to_text(), "<#Get-Process#>\n");
    assert!(p.toggle_block_comment());
    assert_eq!(p.doc.to_text(), "Get-Process\n");
}

#[test]
fn toggle_block_comment_refuses_syntaxes_without_a_usable_pair() {
    // 三类拒绝各有各的理由，名单由 core 那张表与两条规则给出：
    for (name, why) in [
        ("Python", "内置没有成对标记"),
        ("YAML", "内置没有成对标记"),
        ("Bourne Again Shell (bash)", "内置没有成对标记"),
        ("Makefile", "内置没有成对标记"),
        ("Plain Text", "不是代码"),
        ("Editpad Log", "自嵌语法，metadata 给不出"),
        ("JSON", "否决表：内置给了 /* */ 而严格 JSON 没有注释"),
        ("Ruby", "否决表：=begin/=end 必须顶格，插在缩进后是坏代码"),
        ("MATLAB", "形状否决：%{ 与 %} 必须各自独占一行"),
    ] {
        let mut c = core_with("body\n");
        c.set_language_by_name(Some(name));
        assert!(!c.toggle_block_comment(), "{name} 该拒绝：{why}");
        assert_eq!(c.doc.to_text(), "body\n", "{name} 不许动正文");
    }
    // 对照：同一份正文换成 Java 就**该**成功——证明拒绝来自判据而不是动作本身坏了
    let mut j = core_with("body\n");
    j.set_language_by_name(Some("Java"));
    assert!(j.toggle_block_comment());
    assert_eq!(j.doc.to_text(), "/*body*/\n");
    // 没判出语言的页（纯文本路径）同样拒绝
    let mut n = core_with("body\n");
    assert!(!n.toggle_block_comment(), "未命名/纯文本页一个字都不写");
    assert_eq!(n.doc.to_text(), "body\n");
}

#[test]
fn toggle_line_comment_refuses_syntaxes_without_a_line_prefix() {
    // 第 315 轮 C6：Markdown 没有行注释前缀。改前它落进前缀表的 `_ => "//"`，
    // 按一次 Ctrl+Q 就往正文里插两个斜杠
    let mut c = core_with("正文\n");
    c.set_language_by_name(Some("Markdown"));
    assert!(!c.toggle_line_comment(), "该报 no-op");
    assert_eq!(c.doc.to_text(), "正文\n", "一个字都不动");
    // 对照：同一行在 Python 页照常加 `# `——前缀表本身没坏
    c.set_language_by_name(Some("Python"));
    assert!(c.toggle_line_comment());
    assert_eq!(c.doc.to_text(), "# 正文\n");
}

#[test]
fn toggle_line_comment_prefix_follows_syntax() {
    // Python → #；行数不变 → 书签原位
    let mut c = core_with("x = 1\ny = 2\n");
    c.set_language_by_name(Some("Python"));
    assert_eq!(c.highlight_syntax_name().as_deref(), Some("Python"));
    c.cursor = CursorPos { line: 1, col: 0 };
    c.toggle_bookmark();
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 1, col: 5 };
    assert!(c.toggle_line_comment());
    assert_eq!(c.doc.to_text(), "# x = 1\n# y = 2\n");
    assert_eq!(c.bookmarked_lines(), vec![1], "恒等映射书签不动");
}

#[test]
fn p450_toggle_line_comment_reaches_the_other_comment_families() {
    // 判据住在 core（`line_comment_prefix`），这里验的是它真被 Ctrl+Q 这条路吃到。
    // 改前那张表挂的是小写 VS Code 名（bash/shellscript/toml/ini/properties），
    // syntect 内置实名一个都对不上 ⇒ 下面每一行都曾落进 `//`。
    for (name, src, want) in [
        ("Bourne Again Shell (bash)", "echo hi\n", "# echo hi\n"),
        ("Makefile", "all:\n", "# all:\n"),
        ("Editpad TOML", "a = 1\n", "# a = 1\n"),
        ("Haskell", "main = return ()\n", "-- main = return ()\n"),
        ("Lisp", "(defun f () 1)\n", "; (defun f () 1)\n"),
        ("MATLAB", "x = 1;\n", "% x = 1;\n"),
        ("Batch File", "echo hi\n", ":: echo hi\n"),
    ] {
        let mut c = core_with(src);
        c.set_language_by_name(Some(name));
        assert_eq!(
            c.highlight_syntax_name().as_deref(),
            Some(name),
            "{name} 前置"
        );
        assert!(c.toggle_line_comment(), "{name} 该动手");
        assert_eq!(c.doc.to_text(), want, "{name}");
        // 再按一次必须剥干净（回到原文），否则前缀表与剥前缀那条路不同名
        assert!(c.toggle_line_comment(), "{name} 反向");
        assert_eq!(c.doc.to_text(), src, "{name} 剥回原样");
    }

    // JSON/CSS/HTML 只有块注释：一个字都不能写（改前给它们插 `//`，写出的就是无效文本）
    for name in ["JSON", "CSS", "HTML", "XML", "Editpad Log"] {
        let mut c = core_with("abc\n");
        c.set_language_by_name(Some(name));
        assert!(!c.toggle_line_comment(), "{name} 没有行注释，该报 no-op");
        assert_eq!(c.doc.to_text(), "abc\n", "{name} 一个字都不动");
    }
}

#[test]
fn collect_block_keeps_last_real_row_when_selection_reaches_eof() {
    // 第 64 轮勘误回归（🟠 既有缺陷，本测试初版当场暴露）：选区触及
    // 「最后一个真实行」且文档以换行收尾时，该行曾被幻影排除误剔——
    // 排序把 a 行整行吞掉、注释切换只处理了首行。守卫 = 幻影只可能
    // 是 b == line_count()-1 那一行。
    let mut c = core_with("c\nb\na\n");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 1, col: 1 }; // 触及行 0..=1（a 行未选）
    assert!(c.sort_lines(SortOrder::Ascending));
    assert_eq!(c.doc.to_text(), "b\nc\na\n", "块外行 a 不得被吞");
    // 同一选区跑注释切换：两行都必须加上前缀
    let mut d = core_with("x = 1\ny = 2\n");
    d.set_language_by_name(Some("Python"));
    d.anchor = Some(CursorPos { line: 0, col: 0 });
    d.cursor = CursorPos { line: 1, col: 5 };
    assert!(d.toggle_line_comment());
    assert_eq!(d.doc.to_text(), "# x = 1\n# y = 2\n");
}

#[test]
fn apply_line_block_clamps_cursor_into_new_row_count() {
    // 第 66 轮勘误回归（随机对拍当场抓住）：块被压缩后旧光标行可能
    // 超出新行数域——全空白文档删空后只剩 1 行，旧光标行号必须收敛
    let mut c = core_with("\n\n\n\n");
    c.cursor = CursorPos { line: 3, col: 0 };
    assert!(c.delete_empty_lines(BlankKind::Empty));
    assert_eq!(c.doc.to_text(), "", "全空文档删空行 → 空文档");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 0 },
        "光标必须收敛进新行数域"
    );
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "\n\n\n\n", "撤销完整还原");
}

// ---------- 第 67 轮 ⑮：列块编辑 ----------

// ---------- B9 Phase 1：列编辑器序号纯函数 ----------

#[test]
fn sequence_lines_formats_all_bases_with_pad_and_step() {
    // 十进制基础 + 负步长
    assert_eq!(
        sequence_lines(3, 5, -2, NumBase::Dec, 0, false),
        ["5", "3", "1"]
    );
    // 补零定宽（十进制）
    assert_eq!(
        sequence_lines(3, 1, 1, NumBase::Dec, 3, false),
        ["001", "002", "003"]
    );
    // 补零只作用于数字部分，负号在补零之外
    assert_eq!(
        sequence_lines(2, -3, 1, NumBase::Dec, 3, false),
        ["-003", "-002"]
    );
    // 十六进制大小写两形态
    assert_eq!(
        sequence_lines(2, 9, 1, NumBase::Hex, 2, false),
        ["09", "0a"]
    );
    assert_eq!(sequence_lines(2, 9, 1, NumBase::Hex, 2, true), ["09", "0A"]);
    // 二进制 / 八进制
    assert_eq!(
        sequence_lines(3, 0, 2, NumBase::Bin, 4, false),
        ["0000", "0010", "0100"]
    );
    assert_eq!(
        sequence_lines(2, 8, 1, NumBase::Oct, 2, false),
        ["10", "11"]
    );
    // i64 饱和：极值 + 正步长停在 MAX，不回绕
    assert_eq!(
        sequence_lines(2, i64::MAX, 1, NumBase::Dec, 0, false),
        [i64::MAX.to_string(), i64::MAX.to_string()]
    );
    // i64 饱和：极小值 + 负步长停在 MIN
    assert_eq!(
        sequence_lines(2, i64::MIN, -1, NumBase::Dec, 0, false),
        [i64::MIN.to_string(), i64::MIN.to_string()]
    );
    // 补零宽度钳制：要求 100 位只给 32 位
    assert_eq!(
        sequence_lines(1, 7, 1, NumBase::Dec, 100, false),
        [format!("{:0>32}", "7")]
    );
    // 零行 = 空序列
    assert!(sequence_lines(0, 1, 1, NumBase::Dec, 0, false).is_empty());
}

#[test]
fn zero_width_block_is_persistent_insertion_column() {
    // 多行零宽块（r0<r1、c0==c1）不是空块：finish 保留、active 可查询
    let mut c = core_with("abcdef\ngh\nijklm");
    c.begin_block_select(CursorPos { line: 0, col: 2 });
    c.update_block_select(CursorPos { line: 2, col: 2 });
    assert!(c.finish_block_select(), "零宽插入列松开保留");
    assert_eq!(c.active_block(), Some((0, 2, 2, 2)));

    // 复制语义：各行片段为零串（不虚构内容）
    assert_eq!(c.block_copy_text(), Some("\n\n".to_owned()));

    // 插入 = 纯列前插入（零宽段无内容可删）；列越行尾的短行钳到行尾
    // 插入（行 1 "gh" 长 2，列 2 恰在行尾 → "ghZ"）
    assert!(c.insert_into_block("Z"));
    assert_eq!(c.doc.to_text(), "abZcdef\nghZ\nijZklm");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 3 },
        "光标落首行插入文本之后"
    );
    assert!(c.undo(), "零宽插入必须可撤销");
    assert_eq!(c.doc.to_text(), "abcdef\ngh\nijklm");

    // 序号寄生路径：sequence_lines 拼多行文本走 insert_into_block，
    // 块行数 == 文本行数时 1:1 填充（1 列宽块 = 替换每行第 2 字符）
    let seq = sequence_lines(3, 10, 5, NumBase::Dec, 2, false).join("\n");
    c.begin_block_select(CursorPos { line: 0, col: 1 });
    c.update_block_select(CursorPos { line: 2, col: 2 });
    assert!(c.finish_block_select());
    assert!(c.insert_into_block(&seq));
    assert_eq!(c.doc.to_text(), "a10cdef\ng15\ni20klm");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "abcdef\ngh\nijklm");

    // 零宽删除 = 全空预检 no-op，不产快照
    let mut d = core_with("ab\ncd");
    d.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 1 },
        head: CursorPos { line: 1, col: 1 },
    });
    let snaps = d.undo_stack.len();
    assert!(!d.delete_block_content());
    assert_eq!(d.undo_stack.len(), snaps, "零宽删除不产快照");
    assert_eq!(d.doc.to_text(), "ab\ncd");

    // 单点（r0==r1 且 c0==c1）仍为空块：finish 自动清除（P87 口径保持）
    let mut e = core_with("abcd\n");
    e.begin_block_select(CursorPos { line: 1, col: 1 });
    assert!(!e.finish_block_select(), "单点空块松开自动清除");
    assert!(!e.has_block());
}

// ---------- B9 Phase 3：列块插入边界批 ----------

#[test]
fn column_block_insert_boundaries() {
    // 空文档（单空行）：非零宽块在空行上插入 = 行首插入
    let mut a = core_with("");
    a.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 0, col: 1 },
    });
    assert!(a.insert_into_block("Z"));
    assert_eq!(a.doc.to_text(), "Z");

    // 幻影末行参与块（r1 = 幻影空行）：零内容行 = 纯插入；幻影行自身
    // 无行尾（行尾单元属前行），插入后成为无行尾的真实末行——钉住现状
    let mut b = core_with("a\n");
    b.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    assert!(b.insert_into_block("Z"));
    assert_eq!(b.doc.to_text(), "Z\nZ");

    // 空文本 = 全空预检 no-op：不产快照
    let mut d = core_with("abc\ndef");
    d.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    let snaps = d.undo_stack.len();
    assert!(!d.insert_into_block(""));
    assert_eq!(d.undo_stack.len(), snaps, "空文本不产快照");

    // CRLF 主导行尾：多行 payload 按主导行尾归一
    let mut e = core_with("aa\r\nbb\r\ncc");
    e.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    assert!(e.insert_into_block("X\nY"));
    assert_eq!(e.doc.to_text(), "Xa\r\nYb\r\ncc", "payload 行尾归一 CRLF");
}

/// 列块态打字命中「填进去的那一段与块里原本的一字不差」时，整次操作没有
/// 任何后果 ⇒ 按 P351／P463 那条口径（`convert_case` 的 `out == src`、
/// `sort_lines` 的已有序）不产撤销快照、不吃块。改前的读数＝正文逐字节相同
/// 而撤销栈多一格：用户第一次 `Ctrl+Z` 撤掉的是「什么都没发生」，页签还
/// 被置脏、随即白排一次自动保存。
#[test]
fn block_fill_with_identical_text_changes_nothing_at_all() {
    let mut c = core_with("aa\naa");
    c.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    assert_eq!(
        c.active_block(),
        Some((0, 1, 0, 1)),
        "夹具自检：块跨两行的第一列"
    );
    let snaps = c.undo_stack.len();
    let cursor = c.cursor;
    assert!(
        !c.insert_into_block("a"),
        "填进去的就是原有那个字符＝无事可做"
    );
    assert_eq!(c.doc.to_text(), "aa\naa", "正文逐字节不动");
    assert_eq!(c.undo_stack.len(), snaps, "没有后果的操作不许产撤销快照");
    assert!(
        c.has_block(),
        "失败的那一下不得吃掉块（与失败的撤销同口径）"
    );
    assert_eq!(c.cursor, cursor, "也不得挪光标");

    // 正对照：块确实还能用，换一个字符就照常逐行替换并吃掉块
    assert!(c.insert_into_block("b"), "正对照：内容真的变了照旧生效");
    assert_eq!(c.doc.to_text(), "ba\nba");
    assert_eq!(c.undo_stack.len(), snaps + 1, "成功的那一次必须产快照");
    assert!(!c.has_block(), "成功的填充消费掉块");
}

#[test]
fn block_select_lifecycle_and_geometry() {
    let mut c = core_with("abcdef\ngh\nijklm\n");
    assert!(!c.has_block());
    // 拖拽起点 = 空块
    c.begin_block_select(CursorPos { line: 0, col: 2 });
    assert!(!c.has_block(), "单击不应形成有效块");
    // 正向拖到 (2,4)：矩形 0..2 行 × 2..4 列
    c.update_block_select(CursorPos { line: 2, col: 4 });
    assert!(c.has_block());
    assert_eq!(c.active_block(), Some((0, 2, 2, 4)));
    // 反向拖拽归一化：head(1,1) → 行 0..1 × 列 1..2
    c.begin_block_select(CursorPos { line: 0, col: 2 });
    c.update_block_select(CursorPos { line: 1, col: 1 });
    assert_eq!(c.active_block(), Some((0, 1, 1, 2)));
    // 松开保留有效块；clear 后归零；空块 finish 自动清除
    assert!(c.finish_block_select());
    assert!(c.clear_block());
    assert!(!c.has_block());
    c.begin_block_select(CursorPos { line: 1, col: 1 });
    assert!(!c.finish_block_select(), "空块松开自动清除");
    assert!(!c.has_block());
}

#[test]
fn block_copy_delete_insert_oracles() {
    let doc = "abcdef\ngh\nij";
    // 复制：行0[1..3)="bc"、行1[1..3) 截到行尾="h"
    let mut c = core_with(doc);
    c.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 1 },
        head: CursorPos { line: 1, col: 3 },
    });
    assert_eq!(c.active_block(), Some((0, 1, 1, 3)));
    assert_eq!(c.block_copy_text(), Some("bc\nh".to_owned()));

    // 删除：行0 去 [1..3)="bc"；行1 长 2，c1 截到行尾 → 只去 "h"
    assert!(c.delete_block_content());
    assert_eq!(c.doc.to_text(), "adef\ng\nij");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 1 });
    // 全区间越行（短于 c0）→ no-op 不产快照
    let snaps = c.undo_stack.len();
    c.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 9 },
        head: CursorPos { line: 1, col: 9 },
    });
    assert!(!c.delete_block_content());
    assert_eq!(c.undo_stack.len(), snaps);

    // 插入：逐行把 [c0,c1) **替换**为「Z」（行1 长 2，c1 截到行尾）
    let mut e = core_with("abc\nXY\nW");
    e.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 1 },
        head: CursorPos { line: 1, col: 2 },
    });
    assert!(e.insert_into_block("Z"));
    assert_eq!(e.doc.to_text(), "aZc\nXZ\nW");
    assert_eq!(e.cursor, CursorPos { line: 0, col: 2 });
    assert!(e.undo());
    assert_eq!(e.doc.to_text(), "abc\nXY\nW", "撤销完整还原");

    // 书签不受影响（行数不变）
    let mut f = core_with("ab\ncd\n");
    f.toggle_bookmark(); // 行 0
    f.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    assert!(f.delete_block_content());
    assert_eq!(f.bookmarked_lines(), vec![0], "恒等结构书签原位");
}

#[test]
fn block_insert_multiline_cycles_and_extends() {
    // v2 循环填充：文本 2 行填 3 行块 → 第 3 行循环回文本第 1 行；
    // 行数一致 → 逐行对应；撤销完整还原
    let mut c = core_with("111\n222\n333");
    c.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 2, col: 1 },
    });
    assert!(c.insert_into_block("A\nB"));
    assert_eq!(
        c.doc.to_text(),
        "A11\nB22\nA33",
        "循环填充：行 2 回用文本行 0"
    );
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "111\n222\n333");

    // 逐行对应：文本 3 行填 3 行块
    let mut d = core_with("111\n222\n333");
    d.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 2, col: 1 },
    });
    assert!(d.insert_into_block("A\nB\nC"));
    assert_eq!(d.doc.to_text(), "A11\nB22\nC33");

    // 块扩展：文本 3 行填 2 行块 → 余下行插到块末行下方，
    // 下方内容与书签整体下移
    let mut e = core_with("111\n222\n尾");
    e.toggle_bookmark(); // 行 0
    e.cursor = CursorPos { line: 2, col: 0 };
    e.toggle_bookmark(); // 行 2（块末行下方，扩展后应下移）
    e.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    assert!(e.insert_into_block("A\nB\nC"));
    assert_eq!(e.doc.to_text(), "A11\nB22\nC\n尾", "余下行插到块末行下方");
    assert_eq!(e.bookmarked_lines(), vec![0, 3], "书签随扩展下移");
    assert!(e.undo());
    assert_eq!(e.doc.to_text(), "111\n222\n尾");
    assert_eq!(e.bookmarked_lines(), vec![0, 2], "撤销连书签一并还原");

    // 块末行无行尾时扩展：先补换行单元再插新行
    let mut g = core_with("111\n222");
    g.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    assert!(g.insert_into_block("A\nB\nC"));
    assert_eq!(g.doc.to_text(), "A11\nB22\nC\n", "文档末尾补齐行尾");
}

#[test]
fn block_cleared_by_nav_undo_and_esc_op() {
    let mk = || {
        let mut c = core_with("abcd\n");
        c.block_sel = Some(BlockSel {
            anchor: CursorPos { line: 0, col: 1 },
            head: CursorPos { line: 0, col: 3 },
        });
        c
    };
    // 键盘移动 / 全选 / select_span（查找跳转）/ undo 各自清块
    let mut c = mk();
    c.apply_motion(Motion::Right, false);
    assert!(!c.has_block(), "键盘移动退出块态");
    let mut d = mk();
    d.select_all();
    assert!(!d.has_block());
    let mut e = mk();
    e.select_span(0, 0, 2);
    assert!(!e.has_block());
    let mut g = mk();
    g.insert_str("x"); // 普通插入前 apply_edit 已清（此处直测 core 口径）
    g.block_sel = mk().block_sel;
    assert!(g.undo());
    assert!(!g.has_block(), "撤销清块");
    // clear_block 返回「原本是否有块」（调用方据此决定是否触发刷新）
    let mut h = mk();
    assert!(h.clear_block());
    assert!(!h.clear_block(), "二次清除返回 false");
}

#[test]
fn cursor_offset_is_full_document_char_index() {
    // 第 69 轮状态栏「位置」：全文字符偏移（CRLF 的 \r 计 1）
    let mut c = core_with("ab\ncd\r\nef");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert_eq!(c.cursor_offset(), 1);
    c.cursor = CursorPos { line: 1, col: 2 };
    // 行0 "ab\n"=3 + 行1 "cd" 前 2 = 5
    assert_eq!(c.cursor_offset(), 5);
    c.cursor = CursorPos { line: 2, col: 2 };
    // 3 + ("cd\r\n"=4) + 2 = 9
    assert_eq!(c.cursor_offset(), 9);
    // 文档尾 = 总字符数
    assert_eq!(c.cursor_offset(), c.doc.text_len());
}

// ---------- P121：选区块缩进/反缩进（Tab / Shift+Tab） ----------

#[test]
fn block_indent_adds_tab_to_touched_lines_and_shifts_selection() {
    let mut c = core_with("ab\ncd\nef");
    c.anchor = Some(CursorPos { line: 0, col: 1 });
    c.cursor = CursorPos { line: 1, col: 1 };
    assert!(c.indent_touched_lines(false));
    assert_eq!(c.doc.to_text(), "\tab\n\tcd\nef");
    // 列 0 起点保持列 0，列 >0 按所在行缩进量平移
    assert_eq!(c.anchor, Some(CursorPos { line: 0, col: 2 }));
    assert_eq!(c.cursor, CursorPos { line: 1, col: 2 });
    assert!(c.undo(), "块缩进必须可整体撤销");
    assert_eq!(c.doc.to_text(), "ab\ncd\nef");
}

#[test]
fn block_indent_covers_blank_lines_and_reverses() {
    let mut c = core_with("a\n\nb");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 2, col: 1 };
    assert!(c.indent_touched_lines(false));
    assert_eq!(c.doc.to_text(), "\ta\n\t\n\tb");
    assert!(c.indent_touched_lines(true));
    assert_eq!(c.doc.to_text(), "a\n\nb");
}

#[test]
fn block_indent_handles_crlf_and_keeps_tail_newline() {
    let mut c = core_with("a\r\nb\r\n");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 2, col: 0 }; // 末点在幻影行行首
    assert!(c.indent_touched_lines(false));
    // 幻影行不入块；按主导行尾 \r\n 重建，尾随换行保持
    assert_eq!(c.doc.to_text(), "\ta\r\n\tb\r\n");
}

#[test]
fn outdent_strips_tab_or_up_to_tab_stop_spaces() {
    let mut c = core_with("\tx\n    y\n   z\nw");
    c.anchor = Some(CursorPos { line: 0, col: 0 });
    c.cursor = CursorPos { line: 3, col: 1 };
    assert!(c.indent_touched_lines(true));
    // 一个 \t 整体剥掉；4 空格剥光；3 空格不足一档也剥光；无空白不动
    assert_eq!(c.doc.to_text(), "x\ny\nz\nw");
    assert_eq!(c.cursor, CursorPos { line: 3, col: 1 }, "无增量行的列不动");
}

/// 反缩进剥的集合**只有** ASCII 的 `\t` 与空格。这条前提不是免费的：`block.rs`
/// 里那份 `deltas` 拿「剥掉的字节数」当「列要回退的字符数」用，只因这两个集合
/// 里的字符一字节宽。全角空格 U+3000 与 NBSP 在日文/中文正文里就在行首常见，
/// 谁把它们收进缩进档，`deltas` 必须同时改成按字符数——本用例把「剥不到」钉成
/// 期望，改集合时这一格会先红，红点直接指到那处算式。
/// 同一格还顺带钉住列按**字符**走：第三行正文是多字节，列 3 回退两档落到列 1，
/// 而不是落到字节口径的某个越界列。
#[test]
fn outdent_only_strips_ascii_indent_units_and_columns_move_by_chars() {
    let mut c = core_with("\u{3000}x\n\u{a0}y\n  中文z");
    c.anchor = Some(CursorPos { line: 0, col: 1 });
    c.cursor = CursorPos { line: 2, col: 3 };
    assert!(c.indent_touched_lines(true), "第三行有两个空格可剥＝真动手");
    // 宽空格不是缩进档 ⇒ 前两行一字不动；第三行剥掉 ASCII 空格
    assert_eq!(c.doc.to_text(), "\u{3000}x\n\u{a0}y\n中文z");
    assert_eq!(
        c.anchor,
        Some(CursorPos { line: 0, col: 1 }),
        "零增量行的锚点列不动"
    );
    assert_eq!(
        c.cursor,
        CursorPos { line: 2, col: 1 },
        "列按字符回退（「中」与「文」各占一列）"
    );
    // 反面对照：只有宽空格可「剥」⇒ 整次按 no-op 收，不产快照
    let mut only_wide = core_with("\u{3000}\u{a0}x");
    only_wide.cursor = CursorPos { line: 0, col: 2 };
    assert!(
        !only_wide.indent_touched_lines(true),
        "宽空格不算缩进档 ⇒ 无事可做"
    );
    assert_eq!(only_wide.doc.to_text(), "\u{3000}\u{a0}x");
}

#[test]
fn outdent_without_selection_outdents_current_line() {
    let mut c = core_with("    x");
    c.cursor = CursorPos { line: 0, col: 2 }; // 光标在被剥空白的列内
    assert!(c.indent_touched_lines(true));
    assert_eq!(c.doc.to_text(), "x");
    assert_eq!(
        c.cursor,
        CursorPos { line: 0, col: 0 },
        "被剥空白内的列钳回 0"
    );
    // 无空白可收：幂等 no-op 不产快照
    assert!(!c.indent_touched_lines(true));
    assert_eq!(c.doc.to_text(), "x");
}

#[test]
fn indent_without_selection_inserts_tab_like_before() {
    let mut c = core_with("ab");
    c.cursor = CursorPos { line: 0, col: 1 };
    assert!(c.indent_touched_lines(false));
    assert_eq!(c.doc.to_text(), "a\tb");
    assert_eq!(c.cursor, CursorPos { line: 0, col: 2 });
}

#[test]
fn outdent_on_phantom_line_is_noop() {
    let mut c = core_with("a\n");
    c.cursor = CursorPos { line: 1, col: 0 }; // 幻影行
    assert!(!c.indent_touched_lines(true));
    assert_eq!(c.doc.to_text(), "a\n");
}

#[test]
fn block_mode_outdent_spans_every_row_of_the_block() {
    // 列块态下的反缩进原先只作用于**主光标那一行**：加缩进那支作用的是整块，
    // 反缩进这一支却看不见块的行范围。
    let mut c = core_with("    alpha\n    beta\n    gamma");
    c.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 2 },
        head: CursorPos { line: 2, col: 5 },
    });
    c.cursor = CursorPos { line: 2, col: 5 };
    assert!(c.has_block(), "夹具自证：块态成立");
    assert!(c.indent_touched_lines(true));
    assert_eq!(
        c.doc.to_text(),
        "alpha\nbeta\ngamma",
        "块跨的每一行都要剥掉一层行首缩进"
    );
    assert!(
        !c.has_block(),
        "行首坐标系换了，块不带着旧列活过去（同「块内插入」那支）"
    );
    assert_eq!(
        c.cursor,
        CursorPos { line: 2, col: 1 },
        "列随所在行的剥除量平移"
    );

    // 正对照：没有块时仍只作用当前行（本轮没把它改成"整篇反缩进"）
    let mut d = core_with("  a\n  b");
    d.cursor = CursorPos { line: 1, col: 2 };
    assert!(d.indent_touched_lines(true));
    assert_eq!(d.doc.to_text(), "  a\nb");

    // 一行空白都剥不掉 ⇒ 幂等 no-op：正文不动，块也不许被顺手吃掉（P351 那条纪律）
    let mut e = core_with("a\nb");
    e.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 1 },
    });
    assert!(!e.indent_touched_lines(true));
    assert!(e.has_block(), "没有后果的动作不该有状态后果");
}

// ---------- P124：行操作扩展与词首大写 ----------

#[test]
fn reverse_lines_reverses_block_and_is_undoable() {
    let mut c = core_with("a\nb\nc");
    assert!(c.reverse_lines());
    assert_eq!(c.doc.to_text(), "c\nb\na");
    assert!(c.undo());
    assert_eq!(c.doc.to_text(), "a\nb\nc");
    // 回文块：幂等 no-op
    let mut p = core_with("x\ny\nx");
    assert!(!p.reverse_lines());
    assert_eq!(p.doc.to_text(), "x\ny\nx");
}

#[test]
fn numeric_sort_extracts_leading_signed_int_and_parks_keyless_last() {
    let mut c = core_with("b 3\n-1 x\nno num\n+2 y\n10 z");
    assert!(c.sort_lines_numeric(SortOrder::Ascending));
    assert_eq!(c.doc.to_text(), "-1 x\n+2 y\nb 3\n10 z\nno num");
    assert!(c.sort_lines_numeric(SortOrder::Descending));
    assert_eq!(c.doc.to_text(), "10 z\nb 3\n+2 y\n-1 x\nno num");
    // 子串中的数字也作数（主流编辑器同口径）：无需行首
    let mut d = core_with("id=42\nid=7");
    assert!(d.sort_lines_numeric(SortOrder::Ascending));
    assert_eq!(d.doc.to_text(), "id=7\nid=42");
}

#[test]
fn length_sort_orders_by_char_count() {
    let mut c = core_with("ccc\na\ndd");
    assert!(c.sort_lines_length(SortOrder::Ascending));
    assert_eq!(c.doc.to_text(), "a\ndd\nccc");
    assert!(c.sort_lines_length(SortOrder::Descending));
    assert_eq!(c.doc.to_text(), "ccc\ndd\na");
}

#[test]
fn consecutive_dedupe_keeps_first_of_each_run() {
    let mut c = core_with("a\na\nb\na\na\na\nc");
    assert!(c.remove_consecutive_duplicate_lines());
    assert_eq!(c.doc.to_text(), "a\nb\na\nc");
    assert!(c.undo(), "可整体撤销");
    assert_eq!(c.doc.to_text(), "a\na\nb\na\na\na\nc");
    // 全无连续重复：no-op
    let mut d = core_with("x\ny");
    assert!(!d.remove_consecutive_duplicate_lines());
}

#[test]
fn title_case_uppercases_word_starts_and_lowers_rest() {
    let mut c = core_with("hello WORLD foo_bar\n中文test");
    c.cursor = CursorPos { line: 0, col: 0 };
    c.select_all();
    assert!(c.convert_case(CaseKind::Title));
    assert_eq!(
        c.doc.to_text(),
        "Hello World Foo_Bar\n中文test",
        "下划线分段、CJK 视为词段"
    );
    // 幂等：已词首大写 → no-op
    assert!(!c.convert_case(CaseKind::Title));
}

#[test]
fn extract_leading_int_handles_signs_overflow_and_words() {
    assert_eq!(
        crate::editor::block::extract_leading_int("-12abc"),
        Some(-12)
    );
    assert_eq!(crate::editor::block::extract_leading_int("+7"), Some(7));
    assert_eq!(
        crate::editor::block::extract_leading_int("abc-3"),
        Some(-3),
        "子串取数"
    );
    assert_eq!(
        crate::editor::block::extract_leading_int("--5"),
        Some(-5),
        "第二个 - 与 5 成键"
    );
    assert_eq!(crate::editor::block::extract_leading_int("no digits"), None);
    // 超长数字串：饱和钳制而非丢键
    assert_eq!(
        crate::editor::block::extract_leading_int(&"9".repeat(60)),
        Some(i128::MAX)
    );
    // 负向饱和
    assert_eq!(
        crate::editor::block::extract_leading_int(&format!("-{}", "9".repeat(60))),
        Some(i128::MIN)
    );
}

/// 列块「块扩展」的行尾判据必须引用 core 那一份（定案 R-11＝读按全集）。
/// 改前只比 `'\n'`/`'\r'`：以 VT/FF/NEL/LS/PS 收尾的块末行被当成「没有行尾」，
/// 于是先在它下面补一个换行单元 ⇒ **凭空多出一整行空行**（行模型那边它本来就有行尾）。
#[test]
fn block_extension_after_an_exotic_line_break_adds_no_phantom_line() {
    for ch in ['\u{000B}', '\u{000C}', '\u{0085}', '\u{2028}', '\u{2029}'] {
        let mut c = core_with(&format!("ab\ncd{ch}ef"));
        // 夹具自证：这个字符在行模型里确实是一个行界——否则下面几格测的是空转
        assert_eq!(c.doc.line_count(), 3, "前提：{ch:?} 必须切出第三行");
        assert_eq!(
            c.doc.line_str(1),
            format!("cd{ch}"),
            "前提：块末行以异体行界收尾"
        );
        c.block_sel = Some(BlockSel {
            anchor: CursorPos { line: 0, col: 0 },
            head: CursorPos { line: 1, col: 2 },
        });
        assert!(
            c.insert_into_block("A\nB\nC"),
            "文本 3 行填 2 行块 ⇒ 必须走扩展"
        );
        assert_eq!(
            c.doc.to_text(),
            format!("A\nB{ch}C\nef"),
            "块末行已有行尾 ⇒ 不许再补一个换行单元"
        );
        assert_eq!(c.doc.line_count(), 4, "块 2 行＋新增 1 行＋原尾行＝4");
    }

    // 正面对照（判据反过来也要成立）：块末行**真的没有行尾**时仍然要补一个换行单元，
    // 否则新增行会与块末行挤在同一行
    let mut g = core_with("ab\ncd");
    assert_eq!(g.doc.line_count(), 2, "前提：末行无行尾");
    g.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 2 },
    });
    assert!(g.insert_into_block("A\nB\nC"));
    assert_eq!(
        g.doc.to_text(),
        "A\nB\nC\n",
        "无行尾才补——补换行那条路没被一起关掉"
    );
    // 4 不是 3：文档以换行收尾时行模型多出一个幻影末行（定案 R-11／R-22 的既有口径，
    // 本笔没动它）——这条断言钉的是"补齐末行行尾"这个后果，不是行数本身
    assert_eq!(g.doc.line_count(), 4, "补齐行尾 ⇒ 幻影末行");

    // 反面对照：主导行尾 LF 收尾的块末行照旧不补（挡住"逢扩展就补两个换行"）
    let mut e = core_with("ab\ncd\nef");
    e.block_sel = Some(BlockSel {
        anchor: CursorPos { line: 0, col: 0 },
        head: CursorPos { line: 1, col: 2 },
    });
    assert!(e.insert_into_block("A\nB\nC"));
    assert_eq!(e.doc.to_text(), "A\nB\nC\nef", "LF 档一字不变");
}

// ---------- P461：零宽锚点＝"看不见的"不许改变结果 ----------

/// 把光标放到当前行行尾，再挂上一个**与光标同位**的锚点。
///
/// 可达路径就是键盘上最普通的一下：`End` → `Shift+Left` → `Shift+Right`。
/// 屏幕上高亮已经没有了，`anchor` 却还挂着——而"有没有选区"这件事在应用层
/// 有三把尺（`anchor.is_some()`／`selection_offsets().is_some()`／`s < e`），
/// 对这个状态各说各话。后果不是"某个动作没做"，是**同一段正文、同一个光标，
/// 按 Tab 把制表符插到了行首**（`abc` → `\tabc`）而不是插到光标处。
fn arm_zero_width(c: &mut EditorCore) {
    c.apply_motion(Motion::End, false);
    c.apply_motion(Motion::Left, true);
    c.apply_motion(Motion::Right, true);
}

#[test]
fn p461_a_zero_width_anchor_changes_no_gesture_result() {
    // 每格自带夹具：`Shift+Tab` 那形即使按旧尺子走"触及行"分支，触及的也只有光标
    // 那一行 ⇒ 与无锚点恒等，它落在表里是为了**量出**这件事（探针里它不进红集＝
    // 那处改动是判据统一、不是行为变更），不是为了凑数。
    // 类型别名只为躲开 `clippy::type_complexity` 对"三元组里塞函数指针"的抱怨，不是抽象层。
    type Gesture = (&'static str, &'static str, fn(&mut EditorCore) -> bool);
    let gestures: &[Gesture] = &[
        ("Tab 加缩进", "alpha\n  beta\ngamma", |c| {
            c.indent_touched_lines(false)
        }),
        ("Shift+Tab 反缩进", "  alpha\n  beta", |c| {
            c.indent_touched_lines(true)
        }),
        ("Ctrl+Q 行注释", "alpha\n  beta\ngamma", |c| {
            c.toggle_line_comment()
        }),
        ("块注释", "alpha\n  beta\ngamma", |c| {
            c.toggle_block_comment()
        }),
        ("行排序", "gamma\nalpha\nbeta", |c| {
            c.sort_lines(SortOrder::Ascending)
        }),
        ("行去重", "a\nb\na\nb", |c| c.remove_duplicate_lines()),
        ("合并成一行", "alpha\nbeta", |c| c.merge_lines()),
        ("Ctrl+Backspace 删词", "alpha beta", |c| {
            c.delete_word(true)
        }),
        ("智能回车", "if (x) {", |c| {
            // 夹具按 keys 走到"行尾"，这一档的行尾正好是 `{` 右边——
            // 开着开关时该补一档，被零宽锚点骗去走旧 `enter()` 就只剩一个空行。
            c.enter_smart();
            true
        }),
        ("拆行", "alpha beta", |c| c.split_line()),
    ];
    let mut diffs: Vec<String> = Vec::new();
    for (name, doc, run) in gestures {
        let plain = {
            let mut c = core_with(doc);
            c.set_language(Some("java"));
            c.apply_motion(Motion::End, false);
            let ret = run(&mut c);
            (c.doc.to_text(), ret, c.cursor)
        };
        let armed = {
            let mut c = core_with(doc);
            c.set_language(Some("java"));
            arm_zero_width(&mut c);
            assert_eq!(
                c.anchor,
                Some(c.cursor),
                "{name}：夹具自证＝锚点与光标同位（用户看不见任何高亮）"
            );
            assert!(
                c.selected_text().is_none(),
                "{name}：夹具自证＝这一格确实「读起来没有选区」"
            );
            let ret = run(&mut c);
            (c.doc.to_text(), ret, c.cursor)
        };
        if plain != armed {
            // 逐格收集而不是第一格就 panic：这一轮同时改了 8 个读点，
            // 需要一眼看出**哪几格**真的被这条用例守着（探针要能分账）。
            diffs.push(format!("{name}：无锚={plain:?} 有零宽锚={armed:?}"));
        }
    }
    assert!(
        diffs.is_empty(),
        "零宽锚点改变了这些手势的结果：\n{}",
        diffs.join("\n")
    );
}

// ---------- P462：行界全集（R-11／R-22 同族的第三份抄本） ----------

/// `block.rs` 里"这一段是不是以行尾收尾"的判定手写过 `"\n" | "\r"` 两字符子集，
/// 而行结构的权威是 core 的 7 字符全集（[`editpad_core::is_line_break`]，
/// `edit.rs:389` 那条反缩进判据早就改用全集了）。异体行界（VT/FF/NEL/LS/PS）在
/// ropey 里**同样切行**，于是这些文档上：幻影末行被当成真实内容搬进块里、
/// 块顶到文档尾时那一个行尾被吃掉、副本前凭空多出一个空行。
#[test]
fn p462_block_ops_read_the_full_line_break_set_not_a_two_char_copy() {
    let seps = [
        "\n", "\r", "\r\n", "\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}",
    ];
    // 逐格收集差异（同 p461 的理由）：本笔一次改了 5 个读点，探针要能看出**哪几处**有人看守。
    let mut diffs: Vec<String> = Vec::new();

    // ① 复制当前行：副本必须与原文同形（`a␊a␊`），不许在副本前塞一个空行
    for sep in seps {
        let mut c = core_with(&format!("a{sep}"));
        c.cursor = CursorPos { line: 0, col: 0 };
        let got = c.duplicate_current_lines();
        let (text, lines) = (c.doc.to_text(), c.doc.line_count());
        if !got || text != format!("a{sep}a{sep}") || lines != 3 {
            diffs.push(format!(
                "复制行 {sep:?}：返回={got} 行数={lines} 文本={text:?}（应为 true／3／a·a· 同形）"
            ));
        }
    }

    // ② 排序：文档只有一行真实内容 ⇒ 与 LF 档同样 no-op（幻影末行不入块）
    for sep in seps {
        let mut c = core_with(&format!("b{sep}"));
        let got = c.sort_lines(SortOrder::Ascending);
        let text = c.doc.to_text();
        if got || text != format!("b{sep}") {
            diffs.push(format!(
                "排序 {sep:?}：返回={got} 文本={text:?}（幻影空壳不许被当成第二行搬走）"
            ));
        }
    }

    // ③ 加缩进（选区顶到文档尾）：那一个行尾必须补回，否则行数少一行
    for sep in seps {
        let mut c = core_with(&format!("a{sep}b{sep}"));
        let nl = c.doc.line_ending().newline().to_owned();
        c.anchor = Some(CursorPos { line: 0, col: 0 });
        c.cursor = CursorPos { line: 2, col: 0 };
        let got = c.indent_touched_lines(false);
        let (text, lines) = (c.doc.to_text(), c.doc.line_count());
        if !got || !text.ends_with(&nl) || lines != 3 {
            diffs.push(format!(
                "加缩进 {sep:?}：返回={got} 行数={lines} 文本={text:?}（块顶到文档尾时那一个行尾被吃掉）"
            ));
        }
    }

    // ④⑤ 合并成一行／拆行：这一族实际抄了 **5 处**而不是审计清单说的 3 处
    // （`merge_lines` 与 `split_line` 各有一处同形状判定）。观察量取"形状"三元组
    // （行数／是否仍以行界收尾／返回没返回），不比对具体文本——两支的重建把 `nl`
    // 取自主导行尾，异体档因此被归一，那是 R-11 的既有口径、不在本笔改。
    let shape = |doc: &str, merge: bool| -> (usize, bool, bool) {
        let mut c = core_with(doc);
        // 拆行那格把光标放到**最后一个真实行**：`nl_tail` 只有当选区/光标所在行的
        // 行尾正好是文档末尾时才参与重建（探针实测＝光标放在第 0 行时这一处不红，
        // 因为那支的 end_off 落在文档中间，两把尺在那儿给出同一个答案）。
        c.cursor = if merge {
            CursorPos { line: 0, col: 1 }
        } else {
            CursorPos { line: 1, col: 1 }
        };
        let ret = if merge {
            c.merge_lines()
        } else {
            c.split_line()
        };
        let ends_break = c.doc.to_text().ends_with(editpad_core::is_line_break);
        (c.doc.line_count(), ends_break, ret)
    };
    for sep in seps {
        for merge in [true, false] {
            let label = if merge { "合并" } else { "拆行" };
            let got = shape(&format!("a{sep}b{sep}"), merge);
            let want = shape("a\nb\n", merge);
            if got != want {
                diffs.push(format!(
                    "{label} {sep:?}：与 LF 档不同形 实得={got:?} 期望={want:?}"
                ));
            }
        }
    }

    // ⑥⑦ 行尾清理／移动当前行：模块级那份 `block_rebuild_needs_tail_nl` 的两个消费者
    // （P462 现量＝这一族不是审计清单说的 3 处，而是 **6 处**，其中两处藏在这个共用判定里）
    let shape2 = |doc: &str, trim: bool| -> (usize, bool, bool) {
        let mut c = core_with(doc);
        c.cursor = if trim {
            CursorPos { line: 0, col: 0 }
        } else {
            CursorPos { line: 1, col: 0 }
        };
        let ret = if trim {
            c.trim_touched_lines(TrimMode::Trailing)
        } else {
            c.move_current_lines(true)
        };
        let ends_break = c.doc.to_text().ends_with(editpad_core::is_line_break);
        (c.doc.line_count(), ends_break, ret)
    };
    for sep in seps {
        for trim in [true, false] {
            let label = if trim {
                "行尾清理"
            } else {
                "移动当前行"
            };
            let got = shape2(&format!("a  {sep}b{sep}"), trim);
            let want = shape2("a  \nb\n", trim);
            if got != want {
                diffs.push(format!(
                    "{label} {sep:?}：与 LF 档不同形 实得={got:?} 期望={want:?}"
                ));
            }
        }
    }

    assert!(
        diffs.is_empty(),
        "这些行界异体档与 LF 档不同形：\n{}",
        diffs.join("\n")
    );
}

/// 〔行数不变的行块操作〕不许把光标从它自己那一行拽进块内。
///
/// 选区尾落在某行**行首**时 [`EditorCore::touched_lines`] 故意不含那一行（那一行
/// 正文一个字符都没被选到），而光标正停在那一行；[`EditorCore::apply_line_block`]
/// 收尾那句 `clamp(a, b)` 于是把光标拽进块末，用户下一次打字落进他没指着的那一行。
/// 第 354 轮给〔去行尾空白〕修掉了这一条并写明「需要同款钳制的是会改行数的写回
/// 路径」，但同族另外三处没查——本用例三格改前全红（现量：`"a\nb\nc\n"` 上选区
/// `(0,0)→(2,0)`，按一次 Ctrl+Q 光标跳到第 2 行）。
#[test]
fn line_count_preserving_block_ops_keep_the_cursor_on_its_own_line() {
    type Case = (
        &'static str,
        &'static str,
        Option<&'static str>,
        fn(&mut EditorCore) -> bool,
        &'static str,
    );
    let cases: Vec<Case> = vec![
        (
            "行注释",
            "a\nb\nc\n",
            None,
            |c| c.toggle_line_comment(),
            "// a\n// b\nc\n",
        ),
        (
            "Tab 展开",
            "a\t\nb\nc\n",
            None,
            |c| c.convert_tabs_spaces(TabSpaceKind::AllTabsToSpaces),
            "a   \nb\nc\n",
        ),
        (
            "块注释",
            "a\nb\nc\n",
            Some("Java"),
            |c| c.toggle_block_comment(),
            "/*a\nb*/\nc\n",
        ),
    ];
    let mut diffs: Vec<String> = Vec::new();
    for (label, src, lang, op, want_doc) in cases {
        let mut c = core_with(src);
        if let Some(name) = lang {
            c.set_language_by_name(Some(name));
            assert_eq!(
                c.highlight_syntax_name().as_deref(),
                Some(name),
                "{label}：夹具要把语言真装上"
            );
        }
        c.anchor = Some(CursorPos { line: 0, col: 0 });
        c.cursor = CursorPos { line: 2, col: 0 };
        let touched = c.touched_lines();
        // 夹具自证：块必须**不含**光标那一行，否则这一格照不出缺陷
        if touched != (0, 1) {
            diffs.push(format!("{label}：触及块应为 (0,1)，实得 {touched:?}"));
        }
        if !op(&mut c) {
            diffs.push(format!("{label}：这一发没动手（夹具无牙）"));
        }
        if c.doc.to_text() != want_doc {
            diffs.push(format!("{label}：正文实得 {:?}", c.doc.to_text()));
        }
        if c.cursor != (CursorPos { line: 2, col: 0 }) {
            diffs.push(format!("{label}：光标被拽走，实得 {:?}", c.cursor));
        }
    }
    assert!(
        diffs.is_empty(),
        "行数不变的行块操作把光标拽离了原行：\n{}",
        diffs.join("\n")
    );

    // 反面对照①：光标在块内时列仍按**它自己那行**的新行长夹紧（挡住"整格放回旧光标"）
    let mut d = core_with("    x  y\n    p  q\n");
    d.cursor = CursorPos { line: 0, col: 6 };
    assert!(d.convert_tabs_spaces(TabSpaceKind::LeadingSpacesToTabs));
    assert_eq!(
        d.line_text(0),
        "\tx  y",
        "夹具自证：四格行首缩进要真的换成一个制表符"
    );
    assert_eq!(
        d.cursor,
        CursorPos { line: 0, col: 5 },
        "首行被压短后光标列要跟着夹紧，实得 {:?}",
        d.cursor
    );

    // 反面对照②：**会减行**的那一档照旧夹回块内（挡住"整族都不 clamp"这种过宽改法）
    let mut e = core_with("x\n \n \nY\n");
    e.anchor = Some(CursorPos { line: 0, col: 0 });
    e.cursor = CursorPos { line: 4, col: 0 };
    assert!(e.delete_empty_lines(BlankKind::Whitespace));
    assert_eq!(
        e.cursor.line, 2,
        "会减行的那一档照旧夹回块内再收敛到行数域（这里落到新的幻影末行），本笔没动它，实得 {:?}",
        e.cursor
    );
}
