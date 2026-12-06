use crate::{Failure, Result, engine, manifest::Inventory, output::Phase, projects};
use alloc::collections::{BTreeMap, BTreeSet};
use error_stack::{Report, ResultExt as _};
use semver::Version;
mod identity;
mod query;
pub(super) mod versions;
pub(super) use identity::Package;
use versions::Release;
pub(super) enum Observation {
    Registry(Vec<Release>),
    Git(String),
    Path(String, Version),
}
pub(super) struct Checks<'plan>(BTreeMap<&'plan Package, Result<Option<Observation>>>);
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
) -> Result<Vec<(&'plan Inventory<'workspace>, Checks<'plan>)>> {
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
    inventories
        .iter()
        .zip(targets)
        .map(|(inventory, packages)| {
            if packages.is_empty() {
                return Ok((inventory, Checks(BTreeMap::new())));
            }
            let path = &inventory.workspace.root_manifest;
            let root = projects::parent(path)?;
            let checks = engine::run(root, |context| {
                engine::configure_proxy(context)?;
                query::collect(context, packages.into_iter(), &progress)
            })
            .attach_with(|| path.display().to_string())?;
            Ok((inventory, Checks(checks)))
        })
        .collect()
}
