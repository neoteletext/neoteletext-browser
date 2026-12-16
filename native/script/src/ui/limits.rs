//! The bounds of the component vocabulary `nt.ui` (script-api.md sections
//! 8 and 10.6), each defined once. They are the vocabulary's own, the
//! same on every renderer but the grid, which is each renderer's own text
//! grid; what a renderer's drawing of a component costs is that
//! renderer's bound, refused by that renderer's name.

use neoteletext_core::consts::COLUMNS;
use protocol::script::batch::{FIRST_SCRIPT_ROW, LAST_SCRIPT_ROW};

use crate::limits::{MAX_HOST_BYTES, MAX_RESULT_BYTES};

/// The most components a container's host holds (section 10.6).
pub const MAX_COMPONENTS: usize = 64;
/// The most items of one component: a menu's items, a table's rows, a
/// paragraph's lines.
pub const MAX_UI_ITEMS: usize = 256;
/// The most bytes of the options one call gives, as JSON text.
pub const MAX_UI_OPTION_BYTES: usize = 16_384;
/// The most bytes of a component's `id`, and of an id a NAPLPS script
/// gives a thing (script-api.md section 3.9, `NtId`): the longest label,
/// `MAX_LABEL_BYTES` (255), by name, as every renderer's id (limits audit
/// R-10, DEC-8338; it was 64, a starting value). The full ReGIS page
/// with ids this long was measured within `MAX_HOST_STATE_BYTES`
/// (`MEASURED_FULL_REGIS_PAGE_BYTES`, `crate::limits`).
pub const MAX_UI_ID_BYTES: usize = crate::limits::MAX_LABEL_BYTES;
/// The most bytes the host holds for every component's options together
/// (section 10.6's `MAX_UI_STATE_BYTES`).
pub const MAX_UI_STATE_BYTES: usize = 262_144;
/// The most items of every component together: what the budget report
/// gives as `uiNodes`.
pub const MAX_UI_NODES: usize = MAX_COMPONENTS * MAX_UI_ITEMS;
/// The most JSON values one call's options hold: every item with its
/// members, with room for the options about them.
pub const MAX_UI_OPTION_VALUES: usize = MAX_UI_ITEMS * 8;
/// The most columns of a table.
pub const MAX_TABLE_COLUMNS: usize = 8;
/// The most prompts of a frame: the four coloured keys.
pub const MAX_PROMPTS: usize = 4;
/// The longest a field's value may be asked to be, in characters.
pub const MAX_FIELD_CHARS: usize = 256;
/// The greatest magnitude of a slider's or a progress bar's numbers.
pub const MAX_UI_NUMBER: i64 = 1_000_000;

/// The first handle of a component: above every teletext control's, which
/// are above every sprite's and every ReGIS drawing's number.
pub const COMPONENT_HANDLE_BASE: i32 = 0x0002_0000;

/// The grid components are placed on: a renderer's own text grid, in
/// whole cells (section 8, "Placement"; `nt.ui.grid`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Grid {
    /// Its columns, numbered from 0.
    pub columns: i32,
    /// The first row a component lies on.
    pub first_row: i32,
    /// The last row a component lies on.
    pub last_row: i32,
}

impl Grid {
    /// Its rows.
    #[must_use]
    pub const fn rows(self) -> i32 {
        self.last_row.saturating_sub(self.first_row).saturating_add(1)
    }
}

/// A count of the renderers' constants as a grid's number: each is held
/// to 7 bits, so that a column, a row and a width fit the byte an area
/// keeps.
const fn small(count: u32) -> i32 {
    assert!(count <= i8::MAX as u32);
    #[expect(clippy::cast_possible_wrap, reason = "the assertion above holds it to 7 bits")]
    let count = count as i32;
    count
}

/// Teletext's: 40 columns by the 23 rows a script draws on, rows 1 to 23
/// (section 8, "Placement"; EN 300 706 clause 12.2).
pub const TELETEXT_GRID: Grid = {
    assert!(COLUMNS <= i8::MAX as usize);
    #[expect(clippy::cast_possible_truncation, reason = "the assertion above holds it to 7 bits")]
    let columns = COLUMNS as u32;
    Grid { columns: small(columns), first_row: FIRST_SCRIPT_ROW as i32, last_row: LAST_SCRIPT_ROW as i32 }
};
/// NAPLPS's: the renderer's text grid of 80 columns by 27 rows of 12 by
/// 20 dots, rows 0 to 26 (DEC-7716 items 4 and 13).
pub const NAPLPS_GRID: Grid = Grid { columns: small(naplps::limits::TEXT_COLUMNS), first_row: 0, last_row: small(naplps::limits::TEXT_ROWS) - 1 };
/// ReGIS's: the renderer's text grid of 60 columns by 27 rows of 16 by 20
/// pixels, rows 0 to 26 (DEC-7792 item 9).
pub const REGIS_GRID: Grid = Grid { columns: small(regis::TEXT_COLUMNS), first_row: 0, last_row: small(regis::TEXT_ROWS) - 1 };
/// The most columns of any renderer's grid: the bound of a table column's
/// width before the renderer's own grid is known.
pub const MAX_GRID_COLUMNS: i32 = {
    let most = if NAPLPS_GRID.columns > REGIS_GRID.columns { NAPLPS_GRID.columns } else { REGIS_GRID.columns };
    if most > TELETEXT_GRID.columns { most } else { TELETEXT_GRID.columns }
};

// A call's options fit a host call, and a component's value its result;
// a component's handle is no control's (the last control's is its base
// and at most 24 rows of 40 cells on).
const _: () = assert!(MAX_UI_OPTION_BYTES <= MAX_HOST_BYTES && MAX_UI_OPTION_BYTES <= MAX_RESULT_BYTES);
const _: () = assert!(COMPONENT_HANDLE_BASE > protocol::script::teletext::CONTROL_HANDLE_BASE + (TELETEXT_GRID.last_row + 1) * TELETEXT_GRID.columns);
const _: () = assert!(MAX_UI_STATE_BYTES >= MAX_UI_OPTION_BYTES * 2);
