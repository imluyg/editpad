use super::*;

/// 一次自动保存的结局（P63）：写盘成功 / 撞上外部修改被拒写 / 写盘失败 /
/// P146 代次过期作废（调度后页被编辑/回基线/改路径/关页——写盘动作
/// 本身被跳过，什么都没发生）。拒写不是失败——磁盘上发生了别人（其他
/// 编辑器/同步工具）的改动，盲写会覆盖它；裁决权交给 P52 外部修改提示条。
///
/// P271（原 P264）：`Written` 携带**实际写出的编码**。调度时刻到落盘之间用户
/// 可能改过编码菜单，落盘用的仍是调度时刻那份快照；消费端要能把标签对齐到
/// 磁盘上真实的字节，否则状态栏报的编码与文件内容不一致。
#[derive(Debug, Clone)]
pub(crate) enum AutosaveOutcome {
    Written(editpad_core::TextEncoding),
    SkippedExternalChange,
    Failed(String),
    Superseded,
}

/// 自动保存任务的落盘配置快照（P63/第 64 轮 ⑭：后台线程无 &Settings/
/// &Tab 可用，调度时刻随任务下发）。
pub(crate) struct AutosaveTask {
    /// 按标签页保存编码落盘（与手动保存同参，防静默转码）
    pub(crate) encoding: editpad_core::TextEncoding,
    /// 调度时刻的外部修改比对戳：醒来先校验再写，绝不盲写覆盖外部改动
    pub(crate) expected_stamp: Option<(std::time::SystemTime, u64)>,
    /// 防抖窗时长
    pub(crate) delay: std::time::Duration,
    /// P377（池 ⑩）：**调度时刻**的界面语言。失败文案在写盘线程成形，那里拿不到设置；
    /// 跟着任务走＝中途换语言不会改写已经发出去的那次失败说明。
    pub(crate) lang: editpad_core::Lang,
}

/// 一次自动保存的驱动：专属 OS 线程「睡满防抖窗 → 代次校验 → 写前校验
/// → 分块原子落盘」，结果经 [`await_on_thread`] 桥接回异步端（P5/P10 同款
/// 桥接，等待端不占执行器 worker；按页 inflight 去重保证同一页至多一个这样
/// 的线程）。
///
/// P63 写前校验：防抖睡眠期间磁盘可能被外部修改（焦点巡检只在窗口
/// 重聚焦时跑，救不了后台线程）。期望戳不一致即拒写并回报
/// [`AutosaveOutcome::SkippedExternalChange`]——原文件绝不盲写覆盖外部
/// 内容。期望戳为 None（从未记录，如测试注入的不存在路径）时保持旧
/// 语义直接写。
///
/// P146 代次校验：调度后页被编辑/撤销回基线/改路径/关页都会推进页的
/// 代次计数器（`gen`），本任务带着调度时刻的 `my_gen`——醒来不符即
/// 作废，不落盘（曾只校验磁盘戳：已作废快照照样写入，磁盘与 UI 双向
/// 失真；「放弃更改并关闭」的页也会被复活写盘）。
pub(crate) async fn drive_autosave_once(
    tab_id: u64,
    path: PathBuf,
    doc: editpad_core::Document,
    version: u64,
    gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    my_gen: u64,
    task: AutosaveTask,
) -> Message {
    use std::sync::atomic::Ordering;
    let thread_path = path.clone();
    let outcome = await_on_thread(move || {
        std::thread::sleep(task.delay);
        if gen.load(Ordering::Relaxed) != my_gen {
            AutosaveOutcome::Superseded
        } else if autosave_must_skip(task.expected_stamp, file_stamp(&path)) {
            AutosaveOutcome::SkippedExternalChange
        } else {
            let expected = task
                .expected_stamp
                .map(editpad_core::ExpectedStamp::Exact)
                .unwrap_or(editpad_core::ExpectedStamp::Unchecked);
            write_to_disk_checked(&path, &doc, task.encoding, task.lang, expected)
        }
    })
    .await
    // P155 取舍披露：这条只在「写盘线程 panic 到连 channel 都断了」时
    // 出现，且 AutosaveOutcome::Failed 收的是 String（IO 错误本就是
    // 系统 locale 文本，无法可靠翻译）。故此处固定取默认语言的文案，
    // 不为一个近乎不可达的分支把 lang 一路透传到后台任务。
    .unwrap_or_else(|_| {
        AutosaveOutcome::Failed(
            editpad_core::Key::StAutosaveThreadGone
                .text(editpad_core::Lang::default())
                .to_owned(),
        )
    });
    // 路径本体已随闭包移入写盘线程；回报携带同内容的克隆
    Message::TabAutosaved(tab_id, version, thread_path, outcome, my_gen)
}

