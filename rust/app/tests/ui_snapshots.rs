//! Screen regression check: starts the app on a fresh, empty data folder, opens each page and
//! compares its snapshot with `tests/ui-golden/<page>.png`.
//!
//! It shows real windows (behind the others) and needs the Pretendard font in `assets/fonts`, so it is ignored by
//! default: `cargo test -p gfn-flow --test ui_snapshots -- --ignored --test-threads=1`.
//! `GFN_UPDATE_SNAPSHOTS=1` rewrites the golden images after an intended change; a mismatch
//! leaves the new image and a diff in `target/ui-snap-diff`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_gfn-flow");

/// A pixel counts as changed when a channel moves by more than this.
const CHANNEL: u8 = 40;
/// The share of changed pixels a page may have (antialiasing, a hovered row).
const SHARE: f64 = 0.004;

struct App {
    data: tempfile::TempDir,
    daemon: std::process::Child,
}

impl App {
    fn start() -> App {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(data.path().join("config")).unwrap();
        std::fs::write(data.path().join("config/settings.json"), r#"{"language": "ko", "animations": false, "size": "standard"}"#).unwrap();
        let mut app = App { daemon: Command::new(EXE).envs(Self::env_of(data.path())).spawn().unwrap(), data };
        let started = Instant::now();
        while !app.send("snap:probe") {
            assert!(started.elapsed() < Duration::from_secs(30), "the daemon did not start");
            std::thread::sleep(Duration::from_millis(300));
        }
        app
    }

    fn env_of(dir: &Path) -> [(&'static str, PathBuf); 4] {
        // Behind the other windows, so the check does not take the focus from whoever uses the PC.
        [("GFN_FLOW_CONFIG", dir.join("config")), ("GFN_FLOW_STATE", dir.join("local/state")), ("GFN_FLOW_BEHIND", "1".into()), ("GFN_FLOW_NO_GAMES", "1".into())]
    }

    fn send(&mut self, action: &str) -> bool {
        assert!(self.daemon.try_wait().unwrap().is_none(), "the daemon exited");
        Command::new(EXE).arg(action).envs(Self::env_of(self.data.path())).status().is_ok_and(|s| s.success())
    }

    fn act(&mut self, action: &str) {
        assert!(self.send(action), "{action} failed");
        std::thread::sleep(Duration::from_millis(900));
    }

    fn snap(&mut self, name: &str) -> image::RgbaImage {
        let path = self.data.path().join(format!("local/runtime/snap-{name}.png"));
        self.act(&format!("snap:{name}"));
        let started = Instant::now();
        loop {
            if let Ok(image) = image::open(&path) {
                return image.to_rgba8();
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no snapshot {name}");
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.send("quit");
        let started = Instant::now();
        while self.daemon.try_wait().ok().flatten().is_none() && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = self.daemon.kill();
    }
}

fn manifest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The changed pixels between two images, or None when the sizes differ.
fn compare(expected: &image::RgbaImage, actual: &image::RgbaImage) -> Option<(usize, image::RgbaImage)> {
    if expected.dimensions() != actual.dimensions() {
        return None;
    }
    let mut diff = image::RgbaImage::new(actual.width(), actual.height());
    let mut changed = 0;
    for (x, y, a) in actual.enumerate_pixels() {
        let e = expected.get_pixel(x, y);
        let moved = (0..3).any(|c| a[c].abs_diff(e[c]) > CHANNEL);
        changed += usize::from(moved);
        diff.put_pixel(x, y, if moved { image::Rgba([255, 0, 160, 255]) } else { image::Rgba([a[0] / 4, a[1] / 4, a[2] / 4, 255]) });
    }
    Some((changed, diff))
}

fn check(name: &str, actual: &image::RgbaImage, failures: &mut Vec<String>) {
    let golden = manifest().join("tests/ui-golden").join(format!("{name}.png"));
    if std::env::var_os("GFN_UPDATE_SNAPSHOTS").is_some() {
        actual.save(&golden).unwrap();
        return;
    }
    let Ok(expected) = image::open(&golden) else {
        failures.push(format!("{name}: no golden image at {}", golden.display()));
        return;
    };
    let expected = expected.to_rgba8();
    let out = manifest().join("../target/ui-snap-diff");
    match compare(&expected, actual) {
        Some((changed, _)) if (changed as f64) <= SHARE * f64::from(actual.width() * actual.height()) => {}
        result => {
            std::fs::create_dir_all(&out).unwrap();
            actual.save(out.join(format!("{name}.png"))).unwrap();
            let detail = match result {
                Some((changed, diff)) => {
                    diff.save(out.join(format!("{name}-diff.png"))).unwrap();
                    format!("{changed} pixels changed")
                }
                None => format!("size {:?} instead of {:?}", actual.dimensions(), expected.dimensions()),
            };
            failures.push(format!("{name}: {detail} (see {})", out.display()));
        }
    }
}

#[test]
#[ignore = "shows windows; run with --ignored"]
fn pages_match_their_golden_images() {
    assert!(manifest().join("../../assets/fonts/PretendardVariable.ttf").is_file(), "fetch the Pretendard font first (tools\\Get-Font.ps1 -Destination assets\\fonts)");
    let mut app = App::start();
    let mut failures = Vec::new();
    app.act("show");
    check("picker", &app.snap("picker"), &mut failures);
    app.act("manage");
    check("studio", &app.snap("studio"), &mut failures);
    app.act("click:150,69"); // The Visual Workflows tab, then back to the library.
    check("workflows", &app.snap("workflows"), &mut failures);
    app.act("click:29,69");
    app.act("click:400,150"); // New macro: login or normal.
    check("new-menu", &app.snap("new-menu"), &mut failures);
    app.act("click:300,218");
    check("editor", &app.snap("editor"), &mut failures);
    app.act("click:358,30"); // Settings.
    check("settings", &app.snap("settings"), &mut failures);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn identical_images_have_no_changes() {
    let image = image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255]));
    let mut other = image.clone();
    assert_eq!(compare(&image, &other).unwrap().0, 0);
    other.put_pixel(1, 1, image::Rgba([10, 90, 30, 255]));
    other.put_pixel(2, 1, image::Rgba([10, 40, 30, 255])); // Within the channel tolerance.
    assert_eq!(compare(&image, &other).unwrap().0, 1);
    assert!(compare(&image, &image::RgbaImage::new(3, 3)).is_none());
}
