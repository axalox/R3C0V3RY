//! Images GIMP (XCF) : calques composés par bandes, puis réduits. Spécification :
//! developer.gimp.org/core/standards/xcf.

use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};

use image::{DynamicImage, RgbaImage};

use crate::blend::{self, Blend, Paint, Pixel};
use crate::preview::{self, Picture};

const TILE: u32 = 64;
const SHOWN_SIDE: u32 = 1024;
const MAX_SIDE: u32 = 32_768;
const MAX_AREA: u64 = 100_000_000;
/// Somme des surfaces des calques visibles : borne le temps de calcul.
const MAX_WORK: u64 = 600_000_000;
const MAX_LAYERS: usize = 1000;
const MAX_PROPERTIES: usize = 1000;
const MAX_PAYLOAD: u32 = 1 << 20;

fn bad<T>() -> io::Result<T> {
    Err(io::ErrorKind::InvalidData.into())
}

/// Format des valeurs d'un canal.
#[derive(Clone, Copy)]
struct Sample {
    bytes: usize,
    float: bool,
    linear: bool,
    /// Les octets des valeurs sont en gros-boutiste depuis la version 12.
    big: bool,
}

impl Sample {
    fn new(version: u32, precision: u32) -> Option<Self> {
        let (bytes, float, linear) = match (version, precision) {
            (0..=3, _) => (1, false, false),
            (4, 0) => (1, false, false),
            (4, 1) => (2, false, false),
            (4, 2) => (4, false, true),
            (4, 3) => (2, true, true),
            (4, 4) => (4, true, true),
            (4, _) => return None,
            (_, p) => {
                let group = p / 100;
                let (bytes, float) = match (group, version) {
                    (1, _) => (1, false),
                    (2, _) => (2, false),
                    (3, _) => (4, false),
                    (4, 5..=6) | (5, 7..) => (2, true),
                    (5, 5..=6) | (6, 7..) => (4, true),
                    (7, 7..) => (8, true),
                    _ => return None,
                };
                (bytes, float, p % 100 == 0)
            }
        };
        Some(Self {
            bytes,
            float,
            linear,
            big: version >= 12,
        })
    }

    /// Valeur entre 0 et 1, telle qu'enregistrée.
    fn value(&self, raw: &[u8]) -> f32 {
        let mut b = [0; 8];
        b[..raw.len()].copy_from_slice(raw);
        if self.big {
            b[..raw.len()].reverse();
        }
        let integer = u64::from_le_bytes(b);
        let value = match (self.float, self.bytes) {
            (false, n) => (integer as f64 / ((1u64 << (8 * n)) - 1) as f64) as f32,
            (true, 2) => half(integer as u16),
            (true, 4) => f32::from_bits(integer as u32),
            (true, _) => f64::from_bits(integer) as f32,
        };
        if value.is_finite() {
            value.clamp(0., 1.)
        } else {
            0.
        }
    }

    /// Valeur d'une couleur, en lumière linéaire.
    fn color(&self, raw: &[u8]) -> f32 {
        if self.linear {
            self.value(raw)
        } else {
            blend::to_linear(self.value(raw))
        }
    }
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1. } else { 1. };
    let exponent = i32::from((bits >> 10) & 0x1F);
    let fraction = f32::from(bits & 0x3FF) / 1024.;
    match exponent {
        0 => sign * fraction * 2f32.powi(-14),
        31 => 0.,
        e => sign * (1. + fraction) * 2f32.powi(e - 15),
    }
}

struct File<R> {
    inner: BufReader<R>,
    wide: bool,
}

