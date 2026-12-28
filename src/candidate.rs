//! Splitting input into records and parsing keyed records.

use std::sync::Arc;

use memchr::memchr;
use memchr::memchr_iter;

use crate::frecency::Boosts;

/// A batch of candidates in input order. It is never changed once built, so
/// cloning a list of chunks is a cheap snapshot of the input so far.
pub type Chunk = Arc<[Candidate]>;

/// One input record: the value fry outputs and the label it matches and
/// displays. Neither is necessarily UTF-8.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    value: Box<[u8]>,
    /// `None` when the value is also the label.
    label: Option<Box<[u8]>>,
    boost: f64,
}

impl Candidate {
    /// Parses a record, without its delimiter. With `keyed`, it is
    /// `value<TAB>label`, split on the first tab.
    pub fn parse(mut record: Vec<u8>, keyed: bool) -> Self {
        let tab = if keyed { memchr(b'\t', &record) } else { None };
        let label = tab.map(|tab| {
            let label = record.drain(tab..).skip(1).collect();
            record.shrink_to_fit();
            label
        });

        Self {
            value: record.into_boxed_slice(),
            label,
            boost: 0.0,
        }
    }

    /// Sets what past picks add to the candidate's score.
    pub fn with_boost(self, boost: f64) -> Self {
        Self { boost, ..self }
    }

    pub fn value(&self) -> &[u8] {
        &self.value
    }

    pub fn label(&self) -> &[u8] {
        self.label.as_deref().unwrap_or(&self.value)
    }

    /// What past picks add to the score. 0 unless set.
    pub fn boost(&self) -> f64 {
        self.boost
    }
}

/// The byte that ends each record, in input and in output.
pub fn delimiter(read0: bool) -> u8 {
    if read0 { b'\0' } else { b'\n' }
}

/// Splits a stream of byte chunks into candidates. A record may span any number
/// of chunks.
#[derive(Debug)]
pub struct Splitter {
    delimiter: u8,
    keyed: bool,
    /// The start of a record whose delimiter hasn't arrived.
    partial: Vec<u8>,
    boosts: Boosts,
}

impl Splitter {
    pub fn new(delimiter: u8, keyed: bool) -> Self {
        Self {
            delimiter,
            keyed,
            partial: Vec::new(),
            boosts: Boosts::default(),
        }
    }

    /// Gives each candidate the boost for its value.
    pub fn with_boosts(self, boosts: Boosts) -> Self {
        Self { boosts, ..self }
    }

    /// The candidates whose records end in `bytes`.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Candidate> {
        let mut candidates = Vec::new();
        let mut start = 0;
        for end in memchr_iter(self.delimiter, bytes) {
            self.partial
                .extend_from_slice(bytes.get(start..end).unwrap_or_default());
            // Copied, so the record is exactly sized and `partial` keeps its
            // buffer.
            candidates.push(self.candidate(self.partial.clone()));
            self.partial.clear();
            start = end.saturating_add(1);
        }
        self.partial
            .extend_from_slice(bytes.get(start..).unwrap_or_default());

        candidates
    }

    /// The last record, if the input didn't end with a delimiter.
    pub fn finish(mut self) -> Option<Candidate> {
        let last = std::mem::take(&mut self.partial);
        (!last.is_empty()).then(|| self.candidate(last))
    }

    fn candidate(&self, record: Vec<u8>) -> Candidate {
        let candidate = Candidate::parse(record, self.keyed);
        let boost = self.boosts.get(candidate.value());
        candidate.with_boost(boost)
    }
}
