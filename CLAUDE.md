# tyange-cms-api (CMS 백엔드)

Rust + Poem 프레임워크. cargo 사용.

## 기술 스택
- Rust
- Poem (HTTP 프레임워크) + poem-openapi (OpenAPI 스펙 자동 생성)
- SQLite + sqlx

## 연결 프로젝트
- 프론트엔드: `tyange-cms` (Nuxt 4 + Vue)
- API 변경 시 반드시 tyange-cms와 동기화 필요
- **글 작업·동기화·배포 확인은 CLI `tyange`(`tyange-cli`)로 한다** — 직접 HTTP 요청이나 브라우저 조작 대신. `tyange cms posts|get|new|update|publish|draft|delete|sync`, `tyange ci --watch`. 쓰는 법과 설정은 `tyange-cli/CLAUDE.md`. API 응답·인증 방식을 바꾸면 그 CLI(`src/cms.rs`)도 같이 고친다.

## poketry 워크스페이스 멤버 (2026-11)

`poketry/`는 포켓몬 레전드 Z-A 엔트리 타입 상성 분석 라이브러리다. 원래 별도 CLI 저장소
`za-entry`였고 `git subtree add --prefix=poketry`로 히스토리째 편입했다. 루트 `Cargo.toml`에
`[workspace] members = ["poketry", "poketry/fetch"]` + path 의존성으로 걸려 있다.

목표는 나중에 GUI를 붙이는 것 — 추천 목록을 근거와 함께 쭉 보여주고 고르게 하고, 진화형이 있는 포켓몬은
진화 전부터 최종 진화형까지 이어진(갈라지는) 계통을 보여준다. 상성 분석·추천은 한 마리 단위(진화하면
타입이 바뀌므로), 화면 표시는 계통 단위로 나눈다.

- **사용자가 Rust 학습용으로 직접 작성하는 코드다.** `TODO(D단계)` 등 단계 TODO가 있는 곳은 대신 구현하지 말고,
  요청받으면 가이드·힌트·리뷰만 준다. **역할 분담(2026-11, 사용자 요청)**: 구조체 선언·`use`·함수 시그니처·반복적인 변환 같은
  뼈대는 Claude가 쓰고, 사용자에게 배움이 되는 핵심 로직만 `todo!()` + TODO로 남긴다. **다음 단계로 넘어갈 때마다**
  이 상태(뼈대 완성 + 핵심만 비움, `cargo build` 통과)로 준비해 둔다. 커밋할 때는 사용자가 쓴 코드와 Claude가 쓴 주석·문서를 **나눠서** 커밋한다
  (사용자 코드 커밋에는 Co-Authored-By를 넣지 않는다).
- **코드에는 TODO 주석만 남긴다**(2026-11, 사용자 요청). 문서 주석·설명 주석·진행 표를 두지 않는다.
  한 단계가 끝나면 그 TODO를 지우고(설명으로 바꾸지 않는다) 다음 단계 TODO를 단다. TODO는 그것만 읽고 따라 할 수 있게 쓴다.
  예외: 아래 "백로그" 항목은 고칠 자리에 한 줄짜리 `TODO(R번호)` 표시만 단다(2026-11, 사용자 요청 — 세션이 바뀌어도 이어가려고).
  그 단계를 시작할 때 Claude가 그 자리를 다른 단계 TODO처럼 풀어 쓴다(예시 데이터·번호 단계·`for` 뼈대·막히기 쉬운 곳·확인 방법).
  `poketry/fetch`(수집 도구, 학습 코드 아님)는 예외로 주석을 둔다.
- 끝난 단계: B(포획률 정렬)·C(구멍 수 버그)·C2(추천 전체 목록 + 근거, `Recommendation`·`Swap`)·
  C3(`evolution.rs`: `EvolutionNode`, `evolutions()`, `chain_of(species_id)` → 계통 뿌리. 사용자 요청으로 `contains` 재귀·
  재내보내기·테스트는 Claude가 작성, 변이 검사로 확인)·C4 ①(`recommend_slots`: 5마리 이하면 빈자리마다 도감에 있는 타입 조합(복합 타입 포함, 105가지)을
  욕심쟁이로 하나씩 고른 뒤 한 자리씩 바꿔 보는 다듬기 + 그 조합 포켓몬(포획률 순). 결과는 `SlotPlan { slots, spot_count, score }` —
  점수는 빈자리를 다 채운 팀 하나에 붙는다. 같은 조합 포켓몬은 상성 점수가 같아서 자리마다 점수를 두지 않는다)·
  C4 ②(`recommend_fixes`: 6마리 팀에서 약점 타입마다 `recommend_swap` 결과 중 들어오는 포켓몬이 그 타입을 견디는 교체만 모은 `WeakSpotFix`)·
  D(`src/poketry_api.rs` `POST /poketry/analyze`: 5마리 이하 `plan`, 6마리 `fixes`. 사용자 요청으로 Claude가 작성 — 임시 TestClient로
  5마리·6마리·없는 이름 400·빈 목록 400 확인)·
  E(`main.rs` `OpenApiService` 튜플에 `PoketryApi` 등록 — 인증 없는 공개 라우트, 통합 테스트 `src/routes/poketry_api_test.rs` 4개,
  6마리 판정 변이 검사로 확인. 사용자 요청으로 Claude가 작성).
- 프레임워크 비의존: poketry는 poem/poem-openapi에 의존하지 않는다(serde만). API 응답 모양(`Object` DTO)은
  cms-api `src/poketry_api.rs`가 정한다.

### 공격 커버리지·추천 기술 (2026-12, F단계)

방어(약점)만 있던 분석에 공격 쪽을 더한다. 목표는 "도감 전체를 상대로 어떤 기술 4개를 들고 가면 효과적으로 칠 수 있는 상대가 가장 많은가".
상대 팀을 입력받지 않고 **도감을 상대 분포로 본다**(`defenders()`: 도감의 타입 조합마다 마릿수를 무게로). 나중에 무게만 바꿔 끼우면 상대 타입 선택·사용률 같은 분포를 쓸 수 있다.
LLM은 이 계산 위에서 역할·후보 판단에만 쓸 계획이라, 먼저 계산부터 만든다(LLM 연동은 이 단계 뒤).

- **데이터**(Claude 작성): `poketry/moves.json` — `cargo run -p poketry-fetch`가 `pokemon.json`·`evolutions.json`과 함께 다시 만든다.
  Z-A(`legends-za`)에서 배우는 기술 337개(`moves`: 타입·분류·위력·명중·PP·기술머신 번호)와 포켓몬 457마리의 습득 목록(`learnsets`: `move`, 레벨업 `level`, 기술머신 `machine`).
  습득 방법이 레벨업·기술머신이 아닌 기술은 뺀다. **변화기의 위력은 `null`이 아니라 `0`일 때도 있다**(하바네로엑기스). 기술머신 번호는 PokeAPI `machine` 항목의 아이템 이름(`TM29`)이고, 어디서 얻는지는 PokeAPI에 없다.
  읽는 쪽 `poketry/src/moves.rs`(`moves()`·`find_move`·`learnset`·`learnable`)도 Claude 작성, 테스트 5개.
- **뼈대**(Claude 작성): `poketry/src/offense.rs` — `Defender`·`Coverage` 구조체, `defenders()`(구현됨), 아래 4개 함수 시그니처와 `#[ignore]` 테스트 8개.
- **핵심 4단계는 사용자가 쓴다**(`todo!()` + `TODO(F1~F4)`, 2026-12 사용자 결정 — 학습용). 각 TODO가 단계·함정·확인 방법을 적어 둔다.
  F1 `best_multiplier`(기술들 중 가장 큰 배율) → F2 `coverage_of`(2배 이상으로 치는 무게의 합) → F3 `candidates`(고를 만한 후보 추리기, 기준은 직접 정함) → F4 `recommend_moves`(욕심쟁이로 커버리지가 가장 늘어나는 기술을 하나씩).
  **TODO 쓰는 법(2026-12, 사용자 요청)**: 번호 단계로 가이드하지 말고, 함수가 하는 일을 쉬운 말로 풀어 쓴다(어떤 질문에 답하는지·돌려주는 것의 뜻·세는 것과 안 세는 것·함정). 코드나 수식 대신 장면으로 설명한다.
  한 단계를 끝낼 때마다 그 테스트의 `#[ignore]`를 지우고 `cargo test -p poketry offense`. 막히면 Claude는 정답 대신 힌트·리뷰만 준다.
  뼈대 검증: 정답 구현(임시)으로 8개 테스트가 모두 통과함을 확인한 뒤 뼈대로 되돌렸다.
- **다음**(F4가 끝나면, Claude): `analyze` 응답에 공격 커버리지·포켓몬별 추천 기술 4개를 싣는다(DTO는 Claude). 그 뒤 웹 화면, 그다음 LLM(로컬 소형 모델로 후보 안에서 고르기 + 서버 검증) 순서.

### poketry 이어서 하기 (세션이 바뀌면 여기부터)

남은 일 전체는 `grep -rn "TODO(" poketry/src src/poketry_api.rs`로 볼 수 있다. `todo!()`가 붙은 TODO가 지금 단계이고,
한 줄짜리 `TODO(R번호)`는 백로그 표시다. 커밋 나누는 법·설명 방식은 Claude 메모리에도 있다.

**지금 단계**: 단계 TODO(A~E)·백로그 R1~R7·선택 과제가 모두 끝났다. 다음 큰 일은 GUI — 새 저장소 `poketry-web`(Vite + Vue 3.5 + TS + Tailwind 4, 정적, `poketry.tyange.com`)이 이 API를 부른다(2026-11, 사용자 결정: Vue, WASM 아니라 API 호출, PokeAPI 스프라이트 `sprites/pokemon/{id}.png` — 도감 id 중 10301만 그림이 없다).
  GUI용 참조 API(2026-11, `feat/poketry-reference-api`, Claude 작성): `GET /poketry/pokedex`(`{pokemon: [PokemonItem]}`)·`GET /poketry/evolutions`(`{chains: [EvolutionItem]}` — `EvolutionNode`와 같은 재귀 모양), 둘 다 `ApiResponse` 봉투 + `Cache-Control: public, max-age=86400`. CORS에 `https://poketry.tyange.com`·`http://localhost:5173`(Vite 기본)을 넣었다.
  **6마리 교체 추천은 팀원별로**(2026-11, `feat/poketry-swaps-by-member`, Claude 작성): `analyze` 응답에 `member_swaps: [{remove, options: [{types, pokemon, spot_count, score, fills, opens}]}]`를 더했다.
  `fixes`(구멍 타입별)는 한 교체가 구멍 여럿을 메우면 묶음마다 같은 교체가 반복되고, 상위 `limit`개를 한 팀원이 다 차지해서 GUI가 이상해 보였다.
  `member_swaps`는 빠지는 팀원마다 구멍이 **줄어드는** 교체를 들어오는 포켓몬의 **타입 조합**으로 묶어(상성은 타입만으로 정해져 같은 조합이면 결과가 같다 — 강철/페어리·페어리/강철도 같은 조합) 좋은 순으로 `limit`개, 조합 안 `pokemon`은 포획률 순으로 전부, `fills` = 원래 구멍 중 교체 뒤 사라지는 것, `opens` = 교체로 새로 생기는 구멍(`spot_count = 원래 − fills + opens`), 팀원 순서는 각자 최선 교체(구멍 수 → 점수) 순. 계산은 cms-api `swaps_by_member`(poketry 라이브러리는 그대로). `fixes`는 하위 호환으로 남겼다.
  **점수로 고르는 교체**(2026-12, 사용자 요청, `feat/poketry-score-swaps`, Claude 작성): 구멍이 줄어드는 교체가 팀 전체에 하나도 없으면(구멍이 아예 없을 때 포함) `member_swaps`에 구멍은 늘리지 않으면서 **점수가 오르는** 교체를 담는다(`fills`는 빈다). 구멍이 줄어드는 교체가 있으면 예전처럼 그것만 담는다. `swaps_by_member`가 현재 점수를 받는다.

**백로그** (위에서부터 권장. R1~R3(`recommend_slots` 정리·팀원 비교를 id로·C2 결과 개수 테스트)과 R7(쓰는 곳 없는 `recommend`·`Recommendation` 삭제)은 2026-11 사용자 요청으로 Claude가 끝냈다. R4(상성 계산을 타입 기준으로)는 ①~④ 사용자, ⑤⑥ Claude —
  바닥이 `multiplier_for(attack, &[Type])`·`weakness_of(&[Vec<Type>])`이고 `defense_multiplier`·`team_weakness`는 그 위의 얇은 함수, `recommend_slots`는 `Vec<Type>`만 다룬다(`virtual_mon` 삭제). 전후 출력이 6개 팀에서 같음을 확인).
  R5(가중치)·R6(자리별 근거)도 사용자 요청으로 Claude가 했다.
- **자리별 근거**(R6, 2026-11): `SlotPick.covers` = **원래 팀**의 약점 타입 중 이 조합이 견디는(`multiplier_for < 1.0`) 것,
  `SlotPick.spot_increase_if_removed` = 다른 빈자리는 그대로 두고 이 자리만 뺐을 때 늘어나는 구멍 수(`i32` — 이론상 음수도 가능).
  API `SlotItem`에도 같은 이름. 둘은 서로 보완한다: 원래 구멍을 못 막아도(`covers` 빔) 다른 자리가 만든 새 구멍을 막아 +1이 되거나,
  구멍과 무관하게 점수(내성 합) 때문에 뽑혀 +0인 자리도 있다 — GUI에서 근거를 보여 줄 때 둘 다 빈 자리는 "점수 보강"으로 설명하면 된다.
- **약점·내성 가중치는 게임 배율에서 끌어낸다**(2026-11, 사용자 결정 — "임의로 정하지 말고 실제 게임이 어떻게 하는지 보고").
  레전드 Z-A는 본가와 같이 두 타입 배율을 곱한다(4×/2×/1×/0.5×/0.25×/0×. 레전드 아르세우스의 2.5×·0.4× 감쇠는 따르지 않음 —
  공략 사이트 여러 곳과 Bulbapedia 데미지 문서의 Z-A 보스전 "4× 이상" 규칙으로 확인, Bulbapedia 원문은 403이라 직접 인용 못 함).
  가중치 = 1×에서 몇 단계인가(log₂): 4×→약점 2, 2×→약점 1, 0.5×→내성 1, 0.25×→내성 2. **무효(0×)는 단계가 정의되지 않아
  처음엔 사용자가 내성 3으로 정했으나, 점수 v2(아래)에서 0.25×와 같은 2로 낮췄다.** 계산은 `weakness_of` 한 곳, `Weakness` 필드는 `weak_weight`·`resist_weight`
  (API `WeaknessRow`도 같은 이름 — 예전 `weak_count`·`resist_count`). 보스전 0.63×·트레이너전 0.7× 같은 보정은 팀 비교에 영향이 없어 넣지 않았다.
