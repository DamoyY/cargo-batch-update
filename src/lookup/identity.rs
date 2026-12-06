use crate::{Result, engine, projects};
use cargo::{
    GlobalContext,
    util::IntoUrl as _,
    workspace::{GitReference, SourceId},
};
use core::hash::{Hash, Hasher};
use std::path::Path;
use toml_edit::Item;
#[derive(Clone, Copy, Eq)]
pub(super) struct FullSource(pub SourceId);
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
#[derive(Eq, Hash, PartialEq)]
pub(super) struct PackageKey<'package> {
    source: FullSource,
    name: &'package str,
}
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Package {
    pub name: String,
    pub source: SourceId,
}
impl Package {
    pub(super) const fn key(&self) -> PackageKey<'_> {
        PackageKey {
            source: FullSource(self.source),
            name: self.name.as_str(),
        }
    }
    pub fn new(
        key: &str,
        item: &Item,
        folder: &Path,
        resolved_path: Option<&Path>,
        context: &GlobalContext,
    ) -> Result<Self> {
        let name = field(item, "package").unwrap_or(key).to_owned();
        let source = if let Some(address) = field(item, "git") {
            let url = engine::result(address.into_url(), "invalid Git dependency URL")?;
            let reference = [
                field(item, "branch").map(|value| GitReference::Branch(value.to_owned())),
                field(item, "tag").map(|value| GitReference::Tag(value.to_owned())),
                field(item, "rev").map(|value| GitReference::Rev(value.to_owned())),
            ]
            .into_iter()
            .flatten()
            .next()
            .unwrap_or(GitReference::DefaultBranch);
            engine::result(
                SourceId::for_git(&url, reference),
                "invalid Git dependency source",
            )?
        } else if let Some(path) = field(item, "path") {
            let absolute = resolved_path.map_or_else(|| folder.join(path), Path::to_path_buf);
            let canonical = projects::canonical(&absolute)?;
            engine::result(
                SourceId::for_path(&canonical),
                "invalid path dependency source",
            )?
        } else if let Some(registry) = field(item, "registry") {
            engine::result(
                SourceId::alt_registry(context, registry),
                "could not identify Cargo registry",
            )?
        } else {
            engine::result(SourceId::crates_io(context), "could not identify crates.io")?
        };
        Ok(Self { name, source })
    }
}
fn field<'item>(item: &'item Item, name: &str) -> Option<&'item str> {
    item.get(name)?.as_str()
}