impl<R: Read + Seek> File<R> {
    fn seek(&mut self, to: u64) -> io::Result<()> {
        self.inner.seek(SeekFrom::Start(to)).map(drop)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.inner.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    fn u32(&mut self) -> io::Result<u32> {
        self.array().map(u32::from_be_bytes)
    }

    fn pointer(&mut self) -> io::Result<u64> {
        if self.wide {
            self.array().map(u64::from_be_bytes)
        } else {
            self.u32().map(u64::from)
        }
    }

    fn skip(&mut self, length: u32) -> io::Result<()> {
        self.inner.seek_relative(i64::from(length))
    }

    fn name(&mut self) -> io::Result<()> {
        let length = self.u32()?;
        self.skip(length)
    }

    /// Appelle `visit` avec chaque propriété et le début de sa valeur.
    fn properties(&mut self, mut visit: impl FnMut(u32, &[u8])) -> io::Result<()> {
        for _ in 0..MAX_PROPERTIES {
            let (kind, mut length) = (self.u32()?, self.u32()?);
            if kind == 0 {
                return Ok(());
            }
            // La longueur annoncée de la palette est fausse dans de vieux fichiers.
            let kept = if kind == 1 {
                let colors = self.u32()?;
                if colors > 256 {
                    return bad();
                }
                length = colors * 3;
                length
            } else {
                length.min(64)
            };
            if length > MAX_PAYLOAD && kind == 1 {
                return bad();
            }
            let mut value = vec![0; kept as usize];
            self.inner.read_exact(&mut value)?;
            self.skip(length - kept)?;
            visit(kind, &value);
        }
        bad()
    }
}

fn word(value: &[u8], index: usize) -> u32 {
    value
        .get(index * 4..index * 4 + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}

#[derive(Clone, Copy)]
struct Area {
    width: u32,
    height: u32,
    x: i64,
    y: i64,
}

struct Layer {
    area: Area,
    kind: u32,
    opacity: f32,
    paint: Paint,
    pixels: Vec<u64>,
    mask: Option<Vec<u64>>,
}

struct Image {
    width: u32,
    height: u32,
    base: u32,
    sample: Sample,
    compression: u8,
    palette: Vec<u8>,
    /// Du dessus vers le dessous.
    layers: Vec<Layer>,
    approximate: bool,
    damaged: bool,
    /// Profondeur jusqu'à laquelle les calques sont composés un à un.
    open: usize,
}

/// Pointeurs des tuiles d'une hiérarchie ; vérifie ses dimensions.
fn tiles<R: Read + Seek>(
    file: &mut File<R>,
    at: u64,
    area: Area,
    bpp: usize,
) -> io::Result<Vec<u64>> {
    file.seek(at)?;
    let size = (file.u32()?, file.u32()?);
    if size != (area.width, area.height) || file.u32()? as usize != bpp {
        return bad();
    }
    let level = file.pointer()?;
    file.seek(level)?;
    if (file.u32()?, file.u32()?) != (area.width, area.height) {
        return bad();
    }
    let count = area.width.div_ceil(TILE) as usize * area.height.div_ceil(TILE) as usize;
    (0..count).map(|_| file.pointer()).collect()
}

fn channels(kind: u32) -> usize {
    match kind {
        0 => 3,
        1 => 4,
        2 | 4 => 1,
        _ => 2,
    }
}

/// Lit un calque ; `None` s'il n'est pas à composer.
fn layer<R: Read + Seek>(
    file: &mut File<R>,
    at: u64,
    image: &mut Image,
    version: u32,
) -> io::Result<Option<Layer>> {
    file.seek(at)?;
    let (width, height, kind) = (file.u32()?, file.u32()?, file.u32()?);
    file.name()?;
    let (mut visible, mut apply, mut group, mut depth) = (true, true, false, 0);
    let (mut opacity, mut mode, mut offset) = (1., 0, (0, 0));
    let (mut composite, mut composite_space, mut blend_space) = (0i32, 0i32, 0i32);
    let mut floating = false;
    file.properties(|property, value| match property {
        5 => floating = true,
        6 => opacity = word(value, 0).min(255) as f32 / 255.,
        7 => mode = word(value, 0),
        8 => visible = word(value, 0) != 0,
        11 => apply = word(value, 0) != 0,
        15 => offset = (word(value, 0) as i32, word(value, 1) as i32),
        29 => group = true,
        30 => depth = value.len() / 4,
        // La valeur précise suit l'entière et la remplace.
        33 => opacity = f32::from_bits(word(value, 0)).clamp(0., 1.),
        35 => composite = word(value, 0) as i32,
        36 => composite_space = word(value, 0) as i32,
        37 => blend_space = word(value, 0) as i32,
        _ => {}
    })?;
    let hierarchy = file.pointer()?;
    let mask = file.pointer()?;
    let effects = version >= 20 && file.pointer()? != 0;
    // Le contenu d'un groupe est déjà composé dans ses propres pixels, sauf en
    // mode « transparent » (61) où ce sont ses calques, listés ensuite, qui
    // se posent sur le fond.
    let depth = depth.max(1);
    if depth > image.open {
        return Ok(None);
    }
    let through = group && visible && mode == 61;
    image.open = depth + usize::from(through);
    image.approximate |= through && (opacity < 1. || mask != 0);
    if !visible || through || kind > 5 {
        return Ok(None);
    }
    let blend = blend::mode(mode).unwrap_or(Blend::Normal);
    // Ces compositions effacent aussi le fond hors du calque : non reproduit.
    let clips = matches!(composite.unsigned_abs(), 3 | 4);
    image.approximate |= blend::mode(mode).is_none() || effects || floating || clips;
    // Les anciens modes travaillent sur les valeurs sRGB.
    let legacy = mode < 23;
    let linear = |space: i32| match space.unsigned_abs() {
        1 => true,
        0 => !legacy,
        _ => false,
    };
    let paint = Paint {
        blend,
        legacy,
        linear_blend: linear(blend_space),
        linear_composite: linear(composite_space),
        composite: match composite.unsigned_abs() {
            0 if blend == Blend::Normal => 1,
            0 => 2,
            n => n,
        },
    };
    let area = Area {
        width,
        height,
        x: offset.0.into(),
        y: offset.1.into(),
    };
    // Un calque d'un autre mode de couleur que l'image est abîmé.
    let empty = width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE;
    if empty || kind / 2 != image.base {
        return bad();
    }
    let bytes = image.sample.bytes;
    let pixels = tiles(file, hierarchy, area, channels(kind) * bytes)?;
    let mask = if mask != 0 && apply {
        file.seek(mask)?;
        let size = (file.u32()?, file.u32()?);
        file.name()?;
        file.properties(|_, _| {})?;
        let hierarchy = file.pointer()?;
        if size != (width, height) {
            return bad();
        }
        Some(tiles(file, hierarchy, area, bytes)?)
    } else {
        None
    };
    Ok(Some(Layer {
        area,
        kind,
        opacity,
        paint,
        pixels,
        mask,
    }))
}

fn parse<R: Read + Seek>(file: &mut File<R>) -> io::Result<Image> {
    let header: [u8; 14] = file.array()?;
    if &header[..9] != b"gimp xcf " || header[13] != 0 {
        return bad();
    }
    let version = match &header[9..13] {
        b"file" => 0,
        [b'v', digits @ ..] => std::str::from_utf8(digits)
            .ok()
            .and_then(|d| d.parse().ok())
            .ok_or(io::ErrorKind::InvalidData)?,
        _ => return bad(),
    };
    file.wide = version >= 11;
    let (width, height, base) = (file.u32()?, file.u32()?, file.u32()?);
    let precision = if version >= 4 { file.u32()? } else { 0 };
    let area = u64::from(width) * u64::from(height);
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || area > MAX_AREA {
        return bad();
    }
    let mut image = Image {
        width,
        height,
        base,
        sample: Sample::new(version, precision).ok_or(io::ErrorKind::InvalidData)?,
        compression: 0,
        palette: Vec::new(),
        layers: Vec::new(),
        approximate: false,
        damaged: false,
        open: 1,
    };
    let (mut compression, mut palette) = (0, Vec::new());
    file.properties(|property, value| match property {
        1 => palette = value.to_vec(),
        17 => compression = value.first().copied().unwrap_or(0),
        _ => {}
    })?;
    if compression > 2 || base > 2 {
        return bad();
    }
    (image.compression, image.palette) = (compression, palette);
    let mut pointers = Vec::new();
    loop {
        let pointer = file.pointer()?;
        if pointer == 0 {
            break;
        }
        if pointers.len() == MAX_LAYERS {
            return bad();
        }
        pointers.push(pointer);
    }
    let mut work = 0;
    for pointer in pointers {
        match layer(file, pointer, &mut image, version) {
            Ok(Some(layer)) => {
                work += u64::from(layer.area.width) * u64::from(layer.area.height);
                if work > MAX_WORK {
                    return bad();
                }
                image.layers.push(layer);
            }
            Ok(None) => {}
            Err(_) => image.damaged = true,
        }
    }
    Ok(image)
}

/// Décode un flux RLE : un octet sur `step` de `out`, à partir de `first`.
fn stream(input: &mut impl Read, out: &mut [u8], first: usize, step: usize) -> io::Result<()> {
    let byte = |input: &mut dyn Read| -> io::Result<usize> {
        let mut b = [0];
        input.read_exact(&mut b)?;
        Ok(b[0].into())
    };
    let mut at = first;
    while at < out.len() {
        let code = byte(input)?;
        let (same, count) = match code {
            0..=126 => (true, code + 1),
            127 => (true, byte(input)? * 256 + byte(input)?),
            128 => (false, byte(input)? * 256 + byte(input)?),
            _ => (false, 256 - code),
        };
        // Une opération ne déborde jamais sur le flux suivant.
        if count > (out.len() - at).div_ceil(step) {
            return bad();
        }
        let repeated = if same { byte(input)? as u8 } else { 0 };
        for _ in 0..count {
            out[at] = if same { repeated } else { byte(input)? as u8 };
            at += step;
        }
    }
    Ok(())
}

impl<R: Read + Seek> File<R> {
    fn tile(&mut self, at: u64, compression: u8, out: &mut [u8], bpp: usize) -> io::Result<()> {
        self.seek(at)?;
        match compression {
            0 => self.inner.read_exact(out),
            1 => (0..bpp).try_for_each(|first| stream(&mut self.inner, out, first, bpp)),
            _ => flate2::read::ZlibDecoder::new((&mut self.inner).take(1 << 20)).read_exact(out),
        }
    }
}

impl Image {
    /// Couleur et alpha d'un pixel d'un calque de type `kind`.
    fn pixel(&self, kind: u32, raw: &[u8]) -> Pixel {
        let n = self.sample.bytes;
        let color = |i: usize| self.sample.color(&raw[i * n..][..n]);
        let alpha = |i: usize| self.sample.value(&raw[i * n..][..n]);
        match (self.base, kind) {
            (2, _) => {
                let entry = usize::from(raw[0]) * 3;
                let entry = self.palette.get(entry..entry + 3).unwrap_or(&[0; 3]);
                let c = |i: usize| blend::to_linear(f32::from(entry[i]) / 255.);
                let a = if kind == 5 { alpha(1) } else { 1. };
                [c(0), c(1), c(2), a]
            }
            (_, 2 | 3) => {
                let gray = color(0);
                let a = if kind == 3 { alpha(1) } else { 1. };
                [gray, gray, gray, a]
            }
            _ => {
                let a = if kind == 1 { alpha(3) } else { 1. };
                [color(0), color(1), color(2), a]
            }
        }
    }
}

/// Pose sur `band` (lignes `top` et suivantes du canevas) les tuiles du calque.
fn paint<R: Read + Seek>(
    file: &mut File<R>,
    image: &Image,
    layer: &Layer,
    bottom: bool,
    band: &mut [Pixel],
    top: i64,
) -> bool {
    let area = layer.area;
    let width = i64::from(image.width);
    let rows = band.len() as i64 / width;
    let sample = image.sample.bytes;
    let bpp = channels(layer.kind) * sample;
    // GIMP traite en « Normal » le calque visible le plus bas.
    let mut how = layer.paint;
    if bottom {
        how.blend = Blend::Normal;
        how.composite = 1;
    }
    let mut complete = true;
    let mut pixels = vec![0; (TILE * TILE) as usize * bpp];
    let mut mask = vec![0; (TILE * TILE) as usize * sample];
    let first = (top - area.y).max(0) / i64::from(TILE);
    let last = (top + rows - area.y).min(i64::from(area.height));
    let across = area.width.div_ceil(TILE);
    for row in first.. {
        let y0 = row * i64::from(TILE);
        if y0 >= last {
            break;
        }
        for column in 0..across {
            let x0 = i64::from(column * TILE);
            if area.x + x0 >= width || area.x + x0 + i64::from(TILE) <= 0 {
                continue;
            }
            let w = (area.width - column * TILE).min(TILE) as usize;
            let h = (i64::from(area.height) - y0).min(i64::from(TILE)) as usize;
            let index = row as usize * across as usize + column as usize;
            let part = &mut pixels[..w * h * bpp];
            let mut read = file.tile(layer.pixels[index], image.compression, part, bpp);
            if let Some(tiles) = &layer.mask {
                let part = &mut mask[..w * h * sample];
                read = read.and_then(|()| file.tile(tiles[index], image.compression, part, sample));
            }
            if read.is_err() {
                complete = false;
                continue;
            }
            for ty in 0..h {
                let y = area.y + y0 + ty as i64 - top;
                if y < 0 || y >= rows {
                    continue;
                }
                for tx in 0..w {
                    let x = area.x + x0 + tx as i64;
                    if x < 0 || x >= width {
                        continue;
                    }
                    let at = ty * w + tx;
                    let mut source = image.pixel(layer.kind, &pixels[at * bpp..][..bpp]);
                    source[3] *= layer.opacity;
                    if layer.mask.is_some() {
                        source[3] *= image.sample.value(&mask[at * sample..][..sample]);
                    }
                    blend::over(&mut band[(y * width + x) as usize], source, &how);
                }
            }
        }
    }
    complete
}

/// Compose l'image et la réduit, sans tampon à la taille du canevas.
fn compose<R: Read + Seek>(
    file: &mut File<R>,
    image: &mut Image,
    cancel: &AtomicBool,
) -> Option<RgbaImage> {
    let (width, height) = (image.width, image.height);
    let side = width.max(height).max(SHOWN_SIDE);
    let scaled = |v: u32| {
        let rounded = u64::from(v) * u64::from(SHOWN_SIDE) + u64::from(side) / 2;
        (rounded / u64::from(side)).max(1) as u32
    };
    let (out_width, out_height) = (scaled(width), scaled(height));
    // Sommes en alpha prémultiplié, et nombre de pixels de chaque case.
    let mut sums = vec![[0f32; 5]; out_width as usize * out_height as usize];
    let mut band = Vec::new();
    let mut complete = true;
    for top in (0..height).step_by(TILE as usize) {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let rows = TILE.min(height - top);
        band.clear();
        band.resize(width as usize * rows as usize, [0.; 4]);
        for (position, layer) in image.layers.iter().enumerate().rev() {
            let bottom = position + 1 == image.layers.len();
            complete &= paint(file, image, layer, bottom, &mut band, top.into());
        }
        for (i, pixel) in band.iter().enumerate() {
            let (x, y) = (i as u64 % u64::from(width), i as u64 / u64::from(width));
            let x = x * u64::from(out_width) / u64::from(width);
            let y = (y + u64::from(top)) * u64::from(out_height) / u64::from(height);
            let sum = &mut sums[(y * u64::from(out_width) + x) as usize];
            for c in 0..3 {
                sum[c] += pixel[c].clamp(0., 1.) * pixel[3];
            }
            sum[3] += pixel[3];
            sum[4] += 1.;
        }
    }
    image.damaged |= !complete;
    let mut out = RgbaImage::new(out_width, out_height);
    for (pixel, sum) in out.pixels_mut().zip(sums) {
        if sum[3] > 0. {
            for c in 0..3 {
                pixel.0[c] = (blend::to_srgb(sum[c] / sum[3]) * 255. + 0.5) as u8;
            }
            pixel.0[3] = (sum[3] / sum[4] * 255. + 0.5) as u8;
        }
    }
    Some(out)
}

pub fn picture<R: Read + Seek>(
    reader: R,
    cancel: &AtomicBool,
) -> Result<(Picture, String), String> {
    let failed = || "Image GIMP illisible : contenu abîmé, écrasé ou trop grand.".to_string();
    let mut file = File {
        inner: BufReader::new(reader),
        wide: false,
    };
    let mut image = parse(&mut file).map_err(|_| failed())?;
    if image.layers.is_empty() && image.damaged {
        return Err(failed());
    }
    let pixels = compose(&mut file, &mut image, cancel).ok_or_else(failed)?;
    let mut picture = preview::reduce(DynamicImage::ImageRgba8(pixels));
    (picture.width, picture.height) = (image.width, image.height);
    let mut note = format!("Image GIMP · {} × {}", image.width, image.height);
    if image.approximate {
        note.push_str(" · rendu approché");
    }
    if image.damaged {
        note.push_str(" · incomplète");
    }
    Ok((picture, note))
}
