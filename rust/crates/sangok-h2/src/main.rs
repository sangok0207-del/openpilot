//! sangok: native h2_station_alert daemon (see lib.rs).
use openpilot_cereal::log_capnp::event;
use openpilot_messaging::{runtime::SubMaster, state::Options};
use sangok_h2::*;
use serde_json::{json, Map, Value};
use std::{
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Messaging(#[from] openpilot_messaging::runtime::Error),
    #[error(transparent)]
    State(#[from] openpilot_messaging::state::Error),
    #[error(transparent)]
    Capnp(#[from] capnp::Error),
    #[error(transparent)]
    NotInSchema(#[from] capnp::NotInSchema),
    #[error(transparent)]
    Http(#[from] ureq::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Contract(&'static str),
}

const STATIONS_CSV: &str = "/data/h2_alert/stations.csv";
const LAST_POS_PATH: &str = "/data/h2_alert/last_pos.json";

fn http_get(url: &str, timeout_s: u64) -> Result<Vec<u8>, Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_s)))
        .build()
        .into();
    Ok(agent
        .get(url)
        .header("User-Agent", "carrot-h2-alert")
        .call()?
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()?)
}

fn load_stations() -> Result<Vec<Station>, Error> {
    std::fs::create_dir_all(CACHE_DIR)?;
    let stale = std::fs::metadata(STATIONS_CSV)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_none_or(|age| age.as_secs() > STATIONS_MAX_AGE_S);
    if stale {
        match http_get(STATIONS_URL, 60) {
            Ok(data) if data.len() > 10_000 => write_atomic(STATIONS_CSV, &data)?,
            Ok(_) => eprintln!("h2_alert: station list download too small"),
            Err(e) => eprintln!("h2_alert: station list download failed: {e}"),
        }
    }
    let bytes = std::fs::read(STATIONS_CSV)?;
    Ok(stations_from_csv(&String::from_utf8_lossy(&bytes)))
}

fn lookup(key: &str, lat: f64, lon: f64) -> Result<Vec<Value>, Error> {
    let stations = load_stations()?;
    let live: Value = serde_json::from_slice(&http_get(&format!("{LIVE_URL}{key}"), 20)?)?;
    Ok(nearest_open(&stations, &live, lat, lon, 3))
}

fn send_telegram(cfg: &Config, h2: i64, stations: &[Value]) -> Result<(), Error> {
    let (Some(token), Some(chat)) = (cfg.get("TELEGRAM_BOT_TOKEN"), cfg.get("TELEGRAM_CHAT_ID"))
    else {
        return Ok(());
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    agent
        .post(&format!("https://api.telegram.org/bot{token}/sendMessage"))
        .header("Content-Type", "application/json")
        .send(serde_json::to_vec(&telegram_body(chat, h2, stations))?)?;
    Ok(())
}

fn write_hud(info: Option<&Value>) {
    let result = match info {
        Some(info) => serde_json::to_vec(info)
            .map_err(std::io::Error::other)
            .and_then(|b| write_atomic(HUD_PATH, &b)),
        None => match std::fs::remove_file(HUD_PATH) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    if let Err(e) = result {
        eprintln!("h2_alert: hud write failed: {e}");
    }
}

fn save_pos(lat: f64, lon: f64) {
    let _ = std::fs::create_dir_all(CACHE_DIR);
    let _ = std::fs::write(LAST_POS_PATH, json!({"lat": lat, "lon": lon}).to_string());
}

fn load_pos() -> Option<(f64, f64)> {
    let v: Value = serde_json::from_slice(&std::fs::read(LAST_POS_PATH).ok()?).ok()?;
    Some((v["lat"].as_f64()?, v["lon"].as_f64()?))
}

fn read_cluster(can: &mut SubMaster, out: &mut Map<String, Value>) -> Result<(), Error> {
    for _ in 0..60 {
        can.update(Duration::from_millis(10))?;
        let topic = can.state.topic("can")?;
        if topic.updated {
            if let event::Can(frames) = topic.event()?.which()? {
                for frame in frames? {
                    if frame.get_src() == 0 {
                        cluster_frame(out, frame.get_address(), frame.get_dat()?);
                    }
                }
            }
        }
        if out.contains_key("range_km") && out.contains_key("regen") {
            break;
        }
    }
    Ok(())
}

fn tank_kg() -> f64 {
    load_config()
        .get("TANK_KG")
        .and_then(|v| v.parse().ok())
        .unwrap_or(TANK_KG)
}

#[allow(clippy::too_many_lines)]
fn run() -> Result<(), Error> {
    if let Some(argument) = std::env::args().nth(1) {
        if argument == "--help" {
            println!("sangok-h2-station-alert\nNexo low-hydrogen nearest-station HUD panel and Telegram alert. Idle without /data/h2_alert.env.");
            return Ok(());
        }
        return Err(Error::Contract("unknown argument"));
    }
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    let mut sm = SubMaster::for_runtime(
        &["deviceState", "carState", "gpsLocation", "carrotMan"],
        Options::default(),
    )?;
    let mut can = SubMaster::for_runtime(&["can"], Options::default())?;
    let mut economy = TripEconomy::new(tank_kg());
    let mut cluster = Map::new();
    let clock = Instant::now();
    let (mut last_t, mut info_at, mut started_t, mut hide_at, mut retry_at, mut saved_at) =
        (0., 0., 0., 0., 0., 0.);
    let (mut started_prev, mut done, mut attempts) = (false, true, 0_u32);
    write_hud(None);
    while !stop.load(Ordering::Relaxed) {
        sm.update(Duration::from_millis(200))?;
        let now = clock.elapsed().as_secs_f64();
        let started = match sm.state.topic("deviceState")?.event()?.which() {
            Ok(event::DeviceState(d)) => d?.get_started(),
            _ => false,
        };
        if started && !started_prev {
            (started_t, done, attempts, retry_at) = (now, false, 0, 0.);
            economy = TripEconomy::new(tank_kg());
        }
        started_prev = started;

        let (v_ego, fuel) = match sm.state.topic("carState")?.event()?.which() {
            Ok(event::CarState(cs)) => {
                let cs = cs?;
                (f64::from(cs.get_v_ego()), f64::from(cs.get_fuel_gauge()))
            }
            _ => (0., 0.),
        };
        if started {
            let dt = if last_t > 0. {
                (now - last_t).min(1.)
            } else {
                0.
            };
            let econ = economy.update(v_ego, dt, fuel);
            if now - info_at >= 2. {
                read_cluster(&mut can, &mut cluster)?;
                let mut info = cluster.clone();
                info.insert(
                    "econ".into(),
                    econ.map_or(Value::Null, |e| json!((e * 10.).round() / 10.)),
                );
                if let Err(e) = write_atomic(INFO_PATH, Value::Object(info).to_string().as_bytes())
                {
                    eprintln!("h2_alert: info write failed: {e}");
                }
                info_at = now;
            }
        }
        last_t = now;

        let gps_topic = sm.state.topic("gpsLocation")?;
        let mut pos = None;
        if gps_topic.seen {
            if let Ok(event::GpsLocation(g)) = gps_topic.event()?.which() {
                let g = g?;
                if g.get_has_fix() && g.get_latitude().abs() > 1. {
                    pos = Some((g.get_latitude(), g.get_longitude()));
                }
            }
        }
        let carrot = sm.state.topic("carrotMan")?;
        if pos.is_none() && carrot.seen {
            // 10-28 the modem gave no gpsLocation all afternoon; the phone navigation position keeps it right.
            if let Ok(event::CarrotMan(c)) = carrot.event()?.which() {
                let c = c?;
                if c.get_x_pos_lat().abs() > 1. {
                    pos = Some((f64::from(c.get_x_pos_lat()), f64::from(c.get_x_pos_lon())));
                }
            }
        }
        if let Some((lat, lon)) = pos {
            if now - saved_at > 60. {
                save_pos(lat, lon);
                saved_at = now;
            }
        }

        if hide_at > 0. && (now >= hide_at || !started) {
            write_hud(None);
            hide_at = 0.;
        }
        if !started || done || now < retry_at {
            continue;
        }
        let cfg = load_config();
        let Some(key) = cfg.get("DATA_GO_KR_KEY").cloned() else {
            done = true;
            continue;
        };
        let waited = now - started_t;
        if fuel <= 0. && waited < WAIT_FOR_DATA_S {
            continue;
        }
        if pos.is_none() && waited < WAIT_FOR_GPS_S {
            continue;
        }
        done = true;
        #[allow(clippy::cast_possible_truncation)]
        let h2 = (fuel * 100.).round() as i64;
        let threshold = cfg
            .get("THRESHOLD")
            .and_then(|v| v.parse().ok())
            .unwrap_or(DEFAULT_THRESHOLD);
        if fuel <= 0. || h2 > threshold {
            continue;
        }
        let Some((lat, lon)) = pos.or_else(load_pos) else {
            continue;
        };
        save_pos(lat, lon);
        match lookup(&key, lat, lon) {
            Ok(stations) => {
                write_hud(Some(&json!({"h2": h2, "stations": stations})));
                hide_at = now + HUD_SHOW_S;
                if let Err(e) = send_telegram(&cfg, h2, &stations) {
                    eprintln!("h2_alert: telegram failed: {e}");
                }
                eprintln!("h2_alert: h2={h2}% stations={}", stations.len());
            }
            Err(e) => {
                // LTE often comes up after ignition; retry a few times before giving up.
                eprintln!("h2_alert: lookup failed: {e}");
                attempts += 1;
                if attempts < MAX_ATTEMPTS {
                    (done, retry_at) = (false, now + RETRY_S);
                }
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match openpilot_managed_entry::runtime(
        "openpilot.selfdrive.carrot.h2_station_alert",
        "h2_station_alert",
        || run().map_err(openpilot_managed_entry::StepError::raised),
    ) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("h2_station_alert: {error}");
            ExitCode::FAILURE
        }
    }
}
