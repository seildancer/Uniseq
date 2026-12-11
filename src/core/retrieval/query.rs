use chrono::{Datelike, Months, NaiveDate};
use regex::Regex;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FollowUp {
    Before,
    After,
    Related,
}

#[derive(Debug)]
pub(super) struct Query {
    pub terms: Vec<String>,
    pub current: bool,
    pub similar: bool,
    pub timeline: bool,
    pub follow_up: Option<FollowUp>,
    pub period: Option<(NaiveDate, NaiveDate)>,
    pub aggregate: bool,
}

static DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9]{4}[-_][0-9]{2}[-_][0-9]{2}").unwrap()
});

fn period(input: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let mut dates = DATE.find_iter(input).filter_map(|m| {
        NaiveDate::parse_from_str(&m.as_str().replace('_', "-"), "%Y-%m-%d").ok()
    });
    if let Some(first) = dates.next() {
        if let Some(last) = dates.next() {
            return Some((first.min(last), first.max(last)));
        }
        if input.contains("이후") || input.contains("after ") {
            return Some((first.succ_opt()?, NaiveDate::MAX));
        }
        if input.contains("이전") || input.contains("before ") {
            return Some((NaiveDate::MIN, first.pred_opt()?));
        }
        return Some((first, first));
    }
    let month = today.with_day(1)?;
    let quarter = month.with_month0(month.month0() / 3 * 3)?;
    for (phrases, end, count) in [
        (&["지난 분기", "지난분기", "last quarter", "previous quarter"][..], quarter, 3),
        (&["지난달", "지난 달", "저번 달", "last month", "previous month"][..], month, 1),
        (&["작년", "지난해", "last year"][..], month.with_month(1)?, 12),
    ] {
        if phrases.iter().any(|s| input.contains(s)) {
            return Some((end.checked_sub_months(Months::new(count))?, end.pred_opt()?));
        }
    }
    for (phrases, start) in [
        (&["이번 분기", "이번분기", "this quarter"][..], quarter),
        (&["이번 달", "이번달", "this month"][..], month),
        (&["올해", "this year"][..], month.with_month(1)?),
    ] {
        if phrases.iter().any(|s| input.contains(s)) {
            return Some((start, today));
        }
    }
    None
}

fn stem(word: &str) -> &str {
    for suffix in [
        "에서는", "으로", "에서", "에게", "까지", "부터", "은", "는", "이", "가", "을", "를", "의", "에",
    ] {
        if let Some(base) = word.strip_suffix(suffix)
            && base.chars().count() >= 2
        {
            return base;
        }
    }
    word
}

fn terms(input: &str) -> Vec<String> {
    DATE.replace_all(input, " ")
        .split(|c: char| !c.is_alphanumeric())
        .map(stem)
        .filter(|w| {
            w.chars().count() >= 2 && !matches!(*w,
                "what" | "the" | "how" | "was" | "did" | "and" | "for" | "about" | "are"
                | "is" | "can" | "you" | "why" | "do" | "my" | "it" | "this" | "that"
                | "어떻게" | "알려줘" | "관련" | "이후" | "이전" | "처음엔" | "지금" | "뭐가"
                | "달라졌어" | "어디서" | "나온" | "거야" | "해줘" | "요약해줘"
                | "지난" | "지난달" | "분기" | "지난분기" | "이번" | "이번달" | "이번분기"
                | "저번" | "올해" | "작년" | "지난해" | "last" | "previous" | "quarter"
                | "month" | "year" | "after" | "before" | "from" | "to" | "기록" | "노트"
            )
        })
        .take(24)
        .map(str::to_owned)
        .collect()
}

impl Query {
    pub fn parse(input: &str, today: NaiveDate) -> Self {
        let text = input.trim().to_lowercase();
        let has = |phrases: &[&str]| phrases.iter().any(|s| text.contains(s));
        let period = period(&text, today);
        let current = has(&["이 노트", "이 페이지", "현재 노트", "현재 페이지", "이거랑", "이것과",
            "this note", "this page", "current note", "current page"]);
        let similar = current && has(&["비슷", "유사", "관련", "similar", "related"]);
        let timeline = has(&["처음", "달라", "변했", "바뀌", "변화", "그때랑", "비교",
            "compare", "changed", "timeline", "over time", "originally"]);
        let aggregate = period.is_some() && has(&["반복", "자주", "빈도", "몇 번", "순위",
            "recurring", "most often", "most frequent", "repeated", "how often"]);
        // Only anaphoric turns can inherit sources. A failed new search is never a follow-up.
        let follow_up = if current || period.is_some() {
            None
        } else if ["그 결정 이후", "그 이후", "그 뒤", "그다음", "그 다음", "그 후", "이후엔", "그때부터",
            "after that", "what happened after", "what happened next", "and then", "since then"]
            .iter().any(|s| text.starts_with(s)) {
            Some(FollowUp::After)
        } else if ["그 결정 이전", "그 이전", "그 전", "그전", "이전엔", "before that", "what happened before"]
            .iter().any(|s| text.starts_with(s)) {
            Some(FollowUp::Before)
        } else if has(&["그때랑 지금", "그 결정의", "그 결정은", "그 주제", "that decision", "that topic"]) {
            Some(FollowUp::Related)
        } else {
            None
        };
        let mut terms = terms(&text);
        if has(&["이 프로젝트", "this project"]) {
            terms.retain(|w| w != "프로젝트" && w != "project");
        }
        Self { terms, current, similar, timeline, follow_up, period, aggregate }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_boundaries_include_leap_days_and_cross_years() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        assert_eq!(period("last month", d("2024-03-31")), Some((d("2024-02-01"), d("2024-02-29"))));
        assert_eq!(period("지난 분기", d("2026-01-01")), Some((d("2025-10-01"), d("2025-12-31"))));
        assert_eq!(period("2026_04_30 ~ 2026-05-03", d("2026-12-01")), Some((d("2026-04-30"), d("2026-05-03"))));
    }
}
