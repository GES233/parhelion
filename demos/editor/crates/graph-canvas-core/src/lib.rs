use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub column: usize,
    pub row: usize,
}

#[derive(Default)]
struct Row {
    start: usize,
    nodes: Vec<usize>,
}

#[derive(Default)]
pub struct ForestLayout {
    cells: Vec<Cell>,
    rows: Vec<Row>,
    forks: Vec<Vec<(usize, usize)>>,
}

impl ForestLayout {
    pub fn build(parents: &[Option<usize>]) -> Result<Self, usize> {
        let mut children = vec![Vec::new(); parents.len()];
        let mut pending = Vec::new();
        for (index, &parent) in parents.iter().enumerate().rev() {
            match parent {
                Some(parent) if parent < index => children[parent].push(index),
                Some(_) => return Err(index),
                None => pending.push(index),
            }
        }
        let mut layout = Self {
            cells: vec![Cell::default(); parents.len()],
            ..Self::default()
        };
        while let Some(index) = pending.pop() {
            let column = parents[index].map_or(0, |parent| layout.cells[parent].column + 1);
            if column == layout.forks.len() {
                layout.forks.push(Vec::new());
            }
            let row = match parents[index] {
                Some(parent) if children[parent].last() == Some(&index) => layout.cells[parent].row,
                _ => {
                    layout.rows.push(Row {
                        start: column,
                        nodes: Vec::new(),
                    });
                    layout.rows.len() - 1
                }
            };
            layout.cells[index] = Cell { column, row };
            layout.rows[row].nodes.push(index);
            pending.extend(children[index].iter().copied());
        }
        for (index, cell) in layout.cells.iter().enumerate() {
            if children[index].len() > 1 {
                let last = children[index][0];
                layout.forks[cell.column].push((cell.row, layout.cells[last].row));
            }
        }
        for column in &mut layout.forks {
            column.sort_unstable();
        }
        Ok(layout)
    }

    pub fn size(&self) -> (usize, usize) {
        (self.forks.len(), self.rows.len())
    }

    pub fn cell(&self, index: usize) -> Cell {
        self.cells[index]
    }

    pub fn visible(
        &self,
        columns: Range<usize>,
        rows: Range<usize>,
    ) -> impl Iterator<Item = usize> + '_ {
        self.rows
            .iter()
            .take(rows.end)
            .skip(rows.start)
            .flat_map(move |row| {
                row.nodes
                    .iter()
                    .take(columns.end.saturating_sub(row.start))
                    .skip(columns.start.saturating_sub(row.start))
                    .copied()
            })
    }

    pub fn forks(&self, column: usize, rows: Range<usize>) -> &[(usize, usize)] {
        let Some(spans) = self.forks.get(column) else {
            return &[];
        };
        let start = spans.partition_point(|&(_, bottom)| bottom < rows.start);
        let end = spans.partition_point(|&(top, _)| top < rows.end);
        &spans[start..end.max(start)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_and_multiple_roots_have_distinct_lanes() {
        let layout =
            ForestLayout::build(&[None, Some(0), Some(1), Some(0), Some(1), None]).unwrap();
        assert_eq!(layout.size(), (3, 4));
        assert_eq!(
            layout.visible(0..3, 0..4).collect::<Vec<_>>(),
            [0, 1, 2, 4, 3, 5]
        );
        assert_eq!(layout.visible(1..3, 1..3).collect::<Vec<_>>(), [4, 3]);
        assert_eq!(layout.forks(0, 1..2), [(0, 2)]);
        assert!(layout.forks(1, 2..4).is_empty());
        assert_eq!(ForestLayout::build(&[Some(0)]).err(), Some(0));
    }

    #[test]
    fn deep_chain_is_iterative_and_windowed() {
        let parents: Vec<_> = (0usize..10_000).map(|index| index.checked_sub(1)).collect();
        let layout = ForestLayout::build(&parents).unwrap();
        assert_eq!(layout.size(), (10_000, 1));
        assert_eq!(
            layout.visible(9997..10002, 0..3).collect::<Vec<_>>(),
            [9997, 9998, 9999]
        );
    }
}
