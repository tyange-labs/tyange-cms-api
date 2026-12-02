use crate::analysis::multiplier_for;
use crate::moves::{DamageClass, Move, learnable};
use crate::pokemon::{Pokemon, pokedex};
use crate::types::Type;

const MIN_POWER: u32 = 50;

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

// TODO(F1): best_multiplier
//   이 함수는 질문 하나에 답한다. "내가 가진 공격 기술들 중에서, 이 상대에게 가장 잘 먹히는 기술은 몇 배로 들어가나?"
//   예를 들어 불꽃 기술과 물 기술을 들고 있고 상대가 풀 타입이면, 불꽃은 2배, 물은 0.5배다. 가장 잘 먹히는 쪽이 2배이니 답은 2.0이다.
//   돌려주는 것은 기술이 아니라 숫자다. 어떤 기술이 제일 좋은지는 알려 주지 않고, 제일 좋은 기술의 배율만 알려 준다.
//   숫자의 뜻: 2.0·4.0은 효과가 굉장한 기술이 있다는 것, 1.0은 보통, 0.5·0.25는 있어도 별로, 0.0은 상대에게 피해를 줄 수 있는 기술이 하나도 없다는 것이다.
//
//   피해를 주는 기술만 센다. 능력치를 올리거나 상태이상을 거는 기술(변화기)은 상대를 때리지 못해서 "얼마나 잘 때리나"에 답할 수 없다.
//   그런 기술은 없는 것처럼 건너뛴다. 가방에서 기술을 하나씩 꺼내 보다가 "이건 안 때리네" 싶으면 옆에 치워 두고 다음 기술을 계속 본다. 거기서 함수를 끝내는 게 아니다.
//   때리는 기술인지는 기술의 분류(물리·특수·변화)와 위력으로 가린다. 위력은 "없음"일 수도 있고 숫자일 수도 있는데, 그 숫자가 0일 때도 있다(변화기인 하바네로엑기스).
//   그래서 위력이 없거나 0인 기술은 때리지 못한다고 본다. 때리는 기술이 하나도 없으면 비교할 것이 없으니 답은 0.0이다.
//
//   한 기술이 상대에게 몇 배인지는 multiplier_for 가 이미 계산해 준다. 상대가 두 타입이면 알아서 곱해 준다. 이 함수가 직접 계산할 필요는 없다.
//   기술은 타입이 하나뿐이다(m.kind). 타입이 둘일 수 있는 것은 상대 쪽이다.
//   숫자(f32)는 목록에서 바로 가장 큰 값을 뽑는 iter().max() 를 쓸 수 없다. 대신 두 숫자 중 큰 쪽을 고르는 a.max(b) 는 쓸 수 있다.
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

// TODO(F2): coverage_of
//   F1 이 "이 상대 하나"에게 얼마나 잘 먹히는지 답했다면, 이 함수는 "상대 전체"에 대해 답한다. "이 기술들로 효과적으로 칠 수 있는 상대가 도감에서 얼마나 되나?"
//   상대 목록(defenders())은 타입 조합마다 한 줄이다. 각 줄에는 그 조합의 포켓몬이 도감에 몇 마리인지(weight)가 적혀 있고, 이 마릿수가 그 줄의 무게다.
//   "효과적으로 친다"는 F1 의 답이 2.0 이상인 경우다. 2배 이상이면 효과가 굉장하다고 본다.
//
//   돌려주는 것은 세 가지다. 상대가 도감에 모두 몇 마리인지(전체 무게), 그중 몇 마리를 효과적으로 칠 수 있는지(친다 무게), 효과적으로 칠 수 없는 타입 조합의 목록(상대 목록에 나온 순서 그대로).
//   줄을 하나씩 보면서, 효과적으로 칠 수 있으면 그 줄의 무게를 "친다" 쪽에 더하고, 아니면 그 타입 조합을 "못 치는 목록"에 적는다.
//   전체 무게는 칠 수 있든 없든 모든 줄의 무게를 더한 것이다.
//   배율은 소수(f32)라서 "같다"는 비교(==)는 믿을 수 없다. "2.0 이상인가"로 판단한다.
//   생각해 볼 것: 무게를 마릿수 그대로 쓰면 포켓몬이 많은 타입 조합이 더 중요해진다. 이게 좋은 점과 아쉬운 점은 무엇일까?
//   확인: f2 테스트의 #[ignore] 를 지우고 `cargo test -p poketry offense::tests::f2`.
pub fn coverage_of(moves: &[&Move], defenders: &[Defender]) -> Coverage {
    let mut hit_weight: u32 = 0;
    let mut total_weight: u32 = 0;
    let mut uncovered: Vec<Vec<Type>> = Vec::new();

    for d in defenders {
        total_weight += d.weight;
        if best_multiplier(moves, &d.types) >= 2.0 {
            hit_weight += d.weight;
        } else {
            uncovered.push(d.types.clone());
        }
    }

    Coverage {
        hit_weight,
        total_weight,
        uncovered,
    }
}