- **점수 v2**(2026-12, 사용자 요청 "점수 계산을 근본적으로 고쳐줘" — 같은 타입 조합 두 마리가 점수를 부풀리던 문제):
  타입별 점수 `Weakness.points = type_points(weak, resist)` = 견딤(처음 2점은 점수당 2, 다음 2점은 점수당 1, 4점부터 포화 → 최대 6)
  − 약함(`w*(w+1)`: 1→2, 2→6, 3→12). 팀 점수 = 18개 타입 `points` 합(`team_score`), **약점 = `points < 0`**(`weak_spot`).
  그래서 견디는 팀원을 겹쳐도 점수가 서서히 오르다 멈추고, 같은 약점이 겹치면 견딤이 같은 수여도 약점이 된다(예: 약함 2·견딤 2 → -2).
  무효 가중치는 3→2. API `WeaknessRow`에 `points` 추가(점수 합이 `score`와 같다). 점수 숫자는 v1과 비교할 수 없다.
- **점수 v3**(2026-12, 사용자 요청 "v2 계수를 검증 세트로 평가하고 더 나은 안을 찾아줘", `feat/poketry-score-v3`, Claude 작성): v2 계수는 직관으로 정한 값이라 실제 팀으로 검증했다.
  `type_points` = 견딤(첫 1점 +3, 둘째 +1, 그 뒤 포화 → 최대 4) − 약함 벌점(1점 1, 2점 3, **3점부터 24×(w−2)** → 어떤 견딤으로도 못 메워 늘 구멍). 바꾼 곳은 `type_points` 하나.
  - 검증 세트 `poketry/validation/teams.json`: yakkun 구축 게시판의 Z-A 랭크 3마리 팀(91)·Z-A PvE 6마리(14)·포켓몬 챔피언스 6마리(60, 도감 밖 포켓몬은 타입만). id는 `pokemon.json` id.
  - 잣대: **실제 팀 vs 같은 팀원 풀을 무작위로 다시 섞은 팀**을 팀 점수가 가르는 정도(AUC). 포켓몬 자체의 강함은 같고 조합만 달라서, 팀 상성 점수가 잡아야 할 차이만 남는다.
    결과(테마 팀 제외): Z-A 랭크 v1 0.53 → v2 0.58 → **v3 0.66**, 챔피언스 v1 0.49 → v2 0.63 → **v3 0.70**. v3−v2 부트스트랩 90% 구간이 두 세트 모두 0보다 크다. 초기 시즌으로 고른 계수가 후기 시즌에서도 유지됐다.
  - 구멍 수(점수 < 0)도 v2는 실제 6마리 팀에 평균 5.6개를 띄워 변별력이 거의 없었다(0.57). v3는 실제 2.4개 / 무작위 3.3개(0.70).
  - 데이터가 말한 것: 약함 1·2점 벌점은 작을수록, 3점 벌점은 클수록 좋고, 견딤은 첫 1점만 크게. 무효 가중치(1·2·3)는 결과에 영향이 없어 2 그대로, 4배를 3으로 올리면 나빠져 2 그대로.
  - **v2의 "약함 2·견딤 2도 구멍" 규칙은 뺐다**(지금은 +1). 그 규칙을 지키는 변형(약함 2점 벌점 6)은 팀 점수는 비슷하지만 4배 약점 하나로도 구멍이 생겨 실제 6마리 팀에 구멍이 평균 6.7개(변별력 0.49)가 된다.
  - 평가 스크립트는 저장소에 Python을 두지 않는 규칙 때문에 넣지 않았다. 다시 돌리려면 Rust로 옮겨야 한다.
- **팀원 수 필드**(2026-12, 사용자 요청 "약함·견딤 표현이 어색하다" — 화면을 개수 중심으로 단순화): `Weakness`·API `WeaknessRow`에
  `weak_count`(2배 이상 맞는 팀원), `weak4_count`(그중 4배), `resist_count`(반감 이하, 무효 제외), `immune_count`(무효)를 더했다.
  가중치(`weak_weight`·`resist_weight`)와 점수 계산은 그대로고, 화면이 "약점 N명·반감 N명·무효 N명"으로 쓰려고 팀원 수를 따로 센 것이다.
  용어: 팀원 한 명이 2배 이상 맞는 것만 "약점", 팀 단위로 문제인 타입(`weak_spot`)은 화면에서 "위험 타입", 그 직전 단계는 "주의".
- **약점 기준 추천과 배울 수 있는 기술**(2026-12, 사용자 피드백 "점수가 아니라 약점에 따른 추천", "기술 조합의 타입 다양성보다 배울 수 있는 기술을 타입별로 보여 달라"):
  - `analyze` 응답에 `weak_fixes`(6마리 팀만): 위험 타입마다 "그 타입에 약한 팀원을 그 타입을 반감·무효로 받는 포켓몬(타입 조합별)으로 바꾸는" 선택지.
    점수를 쓰지 않고 (바꾼 뒤 위험 타입 수, `uncovered_weakness`)로 고른다. `uncovered_weakness` = 타입마다 max(0, 약점 팀원 수 − 반감·무효 팀원 수)의 합.
    `recommend_slots`(5마리 이하)의 동점 처리도 같은 기준으로 바꿨다(점수 대신). 기존 `member_swaps`·`fixes`·`offense` 필드는 그대로 남아 있지만 화면은 쓰지 않는다.
  - `GET /poketry/pokedex/:id/moves`: 포켓몬이 배울 수 있는 기술을 타입별로 묶는다(자속 타입 먼저 → 피해 기술이 많은 순, 한 타입 안에서는 피해 기술을 위력 순 → 변화기).
    기술마다 분류·위력·명중·PP·레벨 또는 기술머신. 기준 데이터는 `moves.json`의 `legends-za` 습득 목록이다. 응답은 `Cache-Control`(하루)이 붙는다.
- **보완 추천(`weak_fixes`)은 위험 타입 + 주의 타입**(2026-12-03, 최대 `MAX_TARGETS`=4개, 위험 먼저, `danger` 필드로 구분)이다.
- **위험 타입은 개수로 판정한다**(2026-12, 사용자 요청 "점수를 없애고 개수로 위험을 판정"): `weak_spot`·`is_danger`·`is_caution`.
  **위험** = 약점인 팀원이 2명 이상 **그리고** 팀의 절반 이상 **그리고** 약점 가중이 받아 주는 가중보다 클 때(2026-12-03 개정: 배율 log2 크기. 약점 1·4배 약점 2 / 반감 1·4배 반감 2·무효 2, `weak_weight > resist_weight`).
  **주의** = 위험은 아니지만 약점 2명 이상이거나 4배 약점이 1명이라도 있을 때. `uncovered_weakness`도 같은 가중(`weak_weight − resist_weight`)을 쓴다.
  6마리 팀 예: 약점 3·반감 2 → 위험, 약점 3·반감 1+4배 반감 1 → 주의(4배 반감은 둘로 센다), 한 마리뿐인 팀에는 위험 타입이 없다.
  `Weakness`에 `team_size`를 더했다. 점수(`points`·`team_score`·`type_points`)는 계산하고 응답에도 남기지만 **위험 판정·추천·화면은 쓰지 않는다**(`validation.rs`의 v1~v4 비교용으로만 남음).
  이 규칙은 실제 팀 검증(AUC)을 거치지 않은 사용자 결정이다 — 점수 v3의 구멍 규칙(약함 3점부터 -24)과 달라서 위험 타입 수가 달라진다.
- **추천 선택지 설명**(같은 날): `weak_fixes`의 선택지에 `resisting`(들어올 조합 중 그 위험 타입을 막아 주는 타입), `multiplier`, `weak_to`(들여오는 약점, 4배 포함)를 더했다.
  정렬은 (바꾼 뒤 위험 타입 수, 4배 약점 수, 받아 줄 팀원이 없는 약점 수, 새 위험, 막는 데 도움이 안 되는 군더더기 타입 수) 순이다 — 예: 불꽃에 4배인 벌레/강철보다 강철 단일·강철/페어리가 앞.
- **선택 과제도 끝냈다**(2026-11, 사용자 요청으로 Claude 작성):
  - `recommend_fixes`는 빠지는 포켓몬(`out`)이 원래 그 약점을 견디던(`< 1.0`) 교체를 거른다 — 바꿔도 그 약점이 줄지 않아서.
  - `POST /poketry/analyze` 요청은 `{ names?: [이름], ids?: [PokeAPI id], limit?: 1~50(기본 10) }`. `names`·`ids`는 **정확히 하나**
    (둘 다·둘 다 없음 → 400). GUI는 `ids`를 쓸 것(이름은 바뀔 수 있다). id 조회는 poketry `find_team_by_ids`(`UnknownPokemonId`).
  - **같은 포켓몬(같은 id)이 두 번이면 400**(사용자 결정 — 게임은 허용하지만 분석 도구에선 대개 실수이고, 교체 추천이 겹쳐 나온다).
  - `limit`은 빈자리마다 `picks`, 약점마다 `swaps` 개수. 자르는 건 핸들러(`truncate`), DTO `From`은 자르지 않는다.
  - **타입별 방어 줄 정렬**(2026-12-03, 사용자 요청 — 정렬은 서버에): 요청에 `sort?: "weak" | "strong"`을 더했다(그 밖의 값은 400, 없으면 예전처럼 타입 순서). 순서가 바뀌는 건 `weaknesses` 배열뿐이다.
    `weak` = 위험 → 주의 → 안정(`is_danger`·`is_caution`), 약점 팀원 많은 순, 받아 줄 팀원 적은 순. `strong` = 반감·무효로 받는 팀원 많은 순, 약점 적은 순, 무효 많은 순. 같으면 타입 순서를 지킨다(`sorted_weakness`).
  - **엔트리 타입별 공격 상성 `type_offense`**(2026-12-03, 사용자 요청): 팀원이 가진 타입(자속)마다 `{attack_type, member_ids, effective, immune}` — 효과가 굉장한(×2)·효과 없는(×0) 방어 타입(`type_offense_of`, `poketry::effectiveness`). 팀에 나온 순서, 중복 없음. 기술 기반 `offense`와 별개다.
- 도감 `poketry/pokemon.json`은 `include_str!`로 내장, `OnceLock`으로 한 번만 파싱.
- **이름이 아니라 id로 잇는다**(2026-11, 사용자 결정). 이름은 바뀔 수 있어서다 — 메가 42개는 PokeAPI에 한국어 이름이 없어
  `메가메가니움` 같은 대체 이름이고, 공식 이름이 생기면 다음 수집 때 바뀐다. `Pokemon.id`=PokeAPI pokemon id(폼 단위,
  메가리자몽X 10034), `species_id`=전국도감 번호(메가도 원래 종과 같음). 저장·API 입출력에는 id를 쓰고 `name`은 표시용.
  도감·진화는 바뀌지 않는 참조 데이터라 SQLite가 아니라 JSON 내장을 유지한다 — 나중에 사용자 데이터(저장한 팀 등)를 DB에 두면 거기엔 id를 저장.
- 진화 계통 `poketry/evolutions.json`(2026-11): 계통 179개, 나무 모양 노드 `{species_id, name, in_dex, evolves_to}`.
  도감의 종은 모두 정확히 한 계통에 있다(단일 종 계통 57개 포함). 메가는 진화 단계가 아니라 폼이라 나무에 없다 —
  도감에서 같은 `species_id`로 찾는다. 지금 도감 범위에선 `in_dex: false` 노드가 없지만 DLC 등으로 생길 수 있어 필드를 둔다.
  Rust 쪽 읽기는 C3단계에서 사용자가 작성한다.
- **갱신은 `cargo run -p poketry-fetch`**(루트에서, `poketry/fetch/` 크레이트) — 두 JSON을 함께 다시 만든다.
  **저장소에 Python을 두지 않는다**는 사용자 요청으로 예전 `scripts/fetch_pokedex.py`를 Rust로 옮겼다(옮긴 직후 출력이
  Python과 글자 하나까지 같음을 확인, 그 뒤 id 열 추가). 응답 캐시는 `poketry/.pokeapi-cache`(git 제외).
  reqwest에 `rustls-tls-native-roots`를 켰다 — TLS 검사 프록시가 있는 망에서 내장 루트만으론 `UnknownIssuer`가 났다.
  서버 빌드(루트 `cargo build`)에는 이 크레이트가 들어가지 않는다.
- 테스트: 루트 `cargo test`는 cms-api만 돈다. poketry 포함은 `cargo test --workspace`(또는 `-p poketry`).

## OpenAPI 스펙 (2026-09)

tyange-cms 쪽에서 실제 백엔드 없이 Prism 같은 도구로 mocking하려면 스펙이 필요해서 도입했다.
`poem`은 그대로 두고 `poem-openapi`만 얹었다 — Axum 마이그레이션 등 프레임워크 교체는 하지 않았다.

- `src/openapi.rs`: `#[OpenApi]`로 다시 짠 라우트들. 도메인별 struct(`PostsApi`, `TagsApi`,
  `PortfolioApi`, `ImagesApi`, `WeddingApi`)마다 `state: Arc<AppState>`를 필드로 들고 있다.
  `main.rs`에서 튜플로 묶어 `OpenApiService::new((...))`로 root("/")에 nest — 실제 서빙 경로가
  기존과 완전히 동일하게 유지된다(`/posts`, `/portfolio`, `/admin/posts` 등).
- **전부 옮기지 않았다.** tyange-cms가 실제로 호출하는 엔드포인트만 옮겼다:
  `/posts`(원래 있던 거 겸사겸사), `/admin/posts`, `/post/:id`, `/post/upload`,
  `/post/update/:id`, `/post/delete/:id`, `/tags-with-category`, `/portfolio`(GET/PUT/DELETE),
  `/portfolio/update`, `/portfolio/sections/:key`, `/upload-image`, `/admin/wedding/guests`.
  `/login`, `/me`, `/me/profile`, `/admin/add-user`, `/public/wedding/guests`는
  plain poem으로 그대로 남아있다(tyange-cms가 안 쓰거나, RateLimit처럼 오퍼레이션 단위
  미들웨어가 필요해서 OpenApi 변환과 안 맞음). `/login`은 tyange-cms 자체에 dev bypass가
  있어서 우선순위가 낮았다.
- `src/routes/*.rs`의 원래 핸들러는 **지운 게 아니라 등록만 뺐다** — `post_authorization_test`,
  `portfolio_routes_test`, `upload_image_test`, `wedding_guest_test`, `account_test`가 여전히
  그 함수들을 직접 참조해서(TestClient로 단일 핸들러만 떼어 테스트) 지우면 테스트가 깨진다.
  실제로 살아있는 라우팅 테이블(`main.rs`)에는 안 걸리니 죽은 코드처럼 보이는 dead_code
  경고가 몇 개 뜨는데 의도된 것이다.
- 인증: `Auth`/`AdminOnly` 미들웨어 대신 `auth::authorization::AuthGuard`
  (`#[derive(SecurityScheme)]`, `Authorization` 헤더의 raw 토큰을 그대로 검증 — Bearer 아님)를
  씀. JWT 검증 로직 자체는 `middlewares::auth_middleware`와 동일한 걸 재사용. Admin 전용
  라우트는 `AuthGuard`로 인증만 받고 핸들러 안에서 기존 `ensure_admin()`을 그대로 호출해서
  401(미인증)과 403(권한 없음) 구분을 그대로 유지한다.
