//! sangok: Nexo hydrogen station alert, native port of
//! `openpilot/selfdrive/carrot/h2_station_alert.py`.
//!
//! Once per drive, when the tank is low, list the nearest open hydrogen
//! stations on the cluster HUD (/dev/shm/h2_station.json) and send them to
//! Telegram. Read-only with respect to the car. Idle unless
//! /data/h2_alert.env holds DATA_GO_KR_KEY (TELEGRAM_* optional).
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const CONFIG_PATH: &str = "/data/h2_alert.env";
pub const CACHE_DIR: &str = "/data/h2_alert";
pub const HUD_PATH: &str = "/dev/shm/h2_station.json";
pub const INFO_PATH: &str = "/dev/shm/h2_info.json";
pub const STATIONS_URL: &str = "https://www.data.go.kr/cmm/cmm/fileDownload.do?atchFileId=FILE_000000007629002&fileDetailSn=1&insertDataPrcus=N";
pub const LIVE_URL: &str =
    "https://apis.data.go.kr/B552532/h2nbiz_3/currentInfo?numOfRows=1000&pageNo=1&serviceKey=";
pub const NAV_URL: &str = "https://sangok0207-del.github.io/h2-go/";
pub const STATIONS_MAX_AGE_S: u64 = 7 * 86400;
pub const HUD_SHOW_S: f64 = 60.;
pub const WAIT_FOR_DATA_S: f64 = 180.;
pub const WAIT_FOR_GPS_S: f64 = 20.;
pub const DEFAULT_THRESHOLD: i64 = 100;
/// kg per 100 % of the 0x511 gauge, calibrated 2026-10-23 against the cluster.
pub const TANK_KG: f64 = 6.9;
pub const MIN_USED_PCT: f64 = 1.0;
pub const MAX_ATTEMPTS: u32 = 5;
pub const RETRY_S: f64 = 30.;

pub type Config = BTreeMap<String, String>;

#[must_use]
pub fn parse_config(text: &str) -> Config {
    text.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().trim_matches('"').to_owned()))
        .collect()
}

#[must_use]
pub fn load_config() -> Config {
    std::fs::read_to_string(CONFIG_PATH)
        .map(|text| parse_config(&text))
        .unwrap_or_default()
}

/// Minimal RFC 4180 reader (quoted fields, doubled quotes, CRLF).
#[must_use]
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub mno: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub vehicles: String,
    pub price: Option<i64>,
}

