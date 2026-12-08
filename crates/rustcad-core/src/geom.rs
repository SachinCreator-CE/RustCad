//! 2D geometry kernel: vectors, boxes, affine transforms, shapes,
//! intersections, offset and trim.

use std::ops::{Add, Mul, Neg, Sub};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct V2 {
    pub x: f64,
    pub y: f64,
}

pub const fn v2(x: f64, y: f64) -> V2 {
    V2 { x, y }
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        v2(self.x + o.x, self.y + o.y)
    }
}
impl Sub for V2 {
    type Output = V2;
    fn sub(self, o: V2) -> V2 {
        v2(self.x - o.x, self.y - o.y)
    }
}
impl Mul<f64> for V2 {
    type Output = V2;
    fn mul(self, k: f64) -> V2 {
        v2(self.x * k, self.y * k)
    }
}
impl Neg for V2 {
    type Output = V2;
    fn neg(self) -> V2 {
        v2(-self.x, -self.y)
    }
}

impl V2 {
    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }
    pub fn dot(self, o: V2) -> f64 {
        self.x * o.x + self.y * o.y
    }
    pub fn cross(self, o: V2) -> f64 {
        self.x * o.y - self.y * o.x
    }
    pub fn norm(self) -> V2 {
        let l = self.len();
        if l < 1e-15 {
            V2::default()
        } else {
            self * (1.0 / l)
        }
    }
    /// Left-hand normal (rotated +90°).
    pub fn perp(self) -> V2 {
        v2(-self.y, self.x)
    }
    /// Angle in degrees, normalized to [0, 360).
    pub fn ang(self) -> f64 {
        norm_deg(self.y.atan2(self.x).to_degrees())
    }
    pub fn dist(self, o: V2) -> f64 {
        (self - o).len()
    }
    pub fn lerp(self, o: V2, t: f64) -> V2 {
        self + (o - self) * t
    }
}

pub fn polar(r: f64, deg: f64) -> V2 {
    let a = deg.to_radians();
    v2(r * a.cos(), r * a.sin())
}

/// Distance between text lines, in text heights (AutoCAD MTEXT default 5/3).
pub const TEXT_LINE_PITCH: f64 = 5.0 / 3.0;

/// Font size of drawn text in text heights: previews draw Ubuntu Light at
/// this em, whose capitals stand about one text height tall.
pub const TEXT_EM: f64 = 1.42;

/// Advance widths of the preview font, Ubuntu Light, in thousandths of an
/// em, for every character it maps: runs of consecutive code points as
/// (first code point, index of its width in `FONT_ADVANCE`), each run
/// ending where the next one's widths begin. Read from the font's own
/// tables; the test `text_width_table_matches_the_drawn_font` checks them.
const FONT_RUNS: [(u32, u16); 80] = [
    (0x0, 0), (0x8, 1), (0xd, 3), (0x1d, 4), (0x20, 5), (0xa0, 100), (0x292, 532), (0x2bc, 533), (0x2c6, 534), (0x2c9, 536), (0x2d8, 537),
    (0x311, 543), (0x384, 544), (0x388, 547), (0x38c, 550), (0x38e, 551), (0x3a3, 571), (0x400, 615), (0x462, 711), (0x472, 713), (0x48a, 717),
    (0x1e80, 829), (0x1ef2, 835), (0x1f00, 837), (0x1f18, 859), (0x1f20, 865), (0x1f48, 903), (0x1f50, 909), (0x1f59, 917), (0x1f5b, 918),
    (0x1f5d, 919), (0x1f5f, 920), (0x1f80, 951), (0x1fb6, 1004), (0x1fc6, 1019), (0x1fd6, 1033), (0x1fdd, 1039), (0x1ff2, 1058), (0x1ff6, 1061),
    (0x2013, 1070), (0x2018, 1073), (0x201c, 1076), (0x2020, 1079), (0x2026, 1082), (0x2030, 1083), (0x2039, 1084), (0x2044, 1086), (0x2070, 1087),
    (0x2074, 1088), (0x2080, 1094), (0x20ac, 1104), (0x20ae, 1105), (0x20b4, 1106), (0x20b9, 1107), (0x2113, 1108), (0x2116, 1109), (0x2122, 1110),
    (0x2126, 1111), (0x212e, 1112), (0x2153, 1113), (0x2202, 1125), (0x2206, 1126), (0x220f, 1127), (0x2211, 1128), (0x2215, 1130), (0x2219, 1131),
    (0x221e, 1133), (0x222b, 1134), (0x2248, 1135), (0x2260, 1136), (0x2264, 1137), (0x25ca, 1139), (0xe0ff, 1140), (0xeffd, 1141), (0xf000, 1142),
    (0xf0ff, 1145), (0xf200, 1146), (0xf506, 1147), (0xf800, 1159), (0xfb00, 1189),
];

const FONT_ADVANCE: [u16; 1194] = [
    0, 0, 228, 228, 0, 228, 274, 392, 653, 564, 831, 648, 240, 310, 310, 472, 564, 246, 282, 246, // U+0000
    359, 564, 564, 564, 564, 564, 564, 564, 564, 564, 564, 246, 246, 564, 564, 564, 380, 940, 641, 630, // U+002F
    609, 702, 555, 520, 658, 692, 248, 487, 599, 502, 865, 709, 774, 592, 774, 618, 517, 548, 680, 624, // U+0043
    921, 608, 569, 560, 310, 359, 310, 564, 490, 376, 509, 583, 460, 583, 548, 376, 573, 569, 237, 237, // U+0057
    495, 255, 863, 569, 582, 583, 583, 374, 428, 387, 569, 480, 775, 499, 474, 455, 319, 262, 319, 564, // U+006B
    228, 274, 564, 564, 564, 564, 262, 482, 376, 826, 386, 452, 564, 282, 826, 376, 318, 564, 359, 359, // U+00A0
    376, 575, 616, 246, 376, 359, 437, 452, 874, 874, 874, 380, 641, 641, 641, 641, 641, 641, 915, 609, // U+00B4
    555, 555, 555, 555, 248, 248, 248, 248, 716, 709, 774, 774, 774, 774, 774, 564, 774, 680, 680, 680, // U+00C8
    680, 569, 593, 596, 509, 509, 509, 509, 509, 509, 854, 460, 548, 548, 548, 548, 237, 237, 237, 237, // U+00DC
    578, 569, 582, 582, 582, 582, 582, 564, 582, 569, 569, 569, 569, 474, 583, 474, 641, 509, 641, 509, // U+00F0
    641, 509, 609, 460, 609, 460, 609, 460, 609, 460, 702, 615, 716, 583, 555, 548, 555, 548, 555, 548, // U+0104
    555, 548, 555, 548, 658, 573, 658, 573, 658, 573, 658, 573, 692, 569, 720, 569, 248, 237, 248, 237, // U+0118
    248, 237, 248, 237, 248, 237, 735, 474, 487, 237, 599, 495, 506, 502, 255, 502, 255, 502, 268, 502, // U+012C
    309, 516, 255, 709, 569, 709, 569, 709, 569, 569, 709, 569, 774, 582, 774, 582, 774, 582, 990, 944, // U+0140
    618, 374, 618, 374, 618, 374, 517, 428, 517, 428, 517, 428, 517, 428, 548, 387, 548, 387, 548, 387, // U+0154
    680, 569, 680, 569, 680, 569, 680, 569, 680, 569, 680, 569, 921, 775, 569, 474, 569, 560, 455, 560, // U+0168
    455, 560, 455, 247, 583, 712, 612, 583, 583, 602, 604, 635, 490, 716, 784, 612, 583, 572, 555, 694, // U+017C
    552, 520, 376, 663, 624, 884, 362, 308, 650, 495, 260, 492, 965, 709, 568, 774, 774, 587, 1002, 799, // U+0190
    675, 583, 618, 517, 428, 552, 299, 387, 563, 387, 548, 693, 584, 780, 681, 654, 553, 560, 455, 545, // U+01A4
    546, 459, 452, 525, 539, 490, 449, 566, 262, 446, 569, 274, 1262, 1157, 1038, 1017, 739, 492, 1196, 946, // U+01B8
    806, 641, 509, 248, 237, 774, 582, 680, 569, 680, 569, 680, 569, 680, 569, 680, 569, 548, 641, 509, // U+01CC
    641, 509, 915, 854, 690, 587, 658, 573, 599, 495, 774, 582, 774, 582, 545, 454, 237, 1262, 1157, 1038, // U+01E0
    658, 573, 1047, 630, 709, 569, 641, 509, 915, 854, 774, 582, 641, 509, 641, 509, 555, 548, 555, 548, // U+01F4
    248, 237, 248, 237, 774, 582, 774, 582, 618, 374, 618, 374, 680, 569, 680, 569, 517, 428, 548, 387, // U+0208
    524, 417, 692, 569, 664, 706, 654, 588, 560, 455, 641, 509, 555, 548, 774, 582, 774, 582, 774, 582, // U+021C
    774, 582, 569, 474, 357, 698, 388, 237, 929, 929, 641, 627, 473, 516, 579, 428, 454, 473, 406, 644, // U+0230
    698, 624, 568, 548, 504, 267, 789, 583, 632, 382, 589, 506, 454, 376, 376, 376, 376, 376, 376, 376, // U+0244
    376, 376, 376, 376, 376, 376, 641, 618, 760, 316, 799, 695, 805, 253, 641, 630, 482, 630, 555, 560, // U+02DB
    692, 774, 248, 599, 624, 865, 709, 551, 774, 685, 592, 552, 548, 569, 860, 608, 802, 780, 248, 569, // U+0397
    598, 498, 568, 253, 568, 598, 599, 472, 582, 498, 423, 568, 594, 253, 506, 492, 575, 480, 459, 582, // U+03AC
    571, 588, 449, 607, 428, 568, 758, 499, 760, 835, 253, 568, 582, 568, 835, 555, 555, 724, 482, 609, // U+03C0
    517, 248, 248, 487, 1019, 1031, 729, 599, 709, 551, 685, 641, 612, 630, 482, 681, 555, 847, 555, 709, // U+0405
    709, 599, 680, 865, 692, 774, 685, 592, 609, 548, 551, 860, 608, 693, 609, 966, 974, 707, 822, 596, // U+0419
    604, 1012, 614, 509, 583, 546, 397, 574, 548, 727, 477, 588, 588, 506, 580, 723, 583, 582, 571, 583, // U+042D
    460, 434, 474, 754, 499, 575, 518, 805, 809, 579, 734, 512, 477, 782, 532, 548, 548, 569, 397, 477, // U+0441
    428, 237, 237, 237, 846, 849, 569, 506, 588, 474, 571, 716, 581, 774, 582, 736, 552, 717, 592, 610, // U+0455
    523, 592, 583, 482, 397, 496, 398, 601, 533, 864, 741, 555, 477, 628, 529, 662, 589, 613, 522, 710, // U+048D
    573, 700, 587, 803, 650, 1009, 855, 770, 594, 609, 460, 548, 434, 569, 480, 569, 480, 618, 500, 826, // U+04A1
    660, 617, 522, 625, 518, 620, 569, 814, 655, 814, 655, 248, 847, 727, 598, 531, 688, 580, 692, 583, // U+04B5
    700, 587, 609, 518, 873, 726, 237, 641, 509, 641, 509, 915, 854, 555, 548, 694, 548, 694, 548, 847, // U+04C9
    727, 555, 477, 545, 454, 709, 588, 709, 588, 774, 582, 774, 582, 774, 582, 604, 477, 551, 474, 551, // U+04DD
    474, 551, 474, 609, 518, 482, 397, 822, 734, 921, 775, 921, 775, 921, 775, 569, 474, 598, 598, 598, // U+04F1
    598, 598, 598, 598, 598, 641, 641, 757, 742, 701, 728, 639, 649, 498, 498, 498, 498, 498, 498, 618, // U+1F03
    618, 808, 793, 786, 813, 568, 568, 568, 568, 568, 568, 568, 568, 755, 755, 945, 930, 923, 950, 868, // U+1F19
    868, 253, 253, 253, 253, 253, 253, 253, 253, 311, 311, 501, 486, 479, 506, 424, 424, 582, 582, 582, // U+1F2F
    582, 582, 582, 784, 820, 1010, 995, 937, 964, 568, 568, 568, 568, 568, 568, 568, 568, 674, 838, 892, // U+1F43
    816, 835, 835, 835, 835, 835, 835, 835, 835, 790, 825, 1015, 1000, 942, 969, 868, 897, 598, 598, 498, // U+1F5F
    498, 568, 568, 253, 253, 582, 582, 568, 568, 835, 835, 598, 598, 598, 598, 598, 598, 598, 598, 896, // U+1F73
    896, 1012, 997, 956, 983, 894, 904, 568, 568, 568, 568, 568, 568, 568, 568, 1012, 1012, 1202, 1187, 1180, // U+1F89
    1207, 1125, 1125, 835, 835, 835, 835, 835, 835, 835, 835, 1047, 1082, 1272, 1257, 1199, 1226, 1125, 1154, 598, // U+1F9D
    598, 598, 598, 598, 598, 598, 641, 641, 639, 639, 896, 376, 376, 376, 376, 376, 568, 568, 568, 568, // U+1FB1
    568, 676, 676, 813, 813, 949, 376, 376, 376, 253, 253, 253, 253, 253, 253, 248, 248, 369, 369, 376, // U+1FC7
    376, 376, 568, 568, 568, 568, 588, 588, 568, 568, 569, 569, 711, 753, 655, 376, 376, 376, 835, 835, // U+1FDE
    835, 835, 835, 877, 830, 882, 836, 1037, 376, 376, 496, 996, 996, 230, 230, 230, 392, 392, 392, 469, // U+1FF4
    469, 360, 996, 1184, 275, 275, 148, 359, 359, 359, 359, 359, 359, 359, 359, 359, 359, 359, 359, 359, // U+2021
    359, 359, 359, 359, 564, 564, 564, 564, 418, 1097, 713, 780, 932, 866, 866, 866, 866, 866, 866, 866, // U+2086
    866, 866, 866, 866, 866, 584, 630, 682, 523, 564, 148, 246, 547, 572, 355, 564, 564, 564, 564, 548, // U+215A
    782, 1682, 977, 613, 631, 451, 3511, 866, 866, 866, 866, 866, 866, 866, 866, 866, 866, 866, 866, 564, // U+E0FF
    361, 488, 501, 533, 497, 541, 469, 546, 541, 359, 359, 359, 359, 359, 359, 359, 359, 359, 359, 359, // U+F801
    359, 359, 359, 359, 359, 359, 359, 359, 359, 752, 613, 631, 989, 1007, // U+F815
];

/// The preview font's advance for `c` in thousandths of an em, if it maps it.
fn font_advance(c: char) -> Option<u16> {
    let c = c as u32;
    let k = FONT_RUNS.partition_point(|r| r.0 <= c).checked_sub(1)?;
    let (first, at) = FONT_RUNS[k];
    let end = FONT_RUNS.get(k + 1).map_or(FONT_ADVANCE.len(), |r| usize::from(r.1));
    let i = usize::from(at) + (c - first) as usize;
    (i < end).then(|| FONT_ADVANCE[i])
}

/// Advance of one character in ems, as the previews draw it: invisible
/// formatting characters take no room, the font's own characters take its
/// advance, and of those it lacks, combining marks take none and the rest
/// a half em (a missing-glyph box, or a gap for whitespace and controls).
fn advance(c: char) -> f64 {
    let m = match font_advance(c) {
        _ if ignorable(c) => 0,
        Some(m) => m,
        None if combining(c) => 0,
        None => 500,
    };
    f64::from(m) / 1000.0
}

