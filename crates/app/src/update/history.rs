//! 文件历史：恢复指定版本、清空历史及其确认/后台任务。
//!
//! 恢复只在内存里整体替换当前页，保留撤销链，绝不直接写盘。读盘与解码在
//! 后台线程完成；落地前用「页 id + 内容版本」再核对一次，期间切页或编辑
//! 都会让结果作废，不把旧内容盖到已变化的页面上。

use super::*;

use editpad_core::file_history::{FileHistoryStore, HistoryVersion};
use editpad_core::Key as K;

impl Editpad {
    pub(super) fn update_history(&mut self, msg: Message) -> Task<Message> {
        match msg {
            Message::FileRestorePrevious => self.begin_history_restore(None),
            Message::HistoryRestoreRequested(version_id) => {
                self.begin_history_restore(Some(version_id))
            }
            Message::HistoryPreviewRequested(version_id) => self.begin_history_preview(version_id),
            Message::HistoryPreviewFinished {
                version_id,
                outcome,
            } => self.finish_history_preview(&version_id, outcome),
            Message::HistoryRestoreFinished {
                tab_id,
                expected_version,
                version_id,
                outcome,
            } => self.finish_history_restore(tab_id, expected_version, &version_id, outcome),
            Message::FileHistoryClearRequested(scope) => self.begin_history_clear(scope),
            Message::FileHistoryClearFinished { scope, outcome } => {
                self.finish_history_clear(scope, outcome)
            }
            _ => Task::none(),
        }
    }

    fn history_active_target(&mut self) -> Option<(u64, u64, PathBuf)> {
        let tab = self.tab();
        let Some(path) = tab.path.clone() else {
            self.set_status_error(self.t(K::HistoryRestoreNoPath).to_owned());
            return None;
        };
        if tab.editor.borrow().read_only {
            self.set_status_error(self.t(K::HistoryRestoreReadOnly).to_owned());
            return None;
        }
        Some((tab.id, tab.version, path))
    }

    fn begin_history_restore(&mut self, requested: Option<String>) -> Task<Message> {
        if self.busy {
            self.set_status_error(self.t(K::HistoryBusy).to_owned());
            return Task::none();
        }
        let Some(store) = self.file_history_store() else {
            self.set_status_error(self.t(K::HistoryUnavailable).to_owned());
            return Task::none();
        };
        let Some((tab_id, expected_version, path)) = self.history_active_target() else {
            return Task::none();
        };
        let meta: Option<HistoryVersion> = match &requested {
            Some(id) => self
                .history_versions
                .iter()
                .find(|v| &v.version_id == id)
                .cloned()
                .or_else(|| store.list(&path).into_iter().find(|v| &v.version_id == id)),
            None => store.list(&path).into_iter().next(),
        };
        let Some(meta) = meta else {
            self.set_status_error(self.t(K::HistoryNoVersions).to_owned());
            return Task::none();
        };
        let version_id = meta.version_id.clone();
        let title = self.t(K::HistoryConfirmTitle).to_owned();
        let desc = format!(
            "{}{}{}\n\n{}",
            self.t(K::HistoryConfirmTimePrefix),
            crate::file_history::format_history_time(meta.captured_unix_ms),
            self.t(K::HistoryConfirmTimeSuffix),
            self.t(K::HistoryConfirmUndo),
        );
        let lang = self.lang();
        self.enter_busy();
        self.history_versions.clear();
        Task::perform(
            async move {
                let confirmed = rfd::AsyncMessageDialog::new()
                    .set_title(title)
                    .set_description(desc)
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show()
                    .await
                    == rfd::MessageDialogResult::Yes;
                if !confirmed {
                    return Message::HistoryRestoreFinished {
                        tab_id,
                        expected_version,
                        version_id,
                        outcome: crate::state::HistoryRestoreOutcome::Cancelled,
                    };
                }
                let vid = version_id.clone();
                let outcome =
                    match await_on_thread(move || read_history_document(&store, &path, &vid, lang))
                        .await
                    {
                        Ok(Ok(read)) => crate::state::HistoryRestoreOutcome::Ready(read.doc),
                        Ok(Err(err)) => crate::state::HistoryRestoreOutcome::Failed(err),
                        Err(err) => crate::state::HistoryRestoreOutcome::Failed(format!(
                            "{}{}",
                            lang_text(lang, K::HistoryRestoreFailedPrefix),
                            err
                        )),
                    };
                Message::HistoryRestoreFinished {
                    tab_id,
                    expected_version,
                    version_id,
                    outcome,
                }
            },
            |message| message,
        )
    }

