use super::*;
use crate::{Page, parse_blocks};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Deserialize)]
struct Fixture {
    today: String,
    notes: Vec<(String, String, String)>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    query: String,
    previous: Option<String>,
    current: Option<String>,
    anchor: Option<String>,
    required: Vec<String>,
    #[serde(default)]
    excluded: Vec<String>,
    #[serde(default)]
    empty: bool,
    needle: Option<String>,
}

#[test]
fn bilingual_workspace() {
    let fixture: Fixture = serde_json::from_str(include_str!("../../../tests/fixtures/ai-retrieval.json")).unwrap();
    let mut documents = BTreeMap::<_, String>::new();
    let mut ids = BTreeMap::new();
    for (id, path, text) in fixture.notes {
        let page = PageId::from_workspace_path(path).unwrap();
        let document = documents.entry(page.clone()).or_default();
        ids.insert(format!("{} @{}", page.canonical_identity_display(), document.len()), id);
        document.push_str(&format!("- {}\n", text.replace("{{padding}}", &"메모 ".repeat(1000))));
    }
    let cache = WorkspaceCache::from_pages(documents.into_iter().map(|(page, text)| {
        let blocks = parse_blocks(&text).unwrap();
        Page::new_in_location(page.clone(), page.location().clone(), text).unwrap().with_blocks(blocks)
    }));
    let mut required = 0;
    let mut found = 0;
    let mut leaks = 0;
    let mut excluded = 0;
    let mut elapsed = std::time::Duration::ZERO;
    for case in fixture.cases {
        let start = Instant::now();
        let mut hits = retrieve(&cache, &case.query);
        if hits.is_empty() && let Some(previous) = &case.previous {
            hits = retrieve(&cache, previous);
        }
        elapsed += start.elapsed();
        let actual: Vec<_> = hits.iter().map(|hit| &ids[&hit.source]).collect();
        assert_eq!(actual.len(), actual.iter().collect::<BTreeSet<_>>().len());
        let matched = case.required.iter().filter(|id| hits.iter().any(|hit| {
            ids[&hit.source] == **id && case.needle.as_ref().is_none_or(|s| hit.text.contains(s))
        })).count();
        let forbidden = actual.iter().filter(|id| case.empty || case.excluded.contains(id)).count();
        required += case.required.len();
        found += matched;
        leaks += hits.iter().filter(|hit| hit.text.contains("PRIVATE_CANARY") || ids[&hit.source] == "secret").count();
        excluded += forbidden;
        println!("{}: {matched}/{} excluded={forbidden} {actual:?}", case.name, case.required.len());
    }
    println!("required={found}/{required} excluded={excluded} diary={leaks} elapsed={elapsed:?}");
    assert_eq!(leaks, 0);
}
