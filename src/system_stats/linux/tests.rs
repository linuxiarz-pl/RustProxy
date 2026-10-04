mod tests {
    use super::*;

    #[test]
    fn proc_values_and_unavailable_are_distinct() {
        assert_eq!(
            key_value(
                "VmRSS:\t123 kB\nRssAnon:\t100 kB\nRssFile:\t20 kB\nRssShmem:\t3 kB\nThreads:\t2\n",
                "VmRSS"
            ),
            Some(123)
        );
        assert_eq!(key_value("", "VmRSS"), None);
    }
}
