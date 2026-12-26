// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::json;
use tempfile::TempDir;

use super::ai_fallback::{
    MIGRATED_FROM_SETTING_KEY, build_converted_provider_config,
    classify_provider_preview, resolve_converted_target_id,
};
use super::domains::{
    PathRemapper, rewrite_instance_config_file_paths,
    rewrite_server_manifest_paths,
};
use super::reader::{
    build_inspection, load_source_snapshot, validate_source_dir,
};
use super::types::{
    AiMigrationAction, MigrationDomain, MigrationNoticeCode,
    SourceStorageFormat, required_disk_bytes_with_margin,
};
use crate::state::documents::ai::ProviderConfig;

#[test]
fn classifies_builtin_custom_fallback_unknown_and_oauth_ai_providers() {
    let builtin = ProviderConfig {
        custom_name: None,
        protocol: "openai".into(),
        enabled: true,
        endpoint: "https://api.deepseek.com".into(),
        settings: BTreeMap::new(),
    };
    let preview = classify_provider_preview("deepseek", &builtin, 2);
    assert_eq!(preview.action, AiMigrationAction::DirectBuiltin);
    assert!(preview.expects_api_key);
    assert_eq!(preview.model_count, 2);

    // Unsupported upstream provider with fallback catalog entry and empty endpoint.
    let openrouter = ProviderConfig {
        custom_name: None,
        protocol: "".into(),
        enabled: true,
        endpoint: "".into(),
        settings: BTreeMap::new(),
    };
    let preview = classify_provider_preview("openrouter", &openrouter, 3);
    assert_eq!(preview.action, AiMigrationAction::ConvertToCustom);
    assert_eq!(preview.display_name, "OpenRouter");
    assert_eq!(preview.resolved_protocol, "openai");
    assert_eq!(preview.resolved_endpoint, "https://openrouter.ai/api/v1");
    assert!(preview.expects_api_key);

    // Completely unknown provider with no endpoint -> needs endpoint and disabled.
    let mystery = ProviderConfig {
        custom_name: Some("My Corp LLM".into()),
        protocol: "anthropic".into(),
        enabled: true,
        endpoint: "".into(),
        settings: BTreeMap::new(),
    };
    let preview = classify_provider_preview("corp-internal", &mystery, 1);
    assert_eq!(
        preview.action,
        AiMigrationAction::ConvertToCustomNeedsEndpoint
    );
    let converted =
        build_converted_provider_config("corp-internal", &mystery, &preview);
    assert!(!converted.enabled);
    assert_eq!(converted.custom_name.as_deref(), Some("My Corp LLM"));
    assert_eq!(converted.protocol, "anthropic");
    assert_eq!(
        converted
            .settings
            .get(MIGRATED_FROM_SETTING_KEY)
            .map(String::as_str),
        Some("corp-internal")
    );

    // OAuth provider -> skipped cleanly without touching Keyring.
    let oauth = ProviderConfig {
        custom_name: None,
        protocol: "openai".into(),
        enabled: true,
        endpoint: "".into(),
        settings: BTreeMap::new(),
    };
    let preview = classify_provider_preview("openai-chatgpt", &oauth, 0);
    assert_eq!(preview.action, AiMigrationAction::SkipUnsupportedAuth);
    assert!(!preview.expects_api_key);
}

#[test]
fn converted_ai_provider_target_id_is_idempotent_across_runs() {
    let mut existing = BTreeMap::new();
    let first_id = resolve_converted_target_id("siliconflow", &existing);
    assert!(first_id.starts_with("custom:"));

    let mut settings = BTreeMap::new();
    settings.insert(MIGRATED_FROM_SETTING_KEY.into(), "siliconflow".into());
    existing.insert(
        first_id.clone(),
        ProviderConfig {
            custom_name: Some("SiliconFlow".into()),
            protocol: "openai".into(),
            enabled: true,
            endpoint: "https://api.siliconflow.cn/v1".into(),
            settings,
        },
    );

    let second_id = resolve_converted_target_id("siliconflow", &existing);
    assert_eq!(second_id, first_id);
}

