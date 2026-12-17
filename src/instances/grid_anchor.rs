//! 二维有理数网格锚点实例：不可变原始邻域、逐格容差与有证据的整格平移。

use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};

use crate::{
    generic::{
        anchor::{self, Description, Error as AnchorError, Interpreter},
        intervention,
    },
    pin_binding::Evidence,
    temporal::coord::Coord,
};

/// 二维有理数网格，按行保存。
pub type Grid = Vec<Vec<Coord>>;

/// 网格坐标（行、列）。
pub type Cell = (u64, u64);

/// 以左上角及尺寸描述的闭开矩形。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub row: u64,
    pub col: u64,
    pub height: u64,
    pub width: u64,
}

impl Rect {
    /// 以本实例声明的方式扩张上下文邻域；越界时不裁剪，直接拒绝捕获。
    pub fn expand(&self, radius: u64) -> Option<Rect> {
        if radius <= self.row && radius <= self.col {
            Some(Rect {
                row: self.row - radius,
                col: self.col - radius,
                height: self.height.checked_add(radius.checked_mul(2)?)?,
                width: self.width.checked_add(radius.checked_mul(2)?)?,
            })
        } else {
            None
        }
    }

    /// 平移左上角；尺寸保持不变。
    pub fn shift(&self, alignment: &Alignment) -> Option<Rect> {
        Some(Rect {
            row: shift_nat(self.row, &alignment.row_shift)?,
            col: shift_nat(self.col, &alignment.col_shift)?,
            height: self.height,
            width: self.width,
        })
    }
}

/// 整数格平移证据；只有宿主显式给出的候选才会进入判定。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Alignment {
    pub row_shift: BigInt,
    pub col_shift: BigInt,
}

/// `value + delta`，结果落在自然数范围内才返回。
pub fn shift_nat(value: u64, delta: &BigInt) -> Option<u64> {
    let shifted = BigInt::from(value) + delta;
    if shifted < BigInt::zero() {
        None
    } else {
        shifted.to_u64()
    }
}

/// 从网格中切出子块；尺寸不完整（越界/短行）返回 `None`，不补零。
pub fn slice_rows(grid: &Grid, rect: &Rect) -> Option<Grid> {
    let row = usize::try_from(rect.row).ok()?;
    let col = usize::try_from(rect.col).ok()?;
    let height = usize::try_from(rect.height).ok()?;
    let width = usize::try_from(rect.width).ok()?;
    let rows: Grid = grid
        .iter()
        .skip(row)
        .take(height)
        .map(|row| row.iter().skip(col).take(width).cloned().collect())
        .collect();
    if rows.len() == height && rows.iter().all(|row| row.len() == width) {
        Some(rows)
    } else {
        None
    }
}

/// 逐格绝对差不超过非负容差。
pub fn close_enough(tolerance: &Coord, left: &Coord, right: &Coord) -> bool {
    let left_minus_right = left.clone() - right.clone();
    let right_minus_left = right.clone() - left.clone();
    left_minus_right.le(tolerance) && right_minus_left.le(tolerance)
}

/// 形状必须一致，且每个格子的绝对差不超过容差。
pub fn accepts_grid(tolerance: &Coord, expected: &Grid, observed: &Grid) -> bool {
    if expected.len() != observed.len() {
        return false;
    }
    for (expected_row, observed_row) in expected.iter().zip(observed) {
        if expected_row.len() != observed_row.len() {
            return false;
        }
        for (left, right) in expected_row.iter().zip(observed_row) {
            if !close_enough(tolerance, left, right) {
                return false;
            }
        }
    }
    true
}

/// 持久化的不可变捕获：原始生成邻域、选区及策略参数，不含函数或会话。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GridCapture {
    pub selection: Rect,
    pub support: Rect,
    pub reference: Grid,
    pub tolerance: Coord,
    pub radius: u64,
}

