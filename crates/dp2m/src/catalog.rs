//! film, paper, grid & setting catalog shared by config/builders/codegen

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilmKind {
    Quattro,
    OpticalMono,
    TopMono,
    Reversal,
    Negative,
    BwSilver,
    SdLut,
    FpColor,
    Duotone,
}

impl FilmKind {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Quattro => "quattro",
            Self::OpticalMono | Self::TopMono => "mono",
            Self::Reversal => "reversal",
            Self::Negative => "negative",
            Self::BwSilver => "bw",
            Self::SdLut => "sd-lut",
            Self::FpColor => "fp",
            Self::Duotone => "duotone",
        }
    }

    pub const fn is_mono(self) -> bool {
        matches!(self, Self::OpticalMono | Self::TopMono | Self::BwSilver | Self::Duotone)
    }

    /// paper menu for this kind (color/bw papers, sd lut slots, or duotone palettes)
    pub const fn papers(self) -> Option<&'static [Paper]> {
        match self {
            Self::Negative => Some(COLOR_PAPERS),
            Self::BwSilver => Some(BW_PAPERS),
            Self::SdLut => Some(LUT_SLOTS),
            Self::Duotone => Some(DUOTONE_PALETTES),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Film {
    pub slug: &'static str,
    pub label: &'static str,
    pub kind: FilmKind,
}

#[derive(Debug, Clone, Copy)]
pub struct Paper {
    pub slug: &'static str,
    pub label: &'static str,
}

/// first on-camera color mode id (stock is 1..8)
pub const FILM_MODE0: u8 = 9;

macro_rules! films {
    ($($kind:ident $slug:literal $label:literal;)*) => {
        &[$(Film { slug: $slug, label: $label, kind: FilmKind::$kind },)*]
    };
}

/// defines on-camera color mode ids
pub const FILMS: &[Film] = films! {
    Quattro "fov-classic-yellow" "FOV Classic Yellow";
    Quattro "cinema" "Cinema";
    Quattro "sunset-red" "Sunset Red";
    Quattro "forest-green" "Forest Green";
    Quattro "teal-and-orange" "Teal & Orange";
    FpColor "powder-blue" "Powder Blue";
    FpColor "warm-gold" "Warm Gold";
    FpColor "rich" "Rich";
    FpColor "calm" "Calm";
    FpColor "709-look" "709 Look";
    Duotone "duotone" "DuoTone";
    OpticalMono "true-mono" "True Mono";
    OpticalMono "mono-yellow-8" "Mono Yellow #8";
    OpticalMono "mono-orange-21" "Mono Orange #21";
    OpticalMono "mono-red-25" "Mono Red #25";
    OpticalMono "mono-green-11" "Mono Green #11";
    Reversal "velvia-100" "Velvia 100";
    Reversal "provia-100f" "Provia 100F";
    Reversal "ektachrome-100" "Ektachrome 100";
    Reversal "kodachrome-64" "Kodachrome 64";
    Negative "portra-160" "Portra 160";
    Negative "portra-400" "Portra 400";
    Negative "portra-800" "Portra 800";
    Negative "portra-800-p1" "Portra 800 +1";
    Negative "portra-800-p2" "Portra 800 +2";
    Negative "gold-200" "Gold 200";
    Negative "ultramax-400" "UltraMax 400";
    Negative "ektar-100" "Ektar 100";
    Negative "verita-200d" "Verita 200D";
    Negative "vision3-50d" "Vision3 50D";
    Negative "vision3-250d" "Vision3 250D";
    Negative "vision3-200t" "Vision3 200T";
    Negative "vision3-500t" "Vision3 500T";
    Negative "pro-400h" "Pro 400H";
    Negative "superia-xtra" "Superia X-TRA";
    Negative "fujicolor-c200" "Fujicolor C200";
    BwSilver "kodak-trix-400" "Kodak Tri-X 400";
    BwSilver "ilford-hp5-plus" "Ilford HP5 Plus";
    BwSilver "fuji-acros-100" "Fuji Acros 100";
    BwSilver "kodak-tmax-100" "Kodak T-Max 100";
    BwSilver "rollei-retro-80s" "Rollei Retro 80S";
    SdLut "sd-custom-lut" "SD Custom LUT";
    TopMono "btop" "BTOP";
};

macro_rules! papers {
    ($($slug:literal $label:literal;)*) => { &[$(Paper { slug: $slug, label: $label },)*] };
}

/// m5 color paper slot order (d2mp pack order)
pub const COLOR_PAPERS: &[Paper] = papers! {
    "endura-premier" "Endura Premier";
    "ektacolor-edge" "Ektacolor Edge";
    "supra-endura" "Supra Endura";
    "portra-endura" "Portra Endura";
    "crystal-archive" "Crystal Archive";
    "kodak-2383" "Kodak 2383";
    "kodak-2393" "Kodak 2393";
    "ultra-endura" "Ultra Endura";
};

/// darkroom paper / toner order (d2mp pack order)
pub const BW_PAPERS: &[Paper] = papers! {
    "neutral-fiber" "Neutral Fiber";
    "selenium-tone" "Selenium Tone";
    "warmtone-fiber" "Warmtone Fiber";
    "platinum-cool" "Platinum Cool";
    "grade4-punch" "Grade 4 Punch";
    "grade1-soft" "Grade 1 Soft";
    "split-sepia" "Split Sepia";
    "lith-print" "Lith Print";
};

pub const LUT_SLOTS: &[Paper] = papers! {
    "lut1" "LUT1.BIN"; "lut2" "LUT2.BIN"; "lut3" "LUT3.BIN"; "lut4" "LUT4.BIN";
    "lut5" "LUT5.BIN"; "lut6" "LUT6.BIN"; "lut7" "LUT7.BIN"; "lut8" "LUT8.BIN";
};

/// curated Sigma fp DuoTone palettes (#1..#6, #8, #9)
pub const DUOTONE_PALETTES: &[Paper] = papers! {
    "navy-orange" "#1 Navy/Orange";
    "forest-amber" "#2 Forest/Amber";
    "violet-yellow" "#3 Violet/Yellow";
    "teal-yellow" "#4 Teal/Yellow";
    "teal-mint" "#5 Teal/Mint";
    "crimson-aqua" "#6 Crimson/Aqua";
    "cyanotype" "#8 Cyanotype";
    "midnight-pink" "#9 Midnight/Pink";
};

#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub slug: &'static str,
    pub label: &'static str,
}

