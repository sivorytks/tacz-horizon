//! Bedrock Geometry (`.geo.json`) parser supporting both `1.10.0` (legacy) and `1.12.0+`
//! formats, plus UV-mapped quad baking for Horizon's `BlockEntityDrawContext`.

use std::collections::HashMap;

use serde_json::Value;

use crate::gunpack::jsonc::from_jsonc_str;

/// A parsed Bedrock geometry model.
#[derive(Clone, Debug, PartialEq)]
pub struct BedrockGeoModel {
    pub identifier: String,
    pub texture_width: f32,
    pub texture_height: f32,
    pub bones: Vec<BedrockBone>,
}

/// One bone in a Bedrock model hierarchy.
#[derive(Clone, Debug, PartialEq)]
pub struct BedrockBone {
    pub name: String,
    pub parent: Option<String>,
    pub pivot: [f32; 3],
    pub rotation: [f32; 3],
    pub cubes: Vec<BedrockCube>,
}

/// UV specification for a single face in per-face UV mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FaceUv {
    pub uv: [f32; 2],
    pub uv_size: [f32; 2],
}

/// Per-face UV map (`north`, `south`, `east`, `west`, `up`, `down`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BedrockPerFaceUv {
    pub north: Option<FaceUv>,
    pub south: Option<FaceUv>,
    pub east: Option<FaceUv>,
    pub west: Option<FaceUv>,
    pub up: Option<FaceUv>,
    pub down: Option<FaceUv>,
}

/// Cube UV mapping: either box-projection `[u, v]` or per-face UV rectangles.
#[derive(Clone, Debug, PartialEq)]
pub enum BedrockUv {
    Box([f32; 2]),
    PerFace(BedrockPerFaceUv),
}

/// One cube inside a [`BedrockBone`].
#[derive(Clone, Debug, PartialEq)]
pub struct BedrockCube {
    pub origin: [f32; 3],
    pub size: [f32; 3],
    pub pivot: Option<[f32; 3]>,
    pub rotation: Option<[f32; 3]>,
    pub inflate: f32,
    pub mirror: bool,
    pub uv: BedrockUv,
}

/// A baked 3D quad in Horizon right-handed block coordinates with sprite-texel UVs.
#[derive(Clone, Debug, PartialEq)]
pub struct BakedFace {
    /// 4 corners in Horizon right-handed block coordinates (top_left, bottom_left, bottom_right, top_right).
    pub corners: [[f32; 3]; 4],
    /// `[u0, v0, u1, v1]` in Horizon's `0.0..=16.0` sprite-texel units for `BlockEntityDrawContext::quad`.
    pub uv: [f32; 4],
    /// Cube face this quad belongs to (`north`/`south`/`east`/`west`/`up`/`down`).
    pub dir: &'static str,
}

/// A baked bone ready for recursive traversal in [`super::first_person`].
#[derive(Clone, Debug, PartialEq)]
pub struct BakedBone {
    pub name: String,
    pub parent_idx: Option<usize>,
    pub pivot: [f32; 3],
    pub bind_rotation: [f32; 3],
    pub faces: Vec<BakedFace>,
    pub children: Vec<usize>,
}

/// Baked Bedrock model with UV-mapped faces and optional view transforms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BakedGeoModel {
    pub identifier: String,
    pub bones: Vec<BakedBone>,
    pub root_bones: Vec<usize>,
    /// `(horizon_pivot_blocks, bedrock_rotation_deg)` for `idle_view`.
    pub idle_view: Option<([f32; 3], [f32; 3])>,
    /// `(horizon_pivot_blocks, bedrock_rotation_deg)` for `iron_view`.
    pub iron_view: Option<([f32; 3], [f32; 3])>,
}

/// Converts Bedrock texel coordinates (`+X` left, `+Y` up, `+Z` back, 16 texels = 1 block)
/// into Horizon right-handed block coordinates (`+X` right, `+Y` up, `+Z` back).
pub fn to_horizon_pos(bedrock_texels: [f32; 3]) -> [f32; 3] {
    [
        -bedrock_texels[0] / 16.0,
        bedrock_texels[1] / 16.0,
        bedrock_texels[2] / 16.0,
    ]
}

