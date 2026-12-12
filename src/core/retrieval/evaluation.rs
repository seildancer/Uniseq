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
    assert!(
        seed_hits >= 6,
        "seed recall regressed to {seed_hits}/{seed_total}"
    );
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
    assert!(hits.truncated);
    assert_eq!(hits.notes.len(), MAX_NOTES);
    assert!(hits.notes.first().unwrap().text.contains("milestone 364"));
    assert!(hits.notes.last().unwrap().text.contains("milestone 0"));
    assert!(
        hits.notes
            .iter()
            .all(|hit| hit.text.contains("Project/Plan"))
    );
    println!("12,045 outlines, timeline search: {:?}", start.elapsed());
}

#[test]
fn broad_expansion_shares_the_budget_across_four_initial_matches() {
    use super::tests::file;
    let mut pages = Vec::new();
    for project in ["A", "B", "C", "D"] {
        pages.push(file(&format!("pages/{project}.md"), "- nebula"));
    }
    let mut text = String::new();
    for i in 0..80 {
        for project in ["A", "B", "C", "D"] {
            text.push_str(&format!("- linked reference {i} [[{project}/Child]]\n"));
        }
    }
    pages.push(file("work/2026_01_01.md", &text));
    pages.push(file("diary/2026_01_01.md", "- private nebula [[A]]"));
    let cache = WorkspaceCache::from_pages(pages);
    let hits = retrieve(
        &cache,
        NoteQuery::new("nebula", "2026-01-03".parse().unwrap()),
    );
    assert!(hits.notes[..4].iter().all(|n| n.text.contains("nebula")));
    let coverage = ["A", "B", "C", "D"].map(|p| {
        hits.notes
            .iter()
            .filter(|n| n.text.contains(&format!("[[{p}/Child]]")))
            .count()
    });
    println!("initial candidates=4, linked outlines per topic={coverage:?}");
    assert_eq!(coverage, [15; 4]);
    for p in ["A", "B", "C", "D"] {
        // The quota is smaller than a single stream. Still reach every quarter.
        for i in [0, 20, 40, 60, 79] {
            let expected = format!("linked reference {i} [[{p}/Child]]");
            assert!(
                hits.notes.iter().any(|n| n.text.contains(&expected)),
                "{expected}"
            );
        }
    }
    assert!(hits.truncated);
    assert_eq!(
        hits.notes
            .iter()
            .map(|n| (&n.locator.page_id, n.locator.offset))
            .collect::<BTreeSet<_>>()
            .len(),
        64
    );
}

#[test]
fn page_scope_keeps_every_accessible_link_within_budget_across_streams() {
    use super::tests::file;
    let mut pages = vec![file("pages/Atlas___Search.md", "- nebula\n- design doc")];
    for day in 1..=15 {
        for stream in ["work", "ideas"] {
            pages.push(file(
                &format!("{stream}/2026_01_{day:02}.md"),
                "- linked [[Atlas/Search]]\n- another [[Atlas/Search/Mobile]]\n- ignored [[Atlas/Billing]]",
            ));
        }
    }
    pages.push(file("Diary/2026_01_01.md", "- secret [[Atlas/Search]]"));
    let hits = retrieve(
        &WorkspaceCache::from_pages(pages),
        NoteQuery::new("nebula", "2026-01-19".parse().unwrap()),
    );
    assert!(!hits.truncated);
    assert!(
        !hits
            .notes
            .iter()
            .any(|n| n.text.contains("ignored") || n.text.contains("secret"))
    );
    assert_eq!(hits.notes.len(), 62);
}

