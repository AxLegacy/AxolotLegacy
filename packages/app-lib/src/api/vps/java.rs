// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! Remote VPS Java runtime detection and rootless isolated installation into
//! `~/.axolotl/runtimes/` (Adoptium Temurin / Azul Zulu, with mirror override
//! and local-download-then-SFTP-upload fallback).

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct VpsJavaInstallProgressEvent {
    node_id: String,
    vendor: String,
    major_version: u32,
    stage: String,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    speed_bytes_per_sec: Option<u64>,
}

fn emit_java_progress(event: &VpsJavaInstallProgressEvent) {
    #[cfg(feature = "tauri")]
    {
        use tauri::Emitter;
        if let Ok(state) = crate::EventState::get() {
            let _ = state.app.emit("vps:java_progress", event);
        }
    }
    #[cfg(not(feature = "tauri"))]
    let _ = event;
}

// This also runs immediately before extraction for archives uploaded by SFTP.
const VERIFY_JDK_ARCHIVE: &str = r#"
if ! printf '%s  %s\n' "$EXPECTED_SHA256" "$ARCHIVE" | sha256sum -c - >/dev/null; then
    rm -f "$ARCHIVE"
    echo "JDK_SHA256_CHECK_FAILED" >&2
    exit 54
fi
"#;

fn parse_content_length_header(
    headers: &reqwest::header::HeaderMap,
) -> Option<u64> {
    headers
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
}

fn parse_head_content_length(resp: &reqwest::Response) -> Option<u64> {
    // On HEAD responses, `resp.content_length()` returns the empty body length (0)
    // in hyper 1.x; always parse the HTTP Content-Length header directly (#26).
    parse_content_length_header(resp.headers())
        .or_else(|| resp.content_length().filter(|&n| n > 0))
}

fn required_kib_for_java_archive(archive_bytes: u64) -> u64 {
    // Allow space for the archive and its expanded contents; never compute 0 KiB
    // if an upstream server omitted or reported a 0 Content-Length (#26).
    let effective_archive_bytes = if archive_bytes == 0 {
        MAX_JDK_ARCHIVE_BYTES
    } else {
        archive_bytes
    };
    effective_archive_bytes.saturating_mul(3).div_ceil(1024)
}

async fn probe_content_length(url: &str) -> Option<u64> {
    validate_https_url(url).ok()?;
    let client = java_metadata_client().await.ok()?;
    let resp = client
        .head(url)
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .ok()?;
    if resp.url().scheme() != "https" || !resp.status().is_success() {
        return None;
    }
    parse_head_content_length(&resp)
}

use crate::api::vps::shell::{redact_sensitive_text, shell_quote};
use crate::api::vps::ssh::{VpsSession, get_or_connect_session};
use crate::api::vps::types::{
    VpsJavaInstallRequest, VpsJavaRuntime, VpsJavaVendor, VpsNodeRecord,
};
use crate::state::JdkDownloadSource;
use crate::state::store::{Handle, vps as store};
use crate::util::fetch::{
    DownloadRequest, FetchProgressFn, Integrity, ResourceClass,
    configured_client, download_to_path,
};
use crate::{ErrorKind, Result, State};

const JAVA_DETECT_TIMEOUT: Duration = Duration::from_secs(20);
const JAVA_INSTALL_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_JDK_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

const JAVA_DETECT_DONE_MARKER: &str = "===AXL_JAVA_DETECT_DONE===";

const DETECT_JAVA_SCRIPT: &str = r#"
candidates=""
for p in $(which -a java 2>/dev/null); do
    candidates="$candidates
$p"
done
for base in "$HOME/.axolotl/runtimes" /usr/lib/jvm /opt; do
    if [ -d "$base" ]; then
        found=$(find "$base" -maxdepth 4 \( -type f -o -type l \) -name java 2>/dev/null)
        candidates="$candidates
$found"
    fi
done

printf '%s\n' "$candidates" | awk 'NF' | while IFS= read -r bin; do
    real=$(readlink -f "$bin" 2>/dev/null || printf '%s' "$bin")
    [ -x "$real" ] || continue
    printf '===JAVA===%s\n' "$real"
    "$real" -version 2>&1 | head -n 4
done
printf '===AXL_JAVA_DETECT_DONE===\n'
"#;

pub(crate) async fn detect_java_runtimes(
    data: &Handle,
    node: &VpsNodeRecord,
) -> Result<Vec<VpsJavaRuntime>> {
    let session = get_or_connect_session(data, node).await?;
    let output = session
        .exec_bounded(DETECT_JAVA_SCRIPT, JAVA_DETECT_TIMEOUT)
        .await?;

    // Only replace cached runtimes when the probe completed cleanly (#27).
    let has_done_marker = output
        .stdout
        .lines()
        .any(|line| line.trim() == JAVA_DETECT_DONE_MARKER);
    if output.exit_code != 0 || !has_done_marker {
        return Err(ErrorKind::OtherError(format!(
            "Java runtime detection did not complete cleanly (exit {}): {}",
            output.exit_code,
            output.stderr.trim()
        ))
        .as_error());
    }

    let now = Utc::now().timestamp();
    let mut seen_paths = HashSet::new();
    let mut runtimes = Vec::new();

    let mut current_path: Option<String> = None;
    let mut version_lines: Vec<String> = Vec::new();

    let flush = |path: &str,
                 lines: &[String],
                 seen: &mut HashSet<String>,
                 out: &mut Vec<VpsJavaRuntime>| {
        if !seen.insert(path.to_string()) {
            return;
        }
        let joined = lines.join("\n");
        let Some((version, major)) = parse_java_version_output(&joined) else {
            return;
        };
        let vendor = detect_vendor(&joined);
        let managed = path.contains("/.axolotl/runtimes/");
        out.push(VpsJavaRuntime {
            id: Uuid::new_v4().to_string(),
            node_id: node.id.clone(),
            java_path: path.to_string(),
            version,
            major_version: major,
            vendor,
            arch: node.arch.clone(),
            managed_by_axolotl: managed,
            last_checked_at: now,
        });
    };

    for line in output.stdout.lines() {
        if let Some(path) = line.strip_prefix("===JAVA===") {
            if let Some(prev) = current_path.take() {
                flush(&prev, &version_lines, &mut seen_paths, &mut runtimes);
                version_lines.clear();
            }
            current_path = Some(path.trim().to_string());
        } else if current_path.is_some() {
            version_lines.push(line.to_string());
        }
    }
    if let Some(prev) = current_path.take() {
        flush(&prev, &version_lines, &mut seen_paths, &mut runtimes);
    }

    runtimes.sort_by(|a, b| {
        b.major_version
            .cmp(&a.major_version)
            .then_with(|| b.managed_by_axolotl.cmp(&a.managed_by_axolotl))
            .then_with(|| a.java_path.cmp(&b.java_path))
    });

    store::replace_node_runtimes(data, &node.id, &runtimes).await?;
    Ok(runtimes)
}

struct JavaArchive {
    url: String,
    sha256: String,
}

