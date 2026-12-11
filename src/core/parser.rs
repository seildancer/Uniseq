use std::str::FromStr;

use super::{Block, BlockKind, CoreError, PageId, PageRefOccurrence, SourceSpan};

const TAB_WIDTH: usize = 4;
// Reference suppression intentionally only treats fenced sections as code
// blocks. Indentation-only Markdown code blocks remain part of normal block
// content and still participate in page-ref extraction.
#[derive(Clone, Copy)]
struct Fence {
    marker: u8,
    width: usize,
}

impl Fence {
    fn opening(line: &str) -> Option<Self> {
        let marker = *line.as_bytes().first()?;
        if !matches!(marker, b'`' | b'~') {
            return None;
        }
        let width = line.bytes().take_while(|byte| *byte == marker).count();
        (width >= 3 && (marker != b'`' || !line[width..].contains('`')))
            .then_some(Self { marker, width })
    }

    fn closes(self, line: &str) -> bool {
        let width = line.bytes().take_while(|byte| *byte == self.marker).count();
        width >= self.width && line[width..].trim_end_matches([' ', '\t']).is_empty()
    }
}

#[derive(Debug, Clone, Copy)]
struct LineInfo {
    start: usize,
    end: usize,
    indent_width: usize,
    is_outliner: bool,
    content_start: usize,
    is_blank: bool,
}

#[derive(Debug, Clone)]
struct OpenBlock {
    kind: BlockKind,
    indent_width: usize,
    content_column: usize,
    block_start: usize,
    content_start: usize,
    content_end: usize,
    children: Vec<Block>,
}

pub fn parse_blocks(text: &str) -> Result<Vec<Block>, CoreError> {
    let (mut blocks, _) = parse_block_layout(text)?;
    populate_outgoing_refs(&mut blocks, text)?;
    Ok(blocks)
}

pub fn editor_block_spans(text: &str) -> Result<Vec<SourceSpan>, CoreError> {
    let (blocks, draft) = parse_block_layout(text)?;
    let mut spans: Vec<_> = blocks
        .iter()
        .flat_map(Block::walk)
        .map(|block| block.block_span)
        .collect();
    if let Some(draft) = draft {
        spans.push(draft);
    } else if blocks
        .last()
        .is_some_and(|block| block.kind == BlockKind::Plaintext)
        && let Some(last) = spans.last_mut()
    {
        // A trailing empty paragraph remains in the current record until its
        // blank-line separator is complete.
        *last = SourceSpan::new(last.start(), text.len())?;
    }
    Ok(spans)
}

fn parse_block_layout(text: &str) -> Result<(Vec<Block>, Option<SourceSpan>), CoreError> {
    let mut roots = Vec::new();
    let mut stack: Vec<OpenBlock> = Vec::new();
    let mut fence: Option<Fence> = None;
    let mut blank_lines = 0;

    for line in iter_lines(text) {
        let line = analyze_line(text, line.start(), line.end());
        if let Some(open) = fence {
            stack
                .last_mut()
                .expect("a fence has an owning block")
                .content_end = line.end;
            if open.closes(text[line.start..line.end].trim_matches([' ', '\t', '\r', '\n'])) {
                fence = None;
            }
            continue;
        }

        if line.is_blank {
            if text[line.start..line.end].ends_with(['\r', '\n']) {
                blank_lines += 1;
            }
            continue;
        }

        // Two empty source lines follow the previous line ending. Leave the
        // entire separator outside the editable spans of both records.
        if blank_lines >= 2 {
            close_plaintext_record(text, &mut stack, &mut roots)?;
        }
        blank_lines = 0;

        if line.is_outliner {
            close_for_outliner_marker(&mut stack, &mut roots, line.indent_width)?;
            stack.push(start_outliner_block(line));
        } else if !continue_existing_block(&mut stack, &mut roots, line.indent_width, line.end)? {
            stack.push(start_plaintext_block(line));
        }
        fence = Fence::opening(
            text[line.content_start..line.end].trim_matches([' ', '\t', '\r', '\n']),
        );
    }

    let draft = if blank_lines >= 2
        && stack
            .last()
            .is_some_and(|block| block.kind == BlockKind::Plaintext)
    {
        close_plaintext_record(text, &mut stack, &mut roots)?;
        let start = text
            .rfind(['\r', '\n'])
            .map_or(text.len(), |offset| offset + 1);
        Some(SourceSpan::new(start, text.len())?)
    } else {
        None
    };
    while !stack.is_empty() {
        close_top_block(&mut stack, &mut roots)?;
    }

    Ok((roots, draft))
}

