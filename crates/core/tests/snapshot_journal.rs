//! 卡 2（core 会话接线）护栏：`SessionTab.journal`、心跳增量段写入/回退、
//! base + 段恢复与降级、GC/配额/丢弃/keeping 对段资产的保护。

use std::fs;
use std::path::{Path, PathBuf};

use editpad_core::snapshot::{
    discard_session, enforce_quota, read_manifest, read_page_report, write_heartbeat_session,
    write_session, HeartbeatPage, HeartbeatWrite, SessionManifest, SessionPage, SessionTab,
    JOURNAL_COMPACT_MIN_BYTES, JOURNAL_MAX_SEGMENTS,
};
use editpad_core::snapshot_delta::DELTA_MAX_BYTES;
use editpad_core::Document;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "editpad-snapshot-journal-{}-{tag}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn scratch_done(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
}

fn named_tab(path: &str, dirty: bool) -> SessionTab {
    SessionTab {
        path: Some(path.to_owned()),
        untitled_num: None,
        dirty,
        file: None,
        journal: Vec::new(),
        cursor_line: 0,
        cursor_col: 0,
        scroll_top: 0.0,
        scroll_left: 0.0,
        wrap_override: None,
        font_size_override: None,
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    }
}

fn page(tab: SessionTab, text: &str) -> SessionPage {
    SessionPage {
        tab,
        doc: Document::from_str(text),
    }
}

fn full(page: SessionPage) -> HeartbeatPage {
    HeartbeatPage {
        page,
        write: HeartbeatWrite::Full,
    }
}

fn delta(page: SessionPage, shadow: &str) -> HeartbeatPage {
    HeartbeatPage {
        page,
        write: HeartbeatWrite::Delta {
            shadow: Document::from_str(shadow),
        },
    }
}

/// 单页判定：以 `prev` 的页元数据（file/journal）为底，提交一次 Delta 心跳。
fn commit_delta(
    dir: &Path,
    prev: &SessionManifest,
    current: &str,
    shadow: &str,
) -> SessionManifest {
    let mut meta = prev.tabs[0].clone();
    meta.dirty = true;
    write_heartbeat_session(dir, &[delta(page(meta, current), shadow)], 0, 1, &[])
        .expect("Delta 心跳应成功")
}

#[test]
fn delta_segments_chain_to_full_text_and_reuse_keeps_journal() {
    let dir = scratch("chain");
    let base_text = "line 1\nline 2 中文\nline 3 🚀\n";
    let first = write_session(
        &dir,
        &[page(named_tab("C:/big.log", true), base_text)],
        0,
        1,
    )
    .unwrap();
    let base_file = first.tabs[0].file.clone().unwrap();
    assert!(base_file.ends_with(".snap"));

    let text1 = base_text.replace("line 2 中文", "line 2 已改 中文");
    let second = commit_delta(&dir, &first, &text1, base_text);
    assert_eq!(
        second.tabs[0].file.as_deref(),
        Some(base_file.as_str()),
        "增量不得改写 base 引用"
    );
    assert_eq!(second.tabs[0].journal.len(), 1);
    let seg1 = second.tabs[0].journal[0].clone();
    assert!(seg1.ends_with(".dlt"), "段文件名应以 .dlt 结尾：{seg1}");
    assert!(dir.join(&seg1).is_file());
    let seg_len = fs::metadata(dir.join(&seg1)).unwrap().len();
    assert!(
        seg_len < 200,
        "1 行局部编辑的段应远小于整页，实际 {seg_len} 字节"
    );

    let text2 = format!("{text1}追加一行\n");
    let third = commit_delta(&dir, &second, &text2, &text1);
    assert_eq!(third.tabs[0].file.as_deref(), Some(base_file.as_str()));
    assert_eq!(third.tabs[0].journal.len(), 2);
    assert_eq!(third.tabs[0].journal[0], seg1);
    assert_ne!(third.tabs[0].journal[1], seg1);
    let report = read_page_report(&dir, &third.tabs[0]);
    assert!(
        !report.degraded,
        "完整 base+段应无降级：{:?}",
        report.detail
    );
    assert_eq!(report.document.expect("应有文档").to_text(), text2);

    // 清单持久化 journal：从磁盘重读一致
    let on_disk = read_manifest(&dir).expect("清单可读");
    assert_eq!(on_disk.tabs[0].journal, third.tabs[0].journal);

    // Reuse（版本未变）沿用 file+journal，且被引用段不被 GC 回收
    let mut reuse_meta = third.tabs[0].clone();
    reuse_meta.dirty = true;
    let fourth = write_heartbeat_session(
        &dir,
        &[HeartbeatPage {
            page: page(reuse_meta, &text2),
            write: HeartbeatWrite::Reuse,
        }],
        0,
        1,
        &[],
    )
    .unwrap();
    assert_eq!(fourth.tabs[0].file, third.tabs[0].file);
    assert_eq!(fourth.tabs[0].journal, third.tabs[0].journal);
    assert!(dir.join(&seg1).is_file(), "被引用段不得被 GC 回收");
    assert_eq!(
        read_page_report(&dir, &fourth.tabs[0])
            .document
            .unwrap()
            .to_text(),
        text2
    );
    scratch_done(&dir);
}

