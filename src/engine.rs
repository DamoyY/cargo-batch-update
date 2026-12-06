use crate::{Failure, Result};
use alloc::sync::Arc;
use cargo::{CargoResult, GlobalContext, context::cargo_home, workspace::Workspace};
use cargo_util_terminal::{Shell, Verbosity};
use error_stack::{Report, ResultExt as _};
use hyper_util::client::proxy::matcher::Matcher;
use std::{
    env, io,
    path::Path,
    sync::{Mutex, OnceLock},
};
#[derive(Clone, Default)]
struct Diagnostics(Arc<Mutex<Vec<u8>>>);
impl io::Write for Diagnostics {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|error| io::Error::other(error.to_string()))?
            .extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(super) fn result<T>(result: CargoResult<T>, context: &'static str) -> Result<T> {
    result.map_err(|error| Report::new(Failure(context)).attach(format!("{error:#}")))
}
pub(super) struct Engine {
    context: GlobalContext,
    messages: Diagnostics,
}
impl Engine {
    pub fn new(root: &Path) -> Result<Self> {
        let home = result(cargo_home(root), "could not locate Cargo home")?;
        let messages = Diagnostics::default();
        let mut shell = Shell::from_write(Box::new(messages.clone()));
        shell.set_verbosity(Verbosity::Quiet);
        let mut context = GlobalContext::new(shell, root.to_path_buf(), home);
        let configured = result(
            context.configure(
                0,
                true,
                None,
                false,
                false,
                false,
                &None,
                &[],
                &["term.progress.when = \"never\"".to_owned()],
            ),
            "could not load Cargo configuration",
        )
        .attach_with(|| root.display().to_string());
        let engine = Self { context, messages };
        engine.diagnose(configured)?;
        Ok(engine)
    }
    pub fn with_proxy(mut self) -> Result<Self> {
        let configured = configure_proxy(&mut self.context);
        self.diagnose(configured)
            .attach_with(|| self.context.cwd().display().to_string())?;
        Ok(self)
    }
    pub const fn context(&self) -> &GlobalContext {
        &self.context
    }
    pub fn update<F>(&mut self, operation: F) -> Result<()>
    where
        F: FnOnce(&mut GlobalContext) -> Result<()>,
    {
        let outcome = operation(&mut self.context);
        self.diagnose(outcome)
    }
    pub fn diagnose<T>(&self, outcome: Result<T>) -> Result<T> {
        let mut bytes = self.messages.0.lock().map_err(|error| {
            Report::new(Failure("could not read Cargo diagnostics")).attach(error.to_string())
        })?;
        let messages = core::mem::take(&mut *bytes);
        drop(bytes);
        outcome.map_err(|error| {
            let diagnostics = String::from_utf8_lossy(&messages);
            if diagnostics.trim().is_empty() {
                error
            } else {
                error.attach(diagnostics.trim().to_owned())
            }
        })
    }
}
fn configure_proxy(context: &mut GlobalContext) -> Result<()> {
    static SYSTEM_PROXY: OnceLock<Option<String>> = OnceLock::new();
    let configured: Option<String> = result(
        context.get(["http", "proxy"]),
        "could not load Cargo HTTP configuration",
    )?;
    if configured.is_some()
        || [
            "http_proxy",
            "HTTP_PROXY",
            "https_proxy",
            "HTTPS_PROXY",
            "all_proxy",
            "ALL_PROXY",
        ]
        .into_iter()
        .any(|key| env::var_os(key).is_some())
    {
        return Ok(());
    }
    let endpoint = "https://index.crates.io/"
        .parse()
        .change_context(Failure("invalid default registry URL"))?;
    let system_proxy = SYSTEM_PROXY.get_or_init(|| {
        Matcher::from_system()
            .intercept(&endpoint)
            .map(|intercept| intercept.uri().to_string())
    });
    if let Some(proxy) = system_proxy.as_deref() {
        let value = toml_edit::Value::from(proxy);
        configure(context, &format!("http.proxy={value}"))?;
    }
    Ok(())
}
pub(super) fn configure(context: &mut GlobalContext, assignment: &str) -> Result<()> {
    let layer = result(
        cargo::config::ConfigStore::parse_cli_key_value(assignment),
        "could not parse Cargo configuration override",
    )?;
    let config = result(context.config_mut(), "could not load Cargo configuration")?;
    result(config.merge(layer), "could not configure Cargo resolution")
}
pub(super) fn workspace<'context>(
    path: &Path,
    context: &'context GlobalContext,
) -> Result<Workspace<'context>> {
    result(
        Workspace::new(path, context),
        "could not load Cargo workspace",
    )
    .attach_with(|| path.display().to_string())
}
