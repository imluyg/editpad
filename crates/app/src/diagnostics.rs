//! 本地诊断：受限滚动日志、panic 留痕与可复制的诊断摘要。
//!
//! 日志只写实例数据目录下的 `logs/`，不上传、不联网、不引入依赖。所有记录
//! 来自固定事件枚举；不接收通用字符串，因此文档正文、剪贴板、搜索词、文件
//! 路径与配置原文都没有进入日志的入口。panic 只记位置、线程名与载荷的类型/
//! 长度，不记 panic 文本本身。
//!
//! 大小上限为单个 `editpad.log` 512 KiB，启动时达到上限才轮转到
//! `editpad.log.1`；运行中到顶后丢弃新记录，保证总量有界。

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const LOG_LIMIT_BYTES: u64 = 512 * 1024;
const LOG_FILE_NAME: &str = "editpad.log";
const LOG_ROTATED_NAME: &str = "editpad.log.1";
const REPORT_TAIL_BYTES: u64 = 8 * 1024;
const REPORT_TAIL_LINES: usize = 64;

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 允许写进日志的白名单事件。每个字段都来自程序状态，不含用户正文。
#[derive(Debug, Clone)]
pub(crate) enum Event {
    AppStarted,
    AppExited {
        ok: bool,
    },
    ConfigUnreadable {
        had_bytes: bool,
        archived: bool,
    },
    ConfigSaveFailed {
        kind: String,
        os_code: Option<i32>,
    },
    ConfigSaveRecovered,
    SessionManifestBroken {
        had_raw: bool,
        archived: bool,
    },
    SessionRestorePartial {
        failed: usize,
        degraded: usize,
        dropped: usize,
        deferred: usize,
    },
    SnapshotWriteFailed {
        phase: &'static str,
    },
}

/// 初始化日志目录并安装全局写入路径。目录不可用时不创建替代位置。
pub(crate) fn init(dir: Option<&Path>) -> bool {
    let Some(dir) = dir else {
        return false;
    };
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    rotate_if_full(dir, LOG_LIMIT_BYTES);
    let _ = LOG_DIR.set(dir.to_path_buf());
    true
}

fn rotate_if_full(dir: &Path, limit: u64) {
    let log = dir.join(LOG_FILE_NAME);
    let full = fs::metadata(&log).is_ok_and(|meta| meta.len() >= limit);
    if !full {
        return;
    }
    let rotated = dir.join(LOG_ROTATED_NAME);
    let _ = fs::remove_file(&rotated);
    // rename 失败时保留原文件；后续写入会被上限检查挡住，不会无限增长。
    let _ = fs::rename(&log, &rotated);
}

/// 记录一个白名单事件。未初始化（如命令行只读路径、测试）时什么也不做。
pub(crate) fn log(event: Event) {
    let Some(dir) = LOG_DIR.get() else {
        return;
    };
    let line = format_event(&event, SystemTime::now());
    let _guard = WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = append_bounded(dir, &line, LOG_LIMIT_BYTES);
}