/// 自动保存该用哪个编码落盘（P263 + M1/E2）：直接复用页面的唯一有效编码
/// 解析，与手动保存逐格同口径（显式偏好 > 源编码事实 > 标签兜底 > UTF-8）。
/// UTF-16LE/BE 已是可写目标，不再有“跳过该页”的特例。
pub(crate) fn autosave_encoding(tab: &Tab) -> editpad_core::TextEncoding {
    tab.effective_encoding()
}

/// 防抖窗睡满后的实际落盘动作（线程体调用；同步函数便于测试直击磁盘
/// 字节）。按传入编码落盘（与手动保存同参），编码附带的不可映射告警
/// 不上浮打扰。
///
/// **不做写前备份**（与手动保存的唯一差异）：自动保存是 2 秒节拍的重复
/// 覆写，备份到的只是「上一秒的自己」——没有保留价值，却带来持续的整文件
/// IO 放大，timestamped 模式下还是无界增长。备份语义属「用户显式覆写磁盘」，
/// 留在 `save()` 那条路径上。
#[cfg(test)]
pub(crate) fn write_to_disk(
    path: &Path,
    doc: &editpad_core::Document,
    encoding: editpad_core::TextEncoding,
    lang: editpad_core::Lang,
) -> AutosaveOutcome {
    write_to_disk_checked(
        path,
        doc,
        encoding,
        lang,
        editpad_core::ExpectedStamp::Unchecked,
    )
}

/// 带提交点预期戳的自动保存落盘。写盘线程睡醒后的预检与这里（rename
/// 前）的复核是两道互补的闸：前者挡住睡眠期间的外部改动，后者挡住写盘
/// 过程中发生的改动；两者都命中时按「跳过」回报，不把写盘失败报给用户。
pub(crate) fn write_to_disk_checked(
    path: &Path,
    doc: &editpad_core::Document,
    encoding: editpad_core::TextEncoding,
    lang: editpad_core::Lang,
    expected: editpad_core::ExpectedStamp,
) -> AutosaveOutcome {
    match editpad_core::save_document_with_encoding_checked(path, doc, encoding, expected) {
        Ok(_) => AutosaveOutcome::Written(encoding),
        Err(editpad_core::CoreError::ChangedOnDisk { .. }) => {
            AutosaveOutcome::SkippedExternalChange
        }
        // P377：CoreError 的 `Display` 恒中文，界面那条要用键表（外层前缀已是本地化的，
        // detail 再是中文就是「英文半句 + 中文半句」）
        Err(e) => AutosaveOutcome::Failed(e.message(lang)),
    }
}

/// 自动保存写前判定（纯函数可单测，P63）：期望戳已知（Some）且与当前
/// 磁盘戳不一致 = 有外部修改（含文件被删），必须拒写。期望戳 None =
/// 从未记录（无从比对），不拦截——与 [`file_changed_externally`] 的
/// 「记录缺失不判定」口径一致，但这里反过来以期望戳为主语。
pub(crate) fn autosave_must_skip(
    expected: Option<(std::time::SystemTime, u64)>,
    current: Option<(std::time::SystemTime, u64)>,
) -> bool {
    expected.is_some() && current != expected
}

// ---------- 第 64 轮 ⑭：保存时备份磁盘旧版 ----------

/// 大文件豁免阈值：源文件超过此字节数跳过备份（复制耗时会拖慢保存，
/// 且 64MB+ 的日志类文件通常有专门的轮转手段）。取值对齐性能基准
/// 几十 MB 日志量级再留余量。
pub(crate) const MAX_BACKUP_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

