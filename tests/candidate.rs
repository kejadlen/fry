//! How input becomes candidates.

use fry::candidate::Candidate;
use fry::candidate::Splitter;
use fry::candidate::delimiter;
use hegel::TestCase;
use hegel::generators::booleans;
use hegel::generators::integers;
use hegel::generators::sampled_from;
use hegel::generators::vecs;

/// The values and labels from feeding `chunks` to a splitter.
fn split(chunks: &[&[u8]], read0: bool, keyed: bool) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut splitter = Splitter::new(delimiter(read0), keyed);
    let mut candidates = Vec::new();
    for chunk in chunks {
        candidates.extend(splitter.push(chunk));
    }
    candidates.extend(splitter.finish());

    candidates.iter().map(pair).collect()
}

fn pair(candidate: &Candidate) -> (Vec<u8>, Vec<u8>) {
    (candidate.value().to_vec(), candidate.label().to_vec())
}

/// Records whose value is their label.
fn plain(records: &[&[u8]]) -> Vec<(Vec<u8>, Vec<u8>)> {
    records.iter().map(|r| (r.to_vec(), r.to_vec())).collect()
}

#[test]
fn newline_ends_a_record() {
    assert_eq!(split(&[b"a\nb\n"], false, false), plain(&[b"a", b"b"]));
}

#[test]
fn read0_splits_on_nul_only() {
    assert_eq!(split(&[b"a\nb\0c\0"], true, false), plain(&[b"a\nb", b"c"]));
}

#[test]
fn a_record_spans_chunks() {
    assert_eq!(
        split(&[b"ab", b"", b"c", b"d\ne", b"f"], false, false),
        plain(&[b"abcd", b"ef"])
    );
}

#[test]
fn a_record_is_ready_as_soon_as_its_delimiter_arrives() {
    let mut splitter = Splitter::new(b'\n', false);

    assert_eq!(splitter.push(b"a"), []);
    assert_eq!(
        splitter.push(b"\nb"),
        [Candidate::parse(b"a".into(), false)]
    );
    assert_eq!(
        splitter.finish(),
        Some(Candidate::parse(b"b".into(), false))
    );
}

#[test]
fn only_a_trailing_delimiter_adds_no_empty_record() {
    assert_eq!(split(&[b""], false, false), plain(&[]));
    assert_eq!(split(&[b"\n"], false, false), plain(&[b""]));
    assert_eq!(
        split(&[b"\n\na\n\n"], false, false),
        plain(&[b"", b"", b"a", b""])
    );
}

#[test]
fn bytes_are_kept_exactly() {
    assert_eq!(
        split(&[b"\xff\xfe \r\n\xc3", b"\x28\t"], false, false),
        plain(&[b"\xff\xfe \r", b"\xc3\x28\t"])
    );
}

#[test]
fn keyed_records_split_on_the_first_tab() {
    let expected: [(&[u8], &[u8]); 5] = [
        (b"value", b"label\twith a tab"),
        (b"no tab", b"no tab"),
        (b"", b"label"),
        (b"value", b""),
        (b"\xff", b"\xfe"),
    ];

    assert_eq!(
        split(
            &[b"value\tlabel\twith a tab\nno tab\n\tlabel\nvalue\t\n\xff\t\xfe"],
            false,
            true
        ),
        expected.map(|(value, label)| (value.to_vec(), label.to_vec()))
    );
}

/// Bytes weighted toward the ones that matter to splitting.
#[hegel::composite]
fn input(tc: &TestCase) -> Vec<u8> {
    tc.draw(vecs(sampled_from(vec![
        b'a', b'b', b'\n', b'\0', b'\t', b'\r', 0xc3, 0xff,
    ])))
}

#[hegel::test(test_cases = 500)]
fn chunking_never_changes_the_records(tc: TestCase) {
    let input = tc.draw(input());
    let read0 = tc.draw(booleans());
    let keyed = tc.draw(booleans());

    let mut chunks = Vec::new();
    let mut rest = input.as_slice();
    while !rest.is_empty() {
        let len = tc.draw(integers::<usize>().max_value(rest.len()));
        let (chunk, after) = rest.split_at(len);
        chunks.push(chunk);
        rest = after;
    }

    assert_eq!(split(&chunks, read0, keyed), split(&[&input], read0, keyed));
}

#[hegel::test(test_cases = 500)]
fn joining_the_records_gives_back_the_input(tc: TestCase) {
    let input = tc.draw(input());
    let read0 = tc.draw(booleans());
    let end = delimiter(read0);

    let mut joined = Vec::new();
    for (value, _) in split(&[&input], read0, false) {
        assert!(!value.contains(&end));
        joined.extend(value);
        joined.push(end);
    }

    let mut expected = input;
    if expected.last().is_some_and(|&last| last != end) {
        expected.push(end);
    }
    assert_eq!(joined, expected);
}
