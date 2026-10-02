use anyhow::{Context, Result};

pub fn compact(body: &[u8]) -> Result<Vec<u8>> {
    let value: serde_json::Value = serde_json::from_slice(body).context("parse JSON")?;
    serde_json::to_vec(&value).context("serialize compact JSON")
}
