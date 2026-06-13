//! Pure grid geometry — shared by layout (ui) and spatial navigation (app).

#[derive(Clone, Copy)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

/// Rows/cols for `n` panes: 1=1x1, 2=1x2, 3=1x3, 4=2x2, then √-grid.
pub fn dims(n: usize) -> (usize, usize) {
    match n {
        0 | 1 => (1, 1),
        2 => (1, 2),
        3 => (1, 3),
        4 => (2, 2),
        5 | 6 => (2, 3),
        7..=9 => (3, 3),
        _ => {
            let cols = (n as f64).sqrt().ceil() as usize;
            let rows = n.div_ceil(cols);
            (rows, cols)
        }
    }
}

/// Spatial neighbour of pane `cur` (row-major) in direction `dir`.
/// Stays put when the move would leave the grid or land on an empty cell
/// (partial last row).
pub fn neighbor(n: usize, cur: usize, dir: Dir) -> usize {
    if n == 0 {
        return 0;
    }
    let (rows, cols) = dims(n);
    let row = cur / cols;
    let col = cur % cols;
    let (r, c) = match dir {
        Dir::Left => (row, col.saturating_sub(1)),
        Dir::Right => (row, (col + 1).min(cols - 1)),
        Dir::Up => (row.saturating_sub(1), col),
        Dir::Down => ((row + 1).min(rows - 1), col),
    };
    let idx = r * cols + c;
    if idx >= n {
        cur // target cell is empty (last row partial) — don't move
    } else {
        idx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2x2:  0 1
    //       2 3
    #[test]
    fn quad_spatial_nav() {
        assert_eq!(neighbor(4, 2, Dir::Up), 0); // bottom-left -> top-left
        assert_eq!(neighbor(4, 3, Dir::Up), 1); // bottom-right -> top-right
        assert_eq!(neighbor(4, 0, Dir::Down), 2);
        assert_eq!(neighbor(4, 1, Dir::Down), 3);
        assert_eq!(neighbor(4, 0, Dir::Right), 1);
        assert_eq!(neighbor(4, 1, Dir::Left), 0);
        // edges stay put
        assert_eq!(neighbor(4, 0, Dir::Up), 0);
        assert_eq!(neighbor(4, 0, Dir::Left), 0);
        assert_eq!(neighbor(4, 3, Dir::Down), 3);
    }

    #[test]
    fn row_of_three_no_vertical() {
        // 0 1 2  (single row)
        assert_eq!(neighbor(3, 0, Dir::Down), 0);
        assert_eq!(neighbor(3, 1, Dir::Right), 2);
        assert_eq!(neighbor(3, 2, Dir::Right), 2);
    }

    #[test]
    fn partial_last_row_stays() {
        // n=5 -> 2x3:  0 1 2
        //              3 4 .
        assert_eq!(neighbor(5, 2, Dir::Down), 2); // empty cell below -> stay
        assert_eq!(neighbor(5, 1, Dir::Down), 4);
    }
}
