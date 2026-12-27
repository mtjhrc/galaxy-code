use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

/// Resolves `path` against `base` without touching the filesystem: `.` and
/// `..` are folded, and `~` is not expanded because the session server does
/// not know the executor's home directory.
pub(crate) fn resolve(base: &Path, path: &str) -> PathBuf {
    let mut resolved = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::CurDir => {}
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                resolved.push(component);
            }
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn resolves_relative_and_absolute_paths() {
        let base = Path::new("/work/project");
        let cases = [
            ("src/lib.rs", "/work/project/src/lib.rs"),
            ("./src/../README.md", "/work/project/README.md"),
            ("..", "/work"),
            ("../../..", "/"),
            ("/etc/hosts", "/etc/hosts"),
            ("/a/./b/../c", "/a/c"),
        ];
        let resolved: Vec<(&str, PathBuf)> = cases
            .iter()
            .map(|(path, _)| (*path, resolve(base, path)))
            .collect();
        let expected: Vec<(&str, PathBuf)> = cases
            .iter()
            .map(|(path, want)| (*path, PathBuf::from(want)))
            .collect();
        assert_eq!(resolved, expected);
    }
}
