//! M1/E2：页面源编码 + BOM 事实、统一有效编码解析、UTF-16 保存菜单与保存路径。
//!
//! 目标：不手选编码时，手动保存 / 另存为 / 全部保存 / 自动保存 / 会话恢复
//! 都沿用同一份源编码事实；显式改编码才转码并保留知情提示；UTF-16 页不再被
//! 自动保存永久跳过。

use super::*;
use editpad_core::{ByteOrder, Document, SaveEncoding as SE, TextEncoding as TE};

fn utf16_bytes(text: &str, order: ByteOrder, bom: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if bom {
        bytes.extend_from_slice(match order {
            ByteOrder::Little => &[0xFF, 0xFE],
            ByteOrder::Big => &[0xFE, 0xFF],
        });
    }
    for unit in text.encode_utf16() {
        let pair = match order {
            ByteOrder::Little => unit.to_le_bytes(),
            ByteOrder::Big => unit.to_be_bytes(),
        };
        bytes.extend_from_slice(&pair);
    }
    bytes
}

fn fixture(enc: TE, text: &str) -> Vec<u8> {
    match enc {
        TE::Utf8 { bom: false } => text.as_bytes().to_vec(),
        TE::Utf8 { bom: true } => {
            let mut bytes = vec![0xEF, 0xBB, 0xBF];
            bytes.extend_from_slice(text.as_bytes());
            bytes
        }
        TE::Utf16Le { bom } => utf16_bytes(text, ByteOrder::Little, bom),
        TE::Utf16Be { bom } => utf16_bytes(text, ByteOrder::Big, bom),
        // 独立手写的传统编码夹具（避免依赖 core 保存器自证；编码正确性
        // 由 core 边界批独立用 encoding_rs 对拍）。
        TE::Gbk => {
            assert_eq!(text, "中文");
            vec![0xD6, 0xD0, 0xCE, 0xC4]
        }
        TE::Big5 => {
            assert_eq!(text, "中文");
            vec![0xA4, 0xA4, 0xA4, 0xE5]
        }
        TE::ShiftJis => {
            assert_eq!(text, "日本語");
            vec![0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA]
        }
        TE::EucJp => {
            assert_eq!(text, "日本語");
            vec![0xC6, 0xFC, 0xCB, 0xDC, 0xB8, 0xEC]
        }
        TE::EucKr => {
            assert_eq!(text, "한국어");
            vec![0xC7, 0xD1, 0xB1, 0xB9, 0xBE, 0xEE]
        }
    }
}

fn app_loaded_with(path: &Path, label: &str, doc: Document) -> Editpad {
    let mut app = Editpad::default();
    dispatch(&mut app, Message::FileDropped(path.to_path_buf()));
    let seq = app.job_seq;
    dispatch(
        &mut app,
        Message::Loaded(seq, Ok((doc, String::new(), label.to_owned()))),
    );
    app
}

/// 生产 `start_save` 在 Task 发出前记下实际编码；headless 不跑 Task，模拟线程
/// 按该编码真实写盘，再把结果作为 Saved 回报送进 update。
fn finish_manual_save_ok(app: &mut Editpad) -> TE {
    let tab = app.tab();
    let enc = tab
        .pending_save_encoding
        .expect("保存应已记录本次实际使用的编码");
    let doc = tab.editor.borrow().doc.clone();
    let id = tab.id;
    let version = tab.version;
    // 另存为在途时 tab.path 仍是旧路径；本次写盘目标是 pending_save_as。
    let path = app
        .pending_save_as
        .as_ref()
        .filter(|(pending_id, _)| *pending_id == id)
        .map(|(_, path)| path.clone())
        .or_else(|| tab.path.clone())
        .expect("夹具页必须有写盘目标");
    let notice =
        editpad_core::save_document_with_encoding(&path, &doc, enc).map_err(|e| e.to_string());
    dispatch(app, Message::Saved(id, version, notice));
    assert!(!app.busy, "回报落定后必须收口 busy");
    enc
}

fn start_manual_save(app: &mut Editpad) -> TE {
    dispatch(app, Message::SaveRequested);
    assert!(app.busy, "有路径的页 Ctrl+S 必须真的启动保存管线");
    app.tab()
        .pending_save_encoding
        .expect("start_save 必须记录实际编码")
}

