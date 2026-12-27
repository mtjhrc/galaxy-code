//! Single-file update patches. Validate the entire patch before resolving a
//! path. All hunks match against the original text, and only the completed
//! result can be written back to a file or editor draft.

use anyhow::anyhow;
use anyhow::bail;
use anyhow::ensure;
use anyhow::Result;

pub(super) struct Patch<'a> {
    pub path: &'a str,
    hunks: Vec<Hunk<'a>>,
}

#[derive(Default)]
struct Hunk<'a> {
    anchor: Option<&'a str>,
    before: Vec<&'a str>,
    after: Vec<&'a str>,
    at_end: bool,
}

impl<'a> Patch<'a> {
    pub fn parse(patch: &'a str) -> Result<Self> {
        let mut lines = patch.lines();
        ensure!(
            lines.next() == Some("*** Begin Patch"),
            "Expected *** Begin Patch"
        );
        ensure!(
            lines.next_back() == Some("*** End Patch"),
            "Expected *** End Patch"
        );
        let path = lines
            .next()
            .and_then(|line| line.strip_prefix("*** Update File: "))
            .filter(|path| !path.trim().is_empty())
            .ok_or_else(|| anyhow!("Expected one *** Update File: <path>"))?;

        let mut hunks = Vec::new();
        let mut lines = lines.peekable();
        while let Some(header) = lines.next() {
            let anchor = if header == "@@" {
                None
            } else {
                Some(
                    header
                        .strip_prefix("@@ ")
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            anyhow!("Expected @@ or @@ <anchor> in a single-file update")
                        })?,
                )
            };
            let mut hunk = Hunk {
                anchor,
                ..Hunk::default()
            };
            while let Some(&line) = lines.peek() {
                if line.starts_with("@@") {
                    break;
                }
                lines.next();
                if line == "*** End of File" {
                    ensure!(
                        lines.peek().is_none(),
                        "Expected the final hunk before *** End of File"
                    );
                    hunk.at_end = true;
                    break;
                }
                if let Some(text) = line.strip_prefix(' ') {
                    hunk.before.push(text);
                    hunk.after.push(text);
                } else if let Some(text) = line.strip_prefix('-') {
                    hunk.before.push(text);
                } else if let Some(text) = line.strip_prefix('+') {
                    hunk.after.push(text);
                } else {
                    bail!("Expected a context, removal or addition line in a single-file update");
                }
            }
            ensure!(hunk.before != hunk.after, "Patch hunk has no changes");
            hunks.push(hunk);
        }
        ensure!(!hunks.is_empty(), "Expected at least one patch hunk");
        Ok(Self { path, hunks })
    }

    pub fn apply(&self, original: &str) -> Result<String> {
        let lines: Vec<_> = original.lines().collect();
        let raw: Vec<_> = original.split_inclusive('\n').collect();
        let mut output = String::new();
        let mut cursor = 0;
        for (index, hunk) in self.hunks.iter().enumerate() {
            let number = index + 1;
            let mut start = cursor;
            if let Some(anchor) = hunk.anchor {
                let mut anchors = lines[cursor..]
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| **line == anchor);
                let (offset, _) = anchors
                    .next()
                    .ok_or_else(|| anyhow!("Hunk {number} anchor not found"))?;
                ensure!(
                    anchors.next().is_none(),
                    "Hunk {number} anchor is ambiguous"
                );
                start += offset + 1;
            }
            let len = hunk.before.len();
            let position = if len == 0 {
                ensure!(
                    lines.is_empty() || hunk.at_end || hunk.anchor.is_some(),
                    "Hunk {number} needs context or an explicit insertion point"
                );
                if hunk.at_end {
                    lines.len()
                } else {
                    start
                }
            } else {
                let mut matches =
                    lines[start..]
                        .windows(len)
                        .enumerate()
                        .filter(|(offset, window)| {
                            (!hunk.at_end || start + offset + len == lines.len())
                                && *window == hunk.before.as_slice()
                        });
                let (offset, _) = matches
                    .next()
                    .ok_or_else(|| anyhow!("No exact match for hunk {number}"))?;
                ensure!(
                    matches.next().is_none(),
                    "Hunk {number} is ambiguous, add more context"
                );
                start + offset
            };

            for line in &raw[cursor..position] {
                output.push_str(line);
            }
            cursor = position + len;
            let newline = if raw
                .get(position)
                .or_else(|| raw.first())
                .is_some_and(|line| line.ends_with("\r\n"))
            {
                "\r\n"
            } else {
                "\n"
            };
            if !hunk.after.is_empty() && !output.is_empty() && !output.ends_with('\n') {
                output.push_str(newline);
            }
            for (i, line) in hunk.after.iter().enumerate() {
                output.push_str(line);
                if i + 1 < hunk.after.len()
                    || cursor < lines.len()
                    || original.is_empty()
                    || original.ends_with('\n')
                {
                    output.push_str(newline);
                }
            }
        }
        for line in &raw[cursor..] {
            output.push_str(line);
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn updates_the_original_in_order_preserving_line_endings() -> Result<()> {
        let patch = Patch::parse("*** Begin Patch\n*** Update File: editor://a1/todo\n@@\n one\n-two\n+three\n@@\n-three\n+four\n*** End Patch\n")?;
        assert_eq!(patch.path, "editor://a1/todo");
        assert_eq!(
            patch.apply("one\r\ntwo\r\nthree\r\n")?,
            "one\r\nthree\r\nfour\r\n"
        );
        assert_eq!(patch.apply("one\ntwo\nthree")?, "one\nthree\nfour");
        assert!(patch.apply("one\ntwo\nother").is_err());
        Ok(())
    }

    #[test]
    fn refuses_ambiguous_or_partial_line_matches() -> Result<()> {
        let patch =
            Patch::parse("*** Begin Patch\n*** Update File: foo\n@@\n-old\n+new\n*** End Patch")?;
        assert!(patch.apply("old\nold\n").is_err());
        assert!(patch.apply("old text\n").is_err());
        Ok(())
    }

    #[test]
    fn supports_explicit_anchor_and_end_of_file() -> Result<()> {
        let patch = Patch::parse("*** Begin Patch\n*** Update File: foo\n@@ main\n-x\n+y\n*** End of File\n*** End Patch")?;
        assert_eq!(patch.apply("x\nmain\nx\nx\n")?, "x\nmain\nx\ny\n");
        Ok(())
    }

    #[test]
    fn inserts_into_an_empty_draft_or_at_an_explicit_position() -> Result<()> {
        let patch = Patch::parse(
            "*** Begin Patch\n*** Update File: editor://job/1\n@@\n+message\n*** End Patch",
        )?;
        assert_eq!(patch.apply("")?, "message\n");
        assert!(patch.apply("existing").is_err());
        let append = Patch::parse("*** Begin Patch\n*** Update File: editor://job/1\n@@\n+message\n*** End of File\n*** End Patch")?;
        assert_eq!(append.apply("existing")?, "existing\nmessage");
        assert_eq!(append.apply("existing\r\n")?, "existing\r\nmessage\r\n");
        Ok(())
    }

    #[test]
    fn rejects_mixed_files_and_malformed_updates_at_parse_time() {
        for body in [
            "*** Add File: other\n+line",
            "*** Delete File: other",
            "*** Update File: editor://a1/msg\n*** Move to: other",
            "*** Update File: editor://a1/msg\n@@\n-a\n+b\n*** Update File: other\n@@\n-b\n+c",
            "*** Update File: x\n@@\n context only",
        ] {
            assert!(Patch::parse(&format!("*** Begin Patch\n{body}\n*** End Patch")).is_err());
        }
    }
}
