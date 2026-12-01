use crate::analysis::multiplier_for;
use crate::moves::{DamageClass, Move, learnable};
use crate::pokemon::{Pokemon, pokedex};
use crate::types::Type;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Defender {
    pub types: Vec<Type>,
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    pub hit_weight: u32,
    pub total_weight: u32,
    pub uncovered: Vec<Vec<Type>>,
}

pub fn defenders() -> Vec<Defender> {
    let mut list: Vec<Defender> = Vec::new();
    for p in pokedex() {
        let mut types = p.types();
        types.sort_by_key(|&t| t as u8);
        match list.iter_mut().find(|d| d.types == types) {
            Some(d) => d.weight += 1,
            None => list.push(Defender { types, weight: 1 }),
        }
    }
    list
}

// TODO(F1): best_multiplier — 기술들 중 방어 쪽(타입 1~2개)에게 가장 크게 들어가는 배율을 돌려준다.
//   예: [불꽃, 물] 기술 vs [풀] → 2.0(불꽃), vs [물] → 0.5(둘 다 반감), vs [땅] → 2.0(물).
//   1. 피해를 주는 기술만 본다. m.class 가 DamageClass::Status 가 아니고 m.power 가 Some(양수)인 것.
//      (함정) 변화기의 위력은 None 이 아니라 Some(0) 일 때도 있다(하바네로엑기스). None 만 걸러서는 안 된다.
//   2. 기술마다 배율은 multiplier_for(m.kind, defender) 로 구한다(타입이 둘이면 곱해서 나온다).
//   3. 그 중 가장 큰 값을 돌려준다. 피해를 주는 기술이 하나도 없으면 0.0.
//   (힌트) f32 는 Ord 가 아니라서 .max() 를 쓸 수 없다. fold(0.0, f32::max) 로 접는다.
//   (뼈대) let mut best = 0.0; for m in moves { if (피해를 주는 기술이 아니면) { continue; } best = best.max(...); } best
//   확인: 아래 f1 테스트에서 #[ignore] 줄을 지우고 `cargo test -p poketry offense::tests::f1`.
#[allow(unused_variables)]
pub fn best_multiplier(moves: &[&Move], defender: &[Type]) -> f32 {
    let mut best: f32 = 0.0;
    for m in moves {
        if m.class == DamageClass::Status || m.power.is_none() || m.power == Some(0) {
            continue;
        }

        let multiplier = multiplier_for(m.kind, defender);

        if &best < &multiplier {
            best = multiplier;
        }
    }

    best
}

// TODO(F2): coverage_of — 이 기술들로 방어 쪽 목록(defenders())을 얼마나 효과적으로 칠 수 있는지 센다.
//   "효과적" = F1 의 best_multiplier 가 2.0 이상.
//   1. total_weight 는 모든 defender.weight 의 합이다.
//   2. defender 마다 best_multiplier(moves, &d.types) >= 2.0 이면 hit_weight 에 d.weight 를 더하고,
//      아니면 d.types.clone() 을 uncovered 에 넣는다(들어온 순서 그대로).
//   (함정) 상성 배율은 f32 라서 == 로 비교하지 않는다. 2.0 이상이면 된다.
//   (생각해 볼 것) weight 는 "그 타입 조합의 포켓몬이 도감에 몇 마리인가"다. 마릿수를 그대로 쓰면 어떤 점이 좋고 어떤 점이 아쉬울까?
//   확인: f2 테스트의 #[ignore] 를 지우고 `cargo test -p poketry offense::tests::f2`.
#[allow(unused_variables)]
pub fn coverage_of(moves: &[&Move], defenders: &[Defender]) -> Coverage {
    todo!()
}

