//! The engine's lookup tables, readied before a player plays (see
//! `crate::lookup_tables`). A player whose engine runs in its AudioWorklet
//! computes the tables' parts on an engine of its own on the page, a few
//! between other work (`tablePart`), puts them together end to end and
//! hands them to the worklet's engine (`provideTables`) before the piece
//! plays: no module the worklet builds then builds a table between two
//! renders.

use wasm_bindgen::prelude::*;

use super::WasmFugueEngine;
use crate::lookup_tables;

#[wasm_bindgen(js_class = FugueEngine)]
impl WasmFugueEngine {
    #[wasm_bindgen(js_name = tablePartCount)]
    /// How many parts the lookup tables' values are computed in.
    pub fn table_part_count() -> usize {
        lookup_tables::part_count()
    }

    #[wasm_bindgen(js_name = tablePart)]
    /// Part `index` of the lookup tables' values, computed afresh: no table
    /// in this instance is built by it. Each is a small piece of work
    /// (under a millisecond, mostly), so a page can compute them in idle
    /// time.
    pub fn table_part(index: usize) -> Result<Vec<f32>, JsValue> {
        lookup_tables::part(index).ok_or_else(|| {
            JsValue::from_str(&format!(
                "no table part {index}: there are {}",
                lookup_tables::part_count()
            ))
        })
    }

    #[wasm_bindgen(js_name = provideTables)]
    /// Gives this instance's lookup tables the values `tablePart` computed
    /// on another instance of this same engine build: every part's, in
    /// order, end to end. A table already built keeps what it holds, which
    /// is the same. Throws, leaving every table as it was, when the values
    /// are not as many as the tables take. The values are copied into this
    /// instance's memory once, and the largest table keeps that copy.
    pub fn provide_tables(values: Vec<f32>) -> Result<(), JsValue> {
        lookup_tables::provide(values).map_err(|err| JsValue::from_str(&err.to_string()))
    }

    #[wasm_bindgen(js_name = readyTables)]
    /// Builds every lookup table in this instance now, as the first module
    /// that reads each would.
    pub fn ready_tables() {
        lookup_tables::ready();
    }
}
