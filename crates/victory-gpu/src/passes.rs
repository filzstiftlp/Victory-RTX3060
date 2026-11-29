//! Draws by what they are drawn into, and passes left out for speed.
//!
//! `VICTORY_PASSES=1`: with the frame's line, the draws a frame by the size of their first
//! colour target and of their depth target, the busiest first (a pass of the title's is told
//! by what it draws into: the scene at the rendering size, shadows into depth alone, the
//! water's reflection into a small target of its own).
//!
//! `VICTORY_PASS_OUT=<width>x<height>[,<width>x<height>...]`: the draws into a first colour
//! target of one of those sizes, or with no colour target into a depth target of one of them,
//! are left out. What the pass would have drawn stays as its clear left it: a choice of
//! speed over picture, off unless asked for. Each draw the title records is work of the
//! submitting thread a frame waits for (some 9 ms a thousand on an i9-12900H held at 60 %
//! of its clock by heat), whatever it is drawn into.
//!
//! `VICTORY_SHADOW_ROWS_OUT=<row>[,<row>...]`: the sun's shadows are drawn into a depth
//! target of four squares one over the other, a cascade each (640x2560 or 1280x5120 in the
//! Series S profile), 600 to 1,200 draws a frame of 3,400 to 4,400 on the first boat mission
//! (2026-11-29). The draws into the squares named (0 to 3 from the top) are left out: what
//! lies in those cascades' reach casts no shadow.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::object::This;

/// What draws are drawn into: how many colour targets, the first one's size, the depth's,
/// and for a depth alone that is four squares one over the other (the sun's shadow
/// cascades: 640x2560, 1280x5120) which of the four, from the top ([`NO_ROW`]: not one).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Pass {
    colours: u8,
    colour: (u32, u32),
    depth: (u32, u32),
    row: u8,
}

/// [`Pass::row`] of a pass that is not a row of squares.
const NO_ROW: u8 = u8::MAX;

/// The squares of a depth target drawn into alone.
const ROWS: u32 = 4;

/// The passes told apart at once; the ones past these are counted with the last.
const MOST: usize = 64;

static DRAWS: [AtomicU64; MOST] = [const { AtomicU64::new(0) }; MOST];
static LEFT_OUT: [AtomicU64; MOST] = [const { AtomicU64::new(0) }; MOST];
static KNOWN: Mutex<Vec<Pass>> = Mutex::new(Vec::new());

/// `VICTORY_PASSES=1`, and the sizes of `VICTORY_PASS_OUT`.
fn asked() -> &'static (bool, Vec<(u32, u32)>) {
    static ASKED: OnceLock<(bool, Vec<(u32, u32)>)> = OnceLock::new();
    ASKED.get_or_init(|| {
        let line = std::env::var_os("VICTORY_PASSES").is_some_and(|v| v == "1");
        let out = sizes(&std::env::var("VICTORY_PASS_OUT").unwrap_or_default());
        if !out.is_empty() {
            tracing::info!(?out, "draws into targets of these sizes are left out (VICTORY_PASS_OUT)");
        }
        (line, out)
    })
}

/// `<width>x<height>[,...]`; what is not of that form is passed over.
fn sizes(text: &str) -> Vec<(u32, u32)> {
    text.split(',')
        .filter_map(|size| {
            let (w, h) = size.trim().split_once(['x', 'X'])?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        })
        .collect()
}

/// Whether draws are told apart by their targets at all.
pub(crate) fn wanted() -> bool {
    static WANTED: OnceLock<bool> = OnceLock::new();
    *WANTED.get_or_init(|| {
        let (line, out) = asked();
        *line || !out.is_empty() || rows_out() != 0
    })
}

/// A title texture's size on the host (0 by 0: it has no host copy).
fn size(resource: usize) -> (u32, u32) {
    let Some(texture) = crate::resource::host_resource(resource as This) else {
        return (0, 0);
    };
    // SAFETY: a live host resource; its description is its own.
    let desc = unsafe { texture.GetDesc() };
    (desc.Width.min(u64::from(u32::MAX)) as u32, desc.Height)
}

