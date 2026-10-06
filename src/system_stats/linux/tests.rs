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

    #[test]
    fn parses_load_average_from_proc() {
        assert_eq!(
            parse_load_average("0.25 1.50 2.75 1/100 123\n"),
            Some([0.25, 1.5, 2.75])
        );
        assert_eq!(parse_load_average("bad data"), None);
    }

    #[test]
    fn parses_pid_one_start_time_with_spaces_in_name() {
        let prefix = "1 (init process) S";
        let middle = (4..22).map(|value| value.to_string()).collect::<Vec<_>>();
        let stat = format!("{prefix} {} 4242 0 0", middle.join(" "));
        assert_eq!(process_start_ticks(&stat), Some(4242));
    }

    #[test]
    fn lxc_detection_has_priority_over_vm_metadata() {
        assert_eq!(
            classify_environment(
                "lxc",
                "container=lxc\n",
                "0::/",
                "",
                "QEMU",
                "",
                "6.8.0",
                false,
                false,
            ),
            LinuxEnvironment::Lxc
        );
    }

    #[test]
    fn detects_vm_and_plain_host_without_changing_metrics_policy() {
        assert_eq!(
            classify_environment("", "", "", "", "QEMU Standard PC", "", "", false, false),
            LinuxEnvironment::Vm
        );
        assert_eq!(
            classify_environment("", "", "", "", "Dell PowerEdge", "", "", false, false),
            LinuxEnvironment::Host
        );
    }

    #[test]
    fn lxcfs_proc_mount_identifies_lxc_environment() {
        let mountinfo = "100 99 0:55 / /proc/loadavg rw - fuse.lxcfs lxcfs rw\n";
        assert_eq!(
            classify_environment("", "", "", mountinfo, "", "", "", false, false),
            LinuxEnvironment::Lxc
        );
    }
}
