use super::*;

/// 批量关闭的范围（纯函数 [`batch_close_targets`] 的入参）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchCloseScope {
    /// 除 `keep` 页以外的全部候选
    Others(usize),
    /// `from` 页右侧的全部候选
    RightOf(usize),
}

/// 批量关闭的目标集合（纯函数便于测试，§3 P28 第 3 条）：
/// 在指定范围内收集全部**非固定**页下标（升序）。固定页豁免批量关闭；
/// keep/from 越界时返回空表（无目标 = 菜单项禁用、update 层 no-op）。
pub(crate) fn batch_close_targets(tabs: &[Tab], scope: BatchCloseScope) -> Vec<usize> {
    let len = tabs.len();
    match scope {
        BatchCloseScope::Others(keep) if keep < len => {
            (0..len).filter(|&i| i != keep && !tabs[i].pinned).collect()
        }
        BatchCloseScope::RightOf(from) if from < len => {
            ((from + 1)..len).filter(|&i| !tabs[i].pinned).collect()
        }
        _ => Vec::new(),
    }
}

/// 单个标签页的完整状态（P21）。
///
/// [`EditorHandle`] 内聚文档/光标/选区/撤销/高亮/滚动；标签页另持
/// 路径、置脏标记与编码标签。P18 版本守卫所需的版本号/防抖起点/
/// 自动保存在途标记也**按页独立**——后台页同样参与自动保存。
#[derive(Debug, Clone)]
pub(crate) struct Tab {
    /// P145：页的进程内唯一 id（单调递增，1 起，0 保留为「无页」哨兵）。
    /// 后台加载任务登记时记下发起页 id，`Loaded` 归页按 id 找页——
    /// 期间关页/换位导致的下标漂移不再串页/越界。进程内有效不入快照。
    pub(crate) id: u64,
    pub(crate) editor: EditorHandle,
    pub(crate) path: Option<PathBuf>,
    pub(crate) dirty: bool,
    pub(crate) encoding_label: String,
    /// M1/E2：该页**源文件的编码身份**（编码族 + 字节序 + BOM 事实）。
    /// 打开/恢复/保存成功时写入；`None` = 尚未有磁盘来源（未命名页/占位页），
    /// 有效编码此时回退到显式偏好或默认 UTF-8。
    pub(crate) source_encoding: Option<editpad_core::TextEncoding>,
    /// M1/E2：在途手动保存**实际选定的编码**。`start_save` 写入，`Saved` /
    /// `TabSaved` 回报消费——回报时即使页偏好或源编码被并发改动，标签与
    /// 源编码事实也按这次真正落盘的编码收口。
    pub(crate) pending_save_encoding: Option<editpad_core::TextEncoding>,
    /// 内容版本号：本页每次真实改动 +1（保存回报据此判断是否清脏）
    pub(crate) version: u64,
    /// 最近一次正文真实改动的时刻；`None` = 本进程尚未改过（刚装载或恢复）。
    /// 大页低频快照据此判断“停止编辑多久”，与光标/滚动活动无关。
    pub(crate) last_content_change: Option<std::time::Instant>,
    /// 首次出现“当前版本还没进入心跳快照”的时刻；连续编辑不会重置它，
    /// 大页的强制低频心跳据此保证最长等待有界。成功快照或版本重新对齐后清除。
    pub(crate) large_unsnapshotted_since: Option<std::time::Instant>,
    /// 本页自动保存任务在途标记
    pub(crate) autosave_inflight: bool,
    /// 当前占住 `autosave_inflight` 槽位的任务代次（调度时的 autosave_gen 值）。
    /// 改延时等场景会让出槽位、把代次推进后立即重排新任务；旧任务迟到完成时
    /// 凭回报里的任务代次对不上，不得清掉新任务的槽位。旧测试手工置 inflight
    /// 而不填此字段时按 None 兼容为无主任务。
    pub(crate) autosave_inflight_gen: Option<u64>,
    /// P146：自动保存代次（与在途任务共享的原子计数器）。调度时任务
    /// 带走当前值；编辑（[`Self::note_mutation`]）、撤销回基线、改路径、
    /// 关页都会推进代次——睡满防抖窗的任务醒来发现代次不符即放弃写盘
    /// （曾只认磁盘戳：撤销回基线/「放弃更改并关闭」后已作废的快照
    /// 照样落盘，磁盘内容与 UI 置脏态双向失真）。
    pub(crate) autosave_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// 未命名页的递增序号（P25）：显示为「未命名N」，
    /// 取未被打开页占用的最小值（P168 起最小空闲复用，关页腾出的号码
    /// 立即可用——杜绝两个打开页同名即无保存歧义）；
    /// 另存为成功或加载真实文件后清除。
    pub(crate) untitled_num: Option<u64>,
    /// P130：文件监视（tail 跟随日志场景）——仅会话内有效，不入快照。
    pub(crate) monitor: bool,
    /// P31 心跳账目：本页最后一次被心跳快照收录时的 (内容版本, base 页文件名)。
    /// None = 从未参与。版本与文件名成对维护，保证「版本没变 → 旧文件
    /// 仍有效 → 沿用不重写」的复用判定不会错位；账目随页走（增删页/
    /// 调序后仍与正确的内容文件配对）。
    pub(crate) heartbeat_snap: Option<(u64, String)>,
    /// 大文件增量快照（卡 3）：上次**已提交**状态的影子文档——base 加
    /// `snapshot_journal` 全部重放后的内容；心跳用它与派发时刻的当前文档
    /// 做单 hunk diff。通常与 `heartbeat_snap` 同生同灭，唯一例外是心跳
    /// 失败时账目作废而影子保留到下一次成功（见 `heartbeat_apply`）。
    /// rope 结构共享克隆，O(1)。
    pub(crate) snapshot_shadow: Option<editpad_core::Document>,
    /// 与 `heartbeat_snap` 配套的已提交增量段名（顺序即重放顺序，来自
    /// 上次成功清单）。整页写入（新 base/退出）后为空。
    pub(crate) snapshot_journal: Vec<String>,
    /// 文档世代号：整篇文档被换掉（打开/重载/编码重开）时 +1。
    /// 在途心跳回报凭它丢弃属于旧文档的影子与新账目。
    pub(crate) doc_epoch: u64,
    /// 固定标记（P28）：固定页豁免单页与批量关闭（菜单项灰掉），
    /// 标签条以 📌 标识。v1 取舍：不自动前置排序（保持用户手动排列的
    /// 稳定顺序）；不入会话快照清单（会话内临时状态）。
    pub(crate) pinned: bool,
    /// P134（路线图 C7）：本页自动换行覆盖——None = 跟随全局设置；
    /// Some = 查看菜单「本页自动换行」三态循环写入。随会话快照保存。
    pub(crate) wrap_override: Option<bool>,
    /// P134（路线图 C7）：本页字号覆盖（Ctrl+滚轮写入）——None = 跟随
    /// 全局设置。随会话快照保存；查看菜单「本页字号重置」清除。
    pub(crate) font_size_override: Option<f32>,
    /// P50 外部修改检测戳：载入/保存成功时刻的 (mtime, size)。
    /// None = 从未记录（未命名页/会话恢复占位页未落地的），不参与判定。
    pub(crate) file_stamp: Option<(std::time::SystemTime, u64)>,
    /// P67/M1-E2：本页显式选择的保存编码偏好。None = 沿用源编码事实
    /// （未命名/无来源时才是默认 UTF-8）；用户在编码菜单选择后记住，
    /// 重新加载或另存为成功时重置。
    pub(crate) save_encoding: Option<editpad_core::SaveEncoding>,
    /// 本地文件历史的临时只读副本。`Some` 即标记：不进入会话快照、不参与
    /// 自动保存与脏页统计；另存为成功后清除标记并转为普通页。
    pub(crate) history_preview: Option<HistoryPreviewInfo>,
    /// 恢复时因内存预算装不下的未保存页：正文仍在快照文件里，本页只占一个
    /// 标签位。`Some` ⇒ 尚未载入，禁止编辑、保存、自动保存与替换。
    pub(crate) deferred: Option<DeferredPage>,
    /// 载入后、新快照写成功之前的过渡保护引用：继续把旧快照挂进清单，
    /// 等下一次整页写成功再释放（仅在该页仍置脏且无已提交账目时生效）。
    pub(crate) pinned_snapshot: Option<editpad_core::snapshot::SessionTab>,
}

