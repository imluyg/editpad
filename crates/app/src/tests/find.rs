use super::*;

// ---------- 查找/替换转义解析（\n \r \t \\） ----------

#[test]
fn unescape_resolves_known_escapes_and_keeps_unknown_literal() {
    assert_eq!(unescape_query("\\n"), "\n");
    assert_eq!(unescape_query("a\\tb"), "a\tb");
    assert_eq!(unescape_query("\\r"), "\r");
    assert_eq!(unescape_query("a\\\\b"), "a\\b");
    // 未知转义保持原样两个字符；孤立反斜杠保持字面
    assert_eq!(unescape_query("\\q"), "\\q");
    assert_eq!(unescape_query("trailing\\"), "trailing\\");
    // 无转义内容不受影响
    assert_eq!(unescape_query("plain 中文 🚀"), "plain 中文 🚀");
}

#[test]
fn find_and_replace_support_escaped_tab_and_newline() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/t/a.txt")));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("a\tb"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );

    // 查找 \t 并替换为换行：输入框里的字面反斜杠序列被解析成真实控制字符
    app.find_visible = true;
    dispatch(&mut app, Message::FindQueryChanged("\\t".into()));
    dispatch(&mut app, Message::ReplaceQueryChanged("\\n".into()));
    let raw_query_kept = app.find_query.clone();
    assert_eq!(raw_query_kept, "\\t", "输入框保留用户原始输入");
    // 模拟在途扫描已完成（测试中任务被丢弃，不会自动清除）
    app.find_scan = None;

    dispatch(&mut app, Message::ReplaceAll);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a\nb",
        "替换文本中的 \\n 转义应成为真实换行"
    );
    assert!(app.tab().dirty);
}

// ---------- P70 正则查找/替换 ----------

/// M10b／定案 R-21 改判的**用户可见面**：查找框里输入 `Ä`（字面档、不开正则、
/// 大小写不敏感）必须命中正文里的 `ä`。改前＝同一句查询开到正则模式命中、字面档
/// 结构性 0 命中，面板写「无匹配」而〔全部替换〕报 0 处——两种模式对同一份正文
/// 给出两个答案，这正是第 303 轮记下、本轮统一掉的那条分歧。
/// 反向也钉：`ß` 与 `ss` 是**多字符**映射，两侧都不折 ⇒ 不许被顺手"统一"进来。
#[test]
fn p397_literal_find_folds_unicode_like_the_regex_mode() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/t/a.txt")));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("Käln\nstraße\nÄhnlich\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app.find_visible = true;
    assert!(!app.case_sensitive, "夹具前提：默认大小写不敏感");
    dispatch(&mut app, Message::FindQueryChanged("Ä".into()));
    dispatch(&mut app, Message::ReplaceQueryChanged("A".into()));
    // 查询变更会排一次后台扫描；无头测试里任务被丢弃 ⇒ 手动收口，
    // 否则〔全部替换〕看到的是"扫描在途"，根本不走替换那一步
    app.find_scan = None;
    dispatch(&mut app, Message::ReplaceAll);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "KAln\nstraße\nAhnlich\n",
        "Ä 要命中 ä 与 Ä 两处；straße 里的 ß 不参与折叠（多字符映射）"
    );
    assert!(
        app.status.contains('2'),
        "替换计数应与命中同口径（2 处），实得 {:?}",
        app.status
    );
}

/// 同一轮改到的**第二个读者**：「选中文本是否等于查询」这句比较决定〔替换当前〕
/// 是否可点。它此前用 `ascii_case_eq`（只折 ASCII），与查找档那道分叉是同一个洞的两面
/// ⇒ 现在也走 `case_fold_eq`。这一格是本仓第一次直接盯这条判据（改前无人看守）。
#[test]
fn p397_selection_equals_query_uses_the_same_folding_as_find() {
    use editpad_core::literal_matches_whole_text as strings_equal;
    assert!(
        strings_equal("Käln", "KÄLN", false),
        "不敏感：变音大小写算同一个词"
    );
    assert!(strings_equal("straße", "straße", false));
    assert!(
        !strings_equal("straße", "strasse", false),
        "ß↔ss 是多字符映射，不许折"
    );
    assert!(!strings_equal("Käln", "KÄLN", true), "敏感档一个字都不许折");
    assert!(
        !strings_equal("ä", "äx", false),
        "长度不同必不等（字符数口径，不是字节）"
    );
    assert!(
        strings_equal("中🚀", "中🚀", false),
        "无大小写之分的字符照常相等"
    );
}

#[test]
fn p70_regex_toggle_rescans_and_invalid_pattern_surfaces_error() {
    let mut app = loaded_txt_app();
    dispatch(&mut app, Message::FindToggled); // 打开查找栏（校验在排扫描时进行）
    dispatch(&mut app, Message::FindQueryChanged("foo".to_owned()));
    dispatch(&mut app, Message::RegexToggled(true));
    assert!(app.regex_enabled);
    assert!(
        app.status.contains("$1"),
        "开启正则应提示替换语法：{:?}",
        app.status
    );

    // 无效正则：状态栏报错、不排扫描任务
    dispatch(&mut app, Message::FindQueryChanged("(unclosed".to_owned()));
    assert!(
        app.status.contains("正则无效"),
        "非法模式应立即报错：{:?}",
        app.status
    );
    assert!(app.find_scan.is_none(), "无效模式不得排队扫描");

    // 关闭开关恢复字面模式
    dispatch(&mut app, Message::RegexToggled(false));
    assert!(!app.regex_enabled);
}

#[test]
fn p70_regex_replace_all_end_to_end_with_captures() {
    let (mut app, _path) = loaded_real_file_app("p70-replace-all");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("a1 b2\na3 c\nend a4"));
    }
    app.regex_enabled = true;
    app.find_query = r"a(\d)".to_owned();
    app.replace_query = "x$1".to_owned();

    // P148：替换本体移后台——dispatch 丢弃 Task，手动回报计算结果
    dispatch(&mut app, Message::ReplaceAll);
    assert!(app.busy, "正则替换应进入 busy 包裹");
    let (tid, v) = (app.tab().id, app.tab().version);
    let (new_contents, count) =
        editpad_core::replace_all_regex("a1 b2\na3 c\nend a4", r"a(\d)", "x$1", true)
            .expect("参照替换应成功");
    dispatch(
        &mut app,
        Message::ReplaceAllRegexDone(tid, v, Ok((new_contents, count))),
    );
    assert!(!app.busy);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "x1 b2\nx3 c\nend x4",
        "正则替换应展开 $1 组引用"
    );
    assert!(app.tab().dirty);
    assert!(
        app.status.contains("3"),
        "应报告替换 3 处：{:?}",
        app.status
    );

    // 后台计算失败（如回溯超限）：文档原封不动、busy 收口、错误留痕
    let before = app.cur_handle.borrow().doc.clone();
    let (tid2, v2) = (app.tab().id, app.tab().version);
    dispatch(
        &mut app,
        Message::ReplaceAllRegexDone(tid2, v2, Err("回溯超限".into())),
    );
    assert!(!app.busy);
    assert_eq!(app.cur_handle.borrow().doc.to_text(), before.to_text());
    assert!(app.status.contains("正则替换失败"), "实际 {:?}", app.status);
}

#[test]
fn p70_regex_replace_current_expands_single_match() {
    let (mut app, _path) = loaded_real_file_app("p70-replace-current");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("a1 b2 a3"));
    }
    app.regex_enabled = true;
    app.find_query = r"a(\d)".to_owned();
    app.replace_query = "<$1>".to_owned();

    // 命中表直接注入（模拟后台扫描完成）：3 处命中
    let hits = vec![
        editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 2,
        },
        editpad_core::MatchPos {
            line: 0,
            col: 4,
            len_chars: 2,
        },
        editpad_core::MatchPos {
            line: 0,
            col: 7,
            len_chars: 2,
        },
    ];
    let seq = app.find_seq;
    app.find_scan = Some(seq); // 登记「在途扫描」：FindScanDone 的守卫条件
    dispatch(&mut app, Message::FindScanDone(seq, scanned(hits)));

    // 无当前命中：先跳到第一个（step_match 语义）
    dispatch(&mut app, Message::ReplaceCurrentRegex);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "<1> b2 a3",
        "仅当前命中被展开替换"
    );
    assert!(app.tab().dirty, "替换当前是真实文档编辑");
}

/// 零宽命中（正则 `b*`／`\b`／`^` 这类）选完之后光标就停在它自己的起点上，
/// 而「下一个」的原点判据是 `col >= 原点` —— 于是下一次 Enter 又选中同一格，
/// **永久卡住**，面板一直显示「第 1/4」而后三处再也跳不到。
#[test]
fn stepping_forward_through_zero_width_hits_walks_the_table() {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::Edit(EditOp::InsertText("abc".into())));
    app.find_visible = true;
    app.find_query = "b*".to_owned();
    dispatch(&mut app, Message::RegexToggled(true));
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.cursor = crate::editor::CursorPos { line: 0, col: 0 };
        ed.anchor = None;
    }
    // 这张表就是真扫描器对 `b*` 在 "abc" 上的产出（"零宽命中被保留"由 core
    // 侧用例钉，这里注入是为了把判据落在「逐步跳」这一层）
    let hits = vec![
        editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 0,
        },
        editpad_core::MatchPos {
            line: 0,
            col: 1,
            len_chars: 1,
        },
        editpad_core::MatchPos {
            line: 0,
            col: 2,
            len_chars: 0,
        },
        editpad_core::MatchPos {
            line: 0,
            col: 3,
            len_chars: 0,
        },
    ];
    let seq = app.find_seq;
    app.find_scan = Some(seq);
    dispatch(&mut app, Message::FindScanDone(seq, scanned(hits)));
    assert_eq!(app.matches.hits().len(), 4, "夹具自证：四格命中在场");

    for want in 0..4 {
        dispatch(&mut app, Message::FindNext);
        assert_eq!(
            app.match_idx,
            Some(want),
            "第 {} 次「下一个」应落在第 {want} 格，卡住＝零宽命中的原点没推出那一格",
            want + 1
        );
    }
    // 环绕：最后一格之后回到第一格
    dispatch(&mut app, Message::FindNext);
    assert_eq!(app.match_idx, Some(0), "到底之后回卷到第一格");
    // 反面对照：「上一个」一步回一格（它的原点取选区起点、判据是严格小于，本来就没这个洞）
    dispatch(&mut app, Message::FindPrev);
    assert_eq!(app.match_idx, Some(3), "上一步应回到最后一格");
}

// ---------- P338「替换当前」× 在途自动保存 ----------

/// 三档「替换当前」共用的夹具：一页真文件 + 指定正文 + 查询与替换文本。
/// 命中表由用例自己注入（注入前若已改过正文，位置必须按改后的正文算）。
fn p338_replacement_app(
    tag: &str,
    doc: &str,
    regex: bool,
    query: &str,
    replacement: &str,
) -> Editpad {
    let (mut app, _path) = loaded_real_file_app(tag);
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str(doc));
    }
    app.settings.autosave_enabled = true;
    app.regex_enabled = regex;
    app.find_query = query.to_owned();
    app.replace_query = replacement.to_owned();
    app
}

/// 把命中表当"后台扫描已完成"注入（与 `p70_regex_replace_current_*` 同法）。
fn p338_inject_hits(app: &mut Editpad, hits: Vec<editpad_core::MatchPos>) {
    let seq = app.find_seq;
    app.find_scan = Some(seq); // 登记「在途扫描」：FindScanDone 的守卫条件
    dispatch(app, Message::FindScanDone(seq, scanned(hits)));
}

#[test]
fn p338_late_autosave_must_not_clear_dirty_after_replace_current() {
    // 后果那一半：打字排出一轮自动保存（它落的是**调度时刻**的正文快照），防抖窗
    // 还没醒就点「替换当前」——字面档原先只置脏不推版本，于是回报的 `version`
    // 比对成立 ⇒ 清脏 + `mark_saved`。磁盘上留的是替换前的正文，标签不脏、
    // 关页不提示 = 那次替换静默丢失。正则两档一直带 `note_mutation`，字面档漏。
    let mut app = p338_replacement_app("p338-late-autosave", "foo bar foo", false, "bar", "BAR");
    let path = app.tabs[0].path.clone().expect("夹具必须是已命名页");
    // 排出一轮真实的在途任务（它带走的快照里还没有 BAR）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    assert!(
        app.tabs[0].autosave_inflight,
        "用例前提：有一轮在途自动保存可迟到"
    );
    let scheduled = app.tab().version;
    let tid = app.tabs[0].id;
    let scheduled_gen = app.tabs[0]
        .autosave_gen
        .load(std::sync::atomic::Ordering::Relaxed);
    // 命中位置按**插入之后**的正文算（"!foo bar foo" 里 bar 在第 5 列）
    let hits = {
        let ed = app.cur_handle.borrow();
        editpad_core::find_all_document(&ed.doc, "bar", true)
    };
    assert!(!hits.is_empty(), "夹具前提：换文里得找得到 bar");
    p338_inject_hits(&mut app, hits);
    // 字面档的「替换当前」只换"当前选中的命中"（正则档会自己先跳）
    dispatch(&mut app, Message::FindNext);

    dispatch(&mut app, Message::ReplaceCurrent);
    assert!(
        app.cur_handle.borrow().doc.to_text().contains("BAR"),
        "夹具前提：替换真的发生了，否则下面的断言是空转"
    );

    // 迟到的「保存成功」拿着调度时刻的旧版本
    dispatch_tab_autosaved_with_gen(
        &mut app,
        tid,
        scheduled,
        path.clone(),
        crate::autosave::AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
        scheduled_gen,
    );
    assert!(
        app.tab().dirty,
        "磁盘上少这一次替换，账目不能清（改前：版本没推进 ⇒ 这里被清脏）"
    );

    // 正对照：版本对得上时该清就清——否则上面那句红是"永远不清脏"造成的假守卫
    let current = app.tab().version;
    dispatch_tab_autosaved(
        &mut app,
        tid,
        current,
        path,
        crate::autosave::AutosaveOutcome::Written(editpad_core::TextEncoding::UTF8),
    );
    assert!(
        !app.tab().dirty,
        "版本一致的落盘必须清脏，否则上面那句红只是「永远不清脏」造成的假守卫"
    );

    // 机制那一半放在后果之后：它解释的是"为什么没被清"，不是本用例的验收线
    assert_eq!(
        app.tab().version,
        scheduled + 1,
        "替换当前必须推进版本（在途轮次靠它分辨新旧）"
    );
}

#[test]
fn p338_all_three_replace_arms_advance_version() {
    // 三档投递点（字面／正则常规／正则零宽展开）走同一份落地一步：少一档不推
    // 版本，那一档就能被迟到的自动保存清脏。逐档各撞一次，防"改一档漏一档"。
    let cases = [
        (
            "p338-arm-literal",
            "foo bar foo",
            vec![editpad_core::MatchPos {
                line: 0,
                col: 4,
                len_chars: 3,
            }],
            false,
            "bar",
            "BAR",
        ),
        (
            "p338-arm-regex",
            "a1 b2",
            vec![editpad_core::MatchPos {
                line: 0,
                col: 3,
                len_chars: 2,
            }],
            true,
            r"b(\d)",
            "B<$1>",
        ),
        (
            // 零宽命中：`selected_text` 为空，走 expand_regex_at 那一档
            "p338-arm-regex-zero",
            "abc",
            vec![editpad_core::MatchPos {
                line: 0,
                col: 1,
                len_chars: 0,
            }],
            true,
            "b*",
            "X",
        ),
    ];
    for (tag, doc, hits, regex, query, replacement) in cases {
        let mut app = p338_replacement_app(tag, doc, regex, query, replacement);
        p338_inject_hits(&mut app, hits);
        let before = app.tab().version;
        // 先跳到命中：字面档只换"当前选中的那一个"（正则两档会自己跳，这一步
        // 对它们是把当前命中定下来，形状三档一致）
        dispatch(&mut app, Message::FindNext);
        dispatch(
            &mut app,
            if regex {
                Message::ReplaceCurrentRegex
            } else {
                Message::ReplaceCurrent
            },
        );
        assert!(app.tab().dirty, "{tag}：夹具前提，这一档确实替换了");
        assert_ne!(
            app.cur_handle.borrow().doc.to_text(),
            doc,
            "{tag}：正文一字未动＝夹具空转，下面的版本断言会变成没内容的过场"
        );
        assert_eq!(
            app.tab().version,
            before + 1,
            "{tag}：这一档必须推进版本，否则迟到的自动保存会把替换前正文当最新写盘"
        );
    }
}

#[test]
fn p338_replace_current_schedules_its_own_autosave_round() {
    // 另一头的后果：替换发生时若没有 in-flight 轮次（刚自动保存完就点替换），
    // 三档原先都只回 `schedule_find_scan()`，落盘的触发点只剩"下一次敲字"——
    // 这笔改动可以无限期停在内存里。「全部替换」四条码点本来就各自补排一轮。
    let mut app = p338_replacement_app("p338-self-schedule", "foo bar foo", false, "bar", "BAR");
    p338_inject_hits(
        &mut app,
        vec![editpad_core::MatchPos {
            line: 0,
            col: 4,
            len_chars: 3,
        }],
    );
    assert!(
        !app.tabs[0].autosave_inflight,
        "用例前提：此刻没有在途轮次，这一格封的正是「没人替它排」那条路"
    );
    dispatch(&mut app, Message::FindNext);
    dispatch(&mut app, Message::ReplaceCurrent);
    assert!(
        app.tabs[0].autosave_inflight,
        "替换当前必须自己排一轮防抖，不能等下一次敲字"
    );
}