    fn finish_history_restore(
        &mut self,
        tab_id: u64,
        expected_version: u64,
        version_id: &str,
        outcome: crate::state::HistoryRestoreOutcome,
    ) -> Task<Message> {
        self.busy = false;
        match outcome {
            crate::state::HistoryRestoreOutcome::Cancelled => {
                self.set_status(self.t(K::HistoryRestoreCancelled).to_owned());
                self.focus_editor();
                Task::none()
            }
            crate::state::HistoryRestoreOutcome::Failed(err) => {
                self.set_status_error(err);
                self.focus_editor();
                Task::none()
            }
            crate::state::HistoryRestoreOutcome::Ready(doc) => {
                let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
                    self.set_status_error(self.t(K::HistoryRestoreStale).to_owned());
                    self.focus_editor();
                    return Task::none();
                };
                if idx != self.active_tab
                    || self.tabs[idx].version != expected_version
                    || self.tabs[idx].path.is_none()
                    || self.tabs[idx].editor.borrow().read_only
                {
                    self.set_status_error(self.t(K::HistoryRestoreStale).to_owned());
                    self.focus_editor();
                    return Task::none();
                }
                let editor = self.tabs[idx].editor.clone();
                let changed = editor.borrow_mut().restore_whole_document(doc);
                if !changed {
                    self.set_status(self.t(K::HistoryRestoreSame).to_owned());
                    self.focus_editor();
                    return Task::none();
                }
                {
                    let at_baseline = editor.borrow().is_at_saved_content();
                    let tab = &mut self.tabs[idx];
                    tab.dirty = !at_baseline;
                    tab.note_mutation();
                }
                self.set_status(self.t(K::HistoryRestoreSuccess).to_owned());
                self.focus_editor();
                let _ = version_id; // 版本已消费；保留在消息里便于诊断与测试。
                let find = self.schedule_find_scan();
                let autosave = self.maybe_schedule_autosave();
                Task::batch([find, autosave])
            }
        }
    }

    fn begin_history_preview(&mut self, version_id: String) -> Task<Message> {
        if self.busy {
            self.set_status_error(self.t(K::HistoryBusy).to_owned());
            return Task::none();
        }
        let Some(store) = self.file_history_store() else {
            self.set_status_error(self.t(K::HistoryUnavailable).to_owned());
            return Task::none();
        };
        let Some(path) = self.tab().path.clone() else {
            self.set_status_error(self.t(K::HistoryRestoreNoPath).to_owned());
            return Task::none();
        };
        let meta = self
            .history_versions
            .iter()
            .find(|v| v.version_id == version_id)
            .cloned()
            .or_else(|| {
                store
                    .list(&path)
                    .into_iter()
                    .find(|v| v.version_id == version_id)
            });
        let Some(meta) = meta else {
            self.set_status_error(self.t(K::HistoryNoVersions).to_owned());
            return Task::none();
        };
        let source_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let lang = self.lang();
        self.enter_busy();
        self.set_status(self.t(K::HistoryRestoreWorking).to_owned());
        Task::perform(
            async move {
                let vid = version_id.clone();
                let outcome =
                    match await_on_thread(move || read_history_document(&store, &path, &vid, lang))
                        .await
                    {
                        Ok(Ok(read)) => crate::state::HistoryPreviewOutcome::Ready(
                            crate::state::HistoryPreviewData {
                                source_name,
                                captured_unix_ms: meta.captured_unix_ms,
                                encoding_label: read.encoding_label,
                                source_encoding: read.source_encoding,
                                doc: read.doc,
                            },
                        ),
                        Ok(Err(err)) => crate::state::HistoryPreviewOutcome::Failed(err),
                        Err(err) => crate::state::HistoryPreviewOutcome::Failed(format!(
                            "{}{}",
                            lang_text(lang, K::HistoryRestoreFailedPrefix),
                            err
                        )),
                    };
                Message::HistoryPreviewFinished {
                    version_id,
                    outcome,
                }
            },
            |message| message,
        )
    }

    fn finish_history_preview(
        &mut self,
        version_id: &str,
        outcome: crate::state::HistoryPreviewOutcome,
    ) -> Task<Message> {
        self.busy = false;
        let _ = version_id; // 版本只用于诊断的对账；副本以已读到的内容为准。
        match outcome {
            crate::state::HistoryPreviewOutcome::Failed(err) => {
                self.set_status_error(err);
                self.focus_editor();
                Task::none()
            }
            crate::state::HistoryPreviewOutcome::Ready(data) => {
                // 走统一的新页入口（字号/换行/缩进/行号字体等全局显示口径一致），
                // 再装上只读历史副本的内容与来源标记。
                let mut tab = self.fresh_tab();
                {
                    let mut ed = tab.editor.borrow_mut();
                    ed.reset_document(data.doc);
                    ed.read_only = true;
                }
                tab.path = None;
                tab.dirty = false;
                tab.untitled_num = None;
                tab.save_encoding = None;
                tab.file_stamp = None;
                tab.encoding_label = data.encoding_label;
                tab.source_encoding = data.source_encoding;
                tab.history_preview = Some(crate::tab::HistoryPreviewInfo {
                    source_name: data.source_name,
                    captured_unix_ms: data.captured_unix_ms,
                });
                self.tabs.push(tab);
                let idx = self.tabs.len() - 1;
                self.set_active_tab(idx);
                self.set_status(self.t(K::HistoryPreviewOpened).to_owned());
                self.focus_editor();
                Task::none()
            }
        }
    }

    fn begin_history_clear(&mut self, scope: crate::state::HistoryClearScope) -> Task<Message> {
        if self.busy {
            self.set_status_error(self.t(K::HistoryBusy).to_owned());
            return Task::none();
        }
        let Some(store) = self.file_history_store() else {
            self.set_status_error(self.t(K::HistoryUnavailable).to_owned());
            return Task::none();
        };
        let path = if scope == crate::state::HistoryClearScope::ThisFile {
            let Some(path) = self.tab().path.clone() else {
                self.set_status_error(self.t(K::HistoryRestoreNoPath).to_owned());
                return Task::none();
            };
            Some(path)
        } else {
            None
        };
        let title = self.t(K::HistoryClearTitle).to_owned();
        let desc = match &path {
            Some(path) => format!(
                "{}\n\n{}",
                path.display(),
                self.t(K::HistoryClearThisPrompt)
            ),
            None => self.t(K::HistoryClearAllPrompt).to_owned(),
        };
        self.enter_busy();
        self.set_status(self.t(K::HistoryClearWorking).to_owned());
        Task::perform(
            async move {
                let confirmed = rfd::AsyncMessageDialog::new()
                    .set_title(title)
                    .set_description(desc)
                    .set_level(rfd::MessageLevel::Warning)
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show()
                    .await
                    == rfd::MessageDialogResult::Yes;
                if !confirmed {
                    return Message::FileHistoryClearFinished {
                        scope,
                        outcome: crate::state::HistoryClearOutcome::Cancelled,
                    };
                }
                let outcome = match await_on_thread(move || match scope {
                    crate::state::HistoryClearScope::ThisFile => {
                        store.clear_file(path.as_deref().unwrap_or_else(|| Path::new("")))
                    }
                    crate::state::HistoryClearScope::All => store.clear_all(),
                })
                .await
                {
                    Ok(Ok(count)) => crate::state::HistoryClearOutcome::Done(count),
                    Ok(Err(err)) => crate::state::HistoryClearOutcome::Failed(err.to_string()),
                    Err(err) => crate::state::HistoryClearOutcome::Failed(err.to_owned()),
                };
                Message::FileHistoryClearFinished { scope, outcome }
            },
            |message| message,
        )
    }

    fn finish_history_clear(
        &mut self,
        _scope: crate::state::HistoryClearScope,
        outcome: crate::state::HistoryClearOutcome,
    ) -> Task<Message> {
        self.busy = false;
        self.history_versions.clear();
        match outcome {
            crate::state::HistoryClearOutcome::Cancelled => {}
            crate::state::HistoryClearOutcome::Done(0) => {
                self.set_status(self.t(K::HistoryClearNothing).to_owned());
            }
            crate::state::HistoryClearOutcome::Done(count) => {
                self.set_status(format!(
                    "{}{}{}",
                    self.t(K::HistoryClearDonePrefix),
                    count,
                    self.t(K::HistoryClearDoneSuffix)
                ));
            }
            crate::state::HistoryClearOutcome::Failed(err) => {
                self.set_status_error(format!("{}{}", self.t(K::HistoryClearFailedPrefix), err));
            }
        }
        self.focus_editor();
        Task::none()
    }
}

