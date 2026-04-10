pub mod cache;
pub mod collaboration_mode_presets;
pub mod config;
pub mod manager;
pub mod model_info;
pub mod model_presets;

pub use config::ModelsManagerConfig;
pub use galaxy_code_app_server_protocol::AuthMode;
pub use galaxy_code_login::AuthCredentialsStoreMode;
pub use galaxy_code_login::AuthManager;
pub use galaxy_code_login::CodexAuth;
pub use galaxy_code_model_provider_info::ModelProviderInfo;
pub use galaxy_code_model_provider_info::WireApi;

/// Load the bundled model catalog shipped with `galaxy-code-models-manager`.
pub fn bundled_models_response()
-> std::result::Result<galaxy_code_protocol::openai_models::ModelsResponse, serde_json::Error> {
    serde_json::from_str(include_str!("../models.json"))
}

/// Convert the client version string to a whole version string (e.g. "1.2.3-alpha.4" -> "1.2.3").
pub fn client_version_to_whole() -> String {
    format!(
        "{}.{}.{}",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    )
}