#[test]
fn delta_falls_back_to_full_base_when_hunk_too_large_or_doc_shrinks() {
    let dir = scratch("fallback");

    // (a) hunk 超过 DELTA_MAX_BYTES → 整页新 base
    let big = "a".repeat(DELTA_MAX_BYTES as usize + 16);
    let first = write_session(&dir, &[page(named_tab("C:/a.log", true), &big)], 0, 1).unwrap();
    let old_base = first.tabs[0].file.clone().unwrap();
    let second = commit_delta(&dir, &first, "", &big);
    assert_ne!(
        second.tabs[0].file.as_deref(),
        Some(old_base.as_str()),
        "超限必须写新 base"
    );
    assert!(second.tabs[0].journal.is_empty(), "回退整页后 journal 清空");
    let report = read_page_report(&dir, &second.tabs[0]);
    assert!(!report.degraded);
    assert_eq!(report.document.unwrap().to_text(), "");
    assert!(!dir.join(&old_base).exists(), "旧 base 提交成功后应被 GC");

    // (b) 删除量未超限，但活文档 < base/2 → 压实为新 base
    let med = "b".repeat(512 * 1024);
    let third = write_session(&dir, &[page(named_tab("C:/b.log", true), &med)], 0, 1).unwrap();
    let old_base = third.tabs[0].file.clone().unwrap();
    let shrunk = &med[..1024];
    let fourth = commit_delta(&dir, &third, shrunk, &med);
    assert_ne!(fourth.tabs[0].file.as_deref(), Some(old_base.as_str()));
    assert!(fourth.tabs[0].journal.is_empty());
    assert_eq!(
        read_page_report(&dir, &fourth.tabs[0])
            .document
            .unwrap()
            .to_text(),
        shrunk
    );
    scratch_done(&dir);
}

