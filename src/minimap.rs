//! Where the lines of the editor sit, for the minimap (`w11ui::minimap`): from lines to scroll
//! offsets and back, with wrapped lines and the window of a large file.

/// Where each line of the text sits in the editor's content (to go from lines to scroll
/// offsets and back): the first row of each line laid out, and the estimate for the others
/// (a large file lays out only a window of lines).
pub struct Geometry {
    /// (y in the content, line) of the first row of each line laid out, in order.
    pub rows: Vec<(f32, usize)>,
    /// Height of a line outside `rows`.
    pub row_h: f32,
}

impl Geometry {
    pub fn line_to_y(&self, line: f32) -> f32 {
        let (Some(&(_, l0)), Some(&(y1, l1))) = (self.rows.first(), self.rows.last()) else {
            return line * self.row_h;
        };
        if line <= l0 as f32 {
            return line * self.row_h;
        }
        if line >= l1 as f32 {
            return y1 + (line - l1 as f32) * self.row_h;
        }
        let i = self.rows.partition_point(|&(_, l)| (l as f32) <= line) - 1;
        let (ya, la) = self.rows[i];
        let yb = self.rows.get(i + 1).map_or(ya + self.row_h, |r| r.0);
        ya + (line - la as f32) * (yb - ya)
    }

    pub fn y_to_line(&self, y: f32) -> f32 {
        let (Some(&(y0, l0)), Some(&(y1, l1))) = (self.rows.first(), self.rows.last()) else {
            return y / self.row_h.max(1.0);
        };
        if y <= y0 {
            return (y / self.row_h.max(1.0)).min(l0 as f32);
        }
        if y >= y1 {
            return l1 as f32 + (y - y1) / self.row_h.max(1.0);
        }
        let i = self.rows.partition_point(|&(ry, _)| ry <= y) - 1;
        let (ya, la) = self.rows[i];
        let yb = self.rows.get(i + 1).map_or(ya + self.row_h, |r| r.0);
        la as f32 + (y - ya) / (yb - ya).max(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_round_trip() {
        let g = Geometry {
            rows: vec![(100.0, 5), (120.0, 6), (160.0, 7), (180.0, 8)],
            row_h: 20.0,
        };
        // before the rows laid out: the estimate
        assert_eq!(g.line_to_y(2.0), 40.0);
        // a wrapped line (6 is two rows)
        assert_eq!(g.line_to_y(6.5), 140.0);
        assert_eq!(g.y_to_line(140.0), 6.5);
        assert_eq!(g.line_to_y(10.0), 220.0);
        assert_eq!(g.y_to_line(220.0), 10.0);
    }
}