/// 读出一个历史版本并转成编辑器文档。读盘、哈希校验或二进制判定失败时返回
/// 已按界面语言成形的错误串（后台线程不能安全地读设置/语言对象）。
fn read_history_document(
    store: &FileHistoryStore,
    path: &Path,
    version_id: &str,
    lang: editpad_core::Lang,
) -> Result<HistoryDocument, String> {
    let (_, bytes) = store
        .read_version(path, version_id)
        .map_err(|err| format!("{}{err}", lang_text(lang, K::HistoryRestoreFailedPrefix)))?;
    let loaded = editpad_core::decode(&bytes);
    if loaded.is_binary {
        return Err(lang_text(lang, K::HistoryRestoreNotText).to_owned());
    }
    Ok(HistoryDocument {
        doc: editpad_core::Document::from_str(&loaded.text),
        encoding_label: loaded.encoding.to_owned(),
        source_encoding: loaded.encoding_model,
    })
}

#[derive(Debug)]
struct HistoryDocument {
    doc: editpad_core::Document,
    encoding_label: String,
    source_encoding: Option<editpad_core::TextEncoding>,
}

fn lang_text(lang: editpad_core::Lang, key: K) -> &'static str {
    key.text(lang)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_a_history_version_rejects_tampering_and_non_text() {
        let dir = crate::test_scratch::dir("history-read");
        let store = FileHistoryStore::new(dir.join("history"));
        let target = dir.join("note.txt");
        std::fs::write(&target, "v1 中文\r\n").unwrap();
        let ok = store.capture_file(&target, 1).unwrap();
        let editpad_core::file_history::CaptureOutcome::Stored(meta) = ok else {
            panic!("capture must store");
        };
        let read =
            read_history_document(&store, &target, &meta.version_id, editpad_core::Lang::ZhCn)
                .unwrap();
        assert_eq!(read.doc.to_text(), "v1 中文\r\n");
        let bad = read_history_document(&store, &target, "../escape", editpad_core::Lang::En)
            .unwrap_err();
        assert!(
            bad.starts_with("Could not restore"),
            "英文错误前缀应本地化: {bad}"
        );

        // 篡改历史内容（即使是同长度替换）后读取必须拒绝。
        let key_dir = std::fs::read_dir(dir.join("history/v1"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::write(
            key_dir.join(&meta.version_id).join("content.bin"),
            b"tampered",
        )
        .unwrap();
        let tampered =
            read_history_document(&store, &target, &meta.version_id, editpad_core::Lang::ZhCn)
                .unwrap_err();
        assert!(tampered.starts_with("恢复历史版本失败"), "{tampered}");

        // 二进制版本可被捕获但不能作为文本恢复；预览在远端同样收到这条拒收。
        std::fs::write(&target, [0u8, 1, 2, 3, 0, 9]).unwrap();
        let editpad_core::file_history::CaptureOutcome::Stored(bin) =
            store.capture_file(&target, 2).unwrap()
        else {
            panic!("binary capture must store");
        };
        let bin_err =
            read_history_document(&store, &target, &bin.version_id, editpad_core::Lang::En)
                .unwrap_err();
        assert_eq!(
            bin_err,
            K::HistoryRestoreNotText.text(editpad_core::Lang::En)
        );
    }
}
