//! A first guess at where the page or screen is: the bright quadrilateral that
//! stands out of a darker scene. No model -- a threshold, the largest bright region,
//! its convex hull, and the four-sided shape that wraps the hull most tightly. It is
//! a place to start the corner handles from, not an answer: a page on a pale desk
//! has nothing to find, and the caller is told how well the shape fits.

/// What [`find_bright_quad`] found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundQuad {
    /// Clockwise from the top-left, in the image's pixels.
    pub corners: [(f64, f64); 4],
    /// The share of the image the quadrilateral covers, 0 to 1.
    pub coverage: f64,
    /// How much of the quadrilateral the bright region's hull fills, 0 to 1: near 1
    /// for a real four-sided thing, lower for a blob that was merely wrapped.
    pub fit: f64,
}

/// The longest side the search works at; the image is averaged down to it.
const WORK_SIDE: usize = 320;
/// The least share of the image a region must cover to be a page.
const MIN_COVERAGE: f64 = 0.02;

/// Finds the bright four-sided region of a `width` x `height` luma image, if one
/// stands out. `None` when nothing bright covers a fiftieth of the picture or its
/// outline does not come down to four sides.
pub fn find_bright_quad(luma: &[u8], width: usize, height: usize) -> Option<FoundQuad> {
    if width < 16 || height < 16 || luma.len() < width * height {
        return None;
    }
    // Averaged down: faster, and noise and thin dark text go with it.
    let step = width.max(height).div_ceil(WORK_SIDE).max(1);
    let (w, h) = (width / step, height / step);
    let mut small = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut sum = 0u32;
            for dy in 0..step {
                let row = (y * step + dy) * width + x * step;
                sum += luma[row..row + step].iter().map(|&v| v as u32).sum::<u32>();
            }
            small[y * w + x] = (sum / (step * step) as u32) as u8;
        }
    }
    let threshold = otsu(&small)?;
    let region = largest_region(&small, w, h, threshold)?;
    if (region.len() as f64) < MIN_COVERAGE * (w * h) as f64 {
        return None;
    }
    let hull = convex_hull(&outline_points(&region, h));
    if hull.len() < 4 {
        return None;
    }
    let hull_area = area(&hull);
    let quad = wrap_in_four(hull)?;
    let quad_area = area(&quad);
    if quad_area <= 0.0 {
        return None;
    }
    let scale = step as f64;
    let mut corners = [(0.0, 0.0); 4];
    for (c, p) in corners.iter_mut().zip(&quad) {
        // A work pixel covers `step` image pixels; its middle is half a one in.
        *c = (
            ((p.0 + 0.5) * scale).clamp(0.0, width as f64),
            ((p.1 + 0.5) * scale).clamp(0.0, height as f64),
        );
    }
    Some(FoundQuad {
        corners: from_top_left(corners),
        coverage: (quad_area / (w * h) as f64).min(1.0),
        fit: (hull_area / quad_area).min(1.0),
    })
}

/// Otsu's threshold: the level that best splits the histogram in two. `None` for a
/// picture of one brightness.
fn otsu(pixels: &[u8]) -> Option<u8> {
    let mut histogram = [0u64; 256];
    for &p in pixels {
        histogram[p as usize] += 1;
    }
    let total = pixels.len() as f64;
    let sum: f64 = histogram
        .iter()
        .enumerate()
        .map(|(i, &n)| i as f64 * n as f64)
        .sum();
    let (mut below, mut sum_below, mut best, mut level) = (0.0, 0.0, 0.0, None);
    for (i, &n) in histogram.iter().enumerate() {
        below += n as f64;
        sum_below += i as f64 * n as f64;
        let above = total - below;
        if below == 0.0 || above == 0.0 {
            continue;
        }
        let gap = sum_below / below - (sum - sum_below) / above;
        let between = below * above * gap * gap;
        if between > best {
            best = between;
            level = Some(i as u8);
        }
    }
    // Two levels a few steps apart are one surface under noise, not a page.
    let level = level?;
    let (mut dark, mut bright, mut n_dark, mut n_bright) = (0.0, 0.0, 0.0, 0.0);
    for (i, &n) in histogram.iter().enumerate() {
        if i as u8 <= level {
            dark += i as f64 * n as f64;
            n_dark += n as f64;
        } else {
            bright += i as f64 * n as f64;
            n_bright += n as f64;
        }
    }
    (n_dark > 0.0 && n_bright > 0.0 && bright / n_bright - dark / n_dark >= 24.0).then_some(level)
}

