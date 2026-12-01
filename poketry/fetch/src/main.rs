//! PokeAPI 에서 레전드 Z-A 도감(본편 + DLC)을 받아 poketry 의 데이터 파일 세 개를 만듭니다.
//! (예전 `scripts/fetch_pokedex.py` 를 Rust 로 옮긴 것 — 저장소에 Python 을 두지 않으려고)
//!
//! 실행 (cms-api 루트에서): `cargo run -p poketry-fetch [캐시_폴더]`
//!
//! - `poketry/pokemon.json`: 종마다 기본 폼 1줄 + 메가진화 폼(이름에 "-mega")을 따로 넣습니다.
//!   도감: lumiose-city(본편), hyperspace(DLC 메가 디멘션). 겹치는 종은 한 번만.
//!   `id` 는 PokeAPI 의 폼(pokemon) 번호(리자몽 6, 메가리자몽X 10034), `species_id` 는 전국도감 번호.
//!   메가 폼은 원래 종과 `species_id` 가 같습니다 — "이 메가는 어느 종의 폼인가"는 이걸로 압니다.
//! - `poketry/evolutions.json`: 진화 계통(나무 모양). 노드는 `species_id` 로 도감과 이어지고,
//!   `name` 은 표시용입니다. 도감의 종은 모두 정확히 한 계통에 들어갑니다.
//!   도감에 없는 진화 전·후 단계도 `in_dex: false` 로 넣습니다(화면에 계통을 통째로 보여주려고).
//!   메가진화는 진화 단계가 아니라 그 종의 폼이라 나무에 넣지 않습니다(도감에서 같은 `species_id` 로 찾기).
//! - `poketry/moves.json`: 레전드 Z-A(`legends-za`)에서 배우는 기술. `moves` 는 기술 정보(타입·분류·위력·명중·PP·기술머신 번호),
//!   `learnsets` 는 포켓몬(`pokemon_id`)마다 배우는 기술(`move`)과 방법(`level` 레벨업, `machine` 기술머신).
//!   PokeAPI 에서 습득 방법이 레벨업·기술머신이 아닌 기술은 넣지 않고 개수만 알립니다.
//! - 응답은 캐시 폴더(기본 `poketry/.pokeapi-cache`, git 제외)에 저장하고 다시 실행하면 재사용합니다.
//!
//! poketry 라이브러리와 달리 네트워크 의존성(reqwest·tokio)이 필요해서 별도 크레이트로 뒀습니다.
//! 서버 빌드(`cargo build` 루트)에는 들어가지 않습니다.

use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Duration;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const API: &str = "https://pokeapi.co/api/v2/";
const DEXES: [&str; 2] = ["lumiose-city", "hyperspace"];
const MOVE_VERSION_GROUP: &str = "legends-za";

/// PokeAPI 에 한국어 이름이 없어 직접 지정하는 폼들.
/// 모습·색만 다르고 타입이 같은 폼은 같은 이름을 주면 한 줄로 합쳐집니다.
const NAME_OVERRIDES: [(&str, &str); 7] = [
    ("meowstic-male-mega", "메가냐오닉스"),
    ("meowstic-female-mega", "메가냐오닉스"),
    ("tatsugiri-curly-mega", "메가싸리용"),
    ("tatsugiri-droopy-mega", "메가싸리용"),
    ("tatsugiri-stretchy-mega", "메가싸리용"),
    ("magearna-mega", "메가마기아나"),
    ("magearna-original-mega", "메가마기아나"),
];

fn type_ko(en: &str) -> Result<&'static str> {
    Ok(match en {
        "normal" => "노말",
        "fire" => "불꽃",
        "water" => "물",
        "electric" => "전기",
        "grass" => "풀",
        "ice" => "얼음",
        "fighting" => "격투",
        "poison" => "독",
        "ground" => "땅",
        "flying" => "비행",
        "psychic" => "에스퍼",
        "bug" => "벌레",
        "rock" => "바위",
        "ghost" => "고스트",
        "dragon" => "드래곤",
        "dark" => "악",
        "steel" => "강철",
        "fairy" => "페어리",
        _ => return Err(format!("모르는 타입: {en}").into()),
    })
}

/// API 응답을 캐시에서 읽거나, 없으면 받아서 저장합니다.
struct Api {
    client: reqwest::Client,
    cache_dir: PathBuf,
}

