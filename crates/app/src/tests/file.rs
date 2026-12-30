use super::*;

// ---------- P35 打开落新页的别名失步（P32 本轮发现） ----------

#[test]
fn opening_into_new_tab_keeps_editor_alias_in_sync() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/a.txt")));
    let seq_a = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq_a,
            Ok((
                editpad_core::Document::from_str("content A"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    // 打开 B：当前页已命名 → 落新页 idx1 并「聚焦」（active_tab 切过去）
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/b.txt")));
    let seq_b = app.job_seq;
    assert_eq!(app.active_tab, 1, "打开即聚焦新页");
    dispatch(
        &mut app,
        Message::Loaded(
            seq_b,
            Ok((
                editpad_core::Document::from_str("content B"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    // 加载完成后直接输入（无任何显式切换）：必须落在聚焦的新页。
    // 失步缺陷下 cur_handle 仍指页 0——敲字打进上一个文档。
    // （打开文件后光标在文首 0:0，插入落在开头是既有正确语义；
    //  本测试钉住的是「落进哪一页」，不是行内位置。）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("+X".into())));
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "+Xcontent B",
        "输入必须落在聚焦的新页"
    );
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "content A",
        "旧页不得被误改"
    );
    // 渲染源与活动页一致
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "+Xcontent B");
}

#[test]
fn preview_toggle_only_flips_for_markdown_documents() {
    // .md 扩展名经别名层得到 Markdown 语法 → 开关生效
    let mut md = Editpad::default();
    dispatch(
        &mut md,
        Message::FileDropped(PathBuf::from("C:/doc/readme.md")),
    );
    let seq = md.job_seq;
    dispatch(
        &mut md,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("# 标题\n正文"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(!md.preview_visible);
    dispatch(&mut md, Message::PreviewToggled);
    assert!(md.preview_visible);
    dispatch(&mut md, Message::PreviewToggled);
    assert!(!md.preview_visible);

    // 非 Markdown 页：不翻转并提示
    let mut app = json_app("{}");
    dispatch(&mut app, Message::PreviewToggled);
    assert!(!app.preview_visible);
    assert!(app.status.contains("仅支持 Markdown"), "{:?}", app.status);
}

/// O-6：预览的**解析结果**必须按内容签名缓存。
///
/// 两条断言各挡一头：
/// - 签名不变 → 复用同一份块表。用 `Rc::ptr_eq` 观测「确实没有重解析」，
///   而不是靠耗时断言去猜（耗时在忙机器假红、温热假绿，本仓已两次因此
///   把成本契约改成可观测的计数/同一性）。
/// - 内容一变 → 立即重建，且新块表就是新文档的解析结果（预览陈本是用户
///   看得见的错误）。
///
/// ⚠️ 这一格**不覆盖**等长改动：键里的 `Tab::version` 分量只在真实编辑时 +1
/// （`Tab::note_mutation` 是该字段唯一写入点），本用例只改文档长度。
/// 「等长且版本未动」那一形由下面的 `p469_...` 实测——它量出靠字节数与行数两个
/// 指纹兜不住一次外部重载，得看 `content_epoch`（P469 之前这里写的是"据代码推定、
/// 由 version 分量兜住"，那句推定被用例否掉了）。
#[test]
fn markdown_preview_cache_is_reused_until_content_changes() {
    fn md_app(text: &str) -> Editpad {
        let mut app = Editpad::default();
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from("C:/x/notes.md")),
        );
        let seq = app.job_seq;
        let doc = editpad_core::Document::from_str(text);
        dispatch(
            &mut app,
            Message::Loaded(seq, Ok((doc, String::new(), "UTF-8".to_owned()))),
        );
        dispatch(&mut app, Message::PreviewToggled);
        assert!(app.preview_visible, ".md 页应能开预览");
        app
    }
    let cached = |app: &Editpad| -> std::rc::Rc<Vec<editpad_core::markdown::MdBlock>> {
        app.md_preview_cache
            .borrow()
            .first()
            .expect("预览开态走过一次 view() 后应建立解析缓存")
            .1
            .clone()
    };

    let src = "# 标题\n\n正文 alpha\n";
    let app = md_app(src);
    // 本用例钉的是**解析缓存的失效判据**（内容变了要换新块表），不是节流：第 316 轮把
    // 全篇重解析也挪进节流窗口后，窗口内"内容变了"是**允许**不重解析的，所以这里先把
    // 窗口设 0（thread_local，用例结尾还原），钉的仍是"键一变就换表"这一件事。
    crate::md_preview::MD_SWAP_WINDOW_MS.with(|c| c.set(0));
    let _ = app.view();
    let first = cached(&app);
    assert_eq!(
        &first[..],
        &editpad_core::markdown::parse_markdown(src)[..],
        "缓存内容必须就是本页文档的解析结果"
    );

    // 内容未变：再画 10 帧也不得重解析
    for _ in 0..10 {
        let _ = app.view();
    }
    assert!(
        std::rc::Rc::ptr_eq(&first, &cached(&app)),
        "签名未变却重建了块表：预览缓存在逐帧重解析"
    );

    // 内容变了：必须换新块表，且换的是新文档的结果
    app.cur_handle
        .borrow_mut()
        .insert_str("\n## 追加章节\n\n尾部内容 beta\n");
    let _ = app.view();
    let second = cached(&app);
    assert!(
        !std::rc::Rc::ptr_eq(&first, &second),
        "内容已变仍复用旧块表：预览会陈旧"
    );
    let now = app.cur_handle.borrow().doc.to_text();
    assert_eq!(
        &second[..],
        &editpad_core::markdown::parse_markdown(&now)[..],
        "重建后的块表必须对应改动后的正文"
    );
    assert!(
        second
            .iter()
            .any(|b| matches!(b, editpad_core::markdown::MdBlock::Heading { level: 2, .. })),
        "追加的二级标题应出现在新块表里"
    );
    crate::md_preview::MD_SWAP_WINDOW_MS.with(|c| c.set(crate::md_preview::MD_PREVIEW_SWAP_MS));
}

/// P469＝**等长的外部重载后预览停在旧版、而且不会自愈**：解析缓存的键是
/// `(页 id, Tab::version, 字节数, 行数)`，而装载那条路**不推 version**
/// （`tab.rs:138` 那句注释自己写着"只在真实改动时 +1、装载不回卷"；上面那条
/// 姊妹用例也登记了"本用例只改文档长度，没有构造等长且版本未动的场景"）。
/// ⇒ 磁盘上的文件被换成字节数与行数都相同的另一版，四个键分量一个都没变，
/// 预览继续画上一版：左半是磁盘新版、右半是旧版，只有用户再敲一下字才会纠正。
#[test]
fn p469_an_equal_length_reload_invalidates_the_preview_parse_cache() {
    crate::md_preview::MD_SWAP_WINDOW_MS.with(|c| c.set(0)); // 关掉节流：键一变就当帧换
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("x\ny\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, "夹具自证：预览已开");
    let _ = app.view();
    let cached = |app: &Editpad| -> std::rc::Rc<Vec<editpad_core::markdown::MdBlock>> {
        app.md_preview_cache
            .borrow()
            .first()
            .expect("预览开态走过一次 view() 后应建立解析缓存")
            .1
            .clone()
    };
    assert_eq!(
        &cached(&app)[..],
        &editpad_core::markdown::parse_markdown("x\ny\n")[..],
        "夹具自证：缓存里是第一版"
    );

    // 重载：同一个页、字节数与行数都相同的新版（键的另两个分量因此照旧）
    let v_before = app.tabs[0].version;
    let page = app.tabs[0].id;
    dispatch(&mut app, Message::ConfirmExternalReload(page));
    let job = app
        .active_load
        .clone()
        .expect("夹具自证：应有一次落在这一页的在途装载");
    dispatch(
        &mut app,
        Message::Loaded(
            job.id,
            Ok((
                editpad_core::Document::from_str("q\ny\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "q\ny\n",
        "夹具自证：新版已落进这一页"
    );
    assert_eq!(
        app.tabs[0].version, v_before,
        "夹具自证：装载不推 version（键指望不上它）"
    );

    let _ = app.view();
    let now = app.cur_handle.borrow().doc.to_text();
    assert_eq!(
        &cached(&app)[..],
        &editpad_core::markdown::parse_markdown(&now)[..],
        "等长重载后预览仍用旧块表＝左半新版、右半上一版"
    );
    crate::md_preview::MD_SWAP_WINDOW_MS.with(|c| c.set(crate::md_preview::MD_PREVIEW_SWAP_MS));
}

// ---------- P22 第二批：格式化 JSON ----------

/// 构造一个已按 .json 加载完成的应用。
fn json_app(text: &str) -> Editpad {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/data.json")),
    );
    let seq = app.job_seq;
    let doc = editpad_core::Document::from_str(text);
    dispatch(
        &mut app,
        Message::Loaded(seq, Ok((doc, String::new(), "UTF-8".to_owned()))),
    );
    app
}

#[test]
fn format_json_pretty_prints_and_is_revertible() {
    let mut app = json_app("{\"b\":1,\"a\":[2,3]}");
    dispatch(&mut app, Message::FormatJson);
    let expected = "{\n  \"b\": 1,\n  \"a\": [\n    2,\n    3\n  ]\n}";
    assert_eq!(app.cur_handle.borrow().doc.to_text(), expected);
    assert!(app.tab().dirty, "格式化属于内容修改，必须置脏");
    assert_eq!(app.status, "已格式化 JSON");

    // 可撤销：replace_whole_document 走快照链
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "{\"b\":1,\"a\":[2,3]}",
        "撤销应还原到格式化前"
    );
}

/// 已经规范的 JSON 再按一次格式化：输出与原文逐字相同就没有任何后果。
/// 旧实现无条件 replace_whole_document ⇒ 干净页被置脏、内容版本推进（排一次
/// 无意义的自动保存）、撤销栈多一格、选区与光标被重置到文首，还回报
/// 「已格式化 JSON」。这与 ConvertEol/大小写/排序的 no-op 口径分叉。
#[test]
fn format_json_of_an_already_formatted_document_has_no_side_effects() {
    for eol in [editpad_core::LineEnding::Lf, editpad_core::LineEnding::CrLf] {
        let pretty = eol.normalize("{\n  \"b\": 1,\n  \"a\": [\n    2,\n    3\n  ]\n}");
        let mut app = json_app(&pretty);
        {
            let mut ed = app.cur_handle.borrow_mut();
            ed.cursor = crate::editor::CursorPos { line: 3, col: 2 };
            ed.anchor = Some(crate::editor::CursorPos { line: 1, col: 1 });
        }
        let cursor_before = app.cur_handle.borrow().cursor;
        let anchor_before = app.cur_handle.borrow().anchor;
        let version_before = app.tab().version;
        let undo_before = app.cur_handle.borrow().undo_stack.len();
        let status_before = app.status.clone();
        let status_error_before = app.status_is_error;
        assert!(!app.tab().dirty, "夹具自证：刚加载的页是干净的");

        dispatch(&mut app, Message::FormatJson);

        assert_eq!(app.cur_handle.borrow().doc.to_text(), pretty, "{eol:?}");
        assert!(!app.tab().dirty, "{eol:?}: 无变化不得把干净页置脏");
        assert_eq!(
            app.tab().version,
            version_before,
            "{eol:?}: 无变化不得推进内容版本/排无谓自动保存"
        );
        assert_eq!(
            app.cur_handle.borrow().undo_stack.len(),
            undo_before,
            "{eol:?}: 无变化不得多产一格撤销快照"
        );
        assert_eq!(
            app.cur_handle.borrow().cursor,
            cursor_before,
            "{eol:?}: 无变化不得把光标弹回文首"
        );
        assert_eq!(
            app.cur_handle.borrow().anchor,
            anchor_before,
            "{eol:?}: 无变化不得清掉选区"
        );
        assert_eq!(app.status, status_before, "{eol:?}: 不得谎报已格式化");
        assert_eq!(app.status_is_error, status_error_before);
    }
}

#[test]
fn format_json_keeps_the_document_line_ending_instead_of_forcing_lf() {
    // P384：`format_json` 的输出只发 `"\n"`，而调用方把那份文本直接 `from_str` 回写
    // ⇒ 一份 CRLF 的 .json（Windows 上最常见形态）格式化一次，行尾整篇被改成 LF：
    // 状态栏行尾徽章跳档、整文件被记成已改并排一次自动保存＝磁盘上整篇翻动。
    // 〔行尾转换〕是一条**显式命令**，用户从没要求过它。兄弟入口
    // `replace_all_document` 恰恰刻意把替换文本归一到文档的主导行尾＝同一件事两份口径。
    const LF_BODY: &str = "{\n  \"a\": 1\n}"; // 格式化后的**唯一**正确形状（LF 版）
    for target in [
        editpad_core::LineEnding::CrLf,
        editpad_core::LineEnding::Cr,
        editpad_core::LineEnding::Lf,
    ] {
        // 输入用该目标行尾写成一份"已经带换行"的 JSON ⇒ detect 一定认得出主导行尾
        // （`{"a":1}` 那种单行输入根本不含换行，那样造出来的夹具看不见这一格）
        let input = target.normalize("{\n\"a\": 1\n}");
        let mut app = json_app(&input);
        assert_eq!(
            app.cur_handle.borrow().doc.line_ending(),
            target,
            "夹具自证：格式化之前这一页的主导行尾就是 {target:?}"
        );
        let expected = target.normalize(LF_BODY);

        dispatch(&mut app, Message::FormatJson);

        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            expected,
            "格式化只该改缩进与换行位置，不该顺手改行尾（{target:?}）"
        );
        assert_eq!(
            app.cur_handle.borrow().doc.line_ending(),
            target,
            "格式化之后行尾必须还是原来那一种（{target:?}）"
        );
    }
}

#[test]
fn format_json_reports_error_position_and_keeps_document() {
    let bad = "{\"a\": 1,,}";
    let mut app = json_app(bad);
    dispatch(&mut app, Message::FormatJson);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        bad,
        "校验失败不得改动文档"
    );
    assert!(
        app.status.contains("JSON 格式化失败") && app.status.contains("第"),
        "状态栏应带出错误行列，实际 {:?}",
        app.status
    );
}

#[test]
fn format_json_is_noop_for_non_json_documents() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/notes/plain.txt")),
    );
    let seq = app.job_seq;
    let doc = editpad_core::Document::from_str("{not:json,but:plain txt}");
    dispatch(
        &mut app,
        Message::Loaded(seq, Ok((doc, String::new(), "UTF-8".to_owned()))),
    );
    dispatch(&mut app, Message::FormatJson);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "{not:json,but:plain txt}",
        "非 JSON 文档不得被改动"
    );
    assert!(app.status.contains("仅对 JSON"), "应提示语法不匹配");
}

#[test]
fn ctrl_shift_f_maps_to_format_json_but_ctrl_f_stays_find() {
    use iced::keyboard::{self};
    let shift_ctrl = keyboard::Modifiers::CTRL | keyboard::Modifiers::SHIFT;
    assert!(matches!(
        handle_key_defaults(keyboard::Key::Character("F".into()), shift_ctrl),
        Some(Message::FormatJson)
    ));
    // 普通 Ctrl+F 不受影响
    assert!(matches!(
        handle_key_defaults(
            keyboard::Key::Character("f".into()),
            keyboard::Modifiers::CTRL
        ),
        Some(Message::FindToggled)
    ));
}

#[test]
fn whole_document_write_entries_refuse_read_only_pages() {
    // 只读锁原本只挡 `apply_edit` 里的 `edit_op_mutates` 那道闸，而 `FormatJson`
    // 与 `ConvertEol` 是直接调 `replace_whole_document` 换整份文档的旁路（定案
    // R-4 说的是同一件事，当时补的是替换四条入口，这两条是同族余下的）。
    // 这里断的不止「正文没被改」：这两条原本还会置脏，而 `tab_autosave_ready`
    // 只看 `dirty`——开着自动保存时，两秒后磁盘上那份被用户明确锁定不许动的
    // 文件就被覆写了，而只读页上撤销本身又被 `edit_op_mutates` 拒收，
    // 不先解锁就反悔不了。故 `autosave_inflight` 必须是 false。
    let locked = Editpad::default()
        .t(editpad_core::Key::StDocReadOnlyLocked)
        .to_owned();

    let eol_app = || {
        let app = loaded_txt_app();
        app.cur_handle
            .borrow_mut()
            .reset_document(editpad_core::Document::from_str("a\nb\nc\n"));
        app
    };
    // (入口名, 夹具, 要派发的消息)
    type Entry = (&'static str, fn() -> Editpad, fn() -> Message);
    let cases: [Entry; 2] = [
        (
            "FormatJson",
            || json_app("{\"b\":1}"),
            || Message::FormatJson,
        ),
        ("ConvertEol", eol_app, || {
            Message::ConvertEol(editpad_core::LineEnding::CrLf)
        }),
    ];

    for (what, build, msg) in cases {
        // 两趟：加锁必须被拒，未加锁必须照改——后者是防空转的正对照（否则
        // 「正文不变／不置脏／不排任务」四格在「夹具压根没走到写入」时也会全绿）
        for lock in [true, false] {
            let mut app = build();
            app.settings.autosave_enabled = true;
            if lock {
                app.cur_handle.borrow_mut().read_only = true;
            }
            let before = app.cur_handle.borrow().doc.to_text();
            let v0 = app.tab().version;
            app.status = "哨兵".into();

            let _ = app.update(msg());

            if lock {
                assert_eq!(
                    app.cur_handle.borrow().doc.to_text(),
                    before,
                    "{what} 不得改动只读页正文"
                );
                assert!(!app.tab().dirty, "{what} 不得在只读页置脏");
                assert_eq!(app.tab().version, v0, "{what} 不得推进版本");
                assert_eq!(
                    app.status, locked,
                    "{what} 应给出与 `Edit` 拒收分支同一句话，实得 {:?}",
                    app.status
                );
                assert!(
                    !app.tabs[0].autosave_inflight,
                    "{what} 不得给只读页排自动保存任务（那就是覆写磁盘）"
                );
            } else {
                assert_ne!(
                    app.cur_handle.borrow().doc.to_text(),
                    before,
                    "未加锁的 {what} 必须改写正文（否则加锁那趟是空断言）"
                );
                assert!(app.tab().dirty, "未加锁的 {what} 必须置脏");
                assert_eq!(app.tab().version, v0 + 1, "未加锁的 {what} 必须推进版本");
                assert!(
                    app.tabs[0].autosave_inflight,
                    "未加锁的 {what} 必须排上自动保存"
                );
            }
        }
    }
}

// ---------- P18 即时保存 ----------

/// P374（池 ⑪）：直接换整份文档的旁路入口，**忙时**一律不许动手。
///
/// 兄弟 `ConvertEol` 早就带着 `busy || active_load` 那道闸，`FormatJson` 在 P334
/// 补只读闸时没补忙闸＝定案 R-4 那族剩下的半格。可复现的形状＝**当前这一页正被一次
/// 在途重载换掉**（〔重载〕按页 id 落回同一页、不切页）：改前那一下格式化会写到"即将
/// 被整体替换"的旧正文上、置脏并推进版本，状态栏还写着「已格式化 JSON」；到货之后
/// `reset_document` 把这一切抹掉＝用户按的那一下什么都没留下，只留下一句假话。
#[test]
fn whole_document_entries_refuse_while_a_load_is_in_flight() {
    let json_doc = || json_app("{\n\"b\":1\n}");
    // (入口名, 夹具, 要派发的消息)
    type Entry = (&'static str, fn() -> Editpad, fn() -> Message);
    let cases: [Entry; 2] = [
        ("FormatJson", json_doc, || Message::FormatJson),
        ("ConvertEol", json_doc, || {
            Message::ConvertEol(editpad_core::LineEnding::CrLf)
        }),
    ];

    for (what, build, msg) in cases {
        let before = build().cur_handle.borrow().doc.to_text();

        // 对照趟：不忙时必须照改——否则下面那三格在"夹具压根没走到写入"时也会全绿
        let mut idle = build();
        let v0 = idle.tab().version;
        dispatch(&mut idle, msg());
        assert_ne!(
            idle.cur_handle.borrow().doc.to_text(),
            before,
            "对照组：不忙的 {what} 必须改写正文"
        );
        assert_eq!(idle.tab().version, v0 + 1, "对照组：{what} 应推进版本");

        // 被测趟：这一页正有一次在途加载要把它整体换掉
        let mut app = build();
        let tab_id = app.tab().id;
        dispatch(&mut app, Message::ConfirmExternalReload(tab_id));
        let job = app
            .active_load
            .clone()
            .expect("夹具：应有一次落在当前页的在途加载");
        assert!(app.busy, "夹具：加载在途即 busy");
        assert_eq!(job.tab_id, tab_id, "夹具：那一页就是要被替换的当前页");

        let _ = app.update(msg());
        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            before,
            "{what} 不得往「正被整体替换」的那一页写（改前实测：旧正文被格式化并置脏）"
        );
        assert!(!app.tab().dirty, "{what} 不得在途期间置脏");
        assert_eq!(app.tab().version, v0, "{what} 不得在途期间推进版本");

        // 后果留档：那次在途加载照常到货，改前的写入在这一步被抹干净
        dispatch(
            &mut app,
            Message::Loaded(
                job.id,
                Ok((
                    editpad_core::Document::from_str("{\n  \"b\": 2\n}\n"),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            "{\n  \"b\": 2\n}\n",
            "夹具：到货确实整体替换了这一页"
        );
    }
}

#[test]
fn edit_schedules_single_inflight_autosave_and_success_clears_dirty() {
    let mut app = loaded_txt_app();
    // P63：即时保存改为显式选择——本测试验证的是开启后的机制
    assert!(!app.settings.autosave_enabled);
    app.settings.autosave_enabled = true;

    // 编辑置脏并派发防抖任务（版本号在页上推进）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tab().dirty);
    assert!(app.tabs[0].autosave_inflight, "首次编辑应排队本页防抖任务");
    let scheduled_version = app.tab().version;
    let tid = app.tabs[0].id;
    let scheduled_gen = app.tabs[0]
        .autosave_gen
        .load(std::sync::atomic::Ordering::Relaxed);

    // 连续再编辑：inflight 去重不重复排队；版本继续推进
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    assert!(app.tabs[0].autosave_inflight);
    assert_eq!(app.tab().version, scheduled_version + 1);

    // 任务回报且版本一致 → 清脏解除挂起
    dispatch_tab_autosaved_with_gen(
        &mut app,
        tid,
        scheduled_version + 1,
        PathBuf::from("C:/doc/note.txt"),
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
        scheduled_gen,
    );
    assert!(!app.tab().dirty, "版本一致时落盘应清脏");
    assert!(!app.tabs[0].autosave_inflight);
}

#[test]
fn autosave_stale_version_keeps_dirty() {
    // 快照之后又有编辑：迟到的「保存成功」不得清脏（否则丢改动标记）
    let mut app = loaded_txt_app();
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let stale = app.tab().version;
    let tid = app.tabs[0].id;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));

    dispatch_tab_autosaved(
        &mut app,
        tid,
        stale,
        PathBuf::from("C:/doc/note.txt"),
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );

    assert!(
        app.tab().dirty,
        "版本不符应保持置脏（迟到的成功不得清脏标记）"
    );
    // 契约更新（P183）：账目未清时必须重排一轮防抖，所以这里是
    // `inflight == true` 而不是旧的「解除挂起」——停在未挂起就等于
    // 「用户不再敲字就永远差最后一笔」。见
    // autosave_written_with_stale_version_rearms_debounce。
    assert!(
        app.tabs[0].autosave_inflight,
        "保持置脏的同时必须重新排队，不是停摆"
    );
}

/// 迟到的「写成功」+ 版本不符 = 磁盘上少最后一次编辑。旧实现在这里
/// 只是「保持置脏」就结束，**不再重排**：用户停手后没有新的触发点，
/// 自动保存静默停摆（同一函数里 `Superseded` 分支早就有重排先例）。
#[test]
fn autosave_written_with_stale_version_rearms_debounce() {
    let (mut app, path) = loaded_real_file_app("autosave-rearm");
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let stale = app.tabs[0].version;
    let tid = app.tabs[0].id;
    // 写盘窗口内又敲一个字（代次作废在途快照，但内容版本继续推进）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    app.tabs[0].autosave_inflight = true;

    dispatch_tab_autosaved(
        &mut app,
        tid,
        stale,
        path,
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );

    assert!(app.tabs[0].dirty, "版本不符应保持置脏");
    assert!(
        app.tabs[0].autosave_inflight,
        "账目未清必须重新排上防抖，否则最后一笔永不落盘"
    );
}

/// 守卫拦下时**不得**自我重排（否则每 2s 撞同一面墙）；但用户〔忽略〕
/// 表态之后，仍置脏的页必须重新排上防抖。
#[test]
fn acknowledging_external_change_rearms_autosave() {
    let (mut app, path) = loaded_real_file_app("autosave-ack-rearm");
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
    std::fs::write(&path, "externally replaced").unwrap();

    dispatch_tab_autosaved(
        &mut app,
        tid,
        version,
        path.clone(),
        AutosaveOutcome::SkippedExternalChange,
    );
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0]),
        "应交给提示条裁决"
    );
    assert!(!app.tabs[0].autosave_inflight, "被拦下的一轮不该自我重排");

    let id0 = app.tabs[0].id;
    dispatch(&mut app, Message::IgnoreExternalChange(id0));
    assert!(app.external_change.is_none());
    assert!(
        app.tabs[0].autosave_inflight,
        "裁决之后自动保存要重新生效，否则磁盘永远差这一笔"
    );
}

#[test]
fn reload_clicked_while_a_load_is_running_keeps_the_prompt() {
    // P388（池 M4）：〔重新加载〕那颗按钮先把自己从队列里摘掉（队列空就整条收起提示条），
    // **然后**才调 `start_loading`，而后者开头的 busy 早退是静默的（`file.rs:837`）。
    // 于是通道被占的那一次点击＝提示条没了、什么都没重载，用户以为已经取回磁盘新版；
    // 继续编辑后一次保存才被 P63 拦下报"文件被外部修改"。
    let (mut app, path) = loaded_real_file_app("reload-busy-keeps-prompt");
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
    std::fs::write(&path, "externally replaced").unwrap();
    dispatch_tab_autosaved(
        &mut app,
        tid,
        version,
        path.clone(),
        AutosaveOutcome::SkippedExternalChange,
    );
    let page = app.tabs[0].id;
    assert!(
        app.external_change
            .as_ref()
            .is_some_and(|q| q == &vec![page]),
        "夹具自证：外部改动已交给提示条裁决，实际 {:?}",
        app.external_change
    );

    // 占住装载通道：新建一页（干净空页 ⇒ 拖开的文件就地落进它），于是 busy == true
    dispatch(&mut app, Message::NewTab);
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/other.txt")),
    );
    let job = app.active_load.clone().expect("夹具自证：应有一次装载在途");
    assert!(app.busy, "夹具自证：通道此刻被占");

    dispatch(&mut app, Message::ConfirmExternalReload(page));
    assert!(
        app.external_change
            .as_ref()
            .is_some_and(|q| q.contains(&page)),
        "这一次什么都没重载 ⇒ 提示条不许被吃掉，实际 {:?}",
        app.external_change
    );
    assert_eq!(
        app.active_load.as_ref().map(|j| j.id),
        Some(job.id),
        "被占的通道也不该顺手起第二次装载"
    );

    // 反面对照：通道空出来后同一颗按钮真的去重载（挡住"提示条永远不消失"那种过宽修法）
    dispatch(
        &mut app,
        Message::Loaded(
            job.id,
            Ok((
                editpad_core::Document::from_str("other\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(!app.busy, "夹具自证：上一次装载已结算");
    dispatch(&mut app, Message::ConfirmExternalReload(page));
    assert!(
        !app.external_change
            .as_ref()
            .is_some_and(|q| q.contains(&page)),
        "真的发起了重载 ⇒ 这一页该从队列里出去，实际 {:?}",
        app.external_change
    );
    assert!(app.active_load.is_some(), "此刻应为那一页重新起一次装载");
    let _ = std::fs::remove_file(&path);
}

/// 外部改动提示条的队列里只许装**活页**。渲染取的是 `queue.first()` 那一页
/// （`view/mod.rs:718-720`：按 id 找页，找不到就整条不出现），所以队首那一页被关掉之后，
/// 队列里还活着的那一页从此**点不到**〔重新加载〕／〔忽略〕——而巡检只跑在窗口聚焦
/// 与监视节拍上，用户一直开着窗口就不会有第二问。三条「真的移除了页」的漏斗
/// 各自都清了别的按页记账名单（P369／P382／P389 那一族），唯独没清这一份。
#[test]
fn closing_a_page_purges_its_pending_external_change_entry() {
    let dir = scratch_dir("external-dead-head");
    std::fs::create_dir_all(&dir).unwrap();
    let path_a = dir.join("a.txt");
    let path_b = dir.join("b.txt");
    std::fs::write(&path_a, "base-a").unwrap();
    std::fs::write(&path_b, "base-b").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path_a.clone()));
    let seq_a = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq_a,
            Ok((
                editpad_core::Document::from_str("base-a"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::FileDropped(path_b.clone()));
    let seq_b = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq_b,
            Ok((
                editpad_core::Document::from_str("base-b"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 第三页是当前的空页：它没有路径，不该进队列，也让前两页都成后台页
    // （活动页干净时巡检走"静默重载"那支，不进队列）
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs.len(), 3, "夹具自证：三页，当前是那份空页");

    std::fs::write(&path_a, "extern-a").unwrap();
    std::fs::write(&path_b, "extern-b").unwrap();
    dispatch(&mut app, Message::WindowFocused);
    let (id_a, id_b) = (app.tabs[0].id, app.tabs[1].id);
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0, 1]),
        "夹具自证：两份外部改动都交给了提示条，顺序＝页序，实际 {:?}",
        app.external_change
    );

    // 关掉队首那一页（干净页 ⇒ 直接落 `close_tab_now` 漏斗）
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.tabs.len(), 2, "夹具自证：队首那一页已关");
    assert!(
        !app.external_change
            .as_ref()
            .is_some_and(|q| q.contains(&id_a)),
        "死页不许留在队列里，实际 {:?}",
        app.external_change
    );
    assert_eq!(
        app.external_change,
        Some(vec![id_b]),
        "活着那一页必须重新成为条子指得见的第一页"
    );

    // 再关掉队列里最后一份 ⇒ 整条收起，而不是挂着两个死 id
    dispatch(&mut app, Message::CloseTabAt(0));
    assert!(
        app.external_change.is_none(),
        "队列空了就该收到 None，实际 {:?}",
        app.external_change
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「装载在途 ⇒ `busy` 同为真」这条不变量是几处判据的地基：`menu_writable()` 与
/// `load_channel_available()` 都只问 `busy`。本轮把八处手写的
/// `busy || active_load.is_some()` 收成 `io_channel_busy()`（卫生项＝A6），顺手把
/// 这条一直成立却没人钉的关系钉住——谁在别处清了 `busy` 而留着装载在途，这里就红。
#[test]
fn an_in_flight_load_holds_both_channel_flags() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::NewTab);
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/in-flight.txt")),
    );
    let job = app.active_load.clone().expect("夹具自证：应有一次装载在途");
    assert!(
        app.busy,
        "装载在途时 busy 必须同为真——只问 busy 的消费者不能瞎"
    );
    assert!(
        app.io_channel_busy(),
        "收成一份的判据必须与那两个标记同起同落"
    );
    // 正对照：通道被占 ⇒ 两处"只问 busy"的消费者当场就判为不可用（不是空断言）
    assert!(!app.menu_writable(), "通道被占时正文菜单不该报\"可写\"");
    assert!(!app.load_channel_available(), "装载通道同样判为被占");

    // 结算：两个标记一起落下（唯一的清算点就在 `Loaded` 臂里）
    dispatch(
        &mut app,
        Message::Loaded(
            job.id,
            Ok((
                editpad_core::Document::from_str("in flight\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(app.active_load.is_none(), "夹具自证：装载已结算");
    assert!(
        !app.io_channel_busy(),
        "结算后两个标记必须一起落下，否则通道永远显得被占"
    );
    assert!(app.menu_writable(), "正对照：通道空出来后菜单回到可写");
}

#[test]
fn autosave_write_honors_tab_save_encoding_not_always_utf8() {
    // 自动保存落盘必须按标签页的保存编码：旧实现恒 UTF-8，会把用户
    // 选定 GBK 的文件静默转码覆写回磁盘。直击防抖线程体的落盘动作，
    // 钉死 GBK 形态（磁盘字节 ≠ UTF-8，且能被嗅探加载回原文本）。
    let dir = scratch_dir("autosave-encoding");
    let path = dir.join("gbk.txt");
    let text = "中文内容";
    let doc = editpad_core::Document::from_str(text);
    let outcome = write_to_disk(
        &path,
        &doc,
        editpad_core::TextEncoding::Gbk,
        editpad_core::Lang::default(),
    );
    assert!(
        matches!(outcome, AutosaveOutcome::Written(_)),
        "落盘应成功，实际 {outcome:?}"
    );
    let bytes = std::fs::read(&path).unwrap();
    assert_ne!(bytes, text.as_bytes(), "磁盘不得是 UTF-8 形态");
    let loaded = editpad_core::load_document_streaming(&path, |_| {}).unwrap();
    assert_eq!(loaded.doc.to_text(), text, "按 GBK 嗅探读回应无损");
    assert_eq!(loaded.encoding, "GBK");
}

/// P263 + M1/E2：**调度点**必须走统一有效编码解析 `autosave_encoding`。
/// UTF-16LE/BE 在 E1 成为可写目标后不再跳过——自动保存必须按页面的源编码
/// + BOM 事实落盘；GBK 标签的页照旧要排得上。
#[test]
fn autosave_scheduling_uses_effective_encoding_and_includes_utf16() {
    // ① UTF-16LE 页：必须排得上自动保存，且算出的就是带 BOM 的 UTF-16LE
    let mut app = loaded_txt_app();
    app.settings.autosave_enabled = true;
    app.tabs[0].encoding_label = "UTF-16LE".to_owned();
    app.tabs[0].source_encoding = Some(editpad_core::TextEncoding::UTF16LE);
    app.tabs[0].save_encoding = None;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(
        app.tabs[0].autosave_inflight,
        "UTF-16 页不再是自动保存的例外，必须排得上"
    );
    assert_eq!(
        crate::autosave::autosave_encoding(&app.tabs[0]),
        editpad_core::TextEncoding::UTF16LE,
        "自动保存必须沿用 UTF-16LE + BOM"
    );

    // ② GBK 页照旧排得上，且按源编码 GBK 落盘
    let mut app2 = loaded_txt_app();
    app2.settings.autosave_enabled = true;
    app2.tabs[0].encoding_label = "GBK".to_owned();
    app2.tabs[0].source_encoding = Some(editpad_core::TextEncoding::Gbk);
    app2.tabs[0].save_encoding = None;
    dispatch(&mut app2, Message::Edit(EditOp::InsertText("x".into())));
    assert!(
        app2.tabs[0].autosave_inflight,
        "GBK 页必须仍然享受自动保存，否则这条修复就变成了功能倒退"
    );
    assert_eq!(
        crate::autosave::autosave_encoding(&app2.tabs[0]),
        editpad_core::TextEncoding::Gbk
    );
}

/// P271（原 P264）：自动保存之后，编码标签必须前进到**实际写出的那个编码**。
///
/// 走完整链路而不手搓结局：调度点的选码规则 → 真实写盘线程落盘 → 回报进
/// `update` → 标签。改前的形状是「落盘用调度时刻的编码、标签原地不动」——
/// 用户在防抖窗内改过编码菜单（那条动作只写 `save_encoding`，不碰标签）之后，
/// 状态栏报着一个文件里根本没有的编码，要等下一次手动保存才纠正。
#[test]
fn autosave_label_follows_the_encoding_actually_written() {
    // ① 本轮落盘 UTF-8：标签必须跟着走（改前停在 GBK —— 这一格是缺陷本身）
    let (mut app, path) = loaded_real_file_app("autosave-label-enc");
    app.settings.autosave_enabled = true;
    app.tabs[0].encoding_label = "GBK".to_owned();
    app.tabs[0].source_encoding = Some(editpad_core::TextEncoding::Gbk);
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Utf8);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("中".into())));
    let text = app.tabs[0].editor.borrow().doc.to_text();
    let msg = drive_reported_autosave(&mut app, &path);
    dispatch(&mut app, msg);
    assert_eq!(
        app.tabs[0].encoding_label,
        editpad_core::SaveEncoding::Utf8.label(),
        "落盘的是 UTF-8，标签就不许停在 GBK"
    );
    let on_disk = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        on_disk.trim_start_matches('\u{feff}'),
        text,
        "磁盘字节必须是 UTF-8 形态"
    );

    // ② 反向对照：本轮真的按 GBK 落盘 ⇒ 标签必须停在 GBK。
    // 缺了这一格，「一律写成 UTF-8」也能通过 ①。
    let (mut app2, path2) = loaded_real_file_app("autosave-label-enc2");
    app2.settings.autosave_enabled = true;
    app2.tabs[0].encoding_label = "GBK".to_owned();
    app2.tabs[0].source_encoding = Some(editpad_core::TextEncoding::Gbk);
    app2.tabs[0].save_encoding = None;
    dispatch(&mut app2, Message::Edit(EditOp::InsertText("中".into())));
    let text2 = app2.tabs[0].editor.borrow().doc.to_text();
    let msg2 = drive_reported_autosave(&mut app2, &path2);
    dispatch(&mut app2, msg2);
    assert_eq!(
        app2.tabs[0].encoding_label,
        editpad_core::SaveEncoding::Gbk.label(),
        "按 GBK 落盘时标签不得被改写"
    );
    let bytes2 = std::fs::read(&path2).unwrap();
    assert_ne!(
        bytes2,
        text2.as_bytes().to_vec(),
        "磁盘不得是 UTF-8 形态（GBK 落盘才是这一格的语义）"
    );

    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&path2);
}

/// 用**调度点同一套**选码规则造任务、交给真实写盘线程跑完，返回它将要回报的消息。
fn drive_reported_autosave(app: &mut Editpad, path: &std::path::Path) -> Message {
    use std::sync::atomic::Ordering;
    let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
    let doc = app.tabs[0].editor.borrow().doc.clone();
    let enc = crate::autosave::autosave_encoding(&app.tabs[0]);
    let gen = app.tabs[0].autosave_gen.clone();
    let my_gen = gen.load(Ordering::Relaxed);
    let task = AutosaveTask {
        encoding: enc,
        expected_stamp: None,
        delay: std::time::Duration::from_millis(20),
        lang: editpad_core::Lang::default(),
    };
    block_on(drive_autosave_once(
        tid,
        path.to_path_buf(),
        doc,
        version,
        gen,
        my_gen,
        task,
    ))
}

#[test]
fn reload_voids_the_autosave_still_in_flight_from_the_discarded_buffer() {
    // P381：〔重新加载〕的语义＝"丢掉我这一份、取磁盘那一份"，而它没作废在途的
    // 自动保存 ⇒ 那次写盘醒来时把**刚被用户丢掉的旧缓冲**写回磁盘＝磁盘上的内容
    // 被一份"已经不存在于任何界面"的文本覆写。兄弟场景（改路径 P146／手动保存
    // 接管／关页）都调了 `invalidate_autosave`，唯独重载这一条漏了。
    // 两格共用同一段"调度→醒来"，只有中不中间发生重载不同 ⇒ 反向那一格
    // 是反空转自证：不重载时同一份在途写盘必须**真的**落盘。
    use std::sync::atomic::Ordering;
    for reload in [false, true] {
        let (mut app, path) = loaded_real_file_app(&format!("reload-voids-autosave-{reload}"));
        app.settings.autosave_enabled = true;
        // 用户在磁盘版本后面敲了两个字：页面置脏，调度时刻＝现在
        // （刚加载完光标在文首，不先移到文末就成了"插在 base 前面"＝夹具自证逮到）
        dispatch(
            &mut app,
            Message::Edit(EditOp::Motion(crate::editor::Motion::DocEnd, false)),
        );
        dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
        let stale = app.tabs[0].editor.borrow().doc.clone();
        assert_eq!(
            stale.to_text(),
            "baseXX",
            "夹具自证：手里那份是被丢弃的旧缓冲"
        );
        let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
        // 与生产调度点同一套取法：带走页 id、代次 Arc 与调度时刻的代次值
        let gen = app.tabs[0].autosave_gen.clone();
        let my_gen = gen.load(Ordering::Relaxed);
        let enc = crate::autosave::autosave_encoding(&app.tabs[0]);

        if reload {
            // 提示条上那颗〔重新加载〕（按发起页 id 落地）
            dispatch(&mut app, Message::ConfirmExternalReload(tid));
        }

        // 那一份在途写盘此刻醒来（真跑写盘线程，与 `drive_reported_autosave` 同款）
        let msg = block_on(drive_autosave_once(
            tid,
            path.clone(),
            stale,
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
        if reload {
            assert_eq!(on_disk, "base", "重载之后，被丢弃的旧缓冲不得写回磁盘");
            assert!(
                matches!(
                    msg,
                    Message::TabAutosaved(_, _, _, AutosaveOutcome::Superseded, _)
                ),
                "回报必须是\"已被作废\"，而不是写完了还说没写"
            );
        } else {
            assert_eq!(
                on_disk, "baseXX",
                "反空转自证：不重载时同一份在途写盘要真的落盘"
            );
        }
        let _ = std::fs::remove_file(&path);
    }
}

/// 关闭「自动保存」必须作废已经在防抖睡眠中的那一轮。旧处理只把开关置 false
/// 并落盘配置，不推进各页 autosave_gen；任务醒来仍照旧写盘并把页清脏，等于
/// 用户刚关掉的设置还在替他把旧快照覆写到磁盘。对照组开启时必须真的写出。
#[test]
fn disabling_autosave_voids_the_still_sleeping_task() {
    use std::sync::atomic::Ordering;
    for disable in [false, true] {
        let tag = format!("disable-voids-autosave-{disable}");
        let (mut app, path) = loaded_real_file_app(&tag);
        // 注入配置路径：SettingsAutosaveToggled 的落盘只进临时目录。
        let config_dir = scratch_dir(&format!("{tag}-config"));
        app.settings_path_override = Some(config_dir.join("config.toml"));
        app.settings.autosave_enabled = true;
        dispatch(
            &mut app,
            Message::Edit(EditOp::Motion(crate::editor::Motion::DocEnd, false)),
        );
        dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
        let stale = app.tabs[0].editor.borrow().doc.clone();
        assert_eq!(stale.to_text(), "baseXX");
        assert!(app.tabs[0].autosave_inflight, "编辑应排上一轮在途自动保存");
        let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
        let gen = app.tabs[0].autosave_gen.clone();
        let my_gen = gen.load(Ordering::Relaxed);
        let enc = crate::autosave::autosave_encoding(&app.tabs[0]);

        if disable {
            dispatch(&mut app, Message::SettingsAutosaveToggled(false));
            assert!(!app.settings.autosave_enabled);
            assert!(app.tabs[0].dirty, "作废写盘不能替用户清掉未保存编辑");
        }
        let gen_advanced = gen.load(Ordering::Relaxed) != my_gen;

        // 睡眠中的那一轮按调度时旧代次醒来（真实线程、真实落盘判断）。
        let msg = block_on(drive_autosave_once(
            tid,
            path.clone(),
            stale,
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
        if disable {
            assert_eq!(on_disk, "base", "关闭自动保存后旧任务不得再把 XX 写盘");
            assert!(gen_advanced, "关闭开关必须推进在途任务代次");
            assert!(
                matches!(
                    msg,
                    Message::TabAutosaved(_, _, _, AutosaveOutcome::Superseded, _)
                ),
                "回报必须是被代次作废，实得 {msg:?}"
            );
            dispatch(&mut app, msg);
            assert!(!app.tabs[0].autosave_inflight, "挂起要随回报解除");
            assert!(app.tabs[0].dirty, "未落盘的编辑必须继续置脏");
        } else {
            assert_eq!(
                on_disk, "baseXX",
                "反空转自证：不关闭时同一份在途任务必须真的写盘"
            );
            assert!(matches!(
                msg,
                Message::TabAutosaved(_, _, _, AutosaveOutcome::Written(_), _)
            ));
        }
        let _ = std::fs::remove_file(&path);
    }
}

/// 自动保存是全局开关，关闭时要作废的是**所有页**已经排下的任务，不只是
/// 此刻活动页那一份。
#[test]
fn disabling_autosave_invalidates_in_flight_tokens_on_background_tabs_too() {
    use std::sync::atomic::Ordering;
    let mut app = app_with_tabs(2);
    let config_dir = scratch_dir("disable-autosave-all-tabs-config");
    app.settings_path_override = Some(config_dir.join("config.toml"));
    let before: Vec<u64> = app
        .tabs
        .iter()
        .map(|t| t.autosave_gen.load(Ordering::Relaxed))
        .collect();
    assert_eq!(app.active_tab, 1, "夹具自证：第一页是后台页");

    dispatch(&mut app, Message::SettingsAutosaveToggled(false));

    for (idx, tab) in app.tabs.iter().enumerate() {
        assert!(
            tab.autosave_gen.load(Ordering::Relaxed) != before[idx],
            "第 {idx} 页的在途自动保存代次也必须作废"
        );
    }
}

/// 反向缺口：在自动保存关闭期间编辑出的脏页，用户重新打开开关并停手后，
/// 旧处理只改字段+保存配置，不排任务；没有下一次编辑就没有任何触发点，
/// 这份已命名未保存的正文永远不会自动落盘。开启时必须替已有脏页起身排盘。
#[test]
fn enabling_autosave_schedules_already_dirty_named_pages() {
    let (mut app, path) = loaded_real_file_app("enable-autosave-already-dirty");
    let config_dir = scratch_dir("enable-autosave-already-dirty-config");
    app.settings_path_override = Some(config_dir.join("config.toml"));
    app.settings.autosave_enabled = false;
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(crate::editor::Motion::DocEnd, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "base");
    assert!(app.tabs[0].dirty, "夹具自证：关闭期间编辑留下脏页");
    assert!(
        !app.tabs[0].autosave_inflight,
        "夹具自证：关闭时不排任何自动保存任务"
    );

    dispatch(&mut app, Message::SettingsAutosaveToggled(true));

    assert!(app.settings.autosave_enabled);
    assert!(
        app.tabs[0].autosave_inflight,
        "重新开启后必须替已经脏的命名页排上防抖任务"
    );
    let msg = drive_reported_autosave(&mut app, &path);
    assert!(matches!(
        msg,
        Message::TabAutosaved(_, _, _, AutosaveOutcome::Written(_), _)
    ));
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "baseXX",
        "开启后停手，已有编辑应在本轮防抖结束真正落盘"
    );
    dispatch(&mut app, msg);
    assert!(!app.tab().dirty);
    assert!(!app.tabs[0].autosave_inflight);
    let _ = std::fs::remove_file(&path);
}

/// 改自动保存延时不只该影响“下一次编辑新排的任务”：已经在防抖睡眠中的
/// 旧任务仍带着旧 delay 的睡眠时长。必须作废旧代次并按新延时重排，否则把
/// 60 秒缩到 1 秒后，停手仍要等原来那 60 秒才落盘。
#[test]
fn changing_autosave_delay_voids_and_replaces_the_pending_timer() {
    use std::sync::atomic::Ordering;
    let (mut app, path) = loaded_real_file_app("autosave-delay-reschedule");
    let config_dir = scratch_dir("autosave-delay-reschedule-config");
    app.settings_path_override = Some(config_dir.join("config.toml"));
    app.settings.autosave_enabled = true;
    app.settings.autosave_delay_secs = 60;
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(crate::editor::Motion::DocEnd, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
    assert!(app.tabs[0].autosave_inflight);
    let old_gen = app.tabs[0].autosave_gen.load(Ordering::Relaxed);
    let stale = app.tabs[0].editor.borrow().doc.clone();
    let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
    let enc = crate::autosave::autosave_encoding(&app.tabs[0]);
    let gen_arc = app.tabs[0].autosave_gen.clone();

    dispatch(&mut app, Message::SettingsAutosaveDelayDelta(-59));

    assert_eq!(app.settings.autosave_delay_secs, 1);
    assert_ne!(
        app.tabs[0].autosave_gen.load(Ordering::Relaxed),
        old_gen,
        "修改延时必须作废带旧睡眠时长的在途任务并重排"
    );
    assert!(app.tabs[0].autosave_inflight, "新延时的任务应继续占住槽位");
    let new_gen = app.tabs[0].autosave_gen.load(Ordering::Relaxed);
    assert_eq!(
        app.tabs[0].autosave_inflight_gen,
        Some(new_gen),
        "槽位应归新代次任务持有"
    );

    // 旧任务按旧 delay 与新 gen 不符醒来：不写盘，回报 Superseded 并带旧 my_gen。
    let old_msg = block_on(drive_autosave_once(
        tid,
        path.clone(),
        stale,
        version,
        gen_arc.clone(),
        old_gen,
        AutosaveTask {
            encoding: enc,
            expected_stamp: None,
            delay: std::time::Duration::from_millis(20),
            lang: editpad_core::Lang::default(),
        },
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "base");
    assert!(
        matches!(
            old_msg,
            Message::TabAutosaved(_, _, _, AutosaveOutcome::Superseded, my_gen)
                if my_gen == old_gen
        ),
        "旧任务必须被代次作废并带自己的 my_gen 回报"
    );
    // 旧回报迟到：不得把新任务刚占住的槽位清掉，也不得改脏态。
    dispatch(&mut app, old_msg);
    assert!(app.tabs[0].autosave_inflight, "旧回报不得清掉新任务槽位");
    assert_eq!(app.tabs[0].autosave_inflight_gen, Some(new_gen));
    assert!(app.tab().dirty, "尚未写盘，脏页必须保持脏");

    // 另一种可能的迟到回报：旧任务已越过代次检查、写盘失败后才回来。
    // 它同样带着旧 my_gen，不得把新任务的槽位清掉并把旧失败写进当前状态。
    let status_before = app.status.clone();
    let status_error_before = app.status_is_error;
    dispatch_tab_autosaved_with_gen(
        &mut app,
        tid,
        version,
        path.clone(),
        AutosaveOutcome::Failed("stale old failure".into()),
        old_gen,
    );
    assert_eq!(app.status, status_before, "旧任务失败不得污染新任务状态");
    assert_eq!(app.status_is_error, status_error_before);
    assert!(app.tabs[0].autosave_inflight);
    assert_eq!(app.tabs[0].autosave_inflight_gen, Some(new_gen));
    assert!(app.tab().dirty);

    // 新代次任务按新 delay 醒来：真实写出 baseXX 并正常结算。
    let fresh_doc = app.tabs[0].editor.borrow().doc.clone();
    let new_msg = block_on(drive_autosave_once(
        tid,
        path.clone(),
        fresh_doc,
        version,
        gen_arc,
        new_gen,
        AutosaveTask {
            encoding: enc,
            expected_stamp: None,
            delay: std::time::Duration::from_millis(20),
            lang: editpad_core::Lang::default(),
        },
    ));
    assert!(
        matches!(
            new_msg,
            Message::TabAutosaved(_, _, _, AutosaveOutcome::Written(_), my_gen)
                if my_gen == new_gen
        ),
        "新任务必须按新代次正常写盘"
    );
    dispatch(&mut app, new_msg);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "baseXX");
    assert!(!app.tab().dirty);
    assert!(!app.tabs[0].autosave_inflight);
    assert_eq!(app.tabs[0].autosave_inflight_gen, None);
    let _ = std::fs::remove_file(&path);
}

/// 关闭自动保存时只作废旧代次、保留 inflight 槽位等旧任务醒来解除；若用户立刻
/// 重新开启，旧任务还带着原来那段长睡眠。旧开启分支只看 inflight=true 就不再
/// 排新任务，结果关掉再马上打开仍要等旧防抖睡满。开启时应先释放 owner 已落后
/// 于当前代次的陈旧槽位（旧任务已注定 Superseded），立即按当前延时排新任务；
/// 同代次的真实在途任务仍保留。
#[test]
fn re_enabling_autosave_replaces_a_superseded_sleeping_task_immediately() {
    use std::sync::atomic::Ordering;
    let (mut app, path) = loaded_real_file_app("reenable-replaces-stale-sleep");
    let config_dir = scratch_dir("reenable-replaces-stale-sleep-config");
    app.settings_path_override = Some(config_dir.join("config.toml"));
    app.settings.autosave_enabled = true;
    app.settings.autosave_delay_secs = 60;
    dispatch(
        &mut app,
        Message::Edit(EditOp::Motion(crate::editor::Motion::DocEnd, false)),
    );
    dispatch(&mut app, Message::Edit(EditOp::InsertText("XX".into())));
    let old_gen = app.tabs[0].autosave_gen.load(Ordering::Relaxed);
    assert_eq!(app.tabs[0].autosave_inflight_gen, Some(old_gen));
    let stale = app.tabs[0].editor.borrow().doc.clone();
    let (tid, version) = (app.tabs[0].id, app.tabs[0].version);
    let enc = crate::autosave::autosave_encoding(&app.tabs[0]);
    let gen_arc = app.tabs[0].autosave_gen.clone();

    dispatch(&mut app, Message::SettingsAutosaveToggled(false));
    assert!(app.tabs[0].autosave_inflight, "关闭先等旧任务回报解除");
    assert_ne!(app.tabs[0].autosave_gen.load(Ordering::Relaxed), old_gen);
    dispatch(&mut app, Message::SettingsAutosaveToggled(true));

    let new_gen = app.tabs[0].autosave_gen.load(Ordering::Relaxed);
    assert!(app.settings.autosave_enabled);
    assert_ne!(new_gen, old_gen);
    assert_eq!(
        app.tabs[0].autosave_inflight_gen,
        Some(new_gen),
        "重开后陈旧槽位必须立即交给新任务，而不是等旧睡眠结束"
    );
    assert!(app.tabs[0].autosave_inflight);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "base");

    // 旧任务按旧代次与新延迟参数无关地睡醒：被作废、不写盘。
    let old_msg = block_on(drive_autosave_once(
        tid,
        path.clone(),
        stale,
        version,
        gen_arc.clone(),
        old_gen,
        AutosaveTask {
            encoding: enc,
            expected_stamp: None,
            delay: std::time::Duration::from_millis(20),
            lang: editpad_core::Lang::default(),
        },
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "base");
    assert!(matches!(
        old_msg,
        Message::TabAutosaved(_, _, _, AutosaveOutcome::Superseded, my_gen) if my_gen == old_gen
    ));
    dispatch(&mut app, old_msg);
    assert!(app.tabs[0].autosave_inflight, "旧回报不得清新任务槽位");
    assert_eq!(app.tabs[0].autosave_inflight_gen, Some(new_gen));
    assert!(app.tab().dirty);

    // 新任务按新代次真正写盘并结算。
    let fresh_doc = app.tabs[0].editor.borrow().doc.clone();
    let new_msg = block_on(drive_autosave_once(
        tid,
        path.clone(),
        fresh_doc,
        version,
        gen_arc,
        new_gen,
        AutosaveTask {
            encoding: enc,
            expected_stamp: None,
            delay: std::time::Duration::from_millis(20),
            lang: editpad_core::Lang::default(),
        },
    ));
    assert!(matches!(
        new_msg,
        Message::TabAutosaved(_, _, _, AutosaveOutcome::Written(_), my_gen) if my_gen == new_gen
    ));
    dispatch(&mut app, new_msg);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "baseXX");
    assert!(!app.tab().dirty);
    assert!(!app.tabs[0].autosave_inflight);
    assert_eq!(app.tabs[0].autosave_inflight_gen, None);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn autosave_failure_traces_status_keeps_dirty_and_allows_requeue() {
    let mut app = loaded_txt_app();
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tabs[0].autosave_inflight);

    let version = app.tab().version;
    let tid = app.tabs[0].id;
    dispatch_tab_autosaved(
        &mut app,
        tid,
        version,
        PathBuf::from("C:/doc/note.txt"),
        AutosaveOutcome::Failed("disk full".into()),
    );

    assert!(!app.tabs[0].autosave_inflight, "失败也要解除挂起");
    assert!(app.tab().dirty, "失败必须保持置脏");
    assert!(
        app.status.contains("自动保存失败") && app.status.contains("disk full"),
        "失败必须留痕不能无声吞掉，实际 {:?}",
        app.status
    );

    // 失败解除挂起后，下一次编辑仍可重新排队
    dispatch(&mut app, Message::Edit(EditOp::InsertText("z".into())));
    assert!(app.tabs[0].autosave_inflight, "新编辑应重新排队");
}

/// 手动保存写盘期间又敲了一个字：保存回报按版本守卫保持置脏，但**没有**
/// 任何东西重排自动保存 ⇒ 用户停手后那一笔永远停在内存里（崩溃即丢）。
/// 自动保存的触发点不能只剩「再敲一次键」。
#[test]
fn a_manual_save_that_raced_an_edit_requeues_autosave() {
    let mut app = loaded_txt_app();
    app.settings.autosave_enabled = true;
    let stale = app.tab().version;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tid = app.tabs[0].id;
    // 夹具形状：只留一份「手动保存在途」，编辑时排的那轮自动保存不在场
    app.tabs[0].autosave_inflight = false;
    assert_ne!(app.tab().version, stale, "夹具自证：保存的是更早的版本");

    dispatch(
        &mut app,
        Message::Saved(tid, stale, Ok(editpad_core::EncodeNotice::default())),
    );

    assert!(app.tab().dirty, "保存期间的新编辑必须保持置脏");
    assert!(
        app.tabs[0].autosave_inflight,
        "置脏页必须重排一轮自动保存，否则停手后再无触发点"
    );
}

/// 同一扇门的兄弟臂：「保存并关闭」写盘期间又敲字 ⇒ 页被留下且置脏，
/// 旧实现同样不重排自动保存。两臂各有一个独立红点，别让一条修法只盖住一半。
#[test]
fn a_save_and_close_that_raced_an_edit_requeues_autosave() {
    let mut app = loaded_txt_app();
    app.settings.autosave_enabled = true;
    let stale = app.tab().version;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tid = app.tabs[0].id;
    app.tabs[0].autosave_inflight = false;
    assert_ne!(app.tab().version, stale, "夹具自证：保存的是更早的版本");

    dispatch(&mut app, Message::TabSaved(tid, stale, Ok(())));

    assert!(app.tab().dirty, "写盘期间的新编辑必须保持置脏");
    assert!(
        app.tabs[0].autosave_inflight,
        "置脏页必须重排自动保存，否则关页被拒后这一笔再无落盘机会"
    );
}

#[test]
fn autosave_skipped_for_untitled_or_disabled() {
    // 未命名文档（path == None）：绝不自动落盘
    let mut untitled = Editpad::default();
    dispatch(&mut untitled, Message::Edit(EditOp::InsertText("x".into())));
    assert!(untitled.tab().dirty);
    assert!(
        !untitled.tabs[0].autosave_inflight,
        "未命名文档不参与自动保存"
    );

    // 开关关闭（P63 起即默认状态）：已命名页同样不排队
    let mut app = loaded_txt_app();
    assert!(!app.settings.autosave_enabled, "P63：默认关闭");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tab().dirty);
    assert!(!app.tabs[0].autosave_inflight, "开关关闭时不排队");

    // busy（手动 IO 进行中）时也跳过——显式开启后守卫仍生效
    let mut busy_app = loaded_txt_app();
    busy_app.settings.autosave_enabled = true;
    busy_app.busy = true;
    dispatch(&mut busy_app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(
        !busy_app.tabs[0].autosave_inflight,
        "busy 时不得排队自动保存"
    );
}

// ---------- P63 保存策略对标主流编辑器 ----------

#[test]
fn p63_default_settings_never_autowrite_existing_files() {
    // 用户点名（对标主流编辑器）：默认设置下编辑已有文件只置脏，
    // 绝不悄悄排队写盘；● 标记与关窗确认照旧兜底
    let (mut app, path) = loaded_real_file_app("p63-default-off");

    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tab().dirty);
    assert!(
        !app.tabs[0].autosave_inflight,
        "默认关闭时编辑不得触发写盘任务"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "base",
        "默认设置下磁盘必须原封不动"
    );
}

#[test]
fn p63_autosave_skip_on_external_change_queues_prompt_and_keeps_dirty() {
    // 防抖睡眠期间文件被外部改动 → 写前校验拒写：保持置脏、送入
    // P52 提示条队列、留痕状态栏，未裁决前不重记戳
    let (mut app, path) = loaded_real_file_app("p63-skip-ext");
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tabs[0].autosave_inflight);
    let old_stamp = app.tabs[0].file_stamp;
    let version = app.tab().version;
    let tid = app.tabs[0].id;

    fs::write(&path, "external edit made this longer").unwrap();

    dispatch_tab_autosaved(
        &mut app,
        tid,
        version,
        path.clone(),
        AutosaveOutcome::SkippedExternalChange,
    );
    assert!(app.tab().dirty, "拒写必须保持置脏");
    assert!(!app.tabs[0].autosave_inflight, "挂起照常解除，可重新排队");
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0]),
        "拒写应把页送进 P52 提示条队列"
    );
    assert!(app.status.contains("外部修改"), "实际 {:?}", app.status);
    assert_eq!(
        app.tabs[0].file_stamp, old_stamp,
        "用户裁决前不得按磁盘现状重记戳"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "external edit made this longer",
        "拒写后磁盘内容必须还是外部版本"
    );
}