/// Applies intrinsic Bedrock Z-Y-X rotation (`deg`) about `pivot` in Horizon's right-handed space:
/// `M = Rz(+rz) * Ry(-ry) * Rx(-rx)`.
pub fn rotate_bedrock_zyx_horizon(p: [f32; 3], pivot: [f32; 3], deg: [f32; 3]) -> [f32; 3] {
    let mut x = p[0] - pivot[0];
    let mut y = p[1] - pivot[1];
    let mut z = p[2] - pivot[2];

    let rx = (-deg[0]).to_radians();
    let ry = (-deg[1]).to_radians();
    let rz = deg[2].to_radians();

    if rx != 0.0 {
        let (s, c) = rx.sin_cos();
        let ny = y * c - z * s;
        let nz = y * s + z * c;
        y = ny;
        z = nz;
    }
    if ry != 0.0 {
        let (s, c) = ry.sin_cos();
        let nx = x * c + z * s;
        let nz = -x * s + z * c;
        x = nx;
        z = nz;
    }
    if rz != 0.0 {
        let (s, c) = rz.sin_cos();
        let nx = x * c - y * s;
        let ny = x * s + y * c;
        x = nx;
        y = ny;
    }

    [x + pivot[0], y + pivot[1], z + pivot[2]]
}

fn as_vec3(v: Option<&Value>, default: [f32; 3]) -> [f32; 3] {
    let Some(arr) = v.and_then(|x| x.as_array()) else {
        return default;
    };
    if arr.len() < 3 {
        return default;
    }
    [
        arr[0].as_f64().unwrap_or(default[0] as f64) as f32,
        arr[1].as_f64().unwrap_or(default[1] as f64) as f32,
        arr[2].as_f64().unwrap_or(default[2] as f64) as f32,
    ]
}

fn as_vec2(v: Option<&Value>, default: [f32; 2]) -> [f32; 2] {
    let Some(arr) = v.and_then(|x| x.as_array()) else {
        return default;
    };
    if arr.len() < 2 {
        return default;
    }
    [
        arr[0].as_f64().unwrap_or(default[0] as f64) as f32,
        arr[1].as_f64().unwrap_or(default[1] as f64) as f32,
    ]
}

fn parse_face_uv(v: Option<&Value>) -> Option<FaceUv> {
    let obj = v?.as_object()?;
    let uv = as_vec2(obj.get("uv"), [0.0, 0.0]);
    let uv_size = as_vec2(obj.get("uv_size"), [0.0, 0.0]);
    Some(FaceUv { uv, uv_size })
}

fn parse_cube(v: &Value, bone_mirror: bool) -> BedrockCube {
    let origin = as_vec3(v.get("origin"), [0.0; 3]);
    let size = as_vec3(v.get("size"), [0.0; 3]);
    let pivot = v.get("pivot").map(|p| as_vec3(Some(p), [0.0; 3]));
    let rotation = v.get("rotation").map(|r| as_vec3(Some(r), [0.0; 3]));
    let inflate = v.get("inflate").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
    let mirror = v
        .get("mirror")
        .and_then(|x| x.as_bool())
        .unwrap_or(bone_mirror);

    let uv = match v.get("uv") {
        Some(uv_val) if uv_val.is_array() => BedrockUv::Box(as_vec2(Some(uv_val), [0.0, 0.0])),
        Some(uv_val) if uv_val.is_object() => BedrockUv::PerFace(BedrockPerFaceUv {
            north: parse_face_uv(uv_val.get("north")),
            south: parse_face_uv(uv_val.get("south")),
            east: parse_face_uv(uv_val.get("east")),
            west: parse_face_uv(uv_val.get("west")),
            up: parse_face_uv(uv_val.get("up")),
            down: parse_face_uv(uv_val.get("down")),
        }),
        _ => BedrockUv::Box([0.0, 0.0]),
    };

    BedrockCube {
        origin,
        size,
        pivot,
        rotation,
        inflate,
        mirror,
        uv,
    }
}

