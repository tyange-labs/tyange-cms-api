use poem::http::StatusCode;
use poem_openapi::{param::Path, payload::Json, ApiResponse as OaiApiResponse, Enum, Object, OpenApi};
use std::cmp::Reverse;
use poketry::{
    DamageClass, Move, Pokemon, Type, coverage_of, effectiveness, defenders, evolutions, find_team,
    find_team_by_ids, find_by_id, is_caution, is_danger, learnable, pokedex, recommend_fixes,
    recommend_slots, recommend_weak_fixes, recommend_swap, recommend_team_moves, team_score, team_weakness, weak_spot,
};

use crate::models::ApiResponse;

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct AnalyzeRequest {
    pub names: Option<Vec<String>>,
    pub ids: Option<Vec<u32>>,
    pub limit: Option<u32>,
    pub sort: Option<DefenseSort>,
}

#[derive(Debug, Clone, Copy, Enum)]
#[oai(rename_all = "snake_case")]
pub enum DefenseSort {
    Weak,
    Strong,
}

fn sorted_weakness(weakness: &[poketry::Weakness], sort: Option<DefenseSort>) -> Vec<poketry::Weakness> {
    let mut rows = weakness.to_vec();
    let covered = |w: &poketry::Weakness| w.resist_count + w.immune_count;
    match sort {
        None => {}
        Some(DefenseSort::Weak) => rows.sort_by_key(|w| {
            let rank = if is_danger(w) {
                0
            } else if is_caution(w) {
                1
            } else {
                2
            };
            (rank, Reverse(w.weak_count), covered(w))
        }),
        Some(DefenseSort::Strong) => {
            rows.sort_by_key(|w| (Reverse(covered(w)), w.weak_count, Reverse(w.immune_count)))
        }
    }
    rows
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct PokemonItem {
    pub id: u32,
    pub species_id: u32,
    pub name: String,
    pub types: Vec<String>,
    pub capture_rate: u8,
}

/// 한 팀원이 어떤 공격 타입을 받는 배율.
#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct Contribution {
    pub pokemon_id: u32,
    pub multiplier: f32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct WeaknessRow {
    pub attack_type: String,
    pub weak_weight: i32,
    pub resist_weight: i32,
    /// 이 공격 타입의 점수(음수면 약점). 팀 점수는 18개 타입 점수의 합이다.
    pub points: i32,
    /// 이 타입에 2배 이상으로 맞는 팀원 수(4배도 한 명).
    pub weak_count: u32,
    /// 이 타입에 4배로 맞는 팀원 수(`weak_count`에 포함).
    pub weak4_count: u32,
    /// 이 타입을 반감 이하로 받는 팀원 수(무효는 따로).
    pub resist_count: u32,
    /// 이 타입이 안 통하는(무효) 팀원 수.
    pub immune_count: u32,
    /// 이 타입에 약점(2배 이상)인 팀원의 포켓몬 id. 4배가 먼저 온다(앞의 `weak4_count`명).
    pub weak_ids: Vec<u32>,
    /// 이 타입을 반감 이하로 받는 팀원의 포켓몬 id(무효 제외). 4배 반감이 먼저 온다.
    pub resist_ids: Vec<u32>,
    /// 이 타입이 안 통하는 팀원의 포켓몬 id.
    pub immune_ids: Vec<u32>,
    /// `weak_ids`와 같은 순서로, 각 팀원이 이 타입을 받는 배율(2 또는 4).
    pub weak_by: Vec<Contribution>,
    /// `resist_ids`와 같은 순서로, 각 팀원이 이 타입을 받는 배율(0.5 또는 0.25).
    pub resist_by: Vec<Contribution>,
}

/// 타입별 약점·반감·무효인 팀원의 id를 채운다(`weakness_of`는 팀원 이름을 모르므로 응답 단계에서).
fn weakness_rows(weakness: &[poketry::Weakness], team: &[&Pokemon]) -> Vec<WeaknessRow> {
    weakness
        .iter()
        .map(|w| {
            let mut row: WeaknessRow = w.into();
            let mut weak: Vec<(f32, u32)> = Vec::new();
            let mut resist: Vec<(f32, u32)> = Vec::new();
            for p in team {
                let m = poketry::multiplier_for(w.attack_type, &p.types());
                if m >= 2.0 {
                    weak.push((m, p.id));
                } else if m == 0.0 {
                    row.immune_ids.push(p.id);
                } else if m < 1.0 {
                    resist.push((m, p.id));
                }
            }
            weak.sort_by(|a, b| b.0.total_cmp(&a.0));
            resist.sort_by(|a, b| a.0.total_cmp(&b.0));
            row.weak_ids = weak.iter().map(|x| x.1).collect();
            row.resist_ids = resist.iter().map(|x| x.1).collect();
            row.weak_by = weak.into_iter().map(|(m, id)| Contribution { pokemon_id: id, multiplier: m }).collect();
            row.resist_by = resist.into_iter().map(|(m, id)| Contribution { pokemon_id: id, multiplier: m }).collect();
            row
        })
        .collect()
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct SwapItem {
    pub remove: PokemonItem,
    pub add: PokemonItem,
    pub spot_count: u32,
    pub score: i32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct AnalyzeResponse {
    pub team: Vec<PokemonItem>,
    pub weaknesses: Vec<WeaknessRow>,
    pub weak_spots: Vec<String>,
    pub score: i32,
    pub plan: Option<SlotPlanItem>,
    pub fixes: Vec<FixItem>,
    pub member_swaps: Vec<MemberSwapsItem>,
    pub offense: OffenseItem,
    pub weak_fixes: Vec<WeakFixItem>,
    /// 엔트리 포켓몬들의 타입(자속)별 공격 상성. 팀에 나온 순서대로.
    pub type_offense: Vec<TypeOffenseItem>,
}

/// 한 공격 타입이 어떤 타입에 효과가 굉장하고(×2) 어떤 타입에 통하지 않는지(×0).
#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct TypeOffenseItem {
    pub attack_type: String,
    /// 그 타입을 가진 팀원의 pokemon id(팀 순서).
    pub member_ids: Vec<u32>,
    /// 효과가 굉장한(×2) 방어 타입.
    pub effective: Vec<String>,
    /// 효과가 없는(×0) 방어 타입.
    pub immune: Vec<String>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct WeakFixOption {
    /// 들어오는 포켓몬의 타입 조합.
    pub types: Vec<String>,
    /// 그 조합의 포켓몬(팀에 없는 것만, 잡기 쉬운 순).
    pub pokemon: Vec<PokemonItem>,
    /// 바꾼 뒤 그 타입에 약점인 팀원 수.
    pub weak_after: u32,
    /// 바꾼 뒤 위험 타입 수.
    pub spot_count: u32,
    /// 지금은 위험 타입인데 바꾸면 위험이 아니게 되는 타입.
    pub fills: Vec<String>,
    /// 지금은 아닌데 바꾸면 새로 위험해지는 타입.
    pub opens: Vec<String>,
    /// 들어오는 타입 조합 중 그 위험 타입을 반감 이하로 받아 주는 타입(나머지는 막는 데 도움이 안 된다).
    pub resisting: Vec<String>,
    /// 그 위험 타입에 대한 이 조합의 배율(0, 0.25, 0.5).
    pub multiplier: f32,
    /// 들어오는 조합의 타입마다 그 위험 타입 공격을 받는 배율(0, 0.5, 1, 2). `types`와 같은 순서.
    pub effects: Vec<TypeMultiplier>,
    /// 이 조합이 2배 이상으로 맞는 공격 타입(새 포켓몬이 가져오는 약점), 심한 순.
    pub weak_to: Vec<TypeMultiplier>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct TypeMultiplier {
    #[oai(rename = "type")]
    pub kind: String,
    pub multiplier: f32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct WeakFixMember {
    /// 빠지는 팀원(그 타입에 약점인 팀원).
    pub remove: PokemonItem,
    /// 좋은 순: 바꾼 뒤 위험 타입이 적고, 받아 줄 팀원이 없는 약점이 적은 순.
    pub options: Vec<WeakFixOption>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct WeakFixItem {
    /// 보완할 타입. 위험 타입이 먼저, 이어서 주의 타입(최대 4개).
    pub weak_type: String,
    /// 위험 타입이면 true, 주의 타입이면 false.
    pub danger: bool,
    /// 그 타입에 약점(2배 이상)인 팀원(포켓몬 id).
    pub weak_members: Vec<u32>,
    pub members: Vec<WeakFixMember>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct LearnMoveItem {
    pub id: u32,
    pub name: String,
    #[oai(rename = "type")]
    pub kind: String,
    pub class: String,
    pub power: Option<u32>,
    pub accuracy: Option<u32>,
    pub pp: u32,
    /// 레벨업으로 배우면 그 레벨.
    pub level: Option<u8>,
    /// 기술머신으로 배우면 머신 이름(예: TM69).
    pub machine: Option<String>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct MoveTypeGroup {
    #[oai(rename = "type")]
    pub kind: String,
    /// 이 포켓몬의 타입과 같은 타입(자속)인가.
    pub own: bool,
    /// 피해를 주는 기술 수(변화기 제외).
    pub damaging: u32,
    /// 피해를 주는 기술은 위력이 큰 순, 그다음 변화기.
    pub moves: Vec<LearnMoveItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct PokemonMovesData {
    pub pokemon_id: u32,
    /// 자속 타입이 먼저, 그다음 피해를 주는 기술이 많은 타입 순.
    pub groups: Vec<MoveTypeGroup>,
}

#[derive(OaiApiResponse)]
pub enum MovesResponse {
    #[oai(status = 200)]
    Ok(
        Json<ApiResponse<PokemonMovesData>>,
        #[oai(header = "Cache-Control")] String,
    ),
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct MoveItem {
    pub id: u32,
    pub name: String,
    #[oai(rename = "type")]
    pub kind: String,
    pub class: String,
    pub power: Option<u32>,
    pub accuracy: Option<u32>,
    pub level: Option<u8>,
    pub machine: Option<String>,
    /// 이 기술을 앞에서 고른 기술들에 더했을 때 새로 효과적으로 치게 되는 도감 마릿수.
    pub gain: u32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct MemberMovesItem {
    pub pokemon: PokemonItem,
    pub moves: Vec<MoveItem>,
    pub hit_weight: u32,
    pub total_weight: u32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct UncoveredItem {
    pub types: Vec<String>,
    pub weight: u32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct OffenseItem {
    pub hit_weight: u32,
    pub total_weight: u32,
    pub uncovered: Vec<UncoveredItem>,
    pub members: Vec<MemberMovesItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct SlotPlanItem {
    pub slots: Vec<SlotItem>,
    pub spot_count: u32,
    pub score: i32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct SlotItem {
    pub slot_types: Vec<String>,
    pub covers: Vec<String>,
    pub spot_increase_if_removed: i32,
    pub picks: Vec<PokemonItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct FixItem {
    pub weak_type: String,
    pub swaps: Vec<SwapItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct MemberSwapsItem {
    pub remove: PokemonItem,
    pub options: Vec<SwapOptionItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct SwapOptionItem {
    pub types: Vec<String>,
    pub pokemon: Vec<PokemonItem>,
    pub spot_count: u32,
    pub score: i32,
    pub fills: Vec<String>,
    pub opens: Vec<String>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct PokedexData {
    pub pokemon: Vec<PokemonItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct EvolutionItem {
    pub species_id: u32,
    pub name: String,
    pub in_dex: bool,
    pub evolves_to: Vec<EvolutionItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct EvolutionsData {
    pub chains: Vec<EvolutionItem>,
}

#[derive(OaiApiResponse)]
pub enum PokedexResponse {
    #[oai(status = 200)]
    Ok(
        Json<ApiResponse<PokedexData>>,
        #[oai(header = "Cache-Control")] String,
    ),
}

#[derive(OaiApiResponse)]
pub enum EvolutionsResponse {
    #[oai(status = 200)]
    Ok(
        Json<ApiResponse<EvolutionsData>>,
        #[oai(header = "Cache-Control")] String,
    ),
}

const REFERENCE_CACHE: &str = "public, max-age=86400";
const DEFAULT_LIMIT: u32 = 10;
const MAX_LIMIT: u32 = 50;
const MAX_TEAM: usize = 6;
const MEMBER_MOVES: usize = 4;
const UNCOVERED_SHOWN: usize = 6;

impl From<poketry::SlotPlan<'_>> for SlotPlanItem {
    fn from(p: poketry::SlotPlan<'_>) -> Self {
        SlotPlanItem {
            slots: p.slots.into_iter().map(Into::into).collect(),
            spot_count: p.spot_count as u32,
            score: p.score,
        }
    }
}

impl From<poketry::SlotPick<'_>> for SlotItem {
    fn from(s: poketry::SlotPick<'_>) -> Self {
        SlotItem {
            slot_types: s.slot_types.iter().map(|t| t.name().to_string()).collect(),
            covers: s.covers.iter().map(|t| t.name().to_string()).collect(),
            spot_increase_if_removed: s.spot_increase_if_removed,
            picks: s.picks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<poketry::WeakSpotFix<'_>> for FixItem {
    fn from(f: poketry::WeakSpotFix<'_>) -> Self {
        FixItem {
            weak_type: f.weak_type.name().to_string(),
            swaps: f.swaps.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<&poketry::Pokemon> for PokemonItem {
    fn from(p: &poketry::Pokemon) -> Self {
        PokemonItem {
            id: p.id,
            species_id: p.species_id,
            name: p.name.clone(),
            types: p.types().iter().map(|t| t.name().to_string()).collect(),
            capture_rate: p.capture_rate,
        }
    }
}

impl From<&poketry::EvolutionNode> for EvolutionItem {
    fn from(n: &poketry::EvolutionNode) -> Self {
        EvolutionItem {
            species_id: n.species_id,
            name: n.name.clone(),
            in_dex: n.in_dex,
            evolves_to: n.evolves_to.iter().map(Into::into).collect(),
        }
    }
}

impl From<&poketry::Weakness> for WeaknessRow {
    fn from(w: &poketry::Weakness) -> Self {
        WeaknessRow {
            attack_type: w.attack_type.name().to_string(),
            weak_weight: w.weak_weight,
            resist_weight: w.resist_weight,
            points: w.points,
            weak_count: w.weak_count,
            weak4_count: w.weak4_count,
            resist_count: w.resist_count,
            immune_count: w.immune_count,
            weak_ids: Vec::new(),
            resist_ids: Vec::new(),
            immune_ids: Vec::new(),
            weak_by: Vec::new(),
            resist_by: Vec::new(),
        }
    }
}

impl From<poketry::Swap<'_>> for SwapItem {
    fn from(s: poketry::Swap<'_>) -> Self {
        SwapItem {
            remove: s.out.into(),
            add: s.candidate.into(),
            spot_count: s.spot_count as u32,
            score: s.score,
        }
    }
}

pub struct PoketryApi;

#[OpenApi]
impl PoketryApi {
    #[oai(path = "/poketry/pokedex", method = "get")]
    async fn pokedex(&self) -> PokedexResponse {
        PokedexResponse::Ok(
            Json(ApiResponse {
                status: true,
                data: Some(PokedexData {
                    pokemon: pokedex().iter().map(Into::into).collect(),
                }),
                message: None,
            }),
            REFERENCE_CACHE.to_string(),
        )
    }

    #[oai(path = "/poketry/evolutions", method = "get")]
    async fn evolutions(&self) -> EvolutionsResponse {
        EvolutionsResponse::Ok(
            Json(ApiResponse {
                status: true,
                data: Some(EvolutionsData {
                    chains: evolutions().iter().map(Into::into).collect(),
                }),
                message: None,
            }),
            REFERENCE_CACHE.to_string(),
        )
    }

    #[oai(path = "/poketry/pokedex/:id/moves", method = "get")]
    async fn pokemon_moves(&self, id: Path<u32>) -> poem::Result<MovesResponse> {
        let pokemon = find_by_id(pokedex(), id.0).ok_or_else(|| {
            poem::Error::from_string(
                format!("도감에 없는 포켓몬 id 입니다: {}", id.0),
                StatusCode::NOT_FOUND,
            )
        })?;
        Ok(MovesResponse::Ok(
            Json(ApiResponse {
                status: true,
                data: Some(moves_of(pokemon)),
                message: None,
            }),
            REFERENCE_CACHE.to_string(),
        ))
    }

    #[oai(path = "/poketry/analyze", method = "post")]
    async fn analyze(
        &self,
        body: Json<AnalyzeRequest>,
    ) -> poem::Result<Json<ApiResponse<AnalyzeResponse>>> {
        let limit = body.limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(bad_request(format!("limit 은 1~{MAX_LIMIT} 사이로 보내 주세요.")));
        }
        let limit = limit as usize;

        let team = match (&body.names, &body.ids) {
            (Some(names), None) => {
                check_team_size(names.len())?;
                find_team(names).map_err(poem::error::BadRequest)?
            }
            (None, Some(ids)) => {
                check_team_size(ids.len())?;
                find_team_by_ids(ids).map_err(poem::error::BadRequest)?
            }
            _ => return Err(bad_request("names 와 ids 중 하나만 보내 주세요.")),
        };
        check_no_duplicates(&team)?;

        let weakness = team_weakness(&team);
        let spots = weak_spot(&weakness);
        let score = team_score(&weakness);

        let (mut plan, mut fixes, member_swaps) = if team.len() == MAX_TEAM {
            (
                None,
                recommend_fixes(&team, pokedex()),
                swaps_by_member(&team, &spots, score, limit),
            )
        } else {
            (Some(recommend_slots(&team, pokedex())), Vec::new(), Vec::new())
        };
        for slot in plan.iter_mut().flat_map(|p| p.slots.iter_mut()) {
            slot.picks.truncate(limit);
        }
        for fix in &mut fixes {
            fix.swaps.truncate(limit);
        }

        let offense = offense_of(&team);
        let weak_fixes = if team.len() == MAX_TEAM {
            weak_fixes_of(&team, limit)
        } else {
            Vec::new()
        };

        let type_offense = type_offense_of(&team);
        let weaknesses = weakness_rows(&sorted_weakness(&weakness, body.sort), &team);
        Ok(Json(ApiResponse {
            status: true,
            data: Some(AnalyzeResponse {
                team: team.into_iter().map(Into::into).collect(),
                weaknesses,
                weak_spots: spots.iter().map(|t| t.name().to_string()).collect(),
                score,
                plan: plan.map(Into::into),
                fixes: fixes.into_iter().map(Into::into).collect(),
                member_swaps,
                offense,
                weak_fixes,
                type_offense,
            }),
            message: None,
        }))
    }
}

/// 팀원이 가진 타입(자속)마다, 그 타입 공격이 굉장한(×2)·효과 없는(×0) 방어 타입을 정리한다.
fn type_offense_of(team: &[&Pokemon]) -> Vec<TypeOffenseItem> {
    let mut order: Vec<Type> = Vec::new();
    for p in team {
        for t in p.types() {
            if !order.contains(&t) {
                order.push(t);
            }
        }
    }
    order
        .into_iter()
        .map(|attack| TypeOffenseItem {
            attack_type: attack.name().to_string(),
            member_ids: team.iter().filter(|p| p.types().contains(&attack)).map(|p| p.id).collect(),
            effective: Type::ALL
                .iter()
                .filter(|&&d| effectiveness(attack, d) == 2.0)
                .map(|d| d.name().to_string())
                .collect(),
            immune: Type::ALL
                .iter()
                .filter(|&&d| effectiveness(attack, d) == 0.0)
                .map(|d| d.name().to_string())
                .collect(),
        })
        .collect()
}

fn bad_request(message: impl Into<String>) -> poem::Error {
    poem::Error::from_string(message.into(), StatusCode::BAD_REQUEST)
}

fn check_team_size(len: usize) -> poem::Result<()> {
    if len == 0 || len > MAX_TEAM {
        return Err(bad_request(format!("1~{MAX_TEAM}마리를 보내 주세요.")));
    }
    Ok(())
}

fn check_no_duplicates(team: &[&Pokemon]) -> poem::Result<()> {
    for (i, p) in team.iter().enumerate() {
        if team[..i].iter().any(|q| q.id == p.id) {
            return Err(bad_request(format!("'{}' 이(가) 두 번 들어 있습니다.", p.name)));
        }
    }
    Ok(())
}

/// 6마리 팀에서 팀원마다 "이 팀원을 빼고 무엇을 넣으면 구멍이 줄어드나"를 모은다.
/// `recommend_fixes`는 구멍 타입별로 묶어서, 한 교체가 구멍 여럿을 메우면 같은 교체가 묶음마다 반복되고
/// 상위 몇 개를 한 팀원이 다 차지한다. 여기서는 빠지는 팀원별로, 들어오는 포켓몬을 **타입 조합**으로 묶는다
/// (상성 결과는 타입만으로 정해져서 같은 조합이면 구멍 수·점수·`fills`·`opens`가 같다).
/// 조합은 좋은 순(구멍 수 → 점수)으로 `limit`개, 조합 안의 포켓몬은 잡기 쉬운 순으로 모두 싣는다.
/// `fills`는 원래 구멍 중 사라지는 것, `opens`는 새로 생기는 것.
/// 구멍이 줄어드는 교체가 하나라도 있으면 그것만 넣는다. 하나도 없으면(구멍이 아예 없을 때 포함) 구멍은 늘리지 않으면서
/// 점수가 오르는 교체를 넣는다 — 이때는 `fills`가 비고, 점수(`score`)로 좋고 나쁨을 가른다.
fn swaps_by_member(
    team: &[&Pokemon],
    spots: &[Type],
    score: i32,
    limit: usize,
) -> Vec<MemberSwapsItem> {
    let all = recommend_swap(team, pokedex());
    let fills_spots = all.iter().any(|s| s.spot_count < spots.len());
    let worth = |s: &poketry::Swap| {
        if fills_spots {
            s.spot_count < spots.len()
        } else {
            s.spot_count <= spots.len() && s.score > score
        }
    };
    let mut members: Vec<MemberSwapsItem> = Vec::new();
    for (i, member) in team.iter().enumerate() {
        let mut options: Vec<(Vec<Type>, SwapOptionItem)> = Vec::new();
        for s in all
            .iter()
            .filter(|s| s.out.id == member.id && worth(s))
        {
            let mut key = s.candidate.types();
            key.sort_by_key(|t| *t as u8);
            if let Some((_, option)) = options.iter_mut().find(|(k, _)| *k == key) {
                option.pokemon.push(s.candidate.into());
                continue;
            }
            if options.len() == limit {
                continue;
            }
            let mut new_team = team.to_vec();
            new_team[i] = s.candidate;
            let after = weak_spot(&team_weakness(&new_team));
            let names = |types: &mut dyn Iterator<Item = &Type>| -> Vec<String> {
                types.map(|t| t.name().to_string()).collect()
            };
            options.push((
                key.clone(),
                SwapOptionItem {
                    types: names(&mut key.iter()),
                    pokemon: vec![s.candidate.into()],
                    spot_count: s.spot_count as u32,
                    score: s.score,
                    fills: names(&mut spots.iter().filter(|t| !after.contains(t))),
                    opens: names(&mut after.iter().filter(|t| !spots.contains(t))),
                },
            ));
        }
        if !options.is_empty() {
            members.push(MemberSwapsItem {
                remove: (*member).into(),
                options: options.into_iter().map(|(_, o)| o).collect(),
            });
        }
    }
    members.sort_by_key(|m| (m.options[0].spot_count, -m.options[0].score));
    members
}

/// 팀 전체가 도감을 가장 넓게 치도록 팀원마다 추천 기술(`MEMBER_MOVES`개까지)을 나눠 고르고(팀원끼리 겹치는 기술은 덜 뽑힌다),
/// 그 기술 전부를 합쳐 팀이 도감을 얼마나 효과적으로 치는지 센다.
/// 팀 전체 값은 기술이 겹쳐도 한 번만 세고, 못 치는 상대는 마릿수가 많은 타입 조합부터 `UNCOVERED_SHOWN`개만 싣는다.
fn offense_of(team: &[&Pokemon]) -> OffenseItem {
    let defs = defenders();
    let mut all: Vec<&'static Move> = Vec::new();
    let members: Vec<MemberMovesItem> = team
        .iter()
        .zip(recommend_team_moves(team, MEMBER_MOVES))
        .map(|(p, picked)| {
            let learns = learnable(p.id);
            let mut before = 0;
            let moves = picked
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let hit = coverage_of(&picked[..=i], &defs).hit_weight;
                    let learn = learns.iter().find(|(lm, _)| lm.id == m.id).map(|(_, l)| l);
                    let item = MoveItem {
                        id: m.id,
                        name: m.name.clone(),
                        kind: m.kind.name().to_string(),
                        class: match m.class {
                            DamageClass::Physical => "physical",
                            DamageClass::Special => "special",
                            DamageClass::Status => "status",
                        }
                        .to_string(),
                        power: m.power,
                        accuracy: m.accuracy,
                        level: learn.and_then(|l| l.level),
                        machine: learn.filter(|l| l.machine).and(m.machine.clone()),
                        gain: hit - before,
                    };
                    before = hit;
                    item
                })
                .collect();
            for m in &picked {
                if !all.iter().any(|a| a.id == m.id) {
                    all.push(m);
                }
            }
            let own = coverage_of(&picked, &defs);
            MemberMovesItem {
                pokemon: (*p).into(),
                moves,
                hit_weight: own.hit_weight,
                total_weight: own.total_weight,
            }
        })
        .collect();

    let team_cover = coverage_of(&all, &defs);
    let mut uncovered: Vec<UncoveredItem> = team_cover
        .uncovered
        .iter()
        .map(|types| UncoveredItem {
            types: types.iter().map(|t| t.name().to_string()).collect(),
            weight: defs
                .iter()
                .find(|d| &d.types == types)
                .map_or(0, |d| d.weight),
        })
        .collect();
    uncovered.sort_by_key(|u| std::cmp::Reverse(u.weight));
    uncovered.truncate(UNCOVERED_SHOWN);

    OffenseItem {
        hit_weight: team_cover.hit_weight,
        total_weight: team_cover.total_weight,
        uncovered,
        members,
    }
}

fn class_name(class: DamageClass) -> &'static str {
    match class {
        DamageClass::Physical => "physical",
        DamageClass::Special => "special",
        DamageClass::Status => "status",
    }
}

/// 포켓몬이 배울 수 있는 기술을 타입별로 묶는다. 자속 타입이 먼저, 그다음 피해를 주는 기술이 많은 타입 순이다.
/// 한 타입 안에서는 피해를 주는 기술을 위력이 큰 순으로, 변화기는 그 뒤에 이름 순으로 둔다.
fn moves_of(pokemon: &Pokemon) -> PokemonMovesData {
    let own = pokemon.types();
    let mut groups: Vec<(Type, Vec<LearnMoveItem>)> = Vec::new();
    for (m, learn) in learnable(pokemon.id) {
        let item = LearnMoveItem {
            id: m.id,
            name: m.name.clone(),
            kind: m.kind.name().to_string(),
            class: class_name(m.class).to_string(),
            power: m.power,
            accuracy: m.accuracy,
            pp: m.pp,
            level: learn.level,
            machine: learn.machine.then(|| m.machine.clone()).flatten(),
        };
        match groups.iter_mut().find(|(t, _)| *t == m.kind) {
            Some((_, list)) => list.push(item),
            None => groups.push((m.kind, vec![item])),
        }
    }
    let is_damaging = |m: &LearnMoveItem| m.class != "status" && m.power.unwrap_or(0) > 0;
    for (_, list) in &mut groups {
        list.sort_by(|a, b| {
            is_damaging(b)
                .cmp(&is_damaging(a))
                .then(b.power.unwrap_or(0).cmp(&a.power.unwrap_or(0)))
                .then(a.name.cmp(&b.name))
        });
    }
    let mut groups: Vec<MoveTypeGroup> = groups
        .into_iter()
        .map(|(t, moves)| MoveTypeGroup {
            kind: t.name().to_string(),
            own: own.contains(&t),
            damaging: moves.iter().filter(|m| is_damaging(m)).count() as u32,
            moves,
        })
        .collect();
    groups.sort_by_key(|g| (Reverse(g.own), Reverse(g.damaging)));
    PokemonMovesData {
        pokemon_id: pokemon.id,
        groups,
    }
}

/// 6마리 팀에서 위험 타입마다 "그 타입에 약한 팀원을 이 타입 조합의 포켓몬으로 바꾸면 보완된다"를 모은다.
/// 점수가 아니라 약점으로만 고른다. 위험 타입은 점수가 낮은 순, 팀원은 각자 최선의 교체가 좋은 순이고,
/// 팀원마다 조합은 `limit`개까지 싣는다.
fn weak_fixes_of(team: &[&Pokemon], limit: usize) -> Vec<WeakFixItem> {
    recommend_weak_fixes(team, pokedex())
        .into_iter()
        .map(|f| WeakFixItem {
            weak_type: f.weak_type.name().to_string(),
            danger: f.danger,
            weak_members: f.weak_members.iter().map(|p| p.id).collect(),
            members: f
                .members
                .into_iter()
                .map(|m| WeakFixMember {
                    remove: m.out.into(),
                    options: m
                        .options
                        .into_iter()
                        .take(limit)
                        .map(|o| WeakFixOption {
                            types: o.shape.iter().map(|t| t.name().to_string()).collect(),
                            pokemon: o.candidates.iter().map(|p| (*p).into()).collect(),
                            weak_after: o.weak_after,
                            spot_count: o.spot_count as u32,
                            fills: o.fills.iter().map(|t| t.name().to_string()).collect(),
                            opens: o.opens.iter().map(|t| t.name().to_string()).collect(),
                            resisting: o.resisting.iter().map(|t| t.name().to_string()).collect(),
                            multiplier: o.multiplier,
                            effects: o
                                .effects
                                .iter()
                                .map(|(t, m)| TypeMultiplier {
                                    kind: t.name().to_string(),
                                    multiplier: *m,
                                })
                                .collect(),
                            weak_to: o
                                .shape_weak
                                .iter()
                                .map(|(t, m)| TypeMultiplier {
                                    kind: t.name().to_string(),
                                    multiplier: *m,
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect()
}
