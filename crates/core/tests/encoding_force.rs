//! M1/E3：按指定编码强制解码的 core 护栏。
//!
//! 自动入口必须继续保持保守判定；只有用户显式指定编码时，才绕过嗅探/GBK 兜底，
//! 按该编码身份完整解码并报告同一份编码事实（含字节序与 BOM）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use editpad_core::{
    load_document_streaming, load_document_streaming_with_encoding_cancelable,
    save_document_with_encoding, CoreError, TextEncoding,
};

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("editpad-force-decode-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("创建临时目录失败");
    dir
}

fn legacy_fixture(codec: &'static encoding_rs::Encoding, text: &str) -> Vec<u8> {
    let (bytes, _, had_errors) = codec.encode(text);
    assert!(!had_errors, "夹具必须能由目标编码无损表示：{text:?}");
    bytes.into_owned()
}

#[test]
fn forced_decode_reads_legacy_cjk_fixtures_that_auto_path_misreads_or_rejects() {
    let cases = [
        (
            TextEncoding::BIG5,
            encoding_rs::BIG5,
            "繁體中文測試：邊界編碼",
        ),
        (
            TextEncoding::SHIFT_JIS,
            encoding_rs::SHIFT_JIS,
            "日本語のテスト：シフトJIS",
        ),
        (
            TextEncoding::EUC_JP,
            encoding_rs::EUC_JP,
            "日本語テスト：EUC-JPの境界",
        ),
        (
            TextEncoding::EUC_KR,
            encoding_rs::EUC_KR,
            "한국어 테스트: EUC-KR 경계",
        ),
    ];
    for (i, (enc, codec, text)) in cases.into_iter().enumerate() {
        let dir = scratch(&format!("legacy-{i}"));
        let path = dir.join("fixture.txt");
        let source = legacy_fixture(codec, text);
        std::fs::write(&path, &source).unwrap();

        let auto = load_document_streaming(&path, |_| {});
        match &auto {
            Ok(loaded) => {
                assert_ne!(
                    loaded.doc.to_text(),
                    text,
                    "夹具自证：{} 自动路径应读错或读不出，不能把测试变成自动识别成功",
                    enc.label()
                );
            }
            Err(CoreError::BinaryDetected { .. }) => {}
            Err(other) => panic!("{} 自动路径非预期错误：{other:?}", enc.label()),
        }

        let loaded = load_document_streaming_with_encoding_cancelable(&path, enc, None, |_| {})
            .unwrap_or_else(|e| panic!("显式指定 {} 应能强制解码：{e:?}", enc.label()));
        assert_eq!(loaded.doc.to_text(), text, "{} 强制解码正文", enc.label());
        assert_eq!(loaded.encoding_model, enc, "{} 编码事实", enc.label());
        assert_eq!(loaded.encoding, enc.label(), "{} 显示标签", enc.label());

        save_document_with_encoding(&path, &loaded.doc, enc).expect("按同一编码写回");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            source,
            "{} 写回字节一致",
            enc.label()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn forced_decode_uses_the_selected_identity_bom_fact_including_no_bom_utf16() {
    let text = "边界 BOM 中文 😀\r\n第二行";
    let mut cases: Vec<(TextEncoding, Vec<u8>)> = Vec::new();
    for enc in TextEncoding::ALL {
        let bytes = match enc {
            TextEncoding::Utf8 { bom: false } => text.as_bytes().to_vec(),
            TextEncoding::Utf8 { bom: true } => {
                let mut v = vec![0xEF, 0xBB, 0xBF];
                v.extend_from_slice(text.as_bytes());
                v
            }
            TextEncoding::Utf16Le { bom } => {
                let mut v = Vec::new();
                if bom {
                    v.extend_from_slice(&[0xFF, 0xFE]);
                }
                for unit in text.encode_utf16() {
                    v.extend_from_slice(&unit.to_le_bytes());
                }
                v
            }
            TextEncoding::Utf16Be { bom } => {
                let mut v = Vec::new();
                if bom {
                    v.extend_from_slice(&[0xFE, 0xFF]);
                }
                for unit in text.encode_utf16() {
                    v.extend_from_slice(&unit.to_be_bytes());
                }
                v
            }
            TextEncoding::Gbk | TextEncoding::Big5 => legacy_fixture(enc.codec(), "中文"),
            TextEncoding::ShiftJis | TextEncoding::EucJp => legacy_fixture(enc.codec(), "日本語"),
            TextEncoding::EucKr => legacy_fixture(enc.codec(), "한국어"),
        };
        cases.push((enc, bytes));
    }
    cases.push((
        TextEncoding::UTF16LE_NO_BOM,
        text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
    ));
    cases.push((
        TextEncoding::UTF16BE_NO_BOM,
        text.encode_utf16().flat_map(u16::to_be_bytes).collect(),
    ));

    for (i, (enc, bytes)) in cases.into_iter().enumerate() {
        let dir = scratch(&format!("identity-{i}"));
        let path = dir.join("fixture.txt");
        std::fs::write(&path, &bytes).unwrap();
        let loaded = load_document_streaming_with_encoding_cancelable(&path, enc, None, |_| {})
            .unwrap_or_else(|e| panic!("{enc:?} 强制解码失败：{e:?}"));
        let (expected, had_errors) = enc.decode(&bytes);
        assert!(!had_errors, "{enc:?} 夹具解码不应有替换");
        assert_eq!(
            loaded.doc.to_text(),
            expected.as_ref(),
            "{enc:?} 语义与 TextEncoding::decode 同源"
        );
        assert_eq!(
            loaded.encoding_model, enc,
            "{enc:?} 必须保留所选身份/BOM 事实"
        );
        save_document_with_encoding(&path, &loaded.doc, enc).expect("写回");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{enc:?} 字节往返一致");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn forced_decode_streams_across_chunk_boundaries_checks_cancel_and_reports_progress() {
    let dir = scratch("chunks");
    let path = dir.join("large-sjis.txt");
    // 前缀故意取奇数长度，让后续多字节字符跨过 64KB 块边界。
    let text = format!("a{}", "日本語の境界テスト。".repeat(9_000));
    let bytes = legacy_fixture(encoding_rs::SHIFT_JIS, &text);
    assert!(bytes.len() > 64 * 1024 * 2, "夹具必须跨多块");
    std::fs::write(&path, &bytes).unwrap();

    let mut events = Vec::new();
    let loaded = load_document_streaming_with_encoding_cancelable(
        &path,
        TextEncoding::SHIFT_JIS,
        None,
        |p| events.push(p),
    )
    .expect("跨块强制解码");
    assert_eq!(loaded.doc.to_text(), text);
    assert!(events.len() >= 3, "应有多块进度回调");
    for pair in events.windows(2) {
        assert!(pair[0].bytes_read <= pair[1].bytes_read, "进度不得倒退");
    }
    let last = *events.last().unwrap();
    assert_eq!(last.bytes_read, bytes.len() as u64);
    assert_eq!(last.total_bytes, bytes.len() as u64);

    let cancel = AtomicBool::new(true);
    assert!(
        matches!(
            load_document_streaming_with_encoding_cancelable(
                &path,
                TextEncoding::SHIFT_JIS,
                Some(&cancel),
                |_| {}
            ),
            Err(CoreError::Cancelled)
        ),
        "预置取消令牌必须直接取消"
    );
    let cancel = AtomicBool::new(false);
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        load_document_streaming_with_encoding_cancelable(
            &path,
            TextEncoding::SHIFT_JIS,
            Some(&cancel),
            |_| {}
        ),
        Err(CoreError::Cancelled)
    ));

    let missing = dir.join("missing.txt");
    assert!(
        matches!(
            load_document_streaming_with_encoding_cancelable(
                &missing,
                TextEncoding::BIG5,
                None,
                |_| {}
            ),
            Err(CoreError::Read { .. })
        ),
        "不存在文件必须报读错误，不伪造成功"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