- `CustomResponse<T>`(기존 응답 envelope)에 `Object`를 직접 derive 못 했다 —
  `CustomResponse<()>`처럼 스키마로 표현 안 되는 인스턴스화가 이미 있어서(add_user 등),
  거기에 derive를 걸면 아직 안 옮긴 라우트가 전부 깨진다. 그래서 필드가 완전히 동일한
  `ApiResponse<T>`를 새로 만들어 OpenApi 라우트만 그쪽을 쓴다 — JSON 응답 포맷은 동일.
- `update_portfolio_section`의 `content` 필드는 `section_key`에 따라 다른 스키마로 런타임
  검증하는 진짜 다형적 필드라 OpenAPI로 정적 표현이 안 된다 —
  `poem_openapi::types::Any<serde_json::Value>`로 스펙상 "any"로 노출하고, 런타임 검증
  (`validate_portfolio_section`)은 그대로 뒀다.
- `ImagesApi::upload_image`에는 원래 `/upload-image`에 걸려있던 `SizeLimit` 미들웨어가 없다.
  poem의 `SizeLimit`은 `Content-Length` 헤더가 없는 요청을 전부 411로 거부해서 OpenApiService
  전체(GET 포함)에 걸 수 없고, OpenApiService는 오퍼레이션 단위 미들웨어도 지원 안 한다.
  게다가 `poem_openapi::types::multipart::Upload`는 크기 제한 없이 통째로 임시 파일에 먼저
  써버려서 핸들러 안에서 체크해도 늦다. 인증은 필수라 위험은 제한적이지만 완전한 하위 호환은
  아니다 — 옛 `/images/upload`(plain poem, SizeLimit 유지)는 그대로 뒀다.
- `services::image_storage::store_image`는 poem-openapi의 `Upload` 타입을 받도록 시그니처가
  바뀌었다. plain poem 쪽(`routes::upload_image`, 아직 테스트가 참조)은 `store_image_field`
  (`poem::web::Field` 버전)를 대신 쓴다 — 실제 저장 로직은 `store_image_from_reader`를 공유.
- 스펙은 서버를 띄운 채 `GET /api-docs/openapi.json`으로 받는다. Swagger UI는 `/api-docs`.
  별도 export 전용 바이너리는 안 만들었다 — DB 연결 없이 뽑고 싶어지면 그때 추가.

## 소비 한도 알림 (2026-12, 텔레그램)
애플페이 결제마다 iPhone 단축어("트랜잭션" 자동화)가 `POST /spend`로 가맹점·금액·카드를 보내면, 카테고리별 월 누적을 한도와 비교해 텔레그램 봇으로 알린다.
모듈 `src/spend.rs`(표·시드·분류·임계·문구·기간·텔레그램, lib·bin 양쪽 `mod`, `init_db` 끝에서 표 생성), 라우트 `src/spend_api.rs::SpendApi`, 테스트 `routes/spend_api_test.rs` + `spend.rs` 단위 9개.
- 표 `spend_log`(UTC 문자열 시각)·`spend_limit`·`spend_rule`. 한도·규칙 시드는 **표가 비어 있을 때만** 들어간다(지운 규칙이 재시작마다 되살아나지 않게). 편집은 아직 SQL로만(`/limit` 봇 명령은 2단계).
- **인증은 API 키의 새 역할 `spend`**(사용자 결정 — 기존 키 발급 기능 재사용). `POST /spend`는 `spend`·`admin` 키만. `spend` 키는 글·이미지 쓰기(`ensure_content_writer` 허용 목록)·`/spend/summary`·키 관리 전부 403이라 새도 피해가 결제 기록 오염에 그친다.
  발급: tyange-cms `/api-keys` 또는 `POST /admin/api-keys {name, role: "spend"}`. 단축어 헤더는 `Authorization: Bearer tyk_…`.
- `GET /spend/summary`: 관리자만. 이번 달(KST) 카테고리별 누적·퍼센트·단계, 이번 주(월요일 시작) 전체 합계.
- 분류: 가맹점명(대소문자 무시)에 키워드가 포함되면 그 카테고리, 여러 개면 **가장 긴 키워드**(`쿠팡이츠`=배달이 `쿠팡`=쇼핑을 이김), 없으면 `미분류`. `CU`처럼 짧은 키워드는 다른 단어에 우연히 맞을 수 있다.
- 단계: 월 누적 ≥ 한도의 80% → `⚠️ 한도 임박`, ≥ 한도 → `🚨 한도 초과!`(정수 비교). 한도 행이 없는 카테고리는 접두어 없이 "(한도 없음)".
- 텔레그램: `TELEGRAM_BOT_TOKEN`(GitHub secret)·`TELEGRAM_CHAT_ID`(GitHub vars, 개인 채팅 id — 혜원과 그룹으로 바꾸려면 이 값만) 둘 다 있을 때만 켜진다. 전송 실패는 요청을 실패시키지 않고 `notified:false`로만 알린다
  (단축어가 재시도하면 같은 결제가 두 번 쌓이기 때문). 오류 로그에는 토큰이 든 URL을 찍지 않는다.
- **MCP 도구(수동 입력, 2026-12)**: `record_spend`(가맹점·금액·카드·`spent_at`(한국 시간, 없으면 지금)·`notify`·`force`)·`list_spend`·`get_spend_summary`(읽기 전용)·`delete_spend`(파괴적, `confirm_merchant`에 가맹점명을 정확히).
  HTTP와 같은 `spend::record`를 쓴다(결제 시각이 속한 달·주 기준으로 누적·문구 계산). **지난 결제(`spent_at`을 준 경우)는 기본으로 텔레그램 알림을 안 보낸다**(`notify:true`로 켬) — 지난달 기록 때문에 "한도 임박"이 울리지 않게.
  **중복 방지는 MCP에만**: 같은 가맹점(대소문자 무시)·금액이 10분 안에 있으면 저장하지 않고 `recorded:false`를 돌려주고, 사용자가 확인하면 `force:true`. `POST /spend`(단축어)는 연속 결제를 막으면 안 돼서 검사하지 않는다.
  텔레그램은 `CmsTools::new`가 `TELEGRAM_*` 환경변수에서 읽는다(MCP 테스트는 환경변수가 없어 `telegram_sent:false`). 알림 문구 자체는 `spend_api_test.rs`의 가짜 텔레그램으로 검증.
- **MCP로 키 발급(2026-12)**: `create_api_key`(이름만 받고 **역할은 `spend` 고정** — `role` 인자를 보내도 무시)·`list_api_keys`(읽기 전용, 원문 없음)·`revoke_api_key`(파괴적, `confirm_name`에 키 이름을 정확히).
  기존 원칙("키로는 키를 못 만든다", HTTP는 로그인 JWT만)은 그대로고, MCP는 패스키로 승인한 admin OAuth 토큰이라 허용했다. 대신 **MCP가 admin·user 키를 만들 수 없게** 했다 — 프롬프트 인젝션으로 권한 있는 키를 뽑지 못하게(admin·user 키는 tyange-cms `/api-keys`에서).
  키 원문은 만들 때의 도구 응답에 한 번 실려 대화 기록에 남는다. 발급·조회·폐기 로직은 HTTP·MCP가 `auth::api_key::{create_key,list_keys,revoke_key}`를 같이 쓴다(상한 20개·이름 50자·역할 검사 한 곳).
- **분류 규칙 시드 v2 + 편집 도구(2026-12-07, `feat/spend-rules-v2`)**: 실제 결제 내역(현대카드·카카오 체크카드·통장)에서 `기타`로 떨어지던 가맹점을 분류한다 — `씨유`(CU 한글 표기), 의료(약국·병원·의원 등), 외식, 교통(티머니·하이패스 등), 구독(왓챠·구글페이먼트 등), 간편결제(네이버페이·카카오페이·무신사머니·PAYCO) 규칙 약 85개와 새 카테고리 한도(의료 10만·외식 8만·교통 4만·구독 5만·간편결제 15만).
  이미 시드된 운영 DB에도 **한 번만** 들어가도록 `spend_meta.seed_version`(2)으로 막았다 — 그 뒤 사용자가 지운 규칙·한도는 되살아나지 않고, 기존 카테고리의 한도는 건드리지 않는다. `코레일`은 코레일유통 자판기가 교통으로 가서 일부러 뺐다.
  MCP 도구 `set_spend_limit`(`monthly_limit` 생략 시 한도 없앰, 이전 값 반환)·`add_spend_rule`(같은 키워드면 카테고리 변경, 이전 값 반환)로 SQL 없이 고친다. 이미 기록된 결제의 카테고리는 다시 분류하지 않는다.
- **가맹점명이 빈 결제·알림 캡처 일괄 등록(2026-12-07, `feat/spend-blank-merchant-batch`)**: 애플페이가 가맹점명을 비워 보내도 `POST /spend`가 거부하지 않고 `가맹점 미확인`(카테고리 `기타`)으로 기록한다(`merchant`는 선택 필드, 200자 초과·금액 없음은 여전히 400). MCP `record_spends`(**최대 100건을 승인 한 번으로** 등록, 항목마다 recorded/duplicate/오류를 results로 돌려주고 일부 실패해도 나머지는 저장, 몰아 넣을 때 텔레그램이 쏟아지지 않게 `notify:true`를 명시하지 않으면 알림을 끈다)를 더했고, `record_spend`·서버 안내문에 **소비 알림 캡처 이미지를 읽어 등록하는 방법**(가맹점·금액·시각을 spent_at으로, 승인취소·환불은 등록하지 않고 `list_spend`로 찾아 지울지 묻기, 흐린 숫자는 확인)을 적었다. 이미지 읽기는 Claude가 하고 서버는 구조화된 값만 받는다(서버 OCR 없음).
- **대시보드용 조회·계획 API(2026-12-07, `feat/spend-dashboard-api`)**: 프런트 `tyange-money`(Vue 3·shadcn-vue, 별도 저장소 `~/dev/tyange-money`)이 쓴다. 모두 **admin 전용**(`AuthGuard` + `ensure_admin`, `spend` 키는 403).
  `GET /spend?from=YYYY-MM-DD&to=YYYY-MM-DD&limit=`(한국 날짜, **`from` 포함·`to` 미포함**, 최신순, 기본 200·최대 1000, 시각은 `2026-12-07T15:43:00+09:00` 형식 KST ISO — 저장은 UTC라 서버가 KST 자정 경계로 바꿔 거른다),
  `GET /spend/limits`, `GET /spend/plan`(저장 전에는 `plan: null`), `PUT /spend/plan`(통째 교체). 계획 = `{cycle_start_day 1~28, allowance_target, kept, holding, items[{date, title, amount, kind(expense|income|info)}], next_kept_note?}`이고
  `spend_meta`의 `plan` 키에 JSON으로 저장한다 — **금액은 코드·저장소가 아니라 DB에만 둔다**. 검증(날짜 형식·종류·금액 범위·항목 100개·메모 200자)이 틀리면 400/422이고 저장하지 않는다.
  프런트는 `천장 = kept + holding − (주기 안의 expense 합)`으로 "남은 돈"을 계산한다. 운영에 쓰려면 대시보드 도메인을 `main.rs` CORS 허용 origin에 넣어야 한다(대시보드 주소는 `money.tyange.com`으로 옮기는 중이라 `spend.tyange.com`과 둘 다 허용)(로컬 `http://localhost:5173`은 이미 허용).
