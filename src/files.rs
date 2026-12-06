use crate::{Failure, Result, projects};
use error_stack::Report;
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
pub(super) struct Snapshot {
    pub path: PathBuf,
    pub contents: Option<String>,
}
impl Snapshot {
    pub fn read(path: PathBuf) -> Result<Self> {
        let contents = read(&path)?;
        Ok(Self { path, contents })
    }
    pub fn verify(&self) -> Result<()> {
        verify(&self.path, self.contents.as_deref())
    }
    pub fn destination(&self) -> Result<PathBuf> {
        let mut ancestor = self.path.as_path();
        loop {
            match fs::canonicalize(ancestor) {
                Ok(path) => {
                    let remaining = self.path.strip_prefix(ancestor).map_err(|error| {
                        Report::new(error)
                            .change_context(Failure("could not identify lockfile destination"))
                    })?;
                    return Ok(if remaining.as_os_str().is_empty() {
                        path
                    } else {
                        path.join(remaining)
                    });
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    ancestor = projects::parent(ancestor)?;
                }
                Err(error) => {
                    return Err(Report::new(error)
                        .change_context(Failure("could not identify lockfile destination"))
                        .attach(self.path.display().to_string()));
                }
            }
        }
    }
}
fn read(path: &Path) -> Result<Option<String>> {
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
