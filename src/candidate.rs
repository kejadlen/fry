//! Splitting input into records and parsing keyed records.

use std::sync::Arc;

use memchr::memchr;
use memchr::memchr_iter;

/// A batch of candidates in input order. It is never changed once built, so
/// cloning a list of chunks is a cheap snapshot of the input so far.
pub type Chunk = Arc<[Candidate]>;

/// One input record: the value fry outputs and the label it matches and
/// displays. Neither is necessarily UTF-8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    value: Box<[u8]>,
    /// `None` when the value is also the label.
    label: Option<Box<[u8]>>,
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
        }
    }

    pub fn value(&self) -> &[u8] {
        &self.value
    }

    pub fn label(&self) -> &[u8] {
        self.label.as_deref().unwrap_or(&self.value)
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
}

impl Splitter {
    pub fn new(delimiter: u8, keyed: bool) -> Self {
        Self {
            delimiter,
            keyed,
            partial: Vec::new(),
        }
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
            candidates.push(Candidate::parse(self.partial.clone(), self.keyed));
            self.partial.clear();
            start = end.saturating_add(1);
        }
        self.partial
            .extend_from_slice(bytes.get(start..).unwrap_or_default());

        candidates
    }

    /// The last record, if the input didn't end with a delimiter.
    pub fn finish(self) -> Option<Candidate> {
        (!self.partial.is_empty()).then(|| Candidate::parse(self.partial, self.keyed))
    }
}
