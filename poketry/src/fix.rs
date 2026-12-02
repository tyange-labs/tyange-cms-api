use crate::analysis::{multiplier_for, team_weakness, uncovered_weakness, weak_spot};
use crate::pokemon::Pokemon;
use crate::types::Type;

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
    for &weak_type in &spots {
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
                });
            }
            options.sort_by_key(|o| (o.spot_count, o.uncovered, o.opens.len()));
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
        assert_eq!(fixes.len(), spots.len());
        // 위험 타입은 점수가 낮은 순
        let points: Vec<i32> = fixes
            .iter()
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
                let keys: Vec<(usize, i32)> = m
                    .options
                    .iter()
                    .map(|o| (o.spot_count, o.uncovered))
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
    fn 위험_타입이_없으면_비어_있다() {
        // 약점이 겹치지 않는 팀(차오꿀 구성)은 위험 타입이 적거나 없을 수 있다. 비어 있으면 빈 목록이다.
        let team = find_team(&["리자몽"]).unwrap();
        let fixes = recommend_weak_fixes(&team, pokedex());
        let spots = weak_spot(&team_weakness(&team));
        assert_eq!(fixes.len(), spots.len());
    }
}