/// E2 验收：九种编码打开后不改编码直接保存，磁盘字节与原文件逐个相等且无转码提示。
#[test]
fn e2_every_source_encoding_saves_back_byte_identical_without_transcode_notice() {
    let cases: [(&str, &str, TE); 9] = [
        ("utf8", "E2 UTF-8 中文 😀\r\n第二行", TE::UTF8),
        ("utf8bom", "E2 BOM 中文 😀\n第二行", TE::UTF8_BOM),
        ("gbk", "中文", TE::GBK),
        ("big5", "中文", TE::BIG5),
        ("shift_jis", "日本語", TE::SHIFT_JIS),
        ("euc_jp", "日本語", TE::EUC_JP),
        ("euc_kr", "한국어", TE::EUC_KR),
        ("utf16le", "宽编码 中文 😀 🚀\r\n第二行", TE::UTF16LE),
        ("utf16be", "宽编码 中文 😀 🚀\n第二行", TE::UTF16BE),
    ];

    for (name, text, enc) in cases {
        let dir = scratch_dir(&format!("e2-source-{name}"));
        let path = dir.join("source.txt");
        let source = fixture(enc, text);
        std::fs::write(&path, &source).unwrap();

        let mut app = app_loaded_with(&path, enc.label(), Document::from_str(text));
        assert_eq!(app.tab().encoding_label, enc.label(), "{name}：显示标签");
        assert_eq!(
            app.tab().source_encoding,
            Some(enc),
            "{name}：页面必须记录源编码 + BOM 事实"
        );
        assert!(app.tab().save_encoding.is_none(), "{name}：未显式选过目标");

        let chosen = start_manual_save(&mut app);
        assert_eq!(chosen, enc, "{name}：未改编码就保存必须沿用源编码");
        let written = finish_manual_save_ok(&mut app);
        assert_eq!(written, enc);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            source,
            "{name}：磁盘字节必须与原文件逐个相等"
        );
        assert!(
            app.status.is_empty(),
            "{name}：同编码保存不得出现转码提示，实际 {:?}",
            app.status
        );
        assert_eq!(app.tab().encoding_label, enc.label());
        assert_eq!(app.tab().source_encoding, Some(enc));
    }
}

/// E2 验收：显式改选 UTF-8 才转码，并保留原编码/目标的知情提示；随后保存沿用新事实。
#[test]
fn e2_explicit_utf8_choice_transcodes_gbk_and_keeps_the_notice() {
    let dir = scratch_dir("e2-explicit-utf8");
    let path = dir.join("report.txt");
    let text = "中文";
    let gbk = fixture(TE::GBK, text);
    std::fs::write(&path, &gbk).unwrap();

    let mut app = app_loaded_with(&path, "GBK", Document::from_str(text));
    dispatch(&mut app, Message::SaveWithEncoding(SE::Utf8));
    assert_eq!(app.tab().save_encoding, Some(SE::Utf8), "显式选择要记住");
    assert!(app.busy, "选择编码后立即走保存管线");
    assert_eq!(
        app.tab().pending_save_encoding,
        Some(TE::UTF8),
        "显式目标必须压过源编码"
    );
    let written = finish_manual_save_ok(&mut app);
    assert_eq!(written, TE::UTF8);
    let on_disk = std::fs::read(&path).unwrap();
    assert_eq!(on_disk, text.as_bytes(), "显式 UTF-8 才发生转码");
    assert_ne!(on_disk, gbk);
    assert_eq!(app.tab().encoding_label, "UTF-8");
    assert_eq!(app.tab().source_encoding, Some(TE::UTF8));
    assert!(
        app.status.contains("GBK") && app.status.contains("UTF-8"),
        "转码知情提示必须带原编码与目标，实际 {:?}",
        app.status
    );

    // 现在磁盘已是 UTF-8：再保存（不显式改码也应沿用新源编码）不再提示
    dispatch(&mut app, Message::Edit(EditOp::InsertText("!\n".into())));
    let _ = start_manual_save(&mut app);
    assert_eq!(finish_manual_save_ok(&mut app), TE::UTF8);
    assert!(
        app.status.is_empty(),
        "已无转码，不该反复提示：{:?}",
        app.status
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        format!("!\n{text}").as_bytes()
    );
}

