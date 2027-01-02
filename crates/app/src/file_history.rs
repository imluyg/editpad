//! 文件历史的 app 侧桥接：把保存前捕获收成一个可回滚的小票据。
//!
//! 核心存储与格式在 editpad-core::file_history；这里只负责抓时钟、给后台
//! 写盘线程传一个自包含的所有权对象，以及失败时尽力撤回刚捕获的版本。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use editpad_core::file_history::{CaptureOutcome, FileHistoryStore};

/// 一次已经在后台落好的历史捕获。保存成功后丢弃票据即保留版本；
/// 保存失败时调用 [CapturedForWrite::rollback] 尽力删掉这一条。
pub(crate) struct CapturedForWrite {
    store: FileHistoryStore,
    target: PathBuf,
    version_id: String,
}

impl CapturedForWrite {
    pub(crate) fn rollback(self) {
        let _ = self.store.remove_version(&self.target, &self.version_id);
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// 在覆盖写盘之前捕获目标文件的当前内容。任何历史错误都只回一条诊断串，
/// 由主线程在保存回报时展示；调用方绝不能因为它返回 Some(err) 就放弃保存。
/// 超过上限/目标不存在/内容与上一版重复都不是错误，也不出提示。
pub(crate) fn capture_before_write(
    store: &FileHistoryStore,
    target: &Path,
) -> (Option<CapturedForWrite>, Option<String>) {
    match store.capture_file(target, now_unix_ms()) {
        Ok(CaptureOutcome::Stored(meta)) => (
            Some(CapturedForWrite {
                store: store.clone(),
                target: target.to_path_buf(),
                version_id: meta.version_id,
            }),
            None,
        ),
        Ok(_) => (None, None),
        Err(err) => (None, Some(err.to_string())),
    }
}

/// 把 Unix 毫秒格式化成 UTC 日期时间（不引新日期库；秒级足以区分保存版本）。
/// 历史条目的主排序仍用毫秒时间戳，这里只服务展示。
pub(crate) fn format_history_time(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Howard Hinnant civil_from_days：1970-01-01 起的天数 → 公历年月日。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_time_formats_known_epochs() {
        assert_eq!(format_history_time(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(
            format_history_time(1_700_000_000_000),
            "2023-11-14 22:13:20 UTC"
        );
        assert_eq!(
            format_history_time(1_709_164_800_000),
            "2024-02-29 00:00:00 UTC"
        );
    }
}
