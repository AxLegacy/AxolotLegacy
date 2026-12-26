// SPDX-FileCopyrightText: 2026 AxLegacy Community
// SPDX-License-Identifier: GPL-3.0-only

//! Classification, fallback endpoint resolution, and deferred Keyring migration
//! for AI providers imported from upstream Axolotl Launcher.
//!
//! Invariant: `inspect` NEVER touches the OS Keyring. Cross-namespace Keyring
//! migration happens strictly inside `run` via [`copy_api_key_from_upstream`].

use std::collections::BTreeMap;

use keyring::Entry;
use uuid::Uuid;

use super::detect::UPSTREAM_APP_IDENTIFIER;
use super::types::{AiMigrationAction, AiProviderMigrationPreview};
use crate::state::documents::ai::ProviderConfig;

/// Metadata key written into a converted custom provider's `settings` map so
/// subsequent runs of the migration wizard stay idempotent instead of creating
/// duplicate custom providers.
pub(crate) const MIGRATED_FROM_SETTING_KEY: &str = "axlegacy_migrated_from";

const KEYRING_PREFIX: &str = "ai-provider";
const API_KEY_CREDENTIAL: &str = "api_key";

/// Built-in provider IDs natively supported by Axolotl Legacy.
pub(crate) const BUILTIN_PROVIDER_IDS: &[&str] = &[
    "openai-chatgpt",
    "openai",
    "anthropic",
    "google",
    "deepseek",
    "zhipu",
    "stepfun",
];

#[derive(Debug, Clone, Copy)]
pub(crate) struct UpstreamFallbackProvider {
    pub id: &'static str,
    pub display_name: &'static str,
    pub protocol: &'static str,
    pub endpoint: &'static str,
}

/// Fallback default endpoints & protocols for common upstream/third-party AI
/// providers that Axolotl Legacy does not ship as built-in catalog entries.
pub(crate) const UPSTREAM_AI_FALLBACK_CATALOG: &[UpstreamFallbackProvider] = &[
    UpstreamFallbackProvider {
        id: "openrouter",
        display_name: "OpenRouter",
        protocol: "openai",
        endpoint: "https://openrouter.ai/api/v1",
    },
    UpstreamFallbackProvider {
        id: "siliconflow",
        display_name: "SiliconFlow",
        protocol: "openai",
        endpoint: "https://api.siliconflow.cn/v1",
    },
    UpstreamFallbackProvider {
        id: "groq",
        display_name: "Groq",
        protocol: "openai",
        endpoint: "https://api.groq.com/openai/v1",
    },
    UpstreamFallbackProvider {
        id: "moonshot",
        display_name: "Moonshot (Kimi)",
        protocol: "openai",
        endpoint: "https://api.moonshot.cn/v1",
    },
    UpstreamFallbackProvider {
        id: "kimi",
        display_name: "Moonshot (Kimi)",
        protocol: "openai",
        endpoint: "https://api.moonshot.cn/v1",
    },
    UpstreamFallbackProvider {
        id: "qwen",
        display_name: "Qwen (DashScope)",
        protocol: "openai",
        endpoint: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    },
    UpstreamFallbackProvider {
        id: "dashscope",
        display_name: "Qwen (DashScope)",
        protocol: "openai",
        endpoint: "https://dashscope.aliyuncs.com/compatible-mode/v1",
    },
    UpstreamFallbackProvider {
        id: "mistral",
        display_name: "Mistral",
        protocol: "openai",
        endpoint: "https://api.mistral.ai/v1",
    },
    UpstreamFallbackProvider {
        id: "xai",
        display_name: "xAI (Grok)",
        protocol: "openai",
        endpoint: "https://api.x.ai/v1",
    },
    UpstreamFallbackProvider {
        id: "ollama",
        display_name: "Ollama",
        protocol: "openai",
        endpoint: "http://127.0.0.1:11434/v1",
    },
    UpstreamFallbackProvider {
        id: "lmstudio",
        display_name: "LM Studio",
        protocol: "openai",
        endpoint: "http://127.0.0.1:1234/v1",
    },
    UpstreamFallbackProvider {
        id: "together",
        display_name: "Together AI",
        protocol: "openai",
        endpoint: "https://api.together.xyz/v1",
    },
    UpstreamFallbackProvider {
        id: "fireworks",
        display_name: "Fireworks AI",
        protocol: "openai",
        endpoint: "https://api.fireworks.ai/inference/v1",
    },
    UpstreamFallbackProvider {
        id: "perplexity",
        display_name: "Perplexity",
        protocol: "openai",
        endpoint: "https://api.perplexity.ai",
    },
    UpstreamFallbackProvider {
        id: "volcengine",
        display_name: "Volcengine Ark",
        protocol: "openai",
        endpoint: "https://ark.cn-beijing.volces.com/api/v3",
    },
    UpstreamFallbackProvider {
        id: "ark",
        display_name: "Volcengine Ark",
        protocol: "openai",
        endpoint: "https://ark.cn-beijing.volces.com/api/v3",
    },
    UpstreamFallbackProvider {
        id: "minimax",
        display_name: "MiniMax",
        protocol: "openai",
        endpoint: "https://api.minimax.chat/v1",
    },
    UpstreamFallbackProvider {
        id: "baichuan",
        display_name: "Baichuan",
        protocol: "openai",
        endpoint: "https://api.baichuan-ai.com/v1",
    },
    UpstreamFallbackProvider {
        id: "hunyuan",
        display_name: "Tencent Hunyuan",
        protocol: "openai",
        endpoint: "https://api.hunyuan.cloud.tencent.com/v1",
    },
    UpstreamFallbackProvider {
        id: "yi",
        display_name: "01.AI (Yi)",
        protocol: "openai",
        endpoint: "https://api.lingyiwanwu.com/v1",
    },
    UpstreamFallbackProvider {
        id: "nvidia",
        display_name: "NVIDIA NIM",
        protocol: "openai",
        endpoint: "https://integrate.api.nvidia.com/v1",
    },
    UpstreamFallbackProvider {
        id: "cerebras",
        display_name: "Cerebras",
        protocol: "openai",
        endpoint: "https://api.cerebras.ai/v1",
    },
    UpstreamFallbackProvider {
        id: "novita",
        display_name: "Novita AI",
        protocol: "openai",
        endpoint: "https://api.novita.ai/v3/openai",
    },
    UpstreamFallbackProvider {
        id: "sambanova",
        display_name: "SambaNova",
        protocol: "openai",
        endpoint: "https://api.sambanova.ai/v1",
    },
    UpstreamFallbackProvider {
        id: "github",
        display_name: "GitHub Models",
        protocol: "openai",
        endpoint: "https://models.inference.ai.azure.com",
    },
    UpstreamFallbackProvider {
        id: "cohere",
        display_name: "Cohere",
        protocol: "openai",
        endpoint: "https://api.cohere.ai/compatibility/v1",
    },
    UpstreamFallbackProvider {
        id: "poe",
        display_name: "Poe",
        protocol: "openai",
        endpoint: "https://api.poe.com/v1",
    },
];

