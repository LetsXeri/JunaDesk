use crate::{import_file, model::Result, Store};
use reqwest::{redirect::Policy, Client, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::{Read, Write},
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{ipc::Channel, AppHandle, Manager, State};

const CATALOG_URL: &str = "https://raw.githubusercontent.com/LetsXeri/JunaDesk/main/catalog.json";
const MAX_CATALOG_BYTES: usize = 64 * 1024;
const MAX_VIDEO_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    id: String,
    title: String,
    source_url: String,
    preview_url: String,
    variants: Vec<Variant>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Variant {
    height: u16,
    size_mb: f64,
    url: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Catalog {
    version: u16,
    title: String,
    entries: Vec<Entry>,
}

fn valid_url(raw: &str, prefix: &str, suffix: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("motionbgs.com")
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path().starts_with(prefix)
            && url.path().ends_with(suffix)
    })
}

fn parse_catalog(bytes: &[u8]) -> Result<Catalog> {
    let catalog: Catalog = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    let mut ids = HashSet::new();
    if catalog.version != 1
        || catalog.title.trim().is_empty()
        || catalog.entries.is_empty()
        || !catalog.entries.iter().all(|entry| {
            !entry.id.is_empty()
                && entry.id.len() <= 100
                && entry
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                && ids.insert(&entry.id)
                && !entry.title.trim().is_empty()
                && entry.title.chars().count() <= 100
                && entry.source_url == format!("https://motionbgs.com/{}", entry.id)
                && valid_url(&entry.preview_url, "/i/", ".jpg")
                && entry.variants.len() == 2
                && [1080, 2160].into_iter().all(|height| {
                    entry.variants.iter().any(|variant| {
                        variant.height == height
                            && variant.size_mb > 0.0
                            && variant.size_mb * 1024.0 * 1024.0 <= MAX_VIDEO_BYTES as f64
                            && valid_url(&variant.url, "/media/", ".mp4")
                    })
                })
        })
    {
        return Err("Der Wallpaper-Katalog enthält ungültige Einträge.".into());
    }
    Ok(catalog)
}

pub fn bundled() -> Result<Catalog> {
    parse_catalog(include_bytes!("../../catalog.json"))
}

fn client(timeout: Duration) -> reqwest::Result<Client> {
    Client::builder()
        .user_agent(concat!("JunaDesk/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(timeout)
        .redirect(Policy::none())
        .build()
}

async fn remote_catalog() -> Option<Catalog> {
    let mut response = client(Duration::from_secs(4))
        .ok()?
        .get(CATALOG_URL)
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_CATALOG_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    parse_catalog(&bytes).ok()
}

#[tauri::command]
pub async fn get_wallpaper_catalog(state: State<'_, Mutex<Catalog>>) -> Result<Catalog> {
    let updated = remote_catalog().await;
    let mut catalog = state.lock().unwrap();
    if let Some(updated) = updated {
        *catalog = updated;
    }
    Ok(catalog.clone())
}

fn find_entry(app: &AppHandle, id: &str) -> Result<Entry> {
    app.state::<Mutex<Catalog>>()
        .lock()
        .unwrap()
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .cloned()
        .ok_or_else(|| "Das Wallpaper ist im Katalog nicht verfügbar.".into())
}

#[tauri::command]
pub fn open_catalog_source(app: AppHandle, id: String) -> Result<()> {
    let entry = find_entry(&app, &id)?;
    tauri_plugin_opener::open_url(entry.source_url, None::<&str>)
        .map_err(|_| "MotionBGS konnte im Browser nicht geöffnet werden.".into())
}

#[derive(Clone, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum ImportProgress {
    Downloading { downloaded: u64, total: Option<u64> },
    Importing,
}

fn already_imported(store: &Store, id: &str) -> bool {
    store
        .library
        .lock()
        .unwrap()
        .wallpapers
        .iter()
        .any(|wallpaper| wallpaper.catalog_id.as_deref() == Some(id))
}

#[tauri::command]
pub async fn import_catalog_wallpaper(
    app: AppHandle,
    id: String,
    height: u16,
    progress: Channel<ImportProgress>,
) -> Result<()> {
    let entry = find_entry(&app, &id)?;
    let variant = entry
        .variants
        .iter()
        .find(|variant| variant.height == height)
        .ok_or("Diese Auflösung ist nicht verfügbar.")?;
    let store = app.state::<Arc<Store>>();
    if already_imported(&store, &id) {
        return Ok(());
    }
    let network_error =
        "Das Video konnte nicht von MotionBGS geladen werden. Versuche es später erneut.";
    let mut response = client(Duration::from_secs(180))
        .map_err(|_| network_error)?
        .get(&variant.url)
        .send()
        .await
        .map_err(|_| network_error)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!(
            "MotionBGS konnte das Video nicht liefern (HTTP {}).",
            response.status().as_u16()
        ));
    }
    let is_mp4 = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(';').next() == Some("video/mp4"));
    if !is_mp4 {
        return Err("MotionBGS hat keine MP4-Datei geliefert.".into());
    }
    let too_large = "Das Wallpaper überschreitet die maximale Downloadgröße von 128 MiB.";
    let total = response.content_length();
    if total.is_some_and(|bytes| bytes > MAX_VIDEO_BYTES) {
        return Err(too_large.into());
    }
    let staging = tempfile::Builder::new()
        .prefix(".junadesk-import-")
        .tempdir_in(&store.media_root)
        .map_err(|error| error.to_string())?;
    let path = staging.path().join("download.mp4");
    let mut file = std::fs::File::create(&path).map_err(|error| error.to_string())?;
    let mut downloaded = 0;
    let mut reported = 0;
    let _ = progress.send(ImportProgress::Downloading { downloaded, total });
    while let Some(chunk) = response.chunk().await.map_err(|_| network_error)? {
        downloaded += chunk.len() as u64;
        if downloaded > MAX_VIDEO_BYTES {
            return Err(too_large.into());
        }
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        if downloaded - reported >= 256 * 1024 || total == Some(downloaded) {
            let _ = progress.send(ImportProgress::Downloading { downloaded, total });
            reported = downloaded;
        }
    }
    drop(file);
    if downloaded == 0 || total.is_some_and(|bytes| downloaded != bytes) {
        return Err("Der Video-Download ist unvollständig.".into());
    }
    let mut header = [0; 8];
    if std::fs::File::open(&path)
        .and_then(|mut file| file.read_exact(&mut header))
        .is_err()
        || &header[4..] != b"ftyp"
    {
        return Err("Die heruntergeladene Datei hat keinen gültigen MP4-Header.".into());
    }
    let _ = progress.send(ImportProgress::Importing);
    tauri::async_runtime::spawn_blocking(move || {
        let _staging = staging;
        let store = app.state::<Arc<Store>>();
        let _operation = store.media_operation.lock().unwrap();
        if already_imported(&store, &id) {
            return Ok(());
        }
        let fps = store.library.lock().unwrap().settings.fps;
        import_file(&app, &store, &path, fps, |wallpaper| {
            wallpaper.name = entry.title;
            wallpaper.catalog_id = Some(id);
        })
    })
    .await
    .map_err(|error| error.to_string())?
}