impl Api {
    async fn get(&self, path: &str) -> Result<Value> {
        let file = self
            .cache_dir
            .join(format!("{}.json", path.trim_matches('/').replace('/', "__")));
        if let Ok(text) = std::fs::read_to_string(&file) {
            return Ok(serde_json::from_str(&text)?);
        }
        let url = format!("{API}{}", path.trim_start_matches('/'));
        let mut attempt = 0;
        let data: Value = loop {
            // 공개 API 가 가끔 연결을 끊어서 재시도합니다
            let res = async {
                self.client
                    .get(&url)
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<Value>()
                    .await
            }
            .await;
            match res {
                Ok(v) => break v,
                Err(e) if attempt == 4 => return Err(format!("{url}: {e:?}").into()),
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                    attempt += 1;
                }
            }
        };
        std::fs::write(&file, serde_json::to_string(&data)?)?;
        tokio::time::sleep(Duration::from_millis(100)).await; // 공개 API 이니 천천히
        Ok(data)
    }

    /// PokeAPI 가 돌려준 전체 URL(`https://pokeapi.co/api/v2/…`)로 받습니다.
    async fn get_url(&self, url: &str) -> Result<Value> {
        let path = url
            .strip_prefix(API)
            .ok_or_else(|| format!("PokeAPI 주소가 아닙니다: {url}"))?;
        self.get(path).await
    }
}

fn str_at<'a>(v: &'a Value, pointer: &str) -> Result<&'a str> {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("응답에 {pointer} 가 없습니다").into())
}

fn arr_at<'a>(v: &'a Value, pointer: &str) -> Result<&'a Vec<Value>> {
    v.pointer(pointer)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("응답에 {pointer} 가 없습니다").into())
}

fn ko(names: &Value) -> Option<String> {
    names.as_array()?.iter().find_map(|n| {
        (n.pointer("/language/name")?.as_str()? == "ko")
            .then(|| n.get("name")?.as_str().map(str::to_string))
            .flatten()
    })
}

fn id_at(v: &Value, pointer: &str) -> Result<u64> {
    v.pointer(pointer)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("응답에 {pointer} 가 없습니다").into())
}

/// `https://pokeapi.co/api/v2/pokemon-species/25/` → 25
fn id_from_url(url: &str) -> Result<u64> {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("주소에서 번호를 못 찾았습니다: {url}").into())
}

/// 한 포켓몬이 한 기술을 배우는 방법. 레벨업이면 `level`, 기술머신이면 `machine`(둘 다 가능).
#[derive(Debug, Clone, Default)]
struct Learn {
    level: Option<u64>,
    machine: bool,
}

#[derive(Debug, Clone)]
struct Entry {
    id: u64,
    species_id: u64,
    name: String,
    type1: &'static str,
    type2: Option<&'static str>,
    capture_rate: u64,
    learn: BTreeMap<String, Learn>, // 기술 영문명 → 배우는 방법
}

impl Entry {
    fn new(name: String, species_id: u64, pokemon: &Value, capture_rate: u64) -> Result<Self> {
        let mut types: Vec<(u64, &str)> = arr_at(pokemon, "/types")?
            .iter()
            .map(|t| Ok((t["slot"].as_u64().unwrap_or(0), str_at(t, "/type/name")?)))
            .collect::<Result<_>>()?;
        types.sort();
        Ok(Entry {
            id: id_at(pokemon, "/id")?,
            species_id,
            name,
            type1: type_ko(types[0].1)?,
            type2: types.get(1).map(|t| type_ko(t.1)).transpose()?,
            // 포획률은 종(species) 정보라서 메가 폼도 원래 종과 같은 값을 씁니다.
            capture_rate,
            learn: learnset(pokemon)?,
        })
    }

    /// 같은 줄로 합쳐도 되는지: id 만 다르고 나머지가 모두 같으면(모습만 다른 폼) 합칩니다.
    fn same_except_id(&self, other: &Entry) -> bool {
        (self.species_id, &self.name, self.type1, self.type2, self.capture_rate)
            == (other.species_id, &other.name, other.type1, other.type2, other.capture_rate)
    }

