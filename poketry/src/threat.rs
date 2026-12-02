use crate::analysis::multiplier_for;
use crate::offense::defenders;
use crate::pokemon::Pokemon;
use crate::types::Type;

/// 공격 타입 한 개 또는 두 개로 팀을 겨눴을 때의 결과. 상대가 무엇을 배우는지는 가정하지 않고 타입 상성만 본다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Threat {
    /// 공격 타입 한 개 또는 두 개(타입 순서대로 정렬).
    pub attack: Vec<Type>,
    /// 이 타입들의 기술 중 하나라도 2배 이상으로 맞는 팀원(팀에서의 순서).
    pub threatened: Vec<usize>,
    /// 이 타입들의 기술을 전부 반감 이하로 받는 팀원(팀에서의 순서).
    pub resists: Vec<usize>,
    /// 2배는 1점, 4배는 2점으로 센, 팀원이 맞는 정도의 합(같은 인원이면 이 값이 큰 쪽이 더 위험하다).
    pub severity: u32,
    /// 도감에 이 타입들을 (정확히 그 조합으로) 가진 포켓몬이 몇 마리인지. 한 개짜리는 그 타입을 가진 포켓몬 수.
    pub dex_weight: u32,
}

fn threat_of(attack: &[Type], members: &[Vec<Type>], dex: &[(Vec<Type>, u32)]) -> Threat {
    let mut threatened = Vec::new();
    let mut resists = Vec::new();
    let mut severity = 0;
    for (i, m) in members.iter().enumerate() {
        let multipliers: Vec<f32> = attack.iter().map(|&a| multiplier_for(a, m)).collect();
        let worst = multipliers.iter().copied().fold(0.0_f32, f32::max);
        if worst >= 4.0 {
            severity += 2;
            threatened.push(i);
        } else if worst >= 2.0 {
            severity += 1;
            threatened.push(i);
        } else if worst < 1.0 {
            resists.push(i);
        }
    }
    let dex_weight = dex
        .iter()
        .filter(|(types, _)| match attack {
            [one] => types.contains(one),
            _ => types.as_slice() == attack,
        })
        .map(|(_, w)| *w)
        .sum();
    Threat {
        attack: attack.to_vec(),
        threatened,
        resists,
        severity,
        dex_weight,
    }
}

/// 팀에 가장 위험한 공격 타입 조합 순으로(위협받는 팀원 수, 맞는 정도, 도감의 흔한 정도) 돌려준다.
/// 한 개짜리와 두 개짜리를 모두 계산한다. 두 개짜리는 두 타입이 각각 서로 다른 팀원을 더해 줄 때만 의미가 있어서,
/// 한 타입이 이미 같은 팀원을 다 맞히는 조합(다른 타입이 군더더기)은 뺀다.
pub fn threats(team: &[&Pokemon]) -> Vec<Threat> {
    let members: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
    let dex: Vec<(Vec<Type>, u32)> = defenders()
        .into_iter()
        .map(|d| (d.types, d.weight))
        .collect();
    let mut singles: Vec<Threat> = Type::ALL
        .iter()
        .map(|&a| threat_of(&[a], &members, &dex))
        .collect();
    let mut list: Vec<Threat> = Vec::new();
    for i in 0..Type::ALL.len() {
        for j in (i + 1)..Type::ALL.len() {
            let pair = threat_of(&[Type::ALL[i], Type::ALL[j]], &members, &dex);
            let (a, b) = (&singles[i], &singles[j]);
            let adds = |x: &Threat, other: &Threat| {
                x.threatened.iter().any(|m| !other.threatened.contains(m))
            };
            if adds(a, b) && adds(b, a) {
                list.push(pair);
            }
        }
    }
    list.append(&mut singles);
    list.sort_by(|x, y| {
        (y.threatened.len(), y.severity, y.dex_weight, x.attack.len()).cmp(&(
            x.threatened.len(),
            x.severity,
            x.dex_weight,
            y.attack.len(),
        ))
    });
    list
}

