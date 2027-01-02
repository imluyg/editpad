use super::*;

/// 查找防抖窗口：窗口内的新输入会作废旧任务（置位其取消标志）并另排新任务。
pub(crate) const FIND_DEBOUNCE_MS: u64 = 200;

/// 一次后台查找扫描的输入快照。`doc` 是 rope 的结构共享克隆（O(1)，
/// 不拷贝正文）；`cancelled` 指向应用状态里的当前代取消标志——
/// 新输入会把上一代的标志置位，睡醒后的旧任务检查到即放弃扫描。
#[derive(Clone)]
pub(crate) struct FindScanPayload {
    pub(crate) seq: u64,
    pub(crate) doc: editpad_core::Document,
    pub(crate) query: String,
    pub(crate) case_sensitive: bool,
    /// P70：正则模式（query 为原始正则；扫描走全文 to_text + fancy-regex）
    pub(crate) regex: bool,
    /// 本代任务的取消标志（新任务排队时把上一代置位）
    pub(crate) cancelled: Arc<AtomicBool>,
    /// 防抖窗口毫秒数（生产走 [`FIND_DEBOUNCE_MS`]；测试注入小值）
    pub(crate) debounce_ms: u64,
}

/// 一次文档扫描的产出（L-19）：命中 + 「扫描是否因触到上限而提前收工」。
///
/// `capped` 由扫描方给出——它手里有证据（探测式多要了一条），而造表时看到
/// 整词过滤后的长度已经拿不到了。方向上**宁多报不漏报**：宁可说"结果可能
/// 不完整"而其实完整，也不能反过来让人以为看全了。
pub(crate) struct ScanOutcome {
    pub(crate) hits: Vec<editpad_core::MatchPos>,
    pub(crate) capped: bool,
}

impl From<Vec<editpad_core::MatchPos>> for ScanOutcome {
    /// 只给命中的形态（测试注入的扫描函数大多如此）：视为"没触顶"。
    fn from(hits: Vec<editpad_core::MatchPos>) -> Self {
        Self {
            hits,
            capped: false,
        }
    }
}

/// 查找任务的事件驱动（扫描函数与防抖时长均可注入以便测试，同 [`drive_load`] 做法）。
///
/// 保证语义：无论扫描成功、被取消还是 **panic**，都恰好回一条 `FindScanDone`
/// ——否则查找栏会永久停在「查找中…」。过期结果由 update 按 seq 二次过滤。
///
/// P301：命中表在这里（后台线程）就地造好——「能否按行二分」那趟 O(表长) 判序
/// 刚扫完全文、表还热着，顺手算完；UI 线程收到的是成品，只把 `Rc` 挂上编辑器。
///
/// L-19：扫描产出改成 [`ScanOutcome`]（`O: Into<ScanOutcome>`，所以只回一串
/// 命中的既有注入式夹具照样编译），上限截断与 `capped` 都收在
/// [`FindHitTable::new`] 那一处。
pub(crate) async fn drive_find_scan<F, O>(payload: FindScanPayload, scan: F) -> Message
where
    F: FnOnce(&editpad_core::Document, &str, bool, bool) -> O + Send + 'static,
    O: Into<ScanOutcome>,
{
    let table = await_on_thread(move || {
        // 防抖：真正的取消由 cancelled 标志完成——新输入排队时置位上一代，
        // 这里睡满窗口后检查，被作废的任务直接退出、不浪费一次全文扫描
        std::thread::sleep(std::time::Duration::from_millis(payload.debounce_ms));
        if payload.cancelled.load(Ordering::Relaxed) {
            return FindHitTable::default();
        }
        // P5 同款兜底：扫描崩溃也要回消息（空表），不能让 UI 永久等待
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let out: ScanOutcome = scan(
                &payload.doc,
                &payload.query,
                payload.case_sensitive,
                payload.regex,
            )
            .into();
            FindHitTable::new(out.hits, out.capped)
        }))
        .unwrap_or_default()
    })
    .await
    // 线程没送回结果（panic 到断链）同样按空表收尾，保证「必回一条」
    .unwrap_or_default();
    Message::FindScanDone(payload.seq, table)
}