#[test]
fn p342_regex_replace_all_report_lands_on_the_originating_tab() {
    // 缺陷形状：页 0 点「全部替换」（正则＝移后台，busy 包裹）→ 后台算着，用户
    // `Ctrl+Tab` 切到页 1（切页臂不看 busy）→ 回报落地 ⇒ 旧写法把**页 0 算出的
    // 整份替换文**写进当时活动页 = 页 1 被覆掉。
    let mut app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("a1 keep0"));
    dispatch(&mut app, Message::NewTab);
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("a1 keep1"));
    app.set_active_tab(0);
    app.regex_enabled = true;
    app.find_query = r"a(\d)".to_owned();
    app.replace_query = "x$1".to_owned();

    let (tid, v) = (app.tab().id, app.tab().version); // 生产者带走的两个数
    let (new_contents, count) =
        editpad_core::replace_all_regex("a1 keep0", r"a(\d)", "x$1", true).unwrap();
    dispatch(&mut app, Message::ReplaceAll);
    assert!(app.busy, "夹具前提：后台在途");
    let other_id = app.tabs[1].id;
    assert_ne!(other_id, tid);

    // 后台期间切页（生产里就是 Ctrl+Tab，切页臂没有 busy 守卫）
    app.set_active_tab(1);
    dispatch(
        &mut app,
        Message::ReplaceAllRegexDone(tid, v, Ok((new_contents, count))),
    );

    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "x1 keep0");
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "a1 keep1",
        "回报不许写进活动页——那是另一页"
    );
    assert!(!app.busy, "回报必须收口 busy");
    assert!(
        app.status.contains("1"),
        "应报告替换 1 处：{:?}",
        app.status
    );
}

#[test]
fn p342_regex_replace_all_report_is_dropped_when_the_page_changed() {
    // 同一格的另一半：`apply_edit` 只挡 `active_load` 不挡 busy ⇒ 后台算着的时候
    // 用户还能在当前页继续打字。旧写法拿那份旧结果整文覆盖，打进去的字就没了。
    let mut app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("a1 keep"));
    app.regex_enabled = true;
    app.find_query = r"a(\d)".to_owned();
    app.replace_query = "x$1".to_owned();
    let (tid, v) = (app.tab().id, app.tab().version);
    let (new_contents, count) =
        editpad_core::replace_all_regex("a1 keep", r"a(\d)", "x$1", true).unwrap();
    dispatch(&mut app, Message::ReplaceAll);
    assert!(app.busy);

    // 后台期间同一页又打了一字（busy 不挡编辑）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!!".into())));
    let typed = app.cur_handle.borrow().doc.to_text();
    dispatch(
        &mut app,
        Message::ReplaceAllRegexDone(tid, v, Ok((new_contents, count))),
    );

    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        typed,
        "版本对不上＝这份旧结果必须整份丢弃，不许盖掉刚打进去的字"
    );
    assert!(!app.busy, "被丢弃的回报也要收口 busy");
    assert!(
        app.status.contains("结果未应用") || app.status.contains("result not applied"),
        "丢弃要出声，不能静默：{:?}",
        app.status
    );
}

#[test]
fn p342_regex_replace_all_report_for_a_closed_tab_is_dropped() {
    // 第三种：发起页在后台期间被关掉 ⇒ 无账可记，丢弃并出声，别把结果倒进幸存页。
    let mut app = app_with_tabs(2); // 页 0 脏，页 1 新建
    app.set_active_tab(0);
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("a1 keep0"));
    app.regex_enabled = true;
    app.find_query = r"a(\d)".to_owned();
    app.replace_query = "x$1".to_owned();
    let (tid, v) = (app.tab().id, app.tab().version);
    let (new_contents, count) =
        editpad_core::replace_all_regex("a1 keep0", r"a(\d)", "x$1", true).unwrap();
    dispatch(&mut app, Message::ReplaceAll);
    let survivor = app.tabs[1].id;
    assert_ne!(survivor, tid);
    dispatch(&mut app, Message::ConfirmCloseTabDiscard(0));
    let before = app.cur_handle.borrow().doc.to_text();

    dispatch(
        &mut app,
        Message::ReplaceAllRegexDone(tid, v, Ok((new_contents, count))),
    );
    assert_eq!(app.tabs[0].id, survivor, "夹具前提：只剩幸存页");
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        before,
        "发起页已关，旧结果不许落到幸存页上"
    );
    assert!(!app.busy, "丢弃也要收口 busy");
}
#[test]
fn step_prev_from_selected_match_jumps_back_in_one_press() {
    // 光标/选区正落在命中上时，「查找上一个」必须一步跳到上一处——
    // 旧实现以光标（命中末尾）为原点，第一按会重新选中当前命中
    let (mut app, _path) = loaded_real_file_app("step-prev");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("aXbXc"));
    }
    app.find_visible = true;
    app.find_query = "X".to_owned();
    let hits = vec![
        editpad_core::MatchPos {
            line: 0,
            col: 1,
            len_chars: 1,
        },
        editpad_core::MatchPos {
            line: 0,
            col: 3,
            len_chars: 1,
        },
    ];
    let seq = app.find_seq;
    app.find_scan = Some(seq);
    dispatch(&mut app, Message::FindScanDone(seq, scanned(hits)));

    dispatch(&mut app, Message::FindNext); // 选中第 1 个命中
    dispatch(&mut app, Message::FindNext); // 选中第 2 个命中
    dispatch(&mut app, Message::FindPrev);
    assert_eq!(app.match_idx, Some(0), "从第 2 个命中一步回到第 1 个");

    // 「下一个」语义不变：以命中末尾为原点继续向后
    dispatch(&mut app, Message::FindNext);
    assert_eq!(app.match_idx, Some(1));
}

#[test]
fn whole_word_replace_all_and_scan_filter() {
    // 整词模式：全部替换走整词路径（concat 内部的 cat 不动）；
    // 扫描命中表经 filter_whole_word 过滤词内命中
    let (mut app, _path) = loaded_real_file_app("whole-word");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("cat concat cat"));
    }
    app.find_visible = true;
    app.find_query = "cat".to_owned();
    app.replace_query = "dog".to_owned();
    dispatch(&mut app, Message::WholeWordToggled(true));
    assert!(app.whole_word, "开关应置位");
    // 开关排队的扫描 Task 被 dispatch 丢弃：模拟扫描已完成，
    // 否则「扫描在途禁全部替换」守卫会拦截下面的 ReplaceAll
    app.find_scan = None;

    // 全部替换（整词路径）：首尾两个独立 cat 被替换
    dispatch(&mut app, Message::ReplaceAll);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "dog concat dog",
        "concat 内部的 cat 不得被替换"
    );
    assert!(app.status.contains("已替换 2 处"), "实际 {:?}", app.status);

    // 扫描过滤语义：替换后唯一剩余的 cat 在 concat 内部，
    // 整词过滤应将其剔除
    let doc = app.cur_handle.borrow().doc.clone();
    let hits = editpad_core::find_all_document(&doc, "cat", true);
    assert_eq!(hits.len(), 1);
    let filtered = editpad_core::filter_whole_word(&doc, hits);
    assert!(filtered.is_empty(), "词内命中应被过滤");
}

#[test]
fn p70_regex_replace_current_zero_width_expands_not_literal_fallback() {
    // 零宽命中（如 a*/b* 的空匹配）：旧实现 selected_text() 为 None
    // 时静默回落字面 replace_current——拿正则串当字面量匹配。钉死：
    // 按位置展开替换文本（$0 引用）。
    let (mut app, _path) = loaded_real_file_app("p70-zero-width");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("abc"));
    }
    app.regex_enabled = true;
    app.find_query = r"b*".to_owned();
    app.replace_query = "-$0-".to_owned();

    // 命中表直接注入：b* 在 col 1 的零宽匹配（空命中 len_chars=0）
    let hits = vec![editpad_core::MatchPos {
        line: 0,
        col: 1,
        len_chars: 0,
    }];
    let seq = app.find_seq;
    app.find_scan = Some(seq);
    dispatch(&mut app, Message::FindScanDone(seq, scanned(hits)));

    dispatch(&mut app, Message::ReplaceCurrentRegex);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "a-b-bc",
        "零宽命中应在原位展开替换文本（b 被 $0 引用）"
    );
    assert!(app.tab().dirty);
}

#[test]
fn p63_autosave_must_skip_contract() {
    // 写前判定纯函数契约：期望戳缺失不拦截；期望已知时以差异为准
    let t0 = std::time::SystemTime::UNIX_EPOCH;
    let t1 = t0 + std::time::Duration::from_secs(1);
    assert!(!autosave_must_skip(None, Some((t1, 5))), "从未记录无从比对");
    assert!(
        !autosave_must_skip(Some((t0, 5)), Some((t0, 5))),
        "一致放行"
    );
    assert!(
        autosave_must_skip(Some((t0, 5)), Some((t1, 5))),
        "mtime 变化拒写"
    );
    assert!(
        autosave_must_skip(Some((t0, 5)), Some((t0, 6))),
        "size 变化拒写"
    );
    assert!(
        autosave_must_skip(Some((t0, 5)), None),
        "文件被外部删除同样拒写（提示条会给出明确失败提示）"
    );
}

// ---------- P10 后台查找扫描 ----------

#[test]
fn find_scan_stream_emits_exactly_one_done_with_matches() {
    let payload = FindScanPayload {
        seq: 42,
        doc: editpad_core::Document::from_str("foo\nbar foo\n"),
        query: "foo".to_owned(),
        case_sensitive: true,
        regex: false,
        cancelled: Arc::new(AtomicBool::new(false)),
        debounce_ms: 10,
    };
    // 恰好一条完成消息（函数直接返回它）
    let message = block_on(drive_find_scan(payload, |doc, q, cs, _rx| {
        editpad_core::find_all_document(doc, q, cs)
    }));
    match &message {
        Message::FindScanDone(seq, hits) => {
            assert_eq!(*seq, 42);
            assert_eq!(
                hits.hits(),
                vec![
                    editpad_core::MatchPos {
                        line: 0,
                        col: 0,
                        len_chars: 3
                    },
                    editpad_core::MatchPos {
                        line: 1,
                        col: 4,
                        len_chars: 3
                    },
                ]
            );
        }
        other => panic!("应为 FindScanDone，实际 {other:?}"),
    }
}

#[test]
fn find_scan_cancelled_task_skips_scanning_and_replies_empty() {
    // 新输入排队时会把上一代的取消标志置位；被作废的任务醒来即退出，
    // 不浪费一次全文扫描，但仍回一条空结果消息保持「恰好一条」语义
    let flag = Arc::new(AtomicBool::new(false));
    flag.store(true, Ordering::Relaxed);
    let payload = FindScanPayload {
        seq: 3,
        doc: editpad_core::Document::from_str("target target"),
        query: "target".to_owned(),
        case_sensitive: true,
        regex: false,
        cancelled: flag,
        debounce_ms: 10,
    };
    let message = block_on(drive_find_scan(payload, |doc, q, cs, _rx| {
        editpad_core::find_all_document(doc, q, cs)
    }));
    match message {
        Message::FindScanDone(seq, hits) => {
            assert_eq!(seq, 3);
            assert!(hits.is_empty(), "被取消的任务不得产出命中");
        }
        other => panic!("应为 FindScanDone，实际 {other:?}"),
    }
}

#[test]
fn find_scan_survives_panic_and_still_replies() {
    // 扫描函数崩溃也必须回消息（空表），否则查找栏永久停在「查找中…」
    let payload = FindScanPayload {
        seq: 7,
        doc: editpad_core::Document::new(),
        query: "x".to_owned(),
        case_sensitive: false,
        regex: false,
        cancelled: Arc::new(AtomicBool::new(false)),
        debounce_ms: 10,
    };
    let message = block_on(drive_find_scan(
        payload,
        |_doc, _q, _cs, _rx| -> Vec<editpad_core::MatchPos> { panic!("模拟扫描崩溃") },
    ));
    match &message {
        Message::FindScanDone(seq, hits) => {
            assert_eq!(*seq, 7);
            assert!(hits.is_empty(), "panic 兜底应回空命中表");
        }
        other => panic!("应为 FindScanDone，实际 {other:?}"),
    }
}

/// P211（O-8）：等待扫描结果**不得占住调用线程**。
///
/// `Task::perform` 的 future 跑在 futures 线程池（规模 ≈ 逻辑核数）上，
/// 旧实现用 `std::sync::mpsc::Receiver::recv()` 阻塞等待：查找框每敲一键
/// 排一条链，12 键/秒就能把 worker 占满，而同一个池还承载加载流/心跳/
/// 自动保存——表现是大文件加载与心跳提交被排队（第 149 轮记过同病根）。
///
/// 判据不测耗时、只测结构：单次 poll 即返回 `Pending`，且**此刻 scan 还
/// 没被调用**。旧的阻塞实现给不出这个形状——它的 poll 只能等工作线程跑完
/// （scan 已执行、结果已到手）才返回，那时已经是 `Ready`。
#[test]
fn find_scan_future_parks_instead_of_blocking_the_worker() {
    use iced::futures::task::{noop_waker, Context};
    use std::future::Future;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::Poll;
    let started = Arc::new(AtomicBool::new(false));
    let payload = FindScanPayload {
        seq: 11,
        doc: editpad_core::Document::new(),
        query: "x".to_owned(),
        case_sensitive: false,
        regex: false,
        cancelled: Arc::new(AtomicBool::new(false)),
        debounce_ms: 150,
    };
    let probe = started.clone();
    let mut fut = std::pin::pin!(drive_find_scan(payload, move |_doc, _q, _cs, _rx| {
        probe.store(true, Ordering::Relaxed);
        vec![editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 1,
        }]
    }));
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    let first = fut.as_mut().poll(&mut cx);
    assert!(
        matches!(first, Poll::Pending),
        "首 poll 必须立刻让出线程，实际 {first:?}"
    );
    assert!(
        !started.load(Ordering::Relaxed),
        "等待期间不得在本线程上跑扫描（旧实现的 recv 会一直堵到扫描结束）"
    );

    // 结果落地后仍须能收尾（waker 是 no-op，故这里手动续 poll）
    std::thread::sleep(std::time::Duration::from_millis(400));
    let second = fut.as_mut().poll(&mut cx);
    match second {
        Poll::Ready(Message::FindScanDone(seq, hits)) => {
            assert_eq!(seq, 11);
            assert_eq!(hits.hits().len(), 1, "扫描结果应原样带回");
        }
        other => panic!("防抖窗过后应产出 FindScanDone，实际 {other:?}"),
    }
}

#[test]
fn find_scan_results_are_filtered_by_sequence_number() {
    let mut app = Editpad::default();
    // 两份可区分的命中表：过期投递不得覆盖已采纳/待采纳的状态
    let hit_a = || {
        vec![editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 1,
        }]
    };
    let hit_b = || {
        vec![editpad_core::MatchPos {
            line: 1,
            col: 4,
            len_chars: 1,
        }]
    };
    /// 测试内派发：显式丢弃 Task（update 的返回值仅运行时消费）
    fn dispatch(app: &mut Editpad, message: Message) {
        let _ = app.update(message);
    }

    app.find_visible = true;

    // 排队 → 采纳当前序号的结果
    dispatch(&mut app, Message::FindQueryChanged("a".into()));
    assert_eq!(app.find_scan, Some(1), "查询变化应排队一次后台扫描");
    dispatch(&mut app, Message::FindScanDone(1, scanned(hit_a())));
    assert_eq!(app.matches.hits(), hit_a());
    assert_eq!(app.find_scan, None, "结果采纳后在途标记应清除");
    assert_eq!(app.match_idx, None, "新结果后跳转游标复位");

    // 已消费的序号再回来（重复投递）不得二次生效
    dispatch(&mut app, Message::FindScanDone(1, scanned(hit_b())));
    assert_eq!(app.matches.hits(), hit_a());

    // 新输入换新序号；重扫期间保留旧命中（防闪烁），但旧序号的迟到结果不许覆盖
    dispatch(&mut app, Message::FindQueryChanged("ab".into()));
    assert_eq!(app.find_scan, Some(2));
    dispatch(&mut app, Message::FindScanDone(1, scanned(hit_b())));
    assert_eq!(app.matches.hits(), hit_a(), "过期结果必须被丢弃、不得覆盖");
    dispatch(&mut app, Message::FindScanDone(2, scanned(hit_b())));
    assert_eq!(app.matches.hits(), hit_b());
    assert_eq!(app.find_scan, None);

    // 大小写切换同样触发重扫
    dispatch(&mut app, Message::CaseToggled(true));
    assert_eq!(app.find_scan, Some(3));

    // 文档编辑（查找栏开着时）触发重扫
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert_eq!(app.find_scan, Some(4));

    // 关闭查找栏 = 取消：清结果且在途结果作废
    dispatch(&mut app, Message::FindToggled);
    assert_eq!(app.find_scan, None);
    assert!(app.matches.is_empty());
    dispatch(&mut app, Message::FindScanDone(4, scanned(hit_a())));
    assert!(app.matches.is_empty(), "取消后的迟到结果必须被丢弃");

    // Esc 关栏同样取消（注意：上一步关栏的取消已把序号推到 5，本次排队为 6）
    app.find_visible = true;
    dispatch(&mut app, Message::FindQueryChanged("abc".into()));
    assert_eq!(app.find_scan, Some(6));
    dispatch(&mut app, Message::BarsDismissed);
    assert_eq!(app.find_scan, None);
    dispatch(&mut app, Message::FindScanDone(6, scanned(hit_a())));
    assert!(app.matches.is_empty());

    // 清空查询 = 取消而非空表扫描（BarsDismissed 取消后序号为 7，本次排队 8）
    app.find_visible = true;
    dispatch(&mut app, Message::FindQueryChanged("q".into()));
    assert_eq!(app.find_scan, Some(8));
    dispatch(&mut app, Message::FindScanDone(8, scanned(hit_a())));
    assert_eq!(app.matches.hits(), hit_a());
    dispatch(&mut app, Message::FindQueryChanged(String::new()));
    assert_eq!(app.find_scan, None);
    assert!(app.matches.is_empty());
    dispatch(&mut app, Message::FindScanDone(8, scanned(hit_a())));
    assert!(
        app.matches.is_empty(),
        "清空查询取消后，同号迟到结果也必须被丢弃"
    );
}

