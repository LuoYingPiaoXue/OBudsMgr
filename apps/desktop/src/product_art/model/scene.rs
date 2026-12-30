//! Read the static, single-material GLBs used in HeyMelody's product viewer.
//! Accept only embedded data. Never resolve glTF resource URLs or file paths.
use super::super::fetch::decode_image;
use glam::{Mat3, Mat4, Vec3};
use gltf::{Gltf, Node, buffer, image::Source, mesh::Mode};
use image::{Rgba, RgbaImage};

pub(super) type Vertex = [f32; 12]; // transformed position, normal, tangent and UV
const MAX_VERTICES: usize = 400_000;
const MAX_INDICES: usize = 1_800_000;

pub(super) struct Scene {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    // Color, packed occlusion/roughness/metalness, normal, emission.
    pub maps: [RgbaImage; 4],
}

#[derive(Default)]
struct Mesh {
    vertices: Vec<Vertex>,
    indices: Vec<u32>,
    visited: usize,
}

impl Mesh {
    fn add_node(&mut self, node: Node<'_>, parent: Mat4, bin: &[u8], depth: usize) -> Option<()> {
        self.visited += 1;
        if depth > 48 || self.visited > 1024 || node.skin().is_some() {
            return None;
        }
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        let basis = Mat3::from_mat4(world);
        let normal_matrix = basis.inverse().transpose();
        if !world.is_finite() || !normal_matrix.is_finite() {
            return None;
        }
        for child in node.children() {
            self.add_node(child, world, bin, depth + 1)?;
        }
        let Some(mesh) = node.mesh() else {
            return Some(());
        };
        for part in mesh.primitives() {
            if part.mode() != Mode::Triangles || part.material().index() != Some(0) {
                return None;
            }
            let reader = part.reader(|b| (b.index() == 0).then_some(bin));
            let positions = reader.read_positions()?;
            let mut normals = reader.read_normals()?;
            let mut uv = reader.read_tex_coords(0)?.into_f32();
            let mut tangents = reader.read_tangents();
            let base = self.vertices.len();
            let count = positions.len();
            if count > MAX_VERTICES - base {
                return None;
            }
            for p in positions {
                let pos = world.transform_point3(Vec3::from_array(p));
                let n = (normal_matrix * Vec3::from_array(normals.next()?)).try_normalize()?;
                let [u, v] = uv.next()?;
                // Older models omit tangents. Their normal comes from the geometry.
                let (t, sign) = if let Some(iter) = &mut tangents {
                    let [x, y, z, w] = iter.next()?;
                    (
                        (basis * Vec3::new(x, y, z)).normalize_or_zero(),
                        w * basis.determinant().signum(),
                    )
                } else {
                    (Vec3::ZERO, 0.)
                };
                let vertex = [
                    pos.x, pos.y, pos.z, n.x, n.y, n.z, t.x, t.y, t.z, sign, u, v,
                ];
                if !vertex.iter().all(|v| v.is_finite()) {
                    return None;
                }
                self.vertices.push(vertex);
            }
            let indices = reader.read_indices()?.into_u32();
            if indices.len() > MAX_INDICES - self.indices.len() || !indices.len().is_multiple_of(3)
            {
                return None;
            }
            for i in indices {
                if i as usize >= count {
                    return None;
                }
                self.indices.push(base as u32 + i);
            }
        }
        Some(())
    }

    fn center(&mut self) -> Option<()> {
        let pos = |v: &Vertex| Vec3::new(v[0], v[1], v[2]);
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for p in self.vertices.iter().map(pos) {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        let center = (hi + lo) * 0.5;
        let radius = self
            .vertices
            .iter()
            .map(|v| (pos(v) - center).length())
            .fold(0., f32::max);
        if !radius.is_finite() || radius < 1e-6 || self.indices.is_empty() {
            return None;
        }
        for vertex in &mut self.vertices {
            let p = (pos(vertex) - center) / radius;
            vertex[..3].copy_from_slice(&p.to_array());
        }
        Some(())
    }
}

impl Scene {
    pub fn parse(glb: &[u8]) -> Option<Self> {
        let doc = Gltf::from_slice(glb).ok()?;
        let bin = doc.blob.as_deref()?;
        if doc.buffers().len() != 1
            || !matches!(doc.buffers().next()?.source(), buffer::Source::Bin)
            || doc.materials().len() != 1
            || doc.accessors().any(|a| a.sparse().is_some())
            || doc.extensions_required().next().is_some()
        {
            return None;
        }
        let mut mesh = Mesh::default();
        for node in doc.default_scene().or_else(|| doc.scenes().next())?.nodes() {
            mesh.add_node(node, Mat4::IDENTITY, bin, 0)?;
        }
        mesh.center()?;

        let mut remaining = 20 * 1024 * 1024_u64;
        let mut texture = |tex: gltf::Texture<'_>| {
            let Source::View { view, .. } = tex.source().source() else {
                return None;
            };
            let data = bin.get(view.offset()..view.offset().checked_add(view.length())?)?;
            let map = decode_image(data)?;
            remaining = remaining.checked_sub(u64::from(map.width()) * u64::from(map.height()))?;
            Some(map.into_rgba8())
        };
        let mat = doc.materials().next()?;
        let pbr = mat.pbr_metallic_roughness();
        let base = texture(pbr.base_color_texture()?.texture())?;
        let orm = texture(pbr.metallic_roughness_texture()?.texture())?;
        let normal = texture(mat.normal_texture()?.texture())?;
        let emission = match mat.emissive_texture() {
            Some(info) => texture(info.texture())?,
            None => RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, 255])),
        };
        Some(Self {
            vertices: mesh.vertices,
            indices: mesh.indices,
            maps: [base, orm, normal, emission],
        })
    }
}
