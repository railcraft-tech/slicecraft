//! A self-hosted PrintStash through its REST API (`/api/v1`). A scoped
//! `psm_` key is sent as it is; an account `psk_` key is exchanged for a
//! session token first.

use std::io::Write;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use slicecraft_application::ports::{Handle, PrintDetails, RemoteFile, RemoteModel, RemoteSummary};
use url::Url;

use crate::http::{bearer, Call, Http};
use crate::{
    float, id_text, items, leading_digits, number, segment_after, shorten, text, Provider, Spec,
};

pub(crate) const SPEC: Spec = Spec {
    name: "printstash",
    site: None,
    numeric_ids: true,
    about: "A self-hosted PrintStash at url (its address, http://host:3000). Needs api_key: a scoped psm_ key, or an account psk_ key with username.",
    credentials: &["api_key", "username", "url"],
    search_needs: &["api_key", "url"],
    provider: &PrintStash,
};

struct PrintStash;

impl PrintStash {
    fn token(&self, http: &Http) -> Result<String> {
        let key = http.secret("api_key")?;
        if !key.starts_with("psk_") {
            return Ok(key);
        }
        http.session(|| {
            let body = json!({"username": http.secret("username")?, "api_key": key});
            let reply = http.json(
                Call::Live,
                http.post(&http.api("/api/v1/auth/login")?),
                Some(&body),
            )?;
            text(&reply, "/access_token").ok_or_else(|| anyhow!("printstash gave no access token"))
        })
    }

    fn get(&self, http: &Http, path: &str) -> Result<ureq::Request> {
        Ok(http
            .get(&http.api(path)?)
            .set("Authorization", &bearer(&self.token(http)?)))
    }
}

/// Width, depth, and height from three fields of `value`.
fn size(value: &Value, keys: [&str; 3]) -> Option<[f64; 3]> {
    let [x, y, z] = keys.map(|k| float(&value[k]));
    Some([x?, y?, z?])
}

/// A model as a search hit or the head of a model.
fn summary(http: &Http, model: &Value) -> RemoteSummary {
    let id = id_text(&model["id"]).unwrap_or_default();
    RemoteSummary {
        url: Some(format!("{}/models/{id}", http.site())),
        id,
        title: text(model, "/name").unwrap_or_default(),
        // The server gives its own path.
        thumbnail: text(model, "/thumbnail_url").map(|t| match t.starts_with('/') {
            true => format!("{}{t}", http.site()),
            false => t,
        }),
        size_mm: size(&model["bounding_box"], ["x_mm", "y_mm", "z_mm"]),
        ..Default::default()
    }
}

/// What PrintStash read from a sliced file.
fn print_details(metadata: &Value) -> PrintDetails {
    PrintDetails {
        layer_height_mm: float(&metadata["layer_height_mm"]),
        nozzle_mm: float(&metadata["nozzle_diameter_mm"]),
        infill_percent: float(&metadata["infill_percent"]),
        supports: metadata["support_material"].as_bool(),
        print_time_s: float(&metadata["estimated_time_s"]).map(|s| s.round() as u64),
        filament_g: float(&metadata["filament_weight_g"]),
        materials: text(metadata, "/material_type").into_iter().collect(),
        printer: text(metadata, "/printer_model"),
        other: text(metadata, "/slicer_name")
            .map(|s| ("slicer".to_string(), s))
            .into_iter()
            .collect(),
        ..Default::default()
    }
}

impl Provider for PrintStash {
    fn search(&self, http: &Http, query: &str, limit: usize) -> Result<Vec<RemoteSummary>> {
        let request = self
            .get(http, "/api/v1/models/page")?
            .query("q", query)
            .query("sort", "relevance")
            .query("limit", &limit.to_string());
        let page = http.json(Call::Live, request, None)?;
        Ok(items(&page, "/items").map(|m| summary(http, m)).collect())
    }

    fn model_id(&self, http: &Http, url: &Url) -> Option<String> {
        let site = Url::parse(http.site()).ok()?;
        let same = url.host_str() == site.host_str()
            && url.port_or_known_default() == site.port_or_known_default();
        same.then(|| segment_after(url, &["models"]))
            .flatten()
            .and_then(leading_digits)
    }

    fn model(&self, http: &Http, id: &str) -> Result<RemoteModel> {
        let model = http.json(
            Call::Cached,
            self.get(http, &format!("/api/v1/models/{id}"))?,
            None,
        )?;
        let files = items(&model, "/files")
            .filter_map(|f| {
                let metadata = &f["metadata"];
                Some(RemoteFile {
                    name: text(f, "/original_filename")?,
                    size: number(&f["size_bytes"]),
                    size_mm: size(metadata, ["bbox_x_mm", "bbox_y_mm", "bbox_z_mm"]),
                    print: print_details(metadata),
                    handle: Handle::new(id_text(&f["id"])?),
                })
            })
            .collect();
        Ok(RemoteModel {
            summary: summary(http, &model),
            description: text(&model, "/description").and_then(|d| shorten(&d)),
            tags: items(&model, "/tags")
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect(),
            files,
            ..Default::default()
        })
    }