impl JavaArchive {
    fn new(url: String, checksum: &str) -> Result<Self> {
        validate_https_url(&url)?;
        let sha256 = parse_sha256(checksum).ok_or_else(|| {
            ErrorKind::InputError(
                "Missing or invalid publisher SHA-256 for JDK archive"
                    .to_string(),
            )
            .as_error()
        })?;
        Ok(Self { url, sha256 })
    }
}

fn parse_sha256(checksum: &str) -> Option<String> {
    let token = checksum.split_whitespace().next()?;
    let digest = token.strip_prefix("sha256:").unwrap_or(token);
    (digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| digest.to_ascii_lowercase())
}

fn validate_https_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).ok();
    if parsed.is_some_and(|url| {
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    }) {
        return Ok(());
    }
    Err(ErrorKind::InputError(
        "JDK download URL must use HTTPS without credentials".to_string(),
    )
    .as_error())
}

async fn java_metadata_client() -> Result<reqwest::Client> {
    configured_client().await
}

fn ensure_https_response(
    response: reqwest::Response,
) -> Result<reqwest::Response> {
    if response.url().scheme() != "https" {
        return Err(ErrorKind::InputError(
            "JDK metadata or checksum redirected to a non-HTTPS URL"
                .to_string(),
        )
        .as_error());
    }
    Ok(response)
}

fn java_metadata_error(error: reqwest::Error) -> crate::Error {
    ErrorKind::OtherError(format!(
        "Failed to retrieve JDK publisher metadata: {error}"
    ))
    .as_error()
}

async fn fetch_checksum(client: &reqwest::Client, url: &str) -> Result<String> {
    validate_https_url(url)?;
    let response = client
        .get(url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(java_metadata_error)?;
    let mut response = ensure_https_response(response)?
        .error_for_status()
        .map_err(java_metadata_error)?;
    let mut bytes = Vec::new();
    while let Some(chunk) =
        response.chunk().await.map_err(java_metadata_error)?
    {
        if bytes.len() + chunk.len() > 4096 {
            return Err(ErrorKind::InputError(
                "JDK checksum response is too large".to_string(),
            )
            .as_error());
        }
        bytes.extend_from_slice(&chunk);
    }
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(parse_sha256)
        .ok_or_else(|| {
            ErrorKind::InputError(
                "Publisher did not provide a valid JDK SHA-256 checksum"
                    .to_string(),
            )
            .as_error()
        })
}

#[derive(Deserialize)]
struct AzulPkg {
    package_uuid: Uuid,
    #[serde(default)]
    name: String,
}

fn azul_os_param(libc_raw: &str) -> &'static str {
    if libc_raw == "musl" {
        "linux-musl"
    } else {
        "linux-glibc"
    }
}

fn select_azul_package(
    packages: &[AzulPkg],
    is_musl: bool,
) -> Option<&AzulPkg> {
    packages.iter().find(|pkg| {
        let lower = pkg.name.to_ascii_lowercase();
        if lower.is_empty() {
            return false;
        }
        let pkg_is_musl = lower.contains("musl");
        !lower.contains("-crac-")
            && !lower.contains("-fx-")
            && pkg_is_musl == is_musl
    })
}

#[derive(Deserialize)]
struct AzulPkgDetails {
    download_url: String,
    sha256_hash: String,
}

#[derive(Deserialize)]
struct TemurinRelease {
    binary: TemurinBinary,
}

#[derive(Deserialize)]
struct TemurinBinary {
    package: TemurinPackage,
}

#[derive(Deserialize)]
struct TemurinPackage {
    link: String,
    checksum: String,
}

#[derive(Deserialize)]
struct GitHubRelease {
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

async fn github_java_archive(
    client: &reqwest::Client,
    assets: &[GitHubAsset],
    archive: &GitHubAsset,
) -> Result<JavaArchive> {
    if let Some(digest) = archive.digest.as_deref().and_then(parse_sha256) {
        return JavaArchive::new(archive.browser_download_url.clone(), &digest);
    }
    for suffix in [".sha256.txt", ".sha256", ".sha256sum.txt", ".sha256sum"] {
        let name = format!("{}{suffix}", archive.name);
        if let Some(checksum_asset) =
            assets.iter().find(|asset| asset.name == name)
        {
            let checksum =
                fetch_checksum(client, &checksum_asset.browser_download_url)
                    .await?;
            return JavaArchive::new(
                archive.browser_download_url.clone(),
                &checksum,
            );
        }
    }
    Err(ErrorKind::InputError(format!(
        "Publisher did not provide a SHA-256 checksum for {}",
        archive.name
    ))
    .as_error())
}

async fn fetch_github_release_assets(
    client: &reqwest::Client,
    repo: &str,
) -> Result<Vec<GitHubAsset>> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");

    let response = client
        .get(&url)
        .timeout(Duration::from_secs(20))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to query GitHub releases for {repo}: {e}"
            ))
            .as_error()
        })?;
    let release: GitHubRelease = ensure_https_response(response)?
        .error_for_status()
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "GitHub releases API returned error for {repo}: {e}"
            ))
            .as_error()
        })?
        .json()
        .await
        .map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to parse GitHub release metadata for {repo}: {e}"
            ))
            .as_error()
        })?;
    Ok(release.assets)
}