/// defines on-camera grid ids (stock is 0..6)
pub const GRID_MODE0: u8 = 7;
pub const GRIDS: &[Grid] = &[
    Grid { slug: "level", label: "Electronic Level" },
    Grid { slug: "xpan-21x9", label: "21:9 XPan + Level" },
    Grid { slug: "cinema-16x9", label: "16:9 Cinema + Level" },
    Grid { slug: "square-1x1", label: "1:1 Square + Level" },
    Grid { slug: "peaking", label: "Focus Peaking" },
    Grid { slug: "peaking-level", label: "Peaking + Level" },
    Grid { slug: "zebras", label: "Zebra Pattern" },
    Grid { slug: "rgb-hist", label: "RGB Hist + Level" },
    Grid { slug: "frame-7x6", label: "7:6 + Level" },
    Grid { slug: "frame-4x3", label: "4:3 + Level" },
    Grid { slug: "false-color", label: "False Color (IRE)" },
    Grid { slug: "a-size", label: "A Size + Level" },
    Grid { slug: "diagonal", label: "Diagonal" },
    Grid { slug: "waveform", label: "Luma Waveform + Level" },
];

pub fn film(slug: &str) -> Option<(usize, &'static Film)> {
    FILMS.iter().enumerate().find(|(_, f)| f.slug == slug)
}

pub fn films_of(kind: FilmKind) -> impl Iterator<Item = (usize, &'static Film)> {
    FILMS.iter().enumerate().filter(move |(_, f)| f.kind == kind)
}

pub fn paper_index(papers: &[Paper], slug: &str) -> Option<u8> {
    papers.iter().position(|p| p.slug == slug).map(|i| i as u8)
}

/// ipc/m5 packed mode for (film idx, 0-based paper), mirrors `packed_cm` in m6m
pub fn packed_mode(film_idx: usize, paper: u8) -> u8 {
    let f = &FILMS[film_idx];
    let k = films_of(f.kind).position(|(i, _)| i == film_idx).unwrap() as u8;
    match f.kind {
        FilmKind::Quattro => PACKED_QUATTRO0 + k,
        FilmKind::OpticalMono => PACKED_MONO0 + k,
        FilmKind::Reversal => PACKED_REV0 + k,
        FilmKind::Negative => PACKED_NEG0 + k * 8 + paper,
        FilmKind::BwSilver => PACKED_BW0 + k * 8 + paper,
        FilmKind::SdLut => PACKED_SD0 + paper,
        FilmKind::FpColor => PACKED_FP0 + k,
        FilmKind::Duotone => PACKED_DUOTONE0 + paper,
        FilmKind::TopMono => PACKED_BTOP,
    }
}

