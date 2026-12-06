use crate::{Failure, Result, manifest::Inventory, output::Phase};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo::sources::source::Source;
use error_stack::{Report, ResultExt as _};
use semver::Version;
mod identity;
mod query;
mod scope;
mod sparse;
pub(super) mod versions;
pub(super) use identity::Package;
pub(super) use scope::Scopes;
use versions::Release;
pub(super) enum Observation {
    Registry(Vec<Release>),
    Git(String),
    Path(String, Version),
}
pub(super) struct Checks<'plan>(BTreeMap<&'plan Package, Result<Option<Observation>>>);
pub(super) type Sources<'context> = Vec<Box<dyn Source + 'context>>;
impl<'plan> Checks<'plan> {
    pub fn get(&self, package: &Package) -> Option<&Result<Option<Observation>>> {
        self.0.get(package)
    }
    pub fn len(&self) -> usize {
        self.0
            .values()
            .filter(|check| !matches!(**check, Ok(None)))
            .count()
    }
    pub fn into_failures(self) -> impl Iterator<Item = (&'plan Package, Report<Failure>)> {
        self.0.into_iter().filter_map(|(package, result)| {
            let error = result.err()?;
            Some((package, error))
        })
    }
}
pub(super) fn targets<'plan>(inventory: &'plan Inventory<'_>) -> BTreeSet<&'plan Package> {
    inventory
        .manifests
        .values()
        .flat_map(|file| &file.declarations)
        .map(|declaration| &declaration.package)
        .collect()
}
pub(super) fn fetch<'plan, 'workspace>(
    inventory: &Inventory<'workspace>,
    packages: &BTreeSet<&'plan Package>,
    progress: &Phase,
    scopes: &mut Scopes<'workspace>,
) -> Result<(Checks<'plan>, Sources<'workspace>)> {
    if packages.is_empty() {
        return Ok((Checks(BTreeMap::new()), Vec::new()));
    }
    let workspace = inventory.workspace;
    let engine = &workspace.engine;
    engine
        .diagnose(query::collect(
            engine.context(),
            packages.iter().copied(),
            progress,
            scopes,
        ))
        .attach_with(|| workspace.root_manifest.display().to_string())
}