async fn resolve_publisher_archive(
    node: &VpsNodeRecord,
    req: &VpsJavaInstallRequest,
) -> Result<JavaArchive> {
    let client = java_metadata_client().await?;
    let arch_raw = node.arch.as_deref().unwrap_or("x86_64");
    let libc_raw = node.libc.as_deref().unwrap_or("glibc");
    let arch = match arch_raw {
        "aarch64" | "arm64" => "aarch64",
        _ => "x64",
    };

    match req.vendor {
        VpsJavaVendor::Temurin => {
            let os = if libc_raw == "musl" {
                "alpine-linux"
            } else {
                "linux"
            };
            let url = format!(
                "https://api.adoptium.net/v3/assets/latest/{}/hotspot?os={os}&architecture={arch}&image_type=jdk&vendor=eclipse",
                req.major_version
            );
            let response = client
                .get(url)
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(java_metadata_error)?;
            let releases: Vec<TemurinRelease> =
                ensure_https_response(response)?
                    .error_for_status()
                    .map_err(java_metadata_error)?
                    .json()
                    .await
                    .map_err(java_metadata_error)?;
            let release = releases.into_iter().next().ok_or_else(|| {
                ErrorKind::InputError(
                    "No Temurin JDK found for this VPS".to_string(),
                )
                .as_error()
            })?;
            let package = release.binary.package;
            JavaArchive::new(package.link, &package.checksum)
        }
        VpsJavaVendor::Zulu => {
            let is_musl = libc_raw == "musl";
            let os = azul_os_param(libc_raw);
            let meta_url = format!(
                "https://api.azul.com/metadata/v1/zulu/packages/?os={os}&arch={arch}&java_version={}&archive_type=tar.gz&javafx_bundled=false&java_package_type=jdk&crac_supported=false&release_status=ga&availability_types=CA&latest=true&page_size=20",
                req.major_version
            );
            let response = client
                .get(meta_url)
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(java_metadata_error)?;
            let packages: Vec<AzulPkg> = ensure_https_response(response)?
                .error_for_status()
                .map_err(java_metadata_error)?
                .json()
                .await
                .map_err(java_metadata_error)?;
            let summary =
                select_azul_package(&packages, is_musl).ok_or_else(|| {
                    ErrorKind::InputError(format!(
                        "No Azul Zulu JDK {} package found for {os}/{arch}",
                        req.major_version
                    ))
                    .as_error()
                })?;
            let url = format!(
                "https://api.azul.com/metadata/v1/zulu/packages/{}",
                summary.package_uuid
            );
            let detail_response = client
                .get(url)
                .timeout(Duration::from_secs(20))
                .send()
                .await
                .map_err(java_metadata_error)?;
            let details: AzulPkgDetails =
                ensure_https_response(detail_response)?
                    .error_for_status()
                    .map_err(java_metadata_error)?
                    .json()
                    .await
                    .map_err(java_metadata_error)?;
            JavaArchive::new(details.download_url, &details.sha256_hash)
        }
        VpsJavaVendor::Corretto => {
            let os = if libc_raw == "musl" {
                "alpine"
            } else {
                "linux"
            };
            let archive = format!(
                "amazon-corretto-{}-{arch}-{os}-jdk.tar.gz",
                req.major_version
            );
            let checksum = fetch_checksum(
                &client,
                &format!(
                    "https://corretto.aws/downloads/latest_sha256/{archive}"
                ),
            )
            .await?;
            JavaArchive::new(
                format!("https://corretto.aws/downloads/latest/{archive}"),
                &checksum,
            )
        }
        VpsJavaVendor::Graalvm => {
            if req.major_version < 17 {
                return Err(ErrorKind::InputError(
                    "Oracle GraalVM supports Java 17 and newer".to_string(),
                )
                .as_error());
            }
            if libc_raw == "musl" {
                return Err(ErrorKind::InputError(
                    "Oracle GraalVM official Linux builds require glibc (not musl/Alpine)"
                        .to_string(),
                )
                .as_error());
            }
            let url = format!(
                "https://download.oracle.com/graalvm/{}/latest/graalvm-jdk-{}_linux-{arch}_bin.tar.gz",
                req.major_version, req.major_version
            );
            let checksum =
                fetch_checksum(&client, &format!("{url}.sha256")).await?;
            JavaArchive::new(url, &checksum)
        }
        VpsJavaVendor::Dragonwell => {
            let repo =
                format!("dragonwell-project/dragonwell{}", req.major_version);
            let assets = fetch_github_release_assets(&client, &repo).await?;
            let is_musl = libc_raw == "musl";
            let target_tag = if is_musl {
                format!("{arch}_alpine-linux")
            } else {
                format!("{arch}_linux")
            };
            let picked = assets
                .iter()
                .find(|a| {
                    let n = a.name.to_ascii_lowercase();
                    n.ends_with(".tar.gz")
                        && !n.contains("debuginfo")
                        && !n.contains("testimage")
                        && n.contains(&target_tag)
                })
                .or_else(|| {
                    assets.iter().find(|a| {
                        let n = a.name.to_ascii_lowercase();
                        let asset_is_musl =
                            n.contains("alpine") || n.contains("musl");
                        n.ends_with(".tar.gz")
                            && !n.contains("debuginfo")
                            && !n.contains("testimage")
                            && n.contains(arch)
                            && n.contains("linux")
                            && asset_is_musl == is_musl
                    })
                });
            let archive = picked.ok_or_else(|| {
                ErrorKind::InputError(format!(
                    "No Alibaba Dragonwell {} tar.gz release found for {target_tag}", req.major_version
                )).as_error()
            })?;
            github_java_archive(&client, &assets, archive).await
        }
        VpsJavaVendor::Semeru => {
            if libc_raw == "musl" {
                return Err(ErrorKind::InputError(
                    "IBM Semeru OpenJ9 official Linux builds require glibc (not musl/Alpine)"
                        .to_string(),
                )
                .as_error());
            }
            let repo =
                format!("ibmruntimes/semeru{}-binaries", req.major_version);
            let assets = fetch_github_release_assets(&client, &repo).await?;
            let jdk_marker = format!("jdk_{arch}_linux");
            let picked = assets.iter().find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with(".tar.gz")
                    && !n.contains("debugimage")
                    && !n.contains("testimage")
                    && n.contains(&jdk_marker)
            });
            let archive = picked.ok_or_else(|| {
                ErrorKind::InputError(format!(
                    "No IBM Semeru JDK {} Linux tar.gz release found for {arch}", req.major_version
                )).as_error()
            })?;
            github_java_archive(&client, &assets, archive).await
        }
    }
}

async fn scrape_directory_tar_gz(
    index_url: &str,
    match_fn: impl Fn(&str) -> bool,
) -> Option<String> {
    validate_https_url(index_url).ok()?;
    let client = java_metadata_client().await.ok()?;
    let response = client
        .get(index_url)
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .ok()?;
    if response.url().scheme() != "https" {
        return None;
    }
    let html = response.error_for_status().ok()?.text().await.ok()?;
    let re = regex::Regex::new(r#"href="([^"]+\.tar\.gz)""#).ok()?;
    let mut matches: Vec<String> = re
        .captures_iter(&html)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str().to_string()))
        .filter(|href| match_fn(href))
        .collect();
    // Pick the lexicographically latest version when multiple builds exist.
    matches.sort();
    let chosen = matches.pop()?;
    if chosen.starts_with("http://") || chosen.starts_with("https://") {
        Some(chosen)
    } else {
        let base = index_url.trim_end_matches('/');
        let rel = chosen.trim_start_matches("./").trim_start_matches('/');
        Some(format!("{base}/{rel}"))
    }
}