- **계획의 표시 기간(`feat/spend-plan-period`)**: `Plan`에 선택 필드 `period_start`·`period_end`(`YYYY-MM-DD`, 둘 다 포함, 함께 넣거나 함께 비움, 시작≤끝, 400일 이하)를 더했다. 대시보드는 이 기간의 결제를 보여 주고 `kept`를 "기간 시작 시점의 가진 돈"으로 쓴다. 필드가 없는 예전 계획도 그대로 읽힌다(`serde(default)`).
- **반복 일정(`feat/spend-plan-repeat`)**: `PlanItem.repeat`은 비우거나 `monthly`(`date`의 일(日)에 매달, 짧은 달은 말일, `date`부터 시작). 서버는 저장·검증만 하고 날짜 펼치기와 예상 잔액 계산은 프런트(`tyange-money`)가 한다. 빈 문자열은 거절(없으면 필드를 빼거나 null).
- **잔액 기준 시각(`feat/spend-balance-at`)**: `Plan.balance_at`(RFC 3339, 선택)은 `kept`를 센 시각이다. 있으면 `kept`는 그 시각의 잔액이고 화면은 그 이후의 결제·일정만 반영한다. 없으면 예전처럼 `kept`는 기간 시작 때 가진 돈. 형식이 틀리면 400.
- **결제 알림에 남은 돈(`feat/spend-balance-alert`)**: 텔레그램 알림 둘째 줄에 `남은 돈 X원 · 안전하게 쓸 수 있는 돈 Y원`이 붙는다(돈 계획이 있을 때만). 계산은 `spend.rs`의 `balance_from`·`balance_snapshot`이고 **화면(`tyange-money/src/lib/aggregate.ts`의 `balanceSeries`·`lowPoint`)과 같은 규칙**이라 둘을 함께 고쳐야 한다. 남은 돈 = 오늘 끝까지 반영한 잔액, 안전하게 쓸 수 있는 돈 = 오늘부터 기간 끝까지 예상 잔액의 최저점(음수 가능). `notify:false`인 가져오기(MCP 일괄 등록)는 예전처럼 알림이 없다.
- **카테고리 `커피` → `카페`(2026-12-09, 사용자 결정) + 시드 v3**: `init_db`가 결제·규칙·기준 데이터·한도의 `커피`를 `카페`로 옮긴다(여러 번 실행해도 같다, 한도는 이름만 바뀐다). 코드의 시드도 `카페`로 바꿨고 규칙 키워드 `커피`(글자)는 그대로다. **시드 v3**(`SEED_V3_RULES`, `spend_meta.seed_version` 3): 상가정보(소상공인시장진흥공단 상가(상권)정보 2026-09) 공공데이터와 이름을 대조해 `기타`로 떨어지던 가맹점을 규칙으로 올렸다 — 코리아세븐=편의점, 무인양품·알라딘·에프엠제이(온라인 패션 브랜드)=쇼핑, 후와후와·KFC·풀무원푸드앤컬처=외식, 네이버파이낸셜=간편결제, 우드스톤·놀숲·홍샘=카페. 코레일유통 자판기는 일부러 `기타`. 상가정보 사전을 서버에 상시 두는 안은 효과가 작고(실험: `기타` 18건 중 11건만 맞음, 법인·결제대행 이름은 엉뚱한 업종에 매칭) 분기마다 보안문자 다운로드가 필요해 채택하지 않았다 — 새 `기타`는 평가 보고서의 분류 제안으로 처리한다.
- **예산은 고정 금액으로만**(`feat/reports-budgets`): 예전의 퍼센트 예산(`limit_percent`)은 걷어냈다. 시작할 때 `limit_percent`가 남은 옛 행은 한도 없음으로 되돌린다(`init_db`). MCP `set_spend_limit`·`PUT /spend/limits`는 `monthly_limit`(원) 또는 생략(한도 없앰)뿐이다. 알림 문구는 늘 "이번 달".
- **취소·환불 기록(`feat/spend-cancel-records`)**: `POST /spend`의 `amount` 앞에 `-`를 붙이면(`"-3,000원"`) **음수로 기록**한다(`spend::parse_signed_amount`). 같은 가맹점이라 같은 카테고리로 분류되고, 이번 달·주 누적과 남은 돈에서 빠진다(예: 3,000원 결제 + -3,000원 취소 → 누적 0). 텔레그램 알림은 한도 경고 대신 `↩️ 취소 커피 -3,000원 (가맹점)`으로 시작한다. 0이나 부호만 있는 값은 400. MCP `record_spend`는 여전히 양수만 받는다(취소는 `delete_spend`).
- **미리 알림(`feat/spend-reminders`)**: 일정(`plan.items`)에 `remind_days`(실제 날짜의 며칠 전, 예 `[3,1]`, 1~30·서로 다른 값 최대 3개)와 `bizday`(`next` 비영업일이면 다음 영업일 — 출금, `prev` 이전 영업일 — 급여)를 주면 서버가 **텔레그램**으로 알린다. 실제 출금일 = 일정 날짜(매월 반복이면 그달 날짜, 짧은 달은 말일)를 `bizday`로 보정한 날(`spend::shift_business_day`). **공휴일은 `holiday-kr` crate**(한국천문연구원 특일 정보 내장, 대체·임시공휴일·근로자의 날 포함, 의존성·네트워크 없음, 저장소가 주 1회 데이터를 갱신해 패치 버전을 올림)를 쓴다 — 새 임시공휴일은 `cargo update -p holiday-kr` 후 배포하면 반영된다. crate가 다루는 범위(`holiday_kr::LAST_YEAR`, 2026-12 기준 2028)를 넘는 해는 주말만 쉬는 날로 보고 알림 끝에 그 사실을 적는다. 2026~2027은 공식 월력요항(`@hyunbinseo/holidays-kr`)과 46일이 모두 일치함을 확인했다. 작업(`spawn_reminder_worker`)은 10분마다 돌며 한국 시간 오전 9시 이후에만 보낸다. 알림 일수 `d`는 `d ≥ 남은 일수`이면 대상이라 **늦게 등록하거나 서버가 쉬어도 아직 안 보낸 알림은 한 번** 보낸다. 보낸 건 `spend_meta`의 `reminder:<제목>|<일정 날짜>|<d>` 키로 기록해 다시 보내지 않는다(먼저 기록→전송→실패하면 지워 재시도). 여러 건은 한 메시지로 묶는다. 메시지는 텔레그램 HTML 형식(`send_html`)이고, 일정에 `pay_to`(`은행명 계좌번호`)를 주면 입금 계좌·금액을 `<code>`로 실어 탭 한 번에 복사할 수 있다. 금액은 출금액 + 여유 1만 원을 천 원 단위로 올린 **입금 권장액**(`deposit_amount`, 이자가 일수에 따라 달라서 출금이 모자라지 않게)이다(계좌번호는 저장소가 아니라 운영 DB의 계획에만 둔다). 받는 곳은 `TELEGRAM_CHAT_ID`라서 그룹으로 바꾸려면 환경변수만 바꾼다. **대시보드 잔액에 영향이 없게 원리금은 종류를 `info`(알림)로 둔다**(다른 계좌에서 나가는 돈).
- **소비 평가 보고서·예산 추천(`feat/reports-budgets`)**: 모듈 `src/spend_reports.rs`(bin 전용), 표 `spend_report`(주기 첫날당 한 건, 마크다운 본문)·`spend_baseline`(기준 데이터). **평가 글은 서버가 쓰지 않는다 — Claude 스케줄러(원격 세션)가 MCP `get_cycle_analysis_data`로 숫자를 읽고 `save_spend_report`로 저장한다**(사용자 결정: 규칙 문장이나 외부 LLM API가 아니라 Claude 스케줄러). 주기 = 돈 계획 `cycle_start_day`(기본 10)일 시작~다음 달 전날, 보고서는 **주기 첫날 직전 주기**를 평가한다. `get_cycle_analysis_data`는 카테고리별 합계·건수·비중·예산 대비, 일별·요일별, 큰 결제, 3번 이상 간 가맹점, 앞 두 주기 비교, 예산 추천을 한 번에 준다. **합계(`totals.spent`)는 서버 결제 기록(`recorded`)과, 결제 기록이 시작되기 전 구간을 채운 기준 데이터의 일할 환산 근사치(`baseline_estimate`)의 합**이고, `coverage`가 기록 일수·기준 일수·데이터 없는 날수를 알려 준다(건별 정보는 결제 기록 구간만). `uncategorized_merchants`(분류가 안 돼 `기타`로 들어간 가맹점 이름·횟수, 금액 없음)로 Claude가 보고서 끝에 **분류 규칙 추가를 제안**한다(자동 등록은 하지 않고 사용자가 `add_spend_rule`로 결정). API: `GET /spend/reports`(목록)·`/spend/reports/:id`(본문), 권한 `reports:read`. **예산 추천**: 최근 90일(KST)의 소비(결제 기록 + 기준 데이터)를 월 환산해 평균 + 10%를 5,000원 단위로 올림(`spend_reports::recommend`), `GET /spend/budget-recommendation`(`budgets:read`), 한 번에 저장 `PUT /spend/limits`(`budgets:write`), MCP `get_budget_recommendation`·`apply_budget_recommendation`(추천 그대로 등록). **기준 데이터**(`spend_baseline`: 기간·카테고리·금액)는 서버에 결제 기록이 없던 기간(예전 카드 명세서)의 카테고리 합계로, **평균 계산에만** 쓰고 결제 기록·잔액에는 섞지 않는다(사용자 결정). 기간 안에서 고르게 쓴 것으로 보고 겹치는 날수만큼 환산하며, 결제 기록이 시작된 날 이전만 인정한다(이중 계산 방지). `GET /spend/notices`는 주기 첫날이면 직전 주기 보고서를, 매월 1일이면 예산 안내를 준다(화면 메인의 알림용, 권한이 없는 쪽은 비움). 새 권한: `reports:read`·`budgets:read`·`budgets:write`(파트너 기본 꺼짐).
- **권한(`자원:동작`)·파트너(`feat/permissions`)**: API 키 역할 `partner`(예: 와이프)는 **관리자가 준 권한만** 가진다. 권한: `kpi:read`(요약 카드)·**캘린더 층별 `calendar:spend`(날짜별 지출 합계)·`calendar:income`·`calendar:loan`(원리금)·`calendar:fixed`·`calendar:card`**(옛 `calendar:read`·MCP의 `calendar`는 다섯 개 전부로 펼침)·`analysis:read`·`payments:read`(결제 내역, 가맹점·카드 포함)·`checklist:read`·`checklist:approve`·`history:read`·`plan:write`(`spend::PERMISSIONS`; 부여 상태는 `spend_meta.partner_permissions` JSON, 없으면 기본값 = **체크리스트 보기·승인만**; 옛 `partner_sections`는 읽을 때 권한으로 옮겨 읽는다). `admin`·`dashboard` 키는 항상 전부. 서버는 엔드포인트마다 권한을 요구한다(`SpendApi::require`, 여럿이면 하나라도): `GET /spend`=kpi·calendar:spend·analysis·payments, `/spend/summary`·`/spend/limits`=kpi·analysis, `GET /spend/plan`=kpi·calendar:*·plan:write, `PUT /spend/plan`=plan:write, `/spend/audit`=history:read, `/spend/checklist`=checklist:read, 승인·취소=checklist:approve(+승인자 목록). **응답은 권한만큼만(필드 투영)**: `analysis:read`·`payments:read`가 둘 다 없으면 결제를 **날짜별 합계 한 줄**(`spend_id` 0, 시각 12:00, 카테고리·가맹점·카드 없음)로 합쳐 주고, `payments:read`가 없으면 `GET /spend`의 가맹점·카드를 비우고, 파트너의 `GET /spend/plan`은 입금 계좌(`pay_to`)를 빼고, `kpi:read`·`plan:write`가 없으면 **허용된 캘린더 층의 일정만**(`item_layer`, 화면 `layerOfItem`과 같은 규칙) 남기며 `kpi:read`·`plan:write`가 없으면 잔액·목표·보유금·기준 시각도 0으로 가린다. `GET /spend/permissions`가 이 키의 권한 전부를 주고(화면 메뉴·블록·버튼·로그인 확인), 옛 `GET /spend/sections`는 같은 값에서 계산해 한동안 유지한다. 켜고 끄기는 **MCP `list_partner_permissions`·`set_partner_permission`**(관리자 OAuth; `calendar`처럼 동작을 빼면 `:read`)이고 `spend_audit`에 '파트너 권한 변경'이 남는다. 파트너 키는 키 발급(HTTP `role: partner`)이나 기존 키의 `api_keys.user_role` 변경으로 만든다.
- **일정 표시 층(`layer`)**: 일정에 `layer`(`income`·`loan`·`fixed`·`card`)를 주면 캘린더가 그 층에 그린다(없으면 종류·제목으로 추정). 표시 전용이라 잔액 계산에는 영향이 없다. 카드대금 안에 이미 들어 있는 구독·통신·공과금은 `kind: info` + `layer: fixed`로 둬서 이중으로 빠지지 않게 한다.
- **목표 잔액 자동 끄기**: 계획의 종료일(`period_end`)이 한국 시간 오늘보다 앞이면 `allowance_target`을 0(끔)으로 되돌리고 `spend_audit`에 `시스템 / 목표 잔액 끔`을 남긴다(`spend::expire_target`). `GET /spend/plan`이 읽을 때마다, 그리고 미리 알림 작업이 10분마다 부른다. 종료일 당일까지는 유지.\n- **출납 체크리스트(`feat/spend-checklist`)**: 일정에 `checklist: true`를 주면 그 항목의 **회차마다**(키 = `제목|일정 날짜`, 실제 날짜는 영업일 보정 후) 승인을 모은다. `GET /spend/checklist?from&to`(실제 출금일 기준, 기본 이번 달), `POST /spend/checklist/approve`·`/unapprove`(`{key}`). **승인자는 `spend_meta`의 `approvers`**(JSON `[{"key":"API 키 이름","label":"표시 이름"}…]`)에 적힌 API 키뿐이고(키 이름으로 식별, JWT 로그인·다른 키는 목록만 봄), **모든 승인자가 승인해야 `confirmed`**다. 이름·키 이름은 코드가 아니라 운영 DB에만 둔다. 승인은 `spend_check` 표(`check_key`,`actor`,`at`), 변경은 `spend_audit`에 남긴다. 키가 체크리스트에 없는 회차면 400.
- **대시보드 키·변경 기록(`feat/spend-audit-dashboard-key`)**: 키 역할 `dashboard`(`API_KEY_ROLES`)를 더했다. 이 역할과 `admin`만 위 대시보드 API(`ensure_dashboard`)를 쓰고, 결제 기록 `POST /spend`·글·이미지·키 관리는 안 된다. MCP `create_dashboard_key`로 발급한다(`create_api_key`는 `spend` 전용 그대로; 관리자 키는 MCP로 못 만든다). `AuthenticatedUser.api_key_id`가 키 인증일 때 채워져 변경 기록의 "누가"가 `키:<이름>`이 된다(JWT는 `계정:<아이디>`).
  변경 기록은 `spend_audit`(at UTC·actor·action·summary≤200자)이고 `GET /spend/audit?limit`(기본 50·최대 200, 최신순)로 본다. **금액 같은 값은 요약에 싣지 않는다.** 남기는 곳: `PUT /spend/plan`, MCP `set_spend_limit`·`add_spend_rule`·`delete_spend`·`create_dashboard_key`(actor는 `MCP …`). 기록 실패는 본 작업을 막지 않는다.
- 아직 안 한 것: 텔레그램 웹훅(`/week`, `/limit`, `chat_id` 허용 목록), 단축어 쪽 중복 방지, 환불(음수) 처리 — 금액은 숫자만 읽어 양수로 기록된다.

## 현재 상태
- 운영 중
- **배포는 GitHub Actions(`.github/workflows/deploy.yml`)** (2026-11 확인). Forgejo 워크플로는 지웠고, 2026-11-27에 Forgejo 서버(git.tyange.com)와 러너·`ci-cache`도 서버에서 걷어냈다 — 아래 Forgejo·러너 캐시 이야기는 옛 기록이다.
  master push·수동 실행에서 빌드 → 서비스 중지 → SCP → 시작. **PR에서는 빌드만 하고 배포 4단계는 건너뛴다**(`if: github.event_name != 'pull_request'`).
  예전엔 조건이 없어서 PR #1(`feat/poketry`)을 여는 순간 그 브랜치가 production에 배포됐다. GitHub는 `pull_request` 실행에 PR 브랜치의 워크플로 파일을 쓴다.
  `gh`는 `~/_dev/.envrc`의 `GH_CONFIG_DIR=~/.config/gh-personal`(개인 계정 `tyange`)로 써야 한다 — 기본 설정은 회사 계정이라 이 저장소에 읽기 권한뿐이다.
- **API 키(개인 액세스 토큰)** (2026-10, `feat/api-keys`): `tyange` CLI 같은 클라이언트가 **비밀번호를 들고 있지 않고** CMS를 쓰게 하려고 다시 도입했다.
  (예전에 한 번 만들었다가 "CMS는 포스트·포트폴리오 운영에 집중"하며 걷어낸 기능이다 — 운영 DB의 `api_keys` 표가 그 흔적이고, 같은 모양으로 `init_db`가 만든다.)
  모듈 `src/auth/api_key.rs`, 엔드포인트 `openapi.rs::ApiKeysApi`, 테스트 `routes/api_keys_test.rs`(통합 9 + 단위 5).
  - 키는 `tyk_<조회용 12자>_<비밀 52자>`(무작위 208비트). **서버는 SHA-256 해시만 저장**하고 원문은 만들 때 한 번만 응답한다. 조회용 12자로 행을 찾고 해시를
    상수 시간으로 비교한다(키가 무작위라 bcrypt 같은 느린 해시는 필요 없다). 폐기는 행을 지우지 않고 `revoked_at`을 채운다. 마지막 사용 시각은 1분에 한 번만 갱신.
  - API: `POST /admin/api-keys`(`{name 1~50자, role admin|user}` → 원문 포함 응답), `GET /admin/api-keys`(내 키 목록, 원문 없음), `DELETE /admin/api-keys/:id`(폐기).
    **전부 로그인 JWT로만 된다(`SessionGuard`)** — 키로는 키를 만들거나 폐기할 수 없다. 그래야 키가 새도 새 키를 불려 버티지 못한다(`a_key_cannot_manage_keys`가 고정, 변이 검사로 확인).
    사용자당 살아 있는 키는 20개까지. 남의 키는 목록·폐기 모두 안 보인다.
  - **`AuthGuard`(`#[OpenApi]` 라우트 전체)는 JWT와 키를 둘 다 받는다.** `Authorization: Bearer <토큰>`과 예전 방식(토큰만)을 모두 읽는다. 키 확인에는 요청 데이터에 실린
    `ApiKeyVerifier`가 필요하다 — lib 크레이트의 타입이라 `AppState`와 따로 `main.rs`에서 `.data(api_keys)`로 싣는다(없으면 키는 인증되지 않는다).
    **plain poem으로 남은 라우트(`/me`, `/admin/add-user` 등)의 `Auth` 미들웨어는 JWT만 받는다.** 키가 필요한 새 라우트는 `#[OpenApi]`로 만들 것.
  - `role`: `admin` 키는 관리 API까지, `user` 키는 글·이미지 쓰기만(`ensure_admin`이 403). CLI에는 admin이 필요하다.
  - tyange-cms의 `/api-keys` 화면에서 만들고 폐기한다. CLI는 `tyange auth login`으로 저장한다(`tyange-cli/CLAUDE.md`).
  - `LISTEN_ADDR`(기본 `0.0.0.0:8080`)로 포트를 바꿀 수 있다 — 로컬에서 8080이 다른 프로그램과 겹칠 때만.
  - **글 삭제 버그 수정 (2026-10, `fix/delete-post-foreign-keys`)**: `DELETE /post/delete/:id`가 `DELETE FROM posts`만 실행해서 글을 참조하는 행 때문에 외래키 오류(500)로 실패했다.
    ① 새 DB의 `post_tags`에는 `ON DELETE CASCADE`가 없었다(운영 DB에는 있어 스키마가 어긋나 있었다) → `init_db`를 운영과 같게 맞췄다.
    ② **`images.post_id` 외래키는 운영에도 cascade가 없어서, 이미지가 연결된 글은 운영에서도 못 지웠다** → 핸들러가 한 트랜잭션으로 `post_tags` 삭제 + `images.post_id = NULL`(파일과 행은 남기고
    연결만 끊음) + `posts` 삭제를 한다. 글이 없으면 404이고 아무것도 안 바뀐다. 테스트 `routes/post_delete_test.rs`(6개)가 변이 검사 3종(핸들러만/스키마만/둘 다 되돌림)으로 확인됐다.
    옛 `routes/delete_post.rs`(등록 안 된 죽은 코드, 테스트만 참조)는 그대로 둔다 — 같은 결함이 있지만 서빙되지 않는다.
