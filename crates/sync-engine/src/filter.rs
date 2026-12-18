use crate::SyncError;
use globset::{GlobBuilder, GlobMatcher};
use std::fs;
use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

/// Built-in default temporary, editor-swap, staging, and VCS noise patterns ignored automatically
/// (`SYNC-06`, `T5.1`).
pub const DEFAULT_EXCLUDE_PATTERNS: &[&str] = &[
    // Vim / Neovim swap & atomic backup files
    "*.swp",
    "*.swo",
    "*.swx",
    "4913",
    "*~",
    // LibreOffice lock files
    ".~lock.*#",
    // Emacs / VS Code / GIO / browser / clonedrive partial & temporary files
    ".#*",
    "#*#",
    "*.tmp",
    "*.part",
    "*.crdownload",
    ".*.clonedrive.part",
    "*.clonedrive.part",
    ".goutputstream-*",
    // OS & VCS metadata noise
    ".git/",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
];

#[derive(Debug, Clone)]
struct CompiledRule {
    negated: bool,
    dir_only: bool,
    has_slash: bool,
    matcher: GlobMatcher,
}

/// `.clonedriveignore`-compatible path exclusion engine (`SYNC-06`, `T5.1`).
///
/// Supports:
/// - Built-in editor/temporary/staging defaults (Vim, `LibreOffice`, VS Code, `.clonedrive.part`, `.git/`).
/// - Custom user rules (folders with trailing `/`, extensions `*.log`, path globs `build/**`).
/// - `.clonedriveignore` negation overrides (`!important.tmp`) evaluated in order (last match wins).
#[derive(Debug, Clone)]
pub struct ExcludeFilter {
    rules: Vec<CompiledRule>,
}

impl Default for ExcludeFilter {
    fn default() -> Self {
        Self::with_defaults::<&str>(&[])
            .expect("built-in default exclude patterns are always valid")
    }
}

impl ExcludeFilter {
    /// Builds an [`ExcludeFilter`] preloaded with [`DEFAULT_EXCLUDE_PATTERNS`] plus `extra_patterns`.
    pub fn with_defaults<S: AsRef<str>>(extra_patterns: &[S]) -> Result<Self, SyncError> {
        let mut all: Vec<String> = DEFAULT_EXCLUDE_PATTERNS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        for pat in extra_patterns {
            all.push(pat.as_ref().to_owned());
        }
        Self::from_patterns(&all)
    }

    /// Builds an [`ExcludeFilter`] strictly from the supplied patterns (without defaults).
    pub fn from_patterns<S: AsRef<str>>(patterns: &[S]) -> Result<Self, SyncError> {
        let mut rules = Vec::new();
        for raw in patterns {
            if let Some(rule) = compile_rule(raw.as_ref())? {
                rules.push(rule);
            }
        }
        Ok(Self { rules })
    }

    /// Loads defaults + user rules + optional `<sync_root>/.clonedriveignore` rules.
    pub fn load_for_sync_root<S: AsRef<str>>(
        sync_root: &Path,
        extra_patterns: &[S],
    ) -> Result<Self, SyncError> {
        let mut all: Vec<String> = DEFAULT_EXCLUDE_PATTERNS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        for pat in extra_patterns {
            all.push(pat.as_ref().to_owned());
        }
        let ignore_file = sync_root.join(".clonedriveignore");
        let regular = match fs::symlink_metadata(&ignore_file) {
            Ok(meta) => meta.is_file(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(SyncError::io(&ignore_file, e)),
        };
        if regular {
            let mut content = String::new();
            fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&ignore_file)
                .and_then(|mut file| file.read_to_string(&mut content))
                .map_err(|source| SyncError::io(&ignore_file, source))?;
            for line in content.lines() {
                all.push(line.to_owned());
            }
        }
        Self::from_patterns(&all)
    }

    /// Parses raw `.clonedriveignore` text (comments `#`, blank lines, `!negations`) on top of defaults.
    pub fn from_gdriveignore_str(content: &str) -> Result<Self, SyncError> {
        let mut all: Vec<String> = DEFAULT_EXCLUDE_PATTERNS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        for line in content.lines() {
            all.push(line.to_owned());
        }
        Self::from_patterns(&all)
    }

    /// Returns `true` if `rel_path` (relative to the sync root) should be excluded from sync.
    ///
    /// Also excludes any descendant whose ancestor directory is excluded (unless an explicit
    /// path-specific negation rule matches the descendant).
    pub fn is_excluded(&self, rel_path: &Path, is_dir: bool) -> bool {
        let normalized = normalize_rel_path(rel_path);
        if normalized.is_empty() {
            return false;
        }

        // First check whether any strict ancestor directory is excluded.
        let mut prefix = String::new();
        let parts: Vec<&str> = normalized.split('/').collect();
        for &part in &parts[..parts.len().saturating_sub(1)] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            if self.eval_single(&prefix, part, true) {
                return true;
            }
        }

        let basename = parts.last().copied().unwrap_or("");
        self.eval_single(&normalized, basename, is_dir)
    }

    fn eval_single(&self, normalized_path: &str, basename: &str, is_dir: bool) -> bool {
        let mut excluded = false;
        for rule in &self.rules {
            if rule.dir_only && !is_dir {
                continue;
            }
            let matched = if rule.has_slash {
                rule.matcher.is_match(normalized_path)
            } else {
                rule.matcher.is_match(basename) || rule.matcher.is_match(normalized_path)
            };
            if matched {
                excluded = !rule.negated;
            }
        }
        excluded
    }
}

fn compile_rule(raw_line: &str) -> Result<Option<CompiledRule>, SyncError> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(None);
    }

    let (negated, rest) = match trimmed.strip_prefix('!') {
        Some(r) => (true, r.trim()),
        None => (false, trimmed),
    };
    if rest.is_empty() {
        return Ok(None);
    }

    let (dir_only, rest) = match rest.strip_suffix('/') {
        Some(r) => (true, r),
        None => (false, rest),
    };
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    if rest.is_empty() {
        return Ok(None);
    }

    let has_slash = rest.contains('/');
    let glob = GlobBuilder::new(rest)
        .literal_separator(true)
        .build()
        .map_err(|err| SyncError::InvalidFilterPattern {
            pattern: raw_line.to_owned(),
            reason: err.to_string(),
        })?;

    Ok(Some(CompiledRule {
        negated,
        dir_only,
        has_slash,
        matcher: glob.compile_matcher(),
    }))
}

fn normalize_rel_path(path: &Path) -> String {
    let mut parts = Vec::new();
    for comp in path.components() {
        if let std::path::Component::Normal(seg) = comp {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    parts.join("/")
}