/// timestamped 目录的留存上限。时间戳粒度为秒，显式保存连点、或长时间编辑
/// 一个大文件都能轻松攒出成百上千份整文件副本（「逐次留存」不该等于无限
/// 增长：既吃磁盘，也让目录里再也找不到有用的那一份）。
pub(crate) const MAX_TIMESTAMPED_BACKUPS: usize = 20;

/// timestamped 档的**时间序**键，可直接比较。
///
/// 形状＝`{name}.YYYYMMDD-HHMMSS[-序号].bak`，时间戳固定 15 字符。
/// ⚠️ 不能拿档名的字典序当时间序，那两句承诺都不成立：
/// * `-`(0x2D) 排在 `.`(0x2E) **之前** ⇒ 同秒里 `…-1.bak` 排在无后缀档前面，
///   而按 P148 的生成次序，无后缀那一档是同秒里**最早**的一次保存；
/// * 序号是十进制整数 ⇒ `-10` 排在 `-2` 之前。
///
/// 于是「排序后从头多出来的部分删掉」在淘汰边界落进同秒那一组时，
/// 删掉的是组里最新的几份、留下的是最旧的——`prune_timestamped_backups`
/// 那句「留最新的 N 份」因此说话不算。
///
/// 形状对不上的档名（时间戳不足 15 字符、后缀不是纯数字）按 `stamp`＋原档名比较，
/// 与改前的字典序落在同一档位上，不额外改变陌生文件的去留次序。
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ArchiveKey {
    stamp: String,
    seq: u32,
    raw: String,
}

impl ArchiveKey {
    /// `tail` ＝ 去掉 `{name}.` 前缀与 `.bak` 后缀之后的那一段。
    fn of(tail: &str) -> Self {
        const STAMP_LEN: usize = 15;
        let head_len = STAMP_LEN.min(tail.chars().count());
        let byte_head = tail
            .char_indices()
            .nth(head_len)
            .map(|(i, _)| i)
            .unwrap_or(tail.len());
        let seq = tail[byte_head..]
            .strip_prefix('-')
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        Self {
            stamp: tail[..byte_head].to_owned(),
            seq,
            raw: tail.to_owned(),
        }
    }
}

/// 回收 timestamped 目录里超出上限的历史档，**留最新的 N 份**。
///
/// 档名是 `{name}.YYYYMMDD-HHMMSS[-序号].bak`，时间序由 [`ArchiveKey`] 给出
/// （**不是**档名字典序——理由见那儿的注释）；排序后从头多出来的部分删掉，
/// 就等价于「留最新」。只处理本项目命名的文件，删不掉则忽略
/// （回收是收尾动作，不该让备份本身失败）。
fn prune_timestamped_backups(dir: &Path, name: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let prefix = format!("{name}.");
    let mut archive: Vec<(ArchiveKey, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            // 只回收本项目写的普通文件档；同名目录/链接不是历史档，不能占
            // 留存名额（否则一个“最新”的目录就会挤掉真实的旧备份）。
            if !e.file_type().ok()?.is_file() {
                return None;
            }
            let file = e.path();
            let stem = file.file_name()?.to_string_lossy().into_owned();
            if !(stem.starts_with(&prefix) && stem.ends_with(".bak")) {
                return None;
            }
            // 形状对不上就把条目原样放过：目录里可能有个恰好叫
            // `{name}.bak` 的东西（同步工具／手工拷贝），它既不是本项目的
            // 历史档，也扛不住下标切分——起止倒置会当场 panic，而这条清扫
            // 路径挂在**保存**的同步调用链上。
            let tail = stem.get(prefix.len()..stem.len() - ".bak".len())?;
            if !archive_tail_is_project_shaped(tail) {
                // 只按前缀/后缀还能撞上 `{name}.1.bak`、`{name}.manual.bak`：
                // 前者被 ArchiveKey 当成时间戳 "1" 排到最旧而删掉手工文件，
                // 后者被当成最新占住留存名额、挤掉项目自己的真实旧备份。
                // 本项目只会写 15 位 `YYYYMMDD-HHMMSS`（同秒追加 `-正整数`）；
                // 其余同前缀同后缀的文件一律放过，不计数也不删除。
                return None;
            }
            Some((ArchiveKey::of(tail), file))
        })
        .collect();
    if archive.len() <= MAX_TIMESTAMPED_BACKUPS {
        return;
    }
    archive.sort();
    for (_, stale) in archive.into_iter().rev().skip(MAX_TIMESTAMPED_BACKUPS) {
        let _ = std::fs::remove_file(stale);
    }
}

