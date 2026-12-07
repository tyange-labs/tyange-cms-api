//! Dawn of War IV 가이드(dow4-guide)용 표와 시드 데이터.
//!
//! - 표는 모두 `dow4_` 접두사. `db::init_db`가 `init_tables`를 부른다.
//! - 시드는 출시(2026-12-03) 시점에 개발사 진영 소개(Steam 뉴스)로 확인된 **이름·종류·역할만** 넣는다.
//!   비용·체력 같은 수치는 아직 어디에도 공개되지 않았으므로 넣지 않는다 — 수치는 패치 버전·출처와 함께
//!   `dow4_unit_stats`에 키-값으로 쌓는다(어떤 스탯 항목이 있는지도 아직 모르기 때문에 열로 고정하지 않았다).
//! - 시드는 `INSERT OR IGNORE`라 서버를 다시 띄워도 이미 있는 행(나중에 고친 행 포함)을 덮어쓰지 않는다.

use poem::{error::InternalServerError, Result};
use sqlx::{query, SqlitePool};

pub const SOURCE_SPACE_MARINES: &str =
    "https://store.steampowered.com/news/app/2272360/view/677385962174547842";
pub const SOURCE_NECRONS: &str =
    "https://store.steampowered.com/news/app/2272360/view/704401217928823196";
pub const SOURCE_ORKS: &str =
    "https://store.steampowered.com/news/app/2272360/view/493837645658457660";
pub const SOURCE_ADMECH: &str =
    "https://store.steampowered.com/news/app/2272360/view/521995920023224715";

/// 유닛 종류. API의 `unit_type` 필터가 받는 값이기도 하다.
pub const UNIT_TYPES: &[&str] = &[
    "infantry",
    "walker",
    "vehicle",
    "beast",
    "construct",
    "aircraft",
    "deployment",
];

pub async fn init_tables(pool: &SqlitePool) -> Result<()> {
    for ddl in [
        r#"
        CREATE TABLE IF NOT EXISTS dow4_factions (
            faction_id TEXT PRIMARY KEY,
            name_en TEXT NOT NULL,
            name_ko TEXT NOT NULL,
            tagline TEXT NOT NULL,
            summary TEXT NOT NULL,
            playstyle TEXT NOT NULL,
            subfactions TEXT,
            sort_order INTEGER NOT NULL DEFAULT 0,
            source_url TEXT NOT NULL,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        )
        "#,
        r#"
        CREATE TABLE IF NOT EXISTS dow4_units (
            unit_id TEXT PRIMARY KEY,
            faction_id TEXT NOT NULL REFERENCES dow4_factions(faction_id),
            name_en TEXT NOT NULL,
            name_ko TEXT,
            unit_type TEXT NOT NULL,
            role TEXT NOT NULL,
            description TEXT,
            sort_order INTEGER NOT NULL DEFAULT 0,
            source_url TEXT NOT NULL,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        )
        "#,
        "CREATE INDEX IF NOT EXISTS idx_dow4_units_faction ON dow4_units(faction_id)",
        // 수치는 패치마다 바뀌므로 (유닛, 패치, 항목) 단위로 쌓는다. 출처 없는 수치는 받지 않는다.
        r#"
        CREATE TABLE IF NOT EXISTS dow4_unit_stats (
            unit_id TEXT NOT NULL REFERENCES dow4_units(unit_id) ON DELETE CASCADE,
            patch_version TEXT NOT NULL,
            stat_key TEXT NOT NULL,
            stat_value REAL NOT NULL,
            source_url TEXT NOT NULL,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (unit_id, patch_version, stat_key)
        )
        "#,
        r#"
        CREATE TABLE IF NOT EXISTS dow4_buildings (
            building_id TEXT PRIMARY KEY,
            faction_id TEXT NOT NULL REFERENCES dow4_factions(faction_id),
            name_en TEXT NOT NULL,
            name_ko TEXT,
            description TEXT NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            source_url TEXT NOT NULL,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        )
        "#,
        "CREATE INDEX IF NOT EXISTS idx_dow4_buildings_faction ON dow4_buildings(faction_id)",
        // 빌드 오더. 공개 API는 status = 'published'만 보여 준다(쓰기 API는 다음 단계).
        r#"
        CREATE TABLE IF NOT EXISTS dow4_build_orders (
            build_id INTEGER PRIMARY KEY AUTOINCREMENT,
            faction_id TEXT NOT NULL REFERENCES dow4_factions(faction_id),
            vs_faction_id TEXT REFERENCES dow4_factions(faction_id),
            title TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            patch_version TEXT,
            status TEXT NOT NULL DEFAULT 'draft',
            author_id TEXT NOT NULL,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        )
        "#,
        "CREATE INDEX IF NOT EXISTS idx_dow4_build_orders_faction ON dow4_build_orders(faction_id, status)",
        r#"
        CREATE TABLE IF NOT EXISTS dow4_build_steps (
            build_id INTEGER NOT NULL REFERENCES dow4_build_orders(build_id) ON DELETE CASCADE,
            step_no INTEGER NOT NULL,
            at_time TEXT,
            action TEXT NOT NULL,
            note TEXT,
            PRIMARY KEY (build_id, step_no)
        )
        "#,
    ] {
        query(ddl).execute(pool).await.map_err(InternalServerError)?;
    }
    seed(pool).await
}

