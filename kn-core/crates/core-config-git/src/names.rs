//! The name grammars the connector checks itself (spec p3/15 C1, C12, C13): a branch (the
//! `config.git.branch` grammar, which a `default_branch` answer must meet too), a repository's
//! owner and name (the `github-token` binding's `repository`), and an object id.

/// The most bytes of a branch name (`config.git.branch`'s `maxLength`).
pub const MAX_BRANCH_BYTES: usize = 200;
/// The most `/`-separated parts of a branch name.
pub const MAX_BRANCH_PARTS: usize = 10;

/// A branch part: `[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]+)*` that does not end in `.lock`.
fn part_ok(part: &str) -> bool {
    !part.ends_with(".lock")
        && part.split('.').all(|piece| {
            !piece.is_empty()
                && piece
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
}

/// Whether `name` is a branch name the connector accepts: 1 to [`MAX_BRANCH_PARTS`] parts joined
/// by `/`, at most [`MAX_BRANCH_BYTES`] bytes, each part letters, digits, `_`, `-` and inner
/// single dots, none ending in `.lock`. Every such name is one git accepts.
pub fn branch_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_BRANCH_BYTES
        && name.split('/').count() <= MAX_BRANCH_PARTS
        && name.split('/').all(part_ok)
}

/// Whether `owner` is a GitHub account name: `^[A-Za-z0-9][A-Za-z0-9-]{0,38}$`.
pub fn owner_ok(owner: &str) -> bool {
    let bytes = owner.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.len() <= 39
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-')
}

/// Whether `name` is a repository name: `^[A-Za-z0-9._-]{1,100}$`, neither `.` nor `..`.
pub fn repository_name_ok(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Whether `sha` is a git object id as GitHub answers it: `^[0-9a-f]{40}$`.
pub fn sha_ok(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `config.git.branch`'s vectors (spec p3/15 §6 `branch_grammar_vectors`).
    #[test]
    fn branch_grammar_vectors() {
        for good in [
            "main",
            "release/2026.11",
            "kelta/save/default",
            "a_b-c",
            "v1.2.3",
            "a/b/c/d/e/f/g/h/i/j",
        ] {
            assert!(branch_ok(good), "{good}");
        }
        for bad in [
            "",
            "a..b",
            "a.",
            ".a",
            "x.lock",
            "x.lock/y",
            "a//b",
            "/a",
            "a/",
            "a b",
            "a%2Fb",
            "ü",
            "a/b/c/d/e/f/g/h/i/j/k",
        ] {
            assert!(!branch_ok(bad), "{bad}");
        }
        assert!(branch_ok(&"a".repeat(MAX_BRANCH_BYTES)));
        assert!(!branch_ok(&"a".repeat(MAX_BRANCH_BYTES + 1)));
    }

    #[test]
    fn repository_names() {
        assert!(owner_ok("acme") && owner_ok("a-1") && owner_ok(&"a".repeat(39)));
        for bad in ["", "-a", "a/b", "..", "a%2Fb", "a.b", &"a".repeat(40)] {
            assert!(!owner_ok(bad), "{bad}");
        }
        assert!(repository_name_ok("site") && repository_name_ok(".github") && repository_name_ok("a..b"));
        for bad in ["", ".", "..", "a/b", "%2F", "a b"] {
            assert!(!repository_name_ok(bad), "{bad}");
        }
    }

    #[test]
    fn shas() {
        assert!(sha_ok("e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"));
        assert!(!sha_ok("E69DE29BB2D1D6434B8B29AE775AD8C2E48C5391"));
        assert!(!sha_ok("e69de29bb2d1d6434b8b29ae775ad8c2e48c539"));
        assert!(!sha_ok("../de29bb2d1d6434b8b29ae775ad8c2e48c5391"));
    }
}
