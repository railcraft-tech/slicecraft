//! makerworld.com through Bambu Lab's cloud API (`api.bambulab.com`, the
//! same backend without makerworld.com's Cloudflare and CAPTCHA). Every
//! print profile is a 3MF; the raw files are listed too.

use std::io::Write;

use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use slicecraft_application::ports::{Handle, PrintDetails, RemoteFile, RemoteModel, RemoteSummary};
use url::Url;

use crate::http::{Call, Http};
use crate::{
    float, id_text, items, leading_digits, number, on_domain, segment_after, shorten, text,
    Provider, Spec,
};

pub(crate) const SPEC: Spec = Spec {
    name: "makerworld",
    site: Some("https://api.bambulab.com"),
    numeric_ids: true,
    about: "makerworld.com, through Bambu Lab's cloud API; every print profile is a .3mf. Lists models without credentials; downloads need token: the token cookie of makerworld.com while signed in.",
    credentials: &["token"],
    search_needs: &[],
    provider: &MakerWorld,
};

const REFERER: &str = "https://makerworld.com/";

struct MakerWorld;

/// A design as a search hit or the head of a model. Hits name the cover
/// `cover`, designs `coverUrl`.
fn summary(design: &Value) -> RemoteSummary {
    let id = id_text(&design["id"]).unwrap_or_default();
    RemoteSummary {
        url: Some(format!("https://makerworld.com/en/models/{id}")),
        id,
        title: text(design, "/title").unwrap_or_default(),
        author: text(design, "/designCreator/name"),
        license: text(design, "/license"),
        thumbnail: text(design, "/coverUrl").or_else(|| text(design, "/cover")),
        likes: number(&design["likeCount"]),
        downloads: number(&design["downloadCount"]),
        price: design
            .pointer("/paidSetting/isPaid")
            .and_then(Value::as_bool)
            .map(|paid| if paid { "paid" } else { "free" }.to_string()),
        ..Default::default()
    }
}

/// How a print profile prints, as the slicer measured it.
fn profile(instance: &Value) -> PrintDetails {
    let info = &instance["extention"]["modelInfo"];
    let mut materials: Vec<String> = Vec::new();
    for kind in items(instance, "/instanceFilaments").filter_map(|f| text(f, "/type")) {
        if !materials.contains(&kind) {
            materials.push(kind);
        }
    }
    PrintDetails {
        layer_height_mm: float(&info["projectSettings"]["layerHeight"]),
        nozzle_mm: float(&info["compatibility"]["nozzleDiameter"]),
        infill_percent: float(&info["projectSettings"]["sparseInfillDensity"]),
        parts: info["plates"].as_array().map(|p| p.len() as u64),
        print_time_s: number(&instance["prediction"]),
        filament_g: float(&instance["weight"]),
        materials,
        printer: text(info, "/compatibility/devProductName"),
        ..Default::default()
    }
}

impl Provider for MakerWorld {
    fn search(&self, http: &Http, query: &str, limit: usize) -> Result<Vec<RemoteSummary>> {
        let request = http
            .get(&http.api("/v1/search-service/select/design2")?)
            .set("Referer", REFERER)
            .query("keyword", query)
            .query("offset", "0")
            .query("limit", &limit.to_string());
        let found = http.json(Call::Live, request, None)?;
        Ok(items(&found, "/hits").map(summary).collect())
    }

    fn model_id(&self, _: &Http, url: &Url) -> Option<String> {
        on_domain(url, "makerworld.com")
            .then(|| segment_after(url, &["models", "model"]))
            .flatten()
            .and_then(leading_digits)
    }

    fn model(&self, http: &Http, id: &str) -> Result<RemoteModel> {
        let url = http.api(&format!("/v1/design-service/design/{id}"))?;
        let design = http.json(Call::Cached, http.get(&url).set("Referer", REFERER), None)?;
        let profiles = items(&design, "/instances").filter_map(|i| {
            let instance = id_text(&i["id"])?;
            // `A1 / P1S 0.2 mm` is one name, not a path.
            let title = text(i, "/title")
                .map(|t| t.replace(['/', '\\'], "-"))
                .unwrap_or_else(|| format!("profile {instance}"));
            Some(RemoteFile {
                name: format!("{title}.3mf"),
                size: i.pointer("/extention/modelInfo/f3mf/size").and_then(number),
                print: profile(i),
                handle: Handle::new(format!("instance/{instance}")),
                ..Default::default()
            })
        });
        let raw = items(&design, "/designExtension/model_files").filter_map(|f| {
            let name = text(f, "/modelName")?;
            let name = match text(f, "/modelType") {
                Some(kind) if !name.contains('.') => format!("{name}.{kind}"),
                _ => name,
            };
            Some(RemoteFile {
                name,
                size: number(&f["modelSize"]),
                handle: Handle::new(format!("model/{id}/{}", text(f, "/unikey")?)),
                ..Default::default()
            })
        });
        Ok(RemoteModel {
            summary: summary(&design),
            description: text(&design, "/summary").and_then(|d| shorten(&d)),
            tags: items(&design, "/tags")
                .filter_map(|t| t.as_str().map(str::to_string))
                .chain(items(&design, "/categories").filter_map(|c| text(c, "/name")))
                .collect(),
            files: profiles.chain(raw).collect(),
            ..Default::default()
        })
    }