/// 팀원들이 2배 이상으로 맞는 공격 타입별로 팀원 비트 마스크를 만든다(팀원은 최대 6명).
fn weak_masks(members: &[Vec<Type>]) -> Vec<u8> {
    Type::ALL
        .iter()
        .map(|&a| {
            members
                .iter()
                .enumerate()
                .filter(|(_, m)| multiplier_for(a, m) >= 2.0)
                .fold(0u8, |mask, (i, _)| mask | (1 << i))
        })
        .collect()
}

/// 공격 타입 한 개·두 개 조합 중 가장 많은 팀원을 한꺼번에 약하게 하는 조합의 인원수(`worst`)와,
/// 그 인원수에 이르는 두 타입 조합의 수(`at_worst`)를 돌려준다. 둘 다 작을수록 팀이 안전하다.
pub fn worst_threat(members: &[Vec<Type>]) -> (usize, usize) {
    let masks = weak_masks(members);
    let mut worst = masks
        .iter()
        .map(|m| m.count_ones() as usize)
        .max()
        .unwrap_or(0);
    let mut at_worst = 0;
    for i in 0..masks.len() {
        for j in (i + 1)..masks.len() {
            let n = (masks[i] | masks[j]).count_ones() as usize;
            if n > worst {
                worst = n;
                at_worst = 1;
            } else if n == worst {
                at_worst += 1;
            }
        }
    }
    (worst, at_worst)
}

#[derive(Debug, Clone)]
pub struct ThreatSwap<'a> {
    pub out: &'a Pokemon,
    /// 들어오는 포켓몬의 타입 조합(정렬됨).
    pub shape: Vec<Type>,
    pub candidates: Vec<&'a Pokemon>,
    /// 바꾼 뒤 가장 많은 팀원을 한꺼번에 약하게 하는 조합의 인원수와 그 조합 수.
    pub worst: usize,
    pub at_worst: usize,
}

