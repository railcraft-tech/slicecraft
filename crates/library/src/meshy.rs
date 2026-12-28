//! Meshy tasks through its REST API v2: `tasks/{id}` reads a task of any
//! type, and its `model_urls` are signed links.

use std::io::Write;

use anyhow::{bail, Result};
use serde_json::Value;
use slicecraft_application::ports::{Handle, RemoteFile, RemoteModel, RemoteSummary};
use url::Url;

use crate::http::{Call, Http};
use crate::{clean, items, text, Provider, Spec};

pub(crate) const SPEC: Spec = Spec {
    name: "meshy",
    site: Some("https://api.meshy.ai"),
    numeric_ids: false,
    about: "meshy.ai models by task id (meshy:TASK_ID). Needs api_key (msy_..., Pro plan). Meshy keeps a model 3 days after its task finishes.",
    credentials: &["api_key"],
    search_needs: &["api_key"],
    provider: &Meshy,
};

struct Meshy;

/// The newest tasks a search looks through: Meshy's API has no search, so
/// it is one page of the user's own tasks, matched by prompt.
const SEARCHED: usize = 100;

/// A task as a search hit or the head of a model.
fn summary(task: &Value) -> RemoteSummary {
    let id = text(task, "/id").unwrap_or_default();
    let kind = text(task, "/type").unwrap_or_else(|| "task".into());
    RemoteSummary {
        title: text(task, "/input/prompt").unwrap_or_else(|| format!("{kind} {id}")),
        id,
        thumbnail: text(task, "/output/thumbnail_url"),
        ..Default::default()
    }
}

impl Provider for Meshy {
    fn model_id(&self, _: &Http, _: &Url) -> Option<String> {
        None
    }

    fn search(&self, http: &Http, query: &str, _: usize) -> Result<Vec<RemoteSummary>> {
        let request = http
            .get(&http.api("/openapi/v2/tasks")?)
            .query("page_size", &SEARCHED.to_string())
            .query("sort_by", "-created_at");
        let tasks = http.authorized_json(Call::Live, request, "api_key")?;
        let query = query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        Ok(items(&tasks, "/data")
            .filter(|t| t["status"] == "SUCCEEDED")
            .filter(|t| {
                text(t, "/input/prompt").is_some_and(|p| {
                    let p = p.to_lowercase();
                    words.iter().all(|w| p.contains(w))
                })
            })
            .map(summary)
            .collect())
    }

    fn model(&self, http: &Http, id: &str) -> Result<RemoteModel> {
        let request = http.get(&http.api(&format!("/openapi/v2/tasks/{id}"))?);
        // Live: a task changes until it is done, and holds signed links.
        let task = http.authorized_json(Call::Live, request, "api_key")?;
        let status = text(&task, "/status").unwrap_or_else(|| "unknown".into());
        if status != "SUCCEEDED" {
            let why = text(&task, "/task_error/message")
                .or_else(|| task["progress"].as_u64().map(|p| format!("{p}% done")))
                .map(|w| format!(" ({w})"))
                .unwrap_or_default();
            bail!("meshy task {id} is {status}{why}");
        }
        let files: Vec<_> = task
            .pointer("/output/model_urls")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(format, url)| {
                Some(RemoteFile {
                    name: format!("{id}.{}", clean(format)),
                    handle: Handle::new(url.as_str().filter(|u| !u.is_empty())?),
                    ..Default::default()
                })
            })
            .collect();
        Ok(RemoteModel {
            summary: summary(&task),
            tags: text(&task, "/type").into_iter().collect(),
            note: (!files.iter().any(|f| f.name.ends_with(".stl"))).then(|| {
                "this task made no STL: create tasks with target_formats including stl, or convert it in Meshy".to_string()
            }),
            files,
            ..Default::default()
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
    fn a_finished_task_lists_its_model_links() {
        let server = Server::start();
        server.get(
            "/openapi/v2/tasks/t-1",
            json!({"id": "t-1", "type": "text-to-3d", "status": "SUCCEEDED",
                "input": {"prompt": "a dragon"},
                "output": {"model_urls": {"glb": server.url("/a/model.glb"), "stl": server.url("/a/model.stl")}}}),
        );
        server.get(
            "/openapi/v2/tasks/t-2",
            json!({"id": "t-2", "status": "IN_PROGRESS", "progress": 40}),
        );
        server.file("/a/model.stl", b"solid dragon");
        let lib = library(&server, "meshy", &[("api_key", "msy_x")]);

        let model = lib.model("t-1").unwrap();
        assert_eq!(model.summary.title, "a dragon");
        let names: Vec<_> = model.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["t-1.glb", "t-1.stl"]);
        assert!(model.note.is_none());
        assert_eq!(
            server.request("/tasks/t-1").header("authorization"),
            Some("Bearer msy_x")
        );
        let mut out = Vec::new();
        lib.download(&model.files[1], &mut out).unwrap();
        assert_eq!(out, b"solid dragon");
        assert_eq!(server.request("/a/model.stl").header("authorization"), None);

        let e = format!("{:#}", lib.model("t-2").unwrap_err());
        assert!(e.contains("IN_PROGRESS (40% done)"), "{e}");
    }

    #[test]
    fn search_matches_prompts_of_finished_tasks() {
        let server = Server::start();
        server.get(
            "/openapi/v2/tasks?page_size=100&sort_by=-created_at",
            json!({"data": [
                {"id": "a", "status": "SUCCEEDED", "input": {"prompt": "A Dragon, red"}},
                {"id": "b", "status": "FAILED", "input": {"prompt": "dragon"}},
                {"id": "c", "status": "SUCCEEDED", "input": {"image_url": "x"}},
                {"id": "d", "status": "SUCCEEDED", "input": {"prompt": "a cat"}}], "has_more": false}),
        );
        let lib = library(&server, "meshy", &[("api_key", "msy_x")]);
        let hits = lib.search("red dragon", 10).unwrap();
        assert_eq!(
            hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
    }
}
