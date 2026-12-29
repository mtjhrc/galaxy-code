//! Process-local CLI options for the settings file owned by the active role.
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use toml::Table;
use toml::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Backend,
    Tui,
}

struct Settings {
    role: Role,
    path: Option<PathBuf>,
    overrides: Table,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

pub fn configure(role: Role, path: Option<PathBuf>, args: &[String]) -> io::Result<()> {
    let path = path.map(std::path::absolute).transpose()?;
    let overrides = parse(args)?;
    SETTINGS
        .set(Settings {
            role,
            path,
            overrides,
        })
        .map_err(|_| io::Error::other("settings already initialized"))
}

pub(super) fn directory() -> Option<PathBuf> {
    SETTINGS.get()?.path.as_ref()?.parent().map(Path::to_owned)
}

impl Role {
    pub fn file(self, dir: &Path, default_name: &str) -> PathBuf {
        SETTINGS
            .get()
            .filter(|s| s.role == self)
            .and_then(|s| s.path.clone())
            .unwrap_or_else(|| dir.join(default_name))
    }

    pub fn apply(self, table: &mut Table) {
        if let Some(settings) = SETTINGS.get().filter(|s| s.role == self) {
            merge(table, &settings.overrides);
        }
    }
}

fn merge(table: &mut Table, overrides: &Table) {
    for (key, value) in overrides {
        match (table.get_mut(key), value) {
            (Some(Value::Table(current)), Value::Table(nested)) => merge(current, nested),
            _ => {
                table.insert(key.clone(), value.clone());
            }
        }
    }
}

fn parse(args: &[String]) -> io::Result<Table> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected -c key=value with a lowercase setting and a TOML value or bare string",
        )
    };
    let mut overrides = Table::new();
    for arg in args {
        let (key, raw) = arg.split_once('=').ok_or_else(invalid)?;
        let raw = raw.trim();
        if key.trim().is_empty() || raw.is_empty() || arg.contains(['\n', '\r']) {
            return Err(invalid());
        }
        let entry = arg.parse::<Table>().or_else(|_| {
            if raw
                .chars()
                .all(|c| c.is_alphanumeric() || "_-./:@()".contains(c))
            {
                format!("{key}={}", Value::String(raw.into()))
                    .parse::<Table>()
                    .map_err(|_| invalid())
            } else {
                Err(invalid())
            }
        })?;
        let first = entry.keys().next().ok_or_else(invalid)?;
        if entry.len() != 1 || first != &first.to_ascii_lowercase() {
            return Err(invalid());
        }
        merge(&mut overrides, &entry);
    }
    Ok(overrides)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn overrides_are_ordered_and_preserve_unrelated_keys() -> io::Result<()> {
        let mut base: Table = "model = 'previous'\n[tools.default]\nread = true"
            .parse()
            .unwrap();
        let changes = parse(&[
            "model=one".into(),
            "model=lab/two".into(),
            "tools.default.write=false".into(),
            r#"tools.providers."Case.ID".default.edit=true"#.into(),
        ])?;
        merge(&mut base, &changes);
        let expected: Table = "model = 'lab/two'\n[tools.default]\nread = true\nwrite = false\n[tools.providers.'Case.ID'.default]\nedit = true".parse().unwrap();
        assert_eq!(base, expected);
        for bad in ["missing", "=x", "KEY=42", "a=", "a=[", "a=1\nb=2"] {
            assert!(parse(&[bad.into()]).is_err());
        }
        Ok(())
    }
}
