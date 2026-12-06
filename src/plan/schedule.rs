use super::{Upgrade, check, locked::Previous, resolve};
use crate::{
    Failure, Result, engine,
    lookup::{self, Package, Scopes},
    manifest::Inventory,
    output::{Output, Phase, Summary},
};
use alloc::collections::{BTreeMap, BTreeSet};
use error_stack::Report;
use indicatif::MultiProgress;
use rayon::prelude::*;
use std::path::Path;
struct Job<'plan, 'workspace> {
    index: usize,
    inventory: &'plan Inventory<'workspace>,
    packages: BTreeSet<&'plan Package>,
    declarations: usize,
}
struct Outcome<'plan, 'workspace> {
    index: usize,
    inventory: &'plan Inventory<'workspace>,
    diagnostics: Option<check::Diagnostics<'plan>>,
    result: Result<Upgrade<'plan, 'workspace>>,
}
struct Progress {
    lookups: Phase,
    checks: Phase,
    locks: Phase,
}
pub(super) fn plan<'plan, 'workspace>(
    inventories: &'plan [Inventory<'workspace>],
    incompatible: bool,
    output: &Output,
    summary: &mut Summary,
) -> Vec<Upgrade<'plan, 'workspace>> {
    let jobs: Vec<_> = inventories
        .par_iter()
        .enumerate()
        .map(|(index, inventory)| Job {
            index,
            inventory,
            packages: lookup::targets(inventory),
            declarations: inventory
                .manifests
                .values()
                .map(|manifest| manifest.declarations.len())
                .sum(),
        })
        .collect();
    let bars = MultiProgress::new();
    let progress = Progress {
        lookups: Phase::concurrent(
            &bars,
            "Resolve",
            jobs.iter().map(|job| job.packages.len()).sum(),
            "lookup",
        ),
        checks: Phase::concurrent(
            &bars,
            "Check",
            jobs.iter().map(|job| job.declarations).sum(),
            "declaration",
        ),
        locks: Phase::concurrent(&bars, "Lock", jobs.len(), "workspace"),
    };
    let mut by_cache = BTreeMap::<&Path, Vec<Job<'_, '_>>>::new();
    for job in jobs {
        let home = &job.inventory.workspace.cargo_home;
        by_cache.entry(home).or_default().push(job);
    }
    let mut outcomes: Vec<_> = by_cache
        .into_par_iter()
        .flat_map_iter(|(_, batch)| plan_cache(&batch, incompatible, output.verbose(), &progress))
        .collect();
    drop(progress);
    outcomes.sort_unstable_by_key(|outcome| outcome.index);
    outcomes
        .into_iter()
        .filter_map(|outcome| {
            let inventory = outcome.inventory;
            if let Some(diagnostics) = outcome.diagnostics {
                diagnostics.print(inventory, output, summary);
            }
            match outcome.result {
                Ok(upgrade) => Some(upgrade),
                Err(error) => {
                    summary.workspace_failed(output, &inventory.workspace.root_manifest, &error);
                    None
                }
            }
        })
        .collect()
}
fn plan_cache<'plan, 'workspace>(
    jobs: &[Job<'plan, 'workspace>],
    incompatible: bool,
    verbose: bool,
    progress: &Progress,
) -> Vec<Outcome<'plan, 'workspace>> {
    let mut scopes = Scopes::new();
    let mut assessments = Vec::with_capacity(jobs.len());
    assessments.resize_with(jobs.len(), || None);
    let pending = rayon::in_place_scope(|scope| {
        jobs.iter()
            .zip(&mut assessments)
            .map(|(job, assessment)| {
                let prepared = (|| {
                    let workspace = job.inventory.workspace;
                    let cargo = &workspace.engine;
                    let native = cargo
                        .diagnose(engine::workspace(&workspace.root_manifest, cargo.context()))?;
                    let previous = Previous::read(workspace, &native)?;
                    let (checks, sources) = lookup::fetch(
                        job.inventory,
                        &job.packages,
                        &progress.lookups,
                        &mut scopes,
                    )?;
                    let locked = check::member_locks(
                        job.inventory,
                        previous.resolved.as_ref().filter(|_| verbose),
                    );
                    scope.spawn(move |_| {
                        *assessment = Some(check::inspect(
                            job.inventory,
                            checks,
                            &locked,
                            incompatible,
                            verbose,
                            &progress.checks,
                        ));
                    });
                    Ok::<_, Report<Failure>>((native, previous, sources))
                })();
                prepared.inspect_err(|_error| {
                    progress.lookups.advance_by(job.packages.len());
                    progress.checks.advance_by(job.declarations);
                })
            })
            .collect::<Vec<_>>()
    });
    jobs.iter()
        .zip(pending)
        .zip(assessments)
        .map(|((job, prepared), assessment)| {
            let mut diagnostics = None;
            let result = (|| {
                let (native, previous, sources) = prepared?;
                let (edits, report) = assessment
                    .ok_or_else(|| Report::new(Failure("dependency checks did not complete")))?;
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