#[test]
fn p63_written_outcome_clears_dirty_and_mismatched_path_report_is_dropped() {
    // 正常路径：路径匹配 + 版本一致 → 清脏（新载荷下的既有语义）
    let (mut app, path) = loaded_real_file_app("p63-written");
    app.settings.autosave_enabled = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let v = app.tab().version;
    let tid = app.tabs[0].id;

    // 先来一条路径不符的回报（另存为/改名竞态）——账目整条丢弃，
    // 不得清脏；但 inflight 必须解除（P146：曾提前 return 漏清，
    // 该页本会话永久失去自动保存）；随后正确路径的同版本回报照常生效
    dispatch_tab_autosaved(
        &mut app,
        tid,
        v,
        PathBuf::from("C:/other/renamed.txt"),
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );
    assert!(
        app.tab().dirty && !app.tabs[0].autosave_inflight,
        "路径不符的回报丢弃账目但必须解除挂起"
    );

    dispatch_tab_autosaved(
        &mut app,
        tid,
        v,
        path,
        AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );
    assert!(!app.tab().dirty && !app.tabs[0].autosave_inflight);
}

#[test]
fn p63_manual_save_blocked_on_external_change_until_acknowledged() {
    // 应用聚焦期间文件被外部改（无焦点事件 → P50 巡检不触发），
    // Ctrl+S 必须拦截而不是无声覆盖；〔忽略〕重记戳后再存 = 有意覆盖
    let (mut app, path) = loaded_real_file_app("p63-manual-guard");
    std::fs::write(&path, "externally replaced").unwrap();

    dispatch(&mut app, Message::SaveRequested);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "externally replaced",
        "拦截期间原文件绝不能被覆盖"
    );
    assert!(!app.busy, "拦截不是进入保存流程");
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0]),
        "应弹 P52 提示条交裁决"
    );
    assert!(app.status.contains("外部修改"), "实际 {:?}", app.status);

    // 〔忽略〕= 按磁盘现状重记戳并收条；随后 Ctrl+S 守卫放行进入保存管线
    let id0 = app.tabs[0].id;
    dispatch(&mut app, Message::IgnoreExternalChange(id0));
    assert!(app.external_change.is_none());
    dispatch(&mut app, Message::SaveRequested);
    assert!(app.busy, "有意覆盖的第二步应正常走保存");
}

/// P445：磁盘上带只读属性的文件必须**按只读打开**并当场出声。改前打开时不读
/// 这个属性，只读文件一路可编辑，直到保存失败才出声——期间的改动全落空。
/// 落进的是现成那条只读闸（Ctrl+R 的 `read_only`），故拒收文案、跨标签替换
/// 跳过、拖放拒绝都是既有行为，本用例只钉「属性接进闸」这一格。
#[test]
fn opening_a_disk_read_only_file_locks_the_page_and_says_why() {
    /// 上一次运行若在置只读之后断言失败，残留的只读位会让这次 `fs::write` 直接
    /// 报错（Windows 上只读文件不可截写），于是下一次的红指错方向。
    /// Unix 侧 `set_readonly(false)` 会连属主写位一起放开成 world-writable——
    /// 本夹具只清残留、不设长期权限，且这条链只在 Windows 上被验收，故显式放行。
    #[allow(clippy::permissions_set_readonly_false)]
    fn clear_leftover(path: &Path) {
        if let Ok(meta) = fs::metadata(path) {
            let mut perm = meta.permissions();
            perm.set_readonly(false);
            let _ = fs::set_permissions(path, perm);
        }
    }

    let dir = scratch_dir("p445-readonly");
    let path = dir.join("locked.txt");
    clear_leftover(&path);
    fs::write(&path, "只读内容").unwrap();
    // 记下原始权限，收尾整体还原它（比事后清位更贴近原状）
    let original = fs::metadata(&path).unwrap().permissions();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly).unwrap();
    assert!(
        fs::metadata(&path).unwrap().permissions().readonly(),
        "夹具自证：磁盘侧真的置成了只读"
    );

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("只读内容"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    assert!(
        app.cur_handle.borrow().read_only,
        "磁盘只读必须接进这一页的只读闸"
    );
    assert!(
        app.status.contains("只读"),
        "打开时就出声，实际 {:?}",
        app.status
    );

    // 编辑被现成那条闸拒收：一个字都不落进文档
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "只读内容",
        "只读页不得被编辑"
    );
    assert!(!app.tab().dirty, "被拒收的编辑不得置脏");

    // Ctrl+R 是用户的明确表态 ⇒ 解锁照旧可编辑（保存会由 OS 拒，那是既有链）
    dispatch(&mut app, Message::ToggleReadOnly);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "x只读内容",
        "手动解锁后照旧可编辑"
    );

    // 收尾还原原始权限再删文件：Windows 删不掉只读文件，残留还会骗过下一次运行
    // 的夹具隔离（P290 那一族的 PID 回收坑）
    fs::set_permissions(&path, original).unwrap();
    fs::remove_file(&path).ok();
}

/// 反面一格：可写文件打开后**不该**被锁。缺了它，「无条件置真」的写法
/// 也能把上面那条用例喂绿。
#[test]
fn opening_a_writable_file_leaves_the_page_editable() {
    let (app, _path) = loaded_real_file_app("p445-writable");
    assert!(
        !app.cur_handle.borrow().read_only,
        "可写文件不该进只读闸：实际 {:?}",
        app.status
    );
}