pub const PACKED_QUATTRO0: u8 = 9;
pub const PACKED_MONO0: u8 = 14;
pub const PACKED_REV0: u8 = 19;
pub const PACKED_NEG0: u8 = 23;
pub const PACKED_BW0: u8 = 151;
pub const PACKED_SD0: u8 = 191;
pub const PACKED_NEG_FLAT0: u8 = 199;
pub const PACKED_BW_FLAT0: u8 = 215;
pub const PACKED_FP0: u8 = 220;
pub const PACKED_DUOTONE0: u8 = 225;
pub const PACKED_DUOTONE_END: u8 = 232;
pub const PACKED_BTOP: u8 = 233;
pub const PACKED_MAX: u8 = 233;

/// packed mode for paperless negative output (Flat Scan / Raw Negative)
pub fn packed_flat_mode(film_idx: usize) -> Option<u8> {
    let f = &FILMS[film_idx];
    let k = films_of(f.kind).position(|(i, _)| i == film_idx).unwrap() as u8;
    match f.kind {
        FilmKind::Negative => Some(PACKED_NEG_FLAT0 + k),
        FilmKind::BwSilver => Some(PACKED_BW_FLAT0 + k),
        _ => None,
    }
}

/// q7 r/g/b luma weights for optical-filter mono (true, #8, #21, #25, #11)
pub const MONO_FILTER_Q7: [(i16, i16, i16); 5] = [(26, 51, 51), (46, 58, 24), (60, 52, 16), (72, 46, 10), (22, 82, 24)];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_layout_is_dense() {
        assert_eq!(FILMS.len(), 43);
        // Sigma digital/Quattro/fp/BF modes sit together before True Mono and analog film stocks
        assert_eq!(film("teal-and-orange").unwrap().0, 4);
        assert_eq!(film("powder-blue").unwrap().0, 5);
        assert_eq!(film("warm-gold").unwrap().0, 6);
        assert_eq!(film("rich").unwrap().0, 7);
        assert_eq!(film("calm").unwrap().0, 8);
        assert_eq!(film("709-look").unwrap().0, 9);
        assert_eq!(film("duotone").unwrap().0, 10);
        assert_eq!(film("true-mono").unwrap().0, 11);
        assert_eq!(film("sd-custom-lut").unwrap().0, 41);
        assert_eq!(packed_mode(film("true-mono").unwrap().0, 0), PACKED_MONO0);
        assert_eq!(packed_mode(film("velvia-100").unwrap().0, 0), PACKED_REV0);
        assert_eq!(packed_mode(film("portra-160").unwrap().0, 0), PACKED_NEG0);
        assert_eq!(packed_mode(film("fujicolor-c200").unwrap().0, 7), PACKED_BW0 - 1);
        assert_eq!(packed_mode(film("kodak-trix-400").unwrap().0, 0), PACKED_BW0);
        assert_eq!(packed_mode(film("rollei-retro-80s").unwrap().0, 7), PACKED_SD0 - 1);
        assert_eq!(packed_mode(film("sd-custom-lut").unwrap().0, 7), PACKED_NEG_FLAT0 - 1);
        assert_eq!(packed_flat_mode(film("portra-160").unwrap().0), Some(PACKED_NEG_FLAT0));
        assert_eq!(packed_flat_mode(film("fujicolor-c200").unwrap().0), Some(PACKED_BW_FLAT0 - 1));
        assert_eq!(packed_flat_mode(film("kodak-trix-400").unwrap().0), Some(PACKED_BW_FLAT0));
        assert_eq!(packed_flat_mode(film("rollei-retro-80s").unwrap().0), Some(PACKED_FP0 - 1));
        assert_eq!(packed_flat_mode(film("velvia-100").unwrap().0), None);
        assert_eq!(packed_mode(film("powder-blue").unwrap().0, 0), PACKED_FP0);
        assert_eq!(packed_mode(film("warm-gold").unwrap().0, 0), PACKED_FP0 + 1);
        assert_eq!(packed_mode(film("rich").unwrap().0, 0), PACKED_FP0 + 2);
        assert_eq!(packed_mode(film("calm").unwrap().0, 0), PACKED_FP0 + 3);
        assert_eq!(packed_mode(film("709-look").unwrap().0, 0), PACKED_FP0 + 4);
        assert_eq!(packed_mode(film("duotone").unwrap().0, 0), PACKED_DUOTONE0);
        assert_eq!(packed_mode(film("duotone").unwrap().0, 7), PACKED_DUOTONE_END);
        assert_eq!(packed_flat_mode(film("duotone").unwrap().0), None);
        assert_eq!(film("btop").unwrap().0, 42);
        assert_eq!(packed_mode(film("btop").unwrap().0, 0), PACKED_BTOP);
        assert_eq!(PACKED_BTOP, PACKED_MAX);
        assert_eq!(packed_flat_mode(film("btop").unwrap().0), None);
    }
}
