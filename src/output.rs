use crate::{Failure, Result, manifest::Declaration, plan::Edit, projects};
use console::{Alignment, colors_enabled_stderr, measure_text_width, pad_str, style};
use core::{fmt, panic::Location, time::Duration};
use error_stack::{Report, ResultExt as _, fmt::ColorMode};
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use std::{
    env,
    path::{Display, Path, PathBuf},
};
pub(super) struct Phase(Option<ProgressBar>);
impl Phase {
    pub fn start(label: &'static str, total: usize, unit: &str) -> Self {
        if total == 0 {
            return Self(None);
        }
        let target = ProgressDrawTarget::stderr_with_hz(12);
        if target.is_hidden() {
            eprintln!("{label:<8} {}", quantity(total, unit));
            return Self(None);
        }
        let bar = ProgressBar::with_draw_target(Some(total.try_into().unwrap()), target);
        let appearance = ProgressStyle::with_template(
            "{prefix:<8.bold} {spinner.cyan} {pos}/{len} {msg}  {bar:12.cyan/blue}  {elapsed}",
        )
        .unwrap()
        .tick_strings(&["◐", "◓", "◑", "◒", " "])
        .progress_chars("━╸─");
        bar.set_style(appearance);
        bar.set_prefix(label);
        bar.set_message(if total == 1 {
            unit.to_owned()
        } else {
            format!("{unit}s")
        });
        bar.enable_steady_tick(Duration::from_millis(100));
        Self(Some(bar))
    }
    pub fn advance(&self) {
        if let Some(bar) = self.0.as_ref() {
            bar.inc(1);
        }
    }
    pub fn completed<T>(&self, value: T) -> T {
        self.advance();
        value
    }
    pub fn suspend<F>(&self, print: F)
    where
        F: FnOnce(),
    {
        if let Some(bar) = self.0.as_ref() {
            bar.suspend(print);
        } else {
            print();
        }
    }
}
impl Drop for Phase {
    fn drop(&mut self) {
        if let Some(bar) = self.0.as_ref() {
            bar.finish_and_clear();
        }
    }
}
pub(super) struct Output {
    base: PathBuf,
    verbose: bool,
}
impl Output {
    pub fn new(verbose: bool) -> Result<Self> {
        let colors = if colors_enabled_stderr() {
            ColorMode::Emphasis
        } else {
            ColorMode::None
        };
        Report::set_color_mode(colors);
        if !verbose {
            Report::install_debug_hook::<Location<'static>>(|_location, _context| {});
        }
        let cwd =
            env::current_dir().change_context(Failure("could not resolve current directory"))?;
        Ok(Self {
            base: projects::canonical(&cwd)?,
            verbose,
        })
    }
    pub const fn verbose(&self) -> bool {
        self.verbose
    }
    pub fn path<'path>(&self, path: &'path Path) -> Display<'path> {
        path.strip_prefix(&self.base).unwrap_or(path).display()
    }
    pub fn details(&self, path: &Path, notes: &[(&Declaration, String)]) {
        if notes.is_empty() {
            return;
        }
        println!("{}", style(self.path(path)).bold());
        for note in notes {
            println!("  {}  ·  {}", note.0, note.1);
        }
        println!();
    }
    pub fn changes(&self, path: &Path, edits: &[Edit<'_>]) {
        let (key_width, from_width, to_width) =
            edits.iter().fold((0, 0, 0), |(key, from, to), edit| {
                (
                    key.max(measure_text_width(&edit.declaration.key)),
                    from.max(measure_text_width(edit.requirement.text.trim())),
                    to.max(measure_text_width(&edit.replacement)),
                )
            });
        println!("{}", style(self.path(path)).bold());
        for edit in edits {
            let declaration = edit.declaration;
            let key = pad_str(&declaration.key, key_width, Alignment::Left, None);
            let from = pad_str(
                edit.requirement.text.trim(),
                from_width,
                Alignment::Right,
                None,
            );
            if declaration.section == "dependencies" {
                println!("  {key}  {from} → {}", style(&edit.replacement).green());
            } else {
                let to = pad_str(&edit.replacement, to_width, Alignment::Left, None);
                println!(
                    "  {key}  {from} → {}  {}",
                    style(to).green(),
                    style(format!("[{}]", declaration.section)).dim()
                );
            }
        }
        println!();
    }
}
#[derive(Default)]
pub(super) struct Summary {
    pub checked: usize,
    pub skipped: usize,
    pub failed: usize,
    pub lookups: usize,
    pub manifests: usize,
    pub changes: usize,
    pub changed_files: usize,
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
        println!(
            "{} · {scope} · {} checked · {}{offline}{failed}",
            style(state).bold(),
            self.checked,
            quantity(self.lookups, "lookup")
        );
    }
}
pub(super) fn warning(message: fmt::Arguments<'_>) {
    eprintln!(
        "{} {message}",
        style("warning:").for_stderr().yellow().bold()
    );
}
pub(super) fn failure(subject: Option<fmt::Arguments<'_>>, error: &Report<Failure>) {
    let label = style("error:").for_stderr().red().bold();
    if let Some(location) = subject {
        eprintln!("{label} {location} · {error:?}");
    } else {
        eprintln!("{label} {error:?}");
    }
}
fn quantity(count: usize, unit: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}
fn count_suffix(count: usize, label: &str) -> String {
    if count == 0 {
        String::new()
    } else {
        format!(" · {count} {label}")
    }
}