- **Claude 커넥터(원격 MCP)** (2026-11, `feat/mcp-connector`): 아이폰 Claude 앱 등에서 "Craft 문서를 블로그에 올려줘"처럼 쓰려고 만들었다.
  모듈 `src/mcp.rs`(+`mcp/{tools,oauth,tokens,images,tests}.rs`), 글 저장 로직은 HTTP 라우트와 같은 `src/posts.rs`(권한·태그까지).
  - **켜는 조건**: `MCP_PUBLIC_URL`(예: `https://mcp.tyange.com`, 서브도메인 — 사용자 결정)과 `MCP_OAUTH_CLIENT_ID`(워크플로 기본 `tyange-claude`). 워크플로는 repo variable `MCP_PUBLIC_URL`이 있을 때만 켜고,
    그 주소를 `PASSKEY_RP_ORIGIN`에 덧붙이며, main.rs는 CORS 허용 origin에도 넣는다(승인 화면이 같은 출처로 패스키 POST를 하는데 Origin이 붙어 빠지면 403 — 로컬에서 실제로 막히는 걸 확인하고 고침).
  - **MCP**: `/mcp`, `rmcp` 3.12 Streamable HTTP를 무상태·JSON 응답으로 poem에 tower 호환으로 붙였다. 도구: `list_posts`·`get_post`·`list_tags`(읽기 전용 표시),
    `create_post`(기본 **draft**, 공개는 사용자가 분명히 말할 때만)·`update_post`(바꿀 필드만, `tags`를 보내면 전체 교체)·`set_post_status`·`delete_post`(파괴적 표시 +
    `confirm_title`에 제목, 제목 없으면 본문 앞 30자를 정확히 넣어야 지움 — 사용자 결정). 실패는 프로토콜 오류가 아니라 `isError` 결과로 돌려준다.
    포트폴리오(2026-11): `list_portfolio_sections`·`get_portfolio_section`(읽기 전용)·`update_portfolio_section`(섹션 통째 교체, 파괴적 표시).
    교체는 **읽었을 때의 `updated_at`을 `base_updated_at`으로 보내야만** 저장한다(빠뜨린 항목으로 덮어쓰기·tyange-cms에서 고친 걸 덮어쓰기 방지, 섹션이 없으면 생략).
    검증은 HTTP와 같은 `src/portfolio.rs::validate_portfolio_section`(구조체로 파싱해 다시 직렬화 — 모르는 키는 버려짐). 섹션별 JSON 모양은 도구 설명에 있다.
    포트폴리오 전체 교체·삭제는 넣지 않았다. tyange-dev는 빌드 때 읽으므로 그 사이트를 다시 배포해야 반영된다(자동 재배포 없음).
  - **인증(OAuth 2.1, 이 서버가 인가 서버)**: Claude 개인 플랜은 OAuth 또는 인증 없음만 되고 고정 헤더는 일부 조직 베타라 OAuth가 필수였다. 보호 자원 메타데이터(`/.well-known/oauth-protected-resource[/mcp]`),
    인가 서버 메타데이터(`/.well-known/oauth-authorization-server`, `openid-configuration`), `/oauth/authorize`(패스키 승인 화면 → 기존 `/passkeys/login/*`의 로그인 JWT를
    `/oauth/authorize/approve`에 넘기면 admin일 때 코드 발급. **승인은 패스키로만** — 사용자 결정), `/oauth/token`(코드 + PKCE S256, 리프레시 회전). 클라이언트는 미리 정한 공개 클라이언트 하나뿐(DCR·CIMD 없음 —
    Claude 커넥터 설정의 "Use your own OAuth client"에 id만 넣고 secret은 비운다). 리다이렉트는 `https://claude.ai|claude.com/api/mcp/auth_callback`만. 코드 5분·액세스 1시간·리프레시 60일,
    모두 해시만 저장(`mcp_oauth_codes`·`mcp_oauth_tokens`), 토큰은 `resource`(= `<MCP_PUBLIC_URL>/mcp`)에 묶인다. `/mcp`는 토큰 없으면 401 + `WWW-Authenticate: Bearer resource_metadata=…`, admin 아니면 403.
    서브도메인을 쓰는 이유: Claude가 인가 서버 정보를 도메인 루트의 `/.well-known/`에서 찾아서 `tyange.com/api/cms` 아래로는 확실하지 않다.
  - **이미지**: `create_post`·`update_post`가 본문 `![…](https://…)`를 내려받아 저장하고 주소를 `MCP_IMAGE_BASE_URL`(기본 `https://tyange.com/api/cms`)+`/images/…`로 바꾼다(지운 Craft 동기화와 같은 방식).
    실패한 그림은 원래 주소를 두고 결과 `images.warnings`로 알린다. SSRF 방지: https만, 풀린 주소 중 하나라도 내부망이면 거부, 검사한 IP로 연결 고정, 리다이렉트 3번·https·도메인만.
  - 리다이렉트는 claude.ai/claude.com 콜백 + **루프백**(`http://localhost|127.0.0.1|[::1]:<포트>/…`, RFC 8252) — 맥의 Claude Code도 OAuth로 붙을 수 있다
    (`claude mcp add --transport http tyange <MCP_PUBLIC_URL>/mcp --client-id tyange-claude` 식. Claude Code 플래그는 그쪽 문서 확인).
  - **로컬에서 도구 써 보기**: `scripts/mcp-local.sh serve` → `scripts/mcp-local.sh token`이 출력하는 `claude mcp add … --header "Authorization: Bearer …"` 실행.
    OAuth·패스키 없이 로컬 DB(`./data/mcp-local`)에 토큰을 직접 넣는다. 패스키·수집 작업은 끈 채로 뜬다.
  - 테스트 18개(`mcp/tests.rs`, `mcp/images.rs`): OAuth 흐름과 거부 경우, 루프백, 도구 호출 전체, 가짜 이미지 서버. 보안 검사 16종을 하나씩 빼는 변이에서 모두 실패 확인.
  - **admin 패스키 첫 등록(비밀번호 없이)**: `scripts/mcp-setup-code.sh [user_id, 기본 tyange]`가 `ssh lightsail`로 운영 DB `mcp_passkey_setup_codes`에
    15분 일회용 코드(해시만)를 넣고 `https://mcp.tyange.com/oauth/passkey-setup?code=…` 주소를 출력한다. 그 화면에서 패스키를 만들면 admin에 등록되고 코드는 지워진다.
    SSH 접속(1Password 키)이 본인 확인이다. 기기 교체·분실 때도 같은 방법. 계기: 2026-11 첫 연결 때 admin 계정에 패스키가 0개였다(1Password의 패스키는
    gotolib 계정 `gl-…` 것이라 로그인은 되고 승인에서 막혔다). 패스키 등록 로직은 `routes::passkeys::{start,finish}_registration`으로 꺼내 HTTP·이 화면이 같이 쓴다.
    `/login`에는 이때 IP당 분당 20회 제한을 걸었다.
  - **배포에 필요한 사람 작업**: DNS(`mcp.tyange.com`) → nginx server 블록(TLS, `proxy_pass http://127.0.0.1:8080`) → repo variable `MCP_PUBLIC_URL` → 배포 →
    admin 계정에 패스키가 있어야 승인 가능 → 맞춤 커넥터 추가(URL `<MCP_PUBLIC_URL>/mcp`, 고급 설정에서 OAuth 클라이언트 id). claude.ai 웹뿐 아니라
    **iOS 앱에서도 추가할 수 있다**(사용자 확인). 모바일도 같은 리다이렉트 `https://claude.ai/api/mcp/auth_callback`을 쓰고, 패스키 RP ID가 `tyange.com`이라 하위 도메인 승인 화면에서도 동작한다.
- **Craft 폴더 → 포스트 동기화는 제거했다** (2026-11, `chore/remove-craft-sync`). Craft `CMS` 폴더를 폴링해 lovelog 짧은 글로 올리던 기능
  (`src/craft_sync.rs`, `/admin/craft/sync`·`/admin/craft/status`, 표 `craft_sync_posts`·`craft_sync_images`). 글 올리기를 Claude 커넥터로
  하기로 해서 걷어냈다(사용자 결정). 동기화가 만든 글은 남기고, 두 표는 `init_db`가 `DROP TABLE IF EXISTS`로 지운다. 워크플로의 `CRAFT_*` 환경변수도 뺐다
  (GitHub secret `CRAFT_API_URL`·vars `CRAFT_SYNC_*`는 저장소 설정에 남아 있으니 필요하면 지울 것). 코드는 git 히스토리에 있다 —
  특히 Craft 이미지 블록을 내려받아 `store_image_from_reader`로 저장하고 주소를 `CRAFT_SYNC_IMAGE_BASE_URL`+`/images/…`로 바꾸던 부분은
  커넥터의 `create_post`에서 다시 쓸 만하다(`git show master:src/craft_sync.rs` — 머지 전이면 `origin/master`).
