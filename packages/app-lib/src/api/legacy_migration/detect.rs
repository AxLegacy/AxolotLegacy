// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

//! Detection of the upstream Axolotl Launcher (v1) installation & data
//! directory, running process checks, and disk space queries.
//!
//! This module is the sole location in `legacy_migration` that names the
//! upstream `red.ghs.axolotl` identifier and `Software\ghs\Axolotl Launcher`
//! registry keys so brand-guard isolation stays tightly scoped.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use sysinfo::{Disks, ProcessRefreshKind, ProcessesToUpdate, System};

use super::types::LegacySourceDetection;
use crate::state::installer_settings;

/// Upstream official Axolotl Launcher v1 bundle / data directory identifier.
pub(crate) const UPSTREAM_APP_IDENTIFIER: &str = "red.ghs.axolotl";

/// Upstream portable data folder name next to `Axolotl Launcher.exe`.
pub(crate) const UPSTREAM_PORTABLE_DIR_NAME: &str = ".Axolotl";

/// Upstream main executable filename (used to distinguish install folders from
/// data folders and to reject Axolotl Legacy binaries).
pub(crate) const UPSTREAM_MAIN_BINARY_NAME: &str = "Axolotl Launcher.exe";

/// Hints collected from OS installation metadata (e.g. Windows Registry)
/// without touching the filesystem.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct UpstreamRegistryHints {
    pub install_dirs: Vec<PathBuf>,
    pub pending_resource_dir: Option<PathBuf>,
}

/// Discovers the first existing upstream installation directory from the OS
/// registry (Windows) if installed.
pub(crate) async fn detect_upstream_install_dir() -> Option<PathBuf> {
    let hints = discover_upstream_registry_hints();
    for dir in hints.install_dirs {
        if tokio::fs::metadata(&dir)
            .await
            .is_ok_and(|meta| meta.is_dir())
        {
            return Some(dir);
        }
    }
    None
}

/// Returns the best matching upstream data directory on this platform.
///
/// On Windows, queries the Windows Registry first to discover where upstream
/// Axolotl Launcher is actually installed (portable `.Axolotl`, custom drive,
/// sibling `AppData\Roaming\red.ghs.axolotl`, `PendingResourceDirectory`)
/// rather than blindly assuming a fixed directory on `C:`.
pub(crate) async fn default_upstream_data_dir() -> Option<PathBuf> {
    let hints = discover_upstream_registry_hints();
    let mut existing_install_dirs = Vec::new();
    for dir in &hints.install_dirs {
        if tokio::fs::metadata(dir)
            .await
            .is_ok_and(|meta| meta.is_dir())
        {
            existing_install_dirs.push(dir.clone());
        }
    }

    let roaming_data_dir =
        dirs::data_dir().map(|dir| dir.join(UPSTREAM_APP_IDENTIFIER));
    let candidates = build_upstream_data_candidates(
        &existing_install_dirs,
        hints.pending_resource_dir.as_deref(),
        roaming_data_dir.as_deref(),
    );

    for candidate in candidates {
        if tokio::fs::metadata(&candidate)
            .await
            .is_ok_and(|meta| meta.is_dir())
            && is_plausible_upstream_dir(&candidate).await
        {
            return Some(candidate);
        }
    }

    None
}

/// Returns the standard platform settings directory for upstream Axolotl
/// Launcher (`%APPDATA%\red.ghs.axolotl` on Windows, Application Support on
/// macOS, XDG data dir on Linux) if it exists and contains plausible data.
pub(crate) async fn standard_upstream_settings_dir() -> Option<PathBuf> {
    let candidate = dirs::data_dir()?.join(UPSTREAM_APP_IDENTIFIER);
    if tokio::fs::metadata(&candidate)
        .await
        .is_ok_and(|meta| meta.is_dir())
        && is_plausible_upstream_dir(&candidate).await
    {
        Some(candidate)
    } else {
        None
    }
}

/// Returns pending resource directory hint from upstream registry, if any.
pub(crate) fn upstream_pending_resource_dir_hint() -> Option<PathBuf> {
    discover_upstream_registry_hints().pending_resource_dir
}

