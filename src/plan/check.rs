use super::{Edit, ManifestEdits, WorkspaceEdits, status};
use crate::{
    Failure,
    lookup::{Checks, Package},
    manifest::{Declaration, Inventory, Manifest},
    output::{self, Output, Phase, Summary},
};
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use cargo::{resolver::Resolve, workspace::PackageId};
use error_stack::Report;
use rayon::prelude::*;
use std::path::Path;
pub(super) type MemberLocks = BTreeMap<PackageId, Vec<PackageId>>;
pub(super) struct Diagnostics<'plan> {
    lookups: usize,
    lookup_errors: Vec<(&'plan Package, Arc<Report<Failure>>)>,
    reports: Vec<ManifestReport<'plan>>,
}
#[derive(Default)]
struct ManifestReport<'plan> {
    checked: usize,
    skipped: usize,
    failed: usize,
    notes: Vec<(&'plan Declaration, String)>,
    errors: Vec<(&'plan Declaration, Report<Failure>)>,
}
impl Diagnostics<'_> {
    pub fn failed(&self) -> bool {
        self.reports.iter().any(|report| report.failed != 0)
    }
    pub fn print(&self, inventory: &Inventory<'_>, output: &Output, summary: &mut Summary) {
        summary.lookups += self.lookups;
        let root = output.path(&inventory.workspace.root_manifest);
        for entry in &self.lookup_errors {
            let package = entry.0;
            output::failure(
                Some(format_args!(
                    "{} ({}) in {root}",
                    package.name, package.source
                )),
                &entry.1,
            );
        }
        for (manifest, report) in inventory.manifests.values().zip(&self.reports) {
            summary.checked += report.checked;
            summary.skipped += report.skipped;
            summary.failed_checks += report.failed;
            output.details(manifest.path, &report.notes);
            let path = output.path(manifest.path);
            for entry in &report.errors {
                output::failure(Some(format_args!("{path}  {}", entry.0)), &entry.1);
            }
        }
    }
}
pub(super) fn inspect<'plan, 'workspace>(
    inventory: &'plan Inventory<'workspace>,
    checks: Checks<'plan>,
    locked: &MemberLocks,
    incompatible: bool,
    verbose: bool,
    progress: &Phase,
) -> (WorkspaceEdits<'plan, 'workspace>, Diagnostics<'plan>) {
    let manifests: Vec<_> = inventory.manifests.values().collect();
    let assessed: Vec<_> = manifests
        .par_iter()
        .map(|&manifest| {
            let (edits, report) =
                assess(inventory, manifest, &checks, locked, incompatible, verbose);
            progress.advance_by(manifest.declarations.len());
            (edits, report)
        })
        .collect();
    let lookups = checks.len();
    let mut diagnostics = Diagnostics {
        lookups,
        lookup_errors: checks.into_failures().collect(),
        reports: Vec::with_capacity(assessed.len()),
    };
    let edits = assessed
        .into_iter()
        .filter_map(|(edits, report)| {
            diagnostics.reports.push(report);
            let path: &Path = edits.manifest.path;
            (!edits.edits.is_empty()).then_some((path, edits))
        })
        .collect();
    (
        WorkspaceEdits {
            inventory,
            manifests: edits,
        },
        diagnostics,
    )
}
pub(super) fn member_locks(inventory: &Inventory<'_>, previous: Option<&Resolve>) -> MemberLocks {
    previous.map_or_else(BTreeMap::new, |resolve| {
        inventory
            .manifests
            .values()
            .filter_map(|manifest| {
                let id = manifest.member?.id;
                let dependencies = resolve.deps(id).map(|(dependency, _)| dependency).collect();
                Some((id, dependencies))
            })
            .collect()
    })
}
fn assess<'plan, 'workspace>(
    inventory: &'plan Inventory<'workspace>,
    manifest: &'plan Manifest<'workspace>,
    checks: &Checks<'_>,
    locked: &MemberLocks,
    incompatible: bool,
    verbose: bool,
) -> (ManifestEdits<'plan, 'workspace>, ManifestReport<'plan>) {
    let mut edits = Vec::new();
    let mut report = ManifestReport::default();
    for declaration in &manifest.declarations {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "Multiple declarations can share the same lookup result"
        )]
        match checks.get(&declaration.package) {
            Some(Ok(Some(observation))) => match status::inspect(
                inventory,
                manifest,
                declaration,
                observation,
                locked,
                incompatible,
                verbose,
            ) {
                Ok((note, candidate)) => {
                    report.checked += 1;
                    if let Some(detail) = note {
                        report.notes.push((declaration, detail));
                    }
                    if let Some((replacement, requirement)) =
                        candidate.zip(declaration.version.as_ref())
                    {
                        edits.push(Edit {
                            declaration,
                            requirement,
                            replacement,
                        });
                    }
                }
                Err(error) => {
                    report.failed += 1;
                    report.errors.push((declaration, error));
                }
            },
            Some(Err(_)) => {
                report.failed += 1;
                if verbose {
                    report.notes.push((declaration, "lookup failed".to_owned()));
                }
            }
            Some(Ok(None)) => {
                report.skipped += 1;
                if verbose {
                    report.notes.push((declaration, "offline".to_owned()));
                }
            }
            None => {
                report.failed += 1;
                report.errors.push((
                    declaration,
                    Report::new(Failure("missing dependency lookup")),
                ));
            }
        }
    }
    (ManifestEdits { manifest, edits }, report)
}
