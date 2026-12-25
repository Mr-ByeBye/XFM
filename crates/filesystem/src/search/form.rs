use super::{Entry, Kind, Tags};
use chrono::{DateTime, Days, Local, NaiveDate};
use std::io;
use xfm_core::SearchCriteria;

pub(super) struct Filter<'a> {
    criteria: &'a SearchCriteria,
    extensions: Vec<String>,
    range: Option<(NaiveDate, NaiveDate)>,
    size: Option<(f64, f64)>,
}
impl<'a> Filter<'a> {
    pub(super) fn new(c: &'a SearchCriteria) -> io::Result<Self> {
        let invalid =
            || io::Error::new(io::ErrorKind::InvalidInput, xfm_core::tr("请检查搜索条件"));
        if c.kind > 8 || c.scope > 1 || c.any > 1 {
            return Err(invalid());
        }
        let extensions = c
            .extensions
            .split([',', ';', ' '])
            .map(|s| {
                s.trim()
                    .trim_start_matches("*.")
                    .trim_start_matches('.')
                    .to_ascii_lowercase()
            })
            .filter(|s| !s.is_empty())
            .collect();
        let today = Local::now().date_naive();
        let before = |n| today.checked_sub_days(Days::new(n)).ok_or_else(invalid);
        let date = |s: &str, default| {
            if s.is_empty() {
                Ok(default)
            } else {
                NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| invalid())
            }
        };
        let range = match c.period {
            0 => None,
            1 => Some((today, today)),
            2 => Some((before(1)?, before(1)?)),
            3 => Some((before(6)?, today)),
            4 => Some((before(29)?, today)),
            5 => Some((date(&c.from, NaiveDate::MIN)?, date(&c.to, NaiveDate::MAX)?)),
            _ => return Err(invalid()),
        };
        let size = if c.low.is_empty() {
            None
        } else {
            let unit = *[1048576., 1024., 1073741824., 1.]
                .get(c.units)
                .ok_or_else(invalid)?;
            let bytes = |s: &str| {
                s.parse::<f64>()
                    .ok()
                    .map(|v| v * unit)
                    .filter(|v| v.is_finite() && *v >= 0.)
                    .ok_or_else(invalid)
            };
            let low = bytes(&c.low)?;
            Some((
                low,
                if c.comparison == 2 {
                    bytes(&c.high)?
                } else {
                    low
                },
            ))
        };
        Ok(Self {
            criteria: c,
            extensions,
            range,
            size,
        })
    }
    pub(super) fn matches(&self, entry: &Entry, tags: Option<&Tags>) -> bool {
        let c = self.criteria;
        let file = entry.kind == Kind::File;
        if c.kind != 0 || !self.extensions.is_empty() {
            let ext = entry
                .extension
                .as_deref()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !self.extensions.is_empty() && (!file || !self.extensions.contains(&ext)) {
                return false;
            }
            let matches = match c.kind {
                0 => true,
                1 => entry.kind == Kind::Directory,
                2 => file,
                _ if !file => false,
                3 => matches!(
                    ext.as_str(),
                    "jpg"
                        | "jpeg"
                        | "png"
                        | "gif"
                        | "webp"
                        | "bmp"
                        | "avif"
                        | "tif"
                        | "tiff"
                        | "heic"
                        | "svg"
                ),
                4 => matches!(
                    ext.as_str(),
                    "txt"
                        | "md"
                        | "doc"
                        | "docx"
                        | "xls"
                        | "xlsx"
                        | "ppt"
                        | "pptx"
                        | "odt"
                        | "pdf"
                        | "rtf"
                        | "csv"
                ),
                5 => ext == "pdf",
                6 => matches!(
                    ext.as_str(),
                    "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma"
                ),
                7 => matches!(
                    ext.as_str(),
                    "mp4" | "mkv" | "avi" | "webm" | "mov" | "flv" | "m4v" | "wmv"
                ),
                8 => matches!(
                    ext.as_str(),
                    "zip" | "rar" | "7z" | "gz" | "tar" | "bz2" | "xz" | "zst"
                ),
                _ => false,
            };
            if !matches {
                return false;
            }
        }
        if let Some((low, high)) = self.size {
            let Some(size) = entry.size.map(|n| n as f64) else {
                return false;
            };
            if !match c.comparison {
                0 => size > low,
                1 => size < low,
                2 => (low..=high).contains(&size),
                _ => false,
            } {
                return false;
            }
        }
        if let Some((first, last)) = self.range {
            let Some(time) = entry.modified else {
                return false;
            };
            if !(first..=last).contains(&DateTime::<Local>::from(time).date_naive()) {
                return false;
            }
        }
        if c.tags.is_empty() {
            return true;
        }
        let Some(labels) = tags.and_then(|t| t.get(&entry.path)) else {
            return false;
        };
        let contains = |wanted: &String| {
            labels
                .iter()
                .any(|s| s == wanted || s.to_lowercase() == wanted.to_lowercase())
        };
        if c.any == 1 {
            c.tags.iter().any(contains)
        } else {
            c.tags.iter().all(contains)
        }
    }
}
