use crate::{Failure, Result, projects};
use alloc::collections::BTreeSet;
use cargo_config2::Config;
use cargo_lock::{SourceId, package::GitReference};
use core::fmt;
use error_stack::{Report, ResultExt as _};
use reqwest::Url;
use std::path::{Path, PathBuf};
use toml_edit::Item;
const CRATES_IO: &str = "crates-io";
const CRATES_IO_SPARSE: &str = "sparse+https://index.crates.io/";
const CRATES_IO_GIT: &str = "https://github.com/rust-lang/crates.io-index";
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Package {
    pub name: String,
    pub source: Source,
}
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Source {
    Registry { id: SourceId, index: Index },
    Git(SourceId),
    Path(PathBuf),
}
#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Index {
    Sparse(Url),
    Git(Url),
    Local(PathBuf),
    Directory(PathBuf),
}
impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "Match ergonomics borrow the non-Copy source values"
        )]
        match self {
            Self::Registry { id: _, index } => index.fmt(f),
            Self::Git(id) => id.fmt(f),
            Self::Path(path) => path.display().fmt(f),
        }
    }
}
impl fmt::Display for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "Match ergonomics borrow the non-Copy index values"
        )]
        match self {
            Self::Sparse(url) | Self::Git(url) => url.fmt(f),
            Self::Local(path) | Self::Directory(path) => path.display().fmt(f),
        }
    }
}
impl Package {
    pub fn new(
        key: &str,
        item: &Item,
        folder: &Path,
        resolved_path: Option<&Path>,
        config: &Config,
    ) -> Result<Self> {
        let name = field(item, "package").unwrap_or(key);
        let source = if let Some(url) = field(item, "git") {
            Source::Git(git_id(item, url)?)
        } else if let Some(path) = field(item, "path") {
            let absolute = resolved_path.map_or_else(|| folder.join(path), Path::to_path_buf);
            Source::Path(projects::canonical(&absolute)?)
        } else {
            let registry_name = field(item, "registry").unwrap_or(CRATES_IO);
            Source::Registry {
                id: registry_id(registry_name, configured_index(config, registry_name))?,
                index: registry(config, registry_name)?,
            }
        };
        Ok(Self {
            name: name.to_owned(),
            source,
        })
    }
}
impl Source {
    pub fn matches_lock(&self, locked: &SourceId) -> bool {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "Lock matching only borrows package sources"
        )]
        match self {
            Self::Registry { id, index: _ } => {
                locked.is_registry()
                    && ((id.is_default_registry() && locked.is_default_registry())
                        || normalize_url(id.url()) == normalize_url(locked.url()))
            }
            Self::Git(id) => {
                locked.git_reference() == id.git_reference()
                    && normalize_url(id.url()) == normalize_url(locked.url())
            }
            Self::Path(_) => false,
        }
    }
}
fn normalize_url(url: &Url) -> &str {
    url.as_str().trim_end_matches('/').trim_end_matches(".git")
}
fn git_id(item: &Item, address: &str) -> Result<SourceId> {
    let url = Url::parse(address)
        .change_context(Failure("invalid Git dependency URL"))
        .attach_with(|| address.to_owned())?;
    let reference = [
        field(item, "branch").map(|value| GitReference::Branch(value.to_owned())),
        field(item, "tag").map(|value| GitReference::Tag(value.to_owned())),
        field(item, "rev").map(|value| GitReference::Rev(value.to_owned())),
    ]
    .into_iter()
    .flatten()
    .next()
    .unwrap_or(GitReference::DefaultBranch);
    SourceId::for_git(&url, reference).change_context(Failure("invalid Git dependency source"))
}
fn field<'item>(item: &'item Item, name: &str) -> Option<&'item str> {
    item.get(name)?.as_str()
}
fn configured_index<'config>(config: &'config Config, name: &str) -> Option<&'config str> {
    config.registries.get(name)?.index.as_deref()
}
fn registry_id(name: &str, index: Option<&str>) -> Result<SourceId> {
    let address = index
        .or_else(|| (name == CRATES_IO).then_some(CRATES_IO_SPARSE))
        .ok_or_else(|| {
            Report::new(Failure("Cargo registry has no index URL")).attach(name.to_owned())
        })?;
    let raw = if address.starts_with("sparse+") {
        address.to_owned()
    } else {
        format!("registry+{address}")
    };
    SourceId::from_url(&raw)
        .change_context(Failure("invalid Cargo registry source"))
        .attach(raw)
}
fn registry(config: &Config, initial: &str) -> Result<Index> {
    let mut visited = BTreeSet::new();
    let mut name = initial;
    loop {
        if !visited.insert(name) {
            return Err(Report::new(Failure("cyclic Cargo source replacement"))
                .attach(format!("registry {initial:?}, repeated source {name:?}")));
        }
        let source = config.source.get(name);
        if let Some(replacement) = source.and_then(|entry| entry.replace_with.as_deref()) {
            name = replacement;
            continue;
        }
        if let Some(local) = source.and_then(|entry| entry.local_registry.as_ref()) {
            return Ok(Index::Local(projects::canonical(local)?));
        }
        if let Some(directory) = source.and_then(|entry| entry.directory.as_ref()) {
            return Ok(Index::Directory(projects::canonical(directory)?));
        }
        let url = source
            .and_then(|entry| entry.registry.as_deref())
            .or_else(|| configured_index(config, name));
        return match url {
            Some(index) => index_source(index),
            None if name == CRATES_IO => index_source(CRATES_IO_SPARSE),
            None => {
                Err(Report::new(Failure("Cargo registry has no index URL")).attach(name.to_owned()))
            }
        };
    }
}
fn index_source(index: &str) -> Result<Index> {
    let address = match index.trim_end_matches('/').trim_end_matches(".git") {
        CRATES_IO_GIT => CRATES_IO_SPARSE,
        _ => index,
    };
    let sparse = address.strip_prefix("sparse+");
    let mut url = Url::parse(sparse.unwrap_or(address))
        .change_context(Failure("invalid registry index URL"))
        .attach_with(|| address.to_owned())?;
    if sparse.is_none() {
        return Ok(Index::Git(url));
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(Index::Sparse(url))
}
