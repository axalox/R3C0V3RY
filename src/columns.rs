//! Largeurs des colonnes de la liste. « Chemin » prend la place restante.

/// En dessous, une colonne ne serait plus saisissable.
pub const MIN_WIDTH: f32 = 40.;
/// Place que « Chemin » garde toujours.
pub const PATH_MIN: f32 = 80.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Name,
    Type,
    Size,
    Date,
    Health,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Widths([f32; 5]);

impl Default for Widths {
    fn default() -> Self {
        Self([260., 60., 90., 90., 80.])
    }
}

impl Widths {
    pub fn get(&self, column: Column) -> f32 {
        self.0[column as usize]
    }

    pub fn to_array(self) -> [f32; 5] {
        self.0
    }

    /// Largeurs reçues de l'extérieur : ramenées dans des bornes raisonnables.
    pub fn from_array(widths: [f32; 5]) -> Widths {
        Widths(widths.map(|w| {
            if w.is_finite() {
                w.clamp(MIN_WIDTH, 4000.)
            } else {
                MIN_WIDTH
            }
        }))
    }

    pub fn total(&self) -> f32 {
        self.0.iter().sum()
    }

    /// Largeurs à afficher : réduites si la fenêtre ne les contient plus.
    pub fn fitted(&self, room: f32) -> Widths {
        let excess = self.total() + PATH_MIN - room;
        let spare = self.total() - MIN_WIDTH * self.0.len() as f32;
        if excess <= 0. || spare <= 0. {
            return *self;
        }
        let ratio = (excess / spare).min(1.);
        Widths(self.0.map(|w| w - (w - MIN_WIDTH) * ratio))
    }

    /// Largeurs après avoir tiré la bordure de `column` de `dx` pixels, à partir
    /// de celles du début du geste. `room` : place pour ces colonnes et « Chemin ».
    pub fn dragged(&self, column: Column, dx: f32, room: f32) -> Widths {
        // La bordure de « Nom » est à sa droite, celle des autres à leur gauche.
        let change = if column == Column::Name { dx } else { -dx };
        let others = self.total() - self.get(column);
        let max = (room - PATH_MIN - others).max(MIN_WIDTH);
        let mut next = *self;
        next.0[column as usize] = (self.get(column) + change).clamp(MIN_WIDTH, max);
        next
    }
}

/// Glissement en cours.
#[derive(Debug, Clone, Copy)]
pub struct Resize {
    pub column: Column,
    pub start_x: f32,
    pub start: Widths,
}