/// E2：页面记录的无 BOM UTF-16 事实也要被保存路径尊重（为 E3 强制重开铺路）。
#[test]
fn e2_no_bom_utf16_source_fact_is_honored_on_save() {
    let dir = scratch_dir("e2-utf16-no-bom");
    let path = dir.join("plain16.txt");
    let text = "无 BOM 的 UTF-16LE 中文 😀";
    let source = utf16_bytes(text, ByteOrder::Little, false);
    std::fs::write(&path, &source).unwrap();

    let mut app = app_loaded_with(&path, "UTF-16LE", Document::from_str(text));
    app.tab_mut().source_encoding = Some(TE::UTF16LE_NO_BOM);
    let chosen = start_manual_save(&mut app);
    assert_eq!(chosen, TE::UTF16LE_NO_BOM, "保存时 BOM 以页面事实为准");
    assert_eq!(finish_manual_save_ok(&mut app), TE::UTF16LE_NO_BOM);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        source,
        "无 BOM 来源不得偷偷加 BOM"
    );
    assert!(app.status.is_empty());
}

/// E2 验收：UTF-16 页 Ctrl+S 后仍是 UTF-16，自动保存不再永久跳过它。
#[test]
fn e2_utf16_manual_and_autosave_both_keep_utf16_bytes() {
    for (label, enc, order) in [
        ("UTF-16LE", TE::UTF16LE, ByteOrder::Little),
        ("UTF-16BE", TE::UTF16BE, ByteOrder::Big),
    ] {
        let dir = scratch_dir(&format!("e2-utf16-{label}"));
        let path = dir.join("wide.txt");
        let text = "宽编码 中文 😀\r\n第二行";
        let source = utf16_bytes(text, order, true);
        std::fs::write(&path, &source).unwrap();

        // 手动保存：逐字节原样写回
        let mut app = app_loaded_with(&path, label, Document::from_str(text));
        assert_eq!(start_manual_save(&mut app), enc);
        assert_eq!(finish_manual_save_ok(&mut app), enc);
        assert_eq!(std::fs::read(&path).unwrap(), source);
        assert!(app.status.is_empty());

        // 自动保存：调度不得跳过 UTF-16 页，且真实写盘保持同编码
        let mut app2 = app_loaded_with(&path, label, Document::from_str(text));
        app2.settings.autosave_enabled = true;
        dispatch(&mut app2, Message::Edit(EditOp::InsertText("新".into())));
        assert!(
            app2.tabs[0].autosave_inflight,
            "{label} 页必须排得上自动保存（不再永久跳过）"
        );
        let edited_text = app2.tab().editor.borrow().doc.to_text();
        assert_eq!(app2.tab().effective_encoding(), enc);
        let msg = drive_reported_autosave(&mut app2, &path);
        dispatch(&mut app2, msg);
        assert_eq!(app2.tab().encoding_label, label);
        assert_eq!(app2.tab().source_encoding, Some(enc));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            bytes,
            utf16_bytes(&edited_text, order, true),
            "{label} 自动保存后仍是同编码字节"
        );
    }
}

fn drive_reported_autosave(app: &mut Editpad, path: &Path) -> Message {
    use std::sync::atomic::Ordering;
    let tab = app.tab();
    let (tid, version) = (tab.id, tab.version);
    let doc = tab.editor.borrow().doc.clone();
    let enc = tab.effective_encoding();
    assert_eq!(
        crate::autosave::autosave_encoding(tab),
        enc,
        "调度与手动同一解析"
    );
    let gen = tab.autosave_gen.clone();
    let my_gen = gen.load(Ordering::Relaxed);
    let task = AutosaveTask {
        encoding: enc,
        expected_stamp: None,
        delay: std::time::Duration::from_millis(20),
        lang: editpad_core::Lang::default(),
    };
    block_on(crate::autosave::drive_autosave_once(
        tid,
        path.to_path_buf(),
        doc,
        version,
        gen,
        my_gen,
        task,
    ))
}