/// The pass of draws into these targets (the title's resources: colour targets, depth or
/// 0): its place in the counts, whether its draws are left out, and the height of one of
/// its squares if it is the four of a depth alone (0: not; its place is then that of the
/// first square, the others follow).
pub(crate) fn of(colours: &[usize], depth: usize) -> (u16, bool, u32) {
    let mut pass = Pass {
        colours: colours.len().min(255) as u8,
        colour: colours.first().map_or((0, 0), |&c| size(c)),
        depth: if depth == 0 { (0, 0) } else { size(depth) },
        row: NO_ROW,
    };
    let square = if squares(pass) { pass.depth.0 } else { 0 };
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if square != 0 {
        pass.row = 0;
    }
    let at = match known.iter().position(|k| *k == pass) {
        Some(at) => at,
        None if square != 0 && known.len() + ROWS as usize <= MOST => {
            known.extend((0..ROWS as u8).map(|row| Pass { row, ..pass }));
            known.len() - ROWS as usize
        }
        None if square == 0 && known.len() < MOST => {
            known.push(pass);
            known.len() - 1
        }
        // (no room to tell it apart: counted with the last, and never by its squares)
        None => return ((MOST - 1) as u16, left_out(pass, &asked().1), 0),
    };
    (at as u16, left_out(pass, &asked().1), square)
}

/// Whether `pass` is a depth drawn into alone that is four squares one over the other.
fn squares(pass: Pass) -> bool {
    pass.colours == 0 && pass.depth.0 != 0 && pass.depth.1 == ROWS * pass.depth.0
}

/// `VICTORY_SHADOW_ROWS_OUT=<row>[,<row>...]` (0 to 3 from the top): the squares of the
/// sun's shadow cascades whose draws are left out. What is not drawn there casts no shadow
/// in that cascade's reach: the far ones are most of the shadows' draws and the least seen.
fn rows_out() -> u8 {
    static OUT: OnceLock<u8> = OnceLock::new();
    *OUT.get_or_init(|| {
        let out = rows(&std::env::var("VICTORY_SHADOW_ROWS_OUT").unwrap_or_default());
        if out != 0 {
            tracing::info!(rows = format_args!("{out:#06b}"), "draws into these squares of the sun's shadow cascades are left out (VICTORY_SHADOW_ROWS_OUT)");
        }
        out
    })
}

/// A bit for each row named in `text` (`<row>[,<row>...]`, rows 0 to 3).
fn rows(text: &str) -> u8 {
    text.split(',')
        .filter_map(|row| row.trim().parse::<u32>().ok())
        .filter(|&row| row < ROWS)
        .fold(0, |bits, row| bits | 1 << row)
}

/// Whether `pass` is one of those `out` names: by its first colour target's size, or by
/// its depth's when it has no colour target.
fn left_out(pass: Pass, out: &[(u32, u32)]) -> bool {
    let by = if pass.colours == 0 { pass.depth } else { pass.colour };
    by != (0, 0) && out.contains(&by)
}

/// A draw of the pass at `at`: counted, and `true` if it is to be left out. `square`: the
/// height of one of its squares ([`of`]), and `top` the top of the viewport it is drawn
/// through, which says which square.
pub(crate) fn draw(at: u16, out: bool, square: u32, top: f32) -> bool {
    let (at, out) = if square == 0 {
        (usize::from(at), out)
    } else {
        let row = ((top.max(0.0) as u32) / square).min(ROWS - 1);
        (usize::from(at) + row as usize, out || rows_out() >> row & 1 != 0)
    };
    let at = at.min(MOST - 1);
    if out {
        LEFT_OUT[at].fetch_add(1, Ordering::Relaxed);
    } else {
        DRAWS[at].fetch_add(1, Ordering::Relaxed);
    }
    out
}

