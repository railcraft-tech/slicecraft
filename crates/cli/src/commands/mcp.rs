//! `slicecraft mcp` speaks MCP on standard input and output.
//! Each tool call carries its own `cwd`. The process directory stays put.

use std::sync::Arc;

use anyhow::Result;
use base64::Engine as _;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;

use super::output::{CommandOutput, Frontend};
use super::tools;

pub const INSTRUCTIONS: &str = "slicecraft prepares 3D prints. Every tool needs cwd, an absolute working directory; relative paths and slicecraft.yaml are resolved from it.\n\
Resin (Elegoo Saturn 4 Ultra 16K by default): mesh_info to check a model, resin_slice to make a .goo or .ctb, resin_info and resin_layer (output inline) to check the result, resin_edit to change exposure or convert format.\n\
FDM multi-colour (Elegoo Centauri Carbon 2, 4 CANVAS slots): fdm_project builds an OrcaSlicer/ElegooSlicer 3MF (NAME=a.stl@1 + b.stl@2 makes one object of co-registered parts; nozzle picks stock presets; template copies a user's settings), fdm_settings re-applies settings to a project, fdm_edit renames, retypes, adds and removes parts and sets per-object settings, fdm_assign and fdm_paint change slots and paint, fdm_info reads a project with its key settings and warnings, fdm_slice slices it with the installed slicer and reports time and filament per slot.\n\
Pictures: mesh_render, resin_layer, and resin_preview with output inline return images you can look at; check a model before slicing.\n\
Tools never change their input file: give a new output (fdm_thumbnail is the exception: it edits the G-code it is given). script_run chains tools in one call; script_reference lists every script function, its arguments, and the fields of its results.";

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
                        .destructive(false)
                        .open_world(false),
                );
                listed
            })
            .collect();
        Ok(ListToolsResult::with_all_items(listed))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(tool) = tools()
            .iter()
            .find(|tool| tool.name == request.name.as_ref())
        else {
            return Ok(tool_error(format!("unknown tool '{}'\n", request.name)).into());
        };
        let run = tool.run;
        let args = Value::Object(request.arguments.unwrap_or_default());
        let output =
            match tokio::task::spawn_blocking(move || run(&args).deliver(Frontend::Mcp)).await {
                Ok(output) => output,
                Err(err) => CommandOutput::error(1, format!("slicecraft: {err}\n")),
            };
        Ok(tool_result(output).into())
    }
}

fn object_schema(value: &Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

fn tool_result(output: CommandOutput) -> CallToolResult {
    let text = tool_text(&output);
    let mut content = if text.is_empty() && !output.images.is_empty() {
        Vec::new()
    } else {
        vec![ContentBlock::text(text)]
    };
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

fn tool_text(output: &CommandOutput) -> String {
    let mut text = output.stdout.clone();
    if !output.stderr.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&output.stderr);
    }
    if text.is_empty() && output.code != 0 {
        text = format!("exit {}\n", output.code);
    }
    text
}
