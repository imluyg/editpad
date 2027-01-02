//! Markdown 编辑面与预览回写的应用层回归。
use super::*;
use editpad_core::md_edit::MdBlockOp;

fn md_app(text: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/note.md")),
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

fn set_caret(app: &mut Editpad, line: usize, col: usize) {
    let mut ed = app.cur_handle.borrow_mut();
    ed.cursor = crate::editor::CursorPos { line, col };
    ed.anchor = None;
}

#[test]
fn enter_inside_a_fence_never_continues_a_list_or_quote() {
    let mut app = md_app("```\n- 甲\n> 乙\n```\n- 列表\n");
    set_caret(&mut app, 1, 4);
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "```\n- 甲\n\n> 乙\n```\n- 列表\n"
    );
    // 围栏之外原有续写保持不变。
    let mut app = md_app("- 甲\n");
    set_caret(&mut app, 0, 3);
    dispatch(&mut app, Message::Edit(EditOp::Enter));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "- 甲\n- \n");
}

#[test]
fn block_commands_rewrite_only_touched_prose_and_undo_once() {
    let mut app = md_app("甲\n```\n- 代码\n```\n");
    set_caret(&mut app, 0, 1);
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::Heading(2))),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "## 甲\n```\n- 代码\n```\n"
    );
    // 同级别再来一次＝取消，撤销一步回到标题。
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::Heading(2))),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "甲\n```\n- 代码\n```\n"
    );
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "## 甲\n```\n- 代码\n```\n"
    );
    // 代码区内的列表行不被块命令误改，且不产快照。
    set_caret(&mut app, 2, 1);
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::OrderedList)),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "## 甲\n```\n- 代码\n```\n"
    );
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth);
    assert!(app.status.contains("Markdown"), "实得 {:?}", app.status);
}

#[test]
fn block_commands_are_markdown_only() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("甲".into())));
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::Quote)),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "甲");
    assert!(app.status.contains("Markdown"), "实得 {:?}", app.status);
}

#[test]
fn task_click_toggles_one_char_preserves_caret_and_detects_stale_preview() {
    let mut app = md_app("- [ ] 甲\n> 1. [x] 乙\n普通\n");
    set_caret(&mut app, 2, 1);
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownTaskAt {
            line: 0,
            expected: false,
        }),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "- [x] 甲\n> 1. [x] 乙\n普通\n"
    );
    assert_eq!(
        app.cur_handle.borrow().cursor,
        crate::editor::CursorPos { line: 2, col: 1 }
    );
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth + 1);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "- [ ] 甲\n> 1. [x] 乙\n普通\n"
    );
    // 过期：期望与当前状态不符，不改正文、不产快照、给提示。
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownTaskAt {
            line: 0,
            expected: true,
        }),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "- [ ] 甲\n> 1. [x] 乙\n普通\n"
    );
    assert_eq!(app.cur_handle.borrow().undo_stack.len(), depth);
    assert!(app.status.contains("过期"), "实得 {:?}", app.status);
    // 引用内的有序任务也能定位回写。
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownTaskAt {
            line: 1,
            expected: true,
        }),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "- [ ] 甲\n> 1. [ ] 乙\n普通\n"
    );
}

#[test]
fn copy_code_reports_feedback_without_touching_the_document() {
    let mut app = md_app("```\n甲\n```\n");
    let epoch = app.cur_handle.borrow().content_epoch;
    let _ = app.update(Message::MdCopyCode("甲\n".to_owned()));
    assert_eq!(app.cur_handle.borrow().content_epoch, epoch);
    assert!(app.status.contains("已复制代码块"), "实得 {:?}", app.status);
}

#[test]
fn parsed_tasks_carry_original_source_lines_including_quotes() {
    let blocks = editpad_core::markdown::parse_markdown(
        "前言\n> - [ ] 引用任务\n>   续行\n- 普通\n- [x] 顶层任务\n",
    );
    let mut lines = Vec::new();
    fn walk(blocks: &[editpad_core::markdown::MdBlock], out: &mut Vec<Option<usize>>) {
        for b in blocks {
            match b {
                editpad_core::markdown::MdBlock::ListItem {
                    task, source_line, ..
                } => {
                    if task.is_some() {
                        out.push(*source_line);
                    }
                }
                editpad_core::markdown::MdBlock::Quote { blocks, .. } => walk(blocks, out),
                _ => {}
            }
        }
    }
    walk(&blocks, &mut lines);
    assert_eq!(lines, vec![Some(1), Some(4)]);
}

