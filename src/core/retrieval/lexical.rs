//! Ephemeral per-workspace index. Row ids are private to this connection.
//! Only live, in-scope outlines can turn a match into evidence.
use super::{FileFingerprint, Note, PageId, WorkspaceCache, allowed};
use rusqlite::{Connection, Result, params};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

#[derive(Debug, Default)]
pub(crate) struct Lexical(Mutex<Option<Index>>);

#[derive(Debug)]
struct Index {
    db: Connection,
    pages: BTreeMap<PageId, (FileFingerprint, BTreeMap<usize, i64>)>,
}

impl Index {
    fn new() -> Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(
            "PRAGMA temp_store=MEMORY;
          CREATE VIRTUAL TABLE docs USING fts5(body, path, content='', contentless_delete=1);",
        )?;
        Ok(Self {
            db,
            pages: BTreeMap::new(),
        })
    }

    // On any error the caller discards both the transaction and the row map.
    fn sync(&mut self, cache: &WorkspaceCache) -> Result<()> {
        let tx = self.db.transaction()?;
        let mut delete = tx.prepare_cached("DELETE FROM docs WHERE rowid=?")?;
        let mut insert = tx.prepare_cached("INSERT INTO docs(body,path) VALUES(?,?)")?;
        let stale: Vec<_> = self
            .pages
            .iter()
            .filter(|(id, (rev, _))| cache.page(id).is_none_or(|p| p.fingerprint != *rev))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            for row in self.pages.remove(&id).unwrap().1.values() {
                delete.execute([row])?;
            }
        }
        for p in cache.pages().values() {
            if !allowed(&p.page_id) || self.pages.contains_key(&p.page_id) {
                continue;
            }
            let path = p.page_id.page_hierarchy_display().unwrap_or_default();
            let mut rows = BTreeMap::new();
            for block in &p.blocks {
                let span = block.block_span;
                if let Ok(body) = span.slice(&p.text) {
                    rows.insert(span.start(), insert.insert(params![body, path])?);
                }
            }
            self.pages.insert(p.page_id.clone(), (p.fingerprint, rows));
        }
        drop(insert);
        drop(delete);
        tx.commit()
    }

    fn search(&self, terms: &[String]) -> Result<HashMap<i64, f64>> {
        let mut hits = HashMap::new();
        if terms.is_empty() {
            return Ok(hits);
        }
        // Quote FTS syntax independently of SQL binding. Korean particles
        // attach to nouns, whereas ASCII terms must match whole tokens.
        let query = terms
            .iter()
            .map(|s| {
                format!(
                    "\"{}\"{}",
                    s.replace('"', "\"\""),
                    if s.is_ascii() { "" } else { "*" }
                )
            })
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut stmt = self
            .db
            .prepare_cached("SELECT rowid,bm25(docs,3.0,2.0) FROM docs WHERE docs MATCH ?")?;
        let mut rows = stmt.query([query])?;
        while let Some(row) = rows.next()? {
            hits.insert(row.get(0)?, row.get(1)?);
        }
        Ok(hits)
    }
}

impl Lexical {
    pub(super) fn scores(
        &self,
        cache: &WorkspaceCache,
        notes: &[Note],
        terms: &[String],
        literal: usize,
    ) -> Result<Vec<(f64, f64)>> {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut index = match guard.take() {
            Some(index) => index,
            None => Index::new()?,
        };
        index.sync(cache)?;
        let direct = index.search(&terms[..literal])?;
        let expanded = index.search(&terms[literal..])?;
        let scores = notes
            .iter()
            .map(|n| {
                let row = index
                    .pages
                    .get(n.page)
                    .and_then(|(_, rows)| rows.get(&n.span.start()))
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                Ok((
                    direct.get(row).copied().unwrap_or_default(),
                    expanded.get(row).copied().unwrap_or_default(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        *guard = Some(index);
        Ok(scores)
    }
}

/// Rank session statements without keeping a second durable copy. Input is
/// newest first, so equal relevance preserves the caller's chronological order.
pub fn rank_statements(question: &str, statements: &[&str]) -> rusqlite::Result<Vec<usize>> {
    let terms = super::query::terms(&question.to_lowercase());
    if statements.is_empty() || terms.is_empty() {
        return Ok(vec![]);
    }
    let mut index = Index::new()?;
    let tx = index.db.transaction()?;
    {
        let mut insert = tx.prepare("INSERT INTO docs(rowid,body,path) VALUES(?,?,'')")?;
        for (i, text) in statements.iter().enumerate() {
            insert.execute(params![i + 1, text])?;
        }
    }
    tx.commit()?;
    let mut hits: Vec<_> = index.search(&terms)?.into_iter().collect();
    hits.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    Ok(hits.into_iter().map(|(row, _)| row as usize - 1).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::retrieval::{collect, tests::file};

    #[test]
    fn live_index_excludes_diary_and_discards_obsolete_rows() {
        let index = Lexical::default();
        let mut cache = WorkspaceCache::from_pages([
            file("pages/A.md", "- 검색에서는 old\n- old"),
            file("Diary/2026_01_01.md", "- old"),
        ]);
        let count = |cache: &WorkspaceCache, term: &str| {
            index
                .scores(cache, &collect(cache, None, None), &[term.into()], 1)
                .unwrap();
            index
                .0
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .search(&[term.into()])
                .unwrap()
                .len()
        };
        assert_eq!(count(&cache, "검색"), 1);
        assert_eq!(count(&cache, "old"), 2);
        assert_eq!(count(&cache, "old\" OR \"other"), 0);
        let page = file("pages/A.md", "- new");
        let id = page.page_id.clone();
        cache.upsert_page(page);
        assert_eq!(count(&cache, "old"), 0);
        assert_eq!(count(&cache, "new"), 1);
        cache.remove_page(&id);
        assert_eq!(count(&cache, "new"), 0);
    }

    #[test]
    fn bm25_ranks_repeated_terms_and_recovers_after_connection_failure() {
        let index = Lexical::default();
        let cache = WorkspaceCache::from_pages([file(
            "pages/A.md",
            "- orbit blue green\n- orbit orbit orbit",
        )]);
        let run = || {
            super::super::indexed(
                &cache,
                super::super::NoteQuery::new("orbit", "2026-12-12".parse().unwrap()),
                &index,
            )
        };
        assert!(run().notes[0].text.contains("orbit orbit"));
        index
            .0
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .db
            .execute_batch("DROP TABLE docs")
            .unwrap();
        assert!(!run().notes.is_empty());
        assert!(index.0.lock().unwrap().is_none());
        assert!(run().notes[0].text.contains("orbit orbit"));
    }
}