/// The pixels (as indices) of the largest 4-connected region brighter than
/// `threshold`.
fn largest_region(pixels: &[u8], w: usize, h: usize, threshold: u8) -> Option<Vec<usize>> {
    let mut seen = vec![false; w * h];
    let mut best: Vec<usize> = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if seen[start] || pixels[start] <= threshold {
            continue;
        }
        let mut region = Vec::new();
        seen[start] = true;
        stack.push(start);
        while let Some(i) = stack.pop() {
            region.push(i);
            let (x, y) = (i % w, i / w);
            let mut visit = |j: usize| {
                if !seen[j] && pixels[j] > threshold {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < w {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - w);
            }
            if y + 1 < h {
                visit(i + w);
            }
        }
        if region.len() > best.len() {
            best = region;
        }
    }
    // Indices carry their row and column only with the width: keep it in each.
    (!best.is_empty()).then(|| {
        best.into_iter()
            .map(|i| (i / w) * (1 << 16) + i % w)
            .collect()
    })
}

/// Each row's leftmost and rightmost pixel: all a convex hull needs.
fn outline_points(region: &[usize], h: usize) -> Vec<(f64, f64)> {
    let mut ends: Vec<Option<(usize, usize)>> = vec![None; h];
    for &packed in region {
        let (y, x) = (packed >> 16, packed & 0xffff);
        let e = ends[y].get_or_insert((x, x));
        e.0 = e.0.min(x);
        e.1 = e.1.max(x);
    }
    let mut points = Vec::new();
    for (y, e) in ends.iter().enumerate() {
        if let Some((x0, x1)) = e {
            points.push((*x0 as f64, y as f64));
            if x1 != x0 {
                points.push((*x1 as f64, y as f64));
            }
        }
    }
    points
}

fn cross(o: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

/// Andrew's monotone chain; the hull goes clockwise on a screen (y down).
fn convex_hull(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut p = points.to_vec();
    p.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let mut hull: Vec<(f64, f64)> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let ordered: Box<dyn Iterator<Item = &(f64, f64)>> = if pass == 0 {
            Box::new(p.iter())
        } else {
            Box::new(p.iter().rev())
        };
        for &q in ordered {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], q) <= 0.0
            {
                hull.pop();
            }
            hull.push(q);
        }
        hull.pop();
    }
    hull
}

/// A polygon's area (the shoelace sum's size).
fn area(p: &[(f64, f64)]) -> f64 {
    let n = p.len();
    (0..n)
        .map(|i| p[i].0 * p[(i + 1) % n].1 - p[(i + 1) % n].0 * p[i].1)
        .sum::<f64>()
        .abs()
        / 2.0
}

/// Where the lines through `a`-`b` and `c`-`d` meet.
fn meet(a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64)) -> Option<(f64, f64)> {
    let (r, s) = ((b.0 - a.0, b.1 - a.1), (d.0 - c.0, d.1 - c.1));
    let denominator = r.0 * s.1 - r.1 * s.0;
    if denominator.abs() < 1e-9 {
        return None;
    }
    let t = ((c.0 - a.0) * s.1 - (c.1 - a.1) * s.0) / denominator;
    Some((a.0 + t * r.0, a.1 + t * r.1))
}

/// Reduces a convex polygon to the four-sided one around it that adds the least:
/// again and again the edge is dropped whose neighbours, extended until they meet,
/// add the smallest triangle. A hull's many short edges round a real corner go
/// first, and what is left has its corners where the page's are.
fn wrap_in_four(mut p: Vec<(f64, f64)>) -> Option<Vec<(f64, f64)>> {
    while p.len() > 4 {
        let n = p.len();
        let mut best: Option<(f64, usize, (f64, f64))> = None;
        for i in 0..n {
            // Dropping the edge from p[i] to p[i + 1].
            let (before, a, b, after) = (p[(i + n - 1) % n], p[i], p[(i + 1) % n], p[(i + 2) % n]);
            let Some(apex) = meet(before, a, after, b) else {
                continue;
            };
            // The neighbours must close in beyond the edge, not behind it.
            if cross(a, b, apex) * cross(a, b, before) >= 0.0 {
                continue;
            }
            let added = cross(a, apex, b).abs() / 2.0;
            if best.is_none_or(|(least, _, _)| added < least) {
                best = Some((added, i, apex));
            }
        }
        let (_, i, apex) = best?;
        let n = p.len();
        p[i] = apex;
        p.remove((i + 1) % n);
    }
    (p.len() == 4).then_some(p)
}

