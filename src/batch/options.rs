use anyhow::{Result, ensure};

#[derive(Clone, Default)]
pub struct Options {
    pub logos: bool,
    pub edges: bool,
    pub top: f32,
    pub bottom: f32,
    pub pixels: bool,
    pub line: String,
    pub regions: Vec<[f32; 4]>,
    pub rotation: i32,
    pub pages: String,
}
impl Options {
    pub fn validate(&self) -> Result<()> {
        for x in [self.top, self.bottom] {
            ensure!((0.0..=30.).contains(&x), "Lề phải từ 0 đến 30%")
        }
        for &[x, y, r, b] in &self.regions {
            ensure!(
                0. <= x && x < r && r <= 100. && 0. <= y && y < b && b <= 100.,
                "Vùng xóa cần trái < phải, trên < dưới trong 0–100%"
            )
        }
        ensure!(
            matches!(self.rotation, 0 | 90 | 180 | 270),
            "Góc xoay không hợp lệ"
        );
        self.includes(1)?;
        Ok(())
    }
    pub(super) fn includes(&self, n: i32) -> Result<bool> {
        match self.pages.trim() {
            "" | "all" => Ok(true),
            "odd" => Ok(n % 2 == 1),
            "even" => Ok(n % 2 == 0),
            ranges => {
                let mut hit = false;
                for item in ranges.split(',') {
                    let item = item.trim();
                    let (l, r) = item.split_once('-').unwrap_or((item, item));
                    ensure!(!l.is_empty() || !r.is_empty(), "Khoảng trang trống");
                    let a = if l.is_empty() {
                        1
                    } else {
                        l.trim().parse::<i32>()?
                    };
                    let b = if r.is_empty() {
                        i32::MAX
                    } else {
                        r.trim().parse::<i32>()?
                    };
                    ensure!(a > 0 && b >= a, "Khoảng trang không hợp lệ");
                    hit |= (a..=b).contains(&n);
                }
                Ok(hit)
            }
        }
    }
}