#[test]
fn preview_outline_tracks_displayed_headings_and_layout_offsets() {
    let mut app = md_app("# 一\n\n段落\n\n## 二\n");
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible);
    // 预览解析缓存由视图帧填充；先跑一帧再观察大纲与几何。
    let _ = app.view();
    let (blocks, headings) = {
        let cache = app.md_preview_cache.borrow();
        let (_, blocks) = cache.first().expect("预览已解析");
        (
            blocks.clone(),
            crate::md_preview::md_preview_headings(blocks),
        )
    };
    let seen: Vec<(usize, &str, usize)> = headings
        .iter()
        .map(|h| (h.block, h.slug.as_str(), h.level))
        .collect();
    assert_eq!(seen, vec![(0, "一", 1), (2, "二", 2)]);
    let _ = ViewTree::layout_default(&app);
    assert_eq!(
        app.md_preview_geometry.fit(),
        crate::md_preview::md_preview_fit_count(&blocks)
    );
    let y0 = app.md_preview_geometry.offset(0).expect("首标题有 y");
    let y2 = app.md_preview_geometry.offset(2).expect("末标题有 y");
    assert!(y2 > y0, "后面的标题必须更靠下：{y0} → {y2}");
    // 大纲高亮跟随滚动：顶部高亮首项，越过第二标题后高亮它，滚到底选最后一项。
    app.md_preview_geometry.set_scroll(0.0, y2 + 200.0);
    assert_eq!(
        crate::md_preview::md_outline_active(&headings, &app.md_preview_geometry),
        Some(0)
    );
    let _ = app.update(Message::MdPreviewScrolled {
        y: y2 + 1.0,
        max_y: y2 + 200.0,
    });
    assert_eq!(
        crate::md_preview::md_outline_active(&headings, &app.md_preview_geometry),
        Some(1),
        "滚动越过第二个标题后必须换高亮"
    );
    let _ = app.update(Message::MdPreviewScrolled {
        y: y2 + 200.0,
        max_y: y2 + 200.0,
    });
    assert_eq!(
        crate::md_preview::md_outline_active(&headings, &app.md_preview_geometry),
        Some(1),
        "滚到底时末尾标题因行程不足顶不上来，仍应高亮最后一项"
    );
    let _ = app.update(Message::MdPreviewScrolled { y: 0.0, max_y: 0.0 });
    assert_eq!(
        crate::md_preview::md_outline_active(&headings, &app.md_preview_geometry),
        Some(0)
    );
    // 跳转只影响预览滚动，不改正文/光标/撤销栈。
    let (before, cursor, depth, epoch) = {
        let ed = app.cur_handle.borrow();
        (
            ed.doc.to_text(),
            ed.cursor,
            ed.undo_stack.len(),
            ed.content_epoch,
        )
    };
    let _ = app.update(Message::MdJumpToHeading {
        block: 2,
        slug: "二".to_owned(),
    });
    let _ = app.update(Message::LinkClicked(crate::editor::LinkTarget::Anchor(
        "二".to_owned(),
    )));
    let ed = app.cur_handle.borrow();
    assert_eq!(ed.doc.to_text(), before);
    assert_eq!(
        (ed.cursor, ed.undo_stack.len(), ed.content_epoch),
        (cursor, depth, epoch)
    );
}

#[test]
fn outline_title_and_anchor_stamp_helpers_are_observable() {
    let title = crate::md_preview::md_outline_title("入门指南标题", 8);
    assert!(title.ends_with('…'), "超宽必须截断：{title:?}");
    let a = crate::md_preview::md_outline_stamp(&[]);
    let blocks = editpad_core::markdown::parse_markdown("# 甲\n# 乙\n");
    let h = crate::md_preview::md_preview_headings(&blocks);
    let b = crate::md_preview::md_outline_stamp(&h);
    assert_ne!(a, b, "锚点集合变化必须改变渲染上下文戳");
}

#[test]
fn incremental_fence_cache_stays_correct_after_edits_and_undo() {
    let mut app = md_app("```\n- 甲\n```\n");
    {
        let ed = app.cur_handle.borrow();
        assert!(ed.markdown_line_is_code(1), "围栏内首问");
        assert!(ed.markdown_line_is_code(0), "开栏行也属于代码区");
        assert!(ed.markdown_line_is_code(2), "闭栏行也属于代码区");
    }
    // 把开栏行删掉后，原第 1 行不再是代码正文。
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.cursor = crate::editor::CursorPos { line: 0, col: 0 };
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 3 });
        ed.insert_str("");
        assert!(!ed.markdown_line_is_code(1), "上方改掉围栏后缓存必须失效");
    }
    // 撤销恢复围栏后重新判为代码。
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert!(app.cur_handle.borrow().markdown_line_is_code(1));
}

