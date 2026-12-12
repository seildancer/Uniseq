//! Calendar ranges here are search tool arguments. The same two Novembers can
//! describe when something happened or when the owner wrote about it.
use super::explore::{self, Exploration, ExploreMode};
use super::tests::file;
use super::*;

fn novembers() -> [Period; 2] {
    [2025, 2026].map(|year| {
        let day = |n| NaiveDate::from_ymd_opt(year, 11, n).unwrap();
        (day(1), day(30))
    })
}

fn comparison() -> NoteQuery<'static> {
    // 작년 11월이랑 올해 11월에 Uniseq 개발 방향이 어떻게 달라졌어?
    NoteQuery {
        mode: SearchMode::Timeline,
        periods: novembers().to_vec(),
        ..NoteQuery::keywords("Uniseq 개발 방향")
    }
}

fn days(result: &NoteSearch) -> Vec<&str> {
    let mut dates: Vec<_> = result
        .notes
        .iter()
        .map(|n| n.locator.page_id.leaf_name().as_str())
        .collect();
    dates.sort_unstable();
    dates
}

#[test]
fn event_comparison_finds_october_plans_and_december_retrospectives_without_november_hits() {
    let cache = WorkspaceCache::from_pages([
        file(
            "work/2025_10_29.md",
            "- 11월 개발 계획은 에디터 안정화 [[Uniseq]]",
        ),
        file(
            "work/2025_12_08.md",
            "- 지난달 개발 회고, 편집기 출시 [[Uniseq]]",
        ),
        file(
            "ideas/2026_10_27.md",
            "- 11월 개발 계획은 검색 개선 [[Uniseq]]",
        ),
        file(
            "work/2026_12_01.md",
            "- 11월 개발 회고, 검색 출시 [[Uniseq]]",
        ),
        file("ideas/2025_11_01.md", "- 휴가 일정"),
        file("Diary/2026_11_11.md", "- Uniseq 개발 방향"),
    ]);
    let result = retrieve(&cache, comparison());
    assert!(!result.strict && !result.needs_target);
    assert_eq!(result.periods, novembers());
    assert_eq!(
        days(&result),
        ["2025_10_29", "2025_12_08", "2026_10_27", "2026_12_01"]
    );
    assert!(result.notes.iter().all(|n| n.reason == "outside period"));
}

#[test]
fn event_comparison_reserves_evidence_for_a_quiet_year_and_its_linked_neighbours() {
    let busy = "- 개발 방향 검토 [[Uniseq/Search]]\n".repeat(MAX_NOTES + 8);
    let cache = WorkspaceCache::from_pages([
        // Only the November entry matches the query terms. The other two
        // entries have to be found via its tag and a descendant of that tag.
        file("work/2025_10_31.md", "- 편집기 계획 [[Editor]]"),
        file("work/2025_11_14.md", "- Uniseq 개발 방향 확정 [[Editor]]"),
        file("work/2025_12_02.md", "- 입력 지연 해결 [[Editor/Mobile]]"),
        file("work/2026_11_11.md", &busy),
    ]);
    let result = retrieve(&cache, comparison());
    let hits = days(&result);
    for day in ["2025_10_31", "2025_11_14", "2025_12_02", "2026_11_11"] {
        assert!(hits.contains(&day), "missing {day} among {hits:?}");
    }
    assert!(result.notes.len() <= MAX_NOTES);
    assert!(result.truncated);
}

#[test]
fn a_busy_december_cannot_displace_the_previous_years_untagged_retrospective() {
    // No resolved page or shared tag. Both years still have a literal hit.
    let busy = "- Uniseq 개발 방향 검색\n".repeat(MAX_NOTES + 8);
    let cache = WorkspaceCache::from_pages([
        file("work/2025_12_01.md", "- Uniseq 개발 방향 편집기"),
        file("work/2026_12_01.md", &busy),
    ]);
    let result = retrieve(&cache, comparison());
    let hits = days(&result);
    assert!(
        hits.contains(&"2025_12_01") && hits.contains(&"2026_12_01"),
        "{hits:?}"
    );
    assert!(result.notes.iter().all(|n| n.reason == "outside period"));
}

