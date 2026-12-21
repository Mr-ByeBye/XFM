//! Fragmented MP4 can have an empty movie header. Walk box headers only, skipping mdat.
use super::*;
use std::collections::HashMap;

fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let (tag, n, h) = IsobmffDemuxer::read_box_header(data, 0).ok()?;
        let (box_data, rest) = data.split_at_checked(n)?;
        data = rest;
        Some((tag, box_data.get(h..)?))
    })
}
fn child<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find_map(|(k, v)| (&k == tag).then_some(v))
}
fn num(data: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(i..i + 4)?.try_into().ok()?))
}
#[derive(Default)]
struct Clock {
    scale: u32,
    default: u32,
    end: u64,
    frames: u64,
}

fn run(data: &[u8], fallback: u32) -> Option<(u64, u64)> {
    let flags = num(data, 0)?;
    let count = num(data, 4)? as usize;
    let head = 8 + 4 * (flags & 5).count_ones() as usize;
    let stride = 4 * (flags & 0xf00).count_ones() as usize;
    let body = data.get(head..head.checked_add(count.checked_mul(stride)?)?)?;
    let ticks = if flags & 0x100 != 0 {
        body.chunks_exact(stride)
            .try_fold(0u64, |n, x| n.checked_add(num(x, 0)? as u64))?
    } else {
        (fallback as u64).checked_mul(count as u64)?
    };
    (ticks != 0 || count == 0).then_some((ticks, count as u64))
}

pub(super) fn duration(file: &[u8], moov: &[u8], report: &mut MediaReport) -> Option<f64> {
    let mut clocks = HashMap::new();
    for (_, track) in boxes(moov).filter(|(k, _)| k == b"trak") {
        let mut ctx = TrackCtx::default();
        IsobmffDemuxer::parse_tkhd(child(track, b"tkhd")?, &mut ctx);
        IsobmffDemuxer::parse_mdhd(child(child(track, b"mdia")?, b"mdhd")?, &mut ctx);
        if ctx.timescale > 0 {
            clocks.insert(
                ctx.stream_id,
                Clock {
                    scale: ctx.timescale,
                    ..Default::default()
                },
            );
        }
    }
    for (_, trex) in boxes(child(moov, b"mvex")?).filter(|(k, _)| k == b"trex") {
        if let Some(c) = clocks.get_mut(&num(trex, 4)?) {
            c.default = num(trex, 12)?;
        }
    }
    for (_, moof) in boxes(file).filter(|(k, _)| k == b"moof") {
        for (_, traf) in boxes(moof).filter(|(k, _)| k == b"traf") {
            let h = child(traf, b"tfhd")?;
            let flags = num(h, 0)?;
            let Some(clock) = clocks.get_mut(&num(h, 4)?) else {
                continue;
            };
            let fallback = if flags & 8 != 0 {
                num(h, 8 + 8 * (flags & 1) as usize + ((flags & 2) * 2) as usize)?
            } else {
                clock.default
            };
            let mut end = match child(traf, b"tfdt") {
                Some(v) if v.first() == Some(&1) => {
                    u64::from_be_bytes(v.get(4..12)?.try_into().ok()?)
                }
                Some(v) => num(v, 4)? as u64,
                None => clock.end,
            };
            for (_, trun) in boxes(traf).filter(|(k, _)| k == b"trun") {
                let (delta, count) = run(trun, fallback)?;
                end = end.checked_add(delta)?;
                clock.frames = clock.frames.checked_add(count)?;
            }
            clock.end = clock.end.max(end);
        }
    }
    let mut total = 0f64;
    for (id, c) in clocks {
        if c.frames == 0 || c.end == 0 {
            continue;
        }
        let ms = c.end as f64 * 1000. / c.scale as f64;
        total = total.max(ms);
        if let Some(track) = report.videos.iter_mut().find(|v| v.stream_id == id) {
            track.duration_ms = Some(ms);
            track.frame_count = Some(c.frames);
            track.frame_rate.get_or_insert(c.frames as f64 * 1000. / ms);
        }
        if let Some(a) = report.audios.iter_mut().find(|v| v.stream_id == id) {
            a.duration_ms = Some(ms);
        }
    }
    (total > 0.).then_some(total)
}

#[test]
fn sample_durations_and_truncation() {
    assert_eq!(run(&[0, 0, 0, 0, 0, 0, 0, 2], 25), Some((50, 2)));
    let x = [0, 0, 1, 0, 0, 0, 0, 2, 0, 0, 0, 12, 0, 0, 0, 13];
    assert_eq!(run(&x, 0), Some((25, 2)));
    assert!(run(&x[..15], 10).is_none());
}
