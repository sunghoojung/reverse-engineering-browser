use super::*;

/// What V8 writes for `[U+DC00, U+D83D, U+DE00, U+D83D]`: a trail, a valid
/// pair and a lead.
const MIXED: [u8; 13] = [
    0xED, 0xB0, 0x80, 0xF0, 0x9F, 0x98, 0x80, 0xED, 0xA0, 0xBD, 0x61, 0x62, 0x63,
];

#[test]
fn only_the_three_byte_form_of_a_surrogate_is_one() {
    assert!(starts_with_surrogate(&[0xED, 0xA0, 0x80]));
    assert!(starts_with_surrogate(&[0xED, 0xBF, 0xBF, 0x41]));
    // U+D7FF and U+E000 are real characters, and a stray lead or a cut form is not whole.
    assert!(!starts_with_surrogate(&[0xED, 0x9F, 0xBF]));
    assert!(!starts_with_surrogate(&[0xEE, 0x80, 0x80]));
    assert!(!starts_with_surrogate(&[0xED, 0xA0]));
    assert!(!starts_with_surrogate(&[0xED, 0xA0, 0x41]));
    assert!(ends_in_partial_surrogate(b"a\xED"));
    assert!(ends_in_partial_surrogate(b"a\xED\xA0"));
    assert!(!ends_in_partial_surrogate(b"a\xED\xA0\x80"));
    assert!(!ends_in_partial_surrogate(b"a\xED\x9F"));
}

#[test]
fn display_swaps_each_surrogate_for_one_replacement_of_the_same_length() {
    let (shown, swapped) = display(&MIXED);
    assert_eq!(swapped, 2);
    assert_eq!(shown.len(), MIXED.len());
    assert_eq!(
        std::str::from_utf8(&shown).unwrap(),
        "\u{FFFD}\u{1F600}\u{FFFD}abc"
    );
    assert_eq!(count(&MIXED), 2);
    // Nothing to swap borrows the bytes.
    let (plain, none) = display("héllo \u{1F600}".as_bytes());
    assert!(matches!(plain, Cow::Borrowed(_)) && none == 0);
    assert_eq!(count(b"plain"), 0);
    // Other invalid bytes are left for the reader's own handling.
    let (other, swapped) = display(b"a\xFFb\xED\x9Fc");
    assert_eq!((other.as_ref(), swapped), (&b"a\xFFb\xED\x9Fc"[..], 0));
}

fn units(bytes: &[u8]) -> Option<Vec<u16>> {
    utf16_units(bytes).map(Iterator::collect)
}

#[test]
fn utf16_units_keep_a_lone_surrogate_exactly() {
    assert_eq!(
        units(&MIXED).unwrap(),
        vec![0xDC00, 0xD83D, 0xDE00, 0xD83D, 0x61, 0x62, 0x63]
    );
    assert_eq!(units(b"").unwrap(), Vec::<u16>::new());
    assert_eq!(units("aé".as_bytes()).unwrap(), vec![0x61, 0xE9]);
    // The ends of the range: U+D800 and U+DFFF.
    assert_eq!(
        units(&[0xED, 0xA0, 0x80, 0xED, 0xBF, 0xBF]).unwrap(),
        vec![0xD800, 0xDFFF]
    );
    // Other invalid bytes, and a form cut at the end, are not text V8 compiled.
    assert!(units(b"a\xFF").is_none());
    assert!(units(b"a\xED\xA0").is_none());
    assert!(units(b"\xED\xA0\x80\xFF").is_none());
    // A lone lead beside a lone trail stays two units, never combined into a pair.
    assert_eq!(
        units(&[0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]).unwrap(),
        vec![0xD83D, 0xDE00]
    );
    // The units are what UTF-16 holds: a text with no surrogate form matches
    // the standard library's own encoding.
    let plain = "x\u{FEFF}é\u{1F600}\u{10FFFF}z";
    assert_eq!(
        units(plain.as_bytes()).unwrap(),
        plain.encode_utf16().collect::<Vec<_>>()
    );
}

#[test]
fn text_swaps_for_display_and_refuses_other_damage() {
    let (shown, lone) = text(&MIXED).unwrap();
    assert_eq!((shown.as_ref(), lone), ("\u{FFFD}\u{1F600}\u{FFFD}abc", 2));
    assert_eq!(shown.len(), MIXED.len());
    assert!(matches!(text(b"plain").unwrap().0, Cow::Borrowed(_)));
    assert!(text(b"a\xFFb").is_none());
    assert!(text(b"a\xED\xA0").is_none());
}

#[test]
fn annotate_names_the_count_only_when_there_is_one() {
    let mut identity = serde_json::json!({"artifact_id": "1"});
    annotate(&mut identity, 0);
    assert_eq!(identity, serde_json::json!({"artifact_id": "1"}));
    annotate(&mut identity, 2);
    assert_eq!(identity["lone_surrogates"], 2);
    assert_eq!(identity["lone_surrogates_note"], NOTE);
}

#[test]
fn the_script_key_hashes_the_exact_units_not_the_display() {
    use crate::vm_opcode::native_js::source_key;
    use sha2::{Digest, Sha256};
    let hash = |units: &[u16]| {
        let bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        digest
    };
    // A BOM, then 'a', a lone lead, a valid pair and a lone trail.
    let mut stored = vec![0xEF, 0xBB, 0xBF, b'a'];
    stored.extend([0xED, 0xA0, 0x80, 0xF0, 0x9F, 0x98, 0x80, 0xED, 0xB0, 0x80]);
    let key = source_key(&stored).unwrap();
    assert_eq!((key.bom, key.length), (3, 5));
    let units = [0x61, 0xD800, 0xD83D, 0xDE00, 0xDC00];
    assert_eq!(key.sha256, hash(&units));
    // A display swap would hash U+FFFD where the page hashed a surrogate.
    let swapped = [0x61, 0xFFFD, 0xD83D, 0xDE00, 0xFFFD];
    assert_ne!(key.sha256, hash(&swapped));
    // Damage that is not a surrogate form still has no key.
    assert!(source_key(b"a\xFF").is_none());
    assert!(source_key(b"a\xED\xA0").is_none());
}
