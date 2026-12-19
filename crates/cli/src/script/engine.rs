//! A fresh engine for one run: limits, output hooks, and the allowlist.

use std::path::{Component, Path};
use std::rc::Rc;
use std::time::{Duration, Instant};

use rhai::module_resolvers::FileModuleResolver;
use rhai::{Dynamic, Engine, EvalAltResult, ModuleResolver, Position, Shared};

use super::api::Registrar;
use super::{helpers, tools, values, Session, DEFAULT_TIMEOUT};

#[derive(Debug, Clone)]
pub struct Limits {
    pub timeout: Duration,
    pub operations: u64,
    pub call_levels: usize,
    pub expression_depth: usize,
    pub string_size: usize,
    pub array_size: usize,
    pub map_size: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            operations: 500_000_000,
            call_levels: 64,
            expression_depth: 64,
            string_size: 64 << 20,
            array_size: 1 << 20,
            map_size: 1 << 20,
        }
    }
}

/// `import` of `.rhai` files under the script's directory only.
struct ProjectModules(FileModuleResolver);

impl ModuleResolver for ProjectModules {
    fn resolve(
        &self,
        engine: &Engine,
        source: Option<&str>,
        path: &str,
        position: Position,
    ) -> Result<Shared<rhai::Module>, Box<EvalAltResult>> {
        let inside = Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
        if !inside {
            return Err(super::runtime(
                format!("import '{path}' must stay inside the script's directory"),
                position,
            ));
        }
        self.0.resolve(engine, source, path, position)
    }
}

pub fn build(session: &Rc<Session>, limits: &Limits, imports: &Path) -> Engine {
    let mut engine = Engine::new_raw();
    engine
        .set_max_operations(limits.operations)
        .set_max_call_levels(limits.call_levels)
        .set_max_expr_depths(limits.expression_depth, limits.expression_depth)
        .set_max_string_size(limits.string_size)
        .set_max_array_size(limits.array_size)
        .set_max_map_size(limits.map_size)
        .set_module_resolver(ProjectModules(FileModuleResolver::new_with_path(imports)))
        .disable_symbol("eval")
        .set_default_tag(Dynamic::from(Rc::clone(session)));
    let deadline = Instant::now().checked_add(limits.timeout);
    engine.on_progress(move |_| {
        deadline
            .is_some_and(|deadline| Instant::now() > deadline)
            .then(|| Dynamic::from("timed out"))
    });
    let printer = Rc::clone(session);
    engine.on_print(move |text| printer.print(text));
    let printer = Rc::clone(session);
    engine.on_debug(move |text, _, position| match position.line() {
        Some(line) => printer.print(&format!("[line {line}] {text}")),
        None => printer.print(text),
    });
    let mut registrar = Registrar::new(&mut engine);
    registrar.packages();
    tools::register(&mut registrar);
    registrar.module(rhai::exported_module!(values::artifact_api));
    registrar.module(rhai::exported_module!(helpers::run_api));
    engine
}