/// E2 验收：崩溃恢复（快照内容）后第一次保存也沿用原编码，不再默认转 UTF-8。
#[test]
fn e2_restored_dirty_named_page_saves_in_its_source_encoding() {
    for (label, enc, order, text) in [
        ("GBK", TE::GBK, ByteOrder::Little, "中文"),
        (
            "UTF-16LE",
            TE::UTF16LE,
            ByteOrder::Little,
            "恢复的宽编码 中文😀",
        ),
        ("UTF-16BE", TE::UTF16BE, ByteOrder::Big, "恢复的大端 中文🚀"),
    ] {
        let dir = crate::test_scratch::path(&format!("e2-restore-{label}"));
        let target = scratch_dir(&format!("e2-restore-target-{label}")).join("report.txt");
        let tab = editpad_core::snapshot::SessionTab {
            path: Some(target.display().to_string()),
            untitled_num: None,
            dirty: true,
            file: None,
            journal: Vec::new(),
            cursor_line: 0,
            cursor_col: 0,
            scroll_top: 0.0,
            scroll_left: 0.0,
            wrap_override: None,
            font_size_override: None,
            encoding_label: Some(label.to_owned()),
            save_encoding: None,
            disk_stamp: None,
        };
        let manifest = editpad_core::snapshot::write_session(
            &dir,
            &[editpad_core::snapshot::SessionPage {
                tab,
                doc: Document::from_str(text),
            }],
            0,
            2,
        )
        .unwrap();
        let mut app = Editpad::default();
        let _ = app.restore_from_manifest(&dir, &manifest);
        assert_eq!(app.tab().encoding_label, label);
        assert_eq!(
            app.tab().source_encoding,
            Some(enc),
            "{label}：恢复链必须从清单重建源编码 + BOM 事实"
        );
        assert_eq!(app.tab().effective_encoding(), enc);

        dispatch(&mut app, Message::SaveRequested);
        assert!(app.busy);
        let written = finish_manual_save_ok(&mut app);
        let expected_bytes = if order == ByteOrder::Little && enc == TE::GBK {
            fixture(enc, text)
        } else {
            utf16_bytes(text, order, true)
        };
        assert_eq!(written, enc);
        assert_eq!(std::fs::read(&target).unwrap(), expected_bytes);
        assert!(
            app.status.is_empty(),
            "{label}：恢复后按原编码保存不应提示转码，实际 {:?}",
            app.status
        );
        assert_eq!(app.tab().encoding_label, label);
    }
}

/// E2 验收：另存为不写旧文件、成功后新路径沿用有效编码；失败不改任何归属/编码。
#[test]
fn e2_save_as_keeps_source_encoding_and_failure_leaves_state_untouched() {
    let dir = scratch_dir("e2-save-as-gbk");
    let old_path = dir.join("old.txt");
    let new_path = scratch_dir("e2-save-as-gbk-new").join("new.txt");
    let text = "中文";
    let gbk = fixture(TE::GBK, text);
    std::fs::write(&old_path, &gbk).unwrap();

    let mut app = app_loaded_with(&old_path, "GBK", Document::from_str(text));
    let tid = app.tab().id;
    dispatch(
        &mut app,
        Message::SaveTargetChosen(tid, Some(new_path.clone())),
    );
    assert!(app.busy);
    assert_eq!(
        app.tab().pending_save_encoding,
        Some(TE::GBK),
        "另存为也必须沿用有效编码（GBK）"
    );
    assert_eq!(app.tab().path.as_deref(), Some(old_path.as_path()));
    let written = finish_manual_save_ok(&mut app);
    assert_eq!(written, TE::GBK);
    assert_eq!(
        std::fs::read(&old_path).unwrap(),
        gbk,
        "旧文件一个字节都不许动"
    );
    assert_eq!(
        std::fs::read(&new_path).unwrap(),
        gbk,
        "新文件沿用 GBK 字节"
    );
    assert_eq!(app.tab().path.as_deref(), Some(new_path.as_path()));
    assert_eq!(app.tab().encoding_label, "GBK");
    assert_eq!(app.tab().source_encoding, Some(TE::GBK));
    assert!(
        app.tab().save_encoding.is_none(),
        "新路径从已写出的编码重新起算"
    );
    assert!(app.status.is_empty());

    // 失败：路径、编码事实、显式偏好一个都不动
    let mut app2 = app_loaded_with(&old_path, "GBK", Document::from_str(text));
    app2.tab_mut().save_encoding = Some(SE::Utf16Le);
    let tid2 = app2.tab().id;
    let bad = dir.join("missing-dir").join("nope.txt");
    dispatch(&mut app2, Message::SaveTargetChosen(tid2, Some(bad)));
    assert!(app2.busy);
    assert_eq!(app2.tab().pending_save_encoding, Some(TE::UTF16LE));
    let v = app2.tab().version;
    dispatch(
        &mut app2,
        Message::Saved(tid2, v, Err("拒绝访问".to_owned())),
    );
    assert_eq!(app2.tab().path.as_deref(), Some(old_path.as_path()));
    assert_eq!(app2.tab().encoding_label, "GBK");
    assert_eq!(app2.tab().source_encoding, Some(TE::GBK));
    assert_eq!(app2.tab().save_encoding, Some(SE::Utf16Le));
    assert!(
        app2.tab().pending_save_encoding.is_none(),
        "失败回报必须消费在途编码"
    );
    assert!(app2.status.contains("保存失败"));
}

