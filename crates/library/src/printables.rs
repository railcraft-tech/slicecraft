//! printables.com through the GraphQL API its site uses: `print(id)` lists
//! the files, `getDownloadLink` gives a short-lived link to one. When
//! Printables refuses a link (signed out, it wants a browser's Turnstile
//! check), a file of an older upload is taken from the address beside its
//! preview: unofficial, not counted as a download, and it may stop working.

use std::io::Write;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use slicecraft_application::ports::{Handle, PrintDetails, RemoteFile, RemoteModel, RemoteSummary};
use url::Url;

use crate::http::{misunderstood, refused, Call, Http};
use crate::{
    clean, float, id_text, items, leading_digits, number, on_domain, segment_after, shorten, text,
    Provider, Spec,
};

pub(crate) const SPEC: Spec = Spec {
    name: "printables",
    site: Some("https://api.printables.com"),
    numeric_ids: true,
    about: "printables.com. Searches and lists models without credentials; downloads need token: the auth.access_token cookie of www.printables.com while signed in. Without it, or when Printables refuses a link, files of older uploads come from their direct address (unofficial, not counted as downloads).",
    credentials: &["token"],
    search_needs: &[],
    provider: &Printables,
};

const ORIGIN: &str = "https://www.printables.com";

/// Pictures and media are under this address.
const MEDIA: &str = "https://media.printables.com/";
/// Model files are under this address.
const FILES: &str = "https://files.printables.com/";

/// What a search hit and a model share. Every field was seen in the API's
/// replies: introspection is off, and one unknown field fails the query.
macro_rules! summary_fields {
    () => {
        "id name slug user { handle publicUsername } license { name } \
         image { filePath } likesCount downloadCount price"
    };
}

macro_rules! file_fields {
    () => {
        "id name fileSize filePreviewPath"
    };
}

/// A model with everything Printables says about printing it.
const MODEL: &str = concat!(
    "query Model($id: ID!) { print(id: $id) { ",
    summary_fields!(),
    " terms: license { disallowRemixing } summary tags { name } category { name } \
     numPieces nozzleDiameters layerHeights materials { name } \
     printDuration weight printer { name } \
     stls { ",
    file_fields!(),
    " } otherFiles { ",
    file_fields!(),
    " } gcodes { ",
    file_fields!(),
    " layerHeight nozzleDiameter material { name } printDuration weight printer { name } } \
     slas { ",
    file_fields!(),
    " layerHeight printDuration printer { name } } } }"
);

/// A model without the parts that are only nice to have. Printables renames
/// and drops fields, and one it does not know fails the whole query; the
/// title, the license, and the files must not go with it.
const MODEL_ONLY: &str = concat!(
    "query ModelOnly($id: ID!) { print(id: $id) { ",
    summary_fields!(),
    " summary stls { ",
    file_fields!(),
    " } otherFiles { ",
    file_fields!(),
    " } gcodes { ",
    file_fields!(),
    " } slas { ",
    file_fields!(),
    " } } }"
);

const SEARCH: &str = concat!(
    "query Search($query: String!, $limit: Int, $offset: Int, $ordering: SearchChoicesEnum) { \
     searchPrints2(query: $query, limit: $limit, offset: $offset, ordering: $ordering, \
     printType: print) { items { ",
    summary_fields!(),
    " } } }"
);

const LINK: &str =
    "mutation Link($printId: ID!, $source: DownloadSourceEnum!, $files: [DownloadFileInput!]) { \
    getDownloadLink(printId: $printId, source: $source, files: $files) { \
    ok errors { field messages } output { files { id link } } } }";

/// The lists of `print` and the file type `getDownloadLink` calls them.
const KINDS: [(&str, &str); 4] = [
    ("stls", "stl"),
    ("gcodes", "gcode"),
    ("slas", "sla"),
    ("otherFiles", "other"),
];

struct Printables;

/// Printables refused a link (`ok: false`), as a signed-out request is.
#[derive(Debug)]
struct NoLink(String);

impl std::fmt::Display for NoLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "printables gave no link: {}", self.0)
    }
}

impl std::error::Error for NoLink {}

/// Where an older upload keeps a file: beside its preview,
/// `media/prints/<print>/stls/<folder>/<name>_preview.png`. Newer uploads
/// keep previews apart (`media/prints/<uuid>/previews/…`) and have none.
fn direct_url(print: &str, preview: &str, name: &str) -> Option<String> {
    let segments: Vec<&str> = preview.trim_start_matches('/').split('/').collect();
    let ["media", "prints", owner, _, folder, picture] = segments[..] else {
        return None;
    };
    if owner != print || folder.is_empty() || !picture.ends_with("_preview.png") {
        return None;
    }
    let mut url = Url::parse(FILES).ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(&segments[..5])
        .push(name);
    Some(url.into())
}

