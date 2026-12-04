use std::io::Write;
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Default)]
pub struct Stats {
    pub cpu: f32,
    pub cpu_avg: f32,
    pub cpu_peak: f32,
    pub memory: u64,
    pub memory_peak: u64,
    pub virtual_memory: u64,
    pub threads: Option<usize>,
    pub fds: Option<usize>,
    pub read_per_sec: f64,
    pub write_per_sec: f64,
    pub uptime: u64,
}

pub struct ConsumptionMonitor {
    sys: System,
    pid: Pid,
    last_refresh: Instant,
    interval: Duration,
    nb_cores: f32,
    samples: u32,
    pub stats: Stats,
}

fn refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing().with_cpu().with_memory().with_disk_usage()
}

impl ConsumptionMonitor {
    pub fn new(interval: Duration) -> Self {
        let pid = sysinfo::get_current_pid().expect("PID introuvable");
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, refresh_kind());
        let nb_cores = std::thread::available_parallelism()
            .map(|n| n.get() as f32)
            .unwrap_or(1.0);
        Self {
            sys, pid, interval, nb_cores,
            last_refresh: Instant::now(),
            samples: 0,
            stats: Stats::default(),
        }
    }

    pub fn update(&mut self) -> bool {
        let elapsed = self.last_refresh.elapsed();
        if elapsed < self.interval {
            return false;
        }
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]), true, refresh_kind(),
        );
        let Some(p) = self.sys.process(self.pid) else { return false };

        let s = &mut self.stats;
        s.cpu = p.cpu_usage() / self.nb_cores;
        self.samples += 1;
        s.cpu_avg += (s.cpu - s.cpu_avg) / self.samples as f32;
        s.cpu_peak = s.cpu_peak.max(s.cpu);

        s.memory = p.memory();
        s.memory_peak = s.memory_peak.max(s.memory);
        s.virtual_memory = p.virtual_memory();

        let du = p.disk_usage();
        let secs = elapsed.as_secs_f64();
        s.read_per_sec = du.read_bytes as f64 / secs;
        s.write_per_sec = du.written_bytes as f64 / secs;

        s.uptime = p.run_time();
        s.threads = count_threads();
        s.fds = count_fds();

        self.last_refresh = Instant::now();
        true
    }
}

#[cfg(target_os = "linux")]
fn count_threads() -> Option<usize> {
    std::fs::read_dir("/proc/self/task").ok().map(|d| d.count())
}

#[cfg(target_os = "linux")]
fn count_fds() -> Option<usize> {
    std::fs::read_dir("/proc/self/fd").ok().map(|d| d.count().saturating_sub(1))
}

#[cfg(not(target_os = "linux"))]
fn count_threads() -> Option<usize> { None }
#[cfg(not(target_os = "linux"))]
fn count_fds() -> Option<usize> { None }

const LABEL_W: usize = 16;
const VALUE_W: usize = 32;
const BAR_W: usize = 20;

const RESET: &str = "\x1b[0m";
const DIM: &str = "\x1b[2m";
const BOLD: &str = "\x1b[1m";

fn fmt_bytes(b: f64) -> String {
    const UNITS: [&str; 5] = ["o", "Ko", "Mo", "Go", "To"];
    let (mut v, mut i) = (b, 0);
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{:.2} {}", v, UNITS[i])
}

fn fmt_duration(s: u64) -> String {
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

fn fmt_opt(v: Option<usize>) -> String {
    v.map(|n| n.to_string()).unwrap_or_else(|| "n/a".into())
}

fn level_color(pct: f32) -> &'static str {
    if pct < 50.0 { "\x1b[32m" }
    else if pct < 80.0 { "\x1b[33m" }
    else { "\x1b[31m" }
}

fn bar(pct: f32) -> String {
    let filled = ((pct / 100.0) * BAR_W as f32).round().clamp(0.0, BAR_W as f32) as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(BAR_W - filled))
}

fn row(label: &str, value: &str) -> String {
    format!("│ {:<LABEL_W$} │ {:<VALUE_W$} │", label, value)
}

fn border(l: char, m: char, r: char) -> String {
    format!("{l}{}{m}{}{r}", "─".repeat(LABEL_W + 2), "─".repeat(VALUE_W + 2))
}

fn render(s: &Stats, interval: Duration) -> Vec<String> {
    let cpu_txt = format!("{:5.1} %  ", s.cpu);
    let pad = VALUE_W.saturating_sub(cpu_txt.chars().count() + BAR_W);
    let cpu_line = format!(
        "│ {:<LABEL_W$} │ {}{}{}{}{} │",
        "CPU", cpu_txt, level_color(s.cpu), bar(s.cpu), RESET, " ".repeat(pad)
    );

    vec![
        format!("{BOLD} scloud-dns · consumption{RESET} {DIM}(refresh {} ms){RESET}",
                interval.as_millis()),
        border('╭', '┬', '╮'),
        cpu_line,
        row("CPU ave / peak", &format!("{:.1} %  /  {:.1} %", s.cpu_avg, s.cpu_peak)),
        border('├', '┼', '┤'),
        row("RAM (RSS)", &format!("{}  (pic {})",
            fmt_bytes(s.memory as f64), fmt_bytes(s.memory_peak as f64))),
        row("RAM virtual", &fmt_bytes(s.virtual_memory as f64)),
        border('├', '┼', '┤'),
        row("Threads", &fmt_opt(s.threads)),
        row("FD opens", &fmt_opt(s.fds)),
        row("Disk's reading", &format!("{}/s", fmt_bytes(s.read_per_sec))),
        row("Disk's writing", &format!("{}/s", fmt_bytes(s.write_per_sec))),
        row("Uptime", &fmt_duration(s.uptime)),
        border('╰', '┴', '╯'),
    ]
}

pub fn spawn_consumption_thread(interval: Duration) {
    std::thread::Builder::new()
        .name("consumption".into())
        .spawn(move || {
            let mut mon = ConsumptionMonitor::new(interval);
            let mut drawn = 0usize;
            loop {
                std::thread::sleep(interval);
                if !mon.update() {
                    continue;
                }
                let lines = render(&mon.stats, interval);
                let mut out = std::io::stdout().lock();
                if drawn > 0 {
                    write!(out, "\x1b[{}A", drawn).ok();
                }
                for l in &lines {
                    writeln!(out, "\x1b[2K{l}").ok();
                }
                out.flush().ok();
                drawn = lines.len();
            }
        })
        .expect("impossible de lancer le thread de consommation");
}