#[test]
fn p340_save_as_report_lands_on_the_originating_tab() {
    // 缺陷形状：A 页起「另存为」对话框（busy=true）→ 期间 Ctrl+Tab 切到 B
    // （切页臂不看 busy）→ 选名字 ⇒ 旧实现用 `self.tab_mut()`＝**回报时刻的
    // 活动页**：B 被改名、被重写编码偏好与比对戳，落盘落的还是 B 的内容。
    let target = scratch_dir("p340-saveas-origin").join("a-was-here.txt");
    let mut app = app_with_tabs(2); // 页 0 置脏（"d0"），页 1 干净
    let origin = app.tabs[0].id;
    assert_ne!(origin, app.tabs[1].id, "夹具前提：两页 id 不同");
    let other_path_before = app.tabs[1].path.clone();
    let other_dirty_before = app.tabs[1].dirty;
    let other_text_before = app.tabs[1].editor.borrow().doc.to_text();

    app.set_active_tab(1);
    assert_eq!(app.active_tab, 1, "夹具前提：回报时活动页已不是发起页");
    dispatch(
        &mut app,
        Message::SaveTargetChosen(origin, Some(target.clone())),
    );

    // P349：归属改到落盘成功那一步才提交 ⇒ 在途期间这一页还不该认领目标
    // （旧实现在这里就已经把 path 写上了，失败后留下一个不存在的文件名）
    assert!(app.tabs[0].path.is_none(), "在途期间不得预先认领目标");
    assert_eq!(
        app.tabs[1].path, other_path_before,
        "别页路径不许被这次回报改写"
    );
    assert_eq!(
        app.tabs[1].dirty, other_dirty_before,
        "别页的脏账目不许被动"
    );
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        other_text_before,
        "别页正文不许被动"
    );
    assert!(app.busy, "夹具前提：另存为之后确实起了一次写盘");
    // 落盘回报按发起页 id 归账：清的是 A 的脏，B 的账目一个字都不许动
    let (tid, v) = (app.tabs[0].id, app.tabs[0].version);
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(!app.tabs[0].dirty, "发起页保存成功应清脏");
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(target.as_path()),
        "落盘成功才把归属落在**发起页**上（本轮判据的落点）"
    );
    assert_eq!(
        app.tabs[1].dirty, other_dirty_before,
        "别页账目不许被这次回报改写"
    );
    std::fs::remove_dir_all(target.parent().unwrap()).ok();
}

#[test]
fn p340_save_as_report_for_a_closed_tab_touches_nothing() {
    // 同一条回报的另一头：发起页在对话框开着时被关掉了。旧实现没有"页还在不在"
    // 这一问，会把幸存页当成发起页改名。
    let target = scratch_dir("p340-saveas-gone").join("ghost.txt");
    let mut app = app_with_tabs(2);
    let origin = app.tabs[0].id;
    dispatch(&mut app, Message::ConfirmCloseTabDiscard(0));
    assert_eq!(app.tabs.len(), 1, "夹具前提：发起页已关");
    assert_ne!(app.tabs[0].id, origin, "夹具前提：幸存页不是发起页");
    let survivor_path = app.tabs[0].path.clone();

    app.busy = true; // 生产里对话框在途必然占着 busy
    dispatch(
        &mut app,
        Message::SaveTargetChosen(origin, Some(target.clone())),
    );

    assert!(!app.busy, "无人认领的回报也必须收口 busy");
    assert_eq!(app.tabs[0].path, survivor_path, "不许把幸存页当发起页改名");
    assert!(!target.exists(), "更不该往那个路径写东西");
    std::fs::remove_dir_all(target.parent().unwrap()).ok();
}

#[test]
fn p63_save_as_target_is_restamped_not_blocked() {
    // 另存为：对话框里显式选中的目标（可能已存在且内容不同）不该被
    // 自家外部修改守卫拦下——选定目标即按其磁盘现状记戳
    let target = scratch_dir("p63-saveas").join("existing-target.txt");
    std::fs::write(&target, "old content on disk").unwrap();

    let mut app = Editpad::default(); // 未命名页，file_stamp = None
    dispatch(&mut app, Message::Edit(EditOp::InsertText("draft".into())));
    let origin = app.tab().id;
    dispatch(
        &mut app,
        Message::SaveTargetChosen(origin, Some(target.clone())),
    );

    assert!(app.busy, "另存为应直接进入保存管线而不被拦");
    // P349：归属改到**落盘成功**那一步才提交（失败就不该认领），所以这两条
    // 断言挪到回报之后——判据本身不变：目标不被 P63 拦下、记的是目标的戳
    let v = app.tab().version;
    dispatch(
        &mut app,
        Message::Saved(origin, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert_eq!(app.tabs[0].path, Some(target.clone()));
    assert_eq!(
        app.tabs[0].file_stamp,
        file_stamp(&target),
        "选定目标即按其磁盘现状重记戳"
    );
}

/// 池 ⑤：另存为的归属（路径／链接基准目录／未命名序号／该页的编码偏好）曾
/// 全部在**落盘之前**生效 ⇒ 写盘失败后这一页认领着一个磁盘上不存在的文件，
/// 用户为该页显式选过的编码偏好也一起没了（而状态栏那句「保存失败」看着像
/// 「什么都没发生」）。
#[test]
fn failed_save_as_leaves_the_page_ownership_untouched() {
    let dir = scratch_dir("p349-saveas-fail");
    // 父目录不存在 ⇒ 这次写盘必然失败（无需模拟权限或磁盘满）
    let bad = dir.join("没这个目录").join("draft.txt");
    let mut app = Editpad::default();
    app.tabs[0].untitled_num = Some(7);
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Gbk);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("稿".into())));
    let tid = app.tabs[0].id;
    let v = app.tab().version;

    dispatch(&mut app, Message::SaveTargetChosen(tid, Some(bad.clone())));
    assert!(app.busy, "夹具前提：确实起了一次写盘");
    assert!(app.tabs[0].path.is_none(), "在途期间不许先认领目标");
    assert_eq!(app.tabs[0].untitled_num, Some(7), "在途期间序号仍在");

    dispatch(&mut app, Message::Saved(tid, v, Err("拒绝访问".to_owned())));

    assert!(!app.busy, "失败照常收口 busy");
    assert!(app.status.contains("保存失败"), "实际 {:?}", app.status);
    assert!(
        app.tabs[0].path.is_none(),
        "失败之后仍不许认领那个不存在的文件"
    );
    assert_eq!(app.tabs[0].untitled_num, Some(7), "未命名序号不得被抹");
    assert_eq!(
        app.tabs[0].save_encoding,
        Some(editpad_core::SaveEncoding::Gbk),
        "该页显式选过的编码偏好不得被抹"
    );
    assert!(!bad.exists(), "夹具自证：目标位置什么都没写出来");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 上一轮 ④/⑩ 记过的那类「残值」形状：登记了却没消费干净的意图，会被之后
/// 一次**无关**的落盘回报认领。失败的那次另存为必须当场作废，否则下一次
/// Ctrl+S 成功时会把这一页改名成一个从没写过的路径。
#[test]
fn a_failed_save_as_cannot_hijack_the_next_plain_save() {
    let (mut app, path) = loaded_real_file_app("p349-stale-saveas");
    let dir = scratch_dir("p349-stale-target");
    let bad = dir.join("没这个目录").join("hijack.txt");
    let tid = app.tabs[0].id;

    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let v1 = app.tab().version;
    dispatch(&mut app, Message::SaveTargetChosen(tid, Some(bad.clone())));
    assert!(app.busy, "夹具前提：另存为已起一次写盘");
    dispatch(
        &mut app,
        Message::Saved(tid, v1, Err("拒绝访问".to_owned())),
    );

    // 之后一次普通 Ctrl+S（走原路径）成功：归属必须是**原路径**
    dispatch(&mut app, Message::SaveRequested);
    assert!(app.busy, "夹具前提：Ctrl+S 应起一次写盘");
    let v2 = app.tab().version;
    dispatch(
        &mut app,
        Message::Saved(tid, v2, Ok(editpad_core::EncodeNotice::default())),
    );
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(path.as_path()),
        "失败的那次另存为不得留下残值"
    );
    assert_eq!(app.tabs[0].untitled_num, None, "命名页本就没有序号");
    assert!(!bad.exists(), "更不该往那个路径写东西");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- P67 编码与行尾控制 ----------

#[test]
fn p67_status_menus_toggle_mutually_and_esc_closes() {
    let mut app = loaded_txt_app();

    dispatch(&mut app, Message::ToggleEncodingMenu);
    eprintln!(
        "[P67] after enc-toggle: enc={} eol={}",
        app.encoding_menu, app.eol_menu
    );
    assert!(app.encoding_menu && !app.eol_menu);

    // 互斥：开行尾关编码
    dispatch(&mut app, Message::ToggleEolMenu);
    assert!(!app.encoding_menu && app.eol_menu);

    // busy 时不得「打开」菜单（已开的菜单由各项自身守卫兜底）
    dispatch(&mut app, Message::ToggleEolMenu); // 再 toggle 一次 = 收起
    assert!(!app.encoding_menu && !app.eol_menu, "两菜单此时应全关");
    app.busy = true;
    dispatch(&mut app, Message::ToggleEncodingMenu);
    assert!(!app.encoding_menu, "busy 时不得开菜单");
    app.busy = false;

    // Esc（BarsDismissed）一并收起
    dispatch(&mut app, Message::ToggleEncodingMenu);
    assert!(app.encoding_menu);
    dispatch(&mut app, Message::BarsDismissed);
    assert!(!app.encoding_menu && !app.eol_menu);
}

#[test]
fn eol_convert_items_are_disabled_for_locked_pages_and_matching_eol() {
    // 只读页上「转换行尾」由 `update/file.rs` 的闸拒收（见
    // `whole_document_write_entries_refuse_read_only_pages`）；这一格盯的是**面上的
    // 诚实**：拒收的动作不该看着能点。判据取 [`Editpad::eol_item_disabled`]
    // 的三态表格——`ViewTree::click` 打不到叠层里的按钮（同
    // `tests/bookmarks_panel.rs` 申报的那条设施边界），所以逐条点击的接线留手测。
    use editpad_core::LineEnding as LE;
    let mut app = loaded_txt_app();
    assert_eq!(
        app.cur_handle.borrow().doc.line_ending(),
        LE::Lf,
        "夹具前提：`base` 这种无换行文档落到 LF 档"
    );

    // (页锁了吗, busy 吗, 目标行尾, 该不该灰)
    let cells = [
        // 正对照：可写页上「转换为 CRLF」必须**能点**——否则下面三格会在
        // 「恒灰」的实现下也全绿（灰掉一切同样"没有能点的项"）
        (false, false, LE::CrLf, false),
        // 「已是主导档」不再被面侧当成"无处可转"（第 383 轮改判）：这个夹具是
        // **无换行**文档，主导档落 LF，但"有没有可转的东西"要拿正文比对才知道——
        // 面侧一旦按主导档预测，混合行尾那格就被永久灰掉了。点了无处可转时
        // 汇点如实报「已是 LF」，见 `p67_convert_eol_rewrites_document_undoably`
        // 与 `mixed_line_endings_can_be_normalized_to_their_own_dominant_style`。
        (false, false, LE::Lf, false),
        // 只读页：动作会被闸拒收 ⇒ 面上也不许看着能点（本轮补的那一半）
        (true, false, LE::CrLf, true),
        // busy：这一族动作在忙碌期间一律灰（与正文右键菜单同一把尺子）
        (false, true, LE::CrLf, true),
        // 只读 + busy 同时成立
        (true, true, LE::CrLf, true),
    ];
    for (locked, busy, target, disabled) in cells {
        app.cur_handle.borrow_mut().read_only = locked;
        app.busy = busy;
        assert_eq!(
            app.eol_item_disabled(target),
            disabled,
            "read_only={locked} busy={busy} target={target:?} 的置灰判据错位"
        );
    }
}

/// 混合行尾的文件必须能归一到**它自己的主导档**。改前「已是目标」那道早退问的是
/// 检测出来的主导那一档（与弹层置灰同一把尺），于是 CRLF 为主、中间夹一行 LF 的
/// 文档里那几个散行 LF 谁也清不掉——〔转换为 CRLF〕那颗按钮被同一把尺判成灰的，
/// 就算按得动也只回报一句「已是 CRLF」。判「这一刀会不会真的改动正文」从此只认正文。
#[test]
fn mixed_line_endings_can_be_normalized_to_their_own_dominant_style() {
    use editpad_core::LineEnding as LE;
    let mut app = loaded_txt_app();
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("a\r\nb\nc\r\n"));
    }
    let v0 = app.tab().version;
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(ed.doc.line_ending(), LE::CrLf, "夹具自证：主导档是 CRLF");
        assert_eq!(
            ed.doc.to_text(),
            "a\r\nb\nc\r\n",
            "夹具自证：中间那行是孤立 LF（＝这一刀有活可干）"
        );
    }
    assert!(
        !app.eol_item_disabled(LE::CrLf),
        "混合行尾的页上〔转换为 CRLF〕不许灰（改前按主导档被永久灰掉）"
    );

    dispatch(&mut app, Message::ConvertEol(LE::CrLf));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a\r\nb\r\nc\r\n",
        "那一刀要把夹着的 LF 一起归到主导档"
    );
    assert!(app.tab().dirty, "改动正文就是真实编辑");
    assert_eq!(app.tab().version, v0 + 1, "版本推进＝自动保存的触发依据");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a\r\nb\nc\r\n",
        "归一必须可撤销（与全部替换同款）"
    );
}

/// 同一把尺的**另一半**：没有真实变化就不许留后果。无换行的文档选 CRLF 时改前
/// 会整篇改写＋置脏＋推版本，并回报「已转换为 CRLF」——而 `from_str` 对无换行
/// 文本恒检回 LF ⇒ 徽章没动、正文一字未改，只留下一句假话，还顺手排一次自动保存
/// 覆写磁盘。现在如实回报当前那一档（口径同 `convert_case` 的 `out == src`）。
#[test]
fn eol_convert_with_nothing_to_change_leaves_no_trace_and_says_so() {
    use editpad_core::LineEnding as LE;
    let mut app = loaded_txt_app();
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("单行没有换行"));
    }
    let v0 = app.tab().version;
    let dirty0 = app.tab().dirty;

    dispatch(&mut app, Message::ConvertEol(LE::CrLf));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "单行没有换行",
        "无处可转时正文一字不动"
    );
    assert_eq!(app.tab().version, v0, "不推版本＝不排自动保存");
    assert_eq!(app.tab().dirty, dirty0, "不新增置脏");
    assert!(
        app.status.contains("已是") && app.status.contains("LF"),
        "该如实报当前那一档（LF）而不是所选目标，实得 {:?}",
        app.status
    );

    // 正对照：真有活可干那一档照常改写并推版本（挡住「一律早退」这种过窄修法）
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("a\nb\n"));
    }
    dispatch(&mut app, Message::ConvertEol(LE::CrLf));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "a\r\nb\r\n");
    assert!(app.tab().version > v0, "正对照：这一发改了正文就该推版本");
}

#[test]
fn p67_save_with_encoding_sets_pref_and_enters_save_pipeline() {
    let (mut app, _path) = loaded_real_file_app("p67-enc-pref");

    dispatch(
        &mut app,
        Message::SaveWithEncoding(editpad_core::SaveEncoding::Gbk),
    );
    assert_eq!(
        app.tabs[0].save_encoding,
        Some(editpad_core::SaveEncoding::Gbk),
        "偏好必须记住（此后每次保存沿用）"
    );
    assert!(app.busy, "选择编码后应立即走保存管线");
}

#[test]
fn p67_save_with_encoding_rejected_for_untitled() {
    let mut app = Editpad::default(); // 未命名页
    dispatch(
        &mut app,
        Message::SaveWithEncoding(editpad_core::SaveEncoding::Gbk),
    );
    assert!(app.tabs[0].save_encoding.is_none(), "无路径不得记偏好");
    assert!(!app.busy);
    assert!(app.status.contains("另存为"), "应提示先另存为");
}

/// 被只读锁拒收的「带编码保存」不得留下任何后果：旧实现先把 tab.save_encoding
/// 改成所选编码，再让 save()->save_page 撞只读闸返回。磁盘一字未动、状态说
/// 只读锁定，但偏好已经悄悄留下；解锁后下一次 Ctrl+S/自动保存会按那次被拒的
/// 选择悄然换编码落盘。只读闸必须排在记偏好之前，解锁后明确再次选择才生效。
#[test]
fn rejected_save_with_encoding_on_read_only_leaves_no_preference_behind() {
    let (mut app, path) = loaded_real_file_app("save-with-encoding-read-only");
    let locked = app.t(editpad_core::Key::StDocReadOnlyLocked).to_owned();
    let before = app.tabs[0].save_encoding;
    assert_eq!(before, None, "夹具自证：刚从磁盘打开未显式选过编码");
    app.cur_handle.borrow_mut().read_only = true;

    dispatch(
        &mut app,
        Message::SaveWithEncoding(editpad_core::SaveEncoding::Gbk),
    );

    assert_eq!(
        app.tabs[0].save_encoding, before,
        "只读拒绝不得偷记编码偏好"
    );
    assert!(!app.busy, "被只读闸拒收不得假装启动保存");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "base",
        "磁盘一字不动"
    );
    assert_eq!(app.status, locked, "提示与其他只读写入口同一句");

    // 正对照：解锁后用户明确再次选择，才记偏好并进入保存管线。
    app.cur_handle.borrow_mut().read_only = false;
    dispatch(
        &mut app,
        Message::SaveWithEncoding(editpad_core::SaveEncoding::Gbk),
    );
    assert_eq!(
        app.tabs[0].save_encoding,
        Some(editpad_core::SaveEncoding::Gbk),
        "解锁后这次未被拒收，偏好应记住"
    );
    assert!(app.busy, "解锁后应进入保存管线");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn p67_saved_reflects_target_label_and_unmappable_warning() {
    let (mut app, _path) = loaded_real_file_app("p67-saved-label");
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Gbk);
    // 模拟载入自 GBK 文件（标签为 GBK）
    app.tabs[0].encoding_label = "GBK".to_owned();
    let v = app.tab().version;
    let tid = app.tabs[0].id;

    // 同编码保存：无转码提示
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert_eq!(app.tabs[0].encoding_label, "GBK", "标签反映实际落盘编码");
    assert!(
        app.status.is_empty(),
        "同编码不得提示转码，实际 {:?}",
        app.status
    );

    // 不可映射：优先告警
    app.tabs[0].encoding_label = "GBK".to_owned();
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice { unmappable: true })),
    );
    assert!(
        app.status.contains("&#"),
        "应提示数值实体写入：{:?}",
        app.status
    );

    // M1/E2（有意改判 P6 旧口径）：未显式改码保存 GBK 载入的文件 ⇒ 沿用 GBK、
    // 不转码也不提示；只有显式改选 UTF-8 才转码并给出知情提示。
    app.tabs[0].save_encoding = None;
    app.tabs[0].encoding_label = "GBK".to_owned();
    app.tabs[0].source_encoding = Some(editpad_core::TextEncoding::Gbk);
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert_eq!(app.tabs[0].encoding_label, "GBK", "未改编码必须沿用 GBK");
    assert!(
        app.status.is_empty(),
        "未转码不得提示转码，实际 {:?}",
        app.status
    );
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Utf8);
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert_eq!(app.tabs[0].encoding_label, "UTF-8", "显式改码才转成 UTF-8");
    assert!(
        app.status.contains("GBK") && app.status.contains("UTF-8"),
        "显式转码提示必须带原编码与目标：{:?}",
        app.status
    );
}

#[test]
fn saved_ok_surfaces_stashed_backup_notice() {
    // 备份提示写在异步落盘完成之前，会被 Saved 分支立即覆盖/抹掉；
    // 暂存补显机制钉死：无转码补显、转码让位、失败弃置。
    let (mut app, _path) = loaded_real_file_app("backup-notice");
    let v = app.tab().version;
    let tid = app.tabs[0].id;
    app.pending_backup_notice = Some("已备份旧版 → x.bak".to_owned());
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(
        app.status.contains("已备份"),
        "落盘成功后补显备份提示，实际 {:?}",
        app.status
    );
    assert!(app.pending_backup_notice.is_none(), "补显即取走");

    // 转码提示优先：备份提示让位且不留存
    app.pending_backup_notice = Some("已备份旧版 → x.bak".to_owned());
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Gbk);
    app.tabs[0].encoding_label = "UTF-8".to_owned();
    let v = app.tab().version;
    let tid = app.tabs[0].id;
    dispatch(
        &mut app,
        Message::Saved(tid, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(
        !app.status.contains("已备份"),
        "转码知情权优先，实际 {:?}",
        app.status
    );
    assert!(app.pending_backup_notice.is_none());
}

#[test]
fn backup_notice_does_not_outlive_the_page_it_was_stashed_for() {
    // 提示暂存的取走必须发生在「这一页还在不在」的判定**之前**：晚到的成功
    // 回报找不到发起页时只收 busy，那份提示便留下来，被之后某一次**根本没
    // 有备份**的保存补显出来（报的是另一个文件的旧版）。
    let (mut app, path) = loaded_real_file_app("backup-notice-stale");
    let dir = path.parent().unwrap().to_path_buf();
    // 第二页：发起页关掉后幸存，用来接住后一次保存
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::SwitchTab(0));
    app.settings.backup_mode = editpad_core::settings::BACKUP_MODE_SIMPLE.to_owned();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let id0 = app.tabs[0].id;
    let v0 = app.tabs[0].version;

    // 走生产入口（Ctrl+S）：写前备份与提示暂存都在 `start_save` 里同步发生
    dispatch(&mut app, Message::SaveRequested);
    assert!(
        dir.join("note.txt.bak").is_file(),
        "夹具自证：这次保存真的做了写前备份"
    );
    assert!(
        app.pending_backup_notice.is_some(),
        "夹具自证：备份提示由生产路径暂存（非夹具手填）"
    );

    // 落盘在途期间用户关掉发起页（Ctrl+W → 确认放弃更改），再让回报到货
    dispatch(&mut app, Message::CloseTabRequest);
    dispatch(&mut app, Message::ConfirmCloseTabDiscard(0));
    assert!(
        app.tabs.iter().all(|t| t.id != id0),
        "夹具自证：发起页确已不在"
    );
    dispatch(
        &mut app,
        Message::Saved(id0, v0, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(
        app.pending_backup_notice.is_none(),
        "发起页已关 ⇒ 那份提示当场弃置，不许留给下一次保存"
    );

    // 后果格：目标文件磁盘上本不存在 ⇒ 这次保存不会产生任何备份，
    // 状态栏就该是空的（陈旧提示若留住，正是从这里冒出来的）
    app.tabs[0].path = Some(dir.join("fresh.txt"));
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    let id1 = app.tabs[0].id;
    let v1 = app.tabs[0].version;
    dispatch(&mut app, Message::SaveRequested);
    assert!(app.busy, "夹具自证：第二次保存确实启动了写盘");
    assert!(
        !dir.join("fresh.txt.bak").is_file(),
        "夹具自证：这次保存没有备份可留（目标文件磁盘上本不存在）"
    );
    dispatch(
        &mut app,
        Message::Saved(id1, v1, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(
        app.status.is_empty(),
        "这次保存既没转码也没备份，状态栏该被清空，实际 {:?}",
        app.status
    );
}

#[test]
fn error_status_survives_edit_noise() {
    // 「保存失败」等错误必须持久：编辑噪声不清除，直到下一条信息
    // 状态让位。旧实现打一个字就把错误抹掉且无日志可查。
    let (mut app, _path) = loaded_real_file_app("error-sticky");
    let v = app.tab().version;
    let tid = app.tabs[0].id;
    let err = Err("无法写入文件 x: disk full".to_owned());
    dispatch(&mut app, Message::Saved(tid, v, err));
    assert!(app.status.contains("保存失败"));
    assert!(app.status_is_error, "错误必须带类型标记");

    // 编辑一次：错误仍在（旧实现此处被 status.clear() 抹掉）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(
        app.status.contains("保存失败"),
        "错误不得被编辑噪声清除，实际 {:?}",
        app.status
    );
    assert!(app.status_is_error);

    // 下一条信息状态正常让位并复位类型
    app.set_status("已替换 1 处");
    assert!(!app.status_is_error);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    assert!(
        app.status.is_empty(),
        "普通信息照旧被编辑清除，实际 {:?}",
        app.status
    );
}

#[test]
fn recent_selected_prechecks_existence() {
    // 已删除/移动的最近文件条目：点击直接明示缺失，不进加载管线，
    // 条目保留（可能是暂时移动）；存在的条目照常走打开管线
    let (mut app, path) = loaded_real_file_app("recent-precheck");
    let missing = scratch_dir("recent-missing").join("gone.txt");
    app.settings
        .recent_files
        .push(missing.display().to_string());

    dispatch(
        &mut app,
        Message::RecentSelected(missing.display().to_string()),
    );
    assert!(
        app.status.contains("不存在"),
        "应明示文件缺失，实际 {:?}",
        app.status
    );
    assert!(!app.busy, "缺失文件不得进入加载管线");
    assert_eq!(
        app.settings.recent_files.len(),
        2,
        "缺失条目保留，不做静默剔除"
    );

    // 存在的条目照常打开（进入加载管线）。用**另一份**真实文件：
    // 当前页那份已被打开，再选它现在会被去重成切页。
    let other = path.with_file_name("other.txt");
    std::fs::write(&other, "x").unwrap();
    app.settings.recent_files.push(other.display().to_string());
    dispatch(
        &mut app,
        Message::RecentSelected(other.display().to_string()),
    );
    assert!(app.busy, "存在的文件应正常进入打开管线");
}

#[test]
fn p67_convert_eol_rewrites_document_undoably() {
    let (mut app, _path) = loaded_real_file_app("p67-eol");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("a\nb\nc\n"));
    }
    let v0 = app.tab().version;

    // LF → CRLF：内容改写、置脏、版本推进
    dispatch(
        &mut app,
        Message::ConvertEol(editpad_core::LineEnding::CrLf),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a\r\nb\r\nc\r\n",
        "行尾应统一为 CRLF"
    );
    assert!(app.tab().dirty, "行尾转换是真实文档编辑");
    assert_eq!(app.tab().version, v0 + 1, "版本应推进（自动保存触发依据）");
    assert_eq!(
        app.cur_handle.borrow().doc.line_ending(),
        editpad_core::LineEnding::CrLf
    );

    // 已是目标：提示且不动文档
    dispatch(
        &mut app,
        Message::ConvertEol(editpad_core::LineEnding::CrLf),
    );
    assert!(app.status.contains("已是"), "实际 {:?}", app.status);
    assert_eq!(app.tab().version, v0 + 1, "无变化不得推进版本");

    // CRLF → LF：可撤销（撤销回 LF 原文）
    dispatch(&mut app, Message::ConvertEol(editpad_core::LineEnding::Lf));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), "a\nb\nc\n");
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a\r\nb\r\nc\r\n",
        "行尾转换必须可撤销"
    );
}

