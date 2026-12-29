pub mod settings;
use dirs::home_dir;
use std::path::PathBuf;

/// Directory for Galaxy settings shared by independently launched processes.
pub fn galaxy_config_dir() -> std::io::Result<PathBuf> {
    if let Some(dir) = settings::directory() {
        return Ok(dir);
    }
    dirs::config_dir()
        .map(|dir| dir.join("galaxy"))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "Could not find configuration directory",
            )
        })
}

/// TUI data lives in the user's home independently of backend settings.
pub fn find_galaxy_code_home() -> std::io::Result<PathBuf> {
    home_dir().map(|dir| dir.join(".glxy")).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Could not find home directory",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn data_and_configuration_are_separate() -> std::io::Result<()> {
        assert_eq!(find_galaxy_code_home()?, home_dir().unwrap().join(".glxy"));
        assert_eq!(
            galaxy_config_dir()?,
            dirs::config_dir().unwrap().join("galaxy")
        );
        Ok(())
    }
}