#[test]
fn find_next_while_scanning_reports_progress_not_stale_jump() {
    let mut app = Editpad::default();
    app.find_visible = true;
    app.find_query = "zzz".into();

    // 有结果在途：不基于过期命中表跳转
    app.find_scan = Some(9);
    app.matches = Rc::new(scanned(vec![editpad_core::MatchPos {
        line: 0,
        col: 0,
        len_chars: 3,
    }]));
    let _ = app.update(Message::FindNext);
    assert_eq!(app.status, "查找中…", "扫描在途时 Enter 应提示进度");

    // 无结果且无在途扫描：懒补排一次扫描而不是误报「无匹配」
    let mut fresh = Editpad::default();
    fresh.find_visible = true;
    fresh.find_query = "zzz".into();
    let _ = fresh.update(Message::FindNext);
    assert!(fresh.find_scan.is_some(), "Enter 应懒触发一次后台扫描");
}

// ---------- P26 跨行查询（CRLF 文档上的选区还原与替换当前） ----------

/// 构造一个已加载 CRLF 文档的应用，返回 (应用, 文档快照)。
fn crlf_find_app() -> (Editpad, editpad_core::Document) {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/t/crlf.txt")),
    );
    let seq = app.job_seq;
    let doc = editpad_core::Document::from_str("first\r\nsecond\r\nthird");
    dispatch(
        &mut app,
        Message::Loaded(seq, Ok((doc.clone(), String::new(), "UTF-8".to_owned()))),
    );
    (app, doc)
}

#[test]
fn multiline_match_selects_across_lines_on_crlf_document() {
    let (mut app, doc) = crlf_find_app();
    app.find_visible = true;
    // 用户输入转义序列：\n 解析为真实换行 → 查询含换行、跨行匹配
    dispatch(&mut app, Message::FindQueryChanged("st\\nse".into()));
    assert!(app.find_scan.is_some(), "查询变化应排队后台扫描");

    // 用与后台线程相同的核心函数产出命中表，再按协议回填
    let query = unescape_query("st\\nse");
    let hits = editpad_core::find_all_document(&doc, &query, true);
    assert_eq!(
        hits,
        vec![editpad_core::MatchPos {
            line: 0,
            col: 3,
            len_chars: 5
        }],
        "命中跨度应为显示口径 5（2 字符 + 1 次跨行 + 2 字符），不是原始字符数 6"
    );
    let seq = app.find_scan.unwrap();
    dispatch(&mut app, Message::FindScanDone(seq, scanned(hits)));
    assert!(app.matches.hits().len() == 1);

    // 跳到该命中：选区必须跨行且恰好覆盖「st\r\nse」（\r\n 只算一格）
    dispatch(&mut app, Message::FindNext);
    assert_eq!(app.status, "第 1/1 处匹配");
    let selected = app.cur_handle.borrow().selected_text();
    assert_eq!(
        selected.as_deref(),
        Some("st\r\nse"),
        "跨行选区应包含文档真实的 \\r\\n，而不是多走/少走一格"
    );
}

#[test]
fn replace_current_replaces_multiline_match_in_crlf_document() {
    let (mut app, doc) = crlf_find_app();
    app.find_visible = true;
    dispatch(&mut app, Message::FindQueryChanged("st\\nse".into()));
    let query = unescape_query("st\\nse");
    let seq = {
        let hits = editpad_core::find_all_document(&doc, &query, true);
        let s = app.find_scan.unwrap();
        dispatch(&mut app, Message::FindScanDone(s, scanned(hits)));
        s
    };
    let _ = seq;
    dispatch(&mut app, Message::FindNext);
    dispatch(&mut app, Message::ReplaceQueryChanged("-".into()));

    // 替换当前：选区文本 st\r\nse 与查询 st\nse 行尾归一后判等才可替换。
    // （P26 前的行为：字面比较判不等 → 误跳下一个、文档不动。）
    dispatch(&mut app, Message::ReplaceCurrent);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        // "second" 被吃掉开头 "se" 后剩 "cond"，不是 "ond"
        "fir-cond\r\nthird",
        "跨行命中应被整体替换为替换文本"
    );
    assert!(app.tab().dirty);

    // 可撤销：替换走 insert_str 快照链
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "first\r\nsecond\r\nthird"
    );
}

/// 查询里的 `\n` 能通过 token 口径命中文档实际的 LS/PS/VT 等异体行界；
/// 跳到命中后按「替换当前」必须真的替掉，不能因行尾归一后的字符串不等而跳过。
#[test]
fn replace_current_replaces_multiline_match_across_exotic_break() {
    let original = "first\u{2028}second\u{2029}third";
    let mut app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str(original));
    app.find_visible = true;
    dispatch(&mut app, Message::FindQueryChanged("st\\nse".into()));
    let query = unescape_query("st\\nse");
    let seq = app.find_scan.expect("查询变化应排队扫描");
    let hits = editpad_core::find_all_document(&app.cur_handle.borrow().doc, &query, true);
    assert_eq!(hits.len(), 1, "夹具：跨 LS 的命中必须存在");
    dispatch(&mut app, Message::FindScanDone(seq, scanned(hits)));
    dispatch(&mut app, Message::FindNext);
    assert_eq!(
        app.cur_handle.borrow().selected_text().as_deref(),
        Some("st\u{2028}se"),
        "选区应覆盖原文真实的 LS 行界"
    );
    dispatch(&mut app, Message::ReplaceQueryChanged("-".into()));

    dispatch(&mut app, Message::ReplaceCurrent);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "fir-cond\u{2029}third",
        "替换当前应消化真实选区，未命中的 PS 行界原样保留"
    );
    assert!(app.tab().dirty);
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(app.cur_handle.borrow().doc.to_text(), original);
}

/// 全部替换与查找面板共用换行单元口径：跨 LS 的查询确实替换一处，不再
/// 「面板一处、替换零件」。
#[test]
fn replace_all_replaces_multiline_match_across_exotic_break() {
    let mut app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str(
            "first\u{2028}second\u{2029}third",
        ));
    app.find_query = "st\nse".into();
    app.replace_query = "-".into();
    let _ = app.update(Message::ReplaceAll);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "fir-cond\u{2029}third"
    );
    assert_eq!(app.status, "已替换 1 处");
    assert!(app.tab().dirty);
}

// ---------- P11 全部替换（rope 流式路径） ----------

#[test]
fn replace_all_swaps_document_and_sets_dirty() {
    let mut app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("foo bar foo\nfoo"));
    app.find_visible = true;
    app.find_query = "foo".into();
    app.replace_query = "baz".into();

    let _ = app.update(Message::ReplaceAll);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "baz bar baz\nbaz",
        "全部替换应改写文档内容"
    );
    assert!(app.tab().dirty, "全部替换后必须置脏");
    assert_eq!(app.status, "已替换 3 处");

    // 无命中时不改文档也不置脏
    let mut app2 = Editpad::default();
    app2.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("untouched"));
    app2.find_query = "zzz".into();
    app2.replace_query = "x".into();
    let _ = app2.update(Message::ReplaceAll);
    assert_eq!(app2.cur_handle.borrow().doc.to_text(), "untouched");
    assert!(!app2.tab().dirty);
    assert_eq!(app2.status, "已替换 0 处");
}

#[test]
fn replace_all_is_blocked_while_scan_in_flight() {
    // P10 守卫在 P11 新路径上仍然生效：扫描在途时的全文快照可能过期
    let mut app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("keep me"));
    app.find_query = "me".into();
    app.replace_query = "you".into();
    app.find_scan = Some(11);
    let _ = app.update(Message::ReplaceAll);
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "keep me",
        "后台扫描在途时不得执行全部替换"
    );
    assert!(!app.tab().dirty);
}

// ---------- P123：视口命中高亮与选中带入 ----------

#[test]
fn find_scan_done_syncs_viewport_highlights_and_close_clears() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("cat concat cat"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(&mut app, Message::FindToggled);
    assert!(app.find_visible);
    dispatch(&mut app, Message::FindQueryChanged("cat".into()));
    let scan_seq = app.find_scan.expect("查询变化应排队扫描");
    dispatch(
        &mut app,
        Message::FindScanDone(
            scan_seq,
            scanned(vec![
                editpad_core::MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 3,
                },
                editpad_core::MatchPos {
                    line: 0,
                    col: 11,
                    len_chars: 3,
                },
            ]),
        ),
    );
    assert_eq!(
        app.cur_handle.borrow().find_hl.hits().len(),
        2,
        "扫描完成后命中表同步进编辑器高亮层"
    );
    // 关栏清空（cancel_find_scan 收口）
    dispatch(&mut app, Message::FindToggled);
    assert!(app.cur_handle.borrow().find_hl.is_empty());
}

#[test]
fn find_bar_open_prefills_selection_as_query() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("hello world"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app.cur_handle.borrow_mut().select_span(0, 6, 5); // 选中 "world"
    dispatch(&mut app, Message::FindToggled);
    assert_eq!(app.find_query, "world", "开栏带入选中文本");
    // 清掉选区后重开栏：无选区不覆盖已有查询（关栏不清编辑器选区）
    dispatch(&mut app, Message::FindToggled); // 关
    app.cur_handle.borrow_mut().anchor = None;
    dispatch(&mut app, Message::FindToggled); // 开
    assert_eq!(app.find_query, "world", "无选区开栏保留原查询");
}

// ---------- A8：在文件中查找（Phase 2 接线） ----------

/// 与 find_scan.rs 的 collect_excerpts 同口径的直测：tempdir 树上跑
/// fif_scan_dir（真文件系统），钉住遍历排除、二进制跳过、摘录预计算
/// 与封顶截断。
#[test]
fn fif_scan_dir_walks_tree_skips_binary_and_truncates() {
    use crate::find_scan::{fif_scan_dir, FifScanPayload};
    let dir = scratch_dir("fif-scan");
    fs_create_dir_all(&dir);
    std::fs::write(dir.join("a.txt"), "needle here\nno match\nneedle two").unwrap();
    std::fs::create_dir_all(dir.join(".hidden")).unwrap();
    std::fs::write(dir.join(".hidden/h.txt"), "needle hidden").unwrap();
    std::fs::create_dir_all(dir.join("node_modules")).unwrap();
    std::fs::write(dir.join("node_modules/n.txt"), "needle noise").unwrap();
    // 二进制文件（NUL）：load_file 拒绝 → 跳过不中断
    std::fs::write(dir.join("bin.dat"), b"ne\x00edle").unwrap();

    let mk = |max_total: usize, max_per: usize| FifScanPayload {
        seq: 1,
        dir: dir.clone(),
        query: "needle".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        progress: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        max_files: 100,
        max_total_hits: max_total,
        max_hits_per_file: max_per,
        filter: Default::default(),
    };

    let (results, truncated, failed) = fif_scan_dir(&mk(100, 100));
    assert!(!truncated);
    assert_eq!(failed, 0, "字面模式不存在运行期失败");
    assert_eq!(
        results.len(),
        1,
        "只有 a.txt 命中（隐藏/噪音目录/二进制全跳过）"
    );
    assert!(results[0].path.ends_with("a.txt"));
    assert_eq!(results[0].hits.len(), 2);
    assert!(results[0].hits[0].excerpt.contains("needle"), "摘录预计算");

    // 总命中封顶：截断明示
    let (results, truncated, _) = fif_scan_dir(&mk(1, 100));
    assert!(truncated, "总命中达封顶即截断");
    assert!(!results.is_empty());

    // 单文件封顶：不仅要把命中截到 max_hits_per_file，还必须把这件事报告为
    // 截断。总上限这里仍是 100（实际只命中两处）；仅仅修裁切结果而不置位
    // truncated，正是面板显示「1000 处」却静默少了其余命中的回归来源。
    let (results, per_file_truncated, _) = fif_scan_dir(&mk(100, 1));
    assert!(results.iter().all(|f| f.hits.len() <= 1));
    assert_eq!(results[0].hits.len(), 1, "单文件命中应被截到上限");
    assert!(
        per_file_truncated,
        "单文件取满 max_hits_per_file 也必须报告截断，即使总命中远未到上限"
    );

    // 取消标志：直接返回空
    let cancelled = mk(100, 100);
    cancelled
        .cancelled
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(fif_scan_dir(&cancelled), (Vec::new(), false, 0));

    let _ = std::fs::remove_dir_all(&dir);
}