    fn download(&self, http: &Http, file: &RemoteFile, to: &mut dyn Write) -> Result<u64> {
        // A raw file's key may hold `/`.
        let request = match file.handle.as_str().splitn(3, '/').collect::<Vec<_>>()[..] {
            ["instance", instance] => http
                .get(&http.api(&format!("/v1/design-service/instance/{instance}/f3mf"))?)
                .query("type", "download"),
            ["model", design, key] => http
                .get(&http.api(&format!("/v1/design-service/design/{design}/model"))?)
                .query("key", key),
            _ => bail!("{} is not a makerworld file", file.name),
        };
        let request = http.authorized(request.set("Referer", REFERER), "token")?;
        let link = http.json(Call::Live, request, None)?;
        let url = text(&link, "/url")
            .ok_or_else(|| anyhow!("makerworld gave no link for {}", file.name))?;
        http.save(http.get(&url), to)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_server::{library, Server};
    use serde_json::json;

    #[test]
    fn lists_profiles_and_raw_files_and_downloads_a_profile() {
        let server = Server::start();
        server.get(
            "/v1/design-service/design/40146",
            json!({
                "id": 40146, "title": "Benchy", "license": "BY-NC-SA", "likeCount": 3,
                "designCreator": {"name": "Maker", "handle": "maker"},
                "coverUrl": "https://makerworld.bblmw.com/c.jpg", "tags": ["Benchy"],
                "categories": [{"name": "Test Models"}], "paidSetting": {"isPaid": false},
                "instances": [{"id": 2563198, "title": "A1 / P1S 0.2 mm", "prediction": 9074, "weight": 52,
                    "instanceFilaments": [{"type": "PLA"}, {"type": "PETG"}, {"type": "PLA"}],
                    "extention": {"modelInfo": {"f3mf": {"size": 4321},
                        "compatibility": {"devProductName": "A1 mini", "nozzleDiameter": 0.4},
                        "projectSettings": {"layerHeight": "0.28", "sparseInfillDensity": "15%"},
                        "plates": [{}, {}]}}}],
                "designExtension": {"model_files": [
                    {"modelName": "hull", "modelType": "stl", "modelSize": 99, "unikey": "k/1"}]}
            }),
        );
        server.get(
            "/v1/design-service/instance/2563198/f3mf?type=download",
            json!({"name": "Benchy.3mf", "url": server.url("/cdn/benchy.3mf")}),
        );
        server.file("/cdn/benchy.3mf", b"PK3mf");
        server.get(
            "/v1/design-service/design/40146/model?key=k%2F1",
            json!({"name": "hull.stl", "url": server.url("/cdn/hull.stl")}),
        );
        server.file("/cdn/hull.stl", b"solid hull");
        let lib = library(&server, "makerworld", &[("token", "tok")]);

        let model = lib.model("40146").unwrap();
        let s = &model.summary;
        assert_eq!(
            (
                s.title.as_str(),
                s.author.as_deref(),
                s.price.as_deref(),
                s.likes
            ),
            ("Benchy", Some("Maker"), Some("free"), Some(3))
        );
        assert_eq!(model.tags, ["Benchy", "Test Models"]);
        let p = &model.files[0].print;
        assert_eq!(
            (p.print_time_s, p.filament_g, p.parts, p.infill_percent),
            (Some(9074), Some(52.0), Some(2), Some(15.0))
        );
        assert_eq!(
            (p.layer_height_mm, p.nozzle_mm, p.printer.as_deref()),
            (Some(0.28), Some(0.4), Some("A1 mini"))
        );
        assert_eq!(p.materials, ["PLA", "PETG"]);
        let files: Vec<_> = model
            .files
            .iter()
            .map(|f| (f.name.as_str(), f.size))
            .collect();
        assert_eq!(
            files,
            [("A1 - P1S 0.2 mm.3mf", Some(4321)), ("hull.stl", Some(99))]
        );
        assert_eq!(model.files[1].handle.as_str(), "model/40146/k/1");

        let mut out = Vec::new();
        lib.download(&model.files[0], &mut out).unwrap();
        assert_eq!(out, b"PK3mf");
        let link = server.request("f3mf");
        assert_eq!(link.header("authorization"), Some("Bearer tok"));
        assert_eq!(link.header("referer"), Some("https://makerworld.com/"));
        assert_eq!(server.request("/cdn/").header("authorization"), None);
        let mut out = Vec::new();
        lib.download(&model.files[1], &mut out).unwrap();
        assert_eq!(out, b"solid hull");
    }

    #[test]
    fn a_login_refusal_names_the_credential() {
        let server = Server::start();
        server.status(
            "GET",
            "/v1/design-service/instance/1/f3mf?type=download",
            403,
            r#"{"code":1,"error":"Please log in to download models."}"#,
        );
        let lib = library(&server, "makerworld", &[("token", "expired")]);
        let file = slicecraft_application::ports::RemoteFile {
            name: "a.3mf".into(),
            handle: slicecraft_application::ports::Handle::new("instance/1"),
            ..Default::default()
        };
        let e = format!("{:#}", lib.download(&file, &mut Vec::new()).unwrap_err());
        assert!(e.contains("HTTP 403") && e.contains("Please log in"), "{e}");
        assert!(
            e.contains("SLICECRAFT_MAKERWORLD_TOKEN") && !e.contains("expired"),
            "{e}"
        );
    }

    #[test]
    fn search_reads_hits_without_a_token() {
        let server = Server::start();
        server.get(
            "/v1/search-service/select/design2?keyword=cable+clip&offset=0&limit=3",
            json!({"total": 1, "hits": [{"id": 7, "title": "Clip", "cover": "https://x/c.jpg",
                "designCreator": {"name": "A"}, "downloadCount": 9}]}),
        );
        let hits = library(&server, "makerworld", &[])
            .search("cable clip", 3)
            .unwrap();
        assert_eq!(
            (
                hits[0].id.as_str(),
                hits[0].thumbnail.as_deref(),
                hits[0].downloads
            ),
            ("7", Some("https://x/c.jpg"), Some(9))
        );
        assert_eq!(
            hits[0].url.as_deref(),
            Some("https://makerworld.com/en/models/7")
        );
    }
}