/// Builds deduplicated upstream data directory candidates in priority order:
/// 1. `<install_dir>\.Axolotl` (portable data inside registry-discovered install)
/// 2. `<install_dir>` itself (self-contained custom layout)
/// 3. Standard platform settings dir (`dirs::data_dir()/red.ghs.axolotl`, which
///    also carries `bootstrap.json` pointing to any custom content drive)
/// 4. Sibling `AppData\Roaming\red.ghs.axolotl` derived from `<install_dir>`
///    (when installed under `<drive>:\Users\<name>\AppData\Local\...`)
/// 5. Upstream `PendingResourceDirectory` registry hint
pub(crate) fn build_upstream_data_candidates(
    install_dirs: &[PathBuf],
    pending_resource_dir: Option<&Path>,
    roaming_data_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |path: PathBuf| {
        let key = normalize_dedup_key(&path);
        if !key.is_empty() && seen.insert(key) {
            out.push(path);
        }
    };

    for install_dir in install_dirs {
        push_unique(install_dir.join(UPSTREAM_PORTABLE_DIR_NAME));
        push_unique(install_dir.clone());
    }

    if let Some(roaming) = roaming_data_dir {
        push_unique(roaming.to_path_buf());
    }

    for install_dir in install_dirs {
        if let Some(sibling) = derive_sibling_roaming_dir(install_dir) {
            push_unique(sibling);
        }
    }

    if let Some(pending) = pending_resource_dir {
        push_unique(pending.to_path_buf());
    }

    out
}

/// If `install_dir` lives under `<prefix>/AppData/Local/<app>` (for instance
/// `F:\Users\Alice\AppData\Local\Axolotl Launcher`), returns the corresponding
/// `<prefix>/AppData/Roaming/red.ghs.axolotl` candidate.
pub(crate) fn derive_sibling_roaming_dir(
    install_dir: &Path,
) -> Option<PathBuf> {
    let parent = install_dir.parent()?;
    let parent_name = parent.file_name()?.to_string_lossy();
    if !parent_name.eq_ignore_ascii_case("Local") {
        return None;
    }
    let appdata = parent.parent()?;
    let appdata_name = appdata.file_name()?.to_string_lossy();
    if !appdata_name.eq_ignore_ascii_case("AppData") {
        return None;
    }
    Some(appdata.join("Roaming").join(UPSTREAM_APP_IDENTIFIER))
}

/// Checks whether `dir` looks like an Axolotl Launcher data directory without
/// opening databases or Keyring.
pub(crate) async fn is_plausible_upstream_dir(dir: &Path) -> bool {
    let markers = [
        dir.join("data").join("settings"),
        dir.join("settings"),
        dir.join("data").join("system.db"),
        dir.join("app.db"),
        dir.join("profiles"),
        dir.join("servers"),
        dir.join("themes"),
    ];
    for marker in markers {
        if tokio::fs::try_exists(&marker).await.unwrap_or(false) {
            return true;
        }
    }
    false
}

/// Checks whether `dir` looks like an upstream Axolotl Launcher installation
/// directory (contains `Axolotl Launcher.exe`, not a data directory).
pub(crate) async fn is_upstream_install_dir(dir: &Path) -> bool {
    tokio::fs::try_exists(&dir.join(UPSTREAM_MAIN_BINARY_NAME))
        .await
        .unwrap_or(false)
}

/// Detects the upstream source path.
///
/// Uses **Peek-only** semantics for the Windows installer registry handoff so
/// closing the app during OOBE does not lose the pending import prompt.
pub async fn detect_source() -> LegacySourceDetection {
    let pending_from_installer =
        match installer_settings::peek_pending_legacy_import_directory() {
            Some(path)
                if tokio::fs::try_exists(&path).await.unwrap_or(false) =>
            {
                Some(path)
            }
            _ => None,
        };

    let detected_install_dir = detect_upstream_install_dir()
        .await
        .map(|path| path.to_string_lossy().to_string());

    let auto_detected_path = default_upstream_data_dir()
        .await
        .map(|path| path.to_string_lossy().to_string());

    let auto_expand = pending_from_installer.is_some();
    let recommended_path = pending_from_installer
        .clone()
        .or_else(|| auto_detected_path.clone())
        .or_else(|| detected_install_dir.clone());

    LegacySourceDetection {
        pending_from_installer,
        detected_install_dir,
        auto_detected_path,
        recommended_path,
        auto_expand,
    }
}

/// Clears the pending Windows installer legacy-import handoff marker.
pub fn dismiss_pending() -> crate::Result<()> {
    installer_settings::clear_pending_legacy_import_directory()
}

