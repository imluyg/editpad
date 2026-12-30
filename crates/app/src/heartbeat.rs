use super::*;

/// 心跳计划的一页：派发时刻的清单下标、页 id、内容版本与文档世代号。
///
/// 清单按派发时刻的页序写出，故 `man_idx` 只用于取新清单里的对应项；
/// 落地时必须靠 `tab_id` 定位页（在途关页会令下标左移），并核对
/// `doc_epoch`（在途重载/编码重开换了文档则丢弃这份旧文档的回报）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HeartbeatPlanEntry {
    pub(crate) man_idx: usize,
    pub(crate) tab_id: u64,
    pub(crate) version: u64,
    pub(crate) epoch: u64,
}

/// 一次心跳提交的输入：注入目录、全部页的逐页意图、派发时刻捕获的逐页计划。
pub(crate) struct HeartbeatPayload {
    pub(crate) dir: PathBuf,
    pub(crate) pages: Vec<editpad_core::snapshot::HeartbeatPage>,
    pub(crate) active: usize,
    pub(crate) next_untitled: u64,
    /// 崩溃恢复提示还挂着时，那份旧清单引用的页文件名——新清单不引用它们，
    /// 传下去让 GC 与配额两把刀都绕开（不传就等于把待恢复的内容删了）。
    /// 提示已收起 / 从未弹出时为空。
    pub(crate) keeping: Vec<String>,
    /// P377（池 ⑩）：**派发时刻**的界面语言。快照失败的说明在写盘线程成形后
    /// 只以字符串回传，语言只能在这里带上（与 `LoadJob.lang`／`AutosaveTask.lang` 同款）。
    pub(crate) lang: editpad_core::Lang,
    /// 需要重写/追加内容的页（派发时刻下标、页 id、版本、文档世代）——
    /// 回报据此回填账目。定位页必须用 id：在途关页会让下标整体左移，而版本
    /// 是每页独立计数器，两页各敲一个字即相同，双键都不足以防伪。
    pub(crate) plan: Vec<HeartbeatPlanEntry>,
    /// P146：派发时刻的清单过期代次——回报时比对，防「在途期间关页
    /// 后成功回报把 stale 误清」（清单里还留着已关页，却永不重写）。
    pub(crate) rev: u64,
}

/// 一次心跳提交的回报：派发时刻的计划 + 写盘结果（成功时含新清单，
/// 用于取各页实际文件名）与派发时刻文档（成功后成为该页的新影子）。
/// Clone 仅为测试同步驱动入口服务。
#[derive(Debug, Clone)]
pub(crate) struct HeartbeatOutcome {
    pub(crate) plan: Vec<HeartbeatPlanEntry>,
    pub(crate) rev: u64,
    /// 入选页在**派发时刻**的文档（按清单下标索引）。成功落账时作为新的
    /// 已提交影子；在途编辑不会被它吞掉——下一拍 diff 旧影子到新 live。
    pub(crate) committed: Vec<(usize, editpad_core::Document)>,
    pub(crate) result: Result<editpad_core::snapshot::SessionManifest, String>,
}