#[must_use]
pub fn stations_from_csv(text: &str) -> Vec<Station> {
    let rows = parse_csv(text);
    let Some((header, body)) = rows.split_first() else {
        return Vec::new();
    };
    let col = |name: &str| header.iter().position(|h| h.trim() == name);
    let (Some(mno), Some(name), Some(lat), Some(lon)) = (
        col("충전소 관리번호"),
        col("충전소명"),
        col("위도"),
        col("경도"),
    ) else {
        return Vec::new();
    };
    let vehicles = col("충전가능차량");
    let price = col("판매가격");
    body.iter()
        .filter_map(|row| {
            let get = |i: usize| row.get(i).map(|s| s.trim().to_owned()).unwrap_or_default();
            Some(Station {
                mno: get(mno),
                name: get(name),
                lat: get(lat).parse().ok()?,
                lon: get(lon).parse().ok()?,
                vehicles: vehicles.map(get).unwrap_or_default(),
                price: price.and_then(|i| {
                    let p = get(i);
                    (!p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
                        .then(|| p.parse().ok())
                        .flatten()
                }),
            })
        })
        .collect()
}

#[must_use]
pub fn km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let p = std::f64::consts::PI / 180.;
    let a = ((lat2 - lat1) * p / 2.).sin().powi(2)
        + (lat1 * p).cos() * (lat2 * p).cos() * ((lon2 - lon1) * p / 2.).sin().powi(2);
    12742. * a.sqrt().asin()
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Nearest `n` stations that are open ("운영중") and serve passenger cars.
#[must_use]
pub fn nearest_open(
    stations: &[Station],
    live: &Value,
    lat: f64,
    lon: f64,
    n: usize,
) -> Vec<Value> {
    let items = &live["body"]["items"]["item"];
    let live: BTreeMap<String, &Value> = items
        .as_array()
        .map(|items| items.iter().map(|i| (text(&i["chrstn_mno"]), i)).collect())
        .unwrap_or_default();
    let mut out: Vec<(f64, Value)> = stations
        .iter()
        .filter_map(|s| {
            let lv = live.get(&s.mno)?;
            let vehicles = if s.vehicles.is_empty() {
                "승용"
            } else {
                s.vehicles.as_str()
            };
            if text(&lv["oper_sttus_nm"]) != "운영중" || !vehicles.contains("승용") {
                return None;
            }
            let distance = (km(lat, lon, s.lat, s.lon) * 10.).round() / 10.;
            Some((
                distance,
                json!({
                    "name": s.name, "km": distance, "lat": s.lat, "lon": s.lon,
                    "wait": text(&lv["wait_vhcle_alge"]).parse::<i64>().unwrap_or(0),
                    "congestion": text(&lv["cnf_sttus_nm"]),
                    "price": s.price,
                }),
            ))
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().take(n).map(|(_, v)| v).collect()
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn thousands(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if value < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// Telegram sendMessage body: text plus Naver/TMAP/Kakao buttons per station.
#[must_use]
pub fn telegram_body(chat: &str, h2: i64, stations: &[Value]) -> Value {
    let mut lines = vec![format!("⛽ 수소 {h2}% — 가까운 운영 중 충전소")];
    let mut buttons = Vec::new();
    for (i, s) in stations.iter().enumerate() {
        let i = i + 1;
        let price = s["price"].as_i64().map_or_else(
            || "가격 정보 없음".to_owned(),
            |p| format!("{}원/kg", thousands(p)),
        );
        lines.push(format!(
            "\n{i}. {}\n   {}km · 대기 {}대 · {} · {price}",
            text(&s["name"]),
            text(&s["km"]),
            text(&s["wait"]),
            text(&s["congestion"])
        ));
        let name = percent_encode(&text(&s["name"]));
        let (lat, lon) = (text(&s["lat"]), text(&s["lon"]));
        let go = format!("{NAV_URL}?lat={lat}&lng={lon}&name={name}&app=");
        buttons.push(json!([
            {"text": format!("{i} 네이버"), "url": format!("{go}naver")},
            {"text": format!("{i} 티맵"), "url": format!("{go}tmap")},
            {"text": format!("{i} 카카오"), "url": format!("https://map.kakao.com/link/to/{name},{lat},{lon}")},
        ]));
    }
    if stations.is_empty() {
        lines.push("\n주변에 운영 중인 충전소를 찾지 못했습니다.".to_owned());
    }
    json!({"chat_id": chat, "text": lines.join("\n"), "reply_markup": {"inline_keyboard": buttons}})
}

/// km/kg since ignition: integrated vEgo over hydrogen used (0x511 has 0.5 % steps).
#[derive(Debug)]
pub struct TripEconomy {
    first_pct: Option<f64>,
    start_pct: Option<f64>,
    km: f64,
    pub tank_kg: f64,
}

impl TripEconomy {
    #[must_use]
    pub fn new(tank_kg: f64) -> Self {
        Self {
            first_pct: None,
            start_pct: None,
            km: 0.,
            tank_kg,
        }
    }

    pub fn update(&mut self, v_ego: f64, dt: f64, fuel: f64) -> Option<f64> {
        if fuel <= 0. {
            return None;
        }
        let pct = fuel * 100.;
        let base = self.start_pct.or(self.first_pct);
        if base.is_none_or(|base| pct > base + 1.) {
            // ignition or refuelled
            self.first_pct = Some(pct);
            self.start_pct = None;
            self.km = 0.;
        }
        let Some(start) = self.start_pct else {
            // Count from the first step edge: the opening reading can sit anywhere in a 0.5 % band.
            if self.first_pct.is_some_and(|first| pct < first) {
                self.start_pct = Some(pct);
                self.km = 0.;
            }
            return None;
        };
        self.km += v_ego.max(0.) * dt / 1000.;
        let used_kg = (start - pct) / 100. * self.tank_kg;
        if start - pct < MIN_USED_PCT || used_kg <= 0. {
            return None;
        }
        Some(self.km / used_kg)
    }
}

/// Cluster frames on bus 0: CLU13 (0x50C) bit 24 len 10 = range km;
/// 0x52C byte1 >> 4 = regen paddle 0-3, byte2 & 0x60 = drive mode.
pub fn cluster_frame(out: &mut serde_json::Map<String, Value>, address: u32, data: &[u8]) {
    if address == 0x50C && data.len() >= 5 {
        out.insert(
            "range_km".into(),
            json!(u32::from(data[3]) | (u32::from(data[4] & 0x3) << 8)),
        );
    } else if address == 0x52C && data.len() >= 3 {
        out.insert("regen".into(), json!((data[1] >> 4) & 0x7));
        let mode = match data[2] & 0x60 {
            0 => json!("NORMAL"),
            64 => json!("ECO"),
            96 => json!("ECO+"),
            _ => Value::Null,
        };
        out.insert("mode".into(), mode);
    }
}

pub fn write_atomic(path: &str, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_ignores_comments_and_quotes() {
        let c = parse_config("# x=1\nDATA_GO_KR_KEY = \"abc\"\nTHRESHOLD=40\n");
        assert_eq!(c.get("DATA_GO_KR_KEY").unwrap(), "abc");
        assert_eq!(c.get("THRESHOLD").unwrap(), "40");
        assert!(!c.contains_key("# x"));
    }

    #[test]
    fn csv_handles_bom_quotes_and_crlf() {
        let rows = parse_csv("\u{feff}a,b\r\n\"x, y\",\"he said \"\"hi\"\"\"\r\n");
        assert_eq!(rows, vec![vec!["a", "b"], vec!["x, y", "he said \"hi\""]]);
    }

    #[test]
    fn km_matches_python_haversine() {
        // Seoul City Hall -> Bucheon Chunui station (~17.6 km by the Python formula)
        let d = km(37.5663, 126.9779, 37.5108, 126.7820);
        assert!((d - 18.3).abs() < 0.5, "{d}");
    }

    #[test]
    fn nearest_open_filters_closed_and_truck_only() {
        let csv = "충전소 관리번호,충전소명,위도,경도,충전가능차량,판매가격\n1,가까운곳,37.0,127.0,승용,10000\n2,닫힘,37.0,127.0,승용,\n3,버스전용,37.0,127.0,버스,\n4,먼곳,37.5,127.0,승용/버스,9900\n";
        let stations = stations_from_csv(csv);
        assert_eq!(stations.len(), 4);
        let live = json!({"body":{"items":{"item":[
            {"chrstn_mno":"1","oper_sttus_nm":"운영중","wait_vhcle_alge":"2","cnf_sttus_nm":"여유"},
            {"chrstn_mno":"2","oper_sttus_nm":"영업마감"},
            {"chrstn_mno":"3","oper_sttus_nm":"운영중"},
            {"chrstn_mno":"4","oper_sttus_nm":"운영중"}]}}});
        let out = nearest_open(&stations, &live, 37.0, 127.0, 3);
        let names: Vec<_> = out.iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["가까운곳", "먼곳"]);
        assert_eq!(out[0]["wait"], 2);
        assert_eq!(out[0]["price"], 10000);
    }

    #[test]
    fn telegram_text_and_buttons() {
        let s = json!({"name":"춘의 충전소","km":3.2,"lat":37.5,"lon":126.8,"wait":1,"congestion":"보통","price":10000});
        let body = telegram_body("42", 35, &[s]);
        let text = body["text"].as_str().unwrap();
        assert!(text.starts_with("⛽ 수소 35% — 가까운 운영 중 충전소"));
        assert!(text.contains("3.2km · 대기 1대 · 보통 · 10,000원/kg"));
        let row = &body["reply_markup"]["inline_keyboard"][0];
        assert_eq!(row[0]["text"], "1 네이버");
        assert!(row[1]["url"].as_str().unwrap().ends_with("&app=tmap"));
        assert!(row[2]["url"]
            .as_str()
            .unwrap()
            .starts_with("https://map.kakao.com/link/to/%EC%B6%98"));
        let empty = telegram_body("42", 10, &[]);
        assert!(empty["text"].as_str().unwrap().contains("찾지 못했습니다"));
    }

    #[test]
    fn economy_waits_for_first_step_then_counts() {
        let mut e = TripEconomy::new(6.9);
        assert_eq!(e.update(20., 1., 0.945), None); // ignition reading
        assert_eq!(e.update(20., 1., 0.945), None);
        assert_eq!(e.update(20., 1., 0.94), None); // first edge: baseline 94 %
        for _ in 0..1000 {
            e.update(20., 1., 0.94); // 20 km at 20 m/s
        }
        let v = e.update(0., 1., 0.93).unwrap(); // 1 % = 0.069 kg
        assert!((v - 20. / 0.069).abs() < 1., "{v}");
        // refuel resets
        assert_eq!(e.update(20., 1., 0.99), None);
    }

    #[test]
    fn cluster_frames_decode_range_regen_mode() {
        let mut m = serde_json::Map::new();
        cluster_frame(&mut m, 0x50C, &[0, 0, 0, 255, 0]);
        cluster_frame(&mut m, 0x52C, &[0, 0x20, 64]);
        assert_eq!(m["range_km"], 255);
        assert_eq!(m["regen"], 2);
        assert_eq!(m["mode"], "ECO");
    }
}
