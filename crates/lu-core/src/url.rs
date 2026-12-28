//! Recognises the web addresses that get special treatment as wallpaper.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebContent {
    Shadertoy(String),
    YouTube(String),
    Generic(String),
}

/// Adds a missing scheme and rejects everything that is not http(s).
pub fn normalize(input: &str) -> Option<String> {
    let input = input.trim();
    let url = match input.split_once("://") {
        Some((scheme, _)) if matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") => {
            input.to_owned()
        }
        Some(_) => return None,
        None => format!("https://{input}"),
    };
    let host = host(&url);
    let valid = !host.is_empty()
        && !url.contains(char::is_whitespace)
        && (host.contains('.') || host == "localhost")
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'));
    valid.then_some(url)
}

fn split(url: &str) -> (&str, &str) {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest.split_at(end)
}

/// Host without user info and port.
pub fn host(url: &str) -> &str {
    let authority = split(url).0;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    host.split_once(':').map_or(host, |(h, _)| h)
}

fn is_id(id: &str, len: Option<usize>) -> bool {
    !id.is_empty()
        && len.is_none_or(|l| id.len() == l)
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

pub fn classify(url: &str) -> WebContent {
    let host = host(url).to_ascii_lowercase();
    let host = host
        .strip_prefix("www.")
        .or(host.strip_prefix("m."))
        .unwrap_or(&host);
    let (path, query) = {
        let tail = split(url).1.split('#').next().unwrap_or_default();
        tail.split_once('?').unwrap_or((tail, ""))
    };
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    match host {
        "shadertoy.com" => {
            if let ["view" | "embed", id, ..] = segments[..]
                && is_id(id, None)
            {
                return WebContent::Shadertoy(id.to_owned());
            }
        }
        "youtu.be" => {
            if let [id, ..] = segments[..]
                && is_id(id, Some(11))
            {
                return WebContent::YouTube(id.to_owned());
            }
        }
        "youtube.com" => {
            let from_query = query.split('&').find_map(|p| p.strip_prefix("v="));
            let from_path = match segments[..] {
                ["embed" | "shorts" | "live" | "v", id, ..] => Some(id),
                _ => None,
            };
            if let Some(id) = from_query.or(from_path).filter(|id| is_id(id, Some(11))) {
                return WebContent::YouTube(id.to_owned());
            }
        }
        _ => {}
    }
    WebContent::Generic(url.to_owned())
}

/// The address that is really opened, e.g. the bare shader instead of the Shadertoy page.
pub fn wallpaper_address(url: &str) -> String {
    match classify(url) {
        WebContent::Shadertoy(id) => {
            format!("https://www.shadertoy.com/embed/{id}?gui=false&t=10&paused=false&muted=true")
        }
        WebContent::YouTube(id) => format!(
            "https://www.youtube.com/embed/{id}?rel=0&autoplay=1&loop=1&controls=0&playlist={id}"
        ),
        WebContent::Generic(url) => url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes() {
        assert_eq!(
            normalize(" example.org/a ").as_deref(),
            Some("https://example.org/a")
        );
        assert_eq!(
            normalize("http://localhost:80/").as_deref(),
            Some("http://localhost:80/")
        );
        for bad in [
            "",
            "file:///c:/x",
            "javascript:alert(1)",
            "foo",
            "a b.de",
            "https://",
        ] {
            assert_eq!(normalize(bad), None, "{bad}");
        }
    }

    #[test]
    fn recognises_sites() {
        let yt = WebContent::YouTube("dQw4w9WgXcQ".into());
        for url in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=3",
            "https://youtu.be/dQw4w9WgXcQ?si=x",
            "https://m.youtube.com/shorts/dQw4w9WgXcQ",
        ] {
            assert_eq!(classify(url), yt, "{url}");
        }
        assert_eq!(
            classify("https://www.shadertoy.com/view/XsXXDn"),
            WebContent::Shadertoy("XsXXDn".into())
        );
        // A look-alike host is just a normal page.
        assert!(matches!(
            classify("https://youtube.com.evil.org/watch?v=dQw4w9WgXcQ"),
            WebContent::Generic(_)
        ));
        assert_eq!(host("https://youtube.com@evil.org:8080/x"), "evil.org");
    }
}
