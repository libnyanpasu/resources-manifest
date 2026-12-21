//! Portable archive paths and member selection. Hosts supply entry types from
//! their archive readers, enforce byte limits and write only the selected file.

/// A host-observed entry with its exact, unmodified archive name.
#[derive(Clone, Copy, Debug)]
pub enum ArchiveEntry<'a> {
    Regular(&'a str),
    /// Includes directories, links and entries with unknown file types.
    Other(&'a str),
}

/// Returns the zero-based index of the unique regular entry matching the
/// rendered download plan. Missing, duplicate and special entries fail closed.
/// Hosts must supply the entire directory, including non-regular members.
#[must_use]
pub fn select_binary<'a>(
    binary: &str,
    entries: impl IntoIterator<Item = ArchiveEntry<'a>>,
) -> Option<usize> {
    if !valid_path(binary, false) {
        return None;
    }
    let mut found = None;
    for (index, entry) in entries.into_iter().enumerate() {
        match entry {
            ArchiveEntry::Regular(name) if name == binary && found.is_none() => found = Some(index),
            ArchiveEntry::Regular(name) | ArchiveEntry::Other(name) if name == binary => {
                return None;
            }
            _ => {}
        }
    }
    found
}

pub(super) fn valid_binary(artifact: &str, binary: &str, template: bool) -> bool {
    (artifact.ends_with(".zip") || artifact.ends_with(".tar.gz")) && valid_path(binary, template)
}

fn valid_path(path: &str, template: bool) -> bool {
    path.split('/').all(|part| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        !part.is_empty()
            && !part.ends_with('.')
            && !matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX")
            && !matches!(
                stem.as_bytes(),
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            )
            && part.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || b"._+-".contains(&byte)
                    || (template && b"{}".contains(&byte))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::ArchiveEntry::{Other, Regular};
    use super::{select_binary, valid_binary};

    #[test]
    fn require_one_exact_regular_member() {
        let target = "pkg/core";
        assert_eq!(
            select_binary(target, [Other("pkg/"), Regular("core"), Regular(target)]),
            Some(2)
        );
        assert_eq!(select_binary(target, [Regular("other/core")]), None);
        assert_eq!(
            select_binary(target, [Regular(target), Regular(target)]),
            None
        );
        assert_eq!(
            select_binary(target, [Regular(target), Other(target)]),
            None
        );
        assert_eq!(select_binary(target, [Other(target)]), None);
    }

    #[test]
    fn reject_nonportable_paths_and_nonarchives() {
        for path in [
            "",
            ".",
            "..",
            "a/../b",
            "/root",
            "a//b",
            "a/",
            "C:/app",
            r"a\b",
            "app:stream",
            "aux.exe",
            "COM1",
            "app.",
            "app ",
            "{version}",
        ] {
            assert!(!valid_binary("pkg.zip", path, false), "{path}");
        }
        for file in ["pkg.gz", "pkg.exe", "pkg"] {
            assert!(!valid_binary(file, "app", true), "{file}");
        }
    }
}