/// A model as a search hit or the head of a model.
fn summary(print: &Value) -> RemoteSummary {
    let id = id_text(&print["id"]).unwrap_or_default();
    RemoteSummary {
        url: Some(match text(print, "/slug") {
            Some(slug) => format!("{ORIGIN}/model/{id}-{slug}"),
            None => format!("{ORIGIN}/model/{id}"),
        }),
        id,
        title: text(print, "/name").unwrap_or_default(),
        author: text(print, "/user/publicUsername").or_else(|| text(print, "/user/handle")),
        license: text(print, "/license/name"),
        thumbnail: text(print, "/image/filePath").map(|p| format!("{MEDIA}{p}")),
        likes: number(&print["likesCount"]),
        downloads: number(&print["downloadCount"]),
        // Printables does not say the currency.
        price: Some(match float(&print["price"]).filter(|p| *p > 0.0) {
            Some(p) => format!("{p:.2} (paid)"),
            None => "free".into(),
        }),
        ..Default::default()
    }
}

/// How a model or a G-code prints: a model lists layer heights, nozzles,
/// and materials; a G-code has one of each. Times are in hours.
fn print_details(v: &Value) -> PrintDetails {
    let first = |one: &str, list: &str| float(&v[one]).or_else(|| float(&v[list][0]));
    PrintDetails {
        layer_height_mm: first("layerHeight", "layerHeights"),
        nozzle_mm: first("nozzleDiameter", "nozzleDiameters"),
        print_time_s: float(&v["printDuration"])
            .filter(|h| *h > 0.0)
            .map(|h| (h * 3600.0).round() as u64),
        filament_g: float(&v["weight"]).filter(|g| *g > 0.0),
        parts: number(&v["numPieces"]).filter(|n| *n > 0),
        materials: text(v, "/material/name")
            .into_iter()
            .chain(items(v, "/materials").filter_map(|m| text(m, "/name")))
            .collect(),
        printer: text(v, "/printer/name"),
        ..Default::default()
    }
}

/// `query` about the model `id`, or why Printables does not take the query.
fn ask(http: &Http, query: &str, id: &str) -> Result<std::result::Result<Value, String>> {
    let request = http.post(&http.api("/graphql/")?).set("Origin", ORIGIN);
    match http.graphql_reply(Call::Cached, request, query, json!({"id": id})) {
        Err(e) if misunderstood(&e) => Ok(Err(e.to_string())),
        other => other,
    }
}

impl Provider for Printables {
    fn search(&self, http: &Http, query: &str, limit: usize) -> Result<Vec<RemoteSummary>> {
        let request = http.post(&http.api("/graphql/")?).set("Origin", ORIGIN);
        let variables =
            json!({"query": query, "limit": limit, "offset": 0, "ordering": "best_match"});
        let data = http.graphql(Call::Live, request, SEARCH, variables)?;
        Ok(items(&data, "/searchPrints2/items").map(summary).collect())
    }

    fn model_id(&self, _: &Http, url: &Url) -> Option<String> {
        on_domain(url, "printables.com")
            .then(|| segment_after(url, &["model"]))
            .flatten()
            .and_then(leading_digits)
    }

    fn model(&self, http: &Http, id: &str) -> Result<RemoteModel> {
        let mut notes = Vec::new();
        let data = match ask(http, MODEL, id)? {
            Ok(data) => data,
            Err(why) => {
                notes.push(format!(
                    "print details and tags are missing: Printables changed its API ({why})"
                ));
                ask(http, MODEL_ONLY, id)?.map_err(|e| anyhow!("printables: {e}"))?
            }
        };
        let print = &data["print"];
        if print.is_null() {
            bail!("printables has no model {id}");
        }
        let files = KINDS
            .iter()
            .flat_map(|(list, kind)| {
                items(print, &format!("/{list}")).filter_map(move |f| {
                    let name = text(f, "/name")?;
                    // The link API's file, then (after a space, which no
                    // URL holds) the direct address, when there is one.
                    let mut handle = format!("{id}/{kind}/{}", id_text(&f["id"])?);
                    if let Some(direct) =
                        text(f, "/filePreviewPath").and_then(|p| direct_url(id, &p, &name))
                    {
                        handle = format!("{handle} {direct}");
                    }
                    Some(RemoteFile {
                        name,
                        size: number(&f["fileSize"]),
                        print: print_details(f),
                        handle: Handle::new(handle),
                        ..Default::default()
                    })
                })
            })
            .collect();
        if !http.has_secret("token") {
            notes.push(format!(
                "without a token only files of older uploads download (from their direct address); set {}, or download in a browser from {ORIGIN}/model/{id}/files",
                http.where_to_set("token")
            ));
        }
        Ok(RemoteModel {
            summary: summary(print),
            remixes: print["terms"]["disallowRemixing"].as_bool().map(|no| !no),
            description: text(print, "/summary").and_then(|d| shorten(&d)),
            tags: items(print, "/tags")
                .chain(std::iter::once(&print["category"]))
                .filter_map(|t| text(t, "/name"))
                .collect(),
            print: print_details(print),
            files,
            note: (!notes.is_empty()).then(|| notes.join(". ")),
        })
    }

