//! `slicecraft mcp` speaks MCP on standard input and output.
//! Each tool call carries its own `cwd`. The process directory stays put.

use std::fmt::Write as _;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Result;
use base64::Engine as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ProgressNotificationParam,
    ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;
use slicecraft_application::task::Task;
use tokio::sync::{oneshot, watch};

use super::files::Files;
use super::output::{CommandOutput, Frontend};
use super::progress::forward_progress;
use super::tools;

pub const INSTRUCTIONS: &str = "slicecraft prepares resin and FDM prints. Every call needs an absolute cwd for relative paths and slicecraft.yaml. \
Use new output paths for edits; fdm_thumbnail edits its G-code in place. \
Image tools accept output: inline. With format: json, read data in the first text block and any notes in the next. \
Use script_run to batch tools and keep intermediate projects in mem:NAME until fdm_save. \
Use script_reference with object for one tool's arguments and return fields.";

pub fn serve() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let running = Server.serve(rmcp::transport::io::stdio_pipes()).await?;
        running.waiting().await?;
        Ok(())
    })
}

struct Server;

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("slicecraft", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(listed_tools().to_vec()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(tool) = tools()
            .iter()
            .find(|tool| tool.name == request.name.as_ref())
        else {
            return Ok(tool_error(format!("unknown tool '{}'\n", request.name)).into());
        };
        let run = tool.run;
        let args = Value::Object(request.arguments.unwrap_or_default());
        // The client cancels a call, or closes the connection: the work stops
        // at its next check instead of keeping every core busy for nobody.
        let cancelled = context.ct.clone();
        let task = Task::default().cancelled_by(Arc::new(move || cancelled.is_cancelled()));
        // With a progress token, progress lines become notifications while
        // the tool runs, so a client waiting on a long one hears from it.
        let (task, forward) = match context.meta.get_progress_token() {
            Some(token) => {
                let (updates, receiver) = watch::channel(String::new());
                let (finish, finished) = oneshot::channel();
                let peer = context.peer.clone();
                let cancelled = context.ct.clone();
                let forward = tokio::spawn(async move {
                    let mut n = 0.0;
                    let send = |message| {
                        n += 1.0;
                        let peer = peer.clone();
                        let update =
                            ProgressNotificationParam::new(token.clone(), n).with_message(message);
                        async move { peer.notify_progress(update).await.is_ok() }
                    };
                    tokio::select! {
                        biased;
                        _ = cancelled.cancelled() => {}
                        _ = forward_progress(receiver, finished, Duration::from_secs(1), send) => {}
                    }
                });
                let task = task.heard_by(Arc::new(move |p| {
                    updates.send_modify(|message| {
                        message.clear();
                        write!(message, "{p}").expect("writing to a String is infallible");
                    });
                }));
                (task, Some((finish, forward)))
            }
            None => (task, None),
        };
        let result = tokio::task::spawn_blocking(move || {
            let output = match task.check() {
                Ok(()) => run(&args, &Files::MCP.for_task(task)).deliver(Frontend::Mcp),
                Err(err) => CommandOutput::error(1, format!("slicecraft: {err}\n")),
            };
            tool_result(output)
        })
        .await
        .unwrap_or_else(|err| tool_error(format!("slicecraft: {err}\n")));
        if let Some((finish, forward)) = forward {
            let _ = finish.send(());
            let _ = forward.await;
        }
        Ok(result.into())
    }
}

fn listed_tools() -> &'static [Tool] {
    static LISTED: OnceLock<Vec<Tool>> = OnceLock::new();
    LISTED.get_or_init(|| {
        tools()
            .iter()
            .map(|tool| {
                let mut listed = Tool::new(
                    tool.name,
                    tool.description,
                    Arc::new(object_schema(&tool.input_schema)),
                );
                listed.annotations = Some(
                    ToolAnnotations::new()
                        .read_only(tool.read_only)
                        .destructive(!tool.read_only)
                        .open_world(tool.open_world),
                );
                listed
            })
            .collect()
    })
}

fn object_schema(value: &Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

fn tool_result(output: CommandOutput) -> CallToolResult {
    // The data and the notes are separate blocks, so JSON stays JSON.
    let mut content: Vec<ContentBlock> = [output.stdout, output.stderr]
        .into_iter()
        .filter(|text| !text.is_empty())
        .map(ContentBlock::text)
        .collect();
    if content.is_empty() && output.images.is_empty() {
        content.push(ContentBlock::text(match output.code {
            0 => String::new(),
            code => format!("exit {code}\n"),
        }));
    }
    for image in output.images {
        let data = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
        content.push(ContentBlock::image(data, "image/png"));
    }
    if output.code == 0 {
        CallToolResult::success(content)
    } else {
        CallToolResult::error(content)
    }
}

fn tool_error(text: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text)])
}
