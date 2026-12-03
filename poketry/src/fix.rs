use crate::analysis::{
    Weakness, is_caution, multiplier_for, team_weakness, uncovered_weakness, weak_spot,
};

/// 한 번에 보여 줄 보완 대상 타입의 최대 개수(위험 → 주의 순으로 채운다).
pub const MAX_TARGETS: usize = 4;
use crate::pokemon::Pokemon;
use crate::types::{Type, effectiveness};

/// 한 약점 타입을 보완하려고 팀원 한 명을 같은 타입 조합의 포켓몬들로 바꾸는 선택지.
#[derive(Debug, Clone)]
pub struct FixOption<'a> {
    /// 들어오는 포켓몬의 타입 조합(정렬됨).
    pub shape: Vec<Type>,
    /// 그 조합의 포켓몬(팀에 없는 것만, 잡기 쉬운 순).
    pub candidates: Vec<&'a Pokemon>,
    /// 바꾼 뒤 그 타입에 약점인 팀원 수.
    pub weak_after: u32,
    /// 바꾼 뒤의 위험 타입 수.
    pub spot_count: usize,
    /// 바꾼 뒤, 받아 줄 팀원이 없는 약점의 수(`uncovered_weakness`, 적을수록 좋다).
    pub uncovered: i32,
    /// 지금은 위험 타입인데 바꾸면 위험이 아니게 되는 타입.
    pub fills: Vec<Type>,
    /// 지금은 아닌데 바꾸면 새로 위험해지는 타입.
    pub opens: Vec<Type>,
    /// 들어오는 타입 조합 중 그 위험 타입을 반감 이하로 받아 주는 타입(나머지 타입은 막는 데 도움이 안 된다).
    pub resisting: Vec<Type>,
    /// 그 위험 타입에 대한 이 조합의 배율(0, ¼, ½).
    pub multiplier: f32,
    /// 들어오는 조합의 타입마다, 그 위험 타입 공격을 받는 배율(0·½·1·2). 조합의 순서와 같다.
    pub effects: Vec<(Type, f32)>,
    /// 이 조합이 2배 이상으로 맞는 공격 타입과 배율(심한 순). 새 포켓몬이 가져오는 약점이다.
    pub shape_weak: Vec<(Type, f32)>,
}

impl FixOption<'_> {
    /// 이 조합이 4배로 맞는 공격 타입 수.
    pub fn quad_weak(&self) -> usize {
        self.shape_weak.iter().filter(|(_, m)| *m >= 4.0).count()
    }
}

#[derive(Debug, Clone)]
pub struct FixMember<'a> {
    pub out: &'a Pokemon,
    /// 좋은 순: (바꾼 뒤 위험 타입 수, 받아 줄 팀원이 없는 약점 수).
    pub options: Vec<FixOption<'a>>,
}

#[derive(Debug, Clone)]
pub struct WeakFix<'a> {
    pub weak_type: Type,
    /// 위험 타입이면 true, 주의 타입(약점 2명 이상 또는 4배 약점)이면 false.
    pub danger: bool,
    /// 그 타입에 약점(2배 이상)인 팀원.
    pub weak_members: Vec<&'a Pokemon>,
    pub members: Vec<FixMember<'a>>,
}

fn after_state(team: &[Vec<Type>]) -> (usize, i32, Vec<Type>) {
    let table = crate::analysis::weakness_of(team);
    let spots = weak_spot(&table);
    (spots.len(), uncovered_weakness(&table), spots)
}

