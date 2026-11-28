use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcosystemRepoRole {
    Neo,
    Advisory,
    Skills,
    External,
}

impl EcosystemRepoRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Neo => "neo",
            Self::Advisory => "advisory",
            Self::Skills => "skills",
            Self::External => "external",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRemoteInfo {
    pub name: String,
    pub url: String,
    pub role: EcosystemRepoRole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepoSnapshot {
    pub repo_root: PathBuf,
    pub git_dir: PathBuf,
    pub branch: Option<String>,
    pub head_commit: Option<String>,
    pub role: EcosystemRepoRole,
    pub remotes: Vec<GitRemoteInfo>,
    pub is_worktree: bool,
    pub worktree_main_dir: Option<PathBuf>,
}

/// Classify a Git remote URL into its 3-repository ecosystem role.
pub fn classify_remote_url(url: &str) -> EcosystemRepoRole {
    let normalized = url.trim().trim_end_matches('/').to_ascii_lowercase();
    let trimmed = normalized.strip_suffix(".git").unwrap_or(&normalized);
    if trimmed.ends_with("/navegos/neo")
        || trimmed.ends_with(":navegos/neo")
        || trimmed.ends_with("/neo")
    {
        return EcosystemRepoRole::Neo;
    }
    if trimmed.ends_with("/navegos/advisory")
        || trimmed.ends_with(":navegos/advisory")
        || trimmed.ends_with("/advisory")
    {
        return EcosystemRepoRole::Advisory;
    }
    if trimmed.ends_with("/navegos/skills")
        || trimmed.ends_with(":navegos/skills")
        || trimmed.ends_with("/skills")
    {
        return EcosystemRepoRole::Skills;
    }
    EcosystemRepoRole::External
}

/// Parse `[remote "<name>"]` sections and their `url = ...` entries from `.git/config`.
pub fn parse_git_config_remotes(git_config_text: &str) -> Vec<GitRemoteInfo> {
    let mut remotes = Vec::new();
    let mut current_remote: Option<String> = None;

    for raw_line in git_config_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = &line[1..line.len().saturating_sub(1)];
            current_remote = parse_remote_section_name(section);
            continue;
        }
        if let Some(ref remote_name) = current_remote
            && let Some((key, val)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let clean_val = val.trim().trim_matches('"').to_string();
            if !clean_val.is_empty() {
                let role = classify_remote_url(&clean_val);
                remotes.push(GitRemoteInfo {
                    name: remote_name.clone(),
                    url: clean_val,
                    role,
                });
            }
        }
    }
    remotes
}

fn parse_remote_section_name(section: &str) -> Option<String> {
    let trimmed = section.trim();
    let rest = trimmed.strip_prefix("remote")?.trim();
    let unquoted = rest.strip_prefix('"')?.strip_suffix('"')?;
    if unquoted.is_empty() {
        None
    } else {
        Some(unquoted.to_string())
    }
}

/// Locate the enclosing Git repository root and `.git` metadata directory.
pub fn find_git_root(start: &Path) -> Option<(PathBuf, PathBuf, bool, Option<PathBuf>)> {
    let seed = if start.is_file() {
        start.parent()?
    } else {
        start
    };
    let mut current = Some(seed);
    while let Some(dir) = current {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            return Some((dir.to_path_buf(), dot_git, false, None));
        }
        if dot_git.is_file()
            && let Ok(content) = fs::read_to_string(&dot_git)
            && let Some(raw_gitdir) = content
                .lines()
                .find_map(|line| line.trim().strip_prefix("gitdir:"))
        {
            let target = raw_gitdir.trim();
            let resolved = if Path::new(target).is_absolute() {
                PathBuf::from(target)
            } else {
                dir.join(target)
            };
            let main_dir = resolve_commondir(&resolved);
            return Some((dir.to_path_buf(), resolved, true, main_dir));
        }
        current = dir.parent();
    }
    None
}

