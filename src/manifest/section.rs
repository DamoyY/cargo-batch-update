use cargo::workspace::Dependency;
use cargo_platform::Platform;
use core::fmt;
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Section {
    Package {
        table: &'static str,
        target: Option<Platform>,
    },
    Workspace,
    Patch(String),
}
impl Section {
    pub fn matches(&self, dependency: &Dependency) -> bool {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "The target is borrowed for comparison"
        )]
        match self {
            Self::Package { table, target } => {
                *table == dependency.kind().kind_table() && target.as_ref() == dependency.platform()
            }
            Self::Workspace | Self::Patch(_) => false,
        }
    }
    pub fn normal(&self) -> bool {
        matches!(
            *self,
            Self::Package {
                table: "dependencies",
                target: None
            }
        )
    }
    pub const fn patch_name(&self) -> Option<&str> {
        #[expect(clippy::pattern_type_mismatch, reason = "The patch name is borrowed")]
        match self {
            Self::Patch(name) => Some(name.as_str()),
            Self::Package {
                table: _,
                target: _,
            }
            | Self::Workspace => None,
        }
    }
}
impl fmt::Display for Section {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "Target and patch names are borrowed"
        )]
        match self {
            Self::Package {
                table,
                target: Some(target),
            } => {
                write!(f, "target.{:?}.{table}", target.to_string())
            }
            Self::Package {
                table,
                target: None,
            } => f.write_str(table),
            Self::Workspace => f.write_str("workspace.dependencies"),
            Self::Patch(source) => write!(f, "patch.{source}"),
        }
    }
}
