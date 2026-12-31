//! Dessin d'un maillage : vue de trois quarts, faces planes, sans matériaux.

use std::sync::atomic::{AtomicBool, Ordering};

use image::{DynamicImage, Rgba, RgbaImage};

use crate::preview::{self, Picture};

pub const MAX_TRIANGLES: usize = 2_000_000;
pub const MAX_VERTICES: usize = 6_000_000;
/// Côté du dessin, réduit ensuite pour lisser les bords.
const SIDE: usize = 1536;
/// Pixels examinés au plus : de grands triangles empilés coûteraient des minutes.
const MAX_WORK: u64 = 400_000_000;

pub const TOO_BIG: &str = "Modèle trop grand pour un aperçu.";

/// Axe vertical du format.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Up {
    Y,
    Z,
}

#[derive(Default)]
pub struct Mesh {
    /// En repère « Z vers le haut ».
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// Une partie du fichier manque ou a été ignorée.
    pub partial: bool,
}

impl Mesh {
    pub fn vertex(&mut self, [x, y, z]: [f32; 3], up: Up) -> Result<(), String> {
        if self.vertices.len() >= MAX_VERTICES {
            return Err(TOO_BIG.into());
        }
        self.vertices.push(match up {
            Up::Y => [x, -z, y],
            Up::Z => [x, y, z],
        });
        Ok(())
    }

    /// Un triangle qui désigne un sommet absent est ignoré.
    pub fn triangle(&mut self, corners: [u64; 3]) -> Result<(), String> {
        let count = self.vertices.len() as u64;
        if corners.iter().any(|&c| c >= count) {
            self.partial = true;
            return Ok(());
        }
        if self.triangles.len() >= MAX_TRIANGLES {
            return Err(TOO_BIG.into());
        }
        self.triangles.push(corners.map(|c| c as u32));
        Ok(())
    }

    /// Un polygone convexe, en éventail.
    pub fn polygon(&mut self, corners: &[u64]) -> Result<(), String> {
        for pair in corners.get(1..).unwrap_or_default().windows(2) {
            self.triangle([corners[0], pair[0], pair[1]])?;
        }
        Ok(())
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn minus(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Droite, haut et profondeur d'une caméra placée devant, à droite, au-dessus.
fn axes() -> [[f32; 3]; 3] {
    let (turn, down) = (35f32.to_radians(), 28f32.to_radians());
    let right = [turn.cos(), turn.sin(), 0.];
    let forward = [
        -turn.sin() * down.cos(),
        turn.cos() * down.cos(),
        -down.sin(),
    ];
    [right, cross(right, forward), forward]
}

/// L'image, et si le dessin a dû s'arrêter avant la fin.
pub fn draw(mesh: &Mesh, cancel: &AtomicBool) -> Result<(Picture, bool), String> {
    let [right, up, forward] = axes();
    let view = |v: [f32; 3]| [dot(v, right), dot(v, up), dot(v, forward)];
    let finite = |v: &[f32; 3]| v.iter().all(|c| c.is_finite() && c.abs() < 1e15);
    // Seuls les sommets utilisés comptent pour le cadrage.
    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
    for &index in mesh.triangles.iter().flatten() {
        let vertex = mesh.vertices[index as usize];
        if !finite(&vertex) {
            continue;
        }
        let shown = view(vertex);
        for axis in 0..3 {
            low[axis] = low[axis].min(shown[axis]);
            high[axis] = high[axis].max(shown[axis]);
        }
    }
    let extent = (high[0] - low[0]).max(high[1] - low[1]);
    if !(extent.is_finite() && extent > 0.) {
        return Err("Aucune face à dessiner dans ce modèle.".into());
    }
    let scale = SIDE as f32 * 0.92 / extent;
    let half = SIDE as f32 / 2.;
    let place = |v: [f32; 3]| {
        let v = view(v);
        [
            half + (v[0] - (low[0] + high[0]) / 2.) * scale,
            half - (v[1] - (low[1] + high[1]) / 2.) * scale,
            v[2],
        ]
    };
    // Lumière venant du haut à gauche de la caméra.
    let light = [-0.4, 0.55, -0.73];
    let mut image = RgbaImage::new(SIDE as u32, SIDE as u32);
    let mut depth = vec![f32::MAX; SIDE * SIDE];
    let mut work = 0u64;
    let mut partial = false;
    for (number, triangle) in mesh.triangles.iter().enumerate() {
        if number % 1024 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Aperçu abandonné.".into());
        }
        let corners = triangle.map(|i| mesh.vertices[i as usize]);
        if !corners.iter().all(finite) {
            continue;
        }
        let normal = cross(minus(corners[1], corners[0]), minus(corners[2], corners[0]));
        let length = dot(normal, normal).sqrt();
        if !(length.is_finite() && length > 0.) {
            continue;
        }
        let mut normal = view(normal).map(|c| c / length);
        // Les deux côtés d'une face sont éclairés.
        if normal[2] > 0. {
            normal = normal.map(|c| -c);
        }
        let shade = 0.28 + 0.72 * dot(normal, light).max(0.);
        let color = Rgba([
            (shade * 205.) as u8,
            (shade * 212.) as u8,
            (shade * 224.) as u8,
            255,
        ]);

        let [a, b, c] = corners.map(place);
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area == 0. {
            continue;
        }
        let low = a[1].min(b[1]).min(c[1]).floor().max(0.) as usize;
        let high = (a[1].max(b[1]).max(c[1]).ceil().max(0.) as usize).min(SIDE);
        for y in low..high {
            let py = y as f32 + 0.5;
            // Seule la partie de la ligne que les côtés délimitent est examinée.
            let (mut left, mut right) = (f32::MAX, f32::MIN);
            for (p, q) in [(a, b), (b, c), (c, a)] {
                if (p[1] <= py) != (q[1] <= py) {
                    let x = p[0] + (py - p[1]) / (q[1] - p[1]) * (q[0] - p[0]);
                    (left, right) = (left.min(x), right.max(x));
                }
            }
            if left > right {
                continue;
            }
            let columns = (left - 1.).max(0.) as usize..((right + 1.).max(0.) as usize).min(SIDE);
            work += columns.len() as u64 + 1;
            for x in columns {
                let px = x as f32 + 0.5;
                let edge = |p: [f32; 3], q: [f32; 3]| {
                    ((q[0] - p[0]) * (py - p[1]) - (q[1] - p[1]) * (px - p[0])) / area
                };
                let (wa, wb, wc) = (edge(b, c), edge(c, a), edge(a, b));
                if wa < 0. || wb < 0. || wc < 0. {
                    continue;
                }
                let z = wa * a[2] + wb * b[2] + wc * c[2];
                if z < depth[y * SIDE + x] {
                    depth[y * SIDE + x] = z;
                    image.put_pixel(x as u32, y as u32, color);
                }
            }
        }
        // Budget épuisé : montrer ce qui est déjà dessiné.
        if work > MAX_WORK {
            partial = true;
            break;
        }
    }
    let mut picture = preview::reduce(DynamicImage::ImageRgba8(image));
    // Le côté du dessin n'a pas de sens pour le fichier.
    (picture.width, picture.height) = picture.pixels.dimensions();
    Ok((picture, partial))
}
