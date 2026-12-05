use super::super::database::Aggregate;
use super::{Kind, Row, GAUGES};
use std::collections::HashMap;

const GAUGE_ONLY_INTERVAL: i64 = 300;

#[derive(Default)]
pub struct Tracker {
    entities: HashMap<(Kind, String), Entity>,
}

struct Entity {
    last: Row,
    written_at: i64,
    held: Option<(i64, Row)>,
    pending: [Option<Aggregate>; GAUGES.len()],
}

impl Tracker {
    pub fn admit(&mut self, at: i64, rows: Vec<Row>) -> Vec<(i64, Row)> {
        let mut admitted = Vec::new();
        let mut seen = std::collections::HashSet::with_capacity(rows.len());
        for row in rows {
            let key = (row.kind, row.id.clone());
            match self.entities.get_mut(&key) {
                Some(entity)
                    if entity.last.traffic_equals(&row)
                        && (entity.last == row || at - entity.written_at < GAUGE_ONLY_INTERVAL) =>
                {
                    row.fold_into(&mut entity.pending);
                    entity.held = Some((at, row));
                }
                Some(entity) => {
                    let mut prior = std::mem::take(&mut entity.pending);
                    if !entity.last.traffic_equals(&row) {
                        if let Some((held_at, mut held)) = entity.held.take() {
                            held.aggregates = std::mem::take(&mut prior);
                            admitted.push((held_at, held));
                        }
                    }
                    entity.held = None;
                    entity.last = row.clone();
                    entity.written_at = at;
                    let mut row = row;
                    row.fold_into(&mut prior);
                    row.aggregates = prior;
                    admitted.push((at, row));
                }
                None => {
                    self.entities.insert(
                        key.clone(),
                        Entity {
                            last: row.clone(),
                            written_at: at,
                            held: None,
                            pending: [None; GAUGES.len()],
                        },
                    );
                    let mut row = row;
                    let mut own = [None; GAUGES.len()];
                    row.fold_into(&mut own);
                    row.aggregates = own;
                    admitted.push((at, row));
                }
            }
            seen.insert(key);
        }
        self.entities.retain(|key, _| seen.contains(key));
        admitted
    }
}
