//! Source numbers are local to one response, even when the scope stays the same.
//! Never search other files or persist a second copy of the note text.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Source {
    page_id: String,
    fingerprint: FileFingerprintDto,
}

/// Retain only referenced passage fingerprints. The Markdown renderer handles
/// display exclusions such as code and links.
pub(super) fn cited(answer: &str, sources: &[Source]) -> BTreeMap<usize, Source> {
    let mut citations = BTreeMap::new();
    for (offset, _) in answer.match_indices('[') {
        if answer[..offset].ends_with('[') {
            continue;
        }
        let rest = &answer[offset + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let tail = &rest[digits..];
        if digits == 0 || rest.starts_with('0') || !tail.starts_with(']') || tail.starts_with("]]")
        {
            continue;
        }
        if let Ok(number) = rest[..digits].parse::<usize>()
            && let Some(source) = sources.get(number - 1)
        {
            citations.entry(number).or_insert_with(|| source.clone());
        }
    }
    citations
}

pub(super) fn push_note(
    context: &mut String,
    sources: &mut Vec<Source>,
    page: &PageId,
    heading: &str,
    text: &str,
    remaining: &mut usize,
    allow_truncation: bool,
) -> bool {
    // Keep child bullets with their parent. Preserve the original Markdown
    // between records, including blank lines, indentation and fenced code.
    let text = text.trim_end();
    let mut fragment = format!("{heading}\n\n");
    let mut entries = Vec::new();
    let mut cursor = 0;
    for span in editor_block_spans(text).unwrap_or_default() {
        if span.start() < cursor {
            continue;
        }
        let Ok(block) = span.slice(text) else {
            continue;
        };
        fragment.push_str(&text[cursor..span.start()]);
        if !block.trim().is_empty() {
            let number = sources.len() + entries.len() + 1;
            fragment.push_str(&format!("[{number}] "));
            entries.push((fragment.len(), FileFingerprint::from_text(block.trim())));
        }
        fragment.push_str(block);
        cursor = span.end();
    }
    fragment.push_str(&text[cursor..]);
    fragment.push('\n');
    let start = context.len();
    let complete =
        push_fragment_with_optional_truncation(context, &fragment, remaining, allow_truncation);
    // Truncated pages can supply a prefix. Dropped dates/backlinks must
    // never create a clickable number or shift the subsequent numbering.
    let written = context.len() - start;
    for (offset, fingerprint) in entries {
        if offset >= written {
            break;
        }
        sources.push(Source {
            page_id: page_id_to_string(page),
            fingerprint: fingerprint.into(),
        });
    }
    complete
}

impl Source {
    fn resolve(&self, workspace: &WorkspaceSession) -> Option<String> {
        let id = parse_page_id_input(&self.page_id).ok()?;
        let content = workspace.page_content(&id).ok()?;
        let spans = editor_block_spans(&content.text).ok()?;
        let mut matches = spans
            .iter()
            .filter_map(|span| span.slice(&content.text).ok())
            .map(str::trim)
            .filter(|text| {
                FileFingerprintDto::from(FileFingerprint::from_text(text)) == self.fingerprint
            });
        let found = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        Some(found.to_owned())
    }
}

#[tauri::command(async)]
pub(super) fn resolve_ai_source(
    state: State<'_, AppState>,
    root: String,
    source: Source,
) -> CommandResult<Option<String>> {
    let controller = state.controller.lock().unwrap();
    let workspace = controller.session()?;
    if root != workspace_path_to_string(&workspace.workspace_root()) {
        return Err(ErrorDto::no_workspace_open());
    }
    Ok(source.resolve(workspace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_sources_survive_reordering_but_refuse_edits_and_ambiguous_matches() {
        let root = unique_temp_dir("chat-sources");
        let path = "pages/Design.md";
        let record = "- 첫 항목 🪴\r\n  - nested";
        write_workspace_file(&root, path, &format!("{record}\r\n- Next"));
        let scope = AiChatContextSpecDto::Page {
            page_id: "pages:Design".into(),
        };
        let source = {
            let workspace = WorkspaceSession::open(&root).unwrap();
            let prepared = build_ai_chat_session(&workspace, &scope, 1000).unwrap();
            assert_eq!(prepared.sources.len(), 2);
            assert!(prepared.system_prompt.contains(&format!("[1] {record}")));
            assert!(prepared.system_prompt.contains("[2] - Next"));
            let source = prepared.sources[0].clone();
            assert_eq!(source.resolve(&workspace).as_deref(), Some(record));
            source
        };
        for (text, expected) in [
            (format!("- New\r\n{record}"), Some(record)),
            (format!("{record}\r\n{record}"), None),
            ("- Changed".into(), None),
        ] {
            write_workspace_file(&root, path, &text);
            assert_eq!(
                source
                    .resolve(&WorkspaceSession::open(&root).unwrap())
                    .as_deref(),
                expected
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}