/// Invisible formatting characters (Unicode default-ignorables: general
/// category Cf, variation selectors, fillers): never drawn, no advance.
pub(crate) fn ignorable(ch: char) -> bool {
    matches!(ch as u32,
        0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F
        | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFF8
        | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
        // other Cf: Arabic, Syriac and Kaithi marks, Egyptian format controls
        || matches!(ch as u32, 0x0600..=0x0605 | 0x06DD | 0x070F | 0x0890 | 0x0891 | 0x08E2 | 0x110BD | 0x110CD | 0x13430..=0x1343F)
}

/// Combining marks (general category Mn, the common blocks): they sit on
/// the letter before them, so one the font lacks is left out, not boxed.
pub(crate) fn combining(ch: char) -> bool {
    matches!(ch as u32, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A | 0x064B..=0x065F
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF
        | 0x302A..=0x302D | 0x3099 | 0x309A | 0xFE20..=0xFE2F)
}

/// Width of the widest line of `s` at text height `h`, as the previews draw it.
pub fn text_width(s: &str, h: f64) -> f64 {
    s.lines().map(|l| l.chars().map(advance).sum::<f64>()).fold(0.0, f64::max) * TEXT_EM * h
}

pub fn norm_deg(a: f64) -> f64 {
    let r = a.rem_euclid(360.0);
    if r >= 360.0 - 1e-10 {
        0.0
    } else {
        r
    }
}

/// CCW sweep from a0 to a1 in degrees, in (0, 360].
pub fn sweep(a0: f64, a1: f64) -> f64 {
    let s = norm_deg(a1 - a0);
    if s < 1e-10 {
        360.0
    } else {
        s
    }
}

pub fn in_sweep(a: f64, a0: f64, a1: f64, eps: f64) -> bool {
    let s = sweep(a0, a1);
    let d = norm_deg(a - a0);
    d <= s + eps || d >= 360.0 - eps
}

// ---------------------------------------------------------------- BBox

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BBox {
    pub min: V2,
    pub max: V2,
}

impl Default for BBox {
    fn default() -> Self {
        Self::empty()
    }
}

impl BBox {
    pub fn empty() -> BBox {
        BBox {
            min: v2(f64::INFINITY, f64::INFINITY),
            max: v2(f64::NEG_INFINITY, f64::NEG_INFINITY),
        }
    }
    pub fn of(a: V2, b: V2) -> BBox {
        let mut bb = BBox::empty();
        bb.add(a);
        bb.add(b);
        bb
    }
    pub fn add(&mut self, p: V2) {
        self.min.x = self.min.x.min(p.x);
        self.min.y = self.min.y.min(p.y);
        self.max.x = self.max.x.max(p.x);
        self.max.y = self.max.y.max(p.y);
    }
    pub fn union(&mut self, o: &BBox) {
        if !o.is_empty() {
            self.add(o.min);
            self.add(o.max);
        }
    }
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }
    pub fn center(&self) -> V2 {
        self.min.lerp(self.max, 0.5)
    }
    pub fn size(&self) -> V2 {
        self.max - self.min
    }
    pub fn expand(self, d: f64) -> BBox {
        BBox {
            min: self.min - v2(d, d),
            max: self.max + v2(d, d),
        }
    }
    pub fn contains(&self, p: V2) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.y >= self.min.y && p.y <= self.max.y
    }
    pub fn contains_box(&self, o: &BBox) -> bool {
        !o.is_empty() && self.contains(o.min) && self.contains(o.max)
    }
    pub fn overlaps(&self, o: &BBox) -> bool {
        !(o.min.x > self.max.x || o.max.x < self.min.x || o.min.y > self.max.y || o.max.y < self.min.y)
    }
    pub fn corners(&self) -> [V2; 4] {
        [
            self.min,
            v2(self.max.x, self.min.y),
            self.max,
            v2(self.min.x, self.max.y),
        ]
    }
}

// -------------------------------------------------------------- Affine

/// p' = [a b; c d] p + t
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Affine {
    pub const ID: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

    pub fn translate(v: V2) -> Affine {
        Affine { tx: v.x, ty: v.y, ..Affine::ID }
    }
    /// Rotation by `deg` CCW; exact for multiples of 90 degrees, so a
    /// quarter turn and back gives the original coordinates bit for bit.
    pub fn rotate(deg: f64) -> Affine {
        let q = deg / 90.0;
        let (s, c) = if q == q.round() && q.abs() < 1e15 {
            [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)][(q as i64).rem_euclid(4) as usize]
        } else {
            deg.to_radians().sin_cos()
        };
        Affine { a: c, b: -s, c: s, d: c, tx: 0.0, ty: 0.0 }
    }
    pub fn scale_xy(sx: f64, sy: f64) -> Affine {
        Affine { a: sx, d: sy, ..Affine::ID }
    }
    pub fn rotate_about(c: V2, deg: f64) -> Affine {
        Affine::translate(-c).then(&Affine::rotate(deg)).then(&Affine::translate(c))
    }
    pub fn scale_about(c: V2, f: f64) -> Affine {
        Affine::translate(-c).then(&Affine::scale_xy(f, f)).then(&Affine::translate(c))
    }
    /// Reflection across the line through p1 and p2.
    pub fn mirror(p1: V2, p2: V2) -> Affine {
        let u = (p2 - p1).norm();
        let r = Affine {
            a: 2.0 * u.x * u.x - 1.0,
            b: 2.0 * u.x * u.y,
            c: 2.0 * u.x * u.y,
            d: 2.0 * u.y * u.y - 1.0,
            tx: 0.0,
            ty: 0.0,
        };
        Affine::translate(-p1).then(&r).then(&Affine::translate(p1))
    }
    /// Apply `self` first, then `o`.
    pub fn then(&self, o: &Affine) -> Affine {
        let s = self;
        Affine {
            a: o.a * s.a + o.b * s.c,
            b: o.a * s.b + o.b * s.d,
            c: o.c * s.a + o.d * s.c,
            d: o.c * s.b + o.d * s.d,
            tx: o.a * s.tx + o.b * s.ty + o.tx,
            ty: o.c * s.tx + o.d * s.ty + o.ty,
        }
    }
    pub fn apply(&self, p: V2) -> V2 {
        v2(self.a * p.x + self.b * p.y + self.tx, self.c * p.x + self.d * p.y + self.ty)
    }
    pub fn det(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }
    /// If this is a similarity, returns (scale, rotation deg, reflected).
    pub fn similarity(&self) -> Option<(f64, f64, bool)> {
        let det = self.det();
        if det.abs() < 1e-18 {
            return None;
        }
        let s = det.abs().sqrt();
        let tol = 1e-9 * s.max(1.0);
        let th = self.c.atan2(self.a).to_degrees();
        if det > 0.0 && (self.a - self.d).abs() < tol && (self.b + self.c).abs() < tol {
            Some((s, th, false))
        } else if det < 0.0 && (self.a + self.d).abs() < tol && (self.b - self.c).abs() < tol {
            Some((s, th, true))
        } else {
            None
        }
    }
}

// --------------------------------------------------------------- Shape

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Line { a: V2, b: V2 },
    Circle { c: V2, r: f64 },
    /// CCW from a0 to a1, degrees.
    Arc { c: V2, r: f64, a0: f64, a1: f64 },
    Poly { pts: Vec<V2>, closed: bool },
    /// Baseline-left insertion point, height, rotation in degrees.
    Text { p: V2, h: f64, rot: f64, s: String },
    /// Solid fill bounded by closed loops (even-odd: a loop inside another is a hole).
    Hatch { loops: Vec<Vec<V2>> },
    /// Aligned dimension of a..b; its line sits `off` to the left of a->b, text height h.
    Dim { a: V2, b: V2, off: f64, h: f64 },
    /// 3D solid; the 2D drawing shows its top-view outlines.
    Solid(Box<crate::solid::Solid>),
}

/// Primitive curve piece used for intersection, snapping and picking.
#[derive(Clone, Copy, Debug)]
pub enum Piece {
    Seg(V2, V2),
    Arc { c: V2, r: f64, a0: f64, a1: f64, full: bool },
}

const ANG_EPS: f64 = 1e-6;

impl Piece {
    pub fn nearest(&self, p: V2) -> V2 {
        match *self {
            Piece::Seg(a, b) => {
                let d = b - a;
                let l2 = d.dot(d);
                if l2 < 1e-24 {
                    a
                } else {
                    a + d * ((p - a).dot(d) / l2).clamp(0.0, 1.0)
                }
            }
            Piece::Arc { c, r, a0, a1, full } => {
                let v = p - c;
                let ang = if v.len() < 1e-15 { a0 } else { v.ang() };
                if full || in_sweep(ang, a0, a1, 0.0) {
                    c + polar(r, ang)
                } else {
                    let s = c + polar(r, a0);
                    let e = c + polar(r, a1);
                    if s.dist(p) <= e.dist(p) {
                        s
                    } else {
                        e
                    }
                }
            }
        }
    }
    pub fn bbox(&self) -> BBox {
        match *self {
            Piece::Seg(a, b) => BBox::of(a, b),
            Piece::Arc { c, r, a0, a1, full } => arc_bbox(c, r, a0, a1, full),
        }
    }
    fn on_arc(&self, p: V2) -> bool {
        match *self {
            Piece::Arc { c, a0, a1, full, .. } => full || in_sweep((p - c).ang(), a0, a1, ANG_EPS),
            _ => true,
        }
    }
}

fn arc_bbox(c: V2, r: f64, a0: f64, a1: f64, full: bool) -> BBox {
    if full {
        return BBox::of(c - v2(r, r), c + v2(r, r));
    }
    let mut bb = BBox::of(c + polar(r, a0), c + polar(r, a0 + sweep(a0, a1)));
    for k in 0..4 {
        let a = 90.0 * k as f64;
        if in_sweep(a, a0, a1, 0.0) {
            bb.add(c + polar(r, a));
        }
    }
    bb
}

pub fn poly_segs(pts: &[V2], closed: bool) -> Vec<(V2, V2)> {
    let mut v = Vec::with_capacity(pts.len());
    let n = pts.len();
    if n < 2 {
        return v;
    }
    for i in 0..n - 1 {
        if pts[i].dist(pts[i + 1]) > 1e-12 {
            v.push((pts[i], pts[i + 1]));
        }
    }
    if closed && pts[n - 1].dist(pts[0]) > 1e-12 {
        v.push((pts[n - 1], pts[0]));
    }
    v
}

/// Number of segments needed to draw an arc within `tol` of the true curve.
pub fn arc_steps(r: f64, sweep_deg: f64, tol: f64) -> usize {
    let step = if r <= tol { 30.0 } else { (2.0 * (1.0 - tol / r).acos()).to_degrees() };
    ((sweep_deg / step.clamp(0.5, 15.0)).ceil() as usize).clamp(2, 2880)
}

pub fn arc_points(c: V2, r: f64, a0: f64, sw: f64, n: usize) -> Vec<V2> {
    (0..=n).map(|k| c + polar(r, a0 + sw * k as f64 / n as f64)).collect()
}