struct FactionSeed {
    id: &'static str,
    name_en: &'static str,
    name_ko: &'static str,
    tagline: &'static str,
    summary: &'static str,
    playstyle: &'static str,
    subfactions: Option<&'static str>,
    source: &'static str,
}

const FACTIONS: &[FactionSeed] = &[
    FactionSeed {
        id: "space-marines",
        name_en: "Space Marines",
        name_ko: "스페이스 마린",
        tagline: "황제의 천사들",
        summary: "강화 인간으로 이루어진 소수 정예 군단. 썬더호크 중계소로 병력을 전선 사이에 빠르게 옮기고, 드롭 포드로 원하는 지점에 바로 내려꽂는다.",
        playstyle: "유닛 하나하나가 비싸고 튼튼하다. 수가 적은 만큼 잃지 않고 굴리는 운영이 중요하다.",
        subfactions: Some("Blood Ravens, Dark Angels"),
        source: SOURCE_SPACE_MARINES,
    },
    FactionSeed {
        id: "orks",
        name_en: "Orks",
        name_ko: "오크",
        tagline: "WAAAGH!",
        summary: "싸움 자체를 위해 싸우는 녹색 물결. 유닛과 건물이 게임에서 가장 싼 축에 들어 물량으로 밀어붙인다. 와아아그! 배너로 세력을 넓힌다.",
        playstyle: "싸고 많다. 손해를 봐도 금방 다시 뽑을 수 있어 실수에 너그럽고, 계속 압박하는 쪽이 유리하다.",
        subfactions: None,
        source: SOURCE_ORKS,
    },
    FactionSeed {
        id: "necrons",
        name_en: "Necrons",
        name_ko: "네크론",
        tagline: "잠에서 깨어난 불멸의 군단",
        summary: "6천만 년의 잠에서 깨어난 살아 있는 금속 군대. 건물이 퍼뜨리는 파워 매트릭스 위에서 강해지고, 부활 회랑이 쓰러진 유닛을 되살린다.",
        playstyle: "느리지만 질기다. 파워 매트릭스를 넓혀 싸울 자리를 먼저 깔고, 그 위로 적을 끌어들이는 운영.",
        subfactions: None,
        source: SOURCE_NECRONS,
    },
    FactionSeed {
        id: "adeptus-mechanicus",
        name_en: "Adeptus Mechanicus",
        name_ko: "아뎁투스 메카니쿠스",
        tagline: "기계신의 사제들",
        summary: "기계신을 섬기는 기술 사제단. 누스피어 네트워크로 건물을 본진에 잇고, 네트워크 안의 유닛을 강화한다. 보이드 실드로 전선을 막는다.",
        playstyle: "네트워크가 곧 힘이다. 코기테이터 중계소를 지키며 영역을 넓히고, 끊기지 않게 관리해야 한다.",
        subfactions: None,
        source: SOURCE_ADMECH,
    },
];