// TODO(F3): candidates — 이 포켓몬이 배우는 기술 중 "골라 볼 만한" 후보를 추린다.
//   1. learnable(pokemon.id) 가 (기술, 습득 방법) 쌍의 목록을 준다. 여기서는 기술만 쓴다.
//   2. F1 과 같은 기준으로 피해를 주는 기술만 남긴다.
//   3. 위력이 낮은 기술을 거른다. 기준은 직접 정해 본다 — 위력 18 짜리 연속펀치(노말)가 후보로 쓸 만한가?
//      (참고) 위력이 높은데 명중이 낮은 기술(m.accuracy 는 Option 이다)은 어떻게 볼지도 생각해 본다.
//   4. Vec<&'static Move> 로 돌려준다. learnable 이 'static 을 주므로 복사 없이 그대로 담으면 된다.
//   확인: f3 테스트의 #[ignore] 를 지우고 `cargo test -p poketry offense::tests::f3`.
#[allow(unused_variables)]
pub fn candidates(pokemon: &Pokemon) -> Vec<&'static Move> {
    todo!()
}

// TODO(F4): recommend_moves — 후보 중에서 count 개를 골라, 도감 전체에 대한 커버리지가 가장 커지게 한다.
//   욕심쟁이 방법: 한 번에 하나씩, "지금까지 고른 것에 더했을 때 hit_weight 가 가장 크게 늘어나는" 기술을 고른다.
//   (뼈대)
//     let defs = defenders();
//     let mut pool = candidates(pokemon);
//     let mut chosen: Vec<&'static Move> = Vec::new();
//     for _ in 0..count {
//         // pool 의 기술마다 chosen 에 더해 본 목록으로 coverage_of(..).hit_weight 를 구해, 가장 큰 것의 자리를 찾는다
//         // 찾으면 pool.remove(자리) 로 꺼내 chosen 에 넣는다. pool 이 비었으면 그만둔다
//     }
//     chosen
//   1. 이미 고른 기술은 다시 고르지 않는다(pool 에서 꺼내는 게 가장 쉽다).
//   2. 늘어나는 양이 같은 후보가 여럿이면 하나를 정해야 한다. 예) 포켓몬 자신의 타입과 같은 기술(자속)을 먼저, 그다음 위력이 큰 것.
//      직접 정해 보고 이유를 한 줄 남겨 본다.
//   3. 후보가 count 보다 적을 수 있다. 그때는 있는 만큼만 돌려준다.
//   (함정) 정렬·비교 키에 f32 가 들어가면 max_by_key 를 못 쓴다. 늘어나는 양은 u32 로 두면 된다.
//   (생각해 볼 것) 욕심쟁이가 최선이 아닌 경우를 하나 만들어 본다(첫 선택이 이득이 가장 커도 둘째·셋째와 잘 안 맞는 경우).
//   확인: f4 테스트의 #[ignore] 를 지우고 `cargo test -p poketry offense::tests::f4`.
#[allow(unused_variables)]
pub fn recommend_moves(pokemon: &Pokemon, count: usize) -> Vec<&'static Move> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pokemon::find_team;
    use std::collections::HashSet;
    use Type::*;

    fn mv(kind: Type, power: Option<u32>, class: DamageClass) -> Move {
        Move {
            id: 0,
            name: "테스트".to_string(),
            kind,
            class,
            power,
            accuracy: Some(100),
            pp: 10,
            machine: None,
        }
    }

    #[test]
    fn 방어_쪽_목록은_도감_전체를_센다() {
        let list = defenders();
        assert_eq!(list.iter().map(|d| d.weight as usize).sum::<usize>(), pokedex().len());
        let mut shapes: Vec<&Vec<Type>> = list.iter().map(|d| &d.types).collect();
        shapes.sort_by_key(|t| t.iter().map(|&x| x as u8).collect::<Vec<_>>());
        shapes.dedup();
        assert_eq!(shapes.len(), list.len());
    }

    #[test]
    #[ignore = "F1 을 구현한 뒤 이 줄을 지우세요"]
    fn f1_가장_큰_배율을_돌려준다() {
        let fire = mv(Fire, Some(80), DamageClass::Special);
        let water = mv(Water, Some(80), DamageClass::Special);
        assert_eq!(best_multiplier(&[&fire, &water], &[Grass]), 2.0);
        assert_eq!(best_multiplier(&[&fire, &water], &[Water]), 0.5);
        assert_eq!(best_multiplier(&[&fire, &water], &[Ground]), 2.0);
        assert_eq!(best_multiplier(&[&fire], &[Grass, Bug]), 4.0);
    }

    #[test]
    #[ignore = "F1 을 구현한 뒤 이 줄을 지우세요"]
    fn f1_피해를_주지_않는_기술은_세지_않는다() {
        let none = mv(Electric, None, DamageClass::Status);
        let zero = mv(Electric, Some(0), DamageClass::Status);
        assert_eq!(best_multiplier(&[&none], &[Water]), 0.0);
        assert_eq!(best_multiplier(&[&zero], &[Water]), 0.0);
        assert_eq!(best_multiplier(&[], &[Water]), 0.0);
    }

    #[test]
    #[ignore = "F2 를 구현한 뒤 이 줄을 지우세요"]
    fn f2_효과적으로_칠_수_있는_무게를_센다() {
        let defs = vec![
            Defender { types: vec![Grass], weight: 3 },
            Defender { types: vec![Water], weight: 2 },
            Defender { types: vec![Fire], weight: 1 },
        ];
        let fire = mv(Fire, Some(80), DamageClass::Special);
        let c = coverage_of(&[&fire], &defs);
        assert_eq!((c.hit_weight, c.total_weight), (3, 6));
        assert_eq!(c.uncovered, vec![vec![Water], vec![Fire]]);

        let water = mv(Water, Some(80), DamageClass::Special);
        let c = coverage_of(&[&fire, &water], &defs);
        assert_eq!(c.hit_weight, 4);
        assert_eq!(c.uncovered, vec![vec![Water]]);
    }

    #[test]
    #[ignore = "F3 을 구현한 뒤 이 줄을 지우세요"]
    fn f3_배우는_기술_중_피해를_주는_것만_후보로_한다() {
        let team = find_team(&["리자몽"]).unwrap();
        let list = candidates(team[0]);
        assert!(!list.is_empty());
        assert!(list.iter().all(|m| m.class != DamageClass::Status));
        assert!(list.iter().all(|m| m.power.unwrap_or(0) > 0));
        let learn: HashSet<u32> = learnable(team[0].id).iter().map(|(m, _)| m.id).collect();
        assert!(list.iter().all(|m| learn.contains(&m.id)));
        assert!(list.iter().any(|m| m.name == "불꽃펀치"));
    }

    #[test]
    #[ignore = "F4 를 구현한 뒤 이 줄을 지우세요"]
    fn f4_고른_기술은_중복이_없고_후보_안에_있다() {
        let team = find_team(&["리자몽"]).unwrap();
        let picked = recommend_moves(team[0], 4);
        assert!(!picked.is_empty() && picked.len() <= 4);
        let ids: HashSet<u32> = picked.iter().map(|m| m.id).collect();
        assert_eq!(ids.len(), picked.len());
        let pool: HashSet<u32> = candidates(team[0]).iter().map(|m| m.id).collect();
        assert!(picked.iter().all(|m| pool.contains(&m.id)));
    }

    #[test]
    #[ignore = "F4 를 구현한 뒤 이 줄을 지우세요"]
    fn f4_하나만_고르면_혼자서_가장_많이_치는_기술이다() {
        let team = find_team(&["리자몽"]).unwrap();
        let defs = defenders();
        let hit = |ms: &[&Move]| coverage_of(ms, &defs).hit_weight;
        let best_single = candidates(team[0]).iter().map(|m| hit(&[*m])).max().unwrap();
        let one = recommend_moves(team[0], 1);
        assert_eq!(one.len(), 1);
        assert_eq!(hit(&[one[0]]), best_single);
    }

    #[test]
    #[ignore = "F4 를 구현한 뒤 이 줄을 지우세요"]
    fn f4_기술을_늘리면_커버리지가_줄지_않는다() {
        let team = find_team(&["리자몽"]).unwrap();
        let defs = defenders();
        let hit = |n: usize| coverage_of(&recommend_moves(team[0], n), &defs).hit_weight;
        assert!(hit(1) <= hit(2) && hit(2) <= hit(3) && hit(3) <= hit(4));
    }
}