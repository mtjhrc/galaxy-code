use anyhow::Context;
use anyhow::Result;
use tracing_appender::rolling::Rotation;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::Registry;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

#[cfg(feature = "otel")]
use glxy::otel::otlp;
use glxy::tracing::langfuse_layer;

const DEFAULT_FILTER: &str = "warn,mcp_client=info,glxy=info,glxy_cli=info";

/// Install the file logger and any configured telemetry layers at process startup.
pub fn setup_logging(name: Option<&str>) -> Result<()> {
    let log_dir = glxy::logging::prepare_log_directory("cli", true)?;
    let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
    let log_filename = match name {
        Some(name) => format!("{timestamp}-{name}.log"),
        None => format!("{timestamp}.log"),
    };
    let file_appender = tracing_appender::rolling::RollingFileAppender::builder()
        .rotation(Rotation::NEVER)
        .filename_prefix(log_filename)
        .build(log_dir)?;
    let env_filter = match std::env::var(EnvFilter::DEFAULT_ENV) {
        Ok(filter) => EnvFilter::try_new(filter)?,
        Err(std::env::VarError::NotPresent) => EnvFilter::try_new(DEFAULT_FILTER)?,
        Err(err) => return Err(err.into()),
    };
    let file_layer = fmt::layer()
        .with_writer(file_appender)
        .with_ansi(false)
        .json()
        .with_filter(env_filter);
    let mut layers = vec![file_layer.boxed()];

    #[cfg(feature = "otel")]
    layers.extend(otlp::init_otlp_layers(glxy::config::Config::global()));

    if let Some(langfuse) = langfuse_layer::create_langfuse_observer() {
        layers.push(langfuse.with_filter(LevelFilter::DEBUG).boxed());
    }

    Registry::default()
        .with(layers)
        .try_init()
        .context("Failed to set global subscriber")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_filter_avoids_debug_by_default() {
        let filter = EnvFilter::try_new(DEFAULT_FILTER).unwrap().to_string();
        assert!(!filter.contains("mcp_client=debug"));
        assert!(!filter.contains("glxy=debug"));
        assert!(filter.contains("mcp_client=info"));
        assert!(filter.contains("glxy=info"));
        assert!(filter.contains("glxy_cli=info"));
    }
}
