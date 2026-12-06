use alloc::{rc::Rc, vec::Vec};
use cargo::{
    CargoResult,
    sources::{
        IndexSummary,
        source::{MaybePackage, QueryKind, Source},
    },
    workspace::{Dependency, Package, PackageId, SourceId},
};
use core::{
    cell::RefCell,
    hash::{Hash, Hasher},
};
use futures::future::LocalBoxFuture;
use std::collections::HashMap;
#[derive(Default)]
pub(super) struct Queries(RefCell<HashMap<Query, Rc<[IndexSummary]>>>);
#[derive(Eq, Hash, PartialEq)]
struct Query {
    source: FullSource,
    replacement: FullSource,
    dependency: Dependency,
}
#[derive(Eq)]
struct FullSource(SourceId);
impl PartialEq for FullSource {
    fn eq(&self, other: &Self) -> bool {
        self.0.full_eq(other.0)
    }
}
impl Hash for FullSource {
    fn hash<H>(&self, state: &mut H)
    where
        H: Hasher,
    {
        self.0.full_hash(state);
    }
}
pub(super) struct Sparse<'context> {
    source: Box<dyn Source + 'context>,
    queries: Rc<Queries>,
}
impl<'context> Sparse<'context> {
    pub const fn new(source: Box<dyn Source + 'context>, queries: Rc<Queries>) -> Self {
        Self { source, queries }
    }
    #[expect(
        clippy::future_not_send,
        reason = "The index cache is shared by Cargo sources on the calling thread"
    )]
    async fn exact(&self, dependency: &Dependency) -> CargoResult<Rc<[IndexSummary]>> {
        let key = Query {
            source: FullSource(self.source_id()),
            replacement: FullSource(self.replaced_source_id()),
            dependency: dependency.clone(),
        };
        let existing = self.queries.0.borrow().get(&key).cloned();
        if let Some(entries) = existing {
            return Ok(entries);
        }
        let entries = Rc::from(self.source.query_vec(dependency, QueryKind::Exact).await?);
        self.queries.0.borrow_mut().insert(key, Rc::clone(&entries));
        Ok(entries)
    }
}
impl Source for Sparse<'_> {
    fn source_id(&self) -> SourceId {
        self.source.source_id()
    }
    fn replaced_source_id(&self) -> SourceId {
        self.source.replaced_source_id()
    }
    fn supports_checksums(&self) -> bool {
        self.source.supports_checksums()
    }
    fn requires_precise(&self) -> bool {
        self.source.requires_precise()
    }
    fn query<'source, 'dep, 'callback, 'query>(
        &'source self,
        dep: &'dep Dependency,
        kind: QueryKind,
        f: &'callback mut dyn FnMut(IndexSummary),
    ) -> LocalBoxFuture<'query, CargoResult<()>>
    where
        'source: 'query,
        'dep: 'query,
        'callback: 'query,
        Self: 'query,
    {
        Box::pin(async move {
            if kind != QueryKind::Exact
                || dep.source_id().has_precise()
                || dep.version_req().is_locked()
            {
                return self.source.query(dep, kind, f).await;
            }
            self.exact(dep).await?.iter().cloned().for_each(f);
            Ok(())
        })
    }
    fn invalidate_cache(&self) {
        self.source.invalidate_cache();
        let source = self.source_id();
        let replacement = self.replaced_source_id();
        self.queries.0.borrow_mut().retain(|query, _| {
            !(query.source.0.full_eq(source) && query.replacement.0.full_eq(replacement))
        });
    }
    fn set_quiet(&mut self, quiet: bool) {
        self.source.set_quiet(quiet);
    }
    fn download<'source, 'query>(
        &'source self,
        package: PackageId,
    ) -> LocalBoxFuture<'query, CargoResult<MaybePackage>>
    where
        'source: 'query,
        Self: 'query,
    {
        self.source.download(package)
    }
    fn finish_download<'source, 'query>(
        &'source self,
        pkg_id: PackageId,
        contents: Vec<u8>,
    ) -> LocalBoxFuture<'query, CargoResult<Package>>
    where
        'source: 'query,
        Self: 'query,
    {
        self.source.finish_download(pkg_id, contents)
    }
    fn fingerprint(&self, pkg: &Package) -> CargoResult<String> {
        self.source.fingerprint(pkg)
    }
    fn verify(&self, package: PackageId) -> CargoResult<()> {
        self.source.verify(package)
    }
    fn describe(&self) -> String {
        self.source.describe()
    }
    fn is_replaced(&self) -> bool {
        self.source.is_replaced()
    }
}