fn parse_bones(bones_val: Option<&Value>) -> Vec<BedrockBone> {
    let Some(arr) = bones_val.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|b| {
            let name = b.get("name")?.as_str()?.to_owned();
            let parent = b.get("parent").and_then(|p| p.as_str()).map(str::to_owned);
            let pivot = as_vec3(b.get("pivot"), [0.0; 3]);
            let rotation = as_vec3(b.get("rotation"), [0.0; 3]);
            let bone_mirror = b.get("mirror").and_then(|m| m.as_bool()).unwrap_or(false);
            let cubes = b
                .get("cubes")
                .and_then(|c| c.as_array())
                .map(|list| list.iter().map(|c| parse_cube(c, bone_mirror)).collect())
                .unwrap_or_default();
            Some(BedrockBone {
                name,
                parent,
                pivot,
                rotation,
                cubes,
            })
        })
        .collect()
}

/// Parses a Bedrock `.geo.json` file (both `1.10.0` legacy and `1.12.0+` `minecraft:geometry`).
pub fn parse_bedrock_geo(json_text: &str) -> Result<BedrockGeoModel, String> {
    let root: Value = from_jsonc_str(json_text).map_err(|e| format!("geo json: {e}"))?;

    // 1.12.0+ format
    if let Some(geom_arr) = root.get("minecraft:geometry").and_then(|v| v.as_array())
        && let Some(first) = geom_arr.first()
    {
        let desc = first.get("description");
        let identifier = desc
            .and_then(|d| d.get("identifier"))
            .and_then(|s| s.as_str())
            .unwrap_or("geometry.unknown")
            .to_owned();
        let texture_width = desc
            .and_then(|d| d.get("texture_width"))
            .and_then(|n| n.as_f64())
            .unwrap_or(64.0) as f32;
        let texture_height = desc
            .and_then(|d| d.get("texture_height"))
            .and_then(|n| n.as_f64())
            .unwrap_or(64.0) as f32;
        let bones = parse_bones(first.get("bones"));
        return Ok(BedrockGeoModel {
            identifier,
            texture_width: texture_width.max(1.0),
            texture_height: texture_height.max(1.0),
            bones,
        });
    }

    // 1.10.0 legacy format: top-level key starting with "geometry."
    if let Some(obj) = root.as_object()
        && let Some((key, geom)) = obj.iter().find(|(k, _)| k.starts_with("geometry."))
    {
        let texture_width = geom
            .get("texturewidth")
            .and_then(|n| n.as_f64())
            .unwrap_or(64.0) as f32;
        let texture_height = geom
            .get("textureheight")
            .and_then(|n| n.as_f64())
            .unwrap_or(64.0) as f32;
        let bones = parse_bones(geom.get("bones"));
        return Ok(BedrockGeoModel {
            identifier: key.clone(),
            texture_width: texture_width.max(1.0),
            texture_height: texture_height.max(1.0),
            bones,
        });
    }

    Err("unrecognized Bedrock geometry format".to_owned())
}

pub fn compute_face_uv(
    uv_spec: &BedrockUv,
    face_name: &str,
    size: [f32; 3],
    mirror: bool,
    tex_w: f32,
    tex_h: f32,
) -> Option<[f32; 4]> {
    let scale_uv = |u: f32, v: f32, uw: f32, vh: f32| -> [f32; 4] {
        [
            u / tex_w * 16.0,
            v / tex_h * 16.0,
            (u + uw) / tex_w * 16.0,
            (v + vh) / tex_h * 16.0,
        ]
    };

    match uv_spec {
        BedrockUv::PerFace(pf) => {
            let fuv = match face_name {
                "north" => pf.north,
                "south" => pf.south,
                "east" => pf.east,
                "west" => pf.west,
                "up" => pf.up,
                "down" => pf.down,
                _ => None,
            }?;
            if fuv.uv_size[0].abs() < 1e-5 || fuv.uv_size[1].abs() < 1e-5 {
                return None;
            }
            Some(scale_uv(
                fuv.uv[0],
                fuv.uv[1],
                fuv.uv_size[0],
                fuv.uv_size[1],
            ))
        }
        BedrockUv::Box([u, v]) => {
            let (fw, fh, fd) = (size[0].abs(), size[1].abs(), size[2].abs());
            let (u0, v0, uw, vh) = match face_name {
                "up" => (u + fd, *v, fw, fd),
                "down" => (u + fd + fw, v + fd, fw, -fd),
                "west" => {
                    if mirror {
                        (u + fd + fw, v + fd, fd, fh)
                    } else {
                        (*u, v + fd, fd, fh)
                    }
                }
                "north" => (u + fd, v + fd, fw, fh),
                "east" => {
                    if mirror {
                        (*u, v + fd, fd, fh)
                    } else {
                        (u + fd + fw, v + fd, fd, fh)
                    }
                }
                "south" => (u + fd + fw + fd, v + fd, fw, fh),
                _ => return None,
            };
            if uw.abs() < 1e-5 || vh.abs() < 1e-5 {
                return None;
            }
            let mut rect = scale_uv(u0, v0, uw, vh);
            if mirror {
                rect.swap(0, 2);
            }
            Some(rect)
        }
    }
}

