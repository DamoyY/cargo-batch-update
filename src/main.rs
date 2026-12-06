use clap::Parser;
use error_stack::Report;
extern crate alloc;
use core::fmt;
use std::{env, path::PathBuf, process::ExitCode};
mod lookup;
mod manifest;
mod plan;
mod projects;
mod sources;
mod versions;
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
        help = "Check dependencies and print the upgrade plan without writing project files."
    )]
    dry_run: bool,
    #[arg(long, help = "Allow upgrades outside the current SemVer requirement.")]
    incompatible: bool,
}
fn main() -> ExitCode {
    let arguments = env::args_os()
        .enumerate()
        .filter_map(|(position, arg)| (position != 1 || arg != "batch-upgrade").then_some(arg));
    match run(Options::parse_from(arguments)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:?}");
            ExitCode::FAILURE
        }
    }
}
fn run(options: Options) -> Result<()> {
    let workspaces = projects::discover(options.projects, options.list.as_deref())?;
    let mut manifests = Vec::new();
    for workspace in &workspaces {
        manifests.extend(manifest::read(workspace)?);
    }
    plan::execute(&manifests, options.dry_run, options.incompatible)
}
