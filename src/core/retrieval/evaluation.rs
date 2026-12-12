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
    seed_targets: Vec<String>,
    #[serde(default)]
    excluded: Vec<String>,
    #[serde(default)]
    empty: bool,
    needle: Option<String>,
}

#[test]
fn bilingual_workspace() {
    let fixture: Fixture =
        serde_json::from_str(include_str!("../../../tests/fixtures/ai-retrieval.json")).unwrap();
    let mut documents = BTreeMap::<_, String>::new();
    let mut ids = BTreeMap::new();
    let mut locations = BTreeMap::new();
    for (id, path, text) in fixture.notes {
        let page = PageId::from_workspace_path(path).unwrap();
        let document = documents.entry(page.clone()).or_default();
        locations.insert(id.clone(), (page.clone(), document.len()));
        ids.insert((page, document.len()), id);
        document.push_str(&format!(
            "- {}\n",
            text.replace("{{padding}}", &"메모 ".repeat(1000))
        ));
    }
    let cache = WorkspaceCache::from_pages(documents.into_iter().map(|(page, text)| {
        let blocks = parse_blocks(&text).unwrap();
        Page::new_in_location(page.clone(), page.location().clone(), text)
            .unwrap()
            .with_blocks(blocks)
    }));
    let today = NaiveDate::parse_from_str(&fixture.today, "%Y_%m_%d").unwrap();
    let mut required = 0;
    let mut found = 0;
    let mut seed_total = 0;
    let mut seed_hits = 0;
    let mut excluded = 0;
    let mut elapsed = std::time::Duration::ZERO;
    let id = |hit: &NoteEvidence| &ids[&(hit.locator.page_id.clone(), hit.locator.offset)];
    for case in fixture.cases {
        let previous = case
            .previous
            .as_ref()
            .map(|q| retrieve(&cache, NoteQuery::new(q, today)));
        let mut request = NoteQuery::new(&case.query, today);
        if let Some(anchor) = &case.anchor {
            let hit = &previous.as_ref().unwrap().notes[0];
            assert_eq!(id(hit), anchor);
            request.anchor = Some(&hit.locator);
        }
        if let Some(current) = &case.current {
            let (page, offset) = &locations[current];
            request.current_page = Some(page);
            request.cursor = Some(*offset);
        }
        let start = Instant::now();
        let result = retrieve(&cache, request);
        elapsed += start.elapsed();
        let hits = result.notes;
        let actual: Vec<_> = hits.iter().map(id).collect();
        assert_eq!(actual.len(), actual.iter().collect::<BTreeSet<_>>().len());
        assert!(
            hits.iter()
                .all(|hit| !hit.text.contains("PRIVATE_CANARY") && id(hit) != "secret")
        );
        let matched = case
            .required
            .iter()
            .filter(|required| {
                hits.iter().any(|hit| {
                    id(hit) == *required
                        && case.needle.as_ref().is_none_or(|s| hit.text.contains(s))
                })
            })
            .count();
        seed_total += case.seed_targets.len();
        seed_hits += hits
            .iter()
            .filter(|hit| {
                matches!(hit.reason, "match" | "additional match")
                    && case.seed_targets.contains(id(hit))
            })
            .count();
        let forbidden = actual
            .iter()
            .filter(|id| case.empty || case.excluded.contains(id))
            .count();
        required += case.required.len();
        found += matched;
        excluded += forbidden;
        if case.name == "timeline" {
            assert!(
                hits.iter()
                    .filter(|n| n.locator.page_id.is_stream_backed())
                    .map(|n| n.locator.page_id.leaf_name())
                    .is_sorted()
            );
        }
        if case.name == "quarter" {
            let stats = result.aggregate.unwrap();
            assert_eq!((stats.total, stats.untagged), (5, 2));
            assert_eq!(
                stats.topics[0],
                (PageId::new(["Atlas", "Search"]).unwrap(), 3)
            );
        }
        println!(
            "{}: {matched}/{} excluded={forbidden} {actual:?}",
            case.name,
            case.required.len()
        );
    }
    println!(
        "seeds@4={seed_hits}/{seed_total} required={found}/{required} excluded={excluded} diary=0 elapsed={elapsed:?}"
    );
    assert_eq!((found, excluded), (required, 0));
}