/// Bakes a [`BedrockGeoModel`] into bone-local UV-mapped quads in Horizon block coordinates.
pub fn bake_model(model: &BedrockGeoModel) -> BakedGeoModel {
    let mut name_to_idx = HashMap::new();
    for (i, b) in model.bones.iter().enumerate() {
        name_to_idx.insert(b.name.clone(), i);
    }

    let mut idle_view = None;
    let mut iron_view = None;
    let mut bones = Vec::with_capacity(model.bones.len());

    for bone in &model.bones {
        if bone.name.eq_ignore_ascii_case("idle_view") {
            idle_view = Some((to_horizon_pos(bone.pivot), bone.rotation));
        } else if bone.name.eq_ignore_ascii_case("iron_view") {
            iron_view = Some((to_horizon_pos(bone.pivot), bone.rotation));
        }

        let is_left_hand = bone.name.eq_ignore_ascii_case("lefthand_pos");
        let is_right_hand = bone.name.eq_ignore_ascii_case("righthand_pos");

        let mut faces = Vec::new();
        for (cube_idx, cube) in bone.cubes.iter().enumerate() {
            let [ox, oy, oz] = cube.origin;
            let [w, h, d] = cube.size;
            let inf = cube.inflate;
            let (x0, y0, z0) = (ox - inf, oy - inf, oz - inf);
            let (x1, y1, z1) = (ox + w + inf, oy + h + inf, oz + d + inf);

            let mut corners = [
                to_horizon_pos([x0, y0, z0]), // 0: min
                to_horizon_pos([x1, y0, z0]), // 1
                to_horizon_pos([x1, y1, z0]), // 2
                to_horizon_pos([x0, y1, z0]), // 3
                to_horizon_pos([x0, y0, z1]), // 4
                to_horizon_pos([x1, y0, z1]), // 5
                to_horizon_pos([x1, y1, z1]), // 6: max
                to_horizon_pos([x0, y1, z1]), // 7
            ];
            if let (Some(cpiv), Some(crot)) = (cube.pivot, cube.rotation) {
                let piv_h = to_horizon_pos(cpiv);
                for p in &mut corners {
                    *p = rotate_bedrock_zyx_horizon(*p, piv_h, crot);
                }
            }

            // 6 faces in CCW outward winding for Horizon's right-handed frame (+X right, +Y up, +Z back):
            // [top_left, bottom_left, bottom_right, top_right] so (c[1]-c[0]) x (c[2]-c[0]) points outward.
            let face_defs: [(&'static str, [usize; 4]); 6] = [
                ("north", [3, 0, 1, 2]),
                ("south", [6, 5, 4, 7]),
                ("east", [2, 1, 5, 6]),
                ("west", [7, 4, 0, 3]),
                ("up", [2, 6, 7, 3]),
                ("down", [5, 1, 0, 4]),
            ];

            for (face_name, idxs) in face_defs {
                let uv = if is_left_hand || is_right_hand {
                    // Standard 64x64 Minecraft wide player skin arm UVs (4x12x4).
                    // TaCZ hand animations rotate arms by ~180° around Z so Y_max sits at the grip
                    // and Y_min extends toward the shoulder, so we flip V (and swap up/down) so the
                    // bare fist grips the weapon and the sleeve runs back toward the camera.
                    let arm_uv = if is_left_hand {
                        BedrockUv::Box([32.0, 48.0])
                    } else {
                        BedrockUv::Box([40.0, 16.0])
                    };
                    let mapped_face = match face_name {
                        "up" => "down",
                        "down" => "up",
                        other => other,
                    };
                    compute_face_uv(&arm_uv, mapped_face, [4.0, 12.0, 4.0], false, 64.0, 64.0).map(
                        |mut r| {
                            if !matches!(face_name, "up" | "down") {
                                r.swap(1, 3);
                            }
                            r
                        },
                    )
                } else {
                    compute_face_uv(
                        &cube.uv,
                        match face_name {
                            "east" => "west",
                            "west" => "east",
                            other => other,
                        },
                        cube.size,
                        cube.mirror,
                        model.texture_width,
                        model.texture_height,
                    )
                };
                let Some(uv) = uv else {
                    continue;
                };
                let mut quad = [
                    corners[idxs[0]],
                    corners[idxs[1]],
                    corners[idxs[2]],
                    corners[idxs[3]],
                ];
                // Coplanar faces of different cubes of one bone: the original shows the earlier cube
                // (e.g. a flush dark insert must not cover the receiver's texture), so sink later
                // cubes' faces a hair inward, deeper for each later cube.
                if cube_idx > 0 {
                    let e1 = [quad[1][0] - quad[0][0], quad[1][1] - quad[0][1], quad[1][2] - quad[0][2]];
                    let e2 = [quad[2][0] - quad[0][0], quad[2][1] - quad[0][1], quad[2][2] - quad[0][2]];
                    let n = [
                        e1[1] * e2[2] - e1[2] * e2[1],
                        e1[2] * e2[0] - e1[0] * e2[2],
                        e1[0] * e2[1] - e1[1] * e2[0],
                    ];
                    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                    if len > 1e-9 {
                        let d = -(cube_idx.min(100) as f32) * 0.00008 / len;
                        for c in &mut quad {
                            c[0] += n[0] * d;
                            c[1] += n[1] * d;
                            c[2] += n[2] * d;
                        }
                    }
                }
                faces.push(BakedFace {
                    corners: quad,
                    uv,
                    dir: face_name,
                });
            }
        }

        let parent_idx = bone
            .parent
            .as_ref()
            .and_then(|p| name_to_idx.get(p).copied());
        bones.push(BakedBone {
            name: bone.name.clone(),
            parent_idx,
            pivot: bone.pivot,
            bind_rotation: bone.rotation,
            faces,
            children: Vec::new(),
        });
    }

    let mut root_bones = Vec::new();
    for idx in 0..bones.len() {
        if let Some(p) = bones[idx].parent_idx {
            bones[p].children.push(idx);
        } else {
            root_bones.push(idx);
        }
    }

    BakedGeoModel {
        identifier: model.identifier.clone(),
        bones,
        root_bones,
        idle_view,
        iron_view,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }

    fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }

    #[test]
    fn parses_bedrock_1_12_and_1_10_models_and_bakes_uv_faces() {
        let v112 = r#"{
            "format_version": "1.12.0",
            "minecraft:geometry": [{
                "description": {
                    "identifier": "geometry.ak47",
                    "texture_width": 128,
                    "texture_height": 128
                },
                "bones": [
                    { "name": "root", "pivot": [0, 8, 6] },
                    { "name": "idle_view", "pivot": [2, 12, 14] },
                    { "name": "iron_view", "pivot": [0, 10, 12] },
                    {
                        "name": "receiver",
                        "parent": "root",
                        "pivot": [0, 8, 0],
                        "cubes": [
                            { "origin": [-1, 6, -4], "size": [2, 3, 8], "uv": [0, 0] }
                        ]
                    }
                ]
            }]
        }"#;
        let geo12 = parse_bedrock_geo(v112).expect("1.12.0 parse");
        assert_eq!(geo12.identifier, "geometry.ak47");
        assert_eq!(geo12.bones.len(), 4);
        let baked = bake_model(&geo12);
        assert_eq!(baked.root_bones, vec![0, 1, 2]);
        assert!(baked.idle_view.is_some());
        assert!(baked.iron_view.is_some());
        assert_eq!(baked.bones[3].faces.len(), 6);

        let v110 = r#"{
            "format_version": "1.10.0",
            "geometry.legacy_gun": {
                "texturewidth": 64,
                "textureheight": 64,
                "bones": [
                    {
                        "name": "body",
                        "pivot": [0, 0, 0],
                        "cubes": [{ "origin": [-1, 0, -1], "size": [2, 2, 2], "uv": [0, 0] }]
                    }
                ]
            }
        }"#;
        let geo10 = parse_bedrock_geo(v110).expect("1.10.0 parse");
        assert_eq!(geo10.identifier, "geometry.legacy_gun");
        assert_eq!(geo10.bones.len(), 1);
    }

    #[test]
    fn outward_normals_match_horizon_right_handed_winding() {
        let v = r#"{
            "format_version": "1.12.0",
            "minecraft:geometry": [{
                "description": { "identifier": "geometry.cube", "texture_width": 64, "texture_height": 64 },
                "bones": [{
                    "name": "body",
                    "pivot": [0, 0, 0],
                    "cubes": [{ "origin": [-1, -1, -1], "size": [2, 2, 2], "uv": [0, 0] }]
                }]
            }]
        }"#;
        let baked = bake_model(&parse_bedrock_geo(v).unwrap());
        let expected_normals = [
            [0.0, 0.0, -1.0], // north (-Z)
            [0.0, 0.0, 1.0],  // south (+Z)
            [-1.0, 0.0, 0.0], // east (Bedrock +X -> Horizon -X)
            [1.0, 0.0, 0.0],  // west (Bedrock -X -> Horizon +X)
            [0.0, 1.0, 0.0],  // up (+Y)
            [0.0, -1.0, 0.0], // down (-Y)
        ];
        for (face, exp) in baked.bones[0].faces.iter().zip(expected_normals.iter()) {
            let n = cross(
                sub(face.corners[1], face.corners[0]),
                sub(face.corners[2], face.corners[0]),
            );
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!(len > 1e-6);
            let n = [n[0] / len, n[1] / len, n[2] / len];
            assert!(
                (n[0] - exp[0]).abs() < 1e-4
                    && (n[1] - exp[1]).abs() < 1e-4
                    && (n[2] - exp[2]).abs() < 1e-4,
                "expected normal {exp:?}, got {n:?}"
            );
        }
    }

    #[test]
    fn computes_per_face_and_mirrored_box_uvs_and_cube_rotation() {
        let v = r#"{
            "format_version": "1.12.0",
            "minecraft:geometry": [{
                "description": { "identifier": "geometry.uv", "texture_width": 128, "texture_height": 128 },
                "bones": [{
                    "name": "b",
                    "pivot": [0, 0, 0],
                    "cubes": [
                        {
                            "origin": [0, 0, 0],
                            "size": [4, 2, 4],
                            "mirror": true,
                            "uv": [16, 16]
                        },
                        {
                            "origin": [0, 0, 0],
                            "size": [1, 1, 1],
                            "uv": {
                                "north": { "uv": [64, 32], "uv_size": [16, 16] }
                            }
                        }
                    ]
                }]
            }]
        }"#;
        let baked = bake_model(&parse_bedrock_geo(v).unwrap());
        // First cube has 6 faces (mirrored box UV: u0 > u1)
        let first_face_uv = baked.bones[0].faces[0].uv;
        assert!(first_face_uv[0] > first_face_uv[2]);
        // Second cube has only north face: u=[64..80]/128*16 = [8..10], v=[32..48]/128*16 = [4..6]
        assert_eq!(baked.bones[0].faces.len(), 7);
        let pf_uv = baked.bones[0].faces[6].uv;
        assert!((pf_uv[0] - 8.0).abs() < 1e-4);
        assert!((pf_uv[1] - 4.0).abs() < 1e-4);
        assert!((pf_uv[2] - 10.0).abs() < 1e-4);
        assert!((pf_uv[3] - 6.0).abs() < 1e-4);

        // Bedrock rotation [-90, 0, 0] pitches +Z toward -Y
        let rotated = rotate_bedrock_zyx_horizon([0.0, 0.0, 1.0], [0.0, 0.0, 0.0], [-90.0, 0.0, 0.0]);
        assert!(rotated[1] < -0.99 && rotated[2].abs() < 1e-4);
    }
}
