//! Splitting a bar of terminal cells between its parts.

/// Cells of a bar width wide given to used, cached and free key/value blocks out of total.
pub fn kv_cells(used: u64, cached: u64, total: u64, width: usize) -> [usize; 3] {
    match stacked_cells(&[used, cached], total, width)[..] {
        [used_cells, cached_cells, free_cells] => [used_cells, cached_cells, free_cells],
        _ => [0, 0, width],
    }
}

// rounding is mean here. three parts of 33.3% in a bar of 10 cells: round each one -> 3 + 3 + 3 =
// 9, one cell is missing. so round the running sum: 3, 7, 10 -> the parts are 3, 4, 3 and it
// always adds up.
/// Cells of a bar width wide given to each part out of total, then the cells left free.
pub fn stacked_cells(parts: &[u64], total: u64, width: usize) -> Vec<usize> {
    let mut cells = Vec::with_capacity(parts.len() + 1);
    let mut running_sum = 0u64;
    let mut filled = 0;
    for part in parts {
        running_sum = running_sum.saturating_add(*part);
        let reached = cells_up_to(running_sum, total, width).max(filled);
        cells.push(reached - filled);
        filled = reached;
    }
    cells.push(width - filled);
    cells
}

/// How far along a bar an amount out of total reaches, rounded to a whole cell.
fn cells_up_to(amount: u64, total: u64, width: usize) -> usize {
    if total == 0 {
        return 0;
    }
    // these are bytes, so big numbers times the width. u128 so it can never overflow.
    let total = u128::from(total);
    let scaled = u128::from(amount).min(total) * width as u128;
    let rounded = (scaled + total / 2) / total;
    usize::try_from(rounded).unwrap_or(width).min(width)
}
