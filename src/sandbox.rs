//! Filesystem sandboxing preventing MCP tool calls from escaping allowed workspace roots.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Canonicalized list of allowed root directories for file reads and writes.
#[derive(Clone, Debug)]
pub struct PathSandbox {
    roots: Vec<PathBuf>,
}

impl PathSandbox {
    /// Builds a sandbox from explicit root paths (defaults to the current directory if empty).
    pub fn new(raw_roots: &[PathBuf]) -> Result<Self, String> {
        let candidates = if raw_roots.is_empty() {
            vec![std::env::current_dir().map_err(|e| format!("failed to read cwd: {e}"))?]
        } else {
            raw_roots.to_vec()
        };
        let mut roots = Vec::with_capacity(candidates.len());
        for root in candidates {
            let canon = fs::canonicalize(&root)
                .map_err(|e| format!("invalid --allow-root '{}': {e}", root.display()))?;
            if !canon.is_dir() {
                return Err(format!(
                    "--allow-root '{}' is not a directory",
                    root.display()
                ));
            }
            roots.push(canon);
        }
        Ok(Self { roots })
    }

    /// Returns the canonicalized allowed root directories.
    #[must_use]
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Resolves an existing input path and verifies it stays inside an allowed root.
    pub fn resolve_read(&self, raw: &str) -> Result<PathBuf, String> {
        let input = self.normalize_candidate(raw)?;
        let canon = fs::canonicalize(&input)
            .map_err(|e| format!("failed to access '{}': {e}", input.display()))?;
        if self.contains(&canon) {
            Ok(canon)
        } else {
            Err(format!(
                "path '{}' is outside allowed workspace roots (--allow-root)",
                canon.display()
            ))
        }
    }

    /// Resolves an output path (whose final file may not yet exist) and verifies its parent stays inside an allowed root.
    pub fn resolve_write(&self, raw: &str, overwrite: bool) -> Result<PathBuf, String> {
        let candidate = self.normalize_candidate(raw)?;
        let file_name = candidate
            .file_name()
            .ok_or_else(|| format!("output path '{}' has no filename", candidate.display()))?
            .to_owned();
        let parent = candidate
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let canon_parent = fs::canonicalize(parent).map_err(|e| {
            format!(
                "output directory '{}' does not exist: {e}",
                parent.display()
            )
        })?;
        let target = canon_parent.join(file_name);
        if !self.contains(&target) {
            return Err(format!(
                "output path '{}' is outside allowed workspace roots (--allow-root)",
                target.display()
            ));
        }
        if target.exists() {
            let canon_existing = fs::canonicalize(&target)
                .map_err(|e| format!("failed to inspect existing '{}': {e}", target.display()))?;
            if !self.contains(&canon_existing) {
                return Err(
                    "existing output symlink points outside allowed workspace roots".into(),
                );
            }
            if !overwrite {
                return Err(format!(
                    "output '{}' already exists; choose a new path or pass overwrite=true",
                    target.display()
                ));
            }
        }
        Ok(target)
    }

    fn normalize_candidate(&self, raw: &str) -> Result<PathBuf, String> {
        if raw.trim().is_empty() {
            return Err("path cannot be empty".into());
        }
        let path = Path::new(raw);
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.roots[0].join(path)
        };
        if !path.is_absolute()
            && path.components().any(|c| matches!(c, Component::ParentDir))
            && !self.roots.iter().any(|r| {
                let mut cur = r.clone();
                for c in path.components() {
                    match c {
                        Component::CurDir => {}
                        Component::ParentDir => {
                            cur.pop();
                        }
                        Component::Normal(s) => cur.push(s),
                        Component::Prefix(_) | Component::RootDir => return false,
                    }
                }
                cur.starts_with(r)
            })
        {
            return Err(format!("path traversal rejected: '{raw}'"));
        }
        Ok(joined)
    }

    fn contains(&self, canon: &Path) -> bool {
        self.roots.iter().any(|root| canon.starts_with(root))
    }
}