#[tokio::test]
async fn path_remapper_rewrites_instance_and_server_internal_jre_paths() {
    let temp = TempDir::new().unwrap();
    let old_root = temp.path().join("old-axolotl");
    let new_root = temp.path().join("new-legacy");
    let old_jre = old_root.join("meta").join("java_versions").join("zulu21");
    let new_jre = new_root.join("meta").join("java_versions").join("zulu21");

    let mut remapper = PathRemapper::default();
    remapper.add(old_jre.clone(), new_jre.clone());

    let inst_cfg = temp.path().join("axolotl_config.json");
    let old_java_bin = old_jre.join("bin").join("javaw.exe");
    tokio::fs::write(
        &inst_cfg,
        serde_json::to_vec_pretty(&json!({
            "schema_version": 1,
            "icon_path": old_jre.join("icon.png").to_string_lossy(),
            "launch_overrides": {
                "java_path": old_java_bin.to_string_lossy()
            }
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    let changed = rewrite_instance_config_file_paths(&inst_cfg, &remapper)
        .await
        .unwrap();
    assert!(changed);
    let parsed: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&inst_cfg).await.unwrap())
            .unwrap();
    let expected_bin = new_jre.join("bin").join("javaw.exe");
    assert_eq!(
        parsed["launch_overrides"]["java_path"].as_str().unwrap(),
        expected_bin.to_string_lossy()
    );

    // Server manifest rewrite
    let srv_manifest = temp.path().join("axolotl-server.json");
    tokio::fs::write(
        &srv_manifest,
        serde_json::to_vec_pretty(&json!({
            "id": "srv-1",
            "name": "Survival",
            "serverType": "fabric",
            "gameVersion": "1.21.4",
            "javaPath": old_java_bin.to_string_lossy(),
            "createdAt": "2026-01-01T00:00:00Z"
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    let srv_changed = rewrite_server_manifest_paths(&srv_manifest, &remapper)
        .await
        .unwrap();
    assert!(srv_changed);
    let srv_parsed: serde_json::Value =
        serde_json::from_slice(&tokio::fs::read(&srv_manifest).await.unwrap())
            .unwrap();
    assert_eq!(
        srv_parsed["javaPath"].as_str().unwrap(),
        expected_bin.to_string_lossy()
    );

    // External system Java stays untouched.
    assert_eq!(remapper.remap_str("/usr/lib/jvm/java-21/bin/java"), None);
}

#[tokio::test]
async fn inspect_document_store_detects_default_tone_danger_zone_and_ai() {
    let source = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    let settings_dir = source.path().join("data/settings");
    tokio::fs::create_dir_all(&settings_dir).await.unwrap();

    tokio::fs::write(
        settings_dir.join("appearance.json"),
        serde_json::to_vec_pretty(&json!({
            "schema_version": 2,
            "data": {
                "theme": "dark",
                "accent_color": "pink",
                "locale": "zh-CN"
            }
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    tokio::fs::write(
        settings_dir.join("game.json"),
        serde_json::to_vec_pretty(&json!({
            "schema_version": 2,
            "data": {
                "hooks": { "pre_launch": "echo hi" },
                "extra_launch_args": ["-XX:+UseG1GC"]
            }
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    tokio::fs::write(
        settings_dir.join("ai.json"),
        serde_json::to_vec_pretty(&json!({
            "schema_version": 1,
            "data": {
                "enabled": true,
                "providers": {
                    "groq": {
                        "protocol": "openai",
                        "enabled": true,
                        "endpoint": ""
                    }
                },
                "models": [
                    {
                        "provider_id": "groq",
                        "model_id": "llama-3.3-70b-versatile",
                        "display_name": "Llama 3.3 70B",
                        "enabled": true,
                        "source": "custom"
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    let validated =
        validate_source_dir(source.path(), target.path(), target.path())
            .await
            .unwrap();
    let snapshot = load_source_snapshot(&validated).await.unwrap();
    assert_eq!(snapshot.format, SourceStorageFormat::DocumentStore);

    let inspection = build_inspection(&snapshot, target.path()).await;
    assert!(inspection.appearance_tone.is_upstream_default_tone);
    assert_eq!(
        inspection.appearance_tone.source_accent_color.as_deref(),
        Some("pink")
    );
    assert!(inspection.danger_zone_keys.iter().any(|e| e.key == "hooks"));
    assert!(
        inspection
            .danger_zone_keys
            .iter()
            .any(|e| e.key == "extra_launch_args")
    );
    assert_eq!(inspection.ai_providers.len(), 1);
    assert_eq!(
        inspection.ai_providers[0].action,
        AiMigrationAction::ConvertToCustom
    );
    assert_eq!(
        inspection.ai_providers[0].resolved_endpoint,
        "https://api.groq.com/openai/v1"
    );
    assert!(
        inspection
            .domains
            .iter()
            .any(|d| d.domain == MigrationDomain::AiProviders && d.available)
    );
}

#[tokio::test]
async fn inspect_reports_friendly_notice_for_corrupt_sqlite_database() {
    let source = TempDir::new().unwrap();
    let target = TempDir::new().unwrap();
    tokio::fs::write(source.path().join("app.db"), b"not a valid sqlite file")
        .await
        .unwrap();

    let snapshot = load_source_snapshot(source.path()).await.unwrap();
    let inspection = build_inspection(&snapshot, target.path()).await;
    assert!(
        inspection.warnings.iter().any(
            |w| w.code == MigrationNoticeCode::SourceDatabaseInUseOrCorrupt
        )
    );
}

#[tokio::test]
async fn rejects_overlapping_source_and_target_directories() {
    let dir = TempDir::new().unwrap();
    let child = dir.path().join("nested");
    tokio::fs::create_dir_all(&child).await.unwrap();

    assert!(
        validate_source_dir(dir.path(), dir.path(), dir.path())
            .await
            .is_err()
    );
    assert!(
        validate_source_dir(&child, dir.path(), dir.path())
            .await
            .is_err()
    );
    assert!(
        validate_source_dir(dir.path(), &child, &child)
            .await
            .is_err()
    );
}

#[test]
fn disk_margin_adds_ten_percent_safely() {
    assert_eq!(required_disk_bytes_with_margin(1_000), 1_100);
    assert_eq!(required_disk_bytes_with_margin(0), 0);
    assert_eq!(required_disk_bytes_with_margin(u64::MAX), u64::MAX);
    let _ = PathBuf::from(".");
}

#[test]
fn registry_value_parser_handles_install_uninstall_icon_and_rejects_legacy() {
    use super::detect::extract_install_dir_from_registry_value;

    assert_eq!(
        extract_install_dir_from_registry_value(
            r#""F:\Users\Zhonxu\AppData\Local\Axolotl Launcher""#,
        ),
        Some(PathBuf::from(
            r"F:\Users\Zhonxu\AppData\Local\Axolotl Launcher",
        ))
    );
    assert_eq!(
        extract_install_dir_from_registry_value(
            r#""F:\Users\Zhonxu\AppData\Local\Axolotl Launcher\uninstall.exe""#,
        ),
        Some(PathBuf::from(
            r"F:\Users\Zhonxu\AppData\Local\Axolotl Launcher",
        ))
    );
    assert_eq!(
        extract_install_dir_from_registry_value(
            r#""D:\Apps\Axolotl Launcher\Axolotl Launcher.exe" "%1""#,
        ),
        Some(PathBuf::from(r"D:\Apps\Axolotl Launcher"))
    );
    assert_eq!(
        extract_install_dir_from_registry_value(
            r#""D:\Apps\Axolotl Launcher\Axolotl Launcher.exe",0"#,
        ),
        Some(PathBuf::from(r"D:\Apps\Axolotl Launcher"))
    );
    assert_eq!(
        extract_install_dir_from_registry_value(
            r#""F:\Users\Zhonxu\AppData\Local\Axolotl Legacy\Axolotl Legacy.exe""#,
        ),
        None
    );
}

#[test]
fn upstream_data_candidates_prefer_portable_and_derive_sibling_roaming() {
    use super::detect::{
        UPSTREAM_APP_IDENTIFIER, build_upstream_data_candidates,
    };

    let install =
        PathBuf::from("F:/Users/Zhonxu/AppData/Local/Axolotl Launcher");
    let roaming = PathBuf::from(format!(
        "C:/Users/Zhonxu/AppData/Roaming/{UPSTREAM_APP_IDENTIFIER}"
    ));
    let pending = PathBuf::from("E:/AxolotlCustom");

    let candidates = build_upstream_data_candidates(
        std::slice::from_ref(&install),
        Some(&pending),
        Some(&roaming),
    );

    assert_eq!(
        candidates,
        vec![
            install.join(".Axolotl"),
            install.clone(),
            roaming,
            PathBuf::from("F:/Users/Zhonxu/AppData/Roaming")
                .join(UPSTREAM_APP_IDENTIFIER),
            pending,
        ]
    );
}

#[tokio::test]
async fn snapshot_resolves_portable_dir_and_reads_proxy_and_legacy_settings_layout()
 {
    let install = TempDir::new().unwrap();
    let portable = install.path().join(".Axolotl");
    let legacy_settings = portable.join("settings");
    let modern_settings = portable.join("data").join("settings");
    tokio::fs::create_dir_all(&legacy_settings).await.unwrap();
    tokio::fs::create_dir_all(&modern_settings).await.unwrap();

    // Put appearance in older `<dir>/settings/` and proxy + curseforge in `data/settings/`.
    tokio::fs::write(
        legacy_settings.join("appearance.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "data": { "accent_color": "blue" }
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    tokio::fs::write(
        modern_settings.join("proxy.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "data": {
                "mode": "custom",
                "url": "http://127.0.0.1:7890",
                "username": "",
                "password": ""
            }
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    tokio::fs::write(
        modern_settings.join("content_providers.json"),
        serde_json::to_vec(&json!({
            "schema_version": 1,
            "data": { "curseforge_api_key": "cf-test-key" }
        }))
        .unwrap(),
    )
    .await
    .unwrap();

    // Passing the outer install dir should transparently resolve to `<install>/.Axolotl`.
    let snapshot = load_source_snapshot(install.path()).await.unwrap();
    assert_eq!(snapshot.proxy_mode.as_deref(), Some("custom"));
    assert_eq!(snapshot.proxy_url.as_deref(), Some("http://127.0.0.1:7890"));
    assert_eq!(snapshot.curseforge_api_key.as_deref(), Some("cf-test-key"));
    assert_eq!(
        snapshot
            .settings_domains
            .get("appearance")
            .and_then(|m| m.get("accent_color"))
            .and_then(|v| v.as_str()),
        Some("blue")
    );
}
