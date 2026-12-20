use regex::bytes::Regex;
use std::sync::LazyLock;

static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i-u)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----",
        r#"|(?:api[-_]?key|access[-_]?key(?:[-_]?id)?|token|pass(?:word|wd|phrase)|pwd|credential(?:s)?|secret|connection[-_]?string|authorization|session[-_]?id|cookie|private[-_]?key|client[-_]?secret|signature)["']?\s*[:=]"#,
        r"|(?:^|\s)--(?:password|passwd|passphrase|token|auth|api[-_]?key|secret|client[-_]?secret|access[-_]?token|cookie|user)(?:\s|=|$)",
        r"|(?:bearer|basic)\s+[a-z0-9.+/=_-]{4,}",
        r#"|[a-z][a-z0-9+.-]*://[^/\s:@"']+:[^/\s@"']+@"#,
        r"|sk-[a-z0-9_-]{16,}|gh[pousr]_[a-z0-9]{30,}|github_pat_[a-z0-9_]{40,}",
        r"|(?:AKIA|ASIA)[A-Z0-9]{16}|AIza[a-z0-9_-]{35}|xox[baprs]-[a-z0-9-]{10,}",
        r"|(?:glpat-|npm_|pypi-|sk_live_|rk_live_)[a-z0-9_-]{12,}",
        r"|eyJ[a-z0-9_-]{8,}\.eyJ[a-z0-9_-]{8,}\.[a-z0-9_-]{8,}"
    ))
    .unwrap()
});

pub(crate) fn sensitive(input: impl AsRef<[u8]>) -> bool {
    let bytes = input.as_ref();
    CREDENTIAL.is_match(bytes)
        || (bytes.iter().any(|b| matches!(b, 0 | 27))
            && CREDENTIAL.is_match(crate::clean(bytes).as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_common_secret_formats_without_hiding_ordinary_diagnostics() {
        for value in [
            "client_secret: x",
            "token=1",
            r#"{"password":"x"}"#,
            "Cookie: id=fixture",
            "https://user:example@example.invalid",
            "ghp_012345678901234567890123456789",
            "git --access-token fixture",
            "api\x1b[31m_key\x1b[0m=fixture",
            "p\0w\0d\0=\0x\0",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
        ] {
            assert!(sensitive(value));
        }
        assert!(!sensitive(
            "error: missing token in parser.rs\n3 tests passed"
        ));
    }
}
