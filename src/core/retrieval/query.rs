use chrono::{Datelike, Days, Months, NaiveDate};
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
    pub whole_page: bool,
    pub linked_only: bool,
    pub project: bool,
    pub past: bool,
    pub timeline: bool,
    pub follow_up: Option<FollowUp>,
    pub period: Option<(NaiveDate, NaiveDate)>,
    pub aggregate: bool,
    pub allow_same_day_context: bool,
    pub invalid_date: bool,
}

static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9]{4}[-_][0-9]{2}[-_][0-9]{2}").unwrap());

static KOREAN_DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:(\d{4})년\s*)?([0-9]{1,2})월\s*([0-9]{1,2})일").unwrap());
static MONTH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:(\d{4})년\s*)?([0-9]{1,2})월").unwrap());
static LAST_N: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:최근|지난|last|past)\s*([0-9]{1,4})\s*(개월|일|주|days?|weeks?|months?)")
        .unwrap()
});
static QUARTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:([0-9]{4})(?:년)?\s*)?(?:q([1-4])\b|([1-4])분기)").unwrap());

fn normalize_dates(text: &str, today: NaiveDate) -> String {
    KOREAN_DATE
        .replace_all(text, |m: &regex::Captures| {
            let year = m
                .get(1)
                .map_or(today.year(), |v| v.as_str().parse().unwrap_or(0));
            format!("{year:04}-{:0>2}-{:0>2}", &m[2], &m[3])
        })
        .into_owned()
}

fn period(input: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let mut dates = DATE.find_iter(input);
    let parse = |s: &str| NaiveDate::parse_from_str(&s.replace('_', "-"), "%Y-%m-%d").ok();
    if let Some(date) = dates.next() {
        let first = parse(date.as_str())?;
        if let Some(last) = dates.next() {
            let last = parse(last.as_str())?;
            return Some((first.min(last), first.max(last)));
        }
        // "After [1], on 2026-02-08" constrains the follow-up to Feb 8.
        // Only extend a date if the directional word qualifies that date.
        let suffix = input[date.end()..].trim_start();
        let prefix = input[..date.start()].split_whitespace().next_back();
        if suffix.starts_with("이후") || prefix == Some("after") {
            return Some((first.succ_opt()?, NaiveDate::MAX));
        }
        if suffix.starts_with("이전") || prefix == Some("before") {
            return Some((NaiveDate::MIN, first.pred_opt()?));
        }
        return Some((first, first));
    }
    let month = today.with_day(1)?;
    if let Some(m) = LAST_N.captures(input) {
        let count = m[1].parse::<u64>().ok()?.checked_sub(1)?;
        let start = match &m[2] {
            "개월" | "month" | "months" => today
                .checked_sub_months(Months::new(count as u32 + 1))?
                .succ_opt()?,
            "주" | "week" | "weeks" => today.checked_sub_days(Days::new(7 * (count + 1) - 1))?,
            _ => today.checked_sub_days(Days::new(count))?,
        };
        return Some((start, today));
    }
    let year = |m: &regex::Captures| {
        m.get(1)
            .map_or(today.year(), |s| s.as_str().parse().unwrap_or(0))
    };
    if let Some(m) = MONTH.captures(input) {
        let start = NaiveDate::from_ymd_opt(year(&m), m[2].parse().ok()?, 1)?;
        return Some((start, start.checked_add_months(Months::new(1))?.pred_opt()?));
    }
    if let Some(m) = QUARTER.captures(input) {
        let q: u32 = m.get(2).or_else(|| m.get(3))?.as_str().parse().ok()?;
        let start = NaiveDate::from_ymd_opt(year(&m), q * 3 - 2, 1)?;
        return Some((start, start.checked_add_months(Months::new(3))?.pred_opt()?));
    }
    let has = |phrases: &[&str]| phrases.iter().any(|phrase| input.contains(phrase));
    let monday =
        today.checked_sub_days(Days::new(today.weekday().num_days_from_monday() as u64))?;
    if has(&["지난주", "지난 주", "저번 주", "last week", "previous week"]) {
        return Some((monday.checked_sub_days(Days::new(7))?, monday.pred_opt()?));
    }
    if has(&["이번주", "이번 주", "this week"]) {
        return Some((monday, today));
    }
    if has(&["어제", "yesterday"]) {
        return Some((today.pred_opt()?, today.pred_opt()?));
    }
    if has(&["오늘", "today"]) {
        return Some((today, today));
    }
    let quarter = month.with_month0(month.month0() / 3 * 3)?;
    for (phrases, end, count) in [
        (
            &["지난 분기", "지난분기", "last quarter", "previous quarter"][..],
            quarter,
            3,
        ),
        (
            &[
                "지난달",
                "지난 달",
                "저번 달",
                "last month",
                "previous month",
            ][..],
            month,
            1,
        ),
        (
            &["작년", "지난해", "last year"][..],
            month.with_month(1)?,
            12,
        ),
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
        "에서는",
        "으로",
        "에서",
        "에게",
        "까지",
        "부터",
        "은",
        "는",
        "이",
        "가",
        "을",
        "를",
        "의",
        "에",
    ] {
        if let Some(base) = word.strip_suffix(suffix)
            && base.chars().count() >= 2
        {
            return base;
        }
    }
    word
}

