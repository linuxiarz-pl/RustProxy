mod tests {
    use super::*;

    #[test]
    fn compacts_without_rewriting_values_or_duplicate_keys() {
        let input = br#"{ "n": 1.2300e+02, "s": "a b\\n c", "k": 1, "k": 2 }"#;
        assert_eq!(
            compact(input).unwrap(),
            br#"{"n":1.2300e+02,"s":"a b\\n c","k":1,"k":2}"#
        );
    }

    #[test]
    fn rejects_invalid_json_instead_of_stripping_whitespace_blindly() {
        assert!(compact(br#"{"a": 1,}"#).is_err());
    }
}
