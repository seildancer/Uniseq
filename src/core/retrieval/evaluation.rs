use super::*;
use crate::{Page, parse_blocks};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Deserialize)]
struct Fixture {
    notes: Vec<(String, String, String)>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    query: String,
    previous: Option<String>,
    keywords: String,
    alternatives: String,
    mode: SearchMode,
    period: Option<(String, String)>,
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

fn range(from: &str, to: &str) -> Period {
    (from.parse().unwrap(), to.parse().unwrap())
}

#[test]
fn bilingual_workspace() {
    let fixture: Fixture =
        serde_json::from_str(include_str!("../../../tests/fixtures/ai-retrieval.json")).unwrap();
    let mut documents = BTreeMap::<_, String>::new();
    let mut ids = BTreeMap::new();

    for (id, path, text) in fixture.notes {
        let page = PageId::from_workspace_path(path).unwrap();
        let document = documents.entry(page.clone()).or_default();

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
    let mut required = 0;
    let mut found = 0;
    let mut seed_total = 0;
    let mut seed_hits = 0;
    let mut excluded = 0;
    let mut elapsed = std::time::Duration::ZERO;
    let id = |hit: &NoteEvidence| &ids[&(hit.locator.page_id.clone(), hit.locator.offset)];
    for case in fixture.cases {
        // The fixture supplies expected search arguments, not an imitation of language understanding.
        let previous = case
            .previous
            .as_deref()
            .map(|q| retrieve(&cache, NoteQuery::keywords(q)));
        let mut request = NoteQuery::keywords(&case.keywords);
        request.mode = case.mode;
        request.alternatives = query::terms(&case.alternatives);
        if let Some((from, to)) = case.period {
            request.periods.push(range(&from, &to));
        }
        if let Some(anchor) = &case.anchor {
            let hit = &previous.as_ref().unwrap().notes[0];
            assert_eq!(id(hit), anchor);
            request.anchor = Some(&hit.locator);
            request.follow_up = FollowUp::After;
            request.strict = true;
        }
        assert!(!case.query.is_empty());
        let start = Instant::now();
        let result = retrieve(&cache, request);
        elapsed += start.elapsed();
        let hits = result.notes;
        let actual: Vec<_> = hits.iter().map(id).collect();
        for target in &case.seed_targets {
            let reason = hits
                .iter()
                .find(|hit| id(hit) == target)
                .map(|hit| hit.reason);
            if !matches!(reason, Some("match" | "additional match")) {
                println!("{}: recovered {target} via {reason:?}", case.name);
            }
        }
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
            let stats = &result.aggregates[0].1;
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
    let last_week = range("2026-11-30", "2026-12-06");
    let request = NoteQuery {
        mode: SearchMode::Aggregate,
        periods: vec![last_week],
        alternatives: vec!["search".to_owned()],
        ..NoteQuery::keywords("검색")
    };
    let result = retrieve(&cache, request);
    let counts = &result.aggregates[0].1;
    assert_eq!(counts.total, 3);
    assert_eq!(counts.topics, vec![(PageId::new(["Index"]).unwrap(), 3)]);
    for (period, count) in [
        (range("2026-12-10", "2026-12-10"), 1),
        (range("2026-12-03", "2026-12-03"), 1),
        (range("2026-12-04", "2026-12-10"), 3),
        (range("2026-11-01", "2026-11-30"), 1),
        (range("2026-10-01", "2026-12-31"), 7),
        (range("2026-12-01", "2026-12-06"), 3),
    ] {
        let r = retrieve(
            &cache,
            NoteQuery {
                periods: vec![period],
                strict: true,
                ..Default::default()
            },
        );
        assert_eq!(r.notes.len(), count);
    }
    let first = retrieve(&cache, NoteQuery::keywords("proposal"))
        .notes
        .remove(0)
        .locator;
    let after = retrieve(
        &cache,
        NoteQuery {
            anchor: Some(&first),
            follow_up: FollowUp::After,
            periods: vec![last_week],
            strict: true,
            ..NoteQuery::keywords("검색 search")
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
        ..NoteQuery::keywords("놀라운 깨달음")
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
    let run = || {
        indexed(
            &cache,
            NoteQuery {
                mode: SearchMode::Timeline,
                ..NoteQuery::keywords("milestone")
            },
            &index,
        )
    };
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
        NoteQuery {
            mode: SearchMode::Explore,
            ..NoteQuery::keywords("nebula")
        },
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
        NoteQuery {
            mode: SearchMode::Explore,
            ..NoteQuery::keywords("nebula")
        },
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
    let anchor = retrieve(&cache, NoteQuery::keywords("pivot"))
        .notes
        .remove(0)
        .locator;
    let run = |periods: Vec<Period>, strict, mode| {
        retrieve(
            &cache,
            NoteQuery {
                anchor: Some(&anchor),
                follow_up: FollowUp::After,
                periods,
                strict,
                mode,
                ..if mode == SearchMode::Aggregate {
                    NoteQuery::default()
                } else {
                    NoteQuery::keywords("검색 변경")
                }
            },
        )
    };
    let hits = run(vec![], false, SearchMode::Explore);
    assert_eq!(
        hits.periods[0].0,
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
    let strict = run(vec![], true, SearchMode::Explore);
    assert!(
        !strict
            .notes
            .iter()
            .any(|n| n.reason == "same-day background")
    );
    let ranged = run(
        vec![range("2026-02-01", "2026-02-28")],
        true,
        SearchMode::Explore,
    );
    assert!(
        !ranged
            .notes
            .iter()
            .any(|n| n.reason == "same-day background")
    );
    let specific = run(
        vec![range("2026-02-06", "2026-02-06")],
        true,
        SearchMode::Explore,
    );
    assert_eq!(specific.notes.len(), 1);
    assert!(specific.notes[0].text.contains("API 비용"));
    for periods in [vec![range("2026-02-01", "2026-02-28")], vec![]] {
        let aggregate = run(periods, true, SearchMode::Aggregate);
        assert_eq!(aggregate.aggregates[0].1.total, 1);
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

    let anchor = retrieve(&cache, NoteQuery::keywords("pivot"))
        .notes
        .remove(0)
        .locator;
    let after = retrieve(
        &cache,
        NoteQuery {
            anchor: Some(&anchor),
            follow_up: FollowUp::After,
            ..Default::default()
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
    let run = |mode, periods: Vec<Period>| {
        retrieve(
            &cache,
            NoteQuery {
                page: Some(id.clone()),
                mode,
                periods,
                strict: true,
                ..Default::default()
            },
        )
    };
    {
        let result = run(SearchMode::Backlinks, vec![]);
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
    let stats = &run(SearchMode::Aggregate, vec![]).aggregates[0].1;
    assert_eq!(stats.total, 3);
    assert_eq!(stats.topics.len(), 2);
    assert_eq!(stats.topics[0], (id.clone(), 2));
    let last_month = run(
        SearchMode::Aggregate,
        vec![range("2026-11-01", "2026-11-30")],
    );
    assert_eq!(last_month.aggregates[0].1.total, 1);
    assert_eq!(last_month.notes.len(), 1);
    assert!(last_month.notes[0].text.contains("proposal"));
    let none = run(
        SearchMode::Backlinks,
        vec![range("2026-12-01", "2026-12-31")],
    );
    assert!(none.linked_only && !none.needs_target && none.notes.is_empty());
    let ordinary = run(SearchMode::Page, vec![]);
    assert!(!ordinary.linked_only && ordinary.notes.is_empty());
}
