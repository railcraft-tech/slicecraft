//! cults3d.com through its official GraphQL API, with HTTP Basic auth. The
//! API gives files only of the user's own designs.

use std::io::Write;

use anyhow::{bail, Result};
use base64::Engine;
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use slicecraft_application::ports::{Handle, PrintDetails, RemoteFile, RemoteModel, RemoteSummary};
use url::Url;

use crate::http::{Call, Http};
use crate::{items, number, on_domain, plain, price, shorten, text, Provider, Spec};

pub(crate) const SPEC: Spec = Spec {
    name: "cults3d",
    site: Some("https://cults3d.com"),
    numeric_ids: false,
    about: "cults3d.com. Every call needs username (your nick) and api_key (cults3d.com/en/api/keys). Its API gives the files of your own designs only; other designs are downloaded from their page.",
    credentials: &["username", "api_key"],
    search_needs: &["username", "api_key"],
    provider: &Cults3d,
};

/// The fields a search hit and a design share: only ones Cults3D's own
/// examples or working clients use, since one unknown field fails the
/// whole query.
macro_rules! summary_fields {
    () => {
        "name(locale: EN) url(locale: EN) creator { nick } \
         license { name(locale: EN) } price(currency: EUR) { cents }"
    };
}

const MODEL: &str = concat!(
    "query Creation($slug: String!) { creation(slug: $slug) { ",
    summary_fields!(),
    " illustrationImageUrl likesCount downloadsCount tags(locale: EN) \
     description(locale: EN) details(locale: EN) } }"
);

const SEARCH: &str = concat!(
    "query Search($query: String!, $limit: Int) { \
     creationsSearchBatch(query: $query, limit: $limit) { results { ",
    summary_fields!(),
    " } } }"
);

/// Asked apart, so a design whose files the API withholds still lists.
const FILES: &str =
    "query Files($slug: String!) { creation(slug: $slug) { blueprints { fileUrl } } }";

const NOT_YOURS: &str =
    "Cults3D's API gives files only of your own designs: download this one from its page";

struct Cults3d;

impl Cults3d {
    /// A GraphQL request with the user's Basic credentials.
    fn request(&self, http: &Http) -> Result<ureq::Request> {
        let login = format!("{}:{}", http.secret("username")?, http.secret("api_key")?);
        let basic = base64::engine::general_purpose::STANDARD.encode(login);
        Ok(http
            .post(&http.api("/graphql")?)
            .set("Authorization", &format!("Basic {basic}")))
    }
}

/// A design as a search hit or the head of a model; its slug is the last
/// part of its page.
fn summary(creation: &Value, slug: Option<&str>) -> Option<RemoteSummary> {
    let url = text(creation, "/url");
    let id = slug.map(str::to_string).or_else(|| {
        url.as_deref()?
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .map(str::to_string)
    })?;
    Some(RemoteSummary {
        id,
        title: text(creation, "/name").unwrap_or_default(),
        author: text(creation, "/creator/nick"),
        license: text(creation, "/license/name"),
        url,
        thumbnail: text(creation, "/illustrationImageUrl"),
        likes: number(&creation["likesCount"]),
        downloads: number(&creation["downloadsCount"]),
        price: number(&creation["price"]["cents"]).map(|c| price(c, "EUR")),
        ..Default::default()
    })
}

impl Provider for Cults3d {
    fn model_id(&self, _: &Http, url: &Url) -> Option<String> {
        if !on_domain(url, "cults3d.com") {
            return None;
        }
        let segments: Vec<_> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
        segments
            .contains(&"3d-model")
            .then(|| segments.last().map(|s| s.to_string()))
            .flatten()
            .filter(|s| s != "3d-model")
    }

    fn search(&self, http: &Http, query: &str, limit: usize) -> Result<Vec<RemoteSummary>> {
        let variables = json!({"query": query, "limit": limit});
        let data = http.graphql(Call::Live, self.request(http)?, SEARCH, variables)?;
        Ok(items(&data, "/creationsSearchBatch/results")
            .filter_map(|c| summary(c, None))
            .collect())
    }