/// 查找/替换输入的转义解析（P22 补充能力）：
/// `\n` `\r` `\t` `\\` 分别解析为换行、回车、制表符、反斜杠；
/// 其他未知转义保持原样（`\q` 仍是 `\q`），不做半截猜测。
///
/// 这让用户可以搜索/替换换行与制表符等不可见字符——
/// 也是未来多行查询的输入入口。
pub(crate) fn unescape_query(q: &str) -> String {
    let mut out = String::with_capacity(q.len());
    let mut chars = q.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            // 未知转义或孤立反斜杠：按字面保留
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

// ---------- A8：在文件中查找（设计 docs/find-in-files-design.md §3.2） ----------

/// 一条命中：位置 + 扫描时预计算的行摘录（面板展示零文件回读——
/// 结果只存命中不驻留全文的设计约束）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileHit {
    pub(crate) pos: editpad_core::MatchPos,
    pub(crate) excerpt: String,
}

/// 一个文件的命中结果（面板按文件分组展示）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileHits {
    pub(crate) path: std::path::PathBuf,
    pub(crate) hits: Vec<FileHit>,
}

/// 三重封顶（设计 §3.2）：任一触达即截断明示并提前收尾。
pub(crate) const FIF_MAX_FILES: usize = 20_000;
pub(crate) const FIF_MAX_TOTAL_HITS: usize = 5_000;
pub(crate) const FIF_MAX_HITS_PER_FILE: usize = 1_000;
/// 面板摘录窗口列数（与查找全部面板 FIND_ALL_EXCERPT_COLS 同量级）。
pub(crate) const FIF_EXCERPT_COLS: usize = 96;

/// 一次「在文件中查找」后台扫描的输入快照。封顶参数显式入参
/// （生产走上面常量，测试注入小值）；`cancelled`/`progress` 与应用
/// 状态共享——前者供 UI 取消，后者供面板标题实时读已扫文件数。
#[derive(Clone)]
pub(crate) struct FifScanPayload {
    pub(crate) seq: u64,
    pub(crate) dir: std::path::PathBuf,
    pub(crate) query: String,
    pub(crate) case_sensitive: bool,
    pub(crate) regex: bool,
    pub(crate) whole_word: bool,
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) progress: Arc<AtomicUsize>,
    pub(crate) max_files: usize,
    pub(crate) max_total_hits: usize,
    pub(crate) max_hits_per_file: usize,
    /// 目录遍历的用户包含/排除；`.gitignore` 仍由 core 先行应用。
    pub(crate) filter: editpad_core::WalkFilter,
}