// Ignore function words in both ordinary searches and comparisons of untagged notes.
static STOP_WORDS: LazyLock<std::collections::BTreeSet<&'static str>> = LazyLock::new(|| {
    "what the how was did and for about are is need can you why do my it this that
     어떻게 알려줘 관련 이후 이전 이후엔 이전엔 처음엔 지금 뭐가 달라졌어 어디서 나온 거야 해줘 요약해줘
     지난 지난달 분기 지난분기 이번 이번달 이번분기 저번 올해 작년 지난해 어제 오늘 지난주 이번주 최근 주간
     on in during week today yesterday past last previous quarter month year after before from to 기록 노트 보여줘 요약 내용 notes show me happened summarize
     we our us they their his her she he at of an when where which who would should have has had be been as if with there then will so were does"
        .split_whitespace().collect()
});

pub(super) fn terms(input: &str) -> Vec<String> {
    DATE.replace_all(input, " ")
        .split(|c: char| !c.is_alphanumeric())
        .map(stem)
        .filter(|w| w.chars().count() >= 2 && !STOP_WORDS.contains(w))
        .take(24)
        .map(str::to_owned)
        .collect()
}

impl Query {
    pub fn parse(input: &str, today: NaiveDate) -> Self {
        let text = normalize_dates(&input.trim().to_lowercase(), today);
        let has = |phrases: &[&str]| phrases.iter().any(|s| text.contains(s));
        let period = period(&text, today);
        let invalid_date = (period.is_none() && (MONTH.is_match(&text) || LAST_N.is_match(&text)))
            || DATE.find_iter(&text).any(|m| {
                NaiveDate::parse_from_str(&m.as_str().replace('_', "-"), "%Y-%m-%d").is_err()
            });
        let whole_page = has(&["이 페이지", "현재 페이지", "this page", "current page"]);
        let current = whole_page
            || has(&[
                "이 노트",
                "현재 노트",
                "이거랑",
                "이것과",
                "this note",
                "current note",
            ]);
        let linked_only = whole_page
            && has(&[
                "연결된",
                "연결한",
                "링크된",
                "링크한",
                "링크드",
                "백링크",
                "역링크",
                "참조한",
                "참조하는",
                "가리키는",
                "backlink",
                "back link",
                "linked ref",
                "linked to",
                "links to",
                "link to",
                "linking to",
                "references to",
                "referencing",
                "mentions of",
                "mentioning",
            ]);
        let project = has(&["이 프로젝트", "this project"]);
        let past = has(&[
            "예전",
            "과거",
            "이전",
            "earlier",
            "older",
            "previously",
            "in the past",
        ]);
        let similar =
            current && !linked_only && has(&["비슷", "유사", "관련", "similar", "related"]);
        let timeline = has(&[
            "처음",
            "달라",
            "변했",
            "바뀌어 왔",
            "변화",
            "그때랑",
            "비교",
            "compare",
            "changed",
            "timeline",
            "over time",
            "originally",
        ]);
        // Only anaphoric turns can inherit sources. A failed new search is never a follow-up.
        let reference = text.split('[').skip(1).any(|part| {
            part.split_once(']')
                .is_some_and(|(n, _)| n.parse::<usize>().is_ok())
        });
        let follow_up = if current {
            None
        } else if reference && has(&["이후", "뒤", "after", "since"]) {
            Some(FollowUp::After)
        } else if reference && has(&["이전", "before"]) {
            Some(FollowUp::Before)
        } else if reference {
            Some(FollowUp::Related)
        } else if [
            "그 결정 이후",
            "그 이후",
            "그 뒤",
            "그다음",
            "그 다음",
            "그 후",
            "이후엔",
            "그때부터",
            "after that",
            "what happened after that",
            "what happened next",
            "and then",
            "since then",
        ]
        .iter()
        .any(|s| text.starts_with(s))
        {
            Some(FollowUp::After)
        } else if [
            "그 결정 이전",
            "그 이전",
            "그 전",
            "그전",
            "이전엔",
            "before that",
            "what happened before that",
        ]
        .iter()
        .any(|s| text.starts_with(s))
        {
            Some(FollowUp::Before)
        } else if has(&[
            "그때랑 지금",
            "그 결정의",
            "그 결정은",
            "그 주제",
            "that decision",
            "that topic",
        ]) {
            Some(FollowUp::Related)
        } else {
            None
        };
        let aggregate = (period.is_some()
            || linked_only
            || matches!(follow_up, Some(FollowUp::After | FollowUp::Before)))
            && has(&[
                "반복",
                "자주",
                "빈도",
                "몇 번",
                "몇번",
                "몇 개",
                "몇개",
                "how many",
                "times did",
                "순위",
                "recurring",
                "most often",
                "most frequent",
                "repeated",
                "how often",
            ]);
        let no_month = MONTH.replace_all(&text, " ");
        let no_quarter = QUARTER.replace_all(&no_month, " ");
        let no_range = LAST_N.replace_all(&no_quarter, " ");
        let mut terms = terms(&no_range);
        if aggregate {
            terms.retain(|t| {
                !matches!(
                    t.as_str(),
                    "내내"
                        | "반복된"
                        | "반복"
                        | "자주"
                        | "가장"
                        | "고민한"
                        | "주제"
                        | "뭐야"
                        | "순위"
                        | "빈도"
                        | "언급한"
                        | "언급했어"
                        | "했어"
                        | "썼어"
                        | "most"
                        | "frequent"
                        | "often"
                        | "recurring"
                        | "topics"
                        | "repeated"
                        | "many"
                        | "times"
                        | "mention"
                        | "write"
                        | "mentioned"
                        | "topic"
                        | "were"
                        | "which"
                        | "across"
                )
            });
        }
        let mut seen = std::collections::BTreeSet::new();
        terms.retain(|w| seen.insert(w.clone()));
        if project {
            terms.retain(|w| w != "프로젝트" && w != "project");
        }
        Self {
            terms,
            current,
            whole_page,
            linked_only,
            project,
            past,
            similar,
            timeline,
            follow_up,
            period,
            aggregate,
            allow_same_day_context: period.is_none()
                && !has(&[
                    "strictly",
                    "only",
                    "exclude",
                    "다음 날",
                    "다음날",
                    "제외",
                    "이후만",
                    "이전만",
                    "기록만",
                ]),
            invalid_date,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_boundaries_include_leap_days_and_cross_years() {
        let d = |s: &str| s.parse::<NaiveDate>().unwrap();
        assert_eq!(
            period("last month", d("2024-03-31")),
            Some((d("2024-02-01"), d("2024-02-29")))
        );
        assert_eq!(
            period("지난 분기", d("2026-01-01")),
            Some((d("2025-10-01"), d("2025-12-31")))
        );
        assert_eq!(
            period("2026_04_30 ~ 2026-05-03", d("2026-12-01")),
            Some((d("2026-04-30"), d("2026-05-03")))
        );
    }
}