/// Extracts an installation directory path from a Windows registry value such as
/// `InstallLocation`, `UninstallString`, `DisplayIcon`, or a shell command line.
///
/// Rejects paths pointing at `Axolotl Legacy` executables so the launcher never
/// detects itself.
pub(crate) fn extract_install_dir_from_registry_value(
    raw: &str,
) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Extract the primary path token (respecting quoted paths with spaces).
    let token = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else if let Some(exe_idx) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..exe_idx + 4]
    } else {
        trimmed
    };

    // Strip optional icon index suffix such as `,0` or `,-101`.
    let cleaned = match token.rfind(',') {
        Some(idx)
            if token[idx + 1..]
                .trim()
                .chars()
                .all(|c| c.is_ascii_digit() || c == '-')
                && !token[idx + 1..].trim().is_empty() =>
        {
            &token[..idx]
        }
        _ => token,
    }
    .trim()
    .trim_matches('"');

    if cleaned.is_empty() {
        return None;
    }

    let lower = cleaned.to_ascii_lowercase();
    if lower.contains("axolotl legacy") || lower.contains("axlegacy") {
        return None;
    }

    let trimmed_sep = strip_trailing_separators(cleaned);
    if trimmed_sep.is_empty() {
        return None;
    }

    if trimmed_sep.to_ascii_lowercase().ends_with(".exe") {
        // Strip filename (handles both Windows `\` and `/` separators on any host OS).
        let idx = trimmed_sep.rfind(['\\', '/'])?;
        let parent = strip_trailing_separators(&trimmed_sep[..idx]);
        if parent.is_empty() {
            return None;
        }
        Some(PathBuf::from(parent))
    } else {
        Some(PathBuf::from(trimmed_sep))
    }
}

fn strip_trailing_separators(path: &str) -> &str {
    let mut s = path;
    while s.len() > 3 && (s.ends_with('\\') || s.ends_with('/')) {
        s = &s[..s.len() - 1];
    }
    s
}

fn normalize_dedup_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/');
    #[cfg(target_os = "windows")]
    {
        text.to_ascii_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        text.to_string()
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn discover_upstream_registry_hints() -> UpstreamRegistryHints {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};

    const UPSTREAM_MANU_KEY: &str = "Software\\ghs\\Axolotl Launcher";
    const UPSTREAM_MANU_KEY_WOW64: &str =
        "Software\\WOW6432Node\\ghs\\Axolotl Launcher";
    const UNINSTALL_ROOT: &str =
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    const UNINSTALL_ROOT_WOW64: &str =
        "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    const UPSTREAM_UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Axolotl Launcher";
    const UPSTREAM_UNINSTALL_KEY_WOW64: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Axolotl Launcher";
    const UPSTREAM_PROTOCOL_CMD_KEY: &str =
        "Software\\Classes\\axolotl\\shell\\open\\command";

    let mut hints = UpstreamRegistryHints::default();
    let mut seen = HashSet::new();
    let mut push_install_dir = |raw: &str| {
        if let Some(dir) = extract_install_dir_from_registry_value(raw) {
            let key = normalize_dedup_key(&dir);
            if seen.insert(key) {
                hints.install_dirs.push(dir);
            }
        }
    };

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);

    // 1. Manufacturer key (`Software\ghs\Axolotl Launcher`): default value holds
    //    `$INSTDIR`, and `PendingResourceDirectory` holds any pending custom dir.
    for (hive, subkey) in [
        (&hkcu, UPSTREAM_MANU_KEY),
        (&hklm, UPSTREAM_MANU_KEY),
        (&hklm, UPSTREAM_MANU_KEY_WOW64),
    ] {
        if let Ok(key) = hive.open_subkey_with_flags(subkey, KEY_READ) {
            if let Ok(default_dir) = key.get_value::<String, _>("") {
                push_install_dir(&default_dir);
            }
            if hints.pending_resource_dir.is_none() {
                if let Ok(pending) =
                    key.get_value::<String, _>("PendingResourceDirectory")
                {
                    if let Some(dir) =
                        extract_install_dir_from_registry_value(&pending)
                    {
                        hints.pending_resource_dir = Some(dir);
                    }
                }
            }
        }
    }

    // 2. Direct Uninstall keys (`Uninstall\Axolotl Launcher`).
    let read_uninstall_entry = |key: &RegKey, push: &mut dyn FnMut(&str)| {
        for value_name in ["InstallLocation", "UninstallString", "DisplayIcon"]
        {
            if let Ok(val) = key.get_value::<String, _>(value_name) {
                push(&val);
            }
        }
    };

    for (hive, subkey) in [
        (&hkcu, UPSTREAM_UNINSTALL_KEY),
        (&hklm, UPSTREAM_UNINSTALL_KEY),
        (&hklm, UPSTREAM_UNINSTALL_KEY_WOW64),
    ] {
        if let Ok(key) = hive.open_subkey_with_flags(subkey, KEY_READ) {
            read_uninstall_entry(&key, &mut push_install_dir);
        }
    }

    // 3. Enumerate Uninstall subkeys (covers WiX/MSI ProductCode GUID installs).
    for (hive, root_path) in [
        (&hkcu, UNINSTALL_ROOT),
        (&hklm, UNINSTALL_ROOT),
        (&hklm, UNINSTALL_ROOT_WOW64),
    ] {
        let Ok(root) = hive.open_subkey_with_flags(root_path, KEY_READ) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let Ok(sub) = root.open_subkey_with_flags(&name, KEY_READ) else {
                continue;
            };
            let display_name = sub
                .get_value::<String, _>("DisplayName")
                .unwrap_or_default();
            if !display_name.trim().eq_ignore_ascii_case("Axolotl Launcher") {
                continue;
            }
            let publisher =
                sub.get_value::<String, _>("Publisher").unwrap_or_default();
            let main_binary = sub
                .get_value::<String, _>("MainBinaryName")
                .unwrap_or_default();
            let publisher_ok = publisher.trim().eq_ignore_ascii_case("ghs")
                || publisher.trim().eq_ignore_ascii_case("Axolotl Team")
                || main_binary
                    .trim()
                    .eq_ignore_ascii_case(UPSTREAM_MAIN_BINARY_NAME);
            if publisher_ok {
                read_uninstall_entry(&sub, &mut push_install_dir);
            }
        }
    }

    // 4. Protocol registration fallback (`Software\Classes\axolotl\shell\open\command`).
    for hive in [&hkcu, &hklm] {
        if let Ok(key) =
            hive.open_subkey_with_flags(UPSTREAM_PROTOCOL_CMD_KEY, KEY_READ)
        {
            if let Ok(cmd) = key.get_value::<String, _>("") {
                if cmd.to_ascii_lowercase().contains("axolotl launcher.exe") {
                    push_install_dir(&cmd);
                }
            }
        }
    }

    hints
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn discover_upstream_registry_hints() -> UpstreamRegistryHints {
    UpstreamRegistryHints::default()
}