/// 팀의 위험 타입마다, 그 타입을 반감·무효로 받는 포켓몬으로 약점인 팀원을 바꾸는 방법을 돌려준다.
/// 점수가 아니라 약점으로만 고른다: 그 타입에 약한 팀원을 빼고, 그 타입을 반감 이하로 받는 포켓몬을 넣는다.
/// 좋고 나쁨은 (바꾼 뒤 위험 타입 수, 받아 줄 팀원이 없는 약점 수)로 가린다.
/// 위험 타입은 팀 점수가 낮은 순(가장 심한 것부터)으로 나열한다.
pub fn recommend_weak_fixes<'a>(team: &[&'a Pokemon], pokedex: &'a [Pokemon]) -> Vec<WeakFix<'a>> {
    let base: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
    let table = team_weakness(team);
    let mut spots = weak_spot(&table);
    spots.sort_by_key(|t| {
        table
            .iter()
            .find(|w| w.attack_type == *t)
            .map_or(0, |w| w.points)
    });
    // 보완 대상: 위험 타입 먼저, 이어서 주의 타입(4배 약점 → 약점 많은 순 → 받아 줄 팀원 적은 순). 최대 MAX_TARGETS개.
    let mut cautions: Vec<&Weakness> = table.iter().filter(|w| is_caution(w)).collect();
    cautions.sort_by_key(|w| {
        (
            std::cmp::Reverse(w.weak4_count),
            std::cmp::Reverse(w.weak_count),
            w.resist_count + w.immune_count,
        )
    });
    let targets: Vec<(Type, bool)> = spots
        .iter()
        .map(|&t| (t, true))
        .chain(cautions.iter().map(|w| (w.attack_type, false)))
        .take(MAX_TARGETS)
        .collect();

    let mut shapes: Vec<(Vec<Type>, Vec<&'a Pokemon>)> = Vec::new();
    for p in pokedex
        .iter()
        .filter(|p| !team.iter().any(|t| t.id == p.id))
    {
        let mut shape = p.types();
        shape.sort_by_key(|&t| t as u8);
        match shapes.iter_mut().find(|(s, _)| *s == shape) {
            Some((_, list)) => list.push(p),
            None => shapes.push((shape, vec![p])),
        }
    }
    let current_spots = spots.clone();

    let mut fixes = Vec::new();
    for &(weak_type, danger) in &targets {
        let weak_idx: Vec<usize> = base
            .iter()
            .enumerate()
            .filter(|(_, m)| multiplier_for(weak_type, m) >= 2.0)
            .map(|(i, _)| i)
            .collect();
        let mut members: Vec<FixMember<'a>> = Vec::new();
        for &i in &weak_idx {
            let mut options: Vec<FixOption<'a>> = Vec::new();
            for (shape, candidates) in &shapes {
                if multiplier_for(weak_type, shape) >= 1.0 {
                    continue;
                }
                let mut trial = base.clone();
                trial[i] = shape.clone();
                let (spot_count, uncovered, after_spots) = after_state(&trial);
                let weak_after = trial
                    .iter()
                    .filter(|m| multiplier_for(weak_type, m) >= 2.0)
                    .count() as u32;
                let mut candidates = candidates.clone();
                candidates.sort_by_key(|p| std::cmp::Reverse(p.capture_rate));
                let resisting: Vec<Type> = shape
                    .iter()
                    .copied()
                    .filter(|&t| effectiveness(weak_type, t) < 1.0)
                    .collect();
                let mut shape_weak: Vec<(Type, f32)> = Type::ALL
                    .iter()
                    .filter_map(|&a| {
                        let m = multiplier_for(a, shape);
                        (m >= 2.0).then_some((a, m))
                    })
                    .collect();
                shape_weak.sort_by(|a, b| b.1.total_cmp(&a.1));
                options.push(FixOption {
                    shape: shape.clone(),
                    candidates,
                    weak_after,
                    spot_count,
                    uncovered,
                    fills: current_spots
                        .iter()
                        .copied()
                        .filter(|t| !after_spots.contains(t))
                        .collect(),
                    opens: after_spots
                        .iter()
                        .copied()
                        .filter(|t| !current_spots.contains(t))
                        .collect(),
                    effects: shape
                        .iter()
                        .map(|&t| (t, effectiveness(weak_type, t)))
                        .collect(),
                    resisting,
                    multiplier: multiplier_for(weak_type, shape),
                    shape_weak,
                });
            }
            // 위험 타입 수가 같으면 4배로 맞는 약점이 없는 조합을 앞에 둔다(4배 약점은 들여오는 큰 부담이라서).
            // 그다음 받아 줄 팀원이 없는 약점, 새 위험, 막는 데 도움이 안 되는 군더더기 타입이 적은 순이다.
            // 예: 불꽃에 4배인 벌레/강철보다 강철 단일이나 강철/페어리가 앞.
            options.sort_by_key(|o| {
                (
                    o.spot_count,
                    o.quad_weak(),
                    o.uncovered,
                    o.opens.len(),
                    o.shape.len() - o.resisting.len(),
                )
            });
            if !options.is_empty() {
                members.push(FixMember {
                    out: team[i],
                    options,
                });
            }
        }
        members.sort_by_key(|m| {
            let o = &m.options[0];
            (o.spot_count, o.uncovered)
        });
        fixes.push(WeakFix {
            weak_type,
            danger,
            weak_members: weak_idx.iter().map(|&i| team[i]).collect(),
            members,
        });
    }
    fixes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pokemon::{find_team, pokedex};

    fn team() -> Vec<&'static Pokemon> {
        find_team(&[
            "메가니움",
            "이상해꽃",
            "리자몽",
            "파이어로",
            "갸라도스",
            "마기라스",
        ])
        .unwrap()
    }

    #[test]
    fn 위험_타입마다_그_타입에_약한_팀원을_바꾸는_방법이_나온다() {
        let team = team();
        let fixes = recommend_weak_fixes(&team, pokedex());
        let table = team_weakness(&team);
        let spots = weak_spot(&table);
        // 위험 타입이 먼저 나오고(최대 MAX_TARGETS개), 모자라면 주의 타입이 이어진다
        assert!(fixes.len() <= MAX_TARGETS);
        let danger = fixes.iter().take_while(|f| f.danger).count();
        assert_eq!(danger, spots.len().min(MAX_TARGETS));
        // 위험 타입은 점수가 낮은 순
        let points: Vec<i32> = fixes
            .iter()
            .take(danger)
            .map(|f| {
                table
                    .iter()
                    .find(|w| w.attack_type == f.weak_type)
                    .unwrap()
                    .points
            })
            .collect();
        assert!(points.windows(2).all(|w| w[0] <= w[1]), "{points:?}");
        for f in &fixes {
            assert!(!f.weak_members.is_empty());
            for p in &f.weak_members {
                assert!(multiplier_for(f.weak_type, &p.types()) >= 2.0);
            }
            for m in &f.members {
                // 빠지는 팀원은 그 타입에 약한 팀원이다
                assert!(f.weak_members.iter().any(|p| p.id == m.out.id));
                assert!(!m.options.is_empty());
                let keys: Vec<(usize, usize)> = m
                    .options
                    .iter()
                    .map(|o| (o.spot_count, o.quad_weak()))
                    .collect();
                assert!(keys.windows(2).all(|w| w[0] <= w[1]), "{keys:?}");
                for o in &m.options {
                    for c in &o.candidates {
                        // 들어오는 포켓몬은 그 타입을 반감 이하로 받고, 팀에 없다
                        assert!(multiplier_for(f.weak_type, &c.types()) < 1.0, "{}", c.name);
                        assert!(!team.iter().any(|t| t.id == c.id));
                    }
                    assert!(o.fills.iter().all(|t| spots.contains(t)));
                    assert!(o.opens.iter().all(|t| !spots.contains(t)));
                }
            }
        }
    }

    #[test]
    fn 바꾼_뒤_값은_다시_계산한_값과_같다() {
        let team = team();
        let fixes = recommend_weak_fixes(&team, pokedex());
        let f = &fixes[0];
        let m = &f.members[0];
        let o = &m.options[0];
        let mut after: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
        let i = team.iter().position(|t| t.id == m.out.id).unwrap();
        after[i] = o.candidates[0].types();
        let (spot_count, uncovered, _) = after_state(&after);
        assert_eq!((spot_count, uncovered), (o.spot_count, o.uncovered));
        let weak_after = after
            .iter()
            .filter(|t| multiplier_for(f.weak_type, t) >= 2.0)
            .count() as u32;
        assert_eq!(weak_after, o.weak_after);
        assert!(o.weak_after < f.weak_members.len() as u32);
    }

    #[test]
    fn 위험_타입_보완이_위험_타입_수만큼_먼저_나온다() {
        // 위험 타입이 적거나 없어도 주의 타입 보완이 이어질 수 있다. 위험 타입마다 보완이 하나씩 먼저 나온다.
        let team = find_team(&["리자몽"]).unwrap();
        let fixes = recommend_weak_fixes(&team, pokedex());
        let spots = weak_spot(&team_weakness(&team));
        // 위험 타입 보완이 먼저 나오고, 위험이 없어도 주의 타입 보완이 이어질 수 있다
        assert_eq!(fixes.iter().filter(|f| f.danger).count(), spots.len());
    }

    #[test]
    fn 막아_주는_타입과_새_약점을_함께_알려_준다() {
        let team = team();
        let fixes = recommend_weak_fixes(&team, pokedex());
        for f in &fixes {
            for m in &f.members {
                for o in &m.options {
                    assert!(
                        !o.resisting.is_empty(),
                        "반감 이하로 받는 타입이 하나는 있다"
                    );
                    assert!(
                        o.resisting
                            .iter()
                            .all(|t| o.shape.contains(t) && effectiveness(f.weak_type, *t) < 1.0)
                    );
                    assert!(o.multiplier < 1.0);
                    assert!(o.shape_weak.iter().all(|(_, mult)| *mult >= 2.0));
                    assert!(o.shape_weak.windows(2).all(|w| w[0].1 >= w[1].1), "심한 순");
                    for (a, mult) in &o.shape_weak {
                        assert_eq!(*mult, multiplier_for(*a, &o.shape));
                    }
                }
            }
        }
    }

    #[test]
    fn 같은_조건이면_4배_약점과_군더더기_타입이_없는_조합이_앞에_온다() {
        let team = team();
        for f in &fixes_of(&team) {
            for m in &f.members {
                let keys: Vec<(usize, usize, i32, usize, usize)> = m
                    .options
                    .iter()
                    .map(|o| {
                        (
                            o.spot_count,
                            o.quad_weak(),
                            o.uncovered,
                            o.opens.len(),
                            o.shape.len() - o.resisting.len(),
                        )
                    })
                    .collect();
                assert!(keys.windows(2).all(|w| w[0] <= w[1]), "{keys:?}");
            }
        }
    }

    fn fixes_of<'a>(team: &[&'a Pokemon]) -> Vec<WeakFix<'a>> {
        recommend_weak_fixes(team, pokedex())
    }

    #[test]
    fn 들어오는_조합의_타입마다_배율을_알려_준다() {
        let team = team();
        for f in &recommend_weak_fixes(&team, pokedex()) {
            for m in &f.members {
                for o in &m.options {
                    assert_eq!(
                        o.effects.iter().map(|(t, _)| *t).collect::<Vec<_>>(),
                        o.shape
                    );
                    let product: f32 = o.effects.iter().map(|(_, m)| *m).product();
                    assert_eq!(product, o.multiplier);
                    // 반감 이하로 받는 타입이 곧 effects 에서 1보다 작은 타입이다
                    let below: Vec<Type> = o
                        .effects
                        .iter()
                        .filter(|(_, m)| *m < 1.0)
                        .map(|(t, _)| *t)
                        .collect();
                    assert_eq!(below, o.resisting);
                }
            }
        }
    }
}
