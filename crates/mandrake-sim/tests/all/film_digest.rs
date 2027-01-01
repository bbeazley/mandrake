pub(crate) fn sha256_short(data: &[u8]) -> String {
    mandrake_common::sha256::sha256_prefix(data)
}

pub(crate) const GAME_OVER_TICKS: i64 = 303;

pub(crate) fn early_end(last: u32, end: i64) -> String {
    if i64::from(last) > end + GAME_OVER_TICKS {
        format!("early end: the film goes to {last}")
    } else {
        "none".into()
    }
}

#[test]
fn sha256_is_sha256() {
    assert_eq!(sha256_short(b"abc"), "ba7816bf8f01cfea");
    assert_eq!(sha256_short(&[b'a'; 1000]), "41edece42d63e8d9");
}

#[test]
fn an_early_end_is_a_miss() {
    assert_eq!(early_end(2736, 2560), "none");
    assert_eq!(early_end(2736, 2433), "none");
    assert_eq!(early_end(2736, 2432), "early end: the film goes to 2736");
}
