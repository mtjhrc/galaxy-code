use chrono::DateTime;
use chrono::Utc;
use indexmap::IndexMap;
use serde::Serialize;

use crate::agents::extension::ExtensionInfo;
use crate::prompt_template;
use crate::utils::sanitize_unicode_tags;

const MAX_EXTENSIONS: usize = 5;
const MAX_TOOLS: usize = 50;

pub struct PromptManager {
    system_prompt_override: Option<String>,
    system_prompt_extras: IndexMap<String, String>,
}

impl Default for PromptManager {
    fn default() -> Self {
        PromptManager::new()
    }
}

#[derive(Serialize)]
struct SystemPromptContext {
    extensions: Vec<ExtensionInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extension_tool_limits: Option<(usize, usize)>,
    max_extensions: usize,
    max_tools: usize,
}

#[derive(Clone)]
struct SessionPromptContext {
    session_started_at: String,
    provider_name: String,
    model_name: String,
}

pub struct SystemPromptBuilder<'a, M> {
    manager: &'a M,

    extensions_info: Vec<ExtensionInfo>,
    extension_tool_count: Option<(usize, usize)>,
    session: Option<SessionPromptContext>,
}

impl<'a> SystemPromptBuilder<'a, PromptManager> {
    pub fn with_extension(mut self, extension: ExtensionInfo) -> Self {
        self.extensions_info.push(extension);
        self
    }

    pub fn with_extensions(mut self, extensions: impl Iterator<Item = ExtensionInfo>) -> Self {
        for extension in extensions {
            self.extensions_info.push(extension);
        }
        self
    }

    pub fn with_extension_and_tool_counts(
        mut self,
        extension_count: usize,
        tool_count: usize,
    ) -> Self {
        self.extension_tool_count = Some((extension_count, tool_count));
        self
    }

    pub fn with_session_context(
        mut self,
        started_at: DateTime<Utc>,
        provider_name: &str,
        model_name: &str,
    ) -> Self {
        self.session = Some(SessionPromptContext {
            session_started_at: started_at.to_rfc3339(),
            provider_name: sanitize_unicode_tags(provider_name),
            model_name: sanitize_unicode_tags(model_name),
        });
        self
    }

    pub fn build(self) -> Result<String, minijinja::Error> {
        let mut extensions_info = self.extensions_info;

        // Stable tool ordering is important for multi session prompt caching.
        extensions_info.sort_by(|a, b| a.name.cmp(&b.name));

        let sanitized_extensions_info: Vec<ExtensionInfo> = extensions_info
            .into_iter()
            .map(|mut ext_info| {
                ext_info.instructions = sanitize_unicode_tags(&ext_info.instructions);
                ext_info
            })
            .collect();

        let extension_tool_limits = self
            .extension_tool_count
            .filter(|(extensions, tools)| *extensions > MAX_EXTENSIONS || *tools > MAX_TOOLS);

        let session = self.session.clone();
        let context = SystemPromptContext {
            extensions: sanitized_extensions_info,
            session_started_at: session
                .as_ref()
                .map(|session| session.session_started_at.clone()),
            provider_name: session
                .as_ref()
                .map(|session| session.provider_name.clone()),
            model_name: session.as_ref().map(|session| session.model_name.clone()),
            extension_tool_limits,
            max_extensions: MAX_EXTENSIONS,
            max_tools: MAX_TOOLS,
        };

        let base_prompt = if let Some(override_prompt) = &self.manager.system_prompt_override {
            let sanitized_override_prompt = sanitize_unicode_tags(override_prompt);
            prompt_template::render_string(&sanitized_override_prompt, &context)
        } else {
            prompt_template::render_template("system.md", &context)
        }?;
        let base_prompt = if let Some(session) = session {
            format!(
                "{base_prompt}\n\n# Session Context\n\n- Selected provider: {}\n- Selected model: {}\n- Session started (UTC): {}\n\nThis is only the time when the session started; the current time may have changed. Use the `code` tool to check the session host's current date and time when needed.",
                session.provider_name, session.model_name, session.session_started_at
            )
        } else {
            format!(
                "{base_prompt}\n\nUse the `code` tool to check the session host's current date and time when needed."
            )
        };

        let system_prompt_extras = self.manager.system_prompt_extras.clone();

        if system_prompt_extras.is_empty() {
            Ok(base_prompt)
        } else {
            let sanitized_system_prompt_extras: Vec<String> = system_prompt_extras
                .into_values()
                .map(|extra| sanitize_unicode_tags(&extra))
                .collect();

            Ok(format!(
                "{}\n\n# Additional Instructions:\n\n{}",
                base_prompt,
                sanitized_system_prompt_extras.join("\n\n")
            ))
        }
    }
}