fn resolve_commondir(git_dir: &Path) -> Option<PathBuf> {
    let commondir_file = git_dir.join("commondir");
    let raw = fs::read_to_string(commondir_file).ok()?;
    let rel = raw.trim();
    if rel.is_empty() {
        return None;
    }
    let path = if Path::new(rel).is_absolute() {
        PathBuf::from(rel)
    } else {
        git_dir.join(rel)
    };
    Some(fs::canonicalize(&path).unwrap_or(path))
}

/// Read current branch name and optional HEAD commit SHA from `.git/HEAD`.
pub fn read_head_branch(git_dir: &Path) -> (Option<String>, Option<String>) {
    let head_path = git_dir.join("HEAD");
    let Ok(raw_head) = fs::read_to_string(head_path) else {
        return (None, None);
    };
    let trimmed = raw_head.trim();
    if let Some(ref_path) = trimmed.strip_prefix("ref:") {
        let ref_rel = ref_path.trim();
        let branch = ref_rel
            .strip_prefix("refs/heads/")
            .unwrap_or(ref_rel)
            .to_string();
        let commit = resolve_ref_sha(git_dir, ref_rel);
        return (Some(branch), commit);
    }
    if trimmed.len() >= 7 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return (Some("HEAD".to_string()), Some(trimmed.to_string()));
    }
    (None, None)
}

fn resolve_ref_sha(git_dir: &Path, ref_rel: &str) -> Option<String> {
    let mut bases = vec![git_dir.to_path_buf()];
    if let Some(common) = resolve_commondir(git_dir) {
        bases.push(common);
    }
    for base in bases {
        let direct = base.join(ref_rel);
        if let Ok(sha) = fs::read_to_string(direct) {
            let trimmed = sha.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        let packed = base.join("packed-refs");
        if let Ok(packed_text) = fs::read_to_string(packed) {
            for line in packed_text.lines() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') || t.starts_with('^') {
                    continue;
                }
                if let Some((sha, name)) = t.split_once(' ')
                    && name.trim() == ref_rel
                {
                    return Some(sha.trim().to_string());
                }
            }
        }
    }
    None
}

/// Inspect the enclosing Git repository starting from `start`.
pub fn inspect_repo(start: &Path) -> Option<GitRepoSnapshot> {
    let (repo_root, git_dir, is_worktree, worktree_main_dir) = find_git_root(start)?;
    let config_dir = worktree_main_dir.as_deref().unwrap_or(&git_dir);
    let config_text = fs::read_to_string(config_dir.join("config")).unwrap_or_default();
    let remotes = parse_git_config_remotes(&config_text);
    let (branch, head_commit) = read_head_branch(&git_dir);
    let role = remotes
        .iter()
        .find(|r| r.name == "origin" && r.role != EcosystemRepoRole::External)
        .or_else(|| {
            remotes
                .iter()
                .find(|r| r.role != EcosystemRepoRole::External)
        })
        .map(|r| r.role)
        .unwrap_or_else(|| classify_folder_name(&repo_root));

    Some(GitRepoSnapshot {
        repo_root,
        git_dir,
        branch,
        head_commit,
        role,
        remotes,
        is_worktree,
        worktree_main_dir,
    })
}

fn classify_folder_name(repo_root: &Path) -> EcosystemRepoRole {
    let name = repo_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match name.as_str() {
        "neo" => EcosystemRepoRole::Neo,
        "advisory" => EcosystemRepoRole::Advisory,
        "skills" => EcosystemRepoRole::Skills,
        _ => EcosystemRepoRole::External,
    }
}

