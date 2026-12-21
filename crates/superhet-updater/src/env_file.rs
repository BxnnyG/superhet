//! Reading and editing the `.env` file of the install (`KEY=value` lines, comments kept).

/// Value of the last uncommented `key=` line, quotes stripped.
#[must_use]
pub fn get(content: &str, key: &str) -> Option<String> {
    content
        .lines()
        .filter_map(|line| line.strip_prefix(key)?.strip_prefix('='))
        .next_back()
        .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
}

/// The content with `key` set to `value`: the existing line(s) are replaced in place, a missing
/// key is appended. Comments and all other lines stay as they are.
#[must_use]
pub fn set(content: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key}=");
    let mut out = String::with_capacity(content.len() + key.len() + value.len() + 2);
    let mut done = false;
    for line in content.lines() {
        if line.starts_with(&prefix) {
            if !done {
                out.push_str(&prefix);
                out.push_str(value);
                out.push('\n');
                done = true;
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !done {
        out.push_str(&prefix);
        out.push_str(value);
        out.push('\n');
    }
    out
}

/// Values in the file that must never show up in job output: whatever sits behind a key that
/// looks like a secret.
#[must_use]
pub fn secrets(content: &str) -> Vec<String> {
    content
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| {
            let k = k.to_ascii_uppercase();
            ["PASSWORD", "SECRET", "TOKEN", "PASSPHRASE", "KEY"]
                .iter()
                .any(|w| k.contains(w))
        })
        .map(|(_, v)| v.trim().trim_matches(['"', '\'']).to_owned())
        .filter(|v| v.len() >= 6)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_reads_the_last_value_and_ignores_comments() {
        let env = "# SUPERHET_TAG=old\nSUPERHET_TAG=next\nOTHER=1\nSUPERHET_TAG=\"0.1.0\"\n";
        assert_eq!(get(env, "SUPERHET_TAG").as_deref(), Some("0.1.0"));
        assert_eq!(get(env, "MISSING"), None);
        assert_eq!(get(env, "OTHER").as_deref(), Some("1"));
    }

    #[test]
    fn set_replaces_in_place_and_appends() {
        let env = "A=1\n# SUPERHET_TAG=comment\nSUPERHET_TAG=next\nB=2\n";
        assert_eq!(
            set(env, "SUPERHET_TAG", "0.2.0"),
            "A=1\n# SUPERHET_TAG=comment\nSUPERHET_TAG=0.2.0\nB=2\n"
        );
        assert_eq!(
            set("A=1\n", "SUPERHET_TAG", "0.2.0"),
            "A=1\nSUPERHET_TAG=0.2.0\n"
        );
        assert_eq!(set("", "K", "v"), "K=v\n");
        // Duplicates collapse into the first line.
        assert_eq!(set("K=1\nK=2\n", "K", "3"), "K=3\n");
    }

    #[test]
    fn secrets_come_from_secret_looking_keys_only() {
        let env = "POSTGRES_PASSWORD=pw-for-test\nSUPERHET_PORT=8073\n# NATS_TOKEN=hidden123\nSUPERHET_UPDATER_TOKEN=\"tok-123456\"\nSHORT_KEY=abc\n";
        assert_eq!(secrets(env), ["pw-for-test", "tok-123456"]);
    }
}
