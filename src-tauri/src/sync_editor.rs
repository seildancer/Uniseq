use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc;

use serde::Serialize;

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd, Serialize)]
pub(crate) struct EditorFile {
    pub(crate) root: String,
    pub(crate) page_id: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct FileLock {
    pub(crate) id: u64,
    #[serde(flatten)]
    file: EditorFile,
    pub(crate) changed: bool,
}

struct ActiveFile {
    lock: FileLock,
    pending: Option<mpsc::Sender<bool>>,
    notify_frontend: bool,
}

#[derive(Default)]
pub(crate) struct SyncEditors {
    editors: BTreeMap<EditorFile, BTreeSet<String>>,
    active: Option<ActiveFile>,
    next_id: u64,
}

impl SyncEditors {
    pub(crate) fn register(&mut self, file: EditorFile, editor_id: String) -> Option<FileLock> {
        let lock = self
            .active
            .as_mut()
            .filter(|active| active.lock.file == file)
            .map(|active| {
                active.notify_frontend = true;
                active.lock.clone()
            });
        self.editors.entry(file).or_default().insert(editor_id);
        lock
    }

    pub(crate) fn unregister(&mut self, file: &EditorFile, editor_id: &str) {
        if let Some(editors) = self.editors.get_mut(file) {
            editors.remove(editor_id);
            if editors.is_empty() {
                self.editors.remove(file);
            }
        }
    }

    pub(crate) fn lock(&mut self, file: EditorFile) -> (FileLock, Option<mpsc::Receiver<bool>>) {
        debug_assert!(self.active.is_none());
        self.next_id += 1;
        let lock = FileLock {
            id: self.next_id,
            file: file.clone(),
            changed: false,
        };
        let notify_frontend = self.editors.contains_key(&file);
        let (pending, receiver) = if notify_frontend {
            let (sender, receiver) = mpsc::channel();
            (Some(sender), Some(receiver))
        } else {
            (None, None)
        };
        self.active = Some(ActiveFile {
            lock: lock.clone(),
            pending,
            notify_frontend,
        });
        (lock, receiver)
    }

    pub(crate) fn acknowledge(&mut self, id: u64, ready: bool) {
        if let Some(sender) = self
            .active
            .as_ref()
            .filter(|active| active.lock.id == id)
            .and_then(|active| active.pending.as_ref())
        {
            let _ = sender.send(ready);
        }
    }

    pub(crate) fn start_sync(&mut self, id: u64) {
        if let Some(active) = self.active.as_mut().filter(|active| active.lock.id == id) {
            active.pending = None;
        }
    }

    pub(crate) fn blocks_writes(&self, file: &EditorFile) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.lock.file == *file && active.pending.is_none())
    }

    pub(crate) fn unlock(&mut self, id: u64) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.lock.id == id)
            && self
                .active
                .take()
                .is_some_and(|active| active.notify_frontend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(page_id: &str) -> EditorFile {
        EditorFile {
            root: "workspace".into(),
            page_id: page_id.into(),
        }
    }

    #[test]
    fn closed_files_skip_the_acknowledgement_and_new_editors_inherit_the_lock() {
        let mut editors = SyncEditors::default();
        let page = file("pages:A");
        let (lock, wait) = editors.lock(page.clone());
        assert!(wait.is_none());
        assert!(editors.blocks_writes(&page));
        assert!(!editors.blocks_writes(&file("pages:B")));

        let current = editors
            .register(page.clone(), "late editor".into())
            .unwrap();
        assert_eq!(current.id, lock.id);
        assert!(editors.unlock(lock.id));
        assert!(!editors.blocks_writes(&page));
    }

    #[test]
    fn open_files_allow_pending_saves_until_the_matching_acknowledgement() {
        let mut editors = SyncEditors::default();
        let page = file("pages:A");
        assert!(editors.register(page.clone(), "first".into()).is_none());
        assert!(editors.register(page.clone(), "second".into()).is_none());
        editors.unregister(&page, "first");
        let (lock, wait) = editors.lock(page.clone());
        let wait = wait.unwrap();
        assert!(!editors.blocks_writes(&page));
        editors.acknowledge(lock.id + 1, true);
        assert!(wait.try_recv().is_err());
        editors.acknowledge(lock.id, true);
        assert_eq!(wait.try_recv(), Ok(true));
        editors.start_sync(lock.id);
        assert!(editors.blocks_writes(&page));
        assert!(editors.unlock(lock.id));
        assert!(!editors.blocks_writes(&page));
    }
}
