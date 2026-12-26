use crate::core::CoreError;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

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

    let apk_url = release
        .assets
        .iter()
        .find(|a| a.name.to_ascii_lowercase().ends_with(".apk"))
        .map(|a| a.browser_download_url.clone());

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
