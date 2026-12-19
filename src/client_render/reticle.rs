//! TaCZ cuts a sight's `division` (reticle and scope mask) to the lens with a stencil. Without one,
//! the cut is made once on the model: as seen from `scope_view`, each division face is clipped to
//! the `ocular` outline and laid on the lens.

use super::bedrock_geo::{BakedFace, BakedGeoModel, rotate_bedrock_zyx_horizon, to_horizon_pos};

const STRIPS: usize = 24;

pub fn is_division(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("division") || n.contains("reticle")
}

/// The solid lens itself; `ocular_ring` is ordinary geometry.
pub fn is_lens(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("ocular") && !n.contains("ring")
}

fn subtree(model: &BakedGeoModel, root: usize, out: &mut Vec<usize>) {
    out.push(root);
    for &c in &model.bones[root].children {
        subtree(model, c, out);
    }
}

/// Convex hull (monotone chain).
fn hull(mut p: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let half = |it: &mut dyn Iterator<Item = [f32; 2]>| {
        let mut h: Vec<[f32; 2]> = Vec::new();
        for q in it {
            while h.len() >= 2 && cross(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        h
    };
    let mut out = half(&mut p.iter().copied());
    out.extend(half(&mut p.iter().rev().copied()));
    out
}

/// The x range of a convex polygon at height `y`.
fn span(poly: &[[f32; 2]], y: f32) -> Option<(f32, f32)> {
    let mut xs = (f32::INFINITY, f32::NEG_INFINITY);
    for (i, &a) in poly.iter().enumerate() {
        let b = poly[(i + 1) % poly.len()];
        if (a[1] - y) * (b[1] - y) <= 0.0 && (a[1] - b[1]).abs() > 1e-9 {
            let x = a[0] + (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]);
            xs = (xs.0.min(x), xs.1.max(x));
        }
    }
    (xs.0 < xs.1).then_some(xs)
}

/// The pieces of `face` seen through the lens `outline` (at depth `lens_z`) from `eye`.
fn cut(face: &BakedFace, eye: [f32; 3], lens_z: f32, outline: &[[f32; 2]], out: &mut Vec<BakedFace>) {
    let bounds = |k: usize| {
        outline.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |m, p| (m.0.min(p[k]), m.1.max(p[k])))
    };
    let ((left, right), (bottom, top)) = (bounds(0), bounds(1));
    let radius = (right - left).min(top - bottom) * 0.5;
    let mut c = face.corners;
    if c.iter().any(|p| (p[2] - eye[2]).abs() < 1e-4) {
        return;
    }
    // A stroke under a pixel wide comes and goes on screen: widen it to about one.
    for (near, far) in [([0, 3], [1, 2]), ([0, 1], [3, 2])] {
        let seen = |p: [f32; 3]| {
            let t = (lens_z - eye[2]) / (p[2] - eye[2]);
            [eye[0] + (p[0] - eye[0]) * t, eye[1] + (p[1] - eye[1]) * t]
        };
        let gap = |i: usize| {
            let (a, b) = (seen(c[near[i]]), seen(c[far[i]]));
            (a[0] - b[0]).hypot(a[1] - b[1])
        };
        let width = gap(0).max(gap(1));
        let least = radius * MIN_STROKE;
        if width > 0.0 && width < least {
            let grow = (least / width - 1.0) * 0.5;
            for i in 0..2 {
                let (a, b) = (c[near[i]], c[far[i]]);
                c[near[i]] = std::array::from_fn(|k| a[k] + (a[k] - b[k]) * grow);
                c[far[i]] = std::array::from_fn(|k| b[k] + (b[k] - a[k]) * grow);
            }
        }
    }
    // Each corner as the eye sees it on the lens.
    let q: [[f32; 2]; 4] = std::array::from_fn(|i| {
        let t = (lens_z - eye[2]) / (c[i][2] - eye[2]);
        std::array::from_fn(|k| eye[k] + (c[i][k] - eye[k]) * t)
    });
    // A plain one-colour sheet wider than the lens is the scope's black surround: TaCZ punches a
    // round view through it with the stencil, so only the rim is left.
    let [u0, v0, u1, v1] = face.uv;
    let width = |i: usize| (q[i][0] - q[0][0]).hypot(q[i][1] - q[0][1]);
    if (u1 - u0).abs() < 0.4 && (v1 - v0).abs() < 0.4 && width(1).min(width(3)) > radius * 2.0 {
        return;
    }
    // Work in the face's own (a, b) square, a from corner 0 to 3 and b from 0 to 1. The face is a
    // flat rectangle in space and the lens seen from the eye is a cone, so each lens edge is one
    // straight line in (a, b): exact under perspective, however the face is tilted.
    let point = |a: f32, b: f32| -> [f32; 3] {
        std::array::from_fn(|k| c[0][k] + (c[3][k] - c[0][k]) * a + (c[1][k] - c[0][k]) * b)
    };
    let n = outline.len() as f32;
    let middle: [f32; 3] = [
        outline.iter().map(|p| p[0]).sum::<f32>() / n,
        outline.iter().map(|p| p[1]).sum::<f32>() / n,
        lens_z,
    ];
    let mut region = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    for (i, &p) in outline.iter().enumerate() {
        let next = outline[(i + 1) % outline.len()];
        // The plane through the eye and this edge.
        let e = [p[0] - eye[0], p[1] - eye[1], lens_z - eye[2]];
        let f = [next[0] - eye[0], next[1] - eye[1], lens_z - eye[2]];
        let normal = [e[1] * f[2] - e[2] * f[1], e[2] * f[0] - e[0] * f[2], e[0] * f[1] - e[1] * f[0]];
        let side = |p: [f32; 3]| (0..3).map(|k| normal[k] * (p[k] - eye[k])).sum::<f32>();
        let keep = side(middle).signum();
        region = clip(&region, |q| side(point(q[0], q[1])) * keep);
    }
    let (lo, hi) = region.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |m, p| {
        (m.0.min(p[1]), m.1.max(p[1]))
    });
    // Faces are culled by winding and TaCZ draws these from both sides: turn round the ones that
    // show their backs. A face wholly inside the lens needs no strips.
    let (du, dv) = ([q[3][0] - q[0][0], q[3][1] - q[0][1]], [q[1][0] - q[0][0], q[1][1] - q[0][1]]);
    let turned = du[0] * dv[1] - du[1] * dv[0] > 0.0;
    let whole = region.len() == 4 && region.iter().flatten().all(|&v| v == 0.0 || v == 1.0);
    let strips = if whole { 1 } else { STRIPS };
    let step = (hi - lo) / strips as f32;
    for i in 0..strips {
        let (b0, b1) = (lo + step * i as f32, lo + step * (i + 1) as f32);
        let Some((a0, a1)) = span(&region, (b0 + b1) * 0.5) else {
            continue;
        };
        if b1 <= b0 || a1 <= a0 {
            continue;
        }
        // Laid on the lens along the eye's ray, a hair in front of it.
        let at = |a: f32, b: f32| {
            let p = point(a, b);
            let z = lens_z + (eye[2] - lens_z).signum() * 2e-4;
            let t = (z - eye[2]) / (p[2] - eye[2]);
            [eye[0] + (p[0] - eye[0]) * t, eye[1] + (p[1] - eye[1]) * t, z]
        };
        let (lu, lv) = (|a: f32| u0 + (u1 - u0) * a, |b: f32| v0 + (v1 - v0) * b);
        let (a0, a1) = if turned { (a1, a0) } else { (a0, a1) };
        out.push(BakedFace {
            corners: [at(a0, b0), at(a0, b1), at(a1, b1), at(a1, b0)],
            uv: [lu(a0), lv(b0), lu(a1), lv(b1)],
            dir: face.dir,
        });
    }
}