#[test]
fn recording_dates_remain_disjoint_and_inclusive_on_every_tool_call() {
    let cache = WorkspaceCache::from_pages([
        file("pages/Uniseq.md", "- Uniseq"),
        file("work/2025_10_31.md", "- before [[Uniseq]]"),
        file("work/2025_11_01.md", "- first [[Uniseq]]"),
        file("work/2025_11_30.md", "- second [[Uniseq]]"),
        file("ideas/2026_05_04.md", "- gapword [[Uniseq]]"),
        file("work/2026_11_01.md", "- third [[Uniseq]]"),
        file("work/2026_11_30.md", "- last [[Uniseq]]"),
        file("work/2026_12_01.md", "- after [[Uniseq]]"),
        file("diary/2025_11_20.md", "- private [[Uniseq]]"),
    ]);
    let request = NoteQuery {
        strict: true,
        ..comparison()
    };
    let index = Lexical::default();
    let result = indexed(&cache, request, &index);
    assert!(result.strict);
    assert_eq!(result.periods, novembers());
    assert_eq!(
        days(&result),
        ["2025_11_01", "2025_11_30", "2026_11_01", "2026_11_30"]
    );

    let run = |mode, sent: &[NoteLocator]| {
        explore::run(
            &cache,
            &index,
            Exploration {
                near: Some("2026-05-04".parse().unwrap()),
                mode,
                periods: &result.periods,
                sent,
                keywords: "Uniseq",
                source: (mode != ExploreMode::Search).then_some(0),
            },
        )
    };
    let sent = [result
        .notes
        .iter()
        .find(|n| n.text.contains("first"))
        .unwrap()
        .locator
        .clone()];
    for mode in [
        ExploreMode::Search,
        ExploreMode::Links,
        ExploreMode::Timeline,
    ] {
        let more = run(mode, &sent);
        assert_eq!(
            days(&more),
            ["2025_11_30", "2026_11_01", "2026_11_30"],
            "{mode:?}"
        );
    }
    assert_eq!(days(&run(ExploreMode::Read, &sent)), ["2025_11_01"]);
    let gap = retrieve(&cache, NoteQuery::keywords("gapword"))
        .notes
        .remove(0)
        .locator;
    for mode in [ExploreMode::Links, ExploreMode::Timeline, ExploreMode::Read] {
        let invalid = run(mode, std::slice::from_ref(&gap));
        assert!(invalid.needs_target && invalid.notes.is_empty(), "{mode:?}");
    }
}

#[test]
fn aggregate_counts_each_period_before_sampling_and_each_link_once_per_outline() {
    let total = MAX_EXAMPLES + 7;
    let busy = "- 출시 [[Uniseq/Search]]\n  - 배포 [[Uniseq/Search]]\n".repeat(total);
    let cache = WorkspaceCache::from_pages([
        file("pages/Uniseq.md", "- project"),
        file("pages/Uniseq___Search.md", "- child"),
        file("work/2025_11_15.md", "- 초안 [[Uniseq]] #Uniseq\n- 회고"),
        file("work/2025_12_01.md", "- 회고 [[Uniseq/Search]]"),
        file("work/2026_11_23.md", &busy),
        file("diary/2026_11_01.md", "- 출시 [[Uniseq]]"),
    ]);
    let count = |page| {
        retrieve(
            &cache,
            NoteQuery {
                mode: SearchMode::Aggregate,
                periods: novembers().to_vec(),
                page,
                ..Default::default()
            },
        )
    };
    let result = count(None);
    assert!(result.strict && result.truncated);
    assert!(result.notes.len() <= MAX_EXAMPLES);
    let parent = PageId::new(["Uniseq"]).unwrap();
    let child = PageId::new(["Uniseq", "Search"]).unwrap();
    let [(first_date, first), (second_date, second)] = result.aggregates.as_slice() else {
        panic!("expected counts for both Novembers");
    };
    assert_eq!([*first_date, *second_date], novembers().map(Some));
    assert_eq!((first.total, first.untagged), (2, 1));
    assert_eq!(first.topics, [(parent.clone(), 1)]);
    assert_eq!((second.total, second.untagged), (total, 0));
    assert_eq!(second.topics, [(child.clone(), total)]);
    // The parent includes the child. The child alone has an explicit zero
    // for the earlier November, even with a December reference just outside.
    for (page, first) in [(parent, 1), (child, 0)] {
        let scoped = count(Some(page));
        let counts: Vec<_> = scoped
            .aggregates
            .iter()
            .map(|(_, stats)| stats.total)
            .collect();
        assert_eq!(counts, [first, total]);
    }
}

