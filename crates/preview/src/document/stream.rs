//! 以约 64 KiB 原始数据为一个索引区间. 原始字节,规范化 UTF-8 字节与逻辑行
//! 分开计数, 因而换行,编码转换,切换视口都不会改变查找与跳转的位置.
use super::{Content, Document, Page, Text};
use encoding_rs::{Encoding, GB18030, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use std::{
    io::{Read, Seek, SeekFrom},
    ops::Range,
    sync::Arc,
};
use xfm_platform::FileStamp;

#[cfg(test)]
mod tests;

const BLOCK: usize = 64 * 1024;
const SIDE: usize = 12 * 1024;
const ROWS: usize = 256;
const MAX_COPY: usize = 8 << 20;
const INVALID: &str = "无法识别文本编码或文件含二进制内容";
const READ: &str = "读取失败或文件已变化, 请检查连接和读取权限";
type Result<T> = std::result::Result<T, &'static str>;

pub type Codec = &'static Encoding;
pub const CODECS: &[Codec] = &[UTF_8, GB18030, UTF_16LE, UTF_16BE, WINDOWS_1252];

pub enum Action {
    Around(usize),
    Table {
        at: usize,
        codec: Option<Codec>,
    },
    End,
    Line(usize),
    Search {
        query: String,
        from: usize,
        backwards: bool,
    },
    Copy(Option<Range<usize>>),
    Watch {
        follow: bool,
    },
    Reload {
        codec: Option<Codec>,
        at: usize,
    },
}

pub struct Slice {
    // 仅在首次打开,重载或文件变化时解析, 文本滚动复用同一张表
    pub table: Option<Arc<crate::table::Sheet>>,
    pub doc: Document,
    pub start: usize,
    pub anchor: usize,
    pub last: bool,
    pub bottom: bool,
    pub hit: Option<Range<usize>>,
    pub codec: Codec,
    pub bytes: u64,
}
pub enum Update {
    Show(Slice, Option<&'static str>),
    Note(&'static str),
    Clipboard(String),
    Unchanged,
}
pub type Port = async_channel::Sender<(u64, Action)>;

#[derive(Default, Clone, Copy)]
struct Mark {
    raw: u64,
    at: usize,
    lines: usize,
}
struct Index {
    codec: Codec,
    marks: Vec<Mark>,
    // 滚动通常在当前区间内往返. 只缓存最近的几个区间.
    cache: std::collections::VecDeque<(usize, Arc<str>)>,
    len: u64,
}
pub(crate) struct Session {
    stamp: FileStamp,
    index: Index,
    manual: Option<Codec>,
    guard: Vec<u8>,
    table: Option<(FileStamp, Arc<crate::table::Sheet>)>,
}

fn breaks(body: &str) -> usize {
    body.as_bytes().iter().filter(|&&b| b == b'\n').count()
}

// 不在 CR 与 LF,代理对或多字节字符中间拆块. 即使手动选择了不匹配的
// 编码也要向前推进, 使下一块有机会显示可读内容.
fn boundary(bytes: &[u8], codec: Codec) -> usize {
    let mut n = bytes.len();
    if codec == UTF_16LE || codec == UTF_16BE {
        n &= !1;
        if n >= 2 {
            let pair = [bytes[n - 2], bytes[n - 1]];
            let last = if codec == UTF_16LE {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            };
            if matches!(last, 13 | 0xd800..=0xdbff) {
                n -= 2;
            }
        }
        return n;
    }
    if codec == UTF_8 {
        for i in (n.saturating_sub(3)..n).rev() {
            if bytes[i] & 0xc0 != 0x80 {
                if std::str::from_utf8(&bytes[i..]).is_err_and(|e| e.error_len().is_none()) {
                    n = i;
                }
                break;
            }
        }
    } else if codec == GB18030 {
        let mut i = 0;
        while i < n {
            if matches!(bytes[i], 0x81..=0xfe) {
                let width = if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    4
                } else {
                    2
                };
                if i + width > n {
                    n = i;
                    break;
                }
                i += width;
            } else {
                i += 1;
            }
        }
    }
    n - usize::from(n > 0 && bytes[n - 1] == b'\r')
}

fn detect(sample: &[u8], more: bool, manual: Option<Codec>) -> (Codec, usize) {
    let bom = Encoding::for_bom(sample);
    if let Some(codec) = manual {
        return (
            codec,
            bom.filter(|(c, _)| *c == codec).map_or(0, |(_, n)| n),
        );
    }
    if let Some(tag) = bom {
        return tag;
    }
    if let Some(codec) = super::utf16(sample) {
        return (codec, 0);
    }
    for codec in [UTF_8, GB18030] {
        let n = if more {
            boundary(sample, codec)
        } else {
            sample.len()
        };
        if codec
            .decode_without_bom_handling_and_without_replacement(&sample[..n])
            .is_some()
        {
            return (codec, 0);
        }
    }
    (WINDOWS_1252, 0)
}

fn read_at(file: &mut (impl Read + Seek), at: u64, n: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; n];
    file.seek(SeekFrom::Start(at))
        .and_then(|_| file.read_exact(&mut bytes))
        .map_err(|_| READ)?;
    Ok(bytes)
}

#[derive(Debug, PartialEq)]
pub(crate) enum Probe {
    Text,
    Ambiguous,
    Binary,
}

// 未知格式仅探测文件头. 不能把任意字节都能解码的单字节编码当作文本证据
pub(crate) fn probe(file: &mut (impl Read + Seek), len: u64) -> Result<Probe> {
    let sample = read_at(file, 0, len.min(8192) as usize)?;
    let more = len > sample.len() as u64;
    if sample.is_empty()
        || [
            b"%PDF-".as_slice(),
            b"PK\x03\x04",
            b"GIF87a",
            b"GIF89a",
            b"\x89PNG",
            b"\xff\xd8\xff",
            b"\x7fELF",
            b"SQLite format 3",
            b"\xd0\xcf\x11\xe0",
            b"\xff\xfe\x00\x00",
            b"\x00\x00\xfe\xff",
        ]
        .iter()
        .any(|sig| sample.starts_with(sig))
    {
        return Ok(Probe::Binary);
    }
    let (codec, skip) = detect(&sample, more, None);
    let data = &sample[skip..];
    let end = if more {
        boundary(data, codec)
    } else {
        data.len()
    };
    let Some(text) = codec.decode_without_bom_handling_and_without_replacement(&data[..end]) else {
        return Ok(Probe::Binary);
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\u{c}' | '\u{1b}'))
    {
        return Ok(Probe::Binary);
    }
    if codec == WINDOWS_1252 || (codec == GB18030 && text.chars().nth(1).is_none()) {
        return Ok(Probe::Ambiguous);
    }
    Ok(Probe::Text)
}

impl Index {
    fn new(file: &mut (impl Read + Seek), len: u64, manual: Option<Codec>) -> Result<Self> {
        let sample = read_at(file, 0, len.min(BLOCK as u64) as usize)?;
        let (codec, skip) = detect(&sample, len > sample.len() as u64, manual);
        let mut index = Self {
            codec,
            len,
            marks: vec![Mark {
                raw: skip as u64,
                ..Mark::default()
            }],
            cache: Default::default(),
        };
        if sample.len() > skip {
            let body = index.decode(0, &sample[skip..])?;
            if manual.is_none()
                && body
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\u{c}' | '\u{1b}'))
            {
                return Err(INVALID);
            }
        }
        Ok(index)
    }

    fn decode(&mut self, i: usize, data: &[u8]) -> Result<Arc<str>> {
        let mark = self.marks[i];
        let end = if mark.raw + (data.len() as u64) < self.len {
            boundary(data, self.codec)
        } else {
            data.len()
        };
        if end == 0 {
            return Err(INVALID);
        }
        let (value, _) = self.codec.decode_without_bom_handling(&data[..end]);
        let body: Arc<str> = if value.contains('\r') {
            value.replace("\r\n", "\n").replace('\r', "\n").into()
        } else {
            value.as_ref().into()
        };
        let next = Mark {
            raw: mark.raw + end as u64,
            at: mark.at + body.len(),
            lines: mark.lines + breaks(&body),
        };
        if i + 1 == self.marks.len() {
            if self.marks.len() >= 524_288 {
                return Err("文本索引已达上限");
            }
            self.marks.push(next);
        } else {
            let old = self.marks[i + 1];
            if (old.raw, old.at, old.lines) != (next.raw, next.at, next.lines) {
                return Err(READ);
            }
        }
        if self.cache.len() == 4 {
            self.cache.pop_front();
        }
        self.cache.push_back((i, body.clone()));
        Ok(body)
    }

    fn grow(&mut self, len: u64) {
        // 尾区间可能以半个字符或 CR 结束. 文件追加后从它的起点重新解码.
        if self.done() && self.marks.len() > 1 {
            self.marks.pop();
            self.cache.retain(|(i, _)| i + 1 < self.marks.len());
        }
        self.len = len;
    }

    fn done(&self) -> bool {
        self.tip().raw >= self.len
    }
    fn tip(&self) -> Mark {
        self.marks[self.marks.len() - 1]
    }
    fn containing(&self, at: usize) -> usize {
        self.marks
            .partition_point(|m| m.at <= at)
            .saturating_sub(1)
            .min(self.marks.len().saturating_sub(2))
    }
}

struct Scan<'a, R> {
    file: &'a mut R,
    index: &'a mut Index,
    cancel: &'a dyn Fn() -> bool,
}
impl<R: Read + Seek> Scan<'_, R> {
    fn block(&mut self, i: usize) -> Result<Arc<str>> {
        if (self.cancel)() {
            return Err(READ);
        }
        if let Some((_, body)) = self.index.cache.iter().find(|(k, _)| *k == i) {
            return Ok(body.clone());
        }
        let mark = self.index.marks[i];
        let n = (self.index.len - mark.raw).min(BLOCK as u64) as usize;
        if n == 0 {
            return Ok(Arc::from(""));
        }
        let data = read_at(self.file, mark.raw, n)?;
        self.index.decode(i, &data)
    }
    fn table(&mut self, ext: &str) -> Result<Arc<crate::table::Sheet>> {
        // 与原文共用解码器和索引, 超出预算仅提交已收尾的完整记录
        const LIMIT: usize = 8 * 1024 * 1024;
        let mut text = String::new();
        let mut block = 0;
        let mut more = false;
        while self.index.marks[block].raw < self.index.len {
            if text.len() >= LIMIT {
                more = true;
                break;
            }
            let body = self.block(block)?;
            let end = body.floor_char_boundary((LIMIT - text.len()).min(body.len()));
            text.push_str(&body[..end]);
            if end < body.len() {
                more = true;
                break;
            }
            block += 1;
        }
        crate::table::parse(ext, &text, more, self.cancel)
            .map(Arc::new)
            .ok_or(READ)
    }

    fn extend_to(&mut self, at: usize) -> Result<()> {
        while !self.index.done() && self.index.tip().at < at {
            self.block(self.index.marks.len() - 1)?;
        }
        Ok(())
    }
    fn line(&mut self, n: usize) -> Result<usize> {
        if n == 1 {
            return Ok(0);
        }
        if n == 0 {
            return Err("行号超出范围");
        }
        while !self.index.done() && self.index.tip().lines < n - 1 {
            self.block(self.index.marks.len() - 1)?;
        }
        let i = self
            .index
            .marks
            .partition_point(|m| m.lines < n - 1)
            .saturating_sub(1);
        let mark = self.index.marks[i];
        self.block(i)?
            .match_indices('\n')
            .nth(n - 2 - mark.lines)
            .map(|(offset, _)| mark.at + offset + 1)
            .ok_or("行号超出范围")
    }

    fn slice(
        &mut self,
        ext: &str,
        at: usize,
        bottom: bool,
        hit: Option<Range<usize>>,
    ) -> Result<Slice> {
        self.extend_to(at.saturating_add(SIDE))?;
        let target = at.min(self.index.tip().at);
        let i = self.index.containing(target.saturating_sub(SIDE));
        let mark = self.index.marks[i];
        let mut body = String::new();
        for j in i..self.index.marks.len().saturating_sub(1) {
            body.push_str(&self.block(j)?);
            if mark.at + body.len() >= target + SIDE {
                break;
            }
        }
        let center = body.floor_char_boundary(target - mark.at);
        let low = body.ceil_char_boundary(center.saturating_sub(SIDE));
        let high = body.floor_char_boundary((center + SIDE).min(body.len()));
        let before = &body[low..center];
        let after = &body[center..high];
        let mut begin = before
            .rmatch_indices('\n')
            .nth(ROWS - 1)
            .map_or(low, |(k, _)| low + k + 1);
        if begin == low
            && low > 0
            && let Some(k) = before.find('\n')
        {
            begin += k + 1;
        }
        let mut end = after
            .match_indices('\n')
            .nth(ROWS - 1)
            .map_or(high, |(k, _)| center + k + 1);
        if end == high
            && high < body.len()
            && let Some(k) = after.rfind('\n')
        {
            end = center + k + 1;
        }
        let first_line = mark.lines + breaks(&body[..begin]) + 1;
        let code = !matches!(ext, "txt" | "csv" | "tsv" | "log" | "rst");
        let mut original = Text {
            body: body[begin..end].into(),
            pages: vec![Page {
                range: 0..end - begin,
                first_line,
            }],
            runs: Vec::new(),
            rows: Vec::new(),
        };
        if code {
            original.highlight(ext);
        }
        let doc = Document(Arc::new(Content {
            label: self.index.codec.name().to_owned(),
            original,
            formatted: None,
            code,
            markdown: false,
            book: None,
        }));
        Ok(Slice {
            table: None,
            doc,
            start: mark.at + begin,
            anchor: center - begin,
            hit,
            bottom,
            last: self.index.done() && mark.at + end == self.index.tip().at,
            codec: self.index.codec,
            bytes: self.index.len,
        })
    }

    fn search(&mut self, query: &str, from: usize, backwards: bool) -> Result<Range<usize>> {
        if query.is_empty() || query.len() > 512 {
            return Err("查找内容须为 1 至 512 字节");
        }
        let matcher = regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()
            .map_err(|_| "无效的查找内容")?;
        self.extend_to(from)?;
        // 匹配起点只归属一个区间. 额外拼接下一区间开头, 以覆盖跨界的多字节命中.
        for pass in 0..2 {
            if backwards && pass == 1 {
                self.extend_to(usize::MAX)?;
            }
            let mut i = match (backwards, pass == 0) {
                (_, true) => self.index.containing(from),
                (true, false) => self.index.marks.len().saturating_sub(2),
                _ => 0,
            };
            while i < self.index.marks.len() && self.index.marks[i].raw < self.index.len {
                let offset = self.index.marks[i].at;
                let part = self.block(i)?;
                let mut text = part.to_string();
                if self.index.marks[i + 1].raw < self.index.len {
                    let next = self.block(i + 1)?;
                    text.push_str(&next[..next.floor_char_boundary(2048.min(next.len()))]);
                }
                let mut hits = matcher.find_iter(&text).filter(|m| {
                    let start = offset + m.start();
                    m.start() < part.len() && ((start < from) == (backwards == (pass == 0)))
                });
                if let Some(m) = if backwards { hits.last() } else { hits.next() } {
                    return Ok(offset + m.start()..offset + m.end());
                }
                if pass == 1
                    && ((!backwards && offset + part.len() >= from)
                        || (backwards && offset <= from))
                {
                    break;
                }
                if backwards {
                    if i == 0 {
                        break;
                    }
                    i -= 1;
                } else {
                    i += 1;
                }
            }
        }
        Err("未找到匹配内容")
    }

    fn copy(&mut self, range: Option<Range<usize>>) -> Result<String> {
        let range = if let Some(r) = range {
            r
        } else {
            self.extend_to(MAX_COPY + 1)?;
            0..self.index.tip().at
        };
        if range.len() > MAX_COPY {
            return Err("单次复制上限为 8 MiB, 请缩小选区");
        }
        let mut text = String::with_capacity(range.len());
        let mut i = self.index.containing(range.start);
        while text.len() < range.len() {
            let offset = self.index.marks[i].at;
            let body = self.block(i)?;
            let start = range.start.saturating_sub(offset);
            let end = (range.end - offset).min(body.len());
            if end <= start {
                return Err(READ);
            }
            text.push_str(body.get(start..end).ok_or(READ)?);
            i += 1;
        }
        Ok(text)
    }
}