    fn download(&self, http: &Http, file: &RemoteFile, to: &mut dyn Write) -> Result<u64> {
        let (ids, direct) = match file.handle.as_str().split_once(' ') {
            Some((ids, direct)) => (ids, Some(direct)),
            None => (file.handle.as_str(), None),
        };
        let mut parts = ids.splitn(3, '/');
        let (Some(print), Some(kind), Some(id)) = (parts.next(), parts.next(), parts.next()) else {
            bail!("{} is not a printables file", file.name);
        };
        let error = match link(http, print, kind, id) {
            Ok(link) => return http.save(http.get(&link), to),
            Err(e) => e,
        };
        if !(refused(&error) || error.is::<NoLink>()) {
            return Err(error);
        }
        if let Some(direct) = direct {
            return http
                .save(http.get(direct), to)
                .with_context(|| format!("{error:#}; the file's direct address failed too"));
        }
        let otherwise = if http.has_secret("token") {
            "the token may have expired: copy auth.access_token again from www.printables.com"
                .to_string()
        } else {
            format!("set {}", http.where_to_set("token"))
        };
        Err(error.context(format!(
            "Printables gives this file only to a signed-in visitor. Download it in a browser from {ORIGIN}/model/{print}/files, or {otherwise}"
        )))
    }
}

/// A download link from Printables' own API: with the token when there is
/// one, else as a signed-out visitor.
fn link(http: &Http, print: &str, kind: &str, id: &str) -> Result<String> {
    let mut request = http.post(&http.api("/graphql/")?).set("Origin", ORIGIN);
    if http.has_secret("token") {
        request = http.authorized(request, "token")?;
    }
    let variables = json!({
        "printId": print,
        "source": "model_detail",
        "files": [{"fileType": kind, "ids": [id]}],
    });
    let reply = &http.graphql(Call::Live, request, LINK, variables)?["getDownloadLink"];
    if reply["ok"] != Value::Bool(true) {
        let messages: Vec<_> = items(reply, "/errors")
            .flat_map(|e| items(e, "/messages"))
            .filter_map(Value::as_str)
            .map(clean)
            .collect();
        return Err(NoLink(messages.join(", ")).into());
    }
    text(reply, "/output/files/0/link").ok_or_else(|| anyhow!("printables gave no link for {id}"))
}

#[cfg(test)]
mod tests {
    use crate::test_server::{library, Server};
    use serde_json::json;

