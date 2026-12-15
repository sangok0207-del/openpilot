//! sangok: native carrot_auto_upload daemon (see lib.rs).
use openpilot_dashcam_upload::{metadata, worker::Settings};
use openpilot_web_upload::{FolderUpload, Observer, SessionMode};
use sangok_upload::*;
use serde_json::Value;
use std::{
    path::Path,
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, SystemTime},
};

type Error = Box<dyn std::error::Error>;

fn upload_pending(
    logger: &mut openpilot_logging::producer::Logger,
    state: &mut State,
) -> Result<usize, Error> {
    let mut settings = Settings::for_runtime(logger)?;
    let default = openpilot_web_upload::normalize_base_url(
        openpilot_web_upload::DEFAULT_WEB_UPLOAD_URL,
        openpilot_web_upload::DEFAULT_WEB_UPLOAD_URL,
    )?;
    // Only the owner's own server; never the shared public default (or WebDAV-only setups).
    if settings.base_url.is_empty() || settings.base_url == default {
        return Ok(0);
    }
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0., |d| d.as_secs_f64());
    let work = pending_files(
        &settings.root,
        state,
        Path::new(RLOG_FLAG_PATH).exists(),
        now,
    );
    if work.is_empty() {
        return Ok(0);
    }
    let fields = metadata::fields(&settings.metadata)?;
    let device = openpilot_web_upload::device_id(&fields)?;
    let car = settings
        .metadata
        .get("carName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("none");
    let directory = format!("{car} {device}").trim().to_owned();
    if settings.token.is_empty() {
        settings.token =
            openpilot_web_upload::create_session(&settings.base_url, &fields, SessionMode::Async)?;
    }
    let mut sent = 0;
    for (segment, names) in work {
        for name in names {
            FolderUpload {
                local_folder: &settings.root.join(&segment),
                directory: &directory,
                remote_path: &segment,
                base_url: &settings.base_url,
                token: &settings.token,
                filenames: Some(std::slice::from_ref(&name)),
            }
            .run(&mut Observer::default())?;
            state.entry(segment.clone()).or_default().push(name);
            save_state(Path::new(STATE_PATH), state)?;
            sent += 1;
            std::thread::sleep(Duration::from_secs(FILE_PAUSE_S));
        }
    }
    Ok(sent)
}

fn run() -> Result<(), Error> {
    if let Some(argument) = std::env::args().nth(1) {
        if argument == "--help" {
            println!("sangok-auto-upload\nUploads finished qlogs (rlogs with /data/carrot_auto_upload_rlog) to the owner's own Carrot upload server.");
            return Ok(());
        }
        return Err("unknown argument".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    let mut logger = openpilot_logging::producer::Factory::for_runtime()?.logger();
    let mut state = load_state(Path::new(STATE_PATH));
    prune(Path::new("/data/media/0/realdata"), &mut state);
    let mut backoff = SCAN_INTERVAL_S;
    while !stop.load(Ordering::Relaxed) {
        match upload_pending(&mut logger, &mut state) {
            Ok(sent) => {
                if sent > 0 {
                    eprintln!("carrot auto upload: sent {sent} files");
                }
                backoff = SCAN_INTERVAL_S;
            }
            Err(e) => {
                eprintln!("carrot auto upload failed, retry in {backoff}s: {e}");
                backoff = (backoff * 2).min(MAX_BACKOFF_S);
            }
        }
        for _ in 0..backoff {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match openpilot_managed_entry::runtime(
        "openpilot.selfdrive.carrot.auto_upload",
        "carrot_auto_upload",
        || {
            run().map_err(|e| {
                openpilot_managed_entry::StepError::raised(std::io::Error::other(e.to_string()))
            })
        },
    ) {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("carrot_auto_upload: {error}");
            ExitCode::FAILURE
        }
    }
}
