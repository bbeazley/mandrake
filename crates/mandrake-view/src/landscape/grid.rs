use super::{OverlayMode, PixelRect, ShadeOverlay};

const BUCKET_SHIFT: u32 = 6;
pub(super) const MERGE_SLACK: u64 = 96;
const MERGE_ROWS: u32 = 4;

#[derive(Clone, Debug, Default)]
pub struct OverlayGrid {
    rects: Vec<Option<PixelRect>>,
    columns: u32,
    starts: Vec<u32>,
    members: Vec<u32>,
    pub(super) has_lighten: bool,
}

impl OverlayGrid {
    fn buckets(rect: &PixelRect) -> (std::ops::RangeInclusive<u32>, std::ops::RangeInclusive<u32>) {
        (
            rect.x >> BUCKET_SHIFT..=(rect.x + rect.width - 1) >> BUCKET_SHIFT,
            rect.y >> BUCKET_SHIFT..=(rect.y + rect.height - 1) >> BUCKET_SHIFT,
        )
    }

    pub fn build<'a>(
        &mut self,
        overlays: impl ExactSizeIterator<Item = ShadeOverlay<'a>>,
        map_w: u32,
        map_h: u32,
    ) {
        self.build_clipped(overlays, map_w, map_h, None);
    }

    pub(super) fn build_clipped<'a>(
        &mut self,
        overlays: impl ExactSizeIterator<Item = ShadeOverlay<'a>>,
        map_w: u32,
        map_h: u32,
        clip: Option<PixelRect>,
    ) {
        self.rects.clear();
        self.rects.reserve(overlays.len());
        self.has_lighten = false;
        let mut active = 0usize;
        for o in overlays {
            if o.mode != OverlayMode::Min && o.intensity == 0 {
                self.rects.push(None);
                continue;
            }
            let rect = o
                .pixel_rect(map_w, map_h)
                .filter(|r| clip.is_none_or(|c| r.intersects(&c)));
            if rect.is_some() {
                active += 1;
                if o.mode.drawn_last() {
                    self.has_lighten = true;
                }
            }
            self.rects.push(rect);
        }
        self.columns = (map_w >> BUCKET_SHIFT) + 1;
        let columns = self.columns;
        let count = (columns * ((map_h >> BUCKET_SHIFT) + 1)) as usize;
        self.starts.clear();
        self.starts.resize(count + 2, 0);
        if active == 0 {
            self.members.clear();
            return;
        }
        for rect in self.rects.iter().flatten() {
            let (xs, ys) = Self::buckets(rect);
            for by in ys {
                for bx in xs.clone() {
                    self.starts[(by * columns + bx) as usize + 2] += 1;
                }
            }
        }
        for b in 1..self.starts.len() {
            self.starts[b] += self.starts[b - 1];
        }
        self.members.clear();
        self.members.resize(self.starts[count + 1] as usize, 0);
        for (i, rect) in self.rects.iter().enumerate() {
            let Some(rect) = rect else { continue };
            let (xs, ys) = Self::buckets(rect);
            for by in ys {
                for bx in xs.clone() {
                    let at = &mut self.starts[(by * columns + bx) as usize + 1];
                    self.members[*at as usize] = i as u32;
                    *at += 1;
                }
            }
        }
    }

    pub(super) fn find_hits(&self, rect: &PixelRect, hits: &mut Vec<u32>) {
        hits.clear();
        if rect.width == 0 || rect.height == 0 || self.members.is_empty() {
            return;
        }
        let (xs, ys) = Self::buckets(rect);
        let several = xs.start() != xs.end() || ys.start() != ys.end();
        for by in ys {
            for bx in xs.clone() {
                let b = (by * self.columns + bx) as usize;
                let (from, to) = (self.starts[b] as usize, self.starts[b + 1] as usize);
                let rects = &self.rects;
                hits.extend(
                    self.members[from..to]
                        .iter()
                        .filter(|&&i| rects[i as usize].is_some_and(|r| r.intersects(rect))),
                );
            }
        }
        if several {
            hits.sort_unstable();
            hits.dedup();
        }
    }
}

pub(super) fn bounding_rect(rects: &[PixelRect]) -> Option<PixelRect> {
    let first = *rects.first()?;
    let mut x0 = first.x;
    let mut y0 = first.y;
    let mut x1 = first.x + first.width;
    let mut y1 = first.y + first.height;
    for r in &rects[1..] {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x + r.width);
        y1 = y1.max(r.y + r.height);
    }
    Some(PixelRect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    })
}

