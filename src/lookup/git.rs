use crate::{Failure, Result};
use alloc::collections::BTreeMap;
use cargo_lock::{SourceId, package::GitReference};
use error_stack::{Report, ResultExt as _};
use git2::{
    AutotagOption, Cred, CredentialType, Direction, FetchOptions, Odb, Oid, ProxyOptions,
    RemoteCallbacks, Repository, build::RepoBuilder, opts,
};
use reqwest::Url;
use tempfile::TempDir;
pub(super) type Heads = BTreeMap<String, Oid>;
pub(super) fn set_timeouts() -> Result<()> {
    let failure = || Failure("could not set Git network timeouts");
    unsafe { opts::set_server_connect_timeout_in_milliseconds(10_000) }
        .change_context_lazy(failure)?;
    unsafe { opts::set_server_timeout_in_milliseconds(15_000) }.change_context_lazy(failure)
}
pub(super) fn heads(url: &Url) -> Result<Heads> {
    let failure = || Failure("could not query Git references");
    let odb = Odb::new().change_context_lazy(failure)?;
    let repo = Repository::from_odb(odb).change_context_lazy(failure)?;
    repo.set_config(&git2::Config::new().change_context_lazy(failure)?)
        .change_context_lazy(failure)?;
    let mut remote = repo
        .remote_anonymous(url.as_str())
        .change_context_lazy(failure)?;
    let connection = remote
        .connect_auth(Direction::Fetch, Some(callbacks()), Some(proxy()))
        .change_context_lazy(failure)?;
    let heads = connection.list().change_context_lazy(failure)?;
    Ok(heads
        .iter()
        .map(|head| (head.name().to_owned(), head.oid()))
        .collect())
}
pub(in crate::lookup) fn open_index(url: &Url) -> Result<Checkout> {
    let failure = || Failure("could not open Git registry index");
    if url.scheme() == "file" {
        let path = url
            .to_file_path()
            .map_err(|()| Report::new(failure()).attach(url.to_string()))?;
        let repo = Repository::open(path).change_context_lazy(failure)?;
        return Ok(Checkout { repo, _temp: None });
    }
    let temp = tempfile::tempdir().change_context_lazy(failure)?;
    let mut options = FetchOptions::new();
    options
        .depth(1)
        .download_tags(AutotagOption::None)
        .remote_callbacks(callbacks())
        .proxy_options(proxy());
    let repo = RepoBuilder::new()
        .bare(true)
        .fetch_options(options)
        .clone(url.as_str(), temp.path())
        .change_context_lazy(failure)?;
    Ok(Checkout {
        repo,
        _temp: Some(temp),
    })
}
pub(super) struct Checkout {
    repo: Repository,
    _temp: Option<TempDir>,
}
impl Checkout {
    pub const fn repository(&self) -> &Repository {
        &self.repo
    }
}
fn proxy() -> ProxyOptions<'static> {
    let mut options = ProxyOptions::new();
    options.auto();
    options
}
fn callbacks() -> RemoteCallbacks<'static> {
    let mut callbacks = RemoteCallbacks::new();
    callbacks.credentials(|url, user, supported| {
        if supported.contains(CredentialType::USER_PASS_PLAINTEXT) {
            let config = git2::Config::open_default()?;
            return Cred::credential_helper(&config, url, user);
        }
        if supported.contains(CredentialType::SSH_KEY)
            && let Some(username) = user
        {
            return Cred::ssh_key_from_agent(username);
        }
        if supported.contains(CredentialType::USERNAME)
            && let Some(username) = user
        {
            return Cred::username(username);
        }
        Cred::default()
    });
    callbacks
}
pub(crate) fn revision(id: &SourceId, heads: &Heads) -> Result<String> {
    let reference = id
        .git_reference()
        .ok_or_else(|| Report::new(Failure("dependency has no Git reference")))?;
    #[expect(
        clippy::pattern_type_mismatch,
        reason = "The configured reference is borrowed from Cargo's source ID"
    )]
    let name = match reference {
        GitReference::DefaultBranch => "HEAD".to_owned(),
        GitReference::Branch(branch) => format!("refs/heads/{branch}"),
        GitReference::Tag(tag) => format!("refs/tags/{tag}"),
        GitReference::Rev(rev) => {
            if (4..=40).contains(&rev.len()) && rev.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Ok(rev.to_ascii_lowercase());
            }
            rev.to_owned()
        }
    };
    let oid = heads
        .get(&format!("{name}^{{}}"))
        .or_else(|| heads.get(&name))
        .ok_or_else(|| Report::new(Failure("Git reference was not advertised")).attach(name))?;
    Ok(oid.to_string())
}