fn iter_lines(text: &str) -> impl Iterator<Item = SourceSpan> + '_ {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= text.len() {
            return None;
        }

        let tail = &text[start..];
        let end = tail.find(['\r', '\n']).map_or(text.len(), |offset| {
            let ending = if tail[offset..].starts_with("\r\n") {
                2
            } else {
                1
            };
            start + offset + ending
        });
        let line = SourceSpan::unchecked(start, end);
        start = end;
        Some(line)
    })
}

fn analyze_line(text: &str, start: usize, end: usize) -> LineInfo {
    let raw = text[start..end].trim_end_matches(['\r', '\n']);

    let mut indent_bytes = 0;
    let mut indent_width = 0;
    for ch in raw.chars() {
        match ch {
            ' ' => {
                indent_bytes += 1;
                indent_width += 1;
            }
            '\t' => {
                indent_bytes += 1;
                indent_width += TAB_WIDTH;
            }
            _ => break,
        }
    }

    let trimmed = &raw[indent_bytes..];
    let is_blank = trimmed.is_empty();

    let mut is_outliner = false;
    let mut content_start = start;

    if outliner_marker(trimmed) {
        is_outliner = true;
        let after_marker = start + indent_bytes + 1;
        let after_space = raw[after_marker - start..]
            .chars()
            .next()
            .filter(|ch| matches!(ch, ' ' | '\t'))
            .map(|ch| after_marker + ch.len_utf8())
            .unwrap_or(after_marker);
        content_start = after_space;
    }

    LineInfo {
        start,
        end,
        indent_width,
        is_outliner,
        content_start,
        is_blank,
    }
}

fn outliner_marker(trimmed: &str) -> bool {
    trimmed.starts_with('-')
        && marker_is_terminated(trimmed, 1)
        && !(trimmed.bytes().filter(|byte| *byte == b'-').count() >= 3
            && trimmed
                .bytes()
                .all(|byte| matches!(byte, b'-' | b' ' | b'\t')))
}

fn marker_is_terminated(text: &str, marker_len: usize) -> bool {
    text[marker_len..]
        .chars()
        .next()
        .is_none_or(|ch| matches!(ch, ' ' | '\t'))
}

fn close_for_outliner_marker(
    stack: &mut Vec<OpenBlock>,
    roots: &mut Vec<Block>,
    line_indent: usize,
) -> Result<(), CoreError> {
    while stack.last().is_some_and(|block| {
        block.kind == BlockKind::Plaintext || line_indent <= block.indent_width
    }) {
        close_top_block(stack, roots)?;
    }

    Ok(())
}

fn continue_existing_block(
    stack: &mut Vec<OpenBlock>,
    roots: &mut Vec<Block>,
    line_indent: usize,
    line_end: usize,
) -> Result<bool, CoreError> {
    while let Some(top) = stack.last() {
        if top.kind == BlockKind::Plaintext
            || (top.children.is_empty() && line_indent >= top.content_column)
        {
            if let Some(top) = stack.last_mut() {
                top.content_end = line_end;
            }
            return Ok(true);
        }

        close_top_block(stack, roots)?;
    }

    Ok(false)
}

fn start_outliner_block(line: LineInfo) -> OpenBlock {
    OpenBlock {
        kind: BlockKind::Outliner,
        indent_width: line.indent_width,
        content_column: line.indent_width + 2,
        block_start: line.start,
        content_start: line.content_start,
        content_end: line.end,
        children: Vec::new(),
    }
}

fn start_plaintext_block(line: LineInfo) -> OpenBlock {
    OpenBlock {
        kind: BlockKind::Plaintext,
        indent_width: 0,
        content_column: 0,
        block_start: line.start,
        content_start: line.start,
        content_end: line.end,
        children: Vec::new(),
    }
}

