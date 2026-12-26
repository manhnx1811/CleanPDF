//! Command-line parsing and reporting for non-interactive exports.
use crate::batch::{Event, Settings};
use anyhow::{Context, Result, bail, ensure};
use std::sync::{Arc, atomic::AtomicBool};

pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut settings = Settings::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().context("Thiếu giá trị");
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "CleanPDF [--batch-ui]\nCleanPDF [FILE|DIR]... [--out DIR] [--jobs 1..16] [--no-logos] [--no-edges] [--top %] [--bottom %] [--regions x0,y0,x1,y1] [--pixels] [--line TEXT] [--pages odd|even|1,3-5,8-] [--rotate 90|180|270]"
                );
                return Ok(());
            }
            "--out" => settings.output = Some(value()?.into()),
            "--jobs" => settings.jobs = value()?.parse()?,
            "--no-logos" => settings.options.logos = false,
            "--no-edges" => settings.options.edges = false,
            "--top" => settings.options.top = value()?.parse()?,
            "--bottom" => settings.options.bottom = value()?.parse()?,
            "--regions" => settings.regions = value()?,
            "--line" => settings.options.line = value()?,
            "--pages" => settings.options.pages = value()?,
            "--rotate" => settings.options.rotation = value()?.parse()?,
            "--pixels" => settings.options.pixels = true,
            _ if arg.starts_with('-') => bail!("Tùy chọn không hợp lệ {arg}"),
            _ => settings.inputs.push(arg.into()),
        }
    }
    let (rx, worker) = settings.batch()?.start(Arc::new(AtomicBool::new(false)));
    let (mut ok, mut pages, mut errors) = (0, 0i64, 0);
    for event in rx {
        match event {
            Event::Start(n) => println!("{n} mục"),
            Event::Done(_, Ok((path, n))) => {
                ok += 1;
                pages += i64::from(n);
                println!("OK {n}  {}", path.display())
            }
            Event::Done(_, Err(e)) => {
                errors += 1;
                eprintln!("ERROR {e}")
            }
            _ => (),
        }
    }
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Lỗi luồng xử lý"))?;
    println!("{ok} PDF · {pages} trang · {errors} lỗi");
    ensure!(errors == 0, "Có lỗi khi xuất PDF");
    Ok(())
}
