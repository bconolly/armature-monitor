//! Response headers every route sends. No CORS header is ever emitted, so a
//! foreign origin fails preflight on every JSON request.

pub const CONTENT_SECURITY_POLICY: &str =
    "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
     frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

pub const SECURITY_HEADERS: [(&str, &str); 3] = [
    ("content-security-policy", CONTENT_SECURITY_POLICY),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn value(name: &str) -> Option<&'static str> {
        SECURITY_HEADERS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }

    #[test]
    fn csp_header_present() {
        let csp = value("content-security-policy").expect("csp");
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval'"));
        assert!(csp.contains("frame-ancestors 'none'"));
    }

    #[test]
    fn csp_forbids_a_base_element_and_form_submission() {
        let csp = value("content-security-policy").expect("csp");
        // `default-src` does not cover either directive.
        assert!(csp.contains("base-uri 'none'"), "{csp}");
        assert!(csp.contains("form-action 'none'"), "{csp}");
    }

    #[test]
    fn csp_allows_nothing_beyond_self() {
        let csp = value("content-security-policy").expect("csp");
        for banned in ["'unsafe-inline'", "'unsafe-eval'", "*", "http:", "data:"] {
            assert!(!csp.contains(banned), "csp contains {banned}");
        }
    }

    #[test]
    fn nosniff_and_no_referrer_present() {
        assert_eq!(value("x-content-type-options"), Some("nosniff"));
        assert_eq!(value("referrer-policy"), Some("no-referrer"));
    }

    #[test]
    fn no_cors_headers_are_emitted() {
        for (name, _) in SECURITY_HEADERS {
            assert!(!name.starts_with("access-control-"), "{name}");
        }
    }
}
