use super::{Upgrade, check, work};
use crate::{
    Result,
    lookup::{self, Package},
    manifest::Inventory,
    output::{Output, Phase, Summary},
};
use alloc::collections::{BTreeMap, BTreeSet};
use indicatif::MultiProgress;
use rayon::prelude::*;
use std::path::Path;
pub(super) struct Job<'plan, 'workspace> {
    pub index: usize,
    pub inventory: &'plan Inventory<'workspace>,
    pub packages: BTreeSet<&'plan Package>,
    pub declarations: usize,
}
pub(super) struct Outcome<'plan, 'workspace> {
    pub index: usize,
    pub inventory: &'plan Inventory<'workspace>,
    pub diagnostics: Option<check::Diagnostics<'plan>>,
    pub result: Result<Upgrade<'plan, 'workspace>>,
}
pub(super) struct Progress {
    pub lookups: Phase,
    pub checks: Phase,
    pub locks: Phase,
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
    let external_credentials = lookup::external_credentials();
    let mut outcomes: Vec<_> = by_cache
        .into_par_iter()
        .flat_map_iter(|(_, cache_jobs)| {
            work::plan(
                cache_jobs,
                incompatible,
                output.verbose(),
                external_credentials,
                &progress,
            )
        })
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
