use std::{collections::BTreeMap, sync::atomic::AtomicBool};

use oracledb::Connection;

use crate::oracle::{Cell, Column, Grid, Result, check_cancel};

pub(super) type Sample = BTreeMap<String, i128>;

#[derive(Default)]
pub(super) struct Statistics {
    overhead: Option<Sample>,
}

impl Statistics {
    pub(super) fn begin(&mut self, connection: &Connection, cancel: &AtomicBool) -> Result<Sample> {
        if self.overhead.is_some() {
            return sample(connection, cancel);
        }
        let first = sample(connection, cancel)?;
        let before = sample(connection, cancel)?;
        self.overhead = Some(differences(&first, &before));
        Ok(before)
    }

    pub(super) fn finish(
        &self,
        connection: &Connection,
        cancel: &AtomicBool,
        before: &Sample,
    ) -> Result<Grid> {
        let after = sample(connection, cancel)?;
        Ok(measurement_grid(self.overhead.as_ref(), before, after))
    }
}

fn sample(connection: &Connection, cancel: &AtomicBool) -> Result<Sample> {
    check_cancel(cancel)?;
    let rows = connection.statement(
        "SELECT n.name, m.value FROM SYS.V_$MYSTAT m JOIN SYS.V_$STATNAME n ON n.statistic# = m.statistic#",
    )?.fetch_array_size(300).prefetch_rows(300).build()?.query(&[])?;
    rows.map(|row| {
        check_cancel(cancel)?;
        let row = row?;
        Ok((row.get(0)?, row.get(1)?))
    })
    .collect()
}

fn differences(before: &Sample, after: &Sample) -> Sample {
    after
        .iter()
        .filter_map(|(name, end)| {
            let change = end.checked_sub(*before.get(name)?)?;
            Some((name.clone(), change))
        })
        .collect()
}

fn measurement_grid(overhead: Option<&Sample>, before: &Sample, after: Sample) -> Grid {
    let rows = after
        .into_iter()
        .map(|(name, total)| {
            let change = before
                .get(&name)
                .and_then(|value| total.checked_sub(*value))
                .zip(overhead.and_then(|sample| sample.get(&name)))
                .and_then(|(change, probe)| change.checked_sub(*probe));
            vec![
                Cell::Text(name),
                change.map_or(Cell::Null, |change| Cell::Number(change.to_string())),
                Cell::Number(total.to_string()),
            ]
        })
        .collect();
    Grid {
        title: "Statistics".into(),
        columns: ["Statistic", "Change", "Total"]
            .into_iter()
            .map(|name| Column {
                name: name.into(),
                data_type: if name == "Statistic" {
                    "VARCHAR2"
                } else {
                    "NUMBER"
                }
                .into(),
            })
            .collect(),
        rows,
        more: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_totals_zero_and_negative_changes_after_calibration() {
        let counters = |names: &[(&str, i128)]| {
            names
                .iter()
                .map(|(name, value)| ((*name).into(), *value))
                .collect()
        };
        let overhead = differences(
            &counters(&[("memory", 28), ("roundtrips", 6)]),
            &counters(&[("memory", 30), ("roundtrips", 7)]),
        );
        let before = counters(&[("memory", 30), ("roundtrips", 7)]);
        let after = counters(&[("extra", 19), ("memory", 27), ("roundtrips", 8)]);
        let grid = measurement_grid(Some(&overhead), &before, after);
        assert_eq!(
            grid.columns
                .iter()
                .map(|column| column.name.as_str())
                .collect::<Vec<_>>(),
            ["Statistic", "Change", "Total"]
        );
        assert!(
            grid.rows[0]
                == [
                    Cell::Text("extra".into()),
                    Cell::Null,
                    Cell::Number("19".into())
                ]
        );
        assert!(
            grid.rows[1]
                == [
                    Cell::Text("memory".into()),
                    Cell::Number("-5".into()),
                    Cell::Number("27".into())
                ]
        );
        assert!(
            grid.rows[2]
                == [
                    Cell::Text("roundtrips".into()),
                    Cell::Number("0".into()),
                    Cell::Number("8".into())
                ]
        );
    }
}