/// E2 护栏：同一页手动保存与自动保存算出的编码逐格相同。
#[test]
fn e2_manual_and_autosave_choose_the_same_encoding_cell_by_cell() {
    let sources = [
        None,
        Some(TE::UTF8),
        Some(TE::UTF8_BOM),
        Some(TE::GBK),
        Some(TE::BIG5),
        Some(TE::SHIFT_JIS),
        Some(TE::EUC_JP),
        Some(TE::EUC_KR),
        Some(TE::UTF16LE),
        Some(TE::UTF16LE_NO_BOM),
        Some(TE::UTF16BE),
        Some(TE::UTF16BE_NO_BOM),
    ];
    let prefs = [
        None,
        Some(SE::Utf8),
        Some(SE::Utf8Bom),
        Some(SE::Gbk),
        Some(SE::Big5),
        Some(SE::ShiftJis),
        Some(SE::EucJp),
        Some(SE::EucKr),
        Some(SE::Utf16Le),
        Some(SE::Utf16Be),
    ];
    for source in sources {
        for pref in prefs {
            let label = source.map(|e| e.label()).unwrap_or("");
            let mut app = loaded_txt_app();
            app.tabs[0].source_encoding = source;
            app.tabs[0].encoding_label = label.to_owned();
            app.tabs[0].save_encoding = pref;
            let auto = crate::autosave::autosave_encoding(app.tab());
            let (_, started) = app.save_page(0, false);
            assert!(started, "synthetic 路径应能启动保存");
            let manual = app
                .tab()
                .pending_save_encoding
                .expect("手动保存必须记录编码");
            assert_eq!(
                manual, auto,
                "source={source:?} pref={pref:?}：手动与自动选择的编码必须一致"
            );
            let expected = pref
                .map(|p| p.text_encoding())
                .or(source)
                .unwrap_or(TE::UTF8);
            assert_eq!(manual, expected);
            app.busy = false;
            app.tab_mut().pending_save_encoding = None;
        }
    }
}

/// E2 护栏：全部保存逐页使用各自的编码/源事实，转码提示与多个失败原因都不被别的页盖掉。
#[test]
fn e2_save_all_keeps_per_page_encoding_notes_and_every_failure_reason() {
    let mut app = Editpad::default();
    let make = |app: &mut Editpad, label: &str, pref: Option<SE>| {
        let idx = app.tabs.len() - 1;
        app.tabs[idx].path = Some(PathBuf::from(format!("C:/w/e2-{idx}.txt")));
        app.tabs[idx].encoding_label = label.to_owned();
        app.tabs[idx].source_encoding = TE::from_label(label);
        app.tabs[idx].save_encoding = pref;
        app.tabs[idx].dirty = true;
        app.tabs[idx].version = 7;
        app.tabs[idx].editor.borrow_mut().doc = Document::from_str("x");
    };
    make(&mut app, "GBK", Some(SE::Utf8)); // 显式转 UTF-8 ⇒ 转码提示
    dispatch(&mut app, Message::NewTab);
    make(&mut app, "Shift_JIS", None); // 沿用源编码
    dispatch(&mut app, Message::NewTab);
    make(&mut app, "UTF-16LE", None); // 沿用 UTF-16 + BOM
    dispatch(&mut app, Message::NewTab);
    make(&mut app, "Big5", None); // 失败 1
    dispatch(&mut app, Message::NewTab);
    make(&mut app, "EUC-KR", None); // 失败 2

    dispatch(&mut app, Message::SaveAllRequested);
    assert!(app.save_all.is_some());
    let expected = [TE::UTF8, TE::SHIFT_JIS, TE::UTF16LE, TE::BIG5, TE::EUC_KR];
    for (i, enc) in expected.iter().enumerate() {
        assert!(app.busy, "第 {i} 页应串行启动保存（前页失败不打断队列）");
        assert_eq!(
            app.tabs[i].pending_save_encoding,
            Some(*enc),
            "第 {i} 页必须用本页的有效编码"
        );
        let (id, version) = (app.tabs[i].id, app.tabs[i].version);
        let result = match i {
            0 => Ok(editpad_core::EncodeNotice::default()),
            1 => Ok(editpad_core::EncodeNotice::default()),
            2 => Ok(editpad_core::EncodeNotice::default()),
            3 => Err("第一页失败原因".to_owned()),
            _ => Err("第二页失败原因".to_owned()),
        };
        dispatch(&mut app, Message::Saved(id, version, result));
        assert_eq!(app.tabs[i].source_encoding, Some(*enc));
        assert_eq!(app.tabs[i].encoding_label, enc.label());
    }
    assert!(app.save_all.is_none(), "队列收口");
    assert!(app.status.contains("已保存 3"), "实际 {:?}", app.status);
    assert!(
        app.status.contains("GBK") && app.status.contains("UTF-8"),
        "第一页的转码提示不能被后两页盖掉，实际 {:?}",
        app.status
    );
    assert!(
        app.status.contains("第一页失败原因") && app.status.contains("第二页失败原因"),
        "每一页的失败原因都必须留在汇总里，实际 {:?}",
        app.status
    );
    assert_eq!(
        app.tabs[0].encoding_label, "UTF-8",
        "第一页实际落盘为 UTF-8"
    );
    assert_eq!(app.tabs[1].encoding_label, "Shift_JIS");
    assert_eq!(app.tabs[2].encoding_label, "UTF-16LE");
}