/// Resolves an ordered list of candidate JDK tar.gz URLs according to the
/// configured `JdkDownloadSource` (`Official` vs `Injdk` domestic mirror aggregator).
/// Mirror candidates are attempted first and automatically fall back to official URLs.
async fn resolve_java_download_candidates(
    node: &VpsNodeRecord,
    req: &VpsJavaInstallRequest,
    source: JdkDownloadSource,
    official: String,
) -> Result<Vec<String>> {
    if let Some(mirror) = req.mirror_url.as_deref().map(str::trim)
        && !mirror.is_empty()
    {
        validate_https_url(mirror)?;
        return Ok(vec![mirror.to_string()]);
    }

    if source != JdkDownloadSource::Injdk {
        return Ok(vec![official]);
    }

    let arch_raw = node.arch.as_deref().unwrap_or("x86_64");
    let libc_raw = node.libc.as_deref().unwrap_or("glibc");
    let arch = match arch_raw {
        "aarch64" | "arm64" => "aarch64",
        _ => "x64",
    };

    let mut candidates = Vec::new();
    match req.vendor {
        VpsJavaVendor::Temurin => {
            let os = if libc_raw == "musl" {
                "alpine-linux"
            } else {
                "linux"
            };
            let tuna_dir = format!(
                "https://mirrors.tuna.tsinghua.edu.cn/Adoptium/{}/jdk/{arch}/{os}/",
                req.major_version
            );
            if let Some(mirror_url) =
                scrape_directory_tar_gz(&tuna_dir, |href| {
                    let lower = href.to_ascii_lowercase();
                    lower.contains("hotspot") && !lower.contains("debugimage")
                })
                .await
            {
                candidates.push(mirror_url);
            }
        }
        VpsJavaVendor::Zulu => {
            let injdk_dir = format!(
                "https://d10.injdk.cn/openjdk/zulu/{}/",
                req.major_version
            );
            let marker = if libc_raw == "musl" {
                format!("linux_musl_{arch}.tar.gz")
            } else {
                format!("linux_{arch}.tar.gz")
            };
            if let Some(mirror_url) =
                scrape_directory_tar_gz(&injdk_dir, |href| {
                    let lower = href.to_ascii_lowercase();
                    !lower.contains("-crac-")
                        && !lower.contains("-fx-")
                        && lower.contains("jdk")
                        && lower.ends_with(&marker)
                })
                .await
            {
                candidates.push(mirror_url);
            }
        }
        VpsJavaVendor::Graalvm => {
            let injdk_dir = "https://d10.injdk.cn/openjdk/graalvm/";
            let expected = format!(
                "graalvm-jdk-{}_linux-{arch}_bin.tar.gz",
                req.major_version
            );
            if let Some(mirror_url) =
                scrape_directory_tar_gz(injdk_dir, |href| {
                    href.to_ascii_lowercase().contains(&expected)
                })
                .await
            {
                candidates.push(mirror_url);
            }
        }
        VpsJavaVendor::Dragonwell | VpsJavaVendor::Semeru => {
            if official.starts_with("https://github.com/") {
                candidates.push(format!("https://ghfast.top/{official}"));
            }
        }
        VpsJavaVendor::Corretto => {}
    }

    candidates.retain(|url| validate_https_url(url).is_ok());
    candidates.push(official);
    Ok(candidates)
}

