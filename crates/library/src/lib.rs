//! Online model libraries: the [`ModelLibrary`] port over each provider's
//! HTTP API. One [`Library`] type serves every provider; a provider is a
//! static [`Spec`] and its [`Provider`] functions.

#![forbid(unsafe_code)]

mod cache;
mod cults3d;
mod http;
mod makerworld;
mod meshy;
mod printables;
mod printstash;
#[cfg(any(test, feature = "testing"))]
pub mod test_server;
mod thingiverse;

use std::io::Write;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use slicecraft_application::library::Credentials;
use slicecraft_application::ports::{
    LibraryInfo, ModelLibrary, RemoteFile, RemoteModel, RemoteSummary,
};
use url::Url;

pub use crate::cache::Cache;
use crate::http::Http;

/// A provider: its name, default API base, ids, credentials, and functions.
pub(crate) struct Spec {
    name: &'static str,
    /// `None` when the provider has no public site (a self-hosted server).
    site: Option<&'static str>,
    /// Whether model ids are numbers (`3161` of `3161-3d-benchy`); others
    /// are letters, digits, `-`, and `_`.
    numeric_ids: bool,
    about: &'static str,
    /// The first is the one downloads need.
    credentials: &'static [&'static str],
    /// What its search needs; none when it searches without.
    search_needs: &'static [&'static str],
    provider: &'static dyn Provider,
}

/// What differs between providers. Each function gets the provider's
/// [`Http`]: its API base, agent, and credentials.
pub(crate) trait Provider: Sync {
    /// The model id a page URL names, when the URL is this provider's.
    fn model_id(&self, http: &Http, url: &Url) -> Option<String>;
    /// At most `limit` hits, best first.
    fn search(&self, http: &Http, query: &str, limit: usize) -> Result<Vec<RemoteSummary>>;
    /// `id` is checked: it is safe in a URL path.
    fn model(&self, http: &Http, id: &str) -> Result<RemoteModel>;
    fn download(&self, http: &Http, file: &RemoteFile, to: &mut dyn Write) -> Result<u64>;
}

const SPECS: [&Spec; 6] = [
    &printables::SPEC,
    &makerworld::SPEC,
    &thingiverse::SPEC,
    &cults3d::SPEC,
    &meshy::SPEC,
    &printstash::SPEC,
];

/// Every provider. A provider's API is its credential `url` when the user
/// set one (a self-hosted server, a proxy), else its own. `cache` keeps
/// metadata replies.
pub fn libraries(
    credentials: Arc<Credentials>,
    cache: Option<Cache>,
) -> Vec<Box<dyn ModelLibrary>> {
    let agent = http::agent();
    SPECS
        .iter()
        .map(|spec| {
            let site = credentials
                .get(spec.name, "url")
                .or(spec.site.map(str::to_string))
                .unwrap_or_default();
            let http = Http::new(
                spec,
                site,
                agent.clone(),
                credentials.clone(),
                cache.clone(),
            );
            Box::new(Library {
                spec,
                info: LibraryInfo {
                    name: spec.name,
                    site: http.site().to_string(),
                    about: spec.about,
                    credentials: spec.credentials,
                    search_needs: spec.search_needs,
                },
                http,
            }) as Box<dyn ModelLibrary>
        })
        .collect()
}

struct Library {
    spec: &'static Spec,
    info: LibraryInfo,
    http: Http,
}

impl Library {
    /// The id as the provider's API takes it, so nothing else (`../`, `?`)
    /// reaches a URL.
    fn checked_id(&self, id: &str) -> Result<String> {
        let checked = if self.spec.numeric_ids {
            leading_digits(id)
        } else {
            (!id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .then(|| id.to_string())
        };
        checked.ok_or_else(|| {
            let kind = if self.spec.numeric_ids {
                "a number"
            } else {
                "letters, digits, - and _"
            };
            anyhow!("{}:{id}: a {} id is {kind}", self.spec.name, self.spec.name)
        })
    }
}

impl ModelLibrary for Library {
    fn info(&self) -> &LibraryInfo {
        &self.info
    }

