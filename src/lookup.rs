use crate::{Failure, Result, manifest::Inventory, output::Phase};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use cargo::sources::source::Source;
use error_stack::{Report, ResultExt as _};
use semver::Version;
mod batch;
mod identity;
mod query;
mod registry;
mod scope;
pub(super) mod versions;
pub(super) use batch::Batch;
pub(super) use identity::Package;
pub(super) use scope::{Scope, external_credentials};
use versions::Release;
#[derive(Clone)]
pub(super) enum Observation {
    Registry(Arc<[Release]>),
    Git(String),
    Path(String, Version),
}
type Check = core::result::Result<Option<Observation>, Arc<Report<Failure>>>;
pub(super) struct Checks<'plan>(BTreeMap<&'plan Package, Check>);
pub(super) type Sources<'context> = Vec<Box<dyn Source + 'context>>;
impl<'plan> Checks<'plan> {
    pub fn get(&self, package: &Package) -> Option<&Check> {
        self.0.get(package)
    }
    pub fn len(&self) -> usize {
        self.0
            .values()
            .filter(|check| !matches!(**check, Ok(None)))
            .count()
    }
    pub fn into_failures(self) -> impl Iterator<Item = (&'plan Package, Arc<Report<Failure>>)> {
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
    batch: Option<&mut Batch<'plan, 'workspace>>,
) -> Result<(Checks<'plan>, Sources<'workspace>)> {
    if packages.is_empty() {
        return Ok((Checks(BTreeMap::new()), Vec::new()));
    }
    let workspace = inventory.workspace;
    let engine = &workspace.engine;
    let (observed, sources) = engine
        .diagnose(query::collect(
            engine.context(),
            packages.iter().copied(),
            query::Pass::Workspace { batch, progress },
        ))
        .attach_with(|| workspace.root_manifest.display().to_string())?;
    Ok((Checks(observed.into_iter().collect()), sources))
}