/// Returns true if an upstream Axolotl Launcher v1 process appears to be running.
pub(crate) fn is_upstream_process_running() -> bool {
    let self_pid = std::process::id();
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing(),
    );

    system.processes().iter().any(|(pid, process)| {
        if pid.as_u32() == self_pid {
            return false;
        }
        let name = process.name().to_string_lossy().to_ascii_lowercase();
        let trimmed = name.strip_suffix(".exe").unwrap_or(&name);
        matches!(
            trimmed,
            "axolotl launcher"
                | "axolotl-launcher"
                | "axolotl_launcher"
                | "axolotl"
        )
    })
}

/// Queries available bytes on the filesystem containing `target_dir` (or its
/// nearest existing ancestor).
pub(crate) fn available_disk_bytes(target_dir: &Path) -> Option<u64> {
    let probe = nearest_existing_ancestor(target_dir)?;
    let probe_norm = normalize_for_mount_compare(&probe);
    let disks = Disks::new_with_refreshed_list();

    disks
        .list()
        .iter()
        .filter_map(|disk| {
            let mount_norm = normalize_for_mount_compare(disk.mount_point());
            if path_starts_with_mount(&probe_norm, &mount_norm) {
                Some((mount_norm.len(), disk.available_space()))
            } else {
                None
            }
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, avail)| avail)
}

fn nearest_existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut current = Some(path);
    while let Some(candidate) = current {
        if candidate.exists() {
            return Some(
                dunce::canonicalize(candidate)
                    .unwrap_or_else(|_| candidate.to_path_buf()),
            );
        }
        current = candidate.parent();
    }
    None
}

fn normalize_for_mount_compare(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    #[cfg(target_os = "windows")]
    let text = text.to_ascii_lowercase();
    if text.len() > 1 {
        text.trim_end_matches('/').to_string()
    } else {
        text
    }
}

fn path_starts_with_mount(path: &str, mount: &str) -> bool {
    if mount == "/" {
        return path.starts_with('/');
    }
    if path == mount {
        return true;
    }
    path.strip_prefix(mount)
        .is_some_and(|rest| rest.starts_with('/'))
}
