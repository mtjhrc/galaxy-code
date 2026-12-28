use dirs::home_dir;
use std::path::PathBuf;

/// Directory for Galaxy settings shared by independently launched processes.
/// GALAXY_PATH_ROOT relocates the entire installation for isolated runs.
pub fn galaxy_config_dir() -> std::io::Result<PathBuf> {
    if let Some(root) = std::env::var_os("GALAXY_PATH_ROOT") {
        return Ok(PathBuf::from(root).join("config"));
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

/// Returns the path to the TUI data directory, which can be
/// specified by the `GLXY_HOME` environment variable. If not set, defaults to
/// `~/.glxy`.
///
/// - If `GLXY_HOME` is set, the value must exist and be a directory. The
///   value will be canonicalized and this function will Err otherwise.
/// - If `GLXY_HOME` is not set, this function does not verify that the
///   directory exists.
pub fn find_galaxy_code_home() -> std::io::Result<PathBuf> {
    let galaxy_code_home_env = std::env::var("GLXY_HOME")
        .ok()
        .filter(|val| !val.is_empty())
        .or_else(|| {
            std::env::var("CODEX_HOME")
                .ok()
                .filter(|val| !val.is_empty())
        });
    find_galaxy_code_home_from_env(galaxy_code_home_env.as_deref())
}

fn find_galaxy_code_home_from_env(galaxy_code_home_env: Option<&str>) -> std::io::Result<PathBuf> {
    // Honor the configured home environment variable when it is set so users
    // (and tests) can override the default location.
    match galaxy_code_home_env {
        Some(val) => {
            let path = PathBuf::from(val);
            let metadata = std::fs::metadata(&path).map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("GLXY_HOME points to {val:?}, but that path does not exist"),
                ),
                _ => std::io::Error::new(
                    err.kind(),
                    format!("failed to read GLXY_HOME {val:?}: {err}"),
                ),
            })?;

            if !metadata.is_dir() {
                Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("GLXY_HOME points to {val:?}, but that path is not a directory"),
                ))
            } else {
                path.canonicalize().map_err(|err| {
                    std::io::Error::new(
                        err.kind(),
                        format!("failed to canonicalize GLXY_HOME {val:?}: {err}"),
                    )
                })
            }
        }
        None => {
            let mut p = home_dir().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Could not find home directory",
                )
            })?;
            p.push(".glxy");
            Ok(p)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::find_galaxy_code_home_from_env;
    use dirs::home_dir;
    use pretty_assertions::assert_eq;
    use std::fs;
    use std::io::ErrorKind;
    use tempfile::TempDir;

    #[test]
    fn find_galaxy_code_home_env_missing_path_is_fatal() {
        let temp_home = TempDir::new().expect("temp home");
        let missing = temp_home.path().join("missing-galaxy-code-home");
        let missing_str = missing
            .to_str()
            .expect("missing glxy home path should be valid utf-8");

        let err = find_galaxy_code_home_from_env(Some(missing_str)).expect_err("missing GLXY_HOME");
        assert_eq!(err.kind(), ErrorKind::NotFound);
        assert!(
            err.to_string().contains("GLXY_HOME"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn find_galaxy_code_home_env_file_path_is_fatal() {
        let temp_home = TempDir::new().expect("temp home");
        let file_path = temp_home.path().join("galaxy-code-home.txt");
        fs::write(&file_path, "not a directory").expect("write temp file");
        let file_str = file_path
            .to_str()
            .expect("file glxy home path should be valid utf-8");

        let err = find_galaxy_code_home_from_env(Some(file_str)).expect_err("file GLXY_HOME");
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
        assert!(
            err.to_string().contains("not a directory"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn find_galaxy_code_home_env_valid_directory_canonicalizes() {
        let temp_home = TempDir::new().expect("temp home");
        let temp_str = temp_home
            .path()
            .to_str()
            .expect("temp glxy home path should be valid utf-8");

        let resolved = find_galaxy_code_home_from_env(Some(temp_str)).expect("valid GLXY_HOME");
        let expected = temp_home
            .path()
            .canonicalize()
            .expect("canonicalize temp home");
        assert_eq!(resolved, expected);
    }

    #[test]
    fn find_galaxy_code_home_without_env_uses_default_home_dir() {
        let resolved = find_galaxy_code_home_from_env(/*galaxy_code_home_env*/ None)
            .expect("default GLXY_HOME");
        let mut expected = home_dir().expect("home dir");
        expected.push(".glxy");
        assert_eq!(resolved, expected);
    }
}