/// 面板里用分号、逗号或换行分隔多条过滤模式；空项丢弃。
pub(crate) fn split_filter_patterns(raw: &str) -> Vec<String> {
    raw.split([';', ',', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

/// 目录扫描本体（同步、可直接单测）：walk_files 遍历 → 逐文件大小
/// 预检 → load_file（编码嗅探/二进制拒绝全继承）→ find_in_file。
/// 任一文件失败（二进制/IO）跳过不中断；每文件 progress +1。
///
/// 返回 `(结果, 触达封顶, 未完成匹配的文件数)`。第三项单列而非并进
/// 「零命中」：正则回溯超限只让**个别**文件没跑完，把它算成「无命中」
/// 就等于替用户把一个坏查询伪装成一个好答案。
pub(crate) fn fif_scan_dir(payload: &FifScanPayload) -> (Vec<FileHits>, bool, usize) {
    if payload.cancelled.load(Ordering::Relaxed) {
        return (Vec::new(), false, 0);
    }
    // P146：正则编译一次跨文件复用（曾每文件重编译，O(文件数) 次放大）；
    // 正则无效与 find_in_file 的「返回空表」口径一致——整批提前收尾
    let Some(matcher) =
        editpad_core::FifMatcher::build(&payload.query, payload.case_sensitive, payload.regex)
    else {
        return (Vec::new(), false, 0);
    };
    let mut results: Vec<FileHits> = Vec::new();
    let mut total_hits = 0usize;
    let mut failed_files = 0usize;
    let walk = editpad_core::walk_files_filtered(&payload.dir, payload.max_files, &payload.filter);
    let mut truncated = walk.truncated;
    for path in walk.files {
        if payload.cancelled.load(Ordering::Relaxed) {
            // 取消：已扫出的部分结果仍然有效，如实返回
            return (results, truncated, failed_files);
        }
        payload.progress.fetch_add(1, Ordering::Relaxed);
        // 大文件豁免（64 MB，同备份口径）
        if std::fs::metadata(&path)
            .map(|m| m.len() > editpad_core::MAX_SCAN_FILE_BYTES)
            .unwrap_or(true)
        {
            continue;
        }
        // 编码嗅探/二进制拒绝全继承：二进制或读取失败跳过该文件
        let Ok(loaded) = editpad_core::load_file(&path) else {
            continue;
        };
        let hits = match editpad_core::find_in_file_with(
            &loaded.text,
            &matcher,
            payload.whole_word,
            payload.max_hits_per_file,
        ) {
            Ok(hits) => hits,
            // 正则运行期失败（回溯超限等）：这个文件**没跑完**，与
            // 「跑完且零命中」是两件事，计数后继续扫其余文件。
            Err(_) => {
                failed_files += 1;
                continue;
            }
        };
        // 每文件封顶同样属于截断：命中数只报了前 `max_hits_per_file` 条，
        // 后面的没有进入结果。以前这里只把「总命中达到 max_total_hits」记为
        // truncated，单文件超限（且总量不足 5000）就会被当成完整结果展示。
        // 取满封顶就保守标截断（实际恰好等于上限也会标一次，宁可多提示）。
        if payload.max_hits_per_file > 0 && hits.len() >= payload.max_hits_per_file {
            truncated = true;
        }
        if hits.is_empty() {
            continue;
        }
        total_hits += hits.len();
        // 摘录随扫描一次算好（单遍切行；find_in_file 输出按行序升序）
        let excerpts = collect_excerpts(&loaded.text, &hits, FIF_EXCERPT_COLS);
        results.push(FileHits {
            path,
            hits: hits
                .into_iter()
                .zip(excerpts)
                .map(|(pos, excerpt)| FileHit { pos, excerpt })
                .collect(),
        });
        if total_hits >= payload.max_total_hits {
            truncated = true;
            break;
        }
    }
    (results, truncated, failed_files)
}

/// 按行序升序的命中批量提取行摘录（P147：切行复用 core 的
/// `for_each_line` 行界全集——find_all 的行号按 `\r\n`/`\r`/`\n`/VT/
/// FF/NEL/LS/PS 计数，曾自写 `\r\n` 切行，含 VT 等的文件摘录与命中
/// 行号错位）。
fn collect_excerpts(text: &str, hits: &[editpad_core::MatchPos], max_cols: usize) -> Vec<String> {
    let mut out = vec![String::new(); hits.len()];
    let mut hit_i = 0usize;
    editpad_core::for_each_line(text, |line_idx, content| {
        while hit_i < hits.len() && hits[hit_i].line == line_idx {
            out[hit_i] = crate::view::match_excerpt(content, hits[hit_i].col, max_cols);
            hit_i += 1;
        }
    });
    out
}

/// 「在文件中查找」任务的事件驱动（与 [`drive_find_scan`] 同骨架：
/// [`await_on_thread`] + catch_unwind 兜底）。无论成功、取消还是 panic 都
/// 恰好回一条 `FifScanDone`，UI 永不永久等待；过期结果由 update 按
/// seq 二次过滤。
pub(crate) async fn drive_find_in_files(payload: FifScanPayload) -> Message {
    let seq = payload.seq;
    let (results, truncated, failed) = await_on_thread(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fif_scan_dir(&payload)))
            .unwrap_or((Vec::new(), false, 0))
    })
    .await
    .unwrap_or((Vec::new(), false, 0));
    Message::FifScanDone(seq, results, truncated, failed)
}

// ---------- A8 Phase 4（预览）: 在文件中替换的只读统计 ----------

/// 一次「替换预览」的输入：只带 FIF 结果里的路径与当前查询/替换条件，
/// 不带命中表——预览要按**当前磁盘内容**重算，结果可能与扫描时略漂移
/// （同 FIF 跳转口径）。
#[derive(Clone)]
pub(crate) struct FifReplacePreviewPayload {
    pub(crate) seq: u64,
    pub(crate) paths: Vec<std::path::PathBuf>,
    pub(crate) query: String,
    pub(crate) replacement: String,
    pub(crate) case_sensitive: bool,
    pub(crate) regex: bool,
    pub(crate) whole_word: bool,
    /// 已打开页的身份键（lexical_path_key）——批量替换会跳过它们：
    /// 磁盘改了而内存页还是旧内容，下一次保存就会把替换结果覆回去。
    pub(crate) open_paths: std::collections::HashSet<String>,
}

