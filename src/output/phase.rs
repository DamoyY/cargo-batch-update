use super::quantity;
use core::time::Duration;
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
pub(crate) struct Phase(Option<ProgressBar>);
impl Phase {
    pub fn start(label: &'static str, total: usize, unit: &str) -> Self {
        Self::draw(None, label, total, unit)
    }
    pub fn concurrent(bars: &MultiProgress, label: &'static str, total: usize, unit: &str) -> Self {
        Self::draw(Some(bars), label, total, unit)
    }
    fn draw(bars: Option<&MultiProgress>, label: &'static str, total: usize, unit: &str) -> Self {
        if total == 0 {
            return Self(None);
        }
        let target = ProgressDrawTarget::stderr_with_hz(12);
        if target.is_hidden() {
            eprintln!("{label:<8} {}", quantity(total, unit));
            return Self(None);
        }
        let bar = ProgressBar::with_draw_target(Some(total.try_into().unwrap()), target);
        let attached = if let Some(group) = bars {
            group.add(bar)
        } else {
            bar
        };
        let appearance = ProgressStyle::with_template(
            "{prefix:<8.bold} {spinner.cyan} {pos}/{len} {msg}  {bar:12.cyan/blue}  {elapsed}",
        )
        .unwrap()
        .tick_strings(&["◐", "◓", "◑", "◒", " "])
        .progress_chars("━╸─");
        attached.set_style(appearance);
        attached.set_prefix(label);
        attached.set_message(if total == 1 {
            unit.to_owned()
        } else {
            format!("{unit}s")
        });
        attached.enable_steady_tick(Duration::from_millis(100));
        Self(Some(attached))
    }
    pub fn advance(&self) {
        self.advance_by(1);
    }
    pub fn advance_by(&self, count: usize) {
        if let Some(bar) = self.0.as_ref() {
            bar.inc(count.try_into().unwrap());
        }
    }
    pub fn completed<T>(&self, value: T) -> T {
        self.advance();
        value
    }
}
impl Drop for Phase {
    fn drop(&mut self) {
        if let Some(bar) = self.0.as_ref() {
            bar.finish_and_clear();
        }
    }
}
