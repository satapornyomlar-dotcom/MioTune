use crate::core::CoreError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/satapornyomlar-dotcom/MioTune/releases/latest";

/// Cross-platform release check payload (used on Android/mobile for APK updates
/// and as a fallback version checker on desktop).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub apk_url: Option<String>,
    pub exe_url: Option<String>,
    pub notes: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApkDownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

fn select_best_apk_url(assets: &[GithubAsset]) -> Option<String> {
    let apks: Vec<&GithubAsset> = assets
        .iter()
        .filter(|a| a.name.to_ascii_lowercase().ends_with(".apk"))
        .collect();
    if apks.is_empty() {
        return None;
    }

    #[cfg(target_arch = "aarch64")]
    {
        if let Some(a) = apks.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.contains("arm64") || n.contains("aarch64")
        }) {
            return Some(a.browser_download_url.clone());
        }
    }

    #[cfg(target_arch = "arm")]
    {
        if let Some(a) = apks.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.contains("armv7") || n.contains("armeabi") || n.contains("-arm.")
        }) {
            return Some(a.browser_download_url.clone());
        }
    }

    if let Some(a) = apks
        .iter()
        .find(|a| a.name.to_ascii_lowercase().contains("universal"))
    {
        return Some(a.browser_download_url.clone());
    }

    Some(apks[0].browser_download_url.clone())
}

pub async fn download_apk_with_progress<F>(
    url: &str,
    updates_dir: &Path,
    mut on_progress: F,
) -> Result<PathBuf, CoreError>
where
    F: FnMut(ApkDownloadProgress),
{
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return Err(CoreError::InvalidInput(
            "APK download URL must use https://".into(),
        ));
    }

    let http = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .user_agent("MioTune-Updater")
        .build()
        .unwrap_or_else(|_| Client::new());

    let mut resp = http
        .get(trimmed)
        .send()
        .await
        .map_err(|e| CoreError::Network(format!("APK download failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(CoreError::Network(format!(
            "APK download returned HTTP {}",
            resp.status()
        )));
    }

    let total_bytes = resp.content_length().unwrap_or(0);
    tokio::fs::create_dir_all(updates_dir)
        .await
        .map_err(|e| CoreError::Storage(format!("Could not create updates dir: {e}")))?;

    let part_path = updates_dir.join("MioTune-update.apk.part");
    let final_path = updates_dir.join("MioTune-update.apk");
    let _ = tokio::fs::remove_file(&part_path).await;

    let mut file = tokio::fs::File::create(&part_path)
        .await
        .map_err(|e| CoreError::Storage(format!("Could not create APK temp file: {e}")))?;

    let mut downloaded: u64 = 0;
    let mut magic_buf: Vec<u8> = Vec::with_capacity(4);
    let mut last_emit = Instant::now();

    on_progress(ApkDownloadProgress {
        downloaded_bytes: 0,
        total_bytes,
        percent: 0,
    });

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| CoreError::Network(format!("Download interrupted: {e}")))?
    {
        if magic_buf.len() < 4 {
            let need = 4 - magic_buf.len();
            magic_buf.extend_from_slice(&chunk[..chunk.len().min(need)]);
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| CoreError::Storage(format!("Failed writing APK file: {e}")))?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(120) {
            last_emit = Instant::now();
            let percent = if total_bytes > 0 {
                ((downloaded.saturating_mul(100)) / total_bytes).min(99) as u8
            } else {
                0
            };
            on_progress(ApkDownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes,
                percent,
            });
        }
    }

    file.flush()
        .await
        .map_err(|e| CoreError::Storage(format!("Failed flushing APK file: {e}")))?;
    drop(file);

    // Guard against truncated downloads or HTML error pages
    if downloaded < 100_000 || magic_buf.as_slice() != &b"PK\x03\x04"[..] {
        let _ = tokio::fs::remove_file(&part_path).await;
        return Err(CoreError::Network(
            "Downloaded file is not a valid Android APK package.".into(),
        ));
    }

    let _ = tokio::fs::remove_file(&final_path).await;
    tokio::fs::rename(&part_path, &final_path)
        .await
        .map_err(|e| CoreError::Storage(format!("Failed finalizing APK file: {e}")))?;

    on_progress(ApkDownloadProgress {
        downloaded_bytes: downloaded,
        total_bytes: total_bytes.max(downloaded),
        percent: 100,
    });

    Ok(final_path)
}

pub async fn check_github_release(current_version: &str) -> Result<ReleaseUpdateInfo, CoreError> {
    let http = Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("MioTune-Updater")
        .build()
        .unwrap_or_else(|_| Client::new());

    let resp = http
        .get(GITHUB_LATEST_RELEASE_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| CoreError::Network(format!("Update check failed: {e}")))?;

    if !resp.status().is_success() {
        return Err(CoreError::Network(format!(
            "GitHub API HTTP {}",
            resp.status()
        )));
    }

    let release: GithubRelease = resp
        .json()
        .await
        .map_err(|e| CoreError::Network(format!("Invalid GitHub release JSON: {e}")))?;

    let latest_clean = release.tag_name.trim().trim_start_matches('v').to_string();
    let current_clean = current_version.trim().trim_start_matches('v').to_string();
    let has_update = is_newer_version(&current_clean, &latest_clean);

    let apk_url = select_best_apk_url(&release.assets);

    let exe_url = release
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
        .map(|a| a.browser_download_url.clone());

    Ok(ReleaseUpdateInfo {
        current_version: current_clean,
        latest_version: latest_clean,
        has_update,
        release_url: release.html_url,
        apk_url,
        exe_url,
        notes: release.body.unwrap_or_default(),
    })
}

fn parse_semver(v: &str) -> (u64, u64, u64) {
    let core = v.split('-').next().unwrap_or(v);
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

fn is_newer_version(current: &str, latest: &str) -> bool {
    parse_semver(latest) > parse_semver(current)
}
