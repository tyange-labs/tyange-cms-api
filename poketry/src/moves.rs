use crate::types::Type;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

const MOVES_JSON: &str = include_str!("../moves.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DamageClass {
    Physical,
    Special,
    Status,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Move {
    pub id: u32,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Type,
    pub class: DamageClass,
    pub power: Option<u32>,
    pub accuracy: Option<u32>,
    pub pp: u32,
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Learn {
    #[serde(rename = "move")]
    pub move_id: u32,
    #[serde(default)]
    pub level: Option<u8>,
    #[serde(default)]
    pub machine: bool,
}

#[derive(Deserialize)]
struct MovesFile {
    moves: Vec<Move>,
    learnsets: Vec<Learnset>,
}

#[derive(Deserialize)]
struct Learnset {
    pokemon_id: u32,
    learn: Vec<Learn>,
}

struct Data {
    moves: Vec<Move>,
    index: HashMap<u32, usize>,
    learnsets: HashMap<u32, Vec<Learn>>,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let file: MovesFile =
            serde_json::from_str(MOVES_JSON).expect("moves.json 형식이 잘못됐습니다");
        let index = file
            .moves
            .iter()
            .enumerate()
            .map(|(i, m)| (m.id, i))
            .collect();
        let learnsets = file
            .learnsets
            .into_iter()
            .map(|l| (l.pokemon_id, l.learn))
            .collect();
        Data {
            moves: file.moves,
            index,
            learnsets,
        }
    })
}

pub fn moves() -> &'static [Move] {
    &data().moves
}

pub fn find_move(id: u32) -> Option<&'static Move> {
    let data = data();
    data.index.get(&id).map(|&i| &data.moves[i])
}

pub fn learnset(pokemon_id: u32) -> &'static [Learn] {
    data()
        .learnsets
        .get(&pokemon_id)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub fn learnable(pokemon_id: u32) -> Vec<(&'static Move, &'static Learn)> {
    learnset(pokemon_id)
        .iter()
        .filter_map(|l| find_move(l.move_id).map(|m| (m, l)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pokemon::{find_team, pokedex};

    #[test]
    fn 내장_기술_파일을_읽는다() {
        assert!(moves().len() > 100);
        assert!(moves().windows(2).all(|w| w[0].id < w[1].id));
    }

    #[test]
    fn 배우는_기술은_모두_기술_목록에_있다() {
        for p in pokedex() {
            for l in learnset(p.id) {
                assert!(
                    find_move(l.move_id).is_some(),
                    "{} 의 기술 {} 가 없음",
                    p.name,
                    l.move_id
                );
            }
        }
    }

    #[test]
    fn 습득_목록의_포켓몬은_모두_도감에_있다() {
        for p in pokedex() {
            assert!(
                !learnset(p.id).is_empty(),
                "{} 의 습득 목록이 비었음",
                p.name
            );
        }
    }

    #[test]
    fn 변화기는_위력이_없거나_0이다() {
        for m in moves() {
            if m.class == DamageClass::Status {
                assert!(
                    matches!(m.power, None | Some(0)),
                    "{} {:?}",
                    m.name,
                    m.power
                );
            }
        }
    }

    #[test]
    fn 리자몽은_불꽃펀치를_기술머신으로_배운다() {
        let team = find_team(&["리자몽"]).unwrap();
        let found = learnable(team[0].id)
            .into_iter()
            .find(|(m, _)| m.name == "불꽃펀치")
            .expect("불꽃펀치를 못 찾음");
        assert_eq!(found.0.kind, Type::Fire);
        assert_eq!(found.0.power, Some(75));
        assert!(found.1.machine);
        assert!(found.0.machine.is_some());
    }
}
