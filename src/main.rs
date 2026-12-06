use clap::Parser;
use error_stack::Report;
extern crate alloc;
use core::fmt;
use std::{env, path::PathBuf, process::ExitCode};
mod engine;
mod lookup;
mod manifest;
mod output;
mod plan;
mod projects;
#[global_allocator]
static ALLOCATOR: snmalloc_rs::SnMalloc = snmalloc_rs::SnMalloc;
type Result<T> = core::result::Result<T, Report<Failure>>;
#[derive(Debug)]
struct Failure(&'static str);
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Failure {}
#[derive(Parser)]
#[command(bin_name = "cargo batch-upgrade", version, about)]
struct Options {
    #[arg(
        value_name = "PROJECT",
        help = "Project directories. Defaults to the current directory. A member selects its workspace."
    )]
    projects: Vec<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        help = "list with one directory per line. Relative paths start at the list's directory."
    )]
    list: Option<PathBuf>,
    #[arg(
        long,
        help = "Preview manifest and lockfile changes without writing project files."
    )]
    dry_run: bool,
    #[arg(
        long,
        help = "Allow direct dependency upgrades outside the current SemVer requirement."
    )]
    incompatible: bool,
    #[arg(long, short, help = "Show the result of every dependency check.")]
    verbose: bool,
}
fn main() -> ExitCode {
    let arguments = env::args_os()
        .enumerate()
        .filter_map(|(position, arg)| (position != 1 || arg != "batch-upgrade").then_some(arg));
    match run(Options::parse_from(arguments)) {
        Ok(exit) => exit,
        Err(error) => {
            output::failure(None, &error);
            ExitCode::FAILURE
        }
    }
}
fn run(options: Options) -> Result<ExitCode> {
    let output = output::Output::new(options.verbose)?;
    let workspaces = projects::discover(options.projects, options.list.as_deref())?;
    let count = workspaces
        .iter()
        .map(|workspace| workspace.manifests.len())
        .sum();
    let reading = output::Phase::start("Read", count, "manifest");
    let mut manifests = Vec::with_capacity(count);
    for workspace in &workspaces {
        for (path, member) in &workspace.manifests {
            manifests.push(reading.completed(manifest::read(path, member.as_ref(), workspace)?));
        }
    }
    drop(reading);
    plan::execute(
        &workspaces,
        &manifests,
        options.dry_run,
        options.incompatible,
        &output,
    )
}
