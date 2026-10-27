//! Port of `terminal/buffer.prop.test.ts` and `terminal/cwd.prop.test.ts`.
//!
//! TS draws `fc.string({ unit: 'binary' })`, which can hold lone surrogates; Rust strings
//! cannot, so the strategies draw any `char` (supplementary characters included, which are the
//! surrogate pairs of UTF-16).

use proptest::prelude::*;

use crate::buffer::OutputBuffer;
use crate::cwd::CwdTracker;
use crate::support::utf16_len;

fn any_text(max: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..=max).prop_map(|v| v.into_iter().collect())
}

proptest! {
    #[test]
    fn holds_a_suffix_of_the_input_within_the_cap_and_counts_every_character(
        chunks in proptest::collection::vec(any_text(12), 0..=20),
        cap in 0usize..=60,
    ) {
        let mut b = OutputBuffer::new(cap);
        for c in &chunks {
            b.append(c);
        }
        let all: String = chunks.concat();
        let all_units = utf16_len(&all);
        let snap = b.snapshot();
        let snap_units = utf16_len(&snap);
        prop_assert!(snap_units <= cap);
        prop_assert!(all.ends_with(&snap));
        prop_assert_eq!(b.total(), all_units as u64);
        prop_assert_eq!(b.size(), snap_units);
        // At most one extra unit is dropped, to keep a surrogate pair whole.
        if all_units > cap {
            prop_assert!(snap_units >= cap.saturating_sub(1));
        } else {
            prop_assert_eq!(&snap, &all);
        }
        // Never starts with a low surrogate (structural in Rust, checked as in TS).
        if let Some(first) = snap.encode_utf16().next() {
            prop_assert!(!(0xdc00..=0xdfff).contains(&first));
        }
    }

    #[test]
    fn finds_the_last_report_however_the_output_is_chunked(
        dirs in proptest::collection::vec("[a-z0-9]{1,8}", 1..=4),
        noise in proptest::collection::vec(any_text(12), 0..=4),
        cuts in proptest::collection::vec(1usize..=15, 1..=12),
    ) {
        let mut text = String::new();
        for (i, d) in dirs.iter().enumerate() {
            // An ESC in the noise that does not start an OSC 7 is removed (TS
            // `/\x1b(?!]7;)/g`); here every noise ESC goes.
            text.push_str(&noise.get(i).cloned().unwrap_or_default().replace('\x1b', ""));
            text.push_str("\x1b]7;file://h/");
            text.push_str(d);
            text.push('\x07');
        }
        let expected = format!("/{}", dirs.last().cloned().unwrap_or_default());
        let chars: Vec<char> = text.chars().collect();
        let mut t = CwdTracker::new();
        let mut at = 0;
        let mut last = None;
        let mut i = 0;
        while at < chars.len() {
            let n = cuts[i % cuts.len()];
            i += 1;
            let end = (at + n).min(chars.len());
            let piece: String = chars[at..end].iter().collect();
            if let Some(r) = t.feed(&piece) {
                last = Some(r.as_str().to_owned());
            }
            at = end;
        }
        prop_assert_eq!(last, Some(expected));
    }

    #[test]
    fn never_throws_on_arbitrary_output(chunks in proptest::collection::vec(any_text(16), 0..=10)) {
        let mut t = CwdTracker::new();
        for c in &chunks {
            let _ = t.feed(c);
        }
    }

    /// Rust addition: arbitrary output made mostly of escape-sequence bytes, which `any::<char>`
    /// rarely produces.
    #[test]
    fn never_panics_on_escape_heavy_output(
        chunks in proptest::collection::vec("[\x1b\x07\\]79;/a\"%]{0,24}", 0..=10),
    ) {
        let mut t = CwdTracker::new();
        for c in &chunks {
            let _ = t.feed(c);
        }
    }
}