impl Shape {
    pub fn kind(&self) -> &'static str {
        match self {
            Shape::Line { .. } => "L",
            Shape::Circle { .. } => "C",
            Shape::Arc { .. } => "A",
            Shape::Poly { .. } => "PL",
            Shape::Text { .. } => "T",
            Shape::Hatch { .. } => "H",
            Shape::Dim { .. } => "DIM",
            Shape::Solid(_) => "S",
        }
    }

    /// The plain 2D parts of compound shapes (dimension lines and text,
    /// a solid's outlines); None for simple shapes.
    pub fn flat(&self) -> Option<Vec<Shape>> {
        match self {
            Shape::Dim { a, b, off, h } => Some(dim_parts(*a, *b, *off, *h)),
            Shape::Solid(s) => Some(s.plan()),
            _ => None,
        }
    }

    pub fn pieces(&self, out: &mut Vec<Piece>) {
        match self {
            Shape::Line { a, b } => out.push(Piece::Seg(*a, *b)),
            Shape::Circle { c, r } => out.push(Piece::Arc { c: *c, r: *r, a0: 0.0, a1: 360.0, full: true }),
            Shape::Arc { c, r, a0, a1 } => out.push(Piece::Arc { c: *c, r: *r, a0: *a0, a1: *a1, full: false }),
            Shape::Poly { pts, closed } => {
                for (a, b) in poly_segs(pts, *closed) {
                    out.push(Piece::Seg(a, b))
                }
            }
            Shape::Text { .. } => {}
            Shape::Hatch { loops } => {
                for l in loops {
                    for (a, b) in poly_segs(l, true) {
                        out.push(Piece::Seg(a, b))
                    }
                }
            }
            Shape::Dim { .. } | Shape::Solid(_) => {
                for part in self.flat().unwrap_or_default() {
                    part.pieces(out);
                }
            }
        }
    }

    pub fn piece_vec(&self) -> Vec<Piece> {
        let mut v = Vec::new();
        self.pieces(&mut v);
        v
    }

    /// Finite, non-degenerate geometry that the command language can express.
    /// Every edit and import is checked against this, so a saved file always loads.
    pub fn is_valid(&self) -> bool {
        let f = |p: &V2| p.x.is_finite() && p.y.is_finite() && p.x.abs() < 1e15 && p.y.abs() < 1e15;
        let len = |r: f64| r.is_finite() && r > 1e-12 && r < 1e15;
        match self {
            Shape::Line { a, b } => f(a) && f(b) && a.dist(*b) >= 1e-12,
            Shape::Circle { c, r } => f(c) && len(*r),
            Shape::Arc { c, r, a0, a1 } => f(c) && len(*r) && a0.is_finite() && a1.is_finite() && (a0 - a1).abs() >= 1e-9,
            Shape::Poly { pts, .. } => pts.len() >= 2 && pts.iter().all(f),
            Shape::Text { p, h, rot, s } => f(p) && len(*h) && rot.is_finite() && !s.trim().is_empty(),
            Shape::Hatch { loops } => !loops.is_empty() && loops.iter().all(|l| l.len() >= 3 && l.iter().all(f)) && hatch_area(loops) > 1e-18,
            Shape::Dim { a, b, off, h } => f(a) && f(b) && a.dist(*b) >= 1e-12 && off.is_finite() && off.abs() < 1e15 && len(*h),
            Shape::Solid(s) => s.is_valid() && solid_save_error(s).is_none(),
        }
    }

    /// Text box corners (bottom-left, CCW), as wide as the previews draw the
    /// widest line. `p` is the first line's baseline start; further lines go
    /// down by `TEXT_LINE_PITCH * h`.
    pub fn text_corners(&self) -> Option<[V2; 4]> {
        if let Shape::Text { p, h, rot, s } = self {
            let rows = s.lines().count().max(1);
            let w = text_width(s, *h).max(advance(' ') * TEXT_EM * h);
            let dir = polar(1.0, *rot);
            let up = polar(1.0, rot + 90.0);
            let lo = *p - up * (TEXT_LINE_PITCH * h * (rows - 1) as f64);
            Some([lo, lo + dir * w, *p + dir * w + up * *h, *p + up * *h])
        } else {
            None
        }
    }

    pub fn bbox(&self) -> BBox {
        match self {
            Shape::Line { a, b } => BBox::of(*a, *b),
            Shape::Circle { c, r } => arc_bbox(*c, *r, 0.0, 360.0, true),
            Shape::Arc { c, r, a0, a1 } => arc_bbox(*c, *r, *a0, *a1, false),
            Shape::Poly { pts, .. } => {
                let mut bb = BBox::empty();
                for p in pts {
                    bb.add(*p);
                }
                bb
            }
            Shape::Hatch { loops } => {
                let mut bb = BBox::empty();
                for p in loops.iter().flatten() {
                    bb.add(*p);
                }
                bb
            }
            Shape::Text { .. } => {
                let mut bb = BBox::empty();
                for p in self.text_corners().unwrap() {
                    bb.add(p);
                }
                bb
            }
            Shape::Dim { a, b, .. } => {
                // the measured points too: extension lines stop short of them
                let mut bb = BBox::empty();
                bb.add(*a);
                bb.add(*b);
                for part in self.flat().unwrap_or_default() {
                    bb.union(&part.bbox());
                }
                bb
            }
            Shape::Solid(s) => s.bbox3().to_2d(),
        }
    }

    /// Box around everything drawn for the shape. Same as `bbox` except for
    /// solids, whose plan also shows the outlines of parts that were cut
    /// away (a subtracted cylinder's whole circle), outside the material.
    pub fn draw_bbox(&self) -> BBox {
        let mut bb = self.bbox();
        if let Shape::Solid(_) = self {
            for part in self.flat().unwrap_or_default() {
                bb.union(&part.bbox());
            }
        }
        bb
    }

    /// Closest point on the curve(s). Text returns its nearest box point.
    pub fn nearest(&self, p: V2) -> Option<V2> {
        let pieces = match self.text_corners() {
            Some(c) => (0..4).map(|i| Piece::Seg(c[i], c[(i + 1) % 4])).collect(),
            None => self.piece_vec(),
        };
        pieces
            .iter()
            .map(|pc| pc.nearest(p))
            .min_by(|a, b| a.dist(p).total_cmp(&b.dist(p)))
    }

    pub fn dist_to(&self, p: V2) -> f64 {
        if let Some(parts) = self.flat() {
            return parts.iter().map(|s| s.dist_to(p)).fold(f64::INFINITY, f64::min);
        }
        if let Some(c) = self.text_corners() {
            if point_in_poly(p, &c) {
                return 0.0;
            }
        }
        if let Shape::Hatch { loops } = self {
            if loops.iter().filter(|l| point_in_poly(p, l)).count() % 2 == 1 {
                return 0.0;
            }
        }
        self.nearest(p).map_or(f64::INFINITY, |q| q.dist(p))
    }

    pub fn transform(&self, t: &Affine) -> Shape {
        match self {
            Shape::Line { a, b } => Shape::Line { a: t.apply(*a), b: t.apply(*b) },
            Shape::Hatch { loops } => Shape::Hatch { loops: loops.iter().map(|l| l.iter().map(|p| t.apply(*p)).collect()).collect() },
            Shape::Poly { pts, closed } => Shape::Poly { pts: pts.iter().map(|p| t.apply(*p)).collect(), closed: *closed },
            Shape::Circle { c, r } => match t.similarity() {
                Some((s, _, _)) => Shape::Circle { c: t.apply(*c), r: r * s },
                None => {
                    let mut pts = arc_points(*c, *r, 0.0, 360.0, 72);
                    pts.pop();
                    Shape::Poly { pts: pts.into_iter().map(|p| t.apply(p)).collect(), closed: true }
                }
            },
            Shape::Arc { c, r, a0, a1 } => match t.similarity() {
                Some((s, th, refl)) => {
                    let (b0, b1) = if refl { (th - a1, th - a0) } else { (a0 + th, a1 + th) };
                    Shape::Arc { c: t.apply(*c), r: r * s, a0: norm_deg(b0), a1: norm_deg(b1) }
                }
                None => {
                    let sw = sweep(*a0, *a1);
                    let pts = arc_points(*c, *r, *a0, sw, arc_steps(*r, sw, r * 1e-3));
                    Shape::Poly { pts: pts.into_iter().map(|p| t.apply(p)).collect(), closed: false }
                }
            },
            Shape::Dim { a, b, off, h } => {
                let (sc, refl) = match t.similarity() {
                    Some((s, _, r)) => (s, r),
                    None => (t.det().abs().sqrt(), t.det() < 0.0),
                };
                Shape::Dim { a: t.apply(*a), b: t.apply(*b), off: if refl { -off * sc } else { off * sc }, h: h * sc }
            }
            Shape::Solid(s) => Shape::Solid(Box::new(s.transform2(t))),
            Shape::Text { p, h, rot, s } => {
                // A stretch (say a block inserted with unequal x and y
                // scales) turns the text with its baseline, and mirrors it
                // only if it flips orientation.
                let (sc, th, refl) = t.similarity().unwrap_or_else(|| {
                    let (s, c) = rot.to_radians().sin_cos();
                    let base = v2(t.a * c + t.b * s, t.c * c + t.d * s);
                    (t.det().abs().sqrt(), base.ang() - rot, t.det() < 0.0)
                });
                // Mirrored text stays readable (rot kept), so moving only its
                // start would leave the box on the wrong side of the mirror:
                // centre the readable box on the mirror image of the old one.
                let np = match self.text_corners() {
                    Some(k) if refl => {
                        let c = (k[0] + k[2]) * 0.5;
                        t.apply(c) - (c - *p) * sc
                    }
                    _ => t.apply(*p),
                };
                Shape::Text {
                    p: np,
                    h: h * sc,
                    rot: if refl { *rot } else { norm_deg(rot + th) },
                    s: s.clone(),
                }
            }
        }
    }

    /// Flatten curves into polylines with max deviation `tol`. Text yields nothing.
    pub fn polylines(&self, tol: f64) -> Vec<Vec<V2>> {
        match self {
            Shape::Line { a, b } => vec![vec![*a, *b]],
            Shape::Circle { c, r } => vec![arc_points(*c, *r, 0.0, 360.0, arc_steps(*r, 360.0, tol))],
            Shape::Arc { c, r, a0, a1 } => {
                let sw = sweep(*a0, *a1);
                vec![arc_points(*c, *r, *a0, sw, arc_steps(*r, sw, tol))]
            }
            Shape::Poly { pts, closed } => {
                let mut v = pts.clone();
                if *closed && pts.len() > 2 {
                    v.push(pts[0]);
                }
                vec![v]
            }
            Shape::Text { .. } => vec![],
            Shape::Dim { .. } | Shape::Solid(_) => self.flat().unwrap_or_default().iter().flat_map(|s| s.polylines(tol)).collect(),
            Shape::Hatch { loops } => loops
                .iter()
                .map(|l| {
                    let mut v = l.clone();
                    v.push(l[0]);
                    v
                })
                .collect(),
        }
    }

    pub fn length(&self) -> f64 {
        match self {
            Shape::Line { a, b } => a.dist(*b),
            Shape::Circle { r, .. } => std::f64::consts::TAU * r,
            Shape::Arc { r, a0, a1, .. } => sweep(*a0, *a1).to_radians() * r,
            Shape::Poly { pts, closed } => poly_segs(pts, *closed).iter().map(|(a, b)| a.dist(*b)).sum(),
            Shape::Text { .. } | Shape::Solid(_) => 0.0,
            Shape::Dim { a, b, .. } => a.dist(*b),
            Shape::Hatch { loops } => loops.iter().map(|l| poly_segs(l, true).iter().map(|(a, b)| a.dist(*b)).sum::<f64>()).sum(),
        }
    }

    /// Enclosed area for closed shapes.
    pub fn area(&self) -> Option<f64> {
        match self {
            Shape::Circle { r, .. } => Some(std::f64::consts::PI * r * r),
            Shape::Poly { pts, closed: true } => Some(shoelace(pts).abs() / 2.0),
            Shape::Hatch { loops } => Some(hatch_area(loops)),
            _ => None,
        }
    }
}

/// Why a solid could not be saved, if it couldn't: its expression (the .rcad
/// text) must read back to the very same text. Booleans built from solids
/// that are themselves booleans nest one level deeper each time, and the
/// expression reader stops at a fixed depth and term count.
pub fn solid_save_error(s: &crate::solid::Solid) -> Option<String> {
    let text = s.expr(crate::fmt::EXACT);
    match crate::solid::parse(&text, &|r| Err(format!("unexpected reference {r}"))) {
        Ok(back) if back == *s || back.expr(crate::fmt::EXACT) == text => None,
        Ok(_) => Some("its expression does not read back the same".into()),
        Err(e) => Some(e),
    }
}

/// Lines and label of an aligned dimension: extension lines, the dimension
/// line with architectural ticks, and the measured length above it, upright.
pub fn dim_parts(a: V2, b: V2, off: f64, h: f64) -> Vec<Shape> {
    let d = b - a;
    let l = d.len();
    if l < 1e-12 {
        return vec![];
    }
    let u = d * (1.0 / l);
    let n = u.perp();
    let (a2, b2) = (a + n * off, b + n * off);
    let s = if off >= 0.0 { 1.0 } else { -1.0 };
    let (gap, over) = (h * 0.4, h * 0.6);
    let mut v = Vec::with_capacity(6);
    if off.abs() > gap {
        v.push(Shape::Line { a: a + n * (s * gap), b: a2 + n * (s * over) });
        v.push(Shape::Line { a: b + n * (s * gap), b: b2 + n * (s * over) });
    }
    v.push(Shape::Line { a: a2, b: b2 });
    let t = (u + n).norm() * (h * 0.5);
    v.push(Shape::Line { a: a2 - t, b: a2 + t });
    v.push(Shape::Line { a: b2 - t, b: b2 + t });
    let label = crate::fmt::num(l, 2);
    let (ru, rn) = if u.x < -1e-9 || (u.x.abs() <= 1e-9 && u.y < 0.0) { (-u, -n) } else { (u, n) };
    let w = text_width(&label, h);
    let p = a2.lerp(b2, 0.5) + rn * (h * 0.35) - ru * (w / 2.0);
    v.push(Shape::Text { p, h, rot: ru.ang(), s: label });
    v
}

/// Most times the edges of one hatch may cross each other. Every crossing
/// costs a few trapezoids, so this bounds the time and memory a fill takes;
/// hatches over it are refused (see `hatch_error`).
pub const MAX_HATCH_CROSSINGS: usize = 250_000;

/// Extra sweep steps one hatch may take beyond 16 per edge: a step is a
/// crossing or a filled span re-paired. Edges that never cross need at most
/// a few per edge, so only crossings (a horizontal edge crossed by many
/// others flips the pairing of every span it spans) can use this up.
pub const MAX_HATCH_WORK: usize = 40_000_000;

/// Split an even-odd filled region into horizontal trapezoids
/// `[bottom-left, bottom-right, top-right, top-left]`, each with left <= right
/// at both ends and none of zero width. Used to draw fills where only convex
/// shapes can be filled and to export them as DXF SOLIDs. A hatch too
/// complex to fill (`hatch_error`) yields none.
pub fn trapezoids(loops: &[Vec<V2>]) -> Vec<[V2; 4]> {
    let mut out = Vec::new();
    if sweep_trapezoids(loops, |q| out.push(q)).is_err() {
        out.clear();
    }
    out
}

/// Filled (even-odd) area of a hatch; 0 when it is too complex to fill
/// (`hatch_error`), so such a hatch is never valid.
pub fn hatch_area(loops: &[Vec<V2>]) -> f64 {
    let mut a = 0.0;
    let ok = sweep_trapezoids(loops, |q| a += 0.5 * ((q[1].x - q[0].x) + (q[2].x - q[3].x)) * (q[3].y - q[0].y));
    if ok.is_ok() {
        a
    } else {
        0.0
    }
}

/// Why a hatch boundary is too complex to fill, if it is: its edges cross
/// more than `MAX_HATCH_CROSSINGS` times, or their crossings would take the
/// sweep more than `MAX_HATCH_WORK` extra steps. Never for a hatch whose
/// edges do not cross, however large or however turned.
pub fn hatch_error(loops: &[Vec<V2>]) -> Option<String> {
    sweep_trapezoids(loops, |_| {}).err()
}

/// Order-preserving map of a height to an integer, for the event queue.
fn y_key(y: f64) -> u64 {
    let b = y.to_bits();
    if b >> 63 == 1 {
        !b
    } else {
        b | 1 << 63
    }
}

fn y_unkey(k: u64) -> f64 {
    f64::from_bits(if k >> 63 == 1 { k & !(1 << 63) } else { !k })
}

/// The sweep behind `trapezoids` and `hatch_area`. It runs upward through
/// the vertex heights and the heights where edges cross, keeping the edges
/// that span the current height in left-to-right order (`SweepOrder`). Each
/// step touches only what changes there: at a vertex height the edges that
/// end leave and those that start join by search; at a crossing the two
/// edges swap. Only edges that have just become neighbours are checked for
/// a crossing ahead, from their x at the current height and where the first
/// of them ends; the order is never re-read from rounded x values, so no
/// crossing is missed. The edges at positions 2k and 2k+1 bound the k-th
/// filled span; its trapezoid stays open until one of its edges ends or
/// swaps, so the output is about one trapezoid per vertex and two per
/// crossing, and the time O((vertices + crossings) log vertices).
fn sweep_trapezoids(loops: &[Vec<V2>], mut emit: impl FnMut([V2; 4])) -> Result<(), String> {
    let mut edges: Vec<(V2, V2)> = Vec::new();
    let origin = loops.iter().flatten().next().copied().unwrap_or_default();
    let mut scale = 1.0f64;
    for l in loops {
        for (a, b) in poly_segs(l, true) {
            scale = scale.max((a.x - origin.x).abs()).max((a.y - origin.y).abs());
            if (a.y - b.y).abs() > 1e-15 {
                edges.push(if a.y < b.y { (a, b) } else { (b, a) });
            }
        }
    }
    let mut ys: Vec<f64> = edges.iter().flat_map(|(a, b)| [a.y, b.y]).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    if ys.len() < 2 {
        return Ok(());
    }
    // an edge spans the rows whose middle lies within it: [joins, leaves)
    let mids: Vec<f64> = ys.windows(2).map(|w| 0.5 * (w[0] + w[1])).collect();
    let span: Vec<(usize, usize)> = edges.iter().map(|(a, b)| (mids.partition_point(|&m| m < a.y), mids.partition_point(|&m| m < b.y))).collect();
    let n = edges.len();
    let mut by_start: Vec<usize> = (0..n).filter(|&i| span[i].0 < span[i].1).collect();
    let mut by_end = by_start.clone();
    by_start.sort_by_key(|&i| span[i].0);
    by_end.sort_by_key(|&i| span[i].1);
    let mut sw = Sweep {
        edges: &edges,
        // spans narrower than this at both ends are coincident edges, not area
        thin: 1e-13 * scale,
        emit: &mut emit,
        ord: SweepOrder::new(n),
        alive: vec![false; n],
        partner: vec![NONE; n],
        rev: vec![NONE; n],
        since: vec![0.0; n],
        heap: std::collections::BinaryHeap::new(),
        crossings: 0,
        work: 0,
        budget: MAX_HATCH_WORK.saturating_add(n.saturating_mul(16)),
        dirty: Vec::new(),
    };
    let (mut js, mut je) = (0, 0);
    let (mut ends, mut join): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    for (i, &y) in ys.iter().enumerate() {
        while let Some(&std::cmp::Reverse((key, a, b))) = sw.heap.peek() {
            if y_unkey(key) > y {
                break;
            }
            sw.heap.pop();
            sw.swap(a, b, y_unkey(key))?;
        }
        sw.dirty.clear();
        let e0 = je;
        while je < by_end.len() && span[by_end[je]].1 == i {
            je += 1;
        }
        let s0 = js;
        while js < by_start.len() && span[by_start[js]].0 == i {
            js += 1;
        }
        // an edge that starts where one ends (most vertices) takes its place
        let top = |e: usize| (edges[e].1.x, edges[e].1.y);
        let cmp = |p: (f64, f64), q: (f64, f64)| p.0.total_cmp(&q.0).then(p.1.total_cmp(&q.1));
        ends.clear();
        ends.extend_from_slice(&by_end[e0..je]);
        ends.sort_by(|&a, &b| cmp(top(a), top(b)));
        join.clear();
        for &z in &by_start[s0..js] {
            let p = (edges[z].0.x, edges[z].0.y);
            let from = ends.partition_point(|&x| cmp(top(x), p).is_lt());
            match ends[from..].iter().take_while(|&&x| top(x) == p).find(|&&x| sw.alive[x]) {
                Some(&x) => sw.replace(x, z, y),
                None => join.push(z),
            }
        }
        for &x in &by_end[e0..je] {
            if sw.alive[x] {
                sw.leave(x, y);
            }
        }
        if !join.is_empty() {
            // edges meeting at y go by where they head
            let y1 = ys[i + 1];
            let key = |e: usize| (edge_x(edges[e], y), edge_x(edges[e], y1), e);
            let order = |p: (f64, f64, usize), q: (f64, f64, usize)| p.0.total_cmp(&q.0).then(p.1.total_cmp(&q.1)).then(p.2.cmp(&q.2));
            join.sort_by(|&a, &b| order(key(a), key(b)));
            for &e in &join {
                let k = sw.ord.count_before(|o| order(key(o), key(e)).is_lt());
                sw.ord.insert(k, e);
                sw.alive[e] = true;
                sw.dirty.push(e);
            }
        }
        for j in 0..sw.dirty.len() {
            let e = sw.dirty[j];
            if sw.alive[e] {
                sw.repair(e, y)?;
            }
        }
        for j in 0..sw.dirty.len() {
            let e = sw.dirty[j];
            if sw.alive[e] {
                let k = sw.ord.rank(e);
                if k > 0 {
                    sw.check(sw.ord.at(k - 1), e, y);
                }
                if k + 1 < sw.ord.len() {
                    sw.check(e, sw.ord.at(k + 1), y);
                }
            }
        }
    }
    Ok(())
}

