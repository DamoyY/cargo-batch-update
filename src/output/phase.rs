use super::quantity;
use core::time::Duration;
use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
pub(crate) struct Phase(Option<ProgressBar>);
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
