use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use hue_engine::{Download, DownloadOptions, Outcome, Progress, RateLimiter};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// HUE Download+ — fast, resumable downloads.
#[derive(Parser)]
#[command(name = "hue", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download a URL (run the same command again to resume after Ctrl+C).
    Add {
        url: String,
        /// Folder to save into [default: current folder]
        #[arg(short, long)]
        dir: Option<PathBuf>,
        /// File name to save as
        #[arg(short, long)]
        output: Option<String>,
        /// Parallel connections
        #[arg(short, long, default_value_t = 8)]
        connections: usize,
        /// Speed limit, e.g. 500K or 2M (bytes per second)
        #[arg(short, long)]
        limit: Option<String>,
        /// Proxy, e.g. socks5://127.0.0.1:1080
        #[arg(long)]
        proxy: Option<String>,
        /// Extra request header, e.g. -H "Cookie: a=b" (repeatable)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Add { url, dir, output, connections, limit, proxy, headers } => {
            let dir = match dir {
                Some(d) => d,
                None => std::env::current_dir()?,
            };
            let mut opts = DownloadOptions::new(url, dir);
            opts.file_name = output;
            opts.connections = connections.clamp(1, 32);
            opts.proxy = proxy;
            if let Some(l) = limit {
                opts.limiter = Arc::new(RateLimiter::new(parse_size(&l)?));
            }
            for h in &headers {
                opts = opts.header(h)?;
            }
            add(opts).await
        }
    }
}

async fn add(opts: DownloadOptions) -> Result<()> {
    let dl = Download::new(opts);
    let handle = dl.handle();
    let mut run = tokio::spawn(dl.run());

    let started = Instant::now();
    let mut last = (Instant::now(), 0u64);
    let mut speed = 0.0f64;
    let mut ticker = tokio::time::interval(Duration::from_millis(500));
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    let mut stopping = false;

    let outcome = loop {
        tokio::select! {
            res = &mut run => break res.context("download task crashed")?,
            _ = &mut ctrl_c, if !stopping => {
                stopping = true;
                handle.pause();
                eprintln!("\nPausing and saving progress...");
            }
            _ = ticker.tick() => {
                let p = handle.progress();
                let now = Instant::now();
                let dt = now.duration_since(last.0).as_secs_f64();
                if dt > 0.0 {
                    let instant = (p.downloaded.saturating_sub(last.1)) as f64 / dt;
                    speed = if speed == 0.0 { instant } else { speed * 0.7 + instant * 0.3 };
                }
                last = (now, p.downloaded);
                print_progress(&p, speed);
            }
        }
    };
    println!();

    match outcome {
        Ok(Outcome::Completed(path)) => {
            let p = handle.progress();
            let secs = started.elapsed().as_secs_f64().max(0.001);
            println!(
                "Done: {}  ({} in {:.1}s, avg {}/s, {} splits)",
                path.display(),
                human(p.downloaded),
                secs,
                human((p.downloaded as f64 / secs) as u64),
                p.splits
            );
            Ok(())
        }
        Ok(Outcome::Paused) => {
            if handle.progress().resumable {
                println!("Paused. Run the same command again to resume.");
            } else {
                println!("Stopped. This server does not support resuming; it will restart from zero.");
            }
            Ok(())
        }
        Err(e) => bail!("{e}"),
    }
}

fn print_progress(p: &Progress, speed: f64) {
    let name = p.file_name.as_deref().unwrap_or("...");
    let line = match p.total {
        Some(total) if total > 0 => {
            let pct = p.downloaded as f64 * 100.0 / total as f64;
            let eta = if speed > 1.0 {
                let s = (total.saturating_sub(p.downloaded)) as f64 / speed;
                format!("{}:{:02}", (s / 60.0) as u64, (s % 60.0) as u64)
            } else {
                "--:--".into()
            };
            format!(
                "{name}  {pct:5.1}%  {} / {}  {}/s  {} conn  ETA {eta}",
                human(p.downloaded),
                human(total),
                human(speed as u64),
                p.active_connections
            )
        }
        _ => format!("{name}  {}  {}/s", human(p.downloaded), human(speed as u64)),
    };
    print!("\r{line:<100}");
    let _ = std::io::stdout().flush();
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[i]) }
}

/// `500K`, `2M`, `1.5G`, `800` -> bytes
fn parse_size(s: &str) -> Result<u64> {
    let s = s.trim().to_ascii_uppercase();
    let s = s.trim_end_matches("/S").trim_end_matches('B');
    let (num, mult) = match s.chars().last() {
        Some('K') => (&s[..s.len() - 1], 1024.0),
        Some('M') => (&s[..s.len() - 1], 1024.0 * 1024.0),
        Some('G') => (&s[..s.len() - 1], 1024.0 * 1024.0 * 1024.0),
        _ => (s, 1.0),
    };
    let n: f64 = num.trim().parse().with_context(|| format!("bad size: {s}"))?;
    Ok((n * mult) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("500K").unwrap(), 512_000);
        assert_eq!(parse_size("2M").unwrap(), 2 * 1024 * 1024);
        assert_eq!(parse_size("1.5mb/s").unwrap(), 1_572_864);
        assert_eq!(parse_size("800").unwrap(), 800);
        assert_eq!(human(1536), "1.5 KB");
    }
}
