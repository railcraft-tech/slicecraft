//! One script function per registry tool, all from the same code. Each one
//! carries its documentation as doc comments, built from the tool's
//! description, argument schema, and return type.

use rhai::{Dynamic, EvalAltResult, Map, NativeCallContext, Position};
use serde_json::Value;

use crate::commands::files::Files;
use crate::commands::output::{Outcome, Product};
use crate::commands::Tool;

use super::api::{script_tools, Registrar};
use super::helpers::session;
use super::{convert, reference, runtime, Session};

pub fn register(registrar: &mut Registrar) {
    let mut generator = crate::commands::results_schema();
    for tool in script_tools() {
        let comments = vec![reference::tool_comments(tool, &mut generator)];
        let returns = tool.returns.rhai_type(&mut generator);
        registrar.tool(
            tool.name,
            &comments,
            &["args: Map".to_string(), returns.clone()],
            move |context: NativeCallContext, args: Map| {
                call(&session(&context), tool, args, context.call_position())
            },
        );
        registrar.tool(
            tool.name,
            &comments,
            &[returns],
            move |context: NativeCallContext| {
                call(
                    &session(&context),
                    tool,
                    Map::new(),
                    context.call_position(),
                )
            },
        );
    }
}

fn call(
    session: &Session,
    tool: &'static Tool,
    args: Map,
    position: Position,
) -> Result<Dynamic, Box<EvalAltResult>> {
    let fail = |message: String| runtime(format!("{}: {message}", tool.name), position);
    let Value::Object(mut object) = convert::from_script(session, args.into()).map_err(fail)?
    else {
        unreachable!("a map converts to an object");
    };
    if object.contains_key("cwd") {
        return Err(fail("cwd is set by the script run".into()));
    }
    // Scripts get data, not reports.
    if tool.input_schema["properties"]["format"].is_object() && !object.contains_key("format") {
        object.insert("format".into(), "json".into());
    }
    object.insert("cwd".into(), session.cwd().display().to_string().into());
    let files = Files::with_memory(&session.memory).for_task(session.task.clone());
    let outcome = (tool.run)(&Value::Object(object), &files);
    let calls = session.calls.get() + 1;
    session.calls.set(calls);
    session.task.stage(&format!(
        "call {calls}: {} {}",
        tool.name,
        if outcome.code == 0 { "done" } else { "failed" }
    ));
    if outcome.code != 0 {
        return Err(tool_error(tool, &outcome, position));
    }
    for line in outcome.notes.lines() {
        session.note(&format!("[{}] {line}", tool.name));
    }
    // Warnings live in the data a script gets; the log shows them too, as
    // the CLI and MCP reports do.
    let data = match &outcome.product {
        Product::Pictured { data, .. } => data.as_ref(),
        product => product,
    };
    if let Product::Data { value, .. } = data {
        for w in value["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            session.note(&format!("[{}] warning: {w}", tool.name));
        }
    }
    convert::into_script(session, outcome.product).map_err(fail)
}

/// The `ToolError` map a failed tool throws.
fn tool_error(tool: &Tool, outcome: &Outcome, position: Position) -> Box<EvalAltResult> {
    let output = match &outcome.product {
        Product::Text(text) | Product::Data { text, .. } => text.trim_end(),
        _ => "",
    };
    let notes = outcome.notes.trim_end();
    let notes = notes.strip_prefix("slicecraft: ").unwrap_or(notes);
    let message = if notes.is_empty() { output } else { notes };
    let mut map = Map::new();
    map.insert("tool".into(), tool.name.into());
    map.insert("code".into(), Dynamic::from(i64::from(outcome.code)));
    map.insert("message".into(), format!("{}: {message}", tool.name).into());
    map.insert("output".into(), output.into());
    EvalAltResult::ErrorRuntime(map.into(), position).into()
}