#[test]
fn journal_segment_count_and_byte_limits_compact_to_a_new_base() {
    let dir = scratch("compact");

    // (a) 段数：JOURNAL_MAX_SEGMENTS 段后下一拍整页新 base
    let mut manifest =
        write_session(&dir, &[page(named_tab("C:/c.log", true), "start\n")], 0, 1).unwrap();
    let base_file = manifest.tabs[0].file.clone().unwrap();
    let mut text = String::from("start\n");
    for step in 0..JOURNAL_MAX_SEGMENTS {
        let shadow = text.clone();
        text.push('x');
        manifest = commit_delta(&dir, &manifest, &text, &shadow);
        assert_eq!(
            manifest.tabs[0].file.as_deref(),
            Some(base_file.as_str()),
            "第 {step} 段不应换 base"
        );
    }
    assert_eq!(manifest.tabs[0].journal.len(), JOURNAL_MAX_SEGMENTS);
    let shadow = text.clone();
    text.push('x');
    manifest = commit_delta(&dir, &manifest, &text, &shadow);
    assert_ne!(
        manifest.tabs[0].file.as_deref(),
        Some(base_file.as_str()),
        "段数到顶后应写新 base"
    );
    assert!(manifest.tabs[0].journal.is_empty());
    assert_eq!(
        read_page_report(&dir, &manifest.tabs[0])
            .document
            .unwrap()
            .to_text(),
        text
    );

    // (b) 累计段字节：逼近 max(8MiB, base/8) 后整页压实
    let mut manifest =
        write_session(&dir, &[page(named_tab("C:/d.log", true), "seed\n")], 0, 1).unwrap();
    let base_file = manifest.tabs[0].file.clone().unwrap();
    let mut text = String::from("seed\n");
    let chunk = "y".repeat(1024 * 1024);
    let mut appended = 0u64;
    loop {
        let shadow = text.clone();
        text.push_str(&chunk);
        manifest = commit_delta(&dir, &manifest, &text, &shadow);
        if manifest.tabs[0].journal.is_empty() {
            break;
        }
        assert_eq!(manifest.tabs[0].file.as_deref(), Some(base_file.as_str()));
        appended += 1;
        assert!(appended <= 10, "累计段应在 10 段内触发压实（每段 1 MiB）");
    }
    assert!(
        manifest.tabs[0].journal.is_empty(),
        "累计字节超限后应清空 journal"
    );
    assert_ne!(manifest.tabs[0].file.as_deref(), Some(base_file.as_str()));
    assert!(appended > 0);
    // 7 段约 7 MiB 后，第 8 段使累计超过 8 MiB 而下一次触发整页压实
    assert!(appended * 1024 * 1024 + 1024 * 1024 >= JOURNAL_COMPACT_MIN_BYTES);
    assert_eq!(
        read_page_report(&dir, &manifest.tabs[0])
            .document
            .unwrap()
            .to_text(),
        text
    );
    scratch_done(&dir);
}

#[test]
fn read_page_report_degrades_to_valid_prefix_and_rejects_bad_names() {
    let dir = scratch("degrade");
    let first = write_session(&dir, &[page(named_tab("C:/g.log", true), "base\n")], 0, 1).unwrap();
    let text1 = "base\nfirst delta\n";
    let second = commit_delta(&dir, &first, text1, "base\n");
    let text2 = format!("{text1}second delta\n");
    let third = commit_delta(&dir, &second, &text2, text1);
    let seg2 = third.tabs[0].journal[1].clone();

    let ok = read_page_report(&dir, &third.tabs[0]);
    assert!(!ok.degraded);
    assert_eq!(ok.document.unwrap().to_text(), text2);

    // 破坏第二段（翻 file crc）：回退到 base + seg1，并报降级
    let mut bytes = fs::read(dir.join(&seg2)).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    fs::write(dir.join(&seg2), &bytes).unwrap();
    let degraded = read_page_report(&dir, &third.tabs[0]);
    assert!(degraded.degraded, "坏段应触发降级");
    assert!(degraded
        .detail
        .as_deref()
        .is_some_and(|detail| detail.contains(&seg2)));
    assert_eq!(
        degraded.document.expect("仍应给出有效前缀").to_text(),
        text1
    );

    // 缺段：同样降级到有效前缀
    fs::remove_file(dir.join(&seg2)).unwrap();
    let missing = read_page_report(&dir, &third.tabs[0]);
    assert!(missing.degraded);
    assert_eq!(missing.document.unwrap().to_text(), text1);

    // 非法段名：不得读目录外；base 原样 + 降级
    let mut bad_meta = third.tabs[0].clone();
    bad_meta.journal = vec!["../outside.txt".to_owned()];
    let bad = read_page_report(&dir, &bad_meta);
    assert!(bad.degraded);
    assert_eq!(bad.document.unwrap().to_text(), "base\n");

    // 非法 base 名：无文档；损坏/缺失/非 UTF-8 base：无文档
    let mut bad_base = third.tabs[0].clone();
    bad_base.file = Some("../outside.txt".to_owned());
    let none = read_page_report(&dir, &bad_base);
    assert!(none.document.is_none());
    assert!(!none.degraded);
    let mut gone = third.tabs[0].clone();
    gone.file = Some("s1-t0.snap".to_owned());
    assert!(read_page_report(&dir, &gone).document.is_none());
    fs::write(dir.join("s123-t0.snap"), [0xFFu8, 0xFE, 0x00]).unwrap();
    let mut non_utf8 = third.tabs[0].clone();
    non_utf8.file = Some("s123-t0.snap".to_owned());
    non_utf8.journal.clear();
    assert!(read_page_report(&dir, &non_utf8).document.is_none());
    scratch_done(&dir);
}

