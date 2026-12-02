use poem::http::StatusCode;
use std::cmp::Reverse;
use poem_openapi::{payload::Json, ApiResponse as OaiApiResponse, Object, OpenApi};
use poketry::{
    DamageClass, Move, Pokemon, Type, coverage_of, defenders, evolutions, find_team,
    find_team_by_ids, learnable, pokedex, recommend_fixes, recommend_slots,
    recommend_swap, recommend_team_moves, recommend_threat_swaps, team_score, team_weakness, threats,
    weak_spot, worst_threat,
};

use crate::models::ApiResponse;

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct AnalyzeRequest {
    pub names: Option<Vec<String>>,
    pub ids: Option<Vec<u32>>,
    pub limit: Option<u32>,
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

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct WeaknessRow {
    pub attack_type: String,
    pub weak_weight: i32,
    pub resist_weight: i32,
    /// 이 공격 타입의 점수(음수면 약점). 팀 점수는 18개 타입 점수의 합이다.
    pub points: i32,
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
    pub threats: ThreatsItem,
    pub threat_swaps: Vec<ThreatSwapsItem>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct ThreatItem {
    /// 공격 타입 한 개 또는 두 개.
    pub attack: Vec<String>,
    /// 이 타입들의 기술 중 하나라도 2배 이상으로 맞는 팀원(포켓몬 id).
    pub threatened: Vec<u32>,
    /// 이 타입들의 기술을 전부 반감 이하로 받는 팀원(포켓몬 id).
    pub resists: Vec<u32>,
    /// 도감에 이 타입들을 가진 포켓몬 수(두 개면 정확히 그 조합, 한 개면 그 타입 전부).
    pub dex_weight: u32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct ThreatSwapOption {
    /// 들어오는 포켓몬의 타입 조합.
    pub types: Vec<String>,
    /// 그 조합의 포켓몬(팀에 없는 것만, 잡기 쉬운 순).
    pub pokemon: Vec<PokemonItem>,
    /// 바꾼 뒤 가장 많은 팀원을 한꺼번에 약하게 하는 공격 타입 조합의 인원수.
    pub worst: u32,
    /// 그 인원수에 이르는 공격 타입 조합의 수(적을수록 좋다).
    pub at_worst: u32,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct ThreatSwapsItem {
    pub remove: PokemonItem,
    pub options: Vec<ThreatSwapOption>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct ThreatsItem {
    /// 지금 가장 위험한 공격 타입 조합이 한꺼번에 약하게 하는 팀원 수.
    pub worst: u32,
    /// 팀에 가장 위험한 공격 타입 조합. 위협받는 팀원이 많은 순, 같으면 맞는 정도·도감의 흔한 정도 순.
    pub danger: Vec<ThreatItem>,
    /// 팀원 누구도 약하지 않고 받아 내는 팀원이 많은 공격 타입(한 개짜리).
    pub safe: Vec<ThreatItem>,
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
const THREATS_SHOWN: usize = 6;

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
        let threats = threats_of(&team);
        let threat_swaps = if team.len() == MAX_TEAM {
            threat_swaps_by_member(&team, limit)
        } else {
            Vec::new()
        };

        Ok(Json(ApiResponse {
            status: true,
            data: Some(AnalyzeResponse {
                team: team.into_iter().map(Into::into).collect(),
                weaknesses: weakness.iter().map(Into::into).collect(),
                weak_spots: spots.iter().map(|t| t.name().to_string()).collect(),
                score,
                plan: plan.map(Into::into),
                fixes: fixes.into_iter().map(Into::into).collect(),
                member_swaps,
                offense,
                threats,
                threat_swaps,
            }),
            message: None,
        }))
    }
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

/// 공격 타입 한 개·두 개 조합이 팀을 얼마나 위협하는지로 "조심할 기술 타입"과 "잘 안 통하는 타입"을 고른다.
/// 상대가 무엇을 배우는지는 가정하지 않는다(타입 상성만). 두 개짜리가 이미 포함한 한 개짜리는 중복이라 뺀다.
fn threats_of(team: &[&Pokemon]) -> ThreatsItem {
    let list = threats(team);
    let ids = |idx: &[usize]| -> Vec<u32> { idx.iter().map(|&i| team[i].id).collect() };
    let item = |t: &poketry::Threat| ThreatItem {
        attack: t.attack.iter().map(|a| a.name().to_string()).collect(),
        threatened: ids(&t.threatened),
        resists: ids(&t.resists),
        dex_weight: t.dex_weight,
    };

    let mut danger: Vec<&poketry::Threat> = Vec::new();
    for t in list.iter().filter(|t| !t.threatened.is_empty()) {
        if danger.len() == THREATS_SHOWN {
            break;
        }
        let covered_by_pair = t.attack.len() == 1
            && danger
                .iter()
                .any(|d| d.attack.len() == 2 && d.attack.contains(&t.attack[0]));
        if !covered_by_pair {
            danger.push(t);
        }
    }

    let mut safe: Vec<&poketry::Threat> = list
        .iter()
        .filter(|t| t.attack.len() == 1 && t.threatened.is_empty() && !t.resists.is_empty())
        .collect();
    safe.sort_by_key(|t| (Reverse(t.resists.len()), Reverse(t.dex_weight)));

    let members: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
    ThreatsItem {
        worst: worst_threat(&members).0 as u32,
        danger: danger.into_iter().map(item).collect(),
        safe: safe.into_iter().take(THREATS_SHOWN).map(item).collect(),
    }
}

/// 6마리 팀에서 팀원마다 "이 팀원을 빼고 무엇을 넣으면 가장 위험한 공격 타입 조합이 나아지나"를 모은다.
/// 들어오는 포켓몬은 타입 조합으로 묶고, 팀원마다 좋은 조합부터 `limit`개, 팀원은 각자 최선의 교체가 좋은 순으로 늘어놓는다.
fn threat_swaps_by_member(team: &[&Pokemon], limit: usize) -> Vec<ThreatSwapsItem> {
    let all = recommend_threat_swaps(team, pokedex());
    let mut members: Vec<ThreatSwapsItem> = Vec::new();
    for swap in all {
        let option = ThreatSwapOption {
            types: swap.shape.iter().map(|t| t.name().to_string()).collect(),
            pokemon: swap.candidates.iter().map(|p| (*p).into()).collect(),
            worst: swap.worst as u32,
            at_worst: swap.at_worst as u32,
        };
        match members.iter_mut().find(|m| m.remove.id == swap.out.id) {
            Some(m) if m.options.len() < limit => m.options.push(option),
            Some(_) => {}
            None => members.push(ThreatSwapsItem {
                remove: swap.out.into(),
                options: vec![option],
            }),
        }
    }
    members
}