/// 只读历史副本的来源展示信息（原文件名 + 版本捕获时间）。
#[derive(Debug, Clone)]
pub(crate) struct HistoryPreviewInfo {
    pub(crate) source_name: String,
    pub(crate) captured_unix_ms: u64,
}

/// 会话恢复时因内存预算无法载入的未保存页。它唯一的正文副本是磁盘上的
/// 快照（base 或 base + 增量段），本结构只保存那份页在清单里的原始元数据、
/// 载入估算大小与快照目录；载入成功或用户确认丢弃前，这些引用一直挂进清单。
#[derive(Debug, Clone)]
pub(crate) struct DeferredPage {
    /// 清单里的原始页元数据（file/journal 指向唯一的快照副本）。
    pub(crate) meta: editpad_core::snapshot::SessionTab,
    /// 载入估算字节数：base 快照文件大小（与恢复规划同一口径）。
    pub(crate) estimate_bytes: u64,
    /// 该页快照所在的目录。
    pub(crate) dir: PathBuf,
}

/// M1/E2：有效保存编码的**唯一解析**（手动 / 另存为 / 全部保存 / 自动保存 /
/// 会话恢复共用）：
/// 1. 用户显式选过目标 ⇒ 用它（UTF-16 目标写盘带 BOM）；
/// 2. 否则有源编码事实 ⇒ 原样沿用（含字节序与 BOM 事实）；
/// 3. 否则从展示标签反查（兼容旧会话/测试夹具），最后兜底 UTF-8。
pub(crate) fn effective_encoding(
    save_encoding: Option<editpad_core::SaveEncoding>,
    source_encoding: Option<editpad_core::TextEncoding>,
    encoding_label: &str,
) -> editpad_core::TextEncoding {
    if let Some(preference) = save_encoding {
        return preference.text_encoding();
    }
    if let Some(source) = source_encoding {
        return source;
    }
    editpad_core::TextEncoding::from_label(encoding_label)
        .unwrap_or(editpad_core::TextEncoding::UTF8)
}