/// Installs an isolated JDK into `~/.axolotl/runtimes/<vendor>-<major>/`
/// without root privileges or modifying global environment variables.
pub(crate) async fn install_isolated_java(
    data: &Handle,
    node: &VpsNodeRecord,
    req: &VpsJavaInstallRequest,
) -> Result<VpsJavaRuntime> {
    if !(8..=30).contains(&req.major_version) {
        return Err(ErrorKind::InputError(
            "Java major version must be between 8 and 30".to_string(),
        )
        .as_error());
    }

    let emit_stage = |stage: &str,
                      downloaded_bytes: u64,
                      total_bytes: Option<u64>,
                      speed_bytes_per_sec: Option<u64>| {
        emit_java_progress(&VpsJavaInstallProgressEvent {
            node_id: node.id.clone(),
            vendor: req.vendor.as_str().to_string(),
            major_version: req.major_version,
            stage: stage.to_string(),
            downloaded_bytes,
            total_bytes,
            speed_bytes_per_sec,
        });
    };

    emit_stage("resolving", 0, None, None);

    let source = crate::api::settings::get()
        .await
        .map(|s| s.jdk_download_source)
        .unwrap_or_default();
    let session = get_or_connect_session(data, node).await?;

    let publisher = resolve_publisher_archive(node, req).await?;
    let dir_slug = format!(
        "{}-{}-{}",
        req.vendor.as_str(),
        req.major_version,
        publisher.sha256
    );
    let quoted_slug = shell_quote(&dir_slug)?;
    let official_size = probe_content_length(&publisher.url).await;
    if official_size.is_some_and(|size| size > MAX_JDK_ARCHIVE_BYTES) {
        return Err(ErrorKind::InputError(
            "JDK archive exceeds the download size limit".into(),
        )
        .as_error());
    }
    emit_stage("checking_space", 0, None, None);
    check_remote_java_space(
        &session,
        node,
        official_size.unwrap_or(MAX_JDK_ARCHIVE_BYTES),
        req.ignore_space_check_failure,
    )
    .await?;
    // Every URL, including a user-supplied mirror, must serve the publisher's archive.
    let candidates =
        resolve_java_download_candidates(node, req, source, publisher.url)
            .await?;
    let expected_sha256 = publisher.sha256;
    let staging_dir = format!(".staging-{dir_slug}-{}", Uuid::new_v4());

    tracing::info!(
        target: "theseus::vps::java",
        node_id = %node.id,
        vendor = req.vendor.as_str(),
        major = req.major_version,
        source = ?source,
        prefer_local_upload = req.prefer_local_upload,
        candidate_count = candidates.len(),
        "Installing isolated JDK into ~/.axolotl/runtimes"
    );

    if req.prefer_local_upload {
        upload_and_extract_java_via_sftp_candidates(
            &session,
            node,
            &candidates,
            &expected_sha256,
            &staging_dir,
            req.vendor.as_str(),
            req.major_version,
        )
        .await?;
    } else {
        // Attempt each candidate URL on the remote VPS (domestic mirror first when
        // INJDK mode is active, automatically falling back to official URL), then
        // fall back to local download + SFTP upload if all remote attempts fail.
        let mut remote_ok = false;
        for url in &candidates {
            let total_bytes = probe_content_length(url).await.or(official_size);
            if total_bytes.is_some_and(|size| size > MAX_JDK_ARCHIVE_BYTES) {
                continue;
            }
            emit_stage("downloading", 0, total_bytes, None);

            let quoted_url = shell_quote(url)?;
            let max_archive_bytes = MAX_JDK_ARCHIVE_BYTES;
            let file_size_blocks_512 = max_archive_bytes / 512;
            let file_size_blocks_1024 = max_archive_bytes / 1024;
            let remote_dl_script = format!(
                r#"
set -e
RUNTIME_ROOT="$HOME/.axolotl/runtimes"
STAGING="$RUNTIME_ROOT/{staging_dir}"
DL_OK=0
trap 'if [ "$DL_OK" != 1 ]; then rm -rf "$STAGING"; fi' 0
mkdir -p "$STAGING"
ARCHIVE="$STAGING/jdk.tar.gz"
EXPECTED_SHA256='{expected_sha256}'
rm -f "$ARCHIVE"
(
    # Linux shells use either 512- or 1024-byte units for ulimit -f.
    # Read the effective limit in bytes before starting the downloader.
    ulimit -Sf {file_size_blocks_512} 2>/dev/null || true
    limit=$(awk '/^Max file size/ {{ print $4; exit }}' /proc/self/limits)
    if [ "$limit" = unlimited ] || [ "$limit" -gt {max_archive_bytes} ] 2>/dev/null; then
        ulimit -Sf {file_size_blocks_1024} || exit 43
    fi
    limit=$(awk '/^Max file size/ {{ print $4; exit }}' /proc/self/limits)
    [ "$limit" -le {max_archive_bytes} ] 2>/dev/null || exit 43
    if command -v curl >/dev/null 2>&1; then
        exec curl -fsSL --proto '=https' --proto-redir '=https' --max-filesize {max_archive_bytes} --retry 2 --connect-timeout 15 -o "$ARCHIVE" {url}
    elif command -v wget >/dev/null 2>&1 && wget --help 2>&1 | grep -q -- --https-only; then
        exec wget --https-only --max-redirect=10 -q -O "$ARCHIVE" {url}
    else
        echo "NO_DOWNLOADER" >&2
        exit 42
    fi
) &
DL_PID=$!
while kill -0 "$DL_PID" 2>/dev/null; do
    if [ -f "$ARCHIVE" ]; then
        SZ=$(stat -c%s "$ARCHIVE" 2>/dev/null || wc -c < "$ARCHIVE" 2>/dev/null || echo 0)
        printf 'PROGRESS=%s\n' "$SZ"
    fi
    sleep 0.4
done
if ! wait "$DL_PID"; then
    rm -f "$ARCHIVE"
    exit 43
fi
SZ=$(stat -c%s "$ARCHIVE" 2>/dev/null || wc -c < "$ARCHIVE" 2>/dev/null || echo 0)
if [ "$SZ" -gt {max_archive_bytes} ]; then
    rm -f "$ARCHIVE"
    exit 43
fi
{VERIFY_JDK_ARCHIVE}
DL_OK=1
printf 'PROGRESS=%s\n' "$SZ"
"#,
                url = quoted_url
            );

            let mut last_bytes: u64 = 0;
            let mut last_tick = Instant::now();
            let node_id_str = node.id.clone();
            let vendor_str = req.vendor.as_str().to_string();
            let major = req.major_version;

            if let Ok(dl_out) = session
                .exec_streaming(
                    &remote_dl_script,
                    JAVA_INSTALL_TIMEOUT,
                    |line| {
                        if let Some(raw_sz) = line.strip_prefix("PROGRESS=")
                            && let Ok(bytes) = raw_sz.trim().parse::<u64>()
                        {
                            let elapsed = last_tick.elapsed().as_secs_f64();
                            let speed =
                                if elapsed >= 0.15 && bytes >= last_bytes {
                                    Some(
                                        ((bytes - last_bytes) as f64 / elapsed)
                                            as u64,
                                    )
                                } else {
                                    None
                                };
                            last_bytes = bytes;
                            last_tick = Instant::now();
                            emit_java_progress(&VpsJavaInstallProgressEvent {
                                node_id: node_id_str.clone(),
                                vendor: vendor_str.clone(),
                                major_version: major,
                                stage: "downloading".to_string(),
                                downloaded_bytes: bytes,
                                total_bytes,
                                speed_bytes_per_sec: speed,
                            });
                        }
                        std::future::ready(())
                    },
                    std::future::pending(),
                )
                .await
                && dl_out.exit_code == 0
            {
                tracing::info!(
                    target: "theseus::vps::java",
                    node_id = %node.id,
                    vendor = req.vendor.as_str(),
                    major = req.major_version,
                    "Downloaded JDK archive directly on remote host"
                );
                remote_ok = true;
                break;
            }
            tracing::warn!(
                target: "theseus::vps::java",
                node_id = %node.id,
                vendor = req.vendor.as_str(),
                major = req.major_version,
                "Remote JDK download candidate failed, trying next fallback"
            );
        }
        if !remote_ok {
            tracing::info!(
                target: "theseus::vps::java",
                node_id = %node.id,
                vendor = req.vendor.as_str(),
                major = req.major_version,
                "Falling back to local JDK download + SFTP upload"
            );
            upload_and_extract_java_via_sftp_candidates(
                &session,
                node,
                &candidates,
                &expected_sha256,
                &staging_dir,
                req.vendor.as_str(),
                req.major_version,
            )
            .await?;
        }
    }

    emit_stage("extracting", 0, None, None);

    // Finish extraction and verify Java before publishing this build's directory.
    let major = req.major_version;
    let extract_script = format!(
        r#"
set -e
RUNTIME_ROOT="$HOME/.axolotl/runtimes"
SLUG={quoted_slug}
STAGING="$RUNTIME_ROOT/{staging_dir}"
TARGET="$RUNTIME_ROOT/$SLUG"
ARCHIVE="$STAGING/jdk.tar.gz"
EXPECTED_SHA256='{expected_sha256}'
trap 'rm -rf "$STAGING"' 0

{VERIFY_JDK_ARCHIVE}
if ! command -v tar >/dev/null 2>&1; then
    echo "NO_TAR_TOOL" >&2
    exit 59
fi
if tar -tzf "$ARCHIVE" | grep -Eq '(^/|^\.\./|/\.\./|/\.\.$)'; then
    echo "ARCHIVE_PATH_TRAVERSAL" >&2
    exit 55
fi

EXTRACTED="$STAGING/extracted"
mkdir "$EXTRACTED"
tar -xzf "$ARCHIVE" -C "$EXTRACTED" --strip-components=1

JAVA_BIN="$EXTRACTED/bin/java"
if [ ! -x "$JAVA_BIN" ]; then
    JAVA_BIN=$(find "$EXTRACTED" -maxdepth 3 \( -type f -o -type l \) -name java 2>/dev/null | while IFS= read -r p; do
        if [ -x "$p" ]; then
            printf '%s\n' "$p"
            break
        fi
    done)
fi
[ -x "$JAVA_BIN" ] || {{ echo "JAVA_BIN_NOT_FOUND" >&2; exit 56; }}
JAVA_RC=0
VERSION=$("$JAVA_BIN" -version 2>&1) || JAVA_RC=$?
if [ "$JAVA_RC" -ne 0 ]; then
    printf 'JAVA_EXEC_FAILED (exit %s): %s\n' "$JAVA_RC" "$VERSION" >&2
    if command -v ldd >/dev/null 2>&1; then
        MISSING_LIBS=$(ldd "$JAVA_BIN" 2>&1 | grep -iE 'not found|No such file' || true)
        if [ -n "$MISSING_LIBS" ]; then
            printf 'MISSING_LIBS: %s\n' "$MISSING_LIBS" >&2
        fi
    fi
    exit 58
fi
if ! printf '%s\n' "$VERSION" | awk -F '"' -v expected={major} '
    /version "/ && $2 != "" {{
        split($2, parts, /[.+-]/)
        major = parts[1] == 1 ? parts[2] : parts[1]
        exit (major == expected) ? 0 : 1
    }}
    END {{ if (NR == 0 || major == "") exit 1 }}
'; then
    echo "JAVA_VERSION_MISMATCH" >&2
    exit 57
fi
JAVA_RELATIVE="${{JAVA_BIN#"$EXTRACTED"/}}"
if [ -L "$TARGET" ] || {{ [ -e "$TARGET" ] && [ ! -d "$TARGET" ]; }}; then
    echo "INVALID_RUNTIME_TARGET" >&2
    exit 56
fi
if [ ! -d "$TARGET" ]; then
    # A concurrent installer of identical content may publish first.
    # Use a POSIX mkdir lock (Alpine/BusyBox lacks GNU `mv -T`) so `mv` never
    # nests `$EXTRACTED` inside an existing `$TARGET`.
    LOCK_DIR="$TARGET.axl-lock"
    OWN_LOCK=0
    i=0
    while [ "$i" -lt 30 ] && [ ! -d "$TARGET" ]; do
        if mkdir "$LOCK_DIR" 2>/dev/null; then
            OWN_LOCK=1
            trap 'rm -rf "$STAGING"; [ "$OWN_LOCK" -eq 1 ] && rmdir "$LOCK_DIR" 2>/dev/null || true' 0
            if [ ! -e "$TARGET" ]; then
                mv -- "$EXTRACTED" "$TARGET"
            fi
            rmdir "$LOCK_DIR" 2>/dev/null || true
            OWN_LOCK=0
            break
        fi
        sleep 0.1 2>/dev/null || sleep 1
        i=$((i + 1))
    done