    /// `{"id": 152, "species_id": 152, "name": "치코리타", "type1": "풀", "capture_rate": 45}` 모양 한 줄.
    fn to_line(&self) -> String {
        let q = |s: &str| serde_json::to_string(s).unwrap();
        let mut line = format!(
            "{{\"id\": {}, \"species_id\": {}, \"name\": {}, \"type1\": {}",
            self.id,
            self.species_id,
            q(&self.name),
            q(self.type1)
        );
        if let Some(t2) = self.type2 {
            line += &format!(", \"type2\": {}", q(t2));
        }
        line + &format!(", \"capture_rate\": {}}}", self.capture_rate)
    }
}

/// 진화 계통의 한 단계. 필드 순서대로 JSON 에 나옵니다.
#[derive(Serialize)]
struct Node {
    species_id: u64,
    name: String,
    in_dex: bool,
    evolves_to: Vec<Node>,
}

/// 진화 계통 나무를 옮깁니다. `names` 는 종 영문명 → 한국어 이름(표시용).
fn chain_node(
    link: &Value,
    names: &HashMap<String, String>,
    in_dex: &HashSet<String>,
    seen: &mut HashSet<String>,
) -> Result<Node> {
    let species = str_at(link, "/species/name")?;
    seen.insert(species.to_string());
    let evolves_to = arr_at(link, "/evolves_to")?
        .iter()
        .map(|next| chain_node(next, names, in_dex, seen))
        .collect::<Result<Vec<_>>>()?;
    Ok(Node {
        species_id: id_from_url(str_at(link, "/species/url")?)?,
        name: names[species].clone(),
        in_dex: in_dex.contains(species),
        evolves_to,
    })
}

/// 계통 나무에 나오는 종 이름(영문)을 전부 모읍니다.
fn chain_species(link: &Value, out: &mut Vec<String>) -> Result<()> {
    out.push(str_at(link, "/species/name")?.to_string());
    for next in arr_at(link, "/evolves_to")? {
        chain_species(next, out)?;
    }
    Ok(())
}

/// 포켓몬 응답에서 `MOVE_VERSION_GROUP` 에서 배우는 기술을 모읍니다.
fn learnset(pokemon: &Value) -> Result<BTreeMap<String, Learn>> {
    let mut learn: BTreeMap<String, Learn> = BTreeMap::new();
    for m in arr_at(pokemon, "/moves")? {
        let name = str_at(m, "/move/name")?;
        for d in arr_at(m, "/version_group_details")? {
            if str_at(d, "/version_group/name")? != MOVE_VERSION_GROUP {
                continue;
            }
            let entry = learn.entry(name.to_string()).or_default();
            match str_at(d, "/move_learn_method/name")? {
                "level-up" => entry.level = Some(d["level_learned_at"].as_u64().unwrap_or(0)),
                "machine" => entry.machine = true,
                _ => {}
            }
        }
    }
    // 레벨업도 기술머신도 아닌 방법만 있던 기술은 뺍니다.
    learn.retain(|_, l| l.level.is_some() || l.machine);
    Ok(learn)
}

#[derive(Serialize)]
struct MoveOut {
    id: u64,
    name: String,
    #[serde(rename = "type")]
    kind: &'static str,
    class: String,
    power: Option<u64>,
    accuracy: Option<u64>,
    pp: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    machine: Option<String>,
}

#[derive(Serialize)]
struct LearnOut {
    #[serde(rename = "move")]
    move_id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    level: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    machine: bool,
}

#[derive(Serialize)]
struct LearnsetOut {
    pokemon_id: u64,
    learn: Vec<LearnOut>,
}

