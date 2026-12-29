//! The git branch a terminal's directory is on, for `${branch}` in pane
//! and tab names: read from the repository's HEAD file as git keeps it,
//! not by running git, and read again when that file changes.

use std::path::{Path, PathBuf};

/// The HEAD file of the repository `dir` is in: the worktree's own for a
/// worktree, whose `.git` is a file naming where its HEAD is.
pub fn head_of(dir: &Path) -> Option<PathBuf> {
    let top = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    let dot_git = top.join(".git");
    let git_dir = match dot_git.is_dir() {
        true => dot_git,
        // `gitdir: <path>`, from the top of the worktree when it's relative.
        false => top.join(std::fs::read_to_string(&dot_git).ok()?.strip_prefix("gitdir:")?.trim()),
    };
    Some(git_dir.join("HEAD"))
}

/// What a HEAD file that holds `head` is on: its branch, or the first
/// seven characters of the commit when it's on none.
pub fn named(head: &str) -> Option<String> {
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        return Some(reference.strip_prefix("refs/heads/").unwrap_or(reference).to_string())
            .filter(|name| !name.is_empty());
    }
    (head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit())).then(|| head[..7].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(dir: &Path) -> Option<String> {
        named(&std::fs::read_to_string(head_of(dir)?).ok()?)
    }

    #[test]
    fn names_what_head_is_on() {
        assert_eq!(named("ref: refs/heads/main\n").as_deref(), Some("main"));
        assert_eq!(named("ref: refs/heads/feature/login\n").as_deref(), Some("feature/login"));
        assert_eq!(named("4ad70e3e14ed33d97e58217eefed8ab9840f6bce\n").as_deref(), Some("4ad70e3"));
        assert_eq!(named("ref: \n"), None);
        assert_eq!(named("not a head"), None);
        assert_eq!(named(""), None);
    }

    #[test]
    fn finds_head_in_repositories_and_worktrees() {
        let base = std::env::temp_dir().join(format!("insulr-branch-{}", std::process::id()));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(of(&repo.join("src/deep")).as_deref(), Some("main"));
        // A worktree, whose .git names its own HEAD's directory.
        let tree = base.join("tree");
        let admin = repo.join(".git/worktrees/tree");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(admin.join("HEAD"), "0123456789abcdef0123456789abcdef01234567\n").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
        assert_eq!(of(&tree).as_deref(), Some("0123456"));
        // Relative to the worktree's top.
        std::fs::write(tree.join(".git"), "gitdir: ../repo/.git/worktrees/tree\n").unwrap();
        assert_eq!(head_of(&tree), Some(tree.join("../repo/.git/worktrees/tree/HEAD")));
        assert_eq!(of(&tree).as_deref(), Some("0123456"));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