fi
[ -x "$TARGET/$JAVA_RELATIVE" ]
readlink -f "$TARGET/$JAVA_RELATIVE"
"#
    );

    let extract_out = session
        .exec_bounded(&extract_script, JAVA_INSTALL_TIMEOUT)
        .await?;
    if extract_out.exit_code != 0 {
        let stderr_trimmed = extract_out.stderr.trim();
        let detail = if !stderr_trimmed.is_empty() {
            stderr_trimmed
        } else {
            extract_out.stdout.trim()
        };
        return Err(ErrorKind::OtherError(format!(
            "Failed to extract isolated Java runtime (exit {}): {}",
            extract_out.exit_code, detail
        ))
        .as_error());
    }

    let installed_path = extract_out.stdout.trim().to_string();
    let runtimes = detect_java_runtimes(data, node).await?;
    let verified = runtimes
        .into_iter()
        .find(|rt| {
            rt.java_path == installed_path
                && rt.major_version == req.major_version
        })
        .ok_or_else(|| {
            emit_stage("failed", 0, None, None);
            ErrorKind::OtherError(
                "Java extracted but could not be verified via `java -version`"
                    .to_string(),
            )
            .as_error()
        })?;
    emit_stage("done", 1, Some(1), None);
    Ok(verified)
}

const MAX_DIAGNOSTIC_STDERR_CHARS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiskSpaceCheckReason {
    MkdirFailed,
    DfFailed,
    ParseFailed,
}

impl DiskSpaceCheckReason {
    fn code(self) -> &'static str {
        match self {
            Self::MkdirFailed => "MKDIR_FAILED",
            Self::DfFailed => "DF_FAILED",
            Self::ParseFailed => "PARSE_FAILED",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::MkdirFailed => {
                "Failed to create ~/.axolotl/runtimes directory on the VPS"
            }
            Self::DfFailed => {
                "Failed to execute df on ~/.axolotl/runtimes on the VPS"
            }
            Self::ParseFailed => {
                "Failed to parse available disk space from df output"
            }
        }
    }
}

fn parse_free_kib_marker(stdout: &str) -> Option<u64> {
    stdout.lines().rev().find_map(|line| {
        let raw = line.trim().strip_prefix("AXL_FREE_KIB=")?;
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        raw.parse::<u64>().ok()
    })
}

fn parse_space_error_reason(
    stdout: &str,
    exit_code: u32,
) -> DiskSpaceCheckReason {
    for line in stdout.lines().rev() {
        if let Some(code) = line.trim().strip_prefix("AXL_SPACE_ERR=") {
            return match code {
                "MKDIR_FAILED" => DiskSpaceCheckReason::MkdirFailed,
                "DF_FAILED" => DiskSpaceCheckReason::DfFailed,
                _ => DiskSpaceCheckReason::ParseFailed,
            };
        }
    }
    match exit_code {
        61 => DiskSpaceCheckReason::MkdirFailed,
        62 => DiskSpaceCheckReason::DfFailed,
        _ => DiskSpaceCheckReason::ParseFailed,
    }
}

fn sanitize_diagnostic_stderr(stderr: &str, node: &VpsNodeRecord) -> String {
    let redacted = redact_sensitive_text(
        stderr,
        &[node.host.as_str()],
        &[node.username.as_str()],
    );
    let compact: String =
        redacted.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let truncated: String =
        chars.by_ref().take(MAX_DIAGNOSTIC_STDERR_CHARS).collect();
    if chars.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

async fn check_remote_java_space(
    session: &VpsSession,
    node: &VpsNodeRecord,
    archive_bytes: u64,
    ignore_space_check_failure: bool,
) -> Result<()> {
    let minimum_kib = required_kib_for_java_archive(archive_bytes);
    let check_script = r#"
RUNTIME_ROOT="$HOME/.axolotl/runtimes"
if ! mkdir -p "$RUNTIME_ROOT"; then
    printf 'AXL_SPACE_ERR=MKDIR_FAILED\n'
    exit 61
fi
DF_OUT=$(LC_ALL=C df -Pk "$RUNTIME_ROOT") || {
    printf 'AXL_SPACE_ERR=DF_FAILED\n'
    exit 62
}
FREE_KIB=$(printf '%s\n' "$DF_OUT" | awk 'NR == 2 { if (NF >= 4) print $4; else if (getline > 0 && NF >= 3) print $3 }')
case "$FREE_KIB" in
    ''|*[!0-9]*)
        printf 'AXL_SPACE_ERR=PARSE_FAILED\n'
        exit 63
        ;;
esac
printf 'AXL_FREE_KIB=%s\n' "$FREE_KIB"
"#;

    let output = match session
        .exec_bounded(check_script, Duration::from_secs(10))
        .await
    {
        Ok(out) => out,
        Err(err) => {
            tracing::warn!(
                target: "theseus::vps::java",
                node_id = %node.id,
                reason = DiskSpaceCheckReason::DfFailed.code(),
                error = %err,
                "VPS JDK disk space check command transport failed"
            );
            if ignore_space_check_failure {
                tracing::warn!(
                    target: "theseus::vps::java",
                    node_id = %node.id,
                    "Continuing JDK installation after user bypassed failed disk space check"
                );
                return Ok(());
            }
            return Err(ErrorKind::OtherError(format!(
                "VPS_DISK_SPACE_CHECK_FAILED:{}: {}",
                DiskSpaceCheckReason::DfFailed.code(),
                DiskSpaceCheckReason::DfFailed.message()
            ))
            .as_error());
        }
    };

    let free_kib = if output.exit_code == 0 {
        parse_free_kib_marker(&output.stdout)
    } else {
        None
    };

    let Some(free_kib) = free_kib else {
        let reason = parse_space_error_reason(&output.stdout, output.exit_code);
        let safe_stderr = sanitize_diagnostic_stderr(&output.stderr, node);
        tracing::warn!(
            target: "theseus::vps::java",
            node_id = %node.id,
            reason = reason.code(),
            exit_code = output.exit_code,
            stderr = %safe_stderr,
            "VPS JDK disk space check failed"
        );
        if ignore_space_check_failure {
            tracing::warn!(
                target: "theseus::vps::java",
                node_id = %node.id,
                reason = reason.code(),
                "Continuing JDK installation after user bypassed failed disk space check"
            );
            return Ok(());
        }
        return Err(ErrorKind::OtherError(format!(
            "VPS_DISK_SPACE_CHECK_FAILED:{}: {}",
            reason.code(),
            reason.message()
        ))
        .as_error());
    };

    if free_kib < minimum_kib {
        let available_mib = free_kib / 1024;
        let required_mib = minimum_kib.div_ceil(1024);
        tracing::warn!(
            target: "theseus::vps::java",
            node_id = %node.id,
            reason = "INSUFFICIENT_SPACE",
            available_mib,
            required_mib,
            "VPS has insufficient disk space for isolated JDK installation"
        );
        return Err(ErrorKind::InputError(format!(
            "VPS_DISK_SPACE_INSUFFICIENT:{available_mib}:{required_mib}: Insufficient VPS disk space for the JDK: {available_mib} MiB available, approximately {required_mib} MiB required"
        ))
        .as_error());
    }
    Ok(())
}