fn close_plaintext_record(
    text: &str,
    stack: &mut Vec<OpenBlock>,
    roots: &mut Vec<Block>,
) -> Result<(), CoreError> {
    if let Some(block) = stack
        .last_mut()
        .filter(|block| block.kind == BlockKind::Plaintext)
    {
        let content = &text[block.content_start..block.content_end];
        block.content_end = block.content_start + content.trim_end_matches(['\r', '\n']).len();
        close_top_block(stack, roots)?;
    }
    Ok(())
}

fn close_top_block(stack: &mut Vec<OpenBlock>, roots: &mut Vec<Block>) -> Result<(), CoreError> {
    let open = stack.pop().expect("close_top_block requires a block");
    let block_end = open
        .children
        .last()
        .map(|child| child.block_span.end())
        .unwrap_or(open.content_end)
        .max(open.content_end);
    let block = Block::new(
        open.kind,
        SourceSpan::new(open.block_start, block_end)?,
        SourceSpan::new(open.content_start, open.content_end)?,
        open.children,
        Vec::new(),
    );

    if let Some(parent) = stack.last_mut() {
        parent.children.push(block);
    } else {
        roots.push(block);
    }

    Ok(())
}

fn populate_outgoing_refs(blocks: &mut [Block], text: &str) -> Result<(), CoreError> {
    for block in blocks {
        block.outgoing_refs = extract_page_refs(text, block.content_span)?;
        populate_outgoing_refs(&mut block.children, text)?;
    }

    Ok(())
}

fn extract_page_refs(
    text: &str,
    content_span: SourceSpan,
) -> Result<Vec<PageRefOccurrence>, CoreError> {
    let content = content_span.slice(text)?;
    let mut refs = Vec::new();
    let mut fence: Option<Fence> = None;

    for line_span in iter_lines(content) {
        let line = line_span.slice(content)?;
        let line_without_newline = line.trim_end_matches(['\r', '\n']);
        let trimmed = line_without_newline.trim_start_matches([' ', '\t']);
        if let Some(open) = fence {
            if open.closes(trimmed) {
                fence = None;
            }
        } else if let Some(open) = Fence::opening(trimmed) {
            fence = Some(open);
        } else {
            extract_inline_page_refs(
                line_without_newline,
                content_span.start() + line_span.start(),
                &mut refs,
            )?;
        }
    }

    Ok(refs)
}

fn extract_inline_page_refs(
    line: &str,
    line_start: usize,
    refs: &mut Vec<PageRefOccurrence>,
) -> Result<(), CoreError> {
    let mut offset = 0;

    while offset < line.len() {
        if let Some(consumed) = consume_inline_code_span(line, offset) {
            offset += consumed;
            continue;
        }

        let tail = &line[offset..];

        if let Some((consumed, page_ref)) = parse_bracket_ref(tail, line_start + offset)? {
            refs.push(page_ref);
            offset += consumed;
            continue;
        }

        if let Some((consumed, page_ref)) = parse_hashtag_ref(line, offset, line_start)? {
            refs.push(page_ref);
            offset += consumed;
            continue;
        }

        let ch = tail
            .chars()
            .next()
            .expect("offset is always positioned on a char boundary");
        offset += ch.len_utf8();
    }

    Ok(())
}

fn consume_inline_code_span(line: &str, offset: usize) -> Option<usize> {
    let tail = &line[offset..];
    if !tail.starts_with('`') {
        return None;
    }

    let fence_len = tail.chars().take_while(|ch| *ch == '`').count();
    let closing = tail[fence_len..].find(&"`".repeat(fence_len))?;
    Some(fence_len + closing + fence_len)
}

fn parse_bracket_ref(
    tail: &str,
    absolute_start: usize,
) -> Result<Option<(usize, PageRefOccurrence)>, CoreError> {
    if !tail.starts_with("[[") {
        return Ok(None);
    }

    let Some(closing_offset) = tail[2..].find("]]") else {
        return Ok(None);
    };

    let closing_offset = closing_offset + 2;
    let consumed = closing_offset + 2;
    let candidate = &tail[2..closing_offset];

    let Some(target_page_id) = parse_page_id_candidate(candidate) else {
        return Ok(None);
    };

    let ref_span = SourceSpan::new(absolute_start, absolute_start + consumed)?;
    Ok(Some((
        consumed,
        PageRefOccurrence::new(target_page_id, ref_span),
    )))
}

