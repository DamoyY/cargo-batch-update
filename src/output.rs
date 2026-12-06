use crate::{Failure, Result, manifest::Declaration, plan::Edit, projects};
use console::{Alignment, colors_enabled_stderr, measure_text_width, pad_str, style};
use core::{fmt, panic::Location};
use error_stack::{Report, ResultExt as _, fmt::ColorMode};
use std::{
    env,
    path::{Display, Path, PathBuf},
};
mod phase;
mod summary;
pub(super) use phase::Phase;
pub(super) use summary::Summary;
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
            if declaration.section.normal() {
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