/// 备份文件名去掉 `{name}.` 前缀与 `.bak` 后缀后的尾巴，是否为本项目生成
/// 的时间戳形状：`YYYYMMDD-HHMMSS`（8 位数字＋`-`＋6 位数字），同秒追加
/// `-正整数` 序号。只验形状不验日历合法性（允许范围由生成侧墙钟给出）。
fn archive_tail_is_project_shaped(tail: &str) -> bool {
    let bytes = tail.as_bytes();
    if bytes.len() < 15
        || !bytes[..8].iter().all(|b| b.is_ascii_digit())
        || bytes[8] != b'-'
        || !bytes[9..15].iter().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    let rest = &bytes[15..];
    rest.is_empty()
        || (rest.len() > 1
            && rest[0] == b'-'
            && rest[1..].iter().all(|b| b.is_ascii_digit())
            && tail[16..].parse::<u32>().is_ok_and(|seq| seq >= 1))
}

/// 写前备份磁盘旧版（⑭）。返回状态栏提示文本；None = 无事发生。
///
/// 口径：
/// * 目标文件不存在（新建/另存到新路径）→ 无旧版可备份，None；
/// * 源超过 [`MAX_BACKUP_SOURCE_BYTES`] → 跳过并提示；
/// * simple → 同目录 `name.bak` 覆盖式；
/// * timestamped → 同目录 `name.bak.d/` **目录**内
///   `name.YYYYMMDD-HHMMSS.bak` 历史留存（`.bak.d` 与 simple 的
///   `name.bak` 文件不同名，两模式可自由切换互不污染）；
/// * 任何 IO 失败都**不阻断保存**——降级为状态栏提示（备份是锦上添
///   花，不能成为丢保存的理由）。
///
/// P155：写盘前备份的结果说明（**语言无关**）。
///
/// 文案是界面语言的一部分，故这里只带「哪种结果 + 必要的动态值」，
/// 由展示侧（状态栏）按当前语言取文——与 [`crate::editor::EditErr`]
/// 同一口径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BackupNote {
    /// 源文件超过 64MB，按策略跳过
    SkippedLarge,
    /// 已备份到该路径
    Backed(std::path::PathBuf),
    /// 备份失败（不阻断保存）
    Failed(String),
}

impl BackupNote {
    /// 按界面语言取状态栏文案。
    pub(crate) fn text(&self, lang: editpad_core::Lang) -> String {
        use editpad_core::Key as K;
        match self {
            BackupNote::SkippedLarge => K::StBackupSkipLarge.text(lang).to_owned(),
            BackupNote::Backed(p) => {
                format!("{}{}", K::StBackupDone.text(lang), p.display())
            }
            BackupNote::Failed(e) => format!("{}{e}", K::StBackupFailed.text(lang)),
        }
    }
}

