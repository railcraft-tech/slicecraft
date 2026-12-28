//! thingiverse.com through its official REST API. Every call needs an app
//! token.

use std::io::Write;

use anyhow::{anyhow, Result};
use serde_json::Value;
use slicecraft_application::ports::{Handle, PrintDetails, RemoteFile, RemoteModel, RemoteSummary};
use url::Url;

use crate::http::{Call, Http};
use crate::{
    first_number, items, leading_digits, number, on_domain, plain, shorten, text, yes_no, Provider,
    Spec,
};

pub(crate) const SPEC: Spec = Spec {
    name: "thingiverse",
    site: Some("https://api.thingiverse.com"),
    numeric_ids: true,
    about:
        "thingiverse.com. Every call needs token: an app token from thingiverse.com/apps/create.",
    credentials: &["token"],
    search_needs: &["token"],
    provider: &Thingiverse,
};

struct Thingiverse;

impl Thingiverse {
    fn get(&self, http: &Http, call: Call, url: Url) -> Result<Value> {
        http.authorized_json(call, http.get(url.as_str()), "token")
    }

    fn api(&self, http: &Http, segments: &[&str]) -> Result<Url> {
        let mut url = Url::parse(&http.api("")?)?;
        url.path_segments_mut()
            .map_err(|()| anyhow!("thingiverse's address cannot take a path"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }
}

/// A thing as a search hit or the head of a model.
fn summary(thing: &Value) -> RemoteSummary {
    let id = crate::id_text(&thing["id"]).unwrap_or_default();
    RemoteSummary {
        url: text(thing, "/public_url")
            .or_else(|| Some(format!("https://www.thingiverse.com/thing:{id}"))),
        id,
        title: text(thing, "/name").unwrap_or_default(),
        author: text(thing, "/creator/name"),
        license: text(thing, "/license"),
        thumbnail: text(thing, "/thumbnail"),
        likes: number(&thing["like_count"]),
        downloads: number(&thing["download_count"]),
        ..Default::default()
    }
}

/// A layer height as people type it: `.2`, `0.28 mm`, `200 microns`.
fn layer_height(text: &str) -> Option<f64> {
    let n = first_number(text)?;
    let lower = text.to_lowercase();
    let mm = if lower.contains("micron") || lower.contains("µm") || lower.contains("um") {
        n / 1000.0
    } else {
        n
    };
    (0.005..=2.0).contains(&mm).then_some(mm)
}

/// The "Print Settings" part the author filled in: free text in HTML.
fn print_settings(thing: &Value) -> PrintDetails {
    let mut print = PrintDetails::default();
    let settings = items(thing, "/details_parts")
        .filter(|p| p["type"] == "settings")
        .flat_map(|p| items(p, "/data"))
        .filter_map(Value::as_object)
        .flatten();
    let mut printer = (None, None);
    for (key, value) in settings {
        let value = plain(value.as_str().unwrap_or_default());
        if value.is_empty() {
            continue;
        }
        // Values the fields cannot hold stay as typed, in `other`.
        let read = match key.as_str() {
            "printer brand" => {
                printer.0 = Some(value);
                continue;
            }
            "printer" => {
                printer.1 = Some(value);
                continue;
            }
            "filament_material" => {
                print.materials.push(value);
                continue;
            }
            "rafts" => yes_no(&value).map(|v| print.rafts = Some(v)),
            "supports" => yes_no(&value).map(|v| print.supports = Some(v)),
            "resolution" => layer_height(&value).map(|v| print.layer_height_mm = Some(v)),
            "infill" => first_number(&value).map(|v| print.infill_percent = Some(v)),
            _ => None,
        };
        if read.is_none() {
            print.other.insert(key.replace('_', " "), value);
        }
    }
    print.printer = match printer {
        (Some(brand), Some(model)) => Some(format!("{brand} {model}")),
        (brand, model) => model.or(brand),
    };
    print
}

impl Provider for Thingiverse {
    fn model_id(&self, _: &Http, url: &Url) -> Option<String> {
        if !on_domain(url, "thingiverse.com") {
            return None;
        }
        url.path_segments()?
            .find_map(|s| s.strip_prefix("thing:"))
            .and_then(leading_digits)
    }

    fn search(&self, http: &Http, query: &str, limit: usize) -> Result<Vec<RemoteSummary>> {
        let mut url = self.api(http, &["search", query])?;
        url.query_pairs_mut()
            .append_pair("type", "things")
            .append_pair("per_page", &limit.to_string())
            .append_pair("sort", "relevant");
        let found = self.get(http, Call::Live, url)?;
        Ok(items(&found, "/hits").map(summary).collect())
    }

    fn model(&self, http: &Http, id: &str) -> Result<RemoteModel> {
        let thing = self.get(http, Call::Cached, self.api(http, &["things", id])?)?;
        let files = self.get(
            http,
            Call::Cached,
            self.api(http, &["things", id, "files"])?,
        )?;
        let files = files
            .as_array()
            .ok_or_else(|| anyhow!("thingiverse listed no files for {id}"))?
            .iter()
            .filter_map(|f| {
                Some(RemoteFile {
                    name: text(f, "/name")?,
                    size: number(&f["size"]),
                    // The CDN link needs no token; the API link redirects there.
                    handle: Handle::new(
                        text(f, "/direct_url").or_else(|| text(f, "/download_url"))?,
                    ),
                    ..Default::default()
                })
            })
            .collect();
        Ok(RemoteModel {
            summary: summary(&thing),
            description: text(&thing, "/description").and_then(|d| shorten(&d)),
            tags: items(&thing, "/tags")
                .filter_map(|t| text(t, "/name").or_else(|| text(t, "/tag")))
                .collect(),
            print: print_settings(&thing),
            files,
            ..Default::default()
        })
    }

    fn download(&self, http: &Http, file: &RemoteFile, to: &mut dyn Write) -> Result<u64> {
        // Only the API gets the token.
        let url = file.handle.as_str();
        let request = if http.is_api(url) {
            http.authorized(http.get(url), "token")?
        } else {
            http.get(url)
        };
        http.save(request, to)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_server::{library, Server};
    use serde_json::json;

    #[test]
    fn lists_files_and_keeps_the_token_on_the_api() {
        let server = Server::start();
        let cdn = Server::start();
        server.get(
            "/things/763622",
            json!({"id": 763622, "name": "#3DBenchy", "license": "CC BY-ND",
                "creator": {"name": "CreativeTools"}, "like_count": 9, "tags": [{"name": "boat"}],
                "public_url": "https://www.thingiverse.com/thing:763622",
                "details_parts": [{"type": "summary"}, {"type": "settings", "name": "Print Settings", "data": [{
                    "printer brand": "<div><p>Creality</p></div>", "printer": "<p>Ender 3 Pro</p>",
                    "rafts": "No", "supports": "Yes", "resolution": "<p>.2</p>", "infill": "<p>20%</p>",
                    "filament_material": "<p>PETG</p>", "filament_color": "<p>Any</p>"}]},
                    {"type": "settings", "data": [{"resolution": "200 microns", "rafts": "Doesn't Matter"}]}]}),
        );
        server.get(
            "/things/763622/files",
            json!([
                {"id": 1, "name": "3DBenchy.stl", "size": 11,
                 "download_url": server.url("/files/1/download"),
                 "direct_url": cdn.url("/cdn/3DBenchy.stl")},
                {"id": 2, "name": "manual.pdf", "size": 5,
                 "download_url": server.url("/files/2/download"), "direct_url": null}
            ]),
        );
        cdn.file("/cdn/3DBenchy.stl", b"solid bench");
        server.redirect("/files/2/download", &cdn.url("/cdn/manual.pdf"));
        cdn.file("/cdn/manual.pdf", b"%PDF");
        let lib = library(&server, "thingiverse", &[("token", "app-token")]);

        let model = lib.model("763622").unwrap();
        assert_eq!(model.summary.author.as_deref(), Some("CreativeTools"));
        assert_eq!(
            (model.summary.likes, model.tags.as_slice()),
            (Some(9), &["boat".to_string()][..])
        );
        let p = &model.print;
        assert_eq!(p.printer.as_deref(), Some("Creality Ender 3 Pro"));
        assert_eq!(
            (p.rafts, p.supports, p.layer_height_mm, p.infill_percent),
            (Some(false), Some(true), Some(0.2), Some(20.0))
        );
        assert_eq!(
            (p.materials[0].as_str(), p.other["filament color"].as_str()),
            ("PETG", "Any")
        );
        // A second settings part: microns read as mm, an unclear answer kept as typed.
        assert_eq!(super::layer_height("200 microns"), Some(0.2));
        assert_eq!(super::layer_height("Low"), None);
        assert_eq!(p.other["rafts"], "Doesn't Matter");
        assert_eq!(model.files.len(), 2);
        assert_eq!(
            server
                .request("/things/763622/files")
                .header("authorization"),
            Some("Bearer app-token")
        );

        let mut out = Vec::new();
        lib.download(&model.files[0], &mut out).unwrap();
        assert_eq!(out, b"solid bench");
        assert_eq!(
            cdn.request("/cdn/3DBenchy.stl").header("authorization"),
            None
        );

        let mut out = Vec::new();
        lib.download(&model.files[1], &mut out).unwrap();
        assert_eq!(out, b"%PDF");
        assert_eq!(
            server.request("/files/2/download").header("authorization"),
            Some("Bearer app-token")
        );
        // A redirect never carries the token on.
        assert_eq!(cdn.request("/cdn/manual.pdf").header("authorization"), None);
    }

    #[test]
    fn every_call_needs_the_token() {
        let server = Server::start();
        let e = format!(
            "{:#}",
            library(&server, "thingiverse", &[]).model("1").unwrap_err()
        );
        assert!(e.contains("SLICECRAFT_THINGIVERSE_TOKEN"), "{e}");
    }

    #[test]
    fn search_reads_hits() {
        let server = Server::start();
        server.get(
            "/search/cable%20clip?type=things&per_page=2&sort=relevant",
            json!({"total": 1, "hits": [{"id": 5, "name": "Clip", "creator": {"name": "A"},
                "thumbnail": "https://cdn/t.jpg", "like_count": 3}]}),
        );
        let lib = library(&server, "thingiverse", &[("token", "t")]);
        let hits = lib.search("cable clip", 2).unwrap();
        assert_eq!(
            (hits[0].id.as_str(), hits[0].title.as_str(), hits[0].likes),
            ("5", "Clip", Some(3))
        );
        assert_eq!(
            hits[0].url.as_deref(),
            Some("https://www.thingiverse.com/thing:5")
        );
    }
}