/// 一个**预览判定可替换**的文件在预览那一刻的磁盘快照：落盘前据它复核
/// 「预览之后有没有被人改过」（R-30 的写前复核）。只带身份与快照，不带
/// 正文——预览不驻留全文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FifReplaceTarget {
    pub(crate) path: std::path::PathBuf,
    /// 预览读到的磁盘字节数（落盘前重查，变了即跳过）
    pub(crate) len: u64,
    /// 预览读到的修改时间；`None` = 该文件系统不提供（那就只比大小）。
    pub(crate) modified: Option<std::time::SystemTime>,
    /// 预览认出的落盘编码（M1/E2 起含 UTF-16LE/BE，写盘带 BOM）。
    /// 落盘前再确认一次：编码在预览之后被改过就跳过，不按旧判断写出
    /// 另一种编码。
    pub(crate) encoding: editpad_core::SaveEncoding,
}

/// 预览结果：只统计，不落盘。skipped 汇总打开页/超大/二进制/未知编码/
/// 读取失败；failed 单列正则运行期错误（与 FIF 扫描 N-15 同口径）。
/// `targets` 是「确认后可以写哪些文件」的唯一依据——「全部替换」只处理它。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FifReplacePreview {
    pub(crate) files: usize,
    pub(crate) replacements: usize,
    pub(crate) skipped: usize,
    pub(crate) failed: usize,
    pub(crate) targets: Vec<FifReplaceTarget>,
}

/// 预览本体（同步、可单测）：逐文件重读 → 编码支持性检查 → matcher 纯替换。
/// **不写任何文件**；新文本算完即丢，只留次数与写前快照。
pub(crate) fn fif_replace_preview(payload: &FifReplacePreviewPayload) -> FifReplacePreview {
    let Some(matcher) =
        editpad_core::FifMatcher::build(&payload.query, payload.case_sensitive, payload.regex)
    else {
        return FifReplacePreview {
            failed: 1,
            ..FifReplacePreview::default()
        };
    };
    let mut out = FifReplacePreview::default();
    for path in &payload.paths {
        if payload
            .open_paths
            .contains(&editpad_core::lexical_path_key(path))
        {
            out.skipped += 1;
            continue;
        }
        // 写前快照读在重读正文**前后各一次**：两次一致才说明「正文对应这个
        // 大小/mtime」，否则文件正好在我们读的当口被改了，宁可跳过。
        let Ok(before) = std::fs::metadata(path) else {
            out.skipped += 1;
            continue;
        };
        if !before.is_file() || before.len() > editpad_core::MAX_SCAN_FILE_BYTES {
            out.skipped += 1;
            continue;
        }
        let Ok(loaded) = editpad_core::load_file(path) else {
            out.skipped += 1;
            continue;
        };
        let Ok(after) = std::fs::metadata(path) else {
            out.skipped += 1;
            continue;
        };
        if !after.is_file()
            || after.len() != before.len()
            || after.modified().ok() != before.modified().ok()
        {
            out.skipped += 1;
            continue;
        }
        // M1/E2 起 loader 能自动识别的编码都已进入 SaveEncoding 全集（含
        // UTF-16LE/BE）；保留反查失败跳过，作为未来未知格式的防线。
        let Some(encoding) = editpad_core::SaveEncoding::from_label(loaded.encoding) else {
            out.skipped += 1;
            continue;
        };
        match matcher.replace_all(&loaded.text, &payload.replacement, payload.whole_word) {
            Ok((_new_text, count)) => {
                if count > 0 {
                    out.files += 1;
                    out.replacements += count;
                    out.targets.push(FifReplaceTarget {
                        path: path.clone(),
                        len: after.len(),
                        modified: after.modified().ok(),
                        encoding,
                    });
                }
            }
            Err(_) => out.failed += 1,
        }
    }
    out
}

/// 与 drive_find_in_files 同骨架：后台线程 + catch_unwind，必回一条
/// FifReplacePreviewDone；stale 结果由 update 按 seq 丢弃。
pub(crate) async fn drive_fif_replace_preview(payload: FifReplacePreviewPayload) -> Message {
    let seq = payload.seq;
    let preview = await_on_thread(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fif_replace_preview(&payload)
        }))
        .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    Message::FifReplacePreviewDone(seq, preview)
}

// ---------- A8 Phase 4（落盘）: 确认后的在文件中替换 ----------

