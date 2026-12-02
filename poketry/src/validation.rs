//! 점수 계수를 실제 팀 데이터로 평가하는 도구. 평소 테스트에서는 돌지 않는다(`#[ignore]`).
//! 실행: `cargo test -p poketry validation -- --ignored --nocapture`
//! 잣대: 실제 팀 vs 같은 팀원 풀을 무작위로 다시 섞은 팀을 점수가 가르는 정도(AUC, 0.5 = 못 가름).

use crate::analysis::weakness_of;
use crate::pokemon::{find_by_id, pokedex};
use crate::types::Type;

const TEAMS_JSON: &str = include_str!("../validation/teams.json");

struct Team {
    kind: String,
    theme: bool,
    season: String,
    shapes: Vec<Vec<Type>>,
}

fn type_named(name: &str) -> Type {
    *Type::ALL
        .iter()
        .find(|t| t.name() == name)
        .unwrap_or_else(|| panic!("모르는 타입 {name}"))
}

fn load() -> Vec<Team> {
    let v: serde_json::Value = serde_json::from_str(TEAMS_JSON).unwrap();
    v["teams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| Team {
            kind: t["kind"].as_str().unwrap().to_string(),
            theme: t["theme"].as_bool().unwrap_or(false),
            season: t["season"].as_str().unwrap_or("-").to_string(),
            shapes: t["members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| match m["id"].as_u64() {
                    Some(id) => find_by_id(pokedex(), id as u32).unwrap().types(),
                    None => m["types"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|t| type_named(t.as_str().unwrap()))
                        .collect(),
                })
                .collect(),
        })
        .collect()
}

struct Model<'a> {
    name: &'a str,
    /// (약함 점수, 견딤 점수) -> 타입 점수
    points: &'a dyn Fn(i32, i32) -> f64,
    /// (약함, 견딤, 타입 점수) -> 구멍인가
    hole: &'a dyn Fn(i32, i32, f64) -> bool,
}

fn score(model: &Model, shapes: &[Vec<Type>]) -> (f64, f64) {
    let mut total = 0.0;
    let mut holes = 0.0;
    for w in weakness_of(shapes) {
        let p = (model.points)(w.weak_weight, w.resist_weight);
        total += p;
        if (model.hole)(w.weak_weight, w.resist_weight, p) {
            holes += 1.0;
        }
    }
    (total, holes)
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize
    }
}

/// 높을수록 실제 팀일 가능성이 크다고 볼 때 실제 팀이 무작위 팀보다 높게 나올 확률(동점은 반).
fn auc(real: &[f64], random: &[f64]) -> f64 {
    let mut sorted = random.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = sorted.len() as f64;
    let mut sum = 0.0;
    for &r in real {
        let lower = sorted.partition_point(|&x| x < r - 1e-9) as f64;
        let upto = sorted.partition_point(|&x| x <= r + 1e-9) as f64;
        sum += (lower + 0.5 * (upto - lower)) / n;
    }
    sum / real.len() as f64
}

struct Report {
    score_auc: f64,
    hole_auc: f64,
    real_holes: f64,
    random_holes: f64,
}

