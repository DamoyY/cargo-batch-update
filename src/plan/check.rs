use super::{Edit, ManifestEdits, WorkspaceEdits, status};
use crate::{
    Failure,
    lookup::{Checks, Lookup},
    manifest::{Inventory, Manifest},
    output::{self, Output, Phase, Summary},
};
use error_stack::Report;
pub(super) fn all<'plan, 'workspace>(
    results: &[Lookup<'plan, 'workspace>],
    incompatible: bool,
    output: &Output,
    summary: &mut Summary,
) -> Vec<WorkspaceEdits<'plan, 'workspace>> {
    let total = results
        .iter()
        .flat_map(|entry| entry.inventory.manifests.values())
        .map(|file| file.declarations.len())
        .sum();
    let progress = Phase::start("Check", total, "declaration");
    results
        .iter()
        .map(|entry| {
            let inventory = entry.inventory;
            let checks = &entry.checks;
            let path = output.path(&inventory.workspace.root_manifest);
            progress.suspend(|| {
                for (package, error) in checks.failures() {
                    output::failure(
                        Some(format_args!(
                            "{} ({}) in {path}",
                            package.name, package.source
                        )),
                        error,
                    );
                }
            });
            let manifests = inventory
                .manifests
                .values()
                .filter_map(|manifest| {
                    let edits = check_manifest(
                        inventory,
                        manifest,
                        checks,
                        incompatible,
                        output,
                        summary,
                        &progress,
                    );
                    (!edits.is_empty())
                        .then_some((manifest.path, ManifestEdits { manifest, edits }))
                })
                .collect();
            WorkspaceEdits {
                inventory,
                manifests,
            }
        })
        .collect()
}
fn check_manifest<'manifest>(
    inventory: &Inventory<'_>,
    manifest: &'manifest Manifest<'_>,
    checks: &Checks<'_>,
    incompatible: bool,
    output: &Output,
    summary: &mut Summary,
    progress: &Phase,
) -> Vec<Edit<'manifest>> {
    let mut edits = Vec::new();
    let mut notes = Vec::new();
    let mut errors = Vec::new();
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
                incompatible,
                output.verbose(),
            ) {
                Ok((note, candidate)) => {
                    summary.checked += 1;
                    if let Some(detail) = note {
                        notes.push((declaration, detail));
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
                    summary.failed += 1;
                    errors.push((declaration, error));
                }
            },
            Some(Err(_)) => {
                summary.failed += 1;
                if output.verbose() {
                    notes.push((declaration, "lookup failed".to_owned()));
                }
            }
            Some(Ok(None)) => {
                summary.skipped += 1;
                if output.verbose() {
                    notes.push((declaration, "offline".to_owned()));
                }
            }
            None => {
                summary.failed += 1;
                errors.push((
                    declaration,
                    Report::new(Failure("missing dependency lookup")),
                ));
            }
        }
        progress.advance();
    }
    if !notes.is_empty() || !errors.is_empty() {
        progress.suspend(|| {
            output.details(manifest.path, &notes);
            let path = output.path(manifest.path);
            for (declaration, error) in errors {
                output::failure(Some(format_args!("{path}  {declaration}")), &error);
            }
        });
    }
    edits
}