const STAGING_ARCHIVE_MARKER: &str = "AXL_STAGING_ARCHIVE=";

fn parse_staging_archive_marker(stdout: &str) -> Option<&str> {
    stdout.lines().rev().find_map(|line| {
        let value = line.trim().strip_prefix(STAGING_ARCHIVE_MARKER)?.trim();
        (!value.is_empty()).then_some(value)
    })
}

async fn upload_and_extract_java_via_sftp_candidates(
    session: &VpsSession,
    node: &VpsNodeRecord,
    candidates: &[String],
    expected_sha256: &str,
    staging_dir: &str,
    vendor: &str,
    major_version: u32,
) -> Result<()> {
    let Some((primary, rest)) = candidates.split_first() else {
        return Err(ErrorKind::OtherError(
            "No JDK download candidates available".to_string(),
        )
        .as_error());
    };
    for url in candidates {
        validate_https_url(url)?;
    }

    let state = State::get().await?;
    let staging_root = state.directories.caches_dir().join("vps-staging");
    crate::util::io::create_dir_all(&staging_root).await?;
    let local_archive = staging_root.join(format!("{staging_dir}.tar.gz"));

    let request = DownloadRequest::new(primary.clone(), ResourceClass::Java)
        .with_candidate_urls(rest.iter().cloned())
        .with_integrity(Integrity {
            sha256: Some(expected_sha256.to_string()),
            ..Integrity::default()
        })
        .with_large_file_download_policy();

    let mut last_emit = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    let mut last_bytes: u64 = 0;
    let progress_node_id = node.id.clone();
    let progress_vendor = vendor.to_string();
    let mut progress: Box<FetchProgressFn<'_>> = Box::new(
        move |downloaded,
              total|
              -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
            let elapsed = last_emit.elapsed().as_secs_f64();
            let should_emit =
                elapsed >= 0.25 || (total > 0 && downloaded >= total);
            let event = if should_emit {
                let speed = if elapsed > 0.01 && downloaded >= last_bytes {
                    Some(((downloaded - last_bytes) as f64 / elapsed) as u64)
                } else {
                    None
                };
                last_bytes = downloaded;
                last_emit = Instant::now();
                Some(VpsJavaInstallProgressEvent {
                    node_id: progress_node_id.clone(),
                    vendor: progress_vendor.clone(),
                    major_version,
                    stage: "downloading".to_string(),
                    downloaded_bytes: downloaded,
                    total_bytes: (total > 0).then_some(total),
                    speed_bytes_per_sec: speed,
                })
            } else {
                None
            };
            Box::pin(async move {
                if let Some(ev) = event {
                    emit_java_progress(&ev);
                }
                Ok(())
            })
        },
    );

    let transfer_result = async {
        download_to_path(
            request,
            &local_archive,
            &state.download_semaphore,
            Some(progress.as_mut()),
        )
        .await?;

        let upload_total = tokio::fs::metadata(&local_archive)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?
            .len();
        if upload_total > MAX_JDK_ARCHIVE_BYTES {
            return Err(ErrorKind::InputError(
                "JDK archive exceeds the download size limit".into(),
            )
            .as_error());
        }

        let prep = session
            .exec_bounded(
                &format!(
                    "mkdir -p \"$HOME/.axolotl/runtimes/{staging_dir}\" && printf '{STAGING_ARCHIVE_MARKER}%s\\n' \"$HOME/.axolotl/runtimes/{staging_dir}/jdk.tar.gz\""
                ),
                Duration::from_secs(10),
            )
            .await?;
        let remote_archive = if prep.exit_code == 0 {
            parse_staging_archive_marker(&prep.stdout)
        } else {
            None
        };
        let Some(remote_archive) = remote_archive else {
            let safe_stderr = sanitize_diagnostic_stderr(&prep.stderr, node);
            tracing::warn!(
                target: "theseus::vps::java",
                node_id = %node.id,
                exit_code = prep.exit_code,
                stderr = %safe_stderr,
                "Failed to prepare JDK upload staging directory"
            );
            let detail = if safe_stderr.is_empty() {
                format!(
                    "Failed to prepare JDK upload staging (exit {})",
                    prep.exit_code
                )
            } else {
                format!(
                    "Failed to prepare JDK upload staging (exit {}): {safe_stderr}",
                    prep.exit_code
                )
            };
            return Err(ErrorKind::OtherError(detail).as_error());
        };

        let mut local_file = tokio::fs::File::open(&local_archive)
            .await
            .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
        let sftp = session.open_sftp().await?;
        let mut remote_file = sftp.create(remote_archive).await.map_err(|e| {
            ErrorKind::OtherError(format!(
                "Failed to open remote staging archive via SFTP: {e}"
            ))
            .as_error()
        })?;

        let mut buf = vec![0_u8; 64 * 1024];
        let mut uploaded: u64 = 0;
        let mut last_up_emit = Instant::now();
        let mut last_up_bytes: u64 = 0;
        loop {
            let n = local_file
                .read(&mut buf)
                .await
                .map_err(|e| ErrorKind::OtherError(e.to_string()).as_error())?;
            if n == 0 {
                break;
            }
            remote_file.write_all(&buf[..n]).await.map_err(|e| {
                ErrorKind::OtherError(format!(
                    "Failed uploading Java archive via SFTP: {e}"
                ))
                .as_error()
            })?;
            uploaded += n as u64;
            let elapsed = last_up_emit.elapsed().as_secs_f64();
            if elapsed >= 0.25 || uploaded == upload_total {
                let speed = ((uploaded.saturating_sub(last_up_bytes)) as f64
                    / elapsed.max(0.05)) as u64;
                last_up_bytes = uploaded;
                last_up_emit = Instant::now();
                emit_java_progress(&VpsJavaInstallProgressEvent {
                    node_id: node.id.clone(),
                    vendor: vendor.to_string(),
                    major_version,
                    stage: "uploading".to_string(),
                    downloaded_bytes: uploaded,
                    total_bytes: Some(upload_total),
                    speed_bytes_per_sec: Some(speed),
                });
            }
        }
        remote_file.shutdown().await.map_err(|e| {
            ErrorKind::OtherError(format!("Failed closing remote SFTP file: {e}"))
                .as_error()
        })?;
        Ok(())
    }
    .await;

    let _ = tokio::fs::remove_file(&local_archive).await;
    if transfer_result.is_err() {
        let _ = session
            .exec_bounded(
                &format!("rm -rf \"$HOME/.axolotl/runtimes/{staging_dir}\""),
                Duration::from_secs(10),
            )
            .await;
    }
    transfer_result
}

