use crate::analysis::multiplier_for;
use crate::moves::Move;
use crate::offense::{best_multiplier, defenders};
use crate::pokemon::Pokemon;
use crate::types::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 우리는 효과적으로 칠 수 있고, 그 상대의 자속 기술에 약한 팀원이 하나도 없다.
    Advantage,
    /// 위 둘 다 아니다(약한 팀원이 있어도 절반 미만이거나, 약한 팀원은 없지만 효과적으로 칠 방법이 없다).
    Even,
    /// 그 상대의 자속 기술에 팀원의 절반 이상이 약하다. 우리가 칠 수 있는지와 상관없이 먼저 맞아서 위험하다.
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matchup {
    pub types: Vec<Type>,
    /// 도감에 이 타입 조합의 포켓몬이 몇 마리인지.
    pub weight: u32,
    /// 팀의 기술로 이 상대를 효과적으로(2배 이상) 칠 수 있는가.
    pub we_hit: bool,
    /// 상대의 자속 타입 중 하나에 2배 이상으로 맞는 팀원(팀에서의 순서).
    pub threatened: Vec<usize>,
    /// 상대의 자속 타입 전부를 반감 이하로 받는 팀원(팀에서의 순서).
    pub resists: Vec<usize>,
    pub verdict: Verdict,
}

/// 도감의 타입 조합마다, 이 팀이 그 상대를 칠 수 있는지와 그 상대가 팀원을 위협하는지를 가린다.
/// 상대의 공격은 자신의 타입과 같은 타입(자속) 기술만 본다. 상대가 무엇을 배우는지는 알 수 없고, 자속이 가장 흔한 위협이라서다.
pub fn matchups(team: &[&Pokemon], moves: &[&Move]) -> Vec<Matchup> {
    let members: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
    defenders()
        .into_iter()
        .map(|d| {
            let we_hit = best_multiplier(moves, &d.types) >= 2.0;
            let mut threatened = Vec::new();
            let mut resists = Vec::new();
            for (i, m) in members.iter().enumerate() {
                let worst = d
                    .types
                    .iter()
                    .map(|&stab| multiplier_for(stab, m))
                    .fold(0.0_f32, f32::max);
                if worst >= 2.0 {
                    threatened.push(i);
                } else if worst < 1.0 {
                    resists.push(i);
                }
            }
            let verdict = if !threatened.is_empty() && threatened.len() * 2 >= members.len() {
                Verdict::Danger
            } else if we_hit && threatened.is_empty() {
                Verdict::Advantage
            } else {
                Verdict::Even
            };
            Matchup {
                types: d.types,
                weight: d.weight,
                we_hit,
                threatened,
                resists,
                verdict,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moves::moves;
    use crate::pokemon::find_team;

    fn move_of(kind: Type) -> &'static Move {
        moves()
            .iter()
            .find(|m| m.kind == kind && m.power.unwrap_or(0) >= 50)
            .expect("그 타입의 공격 기술이 있어야 합니다")
    }

    #[test]
    fn 도감의_모든_타입_조합이_한_번씩_나온다() {
        let team = find_team(&["리자몽"]).unwrap();
        let list = matchups(&team, &[]);
        assert_eq!(list.len(), defenders().len());
        assert_eq!(
            list.iter().map(|m| m.weight).sum::<u32>(),
            crate::pokemon::pokedex().len() as u32
        );
    }

    #[test]
    fn 기술이_없으면_칠_수_없고_위협만_가른다() {
        let team = find_team(&["리자몽"]).unwrap();
        let list = matchups(&team, &[]);
        assert!(list.iter().all(|m| !m.we_hit));
        assert!(
            list.iter()
                .all(|m| matches!(m.verdict, Verdict::Danger | Verdict::Even))
        );
        // 풀 단일 타입 상대의 자속 풀 기술은 불꽃/비행 리자몽에게 ¼이라 위협이 아니고 받아 낸다.
        let grass = list.iter().find(|m| m.types == vec![Type::Grass]).unwrap();
        assert!(grass.threatened.is_empty());
        assert_eq!(grass.resists, vec![0]);
        assert_eq!(grass.verdict, Verdict::Even);
        // 물 단일 타입 상대는 불꽃에 2배라 한 명뿐인 팀의 절반 이상이 약하다.
        let water = list.iter().find(|m| m.types == vec![Type::Water]).unwrap();
        assert_eq!(water.threatened, vec![0]);
        assert_eq!(water.verdict, Verdict::Danger);
    }

    #[test]
    fn 칠_수_있고_위협이_없으면_유리하다() {
        let team = find_team(&["리자몽"]).unwrap();
        let fire = move_of(Type::Fire);
        let list = matchups(&team, &[fire]);
        // 풀 상대: 불꽃으로 2배로 치고, 풀 자속은 불꽃/비행에게 반감 이하라 위협이 없다.
        let grass = list.iter().find(|m| m.types == vec![Type::Grass]).unwrap();
        assert!(grass.we_hit);
        assert!(grass.threatened.is_empty());
        assert_eq!(grass.verdict, Verdict::Advantage);
        // 바위 상대: 불꽃으로는 못 치고 바위에 4배로 약하니 위험하다.
        let rock = list.iter().find(|m| m.types == vec![Type::Rock]).unwrap();
        assert!(!rock.we_hit);
        assert_eq!(rock.verdict, Verdict::Danger);
    }

    #[test]
    fn 팀의_절반_미만만_약하면_칠_수_있어도_보통이다() {
        // 리자몽(불꽃/비행)은 바위에 4배로 약하지만 가디안(에스퍼/페어리)·루카리오(격투/강철)는 아니다.
        let team = find_team(&["리자몽", "가디안", "루카리오"]).unwrap();
        let water = move_of(Type::Water);
        let list = matchups(&team, &[water]);
        let rock = list.iter().find(|m| m.types == vec![Type::Rock]).unwrap();
        assert!(rock.we_hit, "물 기술은 바위를 2배로 친다");
        assert_eq!(rock.threatened, vec![0]);
        assert_eq!(rock.verdict, Verdict::Even);
    }

    #[test]
    fn 절반_이상이_약하면_위험하다() {
        // 불꽃/비행(리자몽)과 물/비행(갸라도스)은 둘 다 전기·바위에 약하다.
        let team = find_team(&["리자몽", "갸라도스", "루카리오"]).unwrap();
        let list = matchups(&team, &[]);
        let rock = list.iter().find(|m| m.types == vec![Type::Rock]).unwrap();
        assert_eq!(rock.threatened, vec![0, 1]);
        assert_eq!(rock.verdict, Verdict::Danger);
    }
}