fn parse_hashtag_ref(
    line: &str,
    offset: usize,
    line_start: usize,
) -> Result<Option<(usize, PageRefOccurrence)>, CoreError> {
    let tail = &line[offset..];
    if !tail.starts_with('#') {
        return Ok(None);
    }

    let previous = line[..offset].chars().next_back();
    if previous.is_some_and(is_hashtag_ref_char) {
        return Ok(None);
    }

    let mut end = offset + '#'.len_utf8();
    let mut consumed_all = true;
    for (relative, ch) in line[end..].char_indices() {
        if !is_hashtag_ref_char(ch) {
            end += relative;
            consumed_all = false;
            break;
        }
    }

    if consumed_all {
        end = line.len();
    }

    if end == offset + '#'.len_utf8() {
        return Ok(None);
    }

    let body = &line[offset + '#'.len_utf8()..end];
    if previous == Some('&')
        && line.as_bytes().get(end) == Some(&b';')
        && is_numeric_character_reference(body)
    {
        return Ok(None);
    }

    let candidate_end = trim_trailing_hashtag_punctuation(line, offset + '#'.len_utf8(), end);
    if candidate_end == offset + '#'.len_utf8() {
        return Ok(None);
    }

    let candidate = &line[offset + '#'.len_utf8()..candidate_end];
    let Some(target_page_id) = parse_page_id_candidate(candidate) else {
        return Ok(None);
    };

    let ref_span = SourceSpan::new(line_start + offset, line_start + candidate_end)?;
    Ok(Some((
        candidate_end - offset,
        PageRefOccurrence::new(target_page_id, ref_span),
    )))
}

fn is_numeric_character_reference(body: &str) -> bool {
    if let Some(digits) = body.strip_prefix(['x', 'X']) {
        (1..=6).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
    } else {
        (1..=7).contains(&body.len()) && body.bytes().all(|byte| byte.is_ascii_digit())
    }
}

fn parse_page_id_candidate(candidate: &str) -> Option<PageId> {
    let trimmed = candidate.trim();
    (!trimmed.is_empty())
        .then(|| PageId::from_str(trimmed).ok())
        .flatten()
}

fn trim_trailing_hashtag_punctuation(line: &str, start: usize, end: usize) -> usize {
    let mut trimmed_end = end;

    while trimmed_end > start {
        let ch = line[..trimmed_end]
            .chars()
            .next_back()
            .expect("trimmed_end stays on a char boundary");

        if !matches!(ch, '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '}') {
            break;
        }

        trimmed_end -= ch.len_utf8();
    }

    trimmed_end
}

