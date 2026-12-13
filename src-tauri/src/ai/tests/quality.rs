//! Compare reference searches with frozen model calls using production chat dispatch.
//! Only synthetic files and the loopback test server are used. No credentials required.
use super::*;
use std::collections::BTreeMap;
use uniseq_backend::{NoteQuery, PageId};

#[tokio::test]
async fn fixed_search_quality() {
    evaluate(false).await;
}

#[tokio::test]
#[ignore = "Stress the same questions with 600 more outlines on recurring topics"]
async fn crowded_search_quality() {
    evaluate(true).await;
}

fn reference(case: &Value) -> Value {
    let mut args = json!({
        "keywords":[],"alternatives":[],"periods":[],"strict":false,
        "page":"","relation":"independent","source":0
    });
    args.as_object_mut()
        .unwrap()
        .extend(case["args"].as_object().unwrap().clone());
    json!([{"name":ai_tools::FIND,"args":args}])
}

fn add_noise(data: &mut Value) {
    // Earlier routine activity cannot change either November's ground truth.
    let topics = [
        "캡처 버튼 [[Uniseq/Editor]]",
        "패널 색 [[Uniseq/AI Chat]]",
        "출처 아이콘 [[Uniseq/AI Chat/Retrieval]]",
        "메뉴 정렬 [[Uniseq/AI Chat/Memory]]",
        "충돌 알림 [[Uniseq/Sync]]",
        "일정 카드 [[Atlas]]",
    ];
    let start = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let rows = data["notes"].as_array_mut().unwrap();
    for i in 0..300 {
        let day = start + chrono::Days::new(i);
        let path = format!("log/{}.md", day.format("%Y_%m_%d"));
        let topic = topics[i as usize % topics.len()];
        rows.push(json!([
            format!("ui{i}"),
            path,
            format!("레이아웃 점검 {i}. {topic}")
        ]));
        rows.push(json!([
            format!("life{i}"),
            path,
            format!("산책 {i}회차. 내일은 자전거.")
        ]));
    }
}

fn read_totals(requests: &[Value]) -> Vec<usize> {
    let mut totals = Vec::<usize>::new();
    for body in requests.iter().skip(1) {
        let item = body["input"].as_array().unwrap().last().unwrap();
        let output: Value = serde_json::from_str(item["output"].as_str().unwrap()).unwrap();
        assert!(!output.to_string().contains("PRIVATE_CANARY"));
        if let Some(text) = output["workspace_excerpts"].as_str() {
            totals.extend(text.lines().filter_map(|line| {
                line.split_once(" outlines,")?
                    .0
                    .split_whitespace()
                    .last()?
                    .parse::<usize>()
                    .ok()
            }));
        }
    }
    totals
}

fn message(role: &str, text: &str) -> crate::AiChatMessageDto {
    crate::AiChatMessageDto {
        role: role.into(),
        content: text.into(),
        sources: vec![],
        references: None,
    }
}

fn persist(
    req: &ChatRequest<'_>,
    id: &str,
    reply: &str,
    selection: crate::ai_memory::Selection,
) -> bool {
    let mut chat = crate::PersistedAiChatSession::empty(false);
    chat.session_id = id.into();
    chat.messages = req.messages.to_vec();
    let i = chat.messages.len();
    chat.messages
        .extend([message("user", req.question), message("assistant", reply)]);
    chat.user_turn_count = i / 2 + 1;
    crate::ai_memory::capture(&mut chat, i, selection);
    crate::write_ai_chat_session(req.root, &chat).unwrap();
    !crate::read_ai_chat_session(req.root, id)
        .unwrap()
        .memories
        .is_empty()
}

async fn evaluate(crowded: bool) {
    let recorded: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/ai-chat-calls.json"
    ))
    .unwrap();
    let mut data: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/ai-chat-quality.json"
    ))
    .unwrap();
    if crowded {
        add_noise(&mut data);
    }
    let root = crate::unique_temp_dir("chat-quality");
    let mut files = BTreeMap::<_, String>::new();
    let mut ids = BTreeMap::new();
    for row in data["notes"].as_array().unwrap() {
        let path = row[1].as_str().unwrap();
        let file = files.entry(path).or_default();
        let page = PageId::from_workspace_path(path).unwrap();
        ids.insert((page, file.len()), row[0].as_str().unwrap());
        file.push_str(&format!("- {}\n", row[2].as_str().unwrap()));
    }
    for (path, text) in files {
        crate::write_workspace_file(&root, path, &text);
    }
    let session = WorkspaceSession::open(&root).unwrap();
    let reader = session.search_reader();
    let source_id = |s: &ai_context::Source| {
        let loc = s.locator().unwrap();
        ids[&(loc.page_id, loc.offset)]
    };

    for case in data["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let mut req = request(&root, case["q"].as_str().unwrap());
        let mut history = Vec::new();
        if let Some(prior) = case["prior"].as_array() {
            // Seed only the cited outline in the synthetic history, outside the measured chat.
            let all = reader.retrieve_notes(NoteQuery::keywords("Auto"));
            let mut anchor = all
                .notes
                .iter()
                .map(|n| ai_context::Source::from_note(1, n))
                .find(|s| prior[2] == source_id(s))
                .unwrap();
            anchor.cited = true;
            history.push(message("user", prior[0].as_str().unwrap()));
            let mut previous = message("assistant", prior[1].as_str().unwrap());
            previous.sources.push(anchor);
            history.push(previous);
            req.messages = &history;
        }

        let mut runs = vec![("recorded", recorded["calls"][id].clone())];
        if case["expect"] == ai_tools::FIND {
            runs.push(("reference", reference(case)));
        }
        for (kind, actions) in runs {
            let mut turn = ai_tools::Turn::new(reader.clone());
            let actions = actions.as_array().unwrap();
            let mut wires: Vec<_> = actions
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    call(
                        &format!("c{i}"),
                        a["name"].as_str().unwrap(),
                        a["args"].clone(),
                    )
                })
                .collect();
            if !actions
                .last()
                .is_some_and(|a| a["name"] == ai_tools::REMEMBER)
            {
                wires.push(complete("done"));
            }
            let (reply, requests) = run(&req, &mut turn, wires).await;
            let totals = read_totals(&requests);
            let saved = turn
                .selection
                .is_some_and(|selection| persist(&req, id, &reply.text, selection));
            let recalled = saved
                && crate::ai_memory::Recall::load(&root, "피타고라스 정리 증명")
                    .unwrap()
                    .initial
                    .contains(req.question);
            let found: Vec<_> = turn.prepared.sources.iter().map(source_id).collect();
            assert!(!found.contains(&"private"));
            let needed = case["required"].as_array().map_or(&[][..], Vec::as_slice);
            let hits = needed
                .iter()
                .filter(|v| found.contains(&v.as_str().unwrap()))
                .count();
            let result = json!({
                "id":id,"run":kind,"crowded":crowded,"found":found,"hits":hits,
                "required":needed.len(),"totals":totals,"requests":requests.len(),
                "saved":saved,"recalled":recalled
            });
            println!("QUALITY {result}");
            // Frozen mistakes are observations, never assertions of desired behaviour.
            if kind == "reference" {
                if !case["totals"].is_null() {
                    assert_eq!(result["totals"], case["totals"]);
                }
                if !crowded || case["exact"] == true {
                    assert_eq!(hits, needed.len(), "{result}");
                }
                if case["exact"] == true {
                    assert_eq!(found.len(), needed.len(), "{result}");
                }
            }
        }
    }
    drop(reader);
    drop(session);
    std::fs::remove_dir_all(root).unwrap();
}