/// The part of a convex polygon where `side` (linear) is not negative.
fn clip(poly: &[[f32; 2]], side: impl Fn([f32; 2]) -> f32) -> Vec<[f32; 2]> {
    let mut out = Vec::new();
    for (i, &a) in poly.iter().enumerate() {
        let b = poly[(i + 1) % poly.len()];
        let (sa, sb) = (side(a), side(b));
        if sa >= 0.0 {
            out.push(a);
        }
        if (sa >= 0.0) != (sb >= 0.0) {
            let t = sa / (sa - sb);
            out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    out
}

/// The narrowest a reticle stroke is drawn, as a part of the lens radius.
const MIN_STROKE: f32 = 0.006;

/// A quad over a scope's glass, drawn with [`super::LENS_SPRITE`] while aiming.
pub const LENS_SHADE: &str = "lens_shade";

/// Marks a face the lens would cover: it is left out while aiming.
pub const BEHIND_LENS: &str = "behind_lens";

fn contains(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    span(poly, p[1]).is_some_and(|(l, r)| p[0] > l && p[0] < r)
}

/// TaCZ draws the sight's body only outside the lens stencil.
fn mark_covered(model: &mut BakedGeoModel, eye: [f32; 3], lenses: &[(f32, Vec<[f32; 2]>)]) {
    // A reticle's strokes sit in bones of any name under its `division`.
    let mut reticle = Vec::new();
    for (i, bone) in model.bones.iter().enumerate() {
        if is_division(&bone.name) {
            subtree(model, i, &mut reticle);
        }
    }
    for (i, bone) in model.bones.iter_mut().enumerate() {
        if reticle.contains(&i) || bone.name.to_ascii_lowercase().starts_with("ocular") {
            continue;
        }
        for face in &mut bone.faces {
            let c: [f32; 3] =
                std::array::from_fn(|k| face.corners.iter().map(|p| p[k]).sum::<f32>() / 4.0);
            let covered = lenses.iter().any(|(z, outline)| {
                // How far along the eye's ray the lens is met: below 1 the point is behind it.
                let seen = |p: [f32; 3]| -> Option<(f32, [f32; 2])> {
                    let t = (z - eye[2]) / (p[2] - eye[2]);
                    (t > 0.0).then(|| (t, std::array::from_fn(|k| eye[k] + (p[k] - eye[k]) * t)))
                };
                let n = outline.len() as f32;
                let middle: [f32; 2] =
                    std::array::from_fn(|k| outline.iter().map(|p| p[k]).sum::<f32>() / n);
                // Behind the lens and seen through it, or a cap that closes the view altogether.
                let corners: Option<Vec<[f32; 2]>> =
                    face.corners.iter().map(|&p| seen(p).map(|s| s.1)).collect();
                seen(c).is_some_and(|(t, p)| t < 1.0 && contains(outline, p))
                    || corners.is_some_and(|q| contains(&hull(q), middle))
            });
            if covered {
                face.dir = BEHIND_LENS;
            }
        }
    }
}

/// Makes the `view`th eye position (`scope_view`, `scope_view_2`, ...) the model's `scope_view`.
pub fn look_through(model: &mut BakedGeoModel, view: u8) {
    let wanted = format!("scope_view_{view}");
    let Some(chosen) = model.bones.iter().position(|b| b.name.eq_ignore_ascii_case(&wanted)) else {
        return;
    };
    for bone in &mut model.bones {
        if bone.name.eq_ignore_ascii_case("scope_view") {
            bone.name = "scope_view_1".into();
        }
    }
    model.bones[chosen].name = "scope_view".into();
}

/// Applies every bone's bind rotation to its faces: attachments never move their bones, and the
/// cuts below need to know where each face really is.
pub(crate) fn flatten(model: &mut BakedGeoModel) {
    let turns: Vec<([f32; 3], [f32; 3], Option<usize>)> = model
        .bones
        .iter()
        .map(|b| (to_horizon_pos(b.pivot), b.bind_rotation, b.parent_idx))
        .collect();
    for (i, bone) in model.bones.iter_mut().enumerate() {
        for face in &mut bone.faces {
            for corner in &mut face.corners {
                let mut at = Some(i);
                while let Some(j) = at {
                    let (pivot, deg, parent) = turns[j];
                    if deg.iter().any(|d| d.abs() > 1e-4) {
                        *corner = rotate_bedrock_zyx_horizon(*corner, pivot, deg);
                    }
                    at = parent;
                }
            }
        }
    }
    for bone in &mut model.bones {
        bone.bind_rotation = [0.0; 3];
    }
}

/// Clips every `division` of an attachment model to its lens.
pub fn clip_to_lenses(model: &mut BakedGeoModel, scope: bool) {
    flatten(model);
    let Some(eye) = model
        .bones
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case("scope_view"))
        .map(|b| to_horizon_pos(b.pivot))
    else {
        return;
    };
    // (depth, outline) of each lens as the eye sees it.
    let lenses: Vec<(f32, Vec<[f32; 2]>, bool)> = model
        .bones
        .iter()
        .filter(|b| is_lens(&b.name) && !b.faces.is_empty())
        .filter_map(|b| {
            let points = || b.faces.iter().flat_map(|f| f.corners);
            let z = points().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
            if (z - eye[2]).abs() < 1e-4 {
                return None;
            }
            let seen = points()
                .map(|p| {
                    let t = (z - eye[2]) / (p[2] - eye[2]);
                    std::array::from_fn(|k| eye[k] + (p[k] - eye[k]) * t)
                })
                .collect();
            // A combined sight's small window has no glass of its own.
            let glass = scope && !b.name.to_ascii_lowercase().contains("sight");
            Some((z, hull(seen), glass))
        })
        .filter(|(_, o, _)| o.len() >= 3)
        .collect();
    let shades: Vec<BakedFace> = lenses
        .iter()
        .filter(|l| l.2)
        .map(|(z, o, _)| {
            let bounds = |k: usize| {
                o.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |m, p| (m.0.min(p[k]), m.1.max(p[k])))
            };
            let ((l, r), (b, t)) = (bounds(0), bounds(1));
            let (x, y, half) = ((l + r) * 0.5, (b + t) * 0.5, (r - l).max(t - b) * 0.5);
            let z = z + (eye[2] - z).signum() * 4e-4;
            BakedFace {
                corners: [[x - half, y + half, z], [x - half, y - half, z], [x + half, y - half, z], [x + half, y + half, z]],
                uv: [0.0, 0.0, 16.0, 16.0],
                dir: LENS_SHADE,
            }
        })
        .collect();
    let lenses: Vec<(f32, Vec<[f32; 2]>)> = lenses.into_iter().map(|(z, o, _)| (z, o)).collect();
    mark_covered(model, eye, &lenses);

    let roots: Vec<usize> = (0..model.bones.len())
        .filter(|&i| {
            is_division(&model.bones[i].name)
                && model.bones[i].parent_idx.is_none_or(|p| !is_division(&model.bones[p].name))
        })
        .collect();
    let mut bones = Vec::new();
    for root in roots {
        subtree(model, root, &mut bones);
    }
    for i in bones {
        let faces = std::mem::take(&mut model.bones[i].faces);
        if faces.is_empty() {
            continue;
        }
        // A reticle belongs to the lens its middle is seen through.
        let count = (faces.len() * 4) as f32;
        let middle: [f32; 3] = std::array::from_fn(|k| {
            faces.iter().flat_map(|f| f.corners).map(|p| p[k]).sum::<f32>() / count
        });
        let off = |(z, o): &&(f32, Vec<[f32; 2]>)| {
            let t = (z - eye[2]) / (middle[2] - eye[2]);
            let n = o.len() as f32;
            (0..2)
                .map(|k| {
                    let centre: f32 = o.iter().map(|p| p[k]).sum::<f32>() / n;
                    (eye[k] + (middle[k] - eye[k]) * t - centre).powi(2)
                })
                .sum::<f32>()
        };
        let Some((z, outline)) = lenses.iter().min_by(|a, b| off(a).total_cmp(&off(b))) else {
            continue;
        };
        let mut out = Vec::new();
        for face in &faces {
            cut(face, eye, *z, outline, &mut out);
        }
        model.bones[i].faces = out;
    }
    if let Some(first) = model.bones.first_mut() {
        // Drawn in its own pass, over the reticle.
        first.faces.extend(shades);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mask_is_cut_to_the_lens_and_keeps_its_texels() {
        let lens = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
        // Twice as far as the lens and much larger than it.
        let face = BakedFace {
            corners: [[-8.0, 8.0, -10.0], [-8.0, -8.0, -10.0], [8.0, -8.0, -10.0], [8.0, 8.0, -10.0]],
            uv: [0.0, 0.0, 16.0, 16.0],
            dir: "south",
        };
        let mut out = Vec::new();
        cut(&face, [0.0, 0.0, 10.0], 0.0, &lens, &mut out);
        assert_eq!(out.len(), STRIPS);
        // Seen from behind it comes out the same way round.
        let back = BakedFace { corners: [face.corners[3], face.corners[2], face.corners[1], face.corners[0]], ..face.clone() };
        let mut turned = Vec::new();
        cut(&back, [0.0, 0.0, 10.0], 0.0, &lens, &mut turned);
        assert!(turned.iter().all(|f| f.corners[0][0] < f.corners[3][0]));
        for f in &out {
            assert!(f.corners.iter().all(|p| p[0].abs() <= 1.001 && p[1].abs() <= 1.001));
            // The lens sees the middle quarter of the face.
            assert!(f.uv.iter().all(|t| (5.9..=10.1).contains(t)), "{:?}", f.uv);
        }
    }
}