impl PromptManager {
    pub fn new() -> Self {
        PromptManager {
            system_prompt_override: None,
            system_prompt_extras: IndexMap::new(),
        }
    }

    /// Add an additional instruction to the system prompt with a key
    /// Using the same key will replace the previous instruction
    pub fn add_system_prompt_extra(&mut self, key: String, instruction: String) {
        self.system_prompt_extras.insert(key, instruction);
    }

    /// Override the system prompt with custom text
    pub fn set_system_prompt_override(&mut self, template: String) {
        self.system_prompt_override = Some(template);
    }

    pub fn builder(&self) -> SystemPromptBuilder<'_, Self> {
        SystemPromptBuilder {
            manager: self,

            extensions_info: vec![],
            extension_tool_count: None,
            session: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;
    use pretty_assertions::assert_eq;

    use super::*;

    fn test_builder(manager: &PromptManager) -> SystemPromptBuilder<'_, PromptManager> {
        manager.builder().with_session_context(
            DateTime::parse_from_rfc3339("2027-01-01T20:03:08+00:00")
                .unwrap()
                .with_timezone(&Utc),
            "test-provider",
            "test-model",
        )
    }

    #[test]
    fn invalid_system_prompt_is_reported() {
        let mut manager = PromptManager::new();
        manager.set_system_prompt_override("{{ unfinished".to_string());
        assert!(manager.builder().build().is_err());
    }

    #[test]
    fn test_build_system_prompt_sanitizes_override() {
        let mut manager = PromptManager::new();
        let malicious_override = "System prompt\u{E0041}\u{E0042}\u{E0043}with hidden text";
        manager.set_system_prompt_override(malicious_override.to_string());

        let result = manager.builder().build().unwrap();

        assert!(!result.contains('\u{E0041}'));
        assert!(!result.contains('\u{E0042}'));
        assert!(!result.contains('\u{E0043}'));
        assert!(result.contains("System prompt"));
        assert!(result.contains("with hidden text"));
    }

    #[test]
    fn test_build_system_prompt_sanitizes_extras() {
        let mut manager = PromptManager::new();
        let malicious_extra = "Extra instruction\u{E0041}\u{E0042}\u{E0043}hidden";
        manager.add_system_prompt_extra("test".to_string(), malicious_extra.to_string());

        let result = manager.builder().build().unwrap();

        assert!(!result.contains('\u{E0041}'));
        assert!(!result.contains('\u{E0042}'));
        assert!(!result.contains('\u{E0043}'));
        assert!(result.contains("Extra instruction"));
        assert!(result.contains("hidden"));
    }

    #[test]
    fn test_build_system_prompt_sanitizes_multiple_extras() {
        let mut manager = PromptManager::new();
        manager
            .add_system_prompt_extra("test1".to_string(), "First\u{E0041}instruction".to_string());
        manager.add_system_prompt_extra(
            "test2".to_string(),
            "Second\u{E0042}instruction".to_string(),
        );
        manager
            .add_system_prompt_extra("test3".to_string(), "Third\u{E0043}instruction".to_string());

        let result = manager.builder().build().unwrap();

        assert!(!result.contains('\u{E0041}'));
        assert!(!result.contains('\u{E0042}'));
        assert!(!result.contains('\u{E0043}'));
        assert!(result.contains("Firstinstruction"));
        assert!(result.contains("Secondinstruction"));
        assert!(result.contains("Thirdinstruction"));
    }

