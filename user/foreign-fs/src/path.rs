// SPDX-License-Identifier: MIT OR Apache-2.0
//! Path checks shared by every backend.

use alloc::vec::Vec;

use crate::Error;

/// Longest path accepted, in bytes (Linux's PATH_MAX).
pub(crate) const MAX_PATH: usize = 4096;

/// The components of an absolute path: `/` is the root (no components),
/// repeated and trailing slashes are ignored. `.`, `..`, NUL and relative
/// paths are refused, so every backend resolves the same names the same way.
pub(crate) fn split(path: &str) -> Result<Vec<&str>, Error> {
    if !path.starts_with('/') || path.len() > MAX_PATH || path.contains('\0') {
        return Err(Error::BadPath);
    }
    let mut parts = Vec::new();
    for part in path.split('/').filter(|part| !part.is_empty()) {
        if part == "." || part == ".." {
            return Err(Error::BadPath);
        }
        parts.push(part);
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use alloc::vec;

    #[test]
    fn splits_absolute_paths() {
        assert_eq!(split("/"), Ok(vec![]));
        assert_eq!(split("//a///b/"), Ok(vec!["a", "b"]));
        assert_eq!(
            split("/Program Files/x.txt"),
            Ok(vec!["Program Files", "x.txt"])
        );
        assert_eq!(split("/.hidden/..x"), Ok(vec![".hidden", "..x"]));
    }

    #[test]
    fn refuses_bad_paths() {
        for bad in ["", "a/b", "/a/../b", "/./a", "/a/.", "/a\0b"] {
            assert_eq!(split(bad), Err(Error::BadPath), "{bad:?}");
        }
        let long = String::from("/") + &"a".repeat(MAX_PATH);
        assert_eq!(split(&long), Err(Error::BadPath));
    }
}
