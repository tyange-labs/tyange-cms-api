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
    let (status, body) = analyze(json!(["리자몽", "가디안", "루카리오", "갸라도스", "마기라스"])).await;
    assert_eq!(status, StatusCode::OK);

    let data = &serde_json::from_str::<Value>(&body).unwrap()["data"];
    assert_eq!(data["team"].as_array().unwrap().len(), 5);
    assert_eq!(data["team"][0]["types"], json!(["불꽃", "비행"]));
    assert_eq!(data["weaknesses"].as_array().unwrap().len(), 18);

    let slots = data["plan"]["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 1);
    assert!(!slots[0]["picks"].as_array().unwrap().is_empty());
    assert_eq!(slots[0]["covers"], json!(["전기", "격투"]));
    assert_eq!(slots[0]["spot_increase_if_removed"], json!(0));
    assert_eq!(data["fixes"], json!([]));
}

#[tokio::test]
async fn six_members_get_fixes_per_weak_type() {
    let (status, body) = analyze(json!([
        "리자몽", "가디안", "루카리오", "갸라도스", "마기라스", "님피아"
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
        ["물", "전기", "얼음", "바위"].map(|t| json!(t))
    );

    let members = data["member_swaps"].as_array().unwrap();
    assert!(members.len() > 1, "{members:?}");
    assert_eq!(members[0]["remove"]["name"], json!("리자몽"));
    let best = &members[0]["options"][0];
    assert_eq!(best["types"], json!(["물"]));
    assert_eq!(best["spot_count"], json!(2));
    assert_eq!(best["fills"], json!(["물", "얼음"]));
    let names: Vec<&str> = best["pokemon"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"빈티나") && names.contains(&"별가사리"), "{names:?}");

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
async fn analysis_includes_attack_type_threats_to_the_team() {
    let (status, body) = analyze(json!(["리자몽", "가디안", "루카리오"])).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    let team_ids: Vec<u64> = data["team"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_u64().unwrap())
        .collect();

    let danger = data["threats"]["danger"].as_array().unwrap();
    assert!(!danger.is_empty() && danger.len() <= 6);
    let mut previous = usize::MAX;
    for d in danger {
        let attack = d["attack"].as_array().unwrap();
        assert!(attack.len() == 1 || attack.len() == 2);
        let threatened = d["threatened"].as_array().unwrap();
        assert!(!threatened.is_empty());
        assert!(threatened.iter().all(|id| team_ids.contains(&id.as_u64().unwrap())));
        assert!(threatened.len() <= previous, "위협받는 팀원이 많은 순");
        previous = threatened.len();
    }
    assert!(danger[0]["threatened"].as_array().unwrap().len() >= 2, "가장 위험한 조합은 둘 이상을 맞힌다");

    let safe = data["threats"]["safe"].as_array().unwrap();
    assert!(safe.len() <= 6);
    for s in safe {
        assert_eq!(s["attack"].as_array().unwrap().len(), 1);
        assert_eq!(s["threatened"], json!([]));
        assert!(!s["resists"].as_array().unwrap().is_empty());
    }
}

#[tokio::test]
async fn six_members_get_swaps_that_lower_the_worst_threat() {
    let team = json!(["메가니움", "리오르", "악비르", "전룡", "아쿠스타", "리자몽"]);
    let (status, body) = post(json!({ "names": team, "limit": 3 })).await;
    assert_eq!(status, StatusCode::OK);
    let data = data(&body);
    let worst = data["threats"]["worst"].as_u64().unwrap();
    assert!(worst >= 2);

    let members = data["threat_swaps"].as_array().unwrap();
    assert!(!members.is_empty());
    let team_ids: Vec<u64> = data["team"].as_array().unwrap().iter().map(|p| p["id"].as_u64().unwrap()).collect();
    let mut seen = std::collections::HashSet::new();
    let mut previous = (0, 0);
    for m in members {
        assert!(seen.insert(m["remove"]["id"].as_u64().unwrap()), "팀원이 두 번 나옴");
        assert!(team_ids.contains(&m["remove"]["id"].as_u64().unwrap()));
        let options = m["options"].as_array().unwrap();
        assert!(!options.is_empty() && options.len() <= 3);
        let first = (options[0]["worst"].as_u64().unwrap(), options[0]["at_worst"].as_u64().unwrap());
        assert!(first >= previous, "팀원은 각자 최선의 교체가 좋은 순");
        previous = first;
        let mut last = (0, 0);
        for o in options {
            let rank = (o["worst"].as_u64().unwrap(), o["at_worst"].as_u64().unwrap());
            assert!(rank.0 <= worst, "나아지는 교체만: {o}");
            assert!(rank >= last, "조합은 좋은 순");
            last = rank;
            assert!(!o["pokemon"].as_array().unwrap().is_empty());
            assert!(o["pokemon"].as_array().unwrap().iter().all(|p| !team_ids.contains(&p["id"].as_u64().unwrap())));
        }
    }
}

#[tokio::test]
async fn threat_swaps_are_only_for_full_teams() {
    let (_, body) = analyze(json!(["리자몽", "가디안"])).await;
    assert_eq!(data(&body)["threat_swaps"], json!([]));
}
