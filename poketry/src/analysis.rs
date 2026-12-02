use std::cmp::Reverse;

use serde::Serialize;

use crate::pokemon::Pokemon;
use crate::types::{Type, effectiveness};

pub fn multiplier_for(attack: Type, types: &[Type]) -> f32 {
    let mut m = 1.0;
    for t in types {
        m *= effectiveness(attack, *t);
    }

    m
}

pub fn defense_multiplier(attack: Type, defender: &Pokemon) -> f32 {
    multiplier_for(attack, &defender.types())
}

#[derive(Debug, Clone, Serialize)]
pub struct Weakness {
    pub attack_type: Type,
    pub resist_weight: i32,
    pub weak_weight: i32,
    pub points: i32,
    /// 이 타입에 2배 이상으로 맞는 팀원 수(4배도 한 명으로 센다).
    pub weak_count: u32,
    /// 이 타입에 4배로 맞는 팀원 수(`weak_count`에 포함).
    pub weak4_count: u32,
    /// 이 타입을 반감 이하(½·¼)로 받는 팀원 수(무효는 따로 센다).
    pub resist_count: u32,
    /// 이 타입이 아예 안 통하는(0배) 팀원 수.
    pub immune_count: u32,
    /// 팀원 수(위험 타입 판정에 쓴다).
    pub team_size: u32,
}

/// 한 공격 타입의 점수. 실제 대회 팀과 같은 포켓몬을 무작위로 섞은 팀을 가장 잘 가르도록 정한 값이다.
/// 견딤: 첫 1점이 +3, 둘째가 +1, 그 뒤는 더 오르지 않는다(최대 4). 받아 줄 팀원이 하나라도 있느냐가 중요해서다.
/// 약함: 1점이면 -1, 2점이면 -3으로 견딤으로 메울 수 있지만, 3점부터는 점수당 24씩 깎여 어떤 견딤으로도 메울 수 없다.
/// 한두 마리가 약한 건 괜찮아도 셋이 겹치면(또는 4배와 2배가 겹치면) 그 타입은 늘 구멍이다.
pub fn type_points(weak_weight: i32, resist_weight: i32) -> i32 {
    let resist = 3 * resist_weight.clamp(0, 1) + (resist_weight - 1).clamp(0, 1);
    let weak = match weak_weight {
        w if w <= 0 => 0,
        1 => 1,
        2 => 3,
        w => 24 * (w - 2),
    };
    resist - weak
}

pub fn weakness_of(members: &[Vec<Type>]) -> Vec<Weakness> {
    let mut result: Vec<Weakness> = Vec::new();

    for attack in Type::ALL {
        let mut weak = 0;
        let mut resist = 0;
        let (mut weak_count, mut weak4_count, mut resist_count, mut immune_count) = (0, 0, 0, 0);

        for types in members {
            let m = multiplier_for(attack, types);
            if m >= 4.0 {
                weak += 2;
                weak_count += 1;
                weak4_count += 1;
            } else if m >= 2.0 {
                weak += 1;
                weak_count += 1;
            } else if m == 0.0 {
                resist += 2;
                immune_count += 1;
            } else if m <= 0.25 {
                resist += 2;
                resist_count += 1;
            } else if m < 1.0 {
                resist += 1;
                resist_count += 1;
            }
        }

        result.push(Weakness {
            attack_type: attack,
            weak_weight: weak,
            resist_weight: resist,
            points: type_points(weak, resist),
            weak_count,
            weak4_count,
            resist_count,
            immune_count,
            team_size: members.len() as u32,
        });
    }

    result
}

pub fn team_weakness(team: &[&Pokemon]) -> Vec<Weakness> {
    let weakness: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
    weakness_of(&weakness)
}