pub(crate) fn is_builtin_provider(provider_id: &str) -> bool {
    BUILTIN_PROVIDER_IDS.contains(&provider_id)
}

pub(crate) fn is_valid_custom_provider_id(provider_id: &str) -> bool {
    provider_id
        .strip_prefix("custom:")
        .is_some_and(|rest| Uuid::parse_str(rest).is_ok())
}

pub(crate) fn is_oauth_only_provider(provider_id: &str) -> bool {
    let lower = provider_id.to_ascii_lowercase();
    lower == "openai-chatgpt" || lower.contains("oauth")
}

pub(crate) fn lookup_fallback(
    provider_id: &str,
) -> Option<UpstreamFallbackProvider> {
    let lower = provider_id.to_ascii_lowercase();
    UPSTREAM_AI_FALLBACK_CATALOG
        .iter()
        .copied()
        .find(|entry| entry.id == lower)
}

pub(crate) fn normalize_protocol(
    raw_protocol: &str,
    fallback: Option<UpstreamFallbackProvider>,
) -> String {
    match raw_protocol.trim().to_ascii_lowercase().as_str() {
        "openai" => "openai".to_string(),
        "anthropic" => "anthropic".to_string(),
        "google" | "gemini" => "google".to_string(),
        _ => fallback
            .map(|entry| entry.protocol.to_string())
            .unwrap_or_else(|| "openai".to_string()),
    }
}

pub(crate) fn builtin_display_name(provider_id: &str) -> Option<&'static str> {
    match provider_id {
        "openai-chatgpt" => Some("ChatGPT"),
        "openai" => Some("OpenAI"),
        "anthropic" => Some("Anthropic"),
        "google" => Some("Google Gemini"),
        "deepseek" => Some("DeepSeek"),
        "zhipu" => Some("GLM"),
        "stepfun" => Some("StepFun"),
        _ => None,
    }
}