#[test]
fn code_block_command_wraps_unwraps_and_grows_fence_for_backticks() {
    let mut app = md_app("甲\n乙\n");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 0 });
        ed.cursor = crate::editor::CursorPos { line: 1, col: 1 };
    }
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::CodeBlock)),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "```\n甲\n乙\n```\n");
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::CodeBlock)),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "甲\n乙\n");
    // 内容里有三连反引号时围栏必须更长，否则第一次出现就会被截断。
    let mut app = md_app("a ``` b");
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::CodeBlock)),
    );
    let text = app.cur_handle.borrow().doc.to_text();
    assert!(text.starts_with("````\n"), "实得 {text:?}");
    assert!(text.ends_with("\n````"), "实得 {text:?}");
}

#[test]
fn code_block_unwrap_from_the_closer_line_keeps_cursor_in_range() {
    let mut app = md_app("```\n甲\n```\n尾巴\n");
    set_caret(&mut app, 2, 3); // 光标停在闭栏行尾
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownBlock(MdBlockOp::CodeBlock)),
    );
    let ed = app.cur_handle.borrow();
    assert_eq!(ed.doc.to_text(), "甲\n尾巴\n");
    assert!(
        ed.cursor.line < ed.doc.line_count(),
        "光标行不得越界：{:?}",
        ed.cursor
    );
}

#[test]
fn heading_palette_opens_preview_from_command_and_lists_real_top_level_headings() {
    let mut app = md_app("# 一\n\n正文\n\n## 二\n\n```\n# 不是标题\n```\n\n### 三\n");
    assert!(!app.preview_visible);
    let action =
        crate::hotkeys::dispatch_action("md_jump_heading", crate::keyboard::Modifiers::empty());
    assert!(matches!(action, Some(Message::MdHeadingPalette)));
    let _ = app.update(Message::MdHeadingPalette);
    assert!(app.preview_visible, "从键盘命令进入时应自动打开预览");
    assert!(app.palette_visible);
    assert_eq!(app.palette_mode, crate::state::PaletteMode::Headings);
    let _ = app.view();
    let entries = app.palette_all_entries();
    let titles: Vec<String> = entries
        .iter()
        .map(|e| e.title.trim_matches('　').to_owned())
        .collect();
    assert_eq!(titles, vec!["一", "二", "三"], "围栏里的 # 不得当成标题");
    let details: Vec<&str> = entries.iter().map(|e| e.detail.as_str()).collect();
    assert_eq!(details, vec!["#", "##", "###"]);
    let targets: Vec<(usize, &str)> = entries
        .iter()
        .map(|e| {
            let (block, slug) = e.heading.as_ref().expect("标题条目必须带目标");
            (*block, slug.as_str())
        })
        .collect();
    assert_eq!(targets, vec![(0, "一"), (2, "二"), (4, "三")]);
    app.palette_input = "三".to_owned();
    let filtered = app.palette_filtered();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].title.trim_matches('　'), "三");
    let _ = ViewTree::layout_default(&app);
    let before = app.cur_handle.borrow().doc.to_text();
    let _ = app.palette_execute();
    assert!(!app.palette_visible, "选定标题后标题面板应收起");
    assert_eq!(app.cur_handle.borrow().doc.to_text(), before);
}

#[test]
fn code_language_palette_wraps_selection_and_every_listed_token_resolves() {
    let invalid: Vec<(&str, &str)> = crate::md_preview::MD_CODE_LANGUAGES
        .iter()
        .copied()
        .filter(|(token, _)| editpad_core::resolve_fence_language(token).is_none())
        .collect();
    assert!(
        invalid.is_empty(),
        "这些语言面板条目的 token 认不出来：{invalid:?}"
    );
    let mut app = md_app("甲\n乙\n");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.anchor = Some(crate::editor::CursorPos { line: 0, col: 0 });
        ed.cursor = crate::editor::CursorPos { line: 1, col: 1 };
    }
    let action =
        crate::hotkeys::dispatch_action("md_code_block_lang", crate::keyboard::Modifiers::empty());
    assert!(matches!(action, Some(Message::MdCodeLangPalette)));
    let _ = app.update(Message::MdCodeLangPalette);
    assert_eq!(app.palette_mode, crate::state::PaletteMode::CodeLang);
    let entries = app.palette_all_entries();
    assert_eq!(
        entries[0].title,
        app.t(editpad_core::Key::MdCodePlainText),
        "首项必须是纯文本退路"
    );
    assert_eq!(entries[0].code_language.as_deref(), Some(""));
    app.palette_input = "rust".to_owned();
    let filtered = app.palette_filtered();
    assert_eq!(filtered[0].code_language.as_deref(), Some("rust"));
    let _ = app.palette_execute();
    assert!(!app.palette_visible);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "```rust\n甲\n乙\n```\n"
    );
}