pub(super) fn merge_overlapping_rects(rects: &mut Vec<PixelRect>) {
    rects.retain(|r| r.width != 0 && r.height != 0);
    rects.sort_unstable_by_key(|r| (r.y, r.x, r.width, r.height));
    let area = |r: &PixelRect| u64::from(r.width) * u64::from(r.height);
    let mut kept = 0;
    for i in 0..rects.len() {
        if rects[i].width == 0 {
            continue;
        }
        let mut a = rects[i];
        for b in &mut rects[i + 1..] {
            if b.y >= a.y + a.height + MERGE_ROWS {
                break;
            }
            if b.width == 0 {
                continue;
            }
            let (x, x1) = (a.x.min(b.x), (a.x + a.width).max(b.x + b.width));
            let both = PixelRect {
                x,
                y: a.y,
                width: x1 - x,
                height: (a.y + a.height).max(b.y + b.height) - a.y,
            };
            if area(&both) <= area(&a) + area(b) + MERGE_SLACK {
                a = both;
                b.width = 0;
            }
        }
        rects[kept] = a;
        kept += 1;
    }
    rects.truncate(kept);
}

#[derive(Clone, Debug, Default)]
pub struct OverlayDiffScratch {
    unmatched: Vec<bool>,
    by_place: Vec<(i32, i32, usize)>,
}

pub fn changed_overlay_rects(
    old: &[ShadeOverlay<'_>],
    new: &[ShadeOverlay<'_>],
    map_w: u32,
    map_h: u32,
) -> Vec<PixelRect> {
    let mut scratch = OverlayDiffScratch::default();
    let mut dirty = Vec::new();
    changed_overlay_rects_into(old, new, map_w, map_h, &mut scratch, &mut dirty);
    dirty.sort_by_key(|r| (r.y, r.x, r.width, r.height));
    dirty.dedup();
    dirty
}

pub fn changed_overlay_rects_into(
    old: &[ShadeOverlay<'_>],
    new: &[ShadeOverlay<'_>],
    map_w: u32,
    map_h: u32,
    scratch: &mut OverlayDiffScratch,
    dirty: &mut Vec<PixelRect>,
) {
    let same = |(a, b): &(&ShadeOverlay<'_>, &ShadeOverlay<'_>)| a == b;
    let head = old.iter().zip(new).take_while(same).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(same)
        .count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);

    if old.is_empty() {
        dirty.extend(new.iter().filter_map(|o| o.pixel_rect(map_w, map_h)));
        return;
    }
    if new.is_empty() {
        dirty.extend(old.iter().filter_map(|o| o.pixel_rect(map_w, map_h)));
        return;
    }

    let base = dirty.len();
    scratch.unmatched.clear();
    scratch.unmatched.resize(new.len(), true);
    scratch.by_place.clear();
    scratch
        .by_place
        .extend(new.iter().enumerate().map(|(i, o)| (o.x, o.y, i)));
    scratch.by_place.sort_unstable();
    let by_place = &scratch.by_place;
    let unmatched = &mut scratch.unmatched;
    let mut next = 0;
    let mut in_order = true;
    for o in old {
        let found = if next < new.len() && unmatched[next] && new[next] == *o {
            Some(next)
        } else {
            let from = by_place.partition_point(|&(x, y, _)| (x, y) < (o.x, o.y));
            let here = &by_place[from..];
            let here = &here[..here.partition_point(|&(x, y, _)| (x, y) == (o.x, o.y))];
            let ahead = here.partition_point(|&(_, _, i)| i < next);
            here[ahead..]
                .iter()
                .chain(&here[..ahead])
                .map(|&(_, _, i)| i)
                .find(|&i| unmatched[i] && new[i] == *o)
        };
        match found {
            Some(i) => {
                unmatched[i] = false;
                in_order &= i >= next;
                next = i + 1;
            }
            None => dirty.extend(o.pixel_rect(map_w, map_h)),
        }
    }
    if in_order {
        dirty.extend(
            new.iter()
                .zip(unmatched.iter())
                .filter(|&(_, &came)| came)
                .filter_map(|(o, _)| o.pixel_rect(map_w, map_h)),
        );
    } else {
        dirty.truncate(base);
        dirty.extend(
            old.iter()
                .chain(new)
                .filter_map(|o| o.pixel_rect(map_w, map_h)),
        );
    }
}