/// 기술 하나의 정보. 기술머신이면 이 버전 그룹의 기술머신 번호(`TM29`)도 받습니다.
async fn fetch_move(api: &Api, name: &str, missing: &mut Vec<String>) -> Result<MoveOut> {
    let mv = api.get(&format!("move/{name}/")).await?;
    let machine = match mv["machines"].as_array().and_then(|list| {
        list.iter()
            .find(|x| x.pointer("/version_group/name").and_then(Value::as_str) == Some(MOVE_VERSION_GROUP))
    }) {
        Some(x) => {
            let url = str_at(x, "/machine/url")?;
            let machine = api.get_url(url).await?;
            Some(str_at(&machine, "/item/name")?.to_uppercase())
        }
        None => None,
    };
    Ok(MoveOut {
        id: id_at(&mv, "/id")?,
        name: ko(&mv["names"]).unwrap_or_else(|| {
            missing.push(name.to_string());
            name.to_string()
        }),
        kind: type_ko(str_at(&mv, "/type/name")?)?,
        class: str_at(&mv, "/damage_class/name")?.to_string(),
        power: mv["power"].as_u64(),
        accuracy: mv["accuracy"].as_u64(),
        pp: mv["pp"].as_u64().unwrap_or(0),
        machine,
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    let poketry_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let cache_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| poketry_dir.join(".pokeapi-cache"));
    std::fs::create_dir_all(&cache_dir)?;
    let api = Api {
        client: reqwest::Client::builder()
            .user_agent("poketry-fetch")
            .timeout(Duration::from_secs(30))
            .build()?,
        cache_dir,
    };
    let overrides: HashMap<&str, &str> = NAME_OVERRIDES.into_iter().collect();

    // ── 1. 도감의 종 목록 ──
    let mut species_names: Vec<String> = Vec::new();
    for dex in DEXES {
        for e in arr_at(&api.get(&format!("pokedex/{dex}/")).await?, "/pokemon_entries")? {
            let s = str_at(e, "/pokemon_species/name")?.to_string();
            if !species_names.contains(&s) {
                species_names.push(s);
            }
        }
    }
    let in_dex: HashSet<String> = species_names.iter().cloned().collect();

    // ── 2. 종마다 기본 폼 + 메가 폼 ──
    let mut result: Vec<Entry> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut ko_names: HashMap<String, String> = HashMap::new(); // 종 영문명 → 한국어 이름
    let mut chain_urls: Vec<String> = Vec::new(); // 처음 나온 순서대로

    for (i, s) in species_names.iter().enumerate() {
        eprint!("\r{}/{} {s:<20}", i + 1, species_names.len());
        let species = api.get(&format!("pokemon-species/{s}/")).await?;
        let base_name = ko(&species["names"]).unwrap_or_else(|| {
            missing.push(s.clone());
            s.clone()
        });
        ko_names.insert(s.clone(), base_name.clone());
        let species_id = id_at(&species, "/id")?;
        let capture_rate = species["capture_rate"]
            .as_u64()
            .ok_or("capture_rate 가 없습니다")?;
        if let Some(url) = species.pointer("/evolution_chain/url").and_then(Value::as_str) {
            if !chain_urls.iter().any(|u| u == url) {
                chain_urls.push(url.to_string());
            }
        }

        for v in arr_at(&species, "/varieties")? {
            let vname = str_at(v, "/pokemon/name")?;
            if v["is_default"].as_bool() == Some(true) {
                let pokemon = api.get(&format!("pokemon/{vname}/")).await?;
                result.push(Entry::new(base_name.clone(), species_id, &pokemon, capture_rate)?);
            } else if vname.contains("-mega") {
                let pokemon = api.get(&format!("pokemon/{vname}/")).await?;
                let form_name = str_at(&pokemon, "/forms/0/name")?;
                let form = api.get(&format!("pokemon-form/{form_name}/")).await?;
                let mega_name = overrides
                    .get(vname)
                    .map(|n| n.to_string())
                    .or_else(|| ko(&form["form_names"]))
                    .or_else(|| ko(&form["names"]))
                    .unwrap_or_else(|| {
                        missing.push(vname.to_string());
                        let suffix = vname.rsplit("-mega").next().unwrap_or("");
                        format!("메가{base_name}{}", suffix.replace('-', "").to_uppercase())
                    });
                result.push(Entry::new(mega_name, species_id, &pokemon, capture_rate)?);
            }
        }
    }
    eprintln!();

    // 이름과 타입이 모두 같은 줄(모습만 다른 폼)은 먼저 나온 id 하나만 남깁니다. 이름만 같고 타입이 다르면 멈춥니다.
    let mut seen: HashMap<String, Entry> = HashMap::new();
    let mut unique: Vec<Entry> = Vec::new();
    for e in result {
        match seen.get(&e.name) {
            Some(prev) if !prev.same_except_id(&e) => {
                return Err(format!(
                    "이름은 같은데 타입이 다릅니다. NAME_OVERRIDES 를 고치세요: {}",
                    e.name
                )
                .into());
            }
            Some(_) => continue,
            None => {
                seen.insert(e.name.clone(), e.clone());
                unique.push(e);
            }
        }
    }

    // ── 3. 진화 계통 ──
    let mut chains: Vec<Node> = Vec::new();
    let mut covered: HashSet<String> = HashSet::new();
    for (i, url) in chain_urls.iter().enumerate() {
        eprint!("\r진화 계통 {}/{}", i + 1, chain_urls.len());
        let chain = api.get_url(url).await?;
        // 도감에 없는 단계의 한국어 이름은 그 종 정보를 따로 받아 채웁니다.
        let mut members = Vec::new();
        chain_species(&chain["chain"], &mut members)?;
        for m in members {
            if !ko_names.contains_key(&m) {
                let species = api.get(&format!("pokemon-species/{m}/")).await?;
                let name = ko(&species["names"]).unwrap_or_else(|| {
                    missing.push(m.clone());
                    m.clone()
                });
                ko_names.insert(m, name);
            }
        }
        chains.push(chain_node(&chain["chain"], &ko_names, &in_dex, &mut covered)?);
    }
    eprintln!();
    let uncovered: Vec<&String> = species_names.iter().filter(|s| !covered.contains(*s)).collect();
    if !uncovered.is_empty() {
        return Err(format!("진화 계통에 없는 도감 종이 있습니다: {uncovered:?}").into());
    }

    // ── 3b. 기술 ──
    let move_names: BTreeSet<&String> = unique.iter().flat_map(|e| e.learn.keys()).collect();
    let mut moves: Vec<(String, MoveOut)> = Vec::new(); // (영문명, 정보)
    for (i, name) in move_names.iter().enumerate() {
        eprint!("\r기술 {}/{} {name:<24}", i + 1, move_names.len());
        moves.push(((*name).clone(), fetch_move(&api, name, &mut missing).await?));
    }
    eprintln!();
    moves.sort_by_key(|(_, m)| m.id);
    let move_id: HashMap<&str, u64> = moves.iter().map(|(n, m)| (n.as_str(), m.id)).collect();
    let learnsets: Vec<LearnsetOut> = unique
        .iter()
        .filter(|e| !e.learn.is_empty())
        .map(|e| {
            let mut learn: Vec<LearnOut> = e
                .learn
                .iter()
                .map(|(name, l)| LearnOut {
                    move_id: move_id[name.as_str()],
                    level: l.level,
                    machine: l.machine,
                })
                .collect();
            learn.sort_by_key(|l| l.move_id);
            LearnsetOut { pokemon_id: e.id, learn }
        })
        .collect();

    // ── 4. 저장 ──
    let pokedex_out = poketry_dir.join("pokemon.json");
    let lines: Vec<String> = unique.iter().map(|e| format!("  {}", e.to_line())).collect();
    std::fs::write(&pokedex_out, format!("[\n{}\n]\n", lines.join(",\n")))?;

    let evo_out = poketry_dir.join("evolutions.json");
    std::fs::write(&evo_out, serde_json::to_string_pretty(&chains)? + "\n")?;

    let one_line = |items: Vec<String>| items.iter().map(|l| format!("    {l}")).collect::<Vec<_>>().join(",\n");
    let moves_out = poketry_dir.join("moves.json");
    let move_lines: Vec<String> = moves.iter().map(|(_, m)| serde_json::to_string(m).unwrap()).collect();
    let learn_lines: Vec<String> = learnsets.iter().map(|l| serde_json::to_string(l).unwrap()).collect();
    std::fs::write(
        &moves_out,
        format!(
            "{{\n  \"moves\": [\n{}\n  ],\n  \"learnsets\": [\n{}\n  ]\n}}\n",
            one_line(move_lines),
            one_line(learn_lines)
        ),
    )?;

    println!(
        "{}종, {}줄 → {}",
        species_names.len(),
        unique.len(),
        pokedex_out.canonicalize()?.display()
    );
    println!("진화 계통 {}개 → {}", chains.len(), evo_out.canonicalize()?.display());
    println!(
        "기술 {}개, 습득 목록 {}마리 → {}",
        moves.len(),
        learnsets.len(),
        moves_out.canonicalize()?.display()
    );
    if !missing.is_empty() {
        println!(
            "한국어 이름이 없어 대체한 항목 {}개: {}",
            missing.len(),
            missing.join(", ")
        );
    }
    Ok(())
}