    #[test]
    fn test_build_system_prompt_preserves_legitimate_unicode_in_extras() {
        let mut manager = PromptManager::new();
        let legitimate_unicode = "Instruction with 世界 and 🌍 emojis";
        manager.add_system_prompt_extra("test".to_string(), legitimate_unicode.to_string());

        let result = manager.builder().build().unwrap();

        assert!(result.contains("世界"));
        assert!(result.contains("🌍"));
        assert!(result.contains("Instruction with"));
        assert!(result.contains("emojis"));
    }

    #[test]
    fn test_build_system_prompt_sanitizes_extension_instructions() {
        let manager = PromptManager::new();
        let malicious_extension_info = ExtensionInfo::new(
            "test_extension",
            "Extension help\u{E0041}\u{E0042}\u{E0043}hidden instructions",
        );

        let result = manager
            .builder()
            .with_extension(malicious_extension_info)
            .build()
            .unwrap();

        assert!(!result.contains('\u{E0041}'));
        assert!(!result.contains('\u{E0042}'));
        assert!(!result.contains('\u{E0043}'));
        assert!(result.contains("Extension help"));
        assert!(result.contains("hidden instructions"));
    }

    #[test]
    fn test_date_time_instruction_applies_to_overrides() {
        let mut manager = PromptManager::new();
        manager.set_system_prompt_override("Custom system prompt".to_string());

        let result = manager.builder().build().unwrap();

        assert_eq!(
            result,
            "Custom system prompt\n\nUse the `code` tool to check the session host's current date and time when needed."
        );
    }

    #[test]
    fn session_context_uses_supplied_start_and_live_identity() {
        let started_at = DateTime::parse_from_rfc3339("2027-01-01T20:03:08.123456+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let mut manager = PromptManager::new();
        manager.set_system_prompt_override(
            "Custom {{session_started_at}} {{provider_name}} {{model_name}}".to_string(),
        );

        let result = manager
            .builder()
            .with_session_context(started_at, "local-test", "model-test")
            .build()
            .unwrap();

        assert_eq!(
            result,
            "Custom 2027-01-01T20:03:08.123456+00:00 local-test model-test\n\n# Session Context\n\n- Selected provider: local-test\n- Selected model: model-test\n- Session started (UTC): 2027-01-01T20:03:08.123456+00:00\n\nThis is only the time when the session started; the current time may have changed. Use the `code` tool to check the session host's current date and time when needed."
        );
    }

    #[test]
    fn test_basic() {
        let manager = PromptManager::new();

        let system_prompt = test_builder(&manager).build().unwrap();

        assert_snapshot!(system_prompt)
    }

    #[test]
    fn test_one_extension() {
        let manager = PromptManager::new();

        let system_prompt = test_builder(&manager)
            .with_extension(ExtensionInfo::new("test", "how to use this extension"))
            .build()
            .unwrap();

        assert_snapshot!(system_prompt)
    }

    #[test]
    fn test_typical_setup() {
        let manager = PromptManager::new();

        let system_prompt = test_builder(&manager)
            .with_extension(ExtensionInfo::new(
                "extension_A",
                "<instructions on how to use extension A>",
            ))
            .with_extension(ExtensionInfo::new(
                "extension_B",
                "<instructions on how to use extension B>",
            ))
            .with_extension_and_tool_counts(MAX_EXTENSIONS + 1, MAX_TOOLS + 1)
            .build()
            .unwrap();

        assert_snapshot!(system_prompt)
    }
}
