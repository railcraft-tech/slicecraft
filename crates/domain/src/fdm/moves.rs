//! The moves in a slicer's G-code: where the nozzle goes, and how much new
//! filament it lays down on the way.

/// One `G0`, `G1`, `G2`, or `G3`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Move {
    /// Where the nozzle was: X, Y, Z in mm.
    pub from: [f64; 3],
    pub to: [f64; 3],
    /// How far the extruder turns, mm of filament; negative pulls back.
    pub e: f64,
    /// New filament laid down, mm: `e` without what repays a retraction.
    pub fed: f64,
    /// An arc in the XY plane instead of a straight line.
    pub arc: Option<Arc>,
}

/// An arc about `centre`, from the move's start to its end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arc {
    pub centre: [f64; 2],
    pub clockwise: bool,
}

impl Move {
    /// Whether the nozzle moves over the plate, not only up or down.
    pub fn over_plate(&self) -> bool {
        self.arc.is_some() || self.from[0] != self.to[0] || self.from[1] != self.to[1]
    }

    /// The points the move passes over the plate, after its start. An arc is
    /// cut into chords no more than 0.01 mm off it.
    pub fn points(&self) -> impl Iterator<Item = [f64; 2]> {
        let end = [self.to[0], self.to[1]];
        let chords = self.arc.map(|arc| self.chords(&arc));
        chords.into_iter().flatten().chain([end])
    }

    /// The points on an arc between its ends.
    fn chords(&self, arc: &Arc) -> impl Iterator<Item = [f64; 2]> {
        let (centre, end) = (arc.centre, [self.to[0], self.to[1]]);
        let from = [self.from[0] - arc.centre[0], self.from[1] - arc.centre[1]];
        let to = [end[0] - arc.centre[0], end[1] - arc.centre[1]];
        let radius = from[0].hypot(from[1]);
        let start = from[1].atan2(from[0]);
        let turn = std::f64::consts::TAU;
        let mut sweep = (to[1].atan2(to[0]) - start).rem_euclid(turn);
        if arc.clockwise {
            sweep -= turn;
        }
        // Back where it began: a full circle, not no move.
        if sweep.abs() < 1e-9 || (sweep.abs() - turn).abs() < 1e-9 {
            sweep = if arc.clockwise { -turn } else { turn };
        }
        let step = 2.0 * (1.0 - 0.01 / radius.max(0.02)).acos();
        let n = (sweep.abs() / step).ceil().clamp(1.0, 720.0);
        (1..n as u32).map(move |i| {
            let a = start + sweep * f64::from(i) / n;
            [centre[0] + radius * a.cos(), centre[1] + radius * a.sin()]
        })
    }
}

/// The printer's state while G-code is read, line by line and in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Machine {
    at: [f64; 3],
    /// `G91`: positions are relative to the last one.
    relative: bool,
    /// `M82` absolute extrusion (the slicers default to relative, `M83`).
    absolute_e: bool,
    last_e: f64,
    /// Filament pulled back and not yet pushed out again: extrusion that
    /// repays it is not new material.
    retracted: f64,
    /// The `T<n>` in use, from 0.
    tool: usize,
}

/// The letters and numbers of a line: `G1 X10 E.5` is G 1, X 10, E 0.5.
fn words(code: &str) -> impl Iterator<Item = (u8, f64)> + '_ {
    let mut rest = code;
    std::iter::from_fn(move || loop {
        let letter = *rest.as_bytes().first()?;
        // A line outside ASCII is not a command.
        rest = rest.get(1..)?;
        if !letter.is_ascii_alphabetic() {
            continue;
        }
        let end = rest
            .bytes()
            .position(|b| !matches!(b, b'0'..=b'9' | b'.' | b'-' | b'+'))
            .unwrap_or(rest.len());
        let (number, after) = rest.split_at(end);
        rest = after;
        if let Ok(value) = number.parse() {
            return Some((letter, value));
        }
    })
}