/// x of edge (a, b) (a below b) at height y; exact at its ends, so edges
/// meeting at a vertex agree there.
fn edge_x((a, b): (V2, V2), y: f64) -> f64 {
    let t = (y - a.y) / (b.y - a.y);
    if t <= 0.0 {
        a.x
    } else if t >= 1.0 {
        b.x
    } else {
        a.x + (b.x - a.x) * t
    }
}

/// State of `sweep_trapezoids`. `partner[l] = r` (and `rev[r] = l`) while
/// edges l and r bound an open trapezoid, which started at `since[l]`.
struct Sweep<'a, F: FnMut([V2; 4])> {
    edges: &'a [(V2, V2)],
    thin: f64,
    emit: &'a mut F,
    ord: SweepOrder,
    alive: Vec<bool>,
    partner: Vec<usize>,
    rev: Vec<usize>,
    since: Vec<f64>,
    heap: std::collections::BinaryHeap<std::cmp::Reverse<(u64, usize, usize)>>,
    crossings: usize,
    work: usize,
    budget: usize,
    /// edges whose neighbours changed at this height
    dirty: Vec<usize>,
}

impl<F: FnMut([V2; 4])> Sweep<'_, F> {
    fn x_at(&self, i: usize, y: f64) -> f64 {
        edge_x(self.edges[i], y)
    }
    fn put(&mut self, l: usize, r: usize, ya: f64, yb: f64) {
        if yb <= ya {
            return;
        }
        let ends = [(self.x_at(l, ya), self.x_at(r, ya)), (self.x_at(l, yb), self.x_at(r, yb))].map(|(xl, xr)| if xr < xl { (0.5 * (xl + xr), 0.5 * (xl + xr)) } else { (xl, xr) });
        let [(la, ra), (lb, rb)] = ends;
        if ra - la > self.thin || rb - lb > self.thin {
            (self.emit)([v2(la, ya), v2(ra, ya), v2(rb, yb), v2(lb, yb)]);
        }
    }
    /// End, at y, the trapezoids edge e bounds.
    fn release(&mut self, e: usize, y: f64) {
        for l in [e, self.rev[e]] {
            if l != NONE && self.partner[l] != NONE {
                let r = self.partner[l];
                self.put(l, r, self.since[l], y);
                self.partner[l] = NONE;
                self.rev[r] = NONE;
            }
        }
    }
    /// Make the span at position 2k, 2k+1 the open trapezoid it should be;
    /// false if it already was (or there is none).
    fn fix_span(&mut self, k: usize, y: f64) -> bool {
        if 2 * k + 1 >= self.ord.len() {
            return false;
        }
        let (l, r) = (self.ord.at(2 * k), self.ord.at(2 * k + 1));
        if self.partner[l] == r {
            return false;
        }
        self.release(l, y);
        self.release(r, y);
        self.partner[l] = r;
        self.rev[r] = l;
        self.since[l] = y;
        true
    }
    fn spend(&mut self) -> Result<(), String> {
        self.work += 1;
        if self.work > self.budget {
            return Err(format!("too complex to fill (over {} sweep steps)", self.budget));
        }
        Ok(())
    }
    /// Edge x ends at y where edge z starts, in its place.
    fn replace(&mut self, x: usize, z: usize, y: f64) {
        self.release(x, y);
        self.ord.replace(x, z);
        self.alive[x] = false;
        self.alive[z] = true;
        self.dirty.push(z);
    }
    /// Edge e ends at y.
    fn leave(&mut self, e: usize, y: f64) {
        self.release(e, y);
        let k = self.ord.rank(e);
        self.ord.remove(e);
        self.alive[e] = false;
        if k > 0 {
            self.dirty.push(self.ord.at(k - 1));
        }
        if k < self.ord.len() {
            self.dirty.push(self.ord.at(k));
        }
    }
    /// Re-pair the spans from dirty edge e rightward, as far as they changed
    /// (all the way across a stretch whose position parity flipped).
    fn repair(&mut self, e: usize, y: f64) -> Result<(), String> {
        let mut k = self.ord.rank(e) / 2;
        while self.fix_span(k, y) {
            self.spend()?;
            k += 1;
        }
        Ok(())
    }
    /// Queue the crossing of neighbours a (left) and b ahead of height y,
    /// if they cross before the first of them ends.
    fn check(&mut self, a: usize, b: usize, y: f64) {
        let ye = self.edges[a].1.y.min(self.edges[b].1.y);
        if ye <= y {
            return;
        }
        let (d0, d1) = (self.x_at(b, y) - self.x_at(a, y), self.x_at(b, ye) - self.x_at(a, ye));
        if d1 < 0.0 {
            let t = if d0 <= 0.0 { 0.0 } else { (d0 / (d0 - d1)).min(1.0) };
            let yc = (y + (ye - y) * t).max(y);
            self.heap.push(std::cmp::Reverse((y_key(yc), a, b)));
        }
    }
    /// Neighbours a (left) and b cross at y, if they still are neighbours.
    fn swap(&mut self, a: usize, b: usize, y: f64) -> Result<(), String> {
        if !self.alive[a] || !self.alive[b] {
            return Ok(());
        }
        let k = self.ord.rank(a);
        if k + 1 >= self.ord.len() || self.ord.at(k + 1) != b {
            return Ok(());
        }
        self.crossings += 1;
        if self.crossings > MAX_HATCH_CROSSINGS {
            return Err(format!("too complex to fill (its edges cross more than {MAX_HATCH_CROSSINGS} times)"));
        }
        self.spend()?;
        // the spans holding a or b end at the crossing and restart above it
        self.release(a, y);
        self.release(b, y);
        self.ord.swap(a, b);
        for p in [k, k + 1] {
            self.fix_span(p / 2, y);
        }
        if k > 0 {
            self.check(self.ord.at(k - 1), b, y);
        }
        if k + 2 < self.ord.len() {
            self.check(a, self.ord.at(k + 2), y);
        }
        Ok(())
    }
}

/// The sweep's left-to-right order of live edges: a treap keyed by position
/// (with parent links), so finding an edge's position, the edge at a
/// position, inserting and removing all take O(log n).
struct SweepOrder {
    l: Vec<usize>,
    r: Vec<usize>,
    up: Vec<usize>,
    size: Vec<usize>,
    pri: Vec<u64>,
    /// edge held by each node, and node holding each edge
    edge: Vec<usize>,
    node: Vec<usize>,
    root: usize,
    seed: u64,
}

impl SweepOrder {
    fn new(n: usize) -> SweepOrder {
        SweepOrder { l: vec![NONE; n], r: vec![NONE; n], up: vec![NONE; n], size: vec![0; n], pri: vec![0; n], edge: vec![NONE; n], node: vec![NONE; n], root: NONE, seed: 0x9e37_79b9_7f4a_7c15 }
    }
    fn sz(&self, t: usize) -> usize {
        if t == NONE {
            0
        } else {
            self.size[t]
        }
    }
    fn len(&self) -> usize {
        self.sz(self.root)
    }
    fn pull(&mut self, t: usize) {
        self.size[t] = 1 + self.sz(self.l[t]) + self.sz(self.r[t]);
        for c in [self.l[t], self.r[t]] {
            if c != NONE {
                self.up[c] = t;
            }
        }
    }
    fn merge(&mut self, a: usize, b: usize) -> usize {
        if a == NONE {
            return b;
        }
        if b == NONE {
            return a;
        }
        if self.pri[a] > self.pri[b] {
            self.r[a] = self.merge(self.r[a], b);
            self.pull(a);
            a
        } else {
            self.l[b] = self.merge(a, self.l[b]);
            self.pull(b);
            b
        }
    }
    /// The first k nodes of t, and the rest.
    fn split(&mut self, t: usize, k: usize) -> (usize, usize) {
        if t == NONE {
            return (NONE, NONE);
        }
        let ls = self.sz(self.l[t]);
        if k <= ls {
            let (a, b) = self.split(self.l[t], k);
            self.l[t] = b;
            self.pull(t);
            (a, t)
        } else {
            let (a, b) = self.split(self.r[t], k - ls - 1);
            self.r[t] = a;
            self.pull(t);
            (t, b)
        }
    }
    fn set_root(&mut self, t: usize) {
        self.root = t;
        if t != NONE {
            self.up[t] = NONE;
        }
    }
    /// Put edge e (never inserted before) at position k.
    fn insert(&mut self, k: usize, e: usize) {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.l[e], self.r[e], self.size[e], self.pri[e], self.edge[e], self.node[e]) = (NONE, NONE, 1, self.seed, e, e);
        let (a, b) = self.split(self.root, k);
        let a = self.merge(a, e);
        let t = self.merge(a, b);
        self.set_root(t);
    }
    fn remove(&mut self, e: usize) {
        let k = self.rank(e);
        let (a, b) = self.split(self.root, k);
        let (_, c) = self.split(b, 1);
        let t = self.merge(a, c);
        self.set_root(t);
    }
    /// Position of edge e.
    fn rank(&self, e: usize) -> usize {
        let mut t = self.node[e];
        let mut k = self.sz(self.l[t]);
        while self.up[t] != NONE {
            let p = self.up[t];
            if self.r[p] == t {
                k += self.sz(self.l[p]) + 1;
            }
            t = p;
        }
        k
    }
    /// Edge at position k.
    fn at(&self, mut k: usize) -> usize {
        let mut t = self.root;
        loop {
            let ls = self.sz(self.l[t]);
            if k < ls {
                t = self.l[t];
            } else if k == ls {
                return self.edge[t];
            } else {
                k -= ls + 1;
                t = self.r[t];
            }
        }
    }
    /// How many edges come before a new one, given which do.
    fn count_before(&self, before: impl Fn(usize) -> bool) -> usize {
        let (mut t, mut k) = (self.root, 0);
        while t != NONE {
            if before(self.edge[t]) {
                k += self.sz(self.l[t]) + 1;
                t = self.r[t];
            } else {
                t = self.l[t];
            }
        }
        k
    }
    /// Edge z (never inserted before) takes the place of edge x.
    fn replace(&mut self, x: usize, z: usize) {
        let t = self.node[x];
        self.edge[t] = z;
        self.node[z] = t;
    }
    /// Exchange the places of edges a and b.
    fn swap(&mut self, a: usize, b: usize) {
        let (na, nb) = (self.node[a], self.node[b]);
        self.edge.swap(na, nb);
        self.node.swap(a, b);
    }
}

