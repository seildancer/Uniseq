use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct EditorFile {
    pub(crate) root: String,
    pub(crate) page_id: String,
}

#[derive(Default)]
pub(crate) struct SyncEditors {
    editors: BTreeMap<EditorFile, BTreeSet<String>>,
}

impl SyncEditors {
    pub(crate) fn register(&mut self, file: EditorFile, editor_id: String) {
        self.editors.entry(file).or_default().insert(editor_id);
    }

    pub(crate) fn unregister(&mut self, file: &EditorFile, editor_id: &str) {
        if let Some(editors) = self.editors.get_mut(file) {
            editors.remove(editor_id);
            if editors.is_empty() {
                self.editors.remove(file);
            }
        }
    }

    pub(crate) fn contains(&self, file: &EditorFile) -> bool {
        self.editors.contains_key(file)
    }
}
