use super::Edit;
use crate::{Failure, Result, manifest::Manifest, projects};
use error_stack::{Report, ResultExt as _};
use std::{
    fs,
    io::{ErrorKind, Write as _},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
pub(super) struct FileEdit {
    pub path: PathBuf,
    pub previous: Option<String>,
    pub contents: String,
}
pub(super) fn manifest_edit(manifest: &Manifest<'_>, edits: &[Edit<'_>]) -> Result<FileEdit> {
    let mut contents = manifest.contents.clone();
    let mut reverse_order: Vec<_> = edits.iter().collect();
    reverse_order.sort_unstable_by_key(|edit| core::cmp::Reverse(edit.requirement.span.start));
    for edit in reverse_order {
        let span = &edit.requirement.span;
        let original = manifest.contents.get(span.clone()).ok_or_else(|| {
            Report::new(Failure("invalid TOML value span")).attach(format!(
                "{} {}",
                manifest.path.display(),
                edit.declaration
            ))
        })?;
        let quote = if original.starts_with('\'') {
            '\''
        } else {
            '"'
        };
        contents.replace_range(span.clone(), &format!("{quote}{}{quote}", edit.replacement));
    }
    Ok(FileEdit {
        path: manifest.path.clone(),
        previous: Some(manifest.contents.clone()),
        contents,
    })
}
pub(super) fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Report::new(error)
            .change_context(Failure("could not read project file"))
            .attach(path.display().to_string())),
    }
}
pub(super) fn verify(path: &Path, expected: Option<&str>) -> Result<()> {
    if read(path)?.as_deref() != expected {
        return Err(
            Report::new(Failure("project file changed while planning the upgrade"))
                .attach(path.display().to_string()),
        );
    }
    Ok(())
}
pub(super) fn apply(edits: &[&FileEdit], completed: &impl Fn()) -> Result<()> {
    let prepared = edits
        .iter()
        .map(|&edit| {
            verify(&edit.path, edit.previous.as_deref())?;
            stage(&edit.path, edit.previous.is_some(), &edit.contents)
                .map(|pending| (edit, pending))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut applied = Vec::new();
    for (edit, pending) in prepared {
        let result = (|| {
            verify(&edit.path, edit.previous.as_deref())?;
            persist(pending, &edit.path, edit.previous.is_some())
        })();
        if let Err(error) = result {
            let mut failure = error.expand();
            for previous in applied.into_iter().rev() {
                if let Err(rollback) = restore(previous) {
                    failure
                        .push(rollback.change_context(Failure("could not roll back project file")));
                }
            }
            return Err(failure.change_context(Failure("could not apply upgrade plan")));
        }
        applied.push(edit);
        completed();
    }
    Ok(())
}
fn restore(edit: &FileEdit) -> Result<()> {
    verify(&edit.path, Some(&edit.contents))?;
    if let Some(previous) = edit.previous.as_deref() {
        let pending = stage(&edit.path, true, previous)?;
        verify(&edit.path, Some(&edit.contents))?;
        persist(pending, &edit.path, true)?;
    } else {
        fs::remove_file(&edit.path)
            .change_context(Failure("could not remove newly created project file"))
            .attach_with(|| edit.path.display().to_string())?;
    }
    Ok(())
}
fn stage(path: &Path, exists: bool, contents: &str) -> Result<NamedTempFile> {
    stage_inner(path, exists, contents).attach_with(|| path.display().to_string())
}
fn stage_inner(path: &Path, exists: bool, contents: &str) -> Result<NamedTempFile> {
    let failure = || Failure("could not stage project file");
    let permissions = if exists {
        let original = fs::metadata(path).change_context_lazy(failure)?;
        let original_permissions = original.permissions();
        if original_permissions.readonly() {
            return Err(Report::new(Failure("project file is read-only")));
        }
        Some(original_permissions)
    } else {
        None
    };
    let folder = projects::parent(path)?;
    if !exists {
        fs::create_dir_all(folder).change_context_lazy(failure)?;
    }
    let mut pending = NamedTempFile::new_in(folder).change_context_lazy(failure)?;
    pending
        .write_all(contents.as_bytes())
        .change_context_lazy(failure)?;
    if let Some(mode) = permissions {
        pending
            .as_file()
            .set_permissions(mode)
            .change_context_lazy(failure)?;
    }
    pending.as_file().sync_all().change_context_lazy(failure)?;
    Ok(pending)
}
fn persist(pending: NamedTempFile, path: &Path, exists: bool) -> Result<()> {
    let persisted = if exists {
        pending.persist(path)
    } else {
        pending.persist_noclobber(path)
    };
    persisted
        .change_context(Failure("could not replace project file"))
        .attach_with(|| path.display().to_string())?;
    Ok(())
}