pub fn point_in_poly(p: V2, poly: &[V2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x - a.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Arc through three points (CCW or CW decided by point order).
pub fn arc_from_3(p1: V2, p2: V2, p3: V2) -> Option<Shape> {
    // Work relative to p1 for numerical stability.
    let b = p2 - p1;
    let c = p3 - p1;
    let d = 2.0 * b.cross(c);
    if d == 0.0 || d.abs() < 1e-12 * b.len() * c.len() {
        return None;
    }
    let ux = (c.y * b.dot(b) - b.y * c.dot(c)) / d;
    let uy = (b.x * c.dot(c) - c.x * b.dot(b)) / d;
    let ctr = p1 + v2(ux, uy);
    let r = ctr.dist(p1);
    let ccw = (p2 - p1).cross(p3 - p2) > 0.0;
    let (a0, a1) = if ccw { ((p1 - ctr).ang(), (p3 - ctr).ang()) } else { ((p3 - ctr).ang(), (p1 - ctr).ang()) };
    Some(Shape::Arc { c: ctr, r, a0, a1 })
}

// -------------------------------------------------------- Intersections

fn seg_seg(a: V2, b: V2, c: V2, d: V2) -> Option<V2> {
    let r = b - a;
    let s = d - c;
    let den = r.cross(s);
    if den.abs() <= 1e-12 * r.len() * s.len() {
        return None;
    }
    let t = (c - a).cross(s) / den;
    let u = (c - a).cross(r) / den;
    let e = 1e-9;
    (t >= -e && t <= 1.0 + e && u >= -e && u <= 1.0 + e).then(|| a + r * t)
}

fn line_circle(a: V2, b: V2, c: V2, r: f64) -> Vec<V2> {
    let d = b - a;
    let f = a - c;
    let aa = d.dot(d);
    if aa < 1e-24 {
        return vec![];
    }
    let bb = 2.0 * f.dot(d);
    let cc = f.dot(f) - r * r;
    let disc = bb * bb - 4.0 * aa * cc;
    let tol = 1e-12 * (aa * r * r).max(1e-300);
    let ts: Vec<f64> = if disc < -tol {
        vec![]
    } else if disc.abs() <= tol {
        vec![-bb / (2.0 * aa)]
    } else {
        let sq = disc.sqrt();
        vec![(-bb - sq) / (2.0 * aa), (-bb + sq) / (2.0 * aa)]
    };
    ts.into_iter().filter(|t| *t >= -1e-9 && *t <= 1.0 + 1e-9).map(|t| a + d * t).collect()
}

fn circle_circle(c1: V2, r1: f64, c2: V2, r2: f64) -> Vec<V2> {
    let d = c1.dist(c2);
    let e = 1e-9 * (r1 + r2);
    if d < 1e-12 || d > r1 + r2 + e || d < (r1 - r2).abs() - e {
        return vec![];
    }
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h = (r1 * r1 - a * a).max(0.0).sqrt();
    let u = (c2 - c1) * (1.0 / d);
    let p = c1 + u * a;
    if h < 1e-12 {
        vec![p]
    } else {
        vec![p + u.perp() * h, p - u.perp() * h]
    }
}

pub fn isect(p: &Piece, q: &Piece, out: &mut Vec<V2>) {
    use Piece::*;
    match (p, q) {
        (Seg(a, b), Seg(c, d)) => out.extend(seg_seg(*a, *b, *c, *d)),
        (Seg(a, b), arc @ Arc { c, r, .. }) | (arc @ Arc { c, r, .. }, Seg(a, b)) => {
            out.extend(line_circle(*a, *b, *c, *r).into_iter().filter(|x| arc.on_arc(*x)))
        }
        (Arc { c: c1, r: r1, .. }, Arc { c: c2, r: r2, .. }) => {
            out.extend(circle_circle(*c1, *r1, *c2, *r2).into_iter().filter(|x| p.on_arc(*x) && q.on_arc(*x)))
        }
    }
}

pub fn isect_shapes(a: &Shape, b: &Shape) -> Vec<V2> {
    let mut out = Vec::new();
    if !a.bbox().expand(1e-9).overlaps(&b.bbox()) {
        return out;
    }
    let (pa, pb) = (a.piece_vec(), b.piece_vec());
    for x in &pa {
        let xb = x.bbox().expand(1e-9);
        for y in &pb {
            if xb.overlaps(&y.bbox()) {
                isect(x, y, &mut out);
            }
        }
    }
    out
}

// ------------------------------------------------------------- Offset

/// Offset by `d`: positive = left of direction for lines/open polylines,
/// outward for circles, arcs and closed polylines. Polylines lose the edges
/// the offset shrinks away (see `offset_poly`); None when nothing is left.
pub fn offset(s: &Shape, d: f64) -> Option<Shape> {
    match s {
        Shape::Line { a, b } => {
            let n = (*b - *a).norm().perp() * d;
            Some(Shape::Line { a: *a + n, b: *b + n })
        }
        Shape::Circle { c, r } => (r + d > 1e-12).then(|| Shape::Circle { c: *c, r: r + d }),
        Shape::Arc { c, r, a0, a1 } => (r + d > 1e-12).then(|| Shape::Arc { c: *c, r: r + d, a0: *a0, a1: *a1 }),
        Shape::Poly { pts, closed } => offset_poly(pts, *closed, d)
            .filter(|pts| pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()))
            .map(|pts| Shape::Poly { pts, closed: *closed }),
        Shape::Text { .. } | Shape::Hatch { .. } | Shape::Dim { .. } | Shape::Solid(_) => None,
    }
}

/// Unit directions closer to parallel than this count as parallel.
const PARALLEL: f64 = 1e-9;

/// Twice the signed area of a closed outline (positive when CCW), summed
/// about its first point so that it holds up far from the origin.
fn shoelace(v: &[V2]) -> f64 {
    let Some(&o) = v.first() else { return 0.0 };
    (1..v.len().saturating_sub(1)).map(|i| (v[i] - o).cross(v[i + 1] - o)).sum()
}

/// `w` scaled to length 1 (`w` not zero).
fn unit(w: V2) -> V2 {
    w * (1.0 / w.len())
}

/// `pts` without repeated points and without zero-width spikes (a vertex
/// where the outline runs straight back the way it came).
fn drop_spikes(pts: &[V2], closed: bool, tiny: f64) -> Vec<V2> {
    let back = |a: V2, b: V2, c: V2| {
        let (p, q) = (unit(b - a), unit(c - b));
        p.dot(q) < 0.0 && p.cross(q).abs() <= PARALLEL
    };
    let mut v: Vec<V2> = Vec::with_capacity(pts.len());
    for &p in pts {
        if v.last().is_some_and(|l| l.dist(p) <= tiny) {
            continue;
        }
        v.push(p);
        while v.len() >= 3 && back(v[v.len() - 3], v[v.len() - 2], v[v.len() - 1]) {
            let last = v.pop().unwrap();
            v.pop();
            if v.last().is_some_and(|l| l.dist(last) > tiny) {
                v.push(last);
            }
        }
    }
    if closed {
        loop {
            while v.len() > 1 && v[v.len() - 1].dist(v[0]) <= tiny {
                v.pop();
            }
            let n = v.len();
            if n >= 3 && back(v[n - 2], v[n - 1], v[0]) {
                v.pop();
            } else if n >= 3 && back(v[n - 1], v[0], v[1]) {
                v.remove(0);
            } else {
                break;
            }
        }
    }
    v
}

/// Offsets one polyline by `|d|` as if the distance grew from 0: every edge
/// slides along its normal and the corners between neighbours follow
/// (mitred). An edge that shrinks to nothing on the way is dropped and its
/// neighbours meet directly, the way chamfers, small fillets and narrow
/// steps close up. Neighbours that end up running back along each other (a
/// notch or tab closing) cancel where they overlap, so the shorter one goes,
/// and neighbours left on one line become one edge. None when every edge
/// collapses, or when a closed outline vanishes or turns inside out.
fn offset_poly(pts: &[V2], closed: bool, d: f64) -> Option<Vec<V2>> {
    if d == 0.0 {
        return Some(pts.to_vec());
    }
    if !d.is_finite() {
        return None;
    }
    // worked about the first point, and toleranced by the outline's own
    // size: a part far from the origin offsets like the same part at it
    let o0 = *pts.first()?;
    let local: Vec<V2> = pts.iter().map(|&p| p - o0).collect();
    let size = local.iter().fold(0.0f64, |s, p| s.max(p.x.abs()).max(p.y.abs()));
    if !size.is_finite() {
        return None;
    }
    let v = drop_spikes(&local, closed, (1e-12 * size).max(1e-300));
    if v.len() < if closed { 3 } else { 2 } {
        return None;
    }
    // closed outlines: positive = outward whatever the winding
    let sgn = if closed && shoelace(&v) > 0.0 { -d.signum() } else { d.signum() };
    let m = if closed { v.len() } else { v.len() - 1 };
    let u: Vec<V2> = (0..m).map(|i| unit(v[(i + 1) % v.len()] - v[i])).collect();
    let nrm: Vec<V2> = u.iter().map(|u| u.perp() * sgn).collect();
    let mut o = Offsetter {
        dist: d.abs(),
        now: 0.0,
        size,
        eps: (1e-9 * size).max(64.0 * f64::EPSILON * (size + d.abs())),
        closed,
        line: (0..m).map(|i| nrm[i].dot(v[i])).collect(),
        nrm,
        prev: (0..m).map(|i| if i > 0 { i - 1 } else if closed { m - 1 } else { NONE }).collect(),
        next: (0..m).map(|i| if i + 1 < m { i + 1 } else if closed { 0 } else { NONE }).collect(),
        start: vec![(v2(0.0, 0.0), v2(0.0, 0.0)); m],
        end: (v[v.len() - 1], v2(0.0, 0.0)),
        version: vec![0; m],
        live: m,
        first: 0,
        heap: std::collections::BinaryHeap::new(),
        u,
    };
    for i in 0..m {
        let p = o.prev[i];
        o.start[i] = (v[i], if p == NONE { o.nrm[i] } else { o.miter(p, i) });
    }
    if !closed {
        o.end.1 = o.nrm[m - 1];
    }
    for i in 0..m {
        o.schedule(i);
    }
    while let Some(std::cmp::Reverse((key, e, ver))) = o.heap.pop() {
        if ver != o.version[e] {
            continue;
        }
        let t = y_unkey(key);
        o.now = t;
        let (s, f) = (o.start[e], o.stop(e));
        let c = (s.0 + s.1 * t + f.0 + f.1 * t) * 0.5;
        let (a, b) = (o.prev[e], o.next[e]);
        o.kill(e);
        if o.too_few() {
            return None;
        }
        match (a, b) {
            (NONE, NONE) => return None,
            (NONE, b) => o.restart(b, c, t),
            (a, NONE) => o.reend(a, c, t),
            (a, b) => o.join(a, b, c, t)?,
        }
    }
    let at = |p: (V2, V2)| p.0 + p.1 * o.dist;
    let mut out = Vec::with_capacity(o.live + 1);
    let mut e = o.first;
    for _ in 0..o.live {
        out.push(at(o.start[e]));
        e = o.next[e];
    }
    if closed {
        let (a0, a1) = (shoelace(&v), shoelace(&out));
        if a1.abs() <= 1e-10 * a0.abs() || (a0 > 0.0) != (a1 > 0.0) {
            return None;
        }
    } else {
        out.push(at(o.end));
    }
    Some(out.into_iter().map(|p| p + o0).collect())
}

const NONE: usize = usize::MAX;

/// State of `offset_poly`: the live edges as a linked list, each with its
/// start corner as `base + offset * velocity`, and a queue of the offsets at
/// which edges shrink to nothing.
struct Offsetter {
    dist: f64,
    /// offset reached so far
    now: f64,
    /// largest coordinate of the outline, about its first point
    size: f64,
    eps: f64,
    closed: bool,
    u: Vec<V2>,
    nrm: Vec<V2>,
    /// edge e runs along nrm[e].p = line[e] + offset
    line: Vec<f64>,
    prev: Vec<usize>,
    next: Vec<usize>,
    start: Vec<(V2, V2)>,
    /// end corner of an open polyline's last edge
    end: (V2, V2),
    /// bumped to forget queued events; u32::MAX once the edge is gone
    version: Vec<u32>,
    live: usize,
    first: usize,
    heap: std::collections::BinaryHeap<std::cmp::Reverse<(u64, usize, u32)>>,
}

impl Offsetter {
    /// Velocity w of the corner between edges a and b (na.w = nb.w = 1),
    /// which are not antiparallel.
    fn miter(&self, a: usize, b: usize) -> V2 {
        let (na, nb) = (self.nrm[a], self.nrm[b]);
        let dot = na.dot(nb);
        if dot >= 0.0 {
            (na + nb) * (1.0 / (1.0 + dot))
        } else {
            // a sharp turn: 1 + dot cancels away, so solve the two lines directly
            v2(nb.y - na.y, na.x - nb.x) * (1.0 / na.cross(nb))
        }
    }
    /// Where the lines of edges a and b cross at offset 0, unless they are
    /// too near parallel for that to be sharper than `c` at offset `t`.
    fn meet(&self, a: usize, b: usize, c: V2, t: f64, w: V2) -> V2 {
        let (na, nb) = (self.nrm[a], self.nrm[b]);
        let det = na.cross(nb);
        if det.abs() < 1e-6 {
            return c - w * t;
        }
        let (ha, hb) = (self.line[a], self.line[b]);
        v2(ha * nb.y - hb * na.y, na.x * hb - nb.x * ha) * (1.0 / det)
    }
    /// `c` moved onto the line of edge e at offset t.
    fn onto(&self, e: usize, c: V2, t: f64) -> V2 {
        c + self.nrm[e] * (self.line[e] + t - self.nrm[e].dot(c))
    }
    fn stop(&self, e: usize) -> (V2, V2) {
        if self.next[e] == NONE {
            self.end
        } else {
            self.start[self.next[e]]
        }
    }
    fn too_few(&self) -> bool {
        self.live < if self.closed { 3 } else { 1 }
    }
    fn kill(&mut self, e: usize) {
        let (p, n) = (self.prev[e], self.next[e]);
        if p != NONE {
            self.next[p] = n;
        }
        if n != NONE {
            self.prev[n] = p;
        }
        if self.first == e {
            self.first = n;
        }
        self.version[e] = u32::MAX;
        self.live -= 1;
    }
    /// Queue the offset at which edge e shrinks to nothing, if it does by `dist`.
    fn schedule(&mut self, e: usize) {
        if self.version[e] == u32::MAX {
            return;
        }
        self.version[e] += 1;
        let (s, f) = (self.start[e], self.stop(e));
        let (len0, rate) = ((f.0 - s.0).dot(self.u[e]), (f.1 - s.1).dot(self.u[e]));
        let len = len0 + rate * self.now;
        let t = if (rate < 0.0 && len <= self.eps) || len <= 16.0 * f64::EPSILON * (self.size + self.now) {
            self.now // nothing left of it already
        } else if rate < 0.0 {
            -len0 / rate
        } else {
            return;
        };
        if t <= self.dist + self.eps {
            self.heap.push(std::cmp::Reverse((y_key(t.max(self.now)), e, self.version[e])));
        }
    }
    /// Edge b is now an open polyline's first edge, starting at c at offset t.
    fn restart(&mut self, b: usize, c: V2, t: f64) {
        self.start[b] = (self.onto(b, c, t) - self.nrm[b] * t, self.nrm[b]);
        self.schedule(b);
    }
    /// Edge a is now an open polyline's last edge, ending at c at offset t.
    fn reend(&mut self, a: usize, c: V2, t: f64) {
        self.end = (self.onto(a, c, t) - self.nrm[a] * t, self.nrm[a]);
        self.schedule(a);
    }
    /// Edges a and b have become neighbours, meeting at c at offset t.
    fn join(&mut self, mut a: usize, mut b: usize, mut c: V2, t: f64) -> Option<()> {
        loop {
            if self.too_few() {
                return None;
            }
            let (ua, ub) = (self.u[a], self.u[b]);
            if ua.cross(ub).abs() > PARALLEL {
                let w = self.miter(a, b);
                self.start[b] = (self.meet(a, b, c, t, w), w);
                self.schedule(a);
                self.schedule(b);
                return Some(());
            }
            if ua.dot(ub) > 0.0 {
                // on one line: one edge
                self.start[b] = self.start[a];
                self.kill(a);
                self.schedule(b);
                return Some(());
            }
            // running back along each other from c: the shorter one goes
            let pos = |p: (V2, V2)| p.0 + p.1 * t;
            let (p, q) = (pos(self.start[a]), pos(self.stop(b)));
            let (la, lb) = ((c - p).dot(ua), (q - c).dot(ub));
            let (pa, nb) = (self.prev[a], self.next[b]);
            if la > lb + self.eps {
                self.kill(b);
                if nb == NONE {
                    self.reend(a, q, t);
                    return Some(());
                }
                (b, c) = (nb, q);
            } else if lb > la + self.eps {
                self.kill(a);
                if pa == NONE {
                    self.restart(b, p, t);
                    return Some(());
                }
                (a, c) = (pa, p);
            } else {
                self.kill(a);
                self.kill(b);
                if self.live == 0 || self.too_few() {
                    return None;
                }
                match (pa, nb) {
                    (NONE, NONE) => return None,
                    (NONE, nb) => {
                        self.restart(nb, q, t);
                        return Some(());
                    }
                    (pa, NONE) => {
                        self.reend(pa, p, t);
                        return Some(());
                    }
                    _ => (a, b, c) = (pa, nb, (p + q) * 0.5),
                }
            }
        }
    }
}

// --------------------------------------------------------------- Trim

/// Quick-trim: remove the piece of `target` around `pick` bounded by the
/// nearest intersections with `cutters`. Returns the remaining shapes.
pub fn trim(target: &Shape, cutters: &[Piece], pick: V2) -> Result<Vec<Shape>, String> {
    let none = || Err("no cutting edge crosses it".to_string());
    let mut pts = Vec::new();
    match target {
        Shape::Line { a, b } => {
            let tp = Piece::Seg(*a, *b);
            let d = *b - *a;
            let l2 = d.dot(d);
            let mut ts = Vec::new();
            for c in cutters {
                pts.clear();
                isect(&tp, c, &mut pts);
                ts.extend(pts.iter().map(|p| (*p - *a).dot(d) / l2).filter(|t| *t > 1e-9 && *t < 1.0 - 1e-9));
            }
            let tp = ((pick - *a).dot(d) / l2).clamp(0.0, 1.0);
            let lo = ts.iter().copied().filter(|t| *t < tp).fold(0.0, f64::max);
            let hi = ts.iter().copied().filter(|t| *t > tp).fold(1.0, f64::min);
            if lo == 0.0 && hi == 1.0 {
                return none();
            }
            let mut out = Vec::new();
            if lo > 0.0 {
                out.push(Shape::Line { a: *a, b: a.lerp(*b, lo) });
            }
            if hi < 1.0 {
                out.push(Shape::Line { a: a.lerp(*b, hi), b: *b });
            }
            Ok(out)
        }
        Shape::Circle { c, r } => {
            let tp = Piece::Arc { c: *c, r: *r, a0: 0.0, a1: 360.0, full: true };
            let mut angs = Vec::new();
            for cut in cutters {
                pts.clear();
                isect(&tp, cut, &mut pts);
                angs.extend(pts.iter().map(|p| (*p - *c).ang()));
            }
            angs.sort_by(f64::total_cmp);
            angs.dedup_by(|x, y| (*x - *y).abs() < 1e-7);
            if angs.len() < 2 {
                return Err("circle needs 2 crossings to trim".into());
            }
            let ap = (pick - *c).ang();
            let lo = angs.iter().copied().rfind(|a| *a <= ap).unwrap_or(*angs.last().unwrap());
            let hi = angs.iter().copied().find(|a| *a > ap).unwrap_or(angs[0]);
            Ok(vec![Shape::Arc { c: *c, r: *r, a0: hi, a1: lo }])
        }
        Shape::Arc { c, r, a0, a1 } => {
            let sw = sweep(*a0, *a1);
            let tp = Piece::Arc { c: *c, r: *r, a0: *a0, a1: *a1, full: false };
            let mut ss = Vec::new();
            for cut in cutters {
                pts.clear();
                isect(&tp, cut, &mut pts);
                ss.extend(pts.iter().map(|p| norm_deg((*p - *c).ang() - a0)).filter(|s| *s > 1e-7 && *s < sw - 1e-7));
            }
            let mut sp = norm_deg((pick - *c).ang() - a0);
            if sp > sw {
                sp = if sp - sw < 360.0 - sp { sw } else { 0.0 };
            }
            let lo = ss.iter().copied().filter(|s| *s < sp).fold(0.0, f64::max);
            let hi = ss.iter().copied().filter(|s| *s > sp).fold(sw, f64::min);
            if lo == 0.0 && hi == sw {
                return none();
            }
            let mut out = Vec::new();
            if lo > 0.0 {
                out.push(Shape::Arc { c: *c, r: *r, a0: *a0, a1: norm_deg(a0 + lo) });
            }
            if hi < sw {
                out.push(Shape::Arc { c: *c, r: *r, a0: norm_deg(a0 + hi), a1: norm_deg(a0 + sw) });
            }
            Ok(out)
        }
        Shape::Poly { pts: vs, closed } => trim_poly(vs, *closed, cutters, pick),
        Shape::Text { .. } => Err("text can't be trimmed".into()),
        Shape::Hatch { .. } => Err("fills can't be trimmed".into()),
        Shape::Dim { .. } => Err("dimensions can't be trimmed".into()),
        Shape::Solid(_) => Err("solids can't be trimmed".into()),
    }
}

fn trim_poly(vs: &[V2], closed: bool, cutters: &[Piece], pick: V2) -> Result<Vec<Shape>, String> {
    let segs = poly_segs(vs, closed);
    if segs.is_empty() {
        return Err("empty polyline".into());
    }
    let mut cum = vec![0.0];
    for (a, b) in &segs {
        cum.push(cum.last().unwrap() + a.dist(*b));
    }
    let total = *cum.last().unwrap();
    let eps = total * 1e-9;
    let mut ss = Vec::new();
    let mut pts = Vec::new();
    for (i, (a, b)) in segs.iter().enumerate() {
        let len = a.dist(*b);
        let pc = Piece::Seg(*a, *b);
        for c in cutters {
            pts.clear();
            isect(&pc, c, &mut pts);
            for p in &pts {
                let t = (*p - *a).dot(*b - *a) / (len * len);
                ss.push(cum[i] + t.clamp(0.0, 1.0) * len);
            }
        }
    }
    let mut best = (f64::INFINITY, 0.0);
    for (i, (a, b)) in segs.iter().enumerate() {
        let q = Piece::Seg(*a, *b).nearest(pick);
        let d = q.dist(pick);
        if d < best.0 {
            best = (d, cum[i] + q.dist(*a));
        }
    }
    let sp = best.1;
    let point_at = |s: f64| -> V2 {
        let i = cum.partition_point(|c| *c <= s).saturating_sub(1).min(segs.len() - 1);
        let (a, b) = segs[i];
        let len = cum[i + 1] - cum[i];
        a.lerp(b, if len > 0.0 { ((s - cum[i]) / len).clamp(0.0, 1.0) } else { 0.0 })
    };
    let sub = |s0: f64, s1: f64| -> Vec<V2> {
        let mut v = vec![point_at(s0)];
        for i in 0..segs.len() {
            if cum[i] > s0 + eps && cum[i] < s1 - eps {
                v.push(segs[i].0);
            }
        }
        v.push(point_at(s1));
        v
    };
    let to_shape = |v: Vec<V2>| -> Shape {
        if v.len() == 2 {
            Shape::Line { a: v[0], b: v[1] }
        } else {
            Shape::Poly { pts: v, closed: false }
        }
    };
    if !closed {
        ss.retain(|s| *s > eps && *s < total - eps);
        let lo = ss.iter().copied().filter(|s| *s < sp).fold(0.0, f64::max);
        let hi = ss.iter().copied().filter(|s| *s > sp).fold(total, f64::min);
        if lo == 0.0 && hi == total {
            return Err("no cutting edge crosses it".into());
        }
        let mut out = Vec::new();
        if lo > 0.0 {
            out.push(to_shape(sub(0.0, lo)));
        }
        if hi < total {
            out.push(to_shape(sub(hi, total)));
        }
        Ok(out)
    } else {
        for s in ss.iter_mut() {
            if *s >= total - eps {
                *s = 0.0;
            }
        }
        ss.sort_by(f64::total_cmp);
        ss.dedup_by(|x, y| (*x - *y).abs() < eps.max(1e-12));
        if ss.len() < 2 {
            return Err("closed polyline needs 2 crossings to trim".into());
        }
        let lo = ss.iter().copied().rfind(|s| *s <= sp).unwrap_or(*ss.last().unwrap());
        let hi = ss.iter().copied().find(|s| *s > sp).unwrap_or(ss[0]);
        let v = if lo > hi {
            sub(hi, lo)
        } else {
            let mut v = sub(hi, total);
            let tail = sub(0.0, lo);
            v.extend(tail.into_iter().skip(1));
            v
        };
        Ok(vec![to_shape(v)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_and_similarity() {
        let m = Affine::mirror(v2(0.0, 0.0), v2(0.0, 1.0));
        assert!((m.apply(v2(3.0, 2.0)) - v2(-3.0, 2.0)).len() < 1e-12);
        assert!(m.similarity().unwrap().2);
        let r = Affine::rotate_about(v2(1.0, 1.0), 90.0);
        assert!((r.apply(v2(2.0, 1.0)) - v2(1.0, 2.0)).len() < 1e-12);
    }

    #[test]
    fn arc3() {
        let a = arc_from_3(v2(1.0, 0.0), v2(0.0, 1.0), v2(-1.0, 0.0)).unwrap();
        if let Shape::Arc { c, r, a0, a1 } = a {
            assert!(c.len() < 1e-12 && (r - 1.0).abs() < 1e-12);
            assert!((a0 - 0.0).abs() < 1e-9 && (a1 - 180.0).abs() < 1e-9);
        } else {
            panic!()
        }
    }

    #[test]
    fn trim_line_between_two() {
        let t = Shape::Line { a: v2(0.0, 0.0), b: v2(10.0, 0.0) };
        let cuts = [Piece::Seg(v2(3.0, -1.0), v2(3.0, 1.0)), Piece::Seg(v2(7.0, -1.0), v2(7.0, 1.0))];
        let r = trim(&t, &cuts, v2(5.0, 0.1)).unwrap();
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn trim_rect_corner() {
        let t = Shape::Poly { pts: vec![v2(0., 0.), v2(10., 0.), v2(10., 10.), v2(0., 10.)], closed: true };
        let cuts = [Piece::Seg(v2(5.0, -1.0), v2(5.0, 11.0))];
        let r = trim(&t, &cuts, v2(10.0, 5.0)).unwrap();
        assert_eq!(r.len(), 1);
        if let Shape::Poly { pts, closed } = &r[0] {
            assert!(!closed);
            assert_eq!(pts.len(), 4); // (5,10) (0,10) (0,0) (5,0)
        } else {
            panic!("{:?}", r)
        }
    }

    #[test]
    fn circle_line_isect() {
        let c = Shape::Circle { c: v2(0.0, 0.0), r: 5.0 };
        let l = Shape::Line { a: v2(-10.0, 0.0), b: v2(10.0, 0.0) };
        assert_eq!(isect_shapes(&c, &l).len(), 2);
    }

    fn pts(xy: &[(f64, f64)]) -> Vec<V2> {
        xy.iter().map(|&(x, y)| v2(x, y)).collect()
    }

    /// Small deterministic generator for the fuzz tests.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
        fn int(&mut self, n: u32) -> f64 {
            (self.next() * n as f64).floor()
        }
    }

    /// Even-odd area the slow, sure way: cut at every vertex height and every
    /// height where two edges cross, then add up the filled widths at each
    /// slab's middle.
    fn slab_area(loops: &[Vec<V2>]) -> f64 {
        let segs: Vec<(V2, V2)> = loops.iter().flat_map(|l| poly_segs(l, true)).filter(|(a, b)| a.y != b.y).collect();
        let mut ys: Vec<f64> = segs.iter().flat_map(|(a, b)| [a.y, b.y]).collect();
        for (i, &(a, b)) in segs.iter().enumerate() {
            for &(c, d) in &segs[i + 1..] {
                let (r, s) = (b - a, d - c);
                let den = r.cross(s);
                if den != 0.0 {
                    let (t, u) = ((c - a).cross(s) / den, (c - a).cross(r) / den);
                    if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                        ys.push(a.y + r.y * t);
                    }
                }
            }
        }
        ys.sort_by(f64::total_cmp);
        ys.dedup();
        let mut area = 0.0;
        for w in ys.windows(2) {
            let ym = 0.5 * (w[0] + w[1]);
            let mut xs: Vec<f64> = segs
                .iter()
                .filter(|(a, b)| (a.y < ym) != (b.y < ym))
                .map(|(a, b)| a.x + (b.x - a.x) * (ym - a.y) / (b.y - a.y))
                .collect();
            xs.sort_by(f64::total_cmp);
            area += xs.as_chunks::<2>().0.iter().map(|[l, r]| r - l).sum::<f64>() * (w[1] - w[0]);
        }
        area
    }

    fn even_odd(p: V2, loops: &[Vec<V2>]) -> bool {
        loops.iter().filter(|l| point_in_poly(p, l)).count() % 2 == 1
    }

    fn in_trap(p: V2, q: &[V2; 4]) -> bool {
        if p.y <= q[0].y || p.y >= q[3].y {
            return false;
        }
        let t = (p.y - q[0].y) / (q[3].y - q[0].y);
        let (l, r) = (q[0].x + (q[3].x - q[0].x) * t, q[1].x + (q[2].x - q[1].x) * t);
        p.x > l && p.x < r
    }

    /// Trapezoids are well formed, add up to `hatch_area`, and cover each
    /// sample point once exactly where the even-odd rule fills it.
    fn check_cover(loops: &[Vec<V2>], rng: &mut Lcg, what: &str) {
        let tz = trapezoids(loops);
        let mut sum = 0.0;
        for q in &tz {
            assert!(q[3].y > q[0].y && q[0].y == q[1].y && q[2].y == q[3].y, "{what}: bad trapezoid {q:?}");
            assert!(q[1].x >= q[0].x && q[2].x >= q[3].x, "{what}: twisted trapezoid {q:?}");
            sum += 0.5 * ((q[1].x - q[0].x) + (q[2].x - q[3].x)) * (q[3].y - q[0].y);
        }
        let area = hatch_area(loops);
        assert!((sum - area).abs() <= 1e-9 * (1.0 + area), "{what}: {sum} vs {area}");
        let bb = Shape::Hatch { loops: loops.to_vec() }.bbox();
        let segs: Vec<(V2, V2)> = loops.iter().flat_map(|l| poly_segs(l, true)).collect();
        for _ in 0..300 {
            let p = v2(bb.min.x + rng.next() * (bb.max.x - bb.min.x), bb.min.y + rng.next() * (bb.max.y - bb.min.y));
            // too close to an edge or a vertex height to call
            let near = segs.iter().any(|&(a, b)| Piece::Seg(a, b).nearest(p).dist(p) < 1e-6 || (a.y - p.y).abs() < 1e-6);
            if near {
                continue;
            }
            let n = tz.iter().filter(|q| in_trap(p, q)).count();
            assert_eq!(n, even_odd(p, loops) as usize, "{what}: at {p:?}");
        }
    }

    #[test]
    fn translated_notch_area() {
        for offset in [0.0, 1e6, 1e8] {
            let pts = [(0.,0.), (10.,0.), (10.,10.), (5.01,10.), (5.01,9.), (4.99,9.), (4.99,10.), (0.,10.)]
                .map(|(x, y)| v2(x + offset, y + offset)).to_vec();
            let area = Shape::Poly { pts, closed: true }.area().unwrap();
            assert!((area - 99.98).abs() <= 99.98e-6, "offset {offset}: {area}");
        }
    }

    #[test]
    fn translated_thin_hatch_keeps_its_area() {
        let width = 1.0 / 262144.0;
        for offset in [0.0, 1e6, 1e8] {
            let ring = vec![v2(offset, offset), v2(offset + width, offset),
                            v2(offset + width, offset + 1.), v2(offset, offset + 1.)];
            assert_eq!(hatch_area(&[ring]), width, "offset {offset}");
        }
    }

    #[test]
    fn translated_ray_crossing() {
        let x = 1e8_f64;
        let next = f64::from_bits(x.to_bits() + 1);
        let triangle = [v2(x, 0.), v2(next, 2.), v2(x - 1., 0.)];
        assert!(point_in_poly(v2(x, 1.), &triangle));
    }

    #[test]
    fn self_crossing_hatch_areas_are_exact() {
        let m = pts(&[(8., 1.), (7., 9.), (1., 2.), (0., 9.), (8., 2.)]);
        assert!((hatch_area(std::slice::from_ref(&m)) - 24.140350877192983).abs() < 1e-9, "{}", hatch_area(&[m]));
        let w = pts(&[(4., 3.), (1., 1.), (3., 2.), (2., 1.), (1., 3.)]);
        assert!((hatch_area(std::slice::from_ref(&w)) - 2.6).abs() < 1e-9, "{}", hatch_area(&[w]));
        for (r, want) in [(5.0, 19.391918804168604), (10.0, 77.56767521667442)] {
            let star: Vec<V2> = (0..5).map(|i| polar(r, 90.0 + 144.0 * i as f64)).collect();
            let a = hatch_area(&[star]);
            assert!((a - want).abs() < 1e-9 * want, "pentagram r={r}: {a} vs {want}");
        }
        let mut rng = Lcg(7);
        check_cover(&[m], &mut rng, "M");
        check_cover(&[w], &mut rng, "W");
    }

    #[test]
    fn random_self_crossing_hatches_match_even_odd() {
        let mut rng = Lcg(12345);
        for case in 0..3000 {
            let nl = if case % 5 == 0 { 2 } else { 1 };
            let loops: Vec<Vec<V2>> = (0..nl)
                .map(|_| {
                    let n = 3 + rng.int(8) as usize;
                    // half on a small integer grid (shared heights, touching and
                    // collinear edges), half anywhere
                    (0..n).map(|_| if case % 2 == 0 { v2(rng.int(9), rng.int(9)) } else { v2(rng.next() * 100.0, rng.next() * 100.0) }).collect()
                })
                .collect();
            let (a, want) = (hatch_area(&loops), slab_area(&loops));
            assert!((a - want).abs() <= 1e-9 * (1.0 + want), "case {case} {loops:?}: {a} vs {want}");
            if case % 10 == 0 {
                check_cover(&loops, &mut rng, &format!("case {case} {loops:?}"));
            }
        }
    }

    /// Large hatches whose edges never cross fill at any angle: the sweep's
    /// cost follows the vertices, not rows times live edges.
    #[test]
    fn big_crossing_free_hatches_fill_at_any_angle() {
        // 800 concentric 64-gons (even-odd: alternate rings filled)
        let rings: Vec<Vec<V2>> = (1..=800).map(|k| (0..64).map(|i| polar(k as f64, 360.0 * i as f64 / 64.0)).collect()).collect();
        let want: f64 = rings.iter().enumerate().map(|(k, l)| if k % 2 == 0 { -1.0 } else { 1.0 } * shoelace(l).abs() * 0.5).sum();
        // a 12000-point ground profile with a noisy top
        let mut rng = Lcg(5);
        let mut ground: Vec<V2> = (0..12000).map(|i| v2(i as f64 * 0.1, 10.0 + rng.next() * 5.0)).collect();
        ground.extend([v2(1199.9, 0.0), v2(0.0, 0.0)]);
        let ground = vec![ground];
        let gwant = shoelace(&ground[0]).abs() * 0.5;
        for deg in [0.0, 1.0, 37.0] {
            let r = Affine::rotate(deg);
            let turn = |ls: &[Vec<V2>]| -> Vec<Vec<V2>> { ls.iter().map(|l| l.iter().map(|&p| r.apply(p)).collect()).collect() };
            let (rr, gg) = (turn(&rings), turn(&ground));
            assert_eq!(hatch_error(&rr), None, "rings at {deg}");
            assert!((hatch_area(&rr) - want.abs()).abs() < 1e-6 * want.abs(), "rings at {deg}: {} vs {want}", hatch_area(&rr));
            assert_eq!(hatch_error(&gg), None, "ground at {deg}");
            assert!((hatch_area(&gg) - gwant).abs() < 1e-6 * gwant, "ground at {deg}: {} vs {gwant}", hatch_area(&gg));
        }
    }

    #[test]
    fn many_sided_self_crossing_hatch_stays_bounded() {
        let mut rng = Lcg(99);
        let l: Vec<V2> = (0..300).map(|_| v2(rng.int(1000), rng.int(1000))).collect();
        let loops = vec![l];
        let tz = trapezoids(&loops);
        let want = slab_area(&loops);
        assert!((hatch_area(&loops) - want).abs() <= 1e-9 * want, "{} vs {want}", hatch_area(&loops));
        // about one trapezoid per vertex and two per crossing (about 10k
        // crossings here), not one per live edge per row
        assert!(tz.len() < 40_000, "{} trapezoids", tz.len());
        check_cover(&loops, &mut rng, "300 random");
        // a {1000/333} star crosses itself 332,000 times: refused quickly, not filled
        let star: Vec<V2> = (0..1000).map(|i| polar(100.0, 360.0 * (333 * i % 1000) as f64 / 1000.0)).collect();
        let star = vec![star];
        let t = std::time::Instant::now();
        let why = hatch_error(&star).expect("too complex");
        assert!(why.contains("cross more than"), "{why}");
        assert_eq!(hatch_area(&star), 0.0);
        assert!(trapezoids(&star).is_empty());
        assert!(!Shape::Hatch { loops: star }.is_valid());
        assert!(t.elapsed().as_secs_f64() < 5.0, "{:?}", t.elapsed());
        assert!(hatch_error(&loops).is_none());
    }

    #[test]
    fn hole_touching_the_outline_leaves_no_zero_width_trapezoid() {
        let loops = vec![pts(&[(0., 0.), (10., 0.), (10., 10.), (0., 10.)]), pts(&[(0., 0.), (5., 0.), (5., 5.), (0., 5.)])];
        let tz = trapezoids(&loops);
        assert_eq!(tz.len(), 2, "{tz:?}");
        assert!(tz.iter().all(|q| q[1].x - q[0].x > 0.0 || q[2].x - q[3].x > 0.0), "{tz:?}");
        assert_eq!(hatch_area(&loops), 75.0);
    }

    #[test]
    fn text_width_follows_the_preview_font() {
        // Ubuntu Light: 'W' is 0.921 em, 'i' 0.237 em, digits 0.564 em; em = 1.42 h
        assert!((text_width("W", 10.0) - 0.921 * 14.2).abs() < 1e-9);
        assert!((text_width("i", 10.0) - 0.237 * 14.2).abs() < 1e-9);
        assert!((text_width("12\n3", 1.0) - 2.0 * 0.564 * 1.42).abs() < 1e-9, "widest line");
        // the CAD symbols DXF %%c / %%d / %%p decode to: 'Ø' 0.774, '°' 0.318, '±' 0.564 em
        assert!((text_width("Ø°±", 10.0) - (774.0 + 318.0 + 564.0) / 1000.0 * 14.2).abs() < 1e-9);
        assert!((text_width("a\tb", 10.0) - (0.509 + 0.228 + 0.583) * 14.2).abs() < 1e-9, "tab draws as a space");
        // most combining marks sit on the letter before; the font sets U+0311 with an advance
        assert!((text_width("a\u{301}b", 10.0) - (0.509 + 0.583) * 14.2).abs() < 1e-9);
        assert!((text_width("a\u{311}b", 10.0) - (0.509 + 0.376 + 0.583) * 14.2).abs() < 1e-9);
        let t = Shape::Text { p: v2(0.0, 0.0), h: 10.0, rot: 0.0, s: "WIDE MEMO WWW".into() };
        let bb = t.bbox();
        assert!((bb.max.x - 123.5968).abs() < 1e-6, "{bb:?}");
        assert!((bb.max.y - 10.0).abs() < 1e-9);
    }

    /// The width table stays in step with the font the previews draw.
    #[cfg(feature = "png")]
    #[test]
    fn text_width_table_matches_the_drawn_font() {
        let extra = [
            '\t', '\u{2013}', '\u{2014}', '\u{2026}', '\u{2019}', '\u{201c}', '\u{2022}', '\u{3a9}', '\u{3bc}', //
            '\u{3c0}', '\u{221e}', '\u{2300}', '\u{2192}', '\u{4e2d}', '\u{1}', '\u{2003}', '\u{301}', '\u{200b}',
            '\u{fe0f}', '\u{20dd}', '\u{e0041}', '\u{202e}', '\u{5b0}', '\u{34f}',
        ];
        // every control character, combining mark and invisible formatting character too
        let marks = (0..=0x10ffff).filter_map(char::from_u32).filter(|&c| c.is_control() || combining(c) || ignorable(c));
        // every character the font maps, and a spread of those it lacks
        use skrifa::MetadataProvider;
        let font = skrifa::FontRef::new(epaint_default_fonts::UBUNTU_LIGHT).unwrap();
        let mapped: Vec<char> = font.charmap().mappings().filter_map(|(c, _)| char::from_u32(c)).collect();
        assert!(mapped.len() > 1150, "{}", mapped.len());
        let spread = (0..=0x10ffff).step_by(97).filter_map(char::from_u32);
        for c in (' '..='~').chain('\u{a0}'..='\u{ff}').chain(extra).chain(marks).chain(mapped).chain(spread) {
            let s = c.to_string();
            let drawn = crate::png::text_width(&s, (TEXT_EM * 1000.0) as f32) as f64;
            assert!((text_width(&s, 1000.0) - drawn).abs() < 0.01, "{c:?}: {} vs {drawn}", text_width(&s, 1000.0));
        }
        // U+0100 'Ā' as the font sets it, not a digit's width; a CJK
        // character it lacks as its half-em box
        assert_eq!(advance('\u{100}'), 0.641);
        assert_eq!(advance('\u{4e2d}'), 0.5);
    }

    #[test]
    fn mirrored_text_lands_on_the_mirror_image_of_its_box() {
        let t = Shape::Text { p: v2(5.0, 5.0), h: 5.0, rot: 0.0, s: "Mirror me".into() };
        let b = t.bbox();
        let m = t.transform(&Affine::mirror(v2(0.0, -1.0), v2(0.0, 1.0)));
        let mb = m.bbox();
        assert!((mb.min.x + b.max.x).abs() < 1e-9 && (mb.max.x + b.min.x).abs() < 1e-9, "{b:?} -> {mb:?}");
        assert!((mb.min.y - b.min.y).abs() < 1e-9 && (mb.max.y - b.max.y).abs() < 1e-9, "{b:?} -> {mb:?}");
        let Shape::Text { rot, .. } = m else { panic!() };
        assert_eq!(rot, 0.0, "stays readable");
        // about a horizontal line: y 5..10 goes to -10..-5, not -5..0
        let f = t.transform(&Affine::mirror(v2(-1.0, 0.0), v2(1.0, 0.0)));
        let fb = f.bbox();
        assert!((fb.min.y + 10.0).abs() < 1e-9 && (fb.max.y + 5.0).abs() < 1e-9, "{fb:?}");
        assert!((fb.min.x - b.min.x).abs() < 1e-9, "{fb:?}");
        // multi-line text, mirrored about a slanted line, keeps its box centre on the image
        let ml = Shape::Text { p: v2(3.0, 1.0), h: 2.0, rot: 30.0, s: "A\nBB\nCCC".into() };
        let mir = Affine::mirror(v2(0.0, 0.0), v2(1.0, 2.0));
        let c = |s: &Shape| {
            let k = s.text_corners().unwrap();
            (k[0] + k[2]) * 0.5
        };
        assert!((c(&ml.transform(&mir)) - mir.apply(c(&ml))).len() < 1e-9);
        // plain moves and rotations still carry the start point along
        let r = t.transform(&Affine::rotate_about(v2(0.0, 0.0), 90.0));
        let Shape::Text { p, rot, .. } = r else { panic!() };
        assert!((p - v2(-5.0, 5.0)).len() < 1e-9 && (rot - 90.0).abs() < 1e-9);
    }

    fn off_pts(xy: &[(f64, f64)], closed: bool, d: f64) -> Option<Vec<V2>> {
        match offset(&Shape::Poly { pts: pts(xy), closed }, d)? {
            Shape::Poly { pts, .. } => Some(pts),
            s => panic!("{s:?}"),
        }
    }

    /// Same outline, any starting vertex, within 1e-9.
    fn same_loop(a: &[V2], b: &[V2]) -> bool {
        a.len() == b.len() && (0..b.len()).any(|k| a.iter().enumerate().all(|(i, p)| p.dist(b[(i + k) % b.len()]) < 1e-9))
    }

    #[test]
    fn offset_drops_edges_that_shrink_away() {
        // outward: a notch narrower than 2d fills in, whatever its walls' heights
        let u = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (7.0, 10.0), (7.0, 3.0), (3.0, 3.0), (3.0, 10.0), (0.0, 10.0)];
        let sq = |a: f64, b: f64| pts(&[(a, a), (b, a), (b, b), (a, b)]);
        assert!(same_loop(&off_pts(&u, true, 2.5).unwrap(), &sq(-2.5, 12.5)));
        assert!(same_loop(&off_pts(&u, true, 1.0).unwrap(), &pts(&[(-1.0, -1.0), (11.0, -1.0), (11.0, 11.0), (6.0, 11.0), (6.0, 4.0), (4.0, 4.0), (4.0, 11.0), (-1.0, 11.0)])));
        let lop = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (7.0, 10.0), (7.0, 3.0), (3.0, 3.0), (3.0, 8.0), (0.0, 8.0)];
        let want = pts(&[(-2.5, -2.5), (12.5, -2.5), (12.5, 12.5), (4.5, 12.5), (4.5, 10.5), (-2.5, 10.5)]);
        assert!(same_loop(&off_pts(&lop, true, 2.5).unwrap(), &want));
        let rev: Vec<(f64, f64)> = lop.iter().rev().copied().collect();
        assert!(same_loop(&off_pts(&rev, true, 2.5).unwrap().into_iter().rev().collect::<Vec<_>>(), &want), "either winding");
        // inward: a chamfer smaller than the offset goes, leaving a square
        let ch = [(0.0, 0.0), (10.0, 0.0), (10.0, 9.5), (9.5, 10.0), (0.0, 10.0)];
        assert!(same_loop(&off_pts(&ch, true, -1.0).unwrap(), &sq(1.0, 9.0)));
        // a 100x50 rectangle with r=2 corners in 8 segments, offset in by 3
        let mut rr = Vec::new();
        for (cx, cy, a0) in [(98.0, 2.0, -90.0), (98.0, 48.0, 0.0), (2.0, 48.0, 90.0), (2.0, 2.0, 180.0)] {
            rr.extend((0..=8).map(|k| polar(2.0, a0 + 90.0 * k as f64 / 8.0) + v2(cx, cy)).map(|p| (p.x, p.y)));
        }
        let o = off_pts(&rr, true, -3.0).unwrap();
        assert!(same_loop(&o, &pts(&[(3.0, 3.0), (97.0, 3.0), (97.0, 47.0), (3.0, 47.0)])), "{o:?}");
        assert_eq!(off_pts(&rr, true, -1.5).unwrap().len(), rr.len(), "rounded corners kept while they fit");
        // open polylines: a small dip or bump on the offset side closes up
        let dip = [(0.0, 0.0), (5.0, 0.0), (5.0, -0.01), (5.01, -0.01), (5.01, 0.0), (10.0, 0.0)];
        assert!(same_loop(&off_pts(&dip, false, 1.0).unwrap(), &pts(&[(0.0, 1.0), (10.0, 1.0)])));
        let bump = [(0.0, 0.0), (10.0, 0.0), (10.0, 1.0), (11.0, 1.0), (11.0, 0.0), (20.0, 0.0)];
        assert!(same_loop(&off_pts(&bump, false, -0.6).unwrap(), &pts(&[(0.0, -0.6), (20.0, -0.6)])));
        // an L offset into its corner keeps what is left, until nothing is
        let l = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        assert!(same_loop(&off_pts(&l, false, 9.0).unwrap(), &pts(&[(0.0, 9.0), (1.0, 9.0), (1.0, 10.0)])));
        assert_eq!(off_pts(&l, false, 15.0), None);
        assert_eq!(off_pts(&l, false, 20.0), None);
        // a first edge that shrinks away: the offset starts where it vanished
        let hook = [(0.0, 0.0), (0.3, 0.0), (0.3, 0.3), (10.0, 0.3)];
        assert!(same_loop(&off_pts(&hook, false, 1.0).unwrap(), &pts(&[(-0.7, 0.3), (-0.7, 1.3), (10.0, 1.3)])));
        // whole outlines still vanish or invert
        let s10 = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        assert_eq!(off_pts(&s10, true, -5.0), None);
        assert_eq!(off_pts(&s10, true, -6.0), None);
        assert!(same_loop(&off_pts(&s10, true, -4.9).unwrap(), &sq(4.9, 5.1)));
        assert_eq!(off_pts(&[(0.0, 0.0), (10.0, 0.0), (5.0, 8.0)], true, -4.0), None);
        // collinear points are kept, and a zero-width spike is no edge
        assert_eq!(off_pts(&[(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], true, 1.0).unwrap().len(), 5);
        let spike = [(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (15.0, 5.0), (10.0, 5.0), (10.0, 10.0), (0.0, 10.0)];
        assert!(same_loop(&off_pts(&spike, true, -1.0).unwrap(), &pts(&[(1.0, 1.0), (9.0, 1.0), (9.0, 5.0), (9.0, 9.0), (1.0, 9.0)])));
    }

    /// Inward offsets of convex outlines, however many edges collapse on the
    /// way, are the intersection of the shifted half-planes.
    #[test]
    fn inward_offsets_of_convex_outlines_match_clipping() {
        let mut rng = Lcg(7);
        for case in 0..300 {
            // a convex polygon: sorted random angles on an ellipse, some edges tiny
            let n = 3 + rng.int(40) as usize;
            let mut angs: Vec<f64> = (0..n).map(|_| rng.next() * 360.0).collect();
            angs.sort_by(f64::total_cmp);
            angs.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
            if angs.len() < 3 {
                continue;
            }
            let (rx, ry) = (5.0 + rng.next() * 20.0, 5.0 + rng.next() * 20.0);
            let poly: Vec<V2> = angs.iter().map(|&a| v2(rx * a.to_radians().cos(), ry * a.to_radians().sin())).collect();
            let d = rng.next() * rx.min(ry) * 1.1;
            // clip a big square by every edge's shifted half-plane
            let mut clip = vec![v2(-1e3, -1e3), v2(1e3, -1e3), v2(1e3, 1e3), v2(-1e3, 1e3)];
            for (a, b) in poly_segs(&poly, true) {
                let nrm = (b - a).norm().perp();
                let side = |p: V2| (p - a).dot(nrm) - d;
                let mut next = Vec::new();
                for i in 0..clip.len() {
                    let (p, q) = (clip[i], clip[(i + 1) % clip.len()]);
                    let (sp, sq) = (side(p), side(q));
                    if sp >= 0.0 {
                        next.push(p);
                    }
                    if (sp >= 0.0) != (sq >= 0.0) {
                        next.push(p.lerp(q, sp / (sp - sq)));
                    }
                }
                clip = next;
                if clip.len() < 3 {
                    break;
                }
            }
            let want = if clip.len() < 3 { 0.0 } else { shoelace(&clip).abs() * 0.5 };
            let xy: Vec<(f64, f64)> = poly.iter().map(|p| (p.x, p.y)).collect();
            match off_pts(&xy, true, -d) {
                Some(o) => {
                    let got = shoelace(&o) * 0.5;
                    assert!((got - want).abs() < 1e-6 * (1.0 + want), "case {case}: area {got} vs {want}");
                    for w in poly_segs(&o, true) {
                        assert!((w.1 - w.0).len() > 1e-9, "case {case}: zero-length edge left");
                    }
                }
                None => assert!(want < 1e-6 * rx * ry, "case {case}: refused, but {want} is left"),
            }
        }
    }

    /// Any polyline, however tangled, offsets to finite points or to None,
    /// and a closed result keeps the outline's winding.
    #[test]
    fn offsets_of_random_polylines_stay_finite() {
        let mut rng = Lcg(11);
        for case in 0..2000 {
            let n = 2 + rng.int(30) as usize;
            // a coarse grid: plenty of repeated points, spikes and collinear runs
            let s = [10.0, 0.25, 1e3][case % 3];
            let xy: Vec<(f64, f64)> = (0..n).map(|_| (rng.int(9) * s, rng.int(9) * s)).collect();
            let closed = case % 2 == 0;
            let d = (rng.next() - 0.5) * 3.0 * s;
            if let Some(o) = off_pts(&xy, closed, d) {
                assert!(o.iter().all(|p| p.x.is_finite() && p.y.is_finite()), "case {case}: {xy:?} by {d}: {o:?}");
                if closed {
                    let a0 = shoelace(&pts(&xy));
                    assert!(o.len() >= 3 && (a0 > 0.0) == (shoelace(&o) > 0.0), "case {case}");
                }
            }
        }
    }

    /// An outline far from the origin offsets like the same outline at it.
    #[test]
    fn offsets_far_from_the_origin_match_the_same_outline_at_it() {
        let both = |xy: &[(f64, f64)], o: V2, closed: bool, d: f64| {
            let far: Vec<(f64, f64)> = xy.iter().map(|&(x, y)| (x + o.x, y + o.y)).collect();
            let (a, b) = (off_pts(xy, closed, d).unwrap(), off_pts(&far, closed, d).unwrap());
            assert_eq!(a.len(), b.len(), "{a:?} vs {b:?}");
            assert!(a.iter().zip(&b).all(|(p, q)| (*p + o).dist(*q) < 1e-6), "{a:?} vs {b:?}");
            a
        };
        // each edge of `o` lies |d| from the line of the same edge of `xy`
        let parallel = |xy: &[(f64, f64)], o: &[V2], closed: bool, d: f64| {
            for ((a, b), (p, q)) in poly_segs(&pts(xy), closed).into_iter().zip(poly_segs(o, closed)) {
                let n = (b - a).norm().perp();
                for r in [p, q] {
                    assert!(((r - a).dot(n).abs() - d.abs()).abs() < 1e-9, "{xy:?} by {d}: {o:?}");
                }
            }
        };
        // a 10 x 10 outline with a 0.0028 chamfer, at UTM coordinates
        let ch = [(0.0, 0.0), (10.0, 0.0), (10.002, 0.002), (10.002, 10.0), (0.0, 10.0)];
        for d in [1e-4, -1e-4] {
            let o = both(&ch, v2(500000.0, 5000000.0), true, d);
            assert_eq!(o.len(), 5, "chamfer kept: {o:?}");
            parallel(&ch, &o, true, d);
            assert_eq!(shoelace(&o) > shoelace(&pts(&ch)), d > 0.0);
        }
        let far: Vec<(f64, f64)> = ch.iter().map(|&(x, y)| (x + 500000.0, y + 5000000.0)).collect();
        let o = off_pts(&far, true, 1e-4).unwrap();
        assert!(shoelace(&o) * 0.5 > 100.0239 && shoelace(&o) * 0.5 < 100.024, "{}", shoelace(&o) * 0.5);
        // an open polyline with a chamfer at 1e8
        let op = [(0.0, 0.0), (10.0, 0.0), (10.05, 0.05), (10.05, 10.0)];
        let o = both(&op, v2(1e8, 1e8), false, 1e-3);
        assert_eq!(o.len(), 4, "{o:?}");
        parallel(&op, &o, false, 1e-3);
        // other outlines, well away from the origin
        let u = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (7.0, 10.0), (7.0, 3.0), (3.0, 3.0), (3.0, 10.0), (0.0, 10.0)];
        for d in [2.5, 1.0, -1.0] {
            both(&u, v2(3e6, -7e6), true, d);
        }
        both(&[(0.0, 0.0), (0.3, 0.0), (0.3, 0.3), (10.0, 0.3)], v2(-4e7, 2e5), false, 1.0);
        // an offset far bigger than the outline's short sides
        let thin = [(0.0, 0.0), (100.0, 0.0), (100.0, 1e-5), (0.0, 1e-5)];
        let o = off_pts(&thin, true, 20000.0).unwrap();
        assert!(same_loop(&o, &pts(&[(-2e4, -2e4), (20100.0, -2e4), (20100.0, 20000.00001), (-2e4, 20000.00001)])), "{o:?}");
        let o = off_pts(&thin, false, -20000.0).unwrap();
        assert!(same_loop(&o, &pts(&[(0.0, -2e4), (20100.0, -2e4), (20100.0, 20000.00001), (0.0, 20000.00001)])), "{o:?}");
    }

    /// Turns a hair short of straight back mitre out to finite points.
    #[test]
    fn hairpin_turns_offset_to_their_mitres() {
        for (tip, x) in [(3e-8, 10.0 + 2.0 / 3e-9), (1e-7, 10.0 + 2e8)] {
            let o = off_pts(&[(0.0, 0.0), (10.0, 0.0), (0.0, tip)], false, -1.0).unwrap();
            assert_eq!(o.len(), 3, "{o:?}");
            assert!(o[0].dist(v2(0.0, -1.0)) < 1e-9 && (o[1].x / x - 1.0).abs() < 1e-9 && (o[1].y + 1.0).abs() < 1e-9, "{o:?}");
            assert!(o[2].dist(v2(0.0, 1.0)) < 1e-6, "{o:?}");
        }
        for (xy, closed, d) in [
            (&[(0.0, 0.0), (10.0, 0.0), (0.0, 1e-7)][..], false, 1.0),
            (&[(0.0, 5.0), (0.0, 0.0), (10.0, 0.0), (0.0, 1e-7), (-5.0, 0.0)][..], true, 1.0),
            (&[(0.0, 5.0), (0.0, 0.0), (10.0, 0.0), (0.0, 1e-7), (-5.0, 0.0)][..], true, -0.5),
        ] {
            if let Some(o) = offset_poly(&pts(xy), closed, d) {
                assert!(o.iter().all(|p| p.x.is_finite() && p.y.is_finite()), "{xy:?} by {d}: {o:?}");
            }
        }
    }

    /// Polylines full of turns close to straight back, anywhere and at any
    /// size, offset to finite points or to nothing.
    #[test]
    fn offsets_of_sharp_turns_stay_finite() {
        for seed in 0..4 {
            let mut rng = Lcg(1000 + seed);
            for case in 0..5000 {
                let s = 10f64.powf(rng.next() * 8.0 - 4.0);
                let o = v2(rng.next() - 0.5, rng.next() - 0.5) * [0.0, 1e3, 1e6, 1e8][case % 4];
                let n = 3 + rng.int(6) as usize;
                let (mut p, mut a) = (o, rng.next() * std::f64::consts::TAU);
                let mut v = vec![p];
                for _ in 1..n {
                    p = p + v2(a.cos(), a.sin()) * (s * (0.05 + rng.next()));
                    v.push(p);
                    // mostly a turn 1e-11..1e-5 rad short of straight back
                    let th = if rng.next() < 0.25 { rng.next() * 3.0 } else { 10f64.powf(-5.0 - rng.next() * 6.0) };
                    a += std::f64::consts::PI - th * if rng.next() < 0.5 { 1.0 } else { -1.0 };
                }
                let closed = case % 3 == 0;
                let d = (rng.next() - 0.5) * 4.0 * s;
                if let Some(r) = offset_poly(&v, closed, d) {
                    assert!(r.iter().all(|p| p.x.is_finite() && p.y.is_finite()), "seed {seed} case {case}: {v:?} by {d}: {r:?}");
                }
                if let Some(Shape::Poly { pts, .. }) = offset(&Shape::Poly { pts: v.clone(), closed }, d) {
                    assert!(pts.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
                }
            }
        }
    }

    #[test]
    fn quarter_turns_are_exact() {
        let p = v2(0.1, 2.7);
        for k in -9..=9 {
            let deg = 90.0 * k as f64;
            let r = Affine::rotate(deg);
            assert_eq!(Affine::rotate(-deg).apply(r.apply(p)), p, "{deg}");
            let c = v2(12.5, -3.0);
            let q = v2(7.25, 1.5);
            assert_eq!(Affine::rotate_about(c, -deg).apply(Affine::rotate_about(c, deg).apply(q)), q, "{deg}");
        }
        assert_eq!(Affine::rotate(90.0).apply(v2(1.0, 0.0)), v2(0.0, 1.0));
        assert_eq!(Affine::rotate(-270.0).apply(v2(1.0, 0.0)), v2(0.0, 1.0));
        assert_eq!(Affine::rotate(180.0).apply(v2(1.0, 2.0)), v2(-1.0, -2.0));
        // other angles are unchanged
        let r = Affine::rotate(30.0);
        assert!((r.a - 30f64.to_radians().cos()).abs() < 1e-15 && (r.c - 0.5).abs() < 1e-15);
    }

    #[test]
    fn stretched_text_turns_with_its_baseline() {
        // a block inserted with x scale 2, y scale 1 and rotation 90
        let t = Shape::Text { p: v2(0.0, 0.0), h: 1.0, rot: 0.0, s: "ABC".into() };
        let ins = Affine::scale_xy(2.0, 1.0).then(&Affine::rotate(90.0)).then(&Affine::translate(v2(100.0, 100.0)));
        let Shape::Text { p, rot, h, .. } = t.transform(&ins) else { panic!() };
        assert!((p - v2(100.0, 100.0)).len() < 1e-9 && (rot - 90.0).abs() < 1e-9, "{p:?} {rot}");
        assert!((h - 2f64.sqrt()).abs() < 1e-9);
        // slanted text under a stretch follows the image of its baseline
        let t = Shape::Text { p: v2(1.0, 1.0), h: 1.0, rot: 45.0, s: "A".into() };
        let Shape::Text { p, rot, .. } = t.transform(&Affine::scale_xy(1.0, 3.0)) else { panic!() };
        assert!((p - v2(1.0, 3.0)).len() < 1e-9 && (rot - 3f64.atan().to_degrees()).abs() < 1e-9, "{p:?} {rot}");
        // a stretch that also mirrors keeps the text readable on the image of its box
        let m = Affine::scale_xy(-2.0, 1.0);
        let t = Shape::Text { p: v2(5.0, 0.0), h: 1.0, rot: 0.0, s: "AB".into() };
        let c = |s: &Shape| {
            let k = s.text_corners().unwrap();
            (k[0] + k[2]) * 0.5
        };
        let r = t.transform(&m);
        let Shape::Text { rot, .. } = r else { panic!() };
        assert_eq!(rot, 0.0);
        assert!((c(&r) - m.apply(c(&t))).len() < 1e-9);
    }

    #[test]
    fn solid_draw_bbox_covers_cut_away_outlines() {
        let so = crate::solid::parse("box(0,0,0 100,60,20) - cyl(100,30,-10 20 40)", &|r| Err(format!("no {r}"))).unwrap();
        let s = Shape::Solid(Box::new(so));
        assert_eq!(s.bbox(), BBox::of(v2(0.0, 0.0), v2(100.0, 60.0)), "material extent");
        let d = s.draw_bbox();
        assert!(d.max.x >= 120.0 - 1e-9 && d.min.y <= 10.0 && d.max.y >= 60.0, "{d:?}");
        let l = Shape::Line { a: v2(0.0, 0.0), b: v2(1.0, 2.0) };
        assert_eq!(l.draw_bbox(), l.bbox());
    }
}