- **gotolib 찜 소장 알림 (Web Push)** (2026-10, `feat/gotolib-push`): 찜 목록의 책이 '자주 가는 도서관'에 **미소장 → 소장**으로
  바뀌면 알린다. 모듈 `src/gotolib_push.rs`(+`gotolib_push/tests.rs`), 라우트 `routes/gotolib_push.rs`. 크레이트는
  `web-push-native`(요청만 만들고 전송은 reqwest; OpenSSL 불필요 — 옛 `web-push`+isahc는 쓰지 않는다).
  - **대상은 패스키(동기화) 계정만**: 서버는 동기화 문서(`gotolib_sync.data`)의 `watchlist`(isbn13·title)와 `favLibraries`(libCode·libName)를
    읽는다. 앱의 문서 모양이 바뀌면 `parse_targets`를 같이 고칠 것.
  - API: `GET /gotolib/push/key`(공개, VAPID 공개 키), `POST /gotolib/push/subscribe`·`unsubscribe`·`test`(로그인). 꺼져 있으면 503.
    **구독 endpoint는 알려진 푸시 서비스 호스트(fcm.googleapis.com, push.apple.com, push.services.mozilla.com, notify.windows.com)만 받는다** —
    서버가 그 주소로 POST를 보내므로 SSRF 방지다. 계정당 구독 5개(넘으면 오래된 것부터 삭제), 410/404나 5번 연속 실패한 구독은 삭제.
  - 수집 작업 한 개가 12시간마다(`GOTOLIB_PUSH_INTERVAL_HOURS`; 마지막 실행 시각은 DB `gotolib_push_runs`에 있어 재시작해도 주기를 지킨다)
    (책, 도서관)마다 `bookExist`를 **우리 nginx 프록시(`GOTOLIB_LIBRARY_BASE`, 기본 https://gotolib.tyange.com/api/library/)로** 부른다 — 키가
    nginx에만 있어서다. 라운드당 상한 300회(`GOTOLIB_PUSH_MAX_CHECKS`), 같은 쌍은 계정이 달라도 한 번. **도서관 정보나루의 일일 호출 한도는
    확인하지 못했다**(앱의 직접 조회와 같은 키를 쓴다) — 한도 오류가 보이면 주기를 늘릴 것.
  - 알림 조건: 지난번 상태가 **미소장**이었던 쌍이 소장이 됐을 때만. 처음 보는 쌍은 상태만 기록(이미 소장인 책을 쏟아내지 않는다). 모든 기기에
    전달이 실패하면 상태를 바꾸지 않아 다음 라운드에 다시 시도. 4권 이상이 한꺼번에 소장되면 한 통으로 합친다.
  - VAPID 키는 서버가 처음 켜질 때 만들어 `VAPID_KEY_PATH`(기본 `./data/vapid_private.key`, 권한 600)에 보관한다 — 비밀값을 배포 설정(GitHub secrets)에 두지 않으려고.
    **이 파일을 잃으면 기존 구독이 못 쓰게 되어 앱이 다시 구독해야 한다**(백업 대상). 표: `gotolib_push_subscriptions`·`gotolib_watch_state`·`gotolib_push_runs`
    (이 DB를 쓰는 다른 앱의 `web_push_*`와 겹치지 않게 gotolib_ 접두). 비활성 계정 정리에 두 표도 포함.
  - **기본 켜짐**: 배포 워크플로가 `GOTOLIB_PUSH_ENABLED`에 vars가 없으면 `true`를 넣는다. 끄려면 vars `GOTOLIB_PUSH_ENABLED=false` + 재배포.
  - 테스트: 가짜 푸시 서비스·가짜 도서관 API(로컬 poem 서버)로 암호화·VAPID 서명·복호화(`web_push_native::decrypt`)까지 검증한다. 변이 검사 8종
    (처음 보는 쌍 알림, 호스트 허용 목록, 전달 실패 시 상태 갱신, 호출 상한, 중복 제거, 410 삭제, 상태 정리, 남의 구독 삭제)로 확인함.
- **gotolib 책 표지** (2026-10, `feat/gotolib-covers`): ISBN으로 알라딘 상품 페이지(`/shop/wproduct.aspx`)의
  `og:image`를 찾아 **200px 안팎의 JPEG 썸네일로 줄여 `COVERS_DIR`(기본 `./data/covers`)에 저장**한다. 모듈
  `src/covers.rs`(+`covers/tests.rs`), 라우트 `routes/gotolib_covers.rs`. 원본은 저장하지 않는다.
  - `GET /gotolib/covers?isbn=A,B,C`(로그인 없음, 최대 50개, IP 분당 60·시간당 600): DB만 보고 `ok`(+`url`)/`pending`/
    `missing`을 돌려준다. 모르는 ISBN은 수집 대기로 등록하되 큐(`COVER_QUEUE_MAX`, 기본 500)가 차면 등록하지 않는다.
    잘못된 ISBN이 하나라도 있으면 400. **알라딘 호출은 하지 않는다.** 이미지는 `/gotolib/cover-images/<isbn>.jpg`
    (정적 제공, 30일 캐시, 폴더 목록 없음).
  - **알라딘 호출은 수집 작업 한 개(`covers::run_worker`)만 한다.** 3초 이상 간격(환경 변수로 늘릴 수만 있음), 동시 1건,
    `User-Agent`는 `gotolib-covers/0.1 (+연락처)`(연락처는 `COVER_CONTACT`, 없으면 https://gotolib.tyange.com). **403/429면 작업 전체가 6시간 쉰다**(행 하나의 실패가 아니라
    막힘으로 본다). 표지 없음은 30일 뒤 재확인, 일시 오류는 10분부터 두 배씩(최대 12시간) 5번 뒤 `missing`.
    og:image는 `https://image.aladin.co.kr/product/…`만 믿는다(다른 호스트는 받지 않는다). `/search/`·`/ttb/`·
    `/account/` 등 알라딘 robots.txt가 막는 경로는 부르지 않는다. 약관에 자동 수집 금지 조항이 없음을 사용자가 확인함.
  - **코드는 `COVER_FETCH_ENABLED=true`일 때만 돈다**(`COVER_CONTACT`는 선택). 배포 워크플로는 vars가 없으면 `true`를 넣는다(기본 켜짐). 배포는 `.github/workflows/deploy.yml`이
    GitHub vars(`COVER_FETCH_ENABLED`, 선택으로 `COVER_CONTACT`·`COVERS_DIR`)로 `.env`에 넣는다 — 끄려면 vars `COVER_FETCH_ENABLED=false`를 만들고 다시 배포한다.
    이미 저장된 썸네일은 계속 제공된다. 서버가 1.9GB라 작업은 동시 1건, 이미지 변환은 `spawn_blocking`.
  - 테스트: 가짜 알라딘(로컬 poem 서버, `SourceConfig.allow_http`)으로 정상/표지 없음/403/500/이미지 아님/외부 호스트를
    검증한다. **실제 알라딘을 부르는 테스트는 만들지 않는다.** 변이 검사(검사 숫자·호스트 검증·막힘 처리·큐 상한·확대 방지)로 확인함.
  - 주의: 이 워크플로는 `pull_request`에도 걸려 있어 PR을 열면 빌드 후 **배포 단계까지** 돈다(기존 동작). 이 브랜치로 PR을 열지 말 것.
  - **책 상세 (2026-11)**: 모듈 이름이 `covers` → `book_info`로 바뀌었다(썸네일은 `book_info/cover.rs`, 상세 파싱은 `book_info/details.rs`).
    같은 상품 페이지 한 번에서 제목·부제·사람(`[{name, role}]`, 역할은 페이지 표기 그대로)·출판사·출간일·원제·판본(전자책 탭 유무)·
    쪽수·판형·무게·기타 항목(예: "양장본")·**분류 여러 줄**·형식어를 뽑아 표 `book_details`에 둔다(JSON 배열 열: people·extra_info·categories).
    **전자책 상품 페이지는 상세를 쌓지 않는다**(사용자 결정) — 표지만 저장한다(서재의 전자책 표지용). 표지는 `CoverMainImage`를 먼저, 없으면 og:image.
    `book_covers.category_path·form_hint·pages`는 상세 이전 값이라 더 쓰지 않고 `GET /gotolib/book-info`가 상세 없는 행의 대체값으로만 읽는다.
    `book_covers.is_ebook`이 NULL인 옛 `ok` 행은 큐가 빌 때 한 건씩 다시 받아 상세를 채운다(표지·상태는 그대로, 일시 오류면 12시간 뒤 재시도).
    응답은 camelCase(`categories`, `people`, `pubDate`, `originalTitle`, `hasEbook`, `extraInfo` …). `category`(첫 줄)는 배열을 읽기 전 앱 배포를 위한 값이라 나중에 지운다.
    테스트 `book_info/details/tests.rs`는 2026-11-05에 뜬 실제 페이지 조각(번역서·분류 두 줄·양장본·전자책)으로 검증한다.
  - **YES24 장편/단편 분류 (2026-11)**: `book_info/yes24.rs`(+`yes24/tests.rs`), 표 `yes24_books`(키: YES24 상품번호, ISBN은 상품 페이지에서)·`yes24_scan`(분류별 진행).
    YES24 "한국 장편소설"(`001001046001002`)·"한국 단편소설"(`001001046001001`) 목록 조각 `/product/category/CategoryProductContents?…&order=RECENT`을
    읽어 **17개 대상 출판사 책만** 저장하고(목록은 gotolib `novelClassify.ts`의 `TARGET_PUBLISHERS`와 같다 — 함께 고친다), 그 책들만 상품 페이지
    `/product/goods/번호`의 `books:isbn` 메타로 ISBN을 채운다. `GET /gotolib/book-info`가 ISBN으로 찾아 `yes24Form`("장편"/"단편")을 준다(알라딘 행이 pending이어도).
    - 처음엔 두 분류를 1쪽부터 끝(또는 2000-01 이전 책)까지 백필하고, 끝나면 6시간마다 앞쪽만 다시 본다(아는 책만 나오는 쪽 또는 10쪽에서 멈춤).
      상품 페이지(ISBN)가 목록보다 먼저다. 진행은 `yes24_scan`에 있어 재시작해도 이어간다.
    - 알라딘 수집과 별도 작업이다(호스트가 달라서). 동시 1건, 기본 5초 간격(`YES24_FETCH_INTERVAL_SECS`, 최소 3), 403/429면 6시간 쉼,
      목록 일시 오류면 그 분류만 10분 쉼. `User-Agent`는 알라딘과 같은 `gotolib-covers/0.1 (+연락처)`.
    - robots.txt가 막은 경로(검색, `JsonGoodsList`, `display/018` 등)는 부르지 않는다. 이용약관에 자동 수집 금지 조항은 없고 제18조가
      지적재산권 침해·업무 방해를 금지해서, 사실 정보(제목·부제·저자 표기·출판사·출간 연월·ISBN·분류)만 저장한다(소개글·표지·리뷰·가격 X).
    - **기본 켜짐**: 배포 워크플로가 vars가 없으면 `YES24_FETCH_ENABLED=true`를 넣는다. 끄려면 vars `YES24_FETCH_ENABLED=false` + 재배포.
    - `db.rs`는 lib 크레이트에도 들어가서 `book_info`를 못 본다 — 그래서 `yes24_scan`의 초기 행(두 분류 번호)을 SQL에 직접 적어 뒀다.
    - gotolib "한국문학" 탭 목록은 **`GET /gotolib/korean-novels?year=YYYY`** 하나에서 온다(2026-11, 사용자 결정: 알라딘이 아니라 YES24 수집으로).
      `yes24_books`의 장편·ISBN 있는 행만, 최근 달·최근 상품 순, 같은 ISBN은 하나만(`yes24::novels_of_year`). 예전에는 NL 서지 전자책 레코드를
      후보로 삼고 `book-info`의 `yes24Form`으로 걸렀는데, 전자책 ISBN이 섞여 종이책이 아닌 책이 끼었다. 앱은 이제 NL 서지를 전자책 배지에만 쓴다.
      `GET /gotolib/book-info`(`enqueue=false` 포함)는 남아 있지만 이 탭은 더 부르지 않는다.
      `form=novel`(기본, 파라미터 이전 앱 호환)·`form=short`(단편)·`form=poem`(시, YES24 "한국 시" `001001046014003`, 2026-11 추가)로 장르를 고른다 — 주소에 한글을 넣지 않으려고 영문 값. 그 밖의 값은 400.
      앱의 장르 칩은 `koreanGenres.ts` 배열 하나에서 나오므로, 장르(예: 한국 시)를 늘릴 때는 그 배열·`parse_form`·YES24 수집 분류를 함께 늘린다.
- **패스키(WebAuthn) 로그인 + gotolib 동기화 추가** (2026-10, `feat/passkeys`). `webauthn-rs`(0.5,
  `conditional-ui` feature = discoverable 로그인용). 로그인 검증이 끝나면 기존 `issue_login_response()`로
  같은 JWT를 발급하므로 `Auth`/`AuthGuard`는 바뀐 게 없다. 모듈: `src/passkey.rs`(설정·진행 중인 의식
  상태, lib+bin 양쪽에 `mod` 선언 필요), `routes/passkeys.rs`, `routes/gotolib_sync.rs`.
  - 의식 상태(`PasskeyRegistration`/`DiscoverableAuthentication`)는 **메모리**에 5분 보관하고 한 번 꺼내면
    폐기한다. 단일 프로세스라 DB 직렬화(`danger-allow-state-serialisation`)를 쓰지 않았다 — 서버를
    여러 대로 늘리면 `login/start`와 `finish`가 다른 인스턴스로 갈 수 있어 깨진다.
  - 등록 옵션에 `residentKey: preferred`를 덧붙인다(webauthn-rs의 passkey 등록은 레지던트 키를 요구하지
    않는다). 동기화 패스키(iCloud·Google·1Password)는 알아서 discoverable이지만 보안 키는 요청해야 만든다.
    그래도 discoverable이 아닌 자격 증명은 사용자명 없는 로그인이 안 되므로 비밀번호 로그인은 복구용으로 남긴다.
  - 테스트는 `webauthn-authenticator-rs`의 `SoftPasskey`(dev-dependency)로 실제 서명 검증을 거친다. 이
    인증기는 레지던트 키가 없고 응답에 user handle을 안 채워서, 테스트가 allowCredentials와 user handle을
    직접 채운다(`passkeys_test.rs` 주석). origin 불일치 거부는 변이 검사로 확인했다.
  - `PASSKEY_RP_ID` 미설정이면 전부 503(기능 꺼짐). 운영 환경변수는 README "패스키 환경변수".
- **gotolib 전용 계정(가입)** (2026-10-02): `POST /passkeys/signup/{start,finish}`로 이메일·비밀번호 없이
  패스키만으로 계정을 만든다(`users.user_role = 'gotolib'`, `password NULL`, `user_id = gl-<uuid>`).
  - **블로그·CMS와 `users` 테이블을 공유**하므로, 글·이미지를 쓰는 엔드포인트(`/post/upload`·`update`·
    `delete`, `/upload-image`, `/images/upload`)에 `ensure_content_writer`(admin·user 허용 목록)를 걸었다.
    새 역할이 생겨도 기본값이 '쓸 수 있음'이 되지 않게 **허용 목록**으로 막는다. 이전에는 로그인만 되면
    누구나 글을 올릴 수 있었고, 공개 `/signup`이 열려 있던 동안 그 구멍이 실제로 열려 있었다.
    새 라우트에 `AuthGuard`만 걸고 역할 확인을 빼먹지 않도록 주의.
  - 상한: 계정 총량(`GOTOLIB_MAX_ACCOUNTS`), 가입 IP 속도 제한, 동기화 문서 512KB, 365일 비활성 계정 정리
    (`db::purge_inactive_gotolib_accounts`, 시작 시 + 24시간마다). 서버가 저장하는 건 사용자당 JSON 하나.
  - 가입 챌린지(`Pending::Signup`)와 기존 '패스키 추가'(`Pending::Register`)는 서로 바꿔 쓸 수 없다(테스트로 고정).
  - `GET /gotolib/sync`는 `ETag`/304를 지원한다(클라이언트의 전송량을 줄이려고).
  - **패스키 표시 이름**: gotolib 계정의 패스키는 WebAuthn `user.name`/`displayName`을 `gotolib`으로 보낸다
    (`GOTOLIB_PASSKEY_NAME`). 패스키 선택 창(iOS·macOS·Chrome)이 이 값을 그대로 보여주는데, 예전엔 계정 id
    `gl-8d9fd7414a28…`가 나와서 알아볼 수 없었다. 계정은 `user.id`(사용자 핸들)로 구분하므로 이름이 같아도
    로그인에는 영향이 없다. **이미 만든 패스키의 이름은 바뀌지 않는다**(기기에 저장된 값) — 같은 계정에 새 패스키를
    만들면(같은 RP·사용자 핸들) iCloud 키체인은 이전 것을 덮어쓰고 이름도 새 값이 된다. 블로그·CMS 계정(user·admin)은
    예전처럼 아이디를 이름으로 쓴다.
- 공개 `POST /signup` 제거 (2026-10). 동기화 저장소가 생기므로 아무나 계정을 만들 수 없게 닫았다.
- `portfolio_pdf` 포트폴리오 섹션 추가 (2026-10) — tyange-cms `/portfolio-pdf`(PDF 포트폴리오 편집기)가 쓰는 문서.
  `PUT /portfolio/sections/portfolio_pdf`로 저장하고, 새로 만든 **`GET /portfolio/sections/:section_key`**(관리자
  전용, `AuthGuard` + `ensure_admin`)로 읽는다. 공개 `GET /portfolio` 조립부는 알 수 없는 섹션을 무시해서
  `portfolio_pdf`은 공개 응답에 섞이지 않는다(테스트로 고정). 검증은 `{ theme, pages: [{ id, template, dark, data }] }`
  모양과 페이지 40장·직렬화 256KB 상한·id 비어 있음/중복만 본다 — `data`는 템플릿마다 달라 구조를 안
  본다(렌더링은 프론트엔드 담당). 테스트 3개(`portfolio_routes_test.rs`) 추가로 48개.
- `/admin/posts` 목록에만 `excerpt`(본문 앞 300자, 마크다운 원문) 추가 (2026-09). tyange-cms 목록에서
  제목 없는 짧은 글을 구분하려고 쓴다. `PostItem.excerpt`는 `Option`이고 비어 있으면 JSON에서 빠지므로
  `/posts`·`/posts/search-with-tags` 응답 모양은 그대로다.
- 포스트 응답(`PostItem`/`Post` — `/posts`, `/admin/posts`, `/posts/search-with-tags`, `/post/:id`,
  수정 응답)에 `created_at` 추가 (2026-09). lovelog가 하루에 여러 개 올라가는 짧은 글에 시각을
  찍으려고 쓴다(`published_at`은 날짜뿐이고 블로그·dev·love가 그 모양에 기대고 있어 건드리지 않음).
  SQLite `CURRENT_TIMESTAMP`(UTC)를 `strftime`으로 `2026-09-24T10:18:26Z` 모양으로 내보내고,
  파싱 안 되는 옛 값은 `''`로 떨어뜨린다 — 한 행 때문에 목록 전체가 디코드 실패하지 않게.
  글을 처음 저장한 시각이라 수정할 수 없다.
- 포트폴리오 DB를 단일 JSON(content TEXT) → 섹션 테이블(portfolio_section)로 분리 (2026-04-13)
  - portfolio (마스터): portfolio_id, slug, created_at
  - portfolio_section: section_id, portfolio_id, section_key, content(JSON), created_at, updated_at
  - 사용 중인 섹션: meta, identity, featured_projects, career
  - 섹션별 개별 업데이트 엔드포인트: PUT /portfolio/sections/:section_key
  - 기존 API 응답 형태(PortfolioResponse)는 하위 호환 유지
- 이미지 업로드 공통 코어 분리 (2026-07-15)
  - services::image_storage::store_image: 매직 바이트 포맷 검증(png/jpg/gif/webp, SVG 제거), 크기 상한 스트리밍 읽기, 확장자는 판별된 포맷에서 도출
  - POST /images/upload (인증, 10MB)
  - images 테이블에 uploader_ip, status 컬럼 존재 (하위 호환용, 현재는 항상 uploader_ip=NULL, status='confirmed')
- 익명 이미지 업로드 엔드포인트 제거 (2026-08-04)
  - POST /public/images/upload, RateLimit 미들웨어, pending 이미지 자동 정리 태스크 모두 제거
- lovelog(모바일 청첩장) RSVP 연동 (2026-08-24)
  - CORS에 https://lovelog.tyange.com 추가 (lovelog는 순수 정적 SPA라 브라우저에서 직접 호출)
  - love.tyange.com / dev.tyange.com은 각각 SvelteKit adapter-static + prerender, Next.js output:"export"라 빌드 타임에만 호출 → CORS 불필요
  - POST /public/wedding/guests: 인증 없는 공개 쓰기. name(trim 후 1~20자), companions(0~10, 기본 0),
    visit_hour(필수, 12~16 — 전시가 12시에 열고 5시에 닫아 한 시간짜리 시간대의 시작 시각. 생략하면 400)
  - GET /admin/wedding/guests: AdminOnly + Auth. 하객 실명이 담기므로 반드시 인증 유지
  - wedding_guests 테이블: guest_id, name, companions, created_at
  - RateLimit 미들웨어 부활 (ce46308 구현 그대로): IP당 5회/분 + 30회/시간, 본문 4KB 상한
  - 리버스 프록시(tyange.com/api/cms) 뒤라 IP 식별에 TRUST_PROXY_FORWARDED_FOR=true 필요.
    워크플로가 배포마다 .env를 덮어쓰므로 `.github/workflows/deploy.yml`의 .env 생성
    블록에 넣어야 유지된다
- CI를 GitHub Actions에서 Forgejo Actions로 전환 (2026-09) — `.github/workflows` 삭제,
  `.forgejo/workflows/deploy.yml`로 이전. 원래 워크플로가 `deploy on tyange-home-server`
  environment를 썼는데, 이건 조직 러너가 도는 EC2/lightsail 서버와는 다른(SSH로만 접속하는)
  별도 배포 대상이다. `runs-on: self-hosted`는 (한때 Docker 격리 없는 host 라벨로
  알고 있었으나, 2026-09-06에 `docker ps`/`docker top`으로 직접 확인해보니 실제로는
  **매 실행마다 새로 뜨는 `node:lts-bookworm` 컨테이너**였다 — 조직 러너가
  `self-hosted:docker://node:lts-bookworm` 하나로만 등록돼 있고 로그엔 라벨 이름만
  찍혀서 헷갈렸음) — 즉 Rust도 cargo 캐시도 컨테이너와 함께 매번 사라진다. 워크플로에
  `cargo` 없으면 rustup으로 설치하는 방어 스텝을 넣어뒀다. `uses:`는 전부 `https://github.com/...` 완전한
  URL 사용(data.forgejo.org 기본 레지스트리엔 `appleboy/*`/`actions/cache` 같은
  서드파티 액션이 없음). Forgejo 쪽 secrets/vars(`HOST`/`USERNAME`/
  `LIGHTSAIL_SSH_KEY`/`JWT_ACCESS_SECRET`/`DATABASE_PATH`/`UPLOAD_PATH`/
  `SERVICE_PATH` 등)는 자동으로 안 넘어와서 웹 UI에서 재등록 필요 — 2026-09-06에
  사용자가 등록함(tyange-cms의 `DEPLOY_PATH` 등 vars 일부는 처음에 빠뜨려서 배포가
  SCP 단계에서 실패했었고, 그 뒤 채워 넣어 해결). Settings → Units → Overview의
  Actions 체크박스도 켜야 함.
- **CI에서 테스트 단계 제거 (2026-10)** — push·PR 배포는 `cargo build --release`만 하고 `cargo test`는 돌리지 않는다.
  테스트 컴파일이 20분 안팎(전체 배포 35~50분 중 가장 큼)이라서다. **푸시 전에 로컬에서 `cargo test`를 돌릴 것** — CI가
  더 이상 안전망이 아니다. 수동 실행(`workflow_dispatch`)에서 `skip_tests`를 끄면 테스트를 돈다.
- CI 빌드 캐시를 러너 볼륨 마운트로 (2026-09) — `actions/cache`는 이 Forgejo 러너
  (forgejo-runner v13.1.0, config 없이 기본값)에서 컨테이너에 `ACTIONS_CACHE_URL`이
  안 주입돼 **한 번도 저장된 적이 없었다**(멀티홈 박스라 cache-host 자동탐지 실패로 추정).
  매 빌드가 콜드였고 run #7이 2h3m. 대신 **Lightsail 박스**(러너·Forgejo·배포 대상이
  전부 여기 = `100.96.219.103`, tailnet `cms`)에:
  - `/home/ubuntu/forgejo-runner/config.yaml` — `container.options`로
    `/home/ubuntu/ci-cache/{dot-cargo,dot-rustup,cms-api-target}`를 각각
    `/root/.cargo`, `/root/.rustup`, `/ci-target`에 bind mount. `valid_volumes`로
    그 경로 허용. `runner.capacity=1`(기본)이라 잡 직렬 → 공유 안전.
  - systemd drop-in `/etc/systemd/system/forgejo-runner.service.d/10-config.conf` —
    `ExecStart`에 `--config` 추가(기본 unit은 CLI 플래그만 씀).
  - 워크플로: `CARGO_TARGET_DIR=/ci-target`, `cargo test`에 `--release`(Build의
    release 산출물 재사용, 안 그러면 디버그로 전체 재컴파일), deploy는
    `$CARGO_TARGET_DIR/release/`에서 복사. `actions/cache` 스텝 제거.
  - 박스에 swap 2GB 추가(`/swapfile`, `vm.swappiness=10`) — RAM 1.9GB뿐이라 콜드
    빌드 중 OOM 위험이 있었다.
  첫 빌드만 콜드, 이후 웜. config.yaml·drop-in·`ci-cache/`는 버전관리 밖(박스에만 있음).