fn append_bounded(dir: &Path, line: &str, limit: u64) -> io::Result<()> {
    let path = dir.join(LOG_FILE_NAME);
    let current = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
    if current.saturating_add(line.len() as u64) > limit {
        return Ok(());
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

fn format_event(event: &Event, now: SystemTime) -> String {
    let head = format!("{} event=", utc_timestamp(now));
    match event {
        Event::AppStarted => format!(
            "{head}app_started version={} build={} os={} arch={} profile={}\n",
            env!("CARGO_PKG_VERSION"),
            quote(env!("EDITPAD_BUILD")),
            std::env::consts::OS,
            std::env::consts::ARCH,
            profile(),
        ),
        Event::AppExited { ok } => format!("{head}app_exited ok={ok}\n"),
        Event::ConfigUnreadable {
            had_bytes,
            archived,
        } => format!("{head}config_unreadable had_bytes={had_bytes} archived={archived}\n"),
        Event::ConfigSaveFailed { kind, os_code } => match os_code {
            Some(code) => format!("{head}config_save_failed error_kind={kind} os_code={code}\n"),
            None => format!("{head}config_save_failed error_kind={kind}\n"),
        },
        Event::ConfigSaveRecovered => format!("{head}config_save_recovered\n"),
        Event::SessionManifestBroken { had_raw, archived } => {
            format!("{head}session_manifest_broken had_raw={had_raw} archived={archived}\n")
        }
        Event::SessionRestorePartial {
            failed,
            degraded,
            dropped,
            deferred,
        } => {
            format!(
                "{head}session_restore_partial failed={failed} degraded={degraded} dropped={dropped} deferred={deferred}\n"
            )
        }
        Event::SnapshotWriteFailed { phase } => {
            format!("{head}snapshot_write_failed phase={phase}\n")
        }
    }
}

/// 安装进程级 panic hook：先写本地日志，再链回原 hook（调试控制台仍可见）。
/// 日志路径不可用或写入失败时保持沉默，hook 本身绝不 panic。
pub(crate) fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = LOG_DIR.get() {
            let (kind, len) = payload_summary(info.payload());
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_owned();
            let location = info
                .location()
                .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
                .unwrap_or_else(|| "unknown".to_owned());
            let line = format_panic_line(&location, &thread, kind, len, SystemTime::now());
            let _ = append_panic(dir, &line);
        }
        previous(info);
    }));
}

fn payload_summary(payload: &(dyn std::any::Any + Send)) -> (&'static str, usize) {
    if let Some(text) = payload.downcast_ref::<&'static str>() {
        ("str", text.len())
    } else if let Some(text) = payload.downcast_ref::<String>() {
        ("string", text.len())
    } else {
        ("other", 0)
    }
}

fn format_panic_line(
    location: &str,
    thread: &str,
    kind: &'static str,
    len: usize,
    now: SystemTime,
) -> String {
    format!(
        "{} event=panic version={} build={} os={} arch={} profile={} thread={} location={} payload_kind={} payload_len={}\n",
        utc_timestamp(now),
        env!("CARGO_PKG_VERSION"),
        quote(env!("EDITPAD_BUILD")),
        std::env::consts::OS,
        std::env::consts::ARCH,
        profile(),
        quote(thread),
        quote(location),
        kind,
        len,
    )
}

/// panic 路径不用普通写锁：若正好在日志路径内 panic，宁可直接追加一行，
/// 也不能阻塞或递归。
fn append_panic(dir: &Path, line: &str) -> io::Result<()> {
    let _ = fs::create_dir_all(dir);
    let path = dir.join(LOG_FILE_NAME);
    let _guard = WRITE_LOCK.try_lock().ok();
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(line.as_bytes())
}