/// The tool a `T<n>` line selects. Slicers use `T1000` and the like for
/// other things.
pub fn tool_line(code: &str) -> Option<usize> {
    let digits = code.strip_prefix('T')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

impl Machine {
    /// The tool in use, from 0.
    pub fn tool(&self) -> usize {
        self.tool
    }

    /// Filament pulled back and not yet pushed out again, mm.
    pub fn retracted(&self) -> f64 {
        self.retracted
    }

    /// Follow one line. Gives the move when the line is one.
    pub fn run(&mut self, line: &str) -> Option<Move> {
        let code = line.split(';').next().unwrap_or_default().trim();
        // Everything else a slicer writes is a macro or a setting.
        let &[letter @ (b'G' | b'M' | b'T'), b'0'..=b'9', ..] = code.as_bytes() else {
            return None;
        };
        if letter == b'T' {
            if let Some(n) = tool_line(code).filter(|n| *n < 64) {
                self.tool = n;
            }
            return None;
        }
        let mut words = words(code);
        let (letter, number) = words.next()?;
        match (letter, number as u32) {
            (b'M', 82) => self.absolute_e = true,
            (b'M', 83) => self.absolute_e = false,
            (b'G', 90) => self.relative = false,
            (b'G', 91) => self.relative = true,
            (b'G', 92) => {
                for (letter, value) in words {
                    match letter {
                        b'X' => self.at[0] = value,
                        b'Y' => self.at[1] = value,
                        b'Z' => self.at[2] = value,
                        b'E' => self.last_e = value,
                        _ => {}
                    }
                }
            }
            (b'G', g @ 0..=3) => return Some(self.travel(g, words)),
            _ => {}
        }
        None
    }

    fn travel(&mut self, g: u32, words: impl Iterator<Item = (u8, f64)>) -> Move {
        let from = self.at;
        let (mut e, mut centre) = (0.0, [from[0], from[1]]);
        for (letter, value) in words {
            let axis = match letter {
                b'X' => 0,
                b'Y' => 1,
                b'Z' => 2,
                b'I' => {
                    centre[0] += value;
                    continue;
                }
                b'J' => {
                    centre[1] += value;
                    continue;
                }
                b'E' => {
                    e = if self.absolute_e {
                        value - self.last_e
                    } else {
                        value
                    };
                    self.last_e += e;
                    continue;
                }
                _ => continue,
            };
            self.at[axis] = if self.relative {
                from[axis] + value
            } else {
                value
            };
        }
        let fed = if e < 0.0 {
            self.retracted -= e;
            0.0
        } else {
            let repaid = e.min(self.retracted);
            self.retracted -= repaid;
            // What rounding leaves of a retraction is not one.
            if self.retracted < 1e-6 {
                self.retracted = 0.0;
            }
            e - repaid
        };
        Move {
            from,
            to: self.at,
            e,
            fed,
            arc: (g >= 2 && centre != [from[0], from[1]]).then_some(Arc {
                centre,
                clockwise: g == 2,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moves(text: &str) -> Vec<Move> {
        let mut m = Machine::default();
        text.lines().filter_map(|l| m.run(l)).collect()
    }

    #[test]
    fn new_filament_is_what_repays_no_retraction() {
        let m = moves("M83\nG1 X10 Y5 E.5 F3000 ; wall\nG1 E-.8 F1800\nG1 X20\nG1 E.8\nG1  X21.5  E0.1\nSET_X E=5\nG4 S0");
        let fed: Vec<f64> = m.iter().map(|m| m.fed).collect();
        assert_eq!(fed, [0.5, 0.0, 0.0, 0.0, 0.1]);
        assert_eq!((m[1].e, m[1].over_plate()), (-0.8, false));
        assert_eq!((m[4].from, m[4].to), ([20.0, 5.0, 0.0], [21.5, 5.0, 0.0]));
        // Absolute extrusion, reset by G92.
        let m = moves("M82\nG1 X1 E2\nG1 X2 E3.5\nG92 E0\nG1 X3 E.5");
        let fed: Vec<f64> = m.iter().map(|m| m.fed).collect();
        assert_eq!(fed, [2.0, 1.5, 0.5]);
    }

    #[test]
    fn relative_moves_and_tools_are_followed() {
        let mut m = Machine::default();
        m.run("G1 X10 Y10 Z1");
        m.run("G91");
        let up = m.run("G1 Z.4").unwrap();
        assert_eq!(up.to, [10.0, 10.0, 1.4]);
        m.run("G90");
        m.run("T2 ; slot 3");
        assert_eq!(m.tool(), 2);
        m.run("T1000");
        assert_eq!(m.tool(), 2);
        assert_eq!(m.run("TIMELAPSE_TAKE_FRAME"), None);
        assert_eq!(m.run("zażółć"), None);
    }

    #[test]
    fn arcs_become_chords_on_their_circle() {
        // A quarter turn counter-clockwise about the origin, then the long
        // way back, clockwise.
        let m = moves("G1 X10 Y0\nG3 X0 Y10 I-10 J0 E1\nG2 X0 Y10 I0 J-10 E1");
        let quarter: Vec<_> = m[1].points().collect();
        assert_eq!(*quarter.last().unwrap(), [0.0, 10.0]);
        assert!(quarter
            .iter()
            .all(|p| (p[0].hypot(p[1]) - 10.0).abs() < 1e-9));
        assert!(quarter.iter().all(|p| p[0] > -1e-9 && p[1] > 0.0));
        // Ending where it starts is a whole circle.
        let circle: Vec<_> = m[2].points().collect();
        assert!(circle.iter().any(|p| p[1] < -9.9));
        assert!(circle[0][0] > 0.0, "clockwise from the top goes right");
    }
}