/// E2：只读页拒绝保存且不启动写盘；失败的普通保存保持原编码状态。
#[test]
fn e2_read_only_and_failed_save_do_not_dirty_encoding_state_or_write() {
    let dir = scratch_dir("e2-readonly-fail");
    let path = dir.join("locked.txt");
    let text = "中文";
    let gbk = fixture(TE::GBK, text);
    std::fs::write(&path, &gbk).unwrap();

    let mut app = app_loaded_with(&path, "GBK", Document::from_str(text));
    app.tab_mut().editor.borrow_mut().read_only = true;
    dispatch(&mut app, Message::SaveRequested);
    assert!(!app.busy, "只读页不得启动写盘");
    assert!(app.tab().pending_save_encoding.is_none());
    assert!(app.status.contains("只读"), "实际 {:?}", app.status);
    assert_eq!(std::fs::read(&path).unwrap(), gbk, "只读页磁盘字节不变");
    assert_eq!(app.tab().source_encoding, Some(TE::GBK));

    app.tab_mut().editor.borrow_mut().read_only = false;
    app.tab_mut().save_encoding = Some(SE::Utf8Bom);
    let id = app.tab().id;
    let version = app.tab().version;
    dispatch(&mut app, Message::SaveRequested);
    assert_eq!(app.tab().pending_save_encoding, Some(TE::UTF8_BOM));
    dispatch(
        &mut app,
        Message::Saved(id, version, Err("磁盘已满".to_owned())),
    );
    assert_eq!(std::fs::read(&path).unwrap(), gbk, "失败不得写盘");
    assert_eq!(app.tab().encoding_label, "GBK", "失败不改显示标签");
    assert_eq!(
        app.tab().source_encoding,
        Some(TE::GBK),
        "失败不改源编码事实"
    );
    assert_eq!(
        app.tab().save_encoding,
        Some(SE::Utf8Bom),
        "失败不清显式偏好"
    );
    assert_eq!(app.tab().path.as_deref(), Some(path.as_path()));
    assert!(
        app.tab().pending_save_encoding.is_none(),
        "失败要清掉在途编码"
    );
}

/// E2：保存菜单纳入 UTF-16LE/BE，且条目与 core 可保存全集一一对应。
#[test]
fn e2_encoding_menu_offers_utf16_targets() {
    use crate::view::overlays::ENCODING_MENU_ITEMS;
    for enc in [SE::Utf16Le, SE::Utf16Be] {
        assert!(
            ENCODING_MENU_ITEMS
                .iter()
                .any(|(label, e)| *e == enc && *label == enc.label()),
            "编码菜单缺少 {enc:?} 条目"
        );
        assert!(SE::ALL_TARGETS.contains(&enc));
    }
    assert_eq!(ENCODING_MENU_ITEMS.len(), 9);
}