    fn model_id(&self, url: &str) -> Option<String> {
        let url = Url::parse(url).ok()?;
        self.spec.provider.model_id(&self.http, &url)
    }

    fn search(&self, query: &str, limit: usize) -> Result<Vec<RemoteSummary>> {
        let mut hits = self.spec.provider.search(&self.http, query, limit)?;
        hits.retain(|h| self.checked_id(&h.id).is_ok_and(|id| id == h.id));
        hits.truncate(limit);
        for hit in &mut hits {
            hit.provider = self.spec.name.into();
        }
        Ok(hits)
    }

    fn model(&self, id: &str) -> Result<RemoteModel> {
        let id = self.checked_id(id)?;
        let mut model = self
            .spec
            .provider
            .model(&self.http, &id)
            .with_context(|| format!("{}:{id}", self.spec.name))?;
        // Who the model is comes from the request, not the reply: a reply
        // cannot move the files into another model's directory.
        if model.summary.title.is_empty() && model.files.is_empty() {
            bail!("{}:{id}: the provider has no such model", self.spec.name);
        }
        model.summary.provider = self.spec.name.into();
        model.summary.id = id;
        let needed = self.spec.credentials[0];
        if model.note.is_none() && !self.http.has_secret(needed) {
            model.note = Some(format!("downloads need {}", self.http.where_to_set(needed)));
        }
        Ok(model)
    }

    fn download(&self, file: &RemoteFile, to: &mut dyn Write) -> Result<u64> {
        self.spec
            .provider
            .download(&self.http, file, to)
            .with_context(|| format!("{}: {}", self.spec.name, file.name))
    }
}

/// Whether `url` is on `domain` or one of its subdomains.
fn on_domain(url: &Url, domain: &str) -> bool {
    url.host_str().is_some_and(|host| {
        host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// The path segment after the first one equal to any of `keys`.
fn segment_after<'a>(url: &'a Url, keys: &[&str]) -> Option<&'a str> {
    let mut segments = url.path_segments()?;
    segments.find(|s| keys.contains(s))?;
    segments.next()
}

/// The digits a segment starts with: `123-name` gives `123`.
fn leading_digits(segment: &str) -> Option<String> {
    let digits: String = segment.chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty()).then_some(digits)
}

/// A string at a JSON pointer, when there is a non-empty one.
fn text(value: &serde_json::Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(serde_json::Value::as_str)
        .map(clean)
        .filter(|s| !s.is_empty())
}

/// The strings of the array at a JSON pointer.
fn texts<'a>(value: &'a serde_json::Value, pointer: &str) -> impl Iterator<Item = String> + 'a {
    items(value, pointer).filter_map(|v| text(v, ""))
}

/// Text from a reply, fit for a terminal: every string of a reply that is
/// shown goes through here, so no escape sequence of a server gets out.
fn clean(text: &str) -> String {
    text.replace(char::is_control, " ").trim().to_string()
}

/// The elements of the array at a JSON pointer; none when there is none.
fn items<'a>(
    value: &'a serde_json::Value,
    pointer: &str,
) -> impl Iterator<Item = &'a serde_json::Value> {
    value
        .pointer(pointer)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
}

/// A JSON number or numeric string as `u64`.
fn number(value: &serde_json::Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
}

/// A JSON number or numeric string as `f64`.
fn float(value: &serde_json::Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(first_number))
}