/// 타입별 `약점 가중 − 받아 줌 가중`(0 아래는 0)을 모든 타입에 대해 더한 것.
/// 가중은 배율의 log2 크기다: 약점 1, 4배 약점 2 / 반감 1, 4배 반감·무효 2. 점수가 아니라 개수 비교의 연장이다.
pub fn uncovered_weakness(weaknesses: &[Weakness]) -> i32 {
    weaknesses
        .iter()
        .map(|w| (w.weak_weight - w.resist_weight).max(0))
        .sum()
}

/// 위험 타입인가. 약점인 팀원이 2명 이상이고 팀의 절반 이상이며,
/// 약점 가중(2배 1, 4배 2)이 받아 주는 가중(반감 1, 4배 반감·무효 2)보다 클 때다. 점수 대신 이 비교만 쓴다.
/// 예: 6마리 팀에서 약점 3명·반감 2명이면 위험, 약점 3명·반감 1명+4배 반감 1명이면 위험이 아니다(주의).
pub fn is_danger(w: &Weakness) -> bool {
    w.weak_count >= 2 && w.weak_count * 2 >= w.team_size && w.weak_weight > w.resist_weight
}

/// 위험은 아니지만 약점인 팀원이 2명 이상이거나 4배 약점이 있는 타입(주의).
pub fn is_caution(w: &Weakness) -> bool {
    !is_danger(w) && (w.weak_count >= 2 || w.weak4_count >= 1)
}

/// 위험 타입(약점)을 나열한다. 기준은 `is_danger`.
pub fn weak_spot(weaknesses: &[Weakness]) -> Vec<Type> {
    weaknesses
        .iter()
        .filter(|w| is_danger(w))
        .map(|w| w.attack_type)
        .collect()
}

pub fn team_score(weakness: &[Weakness]) -> i32 {
    let mut result = 0;

    for weak in weakness {
        result += weak.points;
    }

    result
}

#[derive(Debug, Clone, Serialize)]
pub struct Swap<'a> {
    pub out: &'a Pokemon,
    pub candidate: &'a Pokemon,
    pub spot_count: usize,
    pub score: i32,
}

pub fn recommend_swap<'a>(team: &[&'a Pokemon], pokedex: &'a [Pokemon]) -> Vec<Swap<'a>> {
    let mut result: Vec<Swap> = Vec::new();

    let candidates: Vec<&Pokemon> = pokedex
        .iter()
        .filter(|p| !team.iter().any(|t| t.id == p.id))
        .collect();

    for i in 0..team.len() {
        for candidate in &candidates {
            let mut new_team = team.to_vec();
            new_team[i] = candidate;
            let weaknesses = team_weakness(&new_team);
            let score = team_score(&weaknesses);
            let spot_count = weak_spot(&weaknesses).len();
            result.push(Swap {
                out: team[i],
                candidate,
                spot_count,
                score,
            });
        }
    }

    result.sort_by_key(|k| (k.spot_count, -k.score, Reverse(k.candidate.capture_rate)));
    result
}

#[derive(Debug, Clone, Serialize)]
pub struct SlotPick<'a> {
    pub slot_types: Vec<Type>,
    pub picks: Vec<&'a Pokemon>,
    pub covers: Vec<Type>,
    pub spot_increase_if_removed: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct SlotPlan<'a> {
    pub slots: Vec<SlotPick<'a>>,
    pub spot_count: usize,
    pub score: i32,
}

fn shape_of(p: &Pokemon) -> Vec<Type> {
    let mut types = p.types();
    types.sort_by_key(|&t| t as u8);
    types
}

fn type_shapes<'p>(pokemons: impl IntoIterator<Item = &'p Pokemon>) -> Vec<Vec<Type>> {
    let mut shapes: Vec<Vec<Type>> = Vec::new();
    for p in pokemons {
        let shape = shape_of(p);
        if !shapes.contains(&shape) {
            shapes.push(shape);
        }
    }
    shapes
}

