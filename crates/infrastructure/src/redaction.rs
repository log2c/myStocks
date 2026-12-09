//! 自由文本的凭据脱敏；初始化在安装 panic hook 之前完成。
use regex::Regex;
use std::sync::OnceLock;

struct Patterns {
    fields: Regex,
    escaped_fields: Regex,
    cookies: Regex,
    authentication: Regex,
    tokens: Regex,
    user_info: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        fields: Regex::new(
            r#"(?i)(?P<key>[\"']?[a-z0-9_.-]*(?:password|passwd|token|secret|authorization|cookie|credential|body|content)[a-z0-9_.-]*[\"']?\s*[:=]\s*)(?:\"(?:\\.|[^\"\\])*(?:\"|$)|'(?:\\.|[^'\\])*(?:'|$)|(?:Bearer|Basic)\s+[^\s,;}\]]+|[^\s,;}\]]+)"#,
        )
        .expect("static sensitive field expression"),
        // Debug 格式可有多层转义；遇到敏感键后省略该行尾部，不猜测值的引号层数。
        escaped_fields: Regex::new(
            r#"(?i)(?P<key>(?:\\+["'])?[a-z0-9_.-]*(?:password|passwd|token|secret|authorization|cookie|credential|body|content)[a-z0-9_.-]*\\+["']\s*[:=]\s*)[^\r\n]*"#,
        )
        .expect("static escaped field expression"),
        cookies: Regex::new(
            r#"(?i)(?P<key>["']?[a-z0-9_.-]*cookie[a-z0-9_.-]*["']?\s*[:=]\s*)[^\r\n]*(?:\r?\n[ \t]+[^\r\n]*)*"#,
        )
        .expect("static cookie expression"),
        authentication: Regex::new(r"(?i)\b(?P<kind>Bearer|Basic)\s+[A-Za-z0-9_./~+%=-]+")
            .expect("static authentication expression"),
        tokens: Regex::new(r"\b(?:gh[pousr]_|github_pat_)[A-Za-z0-9_-]+")
            .expect("static token expression"),
        user_info: Regex::new(r"(?i)(?P<scheme>https?|socks5h?)://[^/\s@]+@")
            .expect("static URL user information expression"),
    })
}

pub(crate) fn initialize() {
    let _ = patterns();
}

pub(crate) fn redact(message: &str) -> String {
    const MAX_INPUT: usize = 64 * 1024;
    let mut end = message.len().min(MAX_INPUT);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    let patterns = patterns();
    let text = patterns
        .user_info
        .replace_all(&message[..end], "${scheme}://<redacted>@");
    let text = patterns
        .escaped_fields
        .replace_all(&text, "${key}<redacted>");
    let text = patterns.cookies.replace_all(&text, "${key}<redacted>");
    let text = patterns.fields.replace_all(&text, "${key}\"<redacted>\"");
    let text = patterns
        .authentication
        .replace_all(&text, "${kind} <redacted>");
    let mut text = patterns
        .tokens
        .replace_all(&text, "<redacted>")
        .into_owned();
    if end < message.len() {
        text.push_str(" …<truncated>");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaced_quoted_and_json_credentials_are_redacted() {
        for source in [
            "password: fixture-secret operation=connect",
            "proxy_password = 'fixture secret' port=1080",
            r#"{"password": "fixture secret", "port": 1080}"#,
            r#"token="fixture\\\"secret" port=1080"#,
            "Authorization: Bearer fixture-secret operation=connect",
            "authorization=Basic Zml4dHVyZS1zZWNyZXQ= operation=connect",
        ] {
            let safe = redact(source);
            assert!(safe.contains("<redacted>"), "{safe}");
            assert!(!safe.contains("fixture"), "{safe}");
            assert!(!safe.contains("Zml4dHVyZS1zZWNyZXQ"), "{safe}");
        }
        assert!(redact("password: fixture-secret operation=connect").contains("operation=connect"));
    }

    #[test]
    fn urls_tokens_and_standalone_authentication_are_redacted() {
        let safe = redact(
            "https://user:fixture-secret@example.test/path?token=query-secret Bearer bearer-secret Basic Zml4dHVyZQ== ghp_fixture-secret github_pat_fixture-secret",
        );
        for secret in [
            "fixture-secret",
            "query-secret",
            "bearer-secret",
            "Zml4dHVyZQ",
        ] {
            assert!(!safe.contains(secret), "{safe}");
        }
        assert!(safe.contains("example.test/path"));
    }

    #[test]
    fn debug_escaped_credentials_and_complete_cookie_headers_are_redacted() {
        for source in [
            r#"{\"proxy_password\":\"fixture-secret\"}"#,
            r#"{\"proxy_password\":\"fixture \\\"secret\"}"#,
            "Cookie: session=fixture-session; auth=fixture-auth",
            "Set-Cookie: session=fixture-session; HttpOnly; token=fixture-token",
            "cookie: session=fixture-session;\r\n auth=fixture-auth",
        ] {
            let safe = redact(source);
            assert!(safe.contains("<redacted>"), "{safe}");
            assert!(!safe.contains("fixture"), "{safe}");
        }
        let mut debug = r#"{"proxy_password":"fixture-secret"}"#.to_owned();
        for _ in 0..4 {
            debug = format!("{debug:?}");
            assert!(!redact(&debug).contains("fixture"));
        }
        let safe = redact("Cookie: session=fixture-session; auth=fixture-auth\noperation=connect");
        assert!(safe.contains("operation=connect"));
    }

    #[test]
    fn truncated_quoted_values_do_not_expose_their_prefix() {
        let message = format!("password=\"{}", "fixture secret ".repeat(10_000));
        let safe = redact(&message);
        assert!(!safe.contains("fixture"));
        assert!(safe.contains("truncated"));
        assert!(safe.len() < 100);
    }
}