// TODO(F3): candidates
//   포켓몬 한 마리가 배울 수 있는 기술은 수십 개다. 그중 "기술 4개를 고를 때 후보로 올려 볼 만한 것"만 추려서 돌려주는 함수다.
//   배우는 기술 목록은 learnable(pokemon.id) 가 준다. 이 목록은 (기술, 어떻게 배우나) 쌍인데, 여기서는 기술만 필요하다.
//
//   후보에서 뺄 것은 두 가지다. 하나는 피해를 주지 않는 기술이다(F1 과 같은 기준). 다른 하나는 위력이 너무 낮은 기술이다.
//   "너무 낮다"의 기준은 직접 정한다. 위력 18 짜리 연속펀치(노말)를 4개 중 하나로 들고 갈 만한가? 명중률이 낮은 기술은 어떻게 볼지도 생각해 본다(명중도 "없음"일 수 있다).
//   돌려주는 기술은 복사하지 않고 가리키는 것 그대로(&'static Move) 담는다. learnable 이 이미 그렇게 주니, 그대로 이어 담으면 된다.
//   확인: f3 테스트의 #[ignore] 를 지우고 `cargo test -p poketry offense::tests::f3`.
pub fn candidates(pokemon: &Pokemon) -> Vec<&'static Move> {
    learnable(pokemon.id)
        .iter()
        .map(|l| l.0)
        .filter(|m| m.class != DamageClass::Status && m.power >= Some(MIN_POWER))
        .collect()
}

// TODO(F4): recommend_moves
//   후보 중에서 count 개를 골라, 도감 전체에서 효과적으로 칠 수 있는 상대가 가장 많아지게 하는 함수다. 들고 갈 수 있는 기술은 4개뿐이라, 서로 겹치지 않게 골라야 한다.
//
//   고르는 방법은 "욕심쟁이"다. 아무것도 안 고른 상태에서 후보를 하나씩 "이 기술 하나만 들고 가면 효과적으로 칠 수 있는 상대가 몇 마리인가"로 비교해서 가장 많은 기술을 먼저 뽑는다.
//   그다음부터는 이미 고른 것에 더했을 때 "새로 늘어나는" 마릿수가 가장 큰 기술을 뽑는다. 이미 고른 기술이 치는 상대는 또 세지 않는다.
//   그래서 비슷한 타입의 기술만 줄줄이 뽑히지 않고, 서로의 부족한 곳을 채워 주는 기술이 뽑힌다.
//   이미 고른 기술은 다시 고르지 않는다. 후보가 count 보다 적으면 있는 만큼만 돌려준다.
//
//   늘어나는 양이 같은 후보가 여럿이면 하나를 정해야 한다. 기준은 직접 정한다. 예를 들어 포켓몬 자신의 타입과 같은 타입의 기술(자속)을 먼저, 그다음 위력이 큰 것. 정한 이유를 한 줄 적어 둔다.
//   비교할 값은 소수(f32)가 아니라 마릿수(정수)로 두면 다루기 쉽다.
//   생각해 볼 것: 욕심쟁이가 항상 최선은 아니다. 첫 선택이 가장 커 보여도 둘째·셋째와 잘 안 맞는 경우를 하나 만들어 본다.
//   확인: f4 테스트의 #[ignore] 를 지우고 `cargo test -p poketry offense::tests::f4`.
#[allow(unused_variables)]
pub fn recommend_moves(pokemon: &Pokemon, count: usize) -> Vec<&'static Move> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pokemon::find_team;
    use Type::*;
    use std::collections::HashSet;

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
        assert_eq!(
            list.iter().map(|d| d.weight as usize).sum::<usize>(),
            pokedex().len()
        );
        let mut shapes: Vec<&Vec<Type>> = list.iter().map(|d| &d.types).collect();
        shapes.sort_by_key(|t| t.iter().map(|&x| x as u8).collect::<Vec<_>>());
        shapes.dedup();
        assert_eq!(shapes.len(), list.len());
    }

    #[test]
    fn f1_가장_큰_배율을_돌려준다() {
        let fire = mv(Fire, Some(80), DamageClass::Special);
        let water = mv(Water, Some(80), DamageClass::Special);
        assert_eq!(best_multiplier(&[&fire, &water], &[Grass]), 2.0);
        assert_eq!(best_multiplier(&[&fire, &water], &[Water]), 0.5);
        assert_eq!(best_multiplier(&[&fire, &water], &[Ground]), 2.0);
        assert_eq!(best_multiplier(&[&fire], &[Grass, Bug]), 4.0);
    }

    #[test]
    fn f1_피해를_주지_않는_기술은_세지_않는다() {
        let none = mv(Electric, None, DamageClass::Status);
        let zero = mv(Electric, Some(0), DamageClass::Status);
        assert_eq!(best_multiplier(&[&none], &[Water]), 0.0);
        assert_eq!(best_multiplier(&[&zero], &[Water]), 0.0);
        assert_eq!(best_multiplier(&[], &[Water]), 0.0);
    }

    #[test]
    fn f2_효과적으로_칠_수_있는_무게를_센다() {
        let defs = vec![
            Defender {
                types: vec![Grass],
                weight: 3,
            },
            Defender {
                types: vec![Water],
                weight: 2,
            },
            Defender {
                types: vec![Fire],
                weight: 1,
            },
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
        let best_single = candidates(team[0])
            .iter()
            .map(|m| hit(&[*m]))
            .max()
            .unwrap();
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