/// 팀원 한 명을 도감의 포켓몬으로 바꿨을 때 "가장 위험한 공격 타입 조합"이 나아지는 교체를 좋은 순으로 돌려준다.
/// 나아졌다는 건 (가장 많이 약한 인원수, 그 인원수에 이르는 조합 수)가 더 작아졌다는 뜻이다.
/// 팀에서 누가 빠지는지, 들어오는 타입 조합이 무엇인지에 따라 결과가 정해져서 타입 조합별로 묶어 계산한다.
pub fn recommend_threat_swaps<'a>(
    team: &[&'a Pokemon],
    pokedex: &'a [Pokemon],
) -> Vec<ThreatSwap<'a>> {
    let base: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
    let current = worst_threat(&base);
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
    let mut result = Vec::new();
    for (i, out) in team.iter().enumerate() {
        for (shape, candidates) in &shapes {
            let mut trial = base.clone();
            trial[i] = shape.clone();
            let (worst, at_worst) = worst_threat(&trial);
            if (worst, at_worst) < current {
                let mut candidates = candidates.clone();
                candidates.sort_by_key(|p| std::cmp::Reverse(p.capture_rate));
                result.push(ThreatSwap {
                    out,
                    shape: shape.clone(),
                    candidates,
                    worst,
                    at_worst,
                });
            }
        }
    }
    result.sort_by_key(|s| (s.worst, s.at_worst));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pokemon::find_team;

    fn find<'a>(list: &'a [Threat], attack: &[Type]) -> Option<&'a Threat> {
        list.iter().find(|t| t.attack == attack)
    }

    #[test]
    fn 한_타입이_팀원을_얼마나_위협하는지_센다() {
        // 리자몽(불꽃/비행)은 바위에 4배, 전기·물에 2배로 약하고 풀·벌레·격투는 반감 이하로 받는다.
        let team = find_team(&["리자몽"]).unwrap();
        let list = threats(&team);
        let rock = find(&list, &[Type::Rock]).unwrap();
        assert_eq!((rock.threatened.clone(), rock.severity), (vec![0], 2));
        let water = find(&list, &[Type::Water]).unwrap();
        assert_eq!((water.threatened.clone(), water.severity), (vec![0], 1));
        let grass = find(&list, &[Type::Grass]).unwrap();
        assert!(grass.threatened.is_empty());
        assert_eq!(grass.resists, vec![0]);
        let normal = find(&list, &[Type::Normal]).unwrap();
        assert!(normal.threatened.is_empty() && normal.resists.is_empty());
    }

    #[test]
    fn 두_타입은_서로_다른_팀원을_더해_줄_때만_나온다() {
        // 리자몽(불꽃/비행)은 바위·전기·물에, 루카리오(격투/강철)는 불꽃·땅·격투에 약하다.
        let team = find_team(&["리자몽", "루카리오"]).unwrap();
        let list = threats(&team);
        let rock_fire = find(&list, &[Type::Fire, Type::Rock]).unwrap();
        assert_eq!(rock_fire.threatened, vec![0, 1]);
        // 바위와 전기는 둘 다 리자몽만 맞히므로 조합으로는 군더더기라 나오지 않는다.
        assert!(find(&list, &[Type::Electric, Type::Rock]).is_none());
    }

    #[test]
    fn 많이_위협하는_조합이_앞에_온다() {
        let team = find_team(&["리자몽", "루카리오", "갸라도스"]).unwrap();
        let list = threats(&team);
        let keys: Vec<(usize, u32)> = list
            .iter()
            .map(|t| (t.threatened.len(), t.severity))
            .collect();
        assert!(keys.windows(2).all(|w| w[0] >= w[1]), "{keys:?}");
        assert!(list[0].threatened.len() >= 2);
    }

    #[test]
    fn 도감_흔한_정도는_조합은_정확히_그_조합_한_개짜리는_그_타입_전부를_센다() {
        let team = find_team(&["리자몽"]).unwrap();
        let list = threats(&team);
        let dex = crate::pokemon::pokedex();
        let fire = find(&list, &[Type::Fire]).unwrap();
        assert_eq!(
            fire.dex_weight as usize,
            dex.iter()
                .filter(|p| p.types().contains(&Type::Fire))
                .count()
        );
        let single_total: u32 = list
            .iter()
            .filter(|t| t.attack.len() == 1)
            .map(|t| t.dex_weight)
            .sum();
        assert!(
            single_total as usize >= dex.len(),
            "한 포켓몬이 두 타입이면 두 번 센다"
        );
    }

    #[test]
    fn 가장_위험한_조합의_인원수와_조합_수를_센다() {
        // 리자몽(불꽃/비행)은 바위·전기·물에, 루카리오(격투/강철)는 불꽃·땅·격투에 약하다. 둘을 함께 맞히는 건 서로 다른 타입 한 쌍이다.
        let team = find_team(&["리자몽", "루카리오"]).unwrap();
        let members: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
        let (worst, at_worst) = worst_threat(&members);
        assert_eq!(worst, 2);
        assert!(at_worst >= 1);
        // 한 명뿐이면 최악은 1명.
        let one = vec![members[0].clone()];
        assert_eq!(worst_threat(&one).0, 1);
    }

    #[test]
    fn 위협을_줄이는_교체만_좋은_순으로_나온다() {
        let team = find_team(&["리자몽", "갸라도스", "루카리오"]).unwrap();
        let members: Vec<Vec<Type>> = team.iter().map(|p| p.types()).collect();
        let current = worst_threat(&members);
        let swaps = recommend_threat_swaps(&team, crate::pokemon::pokedex());
        assert!(!swaps.is_empty());
        assert!(swaps.iter().all(|s| (s.worst, s.at_worst) < current));
        assert!(
            swaps
                .windows(2)
                .all(|w| (w[0].worst, w[0].at_worst) <= (w[1].worst, w[1].at_worst))
        );
        // 팀에 이미 있는 포켓몬은 들어오지 않고, 후보는 모두 그 타입 조합이다.
        for s in &swaps {
            for c in &s.candidates {
                assert!(!team.iter().any(|t| t.id == c.id));
                let mut shape = c.types();
                shape.sort_by_key(|&t| t as u8);
                assert_eq!(shape, s.shape);
            }
        }
        // 바꾼 뒤의 값은 실제로 다시 계산한 값과 같다.
        let s = &swaps[0];
        let i = team.iter().position(|t| t.id == s.out.id).unwrap();
        let mut after = members.clone();
        after[i] = s.shape.clone();
        assert_eq!(worst_threat(&after), (s.worst, s.at_worst));
    }
}