/// (진영, 영문 이름, 종류, 역할)
const UNITS: &[(&str, &str, &str, &str)] = &[
    ("space-marines", "Intercessors", "infantry", "원거리 보병"),
    ("space-marines", "Assault Intercessors", "infantry", "근접 보병"),
    ("space-marines", "Assault Intercessors with Jump Packs", "infantry", "고기동 근접(점프팩) 보병"),
    ("space-marines", "Infiltrators", "infantry", "경보병 · 통신 교란"),
    ("space-marines", "Eliminators", "infantry", "저격 보병"),
    ("space-marines", "Eradicators", "infantry", "대기갑 보병"),
    ("space-marines", "Bladeguard Veterans", "infantry", "정예 근접 보병"),
    ("space-marines", "Terminators", "infantry", "정예 보병"),
    ("space-marines", "Outriders", "infantry", "바이크 돌격"),
    ("space-marines", "Phobos Captain", "infantry", "정예 지휘관"),
    ("space-marines", "Invictor Tactical Warsuit", "walker", "정찰 워커"),
    ("space-marines", "Redemptor Dreadnought", "walker", "중(重) 전투 워커"),
    ("space-marines", "Gladiator", "vehicle", "그라브 전차(대보병·대전차 변형)"),
    ("space-marines", "Repulsor Executioner", "vehicle", "중전차"),
    ("space-marines", "Drop Pod", "deployment", "궤도 강하 투입"),
    ("orks", "Gretchin", "infantry", "유틸리티 보병"),
    ("orks", "Boyz with Choppas", "infantry", "기본 근접 보병"),
    ("orks", "Boyz with Shootas", "infantry", "원거리 보병"),
    ("orks", "Beast Snagga Boyz", "infantry", "중보병"),
    ("orks", "Flash Gitz", "infantry", "대기갑 원거리 보병"),
    ("orks", "Meganobz", "infantry", "정예 보병"),
    ("orks", "Mek", "infantry", "유틸리티 · 수리"),
    ("orks", "Beastboss", "infantry", "근접 돌격 대장"),
    ("orks", "Bomb Squigs", "beast", "자폭 짐승"),
    ("orks", "Squighog Riders", "beast", "기병"),
    ("orks", "Beastboss on Squigosaur", "beast", "탑승형 근접 괴수"),
    ("orks", "Deffkopta", "aircraft", "공중 기병"),
    ("orks", "Deff Dread", "walker", "전투 워커"),
    ("orks", "Battlewagon", "vehicle", "장갑 화력 플랫폼 · 수송"),
    ("orks", "Gorkanaut", "walker", "초중량 워커"),
    ("necrons", "Necron Warriors", "infantry", "핵심 원거리 보병"),
    ("necrons", "Immortals", "infantry", "중화기 원거리 보병"),
    ("necrons", "Deathmarks", "infantry", "저격 보병"),
    ("necrons", "Lychguard", "infantry", "정예 근접 보병"),
    ("necrons", "Skorpekh Destroyers", "infantry", "근접 보병"),
    ("necrons", "Lokhust Destroyers", "infantry", "중(重) 대기갑"),
    ("necrons", "Chronomancer", "infantry", "시간 조작 지휘관"),
    ("necrons", "Skorpekh Destroyer Lord", "infantry", "근접 지휘관"),
    ("necrons", "Canoptek Scarabs", "construct", "물량 스웜"),
    ("necrons", "Canoptek Spyders", "construct", "지원 구조체"),
    ("necrons", "Canoptek Wraiths", "construct", "근접 구조체"),
    ("necrons", "Canoptek Doomstalker", "walker", "대기갑 구조체"),
    ("necrons", "Triarch Stalker", "walker", "전투 워커"),
    ("necrons", "Monolith", "vehicle", "초중량 구조체"),
    ("necrons", "C'tan Shard of the Void Dragon", "construct", "비행 괴수"),
    ("adeptus-mechanicus", "Skitarii Rangers", "infantry", "원거리 보병"),
    ("adeptus-mechanicus", "Skitarii Vanguard", "infantry", "근거리 보병"),
    ("adeptus-mechanicus", "Skitarii Marshal", "infantry", "부대 강화"),
    ("adeptus-mechanicus", "Tech-Priest", "infantry", "지휘 · 지원"),
    ("adeptus-mechanicus", "Cybernetica Datasmith", "infantry", "로봇 지원"),
    ("adeptus-mechanicus", "Corpuscarii Electro-Priests", "infantry", "전격 보병"),
    ("adeptus-mechanicus", "Sicarian Ruststalkers", "infantry", "근접 암살 보병"),
    ("adeptus-mechanicus", "Kataphron Breachers", "infantry", "대기갑 보병"),
    ("adeptus-mechanicus", "Kataphron Destroyers", "infantry", "중화기 원거리 보병"),
    ("adeptus-mechanicus", "Ironstrider Ballistarius", "walker", "경량 워커"),
    ("adeptus-mechanicus", "Kastelan Robots", "walker", "정예 구조체"),
    ("adeptus-mechanicus", "Onager Dunecrawler", "walker", "중(重) 워커"),
    ("adeptus-mechanicus", "Skorpius Disintegrator", "vehicle", "중차량"),
    ("adeptus-mechanicus", "Knight Castellan", "walker", "초중량 워커"),
];