pub(crate) fn perform_backup_before_overwrite(path: &Path, mode: &str) -> Option<BackupNote> {
    use editpad_core::settings::{BACKUP_MODE_SIMPLE, BACKUP_MODE_TIMESTAMPED};
    if mode == editpad_core::settings::BACKUP_MODE_NONE {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_BACKUP_SOURCE_BYTES {
        return Some(BackupNote::SkippedLarge);
    }
    let name = path.file_name()?.to_string_lossy().to_string();
    let report = |r: std::io::Result<PathBuf>| match r {
        Ok(p) => Some(BackupNote::Backed(p)),
        Err(e) => Some(BackupNote::Failed(e.to_string())),
    };
    match mode {
        BACKUP_MODE_SIMPLE => {
            let bak = path.with_file_name(format!("{name}.bak"));
            report(std::fs::copy(path, &bak).map(|_| bak))
        }
        BACKUP_MODE_TIMESTAMPED => {
            let dir = path.with_file_name(format!("{name}.bak.d"));
            if let Err(e) = std::fs::create_dir_all(&dir) {
                return Some(BackupNote::Failed(e.to_string()));
            }
            let stamp = editor::local_datetime_stamp_compact();
            // P148：时间戳粒度为秒——同秒内的第二次保存曾直接覆盖前一次
            // 的「历史留存」，与模式承诺的逐次留存不符。目标已存在时追加
            // 序号（-1、-2…），同秒多次保存各自成档。
            let mut target = dir.join(format!("{name}.{stamp}.bak"));
            let mut seq = 1u32;
            while target.exists() {
                target = dir.join(format!("{name}.{stamp}-{seq}.bak"));
                seq += 1;
            }
            let note = report(std::fs::copy(path, &target).map(|_| target));
            // 本轮确实留了档才回收：失败时目录内容没变，不必动它
            if matches!(note, Some(BackupNote::Backed(_))) {
                prune_timestamped_backups(&dir, &name);
            }
            note
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 统一落盘入口：工作区根 `target/test-scratch`（`cargo clean` 可回收）。
    /// 2026-12-10 前这里与 `tests/mod.rs` 挂 TEMP、会话/保存类挂 crate 内
    /// target，两套口径并存；现在统一走 `crate::test_scratch`。
    fn scratch_dir(tag: &str) -> PathBuf {
        crate::test_scratch::dir(&format!("autosave-{tag}"))
    }

    #[test]
    fn timestamped_backups_are_pruned_to_the_newest_cap() {
        // 「逐次留存」不等于无限增长：目录里堆几百份整文件副本既吃穿磁盘，
        // 也让人再也找不到有用的那一份。
        let dir = scratch_dir("p-backup-cap");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("note.txt");
        std::fs::write(&target, "current").unwrap();
        let bak_dir = dir.join("note.txt.bak.d");
        std::fs::create_dir_all(&bak_dir).unwrap();
        // 40 份历史档，字典序即时间序（100000 最旧 → 100039 最新）
        for i in 0..40 {
            std::fs::write(
                bak_dir.join(format!("note.txt.20260101-{:06}.bak", 100_000 + i)),
                b"old",
            )
            .unwrap();
        }

        perform_backup_before_overwrite(&target, editpad_core::settings::BACKUP_MODE_TIMESTAMPED)
            .expect("timestamped 备份应成功");

        let names: Vec<String> = std::fs::read_dir(&bak_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names.len(),
            MAX_TIMESTAMPED_BACKUPS,
            "总数（含本轮新档）必须封顶在 {MAX_TIMESTAMPED_BACKUPS}，实际 {names:?}"
        );
        let has = |stamp: &str| names.iter().any(|n| n.ends_with(&format!("-{stamp}.bak")));
        assert!(has("100039"), "最新的历史档不能被删：{names:?}");
        assert!(has("100021"), "留存窗口内的档不能被删：{names:?}");
        assert!(!has("100020"), "超出上限的最旧档必须被回收：{names:?}");
        assert!(!has("100000"), "最旧档必须最先被回收：{names:?}");
        // 本轮新写的备份（时间戳非 20260101-1xxxxx）也在留存内 → 19 旧 + 1 新
        assert_eq!(
            names.iter().filter(|n| n.contains("20260101-")).count(),
            MAX_TIMESTAMPED_BACKUPS - 1,
            "留存的 19 份历史档 + 本轮新档 = 上限：{names:?}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// 同秒那一组的时间序：`…-1.bak` 要比无后缀档**新**（P148 的生成次序就是
    /// 无后缀＝同秒第一次保存），序号到两位数时 `-2` 也要排在 `-10` 之前。
    /// 拿档名字典序比较会把这两条同时弄反（`-` 0x2D < `.` 0x2E）。
    #[test]
    fn archive_key_orders_same_second_copies_by_sequence() {
        let key = |t: &str| ArchiveKey::of(t);
        assert!(
            key("20260101-000000") < key("20260101-000000-1"),
            "同秒里无后缀档是最早那次保存"
        );
        assert!(key("20260101-000000-1") < key("20260101-000000-2"));
        assert!(
            key("20260101-000000-2") < key("20260101-000000-10"),
            "序号按整数比，字典序会把 -10 排在 -2 前面"
        );
        assert!(
            key("20260101-000000-10") < key("20260101-000001"),
            "秒与秒之间仍按时间戳比，序号不许跨秒生效"
        );
    }

    /// 淘汰边界**落进同秒那一组**时，删掉的必须是组里最旧的几份。
    /// 这里直接调 `prune_timestamped_backups`：生产入口
    /// `perform_backup_before_overwrite` 只会往最新一端追加一个墙钟时间戳档，
    /// 构造不出「某一秒的一组正好压在边界上」这一形状（要的是确定性）。
    #[test]
    fn pruning_at_a_same_second_group_boundary_keeps_the_newest_copy() {
        let dir = scratch_dir("p-backup-same-second");
        fs::create_dir_all(&dir).unwrap();
        // 最旧那一秒里有三次保存：无后缀（第一次）、-1、-2
        for suffix in ["", "-1", "-2"] {
            std::fs::write(
                dir.join(format!("note.txt.20260101-000000{suffix}.bak")),
                b"old",
            )
            .unwrap();
        }
        // 再补 19 份更晚的档 ⇒ 共 22 份、上限 20 ⇒ 该回收最旧的**两份**
        for i in 0..19u32 {
            std::fs::write(dir.join(format!("note.txt.20260102-{i:06}.bak")), b"old").unwrap();
        }

        prune_timestamped_backups(&dir, "note.txt");

        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names.len(),
            MAX_TIMESTAMPED_BACKUPS,
            "总数必须封顶在上限，实际 {names:?}"
        );
        let has = |n: &str| names.iter().any(|x| x == n);
        assert!(
            !has("note.txt.20260101-000000.bak"),
            "组里最旧那一份（同秒第一次保存）必须最先被回收：{names:?}"
        );
        assert!(
            !has("note.txt.20260101-000000-1.bak"),
            "边界只吃两份 ⇒ 同秒第二次保存也该回收：{names:?}"
        );
        assert!(
            has("note.txt.20260101-000000-2.bak"),
            "改前它被当成「比无后缀档更旧」而最先删掉 ⇒ 组里最新那份必须留着：{names:?}"
        );
        assert!(
            has("note.txt.20260102-000018.bak"),
            "最新的档不能被删：{names:?}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// 回收只该动本项目命名的时间戳档（`{name}.YYYYMMDD-HHMMSS[-序号].bak`）。
    /// 旧筛选只认前缀 `{name}.` 与后缀 `.bak`：同步工具/用户放进 .bak.d 的
    /// `note.txt.1.bak` 被按“时间戳 1”当成最旧档直接删掉；
    /// `note.txt.manual.bak` 被当成最新档占住留存名额，挤掉真正的旧备份。
    /// 形状对不上的一律原样放过，也不计入上限。
    #[test]
    fn pruning_ignores_foreign_bak_files_in_the_backup_directory() {
        let dir = scratch_dir("p-backup-foreign");
        fs::create_dir_all(&dir).unwrap();
        for i in 0..MAX_TIMESTAMPED_BACKUPS {
            fs::write(
                dir.join(format!("note.txt.20260101-{:06}.bak", 100_000 + i)),
                b"old",
            )
            .unwrap();
        }
        fs::write(dir.join("note.txt.20260102-000000.bak"), b"new").unwrap();
        fs::write(dir.join("note.txt.1.bak"), b"manual a").unwrap();
        fs::write(dir.join("note.txt.manual.bak"), b"manual b").unwrap();
        fs::write(dir.join("note.txt.20260101-000000-extra.bak"), b"manual c").unwrap();
        fs::write(dir.join("note.txt.20260101-000000-0.bak"), b"manual d").unwrap();
        fs::create_dir(dir.join("note.txt.20260103-000000.bak")).unwrap();

        prune_timestamped_backups(&dir, "note.txt");

        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let valid: Vec<&String> = names
            .iter()
            .filter(|n| {
                dir.join(n).is_file()
                    && n.strip_prefix("note.txt.")
                        .and_then(|t| t.strip_suffix(".bak"))
                        .is_some_and(archive_tail_is_project_shaped)
            })
            .collect();
        assert_eq!(
            valid.len(),
            MAX_TIMESTAMPED_BACKUPS,
            "非项目档不计入上限，真实历史档仍须留存满 {MAX_TIMESTAMPED_BACKUPS} 份：{names:?}"
        );
        assert_eq!(fs::read(dir.join("note.txt.1.bak")).unwrap(), b"manual a");
        assert_eq!(
            fs::read(dir.join("note.txt.manual.bak")).unwrap(),
            b"manual b"
        );
        assert_eq!(
            fs::read(dir.join("note.txt.20260101-000000-extra.bak")).unwrap(),
            b"manual c"
        );
        assert_eq!(
            fs::read(dir.join("note.txt.20260101-000000-0.bak")).unwrap(),
            b"manual d"
        );
        assert!(dir.join("note.txt.20260103-000000.bak").is_dir());
        assert!(
            !names.iter().any(|n| n == "note.txt.20260101-100000.bak"),
            "真实旧档应被正常回收：{names:?}"
        );
        assert!(
            names.iter().any(|n| n == "note.txt.20260102-000000.bak"),
            "真实新档必须留住：{names:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// P263：自动保存不许改变文件编码。
    ///
    /// 改前的选码是 `save_encoding.unwrap_or(Utf8)`，而**刚从磁盘打开的文件
    /// `save_encoding` 恒为 `None`**（P67 语义）⇒ 打开一个 GBK 文件、敲一个字，
    /// 两秒后磁盘上就是 UTF-8，且自动保存路径没有任何提示。
    #[test]
    fn autosave_encoding_never_changes_the_files_own_encoding() {
        use editpad_core::{SaveEncoding as SE, TextEncoding as TE};
        let with = |source: Option<TE>, pref: Option<SE>, label: &str| {
            let mut tab = Tab::empty();
            tab.source_encoding = source;
            tab.save_encoding = pref;
            tab.encoding_label = label.to_owned();
            autosave_encoding(&tab)
        };
        // 没显式选过 ⇒ 沿用源编码事实（含 BOM 与 UTF-16 字节序）
        assert_eq!(with(Some(TE::Gbk), None, "GBK"), TE::Gbk);
        assert_eq!(with(Some(TE::Big5), None, "Big5"), TE::Big5);
        assert_eq!(with(Some(TE::UTF8), None, "UTF-8"), TE::UTF8);
        assert_eq!(with(Some(TE::UTF8_BOM), None, "UTF-8(BOM)"), TE::UTF8_BOM);
        assert_eq!(with(Some(TE::UTF16LE), None, "UTF-16LE"), TE::UTF16LE);
        assert_eq!(with(Some(TE::UTF16BE), None, "UTF-16BE"), TE::UTF16BE);
        // 兼容只有标签的旧页/合成状态：标签可反查就沿用，未知/空标签才落 UTF-8
        assert_eq!(with(None, None, "GBK"), TE::Gbk);
        assert_eq!(with(None, None, "UTF-16LE"), TE::UTF16LE);
        assert_eq!(with(None, None, "windows-1252"), TE::UTF8);
        assert_eq!(with(None, None, ""), TE::UTF8);
        // 用户显式选过的目标优先（那也是他选过的事）
        assert_eq!(with(Some(TE::UTF8), Some(SE::Gbk), "UTF-8"), TE::Gbk);
        assert_eq!(with(Some(TE::Gbk), Some(SE::Utf8), "GBK"), TE::UTF8);
        // 全集一致性：九种目标的标签都必须反查得回来
        for e in SE::ALL {
            assert_eq!(
                with(None, Some(e), ""),
                e.text_encoding(),
                "{e:?} 的目标编码必须落到同一模型"
            );
            assert_eq!(
                with(None, None, e.label()),
                e.text_encoding(),
                "{e:?} 的标签反查不回来"
            );
        }
    }

    /// P263 的落盘侧：按新规则选出的编码写盘后，磁盘字节必须仍是原编码字节。
    #[test]
    fn autosave_write_keeps_gbk_bytes_on_disk() {
        let dir = scratch_dir("p263-encoding");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("gbk.txt");
        // 磁盘上先有一个 GBK 文件，内容"中文"（GBK: D6D0 CEC4）
        std::fs::write(&target, [0xD6u8, 0xD0, 0xCE, 0xC4]).unwrap();
        let doc = editpad_core::Document::from_str("中文X");

        let mut tab = Tab::empty();
        tab.source_encoding = Some(editpad_core::TextEncoding::Gbk);
        tab.encoding_label = "GBK".to_owned();
        let enc = autosave_encoding(&tab);
        assert!(
            matches!(
                write_to_disk(&target, &doc, enc, editpad_core::Lang::default()),
                AutosaveOutcome::Written(_)
            ),
            "按 GBK 自动保存应当成功"
        );
        let written = std::fs::read(&target).unwrap();
        assert!(
            written.starts_with(&[0xD6, 0xD0, 0xCE, 0xC4]),
            "磁盘上必须还是 GBK 字节，实际 {written:?}"
        );
        // 这一句就是改前的行为：自动保存按 UTF-8 覆写，前四字节会变成 E4 B8 AD E6 96 87
        let utf8_head = "中文".as_bytes();
        assert_ne!(
            &written[..4],
            utf8_head,
            "前四字节等于 UTF-8 ⇒ 自动保存又转码了"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 自动保存的 2 秒节拍不该驱动「写前备份」：那只是把上一秒的自己复制一
    /// 份，既无保留价值，又是持续的整文件 IO 放大（timestamped 模式下更是
    /// 无界增长）。备份语义属「用户显式覆写磁盘」，即手动保存那条路径。
    #[test]
    fn autosave_write_does_not_produce_backup_copies() {
        let dir = scratch_dir("p-autosave-no-backup");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("note.txt");
        std::fs::write(&target, "disk v1").unwrap();

        let outcome = write_to_disk(
            &target,
            &editpad_core::Document::from_str("disk v2"),
            editpad_core::TextEncoding::UTF8,
            editpad_core::Lang::default(),
        );
        assert!(
            matches!(outcome, AutosaveOutcome::Written(_)),
            "实际 {outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "disk v2",
            "内容照常落盘"
        );
        assert!(
            !dir.join("note.txt.bak.d").exists() && !dir.join("note.txt.bak").exists(),
            "自动保存不得做写前备份"
        );

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn timestamped_backup_same_second_saves_keeps_each_copy() {
        // P148 回归：时间戳粒度为秒——同秒内的两次保存曾互相覆盖，
        // 「逐次留存」承诺失守。同秒第二次备份应落 -1 序号档。
        let dir = scratch_dir("backup-same-second");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("note.txt");
        std::fs::write(&target, "v1").unwrap();

        assert!(perform_backup_before_overwrite(&target, "timestamped").is_some());
        // 同秒内再备份一次（若跨秒则时间戳不同、各成一档，同样成立）
        std::fs::write(&target, "v2").unwrap();
        assert!(perform_backup_before_overwrite(&target, "timestamped").is_some());

        let bak_dir = dir.join("note.txt.bak.d");
        let backups: Vec<_> = std::fs::read_dir(&bak_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".bak"))
            .collect();
        assert_eq!(backups.len(), 2, "两次备份必须各自成档：{backups:?}");
        // 两份内容分别是 v1 / v2（顺序无关）
        let mut contents: Vec<String> = backups
            .iter()
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect();
        contents.sort();
        assert_eq!(contents, vec!["v1".to_owned(), "v2".to_owned()]);
        fs::remove_dir_all(&dir).ok();
    }

    /// 目录里混进一个恰好叫 `{name}.bak` 的条目（同步工具、手工拷贝都可能）
    /// 时，清扫不得把整个保存流程带崩：它不是本项目的形状，原样留着即可。
    #[test]
    fn prune_ignores_foreign_entry_that_looks_like_the_plain_backup() {
        let dir = scratch_dir("backup-foreign-entry");
        let bak_dir = dir.join("note.txt.bak.d");
        fs::create_dir_all(&bak_dir).unwrap();
        let foreign = bak_dir.join("note.txt.bak");
        std::fs::write(&foreign, "not ours").unwrap();

        prune_timestamped_backups(&bak_dir, "note.txt");

        assert!(foreign.exists(), "形状对不上的条目必须原样留着");
        fs::remove_dir_all(&dir).ok();
    }
}
