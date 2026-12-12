//! The numbers this spike exists to collect: rates, frame ages, CPU share, and the two lines they
//! are printed as (one per second, and the final bench summary).
//!
//! Everything here is arithmetic on counters, so it is tested without a core, a window or a webview.

use std::time::Duration;

/// Linux `USER_HZ`: the unit of the `utime`/`stime` fields of `/proc/self/stat`.
pub const CLOCK_TICKS_PER_SEC: f64 = 100.0;

/// Events per second over `elapsed`; zero when nothing has been measured yet.
#[must_use]
pub fn rate(count: u64, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 || !secs.is_finite() {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let count = count as f64;
    count / secs
}

/// CPU time consumed over a span, as a percentage of one core.
#[must_use]
pub fn cpu_percent(ticks: u64, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 || !secs.is_finite() {
        return 0.0;
    }
    #[allow(clippy::cast_precision_loss)]
    let ticks = ticks as f64;
    ticks / CLOCK_TICKS_PER_SEC / secs * 100.0
}

/// What the page reports back every half second, cumulative since it started.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Report {
    pub elapsed_ms: f64,
    /// `requestAnimationFrame` callbacks (the webview's refresh rate).
    pub raf: u64,
    /// Frames that arrived from the backend.
    pub received: u64,
    /// Frames actually drawn.
    pub drawn: u64,
    /// Frames that arrived before the previous one was drawn.
    pub dropped: u64,
    /// Sum of the frame ages, for the mean.
    pub age_sum_ms: f64,
    pub age_max_ms: f64,
    /// `gl.getParameter(gl.RENDERER)` and friends.
    pub renderer: String,
    pub vendor: String,
    pub gl_version: String,
    /// What the room panel shows (`players=… online=… rows=… errors=…`), so a bench proves the
    /// page renders the backend's messages without capturing the screen.
    #[serde(default)]
    pub panel: String,
}

impl Report {
    /// The mean frame age, zero without frames.
    #[must_use]
    pub fn age_avg_ms(&self) -> f64 {
        if self.drawn == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let drawn = self.drawn as f64;
        self.age_sum_ms / drawn
    }

    /// How long the page has been measuring.
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        Duration::from_secs_f64((self.elapsed_ms / 1000.0).max(0.0))
    }
}

/// The final line of a `--bench` run: one per transport, printed to stdout.
#[derive(Debug, Clone, Default)]
pub struct BenchLine {
    pub transport: String,
    pub seconds: f64,
    /// Frames the backend ran the core for, per second of wall clock.
    pub emu_fps: f64,
    /// Frames the page received per second.
    pub received_fps: f64,
    /// Frames the page drew per second.
    pub drawn_fps: f64,
    pub age_avg_ms: f64,
    pub age_max_ms: f64,
    /// Frames the backend replaced before a transport took them.
    pub dropped: u64,
    pub cpu_pct: f64,
    pub audio_underruns: u64,
    /// Milliseconds of silence the audio thread had to insert (the audible part of an underrun).
    pub audio_silent_ms: f64,
    pub audio_dropped: u64,
    pub renderer: String,
    pub panel: String,
}

impl BenchLine {
    /// One `key=value` line, stable enough to diff between runs.
    #[must_use]
    pub fn format(&self) -> String {
        format!(
            "BENCH transport={} seconds={:.1} emu_fps={:.1} received_fps={:.1} drawn_fps={:.1} \
age_avg_ms={:.1} age_max_ms={:.1} dropped={} cpu_pct={:.1} audio_underruns={} audio_silent_ms={:.1} \
audio_dropped={} gl_renderer=\"{}\" panel=\"{}\"",
            self.transport,
            self.seconds,
            self.emu_fps,
            self.received_fps,
            self.drawn_fps,
            self.age_avg_ms,
            self.age_max_ms,
            self.dropped,
            self.cpu_pct,
            self.audio_underruns,
            self.audio_silent_ms,
            self.audio_dropped,
            self.renderer,
            self.panel,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_is_events_over_seconds() {
        assert_eq!(rate(120, Duration::from_secs(2)), 60.0);
        assert_eq!(rate(59, Duration::from_millis(1000)), 59.0);
        assert_eq!(rate(5, Duration::ZERO), 0.0, "no span, no rate");
        assert_eq!(rate(70, Duration::from_millis(500)), 140.0);
    }

    #[test]
    fn cpu_percent_is_ticks_over_span_over_one_core() {
        assert_eq!(cpu_percent(50, Duration::from_secs(1)), 50.0);
        assert_eq!(cpu_percent(200, Duration::from_secs(2)), 100.0);
        assert_eq!(cpu_percent(7, Duration::ZERO), 0.0);
    }

    #[test]
    fn the_mean_age_ignores_a_report_with_no_frames() {
        let report = Report {
            drawn: 0,
            age_sum_ms: 0.0,
            age_max_ms: 41.0,
            ..Report::default()
        };
        assert_eq!(report.age_avg_ms(), 0.0);
    }

    #[test]
    fn report_means_come_from_the_drawn_frames() {
        let report = Report {
            elapsed_ms: 2000.0,
            raf: 120,
            received: 119,
            drawn: 118,
            dropped: 1,
            age_sum_ms: 1180.0,
            age_max_ms: 31.0,
            ..Report::default()
        };
        assert_eq!(report.age_avg_ms(), 10.0);
        assert_eq!(report.elapsed(), Duration::from_secs(2));
        assert_eq!(Report::default().age_avg_ms(), 0.0);
    }

    #[test]
    fn bench_line_is_one_stable_key_value_line() {
        let line = BenchLine {
            transport: "ipc".into(),
            seconds: 20.0,
            emu_fps: 59.8,
            received_fps: 59.7,
            drawn_fps: 59.6,
            age_avg_ms: 8.2,
            age_max_ms: 24.9,
            dropped: 0,
            cpu_pct: 35.2,
            audio_underruns: 0,
            audio_silent_ms: 0.0,
            audio_dropped: 0,
            renderer: "WebKit WebGL".into(),
            panel: "players=2 online=1 rows=3 errors=0".into(),
        };
        assert_eq!(
            line.format(),
            "BENCH transport=ipc seconds=20.0 emu_fps=59.8 received_fps=59.7 drawn_fps=59.6 \
age_avg_ms=8.2 age_max_ms=24.9 dropped=0 cpu_pct=35.2 audio_underruns=0 audio_silent_ms=0.0 \
audio_dropped=0 gl_renderer=\"WebKit WebGL\" panel=\"players=2 online=1 rows=3 errors=0\""
        );
    }
}