/// `teams`는 같은 종류·같은 마릿수의 실제 팀. 팀원 풀은 그 팀들의 팀원 전체.
fn evaluate(model: &Model, teams: &[&Team]) -> Report {
    let pool: Vec<&Vec<Type>> = teams.iter().flat_map(|t| t.shapes.iter()).collect();
    let k = teams[0].shapes.len();
    let mut rng = Lcg(20261202);
    let (mut real_s, mut real_h) = (vec![], vec![]);
    for t in teams {
        let (s, h) = score(model, &t.shapes);
        real_s.push(s);
        real_h.push(-h);
    }
    let (mut rand_s, mut rand_h) = (vec![], vec![]);
    for _ in 0..3000 {
        let mut idx: Vec<usize> = Vec::new();
        while idx.len() < k {
            let i = rng.next() % pool.len();
            if !idx.contains(&i) {
                idx.push(i);
            }
        }
        let shapes: Vec<Vec<Type>> = idx.iter().map(|&i| pool[i].clone()).collect();
        let (s, h) = score(model, &shapes);
        rand_s.push(s);
        rand_h.push(-h);
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    Report {
        score_auc: auc(&real_s, &rand_s),
        hole_auc: auc(&real_h, &rand_h),
        real_holes: -mean(&real_h),
        random_holes: -mean(&rand_h),
    }
}

/// (이름, 팀 목록) 평가 묶음. 테마 팀(타입 통일 등)은 뺀다.
fn groups(all: &[Team]) -> Vec<(&'static str, Vec<&Team>)> {
    let pick = |kind: &str, size: usize, early: Option<bool>| -> Vec<&Team> {
        all.iter()
            .filter(|t| t.kind == kind && !t.theme && t.shapes.len() == size)
            .filter(|t| match early {
                None => true,
                Some(e) => {
                    let s = t.season.trim_start_matches('S').parse::<u32>().ok();
                    s.map_or(false, |n| (n <= 4) == e)
                }
            })
            .collect()
    };
    let champions = pick("champions", 6, None);
    let parity = |odd: bool| -> Vec<&Team> {
        champions
            .iter()
            .enumerate()
            .filter(|(i, _)| (i % 2 == 1) == odd)
            .map(|(_, t)| *t)
            .collect()
    };
    vec![
        ("Z-A 랭크 3마리(전체)", pick("za_ranked", 3, None)),
        ("  초기 S1~4", pick("za_ranked", 3, Some(true))),
        ("  후기 S5~", pick("za_ranked", 3, Some(false))),
        ("챔피언스 6마리", champions.clone()),
        ("  챔피언스 짝수", parity(false)),
        ("  챔피언스 홀수", parity(true)),
    ]
}

fn report(models: &[Model]) {
    let all = load();
    let groups = groups(&all);
    print!("{:<34}", "모델");
    for (name, teams) in &groups {
        print!(" | {:<22}", format!("{name}({})", teams.len()));
    }
    println!();
    for m in models {
        print!("{:<34}", m.name);
        for (_, teams) in &groups {
            let r = evaluate(m, teams);
            print!(
                " | 점수{:.2} 구멍{:.2} ({:.1}/{:.1})",
                r.score_auc, r.hole_auc, r.real_holes, r.random_holes
            );
        }
        println!();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 검증_세트를_읽는다() {
        let all = load();
        assert!(all.len() > 100);
        assert!(all.iter().all(|t| t.shapes.iter().all(|s| !s.is_empty())));
    }

    #[test]
    #[ignore = "수동 평가 도구"]
    fn 기준_모델_평가() {
        let v1 = |w: i32, r: i32| (r - w) as f64;
        let v2 = |w: i32, r: i32| (2 * r.min(2) + (r - 2).clamp(0, 2) - w * (w + 1)) as f64;
        let v3 = |w: i32, r: i32| {
            let resist = 3 * r.clamp(0, 1) + (r - 1).clamp(0, 1);
            let weak = match w {
                w if w <= 0 => 0,
                1 => 1,
                2 => 3,
                w => 24 * (w - 2),
            };
            (resist - weak) as f64
        };
        let v4 = |w: i32, r: i32| crate::analysis::type_points(w, r) as f64;
        let hole_neg = |_: i32, _: i32, p: f64| p < 0.0;
        let hole_v1 = |w: i32, r: i32, _: f64| w > r;
        let hole_v4 = |_: i32, _: i32, p: f64| p <= crate::analysis::HOLE_POINTS as f64;
        report(&[
            Model {
                name: "v1 견딤-약함",
                points: &v1,
                hole: &hole_v1,
            },
            Model {
                name: "v2",
                points: &v2,
                hole: &hole_neg,
            },
            Model {
                name: "v3",
                points: &v3,
                hole: &hole_neg,
            },
            Model {
                name: "v4(현재)",
                points: &v4,
                hole: &hole_v4,
            },
        ]);
    }
}