/// Pure, Keyring-free classification used during `inspect` and `run`.
pub(crate) fn classify_provider_preview(
    source_id: &str,
    config: &ProviderConfig,
    model_count: usize,
) -> AiProviderMigrationPreview {
    if is_oauth_only_provider(source_id) {
        return AiProviderMigrationPreview {
            source_provider_id: source_id.to_string(),
            display_name: config
                .custom_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .or_else(|| builtin_display_name(source_id).map(str::to_string))
                .unwrap_or_else(|| source_id.to_string()),
            action: AiMigrationAction::SkipUnsupportedAuth,
            resolved_protocol: normalize_protocol(&config.protocol, None),
            resolved_endpoint: config.endpoint.trim().to_string(),
            expects_api_key: false,
            model_count,
            enabled_in_source: config.enabled,
        };
    }

    if is_builtin_provider(source_id) {
        return AiProviderMigrationPreview {
            source_provider_id: source_id.to_string(),
            display_name: builtin_display_name(source_id)
                .unwrap_or(source_id)
                .to_string(),
            action: AiMigrationAction::DirectBuiltin,
            resolved_protocol: normalize_protocol(&config.protocol, None),
            resolved_endpoint: config.endpoint.trim().to_string(),
            expects_api_key: true,
            model_count,
            enabled_in_source: config.enabled,
        };
    }

    if is_valid_custom_provider_id(source_id) || source_id == "custom" {
        let endpoint = config.endpoint.trim().to_string();
        return AiProviderMigrationPreview {
            source_provider_id: source_id.to_string(),
            display_name: config
                .custom_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "Custom".to_string()),
            action: AiMigrationAction::DirectCustom,
            resolved_protocol: normalize_protocol(&config.protocol, None),
            resolved_endpoint: endpoint,
            expects_api_key: true,
            model_count,
            enabled_in_source: config.enabled,
        };
    }

    // Unsupported provider_id -> convert to a custom:<uuid> provider.
    let fallback = lookup_fallback(source_id);
    let display_name = config
        .custom_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| fallback.map(|entry| entry.display_name.to_string()))
        .unwrap_or_else(|| source_id.to_string());
    let resolved_protocol = normalize_protocol(&config.protocol, fallback);
    let resolved_endpoint = {
        let trimmed = config.endpoint.trim();
        if !trimmed.is_empty() {
            trimmed.trim_end_matches('/').to_string()
        } else {
            fallback
                .map(|entry| entry.endpoint.to_string())
                .unwrap_or_default()
        }
    };
    let action = if resolved_endpoint.is_empty() {
        AiMigrationAction::ConvertToCustomNeedsEndpoint
    } else {
        AiMigrationAction::ConvertToCustom
    };

    AiProviderMigrationPreview {
        source_provider_id: source_id.to_string(),
        display_name,
        action,
        resolved_protocol,
        resolved_endpoint,
        expects_api_key: true,
        model_count,
        enabled_in_source: config.enabled,
    }
}

/// Finds an existing converted custom provider in `target_providers` that was
/// previously migrated from `source_id`, or allocates a fresh `custom:<uuid>`.
pub(crate) fn resolve_converted_target_id(
    source_id: &str,
    target_providers: &BTreeMap<String, ProviderConfig>,
) -> String {
    if let Some((existing_id, _)) = target_providers.iter().find(|(id, cfg)| {
        is_valid_custom_provider_id(id)
            && cfg
                .settings
                .get(MIGRATED_FROM_SETTING_KEY)
                .map(String::as_str)
                == Some(source_id)
    }) {
        return existing_id.clone();
    }
    format!("custom:{}", Uuid::new_v4())
}

/// Builds the target `ProviderConfig` for an unsupported upstream provider
/// converted to a custom provider.
pub(crate) fn build_converted_provider_config(
    source_id: &str,
    source_cfg: &ProviderConfig,
    preview: &AiProviderMigrationPreview,
) -> ProviderConfig {
    let mut settings = source_cfg.settings.clone();
    settings
        .insert(MIGRATED_FROM_SETTING_KEY.to_string(), source_id.to_string());
    let enabled =
        if preview.action == AiMigrationAction::ConvertToCustomNeedsEndpoint {
            false
        } else {
            source_cfg.enabled
        };
    ProviderConfig {
        custom_name: Some(preview.display_name.clone()),
        protocol: preview.resolved_protocol.clone(),
        enabled,
        endpoint: preview.resolved_endpoint.clone(),
        settings,
    }
}

/// Copies an API key from the upstream Axolotl Launcher OS Keyring namespace
/// into the Axolotl Legacy namespace.
///
/// Called strictly during `run` (never during `inspect`). Errors are returned
/// as non-fatal strings so refusing a macOS Keychain prompt never aborts the
/// rest of the migration.
pub(crate) fn copy_api_key_from_upstream(
    source_provider_id: &str,
    target_provider_id: &str,
) -> Result<bool, String> {
    let source_key =
        format!("{KEYRING_PREFIX}:{source_provider_id}:{API_KEY_CREDENTIAL}");
    let source_entry = Entry::new(UPSTREAM_APP_IDENTIFIER, &source_key)
        .map_err(|error| format!("Could not open upstream keyring: {error}"))?;

    let secret = match source_entry.get_password() {
        Ok(value) if !value.trim().is_empty() => value,
        Ok(_) | Err(keyring::Error::NoEntry) => return Ok(false),
        Err(error) => {
            return Err(format!(
                "Could not read API key for {source_provider_id} from upstream keyring: {error}"
            ));
        }
    };

    let target_service =
        crate::brand::app_data_dir_identifier(crate::brand::BUNDLE_IDENTIFIER);
    let target_key =
        format!("{KEYRING_PREFIX}:{target_provider_id}:{API_KEY_CREDENTIAL}");
    let target_entry = Entry::new(&target_service, &target_key)
        .map_err(|error| format!("Could not open target keyring: {error}"))?;
    target_entry.set_password(&secret).map_err(|error| {
        format!(
            "Could not save API key for {target_provider_id} to target keyring: {error}"
        )
    })?;
    Ok(true)
}
