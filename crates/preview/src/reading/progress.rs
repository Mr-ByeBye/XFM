use super::Publication;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

#[derive(Default, Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub index: usize,
    pub offset: usize,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    version: u8,
    pub at: Position,
    pub marks: Vec<Position>,
    pub zoom: f32,
    pub theme: u8,
    pub font: u8,
    pub spacing: u8,
    #[serde(default)]
    pub paragraph: u8,
    pub width: u8,
}
impl Default for Progress {
    fn default() -> Self {
        Self {
            version: 1,
            at: Position::default(),
            marks: Vec::new(),
            zoom: 1.,
            theme: 0,
            font: 0,
            spacing: 0,
            paragraph: 0,
            width: 0,
        }
    }
}
fn check(path: &Path, dir: bool) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    if (dir && m.is_dir()) || (!dir && m.is_file() && m.len() <= 65536) {
        Ok(())
    } else {
        Err(io::ErrorKind::InvalidData.into())
    }
}
impl Publication {
    fn stored(&self, path: &Path) -> io::Result<Progress> {
        check(path.parent().ok_or(io::ErrorKind::InvalidInput)?, true)?;
        check(path, false)?;
        let state: Progress = serde_json::from_reader(fs::File::open(path)?.take(65537))?;
        let valid = |p: &Position| p.index < self.index.count || self.index.cover == Some(p.index);
        if state.version != 1
            || !valid(&state.at)
            || state.marks.len() > 512
            || !state.marks.iter().all(valid)
            || !(0.5..=3.).contains(&state.zoom)
            || state.theme > 3
            || state.font > 5
            || state.spacing > 2
            || state.paragraph > 2
            || state.width > 2
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(state)
    }
    pub(crate) fn load(&self, index: usize) -> Progress {
        self.store
            .as_deref()
            .and_then(|path| self.stored(path).ok())
            .unwrap_or_else(|| Progress {
                at: Position { index, offset: 0 },
                ..Default::default()
            })
    }
    pub fn save(&self, state: &Progress) -> io::Result<()> {
        let Some(path) = &self.store else {
            return Ok(());
        };
        let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        if !dir.try_exists()? {
            match fs::create_dir(dir) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => {}
            }
        }
        check(dir, true)?;
        if path.try_exists()? {
            self.stored(path)?;
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut out = fs::File::create_new(&tmp)?;
        let result = (|| {
            out.write_all(&serde_json::to_vec(state)?)?;
            out.sync_all()?;
            drop(out);
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
}
