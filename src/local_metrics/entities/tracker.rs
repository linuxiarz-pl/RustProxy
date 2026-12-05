use super::{Kind, Row};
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
                    entity.held = Some((at, row));
                }
                Some(entity) => {
                    if !entity.last.traffic_equals(&row) {
                        if let Some(held) = entity.held.take() {
                            admitted.push(held);
                        }
                    }
                    entity.held = None;
                    entity.last = row.clone();
                    entity.written_at = at;
                    admitted.push((at, row));
                }
                None => {
                    self.entities.insert(
                        key.clone(),
                        Entity {
                            last: row.clone(),
                            written_at: at,
                            held: None,
                        },
                    );
                    admitted.push((at, row));
                }
            }
            seen.insert(key);
        }
        self.entities.retain(|key, _| seen.contains(key));
        admitted
    }
}