- Google 로그인 / Web Push 기능 완전 제거 (2026-09) — 실사용 안 해서 걷어냄.
  `auth/google.rs`, `routes/login_google.rs`, `web_push.rs`, push 라우트 4개 삭제.
  `users.google_sub` 컬럼과 `web_push_subscriptions` 테이블은 `init_db()`에서
  `DROP COLUMN`/`DROP TABLE`로 정리(반복 실행해도 안전). `users.auth_provider`는 범용
  컬럼이라 유지(항상 'local'). `Cargo.toml`에서 `web-push` 의존성 제거(`reqwest`는
  blog_redeploy가 계속 써서 유지).
- 블로그 자동 재배포를 GitHub `repository_dispatch`에서 Forgejo `workflow_dispatch` API로
  이식 (2026-09) — Forgejo(v16.0.3)엔 GitHub의 repository_dispatch(커스텀 이벤트 + 임의
  워크플로 리스닝)에 대응하는 기능이 없다. 대신
  `POST /repos/{owner}/{repo}/actions/workflows/{file}/dispatches`
  (body: `{ref, inputs: {content_event, post_id, visibility}}`,
  인증 헤더는 `Bearer`가 아니라 `Authorization: token <TOKEN>`)를 쓴다. `tyange-blog`의
  기존 워크플로에 이미 `on: workflow_dispatch` + 동일한 inputs 스키마가 있어서 그쪽은
  트리거 정의(`repository_dispatch` 블록)만 빼면 됐다. 성공 판정도 정확히 204만 보던 것에서
  `is_success()`(2xx 전체)로 일반화 — `return_run_info`에 따라 204/201이 갈릴 수 있어서.
  `TYANGE_BLOG_REDEPLOY_TOKEN`은 이제 GitHub PAT가 아니라 해당 저장소의 Actions 실행 권한을
  가진 Forgejo API 토큰이어야 한다.
- **블로그 RSS를 cms-api로 (2026-11-30, `feat/blog-rss`)**: tyange-blog가 "정적 HTML + 브라우저에서 CMS를 다시 받기"로 바뀌면서(재빌드 없이 글이 바로 보이게,
  Lightsail에 Node를 띄우지 않으려고 — 사용자 결정) 빌드 때만 만들어지던 RSS를 여기로 옮겼다. `src/blog_feed.rs`, `GET /blog/rss.xml`(plain poem, 인증 없음, 5분 캐시 헤더).
  서버 nginx가 `blog.tyange.com/rss.xml`을 이 경로로 넘긴다. draft와 숨김 태그(`BLOG_HIDDEN_TAGS` = tyange-blog `HIDDEN_TAGS`와 같게 유지) 글을 빼고 최근 50개,
  `pubDate`는 `published_at` 날짜의 한국 시각 자정. 본문은 싣지 않는다(옛 블로그 RSS도 `/posts`에 본문이 없어 비어 있었다). 블로그 브라우저가 CMS를 직접 부르므로
  CORS의 `https://blog.tyange.com`을 빼면 블로그가 빌드 때 내용으로 굳는다. 참고: 공개 `GET /post/:id`는 draft도 돌려준다(블로그는 클라이언트에서 거른다).
- **블로그 자동 재배포 제거 (2026-11-27, 사용자 결정)** — Forgejo 서버를 내리면서 글 저장·수정·삭제 때
  tyange-blog 워크플로를 실행하던 `src/blog_redeploy.rs`와 호출부·테스트를 모두 걷어냈다. 블로그는
  tyange-blog를 직접 배포(푸시 또는 수동 실행)해야 반영된다. GitHub secrets `TYANGE_BLOG_REDEPLOY_*`는
  더 쓰지 않으니 저장소 설정에서 지워도 된다.
- 포트폴리오 죽은 라우트/테스트 정리 + markdown 필드 도입 (2026-09) — tyange-cms의
  포트폴리오 편집 UX가 너무 힘들다는 문제(중첩 폼, `highlights`/`bullets` 배열을
  textarea에서 `join('\n')`/`split('\n')`으로 왕복시키다 마지막 줄 Enter가 씹히는
  버그)를 markdown 기반 편집으로 풀었다.
  - 선행 정리: `src/routes/{get,update,update_section,delete}_portfolio.rs`(등록만
    안 된 죽은 사본, `openapi.rs::PortfolioApi`가 실제 서빙)와 그걸 테스트하던
    `portfolio_routes_test.rs`(즉 cargo test가 통과해도 실서비스 라우트는 검증 안
    됐음)를 정리 — 테스트를 실제 `PortfolioApi`(OpenApiService를 TestClient에 직접
    물림) 대상으로 재작성.
  - `PortfolioProject.highlights: Vec<String>` → `highlights_markdown: String`,
    `PortfolioCareerItem.bullets: Vec<String>` → `bullets_markdown: String`으로 변경.
    배열 파싱 왕복 자체가 없어져서 그 버그가 구조적으로 해결됨. `summary`/
    `intro.content`는 타입 변경 없이(이미 `String`) "markdown일 수 있음"으로 의미
    전환만 — 백엔드는 여전히 markdown을 파싱하지 않고 문자열 그대로 저장/반환한다
    (렌더링은 프론트엔드 담당, 새 markdown 관련 의존성 추가 없음).
  - `validate_portfolio_section`이 원본 JSON이 아니라 **파싱된 구조체를 재직렬화**
    하도록 수정 — 예전엔 스키마에 없는 키(`identity.role`/`location`/`availability`
    등 레거시)가 원본 값 그대로 재저장돼서 운영 DB에 죽은 필드가 계속 쌓였다.
  - `update_portfolio`/`delete_portfolio`의 여러 SQL을 `pool.begin()`/`commit()`
    트랜잭션으로 묶음 — 예전엔 각 statement가 독립 커밋돼서 중간 실패 시 반쪽짜리
    문서가 남을 수 있었다. `upsert_portfolio_section` 헬퍼도 `sqlx::Executor`
    제네릭으로 바꿔서 pool/트랜잭션 양쪽에서 재사용 가능하게 함.
  - 운영 DB의 실제 데이터(레거시 `identity` 키, `highlights`/`bullets` 배열 모양,
    남아있을 수 있는 `portfolio_documents` 테이블)는 코드 마이그레이션이 아니라
    일회성 스크립트를 SSH로 직접 실행해 변환했다 — 변환 내용과 백업 절차는 그
    커밋 메시지 참고(스크립트는 Python이라 이후 제거, 2026-09).
- career 세부 항목을 구조체 배열 → 단일 Markdown으로 (2026-09) — 편집 UX(회사 안에
  항목마다 title/period/bullets를 또 Accordion으로 접는 3중 중첩)가 싫다는 요청.
  `PortfolioCareerItem` 구조체 제거, `PortfolioCareerCompany.items: Vec<PortfolioCareerItem>`
  → `career_items_markdown: String`. 회사 스칼라 필드(company/period/employment_type/
  role/position)는 그대로. 운영 DB는 일회성 스크립트로 변환(항목별 `## {title}` +
  `_{period}_` + bullets를 빈 줄로 이어붙임, 멱등 — Python이라 이후 제거, 커밋 메시지 참고). tyange-cms
  에디터는 회사별 마크다운 필드 하나로, tyange-dev는 `company.career_items_markdown`를
  한 번 렌더하도록 동기화.
- featured_projects: `stack` 제거 + `folder` 도입 (2026-09) — `PortfolioProject`에서
  `stack: Vec<String>` 삭제(tyange-dev에서 더 이상 노출 안 함), `folder: String` 추가.
  같은 `folder` 값을 가진 프로젝트끼리 tyange-dev에서 한 묶음(라벨 아래 카드 그리드)으로
  렌더된다 — 예전엔 tyange-dev가 slug를 하드코딩해 그룹을 만들었다(`pickGrouped("tyange-cms")`).
  운영 DB는 `scripts/migrate_featured_folders.sh`(bash + jq + sqlite3)로 변환: `stack` 키
  삭제 + slug→folder 시드(tyange-cms/tyange-cms-api→"CMS 시스템", tyange-blog/tyange-dev→
  "개인 사이트", 나머지는 "" = 단독). 멱등. tyange-cms 에디터는 Stack(TagsInput) → Folder(텍스트) 교체.
  (마이그레이션 스크립트는 Python → bash로 전환 — 저장소에 Python 안 둠, 2026-09.)
- featured_projects: `summary` + `highlights_markdown` → `body_markdown` 하나로 병합 (2026-09) —
  편집 UX상 문단/불릿을 한 마크다운으로(career_items_markdown과 같은 방향). `PortfolioProject`에서
  두 필드 삭제, `body_markdown: String` 추가. 운영 DB는 `scripts/migrate_featured_body.sh`로
  변환: `trim(summary) + "\n\n" + trim(highlights_markdown)` (한쪽 비면 나머지만), 두 옛 키 삭제, 멱등.
  tyange-cms 에디터는 두 PortfolioMarkdownField → 하나로, tyange-dev는 `bodyHtml` 한 번 렌더.

