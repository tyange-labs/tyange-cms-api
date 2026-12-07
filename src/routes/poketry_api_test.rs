use poem::{http::StatusCode, test::TestClient};
use poem_openapi::OpenApiService;
use serde_json::{json, Value};

use crate::poketry_api::PoketryApi;

async fn analyze(names: Value) -> (StatusCode, String) {
    post(json!({ "names": names })).await
}

async fn post(body: Value) -> (StatusCode, String) {
    let cli = TestClient::new(OpenApiService::new(PoketryApi, "test", "1.0"));
    let resp = cli.post("/poketry/analyze").body_json(&body).send().await;
    let status = resp.0.status();
    let body = resp.0.into_body().into_string().await.unwrap();
    (status, body)
}

#[tokio::test]
async fn five_members_get_a_slot_plan() {
    let (status, body) = analyze(json!(["메가니움", "이상해꽃", "리자몽", "파이어로", "갸라도스"])).await;
    assert_eq!(status, StatusCode::OK);

    let data = &serde_json::from_str::<Value>(&body).unwrap()["data"];
    assert_eq!(data["team"].as_array().unwrap().len(), 5);
    assert_eq!(data["team"][0]["types"], json!(["풀"]));
    assert_eq!(data["weaknesses"].as_array().unwrap().len(), 18);

    let slots = data["plan"]["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 1);
    assert!(!slots[0]["picks"].as_array().unwrap().is_empty());
    assert_eq!(slots[0]["covers"], json!(["전기", "바위"]));
    assert_eq!(slots[0]["spot_increase_if_removed"], json!(1));
    assert_eq!(data["fixes"], json!([]));
}

#[tokio::test]
async fn six_members_get_fixes_per_weak_type() {
    let (status, body) = analyze(json!([
        "메가니움", "이상해꽃", "리자몽", "파이어로", "갸라도스", "마기라스"
    ]))
    .await;
    assert_eq!(status, StatusCode::OK);

    let data = &serde_json::from_str::<Value>(&body).unwrap()["data"];
    assert!(data.get("plan").map_or(true, Value::is_null));

    let weak_spots: Vec<&str> = data["weak_spots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
        .collect();
    let fix_types: Vec<&str> = data["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["weak_type"].as_str().unwrap())
        .collect();
    assert!(!weak_spots.is_empty());
    assert_eq!(fix_types, weak_spots);
}

#[tokio::test]
async fn unknown_name_is_rejected() {
    let (status, body) = analyze(json!(["없는몬"])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("없는몬"));
}

#[tokio::test]
async fn empty_or_too_many_members_are_rejected() {
    let (status, _) = analyze(json!([])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = analyze(json!(vec!["리자몽"; 7])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

fn data(body: &str) -> Value {
    serde_json::from_str::<Value>(body).unwrap()["data"].clone()
}

#[tokio::test]
async fn ids_give_the_same_result_as_names() {
    let (_, by_names) = analyze(json!(["리자몽", "가디안", "루카리오"])).await;
    let ids: Vec<Value> = data(&by_names)["team"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].clone())
        .collect();

    let (status, by_ids) = post(json!({ "ids": ids })).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data(&by_ids), data(&by_names));
}

#[tokio::test]
async fn unknown_id_is_rejected() {
    let (status, body) = post(json!({ "ids": [6, 999999] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("999999"));
}

#[tokio::test]
async fn names_and_ids_must_not_be_sent_together_or_both_missing() {
    let (status, _) = post(json!({ "names": ["리자몽"], "ids": [6] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = post(json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_same_pokemon_twice_is_rejected() {
    let (status, body) = analyze(json!(["리자몽", "가디안", "리자몽"])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("'리자몽' 이(가) 두 번 들어 있습니다."));

    let (status, _) = post(json!({ "ids": [6, 6] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn limit_caps_each_group() {
    let (status, body) = post(json!({ "names": ["리자몽"], "limit": 1 })).await;
    assert_eq!(status, StatusCode::OK);
    for slot in data(&body)["plan"]["slots"].as_array().unwrap() {
        assert_eq!(slot["picks"].as_array().unwrap().len(), 1);
    }

    let six = json!(["리자몽", "가디안", "루카리오", "갸라도스", "마기라스", "님피아"]);
    let (_, default_body) = analyze(six.clone()).await;
    let (_, small_body) = post(json!({ "names": six, "limit": 2 })).await;
    let default_fixes = data(&default_body)["fixes"].as_array().unwrap().clone();
    let small_fixes = data(&small_body)["fixes"].as_array().unwrap().clone();
    assert_eq!(default_fixes.len(), small_fixes.len());
    for (d, s) in default_fixes.iter().zip(&small_fixes) {
        let d = d["swaps"].as_array().unwrap();
        let s = s["swaps"].as_array().unwrap();
        assert!(d.len() <= 10);
        assert_eq!(s.len(), d.len().min(2));
        assert_eq!(s[..], d[..s.len()]);
    }
}

#[tokio::test]
async fn limit_out_of_range_is_rejected() {
    for limit in [0, 51] {
        let (status, _) = post(json!({ "names": ["리자몽"], "limit": limit })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "limit {limit}");
    }
}

async fn get(path: &str) -> (StatusCode, Option<String>, Value) {
    let cli = TestClient::new(OpenApiService::new(PoketryApi, "test", "1.0"));
    let resp = cli.get(path).send().await;
    let status = resp.0.status();
    let cache = resp
        .0
        .headers()
        .get("cache-control")
        .map(|v| v.to_str().unwrap().to_string());
    let body = resp.0.into_body().into_string().await.unwrap();
    (status, cache, data(&body))
}

#[tokio::test]
async fn pokedex_lists_every_pokemon_with_a_long_cache() {
    let (status, cache, data) = get("/poketry/pokedex").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache.as_deref(), Some("public, max-age=86400"));

    let pokemon = data["pokemon"].as_array().unwrap();
    assert_eq!(pokemon.len(), poketry::pokedex().len());
    let charizard = pokemon.iter().find(|p| p["id"] == json!(6)).unwrap();
    assert_eq!(charizard["species_id"], json!(6));
    assert_eq!(charizard["name"], json!("리자몽"));
    assert_eq!(charizard["types"], json!(["불꽃", "비행"]));
    assert!(charizard["capture_rate"].is_u64());
    let mega_x = pokemon.iter().find(|p| p["id"] == json!(10034)).unwrap();
    assert_eq!(mega_x["species_id"], json!(6));
}

#[tokio::test]
async fn evolutions_are_nested_trees_with_a_long_cache() {
    let (status, cache, data) = get("/poketry/evolutions").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cache.as_deref(), Some("public, max-age=86400"));

    let chains = data["chains"].as_array().unwrap();
    assert_eq!(chains.len(), poketry::evolutions().len());
    let charmander = chains.iter().find(|c| c["species_id"] == json!(4)).unwrap();
    assert_eq!(charmander["in_dex"], json!(true));
    assert_eq!(charmander["evolves_to"][0]["species_id"], json!(5));
    assert_eq!(charmander["evolves_to"][0]["evolves_to"][0]["species_id"], json!(6));
    assert_eq!(
        charmander["evolves_to"][0]["evolves_to"][0]["evolves_to"],
        json!([])
    );
    let eevee = chains.iter().find(|c| c["species_id"] == json!(133)).unwrap();
    assert_eq!(eevee["evolves_to"].as_array().unwrap().len(), 8);
}

#[test]
fn spec_describes_the_recursive_evolution_schema() {
    let spec: Value =
        serde_json::from_str(&OpenApiService::new(PoketryApi, "test", "1.0").spec()).unwrap();
    let paths = spec["paths"].as_object().unwrap();
    assert!(paths.contains_key("/poketry/pokedex"));
    assert!(paths.contains_key("/poketry/evolutions"));
    let item = &spec["components"]["schemas"]["EvolutionItem"];
    assert_eq!(
        item["properties"]["evolves_to"]["items"]["$ref"],
        json!("#/components/schemas/EvolutionItem")
    );
}


#[tokio::test]
async fn member_swaps_are_only_for_full_teams() {
    let (_, body) = analyze(json!(["리자몽", "가디안"])).await;
    assert_eq!(data(&body)["member_swaps"], json!([]));
}

#[tokio::test]
async fn a_team_without_weak_spots_still_gets_swaps_that_raise_the_score() {
    let team = json!(["차오꿀", "메가장크로다일", "늪짱이", "에몽가", "메가다부니", "무장조"]);
    let (status, body) = post(json!({ "names": team, "limit": 3 })).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    assert_eq!(data["weak_spots"], json!([]));
    let score = data["score"].as_i64().unwrap();

    let members = data["member_swaps"].as_array().unwrap();
    assert!(!members.is_empty(), "구멍이 없어도 점수가 오르는 교체는 있다");
    let mut previous = i64::MAX;
    for m in members {
        let options = m["options"].as_array().unwrap();
        assert!(!options.is_empty() && options.len() <= 3);
        for o in options {
            assert_eq!(o["spot_count"], json!(0), "구멍을 늘리면 안 된다: {o:?}");
            assert!(o["score"].as_i64().unwrap() > score, "점수가 오르는 교체만: {o:?}");
            assert_eq!(o["fills"], json!([]));
        }
        let best = options[0]["score"].as_i64().unwrap();
        assert!(best <= previous, "팀원 순서는 각자 최선 점수 순");
        previous = best;
    }
}

#[tokio::test]
async fn six_members_get_type_combo_options_grouped_by_who_leaves() {
    let team = json!(["메가니움", "이상해꽃", "리자몽", "파이어로", "갸라도스", "마기라스"]);
    let (status, body) = post(json!({ "names": team, "limit": 3 })).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    let spots: Vec<Value> = data["weak_spots"].as_array().unwrap().clone();
    assert_eq!(
        spots,
        ["전기", "바위"].map(|t| json!(t))
    );

    let members = data["member_swaps"].as_array().unwrap();
    assert!(members.len() > 1, "{members:?}");
    assert_eq!(members[0]["remove"]["name"], json!("리자몽"));
    let best = &members[0]["options"][0];
    assert_eq!(best["types"], json!(["노말", "페어리"]));
    assert_eq!(best["spot_count"], json!(0));
    assert_eq!(best["fills"], json!(["전기", "바위"]));
    let names: Vec<&str> = best["pokemon"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"푸린") && names.contains(&"푸크린"), "{names:?}");

    let mut seen_members = std::collections::HashSet::new();
    let mut previous_best = (0, i64::MAX);
    for m in members {
        assert!(seen_members.insert(m["remove"]["id"].as_u64().unwrap()), "팀원이 두 번 나옴");
        let options = m["options"].as_array().unwrap();
        assert!(!options.is_empty() && options.len() <= 3);
        let first = (options[0]["spot_count"].as_u64().unwrap(), options[0]["score"].as_i64().unwrap());
        assert!(first.0 > previous_best.0 || (first.0 == previous_best.0 && first.1 <= previous_best.1));
        previous_best = first;

        let mut seen_combos = std::collections::HashSet::new();
        let mut previous = (0, i64::MAX);
        for o in options {
            assert!(seen_combos.insert(o["types"].to_string()), "같은 조합이 두 번 나옴");
            let rank = (o["spot_count"].as_u64().unwrap(), o["score"].as_i64().unwrap());
            assert!(rank.0 > previous.0 || (rank.0 == previous.0 && rank.1 <= previous.1));
            previous = rank;

            let spot_count = rank.0 as usize;
            assert!(spot_count < spots.len());
            let fills = o["fills"].as_array().unwrap();
            let opens = o["opens"].as_array().unwrap();
            assert!(!fills.is_empty() && fills.iter().all(|t| spots.contains(t)));
            assert!(opens.iter().all(|t| !spots.contains(t)));
            assert_eq!(spot_count, spots.len() - fills.len() + opens.len());

            let mut combo: Vec<&Value> = o["types"].as_array().unwrap().iter().collect();
            combo.sort_by_key(|t| t.to_string());
            for p in o["pokemon"].as_array().unwrap() {
                let mut types: Vec<&Value> = p["types"].as_array().unwrap().iter().collect();
                types.sort_by_key(|t| t.to_string());
                assert_eq!(types, combo, "{p}");
            }
        }
    }
}

#[tokio::test]
async fn analysis_includes_offense_with_up_to_four_moves_per_member() {
    let (status, body) = analyze(json!(["리자몽", "가디안", "루카리오"])).await;
    assert_eq!(status, StatusCode::OK);

    let offense = &data(&body)["offense"];
    let total = offense["total_weight"].as_u64().unwrap();
    assert!(total > 0);
    assert!(offense["hit_weight"].as_u64().unwrap() <= total);

    let members = offense["members"].as_array().unwrap();
    assert_eq!(members.len(), 3);
    for m in members {
        let moves = m["moves"].as_array().unwrap();
        assert!(!moves.is_empty() && moves.len() <= 4);
        assert!(moves.iter().all(|mv| mv["gain"].as_u64().unwrap() > 0));
        assert!(moves.iter().all(|mv| mv["class"] != json!("status")));
        assert!(m["hit_weight"].as_u64().unwrap() <= m["total_weight"].as_u64().unwrap());
    }
    // 한 마리만 있을 때보다 셋이 모이면 더 많이 친다.
    let (_, one) = analyze(json!(["리자몽"])).await;
    assert!(
        offense["hit_weight"].as_u64().unwrap()
            >= data(&one)["offense"]["hit_weight"].as_u64().unwrap()
    );

    let uncovered = offense["uncovered"].as_array().unwrap();
    assert!(uncovered.len() <= 6);
    let weights: Vec<u64> = uncovered
        .iter()
        .map(|u| u["weight"].as_u64().unwrap())
        .collect();
    assert!(weights.windows(2).all(|w| w[0] >= w[1]));
}

#[tokio::test]
async fn a_move_that_a_machine_teaches_reports_its_machine() {
    let (_, body) = analyze(json!(["리자몽"])).await;
    let moves = data(&body)["offense"]["members"][0]["moves"].clone();
    let moves = moves.as_array().unwrap();
    assert!(
        moves
            .iter()
            .all(|m| m["level"].is_number() || m["machine"].is_string())
    );
}

#[tokio::test]
async fn weakness_rows_carry_member_counts_for_each_type() {
    let (status, body) = analyze(json!(["리자몽", "갸라도스", "루카리오"])).await;
    assert_eq!(status, StatusCode::OK);
    let rows = data(&body)["weaknesses"].as_array().unwrap().clone();
    assert_eq!(rows.len(), 18);
    let rock = rows.iter().find(|r| r["attack_type"] == json!("바위")).unwrap();
    assert_eq!(rock["weak_count"], json!(2));
    assert_eq!(rock["weak4_count"], json!(1));
    assert_eq!(rock["resist_count"], json!(1));
    assert_eq!(rock["immune_count"], json!(0));
    let ground = rows.iter().find(|r| r["attack_type"] == json!("땅")).unwrap();
    assert_eq!(ground["immune_count"], json!(2));
    for r in &rows {
        let n = r["weak_count"].as_u64().unwrap() + r["resist_count"].as_u64().unwrap() + r["immune_count"].as_u64().unwrap();
        assert!(n <= 3);
    }
}

#[tokio::test]
async fn six_members_get_fixes_for_each_weak_type_by_weakness() {
    let team = json!(["메가니움", "이상해꽃", "리자몽", "파이어로", "갸라도스", "마기라스"]);
    let (status, body) = post(json!({ "names": team, "limit": 3 })).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    let spots = data["weak_spots"].as_array().unwrap().clone();
    let fixes = data["weak_fixes"].as_array().unwrap();
    let dangers: Vec<_> = fixes.iter().filter(|f| f["danger"] == json!(true)).collect();
    assert_eq!(dangers.len(), spots.len().min(4), "위험 타입마다 한 묶음(최대 4)");
    assert!(fixes.len() <= 4, "보완 대상은 최대 4개");
    assert!(
        fixes.iter().take(dangers.len()).all(|f| f["danger"] == json!(true)),
        "위험 타입이 먼저, 주의 타입은 그 뒤"
    );
    let team_ids: Vec<u64> = data["team"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    for f in fixes {
        let weak_members = f["weak_members"].as_array().unwrap();
        assert!(!weak_members.is_empty());
        assert!(weak_members.iter().all(|id| team_ids.contains(&id.as_u64().unwrap())));
        for m in f["members"].as_array().unwrap() {
            assert!(weak_members.contains(&m["remove"]["id"]), "빠지는 팀원은 그 타입에 약한 팀원");
            let options = m["options"].as_array().unwrap();
            assert!(!options.is_empty() && options.len() <= 3);
            for o in options {
                assert!(o["weak_after"].as_u64().unwrap() < weak_members.len() as u64);
                assert!(!o["pokemon"].as_array().unwrap().is_empty());
                assert!(o["fills"].as_array().unwrap().iter().all(|t| spots.contains(t)));
                assert!(o["opens"].as_array().unwrap().iter().all(|t| !spots.contains(t)));
            }
        }
    }
}

#[tokio::test]
async fn weak_fixes_are_only_for_full_teams() {
    let (_, body) = analyze(json!(["리자몽", "가디안"])).await;
    assert_eq!(data(&body)["weak_fixes"], json!([]));
}

#[tokio::test]
async fn a_pokemon_lists_learnable_moves_grouped_by_type() {
    let (status, cache, d) = get("/poketry/pokedex/6/moves").await;
    assert_eq!(status, StatusCode::OK);
    assert!(cache.unwrap().contains("max-age"));
    assert_eq!(d["pokemon_id"], json!(6));
    let groups = d["groups"].as_array().unwrap();
    assert!(groups.len() >= 5);
    // 자속(불꽃·비행)이 맨 앞에 온다
    assert_eq!(groups[0]["own"], json!(true));
    assert_eq!(groups[1]["own"], json!(true));
    assert!(groups[2..].iter().all(|g| g["own"] == json!(false)));
    let mut seen = std::collections::HashSet::new();
    for g in groups {
        assert!(seen.insert(g["type"].to_string()), "같은 타입이 두 번 나옴");
        let moves = g["moves"].as_array().unwrap();
        assert!(!moves.is_empty());
        assert!(moves.iter().all(|m| m["type"] == g["type"]));
        // 피해를 주는 기술이 위력 큰 순으로 먼저, 변화기는 뒤에
        let damaging: Vec<u64> = moves.iter().filter(|m| m["class"] != json!("status") && m["power"].as_u64().unwrap_or(0) > 0).map(|m| m["power"].as_u64().unwrap()).collect();
        assert_eq!(damaging.len() as u64, g["damaging"].as_u64().unwrap());
        assert!(damaging.windows(2).all(|w| w[0] >= w[1]));
        let first_status = moves.iter().position(|m| m["class"] == json!("status") || m["power"].as_u64().unwrap_or(0) == 0);
        if let Some(i) = first_status {
            assert!(moves[i..].iter().all(|m| m["class"] == json!("status") || m["power"].as_u64().unwrap_or(0) == 0));
        }
        assert!(moves.iter().all(|m| m["level"].is_number() || m["machine"].is_string()));
    }
    // 리자몽이 TM으로 배우는 불꽃펀치가 불꽃 묶음에 있다
    let fire = groups.iter().find(|g| g["type"] == json!("불꽃")).unwrap();
    assert!(fire["moves"].as_array().unwrap().iter().any(|m| m["name"] == json!("불꽃펀치") && m["machine"].is_string()));
}

#[tokio::test]
async fn learnable_moves_of_an_unknown_pokemon_are_404() {
    let cli = TestClient::new(OpenApiService::new(PoketryApi, "test", "1.0"));
    let resp = cli.get("/poketry/pokedex/999999/moves").send().await;
    assert_eq!(resp.0.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn teams_without_danger_types_still_get_fixes_for_caution_types() {
    // 위험 타입이 없는 팀: 주의 타입(약점 2명 이상 또는 4배 약점)이 대상이 된다.
    let team = json!(["메가니움", "리자몽", "리오르", "악비르", "아쿠스타", "전룡"]);
    let (status, body) = post(json!({ "names": team, "limit": 2 })).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    assert!(data["weak_spots"].as_array().unwrap().is_empty());
    let fixes = data["weak_fixes"].as_array().unwrap();
    assert!(!fixes.is_empty() && fixes.len() <= 4);
    assert!(fixes.iter().all(|f| f["danger"] == json!(false)));
}

#[tokio::test]
async fn weak_fix_options_say_which_type_resists_and_what_new_weakness_comes() {
    let team = json!(["메가니움", "리오르", "악비르", "아쿠스타", "전룡", "로즈레이드"]);
    let (status, body) = post(json!({ "names": team, "limit": 50 })).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    let bug = data["weak_fixes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["weak_type"] == json!("벌레"))
        .unwrap();
    let options = bug["members"][0]["options"].as_array().unwrap();
    for o in options {
        let resisting = o["resisting"].as_array().unwrap();
        assert!(!resisting.is_empty());
        assert!(resisting.iter().all(|t| o["types"].as_array().unwrap().contains(t)));
        assert!(o["multiplier"].as_f64().unwrap() < 1.0);
    }
    // 조합의 타입마다 배율이 따로 온다(순서는 types 와 같다).
    for o in options {
        let effects = o["effects"].as_array().unwrap();
        let types = o["types"].as_array().unwrap();
        assert_eq!(effects.len(), types.len());
        for (e, t) in effects.iter().zip(types) {
            assert_eq!(&e["type"], t);
        }
    }
    let ste_bug = options.iter().find(|o| o["types"] == json!(["벌레", "강철"])).unwrap();
    assert_eq!(ste_bug["effects"], json!([{ "type": "벌레", "multiplier": 1.0 }, { "type": "강철", "multiplier": 0.5 }]));
    // 벌레/강철은 강철만 벌레를 막고, 벌레 타입이 붙어서 불꽃에 4배가 된다.
    let steel_bug = options.iter().find(|o| o["types"] == json!(["벌레", "강철"])).unwrap();
    assert_eq!(steel_bug["resisting"], json!(["강철"]));
    assert!(steel_bug["weak_to"].as_array().unwrap().iter().any(|w| w["type"] == json!("불꽃") && w["multiplier"].as_f64() == Some(4.0)));
    // 4배 약점이 있는 조합은 같은 조건의 4배 약점 없는 조합보다 뒤에 온다.
    let pos = |types: Value| options.iter().position(|o| o["types"] == types).unwrap();
    assert!(pos(json!(["벌레", "강철"])) > pos(json!(["강철"])));
}

#[tokio::test]
async fn weakness_rows_name_which_members_are_weak_resist_or_immune() {
    let team = json!(["메가니움", "리자몽", "리오르", "악비르", "아쿠스타", "전룡"]);
    let (status, body) = post(json!({ "names": team })).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    let team_ids: Vec<u64> = data["team"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    let rows = data["weaknesses"].as_array().unwrap();
    for r in rows {
        let ids = |k: &str| r[k].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids("weak_ids").len() as u64, r["weak_count"].as_u64().unwrap());
        assert_eq!(ids("resist_ids").len() as u64, r["resist_count"].as_u64().unwrap());
        assert_eq!(ids("immune_ids").len() as u64, r["immune_count"].as_u64().unwrap());
        for id in ids("weak_ids").into_iter().chain(ids("resist_ids")).chain(ids("immune_ids")) {
            assert!(team_ids.contains(&id));
        }
    }
    // 리자몽(불꽃/비행)은 바위에 4배로 맞아서, 바위 줄의 약점 목록 맨 앞이다.
    let rock = rows.iter().find(|r| r["attack_type"] == json!("바위")).unwrap();
    let charizard = data["team"].as_array().unwrap().iter().find(|p| p["name"] == json!("리자몽")).unwrap()["id"].clone();
    assert_eq!(rock["weak_ids"][0], charizard);
    assert_eq!(rock["weak4_count"], json!(1));
    // 배율도 같이 온다: 리자몽은 바위 ×4, 위 `*_by`는 `*_ids`와 같은 순서다.
    assert_eq!(rock["weak_by"][0], json!({ "pokemon_id": charizard, "multiplier": 4.0 }));
    for r in rows {
        for (by, ids) in [("weak_by", "weak_ids"), ("resist_by", "resist_ids")] {
            let got: Vec<_> = r[by].as_array().unwrap().iter().map(|c| c["pokemon_id"].clone()).collect();
            assert_eq!(got, r[ids].as_array().unwrap().clone());
        }
    }
}

fn rows(body: &str) -> Vec<Value> {
    data(body)["weaknesses"].as_array().unwrap().clone()
}

fn covered(row: &Value) -> u64 {
    row["resist_count"].as_u64().unwrap() + row["immune_count"].as_u64().unwrap()
}

fn types_of(rows: &[Value]) -> Vec<String> {
    rows.iter().map(|r| r["attack_type"].as_str().unwrap().to_string()).collect()
}

fn six() -> Value {
    json!(["메가니움", "이상해꽃", "리자몽", "파이어로", "갸라도스", "마기라스"])
}

#[tokio::test]
async fn weak_sort_puts_danger_then_caution_then_the_rest() {
    let (status, body) = post(json!({ "names": six(), "sort": "weak" })).await;
    assert_eq!(status, StatusCode::OK);
    let weak_spots: Vec<String> = data(&body)["weak_spots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap().to_string())
        .collect();
    assert!(!weak_spots.is_empty());

    let rows = rows(&body);
    assert_eq!(rows.len(), 18);
    let front: Vec<String> = types_of(&rows[..weak_spots.len()]);
    let mut front_sorted = front.clone();
    front_sorted.sort();
    let mut spots_sorted = weak_spots.clone();
    spots_sorted.sort();
    assert_eq!(front_sorted, spots_sorted, "위험 타입이 맨 앞에 와야 합니다");

    let tail = &rows[weak_spots.len()..];
    let weak_counts: Vec<u64> = tail
        .iter()
        .filter(|r| r["weak_count"].as_u64().unwrap() >= 2 || r["weak4_count"].as_u64().unwrap() >= 1)
        .map(|r| r["weak_count"].as_u64().unwrap())
        .collect();
    assert!(weak_counts.windows(2).all(|w| w[0] >= w[1]));
}

#[tokio::test]
async fn strong_sort_orders_by_how_many_members_take_it_well() {
    let (status, body) = post(json!({ "names": six(), "sort": "strong" })).await;
    assert_eq!(status, StatusCode::OK);
    let rows = rows(&body);
    assert_eq!(rows.len(), 18);
    assert!(rows.windows(2).all(|w| covered(&w[0]) >= covered(&w[1])));
    for w in rows.windows(2) {
        if covered(&w[0]) == covered(&w[1]) {
            assert!(w[0]["weak_count"].as_u64() <= w[1]["weak_count"].as_u64());
        }
    }
}

#[tokio::test]
async fn sort_only_reorders_the_rows() {
    let (_, plain) = post(json!({ "names": six() })).await;
    let (_, weak) = post(json!({ "names": six(), "sort": "weak" })).await;
    let (_, strong) = post(json!({ "names": six(), "sort": "strong" })).await;

    let mut base = types_of(&rows(&plain));
    base.sort();
    for body in [&weak, &strong] {
        let mut got = types_of(&rows(body));
        got.sort();
        assert_eq!(got, base);
    }
    assert_eq!(data(&plain)["weak_spots"], data(&weak)["weak_spots"]);
    assert_eq!(data(&plain)["weak_spots"], data(&strong)["weak_spots"]);
    assert_eq!(data(&plain)["weak_fixes"], data(&strong)["weak_fixes"]);
}

#[tokio::test]
async fn unknown_sort_is_rejected() {
    let (status, _) = post(json!({ "names": ["리자몽"], "sort": "sideways" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn type_offense_lists_effective_and_immune_defenders_per_member_type() {
    let (status, body) = post(json!({ "names": ["리자몽", "가디안", "루카리오"] })).await;
    assert_eq!(status, StatusCode::OK);
    let rows = data(&body)["type_offense"].as_array().unwrap().clone();
    let by = |t: &str| rows.iter().find(|r| r["attack_type"] == t).unwrap_or_else(|| panic!("{t} 없음")).clone();
    let list = |v: &Value| v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect::<Vec<_>>();

    // 팀에 나온 타입만, 중복 없이, 팀 순서대로(리자몽 불꽃·비행 → 가디안 에스퍼·페어리 → 루카리오 격투·강철)
    let order: Vec<&str> = rows.iter().map(|r| r["attack_type"].as_str().unwrap()).collect();
    assert_eq!(order, vec!["불꽃", "비행", "에스퍼", "페어리", "격투", "강철"]);

    let mut fire = list(&by("불꽃")["effective"]);
    fire.sort();
    assert_eq!(fire, vec!["강철", "벌레", "얼음", "풀"]);
    assert!(list(&by("불꽃")["immune"]).is_empty());
    assert_eq!(list(&by("격투")["immune"]), vec!["고스트"]);
    assert_eq!(list(&by("에스퍼")["immune"]), vec!["악"]);
    assert!(list(&by("강철")["effective"]).contains(&"페어리".to_string()));
    assert_eq!(by("에스퍼")["member_ids"].as_array().unwrap().len(), 1);
}