/// The first number in a text people wrote: `0.28 mm`, `.2`, `20%`.
fn first_number(text: &str) -> Option<f64> {
    let digit = text.find(|c: char| c.is_ascii_digit())?;
    // `.2`: a point just before the first digit belongs to it.
    let start = match text[..digit].ends_with('.') {
        true => digit - 1,
        false => digit,
    };
    let rest = &text[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// `yes` / `no` (and `true` / `false`) as people answer them.
fn yes_no(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "1" => Some(true),
        "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

/// HTML as plain text on one line: tags dropped, common entities decoded.
fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        // A tag starts `<a`, `</`, or `<!`; `a < b` and `<3` are text.
        let opens = |next: Option<&char>| {
            next.is_some_and(|n| n.is_ascii_alphabetic() || *n == '/' || *n == '!')
        };
        match c {
            '<' if !in_tag && opens(chars.peek()) => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ]
    .iter()
    .fold(out, |text, (entity, c)| text.replace(entity, c));
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A description short enough for a report: plain text, at most 600
/// characters.
fn shorten(html: &str) -> Option<String> {
    let text = plain(html);
    let short = match text.char_indices().nth(600) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    };
    (!short.is_empty()).then_some(short)
}

/// `free` for 0 cents, else the price.
fn price(cents: u64, currency: &str) -> String {
    if cents == 0 {
        "free".into()
    } else {
        format!("{}.{:02} {currency}", cents / 100, cents % 100)
    }
}

/// A JSON id (number or string) as text.
fn id_text(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(secrets: &str) -> Vec<Box<dyn ModelLibrary>> {
        libraries(
            Arc::new(Credentials::new("s.json", Some(secrets), |_| None).unwrap()),
            None,
        )
    }

    #[test]
    fn page_urls_name_their_models() {
        let libs = all(r#"{"printstash": {"url": "http://nas.local:3000"}}"#);
        let id = |url: &str| -> Option<(String, String)> {
            libs.iter()
                .find_map(|l| Some((l.info().name.to_string(), l.model_id(url)?)))
        };
        let named = |name: &str, id: &str| Some((name.to_string(), id.to_string()));
        assert_eq!(
            id("https://www.printables.com/model/123456-a-benchy/files"),
            named("printables", "123456")
        );
        assert_eq!(
            id("https://www.printables.com/cs/model/77-x"),
            named("printables", "77")
        );
        assert_eq!(
            id("https://makerworld.com/en/models/40146-benchy#profileId-2563198"),
            named("makerworld", "40146")
        );
        assert_eq!(
            id("https://www.thingiverse.com/thing:763622/files"),
            named("thingiverse", "763622")
        );
        assert_eq!(
            id("https://cults3d.com/en/3d-model/various/some-slug"),
            named("cults3d", "some-slug")
        );
        assert_eq!(
            id("http://nas.local:3000/models/42?tab=files"),
            named("printstash", "42")
        );
        assert_eq!(id("http://nas.local:3001/models/42"), None);
        assert_eq!(id("https://notprintables.com/model/1"), None);
        assert_eq!(id("https://www.printables.com/@user"), None);
    }

    #[test]
    fn ids_cannot_reach_other_api_paths() {
        let libs = all("{}");
        let lib = |name: &str| libs.iter().find(|l| l.info().name == name).unwrap();
        for (name, id) in [
            ("makerworld", "../../user-service/my/profile"),
            ("thingiverse", "?q=1"),
            ("meshy", "../tasks"),
            ("cults3d", "a/b"),
        ] {
            let e = format!("{:#}", lib(name).model(id).unwrap_err());
            assert!(e.contains(" id is "), "{name}:{id}: {e}");
        }
    }

    #[test]
    fn values_people_typed_are_read() {
        assert_eq!(first_number("<p>.2</p>"), Some(0.2));
        assert_eq!(first_number("0.28 mm"), Some(0.28));
        assert_eq!(first_number("20%"), Some(20.0));
        assert_eq!(first_number("any"), None);
        assert_eq!(first_number("approx. 0.2"), Some(0.2));
        assert_eq!(first_number("e.g. 20%"), Some(20.0));
        assert_eq!(
            plain("bolts < 5 mm, <3 <b>bold</b>"),
            "bolts < 5 mm, <3 bold"
        );
        assert_eq!(
            text(&serde_json::json!({"t": "a\u{1b}[31mb\n"}), "/t").as_deref(),
            Some("a [31mb")
        );
        assert_eq!(yes_no(" Yes "), Some(true));
        assert_eq!(yes_no("maybe"), None);
        assert_eq!(
            plain("<div><p>Ender&nbsp;3 &amp; Pro</p></div>"),
            "Ender 3 & Pro"
        );
        assert_eq!(shorten("<p></p>"), None);
        assert_eq!(shorten(&"a".repeat(700)).unwrap().chars().count(), 601);
        assert_eq!(
            (price(0, "EUR"), price(499, "EUR")),
            ("free".into(), "4.99 EUR".into())
        );
    }
}