impl GridCapture {
    /// 捕获校验：非负容差、非空选区、support 恰为 selection 扩张 radius，且参考形状正确。
    pub fn well_formed(&self) -> Result<(), String> {
        if self.tolerance < Coord::zero() {
            return Err("negative tolerance".to_owned());
        }
        if self.selection.height == 0 || self.selection.width == 0 {
            return Err("empty selection".to_owned());
        }
        if self.support.row as u128 + self.radius as u128 != self.selection.row as u128 {
            return Err("support is not expanded around selection (row)".to_owned());
        }
        if self.support.col as u128 + self.radius as u128 != self.selection.col as u128 {
            return Err("support is not expanded around selection (col)".to_owned());
        }
        if self.support.height as u128 != self.selection.height as u128 + 2 * self.radius as u128 {
            return Err("support is not expanded around selection (height)".to_owned());
        }
        if self.support.width as u128 != self.selection.width as u128 + 2 * self.radius as u128 {
            return Err("support is not expanded around selection (width)".to_owned());
        }
        if self.reference.len() as u64 != self.support.height {
            return Err("reference height mismatch".to_owned());
        }
        if !self
            .reference
            .iter()
            .all(|row| row.len() as u64 == self.support.width)
        {
            return Err("reference width mismatch".to_owned());
        }
        Ok(())
    }

    /// 在给定网格上捕获一个选区的原始邻域；不在捕获时修改网格。
    pub fn capture(
        grid: &Grid,
        selection: Rect,
        radius: u64,
        tolerance: Coord,
    ) -> Option<GridCapture> {
        self::capture(grid, selection, radius, tolerance)
    }

    /// 保存的选区在原始捕获邻域中的对应块（邻域在四周各多 radius 行/列）。
    pub fn selection_reference(&self) -> Grid {
        let radius = self.radius as usize;
        let height = self.selection.height as usize;
        let width = self.selection.width as usize;
        self.reference
            .iter()
            .skip(radius)
            .take(height)
            .map(|row| row.iter().skip(radius).take(width).cloned().collect())
            .collect()
    }
}

/// 在给定网格上捕获一个选区的原始邻域；不在捕获时修改网格。
pub fn capture(grid: &Grid, selection: Rect, radius: u64, tolerance: Coord) -> Option<GridCapture> {
    if tolerance < Coord::zero() {
        return None;
    }
    if selection.height == 0 || selection.width == 0 {
        return None;
    }
    let support = selection.expand(radius)?;
    let reference = slice_rows(grid, &support)?;
    Some(GridCapture {
        selection,
        support,
        reference,
        tolerance,
        radius,
    })
}