impl Tab {
    pub(crate) fn empty() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            editor: EditorHandle::default(),
            path: None,
            dirty: false,
            encoding_label: String::new(),
            source_encoding: None,
            pending_save_encoding: None,
            version: 0,
            last_content_change: None,
            large_unsnapshotted_since: None,
            autosave_inflight: false,
            autosave_inflight_gen: None,
            autosave_gen: std::default::Default::default(),
            untitled_num: None,
            monitor: false,
            heartbeat_snap: None,
            snapshot_shadow: None,
            snapshot_journal: Vec::new(),
            doc_epoch: 0,
            pinned: false,
            // P134：每页显示覆盖默认跟随全局（None）
            wrap_override: None,
            font_size_override: None,
            file_stamp: None,
            save_encoding: None,
            history_preview: None,
            deferred: None,
            pinned_snapshot: None,
        }
    }

    /// 是否为尚未载入的待载入页。
    pub(crate) fn is_deferred(&self) -> bool {
        self.deferred.is_some()
    }

    /// P155：按界面语言取基础显示名——真实文件名与语言无关，只有
    /// 「未命名」这一占位名需要翻译（中文 `未命名1` / 英文 `Untitled1`）。
    pub(crate) fn base_name_in(&self, lang: editpad_core::Lang) -> String {
        if let Some(preview) = &self.history_preview {
            return format!(
                "{}{} · {}",
                editpad_core::Key::HistoryPreviewTabPrefix.text(lang),
                preview.source_name,
                crate::file_history::format_history_time(preview.captured_unix_ms)
            );
        }
        if let Some(name) = self
            .path
            .as_deref()
            .and_then(Path::file_name)
            .and_then(std::ffi::OsStr::to_str)
        {
            return name.to_owned();
        }
        let prefix = editpad_core::untitled_prefix(lang);
        match self.untitled_num {
            Some(n) => format!("{prefix}{n}"),
            None => prefix.to_owned(),
        }
    }

    /// P155：按界面语言取标签条显示名（置脏前缀是符号，与语言无关）。
    pub(crate) fn display_name_in(&self, lang: editpad_core::Lang) -> String {
        let base = self.base_name_in(lang);
        if self.dirty {
            format!("● {base}")
        } else {
            base
        }
    }

    /// 本页当前生效的保存编码（见 [`effective_encoding`]）。
    pub(crate) fn effective_encoding(&self) -> editpad_core::TextEncoding {
        effective_encoding(
            self.save_encoding,
            self.source_encoding,
            &self.encoding_label,
        )
    }

    /// 消费在途手动保存记录的实际编码；合成回报（测试直接喂 Saved）没有
    /// 在途记录时，按本页当前有效编码收口。
    pub(crate) fn take_pending_save_encoding(&mut self) -> editpad_core::TextEncoding {
        self.pending_save_encoding
            .take()
            .unwrap_or_else(|| self.effective_encoding())
    }

    /// 记一次真实改动（版本推进）。
    pub(crate) fn note_mutation(&mut self) {
        self.version += 1;
        self.last_content_change = Some(std::time::Instant::now());
        if self.large_unsnapshotted_since.is_none() {
            self.large_unsnapshotted_since = Some(std::time::Instant::now());
        }
        // P146：任何真实改动都使在途自动保存快照过期（含撤销回基线：
        // 调度时刻快照可能含已撤销内容，照写会让磁盘与 UI 双向失真）
        self.invalidate_autosave();
    }

    /// P146：推进自动保存代次，使在途写盘任务醒来后放弃（改路径、
    /// 关页、手动保存接管写盘等无内容版本变化的场景也走这里）。
    pub(crate) fn invalidate_autosave(&mut self) {
        use std::sync::atomic::Ordering;
        self.autosave_gen.fetch_add(1, Ordering::Relaxed);
    }

    /// 只清本页的快照账目与影子（不推进文档世代号）。用于：心跳成功时
    /// 发现某页已不再被清单引用（转干净/超限节流等），以及整篇换文档时
    /// 由 [`Self::reset_snapshot_for_replaced_document`] 调用。（心跳失败的
    /// 那条分支只清账目、把影子留到下一次成功——见 `heartbeat_apply`。）
    pub(crate) fn clear_snapshot_account(&mut self) {
        self.heartbeat_snap = None;
        self.snapshot_shadow = None;
        self.snapshot_journal.clear();
    }

    /// 文档被整篇替换（打开/重载/编码重开）：旧影子与增量账目对不上这一页了，
    /// 连同世代号一起作废。旧 base/段成为未被引用的资产，由下一次成功提交的
    /// GC 回收；在途心跳凭 `doc_epoch` 对不上而丢弃属于旧文档的回报。
    pub(crate) fn reset_snapshot_for_replaced_document(&mut self) {
        self.doc_epoch = self.doc_epoch.wrapping_add(1);
        self.clear_snapshot_account();
        // 整篇换文档后旧快照不再描述这份内容，过渡引用一并作废。
        self.pinned_snapshot = None;
    }
}