    #[test]
    fn lists_files_and_downloads_through_a_link() {
        let server = Server::start();
        server.post(
            "/graphql/",
            "query Model",
            json!({"data": {"print": {
                "id": "77", "name": "Benchy", "slug": "benchy",
                "user": {"handle": "h", "publicUsername": "Maker"},
                "license": {"name": "CC BY"}, "terms": {"disallowRemixing": true}, "price": null, "likesCount": 5,
                "image": {"filePath": "media/prints/77/images/b.jpg"},
                "summary": "A boat", "tags": [{"name": "boat"}], "category": {"name": "Test Models"},
                "printDuration": "2.5", "weight": "29.00", "numPieces": 0, "nozzleDiameters": ["0.40"],
                "layerHeights": ["0.15", "0.28"], "materials": [{"name": "PLA"}], "printer": {"name": "Prusa MK4"},
                "stls": [{"id": "5", "name": "benchy.stl", "fileSize": 1234,
                    "filePreviewPath": "media/prints/77/stls/5_abc/benchy_preview.png"}],
                "gcodes": [{"id": "6", "name": "benchy.gcode", "fileSize": 10, "layerHeight": "0.28",
                    "nozzleDiameter": "0.40", "printDuration": "0.5", "weight": 6, "material": {"name": "PETG"},
                    "printer": {"name": "Prusa MK4S"}}], "slas": null,
                "otherFiles": [{"id": 9, "name": "notes.pdf", "fileSize": "20"}]
            }}}),
        );
        server.post(
            "/graphql/",
            "mutation Link",
            json!({"data": {"getDownloadLink": {"ok": true, "errors": null,
                "output": {"files": [{"id": "5", "link": server.url("/media/benchy.stl")}]}}}}),
        );
        server.file("/media/benchy.stl", b"solid benchy");
        let lib = library(&server, "printables", &[("token", "secret-token")]);

        let model = lib.model("77").unwrap();
        let s = &model.summary;
        assert_eq!(
            (
                s.title.as_str(),
                s.author.as_deref(),
                s.license.as_deref(),
                s.price.as_deref()
            ),
            ("Benchy", Some("Maker"), Some("CC BY"), Some("free"))
        );
        assert_eq!(
            s.url.as_deref(),
            Some("https://www.printables.com/model/77-benchy")
        );
        assert_eq!(
            s.thumbnail.as_deref(),
            Some("https://media.printables.com/media/prints/77/images/b.jpg")
        );
        assert_eq!(model.tags, ["boat", "Test Models"]);
        assert_eq!(model.remixes, Some(false));
        let p = &model.print;
        assert_eq!(
            (
                p.layer_height_mm,
                p.nozzle_mm,
                p.print_time_s,
                p.filament_g,
                p.parts
            ),
            (Some(0.15), Some(0.4), Some(9000), Some(29.0), None)
        );
        assert_eq!(
            (p.materials.as_slice(), p.printer.as_deref()),
            (&["PLA".to_string()][..], Some("Prusa MK4"))
        );
        let g = &model.files[1].print;
        assert_eq!(
            (
                g.layer_height_mm,
                g.print_time_s,
                g.filament_g,
                g.materials[0].as_str()
            ),
            (Some(0.28), Some(1800), Some(6.0), "PETG")
        );
        assert_eq!(model.files.len(), 3);
        assert_eq!(
            model.files[0].handle.as_str(),
            "77/stl/5 https://files.printables.com/media/prints/77/stls/5_abc/benchy.stl"
        );
        // With a token there is no note about signed-out downloads.
        assert!(model.note.is_none());
        assert_eq!(
            (model.files[2].handle.as_str(), model.files[2].size),
            ("77/other/9", Some(20))
        );

        let mut out = Vec::new();
        assert_eq!(lib.download(&model.files[0], &mut out).unwrap(), 12);
        assert_eq!(out, b"solid benchy");
        let link = server.request("mutation Link");
        assert_eq!(link.header("authorization"), Some("Bearer secret-token"));
        assert_eq!(
            link.json()["variables"],
            json!({"printId": "77", "source": "model_detail", "files": [{"fileType": "stl", "ids": ["5"]}]})
        );
        assert_eq!(
            server.request("/media/benchy.stl").header("authorization"),
            None
        );
    }

    #[test]
    fn a_field_printables_dropped_costs_only_the_print_details() {
        let server = Server::start();
        server.post(
            "/graphql/",
            "query ModelOnly",
            json!({"data": {"print": {"id": "77", "name": "Benchy", "license": {"name": "CC BY"},
                "stls": [{"id": "5", "name": "benchy.stl"}]}}}),
        );
        // How it answers a query with a field it does not have.
        let e = r#"{"errors":[{"message":"Cannot query field 'weight' on type 'SLAType'."}]}"#;
        server.status("POST", "/graphql/", 400, e);
        let model = library(&server, "printables", &[("token", "t")])
            .model("77")
            .unwrap();
        assert_eq!(model.summary.title, "Benchy");
        assert_eq!(model.summary.license.as_deref(), Some("CC BY"));
        assert_eq!(model.files[0].name, "benchy.stl");
        assert_eq!(model.remixes, None);
        let note = model.note.unwrap();
        assert!(
            note.contains("print details") && note.contains("SLAType"),
            "{note}"
        );
    }