fn team_key(members: &[Vec<Type>]) -> (usize, i32) {
    let weaknesses = weakness_of(members);
    // 위험 타입 수가 같으면 받아 줄 팀원이 없는 약점이 적은 쪽을 고른다(점수가 아니라 약점으로 고른다).
    (
        weak_spot(&weaknesses).len(),
        uncovered_weakness(&weaknesses),
    )
}

pub fn recommend_slots<'a>(team: &[&Pokemon], pokedex: &'a [Pokemon]) -> SlotPlan<'a> {
    let base: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
    let empty = 6usize.saturating_sub(team.len());
    let shapes = type_shapes(
        pokedex
            .iter()
            .filter(|p| !team.iter().any(|t| t.id == p.id)),
    );

    let mut chosen: Vec<Vec<Type>> = Vec::new();

    for _ in 0..empty {
        let mut best: Option<(&Vec<Type>, (usize, i32))> = None;

        for shape in &shapes {
            if chosen.contains(shape) {
                continue;
            }

            let mut trial: Vec<Vec<Type>> = base.clone();
            trial.extend(chosen.iter().cloned());
            trial.push(shape.clone());

            let key = team_key(&trial);

            let better = match &best {
                None => true,
                Some((_, best_key)) => key < *best_key,
            };
            if better {
                best = Some((shape, key));
            }
        }

        let (shape, _) = best.unwrap();
        chosen.push(shape.clone());
    }

    loop {
        let mut changed = false;

        for i in 0..chosen.len() {
            let mut current: Vec<Vec<Type>> = base.clone();
            current.extend(chosen.iter().cloned());
            let mut best_key = team_key(&current);

            for shape in &shapes {
                if chosen.contains(shape) {
                    continue;
                }

                let key = {
                    let mut trial: Vec<Vec<Type>> = base.clone();
                    trial.extend(
                        chosen
                            .iter()
                            .enumerate()
                            .filter(|c| i != c.0)
                            .map(|c| c.1.clone()),
                    );
                    trial.push(shape.clone());
                    team_key(&trial)
                };

                if key < best_key {
                    chosen[i] = shape.clone();
                    best_key = key;
                    changed = true;
                }
            }
        }

        if !changed {
            break;
        }
    }

    let mut v = base.clone();
    v.extend(chosen.iter().cloned());
    let filtered_pokedex: Vec<&Pokemon> = pokedex
        .iter()
        .filter(|p| team.iter().all(|c| p.id != c.id))
        .collect();
    let team_spots = weak_spot(&weakness_of(&base));
    let full_spots = team_key(&v).0 as i32;
    let mut slots: Vec<SlotPick> = Vec::new();
    for (i, shape) in chosen.iter().enumerate() {
        let mut picks: Vec<&Pokemon> = filtered_pokedex
            .iter()
            .filter(|fp| shape_of(fp) == *shape)
            .copied()
            .collect();
        picks.sort_by_key(|p| -(p.capture_rate as i32));

        let covers: Vec<Type> = team_spots
            .iter()
            .copied()
            .filter(|&w| multiplier_for(w, shape) < 1.0)
            .collect();

        let mut without = base.clone();
        without.extend(
            chosen
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, c)| c.clone()),
        );
        let spot_increase_if_removed = team_key(&without).0 as i32 - full_spots;

        slots.push(SlotPick {
            slot_types: shape.clone(),
            picks,
            covers,
            spot_increase_if_removed,
        });
    }
    let weaknesses = weakness_of(&v);
    let score = team_score(&weaknesses);
    let spot_count = weak_spot(&weaknesses).len();
    SlotPlan {
        slots,
        spot_count,
        score,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct WeakSpotFix<'a> {
    pub weak_type: Type,
    pub swaps: Vec<Swap<'a>>,
}

