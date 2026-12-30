//! 大文件增量快照的 release 性能探针（手工运行，不参与常规门禁）。
//!
//! 用法（仓库根，需先 `SNAPSHOT_PERF=1`）：
//! `SNAPSHOT_PERF=1 cargo test --release -p editpad-core --test snapshot_perf -- --ignored --nocapture`
//!
//! 输出一行 `SNAPSHOT_PERF_JSON`：100 MiB base 的一次整页写、随后 24 拍
//! 「单字符编辑 → Delta 段」的耗时与字节、以及 base+24 段恢复耗时和
//! 仅 base 恢复耗时的对照。只写临时目录并在结尾删除它。

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use editpad_core::snapshot::{
    read_page_report, write_heartbeat_session, write_session, HeartbeatPage, HeartbeatWrite,
    SessionPage, SessionTab,
};
use editpad_core::Document;

const TARGET_BYTES: usize = 100 * 1024 * 1024;
const BEATS: usize = 24;

fn named_tab() -> SessionTab {
    SessionTab {
        path: Some("C:/perf/big.log".to_owned()),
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
        encoding_label: None,
        save_encoding: None,
        disk_stamp: None,
    }
}

fn make_doc() -> Document {
    let line = "2026-12-30 00:00:00 [INFO] perf fixture line 0123456789abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ\n";
    let mut text = String::with_capacity(TARGET_BYTES + line.len());
    while text.len() < TARGET_BYTES {
        text.push_str(line);
    }
    Document::from_str(&text)
}

fn ms(d: Duration) -> String {
    format!("{:.3}", d.as_secs_f64() * 1000.0)
}

fn median_p95(mut samples: Vec<Duration>) -> (Duration, Duration) {
    samples.sort();
    let median = samples[samples.len() / 2];
    let p95_index = ((samples.len() * 95) / 100).min(samples.len() - 1);
    (median, samples[p95_index])
}

#[test]
#[ignore = "perf probe: SNAPSHOT_PERF=1 cargo test --release -p editpad-core --test snapshot_perf -- --ignored --nocapture"]
fn snapshot_perf_probe_100mib_delta_and_restore() {
    if std::env::var("SNAPSHOT_PERF").as_deref() != Ok("1") {
        println!("SNAPSHOT_PERF_SKIP set SNAPSHOT_PERF=1 to run the 100 MiB probe");
        return;
    }
    let dir: PathBuf =
        std::env::temp_dir().join(format!("editpad-snapshot-perf-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create probe dir");

    let base_doc = make_doc();
    let base_bytes = base_doc.text_len_bytes();
    let full_start = Instant::now();
    let mut manifest = write_session(
        &dir,
        &[SessionPage {
            tab: named_tab(),
            doc: base_doc.clone(),
        }],
        0,
        2,
    )
    .expect("write base");
    let full_write = full_start.elapsed();

    let mut live = base_doc.clone();
    let mut committed = base_doc.clone();
    let mut samples = Vec::with_capacity(BEATS);
    let mut segment_max = 0u64;
    let mut manifest_max = 0u64;
    let base_chars = base_doc.text_len();
    for beat in 0..BEATS {
        let numerator = beat + 1;
        let insert_at = (base_chars.saturating_mul(numerator) / (BEATS + 1)).min(live.text_len());
        live.insert(insert_at, "Z");
        let mut tab = manifest.tabs[0].clone();
        tab.dirty = true;
        let page = HeartbeatPage {
            page: SessionPage {
                tab,
                doc: live.clone(),
            },
            write: HeartbeatWrite::Delta {
                shadow: committed.clone(),
            },
        };
        let start = Instant::now();
        let next = write_heartbeat_session(&dir, &[page], 0, 2, &[]).expect("delta beat");
        samples.push(start.elapsed());
        let segment = dir.join(next.tabs[0].journal.last().expect("new segment"));
        segment_max = segment_max.max(fs::metadata(&segment).expect("segment meta").len());
        manifest_max = manifest_max.max(
            fs::metadata(dir.join("session.toml"))
                .expect("manifest meta")
                .len(),
        );
        committed = live.clone();
        manifest = next;
    }
    assert_eq!(manifest.tabs[0].journal.len(), BEATS, "每拍应恰好多一段");

    let restore_start = Instant::now();
    let report = read_page_report(&dir, &manifest.tabs[0]);
    let restore = restore_start.elapsed();
    assert!(!report.degraded, "完整的 base+段必须无降级");
    let restored_text = report.document.expect("restored doc").to_text();
    assert_eq!(
        restored_text,
        live.to_text(),
        "恢复全文必须与 live 逐字节相同"
    );
    let mut base_only_tab = manifest.tabs[0].clone();
    base_only_tab.journal.clear();
    let base_only_start = Instant::now();
    let base_only = read_page_report(&dir, &base_only_tab);
    let base_only_time = base_only_start.elapsed();
    assert!(base_only.document.is_some(), "仅 base 应可读");

    let (median, p95) = median_p95(samples);
    println!(
        "SNAPSHOT_PERF_JSON {{\"profile\":\"{}\",\"doc_bytes\":{base_bytes},\"beats\":{BEATS},\"full_write_ms\":{},\"delta_median_ms\":{},\"delta_p95_ms\":{},\"segment_bytes_max\":{segment_max},\"manifest_bytes_max\":{manifest_max},\"restore_ms\":{},\"base_only_ms\":{},\"restore_extra_ms\":{},\"restore_text_matches\":true}}",
        if cfg!(debug_assertions) { "debug" } else { "release" },
        ms(full_write),
        ms(median),
        ms(p95),
        ms(restore),
        ms(base_only_time),
        ms(restore.saturating_sub(base_only_time)),
    );
    let _ = fs::remove_dir_all(&dir);
}