    #[test]
    fn a_refused_link_says_to_renew_the_token() {
        let server = Server::start();
        server.post(
            "/graphql/",
            "mutation Link",
            json!({"data": {"getDownloadLink": {"ok": false, "output": null,
                "errors": [{"field": "non_field_error", "messages": ["turnstile_verification_failed"]}]}}}),
        );
        let lib = library(&server, "printables", &[("token", "old")]);
        let file = slicecraft_application::ports::RemoteFile {
            name: "a.stl".into(),
            handle: slicecraft_application::ports::Handle::new("1/stl/2"),
            ..Default::default()
        };
        let e = format!("{:#}", lib.download(&file, &mut Vec::new()).unwrap_err());
        assert!(
            e.contains("turnstile") && e.contains("auth.access_token"),
            "{e}"
        );
        let e = format!(
            "{:#}",
            library(&server, "printables", &[])
                .download(&file, &mut Vec::new())
                .unwrap_err()
        );
        // Signed out, without a direct address: the page, and the token to set.
        assert!(e.contains("SLICECRAFT_PRINTABLES_TOKEN"), "{e}");
        assert!(
            e.contains("https://www.printables.com/model/1/files"),
            "{e}"
        );
    }

    #[test]
    fn search_reads_hits_without_a_token() {
        let server = Server::start();
        server.post(
            "/graphql/",
            "searchPrints2",
            json!({"data": {"searchPrints2": {"items": [
                {"id": "3161", "name": "3DBenchy", "slug": "3d-benchy", "price": "12.00", "downloadCount": 7}]}}}),
        );
        let hits = library(&server, "printables", &[])
            .search("benchy", 4)
            .unwrap();
        assert_eq!((hits[0].id.as_str(), hits[0].downloads), ("3161", Some(7)));
        assert_eq!(hits[0].price.as_deref(), Some("12.00 (paid)"));
        let sent = server.request("searchPrints2").json();
        assert_eq!(sent["variables"]["limit"], 4);
        assert_eq!(sent["variables"]["ordering"], "best_match");
    }

    fn file(handle: String) -> slicecraft_application::ports::RemoteFile {
        slicecraft_application::ports::RemoteFile {
            name: "a.stl".into(),
            handle: slicecraft_application::ports::Handle::new(handle),
            ..Default::default()
        }
    }

    #[test]
    fn older_uploads_keep_their_file_beside_the_preview() {
        assert_eq!(
            super::direct_url(
                "3161",
                "media/prints/3161/stls/123914_u-1/3dbenchy_preview.png",
                "3D benchy.stl"
            )
            .as_deref(),
            Some("https://files.printables.com/media/prints/3161/stls/123914_u-1/3D%20benchy.stl")
        );
        // Newer uploads keep previews apart; another model's preview is no address.
        assert_eq!(
            super::direct_url("9", "media/prints/0a1b/previews/0a1b.png", "a.stl"),
            None
        );
        assert_eq!(
            super::direct_url("9", "media/prints/8/stls/1_u/a_preview.png", "a.stl"),
            None
        );
    }

    #[test]
    fn a_refused_link_falls_back_to_the_direct_address() {
        let server = Server::start();
        server.post(
            "/graphql/",
            "mutation Link",
            json!({"data": {"getDownloadLink": {"ok": false, "output": null,
                "errors": [{"messages": ["turnstile_verification_failed"]}]}}}),
        );
        server.file("/media/prints/1/stls/2_u/a.stl", b"solid a");
        let direct = server.url("/media/prints/1/stls/2_u/a.stl");
        let mut out = Vec::new();
        library(&server, "printables", &[])
            .download(&file(format!("1/stl/2 {direct}")), &mut out)
            .unwrap();
        assert_eq!(out, b"solid a");
        // The official way was asked first, signed out.
        assert_eq!(
            server.request("mutation Link").header("authorization"),
            None
        );

        // A 403 from the API is a refusal too.
        let forbidden = Server::start();
        forbidden.status("POST", "/graphql/", 403, "Forbidden");
        forbidden.file("/media/prints/1/stls/2_u/a.stl", b"solid a");
        let direct = forbidden.url("/media/prints/1/stls/2_u/a.stl");
        library(&forbidden, "printables", &[("token", "t")])
            .download(&file(format!("1/stl/2 {direct}")), &mut Vec::new())
            .unwrap();

        // Any other failure is not.
        let broken = Server::start();
        broken.status("POST", "/graphql/", 500, "down");
        let e = library(&broken, "printables", &[])
            .download(
                &file(format!("1/stl/2 {}", broken.url("/x"))),
                &mut Vec::new(),
            )
            .unwrap_err();
        assert!(format!("{e:#}").contains("HTTP 500"), "{e:#}");
        assert_eq!(broken.count("/x"), 0);
    }
}