#[test]
fn p67_loaded_and_save_as_reset_encoding_preference() {
    // 重新载入同一文件：编码偏好重置为默认 UTF-8。
    // 走显式「重新加载」入口——拖入同一路径现在会去重成切页，不再触发装载。
    let (mut app, path) = loaded_real_file_app("p67-pref-reset");
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Gbk);

    let tab_id = app.tab().id;
    dispatch(&mut app, Message::ConfirmExternalReload(tab_id));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("base"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(
        app.tab().path.as_deref(),
        Some(path.as_path()),
        "活动页应为重载的文件"
    );
    assert!(app.tab().save_encoding.is_none(), "重载必须重置编码偏好");

    // 另存为新路径：同样重置（旧偏好属于旧路径）——先给活动页设偏好
    app.tab_mut().save_encoding = Some(editpad_core::SaveEncoding::Utf8Bom);
    let target = scratch_dir("p67-pref-reset2").join("new.txt");
    let origin = app.tab().id;
    dispatch(&mut app, Message::SaveTargetChosen(origin, Some(target)));
    // P349：偏好归到「落盘成功」那一步才重置（失败时一个字段都不许动，
    // 那条判据见 `failed_save_as_leaves_the_page_ownership_untouched`）
    assert_eq!(
        app.tab().save_encoding,
        Some(editpad_core::SaveEncoding::Utf8Bom),
        "在途期间不得抢先重置该页的编码偏好"
    );
    let v = app.tab().version;
    dispatch(
        &mut app,
        Message::Saved(origin, v, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(app.tab().save_encoding.is_none(), "另存为必须重置编码偏好");
}

// ---------- P6 编码知情权 ----------

#[test]
fn transcode_notice_covers_all_encoding_labels() {
    use editpad_core::SaveEncoding;
    // P67 口径：提示按「原标签 vs 实际目标」判定
    // 纯 UTF-8 → UTF-8 / 未打开：无需提示
    assert_eq!(
        transcode_notice(editpad_core::Lang::ZhCn, "UTF-8", "UTF-8", false),
        None
    );
    assert_eq!(
        transcode_notice(editpad_core::Lang::ZhCn, "", "UTF-8", false),
        None
    );

    // 用户显式选择 GBK 且原文件就是 GBK：不提示（非意外转码）
    assert_eq!(
        transcode_notice(
            editpad_core::Lang::ZhCn,
            "GBK",
            SaveEncoding::Gbk.label(),
            false
        ),
        None
    );

    // 不可映射字符优先告警
    let m = transcode_notice(editpad_core::Lang::ZhCn, "UTF-8", "GBK", true).expect("应有告警");
    assert!(m.contains("&#"), "应说明数值实体写入：{m}");

    // BOM 丢失要提示
    let bom = transcode_notice(editpad_core::Lang::ZhCn, "UTF-8(BOM)", "UTF-8", false)
        .expect("BOM 丢失应有提示");
    assert!(bom.contains("BOM"));

    // 转码要提示且带出原编码名与目标
    for label in ["GBK", "UTF-16LE", "UTF-16BE"] {
        let notice = transcode_notice(editpad_core::Lang::ZhCn, label, "UTF-8", false)
            .expect("转码应有提示");
        assert!(notice.contains(label), "提示需含原编码 {label}: {notice}");
        assert!(notice.contains("UTF-8"));
    }

    // 反向：UTF-8 → GBK 同样提示
    let back = transcode_notice(
        editpad_core::Lang::ZhCn,
        "UTF-8",
        SaveEncoding::Gbk.label(),
        false,
    )
    .expect("反向转码应有提示");
    assert!(back.contains("GBK") && back.contains("UTF-8"));
}

#[test]
fn load_stream_happy_path_emits_progress_then_done() {
    let dir = scratch_dir("happy");
    let path = dir.join("note.txt");
    // 超过单块（64KB）以触发多次进度回调
    let content = "Editpad 加载流测试\n".repeat(8_000);
    std::fs::write(&path, &content).unwrap();

    let messages = block_on(async {
        let (mut tx, mut rx) = iced::futures::channel::mpsc::channel::<Message>(64);
        drive_load(
            7,
            editpad_core::Lang::default(),
            path.clone(),
            |p, cb| editpad_core::load_document_streaming(p, cb),
            &mut tx,
        )
        .await;
        drop(tx);
        let mut collected = Vec::new();
        while let Some(message) = rx.next().await {
            collected.push(message);
        }
        collected
    });

    let progress_count = messages
        .iter()
        .filter(|m| matches!(m, Message::LoadProgress(7, _, _)))
        .count();
    assert!(
        progress_count >= 2,
        "应有多条进度消息，实际 {progress_count}"
    );

    let dones: Vec<_> = messages
        .iter()
        .filter_map(|m| match m {
            Message::Loaded(id, result) => Some((*id, result)),
            _ => None,
        })
        .collect();
    assert_eq!(dones.len(), 1, "恰好一条 Loaded");
    let (id, Ok((doc, _sample, encoding))) = dones[0] else {
        panic!("应为成功加载，实际 {:?}", dones[0]);
    };
    assert_eq!(id, 7);
    // P19：消息携带的是 rope 文档本体
    assert_eq!(doc.to_text(), content);
    assert_eq!(encoding.as_str(), "UTF-8");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn load_stream_reports_failure_when_loader_panics() {
    // P5 回归：加载线程崩溃也必须让 UI 收到 Loaded(Err)，busy 才能解除
    let dir = scratch_dir("panic");
    let path = dir.join("boom.txt");
    std::fs::write(&path, b"data").unwrap();

    let messages = block_on(async {
        let (mut tx, mut rx) = iced::futures::channel::mpsc::channel::<Message>(64);
        drive_load(
            9,
            editpad_core::Lang::default(),
            path.clone(),
            |_p, _cb| -> Result<editpad_core::LoadedDocument, editpad_core::CoreError> {
                panic!("模拟加载线程崩溃");
            },
            &mut tx,
        )
        .await;
        drop(tx);
        let mut collected = Vec::new();
        while let Some(message) = rx.next().await {
            collected.push(message);
        }
        collected
    });

    let failures: Vec<_> = messages
        .iter()
        .filter_map(|m| match m {
            Message::Loaded(_, Err(text)) => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        failures.len(),
        1,
        "panic 后应恰好一条失败 Loaded，实际 {messages:?}"
    );
    assert!(
        failures[0].contains("加载线程崩溃"),
        "错误需含兜底前缀: {}",
        failures[0]
    );
    assert!(
        failures[0].contains("模拟加载线程崩溃"),
        "错误需含 panic 信息: {}",
        failures[0]
    );

    std::fs::remove_dir_all(&dir).ok();
}

// ---------- P103 / issue #8：命令行参数（双击文件 / 「打开方式」/ 启动开关） ----------

/// 模拟一次真实启动：第 0 个参数是 exe，后面是用户敲的。
fn cli_argv(xs: &[&str]) -> Vec<std::ffi::OsString> {
    std::iter::once("editpad.exe")
        .chain(xs.iter().copied())
        .map(std::ffi::OsString::from)
        .collect()
}

#[test]
fn cli_files_skip_exe_and_options_honor_dashdash() {
    // 模拟资源管理器调用：exe 路径 + 两个真实文件 + 一个未知选项 +
    // `--` 后以 `-` 开头的合法文件名
    let args = cli_argv(&[
        "C:/notes/a.txt",
        "-fullscreen",
        "--",
        "-dash-name.md",
        "D:/logs/app.log",
    ]);
    assert_eq!(
        parse_cli(args).files,
        vec![
            PathBuf::from("C:/notes/a.txt"),
            PathBuf::from("-dash-name.md"),
            PathBuf::from("D:/logs/app.log"),
        ]
    );
}

#[test]
fn cli_without_files_is_empty() {
    // 无参数（直接双击 exe）：空清单 = 走会话恢复原行为
    assert!(
        parse_cli(cli_argv(&[])).files.is_empty(),
        "仅有程序自身参数时应无可打开文件"
    );
    // 纯选项启动：同样不开文件
    assert!(
        parse_cli(cli_argv(&["--help"])).files.is_empty(),
        "选项不是文件"
    );
    // 未知选项照旧忽略（既有契约：资源管理器可能夹带别的开关）
    assert!(
        parse_cli(cli_argv(&["-fullscreen"])).files.is_empty(),
        "未知选项一律忽略"
    );
}

/// `--help` / `--version` 识别：修前这两个选项被当未知选项静默忽略，
/// `editpad --help` 的结果是打开一个空白窗口。
#[test]
fn cli_help_and_version_options_are_recognized() {
    let opt = |xs: &[&str]| parse_cli(cli_argv(xs)).option;
    assert_eq!(opt(&["--help"]), Some(CliOption::Help));
    assert_eq!(opt(&["-h"]), Some(CliOption::Help));
    assert_eq!(opt(&["--version"]), Some(CliOption::Version));
    assert_eq!(opt(&["-V"]), Some(CliOption::Version));
    // 文件与选项混排：选项优先（此刻用户要看帮助，不是打开文件）
    assert_eq!(opt(&["C:/a.txt", "--help"]), Some(CliOption::Help));
    // 无选项 = 照旧打开文件 / 恢复会话
    assert_eq!(opt(&[]), None);
    assert_eq!(opt(&["C:/a.txt"]), None);
    assert_eq!(opt(&["-fullscreen"]), None);
    // 先出现的优先（与旧实现同序）：--version 在前就报版本
    assert_eq!(opt(&["--version", "--help"]), Some(CliOption::Version));
}

/// `--` 之后一律按文件路径处理：`editpad -- --help` 要打开一个叫
/// `--help` 的文件，而不是打印帮助。
#[test]
fn cli_option_scan_stops_after_double_dash() {
    let cli = parse_cli(cli_argv(&["--", "--help", "-V", "--read-only"]));
    assert_eq!(
        cli.option, None,
        "`--` 之后的 --help / -V 是文件名，不得被当选项"
    );
    assert_eq!(
        cli.files,
        vec![
            PathBuf::from("--help"),
            PathBuf::from("-V"),
            PathBuf::from("--read-only"),
        ],
        "同一份参数的另一半口径：`--` 之后连启动开关也是文件名"
    );
    assert_eq!(cli.plan, LaunchPlan::default(), "`--` 之后不再识别开关");
}

/// issue #8：三只启动开关可出现在文件前/后；组合即叠加。
#[test]
fn cli_launch_flags_mix_with_files_and_stack() {
    let cli = parse_cli(cli_argv(&["--read-only", "C:/a.txt", "--single-file"]));
    assert!(cli.plan.read_only);
    assert!(cli.plan.single_file);
    assert!(!cli.plan.new_instance);
    assert_eq!(cli.files, vec![PathBuf::from("C:/a.txt")]);

    // 只有开关、没有文件
    let cli = parse_cli(cli_argv(&["--new-instance"]));
    assert!(cli.plan.new_instance);
    assert!(cli.files.is_empty());

    // 三个叠加：窗口形态看 single-file，锁看 read-only（报告 §3.3）
    let cli = parse_cli(cli_argv(&[
        "--read-only",
        "--new-instance",
        "--single-file",
    ]));
    assert_eq!(
        cli.plan,
        LaunchPlan {
            read_only: true,
            new_instance: true,
            single_file: true,
        }
    );
}

/// issue #8：三个新开关的前缀兜底——拼错要出声，不能静默退化成普通启动
/// （那会把文件以可写状态转发进已运行窗口，是 View 预设最坏的失败形态）。
#[test]
fn cli_misspelled_launch_flag_is_reported_not_ignored() {
    let cli = parse_cli(cli_argv(&["--read-onyl", "C:/a.txt"]));
    assert_eq!(cli.unknown_mode_flag.as_deref(), Some("--read-onyl"));
    assert_eq!(cli.plan, LaunchPlan::default(), "拼错的开关不许生效");
    assert_eq!(cli.files, vec![PathBuf::from("C:/a.txt")]);

    assert_eq!(
        parse_cli(cli_argv(&["--new-instnce"]))
            .unknown_mode_flag
            .as_deref(),
        Some("--new-instnce")
    );
    assert_eq!(
        parse_cli(cli_argv(&["--single-filex"]))
            .unknown_mode_flag
            .as_deref(),
        Some("--single-filex")
    );
    // 其余未知选项照旧忽略（既有契约）
    assert_eq!(
        parse_cli(cli_argv(&["-fullscreen"])).unknown_mode_flag,
        None
    );
    // `--` 之后是文件名，不做前缀兜底
    assert_eq!(
        parse_cli(cli_argv(&["--", "--read-onyl"])).unknown_mode_flag,
        None
    );
}

#[test]
fn boot_cli_kickoff_registers_first_file_and_queues_rest() {
    let mut app = Editpad::default();
    // boot 分支语义：首个文件同步登记加载任务（状态变更），其余排队
    app.boot_cli_kickoff(vec![
        PathBuf::from("C:/cli/a.txt"),
        PathBuf::from("C:/cli/b.txt"),
        PathBuf::from("C:/cli/c.txt"),
    ]);
    assert_eq!(app.job_seq, 1, "首个文件应立即登记加载任务");
    assert_eq!(app.active_tab, 0, "首个文件落入初始空净页（打开即聚焦）");
    assert!(app.busy, "登记后应置 busy（单任务承接）");
    assert_eq!(
        app.active_load.as_ref().map(|j| j.path.clone()),
        Some(PathBuf::from("C:/cli/a.txt")),
        "在途任务必须是首个文件"
    );
    assert_eq!(app.pending_cli.len(), 2, "其余文件应留在队列串行续排");
    assert_eq!(
        app.pending_cli,
        VecDeque::from(vec![
            PathBuf::from("C:/cli/b.txt"),
            PathBuf::from("C:/cli/c.txt"),
        ]),
        "队列顺序必须保持命令行顺序"
    );
}

#[test]
fn cli_files_open_sequentially_via_pending_queue() {
    let mut app = Editpad::default();
    // 模拟 boot 注入的待开文件清单（无参数时该队列为空）
    app.pending_cli = vec![PathBuf::from("C:/cli/a.txt"), PathBuf::from("C:/cli/b.md")].into();

    // 首发（boot 的 OpenNextCliFile 任务）：弹出第一个 → 登记加载任务
    dispatch(&mut app, Message::OpenNextCliFile);
    assert_eq!(app.job_seq, 1, "首发应登记第一个文件的加载任务");
    assert_eq!(app.pending_cli.len(), 1, "队列应弹出第一个文件");
    assert!(app.busy, "加载进行中应置 busy，防止并发任务");

    // 第一个加载完成 → busy 结算、队列非空 → 自动续排第二个
    let seq1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq1,
            Ok((
                editpad_core::Document::from_str("first"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app.job_seq, 2, "Loaded 结算后应自动弹出下一个 CLI 文件");
    assert_eq!(app.active_tab, 1, "第二个文件应落新页并聚焦（打开即聚焦）");
    assert!(
        app.pending_cli.is_empty(),
        "第二个文件已弹出在途，队列应清空"
    );
    assert!(app.busy, "第二个文件加载中");

    // 第二个加载完成：两页内容各自就位，队列清空
    let seq2 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq2,
            Ok((
                editpad_core::Document::from_str("second"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(app.pending_cli.is_empty(), "队列应随最后一个文件清空");
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "first");
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), "second");
}

#[test]
fn cli_open_failure_does_not_block_the_rest_of_queue() {
    let mut app = Editpad::default();
    // 第一个文件不存在：加载失败应只提示，不阻断后续文件
    app.pending_cli = vec![
        PathBuf::from("C:/cli/missing.txt"),
        PathBuf::from("C:/cli/ok.txt"),
    ]
    .into();
    dispatch(&mut app, Message::OpenNextCliFile);
    let seq1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(seq1, Err("文件不存在".to_owned())),
    );
    assert_eq!(app.job_seq, 2, "单个文件打开失败不得阻断队列里后续文件");
    assert!(
        app.pending_cli.is_empty(),
        "失败结算后队列应继续弹出下一个文件"
    );
    assert!(app.busy, "下一个文件已开始加载（失败不中断排队链）");
}

// ---------- P298（第 207 轮，场景①「打开 50MB 单行日志」）：打开路径不许物化整行 ----------
//
// 两处无条件整行物化改前都在打开路径上：
// ① `recompute_max_line_cols` 为量一行宽度先 `line_text(line)`（单行文档里那就是整份文件）；
// ② `.LOG` 判定先 `doc.line_str(0)` 再 `trim_end_matches`（同样：第一行＝整份文件）。
// 判据用**次数**（`line_text_calls`），不用耗时；峰值内存少一份整文件副本才是这一档的正题。

/// 用真实打开链（FileDropped → Loaded）装一份文档，返回这一帧打开路径上的
/// **整行物化次数**；同时断"该算出来的宽度真算出来了"（防空转：一条都不物化
/// 也可能是什么都没算）。
fn open_doc_and_count_materializations(doc: editpad_core::Document) -> usize {
    let expect_chars = doc.text_len();
    let expect_lines = doc.line_count();
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/logs/app.log")),
    );
    let seq = app.job_seq;
    let handle = app.cur_handle.clone();
    handle.borrow_mut().take_line_text_calls();
    dispatch(
        &mut app,
        Message::Loaded(seq, Ok((doc, String::new(), "UTF-8".to_owned()))),
    );
    let ed = handle.borrow();
    assert_eq!(ed.doc.text_len(), expect_chars, "夹具自检：文档确实装载了");
    assert_eq!(ed.doc.line_count(), expect_lines, "夹具自检：行数");
    // 高水位宽度必须等于最长行的字符数（纯 ASCII 夹具里 1 字符 = 1 列）：
    // 这条同时证明"零拷贝那条字符流"走通了、且结果与旧的整行物化口径一致。
    let widest = (0..expect_lines)
        .map(|l| ed.doc.line_body_len_chars(l))
        .max()
        .unwrap_or(0);
    assert_eq!(
        ed.max_line_cols, widest,
        "最大列数没算对（零拷贝那条流可能少喂了字符）"
    );
    ed.take_line_text_calls()
}

#[test]
fn p298_opening_never_materializes_a_whole_line() {
    // 形状 A＝场景①本体：一行、20 万字符（真实文件里这一行可以是 50MB）
    let single = editpad_core::Document::from_str(&"x".repeat(200_000));
    let calls_single = open_doc_and_count_materializations(single);
    // 形状 B＝常规多行文档：2 000 行 ×100 字符
    let many: String = (0..2_000)
        .map(|_| format!("{}\n", "y".repeat(100)))
        .collect();
    let calls_many = open_doc_and_count_materializations(editpad_core::Document::from_str(&many));
    eprintln!(
        "[P298] 打开路径上的整行物化次数：单行 20 万字符 {calls_single} / 2 千行 {calls_many}"
    );
    assert_eq!(
        calls_single, 0,
        "打开单行超长文档物化了 {calls_single} 次整行：其中任意一次都是整份文件的副本"
    );
    assert_eq!(calls_many, 0, "打开多行文档物化了 {calls_many} 次整行");
}

/// `.LOG` 判定的**旧算法 oracle**：逐字照抄改前那一行写法。
fn log_marker_oracle(doc: &editpad_core::Document) -> bool {
    doc.line_str(0).trim_end_matches(char::is_control) == ".LOG"
}

#[test]
fn p298_log_marker_decision_matches_the_old_trim_rule() {
    for text in [
        ".LOG",
        ".LOG\n",
        ".LOG\nentry",
        ".LOG\t",
        ".LOG\x00\x01",
        ".log",
        ".LOGX",
        "xLOG",
        "LOG",
        "",
        ".",
        ".LOG and then some printable text",
        &format!(".LOG{}", "z".repeat(100_000)),
        &"x".repeat(100_000),
    ] {
        let doc = editpad_core::Document::from_str(text);
        let app = Editpad::default();
        app.cur_handle.borrow_mut().reset_document(doc.clone());
        let got = app.cur_handle.borrow().first_line_is_log_marker();
        assert_eq!(
            got,
            log_marker_oracle(&doc),
            "首行 {text:?} 的 .LOG 判定与改前写法不一致"
        );
    }
}

// ---------- P126：.LOG 首行自动时间戳 ----------

#[test]
fn log_file_open_appends_timestamp_at_end() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/log/app.LOG")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(".LOG\nentry"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    let text = app.cur_handle.borrow().doc.to_text();
    assert!(text.starts_with(".LOG\nentry\n"), "无行尾先补一行");
    assert!(text.len() > ".LOG\nentry\n".len(), "时间戳已追加");
    assert!(app.tab().dirty, "追加是普通编辑：置脏（默认不自动写盘）");
}

#[test]
fn non_log_file_open_is_untouched() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/note.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("hello"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "hello",
        "非 .LOG 不追加"
    );
}

/// 只读页打开 `.LOG` 不许替用户记一笔：自动时间戳是**应用主动改内容**，
/// 而只读锁承诺「改内容动作一律拒收」。改前它会追加并置脏 ⇒ 用户看到一份
/// 自己没动过、却标着未保存、按 Ctrl+S 又被同一把锁拒收的文档。
///
/// 两格分别守 `will_be_read_only` 的两个来源：窗口级 `--read-only` 与磁盘
/// 只读属性（任一被摘掉，对应那格就红）。
#[test]
fn read_only_log_file_open_does_not_append_a_timestamp() {
    // ① 窗口级只读
    let mut app = Editpad::default();
    app.launch.read_only = true;
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/log/view.LOG")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(".LOG\nentry"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        ".LOG\nentry",
        "只读窗口不许追加时间戳"
    );
    assert!(!app.tab().dirty, "没改内容就不该置脏");
    assert!(app.cur_handle.borrow().read_only, "夹具自证：页确实锁着");

    // ② 磁盘只读属性
    let dir = scratch_dir("log-readonly-disk");
    fs_create_dir_all(&dir);
    let path = dir.join("disk.LOG");
    std::fs::write(&path, ".LOG\nentry").unwrap();
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&path, perms).unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(".LOG\nentry"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        ".LOG\nentry",
        "磁盘只读文件不许追加时间戳"
    );
    assert!(
        app.cur_handle.borrow().read_only,
        "夹具自证：磁盘只读属性应接进页的只读闸"
    );

    // 收尾：只读文件照样能删（本工具链在 Windows 上走 POSIX 删除语义；
    // Unix 侧只要目录可写也一样），不必先摘属性——`set_readonly(false)`
    // 在 Unix 上会把文件放开成人人可写，clippy 也为此报警。
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- P130：文件监视（tail 跟随） ----------

/// P377（池 ⑩ 的加载链那一半）：加载失败的文案按**界面语言**取文。
///
/// 改前＝后台线程直接把 `CoreError` 的 `Display`（恒中文）`to_string()` 进
/// `Loaded(Err(..))`，界面只剩前缀本地化 ⇒ 英文界面看到「Failed to open: 」＋一句
/// 中文；两条兜底串（加载线程崩溃／加载流意外终止）同样硬编中文，而 lang.rs 里
/// `ErrRead`／`ErrWrite`／`ErrBinaryDetected`／`StLoadThreadCrashed`／`StLoadStreamEnded`
/// 五条键早已备好、零引用。
#[test]
fn load_failure_text_follows_the_ui_language() {
    let dir = scratch_dir("load-lang");
    let path = dir.join("bin.dat");
    std::fs::write(&path, [0u8, 1, 2, 3, 0, 7]).unwrap(); // NUL ⇒ 二进制防护拒开

    // 生产入口：drive_load 就是那句文案的成形处（loader 失败/panic 两支都走它）
    let failure = |lang, crash: bool| {
        let path = path.clone();
        block_on(async move {
            let (mut tx, mut rx) = iced::futures::channel::mpsc::channel::<Message>(64);
            if crash {
                drive_load(
                    11,
                    lang,
                    path,
                    |_p, _cb| -> Result<editpad_core::LoadedDocument, editpad_core::CoreError> {
                        panic!("模拟崩溃");
                    },
                    &mut tx,
                )
                .await;
            } else {
                drive_load(
                    12,
                    lang,
                    path,
                    |p, cb| editpad_core::load_document_streaming(p, cb),
                    &mut tx,
                )
                .await;
            }
            drop(tx);
            let mut out: Option<String> = None;
            while let Some(message) = rx.next().await {
                if let Message::Loaded(_, Err(text)) = message {
                    out = Some(text);
                }
            }
            out.unwrap_or_default()
        })
    };

    // 拒开二进制：CoreError → 键表
    let zh = failure(editpad_core::Lang::ZhCn, false);
    let en = failure(editpad_core::Lang::En, false);
    assert!(
        zh.contains("疑似二进制文件"),
        "夹具：中文界面该走 `ErrBinaryDetected` 的中文文，实得 {zh:?}"
    );
    assert!(
        en.contains("binary file") && !en.contains('疑'),
        "英文界面不许夹中文，实得 {en:?}"
    );
    assert!(en.contains("bin.dat"), "路径还得带着，实得 {en:?}");

    // 兜底前缀同一条规矩（panic 支）。⚠️ 只断**前缀**：panic 载荷是抛出方写的原文，
    // 不在键表覆盖范围内（把它翻译了才是假话）。
    let zh2 = failure(editpad_core::Lang::ZhCn, true);
    let en2 = failure(editpad_core::Lang::En, true);
    assert!(
        zh2.contains("加载线程崩溃") && zh2.contains("模拟崩溃"),
        "中文兜底：{zh2:?}"
    );
    assert!(
        en2.starts_with("Load thread crashed: ") && en2.contains("模拟崩溃"),
        "英文界面的兜底前缀须是英文、载荷原样保留：{en2:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn monitor_toggle_and_tick_reload_with_tail_follow() {
    let dir = std::env::temp_dir().join("editpad-p130-test");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("monitor.log");
    std::fs::write(
        &path,
        "line1
line2
",
    )
    .unwrap();
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(
                    "line1
line2
",
                ),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 开启监视
    dispatch(&mut app, Message::ToggleMonitorFile);
    assert!(app.tab().monitor);
    // 外部改写文件（size+mtime 均变）
    std::fs::write(
        &path,
        "line1
line2
line3
line4
",
    )
    .unwrap();
    // 用户在底部 → tail 跟随：巡检发起重载，归页后光标落文末
    dispatch(&mut app, Message::MonitorTick);
    assert!(app.active_load.is_some(), "巡检应发现变化并发起重载");
    let job = app.active_load.clone().unwrap();
    dispatch(
        &mut app,
        Message::Loaded(
            job.id,
            Ok((
                editpad_core::Document::from_str(
                    "line1
line2
line3
line4
",
                ),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(
            ed.doc.to_text(),
            "line1
line2
line3
line4
"
        );
        assert_eq!(
            ed.cursor.line, 4,
            "tail 跟随：光标落文末（幻影行首=最后换行之后）"
        );
    }
    // 关闭监视后巡检不再触发
    dispatch(&mut app, Message::ToggleMonitorFile);
    std::fs::write(
        &path, "line1
",
    )
    .unwrap();
    dispatch(&mut app, Message::MonitorTick);
    assert!(app.active_load.is_none(), "监视关闭后巡检不动");
    let _ = std::fs::remove_file(&path);
}

/// P221：tail 跟随是**一次性**意图，加载失败/结果被丢弃时必须作废，
/// 不得留给下一份文档。
#[test]
fn monitor_tail_follow_does_not_leak_into_the_next_load() {
    let dir = std::env::temp_dir().join("editpad-p221-test");
    let _ = std::fs::create_dir_all(&dir);
    let watched = dir.join("watch.log");
    let other = dir.join("other.txt");
    std::fs::write(&watched, "line1\nline2\n").unwrap();
    std::fs::write(&other, "a\nb\nc\nd\n").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(watched.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("line1\nline2\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::ToggleMonitorFile);
    std::fs::write(&watched, "line1\nline2\nline3\nline4\n").unwrap();
    dispatch(&mut app, Message::MonitorTick);
    let job = app.active_load.clone().expect("巡检应发起监视重载");
    assert!(
        app.monitor_pending.is_some(),
        "夹具：应已记下待归页的 tail 跟随"
    );

    // 重载失败：日志被轮转/删除正是 tail 跟随场景的日常
    dispatch(
        &mut app,
        Message::Loaded(job.id, Err("文件不存在".to_owned())),
    );
    assert!(
        app.monitor_pending.is_none(),
        "失败出口必须作废这份一次性意图（旧实现留着它）"
    );

    // 关掉那一页 → 空净无名页补回同一槽位 → 再打开另一个文件
    dispatch(&mut app, Message::CloseTabAt(0));
    assert_eq!(app.tabs.len(), 1, "关最后一页会补一个空页（不变式）");
    dispatch(&mut app, Message::FileDropped(other.clone()));
    let s2 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s2,
            Ok((
                editpad_core::Document::from_str("a\nb\nc\nd\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    {
        let ed = app.cur_handle.borrow();
        assert_eq!(ed.doc.to_text(), "a\nb\nc\nd\n", "夹具：新文件落在同一槽位");
        assert_eq!(
            ed.cursor.line, 0,
            "陈旧的 tail 跟随不得把刚打开文档的光标打到文末（旧实现在这里是 4）"
        );
        assert_eq!(ed.scroll_top, 0.0, "同理不得顺手滚动这份无关文档");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// P371（池 ⑦）：被内存护栏拒掉的监视重载，不得把归页意图留给这一页。
///
/// 意图写在 `start_loading` 之前，而拒载出口原本只按 P215 作废了链接/FIF 两份
///  goto。拒掉的那次重载根本没开始，比「加载失败」更空——它留下的视图意图要等
/// **下一次落到同一页的装载**才兑现，而巡检只给监视页重写这份意图，用户关掉
/// 监视之后那次重写就不发生了。
#[test]
fn monitor_reload_refused_by_mem_guard_leaves_no_pending_intent() {
    let dir = scratch_dir("p371-monitor-refused");
    let path = dir.join("tail.log");
    std::fs::write(&path, "line1\nline2\nline3\n").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let s1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s1,
            Ok((
                editpad_core::Document::from_str("line1\nline2\nline3\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::ToggleMonitorFile);
    assert!(app.tab().monitor, "夹具：监视已开");

    // 外部把文件撑成 300 MB 稀疏文件（护栏读的是元数据长度）⇒ 这次重载被拒
    std::fs::File::create(&path)
        .expect("撑开待巡检的文件")
        .set_len(300_000_000)
        .expect("置长度");
    dispatch(&mut app, Message::MonitorTick);
    assert!(
        app.active_load.is_none(),
        "夹具：超上限的重载必须被拒（不登记任务）"
    );
    let leaked = app.monitor_pending.is_some();

    // 用户关掉监视，文件恢复正常大小；聚焦巡检仍会重载这一页（它照常与磁盘不符），
    // 但不再记新意图——于是陈旧的 tail 跟随被带进这次装载
    dispatch(&mut app, Message::ToggleMonitorFile);
    std::fs::write(&path, "line1\nline2\nline3\nline4\n").unwrap();
    dispatch(&mut app, Message::WindowFocused);
    let job = app
        .active_load
        .clone()
        .expect("夹具：关掉监视后聚焦巡检仍重载这一页");
    dispatch(
        &mut app,
        Message::Loaded(
            job.id,
            Ok((
                editpad_core::Document::from_str("line1\nline2\nline3\nline4\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    let ed = app.cur_handle.borrow();
    assert_eq!(
        ed.doc.to_text(),
        "line1\nline2\nline3\nline4\n",
        "夹具：重载确实落进了这一页"
    );
    assert_eq!(
        ed.cursor.line, 0,
        "陈旧 tail 跟随不得把这次重载的光标打到文末（旧实现在这里是 4）"
    );
    assert_eq!(ed.scroll_top, 0.0, "同理不得顺手滚动这份文档");
    assert!(
        !leaked,
        "拒载＝这次重载根本没开始，它的归页意图必须当场作废（旧实现把它留了下来）"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn monitor_skips_dirty_page() {
    let dir = std::env::temp_dir().join("editpad-p130-test");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("dirty.log");
    std::fs::write(
        &path, "a
",
    )
    .unwrap();
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(
                    "a
",
                ),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::ToggleMonitorFile);
    // 置脏 + 外部修改：巡检绝不能静默重载丢用户工作
    dispatch(
        &mut app,
        Message::Edit(EditOp::InsertText("user edit".into())),
    );
    assert!(app.tab().dirty);
    std::fs::write(
        &path,
        "a
external
",
    )
    .unwrap();
    dispatch(&mut app, Message::MonitorTick);
    assert!(app.active_load.is_none(), "置脏页不得被监视重载");
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "user edita
",
    );
    let _ = std::fs::remove_file(&path);
}

// ---------- P133：链接 Ctrl+点击（路线图 E2） ----------

#[test]
fn link_clicked_url_reports_and_keeps_tabs() {
    let mut app = loaded_txt_app();
    let tabs = app.tabs.len();
    dispatch(
        &mut app,
        Message::LinkClicked(crate::editor::LinkTarget::Url(
            "https://example.com/a".to_string(),
        )),
    );
    assert_eq!(app.tabs.len(), tabs, "URL 外开不改标签页");
    assert!(
        app.status.contains("example.com"),
        "状态栏应反馈打开动作，实际：{}",
        app.status
    );
}

/// 链接目标**已经开着**时，Ctrl+点击也该当场跳到那一行。
///
/// 改前：`LinkClicked` 先挂 `pending_link_goto` 再 `request_open`，而
/// `request_open` 认出「已打开且磁盘未变」只切页、不装载 ⇒ `Loaded` 那条
/// 一次性消费永远不会来：这次点击没有跳转，行号还挂在场上，等下一次同路径
/// 装载才兑现（P215 那一族：短路出口没有兑现/作废一次性意图）。
#[test]
fn link_clicked_into_an_open_page_jumps_immediately() {
    let dir = scratch_dir("p133-link-open");
    fs_create_dir_all(&dir);
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "source\n").unwrap();
    std::fs::write(&b, "a\nb\nc\nd\n").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(a.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("source\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    let tab_a = app.tab().id;
    dispatch(&mut app, Message::FileDropped(b.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("a\nb\nc\nd\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    let tab_b = app.tab().id;
    assert_ne!(tab_a, tab_b, "夹具：两页都在");
    // 回到 a 页，从那里点向 b
    dispatch(&mut app, Message::SwitchTab(0));
    assert_eq!(app.tab().id, tab_a, "夹具：当前在 a 页");

    // 链接目标用另一种**大小写**写法（Windows 上同一文件的常见写法）：
    // 认领必须走路径身份键，与 `tab_already_open` 同一把尺——逐字比较认不出来。
    #[cfg(windows)]
    let spelled = PathBuf::from(b.to_string_lossy().to_uppercase());
    #[cfg(not(windows))]
    let spelled = b.clone();
    #[cfg(windows)]
    assert_ne!(spelled, b, "夹具：写法确实不同");
    assert!(spelled.exists(), "夹具：大小写变体指向真实存在的文件");
    dispatch(
        &mut app,
        Message::LinkClicked(crate::editor::LinkTarget::File {
            path: spelled,
            line: Some(3),
        }),
    );
    assert_eq!(app.tab().id, tab_b, "应切到已打开的目标页");
    assert_eq!(
        app.cur_handle.borrow().cursor.line,
        2,
        "应跳到第 3 行（1 起）；改前这一击什么都不做"
    );
    assert!(
        app.pending_link_goto.is_none(),
        "已开页必须当场兑现，不许把意图留在场上，实际 {:?}",
        app.pending_link_goto
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn link_clicked_file_opens_then_jumps_to_line() {
    let path = scratch_dir("p133-link").join("target.txt");
    std::fs::write(&path, "first\nsecond\nthird\n").unwrap();
    let mut app = loaded_txt_app();
    dispatch(
        &mut app,
        Message::LinkClicked(crate::editor::LinkTarget::File {
            path: path.clone(),
            line: Some(3),
        }),
    );
    assert_eq!(
        app.pending_link_goto.as_ref().map(|(_, l)| *l),
        Some(3),
        "行号应暂存待装载结算"
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("first\nsecond\nthird\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert_eq!(app.pending_link_goto, None, "装载结算后应一次性消费");
    let cursor = app.cur_handle.borrow().cursor;
    assert_eq!(
        (cursor.line, cursor.col),
        (2, 0),
        "应跳到第 3 行行首（1 起）"
    );
    // base_dir 随装载下发 = 文件所在目录（相对路径链接的解析基准）
    assert_eq!(
        app.cur_handle.borrow().base_dir,
        path.parent().map(|p| p.to_path_buf())
    );
    let _ = std::fs::remove_file(&path);
}

// ---------- P146：自动保存代次作废 / Saved 按页 id 归账 ----------

#[test]
fn autosave_superseded_by_generation_bump_skips_write() {
    // 调度后页被编辑（代次推进）→ 睡醒的任务必须作废：曾只认磁盘戳，
    // 已作废快照照写不误（撤销回基线/「放弃更改并关闭」后磁盘与 UI
    // 双向失真）
    let dir = scratch_dir("autosave-superseded");
    let path = dir.join("note.txt");
    let gen = Arc::new(std::sync::atomic::AtomicU64::new(7));
    let task = AutosaveTask {
        encoding: editpad_core::TextEncoding::UTF8,
        expected_stamp: None,
        delay: std::time::Duration::from_millis(50),
        lang: editpad_core::Lang::default(),
    };
    let fut = drive_autosave_once(
        1,
        path.clone(),
        editpad_core::Document::from_str("x"),
        1,
        gen.clone(),
        7,
        task,
    );
    gen.store(8, std::sync::atomic::Ordering::Relaxed);
    match block_on(fut) {
        Message::TabAutosaved(_, _, _, AutosaveOutcome::Superseded, _) => {}
        other => panic!("应回报 Superseded，实际 {other:?}"),
    }
    assert!(!path.exists(), "作废任务不得写盘");

    // 对照：代次未变 → 照常落盘
    let task = AutosaveTask {
        encoding: editpad_core::TextEncoding::UTF8,
        expected_stamp: None,
        delay: std::time::Duration::from_millis(50),
        lang: editpad_core::Lang::default(),
    };
    let fut = drive_autosave_once(
        1,
        path.clone(),
        editpad_core::Document::from_str("x"),
        1,
        gen.clone(),
        8,
        task,
    );
    match block_on(fut) {
        Message::TabAutosaved(_, _, _, AutosaveOutcome::Written(_), _) => {}
        other => panic!("代次一致应照常落盘，实际 {other:?}"),
    }
    assert!(path.exists());
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn saved_report_accounts_to_origin_tab_after_switch() {
    // 保存期间切页（版本号巧合）曾把账目记到「完成时刻的活动页」——
    // 错清别页置脏标记 → 关页不再弹确认 → 未保存内容无声丢失。
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("A".into())));
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("B".into())));
    let v0 = app.tabs[0].version;
    let id0 = app.tabs[0].id;
    // 页0 发起的保存回报，在活动页已切到页1 之后才到达
    dispatch(&mut app, Message::SwitchTab(0));
    dispatch(&mut app, Message::SwitchTab(1));
    dispatch(
        &mut app,
        Message::Saved(id0, v0, Ok(editpad_core::EncodeNotice::default())),
    );
    // 账目必须落到发起页0：页0 清脏，页1 的置脏标记不得被错清
    assert!(!app.tabs[0].dirty, "发起页应按版本守卫清脏");
    assert!(app.tabs[1].dirty, "不得错清活动页的置脏标记");
}

/// 「保存并关闭」必须与 Ctrl+S 走同一条落盘管线：按页编码偏好、写前备份、
/// 外部改动守卫一个都不能少（旧版直接 `save_document_atomic` 按 UTF-8 写）。
#[test]
fn close_tab_save_backs_up_before_overwrite() {
    let (mut app, path) = loaded_real_file_app("close-tab-backup");
    app.settings.backup_mode = editpad_core::settings::BACKUP_MODE_SIMPLE.to_owned();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tabs[0].dirty);

    dispatch(&mut app, Message::CloseTabSave(0));

    let bak = path.with_file_name("note.txt.bak");
    assert!(
        bak.is_file(),
        "保存并关闭必须先做写前备份（磁盘旧内容留档），实际未见 {:?}",
        bak
    );
    assert_eq!(
        std::fs::read_to_string(&bak).unwrap(),
        "base",
        "备份的必须是覆写前的磁盘旧内容"
    );
}

#[test]
fn close_tab_save_blocked_by_external_change_guard() {
    let (mut app, path) = loaded_real_file_app("close-tab-guard");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    std::fs::write(&path, "externally replaced").unwrap();

    dispatch(&mut app, Message::CloseTabSave(0));

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "externally replaced",
        "拦截期间原文件绝不能被覆盖"
    );
    assert!(!app.busy, "拦截不是进入保存流程");
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[0]),
        "应交外部改动提示条裁决"
    );
    assert_eq!(app.pending_close_tab, None, "被拦下时不得登记待关页");
    assert_eq!(app.tabs.len(), 1, "内容没存就不该关页");
}

/// S-4 合并后的唯一维护点 `save_page`：三条拒绝出口一律「未启动」，且
/// 只有真的启动写盘才登记 `pending_close_tab`。
/// 这条用例钉的是**合并本身**：待关标记若在拒绝出口留下残值，之后任意一次
/// 无关的 `Saved` 回报都会被抢成 `TabSaved`（关窗链劫持）；而普通 Ctrl+S
/// 那条链绝不能登记待关页。
#[test]
fn save_page_refuses_cleanly_and_registers_close_chain_only_when_starting() {
    // ① busy：不启动、不登记
    let (mut app, _p) = loaded_real_file_app("gate-busy");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    app.busy = true;
    let (task, started) = app.save_page(0, true);
    drop(task);
    assert!(!started, "busy 期间不得启动写盘");
    assert_eq!(app.pending_close_tab, None, "未启动不得留待关标记");

    // ② P63 外部改动：不启动、交提示条裁决、不登记
    let (mut app, path) = loaded_real_file_app("gate-external");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    std::fs::write(&path, "externally replaced").unwrap();
    let (task, started) = app.save_page(0, true);
    drop(task);
    assert!(!started, "守卫拦下时不算启动写盘");
    assert_eq!(app.pending_close_tab, None, "拦下不得留待关标记");
    assert_eq!(app.external_change, prompt_ids(&app, &[0]));

    // ③ 正常路径（保存并关闭那条链）：启动 + 登记 + 进 busy
    let (mut app, _p) = loaded_real_file_app("gate-launch");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tid = app.tabs[0].id;
    let (task, started) = app.save_page(0, true);
    drop(task);
    assert!(started);
    assert_eq!(app.pending_close_tab, Some(tid), "启动的那刻才登记待关页");
    assert!(app.busy, "启动写盘必须进 busy");

    // ④ 同一个正常路径经 Ctrl+S 那条链：启动，但**不**登记待关页
    let (mut app, _p) = loaded_real_file_app("gate-plain");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let (task, started) = app.save_page(0, false);
    drop(task);
    assert!(started);
    assert_eq!(app.pending_close_tab, None, "普通保存不得登记逐页关闭链");
}

/// 逐页关窗链的两个停摆出口：未命名置脏页要交给另存为对话框接管；
/// 被 P63 守卫拦下的页必须作废关窗标记——留着的后果是用户随后任何一次
/// 成功的 Ctrl+S 都会把窗口突然关掉。
#[test]
fn save_and_close_chain_routes_unnamed_dirty_page_to_save_as() {
    let mut app = Editpad::default();
    app.settings.enable_snapshots = false; // 走逐页链而非快照直退
    dispatch(&mut app, Message::Edit(EditOp::InsertText("A".into())));
    app.tabs[0].path = Some(PathBuf::from("C:/w/a.txt"));
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("B".into())));
    assert!(app.tabs[1].path.is_none(), "用例前提：页 1 未命名且置脏");
    let (v0, id0) = (app.tabs[0].version, app.tabs[0].id);

    app.pending_close = true;
    dispatch(
        &mut app,
        Message::Saved(id0, v0, Ok(editpad_core::EncodeNotice::default())),
    );

    assert_eq!(app.active_tab, 1, "链应切到下一个置脏页");
    assert!(app.pending_close, "关窗意图尚未完成，标记该保留");
    assert!(
        app.busy,
        "未命名页必须弹另存为对话框接管本链，不能既不推进也不留提示"
    );
}

#[test]
fn save_and_close_chain_voids_pending_flag_when_guard_blocks() {
    let dir = scratch_dir("close-chain-guard");
    let (pa, pb) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&pa, "a").unwrap();
    std::fs::write(&pb, "b").unwrap();
    let mut app = Editpad::default();
    app.settings.enable_snapshots = false;
    dispatch(&mut app, Message::FileDropped(pa.clone()));
    let s1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s1,
            Ok((
                editpad_core::Document::from_str("a"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::FileDropped(pb.clone()));
    let s2 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s2,
            Ok((
                editpad_core::Document::from_str("b"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 页 0 置脏（它的落盘回报由下面手工构造），页 1 真敲一个字
    app.tabs[0].dirty = true;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    // 页 1 的磁盘被外部改写 → P63 守卫必须拦下这一页的落盘
    std::fs::write(&pb, "externally replaced").unwrap();
    let (v0, id0) = (app.tabs[0].version, app.tabs[0].id);

    app.pending_close = true;
    dispatch(
        &mut app,
        Message::Saved(id0, v0, Ok(editpad_core::EncodeNotice::default())),
    );

    assert_eq!(app.active_tab, 1, "链切到了页 1");
    assert_eq!(
        app.external_change,
        prompt_ids(&app, &[1]),
        "守卫应把覆写裁决交给外部改动提示条"
    );
    assert!(!app.busy, "拦截不是进入保存流程");
    assert!(
        !app.pending_close,
        "守卫拦下时关窗标记必须作废——否则下一次 Ctrl+S 成功即突然关窗"
    );
}

/// 一次性跳转/选中意图只能由**它所属的那次装载**兑现：结算时按路径核对，
/// A 的意图不许落到后来打开的 B 上。
#[test]
fn stale_goto_intent_does_not_apply_to_another_file() {
    let mut app = loaded_txt_app();
    let other = PathBuf::from("C:/doc/other.txt");
    app.pending_link_goto = Some((other.clone(), 5));
    app.pending_fif_goto = Some((other, 3, 2, 2));

    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/b.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("b1\nb2\nb3\nb4\nb5\nb6\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    let ed = app.cur_handle.borrow();
    assert_eq!(ed.cursor.line, 0, "A 的跳行不许落到 B 上");
    assert!(ed.ordered_selection().is_none(), "A 的选中不许落到 B 上");
}

/// P215：busy 期间的 Ctrl+点击既不该静默失效，更不该把行号「存」给
/// 下一次装载。
///
/// 旧顺序是无条件写 `pending_link_goto` 再 `request_open`，而后者在 busy
/// 下直接 `Task::none()` 返回：用户点完什么都没发生（无提示、无打开），
/// 那个行号却一直留在状态里，等**下一次任意一次装载**结算时被消费，把
/// 无关文档的光标/滚动打到第 N 行。
#[test]
fn link_click_while_busy_opens_nothing_and_banks_no_goto() {
    let dir = scratch_dir("p215-link-busy");
    let (inflight, target) = (dir.join("inflight.txt"), dir.join("target.txt"));
    std::fs::write(&inflight, "1\n2\n3\n").unwrap();
    std::fs::write(&target, "t\n").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(inflight.clone()));
    let s1 = app.job_seq;
    assert!(
        app.busy && app.active_load.is_some(),
        "夹具：应有一次在途加载未结算"
    );

    dispatch(
        &mut app,
        Message::LinkClicked(crate::editor::LinkTarget::File {
            path: target.clone(),
            line: Some(7),
        }),
    );
    assert!(app.pending_link_goto.is_none(), "busy 时不得登记跳转意图");
    assert_eq!(app.job_seq, s1, "busy 时不得再登记第二个加载任务");
    assert!(
        !app.status.is_empty(),
        "点击被守卫挡下必须留一句提示，不能静默吞掉"
    );

    // 在途那次装载结算：不得顺手把 7 兑现到它自己的页上
    dispatch(
        &mut app,
        Message::Loaded(
            s1,
            Ok((
                editpad_core::Document::from_str("1\n2\n3\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    let ed = app.tabs[app.active_tab].editor.borrow();
    assert_eq!(
        ed.cursor.line, 0,
        "无关文档的光标不得被陈旧跳转意图打跑（旧实现在这里会跳到末行）"
    );
}

#[test]
fn link_goto_applies_to_the_tab_that_received_the_file() {
    let dir = scratch_dir("link-goto-bg-tab");
    let (first, target) = (dir.join("first.txt"), dir.join("t.txt"));
    std::fs::write(&first, "x\n").unwrap();
    std::fs::write(&target, "a\nb\nc\nd\ne\n").unwrap();
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(first));
    let s0 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s0,
            Ok((
                editpad_core::Document::from_str("x\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    dispatch(
        &mut app,
        Message::LinkClicked(crate::editor::LinkTarget::File {
            path: target.clone(),
            line: Some(4),
        }),
    );
    let landing = app
        .active_load
        .as_ref()
        .map(|j| j.tab_id)
        .expect("链接目标应已登记加载任务");
    // 加载在途期间用户切回页 0：结算时活动页 ≠ 接收文件的那一页
    dispatch(&mut app, Message::SwitchTab(0));
    let s1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s1,
            Ok((
                editpad_core::Document::from_str("a\nb\nc\nd\ne\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    assert!(app.pending_link_goto.is_none(), "一次性消费");
    let landed_tab = app
        .tabs
        .iter()
        .position(|t| t.id == landing)
        .expect("目标页应仍在");
    assert_eq!(
        app.tabs[landed_tab].editor.borrow().cursor.line,
        3,
        "跳行必须落在接收该文件的页上"
    );
    assert_eq!(
        app.tabs[0].editor.borrow().cursor.line,
        0,
        "活动页不是接收页时不得被误跳"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn confirm_save_and_close_chains_through_all_dirty_pages() {
    // P147 回归：ASK（非快照直退）模式「保存并关闭」曾只存活动页即
    // 关窗，后台置脏页未存改动无声丢失。现逐页链式存完才关窗。
    let mut app = Editpad::default();
    app.settings.enable_snapshots = false; // session_restore_allowed=false → 走逐页链
    dispatch(&mut app, Message::Edit(EditOp::InsertText("A".into())));
    app.tabs[0].path = Some(PathBuf::from("C:/w/a.txt"));
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("B".into())));
    app.tabs[1].path = Some(PathBuf::from("C:/w/b.txt"));
    let (v0, id0) = (app.tabs[0].version, app.tabs[0].id);

    dispatch(&mut app, Message::ConfirmSaveAndClose);
    assert!(app.pending_close && app.busy);

    // 页0 的保存回报到达：仍有置脏页 → 切到页1 继续存
    dispatch(
        &mut app,
        Message::Saved(id0, v0, Ok(editpad_core::EncodeNotice::default())),
    );
    assert_eq!(app.active_tab, 1, "应切到下一个置脏页继续存");
    assert!(app.pending_close, "关窗意图必须保持到全部存完");
    assert!(!app.tabs[0].dirty);

    // 页1 的保存回报到达：无置脏页 → 消费关窗意图
    let (v1, id1) = (app.tabs[1].version, app.tabs[1].id);
    dispatch(
        &mut app,
        Message::Saved(id1, v1, Ok(editpad_core::EncodeNotice::default())),
    );
    assert!(!app.pending_close, "全部存完后消费关窗意图");
    assert!(!app.tabs[1].dirty);
}

#[test]
fn tick_stream_emits_periodic_message() {
    // P149：节拍订阅桥接语义——桥接线程睡满间隔后经 async channel
    // 投递，首拍按间隔到达（此前 Task 睡眠链占用执行器 worker 整段
    // 睡眠时长，四条链常驻占死 2~3 个 worker）。
    // P210 起改用 Monitor 作探针：转发轮询那条流现在刻意**不产空拍**
    // （见下方 pending_open_stream_* 两条用例），已经不是「周期性出声」
    // 的代表样本了。
    let mut stream = std::pin::pin!(crate::update::tick_stream(
        &crate::update::TickKind::Monitor,
    ));
    let first = block_on(stream.as_mut().next());
    assert!(
        matches!(first, Some(Message::MonitorTick)),
        "首拍应产出节拍消息，实际 {first:?}"
    );
}

/// P210（O-7②）：转发轮询的空拍**不得产出消息**。
///
/// 修前每 400ms 无条件一条 `PendingOpenTick`，每条消息 = 一次全窗
/// tiny-skia 重绘 ≈ 2.5 次/秒的常驻开销（而握手目录绝大多数时候是空的），
/// 且「读目录 → rename 抢占 → 读 → 删」四步跑在 UI 线程上。
///
/// P212 起取货函数由订阅身份注入，故本用例**一次都不碰真实实例目录**
/// （真机若开着另一个 Editpad 实例，往 %APPDATA 写批次文件会被它抢走，
/// 既脏了用户会话也让用例互斥不掉）。判据不用耗时：先起流、跨过 ≥7 拍，
/// 再单趟抽缓冲——空拍若发过消息，此刻必然已在缓冲里（容量 1）。
#[test]
fn pending_open_stream_stays_silent_while_nothing_arrived() {
    use iced::futures::task::{noop_waker, Context};
    use std::task::Poll;
    use std::time::{Duration, Instant};
    let key = crate::update::PendingOpenPoll {
        interval_ms: 20,
        poll: || Vec::new(),
    };
    let mut stream = std::pin::pin!(crate::update::pending_open_stream(&key));
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    // ⚠️ 必须先 poll 一次：`stream::channel` 的建流闭包（含拉起桥接线程）
    // 到**首次 poll** 才执行。漏了这一步，下面睡的是「还没开始的线程」，
    // 用例空转恒绿——本条第一次就写成那样，靠「拆掉守卫看会不会转红」
    // 才抓出来。
    let started = iced::futures::Stream::poll_next(stream.as_mut(), &mut cx);
    assert!(matches!(started, Poll::Pending), "刚建流时不该有产出");
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(150) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let polled = iced::futures::Stream::poll_next(stream.as_mut(), &mut cx);
    assert!(
        matches!(polled, Poll::Pending),
        "取货函数一直空时，跑满 150ms（≥7 拍）也不该发一条消息，实际 {polled:?}"
    );
}

/// P212：与上一条对偶——**到货必须发声**。只测「空拍不发声」不够，
/// 「整条流永不产出」的错误实现能同时骗过那一条。
#[test]
fn pending_open_stream_delivers_arrived_paths() {
    use iced::futures::task::{noop_waker, Context};
    use std::task::Poll;
    use std::time::{Duration, Instant};
    let key = crate::update::PendingOpenPoll {
        interval_ms: 20,
        poll: || vec![PathBuf::from("C:/p212/a.txt")],
    };
    let mut stream = std::pin::pin!(crate::update::pending_open_stream(&key));
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    let _ = iced::futures::Stream::poll_next(stream.as_mut(), &mut cx); // 起线程
    let start = Instant::now();
    loop {
        if let Poll::Ready(Some(msg)) = iced::futures::Stream::poll_next(stream.as_mut(), &mut cx) {
            match msg {
                Message::PendingOpenPaths(p) => assert_eq!(
                    p,
                    vec![PathBuf::from("C:/p212/a.txt")],
                    "取到的路径必须原样带在消息里"
                ),
                other => panic!("应产出 PendingOpenPaths，实际 {other:?}"),
            }
            break;
        }
        assert!(
            start.elapsed() < Duration::from_millis(3000),
            "取货函数一直有货，3 秒内必须出声"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// P210：busy 期间到货的转发路径改存暂存位，不混进 `pending_cli`。
/// 转发路径此刻已经从磁盘抢走、无处重试；单独暂存让它的排空点与 CLI 队列
/// 分开，统一由 `update` 尾部那一个钩子驱动（R-19）。旧实现靠「busy 时干脆
/// 不读盘」回避，读盘挪到桥接线程后改暂存，下一拍（400ms）自愈合。
#[test]
fn pending_open_paths_stash_while_busy_and_merge_in_order_when_idle() {
    let mut app = Editpad::default();
    app.busy = true;
    dispatch(
        &mut app,
        Message::PendingOpenPaths(vec![PathBuf::from("C:/pf/a.txt")]),
    );
    assert!(
        app.pending_cli.is_empty(),
        "busy 时不得混进 CLI 队列（会被取消分支连带作废）"
    );
    assert_eq!(app.pending_open_stash, vec![PathBuf::from("C:/pf/a.txt")]);

    // 不忙后的下一拍：暂存按原顺序并入，再走既有的串行续排
    app.busy = false;
    dispatch(
        &mut app,
        Message::PendingOpenPaths(vec![PathBuf::from("C:/pf/b.txt")]),
    );
    assert!(app.pending_open_stash.is_empty(), "暂存应已并入并清空");
    assert_eq!(
        app.active_load.as_ref().map(|j| j.path.clone()),
        Some(PathBuf::from("C:/pf/a.txt")),
        "先到的路径先加载"
    );
    assert_eq!(
        app.pending_cli,
        VecDeque::from(vec![PathBuf::from("C:/pf/b.txt")]),
        "余下按原顺序排队"
    );
}

/// P354：忙时到货的单实例批次，**没有第二批次也必须被打开**。
///
/// 上一轮扫描量出来的形状：`PendingOpenPaths` 是"到货通知"（P210 起空拍**一条
/// 消息都不发**），而暂存那段注释写着"节拍每 400ms 再来一次，自愈合"——那句
/// 与机制不符（本仓第 4 次）。磁盘上的批次早已被桥接线程 rename 抢走，
/// 没有第二次到货就永远没人再驱动它：用户双击要打开的文件**静默丢失**。
/// 上面那条既有用例是靠**再投一条** `PendingOpenPaths` 才让 a.txt 被并走的，
/// 所以它恰好掩盖了这一格。
#[test]
fn a_stashed_pending_open_opens_without_a_second_arrival() {
    let mut app = Editpad::default();
    // 场景：打开/另存为对话框在途（busy），第二实例把用户双击的文件转发进来
    app.busy = true;
    dispatch(
        &mut app,
        Message::PendingOpenPaths(vec![PathBuf::from("C:/pf/a.txt")]),
    );
    assert_eq!(app.pending_open_stash, vec![PathBuf::from("C:/pf/a.txt")]);
    assert!(app.active_load.is_none(), "busy 期间不许起装载");
    assert!(
        app.pending_cli.is_empty(),
        "也不许混进 CLI 队列（取消分支会连带作废整条队列）"
    );

    // 对话框取消＝busy 归零；此后再没有任何到货通知。
    // ⚠️ 别把这一步断成 `!app.busy`：批次被接上之后 busy 会因**这次真的开始装载**
    // 而重新为真，那正是本用例要的结果。自证落在「装载作业指向的就是那一批路径」。
    dispatch(&mut app, Message::FileChosen(None));
    assert!(
        app.pending_open_stash.is_empty(),
        "批次不许继续躺在暂存里——路径已从磁盘抢走，不会有人再送来"
    );
    assert_eq!(
        app.active_load.as_ref().map(|j| j.path.clone()),
        Some(PathBuf::from("C:/pf/a.txt")),
        "用户双击的那个文件必须真的开始打开"
    );
}

/// P210：抢占读取内核的首批用例。P148 那段「rename 原子抢占 + 读后即删」
/// 守着的是「用户双击的文件会不会被静默吞掉」，此前**一条用例都没有**。
#[test]
fn pending_open_claim_reads_and_removes_each_batch() {
    let dir = scratch_dir("p210-claim");
    // 两批（pid 命名，P148 的并发口径）+ 一堆非批次名
    std::fs::write(
        dir.join("pending_open.111.txt"),
        "C:/a.txt\n  C:/b.txt  \n\n",
    )
    .unwrap();
    std::fs::write(dir.join("pending_open.222.txt"), "C:/c.txt").unwrap();
    std::fs::write(dir.join("session.toml"), "C:/noise.txt").unwrap();
    std::fs::write(dir.join("pending_open.333.bak"), "C:/noise2.txt").unwrap();

    let mut got = crate::single_instance::take_pending_open_in(&dir);
    got.sort();
    assert_eq!(
        got,
        vec![
            PathBuf::from("C:/a.txt"),
            PathBuf::from("C:/b.txt"),
            PathBuf::from("C:/c.txt")
        ],
        "批次路径应逐行取出（两端空白与空行剔除），非批次名不得认领"
    );
    // 取后即删：同目录再取必须是空表——这正是「空拍不发消息」的判据源
    assert!(
        crate::single_instance::take_pending_open_in(&dir).is_empty(),
        "批次文件应已被认领并删除，且噪音文件不得被吞"
    );
    assert!(dir.join("session.toml").exists(), "非批次文件一律不碰");
    let _ = std::fs::remove_dir_all(&dir);
}

/// P210：上一轮认领后崩溃留下的 `.taking-` 半途文件，下一轮照常读（P148
/// 注释里承诺的自愈路径）。它同样匹配 `pending_open.*.txt`，靠的是命名
/// 前缀而非运气——本用例把这条承诺钉住。
#[test]
fn pending_open_claim_recovers_leftover_taking_file() {
    let dir = scratch_dir("p210-taking");
    std::fs::write(dir.join("pending_open.taking-999.txt"), "C:/x.txt").unwrap();
    assert_eq!(
        crate::single_instance::take_pending_open_in(&dir),
        vec![PathBuf::from("C:/x.txt")],
        "半途文件应被下一轮认领"
    );
    assert!(
        crate::single_instance::take_pending_open_in(&dir).is_empty(),
        "认领后不留残骸"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// M7：抢到之后**读失败**的那一半。改前顺序＝rename 抢占 → `read_to_string`
/// 失败当空串 → 照旧 `remove_file` ⇒ 用户双击转发的整批文件永久失踪、零提示。
/// 而且残骸若停在认领名上（本机这一格：`remove_file` 对目录恒失败），此后每一轮
/// `rename(新批次 → 同一个认领名)` 都失败 ⇒ 本会话的转发通道被一次读失败**焊死**。
#[test]
fn an_unreadable_batch_is_retried_and_never_swallows_the_channel() {
    let dir = scratch_dir("m7-unreadable");
    // 读失败的确定性注入＝把批次路径占成**目录**（不能用"占着句柄"那一招：
    // std 的 File::open 带 FILE_SHARE_DELETE，在 Windows 上挡不住删除）
    let stray = dir.join("pending_open.555.txt");
    std::fs::create_dir(&stray).unwrap();
    std::fs::write(stray.join("keep"), "非空目录 ⇒ remove 也必失败").unwrap();

    assert!(
        crate::single_instance::take_pending_open_in(&dir).is_empty(),
        "夹具自证：这一拍确实读不出来"
    );

    // 用户此刻再双击一个文件转发过来：下一拍必须照常取得到
    std::fs::write(dir.join("pending_open.777.txt"), "C:/m7/next.txt").unwrap();
    assert_eq!(
        crate::single_instance::take_pending_open_in(&dir),
        vec![PathBuf::from("C:/m7/next.txt")],
        "一次读失败之后，本会话后续转发的文件仍必须打得开（改前：认领名被残骸占着 ⇒ 空表）"
    );
    assert!(
        stray.is_dir(),
        "读不出来的那一条要回到**自己的名字**下等待重试＝它是待认领的账，不是垃圾；\
         改前它被改名成认领残骸，路径就此失踪"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// M7 的读取侧另一半：`fs::write` **不是原子的**，第二实例写一半崩溃会让批次文件
/// 尾部只剩半截多字节序列，而 `read_to_string` 对这种内容整份报错 ⇒ 改前一行坏码
/// 带走整批（三个双击的文件一起没）。现在按字节读、lossy 解码：好行照常取出，
/// 坏行那一条变成打不开的路径由装载侧如实报错，不再牵连其余。
#[test]
fn a_torn_batch_file_still_yields_its_intact_lines() {
    let dir = scratch_dir("m7-torn");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"C:/m7/good.txt\n");
    bytes.extend_from_slice(b"C:/\xF7\xBF\xBFbroken.txt\n"); // 非法 UTF-8 续字节
    bytes.extend_from_slice(b"C:/m7/last.txt\n");
    std::fs::write(dir.join("pending_open.888.txt"), &bytes).unwrap();

    let mut got = crate::single_instance::take_pending_open_in(&dir);
    got.sort();
    assert!(
        got.contains(&PathBuf::from("C:/m7/good.txt"))
            && got.contains(&PathBuf::from("C:/m7/last.txt")),
        "整批不许因为一行解码失败就全丢，实得 {got:?}"
    );
    assert!(
        !dir.join("pending_open.888.txt").exists(),
        "读成功（含 lossy）之后照常删除，不留残骸"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A4：批次读取成功后若 `remove_file` 失败（杀软/占用/磁盘抖动；无头测试用
/// 删除注入确定复现），认领残骸仍以 `pending_open.*.txt` 留在目录里。它已经
/// 投递过一次，下一拍绝不能再被当成新批次重复打开；同时这条删不掉的旧残骸
/// 不能占住认领名额，把后来真正的新批次挡在门外。
#[test]
fn a_batch_left_behind_after_failed_remove_is_not_delivered_again_and_does_not_block_new_ones() {
    let dir = scratch_dir("pending-failed-remove");
    std::fs::write(dir.join("pending_open.444.txt"), "C:/ro/once.txt\n").unwrap();
    let deny_remove = |_: &Path| -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "注入：读取成功但删除失败",
        ))
    };

    let first = crate::single_instance::take_pending_open_in_with_cleanup(
        &dir,
        deny_remove,
        |from: &Path, to: &Path| std::fs::rename(from, to),
    );
    // 残骸仍在时连续再取一轮：不应重复投递。
    let second = crate::single_instance::take_pending_open_in_with_cleanup(
        &dir,
        deny_remove,
        |from: &Path, to: &Path| std::fs::rename(from, to),
    );
    // 随后真的来了新批次，同样删除失败也要能取到它，不被旧残骸挡住。
    std::fs::write(dir.join("pending_open.555.txt"), "C:/ro/second.txt\n").unwrap();
    let third = crate::single_instance::take_pending_open_in_with_cleanup(
        &dir,
        deny_remove,
        |from: &Path, to: &Path| std::fs::rename(from, to),
    );
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        first,
        vec![PathBuf::from("C:/ro/once.txt")],
        "夹具自证：第一轮批次必须能读出并投递"
    );
    assert!(
        second.is_empty(),
        "读成功但删不掉的残骸不得下一轮重复投递成重复页签；实得 {second:?}"
    );
    assert_eq!(
        third,
        vec![PathBuf::from("C:/ro/second.txt")],
        "删不掉的旧残骸不得占住认领名而挡住后续新批次；实得 {third:?}"
    );
}

/// 最坏情形：读取成功后 remove 与改名清理**都失败**。已投递的认领残骸必须靠
/// 进程内「已投递路径」兜底跳过，而且认领名必须是每批唯一的，否则新批次仍会
/// 因目标名被占而永远取不到。
#[test]
fn failed_remove_and_retire_skip_delivered_leftovers_and_new_batches_use_fresh_claims() {
    let dir = scratch_dir("pending-failed-retire");
    std::fs::write(dir.join("pending_open.666.txt"), "C:/ro/once.txt\n").unwrap();
    let deny_remove = |_: &Path| -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "注入：删除失败",
        ))
    };
    let deny_retire = |_: &Path, _: &Path| -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "注入：改名清理也失败",
        ))
    };

    let first =
        crate::single_instance::take_pending_open_in_with_cleanup(&dir, deny_remove, deny_retire);
    let second =
        crate::single_instance::take_pending_open_in_with_cleanup(&dir, deny_remove, deny_retire);
    std::fs::write(dir.join("pending_open.777.txt"), "C:/ro/second.txt\n").unwrap();
    let third =
        crate::single_instance::take_pending_open_in_with_cleanup(&dir, deny_remove, deny_retire);
    let lingering = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("pending_open.") && name.ends_with(".txt")
        })
        .count();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(first, vec![PathBuf::from("C:/ro/once.txt")]);
    assert!(
        lingering >= 1,
        "夹具自证：清理失败后认领残骸确实留在目录里；实得 {lingering} 个"
    );
    assert!(
        second.is_empty(),
        "清理全失败时已投递残骸仍不得下一轮重复投递；实得 {second:?}"
    );
    assert_eq!(
        third,
        vec![PathBuf::from("C:/ro/second.txt")],
        "旧残骸不匹配当前进程的已投递名单也必须让新批次用新认领名送达；实得 {third:?}"
    );
}

/// 转发批次里的**相对路径**必须按发送方的工作目录锚成绝对路径。
///
/// `editpad a.txt` 是帮助里写明的用法；可已运行实例的 CWD 是它自己启动时的
/// 目录，与敲命令的那个终端无关。原样转发 `a.txt`，接收方会按自己的 CWD 去
/// 取——另一个目录里正好同名就开了错的文件，没有则装载失败，两种都让用户
/// 怀疑「我明明敲的是这个」。绝对路径（含 `\\?\`、非 Unicode 名）不再改写。
#[test]
fn forwarded_relative_paths_are_anchored_to_the_sender_working_directory() {
    let dir = scratch_dir("m7-forward-relative");
    let cwd = std::env::current_dir().expect("测试进程必须有工作目录");
    let absolute = cwd.join("m7-abs.txt");
    assert!(absolute.is_absolute(), "夹具自证：这一条本来就是绝对路径");

    let files = vec![PathBuf::from("m7-rel.txt"), absolute.clone()];
    assert!(
        crate::single_instance::forward_pending_open_in(&dir, &files),
        "批次文件应写出成功"
    );

    let batch = std::fs::read_dir(&dir)
        .expect("批次目录可读")
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("pending_open."))
        .expect("应留下一个待取批次文件");
    let content = std::fs::read_to_string(batch.path()).expect("批次是文本");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(lines.len(), files.len(), "一行一个路径");
    assert_eq!(
        PathBuf::from(lines[0]),
        cwd.join("m7-rel.txt"),
        "相对路径没锚到发送方 CWD——接收方会在自己的目录里找同名文件"
    );
    assert_eq!(PathBuf::from(lines[1]), absolute, "绝对路径必须原样转发");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 握手文件写到一半失败（磁盘满、配额/IO 错误）：绝不能让半截内容以正式
/// `pending_open.<pid>.txt` 名字暴露给接收端。接收端会把它当完整批次解析，
/// 已写下的第一条可能还能打开，但被截断的末条会变成坏路径，用户以为转发的
/// 文件丢了。生产者必须只写进筛选不认的临时件，成功后才原子改名。
#[test]
fn a_failed_partial_handshake_write_exposes_no_pending_batch() {
    let dir = scratch_dir("forward-partial-write");
    let files = vec![
        PathBuf::from("C:/partial/first.txt"),
        PathBuf::from("C:/partial/second.txt"),
    ];
    let mut partially_wrote = 0usize;
    let ok = crate::single_instance::forward_pending_open_with_writer(
        &dir,
        &files,
        |path: &Path, bytes: &[u8]| {
            let split = (bytes.len() / 2).max(1);
            std::fs::write(path, &bytes[..split])?;
            partially_wrote = split;
            Err(std::io::Error::other("注入：写到一半磁盘失败"))
        },
    );
    let leftovers: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let received = crate::single_instance::take_pending_open_in(&dir);
    let _ = std::fs::remove_dir_all(&dir);

    assert!(!ok, "写入失败必须如实返回 false");
    assert!(partially_wrote > 0, "夹具自证：失败前确实落下了半截字节");
    assert!(
        received.is_empty(),
        "写到一半的握手不得被当作正常批次接收；实得 {received:?}，目录残留 {leftovers:?}"
    );
    assert!(
        !leftovers
            .iter()
            .any(|n| n.starts_with("pending_open.") && n.ends_with(".txt")),
        "半截内容不得占用正式批次名；残留 {leftovers:?}"
    );
    assert!(
        !leftovers.iter().any(|n| n.ends_with(".tmp")),
        "失败后必须清理临时件；残留 {leftovers:?}"
    );
}

/// 主实例自己那条腿：`editpad notes.txt`（帮助里写明的用法）打开后，页路径
/// 必须已经锚成绝对路径。
///
/// 改前实测两段后果：①`tab.path` 原样存着 `notes.txt`，而「在文件中查找」的
/// 默认目录取 `path.parent()` —— 裸文件名的 parent 是**空串**，`walk_files`
/// 对空目录 `read_dir` 失败 ⇒ 扫描 0 个文件、界面报「无匹配」；②身份键：相对
/// 路径的页与 FIF 扫出的绝对路径对不上，批量替换会把这页正在编辑的文件也
/// 写盘（它本该被「已打开页」挡掉）。根因是锚定只做在第二实例转发那条腿上
/// （见上一条用例），主实例自己的装载漏斗没有。
#[test]
fn opening_a_relative_path_anchors_the_page_path_to_the_working_directory() {
    let cwd = std::env::current_dir().expect("测试进程必须有工作目录");
    let rel = PathBuf::from("m7-relative-anchor.txt");
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(rel.clone()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("x"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    let path = app.tab().path.clone().expect("夹具：页已加载并带路径");
    assert!(path.is_absolute(), "页路径必须锚成绝对路径，实得 {path:?}");
    assert_eq!(path, cwd.join(&rel), "锚点必须是进程工作目录");

    // 后果那一半：FIF 的默认目录不再是被 `parent()` 截出来的空串
    dispatch(&mut app, Message::FindInFilesToggled);
    assert_eq!(
        app.fif_dir.as_deref(),
        Some(cwd.as_path()),
        "FIF 默认目录必须是这一页所在的真实目录"
    );
}

/// P345 夹具：走到「〔保存并关闭〕已落盘成功，但期间用户又编辑了一笔 ⇒
/// 页没关掉、仍置脏」这一步，返回 `(app, 文件路径, 落盘时刻的版本)`。
///
/// 无头 `dispatch` 不执行 Task，所以磁盘由本夹具代写＝模型化那次成功落盘
/// （写的是**调度时刻**的内容，与真实线程一致）。这一步之后 `file_stamp`
/// 与 `encoding_label` 该不该跟着磁盘走，就是下面两条用例的判据。
///
/// 编码偏好在落盘前置成 GBK：这样标签那一半也有真实形状可断（否则标签
/// 本来就等于目标编码，改了也不动）。
fn close_chain_survivor(tag: &str) -> (Editpad, PathBuf, u64) {
    let (mut app, path) = loaded_real_file_app(tag);
    app.tabs[0].save_encoding = Some(editpad_core::SaveEncoding::Gbk);
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tid = app.tabs[0].id;
    let scheduled_version = app.tab().version;
    let scheduled_text = app.cur_handle.borrow().doc.to_text();

    dispatch(&mut app, Message::CloseTabSave(0));
    assert!(app.busy, "夹具：写盘应在途");
    assert_eq!(app.pending_close_tab, Some(tid), "夹具：应已登记待关页");

    // 页仍是活动页，用户照常打字 ⇒ 版本推进
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));
    assert_ne!(
        app.tab().version,
        scheduled_version,
        "夹具：回报必须赶不上这次编辑"
    );

    std::fs::write(&path, &scheduled_text).unwrap();
    dispatch(&mut app, Message::TabSaved(tid, scheduled_version, Ok(())));
    assert_eq!(app.tabs.len(), 1, "版本不符 → 取消自动关闭，页留着");
    assert!(app.tab().dirty, "留着必须保持置脏");
    assert!(!app.busy, "回报已收口");
    (app, path, scheduled_version)
}

#[test]
fn own_close_chain_write_is_not_an_external_change_for_the_next_save() {
    // P50/P63 那条口径（自家落盘之后按磁盘现状重记戳）在 `Saved` 臂上有
    // session.rs 的用例守着；兄弟臂 `TabSaved` 漏了这一步 ⇒ 页留着时，
    // 下一次 Ctrl+S 把自己那次写盘当成「文件被外部修改」拦下来，让用户
    // 去裁决一个自己造成的冲突
    let (mut app, _path, _) = close_chain_survivor("p345-stamp");

    dispatch(&mut app, Message::SaveRequested);

    assert_eq!(
        app.external_change, None,
        "自家那次落盘不得触发外部修改提示条"
    );
    assert!(app.busy, "应真的起了一次写盘，实际状态 {:?}", app.status);
}

#[test]
fn own_close_chain_write_moves_the_encoding_label_to_the_disk_truth() {
    // 同一处漏口的另一半：状态栏标签的口径是「磁盘上真实的编码」（P271），
    // 与本页是否仍置脏无关。漏了这一步，标签停在载入时刻的 UTF-8 而文件
    // 已是 GBK ⇒ 下一次改编码时 `transcode_notice` 拿错的 prev_label 比
    let (app, _path, _) = close_chain_survivor("p345-label");

    assert_eq!(
        app.tabs[0].encoding_label, "GBK",
        "标签应跟上磁盘上真实的编码"
    );
}

/// 预览里**一个 Markdown 块＝一个折行的富文本节点**。
///
/// 病在形状：改前每个块排成 `row![]`，块内**每个样式段是一个独立 text 控件**
/// ——同一句话在树里是 5 个兄弟节点（实测 `317.6x19.5` 一行 ×3 个兄弟），后面的
/// 段被前面的段挤掉宽度、整块恒一行高，长文直接横向跑出窗口（预览没有横向滚动）。
///
/// 三条断言各盯一头：① 块数＝节点数（形状）；② 有一段高 > 30（真的按词折行）；
/// ③ 同篇在 600px 窄窗比 1280px 更高（折行由可用宽决定，不是写死的）。
#[test]
fn markdown_preview_lays_one_block_as_one_wrapped_paragraph() {
    fn md_app(text: &str) -> Editpad {
        let mut app = Editpad::default();
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from("C:/x/notes.md")),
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
        dispatch(&mut app, Message::PreviewToggled);
        assert!(app.preview_visible, ".md 页应能开预览");
        app
    }
    // 预览正文那一横带：只数**右半**（预览栏）——分栏后左半的正文面节点也在这条
    // 横带里；滚动区的三层壳与菜单/标签条都在 y=56.6 之上，状态栏贴在窗口底部
    // （y≈775）⇒ 65..760 之间只剩块本身
    let blocks = |app: &Editpad, width: f32| -> Vec<iced::Rectangle> {
        ViewTree::layout(app, iced::Size::new(width, 800.0)).find_all(|b| {
            b.x > width * 0.5 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 1.0
        })
    };

    let doc = format!(
        "## 小节 **粗** 收尾\n\n前文 {} **粗** 尾文 {} 结束\n\n- 列表项 `代码` 尾巴\n",
        "字".repeat(40),
        "字".repeat(40)
    );
    let app = md_app(&doc);
    let wide = blocks(&app, 1280.0);
    assert_eq!(
        wide.len(),
        3,
        "右半预览里三块文档应排成三个节点（一块一节点）；实际 {wide:?}——\
         空＝预览不在右半（分栏形状变了），多于 3＝每段样式各是一个兄弟控件（改前形状）"
    );
    let tallest = wide.iter().map(|b| b.height).fold(0.0f32, f32::max);
    let widest = wide.iter().map(|b| b.width).fold(0.0f32, f32::max);
    assert!(
        tallest > 30.0,
        "最长那块没折行（各块高度 {:?}）",
        wide.iter().map(|b| b.height).collect::<Vec<_>>()
    );
    assert!(
        widest <= 1280.0,
        "块宽 {widest} 越过视口：文本正横向跑出窗口"
    );

    let narrow = blocks(&app, 600.0);
    let narrow_tallest = narrow.iter().map(|b| b.height).fold(0.0f32, f32::max);
    assert!(
        narrow_tallest > tallest,
        "窄窗没把同一段折得更高：600px 是 {narrow_tallest}，1280px 是 {tallest}"
    );
}

/// 硬换行在预览里**真的折行**：同一份字，行尾两个空格那版比软换行那版高出两行。
///
/// 光断「解析出来的文本里有 `\n`」不够——`Rich` 里那个 `\n` 得真被排版层折成一行行，
/// 用户在预览里才看得见。读数用块的高度，并先钉住对照组只有一行高，否则比高度是空的。
#[test]
fn markdown_preview_renders_hard_line_breaks_as_breaks() {
    fn md_app(text: &str) -> Editpad {
        let mut app = Editpad::default();
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from("C:/x/notes.md")),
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
        dispatch(&mut app, Message::PreviewToggled);
        assert!(app.preview_visible, ".md 页应能开预览");
        app
    }
    let block_height = |text: &str| -> f32 {
        let app = md_app(text);
        let nodes = ViewTree::layout(&app, iced::Size::new(1280.0, 800.0)).find_all(|b| {
            b.x > 640.0 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 1.0
        });
        assert_eq!(nodes.len(), 1, "一段文档只该有一个块节点：{nodes:?}");
        nodes[0].height
    };

    let soft = block_height("短句一\n短句二\n短句三\n");
    assert!(
        soft < 30.0,
        "对照组本身就该是一行高，否则比高度没有意义：{soft}"
    );
    let hard = block_height("短句一  \n短句二  \n短句三\n");
    assert!(
        hard > soft * 2.0,
        "行尾两个空格没在预览里折出行：软换行 {soft}，硬换行 {hard}"
    );
    let via_br = block_height("短句一<br>短句二<br>短句三\n");
    assert!(
        via_br > soft * 2.0,
        "`<br>` 没在预览里折出行：软换行 {soft}，`<br>` 那版 {via_br}"
    );
}

/// Markdown 页按回车＝**接住列表**，普通文本页一个字都不变。
///
/// 走生产消息路（`Message::Edit(EditOp::Enter)`，与 `hotkeys.rs` 那把 Enter 同一个 op），
/// 所以这条盯的是「语法名 ⇒ 换回车行为」那一格接线；编辑器级用例（`enter_markdown_*`）
/// 只测判据怎么落到文档上，接不上这格线也照样绿。
#[test]
fn enter_on_a_markdown_page_continues_the_list() {
    fn app_with(path: &str, text: &str) -> Editpad {
        let mut app = Editpad::default();
        dispatch(&mut app, Message::FileDropped(PathBuf::from(path)));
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
        dispatch(
            &mut app,
            Message::Edit(EditOp::Motion(Motion::DocEnd, false)),
        );
        app
    }
    let text_of = |app: &Editpad| app.cur_handle.borrow().doc.to_text();

    let mut md = app_with("C:/x/notes.md", "- 甲");
    dispatch(&mut md, Message::Edit(EditOp::Enter));
    assert_eq!(text_of(&md), "- 甲\n- ", ".md 页的回车该接住列表");
    dispatch(&mut md, Message::Edit(EditOp::Enter));
    assert_eq!(text_of(&md), "- 甲\n\n", "空项上再回车＝退出列表");

    let mut txt = app_with("C:/x/notes.txt", "- 甲");
    dispatch(&mut txt, Message::Edit(EditOp::Enter));
    assert_eq!(text_of(&txt), "- 甲\n", "非 .md 页的回车行为一字不变");
}

/// 包／解行内标记的**接线**：`.md` 页落进文档，`.txt` 页一个字都不改、只给一句状态栏
/// （与回车接列表、开预览同口径＝现量语法名）。
///
/// 走生产消息路（`Message::Edit(EditOp::MarkdownWrap(..))`，与 `hotkeys.rs` 里那把
/// Ctrl+B 同一个 op），所以这条盯的是 `apply_edit` 那格闸门＋分发；编辑器级用例
/// （`wrap_bold_marks_the_selection_then_unties_it`）直接调 `wrap_selection`，
/// 把这格线摘掉也照样绿。
#[test]
fn markdown_wrap_reaches_the_document_only_on_markdown_pages() {
    fn app_with(path: &str, text: &str) -> Editpad {
        let mut app = Editpad::default();
        dispatch(&mut app, Message::FileDropped(PathBuf::from(path)));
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
        dispatch(
            &mut app,
            Message::Edit(EditOp::Motion(Motion::DocEnd, false)),
        );
        app
    }
    let text_of = |app: &Editpad| app.cur_handle.borrow().doc.to_text();

    let mut md = app_with("C:/x/notes.md", "是重点的");
    dispatch(&mut md, Message::Edit(EditOp::SelectAll));
    dispatch(
        &mut md,
        Message::Edit(EditOp::MarkdownWrap(
            editpad_core::markdown::MdInlineMarker::Bold,
        )),
    );
    assert_eq!(text_of(&md), "**是重点的**", ".md 页的包裹该落进文档");

    let mut txt = app_with("C:/x/notes.txt", "是重点的");
    dispatch(&mut txt, Message::Edit(EditOp::SelectAll));
    dispatch(
        &mut txt,
        Message::Edit(EditOp::MarkdownWrap(
            editpad_core::markdown::MdInlineMarker::Bold,
        )),
    );
    assert_eq!(text_of(&txt), "是重点的", "非 .md 页不往纯文本里塞字面记号");
    assert!(
        txt.status.contains("仅支持 Markdown"),
        "被闸门挡下要有话可看：{:?}",
        txt.status
    );
}

/// `.md` 页按 Ctrl+Q＝一个字都不动＋一句状态栏（第 315 轮 C6：改前它落进前缀表的
/// `_ => "//"`，Markdown 根本没有行注释）。有前缀的语法（Python）同一条消息照样加 `# `。
///
/// 走生产消息路（`Message::Edit(EditOp::ToggleLineComment)`，与 `hotkeys.rs` 里那把
/// Ctrl+Q 同一个 op）：编辑器级用例直接调 `toggle_line_comment`，把消息层那句提示
/// 摘掉也照样绿，这条盯的就是「拒收要有话可看」那一格。
#[test]
fn line_comment_on_a_markdown_page_is_refused_with_a_message() {
    fn app_with(path: &str, text: &str) -> Editpad {
        let mut app = Editpad::default();
        dispatch(&mut app, Message::FileDropped(PathBuf::from(path)));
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
    let text_of = |app: &Editpad| app.cur_handle.borrow().doc.to_text();

    let mut md = app_with("C:/x/notes.md", "正文");
    dispatch(&mut md, Message::Edit(EditOp::ToggleLineComment));
    assert_eq!(text_of(&md), "正文", "Markdown 没有行注释前缀");
    assert!(
        md.status.contains("没有行注释"),
        "拒收要看得见：{:?}",
        md.status
    );

    let mut py = app_with("C:/x/tool.py", "x = 1");
    dispatch(&mut py, Message::Edit(EditOp::ToggleLineComment));
    assert_eq!(text_of(&py), "# x = 1", "有前缀的语法行为一字不变");
}

/// 脚注在预览里落两格——正文里一个上标标记、文末一块注脚区，定义行本身不留正文。
///
/// 读数（现量的形状）＝右栏矩形：一段＋注脚区那列＋每条注脚一行 ⇒ 一条注脚 3 个、
/// 三条注脚 5 个，且注脚那列的高度随条数长（单行高的 3 倍）。改前那条定义行被
/// **引用式链接的收集器**吃掉：注脚正文整篇不见，剩下的高度读数根本没有第二行。
#[test]
fn markdown_preview_renders_footnote_markers_and_the_notes_block() {
    fn preview_nodes(text: &str) -> Vec<iced::Rectangle> {
        let mut app = Editpad::default();
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from("C:/x/notes.md")),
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
        dispatch(&mut app, Message::PreviewToggled);
        let tree = ViewTree::layout(&app, iced::Size::new(1280.0, 800.0));
        tree.find_all(|b| {
            b.x > 640.0 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 1.0
        })
    }

    let control = preview_nodes("正文一句\n");
    assert_eq!(control.len(), 1, "一段正文一个节点：{control:?}");
    let unit = control[0].height;

    let one = preview_nodes("正文一句[^1]\n\n[^1]: 注脚正文\n");
    assert_eq!(
        one.len(),
        3,
        "段落＋注脚区那列＋一条注脚行＝三个节点（定义行不该再多留一个）：{one:?}"
    );
    assert!(one[1].y > one[0].y, "注脚区排在正文之后：{one:?}");

    let three = preview_nodes("甲[^a] 乙[^b]\n\n[^a]: 注 A\n[^b]: 注 B\n[^c]: 没人引用\n");
    assert_eq!(three.len(), 5, "三条注脚都该画出来：{three:?}");
    let tallest = three.iter().map(|r| r.height).fold(0.0f32, f32::max);
    assert!(
        tallest >= unit * 3.0,
        "注脚那列没随条数长高（单行 {unit}，最高块 {tallest}）：{three:?}"
    );
}

/// 列表项的续行在预览里**还是同一个项目符号**：改前续行掉出列表＝符号一行、下面
/// 多一段没有符号的正文，用户看到的是"列表断了"。
///
/// 这里断的是渲染层的两格——块节点**只有一个**（并回同一项 ⇒ 一个 `Rich`），
/// 且项内那个硬换行真的折出第二行（高度 >2 倍单行）。先钉住对照组只有一行高。
#[test]
fn markdown_preview_keeps_a_multi_line_list_item_in_one_block() {
    fn preview_nodes(text: &str) -> Vec<iced::Rectangle> {
        let mut app = Editpad::default();
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from("C:/x/notes.md")),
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
        dispatch(&mut app, Message::PreviewToggled);
        let tree = ViewTree::layout(&app, iced::Size::new(1280.0, 800.0));
        tree.find_all(|b| {
            b.x > 640.0 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 1.0
        })
    }

    let single = preview_nodes("- 甲\n");
    assert_eq!(single.len(), 1, "一行项只该有一个块节点：{single:?}");
    assert!(
        single[0].height < 30.0,
        "对照组本身就该是一行高，否则比高度没有意义：{}",
        single[0].height
    );

    let wrapped = preview_nodes("- 甲  \n  乙\n");
    assert_eq!(
        wrapped.len(),
        1,
        "续行跑出列表了＝多出一个没有项目符号的段落节点：{wrapped:?}"
    );
    assert!(
        wrapped[0].height >= single[0].height * 2.0,
        "项内的硬换行没折出第二行：单行 {}，续行 {}",
        single[0].height,
        wrapped[0].height
    );
}

/// 引用块内部现在是**块**：`> - 甲`／`> - 乙` 在预览里各占一行、各带自己的引用条＋列表项，
/// 不再是一行 `▌ - 甲 - 乙` 的记号原文。
///
/// 读数用两个相对量（不钉死节点数，免得套容器的层数骗人）：①列表那份的节点数**多于**
/// 纯引用那份；②两行列表项的纵向跨度 ≥ 一行高（并成一行就没有这个跨度）。
/// ⚠️ 「画出来的是 • 还是 - 」这一格矩形读数数不出＝已登记眼验项。
#[test]
fn markdown_preview_renders_blocks_inside_a_quote() {
    fn preview_nodes(text: &str) -> Vec<iced::Rectangle> {
        let mut app = Editpad::default();
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from("C:/x/notes.md")),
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
        dispatch(&mut app, Message::PreviewToggled);
        let tree = ViewTree::layout(&app, iced::Size::new(1280.0, 800.0));
        tree.find_all(|b| {
            b.x > 640.0 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 1.0
        })
    }

    let plain = preview_nodes("> 一句话\n");
    let listed = preview_nodes("> - 甲\n> - 乙\n");
    assert!(
        listed.len() > plain.len(),
        "引用里的两个列表项没各自成块：纯引用 {plain:?}／列表 {listed:?}"
    );
    let top = listed.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
    let bottom = listed.iter().map(|r| r.y).fold(0.0f32, f32::max);
    let unit = plain[0].height;
    assert!(
        bottom - top >= unit,
        "两行列表项排在了同一行上（跨度 {:.1}，单行 {unit}）：{listed:?}",
        bottom - top
    );

    // 懒续行（第二行不写 `>`）不该在引用外面另起一段：节点数与"只有一行引用"时相同
    let plain_quote = preview_nodes("> 一段引用\n");
    let lazy = preview_nodes("> 一段引用\n继续挂在引用里\n");
    assert_eq!(
        lazy.len(),
        plain_quote.len(),
        "引用后面的懒续行掉出引用了＝多出一段游离正文：单行 {plain_quote:?}／懒续行 {lazy:?}"
    );
}

/// 开预览＝**分栏**，不是把正文整块换掉：左半正文仍在场（可继续编辑），右半是预览。
///
/// 改前 `view/mod.rs` 那句 `if preview_visible && is_markdown { 预览 } else { 正文 }`
/// 让预览一开，编辑面就从树里消失——"边写边看"这条最常用的手势根本不存在。
#[test]
fn markdown_preview_shares_the_window_with_the_editable_body() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/x/a.md")));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("# 标题\n\n正文一段\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, ".md 页应能开预览");

    let (editor, preview) = {
        let ui = ViewTree::layout(&app, iced::Size::new(1280.0, 800.0));
        let editor = ui
            .find(|b| {
                b.x < 10.0 && b.y > 40.0 && b.height > 200.0 && (300.0..700.0).contains(&b.width)
            })
            .unwrap_or_else(|| panic!("预览开态下左半应仍有正文面；\n{}", ui.dump()));
        let preview = ui
            .find(|b| b.x > 600.0 && b.y > 40.0 && b.height > 200.0 && b.width > 300.0)
            .unwrap_or_else(|| panic!("右半应是预览栏；\n{}", ui.dump()));
        (editor, preview)
    };
    assert!(editor.x < preview.x, "正文应在左半、预览在右半");
    assert!(
        preview.x + preview.width <= 1281.0,
        "预览栏越出窗口：{preview:?}"
    );

    // 分栏之后打字仍落进正文（预览只是旁证，不吃编辑面）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("追加".into())));
    assert!(
        app.cur_handle.borrow().doc.to_text().contains("追加"),
        "预览开态下编辑必须仍落在正文"
    );
}

/// 预览的 widget 树必须**跨帧复用**，不再逐帧重建。
///
/// 病（实测，release／1280×800／只算布局）：预览**关**态 1.1 ms/帧（正文面本来就
/// 虚拟化，与文档大小无关），**开**态 59 → 180 → 600 ms 对应 35 KB／105 KB／353 KB。
/// 原因＝即时模式每帧重建 widget，而 `Rich` 把排好的段落缓存**在 widget 自己身上**
/// ⇒ 重建即丢，每一帧都把整篇重新折字；空闲心跳每秒约 5 帧 ⇒ 353 KB 文档光"开着
/// 预览不动手"就吃掉每秒约 3 秒 CPU。复用之后同一篇的后续帧实测 **0.1～1.0 ms**。
///
/// 尺子用**构建次数**（`md_preview::MD_BUILD_COUNT`，thread_local）而不是毫秒——
/// 耗时读数在忙机器假红、温热假绿，本仓已两次因此把成本契约改成计数／同一性。
#[test]
fn markdown_preview_reuses_its_widget_tree_across_frames() {
    use crate::md_preview::MD_BUILD_COUNT;
    use iced::advanced::layout;
    use iced::advanced::widget::Tree;

    let count = || MD_BUILD_COUNT.with(|c| c.get());
    // 本用例要盯的是"依赖变了必须重建"⇒ 先把节流关掉（窗口 0 ms），
    // 否则它测到的是下一格用例的节流行为。thread_local：用例结束要还原。
    crate::md_preview::MD_SWAP_WINDOW_MS.with(|c| c.set(0));
    let renderer = iced::Renderer::new(iced::Font::MONOSPACE, iced::Pixels(16.0));
    let limits = layout::Limits::new(iced::Size::new(0.0, 0.0), iced::Size::new(1280.0, 800.0));
    // 一帧＝建元素 → 与既有 Tree 对齐（diff）→ 布局。这里**复用同一棵 Tree**，
    // 因为运行时每帧就是这么做的；`ViewTree` 每次 `Tree::new` ⇒ 照不出这一条。
    let frame = |app: &Editpad, tree: &mut Tree| {
        let mut el = app.view();
        el.as_widget_mut().diff(tree);
        el.as_widget_mut().layout(tree, &renderer, &limits);
    };

    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("# 标题\n\n正文一段\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, ".md 页应能开预览");

    let base = count();
    let mut tree = {
        let el = app.view();
        Tree::new(el.as_widget())
    };
    frame(&app, &mut tree);
    assert_eq!(count() - base, 1, "首帧应建一次预览树");

    // 内容未变：连画 5 帧都不许再建
    for _ in 0..5 {
        frame(&app, &mut tree);
    }
    assert_eq!(
        count() - base,
        1,
        "内容没变却仍在重建：预览逐帧重新折整篇字"
    );

    // 内容变了：必须重建（停在旧内容＝用户看得见的错）
    app.cur_handle
        .borrow_mut()
        .insert_str("\n## 新章节\n\n补一段\n");
    frame(&app, &mut tree);
    assert_eq!(count() - base, 2, "内容已变却不重建：预览会停在旧内容");
    crate::md_preview::MD_SWAP_WINDOW_MS.with(|c| c.set(crate::md_preview::MD_PREVIEW_SWAP_MS));
}

/// 连打时预览**换版要节流**。
///
/// P408 的复用只管"内容没变的帧"；内容一变仍要整棵重建（353 KB 实测约 600 ms）
/// ⇒ 左边打字右边预览就每键一卡顿。节流＝一个窗口内继续用旧树（旧树自足：每个
/// span 的文本都已克隆成 owned Fragment，块表被换掉也照样画上一版），停手后由
/// 空闲心跳（每秒约 5 帧）补上最后一版。
///
/// 窗口用 thread_local 旋钮调 0／极大，**不靠 sleep**——耗时与定时读数都会假绿假红。
#[test]
fn markdown_preview_throttles_rebuilds_while_typing() {
    use crate::md_preview::{MD_BUILD_COUNT, MD_PREVIEW_SWAP_MS, MD_SWAP_WINDOW_MS};
    use iced::advanced::layout;
    use iced::advanced::widget::Tree;

    let count = || MD_BUILD_COUNT.with(|c| c.get());
    let renderer = iced::Renderer::new(iced::Font::MONOSPACE, iced::Pixels(16.0));
    let limits = layout::Limits::new(iced::Size::new(0.0, 0.0), iced::Size::new(1280.0, 800.0));
    let frame = |app: &Editpad, tree: &mut Tree| {
        let mut el = app.view();
        el.as_widget_mut().diff(tree);
        el.as_widget_mut().layout(tree, &renderer, &limits);
    };

    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("# 标题\n\n正文一段\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, ".md 页应能开预览");

    let base = count();
    let mut tree = {
        let el = app.view();
        Tree::new(el.as_widget())
    };
    frame(&app, &mut tree);
    assert_eq!(count() - base, 1, "首帧应建一次预览树");

    // 窗口＝永不到期：连打 20 次都不得重建（画的是上一版，但不再每键一卡顿）
    MD_SWAP_WINDOW_MS.with(|c| c.set(u64::MAX));
    for i in 0..20 {
        let line = format!("第{i}行补充内容\n");
        app.cur_handle.borrow_mut().insert_str(&line);
        frame(&app, &mut tree);
    }
    assert_eq!(
        count() - base,
        1,
        "节流窗口内仍在逐次重建：连打就每键一卡顿"
    );

    // 窗口到期＝必须补上最后一版，不许停在陈旧内容
    MD_SWAP_WINDOW_MS.with(|c| c.set(0));
    frame(&app, &mut tree);
    assert_eq!(count() - base, 2, "节流结束却不换版：预览停在旧内容");

    // 还原旋钮：thread_local 会被同线程的下一条用例继承
    MD_SWAP_WINDOW_MS.with(|c| c.set(MD_PREVIEW_SWAP_MS));
}

/// P467＝**右半画的是另一篇文档**：预览树的换版闸门只问"键变了没有＋窗口到期没有"，
/// 而**不知道变了的那一位是页**。解析缓存那一侧早就写着例外（"屏幕上不是这一页 ⇒
/// 不许等窗口，别页的块表一张也不许借"，`view/mod.rs`），树这一侧漏了同一条 ⇒
/// 在节流窗口里切标签页，右边继续显示上一页的正文，要等窗口到期后的下一帧才自愈
/// （而"下一帧"靠的是光标闪烁拍——焦点不在编辑面时可能更久）。
#[test]
fn p467_switching_pages_inside_the_window_still_swaps_the_preview_tree() {
    use crate::md_preview::{MD_BUILD_COUNT, MD_PREVIEW_SWAP_MS, MD_SWAP_WINDOW_MS};
    let count = || MD_BUILD_COUNT.with(|c| c.get());
    let loaded = |app: &mut Editpad, name: &str, text: &str| {
        dispatch(app, Message::FileDropped(PathBuf::from(name)));
        let seq = app.job_seq;
        dispatch(
            app,
            Message::Loaded(
                seq,
                Ok((
                    editpad_core::Document::from_str(text),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
    };

    let mut app = Editpad::default();
    loaded(&mut app, "C:/x/甲.md", "# 甲页\n\n甲页正文一段\n");
    // ⚠️ 夹具坑（第 331 轮记过）：`FileDropped` 会复用"空的净页"而不是新开一页
    // ⇒ 第一页必须先有内容，第二张才真的开出来，所以上面那句不是多余的准备动作。
    loaded(&mut app, "C:/x/乙.md", "# 乙页\n\n乙页正文一段\n");
    assert_eq!(app.tabs.len(), 2, "夹具自证：两页都开着");
    assert_eq!(app.active_tab, 1, "夹具自证：当前在乙页");
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, "夹具自证：预览已开");

    MD_SWAP_WINDOW_MS.with(|c| c.set(0));
    let _ = app.view();
    let base = count();
    assert!(
        base > 0,
        "夹具自证：首帧确实建过预览树（不然下面的差值是空差值）"
    );

    // 窗口＝永不到期：这一帧切页，只有"换了页"这一条能准许重建
    MD_SWAP_WINDOW_MS.with(|c| c.set(u64::MAX));
    dispatch(&mut app, Message::SwitchTab(0));
    let _ = app.view();
    assert_eq!(
        count() - base,
        1,
        "节流窗口里切页却沿用旧树＝把乙页的正文画在甲页的预览里"
    );

    // 反面对照：同一页连着画两帧不许重建（这次修的是"切页要换"，不是"每帧都换"）
    let after = count();
    let _ = app.view();
    assert_eq!(count(), after, "同页连续帧被这次改动带成逐帧重建");

    MD_SWAP_WINDOW_MS.with(|c| c.set(MD_PREVIEW_SWAP_MS));
}

/// 连打时**全篇重解析也要跟着节流走**——不许每键拷一遍全文再重解一遍。
///
/// 上一条用例（`markdown_preview_throttles_rebuilds_while_typing`）只管 widget 树的
/// 换版；解析那一半一直在节流**外面**：缓存键（页 id＋版本＋字节数＋行数）一变就
/// `doc.to_text()` 拷全文 ＋ `parse_markdown` 全量重解（`view/mod.rs` 的预览分支）。
/// 现量＝353 KB 那档每次重解 4.05 ms、410 KB 带重行内标记 6.56 ms
/// （`docs/days/2026-10-12.md:250`），而预览关态一帧才 1.1～2.0 ms ⇒ 左边打字
/// 右边就是每键多付 4～6.6 ms，掉帧正落在这一格。
///
/// 尺子用**次数**（`MD_PARSE_COUNT`，thread_local）不用毫秒——本仓口径：耗时读数
/// 在忙机器假红、温热假绿。窗口旋钮调极大／0，全程不 sleep。
#[test]
fn markdown_preview_reparses_at_most_once_per_typing_burst() {
    use crate::md_preview::{MD_PARSE_COUNT, MD_PREVIEW_SWAP_MS, MD_SWAP_WINDOW_MS};
    use iced::advanced::layout;
    use iced::advanced::widget::Tree;

    let count = || MD_PARSE_COUNT.with(|c| c.get());
    let renderer = iced::Renderer::new(iced::Font::MONOSPACE, iced::Pixels(16.0));
    let limits = layout::Limits::new(iced::Size::new(0.0, 0.0), iced::Size::new(1280.0, 800.0));
    let frame = |app: &Editpad, tree: &mut Tree| {
        let mut el = app.view();
        el.as_widget_mut().diff(tree);
        el.as_widget_mut().layout(tree, &renderer, &limits);
    };
    let cached = |app: &Editpad| -> std::rc::Rc<Vec<editpad_core::markdown::MdBlock>> {
        app.md_preview_cache
            .borrow()
            .first()
            .expect("预览开态走过一次 view() 后应建立解析缓存")
            .1
            .clone()
    };

    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("# 标题\n\n正文一段\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, ".md 页应能开预览");

    // 首帧：建立块表，这一次解析是必须的
    MD_SWAP_WINDOW_MS.with(|c| c.set(u64::MAX));
    let base = count();
    let mut tree = {
        let el = app.view();
        Tree::new(el.as_widget())
    };
    frame(&app, &mut tree);
    assert_eq!(count() - base, 1, "首帧应解析一次");

    // 窗口＝永不到期：连打 30 次都不许再全篇重解析
    for i in 0..30 {
        let line = format!("第{i}行补充内容\n");
        app.cur_handle.borrow_mut().insert_str(&line);
        frame(&app, &mut tree);
    }
    assert_eq!(
        count() - base,
        1,
        "节流窗口内仍在逐键全篇重解析：大文档打字每键多付一遍全文拷贝＋整篇解析"
    );

    // 窗口到期：必须补上**最新一版**——省成本不能以预览陈旧为代价
    MD_SWAP_WINDOW_MS.with(|c| c.set(0));
    frame(&app, &mut tree);
    assert_eq!(count() - base, 2, "节流结束却不重解析：预览会停在旧内容");
    let now = app.cur_handle.borrow().doc.to_text();
    assert_eq!(
        &cached(&app)[..],
        &editpad_core::markdown::parse_markdown(&now)[..],
        "换版后的块表必须对应改动后的正文"
    );
    assert!(
        now.contains("第29行补充内容"),
        "夹具本身没把最后一行打进文档（这条用例就盯不到东西）"
    );

    // 还原旋钮：thread_local 会被同线程的下一条用例继承
    MD_SWAP_WINDOW_MS.with(|c| c.set(MD_PREVIEW_SWAP_MS));
}

/// 节流窗口内**换页**例外：必须立刻重解析，不许把别页的块表画在这一页的预览里。
///
/// 上一条用例省掉的是"同一页还在打字"的重解析——那一格画的是本页的上一版，落后
/// 一个窗口可以接受。换页不是同一回事：键里的页 id 一变，继续用旧块表就是把
/// **另一篇文档**的内容渲在这一页的预览里（内容错，不是延迟）。
#[test]
fn markdown_preview_reparses_immediately_when_switching_tabs() {
    use crate::md_preview::{MD_PARSE_COUNT, MD_PREVIEW_SWAP_MS, MD_SWAP_WINDOW_MS};
    use iced::advanced::layout;
    use iced::advanced::widget::Tree;

    let count = || MD_PARSE_COUNT.with(|c| c.get());
    let renderer = iced::Renderer::new(iced::Font::MONOSPACE, iced::Pixels(16.0));
    let limits = layout::Limits::new(iced::Size::new(0.0, 0.0), iced::Size::new(1280.0, 800.0));
    let frame = |app: &Editpad, tree: &mut Tree| {
        let mut el = app.view();
        el.as_widget_mut().diff(tree);
        el.as_widget_mut().layout(tree, &renderer, &limits);
    };
    let cached = |app: &Editpad| -> Vec<editpad_core::markdown::MdBlock> {
        app.md_preview_cache
            .borrow()
            .first()
            .expect("预览开态走过一次 view() 后应建立解析缓存")
            .1
            .as_ref()
            .clone()
    };
    let text_of = |app: &Editpad, i: usize| app.tabs[i].editor.borrow().doc.to_text();

    let mut app = Editpad::default();
    // 两页 .md：内容一眼能分辨，且都短到不会自己触发别的分支
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/x/a.md")));
    let s1 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s1,
            Ok((
                editpad_core::Document::from_str("# 甲页\n\n只有甲页有的句子。\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/x/b.md")));
    let s2 = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            s2,
            Ok((
                editpad_core::Document::from_str("# 乙页\n\n只有乙页有的句子。\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, ".md 页应能开预览");

    MD_SWAP_WINDOW_MS.with(|c| c.set(u64::MAX));
    let base = count();
    let mut tree = {
        let el = app.view();
        Tree::new(el.as_widget())
    };
    // 乙页（当前页）首帧：解一次
    frame(&app, &mut tree);
    assert_eq!(count() - base, 1, "首帧应解析一次");
    assert_eq!(
        cached(&app),
        editpad_core::markdown::parse_markdown(&app.cur_handle.borrow().doc.to_text()),
        "缓存的块表必须就是当前页（乙页）的解析结果"
    );

    // 切回甲页：窗口还没到期，但**换页了** ⇒ 必须重解析，不许拿乙页的块表画
    dispatch(&mut app, Message::SwitchTab(0));
    frame(&app, &mut tree);
    assert_eq!(
        count() - base,
        2,
        "换页后仍沿用别页的块表：这一格画的是另一篇文档，不是延迟一版"
    );
    assert_eq!(
        cached(&app),
        editpad_core::markdown::parse_markdown(&text_of(&app, 0)),
        "切页后的块表必须对应切过来的那一页"
    );

    // 同页再打字：窗口内照旧不重解析（证明这一笔不是"每次都解"的托辞）
    app.cur_handle.borrow_mut().insert_str("甲页新敲的一行\n");
    frame(&app, &mut tree);
    assert_eq!(
        count() - base,
        2,
        "同页节流窗口内仍逐键重解析：省成本那一格白做了"
    );

    // 切回乙页：它的块表还在槽里 ⇒ 不该再全篇重解析（改前只有一槽，切一次解一次，
    // 来回对照两篇大 .md 就是每切一刀付一遍全文拷贝＋整篇重解）
    dispatch(&mut app, Message::SwitchTab(1));
    frame(&app, &mut tree);
    assert_eq!(
        count() - base,
        2,
        "切回刚看过的页仍重解析：解析缓存只留一槽"
    );
    let back = app.cur_handle.borrow().doc.to_text();
    assert!(
        back.contains("乙页"),
        "夹具自证：这一帧的活动页确实还是乙页"
    );
    assert_eq!(
        cached(&app),
        editpad_core::markdown::parse_markdown(&back),
        "命中缓存给的却不是这一页的块表"
    );

    MD_SWAP_WINDOW_MS.with(|c| c.set(MD_PREVIEW_SWAP_MS));
}

/// 解析缓存的槽数是**上限**不是建议：开第五篇页时最久没用的那一槽要被丢掉，
/// 否则页开多少就存多少份整篇块表（一块表约等于正文那么大）。
#[test]
fn markdown_preview_parse_cache_evicts_beyond_its_slots() {
    use crate::md_preview::{
        MD_PARSE_COUNT, MD_PREVIEW_CACHE_SLOTS, MD_PREVIEW_SWAP_MS, MD_SWAP_WINDOW_MS,
    };
    use iced::advanced::layout;
    use iced::advanced::widget::Tree;

    let count = || MD_PARSE_COUNT.with(|c| c.get());
    let renderer = iced::Renderer::new(iced::Font::MONOSPACE, iced::Pixels(16.0));
    let limits = layout::Limits::new(iced::Size::new(0.0, 0.0), iced::Size::new(1280.0, 800.0));
    let frame = |app: &Editpad, tree: &mut Tree| {
        let mut el = app.view();
        el.as_widget_mut().diff(tree);
        el.as_widget_mut().layout(tree, &renderer, &limits);
    };

    let mut app = Editpad::default();
    // 比槽数多开一页：最久没用那一槽必须被挤出去
    let pages = MD_PREVIEW_CACHE_SLOTS + 1;
    for i in 0..pages {
        if i > 0 {
            dispatch(&mut app, Message::NewTab);
        }
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from(format!("C:/x/p{i}.md"))),
        );
        let seq = app.job_seq;
        dispatch(
            &mut app,
            Message::Loaded(
                seq,
                Ok((
                    editpad_core::Document::from_str(&format!("# 第{i}页\n\n正文{i}\n")),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
    }
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, ".md 页应能开预览");

    MD_SWAP_WINDOW_MS.with(|c| c.set(u64::MAX));
    let mut tree = {
        let el = app.view();
        Tree::new(el.as_widget())
    };
    // 从第 0 页往后逐个切过去：最后一页进来时，最早那一页正好被挤出 4 槽
    for i in 0..pages {
        dispatch(&mut app, Message::SwitchTab(i));
        frame(&app, &mut tree);
    }
    let held = app.md_preview_cache.borrow().len();
    // 两条各盯一个方向：只留一槽＝这一笔没做；超过槽数＝淘汰没截住（页开多少存多少）
    assert!(
        held > 1,
        "解析缓存仍只留一槽：切一次标签页就重解整篇（实际留着 {held} 份）"
    );
    assert_eq!(
        held, MD_PREVIEW_CACHE_SLOTS,
        "开了 {pages} 页却存着 {held} 份整篇块表：淘汰没截住"
    );
    // 第 0 页是最早用的那一个 ⇒ 它已经被挤出去了 ⇒ 回头必须重解一次
    // （这里量的是**增量**：建 Tree 那一帧也已经解过一次，把绝对次数写死会把
    // 夹具的帧序当成判据）
    let before_back = count();
    dispatch(&mut app, Message::SwitchTab(0));
    frame(&app, &mut tree);
    assert_eq!(
        count() - before_back,
        1,
        "被挤掉的那一页回头却不重解析＝缓存把不认识的键当成了命中"
    );

    MD_SWAP_WINDOW_MS.with(|c| c.set(MD_PREVIEW_SWAP_MS));
}
/// 列表记号那两件事**不互相顶掉**：`1. [x] 甲` 在预览里应当是 `1. ☑ 甲`。
///
/// 真窗口眼验抓到改前只剩框、序号没了（`md_preview.rs` 那份 `match (task, order)`
/// 把 `task` 排在了 `order` 前面）。看守落在纯函数这一层（同
/// `markdown_preview_colors_fenced_code_by_language` 直取 `code_block_spans` 的先例）；
/// ⚠️ `build_block` 那一句调用**没有**无头读数——记号活在 `Rich` 的 fragment 里，
/// `ViewTree` 只读得到几何，而块节点的宽度恒等于栏宽（实测 611.5），字少了也不见变窄。
/// ⇒ 这一格改完要开真窗口看（眼验项），别拿宽度造假守卫。
#[test]
fn list_marker_keeps_both_the_number_and_the_box() {
    use crate::md_preview::list_marker;
    assert_eq!(list_marker(None, None), "• ", "无序项＝圆点");
    assert_eq!(
        list_marker(Some(false), None),
        "☐ ",
        "无序任务项＝框顶掉圆点"
    );
    assert_eq!(list_marker(None, Some(3)), "3. ", "有序项＝序号");
    // 本轮修的那两格：序号与框同时在场
    assert_eq!(list_marker(Some(true), Some(1)), "1. ☑ ");
    assert_eq!(list_marker(Some(false), Some(2)), "2. ☐ ");
}

/// 预览额度的算术：`md_preview_fit` 报的是「排得下前几块／已排多少字节／全文多少字节」。
///
/// 第 318 轮现量＝布局约花 0.2 MB／KB 正文（691 KB 的台账开一次预览＝161 MB），
/// 所以"整篇都排"这件事要有一道额度。这一条钉额度的三条边界。
#[test]
fn md_preview_fit_cuts_at_the_budget() {
    use crate::md_preview::md_preview_fit;

    let src: String = (0..40)
        .map(|i| format!("第{i}段是四十来个字的正文用来把块数堆起来而已\n\n"))
        .collect();
    let blocks = editpad_core::markdown::parse_markdown(&src);
    assert_eq!(blocks.len(), 40, "夹具没切成 40 个块：下面的判据就是空转");

    // 额度大到什么都装得下 ⇒ 全排，且"已排"＝"全文"
    let (fit_all, used_all, total) = md_preview_fit(&blocks, usize::MAX);
    assert_eq!(fit_all, 40);
    assert_eq!(used_all, total, "没截断时已排字节该等于全文字节");

    // 全文字节要**过完所有块**才算得出来（提前 break 就会随额度变小）
    let (fit_small, _, total_small) = md_preview_fit(&blocks, 100);
    assert_eq!(
        total_small, total,
        "全文字节随额度变了＝算 total 那一趟提前断了：提示行会报错数"
    );
    assert!(fit_small < fit_all);

    // 额度为 0 也要排**一个**块：整页空白比截断更糟（用户会以为预览坏了）
    let (fit_zero, _, _) = md_preview_fit(&blocks, 0);
    assert_eq!(fit_zero, 1, "额度为 0 时该至少排一块");

    // 正常那一格：**使累计到达额度的那一块也照排** ⇒ 已排字节到达甚至越过额度，
    // 但后面的块不再排。这条正是"巨块不至于把整页顶空"那一条规则（HANDOFF.md 的
    // 第二块自己就 246 KB：不照排到达额度那块，96 KB 额度下预览只剩一个标题）。
    let (fit_mid, used_mid, _) = md_preview_fit(&blocks, 400);
    assert!(
        fit_mid > 1 && fit_mid < 40,
        "额度 400 该切掉一部分：实际排了 {fit_mid} 块"
    );
    assert!(
        used_mid >= 400,
        "到达额度的那一块该照排（已排 {used_mid} 却没到达额度 400＝规则退回成'超额度就丢块'）"
    );
}

/// 额度**落在建树那一圈**：额度小的时候不该把每个块都折一遍，
/// 而且末尾要多出一行"预览到此为止"。
///
/// 两把尺子：`MD_BLOCK_BUILDS`（真正建了几个块）与预览列的节点数（块＋那一行提示）。
/// P454：预览只解析**前缀**——大文档不再整篇物化 + 整篇解析（第 412 轮量：
/// 10 MB 档 release 227 ms，前缀后 16.7 ms）；小文档逐字不变；前缀解析出来的
/// **前 fit 块**必须与整篇解析逐块相同（否则"省时间"就变成"改内容"）。
#[test]
fn markdown_preview_parses_only_a_prefix_of_a_large_document() {
    use crate::md_preview::{
        md_preview_fit, md_preview_source, md_preview_source_cap, MD_PREVIEW_TEXT_BUDGET,
    };
    let unit = "## 标题\n\n这是一段正文，用来把字数堆起来。\n\n";
    let big: String = unit.repeat(20_000);
    let doc = editpad_core::Document::from_str(&big);
    let cap = md_preview_source_cap();
    let pref = md_preview_source(&doc, cap);
    assert!(
        pref.len() <= cap + 8,
        "前缀超过上限：{} > {cap}",
        pref.len()
    );
    assert!(
        pref.len() * 4 >= cap * 3,
        "前缀截得太狠：{}（上限 {cap}）",
        pref.len()
    );
    // 小文档：逐字不变（零行为变更）
    let small = "## 小\n\n正文\n";
    let small_doc = editpad_core::Document::from_str(small);
    assert_eq!(md_preview_source(&small_doc, cap), small.to_owned());
    // 前 fit 块必须与整篇解析逐块相同，截断位置也一样
    let full = editpad_core::markdown::parse_markdown(&big);
    let prefix_blocks = editpad_core::markdown::parse_markdown(&pref);
    let (fit_full, ..) = md_preview_fit(&full, MD_PREVIEW_TEXT_BUDGET);
    let (fit_pref, ..) = md_preview_fit(&prefix_blocks, MD_PREVIEW_TEXT_BUDGET);
    assert_eq!(fit_full, fit_pref, "截断块数必须一致");
    assert!(fit_full > 100, "夹具该排出上百块（实得 {fit_full}）");
    for i in 0..fit_full {
        assert_eq!(full[i], prefix_blocks[i], "第 {i} 块不同");
    }
}

/// P454：截断提示里的两个数各有来源——`{A}` = 额度内真排的正文，`{B}` = 本档
/// 磁盘字节数（前缀解析之后不能再用块表总和）。
#[test]
fn markdown_preview_note_reports_the_document_size() {
    use crate::md_preview::md_preview_trunc_note;
    let s = md_preview_trunc_note("已排 {A}／本档 {B}", 96 * 1024, 5 * 1024 * 1024);
    assert!(
        s.contains("96 KB") && s.contains("5120 KB"),
        "两个数没各就各位：{s}"
    );
    let empty = md_preview_trunc_note("没有占位符", 1, 2);
    assert_eq!(empty, "没有占位符");
}

/// 额度用 `MD_PREVIEW_BUDGET_BYTES` 旋钮调小，不造 100 KB 夹具（同 `MD_SWAP_WINDOW_MS` 的口径）。
#[test]
fn markdown_preview_stops_at_its_text_budget() {
    use crate::md_preview::{
        MD_BLOCK_BUILDS, MD_PREVIEW_BUDGET_BYTES, MD_PREVIEW_SWAP_MS, MD_PREVIEW_TEXT_BUDGET,
        MD_SWAP_WINDOW_MS,
    };
    use iced::advanced::layout;
    use iced::advanced::widget::Tree;

    let src: String = (0..12)
        .map(|i| format!("第{i}段是四十来个字的正文用来把块数堆起来而已\n\n"))
        .collect();
    let blocks = editpad_core::markdown::parse_markdown(&src);
    assert_eq!(blocks.len(), 12, "夹具该切成 12 块");

    MD_SWAP_WINDOW_MS.with(|c| c.set(0));
    let renderer = iced::Renderer::new(iced::Font::MONOSPACE, iced::Pixels(16.0));
    let limits = layout::Limits::new(iced::Size::new(0.0, 0.0), iced::Size::new(1280.0, 800.0));

    // 一个额度一档：新建一个 app（缓存与树都是每页自己的，不共用）
    let one = |budget: usize| -> (usize, usize) {
        MD_PREVIEW_BUDGET_BYTES.with(|c| c.set(budget));
        let base = MD_BLOCK_BUILDS.with(|c| c.get());
        let mut app = Editpad::default();
        dispatch(
            &mut app,
            Message::FileDropped(PathBuf::from("C:/x/budget.md")),
        );
        let seq = app.job_seq;
        dispatch(
            &mut app,
            Message::Loaded(
                seq,
                Ok((
                    editpad_core::Document::from_str(&src),
                    String::new(),
                    "UTF-8".to_owned(),
                )),
            ),
        );
        dispatch(&mut app, Message::PreviewToggled);
        let mut tree = {
            let el = app.view();
            Tree::new(el.as_widget())
        };
        let mut el = app.view();
        el.as_widget_mut().diff(&mut tree);
        el.as_widget_mut().layout(&mut tree, &renderer, &limits);
        let builds = MD_BLOCK_BUILDS.with(|c| c.get()) - base;
        let vt = ViewTree::layout(&app, iced::Size::new(1280.0, 800.0));
        let nodes = vt.find_all(|b| {
            b.x > 640.0 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 1.0
        });
        MD_PREVIEW_BUDGET_BYTES.with(|c| c.set(MD_PREVIEW_TEXT_BUDGET));
        (builds, nodes.len())
    };

    // 对照档：额度比这份文档大得多 ⇒ 全排、也没有提示行
    let (builds_all, nodes_all) = one(usize::MAX);
    assert_eq!(builds_all, 12, "额度够就该把 12 块全建出来");
    assert_eq!(nodes_all, 12, "没截断就不该多出行提示：{nodes_all}");

    // 截断档：300 字节只够几块 ⇒ 建的块少于 12，且末尾多一行提示
    let (builds_cut, nodes_cut) = one(300);
    assert!(
        builds_cut > 0 && builds_cut < 12,
        "额度 300 该切掉一部分块：实际建了 {builds_cut} 个"
    );
    assert_eq!(
        nodes_cut,
        builds_cut + 1,
        "预览里该是「{builds_cut} 个块 ＋ 一行截断提示」：实际 {nodes_cut} 个节点"
    );

    MD_SWAP_WINDOW_MS.with(|c| c.set(MD_PREVIEW_SWAP_MS));
}
/// 预览里的代码块**按围栏语言上色**（认不出就走素色），并且整块仍是等宽族。
#[test]
fn markdown_preview_colors_fenced_code_by_language() {
    use crate::editor::LinkTarget;
    use crate::md_preview::{code_block_spans, MdColorBudget};
    use iced::widget::text::Span as TextSpan;

    let lines: Vec<String> = vec![
        "fn main() {".into(),
        "    let x: u32 = 42;".into(),
        "}".into(),
    ];
    let colors = |spans: &[TextSpan<'static, LinkTarget>]| -> usize {
        let mut seen: Vec<iced::Color> = Vec::new();
        for s in spans {
            if let Some(c) = s.color {
                if !seen.contains(&c) {
                    seen.push(c);
                }
            }
        }
        seen.len()
    };

    let rust = code_block_spans(
        &lines,
        Some("rs"),
        iced::Font::MONOSPACE,
        false,
        &MdColorBudget::default(),
    );
    assert!(!rust.is_empty(), "代码块不该排成空段");
    assert!(
        colors(&rust) >= 2,
        "```rs 的代码块没上色（{} 种颜色）——预览里代码与正文无异",
        colors(&rust)
    );
    // 认不出的语言 ⇒ 整块素色，而不是猜一门语言来误导
    let unknown = code_block_spans(
        &lines,
        Some("not-a-language"),
        iced::Font::MONOSPACE,
        false,
        &MdColorBudget::default(),
    );
    assert_eq!(colors(&unknown), 1, "认不出的语言应该只有一个颜色");
    // 深浅两档都要给得出颜色（写死浅色字面量那一族的旧病）
    let dark = code_block_spans(
        &lines,
        Some("rs"),
        iced::Font::MONOSPACE,
        true,
        &MdColorBudget::default(),
    );
    assert!(colors(&dark) >= 2, "深色档没上色");
    assert_ne!(colors(&dark), 0);
    // 2026-10-16 档1：围栏查表搬进 core 后，**别名表那批**在围栏里也走得到了。
    // 改前这里自写一套「扩展名 + 首字母大写的名」，`toml`/`dockerfile` 查不到别名、
    // `shell` 对不上大小写敏感的真名 ⇒ 这些块整块素色。
    for (token, lines) in [
        (
            "toml",
            vec!["[package]".to_string(), "name = \"x\"".to_string()],
        ),
        (
            "dockerfile",
            vec!["FROM alpine:3.19".to_string(), "RUN echo 1".to_string()],
        ),
        (
            "shell",
            vec!["set -eu".to_string(), "echo \"$HOME\"".to_string()],
        ),
    ] {
        let spans = code_block_spans(
            &lines,
            Some(token),
            iced::Font::MONOSPACE,
            false,
            &MdColorBudget::default(),
        );
        assert!(
            colors(&spans) >= 2,
            "```{token} 的代码块没上色（{} 种颜色）",
            colors(&spans)
        );
    }
    // 代码恒等宽族（P406 口径：正文族随设置，代码不跟着变成比例字体）
    for s in &rust {
        let f = s.font.expect("代码段必须显式带字体");
        assert_eq!(
            f.family,
            iced::Font::MONOSPACE.family,
            "代码块里混进了非等宽族"
        );
    }
}

/// 预览里的**裸 URL** 也点得动：粘一行 `https://…` 就能打开，不用自己补 `<>`。
///
/// 这条盯的是「core 认出裸 URL ⇒ span 带 link ⇒ `md_link_target` 给可点目标 ⇒ 点击产出
/// `LinkClicked`」整条线；core 那笔只断到 span 为止，视图树这边此前没人用裸 URL 点过一次。
#[test]
fn markdown_preview_bare_url_is_clickable() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("看 https://e.io/a 吧\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible);

    let mut ui = ViewTree::layout_default(&app);
    let block = ui
        .find(|b| b.x > 600.0 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 100.0)
        .expect("应能找到右半的预览段落");
    let mut messages = Vec::new();
    // 「看 」两个字符之后的那截就是 URL 本体；落点估不准就多试几个像素
    for dx in [26.0f32, 36.0, 46.0, 56.0, 66.0, 76.0] {
        let at = iced::Point::new(block.x + dx, block.y + block.height / 2.0);
        ui.send(
            iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: at }),
            at,
        );
        ui.send(
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
            at,
        );
        messages = ui.send(
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                iced::mouse::Button::Left,
            )),
            at,
        );
        if messages
            .iter()
            .any(|m| matches!(m, Message::LinkClicked(_)))
        {
            break;
        }
    }
    assert_eq!(
        messages.iter().find_map(|m| match m {
            Message::LinkClicked(t) => Some(t.clone()),
            _ => None,
        }),
        Some(crate::editor::LinkTarget::Url("https://e.io/a".to_owned())),
        "点裸 URL 应产出 LinkClicked(Url(..))；实际消息 {messages:?}，段落 {block:?}"
    );
}
/// 代码块上色**不许丢字、不许重字，空行也要占一行**。
///
/// run 之间可能有缝隙（不同 token 之间未覆盖的字符），所以这里是**按列对齐**取色：
/// 每个字符恰好看一次，颜色来自覆盖它的 run，没有 run 就用正文字色。
#[test]
fn markdown_preview_code_spans_keep_every_character() {
    use crate::md_preview::{code_block_spans, MdColorBudget};

    let joined =
        |spans: &[iced::widget::text::Span<'static, crate::editor::LinkTarget>]| -> String {
            spans.iter().map(|s| s.text.as_ref()).collect()
        };
    let lines: Vec<String> = vec![
        "let s = \"a b\";".into(),
        String::new(),
        "  // 注释 → arrow".into(),
    ];
    let expect: String = lines.iter().map(|l| format!("{l}\n")).collect();
    for lang in [Some("rs"), Some("not-a-language"), None] {
        let got = joined(&code_block_spans(
            &lines,
            lang,
            iced::Font::MONOSPACE,
            false,
            &MdColorBudget::default(),
        ));
        assert_eq!(
            got, expect,
            "语言 {lang:?} 档的文本必须逐字一致（含空行的那个换行）"
        );
    }
}

/// 着色额度：一次建树只允许 `MD_COLOR_LINE_BUDGET` 行进 syntect，额度用尽的块整块素色。
///
/// 这条盯的是实测到的成本：3000 行的 ```rs 块精确上色要 596 ms 一帧，同块素色 2.4 ms。
#[test]
fn markdown_preview_color_budget_bounds_the_work() {
    use crate::md_preview::{code_block_spans, MdColorBudget};
    let line = |i: usize| format!("    let v{i}: u32 = {i}; // 注释");
    let lines: Vec<String> = (0..12).map(line).collect();
    let plain = [0u8; 0].to_vec();
    let _ = plain;
    let colors = |spans: &[iced::widget::text::Span<'static, crate::editor::LinkTarget>]| -> usize {
        let mut seen: Vec<iced::Color> = Vec::new();
        for s in spans {
            if let Some(c) = s.color {
                if !seen.contains(&c) {
                    seen.push(c);
                }
            }
        }
        seen.len()
    };

    // 额度够：正常上色（多种颜色）
    let full = MdColorBudget::default();
    assert!(
        colors(&code_block_spans(
            &lines,
            Some("rs"),
            iced::Font::MONOSPACE,
            false,
            &full
        )) >= 2
    );
    assert_eq!(
        full.0.get(),
        MdColorBudget::default().0.get() - 12,
        "12 行该领走 12 行额度"
    );

    // 额度只够 3 行：仍然上出色来（前 3 行），且额度被吃光
    let tiny = MdColorBudget(std::cell::Cell::new(3));
    let spans = code_block_spans(&lines, Some("rs"), iced::Font::MONOSPACE, false, &tiny);
    assert!(colors(&spans) >= 2, "额度内的行应仍上色");
    assert_eq!(tiny.0.get(), 0, "额度该被领干");
    // 额度为 0 的下一块：整块素色（一种颜色），但**文本一字不少**
    let joined: String = spans.iter().map(|s| s.text.as_ref()).collect();
    let zero = MdColorBudget(std::cell::Cell::new(0));
    let plain_spans = code_block_spans(&lines, Some("rs"), iced::Font::MONOSPACE, false, &zero);
    assert_eq!(colors(&plain_spans), 1, "额度用尽后不该再进 syntect");
    let joined_plain: String = plain_spans.iter().map(|s| s.text.as_ref()).collect();
    assert_eq!(joined_plain, joined, "素色档必须与上色档逐字相同");
}

/// 着色额度要按**文档顺序**结算：复用的块不重建、也不再领额度，但它屏上
/// 那几行已经着色。旧实现只给重建区间一份满额度 ⇒ 改第二块一个字就让两块
/// 都全色（整篇着色行数顶破上限），而整篇重建（换主题）时第二块又回到半色。
#[test]
fn preview_color_budget_counts_reused_blocks_in_document_order() {
    use crate::md_preview::{
        markdown_preview_element, md_render_stamp, MdBlockCacheSlot, MD_COLOR_LINE_BUDGET,
    };
    let code = |tag: char| {
        let body: String = (0..1000)
            .map(|i| format!("let v{i} = {i}; // {tag}\n"))
            .collect();
        format!("```rs\n{body}```\n\n")
    };
    let first = format!("{}{}", code('a'), code('b'));
    assert_eq!(
        editpad_core::markdown::parse_markdown(&first).len(),
        2,
        "夹具自证：两段代码块"
    );

    let slot = MdBlockCacheSlot::default();
    let stamp = md_render_stamp(16.0, false, None, None, "T", "Copy", 0);
    let geom = crate::md_preview::MdGeometry::default();
    let draw = |src: &str| {
        let blocks = editpad_core::markdown::parse_markdown(src);
        let _ = markdown_preview_element(
            &blocks,
            16.0,
            iced::Font::MONOSPACE,
            iced::Theme::Light,
            None,
            stamp,
            &slot,
            "x",
            src.len(),
            &geom,
            "Copy",
        );
        slot.0
            .borrow()
            .1
            .iter()
            .map(|row| row.2)
            .collect::<Vec<_>>()
    };

    let before = draw(&first);
    assert_eq!(before.len(), 2, "夹具自证：两块都建了树");
    assert_eq!(before[0], 1000, "首块吃掉自己那 1000 行");
    assert_eq!(
        before.iter().sum::<usize>(),
        MD_COLOR_LINE_BUDGET,
        "首建必须把额度吃满：{before:?}"
    );

    // 只改第二块的一个字 ⇒ 按块缓存只重建第二块
    let edited = first.replacen("let v999 = 999; // b", "let v998 = 998; // b", 1);
    assert_ne!(edited, first, "夹具自证：编辑确实落进源码");
    let after = draw(&edited);
    assert_eq!(after[0], 1000, "未改的块照旧复用");
    let total: usize = after.iter().sum();
    assert!(
        total <= MD_COLOR_LINE_BUDGET,
        "复用的块没记账 ⇒ 整篇着色 {total} 行，超上限 {MD_COLOR_LINE_BUDGET}：{after:?}"
    );
    assert_eq!(
        after, before,
        "只改第二块不该改变两块的着色行数（否则换个主题就变样）"
    );
}

/// 换版时**只重建变了的那些块**（P412）。
///
/// 尺子是 `MD_BLOCK_BUILDS`（按块建树的次数）。外层整树缓存只管"内容没变的帧"，
/// 换版那一帧以前总是整棵重建——实测成本随块数走（README×10＝1421 块 133 ms、
/// 1500 个小代码块 347 ms）。现在按内容指纹复用：12 块的文档改一个字，
/// 重建的块数必须是**个位数**，不是 12。
#[test]
fn markdown_preview_rebuilds_only_the_changed_blocks() {
    use crate::md_preview::{MD_BLOCK_BUILDS, MD_SWAP_WINDOW_MS};
    use iced::advanced::layout;
    use iced::advanced::widget::Tree;

    MD_SWAP_WINDOW_MS.with(|c| c.set(0)); // 关掉节流：改动当帧就换版
    let builds = || MD_BLOCK_BUILDS.with(|c| c.get());
    let renderer = iced::Renderer::new(iced::Font::MONOSPACE, iced::Pixels(16.0));
    let limits = layout::Limits::new(iced::Size::new(0.0, 0.0), iced::Size::new(1280.0, 800.0));
    let frame = |app: &Editpad, tree: &mut Tree| {
        let mut el = app.view();
        el.as_widget_mut().diff(tree);
        el.as_widget_mut().layout(tree, &renderer, &limits);
    };

    let src: String = (0..12).map(|i| format!("第{i}段正文内容\n\n")).collect();
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(&src),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible);

    // 计数起点要在**任何 view() 之前**取：`Tree::new` 那一句的 view() 就已经把
    // 首帧的块建完了（起点取晚了会数到 0）。
    let base = builds();
    let mut tree = {
        let el = app.view();
        Tree::new(el.as_widget())
    };
    frame(&app, &mut tree);
    let first = builds() - base;
    assert!(
        (10..=14).contains(&first),
        "首帧应把 12 个块各建一次，实际 {first} 次"
    );

    // 内容没变：再画 5 帧一块都不该重建
    for _ in 0..5 {
        frame(&app, &mut tree);
    }
    assert_eq!(builds() - base, first, "内容未变却在重建块：按块缓存没生效");

    // 改一个字（落进一个块）⇒ 只重建那一个块，不是整篇 12 块
    app.cur_handle.borrow_mut().insert_str("补");
    frame(&app, &mut tree);
    let grew = builds() - base - first;
    assert!(grew >= 1, "改了内容却一个块都没重建：预览会停在旧内容");
    assert!(
        grew <= 3,
        "改一个字重建了 {grew} 个块（整篇 12 块）——按块复用没起作用"
    );
    MD_SWAP_WINDOW_MS.with(|c| c.set(crate::md_preview::MD_PREVIEW_SWAP_MS));
}

/// P468＝**换主题／改字号后预览停在旧色旧号**：按块复用的键只有"块的内容指纹"，
/// 而建树入参里还有字号、明暗（`MdInk` 那一整套色从主题 palette 派生）、字形族、
/// 相对链接的基准目录。外层整树的键（`md_preview_key`）倒是带齐了这些维度 ⇒
/// 换主题那一帧确实重进了 `markdown_preview_element`，可那一层里 12 个块**全部命中旧指纹**、
/// 原样 clone 回来＝重建走了一遍空转，屏幕上还是旧配色旧字号（直到正文改动才自愈）。
#[test]
fn p468_a_theme_change_invalidates_the_per_block_cache() {
    use crate::md_preview::{MD_BLOCK_BUILDS, MD_PREVIEW_SWAP_MS, MD_SWAP_WINDOW_MS};
    MD_SWAP_WINDOW_MS.with(|c| c.set(0)); // 关掉节流：换版当帧就发生
    let builds = || MD_BLOCK_BUILDS.with(|c| c.get());

    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    let src: String = (0..12).map(|i| format!("第{i}段正文内容\n\n")).collect();
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(&src),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible, "夹具自证：预览已开");

    let base = builds();
    let _ = app.view();
    let first = builds() - base;
    assert!(
        (10..=14).contains(&first),
        "夹具自证：首帧建了 {first} 个块"
    );

    // 内容一字没动、只换主题 ⇒ 块树要全部重画（旧色烘在 widget 实例里）
    let mid = builds();
    dispatch(&mut app, Message::ThemeToggled);
    let _ = app.view();
    assert_eq!(
        builds() - mid,
        first,
        "换主题后按块缓存仍全命中＝预览停在旧配色"
    );

    // 反面对照：上下文没变的连续帧不许被这次改动带成逐帧重建（P412 的复用要照旧成立）
    let after = builds();
    let _ = app.view();
    assert_eq!(
        builds(),
        after,
        "同上下文的连续帧被改成逐帧重建＝把成本契约推翻了"
    );

    // 上面那格只证到"明暗"这一维。其余四维（字号／字形族／链接目录／截断文案）
    // 要是不在这张戳里，没有任何用例会红——所以逐维点一次名（本仓"没有独立红点
    // 就不许写进覆盖"的口径，这里直接把它变成有红点）。
    let stamp = |px: f32,
                 dark: bool,
                 fam: Option<&'static str>,
                 dir: Option<std::path::PathBuf>,
                 note: &'static str| {
        crate::md_preview::md_render_stamp(px, dark, fam, dir.as_deref(), note, "Copy", 0)
    };
    let base_s = stamp(16.0, false, None, None, "A");
    assert_ne!(
        stamp(18.0, false, None, None, "A"),
        base_s,
        "字号不进戳＝缩放后停在旧字号"
    );
    assert_ne!(stamp(16.0, true, None, None, "A"), base_s, "明暗不进戳");
    assert_ne!(
        stamp(16.0, false, Some("serif"), None, "A"),
        base_s,
        "字形族不进戳"
    );
    assert_ne!(
        stamp(
            16.0,
            false,
            None,
            Some(std::path::PathBuf::from("C:/y")),
            "A"
        ),
        base_s,
        "目录不进戳＝换目录后相对链接仍指旧页目录"
    );
    assert_ne!(
        stamp(16.0, false, None, None, "B"),
        base_s,
        "文案不进戳＝换语言不重画"
    );
    assert_eq!(
        stamp(16.0, false, None, None, "A"),
        base_s,
        "同组上下文必须同戳，否则复用无意义"
    );

    MD_SWAP_WINDOW_MS.with(|c| c.set(MD_PREVIEW_SWAP_MS));
}

/// 预览里的链接**点下去要成消息**：`Rich` 的 `on_link_click` 接的是
/// `Message::LinkClicked`（与正文链接同一套落点），这条线此前只到"span 上有
/// link 字段"为止，没人从生产视图树点过一次。
#[test]
fn markdown_preview_link_click_publishes_link_clicked() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/x/notes.md")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("看 [文档](https://e.io/a) 吧\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::PreviewToggled);
    assert!(app.preview_visible);

    let mut ui = ViewTree::layout_default(&app);
    // 预览在右半；那一块就是唯一的段落节点
    let block = ui
        .find(|b| b.x > 600.0 && b.y > 65.0 && b.y < 760.0 && b.height > 8.0 && b.width > 100.0)
        .expect("应能找到右半的预览段落");
    // 链接命中要先有 CursorMoved：`Rich` 的 `hovered_link` 只在移动事件里算，
    // 按下/抬起在非移动事件里会被清成 `None`（rich.rs 的 update 就是这么写的）。
    // 真机上鼠标必然先移动过，所以这一步是补事件序列，不是绕产品缺陷。
    // 落点按 CJK 字宽估（每字约 15px，"看 " 之后就是链接本体），估不准就挪一两个
    // 像素再试——这条用例要盯的是"点链接产出消息"这条线，不是字形宽度量。
    let mut messages = Vec::new();
    for dx in [22.0f32, 30.0, 38.0, 46.0, 54.0] {
        let at = iced::Point::new(block.x + dx, block.y + block.height / 2.0);
        ui.send(
            iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: at }),
            at,
        );
        // 按下与抬起**分开发**：`Rich` 在抬起那一帧才 publish，夹具的 `click()`
        // 只回按下那一帧的消息 ⇒ 拿不到就以为线没接上。
        ui.send(
            iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
            at,
        );
        messages = ui.send(
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                iced::mouse::Button::Left,
            )),
            at,
        );
        if messages
            .iter()
            .any(|m| matches!(m, Message::LinkClicked(_)))
        {
            break;
        }
    }
    let hit = messages.iter().find_map(|m| match m {
        Message::LinkClicked(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(
        hit,
        Some(crate::editor::LinkTarget::Url("https://e.io/a".to_owned())),
        "点预览里的链接应产出 LinkClicked(Url(..))；实际消息 {messages:?}，段落 {block:?}"
    );
}

/// 预览链接的落点解析与正文链接同口径：scheme 交系统、路径须存在、锚点不链。
#[test]
fn markdown_link_targets_follow_the_editor_link_rules() {
    use crate::md_preview::md_link_target;
    let dir = std::env::temp_dir();
    let file = dir.join("editpad_md_link_target.txt");
    std::fs::write(&file, "x").unwrap();
    let name = file.file_name().unwrap().to_string_lossy().into_owned();

    assert_eq!(
        md_link_target("https://e.io/a", None),
        Some(crate::editor::LinkTarget::Url("https://e.io/a".into()))
    );
    assert_eq!(
        md_link_target("https://e.io/a#frag", None),
        Some(crate::editor::LinkTarget::Url("https://e.io/a".into()))
    );
    // 相对路径：以文档目录为基准且必须存在
    let hit = md_link_target(&name, Some(dir.as_path()));
    assert!(
        matches!(hit, Some(crate::editor::LinkTarget::File { .. })),
        "存在的相对文件应成链：{name}"
    );
    assert_eq!(
        md_link_target("不存在的文件.png", Some(dir.as_path())),
        None
    );
    // 页内锚点没有滚动定位能力 ⇒ 不成链
    assert_eq!(md_link_target("#章节", Some(dir.as_path())), None);
    let _ = std::fs::remove_file(&file);
}

/// 预览链接的 URL 一侧不许砍掉**查询串**：`[搜](https://e.io/s?q=md)` 点下去浏览器要拿到
/// 带 `?q=md` 的那一个。改前 `md_link_target` 用 `split(['#', '?'])` 把锚点与查询串一起
/// 切掉＝当着用户的面改写他写下的 URL；而编辑器那半（`editor::links`）只剥尾部标点、
/// 查询串一路保留＝同一件事的两把尺。锚点那一刀是既有契约，本轮照旧留。
#[test]
fn markdown_url_links_keep_their_query_string() {
    use crate::md_preview::md_link_target;
    assert_eq!(
        md_link_target("https://e.io/s?q=md", None),
        Some(crate::editor::LinkTarget::Url(
            "https://e.io/s?q=md".to_owned()
        )),
        "改前实得被砍成 https://e.io/s"
    );
    assert_eq!(
        md_link_target("mailto:a@b.c?subject=x", None),
        Some(crate::editor::LinkTarget::Url(
            "mailto:a@b.c?subject=x".to_owned()
        )),
        "mailto 的参数同理"
    );

    // 反面对照一：锚点那一刀照旧（既有契约 `.../a#frag` → `.../a`）
    assert_eq!(
        md_link_target("https://e.io/a#frag", None),
        Some(crate::editor::LinkTarget::Url("https://e.io/a".to_owned()))
    );
    // 反面对照二：查询串与锚点同时在场 ⇒ 切锚点、留查询串
    assert_eq!(
        md_link_target("https://e.io/s?q=md#top", None),
        Some(crate::editor::LinkTarget::Url(
            "https://e.io/s?q=md".to_owned()
        ))
    );

    // 反面对照三：路径那一支里 `?` 之后仍不算文件名（`notes.md?q=1` 的本意是 notes.md）
    let dir = std::env::temp_dir();
    let file = dir.join("editpad_md_link_query.txt");
    std::fs::write(&file, "x").unwrap();
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    let hit = md_link_target(&format!("{name}?q=1"), Some(dir.as_path()));
    assert!(
        matches!(hit, Some(crate::editor::LinkTarget::File { .. })),
        "相对文件的 ? 仍该切掉：{name:?}"
    );
    // 只剩查询串那一格不许变成「当前目录」
    assert_eq!(md_link_target("?q=1", Some(dir.as_path())), None);
    let _ = std::fs::remove_file(&file);
}

/// 进度行只画在属主页：后台恢复/后台页装载不许在用户正看的文档下面
/// 画另一个文件的进度条；标签条用 `⟳` 标记真正在装载的那一页。
#[test]
fn progress_row_only_on_owner_tab() {
    let mut app = Editpad::default();
    // 第 0 页起一次装载，再切到第 1 页：装载目标不再是活动页
    app.register_load_job(PathBuf::from("C:/load/A.txt"), 0, false);
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.active_tab, 1);
    assert!(
        !app.progress_belongs_to_active(),
        "后台页装载时进度行不许画在活动页上"
    );
    assert!(app.tab_is_loading(app.tabs[0].id), "装载页应有 ⟳ 标记");
    assert!(!app.tab_is_loading(app.tabs[1].id), "非装载页不许有标记");

    // 切回装载页：进度行恢复可见
    app.set_active_tab(0);
    assert!(app.progress_belongs_to_active(), "切回属主页后进度行应恢复");
}

/// 取消一次「打开到新页」：清在途状态、删掉本次新建的空占位页、
/// 回到发起前那一页，原页内容逐字不动。
#[test]
fn cancel_load_removes_created_placeholder_and_keeps_original_page() {
    let mut app = loaded_txt_app();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/cancel/a.txt")),
    );
    assert_eq!(app.tabs.len(), 2, "夹具：打开落进新页");
    assert_eq!(app.active_tab, 1, "夹具：打开即聚焦新页");
    assert!(app.active_load.is_some());

    dispatch(&mut app, Message::CancelLoad);

    assert!(app.active_load.is_none(), "取消后不许留着在途任务");
    assert!(!app.busy, "取消后必须解除 busy");
    assert_eq!(app.tabs.len(), 1, "本次新建的空占位页应被移除");
    assert_eq!(app.active_tab, 0, "应回到发起前那一页");
    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "base",
        "原页内容不许被取消动作碰到"
    );
}

/// 复用活动空白页的打开被取消：那一页是用户的，不许删。
#[test]
fn cancel_load_keeps_reused_blank_tab() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/cancel/b.txt")),
    );
    assert_eq!(app.tabs.len(), 1, "夹具：空白页被复用");
    let job = app.active_load.as_ref().expect("夹具：装载在途").id;

    dispatch(&mut app, Message::CancelLoad);

    assert!(app.active_load.is_none());
    assert_eq!(app.tabs.len(), 1, "复用页不许被当成占位页删掉");
    assert!(app.tabs[0].path.is_none(), "这一页仍是无名页");

    // 复用页没有「删占位页」这条顺带清账的路：迟到的结果只能靠
    // 取消时清空 active_load 来挡住，不许写进用户这一页。
    dispatch(
        &mut app,
        Message::Loaded(
            job,
            Ok((
                editpad_core::Document::from_str("late"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(app.tabs[0].path.is_none(), "迟到结果不许归属这一页");
    assert!(
        app.tabs[0].editor.borrow().doc.is_empty(),
        "迟到结果不许写正文"
    );
}

/// 取消后迟到的 `Loaded` 不得再写进任何页（active_load 已空 + 任务号过滤）。
#[test]
fn late_loaded_after_cancel_is_ignored() {
    let mut app = loaded_txt_app();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/cancel/c.txt")),
    );
    let job = app.active_load.as_ref().unwrap().id;

    dispatch(&mut app, Message::CancelLoad);
    dispatch(
        &mut app,
        Message::Loaded(
            job,
            Ok((
                editpad_core::Document::from_str("late"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    assert!(app.active_load.is_none());
    assert_eq!(app.tabs.len(), 1, "迟到的结果不许复活占位页");
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(Path::new("C:/doc/note.txt")),
        "不许把迟到结果写进原页"
    );
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "base");
}

/// 装载中按 Ctrl+W 关掉那一页：先止读并清账，不许留下卡死的 busy。
#[test]
fn closing_the_loading_tab_cancels_it() {
    let mut app = loaded_txt_app();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/cancel/d.txt")),
    );
    assert!(app.active_load.is_some());

    dispatch(&mut app, Message::CloseTabRequest);

    assert!(app.active_load.is_none(), "关掉装载页必须止住那次装载");
    assert!(!app.busy, "关掉装载页后 busy 必须归零");
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "base");
}

/// 打开失败：本次新建的空占位页要移除，别在标签条上留垃圾页。
#[test]
fn failed_open_removes_created_placeholder() {
    let mut app = loaded_txt_app();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/fail/a.txt")),
    );
    assert_eq!(app.tabs.len(), 2, "夹具：打开落进新页");
    let job = app.active_load.as_ref().expect("夹具：装载在途").id;

    dispatch(&mut app, Message::Loaded(job, Err("读不出来".to_owned())));

    assert!(!app.busy, "失败后必须解除 busy");
    assert_eq!(app.tabs.len(), 1, "本次新建的空占位页应被移除");
    assert_eq!(app.active_tab, 0, "应回到原页");
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "base");
    assert!(!app.status.is_empty(), "失败还要有状态栏说明");
}

/// 打开失败但复用的是用户的活动空白页：那一页是用户的，不许删。
#[test]
fn failed_open_keeps_reused_blank_tab() {
    let mut app = Editpad::default();
    let original_id = app.tabs[0].id;
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/fail/b.txt")),
    );
    assert_eq!(app.tabs.len(), 1, "夹具：空白页被复用");
    let job = app.active_load.as_ref().expect("夹具：装载在途").id;

    dispatch(&mut app, Message::Loaded(job, Err("读不出来".to_owned())));

    assert!(!app.busy);
    assert_eq!(app.tabs.len(), 1, "复用页不许被当成占位页删掉");
    assert_eq!(
        app.tabs[0].id, original_id,
        "复用页被删再补一页时 id 会变——这里必须是原来那一页"
    );
    assert!(app.tabs[0].path.is_none());
    assert!(app.tabs[0].editor.borrow().doc.is_empty());
    assert!(!app.status.is_empty(), "失败还要有状态栏说明");
}

/// 打开新建的占位页在标签条上要显示「未命名N」，与 Ctrl+T 一致。
#[test]
fn new_placeholder_shows_untitled_number() {
    let mut app = loaded_txt_app();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/open/c.txt")),
    );
    let placeholder = &app.tabs[app.active_tab];
    assert!(
        placeholder.untitled_num.is_some(),
        "打开新建的占位页必须有未命名编号"
    );
    assert!(
        placeholder
            .display_name_in(editpad_core::Lang::ZhCn)
            .contains('1'),
        "显示名应带编号，实际 {:?}",
        placeholder.display_name_in(editpad_core::Lang::ZhCn)
    );
}

/// 打开完成后焦点回到正文（用户不必先点一下才能打字/上屏中文）。
#[test]
fn loaded_focuses_editor_when_no_field_owns_focus() {
    let mut app = Editpad::default();
    app.cur_handle.borrow_mut().pointer_focus(false);
    assert!(!app.cur_handle.borrow().focused, "夹具：焦点先交出去");

    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/focus/a.txt")),
    );
    let job = app.active_load.as_ref().expect("夹具：装载在途").id;
    dispatch(
        &mut app,
        Message::Loaded(
            job,
            Ok((
                editpad_core::Document::from_str("x"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    assert!(app.cur_handle.borrow().focused, "打开后焦点应回正文");
}

/// 查找栏正持有焦点时打开文件：不许把焦点抢回正文。
#[test]
fn loaded_does_not_steal_focus_from_find_bar() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FindToggled);
    assert!(!app.cur_handle.borrow().focused, "夹具：查找栏持有焦点");

    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/focus/b.txt")),
    );
    let job = app.active_load.as_ref().expect("夹具：装载在途").id;
    dispatch(
        &mut app,
        Message::Loaded(
            job,
            Ok((
                editpad_core::Document::from_str("x"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    assert!(
        !app.cur_handle.borrow().focused,
        "查找栏开着时打开文件不许抢焦点"
    );
}

/// 命令面板正持有焦点时新建标签页：新页也不许抢焦点。
#[test]
fn new_tab_does_not_steal_focus_from_palette() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::PaletteToggled(crate::state::PaletteMode::Commands),
    );
    assert!(!app.cur_handle.borrow().focused, "夹具：命令面板持有焦点");

    dispatch(&mut app, Message::NewTab);

    assert!(
        !app.cur_handle.borrow().focused,
        "命令面板开着时新建页不许抢焦点"
    );
}

/// 一次拖入两个文件：第一个立即开，第二个排队，第一个结算后按序打开。
#[test]
fn dropping_two_files_opens_both_in_order() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/q/a.txt")));
    let first = app.active_load.as_ref().expect("夹具：第一个在途").id;
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/q/b.txt")));
    assert_eq!(app.pending_cli.len(), 1, "第二个应排队而不是被丢弃");
    assert_eq!(
        app.active_load.as_ref().unwrap().id,
        first,
        "排队不许顶掉第一个"
    );

    dispatch(
        &mut app,
        Message::Loaded(
            first,
            Ok((
                editpad_core::Document::from_str("a"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    let next = app.active_load.as_ref().expect("第一个结算后应续排第二个");
    assert_eq!(next.path, PathBuf::from("C:/q/b.txt"));
    assert!(app.pending_cli.is_empty());
}

/// 脏页（含未命名新文件）上打开已有文件：直接新开一页，原页保持未保存。
#[test]
fn opening_from_a_dirty_page_opens_a_new_tab_and_keeps_it_dirty() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("draft".into())));
    let original_id = app.tabs[0].id;
    assert!(
        app.tabs[0].path.is_none() && app.tabs[0].dirty,
        "夹具：未命名脏页"
    );

    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/q/a.txt")));

    assert_eq!(app.tabs.len(), 2, "不许覆盖未保存的新文件，直接新开一页");
    assert_eq!(app.tabs[0].id, original_id, "原页还是那一页");
    assert!(app.tabs[0].dirty, "原页必须保持脏（否则等于伪装成已保存）");
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "draft");
    assert_eq!(app.active_tab, 1, "焦点落在新页");
    assert_eq!(
        app.active_load.as_ref().map(|j| j.path.clone()),
        Some(PathBuf::from("C:/q/a.txt"))
    );
    assert!(app.pending_cli.is_empty(), "不是排队，是直接打开");
}

/// 单实例转发的路径在脏页上也直接新开一页，不再有确认器阻隔。
#[test]
fn forwarded_path_opens_from_a_dirty_page() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("dirty".into())));
    dispatch(
        &mut app,
        Message::PendingOpenPaths(vec![PathBuf::from("C:/q/forwarded.txt")]),
    );
    assert_eq!(
        app.active_load.as_ref().map(|j| j.path.clone()),
        Some(PathBuf::from("C:/q/forwarded.txt"))
    );
    assert_eq!(app.tabs.len(), 2);
    assert!(app.tabs[0].dirty, "原页保持脏");
}

/// 忙时按 Ctrl+O / Ctrl+Shift+T 不再毫无反应。
#[test]
fn busy_open_request_reports_status() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/q/busy.txt")),
    );
    assert!(app.busy);

    dispatch(&mut app, Message::OpenRequested);
    assert!(!app.status.is_empty(), "忙时打开请求要出声");

    dispatch(&mut app, Message::ReopenLastClosedFile);
    assert!(!app.status.is_empty(), "忙时重开也要出声");
}

/// Ctrl+N 与 Ctrl+T 是同一条新建动作。
#[test]
fn ctrl_n_opens_new_untitled_tab() {
    let msg = handle_key_defaults(
        iced::keyboard::Key::Character("n".into()),
        iced::keyboard::Modifiers::CTRL,
    );
    assert!(
        matches!(msg, Some(Message::NewTab)),
        "Ctrl+N 应新建标签页，实际 {msg:?}"
    );
}

/// 文件菜单首项「新建」也发同一条消息。
#[test]
fn file_menu_new_opens_tab() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::MenuToggled(0));
    let mut ui = ViewTree::layout_default(&app);
    let card = ui
        .find(|r| r.width > 200.0 && r.width < 300.0 && r.height > 100.0 && r.y > 30.0)
        .expect("File 菜单卡片");
    // 按钮在抬起时 publish，`click()` 只发按下，这里补上释放。
    let at = iced::Point::new(card.x + card.width / 2.0, card.y + 14.0);
    let mut messages = ui.send(
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
        at,
    );
    messages.extend(ui.send(
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
        at,
    ));
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::MenubarCommand(inner) if matches!(inner.as_ref(), Message::NewTab)
        )),
        "文件菜单首项应经统一收起层转交 NewTab，实际 {messages:?}"
    );

    // 再走一步应用层分发：包装层既收起菜单，也确实新建了标签页。
    drop(ui);
    let inner = messages
        .into_iter()
        .find_map(|m| match m {
            Message::MenubarCommand(inner) => Some(*inner),
            _ => None,
        })
        .expect("夹具：点击应产出 MenubarCommand");
    dispatch(&mut app, Message::MenubarCommand(Box::new(inner)));
    assert_eq!(app.menu_bar_open, None, "执行后菜单必须收起");
    assert_eq!(app.tabs.len(), 2, "文件菜单首项应真的打开新标签页");
}

/// 标签条右端的「+」按钮（生产视图树真实点击）发 NewTab。
#[test]
fn plus_button_emits_new_tab() {
    let app = Editpad::default();
    let mut ui = ViewTree::layout_default(&app);
    let at = plus_button_point(&ui);
    let messages = click_left(&mut ui, at);
    assert!(
        messages.iter().any(|m| matches!(m, Message::NewTab)),
        "+ 按钮应发 NewTab，实际 {messages:?}"
    );
}

/// 忙时「+」置灰：点击不产生 NewTab。
#[test]
fn plus_button_disabled_while_busy() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/plus/busy.txt")),
    );
    assert!(app.busy, "夹具：装载在途");
    let mut ui = ViewTree::layout_default(&app);
    let at = plus_button_point(&ui);
    let messages = click_left(&mut ui, at);
    assert!(
        !messages.iter().any(|m| matches!(m, Message::NewTab)),
        "忙时 + 应禁用，实际 {messages:?}"
    );
}

fn plus_button_point(ui: &ViewTree<'_>) -> iced::Point {
    let r = ui
        .find(|r| {
            r.y > 25.0
                && r.y < 60.0
                && r.x > 1100.0
                && r.width > 10.0
                && r.width < 40.0
                && r.height > 15.0
        })
        .expect("标签条右端的 + 按钮");
    iced::Point::new(r.center_x(), r.center_y())
}

/// 左右键按下+释放各发一次：按钮在抬起时 publish。
fn click_left(ui: &mut ViewTree<'_>, at: iced::Point) -> Vec<Message> {
    let mut messages = ui.send(
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
        at,
    );
    messages.extend(ui.send(
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
        at,
    ));
    messages
}

/// 未命名置脏页点〔保存并关闭〕：不再拒绝，改登记「另存为并关闭」并开对话框。
#[test]
fn untitled_close_offers_save_as_and_close() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;

    dispatch(&mut app, Message::CloseTabSave(0));

    assert_eq!(
        app.pending_close_tab_save_as,
        Some(tab_id),
        "未命名页应登记另存为关页链"
    );
    assert!(app.busy, "另存为对话框阶段应占住通道");
    assert!(app.tabs[0].dirty, "还没落盘，页仍置脏");
}

/// 另存为选好目标 → 落盘成功 → 按关页标记关闭。
#[test]
fn save_as_and_close_writes_then_closes() {
    let dir = scratch_dir("save-as-close");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("out.txt");
    std::fs::write(&target, "x").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    let version = app.tabs[0].version;
    dispatch(&mut app, Message::CloseTabSave(0));
    app.busy = false; // 对话框回报前，通道由 FileChosen 放行
    dispatch(
        &mut app,
        Message::SaveTargetChosen(tab_id, Some(target.clone())),
    );
    assert!(app.busy, "写盘阶段应重新占住通道");

    dispatch(
        &mut app,
        Message::Saved(tab_id, version, Ok(editpad_core::EncodeNotice::default())),
    );

    assert!(!app.busy);
    assert!(app.pending_close_tab_save_as.is_none(), "关页标记应清掉");
    assert!(app.pending_save_as.is_none(), "另存为归属不许留残值");
    assert!(
        !app.tabs.iter().any(|t| t.id == tab_id),
        "落盘成功且无新编辑后应关闭这一页"
    );
    assert_eq!(app.tabs.len(), 1, "关到最后一页应补一个空页");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 另存为被取消：页留着、关页标记作废。
#[test]
fn cancel_save_as_keeps_tab() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    dispatch(&mut app, Message::CloseTabSave(0));

    dispatch(&mut app, Message::SaveTargetChosen(tab_id, None));

    assert!(!app.busy);
    assert!(app.pending_close_tab_save_as.is_none());
    assert!(app.tabs.iter().any(|t| t.id == tab_id), "取消不关页");
    assert!(app.tabs[0].dirty);
}

/// 另存为写盘失败：页留着、关页标记作废、归属不落地。
#[test]
fn save_as_failure_keeps_tab() {
    let dir = scratch_dir("save-as-close-fail");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("out.txt");
    std::fs::write(&target, "x").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    let version = app.tabs[0].version;
    dispatch(&mut app, Message::CloseTabSave(0));
    app.busy = false;
    dispatch(&mut app, Message::SaveTargetChosen(tab_id, Some(target)));

    dispatch(
        &mut app,
        Message::Saved(tab_id, version, Err("拒绝访问".to_owned())),
    );

    assert!(!app.busy);
    assert!(app.pending_close_tab_save_as.is_none());
    assert!(app.pending_save_as.is_none());
    assert!(app.tabs.iter().any(|t| t.id == tab_id), "失败不关页");
    assert!(app.tabs[0].dirty);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 另存为写盘期间又编辑：归新路径但页不关（与〔保存并关闭〕同口径）。
#[test]
fn edit_during_save_as_keeps_tab_open() {
    let dir = scratch_dir("save-as-close-edit");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("out.txt");
    std::fs::write(&target, "x").unwrap();

    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    dispatch(&mut app, Message::CloseTabSave(0));
    app.busy = false;
    dispatch(
        &mut app,
        Message::SaveTargetChosen(tab_id, Some(target.clone())),
    );
    let version = app.tabs[0].version;
    dispatch(&mut app, Message::Edit(EditOp::InsertText("y".into())));

    dispatch(
        &mut app,
        Message::Saved(tab_id, version, Ok(editpad_core::EncodeNotice::default())),
    );

    assert!(!app.busy);
    assert!(app.pending_close_tab_save_as.is_none());
    assert!(
        app.tabs.iter().any(|t| t.id == tab_id),
        "期间有新编辑，页不许被关"
    );
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(target.as_path()),
        "落盘成功仍应归新路径"
    );
    assert!(app.tabs[0].dirty);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 同一路径已打开：再打开只切页，不叠第二份。
#[test]
fn reopen_switches_instead_of_second_tab() {
    let mut app = loaded_txt_app();
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/note.txt")),
    );
    assert_eq!(app.job_seq, seq, "已打开的文件不许再起任务");
    assert_eq!(app.tabs.len(), 1, "不许叠第二页");
    assert!(!app.status.is_empty(), "切页要给一句说明");
    assert!(app.active_load.is_none());
}

/// 大小写/分隔符不同的同一路径也归一到同一页。
#[test]
fn reopen_same_file_other_spelling_switches() {
    let mut app = loaded_txt_app();
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("c:/DOC/NOTE.TXT")),
    );
    assert_eq!(app.job_seq, seq, "不同拼写不应起新任务");
    assert_eq!(app.tabs.len(), 1);
}

/// 已打开且置脏的页：只切页，不弹打开确认、不清脏。
#[test]
fn reopen_dirty_tab_switches_without_touching_dirty() {
    let mut app = loaded_txt_app();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/note.txt")),
    );
    assert_eq!(app.job_seq, seq);
    assert!(app.tabs[0].dirty, "去重不许碰这一页的脏账");
}

/// 已打开且干净、但磁盘已变：切过去并静默重载。
#[test]
fn reopen_clean_tab_reloads_when_disk_changed() {
    let (mut app, path) = loaded_real_file_app("dedupe-changed");
    let seq = app.job_seq;
    std::fs::write(&path, "changed!").unwrap();
    dispatch(&mut app, Message::FileDropped(path.clone()));
    assert_eq!(app.job_seq, seq + 1, "磁盘变了应重新装载");
    assert_eq!(
        app.active_load.as_ref().map(|j| j.path.clone()),
        Some(path),
        "重载应落在同一路径"
    );
    assert_eq!(app.tabs.len(), 1, "重载落回原页");
}

/// 装载中的同一路径：切到在途页，不排队第二个任务。
#[test]
fn reopen_while_loading_switches_without_second_job() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/loading.txt")),
    );
    let job = app.active_load.as_ref().expect("夹具：装载在途").id;
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/loading.txt")),
    );
    assert_eq!(
        app.active_load.as_ref().map(|j| j.id),
        Some(job),
        "重复打开不许顶掉在途任务"
    );
    assert!(app.pending_cli.is_empty());
    assert_eq!(app.tabs.len(), 1);
}

/// 第二实例转发路径：主窗口 id 未知时挂起一次「恢复并前置」，
/// 拿到 id 后兑现且清标记（不丢、不留残值）。
#[test]
fn pending_paths_request_window_raise() {
    let mut app = Editpad::default();
    app.busy = true; // 夹具：占住通道，避免尾部钩子把转发的文件立刻开走
    app.main_window = None;

    dispatch(
        &mut app,
        Message::PendingOpenPaths(vec![PathBuf::from("C:/fwd/a.txt")]),
    );
    assert!(app.pending_window_raise, "主窗口 id 未知时应挂起前置");
    assert_eq!(app.pending_open_stash.len(), 1, "路径照常入暂存");

    let id = iced::window::Id::unique();
    dispatch(&mut app, Message::MainWindowResolved(Some(id)));

    assert_eq!(app.main_window, Some(id));
    assert!(
        !app.pending_window_raise,
        "拿到 id 后必须兑现并清掉挂起标记"
    );
}

/// `request_user_attention(id, None)` 是撤销；前置兜底必须是 `Some(Critical)`。
#[test]
fn focus_attention_requests_critical() {
    assert!(matches!(
        crate::update::focus_attention(),
        Some(iced::window::UserAttention::Critical)
    ));
}

/// 普通保存撞上提交点外部修改：保持置脏与路径，清掉本次在途账目，
/// 把裁决交给外部修改提示条，且不触发关窗/关闭链。
#[test]
fn save_conflict_keeps_dirty_page_and_queues_external_prompt() {
    let (mut app, path) = loaded_real_file_app("save-conflict-state");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    app.busy = true;
    app.tabs[0].pending_save_encoding = Some(editpad_core::TextEncoding::UTF8);
    app.pending_close = true;
    app.pending_close_tab = Some(tab_id);
    app.pending_backup_notice = Some("stale backup".to_owned());
    app.pending_save_as = Some((tab_id, path.with_file_name("unused.txt")));

    dispatch(&mut app, Message::SaveConflict(tab_id));

    assert!(!app.busy, "冲突后恢复为可操作");
    assert!(app.tabs[0].dirty, "本地内容仍置脏，不能当作已保存");
    assert_eq!(app.tabs[0].path.as_deref(), Some(path.as_path()));
    assert!(app.tabs[0].pending_save_encoding.is_none());
    assert!(
        !app.pending_close,
        "关窗意图必须作废，不能待下一次保存突然关窗"
    );
    assert!(app.pending_close_tab.is_none());
    assert!(app.pending_backup_notice.is_none());
    assert!(app.pending_save_as.is_none());
    assert_eq!(app.external_change, prompt_ids(&app, &[0]));
    assert!(
        app.status.contains("外部修改"),
        "状态应说明已暂停：{:?}",
        app.status
    );
}

/// 另存为撞上提交点外部修改：不能提交待定路径/编码，也不能关闭页面；
/// 页面继续指向原文件，用户可重新选择目标。
#[test]
fn save_as_conflict_does_not_commit_target_or_close_tab() {
    let (mut app, original) = loaded_real_file_app("save-as-conflict-state");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    let target = original.with_file_name("external-target.txt");
    std::fs::write(&target, "external target content").unwrap();
    app.busy = true;
    app.tabs[0].pending_save_encoding = Some(editpad_core::TextEncoding::UTF8);
    app.pending_save_as = Some((tab_id, target.clone()));
    app.pending_close = true;
    app.pending_close_tab_save_as = Some(tab_id);
    app.pending_backup_notice = Some("stale backup".to_owned());

    dispatch(&mut app, Message::SaveAsConflict(tab_id));

    assert!(!app.busy);
    assert!(app.tabs[0].dirty, "另存为失败不能清掉本地编辑");
    assert_eq!(
        app.tabs[0].path.as_deref(),
        Some(original.as_path()),
        "不得认领失败的目标"
    );
    assert!(app.tabs[0].pending_save_encoding.is_none());
    assert!(app.pending_save_as.is_none());
    assert!(!app.pending_close);
    assert!(app.pending_close_tab_save_as.is_none(), "不得因此关闭标签");
    assert!(app.pending_backup_notice.is_none());
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "external target content"
    );
    assert!(
        app.status_is_error && app.status.contains("另存为已取消"),
        "{:?}",
        app.status
    );
    assert!(
        app.external_change.is_none(),
        "旧路径未变，不应借新目标的冲突暂停旧页"
    );
}

/// 「保存并关闭」链在提交点冲突：不关页、不清脏、清掉关闭链与在途编码账。
#[test]
fn tab_save_conflict_keeps_tab_open_and_dirty() {
    let (mut app, _path) = loaded_real_file_app("tab-save-conflict-state");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    app.busy = true;
    app.tabs[0].pending_save_encoding = Some(editpad_core::TextEncoding::UTF8);
    app.pending_close_tab = Some(tab_id);
    app.pending_backup_notice = Some("stale backup".to_owned());

    dispatch(&mut app, Message::TabSaveConflict(tab_id));

    assert!(!app.busy);
    assert_eq!(app.tabs.len(), 1, "冲突不得关闭标签");
    assert!(app.tabs[0].dirty);
    assert!(app.tabs[0].pending_save_encoding.is_none());
    assert!(app.pending_close_tab.is_none());
    assert!(app.pending_backup_notice.is_none());
    assert_eq!(app.external_change, prompt_ids(&app, &[0]));
    assert!(app.status.contains("外部修改"));
}

/// 全部保存中的提交点冲突记入 refused（被拦下），不算写盘失败。
#[test]
fn save_all_counts_commit_conflict_as_refused() {
    let (mut app, _path) = loaded_real_file_app("save-all-conflict");
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    let tab_id = app.tabs[0].id;
    app.busy = true;
    app.save_all = Some(SaveAllBatch {
        queue: Vec::new(),
        total: 1,
        done: 1,
        saved: 0,
        failed: 0,
        refused: 0,
        unnamed: 0,
        errors: Vec::new(),
        notes: Vec::new(),
    });

    dispatch(&mut app, Message::SaveConflict(tab_id));

    assert!(app.save_all.is_none(), "队列空后应结算批次");
    assert!(
        app.status.contains("1 个页被拦下"),
        "冲突应计入 refused：{:?}",
        app.status
    );
    assert!(
        !app.status.contains("失败"),
        "冲突不是写盘失败：{:?}",
        app.status
    );
}

/// 自动保存的提交点复核命中外部修改时必须是「跳过」而不是「失败」，
/// 且磁盘上的外部版本原样保留。
#[test]
fn autosave_checked_write_maps_commit_conflict_to_skipped() {
    let dir = scratch_dir("autosave-commit-conflict");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("note.txt");
    std::fs::write(&target, "v1").unwrap();
    let stale = editpad_core::file_stamp(&target).unwrap();
    std::fs::write(&target, "external version that is longer").unwrap();

    let outcome = crate::autosave::write_to_disk_checked(
        &target,
        &editpad_core::Document::from_str("local version"),
        editpad_core::TextEncoding::UTF8,
        editpad_core::Lang::default(),
        editpad_core::ExpectedStamp::Exact((stale.0, stale.1)),
    );
    assert!(matches!(
        outcome,
        crate::autosave::AutosaveOutcome::SkippedExternalChange
    ));
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "external version that is longer"
    );
}