#[test]
fn followup_separates_same_day_context_and_cross_topic_evidence_from_counts() {
    use super::tests::file;
    let cache = WorkspaceCache::from_pages([
        file(
            "work/2026_02_05.md",
            "- pivot 검색 방식 폐기 [[Atlas/Search]] [[Atlas]]",
        ),
        file(
            "ideas/2026_02_05.md",
            "- 전체 아키텍처 변경 회의 [[Atlas]]\n- 점심 [[Atlas]]",
        ),
        file(
            "work/2026_02_06.md",
            "- 검색 API 비용 문제 [[Atlas/Billing]]\n- 점심값 정산 [[Atlas/Billing]]\n- 검색 결과 [[Other/Search]]",
        ),
        file("work/2026_02_08.md", "- 로컬 구현 [[Atlas/Search/Mobile]]"),
        file("Diary/2026_02_07.md", "- 검색 비밀 [[Atlas/Search]]"),
    ]);
    let today = "2026-03-01".parse().unwrap();
    let anchor = retrieve(&cache, NoteQuery::new("pivot", today))
        .notes
        .remove(0)
        .locator;
    let run = |q| {
        retrieve(
            &cache,
            NoteQuery {
                anchor: Some(&anchor),
                ..NoteQuery::new(q, today)
            },
        )
    };
    let hits = run("[1] 이후 검색 기능은 어떻게 바뀌었어?");
    assert_eq!(
        hits.period.unwrap().0,
        "2026-02-06".parse::<NaiveDate>().unwrap()
    );
    println!(
        "followup reasons: {:?}",
        hits.notes.iter().map(|n| n.reason).collect::<Vec<_>>()
    );
    assert_eq!(hits.notes.len(), 3);
    assert!(
        hits.notes
            .iter()
            .any(|n| n.reason == "same-day background" && n.text.contains("변경 회의"))
    );
    assert!(
        hits.notes
            .iter()
            .any(|n| n.reason == "related context" && n.text.contains("API 비용"))
    );
    assert!(
        hits.notes
            .iter()
            .any(|n| n.reason == "prior topic" && n.text.contains("구현"))
    );
    let strict = run("strictly after [1] only");
    assert!(
        !strict
            .notes
            .iter()
            .any(|n| n.reason == "same-day background")
    );
    let ranged = run("[1] 이후 2026년 2월 기록");
    assert!(
        !ranged
            .notes
            .iter()
            .any(|n| n.reason == "same-day background")
    );
    for q in ["[1] 이후 2026년 2월 6일", "After [1], on 2026-02-06"] {
        let specific = run(q);
        assert_eq!(specific.notes.len(), 1);
        assert!(specific.notes[0].text.contains("API 비용"), "{q}");
    }
    for q in [
        "[1] 이후 2026년 2월 몇 번?",
        "[1] 이후 몇 번?",
        "how many after [1]?",
    ] {
        let aggregate = run(q);
        assert_eq!(aggregate.aggregate.unwrap().total, 1);
        assert_eq!(aggregate.notes.len(), 1);
    }
}

#[test]
fn scope_confirmations_require_prose_not_tags_or_a_single_incidental_word() {
    use super::tests::file;
    let cache = WorkspaceCache::from_pages([
        file(
            "work/2026_02_05.md",
            "- pivot preserve timestamps [[Atlas/Search]]",
        ),
        file(
            "work/2026_02_06.md",
            "- 한글🌿 preserve the invoices [[Atlas/Billing]]\r\n- 한글🌿 [[Atlas/Billing]] #Search\r\n- after a migration\r\n  - [[Atlas/Billing]] preserve timestamps for invoices\r\n- unrelated search [[Outside/Search]]",
        ),
        file("work/2026_02_07.md", "- 기획서 [[Atlas/Search]]"),
    ]);
    let today = "2026-05-04".parse().unwrap();
    let anchor = retrieve(&cache, NoteQuery::new("pivot", today))
        .notes
        .remove(0)
        .locator;
    let after = retrieve(
        &cache,
        NoteQuery {
            anchor: Some(&anchor),
            ..NoteQuery::new("after that", today)
        },
    );
    assert_eq!(after.notes.len(), 2, "{:?}", after.notes);
    assert!(after.notes[0].text.contains("preserve timestamps"));
    assert_eq!(after.notes[1].reason, "prior topic");
}

