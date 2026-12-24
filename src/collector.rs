// Copyright 2025 ecki
// SPDX-License-Identifier: Apache-2.0

//! Collects the parts of one transfer as they are loaded one by one.

use std::collections::BTreeMap;

#[derive(Default, Debug)]
pub struct Collector {
    texts: BTreeMap<u32, String>,
    total: Option<u32>,
}

impl Collector {
    /// Records a successfully decrypted part. Adding the same part again is harmless.
    pub fn add(&mut self, number: u32, total: u32, text: String) -> Result<(), String> {
        if let Some(existing) = self.texts.get(&number) {
            if *existing == text {
                return Ok(());
            }
            return Err(format!(
                "Part {number} was already loaded with different content -- this looks like a \
                 different transfer. Click 'Clear List' first if you want to start over."
            ));
        }
        if let Some(known) = self.total.filter(|known| *known != total) {
            return Err(format!(
                "This part claims {total} total part(s), but previously loaded parts claim \
                 {known} -- it's likely from a different transfer"
            ));
        }
        if !(1..=total).contains(&number) {
            return Err(format!("Invalid part number {number} of {total}"));
        }
        self.total = Some(total);
        self.texts.insert(number, text);
        Ok(())
    }

    pub fn is_complete(&self) -> bool {
        self.total.is_some_and(|total| self.texts.len() == total as usize)
    }

    pub fn status(&self) -> String {
        match self.total {
            Some(total) => format!("{}/{total} parts loaded", self.texts.len()),
            None => "0 parts loaded".to_owned(),
        }
    }

    pub fn texts(&self) -> Vec<String> {
        self.texts.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_parts_until_complete() {
        let mut parts = Collector::default();
        assert!(!parts.is_complete());
        parts.add(2, 2, "b".into()).unwrap();
        parts.add(2, 2, "b".into()).unwrap();
        assert_eq!(parts.status(), "1/2 parts loaded");
        assert!(parts.add(2, 2, "other".into()).is_err());
        assert!(parts.add(1, 3, "a".into()).is_err());
        assert!(parts.add(3, 2, "c".into()).is_err());
        assert!(!parts.is_complete());
        parts.add(1, 2, "a".into()).unwrap();
        assert!(parts.is_complete());
        assert_eq!(parts.texts(), ["a", "b"]);
    }
}