#[test]
fn period_queries_restrict_topic_counts_and_untagged_followups() {
    use super::tests::file;
    let cache = WorkspaceCache::from_pages([
        file("work/2026_10_29.md", "- search proposal"),
        file("work/2026_11_30.md", "- search shipped [[Index]]"),
        file("ideas/2026_12_01.md", "- 검색 개선 [[Index]]"),
        file("work/2026_12_03.md", "- lunch [[Cafe]]"),
        file("work/2026_12_06.md", "- 검색 결과 [[Index]]"),
        file("work/2026_12_07.md", "- search metrics [[Index]]"),
        file("work/2026_12_10.md", "- search pilot followup"),
        file("DIARY/2026_12_03.md", "- 검색 비밀 [[Index]]"),
    ]);
    let today = "2026-12-11".parse().unwrap();
    for q in [
        "지난주 검색을 몇 번 언급했어?",
        "How often did I mention search last week?",
    ] {
        let result = retrieve(&cache, NoteQuery::new(q, today));
        let counts = result.aggregate.unwrap();
        assert_eq!(counts.total, 3, "{q}");
        assert_eq!(counts.topics, vec![(PageId::new(["Index"]).unwrap(), 3)]);
    }
    for (q, count) in [
        ("어제 기록", 1),
        ("2026년 12월 3일", 1),
        ("최근 7일 검색", 3),
        ("2026년 11월 검색", 1),
        ("2026년 4분기", 7),
        ("2026년 12월 1일 ~ 2026년 12월 6일", 3),
    ] {
        assert_eq!(
            retrieve(&cache, NoteQuery::new(q, today)).notes.len(),
            count,
            "{q}"
        );
    }
    assert!(retrieve(&cache, NoteQuery::new("2026년 13월 3일", today)).needs_target);
    let first = retrieve(&cache, NoteQuery::new("proposal", today))
        .notes
        .remove(0)
        .locator;
    let after = retrieve(
        &cache,
        NoteQuery {
            anchor: Some(&first),
            ..NoteQuery::new("[1] 이후 지난주 기록", today)
        },
    );
    assert_eq!(after.notes.len(), 3);
    assert!(
        after
            .notes
            .iter()
            .all(|note| note.text.contains("[[Index]]"))
    );
}

#[test]
fn semantic_results_use_live_fingerprints_and_excerpt_the_best_window() {
    use super::tests::file;
    let long = format!(
        "- {}unexpected insight{}",
        "머리말 ".repeat(2500),
        "끝 ".repeat(2000)
    );
    let page = file("work/2026_12_01.md", &long);
    let id = page.page_id.clone();
    let mut cache = WorkspaceCache::from_pages([page, file("diary/2026_12_01.md", "- hidden")]);
    let mut vectors = NoteVectors::new();
    vectors.insert(
        FileFingerprint::from_text(long.trim()),
        vec![(0, vec![0., 1.].into()), (9984, vec![1., 0.].into())],
    );
    vectors.insert(
        FileFingerprint::from_text("- hidden"),
        vec![(0, vec![1., 0.].into())],
    );
    let query = NoteQuery {
        semantic: Some(SemanticQuery {
            vectors: &vectors,
            question: &[1., 0.],
        }),
        ..NoteQuery::new("놀라운 깨달음", "2026-12-11".parse().unwrap())
    };
    let result = retrieve(&cache, query.clone());
    assert_eq!(result.notes.len(), 1);
    assert!(result.notes[0].trimmed && result.notes[0].text.contains("unexpected insight"));
    cache.upsert_page(file("work/2026_12_01.md", "- unrelated changed source"));
    assert!(retrieve(&cache, query.clone()).notes.is_empty());
    cache.remove_page(&id);
    assert!(retrieve(&cache, query).notes.is_empty());
}

#[test]
fn large_workspace_has_bounded_and_chronological_evidence() {
    use super::tests::file;
    let today: NaiveDate = "2026-12-11".parse().unwrap();
    let pages = (0..365).map(|i| {
        let date = today.checked_sub_days(chrono::Days::new(i)).unwrap();
        let path = format!("work/{}.md", date.format("%Y_%m_%d"));
        let mut text = String::new();
        for j in 0..32 {
            text.push_str(&format!("- Routine daily activity {i} / {j} [[Misc]]\n"));
        }
        text.push_str(&format!("- milestone {i} [[Project/Plan]]\n"));
        file(&path, &text)
    });
    let cache = WorkspaceCache::from_pages(pages);
    let start = Instant::now();
    let index = Lexical::default();
    let run = || indexed(&cache, NoteQuery::new("milestone timeline", today), &index);
    let first = run();
    println!("cold: {:?}", start.elapsed());
    let start = Instant::now();
    let hits = run();
    assert_eq!(hits.notes.len(), first.notes.len());
    assert!(hits.notes.len() <= MAX_NOTES);
    assert!(hits.notes.first().unwrap().text.contains("milestone 364"));
    assert!(hits.notes.last().unwrap().text.contains("milestone 0"));
    assert!(
        hits.notes
            .iter()
            .all(|hit| hit.text.contains("Project/Plan"))
    );
    println!("12,045 outlines, timeline search: {:?}", start.elapsed());
}
