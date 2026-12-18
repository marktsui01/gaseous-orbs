use std::collections::HashMap;

type CellBucket<T> = Vec<(f32, f32, T)>;

/// Uniform 2D spatial hash grid for fast proximity queries on large universes.
#[derive(Debug, Clone)]
pub struct SpatialGrid<T> {
    cell_size: f32,
    cells: HashMap<(i32, i32), CellBucket<T>>,
    min_cx: i32,
    max_cx: i32,
    min_cy: i32,
    max_cy: i32,
    empty: bool,
}

impl<T> SpatialGrid<T> {
    pub fn with_capacity(cell_size: f32, expected_items: usize) -> Self {
        let cell_size = if cell_size.is_finite() && cell_size >= 1.0 {
            cell_size
        } else {
            50.0
        };
        Self {
            cell_size,
            cells: HashMap::with_capacity(expected_items.max(16)),
            min_cx: 0,
            max_cx: 0,
            min_cy: 0,
            max_cy: 0,
            empty: true,
        }
    }

    #[inline]
    fn cell_coords(&self, x: f32, y: f32) -> (i32, i32) {
        (
            (x / self.cell_size).floor() as i32,
            (y / self.cell_size).floor() as i32,
        )
    }

    pub fn insert(&mut self, x: f32, y: f32, item: T) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        let (cx, cy) = self.cell_coords(x, y);
        if self.empty {
            self.min_cx = cx;
            self.max_cx = cx;
            self.min_cy = cy;
            self.max_cy = cy;
            self.empty = false;
        } else {
            self.min_cx = self.min_cx.min(cx);
            self.max_cx = self.max_cx.max(cx);
            self.min_cy = self.min_cy.min(cy);
            self.max_cy = self.max_cy.max(cy);
        }
        self.cells.entry((cx, cy)).or_default().push((x, y, item));
    }

    pub fn for_each_within<F>(&self, x: f32, y: f32, radius: f32, mut f: F)
    where
        F: FnMut(f32, f32, &T),
    {
        if self.empty || !x.is_finite() || !y.is_finite() || !radius.is_finite() || radius < 0.0 {
            return;
        }
        let r2 = radius * radius;
        let cx0 = (((x - radius) / self.cell_size).floor() as i32).max(self.min_cx);
        let cx1 = (((x + radius) / self.cell_size).floor() as i32).min(self.max_cx);
        let cy0 = (((y - radius) / self.cell_size).floor() as i32).max(self.min_cy);
        let cy1 = (((y + radius) / self.cell_size).floor() as i32).min(self.max_cy);
        if cx0 > cx1 || cy0 > cy1 {
            return;
        }
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                if let Some(bucket) = self.cells.get(&(cx, cy)) {
                    for (ix, iy, item) in bucket {
                        let dx = *ix - x;
                        let dy = *iy - y;
                        if dx * dx + dy * dy <= r2 {
                            f(*ix, *iy, item);
                        }
                    }
                }
            }
        }
    }

    pub fn any_within<F>(&self, x: f32, y: f32, radius: f32, mut pred: F) -> bool
    where
        F: FnMut(f32, f32, &T) -> bool,
    {
        if self.empty || !x.is_finite() || !y.is_finite() || !radius.is_finite() || radius < 0.0 {
            return false;
        }
        let r2 = radius * radius;
        let cx0 = (((x - radius) / self.cell_size).floor() as i32).max(self.min_cx);
        let cx1 = (((x + radius) / self.cell_size).floor() as i32).min(self.max_cx);
        let cy0 = (((y - radius) / self.cell_size).floor() as i32).max(self.min_cy);
        let cy1 = (((y + radius) / self.cell_size).floor() as i32).min(self.max_cy);
        if cx0 > cx1 || cy0 > cy1 {
            return false;
        }
        for cx in cx0..=cx1 {
            for cy in cy0..=cy1 {
                if let Some(bucket) = self.cells.get(&(cx, cy)) {
                    for (ix, iy, item) in bucket {
                        let dx = *ix - x;
                        let dy = *iy - y;
                        if dx * dx + dy * dy <= r2 && pred(*ix, *iy, item) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_grid_boundary_and_radius_queries() {
        let mut grid = SpatialGrid::with_capacity(50.0, 10);
        grid.insert(0.0, 0.0, 1);
        grid.insert(49.9, 49.9, 2);
        grid.insert(2000.0, 2000.0, 3);
        grid.insert(-10.0, -10.0, 4);

        let mut near_origin = Vec::new();
        grid.for_each_within(0.0, 0.0, 15.0, |_, _, &id| near_origin.push(id));
        near_origin.sort();
        assert_eq!(near_origin, vec![1, 4]);

        assert!(grid.any_within(50.0, 50.0, 1.0, |_, _, &id| id == 2));
        assert!(!grid.any_within(50.0, 50.0, 1.0, |_, _, &id| id == 3));
        assert!(grid.any_within(0.0, 0.0, 5000.0, |_, _, &id| id == 3));
    }
}