/// 生成“复制诊断信息”的文本：版本/构建/平台、日志位置与日志尾部。
/// 只读 `logs/editpad.log`，不扫描实例目录、不碰文档/配置/剪贴板。
pub(crate) fn report(dir: Option<&Path>) -> String {
    let mut out = String::new();
    out.push_str("Editpad diagnostics\n");
    out.push_str(&format!("version: {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("build: {}\n", env!("EDITPAD_BUILD")));
    out.push_str(&format!(
        "os: {} ({})\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    out.push_str(&format!("profile: {}\n", profile()));
    let Some(dir) = dir else {
        out.push_str("log_dir: unavailable\n");
        return out;
    };
    out.push_str(&format!("log_dir: {}\n", dir.display()));
    let path = dir.join(LOG_FILE_NAME);
    match fs::metadata(&path) {
        Ok(meta) => out.push_str(&format!(
            "log_file: {} (bytes={})\n",
            path.display(),
            meta.len()
        )),
        Err(_) => out.push_str("log_file: not created\n"),
    }
    out.push_str("--- recent log lines ---\n");
    match read_tail(&path, REPORT_TAIL_BYTES) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let lines: Vec<&str> = text.lines().rev().take(REPORT_TAIL_LINES).collect();
            for line in lines.into_iter().rev() {
                out.push_str(line);
                out.push('\n');
            }
        }
        Err(_) => out.push_str("(no log yet)\n"),
    }
    out
}

fn read_tail(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((len - start).min(max_bytes) as usize);
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

fn profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn utc_timestamp(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 → (year, month, day) in the proleptic Gregorian calendar.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        crate::test_scratch::dir(&format!("diagnostics-{tag}"))
    }

    #[test]
    fn event_lines_have_fixed_fields_and_no_user_payload_slot() {
        let line = format_event(
            &Event::ConfigUnreadable {
                had_bytes: true,
                archived: false,
            },
            UNIX_EPOCH,
        );
        assert!(line.contains("event=config_unreadable"));
        assert!(line.contains("had_bytes=true"));
        assert!(line.contains("archived=false"));
        assert!(line.contains("T00:00:00Z"));
        assert!(line.ends_with('\n'));
        let retry = format_event(
            &Event::ConfigSaveFailed {
                kind: "PermissionDenied".to_owned(),
                os_code: Some(5),
            },
            UNIX_EPOCH,
        );
        assert!(retry.contains("error_kind=PermissionDenied"));
        assert!(retry.contains("os_code=5"));
    }

    #[test]
    fn panic_summary_never_carries_payload_text() {
        let secret = "SECRET_PANIC_PAYLOAD_77";
        let (kind, len) = payload_summary(&secret);
        assert_eq!(kind, "str");
        assert_eq!(len, secret.len());
        let line = format_panic_line("src/main.rs:1:2", "main", kind, len, UNIX_EPOCH);
        assert!(line.contains("event=panic"));
        assert!(line.contains("payload_kind=str"));
        assert!(!line.contains(secret), "panic 原文不得进入日志");
        let owned: String = secret.to_owned();
        assert_eq!(payload_summary(&owned).0, "string");
        assert_eq!(payload_summary(&42_u32), ("other", 0));
    }

    #[test]
    fn bounded_log_drops_lines_at_limit_and_rotates_at_startup() {
        let dir = scratch("limit");
        fs::create_dir_all(&dir).unwrap();
        let line = "2026-01-01T00:00:00Z event=app_started\n";
        let limit = (line.len() * 2) as u64;
        for _ in 0..5 {
            append_bounded(&dir, line, limit).unwrap();
        }
        let path = dir.join(LOG_FILE_NAME);
        assert_eq!(fs::metadata(&path).unwrap().len(), limit);
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{line}{line}"));
        rotate_if_full(&dir, limit);
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(dir.join(LOG_ROTATED_NAME)).unwrap(),
            format!("{line}{line}")
        );
    }

    #[test]
    fn report_only_carries_header_and_own_log_tail() {
        let dir = scratch("report");
        fs::create_dir_all(&dir).unwrap();
        let mut many = String::new();
        for i in 0..100 {
            many.push_str(&format!("line-{i:03}\n"));
        }
        fs::write(dir.join(LOG_FILE_NAME), many).unwrap();
        fs::write(dir.join("unrelated-secret.txt"), "DO_NOT_COPY_THIS").unwrap();
        let text = report(Some(&dir));
        assert!(text.contains("Editpad diagnostics"));
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
        assert!(text.contains("line-099"));
        assert!(!text.contains("line-000"), "只保留最近 64 行");
        assert!(
            !text.contains("DO_NOT_COPY_THIS"),
            "不得扫描日志目录外的文件"
        );
        let none = report(None);
        assert!(none.contains("log_dir: unavailable"));
    }

    #[test]
    fn uninitialized_logging_is_a_noop() {
        // 本进程没有在测试里调用 init；全局 sink 未装时不能创建任何文件。
        log(Event::AppStarted);
        assert!(LOG_DIR.get().is_none());
    }
}