/// With the frame's line: the draws a frame by pass over `frames`, the busiest first.
pub(crate) fn line(frames: f64) {
    if !wanted() {
        return;
    }
    let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut rows: Vec<(f64, f64, Pass)> = known
        .iter()
        .enumerate()
        .map(|(at, &pass)| {
            let [drawn, left] = [&DRAWS, &LEFT_OUT].map(|counts| counts[at].swap(0, Ordering::Relaxed) as f64 / frames);
            (drawn, left, pass)
        })
        .filter(|&(drawn, left, _)| drawn + left >= 0.5)
        .collect();
    rows.sort_by(|a, b| (b.0 + b.1).total_cmp(&(a.0 + a.1)));
    let all: f64 = rows.iter().map(|r| r.0 + r.1).sum();
    let text: Vec<String> = rows
        .iter()
        .take(14)
        .map(|&(drawn, left, pass)| {
            let what = match (pass.colours, pass.depth) {
                (0, (w, h)) if pass.row != NO_ROW => format!("depth {w}x{h} alone, square {}", pass.row),
                (0, (w, h)) => format!("depth {w}x{h} alone"),
                (n, (0, 0)) => format!("{n} of {}x{} without depth", pass.colour.0, pass.colour.1),
                (n, (w, h)) => format!("{n} of {}x{} with depth {w}x{h}", pass.colour.0, pass.colour.1),
            };
            if left > 0.0 { format!("{:.0} LEFT OUT into {what}", left) } else { format!("{:.0} into {what}", drawn) }
        })
        .collect();
    tracing::info!(
        "draws a frame by what they are drawn into (VICTORY_PASSES=1; VICTORY_PASS_OUT=<w>x<h>,.. leaves a pass out): {all:.0} in {} passes: {}",
        rows.len(),
        text.join("; ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_read_and_the_rest_passed_over() {
        assert_eq!(sizes("512x256"), [(512, 256)]);
        assert_eq!(sizes(" 512x256 , 2048X2048,"), [(512, 256), (2048, 2048)]);
        assert_eq!(sizes(""), []);
        assert_eq!(sizes("512, x, 3x, ax4"), []);
    }

    #[test]
    fn a_pass_is_left_out_by_its_colour_or_by_its_depth_alone() {
        let out = [(512, 256), (2048, 2048)];
        let scene = Pass { colours: 4, colour: (960, 540), depth: (960, 540), row: NO_ROW };
        let reflection = Pass { colours: 1, colour: (512, 256), depth: (512, 256), row: NO_ROW };
        let shadows = Pass { colours: 0, colour: (0, 0), depth: (2048, 2048), row: NO_ROW };
        // A scene pass that happens to have a depth of a named size is not a depth-only pass.
        let with_named_depth = Pass { colours: 1, colour: (960, 540), depth: (2048, 2048), row: NO_ROW };
        assert!(!left_out(scene, &out));
        assert!(left_out(reflection, &out));
        assert!(left_out(shadows, &out));
        assert!(!left_out(with_named_depth, &out));
        assert!(!left_out(Pass { colours: 0, colour: (0, 0), depth: (0, 0), row: NO_ROW }, &[(0, 0)]));
    }

    #[test]
    fn the_suns_cascades_are_four_squares_of_a_depth_alone() {
        let depth = |colours, depth| Pass { colours, colour: (0, 0), depth, row: NO_ROW };
        assert!(squares(depth(0, (640, 2560))));
        assert!(squares(depth(0, (1280, 5120))));
        assert!(!squares(depth(0, (960, 540))));
        assert!(!squares(depth(0, (1536, 1536))));
        assert!(!squares(depth(1, (640, 2560))));
        assert!(!squares(depth(0, (0, 0))));
        assert_eq!(rows("2,3"), 0b1100);
        assert_eq!(rows(" 0 , 3, 7, x"), 0b1001);
        assert_eq!(rows(""), 0);
    }
}
