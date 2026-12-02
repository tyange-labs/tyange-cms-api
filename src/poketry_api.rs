use poem::http::StatusCode;
use std::cmp::Reverse;
use poem_openapi::{payload::Json, ApiResponse as OaiApiResponse, Object, OpenApi};
use poketry::{
    DamageClass, Move, Pokemon, Type, Verdict, coverage_of, defenders, evolutions, find_team,
    find_team_by_ids, learnable, pokedex, recommend_fixes, recommend_slots,
    matchups, recommend_swap, recommend_team_moves, team_score, team_weakness, weak_spot,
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
    pub matchups: MatchupsItem,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct MatchupItem {
    /// 상대의 타입 조합.
    pub types: Vec<String>,
    /// 도감에 이 조합의 포켓몬이 몇 마리인지.
    pub weight: u32,
    /// 팀의 기술로 이 상대를 효과적으로(2배 이상) 칠 수 있는가.
    pub we_hit: bool,
    /// 상대의 자속 기술에 2배 이상으로 맞는 팀원(포켓몬 id).
    pub threatened: Vec<u32>,
    /// 상대의 자속 기술을 전부 반감 이하로 받는 팀원(포켓몬 id).
    pub resists: Vec<u32>,
}

#[derive(Debug, Object)]
#[oai(rename_all = "snake_case")]
pub struct MatchupsItem {
    pub total_weight: u32,
    /// 유리한 상대(효과적으로 칠 수 있고 자속 기술에 약한 팀원이 없음)의 도감 마릿수.
    pub advantage_weight: u32,
    /// 보통인 상대(유리도 위험도 아님)의 도감 마릿수.
    pub even_weight: u32,
    /// 위험한 상대(자속 기술에 팀원의 절반 이상이 약함)의 도감 마릿수.
    pub danger_weight: u32,
    /// 위협받는 팀원이 많은 순, 같으면 도감 마릿수가 많은 순.
    pub danger: Vec<MatchupItem>,
    /// 도감 마릿수가 많은 순.
    pub advantage: Vec<MatchupItem>,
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
const MATCHUPS_SHOWN: usize = 8;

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

        let (offense, team_moves) = offense_of(&team);
        let matchups = matchups_of(&team, &team_moves);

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
                matchups,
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
fn offense_of(team: &[&Pokemon]) -> (OffenseItem, Vec<&'static Move>) {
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

    let offense = OffenseItem {
        hit_weight: team_cover.hit_weight,
        total_weight: team_cover.total_weight,
        uncovered,
        members,
    };
    (offense, all)
}

/// 도감의 상대 타입 조합마다 "우리가 칠 수 있는가"와 "상대 자속 기술에 맞는 팀원이 있는가"로 유리/보통/위험을 가르고,
/// 위험한 조합과 유리한 조합을 `MATCHUPS_SHOWN`개씩 싣는다(마릿수는 도감 전체 기준).
fn matchups_of(team: &[&Pokemon], moves: &[&Move]) -> MatchupsItem {
    let list = matchups(team, moves);
    let ids = |idx: &[usize]| -> Vec<u32> { idx.iter().map(|&i| team[i].id).collect() };
    let item = |m: &poketry::Matchup| MatchupItem {
        types: m.types.iter().map(|t| t.name().to_string()).collect(),
        weight: m.weight,
        we_hit: m.we_hit,
        threatened: ids(&m.threatened),
        resists: ids(&m.resists),
    };
    let weight_of = |v: Verdict| -> u32 {
        list.iter()
            .filter(|m| m.verdict == v)
            .map(|m| m.weight)
            .sum()
    };
    let mut danger: Vec<&poketry::Matchup> = list
        .iter()
        .filter(|m| m.verdict == Verdict::Danger)
        .collect();
    danger.sort_by_key(|m| (Reverse(m.threatened.len()), Reverse(m.weight)));
    let mut advantage: Vec<&poketry::Matchup> = list
        .iter()
        .filter(|m| m.verdict == Verdict::Advantage)
        .collect();
    advantage.sort_by_key(|m| Reverse(m.weight));
    MatchupsItem {
        total_weight: list.iter().map(|m| m.weight).sum(),
        advantage_weight: weight_of(Verdict::Advantage),
        even_weight: weight_of(Verdict::Even),
        danger_weight: weight_of(Verdict::Danger),
        danger: danger.into_iter().take(MATCHUPS_SHOWN).map(item).collect(),
        advantage: advantage
            .into_iter()
            .take(MATCHUPS_SHOWN)
            .map(item)
            .collect(),
    }
}
