use super::quantity;
use console::style;
#[derive(Default)]
pub(crate) struct Summary {
    pub checked: usize,
    pub skipped: usize,
    pub failed: usize,
    pub lookups: usize,
    pub manifests: usize,
    pub changes: usize,
    pub changed_files: usize,
    pub changed_lockfiles: usize,
}
impl Summary {
    pub fn print(&self, state: &str) {
        let manifests = quantity(self.manifests, "manifest");
        let scope = if self.changed_files == 0 {
            manifests
        } else if self.changed_files == self.manifests {
            format!("{} in {manifests}", quantity(self.changes, "change"))
        } else {
            format!(
                "{} in {}/{} manifests",
                quantity(self.changes, "change"),
                self.changed_files,
                self.manifests
            )
        };
        let offline = count_suffix(self.skipped, "offline");
        let failed = count_suffix(self.failed, "failed");
        let locks = if self.changed_lockfiles == 0 {
            String::new()
        } else {
            format!(" · {}", quantity(self.changed_lockfiles, "lockfile"))
        };
        println!(
            "{} · {scope} · {} checked · {}{locks}{offline}{failed}",
            style(state).bold(),
            self.checked,
            quantity(self.lookups, "lookup")
        );
    }
}
fn count_suffix(count: usize, label: &str) -> String {
    if count == 0 {
        String::new()
    } else {
        format!(" · {count} {label}")
    }
}