/// The same corners, in order, starting from the one nearest the top-left.
fn from_top_left(mut corners: [(f64, f64); 4]) -> [(f64, f64); 4] {
    let first = (0..4)
        .min_by(|&a, &b| (corners[a].0 + corners[a].1).total_cmp(&(corners[b].0 + corners[b].1)))
        .unwrap_or(0);
    corners.rotate_left(first);
    // Clockwise on a screen: a left turn in mathematics' sense is a right one here.
    if cross(corners[0], corners[1], corners[2]) < 0.0 {
        corners.swap(1, 3);
    }
    corners
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dark scene with a bright quadrilateral in it, lines of "text" across the
    /// page and some noise everywhere.
    fn scene(w: usize, h: usize, quad: [(f64, f64); 4], paper: u8, desk: u8) -> Vec<u8> {
        let inside =
            |x: f64, y: f64| (0..4).all(|i| cross(quad[i], quad[(i + 1) % 4], (x, y)) >= 0.0);
        let mut seed = 12345u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            ((seed >> 24) % 13) as i32 - 6
        };
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f64, (i / w) as f64);
                let base = if inside(x, y) {
                    // A dark line of text every twelfth row, three rows thick.
                    if (i / w) % 12 < 3 && (i % w) % 9 < 6 {
                        paper as i32 - 120
                    } else {
                        paper as i32
                    }
                } else {
                    desk as i32
                };
                (base + noise()).clamp(0, 255) as u8
            })
            .collect()
    }

    fn close(found: &FoundQuad, quad: [(f64, f64); 4], within: f64) {
        for (f, q) in found.corners.iter().zip(quad) {
            let d = ((f.0 - q.0).powi(2) + (f.1 - q.1).powi(2)).sqrt();
            assert!(d <= within, "{:?} against {quad:?}", found.corners);
        }
    }

    #[test]
    fn a_page_at_an_angle_in_a_dark_scene_is_found_by_its_corners() {
        let quad = [
            (210.0, 205.0),
            (585.0, 160.0),
            (550.0, 640.0),
            (205.0, 540.0),
        ];
        let found = find_bright_quad(&scene(800, 800, quad, 235, 60), 800, 800).unwrap();
        close(&found, quad, 8.0);
        assert!(found.fit > 0.95, "{found:?}");
        assert!((found.coverage - 0.23).abs() < 0.03, "{found:?}");
    }

    #[test]
    fn a_small_screen_in_a_wide_shot_is_found_too() {
        let quad = [
            (900.0, 300.0),
            (1180.0, 320.0),
            (1170.0, 500.0),
            (905.0, 470.0),
        ];
        let found = find_bright_quad(&scene(1920, 1080, quad, 220, 40), 1920, 1080).unwrap();
        close(&found, quad, 14.0);
        assert!(found.coverage < 0.04, "{found:?}");
    }

    #[test]
    fn nothing_is_found_where_nothing_stands_out() {
        // One surface under noise.
        let outside = [(-9.0, -9.0), (-8.0, -9.0), (-8.0, -8.0), (-9.0, -8.0)];
        let flat = scene(640, 480, outside, 200, 200);
        assert_eq!(find_bright_quad(&flat, 640, 480), None);
        // A speck.
        let speck = [
            (300.0, 200.0),
            (320.0, 200.0),
            (320.0, 215.0),
            (300.0, 215.0),
        ];
        assert_eq!(
            find_bright_quad(&scene(640, 480, speck, 230, 50), 640, 480),
            None
        );
    }

    #[test]
    fn a_round_thing_is_wrapped_but_fits_badly() {
        let (w, h) = (400usize, 400usize);
        let disc: Vec<u8> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f64 - 200.0, (i / w) as f64 - 200.0);
                if x * x + y * y < 120.0 * 120.0 {
                    230
                } else {
                    40
                }
            })
            .collect();
        let found = find_bright_quad(&disc, w, h).unwrap();
        assert!(found.fit < 0.85, "{found:?}");
    }

    #[test]
    fn the_corners_start_at_the_top_left_and_go_clockwise() {
        let c = from_top_left([(90.0, 10.0), (95.0, 80.0), (12.0, 85.0), (10.0, 12.0)]);
        assert_eq!(c, [(10.0, 12.0), (90.0, 10.0), (95.0, 80.0), (12.0, 85.0)]);
        // Given anticlockwise, they are turned round.
        let c = from_top_left([(10.0, 12.0), (12.0, 85.0), (95.0, 80.0), (90.0, 10.0)]);
        assert_eq!(c, [(10.0, 12.0), (90.0, 10.0), (95.0, 80.0), (12.0, 85.0)]);
    }
}
