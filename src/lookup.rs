use crate::{Failure, Result, manifest::Inventory, output::Phase};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo::sources::source::Source;
use core::cell::RefCell;
use error_stack::{Report, ResultExt as _};
use semver::Version;
mod identity;
mod query;
mod scope;
mod sparse;
pub(super) mod versions;
pub(super) use identity::Package;
use versions::Release;
pub(super) enum Observation {
    Registry(Vec<Release>),
    Git(String),
    Path(String, Version),
}
pub(super) struct Checks<'plan>(BTreeMap<&'plan Package, Result<Option<Observation>>>);
pub(super) type Sources<'context> = Vec<Box<dyn Source + 'context>>;
pub(super) struct Lookup<'plan, 'workspace> {
    pub inventory: &'plan Inventory<'workspace>,
    pub checks: Checks<'plan>,
    pub sources: Sources<'workspace>,
}
impl Checks<'_> {
    pub fn get(&self, package: &Package) -> Option<&Result<Option<Observation>>> {
        self.0.get(package)
    }
    pub fn len(&self) -> usize {
        self.0
            .values()
            .filter(|check| !matches!(**check, Ok(None)))
            .count()
    }
    pub fn failures(&self) -> impl Iterator<Item = (&Package, &Report<Failure>)> {
        self.0.iter().filter_map(|(&package, result)| {
            let error = result.as_ref().err()?;
            Some((package, error))
        })
    }
}
pub(super) fn fetch<'plan, 'workspace>(
    inventories: &'plan [Inventory<'workspace>],
) -> Result<Vec<Lookup<'plan, 'workspace>>> {
    let targets: Vec<BTreeSet<_>> = inventories
        .iter()
        .map(|inventory| {
            inventory
                .manifests
                .values()
                .flat_map(|file| &file.declarations)
                .map(|declaration| &declaration.package)
                .collect()
        })
        .collect();
    let count = targets.iter().map(BTreeSet::len).sum();
    let progress = Phase::start("Resolve", count, "lookup");
    let scopes = RefCell::new(scope::Scopes::new());
    inventories
        .iter()
        .zip(targets)
        .map(|(inventory, packages)| {
            let workspace = inventory.workspace;
            let engine = &workspace.engine;
            let (checks, sources) = if packages.is_empty() {
                (Checks(BTreeMap::new()), Vec::new())
            } else {
                engine
                    .diagnose(query::collect(
                        engine.context(),
                        packages,
                        &progress,
                        &scopes,
                    ))
                    .attach_with(|| workspace.root_manifest.display().to_string())?
            };
            Ok(Lookup {
                inventory,
                checks,
                sources,
            })
        })
        .collect()
}
