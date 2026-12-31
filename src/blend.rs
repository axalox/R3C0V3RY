//! Modes de fusion et composition des calques GIMP.

use std::sync::LazyLock;

/// Pixel en lumière linéaire, alpha non prémultiplié.
pub type Pixel = [f32; 4];

const STEPS: usize = 65_535;

fn linear(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

fn table(f: fn(f32) -> f32) -> Vec<f32> {
    (0..=STEPS).map(|i| f(i as f32 / STEPS as f32)).collect()
}

static TO_LINEAR: LazyLock<Vec<f32>> = LazyLock::new(|| table(linear));
static TO_SRGB: LazyLock<Vec<f32>> = LazyLock::new(|| table(srgb));

/// Table entre 0 et 1 ; au-delà, les modes non bornés exigent la formule.
fn look(table: &[f32], exact: fn(f32) -> f32, v: f32) -> f32 {
    if (0. ..=1.).contains(&v) {
        table[(v * STEPS as f32 + 0.5) as usize]
    } else {
        exact(v)
    }
}

pub fn to_linear(v: f32) -> f32 {
    look(&TO_LINEAR, linear, v)
}

pub fn to_srgb(v: f32) -> f32 {
    look(&TO_SRGB, srgb, v)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Difference,
    Addition,
    Subtract,
    Darken,
    Lighten,
    Divide,
    Dodge,
    Burn,
    HardLight,
    SoftLight,
    GrainExtract,
    GrainMerge,
    VividLight,
    PinLight,
    LinearLight,
    Exclusion,
    LinearBurn,
}

/// Mode GIMP ; `None` s'il n'est pas reproduit.
pub fn mode(number: u32) -> Option<Blend> {
    use Blend::*;
    Some(match number {
        0 | 28 => Normal,
        3 | 30 => Multiply,
        4 | 31 => Screen,
        23 => Overlay,
        6 | 32 => Difference,
        7 | 33 => Addition,
        8 | 34 => Subtract,
        9 | 35 => Darken,
        10 | 36 => Lighten,
        15 | 41 => Divide,
        16 | 42 => Dodge,
        17 | 43 => Burn,
        18 | 44 => HardLight,
        // L'ancien « Overlay » (5) était en fait une lumière douce.
        5 | 19 | 45 => SoftLight,
        20 | 46 => GrainExtract,
        21 | 47 => GrainMerge,
        48 => VividLight,
        49 => PinLight,
        50 => LinearLight,
        52 => Exclusion,
        53 => LinearBurn,
        _ => return None,
    })
}

/// `b` : fond, `s` : calque.
fn mix(blend: Blend, b: f32, s: f32) -> f32 {
    use Blend::*;
    let screen = |b: f32, s: f32| 1. - (1. - b) * (1. - s);
    let ratio = |a: f32, d: f32| if d <= 0. { 1. } else { a / d };
    match blend {
        Normal => s,
        Multiply => b * s,
        Screen => screen(b, s),
        Overlay if b < 0.5 => 2. * b * s,
        Overlay => screen(2. * b - 1., s),
        Difference => (b - s).abs(),
        Addition => b + s,
        Subtract => b - s,
        Darken => b.min(s),
        Lighten => b.max(s),
        Divide => ratio(b, s),
        Dodge => ratio(b, 1. - s),
        Burn => 1. - ratio(1. - b, s),
        HardLight if s > 0.5 => screen(b, 2. * s - 1.),
        HardLight => 2. * b * s,
        SoftLight => (1. - b) * b * s + b * screen(b, s),
        GrainExtract => b - s + 0.5,
        GrainMerge => b + s - 0.5,
        VividLight if s <= 0.5 => (1. - ratio(1. - b, 2. * s)).max(0.),
        VividLight => ratio(b, 2. * (1. - s)).min(1.),
        PinLight if s > 0.5 => b.max(2. * s - 1.),
        PinLight => b.min(2. * s),
        LinearLight => b + 2. * s - 1.,
        Exclusion => b + s - 2. * b * s,
        LinearBurn => b + s - 1.,
    }
}

/// Façon dont un calque se pose sur ce qui est dessous.
#[derive(Debug, Clone, Copy)]
pub struct Paint {
    pub blend: Blend,
    /// Calcul du mode en lumière linéaire (sinon en valeurs sRGB).
    pub linear_blend: bool,
    pub linear_composite: bool,
    /// Ancien mode : son résultat est borné avant la composition.
    pub legacy: bool,
    /// 1 : union, 2 : limité au fond, 3 : limité au calque, 4 : intersection.
    pub composite: u32,
}

pub fn over(backdrop: &mut Pixel, source: Pixel, paint: &Paint) {
    let (ab, mut a) = (backdrop[3], source[3]);
    if a <= 0. && matches!(paint.composite, 1 | 2) {
        return;
    }
    a = a.min(1.);
    let both = a * ab;
    let (only_source, only_backdrop) = match paint.composite {
        2 => (0., ab - both),
        3 => (a - both, 0.),
        4 => (0., 0.),
        _ => (a - both, ab - both),
    };
    let alpha = both + only_source + only_backdrop;
    if alpha <= 0. {
        *backdrop = [0.; 4];
        return;
    }
    for c in 0..3 {
        let (b, s) = (backdrop[c], source[c]);
        let mut mixed = if paint.blend == Blend::Normal {
            s
        } else if paint.linear_blend {
            mix(paint.blend, b, s)
        } else {
            to_linear(mix(paint.blend, to_srgb(b), to_srgb(s)))
        };
        // Comme GIMP, les modes actuels ne bornent qu'au résultat final.
        if paint.legacy {
            mixed = mixed.clamp(0., 1.);
        }
        let encode = |v| {
            if paint.linear_composite {
                v
            } else {
                to_srgb(v)
            }
        };
        let value =
            (encode(mixed) * both + encode(s) * only_source + encode(b) * only_backdrop) / alpha;
        backdrop[c] = if paint.linear_composite {
            value
        } else {
            to_linear(value)
        };
    }
    backdrop[3] = alpha;
}