    fn model(&self, http: &Http, id: &str) -> Result<RemoteModel> {
        let slug = json!({"slug": id});
        let creation = http.graphql(Call::Cached, self.request(http)?, MODEL, slug.clone())?
            ["creation"]
            .clone();
        if creation.is_null() {
            bail!("cults3d has no design {id}");
        }
        // Withheld files are a GraphQL error or nothing; failing to reach
        // Cults is an error.
        let blueprints = http
            .graphql_reply(Call::Cached, self.request(http)?, FILES, slug)?
            .map(|data| data["creation"].clone())
            .unwrap_or_default();
        let files: Vec<_> = items(&blueprints, "/blueprints")
            .filter_map(|b| text(b, "/fileUrl"))
            .filter_map(|url| {
                let last = Url::parse(&url)
                    .ok()?
                    .path_segments()?
                    .next_back()?
                    .to_string();
                Some(RemoteFile {
                    name: percent_decode_str(&last).decode_utf8_lossy().into_owned(),
                    handle: Handle::new(url),
                    ..Default::default()
                })
            })
            .collect();
        // The author's printing details are free text.
        let mut print = PrintDetails::default();
        if let Some(details) = text(&creation, "/details")
            .map(|d| plain(&d))
            .filter(|d| !d.is_empty())
        {
            print.other.insert("details".into(), details);
        }
        Ok(RemoteModel {
            summary: summary(&creation, Some(id)).unwrap_or_default(),
            description: text(&creation, "/description").and_then(|d| shorten(&d)),
            tags: items(&creation, "/tags")
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect(),
            print,
            note: files.is_empty().then(|| NOT_YOURS.to_string()),
            files,
        })
    }

    fn download(&self, http: &Http, file: &RemoteFile, to: &mut dyn Write) -> Result<u64> {
        http.save(http.get(file.handle.as_str()), to)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_server::{library, Server};
    use serde_json::json;

    #[test]
    fn own_designs_list_their_files_and_others_say_why_not() {
        let server = Server::start();
        server.post(
            "/graphql",
            "query Creation",
            json!({"data": {"creation": {"name": "Vase", "url": "https://cults3d.com/en/3d-model/home/vase",
                "creator": {"nick": "me"}, "license": {"name": "CC BY"}, "price": {"cents": 0},
                "likesCount": 4, "tags": ["vase"], "details": "<p>0.2 mm, no supports</p>"}}}),
        );
        server.post(
            "/graphql",
            "query Files",
            json!({"data": {"creation": {"blueprints": [
                {"fileUrl": server.url("/files/my%20vase.stl")},
                {"fileUrl": server.url("/files/nuts&bolts+v2.stl")}]}}}),
        );
        server.file("/files/my%20vase.stl", b"solid vase");
        let lib = library(&server, "cults3d", &[("username", "me"), ("api_key", "k")]);

        let model = lib.model("vase").unwrap();
        assert_eq!(
            (model.summary.id.as_str(), model.summary.price.as_deref()),
            ("vase", Some("free"))
        );
        assert_eq!(model.print.other["details"], "0.2 mm, no supports");
        assert_eq!(model.tags, ["vase"]);
        assert_eq!(model.files[0].name, "my vase.stl");
        assert_eq!(model.files[1].name, "nuts&bolts+v2.stl");
        assert!(model.note.is_none());
        // Basic base64("me:k").
        assert_eq!(
            server.request("query Creation").header("authorization"),
            Some("Basic bWU6aw==")
        );
        let mut out = Vec::new();
        lib.download(&model.files[0], &mut out).unwrap();
        assert_eq!(out, b"solid vase");
        assert_eq!(server.request("/files/").header("authorization"), None);

        let other = Server::start();
        other.post(
            "/graphql",
            "query Creation",
            json!({"data": {"creation": {"name": "Theirs"}}}),
        );
        other.post(
            "/graphql",
            "query Files",
            json!({"errors": [{"message": "not allowed"}]}),
        );
        let model = library(&other, "cults3d", &[("username", "me"), ("api_key", "k")])
            .model("theirs")
            .unwrap();
        assert!(model.files.is_empty());
        assert!(model.note.unwrap().contains("own designs"));

        // A server error on the files query is an error, not "not yours".
        let broken = Server::start();
        broken.post(
            "/graphql",
            "query Creation",
            json!({"data": {"creation": {"name": "Mine"}}}),
        );
        broken.status("POST", "/graphql", 500, "boom");
        let e = library(&broken, "cults3d", &[("username", "me"), ("api_key", "k")])
            .model("mine")
            .unwrap_err();
        assert!(format!("{e:#}").contains("HTTP 500"), "{e:#}");
    }

    #[test]
    fn search_takes_slugs_from_pages() {
        let server = Server::start();
        server.post(
            "/graphql",
            "creationsSearchBatch",
            json!({"data": {"creationsSearchBatch": {"results": [
                {"name": "Gear", "url": "https://cults3d.com/en/3d-model/tool/gear-box", "price": {"cents": 250}}]}}}),
        );
        let lib = library(&server, "cults3d", &[("username", "me"), ("api_key", "k")]);
        let hits = lib.search("gear", 5).unwrap();
        assert_eq!(
            (hits[0].id.as_str(), hits[0].price.as_deref()),
            ("gear-box", Some("2.50 EUR"))
        );
        assert_eq!(
            server.request("creationsSearchBatch").json()["variables"],
            json!({"query": "gear", "limit": 5})
        );
    }
}
