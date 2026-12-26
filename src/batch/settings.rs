//! Shared Batch form values and validation for the CLI and GUI.
use super::{Batch, Options, worker};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;

pub struct Settings {
    pub inputs: Vec<PathBuf>,
    pub output: Option<PathBuf>,
    pub jobs: usize,
    pub options: Options,
    pub regions: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            inputs: vec![],
            output: None,
            jobs: worker::jobs(),
            options: Options {
                logos: true,
                edges: true,
                ..Default::default()
            },
            regions: String::new(),
        }
    }
}
impl Settings {
    pub fn batch(&self) -> Result<Batch> {
        ensure!(!self.inputs.is_empty(), "Hãy chọn PDF hoặc thư mục");
        ensure!((1..=16).contains(&self.jobs), "Số luồng từ 1 đến 16");
        let mut regions = vec![];
        for area in self.regions.split(';').filter(|s| !s.trim().is_empty()) {
            let coords = area
                .split(',')
                .map(|n| n.trim().parse::<f32>())
                .collect::<Result<Vec<_>, _>>()
                .context("Tọa độ không hợp lệ")?;
            regions.push(
                coords
                    .try_into()
                    .map_err(|_| anyhow::anyhow!("Nhập 4 tọa độ % cho mỗi vùng"))?,
            );
        }
        let opt = Options {
            regions,
            ..self.options.clone()
        };
        opt.validate()?;
        Ok(Batch {
            inputs: self.inputs.clone(),
            output: self.output.clone(),
            jobs: self.jobs,
            opt,
        })
    }
}
