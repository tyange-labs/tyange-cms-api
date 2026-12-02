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
}