pub fn recommend_fixes<'a>(team: &[&'a Pokemon], pokedex: &'a [Pokemon]) -> Vec<WeakSpotFix<'a>> {
    let weaknesses = team_weakness(team);
    let weak_spots = weak_spot(&weaknesses);
    let swaps = recommend_swap(team, pokedex);
    let mut fixes: Vec<WeakSpotFix> = Vec::new();
    for w in weak_spots {
        let mut new_swaps: Vec<Swap> = Vec::new();
        for s in &swaps {
            if defense_multiplier(w, s.candidate) < 1.0 && defense_multiplier(w, s.out) >= 1.0 {
                new_swaps.push(s.clone())
            }
        }
        fixes.push(WeakSpotFix {
            weak_type: w,
            swaps: new_swaps,
        })
    }
    fixes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pokemon::{find_team, pokedex};

    fn mon(type1: Type, type2: Option<Type>) -> Pokemon {
        Pokemon {
            id: 0,
            species_id: 0,
            name: "테스트".to_string(),
            type1,
            type2,
            capture_rate: 45,
        }
    }

    #[test]
    fn 타입_목록으로_배율을_계산한다() {
        assert_eq!(multiplier_for(Type::Fire, &[Type::Grass]), 2.0);
        assert_eq!(multiplier_for(Type::Ice, &[Type::Grass, Type::Flying]), 4.0);
        assert_eq!(multiplier_for(Type::Water, &[Type::Grass, Type::Fire]), 1.0);
        assert_eq!(
            multiplier_for(Type::Normal, &[Type::Ghost, Type::Dark]),
            0.0
        );
    }

    #[test]
    fn 약점과_내성은_배율_단계만큼_무겁게_센다() {
        let row = |attack: Type, types: Vec<Type>| {
            let table = weakness_of(&[types]);
            let w = table.iter().find(|w| w.attack_type == attack).unwrap();
            (w.weak_weight, w.resist_weight)
        };
        assert_eq!(row(Type::Ice, vec![Type::Grass, Type::Flying]), (2, 0));
        assert_eq!(row(Type::Fire, vec![Type::Grass]), (1, 0));
        assert_eq!(row(Type::Normal, vec![Type::Grass]), (0, 0));
        assert_eq!(row(Type::Water, vec![Type::Grass]), (0, 1));
        assert_eq!(row(Type::Grass, vec![Type::Fire, Type::Dragon]), (0, 2));
        assert_eq!(row(Type::Normal, vec![Type::Ghost]), (0, 2));
    }

    #[test]
    fn 타입_목록으로_팀_약점표를_만든다() {
        let members = vec![vec![Type::Fire], vec![Type::Water, Type::Ground]];
        let table = weakness_of(&members);
        assert_eq!(table.len(), 18);

        let row = |attack: Type| {
            let w = table.iter().find(|w| w.attack_type == attack).unwrap();
            (w.weak_weight, w.resist_weight)
        };
        assert_eq!(row(Type::Water), (1, 0));
        assert_eq!(row(Type::Grass), (2, 1));
        assert_eq!(row(Type::Electric), (0, 2));

        let team = find_team(&["리자몽", "가디안", "루카리오", "갸라도스", "마기라스"]).unwrap();
        let types: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
        let counts = |table: Vec<Weakness>| -> Vec<(Type, i32, i32)> {
            table
                .into_iter()
                .map(|w| (w.attack_type, w.weak_weight, w.resist_weight))
                .collect()
        };
        assert_eq!(counts(weakness_of(&types)), counts(team_weakness(&team)));
    }

    #[test]
    fn 타입_점수는_첫_견딤이_크고_약함은_셋부터_메울_수_없다() {
        assert_eq!(type_points(0, 0), 0);
        assert_eq!(type_points(0, 1), 3);
        assert_eq!(type_points(0, 2), 4);
        assert_eq!(type_points(0, 9), 4);
        assert_eq!(type_points(1, 0), -1);
        assert_eq!(type_points(2, 0), -3);
        assert_eq!(type_points(3, 0), -24);
        assert_eq!(type_points(4, 0), -48);
        assert_eq!(type_points(1, 1), 2);
        assert_eq!(type_points(2, 1), 0);
        assert!((0..=12).all(|r| type_points(3, r) < 0));
    }

    #[test]
    fn 같은_약점이_둘이면_견딤으로_메우고_셋이면_구멍이다() {
        let two = weakness_of(&[
            vec![Type::Grass],
            vec![Type::Grass],
            vec![Type::Fire],
            vec![Type::Fire],
        ]);
        let ice = two.iter().find(|w| w.attack_type == Type::Ice).unwrap();
        assert_eq!((ice.weak_weight, ice.resist_weight, ice.points), (2, 2, 1));
        assert!(!weak_spot(&two).contains(&Type::Ice));

        let three = weakness_of(&[
            vec![Type::Grass],
            vec![Type::Grass],
            vec![Type::Grass],
            vec![Type::Fire],
            vec![Type::Fire],
            vec![Type::Fire],
        ]);
        let ice = three.iter().find(|w| w.attack_type == Type::Ice).unwrap();
        assert_eq!(
            (ice.weak_weight, ice.resist_weight, ice.points),
            (3, 3, -20)
        );
        // 개수로만 판정한다: 약점 3명이어도 받아 줄 팀원이 3명이면 위험이 아니라 주의다.
        assert!(!weak_spot(&three).contains(&Type::Ice));
        assert!(is_caution(ice) && !is_danger(ice));
    }

    #[test]
    fn 위험_타입은_약점이_둘_이상이고_절반_이상이며_약점_가중이_받아_주는_가중보다_클_때다() {
        // (약점, 4배 약점, 반감, 4배 반감, 무효, 팀 크기). 4배는 약점·반감 수에 포함하지 않고 따로 준다.
        let w =
            |weak: u32, weak4: u32, resist: u32, resist4: u32, immune: u32, size: u32| Weakness {
                attack_type: Type::Fire,
                weak_weight: (weak + 2 * weak4) as i32,
                resist_weight: (resist + 2 * resist4 + 2 * immune) as i32,
                points: 0,
                weak_count: weak + weak4,
                weak4_count: weak4,
                resist_count: resist + resist4,
                immune_count: immune,
                team_size: size,
            };
        // 6마리 팀
        assert!(is_danger(&w(3, 0, 2, 0, 0, 6)), "약점 3명·반감 2명");
        assert!(
            !is_danger(&w(3, 0, 1, 1, 0, 6)) && is_caution(&w(3, 0, 1, 1, 0, 6)),
            "4배 반감은 둘로 센다"
        );
        assert!(
            is_danger(&w(3, 0, 0, 0, 1, 6)) && !is_danger(&w(3, 0, 1, 0, 1, 6)),
            "무효는 반감 둘로 센다"
        );
        assert!(is_danger(&w(3, 0, 1, 0, 0, 6)));
        assert!(!is_danger(&w(3, 0, 3, 0, 0, 6)) && is_caution(&w(3, 0, 3, 0, 0, 6)));
        assert!(
            is_danger(&w(2, 1, 2, 0, 0, 6)),
            "4배 약점은 둘로 센다(가중 4 > 2)"
        );
        assert!(!is_danger(&w(2, 0, 0, 0, 0, 6)), "6마리 중 2명은 절반 미만");
        assert!(is_caution(&w(2, 0, 0, 0, 0, 6)));
        assert!(!is_danger(&w(1, 0, 0, 0, 0, 6)) && !is_caution(&w(1, 0, 0, 0, 0, 6)));
        // 4배 약점은 혼자여도 주의
        assert!(is_caution(&w(0, 1, 0, 0, 0, 6)) && !is_danger(&w(0, 1, 0, 0, 0, 6)));
        // 작은 팀: 절반 이상이면 2명부터 위험
        assert!(is_danger(&w(2, 0, 0, 0, 0, 3)));
        assert!(is_danger(&w(2, 0, 1, 0, 0, 3)));
        assert!(!is_danger(&w(2, 0, 2, 0, 0, 3)));
        assert!(is_danger(&w(2, 0, 0, 0, 0, 2)));
        // 한 마리뿐인 팀에는 위험 타입이 없다
        assert!(!is_danger(&w(1, 0, 0, 0, 0, 1)));
    }

    #[test]
    fn 같은_타입_조합을_겹쳐_담으면_점수가_다양한_조합보다_덜_오른다() {
        let base = vec![
            vec![Type::Fire, Type::Flying],
            vec![Type::Water, Type::Flying],
        ];
        let with = |extra: Vec<Type>| {
            let mut team = base.clone();
            team.push(extra);
            team_score(&weakness_of(&team))
        };
        let dup = with(vec![Type::Fire, Type::Flying]);
        let diverse = with(vec![Type::Steel, Type::Fairy]);
        assert!(dup < diverse, "겹침 {dup} 다양 {diverse}");
    }

    #[test]
    fn 타입마다_약점_반감_무효인_팀원_수를_센다() {
        // 리자몽(불꽃/비행)·갸라도스(물/비행)·루카리오(격투/강철)
        let members = vec![
            vec![Type::Fire, Type::Flying],
            vec![Type::Water, Type::Flying],
            vec![Type::Fighting, Type::Steel],
        ];
        let table = weakness_of(&members);
        let row = |t: Type| {
            let w = table.iter().find(|w| w.attack_type == t).unwrap();
            (w.weak_count, w.weak4_count, w.resist_count, w.immune_count)
        };
        // 바위: 리자몽 4배, 갸라도스 2배, 루카리오(격투·강철)는 반감 둘이라 ¼
        assert_eq!(row(Type::Rock), (2, 1, 1, 0));
        // 땅: 리자몽·갸라도스는 비행이라 무효, 루카리오는 2배
        assert_eq!(row(Type::Ground), (1, 0, 0, 2));
        // 전기: 리자몽 2배, 갸라도스 4배, 루카리오는 등배
        assert_eq!(row(Type::Electric), (2, 1, 0, 0));
        // 모든 타입에서 인원 수는 팀 크기를 넘지 않고, 가중치와 어긋나지 않는다.
        for w in &table {
            assert!((w.weak_count + w.resist_count + w.immune_count) as usize <= members.len());
            assert_eq!(w.weak_weight as u32, w.weak_count + w.weak4_count);
        }
    }

    #[test]
    fn 단일_타입은_상성표_그대로() {
        let p = mon(Type::Grass, None);
        assert_eq!(defense_multiplier(Type::Fire, &p), 2.0);
        assert_eq!(defense_multiplier(Type::Water, &p), 0.5);
    }

    #[test]
    fn 복합_타입은_곱한다() {
        let p = mon(Type::Grass, Some(Type::Flying));
        assert_eq!(defense_multiplier(Type::Ice, &p), 4.0);
        assert_eq!(defense_multiplier(Type::Grass, &p), 0.25);
    }

    #[test]
    fn 무효가_하나라도_있으면_0() {
        let p = mon(Type::Water, Some(Type::Flying));
        assert_eq!(defense_multiplier(Type::Ground, &p), 0.0);
    }

    #[test]
    fn recommend_swap_은_팀원마다_도감_전체를_후보로_본다() {
        let team = find_team(&[
            "리자몽",
            "가디안",
            "루카리오",
            "갸라도스",
            "마기라스",
            "님피아",
        ])
        .unwrap();
        let result = recommend_swap(&team, pokedex());

        assert_eq!(result.len(), team.len() * (pokedex().len() - team.len()));
        assert!(
            result
                .iter()
                .all(|s| team.iter().all(|t| t.id != s.candidate.id))
        );
    }

    #[test]
    fn recommend_swap_포획률이_정렬_3순위다() {
        let team = find_team(&[
            "리자몽",
            "가디안",
            "루카리오",
            "갸라도스",
            "마기라스",
            "님피아",
        ])
        .unwrap();
        let swaps = recommend_swap(&team, pokedex());
        let tied: Vec<&Swap> = swaps
            .iter()
            .take_while(|s| (s.spot_count, s.score) == (swaps[0].spot_count, swaps[0].score))
            .collect();

        assert!(tied.len() > 1, "1등과 동점인 교체가 있어야 의미가 있습니다");
        assert!(
            tied.windows(2)
                .all(|w| w[0].candidate.capture_rate >= w[1].candidate.capture_rate),
            "구멍 수·점수가 같으면 포획률 높은 순이어야 합니다"
        );
        assert!(
            tied.iter()
                .any(|s| s.candidate.capture_rate != tied[0].candidate.capture_rate),
            "동점 안에 포획률이 다른 교체가 있어야 의미가 있습니다"
        );
    }

    #[test]
    fn 빈자리_수만큼_서로_다른_타입_조합을_고르고_그_조합_포켓몬만_추천한다() {
        let team = find_team(&["리자몽", "가디안", "루카리오"]).unwrap();
        let plan = recommend_slots(&team, pokedex());
        let slots = &plan.slots;

        assert_eq!(slots.len(), 3);
        for (i, slot) in slots.iter().enumerate() {
            assert!(
                !slot.picks.is_empty(),
                "{:?} 추천이 비었습니다",
                slot.slot_types
            );
            assert!(
                slots[..i].iter().all(|s| s.slot_types != slot.slot_types),
                "같은 타입 조합을 두 번 골랐습니다"
            );
            for pick in &slot.picks {
                assert_eq!(shape_of(pick), slot.slot_types);
                assert!(!team.iter().any(|t| t.id == pick.id));
            }
            assert!(
                slot.picks
                    .windows(2)
                    .all(|w| w[0].capture_rate >= w[1].capture_rate),
                "{:?} 포켓몬이 포획률 높은 순이 아닙니다",
                slot.slot_types
            );
        }

        let chosen: Vec<Vec<Type>> = slots.iter().map(|s| s.slot_types.clone()).collect();
        let mut full: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
        full.extend(chosen);
        let weaknesses = weakness_of(&full);
        assert_eq!(plan.spot_count, weak_spot(&weaknesses).len());
        assert_eq!(plan.score, team_score(&weaknesses));
    }

    #[test]
    fn 다듬은_뒤에는_한_자리만_바꿔서_나아지는_조합이_없다() {
        for names in [
            &["리자몽"][..],
            &["리자몽", "가디안"],
            &["리자몽", "가디안", "루카리오"],
            &["갸라도스", "마기라스", "님피아", "루카리오"],
        ] {
            let team = find_team(names).unwrap();
            let plan = recommend_slots(&team, pokedex());
            let chosen: Vec<Vec<Type>> = plan.slots.iter().map(|s| s.slot_types.clone()).collect();
            let base: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();

            let mut full = base.clone();
            full.extend(chosen.iter().cloned());
            let current = team_key(&full);

            let shapes = type_shapes(
                pokedex()
                    .iter()
                    .filter(|p| !team.iter().any(|t| t.id == p.id)),
            );
            for i in 0..chosen.len() {
                for shape in shapes.iter().filter(|s| !chosen.contains(s)) {
                    let mut trial = base.clone();
                    trial.extend(
                        chosen
                            .iter()
                            .enumerate()
                            .filter(|(j, _)| *j != i)
                            .map(|(_, c)| c.clone()),
                    );
                    trial.push(shape.clone());
                    assert!(
                        team_key(&trial) >= current,
                        "{names:?}: {i}번 자리를 {shape:?} 로 바꾸면 더 좋아집니다"
                    );
                }
            }
        }
    }

    #[test]
    fn 자리마다_막아_주는_약점과_빼면_늘어나는_구멍_수를_붙인다() {
        let team = find_team(&["메가니움", "이상해꽃", "리자몽", "파이어로", "갸라도스"]).unwrap();
        let plan = recommend_slots(&team, pokedex());
        let slot = &plan.slots[0];

        assert_eq!(slot.slot_types, vec![Type::Ground, Type::Steel]);
        assert_eq!(slot.covers, vec![Type::Electric, Type::Rock]);
        assert_eq!(slot.spot_increase_if_removed, 1);
    }

    #[test]
    fn 자리별_근거는_원래_팀_약점과_나머지_자리로_다시_계산한_값과_같다() {
        for names in [
            &["리자몽"][..],
            &["리자몽", "가디안", "루카리오"],
            &["갸라도스", "마기라스", "님피아", "루카리오"],
        ] {
            let team = find_team(names).unwrap();
            let plan = recommend_slots(&team, pokedex());
            let base: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
            let team_spots = weak_spot(&weakness_of(&base));

            for (i, slot) in plan.slots.iter().enumerate() {
                let expected_covers: Vec<Type> = team_spots
                    .iter()
                    .copied()
                    .filter(|&w| multiplier_for(w, &slot.slot_types) < 1.0)
                    .collect();
                assert_eq!(slot.covers, expected_covers, "{names:?} {i}번 자리");

                let mut without = base.clone();
                for (j, other) in plan.slots.iter().enumerate() {
                    if j != i {
                        without.push(other.slot_types.clone());
                    }
                }
                let spots_without = weak_spot(&weakness_of(&without)).len() as i32;
                assert_eq!(
                    slot.spot_increase_if_removed,
                    spots_without - plan.spot_count as i32,
                    "{names:?} {i}번 자리"
                );
            }
        }
    }

    #[test]
    fn 타입_조합은_순서와_상관없이_하나로_센다() {
        let shapes = type_shapes(pokedex());
        assert!(shapes.contains(&shape_of(&mon(Type::Fire, Some(Type::Flying)))));
        assert!(!shapes.contains(&vec![Type::Flying, Type::Fire]));
        assert!(shapes.iter().all(|s| s.len() == 1 || s.len() == 2));
    }

    #[test]
    fn 팀이_다_차면_빈자리_추천은_없다() {
        let team = find_team(&[
            "리자몽",
            "가디안",
            "루카리오",
            "갸라도스",
            "마기라스",
            "님피아",
        ])
        .unwrap();
        let plan = recommend_slots(&team, pokedex());
        let weaknesses = team_weakness(&team);
        assert!(plan.slots.is_empty());
        assert_eq!(plan.spot_count, weak_spot(&weaknesses).len());
        assert_eq!(plan.score, team_score(&weaknesses));
    }

    #[test]
    fn 약점_타입마다_그_타입을_견디는_교체만_추천한다() {
        let team = find_team(&[
            "메가니움",
            "이상해꽃",
            "리자몽",
            "파이어로",
            "갸라도스",
            "마기라스",
        ])
        .unwrap();
        let spots = weak_spot(&team_weakness(&team));
        let fixes = recommend_fixes(&team, pokedex());

        assert!(
            !spots.is_empty(),
            "테스트 팀에 약점이 있어야 의미가 있습니다"
        );
        assert_eq!(fixes.iter().map(|f| f.weak_type).collect::<Vec<_>>(), spots);
        for fix in &fixes {
            assert!(!fix.swaps.is_empty());
            for s in &fix.swaps {
                assert!(defense_multiplier(fix.weak_type, s.candidate) < 1.0);
                assert!(
                    defense_multiplier(fix.weak_type, s.out) >= 1.0,
                    "{} 를 빼는 교체는 {:?} 약점을 줄이지 못합니다",
                    s.out.name,
                    fix.weak_type
                );
            }
        }
    }
}