/// 一次「全部替换」落盘的输入：**只**带预览报告可替换的目标（路径 + 写前
/// 快照），不带 FIF 全量结果——没被预览认可的文件一个都不碰。
#[derive(Clone)]
pub(crate) struct FifReplaceAllPayload {
    pub(crate) seq: u64,
    pub(crate) targets: Vec<FifReplaceTarget>,
    pub(crate) query: String,
    pub(crate) replacement: String,
    pub(crate) case_sensitive: bool,
    pub(crate) regex: bool,
    pub(crate) whole_word: bool,
    /// 发起落盘那一刻的已打开页身份键——再查一次：预览之后新开的页也要躲开
    /// （批量写盘期间 busy 挡住新开页，这里兜的是「预览与点击之间」那段窗口）。
    pub(crate) open_paths: std::collections::HashSet<String>,
}

/// 落盘失败清单最多留几条（面板逐条列出）：失败总数由 `failed` 交代，
/// 只留前几条路径免得一次坏权限把整个面板撑爆。
pub(crate) const FIF_MAX_REPORTED_FAILURES: usize = 20;

/// 落盘结果：与预览同形（已改 / 跳过 / 失败），但语义是**已经发生**。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FifReplaceApplied {
    pub(crate) files: usize,
    pub(crate) replacements: usize,
    pub(crate) skipped: usize,
    pub(crate) failed: usize,
    /// 失败文件清单（封顶 [`FIF_MAX_REPORTED_FAILURES`] 条，`failed` 才是总数）
    pub(crate) failed_paths: Vec<std::path::PathBuf>,
    /// 批量覆盖时文件历史写入的第一条错误；历史失败从不阻止源文件保存。
    pub(crate) history_error: Option<String>,
}

/// 记一次文件级失败：计数照实、清单封顶。
fn note_failed(out: &mut FifReplaceApplied, path: &std::path::Path) {
    out.failed += 1;
    if out.failed_paths.len() < FIF_MAX_REPORTED_FAILURES {
        out.failed_paths.push(path.to_path_buf());
    }
}

/// 目标文件是否仍是预览那一刻的那一份（大小与 mtime 等值）。
///
/// `None` = 文件已经不在了/读不到元数据（计失败）；`Some(false)` = 还在但
/// 已不是预览那一刻的那一份（计跳过）。
fn fif_target_unchanged(path: &std::path::Path, target: &FifReplaceTarget) -> Option<bool> {
    let meta = std::fs::metadata(path).ok()?;
    Some(meta.is_file() && meta.len() == target.len && meta.modified().ok() == target.modified)
}

/// 落盘本体（同步、可单测）：逐文件复核 → 重读重算 → 写 `.bak` → 原子保存。
///
/// 三道闸门（R-30）：
/// 1. 已打开页照旧跳过——磁盘改了而内存页还是旧内容，下次保存就会把替换
///    结果覆回去；
/// 2. 预览之后被改过（大小 / mtime 任一不符）→ 跳过：我们统计的是旧那份，
///    对新内容写旧结果就是另一种误伤；
/// 3. 逐文件先写同目录 `.bak`（simple 覆盖式），备份拿不到就**不保存**
///    ——没有回退副本的批量写盘不允许发生。
///
/// 不做跨文件撤销；任一文件失败只影响该文件（原子写保证目标要么全旧要么
/// 全新），摘要如实列出。
#[cfg(test)]
pub(crate) fn fif_replace_all(payload: &FifReplaceAllPayload) -> FifReplaceApplied {
    fif_replace_all_inner(payload, None)
}

/// 带文件历史存储的批量替换入口。捕获发生在每个文件原子覆盖之前；保存失败
/// 时回滚该文件的捕获，历史失败只记一条诊断、不改变替换结果。
pub(crate) fn fif_replace_all_with_history(
    payload: &FifReplaceAllPayload,
    history: Option<&editpad_core::file_history::FileHistoryStore>,
) -> FifReplaceApplied {
    fif_replace_all_inner(payload, history)
}

