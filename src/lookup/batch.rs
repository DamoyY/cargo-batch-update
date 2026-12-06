use super::{
    Check, Package, Sources,
    identity::PackageKey,
    query::{self, Pass},
    registry::Queries,
};
use crate::{Result, engine::Engine};
use alloc::rc::Rc;
use cargo::GlobalContext;
use std::collections::{HashMap, HashSet};
pub(crate) struct Batch<'plan, 'context> {
    owner: &'context GlobalContext,
    pub(super) observations: HashMap<PackageKey<'plan>, Check>,
    pub(super) queries: Rc<Queries>,
    sources: Sources<'context>,
}
impl<'plan, 'context> Batch<'plan, 'context> {
    pub fn prepare<I>(engine: &'context Engine, packages: I) -> Result<Self>
    where
        I: Iterator<Item = &'plan Package>,
    {
        let owner = engine.context();
        let mut visited = HashSet::new();
        let targets = packages
            .filter(|package| package.source.is_remote_registry())
            .filter(|package| visited.insert(package.key()))
            .collect::<Vec<_>>();
        let queries = Rc::new(Queries::default());
        let (observed, sources) = if targets.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            engine.diagnose(query::collect(owner, targets, Pass::Warm(&queries)))?
        };
        Ok(Self {
            owner,
            observations: observed
                .into_iter()
                .map(|(package, check)| (package.key(), check))
                .collect(),
            queries,
            sources,
        })
    }
    pub(super) fn take_sources(&mut self, context: &GlobalContext) -> Sources<'context> {
        if core::ptr::eq(self.owner, context) {
            return core::mem::take(&mut self.sources);
        }
        Vec::new()
    }
}
