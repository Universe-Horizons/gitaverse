//! Port of `terminal/buffer.test.ts`.

use crate::buffer::OutputBuffer;

#[test]
fn keeps_everything_under_the_cap() {
    let mut b = OutputBuffer::new(10);
    b.append("abc");
    b.append("def");
    assert_eq!(b.snapshot(), "abcdef");
    assert_eq!(b.size(), 6);
    assert_eq!(b.total(), 6);
    assert!(!b.truncated());
}

#[test]
fn drops_the_oldest_output_over_the_cap_and_remembers_the_total() {
    let mut b = OutputBuffer::new(5);
    b.append("abc");
    b.append("defgh");
    assert_eq!(b.snapshot(), "defgh");
    assert_eq!(b.total(), 8);
    assert!(b.truncated());
}

#[test]
fn trims_inside_a_single_chunk() {
    let mut b = OutputBuffer::new(3);
    b.append("abcdefgh");
    assert_eq!(b.snapshot(), "fgh");
}

#[test]
fn never_starts_in_the_middle_of_a_surrogate_pair() {
    // a, high, low, b (UTF-16): dropping 2 units would leave the low surrogate first.
    let mut b = OutputBuffer::new(2);
    b.append("a😀b");
    assert_eq!(b.snapshot(), "b");
    assert_eq!(b.size(), 1);
    let mut c = OutputBuffer::new(3);
    c.append("a😀b");
    assert_eq!(c.snapshot(), "😀b");
    assert_eq!(c.size(), 3);
    assert_eq!(c.total(), 4);
}

#[test]
fn ignores_empty_chunks_and_handles_a_zero_cap() {
    let mut b = OutputBuffer::new(0);
    b.append("");
    b.append("xyz");
    assert_eq!(b.snapshot(), "");
    assert_eq!(b.total(), 3);
}

#[test]
fn a_snapshot_does_not_disturb_later_appends() {
    let mut b = OutputBuffer::new(100);
    b.append("a");
    b.append("b");
    assert_eq!(b.snapshot(), "ab");
    b.append("c");
    assert_eq!(b.snapshot(), "abc");
}

fn letter(i: usize) -> char {
    char::from(b'a' + u8::try_from(i % 26).unwrap())
}

#[test]
fn keeps_many_tiny_chunks_bounded_and_in_order_no_quadratic_trimming() {
    let mut b = OutputBuffer::new(1000);
    let n = 200_000;
    let mut tmp = [0u8; 4];
    for i in 0..n {
        b.append(letter(i).encode_utf8(&mut tmp));
    }
    assert_eq!(b.size(), 1000);
    assert_eq!(b.total(), 200_000);
    let want: String = (n - 1000..n).map(letter).collect();
    assert_eq!(b.snapshot(), want);
    b.append("Z");
    assert_eq!(b.snapshot(), format!("{}Z", &want[1..]));
}

/// Rust addition: trimming a large merged chunk in small steps keeps working after the front
/// chunk is compacted (the start-offset path of `trim`).
#[test]
fn trims_a_large_snapshot_in_small_steps() {
    let mut b = OutputBuffer::new(10_000);
    let big: String = (0..10_000).map(letter).collect();
    b.append(&big);
    assert_eq!(b.snapshot(), big);
    let mut expected = big;
    for i in 0..9_000 {
        let c = letter(i + 7);
        b.append(c.encode_utf8(&mut [0u8; 4]));
        expected.remove(0);
        expected.push(c);
    }
    assert_eq!(b.size(), 10_000);
    assert_eq!(b.snapshot(), expected);
}
