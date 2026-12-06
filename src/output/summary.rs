use super::{Output, quantity};
use crate::{Failure, output};
use console::style;
use error_stack::Report;
use std::{path::Path, process::ExitCode};
#[derive(Default)]
pub(crate) struct Summary {
    pub checked: usize,
    pub skipped: usize,
    pub failed_checks: usize,
    pub lookups: usize,
    pub manifests: usize,
    pub changes: usize,
    pub changed_files: usize,
    pub changed_lockfiles: usize,
    pub completed_workspaces: usize,
    pub failed_inputs: usize,
    pub failed_workspaces: usize,
}
impl Summary {
    pub fn input_failed(&mut self, output: &Output, path: &Path, error: &Report<Failure>) {
        self.failed_inputs += 1;
        output::failure(Some(format_args!("{}", output.path(path))), error);
    }
    pub fn workspace_failed(&mut self, output: &Output, path: &Path, error: &Report<Failure>) {
        self.failed_workspaces += 1;
        output::failure(Some(format_args!("{}", output.path(path))), error);
    }
    pub fn finish(&self, dry_run: bool) -> ExitCode {
        let failed = self.failed_inputs != 0 || self.failed_workspaces != 0;
        let changed = self.changed_files != 0 || self.changed_lockfiles != 0;
        let state = match (self.completed_workspaces, dry_run, failed, changed) {
            (0, _, true, _) => "Blocked",
            (_, true, true, _) => "Partial dry run",
            (_, true, false, _) => "Dry run",
            (_, false, true, true) => "Partially updated",
            (_, false, _, false) => "No changes",
            (_, false, false, true) => "Updated",
        };
        self.print(state);
        if failed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        }
    }
    fn print(&self, state: &str) {
        let manifests = quantity(self.manifests, "manifest");
        let scope = if self.changed_files == 0 {
            manifests
        } else if self.changed_files == self.manifests {
            format!("{} in {manifests}", quantity(self.changes, "change"))
        } else {
            format!(
                "{} in {}/{} manifests",
                quantity(self.changes, "change"),
                self.changed_files,
                self.manifests
            )
        };
        let offline = count_suffix(self.skipped, "offline check");
        let failed = count_suffix(self.failed_checks, "failed check");
        let inputs = count_suffix(self.failed_inputs, "failed input");
        let workspaces = count_suffix(self.failed_workspaces, "failed workspace");
        let locks = if self.changed_lockfiles == 0 {
            String::new()
        } else {
            format!(" · {}", quantity(self.changed_lockfiles, "lockfile"))
        };
        println!(
            "{} · {scope} · {} checked · {}{locks}{offline}{failed}{inputs}{workspaces}",
            style(state).bold(),
            self.checked,
            quantity(self.lookups, "lookup")
        );
    }
}
fn count_suffix(count: usize, label: &str) -> String {
    if count == 0 {
        String::new()
    } else {
        format!(" · {}", quantity(count, label))
    }
}
