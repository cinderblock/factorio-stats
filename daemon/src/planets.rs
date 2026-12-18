//! Planet pictures for the dashboard, read from the server's own Factorio install.
//!
//! Factorio's terms allow its art inside mods but not distributed on its own, so neither the repository nor
//! the release archives carry it. The daemon always runs next to the server (it runs it, or reads its
//! script-output), so it reads the game's star map pictures from that install and serves them scaled down.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result};
use axum::body::Bytes;
use image::imageops::FilterType;

/// Served width and height. The dashboard shows them at 44 CSS pixels, so this is sharp at 2x.
const SIZE: u32 = 96;
/// Mods in the data directory that ship planets.
const MODS: [&str; 2] = ["base", "space-age"];

/// Whether `dir` is Factorio's `data` directory.
pub fn is_data_dir(dir: &Path) -> bool {
    dir.join("base").join("info.json").is_file()
}

/// Finds Factorio's `data` directory beside `start` or one of its parents: the server executable
/// (`bin/x64/factorio`, or `factorio.app/Contents/MacOS/factorio`) or a script-output directory inside the
/// install.
pub fn find_data_dir(start: &Path) -> Option<PathBuf> {
    let start = std::fs::canonicalize(start).unwrap_or_else(|_| start.to_owned());
    start.ancestors().map(|dir| dir.join("data")).find(|dir| is_data_dir(dir))
}

/// The planet a star map picture shows: `starmap-planet-nauvis.png` is `nauvis` and
/// `starmap-shattered-planet.png` is `shattered-planet`.
fn planet_of(file: &str) -> Option<&str> {
    let stem = file.strip_prefix("starmap-")?.strip_suffix(".png")?;
    match stem.strip_prefix("planet-") {
        Some(name) => Some(name),
        None => stem.ends_with("-planet").then_some(stem),
    }
}

pub struct Planets {
    /// Factorio's `data` directory; `None` serves no pictures.
    data: Option<PathBuf>,
    /// Scaled pictures by planet name.
    scaled: Mutex<HashMap<String, Bytes>>,
}

impl Planets {
    pub fn new(data: Option<PathBuf>) -> Self {
        Planets { data, scaled: Mutex::default() }
    }

    fn files(&self) -> Vec<(String, PathBuf)> {
        let Some(data) = &self.data else { return Vec::new() };
        let mut files = Vec::new();
        for module in MODS {
            let icons = data.join(module).join("graphics").join("icons");
            let Ok(entries) = std::fs::read_dir(&icons) else { continue };
            for entry in entries.flatten() {
                let file = entry.file_name();
                if let Some(name) = file.to_str().and_then(planet_of) {
                    files.push((name.to_owned(), entry.path()));
                }
            }
        }
        files.sort();
        files
    }

    /// Planets with a picture, sorted.
    pub fn names(&self) -> Vec<String> {
        self.files().into_iter().map(|(name, _)| name).collect()
    }

    /// The planet's picture as a `SIZE`-pixel PNG, or `None` if the game has none. Blocks: decodes and scales
    /// on first use.
    pub fn png(&self, name: &str) -> Result<Option<Bytes>> {
        if let Some(png) = self.scaled.lock().unwrap_or_else(PoisonError::into_inner).get(name) {
            return Ok(Some(png.clone()));
        }
        let Some((_, path)) = self.files().into_iter().find(|(planet, _)| planet == name) else { return Ok(None) };
        let picture = image::open(&path).with_context(|| format!("reading {}", path.display()))?;
        let mut png = Vec::new();
        picture
            .resize(SIZE, SIZE, FilterType::Lanczos3)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .with_context(|| format!("scaling {}", path.display()))?;
        let png = Bytes::from(png);
        self.scaled.lock().unwrap_or_else(PoisonError::into_inner).insert(name.to_owned(), png.clone());
        Ok(Some(png))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fake install: `<root>/data/{base,space-age}` with 300 px pictures.
    pub(crate) fn install(root: &Path) -> PathBuf {
        let data = root.join("data");
        std::fs::create_dir_all(data.join("base").join("graphics").join("icons")).unwrap();
        std::fs::create_dir_all(data.join("space-age").join("graphics").join("icons")).unwrap();
        std::fs::create_dir_all(root.join("bin").join("x64")).unwrap();
        std::fs::write(data.join("base").join("info.json"), "{}").unwrap();
        let picture = image::RgbaImage::from_pixel(300, 300, image::Rgba([10, 120, 200, 255]));
        for (module, file) in [
            ("base", "starmap-planet-nauvis.png"),
            ("space-age", "starmap-planet-vulcanus.png"),
            ("space-age", "starmap-shattered-planet.png"),
            ("space-age", "starmap-star.png"),
            ("space-age", "starmap-solar-system-edge.png"),
        ] {
            picture.save(data.join(module).join("graphics").join("icons").join(file)).unwrap();
        }
        data
    }

    #[test]
    fn planet_names_from_file_names() {
        assert_eq!(planet_of("starmap-planet-nauvis.png"), Some("nauvis"));
        assert_eq!(planet_of("starmap-shattered-planet.png"), Some("shattered-planet"));
        assert_eq!(planet_of("starmap-star.png"), None);
        assert_eq!(planet_of("starmap-solar-system-edge.png"), None);
        assert_eq!(planet_of("nauvis.png"), None);
    }

    #[test]
    fn finds_the_data_dir_from_the_executable_or_script_output() {
        let root = tempfile::tempdir().unwrap();
        let data = install(root.path());
        let canonical = |dir: Option<PathBuf>| dir.map(|dir| std::fs::canonicalize(dir).unwrap());
        let expected = canonical(Some(data.clone()));
        let exe = root.path().join("bin").join("x64").join("factorio");
        std::fs::write(&exe, "").unwrap();
        let script_output = root.path().join("script-output");
        std::fs::create_dir(&script_output).unwrap();
        assert_eq!(canonical(find_data_dir(&exe)), expected);
        assert_eq!(canonical(find_data_dir(&script_output)), expected);
        let elsewhere = tempfile::tempdir().unwrap();
        assert_eq!(find_data_dir(elsewhere.path()), None);
    }

    #[test]
    fn lists_and_scales_planets() {
        let root = tempfile::tempdir().unwrap();
        let planets = Planets::new(Some(install(root.path())));
        assert_eq!(planets.names(), ["nauvis", "shattered-planet", "vulcanus"]);
        let png = planets.png("vulcanus").unwrap().unwrap();
        let scaled = image::load_from_memory(&png).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (SIZE, SIZE));
        assert_eq!(planets.png("gleba").unwrap(), None);
        assert_eq!(planets.png("../base/info").unwrap(), None);
        assert!(Planets::new(None).names().is_empty());
    }
}
