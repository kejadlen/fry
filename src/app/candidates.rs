//! The input so far.

use crate::candidate::Candidate;
use crate::candidate::Chunk;

/// An append-only list of candidates. A candidate's id is its position.
#[derive(Debug, Default)]
pub(crate) struct Candidates {
    chunks: Vec<Chunk>,
    /// The id of each chunk's first candidate.
    starts: Vec<usize>,
    len: usize,
}

impl Candidates {
    /// Adds a chunk and returns the id of its first candidate.
    pub(crate) fn push(&mut self, chunk: Chunk) -> usize {
        let first_id = self.len;
        self.len = self.len.saturating_add(chunk.len());
        self.starts.push(first_id);
        self.chunks.push(chunk);

        first_id
    }

    pub(crate) fn get(&self, id: usize) -> Option<&Candidate> {
        // The last chunk that starts at or before `id`.
        let index = self
            .starts
            .partition_point(|&start| start <= id)
            .checked_sub(1)?;
        let offset = id.checked_sub(*self.starts.get(index)?)?;

        self.chunks.get(index)?.get(offset)
    }

    pub(crate) fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }
}

#[cfg(test)]
mod tests {
    use hegel::TestCase;
    use hegel::generators::integers;
    use hegel::generators::vecs;

    use super::*;

    #[hegel::test]
    fn ids_count_across_chunks(tc: TestCase) {
        let sizes = tc.draw(vecs(integers::<usize>().max_value(4)).max_size(8));
        let mut candidates = Candidates::default();
        let mut all = Vec::new();

        for size in sizes {
            let chunk: Chunk = (all.len()..all.len() + size)
                .map(|id| Candidate::parse(id.to_string().into_bytes(), false))
                .collect();
            assert_eq!(candidates.push(chunk.clone()), all.len());
            all.extend(chunk.iter().cloned());
        }

        for (id, candidate) in all.iter().enumerate() {
            assert_eq!(candidates.get(id), Some(candidate));
        }
        assert_eq!(candidates.get(all.len()), None);
    }
}
