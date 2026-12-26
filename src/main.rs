//! CleanPDF: Studio, the Batch window and the command line in one program.
mod batch;
mod cli;
mod edit;
mod pdf;
mod studio;

use anyhow::Result;
use std::path::PathBuf;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let window = match args.first().map(String::as_str) {
        None => {
            detach_console();
            studio::run(&[])
        }
        Some("--studio") => {
            let files: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
            detach_console();
            studio::run(&files)
        }
        Some("--batch-ui") => {
            detach_console();
            batch::window::open()
        }
        Some(_) => return cli::run(args.into_iter()),
    };
    window.inspect_err(|e| {
        rfd::MessageDialog::new()
            .set_title("CleanPDF")
            .set_description(format!("{e:#}"))
            .show();
    })
}

/// Closes the console window that Windows opened for this program.
fn detach_console() {
    #[cfg(windows)]
    // SAFETY: takes no arguments and only affects this process.
    unsafe {
        windows_sys::Win32::System::Console::FreeConsole();
    }
}
