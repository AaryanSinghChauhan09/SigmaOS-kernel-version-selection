#![forbid(unsafe_code)]
//! SigmaOS-kernel-version-selection — installed-kernel inventory CLI.
//!
//! Commands:
//!   list                  List installed kernels (newest first)
//!   current               Running kernel release
//!   default               Newest installed kernel
//!   entry NAME [OPTIONS]  Write systemd-boot entry for kernel NAME
//!                         into /boot/loader/entries
//!
//! Env: SIGMAOS_BOOT_DIR (default /boot), SIGMAOS_BOOT_ENTRIES_DIR.

use std::process::ExitCode;

use kernel_version_selection::KernelSelection;

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-kernel-version-selection: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-kernel-version-selection <command>\n\
         \n\
         commands:\n\
         \x20 list\n\
         \x20 current\n\
         \x20 default\n\
         \x20 entry NAME [OPTIONS]";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        help();
    }
    let ks = KernelSelection::new();
    match args[0].as_str() {
        "list" => match ks.kernels() {
            Ok(kernels) => {
                for k in kernels {
                    println!(
                        "{}\t{}\t{}\t{}",
                        k.version,
                        k.kernel_path.display(),
                        if k.is_current { "current" } else { "" },
                        if k.has_modules {
                            "modules"
                        } else {
                            "no-modules"
                        }
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "current" => {
            let c = ks.current();
            if c.is_empty() {
                return fail("cannot read /proc/sys/kernel/osrelease");
            }
            println!("{c}");
            ExitCode::SUCCESS
        }
        "default" => match ks.default_kernel() {
            Ok(Some(k)) => {
                println!("{}", k.version);
                ExitCode::SUCCESS
            }
            Ok(None) => {
                println!("(no kernels found)");
                ExitCode::from(1)
            }
            Err(e) => fail(e),
        },
        "entry" => {
            let Some(name) = args.get(1) else { usage() };
            let options = args.get(2).cloned().unwrap_or_else(|| "ro quiet".into());
            let kernels = match ks.kernels() {
                Ok(k) => k,
                Err(e) => return fail(e),
            };
            let Some(kernel) = kernels
                .iter()
                .find(|k| k.version == *name || k.name == *name || k.kernel_path.ends_with(name))
            else {
                return fail(format_args!("kernel {name:?} not installed"));
            };
            let filename = format!("sigmaos-{}", kernel.version.replace('/', "_"));
            match ks.write_entry(kernel, &options, &filename) {
                Ok(p) => {
                    println!("wrote {}", p.display());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        _ => usage(),
    }
}