    fn download(&self, http: &Http, file: &RemoteFile, to: &mut dyn Write) -> Result<u64> {
        // `proxy`: the server streams the file itself instead of redirecting
        // to its object storage.
        let request = self
            .get(
                http,
                &format!("/api/v1/files/{}/download", file.handle.as_str()),
            )?
            .set("X-PrintStash-Delivery", "proxy");
        http.save(request, to)
    }
}

#[cfg(test)]
mod tests {
    use crate::test_server::{library, Server};
    use serde_json::json;

    fn serve(server: &Server) {
        server.get(
            "/api/v1/models/42",
            json!({"id": 42, "name": "Bracket", "tags": ["shelf"], "thumbnail_url": "/api/v1/files/101/thumbnail",
                "bounding_box": {"x_mm": 40, "y_mm": 20, "z_mm": 10.5},
                "files": [
                {"id": 101, "original_filename": "bracket.stl", "size_bytes": 7, "file_type": "stl",
                 "metadata": {"bbox_x_mm": 40, "bbox_y_mm": 20, "bbox_z_mm": 10.5}},
                {"id": 102, "original_filename": "bracket.gcode", "size_bytes": 9, "file_type": "gcode",
                 "metadata": {"layer_height_mm": 0.2, "estimated_time_s": 3600.4, "filament_weight_g": 12.5,
                    "material_type": "PETG", "support_material": false, "slicer_name": "OrcaSlicer"}}]}),
        );
        server.file("/api/v1/files/101/download", b"solid b");
    }

    #[test]
    fn a_scoped_key_is_sent_as_it_is() {
        let server = Server::start();
        serve(&server);
        let lib = library(&server, "printstash", &[("api_key", "psm_read")]);
        let model = lib.model("42").unwrap();
        assert_eq!(model.summary.size_mm, Some([40.0, 20.0, 10.5]));
        assert_eq!(
            model.summary.thumbnail,
            Some(server.url("/api/v1/files/101/thumbnail"))
        );
        assert_eq!(model.files[0].size_mm, Some([40.0, 20.0, 10.5]));
        let p = &model.files[1].print;
        assert_eq!(
            (p.print_time_s, p.filament_g, p.supports),
            (Some(3600), Some(12.5), Some(false))
        );
        assert_eq!(
            (p.materials[0].as_str(), p.other["slicer"].as_str()),
            ("PETG", "OrcaSlicer")
        );
        assert_eq!(
            (model.summary.title.as_str(), model.files[0].handle.as_str()),
            ("Bracket", "101")
        );
        let mut out = Vec::new();
        lib.download(&model.files[0], &mut out).unwrap();
        assert_eq!(out, b"solid b");
        let download = server.request("/files/101/download");
        assert_eq!(download.header("authorization"), Some("Bearer psm_read"));
        assert_eq!(download.header("x-printstash-delivery"), Some("proxy"));
    }

    #[test]
    fn an_account_key_logs_in_once() {
        let server = Server::start();
        serve(&server);
        server.post(
            "/api/v1/auth/login",
            "psk_acct",
            json!({"access_token": "jwt", "token_type": "bearer"}),
        );
        let lib = library(
            &server,
            "printstash",
            &[("api_key", "psk_acct"), ("username", "alice")],
        );
        let model = lib.model("42").unwrap();
        lib.download(&model.files[0], &mut Vec::new()).unwrap();
        assert_eq!(
            server.request("/auth/login").json(),
            json!({"username": "alice", "api_key": "psk_acct"})
        );
        assert_eq!(
            server.request("/files/101").header("authorization"),
            Some("Bearer jwt")
        );
    }

    #[test]
    fn without_a_url_it_says_where_to_set_one() {
        let credentials =
            slicecraft_application::library::Credentials::new("s.json", None, |_| None).unwrap();
        let lib = crate::libraries(std::sync::Arc::new(credentials), None)
            .into_iter()
            .find(|l| l.info().name == "printstash")
            .unwrap();
        let e = format!("{:#}", lib.model("1").unwrap_err());
        assert!(e.contains("SLICECRAFT_PRINTSTASH_URL"), "{e}");
    }

    #[test]
    fn search_asks_the_server_for_relevant_models() {
        let server = Server::start();
        server.get(
            "/api/v1/models/page?q=shelf+bracket&sort=relevance&limit=3",
            json!({"items": [{"id": 42, "name": "Bracket", "bounding_box": {"x_mm": 1, "y_mm": 2, "z_mm": 3}}],
                "next_cursor": null, "total": 1}),
        );
        let lib = library(&server, "printstash", &[("api_key", "psm_k")]);
        let hits = lib.search("shelf bracket", 3).unwrap();
        assert_eq!(
            (hits[0].id.as_str(), hits[0].size_mm),
            ("42", Some([1.0, 2.0, 3.0]))
        );
    }
}
