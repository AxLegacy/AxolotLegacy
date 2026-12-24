// SPDX-FileCopyrightText: 2026 Axolotl Team
// SPDX-License-Identifier: GPL-3.0-only

//! AI provider catalog, credentials, and text-generation adapters.

pub mod chat;
pub mod openai_auth;

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use keyring::Entry;
use reqwest::{Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;
use uuid::Uuid;

use crate::state::documents;
use crate::state::documents::ai::{AiDocument, ProviderConfig};
use crate::{ErrorKind, State};

const CATALOG_SOURCE: &str = "LobeHub 061f4d9fa334d5555b06bd7d95a0ce6078e9153c";
const KEYRING_PREFIX: &str = "ai-provider";
const API_KEY_CREDENTIAL: &str = "api-key";
const ANTHROPIC_API_VERSION: &str = "2023-06-01";
const CUSTOM_PROVIDER_ID: &str = "custom";

static AI_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    crate::util::http::client_builder()
        .timeout(Duration::from_secs(45))
        .user_agent(crate::launcher_user_agent())
        .build()
        .expect("AI client configuration should be valid")
});

static AI_TRANSLATION_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    crate::util::http::client_builder()
        .timeout(Duration::from_secs(90))
        .user_agent(crate::launcher_user_agent())
        .build()
        .expect("AI translation client configuration should be valid")
});

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiProtocol {
    Openai,
    Anthropic,
    Google,
}