#[test]
fn backlinks_use_actual_page_references_including_empty_pages_and_nested_outlines() {
    use super::tests::file;
    let target = file("pages/Atlas___Search.md", "");
    let id = target.page_id.clone();
    let cache = WorkspaceCache::from_pages([
        target,
        file(
            "pages/Atlas___Search___Mobile.md",
            "- child content alone must not count",
        ),
        file(
            "pages/Spec.md",
            &format!("- Search {} spec [[Atlas/Search]]", "긴 내용 ".repeat(1000)),
        ),
        file(
            "work/2026_10_01.md",
            "- draft\n  - [[Atlas/Search]] [[Atlas/Search]]\n- sibling [[Atlas/Billing]]\n- similar name [[Atlas/Searchable]]",
        ),
        file("ideas/2026_11_01.md", "- proposal [[Atlas/Search/Mobile]]"),
        file("DIARY/2026_11_02.md", "- secret [[Atlas/Search]]"),
    ]);
    let run = |q| {
        retrieve(
            &cache,
            NoteQuery {
                current_page: Some(&id),
                ..NoteQuery::new(q, "2026-12-11".parse().unwrap())
            },
        )
    };
    for q in [
        "이 페이지와 연결된 기록",
        "linked references to this page",
        "backlinks for the current page",
    ] {
        let result = run(q);
        assert!(result.linked_only && !result.needs_target && !result.truncated);
        assert_eq!(result.thread_topics, BTreeSet::from([id.clone()]));
        assert_eq!(result.notes.len(), 3);
        assert!(
            result
                .notes
                .iter()
                .all(|n| n.reason == "linked reference" && n.text.contains("[[Atlas/Search"))
        );
        assert!(result.notes.iter().any(|n| n.text.contains("draft")));
        assert!(result.notes.iter().any(|n| n.text.contains("proposal")));
        assert!(result.notes.iter().any(|n| n.text.contains("spec")));
    }
    let stats = run("how many linked references to this page?")
        .aggregate
        .unwrap();
    assert_eq!(stats.total, 3);
    assert_eq!(stats.topics.len(), 2);
    assert_eq!(stats.topics[0], (id.clone(), 2));
    let last_month = run("지난달 이 페이지와 연결된 기록 몇 개?");
    assert_eq!(last_month.aggregate.unwrap().total, 1);
    assert_eq!(last_month.notes.len(), 1);
    assert!(last_month.notes[0].text.contains("proposal"));
    let none = run("this month backlinks to this page");
    assert!(none.linked_only && !none.needs_target && none.notes.is_empty());
    let ordinary = run("this page");
    assert!(!ordinary.linked_only && ordinary.notes.is_empty());
}

#[test]
fn similar_past_exposes_only_the_intersected_period_to_later_searches() {
    use super::tests::file;
    let anchor = file("work/2026_10_15.md", "- current [[Search]]");
    let id = anchor.page_id.clone();
    let cache = WorkspaceCache::from_pages([
        anchor,
        file("work/2026_09_25.md", "- old [[Search]]"),
        file("work/2026_10_12.md", "- past [[Search]]"),
        file("ideas/2026_10_15.md", "- same [[Search]]"),
        file("work/2026_10_25.md", "- newer [[Search]]"),
    ]);
    let day = |date: &str| date.parse::<NaiveDate>().unwrap();
    let run = |q| {
        retrieve(
            &cache,
            NoteQuery {
                current_page: Some(&id),
                cursor: Some(0),
                ..NoteQuery::new(q, day("2026-12-11"))
            },
        )
    };
    let past = run("이거랑 비슷한 예전 노트");
    assert_eq!(past.period, Some((NaiveDate::MIN, day("2026-10-14"))));
    assert_eq!(past.notes.len(), 2);
    let october = run("이거랑 비슷한 예전 노트 2026년 10월");
    assert_eq!(october.period, Some((day("2026-10-01"), day("2026-10-14"))));
    assert_eq!(october.notes.len(), 1);
    let future = run("이거랑 비슷한 예전 노트 2026년 11월");
    assert!(future.needs_target && future.notes.is_empty());
}
