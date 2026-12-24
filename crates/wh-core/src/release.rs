//! Release names, and where the latest one is found. The command line uses
//! these to upgrade a machine and the daemon to say that a release is out.

/// GitHub answers this address by sending the caller on to the latest release's page.
pub const LATEST: &str = "https://github.com/Elm-Creek/wheelhouse/releases/latest";

/// "v0.3.1", "0.3.1" or a build such as "0.3.1 (4f2a9c1)" as numbers, for comparing.
pub fn numbers(v: &str) -> Option<Vec<u64>> {
    let v = v.split_whitespace().next()?.trim_start_matches('v');
    let core = v.split(['-', '+']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// Whether `tag` is the name of a release, such as v0.1.0, and nothing more.
pub fn tag_ok(tag: &str) -> bool {
    tag.starts_with('v') && tag.len() <= 32 && !tag.contains(char::is_whitespace) && numbers(tag).is_some() && tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
}

/// The release a release page's address names.
pub fn tag_of(url: &str) -> Option<String> {
    let tag = url.rsplit('/').next().unwrap_or_default();
    (url.contains("/releases/tag/") && tag_ok(tag)).then(|| tag.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(numbers("v0.10.0") > numbers("0.9.3"));
        assert!(numbers("v1.0.0") > numbers("v0.99.99"));
        assert_eq!(numbers("v0.1.0"), numbers("0.1.0"));
        assert_eq!(numbers("v0.2.0-rc1"), Some(vec![0, 2, 0]));
        assert_eq!(numbers("0.1.2 (620176159)"), Some(vec![0, 1, 2]));
        assert_eq!(numbers("latest"), None);
        assert_eq!(numbers(""), None);
    }

    #[test]
    fn only_release_names_pass() {
        assert!(tag_ok("v0.1.0"));
        assert!(!tag_ok("0.1.0"));
        assert!(!tag_ok("v0.1.0; rm -rf ~"));
        assert!(!tag_ok("v0.1.0/../../x"));
        assert!(!tag_ok("vlatest"));
    }

    #[test]
    fn a_release_page_names_its_release() {
        assert_eq!(tag_of("https://github.com/Elm-Creek/wheelhouse/releases/tag/v0.1.2").as_deref(), Some("v0.1.2"));
        assert_eq!(tag_of("https://github.com/Elm-Creek/wheelhouse/releases"), None);
        assert_eq!(tag_of("https://github.com/login/v0.1.2"), None);
    }
}
