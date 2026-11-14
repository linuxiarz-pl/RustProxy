//go:build linux

package main

import "syscall"

func diskUsage(path string) (uint64, uint64, bool) {
	var stat syscall.Statfs_t
	if err := syscall.Statfs(path, &stat); err != nil || stat.Blocks == 0 {
		return 0, 0, false
	}
	size := uint64(stat.Bsize)
	return stat.Blocks * size, stat.Bavail * size, true
}