/// 替换预览（Phase 4 第一半）：只统计不落盘；已打开页跳过。M1/E2 起
/// SaveEncoding 覆盖 UTF-16LE/BE，UTF-16 文件不再被当作不支持格式跳过。
#[test]
fn fif_replace_preview_counts_without_writing_and_skips_only_open_files() {
    use crate::find_scan::{fif_replace_preview, FifReplacePreviewPayload};
    let dir = scratch_dir("fif-preview");
    fs_create_dir_all(&dir);
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    let u = dir.join("utf16.txt");
    std::fs::write(&a, "cat\nconcat\n").unwrap();
    std::fs::write(&b, "cat cat\n").unwrap();
    // UTF-16LE BOM + "cat"：loader 认，E1 起 core 有 UTF-16 写盘目标
    std::fs::write(&u, [0xFF, 0xFE, b'c', 0, b'a', 0, b't', 0]).unwrap();

    let open_paths: std::collections::HashSet<String> =
        std::iter::once(editpad_core::lexical_path_key(&b)).collect();
    let payload = FifReplacePreviewPayload {
        seq: 1,
        paths: vec![a.clone(), b.clone(), u.clone()],
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: true,
        open_paths,
    };
    let preview = fif_replace_preview(&payload);
    assert_eq!(preview.files, 2, "a.txt 与 UTF-16 的 u 都可替换");
    assert_eq!(
        preview.replacements, 2,
        "a 整词只算独立 cat（concat 不算），加 u 的一处"
    );
    assert_eq!(preview.skipped, 1, "只跳过已打开页 b");
    assert_eq!(preview.failed, 0);

    // 可替换清单是「全部替换」的唯一依据：路径 + 写前快照
    assert_eq!(preview.targets.len(), 2);
    assert_eq!(preview.targets[0].path, a);
    assert_eq!(
        preview.targets[0].encoding,
        editpad_core::SaveEncoding::Utf8
    );
    assert_eq!(preview.targets[1].path, u);
    assert_eq!(
        preview.targets[1].encoding,
        editpad_core::SaveEncoding::Utf16Le,
        "预览必须识别 UTF-16 目标（写盘带 BOM）"
    );
    assert_eq!(preview.targets[0].len, std::fs::metadata(&a).unwrap().len());
    assert_eq!(
        preview.targets[0].modified,
        std::fs::metadata(&a).unwrap().modified().ok(),
        "写前快照取的就是预览读到的 mtime"
    );

    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "cat\nconcat\n",
        "预览不许写盘"
    );
    assert!(!dir.join("a.txt.bak").exists(), "预览连备份都不许产生");
    assert_eq!(
        std::fs::read(&u).unwrap(),
        [0xFF, 0xFE, b'c', 0, b'a', 0, b't', 0],
        "预览不许改写 UTF-16 文件"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 落盘（Phase 4 第二半）：预览认可的文件才写；先写同目录 `.bak` 再原子
/// 保存，备份里是替换前的原样。
#[test]
fn fif_replace_all_writes_bak_then_saves_target() {
    use crate::find_scan::{
        fif_replace_all, fif_replace_preview, FifReplaceAllPayload, FifReplaceApplied,
        FifReplacePreviewPayload,
    };
    let dir = scratch_dir("fif-apply");
    fs_create_dir_all(&dir);
    let a = dir.join("a.txt");
    std::fs::write(&a, "cat\nconcat\n").unwrap();
    // 同目录里另一个也命中查询、但**不在预览清单**里的文件：落盘不许碰它
    let other = dir.join("c.txt");
    std::fs::write(&other, "cat\n").unwrap();

    let preview = fif_replace_preview(&FifReplacePreviewPayload {
        seq: 1,
        paths: vec![a.clone()],
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: true,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(preview.files, 1);

    let applied = fif_replace_all(&FifReplaceAllPayload {
        seq: 1,
        targets: preview.targets,
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: true,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(
        applied,
        FifReplaceApplied {
            files: 1,
            replacements: 1,
            skipped: 0,
            failed: 0,
            failed_paths: Vec::new(),
            history_error: None,
        }
    );
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "fox\nconcat\n");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt.bak")).unwrap(),
        "cat\nconcat\n",
        "备份必须是替换前的磁盘原样"
    );
    assert_eq!(
        std::fs::read_to_string(&other).unwrap(),
        "cat\n",
        "没进预览清单的文件一个字节都不许动"
    );
    assert!(
        !dir.join("c.txt.bak").exists(),
        "没进预览清单的文件也不该有备份"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 写前复核：预览之后文件被改过（大小相同、mtime 不同也要拦住）就跳过，
/// 且跳过发生在备份之前——不会留下一个和现状无关的 .bak。
#[test]
fn fif_replace_all_skips_file_changed_after_preview() {
    use crate::find_scan::{
        fif_replace_all, fif_replace_preview, FifReplaceAllPayload, FifReplaceApplied,
        FifReplacePreviewPayload,
    };
    let dir = scratch_dir("fif-apply-mtime");
    fs_create_dir_all(&dir);
    let a = dir.join("a.txt");
    std::fs::write(&a, "cat\ncat\n").unwrap();

    let preview = fif_replace_preview(&FifReplacePreviewPayload {
        seq: 1,
        paths: vec![a.clone()],
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(preview.files, 1);

    // 等长改写 + 显式把 mtime 推后：大小一模一样，只有时间戳能识别这次变化
    std::fs::write(&a, "cat\nfox\n").unwrap();
    let file = std::fs::OpenOptions::new().write(true).open(&a).unwrap();
    file.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(3600))
        .unwrap();
    drop(file);

    let applied = fif_replace_all(&FifReplaceAllPayload {
        seq: 1,
        targets: preview.targets,
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(
        applied,
        FifReplaceApplied {
            files: 0,
            replacements: 0,
            skipped: 1,
            failed: 0,
            failed_paths: Vec::new(),
            history_error: None,
        }
    );
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "cat\nfox\n",
        "被改过的文件一个字节都不许动"
    );
    assert!(
        !dir.join("a.txt.bak").exists(),
        "跳过发生在备份之前，不留无关备份"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 保存失败不落盘：目标只读（Windows 上 rename 覆盖被拒）时该文件计失败，
/// 正文保持原样；备份已经在保存之前写好——这正是「回退靠备份」的形态。
// clippy::permissions_set_readonly_false 的口径是 Unix（去掉只读位 = 人人可写）；
// 本夹具依赖的是 Windows 的只读属性语义（rename 覆盖只读目标被拒），CI 也只在
// Windows 上跑这些用例，故按本平台语义放行。
#[allow(clippy::permissions_set_readonly_false)]
#[test]
fn fif_replace_all_save_failure_leaves_file_untouched() {
    use crate::find_scan::{
        fif_replace_all, fif_replace_preview, FifReplaceAllPayload, FifReplacePreviewPayload,
    };
    let dir = scratch_dir("fif-apply-fail");
    fs_create_dir_all(&dir);
    let a = dir.join("a.txt");
    std::fs::write(&a, "cat\n").unwrap();

    let preview = fif_replace_preview(&FifReplacePreviewPayload {
        seq: 1,
        paths: vec![a.clone()],
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(preview.files, 1);

    let mut perms = std::fs::metadata(&a).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&a, perms).unwrap();

    let applied = fif_replace_all(&FifReplaceAllPayload {
        seq: 1,
        targets: preview.targets,
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });

    // 先还原可写，否则 Windows 上删不掉这份夹具
    let mut perms = std::fs::metadata(&a).unwrap().permissions();
    perms.set_readonly(false);
    std::fs::set_permissions(&a, perms).unwrap();

    assert_eq!(applied.files, 0, "保存失败不许记成已替换");
    assert_eq!(applied.failed, 1);
    assert_eq!(
        applied.failed_paths,
        vec![a.clone()],
        "失败文件要进摘要清单，只报数量没法让人去修"
    );
    assert_eq!(
        std::fs::read_to_string(&a).unwrap(),
        "cat\n",
        "原子写失败：目标文件保持旧内容"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt.bak")).unwrap(),
        "cat\n",
        "备份在保存之前落地，失败也留档"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// N-15：正则**运行期**失败的文件必须单独计数，不能混进「零命中」。
/// 旧写法 `.unwrap_or_default()` 让整批文件都没跑完时面板写「无匹配」——
/// 一个坏查询被伪装成了一个好答案。
/// 落盘按原编码写回：GBK 文件仍是 GBK 字节、UTF-8(BOM) 仍带 BOM，
/// 备份里是替换前的原始字节。编码判定只此一份（SaveEncoding），不在
/// 替换路径另开一套。
#[test]
fn fif_replace_all_writes_back_in_the_original_encoding() {
    use crate::find_scan::{
        fif_replace_all, fif_replace_preview, FifReplaceAllPayload, FifReplacePreviewPayload,
    };
    let dir = scratch_dir("fif-apply-encoding");
    fs_create_dir_all(&dir);
    // "中文 cat\n" 的 GBK 字节（中文 = D6 D0 CE C4）
    let gbk = dir.join("gbk.txt");
    let gbk_old = [0xD6u8, 0xD0, 0xCE, 0xC4, b' ', b'c', b'a', b't', b'\n'];
    let gbk_new = [0xD6u8, 0xD0, 0xCE, 0xC4, b' ', b'f', b'o', b'x', b'\n'];
    std::fs::write(&gbk, gbk_old).unwrap();
    // UTF-8 BOM + "cat\n"
    let bom = dir.join("bom.txt");
    let bom_old = [0xEFu8, 0xBB, 0xBF, b'c', b'a', b't', b'\n'];
    let bom_new = [0xEFu8, 0xBB, 0xBF, b'f', b'o', b'x', b'\n'];
    std::fs::write(&bom, bom_old).unwrap();

    let preview = fif_replace_preview(&FifReplacePreviewPayload {
        seq: 1,
        paths: vec![gbk.clone(), bom.clone()],
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(preview.files, 2, "两种编码都该判为可替换");
    assert_eq!(preview.skipped, 0);

    let applied = fif_replace_all(&FifReplaceAllPayload {
        seq: 1,
        targets: preview.targets,
        query: "cat".into(),
        replacement: "fox".into(),
        case_sensitive: true,
        regex: false,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!((applied.files, applied.failed), (2, 0));
    assert_eq!(
        std::fs::read(&gbk).unwrap(),
        gbk_new,
        "GBK 不许被转成 UTF-8"
    );
    assert_eq!(std::fs::read(&bom).unwrap(), bom_new, "BOM 必须保留");
    assert_eq!(std::fs::read(dir.join("gbk.txt.bak")).unwrap(), gbk_old);
    assert_eq!(std::fs::read(dir.join("bom.txt.bak")).unwrap(), bom_old);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 正则档落盘：组引用（$1 等）与预览走同一个 Matcher 展开，替换的是真实
/// 命中文本，不是把替换串当字面量写进去。
#[test]
fn fif_replace_all_expands_regex_groups() {
    use crate::find_scan::{
        fif_replace_all, fif_replace_preview, FifReplaceAllPayload, FifReplacePreviewPayload,
    };
    let dir = scratch_dir("fif-apply-regex");
    fs_create_dir_all(&dir);
    let a = dir.join("a.txt");
    std::fs::write(&a, "a1 b2\n").unwrap();

    let preview = fif_replace_preview(&FifReplacePreviewPayload {
        seq: 1,
        paths: vec![a.clone()],
        query: r"([a-z])(\d)".into(),
        replacement: "$2$1".into(),
        case_sensitive: true,
        regex: true,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!((preview.files, preview.replacements), (1, 2));

    let applied = fif_replace_all(&FifReplaceAllPayload {
        seq: 1,
        targets: preview.targets,
        query: r"([a-z])(\d)".into(),
        replacement: "$2$1".into(),
        case_sensitive: true,
        regex: true,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!((applied.files, applied.replacements), (1, 2));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "1a 2b\n");
    let _ = std::fs::remove_dir_all(&dir);
}
/// 失败清单封顶：失败总数照实报，路径只留前 20 条（面板不被一次坏权限撑爆）。
#[test]
fn fif_replace_all_caps_the_failed_path_list() {
    use crate::find_scan::{
        fif_replace_all, FifReplaceAllPayload, FifReplaceTarget, FIF_MAX_REPORTED_FAILURES,
    };
    let targets: Vec<FifReplaceTarget> = (0..FIF_MAX_REPORTED_FAILURES + 5)
        .map(|i| FifReplaceTarget {
            path: PathBuf::from(format!("C:/dir/{i}.txt")),
            len: 1,
            modified: None,
            encoding: editpad_core::SaveEncoding::Utf8,
        })
        .collect();
    let applied = fif_replace_all(&FifReplaceAllPayload {
        seq: 1,
        targets,
        // 编译不出来的正则：整批在 matcher 那一步就失败，正好走记失败清单的路
        query: "(".into(),
        replacement: "x".into(),
        case_sensitive: true,
        regex: true,
        whole_word: false,
        open_paths: std::collections::HashSet::new(),
    });
    assert_eq!(applied.failed, FIF_MAX_REPORTED_FAILURES + 5, "总数照实");
    assert_eq!(
        applied.failed_paths.len(),
        FIF_MAX_REPORTED_FAILURES,
        "路径清单封顶"
    );
    assert!(applied.failed_paths[0].ends_with("0.txt"));
}

/// FIF 点命中时「这一页已经开着吗」必须与打开管线同一把尺（`tab_already_open`）。
///
/// 改前逐字比路径串：以 `C:\doc\Notes.TXT` 打开的页，FIF 从磁盘读回
/// `C:\doc\notes.txt`（磁盘上的真实大小写）时认不出是同一页 ⇒ 落到
/// `request_open`；那边用 `normalized_path_key` 认出已打开、只切页不装载
/// ⇒ 点了命中既不跳转，还留下一份永不兑现的 `pending_fif_goto`。
#[cfg(windows)]
#[test]
fn fif_goto_recognises_an_open_page_through_a_case_variant_path() {
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from(r"C:\doc\Notes.TXT")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("alpha\nbeta\ngamma"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 再改一笔＝脏页：`request_open` 认回已打开页时连静默重载都不会发生，
    // 于是「什么都没发生」这半边最干净。
    dispatch(&mut app, Message::Edit(EditOp::InsertText("x".into())));
    assert!(app.tab().dirty, "夹具：页是脏的");
    let covered_id = app.tab().id;
    assert_eq!(
        app.tab().path.as_deref(),
        Some(Path::new(r"C:\doc\Notes.TXT")),
        "夹具：页路径保留打开时的大小写写法"
    );

    app.fif_dir = Some(PathBuf::from(r"C:\doc"));
    app.fif_results = vec![crate::find_scan::FileHits {
        // 与页路径**只差大小写**＝同一文件在 Windows 上的两种写法
        path: PathBuf::from(r"C:\doc\notes.txt"),
        hits: vec![crate::find_scan::FileHit {
            pos: editpad_core::MatchPos {
                line: 1,
                col: 0,
                len_chars: 4,
            },
            excerpt: "beta".to_owned(),
        }],
    }];

    dispatch(&mut app, Message::FifGoto(0, 0));
    assert_eq!(app.tab().id, covered_id, "同一文件不许被当成未开页新开一份");
    assert!(
        app.pending_fif_goto.is_none(),
        "已开页的跳转该当场兑现，不许留下待兑现意图，实际 {:?}",
        app.pending_fif_goto
    );
    assert_eq!(
        app.cur_handle.borrow().selection_display_len(),
        Some(4),
        "命中必须被选中（只切页不选中＝点了没反应）"
    );
}

/// 状态机：「全部替换」必须先有预览；落盘期间 busy 挡住开页/编辑；
/// 结算后预览被消费、摘要留在面板上，迟到/重复的回报不生效。
#[test]
fn fif_replace_all_requires_preview_and_settles_once() {
    use crate::find_scan::{FifReplaceApplied, FifReplacePreview, FifReplaceTarget};
    let mut app = Editpad::default();
    // 没有预览 ⇒ 不排队（视图里按钮也不出现，判据同源）
    dispatch(&mut app, Message::FifReplaceAll);
    assert!(app.fif_apply_scan.is_none(), "无预览不许落盘");
    assert!(!app.busy);

    app.fif_visible = true;
    app.find_query = "cat".into();
    app.fif_dir = Some(PathBuf::from("C:/dir"));
    app.fif_replace_preview = Some(FifReplacePreview {
        files: 1,
        replacements: 1,
        skipped: 0,
        failed: 0,
        targets: vec![FifReplaceTarget {
            path: PathBuf::from("C:/dir/a.txt"),
            len: 4,
            modified: None,
            encoding: editpad_core::SaveEncoding::Utf8,
        }],
    });
    dispatch(&mut app, Message::FifReplaceAll);
    assert_eq!(app.fif_apply_scan, Some(1), "有预览即可落盘");
    assert!(app.busy, "批量写盘期间挡住开页/编辑");
    assert_eq!(
        app.status,
        app.t(editpad_core::Key::FifReplaceRunning).to_owned()
    );

    let applied = FifReplaceApplied {
        files: 1,
        replacements: 1,
        skipped: 0,
        failed: 0,
        failed_paths: Vec::new(),
        history_error: None,
    };
    dispatch(&mut app, Message::FifReplaceAllDone(1, applied.clone()));
    assert!(!app.busy, "结算后放开护栏");
    assert!(app.fif_apply_scan.is_none());
    assert!(
        app.fif_replace_preview.is_none(),
        "预览已被这次落盘消费，数字不再承诺"
    );
    assert_eq!(
        app.fif_replace_applied.as_ref(),
        Some(&applied),
        "摘要留在面板上"
    );
    assert!(
        app.status.contains("已替换"),
        "状态栏说已经发生的事：{}",
        app.status
    );

    // 重复/迟到的同代回报：既不重复生效，也不替别人清 busy
    app.busy = true;
    dispatch(
        &mut app,
        Message::FifReplaceAllDone(
            1,
            FifReplaceApplied {
                files: 0,
                replacements: 0,
                skipped: 0,
                failed: 1,
                failed_paths: Vec::new(),
                history_error: None,
            },
        ),
    );
    assert_eq!(
        app.fif_replace_applied.as_ref(),
        Some(&applied),
        "旧回报不许覆盖摘要"
    );
    assert!(app.busy, "无关的 busy 不许被迟到回报清掉");
    app.busy = false;
}
#[test]
fn fif_scan_dir_counts_files_that_failed_to_match() {
    use crate::find_scan::{fif_scan_dir, FifScanPayload};
    let dir = scratch_dir("fif-failed");
    fs_create_dir_all(&dir);
    // 触发构造取自 core 的同款用例：歧义分割确定性触限（默认上限 100 万步）
    let pathological = "ab".repeat(60);
    std::fs::write(dir.join("a.txt"), &pathological).unwrap();
    std::fs::write(dir.join("b.txt"), &pathological).unwrap();
    // 一个短文件不触限且**真的命中**（`ab` 只走到「无命中」，证明不了结果
    // 通道还活着）→ 证明计数不是「所有文件都算失败」的假象
    std::fs::write(dir.join("short.txt"), "abc").unwrap();

    let mk = || FifScanPayload {
        seq: 1,
        dir: dir.clone(),
        query: "(a|b|ab)*(?>c)".into(),
        case_sensitive: true,
        regex: true,
        whole_word: false,
        cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        progress: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        max_files: 100,
        max_total_hits: 100,
        max_hits_per_file: 100,
        filter: Default::default(),
    };

    let (results, truncated, failed) = fif_scan_dir(&mk());
    assert_eq!(failed, 2, "两个长文件触限，短文件不算");
    assert_eq!(results.len(), 1, "未失败的文件照常出结果");
    assert_eq!(results[0].hits.len(), 1);
    assert!(results[0].path.ends_with("short.txt"));
    assert!(!truncated, "触限不是封顶，两件事分开记");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fif_filter_edits_rescan_and_invalidate_replacement_preview() {
    let dir = scratch_dir("fif-filter-rescan");
    fs_create_dir_all(&dir);
    let mut app = loaded_txt_app();
    app.fif_visible = true;
    app.find_visible = true;
    app.find_query = "needle".into();
    app.fif_dir = Some(dir);
    app.fif_scan = Some(42);
    app.fif_preview_seq = 7;
    app.fif_preview_scan = Some(7);
    app.fif_replace_preview = Some(Default::default());

    dispatch(
        &mut app,
        Message::FifIncludeChanged("*.rs; *.md, build/**\n".into()),
    );
    assert_eq!(app.fif_include, "*.rs; *.md, build/**\n");
    assert_ne!(app.fif_scan, Some(42), "包含变化必须排队新一代扫描");
    assert!(app.fif_scan.is_some());
    assert_eq!(app.fif_preview_seq, 8, "旧替换预览立即作废");
    assert!(app.fif_replace_preview.is_none());
    assert!(app.fif_preview_scan.is_none());

    app.fif_scan = Some(43);
    app.fif_preview_seq = 9;
    app.fif_replace_preview = Some(Default::default());
    dispatch(&mut app, Message::FifExcludeChanged("dist/**".into()));
    assert_eq!(app.fif_exclude, "dist/**");
    assert_ne!(app.fif_scan, Some(43), "排除变化同样触发重扫");
    assert!(app.fif_scan.is_some());
    assert_eq!(app.fif_preview_seq, 10);
    assert!(app.fif_replace_preview.is_none());

    assert_eq!(
        crate::find_scan::split_filter_patterns("*.rs; *.md, build/**\n\n  "),
        vec!["*.rs", "*.md", "build/**"],
        "分号、逗号和换行分隔，空项丢弃"
    );
}

#[test]
fn find_in_files_toggle_scan_done_and_seq_guard() {
    let mut app = Editpad::default();
    // 未命名页：无目录锚点，开启后面板可见但目录为 None
    dispatch(&mut app, Message::FindInFilesToggled);
    assert!(app.fif_visible && app.find_visible, "开启即带开查找栏");
    assert!(!app.find_all_visible, "同槽互斥");
    assert!(app.fif_dir.is_none(), "未命名页无目录锚点");
    // 再按 = 关闭
    dispatch(&mut app, Message::FindInFilesToggled);
    assert!(!app.fif_visible);

    // 完成回填 + 过期序号丢弃
    dispatch(&mut app, Message::FindInFilesToggled);
    app.fif_scan = Some(7);
    let fh = crate::find_scan::FileHits {
        path: PathBuf::from("C:/doc/a.txt"),
        hits: vec![crate::find_scan::FileHit {
            pos: editpad_core::MatchPos {
                line: 0,
                col: 0,
                len_chars: 3,
            },
            excerpt: "abc".into(),
        }],
    };
    dispatch(&mut app, Message::FifScanDone(8, vec![fh.clone()], true, 0));
    assert!(app.fif_results.is_empty(), "过期序号的结果丢弃");
    dispatch(&mut app, Message::FifScanDone(7, vec![fh], true, 0));
    assert_eq!(app.fif_results.len(), 1, "当前代结果回填");
    assert!(app.fif_truncated);
    assert!(app.status.contains("封顶"), "截断明示上状态栏");

    // 匹配失败数优先于封顶：坏正则能让整批文件都没跑完
    app.fif_scan = Some(9);
    dispatch(&mut app, Message::FifScanDone(9, Vec::new(), true, 3));
    assert_eq!(app.fif_failed, 3);
    assert!(
        app.status.contains("匹配失败") && app.status.contains('3'),
        "失败计数上状态栏，且不得被封顶文案盖掉：{}",
        app.status
    );
}

/// A8 那条「目录模式下文档导航禁用」只做在**按钮那一侧**（`view/find_panel.rs`
/// 的 `doc_nav`），而同一个动作还有两条腿没闸：查找框的 `on_submit`（Enter）与
/// 热键 `find_next`／`find_prev`——两条都直接进 `step_match`，而动的是文档命中表
/// ＝目录结果之外的另一套数据源。本用例钉三条腿现在都归模式管。
#[test]
fn enter_in_fif_mode_searches_the_directory_instead_of_stepping_document_hits() {
    let (mut app, path) = loaded_real_file_app("fif-enter");
    {
        let mut ed = app.cur_handle.borrow_mut();
        ed.reset_document(editpad_core::Document::from_str("aXbXc"));
    }
    app.find_visible = true;
    app.find_query = "X".to_owned();
    let seq = app.find_seq;
    app.find_scan = Some(seq);
    dispatch(
        &mut app,
        Message::FindScanDone(
            seq,
            scanned(vec![
                editpad_core::MatchPos {
                    line: 0,
                    col: 1,
                    len_chars: 1,
                },
                editpad_core::MatchPos {
                    line: 0,
                    col: 3,
                    len_chars: 1,
                },
            ]),
        ),
    );
    assert_eq!(app.matches.hits().len(), 2, "夹具自证：文档命中表灌起来了");

    dispatch(&mut app, Message::FindInFilesToggled);
    assert!(app.fif_visible, "夹具自证：进了目录模式");
    assert_eq!(
        app.fif_dir.as_deref(),
        path.parent(),
        "夹具自证：目录锚在当前页所在目录"
    );
    assert_eq!(app.match_idx, None, "夹具自证：还没步进过");
    let before = {
        let ed = app.cur_handle.borrow();
        (ed.cursor, ed.anchor, ed.doc.to_text())
    };

    // ---- 缺陷一：Enter 把正文选区跳走了（两颗按钮早就灰了，这一击没闸）----
    let fif_seq_before = app.fif_seq;
    dispatch(&mut app, Message::FindNext);
    assert_eq!(app.match_idx, None, "目录模式下 Enter 不许步进文档命中");
    let after = {
        let ed = app.cur_handle.borrow();
        (ed.cursor, ed.anchor, ed.doc.to_text())
    };
    assert_eq!(
        before, after,
        "正文·选区·文档逐字节不动（改前选区跳到第 1 个命中）"
    );
    assert!(
        !app.status.contains("处匹配"),
        "状态栏不许报文档命中计数：{}",
        app.status
    );
    // 这一击做的是这个模式自己的动作：重排一次目录扫描（代次前进＝真的排了）
    assert_eq!(app.fif_seq, fif_seq_before + 1, "Enter 应走目录搜索那一路");
    assert_eq!(app.fif_scan, Some(app.fif_seq), "排上的就是刚起的这一代");

    // ---- 反面对照：退出目录模式后同一击照常步进文档命中（闸门不许过宽）----
    dispatch(&mut app, Message::FindInFilesToggled);
    assert!(!app.fif_visible, "夹具自证：已退出目录模式");
    dispatch(&mut app, Message::FindNext);
    assert_eq!(app.match_idx, Some(0), "文档模式下 Enter 照选中第 1 个命中");
    let ed = app.cur_handle.borrow();
    assert_ne!((ed.cursor, ed.anchor), (before.0, before.1), "选区该跟着动");
}

/// 同一族里的**第二格**，夹具与观察量都不同：命中表为空时 `step_match` 走的是
/// 那支「懒触发」，而它当时直接调 `schedule_find_scan()`（文档侧那一路），
/// 绕过了模式派发的 `schedule_active_scan()`。点亮 `find_scanning()` 的代价不在
/// 查找栏里，而在**别的入口**上：〔全部替换〕〔跨标签全部替换〕两条臂只看这个
/// 标志就静默早退，而它们的热键路径同样不闸 ⇒ 用户按了没反应也没一句话。
/// 本用例与上一条各钉一支：摘掉闸门时两条红点互不顶班。
#[test]
fn enter_in_fif_mode_with_empty_hit_table_queues_no_document_scan() {
    let mut app = Editpad::default();
    app.find_visible = true;
    app.fif_visible = true;
    app.find_query = "X".to_owned();
    app.find_scan = None;
    app.matches = std::rc::Rc::new(crate::FindHitTable::default());
    app.fif_dir = std::env::temp_dir().into();
    assert!(app.matches.hits().is_empty(), "夹具自证：文档命中表为空");
    assert!(!app.find_scanning(), "夹具自证：此刻没有文档扫描在途");

    let fif_seq = app.fif_seq;
    dispatch(&mut app, Message::FindNext);
    assert!(
        !app.find_scanning(),
        "目录模式下的 Enter 不得排**文档**扫描（改前它点亮 find_scanning，\n        于是〔全部替换〕两条臂静默早退）"
    );
    assert_eq!(app.fif_seq, fif_seq + 1, "这一击该归目录那一侧");
    assert_eq!(app.fif_scan, Some(app.fif_seq), "排上的就是刚起的这一代");

    // 正对照：退出目录模式后同一击确实会排文档扫描（懒触发那支照旧活着，
    // 挡住「目录模式的闸门顺手把文档模式的懒触发也关掉」这种过宽修法）
    app.fif_visible = false;
    app.find_scan = None;
    dispatch(&mut app, Message::FindNext);
    assert!(app.find_scanning(), "文档模式下懒触发该排一次文档扫描");
}

#[test]
fn find_in_files_hotkey_f12_and_goto_open_tab() {
    use crate::find_scan::{FileHit, FileHits};
    // F12 默认分发
    let msg = handle_key_defaults(
        keyboard::Key::Named(keyboard::key::Named::F12),
        keyboard::Modifiers::empty(),
    );
    assert!(
        matches!(msg, Some(Message::FindInFilesToggled)),
        "F12 默认分发 find_in_files"
    );

    // 已开页命中：切换 + select_span 选中命中跨度
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("xx ab yy"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app.fif_results = vec![FileHits {
        path: PathBuf::from("C:/doc/a.txt"),
        hits: vec![FileHit {
            pos: editpad_core::MatchPos {
                line: 0,
                col: 3,
                len_chars: 2,
            },
            excerpt: "ab".into(),
        }],
    }];
    dispatch(&mut app, Message::FifGoto(0, 0));
    {
        let h = app.cur_handle.borrow();
        assert_eq!(
            h.ordered_selection()
                .map(|(s, e)| (s.line, s.col, e.line, e.col)),
            Some((0, 3, 0, 5)),
            "命中跨度被选中"
        );
    }

    // 未开页：登记待跳转 + 走打开管线，Loaded 结算后选中命中
    app.fif_results = vec![FileHits {
        path: PathBuf::from("C:/doc/other.txt"),
        hits: vec![FileHit {
            pos: editpad_core::MatchPos {
                line: 2,
                col: 4,
                len_chars: 3,
            },
            excerpt: "hit".into(),
        }],
    }];
    dispatch(&mut app, Message::FifGoto(0, 0));
    assert!(app.active_load.is_some(), "未开页触发打开管线");
    assert_eq!(
        app.pending_fif_goto
            .as_ref()
            .map(|(_, l, c, n)| (*l, *c, *n)),
        Some((2, 4, 3))
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("aa\nbb\nxx hit yy"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    assert!(app.pending_fif_goto.is_none(), "Loaded 结算一次性消费");
    let h = app.cur_handle.borrow();
    assert_eq!(
        h.ordered_selection()
            .map(|(s, e)| (s.line, s.col, e.line, e.col)),
        Some((2, 4, 2, 7)),
        "装载完成后选区落在命中上"
    );
}

// ---------- A8 Phase 3：边界批 ----------

/// 空目录 / 全被排除 / 不存在的根：扫描空结果且不误报截断；
/// GBK 文件经编码嗅探正常命中；正则模式与 CRLF 文件口径正确。
#[test]
fn fif_scan_dir_boundary_dirs_encodings_and_regex() {
    use crate::find_scan::{fif_scan_dir, FifScanPayload};
    let mk = |dir, regex| FifScanPayload {
        seq: 1,
        dir,
        query: "needle".into(),
        case_sensitive: true,
        regex,
        whole_word: false,
        cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        progress: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        max_files: 100,
        max_total_hits: 100,
        max_hits_per_file: 100,
        filter: Default::default(),
    };

    // 空目录：空结果、无截断
    let empty = scratch_dir("fif-empty");
    fs_create_dir_all(&empty);
    let (results, truncated, _) = fif_scan_dir(&mk(empty.clone(), false));
    assert!(
        results.is_empty() && !truncated,
        "空目录 = 空结果不误报截断"
    );
    let _ = std::fs::remove_dir_all(&empty);

    // 全被排除（只有隐藏目录 + 噪音目录）：同样空结果
    let excluded = scratch_dir("fif-excluded");
    fs_create_dir_all(&excluded.join(".hidden"));
    fs_create_dir_all(&excluded.join("node_modules"));
    std::fs::write(excluded.join(".hidden/x.txt"), "needle").unwrap();
    std::fs::write(excluded.join("node_modules/x.txt"), "needle").unwrap();
    let (results, truncated, _) = fif_scan_dir(&mk(excluded.clone(), false));
    assert!(results.is_empty() && !truncated);
    let _ = std::fs::remove_dir_all(&excluded);

    // 不存在的根：静默空结果
    let (results, truncated, _) = fif_scan_dir(&mk(std::path::PathBuf::from("Z:/no/such"), false));
    assert!(results.is_empty() && !truncated);

    // GBK 编码文件：load_file 兜底解码 → 中文查询命中（编码嗅探继承）
    let gbk = scratch_dir("fif-gbk");
    // "中文 needle" 的 GBK 字节：中=D6D0 文=C4FA，其余 ASCII 原样
    std::fs::write(gbk.join("gbk.txt"), b"\xD6\xD0\xCE\xC4 needle").unwrap();
    let mut payload = mk(gbk.clone(), false);
    payload.query = "needle".into();
    let (results, _, _) = fif_scan_dir(&payload);
    assert_eq!(results.len(), 1, "GBK 文件参与扫描");
    payload.query = "中".into();
    let (results, _, _) = fif_scan_dir(&payload);
    assert_eq!(results.len(), 1, "GBK 兜底解码后中文查询命中");
    let _ = std::fs::remove_dir_all(&gbk);

    // 正则模式 + CRLF 文件：命中行号按 \r\n 行界计。
    // "needle \w+" 命中行 1 的 "needle two"（行 2 的 needle 在行尾，
    // 后随行界无 \w+ 可配——正好钉住跨行正则不误吞行界）
    let crlf = scratch_dir("fif-crlf");
    std::fs::write(crlf.join("c.txt"), "one\r\nneedle two\r\nthree needle").unwrap();
    let mut payload = mk(crlf.clone(), true);
    payload.query = r"needle \w+".into();
    let (results, _, _) = fif_scan_dir(&payload);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].hits.len(), 1);
    assert_eq!(results[0].hits[0].pos.line, 1, "CRLF 行界口径");
    let _ = std::fs::remove_dir_all(&crlf);
}

/// 处理器边界：选择目录被取消（None）= busy 清零但目录不动；
/// 查找栏关闭 = FIF 面板随栏隐藏 + 目录扫描取消；查询为空时开启
/// FIF = 不排扫描（面板提示先输入查询）。
#[test]
fn fif_handlers_dir_pick_cancel_and_bar_close_teardown() {
    let mut app = Editpad::default();

    // FifDirPicked(None)：busy 清零、目录保持
    app.busy = true;
    app.fif_dir = Some(PathBuf::from("C:/keep"));
    dispatch(&mut app, Message::FifDirPicked(None));
    assert!(!app.busy, "对话框取消也要清 busy");
    assert_eq!(app.fif_dir.as_deref(), Some(Path::new("C:/keep")));

    // 查询为空时开启 FIF：不排队扫描（面板给提示）
    app.find_query.clear();
    dispatch(&mut app, Message::FindInFilesToggled);
    assert!(app.fif_visible && app.fif_scan.is_none(), "空查询不排扫描");

    // 关查找栏 = FIF 随栏隐藏 + 在途扫描取消
    app.fif_scan = Some(3);
    dispatch(&mut app, Message::FindToggled);
    assert!(!app.find_visible && !app.fif_visible, "面板随栏隐藏");
    assert!(app.fif_scan.is_none(), "在途目录扫描取消");
}

/// 附加光标集与 FIF 互不干扰（只读搜索特性不触碰文档/光标/多光标态）。
#[test]
fn fif_scan_touches_neither_document_nor_cursors() {
    use crate::editor::{CursorPos, ExtraCursor};
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("content"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app.cur_handle.borrow_mut().extra_cursors = vec![ExtraCursor {
        cursor: CursorPos { line: 0, col: 3 },
        anchor: None,
    }];
    app.fif_visible = true;
    app.fif_dir = Some(PathBuf::from("C:/no/such"));
    dispatch(&mut app, Message::FindQueryChanged("x".into()));
    let h = app.cur_handle.borrow();
    assert!(h.has_multi(), "FIF 查询触发不折叠多光标");
    assert_eq!(h.doc.to_text(), "content", "FIF 不触碰文档");
    assert_eq!(h.cursor, CursorPos { line: 0, col: 0 }, "FIF 不动主光标");
}

// ---------- P150：查找轻浮层（居中 + 不挤占正文） ----------

fn app_with_lines(lines: usize) -> Editpad {
    let mut app = Editpad::default();
    app.viewport_size = (1024.0, 768.0); // 与真实窗口同尺寸（卡片宽度钳制要用）
    dispatch(&mut app, Message::FileDropped(PathBuf::from("C:/p150.txt")));
    let seq = app.job_seq;
    let text: String = "1\n".repeat(lines);
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str(&text),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app
}

/// P150：查找 UI 从「底部整宽停靠行」改为「窗口中间定宽轻浮层」——
/// 正文高度不随查找栏开关变化（修前查找行会把正文挤矮），且卡片水平居中。
#[test]
fn p150_find_overlay_centered_and_does_not_shrink_editor() {
    let mut app = app_with_lines(12);
    let off = ViewTree::layout_default(&app).editor_body();

    dispatch(&mut app, Message::FindToggled);
    assert!(app.find_visible, "Ctrl+F 应打开查找");
    let on = ViewTree::layout_default(&app).editor_body();
    assert_eq!(
        (off.y, off.height),
        (on.y, on.height),
        "查找浮层不得挤占正文（修前为底部停靠行，正文被压矮）"
    );

    // 卡片：宽度贴近 FIND_CARD_W、水平居中于窗口
    let card = ViewTree::layout_default(&app).find_layer_card();
    let center_x = card.x + card.width * 0.5;
    let center_y = card.y + card.height * 0.5;
    eprintln!("[P150] 卡片 = {card:?} 中心 = ({center_x:.1},{center_y:.1})");
    assert!(
        (center_x - 512.0).abs() < 2.0,
        "查找浮层应水平居中，实际中心 x = {center_x:.1}"
    );
    assert!(
        (center_y - 384.0).abs() < 60.0,
        "查找浮层应出现在窗口中间，实际中心 y = {center_y:.1}"
    );

    // 结果面板开态同样不占正文（面板在卡片内滚动）
    app.find_all_visible = true;
    let panel = ViewTree::layout_default(&app).editor_body();
    assert_eq!(
        (off.y, off.height),
        (panel.y, panel.height),
        "结果面板开态也必须留在浮层内，不得挤占正文"
    );

    // 关栏后浮层消失（节点回到基线）
    dispatch(&mut app, Message::FindToggled);
    assert!(!app.find_visible);
    let after = ViewTree::layout_default(&app).editor_body();
    assert_eq!((off.y, off.height), (after.y, after.height));
}

/// P151：程序化聚焦应用内文本框（查找框/命令面板/重命名）时，**正文编辑器
/// 必须交出输入焦点**——编辑器核心的 `focused` 只在鼠标按下时更新，程序化
/// 聚焦不经过鼠标，于是同一个 IME 组字事件被两处消费：预编辑串在文本框与
/// 正文各画一份（用户复现「怎么有两个」），**上屏文本还会被编辑器吃进文档**
/// （在查找框里打中文 = 改正文）。
#[test]
fn p151_programmatic_text_field_focus_releases_editor_ime() {
    use crate::editor::ImeCommit;
    use crate::state::PaletteMode;

    let mut app = app_with_lines(3);

    // 查找栏：打开 → 正文交出焦点（不吃预编辑、不吃上屏）
    dispatch(&mut app, Message::FindToggled);
    assert!(app.find_visible);
    assert!(
        !app.cur_handle.borrow().focused,
        "查找框接管焦点后正文不得再持有 IME 焦点"
    );
    assert!(
        !app.cur_handle.borrow_mut().ime_preedit("ni".to_owned()),
        "正文不得消费预编辑串（否则查找框与正文各画一份）"
    );
    assert_eq!(
        app.cur_handle.borrow_mut().ime_commit("你好"),
        ImeCommit::Ignored,
        "正文不得消费上屏事件"
    );
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "1\n1\n1\n",
        "上屏文本绝不能落进文档"
    );

    // 关闭（× 同路径）→ 焦点还给正文，IME 恢复可用
    dispatch(&mut app, Message::FindToggled);
    assert!(!app.find_visible);
    assert!(app.cur_handle.borrow().focused, "关栏后正文应重新持有焦点");
    assert!(app.cur_handle.borrow_mut().ime_preedit("ni".to_owned()));

    // Esc 收起路径同口径
    dispatch(&mut app, Message::FindToggled);
    assert!(!app.cur_handle.borrow().focused);
    dispatch(&mut app, Message::BarsDismissed);
    assert!(!app.find_visible);
    assert!(app.cur_handle.borrow().focused, "Esc 收起后焦点应回正文");

    // 命令面板同口径（P129 也是程序化聚焦）
    dispatch(&mut app, Message::PaletteToggled(PaletteMode::Commands));
    assert!(app.palette_visible);
    assert!(
        !app.cur_handle.borrow().focused,
        "命令面板接管焦点后正文应让出"
    );
    dispatch(&mut app, Message::PaletteToggled(PaletteMode::Commands));
    assert!(!app.palette_visible);
    assert!(app.cur_handle.borrow().focused);
}

/// 用户复报二连：①查找浮层必须能**拖开**（固定居中会遮住正文目标行，
/// 只看得到浮层底下看不到内容）；②关栏后状态栏左下的「第 N/M 处匹配」
/// 必须一起消失（修前关栏、点空白都不消失）。
#[test]
fn find_overlay_drags_and_clears_its_status_on_close() {
    let mut app = app_with_lines(3);
    app.viewport_size = (1024.0, 768.0);
    dispatch(&mut app, Message::FindToggled);
    assert!(app.find_visible);
    assert!(app.find_pos.is_none(), "未拖动时应走默认位置");
    let default = app.default_find_pos();

    // 按下拖动条 → 第一个移动事件只定锚、不平移，此后按逐帧增量平移
    dispatch(&mut app, Message::FindDragStart);
    dispatch(&mut app, Message::FindCursorMoved(Point::new(600.0, 300.0)));
    assert!(
        app.find_pos.is_none(),
        "定锚那一拍不该平移浮层（P209 惰性锚定）：{:?}",
        app.find_pos
    );
    dispatch(&mut app, Message::FindCursorMoved(Point::new(700.0, 350.0)));
    let moved = app.find_pos.expect("拖动后应持有显式位置");
    assert!(
        (moved.x - (default.x + 100.0)).abs() < 0.01,
        "x 未按增量平移：{moved:?}"
    );
    assert!(
        (moved.y - (default.y + 50.0)).abs() < 0.01,
        "y 未按增量平移：{moved:?}"
    );
    dispatch(&mut app, Message::FindDragEnd);

    // 拖出视野 → 钳制在窗口内；双击拖动条 → 复位默认
    dispatch(&mut app, Message::FindDragStart);
    dispatch(
        &mut app,
        Message::FindCursorMoved(Point::new(5000.0, 5000.0)),
    );
    dispatch(
        &mut app,
        Message::FindCursorMoved(Point::new(9000.0, 9000.0)),
    );
    assert_eq!(
        app.find_pos,
        Some(app.clamp_find_pos(Point::new(9000.0, 9000.0))),
        "拖动必须钳制在窗口内"
    );
    dispatch(&mut app, Message::FindDragEnd);
    dispatch(&mut app, Message::FindDragReset);
    assert!(app.find_pos.is_none(), "双击拖动条应复位到默认位置");

    // 结构核对：卡片左上角 ≡ find_pos（拖到左上角区域）
    dispatch(&mut app, Message::FindDragStart);
    dispatch(&mut app, Message::FindCursorMoved(Point::new(600.0, 300.0)));
    dispatch(&mut app, Message::FindCursorMoved(Point::new(200.0, 120.0)));
    dispatch(&mut app, Message::FindDragEnd);
    let pos = app.find_pos.expect("应持有位置");
    let card = ViewTree::layout_default(&app).find_layer_card();
    assert!(
        (card.x - pos.x).abs() < 1.0 && (card.y - pos.y).abs() < 1.0,
        "卡片位置应等于 find_pos：卡片 {card:?}，pos {pos:?}"
    );

    // 状态清理：× / Ctrl+F 关栏
    app.set_find_status("第 1/23 处匹配");
    dispatch(&mut app, Message::FindToggled);
    assert!(!app.find_visible);
    assert!(
        app.status.is_empty(),
        "关栏后查找进度应清除，实际 {:?}",
        app.status
    );
    // Esc 关栏同样清除
    dispatch(&mut app, Message::FindToggled);
    app.set_find_status("第 1/23 处匹配");
    dispatch(&mut app, Message::BarsDismissed);
    assert!(
        app.status.is_empty(),
        "Esc 关栏后查找进度应清除，实际 {:?}",
        app.status
    );
    // 换过别的状态则不得误清
    dispatch(&mut app, Message::FindToggled);
    app.set_find_status("第 1/23 处匹配");
    app.set_status("已保存");
    dispatch(&mut app, Message::FindToggled);
    assert_eq!(app.status, "已保存", "非查找状态不得被关栏误清");
}

// ---------- P153：点正文 → 查找框淡出 ----------

/// 点正文内容让查找框转半透明（用户点单「开启查找框之后点具体内容，
/// 查找框进入半透明」）：仅在栏开着时有意义；点回卡片 / 改查询 / 关栏
/// 都要复位，且淡出态不影响浮层布局（卡片框体不变）。
#[test]
fn p153_editor_click_dims_find_overlay_and_card_click_restores() {
    let mut app = app_with_lines(12);
    assert!(!app.find_dimmed, "初始应不透明");

    // 未开栏：点正文不进入淡出态（无框可淡）
    dispatch(&mut app, Message::EditorBodyPressed);
    assert!(!app.find_dimmed, "未开栏时点正文不应置淡出位");

    dispatch(&mut app, Message::FindToggled);
    assert!(app.find_visible && !app.find_dimmed, "开栏即不透明");

    // 点正文 → 淡出；重复点击幂等
    dispatch(&mut app, Message::EditorBodyPressed);
    assert!(app.find_dimmed, "栏开着时点正文应淡出");
    dispatch(&mut app, Message::EditorBodyPressed);
    assert!(app.find_dimmed, "连续点正文保持淡出（幂等）");

    // 淡出态下浮层布局不变：卡片仍是那一个定宽高卡片
    //（宽度口径与 `view::FIND_CARD_W` 一致 = 560；常量是 view 模块私有，
    //  测试里按 480..=600 区间认卡片，与 p150 的位置核对同口径）
    assert!(
        ViewTree::layout_default(&app)
            .find(|b| (480.0..=600.0).contains(&b.width) && b.height > 100.0)
            .is_some(),
        "淡出态下卡片框体应保持不变（仅背板透明度变化）"
    );

    // 点回卡片 → 复位
    dispatch(&mut app, Message::FindBoxPressed);
    assert!(!app.find_dimmed, "点回查找卡片应恢复不透明");

    // 在查询框里打字（焦点已回查找框）同样复位
    dispatch(&mut app, Message::EditorBodyPressed);
    assert!(app.find_dimmed);
    dispatch(&mut app, Message::FindQueryChanged("1".into()));
    assert!(!app.find_dimmed, "改查询即视为回到查找框操作");

    // 关栏清标记（重开恒为不透明）
    dispatch(&mut app, Message::EditorBodyPressed);
    assert!(app.find_dimmed);
    dispatch(&mut app, Message::FindToggled); // 关
    assert!(!app.find_dimmed, "关栏应清掉淡出标记");
    dispatch(&mut app, Message::FindToggled); // 开
    assert!(!app.find_dimmed, "重开查找框应为不透明");
}

/// P153 第四轮复报：**开查找框 → 打进数据 → 点正文中间 → 回查找框打字**
/// 之后，组字串在正文与查找框各画一份（上屏还可能落进文档）。
///
/// 序列化到状态上就是「正文控件的 `focused`（= 是否请求 IME 并内联画组字串）
/// 在回到查找框后仍为 true」：
/// * 点正文 → 正文控件 `pointer_focus(true)`；
/// * 点查找框 → 按下被 `PressObserver` 消费（必须消费，否则事件下传正文
///   再次夺焦），正文**收不到**「区外按下 = 交出焦点」的信号 → 保持 true。
///
/// 故 `FindBoxPressed` 必须显式把正文焦点让出去。本用例钉住这条——去掉
/// `pointer_focus(false)` 即变红。
#[test]
fn p153_returning_to_find_box_surrenders_editor_ime_focus() {
    let mut app = app_with_lines(12);
    dispatch(&mut app, Message::FindToggled);
    assert!(
        !app.cur_handle.borrow().focused,
        "开栏即让出正文焦点（P151）"
    );

    // 点正文：正文控件接管焦点（IME 归属正文）
    app.cur_handle.borrow_mut().pointer_focus(true);
    assert!(app.cur_handle.borrow().focused);

    // 点查找框（输入框/按钮/空白任意一处都发这条）：必须让出正文焦点
    dispatch(&mut app, Message::FindBoxPressed);
    assert!(
        !app.cur_handle.borrow().focused,
        "回到查找框后正文不得再持焦——否则组字串在正文与查找框各画一份，\
         上屏文本还可能被正文吃进文档"
    );

    // 反复来回仍成立（幂等）
    app.cur_handle.borrow_mut().pointer_focus(true);
    dispatch(&mut app, Message::FindBoxPressed);
    assert!(!app.cur_handle.borrow().focused);

    // 反向路径不受影响：点正文仍由控件自己接管焦点
    dispatch(&mut app, Message::EditorBodyPressed);
    assert!(
        app.find_dimmed,
        "点正文照旧淡出（View 层的淡出与焦点让出互不影响）"
    );
}

/// P209（O-7①）：查找浮层**开着**不等于**每帧追鼠标**。整窗 `Fill×Fill`
/// 的 `mouse_area` 每产出一条 `FindCursorMoved` 就是一次全窗 tiny-skia
/// 栅格化，而查找栏通常开几十秒、期间指针在正文里来回移动是常态——这条
/// 是空闲 CPU 的头号来源。改法：`on_move` 只在拖动态挂载。
///
/// `on_release` 反向保持常挂（本用例同时钉住）：按下与松开可能落在同一次
/// 事件批里（此时视图还没重建、监听位还没挂上），漏掉松开 = 浮层永久粘在
/// 光标上。一次点击一条消息的代价远小于那个症状。
#[test]
fn find_overlay_listens_to_mouse_moves_only_while_dragging() {
    let mut app = app_with_lines(3);
    app.viewport_size = (1024.0, 768.0);
    dispatch(&mut app, Message::FindToggled);
    let card = ViewTree::layout_default(&app).find_layer_card();
    // 卡片右下角内侧：确定落在整窗拖动层范围内，又不落在菜单/标签条上
    let p = Point::new(card.x + card.width - 20.0, card.y + card.height - 10.0);
    let moved = || iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: p });

    // 未拖动：移动事件不该出声
    let msgs = ViewTree::layout_default(&app).send(moved(), p);
    assert!(
        !msgs
            .iter()
            .any(|m| matches!(m, Message::FindCursorMoved(..))),
        "未拖动却收到 FindCursorMoved（整窗 on_move 没被门控）：{msgs:?}"
    );

    // 拖动中：同一条事件必须出声（否则门控变成了「拖不动」）
    dispatch(&mut app, Message::FindDragStart);
    let msgs = ViewTree::layout_default(&app).send(moved(), p);
    assert!(
        msgs.iter()
            .any(|m| matches!(m, Message::FindCursorMoved(..))),
        "拖动中却收不到 FindCursorMoved：{msgs:?}"
    );

    // 松开：监听位常挂，任何时刻都能收尾
    let msgs = ViewTree::layout_default(&app).send(
        iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
            iced::mouse::Button::Left,
        )),
        p,
    );
    assert!(
        msgs.iter().any(|m| matches!(m, Message::FindDragEnd)),
        "松开必须产出 FindDragEnd：{msgs:?}"
    );
}

/// P209 顺带修掉的用户可见缺陷：指针「没动过就按下」→ 浮层瞬跳。
///
/// 修前锚点取自 `find_cursor`（初值 `(0,0)`，只有整窗 `on_move` 会刷新）。
/// 用 Ctrl+F 开栏后把指针挪到拖动条上——若那期间没有任何一次移动事件
/// 落到 app 层（面板刚开、指针恰在条上），按下时锚点仍是 `(0,0)`，下一个
/// 移动事件便按「与原点之差」平移 = 数百像素跳位（P152 复报族同一片区域）。
/// 现在改惰性锚定：按下后的第一个移动事件只定锚、不平移。
#[test]
fn find_drag_start_without_prior_move_does_not_jump_the_overlay() {
    let mut app = app_with_lines(3);
    app.viewport_size = (1024.0, 768.0);
    dispatch(&mut app, Message::FindToggled);
    let default = app.default_find_pos();

    dispatch(&mut app, Message::FindDragStart);
    dispatch(&mut app, Message::FindCursorMoved(Point::new(700.0, 300.0)));
    assert_eq!(
        app.find_pos, None,
        "定锚那一拍不得平移（修前这里会跳到 default+(700,300) 并被钳到窗口角）"
    );

    dispatch(&mut app, Message::FindCursorMoved(Point::new(710.0, 305.0)));
    let p = app.find_pos.expect("定锚之后的移动应当跟手平移");
    assert!(
        (p.x - (default.x + 10.0)).abs() < 0.01 && (p.y - (default.y + 5.0)).abs() < 0.01,
        "跟手平移不对：{p:?}，default {default:?}"
    );
}

/// P301（第 208 轮立的 L-16 结案）：扫描完成那一口，UI 侧既不重算判序、也不抄整表。
///
/// 拷贝（n 条）；表长 1 千／5 万／50 万三档实测判序 999／49 999／**499 999** 对、拷贝
/// 1 千／5 万／**50 万** 条，查找框里连打 5 个字符就是 5 倍（50 万档＝2 499 995 对／
/// 2 500 000 条）。改后这两笔账都不再存在：**装载既不现场造表（判序 0 对）也不抄表
/// （拷贝 0 条）**——下面两句断言各盯一头，变异验证过它们不互相顶班。
#[test]
fn p301_scan_completion_never_rebuilds_or_copies_the_hit_table() {
    let n = 50_000usize;
    let doc = editpad_core::Document::from_str(&"x\n".repeat(n));
    assert_eq!(doc.line_count(), n + 1, "夹具自证：n 行 ＋ 幻影末行");

    // ① 真实生产入口：扫描 + 造表（含那遍 O(表长) 判序）都在后台线程里
    let payload = FindScanPayload {
        seq: 7,
        doc: doc.clone(),
        query: "x".to_owned(),
        case_sensitive: true,
        regex: false,
        cancelled: Arc::new(AtomicBool::new(false)),
        debounce_ms: 1,
    };
    let message = block_on(drive_find_scan(payload, |d, q, cs, _rx| {
        editpad_core::find_all_document(d, q, cs)
    }));
    let table = match &message {
        Message::FindScanDone(seq, table) => {
            assert_eq!(*seq, 7);
            table
        }
        other => panic!("应为 FindScanDone，实际 {other:?}"),
    };
    assert_eq!(table.hits().len(), n, "夹具自证：扫描确实产出 5 万条命中");
    assert!(table.windowable(), "夹具自证：判序随表算好且为真");

    // ② 装载这一口：不造表、不抄表，只多一次引用
    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/big.txt")),
    );
    let load_seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(load_seq, Ok((doc, String::new(), "UTF-8".to_owned()))),
    );
    app.find_visible = true;
    app.find_scan = Some(7);
    app.cur_handle.borrow().take_find_table_ui_builds();
    dispatch(&mut app, message);
    assert_eq!(
        app.cur_handle.borrow().take_find_table_ui_builds(),
        0,
        "扫描完成的装载不得在 UI 侧现场造表（改前每装一次＝一遍 O(表长) 判序）"
    );
    assert_eq!(app.matches.hits().len(), n, "命中必须原样到货");
    assert!(
        Rc::ptr_eq(&app.matches, &app.cur_handle.borrow().find_hl),
        "编辑器装的必须是同一份表，不是整表拷贝（改前 `matches.clone()` 抄 5 万条）"
    );
    assert_eq!(
        Rc::strong_count(&app.matches),
        2,
        "两个持有者（命中表与编辑器高亮层）各一份引用"
    );

    // ③ 正对照：现场造表那条路确实会被记账——否则上面那句 assert 是瞎的
    app.cur_handle
        .borrow_mut()
        .set_find_highlights(vec![editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 1,
        }]);
    assert_eq!(
        app.cur_handle.borrow().take_find_table_ui_builds(),
        1,
        "正对照：自建表必须被记到"
    );
}

/// 第 213 轮：跨页跳转之后，上一页的命中表不得留给当前页。
///
/// 命中表是**每窗口**的状态（`Editpad::matches`），而正文与高亮层是**每页**的。
/// 四条用户切页路径（NewTab／SwitchTabNext／SwitchTabPrev／SwitchTab）在
/// `set_active_tab` 之后都紧跟 `cancel_find_scan()`，唯独 `FifGoto` 那条跳页
/// 没有 ⇒ 查找栏开着时从「在文件中查找」面板跳进另一个已开页，`matches`
/// 仍是上一页的表，此时按 Enter 会拿**外地坐标**在当前页里跳（本页没有那一行
/// 也一样选），「替换当前」动的就是错字符却仍报成功。
#[test]
fn fif_goto_to_another_tab_voids_the_previous_pages_hit_table() {
    use crate::find_scan::{FileHit, FileHits};
    let mut app = Editpad::default();
    // 页 A：4 行，"ab" 只在第 3 行（页 B 只有 1 行 ⇒ 外地坐标看得见）
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/a.txt")),
    );
    let sa = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            sa,
            Ok((
                editpad_core::Document::from_str("a1\na2\na3\nab x\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/b.txt")),
    );
    let sb = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            sb,
            Ok((
                editpad_core::Document::from_str("zz\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    // 回到 A 页，把一次扫描的结果装上（走真实装载入口，与 P301 同口径）
    dispatch(&mut app, Message::SwitchTab(0));
    app.find_visible = true;
    app.find_query = "ab".to_owned();
    app.find_scan = Some(7);
    dispatch(
        &mut app,
        Message::FindScanDone(
            7,
            scanned(vec![editpad_core::MatchPos {
                line: 3,
                col: 0,
                len_chars: 2,
            }]),
        ),
    );
    assert_eq!(
        app.matches.hits().len(),
        1,
        "夹具自证：A 页挂上了一张命中表"
    );
    assert_eq!(app.active_tab, 0, "夹具自证：跳转前活动页是 A");

    // 从结果面板跳进 B 页（已开页 ⇒ 只切页 + select_span，不走打开管线）
    app.fif_results = vec![FileHits {
        path: PathBuf::from("C:/doc/b.txt"),
        hits: vec![FileHit {
            pos: editpad_core::MatchPos {
                line: 0,
                col: 0,
                len_chars: 2,
            },
            excerpt: "zz".into(),
        }],
    }];
    dispatch(&mut app, Message::FifGoto(0, 0));
    let jumped = {
        let h = app.cur_handle.borrow();
        (
            h.ordered_selection()
                .map(|(s, e)| (s.line, s.col, e.line, e.col)),
            h.doc.line_count(),
        )
    };
    assert_eq!(jumped.0, Some((0, 0, 0, 2)), "夹具自证：跳页本身生效");
    assert_eq!(jumped.1, 2, "夹具自证：B 页只有一行正文＋幻影末行");
    assert!(
        app.matches.is_empty(),
        "跨页之后命中表必须作废：留着它，Enter 会拿 A 页的 line 3 在只有 1 行的 B 页里跳"
    );

    // 用户级判据：按 Enter 不得用外地坐标移动选区，而要走既有的「懒触发」
    // 补一次当前页的扫描（`step_match` 里 `matches.is_empty()` 那一支）
    dispatch(&mut app, Message::FindNext);
    let after = {
        let h = app.cur_handle.borrow();
        h.ordered_selection()
            .map(|(s, e)| (s.line, s.col, e.line, e.col))
    };
    assert_eq!(
        after,
        Some((0, 0, 0, 2)),
        "Enter 不得把选区挪到上一页的坐标上"
    );
    assert!(
        app.find_scanning(),
        "正对照：Enter 必须已为当前页补排一次扫描（否则上一条断言只是「什么都没发生」）"
    );

    // 另一条入口也钉住（同一个漏斗，但它是用户手切）：再装一张表，切回 A 页，
    // 表必须同样作废。⚠️ 把 `set_active_tab` 里那句作废整体摘掉跑全量，app 622 条
    // **只有本用例红** ⇒ 那四条用户切页路径原先各自手写的一句其实也没人守过，
    // 不是只有 `FifGoto` 这一条漏。
    app.find_scan = Some(11);
    dispatch(
        &mut app,
        Message::FindScanDone(
            11,
            scanned(vec![editpad_core::MatchPos {
                line: 0,
                col: 0,
                len_chars: 2,
            }]),
        ),
    );
    assert_eq!(
        app.matches.hits().len(),
        1,
        "夹具自证：B 页又挂上一张命中表"
    );
    dispatch(&mut app, Message::SwitchTab(0));
    assert!(
        app.matches.is_empty(),
        "手动切页同样要作废命中表（改前这条由四份手写副本维持）"
    );
}

/// L-19（第 215 轮）：文档查找的命中数封顶。
///
/// 三段各盯一头：**扫描真的提前收工**（多探一条当证据）、**表被截断并把
/// "不完整"这件事留在表上**、**状态文案据此明示**。最后一段带负对照——
/// 未触顶时那句明示必须是空串，否则"有明示"这句是恒真的安慰剂。
#[test]
fn hit_cap_truncates_the_table_and_says_so() {
    use crate::editor::FIND_HITS_CAP;
    let n = FIND_HITS_CAP + 5_000;
    let doc = editpad_core::Document::from_str(&"x\n".repeat(n));
    assert_eq!(doc.line_count(), n + 1, "夹具自证：行数");

    // 生产扫描入口本体（`schedule_find_scan` 调的就是它，不是副本）
    let out = crate::view::run_find_scan(&doc, "x", true, false, false);
    assert_eq!(
        out.hits.len(),
        FIND_HITS_CAP + 1,
        "探测式应多带回一条「还有更多」的证据"
    );
    assert!(out.capped, "扫描应因触顶提前收工");

    let table = crate::editor::FindHitTable::new(out.hits, out.capped);
    assert_eq!(table.hits().len(), FIND_HITS_CAP, "表应被截到上限");
    assert!(table.capped(), "「结果可能不完整」这件事必须留在表上");
    assert!(
        table.windowable(),
        "夹具自证：截的是前缀，二分前提不该被弄坏"
    );

    let mut app = Editpad::default();
    dispatch(
        &mut app,
        Message::FileDropped(PathBuf::from("C:/doc/big.txt")),
    );
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(
            seq,
            Ok((
                editpad_core::Document::from_str("x\nx\n"),
                String::new(),
                "UTF-8".to_owned(),
            )),
        ),
    );
    app.find_visible = true;
    app.find_scan = Some(9);
    dispatch(&mut app, Message::FindScanDone(9, table));
    let note = app.hits_capped_suffix();
    assert!(
        note.contains("上限") && note.contains(&FIND_HITS_CAP.to_string()),
        "封顶明示要写进状态文案，且报的是同一个上限常量：{note}"
    );

    // 负对照：没触顶 ⇒ 那句必须是空串
    app.find_scan = Some(11);
    dispatch(
        &mut app,
        Message::FindScanDone(
            11,
            scanned(vec![editpad_core::MatchPos {
                line: 0,
                col: 0,
                len_chars: 1,
            }]),
        ),
    );
    assert_eq!(app.hits_capped_suffix(), "", "未触顶不该明示");
    assert_eq!(app.matches.hits().len(), 1, "夹具自证：未触顶的表原样");
}

/// 整词 + 截断把命中滤成 0 时，「无匹配」这一句不许把"我没扫完"咽掉——
/// 生产侧的 `capped` 说的是**扫描提前收工**这件事本身（`view/scans.rs` 的注释：
/// "整词过滤后可能远少于上限，但扫描确实提前收工了 ⇒ 仍报 capped"），
/// 与表空不空无关；而显示侧原本只在 `total > 0` 的分支上挂那句限定。
#[test]
fn zero_hits_after_the_whole_word_filter_still_say_the_scan_was_capped() {
    use crate::editor::FIND_HITS_CAP;
    // 真实产料：连写的 cat 不构成词界 ⇒ 原始命中触顶、整词判据一格都不留
    let doc = editpad_core::Document::from_str(&"cat".repeat(FIND_HITS_CAP + 2));
    let out = crate::view::run_find_scan(&doc, "cat", true, false, true);
    assert!(out.capped, "夹具自证：扫描确实因触顶提前收工");
    assert!(
        out.hits.is_empty(),
        "夹具自证：整词过滤把表滤空，这才是本格要钉的形状"
    );

    let mut app = Editpad::default();
    app.find_visible = true;
    app.find_scan = Some(7);
    dispatch(
        &mut app,
        Message::FindScanDone(7, crate::editor::FindHitTable::new(out.hits, out.capped)),
    );
    assert!(
        app.matches.hits().is_empty(),
        "夹具自证：面板看到的是 0 命中"
    );

    let label = app.no_match_label();
    assert!(
        label.contains("上限") && label.contains(&FIND_HITS_CAP.to_string()),
        "0 命中也要说「结果可能不完整」，实得「{label}」"
    );
    assert!(
        label.starts_with(app.t(editpad_core::Key::FindNoMatch)),
        "「无匹配」那句要还在，只是补一句限定，实得「{label}」"
    );

    // 反面对照：没触顶的 0 命中只说「无匹配」，不硬凑那句提示
    app.find_scan = Some(8);
    dispatch(&mut app, Message::FindScanDone(8, scanned(vec![])));
    assert_eq!(
        app.no_match_label(),
        app.t(editpad_core::Key::FindNoMatch).to_owned(),
        "未触顶的 0 命中不许多出「上限」那一句"
    );
}

// ---------- A7（功能队列②）跨标签全部替换 ----------

/// 造 N 页应用并逐页喂内容：返回的应用活动页恒为第 0 页。
/// 走真实 `NewTab` 投递点，所以每页都有独立的 id / 撤销栈 / 脏位。
fn tabs_with_contents(contents: &[&str]) -> Editpad {
    let mut app = Editpad::default();
    for (i, text) in contents.iter().enumerate() {
        if i > 0 {
            dispatch(&mut app, Message::NewTab);
        }
        let idx = app.tabs.len() - 1;
        app.tabs[idx]
            .editor
            .borrow_mut()
            .reset_document(editpad_core::Document::from_str(text));
    }
    assert_eq!(app.tabs.len(), contents.len(), "夹具自证：页数＝内容数");
    dispatch(&mut app, Message::SwitchTab(0));
    assert_eq!(app.active_tab, 0, "夹具自证：活动页回到第 0 页");
    app
}

#[test]
fn cross_tab_replace_hits_every_page_and_counts_only_the_changed_ones() {
    let mut app = tabs_with_contents(&["foo a foo", "b foo", "nothing here"]);
    app.find_visible = true;
    app.find_query = "foo".into();
    app.replace_query = "x".into();

    let _ = app.update(Message::ReplaceAllInTabs);

    let text_of = |app: &Editpad, i: usize| app.tabs[i].editor.borrow().doc.to_text();
    assert_eq!(text_of(&app, 0), "x a x");
    assert_eq!(text_of(&app, 1), "b x", "非活动页也要改写");
    assert_eq!(text_of(&app, 2), "nothing here", "没命中的页一个字节都不动");
    assert!(app.tabs[0].dirty && app.tabs[1].dirty);
    assert!(
        !app.tabs[2].dirty,
        "零命中的页不得被置脏（更不该白占一步撤销栈）"
    );
    // 标签数与处数都要报：只报处数，用户分不清这次动的是当前页还是全部页
    assert_eq!(app.status, "共 2 个标签替换 3 处", "实得 {:?}", app.status);

    // 后台页的撤销链也要能反悔——落地走的是 replace_whole_document（先 snapshot）
    dispatch(&mut app, Message::SwitchTab(1));
    dispatch(&mut app, Message::Edit(EditOp::Undo));
    assert_eq!(
        app.cur_handle.borrow().doc.to_text(),
        "b foo",
        "非活动页的替换必须可撤销"
    );
}

#[test]
fn cross_tab_replace_skips_read_only_pages_and_says_so_by_name() {
    let mut app = tabs_with_contents(&["foo", "foo"]);
    app.tabs[1].editor.borrow_mut().read_only = true;
    app.find_query = "foo".into();
    app.replace_query = "x".into();

    let _ = app.update(Message::ReplaceAllInTabs);

    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "x");
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "foo",
        "只读页不得被改写"
    );
    assert!(!app.tabs[1].dirty, "只读页也不得被置脏");
    assert!(
        app.status.contains("1 个只读标签未改"),
        "跳过要点名，实得 {:?}",
        app.status
    );
    assert!(app.status.starts_with("共 1 个标签替换 1 处"));
}

#[test]
fn replace_entry_points_refuse_read_only_active_page() {
    // 只读锁原本只挡 `Edit(EditOp)` 那道闸，而替换直接换文档是旁路：A7 给跨标签
    // 定了「只读页跳过」的口径，单页入口就不能继续改。三条入口各钉一格。
    let locked = Editpad::default()
        .t(editpad_core::Key::StDocReadOnlyLocked)
        .to_owned();

    for (what, msg) in [
        ("ReplaceAll", Message::ReplaceAll),
        ("ReplaceCurrent", Message::ReplaceCurrent),
        ("ReplaceCurrentRegex", Message::ReplaceCurrentRegex),
    ] {
        let mut app = tabs_with_contents(&["foo bar foo"]);
        app.cur_handle.borrow_mut().read_only = true;
        app.find_query = "foo".into();
        app.replace_query = "x".into();
        app.matches = Rc::new(scanned(vec![editpad_core::MatchPos {
            line: 0,
            col: 0,
            len_chars: 3,
        }]));
        app.match_idx = Some(0);
        app.status = "哨兵".into();

        let _ = app.update(msg);

        assert_eq!(
            app.cur_handle.borrow().doc.to_text(),
            "foo bar foo",
            "{what} 不得改动只读页正文"
        );
        assert!(!app.tab().dirty, "{what} 不得置脏");
        assert_eq!(
            app.status, locked,
            "{what} 应给出与 `Edit` 拒收分支同一句话"
        );
    }
}

#[test]
fn cross_tab_replace_clears_the_stale_hit_layer_of_background_pages() {
    // replace_whole_document 不动 find_hl：活动页随后有 schedule_find_scan 替它
    // 刷新，后台页不会有人替它重扫——留着就是拿旧内容的坐标画新内容。
    let mut app = tabs_with_contents(&["foo", "foo"]);
    let stale = scanned(vec![editpad_core::MatchPos {
        line: 0,
        col: 0,
        len_chars: 3,
    }]);
    app.tabs[1]
        .editor
        .borrow_mut()
        .install_find_hits(Rc::new(stale));
    assert!(
        !app.tabs[1].editor.borrow().find_hl.is_empty(),
        "夹具自证：后台页带着一张旧命中表"
    );
    app.find_visible = true;
    app.find_query = "foo".into();
    app.replace_query = "x".into();

    let _ = app.update(Message::ReplaceAllInTabs);

    assert!(
        app.tabs[1].editor.borrow().find_hl.is_empty(),
        "被改写的后台页必须作废旧命中表"
    );
    assert!(
        app.find_scan.is_some(),
        "活动页被改写过 ⇒ 排队重扫（旧表同样不可信）"
    );
}

#[test]
fn cross_tab_whole_word_mode_reports_oversized_pages_instead_of_freezing() {
    // 整词支要物化正文，沿用单页那份上限；超了的那一页跳过并在摘要里报数，
    // 而不是把整次操作拒收（前面的页已经改了，拒收也退不回去）。
    let big = "f".repeat(crate::update::find::REPLACE_TEXT_MAX_CHARS + 1);
    let mut app = tabs_with_contents(&["foo", "afooa", &big]);
    app.find_query = "foo".into();
    app.replace_query = "x".into();
    app.whole_word = true;

    let _ = app.update(Message::ReplaceAllInTabs);

    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "x");
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        "afooa",
        "整词模式不得命中词内子串"
    );
    assert_eq!(
        app.tabs[2].editor.borrow().doc.to_text(),
        big,
        "超上限的页不得被改写"
    );
    assert!(!app.tabs[2].dirty);
    assert!(
        app.status.contains("1 个标签未处理"),
        "跳过要报数，实得 {:?}",
        app.status
    );
}

#[test]
fn cross_tab_regex_computes_off_the_ui_thread_and_applies_by_tab_id() {
    // P148 的纪律在跨标签这里更强（一次跑 N 份文档）：结果按页 id 落地（下标会随
    // 关页漂移），未知 id 与零处数都不落地。P343 再补一问：版本变了的那一页不落地。
    let mut app = tabs_with_contents(&["foo a foo", "b foo", "quiet"]);
    app.find_query = "f(o)o".into();
    app.replace_query = "x$1".into();
    app.regex_enabled = true;
    let ids: Vec<u64> = app.tabs.iter().map(|t| t.id).collect();
    let vers: Vec<u64> = app.tabs.iter().map(|t| t.version).collect();

    let _ = app.update(Message::ReplaceAllInTabs);

    // busy 只挡界面重入，**不挡编辑**（`apply_edit` 的条件是 `active_load`）——
    // 所以"回报内容与发起时刻一致"要靠版本比对来保证，见下一条用例
    assert!(app.busy, "正则替换要进 busy");
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "foo a foo");
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), "b foo");
    assert!(!app.tabs[0].dirty, "后台算完之前不该有落账");

    // 夹具代做后台线程那一步（headless dispatch 会丢 Task，与 p70 同款手法）
    let calc = |app: &Editpad, i: usize| {
        let (text, count) = editpad_core::replace_all_regex(
            &app.tabs[i].editor.borrow().doc.to_text(),
            "f(o)o",
            "x$1",
            true,
        )
        .expect("参照替换应成功");
        Ok((text, count))
    };
    let r0 = calc(&app, 0);
    let r1 = calc(&app, 1);
    let gone = ids[1] + 10_000;
    dispatch(
        &mut app,
        Message::ReplaceAllTabsRegexDone(
            vec![
                (ids[0], vers[0], r0),
                (ids[1], vers[1], r1),
                (gone, vers[0], Ok(("不该落地".to_owned(), 7))),
                // 零处数走第三页（不是同一页的二次回报：P343 之后那种回报会被
                // 版本守卫挡下，混在这里就分不清是哪道闸门拦的了）
                (ids[2], vers[2], Ok(("零处数也不落地".to_owned(), 0))),
            ],
            0,
            0,
        ),
    );

    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "xo a xo");
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), "b xo");
    assert_eq!(
        app.tabs[2].editor.borrow().doc.to_text(),
        "quiet",
        "零处数的那一页一个字节都不该动"
    );
    assert!(!app.busy, "回报落地后必须退出 busy");
    assert_eq!(app.status, "共 2 个标签替换 3 处", "实得 {:?}", app.status);
}

#[test]
fn cross_tab_regex_report_skips_the_tab_edited_while_running() {
    // P343：`apply_edit` 只挡 `active_load` 不挡 busy ⇒ 后台一次跑 N 份文档期间，
    // 用户还能在某一页继续打字。旧写法把那份旧正文整文覆盖回该页＝新打的字一步没了。
    let mut app = tabs_with_contents(&["foo a", "foo b"]);
    app.find_query = "f(o)o".into();
    app.replace_query = "x$1".into();
    app.regex_enabled = true;
    let ids: Vec<u64> = app.tabs.iter().map(|t| t.id).collect();
    let vers: Vec<u64> = app.tabs.iter().map(|t| t.version).collect();
    let _ = app.update(Message::ReplaceAllInTabs);
    assert!(app.busy, "夹具前提：后台在途");

    // 后台期间只有页 1 又被编辑过
    dispatch(&mut app, Message::SwitchTab(1));
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!".into())));
    let typed = app.tabs[1].editor.borrow().doc.to_text();
    assert_eq!(
        app.tabs[1].version,
        vers[1] + 1,
        "夹具前提：busy 不挡编辑，这一页的版本确实推进了"
    );
    assert_eq!(app.tabs[0].version, vers[0], "夹具前提：另一页没动");

    let r0 = editpad_core::replace_all_regex("foo a", "f(o)o", "x$1", true).unwrap();
    let r1 = editpad_core::replace_all_regex("foo b", "f(o)o", "x$1", true).unwrap();
    dispatch(
        &mut app,
        Message::ReplaceAllTabsRegexDone(
            vec![(ids[0], vers[0], Ok(r0)), (ids[1], vers[1], Ok(r1))],
            0,
            0,
        ),
    );

    assert_eq!(
        app.tabs[0].editor.borrow().doc.to_text(),
        "xo a",
        "版本没变的那一页照常落地"
    );
    assert_eq!(
        app.tabs[1].editor.borrow().doc.to_text(),
        typed,
        "版本对不上的那一页必须整份丢弃旧结果"
    );
    assert!(
        app.status.contains("1 个标签未处理"),
        "丢弃要计入「未处理」并出声，实得 {:?}",
        app.status
    );
    assert!(!app.busy);
}

#[test]
fn cross_tab_regex_pack_honours_read_only_and_the_cumulative_budget() {
    // 累计预算这条线端到端看不见（headless dispatch 丢 Task，未处理数只在回报里
    // 出现，而回报的载荷是夹具写的）⇒ 直接钉装料纯函数。
    let app = tabs_with_contents(&["12345", "1234567", "12"]);
    app.tabs[2].editor.borrow_mut().read_only = true;

    let (jobs, read_only, unprocessed) = Editpad::pack_regex_jobs(&app.tabs, 10);

    let got: Vec<u64> = jobs.iter().map(|(id, _, _)| *id).collect();
    assert_eq!(got, vec![app.tabs[0].id], "只有装得下的那一页进任务");
    assert_eq!(jobs.len(), 1, "夹具自证：预算 10 只够一页");
    assert_eq!(jobs[0].2, "12345", "进任务的是该页正文快照");
    assert_eq!(
        jobs[0].1, app.tabs[0].version,
        "P343：随任务一起带走该页的内容版本"
    );
    assert_eq!(
        (read_only, unprocessed),
        (1, 1),
        "只读与未处理各算各的：实得 {read_only} 只读 / {unprocessed} 未处理"
    );
    // 第二页超预算不得吃掉第三页的只读计数（两类计数不能互相顶班）
    assert_eq!(
        Editpad::pack_regex_jobs(&app.tabs, 10_000).2,
        0,
        "预算够时一页都不该被跳过"
    );
}

#[test]
fn cross_tab_regex_with_nothing_to_pack_reports_instead_of_leaving_busy() {
    let mut app = tabs_with_contents(&["foo", "foo"]);
    for tab in app.tabs.iter_mut() {
        tab.editor.borrow_mut().read_only = true;
    }
    app.find_query = "f(o)o".into();
    app.replace_query = "x$1".into();
    app.regex_enabled = true;

    let _ = app.update(Message::ReplaceAllInTabs);

    assert!(
        !app.busy,
        "一页都没进任务却进 busy ⇒ 界面会永远停在「正则替换中…」"
    );
    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "foo");
    assert!(
        app.status.starts_with("共 0 个标签替换 0 处"),
        "实得 {:?}",
        app.status
    );
    assert!(
        app.status.contains("2 个只读标签未改"),
        "没干活也要说清为什么，实得 {:?}",
        app.status
    );
}

#[test]
fn cross_tab_replace_shares_the_single_page_semantics() {
    // 同一个面板状态在两个按钮下不得给出不同结果：正则模式不参与整词判定、
    // 字面/整词都要解析转义。这里钉「整词＋字面查询」这一格——跨标签入口
    // 若忘了整词，会把 afooa 改成 ax。
    let mut app = tabs_with_contents(&["afooa", "foo"]);
    app.find_query = "foo".into();
    app.replace_query = "x".into();
    app.whole_word = true;

    let _ = app.update(Message::ReplaceAllInTabs);

    assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "afooa");
    assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), "x");
    assert_eq!(app.status, "共 1 个标签替换 1 处", "实得 {:?}", app.status);

    // 与单页「全部替换」对同一内容给出同一结果
    let mut solo = tabs_with_contents(&["afooa"]);
    solo.find_query = "foo".into();
    solo.replace_query = "x".into();
    solo.whole_word = true;
    let _ = solo.update(Message::ReplaceAll);
    assert_eq!(solo.tabs[0].editor.borrow().doc.to_text(), "afooa");
    assert_eq!(solo.status, "已替换 0 处");
}

#[test]
fn cross_tab_replace_refuses_empty_query_and_in_flight_scan() {
    for (query, scan) in [("", None), ("foo", Some(11))] {
        let mut app = tabs_with_contents(&["foo", "foo"]);
        app.find_query = query.into();
        app.replace_query = "x".into();
        app.find_scan = scan;
        app.status = "哨兵".into();

        let _ = app.update(Message::ReplaceAllInTabs);

        assert_eq!(app.tabs[0].editor.borrow().doc.to_text(), "foo");
        assert_eq!(app.tabs[1].editor.borrow().doc.to_text(), "foo");
        assert!(!app.tabs[0].dirty && !app.tabs[1].dirty);
        assert_eq!(app.status, "哨兵", "拒收时不留任何反馈痕迹");
        assert!(!app.busy, "拒收不得留下 busy");
    }
}

#[test]
fn p344_goto_stale_hit_after_the_document_shrank_does_not_panic() {
    // 面板点击用的坐标是**上一轮扫描**算出来的：撤销或删行之后正文可能已经变短
    // （`undo()` 不清命中表＝既有口径）。旧写法把越界行号挂进光标，用户接着敲
    // 第一个字就 panic（实测：panic 落在 ropey 的 line_to_char）。
    let mut app = Editpad::default();
    app.cur_handle
        .borrow_mut()
        .reset_document(editpad_core::Document::from_str("a\nb\nc"));
    app.find_visible = true;
    app.find_query = "a".to_owned();
    let seq = app.find_seq;
    app.find_scan = Some(seq);
    dispatch(
        &mut app,
        Message::FindScanDone(
            seq,
            scanned(vec![editpad_core::MatchPos {
                line: 50,
                col: 0,
                len_chars: 1,
            }]),
        ),
    );
    let lines = app.cur_handle.borrow().doc.line_count();
    assert_eq!(lines, 3, "夹具前提：文档只有三行");

    dispatch(&mut app, Message::FindAllGoto(0));
    assert!(
        app.cur_handle.borrow().cursor.line < lines,
        "点击过期命中不许把光标挂到文档外，实际行 {}",
        app.cur_handle.borrow().cursor.line
    );

    // 这一步在改前必 panic（光标越界后的第一个编辑动作才炸）
    dispatch(&mut app, Message::Edit(EditOp::InsertText("z".into())));
    assert_eq!(app.cur_handle.borrow().doc.line_count(), lines);
    assert!(app.cur_handle.borrow().doc.to_text().contains('z'));
}

/// P369：**三条关页漏斗各自**都要作废命中表。这句话原本散在五处调用侧各抄一遍
/// （P303 那轮只把「切页」那一族收进 `set_active_tab`），而恢复链丢占位页那条
/// 一次都没抄 ⇒ 恢复期丢掉一页后 `matches` 还是外地的表，Enter／下一步／
/// 「替换当前(正则)」拿着旧坐标在当下页里动。现在作废收进漏斗本身，这一格逐条钉住：
/// 摘掉任何一条漏斗里的那一句，都必须有一条用例红（第三条漏斗的用例在 `tests/session.rs`）。
#[test]
fn every_tab_removal_funnel_voids_the_hit_table() {
    // 三页全干净的空页：批量关时不弹确认，能直接走到漏斗
    let mut app = Editpad::default();
    dispatch(&mut app, Message::NewTab);
    dispatch(&mut app, Message::NewTab);
    assert_eq!(app.tabs.len(), 3, "夹具：应有三页");

    // 装一张真实命中表（走生产装载入口，与 P301／P303 同口径）
    let arm = |app: &mut Editpad| {
        app.find_visible = true;
        app.find_query = "ab".to_owned();
        let seq = app.find_seq;
        app.find_scan = Some(seq);
        dispatch(
            app,
            Message::FindScanDone(
                seq,
                scanned(vec![editpad_core::MatchPos {
                    line: 0,
                    col: 0,
                    len_chars: 2,
                }]),
            ),
        );
        assert_eq!(app.matches.hits().len(), 1, "夹具自证：命中表已装上");
    };

    // ---- 单页出路：右键菜单「关闭此页」关掉另一页 ----
    arm(&mut app);
    dispatch(&mut app, Message::CloseTabAt(1));
    assert_eq!(app.tabs.len(), 2, "夹具：单页出路确实关掉了一页");
    assert!(
        app.matches.hits().is_empty(),
        "单页关页这条漏斗必须作废命中表，否则 Enter 拿的是外地坐标"
    );

    // ---- 批量出路：「关闭其他」（全干净 ⇒ 不弹确认直接关）----
    arm(&mut app);
    let anchor = app.active_tab;
    dispatch(&mut app, Message::CloseOtherTabs(anchor));
    assert_eq!(app.tabs.len(), 1, "夹具：批量出路确实关到了只剩一页");
    assert!(
        app.matches.hits().is_empty(),
        "批量关页这条漏斗必须作废命中表（摘掉它那一句时，全池原本一条都不红）"
    );
}

/// 打开文档查找栏时必须取消在途目录扫描：`fif_visible = false` 只藏面板，
/// 后台扫描完成仍会写状态栏（把「第 N/M 处」换成目录命中摘要），并留下一份
/// 没人看的结果。关栏那条早就这么做，开栏这条漏了。
#[test]
fn opening_document_find_cancels_an_in_flight_fif_scan() {
    let mut app = Editpad::default();
    app.fif_dir = Some(PathBuf::from("C:/doc"));
    app.fif_visible = true;
    app.find_query = "x".to_owned();
    let _ = app.schedule_fif_scan();
    let seq = app.fif_scan.expect("夹具自证：目录扫描已登记");
    app.status.clear();

    dispatch(&mut app, Message::FindToggled);

    assert!(
        app.find_visible && !app.fif_visible,
        "夹具自证：切到文档查找"
    );
    assert!(
        app.fif_scan.is_none(),
        "打开文档查找应取消在途目录扫描（关栏那条早就这么做）"
    );
    // 迟到的完成消息不许再写状态栏
    dispatch(&mut app, Message::FifScanDone(seq, Vec::new(), false, 0));
    assert!(
        app.status.is_empty(),
        "被取消的扫描不许再写状态栏，实际 {:?}",
        app.status
    );
}

/// 跳转栏与 FIF 面板同槽停靠：打开跳转栏必须一并收起 FIF 并取消其扫描。
/// 旧实现只关查找栏，`fif_visible` 留着 ⇒ 面板不再渲染，但 `step_match`
/// 仍按目录模式路由，扫描完成还会改写状态栏。
#[test]
fn opening_goto_hides_fif_mode_and_cancels_its_scan() {
    let mut app = Editpad::default();
    app.fif_dir = Some(PathBuf::from("C:/doc"));
    app.find_visible = true;
    app.fif_visible = true;
    app.find_query = "x".to_owned();
    let _ = app.schedule_fif_scan();
    let seq = app.fif_scan.expect("夹具自证：目录扫描已登记");
    app.status.clear();

    dispatch(&mut app, Message::GotoToggled);

    assert!(
        app.goto_visible && !app.find_visible,
        "夹具自证：切到跳转栏"
    );
    assert!(!app.fif_visible, "跳转栏与 FIF 同槽 ⇒ FIF 必须收起");
    assert!(app.fif_scan.is_none(), "在途目录扫描一并取消");
    dispatch(&mut app, Message::FifScanDone(seq, Vec::new(), false, 0));
    assert!(
        app.status.is_empty(),
        "被取消的扫描不许再写状态栏，实际 {:?}",
        app.status
    );
}

/// 浮层位置只在拖动那一刻按当时的视口钳制：之后窗口缩小，旧坐标整张卡片
/// 落在窗外——`find_visible` 仍是真，屏上却什么都没有，查找/替换整会话不可用。
#[test]
fn a_find_overlay_dragged_to_the_edge_stays_inside_a_shrunk_window() {
    let mut app = app_with_lines(3);
    dispatch(&mut app, Message::ViewportResized(1280.0, 800.0));
    dispatch(&mut app, Message::FindToggled);
    app.find_pos = Some(Point::new(1000.0, 700.0));

    dispatch(&mut app, Message::ViewportResized(640.0, 480.0));
    let card = ViewTree::layout(&app, iced::Size::new(640.0, 480.0)).find_layer_card();
    assert!(
        card.x >= 0.0 && card.x + card.width <= 641.0,
        "浮层横向越界：{card:?}"
    );
    assert!(
        card.y >= 0.0 && card.y + card.height <= 481.0,
        "浮层纵向越界：{card:?}"
    );
}

/// 切页会作废每文档的命中表；查找栏还开着时必须在**新页**上补扫，
/// 否则面板拿空表显示「无匹配」、动作全灰（旧行为），要再按一次回车才恢复。
#[test]
fn switching_tabs_with_the_find_bar_open_rescans_the_new_page() {
    let mut app = app_with_tabs(2);
    app.set_active_tab(0);
    dispatch(&mut app, Message::FindToggled);
    app.find_query = "x".to_owned();
    assert!(app.find_scan.is_none(), "夹具自证：此刻没有在途扫描");

    dispatch(&mut app, Message::SwitchTabNext);

    assert_eq!(app.active_tab, 1, "夹具自证：确实切了页");
    assert!(
        app.find_scan.is_some(),
        "查找栏开着切页 ⇒ 必须在新页上补扫（旧行为：空表 + 无匹配）"
    );
    assert!(app.matches.hits().is_empty(), "旧页命中表必须先作废");

    // 反面对照：关栏后切页不排后台扫描
    dispatch(&mut app, Message::FindToggled);
    assert!(!app.find_visible);
    dispatch(&mut app, Message::SwitchTabNext);
    assert!(app.find_scan.is_none(), "查找栏关着不该有后台扫描");
}

/// 结果行在扫描在途时是上一轮的快照：点下去不许按过期坐标跳，也不许一声不吭。
#[test]
fn clicking_a_find_all_row_during_a_rescan_says_searching() {
    let mut app = app_with_lines(3);
    dispatch(&mut app, Message::FindToggled);
    app.find_query = "line".to_owned();
    app.matches = std::rc::Rc::new(scanned(vec![editpad_core::MatchPos {
        line: 2,
        col: 0,
        len_chars: 1,
    }]));
    app.match_idx = None;
    let before = app.cur_handle.borrow().cursor;
    app.find_scan = Some(99); // 模拟"新一轮扫描在途、表还是旧的"

    dispatch(&mut app, Message::FindAllGoto(0));

    assert_eq!(
        app.cur_handle.borrow().cursor,
        before,
        "扫描在途不许按过期表跳转"
    );
    assert_eq!(
        app.status,
        app.t(editpad_core::Key::FindSearching),
        "点击要有回音，不能静默吞掉"
    );
}