/// (진영, 영문 이름, 한글 이름, 설명)
const BUILDINGS: &[(&str, &str, &str, &str)] = &[
    ("space-marines", "Thunderhawk Relay", "썬더호크 중계소", "병력을 위치 사이로 빠르게 옮긴다."),
    ("orks", "Waaagh! Banner", "와아아그! 배너", "세력 확장과 와아아그! 경제를 받쳐 주는 오크 구조물."),
    ("necrons", "Tomb Citadel", "무덤 성채", "생산 중심지이자 업그레이드할 수 있는 전략 거점."),
    ("necrons", "Power Matrix", "파워 매트릭스", "건물이 퍼뜨리는 장(場). 도미니언을 만들고 그 위의 네크론 유닛을 강화한다."),
    ("necrons", "Resurrection Gallery", "부활 회랑", "고른 유닛 종류 하나를 쓰러질 때 무료로 되살린다."),
    ("necrons", "Tomb Pylon", "무덤 파일론", "어디든 지을 수 있다. 파워 매트릭스를 펼치고 순간이동 목적지가 된다."),
    ("adeptus-mechanicus", "Noosphere Network", "누스피어 네트워크", "구조물을 본진에 잇는다. 연구를 열고 범위 안 유닛을 강화한다."),
    ("adeptus-mechanicus", "Cogitator Relay", "코기테이터 중계소", "누스피어 네트워크의 핵심 노드. 부서지면 네트워크가 약해진다."),
    ("adeptus-mechanicus", "Void Shield", "보이드 실드", "적이 관통 사격할 수 없는 큰 방어막."),
    ("adeptus-mechanicus", "Drop Keep", "드롭 킵", "나이트 카스텔란을 강하로 투입한다."),
];

/// 영문 이름 → URL용 id. "C'tan Shard of the Void Dragon" → "c-tan-shard-of-the-void-dragon".
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

fn source_for(faction_id: &str) -> &'static str {
    FACTIONS
        .iter()
        .find(|f| f.id == faction_id)
        .map(|f| f.source)
        .expect("시드 유닛·건물의 진영은 FACTIONS에 있어야 한다")
}

async fn seed(pool: &SqlitePool) -> Result<()> {
    let mut tx = pool.begin().await.map_err(InternalServerError)?;
    for (i, f) in FACTIONS.iter().enumerate() {
        query(
            r#"
            INSERT OR IGNORE INTO dow4_factions
                (faction_id, name_en, name_ko, tagline, summary, playstyle, subfactions, sort_order, source_url)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(f.id)
        .bind(f.name_en)
        .bind(f.name_ko)
        .bind(f.tagline)
        .bind(f.summary)
        .bind(f.playstyle)
        .bind(f.subfactions)
        .bind(i as i64)
        .bind(f.source)
        .execute(&mut *tx)
        .await
        .map_err(InternalServerError)?;
    }
    for (i, (faction, name, unit_type, role)) in UNITS.iter().enumerate() {
        query(
            r#"
            INSERT OR IGNORE INTO dow4_units
                (unit_id, faction_id, name_en, unit_type, role, sort_order, source_url)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(slug(name))
        .bind(faction)
        .bind(name)
        .bind(unit_type)
        .bind(role)
        .bind(i as i64)
        .bind(source_for(faction))
        .execute(&mut *tx)
        .await
        .map_err(InternalServerError)?;
    }
    for (i, (faction, name_en, name_ko, description)) in BUILDINGS.iter().enumerate() {
        query(
            r#"
            INSERT OR IGNORE INTO dow4_buildings
                (building_id, faction_id, name_en, name_ko, description, sort_order, source_url)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            "#,
        )
        .bind(slug(name_en))
        .bind(faction)
        .bind(name_en)
        .bind(name_ko)
        .bind(description)
        .bind(i as i64)
        .bind(source_for(faction))
        .execute(&mut *tx)
        .await
        .map_err(InternalServerError)?;
    }
    tx.commit().await.map_err(InternalServerError)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_handles_apostrophes_and_punctuation() {
        assert_eq!(slug("C'tan Shard of the Void Dragon"), "c-tan-shard-of-the-void-dragon");
        assert_eq!(slug("Waaagh! Banner"), "waaagh-banner");
        assert_eq!(slug("Tech-Priest"), "tech-priest");
    }

    #[test]
    fn seed_is_consistent() {
        let mut ids: Vec<String> = UNITS.iter().map(|u| slug(u.1)).collect();
        assert_eq!(ids.len(), 59);
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 59, "유닛 id가 겹친다");
        for (faction, _, unit_type, _) in UNITS {
            assert!(FACTIONS.iter().any(|f| f.id == *faction));
            assert!(UNIT_TYPES.contains(unit_type), "모르는 종류: {unit_type}");
        }
        for (faction, ..) in BUILDINGS {
            assert!(FACTIONS.iter().any(|f| f.id == *faction));
        }
    }
}
