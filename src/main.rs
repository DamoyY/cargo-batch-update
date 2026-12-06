use clap::Parser;
use error_stack::Report;
extern crate alloc;
use core::fmt;
use std::{env, path::PathBuf, process::ExitCode};
mod engine;
mod files;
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
    let mut summary = output::Summary::default();
    let workspaces = projects::discover(
        options.projects,
        options.list.as_deref(),
        &output,
        &mut summary,
    );
    let inventories = manifest::read(&workspaces, &output, &mut summary);
    plan::execute(
        &inventories,
        options.dry_run,
        options.incompatible,
        &output,
        &mut summary,
    );
    Ok(summary.finish(options.dry_run))
}