fn is_hashtag_ref_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/' | '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(blocks: &[Block]) -> Vec<(BlockKind, SourceSpan, SourceSpan)> {
        blocks
            .iter()
            .map(|block| (block.kind, block.block_span, block.content_span))
            .collect()
    }

    fn ref_targets(block: &Block) -> Vec<String> {
        block
            .outgoing_refs
            .iter()
            .map(|page_ref| page_ref.target_page_id.hierarchy_display())
            .collect()
    }

    #[test]
    fn empty_file_has_no_blocks() {
        assert!(parse_blocks("").unwrap().is_empty());
    }

    #[test]
    fn parses_single_outliner_block() {
        let text = "- hello\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(
            spans(&blocks),
            vec![(
                BlockKind::Outliner,
                SourceSpan::unchecked(0, text.len()),
                SourceSpan::unchecked(2, text.len()),
            )]
        );
    }

    #[test]
    fn parses_non_uniseq_markdown_as_implicit_plaintext() {
        let text = "hello\nworld\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(
            spans(&blocks),
            vec![(
                BlockKind::Plaintext,
                SourceSpan::unchecked(0, text.len()),
                SourceSpan::unchecked(0, text.len()),
            )]
        );
    }

    #[test]
    fn parses_nested_mixed_blocks() {
        let text = "- parent\n  child text\n\t- child bullet\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 1);
        let parent = &blocks[0];
        assert_eq!(parent.kind, BlockKind::Outliner);
        assert_eq!(
            parent.content_span.slice(text).unwrap(),
            "parent\n  child text\n"
        );
        assert_eq!(parent.children.len(), 1);
        assert_eq!(parent.children[0].kind, BlockKind::Outliner);
    }

    #[test]
    fn separates_unattached_text_into_plaintext_blocks() {
        let text = "- one\nloose text\n- two\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(
            blocks.iter().map(|block| block.kind).collect::<Vec<_>>(),
            vec![
                BlockKind::Outliner,
                BlockKind::Plaintext,
                BlockKind::Outliner,
            ]
        );
    }

    #[test]
    fn continuation_lines_attach_when_they_reach_the_content_column() {
        let text = "- one\n  still one\n- two\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::Outliner);
        assert_eq!(blocks[0].content_span, SourceSpan::unchecked(2, 18));
    }

    #[test]
    fn outliner_block_can_continue_onto_an_indented_next_line() {
        let text = "- first line\n  second line\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].kind, BlockKind::Outliner);
        assert_eq!(
            blocks[0].content_span.slice(text).unwrap(),
            "first line\n  second line\n"
        );
    }

    #[test]
    fn less_indented_text_becomes_a_separate_plaintext_block() {
        let text = "\t- one\n text\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(
            blocks.iter().map(|block| block.kind).collect::<Vec<_>>(),
            vec![BlockKind::Outliner, BlockKind::Plaintext,]
        );
    }

    #[test]
    fn fenced_code_is_opaque_for_block_start_detection() {
        let text = "- code\n  ```rust\n  - not a block\n  ```\n- next\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::Outliner);
        assert!(blocks[0].children.is_empty());
        assert_eq!(blocks[1].kind, BlockKind::Outliner);
    }

    #[test]
    fn parent_content_span_stops_before_children() {
        let text = "- parent\n\t- child\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].content_span, SourceSpan::unchecked(2, 9));
        assert_eq!(
            blocks[0].children[0].block_span,
            SourceSpan::unchecked(9, text.len())
        );
    }

    #[test]
    fn text_after_a_child_does_not_reattach_to_the_parent_content_span() {
        let text = "- parent\n\t- child\n  later text\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::Outliner);
        assert_eq!(blocks[0].content_span.slice(text).unwrap(), "parent\n");
        assert_eq!(blocks[0].children.len(), 1);
        assert_eq!(blocks[0].children[0].kind, BlockKind::Outliner);
        assert_eq!(
            blocks[0].children[0].content_span.slice(text).unwrap(),
            "child\n"
        );
        assert_eq!(blocks[1].kind, BlockKind::Plaintext);
        assert_eq!(
            blocks[1].content_span.slice(text).unwrap(),
            "  later text\n"
        );
    }

    #[test]
    fn spans_remain_valid_for_utf8_content() {
        let text = "챕터\n";
        let blocks = parse_blocks(text).unwrap();

        let content = blocks[0].content_span.slice(text).unwrap();
        assert_eq!(content, "챕터\n");
    }

    #[test]
    fn extracts_bracket_and_hashtag_page_refs() {
        let text = "- visit [[A/B]] and #C\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 1);
        assert_eq!(ref_targets(&blocks[0]), vec!["A/B", "C"]);
        assert_eq!(
            blocks[0]
                .outgoing_refs
                .iter()
                .map(|page_ref| page_ref.ref_span.slice(text).unwrap())
                .collect::<Vec<_>>(),
            vec!["[[A/B]]", "#C"]
        );
    }

    #[test]
    fn ignores_invalid_or_mid_word_reference_candidates() {
        let text = "- bad [[A___B]] and prefix#Page and #\n";
        let blocks = parse_blocks(text).unwrap();

        assert!(blocks[0].outgoing_refs.is_empty());
    }

    #[test]
    fn numeric_character_references_are_not_hashtags() {
        let text = "앞 &#x20; &#x9; &#X09; &#32; &#0000009; &#x123456; #9 #x20 (#Page) [[x9]]\r\n";
        let blocks = parse_blocks(text).unwrap();
        assert_eq!(ref_targets(&blocks[0]), ["9", "x20", "Page", "x9"]);
        assert_eq!(
            blocks[0]
                .outgoing_refs
                .iter()
                .map(|page_ref| page_ref.ref_span.slice(text).unwrap())
                .collect::<Vec<_>>(),
            ["#9", "#x20", "#Page", "[[x9]]"]
        );
    }

    #[test]
    fn ignores_references_inside_fenced_code_content() {
        let text = "- before #A\n  ```rust\n  [[B]]\n  #C\n  ```\n  after [[D]]\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(ref_targets(&blocks[0]), vec!["A", "D"]);
    }

    #[test]
    fn ignores_references_inside_inline_code_spans() {
        let text = "- before `#A [[B]]` after #C and [[D]]\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(ref_targets(&blocks[0]), vec!["C", "D"]);
    }

    #[test]
    fn ignores_references_inside_multi_backtick_code_spans() {
        let text = "- before ``#A`` after #B\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(ref_targets(&blocks[0]), vec!["B"]);
    }

    #[test]
    fn extracts_refs_from_parent_and_child_blocks_independently() {
        let text = "- parent [[A]]\n\t- child #B\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(ref_targets(&blocks[0]), vec!["A"]);
        assert_eq!(ref_targets(&blocks[0].children[0]), vec!["B"]);
    }

    #[test]
    fn ignores_markdown_headings_when_scanning_hashtags() {
        let text = "# Heading\n- body #Page\n";
        let blocks = parse_blocks(text).unwrap();

        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].outgoing_refs.is_empty());
        assert_eq!(ref_targets(&blocks[1]), vec!["Page"]);
    }

    #[test]
    fn blank_lines_are_absorbed_into_plaintext() {
        let text = "hello\n\nworld\n";
        let blocks = parse_blocks(text).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].kind, BlockKind::Plaintext);
        assert_eq!(
            blocks[0].content_span.slice(text).unwrap(),
            "hello\n\nworld\n"
        );
    }

    #[test]
    fn multiple_blank_lines_split_plaintext_without_owning_the_separator() {
        let text = "hello\n\n\n\nworld\n";
        let blocks = parse_blocks(text).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].block_span.slice(text).unwrap(), "hello");
        assert_eq!(blocks[1].block_span.slice(text).unwrap(), "world\n");
    }

    #[test]
    fn blank_line_between_outliners_is_not_an_empty_block() {
        let text = "- one\n\n- two\n";
        let blocks = parse_blocks(text).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].kind, BlockKind::Outliner);
        assert_eq!(blocks[1].kind, BlockKind::Outliner);
    }

    #[test]
    fn plaintext_ignores_indentation_and_counts_crlf_as_one_line_ending() {
        let text = "  첫 줄\r\n다음 줄 #A\r\n\r\n\r\n둘째 기록 #B\r\n\r\n다음 문단";
        let blocks = parse_blocks(text).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(
            blocks[0].block_span.slice(text).unwrap(),
            "  첫 줄\r\n다음 줄 #A"
        );
        assert_eq!(ref_targets(&blocks[0]), ["A"]);
        assert_eq!(ref_targets(&blocks[1]), ["B"]);
    }

    #[test]
    fn record_boundaries_ignore_fenced_code_and_keep_thematic_breaks_as_text() {
        let text = "~~~~\n\n\n- literal #Code\n~~~\n~~~~\n\n- - -\n\n[[A]]\n\n\n[[B]]";
        let blocks = parse_blocks(text).unwrap();
        assert_eq!(blocks.len(), 2);
        assert!(
            blocks
                .iter()
                .all(|block| block.kind == BlockKind::Plaintext)
        );
        assert_eq!(ref_targets(&blocks[0]), ["A"]);
        assert_eq!(ref_targets(&blocks[1]), ["B"]);
    }

    #[test]
    fn editor_has_a_draft_record_after_three_line_endings_before_it_has_text() {
        for text in ["한 줄\n\n\n", "한 줄\r\n\r\n\r\n"] {
            let spans = editor_block_spans(text).unwrap();
            assert_eq!(spans.len(), 2);
            assert_eq!(spans[0].slice(text).unwrap(), "한 줄");
            assert_eq!(spans[1], SourceSpan::new(text.len(), text.len()).unwrap());
            assert_eq!(parse_blocks(text).unwrap().len(), 1);
        }
        assert_eq!(
            editor_block_spans("A\n\n").unwrap(),
            [SourceSpan::new(0, 3).unwrap()]
        );
        assert_eq!(editor_block_spans("A\n\n ").unwrap().len(), 1);
        assert_eq!(editor_block_spans("```text\nA\n\n\n").unwrap().len(), 1);
    }
}
