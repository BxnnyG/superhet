//! Keeping a reserve of free disk space: recordings and caches share the disk with PostgreSQL
//! (on a default install all Docker volumes are on one file system), and a full disk stops the
//! database.

use std::path::Path;

/// Environment variable: the reserve in MiB, `0` = no check.
pub const ENV_RESERVE_MB: &str = "SUPERHET_DISK_RESERVE_MB";
const DEFAULT_RESERVE_MB: u64 = 2048;

/// The configured reserve in bytes.
#[must_use]
pub fn reserve_from_env() -> u64 {
    parse_reserve(std::env::var(ENV_RESERVE_MB).ok().as_deref())
}

fn parse_reserve(value: Option<&str>) -> u64 {
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_RESERVE_MB)
        .saturating_mul(1024 * 1024)
}

/// Bytes an unprivileged process may still write on the file system of `path` (or of its
/// nearest existing parent); `None` if that cannot be told.
#[must_use]
pub fn free_bytes(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.exists())?;
    let stat = nix::sys::statvfs::statvfs(existing).ok()?;
    #[allow(clippy::useless_conversion)] // the field widths differ between platforms
    let (blocks, size) = (
        u64::from(stat.blocks_available()),
        u64::from(stat.fragment_size()),
    );
    Some(blocks.saturating_mul(size))
}

/// Whether writing `extra` bytes below `path` would eat into the reserve. Unknown free space
/// does not block anything.
#[must_use]
pub fn below_reserve(path: &Path, reserve: u64, extra: u64) -> bool {
    reserve > 0 && free_bytes(path).is_some_and(|free| free < reserve.saturating_add(extra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_setting() {
        assert_eq!(parse_reserve(None), 2048 * 1024 * 1024);
        assert_eq!(parse_reserve(Some("0")), 0);
        assert_eq!(parse_reserve(Some(" 100 ")), 100 * 1024 * 1024);
    }

    #[test]
    fn the_reserve_is_checked_against_the_nearest_existing_directory() {
        let dir = std::env::temp_dir().join("superhet-disk-test-missing/deeper");
        assert!(free_bytes(&dir).is_some());
        assert!(!below_reserve(&dir, 0, u64::MAX));
        assert!(below_reserve(&dir, u64::MAX, 0));
        assert!(!below_reserve(&dir, 1, 0));
    }
}