/// Discover ecosystem sibling repositories (`neo`, `advisory`, `skills`) relative to `start`.
pub fn discover_sibling_ecosystem_repos(start: &Path) -> Vec<GitRepoSnapshot> {
    let mut found = Vec::new();
    let mut seen_roots = Vec::new();

    if let Some(current) = inspect_repo(start) {
        let parent = current.repo_root.parent().map(Path::to_path_buf);
        seen_roots.push(current.repo_root.clone());
        found.push(current);
        if let Some(parent_dir) = parent {
            for candidate_name in ["neo", "advisory", "skills"] {
                let cand = parent_dir.join(candidate_name);
                if cand.is_dir()
                    && let Some(snap) = inspect_repo(&cand)
                    && !seen_roots.contains(&snap.repo_root)
                {
                    seen_roots.push(snap.repo_root.clone());
                    found.push(snap);
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct LocalTempDir {
        path: PathBuf,
    }

    impl LocalTempDir {
        fn new(label: &str) -> io_result_dir::Result<Self> {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "toksi_git_engineer_{}_{}_{}",
                label,
                std::process::id(),
                seq
            ));
            fs::create_dir_all(&path)?;
            Ok(Self { path })
        }
    }

    impl Drop for LocalTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    mod io_result_dir {
        pub type Result<T> = std::io::Result<T>;
    }

    #[test]
    fn classifies_ecosystem_remote_urls() {
        assert_eq!(
            classify_remote_url("https://github.com/Navegos/neo.git"),
            EcosystemRepoRole::Neo
        );
        assert_eq!(
            classify_remote_url("git@github.com:Navegos/advisory.git"),
            EcosystemRepoRole::Advisory
        );
        assert_eq!(
            classify_remote_url("https://github.com/Navegos/skills"),
            EcosystemRepoRole::Skills
        );
        assert_eq!(
            classify_remote_url("https://github.com/example/other-repo.git"),
            EcosystemRepoRole::External
        );
    }

    #[test]
    fn parses_remotes_and_worktree_gitdir() {
        let tmp = LocalTempDir::new("worktree").expect("temp dir");
        let neo = tmp.path.join("custom_root");
        let main_git = neo.join(".git");
        let wt_meta = main_git.join("worktrees").join("feat");
        let wt_root = tmp.path.join("wt_feat");
        fs::create_dir_all(main_git.join("refs").join("heads")).expect("refs");
        fs::create_dir_all(&wt_meta).expect("wt_meta");
        fs::create_dir_all(wt_root.join("nested")).expect("wt_root");

        fs::write(
            main_git.join("config"),
            "[core]\n\trepositoryformatversion = 0\n[remote \"origin\"]\n\turl = https://github.com/Navegos/neo.git\n",
        )
        .expect("config");
        fs::write(
            main_git.join("refs").join("heads").join("wave22"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .expect("ref");
        fs::write(wt_meta.join("HEAD"), "ref: refs/heads/wave22\n").expect("head");
        fs::write(wt_meta.join("commondir"), "../..\n").expect("commondir");
        fs::write(
            wt_root.join(".git"),
            format!("gitdir: {}\n", wt_meta.display()),
        )
        .expect("dotgit");

        let snap = inspect_repo(&wt_root.join("nested")).expect("snapshot");
        assert_eq!(snap.role, EcosystemRepoRole::Neo);
        assert_eq!(snap.branch.as_deref(), Some("wave22"));
        assert_eq!(
            snap.head_commit.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert!(snap.is_worktree);
        assert_eq!(snap.remotes.len(), 1);
    }

    #[test]
    fn discovers_sibling_ecosystem_repos_without_neo_dir() {
        let tmp = LocalTempDir::new("siblings").expect("temp dir");
        for (folder, slug) in [
            ("neo", "Navegos/neo.git"),
            ("advisory", "Navegos/advisory.git"),
            ("skills", "Navegos/skills.git"),
        ] {
            let gdir = tmp.path.join(folder).join(".git");
            fs::create_dir_all(&gdir).expect("mkdir");
            fs::write(gdir.join("HEAD"), "ref: refs/heads/main\n").expect("head");
            fs::write(
                gdir.join("config"),
                format!("[remote \"origin\"]\n\turl = https://github.com/{}\n", slug),
            )
            .expect("config");
        }

        let found = discover_sibling_ecosystem_repos(&tmp.path.join("neo"));
        assert_eq!(found.len(), 3);
        assert!(found.iter().any(|r| r.role == EcosystemRepoRole::Neo));
        assert!(found.iter().any(|r| r.role == EcosystemRepoRole::Advisory));
        assert!(found.iter().any(|r| r.role == EcosystemRepoRole::Skills));
    }
}
