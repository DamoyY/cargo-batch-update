use super::{
    Upgrade, check,
    locked::Previous,
    resolve,
    schedule::{Job, Outcome, Progress},
};
use crate::{
    Failure, engine,
    lookup::{self, Batch, Scope},
};
use error_stack::Report;
use std::collections::HashMap;
pub(super) fn plan<'plan, 'workspace>(
    jobs: Vec<Job<'plan, 'workspace>>,
    incompatible: bool,
    verbose: bool,
    uses_external_credentials: bool,
    progress: &Progress,
) -> Vec<Outcome<'plan, 'workspace>> {
    let mut groups = Vec::<Vec<Job<'_, '_>>>::new();
    let mut scopes = HashMap::new();
    for job in jobs {
        let context = job.inventory.workspace.engine.context();
        let shareable = job
            .packages
            .iter()
            .any(|package| package.source.is_remote_registry());
        let scope = shareable
            .then(|| Scope::for_context(context, uses_external_credentials))
            .flatten();
        let group = scope.map_or(groups.len(), |key| {
            *scopes.entry(key).or_insert(groups.len())
        });
        if let Some(existing) = groups.get_mut(group) {
            existing.push(job);
        } else {
            groups.push(vec![job]);
        }
    }
    groups
        .iter()
        .flat_map(|group| plan_group(group, incompatible, verbose, progress))
        .collect()
}
fn plan_group<'plan, 'workspace>(
    jobs: &[Job<'plan, 'workspace>],
    incompatible: bool,
    verbose: bool,
    progress: &Progress,
) -> Vec<Outcome<'plan, 'workspace>> {
    let mut batch = jobs
        .first()
        .filter(|_| jobs.len() > 1)
        .map(|first| {
            Batch::prepare(
                &first.inventory.workspace.engine,
                jobs.iter().flat_map(|job| job.packages.iter().copied()),
            )
        })
        .transpose();
    jobs.iter()
        .map(|job| {
            let mut diagnostics = None;
            let result = (|| {
                let workspace = job.inventory.workspace;
                let cargo = &workspace.engine;
                let prepared = (|| {
                    let native = cargo
                        .diagnose(engine::workspace(&workspace.root_manifest, cargo.context()))?;
                    let previous = Previous::read(workspace, &native)?;
                    let shared = batch.as_mut().map_err(|error| {
                        Report::new(Failure("could not prepare registry lookups"))
                            .attach(format!("{error:?}"))
                    })?;
                    let (checks, sources) = lookup::fetch(
                        job.inventory,
                        &job.packages,
                        &progress.lookups,
                        shared.as_mut(),
                    )?;
                    Ok::<_, Report<Failure>>((native, previous, checks, sources))
                })();
                let (native, previous, checks, sources) = prepared.inspect_err(|_error| {
                    progress.lookups.advance_by(job.packages.len());
                    progress.checks.advance_by(job.declarations);
                })?;
                let locked = check::member_locks(
                    job.inventory,
                    previous.resolved.as_ref().filter(|_| verbose),
                );
                let (edits, report) = check::inspect(
                    job.inventory,
                    checks,
                    &locked,
                    incompatible,
                    verbose,
                    &progress.checks,
                );
                let failed = report.failed();
                diagnostics = Some(report);
                if failed {
                    return Err(Report::new(Failure("dependency checks failed")));
                }
                let lock = resolve::plan(&edits, &previous, sources, native)?;
                Ok(Upgrade {
                    edits,
                    lock,
                    snapshot: previous.snapshot,
                })
            })();
            progress.locks.advance();
            Outcome {
                index: job.index,
                inventory: job.inventory,
                diagnostics,
                result,
            }
        })
        .collect()
}