- **예비비(국가 예산의 예비비 개념 도입, 2026-12-09, `feat/reserve`)**: 사용자 제안 — '기타'는 예기치 못한 지출이라 예비비가 맞다. 국가재정법 제22조(예측할 수 없는 예산 외 지출·예산 초과 지출용, 일반회계 총액의 1% 이내, 기존 예산으로 충당하기 어려울 때만 사용)를 개인 예산에 옮겼다. ① 분류 규칙에 안 걸린 결제의 이름 `기타`→**`미분류`**(`DEFAULT_CATEGORY`, 예산이 아니라 정리할 대상, 한도 없음). ② **`예비비`**(`RESERVE_CATEGORY`)는 결제가 분류되는 카테고리가 아니라 `spend_limit`의 한도 한 줄로만 있다. `init_db`가 결제·규칙·기준 데이터의 `기타`를 `미분류`로, 예전 `기타` 한도를 `예비비` 한도로 옮긴다(여러 번 실행해도 같다). 시드 한도도 `예비비` 10만. ③ **예비비 잔여**(`spend::reserve_status`, 이번 달·KST) = 한도 − (한도 있는 카테고리가 한도를 넘긴 만큼의 합 + 미분류 지출). (알림에 잔여 줄을 붙였다가 사용자가 헷갈린다고 해서 같은 날 뺐다 — 화면·알림에는 잔여를 보이지 않고, 계산과 `GET /spend/reserve`는 보고서·분석용으로 남겼다.) `GET /spend/reserve`(`budgets:read`/`write`)가 한도·사용·잔여·충당 내역(카테고리·금액)을 준다. ④ **예산 추천**은 카테고리에서 `미분류`·`예비비`를 빼고, `reserve_suggested` = 카테고리 추천 합의 `RESERVE_PERCENT`(10)% 5,000원 단위 올림과 `reserve_current`를 함께 준다(API·MCP `get_budget_recommendation`). MCP `apply_budget_recommendation`은 예비비 추천도 같이 등록한다. ⑤ `get_cycle_analysis_data`에 `reserve`(한도·사용·잔여·충당 내역, 그 주기 기준)가 있어 평가 보고서가 예비비 사용 명세를 쓸 수 있다.

- **출납 체크리스트 단순 방식(2026-12-09, `feat/simple-checklist`)**: 사용자 결정 — 2인 승인은 잠시 덮어 두고 **한 사람이 체크만 하는 체크박스 리스트**로. 기본이 단순 방식이다: `spend_meta`의 `checklist_mode`가 `dual`이 아니면, 회차 하나에 체크 한 줄(`SINGLE_CHECK_ACTOR`)만 있고(누가 체크하든 같은 줄, 어느 키로든 해제), **체크 = 확정**이다. 승인자 등록(`approvers`)이 필요 없고 `checklist:approve` 권한만 본다. 응답에 `simple: true`, `approvals`는 비어 있다. 예전 방식(승인자 전원 승인)은 코드와 데이터를 그대로 두었고 `checklist_mode`를 `dual`로 넣으면 돌아간다. 감사 로그 문구는 단순 방식에서 `출납 체크`/`출납 체크 해제`.

- **은행 알림 원문 읽기(2026-12-09, `feat/bank-notices`)**: `POST /spend/notice`(`spend` 키·관리자, 본문 `{"text": "<알림 본문>", "title": "<알림 제목, 선택>"}` — 제목이 있으면 본문 앞에 한 줄로 붙여 읽는다, 합쳐 4000자 이하)가 알림 원문을 읽는다(모듈 `src/spend_notices.rs`). **원문·이름·계좌는 저장하지 않고** 읽어 낸 값만 쓴다. 형식 셋: ① 광주은행 알림톡(`원리금 출금일은 …`, 대출 끝자리·출금일·원금·이자·합계) ② 기업은행 문자(`대출계좌:`·`이자납부일:`·`금액:`, 계좌 끝 7자리로 계획 항목 이름의 `(3400031)` 같은 번호와 맞춤) ③ 신한 앱 출금 알림(첫 줄이 `출금`으로 시작 — 제목이 `출금`, 본문이 금액 줄이라 단축어는 `title`과 `text`를 나눠 보낸다, 금액·`MM.DD`). 대출 사전 안내는 표 `spend_notice`에 저장하고(은행·대출 끝자리·출금일 유일), 체크리스트 회차가 같은 은행 이름이면 ㉮ 전에 매칭된 제목 ㉯ 기업은행은 끝 7자리 ㉰ 금액이 같은 유일한 회차 순으로 어느 항목인지 정해 `title_key`에 학습한다. **체크리스트 금액은 안내가 온 회차에서는 계획 금액 대신 안내 금액**이고, 계획과 다르면(또는 어느 항목인지 못 찾으면) 텔레그램으로 알린다. **신한 출금 알림**은 금액이 `pay_to`가 신한은행이고 아직 체크 안 된 회차(출금일 앞뒤 3일, 은행이 주말·휴일 때문에 며칠 먼저·나중에 빼는 경우)의 부분집합 합(4개 이하)과 **딱 하나의 조합으로** 맞을 때만 그 회차들을 자동 체크한다(감사 로그 `출납 자동 체크`, 텔레그램 알림). **받는 곳 조건**: 알림의 거래 내용(금액 뒤 글자)이 대출 상환처럼 보여야 한다 — "대출"·"CMS"가 있거나 회차 이름의 은행 이름이 있고, "입출금"·"이체"(본인 계좌 이체)면 안 되며 내용이 비면 알 수 없어 체크하지 않는다(`destination_ok`). 맞는 조합이 없거나 둘 이상이면 아무것도 하지 않는다. 사전 안내는 출금 완료가 아니므로 안내만으로는 체크하지 않는다. 출금 알림이 없는 은행(기업은행·하나은행)은 계속 수동 체크.
- **보는 기간 자동 이동(2026-12-09, `feat/auto-roll-period`)**: 사용자 요청 — 기간이 지나면 다음 기간으로 맞춰진다. `expire_target`(계획을 읽을 때와 주기 작업마다 실행)이 종료일(`period_end`)이 한국 오늘보다 앞이면 ① 목표 잔액을 끄고(전과 같음) ② **`balance_at`(잔액을 센 시각)이 있을 때만** `period_start`/`period_end`를 오늘이 속한 월급 주기(`cycle_start_day`, 예 12/10~1/9)로 옮긴다(몇 주기를 건너뛰어도 오늘이 속한 주기). 잔액(`kept`)·보유금·일정은 그대로이고 감사 로그에 `기간 자동 이동`(날짜만)을 남긴다. `balance_at`이 없으면 `kept`가 "기간 시작 때 가진 돈"이라 기간을 옮기면 뜻이 달라져서 옮기지 않는다.
- **계획 항목 `in_card`(2026-12-09)**: 이미 카드대금 안에 들어 있는 항목(예: 신한카드 대금에 포함된 애플 할부)을 표시하는 선택 필드(`in_card: true`). 예산 화면의 고정비용 합에는 더하지만 캘린더에서는 카드대금과 겹쳐 두 번 보이지 않게 숨긴다(캘린더 층 합계·날짜 목록에서 제외). 표시 전용이라 잔액 계산(종류가 `info`면 영향 없음)과 검증은 그대로다.
- **계획 항목 `parent`(카드대금의 자식, 2026-12-10, `feat/plan-parent`)**: `in_card: true`(참/거짓)를 대신해 **어느 카드대금에 포함돼 있는지**를 이름으로 가리킨다(`parent: "신한카드 대금"`). 부모는 같은 계획의 다른 **자식이 아닌** 항목이어야 한다(없는 이름·자기 자신·자식을 부모로 두면 400). 캘린더에는 부모(카드대금)만 보이고(`in_card`와 같은 규칙), 예산 화면은 부모 아래에 자식을 묶어 `카드대금 = 자식 합 + 나머지(변동 사용분)`으로 보여 고정비용이 카드대금과 겹쳐 계산되지 않게 한다. `in_card: true`도 계속 자식으로 본다(부모 없음).

## 필수 보호 + 재량 한 숫자 (feat/flex-budget)
예산을 두 덩어리로 본다. **필수 카테고리**(`spend::ESSENTIAL_CATEGORIES`: 의료·배달·카페·구독·교통·예비비)는 카테고리별 한도가 곧 보호할 몫이고, **재량**(그 밖의 모든 카테고리, 미분류 포함)은 카테고리별 한도 대신 **한 숫자**(`spend_meta.flex_budget`, `PUT /spend/flex`, `GET /spend/budget-recommendation`의 `flex_current`·`essential`)로 관리한다. 목적은 재량 소비가 필수에 쓸 돈을 몰래 잡아먹는 일을 막는 것이다 — 카테고리가 한도를 넘겨 써도 다른 카테고리의 안 쓴 한도가 메우지 않는다.
- **쓸 수 있는 돈** `spendable_from` / `GET /spend/spendable`: `min(안전 잔액 − 필수 남은 한도, 재량 남은 한도)`. 안전 잔액 = 기존 `Balance::safe`(앞으로의 예상 잔액 최저점), 필수 남은 한도 = 필수 카테고리별 `max(0, 한도 − 이번 주기 지출)`의 합, 재량 남은 한도 = `max(0, 재량 한 숫자 − 이번 주기 재량 지출)`(필수가 아닌 모든 카테고리 합, 취소·환불 포함). 마이너스면 이미 필수 몫을 쓰고 있다는 뜻. `per_day` = 쓸 수 있는 돈 ÷ 남은 일수. 지출 집계는 **돈 주기(계획의 보는 기간)** 기준이다(알림의 카테고리 월 합계는 예전처럼 달력 월).
- **알림**: 재량 한 숫자가 정해져 있으면 재량 결제는 `재량 12,000원 / 150,000원 (8%)`로 비교하고 `남은 돈 … · 쓸 수 있는 돈 … (하루 …원)`을 싣는다. 재량이 한도에 닿으면 `⚠️ 재량 임박`/`🚨 재량 초과!`, 필수 몫을 쓰는 중이면 `🚨 필수 몫을 쓰는 중!`. 필수 카테고리 결제는 그 카테고리 한도로 비교한다. 재량 한 숫자가 없으면 예전 문구(안전하게 쓸 수 있는 돈)를 그대로 쓴다.
- 프런트(tyange-money)는 이 API가 배포된 뒤에 반영한다(없는 서버에서는 필드가 비어 예전 화면으로 동작).
- **카카오뱅크 체크카드 결제 알림 → 지출 기록(2026-12-12, `feat/kakaobank-card-notice`)**: 아이폰 단축어(카카오뱅크 앱 알림 수신 → 제목·본문을 `POST /spend/notice`)가 보낸 `카드 결제 5,300원 체크카드(1234) | 가맹점`을 `Notice::CardPayment`로 읽어 `spend::record`로 지출을 적는다(취소 문구는 음수, 카드는 `카카오뱅크 체크카드(끝4자리)`). **같은 금액이 ±3분 안에 이미 있으면 `card_duplicate`로 건너뛴다**(애플페이 지갑 자동화·카카오페이 알림과 같은 결제를 두 번 적지 않으려고; 가맹점 표기가 서로 달라 금액으로만 비교). 못 읽는 알림은 400(단축어는 조용히 무시). 실제 알림 형식(12/12 캡처): 제목 `카드 결제 N원` + 본문 `체크카드(끝4자리) | 가맹점`(가맹점은 iOS가 잘라 보임) — 제목·본문이 따로 오는 형식을 `parse_kakao_card`가 읽는다. **카카오페이 우선(2026-12-15)**: 카카오뱅크 알림이 먼저 와서 기록됐어도, 같은 금액의 카카오페이 기록(`card == "카카오페이"`)이 ±3분 안에 뒤따르면 `spend::record`가 그 카드 줄을 지우고 카카오페이 줄만 남긴다(12/15 카페 중복 사례). 카카오페이가 먼저면 뒤늦은 카드 알림은 `card_duplicate`. **알림 지연(2026-12-15)**: 데이터는 정리됐는데 알림이 두 번 가서(카드 알림이 먼저 적고 알림 → 카카오페이가 대체하며 또 알림), 카카오뱅크 카드 알림은 40초 기다렸다가 기록·알림한다(`CARD_NOTICE_DELAY_SECS`, 테스트에서는 0, `tokio::spawn` · 응답 kind `card_pending`). 그 사이 같은 금액이 이미 적혔으면 `card_duplicate`로 건너뛴다. 서버를 재시작하면 대기 중이던 카드 알림은 사라진다.
- **납부 확인으로 예정 지출을 옮긴다(2026-12-13, `feat/confirmed-payments`)**: 출납 체크 대상 일정(`checklist: true`인 **지출·수입** — 보험료·회비 같은 직접 출금, 원리금은 `info`라 잔액에 영향 없음)은 날짜가 아니라 **확인(체크)** 으로 움직인다. `plan_view_from(…, confirmed)`: 확인 전에는 날짜가 지났어도 "앞으로 나갈 돈"(내일 이후)이라 지금 남은 돈(`now`)에 안 빠지고 `safe`에는 들어 있다. 확인하면 "나간 돈"(날짜, 날짜가 아직 안 왔으면 오늘)이 되어 지금 남은 돈에서 빠지고 예정 지출에서 사라진다 — **기간 끝 예상 잔액은 같다**(옮길 뿐). 체크 대상이 아닌 일정은 예전처럼 날짜가 오면 나간 것으로 본다. 확인 판정은 출납 체크리스트와 같다(`confirmed_keys`: 단순 방식은 체크 한 줄, 2인 승인은 전원 승인). 센 날(`balance_at`의 날짜)까지의 일정은 이미 반영된 것으로 건너뛴다. 프런트 `lib/aggregate.ts`와 같은 규칙으로 함께 고친다.
- **거래내역 동기화 MCP 도구(2026-12-13, `feat/mcp-sync-tools`)**: Claude Code 밖(claude.ai 웹·앱)에서도 쓰도록 **Gmail은 claude.ai의 Gmail 커넥터가 읽고, 서버는 반영만** 한다. `set_current_balance`(계좌 잔액 합 → 계획의 `kept`·`balance_at`, `dry_run`으로 비교 후 갱신·감사 기록), `list_payment_checks`·`check_payment`(체크 대상 회차 목록·납부 확인/취소, 단순 방식만), `reconcile_spends`(은행·카드 줄을 `spend_log`와 금액 같고 ±3분이면 같은 결제로 대조, 짝 없는 줄을 `missing`으로 — 읽기 전용, 등록은 `record_spends`), `set_flex_budget`(재량 한 숫자). 구현은 `spend.rs`의 `set_current_balance`·`payment_checks`·`check_payment`·`reconcile_spends`(테스트 포함). 암호화된 엑셀·PDF를 못 여는 환경이면 사용자가 불러 주거나 캡처로 준 값을 도구에 넣는다. 파싱 스크립트(`~/.claude/skills/bank-sync`)는 Claude Code용 보조다.
