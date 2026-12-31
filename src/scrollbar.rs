//! Géométrie de la barre de défilement de la liste.

/// En dessous, le curseur ne serait plus saisissable.
pub const MIN_THUMB: f32 = 30.;

/// Haut et hauteur du curseur ; `None` si tout tient à l'écran. `track` : hauteur
/// visible, `max` : défilement maximal, `scroll` : défilement actuel.
pub fn thumb(track: f32, max: f32, scroll: f32) -> Option<(f32, f32)> {
    if track <= 0. || max <= 0. {
        return None;
    }
    let height = (track * track / (track + max)).max(MIN_THUMB).min(track);
    let top = (scroll / max).clamp(0., 1.) * (track - height);
    Some((top, height))
}

/// Défilement qui place le haut du curseur à `top`.
pub fn scroll_for(top: f32, track: f32, max: f32) -> f32 {
    match thumb(track, max, 0.) {
        Some((_, height)) if track > height => (top / (track - height)).clamp(0., 1.) * max,
        _ => 0.,
    }
}
