//! What this build is: release version, git revision, build date and kind (ADR-0037).
//!
//! The release workflow passes `SUPERHET_VERSION`, `SUPERHET_GIT_SHA`, `SUPERHET_BUILD_DATE` and
//! `SUPERHET_BUILD_KIND` as Docker build arguments, which the Dockerfile exports as environment
//! variables of `cargo build`. They are read at compile time (`option_env!`, so rustc tracks them
//! and rebuilds when they change). Without them (a local `cargo build`) the crate version is used
//! with the build metadata `+dev`, and the revision and date are `unknown`.

use std::cmp::Ordering;

/// What kind of build this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Built from a version tag (`vX.Y.Z[-pre]`).
    Release,
    /// Built from `main` (the `edge` image): newer than the last release, never compared.
    Edge,
    /// A local build.
    Dev,
}

impl Kind {
    /// The name used in the API and the UI.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Edge => "edge",
            Self::Dev => "dev",
        }
    }
}

/// Identity of this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    /// Version without a leading `v`, e.g. `0.1.0-alpha.4`.
    pub version: &'static str,
    /// Full git commit hash, or `unknown`.
    pub git_sha: &'static str,
    /// Build date (`YYYY-MM-DD` or an RFC 3339 timestamp), or `unknown`.
    pub build_date: &'static str,
    /// Release, edge or dev build.
    pub kind: Kind,
}

/// Replace a missing or empty build argument by its fallback.
const fn non_empty(value: Option<&'static str>, fallback: &'static str) -> &'static str {
    match value {
        Some(v) if !v.is_empty() => v,
        _ => fallback,
    }
}

/// The identity of the running binary.
#[must_use]
pub fn current() -> BuildInfo {
    let version = match option_env!("SUPERHET_VERSION") {
        Some(v) if !v.is_empty() => v.strip_prefix('v').unwrap_or(v),
        _ => concat!(env!("CARGO_PKG_VERSION"), "+dev"),
    };
    let kind = match option_env!("SUPERHET_BUILD_KIND") {
        Some("release") => Kind::Release,
        Some("edge") => Kind::Edge,
        _ => Kind::Dev,
    };
    BuildInfo {
        version,
        git_sha: non_empty(option_env!("SUPERHET_GIT_SHA"), "unknown"),
        build_date: non_empty(option_env!("SUPERHET_BUILD_DATE"), "unknown"),
        kind,
    }
}

impl BuildInfo {
    /// The first seven characters of the revision.
    #[must_use]
    pub fn short_sha(&self) -> &'static str {
        self.git_sha.get(..7).unwrap_or(self.git_sha)
    }
}

/// A parsed `MAJOR.MINOR.PATCH[-prerelease][+build]` version (semver 2.0 precedence).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Ident>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ident {
    Num(u64),
    Text(String),
}

impl Version {
    /// Parse a version or release tag (a leading `v` is accepted, build metadata is ignored).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut parts = core.split('.');
        let mut nums = [0_u64; 3];
        for slot in &mut nums {
            *slot = parts.next()?.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => p
                .split('.')
                .map(|id| {
                    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        None
                    } else if id.bytes().all(|b| b.is_ascii_digit()) {
                        id.parse().ok().map(Ident::Num)
                    } else {
                        Some(Ident::Text(id.to_owned()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { core: nums, pre })
    }

    /// Whether this is a pre-release (`-alpha.1`, ...).
    #[must_use]
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for Ident {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Num(_)) => Ordering::Greater,
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Ident {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A release is newer than any of its pre-releases.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).expect("version")
    }

    #[test]
    fn precedence_follows_semver() {
        assert!(v("0.1.0-alpha.10") > v("0.1.0-alpha.9"));
        assert!(v("0.1.0") > v("0.1.0-rc.1"));
        assert!(v("0.1.0-alpha.1") > v("0.0.9"));
        assert!(v("v1.0.0") > v("0.9.9"));
        assert!(v("0.1.0-alpha.2") > v("0.1.0-alpha"));
        assert!(v("0.1.0-alpha.beta") > v("0.1.0-alpha.1"));
        assert_eq!(v("0.1.0+dev").cmp(&v("0.1.0")), Ordering::Equal);
    }

    #[test]
    fn rejects_malformed_versions() {
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "a.b.c",
            "1.2.3-",
            "1.2.3-a..b",
            "latest",
            "-1.0.0",
        ] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
        assert!(v("1.2.3-rc.1").is_prerelease());
        assert!(!v("1.2.3").is_prerelease());
    }

    #[test]
    fn local_build_falls_back_to_the_crate_version() {
        let info = current();
        assert!(!info.version.is_empty());
        assert!(!info.short_sha().is_empty());
    }
}
