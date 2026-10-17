use super::parse_duration;
use std::time::Duration;

#[test]
fn expires_duration_accepts_compact_and_access_based_forms() {
    for (value, seconds) in [
        ("A3600", 3600),
        ("a60", 60),
        ("A0", 0),
        ("\"A3600\"", 3600),
        ("access plus 1 hour", 3600),
        ("\"access plus 1 hour\"", 3600),
        (" ACCESS PLUS 2 HOURS ", 7200),
        ("access plus 3 seconds", 3),
        ("access plus 2 minutes", 120),
        ("access plus 1 day", 86_400),
        ("access plus 1 week", 604_800),
        ("access plus 1 month", 2_592_000),
        ("access plus 1 year", 31_536_000),
    ] {
        assert_eq!(
            parse_duration(value).unwrap(),
            Duration::from_secs(seconds),
            "{value}"
        );
    }
}

#[test]
fn expires_duration_keeps_invalid_and_unsupported_forms_rejected() {
    for value in [
        "",
        "A",
        "A1x",
        "A-1",
        "A18446744073709551616",
        "M3600",
        "access",
        "access plus",
        "access plus two hours",
        "access plus -1 hour",
        "access minus 1 hour",
        "modification plus 1 hour",
        "access plus 1 fortnight",
    ] {
        assert!(parse_duration(value).is_err(), "accepted {value:?}");
    }
}
