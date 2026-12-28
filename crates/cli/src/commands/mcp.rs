//! `slicecraft mcp` speaks MCP on standard input and output.
//! Each tool call carries its own `cwd`. The process directory stays put.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use base64::Engine as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ProgressNotificationParam,
    ServerCapabilities, ServerConfig, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;
use slicecraft_application::task::Task;

use super::files::Files;
use super::output::{CommandOutput, Frontend};
use super::progress::Throttle;
use super::tools;

pub const INSTRUCTIONS: &str = "slicecraft prepares 3D prints. Every tool needs cwd, an absolute working directory; relative paths and slicecraft.yaml are resolved from it.\n\
Resin (Elegoo Saturn 4 Ultra 16K by default): mesh_info to check a model, resin_slice to make a .goo, resin_info and resin_layer (output inline) to check the result, resin_edit to change exposure or waits; resin_supports puts a model on supports, and resin_project writes a CHITUBOX project (.chitubox: models placed, supports as CHITUBOX supports) with a CHITUBOX profile (.cfgx) holding the print settings, to open and print in CHITUBOX.\n\
FDM multi-colour (Elegoo Centauri Carbon 2, 4 CANVAS slots): fdm_project builds an OrcaSlicer/ElegooSlicer 3MF (NAME=a.stl@1 + b.stl@2 makes one object of co-registered parts; nozzle picks stock presets; template copies a user's settings), fdm_settings re-applies settings to a project, fdm_edit renames, retypes, adds and removes parts and sets per-object settings, fdm_assign changes slots, fdm_paint paints with a list of ops in one call (bands, boxes, spheres, capsules, polygons or label pictures drawn in a front/back/left/right/top/bottom view on what that view sees, shells, bucket fills, recolouring, despeckle), fdm_settings supports and fdm_paint supports enforce/block control where the slicer puts supports (mesh_info and mesh_render show overhangs), fdm_info reads a project with its key settings and warnings, fdm_slice slices it with the installed slicer and reports time, filament per slot, and support grams, fdm_islands checks every layer of the G-code for pieces printed in the air, and fdm_layer shows one layer with its line kinds and separate pieces.\n\
Models: library_search finds models across Printables, MakerWorld, Thingiverse, Cults3D, a PrintStash server, and the user's Meshy tasks; library_files shows one (page URL or PROVIDER:ID) with its attributes, print details, and files; library_fetch downloads its model files (STL, 3MF, OBJ, STEP, ...) to work on; library_providers says which credentials are set.\n\
Orientation: mesh_transform rotates, moves, mirrors, centres, and drops a model onto the bed (steps such as rotate=90,0,0 and drop); mesh_convert writes STL as 3MF and back, or one part alone.\n\
Size: mesh_size gives a model's, objects', and parts' dimensions in mm, whether it fits the printer, and the largest scale that does, in well under a second; mesh_scale makes a model, or objects or parts of a project, a given factor, height, width, depth, longest side, or fit (a box or the bed), keeping proportions.\n\
Pictures: mesh_render, resin_layer, resin_preview, and fdm_layer with output inline return images you can look at; check a model before slicing. mesh_render prints its frame (mm per pixel), draws a mm grid, and previews paint ops.\n\
Tools never change their input file: give a new output (fdm_thumbnail is the exception: it edits the G-code it is given). script_run chains tools in one call and can keep a project in memory between them (output mem:NAME, then fdm_save once); script_reference lists every script function; with object NAME, its arguments and the fields of its results.";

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
        let listed = tools()
            .iter()
            .map(|tool| {
                let mut listed = rmcp::model::Tool::new(
                    tool.name,
                    tool.description,
                    Arc::new(object_schema(&tool.input_schema)),
                );
                listed.annotations = Some(
                    ToolAnnotations::new()
                        .read_only(tool.read_only)
                        // Every tool that writes can replace the file its
                        // output names.
                        .destructive(!tool.read_only)
                        .open_world(tool.open_world),
                );
                listed
            })
            .collect();
        Ok(ListToolsResult::with_all_items(listed))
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
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                let peer = context.peer.clone();
                let forward = tokio::spawn(async move {
                    let mut n = 0.0;
                    while let Some(message) = rx.recv().await {
                        n += 1.0;
                        let _ = peer
                            .notify_progress(
                                ProgressNotificationParam::new(token.clone(), n)
                                    .with_message(message),
                            )
                            .await;
                    }
                });
                let throttle = Throttle::new(Duration::from_secs(1));
                let task = task.heard_by(Arc::new(move |p| {
                    if throttle.passes(&p) {
                        let _ = tx.send(p.to_string());
                    }
                }));
                (task, Some(forward))
            }
            None => (task, None),
        };
        let output = match tokio::task::spawn_blocking(move || {
            run(&args, &Files::DISK.for_task(task)).deliver(Frontend::Mcp)
        })
        .await
        {
            Ok(output) => output,
            Err(err) => CommandOutput::error(1, format!("slicecraft: {err}\n")),
        };
        if let Some(forward) = forward {
            let _ = forward.await;
        }
        Ok(tool_result(output).into())
    }
}

fn object_schema(value: &Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

fn tool_result(output: CommandOutput) -> CallToolResult {
    // The data and the notes are separate blocks, so JSON stays JSON.
    let mut content: Vec<ContentBlock> = [&output.stdout, &output.stderr]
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
    for image in &output.images {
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