/// 求值上下文只提供本次可见的生成结果与本次对齐候选；没有进程全局状态。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GridContext {
    pub grid: Grid,
    pub alignments: Option<Vec<Alignment>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GridError {
    Resolution(AnchorError),
    AlignmentUnavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GridRejection {
    ShapeMismatch {
        expected_height: u64,
        expected_width: u64,
        actual_height: u64,
        actual_width: u64,
    },
}

pub type GridEvidence = Evidence<Cell, Grid, GridRejection>;

pub type GridOutcome = Result<GridEvidence, GridError>;

#[derive(Clone)]
struct Candidate {
    position: Cell,
    support_values: Grid,
    selection_matches: bool,
    support_matches: bool,
}

fn candidates(
    capture: &GridCapture,
    context: &GridContext,
    alignments: &[Alignment],
) -> Vec<Candidate> {
    alignments
        .iter()
        .filter_map(|alignment| {
            let support = capture.support.shift(alignment)?;
            let selection = capture.selection.shift(alignment)?;
            let observed_support = slice_rows(&context.grid, &support)?;
            let observed_selection = slice_rows(&context.grid, &selection)?;
            let selection_matches = accepts_grid(
                &capture.tolerance,
                &capture.selection_reference(),
                &observed_selection,
            );
            let support_matches =
                accepts_grid(&capture.tolerance, &capture.reference, &observed_support);
            Some(Candidate {
                position: (selection.row, selection.col),
                support_values: observed_support,
                selection_matches,
                support_matches,
            })
        })
        .collect()
}

fn dedup_positions(items: Vec<Candidate>) -> Vec<Candidate> {
    let mut kept: Vec<Candidate> = Vec::new();
    for item in items {
        if kept
            .iter()
            .any(|existing| existing.position == item.position)
        {
            continue;
        }
        kept.push(item);
    }
    kept
}

/// 实例判定：先按宿主给出的对齐候选求各项位置，再比较捕获时参考。
pub fn judge(capture: &GridCapture, context: &GridContext) -> GridOutcome {
    let original: Cell = (capture.selection.row, capture.selection.col);
    let alignments = match &context.alignments {
        None => return Err(GridError::AlignmentUnavailable),
        Some(alignments) if alignments.is_empty() => return Err(GridError::AlignmentUnavailable),
        Some(alignments) => alignments,
    };
    let evaluated = candidates(capture, context, alignments);
    if evaluated.is_empty() {
        return Ok(Evidence::Missing { original });
    }
    let matched = dedup_positions(
        evaluated
            .iter()
            .filter(|item| item.selection_matches && item.support_matches)
            .cloned()
            .collect(),
    );
    match matched.as_slice() {
        [one] => Ok(Evidence::Matched {
            original,
            position: one.position,
            expected: capture.reference.clone(),
            observed: one.support_values.clone(),
        }),
        [first, second, rest @ ..] => Ok(Evidence::Ambiguous {
            first: first.position,
            second: second.position,
            rest: rest.iter().map(|item| item.position).collect(),
        }),
        [] => {
            let selected = evaluated
                .iter()
                .find(|item| item.selection_matches)
                .or_else(|| evaluated.first());
            match selected {
                Some(item) => Ok(Evidence::Changed {
                    position: item.position,
                    expected: capture.reference.clone(),
                    observed: item.support_values.clone(),
                }),
                None => Ok(Evidence::Missing { original }),
            }
        }
    }
}

pub const INTERPRETER_KEY: &str = "example.grid2d.absoluteMaxV1";
pub const INTERPRETER_VERSION: u64 = 1;

/// 二维通道的解释器：按版本和捕获类型注册，不接收通道名或模型类型特判。
pub fn interpreter() -> Interpreter<GridCapture, GridContext, GridOutcome> {
    Interpreter {
        key: INTERPRETER_KEY.to_owned(),
        version: INTERPRETER_VERSION,
        validate: Box::new(|capture| capture.well_formed()),
        evaluate: Box::new(judge),
    }
}

pub fn registry() -> Vec<Interpreter<GridCapture, GridContext, GridOutcome>> {
    vec![interpreter()]
}

pub fn saved(capture: &GridCapture) -> Description<GridCapture> {
    Description {
        interpreter: INTERPRETER_KEY.to_owned(),
        version: INTERPRETER_VERSION,
        capture: capture.clone(),
    }
}

/// 通过指定解释器表求值；空表用于故意移除解释器的恢复场景。
pub fn evaluate_with(
    registry: &[Interpreter<GridCapture, GridContext, GridOutcome>],
    description: &Description<GridCapture>,
    context: &GridContext,
) -> GridOutcome {
    match anchor::bind(registry, description) {
        Err(reason) => Err(GridError::Resolution(reason)),
        Ok(closure) => closure.run(context),
    }
}

pub fn evaluate(description: &Description<GridCapture>, context: &GridContext) -> GridOutcome {
    evaluate_with(&registry(), description, context)
}

/// 本实例声明的计算读取集合：原始生成网格和本次对齐证据；创作引用不是输入。
pub fn read_dependencies(description: &Description<GridCapture>) -> Vec<String> {
    vec![
        description.interpreter.clone(),
        format!("version:{}", description.version),
        "generated-grid".to_owned(),
        "alignment-evidence".to_owned(),
    ]
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GridIntent {
    pub height: u64,
    pub width: u64,
    pub delta: Coord,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InterventionError {
    Anchor(GridError),
    Blocked(GridEvidence),
}

pub fn render_delta(
    description: &Description<GridCapture>,
    intent: &GridIntent,
    context: &GridContext,
) -> Result<Grid, InterventionError> {
    let evidence = evaluate(description, context).map_err(InterventionError::Anchor)?;
    let selection = description.capture.selection;
    let interpret = |_original: Cell,
                     current: Cell,
                     edit: GridIntent|
     -> Result<Grid, GridRejection> {
        if edit.height != selection.height || edit.width != selection.width {
            return Err(GridRejection::ShapeMismatch {
                expected_height: selection.height,
                expected_width: selection.width,
                actual_height: edit.height,
                actual_width: edit.width,
            });
        }
        Ok(context
            .grid
            .iter()
            .enumerate()
            .map(|(row_index, row)| {
                let row_index = row_index as u64;
                if row_index < current.0 || row_index >= current.0 + edit.height {
                    row.clone()
                } else {
                    row.iter()
                        .enumerate()
                        .map(|(column_index, value)| {
                            let column_index = column_index as u64;
                            if current.1 <= column_index && column_index < current.1 + edit.width {
                                value.clone() + edit.delta.clone()
                            } else {
                                value.clone()
                            }
                        })
                        .collect()
                }
            })
            .collect())
    };
    intervention::realize(evidence, intent.clone(), interpret).map_err(InterventionError::Blocked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generic::anchor::Error as AnchorError;

    fn c(value: i64) -> Coord {
        Coord::from_integer(BigInt::from(value))
    }

    fn grid_of(rows: &[&[i64]]) -> Grid {
        rows.iter()
            .map(|row| row.iter().map(|value| c(*value)).collect())
            .collect()
    }

    fn small_grid() -> Grid {
        grid_of(&[
            &[10, 11, 12, 13],
            &[14, 20, 21, 15],
            &[16, 22, 23, 17],
            &[18, 19, 24, 25],
        ])
    }

    fn alignment(row_shift: i64, col_shift: i64) -> Alignment {
        Alignment {
            row_shift: BigInt::from(row_shift),
            col_shift: BigInt::from(col_shift),
        }
    }

    fn identity(grid: Grid) -> GridContext {
        GridContext {
            grid,
            alignments: Some(vec![alignment(0, 0)]),
        }
    }

    #[test]
    fn rect_expand_shift_and_integer_shifts_are_checked() {
        let rect = Rect {
            row: 1,
            col: 2,
            height: 2,
            width: 3,
        };
        assert_eq!(
            rect.expand(1),
            Some(Rect {
                row: 0,
                col: 1,
                height: 4,
                width: 5
            })
        );
        assert_eq!(rect.expand(2), None);
        assert_eq!(
            rect.shift(&alignment(1, -2)),
            Some(Rect {
                row: 2,
                col: 0,
                height: 2,
                width: 3
            })
        );
        assert_eq!(rect.shift(&alignment(-2, 0)), None);
        assert_eq!(shift_nat(0, &BigInt::from(-1)), None);
        assert_eq!(shift_nat(5, &BigInt::from(2)), Some(7));
        assert_eq!(shift_nat(5, &BigInt::from(-5)), Some(0));
    }

    #[test]
    fn slicing_rejects_short_rows_and_never_pads() {
        let grid = small_grid();
        let rect = Rect {
            row: 1,
            col: 1,
            height: 2,
            width: 2,
        };
        assert_eq!(
            slice_rows(&grid, &rect),
            Some(grid_of(&[&[20, 21], &[22, 23]]))
        );
        assert_eq!(
            slice_rows(
                &grid,
                &Rect {
                    row: 3,
                    col: 0,
                    height: 2,
                    width: 2
                }
            ),
            None
        );
        let ragged = grid_of(&[&[1, 2, 3], &[4]]);
        assert_eq!(
            slice_rows(
                &ragged,
                &Rect {
                    row: 0,
                    col: 0,
                    height: 2,
                    width: 2
                }
            ),
            None
        );
    }

    #[test]
    fn tolerance_is_absolute_per_cell_and_shape_sensitive() {
        assert!(close_enough(&c(1), &c(10), &c(11)));
        assert!(!close_enough(&c(1), &c(10), &c(12)));
        assert!(!close_enough(&c(-1), &c(10), &c(10)));
        assert!(accepts_grid(
            &c(1),
            &grid_of(&[&[10, 20]]),
            &grid_of(&[&[11, 19]])
        ));
        assert!(!accepts_grid(
            &c(1),
            &grid_of(&[&[10, 20]]),
            &grid_of(&[&[11, 22]])
        ));
        assert!(!accepts_grid(
            &c(100),
            &grid_of(&[&[10, 20]]),
            &grid_of(&[&[10]])
        ));
        assert!(!accepts_grid(
            &c(100),
            &grid_of(&[&[10]]),
            &grid_of(&[&[10], &[10]])
        ));
    }

    #[test]
    fn capture_remembers_the_original_neighborhood_and_validates_shape() {
        let grid = small_grid();
        let selection = Rect {
            row: 1,
            col: 1,
            height: 2,
            width: 2,
        };
        let capture = super::capture(&grid, selection, 1, c(0)).expect("capturable");
        assert_eq!(capture.reference, grid);
        assert_eq!(
            capture.support,
            Rect {
                row: 0,
                col: 0,
                height: 4,
                width: 4
            }
        );
        assert_eq!(
            capture.selection_reference(),
            grid_of(&[&[20, 21], &[22, 23]])
        );
        assert_eq!(capture.well_formed(), Ok(()));

        let negative = GridCapture {
            tolerance: c(-1),
            ..capture.clone()
        };
        assert_eq!(negative.well_formed(), Err("negative tolerance".to_owned()));

        let mut bad = capture.clone();
        bad.support.row = 1;
        assert_eq!(
            bad.well_formed(),
            Err("support is not expanded around selection (row)".to_owned())
        );
        let mut bad = capture.clone();
        bad.reference.pop();
        assert_eq!(
            bad.well_formed(),
            Err("reference height mismatch".to_owned())
        );
        let mut bad = capture.clone();
        bad.reference[0].pop();
        assert_eq!(
            bad.well_formed(),
            Err("reference width mismatch".to_owned())
        );
        let mut bad = capture;
        bad.selection.width = 0;
        assert_eq!(bad.well_formed(), Err("empty selection".to_owned()));

        assert_eq!(
            super::capture(&grid, selection, 2, c(0)),
            None,
            "expand must not clip at the edge"
        );
    }

    #[test]
    fn judge_distinguishes_alignment_transport_ambiguity_and_change() {
        let grid = small_grid();
        let selection = Rect {
            row: 1,
            col: 1,
            height: 2,
            width: 2,
        };
        let capture = super::capture(&grid, selection, 1, c(0)).unwrap();
        assert_eq!(
            judge(&capture, &identity(grid.clone())),
            Ok(Evidence::Matched {
                original: (1, 1),
                position: (1, 1),
                expected: grid.clone(),
                observed: grid.clone(),
            })
        );

        let mut changed = grid.clone();
        changed[0][0] = c(999);
        assert_eq!(
            judge(&capture, &identity(changed.clone())),
            Ok(Evidence::Changed {
                position: (1, 1),
                expected: grid.clone(),
                observed: changed,
            })
        );

        assert_eq!(
            judge(
                &capture,
                &GridContext {
                    grid: grid.clone(),
                    alignments: None
                }
            ),
            Err(GridError::AlignmentUnavailable)
        );
        assert_eq!(
            judge(
                &capture,
                &GridContext {
                    grid: grid.clone(),
                    alignments: Some(Vec::new())
                }
            ),
            Err(GridError::AlignmentUnavailable)
        );
        assert_eq!(
            judge(
                &capture,
                &GridContext {
                    grid: grid.clone(),
                    alignments: Some(vec![alignment(10, 0)])
                }
            ),
            Ok(Evidence::Missing { original: (1, 1) })
        );

        let uniform = grid_of(&[
            &[10, 10, 10, 10, 10, 10],
            &[10, 10, 10, 10, 10, 10],
            &[10, 10, 10, 10, 10, 10],
            &[10, 10, 10, 10, 10, 10],
            &[10, 10, 10, 10, 10, 10],
            &[10, 10, 10, 10, 10, 10],
        ]);
        let selection = Rect {
            row: 2,
            col: 2,
            height: 2,
            width: 2,
        };
        let uniform_capture = super::capture(&uniform, selection, 1, c(0)).unwrap();
        assert_eq!(
            judge(
                &uniform_capture,
                &GridContext {
                    grid: uniform.clone(),
                    alignments: Some(vec![alignment(0, 1)])
                }
            ),
            Ok(Evidence::Matched {
                original: (2, 2),
                position: (2, 3),
                expected: uniform_capture.reference.clone(),
                observed: uniform_capture.reference.clone(),
            })
        );
        assert_eq!(
            judge(
                &uniform_capture,
                &GridContext {
                    grid: uniform,
                    alignments: Some(vec![alignment(0, 1), alignment(1, 0)])
                }
            ),
            Ok(Evidence::Ambiguous {
                first: (2, 3),
                second: (3, 2),
                rest: Vec::new(),
            })
        );
    }

    #[test]
    fn render_delta_uses_regenerated_values_and_respects_evidence_and_shape() {
        let capture = super::capture(
            &grid_of(&[&[10]]),
            Rect {
                row: 0,
                col: 0,
                height: 1,
                width: 1,
            },
            0,
            c(1),
        )
        .unwrap();
        let description = saved(&capture);
        let intent = GridIntent {
            height: 1,
            width: 1,
            delta: c(3),
        };
        assert_eq!(
            render_delta(&description, &intent, &identity(grid_of(&[&[11]]))),
            Ok(grid_of(&[&[14]]))
        );
        assert_eq!(
            render_delta(&description, &intent, &identity(grid_of(&[&[10]]))),
            Ok(grid_of(&[&[13]]))
        );
        assert_eq!(
            render_delta(&description, &intent, &identity(grid_of(&[&[12]]))),
            Err(InterventionError::Blocked(Evidence::Changed {
                position: (0, 0),
                expected: grid_of(&[&[10]]),
                observed: grid_of(&[&[12]]),
            }))
        );
        assert_eq!(
            read_dependencies(&description),
            vec![
                "example.grid2d.absoluteMaxV1",
                "version:1",
                "generated-grid",
                "alignment-evidence"
            ]
        );

        let zeros = grid_of(&[
            &[0, 0, 0, 0, 0],
            &[0, 0, 0, 0, 0],
            &[0, 0, 0, 0, 0],
            &[0, 0, 0, 0, 0],
        ]);
        let square = super::capture(
            &zeros,
            Rect {
                row: 1,
                col: 1,
                height: 2,
                width: 2,
            },
            0,
            c(0),
        )
        .unwrap();
        let description = saved(&square);
        let shifted = GridContext {
            grid: zeros.clone(),
            alignments: Some(vec![alignment(0, 1)]),
        };
        assert_eq!(
            render_delta(
                &description,
                &GridIntent {
                    height: 2,
                    width: 2,
                    delta: c(4)
                },
                &shifted
            ),
            Ok(grid_of(&[
                &[0, 0, 0, 0, 0],
                &[0, 0, 4, 4, 0],
                &[0, 0, 4, 4, 0],
                &[0, 0, 0, 0, 0],
            ]))
        );
        assert_eq!(
            render_delta(
                &description,
                &GridIntent {
                    height: 1,
                    width: 3,
                    delta: c(3)
                },
                &shifted
            ),
            Err(InterventionError::Blocked(Evidence::Rejected {
                position: (1, 2),
                reason: GridRejection::ShapeMismatch {
                    expected_height: 2,
                    expected_width: 2,
                    actual_height: 1,
                    actual_width: 3,
                },
            }))
        );
        let ambiguous = GridContext {
            grid: zeros,
            alignments: Some(vec![alignment(0, 1), alignment(1, 0)]),
        };
        assert_eq!(
            render_delta(
                &description,
                &GridIntent {
                    height: 1,
                    width: 1,
                    delta: c(3)
                },
                &ambiguous
            ),
            Err(InterventionError::Blocked(Evidence::Ambiguous {
                first: (1, 2),
                second: (2, 1),
                rest: Vec::new(),
            }))
        );
    }

    #[test]
    fn resolution_errors_are_separate_from_grid_evidence() {
        let capture = super::capture(
            &grid_of(&[&[10]]),
            Rect {
                row: 0,
                col: 0,
                height: 1,
                width: 1,
            },
            0,
            c(0),
        )
        .unwrap();
        let description = saved(&capture);
        let context = identity(grid_of(&[&[10]]));
        assert_eq!(
            evaluate_with(&[], &description, &context),
            Err(GridError::Resolution(AnchorError::MissingInterpreter(
                INTERPRETER_KEY.to_owned()
            )))
        );
        let mut newer = description.clone();
        newer.version = 2;
        assert_eq!(
            evaluate(&newer, &context),
            Err(GridError::Resolution(AnchorError::UnsupportedVersion(
                INTERPRETER_KEY.to_owned(),
                2
            )))
        );
        let mut invalid = description;
        invalid.capture.tolerance = c(-1);
        assert_eq!(
            evaluate(&invalid, &context),
            Err(GridError::Resolution(AnchorError::InvalidCapture(
                INTERPRETER_KEY.to_owned(),
                1,
                "negative tolerance".to_owned()
            )))
        );
    }
}