impl Session {
    pub(crate) fn start(
        file: &mut (impl Read + Seek),
        stamp: FileStamp,
        manual: Option<Codec>,
    ) -> Result<Self> {
        let index = Index::new(file, stamp.bytes, manual)?;
        let start = stamp.bytes.saturating_sub(1024);
        let guard = read_at(file, start, (stamp.bytes - start) as usize)?;
        Ok(Self {
            stamp,
            index,
            manual,
            guard,
            table: None,
        })
    }

    pub(crate) fn request(
        &mut self,
        file: &mut (impl Read + Seek),
        stamp: FileStamp,
        ext: &str,
        action: Action,
        cancel: impl Fn() -> bool,
    ) -> Result<Update> {
        let mut note = None;
        // 原文跟随过程中不反复扫描表头. 切回表格时复核当前版本, 包括未跟随的追加
        let table = matches!(ext, "csv" | "tsv")
            && (matches!(action, Action::Table { .. } | Action::Reload { .. })
                || (self.table.is_none() && matches!(action, Action::Around(_))));
        let action = match action {
            Action::Table { at, codec } if codec != self.manual => Action::Reload { codec, at },
            Action::Table { at, .. } => Action::Around(at),
            action => action,
        };
        let action = match action {
            Action::Reload { codec, at } => {
                *self = Self::start(file, stamp, codec)?;
                Action::Around(at)
            }
            Action::Watch { .. } if self.stamp == stamp => return Ok(Update::Unchanged),
            _ if self.stamp != stamp => {
                let old = self.stamp;
                let appended = stamp.id == old.id
                    && stamp.bytes > old.bytes
                    && old.bytes >= 4
                    && read_at(file, old.bytes - self.guard.len() as u64, self.guard.len())?
                        == self.guard;
                if !appended && !matches!(action, Action::Watch { follow: true } | Action::End) {
                    return Err("文件已变化, 请重新加载");
                }
                if appended {
                    let start = stamp.bytes.saturating_sub(1024);
                    self.guard = read_at(file, start, (stamp.bytes - start) as usize)?;
                    self.index.grow(stamp.bytes);
                    self.stamp = stamp;
                } else {
                    *self = Self::start(file, stamp, self.manual)?;
                    note = Some(if old.id != stamp.id {
                        "日志已轮转"
                    } else {
                        "文件已重写"
                    });
                }
                if matches!(action, Action::Watch { follow: false }) {
                    return Ok(Update::Note("文件有新增内容"));
                }
                action
            }
            other => other,
        };
        let mut scan = Scan {
            file,
            index: &mut self.index,
            cancel: &cancel,
        };
        let mut slice = match action {
            Action::Line(n) => {
                let at = scan.line(n)?;
                scan.slice(ext, at, false, None)?
            }
            Action::Around(at) => scan.slice(ext, at, false, None)?,
            Action::End | Action::Watch { follow: true } => {
                scan.slice(ext, usize::MAX, true, None)?
            }
            Action::Search {
                query,
                from,
                backwards,
            } => {
                let hit = scan.search(&query, from, backwards)?;
                scan.slice(ext, hit.start, false, Some(hit))?
            }
            Action::Copy(range) => return scan.copy(range).map(Update::Clipboard),
            _ => return Ok(Update::Unchanged),
        };
        if table {
            if self
                .table
                .as_ref()
                .is_none_or(|(current, _)| *current != stamp)
            {
                self.table = Some((stamp, scan.table(ext)?));
            }
            slice.table = self.table.as_ref().map(|(_, sheet)| sheet.clone());
        }
        Ok(Update::Show(slice, note))
    }
}
