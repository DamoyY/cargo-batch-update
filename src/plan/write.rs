use super::Edit;
use crate::{Failure, Result, files::verify, manifest::Manifest, projects};
use error_stack::{Report, ResultExt as _};
use rayon::prelude::*;
use std::{fs, io::Write as _, path::Path};
use tempfile::NamedTempFile;
pub(super) struct FileEdit<'data> {
    pub path: &'data Path,
    pub previous: Option<&'data str>,
    pub contents: &'data str,
}
pub(super) fn manifest_edit(manifest: &Manifest<'_>, edits: &[Edit<'_>]) -> Result<String> {
    let mut contents = String::with_capacity(manifest.contents.len());
    let mut ordered: Vec<_> = edits.iter().collect();
    ordered.sort_unstable_by_key(|edit| edit.requirement.span.start);
    let mut cursor = 0;
    for edit in ordered {
        let span = &edit.requirement.span;
        let invalid = || {
            Report::new(Failure("invalid TOML value span")).attach(format!(
                "{} {}",
                manifest.path.display(),
                edit.declaration
            ))
        };
        let prefix = manifest
            .contents
            .get(cursor..span.start)
            .ok_or_else(invalid)?;
        let original = manifest.contents.get(span.clone()).ok_or_else(invalid)?;
        let quote = if original.starts_with('\'') {
            '\''
        } else {
            '"'
        };
        contents.push_str(prefix);
        contents.push(quote);
        contents.push_str(&edit.replacement);
        contents.push(quote);
        cursor = span.end;
    }
    let remaining = manifest.contents.get(cursor..).ok_or_else(|| {
        Report::new(Failure("invalid TOML value span")).attach(manifest.path.display().to_string())
    })?;
    contents.push_str(remaining);
    Ok(contents)
}
pub(super) fn apply(edits: &[FileEdit<'_>]) -> Result<()> {
    let prepared = edits
        .par_iter()
        .map(|edit| {
            verify(edit.path, edit.previous)?;
            stage(edit.path, edit.previous.is_some(), edit.contents).map(|pending| (edit, pending))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut applied = Vec::new();
    for (edit, pending) in prepared {
        let result = (|| {
            verify(edit.path, edit.previous)?;
            persist(pending, edit.path, edit.previous.is_some())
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
    }
    Ok(())
}
fn restore(edit: &FileEdit<'_>) -> Result<()> {
    verify(edit.path, Some(edit.contents))?;
    if let Some(previous) = edit.previous {
        let pending = stage(edit.path, true, previous)?;
        verify(edit.path, Some(edit.contents))?;
        persist(pending, edit.path, true)?;
    } else {
        fs::remove_file(edit.path)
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