/// 行界全集（R-11/R-22）：VT/FF/NEL/LS/PS 在 ropey 里同样是行界。改写已有围栏
/// 的语言信息串时，旧写法只认 CRLF/LF/CR 三个后缀；开栏行以异体行界收尾时
/// `eol_len=0`，替换文本把行尾单元整个丢掉，开栏与下一行代码粘成同一行。
#[test]
fn code_language_rewrite_preserves_exotic_line_breaks_after_the_opener() {
    for br in ["\u{000B}", "\u{000C}", "\u{0085}", "\u{2028}", "\u{2029}"] {
        let src = format!("```{br}code{br}```{br}");
        let mut app = md_app(&src);
        set_caret(&mut app, 1, 0);
        dispatch(
            &mut app,
            Message::Edit(EditOp::MarkdownCodeBlockLang("rust".to_owned())),
        );
        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            format!("```rust{br}code{br}```{br}"),
            "开栏行尾 {br:?} 必须原字节保留，不得与代码行粘连"
        );
    }
    // 对照：普通 LF/CRLF 行尾的既有行为一字不变。
    let mut lf = md_app("```\ncode\n```\n");
    set_caret(&mut lf, 1, 0);
    dispatch(
        &mut lf,
        Message::Edit(EditOp::MarkdownCodeBlockLang("rust".to_owned())),
    );
    assert_eq!(lf.cur_handle.borrow().doc.to_text(), "```rust\ncode\n```\n");
    let mut crlf = md_app("```\r\ncode\r\n```\r\n");
    set_caret(&mut crlf, 1, 0);
    dispatch(
        &mut crlf,
        Message::Edit(EditOp::MarkdownCodeBlockLang("rust".to_owned())),
    );
    assert_eq!(
        crlf.cur_handle.borrow().doc.to_text(),
        "```rust\r\ncode\r\n```\r\n"
    );
    // 无围栏时把触及行包进围栏：开栏行沿用首行自己的异体行界，不混入 LF。
    for br in ["\u{000B}", "\u{2028}"] {
        let src = format!("甲{br}");
        let mut app = md_app(&src);
        set_caret(&mut app, 0, 0);
        dispatch(
            &mut app,
            Message::Edit(EditOp::MarkdownCodeBlockLang("rust".to_owned())),
        );
        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            format!("```rust{br}甲{br}```{br}"),
            "包裹时围栏行尾应沿用 {br:?}"
        );
    }
}

#[test]
fn code_language_command_rewrites_existing_fence_and_reports_noop() {
    let mut app = md_app("```py\n甲\n```\n");
    set_caret(&mut app, 1, 0);
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownCodeBlockLang("toml".to_owned())),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "```toml\n甲\n```\n");
    let depth = app.cur_handle.borrow().undo_stack.len();
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownCodeBlockLang("toml".to_owned())),
    );
    assert_eq!(
        app.cur_handle.borrow().undo_stack.len(),
        depth,
        "同语言重复执行不产快照"
    );
    assert!(
        app.status.contains("已经使用该语言"),
        "实得 {:?}",
        app.status
    );
    // 纯文本选项只去掉语言标记，不拆围栏；未闭合围栏也只改开栏，不猜内容边界。
    dispatch(
        &mut app,
        Message::Edit(EditOp::MarkdownCodeBlockLang(String::new())),
    );
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "```\n甲\n```\n");
    let mut open = md_app("```\n甲\n");
    set_caret(&mut open, 1, 0);
    dispatch(
        &mut open,
        Message::Edit(EditOp::MarkdownCodeBlockLang("rust".to_owned())),
    );
    assert_eq!(open.cur_handle.borrow().doc.to_text(), "```rust\n甲\n");

    let mut plain = Editpad::default();
    let before = plain.cur_handle.borrow().doc.to_text();
    dispatch(
        &mut plain,
        Message::Edit(EditOp::MarkdownCodeBlockLang("rust".to_owned())),
    );
    assert_eq!(plain.cur_handle.borrow().doc.to_text(), before);
    assert!(plain.status.contains("Markdown"), "实得 {:?}", plain.status);
}

#[test]
fn heading_palette_is_markdown_only_and_reports_empty_documents() {
    let mut plain = Editpad::default();
    let _ = plain.update(Message::MdHeadingPalette);
    assert!(!plain.palette_visible);
    assert!(!plain.preview_visible);
    assert!(plain.status.contains("Markdown"), "实得 {:?}", plain.status);

    let mut app = md_app("只有正文\n");
    let _ = app.update(Message::MdHeadingPalette);
    let _ = app.view();
    assert!(app.palette_all_entries().is_empty());
    assert_eq!(
        app.palette_empty_label(),
        app.t(editpad_core::Key::StMdNoHeadings)
    );
}