pub(crate) fn parse_java_version_output(raw: &str) -> Option<(String, u32)> {
    let version_line = raw
        .lines()
        .find(|line| line.to_ascii_lowercase().contains("version \""))
        .unwrap_or(raw);
    let quote_start = version_line.find('"')?;
    let rest = &version_line[quote_start + 1..];
    let quote_end = rest.find('"')?;
    let version = rest[..quote_end].trim().to_string();
    let major = if let Some(after_1) = version.strip_prefix("1.") {
        after_1.split('.').next()?.parse::<u32>().ok()?
    } else {
        version
            .split(['.', '-', '_', '+'])
            .next()?
            .parse::<u32>()
            .ok()?
    };
    Some((version, major))
}

fn detect_vendor(raw: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("dragonwell") || lower.contains("alibaba") {
        Some("Alibaba Dragonwell".to_string())
    } else if lower.contains("semeru") || lower.contains("openj9") {
        Some("IBM Semeru (OpenJ9)".to_string())
    } else if lower.contains("temurin") || lower.contains("adoptium") {
        Some("Eclipse Temurin".to_string())
    } else if lower.contains("zulu") {
        Some("Azul Zulu".to_string())
    } else if lower.contains("corretto") {
        Some("Amazon Corretto".to_string())
    } else if lower.contains("graalvm") {
        Some("Oracle GraalVM".to_string())
    } else if lower.contains("openjdk") {
        Some("OpenJDK".to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_marked_free_kib_ignoring_motd_banner() {
        let stdout = "Welcome to Ubuntu 24.04 LTS!\nLast login: Fri Dec 11\nAXL_FREE_KIB=12345678\n";
        assert_eq!(parse_free_kib_marker(stdout), Some(12_345_678));
    }

    #[test]
    fn rejects_non_integer_or_negative_free_kib_marker() {
        assert_eq!(parse_free_kib_marker("AXL_FREE_KIB=-100\n"), None);
        assert_eq!(parse_free_kib_marker("AXL_FREE_KIB=abc\n"), None);
        assert_eq!(parse_free_kib_marker("AXL_FREE_KIB=\n"), None);
        assert_eq!(parse_free_kib_marker("12345678\n"), None);
    }

    #[test]
    fn classifies_space_check_failure_reasons() {
        assert_eq!(
            parse_space_error_reason(
                "banner\nAXL_SPACE_ERR=MKDIR_FAILED\n",
                61
            ),
            DiskSpaceCheckReason::MkdirFailed
        );
        assert_eq!(
            parse_space_error_reason("AXL_SPACE_ERR=DF_FAILED\n", 62),
            DiskSpaceCheckReason::DfFailed
        );
        assert_eq!(
            parse_space_error_reason("AXL_SPACE_ERR=PARSE_FAILED\n", 63),
            DiskSpaceCheckReason::ParseFailed
        );
    }

    #[test]
    fn sanitizes_and_truncates_diagnostic_stderr() {
        let node = VpsNodeRecord {
            id: "n1".into(),
            name: "n1".into(),
            host: "203.0.113.42".into(),
            port: 22,
            username: "axolotl-manage".into(),
            auth_kind: crate::api::vps::VpsAuthKind::SshAgent,
            credential_ref: None,
            has_passphrase: false,
            public_key_openssh: None,
            arch: None,
            libc: None,
            os_pretty_name: None,
            keepalive_backend: crate::api::vps::VpsKeepaliveBackend::None,
            created_at: 0,
            updated_at: 0,
        };
        let long_err = format!(
            "df: /home/axolotl-manage/.axolotl/runtimes on 203.0.113.42: {}",
            "x".repeat(400)
        );
        let cleaned = sanitize_diagnostic_stderr(&long_err, &node);
        assert!(!cleaned.contains("203.0.113.42"));
        assert!(!cleaned.contains("axolotl-manage"));
        assert!(cleaned.len() <= MAX_DIAGNOSTIC_STDERR_CHARS + 3);
        assert!(cleaned.ends_with("..."));
    }

    #[test]
    fn parses_marked_staging_archive_ignoring_motd_banner() {
        let stdout = "Welcome to Ubuntu!\nAXL_STAGING_ARCHIVE=/home/mc/.axolotl/runtimes/.staging-1/jdk.tar.gz\n";
        assert_eq!(
            parse_staging_archive_marker(stdout),
            Some("/home/mc/.axolotl/runtimes/.staging-1/jdk.tar.gz")
        );
        assert_eq!(
            parse_staging_archive_marker("AXL_STAGING_ARCHIVE=\n"),
            None
        );
        assert_eq!(parse_staging_archive_marker("/tmp/no-marker\n"), None);
    }

    #[test]
    fn parses_head_content_length_and_computes_three_times_space_kib() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::CONTENT_LENGTH,
            reqwest::header::HeaderValue::from_static("104857600"),
        );
        let parsed = parse_content_length_header(&headers).unwrap();
        assert_eq!(parsed, 100 * 1024 * 1024);
        assert_eq!(required_kib_for_java_archive(parsed), 307_200);
        // Unknown/zero archive size falls back conservatively instead of 0 KiB.
        assert!(required_kib_for_java_archive(0) >= 3 * 512 * 1024);

        let mut zero_headers = reqwest::header::HeaderMap::new();
        zero_headers.insert(
            reqwest::header::CONTENT_LENGTH,
            reqwest::header::HeaderValue::from_static("0"),
        );
        assert_eq!(parse_content_length_header(&zero_headers), None);
    }

    #[test]
    fn detect_java_script_contains_completion_sentinel() {
        assert!(DETECT_JAVA_SCRIPT.contains(JAVA_DETECT_DONE_MARKER));
    }

    #[test]
    fn azul_package_selection_distinguishes_glibc_musl_and_skips_crac() {
        assert_eq!(azul_os_param("glibc"), "linux-glibc");
        assert_eq!(azul_os_param("musl"), "linux-musl");

        let crac_musl = Uuid::new_v4();
        let crac_glibc = Uuid::new_v4();
        let std_glibc = Uuid::new_v4();
        let std_musl = Uuid::new_v4();
        let packages = vec![
            AzulPkg {
                package_uuid: crac_musl,
                name:
                    "zulu17.70.203-ca-crac-jdk17.0.21.1.1-linux_musl_x64.tar.gz"
                        .into(),
            },
            AzulPkg {
                package_uuid: crac_glibc,
                name: "zulu17.70.203-ca-crac-jdk17.0.21.1.1-linux_x64.tar.gz"
                    .into(),
            },
            AzulPkg {
                package_uuid: std_glibc,
                name: "zulu17.70.201-ca-jdk17.0.21.1-linux_x64.tar.gz".into(),
            },
            AzulPkg {
                package_uuid: std_musl,
                name: "zulu17.70.201-ca-jdk17.0.21.1-linux_musl_x64.tar.gz"
                    .into(),
            },
        ];

        assert_eq!(
            select_azul_package(&packages, false).map(|p| p.package_uuid),
            Some(std_glibc)
        );
        assert_eq!(
            select_azul_package(&packages, true).map(|p| p.package_uuid),
            Some(std_musl)
        );
    }
}