impl AiProtocol {
    fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Google => "google",
        }
    }

    fn from_str(value: &str) -> crate::Result<Self> {
        match value {
            "openai" => Ok(Self::Openai),
            "anthropic" => Ok(Self::Anthropic),
            "google" => Ok(Self::Google),
            _ => Err(input_error(format!("Unknown AI protocol: {value}"))),
        }
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
pub enum AiAuthType {
    #[serde(rename = "apiKey")]
    ApiKey,
    #[serde(rename = "oauth")]
    OAuth,
    #[serde(rename = "none")]
    None,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct AiProviderDefinition {
    pub id: &'static str,
    pub name: &'static str,
    pub protocol: AiProtocol,
    pub auth_type: AiAuthType,
    pub default_endpoint: &'static str,
    pub check_model: &'static str,
    pub show_model_fetcher: bool,
    pub required_settings: &'static [&'static str],
}

macro_rules! provider {
    ($id:literal, $name:literal, $protocol:ident, $endpoint:literal, $model:literal, $fetch:literal) => {
        AiProviderDefinition {
            id: $id,
            name: $name,
            protocol: AiProtocol::$protocol,
            auth_type: AiAuthType::ApiKey,
            default_endpoint: $endpoint,
            check_model: $model,
            show_model_fetcher: $fetch,
            required_settings: &[],
        }
    };
    ($id:literal, $name:literal, $protocol:ident, $endpoint:literal, $model:literal, $fetch:literal, $auth:ident) => {
        AiProviderDefinition {
            id: $id,
            name: $name,
            protocol: AiProtocol::$protocol,
            auth_type: AiAuthType::$auth,
            default_endpoint: $endpoint,
            check_model: $model,
            show_model_fetcher: $fetch,
            required_settings: &[],
        }
    };
}

// Curated official AI providers with protocol-aligned adapters, plus a custom
// provider for self-hosted or third-party endpoints.
const PROVIDERS: &[AiProviderDefinition] = &[
    provider!(
        "openai-chatgpt",
        "ChatGPT",
        Openai,
        "https://api.openai.com/v1",
        "",
        true,
        OAuth
    ),
    provider!(
        "openai",
        "OpenAI",
        Openai,
        "https://api.openai.com/v1",
        "gpt-6.1-sol",
        true
    ),
    provider!(
        "anthropic",
        "Anthropic",
        Anthropic,
        "https://api.anthropic.com",
        "claude-haiku-4-5-20251001",
        true
    ),
    provider!(
        "google",
        "Google Gemini",
        Google,
        "https://generativelanguage.googleapis.com",
        "gemini-3.8-flash",
        true
    ),
    provider!(
        "deepseek",
        "DeepSeek",
        Openai,
        "https://api.deepseek.com",
        "deepseek-v4-flash",
        true
    ),
    provider!(
        "zhipu",
        "GLM",
        Openai,
        "https://open.bigmodel.cn/api/paas/v4",
        "glm-5.3-flash",
        true
    ),
    provider!(
        "stepfun",
        "StepFun",
        Openai,
        "https://api.stepfun.com/v1",
        "step-3.7-flash",
        true
    ),
    provider!("custom", "Custom", Openai, "", "", true, None),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSettings {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderModel {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub source: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BuiltinModel {
    id: String,
    name: String,
    enabled: bool,
}

#[derive(Debug, Deserialize)]
struct BuiltinModelCatalog {
    providers: HashMap<String, Vec<BuiltinModel>>,
}

static BUILTIN_MODEL_CATALOG: LazyLock<BuiltinModelCatalog> =
    LazyLock::new(|| {
        serde_json::from_str(include_str!("lobehub_text_models.json"))
            .expect("bundled LobeHub text model catalog should be valid")
    });

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderConfig {
    pub provider_id: String,
    pub custom_name: Option<String>,
    pub protocol: AiProtocol,
    pub enabled: bool,
    pub endpoint: String,
    #[serde(default)]
    pub settings: HashMap<String, String>,
    pub has_api_key: bool,
    pub configured_credentials: Vec<String>,
    pub oauth_connected: bool,
    pub available_for_requests: bool,
    pub models: Vec<AiProviderModel>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiState {
    pub settings: AiSettings,
    pub catalog_source: &'static str,
    pub providers: Vec<AiProviderConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderConfigUpdate {
    pub provider_id: String,
    pub custom_name: Option<String>,
    #[serde(default)]
    pub protocol: Option<AiProtocol>,
    pub enabled: bool,
    pub endpoint: String,
    #[serde(default)]
    pub settings: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiModelUpdate {
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct AiTextRequest {
    pub provider_id: String,
    pub model_id: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub mode: AiTextMode,
    pub response_format: AiTextResponseFormat,
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum AiTextMode {
    #[default]
    Default,
    Translation,
}

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum AiTextResponseFormat {
    #[default]
    Text,
    JsonObject,
}

#[derive(Debug, Clone, Serialize)]
pub struct OAuthDeviceCode {
    pub flow_id: Uuid,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthPollStatus {
    Pending,
    Success,
    Expired,
    Denied,
    SlowDown,
}

fn text_client(request: &AiTextRequest) -> &'static reqwest::Client {
    match request.mode {
        AiTextMode::Default => &AI_CLIENT,
        AiTextMode::Translation => &AI_TRANSLATION_CLIENT,
    }
}

fn model_leaf(model_id: &str) -> String {
    model_id
        .rsplit('/')
        .next()
        .unwrap_or(model_id)
        .to_ascii_lowercase()
}

fn insert_json_option(body: &mut Value, key: &str, value: Value) {
    if let Some(object) = body.as_object_mut() {
        object.insert(key.to_string(), value);
    }
}

fn openai_uses_responses(model_id: &str) -> bool {
    let model = model_leaf(model_id);
    if model.contains("-chat") {
        return false;
    }
    matches!(
        model.as_str(),
        "o1-pro"
            | "o3-pro"
            | "o3-deep-research"
            | "o4-mini-deep-research"
            | "codex-mini-latest"
            | "computer-use-preview"
            | "gpt-5-pro"
            | "gpt-5.2-pro"
            | "gpt-5.4-pro"
            | "gpt-5.5-pro"
    ) || model.starts_with("o1-pro-")
        || model.starts_with("o3-pro-")
        || model.starts_with("o3-deep-research-")
        || model.starts_with("o4-mini-deep-research-")
        || model.starts_with("computer-use-preview-")
        || model.contains("-codex")
        || (model.starts_with("gpt-6") && model.contains("-pro"))
}

fn lowest_openai_reasoning_effort(model_id: &str) -> Option<&'static str> {
    let model = model_leaf(model_id);
    if model.contains("chat-latest") {
        return None;
    }
    match model.as_str() {
        "gpt-5.5-pro" | "gpt-5.4-pro" | "gpt-5.2-pro" => Some("medium"),
        "gpt-5-pro" => Some("high"),
        "gpt-5" | "gpt-5-mini" | "gpt-5-nano" | "gpt-5-codex" => {
            Some("minimal")
        }
        _ if model.contains("-codex") => Some("minimal"),
        _ if model.starts_with("gpt-6") && model.contains("-pro") => {
            Some("medium")
        }
        _ if model == "gpt-6"
            || model.starts_with("gpt-6-")
            || model.starts_with("gpt-6.") =>
        {
            Some("low")
        }
        _ if model == "o1"
            || model.starts_with("o1-")
            || model == "o3"
            || model.starts_with("o3-")
            || model == "o4-mini"
            || model.starts_with("o4-mini-") =>
        {
            Some("low")
        }
        _ if model.starts_with("gpt-5.1")
            || model.starts_with("gpt-5.2")
            || model.starts_with("gpt-5.3")
            || model.starts_with("gpt-5.4")
            || model.starts_with("gpt-5.5")
            || model.starts_with("gpt-5.6")
            || model.starts_with("gpt-oss-") =>
        {
            Some("none")
        }
        _ => None,
    }
}

fn openai_supports_temperature(model_id: &str) -> bool {
    let model = model_leaf(model_id);
    if model.contains("chat-latest") {
        return true;
    }
    !(model == "o1"
        || model.starts_with("o1-")
        || model == "o3"
        || model.starts_with("o3-")
        || model == "o4-mini"
        || model.starts_with("o4-mini-")
        || model == "gpt-5"
        || model.starts_with("gpt-5-")
        || model.starts_with("gpt-5.")
        || model == "gpt-6"
        || model.starts_with("gpt-6-")
        || model.starts_with("gpt-6."))
}

fn zhipu_forces_thinking(model_name: &str) -> bool {
    if let Some(rest) = model_name.strip_prefix("glm-5.") {
        let minor = rest
            .split(['-', '.'])
            .next()
            .and_then(|part| part.parse::<u32>().ok());
        return minor.is_some_and(|version| version >= 3);
    }
    model_name
        .strip_prefix("glm-")
        .and_then(|rest| rest.split(['-', '.']).next())
        .and_then(|part| part.parse::<u32>().ok())
        .is_some_and(|major| major >= 6)
}

fn zhipu_supports_thinking_disable(model_name: &str) -> bool {
    model_name.starts_with("glm-4.5")
        || model_name.starts_with("glm-4.6")
        || model_name.starts_with("glm-4.7")
        || model_name == "glm-5"
        || model_name.starts_with("glm-5-")
        || model_name.starts_with("glm-5v")
        || model_name.starts_with("glm-5.1")
        || model_name.starts_with("glm-5.2")
}

fn stepfun_supports_reasoning_effort(model_name: &str) -> bool {
    model_name == "step-3"
        || model_name.starts_with("step-3.5")
        || model_name.starts_with("step-3.7")
        || model_name.starts_with("step-5")
        || model_name.starts_with("step-r1")
}

fn openai_chat_body(provider_id: &str, request: &AiTextRequest) -> Value {
    let model_name = model_leaf(&request.model_id);
    let mut system_prompt = request.system_prompt.clone();
    if provider_id == "zhipu"
        && request.response_format == AiTextResponseFormat::JsonObject
        && !system_prompt.to_ascii_lowercase().contains("json")
        && !request.user_prompt.to_ascii_lowercase().contains("json")
    {
        if !system_prompt.is_empty() {
            system_prompt.push('\n');
        }
        system_prompt.push_str("Return valid JSON.");
    }

    let mut body = json!({
        "model": request.model_id,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": request.user_prompt }
        ]
    });

    match provider_id {
        "zhipu" => {
            // Zhipu recommends `do_sample: false` for deterministic output;
            // passing exact `temperature: 0` is rejected on several GLM tiers.
            insert_json_option(&mut body, "do_sample", json!(false));
        }
        "deepseek" => {
            if model_name != "deepseek-reasoner"
                && !model_name.starts_with("deepseek-r1")
            {
                insert_json_option(&mut body, "temperature", json!(0));
            }
        }
        _ => {
            if openai_supports_temperature(&request.model_id) {
                insert_json_option(&mut body, "temperature", json!(0));
            }
        }
    }

    if request.mode == AiTextMode::Translation {
        match provider_id {
            "zhipu" => {
                if zhipu_forces_thinking(&model_name) {
                    insert_json_option(
                        &mut body,
                        "reasoning_effort",
                        json!("low"),
                    );
                } else if zhipu_supports_thinking_disable(&model_name) {
                    insert_json_option(
                        &mut body,
                        "thinking",
                        json!({ "type": "disabled" }),
                    );
                }
            }
            "deepseek" => {
                if matches!(
                    model_name.as_str(),
                    "deepseek-reasoner" | "deepseek-flash"
                ) || model_name.starts_with("deepseek-v4-")
                {
                    insert_json_option(
                        &mut body,
                        "thinking",
                        json!({ "type": "disabled" }),
                    );
                }
            }
            "stepfun" => {
                if stepfun_supports_reasoning_effort(&model_name) {
                    insert_json_option(
                        &mut body,
                        "reasoning_effort",
                        json!("low"),
                    );
                }
            }
            _ => {
                if let Some(effort) =
                    lowest_openai_reasoning_effort(&request.model_id)
                {
                    insert_json_option(
                        &mut body,
                        "reasoning_effort",
                        json!(effort),
                    );
                }
            }
        }
    }

    if request.response_format == AiTextResponseFormat::JsonObject {
        insert_json_option(
            &mut body,
            "response_format",
            json!({ "type": "json_object" }),
        );
    }

    body
}

fn openai_responses_body(request: &AiTextRequest) -> Value {
    let mut body = json!({
        "model": request.model_id,
        "input": request.user_prompt,
        "store": false
    });
    if !request.system_prompt.is_empty() {
        insert_json_option(
            &mut body,
            "instructions",
            json!(request.system_prompt),
        );
    }
    if request.response_format == AiTextResponseFormat::JsonObject {
        insert_json_option(
            &mut body,
            "text",
            json!({ "format": { "type": "json_object" } }),
        );
    }
    if request.mode == AiTextMode::Translation
        && let Some(effort) = lowest_openai_reasoning_effort(&request.model_id)
    {
        insert_json_option(&mut body, "reasoning", json!({ "effort": effort }));
    }
    body
}

fn anthropic_is_adaptive_only(model_id: &str) -> bool {
    let model = model_leaf(model_id);
    if !model.starts_with("claude-") {
        return false;
    }
    if model.starts_with("claude-fable") {
        return true;
    }
    let tokens = model.split('-').collect::<Vec<_>>();
    let Some(major_index) = tokens
        .iter()
        .position(|token| token.parse::<u32>().is_ok_and(|value| value < 100))
    else {
        return false;
    };
    let major = tokens[major_index].parse::<u32>().unwrap_or(0);
    if major >= 5 {
        return true;
    }
    if major == 4 {
        let minor = tokens
            .get(major_index + 1)
            .and_then(|token| token.parse::<u32>().ok())
            .filter(|&value| value < 100)
            .unwrap_or(0);
        return minor >= 7;
    }
    false
}

fn anthropic_body(request: &AiTextRequest) -> Value {
    let adaptive_only = anthropic_is_adaptive_only(&request.model_id);
    let mut system = request.system_prompt.clone();
    if request.response_format == AiTextResponseFormat::JsonObject
        && !system.to_ascii_lowercase().contains("json")
    {
        if !system.is_empty() {
            system.push('\n');
        }
        system.push_str(
            "Respond with a single valid JSON object and no surrounding markdown or commentary.",
        );
    }

    let mut body = json!({
        "model": request.model_id,
        "max_tokens": if adaptive_only { 8192 } else { 4096 },
        "system": system,
        "messages": [{ "role": "user", "content": request.user_prompt }]
    });

    if adaptive_only {
        // Claude 4.7+ and 5.x reject `temperature` and `thinking: disabled`;
        // lower reasoning overhead via `output_config.effort`.
        if request.mode == AiTextMode::Translation {
            insert_json_option(
                &mut body,
                "output_config",
                json!({ "effort": "low" }),
            );
        }
    } else {
        insert_json_option(&mut body, "temperature", json!(0));
        if request.mode == AiTextMode::Translation {
            insert_json_option(
                &mut body,
                "thinking",
                json!({ "type": "disabled" }),
            );
        }
    }

    body
}

fn anthropic_content(value: &Value, provider: &str) -> crate::Result<String> {
    let text = value
        .get("content")
        .and_then(Value::as_array)
        .map(|content| {
            content
                .iter()
                .filter(|item| {
                    item.get("type").and_then(Value::as_str) == Some("text")
                })
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .filter(|text| !text.is_empty());
    text.ok_or_else(|| {
        ErrorKind::OtherError(format!("{provider} returned no text output"))
            .into()
    })
}

fn google_generation_config(request: &AiTextRequest) -> Value {
    let mut config = json!({ "temperature": 0 });
    if request.response_format == AiTextResponseFormat::JsonObject {
        insert_json_option(
            &mut config,
            "responseMimeType",
            json!("application/json"),
        );
    }
    if request.mode != AiTextMode::Translation {
        return config;
    }
    let model = model_leaf(&request.model_id);
    if !model.starts_with("gemini-") {
        return config;
    }
    let thinking = if model.starts_with("gemini-4")
        || model.starts_with("gemini-3")
        || matches!(
            model.as_str(),
            "gemini-pro-latest"
                | "gemini-flash-latest"
                | "gemini-flash-lite-latest"
        ) {
        // Gemini 3.x and 4.x use `thinkingLevel`; Gemini 4 drops `MINIMAL`
        // and rejects `thinkingBudget`. `LOW` is valid across both generations.
        Some(json!({ "thinkingLevel": "LOW", "includeThoughts": false }))
    } else if model.starts_with("gemini-2.5-pro") {
        // Gemini 2.5 Pro cannot disable thinking (`0` is rejected; minimum is 128).
        Some(json!({ "thinkingBudget": 128, "includeThoughts": false }))
    } else if model.starts_with("gemini-2.5") {
        Some(json!({ "thinkingBudget": 0, "includeThoughts": false }))
    } else {
        None
    };
    if let Some(thinking) = thinking {
        insert_json_option(&mut config, "thinkingConfig", thinking);
    }
    config
}

fn google_content(value: &Value, provider: &str) -> crate::Result<String> {
    let text = value
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .and_then(|item| item.get("content"))
        .and_then(|content| content.get("parts"))
        .and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter(|part| {
                    part.get("thought").and_then(Value::as_bool) != Some(true)
                })
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .filter(|text| !text.is_empty());
    text.ok_or_else(|| {
        ErrorKind::OtherError(format!("{provider} returned no text output"))
            .into()
    })
}

fn input_error(message: String) -> crate::Error {
    ErrorKind::InputError(message).into()
}

fn provider_definition(
    provider_id: &str,
) -> crate::Result<&'static AiProviderDefinition> {
    let catalog_id = if let Some(id) = provider_id.strip_prefix("custom:") {
        uuid::Uuid::parse_str(id).map_err(|_| {
            input_error("Invalid custom provider instance ID".to_string())
        })?;
        CUSTOM_PROVIDER_ID
    } else {
        provider_id
    };
    PROVIDERS
        .iter()
        .find(|provider| provider.id == catalog_id)
        .ok_or_else(|| {
            input_error(format!("Unknown AI provider: {provider_id}"))
        })
}

fn normalize_endpoint(endpoint: &str, fallback: &str) -> crate::Result<String> {
    let endpoint = if endpoint.trim().is_empty() {
        fallback.trim()
    } else {
        endpoint.trim()
    };
    if endpoint.is_empty() {
        return Ok(String::new());
    }
    let url = Url::parse(endpoint).map_err(|_| {
        input_error("AI provider endpoint must be a valid URL".to_string())
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(input_error(
            "AI provider endpoint must use HTTP or HTTPS".to_string(),
        ));
    }
    Ok(endpoint.trim_end_matches('/').to_string())
}

fn credential_entry(
    provider_id: &str,
    credential: &str,
) -> crate::Result<Entry> {
    provider_definition(provider_id)?;
    Entry::new(
        &crate::brand::app_data_dir_identifier(crate::brand::BUNDLE_IDENTIFIER),
        &format!("{KEYRING_PREFIX}:{provider_id}:{credential}"),
    )
    .map_err(|error| {
        ErrorKind::OtherError(format!(
            "Could not open the system credential store: {error}"
        ))
        .as_error()
    })
}

fn credential_names(_provider_id: &str) -> &'static [&'static str] {
    &[API_KEY_CREDENTIAL]
}

fn validate_credential_name(
    provider_id: &str,
    credential: &str,
) -> crate::Result<()> {
    let definition = provider_definition(provider_id)?;
    if !credential_names(provider_id).contains(&credential) {
        return Err(input_error(format!(
            "Unsupported credential for {}",
            definition.name
        )));
    }
    Ok(())
}

fn read_credential(
    provider_id: &str,
    credential: &str,
) -> crate::Result<Option<String>> {
    Ok(read_stored_credential(provider_id, credential)?
        .filter(|value| !value.trim().is_empty()))
}

fn read_stored_credential(
    provider_id: &str,
    credential: &str,
) -> crate::Result<Option<String>> {
    match credential_entry(provider_id, credential)?.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(ErrorKind::OtherError(format!(
            "Could not read the system credential store: {error}"
        ))
        .into()),
    }
}

fn write_credential(
    provider_id: &str,
    credential: &str,
    value: Option<&str>,
) -> crate::Result<()> {
    write_stored_credential(
        provider_id,
        credential,
        value.map(str::trim).filter(|value| !value.is_empty()),
    )
}

fn write_stored_credential(
    provider_id: &str,
    credential: &str,
    value: Option<&str>,
) -> crate::Result<()> {
    let entry = credential_entry(provider_id, credential)?;
    match value {
        Some(value) => entry.set_password(value).map_err(|error| {
            ErrorKind::OtherError(format!(
                "Could not write the system credential store: {error}"
            ))
            .as_error()
        }),
        None => match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(ErrorKind::OtherError(format!(
                "Could not update the system credential store: {error}"
            ))
            .into()),
        },
    }
}

pub fn catalog() -> Vec<AiProviderDefinition> {
    PROVIDERS.to_vec()
}

async fn discard_legacy_openai_secret() -> crate::Result<()> {
    let state = State::get().await?;
    let documents = documents::Documents::new(&state);
    if !documents::ai::read(&documents)
        .await?
        .legacy_openai_credential_cleanup
    {
        return Ok(());
    }
    write_credential("openai", API_KEY_CREDENTIAL, None)?;
    documents::ai::set_legacy_openai_credential_cleanup(&documents, false).await
}

async fn read_ai_document(state: &State) -> crate::Result<AiDocument> {
    documents::ai::read(&documents::Documents::new(state)).await
}

async fn load_provider_models(
    provider_id: &str,
) -> crate::Result<Vec<AiProviderModel>> {
    let state = State::get().await?;
    let document = read_ai_document(&state).await?;
    Ok(models_from_document(&document, provider_id))
}

fn models_from_document(
    document: &AiDocument,
    provider_id: &str,
) -> Vec<AiProviderModel> {
    let stored = document
        .models
        .iter()
        .filter(|model| model.provider_id == provider_id)
        .map(|model| AiProviderModel {
            id: model.model_id.clone(),
            name: model.display_name.clone(),
            enabled: model.enabled,
            source: model.source.clone(),
        })
        .collect();
    merge_provider_models(builtin_models(provider_id), stored)
}

/// Overlays saved rows on the bundled models. A `builtin` row only records a
/// toggle or rename of a bundled model, so once a catalog sync drops that model
/// the row is ignored rather than resurfacing a model the provider may no
/// longer serve. Custom and fetched rows are the user's own and are kept.
fn merge_provider_models(
    bundled: &[BuiltinModel],
    stored: Vec<AiProviderModel>,
) -> Vec<AiProviderModel> {
    let mut stored = stored
        .into_iter()
        .map(|model| (model.id.clone(), model))
        .collect::<HashMap<_, _>>();
    let mut models = bundled
        .iter()
        .map(|builtin| {
            let saved = stored.remove(&builtin.id);
            AiProviderModel {
                id: builtin.id.clone(),
                name: saved
                    .as_ref()
                    .map(|model| model.name.clone())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| builtin.name.clone()),
                enabled: saved
                    .as_ref()
                    .map_or(builtin.enabled, |model| model.enabled),
                source: "builtin".to_string(),
            }
        })
        .collect::<Vec<_>>();
    let mut additional = stored
        .into_values()
        .filter(|model| model.source != "builtin")
        .collect::<Vec<_>>();
    additional.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.id.cmp(&right.id))
    });
    models.extend(additional);
    models
}

fn builtin_models(provider_id: &str) -> &[BuiltinModel] {
    BUILTIN_MODEL_CATALOG
        .providers
        .get(provider_id)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn load_provider_config(
    document: &AiDocument,
    definition: &AiProviderDefinition,
    provider_id: &str,
) -> crate::Result<AiProviderConfig> {
    let (custom_name, protocol, enabled, endpoint, settings) =
        match document.providers.get(provider_id) {
            Some(config) => {
                let stored_protocol = AiProtocol::from_str(&config.protocol)
                    .unwrap_or(definition.protocol);
                let protocol = if definition.id == CUSTOM_PROVIDER_ID {
                    stored_protocol
                } else {
                    definition.protocol
                };
                (
                    config.custom_name.clone(),
                    protocol,
                    config.enabled,
                    normalize_endpoint(
                        &config.endpoint,
                        definition.default_endpoint,
                    )?,
                    config
                        .settings
                        .iter()
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect(),
                )
            }
            None => (
                None,
                definition.protocol,
                false,
                definition.default_endpoint.to_string(),
                HashMap::new(),
            ),
        };
    let mut models = models_from_document(document, provider_id);
    if models.is_empty() && !definition.check_model.is_empty() {
        models.push(AiProviderModel {
            id: definition.check_model.to_string(),
            name: definition.check_model.to_string(),
            enabled: true,
            source: "builtin".to_string(),
        });
    }
    let has_api_key =
        read_credential(provider_id, API_KEY_CREDENTIAL)?.is_some();
    let configured_credentials = if has_api_key {
        vec![API_KEY_CREDENTIAL.to_string()]
    } else {
        Vec::new()
    };
    let oauth_connected =
        provider_id == "openai-chatgpt" && openai_auth::connected()?;
    let available_for_requests = enabled
        && !endpoint.trim().is_empty()
        && match definition.auth_type {
            AiAuthType::ApiKey => has_api_key,
            AiAuthType::OAuth => oauth_connected,
            AiAuthType::None => true,
        };
    Ok(AiProviderConfig {
        provider_id: provider_id.to_string(),
        custom_name,
        protocol,
        enabled,
        endpoint: if provider_id == "openai-chatgpt" {
            "https://api.openai.com/v1".to_string()
        } else {
            endpoint
        },
        settings,
        has_api_key,
        configured_credentials,
        oauth_connected,
        available_for_requests,
        models,
    })
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn get_state() -> crate::Result<AiState> {
    discard_legacy_openai_secret().await?;
    let state = State::get().await?;
    let document = read_ai_document(&state).await?;
    let mut providers = Vec::with_capacity(PROVIDERS.len());
    for definition in PROVIDERS {
        let config =
            load_provider_config(&document, definition, definition.id)?;
        if definition.id != CUSTOM_PROVIDER_ID
            || document.providers.contains_key(definition.id)
            || config.has_api_key
            || !config.models.is_empty()
        {
            providers.push(config);
        }
    }
    for id in document
        .providers
        .keys()
        .filter(|id| id.starts_with("custom:"))
    {
        providers.push(load_provider_config(
            &document,
            provider_definition(id)?,
            id,
        )?);
    }
    Ok(AiState {
        settings: AiSettings {
            enabled: document.enabled,
        },
        catalog_source: CATALOG_SOURCE,
        providers,
    })
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn update_settings(settings: AiSettings) -> crate::Result<()> {
    let state = State::get().await?;
    documents::ai::set_enabled(
        &documents::Documents::new(&state),
        settings.enabled,
    )
    .await
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn remove_custom_provider(provider_id: &str) -> crate::Result<()> {
    if provider_definition(provider_id)?.id != CUSTOM_PROVIDER_ID {
        return Err(input_error("Only custom providers can be removed".into()));
    }
    let state = State::get().await?;
    let documents = documents::Documents::new(&state);
    documents::ai::remove_provider(&documents, provider_id).await?;
    let remaining = read_ai_document(&state).await?;
    if remaining.providers.contains_key(provider_id)
        || remaining
            .models
            .iter()
            .any(|model| model.provider_id == provider_id)
    {
        return Err(input_error("This provider is managed by another configuration and could not be removed".into()));
    }
    write_credential(provider_id, API_KEY_CREDENTIAL, None)
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn create_custom_provider() -> crate::Result<String> {
    let id = format!("custom:{}", uuid::Uuid::new_v4());
    update_provider(AiProviderConfigUpdate {
        provider_id: id.clone(),
        custom_name: None,
        protocol: Some(AiProtocol::Openai),
        enabled: false,
        endpoint: String::new(),
        settings: HashMap::new(),
    })
    .await?;
    Ok(id)
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn update_provider(
    update: AiProviderConfigUpdate,
) -> crate::Result<()> {
    let definition = provider_definition(&update.provider_id)?;
    if definition.id == "openai-chatgpt"
        && update.endpoint.trim_end_matches('/') != definition.default_endpoint
    {
        return Err(input_error(
            "ChatGPT sign-in requires the official OpenAI endpoint".to_string(),
        ));
    }
    let endpoint =
        normalize_endpoint(&update.endpoint, definition.default_endpoint)?;
    if update.enabled && endpoint.is_empty() {
        return Err(input_error(
            "Configure the provider endpoint before enabling it".to_string(),
        ));
    }
    let protocol = if definition.id == CUSTOM_PROVIDER_ID {
        update.protocol.unwrap_or(definition.protocol)
    } else {
        definition.protocol
    };
    let custom_name = update
        .custom_name
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let state = State::get().await?;
    documents::ai::upsert_provider(
        &documents::Documents::new(&state),
        update.provider_id,
        ProviderConfig {
            custom_name,
            protocol: protocol.as_str().to_string(),
            enabled: update.enabled,
            endpoint,
            settings: update.settings.into_iter().collect(),
        },
    )
    .await
}

#[tracing::instrument(skip_all, level = "info")]
pub fn set_api_key(
    provider_id: String,
    secret: Option<String>,
) -> crate::Result<()> {
    set_credential(provider_id, API_KEY_CREDENTIAL.to_string(), secret)
}

#[tracing::instrument(skip_all, level = "info")]
pub fn set_credential(
    provider_id: String,
    credential: String,
    secret: Option<String>,
) -> crate::Result<()> {
    validate_credential_name(&provider_id, &credential)?;
    write_credential(&provider_id, &credential, secret.as_deref())
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn update_model(update: AiModelUpdate) -> crate::Result<()> {
    let AiModelUpdate {
        provider_id,
        model_id,
        display_name,
        enabled,
    } = update;
    provider_definition(&provider_id)?;
    let model_id = model_id.trim().to_string();
    if model_id.is_empty() {
        return Err(input_error("AI model ID cannot be empty".to_string()));
    }
    let display_name = if display_name.trim().is_empty() {
        model_id.clone()
    } else {
        display_name.trim().to_string()
    };
    let source = if builtin_models(&provider_id)
        .iter()
        .any(|model| model.id == model_id)
    {
        "builtin"
    } else {
        "custom"
    };
    let state = State::get().await?;
    documents::ai::upsert_model(
        &documents::Documents::new(&state),
        provider_id,
        model_id,
        display_name,
        enabled,
        source.to_string(),
    )
    .await
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn remove_model(
    provider_id: String,
    model_id: String,
) -> crate::Result<()> {
    provider_definition(&provider_id)?;
    let state = State::get().await?;
    documents::ai::remove_model(
        &documents::Documents::new(&state),
        &provider_id,
        &model_id,
    )
    .await
}

fn endpoint_with_path(base: &str, path: &str) -> String {
    if base.ends_with(path) {
        base.to_string()
    } else {
        format!("{}{path}", base.trim_end_matches('/'))
    }
}

async fn checked_json(
    response: Response,
    provider: &str,
) -> crate::Result<Value> {
    let status = response.status();
    let text = response.text().await.map_err(|error| {
        ErrorKind::OtherError(format!(
            "Could not read {provider} response: {error}"
        ))
    })?;
    if !status.is_success() {
        let category = if status == StatusCode::TOO_MANY_REQUESTS {
            "AI_RATE_LIMITED"
        } else if matches!(
            status,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
        ) {
            "AI_AUTHENTICATION_FAILED"
        } else {
            "AI_PROVIDER_FAILED"
        };
        return Err(ErrorKind::OtherError(format!(
            "{category}: {provider} returned HTTP {status}: {}",
            text.chars().take(500).collect::<String>()
        ))
        .into());
    }
    serde_json::from_str(&text).map_err(|_| {
        ErrorKind::OtherError(format!(
            "AI_PROVIDER_FAILED: {provider} returned invalid JSON"
        ))
        .into()
    })
}

fn ai_network_error(provider: &str, error: reqwest::Error) -> crate::Error {
    ErrorKind::OtherError(format!(
        "AI_NETWORK_FAILED: Could not reach {provider}: {error}"
    ))
    .into()
}

fn openai_content(value: &Value) -> Option<String> {
    if let Some(text) = value.get("output_text").and_then(Value::as_str)
        && !text.is_empty()
    {
        return Some(text.to_string());
    }
    if let Some(text) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        && !text.is_empty()
    {
        return Some(text.to_string());
    }
    if let Some(parts) = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
    {
        let joined = parts
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect::<String>();
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    let output_text = value
        .get("output")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.get("content").and_then(Value::as_array)
                })
                .flatten()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .filter(|text| !text.is_empty());
    output_text
}

fn require_or_optional_api_key(
    definition: &AiProviderDefinition,
    provider_id: &str,
) -> crate::Result<String> {
    let key =
        read_credential(provider_id, API_KEY_CREDENTIAL)?.unwrap_or_default();
    if definition.auth_type == AiAuthType::ApiKey && key.is_empty() {
        return Err(input_error(format!(
            "Configure credentials for {} before using it",
            definition.name
        )));
    }
    Ok(key)
}

async fn complete_openai(
    definition: &AiProviderDefinition,
    config: &AiProviderConfig,
    request: &AiTextRequest,
) -> crate::Result<String> {
    if definition.id == "openai-chatgpt" {
        let token = openai_auth::access_token().await?;
        let mut body = openai_responses_body(request);
        body["input"] = json!([{"role":"user","content":request.user_prompt}]);
        body["stream"] = json!(true);
        let response = text_client(request)
            .post("https://api.openai.com/v1/responses")
            .bearer_auth(token)
            .json(&body)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(input_error("ChatGPT request failed; check account authorization and usage limits".to_string()));
        }
        return Ok(chat::parse_response_stream(response, &|_, _| {})
            .await?
            .content);
    }
    let token = require_or_optional_api_key(definition, &config.provider_id)?;
    let (endpoint, body) = if definition.id == "openai"
        && openai_uses_responses(&request.model_id)
    {
        (
            endpoint_with_path(&config.endpoint, "/responses"),
            openai_responses_body(request),
        )
    } else {
        (
            endpoint_with_path(&config.endpoint, "/chat/completions"),
            openai_chat_body(definition.id, request),
        )
    };
    let mut builder = text_client(request).post(endpoint).json(&body);
    if !token.is_empty() {
        builder = builder.bearer_auth(token);
    }
    let value = checked_json(
        builder
            .send()
            .await
            .map_err(|error| ai_network_error(definition.name, error))?,
        definition.name,
    )
    .await?;
    openai_content(&value).ok_or_else(|| {
        ErrorKind::OtherError(format!(
            "{} returned no text output",
            definition.name
        ))
        .into()
    })
}

async fn complete_anthropic(
    definition: &AiProviderDefinition,
    config: &AiProviderConfig,
    request: &AiTextRequest,
) -> crate::Result<String> {
    let api_key = require_or_optional_api_key(definition, &config.provider_id)?;
    let body = anthropic_body(request);
    let mut builder = text_client(request)
        .post(endpoint_with_path(&config.endpoint, "/v1/messages"))
        .header("anthropic-version", ANTHROPIC_API_VERSION)
        .json(&body);
    if !api_key.is_empty() {
        builder = builder.header("x-api-key", api_key);
    }
    let value = checked_json(
        builder
            .send()
            .await
            .map_err(|error| ai_network_error(definition.name, error))?,
        definition.name,
    )
    .await?;
    anthropic_content(&value, definition.name)
}

async fn complete_google(
    definition: &AiProviderDefinition,
    config: &AiProviderConfig,
    request: &AiTextRequest,
) -> crate::Result<String> {
    let api_key = require_or_optional_api_key(definition, &config.provider_id)?;
    let endpoint = format!(
        "{}/v1beta/models/{}:generateContent",
        config.endpoint.trim_end_matches('/'),
        urlencoding::encode(&request.model_id),
    );
    let body = json!({
        "systemInstruction": { "parts": [{ "text": request.system_prompt }] },
        "contents": [{ "role": "user", "parts": [{ "text": request.user_prompt }] }],
        "generationConfig": google_generation_config(request)
    });
    let mut builder = text_client(request).post(endpoint).json(&body);
    if !api_key.is_empty() {
        builder = builder.header("x-goog-api-key", api_key);
    }
    let value = checked_json(
        builder
            .send()
            .await
            .map_err(|error| ai_network_error(definition.name, error))?,
        definition.name,
    )
    .await?;
    google_content(&value, definition.name)
}

#[tracing::instrument(skip_all, level = "info", fields(provider_id = %request.provider_id, model_id = %request.model_id))]
pub async fn complete_text(request: AiTextRequest) -> crate::Result<String> {
    let state = State::get().await?;
    let document = read_ai_document(&state).await?;
    if !document.enabled {
        return Err(input_error("AI features are disabled".to_string()));
    }
    let definition = provider_definition(&request.provider_id)?;
    let config =
        load_provider_config(&document, definition, &request.provider_id)?;
    if !config.enabled {
        return Err(input_error(format!("{} is disabled", definition.name)));
    }
    if config.endpoint.trim().is_empty() {
        return Err(input_error(format!(
            "Configure the endpoint for {} before using it",
            definition.name
        )));
    }
    if request.model_id.trim().is_empty() {
        return Err(input_error(
            "Select an AI model before using it".to_string(),
        ));
    }
    match config.protocol {
        AiProtocol::Anthropic => {
            complete_anthropic(definition, &config, &request).await
        }
        AiProtocol::Google => {
            complete_google(definition, &config, &request).await
        }
        AiProtocol::Openai => {
            complete_openai(definition, &config, &request).await
        }
    }
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn test_provider(
    provider_id: String,
    model_id: String,
) -> crate::Result<String> {
    complete_text(AiTextRequest {
        provider_id,
        model_id,
        system_prompt: "Reply with a short plain-text greeting.".to_string(),
        user_prompt: "Hello from Axolotl Legacy".to_string(),
        mode: AiTextMode::Default,
        response_format: AiTextResponseFormat::Text,
    })
    .await
}

fn is_text_model(model: &Value, id: &str, protocol: AiProtocol) -> bool {
    if protocol == AiProtocol::Google
        && let Some(methods) = model
            .get("supportedGenerationMethods")
            .and_then(Value::as_array)
        && !methods
            .iter()
            .filter_map(Value::as_str)
            .any(|method| method == "generateContent")
    {
        return false;
    }
    if let Some(model_type) = model.get("type").and_then(Value::as_str) {
        let model_type = model_type.to_ascii_lowercase();
        if matches!(
            model_type.as_str(),
            "embedding"
                | "image"
                | "tts"
                | "asr"
                | "audio"
                | "video"
                | "realtime"
                | "text2music"
        ) {
            return false;
        }
    }
    if let Some(task) = model
        .pointer("/task/name")
        .or_else(|| model.get("task"))
        .and_then(Value::as_str)
    {
        let task = task.to_ascii_lowercase();
        if !task.contains("text generation")
            && !task.contains("text-generation")
            && !task.contains("chat")
        {
            return false;
        }
    }
    let id = id.to_ascii_lowercase();
    if id.ends_with("-image") || id.contains("-image-") {
        return false;
    }
    ![
        "embedding",
        "embed-",
        "-embed",
        "/embed",
        "rerank",
        "dall-e",
        "gpt-image",
        "imagen",
        "image-generation",
        "nano-banana",
        "stable-diffusion",
        "recraft",
        "flux-",
        "sdxl",
        "whisper",
        "transcri",
        "speech",
        "tts",
        "audio",
        "realtime",
        "moderation",
        "video",
        "sora",
        "veo-",
    ]
    .iter()
    .any(|marker| id.contains(marker))
}

fn discovered_models(
    value: &Value,
    protocol: AiProtocol,
) -> Vec<(String, String)> {
    let values = match protocol {
        AiProtocol::Google => value.get("models"),
        AiProtocol::Openai | AiProtocol::Anthropic => value.get("data"),
    }
    .and_then(Value::as_array)
    .cloned()
    .unwrap_or_default();
    let mut models = values
        .iter()
        .filter_map(|model| {
            let id = model
                .get("id")
                .or_else(|| model.get("name"))
                .and_then(Value::as_str)?;
            let id = id.strip_prefix("models/").unwrap_or(id);
            if !is_text_model(model, id, protocol) {
                return None;
            }
            let name = model
                .get("display_name")
                .or_else(|| model.get("displayName"))
                .or_else(|| model.get("name"))
                .and_then(Value::as_str)
                .map(|name| name.strip_prefix("models/").unwrap_or(name))
                .filter(|name| !name.is_empty())
                .unwrap_or(id);
            Some((id.to_string(), name.to_string()))
        })
        .collect::<Vec<_>>();
    models.sort_by(|left, right| left.0.cmp(&right.0));
    models.dedup_by(|left, right| left.0 == right.0);
    models
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn fetch_models(
    provider_id: String,
) -> crate::Result<Vec<AiProviderModel>> {
    let definition = provider_definition(&provider_id)?;
    if !definition.show_model_fetcher {
        return Err(input_error(format!(
            "{} does not expose model discovery",
            definition.name
        )));
    }
    let config = {
        let state = State::get().await?;
        let document = read_ai_document(&state).await?;
        load_provider_config(&document, definition, &provider_id)?
    };
    if config.endpoint.trim().is_empty() {
        return Err(input_error(format!(
            "Configure the endpoint for {} before fetching models",
            definition.name
        )));
    }
    let key = if provider_id == "openai-chatgpt" {
        openai_auth::access_token().await?
    } else {
        read_credential(&provider_id, API_KEY_CREDENTIAL)?.unwrap_or_default()
    };
    let (endpoint, builder) = match config.protocol {
        AiProtocol::Google => {
            let endpoint = format!(
                "{}/v1beta/models",
                config.endpoint.trim_end_matches('/')
            );
            let mut builder = AI_CLIENT.get(&endpoint);
            if !key.is_empty() {
                builder = builder.header("x-goog-api-key", &key);
            }
            (endpoint, builder)
        }
        AiProtocol::Anthropic => {
            let endpoint = endpoint_with_path(&config.endpoint, "/v1/models");
            let mut builder = AI_CLIENT
                .get(&endpoint)
                .header("anthropic-version", ANTHROPIC_API_VERSION);
            if !key.is_empty() {
                builder = builder.header("x-api-key", &key);
            }
            (endpoint, builder)
        }
        AiProtocol::Openai => {
            let endpoint = endpoint_with_path(&config.endpoint, "/models");
            let mut builder = AI_CLIENT.get(&endpoint);
            if !key.is_empty() {
                builder = builder.bearer_auth(&key);
            }
            (endpoint, builder)
        }
    };
    let value = checked_json(
        builder
            .send()
            .await
            .map_err(|error| ai_network_error(definition.name, error))?,
        definition.name,
    )
    .await?;
    let models = if provider_id == "openai-chatgpt" {
        value["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["visibility"] == "list")
            .filter_map(|m| {
                Some((
                    m["slug"].as_str()?.to_string(),
                    m["display_name"].as_str()?.to_string(),
                ))
            })
            .collect()
    } else {
        discovered_models(&value, config.protocol)
    };
    if models.is_empty() {
        return Err(ErrorKind::OtherError(format!(
            "{} returned no text models from {endpoint}",
            definition.name
        ))
        .into());
    }
    let state = State::get().await?;
    let documents = documents::Documents::new(&state);
    for (id, name) in &models {
        documents::ai::upsert_discovered_model(
            &documents,
            provider_id.clone(),
            id.to_string(),
            name.to_string(),
        )
        .await?;
    }
    load_provider_models(&provider_id).await
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn begin_oauth(
    provider_id: String,
) -> crate::Result<OAuthDeviceCode> {
    Err(input_error(format!(
        "{provider_id} does not support OAuth device authorization"
    )))
}

#[tracing::instrument(skip_all, level = "info")]
pub async fn poll_oauth(_flow_id: Uuid) -> crate::Result<OAuthPollStatus> {
    Err(input_error(
        "OAuth device authorization is not supported".to_string(),
    ))
}

#[tracing::instrument(skip_all, level = "info")]
pub fn disconnect_oauth(provider_id: String) -> crate::Result<()> {
    Err(input_error(format!(
        "{provider_id} does not support OAuth device authorization"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request(
        provider_id: &str,
        model_id: &str,
        mode: AiTextMode,
        response_format: AiTextResponseFormat,
    ) -> AiTextRequest {
        AiTextRequest {
            provider_id: provider_id.to_string(),
            model_id: model_id.to_string(),
            system_prompt: "Translate Minecraft strings.".to_string(),
            user_prompt: "Stone".to_string(),
            mode,
            response_format,
        }
    }

    #[test]
    fn same_model_id_is_isolated_between_legacy_and_custom_instances() {
        let ids = [
            "custom",
            "custom:00000000-0000-4000-8000-000000000001",
            "custom:00000000-0000-4000-8000-000000000002",
        ];
        let mut document = AiDocument::default();
        for id in ids {
            document.models.push(documents::ai::ProviderModel {
                provider_id: id.to_string(),
                model_id: "shared-model".to_string(),
                display_name: id.to_string(),
                enabled: true,
                source: "custom".to_string(),
            });
        }
        for id in ids {
            let models = models_from_document(&document, id);
            assert_eq!(models.len(), 1);
            assert_eq!(models[0].name, id);
        }
    }

    #[test]
    fn custom_instance_ids_resolve_without_accepting_arbitrary_provider_names()
    {
        for id in [
            "custom",
            "custom:00000000-0000-4000-8000-000000000001",
            "custom:00000000-0000-4000-8000-000000000002",
        ] {
            assert_eq!(provider_definition(id).unwrap().id, "custom");
        }
        for id in [
            "custom:",
            "custom:../secret",
            "custom:garbage",
            "openai:00000000-0000-4000-8000-000000000001",
        ] {
            assert!(provider_definition(id).is_err());
        }
    }

    #[test]
    fn catalog_contains_curated_providers_and_custom() {
        assert_eq!(
            PROVIDERS
                .iter()
                .map(|provider| provider.id)
                .collect::<Vec<_>>(),
            [
                "openai-chatgpt",
                "openai",
                "anthropic",
                "google",
                "deepseek",
                "zhipu",
                "stepfun",
                "custom",
            ]
        );
        assert_eq!(
            provider_definition("custom").unwrap().auth_type,
            AiAuthType::None
        );
    }

    #[test]
    fn auth_type_uses_expected_wire_values() {
        assert_eq!(
            serde_json::to_value(AiAuthType::ApiKey).unwrap(),
            json!("apiKey")
        );
        assert_eq!(
            serde_json::to_value(AiAuthType::None).unwrap(),
            json!("none")
        );
    }

    #[test]
    fn saved_rows_of_models_dropped_from_the_catalog_are_ignored() {
        let builtin = [BuiltinModel {
            id: "kept".to_string(),
            name: "Kept".to_string(),
            enabled: true,
        }];
        let saved = |id: &str, name: &str, source: &str| AiProviderModel {
            id: id.to_string(),
            name: name.to_string(),
            enabled: false,
            source: source.to_string(),
        };
        let models = merge_provider_models(
            &builtin,
            vec![
                saved("kept", "Renamed", "builtin"),
                saved("dropped", "Dropped", "builtin"),
                saved("fetched", "Fetched", "remote"),
                saved("added", "Added", "custom"),
            ],
        );
        assert_eq!(
            models
                .iter()
                .map(|model| (model.id.as_str(), model.source.as_str()))
                .collect::<Vec<_>>(),
            [
                ("kept", "builtin"),
                ("added", "custom"),
                ("fetched", "remote")
            ]
        );
        assert_eq!(models[0].name, "Renamed");
        assert!(!models[0].enabled);
    }

    #[test]
    fn bundled_catalog_contains_only_curated_official_text_models() {
        let official_providers = PROVIDERS
            .iter()
            .filter(|provider| {
                provider.id != CUSTOM_PROVIDER_ID
                    && provider.id != "openai-chatgpt"
            })
            .collect::<Vec<_>>();
        assert_eq!(
            BUILTIN_MODEL_CATALOG.providers.len(),
            official_providers.len()
        );
        for provider in official_providers {
            let models =
                BUILTIN_MODEL_CATALOG.providers.get(provider.id).expect(
                    "every official provider should be present in the catalog",
                );
            assert!(!models.is_empty(), "{}", provider.id);
            assert!(
                models.iter().any(|model| model.id == provider.check_model),
                "{} check_model {} missing from bundled catalog",
                provider.id,
                provider.check_model
            );
            let mut model_ids = std::collections::HashSet::new();
            for model in models {
                assert!(!model.id.trim().is_empty());
                assert!(!model.name.trim().is_empty());
                assert!(model_ids.insert(model.id.as_str()));
                assert!(
                    is_text_model(&json!({}), &model.id, provider.protocol),
                    "non-text model {} found in {}",
                    model.id,
                    provider.id
                );
            }
        }
    }

    #[test]
    fn openai_adapter_omits_temperature_and_uses_supported_reasoning_efforts() {
        let gpt6 = openai_chat_body(
            "openai",
            &sample_request(
                "openai",
                "gpt-6.2-astra",
                AiTextMode::Translation,
                AiTextResponseFormat::JsonObject,
            ),
        );
        assert!(gpt6.get("temperature").is_none());
        assert_eq!(gpt6["reasoning_effort"], "low");
        assert_eq!(gpt6["response_format"]["type"], "json_object");

        let o3 = openai_chat_body(
            "openai",
            &sample_request(
                "openai",
                "o3-mini",
                AiTextMode::Translation,
                AiTextResponseFormat::Text,
            ),
        );
        assert!(o3.get("temperature").is_none());
        assert_eq!(o3["reasoning_effort"], "low");

        let gpt4 = openai_chat_body(
            "openai",
            &sample_request(
                "openai",
                "gpt-4.1-mini",
                AiTextMode::Translation,
                AiTextResponseFormat::Text,
            ),
        );
        assert_eq!(gpt4["temperature"], 0);
        assert!(gpt4.get("reasoning_effort").is_none());

        assert!(openai_uses_responses("gpt-5.4-pro"));
        assert!(openai_uses_responses("gpt-5.3-codex"));
        assert!(openai_uses_responses("o3-pro"));
        assert!(!openai_uses_responses("gpt-6.2-astra"));
        assert!(!openai_uses_responses("gpt-5.3-chat-latest"));

        let responses = openai_responses_body(&sample_request(
            "openai",
            "gpt-5.4-pro",
            AiTextMode::Translation,
            AiTextResponseFormat::JsonObject,
        ));
        assert_eq!(responses["reasoning"]["effort"], "medium");
        assert_eq!(responses["text"]["format"]["type"], "json_object");
        assert_eq!(responses["store"], false);
    }

    #[test]
    fn anthropic_adapter_handles_adaptive_and_legacy_models() {
        let modern = anthropic_body(&sample_request(
            "anthropic",
            "claude-sonnet-5-5",
            AiTextMode::Translation,
            AiTextResponseFormat::JsonObject,
        ));
        assert!(modern.get("temperature").is_none());
        assert!(modern.get("thinking").is_none());
        assert_eq!(modern["output_config"]["effort"], "low");
        assert_eq!(modern["max_tokens"], 8192);
        assert!(
            modern["system"]
                .as_str()
                .unwrap()
                .to_ascii_lowercase()
                .contains("json")
        );

        let opus_47 = anthropic_body(&sample_request(
            "anthropic",
            "claude-opus-4-7",
            AiTextMode::Default,
            AiTextResponseFormat::Text,
        ));
        assert!(opus_47.get("temperature").is_none());
        assert!(opus_47.get("output_config").is_none());

        let legacy = anthropic_body(&sample_request(
            "anthropic",
            "claude-sonnet-4-6",
            AiTextMode::Translation,
            AiTextResponseFormat::Text,
        ));
        assert_eq!(legacy["temperature"], 0);
        assert_eq!(legacy["thinking"]["type"], "disabled");

        assert!(anthropic_is_adaptive_only("claude-opus-5"));
        assert!(anthropic_is_adaptive_only("claude-fable-5-2"));
        assert!(anthropic_is_adaptive_only("claude-opus-4-7"));
        assert!(!anthropic_is_adaptive_only("claude-sonnet-4-6"));
        assert!(!anthropic_is_adaptive_only("claude-haiku-4-5-20251001"));
        assert!(!anthropic_is_adaptive_only("claude-3-7-sonnet-20250219"));

        let parsed = anthropic_content(
            &json!({
                "content": [
                    { "type": "thinking", "thinking": "hidden" },
                    { "type": "text", "text": "Hello " },
                    { "type": "text", "text": "world" }
                ]
            }),
            "Anthropic",
        )
        .unwrap();
        assert_eq!(parsed, "Hello world");
    }

    #[test]
    fn google_adapter_matches_generation_thinking_rules_and_skips_thoughts() {
        let g4 = google_generation_config(&sample_request(
            "google",
            "gemini-4-carbon",
            AiTextMode::Translation,
            AiTextResponseFormat::JsonObject,
        ));
        assert_eq!(g4["responseMimeType"], "application/json");
        assert_eq!(g4["thinkingConfig"]["thinkingLevel"], "LOW");
        assert!(g4["thinkingConfig"].get("thinkingBudget").is_none());

        let g3 = google_generation_config(&sample_request(
            "google",
            "gemini-3.8-flash",
            AiTextMode::Translation,
            AiTextResponseFormat::Text,
        ));
        assert_eq!(g3["thinkingConfig"]["thinkingLevel"], "LOW");

        let g25_pro = google_generation_config(&sample_request(
            "google",
            "gemini-2.5-pro",
            AiTextMode::Translation,
            AiTextResponseFormat::Text,
        ));
        assert_eq!(g25_pro["thinkingConfig"]["thinkingBudget"], 128);

        let g25_flash = google_generation_config(&sample_request(
            "google",
            "gemini-2.5-flash",
            AiTextMode::Translation,
            AiTextResponseFormat::Text,
        ));
        assert_eq!(g25_flash["thinkingConfig"]["thinkingBudget"], 0);

        let gemma = google_generation_config(&sample_request(
            "google",
            "gemma-4-31b-it",
            AiTextMode::Translation,
            AiTextResponseFormat::Text,
        ));
        assert!(gemma.get("thinkingConfig").is_none());

        let parsed = google_content(
            &json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            { "thought": true, "text": "internal thought" },
                            { "text": "Visible " },
                            { "text": "answer" }
                        ]
                    }
                }]
            }),
            "Google Gemini",
        )
        .unwrap();
        assert_eq!(parsed, "Visible answer");
    }

    #[test]
    fn deepseek_zhipu_and_stepfun_adapters_follow_official_specs() {
        let ds = openai_chat_body(
            "deepseek",
            &sample_request(
                "deepseek",
                "deepseek-flash",
                AiTextMode::Translation,
                AiTextResponseFormat::JsonObject,
            ),
        );
        assert_eq!(ds["thinking"]["type"], "disabled");
        assert_eq!(ds["response_format"]["type"], "json_object");

        let ds_reasoner = openai_chat_body(
            "deepseek",
            &sample_request(
                "deepseek",
                "deepseek-reasoner",
                AiTextMode::Default,
                AiTextResponseFormat::Text,
            ),
        );
        assert!(ds_reasoner.get("temperature").is_none());

        let glm53 = openai_chat_body(
            "zhipu",
            &sample_request(
                "zhipu",
                "glm-5.3-flash",
                AiTextMode::Translation,
                AiTextResponseFormat::JsonObject,
            ),
        );
        assert!(glm53.get("thinking").is_none());
        assert_eq!(glm53["reasoning_effort"], "low");
        assert_eq!(glm53["do_sample"], false);
        assert!(glm53.get("temperature").is_none());
        assert!(
            glm53["messages"][0]["content"]
                .as_str()
                .unwrap()
                .to_ascii_lowercase()
                .contains("json")
        );

        let glm47 = openai_chat_body(
            "zhipu",
            &sample_request(
                "zhipu",
                "glm-4.7-flash",
                AiTextMode::Translation,
                AiTextResponseFormat::Text,
            ),
        );
        assert_eq!(glm47["thinking"]["type"], "disabled");

        let step = openai_chat_body(
            "stepfun",
            &sample_request(
                "stepfun",
                "step-3.7-flash",
                AiTextMode::Translation,
                AiTextResponseFormat::Text,
            ),
        );
        assert_eq!(step["reasoning_effort"], "low");
    }

    #[test]
    fn extracts_openai_chat_and_responses_text() {
        assert_eq!(
            openai_content(
                &json!({ "choices": [{ "message": { "content": "chat" } }] })
            ),
            Some("chat".to_string())
        );
        assert_eq!(
            openai_content(
                &json!({ "output": [{ "content": [{ "text": "response" }] }] })
            ),
            Some("response".to_string())
        );
    }

    #[test]
    fn model_fetch_parsers_and_filters_match_protocols() {
        assert_eq!(
            discovered_models(
                &json!({
                    "data": [
                        { "id": "text-embedding-3-small" },
                        { "id": "image-model", "type": "image" },
                        { "id": "gemini-3.1-flash-image" },
                        { "id": "gemini-nano-banana-2.1" },
                        { "id": "chat-model", "type": "chat", "display_name": "Chat" },
                        { "id": "llama", "task": "text-generation" }
                    ]
                }),
                AiProtocol::Openai
            ),
            vec![
                ("chat-model".to_string(), "Chat".to_string()),
                ("llama".to_string(), "llama".to_string()),
            ]
        );
        assert_eq!(
            discovered_models(
                &json!({
                    "models": [
                        {
                            "name": "models/gemini-3.8-flash",
                            "displayName": "Gemini 3.8 Flash",
                            "supportedGenerationMethods": ["generateContent"]
                        },
                        {
                            "name": "models/text-embedding-004",
                            "supportedGenerationMethods": ["embedContent"]
                        }
                    ]
                }),
                AiProtocol::Google
            ),
            vec![(
                "gemini-3.8-flash".to_string(),
                "Gemini 3.8 Flash".to_string()
            )]
        );
    }
}