fn fif_replace_all_inner(
    payload: &FifReplaceAllPayload,
    history: Option<&editpad_core::file_history::FileHistoryStore>,
) -> FifReplaceApplied {
    let Some(matcher) =
        editpad_core::FifMatcher::build(&payload.query, payload.case_sensitive, payload.regex)
    else {
        // 正则都编译不出来：整批一个文件也落不了，如实记失败，不伪装成跳过
        let mut out = FifReplaceApplied::default();
        for target in &payload.targets {
            note_failed(&mut out, &target.path);
        }
        return out;
    };
    let mut out = FifReplaceApplied::default();
    for target in &payload.targets {
        if payload
            .open_paths
            .contains(&editpad_core::lexical_path_key(&target.path))
        {
            out.skipped += 1;
            continue;
        }
        // 复核：预览之后文件变过？变了就不写——我们统计的是旧那份
        match fif_target_unchanged(&target.path, target) {
            Some(true) => {}
            Some(false) => {
                out.skipped += 1;
                continue;
            }
            None => {
                note_failed(&mut out, &target.path);
                continue;
            }
        }
        // 重读正文与编码（预览不驻留全文，写盘必须拿到当前这一份）
        let Ok(loaded) = editpad_core::load_file(&target.path) else {
            note_failed(&mut out, &target.path);
            continue;
        };
        // 读完再复核一次：读的当口被改过，手里这份正文就不再是要落盘的那份
        match fif_target_unchanged(&target.path, target) {
            Some(true) => {}
            Some(false) => {
                out.skipped += 1;
                continue;
            }
            None => {
                note_failed(&mut out, &target.path);
                continue;
            }
        }
        let Some(encoding) = editpad_core::SaveEncoding::from_label(loaded.encoding) else {
            out.skipped += 1;
            continue;
        };
        if encoding != target.encoding {
            // 预览之后编码变了（被别的工具另存过）：按旧判断落盘会写出另一种
            // 编码，跳过比猜一个更安全
            out.skipped += 1;
            continue;
        }
        let (new_text, count) =
            match matcher.replace_all(&loaded.text, &payload.replacement, payload.whole_word) {
                Ok(pair) => pair,
                Err(_) => {
                    note_failed(&mut out, &target.path);
                    continue;
                }
            };
        if count == 0 {
            // 复核到内容已无命中：不写、也不留空备份
            out.skipped += 1;
            continue;
        }
        // 先备份再保存：备份失败即放弃该文件，绝不写没有回退副本的文件
        if !matches!(
            perform_backup_before_overwrite(
                &target.path,
                editpad_core::settings::BACKUP_MODE_SIMPLE
            ),
            Some(BackupNote::Backed(_))
        ) {
            note_failed(&mut out, &target.path);
            continue;
        }
        let (captured, history_err) = match history {
            Some(store) => crate::file_history::capture_before_write(store, &target.path),
            None => (None, None),
        };
        if let Some(err) = history_err {
            if out.history_error.is_none() {
                out.history_error = Some(err);
            }
        }
        let doc = editpad_core::Document::from_str(&new_text);
        // 预览时的比对戳（大小 + mtime）在真正提交前再复核一次：预览之后的
        // 外部改动已被上面的预检拦住，写盘途中的改动由这个预期戳在 rename
        // 前拦住。文件系统不提供 mtime 时退回当前可得戳，真不可得才不拦截。
        let expected = match target.modified {
            Some(modified) => editpad_core::ExpectedStamp::Exact((modified, target.len)),
            None => editpad_core::file_stamp(&target.path)
                .map(editpad_core::ExpectedStamp::Exact)
                .unwrap_or(editpad_core::ExpectedStamp::Unchecked),
        };
        match editpad_core::save_document_with_encoding_checked(
            &target.path,
            &doc,
            encoding.text_encoding(),
            expected,
        ) {
            Ok(_) => {
                drop(captured);
                out.files += 1;
                out.replacements += count;
            }
            // 写盘途中文件被外部改动：与预检拦下的情形同口径，计入跳过。
            Err(editpad_core::CoreError::ChangedOnDisk { .. }) => {
                if let Some(captured) = captured {
                    captured.rollback();
                }
                out.skipped += 1;
            }
            // 原子写：临时文件在 rename 前失败 ⇒ 目标文件仍是旧内容
            Err(_) => {
                if let Some(captured) = captured {
                    captured.rollback();
                }
                note_failed(&mut out, &target.path);
            }
        }
    }
    out
}

/// 带文件历史的批量替换驱动（生产入口）：
/// 历史异常已在 [`fif_replace_all_with_history`] 中降级为结果里的一条说明。
pub(crate) async fn drive_fif_replace_all_with_history(
    payload: FifReplaceAllPayload,
    history: Option<editpad_core::file_history::FileHistoryStore>,
) -> Message {
    let seq = payload.seq;
    let applied = await_on_thread(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            fif_replace_all_with_history(&payload, history.as_ref())
        }))
        .unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    Message::FifReplaceAllDone(seq, applied)
}