#[test]
fn gc_quota_discard_and_keeping_treat_journal_segments_as_assets() {
    let dir = scratch("assets");
    let first = write_session(&dir, &[page(named_tab("C:/gc.log", true), "v0\n")], 0, 1).unwrap();
    let text1 = "v0\nv1\n";
    let second = commit_delta(&dir, &first, text1, "v0\n");
    let base = second.tabs[0].file.clone().unwrap();
    let seg = second.tabs[0].journal[0].clone();
    assert!(dir.join(&base).is_file() && dir.join(&seg).is_file());

    // 未引用的旧段：下一次成功提交被 GC；keeping 名单里的 base+段必须幸存
    let stale = dir.join("s1-t9.dlt");
    fs::write(&stale, b"junk").unwrap();
    let third = write_heartbeat_session(
        &dir,
        &[full(page(named_tab("C:/other.log", true), "other text"))],
        0,
        1,
        &[base.clone(), seg.clone()],
    )
    .unwrap();
    assert!(!dir.join(&stale).exists(), "未引用旧段应被 GC");
    assert!(dir.join(&base).is_file(), "keeping 里的 base 不得被 GC");
    assert!(dir.join(&seg).is_file(), "keeping 里的段不得被 GC");
    assert!(third.tabs[0].journal.is_empty());

    // 新目录：被清单引用的 base+段在配额压力下受保护；未引用资产被淘汰
    let dir2 = scratch("discard");
    let first2 = write_session(&dir2, &[page(named_tab("C:/d2.log", true), "a\n")], 0, 1).unwrap();
    let second2 = commit_delta(&dir2, &first2, "a\nb\n", "a\n");
    let base2 = second2.tabs[0].file.clone().unwrap();
    let seg2 = second2.tabs[0].journal[0].clone();
    let fake = dir2.join("s2-t8.snap");
    fs::write(&fake, b"fake").unwrap();
    enforce_quota(&dir2, 1);
    assert!(!fake.exists(), "未引用资产应在配额压力下被淘汰");
    assert!(
        dir2.join(&base2).is_file() && dir2.join(&seg2).is_file(),
        "被引用的 base/段不得被配额淘汰"
    );

    // 丢弃：base + 全部段 + 清单都删除
    let outcome = discard_session(&dir2, &second2);
    assert_eq!(outcome.left, 0);
    assert_eq!(outcome.removed, 3, "应删 base + 段 + 清单三件");
    assert!(!dir2.join(&base2).exists());
    assert!(!dir2.join(&seg2).exists());
    assert!(!dir2.join("session.toml").exists());
    scratch_done(&dir);
    scratch_done(&dir2);
}

#[test]
fn normal_exit_clears_journal_and_empty_journal_is_not_serialized() {
    let dir = scratch("exit");
    let first =
        write_session(&dir, &[page(named_tab("C:/exit.log", true), "one\n")], 0, 1).unwrap();
    let second = commit_delta(&dir, &first, "one\ntwo\n", "one\n");
    assert_eq!(second.tabs[0].journal.len(), 1);
    let seg = second.tabs[0].journal[0].clone();
    let mut meta = second.tabs[0].clone();
    meta.dirty = true;
    let third = write_session(&dir, &[page(meta, "one\ntwo\nthree\n")], 0, 1).unwrap();
    assert!(third.clean_exit);
    assert!(third.tabs[0].journal.is_empty(), "正常退出必须清空 journal");
    assert_ne!(third.tabs[0].file, second.tabs[0].file);
    assert!(!dir.join(&seg).exists(), "退出后旧段应被 GC");
    let raw = fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(!raw.contains("journal"), "空 journal 不应写入清单：\n{raw}");
    assert_eq!(read_manifest(&dir).unwrap(), third);
    assert_eq!(
        read_page_report(&dir, &third.tabs[0])
            .document
            .unwrap()
            .to_text(),
        "one\ntwo\nthree\n"
    );
    scratch_done(&dir);
}