#[test]
fn overlapping_periods_count_each_outline_per_range_but_send_it_once() {
    let cache = WorkspaceCache::from_pages([
        file("work/2026_11_01.md", "- first"),
        file("work/2026_11_15.md", "- both [[Atlas]]"),
        file("work/2026_11_30.md", "- last"),
        file("work/2026_12_01.md", "- outside"),
    ]);
    let (first, last) = novembers()[1];
    let shared = NaiveDate::from_ymd_opt(2026, 11, 15).unwrap();
    let result = retrieve(
        &cache,
        NoteQuery {
            mode: SearchMode::Aggregate,
            periods: vec![(first, shared), (shared, last)],
            ..Default::default()
        },
    );
    assert_eq!(result.aggregates.len(), 2);
    for (_, counts) in &result.aggregates {
        assert_eq!((counts.total, counts.untagged), (2, 1));
        assert_eq!(counts.topics, [(PageId::new(["Atlas"]).unwrap(), 1)]);
    }
    assert_eq!(days(&result), ["2026_11_01", "2026_11_15", "2026_11_30"]);
    assert!(!result.truncated);
}

#[test]
fn a_tagless_follow_up_cannot_silently_count_the_entire_workspace() {
    let cache = WorkspaceCache::from_pages([
        file("work/2025_11_01.md", "- pivot\n- milestone [[Uniseq]]"),
        file(
            "work/2025_11_02.md",
            "- progress [[Uniseq/Search]]\n- unrelated [[Other]]",
        ),
    ]);
    let count_after = |keyword| {
        let anchor = retrieve(&cache, NoteQuery::keywords(keyword))
            .notes
            .remove(0)
            .locator;
        retrieve(
            &cache,
            NoteQuery {
                mode: SearchMode::Aggregate,
                follow_up: FollowUp::After,
                anchor: Some(&anchor),
                ..Default::default()
            },
        )
    };
    let unknown = count_after("pivot");
    assert!(unknown.needs_target && unknown.notes.is_empty() && unknown.aggregates.is_empty());
    let scoped = count_after("milestone");
    assert!(!scoped.needs_target);
    assert_eq!(scoped.aggregates[0].1.total, 1);
    assert!(scoped.notes[0].text.contains("progress"));
}

#[test]
fn an_untagged_timeline_keeps_early_evidence_and_can_refocus_on_one_date() {
    let cache = WorkspaceCache::from_pages((1..=24).map(|day| {
        file(
            &format!("work/2025_12_{day:02}.md"),
            "- Uniseq retrospective",
        )
    }));
    let result = retrieve(&cache, comparison());
    assert_eq!(result.notes.len(), 24);
    let focus = explore::run(
        &cache,
        &Lexical::default(),
        Exploration {
            mode: ExploreMode::Search,
            keywords: "Uniseq",
            near: Some("2025-12-04".parse().unwrap()),
            periods: &[],
            source: None,
            sent: &[],
        },
    );
    assert!(focus.truncated);
    assert_eq!(
        focus.notes[0].locator.page_id.leaf_name().as_str(),
        "2025_12_04"
    );
}

#[test]
fn a_focused_lookup_does_not_expand_a_busy_tag_into_a_full_timeline() {
    let cache = WorkspaceCache::from_pages((1..=24).map(|day| {
        file(
            &format!("work/2025_12_{day:02}.md"),
            if day == 8 {
                "- needle [[Project]]"
            } else {
                "- note [[Project]]"
            },
        )
    }));
    let result = retrieve(&cache, NoteQuery::keywords("needle"));
    assert_eq!(days(&result), ["2025_12_07", "2025_12_08", "2025_12_09"]);
}
