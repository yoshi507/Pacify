//! Pacify — cross-platform desktop package manager (Rust rewrite).
//!
//! With no arguments this launches the egui desktop app, exactly like
//! `python3 -m pacify` did. The headless subcommands (`search`, `installed`,
//! `updates`, `managers`) are new in the Rust version: they make the manager
//! layer scriptable and testable in CI without a display.

mod appimage;
mod catalog;
mod distro;
mod managers;
mod metadata;
mod model;
mod paths;
mod python_manager;
mod runner;
mod setup;
mod ui;
mod winget;

use distro::current_distribution;
use managers::{create_managers, Manager};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        None | Some("gui") => {
            if let Err(error) = ui::run_gui() {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        Some("--version") | Some("version") => {
            println!("pacify {}", env!("CARGO_PKG_VERSION"));
        }
        Some("--help") | Some("help") => {
            println!(
                "Pacify {} — software, all in one place\n\n\
                 Usage:\n  pacify                 launch the desktop app\n  \
                 pacify search <query>  search all ready package sources\n  \
                 pacify installed       list installed packages\n  \
                 pacify updates         list available updates\n  \
                 pacify managers        list detected package managers\n  \
                 pacify doctor          timing diagnostics for startup/search\n  \
                 pacify --version       print version",
                env!("CARGO_PKG_VERSION")
            );
        }
        Some("doctor") => {
            std::process::exit(doctor());
        }
        Some(command) => {
            let distribution = current_distribution();
            let managers: Vec<Manager> = create_managers(&distribution, false)
                .into_iter()
                .filter(|manager| manager.compatible() && manager.ready())
                .collect();
            let code = match command {
                "managers" => {
                    let all: Vec<Manager> = create_managers(&distribution, false)
                        .into_iter()
                        .filter(|manager| manager.compatible())
                        .collect();
                    for manager in &all {
                        println!(
                            "{}\t{}",
                            manager.name(),
                            if manager.ready() {
                                "ready"
                            } else {
                                "not set up"
                            }
                        );
                    }
                    0
                }
                "search" => {
                    let query = args[1..].join(" ");
                    if query.trim().is_empty() {
                        eprintln!("usage: pacify search <query>");
                        2
                    } else {
                        run_parallel(&managers, |manager| {
                            manager.search(&query).map(|packages| {
                                packages
                                    .iter()
                                    .map(|p| {
                                        format!(
                                            "{}\t{}\t{}\t{}",
                                            p.manager, p.name, p.version, p.description
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            })
                        })
                    }
                }
                "installed" => run_parallel(&managers, |manager| {
                    manager.installed().map(|packages| {
                        packages
                            .iter()
                            .map(|p| format!("{}\t{}\t{}", p.manager, p.name, p.version))
                            .collect::<Vec<_>>()
                    })
                }),
                "updates" => run_parallel(&managers, |manager| {
                    manager.updates().map(|updates| {
                        updates
                            .iter()
                            .map(|u| {
                                format!(
                                    "{}\t{}\t{} -> {}",
                                    u.manager, u.name, u.current_version, u.new_version
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                }),
                other => {
                    eprintln!("unknown command: {other} (try pacify --help)");
                    2
                }
            };
            std::process::exit(code);
        }
    }
}

/// Query every manager in parallel and print lines as they arrive.
fn run_parallel<F>(managers: &[Manager], work: F) -> i32
where
    F: Fn(&Manager) -> Result<Vec<String>, runner::CommandError> + Sync,
{
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for manager in managers {
            let sender = sender.clone();
            let work = &work;
            scope.spawn(move || {
                let result = work(manager);
                let _ = sender.send((manager.name().to_string(), result));
            });
        }
        drop(sender);
        let mut code = 0;
        for (name, result) in receiver {
            match result {
                Ok(lines) => {
                    use std::io::Write;
                    let stdout = std::io::stdout();
                    let mut lock = stdout.lock();
                    for line in lines {
                        // Ignore broken pipes (e.g. `pacify search x | head`).
                        if writeln!(lock, "{line}").is_err() {
                            return 0;
                        }
                    }
                }
                Err(error) => {
                    eprintln!("{name}: {}", error.message);
                    code = 1;
                }
            }
        }
        code
    })
}

/// `pacify doctor`: per-manager ready/search/installed timings plus the
/// startup log location, so slow or never-opening installs are diagnosable
/// from one paste.
fn doctor() -> i32 {
    let distribution = current_distribution();
    println!("pacify {}", env!("CARGO_PKG_VERSION"));
    println!(
        "distribution: {} ({})",
        distribution.name, distribution.platform
    );
    println!("startup log: {}", paths::startup_log_path().display());
    let managers: Vec<Manager> = create_managers(&distribution, false)
        .into_iter()
        .filter(|manager| manager.compatible())
        .collect();
    for manager in &managers {
        let started = std::time::Instant::now();
        let ready = manager.ready();
        println!(
            "{}\tready={}\t{}ms",
            manager.name(),
            ready,
            started.elapsed().as_millis()
        );
        if ready {
            let started = std::time::Instant::now();
            match manager.installed() {
                Ok(packages) => println!(
                    "{}\tinstalled={}\t{}ms",
                    manager.name(),
                    packages.len(),
                    started.elapsed().as_millis()
                ),
                Err(error) => println!("{}\tinstalled ERROR: {}", manager.name(), error.message),
            }
        }
    }
    0
}
